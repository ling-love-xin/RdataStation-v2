// 责任: 宿主侧的血缘弹窗——**一张画板**（卡片收起 = 表级、展开 = 字段）+ 右侧可显隐的**链条浮层**。
//
// 边界：
//   - 分析在 `editor-services`（`sql::lineage`），绘制在 `editor-ui`（`sql_lineage_cards`），
//     本文件只做「状态 + 交互 + 装配」；
//   - 作用域只有**选区 / 文档**：没有选区 = 整篇文档；多语句先让用户选一条（不串联）；
//   - 左边画板管「一条语句里谁流到谁」，右边浮层管「这一列怎么来的」——两件事不同粒度，
//     浮层按用户裁决**不常住**：默认关，点字段才开，也可手动收起（不打乱画板坐标）；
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
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rds_sql::SqlDialect;

/// 打开血缘弹窗
///
/// `selection` 是**字符**区间（与服务口径一致；宿主负责从内核字节偏移换算）。
/// `catalog` 是会话目录快照：`None` = 未连库 / 目录没载，照样能看结构与表达式列。
pub fn open_lineage(
    window: &mut Window,
    cx: &mut App,
    text: String,
    selection: Option<Range<usize>>,
    dialect: SqlDialect,
    catalog: Option<Catalog>,
) {
    let viewport = window.viewport_size();
    let dialog = LineageDialog::new(text, selection, dialect, catalog, viewport, cx);
    let entity = cx.new(|_cx| dialog);
    window.open_dialog(cx, move |dialog, _window, _cx| {
        dialog.title("血缘").child(entity.clone())
    });
}

/// 画板视口的下限（px）：再小就什么都看不出来了
const STAGE_MIN_WIDTH: f32 = 520.0;
const STAGE_MIN_HEIGHT: f32 = 240.0;

/// 拖拽中的起始状态（`on_drag` 的 payload 拿不到按下点的坐标，就记在实体上）
#[derive(Clone, Copy)]
struct DragFrom {
    axis: Axis,
    /// 按下时的指针位置
    x: f32,
    y: f32,
    /// 按下时的画板宽高
    width: f32,
    height: f32,
}

/// 拖拽 payload：只用来区分「这是画板尺寸的拖拽」
#[derive(Clone, Copy)]
struct StageResize;

/// 拖拽跟手用的空视图（GPUI 要求 `on_drag` 产出一个实体）
struct DragGhost;

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// 弹窗状态：输入（作用域 / 语句 / 目录）+ 画板快照 + 选中与浮层
struct LineageDialog {
    text: String,
    /// 字符区间；`None` = 整篇文档
    selection: Option<Range<usize>>,
    /// 文档里有多条语句时选中的那条（0-based）
    statement: Option<usize>,
    dialect: SqlDialect,
    catalog: Option<Catalog>,
    /// 展开的卡片下标（收起 = 表级）
    open: HashSet<usize>,
    /// 当前选中的 (卡片, 字段)：画板据此高亮，浮层据此出链条
    picked: Option<(usize, usize)>,
    /// 右侧浮层的链条（点字段才算）
    chain: Option<Rc<ColumnChainView>>,
    /// 浮层是否显示（默认关：不打乱画板）
    chain_shown: bool,
    /// 链条树里被折起的节点（键 = 路径）
    folded: HashSet<String>,
    /// 画板视口（px）：弹窗宽度跟着它走，右侧手柄改它
    stage_width: f32,
    stage_height: f32,
    /// 正在拖边缘
    drag: Option<DragFrom>,
    state: SqlPanelState,
    canvas: Option<Rc<LineageCanvasView>>,
}

