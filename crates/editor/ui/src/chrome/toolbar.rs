// 责任: 面板工具栏的内容模型——只回答"这一格按钮叫什么、在哪一段、亮不亮、按下去发哪个标签"，
// 不持有任何视图状态、不碰 `Button` 组件、不派发动作。
//
// 边界：顺序、可见性、分组**全部来自 `model::toolbar::ToolbarLayout`**（用户在自定义面板里排过的
// 那一份，M7-F-4 主体）；命令的文案 / 谓词 / 标签来自 `model::command::COMMANDS`，本层只做三件事——
//   1. 把布局的 12 项目录映射成命令（刀 9 已全部接上；目录项无命令时跳过，见 [`command_of`]）；
//   2. 布局之外还留在 `Place::Toolbar` 上的命令（保存 / 打开 / 注释 / 脚本 / 书签 / 导出 / 语言服务）
//      收进**固定段**排在其后——它们不在自定义范围，与旧库「固定区」同口径；
//   3. 把两个"开关型"命令（书签 / 语言服务）映射成 `toggled`。
// 新增组 = 改 `group_of` 一处（固定段与菜单共用）；目录项新增命令 = 改 `command_of` 一处。

use editor_model::command::{Place, SpecView, UiState};
use editor_model::ids::CommandId;
use editor_model::spec::mode::Mode;
use editor_model::toolbar::{ToolbarItemId, ToolbarLayout};
use gpui_kit::assets::IconName;

/// 固定段 / 菜单的分组（从左到右的顺序即枚举顺序）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// 保存 / 另存为 / 打开
    File,
    /// 注释 / 格式化
    Edit,
    /// 执行 / 运行脚本
    Run,
    /// 书签
    Navigate,
    /// 导出结果
    Output,
    /// 语言服务开关
    Lsp,
}

impl Group {
    /// 组标题（右键菜单与命令面板的标题复用同一套词）
    pub const fn title(self) -> &'static str {
        match self {
            Group::File => "文件",
            Group::Edit => "编辑",
            Group::Run => "运行",
            Group::Navigate => "导航",
            Group::Output => "结果",
            Group::Lsp => "语言服务",
        }
    }
}

/// 固定段的组序（与菜单同序；布局段不参与这一套）
const ORDER: &[Group] = &[
    Group::File,
    Group::Edit,
    Group::Run,
    Group::Navigate,
    Group::Output,
    Group::Lsp,
];

/// 最左固定前置的命令（旧栈「三颗固定前置」的后两颗；首位是模式下拉控件）
///
/// 它们不进布局段、不进固定段、不进自定义面板：位置固定在最左、不参与横向滚动，
/// 与旧栈 `toolbar_render` 的固定前置同口径（共识 §1.1）。
pub const PREFIX_COMMANDS: &[&str] = &["editor.toggle-bookmark", "editor.function-manual"];

/// 工具栏里的一格
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: CommandId,
    pub title: &'static str,
    /// 格子的图标（旧栈 `support/toolbar.rs::ToolbarItemId::icon` 的同一张表；
    /// 旧栈工具栏是「图标 + tooltip」按钮，不是文字按钮，见 `command_button`）
    pub icon: IconName,
    /// `dispatch` 的稳定标签（点下去交给 ui dispatch 映射）
    pub action: &'static str,
    pub enabled: bool,
    /// 开关型命令的当前状态（书签已打 / 语言服务已开）
    pub toggled: bool,
}

/// 工具栏的一段（= 布局里被分隔符界定的连续项，或固定分组的一段）
///
/// 渲染侧一段一个 `ToolbarGroup`：段边界即视觉分隔，不需要再插 `Separator`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarSection {
    /// 段标题（布局段取组头项的目录名；固定段取 [`Group::title`]）
    pub title: &'static str,
    /// 本段要摆的按钮（已过滤：隐藏项 / 无命令的目录项都不在里面）
    pub entries: Vec<Entry>,
    /// 本段尾部有竖线分隔符（与布局投影同源；固定段恒 `false`）
    pub tail_separator: bool,
    /// `Some(其余成员)` = 本段**已折叠**：`entries` 只剩组首一件，其余在 ▾ 菜单里
    ///
    /// `None` = 展开（默认）。折叠判定与旧库同口径：可见项 ≥ 2 且布局记了
    /// `is_collapsed(head)`；菜单只收执行族（见 [`FOLD_MENU_FAMILY`]）。
    pub folded: Option<Vec<Entry>>,
}

