//! 插件隧道宿主（S5b）：把 `host.ssh.open_tunnel / close_tunnel` 接到连接层的
//! 「纯转发」入口（`connection::chain::open_ssh_forward_for`）。
//!
//! ## 职责边界（这一刀刻意只做适配层）
//!
//! - **解析**（`ssh_connection_id` → `SshConfig`）由外部注入的 [`SshConfigSource`]
//!   负责：网络档案在 `network_configs` / 两层模型里，读它要连接服务层（
//!   `connection_dialog`）与项目上下文——那是装配方的知识，不该塞进插件基础设施。
//!   这条边界也让"凭据 + 代理 + 审计在外层、可外接"的口径落地：插件只声明"用哪条
//!   SSH 连接"，宿主的档案解析、凭据注入、审计全在 source 与连接层内部。
//! - **建转发**交给 `open_ssh_forward_for`：与数据库连接**同一张共享池**，
//!   插件隧道与连接隧道同跳板同目标时复用一条（S3 的语义直接继承）。
//! - **记账**用 `TunnelRegistry`（按 `session_ref`），`close_tunnel` 归还即 drop
//!   租约；共享时最后一个持有者才真正关端口，独占时立刻关。
//!
//! ## 为什么保存 `Handle`
//!
//! `HostApiHandler::handle` 是同步面，而 `dispatch_event` 会把这个方法挪到
//! `spawn_blocking`（见 `runtime.rs` 模块头）。blocking 线程**没有** runtime 上下文，
//! 所以本类型在构造时捕获 `Handle`，`open/close` 里用 `handle.block_on` 驱动 async
//! 建隧道——这是 tokio 允许的唯一合法姿势（在 worker 线程上 block_on 会 panic）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use connection::chain::open_ssh_forward_for;
use connection::config::SshConfig;
use engine::connection_manager::ConnectionManager;

use super::host::{
    HostApiError, HostSshTunnel, SshCloseTunnelParams, SshOpenTunnelParams, SshOpenTunnelResult,
    HOST_SSH_OPEN_TUNNEL,
};

/// `ssh_connection_id` → 可用的 SSH 配置（由装配方注入）。
///
/// 失败返回**人类可读的原因**（插件最终看到的是 `Rejected` + 这段文字），
/// 不要把解析细节（库里有什么、凭据在哪）泄露给插件。
pub trait SshConfigSource: Send + Sync {
    fn resolve(&self, ssh_connection_id: &str) -> Result<SshConfig, String>;
}

/// 闭包版 [`SshConfigSource`]：装配方一行注入用（`FnSshConfigSource(|id| ...)`）。
pub struct FnSshConfigSource<F>(pub F);

impl<F> SshConfigSource for FnSshConfigSource<F>
where
    // 显式高阶生命周期：闭包要对**任意** `&str` 生命周期可调用，
    // 否则 `Arc<dyn SshConfigSource>` 装进去会撞 "not general enough"（编译期已踩）
    F: for<'a> Fn(&'a str) -> Result<SshConfig, String> + Send + Sync,
{
    fn resolve(&self, ssh_connection_id: &str) -> Result<SshConfig, String> {
        (self.0)(ssh_connection_id)
    }
}

/// 插件隧道宿主：一张共享池 + 一张按 `session_ref` 记账的注册表。
pub struct PluginTunnelHost {
    manager: Arc<ConnectionManager>,
    handle: tokio::runtime::Handle,
    source: Arc<dyn SshConfigSource>,
    seq: AtomicU64,
}

impl std::fmt::Debug for PluginTunnelHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginTunnelHost").finish_non_exhaustive()
    }
}

impl PluginTunnelHost {
    /// `handle` 必须是**建隧道那个 runtime** 的句柄（装配时 `Handle::current()`）。
    pub fn new(
        manager: Arc<ConnectionManager>,
        handle: tokio::runtime::Handle,
        source: Arc<dyn SshConfigSource>,
    ) -> Self {
        Self {
            manager,
            handle,
            source,
            seq: AtomicU64::new(0),
        }
    }

    /// 生成 `session_ref`：`sht://plugin/<连接 id>/<毫秒>-<序号>`。
    ///
    /// 连接 id 进引用是为了**审计可追溯**（谁申请的、挂在哪条 SSH 上）；
    /// 毫秒 + 进程内序号保证同一插件多实例并发申请时也不撞。
    fn session_ref(&self, ssh_connection_id: &str) -> String {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        format!("sht://plugin/{ssh_connection_id}/{millis}-{seq}")
    }
}

impl HostSshTunnel for PluginTunnelHost {
    fn open_tunnel(
        &self,
        params: &SshOpenTunnelParams,
    ) -> Result<SshOpenTunnelResult, HostApiError> {
        if params.remote_port == 0 {
            return Err(HostApiError::InvalidParams {
                method: HOST_SSH_OPEN_TUNNEL.to_string(),
                detail: "remote_port 不能为 0".to_string(),
            });
        }
        // 请求固定本地端口：**明确拒绝**，不静默当作「自动分配」。
        // 共享语义是「同一目标共用一个端口」（`open_ssh_forward_for` 命中即返回 existing），
        // 指定端口与复用天然冲突；固定端口还带来越权监听风险。
        if params.local_port.is_some() {
            return Err(HostApiError::Rejected {
                detail: "暂不支持指定 local_port：本地端口由宿主按共享语义分配"
                    .to_string(),
            });
        }
        let ssh_config = self.source.resolve(&params.ssh_connection_id).map_err(|detail| {
            HostApiError::Rejected {
                detail: format!("SSH 连接 {} 不可用：{detail}", params.ssh_connection_id),
            }
        })?;

        let session_ref = self.session_ref(&params.ssh_connection_id);
        let lease = self
            .handle
            .block_on(open_ssh_forward_for(
                &ssh_config,
                &params.remote_host,
                params.remote_port,
                &session_ref,
                Some(self.manager.tunnel_pool()),
            ))
            .map_err(|e| HostApiError::Internal {
                detail: format!("开隧道失败：{e}"),
            })?;
        let local_port = lease.port();

        // 记账在**同一张**注册表上：连接关闭 / 插件归还都走 `take`，谁欠谁清一目了然
        self.handle
            .block_on(self.manager.tunnels().insert(&session_ref, vec![lease]));

        Ok(SshOpenTunnelResult {
            session_ref,
            local_port,
        })
    }

