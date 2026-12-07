// 责任: 命令表——`CommandSpec{id,title,when,action,places}` 一张表，训练"哪些命令在当前状态可用"；
// 工具栏、右键菜单、命令面板都由它**声明式**生成，UI 不得自己攒按钮、也不得自己判可见性。
//
// 不拆理由: 表必须**整体可枚举**——`COMMANDS` 的长度、id 唯一性、标签齐全性、谓词真值表
// 都是对整表的断言；按领域拆成多个常量会让"全集"变成拼装结果，M4 的 dispatch 全覆盖断言
// 与工具栏/菜单的可视项计数就会失去单一来源。

// 边界（设计 §8）：
//   - 谓词只读 [`SpecView`]（由 `DocSpec` 派生的可用字段）与 [`UiState`]（只读 / 脏 / 有选区 /
//     有结果 / 执行器是否存在 / 语言服务是否可用），**不看模式标签**——模式是创建期的组合，
//     运行期能力全部派生（不变量 1）。
//   - 谓词是纯函数指针：没有闭包、没有捕获，可在单测里逐条枚举真值表。
//   - `action` 只是**稳定标签**，不引用任何 GUI 动作类型：ui 的 dispatch 把标签映射成具体动作。
//     标签齐全性由 M4 的 dispatch 全覆盖 + 一条断言保证（model 这一层没有 UI 可用枚举）。
//   - 结果网格的命令（复制单元格 / 提交改动 …）**不在本表**：它们是第二个 key context，
//     定义随 `result_panel`，不属于编辑器面板。

use crate::ids::CommandId;
use crate::session::BackendKind;
use crate::spec::Shape;

/// 命令的展示位置（同一张表驱动三个入口）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    /// 面板工具栏
    Toolbar,
    /// 右键菜单
    Menu,
    /// 命令面板（`Ctrl+Shift+P` 式）
    Palette,
}

/// 命令要落到哪个处理器（ui dispatch 的稳定标签，不是 GUI 动作类型名）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionRef(&'static str);

impl ActionRef {
    pub const fn new(tag: &'static str) -> Self {
        Self(tag)
    }

    pub const fn tag(self) -> &'static str {
        self.0
    }
}

/// 由 `DocSpec` 派生的可用字段（谓词的左半边输入）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpecView {
    pub shape: Shape,
    pub lang: crate::ids::LangId,
    /// 该语言能不能行注释（能不能注释是语言能力，不是模式能力）
    pub can_line_comment: bool,
    /// 该语言有没有进程运行候选（有才谈得上"用 Python 运行"）
    pub has_runnable: bool,
    /// 该语言有没有折叠方案（`FoldPlan::NONE` 的语言折不了：纯文本 / 自动档之外的长尾）
    pub can_fold: bool,
}

/// 派生自注册表的一步：把 `DocSpec` 与它的 `LangProfile` 合成谓词输入
impl SpecView {
    pub const fn new(shape: Shape, lang: crate::ids::LangId) -> Self {
        Self {
            shape,
            lang,
            can_line_comment: false,
            has_runnable: false,
            can_fold: false,
        }
    }

    /// 从语言档案补齐能力位（`None` = 语言没注册过：能力位全假，命令自然置灰）
    pub fn with_profile(mut self, profile: Option<&crate::lang::LangProfile>) -> Self {
        if let Some(profile) = profile {
            self.can_line_comment = profile.comment.has_line();
            self.has_runnable = profile.runs_as_process();
            self.can_fold = !profile.fold.is_none();
        }
        self
    }
}

