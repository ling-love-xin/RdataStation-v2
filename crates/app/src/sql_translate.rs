// 责任: 宿主侧的**方言转换窗口**——工具栏 → 原文对比（组件 diff）→ 管道回执 → 三个 tab。
//
// 为什么从弹窗换成窗口（用户裁决 2026-12-04）：
//   1. 弹窗 surface 宽度只认 `Dialog::props.width`（默认 448），diff 与回执都放不下；
//   2. 转换是「一个分析视图」：可拖、可缩放、可放到另一块屏，还能**多开**（同一文档多段查询）；
//   3. 与血缘窗口同口径（自渲染 `TitleBar` + `PanelToolbar` + `StatusBar`）。
//
// 版式（自上而下，用户 2026-12-04 定稿）：
//   `TitleBar` → `PanelToolbar`（左：源方言 → 目标方言 + 作用域 + 摘要；右：美化）
//   →（多语句时）语句切换行 → **原文对比** → **管道回执**
//   → `TabBar`（变体 B / 变更台账 / 变体 A）→ tab 内容 → **动作栏（取消 / 写入编辑器）**
//   → `StatusBar`。
//
// 作用域（用户 2026-12-04 补）：触发时有选区就**只转这一段**——窗内看到的文本、回执、diff、
// 写回区间都是选区；没有选区才是整篇。写回前比对当前正文，文档被改过就拒写并提示。
//
// 边界：
//   - 引擎能力如实反映：回执的五步（parse / transform / validate / generate / diff）来自
//     `rds_sql::translate_trace`，被拒绝 / 解析不了的语句**不假装跑过**；
//   - 写回走 `translate_panel` 的整篇文本（注释与前导空行原样保留）再按作用域落刀：
//     整篇 → `apply_translation`，选区 → `apply_translation_in_range`（一次 undo，区间外不动）；
//     回执里的 `result` 只服务阅读，不拿来拼正文；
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
/// `selection` 是触发那一刻的**字节**选区（`HostCommand::selection`）：有选区就只转这段
/// （窗内看到的、确认后写回的，都是这一段），没有就是整篇。
/// `commit` 是"确认时顺带换成的文档方言"（状态栏入口才给；工具栏入口传 `None`）。
pub fn open_translate(
    window: &mut Window,
    cx: &mut App,
    editor: Entity<EditorView>,
    sql: String,
    selection: Option<(usize, usize)>,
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
    let (scoped_sql, scope) = scope_of(&sql, selection);

    // 原生标题栏：拖拽 / 最小化 / 最大化 / 关闭由系统接管（与主窗、血缘窗同一套）
    let mut options = TitleBar::window_options();
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some("方言转换".into());
    }
    // 版式固定四段（对比 / 回执 / tabs / tab 正文），窗口再矮就只剩滚动
    options.window_min_size = Some(Size::new(px(760.0), px(560.0)));
    // 0.13：`open_window` 改为异步，失败提示改在任务结束后推回原窗口。
    let owner = window.window_handle();
    let opened = cx.open_window(options, move |window, cx| {
        crate::apply_window_settings(window, cx);
        let view: AnyView = cx
            .new(|cx| {
                TranslateWindow::new(
                    editor.clone(),
                    scoped_sql.clone(),
                    scope,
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
    cx.spawn(async move |cx| {
        if let Err(err) = opened.await {
            // 开窗失败不该静默：用户点了一次按钮，至少要知道为什么没东西出来
            eprintln!("[translate] 打开方言转换窗口失败: {err}");
            let _ = owner.update(cx, |_, window, cx| {
                window.push_notification(
                    gpui_kit::component::notification::Notification::error(
                        "无法打开方言转换窗口",
                    ),
                    cx,
                );
            });
        }
    })
    .detach();
}

/// 作用域：有选区就取这一段（字节区间夹进文本、两端退回字符边界），否则整篇
///
/// 返回（要转的文本，写回用的字节区间）。内核给的偏移可能越界或切在多字节中间——夹一次
/// 比在写回时才发现「区间取不出原字符串」要早得多；取空了（选了个空区间）按整篇走。
fn scope_of(text: &str, selection: Option<(usize, usize)>) -> (String, Option<(usize, usize)>) {
    let Some((start, end)) = selection else {
        return (text.to_string(), None);
    };
    let (start, end) = (start.min(text.len()), end.min(text.len()));
    let (start, end) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    let start = floor_char_boundary(text, start);
    let end = floor_char_boundary(text, end);
    if end <= start {
        return (text.to_string(), None);
    }
    (text[start..end].to_string(), Some((start, end)))
}

/// 往回找最近的字符边界（`str::floor_char_boundary` 还没稳定）
fn floor_char_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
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
    /// 要转的文本：有选区就是选区那一段，否则整篇
    sql: String,
    /// 写回用的字节区间（`None` = 整篇）；也是"这段文字在文档里的位置"
    scope: Option<(usize, usize)>,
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
        scope: Option<(usize, usize)>,
        source: SqlDialect,
        target: SqlDialect,
        commit: Option<DialectChoice>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            editor,
            sql,
            scope,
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

    /// 作用域文案：`选区 N 行` / `整篇 N 行`（工具栏上的常驻说明，不可点）
    fn scope_label(&self) -> String {
        let lines = self.sql.lines().count().max(1);
        match self.scope {
            Some(_) => format!("选区 {lines} 行"),
            None => format!("整篇 {lines} 行"),
        }
    }

    /// 工具栏：左 = 源方言 → 目标方言 + 作用域 + 摘要，右 = 美化 / 替换（与原型同一顺序）
    fn render_toolbar(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = theme.colors;
        let muted = colors.muted_foreground;
        let (rewritten, unchanged, rejected, unparsed) = self.counts();
        let summary = format!(
            "{} 条 · 改写 {rewritten} · 未变 {unchanged} · 拒绝 {rejected} · 未解析 {unparsed}",
            self.statements.len()
        );

        // 源方言：文档当前的解析口径，本窗口不改它（要换源就换文档方言）
        let field_label = |text: &'static str| {
            div()
                .flex_none()
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(text))
        };
        let source_pill = div()
            .flex_none()
            .h(rems(1.5))
            .h_flex()
            .items_center()
            .px_2()
            .rounded_sm()
            .border_1()
            .border_color(colors.border)
            .bg(colors.background)
            .text_xs()
            .text_color(colors.foreground)
            .child(SharedString::from(self.source.label()));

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

        let left = div()
            .h_flex()
            .items_center()
            .gap_2()
            .flex_1()
            .min_w_0()
            .child(field_label("源"))
            .child(source_pill)
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from("→")),
            )
            .child(field_label("目标"))
            .child(picker)
            .child(Separator::vertical())
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(colors.foreground)
                    .child(SharedString::from(self.scope_label())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(muted)
                    .text_ellipsis()
                    .child(SharedString::from(summary)),
            );

        let mut bar = PanelToolbar::new("translate-toolbar").left(left);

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
        bar
    }

    /// 写入按钮的文案（按作用域走）：用户在底部动作栏上读到的就是它
    fn apply_label(&self) -> &'static str {
        if self.scope.is_some() {
            "写入选区"
        } else if self.commit.is_some() {
            "写入并切换方言"
        } else {
            "写入编辑器"
        }
    }

    /// 底部动作栏左侧那行说明：能写就是作用域提示，不能写就说清为什么（别只置灰）
    fn action_note(&self) -> String {
        if let Some(problem) = self.whole.problem.as_deref() {
            return problem.to_string();
        }
        match (self.scope, self.commit.is_some()) {
            (Some(_), _) => "只替换选区内容（其余正文与文档方言都不动）".to_string(),
            (None, true) => "整篇替换正文，并把文档方言切到目标".to_string(),
            (None, false) => "整篇替换正文（文档方言不变）".to_string(),
        }
    }

    /// 把转译结果写回编辑器（一次 undo）
    ///
    /// 作用域决定落点：整篇 → `apply_translation`（可顺带换方言）；选区 →
    /// `apply_translation_in_range`（区间外与方言都不动）。拒写返回原因，由调用方提示。
    fn write_back(&mut self, window: &mut Window, cx: &mut App) -> Result<(), &'static str> {
        if !self.whole.can_apply() {
            return Err("没有可写入的内容");
        }
        let text = self.whole.text();
        match self.scope {
            Some((start, end)) => {
                // 文档在开窗后被改过：这一段已经不是当初那段，宁可不写
                let stale = self
                    .editor
                    .read(cx)
                    .text(cx)
                    .get(start..end)
                    .map(|current| current != self.sql)
                    .unwrap_or(true);
                if stale {
                    return Err("文档已改动，选区内容不再匹配；未写入，请重新选中后再转换");
                }
                let editor = self.editor.clone();
                let expected = self.sql.clone();
                let applied = editor.update(cx, |view, view_cx| {
                    view.apply_translation_in_range((start, end), &expected, text, window, view_cx)
                });
                if applied { Ok(()) } else { Err("写入被拒：文档只读") }
            }
            None => {
                let editor = self.editor.clone();
                let commit = self.commit.clone();
                let applied = editor.update(cx, |view, view_cx| {
                    view.apply_translation(text, commit, window, view_cx)
                });
                if applied { Ok(()) } else { Err("写入被拒：文档只读") }
            }
        }
    }

    /// 底部动作栏：说明 + 取消 + 写入编辑器
    ///
    /// 为什么从工具栏搬到这儿（用户 2026-12-04 反馈"找不到写入按钮"）：工具栏左槽条目会随
    /// 窗口宽度伸缩，主操作挤在最右端容易被压掉；动作栏独占一行、固定高度，任何宽度下都在。
    fn render_actions(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = theme.colors;
        let can_apply = self.whole.can_apply();
        let note_color = if can_apply {
            colors.muted_foreground
        } else {
            colors.warning
        };
        div()
            .h_flex()
            .w_full()
            .flex_none()
            .items_center()
            .gap_2()
            .h(rems(2.75))
            .px_3()
            .border_t_1()
            .border_color(colors.border_variant)
            .bg(colors.toolbar_background)
            .id("translate-actions")
            .test_support()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(note_color)
                    .text_ellipsis()
                    .child(SharedString::from(self.action_note())),
            )
            .child(
                Button::new("translate-cancel")
                    .with_variant(ButtonVariant::Ghost)
                    .small()
                    .label("取消")
                    .on_click(|_, window, _| window.remove_window()),
            )
            .child(
                // 观测锚点挂在包一层的 div 上（`Button` 自己的 prepaint 不是 hitbox，
                // 进不了 kit 的观测表）；点这个 id 的中心也照样命中里面的按钮
                div()
                    .id("translate-apply-slot")
                    .test_support()
                    .child(
                        Button::new("translate-apply")
                            .with_variant(ButtonVariant::Primary)
                            .small()
                            .label(self.apply_label())
                            .disabled(!can_apply)
                            .tooltip("把右边的转译结果写回编辑器（一次撤销即可回退）")
                            .on_click(cx.listener(|this, _, window, cx| {
                                match this.write_back(window, cx) {
                                    // 写回先于关窗：`apply_translation` 可能推进通知
                                    Ok(()) => window.remove_window(),
                                    Err(reason) => {
                                        window.push_notification(
                                            gpui_kit::component::notification::Notification::error(
                                                reason,
                                            ),
                                            cx,
                                        );
                                    }
                                }
                            })),
                    ),
            )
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
            // 吃剩余高度而不是钉 11rem：窗口能拖到最小 760×560，定高会把下面的动作栏
            // 挤出视口——那正是"看不到写入按钮"的另一种成因。
            .flex_1()
            .w_full()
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
        // 写入语义已经由底部动作栏左侧那句说明了，这里不重复，只留"能反悔"这一条
        let hint = "写入保留撤销历史，可一次撤销回退";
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
            .child(self.render_actions(&theme, cx))
            .child(self.render_status(&theme))
    }
}

