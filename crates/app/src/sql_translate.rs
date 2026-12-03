// 责任: 宿主侧的**方言转换窗口**——工具栏 → 原文对比（组件 diff）→ 管道回执 → 三个 tab。
//
// 为什么从弹窗换成窗口（用户裁决 2026-12-04）：
//   1. 弹窗 surface 宽度只认 `Dialog::props.width`（默认 448），diff 与回执都放不下；
//   2. 转换是「一个分析视图」：可拖、可缩放、可放到另一块屏，还能**多开**（同一文档多段查询）；
//   3. 与血缘窗口同口径（自渲染 `TitleBar` + `PanelToolbar` + `StatusBar`）。
//
// 版式（自上而下，用户 2026-12-04 定稿）：
//   `TitleBar` → `PanelToolbar` →（多语句时）语句切换行 → **原文对比** → **管道回执**
//   → `TabBar`（变体 B / 变更台账 / 变体 A）→ tab 内容 → `StatusBar`。
//
// 边界：
//   - 引擎能力如实反映：回执的五步（parse / transform / validate / generate / diff）来自
//     `rds_sql::translate_trace`，被拒绝 / 解析不了的语句**不假装跑过**；
//   - 「替换正文」写回走 `translate_panel` 的整篇文本（注释与前导空行原样保留），
//     不是把回执里的 `result` 拼起来——回执只服务阅读；
//   - 原文对比的 patch 在 `rds_sql::statement_patch` 生成（数据层），这里只做 `DiffFile::parse`
//     + `DiffState`；`DiffState` 必须在 render 之外建（builder 是 `Fn`，每帧重建会漏实体）；
//   - 一窗多语句：切语句只改 `active`，diff 状态预先为每条语句建好，切换不重建；
//   - 本文件不读连接、不执行 SQL。

use editor_model::translate_panel::TranslatePanelState;
use editor_services::sql::translate::{target_dialects, translate_panel};
use editor_ui::chrome::DialectChoice;
use editor_ui::panel::EditorView;
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _, DropdownButton};
use gpui_kit::component::diff::{Diff, DiffFile, DiffHoverHighlight, DiffMode, DiffState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Root, Sizable as _, TitleBar, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rds_sql::{
    SqlDialect, StepState, TraceStatus, TranslateStatement, statement_patch, translate_trace,
};
use workbench_shell::panel_toolbar::PanelToolbar;
use workbench_shell::ui::TITLE_BAR_HEIGHT;

/// 打开「方言转换」窗口
///
/// `source` 是文档当前的解析方言；`target` 为空时默认取目录里第一个非源方言。
/// `commit` 是"确认时顺带换成的文档方言"（状态栏入口才给；工具栏入口传 `None`）。
pub fn open_translate(
    window: &mut Window,
    cx: &mut App,
    editor: Entity<EditorView>,
    sql: String,
    source: SqlDialect,
    target: Option<SqlDialect>,
    commit: Option<DialectChoice>,
) {
    let target = match target {
        Some(target) => target,
        None => match target_dialects(source).first().copied() {
            Some(first) => first,
            None => return,
        },
    };

    // 原生标题栏：拖拽 / 最小化 / 最大化 / 关闭由系统接管（与主窗、血缘窗同一套）
    let mut options = TitleBar::window_options();
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some("方言转换".into());
    }
    // 版式固定四段（对比 / 回执 / tabs / tab 正文），窗口再矮就只剩滚动
    options.window_min_size = Some(Size::new(px(760.0), px(560.0)));
    let opened = cx.open_window(options, move |window, cx| {
        crate::apply_window_settings(window, cx);
        let view: AnyView = cx
            .new(|cx| {
                TranslateWindow::new(
                    editor.clone(),
                    sql.clone(),
                    source,
                    target,
                    commit.clone(),
                    window,
                    cx,
                )
            })
            .into();
        // 窗口第一层必须是 Root（对话框层 / 焦点层的宿主）
        cx.new(|cx| Root::new(view, window, cx))
    });
    if opened.is_err() {
        // 开窗失败不该静默：用户点了一次按钮，至少要知道为什么没东西出来
        window.push_notification(
            gpui_kit::component::notification::Notification::error("无法打开方言转换窗口"),
            cx,
        );
    }
}

