//! 打开项目时的**只读**凭据可解性预检（设计稿 §9）。
//!
//! 不生成项目钥匙、不写库、不做重加密——只逐行回答：这条密文现在能不能解、用哪一层解。
//! 懒迁移写回发生在各 store 的读取/保存路径（见 `credential_vault` 与第 2/3 刀），
//! 显式批量迁移另由迁移动作按本模块的明细执行。
//!
//! 覆盖（均为**项目库**表，表不存在即跳过）：
//! - `connections.password_encrypted`（裸密文，历史上可能带 `AES:` 前缀，解密时兼容）；
//! - `auth_configs.auth_data` / `network_configs.config` / `net_resources.props`
//!   （JSON，敏感键值带 `AES:` 前缀；无前缀的非空值是旧明文）；
//! - `analysis_credentials.keys_enc`（裸密文，无 `AES:` 前缀）。
//!
//! 旧 `analysis_sources.secret_enc` 是遗留全局表，由 `legacy_import` 处理，不在本预检内。
//!
//! 安全：[`AuditFinding`] 只携带表名 / 行 id / 展示名 / 字段路径与状态，**不携带密文或明文**，
//! 可直接进通知中心与日志。

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};

use shared::crypto;
use shared::error::{CoreError, StorageError};
use shared::project_vault;

use super::credential_vault::project_root_from_conn;
use super::network_store::SECRET_KEYS;

fn store_err(op: &str, reason: String) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "project_audit".to_string(),
        operation: op.to_string(),
        reason,
    })
}

/// 单条凭据 / 单个 JSON 敏感字段的可解状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretStatus {
    /// 项目 DEK 可解（终态，无需迁移）。
    Project,
    /// 旧全局钥或导入的旧数据根钥可解（应懒迁移 / 批量迁移为项目 DEK）。
    Migratable,
    /// JSON 里的历史明文（未加密），可在迁移时直接加密为项目 DEK。
    Plaintext,
    /// 项目钥与全部旧钥 / 导入钥都解不开（需重新输入或再导入旧钥匙）。
    Unreadable,
}

/// 一条需要用户处置或迁移的明细（项目层命中的不进明细，只计数）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditFinding {
    /// 来源表（代码内固定表名，可直接作为 UI 分组键）。
    pub table: &'static str,
    /// 行主键。
    pub id: String,
    /// 可展示名（连接名 / 凭据名）；档案类表无可靠名称时为 `None`。
    pub label: Option<String>,
    /// 字段路径，如 `password` 或 `hops[0].password`；裸列即列名。
    pub field: String,
    pub status: SecretStatus,
}

/// 项目凭据预检汇总。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditReport {
    /// 项目钥匙文件存在且长度合法。
    pub project_key_present: bool,
    /// 项目钥匙存在但损坏（长度非法 / 不可读）；此时不会尝试项目层。
    pub project_key_corrupt: bool,
    /// 项目 DEK 可解的字段数（健康项）。
    pub project: usize,
    /// 旧钥可解、待迁移的字段数。
    pub migratable: usize,
    /// 历史明文字段数。
    pub plaintext: usize,
    /// 解不开、需重输 / 导入的字段数。
    pub unreadable: usize,
    /// 待处置明细（migratable / plaintext / unreadable；不含健康的 project 项）。
    pub findings: Vec<AuditFinding>,
}

impl AuditReport {
    /// 是否存在需要迁移或重输的项。
    pub fn needs_attention(&self) -> bool {
        self.migratable + self.plaintext + self.unreadable > 0
    }

    /// 解不开的行（按 `(table, id)` 去重），供通知「重新输入密码」按行聚合。
    pub fn unreadable_rows(&self) -> Vec<(&'static str, String, Option<String>)> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for f in &self.findings {
            if f.status != SecretStatus::Unreadable {
                continue;
            }
            let key = (f.table, f.id.clone());
            if seen.insert(key) {
                out.push((f.table, f.id.clone(), f.label.clone()));
            }
        }
        out
    }
}

fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![name],
        |_| Ok(()),
    )
    .is_ok()
}

