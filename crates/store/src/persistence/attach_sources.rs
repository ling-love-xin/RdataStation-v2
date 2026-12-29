//! 源层登记：**一行 = 一条 ATTACH 原文**
//!
//! 口径见 `docs/architecture/layout/add-source-registry.md` §2.1：
//!
//! - `attach_before` 是 `AS` 之前那一串（`''` / DSN / URI / 库文件路径），可含 `password=:pwd`；
//! - `attach_after` 是 `AS` 之后括号里的 JSON 键值（`READ_ONLY` 等），**不存 `TYPE` / `SECRET`**；
//! - `data_type` 决定括号里的 `TYPE`，`cred_id` 决定要不要写 `SECRET`——两处真相会被界面改歪；
//! - 口令不在这张表：只在 `analysis_credentials.keys_enc` 一处密文。
//!
//! 旧表 `analysis_sources`（`connection_id` + `path` + `mount_kind` + `secret_enc`）本阶段
//! 不删不改：新版读写走本模块，旧通路在 050 收尾时退役（迁移 047 已把可判定的旧行回填过来）。
//!
//! 迁移：`crates/store/migrations/project_meta/047_analysis_attach_sources.sql`
//! （`conn_id` 由 053 补上）；本模块另留 [`ensure_tables`] 作回退修复
//! （与 `analysis_sources` 同一种做法）。

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::HashSet;

use shared::error::{CoreError, StorageError};

/// 支持的 `data_type`（= 括号里的 `TYPE` 来源；`oracle` 落 `oracle_scanner`）。
pub const DATA_TYPES: [&str; 5] = ["duckdb", "sqlite", "postgres", "mysql", "oracle"];

/// 接入形态：网络连接（要凭据）还是库文件（只认路径）。
pub const CONN_KINDS: [&str; 2] = ["conn", "dbfile"];

/// 一条登记（= 项目库的一行）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AttachSourceRow {
    pub id: String,
    /// ATTACH 后的 catalog 名；面板节点名；受保留字限制。
    pub alias: String,
    /// 显示名（可空，空则由界面回退显示 `alias`）。
    pub display_name: String,
    /// `duckdb` / `sqlite` / `postgres` / `mysql` / `oracle`。[`DATA_TYPES`]
    pub data_type: String,
    /// `conn` / `dbfile`。[`CONN_KINDS`]
    pub conn_kind: String,
    /// 这行来自哪条连接（项目级 `P_*` / 全局 `G_*` 一视同仁）。
    ///
    /// `None` = 手写行（连接串直接写在 `attach_before` 里，没有连接记录），合法。
    /// 全局连接在项目库没有 `analysis_alias` 列可写，它的「已写入分析源」事实就是本行。
    pub conn_id: Option<String>,
    /// `AS` 之前原文。
    pub attach_before: String,
    /// `AS` 之后括号的 JSON 键值（`{}` = 空）。
    pub attach_after: String,
    /// 指向 `analysis_credentials.id`；空 = 连接串自带全部参数，不建 secret。
    pub cred_id: Option<String>,
    /// 启动是否重放。
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl AttachSourceRow {
    /// 新建一行的骨架（`id` 由调用方给，时间由库填）。
    pub fn draft(id: impl Into<String>, alias: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            alias: alias.into(),
            display_name: String::new(),
            data_type: "duckdb".to_string(),
            conn_kind: "dbfile".to_string(),
            conn_id: None,
            attach_before: String::new(),
            attach_after: "{}".to_string(),
            cred_id: None,
            enabled: true,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }
}

fn storage_err(op: &str, reason: String) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "analysis_attach_sources".to_string(),
        operation: op.to_string(),
        reason,
    })
}

