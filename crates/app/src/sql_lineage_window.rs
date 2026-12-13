// 责任: 宿主侧的血缘**独立窗口**——一张画板（卡片收起 = 表级、展开 = 字段）+ 右侧**链条栏**。
//
// 为什么是窗口不是弹窗（用户裁决 2026-12-04）：
//   1. 弹窗的 surface 宽度只认 `Dialog::props.width`（默认 448），子实体 `cx.notify()` 不重跑
//      builder，画板必然被裁；窗口没有这个约束。
//   2. 画板要能拖、能缩、能放到另一块屏——那是"一个分析视图"，不是一次确认。
//   尺寸/位置交给平台（原生标题栏：拖拽 + 最小化/最大化/关闭由系统接管），与应用主窗、设置窗同口径。
//
// 版式（自上而下）：`TitleBar`（必须自己渲染，否则窗口没有标题栏）
//   → `PanelToolbar`（与其它面板同一条 36 高的头，功能都在这）
//   → 画板（可滚动） + 链条栏（20rem，可拖宽）
//   → `StatusBar`（口径说明 / 卡片与边计数）。
//
// 边界：
//   - 分析在 `editor-services`（`sql::lineage`），绘制在 `editor-ui`（`sql_lineage_cards`），
//     本文件只做「状态 + 交互 + 装配」；
//   - 作用域只有**选区 / 文档**：没有选区 = 整篇文档；多语句先让用户选一条（不串联）；
//   - **多实例**：同一个文档里可能有多段结果集查询，每次点「血缘」新开一扇窗，互不干扰；
//   - 画板坐标由层号算死（`sql_lineage_cards::layout`），缩放是**重排式**（`Metrics` 整体乘 zoom），
//     图比视口大就出双轴滚动条——不缩放坐标、不裁内容；
//   - **卡片可拖**：拖动只改这一扇窗口里的偏移（`offsets`），线跟着卡片走；
//     「重置布局」回到层号算出的自动位置，关窗重开也是自动布局；
//   - 右侧链条栏固定 20rem（可拖左边调宽），栏内独立滚动、不联动图；顶部一条 `InputGroup`：
//     左 = 搜索图标（说明这框筛什么），中 = 输入（按字段名过滤候选），右 = 结果集字段单选下拉；
//     下面才是链条树（穿透 CTE，可折起）；
//   - 不读连接、不执行 SQL：目录是打开那一刻的快照，没有就纯静态跑。

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use editor_model::sql_panel::{
    ChainStepView, ColumnChainView, LineageCanvasView, SqlPanelKind, SqlPanelState,
};
use editor_services::sql::{lineage, metadata::Catalog};
use editor_ui::chrome::sql_lineage_cards::{self, CardDrag};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _, DropdownButton};
use gpui_kit::component::input::{
    Input, InputEvent, InputGroup, InputGroupAddon, InputGroupAddonAlignment, InputGroupButton,
    InputState,
};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Root, Sizable as _, Size as ControlSize, TitleBar, WindowExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rds_sql::SqlDialect;
use workbench_shell::panel_toolbar::PanelToolbar;
use workbench_shell::ui::TITLE_BAR_HEIGHT;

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
    // 0.13：`open_window` 返回 `Task<Result<WindowHandle>>`，血缘窗不持句柄，detach 即可；
    // 失败只记日志（原先的 `expect` 会 panic）。
    let opened = cx.open_window(options, move |window, cx| {
        // 界面字号与窗口材质跟着应用设置走（与其他窗口一致；设置没装时跳过，见该函数注释）
        crate::apply_window_settings(window, cx);
        let view: AnyView = cx
            .new(|cx| {
                LineageWindow::new(
                    text.clone(),
                    selection.clone(),
                    dialect,
                    catalog.clone(),
                    window,
                    cx,
                )
            })
            .into();
        // 窗口第一层必须是 Root（对话框层 / 焦点层的宿主）
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |_cx| {
        if let Err(err) = opened.await {
            eprintln!("[lineage] 打开血缘窗口失败: {err}");
        }
    })
    .detach();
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

/// 正在拖一张卡片：起点指针 + 起点偏移（只对 `index` 那张卡有效）
#[derive(Clone, Copy)]
struct CardGrab {
    index: usize,
    from: Point<Pixels>,
    base: (f32, f32),
}

/// 字段选中的开关语义：点同一个字段 = 取消，点别的字段 = 换选中。
///
/// 单独抽出来是为了能脱离窗口上下文单测——GPUI 的点击链要真窗口，而这套
/// 「再点一次取消」的判定是纯逻辑，没必要为了测它去起窗口。
fn toggled_pick(current: Option<(usize, usize)>, next: (usize, usize)) -> Option<(usize, usize)> {
    if current == Some(next) {
        None
    } else {
        Some(next)
    }
}

/// 血缘窗口的状态：输入（作用域 / 语句 / 目录）+ 画板快照 + 视野（缩放 / 偏移 / 链条栏）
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
    /// 卡片的**手工偏移**（px，相对自动布局位置）：拖动产生，重置布局清空
    offsets: HashMap<usize, (f32, f32)>,
    /// 正在拖哪张卡
    grab: Option<CardGrab>,
    /// 重排式缩放：0.5 – 2.0
    zoom: f32,
    /// 链条栏是否展开
    sidebar: bool,
    /// 链条栏宽度（px）：拖左缘改它
    sidebar_width: f32,
    /// 结果集字段的搜索/筛选框（`InputGroup` 的中间那格）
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
                .placeholder("按字段名过滤")
                .clean_on_escape()
        });
        // 打字就重绘候选（结果集字段可能几百个，靠它定位）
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
            offsets: HashMap::new(),
            grab: None,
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
        // 语句变了，旧下标可能指向别的卡：偏移一起清掉，免得图看着像坏了
        self.offsets.clear();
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
    ///
    /// 同一个字段再点一次 = **取消**：链条清空、字段行高亮撤掉，画板回到
    /// 「只有表级实线」的状态（虚线本来就只在 `chain` 有值时才画）。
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
        match toggled_pick(self.picked, (card, field)) {
            None => {
                self.picked = None;
                self.chain = None;
                self.folded.clear();
            }
            Some(pick) => {
                self.picked = Some(pick);
                self.folded.clear();
                self.chain = self.compute_chain(&name);
                self.sidebar = true;
            }
        }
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
        self.zoom = self
            .zoom
            .clamp(sql_lineage_cards::ZOOM_MIN, sql_lineage_cards::ZOOM_MAX);
    }

    /// 适应窗口：按 100% 的画板尺寸反算缩放，让整张图进视口（不裁、不出滚动条）
    fn fit(&mut self, viewport: Size<Pixels>, cx: &App) {
        let Some(canvas) = self.canvas.clone() else {
            return;
        };
        let full = sql_lineage_cards::layout_with(
            &canvas,
            &self.open,
            &sql_lineage_cards::Metrics::zoomed(cx, 1.0),
            &self.offsets,
        );
        let sidebar = if self.sidebar { self.sidebar_width } else { 0.0 };
        let avail_w = (f32::from(viewport.width) - sidebar - 72.0).max(240.0);
        let avail_h = (f32::from(viewport.height) - 220.0).max(180.0);
        let zoom = (avail_w / full.width.max(1.0)).min(avail_h / full.height.max(1.0));
        self.zoom = zoom.clamp(sql_lineage_cards::ZOOM_MIN, sql_lineage_cards::ZOOM_MAX);
    }

    /// 拖链条栏左缘：往左拖变宽，往右拖变窄
    fn resize_sidebar(&mut self, from: SidebarDrag, position: Point<Pixels>) {
        let delta = f32::from(position.x) - from.x;
        self.sidebar_width = (from.width - delta).clamp(SIDEBAR_MIN, SIDEBAR_MAX);
    }

    /// 拖卡片：第一条 move 只记起点（此时位移为 0，卡不会跳），之后按起点累计位移
    fn drag_card(&mut self, card: usize, position: Point<Pixels>) {
        match self.grab {
            Some(grab) if grab.index == card => {
                let dx = f32::from(position.x) - f32::from(grab.from.x);
                let dy = f32::from(position.y) - f32::from(grab.from.y);
                self.offsets.insert(card, (grab.base.0 + dx, grab.base.1 + dy));
            }
            _ => {
                let base = self.offsets.get(&card).copied().unwrap_or((0.0, 0.0));
                self.grab = Some(CardGrab {
                    index: card,
                    from: position,
                    base,
                });
            }
        }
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

    /// 当前选中的字段名（下拉框右侧那格显示的）
    fn picked_name(&self) -> Option<String> {
        let (card, field) = self.picked?;
        self.canvas
            .as_ref()?
            .cards
            .get(card)?
            .fields
            .get(field)
            .map(|field| field.name.clone())
    }
}

