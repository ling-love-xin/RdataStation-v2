// 责任: 宿主侧的**解释查询 / 执行计划窗口**——三层计划（物理 / 优化后 / 优化前）+ 剖析 +
// 树 | SQL 切换 + 节点详情 + 引擎原文。
//
// 为什么是窗口（与血缘、方言转换同一口径，用户裁决）：
//   1. 计划树要能拖宽、能放到另一块屏、能两边对照看——那是一个分析视图，不是一次确认；
//   2. 同一文档里可能有多段查询，每次点「解释查询」新开一扇窗（**多实例**），互不干扰。
//
// 版式（自上而下）：
//   `TitleBar` → `PanelToolbar`（左：来源徽标 + 方言 + 摘要 + 错误横幅；右：三段视图 /
//   优化后子开关 / 重新取计划 / 详情栏开关）→ 主体（左：计划树 + 原始输出折叠条；右：节点详情）
//   → `StatusBar`。
//
// 口径：
//   - **来源不可选**：DuckDB 走引擎真实三层计划；其余方言由 `editor-services` 给
//     `静态计划（本地推导）`，并在工具条上写明原因——绝不把静态计划伪装成引擎计划；
//   - 剖析（「实」档）**会真执行**这条语句，只对只读语句开入口（写语句的剖析会改数据）；
//   - 本文件不解析任何计划文本：树 / 原文 / 指标都来自 `rds_sql::explain` 的中性模型。

use std::collections::HashSet;

use editor_model::sql_panel::SqlPanelState;
use editor_services::sql::plan::plan_panel;
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::description_list::DescriptionList;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Icon, Root, Sizable as _, TitleBar, WindowExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rds_sql::explain::{PlanLayer, PlanNode, PlanOrigin, PlanSet, PlanTree, ProfileRun};
use rds_sql::SqlDialect;
use workbench_shell::panel_toolbar::PanelToolbar;
use workbench_shell::ui::TITLE_BAR_HEIGHT;

use crate::explain_ports::ExplainGateway;

/// 详情栏默认宽度（rem）与可拖范围（px）
const DETAIL_REM: f32 = 22.0;
const DETAIL_MIN: f32 = 240.0;
const DETAIL_MAX: f32 = 620.0;
/// 原始输出折叠区展开后的高度（rem）
const RAW_REM: f32 = 12.0;

/// 窗口最小尺寸（px）：计划树与详情栏并排后仍要留得住两侧内容。
///
/// 写成常量而不是内联数字：结构尺寸一律走常量（见 `gpui-kit-dev` 的「结构尺寸」口径），
/// 也让 `ui_guard` 的裸像素扫描不把它当随手数字放行。
const EXPLAIN_MIN_WIDTH: f32 = 900.0;
const EXPLAIN_MIN_HEIGHT: f32 = 560.0;

/// 打开解释查询窗口
///
/// `conn_id` 是这条文档绑定的连接（`None` = 跟随活动连接）；能不能出真实计划由引擎决定，
/// 这里不按方言猜。
pub fn open_explain_window(
    window: &mut Window,
    cx: &mut App,
    sql: String,
    dialect: SqlDialect,
    conn_id: Option<String>,
) {
    let mut options = TitleBar::window_options();
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some("解释查询".into());
    }
    options.window_min_size = Some(Size::new(
        px(EXPLAIN_MIN_WIDTH),
        px(EXPLAIN_MIN_HEIGHT),
    ));
    // 0.13：`open_window` 返回 `Task<Result<WindowHandle>>`，窗口在任务被 poll 时创建，
    // 失败提示要等任务结束才发得出；宿主窗口句柄先取好，通知推回原窗口。
    let owner = window.window_handle();
    let opened = cx.open_window(options, move |window, cx| {
        crate::apply_window_settings(window, cx);
        let view: AnyView = cx
            .new(|cx| ExplainWindow::new(sql.clone(), dialect, conn_id.clone(), window, cx))
            .into();
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |cx| {
        if let Err(err) = opened.await {
            eprintln!("[explain] 打开解释查询窗口失败: {err}");
            let _ = owner.update(cx, |_, window, cx| {
                window.push_notification(Notification::error("无法打开解释查询窗口"), cx);
            });
        }
    })
    .detach();
}

/// 主体三段视图（用户口径：计划 / 优化后 / 剖析）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExplainView {
    Plan,
    Optimized,
    Profile,
}

