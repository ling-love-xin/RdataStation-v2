# 结果集网格架构提案：惰性投影 + 渲染层增量重绘

> **文档性质**：设计提案，**未实施**。用于后续迁移的靶子与验收口径，不代表现状。
> **取证时间**：2026-11-28（分支 `main`，取证时 HEAD `8fe91897`；本文件入库后 HEAD 会前进，以 `git log` 为准）。
> **竞品坐标**：`D:\RdataStation\RDS\dbeaver-ref`（DBeaver 源码）、`D:\RdataStation\RDS\dbdelve-ref`（dbdelve 源码 + vendored gpui-component 0.8.0）。
> **本仓坐标**：`crates/result_panel`、`vendor/gpui-component`（0.10.0）、`D:\Dev\Rust\.cargo\registry\...\gpui-fast-0.1.17`。
> **渲染内核（重要）**：本仓经 `gpui-kit = { features = ["gpui-fast"] }` 启用 fast 引擎；`vendor/gpui-component/src/lib.rs:1-2` 与 `gpui-base/src/lib.rs:7-8` 在该 feature 下 `extern crate gpui_fast as gpui`，故本仓 `Table`/`uniform_list` 实际编译在 **gpui-fast 0.1.17** 上，**不是** `gpui-pre`。dbdelve 无此 feature，跑 `gpui-pre =0.3.9`。此前本文引用 `gpui-pre` 的 `uniform_list` 论断对本仓无效，已于 2026-11-28 订正。

## 0. 结论摘要

三件事一起换，而不是优化单个函数：

1. **视图不物化成行对象**：把 `view_rows: Vec<RowRef>`（32B/行）换成「`base: Vec<u32>`（4B/行）+ Fenwick 跨度索引 + 块内顺序子行表」。视图是纯函数投影，展开不重建、行号不数前缀。
2. **渲染层只补两处**：行宽由"铺满整表"改为按内容定；变更帧的重绘粒度由"整层可见行"降到"变更行/格"。**overscan 不是待补项**——gpui-fast 的虚拟列表已带「两侧各 2 个视口高」的 overscan 与行级 tile 缓存（§4.2）。
3. **单元格求值预解析**：样式按列解析一次、逐格状态用位图，文本裁剪与徽标选择进跨帧缓存。
4. **取数在契约层限流，不改 SQL**：`Database` 加 `query_limited`（默认实现 = 现状），各通道用自己的 API 停手（PG portal `Execute{max_rows}` / MySQL 流式 / DuckDB·SQLite 惰性行 / JDBC `setMaxRows`），并把 `row_limit` 进能力位。如此方言问题消失——**这也正是 DBeaver 的做法**（`RESULT_SET_MAX_ROWS_USE_SQL` 默认 false，见 §11.2）。

换完之后，上一轮讨论里的"性能开关"概念**消失**：`hierarchy_row_number` 在 O(log n) 下开与不开成本几乎相同，剩下的开关只表达"用户想看什么"（行号、注释、徽标、斑马纹），不承担性能取舍。

同时必须承认：本提案不是在所有维度上都优于两个竞品（见 §6），它在"大规模 + 嵌套 + 高保真"三者同时成立时才占优。

## 1. 目标与判定标准

### 1.1 三条不变量

| 编号 | 不变量 | 现状是否成立 |
|---|---|---|
| I1 | 每帧工作量 ∝ 可见区域（行 × 列），与总行数 n 无关 | 否（限有数组展开时）：无展开时行号 O(1) 且渲染走 gpui-fast 行级缓存；有展开时行号 O(row_ix) |
| I2 | 视图层内存 ∝ 展开块数，与 n 无关 | 否（限条件物化时）：筛选 / 排序 / 展开任一存在才建 `Vec<RowRef>`；三者皆无时为 0 |
| I3 | 保真与性能解耦：功能不因性能被砍、性能不靠关功能换 | 否：存在"要不要关层级行号"的性能取舍 |

### 1.2 规模档与帧预算

| 档 | 规模 | 目标 |
|---|---|---|
| 常规 | 1 千行 × 20 列 | 单帧 < 2 ms |
| 大 | 10 万行 × 20 列 | 滚动不掉帧（单帧 < 8 ms） |
| 极端 | 100 万行 × 20 列 + 大量展开 | 滚动不掉帧，内存增量 < 10 MiB |

## 2. 三家行模型（实证）

### 2.1 DBeaver：数据物化 + 视图惰性 + 标签沿父链

- 数据层**物化**：`ResultSetModel.curRows: List<ResultSetRow>`，`getRowCount()` 直接取 `curRows.size()`，`getRow(i)` 是下标直取（`ResultSetModel.java:406-429`）。取数是分段的（`autoFetchSegments`，`SpreadsheetPresentation.java:2426`），但取到内存里就是整表 List。
- 视图层**不建数组**：`Spreadsheet` 走 JFace 虚拟表，行对象按需构造，不缓存全表行视图。
- 嵌套标签**沿父链拼**：`GridRowNested.java:64-70`，`for (r = this; r != null; r = r.getParent())` 逐级填 `parts[r.getLevel()] = r.getRelativeIndex() + 1`，最后 `join(".")`，成本 O(深度)，不是 O(行号)。
- 排序：既有客户端排序（`ResultSetModel.java:1156` 用 `getComparator` 排 `curRows`），也有服务端排序路径。

**为什么它没有本仓的 O(n) 问题**：因为它把"父子关系"存在行对象里，标签沿链走；本仓把关系摊平成数组，只能靠数前缀。

### 2.2 dbdelve：全量物化 + 无投影

- `ResultGrid.result.rows: Vec<Row>`，`rows_count = self.result.rows.len()`（`result_grid.rs:2531`），索引直取。
- **不支持嵌套子行**，所以"视图索引 = 数据索引"，不需要投影层。
- 排序是**客户端物化**：先构造 `Vec<Vec<Option<SortValue>>>`（`result_grid.rs:1453`），再 `reorder(&mut self.result.rows, &order)` 整行搬家（`result_grid.rs:1496`）。
- 渲染用 vendored gpui-component 的 `uniform_list`（`dbdelve-ref/vendor/gpui-component/src/table/state.rs:2655`）。**组件同源但内核不同**：dbdelve `Cargo.toml:17-18` 只有 `gpui = { package = "gpui-pre", version = "=0.3.9" }`，未启 `gpui-fast`，故其虚拟列表是 `gpui-pre` 版（无 overscan、无行级缓存）；本仓是 gpui-fast 版（见文档头「渲染内核」）。

### 2.3 本仓：数据分段 + 视图物化 + 数前缀

- 数据层分段（`ExecTarget::Segment`，`segment_rows` 偏好），另有事实档分流（`fact_storage`）。
- 视图层**条件物化**：只有「有全局筛选 / 有列级筛选 / 有排序 / 有查找过滤 / 有数组展开」任一成立时才建 `view_rows: Option<Vec<RowRef>>`；全不成立时 `view_rows = None`（恒等映射，零内存）——判定在 `view_rows.rs:524-537`，口径注释见 `grid/mod.rs:33`。`RowRef` 三变体（`rowset.rs:33-57`）。
- 标签**数前缀**：`row_label` 里 `view[..row_ix].iter().filter(|r| !r.is_array_child()).count()`（`view_rows.rs:692-695`）；**仅当存在数组展开**才走这条路——`:682-684` 先判 `expanded_arrays.is_empty()`，无展开直接返回 `row_ix + 1`。
- 排序**下发**：`set_sort_down_hook`（`delegate.rs:1433-1436`）交给宿主重查，本地零成本但有往返。

### 2.4 对照表

| 维度 | DBeaver | dbdelve | 本仓 |
|---|---|---|---|
| 数据层 | 物化 List（分段取数） | 物化 Vec | 分段 + 事实档 |
| 视图层 | 惰性（无数组） | 无投影 | **条件物化 `Vec<RowRef>`**（筛选/排序/展开才建） |
| 嵌套 | 支持，父链标签 O(深度) | **不支持** | 支持，数前缀 O(n)（仅展开时） |
| 排序 | 客户端 + 服务端 | 客户端整行搬家 | 下发重查 |
| 渲染 | JFace 虚拟表 | uniform_list（gpui-pre 内核） | uniform_list（**gpui-fast 内核**） |
| 滚动帧重渲染行数 | 平台决定 | ≈ 全部可见行（约 30） | ≈ 新进入 overscan 的行（约 1） |
| 每帧行号量（n=10⁶，中段） | ≈ 30 × 深度 | 30 | 无展开 30；**有展开 1.5 × 10⁷** |

## 3. 提案结构

### 3.1 存储层（零拷贝边界）

- 行块：`Arc<RowBlock>`，`RowBlock` 内是连续数组；单元格值用 `Arc<str>` 或区间引用（`(start, len)` 指向块内字节）。
- 渲染期**借用** `&str` 做排版；只有交给 GPUI 的 `SharedString` 时提升一次引用计数，**不复制字符**。
- 不需要 `unsafe`：`Arc` + 切片生命周期已足够。写只发生在数据层（`CellChange` 回写），渲染层永远只读。

### 3.2 投影层（两级，本提案的核心）

