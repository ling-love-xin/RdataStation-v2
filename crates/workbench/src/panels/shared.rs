//! 面板与工作台之间共享的状态（`Shared`）与宿主动作请求。
//!
//! 自 `panels.rs` 纯位移迁出（无语义改动）。单独成模块的理由：`Shared` 是三方的
//! 共用状态——面板层（`SidebarPanel` / `EditorPanel` / `RightSidebarPanel`）、
//! 组件层（`crate::components::*`）与宿主（`crate::view::WorkbenchView`）——
//! 放在面板实现文件里时，任何一处面板改动都会牵动组件层与宿主的编译与 review。
//!
//! 该模块不承载渲染逻辑；字段的写入 / 消费口径见各字段注释。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use insight::{InsightTarget, InsightView, InsightWorkspacePanel};
use mock::mock_view::{DetailTarget, MockDetailView, MockPanel, SchemaRequest};
use scratchpad::ScratchpadStore;

use analytics_resource::dialogs::index_repair::RepairDialogState;
use analytics_resource::dialogs::tag::TagDialogState;
use analytics_resource::dialogs::trash::TrashDialogState;
use analytics_resource::dialogs::version::VersionDialogState;
use analytics_resource::resource_view::ResourcesPanel;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable as _};
use gpui_kit::*;

use database::model::PropertyRequest;

use crate::view::{ConnectionItem, LeftPanel, RightPanel, SidebarMode};
use connection_dialog::ManagerKind;
use connection_dialog::host::ConnectionDialogHost;
use scratchpad::{ScratchpadDiffView, ScratchpadFileInfoView, ScratchpadSearchView};
// 属性面板（中央 Dock 独立 tab）：Shared 只持弱句柄与打开回调。
use super::property_panel::PropertyHostPanel;
// 统计看板标签页（中央 Dock 独立 tab，只读概览四卡）：同上持弱句柄。
use super::dashboard::DashboardPanel;
// 搜索结果标签页（中央 Dock 独立 tab，VSCode「搜索: query」形态）：同上持弱句柄。
use super::search_results::SearchResultsHostPanel;
// P0：元数据搜索标签页（同一形态，搜的是**连接级元数据缓存**，不是草稿箱内容）。
use super::metadata_search::{MetadataSearchHostPanel, MetadataSearchView};
// 纯数据类型已下沉到 shell（导航视图下沉后需与 `database` 共用同一份定义），此处重导保持旧路径。
pub use workbench_shell::model::QueryRequest;
/// 连接对话框「项目栏」动作项 → 宿主消费分支的动作请求（#9）。
///
/// 生产方是 `connection_dialog::handle_project_confirm`（置位两个标记之一），
/// 消费方是 `WorkbenchView::render`——`Shared::take_project_action_request` 把
/// “标记 → 动作”的决策与“只消费一次”的语义收在一处，可直接单测（无需窗口）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectActionRequest {
    /// 「＋ 新增项目」：走未保存拦截后直接打开新建项目对话框。
    CreateProject,
    /// 「打开现有目录…」：打开目录选择对话框。
    OpenFolder,
}

/// 编辑区对外命令端口（装配期由 `WorkbenchView::init_workspace` 注入）。
///
/// 导航 / 草稿箱不再直写 `Shared` 的请求字段，改调这里的方法：方法内部**立即**
/// 让编辑区完成动作（打开对话框等），不再等到编辑区渲染时 `take()`——
/// 副作用因此从 render 路径回到事件路径（`gpui-kit-dev` skill「状态与副作用」）。
#[derive(Clone)]
pub struct EditorBridge {
    /// 打开「编辑数据源连接」对话框。
    pub edit_connection: Rc<dyn Fn(String, &mut Window, &mut App)>,
    /// 打开「新建数据源连接」对话框。
    pub new_connection: Rc<dyn Fn(&mut Window, &mut App)>,
}

/// 「在编辑器中打开」请求：路径 + 只读位 + 可选跳转目标。
///
/// 只读**由发起方判定**：草稿箱的草稿可写，M6 的存档本体只能看——编辑器两者都不认识。
///
/// 只有**一个维度**（编辑器只读 = 不可输入）。旧 crate 的 `ReadOnly` 还带「连接只读」
/// （可输入、可跑 SELECT、写语句被拦），但那个维度工作台从来没消费过：项目级只读走
/// `project_ui.read_only`（引擎/执行入口的护栏），与"这份文档能不能改"是两件事。
/// 新栈 `EditorBody::read_only` 也只收一个 bool，这里跟着收敛，不再为一个没人读的维度
/// 保留结构体。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenInEditorRequest {
    pub path: std::path::PathBuf,
    /// 编辑器只读（不可输入）
    pub read_only: bool,
    /// 打开后跳转（M5 搜索命中跳行）；`None` = 只打开。
    pub reveal: Option<RevealTarget>,
}

/// 中央编辑器的跳转目标：1 基行号 + 行内命中字节区间（`span` 有值时选中命中文本）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevealTarget {
    pub line: u32,
    pub span: Option<(usize, usize)>,
}

/// 草稿箱对外命令端口（装配期由 `WorkbenchView::init_workspace` 注入）。
///
/// 编辑区的「全部替换」需要草稿箱的轮询印在跑：原先靠 `Shared` 布尔标记 +
/// 侧栏渲染时 `take`（副作用落在 render），现改为事件路径直接调端口。
#[derive(Clone)]
pub struct ScratchpadBridge {
    /// 确保草稿箱轮询在跑（结果回填由侧栏渲染消费）。
    pub ensure_pump: Rc<dyn Fn(&mut App)>,
}

/// 资产库刷新端口（M6，装配期由 `WorkbenchView::init_workspace` 注入）。
///
/// “入队 + 轮询”两件事都在侧栏面板手里（`SidebarPanel::request_resources_refresh`），
/// 而发起动作的地方可能在右栏「存档详情」或对话框回调里——那里只有 `Shared`。
/// 与 `ScratchpadBridge` 同例：面板之间不互订，端口只此一份。
#[derive(Clone)]
pub struct ResourcesBridge {
    /// 刷新资产库列表（入队 + 确保轮询印在跑）。
    pub refresh: Rc<dyn Fn(&mut App)>,
}

/// M6：版本历史对话框的一次会话（数据源 id + 可更新的对话框状态）。
///
/// 动作完成后 worker 会再取一次版本，回填时用 `state.set_rows` 换掉行——
/// 所以还原完**不必关窗重开**（这就是把对话框状态放在 crate 数据结构里的原因）。
pub struct VersionDialogSession {
    pub resource_id: String,
    pub state: VersionDialogState,
    /// 数据来自全局实例：动作栏按只读收敛。
    pub global: bool,
}

/// M6：版本历史对话框的流转状态（待开 → 已开 → 关闭）。
///
/// 两段时间两处消费：取数回来时无会话 → 置 `pending`（侧栏 render 开窗）；
/// 已有会话 → 直接 `set_rows` 更新已开的窗。
#[derive(Default)]
pub struct VersionDialogFlow {
    /// 待开的数据（取数回来时置位，侧栏 render 消费开窗）。
    pub pending: Option<crate::services::resource_jobs::VersionRows>,
    /// 已开的会话（`None` = 没开；关窗时清掉）。
    pub session: Option<VersionDialogSession>,
}

/// M6：版本 diff 对比对话框的流转（取数 → 开窗）。
///
/// diff 是**一次性只读查看**（无行刷新、无动作回执），所以只有"待开"，没有会话复用——
/// 版本对话框选不同版本可以多次触发对比，每次都是一个新的待开数据，开窗即清。
#[derive(Default)]
pub struct VersionDiffDialogFlow {
    /// 待开的数据（取数回来时置位，侧栏 render 消费开窗）。
    pub pending: Option<crate::services::resource_jobs::VersionDiffRows>,
}

/// M6：索引修复对话框的一次会话（行集合可被宿主换掉，与版本历史同一形态）。
pub struct RepairDialogSession {
    pub state: RepairDialogState,
}

/// M6：索引修复对话框的流转状态（待开 → 已开 → 关闭）。
///
/// 不分资源：整个项目只有一份索引，所以会话不带 id（版本历史那种“同一个存档才复用”
/// 的判断在这里不存在）。
#[derive(Default)]
pub struct RepairDialogFlow {
    /// 待开的扫描结果（取数回来时置位，侧栏 render 消费开窗）。
    pub pending: Option<crate::services::resource_jobs::IndexScanRows>,
    /// 已开的会话（`None` = 没开；关窗时清掉）。
    pub session: Option<RepairDialogSession>,
}

/// M6：回收站对话框的一次会话（行集合可被宿主换掉，与索引修复同一形态）。
pub struct TrashDialogSession {
    pub state: TrashDialogState,
}

/// M6：回收站对话框的流转状态（待开 → 已开 → 关闭）。
///
/// 回收站是整个项目一个，不存在“打开的是谁的”那层判断（与索引修复同理）。
#[derive(Default)]
pub struct TrashDialogFlow {
    /// 待开的取数结果（取数回来时置位，侧栏 render 消费开窗）。
    pub pending: Option<analytics_resource::dialogs::trash::TrashDialogSeed>,
    /// 已开的会话（`None` = 没开；关窗时清掉）。
    pub session: Option<TrashDialogSession>,
}

/// M6：标签对话框的一次会话（行 = 全部标签 + 这批目标的已挂情况；可被动作后重取换掉）。
///
/// 带 `targets`：对话框是“针对这**一批**存档”的（单选一元、多选 N 元），换一批要重开。
pub struct TagDialogSession {
    pub targets: Vec<analytics_resource::model::TagTarget>,
    pub state: TagDialogState,
}

/// M6：标签对话框的流转状态（待开 → 已开 → 关闭）。
#[derive(Default)]
pub struct TagDialogFlow {
    /// 待开的取数结果（取数回来时置位，侧栏 render 消费开窗）。
    pub pending: Option<crate::services::resource_jobs::TagRows>,
    /// 已开的会话（`None` = 没开；关窗时清掉）。
    pub session: Option<TagDialogSession>,
}

/// M6：同名冲突对话框的一次会话（§13.3 / §13.6：覆盖 / 改名 / 取消；凭据随会话带回填关窗核对）。
pub struct ConflictDialogSession {
    pub context: crate::services::resource_jobs::ConflictContext,
}

/// M6：同名冲突对话框的流转状态（冲突回执 → 置 `pending` → 侧栏 render 消费开窗）。
///
/// 与其余对话框同一形态：轮询任务里没有 `Window`，回执先落 `pending`，下一帧在
/// `ensure_conflict_dialog` 里开窗；覆盖 / 改名重入队由对话框回调触发。
#[derive(Default)]
pub struct ConflictDialogFlow {
    /// 待开的冲突凭据（工作线程回传；含原始升级请求 / 全局资源名与目标名，以及撞在哪一层）。
    pub pending: Option<ConflictRecovery>,
    /// 已开的会话（`None` = 没开；关窗时清掉）。
    pub session: Option<ConflictDialogSession>,
}

/// 待开的冲突回执：重试凭据 + 撞在哪一层（`field` 决定对话框里那句"撞在登记表 / 数据表 / 本体文件"）。
#[derive(Clone)]
pub struct ConflictRecovery {
    pub context: crate::services::resource_jobs::ConflictContext,
    pub field: analytics_resource::global::ConflictField,
}

/// 发布基准过期的一次待开会话（父资产 / 发布者 base / 全局 head）。
#[derive(Clone)]
pub struct StalePublishRecovery {
    pub request: analytics_resource::global::PromoteRequest,
    pub base: Option<i32>,
    pub head: i32,
}

/// 发布基准过期对话框的流转状态：与冲突框同形态，pending 在下一帧 render 消费。
#[derive(Default)]
pub struct StalePublishDialogFlow {
    pub pending: Option<StalePublishRecovery>,
}