impl ExplainView {
    fn index(self) -> usize {
        match self {
            Self::Plan => 0,
            Self::Optimized => 1,
            Self::Profile => 2,
        }
    }

    fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Optimized,
            2 => Self::Profile,
            _ => Self::Plan,
        }
    }
}

/// 「优化后」段的两种呈现：树 / `EXPLAIN (SQL)` 原文
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptMode {
    Tree,
    Sql,
}

/// 首关键字是不是只读语句（剖析唯一的门槛）
///
/// 这是**展示层的闸门**，不是安全边界：真正的写保护在引擎（`dml_confirmed` / 策略解算）。
/// 认不出的一律当写语句（宁可少给一次剖析，也不拿用户的数据做实验）。
fn statement_is_read_only(sql: &str) -> bool {
    let head = sql
        .trim_start()
        .trim_start_matches('(')
        .trim_start()
        .split(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        head.as_str(),
        "select" | "with" | "values" | "table" | "describe" | "summarize" | "pivot" | "unpivot"
    )
}

/// 按「从根往下的下标序列」取节点（选中 / 收起都用这一条路径表示）
fn node_at_path<'a>(root: &'a PlanNode, path: &[u32]) -> Option<&'a PlanNode> {
    let mut node = root;
    for index in path {
        node = node.children.get(*index as usize)?;
    }
    Some(node)
}

pub struct ExplainWindow {
    sql: String,
    dialect: SqlDialect,
    conn_id: Option<String>,
    gateway: Option<ExplainGateway>,
    /// 引擎真实计划（三层 + 原文）；`None` = 只有静态计划
    set: Option<PlanSet>,
    /// 剖析结果（点了「运行剖析」才有）
    profile: Option<ProfileRun>,
    /// 非 DuckDB / 真实计划取失败时的静态计划（本地推导）
    static_state: SqlPanelState,
    view: ExplainView,
    opt_mode: OptMode,
    opt_layer: PlanLayer,
    /// 当前选中的节点（路径 = 从根往下的下标序列）
    selected: Option<Vec<u32>>,
    /// 收起的子树（存该子树的根路径）
    collapsed: HashSet<Vec<u32>>,
    raw_open: bool,
    detail_open: bool,
    error: Option<String>,
    profile_error: Option<String>,
}

impl ExplainWindow {
    fn new(
        sql: String,
        dialect: SqlDialect,
        conn_id: Option<String>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let static_state = plan_panel(&sql, 0, dialect);
        let gateway = match ExplainGateway::new() {
            Ok(gateway) => Some(gateway),
            Err(reason) => {
                tracing::warn!(%reason, "解释查询：执行通道建不起来，只显示静态计划");
                None
            }
        };
        let mut this = Self {
            sql,
            dialect,
            conn_id,
            gateway,
            set: None,
            profile: None,
            static_state,
            view: ExplainView::Plan,
            opt_mode: OptMode::Tree,
            opt_layer: PlanLayer::Optimized,
            selected: None,
            collapsed: HashSet::new(),
            raw_open: false,
            detail_open: true,
            error: None,
            profile_error: None,
        };
        this.reload(_window, cx);
        this
    }

    /// 取计划（同步；一条 `EXPLAIN` 很快）。取不到就退回静态计划并把原因写到 `error`。
    fn reload(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.set = None;
        self.profile = None;
        self.profile_error = None;
        self.selected = None;
        self.collapsed.clear();
        let Some(gateway) = self.gateway.as_ref() else {
            self.error = Some("执行通道建不起来，只能看静态计划（本地推导）".to_string());
            cx.notify();
            return;
        };
        match gateway.plan(self.conn_id.clone(), self.sql.clone()) {
            Ok(set) => {
                self.selected = set
                    .physical()
                    .and_then(|tree| tree.root.as_ref())
                    .map(|_| Vec::new());
                self.set = Some(set);
                self.error = None;
            }
            Err(reason) => self.error = Some(reason),
        }
        cx.notify();
    }

    fn load_profile(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.profile.is_some() || !self.is_read_only() {
            cx.notify();
            return;
        }
        let Some(gateway) = self.gateway.as_ref() else {
            self.profile_error = Some("执行通道建不起来".to_string());
            cx.notify();
            return;
        };
        match gateway.profile(self.conn_id.clone(), self.sql.clone()) {
            Ok(profile) => {
                self.selected = profile.root.as_ref().map(|_| Vec::new());
                self.profile = Some(profile);
                self.profile_error = None;
            }
            Err(reason) => self.profile_error = Some(reason),
        }
        cx.notify();
    }

