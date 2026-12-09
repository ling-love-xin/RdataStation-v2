// 责任: 状态栏浮层的内容与开合状态——三张「详情型」（文件信息 / 转到行列 / 选区详情）
// 加两个输入型（缩进 / 对齐）的实体池与唯一开合入口 `set_status_popup`。
//
// 边界: 内容模型在 `crate::dialogs::{file_info, position, selection}`（纯函数、可单测），
// 本文件只做「取当前事实 → 交面板」与「转到」的输入实体 / 校验 / 落点；不改文档元数据、不碰宿主通道。
//
// 形态（状态栏弹层只有一种；口径见 `docs/architecture/ui/status-bar-popups.md`）:
//   三格都锚在原按钮上、向上开，外壳统一走 `crate::chrome::status_popup::panel_trigger`
//   （`STATUS_POPUP_ANCHOR = Anchor::BottomLeft`），与五个选项菜单同一个锚、同一个开合语义。
//   曾经走过右侧 `Sheet` 抽屉，已撤回：`Sheet` 只能贴窗口四边、没有 anchor，
//   做不到「从原按钮向上弹」，用户明确要求不要两种形态（`chrome/status_popup.rs` 文件头有源码依据）。
//
// 为什么详情不做居中 `Dialog`: 状态栏那几格是「看一眼 / 改一下就走」的轻交互，
// 居中弹窗会打断阅读、还把正文整个压暗。
//
// 为什么与 `status.rs` 分开放: 主装配文件受门禁 ⑦ 规模线约束，三张面板的内容与「转到」的表单
// 又是三段互不相干的一次性逻辑，塞回去会把「逐段摆位」这条主线挤出视野。
//
// 纪律:
//   - 浮层内容闭包每帧重跑，`InputState` 只能在开合回调（`set_status_popup`）里建；
//   - 错误的落点在本层自己这一格（`GotoForm::error`），不弹全局通知（通知是宿主的全局设施，
//     面板只转发事实，见 `panel/view/mod.rs` 的边界）；
//   - 同一时刻只开一个浮层：`status_popup` 是唯一权威。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::EditorView;
use crate::chrome::status_bar::{CursorSpot, SelectionStat};
use crate::chrome::status_popup::StatusPopup;
use crate::chrome::STATUS_POPUP_WIDTH;
use crate::dialogs::{file_info, position, selection};

/// 三个输入型浮层的内容实体（`goto_form` / `invisibles_form` / `indent_form`）。
///
/// 收成一个字段而不是三格：`panel/view/mod.rs` 正卡在门禁 ⑦ 的 1200 行硬拦上，
/// 每加一个浮层就 +3 行会把那面墙捅破；三个实体同生同灭（都只在打开时重建、随视图释放），
/// 合成一处的语义也成立。
#[derive(Default)]
pub(crate) struct PopupForms {
    pub(crate) goto: Option<Entity<GotoForm>>,
    pub(crate) invisibles: Option<Entity<crate::chrome::invisibles_panel::InvisiblesForm>>,
    pub(crate) indent: Option<Entity<crate::chrome::indent_panel::IndentForm>>,
    pub(crate) align: Option<Entity<crate::chrome::align_panel::AlignForm>>,
    pub(crate) language: Option<Entity<crate::chrome::language_panel::LanguageForm>>,
}

impl EditorView {
    /// 当前打开的状态栏浮层（同一时刻只有一个；测试读口与互斥判定共用这一份事实）
    pub fn status_popup(&self) -> Option<StatusPopup> {
        self.status_popup
    }

    /// 「转到行列」浮层的内容实体（开合回调里建好，内容闭包每帧只取这份克隆）
    pub(crate) fn goto_form(&self) -> Option<Entity<GotoForm>> {
        self.forms.goto.clone()
    }

    /// 文件信息三段事实：磁盘大小 / 内存字节数 / 总行数（三个数各自现取，开关不改事实）。
    pub(crate) fn file_info_rows(&self, cx: &App) -> Vec<(&'static str, String)> {
        file_info::Info {
            disk_bytes: self.panel.doc().disk_bytes(),
            memory_bytes: self.body.read(cx).text_len(cx),
            total_lines: self.body.read(cx).total_lines(cx),
        }
        .rows()
    }