/// 把一段 SQL 追加到草稿末尾（空草稿直接落片段）。
///
/// 原先在 `nav.rs`（`nav_draft_append`），现在由导航菜单、拖拽与宿主打开查询共用，
/// 因此上提到 `Shared` 同层：**拼接规则只有一处**。
pub fn append_sql(current: &str, snippet: &str) -> String {
    if current.trim().is_empty() {
        snippet.to_string()
    } else {
        format!("{}\n{}", current.trim_end(), snippet)
    }
}

/// 搜索选项开关的内容形态（`Aa` 图标 / `ab`、`.*` 文本）。
#[derive(Clone)]
pub enum SearchOptionKind {
    /// 文本型开关（`ab` / `.*`）。
    Text(&'static str),
    /// 图标型开关（`Aa` 大小写）。
    Icon(IconName),
}

/// 搜索选项开关（Aa / ab / .*）：语义 `Button`（ghost + toggled + tooltip），键盘可达。
///
/// 侧栏元数据搜索（`metadata_search.rs`）与中央「搜索: query」标签页（`search_results.rs`）
/// 此前各手搓一份（自绘 div + cursor_pointer，无键盘可达）；2026-10-15 抽到一处共用，
/// 改样式 / 形态只改这里。选中底走 `toggled` 主题色，与导航「搜索选项」观感一致。
pub fn search_option_button(
    id: impl Into<ElementId>,
    selected: bool,
    tip: &'static str,
    kind: SearchOptionKind,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let mut btn = Button::new(id)
        .ghost()
        .toggled(selected)
        .xsmall()
        .tooltip(tip);
    btn = match kind {
        SearchOptionKind::Text(label) => btn.label(label),
        SearchOptionKind::Icon(icon) => btn.icon(icon),
    };
    btn.on_click(on_click)
}

/// 数据对象工作集的「按文档」账本（见 `services::working_set`）。
///
/// 为什么要一个结构而不是三个字段：活动文档 / 版本号 / 各文档那一份，是**同一件事的三面**，
/// 分开存就得靠调用方自己保证「改了 current 一定也 bump epoch」；装在一起少一类错。
#[derive(Default)]
pub struct WorkingSet {
    /// 当前活动文档的 key（宿主泵写入；`None` = 没有活动文档）
    pub current: Option<String>,
    /// 切文档的版本号：面板比对后把自己那份换掉（与 `data_objects_epoch` 同一手法）
    pub epoch: u64,
    /// 各文档的工作集（key = 文档 key，值 = `Object::key` 列表）。
    /// 活动那一份的权威副本仍在 `data_object_picked`（面板读它，省一层间接）
    pub by_document: std::collections::BTreeMap<String, Vec<String>>,
}

/// 状态栏「引擎扩展」chip 的只读摘要。
///
/// `Copy` 且不含任何实体/路径：它只是给 render 看的一行数字。取数（`inventory()` 要开
/// 内存连接 + 扫磁盘）一律在后台跑，render 里禁 I/O —— 这是状态栏 chip 的既有约束。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EngineExtensionSummary {
    /// 能力总数（`ExtensionAbility::ALL`）。文案 `扩展 {ready}/{abilities}` 的分母用它，
    /// 而不是"本机登记了几个扩展"——后者会因为手工塞文件而对不上能力表。
    pub abilities: usize,
    /// 已就绪：装着、文件在、内核对得上、已登记
    pub ready: usize,
    /// 有偏差的项数（文件缺失 / 内核不匹配 / 未登记）
    pub drift: usize,
    /// 是否取到过（`false` = 还没跑或跑失败 → chip 显示 `扩展 ?`）
    pub probed: bool,
}

/// 摘要的取数状态：`summary` 是只读快照，`requested` 保证首帧只触发一次后台取数。
#[derive(Default)]
pub struct EngineExtensionProbe {
    summary: Cell<EngineExtensionSummary>,
    requested: Cell<bool>,
}

/// 面板与工作台共享的状态。
#[derive(Clone)]
pub struct Shared {
    pub active_left: Rc<Cell<LeftPanel>>,
    pub active_right: Rc<Cell<RightPanel>>,
    /// 左右边栏三模式（展开 / 收起 / 完全隐藏），互不影响。
    pub left_mode: Rc<Cell<SidebarMode>>,
    pub right_mode: Rc<Cell<SidebarMode>>,
    /// 真面板化：左右 dock 已打开过的模块（tab 条只显示点过的模块）。
    /// 活动栏点击登记；`apply_*_mode` 建 dock 时按它挂 tab；dock 移除不重置
    /// （Hidden → Expanded 恢复同样的 tab 集）。
    pub left_open_panels: Rc<RefCell<Vec<LeftPanel>>>,
    pub right_open_panels: Rc<RefCell<Vec<RightPanel>>>,
    /// 完全隐藏前的模式快照：状态栏独立开关恢复时还原，避免丢失隐藏前状态。
    pub left_mode_before_hidden: Rc<Cell<SidebarMode>>,
    pub right_mode_before_hidden: Rc<Cell<SidebarMode>>,
    /// Quick Open 弹层开关（Ctrl+P / 标题栏搜索条）。
    pub quick_open: Rc<Cell<bool>>,
    /// 布局锁定（防止意外拖拽调整面板大小/位置）。
    pub layout_locked: Rc<Cell<bool>>,
    /// 上次同步的左侧侧边栏宽度（用于检测设置页面的值是否发生变化）。
    pub prev_left_sidebar_width: Rc<Cell<f32>>,
    /// 上次同步的右侧侧边栏宽度（用于检测设置页面的值是否发生变化）。
    pub prev_right_sidebar_width: Rc<Cell<f32>>,
    pub selected: Rc<Cell<Option<usize>>>,
    pub connections: Rc<RefCell<Vec<ConnectionItem>>>,
    /// 数据对象清单缓存（右侧「数据对象」面板与右侧栏共用一次取数结果）。
    ///
    /// 由事件路径刷新（面板打开 / 用户点刷新），渲染只读——`collect` 里有读盘与
    /// 查库，放进 render 就会每帧 I/O（gpui-kit-dev 明令禁止）。
    pub data_objects: Rc<RefCell<Vec<crate::components::data_objects::Object>>>,

