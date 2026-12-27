//! 反向 Host API 的宿主**默认实现**（协议面在 `host.rs`，这里是"接线"的那一半）。
//!
//! 原则：**宿主没有对应设施就不假装有**（可读的 `Unsupported` 优于谜一样的超时）。
//! 本轮真正接线的能力：
//!
//! - `storage.get / storage.set`：真落盘 —— 每个插件的 `paths::plugin_data_dir(id)`
//!   下 `host-storage/<namespace>/<key>.json`（key 与 namespace 都过字符集校验，
//!   不拼路径就不会穿越）；值 = 原样 JSON，`ttl_secs` 存过期时间，读时过期即删。
//!   每个 key 独立文件 + **唯一临时名** rename = 原子写；`ttl_secs = 0` 与 `None` 同义
//!   （都是永久，写下去立刻就过期是纯粹的脚枪）；单值上限 [`MAX_VALUE_BYTES`]。
//!   注意 namespace 是**该插件目录内的子桶**，不是跨插件共享空间 —— 每个插件有自己的
//!   base 目录，插件传别人的 id 也读不到别人的数据。
//! - `log`：走 `tracing`（`module` 与 `fields` 原样带上）。
//!
//! 已经接线的能力：`storage.get/set`（落盘，按插件隔离）、`log`、
//! `secret.resolve`（引用制凭据，`SecretStore`）、`ssh.open/close_tunnel`（`HostSshTunnel`）、
//! `request_credential`（`HostCredentialPrompt`）、`notify`（`HostNotifier`）。
//! 全部按**设施注入**：没注入就如实 `Unsupported`（不是超时，也不是假成功）。
//!
//! `host.ssh.open_tunnel` / `close_tunnel` **可接线**（S5）：宿主注入一个
//! [`HostSshTunnel`] 设施（生产由 engine 侧实现，见 `TunnelHost`），provider 只做
//! 权限外的第二层把关 + 审计。没有注入时仍然诚实 `Unsupported`。
//!
//! `host.secret.resolve` **已接线**（C2）：宿主注入一个
//! [`SecretStore`](crate::sidecar::secret_store::SecretStore)（默认后端是全局库的
//! `auth_configs`，见 `secret_store::AuthConfigSecretStore`）。没有注入时仍然
//! 诚实 `Unsupported` —— 不假装能取。
//!
//! 并发口径：`host.storage` 的读写是**同步 fs**（文件小、事件泵低频，可接受）；
//! 多实例并发写同一 key 时以最后一次 rename 为准（原子，不产生半截文件）。
//! 临时文件名带进程号 + 自增序号：两个实例同时写同一 key 不会互相截断对方的临时文件
//! （固定 `key.json.tmp` 会：先写完的那个 rename 走，后写的还在写同一份 tmp）。

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::sidecar::host::{
    HOST_NOTIFY, HOST_REQUEST_CREDENTIAL, HOST_SECRET_RESOLVE, HOST_SSH_CLOSE_TUNNEL,
    HOST_SSH_OPEN_TUNNEL, HostApiError, HostApiProvider, HostCredentialPrompt, HostNotifier,
    HostSshTunnel, LogLevel, LogParams, NotifyParams, NotifyResult, RequestCredentialParams,
    RequestCredentialResult, ResolveSecretParams, ResolveSecretResult, SshCloseTunnelParams,
    SshOpenTunnelParams, SshOpenTunnelResult, StorageGetParams, StorageGetResult, StorageSetParams,
};
use crate::sidecar::secret_store::{SecretStore, SecretStoreError};

/// 反向 Host API 的宿主默认实现。构造时带插件 id（storage 的落盘根从它来）。
pub struct DefaultHostProvider {
    plugin_id: String,
    store: PluginKvStore,
    /// 凭据后端。`None` = 宿主这一轮没接线 → `secret.resolve` 如实 `Unsupported`。
    secrets: Option<Arc<dyn SecretStore>>,
    /// 隧道设施。`None` = 没有 SSH 引擎 → `ssh.*_tunnel` 如实 `Unsupported`。
    ssh_tunnel: Option<Arc<dyn HostSshTunnel>>,
    /// 凭据申请设施。`None` = 没有 UI 通道 → `request_credential` 如实 `Unsupported`。
    credential_prompt: Option<Arc<dyn HostCredentialPrompt>>,
    /// 通知设施。`None` = 没有通知面板 → `notify` 如实 `Unsupported`。
    notifier: Option<Arc<dyn HostNotifier>>,
}

/// 手写而非 derive：两个注入设施是 `dyn` trait 对象，不实现 `Debug`；
/// 而且日志里只需要"有没有接线"，不需要设施内部结构。
impl std::fmt::Debug for DefaultHostProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DefaultHostProvider")
            .field("plugin_id", &self.plugin_id)
            .field("has_secrets", &self.secrets.is_some())
            .field("has_ssh_tunnel", &self.ssh_tunnel.is_some())
            .field("has_credential_prompt", &self.credential_prompt.is_some())
            .field("has_notifier", &self.notifier.is_some())
            .finish()
    }
}

impl DefaultHostProvider {
    pub fn new(plugin_id: impl Into<String>) -> Self {
        let plugin_id = plugin_id.into();
        let base = paths::plugin_data_dir(&plugin_id).join("host-storage");
        Self {
            plugin_id,
            store: PluginKvStore { base },
            secrets: None,
            ssh_tunnel: None,
            credential_prompt: None,
            notifier: None,
        }
    }

    /// 注入凭据申请设施（`host.request_credential`）。装配方接上 UI 通道后调用；
    /// 未注入时保持 `Unsupported`。
    pub fn with_credential_prompt(mut self, prompt: Arc<dyn HostCredentialPrompt>) -> Self {
        self.credential_prompt = Some(prompt);
        self
    }

    /// 注入通知设施（`host.notify`）。装配方接上通知面板后调用；未注入保持
    /// `Unsupported`。
    pub fn with_notifier(mut self, notifier: Arc<dyn HostNotifier>) -> Self {
        self.notifier = Some(notifier);
        self
    }

