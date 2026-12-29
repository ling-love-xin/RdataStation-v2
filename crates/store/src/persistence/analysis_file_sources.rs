//! 文件源登记（`analysis_file_sources`）：项目库里的**来源侧**。
//!
//! 口径见 `docs/architecture/layout/add-source-spec.md`：
//!
//! - 一个文件源 = 会话实例 `memory` 里的**一个 schema**（用户源 `src_<slug>`，内置 `project` /
//!   `global`），整建整删；对象本体不落库，退出即失。
//! - 本模块存**源定义**（显示名 / schema / 根路径 / 选项 / `sql_text`）；**不存表清单**——
//!   产物以 `information_schema` 为唯一真相源，存一份必然与实例漂移。
//! - 数据库源（`kind='conn'`）仍走 [`super::analysis_sources`]，不在这里重复登记。
//!
//! 迁移：`crates/store/migrations/project_meta/045_analysis_file_sources.sql`（表）、
//! `046_analysis_file_sources_sql.sql`（`sql_text`，v4）；
//! [`ensure_tables`] 作回退修复（迁移没跑也能读写，与 `analysis_sources` 同一做法）。

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use specta::Type;

use shared::error::{CoreError, StorageError};

/// 项目骨架路径定义在 `paths` crate（Cargo 里以 `paths` 命名），与 `analysis_sources` 同一口径。
use paths::ProjectPaths;

/// 一条文件源登记（= SQLite 的一行）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FileSourceRow {
    pub id: String,
    /// 面板显示名（可中文；唯一）。
    pub display_name: String,
    /// 落库的 schema 名（`src_<slug>`；唯一；就是 SQL 里的标识符）。
    pub schema_name: String,
    /// 选中的目录 / 文件绝对路径（原样保存，不归一化）。
    pub roots: Vec<String>,
    /// 扫描与编排选项的原始 JSON。本模块不解读它——写入方（向导）自己序列化，
    /// 重建源时原样取回；这样加字段不需要动登记表。
    pub options_json: String,
    /// 源定义的 DDL 原文（CREATE SCHEMA/VIEW/TABLE …；手改后就是手改的那段）。
    /// 挂载 = 执行这段；资产变化**不自动覆盖**它。
    pub sql_text: String,
    /// 最近一次登记时的产物数（只作展示，不是真相源）。
    pub table_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

