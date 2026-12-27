// 责任: 血缘**画板**的原生绘制——表卡片（统一组件）+ 字段行（可展开）+ 表级折线（分通道走线）。
//
// 不拆理由: 布局、折线、卡片头与字段行是同一套度量（`Metrics`）下的四件事，
// 拆开就要把度量与坐标口径在文件之间来回传；纯函数 [`layout`] 可单测，渲染只读。
//
// 边界：
//   - **一个表组件**：源表 / CTE / 结果集同一套卡片（同一条头、同一套字段行、同一个圆角边框），
//     差别只有两处数据：头左侧 2px 的类别色条、头右侧的类别小字（源表 / CTE / 不落库）。
//   - 卡片收起 = 表级血缘，展开 = 看字段（单画布，没有「表级 / 列级」两个 tab）；
//   - 高亮两态：卡片展开时描字段行，卡片收起时高亮卡片头的表名（用户裁决）；
//   - 字段行最多两行：字段名 + 表达式小字；行内**不写**所属卡片名（卡片头已经写了）；
//   - 坐标只由（层号 = 最长路径深度，同层序号）算出：同样的图每次排出来一模一样，
//     没有力导向、不会被拖动打乱；
//   - **缩放是重排式**：`Metrics` 整体乘 zoom，字号/卡宽/行高/间距一起变，滚动条量的是真实像素，
//     不做 transform 放大（那样字会糊）；
//   - 图的规模不设上限：几百个字段也照画，滚动交给外层；这里只负责把内容排开；
//   - 颜色全取 `cx.theme().colors.*`，尺寸按主题字号派生（`rems` 口径），不硬编码。
//
// 折线/虚线/箭头复用 `sql_lineage_graph` 里的三个纯函数（同源画法，避免两套节奏）。

use std::collections::{HashMap, HashSet};

use editor_model::sql_panel::{ChainStepView, ColumnChainView, LineageCanvasView, LineageCardView};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::LINEAGE_EDGE_WIDTH;
use super::sql_lineage_graph::{arrowhead, dash_polyline, polyline};

/// 度量：rem 倍率（× 主题字号）。字号 16px 时 → 卡宽 208、头高 36、行高 24 / 36
const CARD_WIDTH: f32 = 13.0;
const HEADER_HEIGHT: f32 = 2.25;
const ROW_HEIGHT: f32 = 1.5;
/// 带表达式小字的行（两行）
const ROW_TALL: f32 = 2.25;
const H_GAP: f32 = 3.5;
const V_GAP: f32 = 1.5;
const PADDING: f32 = 1.0;
/// 同一列间空隙里并联几条走线时，相邻通道的间距（rem）
const LANE_STEP: f32 = 0.375;

/// 缩放范围（重排式：50% – 200%）
pub const ZOOM_MIN: f32 = 0.5;
pub const ZOOM_MAX: f32 = 2.0;

/// 虚线节奏（px）：6 画 4 空，与列血缘图同口径
const DASH_ON: f32 = 6.0;
const DASH_OFF: f32 = 4.0;
/// 字段级虚线比表级实线粗半档：同样的图里它要"跳出来"又不抢卡片的边框
const FIELD_EDGE_WIDTH: Pixels = px(2.0);

/// 拖动一张卡片的 payload：窗口侧按它记这张卡的手工偏移
///
/// 为什么 payload 只带下标：偏移是**窗口级**的一次性状态（关窗即弃），
/// 画板只负责画「按偏移排出来的位置」，不持有它。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardDrag {
    pub index: usize,
}

/// 拖动跟手用的空视图（GPUI 要求 `on_drag` 产出一个实体）
pub struct CardDragGhost;

impl Render for CardDragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// 卡片的类别：同一个组件、三种数据
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardKind {
    /// 会话目录里的真表 / 语句里读到的表
    Source,
    /// 语句内定义的 CTE（临时结果集）
    Cte,
    /// 最终结果集（不落库）
    Result,
}

impl CardKind {
    pub fn of(card: &LineageCardView) -> Self {
        if card.result_set {
            Self::Result
        } else if card.cte {
            Self::Cte
        } else {
            Self::Source
        }
    }

    /// 头右侧的类别小字（一行，不抢名字的位置）
    pub fn label(self) -> &'static str {
        match self {
            Self::Source => "源表",
            Self::Cte => "CTE",
            Self::Result => "不落库",
        }
    }
}

