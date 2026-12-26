//! 洞察持久化存储（DuckDB 侧，正文）
//!
//! 管理洞察快照的 JSON 正文。数据存储在项目的 `analytics.duckdb` 中。
//!
//! 版本化：每条记录包含 version_id / parent_version_id / checksum，
//! 支持历史版本链和快照对比。
//!
//! 三类正文：**列快照**（已实现）、**表质量报告**与 **Schema 报告**（Phase 4 预留，
//! 表已由迁移建好，当前无写入者）。
//!
//! 存储防护：
//! - 每列最多保留 MAX_VERSIONS_PER_COLUMN (100) 个版本
//! - 支持按天数清理过期快照 (cleanup_older_than)
//! - 提供存储用量查询
//!
//! 归属变更（M8 Phase 0 / 0.2）：本文件自 `engine/src/persistence/insight_store.rs` 迁入。
//! 它持有的是**洞察领域**的持久化，不是通用仓储；engine 只提供项目库连接与迁移。

use std::sync::Arc;

use uuid::Uuid;

use shared::error::{CommonError, CoreError, StorageError};

use crate::model::types::ColumnInsightFull;
use engine::persistence::project_db::{ProjectDatabaseManager, ProjectDuckdbConnection};

const MAX_VERSIONS_PER_COLUMN: usize = 100;

const COLUMN_SNAPSHOTS_TABLE: &str = "insight_column_snapshots";
const TABLE_REPORTS_TABLE: &str = "insight_table_reports";
const SCHEMA_REPORTS_TABLE: &str = "insight_schema_reports";

fn framework_table(conn: &duckdb::Connection, table: &str) -> String {
    ProjectDatabaseManager::framework_table(conn, table)
}

// ==================== 列洞察快照存储 ====================

pub struct InsightColumnStore {
    duckdb: Arc<ProjectDuckdbConnection>,
}

impl InsightColumnStore {
    pub fn new(duckdb: Arc<ProjectDuckdbConnection>) -> Self {
        Self { duckdb }
    }

