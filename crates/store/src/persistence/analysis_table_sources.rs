//! 表源登记（`analysis_table_sources`）：「表」段（`memory.rds_tmp`）的**记录驱动**名单。
//!
//! 口径（2026-12-23 定稿，见
//! `docs/architecture/layout/data-objects-panel-columns-and-table-sources-plan.md` §3）：
//!
//! - 一行 = 一张临时表的**配方**：表名 / 注释 / 类型（`result` 结果集 · `load` 源表副本）/
//!   产出它的原句 / 依赖清单 / 上次失败原话。**不存数据、不存列清单**——数据在
//!   `memory.rds_tmp`，列从 `duckdb_columns()` 现读（面板一刀 A 已接）。
//! - 事务不归这张表管：建表 / 删表 / 改名全在 DuckDB 侧。两库不一致（记录在、表不在）
//!   是**合法状态**（重启即如此），面板按"表在不在"给三态，并允许删掉记录。
//! - `table_name` 唯一，撞名**直接覆盖**（[`upsert`] 保 `id`，只换配方与注释）。不做"收养"：
//!   `rds_tmp` 重启就空，不存在"库里有表、记录里没有"需要接管的情形。
//! - 只有**用户主动落表**才写这一行；SQL 跑出来的查询产物不落表、不登记。
//!
//! 迁移：`crates/store/migrations/project_meta/057_analysis_table_sources.sql`；
//! [`ensure_tables`] 作回退修复（迁移没跑也能读写，与 `analysis_file_sources` 同一做法）。

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use specta::Type;

use paths::ProjectPaths;
use shared::error::{CoreError, StorageError};

/// 表源的档位：结果集 / 源表副本（将来若出现第三档再加，别提前设计）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum TableSourceKind {
    /// SQL 查询产物，用户确认落表
    Result,
    /// 源表副本（"载入内存"）
    Load,
}

impl TableSourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Result => "result",
            Self::Load => "load",
        }
    }

    pub fn from_str(text: &str) -> Self {
        match text {
            "load" => Self::Load,
            _ => Self::Result,
        }
    }

    /// 设置窗登记表「类型」列文案（数据对象面板行内不再放身份标签）。
    pub fn label(self) -> &'static str {
        match self {
            Self::Result => "结果集",
            Self::Load => "载入",
        }
    }
}

/// 一条表源登记（= SQLite 一行）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TableSourceRow {
    pub id: String,
    /// `memory.rds_tmp` 里的表名（唯一；就是 SQL 里的标识符）
    pub table_name: String,
    pub comment: String,
    pub kind: TableSourceKind,
    /// 产出这份数据的原句（配方，冻结：保存后只有 `table_name` 能改）
    pub sql_text: String,
    /// 依赖清单（见模块注释；改名 / 删除前反查"影响 N 处"）
    pub requires_json: String,
    /// 表名是否由系统按规则生成（当前一律 false：名字必须用户确认）
    pub auto_alias: bool,
    /// 上次加载失败的原话（`None` = 上次是好的，或还没载过）
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl TableSourceRow {
    pub fn new(table_name: &str, comment: &str, kind: TableSourceKind, sql_text: &str) -> Self {
        Self {
            id: super::id_prefix::generate_pid("tbs"),
            table_name: table_name.to_string(),
            comment: comment.to_string(),
            kind,
            sql_text: sql_text.to_string(),
            requires_json: "[]".to_string(),
            auto_alias: false,
            last_error: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }
}

/// 确保表存在（回退修复：迁移 057 没跑时也能读写）。
pub fn ensure_tables(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS analysis_table_sources (
            id            TEXT PRIMARY KEY,
            table_name    TEXT NOT NULL UNIQUE,
            comment       TEXT NOT NULL DEFAULT '',
            kind          TEXT NOT NULL,
            sql_text      TEXT NOT NULL,
            requires_json TEXT NOT NULL DEFAULT '[]',
            auto_alias    INTEGER NOT NULL DEFAULT 0,
            last_error    TEXT,
            created_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            updated_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP
        );",
    )
    .map_err(|e| storage_err("ensure_tables", e.to_string()))?;
    Ok(())
}

/// 读**某个项目**的表源登记（同步、一次性连接）；库不在就返回空。
pub fn list_in_project(project_root: &std::path::Path) -> Result<Vec<TableSourceRow>, CoreError> {
    let path = ProjectPaths::new(project_root).project_db();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let conn =
        Connection::open(&path).map_err(|e| storage_err("open_project_db", e.to_string()))?;
    list(&conn)
}

/// 打开**某个项目**的登记表（**写**路径）：骨架不在时建出来。
pub fn open_in_project(project_root: &std::path::Path) -> Result<Connection, CoreError> {
    let layout = ProjectPaths::new(project_root);
    std::fs::create_dir_all(layout.meta_dir())
        .map_err(|e| storage_err("create_RSmeta", e.to_string()))?;
    let conn = Connection::open(layout.project_db())
        .map_err(|e| storage_err("open_project_db", e.to_string()))?;
    ensure_tables(&conn)?;
    Ok(conn)
}

