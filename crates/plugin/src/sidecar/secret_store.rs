//! 凭据引用制的**宿主实现面**：把 `kss://…` 引用解析成一次性字节。
//!
//! 协议面在 `host.rs`（`SecretRef` / `host.request_credential` / `host.secret.resolve`），
//! `host_provider.rs` 只负责把它接到这个 trait 上。这一层做成 trait 而不是直接查库，
//! 是因为 ref 的语义属于**外层**（连接 / 凭据 / 审计），插件进程不该知道宿主把凭据
//! 存在哪（SQLite、系统钥匙串、外部 vault 都行）。
//!
//! ## 为什么 ref 里带 id 而不是直接带明文
//!
//! `session.open` 的 `params` 是插件进程可见的 JSON。凭据一旦写进 `params`，它就
//! 在插件地址空间里留了一份副本，宿主事后既无法撤销、也无法审计"谁用了它"。
//! 引用制的下限是：插件拿到的只是地址，取值的动作回到宿主，宿主能在那一刻记录
//! （谁、哪个插件、什么时候、取了哪条），并在未来某个版本换掉后端而不改协议。
//!
//! ## 当前 ref 词汇
//!
//! `kss://auth/<auth_config_id>/<field>` —— 指向全局库 `auth_configs` 一行里的
//! JSON 字段（`password` / `passphrase` / `clientSecret`，即 `auth_store` 加密的那三个）。
//! `auth_configs` 的行由 `auth_store::get_auth_config` 读出时**已经解密**（见
//! `store/src/persistence/auth_store.rs:243`），这里不再二次解密。
//!
//! 未列出的 scheme 一律 `InvalidRef` —— 宁可明确拒绝，也不要猜一个前缀。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::OpenFlags;

/// 宿主侧凭据后端。`resolve` 是**同步**的：它被 `HostApiHandler::handle`（同步面）
/// 调用，且一次查询是毫秒级的小读；低频（只在插件真的要取值时）。
pub trait SecretStore: Send + Sync + std::fmt::Debug {
    fn resolve(&self, reference: &str) -> Result<Vec<u8>, SecretStoreError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretStoreError {
    /// ref 语法不合法 / scheme 不认识。
    InvalidRef(String),
    /// ref 语法对，但目标不存在（行被删、字段为空）。
    NotFound(String),
    /// 后端本身出错（库打不开、行损坏）。
    Backend(String),
}

impl std::fmt::Display for SecretStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRef(detail) => write!(f, "凭据引用不合法：{detail}"),
            Self::NotFound(detail) => write!(f, "凭据不存在：{detail}"),
            Self::Backend(detail) => write!(f, "凭据后端出错：{detail}"),
        }
    }
}

/// `kss://auth/<auth_config_id>/<field>` → `(id, field)`。
///
/// 只接受两段路径；id 与 field 都不得为空、不得含 `/` 或 `..`（ref 是外部输入，
/// 不进路径拼接，但一样按不可信字符串处理）。
pub fn parse_auth_ref(reference: &str) -> Result<(&str, &str), SecretStoreError> {
    let rest = reference
        .strip_prefix("kss://auth/")
        .ok_or_else(|| SecretStoreError::InvalidRef(format!("不认识的 scheme：{reference}")))?;
    let mut parts = rest.split('/');
    let id = parts.next().unwrap_or_default();
    let field = parts.next().unwrap_or_default();
    if id.is_empty() || field.is_empty() || parts.next().is_some() {
        return Err(SecretStoreError::InvalidRef(format!(
            "期望 kss://auth/<id>/<field>，实际是 {reference}"
        )));
    }
    for part in [id, field] {
        if part == "." || part == ".." || part.contains('\\') || part.contains(' ') {
            return Err(SecretStoreError::InvalidRef(format!(
                "路径段不合法：{part}"
            )));
        }
    }
    Ok((id, field))
}

/// `/` 分隔的 ref 里允许的字符集（id 是 uuid / 自定义串，field 是 JSON 键）。
const MAX_REF_LEN: usize = 200;

/// 全局库里的认证档案（`auth_configs`）。
///
/// 库路径按需取（`engine::persistence::get_global_db_path()`），不在构造期做 IO：
/// `PluginManager` 的构造发生在迁移完成之前也不能炸。
#[derive(Clone)]
pub struct AuthConfigSecretStore {
    path: Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>,
}

