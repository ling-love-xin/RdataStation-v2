//! 注册：把插件声明的驱动变成引擎侧的「可选项」。
//!
//! 装上插件之后，连接对话框要在驱动下拉里看到它、选中它、填表单、连上 —— 这条链路的入网口
//! 就是这里：一个插件的一个 driver 注册成一个 [`DriverFactory`]。
//!
//! # 注册期与运行期的分工
//!
//! | 时机 | 谁知道 | 用来干什么 |
//! | --- | --- | --- |
//! | 注册（装插件 / 打开项目） | **清单**（`contributes.drivers`） | 下拉里有什么、默认端口、图标 |
//! | 连接（用户点「连接」） | **跑起来的进程**（`driver.describe`） | 真能力、服务端版本（清单可以撒谎，进程不会） |
//!
//! # 表单字段与队列等待
//!
//! - 表单字段 P1 给的是**标准五件套**（主机 / 端口 / 库名 / 用户 / 口令）+ 可选的**文件路径**，
//!   且**一律不标必填**：宿主并不知道某个驱动到底需要哪几项（那在清单的 `connection_schema` 里，
//!   而 schema → `DriverField` 的翻译还没做）。标了必填反而会挡住合法配置（比如靠 `options`
//!   拼 DSN 的驱动），所以这里宁可让插件自己报错 —— 它比宿主清楚。
//! - 串行驱动的第二条连接会**排队**（内核在第一个实例上排队）：`create` 会等它被放行，
//!   等到超时就**明确失败并撤掉排队**（不能让用户挂在一个永远不来的连接上）。

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use engine::driver::DynDatabase;
use engine::driver::registry::{
    DriverConnectionConfig, DriverDescriptor, DriverFactory, DriverField, DriverFieldType,
    DriverKind, DriverRegistry,
};
use shared::error::{CommonError, ConnectionError, CoreError, PluginError};

use super::conn::SidecarConn;
use super::driver::{DriverError, SessionDriver, SidecarDatabase};
use super::proto::RpcErrorCode;
use super::supervisor::{SESSION_RPC_TIMEOUT, SessionOpened, SidecarSupervisor, SupervisorError};

/// 排队等待的默认上限。
pub const DEFAULT_QUEUE_WAIT: Duration = Duration::from_secs(30);
/// 等的过程中多久看一眼（并顺手把事件落一落）。
const QUEUE_POLL: Duration = Duration::from_millis(25);

/// 一个 sidecar 驱动的工厂（引擎按 `descriptor().id` 注册与查找）。
pub struct SidecarDriverFactory {
    /// 宿主侧唯一那份进程/会话状态。
    supervisor: Arc<Mutex<SidecarSupervisor>>,
    plugin_id: String,
    driver_id: String,
    descriptor: DriverDescriptor,
    queue_wait: Duration,
    /// 清单声明的凭据交付方式（`[capabilities.driver] credentials`）。
    credentials: crate::manifest::CredentialMode,
}

impl SidecarDriverFactory {
    pub fn new(
        supervisor: Arc<Mutex<SidecarSupervisor>>,
        plugin_id: impl Into<String>,
        descriptor: DriverDescriptor,
    ) -> Self {
        let driver_id = descriptor.id.clone();
        Self {
            supervisor,
            plugin_id: plugin_id.into(),
            driver_id,
            descriptor,
            queue_wait: DEFAULT_QUEUE_WAIT,
            credentials: crate::manifest::CredentialMode::Inline,
        }
    }

    /// 改凭据交付方式（`ref` = 宿主不交明文，只交 `auth_ref`）。
    pub fn with_credentials_mode(mut self, mode: crate::manifest::CredentialMode) -> Self {
        self.credentials = mode;
        self
    }

    /// 改排队等待上限（测试与"用户点了取消"这类场景用）。
    pub fn with_queue_wait(mut self, wait: Duration) -> Self {
        self.queue_wait = wait;
        self
    }

