// 责任: 编辑动作的翻译表——把 `command::ActionRef` 的稳定标签分成五类落点（内核动作 / 本地文本
// 改写 / 面板状态 / 视图就地能力 / 宿主），并给出"这动作在只读态还成不成立"的判据。
//
// 边界：
//   - 这里**不判可见性**：命令亮不亮由 `model::command` 的谓词决定（`enabled`），本表只回答
//     "亮着的这一个是交给谁、要不要拦只读"。
//   - 内核自己能做的（撤销 / 重做 / 缩进 / 反缩进 / 退格 / 删除 / 全选 / 上下加光标 / 复制剪切
//     粘贴 / 补全 / 跳定义 / 代码动作）一律不重写：翻译成 `input::*` 动作由内核执行，文本与
//     撤销栈都留在内核手里。
//   - 只有**内核没有**的那一个（行注释开关）在本地算：规则在 `model::edit`，这里只负责把
//     区间交出去再落回来。
//   - 宿主接管的是需要文件 / 连接 / 服务 / 对话框的那些（保存、打开、执行、格式化、导出、
//     语言服务开关、函数手册、签名帮助）；UI 不知道它们怎么做，也不该知道。

use std::ops::Range;

use editor_model::command::{ActionRef, COMMANDS, CommandSpec, by_id};
use editor_model::edit::{CommentEdit, toggle_line_comment};
use editor_model::ids::CommandId;
use editor_model::lang::LangProfile;
use gpui_kit::base::input;
use gpui_kit::*;

/// 动作落点
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// 交给内核的 `input::*` 动作（文本与撤销栈都在内核里）
    Kernel(KernelAction),
    /// 本地按纯函数算一遍再写回（内核没有这个动作）
    Text(TextAction),
    /// 只动面板状态（书签这类，不碰文本）
    Panel,
    /// 视图层就地能力：要窗口 / 实体 / 视图字段才能做，宿主也接不了（模板选择器）
    View(ViewAction),
    /// 交给宿主（文件 / 连接 / 服务 / 对话框）
    Host,
}

impl Route {
    /// 是否改文本（只读态必须拦下的那些）
    pub fn mutates_text(self) -> bool {
        match self {
            Self::Kernel(action) => action.mutates_text(),
            Self::Text(TextAction::ToggleComment) => true,
            Self::View(action) => action.mutates_text(),
            Self::Panel => false,
            Self::Host => false,
        }
    }
}

/// 视图层自己完成的动作（要窗口 / 实体，且结果只落在本面板）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewAction {
    /// 打开模板选择器（选中哪一条由面板弹层里的点击决定）
    InsertTemplate,
}

impl ViewAction {
    fn mutates_text(self) -> bool {
        match self {
            // 选中模板后确实写文档，所以只读态按"改文本"拦
            Self::InsertTemplate => true,
        }
    }
}

/// 内核已实现、UI 只负责翻译的编辑动作（名字即 `input::` 下的动作名）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KernelAction {
    Undo,
    Redo,
    Indent,
    Outdent,
    Backspace,
    Delete,
    SelectAll,
    AddCursorAbove,
    AddCursorBelow,
    Copy,
    Cut,
    Paste,
    Complete,
    GoToDefinition,
    ToggleCodeActions,
}

impl KernelAction {
    /// 动作名（键位注册与日志用；与 `input::` 类型名逐字一致）
    pub fn name(self) -> &'static str {
        match self {
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::Indent => "Indent",
            Self::Outdent => "Outdent",
            Self::Backspace => "Backspace",
            Self::Delete => "Delete",
            Self::SelectAll => "SelectAll",
            Self::AddCursorAbove => "AddCursorAbove",
            Self::AddCursorBelow => "AddCursorBelow",
            Self::Copy => "Copy",
            Self::Cut => "Cut",
            Self::Paste => "Paste",
            Self::Complete => "ShowCompletions",
            Self::GoToDefinition => "GoToDefinition",
            Self::ToggleCodeActions => "ToggleCodeActions",
        }
    }

    /// 是否改文本（全选 / 复制 / 加光标 / 跳定义 / 代码动作列表不改文本）
    pub fn mutates_text(self) -> bool {
        matches!(
            self,
            Self::Undo
                | Self::Redo
                | Self::Indent
                | Self::Outdent
                | Self::Backspace
                | Self::Delete
                | Self::Cut
                | Self::Paste
                // 补全被接受时会插文本：按"会改"处理，只读态不该亮
                | Self::Complete
        )
    }

    /// 把动作投给焦点节点（文本与撤销栈都由内核处理，UI 不插手）
    pub fn dispatch(self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Undo => window.dispatch_action(Box::new(input::Undo), cx),
            Self::Redo => window.dispatch_action(Box::new(input::Redo), cx),
            Self::Indent => window.dispatch_action(Box::new(input::Indent), cx),
            Self::Outdent => window.dispatch_action(Box::new(input::Outdent), cx),
            Self::Backspace => window.dispatch_action(Box::new(input::Backspace), cx),
            Self::Delete => window.dispatch_action(Box::new(input::Delete), cx),
            Self::SelectAll => window.dispatch_action(Box::new(input::SelectAll), cx),
            Self::AddCursorAbove => window.dispatch_action(Box::new(input::AddCursorAbove), cx),
            Self::AddCursorBelow => window.dispatch_action(Box::new(input::AddCursorBelow), cx),
            Self::Copy => window.dispatch_action(Box::new(input::Copy), cx),
            Self::Cut => window.dispatch_action(Box::new(input::Cut), cx),
            Self::Paste => window.dispatch_action(Box::new(input::Paste), cx),
            Self::Complete => window.dispatch_action(Box::new(input::ShowCompletions), cx),
            Self::GoToDefinition => window.dispatch_action(Box::new(input::GoToDefinition), cx),
            Self::ToggleCodeActions => {
                window.dispatch_action(Box::new(input::ToggleCodeActions), cx)
            }
        }
    }
}

