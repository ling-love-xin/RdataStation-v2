// 责任: 面板工具栏的内容模型——只回答"这一格按钮叫什么、在哪一段、亮不亮、按下去发哪个标签"，
// 不持有任何视图状态、不碰 `Button` 组件、不派发动作。
//
// 边界：顺序、可见性、分组**全部来自 `model::toolbar::ToolbarLayout`**（用户在自定义面板里排过的
// 那一份，M7-F-4 主体）；命令的文案 / 谓词 / 标签来自 `model::command::COMMANDS`，本层只做三件事——
//   1. 把布局的目录项映射成命令（24 项已全部接上；目录项无命令时跳过，见 [`command_of`]）；
//   2. 把两个"开关型"命令（书签 / 语言服务）映射成 `toggled`；
//   3. 按布局分段（段 = 分隔符界定的连续项）。
//
// 全量口径（2026-12-08）：**工具栏上除模式控件（`mode_picker`，是控件不是命令）与右对齐簇
// （通道 / 连接 / 只读锁，是会话状态显示）之外，凡命令按钮都进目录、都能在 `···` 面板里排与藏**
// ——原「最左固定前置（书签 / 函数手册）」与「固定段（保存 / 另存为 / 打开 / 注释 / 运行脚本 /
// 解释计划 / 导出结果 / 语言服务）」已并入布局，不再有"排不进自定义"的按钮。
// 新增组 = 改 `model::toolbar::ToolbarLayout::default_layout` 一处；目录项新增命令 = 改
// [`command_of`] 一处。

use editor_model::command::{SpecView, UiState};
use editor_model::ids::CommandId;
use editor_model::spec::mode::Mode;
use editor_model::toolbar::{ToolbarItemId, ToolbarLayout};
use gpui_kit::assets::IconName;

/// 命令分组（右键菜单 / 命令面板的节标题用；工具栏段序改由布局决定，不再按它）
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

/// 工具栏的一段（= 布局里被分隔符界定的连续项）
///
/// 渲染侧一段一个 `ToolbarGroup`：段边界即视觉分隔，不需要再插 `Separator`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarSection {
    /// 段标题（取组头项的目录名）
    pub title: &'static str,
    /// 本段要摆的按钮（已过滤：隐藏项 / 无命令的目录项都不在里面）
    pub entries: Vec<Entry>,
    /// 本段尾部有竖线分隔符（与布局投影同源）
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

/// 某组能不能折叠（自定义面板据此决定是否摆折叠开关，工具栏据此决定折不折）
///
/// 判据 = 可见项 ≥ 2（一项折叠没有意义）且 ▾ 菜单真收得出成员（只有执行族能收）。
/// 两处共用这一份判定：否则面板摆一个按了没反应、也不给 ▾ 的开关。
pub fn group_foldable(
    group: &editor_model::toolbar::ToolbarGroup,
    layout: &ToolbarLayout,
) -> bool {
    let visible = group.visible_items(layout);
    visible.len() >= 2
        && visible
            .iter()
            .any(|item| *item != group.head && FOLD_MENU_FAMILY.contains(item))
}


/// 一次渲染用的工具栏快照
///
/// `sections` 即布局的全部段（顺序 / 可见性 / 分组都来自用户排过的那一份）；模式控件由渲染层
/// 拼在最左，不属于本模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarModel {
    sections: Vec<ToolbarSection>,
}

impl ToolbarModel {
    pub fn sections(&self) -> &[ToolbarSection] {
        &self.sections
    }

    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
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
/// 布局是**唯一权威**：顺序、可见性、分组都按它（工具栏上除模式控件外没有第二处按钮来源）。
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

    // 目录 24 项按用户排过的顺序与可见性摆；整段没按钮就不生成（否则多一条空分隔）
    for group in layout.groups() {
        let visible = group.visible_items(layout);
        let mut entries = Vec::new();
        for item in &visible {
            let Some(id) = command_of(*item) else {
                // 目录项没有命令（当前 24 项全接上，这条分支留给将来新增目录项）
                continue;
            };
            entries.push(entry_of(id, spec, ui, bookmarked, lsp_on, template_count));
        }
        if entries.is_empty() {
            continue;
        }
        // 折叠：可见项 ≥ 2 才折（一项折叠没有意义），且 ▾ 菜单里真收得出成员；
        // 收不出就保持展开——宁可多摆两格，也不给一个点了没内容的下拉
        let mut folded = None;
        if layout.is_collapsed(group.head) && group_foldable(&group, layout) {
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

    ToolbarModel { sections }
}

/// 目录项 → 命令（24 项**全部**接上）
///
/// 改这里等于改「工具栏上这一格按下去发什么」：只在目录项真正有命令时才接，
/// 宁可这一段少一格，也不摆一个点了没反应的按钮（`ui/commands.rs` 文件头禁止空壳）。
/// `ExecBatch` 于 2026-12-02 接上（`editor.execute-batch`）：切分在
/// `editor_services::sql::scope::statements`，逐条串行提交在 `app::editor_gateway::Entry`。
/// `TxAutoCommit` 同日接上（`editor.tx-auto-commit`）：手动事务开关，事务端口见
/// `editor_model::contract::svc::ConnectionPort`。
/// 2026-12-08 补上原固定前置 / 固定段的十项（书签、函数手册、保存、另存为、打开、注释、
/// 运行脚本、解释计划、导出结果、语言服务）：它们本来就摆在工具栏上，只是以前排不进自定义面板。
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
        ToolbarItemId::Save => CommandId::new("editor.save"),
        ToolbarItemId::SaveAs => CommandId::new("editor.save-as"),
        ToolbarItemId::Open => CommandId::new("editor.open"),
        ToolbarItemId::ToggleComment => CommandId::new("editor.toggle-comment"),
        ToolbarItemId::RunScript => CommandId::new("editor.run-script"),
        ToolbarItemId::Plan => CommandId::new("editor.plan"),
        ToolbarItemId::ExportResult => CommandId::new("editor.export-result"),
        ToolbarItemId::ToggleLsp => CommandId::new("editor.toggle-lsp"),
        ToolbarItemId::ToggleBookmark => CommandId::new("editor.toggle-bookmark"),
        ToolbarItemId::FunctionManual => CommandId::new("editor.function-manual"),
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
/// 原布局 12 项与旧栈 `crates/editor/src/support/toolbar.rs::ToolbarItemId::icon`
/// （删除前提交 `9afa711a^`）逐项同值；2026-12-08 并入目录的十项（原固定段 / 原最左前置）按
/// 旧栈各自按钮的图标补齐，使工具栏形态回到「图标 + tooltip」而不是文字按钮。
pub fn icon_of(id: CommandId) -> IconName {
    match id.as_str() {
        // 原布局 12 项（与旧栈 ToolbarItemId::icon 同值）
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
        // 2026-12-08 并入目录的十项（原「固定段」八项 + 原「最左前置」两项），图标沿用旧栈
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
/// 右键菜单按它分组；工具栏的段序不看它——工具栏段序只看 [`ToolbarLayout`]）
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