/// 底部三个 tab（用户口径：变体 B / 变更台账 / 变体 A）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TranslateTab {
    /// 变体 B：每条语句 × 五个阶段的汇总矩阵
    Matrix,
    /// 变更台账：AST 级改动的逐条清单（全窗，不只当前语句）
    Ledger,
    /// 变体 A：当前语句的原文 / 转译后并读
    VariantA,
}

impl TranslateTab {
    fn index(self) -> usize {
        match self {
            Self::Matrix => 0,
            Self::Ledger => 1,
            Self::VariantA => 2,
        }
    }

    fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Ledger,
            2 => Self::VariantA,
            _ => Self::Matrix,
        }
    }
}

/// 阶段状态的短标签（矩阵与回执共用一份措辞）
fn phase_state_label(state: StepState) -> &'static str {
    match state {
        StepState::Ok => "成功",
        StepState::Changed => "改写",
        StepState::Error => "错误",
        StepState::Skipped => "跳过",
    }
}

/// 语句结果的短标签
fn trace_status_label(status: TraceStatus) -> &'static str {
    match status {
        TraceStatus::Rewritten => "改写",
        TraceStatus::Unchanged => "未变",
        TraceStatus::Rejected => "拒绝",
        TraceStatus::Unparsed => "未解析",
    }
}

/// 转换窗口的状态：输入 + 回执 + 对比 + 视图位置
struct TranslateWindow {
    editor: Entity<EditorView>,
    sql: String,
    source: SqlDialect,
    target: SqlDialect,
    /// 确认时顺带换成的文档方言（`None` = 只换正文）
    commit: Option<DialectChoice>,
    /// 美化输出（只影响空白，不影响改写内容）
    pretty: bool,
    /// 逐条语句的五步回执（`rds_sql::translate_trace`）
    statements: Vec<TranslateStatement>,
    /// 当前语句（diff / 回执 / 变体 A 都看它）
    active: usize,
    /// 当前 tab
    tab: TranslateTab,
    /// 每条语句的 diff 状态：`None` = 两侧一致 / patch 解析不出内容
    diffs: Vec<Option<Entity<DiffState>>>,
    /// 整篇写回用的文本（注释与原样保留段由 `translate_panel` 负责）
    whole: TranslatePanelState,
}

