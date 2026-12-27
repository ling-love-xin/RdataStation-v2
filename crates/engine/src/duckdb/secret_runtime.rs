//! 临时 secret 的运行时（单实例、进程内唯一）
//!
//! 口径见 `docs/architecture/layout/add-source-registry.md` §4：
//!
//! - **不落持久 secret**：一律 `CREATE OR REPLACE TEMPORARY SECRET`（`secret_manager.cpp:654`
//!   落 `TemporarySecretStorage`：内存、实例级、不写 `secret_directory`）；
//! - **两类凭据两种寿命**：
//!   - 数据库凭据（postgres / mysql / oracle）：`ATTACH` 前 [`SecretRuntime::acquire`]，
//!     `DETACH` 后 [`SecretRuntime::release`]，引用计数归零就 `DROP`；
//!   - 云凭据（s3 / azure / gcs / http …）：会话建立时 [`SecretRuntime::ensure_session`]
//!     一次性建好、**不计数**——它不被任何行引用，靠 `scope` 命中；
//! - 改凭据 = [`SecretRuntime::rebuild`]（`DROP` + `CREATE`，引用计数不变）；
//!   数据库凭据改完必须重挂（`ATTACH` 那一刻参数就拷走了），云凭据不需要。
//!
//! ## 为什么记账在本模块而不是查 `duckdb_secrets()`
//!
//! `duckdb_secrets()` 只说"现在有哪些 secret"，说不出"谁还要用"。引用计数是**意图**，
//! 意图在应用层；DuckDB 只是执行载体。查库决定删不删，会在两个 ATTACH 之间误删。
//!
//! ## 隐私
//!
//! 建 secret 的 SQL 里带口令：本模块的 `Debug` 一律手写（只给名字），错误文本由调用方
//! 用 `scrub_credentials` / 掩码过一遍。

use std::collections::HashMap;
use std::sync::Mutex;

use duckdb::Connection;

use rds_store::persistence::credentials::{CredentialRow, SecretKeys};
use shared::error::{CommonError, CoreError};

/// 建 secret 用的 SQL（纯函数，便于单测；**含口令，不要打日志**）。
///
/// 形状与 `crates/connection/src/secret.rs::register` 对齐，只把 `PERSISTENT` 换成
/// `TEMPORARY`：同一套 option 拼法，少一种写法。
pub fn create_secret_sql(name: &str, cred: &CredentialRow, keys: &SecretKeys) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(keys.fields.len() + 2);
    parts.push(format!("TYPE {}", cred.secret_type.trim()));

    // BTreeMap 迭代有序：同样的凭据每次拼出来的 SQL 一致（便于比对与排错）
    for (key, value) in &keys.fields {
        let k = key.trim();
        if k.is_empty() || value.is_empty() {
            continue;
        }
        let upper = k.to_ascii_uppercase();
        // 端口是数值 option：带引号在部分扩展里会被当字符串再强转，直接给裸数字更稳
        if upper == "PORT" && value.chars().all(|c| c.is_ascii_digit()) {
            parts.push(format!("PORT {value}"));
        } else {
            parts.push(format!("{upper} {}", quote(value)));
        }
    }

    // SCOPE 以列为准；空则退回 JSON 里冗余的那份（整体导入时用）
    let scope = cred
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let s = keys.scope.trim();
            if s.is_empty() { None } else { Some(s) }
        });
    if let Some(scope) = scope {
        parts.push(format!("SCOPE {}", quote(scope)));
    }

    format!(
        "CREATE OR REPLACE TEMPORARY SECRET {} ({})",
        name,
        parts.join(", ")
    )
}

/// SQL 单引号字面量。
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// 一条已建 secret 的账。
#[derive(Debug, Clone)]
struct Built {
    name: String,
    /// 引用计数（只有数据库凭据会 > 0；云凭据恒为 0）。
    refs: u32,
    /// 云凭据：不计数、不随卸载拆。
    cloud: bool,
}

/// 进程内唯一的 secret 账本 + 执行入口。
#[derive(Debug, Default)]
pub struct SecretRuntime {
    built: Mutex<HashMap<String, Built>>,
}

impl SecretRuntime {
    pub fn new() -> Self {
        Self::default()
    }

