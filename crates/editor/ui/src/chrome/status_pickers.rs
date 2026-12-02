// 责任: 状态栏两个"选项型"入口的弹层——行尾序列（LF / CRLF）与缩进（2/4/8 空格、制表符）。
// 边界: 只摆候选与回跳，不写文档元数据：行尾走宿主命令（`doc.set-newline`，磁盘格式归宿主的 `Doc`），
//       缩进落视图内核并触发宿主会话快照（与设置页 `set_indent` 同一条口）。
// 形态对齐 VSCode：换行只改"保存时怎么写"，不动内存正文（`DiskFiles::write` 按 `FileFormat` 归一）；
// 缩进只换规则，不重排现有文本（重排是「转换缩进」另一条命令，本刀不做）。

use editor_model::doc::Newline;
use editor_model::indent::IndentRules;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use crate::chrome::{INDENT_PICKER_MIN_WIDTH, NEWLINE_PICKER_MIN_WIDTH};
use crate::panel::EditorView;

/// 状态栏行尾段：`LF` / `CRLF` 按钮 → 候选列表（当前项打勾）
pub fn render_newline(current: Option<Newline>, entity: Entity<EditorView>) -> AnyElement {
    let label = current.unwrap_or_default().label();
    Popover::new("editor-newline-popover")
        .trigger(
            Button::new("editor-newline")
                .ghost()
                .xsmall()
                .label(label)
                .tooltip("选择行尾序列")
                .debug_selector(|| "editor-newline".to_string()),
        )
        .content(move |_state, _window, cx| {
            let muted = cx.theme().colors.muted_foreground;
            let mut body = div()
                .id("editor-newline-menu")
                .test_support()
                .v_flex()
                .p_1()
                .min_w(rems(NEWLINE_PICKER_MIN_WIDTH))
                .child(div().px_1().text_xs().text_color(muted).child("行尾序列"));
            for newline in Newline::ALL {
                let target = entity.clone();
                body = body.child(
                    Button::new(SharedString::from(format!(
                        "editor-newline-{}",
                        newline.label()
                    )))
                    .ghost()
                    .small()
                    .label(newline.label())
                    .toggled(current == Some(newline))
                    .on_click(move |_, window, cx| {
                        target.update(cx, |view, view_cx| {
                            view.request_newline(newline, window, view_cx);
                        });
                    }),
                );
            }
            body.child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(muted)
                    .child("保存时按此换行写入正文"),
            )
        })
        .into_any_element()
}

/// 状态栏缩进段：`Spaces: N` / `Tab` → 候选列表（当前项打勾）
pub fn render_indent(current: IndentRules, entity: Entity<EditorView>) -> AnyElement {
    let label = indent_label(current);
    Popover::new("editor-indent-popover")
        .trigger(
            Button::new("editor-indent")
                .ghost()
                .xsmall()
                .label(label)
                .tooltip("选择缩进")
                .debug_selector(|| "editor-indent".to_string()),
        )
        .content(move |_state, _window, cx| {
            let muted = cx.theme().colors.muted_foreground;
            let mut body = div()
                .id("editor-indent-menu")
                .test_support()
                .v_flex()
                .p_1()
                .min_w(rems(INDENT_PICKER_MIN_WIDTH))
                .child(div().px_1().text_xs().text_color(muted).child("缩进"));
            for (label, rules) in indent_candidates() {
                let target = entity.clone();
                body = body.child(
                    Button::new(SharedString::from(format!("editor-indent-{}", label)))
                        .ghost()
                        .small()
                        .label(label)
                        .toggled(rules == current)
                        .on_click(move |_, _window, cx| {
                            target.update(cx, |view, view_cx| {
                                view.set_indent(rules, view_cx);
                            });
                        }),
                );
            }
            body.child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(muted)
                    .child("只换规则，不重排现有文本"),
            )
        })
        .into_any_element()
}

/// 缩进段文案（状态栏与弹层触发器同一口径：硬制表符写 `Tab`，空格写 `Spaces: N`）
pub fn indent_label(rules: IndentRules) -> String {
    if rules.hard_tabs() {
        "Tab".to_string()
    } else {
        format!("Spaces: {}", rules.tab_size())
    }
}

/// 缩进候选（纯表：顺序即展示顺序，测试直接断言）
pub fn indent_candidates() -> [(&'static str, IndentRules); 4] {
    [
        ("Spaces: 2", IndentRules::new(2, false)),
        ("Spaces: 4", IndentRules::new(4, false)),
        ("Spaces: 8", IndentRules::new(8, false)),
        ("Tab", IndentRules::tabs()),
    ]
}