/// 宽容解密：裸列历史上可能带也可能不带 `AES:` 前缀，两种形态都试。
fn decrypt_lenient(keys: &[[u8; 32]], raw: &str) -> bool {
    let raw = raw.trim();
    if raw.is_empty() {
        return true; // 空值视为「无密码」，不算异常
    }
    if crypto::decrypt_password_with_keys(keys, raw).is_ok() {
        return true;
    }
    if let Some(stripped) = raw.strip_prefix("AES:") {
        if crypto::decrypt_password_with_keys(keys, stripped).is_ok() {
            return true;
        }
    }
    false
}

/// 判定一个裸密文值（连接口令 / 分析凭据）的状态。
fn classify_blob(
    raw: &str,
    project_key: Option<&[u8; 32]>,
    legacy_keys: &[[u8; 32]],
) -> SecretStatus {
    if let Some(pk) = project_key {
        if decrypt_lenient(std::slice::from_ref(pk), raw) {
            return SecretStatus::Project;
        }
    }
    if decrypt_lenient(legacy_keys, raw) {
        return SecretStatus::Migratable;
    }
    SecretStatus::Unreadable
}

/// 判定 JSON 内一个敏感字符串值的状态。
///
/// 与 `network_store` 的口径一致：带 `AES:` 前缀才是密文；无前缀的非空值是历史明文。
fn classify_json_field(
    value: &str,
    project_key: Option<&[u8; 32]>,
    legacy_keys: &[[u8; 32]],
) -> SecretStatus {
    let value = value.trim();
    if value.is_empty() {
        // 空串不产生 finding；调用方在递归前已跳过。
        return SecretStatus::Project;
    }
    let Some(cipher) = value.strip_prefix("AES:") else {
        return SecretStatus::Plaintext;
    };
    if let Some(pk) = project_key {
        if crypto::decrypt_password_with_keys(std::slice::from_ref(pk), cipher).is_ok() {
            return SecretStatus::Project;
        }
    }
    if crypto::decrypt_password_with_keys(legacy_keys, cipher).is_ok() {
        return SecretStatus::Migratable;
    }
    SecretStatus::Unreadable
}

struct AuditCtx<'a> {
    report: &'a mut AuditReport,
    project_key: Option<[u8; 32]>,
    legacy_keys: &'a [[u8; 32]],
}

impl<'a> AuditCtx<'a> {
    fn record(
        &mut self,
        table: &'static str,
        id: &str,
        label: Option<&str>,
        field: String,
        status: SecretStatus,
    ) {
        match status {
            SecretStatus::Project => self.report.project += 1,
            SecretStatus::Migratable => {
                self.report.migratable += 1;
                self.report.findings.push(AuditFinding {
                    table,
                    id: id.to_string(),
                    label: label.map(str::to_string),
                    field,
                    status,
                });
            }
            SecretStatus::Plaintext => {
                self.report.plaintext += 1;
                self.report.findings.push(AuditFinding {
                    table,
                    id: id.to_string(),
                    label: label.map(str::to_string),
                    field,
                    status,
                });
            }
            SecretStatus::Unreadable => {
                self.report.unreadable += 1;
                self.report.findings.push(AuditFinding {
                    table,
                    id: id.to_string(),
                    label: label.map(str::to_string),
                    field,
                    status,
                });
            }
        }
    }
}

/// 扫描「id + 可选名称 + 单个裸密文列」形态的表。
fn scan_blob_table(
    conn: &Connection,
    ctx: &mut AuditCtx<'_>,
    table: &'static str,
    label_column: Option<&str>,
    secret_column: &str,
    field_name: &str,
) -> Result<(), CoreError> {
    if !table_exists(conn, table) {
        return Ok(());
    }
    let label_select = label_column.unwrap_or("NULL");
    let sql = format!(
        "SELECT id, {label_select}, {secret_column} FROM {table} \
         WHERE {secret_column} IS NOT NULL AND {secret_column} != ''"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| store_err("prepare_blob_audit", format!("{table}: {e}")))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| store_err("query_blob_audit", format!("{table}: {e}")))?;

    for row in rows {
        let (id, label, secret) =
            row.map_err(|e| store_err("row_blob_audit", format!("{table}: {e}")))?;
        let status = classify_blob(&secret, ctx.project_key.as_ref(), ctx.legacy_keys);
        ctx.record(table, &id, label.as_deref(), field_name.to_string(), status);
    }
    Ok(())
}