    pub fn plugin_id(&self) -> &str {
        &self.plugin_id
    }
}

impl DriverFactory for SidecarDriverFactory {
    fn descriptor(&self) -> DriverDescriptor {
        self.descriptor.clone()
    }

    fn create(
        &self,
        config: DriverConnectionConfig,
    ) -> Pin<Box<dyn Future<Output = Result<DynDatabase, CoreError>> + Send>> {
        let supervisor = Arc::clone(&self.supervisor);
        let plugin_id = self.plugin_id.clone();
        let driver_id = self.driver_id.clone();
        let queue_wait = self.queue_wait;
        let credentials = self.credentials;
        Box::pin(async move {
            create_database(
                supervisor, plugin_id, driver_id, config, queue_wait, credentials,
            )
            .await
        })
    }
}

/// `session.open` 的 `params`：连接配置的序列化结果 + 显式 TLS 意图。
///
/// 单独抽成函数是为了让「连接入口到底有没有把 TLS 交出去」可被单测锁住：
/// 只测 `tls_intent::inject` 那个纯函数，接线点被删掉时是测不出来的。
fn session_params(
    config: &DriverConnectionConfig,
    credentials: crate::manifest::CredentialMode,
) -> Result<serde_json::Value, CoreError> {
    let mut params = serde_json::to_value(config).map_err(|e| {
        CoreError::common(CommonError::invalid_argument(
            "connection_config",
            format!("连接配置序列化失败：{e}"),
        ))
    })?;
    super::tls_intent::inject(&mut params, config.tls.as_ref());
    if credentials == crate::manifest::CredentialMode::Ref {
        strip_inline_credentials(&mut params, config)?;
    }
    Ok(params)
}

/// 引用制驱动（`[capabilities.driver] credentials = "ref"`）：把明文从 params 里抽掉。
///
/// 抽的是**三处**：`password` 字段、`url_override` 里的 `user:pass` 段、以及
/// 凭证进了 query 串的可能（后者不猜：`options` / `driver_properties` 归插件语义，
/// 宿主不擅自改写）。没有可用的 `auth_ref` 时**直接拒参**——不降级成明文，
/// 否则「声明了引用」就成了一句空话。
fn strip_inline_credentials(
    params: &mut serde_json::Value,
    config: &DriverConnectionConfig,
) -> Result<(), CoreError> {
    let Some(auth_ref) = config
        .auth_ref
        .as_deref()
        .filter(|r| connection::secret_ref::is_credential_ref(r))
    else {
        return Err(CoreError::common(CommonError::invalid_argument(
            "auth_ref",
            format!(
                "驱动 {} 声明了凭据引用模式（capabilities.driver.credentials = \"ref\"），\
                 但连接没有认证档案引用：请为该连接指定认证档案，或让驱动改回 inline",
                config.driver
            ),
        )));
    };
    let Some(obj) = params.as_object_mut() else {
        return Ok(());
    };
    obj.remove("password");
    if let Some(url) = config.url_override.as_deref()
        && connection::url::url_has_plaintext_password(url)
    {
        obj.insert(
            "url_override".to_string(),
            serde_json::Value::String(connection::url::strip_password_from_url(url)),
        );
    }
    obj.insert(
        "auth_ref".to_string(),
        serde_json::Value::String(auth_ref.to_string()),
    );
    tracing::info!(
        target: "plugin_credential",
        driver = %config.driver,
        auth_ref = %auth_ref,
        "引用制驱动：明文凭据不随 session.open 交出"
    );
    Ok(())
}