```
base:    [u32]                    // 数据行下标（4B/行）；本地行放尾部独立区间，不混进下标空间
spans:   Fenwick<u32>             // 每个 base 行展开后占多少视图行（1 + 后代数）
blocks:  BTreeMap<u32, Arc<[ChildRow]>>  // 展开块，键 = base 下标
ChildRow { depth: u8, path: [u16; 4], col: u16, elem_idx: u32 }   // ≈ 16B
```

> `base` 只存**下标**不存 `RowRef` 变体：这是本提案与现状在内存上拉开差距的关键（100 万行 4 MiB vs 32 MiB），不是靠 Fenwick 本身。

- `row_at(i)`：Fenwick 二分 → `(base_idx, offset)`，再 `blocks[base_idx][offset]`。O(log n) + O(1)。
- `data_no(i)`：Fenwick 前缀和 + 1 → 层级标签的父号，**不需要任何附加数组**。
- 层级标签：`ChildRow.path` 直接给出 `1.2.1`，O(1) 拼（比 DBeaver 的父链还少一次遍历）。
- 展开/折叠：算一个 base 行的后代扁平表（O(后代数)），Fenwick 单点更新（O(log n)）。**不重建视图**。
- 数据变化（新结果 / 筛选 / 排序）：重建 `base` + 清 `blocks` + Fenwick 一次 O(n)。这发生在"数据到达"，不发生在滚动或展开。

**为什么不选"物化 + 预计算 `Vec<u32>`"（上轮的 A 方案）**：A 方案每次展开仍要重算后缀 O(n)；Fenwick 单点更新 O(log n)。A 是"物化后优化"，本提案是"不物化"。

### 3.3 渲染层

- **虚拟窗口**：**沿用 gpui-fast 的 `uniform_list`**——overscan（两侧各 2 视口）与行级 tile 缓存已由内核提供（§4.2），不需要自绘。只有在 §8「变更帧是否真瓶颈」实测为真、且 delegate 层局部重绘不足时，才降级为自绘：`ScrollHandle` + `on_scroll` 自算可见区间（gpui-fast 的 `uniform_list.rs` 自身也这么用）。
- 表头 sticky，与表体共用水平滚动坐标；行宽按内容定，不铺满整表。
- **单元格缓存**：`key = (row_id, col_id, style_version, width_bucket)` → `CellPaint { text: Arc<str>, kind, badge, style }`。裁剪、省略、徽标选择都在求值期做一次。
- **列级样式预解析**：`ColumnStyle { align, fg, bg, font }` 每列一次；逐格状态（已修改/冲突/只读/匹配）用位图（每列一个 `u64` 块）。

### 3.4 交互层

- 选区：`Selection { regions: SmallVec<[Rect; 2]>, anchor, focus }` — 多区域，对齐 DBeaver。
- 编辑：`EditTx { ops: Vec<CellOp { cell, before, after }> }` — 撤销按事务，对齐 `RS_EDIT_UNDO_LEVEL`。
- 键位：`GridCommand` 枚举 + 一张 `(binding → command)` 表，binding 只是表的投影。

### 3.5 分层边界

```
grid-core    纯数据：投影(Fenwick) + 样式解析 + 选区/撤销模型   ← 无 gpui 依赖，可全量单测
grid-view     虚拟窗口（沿用 gpui-fast uniform_list）+ 单元格渲染          ← 只依赖 gpui-base
result-panel 业务：工具栏 / 右栏 / 设置消费 / 导出
```

## 4. 逐维度对比与优劣

### 4.1 行视图与嵌套标签

| | 做法 | 成本 | 内存(n=10⁶) |
|---|---|---|---|
| 本仓现状（无筛选/排序/展开） | `view_rows = None`，行号 `row_ix + 1` | 每帧 30 次 | **0** |
| 本仓现状（筛选/排序/展开任一存在） | 物化 `Vec<RowRef>` + 数前缀 | 有展开：每帧 1.5×10⁷ 次比较（中段），3×10⁷（末尾）；展开动作 O(n) 重建 | 32B/行 × 10⁶ ≈ **32 MB**（按字段布局推算：`ArrayChild` 三 `usize` + 判别位，对齐后 32B；实现期应加 `size_of` 断言核实） |
| DBeaver | 惰性行对象 + 父链标签 | 每帧 30 × 深度 ≈ 60 次 | 视图 0；每帧分配 30 个对象 |
| dbdelve | 无嵌套，索引直取 | 每帧 30 次 | 视图 0 |
| **本提案** | 惰性投影：`base` 只存 `u32` 下标 + Fenwick + 块内顺序表 | 每帧 30 × log₂(10⁶) ≈ **600 次** | `base` 4 MiB + Fenwick 3.8 MiB（10⁶ 行）+ 展开行 16B/条 |

结论：本提案在"有嵌套 + 大规模"这一格上明显优于现状（1.5×10⁷ → 600），与 DBeaver 同阶且少一次对象分配。**同时要如实说明**：现状在"无筛选、无排序、无展开"时本来就不物化、行号 O(1)，与 dbdelve 打平——本提案的价值集中在"有展开"这一格，不在常规路径。

### 4.2 虚拟窗口

| | overscan | 行宽 | 快速滚动 |
|---|---|---|---|
| **本仓（gpui-fast 内核）** | **有：两侧各 2 个视口高**（`gpui-fast/fast/layers/paint.rs:863` `OVERSCAN_VIEWPORTS=2.0`）；缓存行在纯滚动帧既不 render、layout、prepaint 也不 paint（`fast/layers/lists.rs:5-11`） | 铺满整表宽 | 滚动只补新进入的行，**无白屏**（跳转/越界帧除外） |
| dbdelve（gpui-pre 内核） | **无**（只算可见区间） | 铺满，需 `max_w(content_width)` 修补（`result_grid.rs:2560-2564`） | 每帧重渲染全部可见行，快速滚动**白屏** |
| DBeaver（JFace 虚拟表） | 由平台控制，通常有 | 列宽独立 | 无白屏 |
| **本提案（自绘）** | 已有（无需再做） | 按内容定 | 无白屏 + 变更帧只重绘变更行 |

gpui-fast 机制的量化口径（其源码注释自述，非本仓实测）：统一列表滚动场景下，`scroll-child-view` 帧均值降 44%、`scroll-same-view` 降 21%，代价是 repaint 帧长约 1.7 倍（`fast/layers/paint.rs:860-862`）。

结论（订正后）：overscan 是**dbdelve 独有的缺陷**，本仓已由 gpui-fast 解决，不再需要自绘来补。行宽两家都未解决，但 dbdelve 已证明**在 delegate 层按内容收窄即可**（`max_w`），自绘不是必要条件。因此"自绘"的唯一剩余理由是**变更帧的重绘粒度**（见 §4.3），代价见 §5.2——换不起就该放弃这一刀。

### 4.3 单元格求值

| | 文本裁剪 | 样式 | 徽标 |
|---|---|---|---|
| 本仓现状 | 每帧每格 `truncate(300)`（`grid/cell.rs:125-162`） | 每格 `cell_style(kind, &type_style)`（`cell.rs:244`），30×20 = **600 次/帧**——**限 Repaint 帧**；纯滚动帧由 gpui-fast 行级缓存跳过，只算新进入的行（约 20 次） | 每帧按类型选（同上，限 Repaint 帧） |
| DBeaver | 每次绘制都算（`GridCellRenderer`） | 单元格级 | 有 `show_cellIcons`（已注释掉，`SpreadsheetPresentation.java:966`） |
| dbdelve | 每帧裁剪（`clip_to`，`result_grid.rs:2431-2471`） | 继承组件 | 无 |
| **本提案** | 求值期一次，进缓存 | 列级 20 次/帧 | 求值期一次 |

结论（订正后）：**滚动不是这一格的成本**——gpui-fast 的行级缓存在纯滚动帧把每格求值降到 0（只算新进入的行）。本仓的真实成本集中在 **Repaint 帧**（单元格编辑、筛选、排序、列宽变化、hover 变化）：那里仍是 600 次/帧。本提案的价值因此收窄为"把变更帧也降到 O(变更格)"，而不是"消除滚动开销"。

### 4.4 排序

| | 做法 | 成本 | 风险 |
|---|---|---|---|
| 本仓 | 下发 `sort_down` 钩子（`delegate.rs:1433`），宿主重查 | 本地 0，一次往返 | 依赖后端能力；大结果集重查慢 |
| DBeaver | 客户端 `curRows.sort(comparator)`（`ResultSetModel.java:1156`） | O(n log n) 比较，可能触发值解析 | 大表卡 UI 线程 |
| dbdelve | 先物化 `Vec<Vec<Option<SortValue>>>`（`result_grid.rs:1453`）再整行搬家（`:1496`） | 10⁶ × 20 = **2×10⁷ 个 SortValue**，数百 MB 级临时内存 + 整行移动 | 大表内存峰值高 |
| **本提案** | 沿用"下发优先"；本地兜底排序时排**索引**（`Vec<u32>`），不排整行 | 兜底 O(n log n) 比较但只搬 4B/行 | — |

结论：本仓现状在排序维度**本来就是最优路径**（下发），本提案只补"本地兜底时排索引而不是排行"。

### 4.5 内存

