//! 旧登记（`analysis_sources` + `connections.password_encrypted`）→ 新两表的一次性导入。
//!
//! 为什么必须有这一段：迁移 047 回填 `analysis_attach_sources` 时**只看得到明文列**，
//! 端口 / 账号 / 口令都躺在 `secret_enc` 的密文里（SQL 解不开），所以 047 把网络型行的
//! `attach_before` 留空、`cred_id` 留空。本模块在 Rust 侧把密文解开，按协议拆成
//! `analysis_credentials` 的字段，再回填 `cred_id`——补上 047 补不了的那一半。
//!
//! 口径（`docs/architecture/layout/add-source-registry.md` §8）：
//! - **尽力而为，不猜**：解不开 / 认不出协议 / 没有端口和账号 → 记进 `skipped` 并留旧行，
//!   绝不硬造一条凭据让用户以为它能用；
//! - **幂等**：`cred_id` 已经有值就跳过（重复进项目不重复建凭据）；
//! - **旧数据只读**：行不删、不改；迁移 052 把旧表改名成 `analysis_legacy_sources`，
//!   本模块搬完一行就划掉一行，全搬完把改名表一起删掉（旧通路到此退场）。
//!
//! 旧密文的明文形状是 `{"driver": "...", "url": "postgres://u:p@h:5432/db"}`（由
//! `data_objects_load::remember_source_secret` 写入），这里按同一形状解。

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};

use shared::error::{CoreError, StorageError};

use super::{attach_sources, credentials};

/// 导入结果（全部是计数与原因，不含任何凭据值）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// 旧表里带密文的行数。
    pub scanned: usize,
    /// 成功建出凭据并回填 `cred_id` 的行数。
    pub imported: usize,
    /// 跳过：`(旧行 id / 别名, 原因)`。
    pub skipped: Vec<(String, String)>,
}

impl ImportReport {
    /// 有没有需要人看一眼的行。
    pub fn has_gaps(&self) -> bool {
        !self.skipped.is_empty()
    }
}

/// 跑一次导入（幂等；没有旧数据就直接返回空报告）。
///
/// 旧数据有两个来源，按顺序认：
/// - `analysis_legacy_sources`：迁移 052 把旧表**改名**留下的那份（新路径，搬完本模块自己删）；
/// - `analysis_sources`：052 之前的旧库（迁移还没跑到 052 时）。
pub fn run(conn: &Connection) -> Result<ImportReport, CoreError> {
    let mut report = ImportReport::default();
    let source = if table_exists(conn, RENAMED)? {
        RENAMED
    } else if table_exists(conn, "analysis_sources")? {
        "analysis_sources"
    } else {
        return Ok(report);
    };
    let renamed = source == RENAMED;
    // `secret_enc` 是历史由 Rust 补建的列：哪个版本都没存过密文的库不该被这条拦住。
    if !has_column(conn, source, "secret_enc")? {
        if renamed {
            drop_renamed(conn)?;
        }
        return Ok(report);
    }
    attach_sources::ensure_tables(conn)?;
    credentials::ensure_tables(conn)?;

    let rows = legacy_rows(conn, renamed)?;
    report.scanned = rows.len();
    let mut done: Vec<String> = Vec::new();
    for row in rows {
        match import_one(conn, &row) {
            Ok(Some(())) => {
                report.imported += 1;
                done.push(row.id.clone());
            }
            Ok(None) => done.push(row.id.clone()),
            Err(reason) => report
                .skipped
                .push((format!("{}（{}）", row.alias, row.id), reason)),
        }
    }
    if renamed {
        retire(conn, &done)?;
    }
    Ok(report)
}