    fn origin(&self) -> PlanOrigin {
        self.set
            .as_ref()
            .map(|set| set.origin)
            .unwrap_or(PlanOrigin::Static)
    }

    /// 只读语句才允许剖析（剖析会真执行；写语句会改数据）
    fn is_read_only(&self) -> bool {
        statement_is_read_only(&self.sql)
    }

    /// 当前视图该显示的树（物理 / 优化后 / 优化前）
    fn current_tree(&self) -> Option<&PlanTree> {
        match self.view {
            ExplainView::Plan => self.set.as_ref().and_then(|set| set.tree(PlanLayer::Physical)),
            ExplainView::Optimized => self.set.as_ref().and_then(|set| set.tree(self.opt_layer)),
            ExplainView::Profile => None,
        }
    }

    fn current_root(&self) -> Option<&PlanNode> {
        if self.view == ExplainView::Profile {
            return self.profile.as_ref().and_then(|run| run.root.as_ref());
        }
        self.current_tree().and_then(|tree| tree.root.as_ref())
    }

    /// 当前视图的引擎原文（原始输出折叠条用；剖析取剖析原文）
    fn current_raw(&self) -> Option<String> {
        if self.view == ExplainView::Profile {
            return self.profile.as_ref().map(|run| run.raw.clone());
        }
        self.current_tree().map(|tree| tree.raw.clone())
    }

    fn selected_node(&self) -> Option<&PlanNode> {
        let path = self.selected.as_ref()?;
        node_at_path(self.current_root()?, path)
    }
}

impl Render for ExplainWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = theme.colors;

        let mut root = div()
            .id("explain-window-root")
            .size_full()
            .v_flex()
            .bg(colors.background)
            .child(self.render_title_bar(&theme))
            .child(self.render_toolbar(&theme, cx));

        // 错误横幅：真实计划取不到时明确说明，下面退回静态计划
        if let Some(reason) = self.error.clone() {
            root = root.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .flex_none()
                    .px_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(colors.border)
                    .bg(colors.popover)
                    .text_xs()
                    .text_color(colors.warning)
                    .child(Icon::new(IconName::CircleAlert).size_3p5())
                    .child(SharedString::from(reason)),
            );
        }

        root = root.child(self.render_body(&theme, cx));
        root.child(self.render_status(&theme))
    }
}

