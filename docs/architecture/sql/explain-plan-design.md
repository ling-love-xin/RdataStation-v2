# 解释查询（EXPLAIN / 执行计划）设计

> 状态：设计稿，未实现。
> 口径来源：**本仓源码**（行号即证据）+ 两次真机探针（2026-11-27 与 2026-12-05，均在本机
> `third_party/duckdb/2.0.1`，引擎 `version()` 自报 `v2.0.1`）。凡未实测的外部行为一律标「待探针」，不写成结论。
> 本版范围见 §5：只有 DuckDB 做全量，其余方言静态计划。

## 0 一句话

真计划只有一个来源：**数据库自己的 EXPLAIN**（加速/联邦档是 **DuckDB 的 EXPLAIN**）。
拿不到真计划时（驱动不给、或没连库）只显示 **静态计划**（sqlglot 按 AST 推导），并写明为什么拿不到；
两者从今天起不再共用「解释」这一个词，也不叫「逻辑计划」。

## 1 今天已有的四块（台账）

| # | 能力 | 位置 | 状态 |
|---|---|---|---|
| 1 | 按方言生成 EXPLAIN 前缀 | `crates/sql/src/explain.rs:21` | MySQL / PG / DuckDB → `EXPLAIN`；SQLite → `EXPLAIN QUERY PLAN`；MSSQL / Oracle / Ansi → `None`（**明确拒绝**，多步动作不硬拼）。4 条单测 |
| 2 | 执行入口 | `crates/app/src/editor_run.rs:35` `RunCommand::Explain` | 取段同主执行（选区优先，`:128`）；`explain_code` 加前缀下发；落**新结果集**，标题「执行计划」（`crates/result_panel/src/sets.rs:437` 用例），带通道徽标 |
| 3 | DuckDB 计划解析 | `crates/engine/src/duckdb/explain.rs`（约 850 行） | `EXPLAIN (FORMAT JSON)` → `PlanNode` 树（`name` / `children` / `extra_info` / `Estimated Cardinality`）+ `SourceScanFacts`（联邦下推：投影已推/未推、过滤已推/未推、整句下推） |
| 4 | 离线静态算子图 | `crates/sql/src/analysis.rs:1213` `plan_summary`、`:1247` `plan_graph`；UI 在 `crates/app/src/sql_panel.rs:73` `open_explain` | 渲染成 Mermaid + 「复制」的只读对话框。源码注释自述**不是**源库 EXPLAIN（`analysis.rs:37`） |

## 2 缺口：为什么说「还没有设计」

- **G1 真计划的树没有任何 UI 消费者。** 全仓 grep `PlanNode` / `SourceScanFacts`，除 `duckdb/explain.rs`
  自身与 `crates/engine/tests/federation_explain_probe.rs` 外**零引用**。用户点「执行计划」，DuckDB 下看到的
  是两列裸行（`explain_key` / `explain_value`，其中 value 是一坨 JSON），PG 下是一列长文本。解析器写好了，
  没人用。
- **G2 只有 DuckDB 的 JSON 形态被解析。** 其余方言返回的形态根本不同，而设计里从没写清各家的「计划长什么样」。
- **G3 命名撞车。** 工具栏里「解释计划」（离线、sqlglot、不连库）与「执行计划」（真库、要连接）是两个词，
  用户没有任何线索知道区别；前者还会在没连接时给人一种"我已经看到执行计划了"的错觉。

## 3 三条必须钉住的口径

**C1 一扇窗，来源是推导的，不让人选。** 窗口只叫「执行计划」，工具栏只显示两枚**只读**徽标：来源（`真实计划` /
`静态计划`）与档位（`T1` / `本地推导`）。推导规则：

```
加速档（DuckDB）          → 真实计划
源库档 + 连接是 DuckDB    → 真实计划
源库档 + 其余方言         → 静态计划（本版只接了 DuckDB 的取计划通道）
未绑定连接                → 静态计划
```

- 没有「选档位」控件：能力是 `(驱动, 连接)` 的属性，给它做成开关等于让用户以为能换来源。
- 静态计划时画布顶部必须有一行横幅写清**为什么没有真计划**（未绑定连接 / 该方言的通道本版未接），
  而不是只说「这是静态计划」。