    pub async fn save_snapshot(
        &self,
        insight: &ColumnInsightFull,
        parent_version_id: Option<&str>,
    ) -> Result<(String, String), CoreError> {
        let column_name = insight.stats.column_name.clone();
        let data_type = insight.stats.data_type.clone();

        let existing_count = self.count_versions(&column_name).await?;
        if existing_count >= MAX_VERSIONS_PER_COLUMN {
            self.evict_oldest_version(&column_name, existing_count - MAX_VERSIONS_PER_COLUMN + 1)
                .await?;
        }

        let snapshot_id = Uuid::new_v4().to_string();
        let version_id = Uuid::new_v4().to_string();
        let stats_json = serde_json::to_string(insight).map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "Serialize insight failed: {}",
                e
            )))
        })?;
        let checksum = sha256_hex(&stats_json);

        let duckdb_conn = self.duckdb.acquire().await?;
        let mut guard = duckdb_conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General(
                "DuckDB connection is closed".to_string(),
            ))
        })?;

        let table = framework_table(conn, COLUMN_SNAPSHOTS_TABLE);
        conn.execute(
            &format!(
                "INSERT INTO {table} (snapshot_id, column_name, data_type, stats_json, version_id, parent_version_id, checksum, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)"
            ),
            duckdb::params![
                &snapshot_id,
                &column_name,
                &data_type,
                &stats_json,
                &version_id,
                &parent_version_id.map(|s| s.to_string()),
                &checksum,
            ],
        ).map_err(|e| CoreError::storage(StorageError::Persistence {
            store: "duckdb".to_string(),
            operation: "save_insight_snapshot".to_string(),
            reason: e.to_string(),
        }))?;

        Ok((snapshot_id.clone(), version_id))
    }

    pub async fn get_latest_snapshot(
        &self,
        column_name: &str,
    ) -> Result<Option<ColumnInsightFull>, CoreError> {
        let duckdb_conn = self.duckdb.acquire().await?;
        let mut guard = duckdb_conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General(
                "DuckDB connection is closed".to_string(),
            ))
        })?;

        let table = framework_table(conn, COLUMN_SNAPSHOTS_TABLE);
        let result: Option<String> = conn
            .query_row(
                &format!(
                    "SELECT stats_json FROM {table} \
                 WHERE column_name = ? ORDER BY created_at DESC, rowid DESC LIMIT 1"
                ),
                duckdb::params![column_name],
                |row| row.get(0),
            )
            .ok()
            .flatten();

        match result {
            Some(json) => {
                let insight: ColumnInsightFull = serde_json::from_str(&json).map_err(|e| {
                    CoreError::common(CommonError::General(format!(
                        "Deserialize insight failed: {}",
                        e
                    )))
                })?;
                Ok(Some(insight))
            }
            None => Ok(None),
        }
    }

    pub async fn get_history(
        &self,
        column_name: &str,
        limit: Option<usize>,
    ) -> Result<Vec<InsightVersionEntry>, CoreError> {
        let duckdb_conn = self.duckdb.acquire().await?;
        let mut guard = duckdb_conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General(
                "DuckDB connection is closed".to_string(),
            ))
        })?;

        let limit_val = limit.unwrap_or(20) as i64;
        let table = framework_table(conn, COLUMN_SNAPSHOTS_TABLE);
        let mut stmt = conn.prepare(
            // `created_at` 是 TIMESTAMP：duckdb-rs 不能把 Timestamp 列直接读成 String，
            // 故在 SQL 侧显式 CAST。不这样做的话行级读取会报错，而错误一旦被
            // 下游 `filter_map(|r| r.ok())` 吞掉，历史列表会**静默返回空**。
            &format!(
                "SELECT snapshot_id, column_name, data_type, stats_json, version_id, parent_version_id, checksum, CAST(created_at AS VARCHAR)
                 FROM {table} WHERE column_name = ? ORDER BY created_at DESC, rowid DESC LIMIT ?"
            )
        ).map_err(|e| CoreError::storage(StorageError::Persistence {
            store: "duckdb".to_string(),
            operation: "get_insight_history".to_string(),
            reason: e.to_string(),
        }))?;

        let entries: Vec<InsightVersionEntry> = stmt
            .query_map(duckdb::params![column_name, limit_val], |row| {
                Ok(InsightVersionEntry {
                    snapshot_id: row.get(0)?,
                    column_name: row.get(1)?,
                    data_type: row.get(2)?,
                    stats_json: row.get::<_, String>(3)?,
                    version_id: row.get(4)?,
                    parent_version_id: row.get(5)?,
                    checksum: row.get(6)?,
                    created_at: row.get::<_, String>(7)?,
                })
            })
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "duckdb".to_string(),
                    operation: "query_insight_history".to_string(),
                    reason: e.to_string(),
                })
            })?
            // 逐行错误**向上抛**，不用 filter_map 丢弃：历史列表静默少行
            // 比报错难查得多（同一个错误会表现为「历史一直是空的」）。
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "duckdb".to_string(),
                    operation: "read_insight_history_row".to_string(),
                    reason: e.to_string(),
                })
            })?;

        Ok(entries)
    }

    pub async fn get_snapshot_by_version(
        &self,
        version_id: &str,
    ) -> Result<Option<ColumnInsightFull>, CoreError> {
        let duckdb_conn = self.duckdb.acquire().await?;
        let mut guard = duckdb_conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General(
                "DuckDB connection is closed".to_string(),
            ))
        })?;

        let table = framework_table(conn, COLUMN_SNAPSHOTS_TABLE);
        let result: Option<String> = conn
            .query_row(
                &format!("SELECT stats_json FROM {table} WHERE version_id = ?"),
                duckdb::params![version_id],
                |row| row.get(0),
            )
            .ok()
            .flatten();

        match result {
            Some(json) => {
                let insight: ColumnInsightFull = serde_json::from_str(&json).map_err(|e| {
                    CoreError::common(CommonError::General(format!(
                        "Deserialize insight failed: {}",
                        e
                    )))
                })?;
                Ok(Some(insight))
            }
            None => Ok(None),
        }
    }

    pub async fn delete_snapshot(&self, snapshot_id: &str) -> Result<(), CoreError> {
        let duckdb_conn = self.duckdb.acquire().await?;
        let mut guard = duckdb_conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General(
                "DuckDB connection is closed".to_string(),
            ))
        })?;

        let table = framework_table(conn, COLUMN_SNAPSHOTS_TABLE);
        conn.execute(
            &format!("DELETE FROM {table} WHERE snapshot_id = ?"),
            duckdb::params![snapshot_id],
        )
        .map_err(|e| {
            CoreError::storage(StorageError::Persistence {
                store: "duckdb".to_string(),
                operation: "delete_insight_snapshot".to_string(),
                reason: e.to_string(),
            })
        })?;

        Ok(())
    }

    // ═══════════════════ 存储防护 ═══════════════════

    /// 统计某列的版本总数
    pub async fn count_versions(&self, column_name: &str) -> Result<usize, CoreError> {
        let duckdb_conn = self.duckdb.acquire().await?;
        let mut guard = duckdb_conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General(
                "DuckDB connection is closed".to_string(),
            ))
        })?;

        let table = framework_table(conn, COLUMN_SNAPSHOTS_TABLE);
        let count: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE column_name = ?"),
                duckdb::params![column_name],
                |row| row.get(0),
            )
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "duckdb".to_string(),
                    operation: "count_versions".to_string(),
                    reason: e.to_string(),
                })
            })?;

        Ok(count as usize)
    }

    /// 淘汰指定列最旧的 N 个版本（版本链保持不变）
    async fn evict_oldest_version(&self, column_name: &str, count: usize) -> Result<(), CoreError> {
        if count == 0 {
            return Ok(());
        }

        let duckdb_conn = self.duckdb.acquire().await?;
        let mut guard = duckdb_conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General(
                "DuckDB connection is closed".to_string(),
            ))
        })?;

        let table = framework_table(conn, COLUMN_SNAPSHOTS_TABLE);
        conn.execute(
            &format!(
                "DELETE FROM {table} WHERE snapshot_id IN (
                    SELECT snapshot_id FROM {table}
                    WHERE column_name = ? ORDER BY created_at ASC LIMIT ?
                )"
            ),
            duckdb::params![column_name, count as i64],
        )
        .map_err(|e| {
            CoreError::storage(StorageError::Persistence {
                store: "duckdb".to_string(),
                operation: "evict_oldest_version".to_string(),
                reason: e.to_string(),
            })
        })?;

        Ok(())
    }

    /// 清理 N 天前的洞察快照
    ///
    /// 返回清理的条目数
    pub async fn cleanup_older_than(&self, days: i64) -> Result<i64, CoreError> {
        let duckdb_conn = self.duckdb.acquire().await?;
        let mut guard = duckdb_conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General(
                "DuckDB connection is closed".to_string(),
            ))
        })?;

        // 天数直接拼进 SQL：**DuckDB 不允许在 `INTERVAL ? DAY` 里用绑定参数**
        // （实测报 `Parser Error: syntax error at or near "?"`——这段代码自迁入以来
        // 一次也没跑通过，是「清理旧快照」这条路径的首个真调用才发现）。
        // 插入的只能是 `i64`（不是字符串），没有注入面。
        let table = framework_table(conn, COLUMN_SNAPSHOTS_TABLE);
        let deleted = conn
            .execute(
                &format!(
                    "DELETE FROM {table}
                     WHERE created_at < (CURRENT_TIMESTAMP - INTERVAL {days} DAY)"
                ),
                [],
            )
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "duckdb".to_string(),
                    operation: "cleanup_older_than".to_string(),
                    reason: e.to_string(),
                })
            })?;

        Ok(deleted as i64)
    }

    /// 获取存储用量统计
    pub async fn get_storage_stats(&self) -> Result<InsightStorageStats, CoreError> {
        let duckdb_conn = self.duckdb.acquire().await?;
        let mut guard = duckdb_conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General(
                "DuckDB connection is closed".to_string(),
            ))
        })?;

        let table = framework_table(conn, COLUMN_SNAPSHOTS_TABLE);
        let total_count: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap_or(0);

        let unique_columns: i64 = conn
            .query_row(
                &format!("SELECT COUNT(DISTINCT column_name) FROM {table}"),
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);

        let total_size_approx: f64 = conn
            .query_row(
                &format!("SELECT COALESCE(SUM(LENGTH(stats_json)), 0)::DOUBLE FROM {table}"),
                [],
                |row| row.get(0),
            )
            .unwrap_or(0.0);

        Ok(InsightStorageStats {
            total_snapshots: total_count as usize,
            unique_columns: unique_columns as usize,
            total_size_bytes: total_size_approx,
            total_size_display: format_storage_size(total_size_approx),
        })
    }
}

