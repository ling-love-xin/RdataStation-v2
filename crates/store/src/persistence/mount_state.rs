//! 挂载现状：挂没挂、上次为什么失败、参数/凭据是不是变了
//!
//! 口径见 `docs/architecture/layout/add-source-registry.md` §2.3：
//!
//! - 只记**现状**，不参与生成 SQL；事实侧仍是运行态 `duckdb_databases()`；
//! - `owner_kind` = `attach`（登记行）/ `file`（文件源），`owner_id` 是对应表主键；
//! - `fingerprint` 是挂载时用到的输入哈希（`alias + attach_before + attach_after + cred_id +
//!   cred.updated_at`）：与当下不一致 = "参数或凭据变过，需要重挂"，界面据此标状态；
//! - `last_error` 存原文（写之前必须由调用方脱敏）。

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use specta::Type;

use shared::error::{CoreError, StorageError};

/// 归属：登记行还是文件源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum OwnerKind {
    #[default]
    Attach,
    File,
}

impl OwnerKind {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Attach => "attach",
            Self::File => "file",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "attach" => Some(Self::Attach),
            "file" => Some(Self::File),
            _ => None,
        }
    }
}

/// 一条现状。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MountStateRow {
    pub owner_kind: OwnerKind,
    pub owner_id: String,
    pub mounted: bool,
    pub mounted_at: Option<String>,
    pub last_attempt_at: Option<String>,
    pub last_error: Option<String>,
    pub last_error_at: Option<String>,
    /// 挂载输入哈希（见模块注释）；空 = 还没挂过。
    pub fingerprint: Option<String>,
}

impl MountStateRow {
    pub fn empty(owner_kind: OwnerKind, owner_id: impl Into<String>) -> Self {
        Self {
            owner_kind,
            owner_id: owner_id.into(),
            mounted: false,
            mounted_at: None,
            last_attempt_at: None,
            last_error: None,
            last_error_at: None,
            fingerprint: None,
        }
    }

    /// 现状是不是这个指纹挂上去的（不一致 = 需要重挂）。
    pub fn is_current(&self, fingerprint: &str) -> bool {
        self.mounted && self.fingerprint.as_deref() == Some(fingerprint)
    }
}

fn storage_err(op: &str, reason: String) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "analysis_mount_state".to_string(),
        operation: op.to_string(),
        reason,
    })
}

/// 确保表存在（迁移 049 没跑时也能读写）。
pub fn ensure_tables(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS analysis_mount_state (
            owner_kind      TEXT NOT NULL,
            owner_id        TEXT NOT NULL,
            mounted         INTEGER NOT NULL DEFAULT 0,
            mounted_at      TIMESTAMP,
            last_attempt_at TIMESTAMP,
            last_error      TEXT,
            last_error_at   TIMESTAMP,
            fingerprint     TEXT,
            PRIMARY KEY (owner_kind, owner_id)
        );",
    )
    .map_err(|e| storage_err("ensure_tables", e.to_string()))
}

const COLUMNS: &str = "owner_kind, owner_id, mounted, mounted_at, last_attempt_at, \
                       last_error, last_error_at, fingerprint";

fn parse_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MountStateRow> {
    let kind: String = row.get(0)?;
    Ok(MountStateRow {
        owner_kind: OwnerKind::from_db_str(&kind).unwrap_or(OwnerKind::Attach),
        owner_id: row.get(1)?,
        mounted: row.get::<_, i64>(2)? != 0,
        mounted_at: row.get(3)?,
        last_attempt_at: row.get(4)?,
        last_error: row.get(5)?,
        last_error_at: row.get(6)?,
        fingerprint: row.get(7)?,
    })
}

/// 取一条（没有就 `None`，不顺手造行）。
pub fn get(
    conn: &Connection,
    owner_kind: OwnerKind,
    owner_id: &str,
) -> Result<Option<MountStateRow>, CoreError> {
    ensure_tables(conn)?;
    let sql = format!(
        "SELECT {COLUMNS} FROM analysis_mount_state WHERE owner_kind = ?1 AND owner_id = ?2"
    );
    conn.query_row(&sql, params![owner_kind.as_db_str(), owner_id], parse_row)
        .optional()
        .map_err(|e| storage_err("get", e.to_string()))
}

/// 全部现状（面板一次读全，按需 join）。
pub fn list(conn: &Connection) -> Result<Vec<MountStateRow>, CoreError> {
    ensure_tables(conn)?;
    let sql = format!("SELECT {COLUMNS} FROM analysis_mount_state");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| storage_err("list_prepare", e.to_string()))?;
    let rows = stmt
        .query_map([], parse_row)
        .map_err(|e| storage_err("list_query", e.to_string()))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| storage_err("list_row", e.to_string()))?);
    }
    Ok(out)
}

