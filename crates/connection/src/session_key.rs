//! 会话身份键（S1）：决定两条连接能不能共用同一条隧道会话。
//!
//! ## 为什么需要它
//!
//! `TunnelRegistry` 现在按 `conn_id` 持有 `TunnelLease`（`chain.rs`，S2 起：
//! `Arc<TunnelLeaseInner>` 里包一个 `TunnelGuard`，最后一个引用 drop 才关），
//! `TunnelGuard` 本身仍是所有权式（drop 即关，`connector/mod.rs:71-82`），
//! `SshTunnelConnector` 每连接新建一条 russh 会话 —— **N 个连接 = N 条 SSH**。
//! 要共享就必须先回答「哪两条连接是同一条会话」，本模块只做这一件事。
//!
//! ## 键里放什么，不放什么
//!
//! 会话身份 = **拨到哪** + **以谁的身份** + **host key 策略**：
//! `kind://user@host:port?auth=<身份>&host_key=<策略>`。
//!
//! 明确**不进键**的：`remote_host` / `remote_port` / `local_port` / `timeout_secs`。
//! 一条 SSH 会话可以开多条到不同目标的转发（转发身份是 S2 的 `ForwardKey`），
//! 所以目标进键会让「同跳板同库」这种最常见的共享场景白白失效。
//!
//! ## 凭据怎么进键
//!
//! 1. **凭据引用优先**（`auth_config_id`，引用式）：`ref:<id>` —— 引用即身份，不碰明文；
//! 2. 无引用时对凭据做**不可逆摘要**（sha256 前 8 字节，16 位十六进制）；
//! 3. **算不出身份就返回 `None`**：调用方必须独占（见计划 §6A 硬约束 3），
//!    宁可少共享一条会话，也不许把「A 的密码会话」发给 B 用。
//!
//! 键是可打印字符串，会进日志与审计（S6），所以**任何情况下都不含明文**。

use sha2::{Digest, Sha256};

use crate::config::{ProxyAuth, ProxyConfig, SshAuth, SshConfig};
use crate::known_hosts::HostKeyCheck;

/// 会话类型（与 `ConnectionMethod` 的三种隧道方式对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    Ssh,
    HttpProxy,
    SocksProxy,
}

impl SessionKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::HttpProxy => "http_proxy",
            Self::SocksProxy => "socks_proxy",
        }
    }
}

/// 会话身份键（规范化后的可打印字符串）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionKey(String);