/// 折叠 ▾ 菜单收哪些项
///
/// 只收执行族：旧库实证（`render_collapsed_group` 注释）——其余目录项的动作要
/// `&mut Window`，而菜单回调拿不到可靠的窗口；执行族动作都不需要窗口。
///
/// 比旧库多收 `ExecNewSet` 一项（旧库清单是 Run/All/Current/Selection/Batch）：它同样是
/// 不需窗口的执行族，漏收会让折叠后丢掉「在新结果标签中执行」这个入口——折叠是收纳，
/// 不该吞按钮。
const FOLD_MENU_FAMILY: &[ToolbarItemId] = &[
    ToolbarItemId::ExecRun,
    ToolbarItemId::ExecAll,
    ToolbarItemId::ExecCurrent,
    ToolbarItemId::ExecSelection,
    ToolbarItemId::ExecBatch,
    ToolbarItemId::ExecNewSet,
];

/// 一次渲染用的工具栏快照
///
/// `prefix` 是最左固定前置（模式下拉 / 书签 / 函数手册）：与旧栈「固定前置三颗」同口径，
/// 不参与横向滚动、不进自定义面板；`sections` 才是可滚动的布局段与固定段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarModel {
    prefix: Vec<Entry>,
    sections: Vec<ToolbarSection>,
}

impl ToolbarModel {
    /// 最左固定前置（按旧栈顺序：书签 → 函数手册；模式下拉是控件，由渲染层拼在首位）
    pub fn prefix(&self) -> &[Entry] {
        &self.prefix
    }

    pub fn sections(&self) -> &[ToolbarSection] {
        &self.sections
    }

    pub fn is_empty(&self) -> bool {
        self.prefix.is_empty() && self.sections.is_empty()
    }

    /// 摆出来的按钮（顺序 = 段顺序 + 段内顺序；折叠段的 ▾ 成员不在里面，见 [`Self::all_entries`]）
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.sections.iter().flat_map(|section| section.entries.iter())
    }

    /// 全部在场项 = 段内按钮 + 折叠菜单成员（"不漏命令"与开关态断言按它来）
    pub fn all_entries(&self) -> impl Iterator<Item = &Entry> {
        self.sections
            .iter()
            .flat_map(|section| section.entries.iter().chain(section.folded.iter().flatten()))
    }

    /// 某一格在哪一段（测试与日志定位用；折叠菜单成员也算在本段；不在场返回 `None`）
    pub fn section_of(&self, id: CommandId) -> Option<&ToolbarSection> {
        self.sections.iter().find(|section| {
            section.entries.iter().any(|entry| entry.id == id)
                || section
                    .folded
                    .as_ref()
                    .is_some_and(|members| members.iter().any(|entry| entry.id == id))
        })
    }
}

