# 取数契约（Fetch Contract）：能力声明 / 取数策略 / 交付协议 / 消费面

> **文档性质**：设计契约，**未实施**。用于替代 `result-panel-grid-architecture.md` §11.2 的「L1 `query_limited`」单点方案，并把 §12 的窗口续取纳入同一条链路。
> **配套文档**：[link-contract.md](../connection/link-contract.md)（链路/连接能力，共用 `ConnectCaps`）、[2026-11-28 研讨纪要](../../analysis/2026-11-28-取数与连接架构研讨纪要.md)（推理路径与已推翻的中间结论）、[驱动类型保真与行数上限对标](../../analysis/驱动类型保真与结果集行数上限-DBeaver机制对标.md)（第一跳失真实测）。
> **取证时间**：2026-11-28（分支 `main`，取证时 HEAD `9f7ef1e0`；本文件入库后 HEAD 会前进，以 `git log` 为准）。
> **竞品坐标**：`D:\RdataStation\RDS\dbeaver-ref`（`ModelPreferences.java:354/366`、`ResultSetPreferences.java:44`）、`D:\RdataStation\RDS\dbdelve-ref`（`explorer.rs:14-19`、`db/mod.rs:2560-2563`）。
> **本仓坐标**：`crates/driver`（traits / capability / descriptors）、`crates/engine/src/services/sql_service.rs`、`crates/shared/src/fact.rs`、`crates/result_panel`、`crates/plugin/src/sidecar/driver.rs`、`crates/editor/src/exec`。

## 0. 结论摘要

三件事一起定，而不是各补一个参数：

1. **把「取数」拆成三个正交概念**：服务端少扫（`LimitImpl`）、少往返（`Transport`）、不爆内存（`PageSink` + 客户端早停）。DBeaver 的 `RESULT_SET_MAX_ROWS_USE_SQL=false` 只解决第一层，且它默认关的原因恰恰是——`setMaxRows` 是**客户端契约**，不是服务端承诺，同名不同义。
2. **驱动侧只加一个协作点：push（`PageSink`），不是 pull（`Stream`）**。理由：本地句柄（DuckDB `Rows<'stmt>`、rusqlite `Rows`）无法跨 `await` 持有；push 让驱动在自己的栈帧里循环读，宿主用 `Flow::Stop` / `should_stop` 叫停，天然兼容阻塞式驱动，并顺带解决取消与"边取边落"。
3. **消费面只有一个：`RowWindow`**。所有消费者（渲染 / 分析 / 导出 / 洞察 / IronCalc / Parquet）只认它；结果集物理载体分三级（A 内存 / B DuckDB 表 / C parquet），A 档**取消全量字符串矩阵**，改「Arrow 唯一持有 + 窗口文本缓存」。

**一句话**：不统一驱动（原语不对等，统一只能统一形状），统一**结果集的消费面**。

## 1. 目标与不变量

| 编号 | 不变量 |
|---|---|
| I1 | 渲染每帧工作量 ∝ 可见区域，**永不触发 I/O**（`RowWindow::row` 同步、只读缓存） |
| I2 | 结果集常驻内存 ∝ 窗口数 × 页行数，**与总行数无关** |
| I3 | 「限流」永不改写用户 SQL（`SqlRewrite` 只留给外部驱动，本仓自产路径不出现） |
| I4 | 每种「实际怎么停的」都可机读、可展示（`Applied` 四事实），禁止把"设了 500"当事实 |
| I5 | 类型保真只允许在一处损失（驱动第一跳），存储与显示不得二次损失 |

## 2. 三种限制的正交拆分

| 限制 | 目的 | 参数形态 | 谁吸收方言 |
|---|---|---|---|
| 服务端行数上限 | 少做活（不扫全表） | SQL `LIMIT` / JDBC `setMaxRows` / ODBC `SQL_ATTR_MAX_ROWS` | 驱动内部 |
| 传输批量 | 少往返 | JDBC `setFetchSize` / ODBC `ROW_ARRAY_SIZE` / ADBC `batch_size` | 驱动内部 |
| 客户端持有 | 不爆内存 | 流式读 + 提前停 + 只留窗口 | **本仓自己** |

三者不可共用一个参数。现状把后两者合成一个常量：`MAX_QUERY_ROWS = 10_000`（`sql_service.rs:50`），且是**事后** `truncate`（`sql_service.rs:817`）——对亿级无效。

## 3. 类型定义（最终形状）

### 3.1 驱动能力声明（`crates/driver/src/fetch.rs`，新文件）

```rust
/// 「能怎么少做活」。**不是 bool**：同名不同义是本契约的第一前提。
pub enum LimitImpl {
    /// 真服务端上限（驱动内部把它变成方言子句或协议参数）
    ServerSide,
    /// 只读到 n 行就在客户端停，服务端可能已算完/已扫全表
    ClientSideStop,
    /// 没有上限参数
    None,
    /// 未探测（第三方/新插件）：UI 必须显示「无法判定」
    Unknown,
}

pub enum CancelMode { Protocol, ConnKill, None }

pub struct Transport {
    pub streaming: bool,                 // 真流式（非整包缓冲）
    pub batch_rows: Option<NonZeroU32>,  // 驱动有批量参数时
    pub batch_param: bool,               // 批量参数是否影响服务端行为
}

pub struct Control {
    pub cancel: CancelMode,   // 能怎么中断在跑的语句
    pub server_cursor: bool,  // 能否持服务端游标/portal（续取对等性）
}

pub struct FetchCaps { pub limit: LimitImpl, pub transport: Transport, pub control: Control }

/// 能力值必须绑驱动版本：升级会变行为（DBeaver 世界同样如此）。
pub struct CapabilityEntry {
    pub driver_id: &'static str,
    pub driver_version: &'static str,
    pub caps: FetchCaps,
    pub acceptance: Acceptance,           // 复用 capability.rs 现有机制（verified(evidence)）
}
```

落点：`capability.rs` 的 `CAPABILITY_DICTIONARY` 增 `fetch` 一项；`descriptors.rs` 每个驱动声明自己的 `FetchCaps`；`META_BITS_WITHOUT_UI_KEY` 里的 `MetaBit::Streaming`（`capability.rs:375-377`）随本契约删除，改由 `Transport.streaming` 承载并有界面键。

### 3.2 调用方意图（不给 SQL，给策略）

```rust
pub struct FetchLimits {
    pub first_page: NonZeroU32, // 首屏体验（出厂 500，对齐 DBeaver 200 档）
    pub page: NonZeroU32,       // 单次续取（出厂 1000，对齐 segment_rows）
    pub cap: u64,               // 单结果集总量（出厂 1_000_000，超出转「取全量」显式动作）
}

/// 只留两值：`SqlRewrite` 不作为可配置模式（改写默认永不启用，见 §7）。
pub enum FetchMode { Auto, NativeOnly }

pub enum FetchOp {
    First,
    Next { offset: u64 },        // 无游标通道：无状态续取
    Range { lo: u64, hi: u64 },  // 已有游标：按窗口取
}

pub struct FetchPlan { pub limits: FetchLimits, pub mode: FetchMode, pub op: FetchOp }
```

**`NonZeroU32` 不是洁癖**：现状 `window_sql` 里 `limit 0` 被当作"不是一段"（`sql_service.rs:100` 起），`QueryRequest.max_rows` 默认 1000（`plugin/src/sidecar/driver.rs:282`）——"0 = 不限"这类约定必然被误用，用类型禁掉。

### 3.3 交付协议（push）

```rust
pub enum Flow { Continue, Stop }

pub enum PageRows {
    Arrow(Vec<RecordBatch>),   // 有类型时首选（直喂 FactFrame，不过 Value 六变体）
    Values(Vec<Vec<Value>>),   // 仅降级源（无 batches 的通道）
}

pub struct Page { pub rows: PageRows, pub applied: Applied }

pub trait PageSink {
    fn push(&mut self, page: Page) -> Flow;   // Stop = 够了，驱动应 drop 并停止读取
    fn should_stop(&self) -> bool;            // 每页前检查：取消 / 截止 / 关 tab
}
```

驱动实现要点（`Database` 增一个默认实现方法，不动现有签名）：

```rust
async fn execute_paged(&self, sql: &str, plan: &FetchPlan, sink: &mut dyn PageSink)
    -> Result<Applied, CoreError>
{
    // 默认实现 = 现状行为：一次取完，push 一页，Applied { limit: None, exhausted: Yes, .. }
}
```

### 3.4 实际生效方式（四正交事实）+ 失真记录

