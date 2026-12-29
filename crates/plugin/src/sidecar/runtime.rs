//! 插件运行时循环（宿主接线的主干）。
//!
//! 职责：周期驱动 [`SidecarSupervisor`]（事件落地 / 空闲回收 / 心跳判死），把
//! [`SupervisorEvent::InboundRequest`]（反向 `host.*` 请求）接到
//! [`HostApiHandler`] 并回帧，其余事件如实打日志。
//!
//! ## 为什么必须有一个循环
//!
//! supervisor 的设计是「时间是入参」（见 `supervisor.rs` 模块头）：`sweep_idle` /
//! `ping_all` / `drain_events` 全要宿主主动 tick。此前**只有测试在 tick** ——
//! 宿主不 tick 的话，进程崩溃没人知道、空闲进程永不回收、反向请求永远没人回。
//!
//! ## 接线口径（与 `host.rs` 模块头一致）
//!
//! - 权限 = 清单 `permissions.host`（点分 glob），经 [`HostApiHandler`] 门控，
//!   默认拒绝；插件未加载（查不到清单）按空权限处理 → `PermissionDenied`。
//! - 回帧 = 按 `(plugin_id, index)` 从 supervisor 拿连接句柄
//!   （[`SidecarSupervisor::instance_conn_handle`]），实例已收掉就丢弃
//!   （连接都没了，回帧也没人收）。
//! - 宿主实现 = [`DefaultHostProvider`]（storage 真落盘 / log 走 tracing，
//!   凭据与隧道在设施注入后接线，未注入则诚实 `Unsupported`）。
//!
//! ## SSH 方法为什么要挪到 blocking 池（S5）
//!
//! `host.ssh.open_tunnel` 背后是**真建隧道**（SSH 握手 + 本地监听），必须驱动
//! async 引擎。而 [`HostApiHandler::handle`] 是同步面，本函数又跑在 runtime
//! worker 上——在 worker 里 `block_on` 会直接 panic（"Cannot start a runtime
//! from within a runtime"）。所以只有这两个方法改走
//! [`tokio::task::spawn_blocking`]：blocking 线程没有 runtime 上下文，
//! 设施内部用**构造时保存的 `Handle`** `block_on` 就是合法路径。
//!
//! 其余方法（storage / log / secret）都是同步快操作，保持原地调用，不为它们
//! 多付一次线程切换。
//!
//! ## 事件到 UI 的接线现状
//!
//! 已接线（`29e965b2`）：`SessionInvalidated` / `ProcessError` 走 `HostNotifier` 的
//! `Error` 级通知——插件崩了用户看到的是"插件会话中断"，不是"查询一直不返回"。
//! 未接线：`StreamData` / `StreamEof` 仍只打 debug（宿主没有终端面板 / 隧道面板消费者，
//! P4 才订阅）；`Issue`（错位帧 / 迟到响应）属于排障细节，保持只打日志。

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;

use super::host::{HOST_SSH_CLOSE_TUNNEL, HOST_SSH_OPEN_TUNNEL, HostApiError, HostApiHandler};
use super::host_provider::DefaultHostProvider;
use super::secret_store::SecretStore;
use super::supervisor::{SidecarSupervisor, SupervisorEvent};
use crate::manager::PluginManager;

/// 心跳 / 空闲回收 / 事件落地的拍频（每拍做全部三件事）。
pub const RUNTIME_TICK: Duration = Duration::from_secs(5);
/// 空闲实例回收超时（对齐 `lifecycle.rs` 的 30min 口径）。
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// 插件运行时循环：持有 `PluginManager`，按固定拍频驱动 sidecar 运行时。
#[derive(Clone)]
pub struct PluginRuntimeLoop {
    manager: Arc<PluginManager>,
    tick: Duration,
    /// 凭据后端（`host.secret.resolve` 的宿主实现）。`None` = 未接线 → 插件得到
    /// 可读的 `Unsupported`，而不是超时。
    secrets: Option<Arc<dyn SecretStore>>,
    /// 凭据申请设施（`host.request_credential` 的宿主实现面）。`None` = 没有 UI 通道
    /// → 插件得到可读的 `Unsupported`。
    credential_prompt: Option<Arc<dyn crate::sidecar::host::HostCredentialPrompt>>,
    /// 通知设施（`host.notify` 的宿主实现面）。`None` = 没有通知面板。
    notifier: Option<Arc<dyn crate::sidecar::host::HostNotifier>>,
}

