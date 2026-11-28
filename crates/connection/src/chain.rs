//! 协议链执行与隧道生命周期（C3 第三批收敛：自 workbench `connection_service` 下沉）。
//!
//! 遍历协议链（SSH / HTTP 代理 / SOCKS 代理 / SSL 跳），建立本地端口转发、
//! 改写连接 URL 并注入 SSL 参数；隧道守卫由 [`TunnelRegistry`] 按连接 ID 持有，
//! 断开连接时统一释放（drop 守卫即关闭隧道与后台任务）。
//!
//! 依赖仅 `connection` 自身（config / connector / url_params）与 `shared`；
//! 网络配置读取（network_store 等，依赖 engine）留在调用方（workbench）。

use std::collections::HashMap;
use std::sync::Arc;

use shared::error::{ConnectionError, CoreError};

use crate::config::{
    ChainHop, ConnectionConfig, ConnectionMethod, Endpoint, ProxyConfig, SshConfig, SslConfig,
};
use crate::connector::{self, TunnelGuard};
use crate::url_params;

/// 一条隧道（一个本地监听端口）的租约。
///
/// S2 阶段只做结构定形：每条连接持有自己的一组 `TunnelLease`，`Arc` 引用数恒为 1，
/// 行为与直接持有 `TunnelGuard` 完全一致。S3 起才会出现引用数 > 1（多条连接共享同一条
/// 会话与同一个转发）。
///
/// 关键语义：**最后一个 `TunnelLease` 被 drop 时，里面的 `TunnelGuard` 才被 drop**
/// （`TunnelGuard::drop` 的关闭语义不变，`connector/mod.rs:71-82`）。所以"共享"不需要
/// 改守卫，只需要让 `Arc` 多几个持有者。
pub struct TunnelLease {
    inner: Arc<TunnelLeaseInner>,
}

struct TunnelLeaseInner {
    port: u16,
    label: String,
    /// 放在 Arc 内部：只有全部租约引用都消失，才真正关闭本地端口与后台任务。
    _guard: TunnelGuard,
}

impl Clone for TunnelLease {
    /// 克隆租约 = 多一个持有者（`Arc` 引用数 +1），不会新建隧道。
    ///
    /// S3 的会话共享就是靠这个形态：多条连接持同一批 `TunnelLease` 克隆。
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl TunnelLease {
    pub fn new(guard: TunnelGuard) -> Self {
        Self {
            inner: Arc::new(TunnelLeaseInner {
                port: guard.port(),
                label: guard.label().to_string(),
                _guard: guard,
            }),
        }
    }

    pub fn port(&self) -> u16 {
        self.inner.port
    }

    pub fn label(&self) -> &str {
        &self.inner.label
    }

    /// 两个租约是否指向同一条隧道（同一个 `Arc`）。
    ///
    /// S3 的共享测试靠它断言「两条连接拿到的是同一个本地端口」，而不是各建一条。
    #[allow(dead_code)] // S3 起由共享池与测试共用
    pub fn is_same_tunnel(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// 当前这条隧道的租约引用数（S2 恒为 1）。
    #[allow(dead_code)] // S2 仅测试断言，S3 起用于回收判据
    pub fn ref_count(&self) -> usize {
        Arc::strong_count(&self.inner)
    }
}

/// 隧道注册表：按连接 ID 持有隧道守卫（克隆共享同一张表）。
///
/// 生命周期约定：`connect` 成功后 `insert`；`close_connection` 时 `take` 并 drop；
/// `close_all` 时 `clear`。守卫 drop 会发送关闭信号并取消后台 accept 循环。
#[derive(Clone, Default)]
pub struct TunnelRegistry {
    tunnels: Arc<tokio::sync::Mutex<HashMap<String, Vec<TunnelLease>>>>,
}


impl TunnelRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一条连接的隧道租约（覆盖旧值并释放旧隧道）。
    pub async fn insert(&self, conn_id: &str, leases: Vec<TunnelLease>) {
        let mut map = self.tunnels.lock().await;
        if let Some(old) = map.insert(conn_id.to_string(), leases) {
            tracing::warn!(
                conn_id,
                count = old.len(),
                "替换既有隧道租约（旧隧道将关闭）"
            );
            drop(old);
        }
    }

    /// 取出该连接的隧道租约（调用方 drop 即释放；共享时只减少引用数）。
    pub async fn take(&self, conn_id: &str) -> Vec<TunnelLease> {
        self.tunnels
            .lock()
            .await
            .remove(conn_id)
            .unwrap_or_default()
    }

    /// 该连接已登记的隧道数量。
    pub async fn count(&self, conn_id: &str) -> usize {
        self.tunnels
            .lock()
            .await
            .get(conn_id)
            .map(Vec::len)
            .unwrap_or(0)
    }

    /// 清空全部隧道（关闭所有隧道与后台任务）。
    pub async fn clear(&self) {
        self.tunnels.lock().await.clear();
    }

    /// 是否与另一注册表共用同一张隧道表。
    ///
    /// 生产路径必须共用（否则「建隧道的实例」与「释放隧道的实例」不是一个，
    /// 隧道会随建设它 的临时实例释放）；测试可用它断言隔离。
    pub fn shares_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.tunnels, &other.tunnels)
    }
}

