// 责任: 定义会话级绑定 SessionBind（执行器 ExecTarget + 呈现 Presentation）、RunSpec 与合法组合判据。

// 判据（设计 §3.2 / §6）：
//   - `exec = None` 是默认（新建 / 打开 .py 不跑任何东西：对齐"Zed 可关 LSP、新建 py 不必执行"）；
//   - 非法呈现组合在**构造期**返回 Err，而不是运行时静默降级；
//   - 执行器是会话的东西，不是文档的东西：切换执行器不重建文档、不丢撤销栈、不影响 dirty。
//
// 为什么 Presentation 的合法集由 ExecTarget 决定（而不是随意组合）：呈现位是"结果去哪"，
// 而结果的种类由后端决定（Table / RichOutput / Stream，见 result::ResultKind）。让
// `None + Inline`（没有后端却要往单元里塞输出）这类组合根本无法构造，比在 UI 里到处写
// "如果没执行器就不显示"要省得多。

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use crate::ids::{ConnRef, KernelRef};

/// 进程运行规格（`Process` 后端的输入）
///
/// 只描述"跑什么、在哪跑、带什么环境"，不描述"怎么读输出"（那是 `ExecRequest`）。
/// 环境用 `BTreeMap`：同样的规格必须给出同样的顺序，否则计划缓存与日志对比会漂。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunSpec {
    program: String,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    env: BTreeMap<String, String>,
}

impl RunSpec {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
        }
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    pub fn args(&self) -> &[String] {
        &self.args
    }

    pub fn cwd(&self) -> Option<&PathBuf> {
        self.cwd.as_ref()
    }

    pub fn env(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    pub fn with_args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args = args.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_cwd(mut self, cwd: PathBuf) -> Self {
        self.cwd = Some(cwd);
        self
    }

    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    /// 执行器选择器上显示的一行：`python -m pip` 之类（不含工作目录与环境）
    pub fn label(&self) -> String {
        if self.args.is_empty() {
            self.program.clone()
        } else {
            format!("{} {}", self.program, self.args.join(" "))
        }
    }
}

/// 执行目标（会话级选择；`None` 表示不执行，不是第五种后端）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecTarget {
    /// SQL over 连接
    Connection(ConnRef),
    /// Jupyter 内核（有状态、富输出）
    Kernel(KernelRef),
    /// 一次性进程（stdout 流）
    Process(RunSpec),
}

impl ExecTarget {
    /// 状态栏 / 执行器选择器用的短标签
    pub fn label(&self) -> String {
        match self {
            ExecTarget::Connection(c) => format!("连接 {}", c.as_str()),
            ExecTarget::Kernel(k) => format!("内核 {}", k.as_str()),
            ExecTarget::Process(r) => r.label(),
        }
    }

    /// 该后端产出的结果种类（与 `result::ResultKind` 同构，避免 UI 再判断一次）
    pub fn result_shape(&self) -> ResultShape {
        match self {
            ExecTarget::Connection(_) => ResultShape::Table,
            ExecTarget::Kernel(_) => ResultShape::RichOutput,
            ExecTarget::Process(_) => ResultShape::Stream,
        }
    }

    /// 后端种类（契约层 `ExecRequest` 分流用；不带数据，只回答"往哪儿跑"）
    pub const fn backend(&self) -> BackendKind {
        match self {
            ExecTarget::Connection(_) => BackendKind::Connection,
            ExecTarget::Kernel(_) => BackendKind::Kernel,
            ExecTarget::Process(_) => BackendKind::Process,
        }
    }
}

/// 结果去向（呈现位）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Presentation {
    /// 不呈现（只读 / 编辑）
    None,
    /// 底部 dock（结果网格 / 富输出面板 / 终端式输出）
    Dock,
    /// 单元内联（只对内核有富输出的单元有意义）
    Inline,
    /// 导出的文件
    File,
    /// 只读双侧对比
    Diff,
}