impl FileSourceRow {
    /// 新建一条（id 用 `generate_pid("fsrc")`，时间戳交给库默认值）。
    pub fn new(
        display_name: &str,
        schema_name: &str,
        roots: Vec<String>,
        options_json: &str,
    ) -> Self {
        Self {
            id: super::id_prefix::generate_pid("fsrc"),
            display_name: display_name.to_string(),
            schema_name: schema_name.to_string(),
            roots,
            options_json: options_json.to_string(),
            sql_text: String::new(),
            table_count: 0,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }
}

/// 确保表存在（回退修复：迁移 045 没跑时也能读写）。
pub fn ensure_tables(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS analysis_file_sources (
            id            TEXT PRIMARY KEY,
            display_name  TEXT NOT NULL,
            schema_name   TEXT NOT NULL,
            roots_json    TEXT NOT NULL,
            options_json  TEXT NOT NULL DEFAULT '{}',
            sql_text      TEXT NOT NULL DEFAULT '',
            table_count   INTEGER NOT NULL DEFAULT 0,
            enabled       INTEGER NOT NULL DEFAULT 1,
            created_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            updated_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_analysis_file_sources_schema
            ON analysis_file_sources(schema_name);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_analysis_file_sources_name
            ON analysis_file_sources(display_name);",
    )
    .map_err(|e| storage_err("ensure_tables", e.to_string()))?;
    // 老库补列：SQLite 没有 ADD COLUMN IF NOT EXISTS，按 `PRAGMA` 先看再补。
    if !has_column(conn, "sql_text")? {
        conn.execute(
            "ALTER TABLE analysis_file_sources ADD COLUMN sql_text TEXT NOT NULL DEFAULT ''",
            [],
        )
        .map_err(|e| storage_err("ensure_tables", e.to_string()))?;
    }
    // `enabled` **不在这里补**：它由迁移 050 唯一负责。这里补了会让 050 在"表已带该列"的库上
    // 争列报错（SQLite 的 ALTER 不能只补缺失列），把一个可回退的迁移变成硬失败。
    Ok(())
}

fn has_column(conn: &Connection, wanted: &str) -> Result<bool, CoreError> {
    let mut statement = conn
        .prepare("PRAGMA table_info(analysis_file_sources)")
        .map_err(|e| storage_err("table_info", e.to_string()))?;
    let names = statement
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| storage_err("table_info", e.to_string()))?;
    for name in names {
        if name.map_err(|e| storage_err("table_info", e.to_string()))? == wanted {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 读**某个项目**的文件源登记：`{project_root}/.RSmeta/project.db`，同步、一次性连接。
///
/// 读路径不造项目骨架：文件不在就返回空（还没建项目 / 还没写过）。
pub fn list_in_project(project_root: &std::path::Path) -> Result<Vec<FileSourceRow>, CoreError> {
    let path = ProjectPaths::new(project_root).project_db();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let conn =
        Connection::open(&path).map_err(|e| storage_err("open_project_db", e.to_string()))?;
    list(&conn)
}

/// 打开**某个项目**的登记表（**写**路径）：`.RSmeta/project.db` 不在时建出骨架。
pub fn open_in_project(project_root: &std::path::Path) -> Result<Connection, CoreError> {
    let layout = ProjectPaths::new(project_root);
    std::fs::create_dir_all(layout.meta_dir())
        .map_err(|e| storage_err("create_RSmeta", e.to_string()))?;
    let conn = Connection::open(layout.project_db())
        .map_err(|e| storage_err("open_project_db", e.to_string()))?;
    ensure_tables(&conn)?;
    Ok(conn)
}

/// 全部登记行，按显示名排序（面板顺序要稳定）。
pub fn list(conn: &Connection) -> Result<Vec<FileSourceRow>, CoreError> {
    ensure_tables(conn)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, display_name, schema_name, roots_json, options_json, sql_text, table_count,
                    created_at, updated_at
             FROM analysis_file_sources ORDER BY display_name",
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

/// 按 id 取一条。
pub fn find(conn: &Connection, id: &str) -> Result<Option<FileSourceRow>, CoreError> {
    ensure_tables(conn)?;
    conn.query_row(
        "SELECT id, display_name, schema_name, roots_json, options_json, sql_text, table_count,
                created_at, updated_at
         FROM analysis_file_sources WHERE id = ?1",
        params![id],
        read_row,
    )
    .optional()
    .map_err(|e| storage_err("find", e.to_string()))
}

/// 按 schema 取一条（面板按 schema 反查显示名 / 移除时用）。
pub fn find_by_schema(conn: &Connection, schema: &str) -> Result<Option<FileSourceRow>, CoreError> {
    ensure_tables(conn)?;
    conn.query_row(
        "SELECT id, display_name, schema_name, roots_json, options_json, sql_text, table_count,
                created_at, updated_at
         FROM analysis_file_sources WHERE schema_name = ?1",
        params![schema],
        read_row,
    )
    .optional()
    .map_err(|e| storage_err("find_by_schema", e.to_string()))
}

/// 插入一条。schema 与显示名各自唯一，冲突时给可读原因。
pub fn insert(conn: &Connection, row: &FileSourceRow) -> Result<(), CoreError> {
    ensure_tables(conn)?;
    if row.display_name.trim().is_empty() {
        return Err(storage_err("insert", "源名不能为空".to_string()));
    }
    if row.schema_name.trim().is_empty() {
        return Err(storage_err("insert", "schema 不能为空".to_string()));
    }
    let roots_json = serde_json::to_string(&row.roots)
        .map_err(|e| storage_err("insert", format!("根路径序列化失败：{e}")))?;
    conn.execute(
        "INSERT INTO analysis_file_sources
            (id, display_name, schema_name, roots_json, options_json, sql_text, table_count)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            row.id,
            row.display_name,
            row.schema_name,
            roots_json,
            row.options_json,
            row.sql_text,
            row.table_count,
        ],
    )
    .map(|_| ())
    .map_err(|e| {
        if let Some(reason) = conflict_reason(&e, &row.display_name, &row.schema_name) {
            storage_err("insert", reason)
        } else {
            storage_err("insert", e.to_string())
        }
    })
}

/// 更新显示名 / 选项 / 产物数（`None` = 不动该列）。返回是否命中一行。
///
/// **不改 `schema_name`**：schema 是 SQL 引用名，改名要连带 `ALTER SCHEMA` 与依赖检查，
/// 本期不做；要换名就重建源。
pub fn update(
    conn: &Connection,
    id: &str,
    display_name: Option<&str>,
    options_json: Option<&str>,
    table_count: Option<i64>,
) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    if let Some(name) = display_name
        && name.trim().is_empty()
    {
        return Err(storage_err("update", "源名不能为空".to_string()));
    }
    conn.execute(
        "UPDATE analysis_file_sources SET
            display_name  = COALESCE(?2, display_name),
            options_json  = COALESCE(?3, options_json),
            table_count   = COALESCE(?4, table_count),
            updated_at    = CURRENT_TIMESTAMP
         WHERE id = ?1",
        params![id, display_name, options_json, table_count],
    )
    .map(|n| n > 0)
    .map_err(|e| {
        if let Some(reason) = conflict_reason(&e, display_name.unwrap_or(""), "") {
            storage_err("update", reason)
        } else {
            storage_err("update", e.to_string())
        }
    })
}

/// 只改「根路径」：登记行改了根，产物要重建才有意义，SQL 不动（与 [`set_sql`] 分开）。
pub fn set_roots(conn: &Connection, id: &str, roots: &[String]) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    let roots_json = serde_json::to_string(roots)
        .map_err(|error| storage_err("set_roots", format!("根路径存成 JSON 失败：{error}")))?;
    conn.execute(
        "UPDATE analysis_file_sources SET roots_json = ?2, updated_at = CURRENT_TIMESTAMP
         WHERE id = ?1",
        params![id, roots_json],
    )
    .map(|n| n > 0)
    .map_err(|e| storage_err("set_roots", e.to_string()))
}

/// 只改「源定义 SQL」（手改 / 按资产重建之后调用）。返回是否命中一行。
///
/// 与 [`update`] 分开：改 SQL 不该顺带改显示名或产物数，调用点也完全不同。
pub fn set_sql(conn: &Connection, id: &str, sql: &str) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    conn.execute(
        "UPDATE analysis_file_sources SET sql_text = ?2, updated_at = CURRENT_TIMESTAMP
         WHERE id = ?1",
        params![id, sql],
    )
    .map(|n| n > 0)
    .map_err(|e| storage_err("set_sql", e.to_string()))
}