    /// 注入凭据后端（生产由 `PluginRuntimeLoop` 统一带给每个插件）。
    pub fn with_secret_store(mut self, secrets: Arc<dyn SecretStore>) -> Self {
        self.secrets = Some(secrets);
        self
    }

    /// 注入隧道设施（生产由 engine 侧装配；`None` 时保持 `Unsupported`）。
    pub fn with_ssh_tunnel(mut self, tunnel: Arc<dyn HostSshTunnel>) -> Self {
        self.ssh_tunnel = Some(tunnel);
        self
    }
}

fn secret_err_to_api(err: SecretStoreError) -> HostApiError {
    match err {
        SecretStoreError::InvalidRef(detail) => HostApiError::InvalidParams {
            method: HOST_SECRET_RESOLVE.to_string(),
            detail,
        },
        SecretStoreError::NotFound(detail) => HostApiError::Rejected { detail },
        SecretStoreError::Backend(detail) => HostApiError::Internal { detail },
    }
}

/// 通知的体积上限（字符数）。标题会进审计日志，正文进渲染面，按钮进交互面。
pub const MAX_NOTIFY_TITLE_CHARS: usize = 120;
pub const MAX_NOTIFY_BODY_CHARS: usize = 2000;
pub const MAX_NOTIFY_ACTIONS: usize = 4;
pub const MAX_NOTIFY_ACTION_LABEL_CHARS: usize = 40;

/// 通知参数过窗：标题/正文按字符截断，按钮超过上限的**尾部丢弃**（保留前几个，
/// 顺序不变——插件通常把主操作写在前面）。
fn cap_notify_params(params: &NotifyParams) -> NotifyParams {
    let mut out = params.clone();
    out.title = cap_chars(&params.title, MAX_NOTIFY_TITLE_CHARS).into_text();
    out.body = cap_chars(&params.body, MAX_NOTIFY_BODY_CHARS).into_text();
    out.actions = params
        .actions
        .iter()
        .take(MAX_NOTIFY_ACTIONS)
        .map(|a| crate::sidecar::host::NotifyAction {
            id: cap_chars(&a.id, MAX_NOTIFY_ACTION_LABEL_CHARS).into_text(),
            label: cap_chars(&a.label, MAX_NOTIFY_ACTION_LABEL_CHARS).into_text(),
            primary: a.primary,
        })
        .collect();
    out
}

impl HostApiProvider for DefaultHostProvider {
    /// 让插件**申请**一条凭据：值由设施的 UI 面收，引用由设施的保险箱算，
    /// 这里只保证「没设施就如实 Unsupported」并留一条不含值的审计。
    fn request_credential(
        &mut self,
        params: &RequestCredentialParams,
    ) -> Result<RequestCredentialResult, HostApiError> {
        let Some(prompt) = self.credential_prompt.as_ref() else {
            return Err(HostApiError::Unsupported {
                method: HOST_REQUEST_CREDENTIAL.to_string(),
            });
        };
        // 空 kind 没有语义（插件应给 `password` / `token` / …），当场拒绝而不是问用户
        if params.kind.trim().is_empty() {
            return Err(HostApiError::InvalidParams {
                method: HOST_REQUEST_CREDENTIAL.to_string(),
                detail: "kind 不能为空".to_string(),
            });
        }
        let result = prompt.request_credential(params)?;
        tracing::info!(
            target: "plugin_credential",
            plugin = %self.plugin_id,
            kind = %params.kind,
            save_as = params.save_as.as_deref().unwrap_or(""),
            remembered = result.remembered,
            "插件申请凭据引用（host.request_credential）"
        );
        Ok(result)
    }

    /// 让插件**弹一条通知**：渲染与点击回传归设施；这里只做「没设施就如实
    /// Unsupported」+ 一条审计（插件 / 级别 / 标题 / 按钮数，**不记正文**）。
    ///
    /// 标题/正文/按钮都过窗截断：`title` 会进审计日志（一条超长标题等于让插件
    /// 往 `app_logs` 里写大段文本，绕过 `host.log` 的体积约束），正文进渲染面
    /// （一整屏的通知既盖住工作区也点不到关闭按钮）。按钮超量则尾部丢弃——
    /// 插件声称有 20 个动作时，用户实际也只能点有限几个。
    fn notify(&mut self, params: &NotifyParams) -> Result<NotifyResult, HostApiError> {
        let Some(notifier) = self.notifier.as_ref() else {
            return Err(HostApiError::Unsupported {
                method: HOST_NOTIFY.to_string(),
            });
        };
        let capped = cap_notify_params(params);
        let result = notifier.notify(&capped)?;
        tracing::info!(
            target: "plugin_notify",
            plugin = %self.plugin_id,
            level = ?capped.level,
            title = %capped.title,
            actions = capped.actions.len(),
            actions_dropped = params.actions.len().saturating_sub(capped.actions.len()),
            clicked = result.clicked.as_deref().unwrap_or(""),
            "插件弹通知（host.notify）"
        );
        Ok(result)
    }

    /// 把引用换成一次性字节。
    ///
    /// 审计：**每次成功解析都留一条**（插件 id / 引用 / 字节数，不含值）。
    /// 凭据一旦离开宿主就收不回来，能留下的证据只有"谁在什么时候取了哪条"。
    fn resolve_secret(
        &mut self,
        params: &ResolveSecretParams,
    ) -> Result<ResolveSecretResult, HostApiError> {
        let Some(secrets) = self.secrets.as_ref() else {
            return Err(HostApiError::Unsupported {
                method: HOST_SECRET_RESOLVE.to_string(),
            });
        };
        let reference = params.secret_ref.secret_ref.as_str();
        let value = secrets.resolve(reference).map_err(secret_err_to_api)?;
        tracing::info!(
            target: "plugin_secret",
            plugin = %self.plugin_id,
            reference = reference,
            bytes = value.len(),
            "插件通过 host.secret.resolve 取走凭据（一次）"
        );
        Ok(ResolveSecretResult { value })
    }

    fn storage_get(&mut self, params: &StorageGetParams) -> Result<StorageGetResult, HostApiError> {
        self.store.get(
            &params.key,
            namespace_or_default(params.namespace.as_deref(), &self.plugin_id),
        )
    }