/// 本地文本改写（内核没有对应动作）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAction {
    /// 行注释开关（`Ctrl+/`）
    ToggleComment,
}

/// 动作被拦下的原因（界面据此给出状态栏文案，不静默吞掉）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// 只读文档不接受改文本的动作
    ReadOnly,
    /// 该语言没有行注释语法
    NoCommentSyntax,
    /// 动作标签不在表内（拼写错误；`route` 返回 `None` 时由调用方报）
    Unrouted,
}

/// 标签 → 落点（`None` = 表里没有这个标签，属拼写错误）
pub fn route(tag: &str) -> Option<Route> {
    let route = match tag {
        // —— 宿主：文件 / 执行 / 服务 / 对话框
        "doc.save"
        | "doc.save-as"
        | "doc.open"
        | "panel.close"
        | "edit.format"
        | "run.execute"
        | "run.execute-current"
        | "run.execute-selection"
        | "run.execute-new-set"
        | "run.execute-batch"
        | "run.explain"
        | "run.execute-all"
        | "run.script"
        | "lsp.signature-help"
        | "help.function-manual"
        | "run.cancel"
        | "run.toggle-stop-on-error"
        | "result.export"
        | "lsp.toggle"
        | "view.history" => Route::Host,
        // —— 宿主：静态分析对话框 / 转译预览窗（数据在 services 算，弹层由宿主开，UI 只提供渲染体）
        // —— 宿主：事务开关（`BEGIN` / `COMMIT` 落在连接端口，UI 只发标签）
        "sql.lineage" | "sql.resources" | "sql.explain" | "sql.translate" | "sql.tx" => Route::Host,
        // —— 本地文本改写
        "edit.toggle-comment" => Route::Text(TextAction::ToggleComment),
        // —— 视图就地能力
        "edit.insert-template" => Route::View(ViewAction::InsertTemplate),
        // —— 面板状态
        "nav.toggle-bookmark"
        | "nav.next-bookmark"
        | "nav.prev-bookmark"
        | "nav.bookmark-note"
        | "nav.bookmark-manager"
        | "nav.next-cell"
        | "nav.prev-cell" => Route::Panel,
        // —— 面板状态：折叠命令只改内核的收/展，不动文本（只读文档同样可用）
        "view.fold-toggle" | "view.fold-unfold" | "view.fold-all" | "view.unfold-all" => {
            Route::Panel
        }
        // 单元格跳格：与书签同理，只移动光标、不改文本（只读文档也可用）
        // —— 内核动作
        "edit.complete" => Route::Kernel(KernelAction::Complete),
        _ => return None,
    };
    Some(route)
}

/// 一条命令的落点（命令表里查不到 → `None`）
pub fn route_of(id: CommandId) -> Option<Route> {
    by_id(id).and_then(|spec: &'static CommandSpec| route(spec.action.tag()))
}

/// 按动作标签取落点
pub fn route_of_tag(action: ActionRef) -> Option<Route> {
    route(action.tag())
}

/// 只读态是否放行（可点 ≠ 可执行：谓词管前者，这里管后者）
pub fn allowed(route: Route, read_only: bool) -> Result<(), Refusal> {
    if read_only && route.mutates_text() {
        Err(Refusal::ReadOnly)
    } else {
        Ok(())
    }
}

/// 行注释开关的纯计算（写法回 `model::edit`，这里只挑语言前缀）
///
/// 语言没有行注释语法（`CommentSyntax::line` 为 `None`）→ `None`，调用方据此不点亮命令。
pub fn comment_plan(
    profile: &LangProfile,
    text: &str,
    selection: Range<usize>,
) -> Option<CommentEdit> {
    toggle_line_comment(profile.comment, text, selection)
}

/// 与命令表的覆盖关系（装配断言：每条命令都有落点，且不允许出现表外标签）
pub fn unrouted_commands() -> Vec<&'static str> {
    COMMANDS
        .iter()
        .filter(|spec| route(spec.action.tag()).is_none())
        .map(|spec| spec.action.tag())
        .collect()
}
