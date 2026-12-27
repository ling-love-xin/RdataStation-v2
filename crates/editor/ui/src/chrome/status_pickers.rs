// 责任: 状态栏"选项型"入口里就地选一项的菜单——行尾序列（LF / CRLF）、编码（用其他编码重开 /
//       以其他编码保存）、光标数（向上 / 向下加光标、只留一个）。
// 边界: 只摆候选与回跳，不写文档元数据：行尾走宿主命令（`doc.set-newline`，磁盘格式归宿主的 `Doc`），
//       编码两条同样交宿主（`doc.reopen-encoding` / `doc.save-encoding`，读盘 / 写盘都在宿主）。
//
// 为什么缩进与不可见字符**不在**这里: 两者都要"多行 + 每行一个控件 / 一个输入框"，
// `PopupMenu` 摆不下输入框，所以在 `chrome::indent_panel` / `chrome::invisibles_panel`
// 走同一锚的受控浮层（`status_popup::panel_trigger`）。本文件只剩"点一项就完事"的那三段。
//
// 形态对齐 VSCode：
//   - 换行只改"保存时怎么写"，不动内存正文（`DiskFiles::write` 按 `FileFormat` 归一）；
//   - 编码段同 VSCode 的两条动作——重开 = 按该编码重新解码磁盘内容（脏文档由宿主拒绝），
//     保存 = 按该编码写回当前路径；两条都改宿主 `Doc::format`，不改内存正文。
//
// 弹层的锚与骨架统一走 [`crate::chrome::status_popup`]（从按钮处向上开，不各写一套）。

use editor_model::doc::{Encoding, FileFormat, Newline};
use editor_model::indent::IndentRules;
use gpui_kit::*;

use crate::chrome::status_popup;
use crate::panel::EditorView;

/// 状态栏行尾段：`LF` / `CRLF` 按钮 → 候选菜单（当前项打勾）
pub fn render_newline(current: Option<Newline>, entity: Entity<EditorView>) -> AnyElement {
    let label = current.unwrap_or_default().label();
    status_popup::trigger(
        "editor-newline",
        label,
        "选择行尾序列",
        move |menu, _window, _cx| {
            let mut menu = menu.label("行尾序列");
            for newline in Newline::ALL {
                let target = entity.clone();
                menu = menu.item(status_popup::item(
                    newline.label(),
                    current == Some(newline),
                    move |_, window, cx| {
                        target.update(cx, |view, view_cx| {
                            view.request_newline(newline, window, view_cx);
                        });
                    },
                ));
            }
            menu
        },
    )
}

/// 状态栏编码段：当前编码 → 两段动作（`用其他编码重新打开` / `以其他编码保存`，各 5 档候选）
///
/// 两段都交宿主：重开要 `read_with` 强制解码再整篇换缓冲区（脏文档由宿主拒绝并提示），
/// 保存要按 `FileFormat` 转码写盘——两件事都在 I/O 那一侧（UI 层不碰盘）。当前编码在第一段
/// 打勾，只是"现在用的是哪档"的标记，不代表点了它就会重开（同编码重开等价于照磁盘重载，宿主自己判）。
pub fn render_encoding(format: Option<FileFormat>, entity: Entity<EditorView>) -> AnyElement {
    let current = format.unwrap_or_default().encoding;
    status_popup::trigger(
        "editor-encoding",
        current.label(),
        "编码：用其他编码重新打开 / 以其他编码保存",
        move |menu, _window, _cx| {
            let mut menu = menu.label("用其他编码重新打开");
            for encoding in Encoding::ALL {
                let target = entity.clone();
                menu = menu.item(status_popup::item(
                    encoding.label(),
                    current == encoding,
                    move |_, window, cx| {
                        target.update(cx, |view, view_cx| {
                            view.request_reopen_encoding(encoding, window, view_cx);
                        });
                    },
                ));
            }
            menu = menu.separator().label("以其他编码保存");
            for encoding in Encoding::ALL {
                let target = entity.clone();
                menu = menu.item(status_popup::item(
                    encoding.label(),
                    false,
                    move |_, window, cx| {
                        target.update(cx, |view, view_cx| {
                            view.request_save_encoding(encoding, window, view_cx);
                        });
                    },
                ));
            }
            menu
        },
    )
}

/// 状态栏光标数格：`N 光标` → 多光标动作（向上 / 向下加光标、只留一个）
///
/// 三条都是内核现成能力（`input::AddCursorAbove` / `AddCursorBelow` / `Escape` 的塌缩），
/// 这里只是把"有这回事"摆出来：VSCode 没有状态栏入口，键位是 `Ctrl+Alt+↑/↓` 与 `Esc`，
/// 新用户不查键位表就发现不了。列选择本身不用开关：`Alt+Shift` 拖拽由内核原生框选
/// （`build_columnar_selection`，每显示行一条选区），本层不介入鼠标。
pub fn render_cursors(count: usize, entity: Entity<EditorView>) -> AnyElement {
    let label = format!("{count} 光标");
    status_popup::trigger(
        "editor-cursors",
        label,
        "多光标：向上 / 向下加光标，或只留一个（Ctrl+Alt+↑/↓、Esc）",
        move |menu, _window, _cx| {
            let mut menu = menu.label("多光标");
            let up = entity.clone();
            menu = menu.item(status_popup::item(
                "向上加光标",
                false,
                move |_, window, cx| {
                    up.update(cx, |view, view_cx| {
                        view.add_cursor_above(window, view_cx);
                    });
                },
            ));
            let down = entity.clone();
            menu = menu.item(status_popup::item(
                "向下加光标",
                false,
                move |_, window, cx| {
                    down.update(cx, |view, view_cx| {
                        view.add_cursor_below(window, view_cx);
                    });
                },
            ));
            menu = menu.separator().label("列选择：Alt+Shift 拖拽框一块");
            let collapse = entity.clone();
            menu.item(status_popup::item(
                "只留一个光标",
                false,
                move |_, window, cx| {
                    collapse.update(cx, |view, view_cx| {
                        view.collapse_cursors(window, view_cx);
                    });
                },
            ))
        },
    )
}

/// 缩进段文案（状态栏与弹层触发器同一口径：硬制表符写 `Tab`，空格写 `Spaces: N`）
pub fn indent_label(rules: IndentRules) -> String {
    if rules.hard_tabs() {
        "Tab".to_string()
    } else {
        format!("Spaces: {}", rules.tab_size())
    }
}
