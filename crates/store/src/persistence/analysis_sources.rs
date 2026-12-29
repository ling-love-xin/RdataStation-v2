//! 分析源登记（**只读投影**，052 起）
//!
//! 052 删掉了旧表 `analysis_sources`。登记的真相是两张表：
//!
//! - `analysis_attach_sources`：一行 = 一条 ATTACH 原文（别名唯一索引在这张表上），
//!   053 起自带 `conn_id`（这行来自哪条连接；空 = 手写行）；
//! - `connections.analysis_alias`：**项目级**连接侧的「已写入分析源」标识（非空 = 已写入，值 = 别名）。
//!
//! 为什么要两处：项目级连接（`P_*`）的标识能存在项目库的连接表上；全局连接（`G_*`，记录在
//! `global.db`）在项目库里没有那一列可写——它的「已写入**本项目**的分析源」事实就是登记行本身
//! （跨项目不该共用一个别名，所以不往 global.db 写标识）。
//!
//! 本模块只剩三件事：
//!
//! 1. 把两张表投影成面板要的 [`AnalysisSourceRow`]（`connection_id` / `path` 都是**算出来的**，
//!    不再单独存一份，避免两处真相）；
//! 2. 维护两张**进程级快照**：连接 → 别名、主源（执行侧工作线程拿不到项目根，只认这两份）；
//! 3. 主源（未限定名的解析者）的读写：单行表 `analysis_primary`（036）。
//!
//! 「挂没挂」仍不是本模块的事：那是运行态事实（`duckdb_databases()` 里有没有这个别名），
//! 对账在面板与重放（`federation::bootstrap`）里做。

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::HashMap;
use std::sync::RwLock;

use shared::error::{CoreError, StorageError};

/// 连接 id → 别名 的**进程级快照**（由 [`publish_from_connections`] 整体换掉）。
static ALIASES_BY_CONN: std::sync::LazyLock<RwLock<HashMap<String, String>>> =
    std::sync::LazyLock::new(|| RwLock::new(HashMap::new()));

/// 从两张表重建快照：登记行的 `conn_id`（含全局连接）+ 项目级连接的 051 标识。
///
/// 登记行是「已写入分析源」的本义；051 那一列是项目级连接的便捷视图（行丢了对账会补，
/// 补之前快照也不该装作没登记，所以两处都读）。
pub fn publish_from_connections(conn: &Connection) {
    let mut map = ALIASES_BY_CONN
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.clear();

    // 1. 登记行自带的来源连接（G_ / P_ 一视同仁）
    if let Ok(mut stmt) = conn.prepare(
        "SELECT conn_id, alias FROM analysis_attach_sources
          WHERE conn_id IS NOT NULL AND conn_id <> ''",
    ) && let Ok(rows) = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) {
        for (conn_id, alias) in rows.flatten() {
            map.insert(conn_id, alias);
        }
    }

    // 2. 项目级连接的标识（行可能还没补回来，这里仍算已登记）
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, analysis_alias FROM connections
         WHERE analysis_alias IS NOT NULL AND analysis_alias <> ''",
    ) else {
        return;
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) else {
        return;
    };
    for (conn_id, alias) in rows.flatten() {
        map.entry(conn_id).or_insert(alias);
    }
}

fn clear_aliases() {
    ALIASES_BY_CONN
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
}

/// 取某条连接在项目里登记的别名（没有登记 / 快照还没发布 → `None`）。
pub fn alias_for_connection(conn_id: &str) -> Option<String> {
    ALIASES_BY_CONN
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(conn_id)
        .cloned()
}

/// 这条连接在**当前项目**里有没有写入分析源（= 快照里有别名）。
pub fn is_registered(conn_id: &str) -> bool {
    alias_for_connection(conn_id).is_some()
}

/// 当前项目登记过的连接清单：`(连接 id, 别名)`，按连接 id 排序。
///
/// 用途：**执行侧**要回答“本项目有哪些源可以进联邦会话”（编辑器切联邦档时组装源清单），
/// 而工作线程拿不到项目根。
pub fn registered_connections() -> Vec<(String, String)> {
    let map = ALIASES_BY_CONN
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut rows: Vec<(String, String)> = map
        .iter()
        .map(|(conn_id, alias)| (conn_id.clone(), alias.clone()))
        .collect();
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    rows
}