/// 挂载成功。
pub fn mark_mounted(
    conn: &Connection,
    owner_kind: OwnerKind,
    owner_id: &str,
    fingerprint: &str,
) -> Result<(), CoreError> {
    ensure_tables(conn)?;
    conn.execute(
        "INSERT INTO analysis_mount_state
            (owner_kind, owner_id, mounted, mounted_at, last_attempt_at, last_error,
             last_error_at, fingerprint)
         VALUES (?1, ?2, 1, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP, NULL, NULL, ?3)
         ON CONFLICT(owner_kind, owner_id) DO UPDATE SET
            mounted = 1,
            mounted_at = CURRENT_TIMESTAMP,
            last_attempt_at = CURRENT_TIMESTAMP,
            last_error = NULL,
            last_error_at = NULL,
            fingerprint = excluded.fingerprint",
        params![owner_kind.as_db_str(), owner_id, fingerprint],
    )
    .map(|_| ())
    .map_err(|e| storage_err("mark_mounted", e.to_string()))
}

/// 挂载失败（`error` 必须是脱敏后的原文）。
pub fn mark_failed(
    conn: &Connection,
    owner_kind: OwnerKind,
    owner_id: &str,
    error: &str,
) -> Result<(), CoreError> {
    ensure_tables(conn)?;
    let trimmed: String = error.chars().take(500).collect();
    conn.execute(
        "INSERT INTO analysis_mount_state
            (owner_kind, owner_id, mounted, mounted_at, last_attempt_at, last_error,
             last_error_at, fingerprint)
         VALUES (?1, ?2, 0, NULL, CURRENT_TIMESTAMP, ?3, CURRENT_TIMESTAMP, NULL)
         ON CONFLICT(owner_kind, owner_id) DO UPDATE SET
            mounted = 0,
            mounted_at = NULL,
            last_attempt_at = CURRENT_TIMESTAMP,
            last_error = excluded.last_error,
            last_error_at = CURRENT_TIMESTAMP",
        params![owner_kind.as_db_str(), owner_id, trimmed],
    )
    .map(|_| ())
    .map_err(|e| storage_err("mark_failed", e.to_string()))
}

/// 卸载成功（`DETACH` 之后调用；行留着，保留上次错误/时间供排查）。
pub fn mark_unmounted(
    conn: &Connection,
    owner_kind: OwnerKind,
    owner_id: &str,
) -> Result<(), CoreError> {
    ensure_tables(conn)?;
    conn.execute(
        "UPDATE analysis_mount_state SET mounted = 0 WHERE owner_kind = ?1 AND owner_id = ?2",
        params![owner_kind.as_db_str(), owner_id],
    )
    .map(|_| ())
    .map_err(|e| storage_err("mark_unmounted", e.to_string()))
}

/// 把所有 `owner_id` 落在给定集合里的行标脏（删源 / 删凭据后的清理用）。
pub fn forget(conn: &Connection, owner_kind: OwnerKind, owner_id: &str) -> Result<(), CoreError> {
    ensure_tables(conn)?;
    conn.execute(
        "DELETE FROM analysis_mount_state WHERE owner_kind = ?1 AND owner_id = ?2",
        params![owner_kind.as_db_str(), owner_id],
    )
    .map(|_| ())
    .map_err(|e| storage_err("forget", e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migration::{MigrationManager, MigrationType};

    fn migrated() -> (Connection, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "rds_mount_state_{}_{}",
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

    #[test]
    fn mounted_then_dirty_then_failed() {
        let (c, dir) = migrated();
        assert!(get(&c, OwnerKind::Attach, "s_1").unwrap().is_none());

        mark_mounted(&c, OwnerKind::Attach, "s_1", "fp_1").unwrap();
        let row = get(&c, OwnerKind::Attach, "s_1")
            .unwrap()
            .expect("应有一行");
        assert!(row.mounted);
        assert!(row.is_current("fp_1"));
        assert!(!row.is_current("fp_2"), "参数变过就不算当前");

        mark_failed(&c, OwnerKind::Attach, "s_1", "连不上：host=***").unwrap();
        let row = get(&c, OwnerKind::Attach, "s_1").unwrap().unwrap();
        assert!(!row.mounted);
        assert_eq!(row.last_error.as_deref(), Some("连不上：host=***"));

        forget(&c, OwnerKind::Attach, "s_1").unwrap();
        assert!(get(&c, OwnerKind::Attach, "s_1").unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_error_is_truncated() {
        let (c, dir) = migrated();
        let long = "x".repeat(900);
        mark_failed(&c, OwnerKind::File, "f_1", &long).unwrap();
        let row = get(&c, OwnerKind::File, "f_1").unwrap().unwrap();
        assert_eq!(row.last_error.map(|e| e.chars().count()), Some(500));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
