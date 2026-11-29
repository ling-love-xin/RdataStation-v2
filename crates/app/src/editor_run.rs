// 责任: 编辑器「执行入口」的纯逻辑（M6a-3-5-2）——`run.*` 三条 Host 命令各自取哪一段文本、
//       落位给什么，以及提交结果该怎样对外表达；提交本身与登记进回执泵由网关完成。
//
// 边界：
//   - 不碰执行通道、不碰适配器：这里只回答"要跑什么"，"能不能跑 / 怎么提交"在 `EditorAdapter`；
//   - 不碰结果区：登记宿主与排泵在命令出口（`editor_gateway` 的 `Entry::run_command`）；
//   - 三条命令的取段口径统一走 `editor_services::sql::scope`，本模块不另立切分规则。

use std::ops::Range;

use editor_model::result::Placement;
use editor_services::sql::scope::{self, RunTarget};

use crate::editor_adapter::RunError;

/// `run.*` 三条 Host 命令的语义
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunCommand {
    /// 选区优先 → 光标所在语句
    Execute,
    /// 整篇（连到连接上执行）
    ExecuteAll,
    /// 整篇（交外部解释器执行，通道由会话绑定决定）
    Script,
}

impl RunCommand {
    pub fn parse(tag: &str) -> Option<Self> {
        match tag {
            "run.execute" => Some(Self::Execute),
            "run.execute-all" => Some(Self::ExecuteAll),
            "run.script" => Some(Self::Script),
            _ => None,
        }
    }

    /// 这份结论落进结果区的哪一档
    ///
    /// 执行类命令一律 `NewSet`：每次执行看的是新结果（旧实现 2026-10-27 口径），
    /// 不覆盖上一条的历史——用户要比对两条 SQL 才看得见差别。
    pub fn placement(self) -> Placement {
        match self {
            Self::Execute | Self::ExecuteAll | Self::Script => Placement::NewSet,
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::Execute => "run.execute",
            Self::ExecuteAll => "run.execute-all",
            Self::Script => "run.script",
        }
    }
}

/// 命令出口的落地结果（`Debug` 给 trace 用；测试拿它断言"到底提交了没有"）
#[derive(Debug, Clone, PartialEq)]
pub enum Ran {
    /// 已把请求交给执行通道；`notified` = 文档有结果区宿主且回执泵已装（结果会露面）
    Submitted { scope: scope::RunScope, notified: bool },
    /// 没有可执行内容（空文档 / 只有注释）：提示，不提交
    Refused,
    /// 适配器拒绝（未绑定 / 只读 / 未连接 / 单元文档 …）
    Failed(RunError),
    /// 这份文档还没建模（视图未挂）
    NoDocument,
    /// 已转交给工作台的文档命令口（`doc.open` / `doc.save` / `doc.save-as` / `panel.close`）
    Delegated,
    /// 不是执行类命令、也没有文档命令口可转交（未装配 / 无人接）
    Unrouted,
}

/// 按命令取这一段：`Execute` 走选区优先 / 光标所在语句，另两条取整篇
///
/// 素材由面板在按下那一刻取好（`HostCommand`）：光标与选区都在偏移表里，
/// 第一个是光标、第二个是锚点——**选区起点**决定"哪条语句"（没有选区时就是光标本身）。
pub fn target_for(command: RunCommand, text: &str, offsets: &[usize]) -> Option<RunTarget> {
    let cursor = offsets.first().copied().unwrap_or(0);
    let selection = selection_of(offsets, cursor);
    match command {
        RunCommand::Execute => scope::target_at(text, selection, cursor),
        RunCommand::ExecuteAll | RunCommand::Script => scope::all(text),
    }
}

/// 光标偏移表 → 选区（`[cursor, anchor, ..]` 且两者不同才算选区；其余一律空选区）
fn selection_of(offsets: &[usize], cursor: usize) -> Range<usize> {
    match offsets {
        [cursor, anchor, ..] if cursor != anchor => (*cursor).min(*anchor)..(*cursor).max(*anchor),
        _ => cursor..cursor,
    }
}
