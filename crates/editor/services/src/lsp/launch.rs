// 责任: 把 `LspPolicy` 变成一个可执行的拉起计划，并判断它此刻能不能起来（纯函数：不 spawn 进程）。
//
// 分工（与 M2-1 的边界）：
//   - 本文件产出的 `LaunchPlan` 只是"程序 + 参数"，真正 `Command::spawn`、管道、等待握手在 runtime（M3）。
//   - 端口探测只读 PATH / PATHEXT，**不执行**任何程序：探测失败要说清是"PATH 上没有"还是"不是文件"。
//   - 重启退避只是算出一个毫秒数，睡多久由调用方决定（这里是状态机，不是线程）。
//
// 口径：
// - `Off` 是**正常配置**，不是错误：`Disabled` 分支不产生 `LaunchError`。
// - `fallback` 只用于"首选拉不起来"（现状实测：`jedi-language-server` 0.4x 没有 `__main__`），
//   首选崩了的重启仍然回到首选或回退后的那条，避免在两条都不稳时来回抖。
// - 探测**不做模糊匹配**：`jedi-language-server` 只找同名（或加 PATHEXT 扩展名）的文件，
//   不找 `jedi_language_server.py` 这类"差不多"的东西——猜错程序比报错更难排查。

use std::path::{Path, PathBuf};

use editor_model::lang::{LspLaunch, LspPolicy};

/// 允许启动吗（`Off` 不是错误，所以单独一个分支而不是 `Option`）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchDecision {
    /// 策略是 `Off`：补全只剩内置源，语义功能不出现（正常状态）
    Disabled,
    /// 允许启动；是否"打开文档就起"由 `policy.autostarts()` 另行判断
    Allowed(LspLaunch),
}

/// 判定策略
pub fn decide(policy: LspPolicy) -> LaunchDecision {
    match policy {
        // 内置源：语义功能由内置分析器承担，没有外部进程可拉（与 `Off` 同一个落点）
        LspPolicy::Builtin => LaunchDecision::Disabled,
        LspPolicy::Off => LaunchDecision::Disabled,
        LspPolicy::On { launch, .. } => LaunchDecision::Allowed(launch),
    }
}

/// 一次拉起计划（程序 + 参数；不含进程、超时与 IO 句柄）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchPlan {
    /// LSP 协议里的 `languageId`（`textDocument/didOpen` 要带）
    pub language_id: &'static str,
    /// 程序名（交给 `Command`；可能是 PATH 名，也可能是绝对路径）
    pub program: &'static str,
    /// 参数（逐个传，不做字符串拼接：路径里有空格也不用引号）
    pub args: Vec<&'static str>,
    /// 这是第几次尝试（0 = 首选，≥1 = 回退/重启）
    pub attempt: u32,
    /// 是否走的回退方式
    pub via_fallback: bool,
    /// 探测到的实际路径（`None` = 没探测过，或程序名是 PATH 名但探测未启用）
    pub resolved: Option<PathBuf>,
}

impl LaunchPlan {
    /// 状态栏 / 降级原因里的短名字（不带参数）
    pub fn label(&self) -> String {
        if self.args.is_empty() {
            self.program.to_string()
        } else {
            format!("{} {}", self.program, self.args.join(" "))
        }
    }

    /// 起的是哪门语言（事件归属用）
    pub fn language_id(&self) -> &'static str {
        self.language_id
    }
}

/// 拉起计划错误（探测阶段就能确定的原因；spawn 失败由 runtime 报）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    /// PATH 上找不到该程序
    NotFound { program: String },
    /// 找到了路径但不是可执行文件
    NotAFile { program: String, path: PathBuf },
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound { program } => write!(f, "PATH 上找不到 {program}"),
            Self::NotAFile { program, path } => {
                write!(f, "找到 {program} 但不是可执行文件：{}", path.display())
            }
        }
    }
}

impl std::error::Error for LaunchError {}

/// 程序名里是否带目录（带目录就按字面路径找，不走 PATH）
fn has_directory(program: &str) -> bool {
    program.contains('/') || program.contains('\\')
}

/// PATH 的分隔符（Windows `;`，其余 `:`）
fn path_separator() -> char {
    if cfg!(windows) { ';' } else { ':' }
}

