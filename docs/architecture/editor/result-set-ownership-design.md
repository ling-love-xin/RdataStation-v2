# 结果集数据所有权设计：层间零复制 + 分页快照 + 版本门控

> 状态：**方案稿（待评审）**。基线：`wt-tb` @ `4c86d653`（`CellValue` 已抽成 `rds-cell`）。
> 关系：本文承接 `result-buffer-single-copy-design.md`（S0a/S0b/S1/S2/S3 那条线）与 `fetch-contract.md` 的取数契约，**不推翻**它们，只把「结果集内部常驻几份、谁来拥有」定死。
> 范围：只覆盖结果集这条链（`ResultEntry` → 面板 → 网格 → 导出/写回/洞察）。连接、导航、编辑器文本缓冲不在本文。

## 0. 结论摘要

现状不是"某处手滑多克隆一次"，而是**四层各自拥有整份数据、又没有共享句柄**：

- 权威层 `ResultEntry.rows: Vec<Vec<String>>`；
- 网格层 `ResultGridDelegate.rows: Vec<Vec<String>>`（另一份常驻）；
- 每次 `resync` 的投影 `GridPayload.rows`（整集克隆）；
- 列序重排 `reorder_by`（**逐格** `clone`）与洞察/分组投影的额外克隆。

修法（本方案）：

1. **单一所有者**：结果集数据只由 `ResultBuffer` 拥有，分页不可变；
2. **分页 Arc 快照**：追加 = 推入一页（O(1)），快照 = 克隆页指针表（O(页数)，几 KB）；
3. **版本门控同步**：内容没变（`(槽位, revision)` 相同）就不重灌，只同步状态；
4. **列序视图化**：显示顺序只做列索引映射，永不搬行；
5. **编辑 overlay**：基座不动，脏格另存；
6. **边界物化**：只有显示窗口、导出、IPC、落盘才生成文本/字节。

比"对齐 dbflux 一份 typed"更进一层的地方：dbflux 一份 typed 但**追加是 O(N) 重分配**、且只有单一消费者；本方案在"一份"之上再拿到 **O(1) 追加 + 多消费者共享（主网格/对比栏/分组页/洞察）+ 可按档降级**。

## 1. 现状取证（可复查）

### 1.1 一条数据的四段行程

```
驱动原生行（shared::Value）
  └─(1 次归一，move)─▶ CellValue（editor_ports::sql::cell）
        └─(落库即格式化，editor_result::cell_text)─▶ ResultEntry.rows: Vec<Vec<String>>   ← 权威（第 1 份）
              ├─(每次 resync，clone)─▶ GridPayload.rows                                  ← 第 2 份（瞬时）
              │     └─(move)─▶ delegate.rows: Vec<Vec<String>>                            ← 第 3 份（常驻到下次 sync）
              ├─(每次 resync，clone)─▶ 对比栏 compare_grid.rows
              ├─(洞察，clone)─▶ InsightRequest.rows
              └─(分组页，clone)─▶ group_snapshot.rows + 网格另一份
```

### 1.2 复制点清单

| # | 位置 | 动作 | 触发频率 |
|---|---|---|---|
| 1 | `app/src/editor_result_view.rs:144-159` | `rows: item.rows.clone()` | 每次 `resync` |
| 2 | `app/src/editor_result_view.rs:600, 635-648` | `sync_compare_grid` 再 `entry.rows.clone()` | 每次 `resync`（有对比结果时） |
| 3 | `result_panel/src/panel/events.rs:3860-3868` | `reorder_by` 对每行逐格 `row[*at].clone()` | 每次 sync 且 `column_order` 非空 |
| 4 | `result_panel/src/panel/lifecycle.rs:973-974` | `set_data` 接受整份行，旧份才释放 | 每次 sync（常驻第 2 份） |
| 5 | `result_panel/src/analysis.rs:179` | 洞察请求 `rows: entry.rows.clone()` | 每次洞察 |
| 6 | `result_panel/src/panel/lifecycle.rs:832-839` | 分组投影 snapshot `rows.clone()` | 每次分组页重排 |
| 7 | `app/src/editor_output_view.rs:148` | 输出视图 `entry.rows.clone()` | 每次输出视图刷新 |

`resync` 的调用点有 20+（`editor_result_actions.rs` 的复制/导出/筛选/排序/固定/切签、`editor_exec_pump.rs` 落库点等）。**结果区每做一次动作，就整集复制一遍。**

### 1.3 代价量化（实测，非估算）

`rustc` 实测本仓 `CellValue` 布局：**32 B/格**；`String` **24 B**；`Vec<u8>` 24 B；20 列一行 = 640 B（typed 头）。

- 20 万行 × 20 列 = 400 万格：**96 MB/份**（只算 `String` 头，文本堆另计）；
- 常驻两份 = 192 MB；每次 `reorder_by` 再逐格克隆一遍（文本堆也复制）；
- 100 万行 × 20 列：头 480 MB/份，两份 960 MB。

### 1.4 为什么会这样（四个叠加原因）

1. **所有权不可共享**：每层都是 `Vec<Vec<String>>` 所有权值；Rust 下"源保留 + 目标持有"只能 clone，没有 `Arc`/句柄。
2. **投影被设计成值快照**：`GridPayload` 是纯值结构，**没有 revision**，于是每次 sync 都重建一次快照。设计意图（render 纯读、面板吃不可变输入）是对的，缺的是"这份和上一份一样吗"。
3. **为了绕开迁移，主动把 `rows` 固定成字符串**：`result_panel/src/store/entry.rs:348-359` 注释写明："`rows: Vec<Vec<String>>` 有 300+ 处构造点…改类型要牵动 26 个 crate 文件"，所以另加 `nulls` 位图而不改行类型。代价是字符串形态被固化，后续所有消费者都围着字符串长。
4. **列序用"搬数据"实现**：`reorder_by` 把"用户拖出来的显示顺序"当成数据顺序，逐格重排。而 delegate 本来就有 `order_cache` / `data_column()`（`grid/view_rows.rs:265-282`）这套视图列映射。

### 1.5 哪些复制是必要的（不要一起砍）

| 复制 | 判断 | 边界理由 |
|---|---|---|
| entry ↔ 网格 / 对比栏 / 分组 | **浪费** | 同进程、同生命周期，应共享句柄 |
| 每次 `resync` 的 `GridPayload.rows` | **浪费** | 数据没变也复制，应由 revision 拦掉 |
| `reorder_by` 逐格重排 | **浪费** | 列序是视图属性 |
| 洞察请求、分组 snapshot | **可降为共享** | 同进程；仅跨进程才物化 |
| 显示窗口文本（每帧可见格） | **必要** | 成本 ∝ 屏幕面积（现有 R2） |
| 导出/落盘缓冲 | **必要** | 目标格式需要连续字节 |
| 撤销栈旧值 | **必要但应缩小** | 只存被编辑的格，不存整集 |
| IPC / 持久化序列化 | **必要** | 进程边界 |

一句话：**必要的复制只发生在离开进程、离开内存、离开可见窗口这三条边界上；现在的浪费全部发生在同进程的层与层之间。**

## 2. 设计不变式（R1–R6）

| # | 不变式 | 为什么 |
|---|---|---|
| R1 | 结果集数据**只有一个所有者**（`ResultBuffer`） | 多所有者必然多份 |
| R2 | 快照**不可变**；追加产出**新快照**（共享旧页），原子替换 | 读方（渲染/导出）永远看到一致版本 |
| R3 | 层间只传**句柄**（`Arc` + `revision`），不传整集 | 复制与行数解耦 |
| R4 | 写入（追加/编辑/清空）**必须 bump revision**；同步以 revision 判等 | 内容变化才重灌 |
| R5 | 列序/筛选/排序是**视图**，永不改数据；导出按视图列序、写回按逻辑列序 | 两种顺序本来就是两件事 |
| R6 | 文本/字节只在边界生成（窗口、导出、IPC、落盘） | 显示期格式化，成本随窗口 |

