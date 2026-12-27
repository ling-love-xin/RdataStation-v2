//! 凭据表：**全项目唯一一处密文**
//!
//! 口径见 `docs/architecture/layout/add-source-registry.md` §2.2 / §3：
//!
//! - 一张表装数据库与云存储两类凭据（存储、加密、生命周期同构）；
//! - `keys_enc` = `base64(nonce12 ‖ AES-256-GCM(JSON))`，与连接口令同一密钥档；
//! - 数据库凭据被登记行显式引用（`analysis_attach_sources.cred_id`），
//!   **云凭据不被任何行引用**：会话里建好临时 secret，靠 `scope` 命中；
//! - `scope` 对云类是必填，对数据库类可空；
//! - 明文 JSON 的 `fields` 键不做白名单，`secret_type` 也不做白名单（加类型只加 profile）。
//!
//! 隐私边界：本模块**只搬密文**，解密在 engine 侧（`SecretRuntime`），
//! 日志与错误里只允许出现 `display_name` / `secret_type` / `scope`。

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::BTreeMap;
use std::path::Path;

use shared::error::{CoreError, StorageError};

use super::attach_sources;
use super::credential_vault::CredentialVault;

/// 一条凭据（= 项目库的一行；`keys_enc` 是密文，不解）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CredentialRow {
    pub id: String,
    pub display_name: String,
    /// `postgres` / `mysql` / `oracle` / `s3` / `r2` / `gcs` / `azure` / `http` / `huggingface` / …
    pub secret_type: String,
    /// 云类必填（`s3://bucket/` 这类前缀）；数据库类可空。
    pub scope: Option<String>,
    /// 键值 JSON 的密文（本模块不解释内容）。
    pub keys_enc: String,
    pub note: String,
    pub created_at: String,
    pub updated_at: String,
    pub last_used_at: Option<String>,
}

impl CredentialRow {
    /// 运行时 secret 名：`rds_` + id 去掉前缀后的前 8 位（稳定、幂等、可读）。
    pub fn secret_name(&self) -> String {
        secret_name(&self.id)
    }

    /// 是不是云类（云类不做引用计数，会话常驻）。
    pub fn is_cloud(&self) -> bool {
        !matches!(
            self.secret_type.as_str(),
            "postgres" | "mysql" | "oracle" | "duckdb" | "sqlite"
        )
    }
}

/// `cred_ab12cd34ef` → `rds_ab12cd34`。
pub fn secret_name(id: &str) -> String {
    let stem = id.strip_prefix("cred_").unwrap_or(id);
    let head: String = stem.chars().take(8).collect();
    format!("rds_{head}")
}

/// `keys_enc` 解出来的明文形状（**只在内存里**，不要写日志、不要进 UI 快照）。
///
/// 不派生 `Type`：这份明文不该跨进程边界出去（前端拿到的只有掩码后的键）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretKeys {
    /// 结构版本，供以后改字段。
    pub v: u32,
    /// 冗余一次类型（解不开时排错用），权威仍是 `analysis_credentials.secret_type`。
    #[serde(rename = "type")]
    pub secret_type: String,
    /// 身份键值对；键**不做白名单**（DuckDB 加类型 / 扩展加私有键都不改表）。
    pub fields: BTreeMap<String, String>,
    /// 冗余存的 scope（权威是列；存一份只为整体导出时自洽）。
    #[serde(default)]
    pub scope: String,
}

/// 当前结构版本。
pub const KEYS_VERSION: u32 = 1;

impl SecretKeys {
    pub fn new(secret_type: impl Into<String>, fields: BTreeMap<String, String>) -> Self {
        Self {
            v: KEYS_VERSION,
            secret_type: secret_type.into(),
            fields,
            scope: String::new(),
        }
    }

    /// 打日志/报错时的安全摘要：只给键名，不给值。
    pub fn key_names(&self) -> Vec<&str> {
        self.fields.keys().map(|k| k.as_str()).collect()
    }
}

/// 明文 → JSON 串（纯函数，便于单测；加密在 [`encode_keys`]）。
pub fn keys_to_json(keys: &SecretKeys) -> Result<String, String> {
    serde_json::to_string(keys).map_err(|e| format!("凭据 JSON 序列化失败：{e}"))
}

/// JSON 串 → 明文。
pub fn keys_from_json(json: &str) -> Result<SecretKeys, String> {
    serde_json::from_str(json).map_err(|e| format!("凭据 JSON 解析失败：{e}"))
}