/// 从布局 + 命令表 + 状态位算出本帧工具栏
///
/// 布局段是**权威**：顺序、可见性、分组都按它；固定段只收布局目录之外、仍声明要在工具栏上
/// 出现的命令（它们排不进自定义面板，与旧库「固定区」同口径）。
/// `bookmarked` = 光标所在行已有书签；`lsp_on` = 语言服务对本文档处于开启态；
/// `template_count` = 宿主注入的模板条数（0 → 「插入模板」这一格置灰：命令谓词只看
/// `SpecView` / `UiState`，看不见模板表）。
pub fn build(
    spec: &SpecView,
    ui: &UiState,
    bookmarked: bool,
    lsp_on: bool,
    layout: &ToolbarLayout,
    template_count: usize,
) -> ToolbarModel {
    let mut sections: Vec<ToolbarSection> = Vec::new();

    // 0) 最左固定前置：书签 / 函数手册不跟布局走（旧栈同口径）
    let prefix: Vec<Entry> = PREFIX_COMMANDS
        .iter()
        .map(|id| entry_of(CommandId::new(id), spec, ui, bookmarked, lsp_on, template_count))
        .collect();

    // 1) 布局段：目录 12 项按用户排过的顺序与可见性摆；整段没按钮就不生成（否则多一条空分隔）
    for group in layout.groups() {
        let visible = group.visible_items(layout);
        let mut entries = Vec::new();
        for item in &visible {
            let Some(id) = command_of(*item) else {
                // 目录项没有命令（当前 12 项全接上，这条分支留给将来新增目录项）
                continue;
            };
            if PREFIX_COMMANDS.contains(&id.as_str()) {
                continue; // 已固定在最左，布局段不再摆第二份
            }
            entries.push(entry_of(id, spec, ui, bookmarked, lsp_on, template_count));
        }
        if entries.is_empty() {
            continue;
        }
        // 折叠：可见项 ≥ 2 才折（一项折叠没有意义），且 ▾ 菜单里真收得出成员；
        // 收不出就保持展开——宁可多摆两格，也不给一个点了没内容的下拉
        let mut folded = None;
        if visible.len() >= 2 && layout.is_collapsed(group.head) {
            let members: Vec<Entry> = visible
                .iter()
                .filter(|item| **item != group.head && FOLD_MENU_FAMILY.contains(item))
                .filter_map(|item| command_of(*item))
                .map(|id| entry_of(id, spec, ui, bookmarked, lsp_on, template_count))
                .collect();
            if !members.is_empty() {
                entries.truncate(1); // 段内只留组首一件；其余进 ▾
                folded = Some(members);
            }
        }
        sections.push(ToolbarSection {
            title: group.head.label(),
            entries,
            tail_separator: group.tail_separator,
            folded,
        });
    }

    // 2) 固定段：`Place::Toolbar` 里不在布局目录的命令，按 `Group` 分组成段、排在布局段之后
    for group in ORDER {
        let mut entries = Vec::new();
        for command in editor_model::command::placed(Place::Toolbar) {
            if item_of(command.id).is_some() {
                continue; // 已在布局段里摆过
            }
            if PREFIX_COMMANDS.contains(&command.id.as_str()) {
                continue; // 已固定在最左
            }
            let Some(entry_group) = group_of(command.id) else {
                continue;
            };
            if entry_group != *group {
                continue;
            }
            entries.push(entry_of(command.id, spec, ui, bookmarked, lsp_on, template_count));
        }
        if entries.is_empty() {
            continue;
        }
        sections.push(ToolbarSection {
            title: group.title(),
            entries,
            tail_separator: false,
            folded: None, // 固定段不在自定义范围，不折叠
        });
    }

    ToolbarModel { prefix, sections }
}

/// 目录项 → 命令（12 项**全部**接上）
///
/// 改这里等于改「工具栏上这一格按下去发什么」：只在目录项真正有命令时才接，
/// 宁可这一段少一格，也不摆一个点了没反应的按钮（`ui/commands.rs` 文件头禁止空壳）。
/// `ExecBatch` 于 2026-12-02 接上（`editor.execute-batch`）：切分在
/// `editor_services::sql::scope::statements`，逐条串行提交在 `app::editor_gateway::Entry`。
/// `TxAutoCommit` 同日接上（`editor.tx-auto-commit`）：手动事务开关，事务端口见
/// `editor_model::contract::svc::ConnectionPort`。
pub fn command_of(item: ToolbarItemId) -> Option<CommandId> {
    let id = match item {
        ToolbarItemId::ExecRun => CommandId::new("editor.execute"),
        ToolbarItemId::ExecAll => CommandId::new("editor.execute-all"),
        ToolbarItemId::ExecCurrent => CommandId::new("editor.execute-current"),
        ToolbarItemId::ExecSelection => CommandId::new("editor.execute-selection"),
        ToolbarItemId::ExecNewSet => CommandId::new("editor.execute-new-set"),
        ToolbarItemId::ExecBatch => CommandId::new("editor.execute-batch"),
        ToolbarItemId::Explain => CommandId::new("editor.explain"),
        ToolbarItemId::Format => CommandId::new("editor.format"),
        ToolbarItemId::History => CommandId::new("editor.history"),
        ToolbarItemId::Template => CommandId::new("editor.insert-template"),
        ToolbarItemId::Lineage => CommandId::new("editor.lineage"),
        ToolbarItemId::Resources => CommandId::new("editor.resources"),
        ToolbarItemId::Translate => CommandId::new("editor.translate"),
        ToolbarItemId::TxAutoCommit => CommandId::new("editor.tx-auto-commit"),
    };
    Some(id)
}