/// 面板当前状态（谓词的右半边输入）
///
/// 由 ui 的 dispatch 在每次渲染前装配（M4）；**不是**面板状态的权威副本——权威在
/// `panel::state`，这里只带谓词需要的几个位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UiState {
    pub read_only: bool,
    pub dirty: bool,
    pub has_selection: bool,
    pub has_result: bool,
    /// 当前会话的执行器种类（`None` = 只读，不能执行）
    pub exec: Option<BackendKind>,
    /// 语言服务当前是否可用（`Off` / 未就绪 / 降级都算不可用）
    pub lsp_ready: bool,
    /// 当前语言的语言服务是否可由用户开关（只有外部服务 `LspPolicy::On` 为真）
    ///
    /// 内置引擎（SQL 的进程内引擎）恒在，不需要也不允许"关掉语言服务"；
    /// 没有语言服务（纯文本）根本没有这一项——两种都不该摆一个按了没反应的开关。
    pub lsp_switchable: bool,
    /// 绑定连接当前是否在事务里（工具栏「事务」格的开关态 + 状态栏 TX 段的唯一输入）
    ///
    /// 真相在宿主（`ConnectionPort::in_transaction`，刀 9 新开的事务端口）：本层只带这一位，
    /// 不猜、不缓存——`None` 会话 / 只读会话恒 `false`。
    pub in_transaction: bool,
    /// 「遇错即停」：批量执行 / 「全部运行」中途失败后不再交下一格
    ///
    /// 真相在宿主（`app::editor_gateway::Entry::stop_on_error`）：本层只带这一位，
    /// 不猜、不缓存。默认 `false` = 保持既有行为（一格失败照跑下一格，`BatchPolicy::default()`）。
    pub stop_on_error: bool,
}

/// 一条命令
#[derive(Clone, Copy)]
pub struct CommandSpec {
    pub id: CommandId,
    pub title: &'static str,
    /// 纯谓词：`true` = 可点
    pub when: fn(&SpecView, &UiState) -> bool,
    pub action: ActionRef,
    pub places: &'static [Place],
}

impl std::fmt::Debug for CommandSpec {
    /// 谓词是函数指针，打印成 `<fn>`（`{:?}` 只用于测试失败信息与日志）
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandSpec")
            .field("id", &self.id.as_str())
            .field("title", &self.title)
            .field("when", &"<fn>")
            .field("action", &self.action.tag())
            .field("places", &self.places)
            .finish()
    }
}

impl CommandSpec {
    pub fn enabled(&self, spec: &SpecView, ui: &UiState) -> bool {
        (self.when)(spec, ui)
    }

    pub fn in_place(&self, place: Place) -> bool {
        self.places.contains(&place)
    }
}

// ---------------------------------------------------------------- 谓词表
//
// 全部是"看状态位"的纯函数。命名即语义，测试逐条枚举真值表（见 tests/command_table.rs）。

/// 永远可点（打开 / 关闭面板这类不依赖文档状态）
pub fn always(_: &SpecView, _: &UiState) -> bool {
    true
}

/// 可编辑（非只读）
pub fn editable(_: &SpecView, ui: &UiState) -> bool {
    !ui.read_only
}

/// 有改动（保存才可点）
pub fn dirty_and_editable(_: &SpecView, ui: &UiState) -> bool {
    !ui.read_only && ui.dirty
}

/// 有执行器（执行命令的硬前提）
pub fn has_exec(_: &SpecView, ui: &UiState) -> bool {
    ui.exec.is_some()
}

/// 有执行器且可编辑（执行前要不要先落内容由 runtime 决定，这里只管按钮亮不亮）
pub fn runnable(_: &SpecView, ui: &UiState) -> bool {
    ui.exec.is_some() && !ui.read_only
}

/// 有执行器、可编辑**且有选区**（显式「执行选区」的硬前提）
///
/// 与 [`runnable`] 的差别只在选区位：这条命令不回退到光标语句，没有选区时点它
/// 只会得到"先选一段"的拒绝——按钮就该在那一刻是灰的。
pub fn runnable_with_selection(_: &SpecView, ui: &UiState) -> bool {
    ui.exec.is_some() && !ui.read_only && ui.has_selection
}

