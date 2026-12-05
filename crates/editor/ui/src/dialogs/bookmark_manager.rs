// 责任: 书签管理器浮层——搜索定位 + 列表（位置 / 标签 / 操作）+ 双击跳转，筛选是纯函数
// （`filtered`）。本层只摆：书签集合归 `PanelState`，跳转 / 改说明 / 删除都由回调交回视图。
//
// 与旧栈 v4 的差别（有意的）：旧栈把「折叠说明」也算一类书签（`BookmarkKind::Fold`，
// 判据是 label ≠ 行号），新栈的折叠态在内核（`fold_map`，候选归 `model::fold`）、说明只挂在
// 书签上，没有第二条轴；所以筛选只剩搜索，不摆「全部 / 书签 / 折叠」那排按钮（摆了也是三个
// 按钮两个死）。
//
// 实体（Input）必须在**开窗前**建：`window.open_dialog` 的 builder 每次重绘都会重跑，
// 在 builder 里 `cx.new` 会一帧造一个实体。

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{InteractiveElementExt as _, StyledExt as _};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _};
use gpui_kit::*;

/// 列表的一行（行号 **1 起**，与便携层 `DocMeta.bookmarks` 同口径）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub line: usize,
    /// 说明（`None` = 纯书签，没有说明）
    pub label: Option<String>,
}

/// 说明列最多显示多少字（超长截断 + 省略号；按字符数，不依赖样式层，headless 可断言）
pub const MAX_LABEL_CHARS: usize = 48;

/// 搜索过滤：行号包含查询 / 说明包含查询（不区分大小写）；空查询原样返回
///
/// 纯函数：管理器每帧拿它重算列表，不缓存、不持有状态（输入框才是唯一事实）。
pub fn filtered(rows: &[Row], query: &str) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return rows.to_vec();
    }
    rows.iter()
        .filter(|row| {
            row.line.to_string().contains(&query)
                || row
                    .label
                    .as_deref()
                    .is_some_and(|label| label.to_lowercase().contains(&query))
        })
        .cloned()
        .collect()
}

/// 说明列文案（超长截断到 `max_chars` 个字符，尾部补省略号）
pub fn truncate_label(label: &str, max_chars: usize) -> String {
    let count = label.chars().count();
    if count <= max_chars {
        return label.to_string();
    }
    let head: String = label.chars().take(max_chars).collect();
    format!("{head}…")
}

/// 打开管理器浮层
///
/// 三个回调的行号都是 **1 起**（与本文件的 `Row` 一致）：跳转 / 编辑 / 删除的落地在视图，
/// 那里再换成内核的 0 基口径，本层不掺和。
pub fn open(
    window: &mut Window,
    cx: &mut App,
    rows: Vec<Row>,
    on_jump: impl Fn(usize, &mut Window, &mut App) + 'static,
    on_edit: impl Fn(usize, Option<String>, &mut Window, &mut App) + 'static,
    on_delete: impl Fn(usize, &mut Window, &mut App) + 'static,
) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索行号 / 说明…"));
    let on_jump = Rc::new(on_jump);
    let on_edit = Rc::new(on_edit);
    let on_delete = Rc::new(on_delete);

    window.open_dialog(cx, move |dialog, _window, cx| {
        let theme = cx.theme();
        let muted = theme.colors.muted_foreground;
        let border = theme.colors.border;
        let primary = theme.colors.primary;

        let query = input.read(cx).value().to_string();
        let shown = filtered(&rows, &query);

        let search = div()
            .debug_selector(|| "editor-dialog-editor-bookmark-search".to_string())
            .child(Input::new(&input));

        let header = div()
            .h_flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(border)
            .text_xs()
            .text_color(muted)
            .child(div().w_10().child("位置"))
            .child(div().flex_1().child("标签"))
            .child(div().w_16().child("操作"));

        let row_children = shown.iter().map(|row| {
            let line = row.line;
            let (badge, badge_color) = match row.label.as_deref() {
                Some(label) if !label.trim().is_empty() => (truncate_label(label, MAX_LABEL_CHARS), muted),
                _ => ("书签".to_string(), primary),
            };
            let current = row.label.clone();
            let on_jump = Rc::clone(&on_jump);
            let on_edit = Rc::clone(&on_edit);
            let on_delete = Rc::clone(&on_delete);
            div()
                .id(("editor-bookmark-row", line))
                .h_flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(border)
                .debug_selector(move || format!("editor-dialog-editor-bookmark-line-{line}"))
                .on_double_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    on_jump(line, window, cx);
                })
                .child(
                    div()
                        .w_10()
                        .text_xs()
                        .text_color(muted)
                        .child(line.to_string()),
                )
                .child(
                    div()
                        .h_flex()
                        .flex_1()
                        .items_center()
                        .gap_1()
                        .child(div().text_xs().text_color(badge_color).child(badge)),
                )
                .child(
                    div()
                        .w_16()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .justify_end()
                        .child(
                            Button::new(("editor-bookmark-edit", line))
                                .ghost()
                                .small()
                                .icon(IconName::Pencil)
                                .tooltip("编辑说明")
                                .debug_selector(move || {
                                    format!("editor-dialog-editor-bookmark-edit-{line}")
                                })
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    on_edit(line, current.clone(), window, cx);
                                }),
                        )
                        .child(
                            Button::new(("editor-bookmark-delete", line))
                                .ghost()
                                .small()
                                .icon(IconName::Trash)
                                .tooltip("删除书签")
                                .debug_selector(move || {
                                    format!("editor-dialog-editor-bookmark-delete-{line}")
                                })
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    on_delete(line, window, cx);
                                }),
                        ),
                )
        });

        // 搜索框与表头在**有书签时**常显：无匹配那档也要留着，否则用户无法清掉查询
        let search_block = (!rows.is_empty()).then(|| {
            div()
                .v_flex()
                .w_full()
                .gap_0()
                .child(search)
                .child(header)
        });

        let list = if rows.is_empty() {
            div()
                .w_full()
                .text_xs()
                .text_color(muted)
                .py_4()
                .flex()
                .justify_center()
                .debug_selector(|| "editor-dialog-editor-bookmark-empty".to_string())
                .child("还没有书签 —— Ctrl+Shift+B 或工具栏「切换书签」")
        } else if shown.is_empty() {
            div()
                .w_full()
                .text_xs()
                .text_color(muted)
                .py_4()
                .flex()
                .justify_center()
                .debug_selector(|| "editor-dialog-editor-bookmark-no-match".to_string())
                .child("没有匹配的书签 —— 试试行号 / 说明")
        } else {
            div()
                .v_flex()
                .w_full()
                .gap_0()
                .children(row_children)
        };

        let body = div()
            .v_flex()
            .w_full()
            .children(search_block)
            .child(list);

        let close = Button::new("editor-bookmark-close")
            .with_variant(ButtonVariant::Ghost)
            .small()
            .label("关闭")
            .on_click(|_, window, cx| window.close_dialog(cx));

        dialog
            .title("书签")
            .child(body)
            .footer(DialogFooter::new().child(close))
    });
}