    /// 资产行（面板刷新时一并取：`Objects` 里只有名字与版本，「分析已选」还要本体路径）
    pub data_object_assets: Rc<RefCell<Vec<crate::components::data_objects::AssetRow>>>,
    /// 数据对象工作集：已挑进本次分析的对象的身份（`Object::key`）。
    ///
    /// 存 key 而不是行号：清单会随刷新重排，行号一做增删就错位（同 `ElementId` 业务键的道理）。
    pub data_object_picked: Rc<RefCell<Vec<String>>>,
    /// 工作集的「按文档」账本：活动文档是谁、切了几版、每份文档各勾了什么。
    /// 由宿主泵更新 `current` / `epoch`，面板据此换掉自己那一份并落盘（见 `services::working_set`）。
    pub working_set: Rc<RefCell<WorkingSet>>,
    /// 数据对象清单的**版本号**：任何让清单过期的动作都递增一次（连接连上 / 断开、
    /// 查询产出结果集、加源、切项目、资产增删），面板在 render 里比对后 `defer_in` 重取。
    ///
    /// 为什么用单调计数而不是让面板订阅各个来源：来源太散（引擎侧的结果集、编辑器侧的
    /// 落库、资产面板的快照推送各有自己的回调），一个计数是它们唯一共同的最小接口。
    pub data_objects_epoch: Rc<Cell<u64>>,
    pub notice: Rc<RefCell<Option<String>>>,
    /// 导航元数据缓存失效戳：宿主 / 项目宿主 / Mock 宿主只递增（`invalidate_nav_cache`），
    /// 缓存数据本身由 `EditorPanel` 自持——外部不再直接读写别家的缓存。
    pub nav_cache_epoch: Rc<Cell<u64>>,
    /// 导航面板实体弱引用（S3-①b 弹框确定后重载该连接树用；`SidebarPanel::new`
    /// 装配完成后写入，弹框打开前保证非空）。
    pub nav_panel: Rc<RefCell<Option<gpui::WeakEntity<database::nav_view::NavView>>>>,
    /// 编辑区命令端口（`None` = 装配未完成，调用方需容忍空端口）。
    pub editor_bridge: Rc<RefCell<Option<EditorBridge>>>,
    /// 编辑器接缝（M5-3b 插座）：由 `rds-app` 在装配期放入实现，工作台只认
    /// `crate::editor_seam::EditorGateway`，不 import 任何 editor crate。
    /// `None` = 未装配（中央内容区显示空态，动作静默丢弃）。
    pub editor_gateway: crate::editor_seam::GatewaySlot,
    /// 文档命令口（宿主类文档命令的落地处）：工作台在装配期放入（要 `cx.entity()`），
    /// `rds-app` 的编辑器命令出口按标签取用。`None` = 未装配（这类命令静默丢弃）。
    pub doc_command_slot: crate::editor_seam::DocCommandSlot,
    /// 结果区导出选路径口（系统文件对话框归工作台）：工作台装配期放入，
    /// `rds-app` 结果区按需取用；`None` = 未装配（导出按钮照旧可见，但会如实说“未装配”）。
    pub export_path_slot: crate::editor_seam::ExportPathSlot,
    /// 结果区导出选目录口（分区 / 多文件导出用；同样是系统对话框，归工作台）：
    /// 工作台装配期放入，`rds-app` 结果区按需取用；`None` = 未装配（目录形态导出会如实说“未装配”）。
    pub export_dir_slot: crate::editor_seam::ExportDirSlot,
    /// 结果区导航定位口（引用页「打开目标对象」）：工作台装配期放入，
    /// `rds-app` 结果区按需取用；`None` = 未装配（按钮会如实说“未接入导航定位”）。
    pub reveal_object_slot: crate::editor_seam::RevealObjectSlot,
    /// 文档元数据检查器（属性面板扩组的读取器）：由 `rds-app` 装配期放入，
    /// 工作台只当"路径 → 分组"的一段读取器；`None` = 未装配（属性面板只画文件系统那几行）。
    pub doc_meta: crate::editor_seam::MetaInspectorSlot,
    /// 历史面板挂载闭包（M7 F-8b）：面板实体归 `rds-app`（只有它认识 `editor_ui`），
    /// 工作台只摆位；`None` = 未装配（右栏历史 tab 显示空态）。
    pub history_panel: crate::editor_seam::HistoryPanelSlot,
    /// 结果集样式重应用口（M7 F-1）：设置页改结果集偏好后，由工作台的
    /// `on_settings_changed` 调它，让已上屏的结果面板立刻换样式。由 `rds-app`
    /// 装配期放入（只有它持有结果区宿主）；`None` = 未装配（改设置要重开文档才生效）。
    pub result_style_slot: crate::editor_seam::ResultStyleSlot,
    /// 编辑器书签 gutter 两档（悬停说明 / 常显书签列）的重应用口：设置页改这两项后
    /// 由 `on_settings_changed` 调它，让已打开的文档立刻换档；由 `rds-app` 装配期放入。
    /// `None` = 未装配（改动照旧落盘，重开文档生效）。
    pub bookmark_options_slot: crate::editor_seam::BookmarkOptionsSlot,
    /// 连接对话框的项目下拉选中「＋ 新增项目」→ 宿主打开项目新建入口（由 `WorkbenchView` 消费）。
    pub project_new_request: Rc<Cell<bool>>,
    /// 连接对话框的项目下拉选中「打开现有目录…」→ 宿主打开目录选择（由 `WorkbenchView` 消费）。
    pub project_open_request: Rc<Cell<bool>>,
    /// P0：当前项目会话（草稿箱根 / 项目作用域连接 / 标题栏项目名共用）。
    pub project: Rc<RefCell<Option<project::ui::OpenProject>>>,
    /// M5：草稿箱内容搜索结果（侧栏发起，结果落中央编辑区）。
    /// 草稿箱命令端口（`None` = 装配未完成，调用方需容忍空端口）。
    pub scratchpad_bridge: Rc<RefCell<Option<ScratchpadBridge>>>,
    /// M5：草稿箱文件属性弹窗载荷（右键 → 属性；`None` = 关闭）。
    ///
    /// 信息就几行，不走中央编辑区面板，挂宿主 overlay 弹窗（用户点名 2026-10-10）。
    pub scratchpad_file_info: Rc<RefCell<Option<ScratchpadFileInfoView>>>,
    /// M5 草稿箱冲突 Diff 载荷（`None` = 关闭）。状态归 Shared（与
    /// `scratchpad_file_info` 同型）；展示出口暂留中央编辑区面板读取，后续随形态
    /// 选择挂宿主层。
    pub scratchpad_diff: Rc<RefCell<Option<ScratchpadDiffView>>>,
    /// M6：详情「版本时间线」里选中的那一版（资产 id, 版本号）。
    ///
    /// 这是**窗口级 UI 状态**：详情是只读快照，选中“我在看哪一版”不该进快照（那会让
    /// 每次点节点都重建整份快照）。按资产 id 配对：换了选中资产，旧选中自动失效
    /// （渲染侧发现 id 对不上就当没选，兜底当前版本）。
    pub detail_version: Rc<RefCell<Option<(String, i32)>>>,
    /// M5：请求在中央编辑器中打开某个文件（草稿箱双击 / Enter 置位，宿主 render 消费）。
    ///
    /// 只传**绝对路径 + 只读维度**：编辑器无根、也不认识 `resources/` 的归属，
    /// “这条路径能不能改”由发起方说（M6 的存档本体 = 编辑器只读）。
    /// 字段已收为私有：外部只能走 `request_open_in_editor` / `take_open_in_editor`。
    open_file_request: Rc<RefCell<Option<OpenInEditorRequest>>>,
    /// M4：请求在导航树中**定位一个对象**（Quick Open 的元数据命中行发起，导航面板 render 消费）。
    ///
    /// 只传统一引用：展开链路（连接 → catalog → schema → 文件夹）是导航面板自己的事。
    /// 与 `open_file_request` 同一口径（字段私有，走 `request_reveal` / `take_reveal`）。
    reveal_request: Rc<RefCell<Option<engine::ObjectRef>>>,
    /// B11：请求在中央编辑器里打开一条查询（导航「在 SQL 编辑器中打开 / 查看数据 / 生成 SQL」
    /// 与拖拽都入这里，宿主 render 消费）。字段同样私有，走 `request_query` / `take_query_request`。
    query_request: Rc<RefCell<Option<QueryRequest>>>,
    /// 「打开 SQL 控制台」请求（连接行右键菜单发起，宿主 render 消费）。
    ///
    /// 为什么不复用 `query_request`：查询请求带 SQL 文本、语义是"在编辑器里打开这一段"，
    /// 而控制台是"给这条连接开一个用完即弃的空白文档"——两者落点不同（后者要 `open_console`
    /// 记旁表），混一条通道就得在消费点猜意图。同口径：字段私有，走
    /// `request_console` / `take_console_request`。
    console_request: Rc<RefCell<Option<String>>>,
    /// M1 项目管理 UI 状态（选择器 / 菜单 / 对话框 / 设置 / 项目锁）。
    pub project_ui: Rc<RefCell<project::ui::ProjectUiState>>,
    /// M7：Mock 面板实体句柄（弱引用；用于导航右键定向导入源库结构）。
    ///
    /// 面板自带状态与对话框（`mock::mock_view::MockPanel`），工作台只持句柄。
    pub mock_panel: Rc<RefCell<Option<WeakEntity<MockPanel>>>>,
    /// M7：中央详情 tab 实体句柄（弱引用）：**一个目标一个 tab**，键 = `DetailTarget::key()`
    /// （草稿 `draft`，结果表 `table:{表名}`）；已关闭则为死弱引用，下次打开重建。
    pub mock_details: Rc<RefCell<HashMap<String, WeakEntity<MockDetailView>>>>,
    /// M7：切项目清理没能立刻做掉（内存库连接被不可取消的出口任务占着）时置位，
    /// 等任务收尾那一拍重试（见 `mock_host::take_job_done`）。
    pub pending_temp_cleanup: Rc<Cell<bool>>,
    /// M8：洞察面板实体句柄（弱引用；右键入口与 Quick Open 用）。
    ///
    /// 面板自带状态与视图（`insight::InsightView`），工作台只持句柄 + 订阅它的取数请求。
    pub insight_panel: Rc<RefCell<Option<WeakEntity<InsightView>>>>,
    /// M8：洞察**中间工作页**面板实体句柄（弱引用；D63 中央洞察 tab）。
    ///
    /// 与右栏 `insight_panel` 同例：面板自带状态与视图（`insight::InsightWorkspacePanel`
    /// 内部持一个 `InsightView` 完整画像宿主），宿主只持句柄 + 订阅它的取数请求。
    pub insight_workspace_panel: Rc<RefCell<Option<WeakEntity<InsightWorkspacePanel>>>>,
    /// M8：等待在中间打开的洞察目标（D65 入口语义）。
    ///
    /// 四个洞察入口（导航树 / 结果列表 / SQL 编辑器等）大多在**无 window 的事件路径**
    /// （`cx: &mut App`），而中央 Dock tab 的创建 / 激活需要 window——所以入口只把
    /// 目标登记在这里并 `notify_host`，宿主 `render`（权威同步点）检测到后
    /// `cx.defer_in` 建 / 激活面板并消费。右栏摘要版的目标仍在入口里**同步设置**
    /// （双栏单源，D65）。
    pub pending_insight_target: Rc<RefCell<Option<InsightTarget>>>,
    /// T18：等待切到中间页对比形态的请求（右栏集合「对比」发出）。
    ///
    /// 与 `pending_insight_target` 同款机制：右栏事件路径拿不到 window，
    /// 只登记 key + `notify_host`，宿主 render 检测后 `cx.defer_in` 激活中央 tab。
    pub pending_insight_compare: Rc<RefCell<Option<String>>>,
    /// M6：资产库面板实体句柄（弱引用；右侧「存档详情」取它的选中项）。
    ///
    /// 与 `mock_panel` / `insight_panel` 同例：面板自带状态与视图
    /// （`analytics_resource::resource_view::ResourcesPanel`），宿主只持句柄。
    pub resources_panel: Rc<RefCell<Option<WeakEntity<ResourcesPanel>>>>,
    /// 侧栏面板实体弱引用（数据对象面板要借它开资产版本历史：版本对话框的取数与
    /// 轮询泵都在侧栏面板手里，面板自己不越权）。
    pub sidebar_panel: Rc<RefCell<Option<WeakEntity<super::SidebarPanel>>>>,
    /// M6：资产库刷新端口（动作完成后由任意宿主侧位置触发刷新）。
    pub resources_bridge: Rc<RefCell<Option<ResourcesBridge>>>,
    /// M6：版本历史对话框的流转（取数 → 开窗 → 动作后刷新行；见 `VersionDialogFlow`）。
    pub version_dialog: Rc<RefCell<VersionDialogFlow>>,
    /// M6：版本 diff 对比对话框的流转（取数 → 开窗；见 `VersionDiffDialogFlow`）。
    pub version_diff_dialog: Rc<RefCell<VersionDiffDialogFlow>>,
    /// M6：索引修复对话框的流转（扫描 → 开窗 → 修复后重扫换行；见 `RepairDialogFlow`）。
    pub repair_dialog: Rc<RefCell<RepairDialogFlow>>,
    /// M6：回收站对话框的流转（取数 → 开窗 → 动作后重取换行；见 `TrashDialogFlow`）。
    pub trash_dialog: Rc<RefCell<TrashDialogFlow>>,
    /// M6：标签对话框的流转（取数 → 开窗 → 动作后重取换行；见 `TagDialogFlow`）。
    pub tag_dialog: Rc<RefCell<TagDialogFlow>>,
    /// M6：同名冲突对话框的流转（升级 / 分发回执 → 开窗 → 覆盖 / 改名重入队；见 `ConflictDialogFlow`）。
    pub conflict_dialog: Rc<RefCell<ConflictDialogFlow>>,
    /// 发布基准过期（只能分叉 / 取消）的待开凭据。
    pub stale_publish_dialog: Rc<RefCell<StalePublishDialogFlow>>,
    /// M6 B2：reference 快照失效槽位（按 `resource_id` 记录；打开时懒校验发现源内容与
    /// 登记指纹不一致才写入；接受当前内容成功 / 切换项目后清除。不进索引状态统计）。
    pub reference_stale: Rc<RefCell<std::collections::HashSet<String>>>,
    /// M7：打开某个 Mock 详情 tab 的宿主命令（面板「查看详情」与结果表清单调用；需要窗口，照 `editor_clear` 口径）。
    pub open_mock_detail: Rc<RefCell<Option<Rc<dyn Fn(DetailTarget, &mut Window, &mut App)>>>>,
    /// 驱动 id → 类型 / 显示名（徽标、hover 卡与属性面板共用；随组织数据一次性加载）。
    pub driver_catalog: Rc<RefCell<HashMap<String, engine::persistence::DriverMeta>>>,
    /// 属性面板（中央 Dock 独立 tab，单实例）：实体弱句柄（已关闭则为死弱引用，下次打开重建）。
    pub property_panel: Rc<RefCell<Option<WeakEntity<PropertyHostPanel>>>>,
    /// 打开 / 聚焦属性 tab 的宿主命令（`show_properties` 调用；需要窗口——面板创建要加进中央 Dock）。
    pub open_property: Rc<RefCell<Option<Rc<dyn Fn(PropertyRequest, &mut Window, &mut App)>>>>,
    /// 打开 / 聚焦「插件管理」中央 tab 的宿主命令（左 Dock 插件面板「管理」按钮调用）。
    ///
    /// 与 `open_property` 同形：面板创建 / `add_panel_view` 需要 `Window`，
    /// 因此走宿主回调；管理页实体由 `WorkbenchView` 持有，关 tab 后可再次挂回。
    pub open_plugin_manager: Rc<RefCell<Option<Rc<dyn Fn(&mut Window, &mut App)>>>>,
    /// 打开 / 聚焦「插件管理」页**并展开其中的「引擎扩展」区**的宿主命令。
    ///
    /// 与 `open_plugin_manager` 分开而不是加参数：那个负责「把 tab 呈出来」，
    /// 展开动作要落在面板实体上（`PluginManagerPanel::expand_extensions`），
    /// 只有宿主知道两边怎么串（先 present，再 expand）。调用方是分析引擎浮层页脚。
    pub open_engine_extensions: Rc<RefCell<Option<Rc<dyn Fn(&mut Window, &mut App)>>>>,
    /// 把「引擎扩展」浮层装配到调用方给的按钮上（`engine_extensions` 的弹出形态）。
    ///
    /// 为什么是宿主命令而不是面板自己建：浮层内容要订阅 `PluginManagerPanel` 实体，
    /// 而实体只有宿主持有；状态栏只知道自己按了哪个按钮，不该去摸面板。
    /// 返回 `None` 时调用方把按钮原样渲染（可见但点不开），不静默吞掉按钮。
    /// 宿主命令：把「引擎扩展」浮层挂到触发按钮上。
    ///
    /// 参数顺序 = (触发按钮, 打开时的回调, window, cx)。第二个参数由宿主透传给
    /// 浮层的 `on_open_change`，用来做"打开后才允许"的事（重取 chip 摘要、展开插件页区块）。
    pub engine_extensions_popover:
        Rc<RefCell<Option<Rc<dyn Fn(Button, Rc<dyn Fn(&mut App)>, &mut Window, &mut App) -> AnyElement>>>>,
    /// 状态栏「引擎扩展」chip 的只读摘要 + 首帧取数标志（`engine_extensions` 由后台任务写）。
    pub engine_extensions: Rc<EngineExtensionProbe>,
    /// 打开 / 聚焦「配置中心」中央 tab 并切到指定域的宿主命令（连接对话框三处「管理」调用）。
    ///
    /// 带域参数：页是单实例，已经在别的域时只需切域 + 聚焦，不能重建上下文。
    pub open_config_center: Rc<RefCell<Option<Rc<dyn Fn(ManagerKind, &mut Window, &mut App)>>>>,
    /// 打开 / 聚焦「配置中心」并定位到某条档案（连接对话框「编辑此档案」深链）。
    ///
    /// 与 `open_config_center` 拆成两路：定位要带档案名，而「管理」按钮只需要落域。
    pub open_config_center_at:
        Rc<RefCell<Option<Rc<dyn Fn(ManagerKind, String, &mut Window, &mut App)>>>>,
    /// 搜索结果标签页（「搜索: query」，中央 Dock 独立 tab，2026-10-10 VSCode 对齐）：
    /// 全局数据源——`ScratchpadHost::show_search_results` 写这里，标签页每帧从这里读。
    pub scratchpad_search: Rc<RefCell<Option<ScratchpadSearchView>>>,
    /// 搜索结果标签页实体弱句柄（已关闭则为死弱引用，下次有结果时重建）。
    pub search_results_panel: Rc<RefCell<Option<WeakEntity<SearchResultsHostPanel>>>>,
    /// 统计看板标签页实体弱句柄（单例；已关闭则为死弱引用，点状态栏 chip 时重建）。
    pub dashboard_panel: Rc<RefCell<Option<WeakEntity<DashboardPanel>>>>,
    /// 状态栏 chip 唤起看板的请求标志（render 检测到后 `defer_in` 建 / 聚焦；取出即清空）。
    pub open_dashboard_request: Rc<Cell<bool>>,
    /// 「搜索」标签页被 tab ✕ 关闭（2026-10-10 用户拍板语义：关标签**保留结果**）。
    /// `true` = 用户已关闭标签页 → `WorkbenchView::render` 不再自动重建；
    /// 新的搜索结果到达（`show_scratchpad_search(Some)`）自动置 `false`（重新搜索 → 重建并聚焦）。
    pub search_results_dismissed: Rc<RefCell<bool>>,
    /// P0：元数据搜索结果（连接级元数据缓存搜索，中央「搜索: query」tab 的全局数据源）。
    /// 面板自持后台泵，把 `nav_jobs::drain_search_results(Panel)` 的结果写到这里；
    /// 标签页每帧从这里读。`None` = 尚无结果（空态）。
    pub metadata_search: Rc<RefCell<Option<MetadataSearchView>>>,
    /// 元数据搜索标签页实体弱句柄（已关闭则为死弱引用，下次有结果时重建）。
    pub metadata_search_panel: Rc<RefCell<Option<WeakEntity<MetadataSearchHostPanel>>>>,
    /// 「元数据搜索」标签页被 tab ✕ 关闭（与 `search_results_dismissed` 同语义）。
    pub metadata_search_dismissed: Rc<RefCell<bool>>,
    /// 宿主重绘桥：连接对话框层挂在 `WorkbenchView::render` 上，而 `Root` 的
    /// notify 不会让子视图重建元素树；打开 / 关闭对话框后必须显式通知宿主重渲染。
    pub host_redraw: Rc<RefCell<Option<Rc<dyn Fn(&mut App)>>>>,
    /// 欢迎页「回家」强制显隐：标题栏 Home 入口在有项目时把欢迎页重新唤出。
    /// `visible()` 取「无项目 或 被强制唤回」；切项目后随会话路径自然失效。
    pub welcome_forced: Rc<Cell<bool>>,
}

