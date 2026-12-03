// 责任: 宿主侧的血缘**独立窗口**——一张画板（卡片收起 = 表级、展开 = 字段）+ 右侧**链条栏**。
//
// 为什么是窗口不是弹窗（用户裁决 2026-12-04）：
//   1. 弹窗的 surface 宽度只认 `Dialog::props.width`（默认 448），子实体 `cx.notify()` 不重跑
//      builder，画板必然被裁；窗口没有这个约束。
//   2. 画板要能拖、能缩、能放到另一块屏——那是"一个分析视图"，不是一次确认。
//   尺寸/位置交给平台（原生标题栏：拖拽 + 最小化/最大化/关闭由系统接管），与应用主窗、设置窗同口径。
//
// 边界：
//   - 分析在 `editor-services`（`sql::lineage`），绘制在 `editor-ui`（`sql_lineage_cards`），
//     本文件只做「状态 + 交互 + 装配」；
//   - 作用域只有**选区 / 文档**：没有选区 = 整篇文档；多语句先让用户选一条（不串联）；
//   - **多实例**：同一个文档里可能有多段结果集查询，每次点「血缘」新开一扇窗，互不干扰；
//   - 画板坐标由层号算死（`sql_lineage_cards::layout`），缩放是**重排式**（`Metrics` 整体乘 zoom），
//     图比视口大就出双轴滚动条——不缩放坐标、不裁内容；
//   - 右侧链条栏固定 20rem（可拖左边调宽），栏内独立滚动、不联动图；顶部只筛**结果集字段**，
//     点一个字段才出它的全链（树形，穿透 CTE）；
//   - 不读连接、不执行 SQL：目录是打开那一刻的快照，没有就纯静态跑。

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

use editor_model::sql_panel::{
    ChainStepView, ColumnChainView, LineageCanvasView, SqlPanelKind, SqlPanelState,
};
use editor_services::sql::{lineage, metadata::Catalog};
use editor_ui::chrome::sql_lineage_cards;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, IconName, Root, Sizable as _, TitleBar, WindowExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rds_sql::SqlDialect;
use settings::SettingsService;

/// 打开血缘窗口
///
/// `selection` 是**字符**区间（与服务口径一致；宿主负责从内核字节偏移换算）。
/// `catalog` 是会话目录快照：`None` = 未连库 / 目录没载，照样能看结构与表达式列。
pub fn open_lineage(
    _window: &mut Window,
    cx: &mut App,
    text: String,
    selection: Option<Range<usize>>,
    dialect: SqlDialect,
    catalog: Option<Catalog>,
) {
    // 原生标题栏：拖拽 / 最小化 / 最大化 / 关闭由系统接管（与主窗、设置窗同一套）
    let mut options = TitleBar::window_options();
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some("血缘".into());
    }
    options.window_min_size = Some(Size::new(px(720.0), px(480.0)));
    cx.open_window(options, move |window, cx| {
        // 界面字号与窗口材质跟着应用设置走（与其他窗口一致，不单独开后门）
        window.set_rem_size(px(SettingsService::font_size(cx)));
        SettingsService::apply_window_material(window, cx);
        let view: AnyView = cx
            .new(|cx| LineageWindow::new(text.clone(), selection.clone(), dialect, catalog.clone(), window, cx))
            .into();
        // 窗口第一层必须是 Root（对话框层 / 焦点层的宿主）
        cx.new(|cx| Root::new(view, window, cx))
    })
    .expect("打开血缘窗口");
}

/// 链条栏的默认宽度（rem）：用户口径 20rem
const SIDEBAR_REM: f32 = 20.0;
const SIDEBAR_MIN: f32 = 220.0;
const SIDEBAR_MAX: f32 = 560.0;
/// 缩放步长（一次点 +/− 变多少）
const ZOOM_STEP: f32 = 0.1;

/// 拖链条栏左缘的起始状态（payload 拿不到按下点坐标，就记在实体上）
#[derive(Clone, Copy)]
struct SidebarDrag {
    /// 按下时的指针横坐标
    x: f32,
    /// 按下时的栏宽
    width: f32,
}

/// 拖拽 payload：只用来区分「这是链条栏的拖拽」
#[derive(Clone, Copy)]
struct SidebarResize;

