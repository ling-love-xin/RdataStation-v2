// 责任: 工具栏自定义面板的策略层——把 `ToolbarLayout` 投影成「组头 / 成员 / 竖线分隔符」三类行，
// 并定义面板上能发出的操作（`ToolbarOp`）。本层只回答"面板上有哪些行、这一下改布局的哪一位"，
// 不碰组件、不挂事件、不读写存储。
//
// 边界：行序与组界一律来自 `model::toolbar::ToolbarLayout::groups()`（工具栏渲染与面板共用同一份
// 投影，面板上看到的顺序就是工具栏上的顺序）；能不能移、可不可隐藏也回落到模型判定
// （`fixed_visible` / `move_item` / `move_group` 的返回值），本层不另立规则。
//
// 不拆理由: 行投影（上半段）与面板渲染（下半段）必须共用同一份 `Row` / `ToolbarOp`——拆成两处，
// 行的语义与挂事件的规则就要各写一遍、各自漂移；两者合计 500 余行，未到需要再分的量级。

use editor_model::toolbar::{MoveDir, ToolbarItemId, ToolbarLayout};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use crate::panel::EditorView;

/// 面板里的一行
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// 组头行：组名 + 折叠开关 + 整组上/下移
    GroupHead {
        head: ToolbarItemId,
        collapsed: bool,
        /// 本组能不能折叠（只有可见成员里含执行族时才有 ▾ 可收；否则不摆开关）
        foldable: bool,
        can_move_left: bool,
        can_move_right: bool,
    },
    /// 成员行：标签 + 可见开关 + 单项上/下移（边缘由 `move_item` 自己回 `false`）
    Item {
        id: ToolbarItemId,
        visible: bool,
        /// 不可隐藏（执行主按钮）：开关置灰
        fixed: bool,
    },
    /// 竖线分隔符行：┃ + 左/右移 + 删除
    Separator {
        /// 槽位下标（`move_separator` / `remove_separator` 的入参）
        slot: usize,
        /// 第几条分隔符（ElementId 的稳定键；槽位下标会随移动变化，不能当 id）
        index: usize,
    },
}

/// 面板发出的一次布局改动
///
/// 渲染侧只按行挂这个枚举（事件回调统一回 `EditorView::apply_toolbar_op`），
/// 语义集中在模型里：加一项操作 = 加一个变体，不改布局自身的规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarOp {
    /// 切换某项可见性
    SetVisible { id: ToolbarItemId, on: bool },
    /// 单项移动（可跨组）
    MoveItem { id: ToolbarItemId, dir: MoveDir },
    /// 整组移动（与相邻组换位）
    MoveGroup { head: ToolbarItemId, dir: MoveDir },
    /// 切换某组折叠
    ToggleCollapsed { head: ToolbarItemId },
    /// 在左区末尾补一条竖线分隔符（随后由 `MoveSeparator` 移到想切的位置）
    InsertSeparator,
    /// 移动某条分隔符
    MoveSeparator { slot: usize, dir: MoveDir },
    /// 删除某条分隔符
    RemoveSeparator { slot: usize },
    /// 回到默认布局
    Reset,
}

/// 一次渲染用的面板行序列
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomizeModel {
    rows: Vec<Row>,
}

impl CustomizeModel {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// 组头行个数（测试与"有几段"的断言用）
    pub fn group_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| matches!(row, Row::GroupHead { .. }))
            .count()
    }
}

/// 从布局算出面板的全部行
///
/// 组尾分隔符紧跟在本组成员行之后（与工具栏上的位置一致）；组投影会吞掉前导 / 连续分隔符，
/// 那些「没有归属组」的分隔符补在末尾——否则用户加了分隔符却在面板上找不到、删不掉。
pub fn build(layout: &ToolbarLayout) -> CustomizeModel {
    let groups = layout.groups();
    let separators = layout.separator_positions();
    let mut rows: Vec<Row> = Vec::new();
    let mut used = 0usize;

    for (index, group) in groups.iter().enumerate() {
        rows.push(Row::GroupHead {
            head: group.head,
            collapsed: layout.is_collapsed(group.head),
            foldable: crate::chrome::toolbar::group_foldable(group, layout),
            can_move_left: index > 0,
            can_move_right: index + 1 < groups.len(),
        });
        for id in &group.items {
            rows.push(Row::Item {
                id: *id,
                visible: layout.is_visible(*id),
                fixed: id.fixed_visible(),
            });
        }
        if group.tail_separator
            && let Some(slot) = separators.get(used).copied() {
                rows.push(Row::Separator { slot, index: used });
                used += 1;
            }
    }

    // 没有归属组的分隔符（前导 / 连续 / 末尾新增）：仍然给行，保证可移可删
    while used < separators.len() {
        rows.push(Row::Separator {
            slot: separators[used],
            index: used,
        });
        used += 1;
    }

    CustomizeModel { rows }
}

