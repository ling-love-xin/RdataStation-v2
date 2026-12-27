//! 列宽自适应（`grid/` 第十块）：双击列头分隔线时按内容算这一列该多宽。
//!
//! 入口在组件库：双击 resize handle 的判定在 vendor `table/state.rs:1733-1736`，它调
//! [`TableState::fit_col`](vendor `:1284`)，后者问 delegate 要 `TableDelegate::fit_column`
//! 的结果，加上单元格 padding、夹进列的 `min_width` / `max_width`，最后 emit
//! `TableEvent::ColumnWidthsChanged`。本仓此前没实现 `fit_column`（trait 默认返回 `None`），
//! 所以双击一直是“什么也不发生”。
//!
//! 分工：这里只回答**内容宽度**（不含单元格 padding，padding 由组件加）。它不改 delegate
//! 状态——列宽最终由随后的 `ColumnWidthsChanged` 回灌（与拖拽同一条通道，落盘 / 跨会话
//! 恢复都不用另接线）。

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::cell::{blob_summary, cell_display_text, clip_cell_display};
use super::delegate::{CELL_DISPLAY_LIMIT, ResultGridDelegate};
use super::header::column_header_extra_lines;
use crate::store::ColumnKind;
use crate::ui::{
    RESULT_FIT_BADGE_PADDING as BADGE_H_PADDING, RESULT_FIT_CELL_PADDING as CELL_H_PADDING,
    RESULT_FIT_HEADER_CHROME as HEADER_CHROME, RESULT_FIT_HEADER_GAP as HEADER_GAP,
    RESULT_FIT_HEADER_ICON as HEADER_ICON, RESULT_FIT_HEADER_SIDES as HEADER_SIDES,
};

/// 采样行数上限（对齐 dbdelve `FITTED_ROWS = 200` / cellar 前 200 行 / tusk 首行 cap）：
/// 只看前 200 个**视图行**（筛选排序之后看着的那些），不是全部数据行——一列 10 万行全测
/// 会把双击变成一次可感知的卡顿，而第 201 行更宽的概率低到不值得付这个代价。
pub(crate) const FIT_SAMPLE_ROWS: usize = 200;

// 三档几何进 `crate::ui`（结构尺寸单一来源，本文件不留裸 px）：
// `CELL_H_PADDING` = 单元格自身左右内边距合计（渲染侧读 `ui::RESULT_CELL_PADDING_X` 单侧 6px，
// 合计即本常量 12px；两者的等式由 `grid/tests.rs::cell_padding_single_source_matches_fit_padding` 钉住）；
// `HEADER_GAP` = 表头 `main_row` 的元素间距（真值 `IMAGE_SPACING`，3px）；
// `BADGE_H_PADDING` = 类型 badge 的 `px_1` 左右合计（8px）；
// `HEADER_ICON` / `HEADER_CHROME` / `HEADER_SIDES` = 表头右侧与两侧的固定占位（见下）。
//
// 2026-11-17 起组件层的内距是 **0**：列定义统一走 `<table_impl>::cell_paddings()`
// （左右置零，让竖分隔线落在列边界，见该函数注释）。所以 `fit_col` 加的 padding
// 与渲染出来的内距是同一份（左右各 6px），不再有两层叠加要算。

/// 双击列头分隔线：这一列按内容该多宽（`None` = 这一列不自适应）
pub(crate) fn fit_column(
    delegate: &ResultGridDelegate,
    col_ix: usize,
    window: &Window,
    cx: &App,
) -> Option<Pixels> {
    // 行号槽不可拖宽（组件侧 `resizable(false)` 已先拦住，这里再守一道）
    if ResultGridDelegate::is_row_number(col_ix) {
        return None;
    }
    // `text_xs()` = `rems(0.75)`：表头与单元格都是这一档，所以这里用同一个字号
    let font_size = window.rem_size() * 0.75;
    // 类型 badge 比列名小一档（`ui::RESULT_HEADER_TYPE_FONT_SIZE`）：量符号宽必须用
    // badge 自己的字号，否则双击自适应算出的宽度会比实际渲染多一两个字符
    let badge_font_size = window.rem_size() * crate::ui::RESULT_HEADER_TYPE_FONT_SIZE;
    let base_style = window.text_style();
    let base_font = base_style.font();
    let color = base_style.color;
    // 布尔 / 时间等族在单元格里用主题等宽字体（`cell_style` 的 `monospace`），
    // 测宽必须用同一个字体，否则中文 / 数字混排的列会偏窄
    let mono_font = {
        let mut font = base_font.clone();
        font.family = cx.theme().mono_font_family.clone();
        font
    };

    let header = header_width(
        delegate,
        col_ix,
        window,
        &base_font,
        color,
        font_size,
        badge_font_size,
    );
    let cells = cells_width(
        delegate, col_ix, window, &base_font, &mono_font, color, font_size,
    );
    Some(header.max(cells))
}

