//! 连接 URL 处理（C3 收敛：自 workbench `connection_service` / `nav_runtime` 下沉）。
//!
//! 职责：记录 → URL 组装（userinfo 百分号编码）、URL 脱敏、URL 凭据提取。
//! 只依赖 `shared`（加密）与本 crate 的 `model::DataSource`，不依赖 engine，
//! 因此可被传输层与 UI 层同时复用。

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

use crate::model::DataSource;

/// userinfo 段允许的字符集（RFC 3986 unreserved）；其余（含 `:` `@` `%` `?` `/` `#`）一律编码。
const USERINFO: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// userinfo 百分号编码（用户名 / 密码中的特殊字符不得原样进入 URL）。
pub fn encode_userinfo(s: &str) -> String {
    utf8_percent_encode(s, USERINFO).to_string()
}

/// 组装运行时连接 URL。
///
/// - 网络库：`{driver}://{user[:pass]@}{host}[:port]/[database]`
/// - 文件库（sqlite / duckdb）：`{driver}://{path}`
///
/// 密码取自 `password_encrypted`（AES 解密后百分号编码）；
/// 组装失败（密文损坏 / 文件库缺路径）返回中文错误。
pub fn build_connection_url(ds: &DataSource) -> Result<String, String> {
    build_connection_url_scoped(ds, None)
}

/// 按凭据作用域组装运行时 URL。
///
/// - `project_root = None`：全局连接，密码走全局数据根密钥（machine/os/master/legacy）。
/// - `project_root = Some(root)`：项目连接，密码先试 `<root>/.RSmeta/secrets/project.key`，
///   再回退全局钥集（旧项目密文懒迁移期间仍可连）；本函数只解密，不负责重加密落库。
///
/// 文件型连接（sqlite/duckdb）不使用 URL 口令，在解密前即返回。
pub fn build_connection_url_scoped(
    ds: &DataSource,
    project_root: Option<&std::path::Path>,
) -> Result<String, String> {
    let driver = ds.db_type.as_str();
    if matches!(driver, "sqlite" | "duckdb") {
        let path = ds
            .database
            .clone()
            .or_else(|| ds.host.clone())
            .filter(|p| !p.is_empty())
            .ok_or_else(|| "文件型连接缺少数据库路径".to_string())?;
        return Ok(format!("{driver}://{path}"));
    }

    let password = match ds.password_encrypted.as_deref() {
        Some(enc) if !enc.is_empty() => Some(match project_root {
            Some(root) => shared::project_vault::decrypt_for_project(root, enc)
                .map(|out| out.plaintext)
                .map_err(|e| format!("解密密码失败: {e}"))?,
            None => {
                shared::crypto::decrypt_password(enc).map_err(|e| format!("解密密码失败: {e}"))?
            }
        }),
        _ => None,
    };

    // `Some("")` 不能等同于 `None`：空串会拼出 `postgres://user@:5432/db`，
// tokio-postgres 报 "both host and hostaddr are missing"（Display 只剩
// "invalid configuration"）。地址缺失是**待补的输入**，直接说清楚是哪条连接。
let host = match ds.host.as_deref() {
    Some(h) if h.trim().is_empty() => {
        return Err(format!("连接「{}」缺少主机地址（host 为空）", ds.name))
    }
    Some(h) => h.trim().to_string(),
    None => "127.0.0.1".to_string(),
};
    let port = ds.port.map(|p| format!(":{p}")).unwrap_or_default();
    let database = ds.database.clone().unwrap_or_default();
    let cred = match (ds.username.as_deref(), password.as_deref()) {
        (Some(u), Some(p)) if !u.is_empty() => {
            format!("{}:{}@", encode_userinfo(u), encode_userinfo(p))
        }
        (Some(u), None) if !u.is_empty() => format!("{}@", encode_userinfo(u)),
        _ => String::new(),
    };

    Ok(format!("{driver}://{cred}{host}{port}/{database}"))
}

/// 把 URL 拆成 `(scheme://, userinfo, @host…路径)`。
///
/// **必须在 authority（到第一个 `/` 为止）里取"最后一个 `@`"**：用户手输的口令
/// 常常带未转义的 `@`（`u:p@ss@db:5432`），按"第一个 `@`"会让 `ss@db:5432` 变成
/// 主机段——密码被切掉前半截，剩下的 `ss` 直接留在"主机名"里。对脱敏函数来说这
/// 是假脱敏（`******` 后面跟着半截口令）；对引用制的 `strip_password_from_url`
/// 更糟：那半截口令会被当成主机名交给插件。
fn split_authority(url: &str) -> Option<(&str, &str, &str)> {
    let scheme_end = url.find("://")?;
    let prefix = &url[..scheme_end + 3];
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let at = authority.rfind('@')?;
    Some((prefix, &authority[..at], &rest[at..]))
}

