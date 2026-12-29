//! SQL 执行历史的落库载体（作用域：全局库 / 项目库）。
//!
//! ## 为什么不再用 JSON
//!
//! 旧载体是 `<RDS_HOME>/data/sql_history.json`：全量载入内存、每次执行整文件重写（非原子）、
//! 全局上限 500 条，且**没有任何作用域概念**——项目 A 与项目 B 共用一份。
//! 本模块把历史改成两处 SQLite 表，按**执行器连接的归属**各记各的：
//!
//! - `P_` 连接（项目连接）→ `{项目}/.RSmeta/project.db` 的 `sql_history`
//! - `G_` / `conn-` 连接（全局连接）→ `{系统}/global.db` 的 `sql_history`，`project_id` 只记来源
//!
//! ## 与 `project_store` 的关系
//!
//! 项目库里本来就有一张 `sql_history`（`project_store.rs` 建表）。本模块**沿用同一张表**：
//! 老列（`sql_text` / `execution_time_ms` / `rows_affected` / `error_message` /
//! `is_favorite` / `created_at`）保留，按需补新列；读取一律走新列，老列为空时按"不知道"处理。
//! 项目库里那套 `save_sql_history` / `get_sql_history` 已删（零调用，且只认老列）——
//! 项目库历史的**唯一**写入口就是本模块。
//!
//! ## 同步 API
//!
//! 与 `workbench_context_store` 同一口径：自建短命 rusqlite 连接，不持有异步池；
//! 不能在 tokio 运行时里调用（生产调用点在 GPUI 主线程 / 建连线程之外）。

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

use crate::persistence::history_store::{HistoryFilter, SqlHistoryEntry, SqlHistoryRecord};
use crate::persistence::id_prefix;
use shared::error::{CoreError, StorageError};

/// 项目库历史容量（每项目；`is_favorite = 1` 不裁）。
pub const PROJECT_HISTORY_LIMIT: usize = 2000;
/// 全局库历史容量（所有项目合计；`is_favorite = 1` 不裁）。
///
/// 旧 JSON 上限是 500（全局共用）—— 改成按作用域分账后总量可以放大，
/// 但仍是**有限**的：历史是便利数据，不是资产。
pub const GLOBAL_HISTORY_LIMIT: usize = 20000;

/// 一条历史行（落库形态）。
///
/// 对外形状是 `history_store::SqlHistoryRecord`（服务层读的就是它），这里多两列落库才需要的信息
/// （`project_id` 归属、`is_favorite` 收藏豁免裁剪），所以不复用同一个结构体。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRow {
    pub id: String,
    /// 来源项目（只在全局库有意义；项目库恒为空串）
    pub project_id: String,
    pub connection_id: String,
    pub db_type: String,
    pub driver_id: String,
    pub sql: String,
    pub channel: String,
    pub sources: String,
    pub lineage: String,
    pub success: bool,
    pub error_message: String,
    pub rows_returned: Option<u64>,
    pub rows_affected: Option<u64>,
    pub duration_ms: u64,
    pub is_favorite: bool,
    pub created_at_ms: u64,
}

impl HistoryRow {
    pub fn new(
        id: impl Into<String>,
        connection_id: impl Into<String>,
        sql: impl Into<String>,
        created_at_ms: u64,
    ) -> Self {
        Self {
            id: id.into(),
            project_id: String::new(),
            connection_id: connection_id.into(),
            db_type: String::new(),
            driver_id: String::new(),
            sql: sql.into(),
            channel: String::new(),
            sources: String::new(),
            lineage: String::new(),
            success: false,
            error_message: String::new(),
            rows_returned: None,
            rows_affected: None,
            duration_ms: 0,
            is_favorite: false,
            created_at_ms,
        }
    }

    /// 落库行 → 对外形状（面板 / `HistoryPort` 认的那个 `SqlHistoryRecord`）。
    ///
    /// 空串按"不知道"给 `None`：老列没有 NOT NULL，空串不等于"连接叫空名字"。
    pub fn into_record(self) -> SqlHistoryRecord {
        fn some(s: String) -> Option<String> {
            let s = s.trim().to_string();
            if s.is_empty() || s == "unknown" {
                None
            } else {
                Some(s)
            }
        }
        SqlHistoryRecord {
            id: self.id,
            sql: self.sql,
            conn_id: some(self.connection_id),
            db_type: some(self.db_type),
            channel: some(self.channel),
            sources: some(self.sources),
            lineage: some(self.lineage),
            driver_id: some(self.driver_id),
            executed_at: chrono::DateTime::from_timestamp((self.created_at_ms / 1000) as i64, 0)
                .unwrap_or_else(chrono::Utc::now),
            duration_ms: Some(self.duration_ms),
            success: Some(self.success),
            error_message: some(self.error_message),
            rows_affected: self.rows_affected,
            rows_returned: self.rows_returned,
            is_favorite: self.is_favorite,
        }
    }

