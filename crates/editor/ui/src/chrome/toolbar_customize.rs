// 责任: 工具栏自定义面板的策略层——把 `ToolbarLayout` 投影成「组 / 项」两级行，
// 并把面板上发出的一次操作转成 `EditorView::apply_toolbar_op`。本层只回答"面板上有哪些行"，
// 绘制与挂事件在通用组件 `rds-toolbar-ui` 里（编辑器只注入前缀 / 图标 / 落地回调）。
//
// 边界：行序与组界一律来自 `model::toolbar::ToolbarLayout::groups(Side::Primary)`（工具栏渲染与
// 面板共用同一份投影，面板上看到的顺序就是工具栏上的顺序）；能不能移、可不可隐藏也回落到模型
// 判定（`fixed_visible` / `move_item` / `move_node` 的返回值），本层不另立规则。
//
// 不拆理由: 行投影与"页面里那个 `···` 入口长什么样"必须同时看——入口宽高取自 `chrome` 常量，
// 行的字段顺序取自模型；拆成两处，面板前缀就要各写一份（前缀一漂，按 selector 定位的测试会
// 静默失效）。

use editor_model::toolbar::{ToolbarItemId, ToolbarLayout};
use gpui_kit::*;
use toolbar_ui::{CustomizeConfig, customize_button, foldable_when_multiple};

use crate::panel::EditorView;

/// 面板里的一行（通用组件里的 `Row` 按本面板的目录实例化）
pub type Row = toolbar_ui::Row<ToolbarItemId>;

/// 面板发出的一次布局改动（通用组件里的 `ToolbarOp` 按本面板的目录实例化）
///
/// 渲染侧只按行挂这个枚举（事件回调统一回 `EditorView::apply_toolbar_op`），
/// 语义集中在模型里：加一项操作 = 加一个变体，不改布局自身的规则。
pub type ToolbarOp = toolbar_ui::ToolbarOp<ToolbarItemId>;

/// 面板 id 前缀（入口按钮 / 面板 / 各行 / 行内控件的 ElementId 都由它拼出）
///
/// 与统一之前逐字相同：`editor-toolbar-customize`、`…-panel`、`…-item-{id:?}` 等 selector
/// 已被 `tests/panel_toolbar_chrome.rs` 与 `tests/toolbar_panel.rs` 依赖，不得改名。
const ID_PREFIX: &str = "editor-toolbar-customize";

/// 一次渲染用的面板行序列
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomizeModel {
    rows: Vec<Row>,
}

impl CustomizeModel {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// 组行个数（测试与"有几组"的断言用）
    pub fn group_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| matches!(row, Row::Group { .. }))
            .count()
    }
}

/// 从布局算出面板的全部行
///
/// 行序与组界由通用层 [`toolbar_ui::project_rows`] 统一投影（草稿箱面板用同一段代码，
/// 面板上看到的顺序就是工具栏上的顺序）；本函数只补两件编辑器专属的事：单区（副区恒空、
/// 行上不摆换区控件）与「这一组折不折得出成员」。
pub fn build(layout: &ToolbarLayout) -> CustomizeModel {
    CustomizeModel {
        rows: toolbar_ui::project_rows(layout, false, foldable_when_multiple),
    }
}

/// 自定义工具栏入口 + 打开面板
///
/// 组件与样式全在 `rds-toolbar-ui`：这里只给三样东西——现算的行、每项的图标、
/// 一次点击的落地（统一回 [`EditorView::apply_toolbar_op`]，布局改动只走一个入口）。
pub fn render(entity: Entity<EditorView>) -> AnyElement {
    let rows = {
        let entity = entity.clone();
        move |cx: &App| build(entity.read(cx).toolbar_layout()).rows().to_vec()
    };
    let on_op = move |op: ToolbarOp, window: &mut Window, cx: &mut App| {
        entity.update(cx, |view, cx| {
            view.apply_toolbar_op(op, window, cx);
        });
    };
    customize_button(
        CustomizeConfig {
            id_prefix: ID_PREFIX,
            // 入口 selector 与面板前缀历来是同一个名字（测试按它定位 ⋯ 按钮），逐字保留
            entry_selector: ID_PREFIX,
            entry_tooltip: "自定义工具栏",
            entry_icon: None,
            width_rems: crate::chrome::TOOLBAR_CUSTOMIZE_WIDTH,
            max_height_rems: crate::chrome::TOOLBAR_CUSTOMIZE_MAX_HEIGHT,
            // 编辑器工具栏是"全局默认布局"的持有者：其它文档「重置」都回到这份（刀 3）
            save_default_label: Some("设为默认"),
            // 编辑器工具栏按 `render` 三态分支渲染（下拉 / 平铺 / 只显首项），所以摆画法开关
            group_render: true,
        },
        rows,
        crate::chrome::toolbar::icon_of_item,
        on_op,
    )
}

#[cfg(test)]
mod tests {
    use editor_model::toolbar::{NodeRef, Side, Step, ToolbarItemId, ToolbarLayout};

