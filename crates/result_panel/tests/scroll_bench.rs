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
//! ## 四个开关（都在用例里读，不新增 crate feature）
//!
//! | 变量 | 作用 |
//! | --- | --- |
//! | `RDS_SCROLL_BENCH` | 设任意值才真跑 |
//! | `RDS_SCROLL_BENCH_ROWS` | 覆盖行数（默认 100000） |
//! | `RDS_SCROLL_BENCH_MODE` | `scroll`（默认）/ `redraw`（只重绘）/ `bare`（裸 `uniform_list`，不经表格） |
//! | `RDS_SCROLL_BENCH_VIEW` | 视口高度 px（默认 800）；压到 20 即「只露一行」 |
//!
//! 三个对照的组合含义见 `perf-budget.md` §5.5：`redraw` 剥滚动路径、`bare` 剥表格与
//! delegate 层、`VIEW=20` 剥可见行数的影响。
//!
//! ## 判读
//!
//! p95 ≤ 16.7 ms = 60 fps 不掉帧。基准不稳定，所以**不做断言**：数字进人工判读。

use std::time::Instant;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window,
    px, size,
};
use rds_result_panel::grid::ResultGridDelegate;

/// 行数：用户实际会遇到的"大结果集"档（96 MiB 落表阈值之下，留在内存里滚动）。
const ROWS: usize = 100_000;
/// 列数：贴近宽表（行号槽 + 若干数据列已在可视区外，触发横向裁剪）。
const COLS: usize = 8;
/// 统计帧数：60 帧 ≈ 用户"滚 3 秒"的量（60 fps × 3 s）。
const FRAMES: usize = 60;
/// 每帧滚多少行：40 行 ≈ 两屏——比真实滚轮快，压的是"每帧都要重排一大段"的最坏路径。
const STEP: usize = 40;

/// 读一个 usize 型环境变量开关（未设 / 非法 → `None`）。
fn env_usize(name: &str) -> Option<usize> {
    std::env::var(name).ok().and_then(|v| v.parse().ok())
}

fn grid_with_rows(rows: usize, cols: usize) -> ResultGridDelegate {
    // 唯一值口径（默认）：每行每列文本都不同 → gpui 的文本整形缓存全 miss，是**悲观**边界。
    // `RDS_SCROLL_BENCH_DUP=<n>` 只保留 n 种取值 → 模拟真实表里重复度高的数据，用来量
    // 「整形缓存命中」能省多少（见 `perf-budget.md` §5.6）。
    let dup = env_usize("RDS_SCROLL_BENCH_DUP");
    let columns: Vec<String> = (0..cols).map(|c| format!("col_{c}")).collect();
    // 单元格文本长度贴近真实：数字 / 日期 / 短文本混合，不是单字符占位。
    // 全部补齐到定长：这样 `RDS_SCROLL_BENCH_DUP` 的前后对照只差"值是否重复"，
    // 不掺"文本变短"这个混淆项（文本长度直接决定整形成本）。
    let body: Vec<Vec<String>> = (0..rows)
        .map(|r| {
            let v = match dup {
                Some(n) if n > 0 => r % n,
                _ => r,
            };
            (0..cols)
                .map(|c| match c % 4 {
                    0 => format!("{v:05}"),
                    1 => format!("2026-12-{:02} 09:{:02}:{:02}", v % 28 + 1, v % 60, c),
                    2 => format!("row-{v:05}-{c}"),
                    _ => "NULL".to_string(),
                })
                .collect()
        })
        .collect();
    let mut grid = ResultGridDelegate::empty("尚未执行");
    grid.set_data(columns, body);
    grid
}

/// 探针视图：两条渲染路径共用一种 `Render` 实现，好让 `add_window_view` 只需一个泛型。
enum Probe {
    /// 真实路径：生产用的 `DataTable` + `ResultGridDelegate`。
    Table {
        state: Entity<TableState<ResultGridDelegate>>,
    },
    /// 对照组：裸 `uniform_list`，不经过表格与 delegate——用来判「成本在框架还是在我们的层」。
    Bare { rows: usize },
}

impl Probe {
    fn table_state(&self) -> Option<Entity<TableState<ResultGridDelegate>>> {
        match self {
            Probe::Table { state } => Some(state.clone()),
            Probe::Bare { .. } => None,
        }
    }
}

