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
输出两到三行：

```
[scroll-bench] mode=scroll rows=100000 cols=8 frames=60 step=40 viewport=1200x800 build=…ms
              p50=…ms p95=…ms max=…ms min=…ms mean=…ms
[scroll-bench] 分段：draw p50=…ms p95=…ms   clear p50=…ms p95=…ms
[scroll-bench] 单帧 delegate：render_tr=… 次/…ms  render_td=… 次/…ms  rows_count=… 次
```

六个开关（都在用例里读，不新增 crate feature）：

| 变量 | 作用 |
| --- | --- |
| `RDS_SCROLL_BENCH` | 设任意值才真跑；不设直接返回 |
| `RDS_SCROLL_BENCH_ROWS` | 覆盖行数（默认 100000）——对照「随行数增长」用 |
| `RDS_SCROLL_BENCH_COLS` | 覆盖列数（默认 8）——对照「随列数增长」用 |
| `RDS_SCROLL_BENCH_VIEW` | 覆盖视口高 px（默认 800）——对照「可见行数」用 |
| `RDS_SCROLL_BENCH_MODE` | `redraw` = 只重绘不滚动；`bare` = 裸 `uniform_list`（剥表格组件）；`noclear` = draw 后不清 retained 树；其余值 = 滚动 |
| `RDS_SCROLL_BENCH_AB` | 同进程 A/B：前半程基线、后半程切掉某个可疑项，只比较**同进程内**的两个 p50 |

**跨进程不可比**：同一配置连跑三次出现过 p50 = 268 / 422 / 402 ms，本机有后台负载与
杀毒扫描，进程间漂移可达 1.5 倍。任何 A/B 结论必须来自同一进程（`_AB` 开关）或同一批次
连续运行；绝对值只作量级参考。

### 5.4 基线

> 填表规则同 §3.5：只在同一台机器、同一 profile 下比较，换环境另起一行。

条件：本机（15.8 GB / release / 无 GPU 的无头渲染）/ 1200×800 视口 / 8 列 /
每帧滚 40 行 / 60 帧。

**修复前（2026-12-26，`#25` 未定位）**

| 总行数 | 列数 | p50 | p95 | 结论 |
| --- | --- | --- | --- | --- |
| 1,000 | 8 | **8.75 ms** | 14.33 ms | 达标（p95 < 16.7） |
| 10,000 | 8 | **23.76 ms** | 30.42 ms | 超预算约 1.8 倍 |
| 100,000 | 8 | **261.58 ms** | 291.71 ms | **超预算约 17 倍（≈ 4 fps）** |
| 100,000 | 1 | **29.34 ms** | 54.92 ms | 超预算约 1.8 倍 |

「100k × 8 列 = 261 ms」与「100k × 1 列 = 29 ms」相差 8.9 倍 ≈ 列数之比 8，而两档的
**可见行数、可见单元格数、delegate 调用次数完全相同**——这一条把根因锁在「每帧 × 每列 ×
全部行」的形状上。

**修复后（同一批次连续跑，100k 档）**

| 阶段 | p50 | p95 | 相对修前 |
| --- | --- | --- | --- |
| 修前 | **261.58 ms** | 291.71 ms | — |
| 刀 1：`column_text` / `column_stats_matrix` 移出 `render_th` | **52.59 ms** | 97.87 ms | p50 −80% |
| 刀 2：`column_distinct_values` 也移到菜单闭包内 | **20.01 ms** | 30.80 ms | p50 **−92%** / p95 **−89%** |

`TableState::render` 自身（`RDS_TABLE_TRACE=1` 时打印）从 391–444 ms 降到 29–37 ms（刀 1 后）。

**三档曲线（刀 2 后，同一批次）**

| 总行数 | p50 | p95 |
| --- | --- | --- |
| 1,000 | 18.37 ms | 33.58 ms |
| 10,000 | 15.18 ms | 21.39 ms |
| 100,000 | **20.01 ms** | 30.80 ms |