| 项 | 本仓现状 | 本提案 |
|---|---|---|
| 视图层（无筛选/排序/展开，n=10⁶） | **0**（`view_rows = None`） | 0（`base` 与 Fenwick 都不建） |
| 视图层（有筛选或排序，无展开） | `Vec<RowRef>` ≈ 32 MiB | `base: Vec<u32>` 4 MiB + Fenwick 3.8 MiB ≈ **7.8 MiB** |
| 视图层（展开 10 万子行） | Vec 再增长（子行也占 `RowRef`，≈ 3.2 MiB） | 块内 16B × 10万 ≈ 1.6 MiB |
| 每帧临时分配 | 0（但展开时每帧 O(n) 扫描） | 0（缓存命中）+ 少量 miss |
| 数据层 | 行块/事实档（既有） | 不变 |

### 4.6 可测性与门禁

现状 `crates/result_panel/src/grid/tests.rs` 约 6455 行，逻辑混在 delegate 里，复杂度无法断言。

本提案把纯函数层拆出后，不变量可以变成**门禁**：

- 计数器断言：渲染 30 行时 `row_at` 调用次数 ≤ 60；
- 等价性断言：旧 `row_label` 保留为测试参考实现，随机 500 种结构逐条比对；
- 内存断言：`size_of::<RowRef>()` 与"视图层内存 ∝ 展开块"的结构约束。

## 5. 本提案的劣势（诚实清单）

### 5.1 投影的 O(log n) 不如数组的 O(1)

无嵌套、行数又不大（< 10 万）时，`Vec` 下标直取就是最优，Fenwick 反而多 20 步。**只有在“有嵌套 + 大规模”时 Fenwick 才划算**。若要两全，可加“每 1024 行块前缀表”（4 KiB）把 O(log n) 降到 O(1)——但这是额外复杂度，建议先不做。

### 5.2 自绘容器的成本

自绘要自己承担：

- 滚动条外观与拖拽（组件现成）；
- 滚轮、触控板双指、Shift+滚轮横滚；
- PageUp/PageDown、Home/End、焦点滚动定位（`scroll_to_item` 现成）；
- 行高测量与 A11y 节点挂载（见 §5.5）；
- 测试平台下的滚动模拟。

保守估计 300 行 + 一套测试，是本提案最大的一块成本，也是唯一"可能做不完"的一刀。

### 5.3 迁移面广

`view_rows` 的消费点包括：行号槽、阅读顺序、复制、导出、排序、筛选、跳转、分组、统计、转置。全要改到 `row_at`。虽然入口统一，但等价性测试必须足够密——现有 `tests.rs` 可作为基线。

### 5.4 纯函数投影对"可变数据"的约束

投影假设 `base` 在两次数据变化之间不变。单元格编辑（`CellChange`）不改变行序，所以不影响投影；但**插入/删除行、客户端排序兜底**会改变 `base`，必须走"重建投影"路径。这意味着"编辑"与"结构变更"要分成两条通道，不能混在一个 `set_data` 里。

### 5.5 A11y

GPUI 0.10 有 A11y 支持；组件 `uniform_list` 自带节点，自绘容器**必须自己挂**行列语义节点，否则读屏不可用。这条容易被漏，且只能在真机验证。

### 5.6 与"不动 vendor"约束的关系

本提案**不需要改 vendor**：投影在纯 Rust 层，虚拟窗口沿用内核自带的列表层。此前"patch `uniform_list` 加 overscan"的方案**已无必要**——overscan 由 gpui-fast 提供，patch 反而会与内核机制打架。

## 6. 与两个竞品的定位差异

不是"全面更好"，而是"在特定组合下更好"。

### 6.1 相对 dbdelve

| 维度 | 谁更好 | 说明 |
|---|---|---|
| 无嵌套、中小规模 | **dbdelve** | 索引直取，零投影成本；本提案多一层 Fenwick |
| 有嵌套 | **本提案** | dbdelve 根本不支持子行，要支持就得引入投影 |
| 滚动平滑 | **本仓现状已领先**（不是本提案） | 同源组件、不同内核：本仓 gpui-fast 带 2 视口 overscan + 行级 tile 缓存，dbdelve 的 gpui-pre 两者皆无 |
| 排序内存 | **本提案** | dbdelve 排序物化 2×10⁷ 个 `SortValue`，本仓下发、兜底只排索引 |
| dev 编译性能 | dbdelve | 它有 `[profile.dev.package."*"] opt-level = 3`（`Cargo.toml:375-376`），本仓没有；这是与架构无关的独立项 |

### 6.2 相对 DBeaver

| 维度 | 谁更好 | 说明 |
|---|---|---|
| 嵌套灵活性 | DBeaver | 树模型天然支持任意深度父子导航与任意祖先查询 |
| 每帧分配 | **本提案** | DBeaver 每帧构造行对象；本提案零分配 |
| 标签成本 | **本提案** | DBeaver O(深度)，本提案 O(1) 查 `path` |
| 排序 | 各有取舍 | DBeaver 客户端可排（不重查），本仓下发（本地 0 成本） |
| 交互面 | DBeaver | 多区域选区、整体撤销栈、值编辑器等一整套；本提案只给模型，不含这些功能 |
| A11y / 平台集成 | DBeaver | 走了十几年 SWT 生态；自绘要自己补 |

### 6.3 本仓现状到底强在哪、弱在哪（订正版）

此前版本把现状写成"两头的劣化组合"，这个判断被后续实证推翻，订正如下：

**本仓现状领先的地方**

- 渲染层：gpui-fast 内核的 overscan（两侧各 2 视口）+ 行级 tile 缓存，纯滚动帧只渲染新进入的行。dbdelve 无此内核，快速滚动白屏。
- 排序：下发重查，本地 0；dbdelve 要物化 `Vec<Vec<Option<SortValue>>>` 再整行搬家。
- 视图内存：无筛选/排序/展开时为 **0**（`view_rows = None`），不是"每行 32B"。
- 嵌套：支持多维数组逐级展开，dbdelve 完全不支持。

**本仓现状落后或持平的地方**

- 行号：仅"存在数组展开"时才数前缀 O(n)（`view_rows.rs:682-695`），常规路径 O(1)。这是窄场景短板，不是常态。
- 变更帧：单元格编辑 / 筛选 / 排序 / 列宽 / hover 变化触发 layer `Repaint`，可见行 30×20 全部重算。这是**当前真正的性能短板**。
- 行宽：每行铺满整表，dbdelve 用 `max_w(content_width)` 收窄。
- dev 编译：无 `opt-level` 调优（dbdelve 有 `[profile.dev.package."*"] opt-level = 3`）。
- 交互面：无多区域选区整体撤销、值编辑器、A11y 语义节点（DBeaver 有）。

**结论**：现状是"数据分段 + 视图条件物化 + fast 渲染内核"的组合，相对 dbdelve 在**渲染与排序**上领先、在**编译配置与行宽**上落后；相对 DBeaver 在**每帧分配与嵌套标签**上领先、在**交互面**上落后。需要补的两处是"有展开时的行号"与"变更帧的重绘粒度"，不是推倒重来。

### 6.4 相对 dbdelve 的劣势清单（补齐，2026-11-28 实证）

§6.1 只列了 5 项，此处把"dbdelve 有、本仓没有（或更弱）"的点一次补全（L0 是过程中发现的崩溃级缺口，单独展开在 §11）。每条都给坐标与可做性，避免之后重复查证。

| # | 维度 | dbdelve | 本仓 | 影响面 | 严重度 |
|---|---|---|---|---|---|
| L0 | **首刀全量拉（亿级会崩）** | 驱动层读到上限即停（`Stopped::AtLimit`，`db/mod.rs:2560-2563`） | `client.query(sql)` 全量进内存后才 `truncate(10_000)`（`postgres_native.rs:660-663`、`sql_service.rs:817`）；三条通道均无 `setMaxRows`/流式 | 一亿行 = 十 GB 级内存，**执行首步就 OOM**；详见 §11 | **崩溃级** |
| L1 | dev 构建优化 | `[profile.dev.package."*"] opt-level = 3`（`Cargo.toml:375-376`，注释：GPUI 每帧做 layout/text shaping，不优化一滚动就掉帧） | 根 `Cargo.toml:282-288` 只有 `debug` 设置，**无 `opt-level`**；`.cargo/config.toml` 明确不写 `[profile.*]`（写了会被 cargo 忽略） | **只影响 dev 构建**；release 两家都是 opt 3，发布版持平 | 高（开发体验） |
| L2 | 行宽 | `max_w(content_width)` 把每行收窄到内容+固定列宽（`result_grid.rs:2560-2564`、`:950`） | 每行铺满整表宽 | 视觉（空白被行底色填满）、每行元素宽度 | 中 |
| L3 | 初始列宽 | 按 `Advances` 累计实际字宽估算（`result_grid.rs:144-190`、`:845`、`:863`） | 按 `ColumnKind` 给固定档（`table_impl.rs:52-67`），双击才按内容自适应 | 首屏可读性：长文本列偏窄、短列偏宽 | 中 |
| L4 | 字宽缓存 | `Advances` 跨帧缓存字符 advance（`result_grid.rs:144-190`） | 仅双击自适应时算一次（`grid/fit.rs`，有 sample 上限） | 自适应动作的单帧耗时；非常驻成本 | 低 |
| L5 | 本地排序兜底 | 纯客户端排序，任何结果集都能排（`:1453`/`:1496`） | **无兜底**：没有 `sort_down` hook 时排序菜单项根本不出现（`column_menu.rs:135-141`，`menu.rs:1142` 同口径） | 后端不支持下发排序时，用户无法排序 | 中 |
| L6 | 字段全量显示上限 | `FIELD_DISPLAY_LIMIT = 4000`（`result_grid.rs:42`） | 在 `crates/result_panel` 内**检索不到** `4000` 或对应上限 | 值查看器/完整文本路径遇到超大值时无硬上界 | 低 |
| L7 | 主题外部导入 | 支持 VS Code / Zed / 用户主题（`theme/vscode.rs`、`theme/zed.rs`、`theme/user.rs`） | 只有内置 `assets/themes/packs/<id>/theme.json` + `product-tokens.json`，无外部导入 | 样式支持维度；**用户 2026-11-27 已明确暂不主攻颜色** | 低（暂缓） |

