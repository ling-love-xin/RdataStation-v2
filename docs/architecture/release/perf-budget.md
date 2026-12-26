# 性能预算与可回归基线（P2 #13）

> 状态：**第一刀已落地（2026-12-26，冷启动到首帧）· 第二刀（滚动帧耗）未开工** ·
> 关联：`../../backlog.md` §3.3 #13（出处）、`../ui/stability-and-capability-release-triage.md`（卡顿根因）、
> `release-profile.md`（release profile 实测）

## 1. 一句话

「点击卡顿、偶发闪退」这类体感问题过去只能靠复述，本项把它变成**两条能复跑的数字**：
冷启动到首帧、结果集滚动帧耗。**只度量已定位项，不重新归因**——根因分析已在
`../ui/stability-and-capability-release-triage.md` 做完（UI 线程 `block_on`、每操作新建 runtime）。

第一刀只做**冷启动到首帧**，因为它能完全自动化、数字可比；滚动帧耗需要搭无头渲染 bench，
单独一刀（见 §5），但**底层必须用 gpui-fast 原生 bench 设施，不许手搓计时**。

## 2. 两条口径

| # | 口径 | 终点定义 | 手段 | 状态 |
| --- | --- | --- | --- | --- |
| 1 | 冷启动到首帧 | 进程第一条语句 → **主窗口首帧渲染完成** | 应用内埋点 + `tools/perf_startup.ps1` 多次取中位数 | **已落地** |
| 2 | 结果集滚动帧耗 | 10 万行结果集在视口内连续滚动 3 秒，取每帧 `Window::draw` 成本的 p50 / p95 / max | `gpui-fast` 原生 `bench` feature（`#[gpui::bench]` + `BenchAppContext::bench_renderer` + criterion） | 未开工（§5） |

为什么切成两条而不是一条：口径 1 的瓶颈在**装配**（设置、主题、全局库、驱动注册、
工作台首帧），口径 2 的瓶颈在**逐帧渲染与合成**，两者的优化手段完全不同，
混成一个「启动快不快」的体感指标会掩盖真正要改的那一段。

## 3. 口径 1：冷启动到首帧

### 3.1 埋点在哪

| 埋点 | 位置 | 语义 |
| --- | --- | --- |
| 起点 | `crates/app/src/main.rs` `main()` 第一行 `PERF_START.set(Instant::now())` | 早于任何初始化（含 TEMP 重定向、panic 钩子、目录自检） |
| `startup_window_opened_ms` | `open_main_window` 的 `opened.await` 之后 | 主窗口句柄就绪 = **装配完成** |
| `startup_first_frame_ms` | 建窗回调里 `window.on_next_frame(...)` | 首帧渲染之后（**口径终点**） |

`window.on_next_frame` 的语义是 gpui 原生定义——「在当前帧渲染之后立刻执行」
（`gpui 0.3.0` `src/window.rs:3369`）。挂在建窗回调里就是挂在该窗口的首帧上。
**不自建帧循环、不自建计时器**：gpui 只缺"进程起点到首帧"这一个跨阶段的时间戳，
除此之外全部复用框架能力。

### 3.2 为什么不用 `FrameTimingCollector` 测启动

`gpui::FrameTimingCollector`（gpui-kit 的 `gpui-fps` 用它做 HUD，
`vendor/gpui-kit-1.1.0/crates/fps/src/lib.rs:5-15`）只记录**每帧 `Window::draw` 的成本**，
不含进程启动、动态库加载、设置与主题装配。拿它当启动指标会系统性低估。

### 3.3 怎么跑

```powershell
# 仓库根，先有 release 产物
cargo build --release -p rds-app --bin rds-app -j 2     # 需 DUCKDB_LIB_DIR
powershell -File tools/perf_startup.ps1 -Runs 5          # 默认 1 轮预热 + 5 轮统计
```

脚本行为：设置 `RDS_PERF_TRACE=1` → 逐次真的拉起应用 → 轮询 stderr 里的
`[perf] startup_first_frame_ms=` → 拿到就结束进程 → 输出 `median / min / max`，
原始样本写 `.rds/tmp/perf-startup-<时间戳>.csv`（过程产物，不入库）。

| 参数 | 默认 | 说明 |
| --- | --- | --- |
| `-Runs` | 5 | 统计轮次；单次不可信 |
| `-Warmup` | 1 | 预热轮次，单列不进中位数（Windows 文件缓存 / 着色器首轮更慢） |
| `-Exe` | `target\release\rds-app.exe` | 也可指 `target\debug\rds-app.exe`，但两者不可直接对比 |
| `-TimeoutSec` | 30 | 到点没打出首帧记 `TIMEOUT` |

脚本还会拒绝在 `cargo` / `rustc` 进程存在时开跑——编译抢 CPU 会把数字拉高。

### 3.4 数字怎么读（三个已知混淆项）

1. **主密码档**：开了启动解锁时首个窗口是解锁窗，`startup_first_frame_ms` 会等用户输密码，
   数字无意义。测量前关掉解锁，或用无密码的数据根。
2. **数据根**：`RDS_HOME` 里项目/连接数量不同，启动期读库量不同。报告必须写清用的是哪个根。
3. **warmup 与统计轮**必须分开报：首轮含文件缓存冷加载，把它算进中位数会让数字虚高且不可比。

### 3.5 基线（实测）