    /// 从执行侧写入口（`SqlHistoryEntry`）造一行；`id` / 时间戳由调用方给。
    pub fn from_entry(
        id: impl Into<String>,
        sql: &str,
        entry: &SqlHistoryEntry,
        created_at_ms: u64,
    ) -> Self {
        let mut row = Self::new(
            id,
            entry.conn_id.clone().unwrap_or_default(),
            sql,
            created_at_ms,
        );
        row.db_type = entry.db_type.clone().unwrap_or_default();
        row.driver_id = entry.driver_id.clone().unwrap_or_default();
        row.channel = entry.channel.clone().unwrap_or_default();
        row.sources = entry.sources.clone().unwrap_or_default();
        row.lineage = entry.lineage.clone().unwrap_or_default();
        row.success = entry.success;
        row.error_message = entry
            .error_message
            .clone()
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| {
                if entry.success {
                    String::new()
                } else {
                    "unknown error".to_string()
                }
            });
        row.rows_returned = entry.rows_returned;
        row.rows_affected = entry.rows_affected;
        row.duration_ms = entry.elapsed_ms;
        row
    }
}

/// 历史落点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryScope {
    /// 全局库（`{系统}/global.db`）
    Global,
    /// 项目库（`{项目}/.RSmeta/project.db`）
    Project,
}

impl HistoryScope {
    /// 执行器连接的归属决定历史落点：`P_` → 项目，其余（`G_` / `conn-` / 未知）→ 全局。
    ///
    /// 未知前缀落全局而不是报错：历史不该因为一条脏连接 ID 丢掉，宁可记在全局。
    pub fn of_connection(conn_id: &str) -> Self {
        if id_prefix::uses_project_storage(conn_id) {
            Self::Project
        } else {
            Self::Global
        }
    }
}

/// 读取列集（顺序与 [`row_from`] 的下标一一对应）。
const HISTORY_COLUMNS: &str = "id, project_id, connection_id, db_type, driver_id, sql_text,
                              channel, sources, lineage, success, error_message, rows_returned,
                              rows_affected, duration_ms, is_favorite, created_at_ms";

/// 行映射：一处定义，`recent` / 按连接 / 按条件查询共用。
fn row_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryRow> {
    Ok(HistoryRow {
        id: text(r, 0),
        project_id: text(r, 1),
        connection_id: text(r, 2),
        db_type: text(r, 3),
        driver_id: text(r, 4),
        sql: text(r, 5),
        channel: text(r, 6),
        sources: text(r, 7),
        lineage: text(r, 8),
        success: r.get::<_, Option<i64>>(9)?.unwrap_or(0) != 0,
        error_message: text(r, 10),
        rows_returned: r.get::<_, Option<i64>>(11)?.map(|n| n as u64),
        rows_affected: r.get::<_, Option<i64>>(12)?.map(|n| n as u64),
        duration_ms: r.get::<_, i64>(13).unwrap_or(0) as u64,
        is_favorite: r.get::<_, i64>(14).unwrap_or(0) != 0,
        created_at_ms: r.get::<_, i64>(15).unwrap_or(0) as u64,
    })
}

/// SQL 历史存储（持有一个 SQLite 连接）。
pub struct SqlHistoryStore {
    conn: Connection,
    scope: HistoryScope,
}

impl SqlHistoryStore {
    /// 打开全局库。
    pub fn open_global() -> Result<Self, CoreError> {
        let path = crate::persistence::get_global_db_path()?;
        Self::open_at(path, HistoryScope::Global)
    }

    /// 打开项目库（`{项目}/.RSmeta/project.db`）。
    pub fn open_project(root: &Path) -> Result<Self, CoreError> {
        let path = root
            .join(crate::persistence::connection_org_store::RS_META_DIR_NAME)
            .join(crate::persistence::connection_org_store::PROJECT_DB_NAME);
        Self::open_at(path, HistoryScope::Project)
    }