impl SessionKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SessionKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// 凭据摘要：sha256 前 8 字节（16 位十六进制）。
///
/// 只用于身份区分，不用于保密承诺 —— 但足以让「同一份凭据」得到同一个键，
/// 且不会把原文带进日志。
pub fn auth_digest(secret: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// SSH 会话身份键。凭据无法标识时返回 `None`（调用方必须独占）。
///
/// `auth_ref`：凭据引用（`auth_config_id`），有值时优先于凭据本身参与身份。
pub fn ssh_session_key(config: &SshConfig, auth_ref: Option<&str>) -> Option<SessionKey> {
    let auth = ssh_auth_identity(&config.auth, auth_ref)?;
    Some(build(
        SessionKind::Ssh,
        &config.host,
        config.port,
        &config.username,
        &auth,
        Some(config.host_key_check),
    ))
}

/// 代理会话身份键。无认证的代理可共享；有认证但字段为空时返回 `None`。
pub fn proxy_session_key(
    kind: SessionKind,
    config: &ProxyConfig,
    auth_ref: Option<&str>,
) -> Option<SessionKey> {
    debug_assert!(
        matches!(kind, SessionKind::HttpProxy | SessionKind::SocksProxy),
        "proxy_session_key 只接受代理类型"
    );
    let auth = proxy_auth_identity(config.auth.as_ref(), auth_ref)?;
    Some(build(kind, &config.host, config.port, "", &auth, None))
}

fn ssh_auth_identity(auth: &SshAuth, auth_ref: Option<&str>) -> Option<String> {
    if let Some(reference) = non_empty(auth_ref) {
        return Some(format!("ref:{reference}"));
    }
    match auth {
        SshAuth::Password { password } => {
            let password = non_empty(Some(password.as_str()))?;
            Some(format!("sha256:{}", auth_digest(password)))
        }
        SshAuth::PrivateKey {
            key_path,
            passphrase,
        } => {
            let key_path = non_empty(Some(key_path.as_str()))?;
            // 路径本身进键（不同机器/不同 key 必须区分），口令只进摘要。
            let passphrase = passphrase.as_deref().unwrap_or("").trim();
            Some(format!("key:{key_path}:sha256:{}", auth_digest(passphrase)))
        }
        // agent 会话：同一 agent 即同一身份（DBeaver 的 Agent 认证同理）。
        SshAuth::Agent => Some("agent".to_string()),
    }
}

fn proxy_auth_identity(auth: Option<&ProxyAuth>, auth_ref: Option<&str>) -> Option<String> {
    if let Some(reference) = non_empty(auth_ref) {
        return Some(format!("ref:{reference}"));
    }
    match auth {
        // 无认证代理：所有人共用同一条代理会话是安全的。
        None => Some("none".to_string()),
        Some(auth) => {
            let username = non_empty(Some(auth.username.as_str()));
            let password = non_empty(Some(auth.password.as_str()));
            match (username, password) {
                (Some(username), Some(password)) => Some(format!(
                    "user:{username}:sha256:{}",
                    auth_digest(password)
                )),
                _ => None,
            }
        }
    }
}

fn build(
    kind: SessionKind,
    host: &str,
    port: u16,
    username: &str,
    auth: &str,
    host_key_check: Option<HostKeyCheck>,
) -> SessionKey {
    let host = normalize_host(host);
    // 用户名大小写敏感（SSH 账号是大小写敏感的），所以不规范化。
    let user = if username.trim().is_empty() {
        String::new()
    } else {
        format!("{}@", username.trim())
    };
    let mut key = format!("{}://{user}{host}:{port}?auth={auth}", kind.as_str());
    if let Some(check) = host_key_check {
        key.push_str("&host_key=");
        key.push_str(host_key_check_label(check));
    }
    SessionKey(key)
}

fn normalize_host(host: &str) -> String {
    host.trim().to_ascii_lowercase()
}

fn host_key_check_label(check: HostKeyCheck) -> &'static str {
    match check {
        HostKeyCheck::Tofu => "tofu",
        HostKeyCheck::Strict => "strict",
        HostKeyCheck::AllowUnknown => "allow_unknown",
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh_config() -> SshConfig {
        SshConfig {
            host: "db.prod.example.com".to_string(),
            port: 22,
            username: "deploy".to_string(),
            auth: SshAuth::Password {
                password: "hunter2".to_string(),
            },
            remote_host: "127.0.0.1".to_string(),
            remote_port: 5432,
            local_port: 0,
            timeout_secs: 30,
            host_key_check: HostKeyCheck::Tofu,
        }
    }

    // ---- SSH ----

    #[test]
    fn same_config_yields_the_same_key() {
        let a = ssh_session_key(&ssh_config(), None).expect("可标识");
        let b = ssh_session_key(&ssh_config(), None).expect("可标识");
        assert_eq!(a, b);
    }

    #[test]
    fn auth_reference_wins_over_the_secret_itself() {
        let mut first = ssh_config();
        first.auth = SshAuth::Password {
            password: "first".into(),
        };
        let mut second = ssh_config();
        second.auth = SshAuth::Password {
            password: "second".into(),
        };
        // 同一份凭据引用 → 同一条会话身份（凭据轮换不该换会话键）
        let a = ssh_session_key(&first, Some("AR_jump01")).expect("可标识");
        let b = ssh_session_key(&second, Some("AR_jump01")).expect("可标识");
        assert_eq!(a, b);
        assert!(a.as_str().contains("auth=ref:AR_jump01"));
    }

    #[test]
    fn different_auth_references_yield_different_keys() {
        let a = ssh_session_key(&ssh_config(), Some("AR_jump01")).expect("可标识");
        let b = ssh_session_key(&ssh_config(), Some("AR_jump02")).expect("可标识");
        assert_ne!(a, b, "不同凭据引用绝不能共享会话");
    }

    #[test]
    fn different_passwords_yield_different_keys() {
        let a = ssh_session_key(&ssh_config(), None).expect("可标识");
        let mut other = ssh_config();
        other.auth = SshAuth::Password {
            password: "hunter3".into(),
        };
        let b = ssh_session_key(&other, None).expect("可标识");
        assert_ne!(a, b);
    }

    #[test]
    fn private_key_path_and_passphrase_both_participate() {
        let mut config = ssh_config();
        config.auth = SshAuth::PrivateKey {
            key_path: "C:/keys/a".into(),
            passphrase: Some("p1".into()),
        };
        let a = ssh_session_key(&config, None).expect("可标识");

        config.auth = SshAuth::PrivateKey {
            key_path: "C:/keys/b".into(),
            passphrase: Some("p1".into()),
        };
        let b = ssh_session_key(&config, None).expect("可标识");
        assert_ne!(a, b, "不同私钥文件必须是不同身份");

        config.auth = SshAuth::PrivateKey {
            key_path: "C:/keys/a".into(),
            passphrase: Some("p2".into()),
        };
        let c = ssh_session_key(&config, None).expect("可标识");
        assert_ne!(a, c, "口令不同必须是不同身份");
    }

    #[test]
    fn agent_auth_is_shareable() {
        let mut config = ssh_config();
        config.auth = SshAuth::Agent;
        let key = ssh_session_key(&config, None).expect("agent 可标识");
        assert!(key.as_str().contains("auth=agent"));
    }

    #[test]
    fn empty_credentials_are_unshareable() {
        let mut config = ssh_config();
        config.auth = SshAuth::Password {
            password: "   ".into(),
        };
        assert!(
            ssh_session_key(&config, None).is_none(),
            "算不出身份必须返回 None（调用方独占）"
        );

        config.auth = SshAuth::PrivateKey {
            key_path: "  ".into(),
            passphrase: None,
        };
        assert!(ssh_session_key(&config, None).is_none());
    }

    // ---- 归一化 ----

    #[test]
    fn host_is_normalized_but_username_is_case_sensitive() {
        let a = ssh_session_key(&ssh_config(), None).expect("可标识");

        let mut upper = ssh_config();
        upper.host = "  DB.PROD.EXAMPLE.COM ".into();
        let b = ssh_session_key(&upper, None).expect("可标识");
        assert_eq!(a, b, "host 大小写与空白应归一");

        let mut user = ssh_config();
        user.username = "Deploy".into();
        let c = ssh_session_key(&user, None).expect("可标识");
        assert_ne!(a, c, "用户名大小写敏感，不得归一");
    }

    #[test]
    fn host_key_check_participates() {
        let a = ssh_session_key(&ssh_config(), None).expect("可标识");
        let mut strict = ssh_config();
        strict.host_key_check = HostKeyCheck::Strict;
        let b = ssh_session_key(&strict, None).expect("可标识");
        assert_ne!(a, b);
        assert!(a.as_str().contains("host_key=tofu"));
        assert!(b.as_str().contains("host_key=strict"));
    }

    #[test]
    fn target_and_local_port_do_not_participate() {
        let a = ssh_session_key(&ssh_config(), None).expect("可标识");
        let mut other = ssh_config();
        other.remote_host = "10.1.2.3".into();
        other.remote_port = 3306;
        other.local_port = 50000;
        other.timeout_secs = 5;
        let b = ssh_session_key(&other, None).expect("可标识");
        assert_eq!(a, b, "同一会话可开多条转发，目标与本地端口不得进键");
    }

    // ---- 代理 ----

    #[test]
    fn proxy_without_auth_is_shareable() {
        let config = ProxyConfig {
            host: "proxy.corp".into(),
            port: 8080,
            auth: None,
            no_proxy: vec!["localhost".into()],
            timeout_secs: 30,
        };
        let key = proxy_session_key(SessionKind::HttpProxy, &config, None).expect("可共享");
        assert!(key.as_str().starts_with("http_proxy://proxy.corp:8080"));
        assert!(key.as_str().contains("auth=none"));

        let socks = proxy_session_key(SessionKind::SocksProxy, &config, None).expect("可共享");
        assert_ne!(key, socks, "HTTP 代理与 SOCKS 代理不是同一条会话");
    }

    #[test]
    fn proxy_with_partial_credentials_is_unshareable() {
        let config = ProxyConfig {
            host: "proxy.corp".into(),
            port: 8080,
            auth: Some(ProxyAuth {
                username: "u".into(),
                password: "   ".into(),
            }),
            no_proxy: Vec::new(),
            timeout_secs: 30,
        };
        assert!(proxy_session_key(SessionKind::HttpProxy, &config, None).is_none());
    }

    #[test]
    fn key_never_contains_the_plaintext_secret() {
        let key = ssh_session_key(&ssh_config(), None).expect("可标识");
        assert!(
            !key.as_str().contains("hunter2"),
            "会话键会进日志/审计，绝不能含明文：{key}"
        );

        let proxy = ProxyConfig {
            host: "proxy.corp".into(),
            port: 8080,
            auth: Some(ProxyAuth {
                username: "u".into(),
                password: "s3cret".into(),
            }),
            no_proxy: Vec::new(),
            timeout_secs: 30,
        };
        let proxy_key = proxy_session_key(SessionKind::HttpProxy, &proxy, None).expect("可标识");
        assert!(!proxy_key.as_str().contains("s3cret"), "{proxy_key}");
    }
}
