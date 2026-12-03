// 责任: 血缘**画板**的原生绘制——卡片（绝对定位）+ 字段行（可展开）+ 表级正交折线。
//
// 不拆理由: 布局、折线、卡片头与字段行是同一套度量（`Metrics`）下的四件事，
// 拆开就要把度量与坐标口径在文件之间来回传；纯函数 [`layout`] 可单测，渲染只读。
//
// 边界：
//   - 卡片收起 = 表级血缘，展开 = 看字段（单画布，没有「表级 / 列级」两个 tab）；
//   - 高亮两态：卡片展开时描字段行，卡片收起时高亮卡片头的表名（用户裁决）；
//   - 字段行最多两行：字段名 + 表达式小字；行内**不写**所属卡片名（卡片头已经写了）；
//   - 图的规模不设上限：几百个字段也照画，滚动交给外层；这里只负责把内容排开；
//   - 颜色全取 `cx.theme().colors.*`，尺寸按主题字号派生（`rems` 口径），不硬编码。
//
// 折线/虚线/箭头复用 `sql_lineage_graph` 里的三个纯函数（同源画法，避免两套节奏）。

use std::collections::HashSet;

use editor_model::sql_panel::{LineageCanvasView, LineageCardView};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::LINEAGE_EDGE_WIDTH;
use super::sql_lineage_graph::{arrowhead, dash_polyline, polyline};

/// 度量：rem 倍率（× 主题字号）。字号 16px 时 → 卡宽 192、头高 36、行高 24 / 36
const CARD_WIDTH: f32 = 12.0;
const HEADER_HEIGHT: f32 = 2.25;
const ROW_HEIGHT: f32 = 1.5;
/// 带表达式小字的行（两行）
const ROW_TALL: f32 = 2.25;
const H_GAP: f32 = 2.5;
const V_GAP: f32 = 1.5;
const PADDING: f32 = 1.0;

/// 虚线节奏（px）：6 画 4 空，与列血缘图同口径
const DASH_ON: f32 = 6.0;
const DASH_OFF: f32 = 4.0;

/// 一套像素度量（自主题字号派生，或单测用基线）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub card_width: f32,
    pub header: f32,
    pub row: f32,
    pub row_tall: f32,
    pub h_gap: f32,
    pub v_gap: f32,
    pub padding: f32,
}

impl Metrics {
    pub fn for_theme(cx: &App) -> Self {
        Self::scaled(f32::from(cx.theme().font_size))
    }

    /// 无主题环境（单测）的基线
    pub fn base() -> Self {
        Self::scaled(16.0)
    }

    fn scaled(base: f32) -> Self {
        Self {
            card_width: CARD_WIDTH * base,
            header: HEADER_HEIGHT * base,
            row: ROW_HEIGHT * base,
            row_tall: ROW_TALL * base,
            h_gap: H_GAP * base,
            v_gap: V_GAP * base,
            padding: PADDING * base,
        }
    }
}

/// 一个字段行在卡片内的位置（相对卡片左上角）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FieldBox {
    pub y: f32,
    pub height: f32,
}

/// 一张卡片的矩形 + 头部高度 + 每个字段行的位置（收起时 `fields` 为空）
///
/// `note_row`：展开后**没有字段**时用一行小字说明原因（占位高度与字段行一致，
/// 否则卡片会缩成只有头，用户看不到「为什么这里是空的」）。
#[derive(Debug, Clone, PartialEq)]
pub struct CardBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub header: f32,
    pub fields: Vec<FieldBox>,
    pub note_row: Option<FieldBox>,
}

/// 布局结果：内容尺寸 + 每张卡片 + 每条边的折线顶点
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    pub cards: Vec<CardBox>,
    pub edges: Vec<Vec<(f32, f32)>>,
}

/// 卡片高度：头 + 展开出来的字段行（没有字段时补一行说明）
fn card_height(card: &LineageCardView, open: bool, metrics: &Metrics) -> f32 {
    if !open {
        return metrics.header;
    }
    if card.fields.is_empty() {
        return metrics.header + metrics.row_tall;
    }
    let rows: f32 = card
        .fields
        .iter()
        .map(|field| {
            if field.expression.is_empty() {
                metrics.row
            } else {
                metrics.row_tall
            }
        })
        .sum();
    metrics.header + rows
}

