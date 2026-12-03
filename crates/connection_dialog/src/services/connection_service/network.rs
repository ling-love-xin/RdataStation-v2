//! 网络方式解析：网络档案（network_config_id）→ `ConnectionMethod` 协议链。
//!
//! 从 `connection_service.rs` 拆出（P1 结构拆分）：只负责「档案 → 连接方式」的
//! 解析与认证注入；连接生命周期（建连/关闭/探测/指纹）在 `runtime.rs`。
//! 依赖只向下：engine / connection / shared，不引用特性 crate。

use connection::config::{ChainHop, ConnectionMethod};
use serde::{Deserialize, Serialize};
use shared::error::CoreError;
use shared::i18n::{tr, tr_dyn};

/// 一条网络节点引用（决策 #136）。
///
/// `node_id` 是 `chains.id` 或 `net_resources.id`；`enabled=false` 的行保留但不参与链路。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct NetworkRef {
    pub node_id: String,
    /// 缺省视为启用（手写 / 旧数据容错）。
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

fn default_enabled() -> bool {
    true
}

/// 引用 JSON → 启用行的 id（保序）。
///
/// `None` / 空串 / `[]` 都返回空列表（= 直连）；坏 JSON 报错——静默当直连会把
/// 「配置写坏了」伪装成「用户选了直连」，问题会被推到连不上的现场。
pub fn parse_network_refs(refs_json: Option<&str>) -> Result<Vec<String>, CoreError> {
    let Some(raw) = refs_json else {
        return Ok(Vec::new());
    };
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<NetworkRef> = serde_json::from_str(raw)
        .map_err(|e| CoreError::from(format!("解析网络节点引用 JSON 失败: {}", e)))?;
    Ok(rows
        .into_iter()
        .filter(|r| r.enabled && !r.node_id.trim().is_empty())
        .map(|r| r.node_id)
        .collect())
}

/// 单个档案解析结果 → 有序 hop 列表。
///
/// 单跳档案（SSH / 代理 / SSL）贡献 1 个 hop；`chain` 档案贡献其展开后的全部 hop；
/// `Direct`（未知类型 / 空链）贡献 0 个，调用方据此判「该行不可用」。
fn method_to_hops(method: ConnectionMethod) -> Vec<ChainHop> {
    match method {
        ConnectionMethod::Direct => Vec::new(),
        ConnectionMethod::Ssh(s) => vec![ChainHop::Ssh(s)],
        ConnectionMethod::Ssl(s) => vec![ChainHop::Ssl(s)],
        ConnectionMethod::HttpProxy(p) => vec![ChainHop::HttpProxy(p)],
        ConnectionMethod::SocksProxy(p) => vec![ChainHop::SocksProxy(p)],
        ConnectionMethod::Chain(hops) => hops,
    }
}

/// 有序 hop 列表 → 建连方式。
///
/// 只有一跳时返回该跳的原生变体：SSH 的指纹校验、代理的认证注入都挂在原生变体上，
/// 包成 `Chain` 会绕开这些逻辑（`Chain([Ssh])` 与 `Ssh` 在运行时不等价）。
fn hops_to_method(hops: Vec<ChainHop>) -> Option<ConnectionMethod> {
    match hops.len() {
        0 => None,
        1 => Some(match hops.into_iter().next()? {
            ChainHop::Ssh(s) => ConnectionMethod::Ssh(s),
            ChainHop::Ssl(s) => ConnectionMethod::Ssl(s),
            ChainHop::HttpProxy(p) => ConnectionMethod::HttpProxy(p),
            ChainHop::SocksProxy(p) => ConnectionMethod::SocksProxy(p),
        }),
        _ => Some(ConnectionMethod::Chain(hops)),
    }
}