/// 脱敏 URL 中的密码（`******`），用于日志与展示。
pub fn mask_password_in_url(url: &str) -> String {
    if let Some((prefix, auth, tail)) = split_authority(url) {
        if let Some(colon_pos) = auth.find(':') {
            let username = &auth[..colon_pos];
            return format!("{}{}:******{}", prefix, username, tail);
        }
        return format!("{}{}******{}", prefix, auth, tail);
    }
    url.to_string()
}

/// 从 URL 提取 `(username, password)`（旧数据迁移与持久化补齐用）。
///
/// 支持 `mysql://user:pass@host:port/database` 形式；文件库 URL 返回 `(None, None)`。
pub fn extract_credentials_from_url(url: &str) -> (Option<String>, Option<String>) {
    if let Some((_, auth, _)) = split_authority(url) {
        if let Some(colon_pos) = auth.find(':') {
            let username = auth[..colon_pos].to_string();
            let password = auth[colon_pos + 1..].to_string();
            (Some(username), Some(password))
        } else {
            (Some(auth.to_string()), None)
        }
    } else {
        (None, None)
    }
}

/// 抹掉 URL 里的密码，**保留用户名**（引用制驱动用：口令由插件自己
/// `host.secret.resolve` 换，URL 里只留 `user@host`）。
///
/// 与 [`mask_password_in_url`] 的分工：那个给日志/展示（`user:******@host`），
/// 这个给**真的不想把口令交出去**的场合（`user@host`）。
pub fn strip_password_from_url(url: &str) -> String {
    if let Some((prefix, auth, tail)) = split_authority(url)
        && let Some(colon_pos) = auth.find(':') {
            let username = &auth[..colon_pos];
            return format!("{}{}{}", prefix, username, tail);
        }
    url.to_string()
}

