//! 协议链执行与隧道生命周期（C3 第三批收敛：自 workbench `connection_service` 下沉）。
//!
//! 遍历协议链（SSH / HTTP 代理 / SOCKS 代理 / SSL 跳），建立本地端口转发、
//! 改写连接 URL 并注入 SSL 参数；隧道守卫由 [`TunnelRegistry`] 按连接 ID 持有，
//! 断开连接时统一释放（drop 守卫即关闭隧道与后台任务）。
//!
//! 依赖仅 `connection` 自身（config / connector / url_params）与 `shared`；
//! 网络配置读取（network_store 等，依赖 engine）留在调用方（workbench）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use shared::error::{ConnectionError, CoreError};

use crate::config::{
    ChainHop, ConnectionConfig, ConnectionMethod, Endpoint, ProxyConfig, SshConfig, SslConfig,
    TlsRequest,
};
use crate::connector::{
    self, SshSessionHandle, TunnelGuard, connect_ssh_session, open_ssh_forward,
};
use crate::layer::{plan_for_method_lenient, LayerPlan};
use crate::session_key::{ssh_session_key, SessionKey};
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
    /// 被池登记时的坐标（key + 池句柄）；`None` = 这条隧道不参与共享。
    share: Option<ShareSlot>,
    /// 该转发所属的 SSH 会话（S3d）：转发活着时会话不能被提前关。
    /// `None` = 非 SSH 转发（代理隧道 / 链式跳 / 未共享）。
    _session: Option<Arc<SharedSshSession>>,
    /// 最后一次被池取用的时刻（unix 秒）。S4 空闲回收只看这个，不看端口是否有连接。
    last_used: AtomicU64,
    /// 放在 Arc 内部：只有全部租约引用都消失，才真正关闭本地端口与后台任务。
    _guard: TunnelGuard,
}

/// 池登记的坐标：drop 时用它把自己从表里摘掉（只摘自己，不误伤同 key 的新条目）。
struct ShareSlot {
    pool: TunnelPool,
    key: ShareKey,
}

impl Drop for TunnelLeaseInner {
    fn drop(&mut self) {
        if let Some(slot) = self.share.take() {
            slot.pool.unpublish_if_same(&slot.key, self as *const Self);
        }
    }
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

impl Drop for TunnelLease {
    /// 只有**最后一个**持有者释放时才发审计事件（与 `TunnelGuard::drop` 的关闭时机一致）。
    fn drop(&mut self) {
        if Arc::strong_count(&self.inner) > 1 {
            return;
        }
        TunnelAuditEvent::ForwardReleased {
            label: self.inner.label.clone(),
            port: self.inner.port,
            session: self
                .inner
                .share
                .as_ref()
                .and_then(|slot| slot.key.session()),
        }
        .emit();
    }
}

impl TunnelLease {
    /// 独占隧道（不参与共享）。
    pub fn new(guard: TunnelGuard) -> Self {
        Self::build(guard, None, None)
    }

    /// 共享隧道：建好后登记进池，后续同 key 的连接拿到的都是这条的克隆。
    pub fn new_shared(guard: TunnelGuard, pool: &TunnelPool, key: TunnelShareKey) -> Self {
        let share_key = ShareKey::Ssh(key.clone());
        let lease = Self::build(
            guard,
            Some(ShareSlot {
                pool: pool.clone(),
                key: share_key,
            }),
            None,
        );
        pool.publish_ssh(key, &lease);
        lease
    }

    /// 共享的**代理**隧道（与 SSH 转发同一套弱登记语义）。
    pub fn new_shared_proxy(guard: TunnelGuard, pool: &TunnelPool, key: ProxyShareKey) -> Self {
        let lease = Self::build(
            guard,
            Some(ShareSlot {
                pool: pool.clone(),
                key: ShareKey::Proxy(key.clone()),
            }),
            None,
        );
        pool.publish_proxy(key, &lease);
        lease
    }

    /// 共享隧道 + 所属 SSH 会话（S3d）：会话与转发一起被引用计数保活。
    pub fn new_shared_ssh(
        guard: TunnelGuard,
        pool: &TunnelPool,
        key: TunnelShareKey,
        session: Arc<SharedSshSession>,
    ) -> Self {
        let share_key = ShareKey::Ssh(key.clone());
        let lease = Self::build(
            guard,
            Some(ShareSlot {
                pool: pool.clone(),
                key: share_key,
            }),
            Some(session),
        );
        pool.publish_ssh(key, &lease);
        lease
    }