/// 自定义工具栏入口 + 弹出面板（`···` 按钮 → 面板：组头 / 成员 / 竖线分隔符三段）
///
/// 用 `Popover` 不用 `DropdownMenu`：菜单实体是缓存的，切换可见性后内容会陈旧；
/// `Popover::content` 的闭包每帧重建，能实时反映布局（旧库同口径）。面板里的控件全部走
/// 组件库现成的 `Switch` / `Button` / `Separator`（禁手搓）：开关自带键盘与 a11y，
/// 移动按钮自带 hover 与 disabled 态。
pub fn render(entity: Entity<EditorView>) -> AnyElement {
    let width = rems(crate::chrome::TOOLBAR_CUSTOMIZE_WIDTH);
    let max_height = rems(crate::chrome::TOOLBAR_CUSTOMIZE_MAX_HEIGHT);
    Popover::new("editor-toolbar-customize-popover")
        // 最右的按钮：面板向右下展开，避免被窗口右缘截断
        .trigger(
            Button::new("editor-toolbar-customize")
                .ghost()
                .small()
                .icon(IconName::Ellipsis)
                .tooltip("自定义工具栏")
                .debug_selector(|| "editor-toolbar-customize".to_string()),
        )
        .content(move |_state, _window, cx| {
            let muted = cx.theme().colors.muted_foreground;
            let model = build(entity.read(cx).toolbar_layout());
            let mut body = div()
                .id("editor-toolbar-customize-panel")
                .test_support()
                .v_flex()
                .gap_1()
                .p_2()
                .w(width)
                .max_h(max_height)
                .overflow_y_scrollbar()
                .child(div().px_1().text_xs().text_color(muted).child("自定义工具栏"))
                .child(Separator::horizontal());
            for row_model in model.rows() {
                body = body.child(row(row_model, &entity, muted));
            }
            body.child(Separator::horizontal()).child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .child({
                        let entity = entity.clone();
                        Button::new("editor-toolbar-customize-add-sep")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .label("添加竖线分隔符")
                            .on_click(move |_, _, cx| {
                                entity.update(cx, |view, cx| {
                                    view.apply_toolbar_op(ToolbarOp::InsertSeparator, cx);
                                });
                            })
                    })
                    .child({
                        let entity = entity.clone();
                        Button::new("editor-toolbar-customize-reset")
                            .ghost()
                            .small()
                            .icon(IconName::RotateCcw)
                            .label("重置默认")
                            .on_click(move |_, _, cx| {
                                entity.update(cx, |view, cx| {
                                    view.apply_toolbar_op(ToolbarOp::Reset, cx);
                                });
                            })
                    }),
            )
        })
        .into_any_element()
}

/// 面板里的「图标功能」列（旧栈 `item_icon_row` 同形：宽 4 / 居中 / muted）
fn icon_cell(icon: Option<IconName>, muted: Hsla) -> AnyElement {
    match icon {
        Some(icon) => div()
            .w_4()
            .h_flex()
            .items_center()
            .justify_center()
            .text_color(muted)
            .child(icon)
            .into_any_element(),
        None => div().w_4().into_any_element(),
    }
}