/// URL 是否含明文密码（旧数据迁移检测：存在 `user:pass@` 且未脱敏）。
pub fn url_has_plaintext_password(url: &str) -> bool {
    match split_authority(url) {
        Some((_, auth, _)) => auth.contains(':') && !auth.contains("******"),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ConnectionScope, DataSource};

    fn ds(
        db_type: &str,
        host: Option<&str>,
        port: Option<u16>,
        database: Option<&str>,
    ) -> DataSource {
        DataSource {
            id: "G_conn_demo".to_string(),
            name: "demo".to_string(),
            db_type: db_type.to_string(),
            host: host.map(str::to_string),
            port,
            database: database.map(str::to_string),
            schema_name: None,
            username: None,
            password_encrypted: None,
            description: None,
            driver_id: None,
            environment_id: None,
            auth_config_id: None,
            auth_method: None,
            network_config_id: None,
            network_refs: None,
            driver_properties: None,
            advanced_options: None,
            options: None,
            tags: None,
            metadata_path: None,
            server_version: None,
            scope: ConnectionScope::Global,
            is_active: true,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn test_build_url_network_with_encoded_credentials() {
        let mut d = ds("postgres", Some("10.0.0.9"), Some(5433), Some("warehouse"));
        d.username = Some("alice@corp".to_string());
        d.password_encrypted =
            Some(shared::crypto::encrypt_password("p@ss:w/rd%").expect("encrypt"));

        let url = build_connection_url(&d).expect("build");
        assert_eq!(
            url,
            "postgres://alice%40corp:p%40ss%3Aw%2Frd%25@10.0.0.9:5433/warehouse"
        );
        // 脱敏保留用户名，隐藏密码。
        assert_eq!(
            mask_password_in_url(&url),
            "postgres://alice%40corp:******@10.0.0.9:5433/warehouse"
        );
    }

    #[test]
    fn test_build_url_without_password() {
        let mut d = ds("mysql", Some("127.0.0.1"), Some(3306), Some("orders"));
        d.username = Some("root".to_string());
        assert_eq!(
            build_connection_url(&d).expect("build"),
            "mysql://root@127.0.0.1:3306/orders"
        );
    }

    #[test]
    fn test_build_url_empty_host_errors_instead_of_silent_loopback() {
        // 空串曾等价于「没填」，拼出 `postgres://u@:5432/db`，tokio-postgres 只回
        // "invalid configuration"，用户完全看不出是地址没填。
        let d = ds("postgres", Some(""), Some(5432), Some("db"));
        let err = build_connection_url(&d).expect_err("空 host 必须报错");
        assert!(err.contains("主机地址"), "错误要点明缺什么: {err}");
        assert!(err.contains("demo"), "错误要点明是哪条连接: {err}");

        // `None` 仍保留既有回退（不是这次要改的语义）。
        let none_host = ds("postgres", None, Some(5432), Some("db"));
        assert!(build_connection_url(&none_host).is_ok());
    }

    #[test]
    fn test_build_url_file_db_uses_database_field() {
        let d = ds("duckdb", None, None, Some("/data/analytics.duckdb"));
        assert_eq!(
            build_connection_url(&d).expect("build"),
            "duckdb:///data/analytics.duckdb"
        );

        let empty = ds("sqlite", None, None, None);
        assert!(build_connection_url(&empty).is_err(), "缺路径应报错");
    }

    #[test]
    fn test_build_url_broken_ciphertext_errors() {
        let mut d = ds("postgres", Some("h"), Some(5432), Some("db"));
        d.username = Some("u".to_string());
        d.password_encrypted = Some("not-a-valid-cipher".to_string());
        assert!(build_connection_url(&d).is_err(), "密文损坏应报错");
    }

    #[test]
    fn test_scoped_url_project_key_and_legacy_fallback() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rds-url-vault-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);

        // 项目 DEK 加密的口令：项目作用域可解。
        let project_enc =
            shared::project_vault::encrypt_for_project(&root, "proj-pw").expect("项目加密");
        let mut pd = ds("postgres", Some("h"), Some(5432), Some("db"));
        pd.username = Some("u".to_string());
        pd.password_encrypted = Some(project_enc.clone());
        let url = build_connection_url_scoped(&pd, Some(&root)).expect("项目钥解密");
        assert!(
            url.starts_with("postgres://u:proj-pw@"),
            "项目钥口令应进入 URL：{url}"
        );

        // 同一密文在全局作用域解不开（随机 DEK 不属于全局钥集）。
        assert!(
            build_connection_url(&pd).is_err(),
            "项目钥密文不应被全局钥解开"
        );

        // 旧全局钥密文在项目作用域仍可回退解开（懒迁移兼容，不阻塞连接）。
        let legacy_enc = shared::crypto::encrypt_password("legacy-pw").expect("全局加密");
        let mut ld = ds("mysql", Some("h"), Some(3306), Some("db"));
        ld.username = Some("u".to_string());
        ld.password_encrypted = Some(legacy_enc);
        let legacy_url =
            build_connection_url_scoped(&ld, Some(&root)).expect("旧全局钥回退解密");
        assert!(
            legacy_url.starts_with("mysql://u:legacy-pw@"),
            "旧全局口令应回退解开：{legacy_url}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_extract_credentials() {
        assert_eq!(
            extract_credentials_from_url("mysql://root:secret@h:3306/db"),
            (Some("root".to_string()), Some("secret".to_string()))
        );
        assert_eq!(
            extract_credentials_from_url("postgres://onlyuser@h/db"),
            (Some("onlyuser".to_string()), None)
        );
        assert_eq!(
            extract_credentials_from_url("sqlite:///tmp/x.db"),
            (None, None)
        );
        assert_eq!(extract_credentials_from_url("not-a-url"), (None, None));
    }

    #[test]
    fn test_mask_password_without_auth_is_identity() {
        assert_eq!(
            mask_password_in_url("duckdb:///data/analytics.duckdb"),
            "duckdb:///data/analytics.duckdb"
        );
        // 无密码但有用户名：保留用户名（修复旧实现丢失用户名的问题）。
        assert_eq!(
            mask_password_in_url("mysql://root@h:3306/db"),
            "mysql://root******@h:3306/db"
        );
    }

    #[test]
    fn test_plaintext_password_detection() {
        assert!(url_has_plaintext_password("mysql://root:secret@h:3306/db"));
        assert!(!url_has_plaintext_password("mysql://root:******@h:3306/db"));
        assert!(!url_has_plaintext_password("mysql://root@h:3306/db"));
        assert!(!url_has_plaintext_password("duckdb:///data/x.duckdb"));
    }

    #[test]
    fn test_build_url_default_host_and_password_without_username() {
        // host 缺省 → 127.0.0.1；无用户名 → 凭据整段省略（密码不单独出现在 URL）
        let mut d = ds("postgres", None, Some(5432), Some("db"));
        d.password_encrypted = Some(shared::crypto::encrypt_password("pw").expect("encrypt"));
        assert_eq!(
            build_connection_url(&d).expect("build"),
            "postgres://127.0.0.1:5432/db"
        );

        // 有用户名无密码 → 仅用户名
        let mut d2 = ds("mysql", None, None, None);
        d2.username = Some("root".to_string());
        assert_eq!(
            build_connection_url(&d2).expect("build"),
            "mysql://root@127.0.0.1/"
        );
    }

    #[test]
    fn test_encode_userinfo_direct() {
        assert_eq!(encode_userinfo("alice@corp"), "alice%40corp");
        assert_eq!(encode_userinfo("p@ss:w/rd%"), "p%40ss%3Aw%2Frd%25");
        assert_eq!(encode_userinfo("plain"), "plain");
        assert_eq!(encode_userinfo(""), "");
    }

    #[test]
    fn test_extract_credentials_encoded_userinfo() {
        // userinfo 已百分号编码时按原样取出（解码由下游驱动负责）
        assert_eq!(
            extract_credentials_from_url("mysql://alice%40corp:p%40ss%3Aw%2Frd@h:3306/db"),
            (
                Some("alice%40corp".to_string()),
                Some("p%40ss%3Aw%2Frd".to_string())
            )
        );
    }

    #[test]
    fn test_mask_encoded_password_hidden() {
        assert_eq!(
            mask_password_in_url("postgres://u:p%40ss@h:5432/db"),
            "postgres://u:******@h:5432/db"
        );
    }

    #[test]
    fn test_plaintext_detection_encoded_still_flagged() {
        // 百分号编码的密码本质仍是明文（只是转义），应继续被识别为明文
        assert!(url_has_plaintext_password("mysql://root:sec%40ret@h/db"));
    }

    /// 引用制驱动：URL 交给插件前只留用户名，口令一个字节都不出去。
    #[test]
    fn test_strip_password_keeps_username_only() {
        assert_eq!(
            strip_password_from_url("mysql://root:secret@h:3306/db"),
            "mysql://root@h:3306/db"
        );
        // 百分号编码的口令一样要抹
        assert_eq!(
            strip_password_from_url("postgres://u:p%40ss@h:5432/db"),
            "postgres://u@h:5432/db"
        );
        // 只有用户名 / 文件型 / 无 scheme：原样
        assert_eq!(
            strip_password_from_url("mysql://root@h:3306/db"),
            "mysql://root@h:3306/db"
        );
        assert_eq!(
            strip_password_from_url("duckdb:///data/x.duckdb"),
            "duckdb:///data/x.duckdb"
        );
    }

    /// 口令里**未转义**的 `@`：按"第一个 @ 切"会把半截口令当成主机名留下。
    ///
    /// 用户手输口令时常见这种写法（`p@ss` 而不是 `p%40ss`）。脱敏函数若只抹掉
    /// 前半截，日志里就还留着后半截；引用制下更严重——`strip_password_from_url`
    /// 的产物要交给插件，残留的半截口令当成 host 一起过去了。
    #[test]
    fn test_password_with_raw_at_sign_is_fully_stripped() {
        let url = "postgres://u:p@ss@db.example.com:5432/app";
        assert_eq!(
            strip_password_from_url(url),
            "postgres://u@db.example.com:5432/app"
        );
        assert_eq!(
            mask_password_in_url(url),
            "postgres://u:******@db.example.com:5432/app"
        );
        assert_eq!(
            extract_credentials_from_url(url),
            (Some("u".into()), Some("p@ss".into())),
            "口令应完整取出，不能被 @ 截断"
        );
        assert!(url_has_plaintext_password(url));

        // 口令里带 `@` 且没有路径段（MySQL 常见）也要正确
        let bare = "mysql://root:a@b@h:3306";
        assert_eq!(strip_password_from_url(bare), "mysql://root@h:3306");
        assert_eq!(mask_password_in_url(bare), "mysql://root:******@h:3306");
    }
}