## 3. 数据结构原型

### 3.1 权威缓冲

```rust
/// 结果集的唯一所有者。分页不可变：追加只推入新页，旧页地址不变。
pub struct ResultBuffer {
    pages: Vec<Arc<[Row]>>,     // 一页 = 一次取数/一段追加
    len: usize,                 // 总行数（冗余保存，避免每次求和）
    revision: Revision,
    columns: Vec<String>,
    column_types: Vec<Option<ColumnType>>,
    nulls: NullBits,            // 与 pages 同形；随页一起增长
    meta: EntryMeta,            // sql / connection / channel / fetch facts / key_columns ...
}

/// 阶段 1 用 `String`（行为不变，先解结构）；阶段 2 换 `CellValue`（对齐 dbflux 的保真）。
type Row = Vec<String>;        // → Vec<CellValue>

/// 快照：克隆只复制页指针表，不复制任何一格的文本。
#[derive(Clone)]
pub struct Snapshot {
    pages: Arc<[Arc<[Row]>]>,  // 追加时新建外层 Arc 数组（长度 = 页数，通常 < 200）
    len: usize,
    revision: Revision,
    // 其余元数据用 Arc 共享
}
```

要点：

- **为什么外层也 `Arc<[...]>` 而不是 `Vec`**：外层数组长度是页数（500 行/页、100 万行 = 2000 页 → 2000 × 16 B = 32 KB），追加时复制它可忽略；而页内数据一个字节都不动。
- **为什么不用整块 `Arc<Vec<Vec<_>>>`**：整块 Arc 一旦共享，追加必须 `make_mut` 复制前 N 行——分页追加（这正是我们的取数形态）会退化成 O(N²)。
- **为什么不用 `RwLock` 共享可变缓冲**：渲染期逐格读会撞锁；GPUI 每帧的可见窗口读取不该有锁竞争。
- **为什么不引 `im` 等持久化容器**：每格一个节点头，内存反而比 `String` 更差；分页粒度已经够细。

### 3.2 消费面（唯一入口，读方只认它）

```rust
impl Snapshot {
    pub fn len(&self) -> usize;
    pub fn cell(&self, row: RowIx, col: ColIx) -> CellRef<'_>;   // 借用，不分配
    pub fn text(&self, row: RowIx, col: ColIx, mode: TextMode) -> Cow<'_, str>;
    pub fn iter_rows(&self, from: RowIx, count: usize) -> impl Iterator<Item = RowRef<'_>>;
}

pub enum TextMode { Grid, Copy, Export }   // Grid → as_grid_text（NULL 字面）；Copy/Export → as_text（NULL 空字段）
```

- `RowIx → (page, offset)`：页大小固定时 O(1)；不固定时用**页前缀和 + 二分**（页数 ≤ 2000，log2 ≈ 11 次比较）。
- `text()` 对 `String` 载体近乎零成本（`Cow::Borrowed`）；对 typed 载体只对可见格格式化（`Cow::Owned`）。
- **复制 / 导出 / 写回都走 `iter_rows`**，不再要求"整份 `&[Vec<String>]`"签名——这是砍掉克隆的关键：签名一改成切片，调用方就必须先物化一份。

### 3.3 列序：视图映射，不搬数据

```rust
/// 视图列序（用户拖拽/隐藏/冻结的结果）→ 逻辑列序。渲染、导出、复制按它取列。
pub struct ViewColumns {
    order: Vec<usize>,           // 逻辑列下标序列（已剔除隐藏列）
    frozen: Vec<usize>,
}
```

- 删掉 `reorder_by` 的搬行，`set_data` 只接收"逻辑行列 + ViewColumns"；
- **写回 SQL / INSERT / UPDATE 仍用逻辑列序**（现状就是：`editor_result_exec.rs:548-590` 用的是 `entry.columns` + `entry.rows`）；
- **导出按视图列序**（用户看到什么导出什么），由 `encode` 接受 `ViewColumns` 做列映射，而不是喂一份已重排的行。

> 现状偏差记录：`encode_rows_at`（`export/encode.rs:70-99`）的表头用的是 `entry.columns`（逻辑序），而 `visible_rows_for_export()` 给出的是视图序——两者一旦同时启用就会错列。这也是"搬行"方案的副作用；视图化后这个歧义消失。

### 3.4 编辑 overlay

```rust
pub struct Edits {
    cells: BTreeMap<(RowIx, ColIx), Option<String>>,  // None = 标记为 NULL
    revision: Revision,                                // 编辑也要 bump，让网格重画而不重灌
}
```

- 基座（Snapshot）不动；渲染/导出/写回取 "overlay 优先，否则快照"；
- 与 RustGrid 同形态（`edits: BTreeMap<(usize, usize), Option<String>>`，`session.rs:825`），但**撤销栈只存被编辑格**，不存整集；
- 行级新增/删除仍走现有的 `rowset` 叠加层，不并入 Buffer（保持职责分离）。

## 4. 同步协议（版本门控）

`GridPayload` 从"整集数据快照"改成"句柄 + 版本"：

```rust
pub struct GridPayload {
    pub snapshot: SnapshotSlot,   // Empty | Handle(Snapshot) | Placeholder
    pub revision: Revision,       // 与 entry 的 revision 同源
    // 列/类型/注释/null 全部从 Snapshot 读，不再逐项搬
}
```

面板侧：

```
if (slot_id, revision) == last_synced { 只同步状态（选中/工具条/可编辑/脏格），不碰 set_data }
else { 原子替换 delegate.snapshot = Some(snapshot.clone()); 重建 view_rows; last_synced = (slot, revision) }
```

收益：

- 切签、固定、导出、复制、切对比栏 —— **0 次整集复制**；
- 顺带修一个现存隐患：`set_data` 会清 `sort / filter / column_widths / hidden / frozen`（`grid/delegate.rs:851-895`），现在每次 sync 都重灌再回填，属于"无谓重置"；门控后状态不再被反复拆装。

## 5. 分档（与既有取数契约咬合）

同一消费面，三种后端：

| 档 | 载体 | 触发 | 常驻成本 |
|---|---|---|---|
| 1 主档 | 堆内分页 typed（`Vec<CellValue>`） | 默认 | 32 B/格 + 文本堆 |
| 2 紧凑档 | 堆内分页 packed 文本（`Box<str>` + `[u32]` 偏移，dbdelve 形态） | 超 `TIER_SWITCH_BYTES`（建议 64–128 MiB） | 4 B/格 + 文本 |
| 3 底盘档 | DuckDB 表 / parquet（行号窗口读） | 超内存闸门（256 MiB）或硬上限（100 万行） | Rust 堆 ≈ 可见窗口 |

- 阈值命名沿用设计稿 R5：转档阈值必须严格小于取数硬上限；
- 档间切换是 **move + 释放**（R2），不"先建新的再删旧的"；
- 档 3 需要补"按行号窗口读 DuckDB 表"（现状 `FactFrame::value_at` 在表档释放列式数据后直接报 `RowIndexOutOfRange`，`shared/src/fact.rs:209-226`）——这是 S3 的内容。

## 6. 与竞品的取舍（为什么"更优"而不是"照抄"）