    // 不用 `use super::*`：本文件 glob 导入了 `gpui_kit::*`，其中 `test` 是 gpui 的
    // 属性宏（`#[gpui::test]` 的短名），会把 `#[test]` 解析成它、展开到递归上限。
    use super::{Row, build};

    #[test]
    fn default_layout_projects_every_catalog_item_into_rows() {
        let layout = ToolbarLayout::default_layout();
        let model = build(&layout);
        assert_eq!(model.group_count(), 9, "默认布局九组");
        // 一级行只有 9 个组（成员挂在组里）；成员总数 = 目录 24 项
        assert_eq!(model.rows().len(), 9, "一级行只剩组");
        // 每一位目录项都必须在面板里有行：有行才能排、才能藏
        let items: usize = model
            .rows()
            .iter()
            .map(|row| match row {
                Row::Group { items, .. } => items.len(),
                Row::Item { .. } => 1,
            })
            .sum();
        assert_eq!(items, ToolbarItemId::ALL.len(), "目录项一个不漏地进面板");
        let heads: Vec<ToolbarItemId> = model
            .rows()
            .iter()
            .filter_map(|row| match row {
                Row::Group { head, .. } => Some(*head),
                Row::Item { .. } => None,
            })
            .collect();
        assert_eq!(
            heads,
            vec![
                ToolbarItemId::ToggleBookmark,
                ToolbarItemId::ExecRun,
                ToolbarItemId::Explain,
                ToolbarItemId::TxAutoCommit,
                ToolbarItemId::Save,
                ToolbarItemId::ToggleComment,
                ToolbarItemId::RunScript,
                ToolbarItemId::ExportResult,
                ToolbarItemId::ToggleLsp,
            ]
        );
    }

    #[test]
    fn hidden_items_keep_a_row_and_the_main_button_is_fixed() {
        let layout = ToolbarLayout::default_layout();
        let model = build(&layout);
        let mut hidden = 0;
        let mut fixed = 0;
        for row in model.rows() {
            let Row::Group { items, .. } = row else {
                continue;
            };
            for item in items {
                if !item.visible {
                    hidden += 1;
                }
                if item.fixed {
                    fixed += 1;
                }
            }
        }
        // 默认隐藏三项（执行当前语句 / 执行选区 / 批量执行）
        assert_eq!(hidden, 3);
        // 只有执行主按钮不可隐藏
        assert_eq!(fixed, 1);
    }

    #[test]
    fn collapsed_heads_report_state_and_edges_disable_moves() {
        let mut layout = ToolbarLayout::default_layout();
        let exec = layout.groups(Side::Primary)[1].id;
        assert_eq!(layout.toggle_collapsed(exec), Some(true));
        let model = build(&layout);
        let groups: Vec<(ToolbarItemId, bool, bool, usize, usize)> = model
            .rows()
            .iter()
            .filter_map(|row| match row {
                Row::Group {
                    head,
                    collapsed,
                    foldable,
                    index,
                    count,
                    ..
                } => Some((*head, *collapsed, *foldable, *index, *count)),
                Row::Item { .. } => None,
            })
            .collect();
        assert!(groups[1].1, "执行组刚折叠上（组序第二，书签组在前）");
        assert!(groups[1].2, "执行组可见项 ≥2，能折");
        assert!(groups[0].2, "书签组两件都可见，也能折");
        assert_eq!(groups[0].3, 0, "首组在 0 位");
        assert_eq!(groups[8].3, 8);
        assert_eq!(groups[8].4, 9, "九组");
    }

    #[test]
    fn group_rows_follow_the_layout_after_a_kind_of_move() {
        let mut layout = ToolbarLayout::default_layout();
        let tx = layout.groups(Side::Primary)[3].id;
        assert!(layout.move_node(NodeRef::Group(tx), Step::Prev));
        let model = build(&layout);
        let heads: Vec<ToolbarItemId> = model
            .rows()
            .iter()
            .filter_map(|row| match row {
                Row::Group { head, .. } => Some(*head),
                Row::Item { .. } => None,
            })
            .collect();
        assert_eq!(
            heads,
            vec![
                ToolbarItemId::ToggleBookmark,
                ToolbarItemId::ExecRun,
                ToolbarItemId::TxAutoCommit,
                ToolbarItemId::Explain,
                ToolbarItemId::Save,
                ToolbarItemId::ToggleComment,
                ToolbarItemId::RunScript,
                ToolbarItemId::ExportResult,
                ToolbarItemId::ToggleLsp,
            ],
            "整组移动后，面板行序必须与工具栏一致"
        );
    }

    #[test]
    fn splitting_and_merging_change_the_projected_row_count() {
        let mut layout = ToolbarLayout::default_layout();
        let exec = layout.groups(Side::Primary)[1].id;
        let split = layout
            .split_group_after(exec, ToolbarItemId::ExecSelection)
            .expect("执行选中之后能切");
        assert_eq!(build(&layout).group_count(), 10, "面板多一组");
        assert!(layout.merge_with_next(exec), "切出来的组能并回去");
        assert_eq!(build(&layout).group_count(), 9);
        assert!(layout.group_by_id(split).is_none(), "并掉的组不该残留");
    }
}
