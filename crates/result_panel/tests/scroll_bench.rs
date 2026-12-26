//! 结果网格滚动帧耗基准（P2 #13 第二刀；口径见 `docs/architecture/release/perf-budget.md` §5）。
//!
//! ## 量的是什么
//!
//! 10 万行结果集在窗口里**滚一屏并画完**的一帧耗时：`TableState::scroll_to_row`
//! （改 offset + notify）+ `window.draw`（布局 + prepaint + paint）都算在帧里，
//! 与用户滚轮后真正发生的事一致。不含事件分发（µs 级，且与数据量无关）。
//!
//! ## 为什么走 headless 而不是 gpui-fast 的 `bench` feature
//!
//! `gpui-fast 0.1.24` 的 `bench` feature 会拉进 `criterion` + `bench_metrics`
//! （retired instructions / cycles），收益是更细的硬件计数；而本仓要的是**帧耗时分布**，
//! `TestAppContext` + `Instant` 已经能给全。少一个 feature 就少一份编译与依赖面。
//! 这也正是上游自己 `src/fast/tests/retained_bench.rs` 的写法。
//!
//! ## 怎么跑
//!
//! ```text
//! $env:DUCKDB_LIB_DIR="<repo>\third_party\duckdb\2.0.1"
//! $env:RDS_SCROLL_BENCH="1"
//! cargo test --release -p rds-result-panel --test scroll_bench -- --nocapture
//! ```
//!
//! **必须 `--release`**：debug 下逐格格式化与布局断言会淹没真实数字。
//! 没设 `RDS_SCROLL_BENCH` 时用例直接返回（不拖慢常规 `cargo test`）。
//!
//! ## 判读
//!
//! p95 ≤ 16.7 ms = 60 fps 不掉帧（预算表见 `perf-budget.md` §5.2）。基准不稳定，
//! 所以**不做断言**：数字进人工判读，回退要在发布说明里写原因。

use std::time::Instant;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window,
    px, size,
};
use rds_result_panel::grid::ResultGridDelegate;

/// 行数：用户实际会遇到的"大结果集"档（96 MiB 落表阈值之下，留在内存里滚动）。
///
/// 可用 `RDS_SCROLL_BENCH_ROWS` 覆盖——**对照不同行数是判断「帧耗随数据量增长」
/// 还是「无头渲染器固定成本」的唯一办法**，见 `perf-budget.md` §5.7。
const ROWS: usize = 100_000;
/// 列数：贴近宽表（行号槽 + 若干数据列已在可视区外，触发横向裁剪）。
const COLS: usize = 8;
/// 统计帧数：60 帧 ≈ 用户"滚 3 秒"的量（60 fps × 3 s）。
const FRAMES: usize = 60;
/// 每帧滚多少行：40 行 ≈ 两屏（20px 行高、约 800px 可视高度）——比真实滚轮快，
/// 压的是"每帧都要重排一大段"的最坏路径。
const STEP: usize = 40;

fn grid_with_rows(rows: usize) -> ResultGridDelegate {
    let columns: Vec<String> = (0..COLS).map(|c| format!("col_{c}")).collect();
    // 单元格文本长度贴近真实：数字 / 日期 / 短文本混合，不是单字符占位
    let body: Vec<Vec<String>> = (0..rows)
        .map(|r| {
            (0..COLS)
                .map(|c| match c % 4 {
                    0 => format!("{r}"),
                    1 => format!("2026-12-{:02} 09:{:02}:{:02}", r % 28 + 1, r % 60, c),
                    2 => format!("row-{r}-{c}"),
                    _ => "NULL".to_string(),
                })
                .collect()
        })
        .collect();
    let mut grid = ResultGridDelegate::empty("尚未执行");
    grid.set_data(columns, body);
    grid
}

/// 只为把表格真正渲染进窗口的探针视图（几何必须来自真实布局）。
struct Harness {
    state: Entity<TableState<ResultGridDelegate>>,
}

impl Render for Harness {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // 表头带高由 delegate 决定，但 `header_row_height()` 是 crate 内私有方法，
        // 集成测试拿不到：这里走组件默认档。滚动成本主要在数据区，表头差几像素
        // 不影响本基准的判读（差异已在 `perf-budget.md` §5 记明）。
        let table = DataTable::new(&self.state).with_size(rds_result_panel::ui::RESULT_TABLE_SIZE);
        gpui_kit::div().size_full().child(table)
    }
}

fn percentile(samples: &[f64], p: usize) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).expect("帧耗不可能是 NaN"));
    let index = (sorted.len() * p / 100).min(sorted.len() - 1);
    sorted[index]
}

#[gpui_kit::test]
fn scrolling_100k_rows_keeps_the_frame_budget(cx: &mut gpui_kit::TestAppContext) {
    if std::env::var("RDS_SCROLL_BENCH").is_err() {
        eprintln!("[scroll-bench] 跳过：设 RDS_SCROLL_BENCH=1 才跑（需 --release）");
        return;
    }

    cx.update(gpui_kit::init);
    let rows: usize = std::env::var("RDS_SCROLL_BENCH_ROWS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(ROWS);
    let build_started = Instant::now();
    let (harness, vcx) = cx.add_window_view(|window, cx| Harness {
        state: cx.new(|cx| TableState::new(grid_with_rows(rows), window, cx)),
    });
    let build_ms = build_started.elapsed().as_secs_f64() * 1e3;

    // 视口按真实窗口给：1200×800 内容区（够露出 30+ 行，横向必然裁列）
    vcx.simulate_resize(size(px(1200.), px(800.)));

    let state = vcx.update(|_, cx| harness.read(cx).state.clone());
    // 首帧只排位置，几何第二帧才稳定（retained 内核尤其）——预热两帧且不计时
    for _ in 0..2 {
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }

    let mut samples: Vec<f64> = Vec::with_capacity(FRAMES);
    // `RDS_SCROLL_BENCH_MODE=redraw` 只重绘不滚动：与默认模式相减即可把「滚动路径」
    // 的增量从「整帧重绘成本」里剥出来（定位热点用，见 `perf-budget.md` §5.7）。
    let scroll = std::env::var("RDS_SCROLL_BENCH_MODE").as_deref() != Ok("redraw");
    let mut row = 0usize;
    for _ in 0..FRAMES {
        row = (row + STEP).min(rows.saturating_sub(1));
        let started = Instant::now();
        vcx.update(|window, cx| {
            if scroll {
                state.update(cx, |state, cx| state.scroll_to_row(row, cx));
            } else {
                state.update(cx, |_, cx| cx.notify());
            }
            window.draw(cx).clear(cx);
        });
        samples.push(started.elapsed().as_secs_f64() * 1e3);
    }

    let p50 = percentile(&samples, 50);
    let p95 = percentile(&samples, 95);
    let max = samples.iter().cloned().fold(f64::MIN, f64::max);
    let min = samples.iter().cloned().fold(f64::MAX, f64::min);
    let mean = samples.iter().sum::<f64>() / samples.len() as f64;

    eprintln!(
        "[scroll-bench] rows={rows} cols={COLS} frames={FRAMES} step={STEP} viewport=1200x800 \
         build={build_ms:.1}ms  p50={p50:.2}ms p95={p95:.2}ms max={max:.2}ms min={min:.2}ms mean={mean:.2}ms"
    );
    eprintln!(
        "[scroll-bench] 判据：p95 ≤ 16.7 ms（60 fps）。这是基准不是门禁——回退要在发布说明里写原因。"
    );
}