/// 有结果（导出 / 对比这类针对结果的命令）
pub fn has_result(_: &SpecView, ui: &UiState) -> bool {
    ui.has_result
}

/// 语言服务可用（签名帮助 / 类型信息这类）
pub fn lsp_ready(_: &SpecView, ui: &UiState) -> bool {
    ui.lsp_ready
}

/// 语言允许行注释（`Ctrl+/`）
///
/// **不要求选区**：光标停在某行上时 `Ctrl+/` 就作用那一行（与 VSCode / DataGrip 一致）——
/// 把"有选区"写进谓词会让最常见的用法（点一下、按一下）变成置灰。
pub fn commentable(spec: &SpecView, ui: &UiState) -> bool {
    !ui.read_only && spec.can_line_comment
}

/// 该语言能按进程跑（"运行脚本"这类命令）
pub fn has_runnable(spec: &SpecView, ui: &UiState) -> bool {
    spec.has_runnable && !ui.read_only
}

/// 当前文档是 SQL（资源预览 / 列血缘这类**静态**分析命令的硬前提）
///
/// 只看语言、不看连接与方言：两份清单都由解析器算，没有执行器也能用（血缘穿透基表列才需要
/// 表目录，那一层降级在服务侧给原因，不在谓词里提前置灰）。
pub fn sql_doc(spec: &SpecView, _: &UiState) -> bool {
    spec.lang.as_str() == "sql"
}

/// SQL 且可编辑（方言转译这种"要改正文"的命令的硬前提）
///
/// 只读文档也能看两份静态清单（资源 / 血缘），但转译的产物是**替换正文**——只读时
/// 按钮就该是灰的，别让人点开预览窗再吃一句拒绝。
pub fn sql_doc_editable(spec: &SpecView, ui: &UiState) -> bool {
    spec.lang.as_str() == "sql" && !ui.read_only
}

/// 单元外壳（分析模式 `# %%`）：跳格只在切出了格的外壳下有意义
///
/// 单文档 / 分屏里没有"格"这个概念，摆出「下一个单元」只会得到一个空跳转。
pub fn cells(spec: &SpecView, _: &UiState) -> bool {
    spec.shape == Shape::Cells
}

/// 这份文档能不能折（语言有 `FoldPlan` 才谈得上折叠；纯文本恒灰）
///
/// **不看有没有候选**：候选是文本的函数（`BEGIN…END` 里才有块），打开一份空文档时
/// 按钮亮着、按下去什么都不折——与 VSCode 一致，不按文本内容逐帧算可点性。
/// 也不看只读：折叠只是视图形态，不该要写权限。
pub fn foldable(spec: &SpecView, _: &UiState) -> bool {
    spec.can_fold
}

// ---------------------------------------------------------------- 命令表
//
// 顺序 = 同一位置内的展示顺序。清单来自现状 `support/commands.rs` 的 `actions!(editor, …)`，
// 加上"语言服务开关"（LSP 可关闭是设计 §7.1 的硬要求，没有开关就关不掉）。

const TOOLBAR_AND_MENU: &[Place] = &[Place::Toolbar, Place::Menu];
const MENU_ONLY: &[Place] = &[Place::Menu];
const PALETTE_AND_MENU: &[Place] = &[Place::Palette, Place::Menu];
const ALL_PLACES: &[Place] = &[Place::Toolbar, Place::Menu, Place::Palette];

const SAVE: CommandSpec = CommandSpec {
    id: CommandId::new("editor.save"),
    title: "保存",
    when: dirty_and_editable,
    action: ActionRef::new("doc.save"),
    places: ALL_PLACES,
};

const SAVE_AS: CommandSpec = CommandSpec {
    id: CommandId::new("editor.save-as"),
    title: "另存为",
    when: editable,
    action: ActionRef::new("doc.save-as"),
    places: ALL_PLACES,
};

