// 责任: 宿主侧的 SQL 静态分析对话框（资源清单 / 列血缘）——把 services 算出的快照摆成
// 一个只读对话框，内容渲染复用 `editor_ui::chrome::sql_panel::body`。
//
// 边界：
//   - 解析在 `editor-services`（`sql::resources` / `sql::lineage`），渲染在 `editor-ui`，
//     本文件只做"算 + 开窗 + 关闭按钮"的装配；
//   - **不写回 EditorView**：命令出口（sink）发生在视图 `handle` 的实体更新里，那里再
//     `view.update` 会重入借用；`window.open_dialog` 不借实体，所以对话框由宿主直接开。

use editor_model::sql_panel::SqlPanelState;
use editor_services::sql::{lineage, plan, resources};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::*;
use rds_sql::{SqlDialect, TableCatalog};

/// 打开「SQL 资源」对话框（语句引用的表 / CTE / 列；静态，不需要连接）
pub fn open_resources(window: &mut Window, cx: &mut App, text: &str, dialect: Option<&str>) {
    let state = resources::resource_panel(text, resolve_dialect(dialect));
    show(window, cx, state);
}

/// 打开「列血缘」对话框（`offset` 是光标字符偏移；`catalog` 是会话目录快照，
/// 没有就按纯静态跑——常量 / 表达式列照样能追）
pub fn open_lineage(
    window: &mut Window,
    cx: &mut App,
    text: &str,
    offset: usize,
    dialect: Option<&str>,
    catalog: Option<&dyn TableCatalog>,
) {
    let dialect = resolve_dialect(dialect);
    let state = match catalog {
        Some(catalog) => lineage::lineage_panel_with(text, offset, dialect, catalog),
        None => lineage::lineage_panel(text, offset, dialect),
    };
    show(window, cx, state);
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
    slug.and_then(SqlDialect::from_name).unwrap_or(SqlDialect::Ansi)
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