- 连接**不可选**：窗口属于文档，连接是文档的属性 —— 编辑器上是什么连接，这扇窗就是什么连接。
  用户换连接的方式只有换文档，不在计划窗里给下拉。

**C2 解析不出来就显示原文，绝不臆造树。** 认不出的形态给「未解析（原文）」徽标 + 原始行。
理由：PG 的默认 EXPLAIN 是缩进文本树，按空格猜层级一旦猜错，给出的父子关系是**假的**，比不给更坏。
注意区分两件事：**「真计划但没解析」仍是真实计划**（来源徽标不变），与「没有真计划只有静态推导」不是一回事。

**C3 不默认真跑。** 「实」档要靠 profiling 把查询真跑一遍（§5.4 第 7 条），做成显式开关，默认「估」；
开了之后结果区必须标红一行「实际执行（真跑了一遍，剖析有额外开销）」，且只对只读语句开放。
静态计划无 SQL 可发，「实际执行」在静态档一律禁用。

### 3.1 为什么叫「静态计划」而不是「逻辑计划」

用户否掉了「逻辑计划」：有的数据库自己就产出逻辑计划（带算子、代价、转换规则），那是它的**真计划**；
sqlglot 这份是按 AST 推的文本级算子图，不读统计信息、不做代价估算。叫「逻辑计划」会让人以为看到的是
数据库内部的东西。所以本文与 UI 统一用 **静态计划（本地推导）**，且永远与「真实计划」并列出现。

## 4 数据模型：为什么放 `rds-sql`

- **依赖方向决定位置**：`crates/engine/Cargo.toml` 依赖 `rds-sql`，反向不成立。中性模型只有放 `rds-sql`
  才能同时被「生产者」（engine 里跑 EXPLAIN 并解析）和「消费者」（UI）引用。放 engine 则 UI 必须依赖 engine
  才能拿到一个纯数据类型。
- **沿用现有字段语义，不另造一套**：`PlanNode` 的
  `node_type` / `description` / `estimated_cost` / `estimated_rows` / `children` / `operator` / `extra_info`
  已经够表达各家；迁移时字段含义保持不变。`ActualFacts` 另作可选字段挂在同一节点上（§5.4 第 6 条），
  而不是新建「剖析节点」类型。
- **`extra_info: BTreeMap<String, String>` 是承重墙**：各家计划里最有信息量的东西都在键值里
  （DuckDB `Projections` / `Filters` / `Estimated Cardinality`；PG `Filter` / `Index Cond` / `Sort Key`）。
  所以**不需要**为每家设计专有节点类型（那会变成 N 套 `match`），只需要「树 + 键值袋 + 一句摘要」。
- **节点身份用路径 `Vec<u32>`**（如 `[0, 2, 1]`），不用指针也不建 ID 表：窗口是无状态渲染，选中态/折叠态
  以路径为键，重新解析或换档位时不会失配。

## 5 本版口径：DuckDB 全量实现，其余方言静态计划

用户口径（2026-12-05）：**DuckDB 这一条链路做到「榨干引擎」；其它数据库本版一律 sqlglot 静态计划。**
这是排期判断，不是能力判断 —— 其余方言的取计划通道设计仍在 §5.1 保留，只是本版不接。

| 方言 | 本版下发 | 返回形态 | 档位 |
|---|---|---|---|
| DuckDB（源库） | `EXPLAIN (FORMAT JSON)`；「实」档走 profiling 文件（§5.4） | 结构化 JSON 树 | **T1 真实计划（唯一全量实现）** |
| DuckDB（加速 / 联邦） | 同上 | 同上 + 外部源算子 | **T1 + 下推标注**（§5.2） |
| PostgreSQL | 不发 | — | **静态计划（本地推导）** |
| MySQL | 不发 | — | **静态计划（本地推导）** |
| SQLite | 不发 | — | **静态计划（本地推导）** |
| MSSQL | 不发 | — | **静态计划（本地推导）** |
| Oracle | 不发 | — | **静态计划（本地推导）** |