    /// 打开指定路径（测试注入 / 多环境）。
    pub fn open_at(path: PathBuf, scope: HistoryScope) -> Result<Self, CoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io_err)?;
        }
        let conn = Connection::open(&path).map_err(|e| storage_err("open_history_store", e))?;
        let store = Self { conn, scope };
        store.ensure_tables()?;
        Ok(store)
    }

    pub fn scope(&self) -> HistoryScope {
        self.scope
    }

    fn ensure_tables(&self) -> Result<(), CoreError> {
        // 新库直接建全列；老项目库已有同表 → IF NOT EXISTS 不动，随后逐列补。
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS sql_history (
                    id             TEXT PRIMARY KEY,
                    project_id     TEXT NOT NULL DEFAULT '',
                    connection_id  TEXT NOT NULL DEFAULT '',
                    db_type        TEXT NOT NULL DEFAULT '',
                    driver_id      TEXT NOT NULL DEFAULT '',
                    sql_text       TEXT NOT NULL,
                    channel        TEXT NOT NULL DEFAULT '',
                    sources        TEXT NOT NULL DEFAULT '',
                    lineage        TEXT NOT NULL DEFAULT '',
                    success        INTEGER NOT NULL DEFAULT 0,
                    error_message  TEXT NOT NULL DEFAULT '',
                    rows_returned  INTEGER,
                    rows_affected  INTEGER,
                    duration_ms    INTEGER NOT NULL DEFAULT 0,
                    is_favorite    INTEGER NOT NULL DEFAULT 0,
                    created_at     TEXT,
                    execution_time_ms INTEGER,
                    created_at_ms  INTEGER NOT NULL DEFAULT 0
                );",
            )
            .map_err(|e| storage_err("create_sql_history", e))?;
        // 老表补列（项目库那张建于 2026-10 之前，只有 8 列）。必须早于建索引：
        // 老表没有 created_at_ms，先建索引会直接 "no such column"。
        for (name, decl) in [
            ("project_id", "TEXT NOT NULL DEFAULT ''"),
            ("db_type", "TEXT NOT NULL DEFAULT ''"),
            ("driver_id", "TEXT NOT NULL DEFAULT ''"),
            ("channel", "TEXT NOT NULL DEFAULT ''"),
            ("sources", "TEXT NOT NULL DEFAULT ''"),
            ("lineage", "TEXT NOT NULL DEFAULT ''"),
            ("success", "INTEGER NOT NULL DEFAULT 0"),
            ("rows_returned", "INTEGER"),
            ("duration_ms", "INTEGER NOT NULL DEFAULT 0"),
            ("created_at_ms", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            self.ensure_column(name, decl)?;
        }
        self.conn
            .execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_sql_history_created
                    ON sql_history (created_at_ms DESC);
                CREATE INDEX IF NOT EXISTS idx_sql_history_conn
                    ON sql_history (connection_id, created_at_ms DESC);",
            )
            .map_err(|e| storage_err("index_sql_history", e))?;
        Ok(())
    }

    fn ensure_column(&self, name: &str, decl: &str) -> Result<(), CoreError> {
        if self.column_present(name)? {
            return Ok(());
        }
        let sql = format!("ALTER TABLE sql_history ADD COLUMN {name} {decl}");
        self.conn
            .execute(&sql, [])
            .map_err(|e| storage_err("add_sql_history_column", e))?;
        Ok(())
    }

    fn column_present(&self, name: &str) -> Result<bool, CoreError> {
        let mut stmt = self
            .conn
            .prepare("PRAGMA table_info(sql_history)")
            .map_err(|e| storage_err("pragma_sql_history", e))?;
        let mut rows = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| storage_err("pragma_sql_history_rows", e))?;
        while let Some(found) = rows
            .next()
            .transpose()
            .map_err(|e| storage_err("pragma_sql_history_next", e))?
        {
            if found == name {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 写一条（同 id 覆盖），随后按作用域容量裁剪。
    pub fn record(&self, row: &HistoryRow) -> Result<(), CoreError> {
        let project_id = if self.scope == HistoryScope::Global {
            row.project_id.as_str()
        } else {
            // 项目库里记来源没有意义（整个库就是一个项目）
            ""
        };
        self.conn
            .execute(
                "INSERT INTO sql_history
                    (id, project_id, connection_id, db_type, driver_id, sql_text,
                     channel, sources, lineage, success, error_message, rows_returned,
                     rows_affected, duration_ms, is_favorite, created_at, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                         strftime('%Y-%m-%dT%H:%M:%SZ', ?16 / 1000, 'unixepoch'),
                         ?16)
                 ON CONFLICT(id) DO UPDATE SET
                    project_id = excluded.project_id,
                    connection_id = excluded.connection_id,
                    db_type = excluded.db_type,
                    driver_id = excluded.driver_id,
                    sql_text = excluded.sql_text,
                    channel = excluded.channel,
                    sources = excluded.sources,
                    lineage = excluded.lineage,
                    success = excluded.success,
                    error_message = excluded.error_message,
                    rows_returned = excluded.rows_returned,
                    rows_affected = excluded.rows_affected,
                    duration_ms = excluded.duration_ms,
                    is_favorite = excluded.is_favorite,
                    created_at_ms = excluded.created_at_ms",
                params![
                    row.id,
                    project_id,
                    row.connection_id,
                    row.db_type,
                    row.driver_id,
                    row.sql,
                    row.channel,
                    row.sources,
                    row.lineage,
                    row.success as i64,
                    row.error_message,
                    row.rows_returned.map(|n| n as i64),
                    row.rows_affected.map(|n| n as i64),
                    row.duration_ms as i64,
                    row.is_favorite as i64,
                    row.created_at_ms as i64,
                ],
            )
            .map_err(|e| storage_err("record_sql_history", e))?;
        self.trim()?;
        Ok(())
    }

    /// 最近 N 条（新 → 旧）。
    pub fn recent(&self, limit: usize) -> Result<Vec<HistoryRow>, CoreError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, project_id, connection_id, db_type, driver_id, sql_text,
                        channel, sources, lineage, success, error_message, rows_returned,
                        rows_affected, duration_ms, is_favorite, created_at_ms
                 FROM sql_history
                 ORDER BY created_at_ms DESC, rowid DESC
                 LIMIT ?1",
            )
            .map_err(|e| storage_err("prepare_recent_history", e))?;
        let rows = stmt
            .query_map(params![limit as i64], row_from)
            .map_err(|e| storage_err("query_recent_history", e))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| storage_err("collect_recent_history", e))
    }

    /// 按连接过滤的最近 N 条。
    pub fn recent_for_connection(
        &self,
        conn_id: &str,
        limit: usize,
    ) -> Result<Vec<HistoryRow>, CoreError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, project_id, connection_id, db_type, driver_id, sql_text,
                        channel, sources, lineage, success, error_message, rows_returned,
                        rows_affected, duration_ms, is_favorite, created_at_ms
                 FROM sql_history
                 WHERE connection_id = ?1
                 ORDER BY created_at_ms DESC, rowid DESC
                 LIMIT ?2",
            )
            .map_err(|e| storage_err("prepare_conn_history", e))?;
        let rows = stmt
            .query_map(params![conn_id, limit as i64], row_from)
            .map_err(|e| storage_err("query_conn_history", e))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| storage_err("collect_conn_history", e))
    }

    /// 删一条；返回是否真删到。
    pub fn remove(&self, id: &str) -> Result<bool, CoreError> {
        let affected = self
            .conn
            .execute("DELETE FROM sql_history WHERE id = ?1", params![id])
            .map_err(|e| storage_err("remove_sql_history", e))?;
        Ok(affected > 0)
    }

    /// 清空（含收藏）。
    pub fn clear(&self) -> Result<(), CoreError> {
        self.conn
            .execute("DELETE FROM sql_history", [])
            .map_err(|e| storage_err("clear_sql_history", e))?;
        Ok(())
    }

    /// 收藏开关（收藏行永不参与容量裁剪）。
    pub fn set_favorite(&self, id: &str, on: bool) -> Result<bool, CoreError> {
        let affected = self
            .conn
            .execute(
                "UPDATE sql_history SET is_favorite = ?2 WHERE id = ?1",
                params![id, on as i64],
            )
            .map_err(|e| storage_err("favorite_sql_history", e))?;
        Ok(affected > 0)
    }

    /// 是否存在（测试与"收藏后不裁"用例用）。
    pub fn contains(&self, id: &str) -> Result<bool, CoreError> {
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM sql_history WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| storage_err("contains_sql_history", e))?;
        Ok(found.is_some())
    }

    fn capacity(&self) -> usize {
        match self.scope {
            HistoryScope::Global => GLOBAL_HISTORY_LIMIT,
            HistoryScope::Project => PROJECT_HISTORY_LIMIT,
        }
    }

    fn trim(&self) -> Result<(), CoreError> {
        self.trim_to(self.capacity())
    }

    /// 裁到 `limit` 条：保留最新，收藏行不裁。
    ///
    /// `limit` 可注入（测试不必插 2001 行）。
    pub fn trim_to(&self, limit: usize) -> Result<(), CoreError> {
        self.conn
            .execute(
                "DELETE FROM sql_history
                  WHERE is_favorite = 0
                    AND id NOT IN (
                        SELECT id FROM sql_history
                         ORDER BY created_at_ms DESC, rowid DESC
                         LIMIT ?1
                    )",
                params![limit as i64],
            )
            .map_err(|e| storage_err("trim_sql_history", e))?;
        Ok(())
    }

    /// 按条件分页（新 → 旧）。筛选维度与旧 JSON 版 `HistoryFilter` 同名同义，
    /// 单条正则/大小写口径交给 SQLite 的 `LIKE`（ASCII 不区分大小写，与旧版一致）。
    pub fn query(
        &self,
        filter: &HistoryFilter,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<HistoryRow>, CoreError> {
        self.query_inner(None, filter, limit, offset)
    }

    fn query_inner(
        &self,
        project_filter: Option<&str>,
        filter: &HistoryFilter,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<HistoryRow>, CoreError> {
        let mut sql = format!("SELECT {HISTORY_COLUMNS} FROM sql_history WHERE 1 = 1");
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        if let Some(project_id) = project_filter {
            sql.push_str(" AND IFNULL(project_id, '') = ?");
            args.push(Box::new(project_id.to_string()));
        }
        if let Some(db_type) = &filter.db_type {
            sql.push_str(" AND IFNULL(db_type, '') = ?");
            args.push(Box::new(db_type.clone()));
        }
        if let Some(driver_id) = &filter.driver_id {
            sql.push_str(" AND IFNULL(driver_id, '') = ?");
            args.push(Box::new(driver_id.clone()));
        }
        if let Some(conn_id) = &filter.connection_id {
            sql.push_str(" AND IFNULL(connection_id, '') = ?");
            args.push(Box::new(conn_id.clone()));
        }
        if filter.success_only {
            sql.push_str(" AND IFNULL(success, 0) != 0");
        }
        if filter.failed_only {
            sql.push_str(" AND IFNULL(success, 0) = 0");
        }
        if filter.favorites_only {
            sql.push_str(" AND IFNULL(is_favorite, 0) != 0");
        }
        if let Some(start) = filter.start_time {
            sql.push_str(" AND IFNULL(created_at_ms, 0) >= ?");
            args.push(Box::new(start as i64));
        }
        if let Some(end) = filter.end_time {
            sql.push_str(" AND IFNULL(created_at_ms, 0) <= ?");
            args.push(Box::new(end as i64));
        }
        if let Some(keyword) = &filter.keyword
            && !keyword.is_empty()
        {
            sql.push_str(" AND IFNULL(sql_text, '') LIKE ? ESCAPE '\\'");
            args.push(Box::new(format!("%{}%", escape_like(keyword))));
        }
        sql.push_str(" ORDER BY IFNULL(created_at_ms, 0) DESC, rowid DESC LIMIT ? OFFSET ?");
        args.push(Box::new(limit as i64));
        args.push(Box::new(offset as i64));

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| storage_err("prepare_query_history", e))?;
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(args.iter().map(|b| b.as_ref())),
                row_from,
            )
            .map_err(|e| storage_err("query_filtered_history", e))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| storage_err("collect_filtered_history", e))
    }

    /// 全局库专用：只取**某个项目**跑出来的行（`project_id` 记的是来源）。
    pub fn recent_of_project(
        &self,
        project_id: &str,
        limit: usize,
    ) -> Result<Vec<HistoryRow>, CoreError> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {HISTORY_COLUMNS} FROM sql_history
                  WHERE IFNULL(project_id, '') = ?1
                  ORDER BY IFNULL(created_at_ms, 0) DESC, rowid DESC
                  LIMIT ?2"
            ))
            .map_err(|e| storage_err("prepare_project_history", e))?;
        let rows = stmt
            .query_map(params![project_id, limit as i64], row_from)
            .map_err(|e| storage_err("query_project_history", e))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| storage_err("collect_project_history", e))
    }

    /// 全局库专用：按条件分页且只取某项目的行。
    pub fn query_of_project(
        &self,
        project_id: &str,
        filter: &HistoryFilter,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<HistoryRow>, CoreError> {
        self.query_inner(Some(project_id), filter, limit, offset)
    }

    /// 改一条的收藏态，且**只改本项目的行**（全局库里别改到别的项目的记录）。
    ///
    /// 返回"有没有一行被改到"：id 不在本项目视野里时返回 `false`，调用方据此报"记录不在"，
    /// 而不是假装设置成功。
    pub fn set_favorite_of_project(
        &self,
        project_id: &str,
        id: &str,
        on: bool,
    ) -> Result<bool, CoreError> {
        let affected = self
            .conn
            .execute(
                "UPDATE sql_history SET is_favorite = ?1
                  WHERE id = ?2 AND IFNULL(project_id, '') = ?3",
                params![on as i64, id, project_id],
            )
            .map_err(|e| storage_err("favorite_project_history", e))?;
        Ok(affected > 0)
    }

    /// 删一条，且**只删本项目的行**（全局库里别把别的项目的记录删掉）。
    pub fn remove_of_project(&self, project_id: &str, id: &str) -> Result<bool, CoreError> {
        let affected = self
            .conn
            .execute(
                "DELETE FROM sql_history
                  WHERE id = ?1 AND IFNULL(project_id, '') = ?2",
                params![id, project_id],
            )
            .map_err(|e| storage_err("remove_project_history", e))?;
        Ok(affected > 0)
    }

    /// 清空本项目的行（项目库 = 全表；全局库 = 只清 `project_id` 匹配的行）。
    pub fn clear_of_project(&self, project_id: &str) -> Result<(), CoreError> {
        match self.scope {
            HistoryScope::Project => self.clear(),
            HistoryScope::Global => self
                .conn
                .execute(
                    "DELETE FROM sql_history WHERE IFNULL(project_id, '') = ?1",
                    params![project_id],
                )
                .map(|_| ())
                .map_err(|e| storage_err("clear_project_history", e)),
        }
    }
}

