// 责任: 列血缘图的**原生绘制**——节点卡片（绝对定位）+ 正交折线（`canvas` 描边）。
//
// 不拆理由: 布局、折线/虚线切分、箭头与卡片是一套度量（`Metrics`）下的四件事，
// 拆开就要把度量与坐标口径在文件之间来回传；这里的纯函数已经能单测，规模还没到非拆不可。
//
// 边界：
//   - 语义图在 `editor-model`（`LineageGraphView`），**像素只在这里**：布局 [`layout`] 是纯函数，
//     不碰窗口、不碰主题，坐标可单测；渲染只读，不解析、不 I/O、不改状态（对话框每帧重跑，成本必须恒定）。
//   - 颜色全取 `cx.theme().colors.*`，尺寸全按主题字号派生（`rems` 口径），不硬编码。
//
// 画法与 `crates/database/src/er/view.rs` 同源（`canvas` + `PathBuilder::stroke` + `Window::paint_path`，
// 卡片层压在画布上）。ER 那份被 `er-view` feature 关着、且 `database` 在依赖方向上位于 `editor-ui`
// 之上，不能反向引用，所以这里重写一份 20 行的折线转换；ER 视图复工时两处应合并到共享绘制模块。

use editor_model::sql_panel::{LineageGraphView, LineageKind, LineageNodeView};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::LINEAGE_EDGE_WIDTH;

// 度量：rem 倍率（× 主题字号）。字号 16px 时 → 卡片 184×52、层距 28、行距 32、边距 16
const CARD_WIDTH: f32 = 11.5;
const CARD_HEIGHT: f32 = 3.25;
const H_GAP: f32 = 1.75;
const V_GAP: f32 = 2.0;
const PADDING: f32 = 1.0;

/// 虚线节奏（px）：6 画 4 空。固定像素而不是 rem——虚线只是「不落库」的形状标记，
/// 不承载阅读尺寸，随字号缩放反而在两种字号下节奏不一致
const DASH_ON: f32 = 6.0;
const DASH_OFF: f32 = 4.0;

/// 一套像素度量（自主题字号派生，或单测用基线）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub card_width: f32,
    pub card_height: f32,
    pub h_gap: f32,
    pub v_gap: f32,
    pub padding: f32,
}

impl Metrics {
    pub fn for_theme(cx: &App) -> Self {
        let base = f32::from(cx.theme().font_size);
        Self::scaled(base)
    }

    /// 无主题环境（单测）的基线
    pub fn base() -> Self {
        Self::scaled(16.0)
    }

    fn scaled(base: f32) -> Self {
        Self {
            card_width: CARD_WIDTH * base,
            card_height: CARD_HEIGHT * base,
            h_gap: H_GAP * base,
            v_gap: V_GAP * base,
            padding: PADDING * base,
        }
    }
}

/// 一个节点的矩形（左上角 + 尺寸）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// 布局结果：内容尺寸 + 每个节点的矩形 + 每条边的折线顶点
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    pub boxes: Vec<NodeBox>,
    pub edges: Vec<Vec<(f32, f32)>>,
}

