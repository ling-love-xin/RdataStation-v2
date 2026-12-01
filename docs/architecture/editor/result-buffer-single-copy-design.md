# 结果集唯一持有层设计稿：一份成本 / 零复制 / 显示期格式化

> 状态：**设计定稿**，S0a-1（消费式结果转换）、S0a-1b（信封消费式落库）与 S0a-2（`QueryPayload` 枚举化）已落地，其余为待办。
> 基线：`feat/fetch-spec` @ `11508227`。本文的行号除特别注明外，均指该基线。
> 关系：本文覆盖 `db-core-design.md` 台账 #3 与 `fetch-contract.md` §5 的「Arrow 为唯一来源」口径；冲突项集中列在 §9，不在本刀里改旧文档，留作独立一刀。

## 0. 结论摘要

四家竞品（本项目、DBFlux、RustGrid、DBeaver）的数据库返回的都是**行式结果**。三家竞品只做一次类型归一就交给渲染，本项目做了四次全量转换，其中「行 → 列（Arrow）→ 行」是纯往返。修正方向不是「换个更好的载体」，而是：

1. 主干回到驱动原生形态：**一次归一、零矩阵复制、一份常驻、显示期才格式化**；
2. Arrow 只在**分析 / 联邦 / 超预算落盘**支路上按需构造，构造时释放原载体；
3. 上层统一走一个消费面 `value_at(row, col)`，后端可替换但同时只挂一个；
4. 中小数据量这只是**追平**三家；真正的领先在「按字节自适应页」与「整集算子下推」——只有本项目有本地列式引擎。

## 1. 不可破的规矩

| # | 规矩 | 为什么 |
|---|---|---|
| R1 | 任何时刻（含跨档切换瞬间）全局只有一份权威数据 | 切换用 `move` + 释放，不是「先建新的再删旧的」 |
| R2 | 显示文本是可视窗口的派生缓存，不算第二份 | 成本 ∝ 屏幕面积，不随结果集增长 |
| R3 | 载体由**驱动协议原生形态**决定，不强制统一 | 行式协议转置成列式必然多付一遍 `O(rows×cols)` |
| R4 | 「一份」由类型系统保证，不靠纪律 | `QueryResult` 的双字段结构允许双存回潮，应改枚举 |
| R5 | 上限常量分离命名 | 转档阈值必须严格小于取数硬上限，否则到顶时已无数据可转 |
| R6 | 整集算子必须能从消费面下推 | 否则落盘/游标档无法排序、过滤、导出 |

R5 的候选命名：`TIER_SWITCH_BYTES`（建议 64–128 MiB）/ `FETCH_HARD_CAP_ROWS = 1_000_000` / `FETCH_HARD_CAP_BYTES = 256 MB` / `GLOBAL_BUDGET_BYTES = 2 GiB`（5 槽共用，现仅 FIFO 无全局预算，`store/entry.rs:76`）。

## 2. 现状：四次转换，六份常驻

| 跳 | 位置 | 动作 |
|---|---|---|
| 1 | `driver/src/native/*.rs` | 驱动拿到行式 `Row`（`duckdb.rs:457-478` 是 `Vec<Vec<duckdb::types::Value>>`） |
| 2 | `mysql_native.rs:577-694`、`postgres_native.rs:474/614`、`sqlite.rs:1781-1908`、`duckdb.rs:502` | `*_rows_to_arrow` **转置**成 `RecordBatch`。SQLite 每列先扫全行推断类型（`:1795-1818`）再扫一遍造数组（`:1835+`）；MySQL 另有 `detect_by_values` / `column_overflows_i64` 扫描 |
| 3 | `shared/src/models.rs:95-105` | `with_batches` 从 Arrow **反展开**成 `Vec<Vec<Value>>`，每格一次 `arrow_value_at` |
| 4 | `app/src/editor_ports/sql.rs:164-193`（基线） | 按引用借用 + 逐格 `Text(s) => s.clone()`、`editor_result.rs:35-39` 再 `map(cell_text)` 字符串化 |