    fn build(
        guard: TunnelGuard,
        share: Option<ShareSlot>,
        session: Option<Arc<SharedSshSession>>,
    ) -> Self {
        Self {
            inner: Arc::new(TunnelLeaseInner {
                port: guard.port(),
                label: guard.label().to_string(),
                share,
                _session: session,
                last_used: AtomicU64::new(now_secs()),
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

    /// 这条隧道在池里的坐标（不共享时为 `None`；代理隧道返回 `None`，它的坐标是另一种 key）。
    pub fn share_key(&self) -> Option<&TunnelShareKey> {
        match self.inner.share.as_ref().map(|slot| &slot.key) {
            Some(ShareKey::Ssh(key)) => Some(key),
            _ => None,
        }
    }

    /// 这条隧道是代理隧道（`share_key` 对代理恒为 `None`，用这个区分）。
    pub fn is_proxy_tunnel(&self) -> bool {
        matches!(
            self.inner.share.as_ref().map(|slot| &slot.key),
            Some(ShareKey::Proxy(_))
        )
    }

    /// 两个租约是否指向同一条隧道（同一个 `Arc`）。
    pub fn is_same_tunnel(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// 当前这条隧道的租约引用数（独占时恒为 1）。
    pub fn ref_count(&self) -> usize {
        Arc::strong_count(&self.inner)
    }

    /// 该租约最后一次被池取用的时刻（unix 秒），供空闲回收使用。
    pub fn last_used(&self) -> u64 {
        self.inner.last_used.load(Ordering::Relaxed)
    }
}

/// 共享隧道的坐标：**同一会话身份** + **同一个转发目标**。
///
/// 只覆盖单跳 SSH（`ConnectionMethod::Ssh`）。链式 SSH 跳的入口端口来自上一条临时监听
/// （`connect_override`），键里不含它会串线、含它则永不命中，所以链式跳不参与共享
/// （见 [`process_chain`] 的 SSH 分支）。
///
/// 「同跳板 + 同库」是实际最常见的共享场景：两个连接窗口指向同一个库，本该共用一条隧道
/// 与一个本地端口，此前却是两条 SSH 会话 + 两个端口。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TunnelShareKey {
    session: SessionKey,
    remote_host: String,
    remote_port: u16,
}

impl TunnelShareKey {
    /// 凭据无法标识时返回 `None`（`ssh_session_key` 的契约：这类连接必须独占）。
    pub fn for_ssh(ssh_config: &SshConfig, auth_ref: Option<&str>) -> Option<Self> {
        let session = ssh_session_key(ssh_config, auth_ref)?;
        Some(Self {
            session,
            remote_host: ssh_config.remote_host.trim().to_ascii_lowercase(),
            remote_port: ssh_config.remote_port,
        })
    }

    pub fn session(&self) -> &SessionKey {
        &self.session
    }

    /// 转发目标的可打印形式（`host:port`），仅用于日志。
    pub fn remote(&self) -> String {
        format!("{}:{}", self.remote_host, self.remote_port)
    }
}

/// 代理隧道的共享坐标（S3 的代理对应物）。
///
/// 只有"到同一个目标、经同一个代理、同一套认证/TLS 配置"的连接才能共用一条本地端口：
/// 代理口令、目标 host、`connect_override`（链式跳的中转端口）、`wrap_ssl` 任一不同，
/// 复用的就不再是同一条链路。
///
/// **刻意不实现 `Debug`**：`ProxyConfig` 里带代理口令，`{:?}` 一打就会进日志；
/// 需要打印时用 [`ProxyShareKey::remote`] / [`ProxyShareKey::proxy`] 这两个可外泄形态。
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ProxyShareKey {
    proxy_config: ProxyConfig,
    target_host: String,
    target_port: u16,
    is_socks: bool,
    connect_override: Option<(String, u16)>,
    tls: Option<SslConfig>,
}

impl ProxyShareKey {
    fn new(
        proxy_config: &ProxyConfig,
        target_host: &str,
        target_port: u16,
        is_socks: bool,
        connect_override: Option<(String, u16)>,
        tls: Option<SslConfig>,
    ) -> Self {
        Self {
            proxy_config: proxy_config.clone(),
            target_host: target_host.trim().to_ascii_lowercase(),
            target_port,
            is_socks,
            connect_override,
            tls,
        }
    }

    /// 目标的可打印形式（`host:port`）。
    pub fn remote(&self) -> String {
        format!("{}:{}", self.target_host, self.target_port)
    }

    /// 代理的可打印形式（`host:port`，不含口令）。
    pub fn proxy(&self) -> String {
        format!("{}:{}", self.proxy_config.host, self.proxy_config.port)
    }

    pub fn is_socks(&self) -> bool {
        self.is_socks
    }

    /// 代理是否带认证（只报"有没有"，不报凭据）。
    pub fn has_auth(&self) -> bool {
        self.proxy_config
            .auth
            .as_ref()
            .is_some_and(|auth| !auth.username.trim().is_empty())
    }
}

/// 池条目的坐标：SSH 转发或代理转发（两者的 key 形态不同，登记/摘除按同一套规则走）。
#[derive(Clone)]
enum ShareKey {
    Ssh(TunnelShareKey),
    Proxy(ProxyShareKey),
}

impl ShareKey {
    /// 该条目依赖的 SSH 会话（代理转发与 SSH 无关，恒 `None`）。
    fn session(&self) -> Option<String> {
        match self {
            ShareKey::Ssh(key) => Some(key.session().to_string()),
            ShareKey::Proxy(_) => None,
        }
    }
}

/// 一条被共享的 SSH 会话（S3d）：会话句柄 + 它在池里的坐标。///
/// 与 [`TunnelLease`] 同一套「弱登记 + 强引用保活」：池只存 `Weak`，
/// 最后一个用到它的转发（`TunnelLeaseInner.session`）drop 后会话关闭、条目自清。
///
/// 这一层是「同跳板、不同目标端口」共享的关键：多条转发共享一个会话，
/// 握手只发生一次（DBeaver 的 `ShareableSession` 也是这个粒度）。
pub struct SharedSshSession {
    key: SessionKey,
    handle: SshSessionHandle,
    share: Option<SessionShareSlot>,
    last_used: AtomicU64,
}

struct SessionShareSlot {
    pool: TunnelPool,
    key: SessionKey,
}

impl Drop for SharedSshSession {
    fn drop(&mut self) {
        if let Some(slot) = self.share.take() {
            slot.pool
                .unpublish_session_if_same(&slot.key, self as *const Self);
        }
        TunnelAuditEvent::SessionClosed {
            session: self.key.to_string(),
        }
        .emit();
    }
}

impl SharedSshSession {
    /// 新建会话并登记进池（由 `create_ssh_forward_port` 调用）。
    fn new_shared(key: SessionKey, handle: SshSessionHandle, pool: &TunnelPool) -> Arc<Self> {
        let session = Arc::new(Self {
            key: key.clone(),
            handle,
            share: Some(SessionShareSlot {
                pool: pool.clone(),
                key,
            }),
            last_used: AtomicU64::new(now_secs()),
        });
        pool.publish_session(session.key.clone(), &session);
        session
    }

    pub fn key(&self) -> &SessionKey {
        &self.key
    }

    /// 该会话最后一次被池取用的时刻（unix 秒），供空闲回收使用。
    pub fn last_used(&self) -> u64 {
        self.last_used.load(Ordering::Relaxed)
    }

    /// 在本会话上开一条本地转发（不再握手）。
    pub async fn open_forward(&self, ssh_config: &SshConfig) -> Result<TunnelGuard, CoreError> {
        open_ssh_forward(&self.handle, ssh_config).await
    }
}

/// 空闲回收结果（S4）：本次摘掉了多少条转发条目 / 会话条目。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReapStats {
    pub forwards: usize,
    pub proxies: usize,
    pub sessions: usize,
}

/// 隧道共享的审计事件（S6）。
///
/// 统一 `target = "tunnel_audit"`、`event = <名称>`、`detail = <键值串>` 三个字段，
/// 让日志消费方（审计面板 / 导出 / 排障）能用一条规则筛出隧道生命周期，
/// 不必记七种不同的中文文案。
///
/// 事件边界与 DBeaver 的 `ShareableSession.dataSources` 计数对齐：
/// 会话「建/复用/关」+ 转发「建/复用/释放」+ 空闲回收。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelAuditEvent {
    /// 新建一条 SSH 会话（握手成本就发生在这里）。
    SessionCreated { session: String, ssh: String },
    /// 复用已有会话（省下一次握手）。
    SessionReused { session: String, ssh: String },
    /// 会话随最后一个转发一起关闭。
    SessionClosed { session: String },
    /// 新建一条本地转发（本地端口分配在这一步）。
    ForwardCreated {
        conn_id: String,
        session: Option<String>,
        remote: String,
        port: u16,
    },
    /// 复用已有转发（省一个本地端口与一份桥接任务）。
    ForwardReused {
        conn_id: String,
        session: String,
        remote: String,
        port: u16,
        holders: usize,
    },
    /// 最后一个持有者释放转发（本地端口与桥接任务关闭）。
    ForwardReleased {
        label: String,
        port: u16,
        session: Option<String>,
    },
    /// 建了一条**代理**隧道（HTTP CONNECT / SOCKS5）。
    ///
    /// 代理这条腿按 `(代理, 目标, 认证, TLS)` 共享（见 `ProxyShareKey`），所以有
    /// "建 / 复用"两种首次事件；关闭仍走 `proxy.closed`，由最后一个持有者释放时触发。
    /// 口令本身永不进审计，只记"有没有认证"。
    ProxyTunnelCreated {
        proxy: String,
        target: String,
        port: u16,
        socks: bool,
        has_auth: bool,
    },
    /// 复用了一条活着的代理隧道（省一个本地端口与一份 accept 循环）。
    ProxyTunnelReused {
        proxy: String,
        target: String,
        port: u16,
        socks: bool,
        has_auth: bool,
    },
    /// 代理隧道的 accept 循环退出（守卫 drop / 关闭信号）：本地端口已释放。
    ProxyTunnelClosed { port: u16 },
    /// 空闲回收摘掉池条目（已有连接不受影响）。
    Reaped {
        forwards: usize,
        proxies: usize,
        sessions: usize,
    },
}

impl TunnelAuditEvent {
    pub fn name(&self) -> &'static str {
        match self {
            Self::SessionCreated { .. } => "session.created",
            Self::SessionReused { .. } => "session.reused",
            Self::SessionClosed { .. } => "session.closed",
            Self::ForwardCreated { .. } => "forward.created",
            Self::ForwardReused { .. } => "forward.reused",
            Self::ForwardReleased { .. } => "forward.released",
            Self::ProxyTunnelCreated { .. } => "proxy.created",
            Self::ProxyTunnelReused { .. } => "proxy.reused",
            Self::ProxyTunnelClosed { .. } => "proxy.closed",
            Self::Reaped { .. } => "pool.reaped",
        }
    }

    /// 稳定的键值串（键顺序固定、可选字段缺省即省略），供日志消费方解析。
    pub fn describe(&self) -> String {
        match self {
            Self::SessionCreated { session, ssh } => {
                format!("session={session} ssh={ssh}")
            }
            Self::SessionReused { session, ssh } => {
                format!("session={session} ssh={ssh}")
            }
            Self::SessionClosed { session } => format!("session={session}"),
            Self::ForwardCreated {
                conn_id,
                session,
                remote,
                port,
            } => match session {
                Some(session) => format!("conn={conn_id} session={session} remote={remote} port={port}"),
                None => format!("conn={conn_id} remote={remote} port={port}"),
            },
            Self::ForwardReused {
                conn_id,
                session,
                remote,
                port,
                holders,
            } => format!(
                "conn={conn_id} session={session} remote={remote} port={port} holders={holders}"
            ),
            Self::ForwardReleased {
                label,
                port,
                session,
            } => match session {
                Some(session) => format!("label={label} session={session} port={port}"),
                None => format!("label={label} port={port}"),
            },
            Self::ProxyTunnelCreated {
                proxy,
                target,
                port,
                socks,
                has_auth,
            } => format!(
                "proxy={proxy} target={target} port={port} socks={socks} auth={}",
                if *has_auth { "yes" } else { "no" }
            ),
            Self::ProxyTunnelReused {
                proxy,
                target,
                port,
                socks,
                has_auth,
            } => format!(
                "proxy={proxy} target={target} port={port} socks={socks} auth={}",
                if *has_auth { "yes" } else { "no" }
            ),
            Self::ProxyTunnelClosed { port } => format!("port={port}"),
            Self::Reaped {
                forwards,
                proxies,
                sessions,
            } => {
                format!("forwards={forwards} proxies={proxies} sessions={sessions}")
            }
        }
    }

    /// 发一条审计日志（统一 target，字段机器可读）。
    pub fn emit(&self) {
        tracing::info!(
            target: "tunnel_audit",
            event = self.name(),
            detail = %self.describe(),
            "隧道审计"
        );
    }
}

/// 当前 unix 秒（回收的时间基准；测试可注入自己的 `now`）。
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 共享隧道池（S3）：key → 隧道的**弱引用**。
///
/// 池**不持有强引用** —— 否则引用数永远 ≥ 1，隧道永不关闭。`acquire` 用 `Weak::upgrade`：
/// 命中说明还有人活着（克隆 `Arc` 即引用数 +1）；落空说明上一条已关闭，顺手摘掉死条目，
/// 交由调用方新建。摘除由 `TunnelLeaseInner::drop` 精确完成（只摘自己那条）。
///
/// 用 `std::sync::Mutex` 而非 tokio 的：`TunnelLeaseInner::drop` 是同步上下文，在里面
/// await 会 panic；临界区只有一次 HashMap 操作，不长时间占线程。
#[derive(Clone, Default)]
pub struct TunnelPool {
    entries: Arc<std::sync::Mutex<HashMap<TunnelShareKey, Weak<TunnelLeaseInner>>>>,
    proxies: Arc<std::sync::Mutex<HashMap<ProxyShareKey, Weak<TunnelLeaseInner>>>>,
    sessions: Arc<std::sync::Mutex<HashMap<SessionKey, Weak<SharedSshSession>>>>,
}

impl TunnelPool {
    pub fn new() -> Self {
        Self::default()
    }