#[cfg(test)]
mod tests {
    use super::{TranslateTab, TranslateWindow, phase_state_label, scope_of, trace_status_label};
    use gpui_kit::{ElementId, SharedString, TestAppContext, px};
    use rds_sql::{SqlDialect, StepState, TraceStatus};

    /// 窗口级验收：底部动作栏的「写入编辑器」必须真画在视口里，且点一下把正文换掉
    ///
    /// 钉的是两件用户口径（2026-12-04）：
    ///   1. 写入按钮**看得见**——它不再挤在工具栏右端随宽度被压掉，而是底部独占一行动作栏；
    ///   2. 转译成功之后**点下去有反应**——写回走 `apply_translation`，正文换成目标方言写法。
    /// 只做「按钮存在」的弱断言不够：那份实现曾经"有按钮点了没反应"。
    #[gpui_kit::test]
    fn the_write_button_sits_in_the_action_bar_and_lands_the_text(cx: &mut TestAppContext) {
        use editor_model::command::SpecView;
        use editor_model::ids::DocumentId;
        use editor_model::lang::registry::{SQL, SQL_PROFILE};
        use editor_model::session::BackendKind;
        use editor_model::spec::Shape;
        use editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};
        use gpui_kit::AppContext as _;
        use gpui_kit::component::Root;
        use gpui_kit::test::TestWindowExt as _;