    fn storage_set(&mut self, params: &StorageSetParams) -> Result<(), HostApiError> {
        let namespace = namespace_or_default(params.namespace.as_deref(), &self.plugin_id);
        // `bytes` 由落盘处返回（与磁盘文件大小同一份数字）；值本身不进审计。
        let bytes = self
            .store
            .set(&params.key, &params.value, namespace, params.ttl_secs)?;
        // 审计只记「写了多大」，**不记值**：值里可能是令牌或用户数据；
        // 磁盘被写满时这条是唯一能定位到是哪个插件哪个键的证据。
        tracing::info!(
            target: "plugin_storage",
            plugin = %self.plugin_id,
            namespace = %namespace,
            key = %params.key,
            bytes,
            ttl_secs = params.ttl_secs.unwrap_or(0),
            "插件写入宿主存储（host.storage.set）"
        );
        Ok(())
    }

    /// 在宿主已有的 SSH 连接上开一条本地转发，并把**审计**留在宿主侧。
    ///
    /// 审计口径（与 `resolve_secret` 同一种思路：留在宿主就能留证据）：
    /// 插件 id / 连接 id / 远端目标 / 实际端口 / 空闲秒数，**不含凭据、不含 URL**。
    fn ssh_open_tunnel(
        &mut self,
        params: &SshOpenTunnelParams,
    ) -> Result<SshOpenTunnelResult, HostApiError> {
        let Some(tunnel) = self.ssh_tunnel.as_ref() else {
            return Err(HostApiError::Unsupported {
                method: HOST_SSH_OPEN_TUNNEL.to_string(),
            });
        };
        let result = tunnel.open_tunnel(params)?;
        tracing::info!(
            target: "plugin_tunnel",
            plugin = %self.plugin_id,
            ssh_connection = %params.ssh_connection_id,
            remote = %format!("{}:{}", params.remote_host, params.remote_port),
            local_port = result.local_port,
            session_ref = %result.session_ref,
            "插件通过 host.ssh.open_tunnel 申请隧道"
        );
        Ok(result)
    }

    fn ssh_close_tunnel(&mut self, params: &SshCloseTunnelParams) -> Result<(), HostApiError> {
        let Some(tunnel) = self.ssh_tunnel.as_ref() else {
            return Err(HostApiError::Unsupported {
                method: HOST_SSH_CLOSE_TUNNEL.to_string(),
            });
        };
        tunnel.close_tunnel(params)?;
        tracing::info!(
            target: "plugin_tunnel",
            plugin = %self.plugin_id,
            session_ref = %params.session_ref,
            "插件归还隧道（host.ssh.close_tunnel）"
        );
        Ok(())
    }

    fn log(&mut self, params: &LogParams) -> Result<(), HostApiError> {
        // module 作结构化字段、fields 原样带上，与宿主自己的日志同一条线
        // （`app_logs` 表 / tracing）。tracing 的 `target:` 只接受常量字符串，
        // 运行时 module 只能走字段。
        //
        // **过窗截断**（不是拒绝）：一条 100MB 的 message 会让 `app_logs` 单行撑爆、
        // 也让内存尖峰一次；但整条丢掉又会让插件"日志消失了"。所以按字符预算切一刀
        // 并留 `truncated` 标记——证据在，体积可控。
        let module = cap_log_module(params.module.as_deref().unwrap_or("plugin"));
        let message = cap_log_message(&params.message);
        let fields = cap_log_fields(&params.fields);
        let truncated = message.is_truncated() || fields.is_truncated();
        match params.level {
            LogLevel::Trace => {
                tracing::trace!(module = %module, fields = %fields, truncated, "{}", message)
            }
            LogLevel::Debug => {
                tracing::debug!(module = %module, fields = %fields, truncated, "{}", message)
            }
            LogLevel::Info => {
                tracing::info!(module = %module, fields = %fields, truncated, "{}", message)
            }
            LogLevel::Warn => {
                tracing::warn!(module = %module, fields = %fields, truncated, "{}", message)
            }
            LogLevel::Error => {
                tracing::error!(module = %module, fields = %fields, truncated, "{}", message)
            }
        }
        Ok(())
    }
}

/// 插件日志的单条上限（字符数，不是字节）。
///
/// 定这套数的依据：宿主自己的日志一条通常几十到几百字符，4 KiB 已经够长错误栈；
/// 结构化字段 16 KiB 能容纳一个中等 JSON 诊断快照。超出的部分截断并打标。
pub const MAX_LOG_MESSAGE_CHARS: usize = 4 * 1024;
pub const MAX_LOG_FIELDS_CHARS: usize = 16 * 1024;
pub const MAX_LOG_MODULE_CHARS: usize = 64;

/// 截断标记（ASCII，便于检索；也能说明"这条不是插件写的全文"）。
const TRUNCATION_MARK: &str = "…[truncated]";

/// 截断后的文本 + 是否真的切过。
#[derive(Debug, Clone)]
pub struct CappedText {
    text: String,
    truncated: bool,
}

impl CappedText {
    pub fn as_str(&self) -> &str {
        &self.text
    }
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }
    /// 取走文本（构造 `NotifyParams` 这类按值字段时用）。
    pub fn into_text(self) -> String {
        self.text
    }
}

impl std::fmt::Display for CappedText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// 按**字符**预算截断（不按字节：CJK 一个字符 3 字节，按字节切会把"中文日志"切得比英文短一半）。
fn cap_chars(input: &str, max_chars: usize) -> CappedText {
    // 先按字符数快速判，绝大多数日志不进 `char_indices` 遍历
    for (count, (idx, _)) in input.char_indices().enumerate() {
        if count == max_chars {
            let mut text = String::with_capacity(idx + TRUNCATION_MARK.len());
            text.push_str(&input[..idx]);
            text.push_str(TRUNCATION_MARK);
            return CappedText {
                text,
                truncated: true,
            };
        }
    }
    CappedText {
        text: input.to_string(),
        truncated: false,
    }
}

fn cap_log_message(message: &str) -> CappedText {
    cap_chars(message, MAX_LOG_MESSAGE_CHARS)
}