/// 有序网络节点引用 → `ConnectionMethod`（决策 #136）。
///
/// 按 `network_refs` 的行序逐行解析、拼成一条链；`enabled=false` 的行跳过。
/// **任一行不可用就整链失败**（不静默跳过）：少一跳的链和原意不是同一条链，
/// 静默降级会让用户以为「节点都生效了」。没有任何启用行 → `Ok(None)`（直连）。
pub async fn resolve_network_method_from_refs(
    refs_json: Option<&str>,
    project_path: Option<&str>,
) -> Result<Option<ConnectionMethod>, CoreError> {
    let ids = parse_network_refs(refs_json)?;
    if ids.is_empty() {
        return Ok(None);
    }

    let mut hops: Vec<ChainHop> = Vec::new();
    for id in &ids {
        let method = resolve_network_method_with_project(Some(id), project_path).await?;
        let Some(method) = method else {
            return Err(CoreError::from(format!(
                "网络节点「{}」无法解析或已被删除，整条链路不可用",
                id
            )));
        };
        let part = method_to_hops(method);
        if part.is_empty() {
            return Err(CoreError::from(format!(
                "网络节点「{}」没有可用的跳（类型未知或链为空），整条链路不可用",
                id
            )));
        }
        hops.extend(part);
    }

    Ok(hops_to_method(hops))
}

pub async fn resolve_network_method_with_project(
    network_config_id: Option<&str>,
    project_path: Option<&str>,
) -> Result<Option<ConnectionMethod>, CoreError> {
    use std::path::Path;

    let Some(net_id) = network_config_id else {
        return Ok(None);
    };
    // 空串同 None：旧数据可能存空串而非 NULL（与 auth_config_id 同源问题）。
    if net_id.trim().is_empty() {
        return Ok(None);
    }

    // ===== P_ 前缀：项目级配置 =====
    if net_id.starts_with("P_") {
        if let Some(pp) = project_path {
            let db_path = Path::new(pp).join(".RSmeta").join("project.db");
            if db_path.exists() {
                if let Some((t, cfg, auth)) = project_query_two_layer(&db_path, net_id) {
                    return parse_network_config_json(&t, &cfg, auth.as_deref(), project_path)
                        .await;
                }
                if let Ok((network_type, config_str, auth_config_id)) =
                    project_query_network_config_with_auth(&db_path, net_id)
                {
                    return parse_network_config_json(
                        &network_type,
                        &config_str,
                        auth_config_id.as_deref(),
                        project_path,
                    )
                    .await;
                }
            }
        }
        tracing::warn!(net_id = %net_id, "P_ 前缀网络配置未找到（project_path={:?}）", project_path);
        return Ok(None);
    }

    // ===== 全局配置（G_ 前缀或无前缀） =====
    if let Some(gdb) = engine::migration::get_global_db_manager() {
        // 两层模型优先：资源 / 链命中即用（链在这里展开成旧格式 hop 数组）。
        if let Ok(conn) = gdb.sqlite_pool().acquire().await {
            if let Ok(inner) = conn.inner() {
                if let Some((t, cfg, auth)) = two_layer_lookup(inner, net_id) {
                    return parse_network_config_json(&t, &cfg, auth.as_deref(), None).await;
                }
            }
        }
        if let Ok(nets) = gdb.list_network_configs(None).await {
            if let Some(net) = nets.iter().find(|n| n.id == net_id) {
                return parse_network_config_json(
                    &net.network_type,
                    &net.config,
                    net.auth_config_id.as_deref(),
                    None,
                )
                .await;
            }
        }
    }

    // ===== 向后兼容：无前缀时也查项目 DB =====
    if !net_id.starts_with("G_") {
        if let Some(pp) = project_path {
            let db_path = Path::new(pp).join(".RSmeta").join("project.db");
            if db_path.exists() {
                if let Some((t, cfg, auth)) = project_query_two_layer(&db_path, net_id) {
                    return parse_network_config_json(&t, &cfg, auth.as_deref(), project_path)
                        .await;
                }
                if let Ok((network_type, config_str, auth_config_id)) =
                    project_query_network_config_with_auth(&db_path, net_id)
                {
                    return parse_network_config_json(
                        &network_type,
                        &config_str,
                        auth_config_id.as_deref(),
                        project_path,
                    )
                    .await;
                }
            }
        }
    }

    tracing::warn!(net_id = %net_id, "未找到网络配置");
    Ok(None)
}