/// 应用单跳网络方式，返回（改写后的 URL, 隧道守卫）。
///
/// - `None` / `Direct`：原样返回；
/// - `Chain`：交由 [`process_chain`] 迭代处理；
/// - `Ssh`：建立本地端口转发并改写 URL；
/// - `Ssl`：仅注入 SSL 参数（按驱动分派写法）；
/// - `HttpProxy` / `SocksProxy`：无代理隧道 + URL 改写；命中 `no_proxy` 时跳过。
///
/// `driver` 是**驱动 id**（`drivers.id`，如 `mysql_native`）——SSL 参数由具体客户端库解析，
/// 同族两个实现的词汇不同（见 [`url_params::append_ssl_params`]）。
pub async fn apply_network_method(
    url: &str,
    method: &Option<ConnectionMethod>,
    conn_id: &str,
    driver: &str,
) -> Result<(String, Vec<TunnelLease>), CoreError> {
    match method {
        None | Some(ConnectionMethod::Direct) => Ok((url.to_string(), vec![])),
        Some(ConnectionMethod::Chain(hops)) => process_chain(url, hops, conn_id, driver).await,
        Some(ConnectionMethod::Ssh(ssh_config)) => {
            let guard = create_ssh_tunnel_port(ssh_config, None).await?;
            let local_port = guard.port();
            let rewritten = url_params::rewrite_url_host_port(url, "127.0.0.1", local_port)?;
            tracing::info!(
                conn_id = %conn_id,
                original = %crate::url::mask_password_in_url(url),
                tunnel = %rewritten,
                "SSH 隧道已建立，URL 已改写为本地端口"
            );
            Ok((rewritten, vec![TunnelLease::new(guard)]))
        }
        Some(ConnectionMethod::Ssl(ssl_config)) => {
            // SSL 参数经 URL query 传递；写法按驱动分派（sqlx / mysql_async / tokio-postgres 各不相同）
            let mode = url_params::SslMode::from_ssl_config(ssl_config);
            let url_with_ssl = url_params::append_ssl_params(url, driver, mode, ssl_config)?;
            Ok((url_with_ssl, vec![]))
        }
        Some(ConnectionMethod::HttpProxy(_) | ConnectionMethod::SocksProxy(_)) => {
            let (target_host, target_port) = url_params::parse_host_port_from_url(url)?;
            let proxy_config = match method {
                Some(ConnectionMethod::HttpProxy(c)) => c,
                Some(ConnectionMethod::SocksProxy(c)) => c,
                _ => unreachable!(),
            };
            let is_socks = matches!(method, Some(ConnectionMethod::SocksProxy(_)));

            if url_params::matches_no_proxy(&target_host, &proxy_config.no_proxy) {
                tracing::info!(
                    conn_id = %conn_id,
                    host = %target_host,
                    rules = ?proxy_config.no_proxy,
                    "目标主机匹配 no_proxy 规则，跳过代理"
                );
                return Ok((url.to_string(), vec![]));
            }

            let guard = create_proxy_tunnel_port(
                proxy_config,
                &target_host,
                target_port,
                is_socks,
                None,
                None,
            )
            .await?;
            let local_port = guard.port();

            let rewritten = url_params::rewrite_url_host_port(url, "127.0.0.1", local_port)?;
            tracing::info!(
                conn_id = %conn_id,
                original = %crate::url::mask_password_in_url(url),
                proxy = %rewritten,
                "代理隧道已建立，URL 已改写为本地端口"
            );
            Ok((rewritten, vec![TunnelLease::new(guard)]))
        }
    }
}

