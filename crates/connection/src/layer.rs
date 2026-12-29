//! 三类**正交层**的显式表达：`Forward` / `Inject` / `Observe`。
//!
//! # 为什么需要这一层（取证）
//!
//! 现状把"怎么到服务器"和"到了以后怎么握手"压成一个互斥的 `ConnectionMethod` enum
//! （`config.rs:36-54`）：选了 SSH 就没法再叠 TLS 意图，选了 SSL 就没法再叠代理——只能拼
//! `Chain(Vec<ChainHop>)` 这种"档案嵌套"表达。DBeaver 同样只能用固定二元组
//! （`DataSourceDescriptor.java:716-724` 只有 `proxyHandler` + `tunnelHandler` 两个槽，
//! 且顺序写死：代理永远在隧道外）。
//!
//! 这里把三者拆成**互不干扰的层**，一个连接 = 一份层清单：
//!
//! | 层 | 只允许做什么 | 绝不允许 |
//! |---|---|---|
//! | `Forward` | 改写 `dial`、建本地监听 | 改 `target`（用户原貌） |
//! | `Inject` | 填 TLS 握手意图（mode / CA / 证书名） | 改 `dial` |
//! | `Observe` | 旁挂计量 | 改任何字段 |
//!
//! # 编排硬约束（`validate` 逐条强制）
//!
//! 1. **代理在隧道之外**（`ForwardLayer::HttpProxy`/`SocksProxy` 的索引必须小于
//!    `SshTunnel`）——与 DBeaver 的层序一致，也是"先出网、再进内网"的唯一物理可行顺序；
//! 2. **至多一个 SSH 隧道、至多一个代理、至多一个 TLS 注入、至多一个观察层**；
//! 3. **转发层全部在注入层之前**（先决定往哪拨，再决定握手认谁）；
//! 4. **观察层必须最后**（它不该出现在任何"还在改写"的位置里）；
//! 5. **不允许多跳同类型**：多跳 SSH 属 `process_chain` 的既有实现，不在本结构表达。
//!
//! 这是一份**纯结构**：本文件不碰 IO、不碰 `ConnectionMethod`，只提供"能不能这样叠"
//! 的判定与人读标签。由 `chain.rs` 在 C5b 负责把档案映射成它。

use std::fmt;

use crate::config::{ChainHop, ConnectionMethod, TlsRequest};

/// 转发层的实现种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ForwardKind {
    /// SSH 本地端口转发（russh `direct-tcpip`）。
    SshTunnel,
    /// HTTP/HTTPS 代理（`CONNECT`）。
    HttpProxy,
    /// SOCKS4/5 代理。
    SocksProxy,
}

impl ForwardKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SshTunnel => "ssh",
            Self::HttpProxy => "http_proxy",
            Self::SocksProxy => "socks_proxy",
        }
    }

    /// 是不是"出网"型代理（与 SSH 隧道相对）。
    pub fn is_proxy(self) -> bool {
        matches!(self, Self::HttpProxy | Self::SocksProxy)
    }
}

impl fmt::Display for ForwardKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一层转发：**只描述"往哪拨"**，不含任何凭据。
///
/// 凭据永远用引用（`resource_id` 指向 `auth_configs` / 网络档案），
/// 明文不进这一层，也就不可能经 `via` / 审计 / 日志漏出去。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardLayer {
    pub kind: ForwardKind,
    /// 这一层的配置来源（网络档案 id / 认证配置 id）；`None` = 内联配置。
    pub resource_id: Option<String>,
    /// 这一层拨往的主机（SSH 服务器 host，或代理 host）。
    pub host: String,
    pub port: u16,
    /// 本地监听端口；`0` = 尚未分配（隧道起来后回填）。
    pub local_port: u16,
}

impl ForwardLayer {
    pub fn ssh(host: impl Into<String>, port: u16) -> Self {
        Self {
            kind: ForwardKind::SshTunnel,
            resource_id: None,
            host: host.into(),
            port,
            local_port: 0,
        }
    }