档位只剩两种：**T1** = 引擎给的结构化树；**静态计划** = sqlglot 按 AST 推的算子图，档位记作「本地推导」。
**来源（真实 / 静态）与档位是两根轴**；静态计划不再叫 T2 / T3 —— 那会让人以为"差一点就是真计划"。

### 5.1 「取计划」不是一个动作，是三种通道

| 通道 | 方言 | 怎么做 | 约束（决定了它必须单独排一刀） |
|---|---|---|---|
| 前缀型 | DuckDB / PG / MySQL / SQLite | 一条 `EXPLAIN …`（SQLite 要 `EXPLAIN QUERY PLAN`，裸 `EXPLAIN` 给的是 VM 指令流） | 无副作用，可与普通查询共用连接 |
| 会话开关型 | SQL Server | `SET SHOWPLAN_XML ON` → 执行语句（**返回计划而不是结果**）→ `SET SHOWPLAN_XML OFF` | 开关是**连接级**的：这段时间同一连接上的其它标签页拿不到数据；必须 `finally` 关掉，且不能被并发复用 |
| 两步型 | Oracle | `EXPLAIN PLAN SET STATEMENT_ID='…' FOR <stmt>` → `SELECT … FROM TABLE(DBMS_XPLAN.DISPLAY(…))` | 要保证 `STATEMENT_ID` 唯一（否则同会话多份计划互相覆盖），`PLAN_TABLE` 有残留要清 |

**结论：所谓「MSSQL / Oracle 只有静态计划」，是这三条通道里后两条还没接，不是数据库给不出计划。**
用户口径（2026-11-27）：源库是什么库，就该看什么库的计划。所以静态计划对这两家只是**临时兜底**，
横幅文案必须写「这条通道本版还没接」，而不是「该库不支持」。

### 5.2 加速 / 联邦档：看的就是 DuckDB 的计划

- 加速档不是「源库计划 + 本地计划」的混合，**只有一个来源：DuckDB 的 `EXPLAIN (FORMAT JSON)`**。
  源库是 MySQL 还是 Oracle 不影响这一点——源只是被 `ATTACH` 成外部库
  （`crates/driver/src/native/duckdb.rs:1191`：`ATTACH '<conn>' AS <name> (TYPE '<driver>')`）。
- 因此联邦档下 MSSQL / Oracle **也能看到真计划**（今天唯一能看到的方式），因为说话的是 DuckDB，
  一个请求都没发给 SQL Server / Oracle 的优化器。
- 外部源在计划里只有两种形态（真机实测，`crates/engine/src/duckdb/explain.rs:207-221`）：
  - **扫描形态** `*_SCAN`：`POSTGRES_SCAN` / `SQLITE_SCAN` / `ORACLE_ATTACHED_SCAN` / `MYSQL_SCAN`，
    带 `Table` / `Projections` / `Filters`，能判下推；
  - **表函数形态** `*_QUERY`：`MYSQL_QUERY` / `POSTGRES_QUERY` / `ORACLE_QUERY`，整句交给源端执行，
    本地看不到投影与过滤（MySQL 的**所有**外部源查询都是这一族，DuckDB 2.0.1 实测）。
- 渲染口径（四条，落进 E-1 的树）：
  1. 外部源算子**一律当叶子**，不展开「远端内部计划」——拿不到，硬画就是编造；
  2. 叶子第二行写 `SourceScanFacts::summary()`：`投影已推 · 过滤已推` / `投影已推 · 过滤未推` /
     `整句下推 · 源端执行`（`explain.rs:184-205`）；
  3. 整句下推时**不渲染**「投影 / 过滤」两枚小标——那两项事实本地根本不存在；
  4. 跨源 join 时每源一个叶子、本地 join 在上层：哪个源被整句推了、哪个只推了投影，一眼可比。
- 已知空白：`SQLITE_SCAN` 与 mssql 系外部源**本仓没有真机样本**，节点名与 `extra_info` 键名都无实测记录。
  遇到就按「未解析（原文）」显示，不预设名字。

### 5.3 DuckDB 2.0.1 实测形状（渲染口径由此决定）

2026-12-05 在本机 `third_party/duckdb/2.0.1`（crate `duckdb = "=1.20001.0"`）上跑了 10 个用例，
原始证据 `.rds/tmp/dd-explain-probe.log`（709 行），样本表 `t(a,b,c)` 1000 行 + `u(id,name)` 100 行。
下面每一条都来自日志，不是注释推断。

