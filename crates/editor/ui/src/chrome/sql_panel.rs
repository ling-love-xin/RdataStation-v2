// 责任: SQL 分析面板的**纯渲染**——把一份 `SqlPanelState` 快照摆成只读两列表 / 血缘图 + 可选 mermaid 源码。
//
// 边界：
//   - 不算数据（`editor-services` 的 `sql::resources` / `sql::lineage` 算）；
//   - 不开窗口/对话框（宿主 `app` 调 `window.open_dialog`，内容闭包里调本函数）；
//   - 因此本函数只吃 `&SqlPanelState + &App`（主题取色），不需要实体、不碰窗口——可直接单测。
//   - 有图（`state.graph`）时**图取代清单**：两种形态是同一份信息的详略两档，不给用户同时看两份。
//
// 用 `description_list::DescriptionList` 而不是手搓两列：只读键值列表在 gpui-kit 有原生件，
// 手搓会分叉行高 / 边框 / 标签宽度三套口径（项目"能用原生就用原生"的第一铁律）。

use editor_model::sql_panel::{SqlPanelKind, SqlPanelState};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::description_list::DescriptionList;
use gpui_kit::component::separator::Separator;
use gpui_kit::*;

use super::{sql_lineage_graph, sql_plan_tree};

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

    if let Some(graph) = &state.graph {
        // 坐标纯函数算、原生 GPUI 画（不引 webview / JS）
        let metrics = sql_lineage_graph::Metrics::for_theme(cx);
        let layout = sql_lineage_graph::layout(graph, &metrics);
        content = content.child(sql_lineage_graph::render(graph, &layout, cx));
    } else if let Some(plan) = state.plan.as_ref().filter(|plan| !plan.is_empty()) {
        // 计划是 DAG：对话框宽度里缩进比连线好读，要图就复制页脚那颗按钮给的 mermaid
        content = content.child(sql_plan_tree::render(plan, cx));
    } else if !state.rows.is_empty() {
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

    // 口径说明（上游 CTE 丢失、`SELECT *` 不展开、节点太多不画图…）：必须原样显示，
    // 不许静默补齐——用户看到的是"这份结果覆盖到哪"
    if let Some(lineage) = &state.lineage {
        for note in &lineage.notes {
            content = content.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(note.clone())),
            );
        }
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

    if let Some(note) = footnote(state.kind) {
        content = content.child(
            div()
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(note)),
        );
    }

    content.into_any_element()
}

/// 口径提示：把「这份结果是怎么算出来的」写在界面上，而不是留给文档
///
/// 血缘最常被问的一句是「要不要先连库」——答案是纯表达式列不用，穿透到基表列才要
/// 会话目录；界面上不写这句，用户只能靠猜。
fn footnote(kind: SqlPanelKind) -> Option<&'static str> {
    match kind {
        SqlPanelKind::Lineage => Some("静态分析 · 纯表达式列无需目录；穿透基表列需要会话目录"),
        // 资源清单就是语句里写到的那些名字，没有需要交代的前提
        SqlPanelKind::Resources => None,
        // 最容易被当成"数据库的真实计划"的一档：必须当场说清它是什么
        SqlPanelKind::Explain => {
            Some("静态分析 · 这是本地逻辑算子图，不是源库 EXPLAIN；要数据库自己的计划请用「执行计划」")
        }
    }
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

    /// 血缘必须交代「要不要连库」，资源清单不该背这条口径
    #[test]
    fn only_the_lineage_panel_carries_the_static_analysis_footnote() {
        assert!(super::footnote(SqlPanelKind::Lineage).is_some());
        assert!(super::footnote(SqlPanelKind::Resources).is_none());
    }

    /// 解释计划最容易被误读成源库计划，脚注必须点明
    #[test]
    fn the_plan_footnote_says_it_is_not_a_source_explain() {
        let note = super::footnote(SqlPanelKind::Explain).expect("计划面板要有脚注");
        assert!(note.contains("不是源库"), "口径要写在界面上：{note}");
    }
}