/// 后端决定的结果形状（与 `result::ResultKind` 的三档一一对应；此处不重复定义枚举值）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResultShape {
    Table,
    RichOutput,
    Stream,
}

/// 构造期拒绝的原因
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindError {
    /// 该执行器不能配这个呈现位（合法集见 `design §6` 的矩阵）
    IllegalPresentation {
        exec: BackendKind,
        presentation: Presentation,
    },
}

/// 后端种类（错误信息里用；不带数据，避免把 `ConnRef` 打进错误）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackendKind {
    None,
    Connection,
    Kernel,
    Process,
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BindError::IllegalPresentation { exec, presentation } => {
                write!(f, "执行器 {exec:?} 不支持呈现位 {presentation:?}")
            }
        }
    }
}

impl std::error::Error for BindError {}

/// 会话绑定：这份文档"当前"挂哪个执行器、结果去哪
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionBind {
    exec: Option<ExecTarget>,
    presentation: Presentation,
}

impl Default for SessionBind {
    /// 默认 = 只读 / 编辑：没有执行器，也不呈现任何结果
    fn default() -> Self {
        Self {
            exec: None,
            presentation: Presentation::None,
        }
    }
}

impl SessionBind {
    /// 唯一的构造入口：在这里一次性判完合法组合
    pub fn new(exec: Option<ExecTarget>, presentation: Presentation) -> Result<Self, BindError> {
        let kind = match &exec {
            None => BackendKind::None,
            Some(ExecTarget::Connection(_)) => BackendKind::Connection,
            Some(ExecTarget::Kernel(_)) => BackendKind::Kernel,
            Some(ExecTarget::Process(_)) => BackendKind::Process,
        };
        let allowed = match kind {
            BackendKind::None => matches!(presentation, Presentation::None | Presentation::Diff),
            BackendKind::Connection | BackendKind::Process => {
                matches!(presentation, Presentation::Dock | Presentation::File)
            }
            BackendKind::Kernel => {
                matches!(presentation, Presentation::Dock | Presentation::Inline)
            }
        };
        if !allowed {
            return Err(BindError::IllegalPresentation {
                exec: kind,
                presentation,
            });
        }
        Ok(Self { exec, presentation })
    }

    /// 只读 / 编辑（默认态）
    pub fn readonly() -> Self {
        Self::default()
    }

    /// 版本对比：无执行器 + Diff 呈现位
    pub fn diff() -> Self {
        Self {
            exec: None,
            presentation: Presentation::Diff,
        }
    }

    pub fn exec(&self) -> Option<&ExecTarget> {
        self.exec.as_ref()
    }

    pub fn presentation(&self) -> Presentation {
        self.presentation
    }

    pub fn backend(&self) -> BackendKind {
        match &self.exec {
            None => BackendKind::None,
            Some(ExecTarget::Connection(_)) => BackendKind::Connection,
            Some(ExecTarget::Kernel(_)) => BackendKind::Kernel,
            Some(ExecTarget::Process(_)) => BackendKind::Process,
        }
    }

    /// 是否可执行（`None` 时 UI 不该出现"运行"以外的执行相关控件）
    pub fn is_runnable(&self) -> bool {
        self.exec.is_some()
    }

    /// 换执行器：呈现位按新后端的合法集**重选**（不沿用旧值，避免构造出非法组合）
    pub fn with_exec(self, exec: ExecTarget) -> Result<Self, BindError> {
        let shape = exec.result_shape();
        let presentation = match (&exec, shape) {
            (ExecTarget::Kernel(_), _) => Presentation::Inline,
            _ => Presentation::Dock,
        };
        Self::new(Some(exec), presentation)
    }

    /// 去掉执行器（回到只读 / 编辑）
    pub fn clear_exec(self) -> Self {
        Self {
            exec: None,
            presentation: Presentation::None,
        }
    }
}