```rust
pub enum Exhausted { Yes, No, Unknown }

pub struct Applied {
    pub limit: LimitImpl,          // 实际在哪一层停的
    pub truncated: bool,           // 被上限拦住
    pub exhausted: Exhausted,      // 是否自然到底（唯一可靠来源是"读到 n+1 行"）
    pub scanned_hint: Option<u64>, // 服务端可能已扫多少（诊断用，能拿才拿）
}

pub struct Degradation { pub col: usize, pub from: &'static str, pub to: &'static str, pub reason: &'static str }

pub struct Provenance {
    pub sql_hash: String,
    pub conn_id: String,
    pub applied: Applied,          // 按**结果集**聚合，不按页
    pub degraded: Vec<Degradation>,
    pub snapshot_at: Option<i64>,  // C 档落盘才有
}
```

状态栏文案矩阵（`Applied` 直接投影，不在界面侧另算）：

| limit | truncated | exhausted | 文案 |
|---|---|---|---|
| ServerSide | true | No | `已取 500 行（服务端限定 · 扫描 ≈ 500）` |
| ClientSideStop | true | No | `已取 500 行（客户端停止 · 服务端可能已扫全表）` |
| ClientSideStop | true | Unknown | `已取 500 行（此驱动无法判定是否还有更多）` |
| any | false | Yes | `500 行（全部）` |
| None | true | —— | `已达总量上限 1,000,000 行 · 可「取全量」落盘继续` |

### 3.5 消费面

```rust
pub enum EstSource { Explain, CatalogStats, LocalCount }
pub enum LenHint { None, Approx { rows: u64, source: EstSource }, Exact(u64) }

pub enum CellView { Null, Text(Arc<str>) }        // NULL 永不变字符串

pub trait RowWindow: Send + Sync {
    fn columns(&self) -> &[ColumnInfo];
    fn len_hint(&self) -> LenHint;
    fn row(&self, idx: u64) -> Option<&CellRow>;  // 同步、零 I/O、命中缓存或 None
    fn provenance(&self) -> &Provenance;
}
```

层次（L2/L3 不动，是本次改造能低风险的前提）：

```
L-1 PageSink          驱动交付
 L0 ResultStore       物理载体 A/B/C
 L1 RowWindow         逻辑数据行窗口（唯一消费面）
 L2 ViewProjection    现状 view_rows：筛选/排序/展开/本地行（不动）
 L3 Render            delegate 按 index 取行（render_td，table_impl.rs:145）
```

## 4. 结果集三级载体（单向升级）

| 档 | 触发 | 载体 | 窗口读 | 下推 | 备注 |
|---|---|---|---|---|---|
| **A** | ≤ 200k 行 且 ≤ 32 MiB | Arrow batches（**唯一持有**）+ 窗口文本缓存 | 直读 | Rust 侧算 | 见 §5 |
| **B** | ≤ 5000 万行 | DuckDB 临时表（列式） | SQL 窗口 | 排序/筛选/统计下推 | 复用 `create_temp_table_from_batches` |
| **C** | 超阈值 / 用户点「取全量」 | parquet 落盘 + DuckDB `ATTACH` 只读 | SQL 窗口 + row group 缓存 | 同上 | 可关闭重开 |

三条规则：
1. **只升不降**（一份结果集不因删行掉回 A）；
2. **升级是一次事件**（A→B 只发生一次，不反复物化）；
3. **用户可强制档**覆盖自动，但默认自动；**不保留**现状 `Auto` 的"高低水位滞回"（`fact.rs` 的 8 MiB / 3 MiB 双水位），滞回在规模档上只制造抖动。
4. **全局预算**：`FetchLimits.cap` 是**单结果集**上限；结果集按文档分槽并存（5 槽），故必须另有全局预算（出厂 2 GiB）+ LRU 淘汰，且 B 档 DuckDB 表与 C 档 parquet 文件计入同一预算——否则 5 × 100 万行会静默叠成 GB 级常驻（见 §9 H12）。

## 5. A 档：Arrow 唯一持有 + 窗口文本缓存

### 5.1 为什么不合适现状双产物

项目自己的口径：`fact.rs:237`「双份估算由分流层按 `batches × 5` 系数折算」→ **Arrow 1 份 + 矩阵 5 份 = 6 份**：

| 档 | Arrow（20 列 Int64） | 矩阵（×5） | 合计 |
|---|---|---|---|
| 20 万行 × 20 列 | 32 MB | 160 MB | ≈ 192 MB |
| 100 万行 × 20 列 | 160 MB | 800 MB | ≈ 960 MB |

更贵的不是内存，是时间：`rows_as_text()`（`fact.rs:202-218`）是全量双循环 → 20 万 × 20 = **400 万次 `to_string()`（400 万次分配）**，把"执行完成 → 出数"拉开数百 ms 到数秒。

### 5.2 改成什么

```rust
struct WindowTextCache { lo: u64, rows: Vec<Vec<CellView>> }   // 只派生可见 ±1 屏
```

- 真值：Arrow batches 原样（含 `Decimal128` / `Date32` / `Timestamp`，不经 `Value` 六变体）；
- 展示：`RowWindow::row` 只读窗口缓存，未命中返 `None`（渲染放占位行）；
- 编辑：落 `ChangeSet` / `LocalRowSet`（现状 #28 机制），读时"变更优先，缓存其次"。

收益：内存 ≈ 1.05 份、每屏派生 ≈ 1800 格、**类型保真少丢一跳**。

### 5.3 消费者迁移清单（这是工作量被低估的地方）

`ResultEntry.rows: Vec<Vec<String>>`（`store/entry.rs:343`）**被当作权威**的地方必须逐一改读窗口：

| 消费者 | 现状取值 | 改法 |
|---|---|---|
| 网格渲染 | `render_td`（`table_impl.rs:145`） | 读 `RowWindow::row` + 占位 |
| 文本视图 / 复制 TSV | `column_values` 全文 | 按窗口快照（或明示"仅已取窗口"） |
| 统计 / 分组 / 排序 | `column_values` / `column_stats_from_values` | 有 Arrow 时走列式（现状 B5 已有分支） |
| 导出（CSV/JSON/INSERT） | 矩阵纯函数编码 | 分块读窗口（不得一次全物化） |
| 查找过滤 | `view_rows` 过滤矩阵 | 过滤下推或窗口内过滤（明示范围） |
| 数组展开 | 从矩阵文本 parse JSON | Arrow `List/Struct` 结构化展开；降级源保留文本 parse |

**顺序要求**：必须先落 `RowWindow`（刀 5），再动消费者，**不得反向**——否则一半读矩阵一半读窗口，测试会成片挂。

### 5.4 前置：取值原语必须先保真（三清单，先于任何架构改动）

去矩阵化把"类型保真"从"以后再说"变成"必须此刻成立"——因为 Arrow 成为**唯一真值**，`Value` 六变体的损失会从"显示问题"升级为"数据丢失"。三份清单必须逐条修完，才允许动刀 5：

**清单 A · NULL 口径（两处已分叉）**
- `fact.rs:198-199/213` 把 `Null` 渲染成字符串 `"NULL"`；`table_data.rs:40-46` 对 `Null` 返 `None` → 同一份数据两种语义，且 `"NULL"` 与真实字符串 `"NULL"` 不可区分；
- `sqlite.rs:635` `row.get(..).unwrap_or(Null)` → **解码失败静默变真 NULL**（失真点与 NULL 不可分辨）；
- 修法：`CellView::Null` 显式变体；解码失败必须抛 `FactError::Decode` 而非填 NULL。

**清单 B · 时间精度与微秒**
- `models.rs:455-469` `format_naive_datetime` 只到毫秒（`{:03}`）→ `TIMESTAMP(6)` 的微秒被截；
- `models.rs:325` `Timestamp(_, _)` → 类型串 `"TIMESTAMP"`，**时区随 `_` 一起丢**；取值按 UTC（`:392-400`），本地显示无偏移；
- `Time32/64` 只有 `Time64Micro` / `Time32Sec` 分支，`Time64Nano` 未覆盖；
- 修法：`FactKind` 扩 `Timestamp { tz: Option<Tz> }`、`Time { unit }`；格式化按列 `DataType` 而非猜测。

**清单 C · Decimal / 大整数 / 二进制**
- `models.rs:417-419` 只有 `Decimal128`，**无 `Decimal256`**；`fact.rs:50` 把 Decimal 归入 `FactKind::Other`；
- `fact.rs:279-281` `column_stats` 对 `Other` 返 `None` → Decimal 列无 min/max/sum；
- `fact.rs:296-303` Int 族统计用 `f64` → 超过 2^53 的求和/均值**失真**（不是显示问题，是算错）；
- `models.rs:564` `Bytes` 走 `{:?}` → `[1, 2, 3]`；`:583` `to_json` lossy UTF-8；
- 修法：`FactKind::Decimal { precision, scale }` + `i128` 精确聚合；`Bytes` 走 hex/base64 二选一并在表头标注。

**验收物**：每驱动一张「类型保真矩阵」（§6 失真可见化），逐格跑，结果进 `Acceptance::verified`。

## 6. 失真三道闸