    /// 选区详情事实：起止行列 + 行数 / 字符数 / 最长一行（文案是 `SelectionStat` 的折行）。
    ///
    /// 没有选区时状态栏根本不摆这一段，所以这里拿不到就返回 `None`（不弹空面板）。
    pub(crate) fn selection_rows(&self, cx: &App) -> Option<Vec<(&'static str, String)>> {
        // 事实从正文现取（状态栏那一格的文案是给「一眼看」的摘要，详情要结构化数值）
        let summary = self.body.read(cx).selection_summary(cx)?;
        let stat = SelectionStat {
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
        };
        Some(selection::rows(&stat))
    }

    /// 开 / 关一格浮层——三张面板的**唯一**开合入口（组件侧 `open` 由本函数的字段驱动）。
    ///
    /// 打开某格会先关掉别格（`status_popup` 只留一个值）；打开「转到行列」时重建输入实体，
    /// 这样每次点开都是当拍的光标位置（不是上次残留的半截输入）。
    pub(crate) fn set_status_popup(
        &mut self,
        kind: StatusPopup,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if open {
            self.status_popup = Some(kind);
            match kind {
                StatusPopup::Goto => self.rebuild_goto_form(window, cx),
                StatusPopup::Invisibles => self.rebuild_invisibles_form(window, cx),
                StatusPopup::Indent => self.rebuild_indent_form(window, cx),
                StatusPopup::Align => self.rebuild_align_form(window, cx),
                StatusPopup::Language => self.rebuild_language_form(window, cx),
                StatusPopup::FileInfo | StatusPopup::Selection => {}
            }
        } else if self.status_popup == Some(kind) {
            self.status_popup = None;
        }
        cx.notify();
    }

    /// 「不可见字符」浮层的内容实体（每次打开重建：不残留上次的定位提示与输入）
    pub(crate) fn invisibles_form(
        &self,
    ) -> Option<Entity<crate::chrome::invisibles_panel::InvisiblesForm>> {
        self.forms.invisibles.clone()
    }

    fn rebuild_invisibles_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = cx.entity();
        self.forms.invisibles = Some(crate::chrome::invisibles_panel::InvisiblesForm::build(
            target, window, cx,
        ));
    }

    /// 「缩进」浮层的内容实体（同上：每次打开重建，输入框预填当前宽度）
    pub(crate) fn indent_form(
        &self,
    ) -> Option<Entity<crate::chrome::indent_panel::IndentForm>> {
        self.forms.indent.clone()
    }

    fn rebuild_indent_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = cx.entity();
        // 当前宽度在打开这一刻抓成快照：表单是**本轮 update 里**建的，它自己再读 target 就是重入读
        // （GPUI `Entity::read` 在实体正被更新时直接 panic，用户看到的是「点一下缩进就卡死」）。
        // 与 `rebuild_align_form` 同一条理由。
        let current = self.indent(cx);
        self.forms.indent = Some(crate::chrome::indent_panel::IndentForm::build(
            target, current, window, cx,
        ));
    }

    /// 「对齐」浮层的内容实体（同上：每次打开重建，输入框预填 `=`）
    pub(crate) fn align_form(&self) -> Option<Entity<crate::chrome::align_panel::AlignForm>> {
        self.forms.align.clone()
    }

    fn rebuild_align_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = cx.entity();
        // 焦点一交给分隔符输入框，内核选区就收起；「用户选的是哪几行」是打开那一刻的事实，
        // 所以在这里先抓成快照交给表单（表单自己不能读 target——它是本轮 update 里建的）
        let selection = self.body.read(cx).selection_offsets(cx);
        self.forms.align = Some(crate::chrome::align_panel::AlignForm::build(
            target, selection, window, cx,
        ));
    }

    /// 「语言」浮层的内容实体（C3：38 档改成可打字过滤的清单）
    pub(crate) fn language_form(
        &self,
    ) -> Option<Entity<crate::chrome::language_panel::LanguageForm>> {
        self.forms.language.clone()
    }

    fn rebuild_language_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.profile.id;
        let target = cx.entity();
        self.forms.language = Some(crate::chrome::language_panel::LanguageForm::build(
            current, target, window, cx,
        ));
    }

    /// 「转到行列」的输入实体：预填当前光标（`行:列`，1 起），并把焦点落到输入框。
    ///
    /// 焦点顺序：`Popover` 打开时先把焦点交给浮层自身（`vendor/gpui-base/src/popover.rs:119-127`，
    /// 在 `on_open_change` 回调**之前**），所以回调里再 `window.focus(输入框)` 才抢得回来。
    fn rebuild_goto_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let total_lines = self.body.read(&*cx).total_lines(&*cx);
        let (line, column) = self.cursor_position(&*cx);
        let initial = format!("{}:{}", line.saturating_add(1), column.saturating_add(1));
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial, window, cx);
            state
        });
        let focus = input.read(&*cx).focus_handle(&*cx);
        let target = cx.entity();
        self.forms.goto = Some(cx.new(|_| GotoForm {
            input,
            error: None,
            total_lines,
            target,
        }));
        window.focus(&focus, cx);
    }

    /// 「转到」的唯一入口：解析 → 落到光标；表单里的按钮与测试都走这一条（不写第二份换算）。
    ///
    /// 返回 `Ok` 时落点已交给内核；`Err` 是可以直接显示给用户的原因（不弹全局通知）。
    pub fn apply_goto(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<position::Goto, String> {
        let total = self.body.read(cx).total_lines(cx);
        let goto = position::Goto::parse(text, total).map_err(|problem| problem.message())?;
        self.reveal(
            goto.line.saturating_sub(1),
            goto.column.saturating_sub(1),
            window,
            cx,
        );
        Ok(goto)
    }
}