fn cap_log_module(module: &str) -> CappedText {
    cap_chars(module, MAX_LOG_MODULE_CHARS)
}

/// 结构化字段：先序列化再看长度。`null`/空对象原样保留（不影响既有日志形状）。
fn cap_log_fields(fields: &serde_json::Value) -> CappedText {
    let serialized = fields.to_string();
    cap_chars(&serialized, MAX_LOG_FIELDS_CHARS)
}

// ============================================================================
// 插件 KV 存储（每个 key 一个文件 + 原子 rename）
// ============================================================================

/// 单条记录的落盘形状：`value` 原样，`expires_at`（unix 秒）缺省 = 永久。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct KvEntry {
    value: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<u64>,
}

/// 插件级 KV：`<plugin_data_dir>/host-storage/<namespace>/<key>.json`。
#[derive(Debug)]
pub struct PluginKvStore {
    base: PathBuf,
}

/// 单条值的落盘上限（1 MiB）。
///
/// 这不是精密配额，是**哨兵**：`host-storage` 只放插件的小块状态（令牌、游标、偏好），
/// 一条记录写进几 MB 说明它把这里当成数据仓库用了——那会直接吃掉用户的系统盘
/// （本项目已经两次因为磁盘写满导致构建失败）。大对象该放插件自己的数据目录，
/// 由插件自己承担配额与清理。
pub const MAX_VALUE_BYTES: usize = 1 << 20;

/// 临时文件名里的自增序号（进程号 + 序号 = 同一 key 的并发写不共用同一份 tmp）。
static TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// namespace 缺省 / 空白 → 插件 id。
///
/// 缺省是协议写明过的（"默认当前插件"）；空白串是**同一个意图的另一种写法**
/// （插件从配置里读到空字符串就当默认用）。不归一的话，空白会落到 `is_safe_segment`
/// 的"字符集不安全"分支，报一个和真实原因无关的错误。
fn namespace_or_default<'a>(namespace: Option<&'a str>, plugin_id: &'a str) -> &'a str {
    match namespace {
        Some(ns) if !ns.trim().is_empty() => ns,
        _ => plugin_id,
    }
}