/// 读一行的停用位（`None` = 行不存在）。
///
/// **不进 `FileSourceRow`**：那会把 `enabled` 塞进面板 mock 造行的结构体字面量里，
/// 让"停用"这一个布尔值牵连一整片构造点。停用位只在需要它的两处读：
/// 启动重放（要先筛 `enabled`）与登记页（要画状态）。
pub fn enabled_of(conn: &Connection, id: &str) -> Result<Option<bool>, CoreError> {
    ensure_tables(conn)?;
    conn.query_row(
        "SELECT enabled FROM analysis_file_sources WHERE id = ?1",
        params![id],
        |row| row.get::<_, i64>(0),
    )
    .optional()
    .map(|found| found.map(|flag| flag != 0))
    .map_err(|e| storage_err("enabled_of", e.to_string()))
}

/// 全部「启用」的 id（启动重放只挑这些）。顺序不定，调用方自己排序。
pub fn enabled_ids(conn: &Connection) -> Result<Vec<String>, CoreError> {
    ensure_tables(conn)?;
    let mut stmt = conn
        .prepare("SELECT id FROM analysis_file_sources WHERE enabled <> 0 ORDER BY display_name")
        .map_err(|e| storage_err("enabled_ids_prepare", e.to_string()))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| storage_err("enabled_ids_query", e.to_string()))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| storage_err("enabled_ids_row", e.to_string()))
}

/// 整表的 id → 停用位（登记页一次读全，省得逐行查）。
pub fn enabled_map(
    conn: &Connection,
) -> Result<std::collections::BTreeMap<String, bool>, CoreError> {
    ensure_tables(conn)?;
    let mut stmt = conn
        .prepare("SELECT id, enabled FROM analysis_file_sources")
        .map_err(|e| storage_err("enabled_map_prepare", e.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0))
        })
        .map_err(|e| storage_err("enabled_map_query", e.to_string()))?;
    let mut out = std::collections::BTreeMap::new();
    for row in rows {
        let (id, enabled) = row.map_err(|e| storage_err("enabled_map_row", e.to_string()))?;
        out.insert(id, enabled);
    }
    Ok(out)
}