| | 单份 | 追加成本 | 多消费者共享 | 类型保真 | 大结果 |
|---|---|---|---|---|---|
| dbflux | 是（typed `Vec<Vec<Value>>`） | **O(N) 重分配**（编辑器又限 1 万行，掩盖了这一点） | 单消费者 | 强（Decimal/时间/JSON） | 不支持（截断） |
| RustGrid | 是（`Arc<Vec<Vec<CellValue>>>`） | 每页新建整块 Arc（O(N)，封顶 20 万行） | 网格共享 | 中（7 变体，无 Decimal/时间） | 封顶 20 万 |
| DBeaver | 是（`List<Object[]>`） | 分页 200，续取重跑 SQL | 单视图 | 强（JDBC 类型 + LOB 惰性） | 靠分页，不靠内存 |
| dbdelve | 是（packed 文本） | O(页) | 单视图 | 弱（仅列级） | 强（内存最省） |
| **本方案** | 是（分页 Arc 快照） | **O(1) 追加 + O(页数) 快照** | **是（主/对比/分组/洞察）** | 分阶段：先 String，后 typed | 三档 |

本方案的"更优"只在三点上成立，也只在三点上要求验证：

1. **追加不是 O(N)**——滚动取数 500 行/页时，dbflux/RustGrid 的整块 Arc 都会随页数变慢；
2. **多消费者共享**——对比栏、分组页、洞察不需要各自复制一份；
3. **可按档降级**——dbflux/RustGrid 到上限只能截断，我们有 DuckDB 可接。

代价也要写清：**多一层消费面（`Snapshot::text`），所有读行的地方都要改用它**；`CellValue` 的 typed 化会牵动 300+ 夹具（放到阶段 2，且可用 `From<Vec<Vec<String>>>` 让夹具只改类型别名）。

## 7. 落地刀序（每刀：分支 → 一刀 → 验证 → 提交 → 合 main → 删分支）

| 刀 | 内容 | 验证（反向断言） |
|---|---|---|
| **A** | 列序视图化：删 `reorder_by` 搬行；delegate `set_data` 只收逻辑行 + `ViewColumns`；导出/复制按视图列序映射 | 切换列序前后 **行数据指针不变**（`String::as_ptr` 断言）；导出表头与数据列对齐 |
| **B** | 版本门控：`ResultEntry` 加 `revision`（落库/追加/编辑 bump）；`GridPayload` 带 `(slot, revision)`；相同则跳过 `set_data` | 切签/固定/导出后，网格持有的行缓冲**指针与 entry 相同**；`sort/filter/列宽` 不再被重置 |
| **C1** | `ResultBuffer` + `Snapshot`（**仍用 `String` 载体**）；`set_data` 换 `set_snapshot`；主网格/对比栏/分组/洞察全部持快照 | 追加 2 页后：旧页 `Arc::as_ptr` 不变、快照克隆计数 +1；常驻份数 = 1（用强引用计数断言） |
| **C2** | 载体换 `Vec<CellValue>`（对齐 dbflux 类型集合：Decimal(String)/Date/Time/DateTime/Json/Bytes/BlobRef）；排序写类型比较器（Decimal 按 scale）；编辑 overlay | `NULL ≠ "NULL"`、`Float(1.0) ≠ "1"`、`Decimal("9.9") > "10.0"` 的排序断言；导出文本与阶段 1 逐字节一致 |
| **D** | 分档：`TIER_SWITCH_BYTES` 触发 packed 档；`FETCH_HARD_CAP_BYTES` 触发落盘；补 DuckDB 按行号窗口读 | 100 万行落盘后窗口读回内容一致；Rust 堆不随行数增长 |

> A/B 与类型无关，风险最低，先止血；C1 把"一份"变成结构保证；C2 才谈保真；D 才谈大结果。**不要先做 C2 再做 C1**——否则 300+ 夹具改两遍。

## 8. 明确不做

- **不做零转换投影**（`ValueRef<'a>` 直接借驱动缓冲）：生命周期绑到结果槽、跨 IPC 要物化、四驱各写一套 `RowSource`；收益（省掉 32 B/格）与代价不匹配，留作后续评估（见 `result-buffer-single-copy-design.md` §8.1）。
- **不做"Arrow 为唯一来源"**：行式协议转列式是纯往返，已被 S0a 系列纠正。
- **不改必要的边界复制**（导出缓冲、IPC、落盘）。
- **不在本方案里导入/迁移/库间对比**（用户已划出的独立大块）。

## 9. 待拍板（评审时定）

1. **C1 载体**：先 `String` 还是直接 `CellValue`？我推荐先 `String`（隔离类型迁移风险），C2 再换——但若接受"一次做完"，可合并为单刀，代价是单刀体量大。
2. **导出列序**：按视图列序（用户所见）还是逻辑列序（现状 `entry.columns`）？我推荐视图列序，并在 `encode` 里显式映射。
3. **BLOB 阈值**：`BlobRef` 在多少字节以上不进内存（建议 1 MiB/格，与 DBeaver 的 LOB 惰性口径一致）。
4. **A 刀是否顺带修 `delegate.rs:834` 的错误注释**（"网格不持有第二份真值"与事实不符）。

## 10. 实施记录（与 §9 的裁决）

已拍板：**直接 `CellValue`**（不做 String→typed 迁移）；导出**与渲染解耦**、列序取 SQL 逻辑序（E 的"按显示列序"已被 H 取代）；`BlobRef` 阈值 1 MiB；修错误注释并删脏代码。据此刀序调整为 A → C1（typed 容器）→ C2（句柄 + 修订号门控）→ C3（typed 网格）→ D。

