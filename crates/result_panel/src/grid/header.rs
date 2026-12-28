//! 表头渲染域：`TableDelegate::render_th`（截断 + 悬停全文 + 类型小标签 + 筛选图标 +
//! 排序三态图标 + 列头菜单）与表头 tooltip 分块文案。
//! 排序使用 gpui-kit 默认图标；点击仍走源库排序重查，详见 `table_impl::column()`。
//! 焦点列额外画四边框。

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{ButtonVariants as _, DropdownButton};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::table::{ColumnSort, TableState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::column_menu::{ColumnMenuHooks, build_flat_menu, build_plan_menu, column_menu_plan};
use super::delegate::ResultGridDelegate;
use super::menu::{ContextTarget, column_menu_items};
use crate::rowset::RowRef;
use crate::store::ColumnKind;
use crate::ui;
use workbench_shell::model::ColumnAnnotation;
use workbench_shell::result_style::ColumnHeaderExtra;
/// 表头悬停的分块内容：第一行「列名 · 类型」，后续行字段元数据（来源 / 注释 / 可空 / 默认）。
///
/// 返回 `(标题行, 元数据行列表)`。注释缺失 = 空列表（与单行 tooltip 等效）。
/// 多行不拼 `\n` 字符串：tooltip 容器是 `whitespace_normal`，换行会被折叠成空格，
/// 由调用方逐行 `child` 渲染成块。
///
/// 2026-10-30：已接线至 `render_th`（悬停 tooltip）并补测试锁定（`grid/tests.rs`
/// `header_tooltip_lines_build_title_and_meta_blocks`），原【P1】标记移除。
pub(crate) fn header_tooltip_lines(
    name: &str,
    label: Option<&str>,
    annotation: Option<&ColumnAnnotation>,
) -> (String, Vec<String>) {
    let title = match label {
        Some(label) => format!("{name} · {label}"),
        None => name.to_string(),
    };
    let Some(annotation) = annotation else {
        return (title, Vec::new());
    };
    let mut meta = Vec::new();
    // 来源：表达式列两处都是 `None` → 不追加这一行
    match (&annotation.source_table, &annotation.source_column) {
        (Some(table), Some(column)) => meta.push(format!("来源：{table}.{column}")),
        (Some(table), None) => meta.push(format!("来源表：{table}")),
        _ => {}
    }
    if let Some(comment) = annotation.comment.as_deref().filter(|c| !c.is_empty()) {
        meta.push(format!("注释：{comment}"));
    }
    if let Some(data_type) = annotation.data_type.as_deref().filter(|d| !d.is_empty()) {
        meta.push(format!("类型：{data_type}"));
    }
    if let Some(nullable) = annotation.nullable {
        meta.push(if nullable {
            "可空：是".to_string()
        } else {
            "可空：否".to_string()
        });
    }
    if let Some(default_value) = annotation.default_value.as_deref() {
        meta.push(format!("默认：{default_value}"));
    }
    (title, meta)
}

/// 列头附加行的渲染模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HeaderExtraLine {
    /// 调试选择器使用的稳定行类别（`type` / `comment`）。
    pub kind: &'static str,
    /// 实际显示文本；缺失值时为占位符。
    pub text: String,
    /// 是否为“无元数据”占位行。
    pub placeholder: bool,
}

const EMPTY_HEADER_METADATA_PLACEHOLDER: &str = "—";

/// 单列需要渲染的附加信息行。
///
/// `Description` / `DataType` 保持 DBeaver 行为：空值不生成行；`Both` 是自研双行档，
/// 类型和注释位置固定，缺失值用灰色 `—` 占位，避免各列第二行有无造成竖向分隔错位。
pub(crate) fn column_header_extra_lines(
    extra: ColumnHeaderExtra,
    annotation: Option<&ColumnAnnotation>,
) -> Vec<HeaderExtraLine> {
    let clean = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    let type_text = annotation.and_then(|a| clean(a.data_type.as_deref()));
    let comment_text = annotation.and_then(|a| clean(a.comment.as_deref()));

    match extra {
        ColumnHeaderExtra::Nothing => Vec::new(),
        ColumnHeaderExtra::Description => comment_text
            .map(|text| HeaderExtraLine {
                kind: "comment",
                text,
                placeholder: false,
            })
            .into_iter()
            .collect(),
        ColumnHeaderExtra::DataType => type_text
            .map(|text| HeaderExtraLine {
                kind: "type",
                text,
                placeholder: false,
            })
            .into_iter()
            .collect(),
        ColumnHeaderExtra::Both => {
            let type_missing = type_text.is_none();
            let comment_missing = comment_text.is_none();
            vec![
                HeaderExtraLine {
                    kind: "type",
                    text: type_text
                        .unwrap_or_else(|| EMPTY_HEADER_METADATA_PLACEHOLDER.to_string()),
                    placeholder: type_missing,
                },
                HeaderExtraLine {
                    kind: "comment",
                    text: comment_text
                        .unwrap_or_else(|| EMPTY_HEADER_METADATA_PLACEHOLDER.to_string()),
                    placeholder: comment_missing,
                },
            ]
        }
    }
}