**帧耗与总行数脱钩了**——三档落在同一量级（15–20 ms），不再有「10k→100k ×11」那种增长。
仍超 16.7 ms 预算（p95 1.8 倍），剩余两段见 §5.6。

**帧耗随总行数增长**（修复前），不是常数成本：

| 区间 | 行数 × | 帧耗 × | 每万行增量 |
| --- | --- | --- | --- |
| 1k → 10k | ×10 | ×2.7 | ≈ 16.7 ms / 万行 |
| 10k → 100k | ×10 | ×11.0 | ≈ 26.4 ms / 万行 |

超线性来自「每帧 × 每列 × 全部行」的全表扫（§5.5），它对行数与列数是**乘法**关系；
1k 档只达标是**因为乘出来还小**，不是因为它走了另一条路径。

### 5.5 根因（已定位、已修复）

**根因是 `render_th` 里的两次整列预计算**，位于本仓
`crates/result_panel/src/grid/header.rs` 构造 `ColumnMenuHooks` 处（修复前）：

```rust
copy_column_text: delegate.column_text(column),                             // O(全部行)
stats_text: stats_lines(&delegate.column_stats_matrix(column)).join("\n"),  // O(全部行)
```

这两项是「复制此列」与「列统计」菜单项的载荷，却被放在**每帧、每列**执行的 `render_th`
里算：100k 行 × 8 列 = 每帧 80 万行次的字符串拼接与统计遍历。而它们真正只需要在
**用户点开菜单那一刻**存在。

**修法（两刀，同一根因）**

1. `ColumnMenuHooks` 删掉 `copy_column_text` / `stats_text` 两个字段，改由
   `column_menu::apply_item` 在菜单项 `on_click` 内用 `table.read(app).delegate()` 现算。
2. `ContextTarget::column_values` 置空，`column_menu_items` / `column_menu_plan` 的调用整体
   搬进 `.dropdown_menu(...)` / `.context_menu(...)` 闭包，进闭包先补 `column_values`。
   这一刀必须做：去重扫有 `COLUMN_FILTER_VALUE_LIMIT` 提前退出，但**整列同值时退不出**
   （`NULL` 列要扫满全表才够 limit），所以它最坏仍是 O(列长)。

行为不变（点击/打开菜单时算出的结果与原来一致），成本从「每帧 × 每列 × N」变成
「每次点击/打开 × 1 列 × N」。

**排除过的方向（全部实测，均非元凶）**

| 候选 | 实验 | 结果 | 判读 |
| --- | --- | --- | --- |
| 滚动路径 | `redraw`（只 notify 不滚） | 259.49 vs 265.85 ms | 滚动只占 6.4 ms / 2.4% |
| 可见行光栅化 | 视口压到 20 px（≈1 行） | 263.84 ms | 与可见行数**无关** |
| 虚拟列表框架 | `bare` 裸 `uniform_list`（10 万 item） | **0.12 ms** | 框架本身无问题 |
| `uniform_list` item 数 | `RDS_TABLE_MAX_ITEMS=1000` | 370.87 ms | 与 item 数**无关** |
| retained 树重建 | `noclear`（draw 后不清树） | 289.13 ms | 不是清树/重建 |
| 清 retained 树 | draw / clear 分段 | clear = **0.41–0.47 ms** | 整帧 99.9% 在 draw |
| delegate 全部方法 | `grid::calls` 单帧计数 | `render_tr`=41/0.01 ms、`render_td`=353/0.64 ms、`rows_count`=2 | delegate 合计 < 0.7 ms（0.2%） |
| 列去重 `column_distinct_values` | 同进程 A/B 半程关掉 | 409.68 → 393.30 ms（−16 ms，4%） | 在**刀 1 未做**时只占 4%；刀 1 之后它变成剩余残量的主体（48 → 20 ms），故列为刀 2 |

`RDS_TABLE_TRACE=1` 下 `TableState::render` 自身耗时（修复前 391–444 ms）把成本进一步锁在
**element 构建阶段**，而不是 prepaint / paint（后者只有约 5 ms 的行 prepaint：
`RenderRow::prepaint` 单行 130 µs × 40 行）。

