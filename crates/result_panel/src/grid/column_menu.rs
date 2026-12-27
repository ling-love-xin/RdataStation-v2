//! 列头菜单（`grid/` 第十块，2026-11-26）：分组计划 + 动作接线 + 菜单构造
//!
//! 真值有**两条**列头菜单入口，形态不同：
//!
//! | 入口 | 真值 | 形态 |
//! | --- | --- | --- |
//! | 列头右端 `drop_down` 图标点击 | `SpreadsheetPresentation.handleColumnIconClick:1585-1591` → `ResultSetViewer.showColumnMenu:2988-2999` | **平铺**：排序三项 + `fillFiltersMenu` 整组 |
//! | 列头右键 | `SpreadsheetPresentation.fillContextMenu:1088-1110`（`COLUMN_HEADER`）→ `ResultSetViewer.fillContextMenu:3151-3300` | **分组**：`复制列名` 顶层 + `筛选▸` + `排序▸` + `导航▸` + `编辑▸` + `面板▸` + `呈现格式▸` + `布局▸` … |
//!
//! 本仓：
//! - 右键用 [`column_menu_plan`] 的**分组**形态（本仓没有导航 / 编辑 / 导出的列级能力；
//!   `面板▸` 与数据格右键共用同一份 `PanelsMenuBuilder`，列头落点按真值位置摆在「排序」之后）；
//! - 下拉三角仍是**平铺**（`menu::column_menu_items`），与真值 `showColumnMenu` 同构。
//!
//! 两条入口共用 [`ColumnMenuHooks`] 与 [`apply_item`]：动作分派只有一份，形状差异只在
//! 分组与否。

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::table::TableState;
use gpui_kit::{ClipboardItem, Context, Entity, Window};

use super::delegate::{
    ColumnFilterHook, ColumnStatsHook, InsightColumnHook, ResultGridDelegate, SortDownHook,
};
use super::menu::{
    ContextAction, ContextMenuItem, ContextTarget, column_copy_items, column_filter_value_items,
    column_layout_items, column_sort_items, filters_menu_items,
};
use crate::ports::{ResultActionQueue, ResultRequest};

/// 列头右键菜单的一组（组名 + 子菜单项）
#[derive(Clone)]
pub(crate) struct ColumnMenuGroup {
    /// 子菜单标题（真值里是 `筛选` / `排序` / `面板` / `呈现格式` …，本仓只有前三档白话名）
    pub label: &'static str,
    /// 子菜单图标（真值每个子菜单都带：`UIIcon.FILTER` / `UIIcon.SORT`；本仓的「列操作」是
    /// 增强项、真值无对应图标，给 `None`）
    pub icon: Option<IconName>,
    pub items: Vec<ContextMenuItem>,
}

/// 列头右键的完整计划：顶层项 + 分组子菜单
#[derive(Clone)]
pub(crate) struct ColumnMenuPlan {
    /// 顶层项（真值 `COLUMN_HEADER` 落点唯一多出来的一项 = `复制列名`）
    pub leading: Vec<ContextMenuItem>,
    /// 分组子菜单（按显示顺序）
    pub groups: Vec<ColumnMenuGroup>,
    /// `面板▸` 在 `groups` 里的插入位置（真值 `fillContextMenu:3224-3234` 排在「编辑」之后、
    /// 「呈现格式」之前；本仓没有导航 / 编辑组，因此落在「排序」之后 = 2）
    pub panels_at: usize,
}

/// 列头右键的菜单计划（纯函数，可单测）
///
/// 组序对齐真值 `fillContextMenu:3166-3271`：`筛选` → `排序` →（本仓增强的 `列操作`）。
/// 真值的 `导航` / `编辑` / `面板` / `呈现格式` / `布局` / `导出 / 打开方式` 本仓没有对应
/// 能力，不摆空壳子菜单（摆了就是假控件）。
pub(crate) fn column_menu_plan(target: &ContextTarget) -> ColumnMenuPlan {
    // 「筛选」组：列级值筛选（本仓）在前，真值 `fillFiltersMenu` 整组在后——
    // 值列表是「按不同值筛选」的直接入口，比「保存 / 重置筛选设置」更常用。
    let mut filters = column_filter_value_items(target);
    filters.extend(filters_menu_items());
    // 「列操作」组：复制此列 + 冻结 / 隐藏 / 统计 / 显示全部 / 洞察（本仓增强）
    let mut layout: Vec<ContextMenuItem> = column_copy_items(target)
        .into_iter()
        .filter(|item| !matches!(item.action, ContextAction::CopyColumnName))
        .collect();
    layout.extend(column_layout_items(target));
    ColumnMenuPlan {
        // 真值的面板段排在「编辑」之后、「呈现格式」之前（`fillContextMenu:3217-3234`）；
        // 本仓组序是 筛选 / 排序 / 列操作，故面板落在「排序」之后。
        panels_at: 2,
        leading: column_copy_items(target)
            .into_iter()
            .filter(|item| matches!(item.action, ContextAction::CopyColumnName))
            .collect(),
        groups: vec![
            ColumnMenuGroup {
                label: "筛选",
                icon: Some(IconName::Funnel),
                items: filters,
            },
            ColumnMenuGroup {
                label: "排序",
                icon: Some(IconName::SortAscending),
                items: column_sort_items(target),
            },
            ColumnMenuGroup {
                label: "列操作",
                icon: None,
                items: layout,
            },
        ],
    }
}

