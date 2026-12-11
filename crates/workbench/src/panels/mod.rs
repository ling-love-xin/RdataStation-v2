//! 工作台 Dock 面板（Round 20 / 真面板化）
//!
//! DockArea 布局系统接入后，原侧边栏/内容区拆为独立面板实体：
//! - 左 dock 4 个模块 tab：`left_tabs/`（数据库导航 / 草稿箱 / 资产库 / 插件，每个面板一个文件）；
//! - 右 dock 4 个模块 tab：`right_tabs.rs`（洞察 / Mock 生成 / 历史 / 存档详情）；
//!   每个模块 = 独立 dock tab（薄壳面板持有各 crate 自持视图），dock 自动生成
//!   tab 条 → 同面切换 / 拖拽分栏；活动栏点击经宿主 `select_*_panel` 切 tab，
//!   tab 点击经 `set_active` 同步回活动栏高亮（双向同步）。
//! - `SidebarPanel` / `RightSidebarPanel`：构造期外壳（创建内层视图实体 + 注入
//!   宿主桥 + 对话框动作），不再注册进 dock；对话框 / reveal 消费在宿主 render。
//! - `EditorPanel`：中央内容区（连接详情 + 新建连接）；
//! - `Shared`：面板与工作台之间共享的状态（工具 / 选中连接 / 连接数据 / 通知文案）。
//!
//! 面板只实现 GPUI 面板协议（base `Panel` + component `Panel`），不承载业务逻辑；
//! 数据仍来自 `ConnectionItem::sample()`（占位），下一轮接 ConnectionService。

// 本模块声明了 `mod shared;`（面板间共享状态），会把外部 crate 名 `shared` 遮蔽；
// 取文案必须用绝对路径 `::shared::…`。
use ::shared::i18n::tr;
use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::EventEmitter;
use gpui_kit::base::StyledExt;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::dock::PanelEvent as BasePanelEvent;
use gpui_kit::component::dock::{BasePanel, Panel as ComponentPanel};
use gpui_kit::*;

use crate::view::LeftPanel;

use analytics_resource::dialogs::conflict::{ConflictKind, ConflictSeed, open_conflict_dialog};
use analytics_resource::dialogs::index_repair::{RepairDialogState, open_index_repair_dialog};
use analytics_resource::dialogs::tag::{TagDialogState, open_tag_dialog};
use analytics_resource::dialogs::trash::{TrashDialogState, open_trash_dialog};
use analytics_resource::dialogs::version::{VersionDialogState, open_version_dialog};
use analytics_resource::dialogs::version_diff::open_version_diff_dialog;
use analytics_resource::resource_view::ResourcesPanel;
use database::nav_view::NavView;
use scratchpad::ScratchpadView;

mod config_center;
mod dashboard;
mod data_objects_tab;
mod audit_view;
mod editor;
mod left_tabs;
mod metadata_search;
/// 工作台 tab 顶部的「业务数据概览」卡片（数据：`services::overview`）
mod overview;
mod plugin_manager;
mod project_picker;
mod property_panel;
mod resources;
mod right;
mod right_tabs;
mod search_results;
mod shared;