impl Render for Probe {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        match self {
            Probe::Table { state } => {
                // 表头带高由 delegate 决定，但 `header_row_height()` 是 crate 内私有方法，
                // 集成测试拿不到：这里走组件默认档（偏差已记进 `perf-budget.md` §5.7）。
                let table =
                    DataTable::new(state).with_size(rds_result_panel::ui::RESULT_TABLE_SIZE);
                gpui_kit::div().size_full().child(table).into_any_element()
            }
            Probe::Bare { rows } => gpui_kit::uniform_list(
                "bare",
                *rows,
                |range, _window, _cx| -> Vec<gpui_kit::AnyElement> {
                    range
                        .map(|index| {
                            gpui_kit::div()
                                .h(px(20.))
                                .child(format!("row {index}"))
                                .into_any_element()
                        })
                        .collect()
                },
            )
            .size_full()
            .into_any_element(),
        }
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
    let mode = std::env::var("RDS_SCROLL_BENCH_MODE").unwrap_or_else(|_| "scroll".to_string());
    let view_height: f32 = std::env::var("RDS_SCROLL_BENCH_VIEW")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(800.);
    let cols: usize = std::env::var("RDS_SCROLL_BENCH_COLS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(COLS);

    let build_started = Instant::now();
    let (probe, vcx) = if mode == "bare" {
        cx.add_window_view(|_, _| Probe::Bare { rows })
    } else {
        cx.add_window_view(|window, cx| Probe::Table {
            state: cx.new(|cx| TableState::new(grid_with_rows(rows, cols), window, cx)),
        })
    };
    let build_ms = build_started.elapsed().as_secs_f64() * 1e3;

    // 视口按真实窗口给：1200×800 内容区（够露出 30+ 行，横向必然裁列）
    vcx.simulate_resize(size(px(1200.), px(view_height)));

    let state = vcx.update(|_, cx| probe.read(cx).table_state());
    // 首帧只排位置，几何第二帧才稳定（retained 内核尤其）——预热两帧且不计时
    for _ in 0..2 {
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }

    // `redraw` 只重绘不滚动（剥滚动路径增量）；`bare` 同样只重绘（它没有表格状态可滚）
    let scroll = mode == "scroll" || mode == "noclear";
    // `noclear`：draw 后不清 retained 树，用来看「每帧整棵重建」占多少
    let clear = mode != "noclear";
    let mut samples: Vec<f64> = Vec::with_capacity(FRAMES);
    // draw 与 clear 分开计时：判断 261 ms 落在「构建+布局+绘制」还是「清 retained 树」
    let mut draw_samples: Vec<f64> = Vec::with_capacity(FRAMES);
    let mut clear_samples: Vec<f64> = Vec::with_capacity(FRAMES);
    // 单帧 delegate 调用计数：取中段某一帧单独清零再读，用来判「可见行是不是被算成了全集」
    let mut frame_calls = None;
    // 同进程 A/B：前半程基线，后半程切掉「每帧每列全列去重」。
    // 跨进程跑同一配置已经出现过 1.5 倍漂移（本机有后台负载），所以 A/B 必须同进程连续。
    let ab = std::env::var_os("RDS_SCROLL_BENCH_AB").is_some();
    let mut ab_a: Vec<f64> = Vec::new();
    let mut ab_b: Vec<f64> = Vec::new();
    let mut row = 0usize;
    for index in 0..FRAMES {
        if ab && index == FRAMES / 2 {
            // SAFETY: bench 由 TestAppContext 单线程驱动，此处没有并发读环境变量
            unsafe { std::env::set_var("RDS_NO_COLUMN_VALUES", "1") };
        }
        row = (row + STEP).min(rows.saturating_sub(1));
        if index == 5 {
            rds_result_panel::grid::calls::reset();
        }
        let started = Instant::now();
        vcx.update(|window, cx| {
            match (scroll, &state) {
                (true, Some(state)) => state.update(cx, |state, cx| state.scroll_to_row(row, cx)),
                _ => probe.update(cx, |_, cx| cx.notify()),
            }
            let t_draw = Instant::now();
            let drawn = window.draw(cx);
            draw_samples.push(t_draw.elapsed().as_secs_f64() * 1e3);
            if clear {
                let t_clear = Instant::now();
                drawn.clear(cx);
                clear_samples.push(t_clear.elapsed().as_secs_f64() * 1e3);
            }
        });
        if index == 5 {
            frame_calls = Some(rds_result_panel::grid::calls::snapshot());
        }
        let frame_ms = started.elapsed().as_secs_f64() * 1e3;
        if ab {
            if index < FRAMES / 2 {
                ab_a.push(frame_ms);
            } else {
                ab_b.push(frame_ms);
            }
        }
        samples.push(frame_ms);
    }
    if ab {
        eprintln!(
            "[scroll-bench] 同进程 A/B：带列去重 p50={:.2}ms  关列去重 p50={:.2}ms  差={:+.2}ms",
            percentile(&ab_a, 50),
            percentile(&ab_b, 50),
            percentile(&ab_b, 50) - percentile(&ab_a, 50),
        );
    }

    let p50 = percentile(&samples, 50);
    let p95 = percentile(&samples, 95);
    let max = samples.iter().cloned().fold(f64::MIN, f64::max);
    let min = samples.iter().cloned().fold(f64::MAX, f64::min);
    let mean = samples.iter().sum::<f64>() / samples.len() as f64;

    let dup = env_usize("RDS_SCROLL_BENCH_DUP");
    eprintln!(
        "[scroll-bench] mode={mode} rows={rows} cols={cols} dup={} frames={FRAMES} step={STEP} \
         viewport=1200x{view_height} build={build_ms:.1}ms  \
         p50={p50:.2}ms p95={p95:.2}ms max={max:.2}ms min={min:.2}ms mean={mean:.2}ms",
        match dup {
            Some(n) => n.to_string(),
            None => "off".to_string(),
        }
    );
    eprintln!(
        "[scroll-bench] 判据：p95 ≤ 16.7 ms（60 fps）。这是基准不是门禁——回退要在发布说明里写原因。"
    );
    if !draw_samples.is_empty() {
        eprintln!(
            "[scroll-bench] 分段：draw p50={:.2}ms p95={:.2}ms   clear p50={:.2}ms p95={:.2}ms",
            percentile(&draw_samples, 50),
            percentile(&draw_samples, 95),
            percentile(&clear_samples, 50),
            percentile(&clear_samples, 95),
        );
    }
    if let Some(counts) = frame_calls {
        eprintln!(
            "[scroll-bench] 单帧 delegate：render_tr={} 次/{:.2}ms  render_td={} 次/{:.2}ms  rows_count={} 次（可见行应 ≈ render_tr）",
            counts.render_tr,
            counts.render_tr_micros as f64 / 1e3,
            counts.render_td,
            counts.render_td_micros as f64 / 1e3,
            counts.rows_count,
        );
    }
}
