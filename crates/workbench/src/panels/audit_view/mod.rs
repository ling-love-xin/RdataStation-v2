//! 审计面板（C6f）：把 `audit.sql` / `audit.conn` / `tunnel_audit` / `plugin_*` 四个桶摊成一页可读的事件流。
//!
//! 口径：
//! - **只读**：面板不写任何审计（写点在引擎，C6a–C6d 已就位）；
//! - 读盘发生在 `refresh`（事件路径：切桶 / 翻页 / 点刷新），`render` 只读状态；
//! - 审计库未初始化 → 如实显示原因（与 C6c 的 `load_audit` 同口径，不装成「0 条」）；
//! - 可测逻辑全在 `pure`（`AuditState` + 纯格式化），本文件只做视图与端口实现。

use std::rc::Rc;

use gpui_kit::EventEmitter;
use gpui_kit::base::StyledExt;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dock::PanelEvent as BasePanelEvent;
use gpui_kit::component::dock::{BasePanel, Panel as ComponentPanel, PanelControl};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::*;
use shared::i18n::tr;

use crate::view::RightPanel;

use super::Shared;

mod pure;
pub use pure::{
    AuditPageView, AuditPort, AuditRequest, AuditRowView, AuditState, BucketTab, LevelFloor,
    TimeWindow, event_line,
};

/// 等级下限 → 库侧 `level_min`（`All` = 不过滤）。
///
/// 映射只在这一处：`pure` 不依赖 store crate，UI 只表达"下限"，级别到 SQL 的
/// 翻译（含"必须展开成显式列表、不能按文本比较"）留在 `store`。
fn level_for(floor: LevelFloor) -> Option<engine::services::audit_read::LogLevel> {
    use engine::services::audit_read::LogLevel;
    match floor {
        LevelFloor::All => None,
        LevelFloor::Info => Some(LogLevel::Info),
        LevelFloor::Warn => Some(LogLevel::Warn),
        LevelFloor::Error => Some(LogLevel::Error),
    }
}

/// 把"最近多久"换成与落库同格式的 UTC 串。
///
/// 转换放在引擎（`audit_read::since_ago`）：那里才同时看得见落库格式 `TIMESTAMP_FMT`
/// 与库侧 `timestamp >= ?` 的字符串比较，workbench 不直接依赖 store crate。
fn since_for(window: TimeWindow) -> Option<String> {
    let seconds = window.seconds()?;
    Some(engine::services::audit_read::since_ago(seconds))
}

/// 真端口：`load_audit` → `AuditPageView`
///
/// 事件路径跑在 GPUI 主线程（非 tokio 上下文）：优先借用应用全局 runtime 句柄
/// （`plugin::runtime_handle`，与插件管理页的操作记录同一套做法），没有就建一个
/// current-thread runtime——审计读本地 SQLite，一次几毫秒，不必走后台线程。
pub struct EngineAuditPort;

impl AuditPort for EngineAuditPort {
    fn load(&self, request: &AuditRequest) -> Result<AuditPageView, String> {
        let mut query = engine::services::audit_read::AuditQuery::new(request.bucket.bucket());
        query.page = request.page;
        query.page_size = request.page_size;
        // 关键词交给库侧 LIKE（message / target / fields 三列，C6h 已扩）
        query.keyword = request.keyword.clone();
        // 时间窗 → `since`（`timestamp >= ?`；格式与落库同源才可比）
        query.since = since_for(request.within);
        // 等级下限 → `level >= ?`（store 展开成显式列表；字典序不可用）
        query.level_min = level_for(request.level);
        let page = block_on(engine::services::audit_read::load_audit(&query))?;
        Ok(AuditPageView {
            rows: page
                .events
                .iter()
                .map(|event| AuditRowView {
                    text: event_line(event),
                    // 摘要被 `event_line` 截到 60 字符；全文走这里，展开才看
                    detail: event.detail.clone(),
                    // 可定位连接：只认结构化 `conn`（主体可能是会话引用，定位不了）
                    conn: event.conn.clone(),
                    alert: event.is_alert,
                })
                .collect(),
            total: page.total,
            page: page.page,
            total_pages: page.total_pages,
        })
    }