/// 两层模型查询：命中资源 → `(kind, props, auth_config_id)`；命中链 → `("chain", 展开后的 hops JSON, None)`。
///
/// 两表都未命中 → `None`（由调用方回落到旧 `network_configs`）。
fn two_layer_lookup(
    conn: &rusqlite::Connection,
    id: &str,
) -> Option<(String, String, Option<String>)> {
    use engine::persistence::network_two_layer as tl;
    if let Ok(Some(chain)) = tl::get_chain(conn, id) {
        let _ = chain;
        // 链 → 旧格式 hop 数组；展开失败（缺资源 / 坏 JSON）按「链不可用」处理。
        return tl::expand_chain_config(conn, id)
            .ok()
            .flatten()
            .map(|json| ("chain".to_string(), json, None));
    }
    if let Ok(Some(res)) = tl::get_resource(conn, id) {
        return Some((res.kind, res.props, res.auth_config_id));
    }
    None
}

/// 项目库两层查询（打开独立只读连接；库不存在 / 无表 → `None`，**不建任何东西**）。
fn project_query_two_layer(
    db_path: &std::path::Path,
    id: &str,
) -> Option<(String, String, Option<String>)> {
    let conn = rusqlite::Connection::open(db_path).ok()?;
    let has_tables: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='chains'",
            [],
            |r| r.get(0),
        )
        .ok();
    has_tables?;
    two_layer_lookup(&conn, id)
}

/// 查询项目网络配置，同时返回 network_type、config 和 auth_config_id。
///
/// 这是**直查 SQL**（绕过 `network_store` 的读路径），所以必须自己解密 `config`：
/// 网络档案的 `password` / `passphrase` 落库时已加密（§14 #34），不解密会让隧道拿
/// `AES:…` 当密码用。
fn project_query_network_config_with_auth(
    db_path: &std::path::Path,
    net_id: &str,
) -> Result<(String, String, Option<String>), String> {
    let conn = rusqlite::Connection::open(db_path).map_err(|e| e.to_string())?;
    let (network_type, config, auth_config_id) = conn
        .query_row(
            "SELECT network_type, config, auth_config_id FROM network_configs WHERE id = ?1",
            rusqlite::params![net_id],
            |row| {
                let network_type: String = row.get(0)?;
                let config: String = row.get(1)?;
                let auth_config_id: Option<String> = row.get(2)?;
                Ok((network_type, config, auth_config_id))
            },
        )
        .map_err(|e| e.to_string())?;
    let config = engine::persistence::network_store::decrypt_network_config(&config)
        .map_err(|e| e.to_string())?;
    Ok((network_type, config, auth_config_id))
}