/// 052 改名后的旧表名（迁移里同名）。
const RENAMED: &str = "analysis_legacy_sources";

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, CoreError> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| storage_err("legacy_pragma", e.to_string()))?;
    let names = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| storage_err("legacy_pragma_query", e.to_string()))?;
    for name in names {
        if name.map_err(|e| storage_err("legacy_pragma_row", e.to_string()))? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn drop_renamed(conn: &Connection) -> Result<(), CoreError> {
    conn.execute("DROP TABLE IF EXISTS analysis_legacy_sources", [])
        .map(|_| ())
        .map_err(|e| storage_err("legacy_drop", e.to_string()))
}

/// 已搬完的行从改名表里划掉；全搬完就把表删掉（旧通路到此彻底退场）。
///
/// 还剩没搬动的（密文解不开 / 地址认不出）就留着：下次进项目再试，也留证据给人看。
fn retire(conn: &Connection, done: &[String]) -> Result<(), CoreError> {
    for id in done {
        conn.execute(
            "DELETE FROM analysis_legacy_sources WHERE id = ?1",
            params![id],
        )
        .map_err(|e| storage_err("legacy_delete_done", e.to_string()))?;
    }
    let left: i64 = conn
        .query_row("SELECT count(*) FROM analysis_legacy_sources", [], |row| {
            row.get(0)
        })
        .map_err(|e| storage_err("legacy_count", e.to_string()))?;
    if left == 0 {
        drop_renamed(conn)?;
    }
    Ok(())
}

/// 在一个项目上跑：读不到项目库就返回空报告（欢迎页 / 新项目）。
pub fn run_in_project(root: &std::path::Path) -> Result<ImportReport, CoreError> {
    let path = paths::ProjectPaths::new(root).project_db();
    if !path.exists() {
        return Ok(ImportReport::default());
    }
    let conn =
        Connection::open(&path).map_err(|e| storage_err("open_project_db", e.to_string()))?;
    run(&conn)
}

/// 旧行的一条（只取导入要用的列）。
struct LegacyRow {
    id: String,
    alias: String,
    secret_enc: String,
    driver: String,
}

fn legacy_rows(conn: &Connection, renamed: bool) -> Result<Vec<LegacyRow>, CoreError> {
    // 两张旧表列相同，只差名字（052 之后只有改名表）。
    let table = if renamed { RENAMED } else { "analysis_sources" };
    let sql = format!(
        "SELECT s.id, s.alias, s.secret_enc, COALESCE(c.driver, '')
           FROM {table} s
           LEFT JOIN connections c ON c.id = s.connection_id
          WHERE COALESCE(s.secret_enc, '') <> ''
            AND COALESCE(s.mount_kind, '') <> 'accel'
          ORDER BY s.alias"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| storage_err("legacy_prepare", e.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(LegacyRow {
                id: row.get(0)?,
                alias: row.get(1)?,
                secret_enc: row.get(2)?,
                driver: row.get(3)?,
            })
        })
        .map_err(|e| storage_err("legacy_query", e.to_string()))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| storage_err("legacy_row", e.to_string()))
}

/// 导入一行：`Ok(None)` = 无事可做（跳过但不报错）。
fn import_one(conn: &Connection, row: &LegacyRow) -> Result<Option<()>, String> {
    let Some(attach) = attach_sources::find(conn, &row.id).map_err(|e| format!("{e:?}"))? else {
        return Err("旧行没有对应的新登记（047 未回填，可能协议认不出）".to_string());
    };
    if attach.cred_id.is_some() {
        return Ok(None); // 已导入
    }
    let plain = shared::crypto::decrypt_password(&row.secret_enc)
        .map_err(|_| "旧密文解不开（换过机器 / 换过数据目录的密钥）".to_string())?;
    let parsed: serde_json::Value =
        serde_json::from_str(&plain).map_err(|e| format!("旧密文不是约定 JSON：{e}"))?;
    let url = parsed
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "旧密文里没有 url".to_string())?;
    let driver = parsed
        .get("driver")
        .and_then(|v| v.as_str())
        .filter(|d| !d.trim().is_empty())
        .unwrap_or(row.driver.as_str());
    let fields = split_dsn(driver, url)
        .ok_or_else(|| format!("认不出连接地址（driver={driver}）：需要 host / port / user"))?;
    let secret_type = attach.data_type.clone();
    let keys = credentials::SecretKeys::new(secret_type.clone(), fields);
    let cred = credentials::CredentialRow {
        id: super::id_prefix::generate_pid("cred"),
        display_name: format!("{}（旧登记导入）", row.alias),
        secret_type,
        scope: None,
        keys_enc: credentials::encode_keys_for_conn(&keys, conn).map_err(|e| format!("{e:?}"))?,
        note: "由旧登记密文导入".to_string(),
        created_at: String::new(),
        updated_at: String::new(),
        last_used_at: None,
    };
    credentials::insert(conn, &cred).map_err(|e| format!("{e:?}"))?;
    let mut updated = attach.clone();
    updated.cred_id = Some(cred.id);
    // `attach_before` 保持 047 的 ''：端口 / 账号由 secret 提供，别把口令再抄一遍进原文。
    if !attach_sources::update(conn, &updated).map_err(|e| format!("{e:?}"))? {
        return Err("回填 cred_id 失败（登记行消失了）".to_string());
    }
    Ok(Some(()))
}