    /// 取一条活着的同 key 隧道（引用数 +1）；没有活的返回 `None` 并清理死条目。
    pub fn acquire(&self, key: &TunnelShareKey) -> Option<TunnelLease> {
        let mut entries = self.lock();
        match entries.get(key).and_then(Weak::upgrade) {
            Some(inner) => {
                inner.last_used.store(now_secs(), Ordering::Relaxed);
                Some(TunnelLease { inner })
            }
            None => {
                entries.remove(key);
                None
            }
        }
    }

    fn publish_ssh(&self, key: TunnelShareKey, lease: &TunnelLease) {
        self.lock().insert(key, Arc::downgrade(&lease.inner));
    }

    fn publish_proxy(&self, key: ProxyShareKey, lease: &TunnelLease) {
        self.lock_proxies()
            .insert(key, Arc::downgrade(&lease.inner));
    }

    /// 取一条活着的同 key 代理隧道（引用数 +1）；没有活的返回 `None` 并清理死条目。
    pub fn acquire_proxy(&self, key: &ProxyShareKey) -> Option<TunnelLease> {

        let mut proxies = self.lock_proxies();
        match proxies.get(key).and_then(Weak::upgrade) {
            Some(inner) => {
                inner.last_used.store(now_secs(), Ordering::Relaxed);
                Some(TunnelLease { inner })
            }
            None => {
                proxies.remove(key);
                None
            }
        }
    }

