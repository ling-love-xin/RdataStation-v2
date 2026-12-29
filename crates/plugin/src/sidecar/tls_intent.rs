//! 交给插件进程的 TLS 意图。
//!
//! # 这一段为什么必须存在（取证）
//!
//! 1. `DriverConnectionConfig::tls` 标了 `#[serde(skip)]` + `#[specta(skip)]`
//!    （`crates/driver/src/registry/config.rs:54-62`）：它是注释里写明的「进程内派生的
//!    连接参数，不是可持久化的配置项」，所以序列化成 `session.open` 的 `params` 时
//!    **整块消失**。
//! 2. `url_params::append_ssl_params` 对不认识的驱动直接 `return url`，
//!    只留一句 `warn`（`crates/connection/src/url_params.rs:613-619`，
//!    「该驱动未声明 SSL 参数写法（JDBC/ODBC/插件驱动待接）」）。
//! 3. 于是插件驱动的处境是：用户勾了「校验服务器证书」、填了 CA 路径，这些意图
//!    既没进 URL、也没进 `params` —— **驱动侧接收不到任何 TLS 语义**，只能按自己的
//!    默认值连（多数客户端库的默认是「能协商就加密、不校验」）。
//!
//! 这正是 C1 在 native 侧修掉的同一个病：用户要求校验、系统静默没校验。native 侧
//! 有进程内的 `TlsRequest` 可拿，插件侧只有 JSON —— 所以这里把同一份意图落成协议里
//! 的显式字段 `params["tls_intent"]`，再由 `factory::create_database` 在 `driver.describe`
//! 之后核对驱动到底有没有声明 SSL 能力（声明不支持就拒绝建连，不留一份违背用户要求的连接）。
//!
//! 词汇与 `SslMode::as_str()` 一致（`disable` / `prefer` / `require` / `verify-ca` /
//! `verify-full`，见 `crates/connection/src/url_params.rs:458-466`），非 Rust 插件
//! （JDBC/ODBC 壳）读字符串即可，不需要认任何客户端库的字面量。

use connection::config::TlsRequest;
use connection::url_params::SslMode;

/// `session.open` 参数里这段的键名。
///
/// 用 `tls` 而不是 `tls_intent`：`link-contract.md` §3 已经把这一段定名 `tls`
/// （`{ "mode": "verify-full", "ca": …, "cert": …, "key": … }`），UI 的内联覆盖结构
/// 也是同一套短名（`connection_dialog/src/services/connection_service/runtime.rs:1100`）。
/// 协议里不存在同名冲突 —— `DriverConnectionConfig.tls` 带 `#[serde(skip)]`，
/// 序列化后 params 里本来就没有这个键。
pub const TLS_INTENT_KEY: &str = "tls";

/// 「能消费 tls 结构（而非只能靠 URL 参数）」的能力键。
///
/// 判据只认这一个：`ssl` 之类的旧键只表示「支持 SSL」，可能只到「加密」——
/// 而用户勾的是「校验」。加密 ≠ 校验，这是 C1 的教训，不能在插件侧重犯。
pub const CAP_STRUCTURED_TLS: &str = "structured_tls";

/// 「至少能做 SSL」的能力键（用于"只要求加密"时的留痕判断）。
pub const CAP_SSL: &str = "ssl";

/// 一份与语言/驱动无关的 TLS 要求。
///
/// `verify_chain = true` 的含义是「用户要求校验证书链，驱动做不到就该拒绝连接」，
/// 不是「尽量校验」。插件不该把它降级成 warning。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TlsIntent {
    /// `disable` / `prefer` / `require` / `verify-ca` / `verify-full`
    pub mode: String,
    /// 要校验证书链（`verify-ca` 及以上）。
    pub verify_chain: bool,
    /// 要校验主机名（仅 `verify-full`）。
    pub verify_hostname: bool,
    /// 要加密（除 `disable` 外都是 true）。与 `verify_chain` 分开：加密 ≠ 校验。
    pub require_encryption: bool,
    /// 自定义 CA（空白视为未填，与表单清洗同一口径）。
    pub ca: Option<String>,
    /// 客户端证书（双向认证）。
    pub cert: Option<String>,
    /// 客户端私钥（双向认证）。
    pub key: Option<String>,
}