### 闸 1 · 驱动第一跳（唯一允许损失的地方，且必须收窄）
现状 `FactValue = Value`（`fact.rs:18`）只有六变体（Null/Bool/Int(i64)/Float/Text/Bytes），于是：

| 原始类型 | 现状落点 | 失真 |
|---|---|---|
| `NUMERIC(38,10)` / `Decimal128` | Text | 精度与比较语义丢 |
| `DATE` / `TIMESTAMP` / `TIMESTAMPTZ` | Text | 时区/精度丢 |
| `BIGINT UNSIGNED` > i64::MAX | Int 截断 | **错值** |
| SQLite 混合列 | 提升 Utf8 | 非文本行变 NULL |
| 非 UTF-8 `BYTEA` | Text lossy | 内容破坏 |

要求：驱动原样交出 Arrow `DataType`；`FactKind` 扩族（Decimal / Date / Time / Timestamp(tz) / Other 细分）；扩族之前**不得**开始"去矩阵化"，否则失真被固化进新架构。

### 闸 2 · 存储不得二次失真
`Value` 六变体只允许出现在**降级源**（无 batches：联邦 / 加速 / DML / 跨进程 JSON 往返），且必须写 `Degradation`。A/B 档一律 Arrow 直通。

### 闸 3 · 显示不得把语义压成字符串
现存 bug：`fact.rs:198-199` 把 `NULL` 渲染成字符串 `"NULL"`，而 `table_data.rs:40-46` 对 `Null` 返 `None`（置灰）——**同一份数据两处口径不一致，且 `"NULL"` 与真实字符串 `"NULL"` 不可区分**。修法：`CellView::Null` 显式变体，文本永不为空串代替。

### 失真可见化
- 表头对 `degraded` 列打角标，悬停给 `from → to`；
- 导出/分析走降级档时状态栏明示（复用 B6 文案机制）；
- **每驱动一张「类型保真矩阵」验收物**（Decimal / Date / Timestamp(tz) / Interval / UUID / JSON / BYTEA / >i64 / 数组 / Enum / 几何），逐格标 保真 / 降级 / 失真，作为 `Acceptance::verified` 的 evidence。

## 7. 驱动边界：五类，JDBC/ODBC 不进内核

| 类 | 内容 | 定位 | 现状 |
|---|---|---|---|
| **T0 本地源** | SQLite / DuckDB / Parquet / CSV / JSON | 本地文件源，能力位另表（无网络/无 server cursor） | ✅ 已有 |
| **T1 原生 Rust（官方客户端）** | `tokio-postgres` / `mysql_async` / `rusqlite` / `duckdb-rs` | 主力；能力位最细；Arrow 首跳 | ✅ 4 个（内核冻结，见 §8） |
| **T2 ADBC** | `adbc_driver_manager` + 厂商 driver | **标准 + Arrow 原生**：`set_max_rows` / `set_batch_size` 直接对应 `LimitImpl` / `Transport`；可挂 JDBC 桥 | ❌ 未引入（`Cargo.toml` 无 `adbc`） |
| **T3 sidecar 插件** | 任意语言：sqlx 存量、JVM-JDBC、Python、ODBC 桥 | 长尾与隔离；协议已参数化 `max_rows` / `cursor_id` | ✅ 已有 |
| **T4 内核直连 JDBC/ODBC** | —— | **不做**（JVM/unixODBC 不进内核；`setMaxRows` 语义不明正需逐实例实测） | 空壳 |

**sqlx 已是事实淘汰**：`Cargo.toml:149-153` 明写「本工作区再引用 sqlx 就等于把剥离掉的内核又长回来」，配 `migrations/global/029_retire_kernel_sqlx_drivers.sql`。建议加一条 CI 检查（内核依赖禁 `sqlx`），比注释有效。

**准入条件（四类通用，防边界变口号）**
1. 能声明 `FetchCaps` 三组；声不明的标 `Unknown`，UI 显示「无法判定」；
2. 通过「类型保真矩阵」；
3. 通过「取消活性」探针（`should_stop` 后 N 秒内服务端终止），否则显式声明不支持（`CancelMode::None`）；
4. 有 `Acceptance::verified(evidence)` 的可复现用例名。

## 8. 内核冻结 4 个驱动：三个前提

「内置 4 个、之后全走插件」方向正确（内核不膨胀、驱动版本与内核解耦），但必须有三个前提，否则会退化成"开箱只有 4 种库的空壳"：

1. **内置插件包**：随安装包分发 T2/T3 的常用驱动（Oracle / SQL Server / 达梦 / 金仓），首次可用。否则新用户第一屏只有 4 个数据源类型——这是产品级问题，不是架构问题。
2. **4 个原生也走同一协议**（in-tree fast path）：否则原生通道与插件通道的 `Applied` / `len_hint` / 取消语义会分叉，`FetchCaps` 变成两套真话。
3. **允许同族实现替换**（例外条款）：内核被驱动版本绑死是真实风险——`Cargo.toml:116-137` 里 `duckdb = "=1.20001.0"` 与 `arrow = "60.1.0"` 已互为约束（`arrow` 主版本由 duckdb 决定）。所以"冻结"应冻结**编译期依赖集合**，不是"永不更换实现"；官方驱动出现安全/维护问题时允许同族替换。

### 8.1 连接能力已经是「外层」，缺的是结构化 `Endpoint`

**现状（已成立，不是待建）**

- `connection/README.md:53` 明确：SSH 隧道**不在连接器里**，`connector.connect(Ssh)` 直接 `NotSupported`，「真实隧道由 `chain::apply_network_method` + service 层统一处理……避免静默直连」。
- `chain::apply_network_method(url, method, conn_id, driver) -> (String, Vec<TunnelGuard>)`（`chain.rs:91`）：SSH/代理建**本地端口转发**（`bind 127.0.0.1:0`），再把 URL 的 host:port 改写成 `127.0.0.1:local_port`（`chain.rs:103/148/257`）；多跳用 `connect_override` 逐跳串联（`chain.rs:183/208`）。
- 生产接线在 `connection_dialog/src/services/connection_service/runtime.rs:358`、`:846`。
- 结论：驱动拿到的是一条"看起来像本地库"的 URL，对隧道无感知。**这就是外层化的正确形态**，与 DBeaver 的 SSH tunnel 同一手法。

**三个真实缺陷（本节要修的）**

| | 缺陷 | 证据 | 后果 |
|---|---|---|---|
| **D1** | `ConnectionMethod` 是**互斥 enum**（`config.rs:40-54`：Direct / Ssl / Ssh / HttpProxy / SocksProxy / Chain） | `chain.rs:97-157` 六分支互斥；组合只能靠 `Chain(Vec<ChainHop>)`，且档案侧须 `network_type='chain'`（`network.rs:208`） | 能力上**能**组合，产品形态上**缺三个独立开关**（一个连接只挂一个网络档案）：SSH+TLS 要用户自己编 chain；DBeaver 是三个独立 tab 直接叠加 |
| **D2** | URL 改写**丢掉原始 host** | `rewrite_url_host_port(url, "127.0.0.1", local_port)` | `sslmode=verify-full` / `verify_identity` 校验的是 127.0.0.1 → 必然失败或被迫降级，等于"用隧道换掉了证书校验" |
| **D3** | 传输能力**绑驱动词汇** | `append_ssl_params(url, driver, …)`（`url_params.rs:503`）：postgres / mysql_native / postgres_native 各一套写法 | 每加一个驱动就得在 `chain` 里加分支——外层能力被驱动实现牵着走 |

**实测（2026-11-28，逐条回链源码，均为本次现场核实）**