/// [`apply_network_method`] 的 `Endpoint` 版本：把「拨到哪」与「证书该认谁」分开带出去。
///
/// 加入这一层的原因：隧道把 URL 的 host 改写成 `127.0.0.1`，而 TLS 校验域名用的
/// 恰恰是 URL 的 host（详见 [`crate::config::Endpoint`] 的说明）。只返回改写后的
/// 字符串，调用方就永远拿不到原始 host，`verify-full` 在隧道下必然失败。
///
/// 行为上与 [`apply_network_method`] **完全一致**（内部就是调它）：
/// - `Direct` / 无改写 → `server_name = None`（行为等于旧路径）；
/// - SSH / 代理改写 → `server_name = 原始 host`；
/// - 只注入 SSL 参数（URL host 不变）→ `server_name = None`。
pub async fn apply_network_method_endpoint(
    url: &str,
    method: &Option<ConnectionMethod>,
    conn_id: &str,
    driver: &str,
) -> Result<(Endpoint, Vec<TunnelLease>), CoreError> {
    let (dial, guards) = apply_network_method(url, method, conn_id, driver).await?;
    Ok((Endpoint::rewritten(url, &dial), guards))
}

/// 处理协议链路（外层 → 内层迭代）。
///
/// 每跳建立本地端口转发，将目标地址作为下一跳的连接入口：
/// - Proxy 跳的目标 = 下一跳的 host:port
/// - SSH 跳的 connect_to = 上一跳的 localhost 端口
/// - SSL 跳按驱动分派注入 URL 参数
///
/// `driver` 是驱动 id（供 SSL 参数写法分派）。
pub async fn process_chain(
    url: &str,
    hops: &[ChainHop],
    conn_id: &str,
    driver: &str,
) -> Result<(String, Vec<TunnelLease>), CoreError> {
    let (final_db_host, final_db_port) = url_params::parse_host_port_from_url(url)?;
    let mut tunnel_port: Option<u16> = None;
    let mut guards: Vec<TunnelLease> = Vec::new();

    for (i, hop) in hops.iter().enumerate() {
        let next_hop = hops.get(i + 1);

        match hop {
            ChainHop::Ssh(ssh_config) => {
                let connect_override = tunnel_port.map(|p| ("127.0.0.1".to_string(), p));
                let guard = create_ssh_tunnel_port(ssh_config, connect_override).await?;
                let lp = guard.port();
                tunnel_port = Some(lp);
                tracing::info!(
                    conn_id = %conn_id,
                    hop = i,
                    port = lp,
                    "SSH 隧道跳已建立"
                );
                guards.push(TunnelLease::new(guard));
            }
            ChainHop::HttpProxy(proxy) | ChainHop::SocksProxy(proxy) => {
                let (target_host, target_port) = if let Some(next) = next_hop {
                    match next {
                        ChainHop::Ssh(s) => (s.host.clone(), s.port),
                        ChainHop::HttpProxy(p) | ChainHop::SocksProxy(p) => {
                            (p.host.clone(), p.port)
                        }
                        ChainHop::Ssl(_) => (final_db_host.clone(), final_db_port),
                    }
                } else {
                    (final_db_host.clone(), final_db_port)
                };
                let is_socks = matches!(hop, ChainHop::SocksProxy(_));
                let connect_override = tunnel_port.map(|p| ("127.0.0.1".to_string(), p));

                if url_params::matches_no_proxy(&target_host, &proxy.no_proxy) {
                    tracing::info!(
                        conn_id = %conn_id,
                        hop = i,
                        host = %target_host,
                        rules = ?proxy.no_proxy,
                        "链路中目标主机匹配 no_proxy 规则，跳过此代理跳"
                    );
                    continue;
                }

                let wrap_ssl = match next_hop {
                    Some(ChainHop::Ssl(ssl_cfg)) => Some(ssl_cfg.clone()),
                    _ => None,
                };
                let guard = create_proxy_tunnel_port(
                    proxy,
                    &target_host,
                    target_port,
                    is_socks,
                    connect_override,
                    wrap_ssl,
                )
                .await?;
                let lp = guard.port();
                tunnel_port = Some(lp);
                guards.push(TunnelLease::new(guard));
                tracing::info!(
                    conn_id = %conn_id,
                    hop = i,
                    port = lp,
                    target = %format!("{}:{}", target_host, target_port),
                    "代理跳已建立"
                );
            }
            ChainHop::Ssl(_) => {
                tracing::info!(
                    conn_id = %conn_id,
                    hop = i,
                    "SSL 跳（由 sqlx 原生处理）"
                );
            }
        }
    }

    match tunnel_port {
        Some(port) => {
            let rewritten = url_params::rewrite_url_host_port(url, "127.0.0.1", port)?;
            tracing::info!(
                conn_id = %conn_id,
                original = %crate::url::mask_password_in_url(url),
                tunnel = %rewritten,
                hops = hops.len(),
                "协议链已建立"
            );
            let url_with_ssl = url_params::inject_chain_ssl_params(&rewritten, hops, driver)?;
            Ok((url_with_ssl, guards))
        }
        None => {
            let url_with_ssl = url_params::inject_chain_ssl_params(url, hops, driver)?;
            Ok((url_with_ssl, guards))
        }
    }
}