失真点：`Date32 → 文本`（`models.rs:822`）、`Bytes(usize)` 只留长度（`sql.rs:192`）、`Value` 仅六变体。`db-core-design.md:124` 自认「两次全量复制、峰值 2 份」，原话：「真问题是该 move 的地方用了 borrow + clone」。

内存口径（`fetch-contract.md:210-217`，20 列 Int64，项目自己的估算，非实测）：20 万行 → Arrow 32 MB + 矩阵 ×5 160 MB ≈ **192 MB**；100 万行 → 160 MB + 800 MB ≈ **960 MB**；`rows_as_text()` 在 20 万行是 **400 万次 `to_string()`**。`SetSlot`（`store/store.rs:64-80`）同槽并列 `entry`（字符串矩阵）与 `fact`（`Arc<FactFrame>` Arrow 批），是双份的结构性来源。

## 3. 目标规格：一个消费面 + 可替换后端

```
驱动原生行式值
   └─ 一次归一（move，零矩阵复制）→ TableBuffer（唯一权威，一份）
        ├─ value_at(row,col) → CellView / Cow<str>  → 网格可见窗口（显示期格式化）
        └─ sort / filter / aggregate / export 算子口
             ├─ 后端 = 堆内行式：内存执行
             └─ 后端 = DuckDB 表 / parquet：SQL 下推，不回读 Rust 堆
```

后端切换：`堆内行式 → DuckDB 表 → parquet`，仅在分析、联邦、超预算时构造 Arrow；**写成功后原子替换 + 释放旧载体**。`FactFrame::release_batches`（`shared/src/fact.rs:173`）是全仓唯一真正做到一份的范式，应推广成通则。

命名：唯一持有层**不要叫 `RowSet`**——`result_panel/src/rowset.rs` 已是行级叠加层（`db-core-design.md:126` 明确要求另取名）。

渲染层无需推倒：`grid/mod.rs:28-38` 已写明「不预计算任何展示文本，只回答可见窗口那一格」，`grid/cell.rs:231` 只画可见行并带类型感知样式。改造只换底层载体。

## 4. 比「一份」更优的三处

1. **零复制优于「一次归一」**：归一无法省（各驱动值类型不同），但矩阵复制可以省。`db-core-design.md:124` 的两处 borrow + clone 改成整页所有权 move 后，稳态与峰值都是一份。本刀 S0a-1 兑现第一处。
2. **按字节自适应页优于固定行数**：常量核准——本项目 `DEFAULT_FETCH_ROWS = 500`（`sql_service.rs:119`）、DBeaver `RESULT_SET_MAX_ROWS = 200`（`ModelPreferences.java:354`）、RustGrid `PAGE_SIZE_OPTIONS = [100,500,1000,2000,5000,10000]` / `NO_LIMIT_PAGE_SIZE = 200_000`（`app/mod.rs:2447,2450`）、DBFlux `editor_row_limit = 10_000`（`config_loader.rs:2790`）。同样 500 行，20 列 Int64 ≈80 KB、20 列 4 KB TEXT ≈40 MB，差约 500 倍。`PageSink` push + `Flow::Stop`（`fetch.rs:317-328`）与 `estimated_bytes`（`fact.rs:248`）已具备按水位叫停的接口，只差接线。
3. **整集算子下推**：三家都没有本地分析引擎，排序/过滤/统计必在客户端 `O(N)`；本项目有 `append_record_batch`（`duckdb_service.rs:274-282`）、`tmp_q_` 临时表、`ATTACH ... READ_ONLY`（`accel.rs:269-270`），且 `view_rows.rs:758-768` 已用 `frame.column_i128/column_number` 走列式比较。**前提缺口**：`FactFrame::value_at` 在表档释放后直接返回 `RowIndexOutOfRange`（`fact.rs:188-193`），源码里没有任何按行号窗口读 DuckDB 表的实现。

另需补 **BlobRef 惰性引用**：DBeaver 的 `fetchValueObject` 返回原始对象、LOB 不物化（`ResultSetDataReceiver.java:118-130`）；本项目 `CellValue::Bytes(usize)` 只记长度。行数、列数相同而含大 BLOB 时，内存可以差几个数量级。