impl Shared {
    /// 用真实连接数据初始化共享状态（连接为空时 selected=None，进入空态 UI）。
    pub fn with_connections(connections: Vec<ConnectionItem>, notice: Option<String>) -> Self {
        Self {
            active_left: Rc::new(Cell::new(LeftPanel::Database)),
            active_right: Rc::new(Cell::new(RightPanel::Insight)),
            left_open_panels: Rc::new(RefCell::new(vec![LeftPanel::Database])),
            right_open_panels: Rc::new(RefCell::new(vec![RightPanel::Insight])),
            left_mode: Rc::new(Cell::new(SidebarMode::Expanded)),
            right_mode: Rc::new(Cell::new(SidebarMode::Collapsed)),
            left_mode_before_hidden: Rc::new(Cell::new(SidebarMode::Expanded)),
            right_mode_before_hidden: Rc::new(Cell::new(SidebarMode::Expanded)),
            quick_open: Rc::new(Cell::new(false)),
            layout_locked: Rc::new(Cell::new(false)),
            prev_left_sidebar_width: Rc::new(Cell::new(0.0)),
            prev_right_sidebar_width: Rc::new(Cell::new(0.0)),
            selected: Rc::new(Cell::new(if connections.is_empty() {
                None
            } else {
                Some(0)
            })),
            connections: Rc::new(RefCell::new(connections)),
            data_objects: Rc::new(RefCell::new(Vec::new())),
            data_object_assets: Rc::new(RefCell::new(Vec::new())),
            data_object_picked: Rc::new(RefCell::new(Vec::new())),
            data_objects_epoch: Rc::new(Cell::new(0)),
            working_set: Rc::new(RefCell::new(WorkingSet::default())),
            notice: Rc::new(RefCell::new(notice)),
            nav_cache_epoch: Rc::new(Cell::new(0)),
            nav_panel: Rc::new(RefCell::new(None)),
            project_new_request: Rc::new(Cell::new(false)),
            project_open_request: Rc::new(Cell::new(false)),
            project: Rc::new(RefCell::new(None)),
            scratchpad_bridge: Rc::new(RefCell::new(None)),
            scratchpad_file_info: Rc::new(RefCell::new(None)),
            scratchpad_diff: Rc::new(RefCell::new(None)),
            detail_version: Rc::new(RefCell::new(None)),
            open_file_request: Rc::new(RefCell::new(None)),
            reveal_request: Rc::new(RefCell::new(None)),
            query_request: Rc::new(RefCell::new(None)),
            console_request: Rc::new(RefCell::new(None)),
            project_ui: Rc::new(RefCell::new(Default::default())),
            editor_bridge: Rc::new(RefCell::new(None)),
            editor_gateway: crate::editor_seam::slot(),
            doc_command_slot: crate::editor_seam::doc_slot(),
            export_path_slot: crate::editor_seam::export_path_slot(),
            export_dir_slot: crate::editor_seam::export_dir_slot(),
            reveal_object_slot: crate::editor_seam::reveal_object_slot(),
            doc_meta: crate::editor_seam::meta_slot(),
            history_panel: crate::editor_seam::history_slot(),
            result_style_slot: crate::editor_seam::result_style_slot(),
            bookmark_options_slot: crate::editor_seam::bookmark_options_slot(),
            mock_panel: Rc::new(RefCell::new(None)),
            pending_temp_cleanup: Rc::new(Cell::new(false)),
            insight_panel: Rc::new(RefCell::new(None)),
            insight_workspace_panel: Rc::new(RefCell::new(None)),
            pending_insight_target: Rc::new(RefCell::new(None)),
            pending_insight_compare: Rc::new(RefCell::new(None)),
            resources_panel: Rc::new(RefCell::new(None)),
            sidebar_panel: Rc::new(RefCell::new(None)),
            resources_bridge: Rc::new(RefCell::new(None)),
            version_dialog: Rc::new(RefCell::new(VersionDialogFlow::default())),
            version_diff_dialog: Rc::new(RefCell::new(VersionDiffDialogFlow::default())),
            repair_dialog: Rc::new(RefCell::new(RepairDialogFlow::default())),
            trash_dialog: Rc::new(RefCell::new(TrashDialogFlow::default())),
            tag_dialog: Rc::new(RefCell::new(TagDialogFlow::default())),
            conflict_dialog: Rc::new(RefCell::new(ConflictDialogFlow::default())),
            stale_publish_dialog: Rc::new(RefCell::new(StalePublishDialogFlow::default())),
            reference_stale: Rc::new(RefCell::new(std::collections::HashSet::new())),
            mock_details: Rc::new(RefCell::new(HashMap::new())),
            open_mock_detail: Rc::new(RefCell::new(None)),
            driver_catalog: Rc::new(RefCell::new(HashMap::new())),
            property_panel: Rc::new(RefCell::new(None)),
            open_property: Rc::new(RefCell::new(None)),
            open_plugin_manager: Rc::new(RefCell::new(None)),
            open_engine_extensions: Rc::new(RefCell::new(None)),
            engine_extensions_popover: Rc::new(RefCell::new(None)),
            engine_extensions: Rc::new(EngineExtensionProbe::default()),
            open_config_center: Rc::new(RefCell::new(None)),
            open_config_center_at: Rc::new(RefCell::new(None)),
            scratchpad_search: Rc::new(RefCell::new(None)),
            search_results_panel: Rc::new(RefCell::new(None)),
            dashboard_panel: Rc::new(RefCell::new(None)),
            open_dashboard_request: Rc::new(Cell::new(false)),
            search_results_dismissed: Rc::new(RefCell::new(false)),
            metadata_search: Rc::new(RefCell::new(None)),
            metadata_search_panel: Rc::new(RefCell::new(None)),
            metadata_search_dismissed: Rc::new(RefCell::new(false)),
            host_redraw: Rc::new(RefCell::new(None)),
            welcome_forced: Rc::new(Cell::new(false)),
        }
    }

    pub fn new() -> Self {
        Self::with_connections(Vec::new(), None)
    }

    /// 当前项目根（未打开项目时为 `None`）。
    ///
    /// 草稿箱的全部后台任务都要带项目根入队；导航面板与编辑区同样从这里取。
    pub fn project_root(&self) -> Option<std::path::PathBuf> {
        self.project.borrow().as_ref().map(|p| p.root.clone())
    }

    /// 构建草稿箱存储 + 运行时（未打开项目时报错）。
    ///
    /// 侧栏（草稿箱面板）与中央编辑区（内容搜索结果 / 替换）共用。
    /// 仅用于**事件路径的元数据级操作**（新建/重命名/删除入回收站/引用增删改）；
    /// 搬运字节或遍历全树的操作走 `services::scratchpad_jobs`。
    pub fn scratchpad_store(&self) -> Result<(ScratchpadStore, tokio::runtime::Runtime), String> {
        let root = self
            .project
            .borrow()
            .as_ref()
            .map(|s| s.root.clone())
            .ok_or_else(|| "未打开项目".to_string())?;
        let rt = tokio::runtime::Runtime::new().map_err(|e| format!("运行时错误: {e}"))?;
        Ok((ScratchpadStore::new(root), rt))
    }

    /// 取出（并清空）「在编辑器中打开」请求：宿主 render 每帧调用一次。
    ///
    /// 与 `take_project_action_request` 同口径：取出即清空，同一次请求不会重复打开。
    pub fn take_open_in_editor(&self) -> Option<OpenInEditorRequest> {
        self.open_file_request.borrow_mut().take()
    }

    /// 取出（并清空）「在导航树中定位」请求：导航面板 render 每帧调用一次。
    ///
    /// 取出即清空（与 `take_open_in_editor` 同口径）：同一次请求不会重复定位。
    pub fn take_reveal(&self) -> Option<engine::ObjectRef> {
        self.reveal_request.borrow_mut().take()
    }

    /// 请求在导航树中定位一个对象（Quick Open 的 `⌥↵`）。
    ///
    /// 不直接调导航面板：发起侧（浮层 / 结果行）拿不到面板实体，也不该知道它有哪种状态；
    /// 用户看到的是「左 Dock 切到数据源 + 树展开并选中目标」这一个动作。
    pub fn request_reveal(&self, object: engine::ObjectRef) {
        *self.reveal_request.borrow_mut() = Some(object);
    }

    /// 请求在中央编辑器中打开文件（草稿箱双击 / Enter / 右键「打开」）——**可写**。
    ///
    /// 生产端（Enter / 右键路径）拿不到 `Window`，消费端（宿主打开文档）必须有 `Window`，
    /// 因此保留「请求 → 宿主 render 消费」的一帧延迟；字段私有，外部只能走这一对方法。
    pub fn request_open_in_editor(&self, path: std::path::PathBuf) {
        *self.open_file_request.borrow_mut() = Some(OpenInEditorRequest {
            path,
            read_only: false,
            reveal: None,
        });
    }