    fn close_tunnel(&self, params: &SshCloseTunnelParams) -> Result<(), HostApiError> {
        let session_ref = params.session_ref.clone();
        self.handle.block_on(async {
            let leases = self.manager.tunnels().take(&session_ref).await;
            // 最后一个租约 drop 才真正关端口（共享语义由 S2/S3 保证）
            drop(leases);
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use connection::known_hosts::HostKeyCheck;

    fn host(source: Arc<dyn SshConfigSource>) -> PluginTunnelHost {
        PluginTunnelHost::new(
            Arc::new(ConnectionManager::new()),
            tokio::runtime::Handle::current(),
            source,
        )
    }

    fn open_params(remote_port: u16) -> SshOpenTunnelParams {
        SshOpenTunnelParams {
            ssh_connection_id: "ssh-prod".into(),
            remote_host: "127.0.0.1".into(),
            remote_port,
            local_port: None,
        }
    }

    /// `remote_port = 0` 是参数错误，不能拿去建隧道（签掉一个无意义连接）。
    #[tokio::test]
    async fn zero_remote_port_is_invalid_params() {
        let host = host(Arc::new(FnSshConfigSource(|_: &str| {
            Err("不该被调用".to_string())
        })));
        let err = tokio::task::spawn_blocking(move || host.open_tunnel(&open_params(0)))
            .await
            .expect("blocking 不应 panic")
            .unwrap_err();
        assert!(matches!(err, HostApiError::InvalidParams { .. }), "{err:?}");
    }

    /// 配置源说"这条 SSH 连接不可用"→ `Rejected` + 原因（不是 Internal / 不是超时）。
    #[tokio::test]
    async fn unavailable_connection_is_rejected() {
        let host = host(Arc::new(FnSshConfigSource(|id: &str| {
            Err(format!("{id} 未找到"))
        })));
        let err = tokio::task::spawn_blocking(move || host.open_tunnel(&open_params(5432)))
            .await
            .expect("blocking 不应 panic")
            .unwrap_err();
        match err {
            HostApiError::Rejected { detail } => assert!(detail.contains("未找到"), "{detail}"),
            other => panic!("期望 Rejected，得到 {other:?}"),
        }
    }

    /// 请求固定本地端口 → `Rejected`（**不**静默改成自动分配）。
    #[tokio::test]
    async fn fixed_local_port_is_rejected() {
        let host = host(Arc::new(FnSshConfigSource(|_: &str| {
            Err("不该被调用".to_string())
        })));
        let mut p = open_params(5432);
        p.local_port = Some(15432);
        let err = tokio::task::spawn_blocking(move || host.open_tunnel(&p))
            .await
            .expect("blocking 不应 panic")
            .unwrap_err();
        match err {
            HostApiError::Rejected { detail } => assert!(detail.contains("local_port"), "{detail}"),
            other => panic!("期望 Rejected，得到 {other:?}"),
        }
    }

    /// 归还一个**不存在**的引用：幂等成功（崩溃重启后重复归还不该报错）。
    #[tokio::test]
    async fn closing_an_unknown_tunnel_is_idempotent() {
        let host = host(Arc::new(FnSshConfigSource(|_: &str| {
            Err("不该被调用".to_string())
        })));
        tokio::task::spawn_blocking(move || {
            host.close_tunnel(&SshCloseTunnelParams {
                session_ref: "sht://plugin/ssh-prod/1-0".into(),
            })
        })
        .await
        .expect("blocking 不应 panic")
        .expect("重复归还必须成功");
    }

    /// 配置源给了一个连不上的地址：错误必须以 `Internal` 如实上抛（含"开隧道失败"），
    /// 让插件/宿主日志能看出是网络问题而不是参数问题。
    #[tokio::test]
    async fn unreachable_tunnel_reports_internal() {
        let host = host(Arc::new(FnSshConfigSource(|_: &str| {
            Ok(SshConfig {
                host: "127.0.0.1".into(),
                // 绑定后立刻放掉：拿到的端口上没有 SSH 服务，握手必失败
                port: 1,
                username: "tester".into(),
                auth: connection::config::SshAuth::Password {
                    password: "pw".into(),
                },
                remote_host: "127.0.0.1".into(),
                remote_port: 5432,
                local_port: 0,
                timeout_secs: 5,
                host_key_check: HostKeyCheck::AllowUnknown,
            })
        })));
        let err = tokio::task::spawn_blocking(move || host.open_tunnel(&open_params(5432)))
            .await
            .expect("blocking 不应 panic")
            .unwrap_err();
        match err {
            HostApiError::Internal { detail } => {
                assert!(detail.contains("开隧道失败"), "{detail}")
            }
            other => panic!("期望 Internal，得到 {other:?}"),
        }
    }
}