| # | 结论 | 证据 |
|---|---|---|
| 1 | 隧道已生产接线，守卫**按 `conn_id`** 持有 | `runtime.rs:358` 应用 → `:379-386` `self.tunnels.insert(conn_id, guards)` → `:1042-1048` 关闭时 `take` + drop |
| 2 | **T3 插件也继承隧道**（"插件绕开隧道"的判断是错的） | `factory.rs:110-118`：`url_override`（= `effective_url`，已改写为 `127.0.0.1:port`）原样 `serde_json::to_value(&config)` 交给插件；`DriverConnectionConfig::new` 的 `connection_method` 默认 `Direct`（`config.rs:81`），插件不会重复建隧道 |
| 3 | **但 T3 丢 TLS 配置** | `config.rs:62-64` 的 `tls` 标了 `#[serde(skip)]` → 序列化时丢弃；`url_params.rs:593-598` 对未知驱动（JDBC/插件）直接 `return Ok(url)`，注释自认"待接"。结果：插件只拿到 URL 里的 `sslmode`，**没有 CA / 客户端证书 / verify 意图** |
| 4 | **D2 有依赖源码证据**：隧道下 `verify-full` 必失败 | tokio-postgres `tls.rs:49-50`：「The domain name is provided for certificate verification and SNI」，`make_tls_connect(&mut self, domain: &str)`；`postgres-native-tls 0.5.3` 的 `MakeTlsConnector::new(connector)` 不接受 domain → **domain 只能来自 URL host** → 改写后即 `127.0.0.1` |
| 5 | **「勾了校验但没填 CA」= 静默不校验** | `url_params.rs:459-464`：`(true, Some)` → `VerifyCa`，其余（含 `(true, None)`）→ `Require`；`:467-469` `Require` 不算 `requires_verification`；`postgres_native.rs:134-138` 据此设 `danger_accept_invalid_certs(true)`。而 `native_tls::TlsConnector::builder()` 默认使用系统信任库，**这次降级是不必要的** |
| 6 | **审计只有声明、没有执行** | 全仓 grep `sensitiveTableAlert` / `operationRecord` / `sqlLog` **只命中** `migrations/global/009_add_id_prefix_convention.sql`（环境策略端点的种子行）；`crates/` 代码 0 消费点，无审计表 |
| 7 | **凭据三档存在，但它保护的是静态存储，不是运行时交出去的凭据** | 三档实现在 `shared/src/vault_source.rs`（`machine` / `os`(DPAPI, 仅 Windows) / `master`）+ 切档编排 `store/src/persistence/vault_switch.rs` + UI `config_center_vault.rs` + 契约测试 `workbench/tests/connection_config_center.rs:202-204`；但 `factory.rs:111` 注释"口令"原样交出，`url_override` 是注入凭据后的 URL（含 `u:p@`）→ **插件进程必然持有明文**。注：`connection/src/secret.rs` 是 DuckDB Secret，与三档无关（曾误用它否定三档，此处更正） |

**设计：`Endpoint`（结构化连接点）+ 三类正交层**

```rust
pub struct Endpoint {
    pub target: Target,      // 原貌：host / port / database（TLS 校验与协议语义都用它）
    pub dial: DialAddr,      // 实际拨号：通常是 127.0.0.1:local_port
    pub tls: Option<TlsPlan>,// server_name = target.host（SNI 与证书校验用原貌）
    pub auth: AuthRef,       // 凭据**引用**，不是明文
    pub via: Vec<LinkHop>,   // 人读：ssh:bastion → proxy:corp
    pub audit: Option<AuditHandle>,
    pub rewrite: RewriteKind,// Url | HostPort | Opaque
}

/// 三类层，可任意叠加（这是修 D1 的关键）
pub enum Layer {
    Forward(SshConfig),   // 或 ProxyConfig：只改 dial，建本地监听
    Inject(TlsConfig),    // 只填 tls 计划，永不改 dial
    Observe(AuditSink),   // 零改动，旁挂计量
}
```

编排规则：`Forward` 只改 `dial`、永不改 `target`；`Inject` 只填 `tls`；`Observe` 零改动。三者叠加 → **SSH + TLS 同时开**成立（修 D1），且证书按 `target.host` 校验（修 D2）。

**驱动侧（唯一改动点）**：`DatabaseFactory` 增 `from_endpoint(&Endpoint)`，由**驱动自己**翻译成自家配置——`tokio_postgres::Config` 用 `dial` 拨号、`TlsConnector` 用 `target.host` 作 domain；`mysql_async::Opts` 同理。**方向反转**：从"`chain` 猜驱动词汇"（D3）变成"驱动解释自己的词汇"。

**插件侧**：`session.open` 的 params 从"一个不透明 DSN"扩为

```json
{ "dial": "127.0.0.1:41234", "url": "jdbc:postgresql://127.0.0.1:41234/db",
  "server_name": "db.prod.example.com" }
```

插件认 `server_name` 就能 `verify-full`；不认则**显式降级**（见下 `tls_server_name`），UI 标"该驱动无法在隧道下校验证书主机名"。

**`ConnectCaps` 因此缩为两项**（撤回上一轮的 `HostProxy | SelfConnect` 二分——endpoint 改写已经统一了两条路）：

```rust
pub struct ConnectCaps {
    pub endpoint_shape: EndpointShape, // Url | HostPort | Opaque
    pub tls_server_name: bool,         // 接受 dial 与 server_name 分离
}
```

`Opaque` 才是真正的边界（不是"能否自建连"）：Oracle TNS 描述符、SQL Server named instance、Snowflake/BigQuery（host 即路由）无法改写为 `127.0.0.1:port`，只能 `Direct`，UI 必须明示"不支持隧道/代理"。

**凭据与审计的真实状态（不要按理想写）**

- **凭据**：**at-rest 有保护，in-flight 没有**。三档（机器绑定 / DPAPI / 主密码，`shared/src/vault_source.rs`）只加密 `auth_configs` / `network_configs` 落库的密文；连接建立时口令被注入 URL，T1 与 T3 同等——插件必然收到明文（实测 7）。可行改进两条：① `url_override` 与口令分离，插件只收引用，由宿主在 `session.open` 时用**短时令牌**（TTL 30 秒、绑定 `conn_id`、一次即废）换取——JDBC 的 `Properties` 能放 token，但多数驱动仍要求真实口令，所以只是**缩短窗口**，不是消除；② 审计记录"凭据已授予插件 X"。**不承诺"运行时凭据不出内核"**：JDBC 协议层做不到。
- **审计**：现状**部分实现**（`policy_guard::audit_sql` 已落全局库 `app_logs`，target `audit.sql`，见 `policy_guard.rs:415-442`；三处调用点 `sql_service.rs:566`（denied）/ `:595`（confirm_required）/ `:624`（allowed））。缺的是三个开关**作为独立配置项**的消费（`sqlLog` / `operationRecord` / `sensitiveTableAlert` 只解析不生效）与连接级事件覆盖。要做就得补齐三件，缺一不可：`Observe` 层（有隧道时为本地监听两端计量，驱动无法漏报）、落库表、三开关各自的语义边界——`operationRecord`（连接/执行/DDL 级，可先做）、`sqlLog`（含 SQL 全文与参数脱敏，必须后置）、`sensitiveTableAlert`（需要库表敏感度标注，最晚）。`Direct` 连接没有中间点，覆盖率只能退化为"驱动上报"，这一点必须写进口径，不能对外说"全量审计"。

**落地顺序**：`Endpoint` 重构（改 `apply_network_method` 返回类型）独立一刀，先于 T3 插件协议定稿；`FetchCaps` 不依赖它，可先落。

## 9. 隐藏问题与口径（写给实现者）