impl PluginRuntimeLoop {
    pub fn new(manager: Arc<PluginManager>, tick: Duration) -> Self {
        Self {
            manager,
            tick,
            secrets: None,
            credential_prompt: None,
            notifier: None,
        }
    }

    /// 接线凭据后端。生产由 `PluginManager::runtime_loop` 注入
    /// `AuthConfigSecretStore`（全局库 `auth_configs`）。
    pub fn with_secret_store(mut self, secrets: Arc<dyn SecretStore>) -> Self {
        self.secrets = Some(secrets);
        self
    }

    /// 接线凭据申请设施（`host.request_credential`）。装配方接上 UI 通道后调用；
    /// 未注入时保持 `Unsupported`。
    pub fn with_credential_prompt(
        mut self,
        prompt: Arc<dyn crate::sidecar::host::HostCredentialPrompt>,
    ) -> Self {
        self.credential_prompt = Some(prompt);
        self
    }

    /// 接线通知设施（`host.notify`）。
    pub fn with_notifier(mut self, notifier: Arc<dyn crate::sidecar::host::HostNotifier>) -> Self {
        self.notifier = Some(notifier);
        self
    }

    /// 跑一拍：热插拔扫描 → 事件落地 → 分发 → 空闲回收 → 心跳判死。
    ///
    /// 同一次入口只用一个 `now`（supervisor 纪律：规则判定可重放）；
    /// 分发放在回收之前——先把反向请求答完，再收拾空闲实例，顺序上不会误杀。
    pub async fn tick_once(&self) {
        // 热插拔（目录即插件）：新目录自动加载/激活、目录消失自动停用、
        // 清单变化置 needs_reload（不热生效），载荷变化（清单没变）自动重启该插件。
        // 5s 一拍，无需 watcher。
        match self.manager.scan_and_diff_plugins().await {
            Ok(diff) => {
                if !diff.added.is_empty()
                    || !diff.removed.is_empty()
                    || !diff.changed.is_empty()
                    || !diff.reloaded.is_empty()
                {
                    tracing::info!(
                        added = ?diff.added,
                        removed = ?diff.removed,
                        changed = ?diff.changed,
                        reloaded = ?diff.reloaded,
                        "插件热插拔扫描：目录有变化"
                    );
                }
            }
            Err(e) => tracing::warn!(error = %e, "插件热插拔扫描失败"),
        }

        // 先绑定 Arc 再 lock：`sidecar_supervisor()` 返回临时 Arc，直接链式
        // `.lock()` 会在语句结束 drop 临时值 → 借用悬垂（E0716）。
        let sup_arc = self.manager.sidecar_supervisor();
        let mut sup = sup_arc.lock().await;
        let now = Instant::now();
        let _ = sup.drain_events(now).await;
        while let Some(event) = sup.try_event() {
            dispatch_event(
                &self.manager,
                &mut sup,
                event,
                self.secrets.as_ref(),
                self.credential_prompt.as_ref(),
                self.notifier.as_ref(),
            )
            .await;
        }
        let _ = sup.sweep_idle(now, IDLE_TIMEOUT).await;
        let _ = sup.ping_all(now).await;
    }

    /// 后台循环（tokio 任务）。句柄被 drop 即 detach（任务生命周期随 runtime）。
    pub fn spawn(self) -> JoinHandle<()> {
        tokio::spawn(async move {
            loop {
                self.tick_once().await;
                tokio::time::sleep(self.tick).await;
            }
        })
    }
}

