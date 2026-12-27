// 责任: 宿主侧的 SQL 静态分析对话框（资源清单 / 列血缘）——把 services 算出的快照摆成
// 一个只读对话框，内容渲染复用 `editor_ui::chrome::sql_panel::body`。
//
// 边界：
//   - 解析在 `editor-services`（`sql::resources` / `sql::lineage`），渲染在 `editor-ui`，
//     本文件只做"算 + 开窗 + 关闭按钮"的装配；
//   - **不写回 EditorView**：命令出口（sink）发生在视图 `handle` 的实体更新里，那里再
//     `view.update` 会重入借用；`window.open_dialog` 不借实体，所以对话框由宿主直接开。

use std::ops::Range;

use editor_model::sql_panel::SqlPanelState;
use editor_services::sql::metadata::Catalog;
use editor_services::sql::{plan, resources};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::*;
use rds_sql::SqlDialect;

/// 打开「SQL 资源」对话框（语句引用的表 / CTE / 列；静态，不需要连接）
pub fn open_resources(window: &mut Window, cx: &mut App, text: &str, dialect: Option<&str>) {
    let state = resources::resource_panel(text, resolve_dialect(dialect));
    show(window, cx, state);
}

/// 打开「血缘」对话框（两个粒度在同一扇窗里：表级 / 列级；作用域只有选区 / 文档）
///
/// `selection` 是内核口径的**字节**区间（`HostCommand::selection`）；本函数换算成字符区间
/// 交给 services（`sql::lineage` 的偏移是字符）。`catalog` 是会话目录快照，没有就纯静态跑。
pub fn open_lineage(
    window: &mut Window,
    cx: &mut App,
    text: &str,
    selection: Option<(usize, usize)>,
    dialect: Option<&str>,
    catalog: Option<Catalog>,
) {
    crate::sql_lineage_window::open_lineage(
        window,
        cx,
        text.to_string(),
        selection_chars(text, selection),
        resolve_dialect(dialect),
        catalog,
    );
}

/// 字节区间 → **字符**区间（超出文本长度按文末夹住；切在多字节中间按前一个字符边界收）
///
/// 内核给的是字节偏移，services 的切句 / 选区口径是字符：这一层是唯一换算点。
pub fn selection_chars(text: &str, selection: Option<(usize, usize)>) -> Option<Range<usize>> {
    let (start, end) = selection?;
    if end <= start {
        return None;
    }
    let chars = |byte: usize| {
        let byte = byte.min(text.len());
        // 往回找最近的字符边界：`byte` 落在多字节序列中间时不该 panic 也不该吞掉半个字符
        let mut boundary = byte;
        while boundary > 0 && !text.is_char_boundary(boundary) {
            boundary -= 1;
        }
        text[..boundary].chars().count()
    };
    Some(chars(start)..chars(end))
}

/// 打开「解释计划」对话框（`offset` 是光标字符偏移：只看光标所在那条语句）
///
/// 与「执行计划」分工：这里**不执行 SQL、不发 EXPLAIN**，展示的是本地逻辑算子图
/// （sqlglot `planner::plan`），所以未连库的只读 SQL 也能看。
pub fn open_explain(
    window: &mut Window,
    cx: &mut App,
    text: &str,
    offset: usize,
    dialect: Option<&str>,
) {
    let state = plan::plan_panel(text, offset, resolve_dialect(dialect));
    show(window, cx, state);
}

/// 方言口径与 `Entry::open_dialect` 一致：认得出的文档方言优先，否则退回标准 SQL
///
/// 两份清单都是**静态解析**，方言只影响解析器选哪套语法；认不出就按 `Ansi` 解，
/// 不因为方言缺失而拒绝打开（拒绝只会让用户以为按钮坏了）。
fn resolve_dialect(slug: Option<&str>) -> SqlDialect {
    slug.and_then(SqlDialect::from_name)
        .unwrap_or(SqlDialect::Ansi)
}

/// 快照 → 只读对话框（标题取 `kind`，内容取 ui 的纯渲染，页脚：复制源码 + 关闭）
fn show(window: &mut Window, cx: &mut App, state: SqlPanelState) {
    let dialog_id = SharedString::from(format!("{}-close", state.kind.id()));
    let copy_id = SharedString::from(format!("{}-copy", state.kind.id()));
    let body_id = SharedString::from(format!("{}-body", state.kind.id()));
    window.open_dialog(cx, move |dialog, _window, cx| {
        let close = Button::new(dialog_id.clone())
            .with_variant(ButtonVariant::Ghost)
            .small()
            .label("关闭")
            .on_click(|_, window, cx| window.close_dialog(cx));
        let mut footer = DialogFooter::new();
        // 「复制」只在真有源码时出现：对账 / 写工单的人要的是能贴走的东西，不是一张图。
        // 没源码却给按钮，点下去只会往剪贴板写空串。
        if let Some(source) = state.detail.clone() {
            footer = footer.child(
                Button::new(copy_id.clone())
                    .with_variant(ButtonVariant::Secondary)
                    .small()
                    .label("复制 Mermaid")
                    .on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(source.clone()));
                        // 对话框不会自己关，复制的唯一反馈就是这声提示
                        window.push_notification(
                            gpui_kit::component::notification::Notification::success(
                                "已复制 Mermaid 源码",
                            ),
                            cx,
                        );
                    }),
            );
        }
        dialog
            .title(state.kind.title())
            .child(
                gpui_kit::div()
                    .debug_selector({
                        let body_id = body_id.clone();
                        move || body_id.to_string()
                    })
                    .child(editor_ui::chrome::sql_panel::body(&state, cx)),
            )
            .footer(footer.child(close))
    });
}

#[cfg(test)]
mod tests {
    use super::selection_chars;

    /// 按**字符**区间取子串（`&text[range]` 是字节切片，用它会掩盖换算错误）
    fn slice_chars(text: &str, range: std::ops::Range<usize>) -> String {
        text.chars()
            .skip(range.start)
            .take(range.end - range.start)
            .collect()
    }

    /// 字节区间 → 字符区间：ASCII 与多字节混排时不能错位（内核给字节，services 要字符）
    #[test]
    fn a_byte_selection_becomes_a_char_range() {
        let text = "-- 统计\nSELECT amount FROM t";
        // 「SELECT」的字节起点在首行注释 + 换行之后
        let start = text.find("SELECT").expect("文本里有 SELECT");
        let end = start + "SELECT amount".len();
        let range = selection_chars(text, Some((start, end))).expect("非空区间");
        assert_eq!(
            range.start,
            text[..start].chars().count(),
            "字符计数的口径要一致"
        );
        assert_ne!(range.start, start, "多字节注释在前，字节与字符必然不同");
        assert_eq!(slice_chars(text, range), "SELECT amount");
    }

    /// 空选区 / 越界：空就是 `None`（= 整篇文档），越界按文末夹住
    #[test]
    fn an_empty_or_past_the_end_selection_degrades_safely() {
        assert_eq!(selection_chars("SELECT 1", Some((3, 3))), None);
        assert_eq!(selection_chars("SELECT 1", None), None);
        let range = selection_chars("SELECT 1", Some((7, 999))).expect("越界也要给区间");
        assert_eq!(range, 7..8);
        // 切在多字节字符中间：退回该字符的起点，不 panic
        let text = "统计 amount";
        let range = selection_chars(text, Some((1, text.len()))).expect("区间");
        assert_eq!(range.start, 0, "起点退到字符边界");
        assert_eq!(slice_chars(text, range), "统计 amount");
    }
}
