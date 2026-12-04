// 责任: 状态栏这一屏的 View 侧装配——把面板 / 正文 / 会话的既成事实折成 `StatusBarModel`，
// 再把模型摆成三段（左 / 中 / 右）：段间分隔、逐段取色、语言段换成语言选择器。
//
// 边界: 文案与色调由 `chrome::status_bar::build` 决定，本文件不重算任何字面串；渲染只做摆放。
// 「点一下换语言」的语义在注入的选择器控件里（`EditorView::set_language`）。
// 形态对齐旧栈（`9afa711a^:crates/editor/src/view/widgets/status_bar.rs`）：
//   左段 = 文本身份（`flex_1` + 单行省略号，超宽时收缩而不是把右段推出窗口）；
//   右段 = 徽标条（语义徽标带图标、数据徽标纯文字，徽标之间 1px 竖线），`flex_none` 不被挤走。
// 拆出本文件只为给 `panel::view` 的 `render()` 让出规模上限（门禁 ⑦：>1200 行硬拦），职责不变。
//
// 不拆理由: 三段摆放共读一份 `StatusBarModel`（左段身份 / 中段计数 / 右段徽标），
// 拆开会把"哪一段拿到哪些事实"变成跨文件协议；浮层的开合状态也由同一处 `status_popup`
// 决定，留在一个文件里才能一眼看出"点哪段开哪层"。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{Icon, Selectable as _, Sizable as _, Theme};
use gpui_kit::*;

use super::EditorView;
use crate::chrome::dialect_picker;
use crate::chrome::language_picker;
use crate::chrome::status_bar::{self, CursorSpot, Slot, Tone};
use crate::chrome::status_popup::{self, StatusPopup};
use crate::chrome::STATUS_BAR_HEIGHT;