| 刀 | 提交 | 落点 | 验证 |
|---|---|---|---|
| A | `8e33bac3`（merge `50ee57e6`） | 列序只做视图映射；删 `reorder_by` / `apply_column_order` 搬行；`view_column_indices` 成为"用户看到的列序"唯一来源 | 542 passed；`set_display_order` 成本与行数无关 |
| C1 | `5a7464c9`（merge `f7c56b64`） | `ResultEntry.rows: Rows`（`CellValue` 页 + `Arc<[Row]>` + revision；页 500 行）；追加推新页、改格只复制一页；文本只在边界物化；`is_null` 先认 `CellValue::Null` | 547 passed（含分页 / 快照 / 页级复制 5 条） |
| C2 | `b85246ba`（merge `419245ec`） | `GridPayload.rows: Rows`；`delegate.set_data` 按（修订号 + 列形状）门控，同内容直接返回（sort / filter / 列宽不再被拆装）；`clear()` 复位修订号 | 548 passed（新增门控用例）；app 26+6+7 |
| C3 | `a59d2e78`（merge `c2474e31`） | `delegate.rows: Rows`——网格不再物化整份文本矩阵；`Rows` 新增 `text_cow` / `grid_text_cow`（文本格借出、数值格现格式化）；取值 / 复制 / 查找 / 统计 / 文本视图 / 整份 TSV 全走 typed；排序换 typed 比较器（`Int` / `Float` 数值序、`Text` 数字串沿用旧 `parse` 口径、NULL 最前）；筛选逐格走 `CellValue` | 549 passed（新增 typed 渲染 / 排序用例）；app 26+6+7 |
| C4 | `8e1855b2`（merge `aeb05022`；转置补 `3a081462`）+ `82a3ffe6` | 编辑 overlay 落地：`ChangeSet::overlay()` 投影**所有状态**（Pending / Committed / Conflict）的改后值；`delegate.edits: BTreeMap<(行, 列), Option<CellValue>>`（`None` = 真 NULL）；`row_cell_text` 与 `cell_is_null` "overlay 优先、否则基座"，基座 `Rows` 不动（不 bump revision，排序 / 筛选 / 列宽不被拆）；`ResultSyncInput.edits` 随投影传入；转置视图同口径（`transpose_cell` / `cell_is_null` 也 overlay 优先） | 550 passed（新增 overlay 显示 / 基座不变用例）；app 26+6+7 |
| E | `85516327`（merge `418da72d`）+ `762b32f8`；**已被 H 取代** | 导出按**用户显示列序**（`delegate.ordered_column_indices()` = 全部列按显示序，**隐藏列仍导出**）；`export::encode_view` 把列名 / 行文本 / `NullBits` 同一套置换后复用既有编码；app 导出时从主网格取当前序，拿不到就按数据序 | 552 passed（新增列序 + NULL 对齐用例）；app 26+6+7 |
| G | `2e374f9d`（`ae414285` 补文案） | Parquet / XLSX 改走 **DuckDB COPY**：`export_result` 判 `format.is_duckdb_backed()` → `export_via_duckdb`（后台调 `engine::services::execution_service::export_rows_via_duckdb`，临时表必 DROP）；`duckdb_view_rows` 把 `Rows` 按给定列序转 `(列名, JSON 行)`——NULL 走 JSON null；**整列非 NULL 值同族才给真类型**（全 `Int`/有限 `Float` → number，全 `Bool` → bool，混族 → `VARCHAR` 展示文本），避免 JSON 推断失败；文本档仍走 `export_body`（纯编码层对这两档回绝，防误调） | engine `duckdb_export_probe` 3 passed；app lib 41 passed（新增「列序 + NULL + typed 数值」用例）；app 26+6+7 |
| H | `8b43c101`（merge `f592ead7`） | **导出口径与渲染解耦**：`export_result` 不再读网格（不看调序 / 隐藏 / 滚动 / 未提交编辑），文本档改回 `export::encode`（列序 = `entry.columns` 逻辑序）；DuckDB 档 `duckdb_view_rows(..., &[])`（身份序）。依据：导出对象是 SQL 结果集本身，不是渲染投影 | app lib 41 passed；app 26+6+7 |
| I | `6e188fe2`（merge `9258efa6`） | **导出口径再收紧：导出 = SQL 的全部结果**。`has_more` 且只读查询时**重执行一次**取全量（`WorkbenchSqlGateway::query_directed(FetchDirective::everything())`，引擎 `FetchAllBudget` 100 万行 ∧ 256 MiB 仍生效），再编码 / `COPY` 落盘；写语句不重跑（避免二次写入），以已抓行为界并提示。`Rows::null_bits()` 从 typed 载体读逐格 NULL 真值（字面 `"NULL"` 不算 NULL），供全量条目保真导出 | panel 553 passed（新增 `null_bits` 用例）；app lib 41 |
| J | `04a32a8d`（merge `5834e212`） | **回执入口不再文本化（最后一处类型丢失点）**：`entry_of` 改走 `ResultEntry::success_cells`——行值 move 进 `Rows`，NULL 保持 `CellValue::Null`，位图用 `Rows::null_bits()`，列类型沿用驱动 `type_name`；删 `cell_text`。显示口径不变（`grid_text` 把真 NULL 渲染成字面 `NULL`）；删行定位改用 `Rows::matrix_grid_text()`，避免 typed NULL 在文本矩阵里落空串后定位成 `WHERE k = ''` | panel 553 passed；app lib 41；集成 26+6+7+14+9 |
| K | `0a53f549`（merge `fb41748c`） | **追加段零复制 + 位图合并**：`Rows::append_rows` 直接把新段页指针搬进容器（去掉 `Vec<Row>::from` 的逐行物化）；`ResultEntry::append_row_matrix` 追加后 `merge_nulls`——同形状 `Exact` 拼位，否则重扫。原因：typed NULL 的文本口径是空串，位图不覆盖后段时导出 / 分析桥接会把它当空串 | panel 555 passed（新增页指针共享 / 跨段 NULL 用例）；app lib 41；集成 26+6+7+14+9 |
| L | `2cc8b53e`（merge `8af9cd85`） | **文本档导出不再先物化整份矩阵**：`encode.rs` 引入 `RowSet::{Text, Typed}` 读口——`Typed` 直接 `&Rows` 逐格 `text_cow`（文本格借用、数值格现格式化），删 `RowTruth`；新增 `encode_typed(entry, format, table, key)`，app 的 SQL Updates 改走它，不再 `matrix_text()`。NULL 判据：typed 先认 `CellValue::Null`，非 Null 格再问位图（`Exact` 读位、`Unknown` 退回文本判据）——否则文本矩阵建出来的 entry 会把真 NULL 写成字面 `"NULL"` | panel 555 passed；app lib 41；集成 26+6+7+14+9 |
| M | `eb57598b`（merge `b4d872cb`） | **DuckDB 导出不再整份物化 JSON 行**：engine `create_temp_table_internal` 拆出 `create_temp_table_shell`（建空表 + 登记）与 `insert_json_rows`（灌一批），新增 `export_rows_via_duckdb_batched(columns, types, row_count, batch_rows, rows_at, path, format)`；app `duckdb_view_rows` 换成 `duckdb_export_plan`（列序 + 列类型 + 每列 JSON 形态，类型扫 typed 行一遍算出、不分配字符串）与 `duckdb_rows_chunk`（只物化一批），两个调用点按 10000 行一批。列类型收紧：数字列出现过 `Float` 就 `DOUBLE`（`Int` 升宽），混族一律 `VARCHAR` | engine export_tests 4 passed（新增加批 5 行切 2/2/1 + NULL + BIGINT 不退化）；app lib 41；集成 26+6+7+14+9 |
| N | `4bcf6cb4`（merge `fc45cddf`） | **文本档导出流式写盘**：五个编码器（CSV / JSON / INSERT / SQL Updates / WHERE）改成向 `&mut dyn Write` 边读 `RowSet` 边写；`encode()` / `encode_typed()` 签名不变、内部写到 Vec<u8>（不再两套逻辑），新增 `encode_typed_to` / `encode_to`；app `write_text_export`（File → BufWriter → 编码 → flush）接两条导出路径，`export_body` 降级为 `cfg(test)`。SQL Updates 流式版先扫键值算跳过行数，前缀与旧版逐字节一致 | panel 555 passed；app lib 41 + 新增「流式与 encode 逐字节一致」1 passed；集成 26+6+7+14+9 |
| O | `5a7891e7`（merge `a9540510`） | **写回不再物化整份矩阵**：新增 `commit_updates_cells` 直接读 `Rows`，按 `pending_by_row` 的行号取键值（`grid_text_cow` + `CellValue::Null` / 位图判空）；旧 `commit_updates_rows` 保留为测试/手工矩阵兼容入口（转 `Rows` 后走同一份逻辑）；app 写回改传 `&entry.rows`。原先只要改几十格，也要先 `matrix_text()` 整份（1M 行 × 20 列 ≈ 数百 MB） | result_panel changes 24 passed（新增 typed 键用例）；app lib 42 passed |
| P | `7b2fc912`（merge `edb0a59d`） | **分组页投影改吃 typed `Rows`**：`set_group_projection` / `write_group_grid` 收 `Rows`（网格 `set_data` 直接接页指针），宿主不再 `matrix_text()`、面板不再 clone 文本给快照；新增 `Rows::reorder`（行序未变返回 clone 共享页，真变才重建一份）；`arrange_group_order` 取代 `arrange_group_rows`（只算行序、不改矩阵）；快照固定存**原始行 + 未置换位图**，每次换排序从原始口径重算。顺带修一个真 bug：旧实现快照里存的是「已置换位图 + 已排序行」，二次换序会把 NULL 算到隔壁分组 | result_panel 556 passed（分组位图对齐用例覆盖两次换序）；app lib 42 passed |
| Q | `75d4d51d`（merge `d05eadc4`） | **删行写回也不再物化整份网格**：新增 `commit_deletes_cells`，按 `deleted` 行号现读 `Rows` 键值（`CellValue::Null` / 位图 / 文本判据三档）；旧 `commit_deletes_rows` 保留为测试/手工矩阵兼容入口；app 删行改传 `&entry.rows` + `Some(&entry.nulls)`。原先删几十行也要先 `matrix_grid_text()` 整份（O 刀同类的漏点） | result_panel 557 passed（新增 typed 删行用例：Int 键 / 真 NULL 跳过 / 字面 "NULL" 靠位图照常生成）；app lib 42；app 集成 20 个 test binary 全绿 |
| R | `57c0a291`（merge `a16fac5f`） | **分析桥接改持 typed `Rows`**：`AnalysisRequest.rows` 由 `Vec<Vec<String>>` 改为 `Rows`，`request_for` 传 `entry.rows.clone()`（共享页，不物化矩阵）；执行侧按需逐格取文本，降级档才格式化。虽然当前仍无生产调用点，但先把接口钉成零复制口径，避免将来接线时再引入一份整集文本 | result_panel 557 passed（新增断言：桥接 `rows.revision()` 与 entry 相同，证明确实共享页） |
| S | `45907715`（merge `6140317c`） | **DuckDB 导出保住声明类型（类型保真第一刀，不动载体）**：临时表仍按值的物理形态建（`VARCHAR` / `BIGINT` / `DOUBLE` / `BOOLEAN`），`COPY` 时按 `entry.column_types`（驱动原始类型名 + `ColumnKind`）生成投影 `CAST`——`DECIMAL` 按 `numeric(p,s)` 校验整数位/小数位、`DATE` / `TIME` / `TIMESTAMP` 按 chrono 校验（带时区落 `TIMETZ` / `TIMESTAMPTZ`）。值不规矩（千分位、超精度、MySQL 时长）→ 整列不 CAST、保留 `VARCHAR`，**不让 DuckDB 静默舍入、也不让一格脏文本整单失败**。`copy_table_to_file` 接受可选投影，`export_rows_via_duckdb_batched` 透传，app 两个 DuckDB 导出入口都从 `entry.column_types` 生成 | app lib 43 passed（新增 plan CAST：四类型 / 千分位回落 / 超精度回落）；engine export_tests 5 passed（真实 Parquet schema：`DECIMAL(10,2)` / `DATE`，值经 `CAST` 回 `VARCHAR` 仍在、NULL 仍 NULL） |
| T | `5a9a37ad`（merge `5d29eccd`） | **DECIMAL 文本排序不再靠 f64**：`compare_cells` 的 `Text` 分支改走 `compare_numeric_text`——纯十进制文本（可选正负号、小数点）归一成「符号 + 去前导零整数位 + 去尾随零小数位」逐位比，`1.50 == 1.5`、`007 == 7`、`.5 == 0.5`、`-0 == 0`；超过 15 位有效数字的两个不同数不再被判相等。非纯十进制（指数 / 千分位 / 货币）仍走旧的 `parse::<f64>` / 文本口径 | panel 558 passed（新增 20 位整数 / 19 位小数 / 负数 / 归一 / 非十进制回落用例） |
| U | `5341dfff`（merge `1650c679`） | **分组页按值排序与网格同口径**：`arrange_group_order` 不再把键列拼成 `String` 做字典序，改成逐单元格 `compare_cells`（数字按数值、DECIMAL 走 T 刀精确比、NULL 最前）；排序期不再为每行分配键字符串。`CountDesc` 的「同数按键值兜底」也走同一比较器 | panel 559 passed（新增 `10/2/1` 与超过 f64 精度的 DECIMAL 键用例） |
| V | `ceecb57b`（merge `6d6394d9`） | **BLOB 边界不再只剩长度字符串**：`CellValue::Bytes(Vec<u8>)` 改 `CellValue::Bytes(BlobRef)`——`BlobRef` 保留 `len`，≤ [`BLOB_INLINE_LIMIT`]（1 MiB）的字节内联、超出只记长度（`inline()` 为 `None`）；自定义 `Serialize` / `Deserialize` 仍只走长度，**跨进程 wire 形态不变**（`{"type":"bytes","value":N}`），大 BLOB 不因改载体而被整份塞进 IPC。驱动桥接 `Value::Bytes` → `BlobRef::new`（保留字节）；网格新增 `cell_value(view_row, col)` typed 读口（overlay 优先、基座兜底），「保存值」对 BLOB 优先写内联真字节（`.bin`），超阈值仍回落文本口径（没有内容不能造文件）。顺带删掉已无调用方的 `Rows::matrix_grid_text` | cell 4 passed（≤1 MiB 保留 / 超阈值只长度 / wire 形态）；app `editor_ports` 25 passed；editor-model `result_envelope` 15 passed；panel 560 passed（新增内联字节落盘 / 超阈值不给载荷）；`cargo check -p rds-app` 通过 |
| W | `235a82aa`（merge `a77df4ce`） | **DuckDB 查询回执不再把类型值落成 NULL**：`duckdb_value_to_json` 原先只认基础数值 / 文本，`DECIMAL` / `Date32` / `Time64` / `Timestamp` / `Blob` 全走 `_ => Null`（S 刀测试就被迫用 `CAST AS VARCHAR` 绕开）。现在 DECIMAL 走 `Decimal` 的规范十进制文本（不用 f64，38 位精度不改写）；日期时间按 UTC 格式化成 ISO 文本；BLOB 按 `0x…` 十六进制保住字节；`HugeInt` / `UHugeInt` 转字符串（JSON 数字放不下），列表 / 结构 / 映射给可读文本而不是 NULL。顺带删掉 E 刀遗留、已无调用方的 `encode_view` 与其测试 | engine export_tests 6 passed（新增真实 `DECIMAL` / `DATE` / `TIME` / `TIMESTAMP` / `BLOB` 查询回执断言）；panel 559 passed（`encode_view` 用例随函数删除） |
| X | `d2e9ba65`（merge `675b3025`） | **Parquet 导出 BLOB 走真二进制**：`DuckShape` 增加 `Binary`——整列非 NULL 值都是 ≤1 MiB 的内联字节时才声明 `BLOB`（混族 / 超阈值 / 非 Parquet 档一律退回 `VARCHAR`）；行值走 `{"$rds_blob_hex":"0x…"}` 哨兵，engine `json_to_duckdb_value` 识别并落 `Value::Blob`。含 BLOB 的计划批量从 10k 降到 64（1 MiB 内联 → 2 MiB 十六进制，64 行封顶约 128 MiB 临时 JSON）；XLSX 扩展不认 BLOB，仍按文本。`column_stats_with` 只剩测试在用，补 `cfg(test)` 消警告 | engine export_tests 7 passed（新增真实 Parquet BLOB 写出再读回：字节仍是 `0x010203`、NULL 仍 NULL）；app `cargo check --tests` 通过（链接测试二进制时本机 16 GB 内存触发 linker 栈溢出，未跑该 lib 用例） |
| Y | `d5d7d03e`（merge `573dd6ea`） | **BLOB 值查看器 / 复制读内联真字节**：`BlobRef::to_hex()` 给 hex 文本；值查看器与「复制值」遇到有内联字节的 BLOB 时按真字节 hex 显示 / 复制，不再把 `(N 字节)` 当 hex 转储内容（此前显示为空）。超阈值仍退回长度文本；网格单元文本保持 `(N 字节)` 不变 | cell 4 passed（`to_hex` 有/无内容两档）；panel 559 passed；`cargo check -p rds-app --tests` 通过 |
| Z | `2976ad40`（merge `0ee4d26b`） | **Parquet 导出 JSON 列按 JSON 逻辑类型**：`duckdb_export_plan` 改为收导出格式（Parquet / XLSX 决定能力）；`cast_target` 增加 `ColumnKind::Json`——Parquet 档下每个非 NULL 值都能被 `serde_json` 解析时，`COPY` 投影生成 `CAST(... AS JSON)`，一格脏文本就让整列保留 `VARCHAR`。XLSX 没有 JSON 语义，仍按文本 | app `cargo check --tests` 通过（新增 plan 用例：合法 JSON / XLSX 不 CAST / 脏文本整列回落）；engine export_tests 8 passed（新增真实 Parquet JSON 投影：落盘读回仍是 `{"a":1}`、NULL 仍 NULL） |