// 对外路径保持 `crate::panels::X` 不变：组件层、宿主与集成测试零改动。
pub use config_center::{ConfigCenterPanel, focus_config_center_tab};
pub use dashboard::{DashboardPanel, focus_dashboard_tab};
pub use data_objects_tab::DataObjectsTab;
pub use audit_view::AuditPanelTab;
pub use database::model::PropertyRequest;
// `EditorPanel` 是本 crate `panels/editor.rs` 自有的（中央编辑面板宿主）；旧 crate 的同名
// `editor::EditorPanel` 是旧 `EditorHostPanel` 的壳，自 B-1b 起不再上屏——M6 退掉它的重导。
pub use editor::EditorPanel;
pub use left_tabs::{DatabaseNavPanel, PluginPanel, ResourcePanelTab, ScratchPanel};
pub use metadata_search::{MetadataSearchHostPanel, focus_metadata_search_tab};
pub use plugin_manager::{PluginManagerPanel, focus_plugin_manager_tab};
// 「引擎扩展」Sheet 复用插件管理页里的那一份主体渲染（同一份数据、两种容器）：
// `mod plugin_manager` 本身是私有的，这里按 crate 内 re-export，不扩大对外可见性。
pub(crate) use plugin_manager::extensions;
pub use project_picker::ProjectPickerPanel;
pub use property_panel::{PropertyHostPanel, focus_property_tab};
pub use right::RightSidebarPanel;
pub use right_tabs::{ArchivePanel, HistoryPanelTab, InsightPanelTab, MockPanelTab};
pub use scratchpad::ScratchpadDiffView;
pub use scratchpad::ScratchpadSearchView;
pub use search_results::{SearchResultsHostPanel, focus_search_tab};
pub use shared::append_sql;
pub use shared::{
    EditorBridge, EngineExtensionSummary, ProjectActionRequest, QueryRequest, ResourcesBridge,
    RevealTarget, ScratchpadBridge, Shared,
};

/// 侧边栏面板：按活动工具渲染内容。
///
/// 各工具自己带视图（`database` 导航 / `scratchpad` 草稿箱 / `analytics_resource` 资产库），
/// 本面板只做“外壳 + 转发”：与右栏 `RightSidebarPanel` 同一职责。
pub struct SidebarPanel {
    shared: Shared,
    focus_handle: FocusHandle,
    /// M4 数据源导航面板实体（视图与状态在 `rds-database` crate）。
    nav_panel: Entity<NavView>,
    /// M5 草稿箱面板实体（视图与状态在 `rds-scratchpad` crate）。
    scratchpad_panel: Entity<ScratchpadView>,
    /// M6 资产库面板实体（视图与状态在 `rds-analytics-resource` crate；构造期创建，无 I/O）。
    resources_panel: Entity<ResourcesPanel>,
    /// 资产库刷新结果的轮询任务（与草稿箱轮询同一形态）。
    resources_pump: RefCell<Option<Task<()>>>,
}

impl SidebarPanel {
    pub fn new(shared: Shared, cx: &mut Context<Self>) -> Self {
        // M4：导航面板实体——宿主端口在此注入（视图在 `database` crate，不依赖 workbench）。
        let nav_host = Rc::new(crate::components::nav_host::WorkbenchNavHost::new(
            shared.clone(),
        ));
        let nav_panel = cx.new(|cx| NavView::new(nav_host, cx));
        // S3-①b：弹框（可见库管理）确定后要重载导航树，经 Shared 拿弱引用——
        // 弹框由 NavHost trait 打开，宿主侧只有 Shared 可共享实体。
        *shared.nav_panel.borrow_mut() = Some(nav_panel.downgrade());
        // M5：草稿箱面板实体（同上；重活走 `scratchpad::jobs` 的工作线程）。
        // 脏点 / 缓冲区内容 / 重载三个口都在端口里，由宿主经编辑器接缝转接（不持旧服务）。
        let scratchpad_host = crate::components::scratchpad_host::build_host(&shared);
        let scratchpad_panel = cx.new(|cx| ScratchpadView::new(scratchpad_host, cx));
        // M6：资产库面板实体（视图与状态在 `analytics_resource` crate；构造期创建，无 I/O）。
        let resources_panel = Self::build_resources_panel(&shared, cx);
        Self {
            shared,
            focus_handle: cx.focus_handle(),
            nav_panel,
            scratchpad_panel,
            resources_panel,
            resources_pump: RefCell::new(None),
        }
    }