    /// 请求在中央编辑器中打开文件，并在打开后跳到指定行（M5 搜索命中跳行）。
    ///
    /// 与可写版同槽：`reveal` 携带 1 基行号与行内命中区间，宿主打开文档后落光标/选区。
    pub fn request_open_in_editor_at(&self, path: std::path::PathBuf, reveal: RevealTarget) {
        *self.open_file_request.borrow_mut() = Some(OpenInEditorRequest {
            path,
            read_only: false,
            reveal: Some(reveal),
        });
    }

    /// 请求在中央编辑器中**以编辑器只读**打开（M6 的存档本体：只能看、不能改）。
    ///
    /// 与可写版只差一个只读维度，但语义上是两件事：改存档本体要先去取回（检出），
    /// 直接允许编辑就等于绕开了本体的只读守卫（模块硬约束 2）。
    pub fn request_open_in_editor_read_only(&self, path: std::path::PathBuf) {
        *self.open_file_request.borrow_mut() = Some(OpenInEditorRequest {
            path,
            read_only: true,
            reveal: None,
        });
    }

    /// 取出（并清空）项目栏的动作请求：宿主 render 每帧调用一次。
    ///
    /// - 两个标记同时置位 → 以「＋ 新增项目」优先（同一帧内的竞态，无语义歧义）；
    /// - 都未置位 → `None`（绝大多数帧，零开销）；
    /// - 取出即清空 → 同一次请求不会在后续帧重复开窗。
    pub fn take_project_action_request(&self) -> Option<ProjectActionRequest> {
        let new = self.project_new_request.replace(false);
        let open = self.project_open_request.replace(false);
        match (new, open) {
            (true, _) => Some(ProjectActionRequest::CreateProject),
            (false, true) => Some(ProjectActionRequest::OpenFolder),
            (false, false) => None,
        }
    }

    /// 导航元数据缓存失效（切换连接 / 项目 / 分析库被写入后调用）。
    ///
    /// 语义：**只声明“这些缓存不再可信”**，不关心数据在哪——缓存由 `EditorPanel`
    /// 自持并在下一次渲染时对比戳后丢弃重载。
    pub fn invalidate_nav_cache(&self) {
        self.nav_cache_epoch
            .set(self.nav_cache_epoch.get().wrapping_add(1));
    }

    /// 声明「数据对象清单过期了」：只递增版本号 + 请宿主重绘，**不碰清单内容**。
    ///
    /// 与 [`Self::invalidate_nav_cache`] 同一套路（只发信号，重取由持有缓存的一方做）。
    /// 调用点都是清单的**生产者**——连接态变化、结果集落库/物化、加源、切项目、资产增删。
    /// 不在这里顺手 refresh：面板可能没建、也可能没显示，那会让每次导航动作都白查三个库。
    pub fn mark_data_objects_dirty(&self, cx: &mut App) {
        self.data_objects_epoch
            .set(self.data_objects_epoch.get().wrapping_add(1));
        self.notify_host(cx);
    }

    /// 请求在中央编辑器里打开一条查询（导航「在 SQL 编辑器中打开 / 查看数据 / 生成 SQL」
    /// 与拖拽共用）。
    ///
    /// 生产端拿不到 `Window`（菜单回调 / 拖拽回调 / 后台回填），而开文档与写内核都要窗口，
    /// 因此这里只入队，由宿主 `render` 消费（与 `request_open_in_editor` 同一口径）。
    pub fn request_query(&self, request: QueryRequest) {
        *self.query_request.borrow_mut() = Some(request);
    }

    /// 取出（并清空）「打开查询」请求：宿主 render 每帧调用一次。
    pub fn take_query_request(&self) -> Option<QueryRequest> {
        self.query_request.borrow_mut().take()
    }

    /// 请求给一条连接开「SQL 控制台」（连接行右键菜单发起）。
    ///
    /// 与 [`Self::request_query`] 同一口径：生产端拿不到 `Window`，只入队，由宿主 render 消费。
    pub fn request_console(&self, conn_id: &str, cx: &mut App) {
        *self.console_request.borrow_mut() = Some(conn_id.to_string());
        self.notify_host(cx);
    }

    /// 取出（并清空）「打开控制台」请求：宿主 render 每帧调用一次。
    pub fn take_console_request(&self) -> Option<String> {
        self.console_request.borrow_mut().take()
    }

    /// 消费导航拖拽兜底（表 / 视图 → 中央编辑器）：与导航「查看数据 / 生成 SQL」同口径，
    /// 转成一条「打开查询」请求（[`Self::request_query`]，宿主 render 消费）；追加语义由
    /// [`append_sql`] 保证，尾随空格避免连续拖多个表时粘成一个标识符。
    ///
    /// 原 `EditorPanel::send_nav_drag` 下沉至此：面板只作为拖拽落点，请求归属与查询入口
    /// 收在 Shared 一处，旧面板瘦身时不必再搬这段逻辑。
    pub fn request_nav_drag(&self, qualified: &str, cx: &mut App) {
        let conn_id = self.selected_connection().map(|item| item.id.clone());
        self.request_query(QueryRequest {
            conn_id,
            sql: format!("{qualified} "),
            run: false,
        });
        self.notify_host(cx);
    }

    /// 递「编辑连接」请求（走 `EditorBridge`；装配未完成时静默丢弃）。
    pub fn edit_connection(&self, id: String, window: &mut Window, cx: &mut App) {
        if let Some(bridge) = self.editor_bridge.borrow().clone() {
            (*bridge.edit_connection)(id, window, cx);
        }
    }

    /// 递「新建连接」请求（同上）。
    pub fn new_connection(&self, window: &mut Window, cx: &mut App) {
        if let Some(bridge) = self.editor_bridge.borrow().clone() {
            (*bridge.new_connection)(window, cx);
        }
    }

    /// 装配期放入编辑器接缝实现（`rds-app` 调用；重复安装 = 替换）。
    pub fn install_editor_gateway(&self, gateway: Rc<dyn crate::editor_seam::EditorGateway>) {
        *self.editor_gateway.borrow_mut() = Some(gateway);
    }

    /// 取编辑器接缝实现（未装配时为 `None`，调用方须按空态处理）。
    pub fn editor_gateway(&self) -> Option<Rc<dyn crate::editor_seam::EditorGateway>> {
        crate::editor_seam::gateway(&self.editor_gateway)
    }

    /// 装配期放入文档命令口（`WorkbenchView` 在首帧装配时调用一次；重复安装 = 替换）。
    pub fn install_doc_commands(&self, port: crate::editor_seam::DocCommandPort) {
        *self.doc_command_slot.borrow_mut() = Some(port);
    }

    /// 取文档命令口（未装配时为 `None`：这类命令静默丢弃，不假装做完）。
    pub fn doc_commands(&self) -> Option<crate::editor_seam::DocCommandPort> {
        crate::editor_seam::doc_commands(&self.doc_command_slot)
    }

    /// 装配期放入结果区导出选路径口（`WorkbenchView` 在首帧装配时调用；重复安装 = 替换）。
    pub fn install_export_path(&self, port: crate::editor_seam::ExportPathPort) {
        *self.export_path_slot.borrow_mut() = Some(port);
    }

    /// 取结果区导出选路径口（未装配时为 `None`：导出如实报“未装配”，不假装写完）。
    pub fn export_path(&self) -> Option<crate::editor_seam::ExportPathPort> {
        crate::editor_seam::export_path(&self.export_path_slot)
    }

    /// 装配期放入结果区导出选目录口（分区 / 多文件导出；重复安装 = 替换）。
    pub fn install_export_dir(&self, port: crate::editor_seam::ExportDirPort) {
        *self.export_dir_slot.borrow_mut() = Some(port);
    }

    /// 取结果区导出选目录口（未装配时为 `None`：目录形态导出如实报“未装配”）。
    pub fn export_dir(&self) -> Option<crate::editor_seam::ExportDirPort> {
        crate::editor_seam::export_dir(&self.export_dir_slot)
    }

    /// 装配期放入结果区导航定位口（`WorkbenchView` 在首帧装配时调用；重复安装 = 替换）。
    pub fn install_reveal_object(&self, port: crate::editor_seam::RevealObjectPort) {
        *self.reveal_object_slot.borrow_mut() = Some(port);
    }

    /// 取结果区导航定位口（未装配时为 `None`：引用页按钮如实说“未接入导航定位”）。
    pub fn reveal_object(&self) -> Option<crate::editor_seam::RevealObjectPort> {
        crate::editor_seam::reveal_object(&self.reveal_object_slot)
    }

    /// 装配期放入结果集样式重应用口（`rds-app` 调用；重复安装 = 替换）。
    pub fn install_result_style(&self, port: crate::editor_seam::ResultStylePort) {
        *self.result_style_slot.borrow_mut() = Some(port);
    }

    /// 取结果集样式重应用口（未装配时为 `None`：设置改动照旧落盘，重开文档才生效）。
    pub fn result_style(&self) -> Option<crate::editor_seam::ResultStylePort> {
        crate::editor_seam::result_style(&self.result_style_slot)
    }

    /// 装配期放入书签两档重应用口（`rds-app` 调用；重复安装 = 替换）。
    pub fn install_bookmark_options(&self, port: crate::editor_seam::BookmarkOptionsPort) {
        *self.bookmark_options_slot.borrow_mut() = Some(port);
    }

    /// 取书签两档重应用口（未装配时为 `None`：改动照旧落盘，重开文档才生效）。
    pub fn bookmark_options(&self) -> Option<crate::editor_seam::BookmarkOptionsPort> {
        crate::editor_seam::bookmark_options(&self.bookmark_options_slot)
    }

    /// 装配期放入文档元数据检查器（`rds-app` 调用；重复安装 = 替换）。
    pub fn install_doc_meta_inspector(&self, inspector: crate::editor_seam::MetaInspector) {
        *self.doc_meta.borrow_mut() = Some(inspector);
    }

    /// 取某文件的文档级元数据分组（未装配 = 空，属性面板只画文件系统那几行）。
    ///
    /// 项目根现取现传：实现方拿它决定本机层落项目内还是应用数据根，
    /// 不持有 `Shared`（否则插座成环）。
    pub fn doc_meta_groups(
        &self,
        path: &std::path::Path,
    ) -> Vec<shared::doc_meta_view::MetaGroup> {
        let root = self.project_root();
        self.doc_meta
            .borrow()
            .as_ref()
            .map(|inspect| inspect(path, root.as_deref()))
            .unwrap_or_default()
    }

    /// 装配期放入历史面板工厂（`rds-app` 调用；重复安装 = 替换）。
    pub fn install_history_panel(&self, factory: crate::editor_seam::HistoryPanelFactory) {
        *self.history_panel.borrow_mut() = Some(factory);
    }

    /// 取历史面板工厂（未装配 = `None`，右栏 history tab 显示空态）。
    pub fn history_panel(&self) -> Option<crate::editor_seam::HistoryPanelFactory> {
        crate::editor_seam::history_panel(&self.history_panel)
    }

    /// 确保草稿箱轮询在跑（走 `ScratchpadBridge`；装配未完成时静默丢弃）。
    pub fn ensure_scratchpad_pump(&self, cx: &mut App) {
        if let Some(bridge) = self.scratchpad_bridge.borrow().clone() {
            (*bridge.ensure_pump)(cx);
        }
    }

