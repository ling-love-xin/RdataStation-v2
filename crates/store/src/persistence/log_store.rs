//! 日志持久化存储
//!
//! 使用全局 SQLite 数据库存储应用日志，支持批量写入和分页查询。
//! 遵循 persistence 层设计模式，与 global_db.rs 保持一致。

use crate::logging::record::{
    LogLevel, LogLevelCounts, LogPage, LogQuery, LogRecord, LogStats, TIMESTAMP_FMT, TargetStat,
};
use crate::persistence::GlobalSqlitePool;
use shared::error::{CoreError, StorageError};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const DEFAULT_MAX_RECORDS: usize = 100_000;
const DEFAULT_RETENTION_DAYS: u32 = 7;
const CLEANUP_CHECK_INTERVAL: usize = 10;

pub struct LogStore {
    pool: Arc<GlobalSqlitePool>,
    max_records: usize,
    retention_days: u32,
    flush_count: AtomicUsize,
}

impl LogStore {
    pub fn new(pool: Arc<GlobalSqlitePool>) -> Self {
        Self {
            pool,
            max_records: DEFAULT_MAX_RECORDS,
            retention_days: DEFAULT_RETENTION_DAYS,
            flush_count: AtomicUsize::new(0),
        }
    }

    pub fn with_config(
        pool: Arc<GlobalSqlitePool>,
        max_records: usize,
        retention_days: u32,
    ) -> Self {
        Self {
            pool,
            max_records,
            retention_days,
            flush_count: AtomicUsize::new(0),
        }
    }

    fn sqlite_err(op: &str, reason: String) -> CoreError {
        CoreError::storage(StorageError::Persistence {
            store: "sqlite".to_string(),
            operation: op.to_string(),
            reason,
        })
    }

    /// 从外部批量写入日志记录（供 subscriber consumer 调用）
    pub async fn flush_records(&self, records: &[LogRecord]) -> Result<(), CoreError> {
        self.flush_batch(records).await
    }

    /// 已成功提交的批次数（自本进程打开库以来单调递增）。
    ///
    /// 消费方把它当**廉价版本号**：变了说明库里有新记录落定（不必重查）。
    /// 只计成功批次——写失败进重试队列时不加，避免"看起来有新数据其实没写进去"。
    pub fn flush_count(&self) -> usize {
        self.flush_count.load(Ordering::Relaxed)
    }

    /// 批量写入日志记录到 SQLite（带事务包裹）
    async fn flush_batch(&self, records: &[LogRecord]) -> Result<(), CoreError> {
        if records.is_empty() {
            return Ok(());
        }

        let conn = self.pool.acquire().await?;

        let result = (|| -> Result<(), CoreError> {
            conn.inner()?
                .execute_batch("BEGIN TRANSACTION")
                .map_err(|e| Self::sqlite_err("begin_tx", e.to_string()))?;

            let sql = "INSERT INTO app_logs (timestamp, level, target, message, fields, file, line, session_id) \
                       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";

            for record in records {
                conn.inner()?
                    .execute(
                        sql,
                        rusqlite::params![
                            record.timestamp,
                            record.level.as_str(),
                            record.target,
                            record.message,
                            record.fields,
                            record.file,
                            record.line,
                            record.session_id,
                        ],
                    )
                    .map_err(|e| {
                        // 回滚事务
                        let _ = conn.inner().ok().map(|c| c.execute_batch("ROLLBACK"));
                        Self::sqlite_err("insert_log", e.to_string())
                    })?;
            }

            conn.inner()?
                .execute_batch("COMMIT")
                .map_err(|e| Self::sqlite_err("commit_tx", e.to_string()))?;

            Ok(())
        })();

        result?;

        // 懒清理：每 CLEANUP_CHECK_INTERVAL 次写入检查一次
        let count = self.flush_count.fetch_add(1, Ordering::Relaxed) + 1;
        if count.is_multiple_of(CLEANUP_CHECK_INTERVAL) {
            self.cleanup_old_records().await?;
        }

        Ok(())
    }