**返回形状**

1. 不管哪种 `EXPLAIN`，结果**恒为两列** `explain_key` / `explain_value`；
   裸 `EXPLAIN` 的 key=`physical_plan`、value 是**框线图文本**（`╭─ Projection ─╮ … │ ~200 rows │`）。
   按行缩进解析文本会失真（框线、`~N rows`、续行都在同一列），所以**只吃 JSON**。
2. `EXPLAIN (FORMAT JSON)`：key=`physical_plan`，value 是**顶层数组**（本次用例 len=1；
   UNION 是一座 `UNION` 节点带 2 个子，不是数组两元）。
3. 节点键只有三个：`name` / `children` / `extra_info`。
   **`extra_info` 的值可能是字符串、字符串数组，也可能是空对象** ——
   join 用例里 `Projections` 是 `["id","name"]`；`UNION`、`DUMMY_SCAN` 的 `extra_info` 是 `{}`。
   解析器必须两种都收，不能假设标量。
4. 实测出现过的 `extra_info` 键：`Table`、`Type`、`Projections`、`Filters`、`Estimated Cardinality`、
   `Order By`、`Join Type`、`Conditions`、`Groups`、`Aggregates`、`Expression`。
   `Estimated Cardinality` 是**字符串**，且几乎每个节点都有。
5. 实测算子名：`PROJECTION`、`ORDER_BY`、`SEQ_SCAN`、`HASH_JOIN`、`HASH_GROUP_BY`、
   `PERFECT_HASH_GROUP_BY`、`WINDOW`、`FILTER`、`UNION`、`DUMMY_SCAN`。
6. **CTE 不出现在计划树里**（被 inline）。多级 CTE 用例直接落到
   `FILTER → PROJECTION → PERFECT_HASH_GROUP_BY → … → SEQ_SCAN`。
   所以「穿透 CTE」在计划树这一侧天然成立，卡片式 CTE 只属于血缘侧，这里不该有 CTE 节点。

**必须剥掉的包装层**

7. `EXPLAIN ANALYZE` 的树外面套三层：`RESULT_COLLECTOR → EXECUTE → EXPLAIN_ANALYZE → 真计划`。
   三层全部剥掉，否则画布凭空多三层、深度与算子数全错。

**投影噪音（这条直接改布局）**

8. `SELECT a FROM t WHERE a > 0 ORDER BY a` 出现 **4 层**：
   `PROJECTION(CAST(#0 AS INTEGER))` → `ORDER_BY` → `PROJECTION(CAST(#0 AS SMALLINT))` → `SEQ_SCAN`。
   两层都是**纯 cast**（只改类型不改数据），属于类型适配噪音；
   但 `__internal_compress_string_uinteger(#1)` 这类**不是**纯 cast，是真投影，**不能折叠**。
9. 渲染取舍：`Projections` 全部匹配 `CAST(#n AS T)` / `#n` 的投影 → 压成**一行**、压暗、
   算子名写「类型适配」，详情里照常给全量 `Projections`。
   一条普通查询就有两层，按两行画会把画布吃掉；但也不隐藏 —— 压一行不是省略信息。

**`ANALYZE` 的形状与普通 `EXPLAIN` 不同（不是同一个模型）**

10. `EXPLAIN ANALYZE (FORMAT JSON)`：key 变成 `analyzed_plan`，value 是**对象不是数组**：
    `{io, operator:[树], optimizer:{~45 条规则各自秒数 + total_time}, physical_planner, planner, query, system}`。
11. 节点多出 `type`、`intermediate_rows`、`intermediate_size_bytes`、`timing`；
    扫描节点另有 `row_groups_scanned`、`rows_scanned`、`total_row_groups_to_scan`。
    **`type` ≠ `name`**：扫描节点 `name=SEQ_SCAN`、`type=TABLE_SCAN`。
12. `query` 块给全局数：`cpu_time`、`total_time`、`total_rows_scanned`、`total_intermediate_rows`、
    `total_intermediate_size_bytes`、`total_row_groups_scanned`；`system` 块给 `peak_buffer_memory`、`total_bytes_spilled`。