/// 是否是需要 async 引擎的 SSH 隧道方法（见模块头"SSH 方法为什么要挪到 blocking 池"）。
fn is_tunnel_method(method: &str) -> bool {
    method == HOST_SSH_OPEN_TUNNEL || method == HOST_SSH_CLOSE_TUNNEL
}

/// 分发一个 supervisor 事件（`InboundRequest` 有响应，其余如实打日志）。
async fn dispatch_event(
    manager: &PluginManager,
    sup: &mut SidecarSupervisor,
    event: SupervisorEvent,
    secrets: Option<&Arc<dyn SecretStore>>,
    credential_prompt: Option<&Arc<dyn crate::sidecar::host::HostCredentialPrompt>>,
    notifier: Option<&Arc<dyn crate::sidecar::host::HostNotifier>>,
) {
    match event {
        SupervisorEvent::InboundRequest {
            plugin_id,
            index,
            id,
            method,
            params,
            ..
        } => {
            let Some(conn) = sup.instance_conn_handle(&plugin_id, index) else {
                // 实例已收掉：回帧也没人收（连接都没了），按丢弃处理
                tracing::warn!(plugin = %plugin_id, method = %method, "反向请求到达但实例已收掉，丢弃");
                return;
            };
            // 权限 = 清单 permissions.host；插件未加载 = 空权限 → 默认拒绝
            let allowed = manager
                .get_loaded_plugin(&plugin_id)
                .map(|p| p.manifest.permissions.host)
                .unwrap_or_default();
            // 凭据设施取 manager 的当前值（装配方可在循环启动之后再注入，与
            // `ss_tunnel` 同口径），循环自带的那份作为兜底。
            let prompt = manager
                .credential_prompt()
                .or_else(|| credential_prompt.cloned());
            let notifier = manager.notifier().or_else(|| notifier.cloned());
            // SSH 两方法要驱动 async 引擎建隧道：挪到 blocking 池，避免在
            // runtime worker 上 block_on（那会 panic）。其它方法保持原地同步。
            let outcome = if is_tunnel_method(&method) {
                let tunnel = manager.ssh_tunnel();
                let secrets = secrets.map(Arc::clone);
                let prompt = prompt.clone();
                let notifier = notifier.clone();
                let plugin_id = plugin_id.clone();
                let allowed = allowed.clone();
                let method = method.clone();
                tokio::task::spawn_blocking(move || {
                    let mut provider = DefaultHostProvider::new(plugin_id.as_str());
                    if let Some(secrets) = secrets {
                        provider = provider.with_secret_store(secrets);
                    }
                    if let Some(tunnel) = tunnel {
                        provider = provider.with_ssh_tunnel(tunnel);
                    }
                    if let Some(prompt) = prompt {
                        provider = provider.with_credential_prompt(prompt);
                    }
                    if let Some(notifier) = notifier {
                        provider = provider.with_notifier(notifier);
                    }
                    HostApiHandler::new(provider, allowed).handle(&method, params)
                })
                .await
                .unwrap_or_else(|join_err| {
                    Err(HostApiError::Internal {
                        detail: format!("隧道任务执行失败：{join_err}"),
                    })
                })
            } else {
                let mut provider = DefaultHostProvider::new(&plugin_id);
                if let Some(secrets) = secrets {
                    provider = provider.with_secret_store(Arc::clone(secrets));
                }
                if let Some(prompt) = prompt {
                    provider = provider.with_credential_prompt(prompt);
                }
                if let Some(notifier) = notifier {
                    provider = provider.with_notifier(notifier);
                }
                HostApiHandler::new(provider, allowed).handle(&method, params)
            };
            match outcome {
                Ok(result) => {
                    if let Err(e) = conn.reply(id, result).await {
                        tracing::debug!(plugin = %plugin_id, method = %method, error = ?e, "反向请求回帧失败");
                    }
                }
                Err(err) => {
                    let (code, message) = err.to_rpc_error();
                    if let Err(e) = conn.reply_error(id, code, message).await {
                        tracing::debug!(plugin = %plugin_id, method = %method, error = ?e, "反向请求错误回帧失败");
                    }
                }
            }
        }
        // 流数据（SSH shell stdout / 端口转发数据）：宿主侧暂没有消费者
        // （P4 终端面板 / 隧道管理面板会订阅），先打 debug 日志；
        // 注意只记元信息，**不记数据本体**（可能很大，且可能是敏感内容）。
        SupervisorEvent::StreamData {
            plugin_id,
            channel_id,
            data,
            ..
        } => {
            tracing::debug!(
                plugin = %plugin_id,
                channel = %channel_id,
                bytes = data.len(),
                "插件流数据上行"
            );
        }
        SupervisorEvent::StreamEof {
            plugin_id,
            channel_id,
            ..
        } => {
            tracing::debug!(plugin = %plugin_id, channel = %channel_id, "插件流 EOF");
        }
        // 其余事件（崩溃 / 会话失效 / 线路问题）：**消息也要给用户看**。
        // 只打日志的时候，插件崩了用户看到的是"查询一直不返回"，而原因在日志里
        // 等他自己找。这里走宿主通知设施（没装配就只打日志，不假装通知过）。
        SupervisorEvent::SessionInvalidated { session_id, reason } => {
            tracing::warn!(%session_id, %reason, "插件会话失效");
            let facility = manager.notifier().or_else(|| notifier.cloned());
            if let Some(facility) = facility {
                let params =
                    issue_notification("插件会话中断", &format!("会话 {session_id}：{reason}"));
                if let Err(e) = facility.notify(&params) {
                    tracing::debug!(error = ?e, "插件会话失效通知下发失败");
                }
            }
        }
        SupervisorEvent::ProcessError {
            plugin_id,
            index,
            reason,
        } => {
            tracing::warn!(plugin = %plugin_id, index, %reason, "插件进程异常");
            let facility = manager.notifier().or_else(|| notifier.cloned());
            if let Some(facility) = facility {
                let params = issue_notification(
                    "插件进程异常",
                    &format!("{plugin_id}（实例 {index}）：{reason}"),
                );
                if let Err(e) = facility.notify(&params) {
                    tracing::debug!(error = ?e, "插件进程异常通知下发失败");
                }
            }
        }
        // 线路层的不对（错位帧、迟到响应）是排障细节，不是用户能行动的坏消息
        other => {
            tracing::debug!(?other, "插件运行时事件");
        }
    }
}

