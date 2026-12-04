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
//! ## 与 `project_store::save_sql_history` 的关系
//!
//! 项目库里本来就有一张 `sql_history`（`project_store.rs` 建表，长期零调用）。本模块**沿用
//! 同一张表**：老列（`sql_text` / `execution_time_ms` / `rows_affected` / `error_message` /
//! `is_favorite` / `created_at`）保留，按需补新列；读取一律走新列，老列为空时按"不知道"处理。
//!
//! ## 同步 API
//!
//! 与 `workbench_context_store` 同一口径：自建短命 rusqlite 连接，不持有异步池；
//! 不能在 tokio 运行时里调用（生产调用点在 GPUI 主线程 / 建连线程之外）。

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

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
/// 与 `history_store::HistoryRecord` 字段同义，但不复用：那个类型属于 JSON 载体
/// （含解析/序列化逻辑），落库只关心列。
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
            .query_map(params![limit as i64], |r| {
                Ok(HistoryRow {
                    id: r.get(0)?,
                    project_id: text(r, 1),
                    connection_id: r.get(2)?,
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
                    is_favorite: r.get::<_, i64>(14)? != 0,
                    created_at_ms: r.get::<_, i64>(15).unwrap_or(0) as u64,
                })
            })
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
            .query_map(params![conn_id, limit as i64], |r| {
                Ok(HistoryRow {
                    id: r.get(0)?,
                    project_id: text(r, 1),
                    connection_id: r.get(2)?,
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
                    is_favorite: r.get::<_, i64>(14)? != 0,
                    created_at_ms: r.get::<_, i64>(15).unwrap_or(0) as u64,
                })
            })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str, scope: HistoryScope) -> (PathBuf, SqlHistoryStore) {
        let dir = std::env::temp_dir().join(format!(
            "rds_sql_history_{name}_{}",
            std::process::id()
        ));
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
            store.record(&row(&format!("h{i}"), "P_conn", 1000 + i)).expect("record");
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
        let dir = std::env::temp_dir().join(format!(
            "rds_sql_history_legacy_{}",
            std::process::id()
        ));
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
        assert_eq!(HistoryScope::of_connection("G_conn_prod"), HistoryScope::Global);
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
}