impl LineageDialog {
    fn new(
        text: String,
        selection: Option<Range<usize>>,
        dialect: SqlDialect,
        catalog: Option<Catalog>,
        viewport: Size<Pixels>,
        cx: &App,
    ) -> Self {
        let mut dialog = Self {
            text,
            selection,
            statement: None,
            dialect,
            catalog,
            open: HashSet::new(),
            picked: None,
            chain: None,
            chain_shown: false,
            folded: HashSet::new(),
            stage_width: STAGE_MIN_WIDTH,
            stage_height: STAGE_MIN_HEIGHT,
            drag: None,
            state: SqlPanelState::new(SqlPanelKind::Lineage, ""),
            canvas: None,
        };
        dialog.refresh();
        // 首屏：只展开目标卡片（结果集 / 写入表），其余收起——先看骨架，再按需展开
        if let Some(canvas) = &dialog.canvas {
            dialog.open.insert(canvas.target);
        }
        // 初始尺寸：够放整张画板（不再默认裁掉右边几列），但不超过窗口
        let metrics = sql_lineage_cards::Metrics::for_theme(cx);
        let layout = dialog
            .canvas
            .as_ref()
            .map(|canvas| sql_lineage_cards::layout(canvas, &dialog.open, &metrics));
        let (width, height) = layout.map_or((STAGE_MIN_WIDTH, STAGE_MIN_HEIGHT), |layout| {
            (layout.width, layout.height)
        });
        let (max_width, max_height) = stage_limits(viewport);
        dialog.stage_width = width.clamp(STAGE_MIN_WIDTH, max_width.max(STAGE_MIN_WIDTH));
        dialog.stage_height = height.clamp(STAGE_MIN_HEIGHT, max_height.max(STAGE_MIN_HEIGHT));
        dialog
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
        // 换语句后旧的展开 / 选中都在说另一条语句，全部作废
        self.open.clear();
        self.picked = None;
        self.chain = None;
        self.chain_shown = false;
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

    /// 点字段：选中 + 算这一列的链条 + 打开浮层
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
        if self.chain.is_some() {
            self.chain_shown = true;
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

    /// 拖边缘：宽度是「居中弹窗」的两倍跟手（左右同时外扩），高度一比一
    fn resize_stage(&mut self, from: DragFrom, position: Point<Pixels>, viewport: Size<Pixels>) {
        let (max_width, max_height) = stage_limits(viewport);
        match from.axis {
            Axis::Horizontal => {
                let delta = (f32::from(position.x) - from.x) * 2.0;
                self.stage_width = (from.width + delta).clamp(STAGE_MIN_WIDTH, max_width);
            }
            Axis::Vertical => {
                let delta = f32::from(position.y) - from.y;
                self.stage_height = (from.height + delta).clamp(STAGE_MIN_HEIGHT, max_height);
            }
        }
    }

    /// 一键按内容收/放画板（展开状态变了以后不用再手拖）
    fn fit_stage(&mut self, viewport: Size<Pixels>, cx: &App) {
        let Some(canvas) = self.canvas.clone() else {
            return;
        };
        let metrics = sql_lineage_cards::Metrics::for_theme(cx);
        let layout = sql_lineage_cards::layout(&canvas, &self.open, &metrics);
        let (max_width, max_height) = stage_limits(viewport);
        self.stage_width = layout
            .width
            .clamp(STAGE_MIN_WIDTH, max_width.max(STAGE_MIN_WIDTH));
        self.stage_height = layout
            .height
            .clamp(STAGE_MIN_HEIGHT, max_height.max(STAGE_MIN_HEIGHT));
    }
}

/// 画板视口的上限：窗口再大也要给标题 / 摘要 / 工具条 / footer 留位
fn stage_limits(viewport: Size<Pixels>) -> (f32, f32) {
    let width = f32::from(viewport.width) - 160.0;
    let height = f32::from(viewport.height) - 320.0;
    (width, height)
}

impl Render for LineageDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let muted = colors.muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let mut content = div()
            .v_flex()
            // 宽度由画板视口决定：弹窗宽度跟着内容走（内含 min-content，能撑开 surface）
            .w(px(self.stage_width))
            .min_w(px(self.stage_width))
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(self.state.summary.clone())),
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
            content = content.child(rows);
        } else if let Some(canvas) = self.canvas.clone() {
            // 工具条：展开 / 收起 / 链条浮层开关（不加东西到画板上，只是视野控制）
            let all_open = self.open.len() == canvas.cards.len();
            let mut tools = div().h_flex().w_full().gap_1();
            tools = tools.child(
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
            );
            tools = tools.child(
                Button::new("lineage-chain-toggle")
                    .with_variant(ButtonVariant::Secondary)
                    .small()
                    .toggled(self.chain_shown)
                    .label("链条面板")
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.chain_shown = !this.chain_shown;
                        cx.notify();
                    })),
            );
            tools = tools.child(
                Button::new("lineage-fit")
                    .with_variant(ButtonVariant::Secondary)
                    .small()
                    .label("适应画板")
                    .on_click(cx.listener(|this, _, window, cx| {
                        let viewport = window.viewport_size();
                        this.fit_stage(viewport, cx);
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
            content = content.child(tools);

            let metrics = sql_lineage_cards::Metrics::for_theme(cx);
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

            // 画板视口：高度由拖拽决定，内容超出就双轴滚动（图不设上限，靠滚动看）
            let right_handle = resize_handle::<StageResize, DragGhost>(
                "lineage-stage-width",
                Axis::Horizontal,
            )
            .inside(HandleEdge::Trailing)
            .on_drag(StageResize, |_, _, _, cx| cx.new(|_| DragGhost))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this: &mut Self, event: &MouseDownEvent, _window, _cx| {
                    this.drag = Some(DragFrom {
                        axis: Axis::Horizontal,
                        x: f32::from(event.position.x),
                        y: f32::from(event.position.y),
                        width: this.stage_width,
                        height: this.stage_height,
                    });
                }),
            );
            let bottom_handle =
                resize_handle::<StageResize, DragGhost>("lineage-stage-height", Axis::Vertical)
                    .inside(HandleEdge::Trailing)
                    .on_drag(StageResize, |_, _, _, cx| cx.new(|_| DragGhost))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this: &mut Self, event: &MouseDownEvent, _window, _cx| {
                            this.drag = Some(DragFrom {
                                axis: Axis::Vertical,
                                x: f32::from(event.position.x),
                                y: f32::from(event.position.y),
                                width: this.stage_width,
                                height: this.stage_height,
                            });
                        }),
                    );

            let mut stage = div()
                .id("lineage-stage")
                .relative()
                .w_full()
                .h(px(self.stage_height))
                .on_drag_move(
                    cx.listener(|this: &mut Self, event: &DragMoveEvent<StageResize>, window, cx| {
                        let Some(from) = this.drag else {
                            return;
                        };
                        let viewport = window.viewport_size();
                        this.resize_stage(from, event.event.position, viewport);
                        cx.notify();
                    }),
                )
                .child(div().size_full().overflow_scrollbar().child(board))
                .child(right_handle)
                .child(bottom_handle);

            // 链条浮层：贴画板右上、可关；不参与画板布局，所以不会挪动卡片坐标
            if self.chain_shown {
                if let Some(chain) = self.chain.clone() {
                    let panel_width = (self.stage_width * 0.42).clamp(280.0, 460.0);
                    let panel_height = (self.stage_height - 16.0).max(160.0);
                    stage = stage.child(chain_panel(
                        &chain,
                        &self.folded,
                        &mono,
                        colors.list,
                        colors.border,
                        muted,
                        colors.foreground,
                        panel_width,
                        panel_height,
                        cx,
                    ));
                }
            }
            content = content.child(stage);
        } else {
            content = content.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from("这条语句没有可画的结构")),
            );
        }

        if let Some(problem) = self.state.problem.clone() {
            content = content.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(problem)),
            );
        }
        if let Some(lineage_view) = self.state.lineage.as_ref() {
            for note in &lineage_view.notes {
                content = content.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(SharedString::from(note.clone())),
                );
            }
        }

        let close = Button::new("sql-lineage-close")
            .with_variant(ButtonVariant::Ghost)
            .small()
            .label("关闭")
            .on_click(|_, window, cx| window.close_dialog(cx));

        let mut footer = DialogFooter::new();
        if let Some(source) = self.state.detail.clone() {
            footer = footer.child(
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

        div().v_flex().w_full().gap_2().child(content).child(footer.child(close))
    }
}