/// 拖拽跟手用的空视图（GPUI 要求 `on_drag` 产出一个实体）
struct DragGhost;

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// 血缘窗口的状态：输入（作用域 / 语句 / 目录）+ 画板快照 + 视野（缩放 / 链条栏）
struct LineageWindow {
    text: String,
    /// 字符区间；`None` = 整篇文档
    selection: Option<Range<usize>>,
    /// 文档里有多条语句时选中的那条（0-based）
    statement: Option<usize>,
    dialect: SqlDialect,
    catalog: Option<Catalog>,
    /// 展开的卡片下标（收起 = 表级）
    open: HashSet<usize>,
    /// 当前选中的 (卡片, 字段)：画板据此高亮，链条栏据此出树
    picked: Option<(usize, usize)>,
    /// 当前列的完整上游链条（点字段才算）
    chain: Option<Rc<ColumnChainView>>,
    /// 链条树里被折起的节点（键 = 路径）
    folded: HashSet<String>,
    /// 重排式缩放：0.5 – 2.0
    zoom: f32,
    /// 链条栏是否展开
    sidebar: bool,
    /// 链条栏宽度（px）：拖左缘改它
    sidebar_width: f32,
    /// 结果集字段的搜索/筛选框
    filter: Entity<InputState>,
    /// 正在拖链条栏
    drag: Option<SidebarDrag>,
    state: SqlPanelState,
    canvas: Option<Rc<LineageCanvasView>>,
}

impl LineageWindow {
    fn new(
        text: String,
        selection: Option<Range<usize>>,
        dialect: SqlDialect,
        catalog: Option<Catalog>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索结果集字段")
                .clean_on_escape()
        });
        // 打字就重绘清单（结果集字段可能几百个，靠它定位）
        cx.subscribe_in(
            &filter,
            window,
            |_this: &mut Self, _, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        )
        .detach();

        let mut view = Self {
            text,
            selection,
            statement: None,
            dialect,
            catalog,
            open: HashSet::new(),
            picked: None,
            chain: None,
            folded: HashSet::new(),
            zoom: 1.0,
            sidebar: true,
            sidebar_width: SIDEBAR_REM * f32::from(cx.theme().font_size),
            filter,
            drag: None,
            state: SqlPanelState::new(SqlPanelKind::Lineage, ""),
            canvas: None,
        };
        view.refresh();
        // 首屏：只展开目标卡片（结果集 / 写入表），其余收起——先看骨架，再按需展开
        if let Some(canvas) = &view.canvas {
            view.open.insert(canvas.target);
        }
        view
    }

    /// 当前输入 → 快照 + 画板
    fn compute(&self) -> SqlPanelState {
        match &self.catalog {
            Some(catalog) => lineage::lineage_panel_with(
                &self.text,
                self.selection.clone(),
                self.statement,
                self.dialect,
                catalog,
            ),
            None => lineage::lineage_panel(
                &self.text,
                self.selection.clone(),
                self.statement,
                self.dialect,
            ),
        }
    }

    fn refresh(&mut self) {
        self.state = self.compute();
        self.canvas = self
            .state
            .lineage
            .as_ref()
            .and_then(|lineage| lineage.canvas.clone())
            .map(Rc::new);
    }

    fn pick_statement(&mut self, index: usize) {
        self.statement = Some(index);
        // 换语句后旧的展开 / 选中 / 链条都在说另一条语句，全部作废
        self.open.clear();
        self.picked = None;
        self.chain = None;
        self.folded.clear();
        self.refresh();
        if let Some(canvas) = &self.canvas {
            self.open.insert(canvas.target);
        }
    }

    fn toggle_card(&mut self, card: usize) {
        if !self.open.remove(&card) {
            self.open.insert(card);
        }
    }

    /// 点字段：选中 + 算这一列的链条（链条栏一定展开，没有链条也要说明为什么）
    fn pick_field(&mut self, card: usize, field: usize) {
        let Some(name) = self
            .canvas
            .as_ref()
            .and_then(|canvas| canvas.cards.get(card))
            .and_then(|card| card.fields.get(field))
            .map(|field| field.name.clone())
        else {
            return;
        };
        self.picked = Some((card, field));
        self.folded.clear();
        self.chain = self.compute_chain(&name);
        self.sidebar = true;
    }

    fn compute_chain(&self, column: &str) -> Option<Rc<ColumnChainView>> {
        let chain = match &self.catalog {
            Some(catalog) => lineage::column_chain_with(
                &self.text,
                self.selection.clone(),
                self.statement,
                self.dialect,
                catalog,
                column,
            ),
            None => lineage::column_chain(
                &self.text,
                self.selection.clone(),
                self.statement,
                self.dialect,
                column,
            ),
        };
        chain.map(Rc::new)
    }

    fn fold(&mut self, key: String) {
        if !self.folded.remove(&key) {
            self.folded.insert(key);
        }
    }

    /// 缩放增减（重排式：卡宽/行高/间距一起变）
    fn nudge_zoom(&mut self, delta: f32) {
        self.zoom = ((self.zoom + delta) * 100.0).round() / 100.0;
        self.zoom = self.zoom.clamp(sql_lineage_cards::ZOOM_MIN, sql_lineage_cards::ZOOM_MAX);
    }

    /// 适应窗口：按 100% 的画板尺寸反算缩放，让整张图进视口（不裁、不出滚动条）
    fn fit(&mut self, viewport: Size<Pixels>, cx: &App) {
        let Some(canvas) = self.canvas.clone() else {
            return;
        };
        let full = sql_lineage_cards::layout(
            &canvas,
            &self.open,
            &sql_lineage_cards::Metrics::zoomed(cx, 1.0),
        );
        let sidebar = if self.sidebar { self.sidebar_width } else { 0.0 };
        let avail_w = (f32::from(viewport.width) - sidebar - 72.0).max(240.0);
        let avail_h = (f32::from(viewport.height) - 190.0).max(180.0);
        let zoom = (avail_w / full.width.max(1.0)).min(avail_h / full.height.max(1.0));
        self.zoom = zoom.clamp(sql_lineage_cards::ZOOM_MIN, sql_lineage_cards::ZOOM_MAX);
    }

    /// 拖链条栏左缘：往左拖变宽，往右拖变窄
    fn resize_sidebar(&mut self, from: SidebarDrag, position: Point<Pixels>) {
        let delta = f32::from(position.x) - from.x;
        self.sidebar_width = (from.width - delta).clamp(SIDEBAR_MIN, SIDEBAR_MAX);
    }

    /// 结果集字段清单（按筛选词过滤）；`None` = 没有画板
    fn result_fields(&self, query: &str) -> Option<(usize, Vec<(usize, String)>, usize)> {
        let canvas = self.canvas.as_ref()?;
        let target = canvas.target;
        let card = canvas.cards.get(target)?;
        let query = query.trim().to_lowercase();
        let matched: Vec<(usize, String)> = card
            .fields
            .iter()
            .enumerate()
            .filter(|(_, field)| {
                query.is_empty() || field.name.to_lowercase().contains(query.as_str())
            })
            .map(|(index, field)| (index, field.name.clone()))
            .collect();
        Some((target, matched, card.fields.len()))
    }
}