/// 确保表存在（迁移 047 没跑时也能读写）。
pub fn ensure_tables(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS analysis_attach_sources (
            id            TEXT PRIMARY KEY,
            alias         TEXT NOT NULL,
            display_name  TEXT NOT NULL DEFAULT '',
            data_type     TEXT NOT NULL,
            conn_kind     TEXT NOT NULL,
            conn_id       TEXT,
            attach_before TEXT NOT NULL DEFAULT '',
            attach_after  TEXT NOT NULL DEFAULT '{}',
            cred_id       TEXT,
            enabled       INTEGER NOT NULL DEFAULT 1,
            created_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            updated_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_analysis_attach_sources_alias
            ON analysis_attach_sources(alias);
        CREATE INDEX IF NOT EXISTS idx_analysis_attach_sources_cred
            ON analysis_attach_sources(cred_id);
        CREATE INDEX IF NOT EXISTS idx_analysis_attach_sources_kind
            ON analysis_attach_sources(conn_kind);
        CREATE INDEX IF NOT EXISTS idx_analysis_attach_sources_conn
            ON analysis_attach_sources(conn_id);",
    )
    .map_err(|e| storage_err("ensure_tables", e.to_string()))?;

    // 053 之前的库没有 `conn_id`（ADD COLUMN 在 SQLite 里没有 IF NOT EXISTS）：
    // 补一列，让「这条源来自哪条连接」在旧库里也能读出来。
    let has_conn_id: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('analysis_attach_sources')
                            WHERE name = 'conn_id')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if !has_conn_id {
        conn.execute(
            "ALTER TABLE analysis_attach_sources ADD COLUMN conn_id TEXT",
            [],
        )
        .map_err(|e| storage_err("add_conn_id", e.to_string()))?;
    }
    Ok(())
}

const COLUMNS: &str = "id, alias, display_name, data_type, conn_kind, attach_before, \
                       attach_after, cred_id, enabled, created_at, updated_at, conn_id";

fn parse_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AttachSourceRow> {
    Ok(AttachSourceRow {
        id: row.get(0)?,
        alias: row.get(1)?,
        display_name: row.get(2)?,
        data_type: row.get(3)?,
        conn_kind: row.get(4)?,
        attach_before: row.get(5)?,
        attach_after: row.get(6)?,
        cred_id: row.get(7)?,
        enabled: row.get::<_, i64>(8)? != 0,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
        conn_id: row.get(11)?,
    })
}

/// 全部登记行，按别名排序（面板顺序要稳定）。
///
/// 未知 `data_type` / `conn_kind` 的行**跳过并记 warn**：宁可面板少一行，
/// 也不把一条读不懂的行硬塞进树里（与 `analysis_sources::list` 同一取舍）。
pub fn list(conn: &Connection) -> Result<Vec<AttachSourceRow>, CoreError> {
    ensure_tables(conn)?;
    let sql = format!("SELECT {COLUMNS} FROM analysis_attach_sources ORDER BY alias");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| storage_err("list_prepare", e.to_string()))?;
    let rows = stmt
        .query_map([], parse_row)
        .map_err(|e| storage_err("list_query", e.to_string()))?;

    let mut out = Vec::new();
    for row in rows {
        let row = row.map_err(|e| storage_err("list_row", e.to_string()))?;
        if !DATA_TYPES.contains(&row.data_type.as_str())
            || !CONN_KINDS.contains(&row.conn_kind.as_str())
        {
            tracing::warn!(
                alias = %row.alias,
                data_type = %row.data_type,
                conn_kind = %row.conn_kind,
                "analysis_attach_sources 行有未知 data_type / conn_kind，已跳过"
            );
            continue;
        }
        out.push(row);
    }
    Ok(out)
}

/// 只取 `enabled = 1` 的行（启动重放用）。
pub fn list_enabled(conn: &Connection) -> Result<Vec<AttachSourceRow>, CoreError> {
    Ok(list(conn)?.into_iter().filter(|r| r.enabled).collect())
}

/// 按 id 取一条。
pub fn find(conn: &Connection, id: &str) -> Result<Option<AttachSourceRow>, CoreError> {
    ensure_tables(conn)?;
    let sql = format!("SELECT {COLUMNS} FROM analysis_attach_sources WHERE id = ?1");
    conn.query_row(&sql, params![id], parse_row)
        .optional()
        .map_err(|e| storage_err("find", e.to_string()))
}