    fn version(&self) -> Option<usize> {
        // 已落库批次数：不查库、不加锁（`AtomicUsize` 读一次）
        engine::services::audit_read::version()
    }
}

fn block_on<F>(future: F) -> Result<engine::services::audit_read::AuditPage, String>
where
    F: std::future::Future<Output = Result<engine::services::audit_read::AuditPage, String>>,
{
    if let Some(handle) = plugin::runtime_handle() {
        return handle.block_on(future);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("运行时错误: {error}"))?;
    runtime.block_on(future)
}

/// 审计事件视图（自持状态；面板壳只转发）
pub struct AuditView {
    /// 共享态：只借一处 `nav_panel`（「在导航中定位」要把事件记的连接交给树）
    shared: Shared,
    state: AuditState,
    port: Rc<dyn AuditPort>,
    /// 版本轮询泵（1 s 一拍；面板还活着就一直在）
    pump: Option<Task<()>>,
    /// 筛选输入框（懒建：首次渲染时建，Enter 提交）
    search_input: Option<Entity<InputState>>,
    search_sub: Option<Subscription>,
}

/// 轮询节拍：日志消费是"每 100 条或每 1 秒"批量提交，1 s 正好对齐一拍。
const PUMP_INTERVAL: std::time::Duration = std::time::Duration::from_millis(1000);

impl AuditView {
    pub fn new(shared: Shared, cx: &mut Context<Self>) -> Self {
        let mut view = Self::with_port(shared, Rc::new(EngineAuditPort), cx);
        view.ensure_pump(cx);
        view
    }

    /// 换端口（测试用：不碰真实审计库）
    pub fn with_port(shared: Shared, port: Rc<dyn AuditPort>, cx: &mut Context<Self>) -> Self {
        let mut state = AuditState::default();
        state.refresh(port.as_ref());
        cx.notify();
        Self {
            shared,
            state,
            port,
            pump: None,
            search_input: None,
            search_sub: None,
        }
    }