// ==================== 历史版本条目 ====================

#[derive(Debug, Clone, serde::Serialize)]
pub struct InsightVersionEntry {
    pub snapshot_id: String,
    pub column_name: String,
    pub data_type: Option<String>,
    pub stats_json: String,
    pub version_id: String,
    pub parent_version_id: Option<String>,
    pub checksum: String,
    pub created_at: String,
}

impl InsightVersionEntry {
    pub fn parse_insight(&self) -> Result<ColumnInsightFull, CoreError> {
        serde_json::from_str(&self.stats_json).map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "Parse insight from version entry failed: {}",
                e
            )))
        })
    }
}

// ==================== 存储用量统计 ====================

#[derive(Debug, Clone, serde::Serialize)]
pub struct InsightStorageStats {
    pub total_snapshots: usize,
    pub unique_columns: usize,
    pub total_size_bytes: f64,
    pub total_size_display: String,
}

// ==================== 表探查报告存储（Phase 2 预留） ====================

pub struct InsightTableReportStore {
    duckdb: Arc<ProjectDuckdbConnection>,
}

impl InsightTableReportStore {
    pub fn new(duckdb: Arc<ProjectDuckdbConnection>) -> Self {
        Self { duckdb }
    }

    pub async fn save_table_quality(
        &self,
        table_name: &str,
        report_json: &str,
    ) -> Result<(), CoreError> {
        let duckdb_conn = self.duckdb.acquire().await?;
        let mut guard = duckdb_conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General("DuckDB connection is closed".into()))
        })?;
        let table = framework_table(conn, TABLE_REPORTS_TABLE);
        conn.execute(
            &format!(
                "CREATE TABLE IF NOT EXISTS {table} \
                 (table_name TEXT PRIMARY KEY, report_json TEXT, saved_at TEXT)"
            ),
            [],
        )
        .map_err(|e| {
            CoreError::storage(StorageError::write(
                TABLE_REPORTS_TABLE,
                format!("Failed to create {TABLE_REPORTS_TABLE}: {}", e),
            ))
        })?;
        conn.execute(
            &format!(
                "INSERT OR REPLACE INTO {table} \
                 (table_name, report_json, saved_at) VALUES (?, ?, CURRENT_TIMESTAMP)"
            ),
            duckdb::params![table_name, report_json],
        )
        .map_err(|e| {
            CoreError::storage(StorageError::write(
                "insight_table_reports",
                format!("Failed to save table quality: {}", e),
            ))
        })?;
        Ok(())
    }

    pub async fn load_table_quality(&self, table_name: &str) -> Result<Option<String>, CoreError> {
        let duckdb_conn = self.duckdb.acquire().await?;
        let mut guard = duckdb_conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General("DuckDB connection is closed".into()))
        })?;
        let table = framework_table(conn, TABLE_REPORTS_TABLE);
        let result: Option<String> = conn
            .query_row(
                &format!("SELECT report_json FROM {table} WHERE table_name = ?"),
                duckdb::params![table_name],
                |row| row.get(0),
            )
            .ok()
            .flatten();
        Ok(result)
    }
}