/// 分层布局：来源在左、目标在右（表的流动方向；结果集永远在最右）
pub fn layout(canvas: &LineageCanvasView, open: &HashSet<usize>, metrics: &Metrics) -> Layout {
    let depths = depths(canvas);
    let max_depth = depths.iter().copied().max().unwrap_or(0);
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); max_depth + 1];
    for (index, depth) in depths.iter().enumerate() {
        layers[*depth].push(index);
    }

    // 每张卡片的高度（含展开的字段行）
    let heights: Vec<f32> = canvas
        .cards
        .iter()
        .enumerate()
        .map(|(index, card)| card_height(card, open.contains(&index), metrics))
        .collect();

    let column_heights: Vec<f32> = layers
        .iter()
        .map(|layer| {
            let sum: f32 = layer.iter().map(|index| heights[*index]).sum();
            sum + layer.len().saturating_sub(1) as f32 * metrics.v_gap
        })
        .collect();
    let tallest = column_heights.iter().copied().fold(0.0_f32, f32::max);

    let width = metrics.padding * 2.0
        + (max_depth as f32 + 1.0) * metrics.card_width
        + max_depth as f32 * metrics.h_gap;
    let height = metrics.padding * 2.0 + tallest;

    let mut cards = vec![
        CardBox {
            x: 0.0,
            y: 0.0,
            width: metrics.card_width,
            height: metrics.header,
            header: metrics.header,
            fields: Vec::new(),
            note_row: None,
        };
        canvas.cards.len()
    ];
    for (depth, layer) in layers.iter().enumerate() {
        let mut ordered: Vec<usize> = layer.clone();
        // 同层按上游（左邻列）的纵向中心排序：汇合处下游卡片贴住上游，线不交叉
        if depth > 0 {
            ordered.sort_by(|a, b| {
                let ka = upstream_center(canvas, &cards, *a);
                let kb = upstream_center(canvas, &cards, *b);
                ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
            });
        }
        let top = metrics.padding + (tallest - column_heights[depth]) / 2.0;
        let mut y = top;
        for index in ordered {
            let card = &canvas.cards[index];
            let open = open.contains(&index);
            let mut fields = Vec::new();
            let mut note_row = None;
            let mut offset = metrics.header;
            if open {
                if card.fields.is_empty() {
                    // 没有字段的展开卡：一行小字说明原因，高度与字段行一致
                    note_row = Some(FieldBox {
                        y: offset,
                        height: metrics.row_tall,
                    });
                }
                for field in &card.fields {
                    let row = if field.expression.is_empty() {
                        metrics.row
                    } else {
                        metrics.row_tall
                    };
                    fields.push(FieldBox {
                        y: offset,
                        height: row,
                    });
                    offset += row;
                }
            }
            cards[index] = CardBox {
                x: metrics.padding
                    + depth as f32 * (metrics.card_width + metrics.h_gap),
                y,
                width: metrics.card_width,
                height: heights[index],
                header: metrics.header,
                fields,
                note_row,
            };
            y += heights[index] + metrics.v_gap;
        }
    }

    let mut edges = Vec::with_capacity(canvas.edges.len());
    for edge in &canvas.edges {
        let (Some(from), Some(to)) = (cards.get(edge.from), cards.get(edge.to)) else {
            continue;
        };
        // 来源在左、目标在右：从来源右缘连到目标左缘
        let (start_x, end_x) = if from.x <= to.x {
            (from.x + from.width, to.x)
        } else {
            (from.x, to.x + to.width)
        };
        let from_y = from.y + from.header / 2.0;
        let to_y = to.y + to.header / 2.0;
        if (from_y - to_y).abs() < 0.5 {
            edges.push(vec![(start_x, from_y), (end_x, to_y)]);
        } else {
            let mid = (start_x + end_x) / 2.0;
            edges.push(vec![
                (start_x, from_y),
                (mid, from_y),
                (mid, to_y),
                (end_x, to_y),
            ]);
        }
    }

    Layout {
        width,
        height,
        cards,
        edges,
    }
}