const OPEN: CommandSpec = CommandSpec {
    id: CommandId::new("editor.open"),
    title: "打开文件",
    when: always,
    action: ActionRef::new("doc.open"),
    places: ALL_PLACES,
};

const CLOSE: CommandSpec = CommandSpec {
    id: CommandId::new("editor.close"),
    title: "关闭面板",
    when: always,
    action: ActionRef::new("panel.close"),
    places: PALETTE_AND_MENU,
};

const TOGGLE_COMMENT: CommandSpec = CommandSpec {
    id: CommandId::new("editor.toggle-comment"),
    title: "切换注释",
    when: commentable,
    action: ActionRef::new("edit.toggle-comment"),
    places: TOOLBAR_AND_MENU,
};

const FORMAT: CommandSpec = CommandSpec {
    id: CommandId::new("editor.format"),
    title: "格式化",
    when: editable,
    action: ActionRef::new("edit.format"),
    places: TOOLBAR_AND_MENU,
};

const EXECUTE: CommandSpec = CommandSpec {
    id: CommandId::new("editor.execute"),
    title: "执行",
    when: runnable,
    action: ActionRef::new("run.execute"),
    places: TOOLBAR_AND_MENU,
};

const EXECUTE_ALL: CommandSpec = CommandSpec {
    id: CommandId::new("editor.execute-all"),
    title: "执行全部",
    when: runnable,
    action: ActionRef::new("run.execute-all"),
    // 布局的 12 项目录里 `ExecAll` 默认可见（旧库工具栏也摆它），落位必须跟着说进工具栏：
    // 原来的 `MENU_ONLY` 是"工具栏还没读布局"时的临时态
    places: TOOLBAR_AND_MENU,
};

const RUN_SCRIPT: CommandSpec = CommandSpec {
    id: CommandId::new("editor.run-script"),
    title: "运行脚本",
    when: has_runnable,
    action: ActionRef::new("run.script"),
    places: TOOLBAR_AND_MENU,
};

/// 批量执行（工具栏 `ExecBatch`）：整篇按语句切开、逐条提交，每条各占一个结果集
///
/// 与「执行全部」的差别是**提交粒度**：`ExecuteAll` 把整篇当一次执行（一份结果），
/// 本命令逐条独立成败（P4 口径：逐条独立、失败不中断，与 DBeaver 的 Execute script 一致）。
/// 切分在 `editor_services::sql::scope::statements`，串行提交在 `app::editor_gateway::Entry`
/// （队列 + 回执泵推进，见 `Entry::start_batch` / `advance_batch`）。
const EXECUTE_BATCH: CommandSpec = CommandSpec {
    id: CommandId::new("editor.execute-batch"),
    title: "分批执行",
    when: runnable,
    action: ActionRef::new("run.execute-batch"),
    places: TOOLBAR_AND_MENU,
};

// ---------------------------------------------------------------- 工具栏目录项（M7-F-4a）
//
// 这四条补的是 `ToolbarItemId` 12 项目录里原本"没有命令"的那几项（`ExecCurrent` /
// `ExecSelection` / `ExecNewSet` / `History`）。落位是 `TOOLBAR_AND_MENU`：F-4 主体已把
// 工具栏渲染接到 `ToolbarLayout`（顺序 / 可见性 / 分组都由布局决定），所以这四条进工具栏
// 不会再把目录声明"默认隐藏"的两项（执行当前语句 / 执行选区）变成常驻按钮——默认布局里
// 它们仍然是隐藏的，用户在自定义面板里打开才出现。
//
// 目录里原本没有命令的三项（`ExecBatch` / `Translate` / `TxAutoCommit`）已于 2026-12-02 全部接上：
// `Translate`（刀 6，`TRANSLATE`）、`ExecBatch`（`EXECUTE_BATCH`，切分在
// `services::sql::scope::statements`，串行提交在 `app::editor_gateway::Entry`）、
// `TxAutoCommit`（刀 9，`TX_AUTO_COMMIT`：手动事务开关，事务端口见
// `model::contract::svc::ConnectionPort::{in_transaction,begin_transaction,commit_transaction}`）。
//
// `Explain` 已于 2026-12-01 补上（见下方 `EXPLAIN_PLAN`）：方言前缀规则落在
// `crates/app/src/editor_run.rs::explain_prefix`，执行链在网关按绑定连接的方言拼前缀。
// `Template` 已于 2026-12-01 补上（见下方 `INSERT_TEMPLATE`）：模板表由宿主从
// `store::persistence::sql_template_store` 读出、经 `EditorView::set_templates` 注入。

