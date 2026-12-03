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

/// 当前项目路径的可变槽（C7a）。
///
/// 为什么需要它：`plugin::set_ssh_tunnel` 是 `OnceLock`，**装配只能发生一次**；
/// 而 `P_` / `GP_` 前缀的网络档案必须带 `project_path` 才解得开（`None` 直接 `Ok(None)`
/// + warn）。启动时通常还没有打开项目 → 若把路径冻结在装配那一刻，插件在项目里
/// 发起的隧道永远解析不到档案。
///
/// 所以装配方保留一个 [`ProjectPathSlot`]，项目切换时 `set(...)` 一下；
/// 隧道源每次 `resolve` 都读槽的当前值。
#[derive(Clone, Default)]
pub struct ProjectPathSlot(Arc<std::sync::RwLock<Option<String>>>);

impl ProjectPathSlot {
    pub fn new(path: Option<String>) -> Self {
        Self(Arc::new(std::sync::RwLock::new(path)))
    }

    /// 切项目 / 关项目时更新（`None` = 关掉了项目，只剩全局档案可用）。
    pub fn set(&self, path: Option<String>) {
        match self.0.write() {
            Ok(mut guard) => *guard = path,
            Err(poisoned) => {
                // 读侧只做 clone，不会 panic；中毒就照常覆盖，别把切换永久卡死。
                *poisoned.into_inner() = path;
            }
        }
    }

    pub fn snapshot(&self) -> Option<String> {
        match self.0.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }
}

/// 已装配的路径槽（C7b）：装配只能一次（`OnceLock`），项目切换得靠这个句柄。
static ACTIVE_PROJECT_SLOT: std::sync::OnceLock<ProjectPathSlot> = std::sync::OnceLock::new();

/// 装配并登记路径槽（app 启动时调用一次）。
///
/// 与 [`ProjectNetworkSshSource::install`] 的差别只有一处：这里把槽留在全局，
/// 之后任何 crate 都能用 [`set_active_project_path`] 切项目，而不用重新装配。
pub fn install_shared(
    handle: tokio::runtime::Handle,
    project_path: Option<String>,
    manager: Arc<engine::connection_manager::ConnectionManager>,
) -> bool {
    let (source, slot) = ProjectNetworkSshSource::new_shared(handle, project_path);
    // 已登记过就复用旧槽：重复装配不生效（与 SSH_TUNNEL 的 OnceLock 同口径），
    // 但旧槽必须仍是"源正在读的那一份"，否则切项目会切到空气里。
    let registered = ACTIVE_PROJECT_SLOT.get_or_init(|| slot.clone());
    if !std::ptr::eq(registered, &slot) {
        registered.set(slot.snapshot());
    }
    source.install(manager)
}

/// 切项目 / 关项目时更新插件隧道要用的项目路径。返回 `false` = 装配还没发生。
pub fn set_active_project_path(path: Option<String>) -> bool {
    match ACTIVE_PROJECT_SLOT.get() {
        Some(slot) => {
            slot.set(path);
            true
        }
        None => false,
    }
}

/// 当前生效的项目路径（诊断用）。
pub fn active_project_path() -> Option<String> {
    ACTIVE_PROJECT_SLOT.get().and_then(|s| s.snapshot())
}

/// 项目根变化的**统一同步点**（C7c）：与 `analysis_bases::sync` 并列调用。
///
/// 各调用点传 `Option<&Path>`，这里统一转成字符串（`lossy`：Windows 路径可能是
/// 非 UTF-8，但网络档案解析本来也按字符串比对目录，宁可保真度略降也不静默丢路径）。
pub fn sync_active_project_root(root: Option<&std::path::Path>) {
    set_active_project_path(root.map(|p| p.to_string_lossy().to_string()));
}

/// 用现有网络档案解析插件要的 SSH 连接。
pub struct ProjectNetworkSshSource {
    handle: tokio::runtime::Handle,
    project_path: ProjectPathSlot,
}

impl ProjectNetworkSshSource {
    /// 路径固定版（测试 / 单项目宿主）。
    pub fn new(handle: tokio::runtime::Handle, project_path: Option<String>) -> Self {
        Self {
            handle,
            project_path: ProjectPathSlot::new(project_path),
        }
    }

    /// 装配版：返回"源 + 路径槽"，槽留给项目切换时更新（见 [`ProjectPathSlot`]）。
    pub fn new_shared(
        handle: tokio::runtime::Handle,
        project_path: Option<String>,
    ) -> (Self, ProjectPathSlot) {
        let slot = ProjectPathSlot::new(project_path);
        (
            Self {
                handle,
                project_path: slot.clone(),
            },
            slot,
        )
    }