    pub fn proxy(kind: ForwardKind, host: impl Into<String>, port: u16) -> Self {
        debug_assert!(kind.is_proxy(), "proxy() 只接受代理种类");
        Self {
            kind,
            resource_id: None,
            host: host.into(),
            port,
            local_port: 0,
        }
    }

    pub fn with_resource(mut self, id: impl Into<String>) -> Self {
        self.resource_id = Some(id.into());
        self
    }

    pub fn with_local_port(mut self, port: u16) -> Self {
        self.local_port = port;
        self
    }

    /// 端口是否已分配（隧道建立成功）。
    pub fn is_bound(&self) -> bool {
        self.local_port != 0
    }

    /// 人读标签：`ssh:bastion:22` / `socks_proxy:corp:1080`。不含凭据。
    pub fn label(&self) -> String {
        format!("{}:{}:{}", self.kind.as_str(), self.host, self.port)
    }
}

/// 一层注入：**只描述"握手认谁"**，永远不改 `dial`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectLayer {
    /// 复用既有 `TlsRequest{mode, ssl}`（C1 的 `verify_server_cert` 单一真源）。
    pub tls: TlsRequest,
    /// 隧道/代理改写后，证书该认的名字（`None` = 与 dial 的 host 相同）。
    pub server_name: Option<String>,
}

impl InjectLayer {
    pub fn new(tls: TlsRequest) -> Self {
        Self {
            tls,
            server_name: None,
        }
    }

    pub fn with_server_name(mut self, name: impl Into<String>) -> Self {
        self.server_name = Some(name.into());
        self
    }

    /// 人读标签：`tls:verify-full`（词汇同 `SslMode::as_str`）。
    pub fn label(&self) -> String {
        format!("tls:{}", self.tls.mode.as_str())
    }
}

/// 观察层强度。与 C6 的三开关一一对应，但这里只表达"要不要、到哪一档"。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ObserveMode {
    /// 不观察（默认）。
    #[default]
    Off,
    /// 记录连接级事件（建立 / 断开 / 重连 / 隧道起落）。
    Connection,
    /// 连接级 + SQL 级（含参数脱敏）。
    Full,
}

impl ObserveMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Connection => "connection",
            Self::Full => "full",
        }
    }
}

impl fmt::Display for ObserveMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一层观察：零改动，旁挂计量。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObserveLayer {
    pub mode: ObserveMode,
}

impl ObserveLayer {
    pub fn label(&self) -> String {
        format!("audit:{}", self.mode.as_str())
    }
}

/// 正交层。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layer {
    Forward(ForwardLayer),
    Inject(InjectLayer),
    Observe(ObserveLayer),
}

impl Layer {
    pub fn label(&self) -> String {
        match self {
            Self::Forward(l) => l.label(),
            Self::Inject(l) => l.label(),
            Self::Observe(l) => l.label(),
        }
    }
}

/// 层清单不合法。措辞面向用户（连接详情 / 表单报错直接用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerError {
    /// 已有 SSH 隧道，不能再叠。
    DuplicateSsh,
    /// 已有代理，不能再叠。
    DuplicateProxy,
    /// 已有 TLS 注入，不能再叠。
    DuplicateTls,
    /// 已有观察层，不能再叠。
    DuplicateObserve,
    /// 代理必须挂在隧道**外面**（代理在第 0 层、隧道在其后）。
    ProxyInsideTunnel { proxy: usize, tunnel: usize },
    /// 转发层必须在注入层之前。
    ForwardAfterInject { forward: usize, inject: usize },
    /// 观察层必须最后。
    ObserveNotLast { observe: usize, last: usize },
    /// 主机为空（`via` 会出现 `ssh::22` 这种残废标签）。
    EmptyHost { index: usize },
}