impl TranslateWindow {
    fn new(
        editor: Entity<EditorView>,
        sql: String,
        source: SqlDialect,
        target: SqlDialect,
        commit: Option<DialectChoice>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            editor,
            sql,
            source,
            target,
            commit,
            pretty: false,
            statements: Vec::new(),
            active: 0,
            tab: TranslateTab::Matrix,
            diffs: Vec::new(),
            whole: TranslatePanelState::default(),
        };
        view.refresh(cx);
        view
    }

    /// 重算回执 / 整篇文本 / 每条语句的 diff 状态
    ///
    /// 只在事件路径调用（切目标、切美化、构造）：`cx.new` 在里面建 diff 实体，
    /// 放进 render 就会每帧漏一个。
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.statements = translate_trace(&self.sql, self.source, self.target, self.pretty);
        self.whole = translate_panel(&self.sql, self.source, self.target);
        self.diffs = self
            .statements
            .iter()
            .enumerate()
            .map(|(index, statement)| {
                let label = format!("语句 {}", index + 1);
                let patch = statement_patch(&label, &statement.text, &statement.result)?;
                let files = DiffFile::parse(&patch).ok()?;
                if files.is_empty() {
                    return None;
                }
                Some(cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Split)))
            })
            .collect();
        if self.active >= self.statements.len() {
            self.active = 0;
        }
    }

    fn set_target(&mut self, target: SqlDialect, cx: &mut Context<Self>) {
        if self.target == target {
            return;
        }
        self.target = target;
        self.active = 0;
        self.refresh(cx);
        cx.notify();
    }

    /// 五个阶段里出现过的状态（矩阵用；按固定顺序给完整五步）
    fn active_statement(&self) -> Option<&TranslateStatement> {
        self.statements.get(self.active)
    }

    /// 结果计数：改写 / 未变 / 拒绝 / 未解析
    fn counts(&self) -> (usize, usize, usize, usize) {
        let mut counts = (0, 0, 0, 0);
        for statement in &self.statements {
            match statement.status {
                TraceStatus::Rewritten => counts.0 += 1,
                TraceStatus::Unchanged => counts.1 += 1,
                TraceStatus::Rejected => counts.2 += 1,
                TraceStatus::Unparsed => counts.3 += 1,
            }
        }
        counts
    }

    /// 结构化改动总数（台账标题用）
    fn structural_total(&self) -> usize {
        self.statements
            .iter()
            .map(|statement| statement.structural_changes())
            .sum()
    }

    /// 标题栏：`TitleBar` 自带拖拽与右侧窗口控制按钮
    fn render_title_bar(&self, theme: &gpui_kit::component::Theme) -> impl IntoElement {
        let muted = theme.colors.muted_foreground;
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
                    .child("方言转换")
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(muted)
                            .child(SharedString::from(format!(
                                "{} → {}",
                                self.source.label(),
                                self.target.label()
                            ))),
                    ),
            )
    }

    /// 工具栏：摘要（左）+ 美化 / 目标方言 / 替换（右）
    fn render_toolbar(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = theme.colors;
        let (rewritten, unchanged, rejected, unparsed) = self.counts();
        let summary = format!(
            "{} 条语句 · 改写 {rewritten} · 未变 {unchanged} · 拒绝 {rejected} · 未解析 {unparsed}",
            self.statements.len()
        );

        let left = div()
            .flex_1()
            .min_w_0()
            .text_xs()
            .text_color(colors.foreground)
            .text_ellipsis()
            .child(SharedString::from(summary));

        let mut bar = PanelToolbar::new("translate-toolbar").left(left);

        // 目标方言：只列有驱动的方言（社区方言点了也没有转译器）
        let targets = target_dialects(self.source);
        let current = self.target;
        let entity = cx.entity();
        let picker = DropdownButton::new("translate-target")
            .small()
            .button(
                Button::new("translate-target-button")
                    .ghost()
                    .small()
                    .label(SharedString::from(current.label().to_string()))
                    .icon(IconName::ChevronDown),
            )
            .dropdown_menu(move |menu, _window, _cx| {
                let mut menu = menu;
                for candidate in targets.iter().copied() {
                    let checked = candidate == current;
                    let entity = entity.clone();
                    menu = menu.item(
                        PopupMenuItem::new(candidate.label().to_string())
                            .checked(checked)
                            .on_click(move |_, _window, cx| {
                                entity.update(cx, |this, cx| this.set_target(candidate, cx));
                            }),
                    );
                }
                menu
            });
        bar = bar.right(picker);
        bar = bar.right(Separator::vertical());

        // 美化：引擎的 `generate_pretty`，只改空白（回执里 diff 步会证明改写内容不变）
        bar = bar.right(
            Button::new("translate-pretty")
                .with_variant(ButtonVariant::Ghost)
                .small()
                .label("美化")
                .toggled(self.pretty)
                .on_click(cx.listener(|this, _, _window, cx| {
                    this.pretty = !this.pretty;
                    this.refresh(cx);
                    cx.notify();
                })),
        );
        bar = bar.right(Separator::vertical());

        // 替换：整篇写回；状态栏入口连方言一起换
        let can_apply = self.whole.can_apply();
        let label = if self.commit.is_some() {
            "替换并切换方言"
        } else {
            "替换正文"
        };
        // 写回文本在这里就备好（`render` 里只读，事件路径只做写）
        let text = self.whole.text();
        let editor = self.editor.clone();
        let commit = self.commit.clone();
        bar = bar.right(
            Button::new("translate-apply")
                .with_variant(ButtonVariant::Primary)
                .small()
                .label(label)
                .disabled(!can_apply)
                .on_click(move |_, window, cx| {
                    let text = text.clone();
                    let commit = commit.clone();
                    // 写回先于关窗：`apply_translation` 可能推进通知
                    editor.update(cx, |view, view_cx| {
                        view.apply_translation(text, commit, window, view_cx);
                    });
                    window.remove_window();
                }),
        );
        bar
    }

    /// 多语句时的切换行：一条语句一个按钮，状态直接写在标签里
    fn render_statements(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = theme.colors;
        let mut row = div()
            .h_flex()
            .w_full()
            .flex_none()
            .items_center()
            .gap_1()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(colors.border_variant)
            .bg(colors.background);
        for (index, statement) in self.statements.iter().enumerate() {
            let active = index == self.active;
            row = row.child(
                Button::new(SharedString::from(format!("translate-statement-{index}")))
                    .with_variant(if active {
                        ButtonVariant::Secondary
                    } else {
                        ButtonVariant::Ghost
                    })
                    .small()
                    .label(SharedString::from(format!(
                        "#{} · {} · 第 {} 行",
                        index + 1,
                        trace_status_label(statement.status),
                        statement.line + 1
                    )))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        if this.active != index {
                            this.active = index;
                            cx.notify();
                        }
                    })),
            );
        }
        row
    }

    /// 原文对比：组件 diff（并排 / 统一可切），两侧一致时说明原因
    fn render_diff(
        &self,
        mono: &SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = theme.colors;
        let muted = colors.muted_foreground;
        let state = self.diffs.get(self.active).and_then(|state| state.clone());

        // 模式按钮读第一条有 diff 的语句（同一窗口内统一口径）
        let mode = state.as_ref().map(|state| state.read(cx).mode());
        let entity = cx.entity();
        let set_mode = move |next: DiffMode, cx_all: &mut App| {
            entity.update(cx_all, |this, cx| {
                for diff in this.diffs.iter().flatten() {
                    diff.update(cx, |state, cx| state.set_mode(next, cx));
                }
                cx.notify();
            });
        };
        let to_split = set_mode.clone();
        let to_unified = set_mode;

        let mut head = div()
            .h_flex()
            .w_full()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.foreground)
                    .child("原文对比"),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(match self.active_statement() {
                        Some(statement) => {
                            format!("语句 {} · 第 {} 行", self.active + 1, statement.line + 1)
                        }
                        None => "没有语句".to_string(),
                    })),
            );

        // 两条模式按钮只在真有 diff 时可点（没有 diff 时切模式没有意义，但留着位置不跳）
        if state.is_some() {
            head = head
                .child(
                    Button::new("translate-diff-split")
                        .with_variant(ButtonVariant::Ghost)
                        .small()
                        .label("并排")
                        .toggled(mode == Some(DiffMode::Split))
                        .on_click(move |_, window, cx| {
                            to_split(DiffMode::Split, cx);
                            window.refresh();
                        }),
                )
                .child(
                    Button::new("translate-diff-unified")
                        .with_variant(ButtonVariant::Ghost)
                        .small()
                        .label("统一")
                        .toggled(mode == Some(DiffMode::Unified))
                        .on_click(move |_, window, cx| {
                            to_unified(DiffMode::Unified, cx);
                            window.refresh();
                        }),
                );
        }

        let body = match state {
            Some(state) => div()
                .v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(
                    // 组件自己拥有滚动，只给它一个有界高度（本段是 flex 子项）
                    Diff::new(&state)
                        .line_number(true)
                        .syntax_highlight(true)
                        .header_visible(false)
                        .hover_highlight(DiffHoverHighlight::Line),
                )
                .into_any_element(),
            None => div()
                .v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .p_3()
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(match self.active_statement() {
                    Some(statement) if statement.result == statement.text => {
                        "这条语句转译后与原文一致（只差大方言口径时本来就不该有改动）"
                    }
                    Some(_) => "这条语句两侧文本一致，没有可对比的差异",
                    None => "文档里没有可转译的语句",
                }))
                .into_any_element(),
        };

        div()
            .v_flex()
            .w_full()
            .flex_1()
            .min_h(rems(8.0))
            .min_w_0()
            .border_b_1()
            .border_color(colors.border_variant)
            // 集成测试的锚点（滚动容器会把内层 id 改写成 `(caller, "content")`，挂外层）
            .debug_selector(|| "sql-translate-body".to_string())
            .child(head)
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .font_family(mono.clone())
                    .child(body),
            )
    }

    /// 管道回执：当前语句的五步（顺序固定），错误原文透出
    fn render_receipt(
        &self,
        mono: &SharedString,
        theme: &gpui_kit::component::Theme,
    ) -> impl IntoElement {
        let colors = theme.colors;
        let muted = colors.muted_foreground;

        let mut rows = div().v_flex().w_full().gap_0p5();
        match self.active_statement() {
            Some(statement) => {
                for step in &statement.steps {
                    let state_color = match step.state {
                        StepState::Ok => colors.success,
                        StepState::Changed => colors.info,
                        StepState::Error => colors.danger,
                        StepState::Skipped => muted,
                    };
                    rows = rows.child(
                        div()
                            .h_flex()
                            .w_full()
                            .items_center()
                            .gap_2()
                            .py_0p5()
                            .child(
                                div()
                                    .w(rems(4.5))
                                    .flex_none()
                                    .text_xs()
                                    .text_color(colors.foreground)
                                    .child(SharedString::from(step.phase)),
                            )
                            .child(
                                div()
                                    .w(rems(3.0))
                                    .flex_none()
                                    .text_xs()
                                    .text_color(state_color)
                                    .child(SharedString::from(phase_state_label(step.state))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .font_family(mono.clone())
                                    .text_color(muted)
                                    .text_ellipsis()
                                    .child(SharedString::from(step.call.clone())),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(colors.foreground)
                                    .text_ellipsis()
                                    .child(SharedString::from(step.outcome.clone())),
                            ),
                    );
                }
                if let Some(error) = statement.error.clone() {
                    rows = rows.child(
                        div()
                            .w_full()
                            .text_xs()
                            .text_color(colors.danger)
                            .child(SharedString::from(error)),
                    );
                }
            }
            None => {
                rows = rows.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("没有可回执的语句"),
                );
            }
        }

        div()
            .v_flex()
            .w_full()
            .flex_none()
            .border_b_1()
            .border_color(colors.border_variant)
            .child(
                div()
                    .h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.foreground)
                            .child("管道回执"),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(SharedString::from(format!(
                                "{} 步 · {}",
                                self.active_statement().map_or(0, |s| s.steps.len()),
                                self.active_statement()
                                    .map(|s| trace_status_label(s.status))
                                    .unwrap_or("—")
                            ))),
                    ),
            )
            .child(
                div()
                    .max_h(rems(10.0))
                    .w_full()
                    .overflow_y_scrollbar()
                    .px_3()
                    .pb_2()
                    .child(rows),
            )
    }

    /// 底部 tabs：变体 B / 变更台账 / 变体 A
    fn render_tabs(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = theme.colors;
        div()
            .h_flex()
            .w_full()
            .flex_none()
            .items_center()
            .border_t_1()
            .border_color(colors.border_variant)
            .bg(colors.toolbar_background)
            .px_2()
            .child(
                TabBar::new("translate-tabs")
                    .segmented()
                    .selected_index(self.tab.index())
                    .on_click(cx.listener(|this, index: &usize, _window, cx| {
                        let next = TranslateTab::from_index(*index);
                        if this.tab != next {
                            this.tab = next;
                            cx.notify();
                        }
                    }))
                    .child(Tab::new().label("变体 B"))
                    .child(Tab::new().label("变更台账"))
                    .child(Tab::new().label("变体 A")),
            )
    }

    /// tab 内容：固定高度（画板在上、细则在下，窗口再拉高也不挤压对比区）
    fn render_tab_body(
        &self,
        mono: &SharedString,
        theme: &gpui_kit::component::Theme,
        _cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = theme.colors;
        let muted = colors.muted_foreground;

        let content: AnyElement = match self.tab {
            TranslateTab::Matrix => self.render_matrix(theme),
            TranslateTab::Ledger => self.render_ledger(mono, theme),
            TranslateTab::VariantA => self.render_variant_a(mono, theme),
        };

        div()
            .h(rems(11.0))
            .w_full()
            .flex_none()
            .min_h_0()
            .overflow_y_scrollbar()
            .bg(colors.background)
            .px_3()
            .py_2()
            .text_xs()
            .text_color(muted)
            .child(content)
    }

    /// 变体 B：每条语句 × 五个阶段
    fn render_matrix(&self, theme: &gpui_kit::component::Theme) -> AnyElement {
        let colors = theme.colors;
        let muted = colors.muted_foreground;
        const PHASES: [&str; 5] = ["parse", "transform", "validate", "generate", "diff"];

        let mut table = div().v_flex().w_full().gap_0p5();
        let mut header = div().h_flex().w_full().items_center().gap_2().py_0p5();
        header = header.child(
            div()
                .w(rems(7.0))
                .flex_none()
                .text_xs()
                .text_color(muted)
                .child("语句"),
        );
        for phase in PHASES {
            header = header.child(
                div()
                    .w(rems(4.0))
                    .flex_none()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(phase)),
            );
        }
        header = header.child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(muted)
                .child("结果"),
        );
        table = table.child(header);

        for (index, statement) in self.statements.iter().enumerate() {
            let mut row = div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .py_0p5()
                .when(index == self.active, |row| row.bg(colors.list_active));
            row = row.child(
                div()
                    .w(rems(7.0))
                    .flex_none()
                    .text_xs()
                    .text_color(colors.foreground)
                    .child(SharedString::from(format!(
                        "#{} · 第 {} 行",
                        index + 1,
                        statement.line + 1
                    ))),
            );
            for phase in PHASES {
                let step = statement.steps.iter().find(|step| step.phase == phase);
                let (text, color) = match step {
                    Some(step) => (
                        phase_state_label(step.state),
                        match step.state {
                            StepState::Ok => colors.success,
                            StepState::Changed => colors.info,
                            StepState::Error => colors.danger,
                            StepState::Skipped => muted,
                        },
                    ),
                    None => ("—", muted),
                };
                row = row.child(
                    div()
                        .w(rems(4.0))
                        .flex_none()
                        .text_xs()
                        .text_color(color)
                        .child(SharedString::from(text)),
                );
            }
            row = row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(colors.foreground)
                    .text_ellipsis()
                    .child(SharedString::from(format!(
                        "{} · 结构改动 {}",
                        trace_status_label(statement.status),
                        statement.structural_changes()
                    ))),
            );
            table = table.child(row);
        }
        if self.statements.is_empty() {
            table = table.child(
                div()
                    .py_1()
                    .text_xs()
                    .text_color(muted)
                    .child("没有语句"),
            );
        }
        table.into_any_element()
    }

    /// 变更台账：全窗 AST 级改动（按语句分组）
    fn render_ledger(
        &self,
        mono: &SharedString,
        theme: &gpui_kit::component::Theme,
    ) -> AnyElement {
        let colors = theme.colors;
        let muted = colors.muted_foreground;

        let mut list = div().v_flex().w_full().gap_2();
        for (index, statement) in self.statements.iter().enumerate() {
            let mut group = div().v_flex().w_full().gap_0p5();
            group = group.child(
                div()
                    .h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.foreground)
                            .child(SharedString::from(format!(
                                "#{} · 第 {} 行",
                                index + 1,
                                statement.line + 1
                            ))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(SharedString::from(format!(
                                "{} 处结构改动 · {}",
                                statement.structural_changes(),
                                trace_status_label(statement.status)
                            ))),
                    ),
            );
            let structural: Vec<_> = statement
                .changes
                .iter()
                .filter(|change| change.structural)
                .collect();
            if structural.is_empty() {
                group = group.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("没有结构化改动（可能只改了引号 / 空白，或这条被原样保留）"),
                );
            } else {
                for change in structural {
                    group = group.child(
                        div()
                            .h_flex()
                            .w_full()
                            .items_center()
                            .gap_2()
                            .py_0p5()
                            .child(
                                div()
                                    .w(rems(3.0))
                                    .flex_none()
                                    .text_xs()
                                    .text_color(colors.info)
                                    .child(SharedString::from(change.action)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .font_family(mono.clone())
                                    .text_color(colors.foreground)
                                    .text_ellipsis()
                                    .child(SharedString::from(change.detail.clone())),
                            ),
                    );
                }
            }
            list = list.child(group);
        }
        if self.statements.is_empty() {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("没有语句"),
            );
        }
        list.into_any_element()
    }

    /// 变体 A：当前语句的原文 / 转译后并读
    fn render_variant_a(
        &self,
        mono: &SharedString,
        theme: &gpui_kit::component::Theme,
    ) -> AnyElement {
        let colors = theme.colors;
        let muted = colors.muted_foreground;
        let Some(statement) = self.active_statement() else {
            return div()
                .text_xs()
                .text_color(muted)
                .child("没有语句")
                .into_any_element();
        };

        let block = |title: &str, text: &str, color| {
            div()
                .v_flex()
                .w_full()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(SharedString::from(title.to_string())),
                )
                .child(
                    div()
                        .w_full()
                        .rounded_sm()
                        .border_1()
                        .border_color(colors.border_variant)
                        .bg(colors.popover)
                        .p_2()
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(colors.foreground)
                        .child(SharedString::from(text.to_string())),
                )
        };

        div()
            .v_flex()
            .w_full()
            .gap_2()
            .child(block("原文", &statement.text, muted))
            .child(block("转译后", &statement.result, colors.success))
            .into_any_element()
    }

    /// 底部状态栏：口径说明 + 计数
    fn render_status(&self, theme: &gpui_kit::component::Theme) -> impl IntoElement {
        let colors = theme.colors;
        let (rewritten, unchanged, rejected, unparsed) = self.counts();
        let hint = if self.commit.is_some() {
            "确认后整篇替换正文并切换文档方言"
        } else {
            "确认后整篇替换正文（文档方言不变）"
        };
        StatusBar::new()
            .left(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl_3()
                    .text_xs()
                    .text_color(colors.primary_foreground)
                    .text_ellipsis()
                    .child(SharedString::from(hint)),
            )
            .right(
                div()
                    .pr_3()
                    .text_xs()
                    .text_color(colors.primary_foreground)
                    .child(SharedString::from(format!(
                        "改写 {rewritten} · 未变 {unchanged} · 拒绝 {rejected} · 未解析 {unparsed} · 结构改动 {}",
                        self.structural_total()
                    ))),
            )
    }
}

