use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use shared::error::{CommonError, CoreError, StorageError};

use crate::sidecar::lifecycle::{Concurrency, DEFAULT_MAX_INSTANCES, ProcessSpec};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub plugin: PluginMeta,
    #[serde(default)]
    pub capabilities: PluginCapabilities,
    #[serde(default)]
    pub permissions: PluginPermissions,
    #[serde(default)]
    pub contributes: PluginContributes,
    #[serde(default)]
    pub dependencies: Vec<PluginDependency>,
    /// `[backend]`：这个插件**怎么跑**（dev-plan §4.3）。不写 `[backend]` = 只有进程内形态（前端/wasm）。
    #[serde(default)]
    pub backend: Option<PluginBackend>,
    /// `api`：这个插件实现**什么能力面**（借鉴 navop driver.json 的 `api` 命名空间）。
    ///
    /// 数据库驱动声明 `"database"`；未来 Redis / MongoDB / SSH 隧道 / 终端等 sidecar
    /// 各占一个命名空间。**不写 = 未声明**（老清单没有这个字段照常解析）。
    /// 校验只认小写字母、数字、连字符 —— 名字将来要拼进路由与市场分类，
    /// 不能允许任意字符串。
    #[serde(default)]
    pub api: Option<String>,
    /// `methods`：sidecar 轨声明的 RPC method 清单。
    ///
    /// 每一项必须是协议已知 method（[`crate::sidecar::method::ALL_METHODS`]）或以
    /// `x.` 开头的私有能力 —— 拼错的方法名等于对宿主承诺一个它不会履行的能力，
    /// **安装期就拒绝**（navop `extension-protocol/method.rs` 的 `is_allowed_declaration`
    /// 同款闸）。空 = 未声明（后端进程仍是合法 sidecar，只是没有能力声明）。
    #[serde(default)]
    pub methods: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginMeta {
    pub id: String,
    pub name: String,
    pub version: String,
    pub publisher: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    pub engines: PluginEngines,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginEngines {
    pub rdatastation: String,
}

// ========== [backend]：怎么跑 ==========

/// `[backend]` 段（dev-plan §4.3）。
///
/// 三种形态：`sidecar`（原生进程，P1 的目标）、`wasm`（进程内沙箱，P3 收紧）、
/// `script`（解释器 + 脚本，**也是子进程**，进同一个进程池）。
///
/// ⚠️ §4.3 里的 `[backend.wasm]`（entry / 限额并进来）**未实现**：那是 P3 收 wasm 时的迁移，
/// 在那之前 wasm 的入口仍在 `capabilities.wasm`；现在两处都写才是真的乱。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginBackend {
    pub kind: BackendKind,
    /// 相对**插件目录**的可执行文件（如 `bin/agent`）。
    ///
    /// 不得是绝对路径、也不得含 `..`（第三方清单给的字符串，拼路径前必过白名单；
    /// 与 `paths::validate_plugin_id` 同一个理由）。
    #[serde(default)]
    pub executable: Option<String>,
    /// `script` 型的解释器（如 `python3`；按 PATH 解析）。
    #[serde(default)]
    pub interpreter: Option<String>,
    /// 运行时语言声明（java / python）。声明后宿主要先做**运行时解析**
    /// （用户指定 → 环境变量 / PATH → third_party），解析结果填 `program`；
    /// 不写 = 不启用运行时解析（老清单原样用 `interpreter` 起进程，向后兼容）。
    #[serde(default)]
    pub runtime: Option<BackendRuntime>,
    /// `script` 型的解释器参数（如 Java 的 `-jar`），拼在解释器与脚本之间。
    #[serde(default)]
    pub interpreter_args: Vec<String>,
    /// 用户自定的额外驱动 jar（绝对路径，文件或目录；目录扫 `*.jar`）。
    ///
    /// 只对 `runtime = "java"` 有意义：宿主部署期校验存在性后，经环境变量
    /// `RDS_DRIVER_JARS`（`;` 分隔）交给 Java 壳加载——覆盖「用户自己下载 JDBC 包」
    /// 的场景，不必把 jar 塞进插件包 `lib/`。相对路径歧义大，当场拒绝。
    #[serde(default)]
    pub driver_jars: Vec<String>,
    /// 传输方式；P1 起只有 `framed`（dev-plan §4.2.1）。
    #[serde(default)]
    pub transport: BackendTransport,
    /// 协议标识（如 `rds-driver/1`）。真正的版本闸在 `initialize` 握手（proto §4.2.3），
    /// 这里只把声明的值带到手上，供诊断与「两处不一致」报警。
    #[serde(default)]
    pub protocol: Option<String>,
    /// 平台矩阵（`win-x64` / `darwin-arm64` / `linux-x64`）；**空 = 未声明**（不阻挡，向后兼容）。
    #[serde(default)]
    pub platforms: Vec<String>,
    /// 实例数上限（§4.1 规则 1）；不写 = 1。
    #[serde(default = "default_max_instances")]
    pub max_instances: usize,
}

fn default_max_instances() -> usize {
    DEFAULT_MAX_INSTANCES
}

/// 运行形态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    /// 原生子进程：宿主起进程 + stdio 二进制分帧。
    Sidecar,
    /// 进程内沙箱（无 host function 即无能力）；不进进程池。
    Wasm,
    /// 解释器 + 脚本；同样是子进程。
    Script,
}

impl BackendKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Sidecar => "sidecar",
            Self::Wasm => "wasm",
            Self::Script => "script",
        }
    }

    /// 是不是子进程形态（是就进进程池、走 `sidecar/process.rs`）。
    pub fn is_subprocess(self) -> bool {
        matches!(self, Self::Sidecar | Self::Script)
    }
}

/// 驱动 / 脚本运行时的实现语言 —— 宿主按它选**解释器解析策略**：
/// `Java` 查 `JAVA_HOME\bin\java.exe`（其次 PATH），`Python` 查 PATH 里的 python3。
/// 具体查找顺序（用户显式指定 → 环境变量 → third_party 兜底）在宿主 `runtime` 模块，
/// 这里只声明「用哪套策略」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendRuntime {
    /// Rust 原生进程（通常 kind = sidecar，无需解释器解析）。
    Rust,
    /// JVM 系驱动（JDBC）：解释器 = `java`。
    Java,
    /// Python 系驱动（DB-API）：解释器 = `python3`。
    Python,
}

impl BackendRuntime {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Java => "java",
            Self::Python => "python",
        }
    }
}

/// 传输方式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendTransport {
    /// stdio 二进制分帧（4B 大端整帧长 + 1B 种类），P1 起唯一支持。
    #[default]
    Framed,
    /// 一行一个 JSON。
    ///
    /// **故意留着这个取值**：让老形态的清单在解析期就能得到一个明确的拒绝，
    /// 而不是跑起来才发现（「不得静默退化」）。
    Jsonl,
}

impl BackendTransport {
    pub fn name(self) -> &'static str {
        match self {
            Self::Framed => "framed",
            Self::Jsonl => "jsonl",
        }
    }
}