    /// 分页查询日志
    pub async fn query_logs(&self, query: &LogQuery) -> Result<LogPage, CoreError> {
        let conn = self.pool.acquire().await?;

        let page = query.page.unwrap_or(1).max(1);
        let page_size = query.page_size.unwrap_or(50).clamp(1, 500);
        let offset = (page - 1) * page_size;

        let (where_clause, params) = self.build_where_clause(query);

        let count_sql = format!("SELECT COUNT(*) FROM app_logs {}", where_clause);
        // rusqlite 0.33+ 不再为 usize/u64 实现 FromSql：SQLite 整数为 i64，显式转换
        let total: i64 = {
            let mut stmt = conn
                .inner()?
                .prepare(&count_sql)
                .map_err(|e| Self::sqlite_err("count_logs", e.to_string()))?;
            let params_refs: Vec<&dyn rusqlite::types::ToSql> = params
                .iter()
                .map(|p| p as &dyn rusqlite::types::ToSql)
                .collect();
            stmt.query_row(params_refs.as_slice(), |row| row.get(0))
                .map_err(|e| Self::sqlite_err("count_logs_query", e.to_string()))?
        };
        let total = total as usize;

        let query_sql = format!(
            "SELECT id, timestamp, level, target, message, fields, file, line, session_id \
             FROM app_logs {} ORDER BY timestamp DESC LIMIT ?{} OFFSET ?{}",
            where_clause,
            params.len() + 1,
            params.len() + 2,
        );

        let mut all_params = params;
        all_params.push(page_size.to_string());
        all_params.push(offset.to_string());

        let records = {
            let mut stmt = conn
                .inner()?
                .prepare(&query_sql)
                .map_err(|e| Self::sqlite_err("query_logs", e.to_string()))?;

            let param_refs: Vec<&dyn rusqlite::types::ToSql> = all_params
                .iter()
                .map(|s| s as &dyn rusqlite::types::ToSql)
                .collect();

            let rows = stmt
                .query_map(param_refs.as_slice(), |row| {
                    Ok(LogRecord {
                        id: row.get(0)?,
                        timestamp: row.get(1)?,
                        level: {
                            let level_str = row.get::<_, String>(2)?;
                            LogLevel::parse_level(&level_str).unwrap_or_else(|| {
                                tracing::warn!(
                                    "Invalid log level '{}' in database record id={}, defaulting to INFO",
                                    level_str,
                                    row.get::<_, i64>(0).unwrap_or(-1)
                                );
                                LogLevel::Info
                            })
                        },
                        target: row.get(3)?,
                        message: row.get(4)?,
                        fields: row.get(5)?,
                        file: row.get(6)?,
                        line: row.get(7)?,
                        session_id: row.get(8)?,
                    })
                })
                .map_err(|e| Self::sqlite_err("query_logs_rows", e.to_string()))?;

            let mut result = Vec::with_capacity(page_size as usize);
            for record in rows.flatten() {
                result.push(record);
            }
            result
        };

        Ok(LogPage {
            records,
            total: total as u32,
            page,
            page_size,
            total_pages: total as u32 / page_size
                + u32::from(!(total as u32).is_multiple_of(page_size)),
        })
    }