// ==================== Schema 洞察报告存储（Phase 3 预留） ====================

pub struct InsightSchemaReportStore {
    duckdb: Arc<ProjectDuckdbConnection>,
}

impl InsightSchemaReportStore {
    pub fn new(duckdb: Arc<ProjectDuckdbConnection>) -> Self {
        Self { duckdb }
    }

    pub async fn save_schema_insight(
        &self,
        schema_name: &str,
        report_json: &str,
    ) -> Result<(), CoreError> {
        let duckdb_conn = self.duckdb.acquire().await?;
        let mut guard = duckdb_conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General("DuckDB connection is closed".into()))
        })?;
        let table = framework_table(conn, SCHEMA_REPORTS_TABLE);
        conn.execute(
            &format!(
                "CREATE TABLE IF NOT EXISTS {table} \
                 (schema_name TEXT PRIMARY KEY, report_json TEXT, saved_at TEXT)"
            ),
            [],
        )
        .map_err(|e| {
            CoreError::storage(StorageError::write(
                SCHEMA_REPORTS_TABLE,
                format!("Failed to create {SCHEMA_REPORTS_TABLE}: {}", e),
            ))
        })?;
        conn.execute(
            &format!(
                "INSERT OR REPLACE INTO {table} \
                 (schema_name, report_json, saved_at) VALUES (?, ?, CURRENT_TIMESTAMP)"
            ),
            duckdb::params![schema_name, report_json],
        )
        .map_err(|e| {
            CoreError::storage(StorageError::write(
                "insight_schema_reports",
                format!("Failed to save schema insight: {}", e),
            ))
        })?;
        Ok(())
    }

    pub async fn load_schema_insight(
        &self,
        schema_name: &str,
    ) -> Result<Option<String>, CoreError> {
        let duckdb_conn = self.duckdb.acquire().await?;
        let mut guard = duckdb_conn.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            CoreError::common(CommonError::General("DuckDB connection is closed".into()))
        })?;
        let table = framework_table(conn, SCHEMA_REPORTS_TABLE);
        let result: Option<String> = conn
            .query_row(
                &format!("SELECT report_json FROM {table} WHERE schema_name = ?"),
                duckdb::params![schema_name],
                |row| row.get(0),
            )
            .ok()
            .flatten();
        Ok(result)
    }
}