/// 起进程要用的东西（`script` 型的脚本路径在 `args` 里）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl PluginBackend {
    /// 解析出「跑什么」（`executable` / 脚本路径都相对 `plugin_dir`）。
    ///
    /// 四道闸的顺序固定：**形态 → 传输 → 平台 → 路径**，每道都给可读原因 ——
    /// 让「起不来」当场能说清，而不是丢一句「进程启动失败」让人去猜。
    pub fn command(&self, plugin_dir: &Path) -> Result<BackendCommand, CoreError> {
        if !self.kind.is_subprocess() {
            return Err(manifest_error(format!(
                "backend.kind = {} has no process to start",
                self.kind.name()
            )));
        }
        if self.transport != BackendTransport::Framed {
            return Err(manifest_error(format!(
                "backend.transport = {} is not supported yet (P1 only supports framed)",
                self.transport.name()
            )));
        }
        if !self.supports_current_platform() {
            return Err(manifest_error(format!(
                "plugin does not declare the current platform {} (declared: {})",
                current_platform(),
                self.platforms.join(",")
            )));
        }

        match self.kind {
            BackendKind::Script => {
                // 声明了 `runtime` 的 script 允许缺省 `interpreter`（validate_backend 已放行）：
                // 这里先用运行时名占位，supervisor::from_manifest 会用解析出的解释器路径替换
                // `command.program`。老清单（无 runtime）仍必须显式给 interpreter，报错口径不变。
                let interpreter = self
                    .interpreter
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| self.runtime.map(|r| r.name().to_string()))
                    .ok_or_else(|| manifest_error("backend.interpreter is required for script"))?;
                let script = self.resolve_executable(plugin_dir)?;
                // `interpreter_args` 插在解释器与脚本之间（Java 的 `-jar` 位）；
                // 有 `runtime` 声明的清单，解释器路径会在宿主运行时解析后替换（此处形态不变）。
                let mut args = self.interpreter_args.clone();
                args.push(script.to_string_lossy().into_owned());
                Ok(BackendCommand {
                    program: PathBuf::from(interpreter),
                    args,
                })
            }
            _ => Ok(BackendCommand {
                program: self.resolve_executable(plugin_dir)?,
                args: Vec::new(),
            }),
        }
    }

    /// 声明的 `executable` 是否为合法的**相对路径**（只做形参校验，不碰文件系统）。
    ///
    /// 白名单与 wasm / frontend / icon / connection_schema 共用
    /// [`crate::layout::validate_relative_path`]：相对插件目录、POSIX `/`、
    /// 不含 `..` / 盘符 / 绝对路径。
    pub fn relative_executable(&self) -> Result<PathBuf, CoreError> {
        self.declared_executable().and_then(|declared| {
            crate::layout::validate_relative_path("backend.executable", declared)
        })
    }

    /// 拼出真实路径：`bin/<platform>/agent` 优先 → `bin/agent` → Windows `.exe` 补全。
    ///
    /// 解析规则集中在 [`crate::layout::resolve_executable`]（目录约定见
    /// `docs/architecture/plugin/plugin-layout.md`）；这里只负责把"缺字段"的口径
    /// 保持在原处（`validate_backend` 已先报过一次，运行期仍要独立可读）。
    pub fn resolve_executable(&self, plugin_dir: &Path) -> Result<PathBuf, CoreError> {
        let declared = self.declared_executable()?;
        crate::layout::resolve_executable(plugin_dir, "backend.executable", declared)
    }

    fn declared_executable(&self) -> Result<&str, CoreError> {
        self.executable
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| manifest_error("backend.executable is required for sidecar / script"))
    }

    /// 清单声明的平台里有没有当前平台（**空 = 未声明**，不阻挡）。
    pub fn supports_current_platform(&self) -> bool {
        self.platforms.is_empty() || self.platforms.iter().any(|p| *p == current_platform())
    }
}

