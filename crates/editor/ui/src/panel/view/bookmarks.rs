// 责任: 书签说明的落点与 gutter 投影——写说明（`apply_bookmark_note`）、弹输入框
// （`open_bookmark_note_dialog`）、把书签集合画到 gutter（`sync_bookmarks`）。
//
// 为什么单独一支：`panel/view/mod.rs` 受门禁 ⑦ 规模线约束（1200 行硬拦），这三段只读写
// `panel.state()` 与 `body`，与「工具栏 / 正文 / 状态栏」三条渲染主线无耦合；搬出去不产生
// 第二份路由表（命令分派仍在 `view/mod.rs` 的 `handle`）。
//
// 不拆理由：三个函数共用一份 `bookmark_note` 校验口径与「状态权威、记号投影」这条纪律，
// 再拆两个文件只会把这条纪律复制两遍。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::Theme;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::dialogs::bookmark_note;

use super::{EditorView, EditorViewEvent};

impl EditorView {
    /// 落一条书签说明：对话框「保存」与测试共用**同一个**入口（行号 **0 起**）。
    ///
    /// 返回是否真的写了。无改动 / 超长（`MAX_CHARS`）/ "本来就没有说明又清空一遍"，都算没写，
    /// 面板状态一动不动——点保存不该凭空造出一个空说明。校验与定稿全在
    /// [`bookmark_note::Note`]，本层不重复判长度、不自己截断。
    ///
    /// 落状态后自己同步 gutter（与 `nav.toggle-bookmark` 分支同一条纪律：状态是权威、
    /// 记号是它的投影，投影只在落状态这一处更新，别让调用方记得再画一次）。
    pub fn apply_bookmark_note(&mut self, line: usize, text: &str, cx: &mut Context<Self>) -> bool {
        let initial = self
            .panel()
            .state()
            .bookmark_note(line)
            .unwrap_or_default()
            .to_string();
        // `Note` 的行号口径是「界面上看得见的行号」（1 起，`title()` 直接印出来），这里换算一次
        let mut note = bookmark_note::Note::new(line.saturating_add(1), initial);
        note.set_draft(text);
        let Some(label) = note.apply() else {
            return false;
        };
        self.panel_mut().state_mut().set_bookmark_note(line, Some(label));
        self.sync_bookmarks(cx);
        cx.emit(EditorViewEvent::StatusChanged);
        true
    }

    /// 给某行（**0 起**）弹书签说明输入框。
    ///
    /// 输入实体必须在**开窗前**建好：`window.open_dialog` 的 builder 每次重绘都会重跑，
    /// 在 builder 里 `cx.new` 会一帧造一个实体。预填 = 该行现有说明；没有说明就是空框
    /// （旧实现填「行号文本」是为了 sidecar 的 label 字段非空，新栈用 `Option` 表达同一件事）。
    pub(crate) fn open_bookmark_note_dialog(
        &self,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use gpui_kit::component::button::ButtonVariant;
        use gpui_kit::component::dialog::DialogFooter;
        use gpui_kit::component::input::{Input, InputState};
        use gpui_kit::component::{Sizable as _, WindowExt as _};

        let initial = self
            .panel()
            .state()
            .bookmark_note(line)
            .unwrap_or_default()
            .to_string();
        let line_1 = line.saturating_add(1);
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial, window, cx);
            state
        });
        let entity = cx.entity();

        window.open_dialog(cx, move |dialog, _window, cx| {
            let muted = cx.theme().colors.muted_foreground;
            let body = div()
                .v_flex()
                .w_full()
                .gap_2()
                .child(div().text_xs().text_color(muted).child(format!(
                    "第 {line_1} 行 · 写一句为什么记在这里（最多 {} 字）",
                    bookmark_note::MAX_CHARS
                )))
                .child(Input::new(&input));

            let cancel = Button::new("editor-bookmark-note-cancel")
                .with_variant(ButtonVariant::Ghost)
                .small()
                .label("取消")
                .on_click(|_, window, cx| window.close_dialog(cx));
            let save = Button::new("editor-bookmark-note-save")
                .with_variant(ButtonVariant::Primary)
                .small()
                .label("保存")
                .on_click({
                    let entity = entity.clone();
                    let input = input.clone();
                    move |_, window, cx| {
                        // `read` 只要 `&App`：显式重借用，别让同一个 `cx` 被推断成不可变的
                        let text = input.read(&*cx).value().to_string();
                        window.close_dialog(cx);
                        entity.update(cx, |this, this_cx| {
                            // 无改动时 `apply` 只返回 false，不必刷新；有改动它会自己同步 gutter
                            this.apply_bookmark_note(line, &text, this_cx);
                            this_cx.notify();
                        });
                    }
                });

            dialog
                .title(format!("书签说明 · 第 {line_1} 行"))
                .child(body)
                .footer(DialogFooter::new().child(cancel).child(save))
        });
    }

    /// 把面板的书签集合画到 gutter（颜色取主题 accent Token，本层不造色）
    pub(crate) fn sync_bookmarks(&mut self, cx: &mut Context<Self>) {
        let lines: Vec<usize> = self.panel().state().bookmarks().iter().copied().collect();
        // 没装主题全局（headless 测试）时取不到 Token：这一帧就不画，而不是崩——
        // 书签本身在面板状态里，装到有主题的界面时下一次同步自然补上
        let Some(color) = cx.try_global::<Theme>().map(|theme| theme.colors.accent) else {
            return;
        };
        self.body()
            .update(cx, |body, body_cx| body.set_bookmarks(&lines, color, body_cx));
    }
}
