//! 右侧边栏面板：洞察 / Mock 生成 / 历史。
//!
//! 自 `panels.rs` 纯位移迁出（无语义改动）。Mock 与洞察的视图与状态分别由
//! `mock` / `insight` crate 自持，本面板只负责构造期创建实体、注入宿主桥与登记句柄。

use std::rc::Rc;

use gpui_kit::EventEmitter;
use gpui_kit::base::StyledExt;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::button::Button;
use gpui_kit::component::dock::PanelEvent as BasePanelEvent;
use gpui_kit::component::dock::{BasePanel, Panel as ComponentPanel};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::*;
use shared::i18n::tr;

use crate::view::RightPanel;
use insight::InsightView;
use mock::mock_view::MockPanel;

use analytics_resource::detail_view::{DetailActions, render_detail};

use super::{QueryRequest, Shared};

/// 右侧边栏面板：洞察 / Mock 生成 / 历史。
///
/// Mock 面板视图由 mock crate 自持（`mock::mock_view::MockPanel`，与 project / settings 同例）；
/// 本面板只负责：**构造期**创建实体、注入宿主桥（`components::mock_host`）、登记句柄。
/// 洞察与历史仍为占位视图（各自模块轮次接入）。
pub struct RightSidebarPanel {
    shared: Shared,
    focus_handle: FocusHandle,
    /// Mock 面板实体（随面板构造期创建，无 I/O；视图与状态均在 mock crate）
    mock_panel: Entity<MockPanel>,
    /// 洞察面板实体（随面板构造期创建，无 I/O；视图与状态均在 insight crate）
    insight_panel: Entity<InsightView>,
    /// 洞察面板的取数请求订阅（仅持有）
    _insight_sub: Subscription,
    /// 洞察面板的**动作类**请求订阅（下钻 / Schema 导出；仅持有）
    _insight_actions_sub: Subscription,
    /// 洞察面板的**全量确认弹窗**订阅（`subscribe_in` 要窗口；仅持有）
    _insight_dialog_sub: Subscription,
    /// 规则管理对话框的取数 / 写库请求订阅（仅持有）
    _rules_sub: Subscription,
    /// 审计面板实体（C6f）：视图与状态在 `panels::audit_view`（定桶 / 翻页 / 读一页）
    audit_panel: Entity<crate::panels::audit_view::AuditView>,
}

impl RightSidebarPanel {
    // ===== 真面板化访问器：右 dock 模块 tab 薄壳取内层实体 =====

    /// 洞察视图实体（`right_tabs::InsightPanelTab` 持有）。
    pub(crate) fn insight_entity(&self) -> Entity<InsightView> {
        self.insight_panel.clone()
    }

    /// Mock 面板实体（`right_tabs::MockPanelTab` 持有）。
    pub(crate) fn mock_entity(&self) -> Entity<MockPanel> {
        self.mock_panel.clone()
    }

    /// 审计视图实体（`audit_view::AuditPanelTab` 持有）。
    pub(crate) fn audit_entity(&self) -> Entity<crate::panels::audit_view::AuditView> {
        self.audit_panel.clone()
    }

    pub fn new(shared: Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // 构造期创建 Mock 面板实体（不触 I/O）：导航右键定向导入结构需要在事件路径
        // 拿到句柄，懒创建（首帧 render）会让「先右键、后面板尚未渲染」的路径丢目标。
        let host = crate::components::mock_host::build_host(&shared);
        let mock_panel = cx.new(|cx| MockPanel::new(host, cx));
        *shared.mock_panel.borrow_mut() = Some(mock_panel.downgrade());

        // 洞察面板：同样构造期创建 + 登记句柄（右键入口要在事件路径拿到它，
        // 懒创建会让「先右键、后面板尚未渲染」的路径丢目标）。
        let insight_panel = cx.new(InsightView::new);
        *shared.insight_panel.borrow_mut() = Some(insight_panel.downgrade());
        // 事件接缝与取数都在 insight crate（`insight::jobs`）：面板发「请加载这个目标」，
        // 后台跑完回填。宿主只提供「项目根在哪」——`Shared` 不可跨线程，
        // 闭包在**提交时**才解析，结果以所有权数据交给任务。
        let root_shared = shared.clone();
        let task_shared = shared.clone();
        let insight_task_registrar: insight::jobs::TaskRegistrar =
            Rc::new(move |title, task, cx| {
                task_shared.task_center.register(title.to_string(), task);
                task_shared.notify_host(cx);
            });
        let _insight_sub = insight::jobs::attach_with_task_registrar(
            &insight_panel,
            cx,
            move || {
                root_shared
                    .project
                    .borrow()
                    .as_ref()
                    .map(|session| session.root.clone())
            },
            Some(insight_task_registrar),
        );
        // 动作类事件（下钻 / Schema 导出）要窗口（系统保存对话框）与工作台状态：
        // 落在宿主侧（`components::insight_actions`）——与上面的取数订阅各收各的事件。
        let _insight_actions_sub =
            crate::components::insight_actions::attach(&insight_panel, &shared, cx);
        // 全量统计确认弹窗（`subscribe_in` 需要窗口）+ 装配洞察偏好（设置 → 面板 + 引擎）。
        let _insight_dialog_sub =
            crate::components::insight_actions::attach_dialogs(&insight_panel, &shared, window, cx);
        crate::components::insight_actions::apply_insight_prefs(&shared, cx);
        // 规则管理对话框（Phase 2.3）：同一套后台形态，同一个项目根提供者。
        // 取数 / 写库 / 新建 / 打开规则文件都在 insight crate 的接缝里。
        let rules_shared = shared.clone();
        let _rules_sub = insight::jobs::attach_rules(&insight_panel, cx, move || {
            rules_shared
                .project
                .borrow()
                .as_ref()
                .map(|session| session.root.clone())
        });

        // 审计面板要先拿到共享态（`shared` 会被 `Self` 持有，后面再 clone 就是 moved value）
        let audit_panel = {
            let audit_shared = shared.clone();
            cx.new(move |cx| crate::panels::audit_view::AuditView::new(audit_shared, cx))
        };
        Self {
            shared,
            focus_handle: cx.focus_handle(),
            mock_panel,
            insight_panel,
            _insight_sub,
            _insight_actions_sub,
            _insight_dialog_sub,
            _rules_sub,
            audit_panel,
        }
    }