**C4 之后的复制面**：

- 主网格与 `ResultEntry` 共享同一 `Rows`（`clone` = 引用计数），层间**零整份复制**；单元格文本按格取（文本格借用），不再有"整集常驻第二份文本"；
- 分组页投影也已 typed（P 刀）：宿主 move `entry.rows` 进面板，快照与网格共享页；只有切换排序口径且行序真变时 `Rows::reorder` 重建一份；写回归属于主结果集，改格 / 删行都按行号现读 typed 键值（O / Q 刀）；对比栏 / 输出视图仍是"另一份结果"的边界投影，按需物化；
- 分析桥接（`analysis::request_for`）目前**无生产调用点**（只有测试），但其 `AnalysisRequest.rows` 已改持 `Rows`（与结果条目共享页，R 刀）；将来洞察端口接线时直接按 typed 口径取数，不再先物化矩阵；
- 编辑 overlay 已与 typed 基座对齐：`edits` 是独立一层（`Option<CellValue>`），渲染 / 复制 overlay 优先，基座保持原快照——提交成功后仍显示改后值（库里已写、本地不重查），重查刷新才换成新快照；
- 导出 / 写回尚未合并 overlay（导出走 typed 基座 `Rows`，不读 overlay；写回以 `ChangeSet` 原文为准，两条口径当前一致）；
- 导出 / 剪贴板 / 洞察端口仍属**边界**：文本档已**流式写盘**（编码器直接写 `BufWriter`，正文不整份驻内存，N 刀）、编码器逐格读 typed 行（L 刀）；剪贴板 / 洞察仍按边界物化一份文本；导出**与渲染无关**——列序 = SQL 逻辑序，调序 / 隐藏 / 滚动 / 未提交编辑都不影响导出内容（H 刀）；导出**也不以已抓行为界**——只读 SQL 会重执行取全量（I 刀），写语句不重跑；
- Parquet / XLSX 不再由编辑器自己拼文件，而是把行交 DuckDB `COPY`（引擎侧建空表 → 按批灌数 → 导出 → DROP）：列类型由 typed 行扫一遍算出、行按 10000 行一批现转现灌，峰值与结果集总量解耦（M 刀）；类型按来源 `CellValue` 族决定（历史文本回执的列只能落 `VARCHAR`，typed 结果的真数值列落 `BIGINT` / `DOUBLE`）。