| 日期 | 被测 | 数据根 | median | min | max | n |
| --- | --- | --- | --- | --- | --- | --- |
| 2026-12-26 | `target/release/rds-app.exe`（127.85 MB，含本项埋点） | 安装目录（`rds-app.exe` 同级，`RDS_HOME` 未设） | **431.7 ms** | 395.2 ms | 462.2 ms | 5 |

同批样本的逐轮值（`.rds/tmp/perf-startup-20261226-232417.csv`，过程产物不入库）：
预热 420.1 / 462.2 / 398.0 / 431.7 / 395.2 / 438.9 ms。

**另一个独立观察（同机、同日、同一 exe）**：`-Runs 1 -Warmup 0` 的**第一轮真实冷启动**
（文件缓存未热、首次加载 127 MB exe 与 DuckDB 动态库）测得 **910.7 ms**。
也就是说本机冷缓存约是热缓存的 2.1 倍——所以 §3.3 的 `-Warmup` 不是形式主义，
把冷缓存轮算进中位数会让基线凭空涨一倍。

**装配段极窄**：`startup_window_opened_ms` 与 `startup_first_frame_ms` 的差在全部 6 轮里
都是 **0.7–1.7 ms**。结论很明确——启动时间几乎全在**开窗之前的装配**
（运行时目录 / 全局库 / 设置 / 主题 / 驱动注册 / 依赖注入），首帧布局与绘制不是瓶颈。
要压启动，就往装配链上找，不要往渲染上找。

> 填表规则：只在**同一台机器、同一个数据根、同一个 profile** 下比较。换机器或换 profile
> 必须另起一行，不许覆盖旧行。

### 3.6 预算与门禁

| 指标 | 预算 | 依据 |
| --- | --- | --- |
| 冷启动到首帧（release，**warm** 文件缓存） | **≤ 500 ms** | 实测 median 431.7 ms × 1.15 取整 |
| 冷启动到首帧（release，**cold** 文件缓存，本轮首次） | **≤ 1100 ms** | 实测 910.7 ms × 1.2（冷缓存抖动更大，且只受磁盘影响，留宽一档） |
| 装配段（`window_opened` → `first_frame`） | **≤ 20 ms** | 实测 0.7–1.7 ms，给 10 倍余量；这段随数据量增长即视为回退 |

门禁形态：**不在 CI 里跑**（CI 机器无 GUI / 无显示器，且抖动远大于阈值），
而是作为**发布前手工门禁**记进 `release-pipeline.md` 的清单；脚本退出码非 0 即失败。
判回退：只比 warm 那一档（冷缓存受磁盘状态影响太大，不构成回退证据）。

## 4. 已定位的卡顿根因（不在本项范围）

来自 `../ui/stability-and-capability-release-triage.md`，本项只负责让它们**可回归**：

- UI 线程上的 `block_on`（同步等待异步结果）
- 每次操作新建 runtime（而非复用）

## 5. 口径 2：滚动帧耗（未开工）

### 5.1 为什么不在第一刀做

要测真实滚动帧耗，必须有**无头渲染**环境驱动视图逐帧绘制。手搓一个"假装滚动然后
计时"的脚手架会得到与真机无关的数字，且正是 AGENTS.md 第一铁律禁止的重复造轮子。

### 5.2 应当复用的原生设施（已核实存在）

| 能力 | 位置 | 说明 |
| --- | --- | --- |
| bench feature | `gpui-fast 0.1.24` `Cargo.toml` `[features] bench = ["bench-support"]`，展开为 `headless-renderer` + `profiler` + `criterion` + `bench_metrics` | 一条 feature 开关就带来无头渲染 + 帧剖析 + 基准框架 |
| `#[gpui::bench]` / `bench_group!` / `bench_main!` | `gpui-fast-0.1.24/src/bench.rs` | 宏层封装 criterion，默认还统计 retired instructions / cycles / IPC / 上下文切换 / 堆分配 |
| 无头上下文 | `gpui-fast-0.1.24/src/app/bench_context.rs` `BenchAppContext`（`:592`） | `new` / `new_with_platform_and_report` / `add_empty_window` / `run_until_idle` / `settle` |
| 渲染测量 | 同上 `bench_renderer`（`:911`） | 对某个 `Entity<V: Render>` 逐次 `update` 并投递真实帧，帧事件走 `profiler::record_frame_event` |
| 报告 | `BenchReport`（`:99`） | 含 fps、frame budget、`DurationHistogram`、`ForegroundWorkSummary`，`print(&str)` 直接出可粘贴的报告 |

### 5.3 开工时要做的事（第二刀）

1. 给需要的 crate 打开 `gpui-fast` 的 `bench` feature（只给 bench target，不给生产构建）。
2. 建 `crates/result_panel/benches/scroll.rs`：造 10 万行合成数据集 → 建结果集视图 →
   `BenchAppContext::new` + `add_empty_window` + `bench_renderer`，每次 update 前进一个滚动 offset。
3. 输出 p50 / p95 / max 与 fps，落 `docs/architecture/release/perf-budget.md` §5.4。
4. 预算：3 秒窗口内 p95 ≤ 16.7 ms（60 Hz 一帧）。

### 5.4 基线

（待第二刀实测）

## 6. 环境变量

| 变量 | 作用 |
| --- | --- |
| `RDS_PERF_TRACE` | `1` / `true` / `yes` 时启用手工埋点（`[perf] …`），其余值或不设则零开销 |
