//! S5c：插件隧道配置源的生产实现（装配层，`workbench`）。
//!
//! `plugin::sidecar::tunnel_host::SshConfigSource` 只声明"把 `ssh_connection_id`
//! 换成 `SshConfig`"这一个缺口；填这个缺口需要**网络档案解析**（`network_configs`
//! / 两层模型 / `auth_configs` 凭据注入），那是 `connection_dialog` 的服务层知识。
//! 所以实现放在装配层（workbench 同时依赖 `plugin` / `engine` / `connection_dialog`），
//! 而 `connection_dialog` 继续守住"不引用特性 crate"的依赖约定。
//!
//! ## 装配口径（一行）
//!
//! ```ignore
//! // 应用启动、tokio runtime 内、`plugin::init_plugin_manager` 之前：
//! workbench::services::plugin_tunnel::ProjectNetworkSshSource::new(
//!     tokio::runtime::Handle::current(),
//!     Some(project_root),
//! )
//! .install(engine::connection_manager::get_connection_manager().clone());
//! ```
//!
//! `install` 之后，插件调 `host.ssh.open_tunnel` 拿到的是**与数据库连接同一张池**
//! 的本地端口（S5b 的 `PluginTunnelHost`），凭据全程留在宿主侧。

use std::sync::Arc;

use connection::config::{ConnectionMethod, SshConfig};
use connection_dialog::services::connection_service::resolve_network_method_with_project;
use plugin::sidecar::tunnel_host::{PluginTunnelHost, SshConfigSource};

/// 用现有网络档案解析插件要的 SSH 连接。
pub struct ProjectNetworkSshSource {
    handle: tokio::runtime::Handle,
    project_path: Option<String>,
}

impl ProjectNetworkSshSource {
    pub fn new(handle: tokio::runtime::Handle, project_path: Option<String>) -> Self {
        Self {
            handle,
            project_path,
        }
    }

    /// 装配 + 注入全局：返回是否注入成功（`false` = 之前已注入过，第一次生效）。
    ///
    /// 注入点用 `plugin::set_ssh_tunnel`（`OnceLock`，重复注入忽略）：装配方拿到的是
    /// `Arc<PluginManager>`，没法在 `init_plugin_manager` 内部改单例，只能走全局。
    pub fn install(self, manager: Arc<engine::connection_manager::ConnectionManager>) -> bool {
        let handle = self.handle.clone();
        let host: Arc<dyn plugin::sidecar::host::HostSshTunnel> = Arc::new(PluginTunnelHost::new(
            manager,
            handle,
            Arc::new(self),
        ));
        plugin::set_ssh_tunnel(host);
        plugin::ssh_tunnel().is_some()
    }
}

impl SshConfigSource for ProjectNetworkSshSource {
    fn resolve(&self, ssh_connection_id: &str) -> Result<SshConfig, String> {
        // 调用发生在 `spawn_blocking` 线程（见 plugin `runtime.rs` 模块头），
        // 这里用构造时保存的 Handle 驱动 async 档案解析是合法姿势。
        let method = self
            .handle
            .block_on(resolve_network_method_with_project(
                Some(ssh_connection_id),
                self.project_path.as_deref(),
            ))
            .map_err(|e| format!("读取网络配置失败：{e}"))?;

        match method {
            Some(ConnectionMethod::Ssh(config)) => Ok(config),
            Some(other) => Err(format!(
                "网络配置 {ssh_connection_id} 不是 SSH 隧道（实际是 {}）——插件隧道只接受 SSH",
                method_kind(&other)
            )),
            None => Err(format!("网络配置 {ssh_connection_id} 不存在或不可读")),
        }
    }
}

/// 错误文案里的类型名（不泄露配置细节）。
fn method_kind(method: &ConnectionMethod) -> &'static str {
    match method {
        ConnectionMethod::Direct => "直连",
        ConnectionMethod::Chain(_) => "协议链",
        ConnectionMethod::Ssh(_) => "SSH",
        ConnectionMethod::Ssl(_) => "SSL",
        ConnectionMethod::HttpProxy(_) => "HTTP 代理",
        ConnectionMethod::SocksProxy(_) => "SOCKS 代理",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一个最小项目库：`.RSmeta/project.db` + `network_configs` 一行。
    fn project_with_network(id: &str, network_type: &str, config: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "rds-plugin-tunnel-src-{}-{}",
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&root);
        let meta = root.join(".RSmeta");
        std::fs::create_dir_all(&meta).expect("mkdir .RSmeta");
        let conn = rusqlite::Connection::open(meta.join("project.db")).expect("open db");
        conn.execute_batch(
            "CREATE TABLE network_configs (id TEXT PRIMARY KEY, name TEXT, network_type TEXT, config TEXT, auth_config_id TEXT);",
        )
        .expect("create table");
        conn.execute(
            "INSERT INTO network_configs (id, name, network_type, config, auth_config_id) VALUES (?1, 't', ?2, ?3, NULL)",
            rusqlite::params![id, network_type, config],
        )
        .expect("insert network config");
        root
    }

    fn ssh_json() -> String {
        r#"{"host":"127.0.0.1","port":22,"username":"tester","auth_type":"password","password":"pw","remote_host":"127.0.0.1","remote_port":5432}"#
            .to_string()
    }

    /// 档案命中 → 解析成 `SshConfig`（含认证，插件拿不到它）。
    #[tokio::test]
    async fn resolves_an_ssh_network_config() {
        let root = project_with_network("P_tunnel_ok", "ssh", &ssh_json());
        let source = ProjectNetworkSshSource::new(
            tokio::runtime::Handle::current(),
            Some(root.to_string_lossy().to_string()),
        );
        let cfg = tokio::task::spawn_blocking(move || source.resolve("P_tunnel_ok"))
            .await
            .expect("blocking 不应 panic")
            .expect("应解析成功");
        assert_eq!(cfg.username, "tester");
        assert_eq!(cfg.remote_port, 5432);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 非 SSH 档案 → 明确拒绝（插件不能拿代理/链当隧道用）。
    #[tokio::test]
    async fn rejects_non_ssh_network_config() {
        let proxy = r#"{"host":"127.0.0.1","port":1080}"#;
        let root = project_with_network("P_tunnel_proxy", "proxy", proxy);
        let source = ProjectNetworkSshSource::new(
            tokio::runtime::Handle::current(),
            Some(root.to_string_lossy().to_string()),
        );
        let err = tokio::task::spawn_blocking(move || source.resolve("P_tunnel_proxy"))
            .await
            .expect("blocking 不应 panic")
            .expect_err("代理档案不能当 SSH 隧道");
        assert!(err.contains("不是 SSH 隧道"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 档案不存在 → 明确原因（不是空配置、不是超时）。
    #[tokio::test]
    async fn missing_network_config_is_reported() {
        let root = std::env::temp_dir().join(format!("rds-plugin-tunnel-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = ProjectNetworkSshSource::new(
            tokio::runtime::Handle::current(),
            Some(root.to_string_lossy().to_string()),
        );
        let err = tokio::task::spawn_blocking(move || source.resolve("P_nope"))
            .await
            .expect("blocking 不应 panic")
            .expect_err("不存在的档案必须报错");
        assert!(err.contains("不存在或不可读"), "{err}");
    }
}