/// 创建 SSH 隧道端口转发，返回隧道生命周期守卫。
///
/// `connect_override`：链式跳转时覆盖 SSH 连接目标（经由上一跳的 localhost 端口间接连接）。
async fn create_ssh_tunnel_port(
    ssh_config: &SshConfig,
    connect_override: Option<(String, u16)>,
) -> Result<TunnelGuard, CoreError> {
    let effective_config = if let Some((ref host, port)) = connect_override {
        let mut modified = ssh_config.clone();
        modified.host = host.clone();
        modified.port = port;
        modified
    } else {
        ssh_config.clone()
    };

    let dummy_config = ConnectionConfig::direct("127.0.0.1", 0);

    connector::establish_ssh_tunnel(&dummy_config, &effective_config).await
}

/// 创建代理隧道端口转发，返回隧道生命周期守卫。
///
/// 建立本地端口转发：绑定本地端口 → accept 循环 → 每个连接的桥接通过代理到目标。
///
/// `connect_override`：链式跳转时覆盖代理连接目标（经由上一跳的 localhost 端口间接连接代理服务器）；
/// `wrap_ssl`：代理 CONNECT 成功后对连接进行 TLS 封装（Proxy → SSL 嵌套）。
async fn create_proxy_tunnel_port(
    proxy_config: &ProxyConfig,
    target_host: &str,
    target_port: u16,
    is_socks: bool,
    connect_override: Option<(String, u16)>,
    wrap_ssl: Option<SslConfig>,
) -> Result<TunnelGuard, CoreError> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| {
            CoreError::connection(ConnectionError::Network {
                conn_id: format!("{}:{}", target_host, target_port),
                reason: format!("绑定代理转发本地端口失败: {}", e),
            })
        })?;

    let local_port = listener
        .local_addr()
        .map_err(|e| {
            CoreError::connection(ConnectionError::Network {
                conn_id: format!("{}:{}", target_host, target_port),
                reason: format!("获取代理转发本地端口失败: {}", e),
            })
        })?
        .port();

    let pc = proxy_config.clone();
    let effective_pc = if let Some((ref host, port)) = connect_override {
        let mut modified = pc.clone();
        modified.host = host.clone();
        modified.port = port;
        modified
    } else {
        pc.clone()
    };
    let th = target_host.to_string();
    let ssl_config = wrap_ssl.clone();
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();

    let task = tokio::spawn(async move {
        tracing::info!(
            target: "proxy_tunnel",
            target = %format!("{}:{}", th, target_port),
            local_port,
            is_socks,
            has_tls = ssl_config.is_some(),
            "代理隧道后台任务启动 (accept 循环)"
        );
        let th_outer = th.clone();
        loop {
            tokio::select! {
                result = listener.accept() => {
                    match result {
                        Ok((local_stream, _)) => {
                            let th2 = th_outer.clone();
                            let dummy = ConnectionConfig::direct(&th2, target_port);
                            let epc = effective_pc.clone();
                            let ssl = ssl_config.clone();
                            tokio::spawn(async move {
                                let tunneled = if is_socks {
                                    connector::establish_socks_proxy(&dummy, &epc).await
                                } else {
                                    connector::establish_http_proxy(&dummy, &epc).await
                                };
                                match tunneled {
                                    Ok(proxy_stream) => {
                                        if let Some(ref ssl_cfg) = ssl {
                                            match connector::wrap_tls_stream(
                                                proxy_stream,
                                                ssl_cfg,
                                                &th2,
                                            )
                                            .await
                                            {
                                                Ok(tls_stream) => {
                                                    let (mut lr, mut lw) =
                                                        tokio::io::split(local_stream);
                                                    let (mut pr, mut pw) =
                                                        tokio::io::split(tls_stream);
                                                    let _ = tokio::join!(
                                                        tokio::io::copy(&mut lr, &mut pw),
                                                        tokio::io::copy(&mut pr, &mut lw),
                                                    );
                                                    tracing::debug!(target: "proxy_tunnel", "TLS 加密代理桥接结束");
                                                }
                                                Err(e) => {
                                                    tracing::warn!(target: "proxy_tunnel", host = %th2, "TLS 封装失败: {}", e);
                                                }
                                            }
                                        } else {
                                            let (mut lr, mut lw) =
                                                tokio::io::split(local_stream);
                                            let (mut pr, mut pw) =
                                                tokio::io::split(proxy_stream);
                                            let _ = tokio::join!(
                                                tokio::io::copy(&mut lr, &mut pw),
                                                tokio::io::copy(&mut pr, &mut lw),
                                            );
                                            tracing::debug!(target: "proxy_tunnel", "代理桥接结束");
                                        }
                                    }
                                    Err(e) => {
                                        tracing::warn!(target: "proxy_tunnel", host = %th2, port = %target_port, "代理隧道连接失败: {}", e);
                                    }
                                }
                            });
                        }
                        Err(e) => {
                            tracing::warn!(target: "proxy_tunnel", "接受本地代理连接失败: {}", e);
                            break;
                        }
                    }
                }
                _ = &mut shutdown_rx => {
                    tracing::info!(target: "proxy_tunnel", local_port, "代理隧道收到关闭信号，退出 accept 循环");
                    break;
                }
            }
        }
        drop(listener);
        drop(effective_pc);
        tracing::info!(target: "proxy_tunnel", local_port, "代理隧道后台任务已退出");
    });

    tracing::info!(
        target: "proxy_tunnel",
        target = %format!("{}:{}", target_host, target_port),
        local_port,
        is_socks,
        "代理隧道已建立"
    );

    Ok(TunnelGuard::new(
        local_port,
        shutdown_tx,
        task,
        format!("proxy:{}", target_host),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TlsVersion;

    fn dummy_guard(label: &str) -> TunnelGuard {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let _ = rx.await;
        });
        TunnelGuard::new(0, tx, task, label.to_string())
    }

    /// 测试用租约：S2 阶段每条连接一份，引用数恒为 1。
    fn dummy_lease(label: &str) -> TunnelLease {
        TunnelLease::new(dummy_guard(label))
    }

    #[tokio::test]
    async fn tunnel_registry_lifecycle() {
        let registry = TunnelRegistry::new();
        registry
            .insert("G_conn_a", vec![dummy_lease("a1"), dummy_lease("a2")])
            .await;
        assert_eq!(registry.count("G_conn_a").await, 2);

        // 覆盖：旧租约被替换（drop 后关闭），数量取新值
        registry.insert("G_conn_a", vec![dummy_lease("a3")]).await;
        assert_eq!(registry.count("G_conn_a").await, 1);

        let taken = registry.take("G_conn_a").await;
        assert_eq!(taken.len(), 1, "take 应取出全部租约");
        assert_eq!(registry.count("G_conn_a").await, 0);

        registry.insert("G_conn_b", vec![dummy_lease("b1")]).await;
        registry.clear().await;
        assert_eq!(registry.count("G_conn_b").await, 0);
    }

    /// S2 的核心不变量：一条连接一份租约，引用数恒为 1（还没开共享）。
    #[tokio::test]
    async fn a_lease_owned_by_one_connection_is_not_shared_in_s2() {
        let registry = TunnelRegistry::new();
        registry
            .insert("G_conn_a", vec![dummy_lease("a1")])
            .await;
        let taken = registry.take("G_conn_a").await;
        assert_eq!(taken.len(), 1);
        assert_eq!(
            taken[0].ref_count(),
            1,
            "S2 不许出现共享：take 出来后只剩一个持有者"
        );

        // 同一个 label 的两条租约在 S2 是两条独立隧道，不能是同一个 Arc。
        let a = dummy_lease("same");
        let b = dummy_lease("same");
        assert!(
            !a.is_same_tunnel(&b),
            "S2 里同 label 必须是各自独立的隧道（S3 才谈复用）"
        );
    }

    /// 租约被 clone（S3 的共享形态）时，只有最后一个引用 drop 才关隧道。
    #[tokio::test]
    async fn dropping_the_last_lease_closes_the_tunnel() {
        let lease = dummy_lease("shared");
        let second = lease.clone();
        assert_eq!(lease.ref_count(), 2);
        assert!(lease.is_same_tunnel(&second));

        let port = lease.port();
        assert_eq!(port, second.port());
        drop(second);
        assert_eq!(lease.ref_count(), 1, "还有一个持有者，隧道不该关");

        // 最后一个引用 drop 时，内部 TunnelGuard 的 Drop 才发出关闭信号。
        // 这里只断言引用计数归零路径可达（关闭信号本身由 connector 的测试覆盖）。
        drop(lease);
    }

    #[tokio::test]
    async fn apply_direct_keeps_url() {
        let (url, guards) =
            apply_network_method("postgres://u:p@h:5432/db", &None, "G_conn_a", "postgres")
                .await
                .expect("direct");
        assert_eq!(url, "postgres://u:p@h:5432/db");
        assert!(guards.is_empty());

        let (url, _) = apply_network_method(
            "postgres://h/db",
            &Some(ConnectionMethod::Direct),
            "G_conn_a",
            "postgres",
        )
        .await
        .expect("direct");
        assert_eq!(url, "postgres://h/db");
    }

    #[tokio::test]
    async fn endpoint_of_a_direct_connection_has_no_server_name_override() {
        let (ep, guards) = apply_network_method_endpoint(
            "postgres://u:p@db.prod.example.com:5432/app",
            &None,
            "G_conn_a",
            "postgres",
        )
        .await
        .expect("direct");
        assert!(guards.is_empty());
        assert_eq!(ep.target, "postgres://u:p@db.prod.example.com:5432/app");
        assert_eq!(ep.dial, ep.target, "直连不改写拨号串");
        assert_eq!(
            ep.server_name, None,
            "host 没变就不该凭空覆盖证书名（行为与 C4 之前一致）"
        );
        assert_eq!(
            ep.verify_name().as_deref(),
            Some("db.prod.example.com"),
            "没覆盖时证书名就是拨号串的 host"
        );
    }

    #[test]
    fn endpoint_puts_the_original_host_back_when_a_tunnel_rewrites_the_dial() {
        // 隧道把拨号地址改成 127.0.0.1，证书上的名字还是原来那个 host。
        let ep = Endpoint::rewritten(
            "postgres://u:p@db.prod.example.com:5432/app",
            "postgres://u:p@127.0.0.1:41234/app",
        );
        assert_eq!(ep.dial, "postgres://u:p@127.0.0.1:41234/app");
        assert_eq!(ep.server_name.as_deref(), Some("db.prod.example.com"));
        assert_eq!(
            ep.verify_name().as_deref(),
            Some("db.prod.example.com"),
            "verify-full 要认的是证书上的名字，不是本地监听地址"
        );

        // 只注入 SSL 参数（host 没变）：不该产生覆盖。
        let same_host = Endpoint::rewritten(
            "postgres://db.prod.example.com:5432/app?sslmode=require",
            "postgres://db.prod.example.com:5432/app?sslmode=require&sslrootcert=%2Fca.pem",
        );
        assert_eq!(same_host.server_name, None);
        assert_eq!(
            same_host.verify_name().as_deref(),
            Some("db.prod.example.com")
        );
    }

    #[test]
    fn endpoint_is_honest_when_the_url_has_no_host() {
        // 文件型 URL（sqlite:file.db）解析不出 host，不 panic、不编造覆盖。
        let ep = Endpoint::rewritten("sqlite:file.db", "sqlite:file.db");
        assert_eq!(ep.server_name, None);
        assert_eq!(ep.verify_name(), None);
    }

    #[tokio::test]
    async fn apply_ssl_appends_params_without_tunnel() {
        let method = ConnectionMethod::Ssl(SslConfig {
            verify_server_cert: true,
            ca_cert_path: Some("/ca.pem".to_string()),
            client_cert_path: None,
            client_key_path: None,
            min_tls_version: TlsVersion::Tls1_2,
        });
        let (url, guards) = apply_network_method(
            "postgres://h:5432/db",
            &Some(method),
            "G_conn_a",
            "postgres",
        )
        .await
        .expect("ssl");
        assert_eq!(
            url,
            "postgres://h:5432/db?sslmode=verify-ca&sslrootcert=/ca.pem"
        );
        assert!(guards.is_empty(), "SSL 跳不产生隧道守卫");
    }

    #[tokio::test]
    async fn process_chain_with_only_ssl_has_no_tunnel() {
        let hops = vec![ChainHop::Ssl(SslConfig {
            verify_server_cert: false,
            ..Default::default()
        })];
        let (url, guards) = process_chain("mysql://h:3306/db", &hops, "G_conn_a", "mysql")
            .await
            .expect("chain");
        assert_eq!(url, "mysql://h:3306/db?ssl-mode=REQUIRED");
        assert!(guards.is_empty());
    }

    #[tokio::test]
    async fn test_registry_shares_with_and_take_missing() {
        let a = TunnelRegistry::new();
        let b = a.clone();
        assert!(a.shares_with(&b), "clone 应共享同一张隧道表");

        let c = TunnelRegistry::new();
        assert!(!a.shares_with(&c), "新建实例应是隔离表");

        let taken = a.take("no_such_conn").await;
        assert!(taken.is_empty(), "不存在的连接应返回空");
    }

    #[tokio::test]
    async fn apply_ssl_with_mysql_dialect() {
        // 驱动分派：mysql（sqlx）用大写 + ssl-ca
        let method = ConnectionMethod::Ssl(SslConfig {
            verify_server_cert: true,
            ca_cert_path: Some("/ca.pem".to_string()),
            ..Default::default()
        });
        let (url, guards) =
            apply_network_method("mysql://h:3306/db", &Some(method), "G_conn_a", "mysql")
                .await
                .expect("ssl");
        assert_eq!(url, "mysql://h:3306/db?ssl-mode=VERIFY_CA&ssl-ca=/ca.pem");
        assert!(guards.is_empty(), "SSL 跳不产生隧道守卫");
    }

    #[tokio::test]
    async fn apply_http_proxy_no_proxy_skips() {
        let url = "postgres://h:5432/db";
        let proxy = ProxyConfig {
            host: "127.0.0.1".to_string(),
            port: 8080,
            auth: None,
            no_proxy: vec!["h".to_string()],
            timeout_secs: 5,
        };
        let (out, guards) = apply_network_method(
            url,
            &Some(ConnectionMethod::HttpProxy(proxy)),
            "G_conn_a",
            "postgres",
        )
        .await
        .expect("no_proxy");
        assert_eq!(out, url, "命中 no_proxy 应保持 URL 原样");
        assert!(guards.is_empty(), "命中 no_proxy 不应建立隧道");
    }

    #[tokio::test]
    async fn process_chain_proxy_matched_no_proxy_creates_no_tunnel() {
        let hops = vec![ChainHop::SocksProxy(ProxyConfig {
            host: "127.0.0.1".to_string(),
            port: 1080,
            auth: None,
            no_proxy: vec!["h".to_string()],
            timeout_secs: 5,
        })];
        let (url, guards) = process_chain("postgres://h:5432/db", &hops, "G_conn_a", "postgres")
            .await
            .expect("chain");
        assert_eq!(url, "postgres://h:5432/db");
        assert!(guards.is_empty(), "no_proxy 命中应跳过代理跳，不产生隧道");
    }
}
