// 责任: 列血缘弹窗手工预览入口（图态/清单态两条信息形态对照），只服务肉眼验收，不进生产链路。

//! 列血缘弹窗的**独立预览窗口**（只依赖 gpui-kit 与 editor_model，不装工作台）。
//!
//! 为什么要它：血缘弹窗的排版（卡片宽高 / 层距 / 折线走位 / 三种分类色）只能靠肉眼比对，
//! 而整套工作台启动慢、还要过解锁与设置装配。这个 example 直接把
//! [`rds_editor_ui::chrome::sql_panel::body`] 摆出来，改完重编即可。
//!
//! 上半是**图态**（输出列 → 表达式 → 基表列三层，含一次汇合），下半是**清单态**
//! （画不出图时的降级形态 + mermaid 源码），两种形态对照看是否同一份信息。
//!
//! 运行（target 名与文件名一致）：
//! ```powershell
//! cargo run -p rds-editor-ui --example lineage-preview
//! ```

use editor_model::sql_panel::{
    LineageEdgeView, LineageGraphView, LineageKind, LineageNodeView, SqlPanelKind, SqlPanelState,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Root;
use gpui_kit::component::Theme;
use gpui_kit::component::TitleBar;
use gpui_kit::*;

fn node(label: &str, note: &str, kind: LineageKind) -> LineageNodeView {
    LineageNodeView {
        label: label.to_string(),
        note: note.to_string(),
        kind,
    }
}

/// 图态：`amount_total ← SUM(amount * qty) - coupon`
fn graph_state() -> SqlPanelState {
    SqlPanelState::new(SqlPanelKind::Lineage, "amount_total ← 共 2 跳").with_graph(
        LineageGraphView {
            nodes: vec![
                node("amount_total", "输出列", LineageKind::Output),
                node("SUM(amount * qty)", "表达式", LineageKind::Expression),
                node("coupon", "表达式", LineageKind::Expression),
                node("amount", "基表 · shop.orders", LineageKind::Source),
                node("qty", "基表 · shop.orders", LineageKind::Source),
                node("coupon_amt", "基表 · shop.coupons", LineageKind::Source),
            ],
            edges: vec![
                LineageEdgeView { from: 0, to: 1 },
                LineageEdgeView { from: 0, to: 2 },
                LineageEdgeView { from: 1, to: 3 },
                LineageEdgeView { from: 1, to: 4 },
                LineageEdgeView { from: 2, to: 5 },
            ],
        },
    )
}

/// 清单态（降级）：同一份信息拍平成行 + 可复制源码
fn list_state() -> SqlPanelState {
    SqlPanelState::new(SqlPanelKind::Lineage, "amount_total ← 共 2 跳")
        .row("输出列", "amount_total")
        .row("第 1 跳", "SUM(amount * qty)")
        .row("第 2 跳", "amount（orders）")
        .with_detail("flowchart LR\n  amount_total --> sum\n  sum --> amount")
}

struct Preview;

/// 一张弹窗样式的卡片（标题 + 面板主体）
fn card(title: &'static str, body: AnyElement, theme: &Theme) -> AnyElement {
    div()
        .v_flex()
        .gap_3()
        .p_6()
        .w(px(760.))
        .rounded_md()
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.popover)
        .child(div().text_sm().child(title))
        .child(body)
        .into_any_element()
}

impl Render for Preview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let graph = rds_editor_ui::chrome::sql_panel::body(&graph_state(), cx).into_any_element();
        let list = rds_editor_ui::chrome::sql_panel::body(&list_state(), cx).into_any_element();

        div()
            .id("lineage-preview-root")
            .size_full()
            .v_flex()
            .gap_6()
            .p_8()
            .overflow_scroll()
            .bg(theme.colors.background)
            .child(card("列血缘 · 图态", graph, theme))
            .child(card("列血缘 · 清单态（降级）", list, theme))
    }
}

fn main() {
    // 视图层的深链式 builder 在 codegen 阶段吃栈（同 `crates/result_panel/examples/preview.rs`）：
    // 用独立大栈线程跑 GUI 主循环，默认 64MB，`RDS_PREVIEW_STACK_MB` 可调。
    let stack_mb = std::env::var("RDS_PREVIEW_STACK_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|mb| *mb >= 16)
        .unwrap_or(64);
    let handle = std::thread::Builder::new()
        .name("rds-lineage-preview".to_string())
        .stack_size(stack_mb * 1024 * 1024)
        .spawn(run_preview)
        .expect("failed to spawn preview main thread");
    if let Err(e) = handle.join() {
        eprintln!("[preview] 主线程异常退出: {e:?}");
        std::process::exit(1);
    }
}

fn run_preview() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            let mut options = TitleBar::window_options();
            if let Some(titlebar) = options.titlebar.as_mut() {
                titlebar.title = Some("RdataStation · 列血缘预览".into());
            }
            // 0.13：`open_window` 返回 `Task<Result<WindowHandle>>`，预览窗不持句柄，
            // detach 即可；失败记日志（原先 `expect` 会 panic）。
            let opened = cx.open_window(options, |window, cx| {
                let view: gpui_kit::AnyView = cx.new(|_| Preview).into();
                cx.new(|cx| Root::new(view, window, cx))
            });
            cx.spawn(async move |_cx| {
                if let Err(err) = opened.await {
                    eprintln!("[preview] 预览窗口创建失败: {err}");
                }
            })
            .detach();
        });
}