/// 分层布局：输出列在最右，每深一跳往左一列（左 → 右的阅读方向是"从源头流向结果"）
pub fn layout(graph: &LineageGraphView, metrics: &Metrics) -> Layout {
    let depths = depths(graph);
    let max_depth = depths.iter().copied().max().unwrap_or(0);
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); max_depth + 1];
    for (index, depth) in depths.iter().enumerate() {
        layers[*depth].push(index);
    }

    let tallest = layers.iter().map(Vec::len).max().unwrap_or(0);
    let width = metrics.padding * 2.0
        + (max_depth as f32 + 1.0) * metrics.card_width
        + max_depth as f32 * metrics.h_gap;
    let height = metrics.padding * 2.0
        + tallest as f32 * metrics.card_height
        + tallest.saturating_sub(1) as f32 * metrics.v_gap;

    let mut boxes = vec![
        NodeBox {
            x: 0.0,
            y: 0.0,
            width: metrics.card_width,
            height: metrics.card_height,
        };
        graph.nodes.len()
    ];
    for (depth, layer) in layers.iter().enumerate() {
        // 同层按父节点（右邻列）的纵向中心排序：汇合处子节点贴在父节点附近，不会交叉
        let mut ordered: Vec<usize> = layer.clone();
        if depth > 0 {
            ordered.sort_by(|a, b| {
                let ka = parent_center(graph, &boxes, *a);
                let kb = parent_center(graph, &boxes, *b);
                ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
            });
        }
        let column_height = ordered.len() as f32 * metrics.card_height
            + ordered.len().saturating_sub(1) as f32 * metrics.v_gap;
        let top = (height - column_height) / 2.0;
        for (row, index) in ordered.iter().enumerate() {
            boxes[*index] = NodeBox {
                x: metrics.padding
                    + (max_depth - depth) as f32 * (metrics.card_width + metrics.h_gap),
                y: top + row as f32 * (metrics.card_height + metrics.v_gap),
                width: metrics.card_width,
                height: metrics.card_height,
            };
        }
    }

    let mut edges = Vec::with_capacity(graph.edges.len());
    for edge in &graph.edges {
        let (Some(from), Some(to)) = (boxes.get(edge.from), boxes.get(edge.to)) else {
            continue;
        };
        // 父（靠近输出列）在右：从父的左缘连到子的右缘
        let from_x = from.x;
        let from_y = from.y + from.height / 2.0;
        let to_x = to.x + to.width;
        let to_y = to.y + to.height / 2.0;
        if (from_y - to_y).abs() < 0.5 {
            edges.push(vec![(from_x, from_y), (to_x, to_y)]);
        } else {
            // 正交折线：从中线走，避免斜线穿过卡片
            let mid = (from_x + to_x) / 2.0;
            edges.push(vec![
                (from_x, from_y),
                (mid, from_y),
                (mid, to_y),
                (to_x, to_y),
            ]);
        }
    }

    Layout {
        width,
        height,
        boxes,
        edges,
    }
}

/// 节点的所有父节点（列在右侧）纵向中心均值；没有父节点时退化为 0（排最前）
fn parent_center(graph: &LineageGraphView, boxes: &[NodeBox], node: usize) -> f32 {
    let parents: Vec<usize> = graph
        .edges
        .iter()
        .filter(|edge| edge.to == node)
        .map(|edge| edge.from)
        .collect();
    if parents.is_empty() {
        return 0.0;
    }
    let sum: f32 = parents
        .iter()
        .filter_map(|parent| boxes.get(*parent))
        .map(|parent| parent.y + parent.height / 2.0)
        .sum();
    sum / parents.len() as f32
}

