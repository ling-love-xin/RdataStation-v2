// 责任: 模板选择器——把宿主注入的模板表摆成一组可点行，点中就把正文交回
// `EditorView::insert_template`；本层不读存储、不碰文档。
//
// 边界：模板数据由宿主从 `store::persistence::sql_template_store` 读出、经
// `EditorView::set_templates` 注入（编辑器 UI crate 不依赖 store，门禁 ② 管这条）。
// 插入、只读拦截、占位符选中都在视图层（`EditorView::insert_template`）；本层只负责
// "摆哪几行、点了交什么"，因此可以单测（`placeholder_range`）。
//
// 与旧库（`7044c5d6:crates/editor/src/view/host/toolbar/render_buttons.rs` 的
// `render_template_button`）的差异只有两处：旧库用 `DropdownButton` + `PopupMenuItem`，
// 这里用 `Popover` + `Button`（下拉菜单项的事件与实体缓存不适合每帧重建的模板表）；
// 旧库 `placeholder_range` 返回**字节**偏移，这里返回**字符**偏移（内核 `cursor()`
// 与 `set_selected_range` 都是字符口径，模板正文含中文时字节偏移会错位）。

use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use crate::panel::EditorView;

/// 面板里的一行模板（宿主注入的只读副本）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateRow {
    /// 展示名（旧库菜单项文案同源：`SqlTemplate::name`）
    pub name: String,
    /// 插入文档的正文（`SqlTemplate::content`）
    pub content: String,
    /// 分类（`SqlTemplate::category`；本版只用于列表顺序，不另立分组标题）
    pub category: String,
}

impl TemplateRow {
    pub fn new(
        name: impl Into<String>,
        content: impl Into<String>,
        category: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            content: content.into(),
            category: category.into(),
        }
    }
}

/// 模板正文里的占位符区间（**字符**偏移，含花括号本身）
///
/// 内置模板统一用 `{table}` 作表名占位（旧库 `language::completion::placeholder_range`
/// 同口径）：插入后把这一段选中，用户直接打字就顶掉它。找不到占位符 → `None`（不选区）。
pub fn placeholder_range(content: &str) -> Option<(usize, usize)> {
    const MARK: &str = "{table}";
    let byte = content.find(MARK)?;
    // 字节 → 字符：`cursor()` / `set_selected_range` 都是字符偏移，模板正文含中文时
    // 直接拿字节数会落到别的字符上
    let start = content[..byte].chars().count();
    Some((start, start + MARK.chars().count()))
}

/// 选择器入口 + 弹出面板（`插入模板` 按钮 → 模板列表）
///
/// 受控 `Popover`（`open` + `on_open_change` 回写 `EditorView::template_picker_open`）：
/// 菜单项 / 键位那条路径（`handle("edit.insert-template")` → `Route::View(InsertTemplate)`）
/// 只把字段置 true，要看到面板**前提是这个控件在树上**——所以布局层不允许把模板项塞进
/// 下拉组的 ▾（`Group::holds_own_slot` 那条不变量），含它的组只能是平铺 / 只显首项。
pub fn render(view: &EditorView, entity: Entity<EditorView>) -> AnyElement {
    let width = rems(crate::chrome::TEMPLATE_PICKER_WIDTH);
    let max_height = rems(crate::chrome::TEMPLATE_PICKER_MAX_HEIGHT);
    let open = view.template_picker_open();
    let rows = view.templates().to_vec();
    let empty = rows.is_empty();
    let weak = entity.downgrade();

    Popover::new("editor-template-popover")
        // 放在工具栏中段：面板向下展开，向左对齐按钮左缘即可，不需要额外偏移
        .open(open)
        .on_open_change({
            let weak = weak.clone();
            move |open, _window, cx| {
                let open = *open;
                weak.update(cx, |view, cx| {
                    view.set_template_picker_open(open, cx);
                })
                .ok();
            }
        })
        .trigger(
            Button::new("editor-template-trigger")
                .ghost()
                .small()
                .icon(IconName::FilePlus)
                .label("模板")
                .disabled(empty)
                .tooltip(if empty {
                    "没有可用模板"
                } else {
                    "插入模板"
                })
                .debug_selector(|| "editor-template-trigger".to_string()),
        )
        .content(move |_state, _window, cx| {
            let muted = cx.theme().colors.muted_foreground;
            let mut body = div()
                .id("editor-template-panel")
                .test_support()
                .v_flex()
                .gap_1()
                .p_2()
                .w(width)
                .max_h(max_height)
                .overflow_y_scrollbar()
                .child(div().px_1().text_xs().text_color(muted).child("插入模板"))
                .child(Separator::horizontal());
            if rows.is_empty() {
                body = body.child(
                    div()
                        .px_1()
                        .text_xs()
                        .text_color(muted)
                        .child("没有可用模板"),
                );
            }
            for (index, row) in rows.iter().enumerate() {
                let weak = weak.clone();
                let content = row.content.clone();
                body = body.child(
                    Button::new(SharedString::from(format!("editor-template-item-{index}")))
                        .ghost()
                        .small()
                        .label(SharedString::from(row.name.clone()))
                        .on_click(move |_, window, cx| {
                            let content = content.clone();
                            weak.update(cx, |view, cx| {
                                view.insert_template(&content, window, cx);
                            })
                            .ok();
                        }),
                );
            }
            body
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    // 不用 `use super::*`：本文件 glob 导入了 `gpui_kit::*`，其中 `test` 是 gpui 的
    // 属性宏（`#[gpui::test]` 的短名），会把 `#[test]` 解析成它、展开到递归上限。
    use super::{TemplateRow, placeholder_range};

    #[test]
    fn a_plain_ascii_template_selects_the_placeholder() {
        let content = "SELECT * FROM {table};";
        assert_eq!(placeholder_range(content), Some((14, 21)));
    }

    #[test]
    fn a_template_with_chinese_before_the_mark_reports_char_offsets() {
        // 8 个中文字 + `\n` + `SELECT count(*) FROM `（21）→ 占位符起于第 30 个字符
        let content = "统计表的记录总数\nSELECT count(*) FROM {table};";
        let range = placeholder_range(content);
        assert_eq!(range, Some((30, 37)), "中文前缀按字符计数，不是字节");
        if let Some((start, end)) = range {
            assert_eq!(
                content
                    .chars()
                    .skip(start)
                    .take(end - start)
                    .collect::<String>(),
                "{table}"
            );
        }
    }

    #[test]
    fn a_template_without_the_mark_has_no_selection() {
        assert_eq!(placeholder_range("SELECT 1;"), None);
    }

    #[test]
    fn rows_keep_the_host_order_and_fields() {
        let rows = [
            TemplateRow::new("查询所有记录", "SELECT * FROM {table};", "查询"),
            TemplateRow::new("删除记录", "DELETE FROM {table};", "维护"),
        ];
        assert_eq!(rows[0].category, "查询");
        assert_eq!(rows[1].name, "删除记录");
    }
}