/// 把旧 DSN 拆成 DuckDB secret 的字段；认不出就 `None`（不猜）。
///
/// 只认 `scheme://user:pass@host:port/db` 这一种形状——旧写入方拼的就是这个。
/// 百分号编码**不解**（口令里有 `%40` 这类要用户自己重填，比猜错安全）。
pub fn split_dsn(driver: &str, url: &str) -> Option<BTreeMap<String, String>> {
    let lower = driver.to_ascii_lowercase();
    let secret_type = if lower.starts_with("mysql") {
        "mysql"
    } else if lower.starts_with("postgres") || lower.starts_with("pg") {
        "postgres"
    } else if lower.starts_with("oracle") || lower.starts_with("ora") {
        "oracle"
    } else {
        return None;
    };
    let (_, rest) = url.split_once("://")?;
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, path),
        None => (rest, ""),
    };
    // 去掉查询串
    let path = path.split('?').next().unwrap_or("");
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => (Some(userinfo), hostport),
        None => (None, authority),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|c| c.is_ascii_digit()) && !port.is_empty() => {
            (host, port)
        }
        _ => (hostport, ""),
    };
    if host.is_empty() || port.is_empty() {
        return None;
    }
    let (user, password) = match userinfo {
        Some(info) => {
            let (user, password) = info.split_once(':').unwrap_or((info, ""));
            (user, password)
        }
        None => ("", ""),
    };
    if user.is_empty() {
        return None;
    }
    let mut fields = BTreeMap::new();
    fields.insert("host".to_string(), host.to_string());
    fields.insert("port".to_string(), port.to_string());
    fields.insert("user".to_string(), user.to_string());
    if !password.is_empty() {
        fields.insert("password".to_string(), password.to_string());
    }
    match secret_type {
        "postgres" | "mysql" => {
            if path.is_empty() {
                return None;
            }
            fields.insert("database".to_string(), path.to_string());
        }
        _ => {
            if path.is_empty() {
                return None;
            }
            fields.insert("service_name".to_string(), path.to_string());
        }
    }
    Some(fields)
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool, CoreError> {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![name],
        |_| Ok(()),
    )
    .optional()
    .map(|found| found.is_some())
    .map_err(|e| storage_err("table_exists", e.to_string()))
}