/// 一套像素度量（自主题字号 × 缩放派生，或单测用基线）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub card_width: f32,
    pub header: f32,
    pub row: f32,
    pub row_tall: f32,
    pub h_gap: f32,
    pub v_gap: f32,
    pub padding: f32,
    pub lane_step: f32,
}

impl Metrics {
    pub fn for_theme(cx: &App) -> Self {
        Self::zoomed(cx, 1.0)
    }

    /// 主题字号 × 缩放（重排式：所有度量一起缩）
    pub fn zoomed(cx: &App, zoom: f32) -> Self {
        Self::at(f32::from(cx.theme().font_size), zoom)
    }

    /// 无主题环境（单测）的基线
    pub fn base() -> Self {
        Self::at(16.0, 1.0)
    }

    fn at(base: f32, zoom: f32) -> Self {
        let unit = base * zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        Self {
            card_width: CARD_WIDTH * unit,
            header: HEADER_HEIGHT * unit,
            row: ROW_HEIGHT * unit,
            row_tall: ROW_TALL * unit,
            h_gap: H_GAP * unit,
            v_gap: V_GAP * unit,
            padding: PADDING * unit,
            lane_step: LANE_STEP * unit,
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
    /// 层号（0 = 最左的来源列）；`layout` 之外也想知道"这张卡在第几列"
    pub depth: usize,
}

/// 布局结果：内容尺寸 + 每张卡片 + 每条边的折线顶点
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    pub cards: Vec<CardBox>,
    pub edges: Vec<Vec<(f32, f32)>>,
    /// 列数（= 最大层深 + 1），滚动与"适应窗口"按它估宽
    pub columns: usize,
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
///
/// 列 = 最长路径深度（多级 CTE 依次往右），同层纵向按上游中心排序后居中摆放。
///
/// 跨列的边（`customer_sales → 结果集` 这种跳过中间一列的）走画板顶部的**走廊**：
/// 走廊占的高度按这类边的条数预留，卡片整体下移——横段不压任何卡片。
pub fn layout(canvas: &LineageCanvasView, open: &HashSet<usize>, metrics: &Metrics) -> Layout {
    layout_with(canvas, open, metrics, &HashMap::new())
}

/// 带**手工偏移**的布局：拖动过的卡片按 `(dx, dy)` 挪开，边跟着卡片走
///
/// 偏移只叠在自动位置上（层号算出的基础坐标不动），所以「重置布局」= 清空偏移；
/// 负向拖动被夹在 0 以上，避免卡片被拖进看不见的空白里。
pub fn layout_with(
    canvas: &LineageCanvasView,
    open: &HashSet<usize>,
    metrics: &Metrics,
    offsets: &HashMap<usize, (f32, f32)>,
) -> Layout {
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

    // 走廊：跨列边一条一条排开，全部落在卡片上方
    let corridor_count = long_edges(canvas, &depths).len();
    let corridor_room = if corridor_count == 0 {
        0.0
    } else {
        (corridor_count as f32 + 1.0) * metrics.lane_step
    };

    let width = metrics.padding * 2.0
        + (max_depth as f32 + 1.0) * metrics.card_width
        + max_depth as f32 * metrics.h_gap;
    let height = metrics.padding * 2.0 + corridor_room + tallest;

    let mut cards = vec![
        CardBox {
            x: 0.0,
            y: 0.0,
            width: metrics.card_width,
            height: metrics.header,
            header: metrics.header,
            fields: Vec::new(),
            note_row: None,
            depth: 0,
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
        let top = metrics.padding + corridor_room + (tallest - column_heights[depth]) / 2.0;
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
            // 自动位置 + 手工偏移（拖动过的卡片）；负向夹到 0，别把卡拖出可见区
            let (dx, dy) = offsets.get(&index).copied().unwrap_or((0.0, 0.0));
            cards[index] = CardBox {
                x: (metrics.padding + depth as f32 * (metrics.card_width + metrics.h_gap) + dx)
                    .max(0.0),
                y: (y + dy).max(0.0),
                width: metrics.card_width,
                height: heights[index],
                header: metrics.header,
                fields,
                note_row,
                depth,
            };
            y += heights[index] + metrics.v_gap;
        }
    }

    // 拖开之后内容可能比自动布局更大：滚动区按实际占位给尺寸
    let width = cards.iter().fold(width, |width, card| {
        width.max(card.x + card.width + metrics.padding)
    });
    let height = cards.iter().fold(height, |height, card| {
        height.max(card.y + card.height + metrics.padding)
    });

    let edges = route_edges(canvas, &cards, &depths, metrics);

    Layout {
        width,
        height,
        cards,
        edges,
        columns: max_depth + 1,
    }
}

/// 把每条边折成"从来源右缘 → 列间通道 → 目标左缘"的正交折线
///
/// 三种走法：
///   - 同一水平线：一根横线，不占通道；
///   - **相邻列**：竖向段落在两列的空隙里，同一空隙多条边分通道（不重合）；
///   - **跨列**（`customer_sales → 结果集` 跳过 `region_rank` 那种）：从来源出口空隙上行到
///     卡片上方的**走廊**、横着跨过中间列、再从目标入口空隙下行——横段永远在卡片之外，
///     不会出现上一版"虚线绕一大圈压住中间卡片"的样子。
fn route_edges(
    canvas: &LineageCanvasView,
    cards: &[CardBox],
    depths: &[usize],
    metrics: &Metrics,
) -> Vec<Vec<(f32, f32)>> {
    // 先分组：同一空隙里的边按起点高低排通道
    let mut short_gaps: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut long_out: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut long_in: HashMap<usize, Vec<usize>> = HashMap::new();
    for (index, edge) in canvas.edges.iter().enumerate() {
        let (Some(from), Some(to)) = (cards.get(edge.from), cards.get(edge.to)) else {
            continue;
        };
        let (depth_from, depth_to) = (depths[edge.from], depths[edge.to]);
        // 跨列的边一律走走廊：哪怕两端卡片正好同高，直线也会从中间那列卡片身上穿过去
        if depth_to > depth_from + 1 {
            long_out.entry(depth_from).or_default().push(index);
            long_in.entry(depth_to - 1).or_default().push(index);
            continue;
        }
        if (from.y + from.header / 2.0 - (to.y + to.header / 2.0)).abs() < 0.5 {
            continue; // 相邻列且同一水平线：一根横线，不占通道
        }
        short_gaps
            .entry(depth_from.min(depth_to))
            .or_default()
            .push(index);
    }

    let mut lanes: HashMap<usize, f32> = HashMap::new();
    for (gap, members) in &short_gaps {
        lanes.extend(assign_lanes(members, canvas, cards, metrics, *gap, true));
    }
    let mut out_lanes: HashMap<usize, f32> = HashMap::new();
    for (gap, members) in &long_out {
        out_lanes.extend(assign_lanes(members, canvas, cards, metrics, *gap, true));
    }
    let mut in_lanes: HashMap<usize, f32> = HashMap::new();
    for (gap, members) in &long_in {
        in_lanes.extend(assign_lanes(members, canvas, cards, metrics, *gap, false));
    }

    // 走廊 y：一条边一条，全部在卡片上方（`layout` 已按条数预留高度）
    let corridor_y: HashMap<usize, f32> = long_edges(canvas, depths)
        .iter()
        .enumerate()
        .map(|(order, index)| {
            (
                *index,
                metrics.padding + (order as f32 + 0.5) * metrics.lane_step,
            )
        })
        .collect();

    let mut edges = Vec::with_capacity(canvas.edges.len());
    for (index, edge) in canvas.edges.iter().enumerate() {
        let (Some(from), Some(to)) = (cards.get(edge.from), cards.get(edge.to)) else {
            continue;
        };
        // 来源在左、目标在右：从来源右缘连到目标左缘（反向的图也照此对称处理）
        let forward = from.x <= to.x;
        let (start_x, end_x) = if forward {
            (from.x + from.width, to.x)
        } else {
            (from.x, to.x + to.width)
        };
        let from_y = from.y + from.header / 2.0;
        let to_y = to.y + to.header / 2.0;
        // 跨列：出口空隙上行 → 走廊横穿 → 入口空隙下行
        if let (Some(&out_x), Some(&in_x), Some(&mid_y)) = (
            out_lanes.get(&index),
            in_lanes.get(&index),
            corridor_y.get(&index),
        ) {
            let (out_lo, out_hi) = if forward {
                (start_x, start_x + metrics.h_gap)
            } else {
                (start_x - metrics.h_gap, start_x)
            };
            let (in_lo, in_hi) = if forward {
                (end_x - metrics.h_gap, end_x)
            } else {
                (end_x, end_x + metrics.h_gap)
            };
            let out_x = out_x.clamp(out_lo.min(out_hi), out_lo.max(out_hi));
            let in_x = in_x.clamp(in_lo.min(in_hi), in_lo.max(in_hi));
            edges.push(vec![
                (start_x, from_y),
                (out_x, from_y),
                (out_x, mid_y),
                (in_x, mid_y),
                (in_x, to_y),
                (end_x, to_y),
            ]);
            continue;
        }
        if (from_y - to_y).abs() < 0.5 {
            edges.push(vec![(start_x, from_y), (end_x, to_y)]);
            continue;
        }
        let x = lanes
            .get(&index)
            .copied()
            .unwrap_or((start_x + end_x) / 2.0);
        let x = if forward {
            x.clamp(start_x, end_x.max(start_x))
        } else {
            x.clamp(end_x, start_x.max(end_x))
        };
        edges.push(vec![
            (start_x, from_y),
            (x, from_y),
            (x, to_y),
            (end_x, to_y),
        ]);
    }
    edges
}

/// 一条空隙里的通道分配：按纵向顺序排开，通道总宽不超过空隙的 80%
fn assign_lanes(
    members: &[usize],
    canvas: &LineageCanvasView,
    cards: &[CardBox],
    metrics: &Metrics,
    gap: usize,
    by_source: bool,
) -> HashMap<usize, f32> {
    let mut members: Vec<usize> = members.to_vec();
    members.sort_by(|a, b| {
        let (left, right) = (&canvas.edges[*a], &canvas.edges[*b]);
        let (ya, yb) = if by_source {
            (cards[left.from].y, cards[right.from].y)
        } else {
            (cards[left.to].y, cards[right.to].y)
        };
        ya.partial_cmp(&yb).unwrap_or(std::cmp::Ordering::Equal)
    });
    let center = metrics.padding
        + gap as f32 * (metrics.card_width + metrics.h_gap)
        + metrics.card_width
        + metrics.h_gap / 2.0;
    let count = members.len() as f32;
    let step = metrics
        .lane_step
        .min(metrics.h_gap * 0.8 / count.max(1.0))
        .max(1.0);
    members
        .iter()
        .enumerate()
        .map(|(order, index)| {
            let offset = (order as f32 - (count - 1.0) / 2.0) * step;
            (*index, center + offset)
        })
        .collect()
}

/// 跨列的边（层深差 > 1）：这类边的横段要走顶部走廊
fn long_edges(canvas: &LineageCanvasView, depths: &[usize]) -> Vec<usize> {
    canvas
        .edges
        .iter()
        .enumerate()
        .filter(|(_, edge)| {
            edge.from < depths.len()
                && edge.to < depths.len()
                && depths[edge.to] > depths[edge.from] + 1
        })
        .map(|(index, _)| index)
        .collect()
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
/// 两种线型（用户裁决，2026-12-04）：
///   - **表级一律实线**：源表 / CTE / 虚拟「结果集」之间的边形状完全一致，"这不是一张真表"
///     由卡片头的类别小字（不落库）+ 色条表达；早先用虚线区分结果集，整图看着像四处断链，已废。
///   - **字段级一律虚线，且只在选中字段时才画**：选中某列后，把这一列上游的每一跳用虚线连起来
///     （穿透 CTE），同时把表级实线降一档颜色（`muted_foreground` → `border`），主次分明；
///     没选字段时一条虚线都不出现。
///
/// `picked` 是当前选中的 (卡片下标, 字段下标)：卡片展开时描那一行，卡片收起时高亮卡片头。
pub fn render(
    board: &LineageCanvasView,
    layout: &Layout,
    open: &HashSet<usize>,
    picked: Option<(usize, usize)>,
    chain: Option<&ColumnChainView>,
    cx: &App,
    on_toggle: impl Fn(usize, &mut Window, &mut App) + 'static,
    on_pick: impl Fn(usize, usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let theme = cx.theme();
    let picked_active = picked.is_some();
    // 选中字段时表线退一档（`border` 比 `muted_foreground` 更弱），虚线才是主角
    let table_color = if picked_active {
        theme.colors.border
    } else {
        theme.colors.muted_foreground
    };
    let chain_color = theme.colors.primary;

    let table_edges: Vec<Vec<(f32, f32)>> = layout.edges.clone();
    let field_edges: Vec<Vec<(f32, f32)>> = match (chain, picked_active) {
        (Some(chain), true) => field_chain_segments(chain, board, layout, open),
        _ => Vec::new(),
    };

    let lines = canvas(
        move |_bounds, _window, _cx| {},
        move |bounds, _state, window, _cx| {
            // `paint_path` 吃窗口坐标；布局是画布局部坐标，必须补 bounds 原点
            let dx = f32::from(bounds.origin.x);
            let dy = f32::from(bounds.origin.y);
            // 表级实线在下
            for points in &table_edges {
                if let Some(path) = polyline(points, dx, dy, LINEAGE_EDGE_WIDTH) {
                    window.paint_path(path, table_color);
                }
                if let Some(head) = arrowhead(points, dx, dy, LINEAGE_EDGE_WIDTH) {
                    window.paint_path(head, table_color);
                }
            }
            // 字段级虚线在上（只在选中列时才有）
            for points in &field_edges {
                for (start, end) in dash_polyline(points, DASH_ON, DASH_OFF) {
                    if let Some(path) = polyline(&[start, end], dx, dy, FIELD_EDGE_WIDTH) {
                        window.paint_path(path, chain_color);
                    }
                }
                if let Some(head) = arrowhead(points, dx, dy, FIELD_EDGE_WIDTH) {
                    window.paint_path(head, chain_color);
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

/// 字段级链条的折线：把「当前列」上下游的每一跳折成一条线（只在选中字段时才算）
///
/// 节点落到哪个锚点靠 `card` 名字 + 字段名解析：卡片展开且对得上字段行 → 行中心；
/// 卡片收起 / 对不上（表达式节、`SELECT *` 没列）→ 卡片头中心（与"高亮表名"同一口径）。
fn field_chain_segments(
    chain: &ColumnChainView,
    board: &LineageCanvasView,
    layout: &Layout,
    open: &HashSet<usize>,
) -> Vec<Vec<(f32, f32)>> {
    let gap = column_gap(layout);
    let top = layout
        .cards
        .iter()
        .map(|card| card.y)
        .fold(f32::INFINITY, f32::min)
        - gap / 2.0;
    let mut out = Vec::new();
    collect_links(&chain.root, board, layout, open, gap, top, &mut out);
    out
}

fn collect_links(
    step: &ChainStepView,
    board: &LineageCanvasView,
    layout: &Layout,
    open: &HashSet<usize>,
    gap: f32,
    top: f32,
    out: &mut Vec<Vec<(f32, f32)>>,
) {
    let parent = anchor_of(step, board, layout, open);
    for child in &step.children {
        if let (Some(parent), Some(child)) = (parent, anchor_of(child, board, layout, open)) {
            // 同一张卡里的上下两跳不画：线会压在卡身上，反而看不清
            if parent.card != child.card {
                out.push(link(child, parent, gap, top));
            }
        }
        collect_links(child, board, layout, open, gap, top, out);
    }
}

/// 一跳的锚点：哪张卡、行中心 y、左右缘 x、层号
#[derive(Debug, Clone, Copy, PartialEq)]
struct Anchor {
    card: usize,
    y: f32,
    left: f32,
    right: f32,
    depth: usize,
}

fn anchor_of(
    step: &ChainStepView,
    board: &LineageCanvasView,
    layout: &Layout,
    open: &HashSet<usize>,
) -> Option<Anchor> {
    let name = step.card.as_deref()?;
    let card = board.cards.iter().position(|card| card.name == name)?;
    let card_box = layout.cards.get(card)?;
    let header_y = card_box.y + card_box.header / 2.0;
    let y = if open.contains(&card) {
        row_of(&board.cards[card], card_box, step)
            .map(|row| card_box.y + row.y + row.height / 2.0)
            .unwrap_or(header_y)
    } else {
        header_y
    };
    Some(Anchor {
        card,
        y,
        left: card_box.x,
        right: card_box.x + card_box.width,
        depth: card_box.depth,
    })
}

/// 这一跳对得上卡片里的哪一行：先按字段名，再按表达式原文（`CASE …` / `SUM(…) OVER …` 这类节）
fn row_of(card: &LineageCardView, card_box: &CardBox, step: &ChainStepView) -> Option<FieldBox> {
    // 展开的空卡只有一行说明，没有字段行可对
    if card_box.fields.len() != card.fields.len() {
        return None;
    }
    if let Some(index) = card
        .fields
        .iter()
        .position(|field| field.name == step.label)
    {
        return card_box.fields.get(index).copied();
    }
    let expression = step.expression.as_deref()?;
    let index = card
        .fields
        .iter()
        .position(|field| field.expression == expression)?;
    card_box.fields.get(index).copied()
}

/// 两跳之间的折线：相邻列走列间空隙的 S 形；跨列走卡片上方走廊（不从卡身上穿过去）
fn link(child: Anchor, parent: Anchor, gap: f32, top: f32) -> Vec<(f32, f32)> {
    if parent.depth == child.depth + 1 {
        if (child.y - parent.y).abs() < 0.25 {
            return vec![(child.right, child.y), (parent.left, parent.y)];
        }
        let mid = (child.right + parent.left) / 2.0;
        return vec![
            (child.right, child.y),
            (mid, child.y),
            (mid, parent.y),
            (parent.left, parent.y),
        ];
    }
    // 跨列：出右缘进空隙 → 上行到走廊 → 横穿 → 目标列左侧空隙下行 → 进目标左缘
    let out_x = child.right + gap / 2.0;
    let in_x = parent.left - gap / 2.0;
    vec![
        (child.right, child.y),
        (out_x, child.y),
        (out_x, top),
        (in_x, top),
        (in_x, parent.y),
        (parent.left, parent.y),
    ]
}

/// 列间空隙宽度（相邻两层卡片的 x 差推出；只有一列时给个 rem 级兜底）
fn column_gap(layout: &Layout) -> f32 {
    let mut spans: HashMap<usize, (f32, f32)> = HashMap::new();
    for card in &layout.cards {
        let span = spans
            .entry(card.depth)
            .or_insert((f32::INFINITY, f32::NEG_INFINITY));
        span.0 = span.0.min(card.x);
        span.1 = span.1.max(card.x + card.width);
    }
    let mut depths: Vec<usize> = spans.keys().copied().collect();
    depths.sort_unstable();
    for pair in depths.windows(2) {
        let (_, prev_right) = spans[&pair[0]];
        let (next_left, _) = spans[&pair[1]];
        let gap = next_left - prev_right;
        if gap > 0.0 {
            return gap;
        }
    }
    14.0
}

/// 一张表卡片：头（类别色条 + 表名 + 类别小字 + 字段数）+ 展开后的字段行
///
/// 源表 / CTE / 结果集走**同一份**代码：类别只影响色条颜色与那三个字。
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
    let kind = CardKind::of(card);
    let accent = match kind {
        CardKind::Source => theme.colors.info,
        CardKind::Cte => theme.colors.accent,
        CardKind::Result => theme.colors.primary,
    };
    // 收起 + 选中这张卡片上的字段：高亮表名（用户裁决的第二种高亮态）
    let head_hit = !open && picked.map(|(card_index, _)| card_index) == Some(index);
    let border = if head_hit {
        theme.colors.primary
    } else if kind == CardKind::Result {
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
        .h_flex()
        .gap_1p5()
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
        // 卡片可拖：拖动只改这一扇窗口里的偏移（表级 / 字段级都能拖，收起也拖得动）
        .on_drag(CardDrag { index }, |_, _, _, cx| cx.new(|_| CardDragGhost))
        // 类别色条：三种卡片唯一的形状差别
        .child(div().w(FIELD_EDGE_WIDTH).h_full().flex_none().bg(accent))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pl_1()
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
                .child(SharedString::from(kind.label())),
        )
        .child(
            div()
                .flex_none()
                .pr_2()
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(if has_fields {
                    format!("{}", card.fields.len())
                } else {
                    "字段未知".to_string()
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
            .when(hit, |row| row.border_l_2().border_color(accent))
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
    use super::{CardKind, Layout, Metrics, field_chain_segments, layout};
    use editor_model::sql_panel::{
        ChainStepView, ColumnChainView, LineageCanvasView, LineageCardView, LineageFieldView,
        TableEdgeView,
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

        assert!(
            cards[0].x < cards[2].x && cards[1].x < cards[2].x,
            "来源在左：{cards:?}"
        );
        assert_eq!(edges.len(), 2);
        for card_box in &cards {
            assert_eq!(card_box.height, metrics.header, "收起只有头高");
            assert!(card_box.fields.is_empty());
        }
    }

    /// 多级 CTE：c1 → c2 → c3 → 结果集，按最长路径一列一列往右
    #[test]
    fn a_cte_chain_gets_one_column_per_hop() {
        let mut target = card("结果集", 1);
        target.result_set = true;
        let mut c2 = card("c2", 1);
        c2.cte = true;
        let mut c3 = card("c3", 1);
        c3.cte = true;
        let canvas = LineageCanvasView {
            cards: vec![card("c1", 1), c2, c3, target],
            edges: vec![
                TableEdgeView {
                    from: 0,
                    to: 1,
                    written: false,
                },
                TableEdgeView {
                    from: 1,
                    to: 2,
                    written: false,
                },
                TableEdgeView {
                    from: 2,
                    to: 3,
                    written: false,
                },
            ],
            target: 3,
        };
        let metrics = Metrics::base();
        let Layout { cards, columns, .. } = layout(&canvas, &HashSet::new(), &metrics);
        assert_eq!(columns, 4);
        let xs: Vec<f32> = cards.iter().map(|c| c.x).collect();
        assert!(xs.windows(2).all(|w| w[0] < w[1]), "逐级往右：{xs:?}");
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

    /// 缩放是重排式：50% 的一切度量都是 100% 的一半
    #[test]
    fn zoom_scales_every_metric() {
        let full = Metrics::at(16.0, 1.0);
        let half = Metrics::at(16.0, 0.5);
        assert!((half.card_width - full.card_width / 2.0).abs() < 0.01);
        assert!((half.row - full.row / 2.0).abs() < 0.01);
        assert!((half.h_gap - full.h_gap / 2.0).abs() < 0.01);
    }

    /// 两条同列空隙的边不能共用一根竖线（否则看起来像一根，箭头也叠在一起）
    #[test]
    fn parallel_edges_get_separate_lanes() {
        let big = card("big", 6);
        let mut target = card("结果集", 1);
        target.result_set = true;
        let canvas = LineageCanvasView {
            cards: vec![card("a", 0), card("b", 0), target],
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
        let _ = big;
        let metrics = Metrics::base();
        let Layout { edges, .. } = layout(&canvas, &HashSet::new(), &metrics);
        // 折线 = [起点, (通道, from_y), (通道, to_y), 终点]；通道 x 是第二点的横坐标
        let lanes: Vec<f32> = edges.iter().map(|points| points[1].0).collect();
        assert_eq!(lanes.len(), 2);
        assert!((lanes[0] - lanes[1]).abs() > 1.0, "通道要分开：{lanes:?}");
    }

    /// 跨列的边（跳一列）走卡片上方的走廊：横段在最高卡片之上，不压中间卡片
    #[test]
    fn a_skipping_edge_travels_above_every_card() {
        let mut target = card("结果集", 1);
        target.result_set = true;
        let mut cte = card("customer_sales", 2);
        cte.cte = true;
        let mut region = card("region_rank", 1);
        region.cte = true;
        let canvas = LineageCanvasView {
            cards: vec![card("customers", 1), card("sales", 1), cte, region, target],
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
                TableEdgeView {
                    from: 2,
                    to: 3,
                    written: false,
                },
                // customer_sales → 结果集：跳过 region_rank 那一列
                TableEdgeView {
                    from: 2,
                    to: 4,
                    written: false,
                },
                TableEdgeView {
                    from: 3,
                    to: 4,
                    written: false,
                },
            ],
            target: 4,
        };
        let metrics = Metrics::base();
        let Layout {
            cards,
            edges,
            columns,
            height,
            ..
        } = layout(&canvas, &HashSet::new(), &metrics);
        assert_eq!(columns, 4);
        let top = cards.iter().map(|c| c.y).fold(f32::MAX, f32::min);
        let skipping = &edges[3];
        assert_eq!(skipping.len(), 6, "跨列边是 6 个折点：{skipping:?}");
        assert!(
            skipping[2].1 < top,
            "走廊在最高卡片之上：{} < {top}",
            skipping[2].1
        );
        // 预留的走廊高度不浪费：卡片整体下移后仍完整落在画板内
        let bottom = cards.iter().map(|c| c.y + c.height).fold(0.0_f32, f32::max);
        assert!((height - bottom - metrics.padding).abs() < 0.01);
    }

    /// 三种卡片走同一个组件：类别只由数据决定
    #[test]
    fn card_kind_comes_from_the_data() {
        let source = card("t", 1);
        let mut cte = card("c", 1);
        cte.cte = true;
        let mut result = card("结果集", 1);
        result.result_set = true;
        assert_eq!(CardKind::of(&source), CardKind::Source);
        assert_eq!(CardKind::of(&cte), CardKind::Cte);
        assert_eq!(CardKind::of(&result), CardKind::Result);
        assert_eq!(CardKind::Result.label(), "不落库");
    }

    /// 链条树的一节（测试用最小构造）
    fn step(label: &str, card: &str, children: Vec<ChainStepView>) -> ChainStepView {
        ChainStepView {
            label: label.to_string(),
            card: Some(card.to_string()),
            note: None,
            expression: None,
            stop: None,
            children,
        }
    }

    /// 表卡片 + 末端结果集卡片，一条边
    fn two_card_board() -> LineageCanvasView {
        let mut target = card("结果集", 1);
        target.result_set = true;
        LineageCanvasView {
            cards: vec![card("sales", 2), target],
            edges: vec![TableEdgeView {
                from: 0,
                to: 1,
                written: false,
            }],
            target: 1,
        }
    }

    /// 选中字段后：虚线从源卡片的**字段行中心**出发，落到结果集**字段行中心**
    #[test]
    fn a_field_chain_links_the_two_row_centers() {
        let board = two_card_board();
        let metrics = Metrics::base();
        let open: HashSet<usize> = [0, 1].into_iter().collect();
        let layout = layout(&board, &open, &metrics);
        let chain = ColumnChainView {
            column: "c0".to_string(),
            root: step("c0", "结果集", vec![step("c0", "sales", Vec::new())]),
            hops: 1,
            notes: Vec::new(),
        };

        let segments = field_chain_segments(&chain, &board, &layout, &open);
        assert_eq!(segments.len(), 1, "一跳一条线");
        let line = &segments[0];
        let source = &layout.cards[0];
        let target = &layout.cards[1];
        let source_y = source.y + source.header + source.fields[0].height / 2.0;
        let target_y = target.y + target.header + target.fields[0].height / 2.0;
        assert!((line[0].0 - (source.x + source.width)).abs() < 0.01);
        assert!((line[0].1 - source_y).abs() < 0.01);
        let last = line.last().unwrap();
        assert!((last.0 - target.x).abs() < 0.01);
        assert!((last.1 - target_y).abs() < 0.01);
    }

    /// 卡片收起时对不上字段行：虚线退回**卡片头中心**（与"高亮表名"同一口径）
    #[test]
    fn a_collapsed_card_anchors_the_field_line_at_its_header() {
        let board = two_card_board();
        let metrics = Metrics::base();
        let closed: HashSet<usize> = HashSet::new();
        let layout = layout(&board, &closed, &metrics);
        let chain = ColumnChainView {
            column: "c0".to_string(),
            root: step("c0", "结果集", vec![step("c0", "sales", Vec::new())]),
            hops: 1,
            notes: Vec::new(),
        };

        let segments = field_chain_segments(&chain, &board, &layout, &closed);
        assert_eq!(segments.len(), 1);
        let line = &segments[0];
        let source_y = layout.cards[0].y + layout.cards[0].header / 2.0;
        let target_y = layout.cards[1].y + layout.cards[1].header / 2.0;
        assert!((line[0].1 - source_y).abs() < 0.01);
        assert!((line.last().unwrap().1 - target_y).abs() < 0.01);
    }

    /// 跨列的一跳（中间隔着别的卡片）走卡片上方走廊：横段在所有卡片之上
    #[test]
    fn a_skipping_field_hop_travels_above_every_card() {
        let mut middle = card("c2", 1);
        middle.cte = true;
        let mut target = card("结果集", 1);
        target.result_set = true;
        let board = LineageCanvasView {
            cards: vec![card("c1", 1), middle, target],
            edges: vec![
                TableEdgeView {
                    from: 0,
                    to: 1,
                    written: false,
                },
                TableEdgeView {
                    from: 1,
                    to: 2,
                    written: false,
                },
                // c1 的列直接进了结果集，中间跳过 c2 那一列
                TableEdgeView {
                    from: 0,
                    to: 2,
                    written: false,
                },
            ],
            target: 2,
        };
        let metrics = Metrics::base();
        let open: HashSet<usize> = [0, 1, 2].into_iter().collect();
        let layout = layout(&board, &open, &metrics);
        let chain = ColumnChainView {
            column: "c0".to_string(),
            root: step("c0", "结果集", vec![step("c0", "c1", Vec::new())]),
            hops: 1,
            notes: Vec::new(),
        };

        let segments = field_chain_segments(&chain, &board, &layout, &open);
        assert_eq!(segments.len(), 1);
        let line = &segments[0];
        assert_eq!(line.len(), 6, "跨列是 6 个折点：{line:?}");
        let top = layout.cards.iter().map(|c| c.y).fold(f32::MAX, f32::min);
        assert!(line[2].1 < top, "走廊在最高卡片之上：{} < {top}", line[2].1);
    }
}