/// 明文 → `keys_enc`（全局数据根密钥；无项目上下文 / 全局导入时使用）。
pub fn encode_keys(keys: &SecretKeys) -> Result<String, CoreError> {
    encode_keys_with_vault(keys, &CredentialVault::Global)
}

/// 按凭据表所在连接选钥加密：项目库（`.RSmeta/project.db`）用项目 DEK，
/// 其余（内存 / 全局）用全局钥。
pub fn encode_keys_for_conn(keys: &SecretKeys, conn: &Connection) -> Result<String, CoreError> {
    encode_keys_with_vault(keys, &CredentialVault::for_conn(conn))
}

/// 按显式项目根选钥加密；`root = None` 退回全局钥。
pub fn encode_keys_for_root(
    keys: &SecretKeys,
    project_root: Option<&Path>,
) -> Result<String, CoreError> {
    let vault = match project_root {
        Some(root) => CredentialVault::Project(root.to_path_buf()),
        None => CredentialVault::Global,
    };
    encode_keys_with_vault(keys, &vault)
}

fn encode_keys_with_vault(keys: &SecretKeys, vault: &CredentialVault) -> Result<String, CoreError> {
    let json = keys_to_json(keys).map_err(|e| storage_err("encode_keys", e))?;
    vault.encrypt(&json)
}

/// `keys_enc` → 明文（全局钥；换机/换档解不开时沿用 `crypto` 的诊断文案）。
pub fn decode_keys(enc: &str) -> Result<SecretKeys, CoreError> {
    decode_keys_with_vault(enc, &CredentialVault::Global)
}

/// 按凭据表所在连接选钥解密：项目 DEK 优先，失败回退全局钥集（旧密文懒兼容）。
pub fn decode_keys_for_conn(enc: &str, conn: &Connection) -> Result<SecretKeys, CoreError> {
    decode_keys_with_vault(enc, &CredentialVault::for_conn(conn))
}

/// 按显式项目根解密；`root = None` 走全局钥。
pub fn decode_keys_for_root(
    enc: &str,
    project_root: Option<&Path>,
) -> Result<SecretKeys, CoreError> {
    let vault = match project_root {
        Some(root) => CredentialVault::Project(root.to_path_buf()),
        None => CredentialVault::Global,
    };
    decode_keys_with_vault(enc, &vault)
}

fn decode_keys_with_vault(enc: &str, vault: &CredentialVault) -> Result<SecretKeys, CoreError> {
    let json = vault.decrypt(enc)?;
    keys_from_json(&json).map_err(|e| storage_err("decode_keys", e))
}

fn storage_err(op: &str, reason: String) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "analysis_credentials".to_string(),
        operation: op.to_string(),
        reason,
    })
}

/// 确保表存在（迁移 048 没跑时也能读写）。
pub fn ensure_tables(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS analysis_credentials (
            id            TEXT PRIMARY KEY,
            display_name  TEXT NOT NULL,
            secret_type   TEXT NOT NULL,
            scope         TEXT,
            keys_enc      TEXT NOT NULL,
            note          TEXT NOT NULL DEFAULT '',
            created_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            updated_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            last_used_at  TIMESTAMP
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_analysis_credentials_name
            ON analysis_credentials(display_name);
        CREATE INDEX IF NOT EXISTS idx_analysis_credentials_type
            ON analysis_credentials(secret_type);",
    )
    .map_err(|e| storage_err("ensure_tables", e.to_string()))
}

const COLUMNS: &str = "id, display_name, secret_type, scope, keys_enc, note, \
                       created_at, updated_at, last_used_at";

fn parse_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CredentialRow> {
    Ok(CredentialRow {
        id: row.get(0)?,
        display_name: row.get(1)?,
        secret_type: row.get(2)?,
        scope: row.get(3)?,
        keys_enc: row.get(4)?,
        note: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
        last_used_at: row.get(8)?,
    })
}