/// key / namespace 只允许安全字符：不拼进路径的文件名不能带分隔符与点段。
fn is_safe_segment(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

impl PluginKvStore {
    fn file_for(&self, key: &str, namespace: &str) -> Result<PathBuf, HostApiError> {
        // 空 key 与"字符集不安全"是两回事：报同一个错会让插件去查编码问题，
        // 而真实原因只是它没给键。
        if key.trim().is_empty() {
            return Err(HostApiError::Rejected {
                detail: "storage key 不能为空".to_string(),
            });
        }
        if !is_safe_segment(key) || !is_safe_segment(namespace) {
            return Err(HostApiError::Rejected {
                detail: format!("storage key/namespace 含不安全字符：key={key:?} ns={namespace:?}"),
            });
        }
        Ok(self.base.join(namespace).join(format!("{key}.json")))
    }

    /// `now` 由调用方传入（provider 用系统时间；测试可以钉在过去 / 未来验证过期）。
    pub fn get_at(
        &self,
        key: &str,
        namespace: &str,
        now: u64,
    ) -> Result<StorageGetResult, HostApiError> {
        let path = self.file_for(key, namespace)?;
        let Ok(raw) = std::fs::read(&path) else {
            // 文件不存在 = 键不存在（读路径不做 create_dir，避免 get 产生副作用）
            return Ok(StorageGetResult::default());
        };
        let entry: KvEntry = serde_json::from_slice(&raw).map_err(|e| HostApiError::Internal {
            detail: format!("storage 记录损坏（{}）：{e}", path.display()),
        })?;
        // 过期：删掉再当不存在（懒清理，不留死数据）
        if let Some(at) = entry.expires_at
            && now >= at
        {
            let _ = std::fs::remove_file(&path);
            return Ok(StorageGetResult::default());
        }
        Ok(StorageGetResult {
            value: Some(entry.value),
        })
    }

    pub fn get(&self, key: &str, namespace: &str) -> Result<StorageGetResult, HostApiError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.get_at(key, namespace, now)
    }

    pub fn set(
        &self,
        key: &str,
        value: &serde_json::Value,
        namespace: &str,
        ttl_secs: Option<u32>,
    ) -> Result<u64, HostApiError> {
        let path = self.file_for(key, namespace)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| HostApiError::Internal {
                detail: format!("storage 目录创建失败（{}）：{e}", dir.display()),
            })?;
        }
        // `ttl_secs = 0` 与 `None` 同义（永久）：写下去立刻过期不是"零秒后删"该有的语义
        let expires_at = ttl_secs.filter(|ttl| *ttl > 0).map(|ttl| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() + u64::from(ttl))
                .unwrap_or(0)
        });
        let entry = KvEntry {
            value: value.clone(),
            expires_at,
        };
        let body = serde_json::to_vec(&entry).map_err(|e| HostApiError::Internal {
            detail: format!("storage 序列化失败：{e}"),
        })?;
        if body.len() > MAX_VALUE_BYTES {
            return Err(HostApiError::Rejected {
                detail: format!(
                    "storage 记录过大（{} 字节 > 上限 {MAX_VALUE_BYTES}）：host-storage 只放小块状态，\
                     大对象请放在插件自己的数据目录",
                    body.len()
                ),
            });
        }
        // 原子写：**唯一**临时名 + rename。固定名（`key.json.tmp`）在插件多实例并发写
        // 同一 key 时会互相截断：A 的 tmp 被 B 覆盖后 A rename 走的是 B 的内容。
        let tmp = path.with_extension(format!(
            "json.{}.{}.tmp",
            std::process::id(),
            TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::write(&tmp, &body).map_err(|e| HostApiError::Internal {
            detail: format!("storage 写入失败（{}）：{e}", tmp.display()),
        })?;
        std::fs::rename(&tmp, &path).map_err(|e| HostApiError::Internal {
            detail: format!("storage 落盘失败（{}）：{e}", path.display()),
        })?;
        // 返回落盘字节数：调用方（provider 的审计）不必再把同一个值序列化一遍。
        // 1 MiB 上限下这是"多一次无谓序列化"，但审计里 `bytes` 与磁盘上文件的
        // 大小必须是**同一份数字**，两个来源迟早会分叉。
        Ok(body.len() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidecar::host::{NotifyParams, SecretRef};
    use serde_json::json;

    fn store_in(tmp: &std::path::Path) -> PluginKvStore {
        PluginKvStore {
            base: tmp.to_path_buf(),
        }
    }

    /// 每个测试独立临时目录（并发跑时共用同一目录会互相 remove_dir_all）。
    fn tmp_dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("rds-host-store-{}-{name}", std::process::id()))
    }

    // ---- storage 语义 ----

    // ---- host.log 过窗截断 ----

    #[test]
    fn log_caps_message_fields_and_module_by_chars() {
        // 短消息原样通过
        let short = cap_log_message("连上了");
        assert_eq!(short.as_str(), "连上了");
        assert!(!short.is_truncated());

        // 长消息（CJK）按字符切，不按字节切：截断后仍是可读中文 + 标记
        let long = "拖".repeat(MAX_LOG_MESSAGE_CHARS + 100);
        let capped = cap_log_message(&long);
        assert!(capped.is_truncated());
        assert!(capped.as_str().ends_with(TRUNCATION_MARK));
        let kept = capped
            .as_str()
            .strip_suffix(TRUNCATION_MARK)
            .unwrap_or_default();
        assert_eq!(kept.chars().count(), MAX_LOG_MESSAGE_CHARS);
        // 全部是完整汉字（没有把某个字符的字节切开）
        assert!(kept.chars().all(|c| c == '拖'));

        // module 也限长，避免插件把整段堆栈塞进字段名
        let long_module = "m".repeat(MAX_LOG_MODULE_CHARS + 10);
        let m = cap_log_module(&long_module);
        assert!(m.is_truncated());
        assert_eq!(
            m.as_str()
                .strip_suffix(TRUNCATION_MARK)
                .unwrap_or_default()
                .len(),
            MAX_LOG_MODULE_CHARS
        );

        // 结构化字段：小对象原样（可被 JSON 再解析），超限只切字面
        let small = cap_log_fields(&json!({"rows": 3}));
        assert!(!small.is_truncated());
        let parsed: serde_json::Value = serde_json::from_str(small.as_str()).unwrap();
        assert_eq!(parsed["rows"], 3);

        let big = cap_log_fields(&json!({"blob": "x".repeat(MAX_LOG_FIELDS_CHARS + 50)}));
        assert!(big.is_truncated());
        assert!(big.as_str().ends_with(TRUNCATION_MARK));
    }

    #[test]
    fn log_through_provider_does_not_panic_on_huge_input() {
        let dir = tmp_dir("log_caps");
        let _ = std::fs::remove_dir_all(&dir);
        let mut p = DefaultHostProvider {
            plugin_id: "com.example.ext".into(),
            store: PluginKvStore { base: dir.clone() },
            secrets: None,
            ssh_tunnel: None,
            credential_prompt: None,
            notifier: None,
        };
        let params = LogParams {
            level: crate::sidecar::host::LogLevel::Error,
            message: "x".repeat(MAX_LOG_MESSAGE_CHARS * 10),
            module: Some("y".repeat(MAX_LOG_MODULE_CHARS * 10)),
            fields: json!({"noise": "z".repeat(MAX_LOG_FIELDS_CHARS * 2)}),
        };
        // 无订阅器时 `tracing` 丢弃事件；这里验证的是"永不为嘴大输入付出崩溃代价"
        assert!(p.log(&params).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn storage_set_get_round_trips_any_json() {
        let dir = tmp_dir("set_get");
        let _ = std::fs::remove_dir_all(&dir);
        let store = store_in(&dir);

        let value = serde_json::json!({"a": [1, 2, 3], "ok": true, "s": "文本"});
        store
            .set("conn.1", &value, "com.example.ext", None)
            .unwrap();
        let got = store.get("conn.1", "com.example.ext").unwrap();
        assert_eq!(got.value, Some(value));

        // 默认 namespace（协议：默认扩展 id）由 provider 层补，store 层不猜
        assert!(store.get("conn.1", "other").unwrap().value.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn storage_namespaces_are_isolated() {
        let dir = tmp_dir("namespaces");
        let _ = std::fs::remove_dir_all(&dir);
        let store = store_in(&dir);

        store.set("k", &json!("a"), "ns1", None).unwrap();
        store.set("k", &json!("b"), "ns2", None).unwrap();
        assert_eq!(store.get("k", "ns1").unwrap().value, Some(json!("a")));
        assert_eq!(store.get("k", "ns2").unwrap().value, Some(json!("b")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn storage_ttl_expires_and_cleans() {
        let dir = tmp_dir("ttl");
        let _ = std::fs::remove_dir_all(&dir);
        let store = store_in(&dir);

        store.set("short", &json!("v"), "ns", Some(60)).unwrap();
        // expires_at 是**绝对 unix 秒**（set 时 = now + ttl），get_at 也要传绝对时间
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        // 未过期：now 在 expires_at 之前
        assert_eq!(
            store.get_at("short", "ns", now).unwrap().value,
            Some(json!("v"))
        );
        // 已过期：返回 None 且文件被清掉
        assert!(
            store
                .get_at("short", "ns", now + 61)
                .unwrap()
                .value
                .is_none()
        );
        assert!(!store.base.join("ns").join("short.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn storage_rejects_unsafe_key_and_namespace() {
        let dir = tmp_dir("unsafe");
        let _ = std::fs::remove_dir_all(&dir);
        let store = store_in(&dir);

        assert!(matches!(
            store.set("../evil", &json!(1), "ns", None),
            Err(HostApiError::Rejected { .. })
        ));
        assert!(matches!(
            store.set("k", &json!(1), "a/b", None),
            Err(HostApiError::Rejected { .. })
        ));
        assert!(matches!(
            store.get("..", "ns").unwrap_err(),
            HostApiError::Rejected { .. }
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `ttl_secs = 0` 与 `None` 同义：永久。写下去立刻过期等于写了个空。
    #[test]
    fn storage_zero_ttl_means_permanent() {
        let dir = tmp_dir("ttl_zero");
        let _ = std::fs::remove_dir_all(&dir);
        let store = store_in(&dir);

        store.set("forever", &json!("v"), "ns", Some(0)).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        // 哪怕是现在 + 一年，也还在
        assert_eq!(
            store
                .get_at("forever", "ns", now + 365 * 24 * 3600)
                .unwrap()
                .value,
            Some(json!("v"))
        );
        // 与不传 ttl 的记录同形状（expires_at 都不写）
        let raw = std::fs::read_to_string(dir.join("ns").join("forever.json")).unwrap();
        assert!(!raw.contains("expires_at"), "{raw}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 单值上限是哨兵，不是配额：超一点就拒，且报错说清"该放哪"。
    #[test]
    fn storage_rejects_oversized_values() {
        let dir = tmp_dir("oversize");
        let _ = std::fs::remove_dir_all(&dir);
        let store = store_in(&dir);

        let huge = "x".repeat(MAX_VALUE_BYTES + 1);
        let err = store
            .set("big", &json!(huge), "ns", None)
            .expect_err("超过上限必须拒");
        assert!(matches!(err, HostApiError::Rejected { .. }), "{err:?}");
        assert!(
            !dir.join("ns").join("big.json").exists(),
            "拒了就不该留文件"
        );
        // 没有残留临时文件（失败发生在写盘之前）
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
                    .collect()
            })
            .unwrap_or_default();
        assert!(leftovers.is_empty(), "不该留临时文件：{leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 写完不留 `.tmp`：临时文件名每次都不同（进程号 + 序号），rename 之后必须干净。
    #[test]
    fn storage_leaves_no_temp_files_and_repeated_writes_win() {
        let dir = tmp_dir("tmp_clean");
        let _ = std::fs::remove_dir_all(&dir);
        let store = store_in(&dir);

        store.set("k", &json!("first"), "ns", None).unwrap();
        store.set("k", &json!("second"), "ns", None).unwrap();
        assert_eq!(
            store.get("k", "ns").unwrap().value,
            Some(json!("second")),
            "最后一次写赢"
        );

        let mut tmp_files = Vec::new();
        let mut walk = vec![dir.clone()];
        while let Some(d) = walk.pop() {
            if let Ok(rd) = std::fs::read_dir(&d) {
                for entry in rd.filter_map(|e| e.ok()) {
                    let path = entry.path();
                    if path.is_dir() {
                        walk.push(path);
                    } else if path.to_string_lossy().ends_with(".tmp") {
                        tmp_files.push(path);
                    }
                }
            }
        }
        assert!(tmp_files.is_empty(), "不该有残留临时文件：{tmp_files:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- provider 层 ----

    #[test]
    fn provider_defaults_namespace_to_plugin_id() {
        let dir = tmp_dir("provider_default_ns");
        let _ = std::fs::remove_dir_all(&dir);
        // 把 base 指到临时目录：DefaultHostProvider 默认走 paths::plugin_data_dir，
        // 测试里手工构造同构 store 验证默认 namespace 的语义。
        let mut provider = DefaultHostProvider {
            plugin_id: "com.example.ext".into(),
            store: store_in(&dir),
            secrets: None,
            ssh_tunnel: None,
            credential_prompt: None,
            notifier: None,
        };
        provider
            .storage_set(&StorageSetParams {
                key: "k".into(),
                value: json!({"n": 1}),
                namespace: None,
                ttl_secs: None,
            })
            .unwrap();
        let got = provider
            .storage_get(&StorageGetParams {
                key: "k".into(),
                namespace: None,
            })
            .unwrap();
        assert_eq!(got.value, Some(json!({"n": 1})));
        // 落点确实在默认 namespace（= plugin_id）下
        assert!(dir.join("com.example.ext").join("k.json").exists());

        // 空白 namespace 与缺省同义（插件把空字符串当默认是常见写法）
        provider
            .storage_set(&StorageSetParams {
                key: "k2".into(),
                value: json!({"n": 2}),
                namespace: Some("   ".into()),
                ttl_secs: None,
            })
            .unwrap();
        assert!(dir.join("com.example.ext").join("k2.json").exists());
        // Windows 会把「只有空格的路径段」规范化掉，`dir.join("   ").exists()` 会指向
        // 父目录本身（恒真），所以这里数目录条数，而不是赌一个空格目录不存在。
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "base 下只该有 plugin_id 一个子目录"
        );

        // 空 key 报「不能为空」，不是「含不安全字符」（后者会把排查引到编码上）
        let err = provider
            .storage_set(&StorageSetParams {
                key: "  ".into(),
                value: json!(1),
                namespace: None,
                ttl_secs: None,
            })
            .unwrap_err();
        match err {
            HostApiError::Rejected { detail } => assert!(detail.contains("不能为空"), "{detail}"),
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `set` 的返回值就是落盘字节数——审计里记 `bytes` 时不该再序列化第二次。
    #[test]
    fn storage_set_returns_the_bytes_it_wrote() {
        let dir = tmp_dir("set_bytes");
        let _ = std::fs::remove_dir_all(&dir);
        let store = store_in(&dir);
        let value = json!({"token": "abc", "n": 42});
        let bytes = store.set("k", &value, "ns", None).unwrap();
        let on_disk = std::fs::metadata(dir.join("ns").join("k.json"))
            .unwrap()
            .len();
        assert_eq!(bytes, on_disk, "审计 bytes 必须等于磁盘文件大小");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn provider_log_accepts_all_levels() {
        let mut p = DefaultHostProvider::new("com.example.ext");
        for (level, message) in [
            (LogLevel::Trace, "t"),
            (LogLevel::Debug, "d"),
            (LogLevel::Info, "i"),
            (LogLevel::Warn, "w"),
            (LogLevel::Error, "e"),
        ] {
            assert!(
                p.log(&LogParams {
                    level,
                    message: message.into(),
                    module: Some("m".into()),
                    fields: json!({"f": 1}),
                })
                .is_ok()
            );
        }
    }

    #[test]
    fn provider_unsupported_methods_stay_unsupported() {
        // notify / credential / ssh 未接线：trait 默认返回 Unsupported，宿主不假装有
        let mut p = DefaultHostProvider::new("com.example.ext");
        assert!(matches!(
            p.notify(&NotifyParams {
                level: crate::sidecar::host::NotifyLevel::Info,
                title: "hi".into(),
                body: String::new(),
                duration_ms: None,
                actions: vec![],
            }),
            Err(HostApiError::Unsupported { .. })
        ));
    }

    /// 没注入凭据后端时，`secret.resolve` 必须是**可读的** Unsupported，
    /// 而不是空值、也不是超时。
    #[test]
    fn resolve_secret_without_backend_is_unsupported() {
        let mut p = DefaultHostProvider::new("com.example.ext");
        let err = p
            .resolve_secret(&ResolveSecretParams {
                secret_ref: SecretRef::new("kss://auth/a1/password"),
            })
            .unwrap_err();
        assert!(matches!(err, HostApiError::Unsupported { .. }), "{err:?}");
    }

    #[test]
    fn resolve_secret_with_backend_returns_base64_on_the_wire() {
        #[derive(Debug)]
        struct Mock;
        impl SecretStore for Mock {
            fn resolve(&self, reference: &str) -> Result<Vec<u8>, SecretStoreError> {
                if reference == "kss://auth/a1/password" {
                    Ok(b"p@ss".to_vec())
                } else {
                    Err(SecretStoreError::NotFound(reference.to_string()))
                }
            }
        }

        let mut p = DefaultHostProvider::new("com.example.ext").with_secret_store(Arc::new(Mock));
        let got = p
            .resolve_secret(&ResolveSecretParams {
                secret_ref: SecretRef::new("kss://auth/a1/password"),
            })
            .unwrap();
        assert_eq!(got.value, b"p@ss".to_vec());

        // 引用不存在 → 明确 Rejected（不是 Internal，也不伪装成参数错误）
        let err = p
            .resolve_secret(&ResolveSecretParams {
                secret_ref: SecretRef::new("kss://auth/nope/password"),
            })
            .unwrap_err();
        assert!(matches!(err, HostApiError::Rejected { .. }), "{err:?}");
    }

    // ---- host.notify ----

    #[test]
    fn notify_params_are_windowed_before_they_reach_the_ui_or_the_log() {
        let params = NotifyParams {
            level: crate::sidecar::host::NotifyLevel::Error,
            title: "标".repeat(MAX_NOTIFY_TITLE_CHARS + 50),
            body: "文".repeat(MAX_NOTIFY_BODY_CHARS + 500),
            duration_ms: None,
            actions: (0..MAX_NOTIFY_ACTIONS + 3)
                .map(|i| crate::sidecar::host::NotifyAction {
                    id: format!("act-{i}"),
                    label: "按钮".repeat(30),
                    primary: i == 0,
                })
                .collect(),
        };
        let capped = cap_notify_params(&params);

        assert_eq!(
            capped.title.chars().count(),
            MAX_NOTIFY_TITLE_CHARS + TRUNCATION_MARK.chars().count()
        );
        assert!(capped.title.ends_with(TRUNCATION_MARK));
        assert_eq!(
            capped.body.chars().count(),
            MAX_NOTIFY_BODY_CHARS + TRUNCATION_MARK.chars().count()
        );
        // 按钮超量：保留前 MAX_NOTIFY_ACTIONS 个（顺序不变），尾部丢弃
        assert_eq!(capped.actions.len(), MAX_NOTIFY_ACTIONS);
        assert_eq!(capped.actions[0].id, "act-0");
        assert!(capped.actions[0].primary);
        assert_eq!(
            capped.actions[0].label.chars().count(),
            MAX_NOTIFY_ACTION_LABEL_CHARS + TRUNCATION_MARK.chars().count()
        );

        // 短参数不改一字（避免"所有通知都带截断标记"）
        let short = notify_params();
        let out = cap_notify_params(&short);
        assert_eq!(out.title, short.title);
        assert_eq!(out.body, short.body);
        assert_eq!(out.actions.len(), 1);
    }

    fn notify_params() -> NotifyParams {
        NotifyParams {
            level: crate::sidecar::host::NotifyLevel::Warning,
            title: "驱动返回了 3 行错误".into(),
            body: "SELECT … 的口令字段被抹掉了".into(),
            duration_ms: None,
            actions: vec![crate::sidecar::host::NotifyAction {
                id: "open-log".into(),
                label: "查看日志".into(),
                primary: true,
            }],
        }
    }

    /// 没有通知面板时如实 Unsupported（不假装用户看到了）。
    #[test]
    fn notify_without_facility_is_unsupported() {
        let mut p = DefaultHostProvider::new("com.example.ext");
        let err = p.notify(&notify_params()).unwrap_err();
        assert_eq!(
            err,
            HostApiError::Unsupported {
                method: "host.notify".into()
            }
        );
    }

    /// 注入后：请求原样下传、点击结果原样上抛（`None` 也要能表达「没人点」）。
    #[test]
    fn notify_with_facility_delegates_and_passes_clicked_through() {
        #[derive(Debug, Default)]
        struct Mock {
            seen: std::sync::Mutex<Vec<String>>,
        }
        impl HostNotifier for Mock {
            fn notify(&self, params: &NotifyParams) -> Result<NotifyResult, HostApiError> {
                self.seen.lock().unwrap().push(format!(
                    "{:?}|{}|{}",
                    params.level,
                    params.title,
                    params.actions.len()
                ));
                Ok(NotifyResult {
                    clicked: Some("open-log".into()),
                })
            }
        }

        let mock = Arc::new(Mock::default());
        let mut p = DefaultHostProvider::new("com.example.ext")
            .with_notifier(Arc::clone(&mock) as Arc<dyn HostNotifier>);

        let got = p.notify(&notify_params()).unwrap();
        assert_eq!(got.clicked.as_deref(), Some("open-log"));
        assert_eq!(
            mock.seen.lock().unwrap().as_slice(),
            ["Warning|驱动返回了 3 行错误|1"]
        );

        // 用户没点 / 超时关闭：`clicked: None` 必须原样回来（不能被当成失败）
        #[derive(Debug)]
        struct Silent;
        impl HostNotifier for Silent {
            fn notify(&self, _params: &NotifyParams) -> Result<NotifyResult, HostApiError> {
                Ok(NotifyResult::default())
            }
        }
        let mut p = DefaultHostProvider::new("com.example.ext")
            .with_notifier(Arc::new(Silent) as Arc<dyn HostNotifier>);
        assert_eq!(p.notify(&notify_params()).unwrap().clicked, None);
    }

    // ---- host.request_credential（C2c） ----

    fn credential_params() -> RequestCredentialParams {
        RequestCredentialParams {
            kind: "password".into(),
            prompt: Some("请输入数据库口令".into()),
            save_as: Some("prod-db".into()),
            remember_option: true,
            retry_count: Some(1),
        }
    }

    /// 没有 UI 通道时必须是**可读的** Unsupported（不假装能问用户）。
    #[test]
    fn request_credential_without_facility_is_unsupported() {
        let mut p = DefaultHostProvider::new("com.example.ext");
        let err = p.request_credential(&credential_params()).unwrap_err();
        assert_eq!(
            err,
            HostApiError::Unsupported {
                method: "host.request_credential".into()
            }
        );
    }

    /// 注入设施后：请求原样下传、引用与 remembered 原样上抛；kind 为空当场拒绝、
    /// 不惊动设施（没有「问用户一个没有语义的问题」这种事）。
    #[test]
    fn request_credential_with_facility_delegates_and_rejects_empty_kind() {
        #[derive(Debug, Default)]
        struct Mock {
            calls: std::sync::Mutex<Vec<String>>,
        }
        impl HostCredentialPrompt for Mock {
            fn request_credential(
                &self,
                params: &RequestCredentialParams,
            ) -> Result<RequestCredentialResult, HostApiError> {
                self.calls.lock().unwrap().push(format!(
                    "{}|{}",
                    params.kind,
                    params.save_as.clone().unwrap_or_default()
                ));
                Ok(RequestCredentialResult {
                    secret_ref: SecretRef::new("kss://auth/a1/password"),
                    remembered: true,
                })
            }
        }

        let mock = Arc::new(Mock::default());
        let mut p = DefaultHostProvider::new("com.example.ext")
            .with_credential_prompt(Arc::clone(&mock) as Arc<dyn HostCredentialPrompt>);

        let got = p.request_credential(&credential_params()).unwrap();
        assert_eq!(got.secret_ref.secret_ref, "kss://auth/a1/password");
        assert!(got.remembered);
        assert_eq!(mock.calls.lock().unwrap().as_slice(), ["password|prod-db"]);

        // 空 kind：InvalidParams，设施一次都没被问
        let err = p
            .request_credential(&RequestCredentialParams {
                kind: "   ".into(),
                prompt: None,
                save_as: None,
                remember_option: false,
                retry_count: None,
            })
            .unwrap_err();
        assert!(matches!(err, HostApiError::InvalidParams { .. }), "{err:?}");
        assert_eq!(mock.calls.lock().unwrap().len(), 1, "空 kind 不应触发提示");
    }

    fn open_params() -> SshOpenTunnelParams {
        SshOpenTunnelParams {
            ssh_connection_id: "ssh-prod".into(),
            remote_host: "127.0.0.1".into(),
            remote_port: 5432,
            local_port: None,
        }
    }

    /// S5：没注入隧道设施时，申请与归还都必须是**可读的** `Unsupported`。
    #[test]
    fn ssh_tunnel_without_facility_is_unsupported() {
        let mut p = DefaultHostProvider::new("com.example.ext");
        let err = p.ssh_open_tunnel(&open_params()).unwrap_err();
        assert_eq!(
            err,
            HostApiError::Unsupported {
                method: "host.ssh.open_tunnel".into()
            }
        );
        let err = p
            .ssh_close_tunnel(&SshCloseTunnelParams {
                session_ref: "sht://rds/ssh/1".into(),
            })
            .unwrap_err();
        assert_eq!(
            err,
            HostApiError::Unsupported {
                method: "host.ssh.close_tunnel".into()
            }
        );
    }

    /// 注入设施后：申请原样下传、结果原样上抛、归还也下传（幂等由设施负责）。
    #[test]
    fn ssh_tunnel_with_facility_delegates() {
        #[derive(Debug, Default)]
        struct Mock {
            opens: std::sync::Mutex<Vec<String>>,
            closes: std::sync::Mutex<Vec<String>>,
        }
        impl HostSshTunnel for Mock {
            fn open_tunnel(
                &self,
                params: &SshOpenTunnelParams,
            ) -> Result<SshOpenTunnelResult, HostApiError> {
                self.opens.lock().unwrap().push(format!(
                    "{}:{}",
                    params.ssh_connection_id, params.remote_port
                ));
                Ok(SshOpenTunnelResult {
                    session_ref: "sht://rds/ssh/1".into(),
                    local_port: 45432,
                })
            }
            fn close_tunnel(&self, params: &SshCloseTunnelParams) -> Result<(), HostApiError> {
                self.closes.lock().unwrap().push(params.session_ref.clone());
                Ok(())
            }
        }

        let mock = Arc::new(Mock::default());
        let mut p = DefaultHostProvider::new("com.example.ext")
            .with_ssh_tunnel(Arc::clone(&mock) as Arc<dyn HostSshTunnel>);

        let got = p.ssh_open_tunnel(&open_params()).unwrap();
        assert_eq!(got.local_port, 45432);
        assert_eq!(got.session_ref, "sht://rds/ssh/1");
        assert_eq!(mock.opens.lock().unwrap().as_slice(), ["ssh-prod:5432"]);

        p.ssh_close_tunnel(&SshCloseTunnelParams {
            session_ref: got.session_ref.clone(),
        })
        .unwrap();
        assert_eq!(
            mock.closes.lock().unwrap().as_slice(),
            ["sht://rds/ssh/1".to_string()]
        );
    }
}