/// 这条连接在登记表里对应的那一行（全局 `G_*` 与项目 `P_*` 走同一条查询）。
///
/// 一个连接在一个项目里只该有一行（别名唯一索引才是"一条 ATTACH"的守卫），
/// 历史脏数据有多行时按别名排序取第一条，并在日志里说出来——不替用户删。
pub fn find_by_conn(
    conn: &Connection,
    conn_id: &str,
) -> Result<Option<AttachSourceRow>, CoreError> {
    ensure_tables(conn)?;
    let sql =
        format!("SELECT {COLUMNS} FROM analysis_attach_sources WHERE conn_id = ?1 ORDER BY alias");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| storage_err("find_by_conn_prepare", e.to_string()))?;
    let mut rows = stmt
        .query_map(params![conn_id], parse_row)
        .map_err(|e| storage_err("find_by_conn_query", e.to_string()))?;
    let first = rows
        .next()
        .transpose()
        .map_err(|e| storage_err("find_by_conn_row", e.to_string()))?;
    if first.is_some() && rows.next().transpose().ok().flatten().is_some() {
        tracing::warn!(conn_id = %conn_id, "同一连接在登记表里有多行，只认别名排序第一行");
    }
    Ok(first)
}

/// 已占用的别名（`except_id` = 正在改名的那一行，排除自己）。
pub fn taken_aliases(conn: &Connection, except_id: Option<&str>) -> Result<Vec<String>, CoreError> {
    ensure_tables(conn)?;
    let mut stmt = conn
        .prepare("SELECT alias FROM analysis_attach_sources WHERE id <> ?1")
        .map_err(|e| storage_err("taken_aliases_prepare", e.to_string()))?;
    let rows = stmt
        .query_map(params![except_id.unwrap_or("")], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|e| storage_err("taken_aliases_query", e.to_string()))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| storage_err("taken_aliases_row", e.to_string()))?);
    }
    Ok(out)
}

/// 保存前校验（**不猜、不静默改写**）：形状不对就带回可读原因，由界面落到行状态上。
///
/// 保留字（`order` / `temp` / `left` …）不在这里判：那张表属于 SQL 生成侧
/// （`engine::duckdb::federation::registry::RESERVED_ALIASES`），store 不重复一份。
pub fn validate(row: &AttachSourceRow, taken: &[String]) -> Result<(), String> {
    if row.id.trim().is_empty() {
        return Err("缺少 id".to_string());
    }
    let alias = row.alias.trim();
    if alias.is_empty() {
        return Err("别名不能为空".to_string());
    }
    if !alias.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("别名只能用字母、数字、下划线".to_string());
    }
    if alias.len() > 64 {
        return Err("别名不能超过 64 个字符".to_string());
    }
    let lowered = alias.to_ascii_lowercase();
    if taken.iter().any(|t| t.to_ascii_lowercase() == lowered) {
        return Err(format!("别名 {alias} 已被占用"));
    }
    if !DATA_TYPES.contains(&row.data_type.as_str()) {
        return Err(format!("未知类型 {}", row.data_type));
    }
    if !CONN_KINDS.contains(&row.conn_kind.as_str()) {
        return Err(format!("未知接入形态 {}", row.conn_kind));
    }

    // 库文件：只认路径，不许挂凭据；类型只能是 duckdb / sqlite
    if row.conn_kind == "dbfile" {
        if !matches!(row.data_type.as_str(), "duckdb" | "sqlite") {
            return Err("库文件类型的源只能是 duckdb / sqlite".to_string());
        }
        if row.attach_before.trim().is_empty() {
            return Err("库文件源必须给出文件路径".to_string());
        }
        if row.cred_id.is_some() {
            return Err("库文件源不需要凭据".to_string());
        }
    } else if matches!(row.data_type.as_str(), "duckdb" | "sqlite") {
        return Err("duckdb / sqlite 只能登记成库文件源".to_string());
    }

    // `:pwd` 只允许出现在 AS 前（它是连接串里的占位，括号里的键值不认）
    if row.attach_after.contains(":pwd") {
        return Err(":pwd 只能出现在 AS 前的连接串里".to_string());
    }
    let after = row.attach_after.trim();
    if after.is_empty() {
        return Err("AS 后选项不能为空串（无选项用 {}）".to_string());
    }
    let parsed: serde_json::Value =
        serde_json::from_str(after).map_err(|e| format!("AS 后选项不是合法 JSON：{e}"))?;
    if !parsed.is_object() {
        return Err("AS 后选项必须是 JSON 对象".to_string());
    }

    // 口令占位与凭据互斥：既没凭据又要口令，等于没处解密
    if row.conn_kind == "conn" && row.attach_before.contains(":pwd") && row.cred_id.is_none() {
        return Err("连接串用了 :pwd，但没有指定凭据".to_string());
    }
    Ok(())
}