    /// Ctrl+F：聚焦导航搜索框（先到位的请求由导航面板自己等一帧）。
    pub(crate) fn focus_nav_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.nav_panel
            .update(cx, |panel, cx| panel.focus_nav_search(window, cx));
    }

    /// 转发草稿箱面板渲染。
    fn render_scratchpad_panel(&mut self) -> Div {
        let panel = self.scratchpad_panel.clone();
        div().v_flex().size_full().min_h_0().child(panel)
    }

    /// 确保草稿箱轮询在跑（编辑区「全部替换」经 `ScratchpadBridge` 调用）。
    pub(crate) fn ensure_scratchpad_pump(&self, cx: &mut Context<Self>) {
        self.scratchpad_panel
            .update(cx, |panel, cx| panel.ensure_scratchpad_pump(cx));
    }

    /// 请求草稿箱按当前项目根重新加载（项目打开 / 切换之后调用，避免残留上一项目内容）。
    pub(crate) fn request_scratchpad_refresh(&self, cx: &mut Context<Self>) {
        self.scratchpad_panel
            .update(cx, |panel, cx| panel.request_refresh(cx));
    }

    /// 转发导航面板渲染（含滚动与空态都在 crate 内）。
    fn render_nav_panel(&mut self) -> Div {
        let panel = self.nav_panel.clone();
        div().v_flex().size_full().min_h_0().child(panel)
    }

    // ===== 真面板化访问器：左 dock 模块 tab 薄壳取内层实体 =====

    /// 数据源导航视图实体（`left_tabs::DatabaseNavPanel` 持有）。
    pub(crate) fn nav_entity(&self) -> Entity<NavView> {
        self.nav_panel.clone()
    }

    /// 草稿箱视图实体（`left_tabs::ScratchPanel` 持有）。
    pub(crate) fn scratchpad_entity(&self) -> Entity<ScratchpadView> {
        self.scratchpad_panel.clone()
    }

    /// 资产库面板实体（`left_tabs::ResourcePanelTab` 持有）。
    pub(crate) fn resources_entity(&self) -> Entity<ResourcesPanel> {
        self.resources_panel.clone()
    }

    /// 消费「在导航树中定位」请求（原在 `SidebarPanel::render`，面板不再渲染后
    /// 由宿主 render 转发到这里；render 仍是权威同步点，不在事件路径碰面板状态）。
    pub(crate) fn consume_reveal(&self, cx: &mut Context<Self>) {
        if let Some(object) = self.shared.take_reveal() {
            let panel = self.nav_panel.clone();
            panel.update(cx, |panel, cx| panel.reveal_ref(&object, cx));
        }
    }

    /// 消费「待开的版本历史对话框」（M6）：建状态 → 存会话 → 开窗。
    ///
    /// 开窗与关窗都要 `Window`，而轮询任务里没有——所以取数回来只置 `pending`，
    /// 在这一帧（render）里开。关窗时清会话：再开同一存档才会走"新开"那条。
    pub(crate) fn ensure_version_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rows) = self.shared.version_dialog.borrow_mut().pending.take() else {
            return;
        };
        let read_only = self.shared.project_ui.borrow().read_only;
        let state = VersionDialogState::new();
        // 全局 scope 不等于“项目只读”：全局还原写的是全局实例，项目只读不该挡它。
        state.set_read_only(read_only);
        state.set_global_scope(rows.global);
        state.set_rows(rows.seed.rows.clone());
        let global = rows.global;
        let global_table = rows
            .seed
            .rows
            .first()
            .map(|row| row.is_table)
            .unwrap_or(false);

        let resource_id = rows.resource_id.clone();
        let name = rows.seed.name.clone();
        {
            let mut flow = self.shared.version_dialog.borrow_mut();
            flow.session = Some(shared::VersionDialogSession {
                resource_id: resource_id.clone(),
                state: state.clone(),
                global: rows.global,
            });
        }

        let entity = cx.entity();
        let shared_for_close = self.shared.clone();
        let resource_id_for_close = resource_id.clone();
        open_version_dialog(
            window,
            cx,
            rows.seed,
            state,
            move |action, _window, cx| {
                let resource_id = resource_id.clone();
                let name = name.clone();
                entity.update(cx, |this, cx| {
                    this.request_version_action(
                        &resource_id,
                        &name,
                        action,
                        global,
                        global_table,
                        cx,
                    )
                });
            },
            move |_cx| {
                let mut flow = shared_for_close.version_dialog.borrow_mut();
                let same = flow
                    .session
                    .as_ref()
                    .map(|session| session.resource_id.as_str())
                    == Some(resource_id_for_close.as_str());
                if same {
                    flow.session = None;
                }
            },
        );
    }

    /// 消费「待开的版本 diff 对比对话框」（M6）：一次性只读查看，开窗即清。
    pub(crate) fn ensure_version_diff_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rows) = self.shared.version_diff_dialog.borrow_mut().pending.take() else {
            return;
        };
        open_version_diff_dialog(window, cx, rows.seed, |_cx| {
            // 开窗即清：pending 已在上面 take 掉；diff 是只读查看，没有会话要记账。
        });
    }

    /// 消费「待开的索引修复对话框」（M6）：与版本历史同一形态（见 `ensure_version_dialog`）。
    ///
    /// 不分资源且一次只开一个：关窗就把会话清掉（下次扫描回来重新开）。
    pub(crate) fn ensure_repair_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scan) = self.shared.repair_dialog.borrow_mut().pending.take() else {
            return;
        };
        let read_only = self.shared.project_ui.borrow().read_only;
        let state = RepairDialogState::new();
        state.set_read_only(read_only);
        state.set_rows(scan.rows.clone());
        {
            let mut flow = self.shared.repair_dialog.borrow_mut();
            flow.session = Some(shared::RepairDialogSession {
                state: state.clone(),
            });
        }

        let entity = cx.entity();
        let shared_for_close = self.shared.clone();
        open_index_repair_dialog(
            window,
            cx,
            state,
            move |action, _window, cx| {
                entity.update(cx, |this, cx| this.request_repair_action(action, cx));
            },
            move |_cx| {
                shared_for_close.repair_dialog.borrow_mut().session = None;
            },
        );
    }

    /// 消费「待开的回收站对话框」（M6）：与索引修复同一形态（见 `ensure_repair_dialog`）。
    ///
    /// 项目级回收站一个项目只有一处，同样一次只开一个：关窗就把会话清掉
    /// （下次取数回来重新开，拿到的是当时的最新条目）。
    pub(crate) fn ensure_trash_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(seed) = self.shared.trash_dialog.borrow_mut().pending.take() else {
            return;
        };
        let read_only = self.shared.project_ui.borrow().read_only;
        let state = TrashDialogState::new();
        state.set_read_only(read_only);
        state.set_rows(seed.rows.clone());
        state.set_foreign(seed.foreign.clone());
        {
            let mut flow = self.shared.trash_dialog.borrow_mut();
            flow.session = Some(shared::TrashDialogSession {
                state: state.clone(),
            });
        }

        let entity = cx.entity();
        let shared_for_close = self.shared.clone();
        open_trash_dialog(
            window,
            cx,
            seed,
            state,
            move |action, _window, cx| {
                entity.update(cx, |this, cx| this.request_trash_action(action, cx));
            },
            move |_cx| {
                shared_for_close.trash_dialog.borrow_mut().session = None;
            },
        );
    }

    /// 消费「待开的标签对话框」（M6）：与版本历史同一形态（针对**一批**存档：单选一元、多选 N 元）。
    ///
    /// 输入实体在这里建（开窗要 `Window`，轮询任务里没有）；会话带 `targets`——
    /// 换一批存档要重开（同一批再要一次只是刷新行）。
    pub(crate) fn ensure_tag_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rows) = self.shared.tag_dialog.borrow_mut().pending.take() else {
            return;
        };
        let read_only = self.shared.project_ui.borrow().read_only;
        let state =
            TagDialogState::new_batch(rows.seed.selected.clone(), rows.seed.partial.clone());
        state.set_read_only(read_only);
        state.set_options(rows.seed.options.clone());
        let name_input = cx.new(|cx| {
            gpui_kit::component::input::InputState::new(window, cx).placeholder(tr("新建标签"))
        });
        {
            let mut flow = self.shared.tag_dialog.borrow_mut();
            flow.session = Some(shared::TagDialogSession {
                targets: rows.targets.clone(),
                state: state.clone(),
            });
        }

        let entity = cx.entity();
        let shared_for_close = self.shared.clone();
        let targets = rows.targets.clone();
        let targets_for_close = targets.clone();
        let seed = rows.seed.clone();
        open_tag_dialog(
            window,
            cx,
            seed,
            state,
            name_input,
            move |event, _window, cx| {
                entity.update(cx, |this, cx| this.request_tag_action(&targets, event, cx))
            },
            move |_cx| {
                let mut flow = shared_for_close.tag_dialog.borrow_mut();
                // 只清“当前这一批”的会话：已经换成另一批时不动它（与版本历史同门口径）。
                let same = flow
                    .session
                    .as_ref()
                    .map(|session| session.targets.as_slice() == targets_for_close.as_slice())
                    .unwrap_or(false);
                if same {
                    flow.session = None;
                }
            },
        );
    }

    /// 消费「待开的同名冲突对话框」（§13.3 升级 / §13.6 分发）：与其余对话框同一形态
    /// （见 `ensure_tag_dialog`）——工作线程拦下冲突 → 事件路径落 `pending` → 本帧开窗。
    ///
    /// 覆盖 / 改名后的重入队由 `SidebarPanel::request_conflict_choice` 执行（需要项目根与
    /// 宿主刷新端口，都在面板层，不放进对话框 crate）。
    pub(crate) fn ensure_conflict_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(recovery) = self.shared.conflict_dialog.borrow_mut().pending.take() else {
            return;
        };
        let context = recovery.context;
        // 冲突类型与展示名从凭据推导：升级 = 原始请求名；分发 = 目标名（未改名时 = 全局名）。
        let (kind, conflict_name) = match &context {
            crate::services::resource_jobs::ConflictContext::Promote(req) => {
                (ConflictKind::Promote, req.name.clone())
            }
            crate::services::resource_jobs::ConflictContext::Distribute {
                global_name,
                target,
            } => (
                ConflictKind::Distribute,
                target.clone().unwrap_or_else(|| global_name.clone()),
            ),
        };
        let seed = ConflictSeed {
            kind,
            name: conflict_name.clone(),
            field: recovery.field,
        };
        let name_input = cx.new(|cx| {
            let mut state = gpui_kit::component::input::InputState::new(window, cx);
            state.set_value(conflict_name, window, cx);
            state
        });
        {
            let mut flow = self.shared.conflict_dialog.borrow_mut();
            flow.session = Some(shared::ConflictDialogSession {
                context: context.clone(),
            });
        }

        let entity = cx.entity();
        let shared_for_close = self.shared.clone();
        open_conflict_dialog(
            window,
            cx,
            seed,
            name_input,
            move |choice, _window, cx| {
                entity.update(cx, |this, cx| {
                    this.request_conflict_choice(&context, choice, cx)
                });
            },
            move |_cx| {
                shared_for_close.conflict_dialog.borrow_mut().session = None;
            },
        );
    }

    /// 消费「发布基准过期」回执：只能给父 head 分叉出新资产，或取消。
    pub(crate) fn ensure_stale_publish_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(recovery) = self.shared.stale_publish_dialog.borrow_mut().pending.take() else {
            return;
        };
        let parent_name = recovery.request.name.clone();
        let seed = analytics_resource::dialogs::stale_base::StaleBaseSeed {
            name: parent_name.clone(),
            base: recovery.base,
            head: recovery.head,
        };
        let fork_name = format!("{parent_name}-分支");
        let name_input = cx.new(|cx| {
            let mut state = gpui_kit::component::input::InputState::new(window, cx);
            state.set_value(fork_name.clone(), window, cx);
            state
        });

        let entity = cx.entity();
        let parent_version = recovery.head;
        analytics_resource::dialogs::stale_base::open_stale_base_dialog(
            window,
            cx,
            seed,
            name_input,
            move |fork_name, _window, cx| {
                entity.update(cx, |this, cx| {
                    let Some(root) = this.shared.project_root() else {
                        this.shared
                            .say_error("资产库：还没有打开项目，无法分叉".to_string(), cx);
                        return;
                    };
                    crate::services::resource_jobs::enqueue_fork_global_table_asset(
                        root,
                        parent_name.clone(),
                        parent_version,
                        fork_name.clone(),
                    );
                    this.shared.say(
                        format!("资产库：正在把「{parent_name}」分叉为「{fork_name}」…"),
                        cx,
                    );
                    this.shared.refresh_resources(cx);
                    this.shared.notify_host(cx);
                });
            },
            move |_cx| {},
        );
    }

    fn render_plugin_placeholder(&self, fg: Hsla) -> Div {
        div()
            .v_flex()
            .w_full()
            .gap_1()
            .pl_2()
            .pr_2()
            .pt_2()
            .pb_2()
            .child(
                div()
                    .h_6()
                    .pl_2()
                    .pr_2()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(tr("插件")),
            )
            .child(
                div()
                    .h_6()
                    .pl_2()
                    .pr_2()
                    .text_xs()
                    .text_color(fg)
                    .child(tr("· 插件市场（下一轮接入）")),
            )
    }
}