## 5. 同样数据量，四家对照

| 同样取 N 行 × 20 列 | 本项目现状 | 本稿规格 | DBeaver | RustGrid | DBFlux |
|---|---|---|---|---|---|
| 首屏 500 行（1 万格） | 4 次遍历 / 约 3 万次分配 / ≥4 份物化 | 1 次遍历、**0 次矩阵复制**、1 份、约 600 个可见格格式化 | 200 行 ×3 段，1 次遍历、`Object[]` 装箱 | 默认 1000 行一页（多取一倍） | SQL 编辑器仍全量取（≤1 万行）+ IPC 副本 |
| 20 万行（400 万格） | ≈192 MB + 400 万次 `to_string()` | ≈32 MB + 窗口 <100 KB | 需滚 1000 段；全量时 JVM 装箱 ≈120 MB+ | ≈96 MB，无淘汰无预算 | 编辑器 1 万行截断，取不到 |
| 100 万行（2000 万格） | ≈960 MB | S3 落盘后 Rust 堆 O(可见窗口) | 5000 段；`fetchAll` 约 600 MB–1.2 GB | 封顶 20 万行 | 截断 1 万行 |

四家都是虚拟表渲染（DBeaver `SWT.VIRTUAL` `LightGrid.java:408`、RustGrid GPUI `uniform_list` `grid_view.rs:590`、本项目按需取值）。差别只在**格式化的时机**：竞品显示期现算，本项目入库时全量字符串化。

## 6. 落刀顺序（每刀：分支 → 一刀 → 一验证 → 一提交 → 删分支）

| 刀 | 内容 | 验证口径 |
|---|---|---|
| **S0a-1**（已落，`15c25173`） | `outcome` / `table` / `cell` 改消费式，消除第一处 borrow + clone | 新增指针断言：`Value::Text` 的堆缓冲指针在转换后不变 |
| **S0a-1b**（已落） | 信封消费式落库：`entry_of` / `record` / `apply_group_reply` / 执行泵改消费式，消除第二处 borrow + clone（`editor_result.rs:35-39` 的 `map(cell_text)`）；非表格回执 `Captured` 从 `outcome.clone()` 改整份 move | `cargo check -p rds-app --tests` 通过；既有回执落库断言（`editor_result*` 系列）全绿 |
| **S0a-2**（已落） | `QueryResult` 改 `enum QueryPayload { Rows, Batches }`，`with_batches` 不再预展开行值；删 `total_rows` 字段（从载荷现算）与 `recompute_computed_fields`；新增 `to_rows` / `into_rows` / `into_parts` 统一取行口径；`table()` 经 `into_parts` 一次物化 | 编译通过即证明无双存路径；`models.rs` 单测（载荷形态断言 + 序列化契约回归）全绿 |
| S0b | 停 `SetSlot` 双份；`fact` 成为 `TableBuffer` 的一个后端而非并列字段 | 同槽内存断言（槽只持一份） |
| S1 | `CellValue` 补 Decimal/Date/Time/Timestamp + BlobRef + `as_display() -> Cow` + `as_edit_value()`；`editor_ports` 不再降字符串 | 类型保真矩阵、`NULL` 与空串区分、编辑键值测试 |
| S2 | 统一消费面 `value_at` + 消费者迁移（渲染/复制/排序/过滤/编辑旧值/导出） | `view_rows.rs` 排序筛选、`changes.rs` 编辑旧值回归 |
| S3 | 补表档按行号窗口读，再接后端切换与算子下推 | 100 万行落盘后窗口读回内容一致、内存不增长 |
| 并行 | 按字节页、`FetchMore/FetchAll` 按钮接线（台账 #1，现落 `Plan::Unrouted` `editor_result_exec.rs:426`） | 反向断言 `FetchMore → Run(Append)`，翻页后行数 = 500 |

## 7. 本刀 S0a-1 的范围与验证

改动文件：`crates/app/src/editor_ports/sql.rs`、`crates/app/tests/editor_ports.rs`。