/// 新增一行（形状不对直接拒绝；不做"自动改一改再存"）。
pub fn insert(conn: &Connection, row: &AttachSourceRow) -> Result<(), CoreError> {
    ensure_tables(conn)?;
    let taken = taken_aliases(conn, Some(row.id.as_str()))?;
    if let Err(reason) = validate(row, &taken) {
        return Err(storage_err("insert", reason));
    }
    conn.execute(
        "INSERT INTO analysis_attach_sources
            (id, alias, display_name, data_type, conn_kind, conn_id, attach_before, attach_after,
             cred_id, enabled, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                 CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        params![
            row.id,
            row.alias.trim(),
            row.display_name,
            row.data_type,
            row.conn_kind,
            row.conn_id,
            row.attach_before,
            row.attach_after.trim(),
            row.cred_id,
            row.enabled as i64,
        ],
    )
    .map(|_| ())
    .map_err(|e| storage_err("insert", e.to_string()))
}

/// 整行保存（改别名 / 改目标 / 换凭据都走这里）。
pub fn update(conn: &Connection, row: &AttachSourceRow) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    let taken = taken_aliases(conn, Some(row.id.as_str()))?;
    if let Err(reason) = validate(row, &taken) {
        return Err(storage_err("update", reason));
    }
    conn.execute(
        "UPDATE analysis_attach_sources SET
            alias = ?2, display_name = ?3, data_type = ?4, conn_kind = ?5,
            attach_before = ?6, attach_after = ?7, cred_id = ?8, enabled = ?9,
            conn_id = ?10,
            updated_at = CURRENT_TIMESTAMP
         WHERE id = ?1",
        params![
            row.id,
            row.alias.trim(),
            row.display_name,
            row.data_type,
            row.conn_kind,
            row.attach_before,
            row.attach_after.trim(),
            row.cred_id,
            row.enabled as i64,
            row.conn_id,
        ],
    )
    .map(|n| n > 0)
    .map_err(|e| storage_err("update", e.to_string()))
}

/// 只切 `enabled`（列表里的开关，不动其它列）。
pub fn set_enabled(conn: &Connection, id: &str, enabled: bool) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    conn.execute(
        "UPDATE analysis_attach_sources SET enabled = ?2, updated_at = CURRENT_TIMESTAMP
         WHERE id = ?1",
        params![id, enabled as i64],
    )
    .map(|n| n > 0)
    .map_err(|e| storage_err("set_enabled", e.to_string()))
}

/// 删一行（挂载状态由调用方一并清，这里不跨表级联）。
pub fn delete(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    conn.execute(
        "DELETE FROM analysis_attach_sources WHERE id = ?1",
        params![id],
    )
    .map(|n| n > 0)
    .map_err(|e| storage_err("delete", e.to_string()))
}

/// 引用了某条凭据的行（删凭据前的护栏；也是界面上的"被 N 个源引用"）。
pub fn rows_using_cred(conn: &Connection, cred_id: &str) -> Result<Vec<String>, CoreError> {
    ensure_tables(conn)?;
    let mut stmt = conn
        .prepare("SELECT alias FROM analysis_attach_sources WHERE cred_id = ?1 ORDER BY alias")
        .map_err(|e| storage_err("rows_using_cred_prepare", e.to_string()))?;
    let rows = stmt
        .query_map(params![cred_id], |row| row.get::<_, String>(0))
        .map_err(|e| storage_err("rows_using_cred_query", e.to_string()))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| storage_err("rows_using_cred_row", e.to_string()))?);
    }
    Ok(out)
}

