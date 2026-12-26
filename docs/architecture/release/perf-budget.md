# 性能预算与可回归基线（P2 #13）

> 状态：**第一刀已落地（2026-12-26，冷启动到首帧）· 第二刀已落地（2026-12-26，滚动帧耗）** ·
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
| 2 | 结果集滚动帧耗 | 10 万行结果集在视口内连续滚动 3 秒，取每帧「改 offset + `Window::draw`」的 p50 / p95 / max | `gpui-fast` 的 `TestAppContext` 无头窗口（上游 `retained_bench.rs` 同款写法）+ `Instant` 计时 | **已落地** |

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

## 5. 口径 2：滚动帧耗

### 5.1 量的是什么

10 万行 × 8 列结果集挂在真实 `DataTable` 上，在 1200×800 视口里逐帧向下滚 40 行
（≈ 两屏，比真实滚轮更狠），每帧把 `TableState::scroll_to_row`（改 offset + notify）
与 `window.draw`（布局 + prepaint + paint）一起计时。60 帧 ≈ 用户「滚 3 秒」。

不含**事件分发**（滚轮 → 命中 → 转 offset 那几微秒），它与数据量无关，且
`scroll_to_row` 走的正是滚轮回调最终落到的那条路径（`table/state.rs:1155` → `cx.notify()`）。

落点：`crates/result_panel/tests/scroll_bench.rs`。

### 5.2 为什么没走 `bench` feature（偏离原计划的记录）

原计划（上一版本文档 §5.2/§5.3）写的是开 `gpui-fast` 的 `bench` feature、
用 `BenchAppContext::bench_renderer` + criterion。实际落地换成
`TestAppContext` 无头窗口 + `Instant`，理由三条：

1. **收益不抵依赖面**：`bench` feature 展开是 `headless-renderer` + `profiler` +
   `criterion` + `bench_metrics`，多出来的是 retired instructions / cycles / IPC 这类
   硬件计数；本项要的是**帧耗时分布**（p50/p95/max），`Instant` 已经全给。
2. **上游自己就是这么量的**：`gpui-fast 0.1.24` `src/fast/tests/retained_bench.rs`
   用 `TestAppContext::single()` + `window.draw(cx).clear(cx)` + `Instant` 做同一件事，
   这是**框架认账的量法**，不是我造的脚手架。
3. **feature 一旦打开会污染生产依赖图**：Cargo 的 feature 在同一 package 内全局合并，
   给 bench target 打开 `bench` 就等于给 release 也打开 `criterion` 与 `profiler`。

保留的判断：如果将来要看「一帧内哪一段吃掉了时间」（布局 vs 文本整形 vs 绘制），
再回到 `bench_renderer` + `record_frame_event` 那条路——那是它真正的价值，帧耗时不是。

### 5.3 怎么跑

```powershell
$env:DUCKDB_LIB_DIR="<repo>\third_party\duckdb\2.0.1"
$env:RDS_SCROLL_BENCH="1"      # 不设则用例直接返回，不拖慢常规 cargo test
cargo test --release -p rds-result-panel --test scroll_bench -- --nocapture
```

**必须 `--release`**：debug 下逐格格式化与布局断言会淹没真实数字。
输出一行：

```
[scroll-bench] rows=100000 cols=8 frames=60 step=40 viewport=1200x800 build=…ms
              p50=…ms p95=…ms max=…ms min=…ms mean=…ms
```

三个开关（都在用例里读，不新增 crate feature）：

| 变量 | 作用 |
| --- | --- |
| `RDS_SCROLL_BENCH` | 设任意值才真跑；不设直接返回 |
| `RDS_SCROLL_BENCH_ROWS` | 覆盖行数（默认 100000）——对照「随行数增长」用 |
| `RDS_SCROLL_BENCH_MODE` | `redraw` = 只重绘不滚动（剥滚动路径增量用）；其余值 = 滚动 |

### 5.4 基线（2026-12-26 首次测量，100k 行**未达预算**）

> 填表规则同 §3.5：只在同一台机器、同一 profile 下比较，换环境另起一行。

