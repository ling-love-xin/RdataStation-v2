# 解释查询（EXPLAIN / 执行计划）设计

> 状态：设计稿，未实现。
> 口径来源：全部为**本仓源码**（行号即证据）与 `crates/engine/src/duckdb/explain.rs` 里 2026-11-27 的
> DuckDB / MySQL 真机实测样本。凡未在本仓实测的外部行为，本文一律标「待探针」，不写成结论。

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
`静态计划`）与解析档位（`T1` / `T2` / `T3`）。推导规则：

```
加速档        → 真实计划（DuckDB 的 EXPLAIN）
源库档 + 驱动能给 → 真实计划（DuckDB / PG / MySQL / SQLite）
源库档 + 驱动给不了 → 静态计划（MSSQL 会话开关、Oracle 两步）
未绑定连接    → 静态计划
```

- 没有「选档位」控件：能力是 `(驱动, 连接)` 的属性，给它做成开关等于让用户以为能换来源。
- 静态计划时画布顶部必须有一行横幅写清**为什么没有真计划**（未绑定 / MSSQL 会话开关 / Oracle 两步），
  而不是只说「这是静态计划」。
- 连接**不可选**：窗口属于文档，连接是文档的属性 —— 编辑器上是什么连接，这扇窗就是什么连接。
  用户换连接的方式只有换文档，不在计划窗里给下拉。

**C2 解析不出来就显示原文，绝不臆造树。** 认不出的形态给「未解析（原文）」徽标 + 原始行。
理由：PG 的默认 EXPLAIN 是缩进文本树，按空格猜层级一旦猜错，给出的父子关系是**假的**，比不给更坏。
注意区分两件事：**「真计划但没解析」仍是真实计划**（来源徽标不变，只是档位 T3），与「没有真计划只有静态推导」不是一回事。

**C3 不默认真跑。** `ANALYZE` / `EXPLAIN ANALYZE` 会真执行一遍 SQL，做成显式开关「估 / 实」，默认「估」；
开了之后结果区必须标红一行「实际执行（真跑了一遍）」，且只对只读语句开放。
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
  已经够表达四家；迁移时字段含义保持不变。
- **`extra_info: BTreeMap<String, String>` 是承重墙**：各家计划里最有信息量的东西都在键值里
  （DuckDB `Projections` / `Filters` / `Estimated Cardinality`；PG `Filter` / `Index Cond` / `Sort Key`）。
  所以**不需要**为每家设计专有节点类型（那会变成 N 套 `match`），只需要「树 + 键值袋 + 一句摘要」。
- **节点身份用路径 `Vec<u32>`**（如 `[0, 2, 1]`），不用指针也不建 ID 表：窗口是无状态渲染，选中态/折叠态
  以路径为键，重新解析或换档位时不会失配。

## 5 四方言的解析档位（诚实矩阵）

| 方言 | 今天下发 | 返回形态 | 档位 | 依据 |
|---|---|---|---|---|
| DuckDB | `EXPLAIN` | 2 列，`explain_value` 是 JSON（源码头部注释实测） | **T1 结构化**（解析器已有） | `duckdb/explain.rs:3-13` |
| DuckDB（加速/联邦） | 同上 | 同上，含 `MYSQL_QUERY` / `POSTGRES_SCAN` 等外部源算子 | **T1 + 下推标注** | `SourceScanFacts`（`:168`）+ 2026-11-27 真机样本 |
| PostgreSQL | `EXPLAIN` | 一列缩进文本树 | **T2**：先试 `EXPLAIN (FORMAT JSON)`（PG 支持 JSON 形态，**本仓未实测 → 探针**），通了就能和 DuckDB 共用 JSON 解析器；探针不过则退 T3 | 待探针 |
| MySQL | `EXPLAIN` | 表格：`id / select_type / table / type / key / rows / Extra`，**每表一行，本身不是树** | **T3 表格语义化**：按「访问路径 + 预估行数 + 用到的索引」排成列表，**禁止画成父子** | 形态来自 MySQL EXPLAIN 的既定列；本仓未实测 |
| SQLite | `EXPLAIN QUERY PLAN` | `(id, parent, detail)` | **T2**：`parent` 列天然给树，解析成本最低 | 待探针 |
| MSSQL | 今天 `None` | 会话开关后才返回计划 | **本版无真计划 → 静态计划**（通道未接，非库给不出）：`SET SHOWPLAN_XML ON` 返回的是可解析 XML，接上即 T1 | `explain.rs:32-34` |
| Oracle | 今天 `None` | `EXPLAIN PLAN FOR` + `DBMS_XPLAN` | **本版无真计划 → 静态计划**（同上）：`DBMS_XPLAN.DISPLAY` 的 `FORMAT` 能给结构化列 | 同上 |