/// 「转到行列」表单：输入框 + 校验失败原因 + 两个按钮（跨帧状态只有 `error` 一格）。
///
/// 尺寸与只读面板同宽（`STATUS_POPUP_WIDTH`），高度随内容；不摆标题——状态栏那格文案
/// （`editor-goto`）点了还挂在触发按钮上，浮层里再写一遍「转到行列」是同一句话说两次。
pub(crate) struct GotoForm {
    input: Entity<InputState>,
    error: Option<String>,
    total_lines: u64,
    /// 落点交回哪个面板（`reveal` 需要 `&mut Window`，只有点击回调里有）
    target: Entity<EditorView>,
}

impl Render for GotoForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().colors.muted_foreground;
        let danger = cx.theme().colors.danger;
        let hint = if self.total_lines > 0 {
            format!("输入行号或「行:列」，当前文档 {} 行", self.total_lines)
        } else {
            "输入行号或「行:列」".to_string()
        };
        let cancel = Button::new("editor-goto-cancel")
            .with_variant(ButtonVariant::Ghost)
            .small()
            .label("取消")
            .on_click(cx.listener(|form, _, window, cx| {
                let target = form.target.clone();
                target.update(cx, |view, view_cx| {
                    view.set_status_popup(StatusPopup::Goto, false, window, view_cx);
                });
            }));
        let go = Button::new("editor-goto-go")
            .with_variant(ButtonVariant::Primary)
            .small()
            .label("转到")
            .on_click(cx.listener(|form, _, window, cx| {
                let text = form.input.read(&*cx).value().to_string();
                let target = form.target.clone();
                let result =
                    target.update(cx, |view, view_cx| view.apply_goto(&text, window, view_cx));
                match result {
                    // 落点成功就收起来：这一格是「改一下就走」，留着挡住正文没有意义
                    Ok(_) => {
                        target.update(cx, |view, view_cx| {
                            view.set_status_popup(StatusPopup::Goto, false, window, view_cx);
                        });
                    }
                    Err(message) => {
                        form.error = Some(message);
                        cx.notify();
                    }
                }
            }));
        div()
            .id("editor-goto-panel")
            .v_flex()
            .gap_2()
            .w(rems(STATUS_POPUP_WIDTH))
            .child(div().text_xs().text_color(muted).child(hint))
            .child(Input::new(&self.input))
            .when_some(self.error.clone(), |this, message| {
                this.child(div().text_xs().text_color(danger).child(message))
            })
            .child(div().h_flex().justify_end().gap_2().child(cancel).child(go))
    }
}