impl std::fmt::Debug for AuthConfigSecretStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AuthConfigSecretStore")
    }
}

impl Default for AuthConfigSecretStore {
    fn default() -> Self {
        Self {
            path: Arc::new(|| engine::persistence::get_global_db_path().ok()),
        }
    }
}

impl AuthConfigSecretStore {
    /// 指到某个确定的库文件（测试 / 迁移前的临时库）。
    pub fn at(path: impl Into<PathBuf>) -> Self {
        let p: PathBuf = path.into();
        Self {
            path: Arc::new(move || Some(p.clone())),
        }
    }

    fn open(&self) -> Result<rusqlite::Connection, SecretStoreError> {
        let path = (self.path)()
            .ok_or_else(|| SecretStoreError::Backend("全局库路径不可用".to_string()))?;
        open_read_only(&path)
    }
}

fn open_read_only(path: &Path) -> Result<rusqlite::Connection, SecretStoreError> {
    rusqlite::Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| SecretStoreError::Backend(format!("打开 {} 失败：{e}", path.display())))
}

impl SecretStore for AuthConfigSecretStore {
    fn resolve(&self, reference: &str) -> Result<Vec<u8>, SecretStoreError> {
        if reference.len() > MAX_REF_LEN {
            return Err(SecretStoreError::InvalidRef("引用过长".to_string()));
        }
        let (id, field) = parse_auth_ref(reference)?;
        let conn = self.open()?;
        let cfg = engine::persistence::auth_store::get_auth_config(&conn, id)
            .map_err(|e| SecretStoreError::Backend(format!("读 auth_configs 失败：{e}")))?
            .ok_or_else(|| SecretStoreError::NotFound(format!("auth_config {id} 不存在")))?;
        let data: serde_json::Value = serde_json::from_str(&cfg.auth_data).map_err(|e| {
            SecretStoreError::Backend(format!("auth_config {id} 的 auth_data 不是 JSON：{e}"))
        })?;
        let value = data
            .get(field)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                SecretStoreError::NotFound(format!("auth_config {id} 没有字段 {field}"))
            })?;
        Ok(value.as_bytes().to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_accepts_two_segments_only() {
        assert_eq!(
            parse_auth_ref("kss://auth/abc/password"),
            Ok(("abc", "password"))
        );
        for bad in [
            "kss://auth/abc",
            "kss://auth//password",
            "kss://auth/abc/",
            "kss://auth/a/b/c",
            "https://auth/abc/password",
            "kss://conn/abc/password",
            "kss://auth/../password",
            "kss://auth/abc/pass word",
        ] {
            assert!(
                matches!(parse_auth_ref(bad), Err(SecretStoreError::InvalidRef(_))),
                "{bad} 应当被拒绝"
            );
        }
    }

    #[test]
    fn resolve_reads_decrypted_field_from_auth_configs() {
        let dir = tempdir();
        let path = dir.join("global.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute(
            "CREATE TABLE auth_configs (
                id TEXT PRIMARY KEY, name TEXT, auth_type TEXT NOT NULL,
                auth_data TEXT NOT NULL, origin TEXT, source_id TEXT,
                snapshot_at TEXT,
                created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
                updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP)",
            [],
        )
        .unwrap();
        // auth_data 存的是明文（get_auth_config 会再解一次；没有 AES: 前缀则原样返回）
        conn.execute(
            "INSERT INTO auth_configs (id, auth_type, auth_data) VALUES (?1, 'password', ?2)",
            rusqlite::params!["a1", r#"{"username":"u","password":"p@ss"}"#],
        )
        .unwrap();
        drop(conn);

        let store = AuthConfigSecretStore::at(path);
        assert_eq!(
            store.resolve("kss://auth/a1/password").unwrap(),
            b"p@ss".to_vec()
        );

        // 不存在的行 / 不存在的字段 / 空字段 / 坏 scheme
        assert!(matches!(
            store.resolve("kss://auth/nope/password"),
            Err(SecretStoreError::NotFound(_))
        ));
        assert!(matches!(
            store.resolve("kss://auth/a1/nothing"),
            Err(SecretStoreError::NotFound(_))
        ));
        assert!(matches!(
            store.resolve("kss://conn/a1/password"),
            Err(SecretStoreError::InvalidRef(_))
        ));
    }

    fn tempdir() -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "rds-secret-store-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&base).unwrap();
        base
    }
}