/// 列头菜单动作需要的全部句柄与预计算文本（`Clone`：菜单构造闭包是 `Fn`，可能被调多次）
#[derive(Clone)]
pub(crate) struct ColumnMenuHooks {
    pub table: Entity<TableState<ResultGridDelegate>>,
    /// 列布局落盘（冻结 / 隐藏改完交回宿主存会话）
    pub layout_queue: Option<ResultActionQueue>,
    /// 筛选设置段（保存 / 重置 / 全清 / 编辑设置）
    pub filter_queue: Option<ResultActionQueue>,
    pub sort_down: Option<SortDownHook>,
    pub column_stats: Option<ColumnStatsHook>,
    pub insight_column: Option<InsightColumnHook>,
    pub column_filter: Option<ColumnFilterHook>,
    /// 列名（复制列名 / 统计标题 / 无障碍标签用）
    pub column_name: String,
    /// 当前列的数据列下标；Ctrl/Cmd 多选存在时用于决定复制范围。
    pub column_index: usize,
    /// `面板▸` 的构造器（与数据格右键同一份 `PanelsMenuBuilder`）；`None` = 面板没接线，
    /// 对应真值 `FEATURE_PANELS` 未开 → 不摆空壳子菜单（`ResultSetViewer.java:3225`）
    pub panels: Option<crate::grid::PanelsMenuBuilder>,
}