/// 这条连接在**本项目**里的别名（登记行 → 051 标识，两级）。
///
/// 先认登记行的 `conn_id`（053）：全局连接（`G_*`）在项目库里没有连接表那一列，
/// 它的别名只存在于登记行；项目级连接两处应当一致，行在就以行为准。
pub fn analysis_alias_of(conn: &Connection, conn_id: &str) -> Option<String> {
    if let Ok(Some(row)) = crate::persistence::attach_sources::find_by_conn(conn, conn_id) {
        return Some(row.alias);
    }
    conn.query_row(
        "SELECT analysis_alias FROM connections WHERE id = ?1",
        params![conn_id],
        |row| row.get::<_, Option<String>>(0),
    )
    .optional()
    .ok()
    .flatten()
    .flatten()
}

/// 写/清这条连接的「已写入分析源」标识（`None` = 撤登记）。
///
/// 只动**项目库连接表**那一列。全局连接（`G_*`）在项目库里没有这一行：它的标识就是登记行
/// 本身（行已由调用方写好 / 删好），这里按"没有列可写"收尾，不当作失败——
/// 否则加源向导会出现「挂上了、行也写了，却报标识写失败」。
pub fn set_analysis_alias(
    conn: &Connection,
    conn_id: &str,
    alias: Option<&str>,
) -> Result<(), CoreError> {
    // 裸项目（还没跑过迁移）没有连接表：与"全局连接没有列可写"同一种情形。
    let has_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'connections')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    let changed = if has_table {
        conn.execute(
            "UPDATE connections SET analysis_alias = ?1, updated_at = CURRENT_TIMESTAMP WHERE id = ?2",
            params![alias, conn_id],
        )
        .map_err(|e| storage_err("set_analysis_alias", e.to_string()))?
    } else {
        0
    };
    if changed == 0 {
        // 全局连接：登记行在（或刚被删）就是它该有的状态，没有列可写。
        let has_own_row = crate::persistence::attach_sources::find_by_conn(conn, conn_id)
            .unwrap_or(None)
            .is_some();
        if has_own_row || alias.is_none() {
            return Ok(());
        }
        return Err(storage_err(
            "set_analysis_alias",
            format!("连接不存在：{conn_id}"),
        ));
    }
    Ok(())
}

/// 项目登记的主源别名（**进程级快照**）。
static PRIMARY_ALIAS: std::sync::LazyLock<RwLock<Option<String>>> =
    std::sync::LazyLock::new(|| RwLock::new(None));

/// 当前打开的项目根（随 [`publish_project`] 更新）。
static PROJECT_ROOT: std::sync::LazyLock<RwLock<Option<std::path::PathBuf>>> =
    std::sync::LazyLock::new(|| RwLock::new(None));

/// 当前打开的项目根（没有项目 → `None`）。
pub fn current_project_root() -> Option<std::path::PathBuf> {
    PROJECT_ROOT
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// 取项目登记的主源别名（没登记 / 快照还没发布 → `None`）。
pub fn primary_alias_cached() -> Option<String> {
    PRIMARY_ALIAS
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn publish_primary(alias: Option<String>) {
    let mut slot = PRIMARY_ALIAS
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *slot = alias;
}

fn storage_err(op: &str, reason: String) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "analysis_attach_sources".to_string(),
        operation: op.to_string(),
        reason,
    })
}

/// 源的种类（= 登记表的 `conn_kind`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisSourceKind {
    /// 既有连接（凭据由 `analysis_credentials` 持有）。
    Conn,
    /// 数据库文件（本体路径在 `attach_before`）。
    DbFile,
}

impl AnalysisSourceKind {
    pub const ALL: [Self; 2] = [Self::Conn, Self::DbFile];

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Conn => "conn",
            Self::DbFile => "dbfile",
        }
    }

    /// 从库值解析：未知值返回 `None`（不猜、不静默改写，由上层决定怎么报）。
    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "conn" => Some(Self::Conn),
            "dbfile" => Some(Self::DbFile),
            _ => None,
        }
    }
}

/// 一条登记（**投影**，不是一行表记录）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AnalysisSourceRow {
    pub id: String,
    /// 展示名（连接名 / 文件名）。
    pub name: String,
    pub kind: AnalysisSourceKind,
    /// `kind = Conn` 时的来源连接 id（登记行的 `conn_id`；旧行回落到 051 标识）。
    pub connection_id: Option<String>,
    /// `kind = DbFile` 时的本体绝对路径（取自 `attach_before`）。
    pub path: Option<String>,
    /// SQL 别名 = 挂载后 `duckdb_databases().database_name`。
    pub alias: String,
    pub created_at: String,
    pub updated_at: String,
}