13. 不写 `FORMAT JSON` 的 `EXPLAIN ANALYZE` 是文本，多一块 `╭─ Summary ─╮ Total Time: 0.0012s`，
    每节点带 `999 rows  0µs`。**不解析**，与第 1 条同理。

**错误态**

14. `EXPLAIN (ANALYZE, FORMAT JSON)`（选项顺序写错）**不报错**，返回合法的
    `{"result":"error"}` 一个对象。必须识别成错误态并显示原文，**不能渲染成空树**。

**实测偏差（估 vs 实）**

15. 同一查询：`SEQ_SCAN` 估 200 行、实际输出 999 行（≈5×）；`rows_scanned` 1000、`row_groups_scanned` 1/1。
    这是唯一一处「估算会骗人」的实证，也是「估/实」开关的价值所在。
    渲染时把比值直接写在行尾（`×5`），不设"超过 N 倍才提示"的阈值 —— 比值本身是事实。

### 5.4 DuckDB 2.0.1 第二轮实测：剖析、指标与 `EXPLAIN (SQL)`

2026-12-05 第二次探针（`.rds/tmp/dd-probe2.log` + `ddprobe2/profile.json`）。上一轮只验计划树，
这一轮验「除了计划树，引擎还肯给什么」。样本与 §5.3 相同。

1. **先自证版本**：`SELECT version()` → `v2.0.1`。crate 写 `duckdb = "=1.20001.0"`、目录叫 `2.0.1`，
   这些都不算证据，引擎自报才算。所以官方 2.0 页上的能力可以按"应当存在"去验，但每条仍要跑一次。
2. **`EXPLAIN (SQL)` 存在**（2.0 新增）：key=`sql`，value 是把**优化后的逻辑计划还原成 SQL**：
   `SELECT r5.c0 AS a, r5.c1 AS s FROM (SELECT r0.column0 AS c0, "system".main.sum(r0.column2) AS c1
   FROM memory.main.t AS r0(column0, column1, column2) WHERE ((r0.column0 > CAST(10 AS INTEGER)) AND TRUE)
   …) AS r5(c0, c1) ORDER BY r5.c0 ASC NULLS LAST LIMIT CAST(5 AS BIGINT)`。
   它是**计划的读法**，不是可执行 SQL（内部表名 `memory.main.t`、列被改名成 `column0`、别名带列清单），
   所以不能拿去执行，也不能当"改写建议"。不能与 `ANALYZE` / `FORMAT` 组合。
3. **FORMAT 家族都在**：GRAPHVIZ / MERMAID / HTML / YAML / TEXT，key 都是 `physical_plan`，都是整段文本。
   **我们不用它们渲染**：那是第二套 UI（自带字体、主题、布局），嵌进窗口就用不上我们的主题 token，
   也没法做"点节点 ↔ 详情联动"。JSON 是唯一渲染源，其余格式只在「复制原文」里作为可选项给出。
4. **指标目录 `duckdb_available_metrics()`：95 行**，列 `metric_name / metric_type / unit`。
   命名空间恰好等于剖析文件的顶层键（按目录实数）：
   `io` 6 / `operator` 11 / `optimizer` 48 / `parser` 1 / `physical_planner` 4 / `planner` 2 /
   `query` 9 / `storage` 8 / `system` 6。
   结论：**详情面板与状态行的字段必须由目录驱动**，不是我们手写十几个键 —— 硬编码等于把引擎的能力钉死在今天。
   注意 `operator.extra_info` 自己就是一条 `map` 类型指标：`extra_info` 是官方指标，不是野字段。
5. **剖析文件通道可用**：`CALL enable_profiling(format := 'json', save_location := '<abs>.json')`
   → 跑查询 → 文件落盘（本次 4432 字节）→ `CALL disable_profiling()` 复位。
6. **剖析节点 ⊃ 计划节点**：同一节点多出 `type` / `timing` / `intermediate_rows` / `intermediate_size_bytes`，
   扫描节点另有 `row_groups_scanned` / `rows_scanned` / `total_row_groups_to_scan`；
   `children` 与 `extra_info` 的形状与 `physical_plan` **完全一致**。
   → 只需要**一个** `PlanNode` + `Option<ActualFacts>`，不为 ANALYZE 另起 DTO（原 §9 第 3 条到此关闭）。