        /// 把转换窗挂进测试窗（`Root` 是组件层的宿主，弹层 / 观测都靠它）
        struct Harness {
            translate: gpui_kit::Entity<TranslateWindow>,
        }
        impl gpui_kit::Render for Harness {
            fn render(
                &mut self,
                _window: &mut gpui_kit::Window,
                _cx: &mut gpui_kit::Context<Self>,
            ) -> impl gpui_kit::IntoElement {
                self.translate.clone()
            }
        }

        cx.update(gpui_kit::init);
        cx.update(gpui_kit::component::init);

        let sql = "select `a` from t;";
        let editor_slot: std::rc::Rc<std::cell::RefCell<Option<gpui_kit::Entity<EditorView>>>> =
            std::rc::Rc::new(std::cell::RefCell::new(None));
        let slot_in = editor_slot.clone();
        let window_slot: std::rc::Rc<std::cell::RefCell<Option<gpui_kit::Entity<TranslateWindow>>>> =
            std::rc::Rc::new(std::cell::RefCell::new(None));
        let window_in = window_slot.clone();
        let (_harness, cx) = cx.add_window_view(move |window, cx| {
            let editor = cx.new(|cx| {
                let panel = EditorPanel::new(
                    DocumentId::new("doc-translate"),
                    SpecView::new(Shape::Single, SQL),
                    DocView::new("q.sql", 1),
                    SessionView::new(BackendKind::Connection, "SQL 连接"),
                );
                EditorView::new(panel, &SQL_PROFILE, sql, window, cx)
            });
            *slot_in.borrow_mut() = Some(editor.clone());
            let translate = cx.new(|cx| {
                TranslateWindow::new(
                    editor,
                    sql.to_string(),
                    None,
                    SqlDialect::Mysql,
                    SqlDialect::Postgres,
                    None,
                    window,
                    cx,
                )
            });
            *window_in.borrow_mut() = Some(translate.clone());
            Root::new(cx.new(|_| Harness { translate }), window, cx)
        });
        let editor = editor_slot.borrow().clone().expect("编辑器已建");
        let translate = window_slot.borrow().clone().expect("转换窗已建");
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let slot = cx.update(|window, _| {
            window
                .try_find(ElementId::Name(SharedString::from("translate-apply-slot")))
                .expect("动作栏里必须有写入按钮")
        });
        assert!(slot.visible(), "写入按钮必须在视口里看得到");
        assert!(
            slot.bounds().size.width > px(0.0) && slot.bounds().size.height > px(0.0),
            "写入按钮不该是零尺寸"
        );
        // 按钮不许贴着视口右下角外侧：右缘得落在窗口宽度之内
        let viewport = cx.update(|window, _| window.viewport_size());
        assert!(
            slot.bounds().origin.x + slot.bounds().size.width <= viewport.width,
            "写入按钮被挤出右边界：{:?} vs {viewport:?}",
            slot.bounds()
        );