/// 表头块宽：badge + 列名 + 筛选图标 + 排序图标 + 三角槽，加上它们之间的 `gap`。
///
/// 与 [`crate::grid::header::render_th`] 同一份构成；右侧固定件合计见
/// `ui::RESULT_FIT_HEADER_CHROME`。列头菜单是流内常显的 `DropdownButton`，必须计入。
fn header_width(
    delegate: &ResultGridDelegate,
    col_ix: usize,
    window: &Window,
    font: &Font,
    color: Hsla,
    font_size: Pixels,
    badge_font_size: Pixels,
) -> Pixels {
    let name = if delegate.transposed {
        // 转置视图固定两列：字段 / 值
        if col_ix == 1 { "字段" } else { "值" }.to_string()
    } else {
        delegate
            .columns
            .get(delegate.data_column(col_ix - 1))
            .cloned()
            .unwrap_or_default()
    };
    // 【筛选】筛选图标按数据列查（行号槽与转置视图没有）；转置列既不挂排序图标、
    // 也不挂三角菜单，所以那一档只算两侧内距 + 组件右偏移（`HEADER_SIDES`）。
    let column = if delegate.transposed {
        usize::MAX
    } else {
        delegate.data_column(col_ix - 1)
    };
    let mut widths: Vec<Pixels> = Vec::new();
    // 类型 badge（与 `render_th` 同一个符号、同一个字号；未知类型不画，也就不占宽）
    if let Some(sym) = ResultGridDelegate::type_kind_sym(delegate.column_kind(col_ix)) {
        widths.push(BADGE_H_PADDING + measure(window, sym, font, color, badge_font_size));
    }
    widths.push(measure(window, &name, font, color, font_size));
    let has_filter = delegate.has_column_filter(column);
    if has_filter {
        widths.push(HEADER_ICON);
    }
    let gaps = HEADER_GAP * widths.len().saturating_sub(1) as f32;
    let content = widths
        .into_iter()
        .fold(Pixels::ZERO, |sum, width| sum + width)
        + gaps;
    // 右侧 / 两侧的固定占位（见 `ui::RESULT_FIT_HEADER_CHROME`）：
    // - 数据列：左右内距 + 排序图标槽 + 两处间距 + 三角槽 + 组件右偏移；
    // - 转置列：只有左右内距 + 组件右偏移；
    // - 有筛选漏斗时，漏斗与排序图标之间还有一个 gap（`widths` 里的 gap 只覆盖了它前面那对）。
    let main_width = if delegate.transposed {
        content + HEADER_SIDES
    } else {
        content + HEADER_CHROME + if has_filter { HEADER_GAP } else { Pixels::ZERO }
    };

    if delegate.transposed {
        return main_width;
    }

    // 类型/注释附加行没有排序图标和菜单槽，但仍有左右内距与组件右偏移；
    // 双击自适应需把较长的完整类型名或注释计入，否则会被截断却无法通过自适应展开。
    let annotation = delegate.column_annotations.get(column).cloned().flatten();
    let extra_width =
        column_header_extra_lines(delegate.column_header_extra(), annotation.as_ref())
            .into_iter()
            .map(|line| measure(window, &line.text, font, color, font_size) + HEADER_SIDES)
            .fold(Pixels::ZERO, Pixels::max);

    main_width.max(extra_width)
}

/// 单元格块宽：前 [`FIT_SAMPLE_ROWS`] 个视图行里最宽的**展示串**，加单元格内边距
///
/// 测的是“画出来的那串”而不是原始值：类型样式（NULL 占位 / 千分位 / 布尔中文）、
/// JSON 美化、BLOB 摘要都会改变实际占用宽度。超长值仍按 `CELL_DISPLAY_LIMIT` 截断后测
/// ——和屏幕上看到的一致。
fn cells_width(
    delegate: &ResultGridDelegate,
    col_ix: usize,
    window: &Window,
    font: &Font,
    mono_font: &Font,
    color: Hsla,
    font_size: Pixels,
) -> Pixels {
    let kind = delegate.column_kind(col_ix);
    let rows = delegate.view_total().min(FIT_SAMPLE_ROWS);
    let mut widest = Pixels::ZERO;
    for row_ix in 0..rows {
        let raw = delegate.cell(row_ix, col_ix);
        // 【C8c】量宽与渲染同一份 NULL 判据（位图；本地行退回文本判据）——
        // 否则字符串 `"NULL"` 那一格按 NULL 占位量宽，而实际显示的是原文，列宽会偏窄
        let is_null = delegate.cell_is_null(row_ix, col_ix, &raw);
        // 与 `render_td` 同口径：二进制列画摘要，其余走「JSON 美化 / 类型格式化 → 裁剪」
        let shown = if kind == ColumnKind::Binary && !is_null {
            blob_summary(&raw)
        } else {
            Some(clip_cell_display(
                &cell_display_text(&raw, kind, is_null, &delegate.type_style),
                CELL_DISPLAY_LIMIT,
            ))
        };
        let Some(shown) = shown else {
            continue;
        };
        let font = if kind.is_monospace() { mono_font } else { font };
        widest = widest.max(measure(window, &shown, font, color, font_size));
    }
    widest + CELL_H_PADDING
}

/// 单行文本的渲染宽度（字形推进宽，`ShapedLine::width`）
///
/// `shape_line` 遇到换行符会 panic：单行单元格里换行被当空白，测宽等价替换成空格。
///
/// `pub(crate)` 而不是私有：用例要按**同一口径**量列名本身，才能钉住
/// 「自适应宽 = 列名 + 排序图标槽」这条等式（`tests.rs::autofit_reserves_the_component_sort_icon_slot`）。
pub(crate) fn measure(
    window: &Window,
    text: &str,
    font: &Font,
    color: Hsla,
    font_size: Pixels,
) -> Pixels {
    if text.is_empty() {
        return Pixels::ZERO;
    }
    let flattened;
    let text = if text.bytes().any(|b| b == b'\n' || b == b'\r' || b == b'\t') {
        flattened = text.replace(['\n', '\r', '\t'], " ");
        flattened.as_str()
    } else {
        text
    };
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(SharedString::from(text), font_size, &[run], None)
        .width()
}
