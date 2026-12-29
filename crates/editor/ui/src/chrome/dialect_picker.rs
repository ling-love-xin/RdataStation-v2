// 责任: 状态栏方言段的交互入口——一个按钮 + 以该按钮为锚的菜单（可选项可点，社区项列出来但置灰），
// 点击交 `EditorView::request_dialect`（刀 6b：非空文档走宿主预览窗确认后才换，空文档直接换）。
//
// 边界: 本层不认识 `SqlDialect`（门禁 ②：ui 只能依赖 model + gpui-kit），列表与当前值都是
// 宿主折好的 `(slug, label, selectable)`；不持久化、不写 `DocMeta`、不碰 store——
// "方言落盘"是宿主订阅 `DialectChanged` 之后的事。

use gpui_kit::*;

use crate::chrome::status_popup;
use crate::panel::EditorView;

/// 一个方言条目（宿主把 `SqlDialect::ALL` + `community()` 折成这份不带类型的形状）
///
/// 为什么不在这里放枚举：`rds-sql` 不在 ui 的允许依赖里，方言身份的权威只有
/// `rds_sql::SqlDialect` 一份；这一层只承载"显示成什么样、能不能点"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialectChoice {
    /// 上游 slug（`SqlDialect::name()` 原文，如 `postgres` / `athena`）
    pub slug: String,
    /// 展示名（`SqlDialect::label()` 原文，如 `PostgreSQL` / `标准 SQL`）
    pub label: String,
    /// 社区方言（上游能解析、本项目没有驱动）→ 列出但点不动
    pub selectable: bool,
}

/// 方言段入口：`当前方言名` 按钮 → 可选 18 项 + 社区 12 项（置灰），菜单锚在按钮上向上开
pub fn render(
    current: Option<DialectChoice>,
    options: Vec<DialectChoice>,
    entity: Entity<EditorView>,
) -> AnyElement {
    // 标签取当前项的展示名；没有（非 SQL 文档）时不该走到这里，兜底也不编别名
    let label = current
        .as_ref()
        .map(|choice| choice.label.clone())
        .unwrap_or_else(|| "标准 SQL".to_string());
    let current_slug = current.as_ref().map(|choice| choice.slug.clone());
    status_popup::trigger(
        "editor-dialect",
        label,
        "切换方言",
        move |menu, _window, _cx| {
            let mut menu = menu.label("方言");
            // 先可选、后置灰：宿主已经把两段按这个顺序拼好，这里在"第一项不可选"处插一条节标题
            let mut shown_unavailable = false;
            for choice in options.iter() {
                if !choice.selectable && !shown_unavailable {
                    shown_unavailable = true;
                    menu = menu.separator().label("社区方言（暂无驱动）");
                }
                let slug = choice.slug.clone();
                let is_current = current_slug.as_deref() == Some(slug.as_str());
                if choice.selectable {
                    let target = entity.clone();
                    let picked = choice.clone();
                    menu = menu.item(status_popup::item(
                        choice.label.clone(),
                        is_current,
                        move |_, window, cx| {
                            target.update(cx, |view, view_cx| {
                                view.request_dialect(picked.clone(), window, view_cx);
                            });
                        },
                    ));
                } else {
                    // 置灰项：`PopupMenuItem::disabled(true)` 不接点击（不是"点了没反应"的假按钮）
                    menu = menu.item(
                        gpui_kit::component::menu::PopupMenuItem::new(choice.label.clone())
                            .checked(is_current)
                            .disabled(true),
                    );
                }
            }
            menu
        },
    )
}