impl EditorView {
    /// 本帧状态栏（光标行列取内核 `cursor_position`，换算是内核的事）
    pub fn status(&self, cx: &App) -> status_bar::StatusBarModel {
        let selections = self.body.read(cx).cursor_offsets(cx).len();
        let (line, column) = self.cursor_position(cx);
        // 诊断摘要与波浪线同一份数据（`EditorBody::set_diagnostics` 的视图副本），不另算
        let diagnostics = self.body.read(cx).diagnostic_summary();
        // 「对齐」浮层开着 → 用浮层记下的选区（原因见下面 `selection` 那一段的注释）
        let align_target = (self.status_popup == Some(StatusPopup::Align))
            .then(|| self.align_form())
            .flatten()
            .and_then(|form| form.read(cx).selection());
        status_bar::build(&status_bar::Input {
            title: self.panel.title(),
            dirty: self.panel.dirty(),
            lock: self.panel.lock(),
            tier: self.panel.doc().tier(),
            shape: self.panel.spec().shape,
            // 分格计数：只在分析模式、且这一篇真的切出了格时才摆（`cell_position` 自己判空篇）；
            // "第 N 格执行中"同源——运行态由宿主在回执路径推入，本层不猜
            cells: self
                .cell_position(cx)
                .map(|(index, total)| status_bar::CellCount {
                    index,
                    total,
                    running: self.cells_running().map(|zero_based| zero_based + 1),
                    // 「全部运行」跑到哪了：数字是宿主格账推过来的，本层不数
                    run: self.cells_run().map(|run| status_bar::CellRun {
                        done: run.done,
                        total: run.total,
                        stopped: run.stopped,
                    }),
                }),
            exec: self.panel.session().backend(),
            channel: self
                .panel
                .session()
                .backend()
                .map(|_| self.panel.session().channel()),
            // schema 是文档绑定的事实，与是否绑定执行器无关（只读文档也能显示它）
            schema: self.panel.session().schema(),
            // 语言服务那一格：文案与色调都由策略给（C5）
            //   Off → 不摆（没有语言服务）；Builtin → 「内置引擎」且算可用（进程内恒在）；
            //   On → 用户开着才摆「语言服务」，色调看运行期就绪
            lsp: self.panel.lsp_label(),
            lsp_ready: self.panel.lsp_active() || self.panel.lsp_policy().is_builtin(),
            audit: self.panel.audit(),
            cursor: Some(CursorSpot {
                line: (line as u32).saturating_add(1),
                column: (column as u32).saturating_add(1),
            }),
            selections,
            // 语言名取档案的展示名（`SQL` / `Python` / `纯文本` / `Markdown`）：
            // 它就是注册表里那份档案的 label，不另做一套界面别名
            language: Some(self.profile.label),
            // 方言只在 SQL 文档摆（宿主没注入就是 `None`，段落自然不出现）
            dialect: self.dialect.as_ref().map(|choice| choice.label.as_str()),
            // 连接方言同理由宿主注入；与文档方言不一致时 `build` 自己出对照段
            connection_dialect: self.panel.session().connection_dialect(),
            // 事务态同理：宿主在事务动作成功后回写到会话快照
            in_transaction: self.panel.session().in_transaction(),
            diagnostics: Some(&diagnostics),
            // 磁盘格式（编码 + 行尾）与磁盘大小都取面板的文档快照（权威在 DocumentStore）
            format: self.panel.doc().format(),
            // 选区统计：`None` = 无选区，整段不摆
            //
            // 「对齐」浮层开着时用**打开那一刻**的选区：浮层的输入框抢走了焦点，内核的
            // 选区随之收起，若仍读当前选区，「N 行」与「对齐」两个入口会一起消失——浮层
            // 也就跟着卸载，用户点一次就再也点不回来（实测 bug）。
            selection: align_target
                .and_then(|range| self.body.read(cx).summary_of(cx, range))
                .or_else(|| self.body.read(cx).selection_summary(cx))
                .map(|summary| {
                    crate::chrome::status_bar::SelectionStat {
                        start: CursorSpot {
                            line: (summary.start_line as u32).saturating_add(1),
                            column: (summary.start_col as u32).saturating_add(1),
                        },
                        end: CursorSpot {
                            line: (summary.end_line as u32).saturating_add(1),
                            column: (summary.end_col as u32).saturating_add(1),
                        },
                        lines: summary.lines,
                        longest_line_chars: summary.longest_line_chars,
                        chars: summary.chars,
                    }
                }),
            // 右段数据徽标：缩进取内核那份规则（与自动缩进同一个对象），
            // 大小取磁盘字节数（不是内存文本长度）；生产环境标记新栈还没有来源，暂不摆
            badges: status_bar::Badges {
                indent: Some(self.body.read(cx).indent()),
                disk_bytes: self.panel.doc().disk_bytes(),
                prod: None,
            },
            // 不可见字符两个开关（视图态，判据在正文：内核空白渲染 + 隐藏字符标注）
            invisibles: self.invisibles(cx),
        })
    }

    /// 两区摆放：左区 = 文档事实 + 执行通道（旧栈把通道控件摆在左段里，不是居中浮着），
    /// 右区 = 徽标条。空区不占位（状态栏不留空档）。
    ///
    /// 容器口径对齐旧栈：侧栏底色 + 顶部 1px 分隔线 + 固定高（24px @16px 基准）。
    pub(crate) fn status_bar_parts(
        &self,
        status: &status_bar::StatusBarModel,
        theme: &Theme,
        entity: Entity<Self>,
        cx: &App,
    ) -> StatusBar {
        let mut bar = StatusBar::new();
        if let Some(left) = self.status_slot(status, Slot::Left, theme, entity.clone(), cx) {
            bar = bar.left(left);
        }
        if let Some(right) = self.status_slot(status, Slot::Right, theme, entity, cx) {
            bar = bar.right(right);
        }
        bar
            // 组件自带 `py_1` + `text_xs` + `border_t_1`；这里只覆盖底色、线色与高度
            .py_0()
            .h(rems(STATUS_BAR_HEIGHT))
            .bg(theme.colors.sidebar)
            .border_color(theme.colors.border)
    }