| # | 问题 | 现状证据 | 契约口径 |
|---|---|---|---|
| H1 | `has_more` 靠"拿满 n 行"猜 | `editor/src/ports/editor_exec/runner.rs:274` `has_more = rows.len() == limit` | 必须由 `Applied.exhausted` 表达；唯一可靠来源是**读到 n+1 行**（`table_data.rs:106` 的 `limit+1` 做法推广到结果集） |
| H2 | 取消令牌按 `conn_id` 共享，跨文档互杀 | 执行上下文模型未做（0.2.4 不实现），物理连接跨文档共享 | `FetchPlan` 带 **job 句柄**（`request_id`），不复用连接级 token；取消只作用于本作业 |
| H3 | 超时语义不清（语句级 vs 整次取数） | `SqlExecuteOptions.timeout_ms`（`sql_service.rs:63`） | 明确为**整次取数的 deadline**（wall clock），push 循环里按 `should_stop` 检查；第 2 页不被误杀的边界要写进测试 |
| H4 | 环境策略 `max_rows` 与三档上限语义冲突 | `policy_guard.rs:38/139`（环境策略） vs `MAX_QUERY_ROWS`（体验档位） | 两者不同义：环境策略是**安全上限**（不可超），三档是**体验档位**（可调）。规则：取小，且当环境策略生效时状态栏必须显示"受环境策略限制" |
| H5 | 旧分段路径与新契约并存 | `execute_segment` / `window_sql`（`sql_service.rs:100/448`）在生产使用 | **一个结果集只有一条取数路径**；`segment` 仅保留为无游标通道的 L-C 降级，且必须写 `Applied { limit: SqlRewrite }`（界面标红） |
| H6 | C 档中途切换会二次扫描 | —— | 落盘必须**从第一页开始**（sink 直写 parquet），不允许"到 cap 再重跑" |
| H7 | 插件跨进程 Arrow 峰值翻倍 | `plugin-dev-plan.md:135`「跨进程无零拷贝」 | T3 必须分块传 + 边收边落，禁止整包反序列化后再持有；A 档内存优势在 T3 不成立，UI 需如实标注 |
| H8 | `len_hint = None` 的滚动交互 | delegate 按全量 count 摆（`entry.rs:587` `row_count`） | 总行数未知时，滚动条按"已取行数"给 count；滚到已知末尾触发续取，count 增长时保持滚动位置 |
| H9 | 数组展开依赖矩阵文本 | `expanded_arrays` 从 JSON 文本 parse | Arrow `List/Struct` 走结构化展开；降级源保留文本 parse，两条路径结果必须一致（同一用例双跑） |
| H10 | 插件协议缺 `applied` / `len_hint` | `QueryPage`（`sidecar/driver.rs:240-255`）只有 `truncated` / `has_more` / `cursor_id` | 协议加 `applied` / `len_hint`；**兼容老插件**：字段缺失 = `Unknown`；能力走握手上报，按 `(driver_id, version)` 缓存并在升级后失效 |
| H11 | 连接能力的耦合点**被误判** | `chain.rs:91` 已用"本地转发 + URL 改写"外层化（`README.md:53` 刻意如此）；真缺陷是 D1 互斥 enum / D2 丢原貌 / D3 绑驱动词汇（§8.1） | `Endpoint` + 三类正交层；`ConnectCaps` 缩为 `endpoint_shape` / `tls_server_name`，不再有 `SelfConnect` 二分 |
| H12 | `cap` 是单结果集上限，多槽位叠加 | 结果集按文档分槽、淘汰最旧（`store/entry.rs` 的槽位与 `evict_oldest`），5 槽 × cap 会叠加 | 加**全局预算**（如 2 GiB）+ LRU 淘汰；B/C 档的 DuckDB 表与 parquet 文件同样计入预算，不能只算 Rust 堆 |
| H13 | **取消只是"客户端放弃等待"**，服务端不停 | 四驱动统一 `tokio::select!` + drop future：`postgres_native.rs:728`（未用 `CancelToken`）、`mysql_native.rs:742`（未用 kill）、`duckdb.rs:688`、`sqlite.rs:662`（`spawn_blocking` 任务无法 drop，std Mutex 仍被占）；`sql_service.rs:1251` 的 timeout 同层 | 上线前 `FetchCaps.control.cancel` 全标 `false`；状态文案只能写"已放弃等待（服务端可能仍在执行）"；真取消按驱动分别实现（PG `CancelToken`、MySQL 另一连接 `KILL QUERY`、SQLite `InterruptHandle`、DuckDB `interrupt()`） |
| H14 | **PG / DuckDB 事务会把别人的查询卷进来** | `postgres_native.rs:744-760`：`BEGIN` 后 `drop(client)`，`PostgresNativeTransaction` 只持 `Arc<Mutex<Client>>`；DuckDB `duckdb.rs:699-716` 同构（`BEGIN TRANSACTION` 后释放锁） | `BEGIN` 是**会话状态**：事务期必须独占连接（持锁到 commit/rollback，或事务期专用连接）。MySQL 已正确（事务绑池内独立 `Conn`） |
| H15 | **PG/SQLite/DuckDB 单连接串行**，首屏与落盘互斥 | `postgres_native.rs:697` 单 `Arc<Mutex<Client>>`、`:780` `pool_status{size:1}` | push 流水线的"取一页 + 落一页"只能串在同一连接上；想并行必须显式多连接（与 C7 死池一起解决），否则不得承诺"边取边落不加延迟" |
| H16 | 查询缓存键不含 schema/参数/事务 | `query_cache.rs:99-104` `hash(conn_id + sql)`，TTL 600s（`:26`）；而 `SqlExecuteOptions.schema` 会 `SET search_path` / `USE`（`sql_service.rs:75-80`） | 键补 `schema` + 参数摘要 + 事务标识；写路径后 `clear_by_connection`；或直接关掉 `query()` 简化入口的 `use_cache`（`:952`） |
| H17 | `pool_size` 是死配置 | `DriverConnectionConfig.pool_size`（`config.rs:47`）只被 `runtime.rs:729` 写入，无消费点；`StandardPool` 仅单测引用（`standard_pool.rs:429`） | 二选一：接到 mysql_async / PG 多连接；或从高级页移除。**不允许**保留"能配但无效" |
| H18 | 插件驱动缺失时静默族回退 | `driver/src/router.rs:40-51` `resolve_family` 只 `tracing::warn!` | 结果/状态栏明示"由 `<resolved_id>` 替代 `<requested_id>`（插件可能已停用）"；能力位按实际实现的 `(id, version)` 取 |

## 10. 落地刀与验收

| 刀 | 内容 | 风险 | 验收 |
|---|---|---|---|
| 0a | **事务独占连接**（修 H14）：PG `PgTransaction` 持锁到 commit/rollback；DuckDB/SQLite 同构核对 | 中（会暴露串行代价） | 用例：事务未提交时另开查询 → 阻塞而非混入；rollback 后另存数据不丢 |
| 0b | **取消语义诚实化**（修 H13）：`FetchCaps.control.cancel` 全 `false` + 文案改口径；令牌改 per-request（`request_id`，修 R3） | 低 | 文案矩阵；取消后 `SHOW PROCESSLIST` 仍可见（如实记录） |
| 1 | `fetch.rs`：`FetchCaps` / `ConnectCaps`（`endpoint_shape` + `tls_server_name`）/ `Applied` / `Provenance` / `Degradation`；descriptors 声明，值全 `unverified` | 零 | 编译 + 字典测试强制表态 |
| 2 | `FetchPlan` + `PageSink` + `Database::execute_paged` 默认实现（一次取完 + push 一页） | 零 | 既有全绿；mock 驱动断言 push 次数与 `Flow::Stop` |
| 3 | 三档上限替换 `MAX_QUERY_ROWS`；状态栏按 `Applied` 出文案（含 H4 取小规则） | 低 | 文案矩阵用例 |
| 3.5 | `FactKind` 扩族 + `CellView::Null`（修 `fact.rs:198` 与 `table_data.rs:40` 分叉） | 低 | 类型保真矩阵逐格用例 |
| 4 | PG（`prepare_typed` + `query_portal`）/ MySQL（`query_iter`）/ sidecar（`cursor_id`）真 push；DuckDB/SQLite 单次取够 n 行 | 中（需真机） | `n=10` 只回 10 行；`should_stop` 后 `pg_stat_activity` 消失 |
| 5 | `RowWindow` + 窗口文本缓存 + **A 档去矩阵化** + delegate 接窗口 + §5.3 消费者迁移 | 中 | RSS 不随滚动增长；渲染逐像素不回归 |
| 6 | B 档 DuckDB 表 / C 档 parquet 落盘 + 重开恢复 + `Provenance.snapshot_at` | 中 | 关 tab 重开行数/列/快照一致，标"非实时" |
| 7 | T2 ADBC（feature 默认关 + 运行时探测 + 类型保真矩阵） | 中-高 | 与 T1 同用例双跑，`Applied` 一致 |
| — | T4 内核 JDBC/ODBC | **不做** | 由 T3 承接 |

**探针（先于刀 4，结论进 `Acceptance::verified`）**
1. `sqlx` MySQL `fetch` 是否真流式（1000 万行表看内存曲线）；
2. `mysql_async` / `tokio-postgres` drop 流后服务端是否真终止（`SHOW PROCESSLIST` / `pg_stat_activity`）；
3. 各驱动「上限」是服务端截断还是客户端截断（同一 SQL 对比执行计划与实际扫描行数）；
4. PG `query_portal` 取够 n 行后 `COMMIT`，会话是否残留（portal 生命周期）；
5. DuckDB `Rows` drop 后查询是否真停（`interrupt` 语义）。

## 11. 明确不做

- **不改写用户 SQL**（`SqlRewrite` 只作 `Applied` 的历史/外部值）；不做方言表（`LIMIT` / `FETCH FIRST` / `TOP` / `ROWNUM`）。**但存量 `window_sql` 分段续取（`sql_service.rs:100-108` + `SEGMENT_ROWS=1000`）本身就是在改写**，且代码注释自认"每段重跑一次、`ORDER BY` 不稳会重复/跳过行"（`:88-97`）——它必须随刀 3 一并退役，不能以"我们不改写 SQL"的名义留着；
- **不把 stream 句柄放进 UI 进程**：续取走无状态 `FetchOp::Next`；真游标只在通道内部持有；
- **不做 mmap 文件档**、不做后台异步物化 / 后台预取（C 档落盘是显式动作）；
- **不在 `render` 路径做 I/O 或大集合解析**（GPUI-kit 纪律）；
- **不新增第五类驱动通道**（T0–T3 之外不开口子）。

## 12. 服务端游标评估（2026-12-01，按实现实测）

**结论先行**：作为「内核四驱统一能力位」——**不合理**；作为「PG 专属 / 插件通道的可选执行会话」——**合理，但代价必须写进契约**。当前 `server_cursor = false` 不是保守估计，是四驱的真实形态。

### 12.1 四驱续取的真实形态（代码位置）