档位定义：**T1** = 结构化树（节点类型已判定）；**T2** = 解析成树（结构可靠，节点类型只做关键字识别）；
**T3** = 不画树，原文 + 语义化列。降级必须显式，不能悄悄按最优档渲染。
**来源（真实/静态）与档位（T1/T2/T3）是两根轴**：T3 仍然可以是真实计划（PG 原文未解析），静态计划的档位记作「本地推导」。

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
│          [a] · Filters (a>0)  │ 算子耗时 0.90 ms                               │
│          「过滤已下推」        │ 扫描行   1000                                  │
│                               │ 估算偏差 估 200 → 实 999（×5.0）               │
│                               │ extra_info  Table / Type / Projections / …     │
├──────────────────────────────┴───────────────────────────────────────────────┤
│ EXPLAIN (FORMAT JSON) · 4 个算子 · 最深 4 层 · 源库 · 真实计划 · 估             │
└──────────────────────────────────────────────────────────────────────────────┘
```

同一份计划开了「实际执行」后，最外层语句变 `EXPLAIN ANALYZE (FORMAT JSON)`，行尾变
`999 行 · 0.90 ms · ×5`，状态行换成 `analyzed_plan` 的总耗时 / 扫描行 / 中间行 / 峰值内存 /
spill / 优化器规则数 —— 数字全来自实测（§5.3 第 12、15 条），不补、不估。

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
- 「实」档时行尾由 `≈200` 换成 `999 行 · 0.90 ms · ×5`（实际输出行、该算子耗时、与估算的比值，
  来自 `intermediate_rows` / `timing` / 节点估算，§5.3 第 11、15 条）；右侧详情加「实际输出 / 算子耗时 /
  扫描行 / 估算偏差」四项；状态行换成 `analyzed_plan` 的全局数（总耗时、扫描行、中间行、峰值内存、
  spill、优化器规则数与耗时）。
- 拿到 `{"result":"error"}`（§5.3 第 14 条）时，画布只显示一行错误横幅 + 原文，**不渲染树**、不显示「0 个算子」。
- 右侧详情是 `extra_info` 的**全量**键值表 —— 这是把解析器榨干后的落点，不做裁剪。
  多值字段（`Projections` 是数组）按 `k: v1, v2` 展开，不显示 `[object Object]`/`a,b` 的真相丢失。
- 底部状态行里的数字**全部来自解析结果**（节点数、深度、来源、档位、下发语句），不估算、不美化。
- 树容器滚动归自己（`min_h_0` + `overflow_y_scrollbar`），左右分栏 `HSplit` 可拖。

## 7 落地顺序（四刀）

| 刀 | 内容 | 验收 |
|---|---|---|
| **E-1** | 中性模型搬进 `rds-sql::explain`；engine 的 DuckDB 解析改为产出它；窗口渲染树 + 详情 + 状态行 | `REAL_IN_MEMORY_PLAN`（`duckdb/explain.rs` 已有的真机样本）解析后，树节点数/深度/`Projections` 与样本一致；窗口在源库档显示它、无连接时静态档可用 |
| **E-2** | SQLite `QUERY PLAN` 解析（`parent` 列）；PG `EXPLAIN (FORMAT JSON)` 探针（真连 PG，看是否与 DuckDB 同构） | 探针日志落 `.rds/tmp/`，结论写回本文 §5；探针通过则 PG 进 T1 档 |
| **E-3** | MySQL T3 表格语义化；命名收敛（「解释计划」→ 档位里的「静态计划」） | MySQL 计划在窗口里是列表 + 「非树形计划」说明，不出现虚假父子 |
| **E-4** | 估 / 实开关（`EXPLAIN ANALYZE`） | 默认关；开了必须标「实际执行」且只对只读语句开放 |
| **E-5** | MSSQL 会话开关通道（`SHOWPLAN_XML`）：临时开 → 执行 → `finally` 关；开关期间**禁用共享连接** | XML 能解析成 T1；开关关闭后同连接恢复正常查询（用例要钉住"关掉之后还能跑普通 SQL"） |
| **E-6** | Oracle 两步通道（`EXPLAIN PLAN FOR` + `DBMS_XPLAN.DISPLAY`）：`STATEMENT_ID` 唯一、`PLAN_TABLE` 清理 | 拿到的列能进 T2/T3；两步失败时不留残留计划行 |

依赖：E-1 是其余各刀的地基（没有中性模型，各家解析器无处落）。E-2 / E-3 互不依赖，可并行；
E-4 独立；E-5 / E-6 各自独立，都需要新的「非前缀」执行路径（今天的 `explain_sql` 只会拼前缀，
`crates/sql/src/explain.rs:21`），所以不塞进 E-1。

## 8 非目标（明确不做）

- **不做计划对比**（两次计划 diff）：需要"计划版本"概念，与文档/SQL 版本强耦合，另一份设计。
- **不做代价模型 / 索引建议**：DuckDB 的 JSON 计划里 `estimated_cost` 恒为 `None`（`duckdb/explain.rs:88`
  注释），拿不到成本就没有可比的数；索引建议需要统计信息 + 负载，是 advisor，不是 viewer。
- **不用 sqlglot `planner` 补全源库计划**：两份来源不同的计划拼在一起，用户无法分辨哪一条是数据库说的。
- **本轮不接 MSSQL / Oracle 取计划通道**：不是"永久不做"——它们能出真计划（§5.1），只是需要会话开关与
  两步写入，各自排一刀（E-5 / E-6）。本轮先给静态计划 + 横幅写清"通道未接"。

## 9 已定 / 待点头

已定（用户 2026-11-27 口径，不再讨论）：

- 一扇窗，来源推导（真实 / 静态），**不提供档位切换**。
- 连接不可选，跟随文档绑定。
- 不叫「逻辑计划」，统一「静态计划」。
- 驱动给不出计划时，静态计划兜底 + 横幅写明原因。

待点头：

1. **MySQL 走 T3**：它的 EXPLAIN 本来就不是树，画成树是编造——接受吗？
2. **估/实开关排最后一刀**，前三刀只做「估」——接受吗？
3. DuckDB 2.0.1 的 `analyzed_plan`（第 10-12 条）与 `physical_plan` **是两种形状**：
   是给它们两套 DTO（`PlanNode` 加 `Option<ActualFacts>` 也行，但 `query`/`system`/`optimizer` 三块要塞进
   新的 `AnalyzeSummary`），还是 E-4 之前只认 `physical_plan`、`ANALYZE` 一律显示原文？倾向后者。
4. 纯 cast 投影压成一行（第 9 条）——接受吗？这条会改变用户看到的层数（4 层显示成 3 行）。

## 10 与其它能力的关系

- 与**血缘**共用"真窗口 + 自渲染 TitleBar + 单画板/单树"的骨架，但不共用画线逻辑（计划树是层级的，
  不是 DAG）。
- 与**结果集**不重复：`执行计划` 结果集（今天那张裸行表）保留 —— 它是"原始证据"，窗口是"读法"。
  窗口工具栏的「打开结果集」就是跳到那张表，方便复制原文对账。
- 与**方言转换**无关：转换只改文本，不产生计划。