        // 缩到窗口允许的最小尺寸（760×560）：动作栏是最后一排，底边也不许掉出视口
        cx.update(|window, cx| {
            window.resize(gpui_kit::size(px(760.0), px(560.0)));
            window.draw(cx).clear(cx);
        });
        let narrow = cx.update(|window, _| {
            window
                .try_find(ElementId::Name(SharedString::from("translate-apply-slot")))
                .expect("最小窗口下动作栏也必须画出来")
        });
        let narrow_viewport = cx.update(|window, _| window.viewport_size());
        assert!(narrow.visible(), "最小窗口下写入按钮仍要可见");
        assert!(
            narrow.bounds().origin.y + narrow.bounds().size.height <= narrow_viewport.height,
            "最小窗口下写入按钮掉到视口下方：{:?} vs {narrow_viewport:?}",
            narrow.bounds()
        );

        // 按下去：正文要真的换成 Postgres 写法（反引号 → 双引号）。
        // 走按钮里同一个 `write_back`——点击本身会把窗口关掉，headless 下关窗后
        // `VisualTestContext` 就取不到窗口，所以这里断言"落盘"这一步而不是"命中测试"。
        cx.update(|window, cx| {
            translate
                .update(cx, |this, cx| this.write_back(window, cx))
                .expect("写入应当成功");
        });
        cx.run_until_parked();