impl Render for LineageWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let theme = cx.theme();
        let colors = theme.colors;
        let muted = colors.muted_foreground;
        let mono = theme.mono_font_family.clone();
        let metrics = sql_lineage_cards::Metrics::zoomed(cx, self.zoom);

        let mut root = div()
            .id("lineage-window-root")
            .size_full()
            .v_flex()
            .bg(colors.background)
            .on_drag_move(cx.listener(
                |this: &mut Self, event: &DragMoveEvent<SidebarResize>, _window, cx| {
                    let Some(from) = this.drag else {
                        return;
                    };
                    this.resize_sidebar(from, event.event.position);
                    cx.notify();
                },
            ));

        // ── 顶部：摘要 + 工具条 ─────────────────────────────────────────────
        let mut head = div()
            .v_flex()
            .w_full()
            .gap_2()
            .px_4()
            .pt_3()
            .pb_2()
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(colors.foreground)
                            .text_ellipsis()
                            .child(SharedString::from(self.state.summary.clone())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(SharedString::from(format!(
                                "{} 张卡 · {} 条边",
                                self.canvas.as_ref().map_or(0, |canvas| canvas.cards.len()),
                                self.canvas
                                    .as_ref()
                                    .map_or(0, |canvas| canvas.edges.len())
                            ))),
                    ),
            );

        // 多语句：先让用户选一条（不做跨语句串联）
        if !self.state.picker.is_empty() {
            let mut rows = div().v_flex().w_full().gap_1();
            for choice in self.state.picker.clone() {
                let target = choice
                    .target
                    .clone()
                    .unwrap_or_else(|| "结果集".to_string());
                let label = format!(
                    "第 {} 行 · {} · {} → {}",
                    choice.line, choice.kind, choice.preview, target
                );
                rows = rows.child(
                    Button::new(SharedString::from(format!("lineage-stmt-{}", choice.index)))
                        .with_variant(ButtonVariant::Ghost)
                        .small()
                        .w_full()
                        .label(SharedString::from(label))
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.pick_statement(choice.index);
                            cx.notify();
                        })),
                );
            }
            head = head.child(rows);
        }

        // 工具条：展开 / 缩放 / 适应窗口 / 链条栏
        let all_open = self
            .canvas
            .as_ref()
            .map(|canvas| self.open.len() == canvas.cards.len())
            .unwrap_or(false);
        let mut tools = div().h_flex().w_full().items_center().gap_1();
        tools = tools
            .child(
                Button::new("lineage-expand-all")
                    .with_variant(ButtonVariant::Secondary)
                    .small()
                    .toggled(all_open)
                    .label("全部展开")
                    .on_click(cx.listener(|this, _, _window, cx| {
                        if let Some(canvas) = this.canvas.clone() {
                            if this.open.len() == canvas.cards.len() {
                                this.open.clear();
                            } else {
                                this.open = (0..canvas.cards.len()).collect();
                            }
                        }
                        cx.notify();
                    })),
            )
            .child(
                Button::new("lineage-zoom-out")
                    .with_variant(ButtonVariant::Ghost)
                    .small()
                    .label("−")
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.nudge_zoom(-ZOOM_STEP);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("lineage-zoom-reset")
                    .with_variant(ButtonVariant::Ghost)
                    .small()
                    .label(SharedString::from(format!("{:.0}%", self.zoom * 100.0)))
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.zoom = 1.0;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("lineage-zoom-in")
                    .with_variant(ButtonVariant::Ghost)
                    .small()
                    .label("+")
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.nudge_zoom(ZOOM_STEP);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("lineage-fit")
                    .with_variant(ButtonVariant::Secondary)
                    .small()
                    .label("适应窗口")
                    .on_click(cx.listener(|this, _, window, cx| {
                        let viewport = window.viewport_size();
                        this.fit(viewport, cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("lineage-chain-toggle")
                    .with_variant(ButtonVariant::Secondary)
                    .small()
                    .toggled(self.sidebar)
                    .label("链条栏")
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.sidebar = !this.sidebar;
                        cx.notify();
                    })),
            );
        if self.picked.is_none() {
            tools = tools.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from("点卡片展开字段；点字段看它怎么来的")),
            );
        }
        if let Some(problem) = self.state.problem.clone() {
            head = head.child(
                div()
                    .w_full()
                    .text_xs()
                    .text_color(colors.warning)
                    .child(SharedString::from(problem)),
            );
        }
        head = head.child(tools);
        root = root.child(head);

        // ── 主体：画板（可滚动） + 链条栏 ──────────────────────────────────
        let mut body = div().h_flex().flex_1().min_h_0().w_full();

        if let Some(canvas) = self.canvas.clone() {
            let layout = sql_lineage_cards::layout(&canvas, &self.open, &metrics);
            // 绘制层要的是 `Fn(usize, &mut Window, &mut App)`；listener 收的是引用，这里适配一层
            let toggle_listener = cx.listener(|this, card: &usize, _window, cx| {
                this.toggle_card(*card);
                cx.notify();
            });
            let on_toggle = move |card: usize, window: &mut Window, cx: &mut App| {
                toggle_listener(&card, window, cx)
            };
            let pick_listener = cx.listener(|this, picked: &(usize, usize), _window, cx| {
                this.pick_field(picked.0, picked.1);
                cx.notify();
            });
            let on_pick = move |card: usize, field: usize, window: &mut Window, cx: &mut App| {
                pick_listener(&(card, field), window, cx)
            };
            let board = sql_lineage_cards::render(
                &canvas,
                &layout,
                &self.open,
                self.picked,
                cx,
                on_toggle,
                on_pick,
            );
            // 画板视口：图比窗口大就双轴滚动（图不设上限，靠滚动看，不裁）
            body = body.child(
                div()
                    .id("lineage-board")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .relative()
                    .bg(colors.background)
                    .overflow_scrollbar()
                    .child(board),
            );
        } else {
            // 没有画板：要么文档里有多条语句（上面已列选择器），要么这条语句解析不出结构
            let hint = if self.state.picker.is_empty() {
                "这条语句没有可画的结构"
            } else {
                "上面选一条语句：血缘一次只看一条，不做跨语句串联"
            };
            body = body.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .p_6()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(hint)),
            );
        }

        if self.sidebar {
            body = body.child(self.render_sidebar(&mono, cx));
        }
        root = root.child(body);

        // ── 底部：口径说明 + 复制源码 ──────────────────────────────────────
        let mut foot = div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(colors.border);
        for note in self
            .state
            .lineage
            .as_ref()
            .map(|lineage| lineage.notes.clone())
            .unwrap_or_default()
        {
            foot = foot.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(muted)
                    .text_ellipsis()
                    .child(SharedString::from(note)),
            );
        }
        if let Some(source) = self.state.detail.clone() {
            foot = foot.child(
                Button::new("sql-lineage-copy")
                    .with_variant(ButtonVariant::Secondary)
                    .small()
                    .label("复制 Mermaid")
                    .on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(source.clone()));
                        window.push_notification(
                            gpui_kit::component::notification::Notification::success(
                                "已复制 Mermaid 源码",
                            ),
                            cx,
                        );
                    }),
            );
        }
        root = root.child(foot);

        let _ = viewport;
        root
    }
}