- `outcome(SqlExecuteResult)`、`table(QueryResult, bool)`、`cell(Value)` 全部改消费式；`fetch_facts()` 在解构前取出，`applied` 的事实不随数据走。
- 列名用 `into_iter` move，`column_types` 顺序消费（与原先 `get(index)` 的缺列补空串语义等价）；`Value::Text(String) → CellValue::Text(String)` 零 clone。
- `QueryResult.batches` 在解构时被丢弃：执行桥内本就没有任何消费者，主链路原本就没读它；这一刀让「丢弃」变成显式的所有权语义。
- **验证**：`cargo test -p rds-app --test editor_ports`。新增 `sql_bridge_moves_text_values_without_copying_the_string_buffer`，断言转换前后 `String::as_ptr()` 相同——若实现退回 clone，指针必变，断言即失败。原有四个执行桥断言（列宽补齐、NULL/空串区分、Bytes 只留长度、行宽不符报错、审计徽标搬运）保持不变。

明确**不在本刀**：`QueryResult` 枚举化、驱动直产、`ResultEntry` 去字符串矩阵、表档窗口读、按钮接线、文档旧条款修正。

## 7b. 刀 S0a-1b 的范围（信封消费式落库）

台账 #2 第二处的消除。改动：`crates/editor/model/src/result.rs`（`Envelope::into_parts` / `TableData::into_parts` / `Column::into_name_type` 三个消费式拆解口）、`crates/app/src/{editor_result.rs, editor_result_store.rs, editor_result_view.rs, editor_exec_pump.rs}`、对应测试（`editor_result*.rs` 的 `record`/`entry_of`/`apply_group_reply` 调用点去引用）。

- `entry_of(Envelope)`：信封拆解后**全字段 move**——列名/列类型（`Column::into_name_type`）、`Text` 行值（零 clone）、`meta.sql` / `meta.connection` / 错误原文。
- `record(Envelope) -> (Recorded, Option<Envelope>)`：信封所有权落入存储；**唯一退回**的是分组回执（不落槽，面板分组页还要用表格）；非表格回执的 `Captured` 由 `outcome.clone()` 改为**整份 move**（流/富输出/提示的快照不再复制一份）。
- 执行泵：`document` 与失败原因在消费前先取（一条短文本的 clone，非全量复制）；输出类成功判据改用回执自带的 `kind`，不再借信封。
- **附带收益**：分组页投影（`apply_group_reply`）原先经 `entry_of(&envelope)` 全量克隆一份字符串矩阵，现在同样零拷贝 move。
- 明确**不在本刀**：`ResultEntry.rows` 仍是 `Vec<Vec<String>>`（去字符串化是 S1/S2）；`Recorded` 枚举形态、泵的成功判据语义均不变。

## 8. 超出本稿规格的更优方案（供后续评估，均未落地）

本稿把「一份成本」当作目标。还有三层可以把它继续压低，但每层都在换代价：

### 8.1 零转换投影：连「一次归一」也省掉

结果模型不把驱动值变成 `CellValue` 枚举，而是持有驱动交付的**原始页缓冲**，只暴露 `fn value_at(row, col) -> ValueRef<'_>`（`Str(&str)` / `Bytes(&[u8])` / `Int` / `Decimal` …借用视图）。值只在被看见时投影，稳态内存比一份 `CellValue` 矩阵更紧。

代价：缓冲生命周期绑到结果槽；跨 IPC / 序列化 / 编辑快照时必须物化；每个驱动要实现统一的 `RowSource` trait。**适合驱动与 UI 同进程（本项目四驱正是）**。

### 8.2 协议层列式直读：让 Arrow 从「转置产物」变成「原生交付」

本项目 Arrow 冗余的根因不是格式，而是**行式 wire 协议 → 驱动内手动转置**。若协议层直接给列式（PG `COPY BINARY`、DuckDB `query_arrow`、ClickHouse Native、Arrow Flight），Arrow 就是零转换、最省内存、全类型保真的载体，`value_at` 从 array 借用，且能零拷贝直灌 DuckDB。