impl Render for LineageWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = theme.colors;
        let muted = colors.muted_foreground;
        let mono = theme.mono_font_family.clone();
        let metrics = sql_lineage_cards::Metrics::zoomed(cx, self.zoom);

        let mut root = div()
            .id("lineage-window-root")
            .size_full()
            .v_flex()
            .bg(colors.background)
            // 拖卡片：pointer 位置在窗口坐标系里，减掉按下点即偏移
            .on_drag_move(cx.listener(
                |this: &mut Self, event: &DragMoveEvent<CardDrag>, _window, cx| {
                    this.drag_card(event.drag(cx).index, event.event.position);
                    cx.notify();
                },
            ))
            .on_drag_move(cx.listener(
                |this: &mut Self, event: &DragMoveEvent<SidebarResize>, _window, cx| {
                    let Some(from) = this.drag else {
                        return;
                    };
                    this.resize_sidebar(from, event.event.position);
                    cx.notify();
                },
            ))
            // 松开：下一段拖拽重新对齐起点
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _window, _cx| {
                    this.grab = None;
                    this.drag = None;
                }),
            );

        root = root.child(self.render_title_bar(&theme));
        root = root.child(self.render_toolbar(&theme, cx));

        // 多语句：先让用户选一条（不做跨语句串联）
        if !self.state.picker.is_empty() {
            let mut rows = div()
                .v_flex()
                .w_full()
                .gap_1()
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(colors.border)
                .bg(colors.popover);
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
                    Button::new(SharedString::from(format!(
                        "lineage-stmt-{}",
                        choice.index
                    )))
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
            root = root.child(rows);
        }

        // ── 主体：画板（可滚动） + 链条栏 ──────────────────────────────────
        let mut body = div().h_flex().items_stretch().flex_1().min_h_0().w_full();

        if let Some(canvas) = self.canvas.clone() {
            let layout = sql_lineage_cards::layout_with(&canvas, &self.open, &metrics, &self.offsets);
            // 绘制层要的是 `Fn(usize, &mut Window, &mut App)`；listener 收的是引用，这里适配一层
            let toggle_listener = cx.listener(|this, card: &usize, _window, cx| {
                this.toggle_card(*card);
                cx.notify();
            });
            let on_toggle =
                move |card: usize, window: &mut Window, cx: &mut App| toggle_listener(&card, window, cx);
            let pick_listener = cx.listener(|this, picked: &(usize, usize), _window, cx| {
                this.pick_field(picked.0, picked.1);
                cx.notify();
            });
            let on_pick =
                move |card: usize, field: usize, window: &mut Window, cx: &mut App| {
                    pick_listener(&(card, field), window, cx)
                };
            let board = sql_lineage_cards::render(
                &canvas,
                &layout,
                &self.open,
                self.picked,
                // 选中字段时才有虚线：这一列的上游每一跳（穿透 CTE）
                self.chain.as_deref(),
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

        // ── 底部：口径说明 + 计数 ──────────────────────────────────────────
        let notes = self
            .state
            .lineage
            .as_ref()
            .map(|lineage| lineage.notes.clone())
            .unwrap_or_default();
        let mut status = StatusBar::new().left(
            div()
                .flex_1()
                .min_w_0()
                .pl_3()
                .text_xs()
                .text_color(colors.primary_foreground)
                .text_ellipsis()
                .child(SharedString::from(notes.join(" · "))),
        );
        status = status.right(
            div()
                .pr_3()
                .text_xs()
                .text_color(colors.primary_foreground)
                .child(SharedString::from(format!(
                    "{} 张卡 · {} 条边",
                    self.canvas.as_ref().map_or(0, |canvas| canvas.cards.len()),
                    self.canvas.as_ref().map_or(0, |canvas| canvas.edges.len())
                ))),
        );
        root.child(status)
    }
}