    /// M8：洞察面板——视图与状态在 insight crate（`insight::InsightView`），
    /// 本面板只做「转发渲染」 + 同步项目开关。
    fn render_insight_panel(&mut self, cx: &mut Context<Self>) -> Div {
        // 项目可能随时被打开 / 切换 / 关闭：**渲染是权威同步点**（对齐 `apply_*_mode` 的口径），
        // 面板据此显示「未打开项目」提示（Phase 2 接入规则管理后也会约束 ⚙）。
        // `set_project_open` 只在值变化时 notify，不会触发渲染循环。
        let open = self.shared.project.borrow().is_some();
        self.insight_panel
            .update(cx, |panel, cx| panel.set_project_open(open, cx));
        let panel = self.insight_panel.clone();
        div().v_flex().size_full().min_h_0().child(panel)
    }

    /// M7：Mock 生成面板——视图与状态在 mock crate（`mock::mock_view::MockPanel`），
    /// 本面板只做「转发渲染」。
    fn render_mock_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let panel = self.mock_panel.clone();
        let _ = cx;
        div().v_flex().size_full().min_h_0().child(panel)
    }

    /// M6：存档详情——视图在 `analytics_resource` crate（`detail_view::render_detail`），
    /// 数据取左侧资产库面板的选中项；本面板只做转发渲染与空态。
    ///
    /// 选中变化能刷到这里，靠**宿主侧的观察**（`init_workspace` 观察资产库面板实体 →
    /// 唤醒本面板）——面板之间不直接互相订阅，跨 crate 的视图也无从知道对方存在。
    fn render_archive_detail(&mut self, cx: &mut Context<Self>) -> Div {
        let detail = self
            .shared
            .resources_panel
            .borrow()
            .as_ref()
            .and_then(|panel| panel.upgrade())
            .and_then(|panel| panel.read(cx).selected_detail().cloned());
        match detail {
            Some(detail) => {
                // 动作接线：宿主端口在**这一层**注入（面板不认识服务层），
                // 项目只读随 `Shared` 实时取（不缓进快照——它是窗口级状态）。
                let read_only = self.shared.project_ui.borrow().read_only;
                // 选集同理实时取：详情只显示焦点行，但「移动…」动的是整集（与右键同口径）。
                let selected_ids = {
                    let panel = self
                        .shared
                        .resources_panel
                        .borrow()
                        .as_ref()
                        .and_then(|panel| panel.upgrade());
                    panel
                        .map(|panel| panel.read(cx).selected_ids())
                        .unwrap_or_default()
                };
                let selected_version = self
                    .shared
                    .detail_version
                    .borrow()
                    .as_ref()
                    .filter(|(id, _)| *id == detail.id)
                    .map(|(_, version)| *version);
                let actions = DetailActions {
                    host: crate::components::resource_host::build_host(&self.shared),
                    read_only,
                    selected_ids,
                    selected_version,
                };
                // 版本时间线选中态与归档 tab 同一套（状态在 `Shared`，重绘通知本面板）。
                let selection = crate::components::resource_host::version_selection(
                    &self.shared,
                    &detail.id,
                    cx.entity(),
                );
                div().v_flex().size_full().min_h_0().child(render_detail(
                    &detail,
                    Some(actions),
                    &selection,
                    cx,
                ))
            }
            None => self.render_archive_detail_empty(cx),
        }
    }

    /// 详情空态：说的是"去哪儿选"，不是一句"无数据"。
    fn render_archive_detail_empty(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().colors.muted_foreground;
        div()
            .v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .child(div().text_sm().text_color(muted).child(tr("未选中存档")))
            .child(
                div()
                    .px_4()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("在左侧「资产库」选中一行，这里显示它的归档凭证")),
            )
    }

    /// 历史面板（M7 F-8b）：面板实体归 `rds-app`（它认识 `editor_ui`），工作台只摆位。
    ///
    /// 重放 = **在中央编辑器打开**（不替用户执行：写语句可能就在历史里），"开文档"是宿主的
    /// 事，所以每帧把重放口递给工厂；工厂首次建面板时收下（面板自己的选择集 / 筛选条件
    /// 因此在跨帧之间保得住）。未装配工厂 → 空态，不 panic。
    fn render_history_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let replay: crate::editor_seam::HistoryReplay = {
            let shared = self.shared.clone();
            std::rc::Rc::new(move |sql: &str, conn: Option<&str>, app: &mut gpui::App| {
                shared.request_query(QueryRequest {
                    conn_id: conn.map(str::to_string),
                    sql: sql.to_string(),
                    // 打开即就绪，但不替用户执行（历史里什么都有，包括写语句）
                    run: false,
                });
                shared.notify_host(app);
            })
        };
        let content: AnyElement = match self.shared.history_panel() {
            Some(factory) => factory(replay, window, cx),
            None => div()
                .v_flex()
                .size_full()
                .min_h_0()
                .p_4()
                .text_xs()
                .text_color(cx.theme().colors.muted_foreground)
                .child("历史面板未装配（宿主未接入编辑器）")
                .into_any_element(),
        };
        div().v_flex().size_full().min_h_0().child(content)
    }

    /// 数据对象（右侧栏形态）：只读 `Shared::data_objects` 缓存。
    ///
    /// 取数在右 dock 面板构造时做（事件路径）；这里若再调 `collect` 就是每帧 I/O，
    /// 所以两处共用一份缓存，形态不同、口径同一份。
    fn render_data_objects(&mut self, cx: &mut Context<Self>) -> Div {
        let objects = self.shared.data_objects.borrow().clone();
        let fg = cx.theme().colors.foreground;
        let muted = cx.theme().colors.muted_foreground;
        let danger = cx.theme().colors.danger;
        let border = cx.theme().colors.border;

        let mut list = div().v_flex().flex_1().min_h_0().overflow_y_scrollbar();
        for object in &objects {
            let state_color = if object.mounted { muted } else { danger };
            list = list.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(border)
                    .opacity(if object.mounted { 1.0 } else { 0.55 })
                    .child(
                        div()
                            .text_sm()
                            .flex_1()
                            .min_w_0()
                            .text_color(fg)
                            .child(object.name.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .flex_none()
                            .text_color(state_color)
                            .child(if object.mounted { "已挂载" } else { "未挂载" }),
                    ),
            );
        }
        if objects.is_empty() {
            list = list.child(
                div()
                    .px_3()
                    .py_6()
                    .text_sm()
                    .text_color(muted)
                    .child("还没有可用的数据对象：先连一个数据源，或跑一次查询。"),
            );
        }
        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .px_3()
                    .py_2()
                    .text_sm()
                    .text_color(fg)
                    .child(tr("数据对象")),
            )
            .child(list)
    }
}

