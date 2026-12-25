//! 显式懒迁移写回：把项目库里「旧钥可解 / 历史明文」的凭据重加密为项目 DEK。
//!
//! 与只读审计 [`super::project_audit`] 的分工：
//! - 审计回答「每行现在是什么状态」，不写库；
//! - 本模块在用户点击「迁移到项目钥匙」后执行写回，**逐行自动提交、逐行容错**：
//!   一行 SQL/加密失败只记录到 [`MigrationReport::errors`]，不回滚已成功的其他行；
//!   旧钥与导入钥都解不开的字段原样保留（计入 `skipped_unreadable`），交由用户重输，
//!   绝不像全局 `vault_switch` 那样因一条坏数据整批回滚。
//!
//! 写回口径（与各 store 保存路径一致）：
//! - `connections.password_encrypted`、`analysis_credentials.keys_enc` 是**裸密文列**，
//!   重加密后不加 `AES:` 前缀；读取侧对历史前缀保持兼容。
//! - `auth_configs.auth_data` / `network_configs.config` / `net_resources.props` 是 JSON，
//!   仅敏感键（[`SECRET_KEYS`]）的字符串值被替换，且统一写为 `AES:<项目密文>`；
//!   其余结构与字段保持不变（JSON 文本会被重新序列化，空白格式可能归一化）。
//!
//! 安全：报告与错误只含表名 / 行 id / 计数，不含明文或密文。

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};
use serde_json::Value;

use shared::crypto;
use shared::error::{CoreError, StorageError};
use shared::project_vault;

use super::credential_vault::project_root_from_conn;
use super::network_store::SECRET_KEYS;

fn store_err(op: &str, reason: String) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "project_migrate".to_string(),
        operation: op.to_string(),
        reason,
    })
}

/// 迁移结果。调用方通常在迁移后重新执行 `audit_project` 刷新剩余待处理项。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationReport {
    /// 实际发生写回的行数（一行内可能有多个字段）。
    pub updated_rows: usize,
    /// 被替换为项目 DEK 的字段数（含 JSON 内字段）。
    pub migrated_fields: usize,
    /// 旧钥 / 导入钥都解不开、原样保留的字段数（需用户重输或再导入钥匙）。
    pub skipped_unreadable: usize,
    /// 写库或项目钥匙错误等逐行失败；不含凭据内容。
    pub errors: Vec<String>,
}

impl MigrationReport {
    /// 是否至少有一行被迁移。
    pub fn changed(&self) -> bool {
        self.updated_rows > 0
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

/// 用指定钥集解密裸值；兼容历史 `AES:` 前缀。
fn decrypt_with(keys: &[[u8; 32]], raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(plain) = crypto::decrypt_password_with_keys(keys, raw) {
        return Some(plain);
    }
    if let Some(stripped) = raw.strip_prefix("AES:") {
        if let Ok(plain) = crypto::decrypt_password_with_keys(keys, stripped) {
            return Some(plain);
        }
    }
    None
}

/// 迁移一张「id + 裸密文列」表。
///
/// 项目 DEK 已可解的行不重写；旧钥可解的行重加密为项目裸密文；解不开的行跳过。
#[allow(clippy::too_many_arguments)]
fn migrate_blob_table(
    conn: &Connection,
    root: &Path,
    pk: Option<&[u8; 32]>,
    legacy: &[[u8; 32]],
    report: &mut MigrationReport,
    table: &'static str,
    secret_column: &str,
) -> Result<(), CoreError> {
    if !table_exists(conn, table) {
        return Ok(());
    }

    let select_sql = format!("SELECT id, {secret_column} FROM {table}");
    let mut stmt = conn
        .prepare(&select_sql)
        .map_err(|e| store_err("prepare_migrate_blob", format!("{table}: {e}")))?;
    let rows: Vec<(String, String)> = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| store_err("query_migrate_blob", format!("{table}: {e}")))?
        .filter_map(|r| r.ok())
        .collect();
    drop(stmt);

    let update_sql = format!("UPDATE {table} SET {secret_column} = ?1 WHERE id = ?2");

    for (id, raw) in rows {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }

        // 已是项目 DEK：不动。
        if let Some(pk) = pk {
            if decrypt_with(std::slice::from_ref(pk), trimmed).is_some() {
                continue;
            }
        }

        // 旧钥 / 导入钥可解：重加密为项目 DEK（裸列，不加 AES: 前缀）。
        let Some(plain) = decrypt_with(legacy, trimmed) else {
            report.skipped_unreadable += 1;
            continue;
        };

        match project_vault::encrypt_for_project(root, &plain) {
            Ok(new_cipher) => {
                if let Err(e) = conn.execute(&update_sql, params![new_cipher, id]) {
                    report
                        .errors
                        .push(format!("{table}/{id}: 更新失败：{e}"));
                } else {
                    report.updated_rows += 1;
                    report.migrated_fields += 1;
                }
            }
            Err(e) => {
                // 项目钥匙 / 加密失败通常是系统性问题，后续行也会失败；记录并中止本表。
                report
                    .errors
                    .push(format!("{table}/{id}: 项目加密失败：{e}"));
                break;
            }
        }
    }
    Ok(())
}