/// 上游（左邻列）卡片纵向中心均值；没有上游时退化为 0（排最前）
fn upstream_center(canvas: &LineageCanvasView, cards: &[CardBox], node: usize) -> f32 {
    let ups: Vec<usize> = canvas
        .edges
        .iter()
        .filter(|edge| edge.to == node)
        .map(|edge| edge.from)
        .collect();
    if ups.is_empty() {
        return 0.0;
    }
    let sum: f32 = ups
        .iter()
        .filter_map(|up| cards.get(*up))
        .map(|up| up.y + up.header / 2.0)
        .sum();
    sum / ups.len() as f32
}

/// 卡片层级（0 = 没有上游的来源；目标取最长路径，落在最右）
fn depths(canvas: &LineageCanvasView) -> Vec<usize> {
    let mut depths = vec![0usize; canvas.cards.len()];
    // 图可能有环（递归 CTE 的自引用），轮数按节点数封顶
    for _ in 0..canvas.cards.len().max(1) {
        let mut changed = false;
        for edge in &canvas.edges {
            if edge.from >= depths.len() || edge.to >= depths.len() {
                continue;
            }
            let candidate = depths[edge.from] + 1;
            if candidate > depths[edge.to] && candidate <= canvas.cards.len() {
                depths[edge.to] = candidate;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    depths
}

/// 画一张画板
///
/// `picked` 是当前选中的 (卡片下标, 字段下标)：卡片展开时描那一行，卡片收起时高亮卡片头。
pub fn render(
    board: &LineageCanvasView,
    layout: &Layout,
    open: &HashSet<usize>,
    picked: Option<(usize, usize)>,
    cx: &App,
    on_toggle: impl Fn(usize, &mut Window, &mut App) + 'static,
    on_pick: impl Fn(usize, usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let edge_color = cx.theme().colors.muted_foreground;
    // 虚拟结果集（不落库）的边画虚线，与「表级图」同一口径：形状先说明「这不是一张表」
    let dashed: Vec<bool> = board
        .edges
        .iter()
        .map(|edge| {
            board
                .cards
                .get(edge.from)
                .map(|card| card.result_set)
                .unwrap_or(false)
                || board
                    .cards
                    .get(edge.to)
                    .map(|card| card.result_set)
                    .unwrap_or(false)
        })
        .collect();
    let segments: Vec<(Vec<(f32, f32)>, bool)> = layout
        .edges
        .iter()
        .zip(dashed.iter())
        .map(|(points, dashed)| (points.clone(), *dashed))
        .collect();

    let lines = canvas(
        move |_bounds, _window, _cx| {},
        move |bounds, _state, window, _cx| {
            // `paint_path` 吃窗口坐标；布局是画布局部坐标，必须补 bounds 原点
            let dx = f32::from(bounds.origin.x);
            let dy = f32::from(bounds.origin.y);
            for (points, dashed) in &segments {
                let strokes: Vec<Vec<(f32, f32)>> = if *dashed {
                    dash_polyline(points, DASH_ON, DASH_OFF)
                        .into_iter()
                        .map(|(start, end)| vec![start, end])
                        .collect()
                } else {
                    vec![points.clone()]
                };
                for stroke in &strokes {
                    if let Some(path) = polyline(stroke, dx, dy, LINEAGE_EDGE_WIDTH) {
                        window.paint_path(path, edge_color);
                    }
                }
                if let Some(head) = arrowhead(points, dx, dy, LINEAGE_EDGE_WIDTH) {
                    window.paint_path(head, edge_color);
                }
            }
        },
    )
    .absolute()
    .size_full();

    let mut content = div()
        .relative()
        .w(px(layout.width))
        .h(px(layout.height))
        .child(lines);
    // 回调要进 `'static` 的点击闭包：包成 Rc 后逐卡片克隆（闭包本身不要求 Clone）
    let toggle: std::rc::Rc<dyn Fn(usize, &mut Window, &mut App)> = std::rc::Rc::new(on_toggle);
    let pick: std::rc::Rc<dyn Fn(usize, usize, &mut Window, &mut App)> = std::rc::Rc::new(on_pick);
    for (index, card) in board.cards.iter().enumerate() {
        let Some(card_box) = layout.cards.get(index) else {
            continue;
        };
        content = content.child(render_card(
            index,
            card,
            card_box,
            open.contains(&index),
            picked,
            cx,
            toggle.clone(),
            pick.clone(),
        ));
    }

    content.into_any_element()
}

/// 一张卡片：头（表名 + 字段数）+ 展开后的字段行
fn render_card(
    index: usize,
    card: &LineageCardView,
    card_box: &CardBox,
    open: bool,
    picked: Option<(usize, usize)>,
    cx: &App,
    on_toggle: std::rc::Rc<dyn Fn(usize, &mut Window, &mut App)>,
    on_pick: std::rc::Rc<dyn Fn(usize, usize, &mut Window, &mut App)>,
) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.colors.muted_foreground;
    let accent = if card.result_set {
        theme.colors.muted_foreground
    } else if card.cte {
        theme.colors.accent
    } else {
        theme.colors.info
    };
    // 收起 + 选中这张卡片上的字段：高亮表名（用户裁决的第二种高亮态）
    let head_hit = !open && picked.map(|(card_index, _)| card_index) == Some(index);
    let border = if head_hit {
        theme.colors.primary
    } else if card.result_set {
        muted
    } else {
        theme.colors.border
    };

    // 没有字段的卡不谎报「0 字段 · 展开」：字段来源拿不到，就别给一个能点开的入口
    let has_fields = !card.fields.is_empty();
    let head = div()
        .id(SharedString::from(format!("lineage-card-{index}")))
        .h(px(card_box.header))
        .w_full()
        .px_2()
        .h_flex()
        .gap_2()
        .rounded_t_sm()
        .bg(if head_hit {
            theme.colors.list_active
        } else {
            theme.colors.list
        })
        .border_b_1()
        .border_color(theme.colors.border)
        .when(has_fields, |head| {
            head.cursor_pointer().on_click({
                let on_toggle = on_toggle.clone();
                move |_, window, cx| on_toggle(index, window, cx)
            })
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_family(theme.mono_font_family.clone())
                .text_color(if head_hit {
                    theme.colors.primary
                } else {
                    theme.colors.foreground
                })
                .text_ellipsis()
                .child(SharedString::from(card.name.clone())),
        )
        .child(
            div()
                .flex_none()
                .text_xs()
                .text_color(accent)
                .child(SharedString::from(if !has_fields {
                    "字段未知".to_string()
                } else if open {
                    format!("{} 字段", card.fields.len())
                } else {
                    format!("{} 字段 · 展开", card.fields.len())
                })),
        );

    let mut body = div()
        .absolute()
        .left(px(card_box.x))
        .top(px(card_box.y))
        .w(px(card_box.width))
        .min_h(px(card_box.header))
        .v_flex()
        .rounded_sm()
        .border_1()
        .border_color(border)
        .overflow_hidden()
        .child(head);

    for (field_index, field) in card.fields.iter().enumerate() {
        let Some(field_box) = card_box.fields.get(field_index) else {
            continue;
        };
        let hit = picked == Some((index, field_index));
        let mut row = div()
            .id(SharedString::from(format!(
                "lineage-field-{index}-{field_index}"
            )))
            .h(px(field_box.height))
            .w_full()
            .px_2()
            .v_flex()
            .justify_center()
            .gap_0p5()
            .bg(if hit {
                theme.colors.list_active
            } else {
                theme.colors.popover
            })
            .cursor_pointer()
            .on_click({
                let on_pick = on_pick.clone();
                move |_, window, cx| on_pick(index, field_index, window, cx)
            })
            .child(
                div()
                    .h_flex()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.colors.foreground)
                            .text_ellipsis()
                            .child(SharedString::from(field.name.clone())),
                    )
                    // 断在中途的字段给一个静态小标记（不是动画，不抢注意力）
                    .when(field.stop, |row| {
                        row.child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(theme.colors.warning)
                                .child(SharedString::from("断")),
                        )
                    }),
            );
        if !field.expression.is_empty() {
            row = row.child(
                div()
                    .w_full()
                    .text_xs()
                    .text_color(muted)
                    .text_ellipsis()
                    .child(SharedString::from(field.expression.clone())),
            );
        }
        body = body.child(row);
    }

    // 展开却没有字段：一行小字说清为什么（卡片不再是一片空白）
    if let Some(note_box) = &card_box.note_row {
        body = body.child(
            div()
                .h(px(note_box.height))
                .w_full()
                .px_2()
                .v_flex()
                .justify_center()
                .text_xs()
                .text_color(muted)
                .text_ellipsis()
                .child(SharedString::from(
                    card.note.clone().unwrap_or_else(|| "字段未知".to_string()),
                )),
        );
    }

    body.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Layout, Metrics, layout};
    use editor_model::sql_panel::{
        LineageCanvasView, LineageCardView, LineageFieldView, TableEdgeView,
    };
    use std::collections::HashSet;

    fn card(name: &str, fields: usize) -> LineageCardView {
        LineageCardView {
            name: name.to_string(),
            cte: false,
            result_set: false,
            fields: (0..fields)
                .map(|index| LineageFieldView {
                    name: format!("c{index}"),
                    expression: String::new(),
                    stop: false,
                })
                .collect(),
            note: None,
        }
    }

    /// 来源在左、目标在最右；收起时卡片只有头那么高
    #[test]
    fn sources_sit_left_and_the_target_on_the_right() {
        let mut target = card("结果集", 2);
        target.result_set = true;
        let canvas = LineageCanvasView {
            cards: vec![card("a", 2), card("b", 1), target],
            edges: vec![
                TableEdgeView {
                    from: 0,
                    to: 2,
                    written: false,
                },
                TableEdgeView {
                    from: 1,
                    to: 2,
                    written: false,
                },
            ],
            target: 2,
        };
        let metrics = Metrics::base();
        let closed = HashSet::new();
        let Layout { cards, edges, .. } = layout(&canvas, &closed, &metrics);

        assert!(cards[0].x < cards[2].x && cards[1].x < cards[2].x, "来源在左：{cards:?}");
        assert_eq!(edges.len(), 2);
        for card_box in &cards {
            assert_eq!(card_box.height, metrics.header, "收起只有头高");
            assert!(card_box.fields.is_empty());
        }
    }

    /// 展开后卡片按字段行数长高，行位置逐行下移；两行行（带表达式）比一行高
    #[test]
    fn expanding_a_card_adds_its_rows() {
        let mut target = card("结果集", 2);
        target.result_set = true;
        target.fields[1].expression = "SUM(x) OVER (…)".to_string();
        let canvas = LineageCanvasView {
            cards: vec![target],
            edges: Vec::new(),
            target: 0,
        };
        let metrics = Metrics::base();
        let open: HashSet<usize> = [0].into_iter().collect();
        let Layout { cards, .. } = layout(&canvas, &open, &metrics);

        let card_box = &cards[0];
        assert_eq!(card_box.fields.len(), 2);
        assert_eq!(card_box.fields[0].y, metrics.header);
        assert_eq!(card_box.fields[1].y, metrics.header + metrics.row);
        assert_eq!(card_box.fields[1].height, metrics.row_tall);
        assert_eq!(
            card_box.height,
            metrics.header + metrics.row + metrics.row_tall
        );
    }

    /// 没有字段的卡展开后补一行说明，高度不至于塌成只有头
    #[test]
    fn an_empty_card_expands_to_its_note_row() {
        let mut blind = card("blind", 0);
        blind.note = Some("会话目录里没有这张表".to_string());
        let canvas = LineageCanvasView {
            cards: vec![blind],
            edges: Vec::new(),
            target: 0,
        };
        let metrics = Metrics::base();
        let open: HashSet<usize> = [0].into_iter().collect();
        let Layout { cards, .. } = layout(&canvas, &open, &metrics);

        let note_row = cards[0].note_row.expect("说明行");
        assert_eq!(note_row.y, metrics.header);
        assert_eq!(cards[0].height, metrics.header + metrics.row_tall);
    }

    /// 卡片不放上限：300 个字段也照排（高度 = 头 + 300 行）
    #[test]
    fn a_wide_schema_is_not_truncated() {
        let canvas = LineageCanvasView {
            cards: vec![card("wide", 300)],
            edges: Vec::new(),
            target: 0,
        };
        let metrics = Metrics::base();
        let open: HashSet<usize> = [0].into_iter().collect();
        let Layout { cards, height, .. } = layout(&canvas, &open, &metrics);
        assert_eq!(cards[0].fields.len(), 300);
        assert!(height > 300.0 * metrics.row);
    }
}