/// 连接：开会话 → 描述 → 包成驱动。
async fn create_database(
    supervisor: Arc<Mutex<SidecarSupervisor>>,
    plugin_id: String,
    driver_id: String,
    config: DriverConnectionConfig,
    queue_wait: Duration,
    credentials: crate::manifest::CredentialMode,
) -> Result<DynDatabase, CoreError> {
    let session_id = format!("{plugin_id}:{driver_id}:{}", uuid::Uuid::new_v4());
    // 连接配置**原样**交给驱动进程：宿主收集到的字段（主机/端口/库/用户/口令/连接方式/选项）
    // 就是插件要的那份，别在中间再做一次有损翻译。
    //
    // 唯一例外是 TLS：`config.tls` 是 `#[serde(skip)]` 的进程内参数，原样序列化会把它
    // 整块丢掉，插件侧就收不到任何 TLS 语义（取证见 `sidecar/tls_intent.rs`）。
    // `session_params` 是这一处补字段的**唯一实现点**，单测锁着它（`tls.rs` 的注入用例
    // 只是纯函数层，真正"连接入口有没有调用"由 `session_params_*` 用例负责）。
    let params = session_params(&config, credentials)?;

    let opened = {
        let mut supervisor = supervisor.lock().await;
        supervisor
            .open_session(&plugin_id, &driver_id, &session_id, params, Instant::now())
            .await
    };

    match opened {
        Ok(SessionOpened::Live { .. }) => {}
        Ok(SessionOpened::Queued { position, .. }) => {
            wait_for_session(&supervisor, &session_id, position, queue_wait).await?;
        }
        Err(e) => return Err(connect_error(&plugin_id, &driver_id, &session_id, e)),
    }

    let conn: Arc<SidecarConn> = {
        let supervisor = supervisor.lock().await;
        supervisor.session_conn_handle(&session_id)
    }
    .ok_or_else(|| CoreError::connection(ConnectionError::NoActiveConnection))?;

    let descriptor = SessionDriver::new(&conn, &session_id)
        .describe(&driver_id)
        .await
        .map_err(|e| connect_error_from_driver(&plugin_id, &driver_id, &session_id, e))?;

    // 显式化的第二半：意图交出去之后，还要核对驱动**自己**是否声明了 SSL 能力。
    //
    // 清单与进程都可能"声明有能力但做不到"，所以判据用进程 `describe` 的 `supports_ssl`
    // （`factory.rs` 文件头就写明"清单可以撒谎，进程不会"）。用户要求校验却拿到一个
    // 声明不支持 SSL 的驱动时，继续走就是在重演 C1：勾了校验、实际不校验 —— 只是这次
    // 发生在插件侧。宁可明确失败，也不留一份违背后果的连接。
    if let Some(tls) = config.tls.as_ref() {
        let declares_structured_tls = descriptor.supports(super::tls_intent::CAP_STRUCTURED_TLS);
        let declares_any_ssl = declares_structured_tls
            || descriptor.supports(super::tls_intent::CAP_SSL);
        if tls.verifies_chain() && !declares_structured_tls {
            let reason = format!(
                "驱动 {} 未声明结构化 TLS 能力（driver.describe 的 capabilities 里没有 \
                 structured_tls），无法兑现「校验服务器证书」。请改用该驱动自带的 SSL \
                 连接属性，或在连接设置里关闭证书校验后重试。",
                descriptor.driver_id
            );
            {
                let mut supervisor = supervisor.lock().await;
                if let Err(e) = supervisor.close_session(&session_id, Instant::now()).await {
                    tracing::warn!(
                        target: "plugin_tls",
                        session = %session_id,
                        error = %e,
                        "TLS 意图无法兑现，撤会话又失败（交给 sweep 兜底）"
                    );
                }
            }
            tracing::warn!(
                target: "plugin_tls",
                plugin = %plugin_id,
                driver = %driver_id,
                mode = tls.mode.as_str(),
                "驱动未声明 structured_tls，拒绝建立连接（校验要求无法兑现）"
            );
            return Err(CoreError::connection(ConnectionError::Tls {
                conn_id: session_id.clone(),
                reason,
            }));
        }
        if !declares_any_ssl {
            // 只要求加密、驱动又没声明任何 SSL 能力：意图已交出但无法核实。
            // 不阻断（用户可能确实在用驱动自带的 options 走加密），但必须留痕。
            tracing::warn!(
                target: "plugin_tls",
                plugin = %plugin_id,
                driver = %driver_id,
                mode = tls.mode.as_str(),
                "驱动未声明 SSL 能力：TLS 意图已随 params 交给插件，但宿主无法核实是否生效"
            );
        }
    }

    Ok(
        SidecarDatabase::new(&conn, &session_id, &driver_id, descriptor)
            .owned_by(supervisor)
            .into_dyn(),
    )
}