    fn unpublish_if_same(&self, key: &ShareKey, ptr: *const TunnelLeaseInner) {
        match key {
            ShareKey::Ssh(key) => {
                let mut entries = self.lock();
                let same = entries
                    .get(key)
                    .is_some_and(|weak| std::ptr::eq(weak.as_ptr(), ptr));
                if same {
                    entries.remove(key);
                }
            }
            ShareKey::Proxy(key) => {
                let mut proxies = self.lock_proxies();
                let same = proxies
                    .get(key)
                    .is_some_and(|weak| std::ptr::eq(weak.as_ptr(), ptr));
                if same {
                    proxies.remove(key);
                }
            }
        }
    }

    /// 在册条目数（可能含已释放但尚未清理的死条目，`acquire` 会清理）。
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 取一条活着的同会话 SSH 会话（引用数 +1）；没有活的返回 `None` 并清理死条目。
    ///
    /// S3d：转发按 `(会话, 目标)` 共享，会话按会话身份共享 —— 少了这一层，
    /// 同跳板不同目标端口仍会各握手一次。
    pub fn acquire_session(&self, key: &SessionKey) -> Option<Arc<SharedSshSession>> {
        let mut sessions = self.lock_sessions();
        match sessions.get(key).and_then(Weak::upgrade) {
            Some(session) => {
                session.last_used.store(now_secs(), Ordering::Relaxed);
                Some(session)
            }
            None => {
                sessions.remove(key);
                None
            }
        }
    }

    fn publish_session(&self, key: SessionKey, session: &Arc<SharedSshSession>) {
        self.lock_sessions().insert(key, Arc::downgrade(session));
    }

    fn unpublish_session_if_same(&self, key: &SessionKey, ptr: *const SharedSshSession) {
        let mut sessions = self.lock_sessions();
        let same = sessions
            .get(key)
            .is_some_and(|weak| std::ptr::eq(weak.as_ptr(), ptr));
        if same {
            sessions.remove(key);
        }
    }

    /// 在册代理隧道数（可能含已释放但尚未清理的死条目，`acquire_proxy` 会清理）。
    pub fn proxy_count(&self) -> usize {
        self.lock_proxies().len()
    }

    /// 在册会话数（可能含尚未清理的死条目，`acquire_session` 会清理）。
    pub fn session_count(&self) -> usize {
        self.lock_sessions().len()
    }