这时 R3 会让「档 1 不产 Arrow」的规矩**自动反转**：驱动原生是列式就直接持有 Arrow，不再转行。代价是驱动 wire 升级（SQLite 无列式协议），行式与列式驱动必须长期共存——这正好是「消费面统一、载体可替换」存在的理由。**这一层回答了「Arrow 到底该不该在主链路」：该，但必须来自协议，不能来自转置。**

### 8.3 服务端游标 + 窗口持有：从「一份」到「零份常驻」

`CursorSession`（`fetch.rs:345`）已有 PG 实现（`DECLARE … CURSOR WITH HOLD`），`Consistency::Stable`。若结果模型只持有当前窗口 ±1 屏 + 游标句柄，滚动时 `FETCH n`，**客户端堆里就没有整集**，即 0 份常驻。

代价：随机访问整集的能力消失，排序/过滤/查找/导出必须全部下推到源库或 DuckDB；游标占住连接；无服务端游标的驱动回落「重跑窗口」（`Moving`，须按 `fetch_note` 如实告知）。这是把 R1 推到极致的形态。

### 8.4 终局组合

**协议层列式直读 + 服务端游标 / 落盘 + 算子下推** = 客户端从不持有整集，只持有「取数位置 + 一屏投影 + 算子执行地」。届时「档」不再是内存档位，而是两个正交维度：*取数位置* 与 *算子执行地*。

| 方案 | 常驻份数 | 转换次数 | 主要代价 |
|---|---|---|---|
| 本稿规格 | 1 | 1（归一） | 需迁移消费面 |
| 8.1 零转换投影 | 1（更紧） | 0 | 生命周期、跨进程物化 |
| 8.2 协议层列式 | 1（列式最省） | 0 | 驱动 wire 升级、行/列共存 |
| 8.3 游标 + 窗口 | **0** | 0 | 无随机访问、算子必须下推 |
| 8.4 组合 | **0** | 0 | 三者代价叠加 |

建议：先按本稿把消费面做出来，再评估 8.2（收益最大、与现有 DuckDB 能力最契合）；8.3 只在只读浏览场景做可选模式。

## 9. 与现有文档的冲突与纠偏项（留作独立一刀）

| 出处 | 现状口径 | 本稿口径 |
|---|---|---|
| `db-core-design.md` §2 第 10 条 | 只持一份、显示期格式化、Arrow 与行值不双存 | **一致，保留** |
| `db-core-design.md` 台账 #3（`:177`） | `with_batches` 懒展开，**Arrow 批次为唯一来源** | **冲突**：行式源不产 Arrow；Arrow 只在支路按需构造 |
| `fetch-contract.md:206` §5 | A 档「Arrow 唯一持有 + 窗口文本缓存」 | **冲突**：同上；A 档应为类型化行值 |
| `fetch-contract.md:203` | 废弃 8 MiB / 3 MiB 双水位滞回 | 一致，保留 |
| `db-core-design.md:124` 台账 #2 | 两次 borrow + clone、峰值 2 份 | S0a-1 已消第一处；S0a-1b 已消第二处（`editor_result.rs:35-39` 信封消费式落库） |
| `shared/src/fact.rs:15-16` | `FactState::None` 把加速档/联邦档归为「无事实档」 | 概念混淆：建议把「显示档 / 事实载体 / 执行通道」三词分开 |

## 10. 反向断言守护

- 本刀：`String::as_ptr()` 转换前后相同 → 退回 clone 即失败。
- S0a-2：编译通过即证明 `QueryPayload` 枚举无双存路径。
- S1：`Date32` 不再退化文本、NULL 与 `"NULL"` 不同形、编辑键值 `None` 不写成空串。
- S3：落盘后 `value_at` 仍能按行号取到值（现 `RowIndexOutOfRange`），且 Rust 堆不再随行数增长。
- 台账 #1：`FetchMore` 必须 `Run(Append)`，现有 `editor_result_exec.rs:347` 的 `Unrouted` 断言要反向。
