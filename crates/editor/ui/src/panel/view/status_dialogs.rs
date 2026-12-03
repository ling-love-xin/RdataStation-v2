// 责任: 状态栏三段详情（文件信息 / 转到行列 / 选区详情）的窗口级装配。
//
// 边界: 内容模型在 `crate::dialogs::{file_info, position, selection}`（纯函数、可单测），
// 本文件只负责开窗、摆控件、回跳视图动作；不改文档元数据、不碰宿主通道。
//
// 形态: 三段都用组件库的 `Sheet`（右侧抽屉），不再用居中 `Dialog`——
//   状态栏那三格是"看一眼 / 改一下就走"的轻交互，居中弹窗会打断阅读、还把正文整个压暗；
//   sheet 从右缘滑出、点外部即关，与旧栈的状态栏详情一致。
//   注意「选项型」入口（语言 / 方言 / 行尾 / 缩进 / 编码）不走 sheet，走锚在按钮上的菜单
//   （见 `crate::chrome::status_menu`）：那种是"就地选一项"，抽屉反而是绕路。
//
// 为什么与 `status_bar_parts` 分开放: 主装配文件受门禁 ⑦ 规模线约束，弹窗又是三段互不相干的
// 一次性逻辑，塞回 `status.rs` 会把"逐段摆位"这条主线挤出视野。
//
// 纪律: sheet builder 每帧重跑——输入实体与需要跨帧保存的状态（校验原因）必须在开窗前
// 建好；错误的落点在本层自己这一格（`GotoForm::error`），不弹全局通知（`panel/view/mod.rs`
// 的边界：通知是宿主的全局设施，面板只转发事实）。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::EditorView;
use crate::chrome::status_bar::SelectionStat;
use crate::dialogs::{file_info, position, selection};

impl EditorView {
    /// 文件信息详情：磁盘大小 / 内存字节数 / 总行数（三个数各自现取，开关不改事实）。
    pub(crate) fn open_file_info_sheet(&self, window: &mut Window, cx: &mut Context<Self>) {
        let info = file_info::Info {
            disk_bytes: self.panel.doc().disk_bytes(),
            memory_bytes: self.body.read(cx).text_len(cx),
            total_lines: self.body.read(cx).total_lines(cx),
        };
        window.open_sheet(cx, move |sheet, _window, cx| {
            let close = Button::new("editor-file-info-close")
                .with_variant(ButtonVariant::Primary)
                .small()
                .label("关闭")
                .on_click(|_, window, cx| window.close_sheet(cx));
            sheet
                .title("文件信息")
                .child(fact_rows(info.rows(), cx))
                .footer(close)
        });
    }

    /// 选区详情：起止行列 + 行数 / 字符数 / 最长一行（文案是 `SelectionStat` 的折行）。
    ///
    /// 没有选区时状态栏根本不摆这一段，所以这里拿不到就什么也不开（不弹空面板）。
    pub(crate) fn open_selection_sheet(&self, window: &mut Window, cx: &mut Context<Self>) {
        // 事实从正文现取（状态栏那一格的文案是给"一眼看"的摘要，详情要结构化数值）
        let Some(summary) = self.body.read(cx).selection_summary(cx) else {
            return;
        };
        let stat = SelectionStat {
            start: crate::chrome::status_bar::CursorSpot {
                line: (summary.start_line as u32).saturating_add(1),
                column: (summary.start_col as u32).saturating_add(1),
            },
            end: crate::chrome::status_bar::CursorSpot {
                line: (summary.end_line as u32).saturating_add(1),
                column: (summary.end_col as u32).saturating_add(1),
            },
            lines: summary.lines,
            longest_line_chars: summary.longest_line_chars,
            chars: summary.chars,
        };
        window.open_sheet(cx, move |sheet, _window, cx| {
            let close = Button::new("editor-selection-close")
                .with_variant(ButtonVariant::Primary)
                .small()
                .label("关闭")
                .on_click(|_, window, cx| window.close_sheet(cx));
            sheet
                .title("选区详情")
                .child(fact_rows(selection::rows(&stat), cx))
                .footer(close)
        });
    }

    /// 转到行列：VSCode 式 `:行:列` 输入 → `reveal`（0 起换算只在落内核前做一次）。
    ///
    /// 校验失败不关窗：原因写进 `GotoForm::error`（同一格重绘），用户改完再按一次。
    pub(crate) fn open_goto_sheet(&self, window: &mut Window, cx: &mut Context<Self>) {
        let total_lines = self.body.read(cx).total_lines(cx);
        let (line, column) = self.cursor_position(cx);
        let initial = format!("{}:{}", line.saturating_add(1), column.saturating_add(1));
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial, window, cx);
            state
        });
        let target = cx.entity();
        let form = cx.new(|_| GotoForm {
            input,
            error: None,
            total_lines,
            target,
        });
        window.open_sheet(cx, move |sheet, _window, _cx| {
            sheet.title("转到行列").child(form.clone())
        });
    }

    /// 「转到」的唯一入口：解析 → 落到光标；抽屉里的按钮与测试都走这一条（不写第二份换算）。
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
        self.reveal(goto.line.saturating_sub(1), goto.column.saturating_sub(1), window, cx);
        Ok(goto)
    }
}

/// 转到行列的抽屉内容实体：输入框 + 校验失败原因 + 两个按钮（跨帧状态只有 `error` 一格）
struct GotoForm {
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
            .on_click(cx.listener(|_form, _, window, cx| window.close_sheet(cx)));
        let go = Button::new("editor-goto-go")
            .with_variant(ButtonVariant::Primary)
            .small()
            .label("转到")
            .on_click(cx.listener(|form, _, window, cx| {
                let text = form.input.read(cx).value().to_string();
                let target = form.target.clone();
                let result = target.update(cx, |view, view_cx| {
                    view.apply_goto(&text, window, view_cx)
                });
                match result {
                    Ok(_) => window.close_sheet(cx),
                    Err(message) => {
                        form.error = Some(message);
                        cx.notify();
                    }
                }
            }));
        div()
            .v_flex()
            .w_full()
            .gap_2()
            .child(div().text_xs().text_color(muted).child(hint))
            .child(Input::new(&self.input))
            .when_some(self.error.clone(), |this, message| {
                this.child(div().text_xs().text_color(danger).child(message))
            })
            .child(div().h_flex().justify_end().gap_2().child(cancel).child(go))
    }
}

/// 只读事实的行排版（标签 muted、值常规色；`w(rems(6))` 让四行标签左对齐成一列）
fn fact_rows(rows: Vec<(&'static str, String)>, cx: &App) -> AnyElement {
    let muted = cx.theme().colors.muted_foreground;
    let mut list = div().id("editor-fact-rows").test_support().v_flex().w_full().gap_1();
    for (label, value) in rows {
        list = list.child(
            div()
                .h_flex()
                .gap_3()
                .text_sm()
                .child(
                    div()
                        .flex_none()
                        .w(rems(6.0))
                        .text_color(muted)
                        .child(label),
                )
                .child(div().child(value)),
        );
    }
    list.into_any_element()
}