impl LineageWindow {
    /// 右侧链条栏：字段筛选（只列结果集字段）+ 当前列的完整链条树
    ///
    /// 栏内独立滚动，不跟画板联动：画板滚到哪不影响「这一列怎么来的」。
    fn render_sidebar(&self, mono: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let colors = theme.colors;
        let muted = colors.muted_foreground;
        let query = self.filter.read(cx).value().to_string();
        let fields = self.result_fields(&query);

        let drag = resize_handle::<SidebarResize, DragGhost>("lineage-sidebar-resize", Axis::Horizontal)
            .inside(HandleEdge::Leading)
            .on_drag(SidebarResize, |_, _, _, cx| cx.new(|_| DragGhost))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this: &mut Self, event: &MouseDownEvent, _window, _cx| {
                    this.drag = Some(SidebarDrag {
                        x: f32::from(event.position.x),
                        width: this.sidebar_width,
                    });
                }),
            );

        // ── 头：标题 + 收起 ──
        let head = div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(colors.foreground)
                    .child(SharedString::from("链条")),
            )
            .child(
                Button::new("lineage-sidebar-close")
                    .with_variant(ButtonVariant::Ghost)
                    .small()
                    .icon(IconName::ChevronRight)
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.sidebar = false;
                        cx.notify();
                    })),
            );

        // ── 筛选：只筛结果集字段 ──
        let mut filter_block = div()
            .v_flex()
            .w_full()
            .gap_1()
            .child(Input::new(&self.filter));
        if let Some((target, matched, total)) = fields {
            let mut list = div().v_flex().w_full().gap_0p5().max_h(rems(9.0)).overflow_y_scrollbar();
            if matched.is_empty() {
                list = list.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(SharedString::from("没有匹配的结果集字段")),
                );
            }
            for (index, name) in matched.iter().take(60) {
                let hit = self.picked == Some((target, *index));
                list = list.child(
                    div()
                        .id(SharedString::from(format!("lineage-pick-{index}")))
                        .h(px(20.0))
                        .w_full()
                        .px_1()
                        .h_flex()
                        .items_center()
                        .rounded_xs()
                        .cursor_pointer()
                        .bg(if hit {
                            colors.list_active
                        } else {
                            colors.popover
                        })
                        .on_click(cx.listener({
                            let index = *index;
                            move |this, _, _window, cx| {
                                this.pick_field(target, index);
                                cx.notify();
                            }
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(colors.foreground)
                                .text_ellipsis()
                                .child(SharedString::from(name.clone())),
                        ),
                );
            }
            filter_block = filter_block.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(format!(
                        "匹配 {} / 共 {total} 个字段",
                        matched.len()
                    ))),
            );
            filter_block = filter_block.child(list);
        } else {
            filter_block = filter_block.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from("没有结果集卡片")),
            );
        }

        // ── 链条树：当前列 → 上游（穿透 CTE，分支各占一行） ──
        let on_fold = cx.listener(|this, key: &String, _window, cx| {
            this.fold(key.clone());
            cx.notify();
        });
        let on_fold: Rc<dyn Fn(String, &mut Window, &mut App)> =
            Rc::new(move |key, window, cx| on_fold(&key, window, cx));
        let theme_owned = theme.clone();
        let mut chain_block = div().v_flex().w_full().gap_1();
        match (&self.chain, self.picked) {
            (Some(chain), _) => {
                chain_block = chain_block.child(
                    div()
                        .h_flex()
                        .w_full()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(colors.foreground)
                                .text_ellipsis()
                                .child(SharedString::from(format!("当前列 · {}", chain.column))),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(muted)
                                .child(SharedString::from(format!("{} 跳", chain.hops))),
                        ),
                );
                chain_block =
                    chain_block.child(chain_node(&chain.root, String::new(), 0, &self.folded, &on_fold, &theme_owned));
                for note in &chain.notes {
                    chain_block = chain_block.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(SharedString::from(note.clone())),
                    );
                }
            }
            (None, Some(_)) => {
                chain_block = chain_block.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(SharedString::from(
                            "这一列没有可追的上游（字面量 / 纯函数结果 / 目录里还缺这张表的列）",
                        )),
                );
            }
            (None, None) => {
                chain_block = chain_block.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(SharedString::from(
                            "点画板上的字段，或从上面挑一个结果集字段：这里显示它由哪些列算出来",
                        )),
                );
            }
        }

        div()
            .relative()
            .flex_none()
            .w(px(self.sidebar_width))
            .h_full()
            .border_l_1()
            .border_color(colors.border)
            .bg(colors.list)
            .child(
                div()
                    .size_full()
                    .v_flex()
                    .gap_2()
                    .p_2()
                    .child(head)
                    .child(filter_block)
                    .child(
                        div()
                            .h(px(1.0))
                            .w_full()
                            .flex_none()
                            .bg(colors.border),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_y_scrollbar()
                            .child(chain_block),
                    ),
            )
            .child(drag)
            .into_any_element()
    }
}