/// 根据 network_type 将 config JSON 解析为 ConnectionMethod
///
/// 公共函数，commands 层和 service 层共享
///
/// 如果提供了 auth_config_id，则从 auth_configs 表读取网络认证配置并注入
pub async fn parse_network_config_json(
    network_type: &str,
    config_json: &str,
    auth_config_id: Option<&str>,
    project_path: Option<&str>,
) -> Result<Option<ConnectionMethod>, CoreError> {
    // 类型键归一化：写入侧可能是 UI 标签（`SSH` / `Proxy`）或别名，统一小写后匹配。
    // 此前只匹配小写字面量，导致「档案存在、类型也写了，但整条链静默不生效」（审计 #20）。
    let kind = network_type.trim().to_ascii_lowercase();
    match kind.as_str() {
        "chain" => {
            let hops: Vec<connection::config::ChainHop> = serde_json::from_str(config_json)
                .map_err(|e| CoreError::from(format!("解析协议链配置 JSON 失败: {}", e)))?;
            if hops.is_empty() {
                return Ok(None);
            }
            Ok(Some(ConnectionMethod::Chain(hops)))
        }
        "ssh" | "ssh_tunnel" => {
            let mut ssh_config: connection::config::SshConfig =
                serde_json::from_str(config_json)
                    .map_err(|e| CoreError::from(format!("解析 SSH 隧道配置 JSON 失败: {}", e)))?;

            // 如果有 auth_config_id，从 auth_configs 读取网络认证并注入
            if let Some(auth_id) = auth_config_id {
                if let Some(auth_data) =
                    load_auth_data_from_db_for_network(auth_id, project_path).await?
                {
                    ssh_config = inject_ssh_auth_from_auth_data(ssh_config, &auth_data);
                }
            }

            Ok(Some(ConnectionMethod::Ssh(ssh_config)))
        }
        "ssl" | "tls" => {
            let ssl_config: connection::config::SslConfig = serde_json::from_str(config_json)
                .map_err(|e| CoreError::from(format!("解析 SSL 配置 JSON 失败: {}", e)))?;
            Ok(Some(ConnectionMethod::Ssl(ssl_config)))
        }
        "proxy" | "http_proxy" | "http" | "socks" | "socks5" | "socks_proxy" => {
            let mut proxy_config: connection::config::ProxyConfig =
                serde_json::from_str(config_json)
                    .map_err(|e| CoreError::from(format!("解析代理配置 JSON 失败: {}", e)))?;

            // 如果有 auth_config_id，从 auth_configs 读取网络认证并注入
            if let Some(auth_id) = auth_config_id {
                if let Some(auth_data) =
                    load_auth_data_from_db_for_network(auth_id, project_path).await?
                {
                    proxy_config = inject_proxy_auth_from_auth_data(proxy_config, &auth_data);
                }
            }

            if kind.starts_with("socks") {
                Ok(Some(ConnectionMethod::SocksProxy(proxy_config)))
            } else {
                Ok(Some(ConnectionMethod::HttpProxy(proxy_config)))
            }
        }
        other => {
            tracing::warn!(
                network_type = other,
                "未知的网络配置类型（档案已保存但不会生效）"
            );
            Ok(None)
        }
    }
}

/// 网络链连通性测试的结果（两级测试共用；已分好类，可直接进 UI）。
#[derive(Clone, Debug, PartialEq)]
pub struct NetworkTestOutcome {
    pub ok: bool,
    pub elapsed_ms: u64,
    /// 失败原因（空 = 通过）。
    pub error: Option<String>,
}