/// 当前平台标识，与清单 `platforms` 同构（`win-x64` / `darwin-arm64` / `linux-x64`）。
pub fn current_platform() -> String {
    let os = match std::env::consts::OS {
        "windows" => "win",
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
}

fn manifest_error(message: impl Into<String>) -> CoreError {
    CoreError::common(CommonError::General(message.into()))
}

/// 贡献点 id / 设置键：与插件 id 同一套字符规则，但错误文案带字段名。
fn validate_contribution_id(field: &str, id: &str) -> Result<(), CoreError> {
    paths::validate_plugin_id(id).map_err(|_| {
        manifest_error(format!(
            "{field} 不合法：{id:?}（只允许字母/数字/./_/-，不以 . 开头，且不能为空）"
        ))
    })
}

/// 设置项 `type` 只认 JSON 基础类型，且 `default` 必须与之匹配。
///
/// 宿主表单要按 `type` 选控件；类型与默认值不一致时（例如 `type = "number"` +
/// `default = "8"`），渲染出来就是空的或错的，必须在清单期拒绝。
fn setting_default_matches(setting_type: &str, default: &serde_json::Value) -> bool {
    match setting_type {
        "boolean" => default.is_boolean(),
        "string" => default.is_string(),
        "number" => default.is_number(),
        "integer" => default.as_i64().is_some() || default.as_u64().is_some(),
        "array" => default.is_array(),
        "object" => default.is_object(),
        _ => false,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginCapabilities {
    #[serde(default)]
    pub frontend: Option<CapabilitiesFrontend>,
    #[serde(default)]
    pub wasm: Option<CapabilitiesWasm>,
    #[serde(default)]
    pub driver: Option<CapabilitiesDriver>,
}

/// `[capabilities.driver]`：驱动能力矩阵（dev-plan §4.4）。
///
/// ⚠️ **P1 只落 `concurrency`** —— 它是进程池（`lifecycle::ProcessSpec`）要用的那一项。
/// §4.4 其余字段（`schemas` / `views` / `routines` / `transactions` / `cancel` / `cursor` …）
/// 与 `DriverCapability` 门控一起在 P2 落：现在先写一份没人读的字段，只会变成「两份契约」
/// （参考实现的坑，见 §3.5）。serde 默认忽略未知键，所以现在写全字段的清单也能解析。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CapabilitiesDriver {
    /// `serial` | `parallel`；不写 = `serial`（§4.1 规则 3）。
    #[serde(default)]
    pub concurrency: Concurrency,
    /// 凭据交付方式：`inline`（默认，明文照旧随 `session.open` 交出）| `ref`
    /// （插件声明「我会用 `host.secret.resolve` 换值」，宿主就不再交明文）。
    ///
    /// 与 C3a 的 `structured_tls` 不同，这一项**必须在会话打开前**就知道：口令是
    /// `session.open` 的参数，等到 `driver.describe` 已经太晚。代价是清单可以撒谎——
    /// 但撒谎的后果是**连不上**（宿主拒参会话并报缺 `auth_ref`），不是"静默把口令
    /// 送出去且以为已经抽掉"。安全相关的开关宁可 loud-fail。
    #[serde(default)]
    pub credentials: CredentialMode,
}

/// 驱动声明的凭据交付方式（`[capabilities.driver] credentials = "inline" | "ref"`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CredentialMode {
    /// 明文随 `session.open` 交出（存量驱动；C2b 第二步之前的所有驱动）。
    #[default]
    Inline,
    /// 只交引用（`auth_ref`），明文由插件自己 `host.secret.resolve` 换。
    Ref,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilitiesFrontend {
    pub entry: String,
    #[serde(default)]
    pub activation_events: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilitiesWasm {
    pub entry: String,
    #[serde(default)]
    pub max_memory_mb: Option<usize>,
    #[serde(default)]
    pub max_cpu_time_ms: Option<u64>,
    #[serde(default)]
    pub allowed_host_functions: Vec<String>,
    /// 渲染计算轨（借鉴 dodo `mermaid source → SVG`，参考 `docs/architecture/plugin/README.md` §7）：
    /// 声明后宿主把文档源文本交给 wasm 插件的渲染函数，插件返回渲染产物（SVG / HTML）。
    /// **纯计算**，不需要 host function；函数签名约定：input = 源文本字节，output = 产物字节。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_document: Option<RenderDocumentSpec>,
}

/// 渲染计算能力声明。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderDocumentSpec {
    /// wasm 导出函数名（宿主调它传源文本、收产物）。
    #[serde(default = "default_render_function")]
    pub function: String,
    /// 支持的输入格式（`mermaid` / `dot` / `text` / …），宿主按此选渲染器。
    #[serde(default)]
    pub formats: Vec<String>,
    /// 产出格式，默认 `svg`。
    #[serde(default = "default_render_output")]
    pub output_format: String,
}

fn default_render_function() -> String {
    "render".into()
}

fn default_render_output() -> String {
    "svg".into()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginPermissions {
    #[serde(default)]
    pub frontend: Vec<String>,
    #[serde(default)]
    pub wasm: Vec<String>,
    /// sidecar 轨（驱动插件）的**进程级**权限：`spawn.child_process` / `net.connect` /
    /// `fs.read_plugin_data` / `env.inherit` / `credentials.database`。
    ///
    /// **展示与告警轨，不门控**（dev-plan §4.6.1）；安装页要逐项明示。
    #[serde(default)]
    pub sidecar: Vec<String>,
    /// 驱动轨的**数据面能力**声明：`driver.query` / `driver.metadata` /
    /// `driver.transaction` / `driver.cancel` / `driver.cursor` / `driver.arrow`。
    ///
    /// 同样是展示/告警轨；真门控在 `DriverCapabilities`（engine 侧）。
    #[serde(default)]
    pub driver: Vec<String>,
    /// 凭据口径：`"database"` = 该插件会收到你的数据库密码（dev-plan §4.6.3）。
    #[serde(default)]
    pub credentials: Option<String>,
    /// 反向 Host API（`host.*` 面）的权限声明：点分 glob（`secrets.read.*` /
    /// `host.ssh_tunnel`），由运行时 [`crate::sidecar::host::HostApiHandler`] 门控，
    /// **默认拒绝**。安装期不校验格式（glob 语义宽松），写错的最坏结果是请求被拒
    /// 并拿到可读错误，不会静默放行。
    #[serde(default)]
    pub host: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginContributes {
    #[serde(default)]
    pub commands: Vec<ContributesCommand>,
    #[serde(default)]
    pub panels: Vec<ContributesPanel>,
    #[serde(default)]
    pub drivers: Vec<ContributesDriver>,
    #[serde(default)]
    pub settings: Vec<ContributesSetting>,
    #[serde(default)]
    pub menus: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContributesCommand {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub shortcut: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContributesPanel {
    pub id: String,
    pub title: String,
    pub location: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub order: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContributesDriver {
    pub id: String,
    /// 数据库族 id（`data_source_types.id`）。族与实现是两层：一个族可以有多个驱动实现
    /// （如 `oracle` 族下同时有 Rust 原生版与 JDBC 版），用户在下拉里选一个。
    ///
    /// 不写 = 回落到 `id`：老清单（族名恰好等于驱动 id 的包）行为完全不变。
    /// 写了 = `drivers.type_id` 与 `DriverDescriptor::target_database` 都用它，
    /// 插件驱动的 id 因此可以自由命名，不必再与族名相同。
    #[serde(default)]
    pub type_id: Option<String>,
    pub display_name: String,
    #[serde(default)]
    pub default_port: Option<u16>,
    #[serde(default)]
    pub connection_schema: Option<String>,
    /// JDBC / DB-API 的 URL 模板（`{host}` `{port}` `{database}` `{username}`
    /// `{password}` `{file_path}` 占位符由引擎连接配置替换；如
    /// `jdbc:oracle:thin:@//{host}:{port}/{database}`）。
    /// 连接表单填的标准五件套据此拼 URL，驱动壳不需要每库写死 URL 形状。
    #[serde(default)]
    pub url_template: Option<String>,
    #[serde(default)]
    pub features: Vec<String>,
    /// 数据库族目录（`data_source_types.category`）分类：插件驱动行落库时用；
    /// 不写 = `relational`。只认 `relational` / `file-based` / `analytics` / `nosql`
    /// 四个值——连接对话框的类型树按这四类分节，别的值会让该族在树里不可见。
    #[serde(default)]
    pub category: Option<String>,
}

impl ContributesDriver {
    /// 落库与注册期共用的族取值（单一真源）。
    ///
    /// 声明了 `type_id` 就用它——先 `trim` 再转小写：`type_id` 是 `data_source_types.id`
    /// 的外键，大小写或首尾空白不一致会在同一族里造出两个 id，用户在连接对话框会看到
    /// 两个「MySQL」。没写、或写了个纯空白，才回落为驱动 id（老清单行为不变）。
    ///
    /// **只规范化族，不动驱动 id**：id 是注册键、也是连接记录里的取值，改大小写会让
    /// 存量连接对不上。
    pub fn effective_type_id(&self) -> String {
        self.type_id
            .as_deref()
            .map(|family| family.trim().to_ascii_lowercase())
            .filter(|family| !family.is_empty())
            .unwrap_or_else(|| self.id.clone())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContributesSetting {
    pub key: String,
    #[serde(rename = "type")]
    pub setting_type: String,
    pub default: serde_json::Value,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginDependency {
    pub id: String,
    pub version: String,
}

impl PluginManifest {
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.plugin.id.is_empty() {
            return Err(CoreError::common(CommonError::General(
                "Manifest missing required field: plugin.id".into(),
            )));
        }
        if self.plugin.name.is_empty() {
            return Err(CoreError::common(CommonError::General(
                "Manifest missing required field: plugin.name".into(),
            )));
        }
        if self.plugin.version.is_empty() {
            return Err(CoreError::common(CommonError::General(
                "Manifest missing required field: plugin.version".into(),
            )));
        }
        if self.capabilities.frontend.is_none()
            && self.capabilities.wasm.is_none()
            && self.backend.is_none()
        {
            return Err(manifest_error(
                "Manifest must declare at least one runtime form: backend / capabilities.frontend / capabilities.wasm",
            ));
        }
        self.validate_backend()?;
        self.validate_asset_paths()?;
        self.validate_api()?;
        self.validate_methods()?;
        self.validate_contributes()?;
        Ok(())
    }

    /// 清单里所有"指文件"的字段统一过路径白名单。
    ///
    /// 这些字段都会被宿主拼进插件目录（wasm 模块 / 前端模块 / 插件图标 /
    /// 驱动连接 schema），写 `../` 或盘符就能读到目录外，所以与
    /// `backend.executable` 共用同一道闸。这里只校验**形态**，不查存在性：
    /// 入口是否存在由安装期 [`crate::layout::check_declared_entries`] 负责
    /// （图标 / schema 这类展示与声明式资产缺失不阻断安装）。
    fn validate_asset_paths(&self) -> Result<(), CoreError> {
        if let Some(icon) = &self.plugin.icon {
            crate::layout::validate_relative_path("plugin.icon", icon)?;
        }
        if let Some(wasm) = &self.capabilities.wasm {
            crate::layout::validate_relative_path("capabilities.wasm.entry", &wasm.entry)?;
        }
        if let Some(frontend) = &self.capabilities.frontend {
            crate::layout::validate_relative_path("capabilities.frontend.entry", &frontend.entry)?;
        }
        for driver in &self.contributes.drivers {
            if let Some(schema) = &driver.connection_schema {
                crate::layout::validate_relative_path(
                    "contributes.drivers[].connection_schema",
                    schema,
                )?;
            }
            if let Some(category) = &driver.category {
                let known = ["relational", "file-based", "analytics", "nosql"];
                if !known.contains(&category.as_str()) {
                    return Err(manifest_error(format!(
                        "contributes.drivers[{}].category = {category:?} 不在类型树的四个分类里 \
                         （{}）——别的值会让该数据库族在连接对话框里不可见",
                        driver.id,
                        known.join(" / ")
                    )));
                }
            }
        }
        Ok(())
    }

    /// `api` 的字符白名单：小写字母开头，只含小写字母 / 数字 / 连字符。
    fn validate_api(&self) -> Result<(), CoreError> {
        let Some(api) = &self.api else {
            return Ok(());
        };
        let mut chars = api.chars();
        let valid = chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !valid {
            return Err(manifest_error(format!(
                "api = {api:?} 必须是 ^[a-z][a-z0-9-]*$（小写字母开头，只含小写字母/数字/连字符）"
            )));
        }
        Ok(())
    }

    /// `methods` 声明白名单：协议已知 method 或 `x.` 私有前缀（见 `sidecar/method.rs`）。
    fn validate_methods(&self) -> Result<(), CoreError> {
        for declared in &self.methods {
            if !crate::sidecar::method::is_allowed_declaration(declared) {
                return Err(manifest_error(format!(
                    "methods 里的 {declared:?} 不是协议已知 method，也没有 x. 私有前缀（见 sidecar/method.rs 白名单）"
                )));
            }
        }
        Ok(())
    }

    /// 贡献点静态校验：id 形态、同清单内不重复、面板位置、设置默认值类型。
    ///
    /// 跨插件的 id 冲突由 [`crate::contributes::ContributionRegistry`] 负责 —— 清单
    /// 只知道自己，看不到别人装了什么。
    fn validate_contributes(&self) -> Result<(), CoreError> {
        let mut command_ids = std::collections::HashSet::new();
        for command in &self.contributes.commands {
            validate_contribution_id("contributes.commands[].id", &command.id)?;
            if command.title.trim().is_empty() {
                return Err(manifest_error(format!(
                    "contributes.commands[].title 不能为空：{}",
                    command.id
                )));
            }
            if !command_ids.insert(&command.id) {
                return Err(manifest_error(format!(
                    "contributes.commands[].id 重复：{}",
                    command.id
                )));
            }
        }

        let mut panel_ids = std::collections::HashSet::new();
        for panel in &self.contributes.panels {
            validate_contribution_id("contributes.panels[].id", &panel.id)?;
            if panel.title.trim().is_empty() {
                return Err(manifest_error(format!(
                    "contributes.panels[].title 不能为空：{}",
                    panel.id
                )));
            }
            if !matches!(panel.location.as_str(), "left" | "right" | "center") {
                return Err(manifest_error(format!(
                    "contributes.panels[].location 只允许 left / right / center，收到 {:?}（面板 {}）",
                    panel.location, panel.id
                )));
            }
            if !panel_ids.insert(&panel.id) {
                return Err(manifest_error(format!(
                    "contributes.panels[].id 重复：{}",
                    panel.id
                )));
            }
        }

        let mut setting_keys = std::collections::HashSet::new();
        for setting in &self.contributes.settings {
            validate_contribution_id("contributes.settings[].key", &setting.key)?;
            if !matches!(
                setting.setting_type.as_str(),
                "boolean" | "string" | "number" | "integer" | "array" | "object"
            ) {
                return Err(manifest_error(format!(
                    "contributes.settings[].type 只允许 boolean/string/number/integer/array/object，收到 {:?}（{}）",
                    setting.setting_type, setting.key
                )));
            }
            if !setting_default_matches(&setting.setting_type, &setting.default) {
                return Err(manifest_error(format!(
                    "contributes.settings[].default 与 type 不一致：{} = {:?}（type = {:?}）",
                    setting.key, setting.default, setting.setting_type
                )));
            }
            if !setting_keys.insert(&setting.key) {
                return Err(manifest_error(format!(
                    "contributes.settings[].key 重复：{}",
                    setting.key
                )));
            }
        }

        Ok(())
    }

    /// `[backend]` 声明了就要自洽：形态要的字段必须有，路径必须待在自己目录里。
    ///
    /// （其余四道闸 —— 传输 / 平台 —— 是**运行期**的事，放在 [`PluginBackend::command`]：
    /// 一个平台不支持的插件仍然应该能被安装、在列表里显示为「不支持」，而不是解析不过。）
    fn validate_backend(&self) -> Result<(), CoreError> {
        let Some(backend) = &self.backend else {
            return Ok(());
        };

        match backend.kind {
            BackendKind::Wasm => {
                // `[backend.wasm]` 并入是 P3 的事；在那之前 wasm 的入口仍在 capabilities.wasm
                if self.capabilities.wasm.is_none() {
                    return Err(manifest_error(
                        "backend.kind = wasm requires capabilities.wasm (the [backend.wasm] merge is P3)",
                    ));
                }
            }
            BackendKind::Sidecar | BackendKind::Script => {
                // 路径白名单：第三方清单给的字符串，拼路径前先过一道
                backend.relative_executable()?;
                if backend.kind == BackendKind::Script
                    && backend.interpreter.as_deref().is_none_or(|s| s.is_empty())
                {
                    // 有 `runtime` 声明的 script：解释器由宿主运行时解析补全（如 Java 的
                    // `java -jar`），可以缺省 `interpreter`；无 runtime 的老清单仍必须显式给。
                    if backend.runtime.is_none() {
                        return Err(manifest_error("backend.interpreter is required for script"));
                    }
                }
                if let Some(runtime) = backend.runtime {
                    match runtime {
                        // Rust 运行时配 sidecar 原生进程：程序本身就是可执行文件，
                        // 部署期不再解析解释器（见 supervisor::Deployment::from_manifest）。
                        BackendRuntime::Rust => {}
                        // interpreter_args 只对 script 形态有意义；sidecar 形态拼上去会
                        // 把脚本路径当参数塞给原生进程，属于清单写错，当场拒绝。
                        BackendRuntime::Java | BackendRuntime::Python => {
                            if backend.kind == BackendKind::Sidecar
                                && !backend.interpreter_args.is_empty()
                            {
                                return Err(manifest_error(
                                    "backend.interpreter_args is only meaningful for script",
                                ));
                            }
                        }
                    }
                }
                // driver_jars 只对 Java runtime 有意义（JDBC jar 由 Java 壳加载）；
                // 其它运行时声明了属于清单写错。路径必须绝对（相对插件目录解析
                // 歧义大，且第三方清单给的字符串不许参与路径拼接）。
                if !backend.driver_jars.is_empty() {
                    if backend.runtime != Some(BackendRuntime::Java) {
                        return Err(manifest_error(
                            "backend.driver_jars is only meaningful for runtime = java",
                        ));
                    }
                    for jar in &backend.driver_jars {
                        if !std::path::Path::new(jar).is_absolute() {
                            return Err(manifest_error(
                                "backend.driver_jars entries must be absolute paths",
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// 这个插件要不要进进程池、以及怎么进（`lifecycle::ProcessSpec`）。
    ///
    /// 只有**子进程形态**（sidecar / script）才有进程池；wasm 是进程内沙箱，返回 `None`。
    /// 清单没写 `[backend]` 也一样是 `None`。
    pub fn process_spec(&self) -> Option<ProcessSpec> {
        let backend = self.backend.as_ref()?;
        if !backend.kind.is_subprocess() {
            return None;
        }
        Some(ProcessSpec::new(
            self.contributes.drivers.iter().map(|d| d.id.clone()),
            backend.max_instances,
            self.driver_concurrency(),
        ))
    }

    /// 并发策略的家在 `[capabilities.driver].concurrency`（dev-plan §4.4）；未声明即 `serial`。
    ///
    /// ⚠️ **只此一处**：不要在 `[backend]` 里再放一份 —— 重复的契约迟早两边跑偏（§3.5）。
    pub fn driver_concurrency(&self) -> Concurrency {
        self.capabilities
            .driver
            .as_ref()
            .map(|d| d.concurrency)
            .unwrap_or_default()
    }

    pub fn check_engine_compatibility(&self, current_version: &str) -> Result<(), CoreError> {
        let required = &self.plugin.engines.rdatastation;

        // 硬约束（plugin/README.md §5 #4）：`engines.rds` 必填（serde 保证非空字段）且**不可 `*`**。
        // `*` 等于放弃版本闸，任何引擎版本都能装上 —— 与「不满足当场拒绝并报出两个版本号」的口径相反。
        if required.trim() == "*" {
            return Err(manifest_error(
                "engines.rds 不允许 \"*\"，必须声明具体版本范围",
            ));
        }

        let current_major: u32 = current_version
            .split('.')
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);

        let range_str = required
            .trim_start_matches('^')
            .trim_start_matches('~')
            .trim_start_matches('>')
            .trim_start_matches('<')
            .trim_start_matches('=');
        let required_major: u32 = range_str
            .split('.')
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);

        if current_major < required_major && required.starts_with('^') {
            return Err(CoreError::common(CommonError::General(format!(
                "Plugin '{}' requires engine version {}, but current version is {}",
                self.plugin.id, required, current_version
            ))));
        }
        Ok(())
    }
}

pub struct ManifestParser;

impl ManifestParser {
    pub fn parse(path: &Path) -> Result<PluginManifest, CoreError> {
        let content = std::fs::read_to_string(path).map_err(|e| {
            CoreError::storage(StorageError::io(
                path.to_string_lossy().to_string(),
                "read".to_string(),
                e.to_string(),
            ))
        })?;

        let manifest: PluginManifest = toml::from_str(&content).map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "Failed to parse manifest '{}': {}",
                path.display(),
                e
            )))
        })?;

        manifest.validate()?;

        // 引擎版本取 workspace 统一版本（`version.workspace = true`，= 应用版本 0.2.x）。
        // rds-plugin 不单独发版，它的 `CARGO_PKG_VERSION` 就是宿主版本；若将来拆出版本
        // 号独立管理，这里应改为显式入参（当前是隐式耦合，见 check_engine_compatibility）。
        manifest.check_engine_compatibility(env!("CARGO_PKG_VERSION"))?;

        Ok(manifest)
    }
}

// ========== 测试 ==========
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    // v1 缺陷修复：固定临时文件名导致并行测试互相覆盖（读到他测的文件内容，
    // 使 parse 结果不定）；改用进程内原子计数器保证唯一
    static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    fn write_temp_toml(content: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir();
        let seq = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let path = dir.join(format!(
            "test_rdata_plugin_{}_{}.toml",
            std::process::id(),
            seq
        ));
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(content.as_bytes()).unwrap();
        path
    }

    #[test]
    fn test_parse_valid_manifest_with_all_fields() {
        let toml_content = r#"
[plugin]
id = "com.example.test"
name = "Test Plugin"
version = "1.0.0"
publisher = "Example Corp"
description = "A test plugin"
icon = "icon.png"
homepage = "https://example.com"
license = "MIT"

[plugin.engines]
rdatastation = "^0.1.0"

[capabilities.frontend]
entry = "./extension.ts"
activation_events = ["onStartup"]

[capabilities.wasm]
entry = "./plugin.wasm"
max_memory_mb = 256
max_cpu_time_ms = 15000
allowed_host_functions = ["db_query"]

[permissions]
frontend = ["data:query"]
wasm = ["wasm:db_query"]
host = ["secrets.read.*", "storage.read", "host.ssh_tunnel"]

[[contributes.commands]]
id = "test.hello"
title = "Say Hello"
category = "Test"
icon = "hand"
shortcut = "Ctrl+H"

[[contributes.panels]]
id = "test.panel"
title = "Test Panel"
location = "right"
icon = "flask"
order = 100

[[contributes.drivers]]
id = "testdb"
display_name = "Test Database"
default_port = 9999
features = ["tables", "views"]

[[contributes.settings]]
key = "test.enabled"
type = "boolean"
default = true
label = "Enable Test"
description = "Enable or disable the test feature"

[[dependencies]]
id = "com.example.base"
version = "^1.0.0"
"#;

        let path = write_temp_toml(toml_content);
        let result = ManifestParser::parse(&path);

        assert!(result.is_ok(), "Expected Ok but got: {:?}", result.err());

        let manifest = result.unwrap();
        assert_eq!(manifest.plugin.id, "com.example.test");
        assert_eq!(manifest.plugin.name, "Test Plugin");
        assert_eq!(manifest.plugin.version, "1.0.0");
        assert_eq!(manifest.plugin.publisher, "Example Corp");
        assert_eq!(manifest.plugin.description, "A test plugin");
        assert_eq!(manifest.plugin.icon, Some("icon.png".to_string()));
        assert_eq!(
            manifest.plugin.homepage,
            Some("https://example.com".to_string())
        );
        assert_eq!(manifest.plugin.license, Some("MIT".to_string()));
        assert_eq!(manifest.plugin.engines.rdatastation, "^0.1.0");

        let frontend = manifest.capabilities.frontend.unwrap();
        assert_eq!(frontend.entry, "./extension.ts");
        assert_eq!(frontend.activation_events, vec!["onStartup"]);

        let wasm = manifest.capabilities.wasm.unwrap();
        assert_eq!(wasm.entry, "./plugin.wasm");
        assert_eq!(wasm.max_memory_mb, Some(256));
        assert_eq!(wasm.max_cpu_time_ms, Some(15000));
        assert_eq!(wasm.allowed_host_functions, vec!["db_query"]);

        assert_eq!(manifest.permissions.frontend, vec!["data:query"]);
        assert_eq!(manifest.permissions.wasm, vec!["wasm:db_query"]);
        assert_eq!(
            manifest.permissions.host,
            vec!["secrets.read.*", "storage.read", "host.ssh_tunnel"]
        );

        assert_eq!(manifest.contributes.commands.len(), 1);
        assert_eq!(manifest.contributes.commands[0].id, "test.hello");

        assert_eq!(manifest.contributes.panels.len(), 1);
        assert_eq!(manifest.contributes.panels[0].id, "test.panel");
        assert_eq!(manifest.contributes.panels[0].location, "right");

        assert_eq!(manifest.contributes.drivers.len(), 1);
        assert_eq!(manifest.contributes.drivers[0].id, "testdb");

        assert_eq!(manifest.contributes.settings.len(), 1);
        assert_eq!(manifest.contributes.settings[0].key, "test.enabled");

        assert_eq!(manifest.dependencies.len(), 1);
        assert_eq!(manifest.dependencies[0].id, "com.example.base");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_parse_manifest_missing_plugin_id() {
        let toml_content = r#"
[plugin]
# id is intentionally missing
name = "Test Plugin"
version = "1.0.0"
publisher = "Example Corp"

[plugin.engines]
rdatastation = "^0.1.0"

[capabilities.frontend]
entry = "./extension.ts"
"#;

        let path = write_temp_toml(toml_content);
        let result = ManifestParser::parse(&path);
        assert!(result.is_err());
        let err = result.unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("plugin.id") || msg.contains("missing field"),
            "Error should mention plugin.id, got: {}",
            msg
        );

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_parse_manifest_incompatible_engine_version() {
        let toml_content = r#"
[plugin]
id = "com.example.test"
name = "Test Plugin"
version = "1.0.0"
publisher = "Example Corp"

[plugin.engines]
rdatastation = "^99.0.0"

[capabilities.frontend]
entry = "./extension.ts"
"#;

        let path = write_temp_toml(toml_content);
        let result = ManifestParser::parse(&path);
        assert!(result.is_err());
        let err = result.unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("requires engine version") || msg.contains("version"),
            "Error should mention version incompatibility, got: {}",
            msg
        );

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_parse_manifest_missing_publisher() {
        let toml_content = r#"
[plugin]
id = "com.example.test"
name = "Test Plugin"
version = "1.0.0"
# publisher intentionally missing

[plugin.engines]
rdatastation = "^0.1.0"

[capabilities.frontend]
entry = "./extension.ts"
"#;

        let path = write_temp_toml(toml_content);
        let result = ManifestParser::parse(&path);
        assert!(result.is_err());
        let err = result.unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("publisher") || msg.contains("missing field"),
            "Error should mention publisher, got: {}",
            msg
        );

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_parse_manifest_missing_capabilities() {
        let toml_content = r#"
[plugin]
id = "com.example.test"
name = "Test Plugin"
version = "1.0.0"
publisher = "Example Corp"

[plugin.engines]
rdatastation = "^0.1.0"
"#;

        let path = write_temp_toml(toml_content);
        let manifest: PluginManifest = toml::from_str(toml_content).unwrap();
        let result = manifest.validate();
        assert!(result.is_err());
        let err = result.unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("runtime form"),
            "Error should mention the runtime forms, got: {}",
            msg
        );

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_check_engine_compatibility_same_major() {
        let manifest = PluginManifest {
            plugin: PluginMeta {
                id: "test".into(),
                name: "test".into(),
                version: "1.0.0".into(),
                publisher: "test".into(),
                description: String::new(),
                icon: None,
                homepage: None,
                license: None,
                engines: PluginEngines {
                    rdatastation: "^0.1.0".into(),
                },
            },
            capabilities: PluginCapabilities {
                frontend: Some(CapabilitiesFrontend {
                    entry: "test.js".into(),
                    activation_events: vec![],
                }),
                wasm: None,
                driver: None,
            },
            permissions: PluginPermissions::default(),
            contributes: PluginContributes::default(),
            dependencies: vec![],
            backend: None,
            api: None,
            methods: vec![],
        };

        assert!(manifest.check_engine_compatibility("0.1.0").is_ok());
        assert!(manifest.check_engine_compatibility("0.2.0").is_ok());
        assert!(manifest.check_engine_compatibility("0.10.0").is_ok());
    }

    #[test]
    fn test_check_engine_compatibility_different_major() {
        let manifest = PluginManifest {
            plugin: PluginMeta {
                id: "test".into(),
                name: "test".into(),
                version: "1.0.0".into(),
                publisher: "test".into(),
                description: String::new(),
                icon: None,
                homepage: None,
                license: None,
                engines: PluginEngines {
                    rdatastation: "^1.0.0".into(),
                },
            },
            capabilities: PluginCapabilities {
                frontend: Some(CapabilitiesFrontend {
                    entry: "test.js".into(),
                    activation_events: vec![],
                }),
                wasm: None,
                driver: None,
            },
            permissions: PluginPermissions::default(),
            contributes: PluginContributes::default(),
            dependencies: vec![],
            backend: None,
            api: None,
            methods: vec![],
        };

        assert!(manifest.check_engine_compatibility("1.0.0").is_ok());
        assert!(manifest.check_engine_compatibility("0.5.0").is_err());
    }

    #[test]
    fn test_default_values() {
        let toml_content = r#"
[plugin]
id = "minimal.plugin"
name = "Minimal"
version = "1.0.0"
publisher = "Minimal Corp"

[plugin.engines]
rdatastation = "^0.1.0"

[capabilities.wasm]
entry = "./plugin.wasm"
"#;

        let path = write_temp_toml(toml_content);
        let result = ManifestParser::parse(&path);
        assert!(result.is_ok());

        let manifest = result.unwrap();
        let wasm = manifest.capabilities.wasm.unwrap();
        assert_eq!(wasm.max_memory_mb, None);
        assert_eq!(wasm.max_cpu_time_ms, None);
        assert!(wasm.allowed_host_functions.is_empty());
        assert!(manifest.dependencies.is_empty());
        assert!(manifest.contributes.commands.is_empty());

        let _ = std::fs::remove_file(&path);
    }

    // ========== [backend]：怎么跑（P1） ==========

    /// 与 `plugin-dev-plan.md` §4.3 的样例一致：那段 TOML 就是契约，
    /// 改字段名这份测试得先红（省掉的只有可选的 `interpreter` 行，另有专项测试）。
    const BACKEND_SAMPLE: &str = r#"
[plugin]
id = "com.example.sqlserver"
name = "SQL Server Driver"
version = "1.0.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind          = "sidecar"
executable    = "bin/agent"
transport     = "framed"
protocol      = "rds-driver/1"
platforms     = ["linux-x64", "darwin-arm64", "darwin-x64", "win-x64"]
max_instances = 1

[[contributes.drivers]]
id = "mssql"
display_name = "SQL Server"
default_port = 1433

[capabilities.driver]
concurrency = "parallel"
"#;

    #[test]
    fn backend_parses_the_documented_sample() {
        let manifest: PluginManifest = toml::from_str(BACKEND_SAMPLE).expect("样例应当能解析");
        // 只有 [backend] 也是合法清单（不必再去凑 capabilities.frontend / wasm）
        manifest.validate().expect("sidecar 形态应当自洽");

        let backend = manifest.backend.as_ref().expect("应当有 [backend]");
        assert_eq!(backend.kind, BackendKind::Sidecar);
        assert_eq!(backend.kind.name(), "sidecar");
        assert!(backend.kind.is_subprocess());
        assert_eq!(backend.executable.as_deref(), Some("bin/agent"));
        assert_eq!(backend.transport, BackendTransport::Framed);
        assert_eq!(backend.protocol.as_deref(), Some("rds-driver/1"));
        assert_eq!(backend.platforms.len(), 4);
        assert_eq!(backend.max_instances, 1);
        assert!(backend.supports_current_platform(), "样例列了四个主流平台");

        let spec = manifest.process_spec().expect("sidecar 应当进进程池");
        assert_eq!(spec.drivers, vec!["mssql".to_string()]);
        assert_eq!(spec.max_instances, 1);
        assert_eq!(spec.concurrency, Concurrency::Parallel);
    }

    #[test]
    fn backend_defaults_are_conservative() {
        let manifest: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.min"
name = "Minimal Sidecar"
version = "1.0.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "sidecar"
executable = "bin/agent"
"#,
        )
        .unwrap();
        manifest.validate().expect("最小声明应当合法");

        let backend = manifest.backend.as_ref().unwrap();
        assert_eq!(backend.transport, BackendTransport::Framed, "帧是默认传输");
        assert_eq!(backend.max_instances, 1, "默认单实例");
        assert_eq!(backend.protocol, None);
        assert!(backend.platforms.is_empty(), "未声明平台不阻挡");

        let spec = manifest.process_spec().unwrap();
        assert_eq!(spec.concurrency, Concurrency::Serial, "默认串行");
        assert!(
            spec.drivers.is_empty(),
            "没声明 driver 就是空集（不是任意都放行）"
        );
    }

    /// `[capabilities.driver] credentials`：默认 inline（存量驱动一字不改地继续收明文），
    /// 显式写 `ref` 才让宿主抽掉明文（C2b 第二步的开关）。
    #[test]
    fn driver_credential_mode_defaults_to_inline_and_reads_ref() {
        let base = r#"
[plugin]
id = "com.example.cred"
name = "Cred"
version = "1.0.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "sidecar"
executable = "bin/agent"
"#;
        let manifest: PluginManifest = toml::from_str(base).unwrap();
        let mode = manifest
            .capabilities
            .driver
            .as_ref()
            .map(|c| c.credentials)
            .unwrap_or_default();
        assert_eq!(mode, CredentialMode::Inline, "未声明时不该是 ref");

        let with_ref = format!(
            "{base}\n[capabilities.driver]\ncredentials = \"ref\"\n"
        );
        let manifest: PluginManifest = toml::from_str(&with_ref).unwrap();
        assert_eq!(
            manifest
                .capabilities
                .driver
                .as_ref()
                .unwrap()
                .credentials,
            CredentialMode::Ref
        );
    }

    #[test]
    fn backend_command_resolves_sidecar_and_script() {
        let dir = Path::new("plugins/com.example.agent");

        let sidecar: PluginBackend = toml::from_str(
            r#"
kind = "sidecar"
executable = "bin/agent"
"#,
        )
        .unwrap();
        let command = sidecar.command(dir).expect("sidecar 应当能解析");
        assert!(
            command.program.ends_with("bin/agent"),
            "{:?}",
            command.program
        );
        assert!(command.args.is_empty());

        let script: PluginBackend = toml::from_str(
            r#"
kind = "script"
executable = "agent.py"
interpreter = "python3"
"#,
        )
        .unwrap();
        let command = script.command(dir).expect("script 应当能解析");
        assert_eq!(
            command.program,
            PathBuf::from("python3"),
            "解释器按 PATH 解析"
        );
        assert_eq!(command.args.len(), 1);
        assert!(
            Path::new(&command.args[0]).ends_with("agent.py"),
            "{:?}",
            command.args
        );
    }

    /// `interpreter_args` 插在解释器与脚本之间（Java `-jar` 位）；`runtime` 声明解析。
    #[test]
    fn backend_command_puts_interpreter_args_between_interpreter_and_script() {
        let dir = Path::new("plugins/com.example.jdbc");

        let java: PluginBackend = toml::from_str(
            r#"
kind = "script"
executable = "lib/rds-jdbc-shell.jar"
interpreter = "java"
runtime = "java"
interpreter_args = ["-jar"]
"#,
        )
        .unwrap();
        assert_eq!(java.runtime, Some(BackendRuntime::Java));
        let command = java.command(dir).expect("java script 应当能解析");
        assert_eq!(command.program, PathBuf::from("java"));
        assert_eq!(command.args[0], "-jar");
        assert!(
            Path::new(&command.args[1]).ends_with("lib/rds-jdbc-shell.jar"),
            "{:?}",
            command.args
        );

        // 无 interpreter_args = 老清单形态，行为不变
        let py: PluginBackend = toml::from_str(
            r#"
kind = "script"
executable = "driver.py"
interpreter = "python3"
runtime = "python"
"#,
        )
        .unwrap();
        assert_eq!(py.runtime, Some(BackendRuntime::Python));
        let command = py.command(dir).expect("python script 应当能解析");
        assert_eq!(command.program, PathBuf::from("python3"));
        assert_eq!(command.args.len(), 1);
        assert!(
            Path::new(&command.args[0]).ends_with("driver.py"),
            "{:?}",
            command.args
        );
    }

    /// 声明了 runtime 的 script 可以缺省 interpreter（宿主运行时解析补全）；没声明不行。
    #[test]
    fn backend_runtime_relaxes_script_interpreter_requirement() {
        let manifest: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.jdbc"
name = "JDBC 示例"
version = "0.1.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "script"
executable = "lib/rds-jdbc-shell.jar"
runtime = "java"
interpreter_args = ["-jar"]

[capabilities.driver]
"#,
        )
        .unwrap();
        manifest
            .validate()
            .expect("runtime 声明 + 无 interpreter 应当通过校验");

        // 反例：无 runtime 也无 interpreter → 拒绝
        let bad: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.bad"
name = "坏清单"
version = "0.1.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "script"
executable = "driver.py"

[capabilities.driver]
"#,
        )
        .unwrap();
        let err = bad.validate().unwrap_err().to_string();
        assert!(err.contains("interpreter is required"), "{err}");
    }

    /// `interpreter_args` 只对 script 形态有意义：sidecar 形态声明了当场拒绝。
    #[test]
    fn backend_rejects_interpreter_args_on_sidecar() {
        let manifest: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.bad"
name = "坏清单"
version = "0.1.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "sidecar"
executable = "bin/agent"
runtime = "java"
interpreter_args = ["-jar"]

[capabilities.driver]
"#,
        )
        .unwrap();
        let err = manifest.validate().unwrap_err().to_string();
        assert!(err.contains("only meaningful for script"), "{err}");
    }

    /// `driver_jars` 只对 Java runtime 有意义，且必须绝对路径（解析期校验）。
    #[test]
    fn backend_driver_jars_require_java_runtime_and_absolute_paths() {
        // 正例：Java runtime + 绝对路径（Windows 盘符 / 反斜杠都算绝对）
        let ok: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.jdbc"
name = "JDBC"
version = "0.1.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "script"
executable = "lib/shell.jar"
runtime = "java"
interpreter_args = ["-jar"]
driver_jars = ["D:/drivers/oracle/ojdbc11.jar", "C:\\extra\\mysql"]

[capabilities.driver]
"#,
        )
        .unwrap();
        ok.validate().expect("Java runtime + 绝对路径应当通过校验");
        assert_eq!(ok.backend.as_ref().unwrap().driver_jars.len(), 2);

        // 反例 1：Python runtime 声明 driver_jars → 拒绝
        let bad_runtime: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.py"
name = "Py"
version = "0.1.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "script"
executable = "driver.py"
runtime = "python"
driver_jars = ["D:/drivers/x.jar"]

[capabilities.driver]
"#,
        )
        .unwrap();
        let err = bad_runtime.validate().unwrap_err().to_string();
        assert!(err.contains("only meaningful for runtime = java"), "{err}");

        // 反例 2：相对路径 → 拒绝
        let bad_path: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.rel"
name = "Rel"
version = "0.1.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "script"
executable = "lib/shell.jar"
runtime = "java"
interpreter_args = ["-jar"]
driver_jars = ["drivers/ojdbc11.jar"]

[capabilities.driver]
"#,
        )
        .unwrap();
        let err = bad_path.validate().unwrap_err().to_string();
        assert!(err.contains("must be absolute"), "{err}");
    }

    /// 不支持的传输 / 平台要在**解析完、起进程前**就说清原因（「不得静默退化」）。
    #[test]
    fn backend_command_refuses_jsonl_and_foreign_platforms() {
        let dir = Path::new("plugins/com.example.agent");

        let jsonl: PluginBackend = toml::from_str(
            r#"
kind = "sidecar"
executable = "bin/agent"
transport = "jsonl"
"#,
        )
        .unwrap();
        let err = jsonl.command(dir).unwrap_err().to_string();
        assert!(err.contains("jsonl") && err.contains("framed"), "{err}");

        let foreign: PluginBackend = toml::from_str(
            r#"
kind = "sidecar"
executable = "bin/agent"
platforms = ["plan9-sparc"]
"#,
        )
        .unwrap();
        let err = foreign.command(dir).unwrap_err().to_string();
        assert!(err.contains(&current_platform()), "要说清是哪个平台：{err}");

        // wasm 形态没有进程可起
        let wasm: PluginBackend = toml::from_str("kind = \"wasm\"\n").unwrap();
        assert!(wasm.command(dir).is_err());
    }

    /// 第三方清单给的路径必须待在自己目录里（与 `paths::validate_plugin_id` 同一个理由）。
    #[test]
    fn backend_executable_may_not_escape_the_plugin_dir() {
        for declared in ["../evil", "bin/../../evil", "/abs/agent", ""] {
            let backend: PluginBackend = toml::from_str(&format!(
                "kind = \"sidecar\"\nexecutable = \"{declared}\"\n"
            ))
            .unwrap();
            assert!(
                backend.relative_executable().is_err(),
                "{declared:?} 应当被拒"
            );
        }

        // 校验期就要挡住，不是等到起进程
        let manifest: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.evil"
name = "Evil"
version = "1.0.0"
publisher = "x"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "sidecar"
executable = "../evil.exe"
"#,
        )
        .unwrap();
        assert!(manifest.validate().is_err(), "逃出插件目录的执行文件应被拒");
    }

    /// H6 / C6 回归：清单里**每一个**「指文件」的字段都要过同一道白名单。
    ///
    /// `backend.executable` 由上一条覆盖；这条钉住另外四个 —— `plugin.icon` /
    /// `capabilities.wasm.entry` / `capabilities.frontend.entry` /
    /// `contributes.drivers[].connection_schema`。它们都会被宿主拼进插件目录，写 `../`
    /// 就能读到目录外（`plugin-security-model-v1.md` H6：路径读取只走 `layout`）。
    /// **新增路径字段时请加进这张表**：漏一个等于在别处 `join` 之后直接开文件。
    #[test]
    fn every_manifest_path_field_rejects_escaping_the_plugin_dir() {
        let cases: [(&str, &str); 4] = [
            (
                "plugin.icon",
                r#"
[plugin]
id = "com.example.paths"
name = "Paths"
version = "1.0.0"
publisher = "x"
icon = "../evil.png"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "wasm"

[capabilities.wasm]
entry = "plugin.wasm"
"#,
            ),
            (
                "capabilities.wasm.entry",
                r#"
[plugin]
id = "com.example.paths"
name = "Paths"
version = "1.0.0"
publisher = "x"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "wasm"

[capabilities.wasm]
entry = "../evil.wasm"
"#,
            ),
            (
                "capabilities.frontend.entry",
                r#"
[plugin]
id = "com.example.paths"
name = "Paths"
version = "1.0.0"
publisher = "x"

[plugin.engines]
rdatastation = ">=0.1"

[capabilities.frontend]
entry = "../evil.js"
"#,
            ),
            (
                "contributes.drivers[].connection_schema",
                r#"
[plugin]
id = "com.example.paths"
name = "Paths"
version = "1.0.0"
publisher = "x"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "wasm"

[capabilities.wasm]
entry = "plugin.wasm"

[[contributes.drivers]]
id = "pathsdb"
display_name = "Paths DB"
connection_schema = "../evil.json"
"#,
            ),
        ];

        for (field, body) in cases {
            let manifest: PluginManifest = toml::from_str(body)
                .unwrap_or_else(|e| panic!("{field} 的用例 TOML 应当能解析：{e}"));
            let Err(err) = manifest.validate() else {
                panic!("{field} 写 `../` 应当被拒");
            };
            let text = err.to_string();
            assert!(
                text.contains(field),
                "{field} 的报错要指明字段，实际：{text}"
            );
        }
    }

    #[test]
    fn wasm_backend_requires_capabilities_wasm_until_p3() {
        let missing_entry: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.wasm"
name = "Wasm"
version = "1.0.0"
publisher = "x"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "wasm"
"#,
        )
        .unwrap();
        assert!(
            missing_entry.validate().is_err(),
            "P3 之前 wasm 入口仍在 capabilities.wasm"
        );

        let ok: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.wasm"
name = "Wasm"
version = "1.0.0"
publisher = "x"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "wasm"

[capabilities.wasm]
entry = "plugin.wasm"
"#,
        )
        .unwrap();
        ok.validate().expect("有入口就合法");
        assert!(ok.process_spec().is_none(), "wasm 不进进程池");
    }

    #[test]
    fn process_spec_is_none_without_a_subprocess_backend() {
        let frontend_only: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.ui"
name = "UI"
version = "1.0.0"
publisher = "x"

[plugin.engines]
rdatastation = ">=0.1"

[capabilities.frontend]
entry = "main.js"
"#,
        )
        .unwrap();
        frontend_only.validate().unwrap();
        assert!(frontend_only.process_spec().is_none());
    }

    /// Windows 上写 `bin/agent`（不写 `.exe`）应当能找到 `bin/agent.exe`。
    #[cfg(windows)]
    #[test]
    fn windows_finds_the_exe_suffix_when_it_is_not_declared() {
        let dir = std::env::temp_dir().join(format!(
            "rds_plugin_backend_{}_{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin").join("agent.exe"), b"").unwrap();

        let backend: PluginBackend = toml::from_str(
            r#"
kind = "sidecar"
executable = "bin/agent"
"#,
        )
        .unwrap();
        let command = backend.command(&dir).unwrap();
        assert_eq!(
            command.program.file_name().and_then(|n| n.to_str()),
            Some("agent.exe")
        );

        // 没写后缀、带后缀的也不存在时，原样返回（错误信息里好对照）
        std::fs::remove_file(dir.join("bin").join("agent.exe")).unwrap();
        let command = backend.command(&dir).unwrap();
        assert_eq!(
            command.program.file_name().and_then(|n| n.to_str()),
            Some("agent")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    // ========== api / methods 声明（P4 市场前置，借鉴 navop driver.json） ==========

    /// 合法的能力声明：api 小写标识符；methods 要么是协议已知、要么带 `x.` 私有前缀。
    #[test]
    fn api_and_methods_declare_accept_known_and_private() {
        let manifest: PluginManifest = toml::from_str(
            r#"
# 顶层键必须放在任何 [表] 头之前（TOML 语义：表头之后的键属于该表）
api = "redis"
methods = ["session.ping", "query.execute", "x.redis.command"]

[plugin]
id = "com.example.redis"
name = "Redis Driver"
version = "1.0.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "sidecar"
executable = "bin/agent"
"#,
        )
        .unwrap();
        manifest.validate().expect("合法的 api / methods 应当通过");

        assert_eq!(manifest.api.as_deref(), Some("redis"));
        assert_eq!(
            manifest.methods,
            vec![
                "session.ping".to_string(),
                "query.execute".to_string(),
                "x.redis.command".to_string(),
            ]
        );
    }

    /// 拼错的方法名必须在**安装期**被拒 —— 否则就是对一个它不会履行的能力做承诺。
    #[test]
    fn manifest_rejects_unknown_method_declarations() {
        for bad in ["query.execut", "driver.describ", "session/ping", "", "x."] {
            let manifest: PluginManifest = toml::from_str(&format!(
                r#"
methods = [{bad:?}]

[plugin]
id = "com.example.bad"
name = "Bad"
version = "1.0.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "sidecar"
executable = "bin/agent"
"#
            ))
            .unwrap();
            let err = manifest.validate().unwrap_err().to_string();
            assert!(
                err.contains("不是协议已知 method"),
                "{bad:?} 应当被拒：{err}"
            );
        }
    }

    /// api 的字符白名单：小写字母开头，只含小写字母 / 数字 / 连字符。
    #[test]
    fn manifest_rejects_malformed_api_names() {
        for bad in ["DataBase", "1db", "db@2", "db name", ""] {
            let manifest: PluginManifest = toml::from_str(&format!(
                r#"
api = {bad:?}

[plugin]
id = "com.example.bad"
name = "Bad"
version = "1.0.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[capabilities.frontend]
entry = "main.js"
"#
            ))
            .unwrap();
            let err = manifest.validate().unwrap_err().to_string();
            assert!(
                err.contains("小写字母") || err.contains("api"),
                "{bad:?} 应当被拒：{err}"
            );
        }
    }

    /// 老清单（没有 api / methods 字段）照常解析：字段默认 `None` / 空集。
    #[test]
    fn legacy_manifests_without_api_or_methods_still_parse() {
        let manifest: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.legacy"
name = "Legacy"
version = "1.0.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "sidecar"
executable = "bin/agent"
"#,
        )
        .unwrap();
        manifest.validate().expect("老清单应当照常通过");
        assert_eq!(manifest.api, None);
        assert!(manifest.methods.is_empty());
    }

    /// script + runtime 声明可以缺省 `interpreter`：command() 用运行时名占位 program，
    /// supervisor::from_manifest 会用解析出的解释器路径替换（validate_backend 已放行的口径，
    /// 这里验证 command() 真的接得上，不会在部署期炸）。
    #[test]
    fn script_with_runtime_allows_missing_interpreter() {
        let backend: PluginBackend = toml::from_str(
            r#"
kind = "script"
runtime = "java"
executable = "lib/rds-jdbc-shell.jar"
interpreter_args = ["-jar"]
"#,
        )
        .unwrap();
        let command = backend
            .command(Path::new("plugins/com.example.oracle"))
            .unwrap();
        assert_eq!(
            command.program,
            PathBuf::from("java"),
            "runtime 名占位 program"
        );
        assert_eq!(command.args[0], "-jar", "interpreter_args 在脚本路径之前");
        assert!(
            command.args[1].ends_with("lib/rds-jdbc-shell.jar"),
            "脚本路径是相对插件目录解析后的完整路径：{:?}",
            command.args
        );

        // 无 runtime 的老清单仍必须显式给 interpreter
        let legacy: PluginBackend = toml::from_str(
            r#"
kind = "script"
executable = "bin/agent.py"
"#,
        )
        .unwrap();
        let err = legacy
            .command(Path::new("plugins/com.example.py"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("interpreter is required"), "{err}");
    }

    /// 驱动清单的 url_template 是连接表单五件套 → 驱动壳 URL 的桥梁，解析期就要落在字段上。
    #[test]
    fn contributes_driver_parses_url_template() {
        let manifest: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.oracle"
name = "Oracle"
version = "1.0.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[backend]
kind = "script"
runtime = "java"
executable = "lib/rds-jdbc-shell.jar"
interpreter_args = ["-jar"]

[[contributes.drivers]]
id = "oracle"
display_name = "Oracle Database"
default_port = 1521
url_template = "jdbc:oracle:thin:@//{host}:{port}/{database}"
"#,
        )
        .unwrap();
        let driver = &manifest.contributes.drivers[0];
        assert_eq!(
            driver.url_template.as_deref(),
            Some("jdbc:oracle:thin:@//{host}:{port}/{database}")
        );

        // 没写 url_template 的老清单照常解析（None）
        let legacy: PluginManifest = toml::from_str(
            r#"
[plugin]
id = "com.example.h2"
name = "H2"
version = "1.0.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[[contributes.drivers]]
id = "h2"
display_name = "H2"
"#,
        )
        .unwrap();
        assert!(legacy.contributes.drivers[0].url_template.is_none());
    }

    /// 生成一份仅用于贡献点校验的最小清单。
    fn contributes_toml(contributes: &str) -> String {
        format!(
            r#"
[plugin]
id = "com.example.contributes"
name = "Contributes"
version = "1.0.0"
publisher = "example"

[plugin.engines]
rdatastation = ">=0.1"

[capabilities.frontend]
entry = "main.js"

{contributes}
"#
        )
    }

    fn parse_contributes_error(contributes: &str) -> String {
        let path = write_temp_toml(&contributes_toml(contributes));
        let error = ManifestParser::parse(&path).unwrap_err().to_string();
        let _ = std::fs::remove_file(&path);
        error
    }

    #[test]
    fn contributes_validation_rejects_duplicate_command_ids() {
        let error = parse_contributes_error(
            r#"[[contributes.commands]]
id = "dup.cmd"
title = "一"

[[contributes.commands]]
id = "dup.cmd"
title = "二"
"#,
        );
        assert!(error.contains("contributes.commands[].id 重复"), "{error}");
    }

    #[test]
    fn contributes_validation_rejects_an_unknown_panel_location() {
        let error = parse_contributes_error(
            r#"[[contributes.panels]]
id = "my.panel"
title = "面板"
location = "sidebar"
"#,
        );
        assert!(
            error.contains("location 只允许 left / right / center"),
            "{error}"
        );
    }

    #[test]
    fn contributes_validation_rejects_a_setting_type_mismatch() {
        let error = parse_contributes_error(
            r#"[[contributes.settings]]
key = "my.limit"
type = "number"
default = "8"
"#,
        );
        assert!(error.contains("default 与 type 不一致"), "{error}");
    }

    #[test]
    fn contributes_validation_rejects_an_unknown_setting_type() {
        let error = parse_contributes_error(
            r#"[[contributes.settings]]
key = "my.mode"
type = "select"
default = "a"
"#,
        );
        assert!(error.contains("type 只允许"), "{error}");
    }

    #[test]
    fn contributes_validation_rejects_an_invalid_command_id() {
        let error = parse_contributes_error(
            r#"[[contributes.commands]]
id = "bad id"
title = "空格不合法"
"#,
        );
        assert!(error.contains("不合法"), "{error}");
    }
}