/// 链条树的一节：缩进 + 折起按钮 + 名字 + 类别；展开时补表达式与「为什么停在这」
fn chain_node(
    step: &ChainStepView,
    parent: String,
    depth: usize,
    folded: &HashSet<String>,
    on_fold: &Rc<dyn Fn(String, &mut Window, &mut App)>,
    theme: &gpui_kit::component::Theme,
) -> AnyElement {
    let key = if parent.is_empty() {
        step.label.clone()
    } else {
        format!("{parent}/{}", step.label)
    };
    let open = !folded.contains(&key);
    let has_kids = !step.children.is_empty();
    let mono = theme.mono_font_family.clone();

    let mut head = div().h_flex().w_full().gap_1().pl(px(depth as f32 * 10.0));
    if has_kids {
        head = head.child(
            Button::new(SharedString::from(format!("chain-fold-{key}")))
                .with_variant(ButtonVariant::Ghost)
                .small()
                .icon(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .on_click({
                    let on_fold = on_fold.clone();
                    let key = key.clone();
                    move |_, window, cx| on_fold(key.clone(), window, cx)
                }),
        );
    } else {
        // 叶子留一个与按钮等宽的占位，兄弟节点的名字才能对齐
        head = head.child(div().w(rems(1.5)).flex_none());
    }
    head = head
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_family(mono)
                .text_color(theme.colors.foreground)
                .text_ellipsis()
                .child(SharedString::from(step.label.clone())),
        )
        .when_some(step.note.clone(), |row, note| {
            row.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(SharedString::from(note)),
            )
        });

    let mut node = div().v_flex().w_full().gap_0p5().child(head);
    if open {
        if let Some(expression) = step.expression.clone() {
            node = node.child(
                div()
                    .w_full()
                    .pl(px(depth as f32 * 10.0 + 10.0))
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(SharedString::from(expression)),
            );
        }
        if let Some(stop) = step.stop.clone() {
            node = node.child(
                div()
                    .w_full()
                    .pl(px(depth as f32 * 10.0 + 10.0))
                    .text_xs()
                    .text_color(theme.colors.warning)
                    .child(SharedString::from(stop)),
            );
        }
        for child in &step.children {
            node = node.child(chain_node(child, key.clone(), depth + 1, folded, on_fold, theme));
        }
    }
    node.into_any_element()
}