**可做性与建议顺序**

- **L0：见 §11.2 的 L1+L2——这是止血项，优先级最高**（把「要多少行」变成驱动契约的一等公民，让各通道用自己的 API 停手；不改 SQL，因此没有方言问题。另：JDBC 通道目前是空壳，Oracle / SQL Server / DB2 完全查不了）。
- L1：改一行配置即可，但触发**全量重编依赖**（耗时 + 磁盘）。建议单独评估、单独提交，不与功能刀混在一起。
- L2：delegate 层按内容算行宽上限，**不换组件**；dbdelve 已证明可行。零风险，优先做。
- L3/L4：都需要"字宽度量"能力。本仓 headless 文本宽恒 0（`NoopTextSystem`），所以只能在真机验；若做，建议与 L2 合并成一刀（同一套度量）。
- L5：需要一套本地排序实现（按 `ColumnKind` 取比较键，索引排序而非整行搬家）。中等工作量，但能补一个功能性缺口。
- L6：一个常量 + 截断点，低风险。
- L7：按用户"先不管颜色"的口径，**暂不做**；若将来做，工作量最大。

**这些条目不改变 §6.1 的判定**：本仓在渲染内核、排序内存、嵌套能力上仍领先；L1–L7 是"工程收口项"，不是"结构性劣势"；**唯一例外是 L0**——它是会崩的功能缺陷，优先处置见 §11。

## 7. 迁移路线与验收

三刀，每刀可独立验收、可回退。

| 刀 | 内容 | 行为变化 | 验收 |
|---|---|---|---|
| 1 | `grid-core`：`base + Fenwick + blocks` 替换 `view_rows`，`row_at` / `data_no` / 标签 | 无（等价） | 等价性测试（随机 500 结构）+ 计数器断言 + 全量既有用例 |
| 2 | 渲染层：**先做零成本两项**——① 行宽按内容定（delegate 层 `max_w`，dbdelve 已证明可行，不换组件）；② 变更帧局部重绘（只 repaint 变更行）。**自绘 `VirtualGrid` 降为条件项**：仅在 profiling 证明变更帧仍是瓶颈、且①②不够时才做 | 视觉不变 | 既有 UI 契约测试 + 真机滚动（用户手验）；①② 可用 headless 计数断言 |
| 3 | `grid-core`：列级样式预解析 + 位图 + 单元格缓存 | 无（等价） | 样式快照对比 + 每帧调用计数 |

刀 1 与刀 3 是纯逻辑，可 headless 验收；刀 2 涉及真实渲染，需要用户手动目视。

## 8. 未验证项与风险

| 项 | 状态 | 说明 |
|---|---|---|
| `RowRef` 精确大小 | **已实测 32 B**（2026-11-28） | `crates/result_panel/src/rowset.rs::tests::row_ref_is_32_bytes` 已通过；改形状时该断言会失败并提示订正本文档 §8/§11 的内存估算 |
| gpui-fast 行级 layer 在本仓的实际命中率 | **未实测** | headless 测不到帧时间；需真机 profile，或用 `GPUI_SCROLL_LAYERS=0` 做 A/B 对照 |
| 变更帧（Repaint）是否为真实瓶颈 | 未实测 | 这是"是否要做自绘"的唯一判据，必须先测 |
| 自绘容器的滚动条与 A11y | 未验证 | 只有真机能验；若不可行，退化为"`uniform_list` + 预取带" |
| Fenwick 在 10⁶ 行下的重建耗时 | 推算 亚毫秒–1 ms | 需实测 |
| 单元格缓存的命中率 | 未测 | 依赖滚动模式（连续滚动命中高，跳跃命中低） |
| 自绘一刀工期 | 估算 300 行 + 测试 | 已降为条件项，不做则无此风险 |

## 9. 术语与坐标索引

- **物化视图**：把"第 i 行是什么"存成数组（`Vec<RowRef>`）。
- **惰性投影**：每次按需算出"第 i 行是什么"，不存数组。
- **索引算术**：投影只产出整数（行下标、`data_no`），不构造行对象。

关键坐标：

| 目标 | 坐标 |
|---|---|
| 本仓视图物化 | `crates/result_panel/src/grid/view_rows.rs`（`view_rows: Option<Vec<RowRef>>`） |
| 本仓数前缀 | `crates/result_panel/src/grid/view_rows.rs:692-695` |
| `RowRef` 定义 | `crates/result_panel/src/rowset.rs:33-57` |
| 本仓每格样式 | `crates/result_panel/src/grid/cell.rs:244` |
| 本仓排序下发 | `crates/result_panel/src/grid/delegate.rs:1433-1436` |
| gpui-fast 被启用的接线 | 根 `Cargo.toml:113`（`gpui-kit` features `gpui-fast`）→ `gpui-component?/gpui-fast` |
| 本仓渲染内核是 fast | `vendor/gpui-component/src/lib.rs:1-2`、`gpui-base/src/lib.rs:7-8`（`extern crate gpui_fast as gpui`） |
| 虚拟列表 overscan = 2 视口 | `gpui-fast-0.1.17/src/fast/layers/paint.rs:863` |
| 缓存行在纯滚动帧零重算 | `gpui-fast-0.1.17/src/fast/layers/lists.rs:5-11` |
| 只渲染缺失行 | `gpui-fast-0.1.17/src/fast/layers/lists.rs:1263-1275` |
| 列表 layer 免于降级 | `gpui-fast-0.1.17/src/fast/layers/policy.rs:226-231` |
| 建层需连续滚动 2 帧 | `gpui-fast-0.1.17/src/fast/layers/policy.rs:43` |
| 列表 layer 开关（默认 true） | `gpui-fast-0.1.17/src/fast/layers/lists.rs:79`（另有运行期 `GPUI_SCROLL_LAYERS=0`） |
| Table 的 uniform_list 稳定 id | `vendor/gpui-component/src/table/state.rs:3103-3105`（`"table-uniform-list"`） |
| dbdelve 无 gpui-fast | `dbdelve-ref/Cargo.toml:17-18`（只有 `gpui-pre =0.3.9` + `gpui-component 0.8.0`） |
| DBeaver 数据物化 | `ResultSetModel.java:406-429` |
| DBeaver 父链标签 | `GridRowNested.java:64-70` |
| DBeaver 客户端排序 | `ResultSetModel.java:1156` |
| dbdelve 全量物化 | `dbdelve-ref/src/result_grid.rs:2531` |
| dbdelve 排序物化 | `dbdelve-ref/src/result_grid.rs:1453`、`:1496` |
| dbdelve dev opt-level | `dbdelve-ref/Cargo.toml:375-376` |

## 10. 遗留问题与处置方案

按"需要谁动手"分类：**A 需你拍板**；B / C / H 我能做；X 是已证做不通、只需你确认取舍；F 是阻塞项。每条的验收口径都写成可断言的，避免"改完说不清对不对"。

### 10.1 A 类：待用户拍板