| 驱动 | `Next{offset}` 怎么实现 | 服务端成本 | 快照 |
|---|---|---|---|
| PG | `postgres_native.rs:820-876`：**每次调用新开一个事务** → `prepare` → `bind` portal → 用 `query_portal(≤1000)` **真消耗** skip 行（行数据经 socket 到客户端再 `drop`）→ 取 `want+1` 行 → `drop(portal)` + `rollback`（portal 随之消亡） | `O(skip + page)`，portal 在 `max_rows` 处挂起，**真省当前页扫描**；但被消耗的 skip 行实打实传输 | 每次调用一个新事务 → 每次都是**新快照**（RC 下按语句） |
| MySQL | `mysql_native.rs:846-892`：`query_iter` 从头重跑，逐行 drain 到 skip | 服务端**全量跑**（无挂起），`QueryResult` 无 `Drop`，连接归还时 `drop_result` 把剩余 socket 读完 | 新语句 → 新快照 |
| SQLite | `sqlite.rs:666-705`：`prepare` + `query([])`，从头 `step` 过 skip | 进程内重扫，`O(skip + page)` | 进程内，期间有写入则漂移 |
| DuckDB | `duckdb.rs:556-631`：同 SQLite（`prepare` + `query([])` 逐行 drain） | 列存重扫；**没有用 `LIMIT/OFFSET` 改写**（改写属"不改用户 SQL"红线之外的手段，本刀未开） | 同上 |

因此 `Control::server_cursor`（`fetch.rs:85-90`，注释已写明"有游标才能保证续取看到同一快照"）在全表四驱上都只能是 `false`，守护测试 `no_driver_claims_a_server_cursor_it_has_not_built`（`fetch.rs:491`）就是拦这个。

### 12.2 为什么（判据，不是偏好）

1. **只有 PG 有真游标**：portal 的生命周期 = 事务。要跨两次 `execute_paged` 保留，必须"一条连接 + 长事务 + 不 rollback 直到用户关闭结果集"。MySQL 没有服务端游标 API（`mysql_async` 只有单向流式消费）；SQLite/DuckDB 是进程内引擎，没有"服务端会话"这个东西。**给四驱声明统一的 `server_cursor` 只能是假的**。
2. **代价从内存转到连接契约**：真游标意味着一个结果集独占一条连接 + 一个长事务（持锁、压 vacuum、影响连接池与事务亲和）。当前模型是"一次执行一事务、`rollback` 即释放"，两者冲突。
3. **收益边界很窄**：游标换来的是「不重复跳行 + 同一快照」。但深分页的痛点是 `O(skip)` 的**重复扫描**，这个问题 **B6（顺序读 + 客户端窗口/落盘）对四驱一视同仁地解决**，且不占连接、不污染事务。
4. **插件通道已经留了位**：`fetch-contract.md:303` 的 T3 协议已参数化 `cursor_id` —— JDBC/ODBC 插件可以自己提供真游标（JDBC `fetchSize` + `useCursorFetch`），宿主只需记账（`Applied`），不需要在内核里造。

对照 DBeaver（只对齐功能、不抄实现）：PG 默认也是"每次执行一批 `fetchSize`"，长游标不是默认行为；MySQL 的 `useCursorFetch` 走 JDBC 层逐批 fetch，本质仍是"顺序读 + 分批"。**"服务端游标"在成熟工具里也不是通吃机制**。

### 12.3 建议路线（待拍板）

1. **保持现状**：`server_cursor = false`，`Next{offset}` 无状态跳行，`scanned_hint` 如实报 `skip + 实取`（已落）。不动能力位语义。
2. **优先 B6**（顺序读 + 本地窗口/落盘）：四驱通吃、不占连接，这是"看全部大结果集"的正解。游标只是它的可选优化。
3. **若要 PG 游标，升级成执行会话而非能力位**：`open_session(sql) -> SessionId` / `session.fetch(n)` / `session.close()`；会话绑定 `(conn, tx, portal)`，生命周期 = 结果集页签，关闭/超时必须 `rollback`；能力字典新增 `session_cursor` 键，只有 PG 声明（守护测试沿用现在的"未实现不许声明"）。
4. **补真实缺口（比游标更该先做）——已落（刀 G）**：`Applied` 增 `consistency: Consistency{Moving|Stable}`（`fetch.rs`，`Default` = `Moving`）。四驱 `execute_paged` 一律 `Moving`（各自 `execute_paged` 处有注释写明为什么）；`Applied::complete`（一次取完、无续取）为 `Stable`；`fetch_exec` 汇总时**两页以上必 `Moving`**（每页都是一次新的 `execute_paged`）。此前"续取可能因并发写入而变"只写在 `FetchOp::Next` 的注释里，用户与审计都看不见。
   剩下的是**呈现**：状态栏/结果集按 `consistency` 提示（B6 一并做），以及 `Applied` 进审计记录（Provenance 已有 `applied` 字段，链路已通）。

## 13. 插件通道（T3）的取数：修掉静默截断（刀 H，2026-12-01）

**结论先行**：插件通道此前是**所有通道里唯一真的会「看错行数」的一条**——它会把 3000 行
结果截成 1000 行，并报告「已取完」。这不是保守降级，是丢事实。

### 13.1 旧形态（按代码实测）

1. `SidecarDatabase` 只实现了 `query` / `query_with_params` / `query_with_cancel`
   （`plugin/src/sidecar/driver.rs:1075-1129`），**没有覆写 `execute_paged`**；
2. 因此走 `Database::execute_paged` 的默认实现（`driver/src/traits.rs:318`）→ 内部调
   `query()` → `run()` 构造 `QueryRequest::new(..)`，`max_rows` 取默认 **1000**
   （`driver.rs:293`）；
3. 对端按 `max_rows` 截断后，`QueryPage::into_query_result()` 只取
   `columns` / `affected_rows` / `data`（`driver.rs:801-807` 的 `..`）——
   **`has_more` / `cursor_id` / `truncated` 三个字段被丢掉**；
4. 默认实现再用 `Applied::complete(rows)` 收尾（刀 G 之后即 `consistency: Stable`）。

于是：`select …` 一张 3000 行的表 → 界面拿到 1000 行 + 「已取完 / 快照稳定」，
用户**没有任何途径**知道还有 2000 行。这比内核四驱的「`Next` 跳行可能漂移」严重得多：
那个是"可能不准"，这个是"静默少给"。

### 13.2 现在（刀 H）

`SidecarDatabase::execute_paged`（`plugin/src/sidecar/driver.rs`，紧随
`query_with_cancel`）自己发请求：

- `max_rows = skip + want + 1`：**多要一行**是判定「是否自然到底」的唯一办法
  （`rows == limit` 分不清「正好这么多」与「被截」，见 `fetch::Exhausted`）；
- 丢掉前 `skip` 行（`slice_batches`：逐批 `ArrowBatch::slice` 零拷贝）——
  `Next{offset}` 的无状态续取语义与内核四驱一致；
- `has_more` / `truncated` 原样翻进 `Applied`：`has_more=true` 或对端承认
  `truncated=true` → `exhausted: No`；回来的行数 < 请求数 → `Yes`；正好相等 →
  `Unknown`（不谎报）；
- `consistency: Moving`（对端每次都从头重跑）；
- `limit: ClientSideStop` —— 宿主请求了 `max_rows` 并自己跳行，**对端是否真在服务端
  挂起未核实**，不夸成 `ServerSide`。

**没有走 `query.fetch(cursor_id, offset, limit)`**：协议表（`plugin-dev-plan.md` §4.2.2）
只写了参数名，`offset` 是「游标内相对偏移」还是「结果集绝对行号」没有写死；参考实现不在
本仓。猜错会重复或漏行，所以这一版先「重跑 + 跳行」，等对端语义真机核验后再开游标
（与 §12.3 第 3 条的 `session_cursor` 是同一件事的两侧）。

### 13.3 证据与剩余

| 项 | 结果 |
|---|---|
| `database_real_process::paged_fetch_asks_for_a_page_and_reports_has_more` | **1 passed**（首页 500 行 / `truncated` / `exhausted=No` / `scanned=501` / `Moving`；续取 500 行；越界页 0 行且 `Yes`；小结果 10 行 `Yes` 不谎报） |
| 反向（把覆写改名 → 走默认实现） | **红**（默认实现 3000 行进 `sink`、`exhausted=Yes`，与断言冲突，exit 101） |
| `cargo test -p rds-plugin` 全量 | **19 个 test result 全 ok**（fixture 新增 `paged` 标记不影响旧用例） |
| `cargo check -p rds-engine -p rds-plugin --lib` | 无 error |

**没做的（如实记）**：

1. **游标没有释放口**：`method.rs` 的 method 表里没有 `query.close`，对端若已持
   `cursor_id`，只能等会话收摊一起释放。这是协议缺口，不在本刀里假装解决。
2. **`Applied` 还没进插件协议**（`fetch-contract.md:416` 的 H10）：宿主能记账，但线格式
   上仍只有 `has_more`/`truncated`；对端的 `scanned_hint` 与"在哪一层停"拿不到。