impl EventEmitter<BasePanelEvent> for SidebarPanel {}

impl Focusable for SidebarPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SidebarPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // M6：版本历史 / 版本 diff / 索引修复 / 回收站 / 标签四个对话框的待开数据都在这一帧消费（开窗要 `Window`）。
        self.ensure_version_dialog(window, cx);
        self.ensure_version_diff_dialog(window, cx);
        self.ensure_repair_dialog(window, cx);
        self.ensure_trash_dialog(window, cx);
        self.ensure_tag_dialog(window, cx);
        self.ensure_conflict_dialog(window, cx);
        self.ensure_stale_publish_dialog(window, cx);
        // 「在导航树中定位」（Quick Open 的 ⌥↵）在这一帧被消费：render 是权威同步点，
        // 不在事件路径上碰面板状态。发起侧已把左 Dock 切到数据源；这里不再判断面板是否在前台，
        // 因为请求一旦落在这里就应当被完成（漏掉就会「点了没反应」）。
        if let Some(object) = self.shared.take_reveal() {
            let panel = self.nav_panel.clone();
            panel.update(cx, |panel, cx| panel.reveal_ref(&object, cx));
        }
        let bg = cx.theme().colors.background;
        let fg = cx.theme().colors.foreground;
        let active = self.shared.active_left.get();
        let content: Div = match active {
            LeftPanel::Draft => self.render_scratchpad_panel(),
            LeftPanel::Database => self.render_nav_panel(),
            LeftPanel::Resources => self.render_resources_panel(cx),
            LeftPanel::Plugin => self.render_plugin_placeholder(fg),
        };
        div()
            .id("sidebar-panel")
            .role(gpui::Role::Group)
            .test_support()
            .v_flex()
            .size_full()
            .min_h_0()
            .bg(bg)
            .child(content)
    }
}