/// 全部凭据（最近用过的在前，其次按名字）。
pub fn list(conn: &Connection) -> Result<Vec<CredentialRow>, CoreError> {
    ensure_tables(conn)?;
    let sql = format!(
        "SELECT {COLUMNS} FROM analysis_credentials
         ORDER BY COALESCE(last_used_at, '') DESC, display_name"
    );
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

/// 按 id 取一条。
pub fn find(conn: &Connection, id: &str) -> Result<Option<CredentialRow>, CoreError> {
    ensure_tables(conn)?;
    let sql = format!("SELECT {COLUMNS} FROM analysis_credentials WHERE id = ?1");
    conn.query_row(&sql, params![id], parse_row)
        .optional()
        .map_err(|e| storage_err("find", e.to_string()))
}

/// 保存前校验：名字非空且唯一、类型非空、云类 scope 必填、密文非空。
pub fn validate(row: &CredentialRow, taken_names: &[String]) -> Result<(), String> {
    if row.id.trim().is_empty() {
        return Err("缺少 id".to_string());
    }
    let name = row.display_name.trim();
    if name.is_empty() {
        return Err("凭据名不能为空".to_string());
    }
    if taken_names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
        return Err(format!("凭据名 {name} 已存在"));
    }
    if row.secret_type.trim().is_empty() {
        return Err("凭据类型不能为空".to_string());
    }
    if row.keys_enc.trim().is_empty() {
        return Err("凭据内容为空".to_string());
    }
    if row.is_cloud() && row.scope.as_deref().unwrap_or("").trim().is_empty() {
        return Err("云凭据必须填 scope（如 s3://bucket/）".to_string());
    }
    Ok(())
}

/// 已占用的凭据名（`except_id` = 正在改名的那一条）。
pub fn taken_names(conn: &Connection, except_id: Option<&str>) -> Result<Vec<String>, CoreError> {
    ensure_tables(conn)?;
    let mut stmt = conn
        .prepare("SELECT display_name FROM analysis_credentials WHERE id <> ?1")
        .map_err(|e| storage_err("taken_names_prepare", e.to_string()))?;
    let rows = stmt
        .query_map(params![except_id.unwrap_or("")], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|e| storage_err("taken_names_query", e.to_string()))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| storage_err("taken_names_row", e.to_string()))?);
    }
    Ok(out)
}

/// 新增一条。
pub fn insert(conn: &Connection, row: &CredentialRow) -> Result<(), CoreError> {
    ensure_tables(conn)?;
    let taken = taken_names(conn, Some(row.id.as_str()))?;
    if let Err(reason) = validate(row, &taken) {
        return Err(storage_err("insert", reason));
    }
    conn.execute(
        "INSERT INTO analysis_credentials
            (id, display_name, secret_type, scope, keys_enc, note, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        params![
            row.id,
            row.display_name.trim(),
            row.secret_type.trim(),
            row.scope
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            row.keys_enc,
            row.note,
        ],
    )
    .map(|_| ())
    .map_err(|e| storage_err("insert", e.to_string()))
}

/// 整行保存（换密文 = 换口令，调用方负责让引用行置脏）。
pub fn update(conn: &Connection, row: &CredentialRow) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    let taken = taken_names(conn, Some(row.id.as_str()))?;
    if let Err(reason) = validate(row, &taken) {
        return Err(storage_err("update", reason));
    }
    conn.execute(
        "UPDATE analysis_credentials SET
            display_name = ?2, secret_type = ?3, scope = ?4, keys_enc = ?5, note = ?6,
            updated_at = CURRENT_TIMESTAMP
         WHERE id = ?1",
        params![
            row.id,
            row.display_name.trim(),
            row.secret_type.trim(),
            row.scope
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            row.keys_enc,
            row.note,
        ],
    )
    .map(|n| n > 0)
    .map_err(|e| storage_err("update", e.to_string()))
}

/// 删一条：**被登记行引用就拒**（云凭据不受影响——它不被引用）。
pub fn delete(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    ensure_tables(conn)?;
    let users = attach_sources::rows_using_cred(conn, id)?;
    if !users.is_empty() {
        return Err(storage_err(
            "delete",
            format!("该凭据仍被 {} 个源引用：{}", users.len(), users.join(", ")),
        ));
    }
    conn.execute(
        "DELETE FROM analysis_credentials WHERE id = ?1",
        params![id],
    )
    .map(|n| n > 0)
    .map_err(|e| storage_err("delete", e.to_string()))
}