impl ExplainWindow {
    fn render_title_bar(&self, theme: &gpui_kit::component::Theme) -> impl IntoElement {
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
                    .child(Icon::new(IconName::ListTree).size_4())
                    .child("解释查询")
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.colors.muted_foreground)
                            .child(SharedString::from(self.origin().tier().to_string())),
                    ),
            )
    }

    fn render_toolbar(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = theme.colors;
        let origin = self.origin();
        let badge_color = if origin == PlanOrigin::Real {
            colors.success
        } else {
            colors.warning
        };
        let summary = match self.set.as_ref() {
            Some(set) => match set.physical() {
                Some(tree) if tree.ok() => {
                    format!("{} 个算子 · 深 {} 层", tree.node_count(), tree.depth())
                }
                Some(tree) => format!(
                    "引擎计划解析不了：{}",
                    tree.parse_error.clone().unwrap_or_else(|| "未知原因".to_string())
                ),
                None => "引擎没给物理计划（看「原始输出」）".to_string(),
            },
            None => self.static_state.summary.clone(),
        };

        let left = div()
            .h_flex()
            .items_center()
            .gap_2()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .flex_none()
                    .px_1p5()
                    .rounded_sm()
                    .border_1()
                    .border_color(badge_color)
                    .text_xs()
                    .text_color(badge_color)
                    .child(SharedString::from(origin.label().to_string())),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(SharedString::from(self.dialect.name().to_string())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(colors.foreground)
                    .text_ellipsis()
                    .child(SharedString::from(summary)),
            );

        let mut bar = PanelToolbar::new("explain-toolbar").left(left);

        // 右：详情栏开关
        bar = bar.right(
            Button::new("explain-detail-toggle")
                .with_variant(ButtonVariant::Ghost)
                .small()
                .icon(if self.detail_open {
                    IconName::PanelRight
                } else {
                    IconName::PanelRightOpen
                })
                .tooltip("详情栏")
                .toggled(self.detail_open)
                .on_click(cx.listener(|this, _, _window, cx| {
                    this.detail_open = !this.detail_open;
                    cx.notify();
                })),
        );
        // 右：重新取计划
        bar = bar.right(
            Button::new("explain-reload")
                .with_variant(ButtonVariant::Ghost)
                .small()
                .icon(IconName::RefreshCw)
                .tooltip("重新取计划")
                .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
        );

        // 右：「优化后」段的 树|SQL 与 优化前 子开关
        if self.view == ExplainView::Optimized {
            bar = bar.right(
                Button::new("explain-opt-mode")
                    .with_variant(ButtonVariant::Ghost)
                    .small()
                    .label(if self.opt_mode == OptMode::Tree {
                        "树"
                    } else {
                        "SQL"
                    })
                    .tooltip("树 / EXPLAIN (SQL) 原文")
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.opt_mode = match this.opt_mode {
                            OptMode::Tree => OptMode::Sql,
                            OptMode::Sql => OptMode::Tree,
                        };
                        cx.notify();
                    })),
            );
            bar = bar.right(
                Button::new("explain-opt-layer")
                    .with_variant(ButtonVariant::Ghost)
                    .small()
                    .label(if self.opt_layer == PlanLayer::PreOptimized {
                        "优化前"
                    } else {
                        "优化后"
                    })
                    .tooltip("在「优化后」与「优化前」之间切换")
                    .toggled(self.opt_layer == PlanLayer::PreOptimized)
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.opt_layer = match this.opt_layer {
                            PlanLayer::Optimized => PlanLayer::PreOptimized,
                            _ => PlanLayer::Optimized,
                        };
                        this.selected = None;
                        this.collapsed.clear();
                        cx.notify();
                    })),
            );
        }

        // 右：三段视图（只有拿到引擎计划才有「优化后 / 剖析」两段——静态计划没有这两层）
        if self.set.is_some() {
            return bar
                .right(
                    TabBar::new("explain-views")
                        .segmented()
                        .selected_index(self.view.index())
                        .on_click(cx.listener(|this, index: &usize, window, cx| {
                            let next = ExplainView::from_index(*index);
                            if this.view == next {
                                return;
                            }
                            this.view = next;
                            this.selected = this.current_root().map(|_| Vec::new());
                            // 三棵树的形状不同（4 / 5 / 4 节点），收起态跟着换树作废
                            this.collapsed.clear();
                            cx.notify();
                            if next == ExplainView::Profile {
                                this.load_profile(window, cx);
                            }
                        }))
                        .child(Tab::new().label("计划"))
                        .child(Tab::new().label("优化后"))
                        .child(Tab::new().label("剖析")),
                );
        }
        bar
    }

    fn render_body(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = theme.colors;
        let font_size = theme.font_size;

        let main: AnyElement = if self.set.is_some() {
            self.render_real_view(theme, cx)
        } else {
            self.render_static_view(theme)
        };

        let mut split = h_resizable("explain-split").child(resizable_panel().child(main));
        if self.detail_open {
            split = split.child(
                resizable_panel()
                    .child(
                        div()
                            .size_full()
                            .min_w_0()
                            .border_l_1()
                            .border_color(colors.border)
                            .child(self.render_detail(theme, cx)),
                    )
                    .size(px((font_size * DETAIL_REM).into()))
                    .size_range(px(DETAIL_MIN)..px(DETAIL_MAX)),
            );
        }

        div()
            .h_flex()
            .items_stretch()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(split)
    }

    /// 真实计划：树（或 SQL 原文）+ 原始输出
    fn render_real_view(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = theme.colors;
        let mono = theme.mono_font_family.clone();

        // 剖析段：没跑过就只放一个明确入口（不自动执行写语句）
        if self.view == ExplainView::Profile && self.profile.is_none() {
            let mut box_ = div()
                .v_flex()
                .gap_2()
                .p_4()
                .text_xs()
                .text_color(colors.muted_foreground);
            if let Some(reason) = self.profile_error.clone() {
                box_ = box_.child(
                    div()
                        .text_color(colors.danger)
                        .child(SharedString::from(reason)),
                );
            } else if !self.is_read_only() {
                box_ = box_.child(SharedString::from(
                    "这条路只对只读语句开剖析：剖析会真执行一次该语句，写语句会改数据。",
                ));
            } else {
                box_ = box_.child(
                    Button::new("explain-run-profile")
                        .with_variant(ButtonVariant::Secondary)
                        .small()
                        .icon(IconName::Play)
                        .label("运行剖析（会执行一次这条语句）")
                        .on_click(cx.listener(|this, _, window, cx| this.load_profile(window, cx))),
                );
            }
            return box_.into_any_element();
        }

        // 优化后 + SQL 模式：只读原文（不执行、不回写）
        if self.view == ExplainView::Optimized && self.opt_mode == OptMode::Sql {
            let sql = self
                .set
                .as_ref()
                .and_then(|set| set.optimized_sql.clone())
                .unwrap_or_else(|| "引擎没有给出优化后 SQL".to_string());
            return div()
                .v_flex()
                .size_full()
                .min_h_0()
                .p_3()
                .gap_1()
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(colors.muted_foreground)
                        .child("EXPLAIN (SQL)：优化器重写后的等价语句（内部名，不可执行）"),
                )
                .child(
                    div()
                        .id("explain-optimized-sql")
                        .flex_1()
                        .min_h_0()
                        .overflow_scrollbar()
                        .font_family(mono)
                        .text_xs()
                        .text_color(colors.foreground)
                        .child(SharedString::from(sql)),
                )
                .into_any_element();
        }

        // 剖析段：用剖析树（带运行期事实）
        if self.view == ExplainView::Profile {
            let Some(run) = self.profile.as_ref() else {
                return div().into_any_element();
            };
            let Some(root) = run.root.clone() else {
                let mut box_ = div()
                    .v_flex()
                    .gap_2()
                    .p_4()
                    .text_xs()
                    .text_color(colors.warning)
                    .child(SharedString::from(
                        run.parse_error
                            .clone()
                            .unwrap_or_else(|| "剖析树解析不了（看原文）".to_string()),
                    ));
                if run.raw.is_empty() {
                    box_ = box_.child(SharedString::from("剖析文件没有内容。"));
                }
                return self.render_rows_area(theme, vec![box_.into_any_element()], cx);
            };
            let rows = self.plan_rows(theme, &root, cx);
            return self.render_rows_area(theme, rows, cx);
        }

        // 计划 / 优化后（树）
        let Some(tree) = self.current_tree().cloned() else {
            return div()
                .p_4()
                .text_xs()
                .text_color(colors.muted_foreground)
                .child("这一层引擎没给（看「原始输出」）")
                .into_any_element();
        };
        if !tree.ok() {
            let reason = tree
                .parse_error
                .clone()
                .unwrap_or_else(|| "解析失败".to_string());
            let rows = vec![div()
                .p_4()
                .text_xs()
                .text_color(colors.warning)
                .child(SharedString::from(format!(
                    "{}：{}",
                    tree.layer.label(),
                    reason
                )))
                .into_any_element()];
            return self.render_rows_area(theme, rows, cx);
        }
        let Some(root) = tree.root.clone() else {
            return div()
                .p_4()
                .text_xs()
                .text_color(colors.muted_foreground)
                .child("这一层没有节点（看「原始输出」）")
                .into_any_element();
        };
        let rows = self.plan_rows(theme, &root, cx);
        self.render_rows_area(theme, rows, cx)
    }

    /// 树行 + 底部「原始输出」折叠条
    fn render_rows_area(
        &self,
        theme: &gpui_kit::component::Theme,
        rows: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = theme.colors;
        let mono = theme.mono_font_family.clone();
        let raw = self.current_raw();

        let mut tree_box = div()
            .id("explain-tree")
            .v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_scrollbar()
            .child(div().v_flex().w_full().py_1().children(rows));

        if self.raw_open {
            let text = raw.clone().unwrap_or_default();
            tree_box = tree_box.child(
                div()
                    .w_full()
                    .flex_none()
                    .border_t_1()
                    .border_color(colors.border)
                    .bg(colors.popover)
                    .p_2()
                    .child(
                        div()
                            .id("explain-raw-text")
                            .h(rems(RAW_REM))
                            .overflow_scrollbar()
                            .font_family(mono.clone())
                            .text_xs()
                            .text_color(colors.muted_foreground)
                            .child(SharedString::from(text)),
                    ),
            );
        }

        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .child(tree_box)
            .when(raw.is_some(), |area| {
                area.child(
                    div()
                        .h_flex()
                        .flex_none()
                        .w_full()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .border_t_1()
                        .border_color(colors.border)
                        .bg(colors.toolbar_background)
                        .child(
                            Button::new("explain-raw-toggle")
                                .with_variant(ButtonVariant::Ghost)
                                .small()
                                .icon(if self.raw_open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .label("原始输出（引擎原文）")
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.raw_open = !this.raw_open;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .into_any_element()
    }

    /// 静态计划（本地推导）：sqlglot 给的步骤按深度缩进列出
    fn render_static_view(&self, theme: &gpui_kit::component::Theme) -> AnyElement {
        let colors = theme.colors;
        let state = &self.static_state;

        if let Some(problem) = state.problem.clone() {
            return div()
                .p_4()
                .text_xs()
                .text_color(colors.warning)
                .child(SharedString::from(problem))
                .into_any_element();
        }
        let Some(plan) = state.plan.clone() else {
            return div()
                .p_4()
                .text_xs()
                .text_color(colors.muted_foreground)
                .child(SharedString::from("这条语句没有算子图（DDL / 空语句）"))
                .into_any_element();
        };

        let mut rows = div().v_flex().w_full().gap_0p5().py_1();
        for step in plan.steps {
            rows = rows.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .pl(rems(0.8 + step.depth as f32 * 1.1))
                    .pr_2()
                    .py_1()
                    .text_xs()
                    .text_color(colors.foreground)
                    .child(
                        div()
                            .flex_none()
                            .px_1()
                            .rounded_sm()
                            .bg(colors.popover)
                            .text_color(colors.muted_foreground)
                            .child(SharedString::from(step.kind.clone())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_ellipsis()
                            .child(SharedString::from(step.label.clone())),
                    ),
            );
        }

        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(colors.border)
                    .bg(colors.popover)
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(Icon::new(IconName::Info).size_3p5())
                    .child(SharedString::from("静态计划（本地推导）：这条连接没有结构化计划")),
            )
            .child(
                div()
                    .id("explain-static-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_scrollbar()
                    .child(rows),
            )
            .into_any_element()
    }

    /// 一棵树 → 行（收起的子树不展开；选中行高亮；每行最多两行）
    fn plan_rows(
        &self,
        theme: &gpui_kit::component::Theme,
        root: &PlanNode,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        self.push_rows(theme, root, Vec::new(), 0, &mut rows, cx);
        rows
    }

    fn push_rows(
        &self,
        theme: &gpui_kit::component::Theme,
        node: &PlanNode,
        path: Vec<u32>,
        depth: usize,
        rows: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let colors = theme.colors;
        let mono = theme.mono_font_family.clone();
        let selected = self.selected.as_deref() == Some(path.as_slice());
        let collapsed = self.collapsed.contains(&path);
        let has_children = !node.children.is_empty();
        let key = path
            .iter()
            .map(|index| index.to_string())
            .collect::<Vec<_>>()
            .join("-");
        let key = if key.is_empty() {
            "root".to_string()
        } else {
            key
        };

        // 行首：展开/收起（没有子节点时占位，保证缩进对齐）
        let glyph = if !has_children {
            IconName::Minus
        } else if collapsed {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        let toggle_path = path.clone();
        let toggle = Button::new(SharedString::from(format!("explain-open-{key}")))
            .with_variant(ButtonVariant::Ghost)
            .small()
            .icon(glyph)
            .disabled(!has_children)
            .on_click(cx.listener(move |this, _, _window, cx| {
                if this.collapsed.contains(&toggle_path) {
                    this.collapsed.remove(&toggle_path);
                } else {
                    this.collapsed.insert(toggle_path.clone());
                }
                cx.notify();
            }));

        // 第一行：算子 + 估算行数 + 运行期摘要
        let mut head = div()
            .h_flex()
            .items_center()
            .gap_2()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .flex_none()
                    .font_family(mono.clone())
                    .text_sm()
                    .text_color(if node.is_type_adaptation() {
                        colors.muted_foreground
                    } else {
                        colors.foreground
                    })
                    .child(SharedString::from(node.label().to_string())),
            );
        if let Some(rows_est) = node.estimated_rows {
            head = head.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(SharedString::from(format!("估算 {rows_est} 行"))),
            );
        }
        if let Some(actual) = node.actual_summary() {
            head = head.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(colors.success)
                    .child(SharedString::from(actual)),
            );
        }

        // 第二行：引擎描述（超宽省略——卡片行最多两行）
        let mut body = div().v_flex().flex_1().min_w_0().gap_0p5().child(head);
        if let Some(second) = node.secondary() {
            body = body.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .text_ellipsis()
                    .child(SharedString::from(second)),
            );
        }

        let select_path = path.clone();
        rows.push(
            div()
                .id(SharedString::from(format!("explain-row-{key}")))
                .h_flex()
                .items_start()
                .gap_1()
                .w_full()
                .pl(rems(0.6 + depth as f32 * 1.1))
                .pr_2()
                .py_1()
                .border_b_1()
                .border_color(colors.border_variant)
                .when(selected, |row| row.bg(colors.list_active))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _window, cx| {
                    this.selected = Some(select_path.clone());
                    cx.notify();
                }))
                .child(toggle)
                .child(body)
                .into_any_element(),
        );

        if !collapsed {
            for (index, child) in node.children.iter().enumerate() {
                let mut child_path = path.clone();
                child_path.push(index as u32);
                self.push_rows(theme, child, child_path, depth + 1, rows, cx);
            }
        }
    }

    /// 详情栏：选中节点的全量信息 + 源表扫描 + （剖析）全局指标
    fn render_detail(
        &self,
        theme: &gpui_kit::component::Theme,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = theme.colors;
        let mono = theme.mono_font_family.clone();
        let mut stack = div().v_flex().gap_2().p_3().text_xs().text_color(colors.foreground);

        match self.selected_node() {
            Some(node) => {
                stack = stack.child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(mono.clone())
                        .child(SharedString::from(node.label().to_string())),
                );
                let mut list = DescriptionList::vertical().label_width(rems(6.5)).bordered(false);
                list = list.item("算子", node.operator.clone(), 1);
                if let Some(rows_est) = node.estimated_rows {
                    list = list.item("估算行数", rows_est.to_string(), 1);
                }
                if let Some(cost) = node.estimated_cost {
                    list = list.item("估算代价", format!("{cost:.2}"), 1);
                }
                if let Some(facts) = node.actual.as_ref() {
                    if let Some(type_name) = facts.type_name.clone() {
                        list = list.item("运行类型", type_name, 1);
                    }
                    if let Some(timing) = facts.timing {
                        list = list.item("累计耗时", format!("{timing:.3} s"), 1);
                    }
                    if let Some(rows) = facts.intermediate_rows {
                        list = list.item("中间行数", rows.to_string(), 1);
                    }
                    if let Some(bytes) = facts.intermediate_bytes {
                        list = list.item("中间体积", format!("{bytes} B"), 1);
                    }
                    if let Some(rows) = facts.rows_scanned {
                        list = list.item("扫描行数", rows.to_string(), 1);
                    }
                    if let Some(groups) = facts.row_groups_scanned {
                        let total = facts
                            .row_groups_total
                            .map(|total| format!(" / {total}"))
                            .unwrap_or_default();
                        list = list.item("row group", format!("{groups}{total}"), 1);
                    }
                }
                if !node.extra_info.is_empty() {
                    list = list.separator();
                    for (key, value) in node.extra_info.iter() {
                        list = list.item(key.clone(), value.clone(), 1);
                    }
                }
                stack = stack.child(list);
            }
            None => {
                stack = stack.child(
                    div()
                        .text_color(colors.muted_foreground)
                        .child("点左边的算子看它的全量信息"),
                );
            }
        }

        // 源表扫描：哪些表被整表扫了、过滤有没有下推进扫描
        if let Some(tree) = self.current_tree() {
            let scans = tree.source_scans();
            if !scans.is_empty() {
                stack = stack.child(
                    div()
                        .flex_none()
                        .pt_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("源表扫描"),
                );
                let mut list = DescriptionList::vertical().label_width(rems(6.5)).bordered(false);
                for (_, facts) in scans {
                    list = list.item(
                        facts.table.clone().unwrap_or_else(|| facts.operator.clone()),
                        facts.summary(),
                        1,
                    );
                }
                stack = stack.child(list);
            }
        }

        // 剖析：全局指标（按命名空间；只列有值的项，避免 95 行全零噪声）
        if self.view == ExplainView::Profile
            && let Some(run) = self.profile.as_ref()
        {
            if let Some(total) = run.total_ms() {
                stack = stack.child(
                    div()
                        .flex_none()
                        .pt_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(SharedString::from(format!("全局 · 总耗时 {total:.2} ms"))),
                );
            }
            let mut list = DescriptionList::vertical().label_width(rems(9.0)).bordered(false);
            let mut shown = 0usize;
            let mut hidden = 0usize;
            for (namespace, values) in run.groups() {
                for (name, value) in values {
                    let plain = value.trim().to_string();
                    let non_zero = plain != "0" && plain != "0.0" && plain != "0.000000";
                    if !non_zero {
                        hidden += 1;
                        continue;
                    }
                    shown += 1;
                    if shown <= 40 {
                        list = list.item(format!("{namespace}.{name}"), plain, 1);
                    }
                }
            }
            if shown > 0 {
                stack = stack.child(list);
            }
            if hidden > 0 || shown > 40 {
                stack = stack.child(
                    div()
                        .text_color(colors.muted_foreground)
                        .child(SharedString::from(format!(
                            "另有 {hidden} 项为 0{}（完整 95 项见「原始输出」）",
                            if shown > 40 {
                                format!("、{} 项未列出", shown - 40)
                            } else {
                                String::new()
                            }
                        ))),
                );
            }
        }

        div()
            .id("explain-detail")
            .size_full()
            .overflow_scrollbar()
            .child(stack)
            .into_any_element()
    }

    fn render_status(&self, theme: &gpui_kit::component::Theme) -> impl IntoElement {
        let colors = theme.colors;
        let mut notes: Vec<String> = Vec::new();
        notes.push(self.origin().tier().to_string());
        if let Some(set) = self.set.as_ref() {
            for layer in [PlanLayer::Physical, PlanLayer::Optimized, PlanLayer::PreOptimized] {
                if set.tree(layer).is_some() {
                    notes.push(format!("{} ✓", layer.label()));
                }
            }
            let missing = set.missing();
            if !missing.is_empty() {
                notes.push(format!(
                    "缺 {}",
                    missing
                        .iter()
                        .map(|layer| layer.label())
                        .collect::<Vec<_>>()
                        .join(" / ")
                ));
            }
        } else {
            notes.push(format!("{} 步（本地推导）", self.static_state.plan.as_ref().map_or(0, |plan| plan.steps.len())));
        }
        if let Some(profile) = self.profile.as_ref()
            && let Some(ms) = profile.total_ms()
        {
            notes.push(format!("剖析 {ms:.2} ms"));
        }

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
                .child(SharedString::from(match self.current_root() {
                    Some(root) => format!("{} 个算子", root.node_count()),
                    None => "0 个算子".to_string(),
                })),
        );
        status
    }
}