/// 递归转换 JSON：把敏感键的旧密文 / 明文替换为项目密文。
///
/// 返回 `(是否有字段被迁移, 迁移字段数, 不可解字段数)`。不可解字段保留原值并计数。
fn transform_json(
    node: &mut Value,
    root: &Path,
    pk: Option<&[u8; 32]>,
    legacy: &[[u8; 32]],
) -> Result<(bool, usize, usize), CoreError> {
    let mut changed = false;
    let mut migrated = 0usize;
    let mut unreadable = 0usize;

    match node {
        Value::Object(map) => {
            for (key, value) in map.iter_mut() {
                if SECRET_KEYS.contains(&key.as_str()) {
                    if let Some(s) = value.as_str() {
                        let trimmed = s.trim();
                        if trimmed.is_empty() {
                            continue;
                        }

                        // 已带 AES: 前缀：先项目钥、再旧钥。
                        if let Some(cipher) = trimmed.strip_prefix("AES:") {
                            if let Some(pk) = pk {
                                if crypto::decrypt_password_with_keys(
                                    std::slice::from_ref(pk),
                                    cipher,
                                )
                                .is_ok()
                                {
                                    continue; // 已是项目密文
                                }
                            }
                            match crypto::decrypt_password_with_keys(legacy, cipher) {
                                Ok(plain) => {
                                    let new_cipher =
                                        project_vault::encrypt_for_project(root, &plain)?;
                                    *value = Value::String(format!("AES:{new_cipher}"));
                                    changed = true;
                                    migrated += 1;
                                    continue;
                                }
                                Err(_) => {
                                    unreadable += 1;
                                    continue; // 保留原值
                                }
                            }
                        }

                        // 无前缀：历史明文，直接加密为项目密文。
                        let new_cipher = project_vault::encrypt_for_project(root, trimmed)?;
                        *value = Value::String(format!("AES:{new_cipher}"));
                        changed = true;
                        migrated += 1;
                    } else {
                        // 敏感键但值不是字符串（异常结构）：递归进去以免漏掉嵌套。
                        let (c, m, u) = transform_json(value, root, pk, legacy)?;
                        changed |= c;
                        migrated += m;
                        unreadable += u;
                    }
                } else {
                    let (c, m, u) = transform_json(value, root, pk, legacy)?;
                    changed |= c;
                    migrated += m;
                    unreadable += u;
                }
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                let (c, m, u) = transform_json(item, root, pk, legacy)?;
                changed |= c;
                migrated += m;
                unreadable += u;
            }
        }
        _ => {}
    }

    Ok((changed, migrated, unreadable))
}