const EXECUTE_CURRENT: CommandSpec = CommandSpec {
    id: CommandId::new("editor.execute-current"),
    title: "执行当前语句",
    when: runnable,
    action: ActionRef::new("run.execute-current"),
    places: TOOLBAR_AND_MENU,
};

const EXECUTE_SELECTION: CommandSpec = CommandSpec {
    id: CommandId::new("editor.execute-selection"),
    title: "执行选区",
    when: runnable_with_selection,
    action: ActionRef::new("run.execute-selection"),
    places: TOOLBAR_AND_MENU,
};

const EXECUTE_NEW_SET: CommandSpec = CommandSpec {
    id: CommandId::new("editor.execute-new-set"),
    title: "在新结果标签中执行",
    when: runnable,
    action: ActionRef::new("run.execute-new-set"),
    places: TOOLBAR_AND_MENU,
};

/// 执行计划（`EXPLAIN`）：取段同主执行，由网关按绑定连接的方言加前缀
///
/// `when` 用 `runnable`（有执行器且可编辑）：没有执行器就没有方言，拼不出前缀；
/// 前缀表见 `crates/app/src/editor_run.rs::explain_prefix`（本刀只覆盖四家：
/// postgres / mysql / duckdb 用 `EXPLAIN `，sqlite 用 `EXPLAIN QUERY PLAN `；
/// mssql / oracle 的双语句下发与专用计划面板不在本刀范围，网关会明确拒绝而不是硬拼）
const EXPLAIN_PLAN: CommandSpec = CommandSpec {
    id: CommandId::new("editor.explain"),
    title: "执行计划",
    when: runnable,
    action: ActionRef::new("run.explain"),
    places: TOOLBAR_AND_MENU,
};

const SHOW_HISTORY: CommandSpec = CommandSpec {
    id: CommandId::new("editor.history"),
    title: "历史",
    when: always,
    action: ActionRef::new("view.history"),
    places: TOOLBAR_AND_MENU,
};

/// 插入模板：工具栏 12 项目录里的 `Template`
///
/// `when` 用 `editable`：插入模板就是改写文档，只读文档不接（视图层还会再拦一次，
/// 因为"按下时文档已被切成只读"与"谓词装配时已只读"是两件事）。
/// 总开关不在谓词里：模板表由宿主注入（`EditorView::set_templates`），谓词只看得见
/// `SpecView` / `UiState`，所以"没有可用模板就置灰"这一层由 `chrome::toolbar::build`
/// 按 `template_count` 决定。
const INSERT_TEMPLATE: CommandSpec = CommandSpec {
    id: CommandId::new("editor.insert-template"),
    title: "插入模板",
    when: editable,
    action: ActionRef::new("edit.insert-template"),
    places: TOOLBAR_AND_MENU,
};

const COMPLETE: CommandSpec = CommandSpec {
    id: CommandId::new("editor.complete"),
    title: "补全",
    when: editable,
    action: ActionRef::new("edit.complete"),
    places: PALETTE_AND_MENU,
};

const SIGNATURE_HELP: CommandSpec = CommandSpec {
    id: CommandId::new("editor.signature-help"),
    title: "签名帮助",
    when: lsp_ready,
    action: ActionRef::new("lsp.signature-help"),
    places: PALETTE_AND_MENU,
};