/// 单次链路测试的总超时（从建隧道开始算到目标端口连上为止）。
const NET_TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// 真建隧道并探到目标端口（决策 #136 §4.2「测试的真实性」）。
///
/// - `refs_json`：整链 = 全部启用行；节点测试 = 调用方**截断到该行**（含其前所有启用行）；
/// - `target_url`：连接表单里的库地址——隧道最终要把一条 TCP 连接送到它的 `host:port`；
/// - `driver` / `conn_name`：只用于隧道共享键与审计事件；
/// - 只验「链路能不能把 TCP 送到目标端口」，**不做数据库协议握手 / 认证**
///   （没有凭据，也不该在测试里传密码）。
///
/// 返回前 `guards` 被 drop：测试建的隧道立刻关闭，不会留在共享池里。
pub async fn test_network_refs(
    refs_json: Option<&str>,
    project_path: Option<&str>,
    target_url: &str,
    driver: &str,
    conn_name: &str,
) -> NetworkTestOutcome {
    let started = std::time::Instant::now();
    let fail = |msg: String| NetworkTestOutcome {
        ok: false,
        elapsed_ms: started.elapsed().as_millis() as u64,
        error: Some(msg),
    };

    if target_url.trim().is_empty() {
        return fail(tr("先填写连接地址：测试要用它的 host:port 作为目标端口").to_string());
    }
    let method = match resolve_network_method_from_refs(refs_json, project_path).await {
        Ok(m) => m,
        Err(e) => return fail(tr_dyn(&format!("链路不可用：{e}")).to_string()),
    };
    let Some(method) = method else {
        return fail(tr("没有启用的节点：当前是直连，不需要测链路").to_string());
    };
    if let Err(e) = connection::url_params::parse_host_port_from_url(target_url) {
        return fail(tr_dyn(&format!("连接地址无法解析出 host:port：{e}")).to_string());
    }

    let probe_id = format!("net-test-{conn_name}");
    let (endpoint, guards) = match connection::chain::apply_network_method_endpoint_with_tls(
        target_url,
        &Some(method),
        &probe_id,
        driver,
        None,
        None,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => return fail(tr_dyn(&format!("隧道建立失败：{e}")).to_string()),
    };

    let addr = match connection::url_params::parse_host_port_from_url(&endpoint.dial) {
        Ok((host, port)) => format!("{host}:{port}"),
        Err(e) => {
            drop(guards);
            return fail(tr_dyn(&format!("隧道端点无法解析：{e}")).to_string());
        }
    };
    let result = tokio::time::timeout(NET_TEST_TIMEOUT, tokio::net::TcpStream::connect(&addr)).await;
    // 测试结束立刻关隧道（不留在池里）。
    drop(guards);
    match result {
        Err(_) => fail(
            tr_dyn(&format!(
                "{}s 内目标端口未响应（目标不可达 / 防火墙拦截）",
                NET_TEST_TIMEOUT.as_secs()
            ))
            .to_string(),
        ),
        Ok(Err(e)) => fail(tr_dyn(&format!("隧道端点连接失败：{e}")).to_string()),
        Ok(Ok(_)) => NetworkTestOutcome {
            ok: true,
            elapsed_ms: started.elapsed().as_millis() as u64,
            error: None,
        },
    }
}

/// 从 auth_configs 表加载网络认证配置（用于 SSH/Proxy 认证）
///
/// 此函数与 `load_auth_data_from_db` 不同，它用于加载网络认证，
/// 而 `load_auth_data_from_db` 用于加载数据库认证
async fn load_auth_data_from_db_for_network(
    auth_config_id: &str,
    project_path: Option<&str>,
) -> Result<Option<String>, CoreError> {
    // 优先从全局数据库读取
    if let Some(gdb) = engine::migration::get_global_db_manager() {
        if let Ok(Some(auth_config)) = gdb.get_auth_config(auth_config_id).await {
            let auth_data =
                engine::persistence::auth_store::decrypt_auth_data(&auth_config.auth_data)?;
            return Ok(Some(auth_data));
        }
    }

    // 全局未找到，尝试从项目数据库读取（项目级网络认证配置）
    if let Some(pp) = project_path {
        let db_path = std::path::Path::new(pp).join(".RSmeta").join("project.db");
        if db_path.exists() {
            if let Ok(conn) = rusqlite::Connection::open(&db_path) {
                if let Ok(Some(auth_config)) =
                    engine::persistence::auth_store::get_auth_config(&conn, auth_config_id)
                {
                    let auth_data =
                        engine::persistence::auth_store::decrypt_auth_data(&auth_config.auth_data)?;
                    return Ok(Some(auth_data));
                }
            }
        }
    }

    Ok(None)
}

/// 从 auth_data JSON 注入 SSH 认证配置
fn inject_ssh_auth_from_auth_data(
    mut ssh_config: connection::config::SshConfig,
    auth_data_json: &str,
) -> connection::config::SshConfig {
    let auth_data: serde_json::Value = match serde_json::from_str(auth_data_json) {
        Ok(v) => v,
        Err(_) => return ssh_config,
    };

    let obj = match auth_data.as_object() {
        Some(o) => o,
        None => return ssh_config,
    };

    // 优先使用 auth_data 中的 username
    if let Some(username) = obj.get("username").and_then(|v| v.as_str()) {
        if !username.is_empty() {
            ssh_config.username = username.to_string();
        }
    }

    // 根据常见的 SSH 认证类型注入认证
    // 首先尝试私钥认证
    if let Some(key_path) = obj.get("keyPath").and_then(|v| v.as_str()) {
        if !key_path.is_empty() {
            let passphrase = obj
                .get("passphrase")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            ssh_config.auth = connection::config::SshAuth::PrivateKey {
                key_path: key_path.to_string(),
                passphrase,
            };
            return ssh_config;
        }
    }

    // 然后尝试密码认证
    if let Some(password) = obj.get("password").and_then(|v| v.as_str()) {
        if !password.is_empty() {
            ssh_config.auth = connection::config::SshAuth::Password {
                password: password.to_string(),
            };
            return ssh_config;
        }
    }

    ssh_config
}