        cx.update(|_, cx| {
            assert_eq!(
                editor.read(cx).text(cx),
                "SELECT \"a\" FROM t;",
                "写入后正文应当是目标方言的写法（反引号 → 双引号，关键字随引擎大写）"
            );
        });
    }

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

    /// 选区就是转换范围：窗内看到的、写回的，必须是同一段字节
    #[test]
    fn a_selection_is_the_scope_and_keeps_its_byte_range() {
        let text = "SELECT 1;\nSELECT 2;";
        let start = text.find("SELECT 2").expect("第二条");
        let end = text.len();
        let (sql, scope) = scope_of(text, Some((start, end)));
        assert_eq!(sql, "SELECT 2;");
        assert_eq!(scope, Some((start, end)));
        // 写回区间必须能在原文里取回同一段
        assert_eq!(text.get(start..end), Some(sql.as_str()));
    }

    /// 没有选区 = 整篇，且不给写回区间（整篇替换走另一条落点）
    #[test]
    fn no_selection_means_the_whole_document() {
        let text = "SELECT 1;";
        assert_eq!(scope_of(text, None), (text.to_string(), None));
    }

    /// 空区间 / 越界 / 切在多字节中间都要夹回来，不能 panic，也不能吐出半截字符
    #[test]
    fn odd_selections_are_clamped_to_character_boundaries() {
        let text = "SELECT '中文';";
        // 空区间：退回整篇
        assert_eq!(scope_of(text, Some((3, 3))), (text.to_string(), None));
        // 起止颠倒：按小到大收（(16, 7) → 7..16，即引号之后那段）
        let (sql, scope) = scope_of(text, Some((text.len(), 7)));
        assert_eq!(sql, "'中文';");
        assert_eq!(scope, Some((7, text.len())));
        // 落在多字节字符中间：退回前一个字符边界，区间仍可取出
        let inside = text.find('中').expect("中文列") + 1;
        let (sql, scope) = scope_of(text, Some((0, inside)));
        assert_eq!(sql, "SELECT '");
        assert_eq!(scope, Some((0, text.find('中').expect("中文列"))));
        // 越界：夹到文末
        let (sql, scope) = scope_of(text, Some((7, 9999)));
        assert_eq!(sql, "'中文';");
        assert_eq!(scope, Some((7, text.len())));
    }
}