/// `LIKE` 通配符转义（用户关键词里的 `%` / `_` 按字面匹配）。
fn escape_like(keyword: &str) -> String {
    keyword
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn storage_err(operation: &str, e: rusqlite::Error) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "sqlite".to_string(),
        operation: operation.to_string(),
        reason: e.to_string(),
    })
}

/// 老库的行可能把文本列写成 NULL（旧 8 列表没有 NOT NULL），统一按空串读。
fn text(r: &rusqlite::Row<'_>, idx: usize) -> String {
    r.get::<_, Option<String>>(idx)
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// 目录创建失败（非 rusqlite 错误）。
fn io_err(e: std::io::Error) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "sqlite".to_string(),
        operation: "create_history_dir".to_string(),
        reason: e.to_string(),
    })
}

/// 项目 id：`{项目}/.RSmeta/project.json` 的 `id`（与 app 侧 `project_id_of` 同一口径）。
pub fn project_id_of(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join(".RSmeta").join("project.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("id")
        .and_then(|id| id.as_str())
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

/// 当前时间（毫秒）。
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 历史行 id：纳秒 + 进程号 + 自增序号哈希（跨两个库都不撞）。
fn new_id() -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut hasher = DefaultHasher::new();
    nanos.hash(&mut hasher);
    std::process::id().hash(&mut hasher);
    SEQ.fetch_add(1, Ordering::Relaxed).hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

/// **当前项目视野**下的历史：项目库全部 + 全局库里"本项目跑出来的"那些行。
///
/// 为什么是合并视图而不是两个列表：用户在一个项目里打开历史面板，想知道的是
/// "我在这项目里跑过什么"，不管执行器当时挂在项目连接还是全局连接上。
/// 全局连接的行带着 `project_id` 记来源，所以这里按它过滤——**项目内只看见自己跑的**。
pub struct ScopedHistory {
    project_id: String,
    project: Option<SqlHistoryStore>,
    global: SqlHistoryStore,
}

impl ScopedHistory {
    /// 测试装配：两个库都按给定路径打开（不碰真实 `global.db`）。
    #[cfg(test)]
    fn open_with(
        project_id: &str,
        project: Option<SqlHistoryStore>,
        global: SqlHistoryStore,
    ) -> Self {
        Self {
            project_id: project_id.to_string(),
            project,
            global,
        }
    }

    /// 按进程级"当前项目"（`analysis_sources::current_project_root`）打开。
    pub fn open_current() -> Result<Self, CoreError> {
        Self::open_at(crate::persistence::analysis_sources::current_project_root().as_deref())
    }

    /// 指定项目根（`None` = 没有项目：只有全局库，按 `project_id = ""` 过滤）。
    pub fn open_at(root: Option<&Path>) -> Result<Self, CoreError> {
        let project_id = root.and_then(project_id_of).unwrap_or_default();
        let project = match root {
            Some(root) => Some(SqlHistoryStore::open_project(root)?),
            None => None,
        };
        let global = SqlHistoryStore::open_global()?;
        Ok(Self {
            project_id,
            project,
            global,
        })
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    pub fn has_project(&self) -> bool {
        self.project.is_some()
    }

    /// 最近 N 条（两个库合并，新 → 旧）。
    pub fn recent(&self, limit: usize) -> Result<Vec<SqlHistoryRecord>, CoreError> {
        let mut rows = Vec::new();
        if let Some(project) = &self.project {
            rows.extend(project.recent(limit)?);
        }
        rows.extend(self.global.recent_of_project(&self.project_id, limit)?);
        rows.sort_by_key(|row| std::cmp::Reverse(row.created_at_ms));
        rows.truncate(limit);
        Ok(rows.into_iter().map(HistoryRow::into_record).collect())
    }

    /// 按条件分页（两个库合并后再切页）。
    ///
    /// 合并后切页会多读一页的量（`offset + limit`），这是为了让"项目库 + 全局库"
    /// 在同一个序号空间里翻页——分开切页会出现重复行/漏行。
    pub fn query(
        &self,
        filter: &HistoryFilter,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<SqlHistoryRecord>, CoreError> {
        let take = offset.saturating_add(limit);
        let mut rows = Vec::new();
        if let Some(project) = &self.project {
            rows.extend(project.query(filter, take, 0)?);
        }
        rows.extend(
            self.global
                .query_of_project(&self.project_id, filter, take, 0)?,
        );
        rows.sort_by_key(|row| std::cmp::Reverse(row.created_at_ms));
        Ok(rows
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(HistoryRow::into_record)
            .collect())
    }

    /// 写一条：**执行器连接归属决定落点**（`P_` → 项目库；其余 → 全局库并记 `project_id`）。
    pub fn record(&self, sql: &str, entry: &SqlHistoryEntry) -> Result<(), CoreError> {
        let scope = entry
            .conn_id
            .as_deref()
            .map(HistoryScope::of_connection)
            .unwrap_or(HistoryScope::Global);
        let mut row = HistoryRow::from_entry(new_id(), sql, entry, now_ms());
        match scope {
            HistoryScope::Project => match &self.project {
                Some(project) => project.record(&row),
                None => {
                    // 没有项目却来了项目连接：数据不丢，记到全局并留空来源。
                    row.project_id = String::new();
                    self.global.record(&row)
                }
            },
            HistoryScope::Global => {
                row.project_id = self.project_id.clone();
                self.global.record(&row)
            }
        }
    }

    /// 删一条（项目库先删；全局库只删本项目的行）。
    pub fn remove(&self, id: &str) -> Result<bool, CoreError> {
        if let Some(project) = &self.project
            && project.remove(id)?
        {
            return Ok(true);
        }
        self.global.remove_of_project(&self.project_id, id)
    }

    /// 改一条的收藏态（项目库先改；全局库只改本项目的行）。
    ///
    /// 收藏是**元数据**：不改排序、不改列表成员（除非面板正开着「只看收藏」），
    /// 所以这是与 `remove` / `clear` 同级的写口，但调用方不必为它重排列表。
    pub fn set_favorite(&self, id: &str, on: bool) -> Result<bool, CoreError> {
        if let Some(project) = &self.project
            && project.set_favorite(id, on)?
        {
            return Ok(true);
        }
        self.global
            .set_favorite_of_project(&self.project_id, id, on)
    }

    /// 清空本项目视野（项目库全表 + 全局库本项目行；不动别的项目）。
    pub fn clear(&self) -> Result<(), CoreError> {
        if let Some(project) = &self.project {
            project.clear()?;
        }
        self.global.clear_of_project(&self.project_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str, scope: HistoryScope) -> (PathBuf, SqlHistoryStore) {
        let dir =
            std::env::temp_dir().join(format!("rds_sql_history_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let store = SqlHistoryStore::open_at(dir.join("history.db"), scope).expect("open");
        (dir, store)
    }

    fn row(id: &str, conn: &str, at: u64) -> HistoryRow {
        let mut row = HistoryRow::new(id, conn, format!("select {id};"), at);
        row.success = true;
        row.duration_ms = 3;
        row
    }

    #[test]
    fn a_row_round_trips_with_its_columns() {
        let (dir, store) = store("roundtrip", HistoryScope::Global);
        let mut row = row("h1", "G_conn", 1000);
        row.project_id = "p1".into();
        row.db_type = "mysql".into();
        row.driver_id = "mysql_native".into();
        row.channel = "source".into();
        row.lineage = "原查询".into();
        row.rows_returned = Some(42);
        row.error_message = String::new();
        store.record(&row).expect("record");

        let recent = store.recent(10).expect("recent");
        assert_eq!(recent.len(), 1);
        let got = &recent[0];
        assert_eq!(got.sql, "select h1;");
        assert_eq!(got.project_id, "p1", "全局库要记来源项目");
        assert_eq!(got.db_type, "mysql");
        assert_eq!(got.driver_id, "mysql_native");
        assert_eq!(got.channel, "source");
        assert_eq!(got.lineage, "原查询");
        assert_eq!(got.rows_returned, Some(42));
        assert_eq!(got.duration_ms, 3);
        assert!(got.success);
        assert!(!got.is_favorite);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_project_store_does_not_keep_a_second_project_id() {
        let (dir, store) = store("projscope", HistoryScope::Project);
        let mut row = row("h1", "P_conn", 1000);
        row.project_id = "p1".into();
        store.record(&row).expect("record");
        assert_eq!(
            store.recent(1).expect("recent")[0].project_id,
            "",
            "项目库里整个库就是一个项目，不重复记来源"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn trimming_keeps_the_newest_and_never_drops_favorites() {
        let (dir, store) = store("trim", HistoryScope::Project);
        for i in 0..5 {
            store
                .record(&row(&format!("h{i}"), "P_conn", 1000 + i))
                .expect("record");
        }
        store.set_favorite("h0", true).expect("favorite");
        store.trim_to(2).expect("trim");

        let left = store.recent(10).expect("recent");
        let ids: Vec<&str> = left.iter().map(|r| r.id.as_str()).collect();
        assert!(ids.contains(&"h4"), "最新必须留下");
        assert!(ids.contains(&"h0"), "收藏不裁，哪怕是最老的");
        assert!(!ids.contains(&"h1"), "非收藏的老行按容量裁掉");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recording_the_same_id_overwrites_instead_of_duplicating() {
        let (dir, store) = store("upsert", HistoryScope::Global);
        store.record(&row("h1", "G_conn", 1000)).expect("first");
        let mut second = row("h1", "G_conn", 1000);
        second.success = false;
        second.error_message = "boom".into();
        store.record(&second).expect("second");
        let recent = store.recent(10).expect("recent");
        assert_eq!(recent.len(), 1);
        assert!(!recent[0].success);
        assert_eq!(recent[0].error_message, "boom");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_old_project_table_gets_the_new_columns_added() {
        let dir =
            std::env::temp_dir().join(format!("rds_sql_history_legacy_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("history.db");
        {
            let conn = Connection::open(&path).expect("raw");
            conn.execute_batch(
                "CREATE TABLE sql_history (
                    id TEXT PRIMARY KEY,
                    connection_id TEXT NOT NULL,
                    sql_text TEXT NOT NULL,
                    execution_time_ms INTEGER,
                    rows_affected INTEGER,
                    error_message TEXT,
                    is_favorite INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL
                );
                INSERT INTO sql_history (id, connection_id, sql_text, created_at)
                VALUES ('old', 'P_c', 'select 1;', '2026-01-01T00:00:00Z');",
            )
            .expect("seed");
        }
        let store = SqlHistoryStore::open_at(path, HistoryScope::Project).expect("open");
        // 老行可读（新列取默认值），且不报错
        let recent = store.recent(10).expect("recent");
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].id, "old");
        assert_eq!(recent[0].created_at_ms, 0, "老行没有毫秒时间戳 → 0");
        // 新写入照常
        store.record(&row("new", "P_c", 2000)).expect("record");
        assert!(store.contains("new").expect("contains"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_scope_follows_the_connection_prefix() {
        assert_eq!(
            HistoryScope::of_connection("P_conn_abc"),
            HistoryScope::Project
        );
        assert_eq!(
            HistoryScope::of_connection("G_conn_prod"),
            HistoryScope::Global
        );
        assert_eq!(
            HistoryScope::of_connection("conn-1699999999"),
            HistoryScope::Global,
            "遗留前缀是全局连接"
        );
        assert_eq!(
            HistoryScope::of_connection(""),
            HistoryScope::Global,
            "认不出的 ID 不丢历史，记全局"
        );
    }

    fn entry(conn: &str, success: bool) -> SqlHistoryEntry {
        SqlHistoryEntry {
            conn_id: Some(conn.to_string()),
            db_type: Some("mysql".to_string()),
            elapsed_ms: 5,
            success,
            ..SqlHistoryEntry::default()
        }
    }

    #[test]
    fn the_scoped_view_merges_the_project_db_with_this_projects_global_rows() {
        let (dir_p, project) = store("scoped_p", HistoryScope::Project);
        let (dir_g, global) = store("scoped_g", HistoryScope::Global);
        project.record(&row("proj_row", "P_a", 1000)).expect("p");
        let mut mine = row("global_mine", "G_a", 2000);
        mine.project_id = "p1".into();
        global.record(&mine).expect("g1");
        let mut other = row("global_other", "G_b", 3000);
        other.project_id = "p2".into();
        global.record(&other).expect("g2");

        let scoped = ScopedHistory::open_with("p1", Some(project), global);
        let ids: Vec<String> = scoped
            .recent(10)
            .expect("recent")
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(
            ids,
            vec!["global_mine".to_string(), "proj_row".to_string()],
            "两个库合并、按时间倒序，且别的项目的全局行不进来"
        );

        // 同一个合并视图也要能被条件查询与分页覆盖
        let filter = HistoryFilter::new().success_only();
        assert_eq!(scoped.query(&filter, 10, 0).expect("query").len(), 2);
        let page = scoped.query(&HistoryFilter::new(), 1, 1).expect("page");
        assert_eq!(page.len(), 1);
        assert_eq!(
            page[0].id, "proj_row",
            "第二页接在合并序列上，不是各库各自的第二页"
        );
        let _ = std::fs::remove_dir_all(dir_p);
        let _ = std::fs::remove_dir_all(dir_g);
    }

    #[test]
    fn recording_routes_by_connection_ownership() {
        let (dir_p, project) = store("route_p", HistoryScope::Project);
        let (dir_g, global) = store("route_g", HistoryScope::Global);
        let proj_path = dir_p.join("history.db");
        let global_path = dir_g.join("history.db");
        let scoped = ScopedHistory::open_with("p1", Some(project), global);
        scoped
            .record("select 'proj';", &entry("P_conn_a", true))
            .expect("p");
        scoped
            .record("select 'global';", &entry("G_conn_a", true))
            .expect("g");
        drop(scoped);

        let project = SqlHistoryStore::open_at(proj_path, HistoryScope::Project).expect("reopen p");
        let global = SqlHistoryStore::open_at(global_path, HistoryScope::Global).expect("reopen g");
        assert_eq!(
            project.recent(10).expect("p recent").len(),
            1,
            "项目连接的历史进项目库"
        );
        let in_global = global.recent_of_project("p1", 10).expect("g recent");
        assert_eq!(in_global.len(), 1, "全局连接的历史进全局库，并记来源项目");
        assert_eq!(in_global[0].project_id, "p1");
        assert_eq!(
            project.recent(10).expect("p recent")[0].project_id,
            "",
            "项目库不重复记 project_id（整库就是一个项目）"
        );
        let _ = std::fs::remove_dir_all(dir_p);
        let _ = std::fs::remove_dir_all(dir_g);
    }

    #[test]
    fn clearing_the_scope_spares_other_projects() {
        let (dir_p, project) = store("clear_p", HistoryScope::Project);
        let (dir_g, global) = store("clear_g", HistoryScope::Global);
        project.record(&row("proj_row", "P_a", 1000)).expect("p");
        let mut mine = row("global_mine", "G_a", 2000);
        mine.project_id = "p1".into();
        global.record(&mine).expect("g1");
        let mut other = row("global_other", "G_b", 3000);
        other.project_id = "p2".into();
        global.record(&other).expect("g2");

        let scoped = ScopedHistory::open_with("p1", Some(project), global);
        assert!(
            !scoped.remove("global_other").expect("remove"),
            "别的项目的行删不到（id 存在但来源不同）"
        );
        scoped.clear().expect("clear");
        assert!(scoped.recent(10).expect("recent").is_empty());
        let _ = std::fs::remove_dir_all(dir_p);
        let _ = std::fs::remove_dir_all(dir_g);
    }

    #[test]
    fn favorites_stay_inside_the_current_project_view() {
        let (dir_p, project) = store("fav_p", HistoryScope::Project);
        let (dir_g, global) = store("fav_g", HistoryScope::Global);
        project.record(&row("proj_row", "P_a", 1000)).expect("p");
        let mut mine = row("global_mine", "G_a", 2000);
        mine.project_id = "p1".into();
        global.record(&mine).expect("g1");
        let mut other = row("global_other", "G_b", 3000);
        other.project_id = "p2".into();
        global.record(&other).expect("g2");

        let scoped = ScopedHistory::open_with("p1", Some(project), global);
        // 两个库都要能写：项目库行、全局库里本项目的行
        assert!(scoped.set_favorite("proj_row", true).expect("fav project"));
        assert!(
            scoped
                .set_favorite("global_mine", true)
                .expect("fav global")
        );
        // 别的项目的行 / 不存在的 id：不假装成功
        assert!(
            !scoped
                .set_favorite("global_other", true)
                .expect("fav other")
        );
        assert!(!scoped.set_favorite("ghost", true).expect("fav ghost"));

        let only = scoped
            .query(&HistoryFilter::new().favorites_only(), 10, 0)
            .expect("query favorites");
        let ids: Vec<&str> = only.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["global_mine", "proj_row"],
            "只看收藏：本项目视野内的两条，别的项目那条没被改亮"
        );
        assert!(
            only.iter().all(|row| row.is_favorite),
            "记录要带出收藏态（面板据此画星标）"
        );

        // 取消收藏后集合变空（收藏态可双向改）
        assert!(
            scoped
                .set_favorite("proj_row", false)
                .expect("unfav project")
        );
        assert!(
            scoped
                .set_favorite("global_mine", false)
                .expect("unfav global")
        );
        assert!(
            scoped
                .query(&HistoryFilter::new().favorites_only(), 10, 0)
                .expect("query again")
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(dir_p);
        let _ = std::fs::remove_dir_all(dir_g);
    }
}