3. **没有按 `Flow::Stop` 提前结束**：本实现每次调用只推一页，`Stop` 只是「这一页之外
   不要了」——节约的是宿主内存，不是对端扫描（对端已经把这一页算完了）。

## 14. 声明与事实对账：`Applied.limit` 的唯一来源（刀 I，2026-12-01）

**问题**：`Applied.limit`（本次实际在哪一层停）此前是每个驱动在自己 `execute_paged`
里**手写**的字面量（PG 写 `ServerSide`、另三个写 `ClientSideStop`），而
`FETCH_CAPABILITY_TABLE` 里还有一份同样的声明。两份真源，改一处忘另一处就会出现
「能力页说服务端真上限、实际在客户端停」这种两张皮。刀 H 里插件通道更糟：写
`ClientSideStop` 纯属**替对端宣称**——对端在服务端挂起还是全取后按 `max_rows` 回传，
宿主根本看不见。

**改法**（`fetch::declared_limit(driver_id)`）：

- 新增 `pub fn declared_limit(driver_id) -> LimitImpl`：能力表里有 → 声明值；
  没有（插件 / 第三方）→ `LimitImpl::Unknown`，不猜成 `None` 或 `ClientSideStop`。
- 四驱 `execute_paged` 的正常取数路径改用它（`sqlite` / `duckdb` / `mysql_native` /
  `postgres_native`）；「一页都没取」的早退分支改报 `LimitImpl::None`（没取数就没有
  「在哪一层停」这件事）。
- 插件通道 `SidecarDatabase::execute_paged` 同样走它 → 插件驱动一律 `Unknown`。

**为什么这才是"能力一块"该有的形状**：声明是给界面/门控看的，事实是给审计看的；
两者必须同一个来源。插件驱动的**粗粒度**能力（是否支持 `fetch`）已经由清单
`features` 声明（`factory.rs:566` → `with_capabilities`），但**细节**（上限层）清单里没有，
协议里也没有 —— 所以只能是 `Unknown`，直到 H10 把 `applied` 放进 `QueryPage`。

| 证据 | 结果 |
|---|---|
| `fetch::tests::declared_limit_reads_the_table_and_defaults_to_unknown` | **通过**（四驱与表逐一相等；`rds.driver.oracle` / `jdbc.sqlserver` / `brand_new` → `Unknown`） |
| `sqlite_paged_fetch::first_page_stops_after_n_plus_one_rows` | 断言改成**读能力表**比对（不经 `declared_limit`），**通过** |
| `duckdb_paged_fetch` 首屏用例 | 同上，**通过** |
| 反向（把 sqlite 正常路径写成 `LimitImpl::ServerSide` 字面量） | **红**：`left: ServerSide, right: ClientSideStop`（`Applied.limit 必须等于能力表的声明`） |
| `cargo test -p rds-driver --lib` / 两套 paged / `database_real_process` | **136 / 6 + 5 / 8 全绿** |

## 15. 插件通道的 `applied`：把「对端的事实」搬过线路（刀 J，2026-12-01）

刀 I 把 `Applied.limit` 收归能力表后，插件驱动的取值只能是 `Unknown`——因为**协议里
根本没有这个字段**。宿主看不见两件事：

1. 对端是在**服务端挂起**（真上限，扫描量 = 取回量）还是**全取后按 `max_rows` 回传**
   （客户端停，扫描量远大于取回量）；
2. 续取是不是同一快照（对端有没有游标 / 事务）。

这两件事都不是宿主能推出来的（`row_count` / `has_more` 只说明「还有没有」）。
把它们留给界面去猜，等于把推断标成事实。

**改法**：`QueryPage` 增 `applied: Option<WireApplied>`，协议 `result.applied` 可选对象：

| 字段 | 取值 | 缺省（宿主推断） |
|---|---|---|
| `limit` | `server_side` / `client_side_stop` / `none` / `unknown` | 落回 `declared_limit`（插件不在表里 → `Unknown`） |
| `scanned` | 整数 | 退到「这一页取回多少」——那是下界，注释写清楚 |
| `consistency` | `moving` / `stable` | 一律 `Moving`（宁可保守） |

不认识的值/类型 → 该字段当作没给，不报错、不阻断（**这不是兼容层**：字段可选是协议
形状，宿主永远按「缺 = 没声明」处理；对已有 `has_more` 语义不做双轨）。

| 证据 | 结果 |
|---|---|
| `database_real_process::paged_fetch_asks_for_a_page_and_reports_has_more` | 对端自报 `client_side_stop` / `scanned=3000` / `moving`，宿主三条断言逐一相等（`scanned_hint` 从 501 变为 3000） |
| 反向（把 `peer_claims.limit` 强制成 `None`） | **红**：`left: Unknown, right: ClientSideStop` |
| `cargo test -p rds-plugin`（全包） | 296（lib）+ 各集成全绿；`database_real_process` 8 passed |

**没做的**：`query.close`（协议里仍没有）——`applied` 只解决「报事实」，不解决
「对端游标何时释放」；`scanned` 只是对端自报，宿主无法交叉验证（诊断用，不进决策）。

## 16. `session_cursor` 的前置条件（刀 K 探针，2026-12-01，真机 PG 18.6）

给 PG 加「服务端游标」之前，先把两个坑实测出来：

**坑 1：`WITH HOLD` 的前提是「同一条 PG 连接」**
`query_portal` 需要持有 `Transaction`（`deadpool_postgres::Transaction<'a>` 借用连接
guard，不能跨请求存活）。替代是 `DECLARE c CURSOR WITH HOLD FOR …`——它在**声明它的
事务提交后仍然存在**，之后每次 `FETCH FORWARD n FROM c` 都是新事务。代价是必须钉住
同一物理连接（池每次给不同连接 → `cursor "c" does not exist`）。

> 真机实测（`hold_cursor_survives_across_transactions`）：`DECLARE probe_hold_cur CURSOR
> WITH HOLD FOR SELECT …` 在 PG 18.6 上**成功**。
> 语法注意：`DECLARE name CURSOR [WITH HOLD] FOR`；写成 `DECLARE name WITH HOLD CURSOR FOR`
> 会报 `syntax error at or near "WITH"`（第一次就踩了这个）。

**坑 2：`FETCH` 目前被当成写语句**
`is_read_only_sql`（`crate::utils`，六驱动共用）不认 `FETCH` / `DECLARE` / `CLOSE`，所以
`Database::query("FETCH FORWARD 500 FROM c")` 走 `execute_writing` → `total_rows = 0`。

> 真机实测：`db.query("FETCH FORWARD 500 FROM probe_hold_cur")` 返回 `total_rows = 0`
> （`assert_eq!(500)` 失败，`left: 0`）。

**因此 `session_cursor` 的实现清单（顺序不能反）**：

1. 驱动内钉一条物理连接（专门持有，不复用「每次 `lock()` 取池」的路径）；
2. 游标三命令走**查询通道**——不依赖通用 `is_read_only_sql` 口径，在 `session_cursor`
   契约里直接调底层 `client.query`（这些命令本来也不该出现在 SQL 编辑器里）；
3. 能力键 `session_cursor = Ready` 之后，`Applied.consistency = Stable` 才有真实来源；
4. 释放：`CLOSE` + 连接归还兜底（`WITH HOLD` 游标在会话结束时自动关闭）。

这条路线已按 §17 落地：探针被 `pg_cursor_session` 真机套件取代（3 条，全绿）。

## 17. `session_cursor` 落地（刀 L，2026-12-01）

§16 的清单按顺序做完了，只有一处与预想不同——那是真机打出来的。

**契约**（`fetch.rs`，对象安全，async_trait）：

```rust
pub trait CursorSession: Send + Sync {
    async fn open_cursor(&self, sql: &str) -> Result<(), CoreError>;
    async fn fetch_cursor(&self, want: u32, sink: &mut dyn PageSink) -> Result<Applied, CoreError>;
    async fn close_cursor(&self) -> Result<(), CoreError>;   // 幂等
    fn has_cursor(&self) -> bool;
}
```

**PG 实现**（`postgres_native.rs`）：

- 钉连接：这个驱动本来就是**单条** `tokio_postgres::Client`（不是池），无需改造；
- `DECLARE rds_fetch_cursor CURSOR WITH HOLD FOR …`（`prepare` 先跑一次只为取列名，
  空页也要表头）；`close_cursor` 先 `take` 再 `CLOSE`，关不掉不算致命（会话结束服务端清）；
- 游标三命令**直接走底层 `client.query`**，不经过 `is_read_only_sql`（§16 坑 2）。

**真机打出来的那个 bug（已修）**：用 `want + 1` 判「是否还有」——但 `FETCH` 不能回退，
多读的那一行被游标吃掉，第 2 页从第 **502** 行开始。