7. **「实」档改用剖析文件，不用 `EXPLAIN ANALYZE`**：两者都会真跑查询，但剖析文件多给
   `system`（峰值内存 / spill / 临时目录）、48 项优化器指标（目录口径，含各 pass 耗时与 `total_time`）、`parser`/`planner`/`physical_planner`
   三段耗时，以及 `query.sql`（把剖析结果绑回具体标签页 / 多实例窗口）。
   **包装层（实测更正）**：剖析树是 `RESULT_COLLECTOR → EXECUTE → 物理计划`，
   `ANALYZE` 是 `RESULT_COLLECTOR → EXECUTE → EXPLAIN_ANALYZE → 物理计划`。
   为让「计划」与「剖析」两个视图共用同一棵树、同一套坐标，这些包装层**全部剥掉**；
   端到端耗时由 `query.total_time` 承担，不靠包装层的 `timing`。
8. **剖析里的 `optimizer` 只含本次真跑过的 pass**：同一查询目录里有 48 项，本次文件只有 43 项。
   所以详情面板必须按「文件里实际存在的键」渲染、用目录补名称与单位；
   不能拿目录去补零（补零等于声称那个 pass 跑了且耗时 0）。
8. **`tracked_metrics` 可写**（2.0 取代旧的 `custom_profiling_settings`）：
   `SET tracked_metrics = [...]` 实测生效（`duckdb_settings()` 默认值 `[*]`，`profiling_coverage` 默认 `SELECT`）。
   实档只开我们真渲染的指标 —— 降开销也降文件体积。
9. **join 两侧在 JSON 里没有标签**，只有 `children` 顺序：`children[0]` = 探针侧（left）、
   `children[1]` = 构建侧（right）。官方 profiling 页明确 hash join 左探针右构建，本次 `HASH_JOIN` 用例
   `t` 在 0、`u` 在 1，吻合。渲染时按**序号**加「探针 / 构建」小标 —— 这是文档约定，不是从数据里推出来的。
10. **剖析是连接级开关 + 单文件**：`save_location` 固定时后一次查询覆盖前一次。多标签页并发下必须
    **每次跑用唯一文件名**（uuid），读完即删；`finally` 里 `disable_profiling()`，否则同一连接上的普通查询
    一直被记账、一直写文件。

## 6 窗口布局（沿用已定的真窗口骨架）

与血缘 / 方言转换窗口同一套：自渲染 TitleBar + 工具栏，真窗口、多实例、可拖拽缩放。

```
┌ 执行计划 ─────────────────────────────────────────── [复制原文] [打开结果集] ✕ ┐
│ 连接 conn-duckdb-01 · DuckDB 2.0.1  [真实计划] [T1 结构化]  通道 [源库|加速]  [ ] 实际执行 │
├──────────────────────────────┬───────────────────────────────────────────────┤
│ 计划树（Tree）                │ 节点详情                                       │
│  ⏷ 类型适配  CAST(#0 AS INT) ≈200 │ 算子     SEQ_SCAN                          │
│    ⏷ ORDER_BY  a ASC     ≈200 │ 描述     memory.main.t                        │
│      ⏷ 类型适配  CAST(…SMALLINT) ≈200 │ 说明  [a] · Filters (a > 0)            │
│        • SEQ_SCAN t  ≈200     │ 实际输出 999 行                                │
│          [a] · Filters (a>0)  │ 算子耗时 0.26 ms                               │
│          「过滤已下推」        │ 扫描行   1000                                  │
│                               │ 估算偏差 估 200 → 实 999（×5.0）               │
│                               │ extra_info  Table / Type / Projections / …     │
├──────────────────────────────┴───────────────────────────────────────────────┤
│ EXPLAIN (FORMAT JSON) · 4 个算子 · 最深 4 层 · 源库 · 真实计划 · 估             │
└──────────────────────────────────────────────────────────────────────────────┘
```

左栏顶部是一组分段，三个视图共用同一棵树的坐标与展开状态：