/// 排队中的会话：等内核放行它。
///
/// 等待期间要**周期性 `drain_events`**：放行是内核在 `release` 时机推出来的，而事件只有落到
/// 内核上才算数（本项目的一条纪律：事件落地是显式的）。等不到就撤掉排队并如实报超时。
async fn wait_for_session(
    supervisor: &Arc<Mutex<SidecarSupervisor>>,
    session_id: &str,
    position: usize,
    queue_wait: Duration,
) -> Result<(), CoreError> {
    tracing::info!(session_id, position, "驱动忙，连接在排队");
    let deadline = Instant::now() + queue_wait;
    loop {
        {
            let mut supervisor = supervisor.lock().await;
            supervisor.drain_events(Instant::now()).await;
            if supervisor.session_conn_handle(session_id).is_some() {
                return Ok(());
            }
        }

        if Instant::now() >= deadline {
            let mut supervisor = supervisor.lock().await;
            let _ = supervisor.close_session(session_id, Instant::now()).await;
            return Err(CoreError::connection(ConnectionError::Timeout {
                conn_id: session_id.to_string(),
                duration_ms: queue_wait.as_millis() as u64,
            }));
        }
        tokio::time::sleep(QUEUE_POLL).await;
    }
}

/// supervisor 层的失败 → 连接错误域（这些都是"连不上"）。
fn connect_error(
    plugin_id: &str,
    driver_id: &str,
    session_id: &str,
    error: SupervisorError,
) -> CoreError {
    match error {
        SupervisorError::Rejected { reason, .. } => {
            // 内核的拒绝理由本来就是给人看的（`RejectReason` 的文案）
            CoreError::connection(ConnectionError::Network {
                conn_id: session_id.to_string(),
                reason: reason.to_string(),
            })
        }
        SupervisorError::Process { error, .. } => CoreError::connection(ConnectionError::Refused {
            conn_id: session_id.to_string(),
            reason: format!("驱动进程起不来：{error}"),
        }),
        SupervisorError::Rpc { method, error } => connect_error_from_driver(
            plugin_id,
            driver_id,
            session_id,
            DriverError::from_call(&method, error),
        ),
        other => CoreError::plugin(PluginError::ExecutionFailed {
            plugin_id: plugin_id.to_string(),
            function: "driver.create".to_string(),
            reason: other.to_string(),
        }),
    }
}