    /// 一个区的渲染：左区把 `Center` 段一并接在 `Left` 之后（旧栈的通道控件就在左段），
    /// 段间用 " · " 分隔；右区用 1px 竖线分隔。语言/方言段换成选择器。
    ///
    /// 为什么逐段而不把整段拼成一个字符串：语言段要可点（刀 3），拼成一句话就没法只把
    /// 其中一段换成控件；分隔符与色调仍按段逐个取，与 `text_for` / `tone_for` 同一口径。
    /// 区里无段时返回 `None`（该区不摆，状态栏不留空位）。
    fn status_slot(
        &self,
        status: &status_bar::StatusBarModel,
        slot: Slot,
        theme: &Theme,
        entity: Entity<Self>,
        cx: &App,
    ) -> Option<AnyElement> {
        // 左区 = 左段 + 中段（模型仍按三槽分开，只有渲染把它们接成一排）
        let slots: &[Slot] = match slot {
            Slot::Left => &[Slot::Left, Slot::Center],
            _ => &[slot],
        };
        let segments: Vec<&status_bar::Segment> = status
            .segments()
            .iter()
            .filter(|segment| slots.contains(&segment.slot))
            .collect();
        if segments.is_empty() {
            return None;
        }
        let muted = theme.colors.muted_foreground;
        let border = theme.colors.border;

        let mut row = div().h_flex().items_center().gap_1().text_xs();
        row = if slot == Slot::Right {
            // 右段不被正文挤走（旧栈 `flex_none`）
            row.flex_none().text_color(muted)
        } else {
            // 左/中段可收缩（旧栈左段 `flex_1 min_w_0`）
            row.flex_1().min_w_0().text_color(muted)
        };

        // 左区的"正文"格 = 文档身份（区里的第一个纯文案段）：超宽时它收缩截断，
        // 后面的通道 / 徽标不被推出窗口（旧栈同一分工）
        let ellipsis_at = (slot == Slot::Left)
            .then(|| {
                segments
                    .iter()
                    .position(|segment| segment.action.is_none() && !segment.chip)
            })
            .flatten();

        for (index, segment) in segments.iter().enumerate() {
            if index > 0 {
                row = row.child(if slot == Slot::Right {
                    // 徽标之间的竖线：半高、1px，取边框色
                    div()
                        .h(rems(STATUS_BAR_HEIGHT * 0.5))
                        .w_px()
                        .bg(border)
                        .into_any_element()
                } else {
                    div().px_1().text_color(muted).child("·").into_any_element()
                });
            }
            match segment.action {
                Some(status_bar::SegmentAction::PickLanguage) => {
                    // 控件自己出文案（读同一个档案 label）；模型层的 `text` 仍留给测试钉字符串。
                    // C3：从平铺菜单换成"搜索框 + 过滤清单"的浮层（38 档平铺没法用）
                    row = row.child(language_picker::render(
                        self.profile.id,
                        entity.clone(),
                        self.status_popup == Some(StatusPopup::Language),
                        popup_toggle(entity.clone(), StatusPopup::Language),
                    ));
                }
                Some(status_bar::SegmentAction::PickDialect) => {
                    // 候选表由宿主注入（18 可选 + 12 社区置灰）；本层只摆，不生成
                    row = row.child(dialect_picker::render(
                        self.dialect.clone(),
                        self.dialects.clone(),
                        entity.clone(),
                    ));
                }
                Some(status_bar::SegmentAction::PickIndent) => {
                    // 缩进：宽度要能随便填，所以入口是面板而不是菜单（菜单摆不下输入框）；
                    // 触发器文案照旧 `Spaces: N` / `Tab`，当前值取内核那份规则。
                    let indent = self.body.read(cx).indent();
                    let target = entity.clone();
                    let label = crate::chrome::status_pickers::indent_label(indent);
                    let trigger = Button::new("editor-indent")
                        .ghost()
                        .xsmall()
                        .label(label)
                        .tooltip("缩进：形式 / 宽度 / 检测 / 转换")
                        .debug_selector(|| "editor-indent".to_string());
                    row = row.child(status_popup::panel_trigger_button(
                        "editor-indent",
                        trigger,
                        self.status_popup == Some(StatusPopup::Indent),
                        popup_toggle(entity.clone(), StatusPopup::Indent),
                        move |_window, cx| match target.read(&*cx).indent_form() {
                            Some(form) => form.into_any_element(),
                            None => div().into_any_element(),
                        },
                    ));
                }
                Some(status_bar::SegmentAction::PickNewline) => {
                    // 当前值取面板的磁盘格式快照（权威在宿主 store）
                    row = row.child(crate::chrome::status_pickers::render_newline(
                        self.format().map(|format| format.newline),
                        entity.clone(),
                    ));
                }
                Some(status_bar::SegmentAction::PickEncoding) => {
                    // 当前编码取面板的磁盘格式快照；未命名草稿没有格式 → 退回纯文字
                    match self.format() {
                        Some(format) => {
                            row = row.child(crate::chrome::status_pickers::render_encoding(
                                Some(format),
                                entity.clone(),
                            ));
                        }
                        None => {
                            row = row.child(
                                div()
                                    .flex_none()
                                    .text_color(tone_color(segment.tone, theme))
                                    .child(segment.text.clone()),
                            );
                        }
                    }
                }
                Some(status_bar::SegmentAction::FileInfo) => {
                    // 外层只摆磁盘大小，点开才是三项事实（磁盘 / 内存字节数 / 总行数）
                    let target = entity.clone();
                    row = row.child(status_popup::panel_trigger(
                        "editor-file-info",
                        segment.text.clone(),
                        "文件信息（磁盘大小 / 字节数 / 总行数）",
                        self.status_popup == Some(StatusPopup::FileInfo),
                        popup_toggle(entity.clone(), StatusPopup::FileInfo),
                        move |_window, cx| {
                            let view = target.read(&*cx);
                            status_popup::facts_panel(
                                "文件信息",
                                "磁盘 / 内存 / 行数，取当前文档与磁盘快照",
                                &view.file_info_rows(&*cx),
                                &*cx,
                            )
                        },
                    ));
                }
                Some(status_bar::SegmentAction::GotoPosition) => {
                    let target = entity.clone();
                    row = row.child(status_popup::panel_trigger(
                        "editor-goto",
                        segment.text.clone(),
                        "转到行列（输入行号或「行:列」）",
                        self.status_popup == Some(StatusPopup::Goto),
                        popup_toggle(entity.clone(), StatusPopup::Goto),
                        move |_window, cx| match target.read(&*cx).goto_form() {
                            Some(form) => form.into_any_element(),
                            // 开合回调先建实体、内容闭包后跑；都拿不到说明这一帧还没建好，
                            // 摆空壳而不是崩（下一帧就有内容）
                            None => div().into_any_element(),
                        },
                    ));
                }
                Some(status_bar::SegmentAction::SelectionStat) => {
                    let target = entity.clone();
                    row = row.child(status_popup::panel_trigger(
                        "editor-selection",
                        segment.text.clone(),
                        "选区详情（起止行列 / 行数 / 字符数）",
                        self.status_popup == Some(StatusPopup::Selection),
                        popup_toggle(entity.clone(), StatusPopup::Selection),
                        move |_window, cx| match target.read(&*cx).selection_rows(&*cx) {
                            Some(rows) => status_popup::facts_panel(
                                "选区详情",
                                "起止位置按 1 计，字符数不含行尾",
                                &rows,
                                &*cx,
                            ),
                            // 选区在这一拍被取消：摆空壳，状态栏下一次重绘就不摆这一段了
                            None => div().into_any_element(),
                        },
                    ));
                }
                Some(status_bar::SegmentAction::AlignSelection) => {
                    // 对齐：与「缩进」同一个受控浮层（锚在按钮上、向上开），内容闭包只取
                    // 开合回调里建好的表单（闭包每帧重跑，不许在这里 `cx.new`）
                    let target = entity.clone();
                    row = row.child(status_popup::panel_trigger(
                        "editor-align",
                        segment.text.clone(),
                        "按分隔符对齐（选中多行，按 = / AS / , 或自定义字符把值推到同一列）",
                        self.status_popup == Some(StatusPopup::Align),
                        popup_toggle(entity.clone(), StatusPopup::Align),
                        move |_window, cx| match target.read(&*cx).align_form() {
                            Some(form) => form.into_any_element(),
                            None => div().into_any_element(),
                        },
                    ));
                }
                Some(status_bar::SegmentAction::NextCell) => {
                    // 分格段：一颗 ghost 按钮，文案仍是模型给的 `2/7`（不在视图层拼字）。
                    // 只有一格时不摆按钮——`next_cell` 会拒（绕回自己等于没动）
                    let total = self.cells().len();
                    if total < 2 {
                        row = row.child(
                            div()
                                .flex_none()
                                .text_color(tone_color(segment.tone, theme))
                                .child(segment.text.clone()),
                        );
                    } else {
                        let target = entity.clone();
                        row = row.child(
                            Button::new("editor-cell-next")
                                .ghost()
                                .xsmall()
                                .label(segment.text.clone())
                                .tooltip("跳到下一格（本篇按 `# %%` 分格，末格绕回第一格）")
                                .debug_selector(|| "editor-cell-next".to_string())
                                .on_click(move |_, _window, cx| {
                                    target.update(cx, |view, view_cx| {
                                        view.next_cell(view_cx);
                                    });
                                }),
                        );
                    }
                }
                Some(status_bar::SegmentAction::PickWhitespace) => {
                    // 不可见字符：状态栏只摆**一个 ¶ 图标**（`Pilcrow`，Word / VSCode 里「显示编辑标记」
                    // 的同一个符号），点开是逐字符开关的面板；有任一项开着时按"选中"样式上底色，
                    // 全关则是普通 ghost。文案仍留在模型里给 a11y 与测试读。
                    let target = entity.clone();
                    let state = self.invisibles(cx);
                    let trigger = Button::new("editor-invisibles")
                        .ghost()
                        .xsmall()
                        .icon(gpui_kit::assets::IconName::Pilcrow)
                        .selected(state.any())
                        .toggled(state.any())
                        .tooltip(format!("不可见字符：{}", state.label()))
                        .debug_selector(|| "editor-invisibles".to_string());
                    row = row.child(status_popup::panel_trigger_button(
                        "editor-invisibles",
                        trigger,
                        self.status_popup == Some(StatusPopup::Invisibles),
                        popup_toggle(entity.clone(), StatusPopup::Invisibles),
                        move |_window, cx| match target.read(&*cx).invisibles_form() {
                            Some(form) => form.into_any_element(),
                            // 开合回调先建实体、内容闭包后跑；这一帧还没建好就摆空壳
                            None => div().into_any_element(),
                        },
                    ));
                }
                Some(status_bar::SegmentAction::CursorStat) => {
                    // 多光标格：点开三条动作（向上 / 向下加光标、只留一个）。
                    // 这一拍若已塌缩回单光标，模型那一段本该消失；真出现就退回纯文案，
                    // 不摆一个点了没反应的按钮。
                    let count = self.body.read(cx).cursor_count(cx);
                    row = row.child(if count > 1 {
                        crate::chrome::status_pickers::render_cursors(count, entity.clone())
                    } else {
                        div()
                            .flex_none()
                            .text_color(tone_color(segment.tone, theme))
                            .child(segment.text.clone())
                            .into_any_element()
                    });
                }
                // 十二个 `SegmentAction` 到此都有渲染分支（`PickWhitespace` 落位后兜底臂不再可
                // 达，rustc 的 `unreachable_patterns` 会拦下新加的动作——这正是想要的：
                // 新动作必须同时补渲染，否则编译期就红）
                None => {
                    if segment.chip {
                        // 危险色 chip（旧栈 `PROD` 标记：`danger` 字 + 16% 底块）
                        row = row.child(
                            div()
                                .flex_none()
                                .px_1()
                                .rounded_sm()
                                .bg(theme.colors.danger.opacity(0.16))
                                .text_color(theme.colors.danger)
                                .child(segment.text.clone()),
                        );
                        continue;
                    }
                    let mut content = div().h_flex().items_center().gap_0p5();
                    if let Some(icon) = segment.icon {
                        // 语义徽标：图标取 muted，与旧栈同（`Icon::size_3`）
                        content = content.child(Icon::new(icon).size_3().text_color(muted));
                    }
                    content = content.child(segment.text.clone());
                    let mut badge = div()
                        .flex_none()
                        .debug_selector({
                            move || format!("status-badge-{index}")
                        })
                        .child(content)
                        .text_color(tone_color(segment.tone, theme));
                    if Some(index) == ellipsis_at {
                        // 左段正文收缩截断：不把右段推出窗口
                        badge = badge.flex_1().min_w_0().text_ellipsis().text_color(muted);
                    }
                    row = row.child(badge);
                }
            }
        }
        Some(row.into_any_element())
    }
}