| 编号 | 问题 | 处置方案 | 成本 | 验收 |
|---|---|---|---|---|
| A1 | 是否启 `[profile.dev.package."*"] opt-level = 3`（§6.4 L1） | 在根 `Cargo.toml` 的 `[profile.dev.package."*"]` 加一行；`.cargo/config.toml` 不动 | 全量重编依赖，磁盘与耗时增长 | `cargo build` 通过 + 真机滚动观感（用户手验） |
| A2 | 样式口径：补 DBeaver 22 槽，还是引入外部主题导入 | **建议只补槽**（DBeaver `ThemeConstants.java:28-53` 的 22 槽 → `product_tokens`，当前仅 4 槽）；外部导入按"暂不主攻颜色"延后 | 补槽：小；外部导入：大 | 槽覆盖数从 4 → 22；主题切换不串色 |
| A3 | 行号槽下限 `RESULT_ROW_NUMBER_WIDTH=48`（`ui.rs:182`）是否降到 40 | 改这 1 个常量；`grid/tests.rs` 内 13 处引用该常量的断言会跟着动（由常量取值，改值即自适应，但 `>= -1px` / `>= -9px` 这类容差断言要复核）；1–2 位行号会窄 1–8px | 小 | 既有行宽用例全绿 + 真机目视 |
| A4 | 多层子行 `1.1.1` 把行号槽撑到约 72px 是否接受 | 若不接受，收法只有"子行不缩进"或"截断层级显示"，两者都偏离 DBeaver 真值；**建议接受** | 0 | 三层数组展开快照 |
| A5 | 迁移是否按 §7 三刀推进（刀 2 已降为条件项） | 建议：刀 1（投影）与刀 3（样式预解析）可做；刀 2 只做 L2+L5，自绘不做 | 中 | 见 §7 各行 |
| A6 | 能力开关是否接 settings 落盘（层级行号） | 见 10.3 C1；与既有 44 项偏好同通道（`crates/settings/src/model/result_panel.rs`，全 `serde(default)`） | 小 | 落盘后重启保持 |
| A7 | 结果集行数上限出厂值定多少（现 `MAX_QUERY_ROWS=10_000`，段大小 `segment_rows=1000`） | 建议出厂 **1000**（对齐 dbdelve 的 `PREVIEW_ROW_LIMIT` 与本仓段大小），允许调到 10,000 / 不限；"不限"必须给显式警告。详见 §11.2 S2 | 小 | 见 §11.2 |
| A8 | 是否采用 §12 的"能力分层续取"（keyset 优先 / rowid 兜底 / 预览降级）作为 §11.2 限流之上的续取方案 | 建议采用：它同时满足四条判据（亿级可浏览、内存恒定、不改语句、不跳行），而三家现有方案各缺一条。**先落 pg + duckdb 两通道，其余走预览降级** | 中-高 | 见 §12.7 |
| A9 | **统一度选档**：档 1（`query_limited` 语义统一）/ 档 2（`PageSource` 契约统一，兑现 `MetaBit::Streaming`）/ 档 3（全 JDBC 实现统一） | 建议 **档 2，按刀渐进**：刀 A 零风险先止血；刀 B 只定义接口、不改任何通道；谁实现谁获得真限流，未实现的自动退化。档 3 不可取（JDBC 空壳 + 放弃原生性能与类型保真）。见 §11.2「统一到什么程度」 | 小（刀 A）/ 中（刀 B 之后逐通道） | 见 §11.2 |

### 10.2 B 类：实证待补（不需要改行为）

| 编号 | 待验证项 | 方案 | 依赖 |
|---|---|---|---|
| B1 | `size_of::<RowRef>()` 是否 32B | **已完成 2026-11-28**：`rowset.rs::tests::row_ref_is_32_bytes` 断言通过，实测 32 B | — |
| B2 | gpui-fast 行级 layer 在本仓的实际命中率 | 同一份大结果集，分别以默认与 `GPUI_SCROLL_LAYERS=0` 启动，对比连续滚动时的帧时间/掉帧 | **需真机**（我不能启 GUI，需你跑或授权） |
| B3 | 变更帧（Repaint）是否真是瓶颈 | 同上，另测"改一个单元格 / 切一次筛选"的帧时间 | 需真机 |
| B4 | Fenwick 在 10⁶ 行重建耗时 | 纯 Rust bench（不依赖 gpui），`#[test]` 里 `Instant` 计时 | 无（headless 可做） |
| B5 | 单元格缓存命中率 | 需真机滚动模式采样；或用 B2 的日志替代 | 需真机 |

B2/B3 是**"要不要做自绘/局部重绘"的唯一判据**：若变更帧帧时间远低于预算，则连局部重绘都不必做。

### 10.3 C 类：功能缺口（本仓未实现对 DBeaver 的对齐项）

| 编号 | 缺口 | 处置方案 | 成本 |
|---|---|---|---|
| C1 | 层级行号开关（`hierarchy_row_number`）未实现 | settings 加 `bool`（出厂 `true`）；关闭时 `row_label` 直接返回 `data_no`、不拼层级点；行号槽宽度输入改为"关闭时按最大 `data_no` 位数"，回收缩进宽度；关闭时在状态栏或 tooltip 给出"层级以纯序号显示"的可见提示（避免用户误判父子关系） | 小 |
| C2 | readOnly 列头底内线 | 在 `render_th` 的 refine 阶段按列 `read_only` 铺一条内线；颜色取 `tokens.border` | 小 |
| C3 | 子行行号槽缺自己的三角 | 与父行同一套 `RESULT_ROW_EXPANDER_SIZE` 绘制，只是 `ml` 再进一级 | 小 |
| C4 | 右栏六页 `FocusHandle` / `zoom` / 12 个上游键位未接 | 每页一个 `FocusHandle` + `key_context`；`zoom` 接 `Div::zoom`；键位按上游 `keymap` 逐条挂 | 中 |
| C5 | 浮层宽度需测宽回调 | 引入 `measure` 回调后再算宽度；否则保持当前固定宽 | 小 |
| C6 | `clamp` 状态栏增强项去留 | 若形态已定，删掉残留分支；若未定，先不动 | 小 |
| C7 | **`has_more` 是推断不是事实** | `store/entry.rs:402-403` 一次性把 `has_more` 初始化为引擎的 `truncated`——把「结果被截断」当成「还能续取」。两者语义不同：前者说数据不完整，后者说下一段可取。档 2 的 `Page.has_more`（驱动/协议回答）落地后改为事实；在此之前至少要在注释里标明「这是乐观假设，续取可能失败」 | 小（改注释）/ 随刀 B（改语义） |

### 10.4 X 类：已证做不通 / 需取舍（不再重试）

| 编号 | 事实 | 处置 |
|---|---|---|
| X1 | 表头三角槽手形光标做不了（`Caret` 恒 16px、ghost 按钮 `cursor_default`、`Window::cursor_style` 为 `pub(crate)`） | 接受现状，不为此改 vendor |
| X2 | `set_selected_cell` 会 `scroll_to_item(.., Center)`，列头点击无法照抄"焦点不动"（D10-9） | 先读 DBeaver 真值再定：若真值也不动，则改 delegate 的 focus 路径绕过组件；否则接受居中 |
| X3 | 表头内容区右端固定比列宽窄 `offset_pr`（现 8px） | 接受；要撑满必须 patch vendor，影响全仓 |
| X4 | 选中行实心色做不了（`theme/schema.rs` `clamp_alpha` 封顶 0.2） | 接受（斑马与选中同源 `table_active`，语义不冲突） |

### 10.5 H 类：文档与注释卫生

| 编号 | 问题 | 方案 |
|---|---|---|
| H1 | `grid/header.rs:293` 注释写"抬到 40px"，与 `ui.rs` 的 `RESULT_HEADER_COMMENT_ROW_HEIGHT=50` 不一致 | 改注释为 50，并注明"两行 = 28 + 22 注释行" |
| H2 | `docs/architecture/editor/result-panel.md` 多处历史批次仍按旧值（chrome 57 / sides 16 / 行高 26 / 行号槽固定 48） | 逐条订正；已订正的只有 §5 锚点 |
| H3 | 本文档 §9 坐标表随 HEAD 前进会漂 | 坐标以"文件 + 符号名"为主，行号为辅（已按此写法，部分仍是行号） |

### 10.6 F 类：施工阻塞

| 编号 | 阻塞 | 处置 |
|---|---|---|
| F1 | `.git/index.lock` stale（0 字节、`02:45:36` 创建、无 git/IDE 进程持有） | 需你确认我删，或你执行 `Remove-Item -LiteralPath 'D:\RdataStation\RDS\RdataStation-v2\.git\index.lock' -Force` |
| F2 | 主工作区有 5 个他人未提交改动（`mysql_native.rs`、`data_objects/layout.rs`、两个测试、`panels-modules.md`） | 提交只用 `git add -- <精确路径>` + `git commit -F <msg> -- <路径>`，不碰这 5 个 |

### 10.7 建议的执行顺序

1. **先做 §11.2 刀 A（`query_limited` 默认实现）+ S2 出厂值**：契约就位（零风险、不改运行时行为）+ 上限从 10,000 降到 1000。这是唯一「不修就会崩」的项，且两处都是低风险；
2. **再做 A1 决策 + B4**（一个编译配置、一条 bench；B1 已于 2026-11-28 完成）；
3. **再做 §6.4 的 L2 + L5 + L6**（行宽、本地排序、字段上限，都是 delegate 层，不动 vendor）；
4. **然后 B2/B3 真机对照**——用数据决定"变更帧局部重绘"做不做；
5. **§12 分层续取按需**：先 pg + duckdb 两通道，只在确认会遇到"亿级浏览"时才铺满；
6. 自绘 `VirtualGrid` **不做**，除非 4 的实测证明它是唯一出路。

## 11. 超大结果集（亿级）：三家对照与本仓处置

本节回答"查询一亿行怎么办"。结论先说：**本仓目前会在执行的第一步就爆内存，DBeaver 与 dbdelve 都不会**。这是比 §6.4 任何一条都严重的缺口。

### 11.1 三家真值（全部代码取证）