/// 把一个菜单项挂到 `menu` 上（唯一的动作分派处；下拉三角与右键子菜单共用）
///
/// 没接钩子的动作**不摆**（真值里对应命令在宿主没注册时也不会出现），
/// 值 / 行相关的动作（预览 / 按值筛选 / 复制值 / 复制整行）只属于数据格右键——
/// 列头落点落进 `_` 分支，不渲染。
pub(crate) fn apply_item(
    mut menu: PopupMenu,
    item: ContextMenuItem,
    hooks: &ColumnMenuHooks,
) -> PopupMenu {
    let label = item.label;
    match item.action {
        ContextAction::SortDown { column, descending } => {
            if let Some(hook) = hooks.sort_down.clone() {
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .on_click(move |_, _window, app| hook(&column, descending, app)),
                );
            }
        }
        ContextAction::CopyColumnName => {
            // 【DBeaver 对齐】列头「复制列名」：DBeaver 侧走 `getQuotedIdentifier`（按方言加引号，
            // `ResultSetHandlerMain.java:367-371`），本仓网格不持有方言（结果可能来自联邦 / 计算列），
            // 复制**裸名**；需要引号时由用户自己加。Ctrl/Cmd 已多选列头时，右键任一中选列复制整组。
            let table = hooks.table.clone();
            let queue = hooks.layout_queue.clone();
            let fallback = hooks.column_name.clone();
            let column_index = hooks.column_index;
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                let names = table
                    .read(app)
                    .delegate()
                    .copy_column_names_for(Some(column_index));
                if names.len() > 1 {
                    if let Some(queue) = &queue {
                        queue.request(ResultRequest::CopyColumnNames { names }, app);
                        return;
                    }
                }
                let text = if names.is_empty() {
                    fallback.clone()
                } else {
                    names.join("\n")
                };
                app.write_to_clipboard(ClipboardItem::new_string(text));
            }));
        }
        ContextAction::CopyColumn(column) => {
            // 【性能 #25】整列文本 O(行数)：只能在点击时算，不能进 `render_th`
            // —— 每帧每列算一遍 = 全表单元格数 × 每帧，100k×8 时单帧 260 ms 全部来自这里。
            let table = hooks.table.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                let text = table.read(app).delegate().column_text(column);
                app.write_to_clipboard(ClipboardItem::new_string(text));
            }));
        }
        ContextAction::ToggleFreeze(column) => {
            // 冻结是**表格自己的事**（改 `Column.fixed`）：点击在独立事件里，可安全更新它
            let table = hooks.table.clone();
            let queue = hooks.layout_queue.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                table.update(app, |state, cx| {
                    state.delegate_mut().toggle_freeze(column);
                    state.refresh(cx);
                });
                if let Some(queue) = &queue {
                    queue.request(ResultRequest::ColumnLayoutChanged, app);
                }
            }));
        }
        ContextAction::PinColumnLeft(column) | ContextAction::PinColumnRight(column) => {
            let right = matches!(item.action, ContextAction::PinColumnRight(_));
            let table = hooks.table.clone();
            let queue = hooks.layout_queue.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                table.update(app, |state, cx| {
                    state.delegate_mut().pin_column_to_edge(column, right);
                    state.refresh(cx);
                });
                if let Some(queue) = &queue {
                    queue.request(ResultRequest::ColumnLayoutChanged, app);
                }
            }));
        }
        ContextAction::UnfreezeRightColumns => {
            let table = hooks.table.clone();
            let queue = hooks.layout_queue.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                table.update(app, |state, cx| {
                    state.delegate_mut().unfreeze_right_columns();
                    state.refresh(cx);
                });
                if let Some(queue) = &queue {
                    queue.request(ResultRequest::ColumnLayoutChanged, app);
                }
            }));
        }
        hide_action @ (ContextAction::HideColumn(column)
        | ContextAction::HideColumnsLeftThrough(column)
        | ContextAction::HideColumnsRightThrough(column)) => {
            let edge = match hide_action {
                ContextAction::HideColumn(_) => None,
                ContextAction::HideColumnsLeftThrough(_) => Some(true),
                ContextAction::HideColumnsRightThrough(_) => Some(false),
                _ => None,
            };
            let table = hooks.table.clone();
            let queue = hooks.layout_queue.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                table.update(app, |state, cx| match edge {
                    None => {
                        state.delegate_mut().hide_column(column);
                        state.refresh(cx);
                    }
                    Some(from_left) => {
                        if state.delegate_mut().hide_columns_to_edge(column, from_left) {
                            state.refresh(cx);
                        }
                    }
                });
                if let Some(queue) = &queue {
                    queue.request(ResultRequest::ColumnLayoutChanged, app);
                }
            }));
        }
        ContextAction::ShowAllColumns => {
            let table = hooks.table.clone();
            let queue = hooks.layout_queue.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                table.update(app, |state, cx| {
                    state.delegate_mut().show_all_columns();
                    state.refresh(cx);
                });
                if let Some(queue) = &queue {
                    queue.request(ResultRequest::ColumnLayoutChanged, app);
                }
            }));
        }
        ContextAction::ColumnStats { column } => {
            // 统计是**网格自己算**（纯遍历），弹层由宿主开。
            // 【性能 #25】同 `CopyColumn`：整列统计是 O(行数)，必须留给点击时算。
            if let Some(hook) = hooks.column_stats.clone() {
                let name = hooks.column_name.clone();
                let table = hooks.table.clone();
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                    let stats = table.read(app).delegate().column_stats_matrix(column);
                    let text = super::stats_lines(&stats).join("\n");
                    hook(name.clone(), text, app)
                }));
            }
        }
        ContextAction::InsightColumn { column } => {
            if let Some(hook) = hooks.insight_column.clone() {
                menu = menu.item(
                    PopupMenuItem::new(label).on_click(move |_, _window, app| hook(&column, app)),
                );
            }
        }
        ContextAction::FilterColumnValue { column, value } => {
            if let Some(hook) = hooks.column_filter.clone() {
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .on_click(move |_, _window, app| hook(column, &value, app)),
                );
            }
        }
        ContextAction::ClearColumnFilter { column } => {
            // 清除走同一钩子：值传空串（面板端约定「空 = 清除」）
            if let Some(hook) = hooks.column_filter.clone() {
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .on_click(move |_, _window, app| hook(column, "", app)),
                );
            }
        }
        ContextAction::ClearSort => {
            let table = hooks.table.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                // 【K6】取消排序 = 回原句重跑（本地回原顺序是假象：本地顺序不是源库顺序）
                table.update(app, |state, cx| {
                    state.delegate().request_sort(None, cx);
                    cx.notify();
                });
            }));
        }
        ContextAction::OpenFind => {
            if let Some(queue) = hooks.filter_queue.clone() {
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                    queue.request(ResultRequest::OpenFind, app);
                }));
            }
        }
        // 【DBeaver 对齐】`fillFiltersMenu` 尾部四项（`ResultSetViewer.java:3926-3932`）
        ContextAction::SaveFilterSetting => {
            if let Some(queue) = hooks.filter_queue.clone() {
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                    queue.request(ResultRequest::SaveFilterSetting, app);
                }));
            }
        }
        ContextAction::ResetFilterSetting => {
            if let Some(queue) = hooks.filter_queue.clone() {
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                    queue.request(ResultRequest::ResetFilterSetting, app);
                }));
            }
        }
        ContextAction::ClearAllFilters => {
            if let Some(queue) = hooks.filter_queue.clone() {
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                    queue.request(ResultRequest::ClearFilterAndOrdering, app);
                }));
            }
        }
        ContextAction::OpenFilterSettings => {
            if let Some(queue) = hooks.filter_queue.clone() {
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                    queue.request(ResultRequest::OpenFilterSettings, app);
                }));
            }
        }
        _ => {
            // 值与行相关的动作只属于数据格右键；列头落点不渲染它们
        }
    }
    menu
}