impl Render for TranslateWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mono = theme.mono_font_family.clone();
        let colors = theme.colors;

        div()
            .v_flex()
            .size_full()
            .bg(colors.background)
            .child(self.render_title_bar(&theme))
            .child(self.render_toolbar(&theme, cx))
            .when(self.statements.len() > 1, |root| {
                root.child(self.render_statements(&theme, cx))
            })
            // 主体：对比（伸缩） / 回执（定高） / tabs（定高）
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .child(self.render_diff(&mono, cx))
                    .child(self.render_receipt(&mono, &theme))
                    .child(self.render_tabs(&theme, cx))
                    .child(self.render_tab_body(&mono, &theme, cx)),
            )
            .child(self.render_status(&theme))
    }
}

#[cfg(test)]
mod tests {
    use super::{TranslateTab, phase_state_label, trace_status_label};
    use rds_sql::{StepState, TraceStatus};

    /// tab 下标与枚举必须一一对应（`TabBar` 只回下标）
    #[test]
    fn tab_indices_round_trip() {
        for tab in [
            TranslateTab::Matrix,
            TranslateTab::Ledger,
            TranslateTab::VariantA,
        ] {
            assert_eq!(TranslateTab::from_index(tab.index()), tab);
        }
    }

    /// 每个阶段状态都必须有独立措辞：回执与矩阵共用，混了就看不出「跳过」和「成功」
    #[test]
    fn every_step_state_has_its_own_label() {
        let labels = [
            phase_state_label(StepState::Ok),
            phase_state_label(StepState::Changed),
            phase_state_label(StepState::Error),
            phase_state_label(StepState::Skipped),
        ];
        let mut unique = labels.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), labels.len(), "四种状态四种措辞：{labels:?}");
    }

    /// 结果状态同理（改写 / 未变 / 拒绝 / 未解析 不能撞词）
    #[test]
    fn every_trace_status_has_its_own_label() {
        let labels = [
            trace_status_label(TraceStatus::Rewritten),
            trace_status_label(TraceStatus::Unchanged),
            trace_status_label(TraceStatus::Rejected),
            trace_status_label(TraceStatus::Unparsed),
        ];
        let mut unique = labels.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), labels.len(), "四种结果四种措辞：{labels:?}");
    }
}