| | 首屏取多少 | 怎么限的 | 滚到底之后 | 一亿行会怎样 |
|---|---|---|---|---|
| **DBeaver** | **200 行**（`ModelPreferences.java:354` `RESULT_SET_MAX_ROWS = 200`） | JDBC `setMaxRows`；`RESULT_SET_MAX_ROWS_USE_SQL` 默认 **false**（`:366`）→ **不改 SQL** | `RESULT_SET_AUTO_FETCH_NEXT_SEGMENT`（`ResultSetPreferences.java:44`）：滚到底自动取下一段 200 | 只持有窗口附近的若干段，**安全**；永远拿不到全量 |
| **dbdelve** | **1000 行**（`explorer.rs:14-15`，`ROW_LIMITS=[100,1k,10k,100k]`、`PREVIEW_ROW_LIMIT=ROW_LIMITS[1]`） | 关系预览：**把 limit 写进 SQL 的 LIMIT**（`actions.rs:80-82`）；查询 tab：**语句不改**，驱动读到上限就停（`db/mod.rs:2560-2563` `Stopped::AtLimit`；Mongo 还 kill cursor，`mongo.rs:4110` 注释） | 无自动续取，靠用户改档（4 档 + 无限制 `MAX_ROW_LIMIT=i64::MAX`，`explorer.rs:19`） | 默认**安全**；但用户选「无限制」时会真拉全量 → 全量物化 `Vec<Row>` 后 OOM |
| **本仓** | 名义 10,000（`sql_service.rs:50` `MAX_QUERY_ROWS`） | **驱动契约里没有「要多少行」这个入参**（`traits.rs:262` `query(&self, sql)`、`:283-287` `query_with_cancel(&self, sql, token)`），故各通道只能全量读：`client.query(sql)` 一次进 `Vec<Row>`（`postgres_native.rs:660-663` 与取消路径 `:704-707`），duckdb `row_data` 全量→arrow（`duckdb.rs:579-596`） | 之后才 `result.truncate(policies.row_cap(10_000))`（`sql_service.rs:817`） | **首刀 OOM**：`truncate` 发生在数据已全部进内存之后，对亿级无效。**JDBC 通道本身是空壳**（`jdbc/driver.rs:30-44` 三个方法全部 `NotSupported`，`JdbcDriver::new` 不建连），故 Oracle / SQL Server / DB2 目前完全查不了 |

**定性（订正）**：`MAX_QUERY_ROWS` 是**事后截断**。但根因不是"驱动没做流式"，而是**驱动契约里根本没有"要多少行"这个位置**——`Database` 的两个查询入口（`traits.rs:262`、`:283-287`）都不收行数，驱动除了全量读没有别的选择。三家都有这个语义（DBeaver 靠 JDBC 规范、dbdelve 靠自己的驱动读到 `Stopped::AtLimit` 就停，`db/mod.rs:2560-2563`），本仓在接口层面就缺。

**量级估算**：一亿行、5 列、每格平均 20 字节 ≈ `1e8 × (100B 文本 + 行结构开销)`，量级 **10 GB 以上**。而本仓三条通道都没有在读取阶段停下的能力，15 秒查询超时（`PG_NATIVE_QUERY_TIMEOUT`）也救不了——超时前内存已经涨上去了。

### 11.2 处置方案（订正版：限流是驱动契约的一等公民，不是 SQL 改写）

上一版给的 S0 是「展示通道把 SELECT 包成 `SELECT * FROM (Q) LIMIT cap`」。这个方案有两个硬伤，第一个被用户当场指出：

1. **方言**：`LIMIT` 不是所有库都认——Oracle 走 `ROWNUM` / `FETCH FIRST n ROWS ONLY`、SQL Server 走 `TOP n`、DB2 走 `FETCH FIRST`。为每个库拼对语法，等于自建一份方言表，而这正是本仓一直在避免的事。
2. **语句完整性**：包裹是**改写用户文本**。`FOR UPDATE`（包裹丢锁语义）、多语句、`INSERT ... RETURNING`、`EXPLAIN` 都要逐个排除；导出通道还必须与展示通道分开，否则「导出百万行」变成「导出 cap 行」。

**DBeaver 恰恰明确选择了不用 SQL**：`RESULT_SET_MAX_ROWS_USE_SQL` 默认 **false**（`ModelPreferences.java:366`），它走 JDBC `Statement.setMaxRows`（偏好名 `resultset.maxrows`，`ModelPreferences.java:238`；默认 200 在 `:354`）。**限流在 JDBC 规范里是一个 Statement 属性，不是一个 SQL 子句**——方言差异由各驱动内部吸收，Java 侧只传一个整数。

**这就是正确的设计方向：把「要多少行」提升成驱动契约的一等公民。** 本仓已有一处现成先例可抄——插件 sidecar 协议：`QueryRequest { sql, params, max_rows: u64（默认 1000）, timeout_ms }`（`plugin/src/sidecar/driver.rs:273-312`），回包 `QueryPage { has_more, cursor_id, truncated }`（`:240-255`）。这条通道把「限流 + 续取」参数化完了，只有内核 `Database` trait 没跟上。

#### 设计：四层

**L1 契约层（零风险，1 个文件）**——给 `Database` 加一个带默认实现的方法，**不动任何现有签名**：

```rust
/// 一次性查询，最多取 `limit` 行；`None` = 不限。
/// 默认实现 = 全量读 + 客户端截断，即当前所有驱动的既有行为。
async fn query_limited(
    &self,
    sql: &str,
    limit: Option<usize>,
    cancel: tokio_util::sync::CancellationToken,
) -> Result<QueryResult, CoreError> {
    let mut r = self.query_with_cancel(sql, cancel).await?;
    if let Some(n) = limit {
        r.truncate(n);   // 已有方法，shared/models.rs:141
    }
    Ok(r)
}
```

默认实现等于现状，所以**新增它不改变任何驱动的一次运行**——与本仓已有的默认回退惯例一致（`query_with_params` 回退到 `query`，`traits.rs:273-280`）。它唯一的产出是「接口就位」。

**L2 能力层（每通道一刀，各自用自己语言的机制，零 SQL 知识）**：

| 通道 | 用什么限 | 坐标（实证） | 改 SQL？ |
|---|---|---|---|
| PG native | 协议级 `Execute{max_rows}`：`Transaction::query_portal(&portal, max_rows: i32)` | `tokio-postgres-0.7.18/src/transaction.rs:246` → `query.rs:175-181` `frontend::execute(portal.name(), max_rows, buf)` | 否 |
| MySQL native | `conn.query_iter(sql)` 流式，取够 n 行后 `drop_result()` | `mysql_async-0.37.1/src/queryable/mod.rs:488`（`query_stream` 在 `:433`）；本仓调用点 `mysql_native.rs:726` | 否 |
| DuckDB | `Rows` 惰性，`next_chunk` 逐块拉，取够 n 行 break 并 drop | `duckdb-1.20001.0/src/row.rs:18`（`#[must_use = "Rows is lazy and will do nothing unless consumed"]`）+ `executed_result.rs:230` | 否 |
| SQLite | `stmt.query([])` 返回流式 `Rows`，take(n) 后 drop 自动 reset | `rusqlite 0.40`；本仓 `sqlite.rs:620-628` | 否 |
| JDBC | `Statement.setMaxRows(n)` | **通道空壳**（`jdbc/driver.rs:30-44`），要先做通道本身 | 否 |
| 插件 sidecar | 已有 `QueryRequest.max_rows` | `plugin/src/sidecar/driver.rs:282/303` | 否 |
| 未知 / 第三方 | 不覆写，走 L1 默认（全量 + truncate） | — | 否 |

**没有任何一条通道需要知道「LIMIT 怎么写」。** 这正是 DBeaver 从 JDBC 规范白拿到的那个好处。

两个必须提前说清的边界：

- **PG 的 portal 要显式事务，这不是长事务。** `BEGIN` → `prepare_typed` → `query_portal(portal, n)` → `COMMIT`，活一次取数的时长（毫秒级）。§12.2 论证的「不用游标做主线」针对的是**跨很多次取数挂同一事务**（阻碍 vacuum），两件事。
- **`FOR UPDATE` 的锁范围会被悄悄改变。** portal 只返回前 n 行，PG 只对已返回的行加锁——用户以为锁了全表，实际锁了前 n 行。`is_read_only_sql` 认不出 `FOR UPDATE`（它属读语句），所以 **PG 的实现里要探测 `FOR UPDATE` 并回退全量**，不静默改写锁语义。

**L3 能力位（可查询、可降级）**——**不必新增第 25 项**：`MetaBit::Streaming`（`capability.rs:44`）就是它，只需把它从「无界面键」名单（`:375-377`）挪进字典、补一个界面键。若之后需要区分「协议原语」与「客户端流」，再加三值标签（`Native` / `Stream` / `None`）；现状的 bool 已足够让状态栏分流：

- `true` → 「已取 N 行 · 滚动继续」
- `false` → 「N 行（预览，此驱动无法限流）」

**L4 设置层（已存在，不用新建）**——`segment_rows` 出厂 1000（`settings/src/model/result_panel.rs:62-69`，注释明写对齐 DBeaver `RESULT_SET_MAX_ROWS`；`result_panel/src/ui.rs:116` 同口径）。**所以「自定义取数行数」这个 UI 早就有了，缺的只是它从没被传进驱动**——L1+L2 接上即生效。

#### 统一到什么程度：把「声明」兑现成「契约」

「想在同一抽象驱动层统一实现」这个诉求，本仓**已经预留了位置**，而且项目自己写下了理由：

```rust
// crates/driver/src/capability.rs:375-377
pub const META_BITS_WITHOUT_UI_KEY: [MetaBit; 4] = [
    // 流式：`Database` trait 上没有流式接口（机制未接入），先不摆声明
    MetaBit::Streaming,
    ...
```