    /// 请求一次资产库刷新（走 `ResourcesBridge`；装配未完成时静默丢弃）。
    ///
    /// “静默丢弃”是对的：端口未装配只出现在测试宿主里，而那里面板压根没挂。
    pub fn refresh_resources(&self, cx: &mut App) {
        if let Some(bridge) = self.resources_bridge.borrow().clone() {
            (*bridge.refresh)(cx);
        }
        // 资产是数据对象清单的一段（面板 refresh 时从资产面板的已载行翻译）：
        // 换版本 / 新归档 / 回滚都会走这里，所以在这里一并声明「清单过期」。
        //
        // **只递增版本号，不 notify_host**：`build_resources_panel` 在侧栏构造期
        // （`init_workspace`，即宿主 render 内）就会调到这里，此刻 `notify_host` 会
        // 重入 `WorkbenchView::update` → panic（cannot update … while already being updated）。
        // 版本号在下一帧 render 比对时生效，那一帧本来就会来。
        self.data_objects_epoch
            .set(self.data_objects_epoch.get().wrapping_add(1));
    }

    /// 投递草稿箱内容搜索结果（走 `Shared::scratchpad_search` 全局状态；`None` = 清空）。
    ///
    /// 结果展示归**中央「搜索: query」标签页**（`SearchResultsHostPanel`，2026-10-10 起
    /// 不再经 `EditorBridge`——搜索 tab 与打开的文档 tab 并列，VSCode 全局搜索形态）；
    /// `WorkbenchView::render` 检测到有结果且面板未建时 `cx.defer_in` 建面板并聚焦。
    pub fn show_scratchpad_search(&self, view: Option<ScratchpadSearchView>, cx: &mut App) {
        // 新搜索结果到达（`Some`）＝ 用户重新搜索 → 允许重建「搜索」标签页
        //（tab ✕ 关闭只置 `search_results_dismissed`；关标签保留结果，再搜索重建——2026-10-10 用户拍板）。
        let is_new_result = view.is_some();
        *self.scratchpad_search.borrow_mut() = view;
        if is_new_result {
            *self.search_results_dismissed.borrow_mut() = false;
        }
        self.notify_host(cx);
    }

    /// 投递草稿箱冲突 Diff（`None` = 关闭）；状态归 Shared，展示出口暂留中央编辑区面板。
    pub fn show_scratchpad_diff(&self, view: Option<ScratchpadDiffView>, cx: &mut App) {
        *self.scratchpad_diff.borrow_mut() = view;
        self.notify_host(cx);
    }

    /// 发布元数据搜索结果（面板后台泵写入；`None` = 清空显示空态）。
    ///
    /// 与 `show_scratchpad_search` 同口径：新结果到达（`Some`）＝ 用户重新搜索 →
    /// 允许重建标签页（tab ✕ 关闭只置 `metadata_search_dismissed`，关标签保留结果）。
    pub fn publish_metadata_search(&self, view: Option<MetadataSearchView>, cx: &mut App) {
        let is_new = view.is_some();
        *self.metadata_search.borrow_mut() = view;
        if is_new {
            *self.metadata_search_dismissed.borrow_mut() = false;
        }
        self.notify_host(cx);
    }

    /// 投递草稿箱文件属性弹窗（右键 → 属性；`None` = 关闭）。
    ///
    /// 弹窗挂在宿主 overlay（`WorkbenchView::render` 消费字段渲染），不走中央编辑区。
    pub fn show_scratchpad_file_info(&self, view: Option<ScratchpadFileInfoView>, cx: &mut App) {
        *self.scratchpad_file_info.borrow_mut() = view;
        self.notify_host(cx);
    }

    /// 打开属性面板并加载数据（同上）。
    pub fn show_properties(&self, request: PropertyRequest, window: &mut Window, cx: &mut App) {
        if let Some(open) = self.open_property.borrow().clone() {
            open(request, window, cx);
        }
    }

    /// 打开 / 聚焦插件管理页（左 Dock「管理」按钮调用）。
    ///
    /// 与 `show_properties` 同口径：面板实体由宿主持有，面板被 tab ✕ 关闭后
    /// 仍可经同一回调重新挂回中央 Dock。
    pub fn show_plugin_manager(&self, window: &mut Window, cx: &mut App) -> bool {
        // 没有回调时返回 false：调用方得知道“这一下其实什么也没发生”，
        // 点了没反应是最难查的那种问题
        let Some(open) = self.open_plugin_manager.borrow().clone() else {
            return false;
        };
        open(window, cx);
        true
    }

    /// 状态栏 chip 读摘要：render 里唯一允许的动作就是一个 `Cell::get`。
    pub fn engine_extension_summary(&self) -> EngineExtensionSummary {
        self.engine_extensions.summary.get()
    }

    /// 后台取数完成后写回（调用方负责 `notify_host`，否则 chip 不会重画）。
    pub fn set_engine_extension_summary(&self, summary: EngineExtensionSummary) {
        self.engine_extensions.summary.set(summary);
    }

    /// 领取一次后台取数请求：`true` = 这次该跑（首帧）；已在跑 / 跑过则 `false`。
    ///
    /// 用「领取」而不是「查询」：status bar 每帧都会 render，若只判断 `!probed`
    /// 就会在后台跑完之前每帧排一个任务。
    pub fn claim_engine_extensions_probe(&self) -> bool {
        !self.engine_extensions.requested.replace(true)
    }

    /// 让状态栏在下一帧重新取一次摘要（打开管理面时调用）。
    ///
    /// 只在「打开」这一个时点失效，不做动作级联动：安装/移除都发生在 Sheet 里，
    /// 关掉之后状态栏那一帧总能拿到新数；**正在看**浮层时 chip 落后一次是可接受的
    /// （它本来就是个概览，权威读数在管理面里）。
    pub fn invalidate_engine_extensions(&self) {
        self.engine_extensions.requested.set(false);
    }

    /// 打开 / 聚焦插件管理页，并展开其中的「引擎扩展」区（分析引擎浮层页脚入口）。
    ///
    /// 这条路径**不再弹层**：浮层形态只有状态栏 chip 一处（见
    /// [`Self::mount_engine_extensions_popover`]）。页脚按钮放在另一个浮层里，
    /// 而 `Popover` 的内层触发器会随外层关闭而卸载，嵌套弹层点一下就连环消失，
    /// 所以这里改去中央页 —— 那里信息更全（策略层 / 连接侧 / 审计）。
    pub fn show_engine_extensions(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(open) = self.open_engine_extensions.borrow().clone() else {
            return false;
        };
        open(window, cx);
        true
    }

    /// 把「引擎扩展」浮层挂到 `trigger` 上；宿主没绑定则原样返回按钮。
    ///
    /// 「打开后重取 chip 摘要」这个回调在这里构造、由宿主在 `on_open_change` 里调用：
    /// 装配函数本身跑在 `render` 路径上，直接置 `requested` 会变成
    /// 重绘 → 取数 → notify → 重绘 的循环。
    pub fn mount_engine_extensions_popover(
        &self,
        trigger: Button,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        match self.engine_extensions_popover.borrow().clone() {
            Some(build) => {
                let shared = self.clone();
                let on_open: Rc<dyn Fn(&mut App)> =
                    Rc::new(move |_cx| shared.invalidate_engine_extensions());
                build(trigger, on_open, window, cx)
            }
            None => trigger.into_any_element(),
        }
    }

    /// 打开 / 聚焦配置中心页并切到指定域（连接对话框「管理认证 / 网络 / 环境」调用）。
    ///
    /// 无回调 → `false`，调用方回落旧的内层对话框（页未挂上不等于该功能消失）。
    pub fn show_config_center(&self, kind: ManagerKind, window: &mut Window, cx: &mut App) -> bool {
        let Some(open) = self.open_config_center.borrow().clone() else {
            return false;
        };
        open(kind, window, cx);
        true
    }

    /// 打开 / 聚焦配置中心并定位到某条档案（连接对话框「编辑此档案」）。
    ///
    /// 宿主没挂深链回调时退化为 [`Self::show_config_center`]：只落域，不假装选中。
    pub fn show_config_center_at(
        &self,
        kind: ManagerKind,
        name: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some(open) = self.open_config_center_at.borrow().clone() else {
            return self.show_config_center(kind, window, cx);
        };
        open(kind, name.to_string(), window, cx);
        true
    }

    /// 当前选中连接（克隆，避免长时间持有 RefCell 借用）。
    pub fn selected_connection(&self) -> Option<ConnectionItem> {
        let conns = self.connections.borrow();
        self.selected.get().and_then(|i| conns.get(i)).cloned()
    }

    /// 通知宿主（`WorkbenchView`）重绘：模态层的挂载点在宿主 render 中，
    /// 仅靠 `Root` 的 notify 不会更新子视图元素树（`cx.notify` 只重渲染该视图子树）。
    pub fn notify_host(&self, cx: &mut App) {
        let bridge = self.host_redraw.borrow().clone();
        if let Some(redraw) = bridge {
            redraw(cx);
        }
    }
    /// 状态栏回执（一次性动作的结果）：写入 `notice` 并请求宿主重绘。
    ///
    /// 动作结果统一从这里说出口（资产库 / 草稿箱 / 洞察的宿主侧动作）——
    /// 各处各写一次 `notice + notify_host` 时，「写了提示但忘了重绘」是最常见的漏。
    ///
    /// 治理（2026-10-30）：回执统一记 info 日志——UI 可见结果必须可追溯，
    /// 不再有「页面提示了、日志里查不到」的通道。
    pub fn say(&self, message: impl Into<String>, cx: &mut App) {
        let message = message.into();
        tracing::info!(notice = %message, "状态栏回执");
        *self.notice.borrow_mut() = Some(message);
        self.notify_host(cx);
    }

    /// 状态栏错误回执：写入 `notice`、请求宿主重绘，并记 error 级日志。
    ///
    /// 与 [`Self::say`] 的区别只在日志级别——错误类消息走这里，让错误
    /// 在状态栏通道上同样可追溯（配合 say 的 info 回执，双通道齐备）。
    pub fn say_error(&self, message: impl Into<String>, cx: &mut App) {
        let message = message.into();
        tracing::error!(notice = %message, "状态栏错误回执");
        *self.notice.borrow_mut() = Some(message);
        self.notify_host(cx);
    }

    /// 展开右 Dock 并切到指定面板。
    ///
    /// 与导航面板「查看洞察」同一口径（现走 `NavHost::open_right_panel`）：只改状态，布局同步由宿主 render
    /// （`apply_right_mode`）完成，因此还需要 `notify_host` 让宿主重渲染。
    ///
    /// 展开 Mock 时顺带让面板重读它的候选清单与生成历史（见 [`Shared::refresh_mock_panel`]）。
    /// **放在这里而不是各入口各写一遍**：活动栏 / 命令面板 / 导航右键 / 编辑器按钮最终都走到本方法，
    /// 漏掉一个入口就会出现「连接清册或既有表清单还是上一次的」——M7 已知缺陷正是这个形态（架构 §9-I18）。
    pub fn open_right_panel(&self, panel: RightPanel, cx: &mut App) {
        // 与 `WorkbenchView::open_right_panel` 同一口径：先把模块登记进 `right_open_panels`
        //（tab 条只显示点过的模块）。只改 `active_right` 不改清单时，dock 已存在则新模块
        // 永远不会挂载（真面板化后 `apply_right_mode` 只处理 dock 缺失场景）——
        // 导航右键 / 命令面板 / 测试宿主都走本方法，漏登记即「打开面板无反应」。
        {
            let mut open = self.right_open_panels.borrow_mut();
            if !open.contains(&panel) {
                open.push(panel);
            }
        }
        self.active_right.set(panel);
        self.right_mode.set(SidebarMode::Expanded);
        if panel == RightPanel::Mock {
            self.refresh_mock_panel(cx);
        }
        self.notify_host(cx);
    }