const FUNCTION_MANUAL: CommandSpec = CommandSpec {
    id: CommandId::new("editor.function-manual"),
    title: "函数手册",
    when: editable,
    action: ActionRef::new("help.function-manual"),
    // 它一直摆在工具栏上（原「最左固定前置」的第三颗）；2026-12-08 起并入布局目录，
    // 落位声明跟着补上 `Toolbar`，否则「凡工具栏按钮都进目录」的断言说不通
    places: TOOLBAR_AND_MENU,
};

const TOGGLE_BOOKMARK: CommandSpec = CommandSpec {
    id: CommandId::new("editor.toggle-bookmark"),
    title: "切换书签",
    when: editable,
    action: ActionRef::new("nav.toggle-bookmark"),
    places: TOOLBAR_AND_MENU,
};

const NEXT_BOOKMARK: CommandSpec = CommandSpec {
    id: CommandId::new("editor.next-bookmark"),
    title: "下一个书签",
    when: editable,
    action: ActionRef::new("nav.next-bookmark"),
    places: PALETTE_AND_MENU,
};

const PREV_BOOKMARK: CommandSpec = CommandSpec {
    id: CommandId::new("editor.prev-bookmark"),
    title: "上一个书签",
    when: editable,
    action: ActionRef::new("nav.prev-bookmark"),
    places: PALETTE_AND_MENU,
};

const BOOKMARK_NOTE: CommandSpec = CommandSpec {
    id: CommandId::new("editor.bookmark-note"),
    title: "书签备注",
    when: editable,
    action: ActionRef::new("nav.bookmark-note"),
    places: MENU_ONLY,
};

/// 书签管理器：列表 + 搜索 + 双击跳转 / 改说明 / 删除
///
/// 只要文档有路径就能用（只读文档也能整理书签），所以 `when` 与「切换书签」同档；
/// 进命令面板与导航菜单，不占工具栏（工具栏那一位是「切换书签」，管理器的入口在书签分组里）。
const BOOKMARK_MANAGER: CommandSpec = CommandSpec {
    id: CommandId::new("editor.bookmark-manager"),
    title: "书签管理器",
    when: editable,
    action: ActionRef::new("nav.bookmark-manager"),
    places: PALETTE_AND_MENU,
};

const EXPORT_RESULT: CommandSpec = CommandSpec {
    id: CommandId::new("editor.export-result"),
    title: "导出结果",
    when: has_result,
    action: ActionRef::new("result.export"),
    places: TOOLBAR_AND_MENU,
};

/// 语言服务可开关（外部服务才有开关；内置引擎 / 无服务都不摆）
pub fn lsp_switchable(_: &SpecView, ui: &UiState) -> bool {
    ui.lsp_switchable
}

const TOGGLE_LSP: CommandSpec = CommandSpec {
    id: CommandId::new("editor.toggle-lsp"),
    title: "语言服务",
    when: lsp_switchable,
    action: ActionRef::new("lsp.toggle"),
    places: ALL_PLACES,
};

const SHOW_LINEAGE: CommandSpec = CommandSpec {
    id: CommandId::new("editor.lineage"),
    title: "血缘",
    when: sql_doc,
    action: ActionRef::new("sql.lineage"),
    places: TOOLBAR_AND_MENU,
};

const SHOW_RESOURCES: CommandSpec = CommandSpec {
    id: CommandId::new("editor.resources"),
    title: "资源预览",
    when: sql_doc,
    action: ActionRef::new("sql.resources"),
    places: TOOLBAR_AND_MENU,
};