impl fmt::Display for LayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateSsh => f.write_str("只能有一个 SSH 隧道层"),
            Self::DuplicateProxy => f.write_str("只能有一个代理层"),
            Self::DuplicateTls => f.write_str("只能有一个 TLS 注入层"),
            Self::DuplicateObserve => f.write_str("只能有一个观察层"),
            Self::ProxyInsideTunnel { proxy, tunnel } => write!(
                f,
                "代理层（第 {proxy} 层）必须位于 SSH 隧道层（第 {tunnel} 层）之外"
            ),
            Self::ForwardAfterInject { forward, inject } => write!(
                f,
                "转发层（第 {forward} 层）必须在 TLS 注入层（第 {inject} 层）之前"
            ),
            Self::ObserveNotLast { observe, last } => {
                write!(
                    f,
                    "观察层（第 {observe} 层）必须是最后一层（共 {} 层）",
                    last + 1
                )
            }
            Self::EmptyHost { index } => write!(f, "第 {index} 层的目标主机为空"),
        }
    }
}

/// 一个连接的层清单（"能力清单"，不是"档案类型"）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayerPlan {
    layers: Vec<Layer>,
}

impl LayerPlan {
    pub fn empty() -> Self {
        Self::default()
    }

    /// 构造并校验；不合法直接拒绝（不让坏计划流出本模块）。
    pub fn new(layers: Vec<Layer>) -> Result<Self, LayerError> {
        let plan = Self { layers };
        plan.validate()?;
        Ok(plan)
    }

    /// 逐层追加（不校验，供调用方按顺序拼装后再 `validate`）。
    pub fn push(&mut self, layer: Layer) {
        self.layers.push(layer);
    }

    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    pub fn len(&self) -> usize {
        self.layers.len()
    }

    /// 全部转发层（按层序，外→内）。
    pub fn forwards(&self) -> impl Iterator<Item = &ForwardLayer> {
        self.layers.iter().filter_map(|l| match l {
            Layer::Forward(f) => Some(f),
            _ => None,
        })
    }

    /// 唯一 TLS 注入层。
    pub fn tls(&self) -> Option<&InjectLayer> {
        self.layers.iter().find_map(|l| match l {
            Layer::Inject(i) => Some(i),
            _ => None,
        })
    }