/// 面板里的一行（组头 / 成员 / 竖线分隔符）；点击一律回 [`EditorView::apply_toolbar_op`]
fn row(row: &Row, entity: &Entity<EditorView>, muted: Hsla) -> AnyElement {
    match row {
        Row::GroupHead {
            head,
            collapsed,
            foldable,
            can_move_left,
            can_move_right,
        } => {
            let head = *head;
            let toggle = ToolbarOp::ToggleCollapsed { head };
            let mut row = div()
                .id(SharedString::from(format!(
                    "editor-toolbar-customize-group-{head:?}"
                )))
                .test_support()
                .h_flex()
                .items_center()
                .gap_1()
                .child(icon_cell(
                    crate::chrome::toolbar::icon_of_item(head),
                    muted,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_xs()
                        .text_color(muted)
                        .child(head.label()),
                );
            // 折叠开关只给"真能折出 ▾ 成员"的组：其余组折了也只剩组首一件、菜单空空，
            // 摆一个按了没反应的开关比不摆更糟
            if *foldable {
                row = row.child(
                    Switch::new(SharedString::from(format!("toolbar-fold-{head:?}")))
                        .checked(*collapsed)
                        .label("折叠")
                        .on_click({
                            let entity = entity.clone();
                            move |_, _, cx| {
                                entity.update(cx, |view, cx| {
                                    view.apply_toolbar_op(toggle, cx);
                                });
                            }
                        }),
                );
            }
            row.child(move_button(
                entity.clone(),
                format!("toolbar-group-up-{head:?}"),
                IconName::ChevronUp,
                *can_move_left,
                ToolbarOp::MoveGroup {
                    head,
                    dir: MoveDir::Left,
                },
            ))
            .child(move_button(
                entity.clone(),
                format!("toolbar-group-down-{head:?}"),
                IconName::ChevronDown,
                *can_move_right,
                ToolbarOp::MoveGroup {
                    head,
                    dir: MoveDir::Right,
                },
            ))
            .into_any_element()
        }
        Row::Item { id, visible, fixed } => {
            let id = *id;
            div()
                .id(SharedString::from(format!(
                    "editor-toolbar-customize-item-{id:?}"
                )))
                .test_support()
                .h_flex()
                .items_center()
                .gap_1()
                .pl_3()
                .child(icon_cell(crate::chrome::toolbar::icon_of_item(id), muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_xs()
                        .child(id.label()),
                )
                .child(
                    Switch::new(SharedString::from(format!("toolbar-vis-{id:?}")))
                        .checked(*visible)
                        .disabled(*fixed)
                        .on_click({
                            let entity = entity.clone();
                            move |on, _, cx| {
                                entity.update(cx, |view, cx| {
                                    view.apply_toolbar_op(
                                        ToolbarOp::SetVisible { id, on: *on },
                                        cx,
                                    );
                                });
                            }
                        }),
                )
                .child(move_button(
                    entity.clone(),
                    format!("toolbar-item-up-{id:?}"),
                    IconName::ChevronUp,
                    true,
                    ToolbarOp::MoveItem {
                        id,
                        dir: MoveDir::Left,
                    },
                ))
                .child(move_button(
                    entity.clone(),
                    format!("toolbar-item-down-{id:?}"),
                    IconName::ChevronDown,
                    true,
                    ToolbarOp::MoveItem {
                        id,
                        dir: MoveDir::Right,
                    },
                ))
                .into_any_element()
        }
        Row::Separator { slot, index } => {
            let slot = *slot;
            let index = *index;
            div()
                .id(SharedString::from(format!(
                    "editor-toolbar-customize-sep-{index}"
                )))
                .test_support()
                .h_flex()
                .items_center()
                .gap_1()
                .pl_3()
                .child(Separator::vertical())
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(muted)
                        .child("竖线分隔符"),
                )
                .child(move_button(
                    entity.clone(),
                    format!("toolbar-sep-up-{index}"),
                    IconName::ChevronUp,
                    true,
                    ToolbarOp::MoveSeparator {
                        slot,
                        dir: MoveDir::Left,
                    },
                ))
                .child(move_button(
                    entity.clone(),
                    format!("toolbar-sep-down-{index}"),
                    IconName::ChevronDown,
                    true,
                    ToolbarOp::MoveSeparator {
                        slot,
                        dir: MoveDir::Right,
                    },
                ))
                .child({
                    let entity = entity.clone();
                    Button::new(SharedString::from(format!("toolbar-sep-remove-{index}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::X)
                        .on_click(move |_, _, cx| {
                            entity.update(cx, |view, cx| {
                                view.apply_toolbar_op(ToolbarOp::RemoveSeparator { slot }, cx);
                            });
                        })
                })
                .into_any_element()
        }
    }
}

/// 面板里的「上移 / 下移」图标按钮（禁手搓可点 div：disabled 与键盘都靠组件）
fn move_button(
    entity: Entity<EditorView>,
    id: String,
    icon: IconName,
    enabled: bool,
    op: ToolbarOp,
) -> Button {
    Button::new(SharedString::from(id))
        .ghost()
        .xsmall()
        .icon(icon)
        .disabled(!enabled)
        .on_click(move |_, _, cx| {
            entity.update(cx, |view, cx| {
                view.apply_toolbar_op(op, cx);
            });
        })
}

#[cfg(test)]
mod tests {
    use editor_model::toolbar::{MoveDir, ToolbarItemId, ToolbarLayout};

    // 不用 `use super::*`：本文件 glob 导入了 `gpui_kit::*`，其中 `test` 是 gpui 的
    // 属性宏（`#[gpui::test]` 的短名），会把 `#[test]` 解析成它、展开到递归上限。
    use super::{build, Row};

    #[test]
    fn default_layout_projects_every_catalog_item_into_rows() {
        let layout = ToolbarLayout::default_layout();
        let model = build(&layout);
        assert_eq!(model.group_count(), 9, "默认布局九段");
        // 9 组头 + 24 成员（目录 24 项，含书签 / 函数手册 / 文件 / 语言服务）+ 8 分隔符
        assert_eq!(model.rows().len(), 9 + 24 + 8);
        // 每一位目录项都必须在面板里有行：有行才能排、才能藏
        let items = model
            .rows()
            .iter()
            .filter(|row| matches!(row, Row::Item { .. }))
            .count();
        assert_eq!(items, ToolbarItemId::ALL.len(), "目录项一个不漏地进面板");
        let heads: Vec<ToolbarItemId> = model
            .rows()
            .iter()
            .filter_map(|row| match row {
                Row::GroupHead { head, .. } => Some(*head),
                _ => None,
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
            if let Row::Item { visible, fixed: f, .. } = row {
                if !visible {
                    hidden += 1;
                }
                if *f {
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
    fn folded_heads_report_collapsed_and_edges_disable_group_moves() {
        let mut layout = ToolbarLayout::default_layout();
        assert!(layout.toggle_collapsed(ToolbarItemId::ExecRun));
        let model = build(&layout);
        let heads: Vec<(ToolbarItemId, bool, bool, bool, bool)> = model
            .rows()
            .iter()
            .filter_map(|row| match row {
                Row::GroupHead {
                    head,
                    collapsed,
                    foldable,
                    can_move_left,
                    can_move_right,
                } => Some((*head, *collapsed, *foldable, *can_move_left, *can_move_right)),
                _ => None,
            })
            .collect();
        assert!(heads[1].1, "执行组刚折叠上（组序第二，书签组在前）");
        assert!(heads[1].2, "执行组能折（▾ 菜单收得出执行族）");
        assert!(!heads[0].2, "书签组不能折（菜单里收不出成员，不摆开关）");
        assert!(!heads[0].3, "首组不能再左移");
        assert!(heads[0].4);
        assert!(heads[8].3);
        assert!(!heads[8].4, "末组不能再右移");
    }

    #[test]
    fn a_separator_without_a_group_still_gets_a_row() {
        let mut layout = ToolbarLayout::default_layout();
        layout.insert_separator();
        let model = build(&layout);
        let separators = model
            .rows()
            .iter()
            .filter(|row| matches!(row, Row::Separator { .. }))
            .count();
        let expected = ToolbarLayout::default_separator_count() + 1;
        assert_eq!(separators, expected, "末尾新增的分隔符也要有行（否则删不掉）");
        match model.rows().last() {
            Some(Row::Separator { slot, index }) => {
                assert_eq!(*index, expected - 1);
                assert!(layout.separator_positions().contains(slot));
            }
            other => panic!("末行应是新增的分隔符，实际 {other:?}"),
        }
    }

    #[test]
    fn group_rows_follow_the_layout_after_a_kind_of_move() {
        let mut layout = ToolbarLayout::default_layout();
        assert!(layout.move_group(ToolbarItemId::TxAutoCommit, MoveDir::Left));
        let model = build(&layout);
        let heads: Vec<ToolbarItemId> = model
            .rows()
            .iter()
            .filter_map(|row| match row {
                Row::GroupHead { head, .. } => Some(*head),
                _ => None,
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
}