条件：本机（15.8 GB / release / 无 GPU 的无头渲染）/ 1200×800 视口 / 8 列 /
每帧滚 40 行 / 60 帧。

| 总行数 | p50 | p95 | max | 结论 |
| --- | --- | --- | --- | --- |
| 1,000 | **8.75 ms** | 14.33 ms | 14.80 ms | 达标（p95 < 16.7） |
| 10,000 | **23.76 ms** | 30.42 ms | 33.25 ms | 超预算约 1.8 倍 |
| 100,000 | **261.58 ms** | 291.71 ms | 358.45 ms | **超预算约 17 倍（≈ 4 fps）** |

**帧耗随总行数增长**，不是常数成本：

| 区间 | 行数 × | 帧耗 × | 每万行增量 |
| --- | --- | --- | --- |
| 1k → 10k | ×10 | ×2.7 | ≈ 16.7 ms / 万行 |
| 10k → 100k | ×10 | ×11.0 | ≈ 26.4 ms / 万行 |

### 5.5 已排除的两个方向（对照实验结论）

同一台机器、100k 行、同一视口：

| 模式 | p50 | p95 | 与 scroll 的差 |
| --- | --- | --- | --- |
| `scroll`（`scroll_to_row` + draw） | 265.85 ms | 282.86 ms | — |
| `redraw`（只 `cx.notify()` + draw，不滚动） | 259.49 ms | 272.42 ms | **−6.4 ms** |

1. **不是滚动路径**：`TableState::scroll_to_row`（`table/state.rs:1155` →
   `scroll_body_to_row` → `vertical_scroll_handle.scroll_to_item`）只占 6.4 ms / 2.4%。
2. **不是虚拟列表布局**：表格用的是 `uniform_list`（`table/state.rs:4248`、import 见 `:24`），
   布局回调只对可见行跑，本身不随总行数增长。

所以热点在**「持有 N 行数据的表格整帧重绘」本身**：每次 `draw` 都有与总行数成比例的活。
精确到函数这一层本轮**未定位**（列 × 行的乘积效应也没测），登记为 `backlog.md` P0 卡顿条目，
定位线索见该条目的「已排除 / 下一步」。

### 5.6 判读

- 预算：**p95 ≤ 16.7 ms**（60 Hz 一帧）。当前 100k 行**远未达标**，故本项只到
  「有可复跑的基准 + 一条实测结论」，**不宣称性能已达标**。
- **不做断言**：无头渲染的绝对值受字体、字形缓存与机器负载影响，硬门禁会变成随机红。
  数字进人工判读，与 §3.6 一样挂发布前手工门禁。
- 判回退只看同一行数档的 p95：先加 `RDS_SCROLL_BENCH_ROWS` 对齐行数，再比。

### 5.7 已知偏差（读数字前先知道）

| 偏差 | 影响 | 为什么不修 |
| --- | --- | --- |
| 表头带高走组件默认档 | 表头可能比生产窄几像素，可视行数 ±1 | `header_row_height()` 是 `rds-result-panel` crate 内私有方法，集成测试拿不到；要为测试开 `pub` 会把内部布局细节暴露成 API |
| 不含事件分发 | 少几微秒 | 与数据量无关，且不改变帧耗结构 |
| 不含滚轮惯性/动画 | 真实滚动可能连续多帧小 delta | 本基准每帧跳 40 行，压的是更坏的单帧成本 |
| 无头软件光栅化 | 绝对值可能高于有 GPU 的真机 | 本机无 GPU 可用；**趋势（随行数增长）不受影响**，而趋势才是结论 |

## 6. 环境变量

| 变量 | 作用 |
| --- | --- |
| `RDS_PERF_TRACE` | `1` / `true` / `yes` 时启用手工埋点（`[perf] …`），其余值或不设则零开销 |
| `RDS_SCROLL_BENCH` | 设任意值时滚动帧耗用例才真跑；不设直接返回（`scroll_bench.rs`） |
| `RDS_SCROLL_BENCH_ROWS` | 覆盖基准行数（默认 100000），见 §5.3 |
| `RDS_SCROLL_BENCH_MODE` | `redraw` = 只重绘不滚动，见 §5.3 / §5.5 |