    /// 观察档位（缺省 `Off`）。
    pub fn observe(&self) -> ObserveMode {
        self.layers
            .iter()
            .find_map(|l| match l {
                Layer::Observe(o) => Some(o.mode),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// 人读路径：转发层依次排开，再接 TLS（观察层不进 `via`，那是审计的事）。
    pub fn via(&self) -> String {
        let mut parts: Vec<String> = self.forwards().map(|f| f.label()).collect();
        if let Some(tls) = self.tls() {
            parts.push(tls.label());
        }
        parts.join(" → ")
    }

    /// 编排规则（模块头五条），逐条强制。
    pub fn validate(&self) -> Result<(), LayerError> {
        let mut ssh: Option<usize> = None;
        let mut proxy: Option<usize> = None;
        let mut inject: Option<usize> = None;
        let mut observe: Option<usize> = None;
        let mut last_forward: Option<usize> = None;
        let last = self.layers.len().saturating_sub(1);

        for (i, layer) in self.layers.iter().enumerate() {
            match layer {
                Layer::Forward(f) => {
                    if f.host.trim().is_empty() {
                        return Err(LayerError::EmptyHost { index: i });
                    }
                    last_forward = Some(i);
                    match f.kind {
                        ForwardKind::SshTunnel => {
                            if ssh.replace(i).is_some() {
                                return Err(LayerError::DuplicateSsh);
                            }
                        }
                        k if k.is_proxy() && proxy.replace(i).is_some() => {
                            return Err(LayerError::DuplicateProxy);
                        }
                        _ => {}
                    }
                }
                Layer::Inject(_) => {
                    if inject.replace(i).is_some() {
                        return Err(LayerError::DuplicateTls);
                    }
                }
                Layer::Observe(_) => {
                    if observe.replace(i).is_some() {
                        return Err(LayerError::DuplicateObserve);
                    }
                }
            }
        }

        if let (Some(proxy), Some(tunnel)) = (proxy, ssh)
            && proxy > tunnel
        {
            return Err(LayerError::ProxyInsideTunnel { proxy, tunnel });
        }
        if let (Some(forward), Some(inject)) = (last_forward, inject)
            && forward > inject
        {
            return Err(LayerError::ForwardAfterInject { forward, inject });
        }
        if let Some(observe) = observe
            && observe != last
        {
            return Err(LayerError::ObserveNotLast { observe, last });
        }
        Ok(())
    }
}

/// 档案 → 层清单时的失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    /// 档案里有 TLS 跳，但调用方没给已推导的 TLS 意图。
    ///
    /// 这里**拒绝猜** `SslMode`：唯一真源是
    /// `connection_dialog::services::connection_service::tls_request_of`
    /// （网络档案 SSL 跳优先 → 「连接安全」内联覆盖）。在 connection crate 里
    /// 自己推一遍 mode 会立刻和 C1 的"`verify_server_cert` 单一真源"打架。
    MissingTlsIntent { hop: usize },
    /// 层清单本身不合法。
    Layers(LayerError),
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTlsIntent { hop } => write!(
                f,
                "第 {hop} 个 TLS 跳缺少已推导的 TLS 意图（调用方必须传 TlsRequest，不在此猜 SslMode）"
            ),
            Self::Layers(e) => e.fmt(f),
        }
    }
}

impl From<LayerError> for PlanError {
    fn from(e: LayerError) -> Self {
        Self::Layers(e)
    }
}

/// 把档案（互斥 enum / 链）映射成层清单。
///
/// **只搬结构，不搬凭据**：`SshConfig` 的 `auth`、`ProxyConfig` 的 `auth` / `no_proxy`
/// 一律不进入 `ForwardLayer`；`resource_id` 也留空，由调用方按档案 id 补。
///
/// **不推导 TLS 意图**：`Ssl` 跳只表明"这里有 TLS"，`TlsRequest`（mode + 证书路径）
/// 必须由调用方给（见 [`PlanError::MissingTlsIntent`]）。
///
/// 返回前会跑 [`LayerPlan::validate`]：档案里写反了层序（如 `Chain(Ssh, Proxy)`）
/// 会当场被拒，而不是等到拨号时才发现。
pub fn plan_for_method(
    method: &ConnectionMethod,
    tls: Option<&TlsRequest>,
) -> Result<LayerPlan, PlanError> {
    let mut plan = LayerPlan::empty();

    match method {
        ConnectionMethod::Direct => {}
        ConnectionMethod::Ssl(_) => {
            let tls = tls.ok_or(PlanError::MissingTlsIntent { hop: 0 })?;
            plan.push(Layer::Inject(InjectLayer::new(tls.clone())));
        }
        ConnectionMethod::Ssh(cfg) => {
            plan.push(Layer::Forward(ForwardLayer::ssh(&cfg.host, cfg.port)));
        }
        ConnectionMethod::HttpProxy(p) => {
            plan.push(Layer::Forward(ForwardLayer::proxy(
                ForwardKind::HttpProxy,
                &p.host,
                p.port,
            )));
        }
        ConnectionMethod::SocksProxy(p) => {
            plan.push(Layer::Forward(ForwardLayer::proxy(
                ForwardKind::SocksProxy,
                &p.host,
                p.port,
            )));
        }
        ConnectionMethod::Chain(hops) => {
            for (i, hop) in hops.iter().enumerate() {
                match hop {
                    ChainHop::Ssh(cfg) => {
                        plan.push(Layer::Forward(ForwardLayer::ssh(&cfg.host, cfg.port)));
                    }
                    ChainHop::HttpProxy(p) => {
                        plan.push(Layer::Forward(ForwardLayer::proxy(
                            ForwardKind::HttpProxy,
                            &p.host,
                            p.port,
                        )));
                    }
                    ChainHop::SocksProxy(p) => {
                        plan.push(Layer::Forward(ForwardLayer::proxy(
                            ForwardKind::SocksProxy,
                            &p.host,
                            p.port,
                        )));
                    }
                    ChainHop::Ssl(_) => {
                        let tls = tls.ok_or(PlanError::MissingTlsIntent { hop: i })?;
                        plan.push(Layer::Inject(InjectLayer::new(tls.clone())));
                    }
                }
            }
        }
    }

    plan.validate()?;
    Ok(plan)
}