impl LineageWindow {
    /// 标题栏：`TitleBar` 自带拖拽与右侧窗口控制按钮（Windows 上由系统触发，无需自绘）
    fn render_title_bar(&self, theme: &gpui_kit::component::Theme) -> impl IntoElement {
        let scope = if self.selection.is_some() {
            "选区"
        } else {
            "整篇文档"
        };
        TitleBar::new()
            .h(rems(TITLE_BAR_HEIGHT))
            .pl_2p5()
            .bg(theme.colors.title_bar)
            .child(
                div()
                    .flex_1()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.colors.foreground)
                    .child(Icon::new(IconName::Sigma).size_4())
                    .child("血缘")
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.colors.muted_foreground)
                            .child(SharedString::from(scope.to_string())),
                    ),
            )
    }

    /// 工具条：与其它面板同一条 `PanelToolbar`（36 高、toolbar 底色、弱分隔线）
    fn render_toolbar(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = theme.colors;
        let all_open = self
            .canvas
            .as_ref()
            .map(|canvas| self.open.len() == canvas.cards.len())
            .unwrap_or(false);

        let left = div()
            .h_flex()
            .items_center()
            .gap_2()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(colors.foreground)
                    .text_ellipsis()
                    .child(SharedString::from(self.state.summary.clone())),
            )
            .when_some(self.state.problem.clone(), |row, problem| {
                row.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(colors.warning)
                        .child(SharedString::from(problem)),
                )
            });

        let mut bar = PanelToolbar::new("lineage-toolbar").left(left);

        // 展开 / 收起
        bar = bar.right(
            Button::new("lineage-expand-all")
                .with_variant(ButtonVariant::Secondary)
                .small()
                .icon(IconName::Rows3)
                .label("全部展开")
                .toggled(all_open)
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
        );
        // 拖动过卡片才有得重置（没有偏移时按钮置灰，避免点了没反应）
        bar = bar.right(
            Button::new("lineage-reset-layout")
                .with_variant(ButtonVariant::Ghost)
                .small()
                .icon(IconName::RotateCcw)
                .label("重置布局")
                .disabled(self.offsets.is_empty())
                .on_click(cx.listener(|this, _, _window, cx| {
                    this.offsets.clear();
                    cx.notify();
                })),
        );
        bar = bar.right(Separator::vertical());
        bar = bar.right(
            Button::new("lineage-zoom-out")
                .with_variant(ButtonVariant::Ghost)
                .small()
                .icon(IconName::Minus)
                .tooltip("缩小")
                .on_click(cx.listener(|this, _, _window, cx| {
                    this.nudge_zoom(-ZOOM_STEP);
                    cx.notify();
                })),
        );
        bar = bar.right(
            Button::new("lineage-zoom-reset")
                .with_variant(ButtonVariant::Ghost)
                .small()
                .label(SharedString::from(format!("{:.0}%", self.zoom * 100.0)))
                .tooltip("回到 100%")
                .on_click(cx.listener(|this, _, _window, cx| {
                    this.zoom = 1.0;
                    cx.notify();
                })),
        );
        bar = bar.right(
            Button::new("lineage-zoom-in")
                .with_variant(ButtonVariant::Ghost)
                .small()
                .icon(IconName::Plus)
                .tooltip("放大")
                .on_click(cx.listener(|this, _, _window, cx| {
                    this.nudge_zoom(ZOOM_STEP);
                    cx.notify();
                })),
        );
        bar = bar.right(
            Button::new("lineage-fit")
                .with_variant(ButtonVariant::Ghost)
                .small()
                .icon(IconName::Maximize2)
                .tooltip("适应窗口")
                .on_click(cx.listener(|this, _, window, cx| {
                    let viewport = window.viewport_size();
                    this.fit(viewport, cx);
                    cx.notify();
                })),
        );
        bar = bar.right(Separator::vertical());
        if let Some(source) = self.state.detail.clone() {
            bar = bar.right(
                Button::new("sql-lineage-copy")
                    .with_variant(ButtonVariant::Ghost)
                    .small()
                    .icon(IconName::Copy)
                    .tooltip("复制 Mermaid 源码")
                    .on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(source.clone()));
                        window.push_notification(Notification::success("已复制 Mermaid 源码"), cx);
                    }),
            );
        }
        // 侧边栏开关放最右（用户口径）
        bar = bar.right(
            Button::new("lineage-chain-toggle")
                .with_variant(ButtonVariant::Ghost)
                .small()
                .icon(if self.sidebar {
                    IconName::PanelRight
                } else {
                    IconName::PanelRightOpen
                })
                .toggled(self.sidebar)
                .tooltip("链条栏")
                .on_click(cx.listener(|this, _, _window, cx| {
                    this.sidebar = !this.sidebar;
                    cx.notify();
                })),
        );
        bar
    }

    /// 右侧链条栏：`InputGroup`（搜索 + 字段单选）+ 链条树
    ///
    /// 栏内独立滚动，不跟画板联动：画板滚到哪不影响「这一列怎么来的」。
    fn render_sidebar(
        &self,
        mono: &SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = theme.colors;
        let muted = colors.muted_foreground;
        let query = self.filter.read(cx).value().to_string();
        let fields = self.result_fields(&query);
        let current = self.picked_name();

        let drag = resize_handle::<SidebarResize, DragGhost>(
            "lineage-sidebar-resize",
            Axis::Horizontal,
        )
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

        // 头：标题 + 跳数 + 收起
        let hops = self.chain.as_ref().map(|chain| chain.hops).unwrap_or(0);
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
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.foreground)
                    .child("链条"),
            )
            .when(hops > 0, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(muted)
                        .child(SharedString::from(format!("{hops} 跳"))),
                )
            })
            .child(
                Button::new("lineage-sidebar-close")
                    .with_variant(ButtonVariant::Ghost)
                    .small()
                    .icon(IconName::PanelRightClose)
                    .tooltip("收起链条栏")
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.sidebar = false;
                        cx.notify();
                    })),
            );

        // 搜索定位：左 = 搜索图标，中 = 输入，右 = 字段单选（值域 = 结果集字段）
        let entity = cx.entity();
        let candidates = fields
            .as_ref()
            .map(|(target, matched, _)| (*target, matched.clone()))
            .unwrap_or((0, Vec::new()));
        let picked = current.clone();
        let pick_menu = DropdownButton::new("lineage-field-picker")
            .small()
            .button(
                Button::new("lineage-field-picker-button")
                    .ghost()
                    .small()
                    .label(SharedString::from(
                        current.clone().unwrap_or_else(|| "选字段".to_string()),
                    ))
                    .icon(IconName::ChevronDown),
            )
            .dropdown_menu(move |menu, _window, _cx| {
                let mut menu = menu;
                let (target, matched) = (candidates.0, candidates.1.clone());
                if matched.is_empty() {
                    return menu.item(gpui_kit::component::menu::PopupMenuItem::new(
                        "没有可选的字段",
                    ));
                }
                for (index, name) in matched.into_iter().take(80) {
                    let entity = entity.clone();
                    let checked = picked.as_deref() == Some(name.as_str());
                    menu = menu.item(
                        gpui_kit::component::menu::PopupMenuItem::new(name)
                            .checked(checked)
                            .on_click(move |_, _window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.pick_field(target, index);
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });

        let search = InputGroup::new("lineage-field-search")
            .with_size(ControlSize::Small)
            .input(Input::new(&self.filter))
            .addon(
                InputGroupAddon::new("lineage-field-search-icon")
                    .align(InputGroupAddonAlignment::InlineStart)
                    .child(
                        InputGroupButton::new("lineage-field-search-hint")
                            .icon(IconName::Search)
                            .tooltip("按字段名过滤候选"),
                    ),
            )
            .addon(
                InputGroupAddon::new("lineage-field-picker-addon")
                    .align(InputGroupAddonAlignment::InlineEnd)
                    .child(pick_menu),
            );

        // 当前列的链条树
        let on_fold = cx.listener(|this, key: &String, _window, cx| {
            this.fold(key.clone());
            cx.notify();
        });
        let on_fold: Rc<dyn Fn(String, &mut Window, &mut App)> =
            Rc::new(move |key, window, cx| on_fold(&key, window, cx));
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
                chain_block = chain_block.child(chain_node(
                    &chain.root,
                    String::new(),
                    0,
                    &self.folded,
                    &on_fold,
                    &theme,
                ));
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
            .border_color(colors.border_variant)
            .bg(colors.sidebar)
            .child(
                div()
                    .size_full()
                    .v_flex()
                    .gap_2()
                    .p_2()
                    .child(head)
                    .child(search)
                    .when_some(fields, |column, (_, matched, total)| {
                        column.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(SharedString::from(format!(
                                    "匹配 {} / 共 {total} 个字段",
                                    matched.len()
                                ))),
                        )
                    })
                    .child(
                        div()
                            .h(editor_ui::chrome::CHROME_BORDER)
                            .w_full()
                            .flex_none()
                            .bg(colors.border_variant),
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

    let mut head = div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_1()
        .pl(px(depth as f32 * 12.0))
        .py_0p5()
        .rounded_xs();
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
        head = head.child(div().w(rems(1.75)).flex_none());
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
                    .pl(px(depth as f32 * 12.0 + 12.0))
                    .pb_0p5()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(SharedString::from(expression)),
            );
        }
        if let Some(stop) = step.stop.clone() {
            node = node.child(
                div()
                    .w_full()
                    .pl(px(depth as f32 * 12.0 + 12.0))
                    .pb_0p5()
                    .text_xs()
                    .text_color(theme.colors.warning)
                    .child(SharedString::from(stop)),
            );
        }
        for child in &step.children {
            node = node.child(chain_node(
                child,
                key.clone(),
                depth + 1,
                folded,
                on_fold,
                theme,
            ));
        }
    }
    node.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::toggled_pick;

    /// 验收口径：点一次选中、同一个字段再点一次取消、点别的字段换选中
    #[test]
    fn clicking_the_same_field_again_clears_the_pick() {
        assert_eq!(toggled_pick(None, (2, 3)), Some((2, 3)));
        assert_eq!(toggled_pick(Some((2, 3)), (2, 3)), None);
        assert_eq!(toggled_pick(Some((2, 3)), (2, 4)), Some((2, 4)));
        assert_eq!(toggled_pick(Some((2, 3)), (1, 3)), Some((1, 3)));
        // 取消之后再点，仍然是「选中」，不是「又取消」
        assert_eq!(toggled_pick(None, (2, 3)), Some((2, 3)));
    }
}