/// 打开项目库（只开，不造骨架）。
pub fn open_in_project(project_root: &std::path::Path) -> Result<Connection, CoreError> {
    let layout = paths::ProjectPaths::new(project_root);
    // 项目还没落 `.RSmeta` 时也要能读（第一次挂源就发生在项目刚打开时）。
    std::fs::create_dir_all(layout.meta_dir())
        .map_err(|e| storage_err("create_RSmeta", e.to_string()))?;
    Connection::open(layout.project_db()).map_err(|e| storage_err("open_project_db", e.to_string()))
}

/// 主源表的兜底建表（`analysis_primary`，迁移 036；没跑过也能读写）。
fn ensure_primary(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS analysis_primary (
            singleton  INTEGER PRIMARY KEY CHECK (singleton = 1),
            alias      TEXT NOT NULL,
            updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
        );",
    )
    .map_err(|e| storage_err("ensure_primary", e.to_string()))
}

/// 读登记表的投影（`analysis_attach_sources` ⟕ `connections`），按别名排序。
///
/// 读不懂的 `conn_kind` 跳过并 warn：让面板少一行，而不是把一条读不懂的行硬塞进树里。
pub fn list(conn: &Connection) -> Result<Vec<AnalysisSourceRow>, CoreError> {
    // 053 的 `conn_id` 列没跑过迁移时也要能读：先让登记表补齐（幂等建表 + 补列）。
    crate::persistence::attach_sources::ensure_tables(conn)?;
    // 项目库还没跑过迁移时 `connections` 可能不存在：那样就只读登记表本身
    // （连接 id 是投影出来的补充信息，不该因它缺表让整棵树读不出来）。
    let has_connections: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'connections')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    let sql = if has_connections {
        "SELECT a.id, a.display_name, a.conn_kind,
                CASE WHEN a.conn_kind = 'conn' THEN COALESCE(a.conn_id, c.id) END,
                CASE WHEN a.conn_kind = 'dbfile' THEN a.attach_before END,
                a.alias, a.created_at, a.updated_at
           FROM analysis_attach_sources a
           LEFT JOIN connections c ON c.analysis_alias = a.alias
          ORDER BY a.alias"
    } else {
        "SELECT a.id, a.display_name, a.conn_kind, a.conn_id,
                CASE WHEN a.conn_kind = 'dbfile' THEN a.attach_before END,
                a.alias, a.created_at, a.updated_at
           FROM analysis_attach_sources a
          ORDER BY a.alias"
    };
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| storage_err("list_prepare", e.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
            ))
        })
        .map_err(|e| storage_err("list_query", e.to_string()))?;

    let mut out = Vec::new();
    for row in rows {
        let (id, name, conn_kind, connection_id, path, alias, created_at, updated_at) =
            row.map_err(|e| storage_err("list_row", e.to_string()))?;
        let Some(kind) = AnalysisSourceKind::from_db_str(&conn_kind) else {
            tracing::warn!(conn_kind = %conn_kind, alias = %alias, "登记行的 conn_kind 不认识，已跳过");
            continue;
        };
        out.push(AnalysisSourceRow {
            id,
            name,
            kind,
            connection_id,
            path,
            alias,
            created_at,
            updated_at,
        });
    }
    Ok(out)
}

/// 读**某个项目**的登记表（读路径不造项目骨架：文件不在就返回空）。
pub fn list_in_project(
    project_root: &std::path::Path,
) -> Result<Vec<AnalysisSourceRow>, CoreError> {
    let path = paths::ProjectPaths::new(project_root).project_db();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let conn =
        Connection::open(&path).map_err(|e| storage_err("open_project_db", e.to_string()))?;
    list(&conn)
}

/// 读登记表并把两张进程级快照一起发布：连接 → 别名、主源。
pub fn publish_project(
    project_root: &std::path::Path,
) -> Result<Vec<AnalysisSourceRow>, CoreError> {
    if let Ok(mut slot) = PROJECT_ROOT.write() {
        *slot = Some(project_root.to_path_buf());
    }
    let path = paths::ProjectPaths::new(project_root).project_db();
    if !path.exists() {
        clear_aliases();
        publish_primary(None);
        return Ok(Vec::new());
    }
    let conn =
        Connection::open(&path).map_err(|e| storage_err("open_project_db", e.to_string()))?;
    let rows = list(&conn)?;
    let primary = primary(&conn)?;
    publish_from_connections(&conn);
    publish_primary(primary);
    Ok(rows)
}