impl TlsIntent {
    /// 从宿主派生的 [`TlsRequest`] 取意图。
    ///
    /// 只读 getter，不碰文件：证书路径是**路径**不是内容 —— 插件进程与宿主同机，
    /// 由它自己去读文件即可，宿主不替它把 PEM 塞进协议（那会把私钥字节搬进 JSON）。
    pub fn from_request(req: &TlsRequest) -> Self {
        Self {
            mode: req.mode.as_str().to_string(),
            verify_chain: req.verifies_chain(),
            verify_hostname: req.verifies_hostname(),
            require_encryption: !matches!(req.mode, SslMode::Disable),
            ca: req.ca_path().map(str::to_string),
            cert: req.client_cert_path().map(str::to_string),
            key: req.client_key_path().map(str::to_string),
        }
    }
}

/// 把 TLS 意图塞进 `session.open` 的 `params`。
///
/// 返回是否真的写入了（没有 TLS 请求 / `params` 不是对象时返回 false）。
/// 不改 `DriverConnectionConfig` 本体 —— 那个结构的 `tls` 字段是进程内参数，
/// 不属于序列化契约。
pub fn inject(params: &mut serde_json::Value, tls: Option<&TlsRequest>) -> bool {
    let Some(tls) = tls else {
        return false;
    };
    let Some(obj) = params.as_object_mut() else {
        tracing::warn!(
            target: "plugin_tls",
            "session.open 的 params 不是 JSON 对象，TLS 意图无处可放"
        );
        return false;
    };
    match serde_json::to_value(TlsIntent::from_request(tls)) {
        Ok(v) => {
            obj.insert(TLS_INTENT_KEY.to_string(), v);
            true
        }
        Err(e) => {
            // 纯 struct + 基本类型序列化不该失败；真失败也不能让连接因为"附带意图"而失败。
            tracing::warn!(target: "plugin_tls", error = %e, "TLS 意图序列化失败，插件收不到 TLS 语义");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use connection::config::SslConfig;

    fn req(mode: SslMode, ca: Option<&str>) -> TlsRequest {
        let ssl = SslConfig {
            verify_server_cert: mode.requires_verification(),
            ca_cert_path: ca.map(str::to_string),
            ..Default::default()
        };
        TlsRequest::new(mode, ssl)
    }

    #[test]
    fn verify_ca_carries_chain_flag_and_ca_path() {
        let intent = TlsIntent::from_request(&req(SslMode::VerifyCa, Some("D:/ca.pem")));
        assert_eq!(intent.mode, "verify-ca");
        assert!(intent.verify_chain);
        assert!(!intent.verify_hostname, "verify-ca 不校主机名");
        assert!(intent.require_encryption);
        assert_eq!(intent.ca.as_deref(), Some("D:/ca.pem"));
    }

    #[test]
    fn verify_full_asks_for_hostname_too() {
        let intent = TlsIntent::from_request(&req(SslMode::VerifyFull, None));
        assert_eq!(intent.mode, "verify-full");
        assert!(intent.verify_chain);
        assert!(intent.verify_hostname);
        assert!(
            intent.ca.is_none(),
            "没填 CA 就用系统信任库，不能凭空造路径"
        );
    }

    #[test]
    fn require_encrypts_without_verification() {
        let intent = TlsIntent::from_request(&req(SslMode::Require, None));
        assert_eq!(intent.mode, "require");
        assert!(intent.require_encryption);
        assert!(!intent.verify_chain, "加密不等于校验");
    }

    #[test]
    fn disable_declares_no_encryption() {
        let intent = TlsIntent::from_request(&req(SslMode::Disable, None));
        assert_eq!(intent.mode, "disable");
        assert!(!intent.require_encryption);
        assert!(!intent.verify_chain);
    }

    #[test]
    fn blank_cert_paths_are_not_leaked_as_empty_strings() {
        let intent = TlsIntent::from_request(&req(SslMode::VerifyCa, Some("   ")));
        assert!(intent.ca.is_none(), "空白路径与未填同义");
    }

    #[test]
    fn inject_writes_the_key_only_when_a_request_exists() {
        let mut params = serde_json::json!({"driver": "oracle"});
        assert!(!inject(&mut params, None));
        assert!(params.get(TLS_INTENT_KEY).is_none());

        let tls = req(SslMode::VerifyCa, Some("D:/ca.pem"));
        assert!(inject(&mut params, Some(&tls)));
        let got = params.get(TLS_INTENT_KEY).expect("已注入");
        assert_eq!(got["mode"], "verify-ca");
        assert_eq!(got["verify_chain"], true);
        // 原有字段不被破坏
        assert_eq!(params["driver"], "oracle");
    }

    #[test]
    fn inject_is_a_no_op_on_non_object_params() {
        let mut params = serde_json::json!("not-an-object");
        let tls = req(SslMode::Require, None);
        assert!(!inject(&mut params, Some(&tls)));
        assert_eq!(params, serde_json::json!("not-an-object"));
    }
}