/// 命令 → 目录项（`build` 判"这条命令是否已在布局段里"用）
pub fn item_of(id: CommandId) -> Option<ToolbarItemId> {
    ToolbarItemId::ALL
        .iter()
        .copied()
        .find(|item| command_of(*item) == Some(id))
}

/// 命令 → 图标（一格一图，工具栏按图标摆，文案进 tooltip）
///
/// 目录 12 项与旧栈 `crates/editor/src/support/toolbar.rs::ToolbarItemId::icon`
/// （删除前提交 `9afa711a^`）逐项同值；固定段 / 前置命令按旧栈各自按钮的图标补齐，
/// 使工具栏形态回到「图标 + tooltip」而不是文字按钮。
pub fn icon_of(id: CommandId) -> IconName {
    match id.as_str() {
        // 目录 12 项（与旧栈 ToolbarItemId::icon 同值）
        "editor.execute" => IconName::Play,
        "editor.execute-all" => IconName::SquareTerminal,
        "editor.execute-current" => IconName::Play,
        "editor.execute-selection" => IconName::Square,
        "editor.execute-batch" => IconName::Menu,
        "editor.execute-new-set" => IconName::SquarePlus,
        "editor.explain" => IconName::Braces,
        "editor.translate" => IconName::ArrowRightLeft,
        "editor.insert-template" => IconName::FilePlus,
        "editor.tx-auto-commit" => IconName::ArrowUpDown,
        "editor.format" => IconName::Replace,
        "editor.history" => IconName::Timeline,
        // 固定段 / 最左前置
        "editor.save" => IconName::Save,
        "editor.save-as" => IconName::SaveAll,
        "editor.open" => IconName::FolderOpen,
        "editor.close" => IconName::X,
        "editor.toggle-comment" => IconName::MessageSquare,
        "editor.run-script" => IconName::Terminal,
        "editor.complete" => IconName::Sparkles,
        "editor.signature-help" => IconName::Info,
        "editor.function-manual" => IconName::BookMarked,
        "editor.toggle-bookmark" => IconName::Bookmark,
        "editor.next-bookmark" => IconName::ChevronDown,
        "editor.prev-bookmark" => IconName::ChevronUp,
        "editor.bookmark-note" => IconName::StickyNote,
        // 管理器是「书签表」而不是「这一行有没有书签」：与 toggle 的 Bookmark 区分开
        "editor.bookmark-manager" => IconName::BookmarkCheck,
        "editor.export-result" => IconName::Download,
        "editor.toggle-lsp" => IconName::Zap,
        "editor.lineage" => IconName::GitBranch,
        "editor.resources" => IconName::Database,
        // 本地逻辑计划（不是源库 EXPLAIN）：与「执行计划」的 Braces 图标区分开
        "editor.plan" => IconName::ListTree,
        // 表外 id（拼错时）也给一个确定图标：与 entry_of 的"永远灰"同一防御
        _ => IconName::Square,
    }
}