    /// 懒建筛选输入框：Enter 才提交过滤（逐字不查库，见 `AuditState::set_keyword_input`）
    fn ensure_search_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(input) = &self.search_input {
            return input.clone();
        }
        // 输入框是独立实体：变更事件从它发出，我们只读 value()（与搜索面板同范式）
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("筛选：事件名 / 连接 id / 明细（回车生效）"))
        });
        let sub = cx.subscribe_in(
            &input,
            window,
            move |this: &mut Self, _input, event: &InputEvent, _window, cx| match event {
                InputEvent::Change => {
                    if let Some(input) = this.search_input.as_ref() {
                        let value = input.read(cx).value().to_string();
                        this.state.set_keyword_input(&value);
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } if this.state.apply_keyword(this.port.as_ref()) => {
                    cx.notify();
                }
                _ => {}
            },
        );
        self.search_input = Some(input.clone());
        self.search_sub = Some(sub);
        input
    }

    fn clear_keyword(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.clear_keyword(self.port.as_ref()) {
            cx.notify();
        }
        // 输入框文字也要跟着清（状态里已清，实体是独立副本）
        if let Some(input) = self.search_input.as_ref() {
            input.update(cx, |state, cx| {
                state.set_value("", window, cx);
            });
        }
    }

    /// 起版本轮询（构造时一次）：数据源版本变了才重读，没变什么都不做
    fn ensure_pump(&mut self, cx: &mut Context<Self>) {
        if self.pump.is_some() {
            return;
        }
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        self.pump = Some(cx.spawn(async move |_this, cx| {
            loop {
                executor.timer(PUMP_INTERVAL).await;
                let alive = weak
                    .update(cx, |this, cx| {
                        if this.state.poll(this.port.as_ref()) {
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        }));
    }

    fn select_bucket(&mut self, bucket: BucketTab, cx: &mut Context<Self>) {
        if self.state.select_bucket(bucket, self.port.as_ref()) {
            cx.notify();
        }
    }

    /// 换时间窗（"最近多久"）：同一个空转，换了回第 1 页重读
    fn select_window(&mut self, window: TimeWindow, cx: &mut Context<Self>) {
        if self.state.select_window(window, self.port.as_ref()) {
            cx.notify();
        }
    }

    /// 换等级下限（"只看问题"）：同一档空转，换了回第 1 页重读
    fn select_level(&mut self, level: LevelFloor, cx: &mut Context<Self>) {
        if self.state.select_level(level, self.port.as_ref()) {
            cx.notify();
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.state.refresh(self.port.as_ref()) {
            cx.notify();
        }
    }

    /// 本页 → 剪贴板（CSV）。空页不写剪贴板：那会把上一次复制的内容留着，
    /// 用户以为"复制成功了"。
    fn copy_page_csv(&mut self, cx: &mut Context<Self>) {
        let csv = self.state.page_csv();
        if csv.is_empty() {
            *self.shared.notice.borrow_mut() = Some(tr("本页没有审计事件可复制").to_string());
            cx.notify();
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(csv));
        let rows = self.state.data().rows.len();
        *self.shared.notice.borrow_mut() = Some(format!("已复制本页 {rows} 条（CSV）"));
        cx.notify();
    }

    fn next_page(&mut self, cx: &mut Context<Self>) {
        if self.state.next_page(self.port.as_ref()) {
            cx.notify();
        }
    }

    fn prev_page(&mut self, cx: &mut Context<Self>) {
        if self.state.prev_page(self.port.as_ref()) {
            cx.notify();
        }
    }

    /// 点一行：展开/收起该行明细（摘要截断后唯一的全文出口）
    fn toggle_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.state.toggle_row(index) {
            cx.notify();
        }
    }

    /// 「在导航中定位」：把这条事件记的连接交给导航树（展开 + 选中 + 滚进视口）。
    ///
    /// 导航面板可能没装配（面板已销毁 / 未挂左栏）——那种情况**不装作跳过去了**：
    /// 面板壳只提示一句。连接 id 来自 `AuditEventView::conn`（结构化字段），
    /// 不是从主体那串猜出来的。
    fn reveal_conn(&mut self, conn: &str, cx: &mut Context<Self>) {
        let nav = self
            .shared
            .nav_panel
            .borrow()
            .clone()
            .and_then(|weak| weak.upgrade());
        match nav {
            Some(nav) => {
                nav.update(cx, |nav, cx| nav.reveal_connection(conn, cx));
            }
            None => {
                *self.shared.notice.borrow_mut() =
                    Some(tr("导航面板未打开，无法定位到该连接").to_string());
                cx.notify();
            }
        }
    }

    /// 「只看此连接」：把事件记的连接当筛选词提交（与手输同一个口径）。
    fn filter_conn(&mut self, conn: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.filter_conn(conn, self.port.as_ref()) {
            // 输入框是独立副本：状态改了要同步回显（否则按钮/清空看不到）
            if let Some(input) = self.search_input.as_ref() {
                input.update(cx, |state, cx| {
                    state.set_value(conn.trim(), window, cx);
                });
            }
            cx.notify();
        }
    }

    /// 外部（面板壳）拿状态做断言/联动
    pub fn state(&self) -> &AuditState {
        &self.state
    }
}

impl Render for AuditView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 先建/取输入框（要 `&mut Context`），再借主题色：顺序反了会撞 E0502
        let search_input = self.ensure_search_input(window, cx);
        let theme = cx.theme();
        let muted = theme.colors.muted_foreground;
        let danger = theme.colors.danger;
        let foreground = theme.colors.foreground;
        let bucket = self.state.bucket();

        // 桶切换 + 刷新：一行放完（右栏窄，不占第二行）
        let header = div()
            .h_flex()
            .items_center()
            .gap_1()
            .px(rems(workbench_shell::ui::PANEL_PADDING))
            .py_1()
            .border_b_1()
            .border_color(theme.colors.border)
            .children(BucketTab::ALL.into_iter().map(|tab| {
                let entity = cx.entity();
                let button = Button::new(SharedString::from(format!("audit-tab-{}", tab.label())))
                    .small()
                    .debug_selector({
                        let code = tab.label();
                        move || format!("audit-tab-{code}")
                    })
                    .label(tab.label())
                    .on_click(move |_, _window, app| {
                        entity.update(app, |view, cx| view.select_bucket(tab, cx));
                    });
                if tab == bucket {
                    button.primary()
                } else {
                    button.ghost()
                }
            }))
            .child({
                let entity = cx.entity();
                Button::new("audit-refresh")
                    .ghost()
                    .small()
                    .debug_selector(|| "audit-refresh".to_string())
                    .label(tr("刷新"))
                    .on_click(move |_, _window, app| {
                        entity.update(app, |view, cx| view.refresh(cx));
                    })
            })
            .child({
                let entity = cx.entity();
                Button::new("audit-copy-csv")
                    .ghost()
                    .small()
                    .debug_selector(|| "audit-copy-csv".to_string())
                    .label(tr("复制本页"))
                    .on_click(move |_, _window, app| {
                        entity.update(app, |view, cx| view.copy_page_csv(cx));
                    })
            });

        // 时间窗：只留 4 个短按钮（右栏窄）；不选时间就别给"共 N 条"造成错觉
        let window = self.state.window();
        let window_row = div()
            .h_flex()
            .items_center()
            .gap_1()
            .px(rems(workbench_shell::ui::PANEL_PADDING))
            .py_1()
            .border_b_1()
            .border_color(theme.colors.border)
            .children(TimeWindow::ALL.into_iter().map(|candidate| {
                let entity = cx.entity();
                let button = Button::new(SharedString::from(format!(
                    "audit-window-{}",
                    candidate.label()
                )))
                .small()
                .debug_selector({
                    let code = candidate.label();
                    move || format!("audit-window-{code}")
                })
                .label(candidate.label())
                .on_click(move |_, _window, app| {
                    entity.update(app, |view, cx| view.select_window(candidate, cx));
                });
                if candidate == window {
                    button.primary()
                } else {
                    button.ghost()
                }
            }));

        // 等级下限：拦截/写失败一眼捞出来（审计通道把拦截记 WARN、失败记 ERROR）
        let level = self.state.level();
        let level_row = div()
            .h_flex()
            .items_center()
            .gap_1()
            .px(rems(workbench_shell::ui::PANEL_PADDING))
            .py_1()
            .border_b_1()
            .border_color(theme.colors.border)
            .children(LevelFloor::ALL.into_iter().map(|candidate| {
                let entity = cx.entity();
                let button = Button::new(SharedString::from(format!(
                    "audit-level-{}",
                    candidate.label()
                )))
                .small()
                .debug_selector({
                    let code = candidate.label();
                    move || format!("audit-level-{code}")
                })
                .label(candidate.label())
                .on_click(move |_, _window, app| {
                    entity.update(app, |view, cx| view.select_level(candidate, cx));
                });
                if candidate == level {
                    button.primary()
                } else {
                    button.ghost()
                }
            }));

        // 筛选行：输入框 + 清空（Enter 生效；空过滤时清空按钮不占位）
        let has_text = !self.state.keyword_input().is_empty();
        let has_filter = !self.state.applied_keyword().is_empty();
        let mut search_row = div()
            .h_flex()
            .items_center()
            .gap_1()
            .px(rems(workbench_shell::ui::PANEL_PADDING))
            .py_1()
            .border_b_1()
            .border_color(theme.colors.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&search_input).w_full()),
            );
        if has_text || has_filter {
            let entity = cx.entity();
            search_row = search_row.child(
                Button::new("audit-clear-filter")
                    .ghost()
                    .small()
                    .debug_selector(|| "audit-clear-filter".to_string())
                    .label(tr("清空"))
                    .on_click(move |_, window, app| {
                        entity.update(app, |view, cx| view.clear_keyword(window, cx));
                    }),
            );
        }

        // 分页行：文案由纯函数给（夹取与文案同源）
        let pager = div()
            .h_flex()
            .items_center()
            .gap_1()
            .px(rems(workbench_shell::ui::PANEL_PADDING))
            .py_1()
            .border_b_1()
            .border_color(theme.colors.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(muted)
                    .text_ellipsis()
                    .child(SharedString::from(self.state.pager_text())),
            )
            .child({
                let entity = cx.entity();
                Button::new("audit-prev")
                    .ghost()
                    .small()
                    .debug_selector(|| "audit-prev".to_string())
                    .label(tr("上一页"))
                    .on_click(move |_, _window, app| {
                        entity.update(app, |view, cx| view.prev_page(cx));
                    })
            })
            .child({
                let entity = cx.entity();
                Button::new("audit-next")
                    .ghost()
                    .small()
                    .debug_selector(|| "audit-next".to_string())
                    .label(tr("下一页"))
                    .on_click(move |_, _window, app| {
                        entity.update(app, |view, cx| view.next_page(cx));
                    })
            });

        // 列表：失败说原因、空页说实话（两者不共用一句话）
        let body: AnyElement = if let Some(error) = self.state.error() {
            div()
                .px(rems(workbench_shell::ui::PANEL_PADDING))
                .py_2()
                .text_xs()
                .text_color(danger)
                .debug_selector(|| "audit-error".to_string())
                .child(SharedString::from(error.to_string()))
                .into_any_element()
        } else if self.state.data().rows.is_empty() {
            div()
                .px(rems(workbench_shell::ui::PANEL_PADDING))
                .py_2()
                .text_xs()
                .text_color(muted)
                .debug_selector(|| "audit-empty".to_string())
                .child(SharedString::from(format!(
                    "{} · {}",
                    bucket.label(),
                    self.state.empty_text()
                )))
                .into_any_element()
        } else {
            let expanded = self.state.expanded();
            // 逐行建元素：展开行在摘要下面补一块**不截断**的明细
            let mut row_elements: Vec<AnyElement> = Vec::new();
            for (index, row) in self.state.data().rows.iter().enumerate() {
                // 醒目事件（拦截 / 待确认 / 重连耗尽）用 danger 色：一眼能扫到
                let color = if row.alert { danger } else { foreground };
                let entity = cx.entity();
                let is_expanded = expanded == Some(index);
                let mut label = div()
                    .id(SharedString::from(format!("audit-row-{index}")))
                    .px(rems(workbench_shell::ui::PANEL_PADDING))
                    .py_0p5()
                    .text_xs()
                    .cursor_pointer()
                    .text_color(color)
                    .debug_selector({
                        let i = index;
                        move || format!("audit-row-{i}")
                    })
                    .on_click(move |_, _window, app| {
                        entity.update(app, |view, cx| view.toggle_row(index, cx));
                    });
                // 收起时保持单行（末尾省略号即"还有更多，点开看全文"）
                if !is_expanded {
                    label = label.text_ellipsis();
                }
                row_elements.push(
                    label
                        .child(SharedString::from(row.text.clone()))
                        .into_any_element(),
                );
                if is_expanded {
                    // 记到连接的这条事件：给一个「在导航中定位」的出口
                    // （看到 `P_x` 被拒，下一步就是去看那个连接是什么）。
                    if let Some(conn) = self.state.conn_at(index).map(str::to_string) {
                        let entity = cx.entity();
                        let filter_entity = cx.entity();
                        let filter_conn = conn.clone();
                        row_elements.push(
                            div()
                                .id(SharedString::from(format!("audit-reveal-row-{index}")))
                                .h_flex()
                                .items_center()
                                .gap_1()
                                .px(rems(workbench_shell::ui::PANEL_PADDING))
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "audit-reveal-{index}"
                                    )))
                                    .ghost()
                                    .small()
                                    .debug_selector({
                                        let i = index;
                                        move || format!("audit-reveal-{i}")
                                    })
                                    .label(tr("在导航中定位"))
                                    .on_click(
                                        move |_, _window, app| {
                                            let conn = conn.clone();
                                            entity.update(app, |view, cx| {
                                                view.reveal_conn(&conn, cx)
                                            });
                                        },
                                    ),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "audit-conn-filter-{index}"
                                    )))
                                    .ghost()
                                    .small()
                                    .debug_selector({
                                        let i = index;
                                        move || format!("audit-conn-filter-{i}")
                                    })
                                    .label(tr("只看此连接"))
                                    .on_click(
                                        move |_, window, app| {
                                            let conn = filter_conn.clone();
                                            filter_entity.update(app, |view, cx| {
                                                view.filter_conn(&conn, window, cx)
                                            });
                                        },
                                    ),
                                )
                                .into_any_element(),
                        );
                    }
                    row_elements.push(
                        div()
                            .id(SharedString::from(format!("audit-detail-{index}")))
                            .px(rems(workbench_shell::ui::PANEL_PADDING))
                            .pb_1()
                            .text_xs()
                            .text_color(muted)
                            .debug_selector({
                                let i = index;
                                move || format!("audit-detail-{i}")
                            })
                            .child(SharedString::from(row.detail.clone()))
                            .into_any_element(),
                    );
                }
            }
            div()
                .id("audit-rows")
                .v_flex()
                .w_full()
                .min_h_0()
                .flex_1()
                .overflow_y_scroll()
                .children(row_elements)
                .into_any_element()
        };

        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .debug_selector(|| "audit-panel".to_string())
            .child(header)
            .child(window_row)
            .child(level_row)
            .child(search_row)
            .child(pager)
            .child(body)
    }
}