/// 驱动进程自己报的错 → 连接错误域。
///
/// 连接期的 `-32003 sql_error` 在语义上就是「连不上」（坏地址 / 口令错 / TLS 失败），
/// 所以落 `ConnectionError::Refused` 而不是 SQL 错 —— 用户在这里看到的是"连接失败"。
fn connect_error_from_driver(
    plugin_id: &str,
    driver_id: &str,
    session_id: &str,
    error: DriverError,
) -> CoreError {
    match error {
        DriverError::Rpc {
            code,
            message,
            data,
        } => match code {
            RpcErrorCode::CapabilityDenied => CoreError::common(CommonError::not_supported(
                format!("驱动 {driver_id} 不支持该能力：{message}"),
            )),
            RpcErrorCode::DriverNotSupported => {
                CoreError::connection(ConnectionError::DriverNotFound {
                    driver: driver_id.to_string(),
                })
            }
            RpcErrorCode::Timeout => CoreError::connection(ConnectionError::Timeout {
                conn_id: session_id.to_string(),
                duration_ms: 0,
            }),
            RpcErrorCode::ResourceLimit => CoreError::common(CommonError::not_supported(format!(
                "驱动 {driver_id} 达到资源上限：{message}"
            ))),
            _ => {
                let reason = match data {
                    Some(data) => format!("{message}（{data}）"),
                    None => message,
                };
                CoreError::connection(ConnectionError::Refused {
                    conn_id: session_id.to_string(),
                    reason,
                })
            }
        },
        DriverError::UnknownCode { raw_code, message } => {
            CoreError::connection(ConnectionError::Refused {
                conn_id: session_id.to_string(),
                reason: format!("驱动报错（未知码 {raw_code}）：{message}"),
            })
        }
        // `-32603`：sidecar 内核兜住了驱动的一次 panic。连接本身没问题，
        // 按「插件执行失败」报，别让用户误以为库连不上。
        DriverError::Internal { message } => {
            CoreError::plugin(PluginError::ExecutionFailed {
                plugin_id: plugin_id.to_string(),
                function: "driver.describe".to_string(),
                reason: format!("驱动内部出错（该请求已隔离，可重试）：{message}"),
            })
        }
        DriverError::Timeout { .. } => CoreError::connection(ConnectionError::Timeout {
            conn_id: session_id.to_string(),
            duration_ms: SESSION_RPC_TIMEOUT.as_millis() as u64,
        }),
        DriverError::Disconnected { reason } => CoreError::connection(ConnectionError::Network {
            conn_id: session_id.to_string(),
            reason,
        }),
        DriverError::Protocol { detail } => CoreError::plugin(PluginError::ExecutionFailed {
            plugin_id: plugin_id.to_string(),
            function: "driver.describe".to_string(),
            reason: detail,
        }),
    }
}

/// 把一个插件的全部驱动注册进引擎，返回注册了哪些 id。
///
/// 幂等：同一个 driver id 再注册一次就是覆盖（重装 / 升级插件会走到这条路）。
/// 不是子进程形态（wasm / 纯前端）返回空集合 —— 那类插件不走进程，也不该出现在驱动下拉里。
pub async fn register_sidecar_drivers(
    supervisor: Arc<Mutex<SidecarSupervisor>>,
    manifest: &crate::manifest::PluginManifest,
    plugin_dir: &std::path::Path,
) -> Result<Vec<String>, CoreError> {
    let plugin_id = manifest.plugin.id.clone();
    let deployed = {
        let mut supervisor = supervisor.lock().await;
        supervisor
            .deploy_manifest(manifest, plugin_dir)
            .map_err(|e| {
                CoreError::plugin(PluginError::ExecutionFailed {
                    plugin_id: plugin_id.clone(),
                    function: "register_sidecar_drivers".to_string(),
                    reason: e.to_string(),
                })
            })?
    };
    if !deployed {
        return Ok(Vec::new());
    }

    let mut registered = Vec::new();
    for driver in &manifest.contributes.drivers {
        let descriptor = descriptor_for(manifest, driver);
        registered.push(descriptor.id.clone());
        let credentials = manifest
            .capabilities
            .driver
            .as_ref()
            .map(|caps| caps.credentials)
            .unwrap_or_default();
        DriverRegistry::register_by_factory(
            descriptor.id.clone(),
            Arc::new(
                SidecarDriverFactory::new(
                    Arc::clone(&supervisor),
                    plugin_id.clone(),
                    descriptor,
                )
                .with_credentials_mode(credentials),
            ),
        );
    }
    Ok(registered)
}