/// 记一次使用（界面上按"最近用过"排序）。
pub fn touch(conn: &Connection, id: &str) -> Result<(), CoreError> {
    ensure_tables(conn)?;
    conn.execute(
        "UPDATE analysis_credentials SET last_used_at = CURRENT_TIMESTAMP WHERE id = ?1",
        params![id],
    )
    .map(|_| ())
    .map_err(|e| storage_err("touch", e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migration::{MigrationManager, MigrationType};

    fn migrated() -> (Connection, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "rds_credentials_{}_{}",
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

    fn cred(id: &str, name: &str, secret_type: &str, scope: Option<&str>) -> CredentialRow {
        CredentialRow {
            id: id.to_string(),
            display_name: name.to_string(),
            secret_type: secret_type.to_string(),
            scope: scope.map(str::to_string),
            keys_enc: "ZmFrZQ==".to_string(),
            note: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            last_used_at: None,
        }
    }

    #[test]
    fn migration_048_creates_table() {
        let (c, dir) = migrated();
        let n: i64 = c
            .query_row("SELECT count(*) FROM analysis_credentials", [], |r| {
                r.get(0)
            })
            .expect("analysis_credentials 应由迁移 048 建出");
        assert_eq!(n, 0);
        insert(&c, &cred("cred_ab12cd34ef", "商城库只读", "postgres", None)).unwrap();
        assert_eq!(list(&c).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cloud_needs_scope_and_duplicate_name_rejected() {
        let (c, dir) = migrated();
        assert!(
            insert(&c, &cred("cred_1", "S3", "s3", None)).is_err(),
            "云凭据必须有 scope"
        );
        insert(&c, &cred("cred_1", "S3", "s3", Some("s3://lake/"))).unwrap();
        assert!(
            insert(&c, &cred("cred_2", "s3", "s3", Some("s3://other/"))).is_err(),
            "重名（大小写不敏感）必须被拦"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn secret_name_is_stable_and_prefixed() {
        assert_eq!(secret_name("cred_ab12cd34ef"), "rds_ab12cd34");
        assert_eq!(secret_name("ab12cd34ef"), "rds_ab12cd34");
        assert_eq!(secret_name("cred_x"), "rds_x");
    }

    #[test]
    fn keys_json_roundtrip_keeps_fields_verbatim() {
        let mut f = BTreeMap::new();
        f.insert("host".to_string(), "10.0.0.1".to_string());
        f.insert("password".to_string(), "s3cr3t".to_string());
        let keys = SecretKeys::new("postgres", f);
        let json = keys_to_json(&keys).expect("序列化");
        assert!(
            json.contains("\"type\":\"postgres\""),
            "类型要冗余存一份：{json}"
        );
        assert_eq!(keys_from_json(&json).expect("反序列化"), keys);
        assert!(keys_from_json("{}").is_err(), "缺字段必须报错，不许猜");
        assert_eq!(keys.v, KEYS_VERSION);
    }

    #[test]
    fn delete_is_refused_while_referenced() {
        let (c, dir) = migrated();
        insert(&c, &cred("cred_ab12cd34", "商城库只读", "postgres", None)).unwrap();
        let mut row = attach_sources::AttachSourceRow::draft("s_1", "shop");
        row.data_type = "postgres".to_string();
        row.conn_kind = "conn".to_string();
        row.cred_id = Some("cred_ab12cd34".to_string());
        attach_sources::insert(&c, &row).unwrap();

        let err = delete(&c, "cred_ab12cd34").expect_err("被引用时必须拒绝");
        assert!(format!("{err}").contains("shop"));

        // 松绑后可以删
        row.cred_id = None;
        row.attach_before = "host=127.0.0.1 dbname=shop".to_string();
        attach_sources::update(&c, &row).unwrap();
        assert!(delete(&c, "cred_ab12cd34").unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_keys_use_project_dek_and_fall_back_to_global() {
        let dir = std::env::temp_dir().join(format!(
            "rds_cred_vault_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);

        let mut fields = BTreeMap::new();
        fields.insert("host".to_string(), "db.local".to_string());
        fields.insert("password".to_string(), "proj-pw".to_string());
        let keys = SecretKeys::new("postgres", fields);

        // 项目根加密：全局钥解不开，项目根可往返。
        let enc = encode_keys_for_root(&keys, Some(&dir)).expect("project encode");
        assert!(decode_keys(&enc).is_err(), "随机项目 DEK 不应被全局钥解开");
        let back = decode_keys_for_root(&enc, Some(&dir)).expect("project decode");
        assert_eq!(back, keys);

        // 旧全局密文在项目作用域下回退全局钥集，仍可读。
        let legacy = encode_keys(&keys).expect("global encode");
        let migrated = decode_keys_for_root(&legacy, Some(&dir)).expect("legacy fallback decode");
        assert_eq!(migrated, keys);

        // 无 root 与全局等价。
        let global_enc = encode_keys_for_root(&keys, None).expect("none encode");
        assert_eq!(decode_keys(&global_enc).expect("global decode"), keys);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