| 视图 | 来源 | 内容 |
|---|---|---|
| 计划 | `EXPLAIN (FORMAT JSON)` | 树 + 估算；节点最多两行 |
| 剖析 | profiling 文件（§5.4 第 5-7 条） | 同一棵树，行尾换成 `999 行 · 1.49 ms · ×5`；详情多「本算子」实测项 |
| 优化后 SQL | `EXPLAIN (SQL)`（§5.4 第 2 条） | 只读文本，顶部一行说明「内部名，不可执行，仅解释优化器怎么改写」 |

「剖析」与「优化后 SQL」各需单独跑一次语句（`EXPLAIN (SQL)` 不能与 `FORMAT` / `ANALYZE` 组合），
所以它们是**按需触发**的视图，不是打开窗口就预取。没有真计划时（其余方言 / 未绑定连接）三个分段整体禁用。

开关打开「实际执行」后，状态行换成剖析文件的全局数（总耗时、扫描行、中间行、峰值内存、spill、
优化器 pass 数与总耗时、解析 / 规划三段耗时）—— 数字全部来自剖析文件，不补、不估。
详情面板同时出现「全局」组，按 `duckdb_available_metrics()` 的命名空间分组（§5.4 第 4 条），
条目名、类型、单位都取自目录；目录里没有的键不回显，避免拼出引擎不认的字段。

静态档时画布顶部多一条横幅（`MISSING` 文案）：

```
┌ 执行计划 ────────────────────────────────────────────────────────────────────┐
│ 连接 未绑定连接  [静态计划] [本地推导]  通道 [源库|加速]  [ ] 实际执行（禁用）    │
├──────────────────────────────────────────────────────────────────────────────┤
│ ⚠ 这份文档还没绑定连接 —— 下面这份是 sqlglot 按 AST 推的静态计划，不是数据库计划。 │
│   01 PROJECT  02 FILTER  03 SCAN                                             │
└──────────────────────────────────────────────────────────────────────────────┘
```

- 树节点**最多两行**：算子名 + `rows≈N`；第二行只在有摘要时出现（如 `SourceScanFacts::summary()` 的
  「整句下推 · 源端执行」）。遵循血缘画板「字段行最多两行」的同一条节制原则。
  纯 cast 的投影按 §5.3 第 9 条压成**一行**且压暗（算子名显示「类型适配」），点开详情仍是全量。
- 「实」档时行尾由 `≈200` 换成 `999 行 · 1.49 ms · ×5`（实际输出行、该算子耗时、与估算的比值，
  来自 `intermediate_rows` / `timing` / 节点估算，§5.3 第 11、15 条）；右侧详情加「实际输出 / 算子耗时 /
  扫描行 / 估算偏差」四项；状态行换成 `analyzed_plan` 的全局数（总耗时、扫描行、中间行、峰值内存、
  spill、优化器规则数与耗时）。
- 拿到 `{"result":"error"}`（§5.3 第 14 条）时，画布只显示一行错误横幅 + 原文，**不渲染树**、不显示「0 个算子」。
- 右侧详情是 `extra_info` 的**全量**键值表 —— 这是把解析器榨干后的落点，不做裁剪。
  多值字段（`Projections` 是数组）按 `k: v1, v2` 展开，不显示 `[object Object]`/`a,b` 的真相丢失。
- 底部状态行里的数字**全部来自解析结果**（节点数、深度、来源、档位、下发语句），不估算、不美化。
- 树容器滚动归自己（`min_h_0` + `overflow_y_scrollbar`），左右分栏 `HSplit` 可拖。

## 7 落地顺序（四刀，全部在 DuckDB 这条链上）