/// 清单里的一个驱动 → 引擎的驱动描述符（**注册期**能知道的那部分）。
///
/// 能力（`capabilities`）与 `server_version` 是**运行期**的事（`driver.describe`），
/// 注册期不编：表单与下拉只用到这里这几项。
fn descriptor_for(
    manifest: &crate::manifest::PluginManifest,
    driver: &crate::manifest::ContributesDriver,
) -> DriverDescriptor {
    // 族与实现分层：`id` 是注册键，族取清单声明的 `type_id`，没声明才回落为 id。
    // 同族的多个实现（如同一族的原生版与 JDBC 版）靠族共享图标 / 密钥类型 / 分组。
    // 取值必须与落库侧（`driver_decl.rs::derive_row`）同源，否则库里的族和注册表里的族
    // 会是两个值，建连时的族回退就查不到东西。
    let family = driver.effective_type_id();
    let mut descriptor = DriverDescriptor::new_external(
        driver.id.clone(),
        driver.display_name.clone(),
        DriverKind::Sidecar,
        family,
    )
    .with_description(format!(
        "由插件 {} 提供的驱动（sidecar 进程）",
        manifest.plugin.id
    ))
    .with_category("relational");

    if let Some(port) = driver.default_port {
        descriptor = descriptor.with_default_port(port);
    }
    // URL 模板：连接表单五件套 → 驱动壳 URL 的桥梁（清单给占位符模板，引擎替换）
    if let Some(template) = &driver.url_template {
        descriptor = descriptor.with_url_template(template.clone());
    }
    // 认证方法：清单声明了数据库凭据（或 URL 模板里带用户名/口令占位符）时，
    // 连接对话框的「认证方法」下拉必须有 password 这一项，否则会显示「驱动未声明认证方法」。
    let auth_types = crate::driver_decl::declared_auth_types(manifest, driver);
    if !auth_types.is_empty() {
        descriptor = descriptor.with_supported_auth_types(auth_types);
    }
    // `manifest.plugin.icon` **不往驱动描述符里塞**：descriptor.icon 的消费方
    // （连接对话框类型列表）把它当**字符徽标**直接渲染（内置族是 🐬/🐘 这类 emoji），
    // 而清单的 icon 是插件包内的相对资源路径（`media/icon.svg`）——塞进去只会显示
    // 一串文件名字面量。插件图标归插件列表/详情 UI（P4，需要宿主 icon resolver），
    // 语义见 `docs/architecture/plugin/plugin-layout.md`。

    // 标准四件套 + 文件型驱动才有的路径字段；**都不标必填**（理由见模块文档）。
    //
    // 文件路径不往网络库的表单里塞：Oracle / SQL Server 上出现「文件路径」是明显的错配
    // （清单目前没有「本驱动是文件型」的声明字段，先按驱动 id 的白名单判定）。
    let mut fields = vec![
        ("host", "主机", DriverFieldType::Text),
        ("port", "端口", DriverFieldType::Number),
        (
            "database",
            if driver.id.eq_ignore_ascii_case("oracle") {
                "服务名/数据库"
            } else {
                "数据库"
            },
            DriverFieldType::Text,
        ),
        ("username", "用户名", DriverFieldType::Text),
        ("password", "口令", DriverFieldType::Password),
    ];
    if matches!(
        driver.id.to_ascii_lowercase().as_str(),
        "sqlite" | "duckdb" | "access" | "file"
    ) {
        fields.push(("file_path", "文件路径", DriverFieldType::File));
    }
    for (key, label, field_type) in fields {
        let mut field = DriverField {
            key: key.to_string(),
            label: label.to_string(),
            field_type,
            required: false,
            default_value: None,
            placeholder: None,
        };
        if key == "port" {
            field.default_value = driver.default_port.map(|port| port.to_string());
            field.placeholder = Some("留空则用驱动默认端口".to_string());
        }
        descriptor = descriptor.with_field(field);
    }

    // 清单声明的驱动特性 → 引擎的能力键（`capabilities` 是展示/门控用的粗粒度列表）
    if !driver.features.is_empty() {
        descriptor = descriptor.with_capabilities(driver.features.clone());
    }
    descriptor
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::PluginManifest;

    const MANIFEST: &str = r#"
[plugin]
id = "com.example.sqlserver"
name = "SQL Server Driver"
version = "1.0.0"
publisher = "example"
icon = "icon.png"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "sidecar"
executable = "bin/agent"

[[contributes.drivers]]
id = "mssql"
display_name = "SQL Server"
default_port = 1433
features = ["transactions", "cancel"]
"#;

    #[test]
    fn descriptor_comes_from_the_manifest() {
        let manifest: PluginManifest = toml::from_str(MANIFEST).unwrap();
        let driver = &manifest.contributes.drivers[0];
        let descriptor = descriptor_for(&manifest, driver);

        assert_eq!(descriptor.id, "mssql");
        assert_eq!(descriptor.name, "SQL Server");
        assert_eq!(descriptor.driver_kind, DriverKind::Sidecar);
        assert_eq!(descriptor.driver_kind.as_str(), "sidecar");
        assert_eq!(descriptor.target_database.as_deref(), Some("mssql"));
        assert_eq!(descriptor.default_port, Some(1433));
        // 插件图标是包内资源路径（`media/icon.svg`），而 descriptor.icon 的消费方
        // 把字符串当**字符徽标**渲染（内置族是 emoji），所以这里必须是 None，
        // 不能把 "icon.png" 塞进类型列表显示成文件名。
        assert_eq!(
            descriptor.icon, None,
            "插件图标不参与驱动描述符（见 plugin-layout.md）"
        );
        assert!(descriptor.description.contains("com.example.sqlserver"));
        assert_eq!(
            descriptor.capabilities,
            vec!["transactions".to_string(), "cancel".to_string()]
        );

        // 表单字段：网络库四件套（主机 / 端口 / 库 / 用户 / 口令），都不标必填；端口带默认值。
        // 文件路径只给文件型驱动，SQL Server 上不该出现。
        let keys: Vec<&str> = descriptor.fields.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(
            keys,
            vec!["host", "port", "database", "username", "password"]
        );
        assert!(descriptor.fields.iter().all(|f| !f.required));
        let port = descriptor
            .fields
            .iter()
            .find(|f| f.key == "port")
            .expect("应当有端口字段");
        assert_eq!(port.default_value.as_deref(), Some("1433"));
        let password = descriptor
            .fields
            .iter()
            .find(|f| f.key == "password")
            .expect("应当有口令字段");
        assert!(matches!(password.field_type, DriverFieldType::Password));
    }

    #[test]
    fn descriptor_declares_auth_when_manifest_grants_database_credentials() {
        let manifest: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.creds"
name = "Creds Driver"
version = "1.0.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "sidecar"
executable = "bin/agent"

[permissions]
credentials = "database"

[[contributes.drivers]]
id = "credssl"
display_name = "Cred DB"
default_port = 5432
"#,
        )
        .unwrap();
        let descriptor = descriptor_for(&manifest, &manifest.contributes.drivers[0]);
        assert_eq!(
            descriptor.supported_auth_types,
            vec!["password".to_string()]
        );
    }

    #[test]
    fn a_driver_without_a_default_port_is_still_usable() {
        let manifest: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.min"
name = "Min"
version = "1.0.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "sidecar"
executable = "bin/agent"

[[contributes.drivers]]
id = "min"
display_name = "Min Driver"
"#,
        )
        .unwrap();
        let descriptor = descriptor_for(&manifest, &manifest.contributes.drivers[0]);
        assert_eq!(descriptor.default_port, None);
        assert!(descriptor.capabilities.is_empty());
        let port = descriptor.fields.iter().find(|f| f.key == "port").unwrap();
        assert_eq!(port.default_value, None);
    }

    /// 接线点：连接入口必须把 TLS 意图交出去。
    ///
    /// 这一条锁的是 `create_database` 里那句 `session_params(&config)` —— 如果有人把注入
    /// 挪回 `tls_intent` 之外、或干脆删掉，这条会红（纯函数层的 inject 用例发现不了）。
    #[test]
    fn session_params_carry_tls_intent_when_the_profile_asked_for_it() {
        let mut config = DriverConnectionConfig::new("mssql");
        config.host = Some("db.example.com".into());
        config.password = Some("p@ss".into());
        let ssl = connection::config::SslConfig {
            verify_server_cert: true,
            ca_cert_path: Some("D:/ca.pem".into()),
            ..Default::default()
        };
        config.tls = Some(connection::config::TlsRequest::new(
            connection::url_params::SslMode::VerifyCa,
            ssl,
        ));

        let params = session_params(&config, crate::manifest::CredentialMode::Inline)
            .expect("连接配置一定能序列化");
        let got = params
            .get(crate::sidecar::tls_intent::TLS_INTENT_KEY)
            .expect("TLS 意图必须进 session.open 的 params");
        assert_eq!(got["mode"], "verify-ca");
        assert_eq!(got["verify_chain"], true);
        assert_eq!(got["ca"], "D:/ca.pem");
        // 除 TLS 之外仍然"原样"：主机/口令照旧在（C2b 之前协议不变）
        assert_eq!(params["host"], "db.example.com");
        assert_eq!(params["password"], "p@ss");
    }

    #[test]
    fn session_params_without_tls_do_not_invent_the_key() {
        let config = DriverConnectionConfig::new("mssql");
        let params = session_params(&config, crate::manifest::CredentialMode::Inline).unwrap();
        assert!(
            params.get(crate::sidecar::tls_intent::TLS_INTENT_KEY).is_none(),
            "没请求 TLS 时不得凭空塞一段 tls"
        );
    }

    /// 引用制（C2b 第二步）：明文三处一起抽（`password` 字段 / URL 的 `user:pass` 段），
    /// 只留引用与用户名。
    #[test]
    fn ref_mode_strips_password_and_keeps_only_the_reference() {
        let mut config = DriverConnectionConfig::new("mssql");
        config.host = Some("db.example.com".into());
        config.password = Some("p@ss".into());
        config.url_override = Some("mssql://sa:p%40ss@db.example.com:1433/app".into());
        config.auth_ref = Some("kss://auth/a1/password".into());

        let params = session_params(&config, crate::manifest::CredentialMode::Ref).unwrap();

        assert!(
            params.get("password").is_none(),
            "引用制不得再交明文口令：{params}"
        );
        assert_eq!(params["url_override"], "mssql://sa@db.example.com:1433/app");
        assert_eq!(params["auth_ref"], "kss://auth/a1/password");
        assert!(
            !params.to_string().contains("p@ss") && !params.to_string().contains("p%40ss"),
            "params 里不该出现口令任何形态：{params}"
        );
    }

    /// 声明了 ref 却没有引用：**拒参**，不降级成明文。
    #[test]
    fn ref_mode_without_a_reference_is_rejected() {
        let mut config = DriverConnectionConfig::new("mssql");
        config.password = Some("p@ss".into());

        let err = session_params(&config, crate::manifest::CredentialMode::Ref)
            .expect_err("没有引用必须失败");
        assert!(err.to_string().contains("auth_ref"), "{err}");

        // 形状不对的引用同样拒绝（不能把一段明文当引用递出去）
        config.auth_ref = Some("p@ss".into());
        let err = session_params(&config, crate::manifest::CredentialMode::Ref)
            .expect_err("形状非法必须失败");
        assert!(err.to_string().contains("auth_ref"), "{err}");
    }

    /// inline（默认）行为一个字都不变：这一刀之前的所有驱动都是这条路径。
    #[test]
    fn inline_mode_keeps_the_plaintext_wire_contract() {
        let mut config = DriverConnectionConfig::new("mssql");
        config.password = Some("p@ss".into());
        config.url_override = Some("mssql://sa:p@ss@h:1433/app".into());

        let params = session_params(&config, crate::manifest::CredentialMode::Inline).unwrap();
        assert_eq!(params["password"], "p@ss");
        assert_eq!(params["url_override"], "mssql://sa:p@ss@h:1433/app");
    }
}