**与 dbdelve-ref 的数字为什么不能直接比**

`D:\RdataStation\RDS\dbdelve-ref\BENCHMARKS.md` 测的是「按下执行 → 结果区最后一次变化」
（60 fps 录屏判定、3 s 无变化且 CPU <10% 才算完、5 轮中位数），**全文没有滚动帧耗这一项**；
它的 100k 行 5.55 s / 1M 行 55.6 s 是**取数 + 首屏**，不是「每帧滚一屏」。所以「我们 261 ms
vs 它 5.55 s」是两个不同指标，不能相减也不能相除。它的 grid 确实是双轴虚拟化
（`AGENTS.md:1552` 用 `v_virtual_list`），但那只说明它没有我们这种「每帧全表扫」，
**不能推出它的滚动帧耗是多少**——要下这个结论必须在同一口径下重测它。

### 5.6 判读

- 预算：**p95 ≤ 16.7 ms**（60 Hz 一帧）。修复后 100k × 8 列 p95 **30.80 ms**，
  **不宣称达标**（超预算 1.8 倍，但已从 17.5 倍降下来，且不再随行数增长）。
- 剩余 20 ms 的去向：`TableState::render` 自身的 element 构建（41 行 × 8 列的 `div`
  builder 链与 `AnyElement` 装箱）约 10–15 ms，prepaint + paint 约 5–10 ms（328 个单元格
  的文本整形与软件光栅化）。前者随**可见列数**线性，与总行数无关——下一刀要削它只能减少
  每格的 builder 层数（例如把单元格的 `div` 包装并进 delegate 的 `render_td` 返回类型），
  或换 `text` 复用已整形的字形。
- **不做断言**：无头渲染的绝对值受字体、字形缓存与机器负载影响，硬门禁会变成随机红。
  数字进人工判读，与 §3.6 一样挂发布前手工门禁。
- 判回退只看同一行数档的 p95：先加 `RDS_SCROLL_BENCH_ROWS` 对齐行数，再比。

### 5.7 已知偏差（读数字前先知道）

| 偏差 | 影响 | 为什么不修 |
| --- | --- | --- |
| 表头带高走组件默认档 | 表头可能比生产窄几像素，可视行数 ±1 | `header_row_height()` 是 `rds-result-panel` crate 内私有方法，集成测试拿不到；要为测试开 `pub` 会把内部布局细节暴露成 API |
| 不含事件分发 | 少几微秒 | 与数据量无关，且不改变帧耗结构 |
| 不含滚轮惯性/动画 | 真实滚动可能连续多帧小 delta | 本基准每帧跳 40 行，压的是更坏的单帧成本 |
| 无头软件光栅化 | 绝对值可能高于有 GPU 的真机 | 本机无 GPU 可用；**趋势（随行数/列数增长）不受影响**，而趋势才是结论 |
| 进程间漂移可达 1.5 倍 | 同一配置三次跑出 268 / 422 / 402 ms | 本机有后台负载；**A/B 必须同进程**（`RDS_SCROLL_BENCH_AB`），绝对值只作量级参考 |

## 6. 环境变量

| 变量 | 作用 |
| --- | --- |
| `RDS_PERF_TRACE` | `1` / `true` / `yes` 时启用手工埋点（`[perf] …`），其余值或不设则零开销 |
| `RDS_SCROLL_BENCH` | 设任意值时滚动帧耗用例才真跑；不设直接返回（`scroll_bench.rs`） |
| `RDS_SCROLL_BENCH_ROWS` | 覆盖基准行数（默认 100000），见 §5.3 |
| `RDS_SCROLL_BENCH_COLS` | 覆盖基准列数（默认 8），见 §5.3 |
| `RDS_SCROLL_BENCH_VIEW` | 覆盖视口高 px（默认 800），见 §5.3 |
| `RDS_SCROLL_BENCH_MODE` | `scroll` / `redraw` / `bare` / `noclear`，见 §5.3 / §5.5 |
| `RDS_SCROLL_BENCH_AB` | 同进程 A/B，见 §5.3 |