D 档原目标（packed 文本 64–128 MiB / 100 万行或 256 MiB 落盘 / 窗口读）**需重估**：packed 文本只保留列级类型，会丢掉逐格 `CellValue` 的数值 / NULL 语义，与"直接 `CellValue`"的已拍板口径冲突；而落盘闸门在引擎 `fetch_exec` 已有 100 万行 ∧ 256 MiB（超限截断）。因此 D 的优先项应是**结果集落 DuckDB + 按行号窗口读**（大结果不驻 Rust 堆），packed 文本档默认不做，除非实测证明内存收益值得牺牲类型保真。

D 档要解决的三件事（不是"更快"）：

1. **Rust 堆不再随行数线性增长**：一份 typed 结果按 32 B/格估算，50 万 × 20 ≈ 335 MB、100 万 × 20 ≈ 670 MB，再叠加导出临时计划与分组快照，峰值可到 GB 级；落表后 Rust 侧只留可见窗口（500 行 ≈ 0.3 MB）与元数据。
2. **把"内存闸门"换成"磁盘闸门"**：当前超过 100 万行 ∧ 256 MiB 只能截断并标 `truncated`；落表后才谈得上远超内存的结果集浏览（导出本就重跑 SQL、与渲染无关，已解耦）。
3. **重计算下沉**：排序 / 筛选 / 分组 / 洞察可以直接在表上做 SQL，不必在 Rust 里对全量做置换（分组页 P 刀已是这条路的雏形）。

代价：`Rows` 要变双态（内存页 / 表窗口），随机访问从 O(1) 变成可能 IO；编辑 overlay、排序后行序、隐藏列映射都要与表后端对齐；表与结果槽同生命周期、连接跨线程；滚动要预取，否则 UI 线程会被窗口读卡住。

**容量探针（2026-12-03，`crates/engine/tests/duckdb_export_probe.rs::window_read_latency_on_half_million_rows`）**：50 万 × 20 的 DuckDB 临时表，建表 141 ms；取 500 行——`rowid` 区间 250k 处 6.7 ms、499k 处 5.2 ms；`LIMIT/OFFSET` 0 处 8.2 ms、250k 处 11.9 ms、499k 处 13.9 ms（含 `query_duckdb` 的 JSON 物化）。结论：窗口读可用，但尾部 `OFFSET` 已接近一帧预算（16 ms），**表后端必须走 `rowid` 区间 + 预取，不能直接 `OFFSET`**。

**竞品口径（2026-12-03 读源码核实，不是"都下发"）**：

- **DBeaver**：`OrderingStrategy` 三档 `SMART / CLIENT_SIDE / SERVER_SIDE`，默认 `SMART`；`ResultSetViewer.toggleSortOrder` 里 `SMART` 的判据是 `isHasMoreData()`——**还有更多数据才走服务端**（`refreshData` 重新执行），全量已在手里就 `reorderLocally`。走服务端前若结果集原本没有 `ORDER BY`，会弹确认框。
- **DBDelve**：`AGENTS.md` 写明同一分界——"A view sorted in memory reorders the rows it holds and writes nothing"，服务端排序则是把 `ORDER BY` **拼进用户可见的 SQL 缓冲**，且"switching it to the server is an ask"。
- 共同点：**全量在内存 = 本地重排；还有更多数据 = 下发，且下发是显式/可见的**。没有一家在"全量已抓取"时默认改写源查询。

对我们的启示：落表后"还有更多数据"这个条件成立，但下发的目标不应该是源库 SQL（会改用户语句、还要重跑），而应是**本地 DuckDB 的 spill 表**——`ORDER BY` / `WHERE` 只作用于过程产物，不碰源库。代价是排序语义切到 DuckDB 的 collation，与 T/U 刀的精确比较不同；这条必须作为"落表模式"的显式口径，而不是悄悄换掉。

D1a 分刀推进，先把"能落、能按窗口取、能 typed 回读"的引擎原语做实：