/// 单列附加信息的第一行非占位文本；供旧测试和只需单行语义的调用方使用。
#[cfg(test)]
pub(crate) fn column_header_extra_text(
    extra: ColumnHeaderExtra,
    annotation: Option<&ColumnAnnotation>,
) -> Option<String> {
    column_header_extra_lines(extra, annotation)
        .into_iter()
        .find(|line| !line.placeholder)
        .map(|line| line.text)
}
/// 焦点列表头格的四边框（真值 `GridColumnRenderer.java:96-104`，
/// `PAINT_COLUMN_FOCUS_BORDER = true`，四边全画）。
///
/// 用**绝对定位覆盖层**而不是 `.border_t/b/r`：GPUI 的 border 占盒内空间
/// （上下各 1px 会把表头文字顶偏，切到另一列时整条表头抖一下）；真值也是把线画在
/// 格边界上、不挤内容（`gc.drawLine` 直接描在 `bounds` 上）。
///
/// 右边界落在「列宽 − 组件表头右内距 8px」处：组件给表头内容区留了 `offset_pr`
/// （`vendor/gpui-component/src/table/state.rs:2171-2176`；表体档是 `Size::Size`，
/// 落 `table_cell_padding()` 的 Medium 分支 = 左右 8px），这 8px 只有改 vendor 才能消掉
/// （见 `ui::RESULT_FIT_HEADER_CHROME` 的逐项构成）。
fn focus_border_overlay(col_ix: usize, color: Hsla) -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .border_1()
        .border_color(color)
        .debug_selector(move || format!("editor-result-th-focus-{col_ix}"))
}