/// 按计划铺一份**分组**菜单（列头右键用）
///
/// 子菜单用 `PopupMenu::submenu_with_icon`（vendor `popup_menu.rs:725-745`，
/// 内部 `PopupMenu::build` + 父子层级绑定）。空组直接跳过——摆一个空子菜单等于假控件。
pub(crate) fn build_plan_menu(
    mut menu: PopupMenu,
    plan: ColumnMenuPlan,
    hooks: &ColumnMenuHooks,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    for item in plan.leading {
        menu = apply_item(menu, item, hooks);
    }
    // `面板▸`：真值 `fillContextMenu:3224-3234` 在「编辑」段之后、「呈现格式」之前摆
    // （`FEATURE_PANELS` 门控）；本仓没有导航 / 编辑组，故按 `plan.panels_at` 落在「排序」之后。
    let panels_at = plan.panels_at;
    let mut panels_placed = false;
    for (idx, group) in plan.groups.into_iter().enumerate() {
        if idx == panels_at {
            menu = append_panels(menu, hooks, window, cx);
            panels_placed = true;
        }
        if group.items.is_empty() {
            continue;
        }
        let hooks = hooks.clone();
        let items = group.items;
        let icon = group.icon.map(Icon::new);
        menu = menu.submenu_with_icon(
            icon,
            group.label,
            window,
            cx,
            move |mut sub, _window, _cx| {
                for item in items.clone() {
                    sub = apply_item(sub, item, &hooks);
                }
                sub
            },
        );
    }
    if !panels_placed {
        // 组被跳空（或 `panels_at` 落在末位之后）时仍要摆：真值的面板段不挂在任何组里
        menu = append_panels(menu, hooks, window, cx);
    }
    menu
}

/// 把 `面板▸` 子菜单挂到 `menu` 上（与数据格右键共用同一份构造器）
///
/// 真值里 `fillContextMenu:3224-3234` 的装配：`MenuManager(action_panels, UIIcon.PANEL_CUSTOMIZE)`
/// + `fillPanelsMenu()` 的条目；对 `COLUMN_HEADER` / 数据格 / 行号槽三种落点一视同仁（不读 `row`）。
///   本仓 `PanelsMenuBuilder` 由面板注入（页签集合 / 可见性都在 `ResultPanel` 上），`None` 时
///   整个子菜单不摆（= `FEATURE_PANELS` 未开，真值同样不摆）。
fn append_panels(
    menu: PopupMenu,
    hooks: &ColumnMenuHooks,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(builder) = hooks.panels.clone() else {
        return menu;
    };
    // `PopupMenu::build` 造子菜单实体；父菜单由 render 侧的 `parent_menu` 补齐，与
    // `menu::append_panels_submenu` 走同一条路径（vendor `popup_menu.rs:1574-1590`）。
    let submenu = PopupMenu::build(window, cx, move |menu, window, cx| {
        builder(menu, window, cx)
    });
    menu.separator()
        .item(PopupMenuItem::submenu("面板", submenu).icon(IconName::PanelRight))
}

/// 按平铺列表铺一份菜单（列头下拉三角用；真值 `showColumnMenu` 就是平铺）
pub(crate) fn build_flat_menu(
    mut menu: PopupMenu,
    items: &[ContextMenuItem],
    hooks: &ColumnMenuHooks,
) -> PopupMenu {
    for item in items {
        if item.separator_before {
            menu = menu.separator();
        }
        menu = apply_item(menu, item.clone(), hooks);
    }
    menu
}