/// 递归遍历 JSON，对敏感键做字段级审计。
fn walk_json(
    node: &serde_json::Value,
    path: &str,
    table: &'static str,
    id: &str,
    label: Option<&str>,
    ctx: &mut AuditCtx<'_>,
) {
    match node {
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                let child_path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                let is_secret_key = SECRET_KEYS.contains(&key.as_str());
                if is_secret_key {
                    if let Some(s) = value.as_str() {
                        if !s.trim().is_empty() {
                            let status = classify_json_field(
                                s,
                                ctx.project_key.as_ref(),
                                ctx.legacy_keys,
                            );
                            ctx.record(table, id, label, child_path.clone(), status);
                        }
                        continue; // 字符串密文无需再递归
                    }
                }
                walk_json(value, &child_path, table, id, label, ctx);
            }
        }
        serde_json::Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                let child_path = format!("{path}[{i}]");
                walk_json(item, &child_path, table, id, label, ctx);
            }
        }
        _ => {}
    }
}

/// 扫描「id + 单个 JSON 列」形态的档案表。
fn scan_json_table(
    conn: &Connection,
    ctx: &mut AuditCtx<'_>,
    table: &'static str,
    json_column: &str,
) -> Result<(), CoreError> {
    if !table_exists(conn, table) {
        return Ok(());
    }
    let sql = format!("SELECT id, {json_column} FROM {table}");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| store_err("prepare_json_audit", format!("{table}: {e}")))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| store_err("query_json_audit", format!("{table}: {e}")))?;

    for row in rows {
        let (id, raw) =
            row.map_err(|e| store_err("row_json_audit", format!("{table}: {e}")))?;
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        // 坏 JSON 不在预检里猜密文（与 vault_switch 一致：原样保留，不当成解密失败）。
        let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
            continue;
        };
        if !value.is_object() && !value.is_array() {
            continue;
        }
        walk_json(&value, "", table, &id, None, ctx);
    }
    Ok(())
}