/// 全部登记行，按表名排序（面板 / 设置页顺序要稳定）。
pub fn list(conn: &Connection) -> Result<Vec<TableSourceRow>, CoreError> {
    ensure_tables(conn)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, table_name, comment, kind, sql_text, requires_json, auto_alias,
                    last_error, created_at, updated_at
             FROM analysis_table_sources ORDER BY table_name",
        )
        .map_err(|e| storage_err("list_prepare", e.to_string()))?;
    let rows = stmt
        .query_map([], read_row)
        .map_err(|e| storage_err("list_query", e.to_string()))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| storage_err("list_row", e.to_string()))?);
    }
    Ok(out)
}

/// 按表名取一条（面板按表名反查注释 / 依赖）。
pub fn find_by_name(
    conn: &Connection,
    table_name: &str,
) -> Result<Option<TableSourceRow>, CoreError> {
    ensure_tables(conn)?;
    conn.query_row(
        "SELECT id, table_name, comment, kind, sql_text, requires_json, auto_alias,
                last_error, created_at, updated_at
         FROM analysis_table_sources WHERE table_name = ?1",
        params![table_name],
        read_row,
    )
    .optional()
    .map_err(|e| storage_err("find_by_name", e.to_string()))
}

/// 按 id 取一条。
pub fn find(conn: &Connection, id: &str) -> Result<Option<TableSourceRow>, CoreError> {
    ensure_tables(conn)?;
    conn.query_row(
        "SELECT id, table_name, comment, kind, sql_text, requires_json, auto_alias,
                last_error, created_at, updated_at
         FROM analysis_table_sources WHERE id = ?1",
        params![id],
        read_row,
    )
    .optional()
    .map_err(|e| storage_err("find", e.to_string()))
}

/// 写入一条（**撞名直接覆盖**：保 `id` 与 `created_at`，换配方 / 注释 / 类型 / 依赖 / 错误）。
///
/// 覆盖时 `last_error` 也一并写（`None` = 清掉上次的失败原话）：落表成功后不该再挂着旧错误。
pub fn upsert(conn: &Connection, row: &TableSourceRow) -> Result<(), CoreError> {
    ensure_tables(conn)?;
    if row.table_name.trim().is_empty() {
        return Err(storage_err("upsert", "表名不能为空".to_string()));
    }
    conn.execute(
        "INSERT INTO analysis_table_sources
            (id, table_name, comment, kind, sql_text, requires_json, auto_alias, last_error)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(table_name) DO UPDATE SET
            comment       = excluded.comment,
            kind          = excluded.kind,
            sql_text      = excluded.sql_text,
            requires_json = excluded.requires_json,
            auto_alias    = excluded.auto_alias,
            last_error    = excluded.last_error,
            updated_at    = CURRENT_TIMESTAMP",
        params![
            row.id,
            row.table_name,
            row.comment,
            row.kind.as_str(),
            row.sql_text,
            row.requires_json,
            row.auto_alias as i64,
            row.last_error,
        ],
    )
    .map(|_| ())
    .map_err(|e| storage_err("upsert", e.to_string()))
}

/// 改名（**只改登记里的表名**；`ALTER TABLE` 由调用方在 DuckDB 侧先做）。
///
/// 配方冻结：除表名之外一律不动——改名不该悄悄换掉"这张表是怎么来的"。
pub fn rename(conn: &Connection, old_name: &str, new_name: &str) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    if new_name.trim().is_empty() {
        return Err(storage_err("rename", "新表名不能为空".to_string()));
    }
    conn.execute(
        "UPDATE analysis_table_sources SET table_name = ?2, updated_at = CURRENT_TIMESTAMP
         WHERE table_name = ?1",
        params![old_name, new_name],
    )
    .map(|n| n > 0)
    .map_err(|e| {
        if e.to_string().contains("UNIQUE") {
            storage_err("rename", format!("表名 `{new_name}` 已被占用"))
        } else {
            storage_err("rename", e.to_string())
        }
    })
}

/// 只改注释（空串 = 没写注释）。
pub fn set_comment(conn: &Connection, table_name: &str, comment: &str) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    conn.execute(
        "UPDATE analysis_table_sources SET comment = ?2, updated_at = CURRENT_TIMESTAMP
         WHERE table_name = ?1",
        params![table_name, comment],
    )
    .map(|n| n > 0)
    .map_err(|e| storage_err("set_comment", e.to_string()))
}