    /// 关掉左侧 dock 的一个 tab：**先撤登记再交还皮肤移除**。
    ///
    /// 为什么必须有这一步：`apply_left_mode`（`view/dock.rs:97-105`）每帧会把
    /// 「激活但未挂载」的模块重新挂回 dock，所以只让皮肤把面板摘掉的话，下一帧它就
    /// 又回来了（✕ 看起来没反应）。这里同时维护三件事：
    /// 1. `left_open_panels` 摘掉该项（tab 条只画登记过的模块）；
    /// 2. 关的是激活项 → 激活换成剩下的第一个，相邻标签就不会"跳"到空面板；
    /// 3. 一个都不剩 → 左 dock 收起（`SidebarMode::Collapsed`），与「侧栏收起来」
    ///    的语义一致。
    pub fn close_left_panel(&self, panel: LeftPanel, cx: &mut App) {
        let next = {
            let mut open = self.left_open_panels.borrow_mut();
            open.retain(|candidate| *candidate != panel);
            open.first().copied()
        };
        match next {
            Some(next) => {
                if self.active_left.get() == panel {
                    self.active_left.set(next);
                }
                self.left_mode.set(SidebarMode::Expanded);
            }
            None => self.left_mode.set(SidebarMode::Collapsed),
        }
        self.notify_host(cx);
    }

    /// 关掉右侧 dock 的一个 tab：与 [`Self::close_left_panel`] 同一口径。
    pub fn close_right_panel(&self, panel: RightPanel, cx: &mut App) {
        let next = {
            let mut open = self.right_open_panels.borrow_mut();
            open.retain(|candidate| *candidate != panel);
            open.first().copied()
        };
        match next {
            Some(next) => {
                if self.active_right.get() == panel {
                    self.active_right.set(next);
                }
                self.right_mode.set(SidebarMode::Expanded);
            }
            None => self.right_mode.set(SidebarMode::Collapsed),
        }
        self.notify_host(cx);
    }

    /// M7：让 Mock 面板重读候选清单（连接 / 项目分析库既有表）与生成历史。
    ///
    /// 为什么必须由宿主在**事件路径**上推一把：这三份都是「打开面板时该是最新的」状态，
    /// 而其中两份要碰 I/O（既有表要开项目分析库文件；历史要进后台跑 tokio），渲染期拉不了。
    /// 页面之外也会变（新建连接、别处建表、别的会话写了历史），所以「打开面板」这一拍就是重读时机。
    pub fn refresh_mock_panel(&self, cx: &mut App) {
        let Some(panel) = self
            .mock_panel
            .borrow()
            .clone()
            .and_then(|weak| weak.upgrade())
        else {
            return;
        };
        panel.update(cx, |panel, cx| {
            panel.refresh_sources(cx);
            panel.refresh_history(cx);
        });
    }

    /// M7：连接清册变了（新建 / 编辑 / 重载连接），只刷 Mock 面板的「导入结构」候选来源。
    ///
    /// 与 [`Shared::refresh_mock_panel`] 分开的原因：这里由连接保存与导航重载触发（频率高），
    /// 而「既有分析表」那一份要开项目分析库文件（真 I/O）。连接候选只从内存里的 `connections`
    /// 派生，代价是一次遍历，可以随时刷。
    pub fn refresh_mock_connections(&self, cx: &mut App) {
        let Some(panel) = self
            .mock_panel
            .borrow()
            .clone()
            .and_then(|weak| weak.upgrade())
        else {
            return;
        };
        panel.update(cx, |panel, cx| panel.refresh_connection_sources(cx));
    }

    /// M8：打开洞察面板并**指向一列**（结果表列头右键「洞察此列」的宿主侧入口）。
    ///
    /// 入口只发这一条命令：面板状态与取数链都在 insight crate（`insight::jobs`），
    /// 这里只做「展开右 Dock + 递目标」——面板收到目标后会发 `ProfileRequested`，
    /// 由右栏面板构造期建立的订阅接手取数。
    pub fn open_insight_column(
        &self,
        temp_table: impl Into<String>,
        column: impl Into<String>,
        data_type: impl Into<String>,
        cx: &mut App,
    ) {
        self.open_right_panel(RightPanel::Insight, cx);
        let target = InsightTarget::Column {
            temp_table: temp_table.into(),
            column: column.into(),
            data_type: data_type.into(),
        };
        self.set_right_insight_target(&target, cx);
        // 中间工作页：登记待打开目标，宿主 render 的 ensure 消费（defer 内建 / 激活 tab）
        self.queue_workspace_insight(target, cx);
    }

    /// M8：源表取样 SQL——限定名各段按**连接驱动**加引号（MySQL 系反引号，其余双引号）。
    ///
    /// 导航树与分析存档的「查看统计」共用（口径只此一处）：表名带点 / 空格 / 保留字时，
    /// 不加引号在各方言下都解析不过。空段自动略去，`orders` / `public.orders` /
    /// `catalog.schema.orders` 三种写法都覆盖。
    ///
    /// **相邻相同段去重**（对齐 `database::sql_gen::qualified_name` 的同名口径）：
    /// 无独立 Schema 层的驱动（MySQL / SQLite / DuckDB）导航把 schema 传成 catalog，
    /// 不去重会拼出 `\`db\`.\`db\`.\`t\``——MySQL 把首段当 catalog，直接 1064 语法错误
    /// （2026-10-30 真机：PG 正常、MySQL 表洞察报 1064，根因即此）。
    pub fn insight_sample_sql(&self, conn_id: &str, parts: &[&str]) -> String {
        let driver = self
            .connections
            .borrow()
            .iter()
            .find(|conn| conn.id == conn_id)
            .map(|conn| conn.driver.clone())
            .unwrap_or_default();
        let quote = if driver.contains("mysql") || driver.contains("maria") {
            '`'
        } else {
            '"'
        };
        let mut prev: Option<&str> = None;
        let qualified = parts
            .iter()
            .filter(|part| !part.is_empty())
            .filter(|part| {
                let dup = prev == Some(**part);
                prev = Some(**part);
                !dup
            })
            .map(|part| engine::driver::utils::quote_identifier(part, quote))
            .collect::<Vec<_>>()
            .join(".");
        format!("SELECT * FROM {qualified}")
    }

    /// M8：打开洞察面板并**指向一张源表**（导航树右键「查看统计」的宿主侧入口）。
    ///
    /// 与 [`Self::open_insight_column`] 的区别：那个指向**已经存在**的临时表，
    /// 这个给出「取样来源」——取样（`LIMIT 500` → `tmp_i_` 临时表）由 insight 侧完成（D58），
    /// 所以导航树 / 分析存档 / 草稿箱都能用同一个入口。
    ///
    /// `source.sql` 由调用方构造：只有它知道该连接方言下的限定名写法。
    pub fn open_insight_source_table(
        &self,
        source: insight::SampleSource,
        table_name: impl Into<String>,
        cx: &mut App,
    ) {
        let table_name = table_name.into();
        self.open_right_panel(RightPanel::Insight, cx);
        let target = InsightTarget::SourceTable {
            source,
            table_name: table_name.clone(),
        };
        self.set_right_insight_target(&target, cx);
        self.queue_workspace_insight(target, cx);
    }

    /// 多源入口（洞察对话框多选）：一个面板 + 来源标签页。
    ///
    /// 少于 2 个来源直接退回单源入口——标签页只有一份时只是噪音，行为也和单源一模一样。
    /// `table_name` 只用于展示（各来源的实际表名在标签页上由 `SampleSource::label` 给出）。
    pub fn open_insight_source_tables(
        &self,
        sources: Vec<insight::SampleSource>,
        table_name: impl Into<String>,
        cx: &mut App,
    ) {
        let table_name = table_name.into();
        if let Some(first) = sources.first().cloned().filter(|_| sources.len() == 1) {
            self.open_insight_source_table(first, table_name, cx);
            return;
        }
        let Some(target) = InsightTarget::source_tables(sources, table_name) else {
            return;
        };
        self.open_right_panel(RightPanel::Insight, cx);
        self.set_right_insight_target(&target, cx);
        self.queue_workspace_insight(target, cx);
    }

    /// M8：打开洞察面板并**指向一个 Schema**（导航树右键「结构洞察」）。
    ///
    /// 与 [`Self::open_insight_source_table`] 的区别：那个看**数据**（取样 → 表探查），
    /// 这个看**结构**（源库内省 → 外键候选 / 类型不一致 / 孤立表 / 冗余列）——
    /// 结构报告的取数在洞察侧的 `SchemaReportRequested`，这里只递目标。
    pub fn open_insight_schema(&self, schema: database::model::ObjectRef, cx: &mut App) {
        self.open_right_panel(RightPanel::Insight, cx);
        let target = InsightTarget::Schema {
            conn_id: schema.conn_id,
            database: schema.catalog,
            // 空串 = 该驱动无独立 schema 层（导航侧口径），这里回归 `Option` 语义。
            schema: Some(schema.schema).filter(|s| !s.is_empty()),
        };
        self.set_right_insight_target(&target, cx);
        self.queue_workspace_insight(target, cx);
    }

    /// M8：打开洞察面板并**指向源数据里的一列**（结果集列头右键「洞察此列」等入口）。
    pub fn open_insight_source_column(
        &self,
        source: insight::SampleSource,
        column: impl Into<String>,
        data_type: impl Into<String>,
        cx: &mut App,
    ) {
        self.open_right_panel(RightPanel::Insight, cx);
        let target = InsightTarget::SourceColumn {
            source,
            column: column.into(),
            data_type: data_type.into(),
        };
        self.set_right_insight_target(&target, cx);
        self.queue_workspace_insight(target, cx);
    }

    /// 右栏摘要版：目标联动（D65 双栏单源——入口 / 中间面板的目标变化都同步到这里）
    fn set_right_insight_target(&self, target: &InsightTarget, cx: &mut App) {
        // 新**源目标**不推右栏：右栏 set_target 对源目标只开确认窗、不落 target
        // （确认在中间页），右栏 target 永不落下 → 联动比较永不收敛（2026-11-05
        // 真机循环）。右栏在中间页确认后由 observe 联动补齐（set_target_loaded）；
        // 非源目标（临时表 / 已确认）与既有行为一致，直接设。
        if target.source().is_some() {
            return;
        }
        let panel = self.insight_panel.borrow().clone();
        if let Some(panel) = panel.and_then(|weak| weak.upgrade()) {
            panel.update(cx, |panel, cx| {
                panel.set_target(target.clone(), cx);
            });
        }
    }

    /// 中间工作页：登记待打开目标 + 唤醒宿主 render（render 的 ensure 消费，见 view.rs）
    fn queue_workspace_insight(&self, target: InsightTarget, cx: &mut App) {
        *self.pending_insight_target.borrow_mut() = Some(target);
        self.notify_host(cx);
    }

    /// 右栏集合「对比」：登记切到中间页对比形态的请求（宿主 render 消费：
    /// 勾选该表 + 切 Compare + 激活中央 tab）。
    pub fn request_insight_compare(&self, key: impl Into<String>, cx: &mut App) {
        *self.pending_insight_compare.borrow_mut() = Some(key.into());
        self.notify_host(cx);
    }

    /// 右栏集合行「切换目标」（2026-10-30 多标签 / 原型 it-row 整行点击语义）：
    /// 把集合条目还原成 `InsightTarget`，**右栏摘要 + 中间页都指向它**（D65 双栏联动）。
    ///
    /// 与 `request_insight_compare` 的区别：对比只切中间页 Compare 形态、不换目标；
    /// 切换 = 换当前洞察对象（右栏下钻 + 中间页打开该表画像）。
    pub fn request_insight_switch(&self, key: impl Into<String>, cx: &mut App) {
        let key = key.into();
        let panel = self.insight_panel.borrow().clone();
        let Some(panel) = panel.and_then(|weak| weak.upgrade()) else {
            return;
        };
        // 集合条目里存了还原目标（`InsightSetEntry.target`）——行点击只报业务键
        let Some(target) = panel
            .read(cx)
            .insight_set()
            .iter()
            .find(|e| e.key == key)
            .map(|e| e.target.clone())
        else {
            return;
        };
        // 集合条目 = 本次会话已确认过的表（C3 只拦**新进入**洞察的源目标），
        // 切换属会话内导航：`set_target_loaded` 直接取数，不再弹探查确认。
        panel.update(cx, |panel, cx| panel.set_target_loaded(target.clone(), cx));
        self.queue_workspace_insight(target, cx);
    }