    /// 引擎进程共用一份（项目分析引擎只有一个实例，见硬口径 H1）。
    pub fn shared() -> &'static Self {
        static SHARED: std::sync::OnceLock<SecretRuntime> = std::sync::OnceLock::new();
        SHARED.get_or_init(SecretRuntime::new)
    }

    /// 是否已经建过（界面"凭据不存在"快照用）。
    pub fn is_built(&self, cred_id: &str) -> bool {
        self.lock().contains_key(cred_id)
    }

    /// 当前引用计数（0 = 已建但没人用，或云凭据）。
    pub fn refs(&self, cred_id: &str) -> u32 {
        self.lock().get(cred_id).map(|b| b.refs).unwrap_or(0)
    }

    /// 已建 secret 的名字（没建过 `None`）。
    pub fn name_of(&self, cred_id: &str) -> Option<String> {
        self.lock().get(cred_id).map(|b| b.name.clone())
    }

    /// 数据库凭据：用前建、计数 +1。幂等——已建过只加计数。
    pub fn acquire(
        &self,
        conn: &Connection,
        cred: &CredentialRow,
        keys: &SecretKeys,
    ) -> Result<String, CoreError> {
        self.acquire_with(&mut |sql| exec(conn, sql), cred, keys)
    }

    /// 云凭据：会话建立时建好，不计数；重复调用不会再建。
    pub fn ensure_session(
        &self,
        conn: &Connection,
        cred: &CredentialRow,
        keys: &SecretKeys,
    ) -> Result<String, CoreError> {
        self.ensure_session_with(&mut |sql| exec(conn, sql), cred, keys)
    }

    /// 引用 -1；归零且不是云凭据 → `DROP`。返回是否真的拆了。
    pub fn release(&self, conn: &Connection, cred_id: &str) -> Result<bool, CoreError> {
        self.release_with(&mut |sql| exec(conn, sql), cred_id)
    }

    /// 无条件拆（删凭据 / 换凭据前）。
    pub fn drop_secret(&self, conn: &Connection, cred_id: &str) -> Result<bool, CoreError> {
        self.drop_with(&mut |sql| exec(conn, sql), cred_id)
    }

    /// 凭据被改：`DROP` + `CREATE`，引用计数保留（调用方随后把引用行置脏）。
    pub fn rebuild(
        &self,
        conn: &Connection,
        cred: &CredentialRow,
        keys: &SecretKeys,
    ) -> Result<String, CoreError> {
        self.rebuild_with(&mut |sql| exec(conn, sql), cred, keys)
    }

    /// 引擎关闭前清空（临时 secret 本就不落盘，这步只是显式）。
    pub fn drop_all(&self, conn: &Connection) -> Result<usize, CoreError> {
        self.drop_all_with(&mut |sql| exec(conn, sql))
    }

    /// 硬护栏：禁掉持久 secret。放在会话建立时跑一次。
    pub fn harden(conn: &Connection) -> Result<(), CoreError> {
        exec(conn, "SET allow_persistent_secrets = false")
    }

    // ---------- 与执行器解耦的内部实现（单测用假执行器，不依赖扩展） ----------

    fn acquire_with<F>(
        &self,
        exec: &mut F,
        cred: &CredentialRow,
        keys: &SecretKeys,
    ) -> Result<String, CoreError>
    where
        F: FnMut(&str) -> Result<(), CoreError>,
    {
        let name = cred.secret_name();
        let mut book = self.lock();
        if let Some(built) = book.get_mut(&cred.id) {
            built.refs = built.refs.saturating_add(1);
            return Ok(built.name.clone());
        }
        exec(&create_secret_sql(&name, cred, keys))?;
        book.insert(
            cred.id.clone(),
            Built {
                name: name.clone(),
                refs: 1,
                cloud: cred.is_cloud(),
            },
        );
        Ok(name)
    }

    fn ensure_session_with<F>(
        &self,
        exec: &mut F,
        cred: &CredentialRow,
        keys: &SecretKeys,
    ) -> Result<String, CoreError>
    where
        F: FnMut(&str) -> Result<(), CoreError>,
    {
        let name = cred.secret_name();
        let mut book = self.lock();
        if let Some(built) = book.get(&cred.id) {
            return Ok(built.name.clone());
        }
        exec(&create_secret_sql(&name, cred, keys))?;
        book.insert(
            cred.id.clone(),
            Built {
                name: name.clone(),
                refs: 0,
                cloud: true,
            },
        );
        Ok(name)
    }

    fn release_with<F>(&self, exec: &mut F, cred_id: &str) -> Result<bool, CoreError>
    where
        F: FnMut(&str) -> Result<(), CoreError>,
    {
        let mut book = self.lock();
        let Some(built) = book.get_mut(cred_id) else {
            return Ok(false);
        };
        built.refs = built.refs.saturating_sub(1);
        if built.refs > 0 || built.cloud {
            return Ok(false);
        }
        let name = built.name.clone();
        exec(&format!("DROP SECRET IF EXISTS {name}"))?;
        book.remove(cred_id);
        Ok(true)
    }

    fn drop_with<F>(&self, exec: &mut F, cred_id: &str) -> Result<bool, CoreError>
    where
        F: FnMut(&str) -> Result<(), CoreError>,
    {
        let mut book = self.lock();
        let Some(built) = book.remove(cred_id) else {
            return Ok(false);
        };
        exec(&format!("DROP SECRET IF EXISTS {}", built.name))?;
        Ok(true)
    }

    fn rebuild_with<F>(
        &self,
        exec: &mut F,
        cred: &CredentialRow,
        keys: &SecretKeys,
    ) -> Result<String, CoreError>
    where
        F: FnMut(&str) -> Result<(), CoreError>,
    {
        let name = cred.secret_name();
        let mut book = self.lock();
        let (refs, cloud) = match book.get(&cred.id) {
            Some(built) => (built.refs, built.cloud),
            None => (0, cred.is_cloud()),
        };
        exec(&format!("DROP SECRET IF EXISTS {name}"))?;
        exec(&create_secret_sql(&name, cred, keys))?;
        book.insert(
            cred.id.clone(),
            Built {
                name: name.clone(),
                refs,
                cloud,
            },
        );
        Ok(name)
    }

    fn drop_all_with<F>(&self, exec: &mut F) -> Result<usize, CoreError>
    where
        F: FnMut(&str) -> Result<(), CoreError>,
    {
        let mut book = self.lock();
        let names: Vec<String> = book.values().map(|b| b.name.clone()).collect();
        let mut dropped = 0usize;
        for name in names {
            match exec(&format!("DROP SECRET IF EXISTS {name}")) {
                Ok(()) => dropped += 1,
                // 关停阶段不因为一条拆不掉就中断：临时 secret 反正随实例消失
                Err(error) => {
                    tracing::warn!(secret = %name, error = %error, "关闭时拆 secret 失败")
                }
            }
        }
        book.clear();
        Ok(dropped)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Built>> {
        self.built
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn exec(conn: &Connection, sql: &str) -> Result<(), CoreError> {
    conn.execute_batch(sql)
        .map_err(|e| CoreError::common(CommonError::General(format!("执行 secret 语句失败：{e}"))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn cred(id: &str, secret_type: &str, scope: Option<&str>) -> CredentialRow {
        CredentialRow {
            id: id.to_string(),
            display_name: format!("{secret_type}-{id}"),
            secret_type: secret_type.to_string(),
            scope: scope.map(str::to_string),
            keys_enc: String::new(),
            note: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            last_used_at: None,
        }
    }

    fn keys(secret_type: &str, pairs: &[(&str, &str)]) -> SecretKeys {
        let fields: BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        SecretKeys::new(secret_type, fields)
    }

    /// 记录执行了什么，不连真 DuckDB（secret 类型要靠扩展，单测不该依赖它）。
    fn recorder() -> (
        impl FnMut(&str) -> Result<(), CoreError>,
        std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    ) {
        let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = log.clone();
        let f = move |sql: &str| {
            sink.borrow_mut().push(sql.to_string());
            Ok(())
        };
        (f, log)
    }

    #[test]
    fn sql_is_temporary_and_escapes_quotes() {
        let c = cred("cred_ab12cd34", "postgres", None);
        let k = keys(
            "postgres",
            &[
                ("host", "10.0.3.7"),
                ("port", "5432"),
                ("user", "o'brien"),
                ("password", "p'w"),
                ("database", "shop"),
            ],
        );
        let sql = create_secret_sql("rds_ab12cd34", &c, &k);
        assert!(
            sql.starts_with("CREATE OR REPLACE TEMPORARY SECRET rds_ab12cd34 ("),
            "{sql}"
        );
        assert!(sql.contains("PORT 5432"), "端口要裸数字：{sql}");
        assert!(sql.contains("USER 'o''brien'"), "单引号要转义：{sql}");
        assert!(!sql.contains("PERSISTENT"), "绝不允许持久 secret：{sql}");
        assert!(!sql.contains("SCOPE"), "数据库类不写 scope：{sql}");
    }

    #[test]
    fn cloud_scope_is_emitted() {
        let c = cred("cred_ff00ff00", "s3", Some("s3://lake/"));
        let k = keys(
            "s3",
            &[
                ("key_id", "AKIA"),
                ("secret", "shh"),
                ("region", "cn-north-1"),
            ],
        );
        let sql = create_secret_sql("rds_ff00ff00", &c, &k);
        assert!(sql.contains("TYPE s3"), "{sql}");
        assert!(
            sql.contains("SCOPE 's3://lake/'"),
            "云类必须带 scope：{sql}"
        );
    }

    #[test]
    fn acquire_twice_creates_once_and_release_drops_at_zero() {
        let rt = SecretRuntime::new();
        let c = cred("cred_ab12cd34", "postgres", None);
        let k = keys("postgres", &[("host", "h"), ("port", "5432")]);
        let (mut exec, log) = recorder();

        let n1 = rt.acquire_with(&mut exec, &c, &k).unwrap();
        let n2 = rt.acquire_with(&mut exec, &c, &k).unwrap();
        assert_eq!(n1, n2);
        assert_eq!(log.borrow().len(), 1, "第二次 acquire 不该重发 CREATE");
        assert_eq!(rt.refs("cred_ab12cd34"), 2);

        assert!(
            !rt.release_with(&mut exec, "cred_ab12cd34").unwrap(),
            "还有一处引用"
        );
        assert!(
            rt.release_with(&mut exec, "cred_ab12cd34").unwrap(),
            "归零要删"
        );
        assert!(log.borrow().last().unwrap().contains("DROP SECRET"));
        assert!(!rt.is_built("cred_ab12cd34"));
    }

    #[test]
    fn cloud_survives_release_and_is_idempotent() {
        let rt = SecretRuntime::new();
        let c = cred("cred_ff00ff00", "s3", Some("s3://lake/"));
        let k = keys("s3", &[("key_id", "AKIA"), ("secret", "s")]);
        let (mut exec, log) = recorder();

        rt.ensure_session_with(&mut exec, &c, &k).unwrap();
        rt.ensure_session_with(&mut exec, &c, &k).unwrap();
        assert_eq!(log.borrow().len(), 1, "会话内只建一次");
        assert!(
            !rt.release_with(&mut exec, "cred_ff00ff00").unwrap(),
            "云凭据不随卸载拆"
        );
        assert!(rt.is_built("cred_ff00ff00"));
        assert!(rt.drop_with(&mut exec, "cred_ff00ff00").unwrap());
        assert!(!rt.is_built("cred_ff00ff00"));
    }

    #[test]
    fn rebuild_keeps_refs() {
        let rt = SecretRuntime::new();
        let c = cred("cred_ab12cd34", "postgres", None);
        let k = keys("postgres", &[("host", "h")]);
        let (mut exec, log) = recorder();
        rt.acquire_with(&mut exec, &c, &k).unwrap();
        rt.rebuild_with(&mut exec, &c, &k).unwrap();
        assert_eq!(rt.refs("cred_ab12cd34"), 1, "重建立不该把引用清零");
        let sent = log.borrow();
        assert!(sent.iter().any(|s| s.contains("DROP SECRET")));
        assert_eq!(
            sent.iter()
                .filter(|s| s.starts_with("CREATE OR REPLACE TEMPORARY"))
                .count(),
            2
        );
    }

    #[test]
    fn drop_all_clears_book() {
        let rt = SecretRuntime::new();
        let a = cred("cred_aaaaaaaa", "postgres", None);
        let b = cred("cred_bbbbbbbb", "s3", Some("s3://b/"));
        let (mut exec, _log) = recorder();
        rt.acquire_with(&mut exec, &a, &keys("postgres", &[("host", "h")]))
            .unwrap();
        rt.ensure_session_with(&mut exec, &b, &keys("s3", &[("secret", "s")]))
            .unwrap();
        assert_eq!(rt.drop_all_with(&mut exec).unwrap(), 2);
        assert!(!rt.is_built("cred_aaaaaaaa"));
        assert!(!rt.is_built("cred_bbbbbbbb"));
    }
}