/// 多光标三条动作的 View 侧入口（状态栏「N 光标」格用；键位 `Ctrl+Alt+↑/↓` 与 `Esc`
/// 由内核的 `input::*` 绑定直接生效，这两条只是同一能力的可见入口）
impl EditorView {
    pub fn add_cursor_above(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.body.update(cx, |body, cx| body.add_cursor_above(window, cx));
        cx.notify();
    }

    pub fn add_cursor_below(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.body.update(cx, |body, cx| body.add_cursor_below(window, cx));
        cx.notify();
    }

    pub fn collapse_cursors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.body.update(cx, |body, cx| body.collapse_cursors(window, cx));
        cx.notify();
    }

    /// 当前光标个数（状态栏那一格的判据，也是"框选真的落到内核"的读口）
    pub fn cursor_count(&self, cx: &App) -> usize {
        self.body.read(cx).cursor_count(cx)
    }

    /// 框选一块（`Alt+Shift` 拖拽在内核里的同一入口；单行 / 空文本会被判据拒收）
    pub fn select_block(
        &mut self,
        start: usize,
        end: usize,
        cx: &mut Context<Self>,
    ) -> crate::body::colsel::BlockSelect {
        self.body.update(cx, |body, cx| body.select_block(start, end, cx))
    }
}