/// 迁移一张「id + JSON 列」档案表。
fn migrate_json_table(
    conn: &Connection,
    root: &Path,
    pk: Option<&[u8; 32]>,
    legacy: &[[u8; 32]],
    report: &mut MigrationReport,
    table: &'static str,
    json_column: &str,
) -> Result<(), CoreError> {
    if !table_exists(conn, table) {
        return Ok(());
    }

    let select_sql = format!("SELECT id, {json_column} FROM {table}");
    let mut stmt = conn
        .prepare(&select_sql)
        .map_err(|e| store_err("prepare_migrate_json", format!("{table}: {e}")))?;
    let rows: Vec<(String, String)> = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| store_err("query_migrate_json", format!("{table}: {e}")))?
        .filter_map(|r| r.ok())
        .collect();
    drop(stmt);

    let update_sql = format!("UPDATE {table} SET {json_column} = ?1 WHERE id = ?2");

    for (id, raw) in rows {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        // 坏 JSON 不猜不改（与审计 / vault_switch 口径一致）。
        let Ok(mut value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if !value.is_object() && !value.is_array() {
            continue;
        }

        let (changed, migrated, unreadable) =
            transform_json(&mut value, root, pk, legacy)?;
        report.skipped_unreadable += unreadable;

        if !changed {
            continue;
        }

        let serialized = serde_json::to_string(&value).map_err(|e| {
            store_err("serialize_migrate_json", format!("{table}/{id}: {e}"))
        })?;
        if let Err(e) = conn.execute(&update_sql, params![serialized, id]) {
            report
                .errors
                .push(format!("{table}/{id}: 更新失败：{e}"));
        } else {
            report.updated_rows += 1;
            report.migrated_fields += migrated;
        }
    }
    Ok(())
}