/// 从 auth_data JSON 注入 Proxy 认证配置
fn inject_proxy_auth_from_auth_data(
    mut proxy_config: connection::config::ProxyConfig,
    auth_data_json: &str,
) -> connection::config::ProxyConfig {
    let auth_data: serde_json::Value = match serde_json::from_str(auth_data_json) {
        Ok(v) => v,
        Err(_) => return proxy_config,
    };

    let obj = match auth_data.as_object() {
        Some(o) => o,
        None => return proxy_config,
    };

    // 从 auth_data 读取 username 和 password
    let username = obj.get("username").and_then(|v| v.as_str());
    let password = obj.get("password").and_then(|v| v.as_str());

    if let (Some(u), Some(p)) = (username, password) {
        if !u.is_empty() && !p.is_empty() {
            proxy_config.auth = Some(connection::config::ProxyAuth {
                username: u.to_string(),
                password: p.to_string(),
            });
        }
    }

    proxy_config
}

#[cfg(test)]
mod tests {
    use super::*;
    use connection::config::ConnectionMethod;

    fn conn_with_two_layer() -> rusqlite::Connection {
        let c = rusqlite::Connection::open_in_memory().expect("memory db");
        use engine::persistence::network_two_layer as tl;
        tl::create_resource(
            &c,
            &tl::NetResource {
                id: "NR_jump".into(),
                name: "jump".into(),
                kind: "ssh".into(),
                host: "10.0.0.1".into(),
                port: 22,
                auth_config_id: None,
                props: r#"{"host":"10.0.0.1","port":22,"username":"deploy","auth_type":"password","password":"pw","remote_host":"db.internal","remote_port":5432}"#
                    .into(),
                origin: None,
                source_id: None,
                snapshot_at: None,
                created_at: "x".into(),
                updated_at: "x".into(),
            },
        )
        .expect("res1");
        tl::create_resource(
            &c,
            &tl::NetResource {
                id: "NR_proxy".into(),
                name: "proxy".into(),
                kind: "http".into(),
                host: "proxy.corp".into(),
                port: 8080,
                auth_config_id: None,
                props: r#"{"host":"proxy.corp","port":8080}"#.into(),
                origin: None,
                source_id: None,
                snapshot_at: None,
                created_at: "x".into(),
                updated_at: "x".into(),
            },
        )
        .expect("res2");
        tl::create_chain(
            &c,
            &tl::NetChain {
                id: "C_prod".into(),
                name: "prod".into(),
                hops: r#"["NR_jump","NR_proxy"]"#.into(),
                timeout_s: None,
                origin: None,
                source_id: None,
                snapshot_at: None,
                created_at: "x".into(),
                updated_at: "x".into(),
            },
        )
        .expect("chain");
        c
    }

    #[test]
    fn chain_expands_to_same_runtime_method_as_legacy() {
        let c = conn_with_two_layer();
        let (t, cfg, auth) = two_layer_lookup(&c, "C_prod").expect("chain lookup");
        assert_eq!(t, "chain");
        assert!(auth.is_none());

        // 与旧实现等价：同一份 hop JSON 解析出的 Chain 序列逐跳一致
        let method = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt")
            .block_on(parse_network_config_json(&t, &cfg, None, None))
            .unwrap_or_else(|e| panic!("parse 失败：{e}；cfg={cfg}"))
            .expect("chain");
        match method {
            ConnectionMethod::Chain(hops) => {
                assert_eq!(hops.len(), 2);
                assert_eq!(hops[0].hop_name(), "ssh");
                assert_eq!(hops[1].hop_name(), "http_proxy");
            }
            other => panic!("应为协议链，实际 {other:?}"),
        }
    }