// ===== Dock 面板壳（薄壳：只转发 + 活动栏同步）=====

pub struct AuditPanelTab {
    shared: Shared,
    focus_handle: FocusHandle,
    view: Entity<AuditView>,
}

impl AuditPanelTab {
    /// 内层视图实体由 `RightSidebarPanel` 构造期创建（与历史面板同构：
    /// 事件路径（活动栏点击）要先能拿到它，懒创建会丢第一拍）。
    pub fn new(shared: Shared, view: Entity<AuditView>, cx: &mut Context<Self>) -> Self {
        Self {
            shared,
            focus_handle: cx.focus_handle(),
            view,
        }
    }

    pub fn view(&self) -> &Entity<AuditView> {
        &self.view
    }
}

impl EventEmitter<BasePanelEvent> for AuditPanelTab {}

impl Focusable for AuditPanelTab {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for AuditPanelTab {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .child(self.view.clone())
    }
}

impl BasePanel for AuditPanelTab {
    fn panel_name(&self) -> &'static str {
        "audit"
    }

    fn closable(&self, _cx: &App) -> bool {
        true
    }

    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        if active {
            let shared = self.shared.clone();
            shared.active_right.set(RightPanel::Audit);
            shared.notify_host(cx);
        }
    }
}

impl ComponentPanel for AuditPanelTab {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        None
    }

    fn request_close(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::dock::CloseRequest {
        self.shared.close_right_panel(RightPanel::Audit, cx);
        gpui_kit::component::dock::CloseRequest::Proceed
    }

    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .child(RightPanel::Audit.icon())
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(RightPanel::Audit.label()),
            )
    }

    fn zoom_control(&self, _cx: &App) -> Option<PanelControl> {
        Some(PanelControl::Menu)
    }

    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }

    fn toolbar_buttons(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Vec<Button>> {
        None
    }

    fn dropdown_menu(
        &mut self,
        menu: PopupMenu,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> PopupMenu {
        menu
    }
}