    /// 打开 Mock 面板；`source` 给定时按**源库表**定向（导航右键「生成 Mock 数据」）。
    ///
    /// 定向动作（读源库结构 + 预填目标表名）在事件路径执行：面板实体随右栏面板
    /// **构造期创建**（`RightSidebarPanel::new`），因此这里总能拿到句柄。
    /// 候选清单与生成历史的重读在 [`Shared::open_right_panel`] 里（展开 Mock 自带），
    /// 这样活动栏 / 命令面板 / 导航右键 / 编辑器按钮四条入口不会彼此不一致。
    pub fn open_mock_panel(&self, source: Option<SchemaRequest>, cx: &mut App) {
        self.open_right_panel(RightPanel::Mock, cx);
        let Some(source) = source else {
            return;
        };
        let panel = self.mock_panel.borrow().clone();
        if let Some(panel) = panel.and_then(|weak| weak.upgrade()) {
            panel.update(cx, |panel, cx| panel.preset_from_source(source, cx));
        }
    }

    /// 打开 Mock 面板并用**现成的列结构**预填（数据对象面板「作为 Mock 结构来源」）。
    ///
    /// 与 [`Self::open_mock_panel`] 的分工：那条按**源库表**定向（要 `conn_id` 去内省）；
    /// 这条的列由调用方就地读好（项目分析库里的表没有连接可填）。
    pub fn open_mock_panel_with_columns(
        &self,
        table: String,
        columns: Vec<mock::mock_view::MockColumnSpec>,
        origin: &str,
        cx: &mut App,
    ) {
        self.open_right_panel(RightPanel::Mock, cx);
        let panel = self.mock_panel.borrow().clone();
        if let Some(panel) = panel.and_then(|weak| weak.upgrade()) {
            panel.update(cx, |panel, cx| {
                panel.preset_from_columns(table, columns, origin, cx);
            });
        }
    }

    /// 状态栏 chip 唤起统计看板：置请求标志并通知宿主重绘（render 检测后 defer 建 / 聚焦）。
    pub fn request_dashboard(&self, cx: &mut App) {
        self.open_dashboard_request.set(true);
        self.notify_host(cx);
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self::new()
    }
}

/// 连接对话框宿主能力实现（`rds-connection-dialog` 的 `ConnectionDialogHost`）。
/// 下沉后对话框不依赖 `Shared` 的具体类型，只依赖该 trait 的最小能力面。
impl ConnectionDialogHost for Shared {
    fn dialog_redraw(&self, cx: &mut App) {
        self.notify_host(cx);
    }

    fn current_project(&self) -> Option<project::ui::OpenProject> {
        self.project.borrow().clone()
    }

    fn request_new_project(&self, cx: &mut App) {
        self.project_new_request.set(true);
        self.notify_host(cx);
    }

    fn request_open_project(&self, cx: &mut App) {
        self.project_open_request.set(true);
        self.notify_host(cx);
    }

    fn show_plugin_manager(&self, window: &mut Window, cx: &mut App) -> bool {
        Shared::show_plugin_manager(self, window, cx)
    }

    fn show_config_center(&self, kind: ManagerKind, window: &mut Window, cx: &mut App) -> bool {
        Shared::show_config_center(self, kind, window, cx)
    }

    fn show_config_center_at(
        &self,
        kind: ManagerKind,
        name: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        Shared::show_config_center_at(self, kind, name, window, cx)
    }

    /// 常规页 › 过滤器 › 数据库：转发到与导航树右键同一个「数据库可见性」对话框。
    ///
    /// 弹框候选清单按「当前项目根」定位元数据缓存；`nav_panel` 用于确定后重载该连接树。
    /// 与 `NavHost::open_visible_databases_dialog` 取同一批数据，只是入口不同。
    fn open_visible_databases(
        &self,
        conn_id: &str,
        conn_name: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let root = self.project_root().map(|p| p.to_string_lossy().to_string());
        let nav_view = self
            .nav_panel
            .borrow()
            .clone()
            .and_then(|w| w.upgrade())
            .map(|e| e.downgrade());
        crate::components::visible_databases_dialog::open_visible_databases_dialog(
            conn_id,
            conn_name,
            root.as_deref(),
            nav_view,
            window,
            cx,
            self,
        );
        true
    }

    /// 常规页 › 过滤器 › 表 / 视图 与 面板级：转发到与导航树右键同一个对象名过滤器对话框。
    ///
    /// `conn_id = None` 是面板级（`navigator.global_mask`，作用于所有连接）。
    fn open_object_mask(
        &self,
        conn_id: Option<&str>,
        conn_name: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        crate::components::object_mask_dialog::open_object_mask_dialog(
            conn_id, conn_name, window, cx,
        );
        true
    }

    /// 刀 9b：运行时是否已连上（与导航树同一个判据，不再各算一套）。
    fn is_connection_open(&self, conn_id: &str) -> bool {
        crate::services::nav_runtime::is_connected(conn_id)
    }

    /// 刀 9b：先断开再按新配置建连。
    ///
    /// 返回"是否已发起"：`connect_entry` 只把建连丢给后台线程就返回，
    /// 真正成败由导航面板的轮询泵回填，这里不能替它下结论。
    /// 断开失败直接如实返回 `false`——带着旧连接继续跑比报错更糟（新配置没生效还以为生效了）。
    fn reconnect_connection(&self, conn_id: &str, cx: &mut App) -> bool {
        if let Err(e) = crate::services::nav_runtime::disconnect_entry(conn_id) {
            self.say(format!("重连前断开失败：{e}"), cx);
            return false;
        }
        let root = self.project_root().map(|p| p.to_string_lossy().to_string());
        match crate::services::nav_runtime::connect_entry(conn_id, root.as_deref()) {
            Ok(()) => true,
            Err(e) => {
                self.say(format!("重连失败：{e}"), cx);
                false
            }
        }
    }

    fn apply_saved_connections(&self, items: Vec<ConnectionItem>, notice: String, cx: &mut App) {
        *self.connections.borrow_mut() = items;
        self.refresh_mock_connections(cx);
        // 连接清册换了（新建 / 删除 / 导入）：源库表段的连接行跟着变，清单必须重取
        self.mark_data_objects_dirty(cx);
        // 治理（2026-10-30）：连接清册提示统一走 say（写 notice + notify_host + info 日志）。
        self.say(notice, cx);
    }
}

#[cfg(test)]
mod tests {
    // 注意：不通配导入（`use super::*` / `use gpui_kit::*` 会把 gpui 的 `test` 宏带入作用域）。
    use std::path::PathBuf;

    use super::{OpenInEditorRequest, Shared, append_sql};
    use crate::panels::RevealTarget;
    use crate::view::ConnectionItem;

    /// 「打开查询」请求取出即清空（宿主 render 每帧取用，不得重复开文档）。
    #[test]
    fn query_request_is_consumed_once() {
        let shared = Shared::new();
        assert!(shared.take_query_request().is_none(), "初始无请求");

        let request = super::QueryRequest {
            conn_id: Some("P_orders".to_string()),
            sql: "SELECT * FROM mall.order LIMIT 200;".to_string(),
            run: true,
        };
        shared.request_query(request.clone());
        assert_eq!(
            shared.take_query_request(),
            Some(request),
            "首次取出得到请求"
        );
        assert!(
            shared.take_query_request().is_none(),
            "取出即清空：同一请求不会重复打开"
        );
    }

    /// 草稿追加：空草稿直接落片段（不留前导换行），非空吃掉尾随空白后再追加。
    #[test]
    fn append_sql_keeps_existing_draft() {
        assert_eq!(append_sql("", "mall.order "), "mall.order ");
        assert_eq!(append_sql("   \n ", "mall.order "), "mall.order ");
        assert_eq!(
            append_sql("SELECT * FROM x\n\n", "mall.order "),
            "SELECT * FROM x\nmall.order "
        );
    }

    /// 「在编辑器中打开」请求取出即清空（宿主 render 每帧取用，不得重复打开）。
    #[test]
    fn open_file_request_is_consumed_once() {
        let shared = Shared::new();
        assert!(shared.take_open_in_editor().is_none(), "初始无请求");
        shared.request_open_in_editor(PathBuf::from("/p/a.sql"));
        assert_eq!(
            shared.take_open_in_editor(),
            Some(OpenInEditorRequest {
                path: PathBuf::from("/p/a.sql"),
                read_only: false,
                reveal: None,
            }),
            "首次取出得到路径（可写，无跳转）"
        );
        assert!(
            shared.take_open_in_editor().is_none(),
            "取出即清空：同一请求不会重复打开"
        );

        // 跳转版：同一槽，但带上 1 基行号与命中区间（M5 命中跳行走这条）。
        shared.request_open_in_editor_at(
            PathBuf::from("/p/b.sql"),
            RevealTarget {
                line: 7,
                span: Some((2, 5)),
            },
        );
        let request = shared.take_open_in_editor().expect("跳转请求");
        assert_eq!(request.path, PathBuf::from("/p/b.sql"));
        assert!(!request.read_only, "跳转版仍应可写");
        assert_eq!(
            request.reveal,
            Some(RevealTarget {
                line: 7,
                span: Some((2, 5)),
            })
        );

        // 只读版：同一个槽，但带上"编辑器只读"（M6 的存档本体走这条）。
        shared.request_open_in_editor_read_only(PathBuf::from("/p/resources/a.sql"));
        let request = shared.take_open_in_editor().expect("只读请求");
        assert!(request.read_only, "取回的应是编辑器只读");
        assert_eq!(request.path, PathBuf::from("/p/resources/a.sql"));
        assert!(request.reveal.is_none(), "只读请求不带跳转");
    }

    /// 连接条目（只填取样 SQL 判定要用的两个字段）。
    fn conn(id: &str, driver: &str) -> ConnectionItem {
        ConnectionItem {
            id: id.to_string(),
            name: id.to_string(),
            driver: driver.to_string(),
            connected: true,
            host: None,
            port: None,
            database: None,
            schema: None,
            description: None,
            environment: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    /// 源表取样 SQL：限定名按驱动加引号、空段略去（导航树与分析存档的「查看统计」共用）。
    #[test]
    fn insight_sample_sql_quotes_by_driver_and_skips_empty_parts() {
        let shared = Shared::new();
        // 连接记录不在（或 id 认不出）时按 ANSI 双引号——不猜一个方言。
        assert_eq!(
            shared.insight_sample_sql("G_1", &["public", "orders"]),
            "SELECT * FROM \"public\".\"orders\""
        );

        shared
            .connections
            .borrow_mut()
            .extend([conn("G_1", "mysql"), conn("P_2", "postgres")]);
        // MySQL 系反引号（保留字 `order` 不加引号在那边解析不过）。
        assert_eq!(
            shared.insight_sample_sql("G_1", &["mall", "order"]),
            "SELECT * FROM `mall`.`order`"
        );
        // 无独立 Schema 层的驱动导航把 schema 传成 catalog：相邻相同段去重，
        // 不拼 `\`mall\`.\`mall\`.\`order\``（MySQL 首段当 catalog → 1064）。
        assert_eq!(
            shared.insight_sample_sql("G_1", &["mall", "mall", "order"]),
            "SELECT * FROM `mall`.`order`"
        );
        // PG 有真 schema 层：不同段保留三段（PG 支持 catalog.schema.table）。
        assert_eq!(
            shared.insight_sample_sql("P_2", &["postgres", "public", "orders"]),
            "SELECT * FROM \"postgres\".\"public\".\"orders\""
        );
        // 其余库双引号；空段略去（导航侧 catalog / schema 可能为空）。
        assert_eq!(
            shared.insight_sample_sql("P_2", &["", "", "orders"]),
            "SELECT * FROM \"orders\""
        );
        // 引号本身要双写（否则拼出来的 SQL 断在名字里）。
        assert_eq!(
            shared.insight_sample_sql("P_2", &["od\"d"]),
            "SELECT * FROM \"od\"\"d\""
        );
    }
}
