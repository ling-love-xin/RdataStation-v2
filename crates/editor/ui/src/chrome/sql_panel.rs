// 责任: SQL 分析面板的**纯渲染**——把一份 `SqlPanelState` 快照摆成只读两列表 + 可选 mermaid 源码。
//
// 边界：
//   - 不算数据（`editor-services` 的 `sql::resources` / `sql::lineage` 算）；
//   - 不开窗口/对话框（宿主 `app` 调 `window.open_dialog`，内容闭包里调本函数）；
//   - 因此本函数只吃 `&SqlPanelState + &App`（主题取色），不需要实体、不碰窗口——可直接单测。
//
// 用 `description_list::DescriptionList` 而不是手搓两列：只读键值列表在 gpui-kit 有原生件，
// 手搓会分叉行高 / 边框 / 标签宽度三套口径（项目"能用原生就用原生"的第一铁律）。

use editor_model::sql_panel::SqlPanelState;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::description_list::DescriptionList;
use gpui_kit::component::separator::Separator;
use gpui_kit::*;

/// 面板主体（对话框 `child(...)` 直接用）
pub fn body(state: &SqlPanelState, cx: &App) -> AnyElement {
    let muted = cx.theme().colors.muted_foreground;
    let mono = cx.theme().mono_font_family.clone();
    let mut content = div()
        .v_flex()
        .w_full()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(state.summary.clone())),
        );

    if !state.rows.is_empty() {
        // 一行一列：资源清单行数常到十几条，横排三列会把长表名截断
        let mut list = DescriptionList::new().columns(1).bordered(true);
        for row in &state.rows {
            list = list.item(
                SharedString::from(row.label.clone()),
                SharedString::from(row.value.clone()),
                1,
            );
        }
        content = content.child(list);
    }

    if let Some(problem) = &state.problem {
        content = content.child(
            div()
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(problem.clone())),
        );
    }

    if let Some(detail) = &state.detail {
        content = content
            .child(Separator::horizontal())
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("Mermaid 源码（可复制到文档 / 预览）"),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(mono)
                    .child(SharedString::from(detail.clone())),
            );
    }

    content.into_any_element()
}

#[cfg(test)]
mod tests {
    use editor_model::sql_panel::{SqlPanelKind, SqlPanelState};

    /// 空态与有行两种输入都能构成快照（渲染本体依赖主题全局，不在单测里跑）
    #[test]
    fn a_state_with_rows_is_renderable_input() {
        let state = SqlPanelState::new(SqlPanelKind::Resources, "1 张表 · 0 个 CTE")
            .row("表", "shop.orders")
            .with_detail("flowchart LR\n  a --> b");
        assert_eq!(state.rows.len(), 1);
        assert!(state.detail.is_some());
        assert!(state.problem.is_none());
    }
}