impl EventEmitter<BasePanelEvent> for RightSidebarPanel {}

impl Focusable for RightSidebarPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for RightSidebarPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().colors.background;
        let active = self.shared.active_right.get();
        // 各分支自己取色：Mock 分支要 `&mut cx`（创建输入框 / 取实体句柄），
        // 不能先 `let fg = cx.theme()…` 把 `cx` 借出去。
        let content: Div = match active {
            RightPanel::Insight => self.render_insight_panel(cx),
            RightPanel::Mock => self.render_mock_panel(cx),
            RightPanel::History => self.render_history_panel(window, cx),
            RightPanel::Archive => self.render_archive_detail(cx),
            RightPanel::DataObjects => self.render_data_objects(cx),
            RightPanel::Audit => div()
                .v_flex()
                .size_full()
                .min_h_0()
                .child(self.audit_panel.clone()),
        };
        div()
            .id("right-sidebar-panel")
            .role(gpui::Role::Group)
            .test_support()
            .v_flex()
            .size_full()
            .min_h_0()
            .bg(bg)
            .child(content)
    }
}

impl BasePanel for RightSidebarPanel {
    fn panel_name(&self) -> &'static str {
        "right_sidebar"
    }
}

impl ComponentPanel for RightSidebarPanel {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(self.shared.active_right.get().label().into())
    }

    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .child(self.shared.active_right.get().label())
    }

    /// M7：Mock 面板标题栏不再放工具栏按钮（2026-10-18 对齐原型）：
    /// 「＋ 新增 Mock 表 / ⇄ 引用结构 / ▦ 新增场景 / ⟳ 刷新」全部迁到**面板内工具栏**
    /// （标题栏下方一排，mock_view 渲染）。标题栏只留标题——TabBar 样式下
    /// `toolbar_buttons` 仍是唯一可靠的挂点（`title_suffix` 渲染两遍），
    /// 只是本轮起没有需要挂在这里的动作了。
    fn toolbar_buttons(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Vec<Button>> {
        None
    }
}