- **D1a-1（已落）**：`engine::analysis::result_set::ResultSpill` —— 建空表（列类型显式给，缺省 `VARCHAR`）→ 逐批追加 → `row_count` → `rowid` 窗口取 → 定向回收；表落 `tmp_q_`，TTL / 上限 / 按来源清理照旧。engine 落表用例 6 passed（当次全量 422）。
- **D1a-2a-1（已落）**：`Rows::cell_value` / `Rows::window` 两条**拥有值**读口；delegate `cell_value` 与值查看器 / 复制 / 保存值改走它（`Option<CellValue>`，BLOB 的 `BlobRef` 仍是 `Arc`，克隆不搬字节）。渲染主路径仍走 `cell()` / `grid_text_cow()` 的借用口径，**不加每帧分配**。
- **D1a-2b（已落）**：`DuckDbService::query_duckdb_typed` + `duckdb_value_to_cell` + `ResultSpill::window_typed`——落表回读走 typed 通道，不再走 JSON：BLOB 还原 `BlobRef`（≤1 MiB 内联）、`NaN` / `Infinity` 保留 `Float`（JSON 表示不了会落 `NULL`）、HUGEINT / 超 `i64` 无符号转文本不截断、DECIMAL / 日期时间仍是规范文本。这条是回填结果集的前置，不做就会在落表时把 V/X/Y 三刀的真字节链路退化成十六进制文本。验证：engine lib 415 passed（含 typed 回读用例：BLOB 真字节、NaN 保留、SQL NULL 仍 NULL）。
- **D1a-3（已落）**：落表模式的三条 rowid 原语——`row_ids_ordered(column, descending)`（`ORDER BY <col> <dir> NULLS LAST, rowid ASC`）、`row_ids_matching(column, needle)`（`lower(CAST(col AS VARCHAR)) LIKE '%…%' ESCAPE '\'`，通配符按字面）、`distinct_values(column, limit)`（`GROUP BY value ORDER BY min(rowid)`，按首次出现顺序）。三者都只回 rowid / 值，不搬行；面板拿 rowid 列表建 `view_to_data` 即可。**语义显式差异**：排序走 DuckDB collation 与混合族比较、NULL 恒排最后，与内存模式的 T/U 精确比较器不同；筛选与内存 `find_in_cell` 同为"小写后子串包含"，非 ASCII 走 Unicode 小写。验证：engine lib 416 passed。
- **D1a-3b（已落）**：`ResultSpill::rows_at_typed(ids)`——排序 / 筛选只回 rowid 后，可见窗口是**离散行号**，连续区间查询覆盖不了，补一条 `WHERE rowid IN (…)` 批量取（`ROWS_AT_BATCH=500`），按入参顺序回填、缺失位 `None`。验证：engine 落表用例 9 passed。
- **D1a-4（已落，D1a-2 接线口）**：`store::source` 的 `RowSource::{Memory(Rows), Spill{spill,len,revision}}` + `WindowCache`。两档共用同一套读口：`window`（连续区间）、`rows_at`（离散行号，sorted 视图）。`WindowCache` 只在落表档用（内存档 `debug_assert` 兜误用），`ensure` 要 `&mut`、跨窗才整窗重载（对齐 `WINDOW_ROWS=500`），`&self` 借出 `&[CellValue]`——窗口是唯一那份 Rust 副本，不存字符串。验证：panel 564 passed（新增 4 用例：落表窗口与内存逐格一致含 NULL/浮点、跨窗只重载一次、任意 id 顺序回填且越界 `None`、内存档不缓存）。
- **D1a-3c（已落）**：网格读口收敛到 `data_*` 系列（`data_len` / `data_cells` / `data_cell` / `data_cell_value` / `data_text_at` / `data_text_cow` / `data_row_text`），内存档读 `Rows`、落表档读 `WindowCache`，调用点（`text.rs` / `view_rows.rs` / `delegate.rs`）全部改走它；视口变化时 `visible_rows_changed`（`&mut`）调 `prefetch_window` 预取；列头去重值在落表档直接下推 `ResultSpill::distinct_values`。用 `#[cfg(test)] set_spilled_source_for_test` 造落表档验收：`data_len` 读表总行数（600）、窗口外取不到、回首屏重预取又能取到——**证明读口不再依赖全量 `rows`**。panel 565 passed。
- **D1a-3d（已落）**：落表档的**排序 / 筛选下推本地 spill 表**（开闸前必须补的失真点——否则 `rebuild_view_rows` 扫 `0..data_len` 时窗口外的 `data_cell` 全是 `None`，行被误排除、排序退化为相等）。
  - 引擎：`ResultSpill::row_ids_matching_any(needle)`（全局筛选词，全列 `lower(CAST(..)) LIKE ? ESCAPE '\'` OR 连接）与 `column_count()` 防线。
  - 面板：`rebuild_view_rows` 落表档改走 `spill_view_data`——列筛选 → `row_ids_matching`（单列），全局词 → `row_ids_matching_any`（全列），排序 → `row_ids_ordered` 后与筛选集合**取交**（顺序取排序结果、成员资格取筛选结果），全程只回 `rowid`（8 B/行），不搬行；本地删除照旧排除。
  - 「结果内查找」（正则 / 全词）**不下推**：`row_matches_find` 依赖逐格文本，只在 SQL 筛出的候选集上 `rows_at` 物化判定，属边界物化，不会为一次查找把整表搬回 Rust。
  - 语义差异（**用户已同意显式标注**）：排序走 DuckDB collation、`NULLS LAST`（内存比较器把 NULL 置前）；筛选是 `lower(...) LIKE`，与 `find_in_cell` 的非 ASCII `to_lowercase` 不完全等价，但通配符按字面一致。
  - 验证：`spilled_grid_sort_and_filter_are_pushed_down`（600 行 × 3 列：无筛选恒等 600；列筛 `row-12` → 11 行；叠加 id 降序首末 129 / 12；全局词 `row-1` → 111 行，首末 199 / 1）。panel 566 / engine 417 全绿。提交 `6e260ffa`，合 main `371f7fc7`。
- **D1a-2b（已落，构造口）**：`RowSource::for_entry(rows, columns, types, owner)`——估算 `行数 × 列数 × 32 B`，超过 `SPILL_THRESHOLD_BYTES = 96 MiB` 才落表；`spill_rows` 每批 10000 行灌 `tmp_q_`，中途失败先 `drop_table` 再**回退内存**并回一条 `大结果未落盘：…` 的降级原因（状态栏直接用），不把结果集变成错误。引擎侧新增 `ResultSpill::append_row_cells`（typed 行灌表，内部 `cell_to_json`：`Int/Float/Bool/Text/Null` 原样，`NaN/±Inf` 与 `Bytes` 落文本）。**本刀只给构造口**，生产接线在下一刀 D1a-2c 完成（`entry_of` 末尾 `try_spill`）。验证：`for_entry_switches_to_spill_only_over_threshold`（阈值内内存 / 超阈值落表且窗口逐格与内存一致 / 空列不建表 / 失败文案），panel 567 passed。提交 `5d2e25f0`，合 main `4857801b`。
- **D1a-2c（已落，生产接线刀）**：`ResultEntry.rows: Rows` 换成 `source: RowSource`，生产构造口 `entry_of` 在列类型 / NULL 位图补齐后调 `entry.try_spill(owner)`——阈值内仍是内存档（行为零变化），超阈值搬进 `tmp_q_` 表。
  - **读口**：`source()` / `row_count()`（读 `source.len()`）/ `memory_rows()` / `window()` / `rows_at()` / `cell_value()` / `grid_text_at()` / `row_text()` / `materialized_rows()`（边界物化，返回 `Result`）。两档同一套读口，调用方不再摸 `Rows` 字段。
  - **显示**：`GridPayload{rows: Rows}` → `source: RowSource`；面板 `set_data` 按档分派 `set_data`（内存整份灌）/ 新增的生产 `set_source`（落表只交表句柄 + 窗口，含 revision 与列形状门控、换数据复位）；宿主侧 `editor_result_view.rs`（主网格 / 对比栏 / 分组投影）与 `editor_output_view.rs` 同步走这条。对比栏、输出面板同口径。
  - **追加（取段）**：`RowSource::append(Rows)`——内存档推页，落表档按 `SPILL_APPEND_BATCH` 灌表并推进 `len` / `revision`；`ResultStore::push(Append)` 走 `entry.materialized_rows()`（下一段本身就是分页量级的抓取），读不出来只记 `spill_degraded`、`has_more` 不动。
  - **导出 / 分析 / 写回（边界物化，本轮口径）**：`encode_typed_to`、`duckdb_export_plan` + 逐批 `duckdb_rows_chunk`、`build_commit`、`AnalysisRequest` 都在入口把整表读回一次——导出本来就要扫全量做类型推断 / 逐格编码，写回要按键值回读原行，分析要把全量灌进本地 DuckDB；内存档这一步只是引用计数 clone，不搬字节。Parquet / XLSX 的路径把读回放到后台任务里，不占 UI 线程。`request_for` 因多了读表失败一档改为返回 `Result`，宿主把错误显示成提示。
  - **降级**：`ResultEntry.spill_degraded: Option<String>` 记建表 / 追加失败原因，D1a-2c2 接到状态行（见下）。
  - 验收：新增 `spilled_entry_reads_the_same_values_as_memory`（阈值压到 1 B 强制落表：行数 / 网格文本 / TSV 与内存档逐值一致，窗口可取），panel lib 568 passed；`cargo check --workspace` 全绿。**已知遗留**：文本档导出仍是"整表物化后流式编码"，真正按窗口流的 `RowSet` Source 后端留到后续刀；`crates/app/tests/editor_ports.rs` 的 7 处失败是 file-port 契约改动（`FilePort::write` 加 `format`）留下的旧测试，与本刀无关、main 上同样失败。
