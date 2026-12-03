// 责任: 状态栏五个"选项型"入口的菜单——行尾序列（LF / CRLF）、缩进（空格/制表符 + 宽度 +
//       检测/转换）、编码（用其他编码重开 / 以其他编码保存）、不可见字符（空白字符 / 隐藏字符
//       各自显隐）、光标数（向上 / 向下加光标、只留一个）。
// 边界: 只摆候选与回跳，不写文档元数据：行尾走宿主命令（`doc.set-newline`，磁盘格式归宿主的 `Doc`），
//       缩进落视图内核并触发宿主会话快照（与设置页 `set_indent` 同一条口），
//       编码两条同样交宿主（`doc.reopen-encoding` / `doc.save-encoding`，读盘 / 写盘都在宿主）。
//
// 形态对齐 VSCode：
//   - 换行只改"保存时怎么写"，不动内存正文（`DiskFiles::write` 按 `FileFormat` 归一）；
//   - 缩进段不是一个"四选一的固定表"，而是 VSCode 那套四件事——空格/制表符、宽度（2/4/6/8）、
//     「从内容检测缩进」、「将缩进转换为空格 / 制表符」。检测与转换的算法在 model
//     （`IndentRules::{detect,convert}`），本层只负责触发；
//   - 编码段同 VSCode 的两条动作——重开 = 按该编码重新解码磁盘内容（脏文档由宿主拒绝），
//     保存 = 按该编码写回当前路径；两条都改宿主 `Doc::format`，不改内存正文。
//
// 弹层的锚与骨架统一走 [`crate::chrome::status_popup`]（从按钮处向上开，不各写一套）。

use editor_model::doc::{Encoding, FileFormat, Newline};
use editor_model::indent::IndentRules;
use gpui_kit::*;

use crate::chrome::status_popup;
use crate::panel::EditorView;

/// 缩进宽度候选（VSCode 同款四档；顺序即展示顺序）
pub const INDENT_SIZES: &[usize] = &[2, 4, 6, 8];

/// 状态栏行尾段：`LF` / `CRLF` 按钮 → 候选菜单（当前项打勾）
pub fn render_newline(current: Option<Newline>, entity: Entity<EditorView>) -> AnyElement {
    let label = current.unwrap_or_default().label();
    status_popup::trigger("editor-newline", label, "选择行尾序列", move |menu, _window, _cx| {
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
    })
}

/// 状态栏缩进段：`Spaces: N` / `Tab` 按钮 → VSCode 式四件事（形式 / 宽度 / 检测 / 转换）
pub fn render_indent(current: IndentRules, entity: Entity<EditorView>) -> AnyElement {
    let label = indent_label(current);
    status_popup::trigger("editor-indent", label, "选择缩进", move |menu, _window, _cx| {
        let mut menu = menu.label("缩进形式");
        for (text, hard_tabs) in [("空格缩进", false), ("制表符缩进", true)] {
            let target = entity.clone();
            menu = menu.item(status_popup::item(
                text,
                current.hard_tabs() == hard_tabs,
                move |_, _window, cx| {
                    target.update(cx, |view, view_cx| {
                        // 只换形式、沿用当前宽度（VSCode 同行为）
                        let next = IndentRules::new(view.indent(view_cx).tab_size(), hard_tabs);
                        view.set_indent(next, view_cx);
                    });
                },
            ));
        }

        menu = menu.separator().label("缩进宽度");
        for size in INDENT_SIZES {
            let target = entity.clone();
            let size = *size;
            menu = menu.item(status_popup::item(
                size.to_string(),
                current.tab_size() == size,
                move |_, _window, cx| {
                    target.update(cx, |view, view_cx| {
                        // 只换宽度、沿用当前形式
                        let next = IndentRules::new(size, view.indent(view_cx).hard_tabs());
                        view.set_indent(next, view_cx);
                    });
                },
            ));
        }

        menu = menu.separator().label("转换");
        let detect = entity.clone();
        menu = menu.item(status_popup::item("从内容检测缩进", false, move |_, _window, cx| {
            detect.update(cx, |view, view_cx| {
                view.detect_indent(view_cx);
            });
        }));
        let to_spaces = entity.clone();
        menu = menu.item(status_popup::item(
            "将缩进转换为空格",
            !current.hard_tabs(),
            move |_, window, cx| {
                to_spaces.update(cx, |view, view_cx| {
                    view.convert_indent(false, window, view_cx);
                });
            },
        ));
        let to_tabs = entity.clone();
        menu.item(status_popup::item(
            "将缩进转换为制表符",
            current.hard_tabs(),
            move |_, window, cx| {
                to_tabs.update(cx, |view, view_cx| {
                    view.convert_indent(true, window, view_cx);
                });
            },
        ))
    })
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
                menu = menu.item(status_popup::item(encoding.label(), false, move |_, window, cx| {
                    target.update(cx, |view, view_cx| {
                        view.request_save_encoding(encoding, window, view_cx);
                    });
                }));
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
            menu = menu.item(status_popup::item("向上加光标", false, move |_, window, cx| {
                up.update(cx, |view, view_cx| {
                    view.add_cursor_above(window, view_cx);
                });
            }));
            let down = entity.clone();
            menu = menu.item(status_popup::item("向下加光标", false, move |_, window, cx| {
                down.update(cx, |view, view_cx| {
                    view.add_cursor_below(window, view_cx);
                });
            }));
            menu = menu.separator().label("列选择：Alt+Shift 拖拽框一块");
            let collapse = entity.clone();
            menu.item(status_popup::item("只留一个光标", false, move |_, window, cx| {
                collapse.update(cx, |view, view_cx| {
                    view.collapse_cursors(window, view_cx);
                });
            }))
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

/// 状态栏不可见字符格：`不可见` / `不可见 · 空白` / `不可见 · 隐藏` / `不可见 · 全部`
/// → 两项打勾（显示空白字符 / 显示隐藏字符）
///
/// 两条路分开是有语义的（旧栈 2c 同一裁决）：`\t` `空格` 有正常语义，交给内核原生渲染
/// （`•` / `→`）；零宽 / 特殊空格 / 控制字符才是"看着像没有、实际有"的东西，走填充标注。
/// 两项都只是显示偏好，不写文档、不进撤销栈、不随会话持久化。
pub fn render_invisibles(state: crate::chrome::status_bar::Invisibles, entity: Entity<EditorView>) -> AnyElement {
    let label = state.label();
    status_popup::trigger(
        "editor-invisibles",
        label,
        "不可见字符显示：空白字符 • → / 隐藏字符（零宽·控制字符）标注",
        move |menu, _window, _cx| {
        let spaces = state.spaces;
        let target = entity.clone();
        let hidden = state.hidden;
        menu.label("显示")
            .item(status_popup::item("显示空白字符", spaces, move |_, window, cx| {
                target.update(cx, |view, view_cx| {
                    view.set_show_whitespaces(!spaces, window, view_cx);
                });
            }))
            .item({
                let target = entity.clone();
                status_popup::item("显示隐藏字符", hidden, move |_, _window, cx| {
                    target.update(cx, |view, view_cx| {
                        view.set_show_invisible(!hidden, view_cx);
                    });
                })
            })
    })
}