/// 关掉项目（没有项目了）：清空项目根与两张快照。
pub fn clear_project() {
    if let Ok(mut slot) = PROJECT_ROOT.write() {
        *slot = None;
    }
    clear_aliases();
    publish_primary(None);
}

/// 项目登记的主源别名（权威读：`analysis_primary`）。
pub fn primary(conn: &Connection) -> Result<Option<String>, CoreError> {
    ensure_primary(conn)?;
    conn.query_row(
        "SELECT alias FROM analysis_primary WHERE singleton = 1",
        [],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(|e| storage_err("primary", e.to_string()))
}

/// 设 / 清主源；`None` 或空串 = 清掉。
pub fn set_primary(conn: &Connection, alias: Option<&str>) -> Result<(), CoreError> {
    ensure_primary(conn)?;
    match alias.map(str::trim).filter(|alias| !alias.is_empty()) {
        Some(alias) => {
            conn.execute(
                "INSERT INTO analysis_primary (singleton, alias, updated_at)
                 VALUES (1, ?1, CURRENT_TIMESTAMP)
                 ON CONFLICT(singleton) DO UPDATE SET alias = excluded.alias,
                                                      updated_at = CURRENT_TIMESTAMP",
                params![alias],
            )
            .map_err(|e| storage_err("set_primary", e.to_string()))?;
        }
        None => {
            conn.execute("DELETE FROM analysis_primary WHERE singleton = 1", [])
                .map_err(|e| storage_err("clear_primary", e.to_string()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! 全局连接（`G_*`）在项目库里的投影：没有 051 那一列可写，事实就是登记行本身。

    use super::*;
    use crate::migration::{MigrationManager, MigrationType};

    fn migrated() -> (Connection, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "rds_analysis_sources_{}_{}",
            std::process::id(),
            uuid_like()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let db_path = dir.join("project.db");
        MigrationManager::new()
            .migrate(&db_path, MigrationType::ProjectMeta)
            .expect("项目库迁移应能跑");
        (Connection::open(&db_path).expect("open"), dir)
    }

    fn uuid_like() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    }

    fn conn_row(conn_id: &str, alias: &str) -> crate::persistence::attach_sources::AttachSourceRow {
        let mut row = crate::persistence::attach_sources::AttachSourceRow::draft(
            format!("src_{alias}"),
            alias,
        );
        row.data_type = "postgres".to_string();
        row.conn_kind = "conn".to_string();
        row.display_name = "全局库".to_string();
        row.attach_before = "host=10.0.0.9 port=5432 user=rds dbname=shop".to_string();
        row.conn_id = Some(conn_id.to_string());
        row
    }

    #[test]
    fn global_connection_row_projects_its_connection_id_and_counts_as_registered() {
        let (c, dir) = migrated();
        crate::persistence::attach_sources::insert(&c, &conn_row("G_conn_shop", "g_shop"))
            .expect("写登记行");

        // 项目库 connections 里没有 G_conn_shop —— 走登记行的 conn_id
        let rows = list(&c).expect("list");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].connection_id.as_deref(), Some("G_conn_shop"));

        assert_eq!(
            analysis_alias_of(&c, "G_conn_shop").as_deref(),
            Some("g_shop")
        );

        // 没有列可写，但行在 = 标识成立，不应当报失败
        set_analysis_alias(&c, "G_conn_shop", Some("g_shop")).expect("全局连接标识不该报错");
        set_analysis_alias(&c, "G_conn_shop", None).expect("清标识按幂等收尾");

        publish_from_connections(&c);
        assert_eq!(
            alias_for_connection("G_conn_shop").as_deref(),
            Some("g_shop")
        );
        assert!(is_registered("G_conn_shop"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dbfile_row_never_projects_a_connection_id() {
        let (c, dir) = migrated();
        // 一条项目级连接，标识是 `wh`；同时有一行库文件恰好也叫 `wh`（别名相撞的历史脏数据）
        c.execute(
            "INSERT INTO connections (id, name, driver, analysis_alias) VALUES ('P_conn_1', '仓库', 'duckdb', 'wh')",
            [],
        )
        .expect("插连接");
        let mut file = crate::persistence::attach_sources::AttachSourceRow::draft("src_wh", "wh");
        file.attach_before = "D:/data/wh.duckdb".to_string();
        crate::persistence::attach_sources::insert(&c, &file).expect("写库文件行");

        let rows = list(&c).expect("list");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, AnalysisSourceKind::DbFile);
        assert_eq!(
            rows[0].connection_id, None,
            "库文件行不来自连接：别名撞上也不许投影出 connection_id"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