// ==================== 统一洞察存储门面 ====================

pub struct InsightStorage {
    pub columns: InsightColumnStore,
    pub tables: InsightTableReportStore,
    pub schemas: InsightSchemaReportStore,
}

impl InsightStorage {
    pub fn new(duckdb: Arc<ProjectDuckdbConnection>) -> Self {
        Self {
            columns: InsightColumnStore::new(duckdb.clone()),
            tables: InsightTableReportStore::new(duckdb.clone()),
            schemas: InsightSchemaReportStore::new(duckdb),
        }
    }
}

// ==================== 工具函数 ====================

/// 画像正文的 SHA256（「内容是否变化」的判据）。
///
/// 公开给洞察侧的装配层与索引复用：同一算法若在多处各写一份，
/// 一旦有一处改了算法（如加盐 / 换编码），版本比对就会静默失效。
pub fn snapshot_checksum(insight: &ColumnInsightFull) -> Result<String, CoreError> {
    let json = serde_json::to_string(insight).map_err(|e| {
        CoreError::common(CommonError::General(format!(
            "Serialize insight for checksum failed: {}",
            e
        )))
    })?;
    Ok(sha256_hex(&json))
}

fn sha256_hex(input: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn format_storage_size(bytes: f64) -> String {
    if bytes < 1024.0 {
        format!("{} B", bytes as u64)
    } else if bytes < 1024.0 * 1024.0 {
        format!("{:.1} KB", bytes / 1024.0)
    } else if bytes < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", bytes / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes / (1024.0 * 1024.0 * 1024.0))
    }
}