/// 表头单元格：组件默认只画列名（`div().size_full().child(name)`），这里补三件事——
/// **截断**、**悬停全文**、**列类型小标签**。列名常常比默认列宽（128px）长，截断之后
/// 就没有第二条知道它是什么的路（单元格取值有悬停，表头同样需要）。
///
/// 类型小标签摆在列名**右侧**并且 `flex_none`：先截断的总是列名——反过来的话，
/// 窄列上被省略号吃掉的恰好是“类型”（那正是想看它的时候）。
///
/// 行号槽（`#`）不挂悬停也不挂标签——它不是数据。`debug_selector` 是给用例找这个表头用的
/// （`.id(...)` 不登记坐标）：表头的排序箭头就在它右端，直调 `perform_sort` 验不到那段几何。
///
/// 2026-10-29 目录拆分：由 `TableDelegate::render_th` 薄转发至此（Rust trait impl 不可分块）。
pub(crate) fn render_th(
    delegate: &mut ResultGridDelegate,
    col_ix: usize,
    _window: &mut Window,
    cx: &mut Context<TableState<ResultGridDelegate>>,
) -> impl IntoElement {
    let name = if ResultGridDelegate::is_row_number(col_ix) {
        "#".to_string()
    } else if delegate.transposed {
        // 转置视图固定两列：字段 / 值（列名不跟原列走）
        match col_ix {
            1 => "字段".to_string(),
            _ => "值".to_string(),
        }
    } else {
        delegate
            .columns
            .get(delegate.data_column(col_ix - 1))
            .cloned()
            .unwrap_or_default()
    };
    // 类型缺失时 `label` 是 `None`：这一档与今天一模一样（表头就一个列名）
    let label = delegate.type_label(col_ix).map(str::to_string);
    // 【筛选】列筛选指示要按数据列查，这里先折算（行号槽 / 转置视图没有列筛选）
    let column = if ResultGridDelegate::is_row_number(col_ix) || delegate.transposed {
        usize::MAX
    } else {
        delegate.data_column(col_ix - 1)
    };
    let muted = cx.theme().colors.muted_foreground;
    // 表头列分隔线色：与表头底边线同源（`state.rs:2114-2115` 用 `theme.border`），
    // 对应 DBeaver 的 `getHeaderBorder(element)`（同一色画列右边界与底边，
    // `GridColumnRenderer.java:106-108`）。先取出来：后面构造列头菜单要用 `cx` 的可变借用。
    let header_sep = cx.theme().colors.border;
    let header_multi_selected = column != usize::MAX && delegate.is_header_column_selected(column);
    let header_multi_bg = cx.theme().list_active;

    // 【焦点列 2026-11-27】真值焦点列表头格画四边框（`GridColumnRenderer.java:96-104`）。
    // 焦点列 = 选区**当前格**所在列：读 delegate 自持的 `CellRange::cursor()`（含行号槽的
    // 组件列下标，与 `col_ix` 同口径）。不能走 `cx.entity().read(cx)` 拿
    // `TableState::selected_cell`——这里 `cx` 是 `Context<TableState<Self>>`、同实体已被
    // `&mut` 借出，再读会撞借用。
    // 行号槽不是 `GridColumn`，真值的 `getFocusColumn()` 永远不会指到它，所以排除 col 0。
    let focus_col = delegate.range_focus().map(|(_, col)| col);
    let is_focused = focus_col == Some(col_ix) && !ResultGridDelegate::is_row_number(col_ix);
    // 真值线色是 SWT 系统色 `COLOR_WIDGET_NORMAL_SHADOW`（平台给值，dbeaver-ref 里取不到
    // 具体 RGB）；本仓取语义最近的 `table_active_border`——组件画单元格焦点框用的同一颗
    // （`vendor/gpui-component/src/table/state.rs:2695-2714`），不写死色值。
    let focus_border = cx.theme().table_active_border;

    // 【A3】类型族 badge：浅底 + 彩色符号（123/Aa/◷/✓/01）。
    // 位置在列名前；类型族未知不画 badge。浅底 = 族色 18% 透明度，文字 = 族色。
    let kind = if ResultGridDelegate::is_row_number(col_ix) || delegate.transposed {
        ColumnKind::Unknown
    } else {
        delegate.column_kind(col_ix)
    };
    let theme = cx.theme();
    let type_badge = ResultGridDelegate::type_kind_sym(kind).map(|sym| {
        // 族色 → 浅底 + 文字色
        let color = match kind {
            ColumnKind::Integer | ColumnKind::Float | ColumnKind::Decimal => theme.colors.primary,
            ColumnKind::Text | ColumnKind::Uuid | ColumnKind::Json | ColumnKind::Array => {
                theme.colors.success
            }
            ColumnKind::Timestamp | ColumnKind::Date | ColumnKind::Time => theme.colors.info,
            ColumnKind::Boolean => theme.colors.warning,
            ColumnKind::Binary => theme.colors.secondary,
            ColumnKind::Unknown => theme.colors.muted_foreground,
        };
        div()
            .bg(color.opacity(0.18))
            .text_color(color)
            .px_1()
            // 字号走常量表：比列名（`text_xs` 12px）小一档，`grid/fit.rs` 量 badge 符号宽
            // 用的是同一个字号（两边不一致会让双击自适应算出的宽度和实际渲染差一两个字符）
            .text_size(gpui_kit::rems(crate::ui::RESULT_HEADER_TYPE_FONT_SIZE))
            .rounded(gpui_kit::px(3.))
            .flex_none()
            .child(SharedString::from(sym))
    });

    // 【#39-b】行号角格（`#`）的来源二值徽标：源库 / 分析（加速、联邦都按本机分析归并）。
    // 只在行号槽生成；单字 + 语义色浅底，复用类型 badge 的视觉语言。它是 `main_row` 的
    // `flex_none` 末位元素，`#` 名 `flex_1` 让位，在既有 48px 行号槽内即可容纳，不改进列宽
    // 测量（`row_number_width` 与几何测试保持不变）。
    let origin_badge = if ResultGridDelegate::is_row_number(col_ix) {
        let (sym, color) = if delegate.channel.runs_locally() {
            ("析", cx.theme().colors.warning)
        } else {
            ("源", cx.theme().colors.primary)
        };
        Some(
            div()
                .id("editor-result-origin-badge")
                .flex_none()
                .px_1()
                .rounded(gpui_kit::px(3.))
                .bg(color.opacity(0.18))
                .text_color(color)
                .text_size(gpui_kit::rems(crate::ui::RESULT_HEADER_TYPE_FONT_SIZE))
                .child(SharedString::from(sym)),
        )
    } else {
        None
    };

    // 列名主行：类型 badge + 列名(flex_1) + 筛选图标 + 排序三态 + 三角菜单。
    //
    // 排序图标使用 gpui-kit 默认图标，但保留业务自己的点击槽：主结果网格是源库排序重查，
    // 不能走 kit 只重排当前已加载行的 `perform_sort`；同时图标必须位于筛选与列菜单之间。
    let sort_control = if ResultGridDelegate::is_row_number(col_ix) || delegate.transposed {
        None
    } else {
        let sort = delegate.sort_mark(column);
        let icon = match sort {
            ColumnSort::Ascending => IconName::SortAscending,
            ColumnSort::Descending => IconName::SortDescending,
            ColumnSort::Default => IconName::ChevronsUpDown,
        };
        Some(
            div()
                .id(("editor-result-col-sort", col_ix))
                .debug_selector(move || format!("editor-result-sort-icon-{col_ix}"))
                .flex_none()
                .cursor_pointer()
                .when(matches!(sort, ColumnSort::Default), |this| {
                    this.opacity(0.55)
                })
                .hover(|this| {
                    this.bg(cx.theme().tokens.secondary)
                        .rounded(cx.theme().radius / 2.)
                })
                // 截住冒泡：组件列头 `on_click` 会选整列，点排序图标不该顺带选列。
                .on_click(cx.listener(move |table, _, _, cx| {
                    cx.stop_propagation();
                    let next = match table.delegate().sort_state() {
                        Some((sorted, false)) if sorted == column => Some((column, true)),
                        Some((sorted, true)) if sorted == column => None,
                        _ => Some((column, false)),
                    };
                    table.delegate_mut().arm_server_sort_request(next);
                    table.delegate().request_sort(next, cx);
                    cx.notify();
                }))
                .child(Icon::new(icon).size_3().text_color(muted)),
        )
    };
    let main_row = div()
        .h_flex()
        .items_center()
        // 元素间距 3px = 真值 `GridColumnRenderer.IMAGE_SPACING`（类型图标↔列名、
        // 列名↔排序图标、排序图标↔筛选三角三处同值）；此前 `gap_1()` 是 4px
        .gap(ui::RESULT_HEADER_ICON_SPACING)
        .w_full()
        .min_w_0()
        .truncate()
        // 给用例读主行几何（表头带 22px 内容高，主行被挤成 0 高时列名整行看不见——
        // 2026-11-08 的"字段被遮挡"就是这个；断言见 `grid/tests.rs`
        // `header_main_row_keeps_a_readable_height`）
        .debug_selector(move || format!("editor-result-th-main-{col_ix}"))
        .when_some(type_badge, |row, badge| row.child(badge))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                // 给用例量「列名拿到多少宽度」：菜单若回到流内会直接吃掉这一块
                .debug_selector(move || format!("editor-result-th-name-{col_ix}"))
                .child(SharedString::from(name.clone())),
        )
        // 行号角格的来源徽标（数据列时 origin_badge 为 None，不渲染）。
        .when_some(origin_badge, |row, badge| row.child(badge))
        .when(delegate.has_column_filter(column), |row| {
            row.child(
                // 筛选指示用图标而不是 `▽` 字符：与排序图标同尺寸（16px 槽内 12px 字形），
                // 语义上比一个三角字符明确。DBeaver 这里画的是 `IMAGE_FILTER`
                // （`GridColumnRenderer.java:46`，`UIIcon.DROP_DOWN`）——它是下拉入口的
                // 指示；我们的筛选入口是列头菜单，「此列已筛选」用漏斗更准确。
                Icon::new(IconName::Funnel)
                    .size_3()
                    .flex_none()
                    .text_color(muted),
            )
        })
        // 排序三态（真值 16px，见上方 `sort_control` 的取值）
        .when_some(sort_control, |row, sort| row.child(sort));

    // 列头附加行：单档模式最多一行；“类型和注释”模式固定两行，空值也保留灰色占位，
    // 使各列的类型/注释基线和竖向分隔保持对齐。表头高度由 delegate 按行数统一抬高。
    let extra_lines = if ResultGridDelegate::is_row_number(col_ix) || delegate.transposed {
        // 行号槽没有列注解；转置视图的类型是混合的，不挂原始列注解。
        Vec::new()
    } else {
        column_header_extra_lines(
            delegate.column_header_extra(),
            delegate
                .column_annotations
                .get(col_ix - 1)
                .cloned()
                .flatten()
                .as_ref(),
        )
    };
    let render_extra_lines = |lines: Vec<HeaderExtraLine>| {
        lines
            .into_iter()
            .enumerate()
            .map(|(line_ix, line)| {
                let selector_kind = line.kind;
                div()
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .debug_selector(move || {
                        format!("editor-result-th-extra-{col_ix}-{line_ix}-{selector_kind}")
                    })
                    .child(SharedString::from(line.text))
                    .into_any_element()
            })
            .collect::<Vec<_>>()
    };

    // 【D10-3】行号槽表头格（组件第 0 列）= DBeaver 的「左上交角」：点一下全选所有格
    // （`LightGrid.java:3174-3184` → `selectAllCellsInternal` `:4272-4296`）。
    //
    // 它同样不挂列头菜单（行号槽没有列级动作），所以在接菜单之前就返回。
    // 组件把 `on_col_head_click` 挂在列头格**外层**（vendor `state.rs:2139-2141`），
    // 那条路会报 `SelectColumn(0)`，面板收到就是「按此列排序」——行号槽没有可排的键，
    // 所以这里 `stop_propagation` 把冒泡截住（与列头菜单 guard 同一手法，见 `:311-322`；
    // `on_click` 是 `StatefulInteractiveElement` 方法，元素必须先有 `.id()`）。
    if ResultGridDelegate::is_row_number(col_ix) {
        let table = cx.entity().clone();
        // tooltip 闭包可能被 hover 多次调用且需脱离 delegate 借用，先把文案物化为 owned。
        let origin_tip = format!("结果来源：{}", delegate.channel.origin());
        return div()
            .id(("editor-result-th-corner", col_ix))
            .v_flex()
            .size_full()
            .min_w_0()
            .justify_center()
            // 左右内距 6px：与单元格同一个口径（DBeaver `GridColumnRenderer.LEFT/RIGHT_MARGIN = 6`）
            .px(ui::RESULT_CELL_PADDING_X)
            // 首列的左边界就是表格左边缘，不画（DBeaver 同口径，`LightGrid.java:2426-2437`
            // 跳过首个边界）。
            .debug_selector(move || format!("editor-result-th-{col_ix}"))
            .child(main_row)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                table.update(cx, |state, cx| {
                    // 【D10-10】当前格 = 视口首行 × 首个数据列（DBeaver `:3183-3184`：
                    // `focusColumn = getColumn(new Point(rowHeaderWidth + 1, 1))` +
                    // `focusItem = getTopIndex()`）。`getTopIndex()` 就是视口首行，
                    // **不滚动**——所以走不带滚动的 setter，否则 `Center` 会把首行拽到正中。
                    let top_row = state.visible_range().rows().start;
                    // 空表（没有行或没有列）什么都不选，与 DBeaver 那条 `return null` 一致
                    if state.delegate_mut().select_all_cells(top_row) {
                        // 读回 delegate 的当前格（它已把 top_row 夹到有效行内），保证
                        // 组件 / 矩形 / 状态行三份是同一个值。
                        if let Some(range) = state.delegate().cell_range() {
                            let (row, col) = range.cursor();
                            state.set_selected_cell_without_scroll(row, col, cx);
                        }
                        cx.notify();
                    }
                });
            })
            // 【#39-b】hover 整个角格给来源全称，解释单字徽标「源 / 析」。
            .tooltip(move |window, cx| {
                Tooltip::new(origin_tip.clone()).build(window, cx)
            })
            .into_any_element();
    }

    // 转置视图只画列名（类型是混合的，注释表头没有意义）；空列名同理。
    // 这几档不挂列头菜单，所以在接菜单之前就返回（否则会白构造一份菜单项）。
    if delegate.transposed || name.is_empty() {
        return div()
            .v_flex()
            .size_full()
            .min_w_0()
            .relative()
            .justify_center()
            // 左右内距 6px：与单元格同一个口径（DBeaver `GridColumnRenderer.LEFT/RIGHT_MARGIN = 6`），
            // 列名与下面格子的文字才落在同一条竖线上；来源是 `ui::RESULT_CELL_PADDING_X`
            .px(ui::RESULT_CELL_PADDING_X)
            // 列边界线画在**左**边：表头内容区的右端被组件 `offset_pr` 占去 8px
            // （`state.rs:2171-2176`，表体档 `Size::Size` 落 Medium 分支 = 左右 8），
            // 右边界线会落在列内侧；左边与列左边界重合（列级内距已置零，`table_impl::cell_paddings`）。
            // 首列（行号槽 / 转置首列）的左边界就是表格左边缘，不画（DBeaver 同口径，
            // `LightGrid.java:2426-2437` 跳过首个边界）。色与表头底边线同源（`theme.border`）。
            // 竖线开关（`result_panel.grid_rules`，出厂开）一并管这里，和数据区同一条判定。
            .when(col_ix > 0 && delegate.grid_rules(), |this| {
                this.border_l(ui::HAIRLINE).border_color(header_sep)
            })
            .debug_selector(move || format!("editor-result-th-{col_ix}"))
            .child(main_row)
            .children(render_extra_lines(extra_lines.clone()))
            .when_some(
                is_focused.then(|| focus_border_overlay(col_ix, focus_border)),
                |head, overlay| head.child(overlay),
            )
            .into_any_element();
    }
    // 【列头菜单 2026-11-26】真值有**两条**列头菜单入口，形态不同：
    // ① 列头右端 `drop_down` 图标 → `showColumnMenu:2988-2999`（排序三项 + `fillFiltersMenu`，**平铺**）
    // ② 列头右键 → `fillContextMenu(COLUMN_HEADER):3151-3300`（`复制列名` 顶层 + `筛选▸` + `排序▸` … **分组**）
    // 两条入口共用 `column_menu::ColumnMenuHooks` 与 `apply_item`：动作分派只有一份，
    // 形状差异只在「平铺 / 分组」。
    let column_menu_target = ContextTarget {
        value: String::new(),
        column_name: name.clone(),
        column,
        row: 0,
        rows: delegate.view_len(),
        frozen: delegate.is_frozen(column),
        freeze_label: if column == usize::MAX {
            String::new()
        } else {
            delegate.freeze_menu_label(column, &name)
        },
        right_frozen: column != usize::MAX && delegate.is_right_frozen(column),
        freeze_prefix_allowed: column != usize::MAX && delegate.can_freeze_through(column),
        hidden_columns: delegate.hidden.len(),
        insight: delegate.insight_available(),
        // 列头菜单只做列级动作：整表「分析此结果集」不在这一组（见 `column_menu_items`）
        analyze: false,
        enter_engine: false,
        table: delegate.result_table.clone(),
        column_filter_active: delegate.has_column_filter(column),
        // 【性能 #25】留空：`column_values` 是 O(列长) 扫（整列 NULL 会扫满全表），
        // 只在菜单真正打开时由 `build_flat_menu` / `build_plan_menu` 的闭包现算。
        column_values: Vec::new(),
        sort_active: delegate
            .sort_state()
            .is_some_and(|(sort_col, _)| sort_col == column),
        // 列头菜单没有行身份：行级三项只出现在单元格右键菜单（`context_menu_items`），
        // 这里占位即可，不参与行级菜单项判定。
        row_ref: RowRef::default(),
        editable: delegate.editable,
        is_deleted: false,
        // 【第 67 批】列头落点没有「这一格」：重置单元格只在单元格右键（`context_menu_items`）
        cell_changed: false,
        // 列头菜单不摆选中统计三颗（它们只在单元格右键的 layout 段）
        selection_stat_rows: false,
        selection_stat_columns: false,
        selection_stat_cells: false,
        // 列头菜单同样不摆布局段（呈现方式组只在单元格右键）
        presentation: delegate.presentation_view(),
        record_mode: delegate.transposed,
        // 同上：筛选条显隐项也不在列头菜单里
        show_filter_panel: delegate.show_filter_panel(),
    };
    // 动作句柄。**这里不许再预计算任何整列文本**：`render_th` 每帧每列都跑，
    // 而「复制整列」`column_text` 与「列统计」`column_stats_matrix` 都是 O(行数)，
    // 放进构造点等于每帧全表扫一遍（100k×8 实测单帧 260 ms，见 docs §5.5）。
    // 两者都在菜单项 `on_click` 里现算（`column_menu::apply_item`）。
    let column_menu_hooks = ColumnMenuHooks {
        table: cx.entity().clone(),
        layout_queue: delegate.action_queue.clone(),
        filter_queue: delegate.action_queue.clone(),
        sort_down: delegate.on_sort_down.clone(),
        column_stats: delegate.on_column_stats.clone(),
        insight_column: delegate.on_insight_column.clone(),
        column_filter: delegate.on_column_filter.clone(),
        column_name: name.clone(),
        column_index: column,
        // `面板▸`：与数据格右键共用同一份注入构造器（真值三个落点共用 `fillPanelsMenu()`，
        // `ResultSetViewer.java:3224-3234`）；`None` 时列头也不摆
        panels: delegate.panels_menu_builder.clone(),
    };
    // 下拉三角内容按「排序 + 筛选 + 复制 + 列布局 + 筛选设置」平铺；
    // 列布局包含边缘固定、前缀冻结、单列/区间隐藏、列统计、显示全部和洞察。
    //
    // 【性能 #25】两项都**不在每帧算**：`column_values` 是 O(列长) 的去重扫（遇重复值列
    // ——比如整列 NULL——会扫满全表才够 `COLUMN_FILTER_VALUE_LIMIT`），而 `flat_items` /
    // `plan` 只是被 move 进菜单闭包、开菜单时才读。所以这里只留一份轻量 target 模板，
    // 真正取值与建项都在闭包里做。`ContextTarget` 的其余字段全是 O(1) 快照。
    let flat_target = column_menu_target.clone();
    let flat_table = cx.entity().clone();
    let flat_column = column;
    let flat_hooks = column_menu_hooks.clone();
    // ② 右键计划：分组（`复制列名` 顶层 + `筛选▸` / `排序▸` / `列操作▸`）
    let plan_target = column_menu_target;
    let plan_table = cx.entity().clone();
    let plan_column = column;
    let plan_hooks = column_menu_hooks.clone();
    // 【DBeaver 对齐】列头右端的 `drop_down` 图标**常显**：真值 `IMAGE_FILTER = UIIcon.DROP_DOWN`
    // （`GridColumnRenderer.java:46`），`icons/misc/drop_down.svg` 是 `#3387C5` 蓝色实心三角、
    // 16×16，不随 hover 显隐（旧版 `invisible + group_hover` 是本仓自造，已去掉）。
    // 外层带 id 的 div 截住冒泡：组件列头点击会排一次序（`on_col_head_click`），
    // 点箭头菜单不能顺带把列排了。
    let main_row = main_row.child(
        div()
            .id(("editor-result-col-menu-guard", col_ix))
            .flex_none()
            .debug_selector(move || format!("editor-result-col-menu-{col_ix}"))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                DropdownButton::new(("editor-result-col-menu", col_ix))
                    .ghost()
                    // 【DBeaver 对齐 2026-11-27】真值槽宽 19px（16 图标 + 3 间距，
                    // `GridColumnRenderer.java:44-46`）；组件 `.small()` 实测 28px（白吃 9px 列名宽）。
                    // 这个按钮只有 caret（无 label / children）→ 走 icon-only 分支，`Size::Size(v)`
                    // 直接决定 19×19 的盒子（`button.rs:693-700`），里面的 `Caret` 恒 16px 居中，
                    // 左右各余 1.5 就是真值那 3px 间距。推导见 `ui::RESULT_HEADER_TRIANGLE_SLOT`。
                    .with_size(ui::RESULT_HEADER_TRIANGLE_SLOT)
                    .menu_accessibility_label(format!("列菜单：{name}"))
                    .dropdown_menu(move |menu, _window, cx| {
                        let mut target = flat_target.clone();
                        target.column_values = flat_table
                            .read(cx)
                            .delegate()
                            .column_distinct_values(flat_column);
                        let items = column_menu_items(&target);
                        build_flat_menu(menu, &items, &flat_hooks)
                    }),
            ),
    );
    // 悬停给全名 + 类型 + 字段元数据（来源 / 注释 / 可空 / 默认）：
    // 有注释才追加分块行（没有 = 与单行一致）；注释块里的类型是 NavCache 原始名，
    // 与表头小标签（渲染层语义标签）并存不冲突。
    let annotation = delegate
        .column_annotations
        .get(col_ix - 1)
        .cloned()
        .flatten();
    let tip_name = name.clone();
    let tip_label = label.clone();
    let head = div()
        .v_flex()
        .size_full()
        .min_w_0()
        .justify_center()
        // 左右内距 6px：与单元格同口径（DBeaver `GridColumnRenderer.LEFT/RIGHT_MARGIN = 6`），
        // 表头文字与格子文字左边缘对齐；组件层内距已置零（`table_impl::cell_paddings`），
        // 单侧宽度取 `ui::RESULT_CELL_PADDING_X`（列宽自适应用的是同一个来源）
        .px(ui::RESULT_CELL_PADDING_X)
        // 列边界线：同 early-return 分支（画左边、跳过首列），数据区的竖分隔线
        // 因此从表头一直贯到末行；竖线开关关掉时两处一起消失
        .when(col_ix > 0 && delegate.grid_rules(), |this| {
            this.border_l(ui::HAIRLINE).border_color(header_sep)
        })
        // 与early-return 分支同一个探针选择器：数据列（带列名 / 带列头菜单）也要能被用例
        // 读到整格几何——接列头菜单时这里漏挂过，`editor/src/view/tests/results_a.rs`
        // 的「表头右端真点击」随即取不到坐标（`editor-result-th-1` 恒为 None）。
        .debug_selector(move || format!("editor-result-th-{col_ix}"))
        .child(main_row)
        .children(render_extra_lines(extra_lines));
    // 【列头右键】挂在整个表头格上：`ContextMenu` 在**冒泡**阶段 `stop_propagation`
    // （`vendor/gpui-component/src/menu/context_menu.rs:404-410`），内层先命中 →
    // 压掉 `table-inner` 的数据行菜单，右键落进列头就只出列头菜单。
    // 【DBeaver 对齐】列头 hover 用**选中色**（`GridColumnRenderer.java:96-97`：底色取
    // `getHeaderBackground(element, selected || hovering)`，hover 与选中同一档色）。
    // 组件自己的列头没有 hover 分支（`table/state.rs:2120` 那个是行号槽分割线的 hover），
    // 所以在内容层自绘一层背景；色先取出来，闭包是 `Fn` 不能被借的 `cx` 反复用。
    let hover_bg = cx.theme().tokens.table_active;
    let head = head
        .id(("editor-result-th", col_ix))
        .when(header_multi_selected, |this| this.bg(header_multi_bg))
        .on_click(cx.listener(move |table, event: &ClickEvent, _window, cx| {
            if column == usize::MAX || !event.modifiers().secondary(cx) {
                return;
            }
            // 截住冒泡：Ctrl/Cmd 点击只维护字段多选，不触发 kit 的单列排序或列选区。
            cx.stop_propagation();
            table.delegate_mut().toggle_header_column(column);
            cx.notify();
        }))
        .hover(move |this| this.bg(hover_bg))
        .tooltip(move |window, cx| {
            let (title, meta) =
                header_tooltip_lines(&tip_name, tip_label.as_deref(), annotation.as_ref());
            // `Tooltip::element` 的 F 是 Fn（可能被调多次）：body 必须**每次现建**，
            // 只 clone 捕获的 title / meta，不能把构建好的 body move 进闭包
            Tooltip::element(move |_, _| {
                let mut body = div()
                    .v_flex()
                    .gap_1()
                    .max_w(rems(ui::RESULT_TOOLTIP_MAX_WIDTH))
                    .text_xs()
                    .child(SharedString::from(title.clone()));
                for line in meta.clone() {
                    body = body.child(div().text_color(muted).child(SharedString::from(line)));
                }
                body
            })
            .build(window, cx)
        })
        .context_menu(move |menu, window, cx| {
            let mut target = plan_target.clone();
            target.column_values = plan_table
                .read(cx)
                .delegate()
                .column_distinct_values(plan_column);
            let plan = column_menu_plan(&target);
            build_plan_menu(menu, plan, &plan_hooks, window, cx)
        });
    // `ContextMenu<Div>` 在 gpui-fast 下只实现 `Element`（`IntoElement` 的 impl 被
    // `#[cfg(not(feature = "gpui-fast"))]` 门掉），再包一层 `div` 回到 `Div`：
    // `ContextMenu` 自身以绝对定位挂子元素、不参与流，视觉与布局不变。
    // 返回类型被上面的 corner 早退钉成 `AnyElement`，这里同样 `into_any_element`。
    // 外层 `.relative()` 是焦点列四边框的定位锚（覆盖层 `absolute().inset_0()`）。
    div()
        .size_full()
        .relative()
        .child(head)
        .when_some(
            is_focused.then(|| focus_border_overlay(col_ix, focus_border)),
            |this, overlay| this.child(overlay),
        )
        .into_any_element()
}