#[cfg(test)]
mod tests {
    use super::{node_at_path, statement_is_read_only};
    use rds_sql::explain::PlanNode;

    /// 剖析闸门：只读放行、认不出的一律拦下
    #[test]
    fn profile_gate_only_lets_read_only_statements_through() {
        for sql in [
            "SELECT 1",
            "select * from t",
            "  WITH a AS (SELECT 1) SELECT * FROM a",
            "(SELECT 1) UNION ALL (SELECT 2)",
            "VALUES (1), (2)",
            "DESCRIBE t",
        ] {
            assert!(statement_is_read_only(sql), "应当放行：{sql}");
        }
        for sql in [
            "INSERT INTO t VALUES (1)",
            "update t set a = 1",
            "DELETE FROM t",
            "CREATE TABLE t(a INT)",
            "DROP TABLE t",
            "",
        ] {
            assert!(!statement_is_read_only(sql), "应当拦下：{sql}");
        }
    }

    /// 选中 / 收起都用「下标序列」表示：取节点必须与树的实际结构一致
    #[test]
    fn node_at_path_follows_children_order() {
        let mut root = PlanNode::new("PROJECTION");
        let mut join = PlanNode::new("HASH_JOIN");
        join.children.push(PlanNode::new("SEQ_SCAN:a"));
        join.children.push(PlanNode::new("SEQ_SCAN:b"));
        root.children.push(join);
        root.children.push(PlanNode::new("FILTER"));

        assert_eq!(node_at_path(&root, &[]).map(|n| n.operator.as_str()), Some("PROJECTION"));
        assert_eq!(node_at_path(&root, &[0]).map(|n| n.operator.as_str()), Some("HASH_JOIN"));
        assert_eq!(
            node_at_path(&root, &[0, 1]).map(|n| n.operator.as_str()),
            Some("SEQ_SCAN:b")
        );
        assert_eq!(node_at_path(&root, &[1]).map(|n| n.operator.as_str()), Some("FILTER"));
        assert!(node_at_path(&root, &[2]).is_none());
        assert!(node_at_path(&root, &[0, 0, 0]).is_none());
    }
}