/// 停用 / 启用（停用只影响启动重放，不删行、不删产物）。返回是否命中一行。
///
/// 与源层登记 `analysis_attach_sources.enabled` 同一语义，面板把两处的"停用"画成同一种状态。
pub fn set_enabled(conn: &Connection, id: &str, enabled: bool) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    conn.execute(
        "UPDATE analysis_file_sources SET enabled = ?2, updated_at = CURRENT_TIMESTAMP
         WHERE id = ?1",
        params![id, i64::from(enabled)],
    )
    .map(|n| n > 0)
    .map_err(|e| storage_err("set_enabled", e.to_string()))
}

/// 内置源（项目文件 / 全局资产）的 schema 名是保留字，不可移除、不与用户源抢名。
pub const BUILTIN_SCHEMAS: [&str; 2] = ["project", "global"];

/// 是不是内置源的 schema 名。
pub fn is_builtin_schema(name: &str) -> bool {
    BUILTIN_SCHEMAS
        .iter()
        .any(|builtin| builtin.eq_ignore_ascii_case(name))
}

/// 删登记（**不碰实例**：`DROP SCHEMA` 是运行态动作，由上层先删对象再删行）。
pub fn delete(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    conn.execute(
        "DELETE FROM analysis_file_sources WHERE id = ?1",
        params![id],
    )
    .map(|n| n > 0)
    .map_err(|e| storage_err("delete", e.to_string()))
}

/// 已占用的 schema 名（给"重名加 `_2`"用）。`except_id` 排除正在改的那一行。
pub fn taken_schemas(conn: &Connection, except_id: Option<&str>) -> Result<Vec<String>, CoreError> {
    ensure_tables(conn)?;
    let mut stmt = conn
        .prepare(
            "SELECT schema_name FROM analysis_file_sources
             WHERE id IS NOT ?1 ORDER BY schema_name",
        )
        .map_err(|e| storage_err("taken_prepare", e.to_string()))?;
    let rows = stmt
        .query_map(params![except_id], |row| row.get::<_, String>(0))
        .map_err(|e| storage_err("taken_query", e.to_string()))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| storage_err("taken_row", e.to_string()))
}