    /// 构建 WHERE 子句和参数
    fn build_where_clause(&self, query: &LogQuery) -> (String, Vec<String>) {
        let mut conditions: Vec<String> = Vec::new();
        let mut params: Vec<String> = Vec::new();

        if let Some(ref level) = query.level {
            conditions.push(format!("level = ?{}", params.len() + 1));
            params.push(level.as_str().to_string());
        } else if let Some(min) = query.level_min {
            // 下限必须展开成显式列表：级别是文本，字典序 `'ERROR' < 'WARN'`
            // （E 在 W 前），写成 `level >= 'WARN'` 会把 ERROR 精确地排除掉。
            let levels = min.at_least();
            let first = params.len() + 1;
            let slots: Vec<String> = (0..levels.len())
                .map(|i| format!("?{}", first + i))
                .collect();
            conditions.push(format!("level IN ({})", slots.join(", ")));
            params.extend(levels.iter().map(|l| l.as_str().to_string()));
        }

        // 精确多通道优先（空/全空白退化为单通道 LIKE，避免"给了空列表就等于不过滤"）
        let exact: Vec<String> = query
            .targets
            .iter()
            .flatten()
            .filter(|t| !t.trim().is_empty())
            .cloned()
            .collect();
        if !exact.is_empty() {
            let first = params.len() + 1;
            let slots: Vec<String> = (0..exact.len())
                .map(|i| format!("?{}", first + i))
                .collect();
            conditions.push(format!("target IN ({})", slots.join(", ")));
            params.extend(exact);
        } else if let Some(ref target) = query.target {
            conditions.push(format!("target LIKE ?{}", params.len() + 1));
            params.push(format!("%{}%", target));
        }

        if let Some(ref keyword) = query.keyword {
            // 三列都搜：`message`（人读正文）、`target`（通道名）、`fields`（结构化明细）。
            // 少了 fields 就会出现「详情里的拦截原因/连接 id 搜不到」——
            // 审计通道把 detail 存在 fields 里（audit_read.rs 的 detail 优先取 fields）。
            conditions.push(format!(
                "(message LIKE ?{0} OR target LIKE ?{0} OR fields LIKE ?{0})",
                params.len() + 1
            ));
            params.push(format!("%{}%", keyword));
        }

        if let Some(ref start) = query.start {
            conditions.push(format!("timestamp >= ?{}", params.len() + 1));
            params.push(start.clone());
        }

        if let Some(ref end) = query.end {
            conditions.push(format!("timestamp <= ?{}", params.len() + 1));
            params.push(end.clone());
        }

        let where_clause = if conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conditions.join(" AND "))
        };

        (where_clause, params)
    }

    /// 获取日志统计（单次连接复用）
    pub async fn get_stats(&self) -> Result<LogStats, CoreError> {
        let conn = self.pool.acquire().await?;

        let result = (|| -> Result<LogStats, CoreError> {
            let total: i64 = conn
                .inner()?
                .query_row("SELECT COUNT(*) FROM app_logs", [], |row| row.get(0))
                .map_err(|e| Self::sqlite_err("stats_total", e.to_string()))?;
            let total = total as usize;

            let by_level = {
                let mut stmt = conn
                    .inner()?
                    .prepare("SELECT level, COUNT(*) FROM app_logs GROUP BY level")
                    .map_err(|e| Self::sqlite_err("stats_by_level", e.to_string()))?;

                let mut counts = LogLevelCounts {
                    trace: 0,
                    debug: 0,
                    info: 0,
                    warn: 0,
                    error: 0,
                };
                let rows = stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
                    })
                    .map_err(|e| Self::sqlite_err("stats_level_rows", e.to_string()))?;

                for (level, count) in rows.flatten() {
                    match level.as_str() {
                        "TRACE" => counts.trace = count,
                        "DEBUG" => counts.debug = count,
                        "INFO" => counts.info = count,
                        "WARN" => counts.warn = count,
                        "ERROR" => counts.error = count,
                        _ => {}
                    }
                }
                counts
            };

            let by_target = {
                let mut stmt = conn
                    .inner()?
                    .prepare(
                        "SELECT target, COUNT(*) as cnt FROM app_logs GROUP BY target ORDER BY cnt DESC LIMIT 20",
                    )
                    .map_err(|e| Self::sqlite_err("stats_by_target", e.to_string()))?;

                let rows = stmt
                    .query_map([], |row| {
                        Ok(TargetStat {
                            target: row.get(0)?,
                            count: row.get(1)?,
                        })
                    })
                    .map_err(|e| Self::sqlite_err("stats_target_rows", e.to_string()))?;

                let mut result = Vec::new();
                for stat in rows.flatten() {
                    result.push(stat);
                }
                result
            };

            let first_timestamp: Option<String> = conn
                .inner()?
                .query_row(
                    "SELECT timestamp FROM app_logs ORDER BY timestamp ASC LIMIT 1",
                    [],
                    |row| row.get(0),
                )
                .ok();

            let last_timestamp: Option<String> = conn
                .inner()?
                .query_row(
                    "SELECT timestamp FROM app_logs ORDER BY timestamp DESC LIMIT 1",
                    [],
                    |row| row.get(0),
                )
                .ok();

            Ok(LogStats {
                total: total as u32,
                by_level,
                by_target,
                first_timestamp,
                last_timestamp,
            })
        })();

        result
    }

    /// 清理旧日志记录
    pub async fn cleanup(&self, before_timestamp: Option<&str>) -> Result<usize, CoreError> {
        let conn = self.pool.acquire().await?;

        let deleted = if let Some(ts) = before_timestamp {
            conn.inner()?
                .execute("DELETE FROM app_logs WHERE timestamp < ?1", [ts])
                .map_err(|e| Self::sqlite_err("cleanup_by_time", e.to_string()))?
        } else {
            conn.inner()?
                .execute(
                    "DELETE FROM app_logs WHERE id NOT IN (\
                 SELECT id FROM app_logs ORDER BY timestamp DESC LIMIT ?1)",
                    [self.max_records as i64],
                )
                .map_err(|e| Self::sqlite_err("cleanup_by_count", e.to_string()))?
        };

        tracing::info!("Cleaned up {} old log records", deleted);
        Ok(deleted)
    }

    /// 懒清理：双重策略保证日志不无限堆积
    ///
    /// 策略1（时间维度）：删除超过 retention_days 天的日志
    /// 策略2（数量维度）：超过 max_records * 1.2 时删除最旧记录
    /// 每 CLEANUP_CHECK_INTERVAL 次 flush 触发一次
    async fn cleanup_old_records(&self) -> Result<(), CoreError> {
        let conn = self.pool.acquire().await?;

        let result = (|| -> Result<(), CoreError> {
            // 策略1: 时间维度 —— 删除过期日志
            let cutoff = (chrono::Utc::now() - chrono::Duration::days(self.retention_days as i64))
                .format(TIMESTAMP_FMT)
                .to_string();

            let time_deleted = conn
                .inner()?
                .execute("DELETE FROM app_logs WHERE timestamp < ?1", [&cutoff])
                .map_err(|e| Self::sqlite_err("cleanup_by_time", e.to_string()))?;

            if time_deleted > 0 {
                tracing::info!(
                    "Cleaned up {} log records older than {} days",
                    time_deleted,
                    self.retention_days
                );
            }

            // 策略2: 数量维度 —— 超过上限 20% 时裁剪
            let count: i64 = conn
                .inner()?
                .query_row("SELECT COUNT(*) FROM app_logs", [], |row| row.get(0))
                .map_err(|e| Self::sqlite_err("check_count", e.to_string()))?;
            let count = count as usize;

            if count > self.max_records * 120 / 100 {
                let excess = count - self.max_records;
                conn.inner()?
                    .execute(
                        "DELETE FROM app_logs WHERE id IN (\
                     SELECT id FROM app_logs ORDER BY timestamp ASC LIMIT ?1)",
                        [excess as i64],
                    )
                    .map_err(|e| Self::sqlite_err("auto_cleanup", e.to_string()))?;

                tracing::info!(
                    "Trimmed {} log records (count {} exceeds max {})",
                    excess,
                    count,
                    self.max_records
                );
            }

            Ok(())
        })();

        result
    }
}