    /// 摘掉超过 `idle_secs` 未被取用的池条目（转发、会话各扫一遍）。
    ///
    /// **只停止复用，不强杀连接**：条目是弱引用，摘掉不会 drop 任何租约/守卫，
    /// 现有连接照旧可用；下一条**新**连接会重新建会话与转发（会话失效策略另行拍板）。
    /// `now` 由调用方传入（unix 秒），便于测试注入。
    pub fn reap_idle(&self, now: u64, idle_secs: u64) -> ReapStats {
        let mut forwards = 0usize;
        {
            let mut entries = self.lock();
            entries.retain(|_, weak| {
                let Some(inner) = weak.upgrade() else {
                    return false;
                };
                let keep =
                    now.saturating_sub(inner.last_used.load(Ordering::Relaxed)) < idle_secs;
                if !keep {
                    forwards += 1;
                }
                keep
            });
        }

        let mut sessions = 0usize;
        {
            let mut session_map = self.lock_sessions();
            session_map.retain(|_, weak| {
                let Some(session) = weak.upgrade() else {
                    return false;
                };
                let keep = now.saturating_sub(session.last_used.load(Ordering::Relaxed))
                    < idle_secs;
                if !keep {
                    sessions += 1;
                }
                keep
            });
        }

        let mut proxies = 0usize;
        {
            let mut proxy_map = self.lock_proxies();
            proxy_map.retain(|_, weak| {
                let Some(inner) = weak.upgrade() else {
                    return false;
                };
                let keep =
                    now.saturating_sub(inner.last_used.load(Ordering::Relaxed)) < idle_secs;
                if !keep {
                    proxies += 1;
                }
                keep
            });
        }

        ReapStats {
            forwards,
            proxies,
            sessions,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<TunnelShareKey, Weak<TunnelLeaseInner>>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_proxies(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<ProxyShareKey, Weak<TunnelLeaseInner>>> {
        self.proxies
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_sessions(&self) -> std::sync::MutexGuard<'_, HashMap<SessionKey, Weak<SharedSshSession>>> {
        self.sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// 隧道注册表：按连接 ID 持有隧道租约（克隆共享同一张表）。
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

/// 应用单跳网络方式，返回（改写后的 URL, 隧道租约）。
///
/// - `None` / `Direct`：原样返回；
/// - `Chain`：交由 [`process_chain`] 迭代处理（链式跳不参与共享，见该函数）；
/// - `Ssh`：先查共享池（同会话 + 同目标复用既有隧道），未命中才建本地端口转发；
/// - `Ssl`：仅注入 SSL 参数（按驱动分派写法）；
/// - `HttpProxy` / `SocksProxy`：无代理隧道 + URL 改写；命中 `no_proxy` 时跳过。
///
/// `driver` 是**驱动 id**（`drivers.id`，如 `mysql_native`）——SSL 参数由具体客户端库解析，
/// 同族两个实现的词汇不同（见 [`url_params::append_ssl_params`]）。
///
/// `pool` 为 `None` 表示本次调用不共享（测试与"独占"场景用）。
pub async fn apply_network_method(
    url: &str,
    method: &Option<ConnectionMethod>,
    conn_id: &str,
    driver: &str,
    pool: Option<&TunnelPool>,
) -> Result<(String, Vec<TunnelLease>), CoreError> {
    match method {
        None | Some(ConnectionMethod::Direct) => Ok((url.to_string(), vec![])),
        Some(ConnectionMethod::Chain(hops)) => process_chain(url, hops, conn_id, driver).await,
        Some(ConnectionMethod::Ssh(ssh_config)) => {
            // 共享键：会话身份（S1）+ 转发目标。凭据不可标识时为 None（独占）。
            let share = pool
                .and_then(|pool| TunnelShareKey::for_ssh(ssh_config, None).map(|key| (pool, key)));

            if let Some((pool, key)) = &share {
                if let Some(existing) = pool.acquire(key) {
                    let local_port = existing.port();
                    let rewritten =
                        url_params::rewrite_url_host_port(url, "127.0.0.1", local_port)?;
                    TunnelAuditEvent::ForwardReused {
                        conn_id: conn_id.to_string(),
                        session: key.session().to_string(),
                        remote: key.remote(),
                        port: local_port,
                        holders: existing.ref_count(),
                    }
                    .emit();
                    return Ok((rewritten, vec![existing]));
                }
            }

            let (guard, shared_session) = create_ssh_tunnel_port(ssh_config, None, pool).await?;
            let local_port = guard.port();
            let lease = match (share, shared_session) {
                (Some((pool, key)), Some(session)) => {
                    TunnelAuditEvent::ForwardCreated {
                        conn_id: conn_id.to_string(),
                        session: Some(key.session().to_string()),
                        remote: key.remote(),
                        port: local_port,
                    }
                    .emit();
                    TunnelLease::new_shared_ssh(guard, &pool, key, session)
                }
                (Some((pool, key)), None) => {
                    TunnelAuditEvent::ForwardCreated {
                        conn_id: conn_id.to_string(),
                        session: None,
                        remote: key.remote(),
                        port: local_port,
                    }
                    .emit();
                    TunnelLease::new_shared(guard, &pool, key)
                }
                (None, _) => {
                    TunnelAuditEvent::ForwardCreated {
                        conn_id: conn_id.to_string(),
                        session: None,
                        remote: format!("{}:{}", ssh_config.remote_host, ssh_config.remote_port),
                        port: local_port,
                    }
                    .emit();
                    TunnelLease::new(guard)
                }
            };
            let rewritten = url_params::rewrite_url_host_port(url, "127.0.0.1", local_port)?;
            tracing::info!(
                conn_id = %conn_id,
                original = %crate::url::mask_password_in_url(url),
                tunnel = %rewritten,
                "SSH 隧道已建立，URL 已改写为本地端口"
            );
            Ok((rewritten, vec![lease]))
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

            let lease = proxy_tunnel_lease(
                proxy_config,
                &target_host,
                target_port,
                is_socks,
                None,
                None,
                pool,
            )
            .await?;
            let local_port = lease.port();

            let rewritten = url_params::rewrite_url_host_port(url, "127.0.0.1", local_port)?;
            tracing::info!(
                conn_id = %conn_id,
                original = %crate::url::mask_password_in_url(url),
                proxy = %rewritten,
                "代理隧道已建立，URL 已改写为本地端口"
            );
            Ok((rewritten, vec![lease]))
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
    pool: Option<&TunnelPool>,
) -> Result<(Endpoint, Vec<TunnelLease>), CoreError> {
    let (dial, guards) = apply_network_method(url, method, conn_id, driver, pool).await?;
    Ok((Endpoint::rewritten(url, &dial), guards))
}

/// [`apply_network_method_endpoint`] 的 **TLS 感知版**（C5）：把档案映射成层清单挂到
/// `Endpoint.plan` 上，`Endpoint::via()` 因此能报出
/// `socks_proxy:corp:1080 → ssh:bastion:22 → tls:verify-full` 这样的真实路径。
///
/// 旧函数签名不变（`tls = None` 的调用方零改动）：宽版映射在缺 TLS 意图时
/// **省略 Inject 层**，绝不在这里猜 `SslMode`（唯一真源见
/// `connection_dialog::tls_request_of`）。需要"缺意图就拒绝"的建连前置校验
/// 走 `layer::plan_for_method`（严格版）。
pub async fn apply_network_method_endpoint_with_tls(
    url: &str,
    method: &Option<ConnectionMethod>,
    conn_id: &str,
    driver: &str,
    pool: Option<&TunnelPool>,
    tls: Option<&TlsRequest>,
) -> Result<(Endpoint, Vec<TunnelLease>), CoreError> {
    let (dial, guards) = apply_network_method(url, method, conn_id, driver, pool).await?;
    let plan = match method {
        Some(m) => plan_for_method_lenient(m, tls),
        None => LayerPlan::empty(),
    };
    Ok((Endpoint::rewritten_with_plan(url, &dial, plan), guards))
}

/// 直接开一条 SSH 本地转发（**不掺 URL / 驱动概念**）：给"只想要一个本地端口"的调用方用。
///
/// 目前的调用方是插件隧道宿主（`host.ssh.open_tunnel`，S5）：插件要的是
/// `127.0.0.1:<port>`，既没有数据库 URL、也没有驱动 id——硬塞一个假 URL 去走
/// [`apply_network_method`] 只会把概念搅浑，还把"端口"与"URL 改写"绑死。
///
/// 共享语义与 [`apply_network_method`] 的 SSH 分支**完全一致**：同一个池、同一把
/// [`TunnelShareKey`]、同一套 [`TunnelAuditEvent`]。差别只在目标来源——
/// 这里由调用方直接给 `remote_host/remote_port`，不从 URL 里解析。
///
/// 返回租约的 `port()` 就是插件要连的本地端口；租约 drop 即关隧道（共享时最后
/// 一个持有者关）。
pub async fn open_ssh_forward_for(
    ssh_config: &SshConfig,
    remote_host: &str,
    remote_port: u16,
    conn_id: &str,
    pool: Option<&TunnelPool>,
) -> Result<TunnelLease, CoreError> {
    let mut effective = ssh_config.clone();
    effective.remote_host = remote_host.to_string();
    effective.remote_port = remote_port;

    let share =
        pool.and_then(|pool| TunnelShareKey::for_ssh(&effective, None).map(|key| (pool, key)));

    if let Some((pool, key)) = &share {
        if let Some(existing) = pool.acquire(key) {
            TunnelAuditEvent::ForwardReused {
                conn_id: conn_id.to_string(),
                session: key.session().to_string(),
                remote: key.remote(),
                port: existing.port(),
                holders: existing.ref_count(),
            }
            .emit();
            return Ok(existing);
        }
    }

    let (guard, shared_session) = create_ssh_tunnel_port(&effective, None, pool).await?;
    let local_port = guard.port();
    let lease = match (share, shared_session) {
        (Some((pool, key)), Some(session)) => {
            TunnelAuditEvent::ForwardCreated {
                conn_id: conn_id.to_string(),
                session: Some(key.session().to_string()),
                remote: key.remote(),
                port: local_port,
            }
            .emit();
            TunnelLease::new_shared_ssh(guard, &pool, key, session)
        }
        (Some((pool, key)), None) => {
            TunnelAuditEvent::ForwardCreated {
                conn_id: conn_id.to_string(),
                session: None,
                remote: key.remote(),
                port: local_port,
            }
            .emit();
            TunnelLease::new_shared(guard, &pool, key)
        }
        (None, _) => {
            TunnelAuditEvent::ForwardCreated {
                conn_id: conn_id.to_string(),
                session: None,
                remote: format!("{remote_host}:{remote_port}"),
                port: local_port,
            }
            .emit();
            TunnelLease::new(guard)
        }
    };
    Ok(lease)
}

/// 处理协议链路（外层 → 内层迭代）。///
/// 每跳建立本地端口转发，将目标地址作为下一跳的连接入口：
/// - Proxy 跳的目标 = 下一跳的 host:port
/// - SSH 跳的 connect_to = 上一跳的 localhost 端口
/// - SSL 跳按驱动分派注入 URL 参数
///
/// `driver` 是驱动 id（供 SSL 参数写法分派）。
///
/// **链式跳不参与共享**：SSH 跳的入口是"上一条临时监听的本地端口"（`connect_override`），
/// 共享键必须含这个端口才不会串线，而它每链各异、含进去就永不命中 —— 所以链式链路
/// 一律各建各的隧道，共享只发生在单跳 SSH（[`apply_network_method`]）。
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
                let (guard, _session) =
                    create_ssh_tunnel_port(ssh_config, connect_override, None).await?;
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

/// 创建 SSH 本地转发，返回（隧道守卫, 所属共享会话）。
///
/// `connect_override`：链式跳转时覆盖 SSH 连接目标（经由上一跳的 localhost 端口间接连接）；
/// `pool`：为 `None` 或链式跳时不共享（链式入口端口来自上一条临时监听，会话无法复用）。
///
/// S3d：会话先按 `SessionKey` 复用，再在会话上开转发 —— 「同跳板 + 不同目标端口」
/// 因此只握手一次；转发本身仍按 `(会话, 目标)` 池化（S3a）。
async fn create_ssh_tunnel_port(
    ssh_config: &SshConfig,
    connect_override: Option<(String, u16)>,
    pool: Option<&TunnelPool>,
) -> Result<(TunnelGuard, Option<Arc<SharedSshSession>>), CoreError> {
    let effective_config = if let Some((ref host, port)) = connect_override {
        let mut modified = ssh_config.clone();
        modified.host = host.clone();
        modified.port = port;
        modified
    } else {
        ssh_config.clone()
    };

    let dummy_config = ConnectionConfig::direct("127.0.0.1", 0);

    // 链式跳 / 未传池 → 不共享会话
    let Some(pool) = pool.filter(|_| connect_override.is_none()) else {
        let guard = connector::establish_ssh_tunnel(&dummy_config, &effective_config).await?;
        return Ok((guard, None));
    };

    // 凭据无法标识（空凭据等）→ 会话必须独占
    let Some(key) = ssh_session_key(&effective_config, None) else {
        let guard = connector::establish_ssh_tunnel(&dummy_config, &effective_config).await?;
        return Ok((guard, None));
    };

    let session = match pool.acquire_session(&key) {
        Some(session) => {
            TunnelAuditEvent::SessionReused {
                session: key.to_string(),
                ssh: effective_config.host.clone(),
            }
            .emit();
            session
        }
        None => {
            let handle = connect_ssh_session(&effective_config).await?;
            TunnelAuditEvent::SessionCreated {
                session: key.to_string(),
                ssh: effective_config.host.clone(),
            }
            .emit();
            SharedSshSession::new_shared(key, handle, pool)
        }
    };

    let guard = session.open_forward(&effective_config).await?;
    Ok((guard, Some(session)))
}

/// 代理隧道的审计事件：只记端点与"有没有认证"，**口令/用户名一律不出现在串里**。
///
/// 抽成纯函数是为了让这条映射能被单测锁住：审计串一旦把口令带进去，
/// 就是一条永久留在 `app_logs` 里的泄露。
fn proxy_tunnel_event(
    proxy_config: &ProxyConfig,
    target_host: &str,
    target_port: u16,
    local_port: u16,
    is_socks: bool,
) -> TunnelAuditEvent {
    TunnelAuditEvent::ProxyTunnelCreated {
        proxy: format!("{}:{}", proxy_config.host, proxy_config.port),
        target: format!("{target_host}:{target_port}"),
        port: local_port,
        socks: is_socks,
        has_auth: proxy_config
            .auth
            .as_ref()
            .is_some_and(|a| !a.username.trim().is_empty()),
    }
}

/// 取一条代理隧道租约：池里有活的同 key 条目就复用，否则新建并登记。
///
/// 共享粒度是「同一个代理 + 同一个目标 + 同一套认证/TLS + 同一跳转覆盖」——
/// 缺任何一项都不是同一条链路（尤其 `wrap_ssl` 的 server name 不同会在目标侧验错域名）。
async fn proxy_tunnel_lease(
    proxy_config: &ProxyConfig,
    target_host: &str,
    target_port: u16,
    is_socks: bool,
    connect_override: Option<(String, u16)>,
    wrap_ssl: Option<SslConfig>,
    pool: Option<&TunnelPool>,
) -> Result<TunnelLease, CoreError> {
    let Some(pool) = pool else {
        let guard = create_proxy_tunnel_port(
            proxy_config,
            target_host,
            target_port,
            is_socks,
            connect_override,
            wrap_ssl,
        )
        .await?;
        return Ok(TunnelLease::new(guard));
    };

    let key = ProxyShareKey::new(
        proxy_config,
        target_host,
        target_port,
        is_socks,
        connect_override.clone(),
        wrap_ssl.clone(),
    );
    if let Some(existing) = pool.acquire_proxy(&key) {
        TunnelAuditEvent::ProxyTunnelReused {
            proxy: key.proxy(),
            target: key.remote(),
            port: existing.port(),
            socks: key.is_socks(),
            has_auth: key.has_auth(),
        }
        .emit();
        return Ok(existing);
    }

    let guard = create_proxy_tunnel_port(
        proxy_config,
        target_host,
        target_port,
        is_socks,
        connect_override,
        wrap_ssl,
    )
    .await?;
    Ok(TunnelLease::new_shared_proxy(guard, pool, key))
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
    // 代理这条腿也要留痕（审计里此前只有 SSH 侧）：口令不进审计，只记"有没有认证"
    proxy_tunnel_event(proxy_config, target_host, target_port, local_port, is_socks).emit();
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
        // 关闭也要留痕：否则审计里只有"代理隧道建了"，永远没有"它什么时候走的"，
        // 排障时无法把"某段时间走了代理"剪出来。
        TunnelAuditEvent::ProxyTunnelClosed { port: local_port }.emit();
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
        let (url, guards) = apply_network_method(
            "postgres://u:p@h:5432/db",
            &None,
            "G_conn_a",
            "postgres",
            None,
        )
        .await
        .expect("direct");
        assert_eq!(url, "postgres://u:p@h:5432/db");
        assert!(guards.is_empty());

        let (url, _) = apply_network_method(
            "postgres://h/db",
            &Some(ConnectionMethod::Direct),
            "G_conn_a",
            "postgres",
            None,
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
            None,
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
            None,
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

    // —— S3：共享隧道的坐标与池 ——

    fn ssh_password_config(remote_port: u16) -> SshConfig {
        SshConfig {
            host: "jump.example.com".to_string(),
            port: 22,
            username: "deploy".to_string(),
            auth: crate::config::SshAuth::Password {
                password: "s3cr3t".to_string(),
            },
            remote_host: "db.prod.example.com".to_string(),
            remote_port,
            local_port: 0,
            timeout_secs: 30,
            host_key_check: crate::known_hosts::HostKeyCheck::Tofu,
        }
    }

    fn key_for(config: &SshConfig) -> TunnelShareKey {
        TunnelShareKey::for_ssh(config, None).expect("密码非空，键应可算")
    }

    #[test]
    fn share_key_is_stable_for_the_same_session_and_target() {
        assert_eq!(
            key_for(&ssh_password_config(5432)),
            key_for(&ssh_password_config(5432)),
            "同会话 + 同目标必须算出同一个键"
        );
    }

    #[test]
    fn share_key_ignores_host_case_and_surrounding_space() {
        let mut messy = ssh_password_config(5432);
        messy.host = "  jump.example.com ".to_string();
        messy.remote_host = "DB.Prod.Example.COM".to_string();
        assert_eq!(key_for(&messy), key_for(&ssh_password_config(5432)));
    }

    #[test]
    fn share_key_separates_targets_sessions_and_credentials() {
        let base = key_for(&ssh_password_config(5432));

        assert_ne!(
            base,
            key_for(&ssh_password_config(3306)),
            "不同转发目标不能共享同一条隧道"
        );

        let mut other_jump = ssh_password_config(5432);
        other_jump.host = "jump2.example.com".to_string();
        assert_ne!(base, key_for(&other_jump), "不同跳板不能共享");

        let mut other_user = ssh_password_config(5432);
        other_user.username = "root".to_string();
        assert_ne!(base, key_for(&other_user), "不同账号不能共享");

        let mut other_password = ssh_password_config(5432);
        other_password.auth = crate::config::SshAuth::Password {
            password: "another".to_string(),
        };
        assert_ne!(base, key_for(&other_password), "不同凭据不能共享");
    }

    #[test]
    fn empty_password_has_no_share_key() {
        let mut config = ssh_password_config(5432);
        config.auth = crate::config::SshAuth::Password {
            password: "   ".to_string(),
        };
        assert!(
            TunnelShareKey::for_ssh(&config, None).is_none(),
            "凭据无法标识时必须独占（S1 契约）"
        );
    }

    #[tokio::test]
    async fn pool_reuses_one_live_tunnel_for_the_same_key() {
        let pool = TunnelPool::new();
        let key = key_for(&ssh_password_config(5432));
        let first = TunnelLease::new_shared(dummy_guard("a"), &pool, key.clone());
        assert_eq!(pool.len(), 1, "建好就该在册");

        let second = pool.acquire(&key).expect("第一份还活着，必须命中");
        assert!(
            first.is_same_tunnel(&second),
            "命中必须是同一条隧道，不是各建一条"
        );
        assert_eq!(second.ref_count(), 2);
        assert_eq!(second.label(), "a", "复用的必须是原来那条");

        // 释放一个持有者：条目还在，第三个连接仍能命中。
        drop(first);
        assert_eq!(pool.len(), 1, "还有人持有，条目不能消失");
        let third = pool.acquire(&key).expect("还有持有者，必须命中");
        assert_eq!(third.ref_count(), 2);

        // 全部释放：池自清，acquire 落空（下一次由调用方新建）。
        drop(second);
        drop(third);
        assert!(pool.is_empty(), "最后一个持有者释放后池必须自清");
        assert!(pool.acquire(&key).is_none(), "没有活隧道就必须落空");
    }

    #[tokio::test]
    async fn pool_does_not_share_across_different_targets() {
        let pool = TunnelPool::new();
        let a = key_for(&ssh_password_config(5432));
        let b = key_for(&ssh_password_config(3306));
        let lease = TunnelLease::new_shared(dummy_guard("a"), &pool, a.clone());
        assert_eq!(lease.share_key(), Some(&a));
        assert!(
            pool.acquire(&b).is_none(),
            "不同目标端口必须各自新建，不能串到同一条隧道"
        );
    }

    #[tokio::test]
    async fn a_dead_entry_never_unpublishes_the_next_wave() {
        // 第一波释放（池自清）→ 第二波登记新隧道 → 取到的必须是第二波那条。
        let pool = TunnelPool::new();
        let key = key_for(&ssh_password_config(5432));

        drop(TunnelLease::new_shared(
            dummy_guard("first"),
            &pool,
            key.clone(),
        ));
        assert!(pool.is_empty(), "第一波释放后池必须自清");

        let second = TunnelLease::new_shared(dummy_guard("second"), &pool, key.clone());
        let acquired = pool.acquire(&key).expect("第二波必须命中");
        assert_eq!(acquired.label(), "second");
        assert_eq!(acquired.ref_count(), 2);
        assert_eq!(pool.len(), 1);
        assert!(second.is_same_tunnel(&acquired));
    }


    #[tokio::test]
    async fn apply_ssl_with_mysql_dialect() {
        // 驱动分派：mysql（sqlx）用大写 + ssl-ca
        let method = ConnectionMethod::Ssl(SslConfig {
            verify_server_cert: true,
            ca_cert_path: Some("/ca.pem".to_string()),
            ..Default::default()
        });
        let (url, guards) = apply_network_method(
            "mysql://h:3306/db",
            &Some(method),
            "G_conn_a",
            "mysql",
            None,
        )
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
            None,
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

    fn ssh_cfg(remote_port: u16) -> SshConfig {
        SshConfig {
            host: "jump.example.com".to_string(),
            port: 22,
            username: "ops".to_string(),
            auth: crate::config::SshAuth::Password {
                password: "pw-ok".to_string(),
            },
            remote_host: "127.0.0.1".to_string(),
            remote_port,
            local_port: 0,
            timeout_secs: 10,
            host_key_check: crate::known_hosts::HostKeyCheck::AllowUnknown,
        }
    }

    /// S4：空闲条目被摘除 —— 只停复用，不强杀已有租约。
    #[tokio::test]
    async fn reap_idle_removes_stale_entries_without_killing_leases() {
        let pool = TunnelPool::new();
        let key = TunnelShareKey::for_ssh(&ssh_cfg(5432), None).expect("凭据可标识");
        let lease = TunnelLease::new_shared(dummy_guard("stale"), &pool, key.clone());
        assert_eq!(pool.len(), 1);
        assert_eq!(pool.session_count(), 0, "未建会话时只有转发池");

        // 未到期：保留
        let stats = pool.reap_idle(now_secs(), 600);
        assert_eq!(stats, ReapStats::default());
        assert_eq!(pool.len(), 1);

        // 取用会刷新时间戳：刚取过的条目不算空闲
        let taken = pool.acquire(&key).expect("条目应能被取到");
        let stats = pool.reap_idle(now_secs() + 300, 600);
        assert_eq!(stats, ReapStats::default(), "刚被取用过的条目不能算空闲");
        drop(taken);

        // 到期：摘除池条目
        let stats = pool.reap_idle(now_secs() + 601, 600);
        assert_eq!(stats.forwards, 1);
        assert!(pool.is_empty(), "到期条目必须摘除");
        assert!(pool.acquire(&key).is_none(), "摘除后不再复用");

        // 已有租约不受影响（守卫没有被提前 drop）
        assert_eq!(lease.port(), 0);
        assert_eq!(lease.label(), "stale");
        assert_eq!(lease.ref_count(), 1);
    }

    /// 代理隧道审计：端点与"有没有认证"如实记，口令与用户名**一个字都不进串**。
    #[test]
    fn proxy_tunnel_audit_never_carries_credentials() {
        let mut pc = ProxyConfig {
            host: "proxy.example.com".into(),
            port: 1080,
            auth: Some(crate::config::ProxyAuth {
                username: "svc".into(),
                password: "s3cr3t!".into(),
            }),
            no_proxy: Vec::new(),
            timeout_secs: 10,
        };
        let ev = proxy_tunnel_event(&pc, "db.example.com", 5432, 50125, true);
        let text = ev.describe();
        assert_eq!(ev.name(), "proxy.created");
        assert_eq!(
            text,
            "proxy=proxy.example.com:1080 target=db.example.com:5432 port=50125 socks=true auth=yes"
        );
        assert!(!text.contains("s3cr3t"), "口令不许进审计：{text}");
        assert!(!text.contains("svc"), "用户名也不进：{text}");

        // 有 auth 但用户名空白 = 没认证（不能因为"字段存在"就记 auth=yes）
        pc.auth = Some(crate::config::ProxyAuth {
            username: "   ".into(),
            password: String::new(),
        });
        let ev = proxy_tunnel_event(&pc, "db.example.com", 5432, 50126, false);
        assert_eq!(
            ev.describe(),
            "proxy=proxy.example.com:1080 target=db.example.com:5432 port=50126 socks=false auth=no"
        );
    }

    /// 代理隧道按「代理 + 目标 + 认证 + TLS」共享：两条连接指向同一个库，只建一个本地端口。
    #[tokio::test]
    async fn proxy_tunnels_are_shared_by_proxy_and_target() {
        let pool = TunnelPool::new();
        let proxy = ConnectionMethod::HttpProxy(ProxyConfig {
            host: "127.0.0.1".to_string(),
            port: 18080,
            auth: None,
            no_proxy: Vec::new(),
            timeout_secs: 5,
        });
        let url = "postgres://db.example.com:5432/app";

        let (u1, l1) =
            apply_network_method(url, &Some(proxy.clone()), "G_a", "postgres", Some(&pool))
                .await
                .expect("第一条代理隧道");
        let (u2, l2) =
            apply_network_method(url, &Some(proxy.clone()), "G_b", "postgres", Some(&pool))
                .await
                .expect("第二条代理隧道");
        assert_eq!(u1, u2, "共享的同一条隧道应改写成同一个本地端口");
        assert_eq!(l1[0].port(), l2[0].port());
        assert_eq!(l1[0].ref_count(), 2, "两条连接各持一份租约");
        assert_eq!(pool.proxy_count(), 1);

        drop(l1);
        assert_eq!(pool.proxy_count(), 1, "还有持有者时不能摘条目");
        drop(l2);
        assert_eq!(pool.proxy_count(), 0, "最后一个持有者释放后条目自清");

        // 目标不同就不是同一条链路：端口必须重新分配
        let other = "postgres://other.example.com:5432/app";
        let (_, l3) =
            apply_network_method(other, &Some(proxy), "G_c", "postgres", Some(&pool))
                .await
                .expect("不同目标的代理隧道");
        assert_ne!(l3[0].port(), 0);
        assert_eq!(pool.proxy_count(), 1, "不同目标各占一条");
    }

    /// S6：审计事件名唯一、描述串键序稳定 —— 日志消费方按这两条解析。
    #[test]
    fn tunnel_audit_events_have_stable_shape() {
        let session = "ssh://ops@jump.example.com:22?auth=ref%3Aabc".to_string();
        let cases = [
            (
                TunnelAuditEvent::SessionCreated {
                    session: session.clone(),
                    ssh: "jump.example.com".into(),
                },
                "session.created",
                format!("session={session} ssh=jump.example.com"),
            ),
            (
                TunnelAuditEvent::SessionClosed {
                    session: session.clone(),
                },
                "session.closed",
                format!("session={session}"),
            ),
            (
                TunnelAuditEvent::ForwardReused {
                    conn_id: "G_1".into(),
                    session: session.clone(),
                    remote: "127.0.0.1:5432".into(),
                    port: 50123,
                    holders: 2,
                },
                "forward.reused",
                format!("conn=G_1 session={session} remote=127.0.0.1:5432 port=50123 holders=2"),
            ),
            (
                TunnelAuditEvent::ForwardCreated {
                    conn_id: "G_1".into(),
                    session: None,
                    remote: "127.0.0.1:5432".into(),
                    port: 50124,
                },
                "forward.created",
                "conn=G_1 remote=127.0.0.1:5432 port=50124".to_string(),
            ),
            (
                TunnelAuditEvent::ForwardReleased {
                    label: "ssh".into(),
                    port: 50124,
                    session: None,
                },
                "forward.released",
                "label=ssh port=50124".to_string(),
            ),
            (
                TunnelAuditEvent::ProxyTunnelCreated {
                    proxy: "proxy.example.com:8080".into(),
                    target: "db.example.com:5432".into(),
                    port: 50125,
                    socks: false,
                    has_auth: true,
                },
                "proxy.created",
                "proxy=proxy.example.com:8080 target=db.example.com:5432 port=50125 socks=false auth=yes"
                    .to_string(),
            ),
            (
                TunnelAuditEvent::ProxyTunnelReused {
                    proxy: "proxy.example.com:8080".into(),
                    target: "db.example.com:5432".into(),
                    port: 50125,
                    socks: false,
                    has_auth: true,
                },
                "proxy.reused",
                "proxy=proxy.example.com:8080 target=db.example.com:5432 port=50125 socks=false auth=yes"
                    .to_string(),
            ),
            (
                TunnelAuditEvent::ProxyTunnelClosed { port: 50125 },
                "proxy.closed",
                "port=50125".to_string(),
            ),
            (
                TunnelAuditEvent::Reaped {
                    forwards: 1,
                    proxies: 2,
                    sessions: 1,
                },
                "pool.reaped",
                "forwards=1 proxies=2 sessions=1".to_string(),
            ),
        ];

        let mut names = Vec::new();
        for (event, name, detail) in &cases {
            assert_eq!(event.name(), *name, "事件名必须与约定一致");
            assert_eq!(&event.describe(), detail, "描述串的键序必须稳定");
            names.push(event.name());
        }
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), cases.len(), "事件名必须互不重复");
    }
}