/// 节点层级（0 = 输出列）；沿边做松弛，图很小所以轮数有界
fn depths(graph: &LineageGraphView) -> Vec<usize> {
    let mut depths = vec![usize::MAX; graph.nodes.len()];
    if depths.is_empty() {
        return depths;
    }
    depths[0] = 0;
    for _ in 0..graph.nodes.len() {
        let mut changed = false;
        for edge in &graph.edges {
            if depths[edge.from] == usize::MAX {
                continue;
            }
            let candidate = depths[edge.from] + 1;
            if candidate < depths[edge.to] {
                depths[edge.to] = candidate;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    depths
        .into_iter()
        .map(|depth| if depth == usize::MAX { 0 } else { depth })
        .collect()
}

/// 画一张图（内容区按布局尺寸外扩，超出部分横向滚动）
pub fn render(graph: &LineageGraphView, layout: &Layout, cx: &App) -> impl IntoElement {
    // 连线取次级文字色：`border` 在浅色底上几乎看不见
    let edge_color = cx.theme().colors.muted_foreground;
    // 虚拟结果集（不落库）的边画虚线：形状差异是「这不是一张真实的表」的硬标记，
    // 颜色只是第二层（色弱 / 单色截图里也读得出）
    let virtual_nodes: Vec<usize> = graph
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.kind == LineageKind::ResultSet)
        .map(|(index, _)| index)
        .collect();
    let segments: Vec<(Vec<(f32, f32)>, bool)> = graph
        .edges
        .iter()
        .zip(layout.edges.iter())
        .map(|(edge, points)| {
            let dashed = virtual_nodes.contains(&edge.from) || virtual_nodes.contains(&edge.to);
            (points.clone(), dashed)
        })
        .collect();

    let lines = canvas(
        move |_bounds, _window, _cx| {},
        move |bounds, _state, window, _cx| {
            // `paint_path` 吃的是**窗口坐标**，布局算的是画布局部坐标；
            // 不补上 bounds 原点，线会整体漂到窗口左上角（实测过）。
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
                // 箭头方向 = 最后一跳的走向（父在右、子在左，所以箭头朝左指）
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
    for (index, (node, node_box)) in graph.nodes.iter().zip(layout.boxes.iter()).enumerate() {
        content = content.child(node_card(index, node, node_box, cx));
    }

    // 宽度取布局宽度并封顶：父容器是自适应宽度的对话框，`w_full` 会退回 0 宽
    div()
        .id("sql-lineage-graph")
        .w(px(layout.width.min(760.)))
        .overflow_scroll()
        .child(content)
}

/// 一张节点卡片（绝对定位到矩形；两行：名字 + 类别说明）
fn node_card(
    index: usize,
    node: &LineageNodeView,
    node_box: &NodeBox,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let accent = match node.kind {
        LineageKind::Output => theme.colors.primary,
        LineageKind::Expression => theme.colors.warning,
        LineageKind::Source => theme.colors.info,
        // CTE：中间集合，介于源表与目标之间——用 accent 与两侧都区分开
        LineageKind::Cte => theme.colors.accent,
        // 虚拟结果集：不真实存在的东西用「次要」色，不抢真表的注意力
        LineageKind::ResultSet => theme.colors.muted_foreground,
    };
    div()
        .id(SharedString::from(format!("lineage-node-{index}")))
        .absolute()
        .left(px(node_box.x))
        .top(px(node_box.y))
        .w(px(node_box.width))
        .h(px(node_box.height))
        .px_2()
        .py_1()
        .v_flex()
        .justify_center()
        .gap_1()
        .rounded_sm()
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.list)
        .child(
            div()
                .text_xs()
                .font_family(theme.mono_font_family.clone())
                .text_color(theme.colors.foreground)
                .text_ellipsis()
                .child(SharedString::from(node.label.clone())),
        )
        .child(
            div()
                .text_xs()
                .text_color(accent)
                .text_ellipsis()
                .child(SharedString::from(node.note.clone())),
        )
}

/// 折线 → 虚线短段（「画 `on` / 空 `off`」交替，跨顶点续走；纯函数可单测）
///
/// `PathBuilder` 在当前 vendor 里没有 `dash_array`，所以自己把折线切成小段直线再逐段描边：
/// 段数只与边长成正比，血缘图的边都很短，成本可以忽略。
pub(crate) fn dash_polyline(
    points: &[(f32, f32)],
    on: f32,
    off: f32,
) -> Vec<((f32, f32), (f32, f32))> {
    let mut segments = Vec::new();
    if points.len() < 2 || on <= 0.0 {
        return segments;
    }
    let mut drawing = true;
    let mut remaining = on;
    for pair in points.windows(2) {
        let (mut x, mut y) = pair[0];
        let (end_x, end_y) = pair[1];
        let (dx, dy) = (end_x - x, end_y - y);
        let length = (dx * dx + dy * dy).sqrt();
        if length <= f32::EPSILON {
            continue;
        }
        let (ux, uy) = (dx / length, dy / length);
        let mut walked = 0.0_f32;
        while walked < length - 1e-3 {
            let step = remaining.min(length - walked);
            let next = (x + ux * step, y + uy * step);
            if drawing {
                segments.push(((x, y), next));
            }
            x = next.0;
            y = next.1;
            walked += step;
            remaining -= step;
            if remaining <= 1e-3 {
                drawing = !drawing;
                remaining = if drawing { on } else { off };
            }
        }
    }
    segments
}

/// 折线顶点 → 描边路径（顶点先平移到画布原点；少于两点或 tessellation 失败 → `None`）
pub(crate) fn polyline(points: &[(f32, f32)], dx: f32, dy: f32, width: Pixels) -> Option<Path> {
    let first = points.first()?;
    let mut builder = PathBuilder::stroke(width);
    builder.move_to(point(px(first.0 + dx), px(first.1 + dy)));
    for p in &points[1..] {
        builder.line_to(point(px(p.0 + dx), px(p.1 + dy)));
    }
    builder.build().ok()
}

/// 箭头尖 → 两条回折短描边拼成的 “＜”（在末点，方向取最后一跳）
///
/// 用描边而不是填充路径：`paint_path` 对描边路径已实测可用，填充面要多验一次 API，
/// 而箭头只要读得出方向就够了。尺寸按 rem 口径折算（6px / 4px @ 16px 字号）。
pub(crate) fn arrowhead(points: &[(f32, f32)], dx: f32, dy: f32, width: Pixels) -> Option<Path> {
    let [a, tip, b] = arrow_points(points)?;
    let mut builder = PathBuilder::stroke(width);
    builder.move_to(point(px(a.0 + dx), px(a.1 + dy)));
    builder.line_to(point(px(tip.0 + dx), px(tip.1 + dy)));
    builder.line_to(point(px(b.0 + dx), px(b.1 + dy)));
    builder.build().ok()
}

/// 箭头的三个顶点（与像素无关，可单测）：左翼 → 尖端 → 右翼
fn arrow_points(points: &[(f32, f32)]) -> Option<[(f32, f32); 3]> {
    const LENGTH: f32 = 6.0;
    const SPREAD: f32 = 4.0;
    let tip = *points.last()?;
    let prev = *points.get(points.len().checked_sub(2)?)?;
    let (vx, vy) = (tip.0 - prev.0, tip.1 - prev.1);
    let len = (vx * vx + vy * vy).sqrt();
    if len < 0.5 {
        return None;
    }
    let (vx, vy) = (vx / len, vy / len);
    let base = (tip.0 - vx * LENGTH, tip.1 - vy * LENGTH);
    let normal = (-vy, vx);
    Some([
        (base.0 + normal.0 * SPREAD, base.1 + normal.1 * SPREAD),
        tip,
        (base.0 - normal.0 * SPREAD, base.1 - normal.1 * SPREAD),
    ])
}

#[cfg(test)]
mod tests {
    use super::{Layout, Metrics, NodeBox, dash_polyline, layout};
    use editor_model::sql_panel::{
        LineageEdgeView, LineageGraphView, LineageKind, LineageNodeView,
    };

    fn node(label: &str, kind: LineageKind) -> LineageNodeView {
        LineageNodeView {
            label: label.to_string(),
            note: "说明".to_string(),
            kind,
        }
    }

    /// 输出列在最右，源头依次向左；内容尺寸随层数增长
    #[test]
    fn the_output_column_sits_on_the_right_edge() {
        let graph = LineageGraphView {
            nodes: vec![
                node("total", LineageKind::Output),
                node("SUM", LineageKind::Expression),
                node("amount", LineageKind::Source),
            ],
            edges: vec![
                LineageEdgeView { from: 0, to: 1 },
                LineageEdgeView { from: 1, to: 2 },
            ],
        };
        let metrics = Metrics::base();
        let Layout {
            width,
            height,
            boxes,
            edges,
        } = layout(&graph, &metrics);

        assert_eq!(boxes.len(), 3);
        assert_eq!(edges.len(), 2, "一条边一条折线");
        assert!(
            boxes[0].x > boxes[1].x && boxes[1].x > boxes[2].x,
            "输出列在最右：{:?}",
            boxes
        );
        assert_eq!(
            width,
            metrics.padding * 2.0 + 3.0 * metrics.card_width + 2.0 * metrics.h_gap,
            "三列 + 两个层距"
        );
        assert!(height >= metrics.card_height + metrics.padding * 2.0);
        // 三行同高居中：单行每列都垂直居中
        let center = height / 2.0;
        for node_box in &boxes {
            assert!(
                (node_box.y + node_box.height / 2.0 - center).abs() < 0.5,
                "{node_box:?}"
            );
        }
    }

    /// 汇合：同一父节点的两条边都从父的左缘出发（不合并成一条）
    #[test]
    fn a_merge_keeps_two_edges_out_of_one_node() {
        let graph = LineageGraphView {
            nodes: vec![
                node("total", LineageKind::Output),
                node("amount", LineageKind::Source),
                node("qty", LineageKind::Source),
            ],
            edges: vec![
                LineageEdgeView { from: 0, to: 1 },
                LineageEdgeView { from: 0, to: 2 },
            ],
        };
        let metrics = Metrics::base();
        let Layout { boxes, edges, .. } = layout(&graph, &metrics);

        assert_eq!(edges.len(), 2);
        let left_of_root: Vec<f32> = edges.iter().map(|edge| edge[0].0).collect();
        assert_eq!(left_of_root[0], boxes[0].x);
        assert_eq!(left_of_root[1], boxes[0].x, "两条边都从父的左缘出发");
        assert_ne!(
            edges[0].last().map(|p| p.1),
            edges[1].last().map(|p| p.1),
            "两个源头落在不同行，终点 y 不同"
        );
    }

    /// 单节点：只有一张卡，没有边
    #[test]
    fn a_single_node_graph_has_no_edges() {
        let graph = LineageGraphView {
            nodes: vec![node("only", LineageKind::Output)],
            edges: Vec::new(),
        };
        let metrics = Metrics::base();
        let Layout {
            width,
            boxes,
            edges,
            ..
        } = layout(&graph, &metrics);
        assert_eq!(boxes.len(), 1);
        assert!(edges.is_empty());
        assert_eq!(width, metrics.padding * 2.0 + metrics.card_width);

        let NodeBox { x, y, .. } = boxes[0];
        assert_eq!(x, metrics.padding);
        assert_eq!(y, metrics.padding);
    }

    /// 箭头尖端落在连线终点，两翼回退 6px、上下各张开 4px，方向朝连线走向
    #[test]
    fn the_arrowhead_points_along_the_last_segment() {
        use super::arrow_points;

        // 父在右、子在左：最后一跳是从 x=100 走到 x=60，箭头应朝左
        let Some([left_wing, tip, right_wing]) = arrow_points(&[(100.0, 50.0), (60.0, 50.0)])
        else {
            panic!("非退化段必须产出箭头");
        };
        assert_eq!(tip, (60.0, 50.0), "尖端就是连线终点");
        assert!(
            (left_wing.0 - 66.0).abs() < 0.01,
            "两翼回退 6px：{}",
            left_wing.0
        );
        assert!((right_wing.0 - 66.0).abs() < 0.01);
        assert!(
            (left_wing.1 - 46.0).abs() < 0.01 && (right_wing.1 - 54.0).abs() < 0.01,
            "上下各张开 4px"
        );
        assert_eq!(left_wing.1 + right_wing.1, 100.0, "两翼关于连线对称");

        // 退化段（两点重合）不画箭头
        assert!(arrow_points(&[(60.0, 50.0), (60.0, 50.0)]).is_none());
        assert!(arrow_points(&[(60.0, 50.0)]).is_none());
    }

    /// 虚线：按「6 画 4 空」切开，跨顶点续走，总长与实线一致
    #[test]
    fn a_dashed_polyline_keeps_the_geometry_but_breaks_the_stroke() {
        let segments = dash_polyline(&[(0.0, 0.0), (20.0, 0.0)], 6.0, 4.0);
        let spans: Vec<(f32, f32)> = segments
            .iter()
            .map(|(start, end)| (start.0, end.0))
            .collect();
        assert_eq!(
            spans,
            vec![(0.0, 6.0), (10.0, 16.0)],
            "两段实线，中间等宽留空"
        );

        // 折线跨顶点（横 → 竖）：段数按总长算，不因转角而丢掉最后一段
        let bent = dash_polyline(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)], 6.0, 4.0);
        assert!(bent.len() >= 2, "转角后仍继续画：{bent:?}");
        let total: f32 = bent
            .iter()
            .map(|(start, end)| ((end.0 - start.0).powi(2) + (end.1 - start.1).powi(2)).sqrt())
            .sum();
        assert!(
            (total - 12.0).abs() < 1.5,
            "20 长的线按 6/10 节奏画约 12：{total}"
        );

        // 退化输入：不足两点 / 节距为零 → 不画
        assert!(dash_polyline(&[(0.0, 0.0)], 6.0, 4.0).is_empty());
        assert!(dash_polyline(&[(0.0, 0.0), (5.0, 0.0)], 0.0, 4.0).is_empty());
    }
}