/// 现有别名的集合（供界面"默认别名"避开已占用项）。
pub fn alias_set(conn: &Connection) -> Result<HashSet<String>, CoreError> {
    Ok(taken_aliases(conn, None)?
        .into_iter()
        .map(|a| a.to_ascii_lowercase())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migration::{MigrationManager, MigrationType};

    fn migrated() -> (Connection, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "rds_attach_sources_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let db_path = dir.join("project.db");
        MigrationManager::new()
            .migrate(&db_path, MigrationType::ProjectMeta)
            .expect("项目库迁移应能跑");
        (Connection::open(&db_path).expect("open"), dir)
    }

    fn dbfile_row(id: &str, alias: &str, path: &str) -> AttachSourceRow {
        let mut row = AttachSourceRow::draft(id, alias);
        row.attach_before = path.to_string();
        row
    }

    /// 列在就删、不在就跳过（SQLite 没有 `DROP COLUMN IF EXISTS`）
    ///
    /// 只给「重放迁移」那条用例用：它要把库退回到 047 之前的形状，
    /// 而 SQLite 删错列会直接报错，所以先查 `PRAGMA table_info`。
    fn drop_column_if_present(c: &Connection, table: &str, column: &str) {
        let present = c
            .prepare(&format!("PRAGMA table_info({table})"))
            .and_then(|mut stmt| {
                let names = stmt
                    .query_map([], |row| row.get::<_, String>(1))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(names.iter().any(|name| name == column))
            })
            .unwrap_or(false);
        if present {
            let _ = c.execute(&format!("ALTER TABLE {table} DROP COLUMN {column}"), []);
        }
    }

    /// 迁移 047 自己得把表建出来，且能从旧表回填（可判定的搬过来，判不出的留在旧表）。
    #[test]
    fn migration_047_creates_table_and_backfills() {
        let (c, dir) = migrated();
        let n: i64 = c
            .query_row("SELECT count(*) FROM analysis_attach_sources", [], |r| {
                r.get(0)
            })
            .expect("analysis_attach_sources 应由迁移 047 建出");
        assert_eq!(n, 0);

        // 旧行：网络连接（postgres 驱动）、库文件、加速档（应被跳过）
        // 052 已经把旧表改名了（`analysis_legacy_sources`）；这里先清掉它，再按 051 之前的
        // 形状临时造一张 `analysis_sources`，才能重放 047/051/052 的搬运与改名语句。
        c.execute_batch(
            "DROP TABLE IF EXISTS analysis_legacy_sources;
             CREATE TABLE IF NOT EXISTS analysis_sources (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL DEFAULT '',
                 kind TEXT NOT NULL DEFAULT 'conn',
                 connection_id TEXT,
                 path TEXT,
                 alias TEXT NOT NULL DEFAULT '',
                 mount_kind TEXT,
                 secret_enc TEXT,
                 created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                 updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );",
        )
        .expect("造旧表形状");
        c.execute(
            "INSERT INTO connections (id, name, driver) VALUES ('C_1', '商城库', 'postgres')",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO analysis_sources (id, name, kind, connection_id, alias, mount_kind)
             VALUES ('s_conn', '商城库', 'conn', 'C_1', 'shop', 'federation')",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO analysis_sources (id, name, kind, path, alias, mount_kind)
             VALUES ('s_file', '仓库文件', 'dbfile', 'D:/data/wh.duckdb', 'wh', 'attach_file')",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO analysis_sources (id, name, kind, connection_id, alias, mount_kind)
             VALUES ('s_accel', '加速', 'conn', 'C_1', 'rds_src', 'accel')",
            [],
        )
        .unwrap();

        // 重放 047：清空新表与账本里 >=47 的记录后再跑一次迁移（就为了跑一遍回填语句）。
        // 文件层那张表要先退回"050 之前的形状"——否则 050 的 ADD COLUMN 会撞上已有列。
        c.execute("DELETE FROM analysis_attach_sources", [])
            .unwrap();
        c.execute_batch("DELETE FROM schema_version WHERE version >= 47")
            .unwrap();
        // 051 加的那一列同理：带索引的列要先删索引再删列（SQLite 不允许删被索引的列）。
        let _ = c.execute("DROP INDEX IF EXISTS idx_connections_analysis_alias", []);
        // 053 加的 `conn_id` 也一样，否则重放 053 会撞"列已存在"。
        let _ = c.execute("DROP INDEX IF EXISTS idx_analysis_attach_sources_conn", []);
        // 重放前把「>=47 的迁移加在**既有表**上的列」全部退回原状：
        // SQLite 没有 `DROP COLUMN IF EXISTS`，所以先查 `table_info` 再删。
        // ⚠️ 以后再加「ALTER TABLE 既有表 ADD COLUMN」的迁移，必须同时补进这张清单，
        // 否则这里重放到那一条就会撞「列已存在」。
        for (table, column) in [
            ("analysis_file_sources", "enabled"),
            ("connections", "analysis_alias"),
            ("analysis_attach_sources", "conn_id"),
            ("insight_snapshots", "source_rows"),
            ("insight_snapshots", "sampled_rows"),
            ("insight_snapshots", "sample_bytes"),
            ("insight_snapshots", "sample_mode"),
            ("insight_snapshots", "sample_seed"),
            ("insight_snapshots", "sample_truncated"),
            ("mock_scenes", "comment"),
            ("mock_tables", "comment"),
            ("mock_table_columns", "comment"),
        ] {
            drop_column_if_present(&c, table, column);
        }
        crate::migration::MigrationManager::new()
            .migrate(&dir.join("project.db"), MigrationType::ProjectMeta)
            .expect("重放迁移应成功");

        // 051：同一连接多行时优先取加速档那行的别名（「已写入分析源」的本义）。
        assert_eq!(
            super::super::analysis_sources::analysis_alias_of(&c, "C_1").as_deref(),
            Some("rds_src"),
            "连接信息表上的分析源标识应由加速档行回填"
        );

        let rows = list(&c).expect("回填后应能读");
        assert_eq!(
            rows.len(),
            3,
            "加速档行也要补进登记表（连接表有值 ⇒ 登记表有行）"
        );
        // 051：加速档行补进登记表，显示名取连接名，类型按驱动对齐，AS 前留空
        let accel = rows
            .iter()
            .find(|r| r.alias == "rds_src")
            .expect("加速档补入行");
        assert_eq!(accel.display_name, "商城库");
        assert_eq!(accel.data_type, "postgres");
        assert_eq!(accel.conn_kind, "conn");
        assert_eq!(
            accel.conn_id.as_deref(),
            Some("C_1"),
            "053：回填后这一行要自己记住来自哪条连接（全局连接没有 051 那列可写）"
        );
        assert!(
            accel.attach_before.starts_with("host=") && accel.attach_before.contains("dbname="),
            "AS 前得是拼得出来的连接串，实际：{}",
            accel.attach_before
        );
        let file = rows.iter().find(|r| r.alias == "wh").expect("库文件行");
        assert_eq!(file.data_type, "duckdb");
        assert_eq!(file.conn_kind, "dbfile");
        assert_eq!(file.attach_before, "D:/data/wh.duckdb");
        let conn_row = rows.iter().find(|r| r.alias == "shop").expect("连接行");
        assert_eq!(conn_row.data_type, "postgres");
        assert_eq!(conn_row.conn_kind, "conn");
        assert_eq!(conn_row.attach_before, "", "网络型 AS 前由凭据补，不猜 DSN");
        assert_eq!(conn_row.cred_id, None, "凭据由 legacy_import 生成后回填");

        // 052：重放跑到底，旧名不再存在，只剩改名留下的一次性导入表
        let legacy_left: i64 = c
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'analysis_sources'",
                [],
                |r| r.get(0),
            )
            .expect("查 sqlite_master");
        assert_eq!(legacy_left, 0, "052 之后旧表名应消失");
        let renamed: i64 = c
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'analysis_legacy_sources'",
                [],
                |r| r.get(0),
            )
            .expect("查 sqlite_master");
        assert_eq!(
            renamed, 1,
            "旧表应改名退成一次性导入表，等 legacy_import 搬完再删"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dbfile_and_conn_rows_roundtrip() {
        let (c, dir) = migrated();

        let file = dbfile_row("s_1", "warehouse", "D:/data/wh.duckdb");
        insert(&c, &file).expect("库文件行应能写");
        let conn_row = {
            let mut r = AttachSourceRow::draft("s_2", "shop");
            r.data_type = "postgres".to_string();
            r.conn_kind = "conn".to_string();
            r.display_name = "商城库".to_string();
            r.cred_id = Some("cred_1".to_string());
            r.conn_id = Some("G_conn_shop".to_string());
            r
        };
        insert(&c, &conn_row).expect("连接行应能写");

        let all = list(&c).expect("list");
        assert_eq!(all.len(), 2);
        // 按别名排序：shop < warehouse
        assert_eq!(all[0].alias, "shop");
        assert!(all[0].enabled);
        assert_eq!(all[0].conn_id.as_deref(), Some("G_conn_shop"));
        assert_eq!(all[1].attach_before, "D:/data/wh.duckdb");
        assert_eq!(all[1].conn_id, None, "库文件行不来自连接");
        // 来源连接 → 那一行（全局 / 项目连接同一入口）
        let found = find_by_conn(&c, "G_conn_shop")
            .expect("按连接找行")
            .expect("应有行");
        assert_eq!(found.alias, "shop");
        assert!(find_by_conn(&c, "G_conn_missing").expect("查空").is_none());

        assert!(set_enabled(&c, "s_1", false).unwrap());
        assert!(list_enabled(&c).unwrap().iter().all(|r| r.id != "s_1"));

        assert!(delete(&c, "s_2").unwrap());
        assert_eq!(list(&c).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validation_rejects_dirty_rows() {
        let (c, dir) = migrated();
        insert(&c, &dbfile_row("s_1", "wh", "D:/a.duckdb")).unwrap();

        // 重名（大小写不敏感）
        let dup = dbfile_row("s_2", "WH", "D:/b.duckdb");
        assert!(insert(&c, &dup).is_err(), "别名重名必须被拦");

        // 库文件挂凭据
        let mut bad = dbfile_row("s_3", "wh2", "D:/c.duckdb");
        bad.cred_id = Some("cred_1".to_string());
        assert!(insert(&c, &bad).is_err(), "库文件不该带凭据");

        // 库文件类型写成 postgres
        let mut bad = dbfile_row("s_4", "wh3", "D:/d.duckdb");
        bad.data_type = "postgres".to_string();
        assert!(insert(&c, &bad).is_err());

        // :pwd 出现在 AS 后
        let mut bad = AttachSourceRow::draft("s_5", "shop");
        bad.data_type = "postgres".to_string();
        bad.conn_kind = "conn".to_string();
        bad.cred_id = Some("cred_1".to_string());
        bad.attach_after = "{\"password\":\":pwd\"}".to_string();
        assert!(insert(&c, &bad).is_err());

        // 非法别名
        assert!(insert(&c, &dbfile_row("s_6", "bad name", "D:/e.duckdb")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cred_reference_is_visible() {
        let (c, dir) = migrated();
        let mut row = AttachSourceRow::draft("s_1", "shop");
        row.data_type = "postgres".to_string();
        row.conn_kind = "conn".to_string();
        row.cred_id = Some("cred_1".to_string());
        insert(&c, &row).unwrap();
        assert_eq!(rows_using_cred(&c, "cred_1").unwrap(), vec!["shop"]);
        assert!(rows_using_cred(&c, "cred_x").unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