/// 把项目库中可解的旧凭据显式迁移为项目 DEK。
///
/// - `project_root` 为 `None` 时由连接 main 库推断；无法定位项目根则报错——
///   显式迁移必须知道用哪把项目钥匙加密，不能静默退回全局钥。
/// - `extra_keys` 为从旧数据根导入的迁移钥（仅本次迁移使用，不持久化、不写入项目）。
/// - 逐行自动提交、逐行容错；解不开的行保留，迁移后重新审计即可得到重输清单。
pub fn migrate_project_secrets(
    conn: &Connection,
    project_root: Option<&Path>,
    extra_keys: &[[u8; 32]],
) -> Result<MigrationReport, CoreError> {
    let inferred: Option<PathBuf> = match project_root {
        Some(root) => Some(root.to_path_buf()),
        None => project_root_from_conn(conn),
    };
    let Some(root) = inferred else {
        return Err(store_err(
            "migrate_project_secrets",
            "无法定位项目根（当前连接不是 <root>/.RSmeta/project.db），已取消迁移".to_string(),
        ));
    };

    // 显式迁移允许按需创建项目钥匙（encrypt_for_project 内部 ensure）。
    let pk = project_vault::read_project_key(&root)
        .ok()
        .flatten();

    let mut legacy = crypto::global_decryption_keys();
    legacy.extend_from_slice(extra_keys);

    let mut report = MigrationReport::default();

    migrate_blob_table(
        conn,
        &root,
        pk.as_ref(),
        &legacy,
        &mut report,
        "connections",
        "password_encrypted",
    )?;
    migrate_blob_table(
        conn,
        &root,
        pk.as_ref(),
        &legacy,
        &mut report,
        "analysis_credentials",
        "keys_enc",
    )?;
    migrate_json_table(
        conn,
        &root,
        pk.as_ref(),
        &legacy,
        &mut report,
        "auth_configs",
        "auth_data",
    )?;
    migrate_json_table(
        conn,
        &root,
        pk.as_ref(),
        &legacy,
        &mut report,
        "network_configs",
        "config",
    )?;
    migrate_json_table(
        conn,
        &root,
        pk.as_ref(),
        &legacy,
        &mut report,
        "net_resources",
        "props",
    )?;

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::project_audit::audit_project;
    use shared::project_vault;

    fn setup() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE connections (
                id TEXT PRIMARY KEY, name TEXT, password_encrypted TEXT);
             CREATE TABLE analysis_credentials (
                id TEXT PRIMARY KEY, display_name TEXT, keys_enc TEXT);
             CREATE TABLE auth_configs (id TEXT PRIMARY KEY, auth_data TEXT NOT NULL);
             CREATE TABLE network_configs (id TEXT PRIMARY KEY, config TEXT NOT NULL);",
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
            "rds_migrate_{tag}_{}_{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn migrates_legacy_blob_plaintext_json_and_keeps_unreadable() {
        let root = temp_root("basic");
        let conn = setup();
        let old_key = [7u8; 32];

        // 旧钥裸密文（连接）。
        let legacy_conn_ct =
            crypto::encrypt_password_with_key(&old_key, "legacy-conn-pw").unwrap();
        conn.execute(
            "INSERT INTO connections VALUES ('c1','旧连接',?1)",
            params![legacy_conn_ct],
        )
        .unwrap();

        // 无法解开的裸密文（分析凭据）：保留。
        let unknown_ct = crypto::encrypt_password_with_key(&[99u8; 32], "nope").unwrap();
        conn.execute(
            "INSERT INTO analysis_credentials VALUES ('k1','坏凭据',?1)",
            params![unknown_ct],
        )
        .unwrap();

        // 明文 JSON 字段（认证档案）。
        conn.execute(
            "INSERT INTO auth_configs VALUES ('a1', ?1)",
            params![r#"{"username":"u","password":"plain-json-pw"}"#],
        )
        .unwrap();

        // 旧钥 AES: JSON 字段（网络配置）。
        let legacy_json_ct =
            crypto::encrypt_password_with_key(&old_key, "legacy-net-pw").unwrap();
        conn.execute(
            "INSERT INTO network_configs VALUES ('n1', ?1)",
            params![format!(r#"{{"password":"AES:{legacy_json_ct}"}}"#)],
        )
        .unwrap();

        let report = migrate_project_secrets(&conn, Some(&root), &[old_key]).expect("migrate");
        // c1 + a1 + n1 三行写回；k1 不可解跳过。
        assert_eq!(report.updated_rows, 3, "{report:?}");
        assert_eq!(report.migrated_fields, 3, "{report:?}");
        assert_eq!(report.skipped_unreadable, 1, "{report:?}");
        assert!(report.errors.is_empty(), "{:?}", report.errors);

        // 裸列已是项目 DEK 且不带 AES: 前缀。
        let stored: String = conn
            .query_row(
                "SELECT password_encrypted FROM connections WHERE id='c1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!stored.starts_with("AES:"));
        let decoded = project_vault::decrypt_for_project(&root, &stored).unwrap();
        assert_eq!(decoded.plaintext, "legacy-conn-pw");
        assert!(decoded.used_project_key);

        // JSON 明文已加密为 AES: 项目密文。
        let auth: String = conn
            .query_row(
                "SELECT auth_data FROM auth_configs WHERE id='a1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let v: Value = serde_json::from_str(&auth).unwrap();
        let pw = v["password"].as_str().unwrap();
        assert!(pw.starts_with("AES:"), "{pw}");
        let proj_ct = pw.strip_prefix("AES:").unwrap();
        assert_eq!(
            crypto::decrypt_password_with_keys(
                std::slice::from_ref(&project_vault::read_project_key(&root).unwrap().unwrap()),
                proj_ct
            )
            .unwrap(),
            "plain-json-pw"
        );

        // 迁移后审计：可迁移/明文清零，仅剩 k1 不可解。
        let audit = audit_project(&conn, Some(&root), &[old_key]).unwrap();
        assert_eq!(audit.migratable, 0, "{audit:?}");
        assert_eq!(audit.plaintext, 0, "{audit:?}");
        assert_eq!(audit.unreadable, 1, "{audit:?}");
        assert_eq!(audit.unreadable_rows()[0].1, "k1");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn project_encrypted_rows_are_not_rewritten() {
        let root = temp_root("idempotent");
        let conn = setup();
        let ct = project_vault::encrypt_for_project(&root, "already").unwrap();
        conn.execute(
            "INSERT INTO connections VALUES ('c1','项目连接',?1)",
            params![ct],
        )
        .unwrap();

        let report = migrate_project_secrets(&conn, Some(&root), &[]).unwrap();
        assert_eq!(report.updated_rows, 0);
        assert_eq!(report.skipped_unreadable, 0);

        let stored: String = conn
            .query_row(
                "SELECT password_encrypted FROM connections WHERE id='c1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, ct, "项目密文不应被重写");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_root_errors_without_writes() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE connections (id TEXT PRIMARY KEY, password_encrypted TEXT);",
        )
        .unwrap();
        let err = migrate_project_secrets(&conn, None, &[]).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("无法定位项目根"), "{msg}");
    }
}