| 刀 | 内容 | 验收 |
|---|---|---|
| **E-1** | 中性模型搬进 `rds-sql::explain`；engine 的 DuckDB 解析改为产出它；窗口渲染树 + 详情 + 状态行（估档） | `REAL_IN_MEMORY_PLAN`（`duckdb/explain.rs` 已有真机样本）解析后节点数 / 深度 / `Projections` 与样本一致 |
| **E-2** | 「实」档：`PlanNode` 补 `ActualFacts`（`type` / `timing` / `intermediate_*` / 扫描三项）；剖析文件通道（唯一文件名 → 读 → 删 → `finally` `disable_profiling`）；`tracked_metrics` 收窄；全局块 DTO（`query` / `system` / `optimizer` / `parser` / `planner` / `physical_planner` / `io` / `storage`） | 跑一条只读查询后行尾出实测数；关掉后同连接再跑普通 SQL 不受影响、无残留文件；写语句禁用实档 |
| **E-3** | 指标目录：进程内缓存 `duckdb_available_metrics()`；详情「全局」组按命名空间渲染，名称 / 类型 / 单位取自目录 | 95 项全部可见；目录取不到时降级为「只显示有值的键」并明示，不静默 |
| **E-4** | `EXPLAIN (SQL)` 视图（只读、可复制、不执行，带「内部名」说明） | 内容与 §5.4 第 2 条同形；点击不触发任何执行 |

依赖：E-1 是地基；E-2 依赖 E-1 的 DTO；E-3 只读目录，可与 E-2 并行；E-4 完全独立。

**原 E-2 / E-3 / E-5 / E-6（PG `FORMAT JSON`、MySQL 表格语义化、MSSQL `SHOWPLAN_XML` 会话开关、
Oracle 两步）本版不做**，通道设计留在 §5.1，接着做时不必重新设计。

## 8 非目标（明确不做）

- **本版不接其余方言的真计划**：PG / MySQL / SQLite / MSSQL / Oracle 一律静态计划（§5）。
  通道设计留在 §5.1，不是"这些库给不出计划"。
- **不用引擎自带的 GRAPHVIZ / MERMAID / HTML 渲染**：那是第二套 UI，主题、字体、交互都不归我们，
  也没法做节点选中联动（§5.4 第 3 条）。它们最多作为「复制原文」里的可选项。
- **不硬编码剖析指标**：字段集合以 `duckdb_available_metrics()` 为准，代码里不写死清单（§5.4 第 4 条）。
- **不做计划对比**（两次计划 diff）：需要"计划版本"概念，与文档/SQL 版本强耦合，另一份设计。
- **不做代价模型 / 索引建议**：DuckDB 的 JSON 计划里 `estimated_cost` 恒为 `None`（`duckdb/explain.rs:88`
  注释），拿不到成本就没有可比的数；索引建议需要统计信息 + 负载，是 advisor，不是 viewer。
- **不用 sqlglot `planner` 补全源库计划**：两份来源不同的计划拼在一起，用户无法分辨哪一条是数据库说的。

## 9 已定 / 待点头

已定（用户 2026-12-05 口径，不再讨论）：

- **DuckDB 全量**：计划树 + 剖析 + 优化后 SQL + 指标目录（§5.4）。
- **其余方言静态计划**，横幅写「本版只接了 DuckDB 的取计划通道」，不写"该库不支持"。
- **「实」档 = 剖析文件**，不是 `EXPLAIN ANALYZE`；一个 `PlanNode` + `Option<ActualFacts>`，不设两套 DTO。
- 一扇窗，来源推导（真实 / 静态），**不提供档位切换**。
- 连接不可选，跟随文档绑定。
- 不叫「逻辑计划」，统一「静态计划」。

待点头：

1. 纯 cast 投影压成一行「类型适配」（§5.3 第 9 条）——接受吗？这条会改变用户看到的层数（4 层显示成 3 行）。
2. `EXPLAIN (SQL)` 的位置：左栏第三个分段（本文采用），还是塞进详情折叠区？
3. 实档每次跑用唯一文件名、读完即删（§5.4 第 11 条）——会多一次临时文件 IO，接受吗？
4. 详情「全局」组：95 项按命名空间全量展开，还是默认只显非零值、其余折叠？

## 10 与其它能力的关系

- 与**血缘**共用"真窗口 + 自渲染 TitleBar + 单画板/单树"的骨架，但不共用画线逻辑（计划树是层级的，
  不是 DAG）。
- 与**结果集**不重复：`执行计划` 结果集（今天那张裸行表）保留 —— 它是"原始证据"，窗口是"读法"。
  窗口工具栏的「打开结果集」就是跳到那张表，方便复制原文对账。
- 与**方言转换**无关：转换只改文本，不产生计划。