impl BasePanel for SidebarPanel {
    fn panel_name(&self) -> &'static str {
        "sidebar"
    }
}

impl ComponentPanel for SidebarPanel {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(self.shared.active_left.get().label().into())
    }

    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .child(self.shared.active_left.get().label())
    }
}

/// 注入草稿箱命令端口（装配期调用；生产入口 `WorkbenchView::init_workspace`）。
pub fn install_scratchpad_bridge(shared: &Shared, sidebar: Entity<SidebarPanel>) {
    *shared.scratchpad_bridge.borrow_mut() = Some(ScratchpadBridge {
        ensure_pump: Rc::new(move |cx: &mut App| {
            sidebar.update(cx, |panel, cx| panel.ensure_scratchpad_pump(cx));
        }),
    });
}

/// 注入资产库刷新端口（M6；装配期调用，生产入口同上）。
///
/// 归档 / 取回完成后，发起方（右栏详情、对话框回调）只有 `Shared`，
/// 刷新与轮询回填都在侧栏面板手里——这条线由端口牵，面板之间不互订。
pub fn install_resources_bridge(shared: &Shared, sidebar: Entity<SidebarPanel>) {
    *shared.resources_bridge.borrow_mut() = Some(ResourcesBridge {
        refresh: Rc::new(move |cx: &mut App| {
            sidebar.update(cx, |panel, cx| panel.request_resources_refresh(cx));
        }),
    });
}