> 实测：`cursor_keeps_position_and_reports_stable` 首次红，
> `left: [Some(502)] / right: [Some(501)]`。

修法：驱动内留一行 **carry**（`cursor_pending: Vec<Row>`，最多 1 行）。下一页先交 carry
再补取，位置与交付始终对齐。修完第 1/2/3 页首行 = **1 / 501 / 1001**。

| 证据（真机 PG 18.6 @ 192.168.3.138） | 结果 |
|---|---|
| `pg_cursor_session::cursor_keeps_position_and_reports_stable` | 3 页 500/500/200，首行 1/501/1001，每页 `Stable` + `ServerSide`，第 4 次 `Exhausted::Yes` |
| `pg_cursor_session::close_is_idempotent_and_open_replaces_the_old_cursor` | 连开两次不报 `cursor already exists`；连关两次成功；`has_cursor` 如实翻转 |
| `pg_cursor_session::stop_before_fetch_reports_none_limit` | 取之前就停 → `LimitImpl::None`，不声称服务端停 |
| `no_driver_claims_a_server_cursor_it_has_not_built`（白名单双向） | 表里只有 PG 为 `true`；反向（把 PG 改 `false`）→ **红** `left: false / right: true` |
| `cargo test -p rds-driver --lib` | **136 passed** |

**边界（写清楚，避免误读）**：

- **engine 尚未接线**：`execute_paged` 仍是默认路径，`CursorSession` 目前只有驱动侧契约 +
  真机用例。下一步是在 `fetch_exec` 里按 `server_cursor` 能力位选路（长结果集才用会话）。
- `consistency = Stable` 只在**这条连接**上成立；连接被替换（重连/自愈）时游标随之消失，
  调用方必须重新 `open_cursor`——`has_cursor` 是唯一判据。
- 不支持跳行/`Range`：游标只前进，`fetch_cursor` 的 `want` 是「往后取多少」。
- 代价：占住连接直到 `close_cursor`，所以它是**可选会话**，不是四驱统一能力位（§12 结论不变）。

## 18. 消费侧接线：`fetch_exec` 按能力选路（刀 M，2026-12-01）

驱动有了会话，engine 也得够得到它——`fetch_exec` 拿的是 `DynDatabase`
（`Arc<dyn Database>`），不能 downcast。所以入口挂在 trait 上：

```rust
// traits.rs
fn cursor_session(&self) -> Option<&dyn CursorSession> { None }   // 默认：只能无状态分页
```

PG 覆写成 `Some(self)`。`fetch()` 里就一句判断：有会话 → `fetch_via_cursor`，
没有 → 原路径（`execute_paged` 循环）。

**两条路只在「位置在哪」不同**：

| | `execute_paged` 循环 | `fetch_via_cursor` |
|---|---|---|
| 取数调用 | `execute_paged(sql, First/Next{offset})` | `fetch_cursor(want)`（want = 往后取多少） |
| 跨页一致性 | 每页重跑 → 汇总强制 `Moving` | 服务端位置 → 保留 `Stable` |
| 释放 | 无状态，无需释放 | 必须 `close_cursor`（成功/失败都关） |

**游标必须关**：`open_cursor` 成功后把循环单独包一层，`fetch_via_cursor` 无论 `Ok/Err`
都调 `close_cursor`——失败路径 `?` 会提前返回，不包这一层就漏关。

| 证据 | 结果 |
|---|---|
| `fetch_exec::cursor_session_keeps_stable_and_closes` | 假会话 1200 行 → 3 页、汇总 `Stable`、`limit = ServerSide`、`close` 恰好 1 次 |
| `fetch_exec::cursor_session_stops_at_cap` | 上限 700 → 取 700、`truncated`、游标仍关 |
| 反向（汇总强制 `Moving`） | **红**：`left: Moving, right: Stable` |
| `cargo test -p rds-engine --lib fetch_exec` | **7 passed**（5 旧 + 2 新） |

**未做（下一步）**：engine 侧的真机端到端（PG 600 行经 `fetch()` → `Stable`）还没写，
目前由驱动套件（`pg_cursor_session` 3 条真机）+ engine 假会话用例两头夹住。

## 19. 端到端取证：`fetch()` 在真机上确实走了会话（刀 N，2026-12-01）

假会话证明「循环写对了」，驱动套件证明「会话本身对」，都不证明**接线在真机上生效**。
这一刀补中间那段：`crates/engine/tests/pg_cursor_end_to_end.rs`。

| 用例 | 断言 | 结果 |
|---|---|---|
| `pg_fetch_goes_through_the_cursor_session`（真机 PG，600 行） | 结果 600 行、`pages == 2`、`consistency == Stable`、`limit == ServerSide`、`!truncated` | **通过** |
| `sqlite_fetch_stays_moving_without_a_cursor`（内存库 600 行） | 同样的形状但无会话 → `Moving` | **通过**（对照：分歧是能力决定的，不是巧合） |
| 反向（把会话分支强制成 `None`） | — | **红**：`left: Moving, right: Stable` |

反向那条是这一刀的核心证据：它证明 `Stable` 不是从别处漏进来的，而是**只有会话路径
才给得出**。否则一个「两页都报 Stable」的假断言也能绿。

## 20. 取数事实进结果条目（刀 O2，2026-12-01）

刀 A–N 把事实打到了 `SqlExecuteResult.applied`，但界面一直读不到：
`crates/app/src/editor_ports/sql.rs::outcome` 只搬 `truncated`，`Applied` **在边界处被丢掉**。
本刀补这条链，不改任何取数行为，只让事实走得更远：

```
Applied
  → engine::services::sql_service::fetch_facts()   （自由函数 + SqlExecuteResult 方法）
  → exec_channel::FetchFacts                        （limit / consistency 两维）
  → TableData::with_fetch                           （#[serde(skip)]：运行态事实，不落盘）
  → ResultEntry::with_fetch                         （结果条目）
  → 状态栏                                           （下一刀接渲染）
```

三条硬口径：

1. `applied = None` → 两项都是 `Unknown`，**不得**冒充 `ClientSideStop`。事务、写语句、
   缓存命中都走这条；"不知道"必须显示成"无法判定"。
2. `LimitImpl::None` 与 `LimitImpl::Unknown` 不合并：前者是"驱动说没有上限参数"（事实），
   后者是"没探测"（不知道）。两种都得在 UI 上分得开。
3. `scanned_hint` 不外带：诊断数字留在引擎日志，状态行不放冰冷的扫描量。

类型为什么放 `exec-channel` 而不是 `editor-model` / `shared`：`editor-model` 是**零依赖契约层**
（`Cargo.toml` 明写"不得引入 GPUI / tokio / 驱动 / 文件系统"），`result-panel` 又不反向依赖 editor。
`FetchFacts` 属于"一次取数停在哪层"的通道语义，而两侧都已在读 `exec-channel` ——
新增依赖边只会破坏分层。

验证：`cargo test -p rds-engine --test fetch_facts` **4 passed**；
`cargo test -p rds-app --test editor_result` **6 passed**（新增 2 条：事实原样落到条目 / 新表如实 `Unknown`）；
`cargo test -p rds-result-panel --lib` **543 passed**。

## 21. 状态行真把话说出来（刀 O3，2026-12-01）

刀 O2 把事实送到了 `ResultEntry`，但**状态行没显示**——查证时发现更糟：

- `ResultStatus.truncated_hint` 由 `editor_result_view` 写入，但渲染层**从未读过**它；
- `truncation_notice` / `fetch_more_hint` / `window_fetch_active` 三个提示函数在 `grid/` 里
  **没有任何调用点**（只有定义与测试）。

也就是说"结果不完整必须说出来"此前只在数据层成立，界面一声不响。本刀做两件事：

1. `editor_result_view::fetch_note(&ResultEntry) -> Option<String>`（纯函数，5 条断言）：
   - 截断 → `结果不完整：<为什么>`；`why` 按 `FetchLimit` 分四档：
     `已达服务端上限` / `客户端读到上限就停（服务端可能已扫全表）` /
     `驱动没有上限参数，只能全取` / `上限方式无法判定`；
   - 还有下一段 → 按 `FetchConsistency`：`Moving` 给「跨页可能重复或跳过（续取是新语句）」，
     `Stable` 给「服务端游标 · 跨页稳定」，`Unknown` 不出声；
   - 一次取完且没截断 → `None`（不为"有提示"编一句）。
2. `grid/status.rs::status_bar` 在中段只读位之后渲染这个字段
   （`editor-result-fetch-note` 调试选择器，`max_w 12rem` + `truncate`，muted 色）——
   **不占**右段「内存 / 耗时 / 条数」三项（用户 2026-10-28 口径）。

验证：`cargo test -p rds-app --test editor_result_view` **24 passed**（新增 5）；
`cargo test -p rds-result-panel --lib` **543 passed**。