/// 记一次加载失败的原话（`None` = 清掉，加载成功时调）。
pub fn set_error(
    conn: &Connection,
    table_name: &str,
    error: Option<&str>,
) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    conn.execute(
        "UPDATE analysis_table_sources SET last_error = ?2, updated_at = CURRENT_TIMESTAMP
         WHERE table_name = ?1",
        params![table_name, error],
    )
    .map(|n| n > 0)
    .map_err(|e| storage_err("set_error", e.to_string()))
}

/// 删一条（表本身由调用方 `DROP TABLE IF EXISTS` 处理）。
pub fn delete(conn: &Connection, table_name: &str) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    conn.execute(
        "DELETE FROM analysis_table_sources WHERE table_name = ?1",
        params![table_name],
    )
    .map(|n| n > 0)
    .map_err(|e| storage_err("delete", e.to_string()))
}

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TableSourceRow> {
    Ok(TableSourceRow {
        id: row.get(0)?,
        table_name: row.get(1)?,
        comment: row.get(2)?,
        kind: TableSourceKind::from_str(&row.get::<_, String>(3)?),
        sql_text: row.get(4)?,
        requires_json: row.get(5)?,
        auto_alias: row.get::<_, i64>(6)? != 0,
        last_error: row.get(7)?,
        created_at: row.get(8).unwrap_or_default(),
        updated_at: row.get(9).unwrap_or_default(),
    })
}

fn storage_err(op: &str, reason: String) -> CoreError {
    CoreError::Storage(StorageError::Persistence {
        store: "analysis_table_sources".to_string(),
        operation: op.to_string(),
        reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> Connection {
        let conn = Connection::open_in_memory().expect("内存库");
        ensure_tables(&conn).expect("建表");
        conn
    }

    fn row(name: &str, sql: &str) -> TableSourceRow {
        TableSourceRow::new(name, "", TableSourceKind::Result, sql)
    }

    #[test]
    fn upsert_keeps_id_and_created_at_when_overwriting() {
        let conn = memory();
        let first = row("tmp_q_1", "SELECT 1");
        upsert(&conn, &first).expect("首次写");
        let stamp = list(&conn).expect("读").remove(0).created_at;

        // 撞名：换配方与类型，id 保留
        let mut second =
            TableSourceRow::new("tmp_q_1", "覆盖后的注释", TableSourceKind::Load, "SELECT 2");
        second.id = "另一个 id".to_string();
        second.last_error = Some("上次失败了".to_string());
        upsert(&conn, &second).expect("覆盖");

        let rows = list(&conn).expect("读");
        assert_eq!(rows.len(), 1, "同名只有一行");
        assert_eq!(rows[0].id, first.id, "id 不动（身份是表名，不是 id）");
        assert_eq!(rows[0].sql_text, "SELECT 2", "配方被换掉");
        assert_eq!(rows[0].kind, TableSourceKind::Load);
        assert_eq!(rows[0].comment, "覆盖后的注释");
        assert_eq!(rows[0].last_error.as_deref(), Some("上次失败了"));
        assert_eq!(rows[0].created_at, stamp, "created_at 保留");
    }

    #[test]
    fn rename_only_touches_the_name_and_refuses_taken_names() {
        let conn = memory();
        upsert(&conn, &row("tmp_q_1", "SELECT 1")).expect("写");
        upsert(&conn, &row("tmp_q_2", "SELECT 2")).expect("写");

        assert!(rename(&conn, "tmp_q_1", "tmp_q_9").expect("改名"));
        let moved = find_by_name(&conn, "tmp_q_9")
            .expect("读")
            .expect("改名后还在");
        assert_eq!(moved.sql_text, "SELECT 1", "配方冻结");
        assert!(find_by_name(&conn, "tmp_q_1").expect("读").is_none());

        let err = rename(&conn, "tmp_q_9", "tmp_q_2").expect_err("撞名要报错");
        assert!(err.to_string().contains("已被占用"), "{err}");
    }

    #[test]
    fn error_can_be_set_and_cleared() {
        let conn = memory();
        upsert(&conn, &row("tmp_q_1", "SELECT 1")).expect("写");
        set_error(&conn, "tmp_q_1", Some("文件被占用")).expect("记失败");
        assert_eq!(
            find_by_name(&conn, "tmp_q_1")
                .expect("读")
                .expect("行")
                .last_error
                .as_deref(),
            Some("文件被占用")
        );
        set_error(&conn, "tmp_q_1", None).expect("清失败");
        assert!(
            find_by_name(&conn, "tmp_q_1")
                .expect("读")
                .expect("行")
                .last_error
                .is_none()
        );
    }

    #[test]
    fn delete_removes_the_record_only() {
        let conn = memory();
        upsert(&conn, &row("tmp_q_1", "SELECT 1")).expect("写");
        assert!(delete(&conn, "tmp_q_1").expect("删"));
        assert!(list(&conn).expect("读").is_empty());
        assert!(
            !delete(&conn, "tmp_q_1").expect("再删不报错"),
            "没这行就是 false"
        );
    }
}