/// 已占用的显示名（给"重名加 `（2）`"用）。
pub fn taken_names(conn: &Connection, except_id: Option<&str>) -> Result<Vec<String>, CoreError> {
    ensure_tables(conn)?;
    let mut stmt = conn
        .prepare(
            "SELECT display_name FROM analysis_file_sources
             WHERE id IS NOT ?1 ORDER BY display_name",
        )
        .map_err(|e| storage_err("taken_names_prepare", e.to_string()))?;
    let rows = stmt
        .query_map(params![except_id], |row| row.get::<_, String>(0))
        .map_err(|e| storage_err("taken_names_query", e.to_string()))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| storage_err("taken_names_row", e.to_string()))
}

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<FileSourceRow> {
    let roots_json: String = row.get(3)?;
    // 脏 JSON 不丢整行：roots 退化成空，显示名与 schema 仍能列出来（面板据此标断链）。
    let roots: Vec<String> = serde_json::from_str(&roots_json).unwrap_or_else(|error| {
        tracing::warn!(%error, "analysis_file_sources.roots_json 解析失败，按空处理");
        Vec::new()
    });
    Ok(FileSourceRow {
        id: row.get(0)?,
        display_name: row.get(1)?,
        schema_name: row.get(2)?,
        roots,
        options_json: row.get(4)?,
        sql_text: row.get(5)?,
        table_count: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn conflict_reason(err: &rusqlite::Error, name: &str, schema: &str) -> Option<String> {
    let rusqlite::Error::SqliteFailure(_, Some(message)) = err else {
        return None;
    };
    if message.contains("idx_analysis_file_sources_schema")
        || (message.contains("UNIQUE") && message.contains("schema_name"))
    {
        return Some(format!("schema 已被占用：{schema}"));
    }
    if message.contains("idx_analysis_file_sources_name")
        || (message.contains("UNIQUE") && message.contains("display_name"))
    {
        return Some(format!("源名已被占用：{name}"));
    }
    None
}

fn storage_err(op: &str, reason: String) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "analysis_file_sources".to_string(),
        operation: op.to_string(),
        reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().expect("memory db");
        ensure_tables(&c).expect("ensure tables");
        c
    }

    fn row(name: &str, schema: &str) -> FileSourceRow {
        FileSourceRow::new(
            name,
            schema,
            vec![r"D:\data\sales-2024".to_string()],
            r#"{"recurse":true}"#,
        )
    }

    /// 内置源的显示名也住这张表（第一次改名时现建一条）：`project` / `global`
    /// 不是特殊行，照常插入、照常改名，重名一样被唯一索引挡住。
    #[test]
    fn builtin_schema_can_be_registered_and_renamed() {
        let c = conn();
        let mut builtin = FileSourceRow::new(
            "我的项目 · 文件",
            "project",
            Vec::new(),
            r#"{"scope":"latest"}"#,
        );
        builtin.table_count = 0;
        insert(&c, &builtin).expect("insert builtin");
        assert!(is_builtin_schema("project"));
        assert_eq!(
            find_by_schema(&c, "project")
                .expect("find")
                .map(|row| row.display_name),
            Some("我的项目 · 文件".to_string())
        );
        update(&c, &builtin.id, Some("销售项目文件"), None, None).expect("rename");
        assert_eq!(
            find_by_schema(&c, "project")
                .expect("find")
                .map(|row| row.display_name),
            Some("销售项目文件".to_string())
        );
        // 改名不动 schema（SQL 里的 `project.P_x` 照旧）
        assert_eq!(
            find_by_schema(&c, "project")
                .expect("find")
                .map(|row| row.schema_name),
            Some("project".to_string())
        );
    }
    #[test]
    fn insert_list_and_find() {
        let c = conn();
        let a = row("2024 销售月报", "src_sales_2024");
        insert(&c, &a).expect("insert");
        let rows = list(&c).expect("list");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].display_name, "2024 销售月报");
        assert_eq!(rows[0].schema_name, "src_sales_2024");
        assert_eq!(rows[0].roots, vec![r"D:\data\sales-2024".to_string()]);
        assert_eq!(rows[0].options_json, r#"{"recurse":true}"#);
        assert_eq!(
            find(&c, &a.id).expect("find").map(|r| r.schema_name),
            Some("src_sales_2024".to_string())
        );
        assert_eq!(
            find_by_schema(&c, "src_sales_2024")
                .expect("by schema")
                .map(|r| r.id),
            Some(a.id.clone())
        );
    }

    /// `set_roots` 只改根路径：显示名 / 选项 / schema / SQL 都不许被顺带改掉
    /// （登记行表单里"改根路径"与"改名字"是两次独立写）。
    #[test]
    fn set_roots_touches_only_roots() {
        let c = conn();
        let mut a = row("根路径测试", "src_roots");
        a.sql_text = "SELECT 1".to_string();
        insert(&c, &a).expect("insert");

        let new_roots = vec![r"D:\data\b".to_string(), r"D:\data\c".to_string()];
        assert!(set_roots(&c, &a.id, &new_roots).expect("set_roots"));

        let got = find(&c, &a.id).expect("find").expect("row");
        assert_eq!(got.roots, new_roots);
        assert_eq!(got.display_name, "根路径测试");
        assert_eq!(got.schema_name, "src_roots");
        assert_eq!(got.options_json, r#"{"recurse":true}"#);
        assert_eq!(got.sql_text, "SELECT 1");

        assert!(
            !set_roots(&c, "src_missing", &new_roots).expect("missing"),
            "不存在的行要回 false，不能当成功"
        );
    }

    #[test]
    fn enabled_defaults_true_and_toggles() {
        let c = conn();
        let a = row("停用测试", "src_off");
        insert(&c, &a).expect("insert");
        assert_eq!(enabled_of(&c, &a.id).expect("read"), Some(true), "默认启用");
        assert_eq!(enabled_ids(&c).expect("ids"), vec![a.id.clone()]);
        assert!(set_enabled(&c, &a.id, false).expect("disable"));
        assert_eq!(
            enabled_of(&c, &a.id).expect("read"),
            Some(false),
            "停用要落库"
        );
        assert!(enabled_ids(&c).expect("ids").is_empty(), "停用不进重放清单");
        assert_eq!(
            enabled_map(&c).expect("map").get(&a.id).copied(),
            Some(false),
            "登记页按 id 取停用位"
        );
        // 停用不删行：列表里还在（面板据此画"已停用"）
        assert_eq!(list(&c).expect("list").len(), 1);
        assert!(set_enabled(&c, &a.id, true).expect("enable"));
        assert_eq!(enabled_of(&c, &a.id).expect("read"), Some(true));
        assert!(
            !set_enabled(&c, "fsrc_missing", true).expect("miss"),
            "未命中返回 false"
        );
        assert_eq!(enabled_of(&c, "fsrc_missing").expect("read"), None);
    }

    #[test]
    fn schema_is_unique_and_reason_is_readable() {
        let c = conn();
        insert(&c, &row("A", "src_a")).expect("first");
        let err = insert(&c, &row("B", "src_a")).expect_err("duplicate schema");
        assert!(format!("{err:?}").contains("schema 已被占用"), "{err:?}");
    }

    #[test]
    fn display_name_is_unique() {
        let c = conn();
        insert(&c, &row("同名", "src_a")).expect("first");
        let err = insert(&c, &row("同名", "src_b")).expect_err("duplicate name");
        assert!(format!("{err:?}").contains("源名已被占用"), "{err:?}");
    }

    #[test]
    fn update_only_touches_given_columns() {
        let c = conn();
        let a = row("旧名", "src_old");
        insert(&c, &a).expect("insert");
        assert!(update(&c, &a.id, Some("新名"), None, Some(3)).expect("update"));
        let got = find(&c, &a.id).expect("find").expect("row");
        assert_eq!(got.display_name, "新名");
        assert_eq!(got.schema_name, "src_old", "schema 不允许被 update 改");
        assert_eq!(got.table_count, 3);
        assert_eq!(got.options_json, r#"{"recurse":true}"#, "未给的列不动");
    }

    #[test]
    fn delete_reports_hit() {
        let c = conn();
        let a = row("待删", "src_x");
        insert(&c, &a).expect("insert");
        assert!(delete(&c, &a.id).expect("delete"));
        assert!(!delete(&c, &a.id).expect("second delete"));
        assert!(list(&c).expect("list").is_empty());
    }

    #[test]
    fn taken_lists_exclude_self() {
        let c = conn();
        let a = row("A", "src_a");
        let b = row("B", "src_b");
        insert(&c, &a).expect("a");
        insert(&c, &b).expect("b");
        let mut schemas = taken_schemas(&c, Some(&a.id)).expect("schemas");
        schemas.sort();
        assert_eq!(schemas, vec!["src_b".to_string()]);
        let names = taken_names(&c, None).expect("names");
        assert_eq!(names.len(), 2);
    }

    #[test]
    fn sql_text_round_trips_and_is_independent_of_update() {
        let c = conn();
        let mut a = row("有 SQL", "src_sql");
        a.sql_text = "CREATE SCHEMA IF NOT EXISTS \"src_sql\";".to_string();
        insert(&c, &a).expect("insert");
        assert_eq!(
            find(&c, &a.id).expect("find").expect("row").sql_text,
            "CREATE SCHEMA IF NOT EXISTS \"src_sql\";"
        );
        // 改名不动 SQL
        assert!(update(&c, &a.id, Some("新名"), None, None).expect("update"));
        assert_eq!(
            find(&c, &a.id).expect("find").expect("row").sql_text,
            "CREATE SCHEMA IF NOT EXISTS \"src_sql\";"
        );
        // 手改只动 SQL
        assert!(set_sql(&c, &a.id, "CREATE VIEW \"src_sql\".\"v\" AS SELECT 1;").expect("set"));
        let got = find(&c, &a.id).expect("find").expect("row");
        assert_eq!(got.sql_text, "CREATE VIEW \"src_sql\".\"v\" AS SELECT 1;");
        assert_eq!(got.display_name, "新名", "set_sql 不该碰显示名");
        assert!(
            !set_sql(&c, "nope", "SELECT 1").expect("miss"),
            "不存在的 id 返回 false"
        );
    }

    #[test]
    fn builtin_schemas_are_reserved() {
        assert!(is_builtin_schema("project"));
        assert!(is_builtin_schema("GLOBAL"));
        assert!(!is_builtin_schema("src_x"));
        assert!(!is_builtin_schema("analytics"));
    }

    #[test]
    fn empty_roots_json_degrades_but_row_stays() {
        let c = conn();
        c.execute(
            "INSERT INTO analysis_file_sources (id, display_name, schema_name, roots_json)
             VALUES ('P_fsrc_x', '坏行', 'src_bad', 'not json')",
            [],
        )
        .expect("raw insert");
        let rows = list(&c).expect("list");
        assert_eq!(rows.len(), 1);
        assert!(rows[0].roots.is_empty());
        assert_eq!(rows[0].schema_name, "src_bad");
    }
}