/// 详情浮层的开合回写：把组件报的新状态落回视图那一份 `Option<StatusPopup>`。
///
/// 三格共用这一条：`kind` 是这一格的身份，`open=false` 只在「关的正是自己」时才清空
/// （否则打开 B 时的 `false` 回调会顺手把刚打开的 A 抹掉）。
fn popup_toggle(
    view: Entity<EditorView>,
    kind: StatusPopup,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let weak = view.downgrade();
    move |open, window, cx| {
        let open = *open;
        weak.update(cx, |view, cx| {
            view.set_status_popup(kind, open, window, cx);
        })
        .ok();
    }
}

/// 色调 → 主题色（不造色：`Tone` 五档一一对应主题字段）
///
/// `Normal` 取 muted 而不是 `foreground`：旧栈整条状态栏是弱色文字，只有危险 / 警告 /
/// 成功三类"事实"才上色——把常规段写成 `foreground` 会让状态栏比旧栈抢眼一档。
fn tone_color(tone: Tone, theme: &Theme) -> Hsla {
    let colors = &theme.colors;
    match tone {
        Tone::Normal | Tone::Muted => colors.muted_foreground,
        Tone::Success => colors.success,
        Tone::Warning => colors.warning,
        Tone::Danger => colors.danger,
        Tone::Info => colors.info,
    }
}