    /// 当前生效的项目路径（诊断 / 测试用）。
    pub fn project_path(&self) -> Option<String> {
        self.project_path.snapshot()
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
        // 注意：这里的入参是**单个 SSH 档案 id**（插件侧 `HostSshTunnel` 契约按档案
        // 要 SSH 配置），不是连接的 `network_refs` 有序串——所以有意继续走单值解析，
        // 不接 `resolve_network_method_from_refs`（决策 #136 只改「连接 → 链」的入口）。
        // 调用发生在 `spawn_blocking` 线程（见 plugin `runtime.rs` 模块头），
        // 这里用构造时保存的 Handle 驱动 async 档案解析是合法姿势。
        let method = self
            .handle
            .block_on(resolve_network_method_with_project(
                Some(ssh_connection_id),
                self.project_path.snapshot().as_deref(),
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

    // ---- C7a：动态项目路径槽 ----

    #[tokio::test]
    async fn project_path_slot_is_shared_with_the_source() {
        let (source, slot) = ProjectNetworkSshSource::new_shared(
            tokio::runtime::Handle::current(),
            Some("/old".into()),
        );
        assert_eq!(source.project_path().as_deref(), Some("/old"));

        slot.set(Some("/new".into()));
        assert_eq!(
            source.project_path().as_deref(),
            Some("/new"),
            "装配后切换项目必须被源读到（OnceLock 只能装配一次）"
        );
        assert_eq!(slot.snapshot().as_deref(), Some("/new"));

        slot.set(None);
        assert_eq!(source.project_path(), None, "关闭项目后只剩全局档案");
    }

    /// 槽更新后，`resolve` 真的走新路径：旧项目里没有这条档案 → 报"不存在"，    /// 切到有它的项目 → 解析成功。这是"装配一次、项目可切"的闭环验证。
    #[tokio::test]
    async fn resolve_follows_the_slot_after_project_switch() {
        let bare = std::env::temp_dir().join(format!("rds-plugin-tunnel-bare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&bare);
        let populated = project_with_network("P_switch", "ssh", &ssh_json());

        let (source, slot) = ProjectNetworkSshSource::new_shared(
            tokio::runtime::Handle::current(),
            Some(bare.to_string_lossy().to_string()),
        );
        let before = {
            let src_handle = source_handle_probe(&source);
            tokio::task::spawn_blocking(move || src_handle())
                .await
                .expect("blocking 不应 panic")
                .expect_err("旧项目里没有这条档案")
        };
        assert!(before.contains("不存在或不可读"), "{before}");

        slot.set(Some(populated.to_string_lossy().to_string()));
        let after = {
            let src_handle = source_handle_probe(&source);
            tokio::task::spawn_blocking(move || src_handle())
                .await
                .expect("blocking 不应 panic")
                .expect("切到有档案的项目后应解析成功")
        };
        assert_eq!(after.username, "tester");

        let _ = std::fs::remove_dir_all(&bare);
        let _ = std::fs::remove_dir_all(&populated);
    }

    /// 把 `resolve` 包成可跨线程搬运的闭包（`&source` 不能 move 进 `spawn_blocking`）。
    fn source_handle_probe(
        source: &ProjectNetworkSshSource,
    ) -> impl FnOnce() -> Result<SshConfig, String> + 'static {
        let source = ProjectNetworkSshSource {
            handle: source.handle.clone(),
            project_path: source.project_path.clone(),
        };
        move || source.resolve("P_switch")
    }

    // ---- C7b：装配一次、项目可切 ----

    #[tokio::test]
    async fn install_shared_registers_the_slot_for_project_switching() {
        // 全局槽只登记一次（与 SSH_TUNNEL 的 OnceLock 同口径）；`installed` 可能是
        // false（别的测试先装过），但那不影响"槽已可切"这条断言。
        let _installed = install_shared(
            tokio::runtime::Handle::current(),
            Some("/p1".to_string()),
            engine::connection_manager::get_connection_manager().clone(),
        );
        assert!(
            set_active_project_path(Some("/p2".to_string())),
            "装配之后槽必须已登记，否则项目切换无处可写"
        );
        assert_eq!(active_project_path().as_deref(), Some("/p2"));
        set_active_project_path(None);
        assert_eq!(active_project_path(), None);
    }

    // ---- C7c：项目根变化 → 路径槽 ----

    #[tokio::test]
    async fn sync_active_project_root_writes_the_lossy_string_into_the_slot() {
        // 先确保装配（幂等；已装过则只为登记槽）
        let _ = install_shared(
            tokio::runtime::Handle::current(),
            None,
            engine::connection_manager::get_connection_manager().clone(),
        );
        let root = std::env::temp_dir().join("rds-sync-root");
        sync_active_project_root(Some(root.as_path()));
        assert_eq!(
            active_project_path().as_deref(),
            Some(root.to_string_lossy().as_ref()),
            "面板/启动的同步点必须把项目根写进槽，否则插件隧道永远只认全局档案"
        );

        sync_active_project_root(None);
        assert_eq!(active_project_path(), None);
    }
}