即：`DataSourceMeta.supports_streaming`（`traits.rs:162`）**已存在**、已被 `MetaBit::Streaming` 映射进能力字典（`capability.rs:44`）、各驱动**已声明**（`traits.rs:179/201/221/234`、`jdbc/driver.rs:18`、`wasm/driver.rs:18`、`sidecar/driver.rs:1156`），但因为接口不存在，它被登记进「无界面键」名单，实际无人消费。**这不是设计空白，是「声明跑在实现前面」。**

所以「在抽象层统一」的落地方式，是把 `Streaming` 兑现成接口，而不是给每个通道各加一个 limit 参数。

**统一度的三档**：

| 档 | 统一什么 | 不统一什么 | 代价 |
|---|---|---|---|
| **1 语义统一** | `query_limited` 一个入口、默认值、能力位、文案 | 「怎么停」——每通道一个薄覆写 | 小（刀 A 零风险） |
| **2 契约统一（推荐）** | 一个 `PageSource`，消费者只写一份代码 | 每个通道一个 `next_page` 实现；DuckDB/SQLite 只能退化 | 中 |
| **3 实现统一** | 全走 JDBC，真正一套代码 | 性能、原生类型保真 | 大（且 JDBC 通道是空壳） |

**为什么档 3 不可取、档 2 是上限**：DBeaver 能「一套代码」，是因为它站在 JDBC 之上——JDBC 规范把 PG / MySQL / Oracle / SQL Server 的方言收敛成了 `setMaxRows` 一个方法。本仓 native 通道各自站在原生协议上（`tokio-postgres` / `mysql_async` / `duckdb` / `rusqlite`），原语天然不对等：PG 有 `Execute{max_rows}`、MySQL 只有流、DuckDB/SQLite 是「不调 next 就算停」。**能统一的只有接口形状，不能统一动作。**

**档 2 的骨架**：

```rust
/// 驱动只实现这一个原子动作：从当前位置再取 n 行（n = 0 表示不限），
/// 并回答「还有没有更多」。限流 = 第一次只取 cap 行；续取 = 再取一次。
#[async_trait]
pub trait PageSource: Send {
    fn columns(&self) -> &[String];
    async fn next_page(&mut self, n: usize) -> Result<Page, CoreError>;
}
pub struct Page { pub rows: Vec<Row>, pub has_more: bool }

// Database 上：默认实现 = 现状（一次取完，包装成「一批就完」），
// 因此不覆写的驱动行为完全不变。
async fn open_pages(&self, sql: &str, cancel: CancellationToken)
    -> Result<Box<dyn PageSource>, CoreError> { /* SinglePage */ }
```

**档 2 的真实上限（必须知道）**：`Box<dyn PageSource>` 要跨 `await` 持有，而 DuckDB 的 `Rows<'stmt>` 借用 `Statement` 借用 `Connection`（`duckdb-1.20001.0/row.rs:19-24`），SQLite 同构——**本地句柄无法安全跨 await 持有**。所以：

- 可持真游标：PG（portal）、MySQL（`QueryResult`）、JDBC（`ResultSet`）、sidecar（`cursor_id`）
- 只能「单次取够 n 行」：DuckDB、SQLite

这直接决定续取的对等性：**前四类通道续取有标准 API；DuckDB / SQLite 与跨语句场景才需要 §12 的 keyset。**

**验收标记**：`open_pages` 一旦落地，`META_BITS_WITHOUT_UI_KEY` 里就要删掉 `MetaBit::Streaming`、并在字典里给它一个界面键；`capability::tests::every_meta_bit_is_accounted_for`（`capability.rs:515`）与「方向二」用例（`:677-685`）会强制表态——**这是本仓把「统一」从口号变成验收的现成机制。**

#### 与旧 S0 的取舍对比

| 维度 | 包 `LIMIT`（旧 S0） | `query_limited`（本节） |
|---|---|---|
| 方言 | 要按库拼 `LIMIT` / `FETCH FIRST` / `TOP` / `ROWNUM`，漏一个就报错 | **零方言知识** |
| 语句完整性 | 改写用户文本；`FOR UPDATE` / 多语句 / `RETURNING` 逐个排除 | **原样送出**（`FOR UPDATE` 由实现内部回退） |
| 通道误伤 | 必须按 `options.channel` 排除导出/脚本，漏了就「导出百万行变 cap 行」 | 导出通道**不传 limit**，结构上不可能误伤 |
| 降级 | 包不住就无解 | 不支持的驱动退回「全量 + truncate」= 现状 |
| 成本 | 一处改动，但语义责任大 | L1 零风险；L2 每通道独立可验 |

**结论：S0 降级为不做。** 它覆盖的场景已被 L1+L2 覆盖，而它新增的方言表与语句改写风险是净亏损。遇到既无流式也无 `setMaxRows` 的极端驱动，L1 默认实现仍可用——不防 OOM，但不比 S0 更差，且不改用户 SQL。

**剩余两条**：

- **S2 保留（最便宜）**：出厂上限从 `MAX_QUERY_ROWS=10_000`（`sql_service.rs:50`）降到 1000，与 `segment_rows` 同档。四层保证「不拿全量」，S2 保证「拿到的一千行被正确理解为预览」。
- **S4（服务端游标）不再是可选项，而是档 2 的通道实现**：`DECLARE CURSOR` + `FETCH` 与 portal 同族，但 `DECLARE` 必须跨语句持有 → 那才是长事务，所以只用于「同一事务内的严格快照」。

**本节解决不了的**：限流只解决「不 OOM」，不解决「滚到第 1000 万行」。而续取的对等性也不全覆盖：能持游标的通道（PG / MySQL / JDBC / sidecar）在档 2 下天然可续；DuckDB / SQLite（本地句柄不能跨 await）与跨语句场景没有协议原语，那部分才归 §12 的 keyset 兜底。

#### 落地刀数

| 刀 | 内容 | 风险 | 验收 |
|---|---|---|---|
| A | `traits.rs` 加 `query_limited` 默认实现（= 现状 + `truncate`） | **零**（不改任何驱动行为） | 全仓编译；`rds-result-panel --lib` 515 绿 |
| B | 定义 `PageSource` + `SinglePage`，加 `Database::open_pages` 默认实现（一次取完） | **零**（行为不变） | 新接口有单测；既有测试全绿 |
| C | PG（`prepare_typed` + `query_portal`）、MySQL（`query_iter`）、JDBC（`setMaxRows`，需先补通道）、sidecar（已有 `cursor_id`）实现真游标 | 低-中（需真机） | `n=10` 只回 10 行且 `has_more=true`；`FOR UPDATE` 回退全量；`drop_result` 必调 |
| D | DuckDB / SQLite 实现「单次取够 n 行」（break + drop） | 低 | `n=10` 返回 10 行；不跨 await 持有句柄 |
| E | 结果集层只消费 `open_pages`，不再直调 `query` | 中（只换取数调用，渲染层不动） | `rds-result-panel` 全绿 |
| F | 兑现 `MetaBit::Streaming`：从 `META_BITS_WITHOUT_UI_KEY` 移除、字典补界面键 | 低（测试强制） | `every_meta_bit_is_accounted_for` 与「方向二」用例绿 |
| G | 设置接线：`segment_rows` → 首屏 n；状态栏按能力分流三态 | 低 | 改设置后下一次查询生效 |

**刀 A 可以立刻做，且完全零风险**——它让契约就位，不改变任何运行时行为。

**与「性能敏感能力可关」的关系**：`segment_rows` 已在 settings 里、可改；「不限」这一档必须给显式警告——DBeaver 用 `CONFIRM_RS_FETCH_ALL`（`ResultSetPreferences.java:113`）做这件事，dbdelve 允许无限制却一声不响，本仓不该复刻那个隐患。

### 11.3 与 §6.4 的关系

这一条应记为 **L0**（置于 L1–L7 之前）：§6.4 之前列的 7 条是"体验/工程"差异，L0 是"亿级查询会崩"的功能性缺陷。修正后的优先级：**L0 > L1 > L5 > L2 > L3/L4 > L6 > L7**。

### 11.4 已有的提醒为什么防不住（提醒层 vs 防护层）

本仓**不是没有提醒**——已经有三条，且比 dbdelve 那套"四档数字"更能说明问题：

| 提醒 | 坐标 | 文案 | 触发时机 |
|---|---|---|---|
| 「还有更多」 | `grid/status.rs:173-175` `fetch_more_hint` | `还有更多 · 滚动到底继续加载` | 本段取满、可能有下一段 |
| 「已达单段上限」 | `grid/status.rs:180-189` `truncation_notice` | `已达单段上限 10,000 行 · 结果不完整` | 撞上限且已到底 |
| 「分段正确性」 | `grid/status.rs:170` `WINDOW_FETCH_NOTICE`（挂 tooltip） | `分段加载：每段重跑查询；无稳定 ORDER BY 时行可能重复或跳过` | 分段中或被截断 |

**三条的共同性质：全部发生在"数据已经在内存里"之后。** 它们回答的是"这份结果完不完整、能不能继续取、会不会跳行"，而不是"要不要只取这么多"。