/// 对一个项目库执行只读可解性审计。
///
/// - `project_root` 为项目根（`.RSmeta` 的父目录）；`None` 时尝试由连接的 main 库路径推断；
/// - `extra_keys` 是「从旧数据根导入」的额外迁移钥（见
///   [`shared::data_root_keys::import_keys`]），与全局钥集合并作为旧钥层；
/// - 全程只读：不 `ensure` 项目钥匙、不写任何表。
pub fn audit_project(
    conn: &Connection,
    project_root: Option<&Path>,
    extra_keys: &[[u8; 32]],
) -> Result<AuditReport, CoreError> {
    let inferred: Option<PathBuf> = match project_root {
        Some(root) => Some(root.to_path_buf()),
        None => project_root_from_conn(conn),
    };
    let root = inferred.as_deref();

    let mut report = AuditReport::default();

    let project_key = match root {
        Some(root) => match project_vault::read_project_key(root) {
            Ok(Some(key)) => {
                report.project_key_present = true;
                Some(key)
            }
            Ok(None) => None,
            Err(_) => {
                report.project_key_corrupt = true;
                None
            }
        },
        None => None,
    };

    let mut legacy_keys = crypto::global_decryption_keys();
    legacy_keys.extend_from_slice(extra_keys);

    let mut ctx = AuditCtx {
        report: &mut report,
        project_key,
        legacy_keys: &legacy_keys,
    };

    // 裸密文列：连接口令、分析引擎凭据。
    scan_blob_table(
        conn,
        &mut ctx,
        "connections",
        Some("name"),
        "password_encrypted",
        "password",
    )?;
    scan_blob_table(
        conn,
        &mut ctx,
        "analysis_credentials",
        Some("display_name"),
        "keys_enc",
        "keys",
    )?;

    // JSON 档案列：认证、旧网络表、两层网络资源。
    scan_json_table(conn, &mut ctx, "auth_configs", "auth_data")?;
    scan_json_table(conn, &mut ctx, "network_configs", "config")?;
    scan_json_table(conn, &mut ctx, "net_resources", "props")?;

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::project_vault;

    fn setup() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE connections (
                id TEXT PRIMARY KEY, name TEXT, password_encrypted TEXT);
             CREATE TABLE analysis_credentials (
                id TEXT PRIMARY KEY, display_name TEXT, keys_enc TEXT);
             CREATE TABLE auth_configs (id TEXT PRIMARY KEY, auth_data TEXT NOT NULL);",
        )
        .unwrap();
        conn
    }

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!(
            "rds_audit_{tag}_{}_{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn classifies_project_legacy_plaintext_and_unreadable() {
        let root = temp_root("classify");
        let conn = setup();

        let project_ct = project_vault::encrypt_for_project(&root, "proj-pw").unwrap();
        let imported_old = [9u8; 32];
        let legacy_ct =
            crypto::encrypt_password_with_key(&imported_old, "legacy-pw").unwrap();
        let unknown_ct =
            crypto::encrypt_password_with_key(&[3u8; 32], "unknown-pw").unwrap();

        conn.execute(
            "INSERT INTO connections VALUES ('c_proj','项目库',?1)",
            params![project_ct],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO connections VALUES ('c_legacy','旧库',?1)",
            params![legacy_ct],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO analysis_credentials VALUES ('cred_bad','坏凭据',?1)",
            params![unknown_ct],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO auth_configs VALUES ('a_plain', ?1)",
            params![r#"{"username":"u","password":"plain-text"}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO auth_configs VALUES ('a_enc', ?1)",
            params![format!(r#"{{"password":"AES:{legacy_ct}"}}"#)],
        )
        .unwrap();

        let report = audit_project(&conn, Some(&root), &[imported_old]).expect("audit");

        assert_eq!(report.project, 1, "项目 DEK 命中：{report:?}");
        // c_legacy 裸列 + a_enc JSON 字段，都由导入旧钥解开。
        assert_eq!(report.migratable, 2, "{report:?}");
        assert_eq!(report.plaintext, 1, "{report:?}");
        assert_eq!(report.unreadable, 1, "{report:?}");
        assert!(report.needs_attention());

        let status_of = |table: &str, id: &str, field: &str| -> SecretStatus {
            report
                .findings
                .iter()
                .find(|f| f.table == table && f.id == id && f.field == field)
                .unwrap_or_else(|| panic!("missing finding {table}/{id}/{field}"))
                .status
        };
        assert_eq!(
            status_of("connections", "c_legacy", "password"),
            SecretStatus::Migratable
        );
        assert_eq!(
            status_of("analysis_credentials", "cred_bad", "keys"),
            SecretStatus::Unreadable
        );
        assert_eq!(
            status_of("auth_configs", "a_plain", "password"),
            SecretStatus::Plaintext
        );
        assert_eq!(
            status_of("auth_configs", "a_enc", "password"),
            SecretStatus::Migratable
        );

        // 展示名带到明细，但任何 finding 都不含口令值。
        let legacy_finding = report
            .findings
            .iter()
            .find(|f| f.id == "c_legacy")
            .unwrap();
        assert_eq!(legacy_finding.label.as_deref(), Some("旧库"));
        let debug = format!("{report:?}");
        assert!(!debug.contains("legacy-pw"), "报告不得泄露明文：{debug}");

        // 不可读行按 (table,id) 去重聚合。
        let rows = report.unreadable_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "analysis_credentials");
        assert_eq!(rows[0].1, "cred_bad");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_tables_are_skipped_and_missing_key_reported() {
        let root = temp_root("nokey");
        let conn = Connection::open_in_memory().unwrap();
        // 一张密文表都不建：应得到空报告而非报错。
        let report = audit_project(&conn, Some(&root), &[]).expect("empty audit");
        assert!(!report.project_key_present);
        assert!(!report.project_key_corrupt);
        assert!(!report.needs_attention());
        let _ = std::fs::remove_dir_all(&root);
    }
}