- **D1a-2c2（已落，降级可见性）**：落表失败（磁盘满 / 扩展缺失 / 灌数中断）不再只留在日志里。
  - 数据层已有 `ResultEntry.spill_degraded`；宿主投影时写进 `ResultStatus.spill_hint`（与 `truncated_hint` 并列但**语义分开**：数据是完整的，只是没能落盘、仍旧整份占内存），面板状态行在同一只读区渲染，选择器 `editor-result-spill-note`，前缀沿用 `大结果未落盘：…` / `取下一段未落盘：…`。
  - 为什么不走 `set_notice`：那是会被下一条提示覆盖的一次性文本；降级是这份结果的**持续状态**，切标签回来也该看得见，摆状态行才不会重复弹、也不会丢。
  - 验证：`spill_degradation_shows_up_in_the_status_row`（宿主投影：`spill_degraded` → `spill_hint`，且不混进 `truncated_hint`）1 passed；panel lib 568 passed。
- **D1a-2a-2（未做）**：网格 delegate 改持"页缓存 + 可见窗口"，滚动时按 `Rows::window` 预取；渲染期 `&self` 借用驻留页，淘汰只在 `&mut self` 时发生（借用检查器天然挡住"边读边换页"）。
  - **口径修正（2026-12-03）**：窗口缓冲区**只存 `CellValue`**（`Vec<Row>`，一页 500 行），不另存 `String` / `grid_text` 副本。渲染文本一律从窗口里的 `CellValue` **借出**（`CellValue::grid_text_cow` / `row_cell_grid_text_cow`，`Text` 借用、NULL 借常量、其它族现格式化）——**预生成一页字符串表 = 把单份数据变成双份**，正是 E/V 刀清掉的旧账，不能以"缓存提性能"的名义请回来。窗口是"唯一的那一份 Rust 副本"，不是全量之外的增量。
- **D1a-2（未做，真正省内存的那刀）**：面板侧把权威 `Rows` 从"全量分页"改成"可见窗口 + 落表"，网格按页缓存、滚动预取。阻塞点是 `Rows` 的读口全是借用语义（`row() -> &[CellValue]`），表后端只能给拥有值；需要把网格 / 值查看器改成按页拥有读取，排序 / 筛选 / 对比等全量消费者改为调用 `ResultSpill` 的表上计算或在操作期间临时物化。这一刀不改截断口径（仍是 100 万 ∧ 256 MiB）。

**D1a-2 三条策略口径（推荐值，实施前确认）**：

1. **切换阈值**：按**已抓行的 typed 估算字节**切，不按行数。`估算 = 行数 × 列数 × 32 B`（`CellValue` 实测 32 B），超过 **96 MiB** 即落表——对应 20 列 × 15 万行左右；阈值做成常量，便于按机器内存调。理由：行数阈值在宽表上会误判（20 万行 × 200 列已是 1.2 GB），字节阈值才是真正的内存约束。
2. **落表失败回退**：**回退内存，标记 `spill_degraded`**，结果集仍然可用，只在状态栏提示"大结果未落盘"。理由：落表是优化手段，不是正确性前提；让一次 DuckDB 建表失败（磁盘满、扩展缺失）把结果集变成错误，用户体验比多占内存差得多。反过来"内存也不够"时才走截断口径。
3. **TTL 与活跃快照冲突**：**活跃结果集持有 spill 表的 pin（引用计数），TTL 只清未被 pin 的表**。`ResultSpill` 克隆即 +1，最后一个持有者 `drop_table`；TTL 清场跳过 pinned 表，并在日志里留一条"跳过活跃表"。理由：用户正在看的表格被 TTL 抽掉会直接白屏，而 pin 是零成本的（结果槽生命周期本来就比 TTL 长）。


### 10.1 类型保真（S 刀口径，后续分刀）

现状：**驱动把 DECIMAL / 日期时间都先转成文本**（PG `PgNumeric`、MySQL `Value::Date`、SQLite 动态类型皆如此），`CellValue` 只有 `Int / Float / Bool / Text / Null / Bytes` 六档。列**语义**类型已经在 `ColumnType { name, kind }` 里（`ColumnKind::parse`），所以保真不必先改载体：

1. **导出侧先用列声明的类型**（S 刀已落）：按 `ColumnType` 给 `COPY` 加 `CAST`，Parquet / XLSX 的 schema 拿到真 `DECIMAL` / `DATE` / `TIMESTAMP`；校验不过就退回 `VARCHAR`，不猜、不静默舍入。
2. **单元格侧暂不加 `Decimal(String)` 等变体**：加了也没有消费者（网格样式已按 `ColumnKind` 决定对齐、导出文本口径与 `Text` 相同），只会扩大 `CellValue` 的匹配面。等出现真消费者（如按 DECIMAL 精确排序、洞察按类型推断）再加，避免"先扩变体再补用途"。
3. **A 到 D 的边界仍在**：`analyze` / 洞察如果直接从 `Rows` 建 DuckDB 临时表，同样按 `ColumnType` `CAST`（同一条规则），不另写一套推断。
4. **已知未覆盖**：JSON 列在 Parquet 档已按 `JSON` 逻辑类型写（Z 刀），但 XLSX 档仍文本、DuckDB 读回仍是 JSON 文本而非结构化值；`Bytes` 已改 `BlobRef`（V 刀：≤1 MiB 内联、超出只长度，wire 仍只传长度），Parquet 导出对纯内联 BLOB 列按真 `BLOB` 写（X 刀）、值查看器 / 复制走真字节 hex（Y 刀），但 XLSX 档仍文本、网格单元文本仍是 `(N 字节)`、超 1 MiB 的 BLOB 在驱动边界没有内容；MySQL `TIME` 的时长形态（`838:59:59`）不 CAST；跨族比较（`Int` vs `Text` / `Float` vs `Text`）仍走 f64（同列 typed 时不会遇到）。