/// 宽版：只做**路径描述**时用（`Endpoint::via()`），缺 TLS 意图就省略 `Inject` 层，
/// 绝不失败、也绝不猜 `SslMode`。
///
/// 与 [`plan_for_method`] 的分工：
/// - 建连前置校验（"带上 TLS 意图才能过"）→ 严格版；
/// - 已经有连接、只想报"怎么到"的展示 / 审计 → 宽版。
///
/// 档案层序写错（如 `Chain(Ssh, Proxy)`）时，宽版**保留原始顺序**照实描述，
/// 不静默修正——描述失真比描述为空更危险。
pub fn plan_for_method_lenient(method: &ConnectionMethod, tls: Option<&TlsRequest>) -> LayerPlan {
    match plan_for_method(method, tls) {
        Ok(plan) => plan,
        Err(_) => {
            let mut plan = LayerPlan::empty();
            push_forwards_only(&mut plan, method);
            plan
        }
    }
}

/// 只搬转发层（不带 TLS、不校验层序）。
fn push_forwards_only(plan: &mut LayerPlan, method: &ConnectionMethod) {
    match method {
        ConnectionMethod::Direct | ConnectionMethod::Ssl(_) => {}
        ConnectionMethod::Ssh(cfg) => {
            plan.push(Layer::Forward(ForwardLayer::ssh(&cfg.host, cfg.port)));
        }
        ConnectionMethod::HttpProxy(p) => {
            plan.push(Layer::Forward(ForwardLayer::proxy(
                ForwardKind::HttpProxy,
                &p.host,
                p.port,
            )));
        }
        ConnectionMethod::SocksProxy(p) => {
            plan.push(Layer::Forward(ForwardLayer::proxy(
                ForwardKind::SocksProxy,
                &p.host,
                p.port,
            )));
        }
        ConnectionMethod::Chain(hops) => {
            for hop in hops {
                match hop {
                    ChainHop::Ssh(cfg) => {
                        plan.push(Layer::Forward(ForwardLayer::ssh(&cfg.host, cfg.port)));
                    }
                    ChainHop::HttpProxy(p) => {
                        plan.push(Layer::Forward(ForwardLayer::proxy(
                            ForwardKind::HttpProxy,
                            &p.host,
                            p.port,
                        )));
                    }
                    ChainHop::SocksProxy(p) => {
                        plan.push(Layer::Forward(ForwardLayer::proxy(
                            ForwardKind::SocksProxy,
                            &p.host,
                            p.port,
                        )));
                    }
                    ChainHop::Ssl(_) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SslConfig;
    use crate::url_params::SslMode;

    fn tls(mode: SslMode) -> TlsRequest {
        TlsRequest::new(mode, SslConfig::default())
    }

    fn ssh() -> Layer {
        Layer::Forward(ForwardLayer::ssh("bastion", 22).with_resource("P_bastion"))
    }

    fn socks() -> Layer {
        Layer::Forward(ForwardLayer::proxy(ForwardKind::SocksProxy, "corp", 1080))
    }

    fn inject() -> Layer {
        Layer::Inject(InjectLayer::new(tls(SslMode::VerifyFull)).with_server_name("db.prod"))
    }

    fn observe() -> Layer {
        Layer::Observe(ObserveLayer {
            mode: ObserveMode::Full,
        })
    }

    #[test]
    fn three_layer_kinds_are_independent() {
        // 只转发：via 只有转发段。
        let p = LayerPlan::new(vec![ssh()]).unwrap();
        assert_eq!(p.via(), "ssh:bastion:22");
        assert!(p.tls().is_none());
        assert_eq!(p.observe(), ObserveMode::Off);

        // 只注入：via 只有 TLS 段。
        let p = LayerPlan::new(vec![inject()]).unwrap();
        assert_eq!(p.via(), "tls:verify-full");
        assert_eq!(p.forwards().count(), 0);

        // 只观察：via 为空，档位可见。
        let p = LayerPlan::new(vec![observe()]).unwrap();
        assert_eq!(p.via(), "");
        assert_eq!(p.observe(), ObserveMode::Full);
    }

    #[test]
    fn proxy_outside_tunnel_is_the_only_accepted_order() {
        let ok = LayerPlan::new(vec![socks(), ssh()]);
        assert!(ok.is_ok());
        assert_eq!(ok.unwrap().via(), "socks_proxy:corp:1080 → ssh:bastion:22");

        let bad = LayerPlan::new(vec![ssh(), socks()]).unwrap_err();
        assert_eq!(
            bad,
            LayerError::ProxyInsideTunnel {
                proxy: 1,
                tunnel: 0
            }
        );
    }

    #[test]
    fn all_three_layers_stack_at_once() {
        let p = LayerPlan::new(vec![socks(), ssh(), inject(), observe()]).unwrap();
        assert_eq!(
            p.via(),
            "socks_proxy:corp:1080 → ssh:bastion:22 → tls:verify-full"
        );
        assert_eq!(p.observe(), ObserveMode::Full);
        assert_eq!(p.tls().unwrap().server_name.as_deref(), Some("db.prod"));
    }

    #[test]
    fn duplicates_are_rejected_per_kind() {
        assert_eq!(
            LayerPlan::new(vec![ssh(), ssh()]).unwrap_err(),
            LayerError::DuplicateSsh
        );
        assert_eq!(
            LayerPlan::new(vec![socks(), socks()]).unwrap_err(),
            LayerError::DuplicateProxy
        );
        assert_eq!(
            LayerPlan::new(vec![inject(), inject()]).unwrap_err(),
            LayerError::DuplicateTls
        );
        assert_eq!(
            LayerPlan::new(vec![observe(), observe()]).unwrap_err(),
            LayerError::DuplicateObserve
        );
    }

    #[test]
    fn forward_must_come_before_inject() {
        let bad = LayerPlan::new(vec![inject(), ssh()]).unwrap_err();
        assert_eq!(
            bad,
            LayerError::ForwardAfterInject {
                forward: 1,
                inject: 0
            }
        );
    }

    #[test]
    fn observe_must_be_last() {
        let bad = LayerPlan::new(vec![observe(), ssh()]).unwrap_err();
        assert_eq!(
            bad,
            LayerError::ObserveNotLast {
                observe: 0,
                last: 1
            }
        );
    }

    #[test]
    fn empty_host_is_rejected_before_it_reaches_via() {
        let bad = LayerPlan::new(vec![Layer::Forward(ForwardLayer::ssh("  ", 22))]).unwrap_err();
        assert_eq!(bad, LayerError::EmptyHost { index: 0 });
    }

    #[test]
    fn labels_never_carry_credentials() {
        // 带 resource_id 的层，label 里只有 kind/host/port —— 凭据是引用，不在这一层。
        let f = ForwardLayer::ssh("bastion", 22).with_resource("kss://auth/a1/password");
        assert_eq!(f.label(), "ssh:bastion:22");
        assert!(!f.label().contains("kss://"));
    }

    #[test]
    fn error_messages_are_user_facing() {
        assert_eq!(
            LayerError::ProxyInsideTunnel {
                proxy: 1,
                tunnel: 0
            }
            .to_string(),
            "代理层（第 1 层）必须位于 SSH 隧道层（第 0 层）之外"
        );
        assert_eq!(
            LayerError::DuplicateSsh.to_string(),
            "只能有一个 SSH 隧道层"
        );
    }

    #[test]
    fn push_then_validate_matches_new() {
        let mut p = LayerPlan::empty();
        p.push(ssh());
        p.push(inject());
        assert!(p.validate().is_ok());
        assert_eq!(p.len(), 2);
        assert_eq!(p.via(), "ssh:bastion:22 → tls:verify-full");
    }

    // ---- C5b：档案 → 层清单 ----

    fn ssh_cfg(host: &str, port: u16) -> crate::config::SshConfig {
        crate::config::SshConfig {
            host: host.into(),
            port,
            username: "tester".into(),
            auth: crate::config::SshAuth::Password {
                password: "secret".into(),
            },
            remote_host: "10.0.0.5".into(),
            remote_port: 5432,
            local_port: 0,
            timeout_secs: 10,
            host_key_check: crate::known_hosts::HostKeyCheck::Tofu,
        }
    }

    fn proxy_cfg(host: &str, port: u16) -> crate::config::ProxyConfig {
        crate::config::ProxyConfig {
            host: host.into(),
            port,
            auth: Some(crate::config::ProxyAuth {
                username: "u".into(),
                password: "p".into(),
            }),
            no_proxy: vec!["localhost".into()],
            timeout_secs: 10,
        }
    }

    #[test]
    fn direct_maps_to_an_empty_plan() {
        let plan = plan_for_method(&ConnectionMethod::Direct, None).unwrap();
        assert!(plan.is_empty());
        assert_eq!(plan.via(), "");
        assert_eq!(plan.observe(), ObserveMode::Off);
    }

    #[test]
    fn ssh_moves_host_and_port_only_never_credentials() {
        let plan = plan_for_method(&ConnectionMethod::Ssh(ssh_cfg("bastion", 2222)), None).unwrap();
        assert_eq!(plan.via(), "ssh:bastion:2222");
        let f = plan.forwards().next().unwrap();
        assert_eq!(f.host, "bastion");
        assert_eq!(f.port, 2222);
        assert!(f.resource_id.is_none());
        // 见证：档案里的 password / remote_host 一个都没进层清单。
        let dbg = format!("{f:?}");
        assert!(
            !dbg.contains("secret") && !dbg.contains("10.0.0.5"),
            "{dbg}"
        );
    }

    #[test]
    fn proxy_kinds_keep_their_kind() {
        let http =
            plan_for_method(&ConnectionMethod::HttpProxy(proxy_cfg("gw", 8080)), None).unwrap();
        assert_eq!(http.via(), "http_proxy:gw:8080");

        let socks =
            plan_for_method(&ConnectionMethod::SocksProxy(proxy_cfg("corp", 1080)), None).unwrap();
        assert_eq!(socks.via(), "socks_proxy:corp:1080");
    }

    #[test]
    fn chain_follows_hop_order_when_it_is_legal() {
        let hops = vec![
            ChainHop::SocksProxy(proxy_cfg("corp", 1080)),
            ChainHop::Ssh(ssh_cfg("bastion", 22)),
            ChainHop::Ssl(SslConfig::default()),
        ];
        let plan = plan_for_method(
            &ConnectionMethod::Chain(hops),
            Some(&tls(SslMode::VerifyFull)),
        )
        .unwrap();
        assert_eq!(
            plan.via(),
            "socks_proxy:corp:1080 → ssh:bastion:22 → tls:verify-full"
        );
    }

    #[test]
    fn chain_with_tunnel_outside_proxy_is_rejected_up_front() {
        let hops = vec![
            ChainHop::Ssh(ssh_cfg("bastion", 22)),
            ChainHop::SocksProxy(proxy_cfg("corp", 1080)),
        ];
        let err = plan_for_method(&ConnectionMethod::Chain(hops), None).unwrap_err();
        assert_eq!(
            err,
            PlanError::Layers(LayerError::ProxyInsideTunnel {
                proxy: 1,
                tunnel: 0
            })
        );
    }

    #[test]
    fn tls_intent_is_never_guessed() {
        let err = plan_for_method(&ConnectionMethod::Ssl(SslConfig::default()), None).unwrap_err();
        assert_eq!(err, PlanError::MissingTlsIntent { hop: 0 });

        let hops = vec![
            ChainHop::Ssh(ssh_cfg("bastion", 22)),
            ChainHop::Ssl(SslConfig::default()),
        ];
        let err = plan_for_method(&ConnectionMethod::Chain(hops), None).unwrap_err();
        assert_eq!(err, PlanError::MissingTlsIntent { hop: 1 });
    }

    #[test]
    fn two_tls_hops_are_rejected_by_validate() {
        let hops = vec![
            ChainHop::Ssl(SslConfig::default()),
            ChainHop::Ssl(SslConfig::default()),
        ];
        let err = plan_for_method(
            &ConnectionMethod::Chain(hops),
            Some(&tls(SslMode::VerifyFull)),
        )
        .unwrap_err();
        assert_eq!(err, PlanError::Layers(LayerError::DuplicateTls));
    }

    #[test]
    fn plan_error_messages_say_what_to_pass() {
        assert_eq!(
            PlanError::MissingTlsIntent { hop: 1 }.to_string(),
            "第 1 个 TLS 跳缺少已推导的 TLS 意图（调用方必须传 TlsRequest，不在此猜 SslMode）"
        );
    }

    // ---- C5c：宽版（路径描述用） ----

    #[test]
    fn lenient_keeps_forwards_when_tls_intent_is_missing() {
        let hops = vec![
            ChainHop::SocksProxy(proxy_cfg("corp", 1080)),
            ChainHop::Ssh(ssh_cfg("bastion", 22)),
            ChainHop::Ssl(SslConfig::default()),
        ];
        let plan = plan_for_method_lenient(&ConnectionMethod::Chain(hops), None);
        assert_eq!(plan.via(), "socks_proxy:corp:1080 → ssh:bastion:22");
        assert!(plan.tls().is_none());
    }

    #[test]
    fn lenient_ssl_only_method_describes_nothing_instead_of_guessing() {
        let plan = plan_for_method_lenient(&ConnectionMethod::Ssl(SslConfig::default()), None);
        assert!(plan.is_empty());
        assert_eq!(plan.via(), "");
    }

    #[test]
    fn lenient_reports_the_bad_order_instead_of_fixing_it() {
        // 档案写反了：宽版照实描述 ssh → proxy，不重排、不丢层。
        let hops = vec![
            ChainHop::Ssh(ssh_cfg("bastion", 22)),
            ChainHop::SocksProxy(proxy_cfg("corp", 1080)),
        ];
        let plan = plan_for_method_lenient(&ConnectionMethod::Chain(hops), None);
        assert_eq!(plan.via(), "ssh:bastion:22 → socks_proxy:corp:1080");
    }

    #[test]
    fn lenient_still_lists_tls_when_intent_is_given() {
        let hops = vec![
            ChainHop::Ssh(ssh_cfg("bastion", 22)),
            ChainHop::Ssl(SslConfig::default()),
        ];
        let plan = plan_for_method_lenient(
            &ConnectionMethod::Chain(hops),
            Some(&tls(SslMode::VerifyFull)),
        );
        assert_eq!(plan.via(), "ssh:bastion:22 → tls:verify-full");
    }
}