/// 在给定 PATH / PATHEXT 里找程序（不执行、不读文件内容）
///
/// - 程序名带目录：按字面路径判断，扩展名不补
/// - 程序名不带目录：逐个 PATH 目录 × PATHEXT 扩展名（空扩展名也试，兼容 unix）
/// - 大小写：Windows 文件系统不敏感，这里**不**做大小写变体枚举（避免 N 倍探测）
pub fn find_program(program: &str, path_var: &str, path_ext: &str) -> Result<PathBuf, LaunchError> {
    if has_directory(program) {
        let path = Path::new(program);
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        return Err(LaunchError::NotFound {
            program: program.to_string(),
        });
    }

    let mut extensions: Vec<String> = Vec::new();
    for ext in path_ext
        .split(path_separator())
        .filter(|ext| !ext.is_empty())
    {
        extensions.push(if ext.starts_with('.') {
            ext.to_ascii_lowercase()
        } else {
            format!(".{}", ext.to_ascii_lowercase())
        });
    }
    // 先试原样（unix 无 PATHEXT，或程序名本身已带扩展名）
    extensions.insert(0, String::new());
    if let Some(extension) = program.rsplit_once('.').map(|(_, ext)| format!(".{ext}"))
        && !extensions
            .iter()
            .any(|known| known.eq_ignore_ascii_case(&extension))
    {
        extensions.push(extension.to_ascii_lowercase());
    }

    for dir in path_var
        .split(path_separator())
        .filter(|dir| !dir.trim().is_empty())
    {
        for extension in &extensions {
            let candidate = Path::new(dir).join(format!("{program}{extension}"));
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(LaunchError::NotFound {
        program: program.to_string(),
    })
}

/// 用进程环境探测（`PATH` / `PATHEXT` 缺失时按空串处理，结果就是 `NotFound`）
pub fn find_program_in_env(program: &str) -> Result<PathBuf, LaunchError> {
    let path_var = std::env::var("PATH").unwrap_or_default();
    let path_ext = std::env::var("PATHEXT").unwrap_or_default();
    find_program(program, &path_var, &path_ext)
}

/// 第 `attempt` 次该执行什么（0 = 首选；≥1 = 有回退就用回退，没有就还是首选）
///
/// 重启时的 `attempt` 只在"这一轮"内递增；握手成功会被池化成 0 重新计。
pub fn plan_for(launch: LspLaunch, attempt: u32) -> LaunchPlan {
    let (program, args, via_fallback) = match (attempt, launch.fallback) {
        (0, _) | (_, None) => (launch.command, launch.args, false),
        (_, Some(fallback)) => (fallback.command, fallback.args, true),
    };
    LaunchPlan {
        language_id: launch.language_id,
        program,
        args: args.to_vec(),
        attempt,
        via_fallback,
        resolved: None,
    }
}

/// 计划 + 探测（首选不在 PATH 上而回退在，就直接给出回退计划；两条都不在则报首选的原因）
pub fn preflight(launch: LspLaunch, attempt: u32) -> Result<LaunchPlan, LaunchError> {
    let mut plan = plan_for(launch, attempt);
    match find_program_in_env(plan.program) {
        Ok(path) => {
            plan.resolved = Some(path);
            Ok(plan)
        }
        Err(primary_error) => {
            if attempt == 0 && launch.fallback.is_some() {
                let mut fallback = plan_for(launch, 1);
                if let Ok(path) = find_program_in_env(fallback.program) {
                    fallback.resolved = Some(path);
                    return Ok(fallback);
                }
            }
            Err(primary_error)
        }
    }
}

/// 重启退避（指数退避、封顶；只算数，不睡）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartPolicy {
    /// 一轮内最多重启几次（不含首次启动）
    pub max_restarts: u32,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            // 崩三次就不再试：语言服务抖三次通常不是偶发
            max_restarts: 3,
            base_delay_ms: 500,
            max_delay_ms: 8000,
        }
    }
}

impl RestartPolicy {
    /// 已经重启过 `restarts` 次后还能不能再试
    pub fn allows(&self, restarts: u32) -> bool {
        restarts < self.max_restarts
    }

    /// 第 `restarts` 次重启前该等多久（1 → base，2 → 2x，3 → 4x，封顶 max）
    pub fn delay_ms(&self, restarts: u32) -> u64 {
        if restarts == 0 {
            return 0;
        }
        let factor = 1u64
            .checked_shl(restarts.saturating_sub(1))
            .unwrap_or(u64::MAX);
        self.base_delay_ms
            .saturating_mul(factor)
            .min(self.max_delay_ms)
    }
}

/// 供测试与状态栏复用的"程序名是否可执行"判定（不做探测，只看路径形态）
pub fn looks_like_program(value: &str) -> bool {
    !value.trim().is_empty() && !value.contains(char::is_whitespace)
}