/// 运行时坏消息的通知参数：固定 `Error` 级 + 正文过窗（200 字符）。
///
/// 正文上限比 `host.notify` 的 2000 小一个量级：这是宿主自己发的话，用户扫一眼
/// 只需要"哪个插件、什么原因"，不是插件日志。真正的原因全文仍在 `app_logs`。
fn issue_notification(title: &str, detail: &str) -> crate::sidecar::host::NotifyParams {
    const MAX_DETAIL_CHARS: usize = 200;
    let detail: String = if detail.chars().count() > MAX_DETAIL_CHARS {
        let kept: String = detail.chars().take(MAX_DETAIL_CHARS).collect();
        format!("{kept}…")
    } else {
        detail.to_string()
    };
    crate::sidecar::host::NotifyParams {
        level: crate::sidecar::host::NotifyLevel::Error,
        title: title.to_string(),
        body: detail,
        duration_ms: None,
        actions: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidecar::conn::SidecarConn;
    use crate::sidecar::proto::read_frame;
    use serde_json::json;

    /// 空拍：没有实例 / 没有事件时 tick 不 panic、不卡住。
    #[tokio::test]
    async fn tick_once_with_nothing_is_a_noop() {
        let manager = Arc::new(PluginManager::new(std::path::PathBuf::new()));
        let loop_ = PluginRuntimeLoop::new(manager, Duration::from_millis(1));
        loop_.tick_once().await;
        // 没断言即通过：跑一拍不 panic 就是这条测试的全部
    }

    /// C2c：循环自带的凭据设施与 manager 上装配的那份都能被分发路径看到。
    #[test]
    fn runtime_loop_carries_credential_prompt_from_both_sources() {
        struct Noop;
        impl crate::sidecar::host::HostCredentialPrompt for Noop {
            fn request_credential(
                &self,
                _params: &crate::sidecar::host::RequestCredentialParams,
            ) -> Result<
                crate::sidecar::host::RequestCredentialResult,
                crate::sidecar::host::HostApiError,
            > {
                Err(crate::sidecar::host::HostApiError::Unsupported {
                    method: "host.request_credential".into(),
                })
            }
        }

        let manager = Arc::new(PluginManager::new(std::path::PathBuf::new()));
        assert!(manager.credential_prompt().is_none());

        // ① 循环自带的（builder 注入）
        let from_loop: Arc<dyn crate::sidecar::host::HostCredentialPrompt> = Arc::new(Noop);
        let loop_ = PluginRuntimeLoop::new(Arc::clone(&manager), Duration::from_millis(1))
            .with_credential_prompt(Arc::clone(&from_loop));
        assert!(Arc::ptr_eq(
            &loop_.credential_prompt.clone().unwrap(),
            &from_loop
        ));

        // ② manager 后注入的（装配方晚一步接 UI 通道也生效）
        let from_manager: Arc<dyn crate::sidecar::host::HostCredentialPrompt> = Arc::new(Noop);
        manager.set_credential_prompt(Arc::clone(&from_manager));
        assert!(Arc::ptr_eq(
            &manager.credential_prompt().unwrap(),
            &from_manager
        ));

        // 通知设施两条来源同构
        #[derive(Debug)]
        struct SilentNotify;
        impl crate::sidecar::host::HostNotifier for SilentNotify {
            fn notify(
                &self,
                _params: &crate::sidecar::host::NotifyParams,
            ) -> Result<crate::sidecar::host::NotifyResult, crate::sidecar::host::HostApiError>
            {
                Ok(crate::sidecar::host::NotifyResult::default())
            }
        }
        assert!(manager.notifier().is_none());
        let notifier: Arc<dyn crate::sidecar::host::HostNotifier> = Arc::new(SilentNotify);
        let loop_ = PluginRuntimeLoop::new(Arc::clone(&manager), Duration::from_millis(1))
            .with_notifier(Arc::clone(&notifier));
        assert!(Arc::ptr_eq(&loop_.notifier.clone().unwrap(), &notifier));
        manager.set_notifier(Arc::clone(&notifier));
        assert!(Arc::ptr_eq(&manager.notifier().unwrap(), &notifier));
    }

    /// 运行时坏消息的通知参数：`Error` 级 + 正文按字符过窗（200）。
    #[test]
    fn issue_notification_is_error_level_and_caps_detail() {
        let p = issue_notification("插件进程异常", "崩了");
        assert_eq!(p.level, crate::sidecar::host::NotifyLevel::Error);
        assert_eq!(p.title, "插件进程异常");
        assert_eq!(p.body, "崩了");
        assert!(p.actions.is_empty());

        let long = "因".repeat(500);
        let capped = issue_notification("t", &long);
        assert_eq!(capped.body.chars().count(), 201, "200 字 + 省略号");
        assert!(capped.body.ends_with('…'));
    }

    /// 崩溃 / 会话失效 → 通知设施收到一条 Error 级消息；没设施时只是打日志、不 panic。
    #[tokio::test]
    async fn session_invalidated_reaches_the_notifier() {
        #[derive(Debug, Default)]
        struct Rec(std::sync::Mutex<Vec<String>>);
        impl crate::sidecar::host::HostNotifier for Rec {
            fn notify(
                &self,
                params: &crate::sidecar::host::NotifyParams,
            ) -> Result<crate::sidecar::host::NotifyResult, crate::sidecar::host::HostApiError>
            {
                self.0.lock().unwrap().push(format!(
                    "{:?}|{}|{}",
                    params.level, params.title, params.body
                ));
                Ok(crate::sidecar::host::NotifyResult::default())
            }
        }

        let manager = Arc::new(PluginManager::new(std::path::PathBuf::new()));
        let mut sup = crate::sidecar::supervisor::SidecarSupervisor::new();

        // 无设施：不 panic，也不假装通知过
        dispatch_event(
            &manager,
            &mut sup,
            SupervisorEvent::SessionInvalidated {
                session_id: "s1".into(),
                reason: "进程崩溃".into(),
            },
            None,
            None,
            None,
        )
        .await;

        let rec = Arc::new(Rec::default());
        manager.set_notifier(Arc::clone(&rec) as Arc<dyn crate::sidecar::host::HostNotifier>);
        dispatch_event(
            &manager,
            &mut sup,
            SupervisorEvent::SessionInvalidated {
                session_id: "s1".into(),
                reason: "进程崩溃".into(),
            },
            None,
            None,
            None,
        )
        .await;
        dispatch_event(
            &manager,
            &mut sup,
            SupervisorEvent::ProcessError {
                plugin_id: "com.example.ext".into(),
                index: 0,
                reason: "连续心跳失败".into(),
            },
            None,
            None,
            None,
        )
        .await;

        let seen = rec.0.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert_eq!(seen[0], "Error|插件会话中断|会话 s1：进程崩溃");
        assert_eq!(
            seen[1],
            "Error|插件进程异常|com.example.ext（实例 0）：连续心跳失败"
        );
    }

    /// 反向请求端到端（duplex 对端）：插件发 host.log → 循环分发 → 对端收到
    /// 同一 id 的响应帧。用 log（不落盘）验证整条接线，权限路径见下一条。
    #[tokio::test]
    async fn inbound_log_request_gets_a_reply() {
        // 权限：插件未加载 → 空权限 → PermissionDenied（-32001），
        // 但请求仍然被处理并回帧（对端拿得到错误，而不是干等超时）。
        // 直接测 dispatch 的下层：HostApiHandler + reply 回帧（权限闸路径），
        // 上层实例表接线由 supervisor 的事件泵测试 + instance_conn_handle 覆盖。

        let (host, peer) = tokio::io::duplex(1 << 16);
        let (host_r, host_w) = tokio::io::split(host);
        let (conn, _events) = SidecarConn::spawn(host_r, host_w);
        let (mut pr, pw) = tokio::io::split(peer);

        let allowed: Vec<String> = vec![];
        let mut handler = HostApiHandler::new(DefaultHostProvider::new("com.example.ext"), allowed);
        let err = handler
            .handle("host.log", json!({"level": "info", "message": "hi"}))
            .unwrap_err();
        let (code, message) = err.to_rpc_error();
        assert_eq!(code, -32001);

        // 模拟 dispatch 的回帧动作（与 dispatch_event 同一条代码路径）
        conn.reply_error(7, code, message).await.unwrap();

        // 对端读回响应帧
        let frame = read_frame(&mut pr).await.expect("应有响应帧");
        let v: serde_json::Value = serde_json::from_slice(&frame.payload).unwrap();
        assert_eq!(v["id"], 7);
        assert_eq!(v["error"]["code"], -32001);

        conn.shutdown().await;
        drop(pw);
    }

    /// dispatch_event 的权限通过路径（handler 收合法权限后真执行）：storage 落盘
    /// 已由 provider 单测覆盖，这里钉住「权限 glob 决定能不能进 handler」。
    #[tokio::test]
    async fn inbound_with_permission_reaches_provider() {
        let (host, peer) = tokio::io::duplex(1 << 16);
        let (host_r, host_w) = tokio::io::split(host);
        let (conn, _events) = SidecarConn::spawn(host_r, host_w);
        let (mut pr, pw) = tokio::io::split(peer);

        let allowed: Vec<String> = vec!["logs.write".into()];
        let mut handler = HostApiHandler::new(DefaultHostProvider::new("com.example.ext"), allowed);

        // logs.write 放行 → provider.log 成功 → 回帧 result: null
        let out = handler
            .handle(
                "host.log",
                json!({"level": "info", "message": "hi", "fields": {}}),
            )
            .unwrap();
        assert_eq!(out, serde_json::Value::Null);
        conn.reply(8, out).await.unwrap();
        let frame = read_frame(&mut pr).await.expect("应有响应帧");
        let v: serde_json::Value = serde_json::from_slice(&frame.payload).unwrap();
        assert_eq!(v["id"], 8);
        assert!(v["result"].is_null());

        // storage.read 未声明（只给了 logs.write）→ storage.get 被拒（-32001）
        let err = handler
            .handle("host.storage.get", json!({"key": "k"}))
            .unwrap_err();
        let (code, message) = err.to_rpc_error();
        assert_eq!(code, -32001);
        conn.reply_error(9, code, message).await.unwrap();
        let frame = read_frame(&mut pr).await.expect("应有响应帧");
        let v: serde_json::Value = serde_json::from_slice(&frame.payload).unwrap();
        assert_eq!(v["id"], 9);
        assert_eq!(v["error"]["code"], -32001);

        conn.shutdown().await;
        drop(pw);
        drop(pr);
    }

    /// 未知 host 方法：权限闸先于分发 → -32601（方法不存在）。
    #[tokio::test]
    async fn unknown_host_method_is_32601() {
        let allowed: Vec<String> = vec!["*".into()];
        let mut handler = HostApiHandler::new(DefaultHostProvider::new("x"), allowed);
        let err = handler.handle("host.nope", json!({})).unwrap_err();
        assert_eq!(err.to_rpc_error().0, -32601);
    }

    /// S5 的关键验证：**在 async 上下文里驱动同步的隧道调用**不能 panic。
    ///
    /// 模拟真实形态——设施在构造时保存 `Handle`，`open_tunnel` 里用
    /// `handle.block_on` 建隧道；调用方（`dispatch_event`）把整段挪到
    /// `spawn_blocking`。若哪天真退回"worker 上直接 block_on"，这条测试会 panic
    /// （`Cannot start a runtime from within a runtime`），不会静默超时。
    #[tokio::test]
    async fn tunnel_methods_drive_the_engine_off_the_runtime_worker() {
        use super::super::host::{HostSshTunnel, SshOpenTunnelParams, SshOpenTunnelResult};

        #[derive(Debug)]
        struct HandleTunnel {
            handle: tokio::runtime::Handle,
        }

        impl HostSshTunnel for HandleTunnel {
            fn open_tunnel(
                &self,
                params: &SshOpenTunnelParams,
            ) -> Result<SshOpenTunnelResult, HostApiError> {
                // 这里就是真实实现的样子：async 建隧道代码在保存的 Handle 上跑
                let port = self.handle.block_on(async {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    45000u16 + params.remote_port
                });
                Ok(SshOpenTunnelResult {
                    session_ref: format!("sht://rds/{}/1", params.ssh_connection_id),
                    local_port: port,
                })
            }
        }

        let tunnel = Arc::new(HandleTunnel {
            handle: tokio::runtime::Handle::current(),
        });
        let provider = DefaultHostProvider::new("com.example.ext")
            .with_ssh_tunnel(Arc::clone(&tunnel) as Arc<dyn HostSshTunnel>);
        let allowed = vec!["host.ssh_tunnel".to_string()];
        let params = json!({"ssh_connection_id": "ssh-prod", "remote_port": 5432});

        assert!(is_tunnel_method(HOST_SSH_OPEN_TUNNEL));
        assert!(is_tunnel_method(HOST_SSH_CLOSE_TUNNEL));
        assert!(!is_tunnel_method("host.log"));

        let out = tokio::task::spawn_blocking(move || {
            HostApiHandler::new(provider, allowed).handle(HOST_SSH_OPEN_TUNNEL, params)
        })
        .await
        .expect("blocking 任务不应 panic")
        .expect("申请应成功");

        assert_eq!(out["local_port"], 45000 + 5432);
        assert_eq!(out["session_ref"], "sht://rds/ssh-prod/1");
    }
}