/// 模式 → 图标（工具栏最左模式入口的「图标 + 模式名」）
///
/// 与旧栈 `crates/editor/src/support/toolbar.rs::mode_icon`（`9afa711a^`）逐项同值：
/// 图标是**工具栏概念**，放这里而不是 `Mode`——模型层不依赖图标资产。
pub fn mode_icon(mode: Mode) -> IconName {
    match mode {
        Mode::General => IconName::FileCode,
        Mode::Sql => IconName::Database,
        Mode::Analysis => IconName::Notebook,
    }
}

/// 目录项 → 图标（自定义面板的「图标功能」列用；没接命令的目录项返回 `None`，不摆空格子）
pub fn icon_of_item(item: ToolbarItemId) -> Option<IconName> {
    command_of(item).map(icon_of)
}

/// 一条命令 → 一格（谓词与文案取命令表，开关态取面板当前状态）
fn entry_of(
    id: CommandId,
    spec: &SpecView,
    ui: &UiState,
    bookmarked: bool,
    lsp_on: bool,
    template_count: usize,
) -> Entry {
    let Some(command) = editor_model::command::by_id(id) else {
        // `COMMANDS` 是唯一清单，调用方给的都是表内 id；真给了表外 id 就摆一格"永远灰"的按钮，
        // 比 panic 安全（测试 `toolbar_covers_every_layout_command` 会拦住拼错）
        return Entry {
            id,
            title: id.as_str(),
            icon: icon_of(id),
            action: "",
            enabled: false,
            toggled: false,
        };
    };
    let toggled = match id.as_str() {
        "editor.toggle-bookmark" => bookmarked,
        "editor.toggle-lsp" => lsp_on,
        // 事务开关：在事务里 = 亮（再点是 COMMIT）；状态来自会话快照，不由本格自存
        "editor.tx-auto-commit" => ui.in_transaction,
        _ => false,
    };
    // 模板表是宿主注入的运行期数据，谓词看不见它：没有模板时这一格置灰（点了只会弹一个空面板）
    let no_templates = id.as_str() == "editor.insert-template" && template_count == 0;
    Entry {
        id,
        title: command.title,
        icon: icon_of(id),
        action: command.action.tag(),
        enabled: command.enabled(spec, ui) && !no_templates,
        toggled,
    }
}

/// 命令 id → 组（唯一映射表；**命令表里每一条都必须在这里登记**，
/// 固定段与右键菜单按它分组，布局段不看它）
pub fn group_of(id: CommandId) -> Option<Group> {
    let group = match id.as_str() {
        "editor.save" | "editor.save-as" | "editor.open" | "editor.close" | "editor.history" => {
            Group::File
        }
        "editor.toggle-comment"
        | "editor.format"
        | "editor.complete"
        | "editor.insert-template"
        // 折叠四条（刀 D-10）：形态归「编辑」（收/展是编辑区的视图手势），
        // 但只进菜单与命令面板、不进工具栏（`places` 里没有 Toolbar）
        | "editor.fold-toggle"
        | "editor.fold-unfold"
        | "editor.fold-all"
        | "editor.unfold-all" => Group::Edit,
        "editor.execute"
        | "editor.execute-current"
        | "editor.execute-selection"
        | "editor.execute-new-set"
        | "editor.execute-batch"
        | "editor.execute-all"
        | "editor.explain"
        | "editor.run-script"
        | "editor.lineage"
        | "editor.resources"
        | "editor.plan"
        | "editor.translate"
        | "editor.tx-auto-commit"
        | "editor.stop-on-error"
        | "editor.stop" => Group::Run,
        "editor.toggle-bookmark"
        | "editor.next-bookmark"
        | "editor.prev-bookmark"
        | "editor.next-cell"
        | "editor.prev-cell"
        | "editor.bookmark-note"
        | "editor.bookmark-manager" => Group::Navigate,
        "editor.export-result" => Group::Output,
        "editor.toggle-lsp" | "editor.signature-help" | "editor.function-manual" => Group::Lsp,
        _ => return None,
    };
    Some(group)
}