对亿级查询，这个时序是致命的：`client.query(sql)` 返回之前，`truncation_notice` 的判定条件（`truncated_hint`）根本还没机会被求值——进程已经 OOM 了。**用户看不到那条提示，因为到不了画状态栏的那一帧。**

所以结论是"两层都要，且不能互相替代"：

- **提醒层**（已有，保留）：负责"告诉用户这份结果是什么状态"，是 §12.5 三态文案的现成承载点；
- **防护层**（缺，L0）：负责"根本不要拿到全量"，是 §11.2 的 L1+L2 要补的东西。

把这条写清楚的用处是：**不要以为"我们已经提示了风险就等于处理了风险"**——这正是"提醒"与"止血"最容易混淆的地方。

## 12. 更优设计：能力分层的续取（Keyed Window Fetch）

§11.2 解决"只取 n 行、不 OOM"；本节解决"滚到第 n+1 行及以后"。**在档 2（`PageSource`）下，这两件事是同一个原语的两端**——但续取的对等性只覆盖能持游标的通道（PG / MySQL / JDBC / sidecar）；DuckDB、SQLite 的本地句柄不能跨 await 持有，跨语句场景也没有任何协议原语，那才是本节 keyset 要兜的部分。**所以本节由"唯一续取方案"降为"兜底方案"，四判据与验收仍然有效。**

### 12.1 判据：四条同时成立才算更优

| 判据 | DBeaver | dbdelve | 本仓现状 | 本节设计 |
|---|---|---|---|---|
| 亿级可浏览（能翻到底） | ✅ autofetch 续取 | ❌ 只有固定档位，改档即重查 | ❌ 首步 OOM | ✅ |
| 内存恒定（与总行数无关） | ✅ 只持若干段 | ✅ 只持上限内行 | ❌ 持全量后再截 | ✅ 只持窗口 |
| 不改用户语句 | ✅ `maxrows.sql=false` | ✅ 查询 tab 不改（关系预览改） | ✅（但也没限流） | ✅ 默认不改 |
| 正确性（不跳行 / 不重复） | ❌ **无 ORDER BY 时会跳行**（本仓 `WINDOW_FETCH_NOTICE` 抄的就是这个痛点） | ❌ 不续取，故不暴露 | ❌ 崩，谈不上 | ✅ keyset 消除该缺陷 |

三家各缺一条，而 DBeaver 缺的正是**正确性**——这是"更优"最实的落点。

### 12.2 核心：按"有没有稳定键"分层续取

续取的可靠性取决于"能不能用一种不依赖 OFFSET 的方式定位下一页"。按能力三层：

| 层 | 条件 | 续取方式 | 备注 |
|---|---|---|---|
| **L-A keyset** | 结果有稳定有序键：用户 `ORDER BY` 的列 / 主键 / DuckDB、SQLite 的 `rowid` | `WHERE key > :last_key ORDER BY key LIMIT :n` | **O(1) 定位**，不随页数退化；无长事务 |
| **L-B rowid 兜底** | 无 `ORDER BY` 但底层表可访问 `rowid` / PG 的 `ctid` | `WHERE rowid > :last ORDER BY rowid LIMIT :n` | 只读预览场景成立；`ctid` 随 vacuum / 更新变化——**必须标注"表在变时可能漏行"** |
| **L-C 预览降级** | 聚合 / 计算列 / 联邦 / JDBC 通用驱动（拿不到稳定键） | 单次前缀 `LIMIT :n`（或驱动 `setMaxRows`），**不提供续取** | 状态栏明示"本视图不支持续取" |

**关键差别**：DBeaver 一律用 OFFSET 型续取，所以在 L-B/L-C 场景会跳行；本设计在 L-A/L-B 用键定位（不会跳），在 L-C 干脆**不承诺续取**并告知用户——把"悄悄出错"换成"明确不支持"。这比多翻几页更有价值。

**为什么不用服务端游标做主线**：PG 非 `WITH HOLD` 游标必须活在一个未提交事务里（长事务阻碍 vacuum、持锁）；`WITH HOLD` 会在 commit 时把剩余结果物化到服务端临时存储，对亿级同样不划算（此点按 PG 文档口径，**须实测确认**）。MySQL 服务端游标要求 `useCursorFetch` 且连接被独占。→ 游标适合"严格一致快照"，不适合做默认路径，只在用户显式要求"快照一致"时启用。

### 12.3 取数层：窗口 + 预取 + 占位行

- **窗口**：视口上下各 1 屏（与 gpui-fast 的 overscan 2 视口同构，取数层与渲染层的预留量一致，不会出现"渲染要求了但取数没给"）。
- **预取**：滚动接近窗口边界时异步取下一窗，不阻塞渲染；滚动快于预取时，**先放占位行（skeleton），到货后原地替换**——比"卡住等数据"体验好，也避免滚动位置跳动。
- **回收**：窗口 LRU，保留 ≤ 5 窗；离开窗口的行只保留 `RowRef`（32 B，§8 已实测），值释放。
- **能力探测**：`crates/driver/src/capability.rs` 已有 24 项能力字典（`CAPABILITY_DICTIONARY: [CapabilitySpec; 24]`），每项带 `Acceptance::{verified, unverified}` 标记——新增一项 `window_fetch`（值域 `Keyset / RowId / None`），初始标 `unverified`，实测后才转 `verified`。路由层按此选层，UI 不猜能力。

### 12.4 存储层：窗口行 + 单元格存储上限 + 原始值按需重取

窗口只有几屏行，但**宽表 + 大 JSON 仍可能爆**：200 行 × 每行 10 MB = 2 GB。所以存储层必须有两道闸：

1. **存储上限**：入窗口时按 `FIELD_DISPLAY_LIMIT`（与 dbdelve `:42` 同口径，本仓目前缺，见 §6.4 L6）截断存值；被截断的格打标记。
2. **原始值按需重取**：双击/值查看器要看全文时，用行定位键回查单格（PG 可用 `ctid`+列名，SQLite/DuckDB 用 `rowid`，MySQL 用主键）。**L-C 降级视图拿不到定位键 → 明确提示"该视图无法取回完整值"**，不假装能取。

这条是 DBeaver 有、本仓缺的（`RESULT_SET_BINARY_STRING_MAX_LEN`，`ModelPreferences.java:231`），我们此前只做了**显示**裁剪（`CELL_DISPLAY_LIMIT`），没做**存储**裁剪——差别是前者省像素，后者省内存。

### 12.5 呈现层：状态栏三态，不叫"预览"

| 状态 | 文案 | 触发 |
|---|---|---|
| 可续取 | `已取 1,000 行 · 滚动继续` | L-A / L-B，且已知还有更多 |
| 已到底 | `1,000 行（全部）` | 某页返回行数 < n，**无需 COUNT** |
| 不支持续取 | `1,000 行（预览，此视图无法继续取数）` | L-C，或用户手动"取全部"后仍超上限 |

比 DBeaver 好的点：DBeaver 的"末页 = 已抓到最后一行"语义模糊（用户不知道是"到头"还是"没取"）；三态把这件事讲清楚。dbdelve 的四档是"改档就重查"，本设计是"滚动就继续"，不打断用户。

### 12.6 代价与硬约束（必须提前知道）

| 约束 | 影响 | 处置 |
|---|---|---|
| 续取要"钉住"一个定位键 | 无键视图只能降级为预览 | 能力位在路由层判定，UI 只读结论 |
| 表在取数期间被修改 | L-B（ctid/rowid）可能漏行或重行 | 状态栏提示"表正在变化"；需要严格一致时改用游标（长事务，代价明示） |
| 每页一条 SQL | 翻 1000 页 = 1000 次 round-trip | 窗口预取把 round-trip 藏在滚动里；远端库延迟高时把 n 调大（与 `segment_rows` 同旋钮） |
| 能力位要覆盖 5 条通道 | pg / mysql / duckdb / sqlite / jdbc 各不同 | 先落 pg + duckdb（本地与主力），其余先走 L-C 预览（安全不倒） |

### 12.7 验收（可执行口径）

1. **正确性**：建 1 亿行表（无 `ORDER BY`），从第 1 行滚到末尾，抽样比对"页间无重复、无缺口"；再对同一表加 `ORDER BY` 复跑一遍 keyset 路径。
2. **内存**：滚动全程 RSS 峰值 < 基线 + `5 窗 × 段行 × 行宽`，且不随滚动距离增长。
3. **资源泄漏**：反复开关标签 50 次，服务端活动会话数回到基线（不残留游标/长事务）。
4. **降级**：聚合子查询结果（无键）→ 状态栏显示"不支持续取"，且不触发任何续取请求。
5. **断连**：取数中途 kill 连接 → 窗口清空 + 明确提示，不静默留半截数据。

### 12.8 与 §11 的关系

§11.2 的 **L1（`query_limited` 契约）至少要落**：L-A / L-B / L-C 三层都需要"别把全量交给我"这个前提。L1 只给契约、默认实现等于现状；L2 让每个通道用自己的 API 真停手（PG portal / MySQL 流式 / DuckDB·SQLite 惰性行 / JDBC `setMaxRows`），**不改一句 SQL，所以没有方言问题**。整条链的落点是 L1 → L2 → S2（出厂 1000）→ §12 分层续取。**即：§11.2 是止血，§12 是止血之后的正式形态。**