fn storage_err(op: &str, reason: String) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: "legacy_import".to_string(),
        operation: op.to_string(),
        reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn old_db() -> Connection {
        let c = Connection::open_in_memory().expect("memory db");
        c.execute_batch(
            "CREATE TABLE connections (id TEXT PRIMARY KEY, driver TEXT);
             CREATE TABLE analysis_sources (
                id TEXT PRIMARY KEY, name TEXT, kind TEXT, connection_id TEXT, path TEXT,
                alias TEXT, mount_kind TEXT, secret_enc TEXT,
                created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
                updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
             );",
        )
        .expect("old schema");
        attach_sources::ensure_tables(&c).expect("attach tables");
        credentials::ensure_tables(&c).expect("cred tables");
        c
    }

    fn seed(c: &Connection, id: &str, alias: &str, driver: &str, dsn: &str) {
        let payload = serde_json::json!({ "driver": driver, "url": dsn }).to_string();
        let cipher = shared::crypto::encrypt_password(&payload).expect("encrypt");
        c.execute(
            "INSERT OR IGNORE INTO connections (id, driver) VALUES (?1, ?2)",
            params![format!("conn_{id}"), driver],
        )
        .expect("conn");
        c.execute(
            "INSERT INTO analysis_sources (id, name, kind, connection_id, alias, mount_kind, secret_enc)
             VALUES (?1, ?2, 'conn', ?3, ?2, 'federation', ?4)",
            params![id, alias, format!("conn_{id}"), cipher],
        )
        .expect("old row");
        let row = attach_sources::AttachSourceRow {
            id: id.to_string(),
            alias: alias.to_string(),
            display_name: alias.to_string(),
            data_type: match driver {
                d if d.starts_with("mysql") => "mysql",
                d if d.starts_with("oracle") => "oracle",
                _ => "postgres",
            }
            .to_string(),
            conn_kind: "conn".to_string(),
            conn_id: Some(format!("conn_{id}")),
            attach_before: String::new(),
            attach_after: "{}".to_string(),
            cred_id: None,
            enabled: true,
            created_at: String::new(),
            updated_at: String::new(),
        };
        attach_sources::insert(c, &row).expect("attach row");
    }

    #[test]
    fn imports_pg_dsn_into_credential() {
        let c = old_db();
        seed(
            &c,
            "src_1",
            "pg_one",
            "postgres",
            "postgres://u1:p1@db.local:5432/analytics",
        );
        let report = run(&c).expect("run");
        assert_eq!(report.scanned, 1);
        assert_eq!(report.imported, 1, "应导入一条：{:?}", report.skipped);
        let attach = attach_sources::find(&c, "src_1")
            .expect("find")
            .expect("row");
        let cred_id = attach.cred_id.expect("cred_id 回填");
        let cred = credentials::find(&c, &cred_id)
            .expect("find")
            .expect("cred");
        assert_eq!(cred.secret_type, "postgres");
        assert!(!cred.is_cloud(), "数据库凭据不是云类");
        let keys = credentials::decode_keys(&cred.keys_enc).expect("decode");
        assert_eq!(
            keys.fields.get("host").map(String::as_str),
            Some("db.local")
        );
        assert_eq!(keys.fields.get("port").map(String::as_str), Some("5432"));
        assert_eq!(keys.fields.get("user").map(String::as_str), Some("u1"));
        assert_eq!(keys.fields.get("password").map(String::as_str), Some("p1"));
        assert_eq!(
            keys.fields.get("database").map(String::as_str),
            Some("analytics")
        );
        // 幂等：再跑一次不再建凭据
        let again = run(&c).expect("run again");
        assert_eq!(again.imported, 0);
        assert!(again.skipped.is_empty());
        assert_eq!(credentials::list(&c).expect("list").len(), 1);
    }

    #[test]
    fn oracle_uses_service_name() {
        let c = old_db();
        seed(
            &c,
            "src_o",
            "ora_one",
            "oracle",
            "oracle://scott:tiger@ora.local:1521/ORCLPDB1",
        );
        run(&c).expect("run");
        let attach = attach_sources::find(&c, "src_o")
            .expect("find")
            .expect("row");
        let cred = credentials::find(&c, &attach.cred_id.expect("cred"))
            .expect("find")
            .expect("cred");
        let keys = credentials::decode_keys(&cred.keys_enc).expect("decode");
        assert_eq!(
            keys.fields.get("service_name").map(String::as_str),
            Some("ORCLPDB1")
        );
        assert!(!keys.fields.contains_key("database"));
    }

    #[test]
    fn undecryptable_row_is_skipped_not_guessed() {
        let c = old_db();
        c.execute(
            "INSERT INTO analysis_sources (id, name, kind, connection_id, alias, mount_kind, secret_enc)
             VALUES ('src_bad', 'bad', 'conn', 'conn_bad', 'bad', 'federation', 'not-a-cipher')",
            [],
        )
        .expect("row");
        let row = attach_sources::AttachSourceRow {
            id: "src_bad".to_string(),
            alias: "bad".to_string(),
            display_name: "bad".to_string(),
            data_type: "postgres".to_string(),
            conn_kind: "conn".to_string(),
            conn_id: Some("conn_bad".to_string()),
            attach_before: String::new(),
            attach_after: "{}".to_string(),
            cred_id: None,
            enabled: true,
            created_at: String::new(),
            updated_at: String::new(),
        };
        attach_sources::insert(&c, &row).expect("attach row");
        let report = run(&c).expect("run");
        assert_eq!(report.imported, 0);
        assert_eq!(report.skipped.len(), 1);
        assert!(
            report.skipped[0].1.contains("解不开"),
            "{:?}",
            report.skipped
        );
        assert!(credentials::list(&c).expect("list").is_empty());
    }

    #[test]
    fn dsn_without_port_or_user_is_rejected() {
        assert!(
            split_dsn("postgres", "postgres://u:p@host/db").is_none(),
            "缺端口"
        );
        assert!(
            split_dsn("postgres", "postgres://host:5432/db").is_none(),
            "缺用户"
        );
        assert!(
            split_dsn("duckdb", "duckdb://x:1/db").is_none(),
            "不是网络协议"
        );
        assert!(
            split_dsn("mysql", "mysql://u:p@h:3306/").is_none(),
            "缺库名"
        );
        let ok = split_dsn("mysql", "mysql://u:p@h:3306/sales?ssl=true").expect("ok");
        assert_eq!(
            ok.get("database").map(String::as_str),
            Some("sales"),
            "查询串要丢掉"
        );
    }

    #[test]
    fn missing_old_table_is_noop() {
        let c = Connection::open_in_memory().expect("mem");
        let report = run(&c).expect("run");
        assert_eq!(report, ImportReport::default());
    }
}