impl Clone for LogStore {
    fn clone(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            max_records: self.max_records,
            retention_days: self.retention_days,
            flush_count: AtomicUsize::new(self.flush_count.load(Ordering::Relaxed)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// 建一个临时库：DDL 抄 `migrations/global/006_add_app_logs.sql`（列必须一致，
    /// 否则测的是"另一个表"，等于没测）。
    async fn store_with_app_logs(tag: &str) -> (LogStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!("rds_logstore_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pool = GlobalSqlitePool::new(dir.join("global.sqlite"), 1)
            .await
            .expect("建池");
        {
            let conn = pool.acquire().await.expect("取连接");
            conn.inner()
                .expect("连接可用")
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS app_logs (\
                       id INTEGER PRIMARY KEY AUTOINCREMENT, timestamp TEXT NOT NULL, \
                       level TEXT NOT NULL CHECK(level IN ('TRACE','DEBUG','INFO','WARN','ERROR')), \
                       target TEXT NOT NULL, message TEXT NOT NULL, fields TEXT, file TEXT, \
                       line INTEGER, session_id TEXT NOT NULL, \
                       created_at TEXT NOT NULL DEFAULT (datetime('now')));",
                )
                .expect("建表");
        }
        (LogStore::new(Arc::new(pool)), dir)
    }

    fn rec(target: &str, message: &str, fields: Option<&str>) -> LogRecord {
        LogRecord {
            id: 0,
            timestamp: "2026-11-29T10:00:00+08:00".into(),
            level: LogLevel::Info,
            target: target.into(),
            message: message.into(),
            fields: fields.map(str::to_string),
            file: None,
            line: None,
            session_id: "s".into(),
        }
    }

    fn query(target: &str, keyword: Option<&str>) -> LogQuery {
        LogQuery {
            page: Some(1),
            page_size: Some(50),
            level: None,
            level_min: None,
            target: Some(target.into()),
            targets: None,
            keyword: keyword.map(str::to_string),
            start: None,
            end: None,
        }
    }

    fn query_targets(targets: &[&str]) -> LogQuery {
        LogQuery {
            target: None,
            targets: Some(targets.iter().map(|t| (*t).to_string()).collect()),
            ..query("", None)
        }
    }

    /// 回归：关键词必须能命中 `fields` 里的明文。
    /// 审计通道把 `detail`（拦截原因 / 连接 id / holder 数）存在 fields，
    /// 只看 message 会让"搜拦截原因"永远 0 条 —— 用户会以为没记审计。
    #[tokio::test]
    async fn keyword_searches_structured_fields_too() {
        let (store, dir) = store_with_app_logs("kw_fields").await;
        store
            .flush_records(&[rec(
                "audit.sql",
                "[denied] env=prod SELECT 1",
                Some(r#"{"conn":"P_x","outcome":"denied","detail":"策略禁止访问客户表"}"#),
            )])
            .await
            .expect("写入");

        // 正文里没有"客户表"三个字，只有 fields 有
        let hits = store
            .query_logs(&query("audit.sql", Some("客户表")))
            .await
            .expect("查询");
        assert_eq!(hits.total, 1, "fields 命中必须算一条");
        assert_eq!(hits.records.len(), 1);

        // 正文命中照旧有效（不能因为加列反而丢了原来的能力）
        let msg_hits = store
            .query_logs(&query("audit.sql", Some("denied")))
            .await
            .expect("查询");
        assert_eq!(msg_hits.total, 1);

        // 通道名命中照旧有效（target LIKE 分支保留）
        let target_hits = store
            .query_logs(&query("audit.sql", Some("audit")))
            .await
            .expect("查询");
        assert_eq!(target_hits.total, 1);

        // 三处都没有的词：必须 0 条（别把 OR 写成恒真）
        let miss = store
            .query_logs(&query("audit.sql", Some("绝不存在的东西")))
            .await
            .expect("查询");
        assert_eq!(miss.total, 0);

        let _ = std::fs::remove_dir_all(dir);
    }

    /// 关键词只换列不换形状：同一个占位符被三列复用，参数只多一个。
    #[tokio::test]
    async fn keyword_clause_reuses_one_placeholder_for_three_columns() {
        let (store, dir) = store_with_app_logs("kw_clause").await;
        let (sql, params) = store.build_where_clause(&query("audit.sql", Some("x")));
        assert!(
            sql.contains("fields LIKE ?2"),
            "fields 必须在关键词条件里: {sql}"
        );
        assert!(
            sql.contains("message LIKE ?2") && sql.contains("target LIKE ?2"),
            "三列必须共用一个参数位: {sql}"
        );
        assert_eq!(params.len(), 2, "关键词扩到三列不能变成三个参数");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 精确多通道：三条审计通道命中，外来通道（哪怕名字里带 audit）不许混进来，
    /// `total` 必须与列表同口径。
    #[tokio::test]
    async fn exact_target_list_merges_audit_channels_and_never_leaks_foreign_targets() {
        let (store, dir) = store_with_app_logs("kw_targets").await;
        store
            .flush_records(&[
                rec("audit.sql", "[denied] SELECT 1", None),
                rec("audit.conn", "[P_a] event=reopened", None),
                rec("tunnel_audit", "隧道审计", None),
                // 外来通道：名字里含 audit —— LIKE '%audit%' 会把它当审计事件捞进来
                rec("plugin_audit", "插件自己的审计", None),
                rec("rds_engine", "普通日志", None),
            ])
            .await
            .expect("写入");

        let merged = store
            .query_logs(&query_targets(&["audit.sql", "audit.conn", "tunnel_audit"]))
            .await
            .expect("查询");
        assert_eq!(merged.total, 3, "只算三条真审计通道");
        let mut targets: Vec<&str> = merged.records.iter().map(|r| r.target.as_str()).collect();
        targets.sort_unstable();
        assert_eq!(targets, vec!["audit.conn", "audit.sql", "tunnel_audit"]);
        assert!(
            !targets.contains(&"plugin_audit"),
            "精确 IN 的意义就在这里"
        );

        // 对照：前缀匹配会把外来通道算进来（所以「全部」不采用它）
        let prefix = store.query_logs(&query("audit", None)).await.expect("查询");
        assert_eq!(prefix.total, 4, "LIKE 前缀会多收一条 plugin_audit");

        // 空列表 → 退化为单通道 LIKE，而不是"不过滤"
        let blank = store
            .query_logs(&query_targets(&["  "]))
            .await
            .expect("查询");
        assert_eq!(blank.total, 5, "给了全空白列表就当没给 targets（target 由 helper 置空）");

        let _ = std::fs::remove_dir_all(dir);
    }

    /// 等级下限：必须命中 WARN **和** ERROR（这是"只看问题"的全部意义），
    /// INFO 及以下不能漏进来。
    ///
    /// 反面证明：字典序下 `'ERROR' < 'WARN'`，`level >= 'WARN'` 会把 ERROR 精确排除；
    /// 所以条件必须是展开后的 `level IN (?, ?)`。
    #[tokio::test]
    async fn level_floor_expands_to_an_explicit_list_and_keeps_the_heaviest_rows() {
        let (store, dir) = store_with_app_logs("level_floor").await;

        let at = |level: LogLevel, message: &str| LogRecord {
            level,
            ..rec("audit.sql", message, None)
        };
        store
            .flush_records(&[
                at(LogLevel::Info, "[allowed] SELECT 1"),
                at(LogLevel::Warn, "[denied] DROP TABLE t"),
                at(LogLevel::Error, "[failed] 写入审计失败"),
            ])
            .await
            .expect("写入");

        let mut q = query("audit.sql", None);
        q.level_min = Some(LogLevel::Warn);
        let (sql, params) = store.build_where_clause(&q);
        // 等级条件是 `build_where_clause` 里第一条条件，所以占位从 ?1 起
        assert_eq!(
            sql, "WHERE level IN (?1, ?2) AND target LIKE ?3",
            "下限必须展开成显式列表（按文本比较会漏掉 ERROR）: {sql}"
        );
        assert_eq!(params, vec!["WARN", "ERROR", "%audit.sql%"]);

        let floor = store.query_logs(&q).await.expect("查询");
        assert_eq!(floor.total, 2, "WARN + ERROR 都要在，INFO 不能在");
        let mut levels: Vec<&str> = floor.records.iter().map(|r| r.level.as_str()).collect();
        levels.sort_unstable();
        assert_eq!(levels, vec!["ERROR", "WARN"]);

        // 精确 level 与下限同时给：只认精确（下限条件不叠加）
        let mut exact = query("audit.sql", None);
        exact.level = Some(LogLevel::Error);
        exact.level_min = Some(LogLevel::Trace);
        let (sql, params) = store.build_where_clause(&exact);
        assert_eq!(sql, "WHERE level = ?1 AND target LIKE ?2", "{sql}");
        assert_eq!(params, vec!["ERROR", "%audit.sql%"]);

        let _ = std::fs::remove_dir_all(dir);
    }
}