/// 解释计划：**本地**逻辑算子图（sqlglot `planner::plan`），不执行 SQL、不发 EXPLAIN
///
/// 与 [`EXPLAIN_PLAN`] 的分工：那个是「执行计划」——按绑定连接拼 `EXPLAIN` 前缀发到源库，
/// 计划落在结果集里；这个是「解释计划」——纯解析，任何方言（含没连库的只读 SQL）都能看。
/// 两条命令都留在工具栏，因为回答的是两个不同问题：「数据库打算怎么跑」与「这句被拆成哪些算子」。
const SHOW_PLAN: CommandSpec = CommandSpec {
    id: CommandId::new("editor.plan"),
    title: "解释计划",
    when: sql_doc,
    action: ActionRef::new("sql.explain"),
    places: TOOLBAR_AND_MENU,
};

const TRANSLATE: CommandSpec = CommandSpec {
    id: CommandId::new("editor.translate"),
    title: "转译",
    when: sql_doc_editable,
    action: ActionRef::new("sql.translate"),
    places: TOOLBAR_AND_MENU,
};

/// 事务开关（工具栏 `TxAutoCommit` 那一格）：**手动事务**——不在事务里就 `BEGIN`，
/// 已经在事务里就 `COMMIT`（再点一次即提交，与旧栈同一颗按钮的两种态）。
///
/// 口径说明（刀 9，2026-12-02）：不叫"自动提交开关"、也不发 `SET autocommit`——
/// 那种形态要给每条连接跟踪会话变量、还要一条新通道，成本最高且用户没拍板；
/// 手动事务直接复用引擎已有 `begin/commit_transaction`，状态由宿主回读。
/// 开关态（`toggled`）取 `UiState::in_transaction`，不是本命令自己存的状态。
const TX_AUTO_COMMIT: CommandSpec = CommandSpec {
    id: CommandId::new("editor.tx-auto-commit"),
    title: "事务",
    when: runnable,
    action: ActionRef::new("sql.tx"),
    places: TOOLBAR_AND_MENU,
};

/// 停止执行（刀 D-6）：请求中断这一份文档正在跑的那条，并停掉「全部运行」的排程
///
/// 谓词用 [`has_exec`]（有执行器即可点），**不用** `runnable`：取消不是改文本，
/// 只读文档里跑着的查询同样要能停。按钮不按"此刻真在跑"置灰——面板没有在途状态位
/// （`Phase` 只有开/关/后台），要做得先给 `UiState` 加一位在途标志；那是一位新状态，
/// 不是本刀的接线。按了没有在跑的，网关如实说"没有在跑的执行"，不假装停过。
const STOP_EXECUTION: CommandSpec = CommandSpec {
    id: CommandId::new("editor.stop"),
    title: "停止执行",
    when: has_exec,
    action: ActionRef::new("run.cancel"),
    places: MENU_ONLY,
};

/// 「遇错即停」（刀 D-8）：批量执行 / 「全部运行」中途失败后不再交下一格
///
/// 开关态（`toggled`）取 `UiState::stop_on_error`：真相在宿主（`Entry::stop_on_error`）。
/// 默认 `false` = 保持既有行为（一格失败照跑下一格），打开才切到
/// `BatchPolicy::StopOnError`——先给出口，不悄悄改默认（改默认是产品裁决，不是接线）。
const STOP_ON_ERROR: CommandSpec = CommandSpec {
    id: CommandId::new("editor.stop-on-error"),
    title: "遇错即停",
    when: has_exec,
    action: ActionRef::new("run.toggle-stop-on-error"),
    places: PALETTE_AND_MENU,
};

/// 跳格（C4）：分析模式 `# %%` 切出的单元之间移动
///
/// 键位 `ctrl-alt-pageup/pagedown` 在 `crates/app/src/editor_keys.rs`；这里登记命令表，
/// 是为了让「有动作 / 有键位 / 有落点」三者闭合（命令面板与菜单也能找到它）。
const NEXT_CELL: CommandSpec = CommandSpec {
    id: CommandId::new("editor.next-cell"),
    title: "下一个单元",
    when: cells,
    action: ActionRef::new("nav.next-cell"),
    places: PALETTE_AND_MENU,
};