/// 注入宿主重绘桥（装配期调用）：`Shared::notify_host` 的去处。
///
/// 为何需要它：模态层的挂载点在**宿主 render** 里，而 `cx.notify()` 只重渲染该视图
/// 子树——只通知 `Root` 的话，对话框状态激活了但层不进元素树（表现为「点了没反应」）。
///
/// **必须 `defer`，这是本条桥的硬约束**：它也会被「在编辑区自己的 update 里」发起的
/// 动作调到——典型是导航栏「＋」→ `install_editor_bridge` 的 `editor.update` →
/// `EditorPanel::request_new_connection` → `Shared::notify_host`。若桥里同步再进一次
/// 编辑区，GPUI 的 double-lease 检查会 panic（`cannot update … while it is already
/// being updated`），而那个 panic 会从**窗口过程**里 unwind 出去拿不到捕获 → abort。
/// 真机表现就是：点「新增数据源」直接 `0xc0000409`（2026-09-20 定位，见连接开发方案
/// 运行时稳定性 ㉒）。
///
/// 生产与同构测试宿主（`tests/dialog_host_layer.rs`）调的就是这一份：接线只此一处。
pub fn install_host_redraw_bridge<T: Render + 'static>(
    shared: &Shared,
    view: gpui_kit::WeakEntity<T>,
    editor: Entity<EditorPanel>,
) {
    *shared.host_redraw.borrow_mut() = Some(Rc::new(move |cx: &mut App| {
        // 每次调用先克隆句柄（闭包是 `Fn`，会被反复调）。
        let editor = editor.clone();
        let view = view.clone();
        cx.defer(move |cx| {
            editor.update(cx, |_, cx| cx.notify());
            if let Some(view) = view.upgrade() {
                view.update(cx, |_, cx| cx.notify());
            }
        });
    }));
}