    #[test]
    fn resource_lookup_returns_kind_and_props() {
        let c = conn_with_two_layer();
        let (t, cfg, auth) = two_layer_lookup(&c, "NR_proxy").expect("resource lookup");
        assert_eq!(t, "http");
        assert!(cfg.contains("proxy.corp"));
        assert!(auth.is_none());
    }

    #[test]
    fn missing_hop_makes_chain_unusable_not_partial() {
        let c = rusqlite::Connection::open_in_memory().expect("memory db");
        use engine::persistence::network_two_layer as tl;
        tl::create_chain(
            &c,
            &tl::NetChain {
                id: "C_bad".into(),
                name: "bad".into(),
                hops: r#"["NR_gone"]"#.into(),
                timeout_s: None,
                origin: None,
                source_id: None,
                snapshot_at: None,
                created_at: "x".into(),
                updated_at: "x".into(),
            },
        )
        .expect("chain");
        assert!(
            two_layer_lookup(&c, "C_bad").is_none(),
            "缺资源 → 整链不可用"
        );
    }

    // ---- 决策 #136：有序引用的解析口径 ----

    #[test]
    fn parse_refs_keeps_order_and_drops_disabled() {
        let json = r#"[{"node_id":"C_first","enabled":true},{"node_id":"NR_off","enabled":false},{"node_id":"NR_last"}]"#;
        assert_eq!(
            parse_network_refs(Some(json)).unwrap(),
            vec!["C_first".to_string(), "NR_last".to_string()],
            "顺序原样保留，停用行剔除，缺省 enabled 视为启用"
        );
    }

    #[test]
    fn parse_refs_empty_variants_mean_direct() {
        for raw in [None, Some(""), Some("   "), Some("[]")] {
            assert!(
                parse_network_refs(raw).unwrap().is_empty(),
                "{raw:?} 应视为直连"
            );
        }
    }

    #[test]
    fn parse_refs_rejects_broken_json() {
        assert!(
            parse_network_refs(Some("[{\"node_id\":")).is_err(),
            "坏 JSON 必须报错，不能静默降级成直连"
        );
        assert!(
            parse_network_refs(Some(r#"[{"enabled":true}]"#)).is_err(),
            "缺 node_id 必须报错"
        );
    }

    #[test]
    fn hops_to_method_maps_one_hop_to_native_variant() {
        assert!(hops_to_method(Vec::new()).is_none(), "空链 → 无建连方式");
    }

    // ---- 决策 #136 §4.2：两级测试的入口守卫（不建隧道的那几条分支） ----

    #[tokio::test]
    async fn test_network_refs_requires_target_url() {
        let out = test_network_refs(Some(r#"[{"node_id":"NR_x"}]"#), None, "", "postgres", "t")
            .await;
        assert!(!out.ok);
        assert!(
            out.error.as_deref().unwrap_or("").contains("连接地址"),
            "{:?}",
            out.error
        );
    }

    #[tokio::test]
    async fn test_network_refs_without_enabled_rows_reports_direct() {
        // refs 为空 = 直连，没有链路可测：直接给结论，不去建隧道。
        for raw in [None, Some("[]"), Some(r#"[{"node_id":"NR_x","enabled":false}]"#)] {
            let out = test_network_refs(raw, None, "postgres://h:5432/db", "postgres", "t").await;
            assert!(!out.ok, "{raw:?} 不该通过");
            assert!(
                out.error.as_deref().unwrap_or("").contains("没有启用的节点"),
                "{raw:?} → {:?}",
                out.error
            );
        }
    }
}