const PREV_CELL: CommandSpec = CommandSpec {
    id: CommandId::new("editor.prev-cell"),
    title: "上一个单元",
    when: cells,
    action: ActionRef::new("nav.prev-cell"),
    places: PALETTE_AND_MENU,
};

// ---- 折叠（刀 D-10）：内核早已能折（候选 + 行号栏箭头），但键盘 / 菜单 / 命令面板
// 一条入口都没有——只能拿鼠标点那个小三角。下列四条把入口补齐，落点仍在内核
// （`body::EditorBody::toggle_fold_at_cursor` 等），本层不缓存折叠态。

/// 折叠 / 展开光标所在块（VSCode `Ctrl+Shift+[` 同一颗键的双向语义）
const FOLD_TOGGLE: CommandSpec = CommandSpec {
    id: CommandId::new("editor.fold-toggle"),
    title: "折叠 / 展开",
    when: foldable,
    action: ActionRef::new("view.fold-toggle"),
    places: PALETTE_AND_MENU,
};

/// 展开光标所在的块（`Ctrl+Shift+]`）；光标不在折叠块里时如实什么都不做
const FOLD_UNFOLD: CommandSpec = CommandSpec {
    id: CommandId::new("editor.fold-unfold"),
    title: "展开",
    when: foldable,
    action: ActionRef::new("view.fold-unfold"),
    places: PALETTE_AND_MENU,
};

/// 全部折叠 / 全部展开：按已登记的候选一次收起，无键位（VSCode 是 `Ctrl+K` 和弦，
/// 本仓键位表是平表、没有和弦，先只给菜单与命令面板）
const FOLD_ALL: CommandSpec = CommandSpec {
    id: CommandId::new("editor.fold-all"),
    title: "全部折叠",
    when: foldable,
    action: ActionRef::new("view.fold-all"),
    places: PALETTE_AND_MENU,
};

const UNFOLD_ALL: CommandSpec = CommandSpec {
    id: CommandId::new("editor.unfold-all"),
    title: "全部展开",
    when: foldable,
    action: ActionRef::new("view.unfold-all"),
    places: PALETTE_AND_MENU,
};

/// 全部命令（唯一清单；ui 只准从这里取，不得旁路新增）
pub const COMMANDS: &[CommandSpec] = &[
    SAVE,
    SAVE_AS,
    OPEN,
    CLOSE,
    TOGGLE_COMMENT,
    FORMAT,
    EXECUTE,
    EXECUTE_ALL,
    EXECUTE_CURRENT,
    EXECUTE_SELECTION,
    EXECUTE_NEW_SET,
    EXECUTE_BATCH,
    EXPLAIN_PLAN,
    SHOW_HISTORY,
    INSERT_TEMPLATE,
    RUN_SCRIPT,
    COMPLETE,
    SIGNATURE_HELP,
    FUNCTION_MANUAL,
    TOGGLE_BOOKMARK,
    NEXT_BOOKMARK,
    PREV_BOOKMARK,
    BOOKMARK_NOTE,
    BOOKMARK_MANAGER,
    NEXT_CELL,
    PREV_CELL,
    FOLD_TOGGLE,
    FOLD_UNFOLD,
    FOLD_ALL,
    UNFOLD_ALL,
    EXPORT_RESULT,
    TOGGLE_LSP,
    SHOW_LINEAGE,
    SHOW_RESOURCES,
    SHOW_PLAN,
    TRANSLATE,
    TX_AUTO_COMMIT,
    STOP_EXECUTION,
    STOP_ON_ERROR,
];

/// 按 id 查（键位注册与 dispatch 用；查不到 = 拼写错误，`None` 暴露它）
pub fn by_id(id: CommandId) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|spec| spec.id == id)
}

/// 某个位置上的命令（顺序 = 表顺序）
pub fn placed(place: Place) -> impl Iterator<Item = &'static CommandSpec> {
    COMMANDS.iter().filter(move |spec| spec.in_place(place))
}