/// 链条浮层：当前列 → 上游，树形（分支各占一行，不拍平）
#[allow(clippy::too_many_arguments)]
fn chain_panel(
    chain: &ColumnChainView,
    folded: &HashSet<String>,
    mono: &SharedString,
    bg: gpui_kit::Hsla,
    border: gpui_kit::Hsla,
    muted: gpui_kit::Hsla,
    foreground: gpui_kit::Hsla,
    width: f32,
    height: f32,
    cx: &mut Context<LineageDialog>,
) -> AnyElement {
    let on_fold = cx.listener(|this, key: &String, _window, cx| {
        this.fold(key.clone());
        cx.notify();
    });
    let on_fold: Rc<dyn Fn(String, &mut Window, &mut App)> =
        Rc::new(move |key, window, cx| on_fold(&key, window, cx));
    let theme = cx.theme().clone();
    let mut tree = div().v_flex().w_full().gap_1();
    tree = tree.child(chain_node(
        &chain.root,
        String::new(),
        0,
        folded,
        &on_fold,
        &theme,
    ));

    let mut panel = div()
        .absolute()
        .top_2()
        .right_2()
        .w(px(width))
        .max_h(px(height))
        .overflow_y_scrollbar()
        .v_flex()
        .gap_1()
        .p_2()
        .rounded_sm()
        .border_1()
        .border_color(border)
        .bg(bg)
        .shadow_lg()
        .child(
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
                        .text_color(foreground)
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
        )
        .child(tree);
    for note in &chain.notes {
        panel = panel.child(
            div()
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(note.clone())),
        );
    }
    panel.into_any_element()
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

    let mut node = div()
        .v_flex()
        .w_full()
        .gap_0p5()
        .child(head);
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