/// 注入编辑区命令端口（装配期调用）。
///
/// 生产入口：`WorkbenchView::init_workspace`；与宿主同构的测试宿主（`tests/dialog_host_layer.rs`）
/// 也调本函数——接线只此一份，端口形状变化时两侧一起变。
pub fn install_editor_bridge(shared: &Shared, editor: Entity<EditorPanel>) {
    let editor_for_edit = editor.clone();
    let editor_for_new = editor.clone();
    *shared.editor_bridge.borrow_mut() = Some(EditorBridge {
        edit_connection: Rc::new(move |id: String, window: &mut Window, cx: &mut App| {
            editor_for_edit.update(cx, |panel, cx| {
                panel.request_edit_connection(id, window, cx)
            });
        }),
        new_connection: Rc::new(move |window: &mut Window, cx: &mut App| {
            editor_for_new.update(cx, |panel, cx| panel.request_new_connection(window, cx));
        }),
        // 属性面板已升为中央 Dock 独立 tab（`Shared::show_properties` → `open_property`），
        // 不再经编辑区桥；`EditorBridge` 不再带 show_properties 字段。
        // 搜索结果同样已升为中央 Dock 独立 tab（「搜索: query」，2026-10-10 VSCode 对齐）：
        // `Shared::show_scratchpad_search` 直接存 `Shared::scratchpad_search` 并 notify_host，
        // 由 `WorkbenchView::render` 惰性建面板（`ensure_search_results_panel`），不再走编辑区桥。
        // 冲突 Diff 状态也已归 `Shared::scratchpad_diff`（见 `show_scratchpad_diff`），不经本桥。
    });
}
