# 会话 · 取数 · 写回 一体方案

> 本文取代 `../editor/paging-and-fidelity-plan.md`（那份是"补游标 + keyset"的旧结论，游标已被否决）。
> 范围：内置四库（PG / MySQL / SQLite / DuckDB）。插件后置，但契约按插件可进来设计。
> 归属：**数据库核心**（`crates/engine` / `crates/driver` / `crates/result_panel` 的取数与存储层）。编辑器只提供 tab 生命周期挂点，不持有会话对象。

## 0. 一句话

**编辑器拥有会话（一编辑器一条独占连接，对齐 DBeaver 默认；嵌入式驱动回落共享），会话持有事务与生命周期；取数分三档（服务端限行 / SQL 窗口 / 客户端兜底），首屏只取一页；结果集只持有数据、不持有连接；写回走参数绑定 + 单行身份 + 整批事务。**

三条不可让的底线：

1. **首屏不等全量**——服务端在 N 行处停，不许先物化。
2. **不失真**——不截断、不改类型、不在本地重排；凡是有损，必须在界面上写明。
3. **写回可验证**——每条语句必须能证明"只改了一行"，否则整批回滚。

---

## 1. 现状核对（证据表）

| # | 项 | 现状 | 位置 | 结论 |
|---|---|---|---|---|
| 1 | 事务归属 | 按 `ConnId` 存 `ActiveTransaction`，事务对象**持有物理连接** | `connection_manager.rs:135`、`:130-134`、`:155-159` | 会话的雏形已有，但"按连接"不是"按 tab" |
| 2 | 事务内执行 | `query_in_transaction` 返回 `None` 表示无事务，调用方回落普通路径 | `connection_manager.rs:852-860` | 通道已通 |
| 3 | 自动开事务 | `use_transaction && !is_ddl && !in_transaction` | `sql_service.rs:763-766` | DDL 不进事务，需在生命周期里写明 |
| 4 | 事务内取数 | 事务对象只有 `query`，**没有分页通道** | `sql_service.rs:771-772`（注释自认） | 事务内首屏只能靠 SQL 改写 |
| 5 | 编辑器身份 | 文档只绑 `conn_id`，注释明写"**不是会话身份**" | `federation.rs:59` | 会话层缺位 |
| 6 | 首屏路径 | `fetch()` 优先 `cursor_session()`，PG 走 `DECLARE … WITH HOLD` | `fetch_exec.rs:383`、`postgres_native.rs:1716-1722` | 首屏被整份物化拖住 |
| 7 | 能力表 | PG = `LimitImpl::ServerSide`，且 `server_cursor: true` | `fetch.rs:157-167` | 声明是对的，被 #6 的分支盖住 |
| 8 | 续取 | `supports_offset_fetch` 真 → 窗口 SQL；假 → 客户端跳行 | `traits.rs:369-385`、`sql_service.rs:202-232` | 三档已成型 |
| 9 | 窗口 SQL | 只包一层 `SELECT * FROM (Q) AS rds_segment LIMIT n OFFSET m`，**未外提 ORDER BY** | `sql_service.rs:273-274` | 分页顺序在标准层面不成立 |
| 10 | 结果集 | `RowSource::{Memory, Spill}`，96 MiB 阈值，`try_spill` 在**取完之后**才搬 | `source.rs:58`、`entry.rs:821-843` | 内存峰值 = 全量 |
| 11 | 写回 | 生成**字面量 SQL 文本**，一行一条 | `changes.rs:472`、`:556`、`:667` | 无绑定、无单行保证、无原子性 |
| 12 | 影响行数 | `QueryResult.affected_rows: Option<u32>` 已存在 | `models.rs:51` | 校验通道已有，但没人用 |
| 13 | 行身份 | `ResultEntry.key_columns: Option<Vec<String>>` 已存在 | `entry.rs:353` | 键信息已有，写回未强制 |
| 14 | 全量重查 | `refetch_full(fetch: FullFetch)` | `editor_result_io.rs:669` | 导出走独立通道，已正确 |

---

## 2. 会话模型

### 2.1 会话身份 = 编辑器（2026-12-21 口径变更）

**初版写的是"会话身份 = 连接，tab 只是引用它"，依据是"DBeaver 同构：两个编辑器 tab 共享一个事务"。那个依据是错的（下面有代码），本节推翻它。**

两条不变式都仍在：

- **一条物理连接只承载一个事务域**——一个会话独占一条连接，连接上不会有两个并发事务；
- **结果集不持会话**——取到的行是副本，会话死、数据活。

变的只有"这条连接随谁生灭"：**连接随编辑器会话**，不再按 `conn_id` 长期挂在管理器上。

DBeaver 的真实做法（`dbeaver-ref`，代码为准）：

| 环节 | 代码 | 事实 |
|---|---|---|
| 编辑器要不要独占连接 | `SQLEditorUtils.isOpenSeparateConnection`（`:89-101`）——`ALWAYS / NEVER / DEFAULT`，`DEFAULT = !forceUseSingleConnection && !driver.isEmbedded()` | **默认独占**；嵌入式驱动（SQLite / H2）才回落共享 |
| 申请上下文 | `SQLEditor.initSeparateConnection` → `instance.openIsolatedContext(monitor, "SQLEditor <名>", defaultContext)`（`:908`） | 编辑器打开即建 |
| 真开连接 | `JDBCExecutionContext.connect`：`this.connection = dataSource.openConnection(monitor, this, purpose)`（`:114`） | **每个上下文一条物理连接**，一对一持有 |
| 关编辑器 | `releaseExecutionContext()` → `new CloseContextJob(...)`（`:673-680`） | 异步关，不阻塞 UI |
| 数据源层 | `dataSourceContainer.release(this)`（`:688`） | 外层引用计数只管"数据源实例还有人用吗" |

所以 DBeaver 是**双层**：外层引用计数（数据源）+ 内层独占上下文（连接）。我们初版只有单层（`conn_id → 引用者集合`），差的就这一层。

我们的落法：

```
EditorSession {                      // 主键 = session id（一个编辑器会话）
    conn_id: ConnId,                 // 归属的数据源
    db: DynDatabase,                 // 独占的物理连接（嵌入式 = 共享，见 K11d）
    tx: Option<Box<dyn Transaction>>,
    state: SessionState,
    opened_at / last_used_at,
    schema: Option<String>,          // 已落上的 search_path / USE
}
SessionState = Idle | Running | InTx | Broken
```

- 注册表落在 `ConnectionManager` 上：`HashMap<SessionId, Session>` + 反查 `HashMap<ConnId, BTreeSet<SessionId>>`（断连 / 关数据源时整组处理）；
- `transactions` 的键跟着从 `ConnId` 改成 `SessionId`；
- **已知代价（显式接受）**：同库两个 tab 不再共享事务，互相看不到对方的未提交变更；连接数 ≈ 打开的编辑器数，因此必须配空闲关闭（关连接、保会话）。

### 2.2 生命周期

| 事件 | 无事务 | 有事务 |
|---|---|---|
| 打开 tab | 惰性：首次执行才建会话、占一条连接（嵌入式 = 共享） | — |
| 执行 | 用会话占着的那条连接，不还池 | 走 `query_in_transaction`，事务就在这条连接上 |
| 关闭 tab | 摘会话 + **异步关连接** | 先弹确认：**提交 / 回滚 / 取消**；确认后再关，不允许静默回滚 |
| 切连接 / 切库 | 会话失效，**结果集保留** | 先提交或回滚，再切 |
| 断线 | 标 `Broken`，结果集保留 | `drop_transaction`（已有，`:863`）+ 结果集保留 |
| 空闲 | 关连接、**保会话**（下次执行重连） | **不自动提交**；超过配置时长只提示 |
| DDL | 不开事务（#3） | 在事务内则随事务 |

**"会话死、数据活"是解耦的第一条。** 事务回滚不影响已取到的行——那些行是副本，不是游标位置的投影。

### 2.3 事务内取数（K4 已落地）

事务对象没有 `execute_paged`（#4）。所以事务内的首屏只能：

```
tx.query( window_sql(sql, 500, 0) )   // 靠 SQL 改写限行，不靠 portal
```

这要求 #9 的 ORDER BY 外提先修好（K3），否则事务内分页顺序不成立。续取同理，事务内走 SQL 窗口，`after_row` 就是窗口的 `OFFSET`。

K4 的落地要点（`sql_service.rs` 事务分支）：

| 事项 | 落法 | 为什么 |
|---|---|---|
| 首屏限行 | 与非事务路径**同一个** `window_segment` | 两条路径看到同一段行，语义不分裂 |
| 续取 | `after_row` 当窗口 OFFSET | 事务里除了重跑没有别的路 |
| 取数事实 | 自己构造 `Applied`：`limit = None`、`truncated = rows >= page`、`exhausted` 只敢报 Unknown/Yes | `None` 会被界面当成"已经取完"，事务结果就再也翻不动；`limit` 报 None 是承认"上限来自我们改写的 SQL"，不夸成驱动能力 |
| 跨页一致性 | 报 `Moving` | read committed 下每次语句都是新快照；是否稳定取决于隔离级别，不能替用户假设 |
| 行锁语句 | `FOR UPDATE / FOR SHARE / FOR NO KEY UPDATE / FOR KEY SHARE` 一律不套窗口 | 包进子查询后各库对"锁哪一层"处理不一（MySQL 5.7 直接报错），宁可原句执行 |
| 错误还原 | 窗口 SQL 的报错按用户原句还原（`unwrap_segment_error`） | 界面不能把 `rds_segment` 这种壳泄漏给用户 |

**事务内不做深翻**：事务里翻到第 10 万行，等于把事务持有的连接锁在一条长查询上。超过闸门只提示"请先在非事务模式取全量"。

### 2.4 会话是取消的边界

取消令牌现在按请求登记（`connection_manager.rs:120-129` 的注释记录了旧实现按 `ConnId` 的两个缺陷）。会话层要补一条：**关 tab / 切连接时，取消该会话名下所有在跑请求**。这是"会话带着生命周期"的实际含义，不只是记账。

---

## 3. 取数

### 3.1 三档与决策树

```
首屏（默认取 500，用户可调；-1 = 全部获取）:
  有服务端限行 → execute_paged(First, page=N)            ← PG portal / 其余 LIMIT 改写
  没有         → 全跑 + 读到 N 就 close，UI 标「客户端截停」

续取（第 m 行起取 500）:
  supports_offset_fetch = true  → window_sql(sql, 500, m)   ← 内置四库
  false                         → 取 m+500 再客户端切前 m 行 ← 插件兜底（DBeaver 同构）

超过深翻闸门（默认 20 页 / 10,000 行）:
  停止翻页 → 提示「转分析引擎」（后台独立连接取全量 → 临时表）
```

三档对应 `LimitImpl`：`ServerSide` / `ClientSideStop` / `None`（上层改写）。**它们不是三选一，是同一流程的三个落点。**

### 3.2 首屏：拔掉游标优先

- 删除 `fetch_exec.rs:383-385` 的 `cursor_session` 优先分支；
- 删除 `fetch_via_cursor` 与 PG 的 `CursorSession` 实现（`postgres_native.rs:1272`、`1697-1783`）；
- PG 能力表 `server_cursor: true → false`（`fetch.rs:162`），`limit: ServerSide` **保留**。

**区分**：`DECLARE … WITH HOLD` 是跨调用存活的会话游标（杀掉）；portal `max_rows` 是单次执行内挂起（保留，它是 PG 首屏唯一的服务端限行手段）。

### 3.3 续取：窗口 SQL 必须外提 ORDER BY

现在（#9）：

```sql
SELECT * FROM (
  SELECT … ORDER BY x
) AS rds_segment LIMIT 500 OFFSET 1000
```

子查询里的 `ORDER BY` 不保证被外层保留——"第 3 页是哪 500 行"在标准层面就是不成立的。改成：

```sql
SELECT * FROM (
  SELECT … FROM … WHERE …            -- 原句剥掉顶层 ORDER BY / LIMIT / OFFSET
) AS rds_segment
ORDER BY x
LIMIT 500 OFFSET 1000
```

`filter.rs:81-112` 的 `rewrite_with_where_order` 已经是这个形状，窗口这条对齐它即可（实现上共用同一套顶层子句解析 `top_level_clauses`：`rds_sql::rewrite_as_window`）。

**原句自带顶层 `LIMIT` 时不要套窗口**（K3 定案，取代本节早前"剥掉原句 LIMIT"的写法）：

- 剥掉用户的 `LIMIT` 等于把"最多 10 行"放大成 500 行——那是**改结果集**，越过"不失真"底线；
- 带 `LIMIT` 的查询本来就**有界**，直接整取代价很小，且顺序天然是用户写的那句；
- 所以 `rewrite_as_window` 见到顶层 `LIMIT` 就返回 `None`，续取落法退成"取 `offset+page` 再客户端切"（`Continuation::Whole` 分支已按此改）。

**外提 ORDER BY 的唯一风险与降级**：外层排序键必须是**输出列**，而用户可能按不在选择列表里的列排序（`SELECT a FROM t ORDER BY b`）——外层会报"列不存在"。这不是用户的错，续取路径检测到"窗口失败 + 外提过 ORDER BY"就回落客户端跳行（原句一字不动），与方言不认 `LIMIT/OFFSET` 时同一条路。

### 3.4 深翻闸门（K7 已落地）

SQL `OFFSET` 只把**传输**降到 O(N)，**服务端仍是 O(N²)**（每页重跑整条、再丢前 m 行；带 `ORDER BY` 时每页还要重排）。所以必须有闸门：

- 已翻页数 ≥ 20（或已取行 ≥ 10,000）→ 停止自动续取，状态栏给一条可点提示；
- 提示文案必须说清代价：「继续翻页会逐页变慢；要全量请转分析引擎」；
- 转分析引擎 = 后台独立连接 + `fetch_all` + 灌 `tmp_q_*` 临时表（`duckdb_service.rs:225-327` 已有），之后排序/筛选/分组全在表上跑。

**落地形态**（`sql_service.rs` 的 `DEEP_FETCH_GATE_ROWS = 10_000`）：判据取**已取行数**（`after_row >= 10_000`）而不是"页数"——首屏行数用户可调，页数会随首屏变化而漂。到闸门返回一条带指路的错误（「改用转分析引擎 或 把首屏设为全部获取」），不悄悄继续翻。**`fetch_all`（首屏 -1）不受约束**：那是一次取到底，不是分页。

状态栏措辞同步改正（K2 之后 `Stable` 已不代表"跨页有快照"）：`Stable → "单次取完 · 无跨页"`，`Moving → "分页读取：跨页不是同一快照"`。

**这不是截断**：分析引擎里是完整一份，不是前 N 行。

### 3.5 不失真口径（含已知失真）

| 维度 | 要求 | 现状 |
|---|---|---|
| 行数 | `Applied.truncated` + `StopReason` 必须露到状态栏 | 数据有，UI 只有 `spill_hint` |
| 顺序 | 排序一律下发 SQL，offset 归零重跑首段 | 分组页仍有本地重排（`lifecycle.rs:808-842`、`events.rs:1322-1340`） |
| 筛选 | 同上，禁止对已取行做本地过滤后假装是全集 | 主网格列级筛选待下线 |
| 类型 | 值按驱动原类型呈现 | **Decimal / Date / Time 退化成 Text（已知失真）** |
| 聚合 | 本地聚合必须标"基于已取 N 行"；全量聚合下发 SQL | 未实现 |
| 跨页 | OFFSET 只取新页，状态栏标注"分页读取，非同一快照" | 已定（§7 #1） |

#### 类型失真发生在哪一步（一处根因，不在分析引擎）

**根因：类型的唯一来源是 Arrow schema，而 Arrow 映射太粗。**

`QueryResult.column_types` 的注释就是答案——**"列类型名称（从 Arrow Schema 提取）"**（`models.rs:46-47`）。驱动只给列名（`columns: Vec<String>`），类型靠 Arrow 的 `DataType` 反推。而 `postgres_native_rows_to_arrow` 只认 7 种：

```rust
BOOL → 1, INT2/INT4 → 2, INT8 → 3, FLOAT4 → 4, FLOAT8 → 5, BYTEA → 6, 其他 → 7(Utf8)
                                          // postgres_native.rs:491-506
```

于是 `NUMERIC`、`DATE`、`TIMESTAMP`、`TIME`、`TIMESTAMPTZ`、`UUID`、`JSON`、数组、`inet`、`interval`、`money` 全落进 `Utf8`；`column_types` 拿到 `"Utf8"`，落表就建 `VARCHAR`，分析引擎再继承成文本。MySQL 同构（`DECIMAL / NEWDECIMAL → Utf8`，`mysql_native.rs:467-468`，注释自认"值保真、类型降级"）。

**注意：落表不背这个锅。** `try_spill` 用的是 `Column` 里的类型名（`entry.rs:830-840`），那些名字本身就已经是 `"Utf8"` 了——它只是老实照做。

后果沿整条链路扩散：

1. **网格**：金额、日期当字符串显示（可接受）；
2. **落表**：临时表列是 `VARCHAR`；
3. **分析引擎**：`SUM`/`AVG` 报错或必须 `CAST`；
4. **写回**：文本按字符串绑回 `numeric`/`timestamp`，依赖隐式转换。

三个附带风险：

- **`NUMERIC` 精度**：字符串本身精确（`PgNumeric` 交出原文），丢的是类型语义——但字典序下 `"9" > "10"`；
- **`TIMESTAMPTZ` 时区**：被格式化成固定 `+00` 后缀（`:400`）。时间点没错，源库不在 UTC 时显示会误导；
- **字符串 `"NULL"`**：`NULL_TEXT = "NULL"`，真实字符串 `"NULL"` 与 NULL 在显示层不可区分。

**修法：让类型元数据不再依赖 Arrow。**

| 改什么 | 怎么做 | 收益 |
|---|---|---|
| **驱动直报类型** | `ColumnMeta { name, db_type }`，`db_type` 取驱动原生名（PG `pg_type.name()` → `"numeric"`；MySQL 列类型名；SQLite 声明类型；DuckDB 逻辑类型） | 类型来源从"Arrow 反推"变成"驱动本来就懂"，比现在更准 |
| **Arrow 降为可选** | `PageRows::Arrow` 保留为加速档（列式、批量、省内存）；没有 batches 的驱动推 `Values` | 删 Arrow 也不丢类型，只是慢一点 |
| **值模型补类型** | `CellValue` 增加 `Decimal(String)` / `Date` / `Time` / `Timestamp` 变体（值仍用字符串存，以免精度丢失） | 类型标记留在值本身，不依赖任何传输格式 |

**同类技术栈的先例**：dbflux 的 `Value` 有 13 个变体，`Decimal(String)` 注释写"stored as string to preserve exact precision"——**值和类型都保住**；而它的 PG 驱动里 `arrow` 一次都没出现（`dbflux_core/src/core/value.rs:13-48`）。它用 Arrow 只在 Parquet 读写（`dbflux_parquet/src/lib.rs:1-11`）和 DuckDB 绑定（`dbflux_driver_duckdb/src/connection.rs:17`）。这是"驱动输出自己的类型化值、Arrow 只出现在真正列式的地方"的现成样板。

这样 Arrow 就从"必需"退成"可选加速"：**它影响效率，不影响可行性**。大结果集能不能处理，取决于「边取边落盘 + 落盘容器 + 类型元数据」，三样都不依赖 Arrow。

（此前本文写过"删 Arrow 等于放弃大结果集""1000 万行存不下也传不回来"，这个说法不成立，已改：1000 万行的约束是**内存**和**取数时长**，解法是边取边落盘，与是否用 Arrow 无关。）

#### K5b 已落地（2026-12-04）

| 层 | 落点 | 形态 |
|---|---|---|
| 驱动 | `Page.column_types`（`driver/src/fetch.rs`） | 与 `columns` 平行同长；空 vec = 这条通道没有类型可说（下游才允许退 Arrow 反推） |
| PG | `execute_paged` + `build_query_result` | `c.type_().name()` → `int8` / `numeric` / `timestamptz` / `bytea`；0 行也能从 `stmt.columns()` 给 |
| MySQL | 同上 | `mysql_native_column_type_name`：去掉 `MYSQL_TYPE_` 前缀 + **字符集 63 判二进制**（`varbinary` / `blob`，不再把 `VARBINARY` 报成 `varchar`）+ 无符号带 `unsigned` |
| SQLite | 同上 | `Column::decl_type()` 声明原话（`DECIMAL(10,2)` / `DATE`）；表达式列如实留空，不编 `TEXT` |
| DuckDB | 主路径仍留空 | 其类型系统就是 Arrow，schema 无损；由下游按 schema 取（与改前一致） |
| 汇总 | `QueryResult::with_batches_and_types`（`shared/models.rs`） | 驱动直报优先；长度不匹配 / 空 → 退回 Arrow 反推（旧行为） |
| 取数 | `fetch_exec.rs::PageBuffer` | 提出首页的 `column_types` 带到整份结果 |

**落表这一侧同步加了翻译层**（`engine/duckdb/temp_table/types.rs`）：驱动原话不能直接拼进 DuckDB 的 `CREATE TABLE`，2026-12-04 真机取证 17 个名字会报错——`money` / `name` / `year` / `set`（`Type … does not exist`）、`jsonb`、`inet`（触发扩展装载）、`mediumint` / `tinytext` / `longtext` / `mediumblob` 等 MySQL 独有宽度名、`bigint unsigned` / `int unsigned`（`syntax error at or near "unsigned"`）、`enum`（缺参数）、`null` 与空串。

翻译口径**只准变宽、不准变窄**：整数族 → `BIGINT`（无符号 → `HUGEINT`，容下 `u64` 上限）、浮点 → `DOUBLE`、文本 → `VARCHAR`、二进制 → `BLOB`、`jsonb` → `JSON`、`year` → `SMALLINT`、认不出的统一 `VARCHAR`（能装下一切、不会建表失败）。

**裸十进制按值定标**：PG 的 `numeric` 连 typmod 都不报、MySQL 的 `decimal` 也只有名字，直接建成不带参数的 `DECIMAL` 就等于让 DuckDB 用默认 `DECIMAL(18,3)`——`12.3456789` 被静默舍成 `12.346`。`spill_rows` 在落表前扫一遍该列文本（行本来就在内存里），按「整数位最多几位 + 小数位最多几位」定 `DECIMAL(p,s)`；总宽超 38 位退 `VARCHAR` 存原文，**绝不截断**。

**验证证据**：四库类型保真矩阵 `type_fidelity_matrix`（本地 SQLite/DuckDB）+ `type_fidelity_remote`（真机 PG 192.168.3.138:5432 / MySQL :3306）共 13 格全绿；`sqlite_column_types` 钉「分页通道 / `query()` 两条路同一口径」；`spill_ddl_accepts_driver_type_names` 钉四库 60 余个名字都能建表；`store::source` 两条钉「`numeric` 落 `DECIMAL(10,7)` 且七位小数不丢」与「50 位整数落文本原样回」。

**还没做的**：`CellValue` 的 `Decimal` / `Date` / `Time` / `Timestamp` 变体（值仍是文本，显示与排序走 `ColumnKind` 词级解析）；DuckDB 侧直报原话类型。两者都不影响"落表类型正确、`SUM` 能算"这条验收。

### 3.6 结果集驻留形态（数据放在哪）

**定义**：一条 SQL 的结果取回来以后，这些单元格在**本机**以什么形态存在。不是缓存、不是持久化，就是"这份数据现在住在哪儿"。

只有两种合法形态，二选一：

| 形态 | 实体 | 适用 | 读法 |
|---|---|---|---|
| **内存档** `RowSource::Memory` | 进程堆里的 `Vec<Vec<CellValue>>` | 小结果（≤ 96 MiB） | 直接索引 |
| **表档** `RowSource::Spill` | 本地 DuckDB 临时表（Query 档，表名**无前缀**） | 大结果 | SQL（`rows_at` 按区间读） |

**单份权威**：同一份结果只存在一处。切档 = 把内存里那份**搬过去并释放**，不是内存一份、表里再一份。否则 100 万行会同时占两份内存，比不落表还糟。

**为什么要分两档**：1,000,000 行 × 107 列 ≈ 3 GB，全放堆里会把进程拖死（对比 DBeaver 1 GB 堆在约 4.3 万行就 OOM）。落表之后，翻页、排序、聚合、导出都从表读，还能直接给分析引擎做后续计算。

**当前缺口（#10）**：`try_spill` 是在 `entry_of` 末尾调的（`entry.rs:827-865`），`spill_if_large` 也是在 `service.execute` 返回**之后**才判（`editor_ports/sql.rs:219-223`）——两处都是**数据已经全部取进内存了才搬**。96 MiB 阈值只在"峰值之后"生效，峰值仍然是全量。修法见 §3.6.1。

#### 3.6.1 惰性切档（2026-12-21 口径修正）

**建表时机 = 第一次需要 evict 的那一刻**，不是"首批"，不是"取数结束"，也不是任何固定时间点。理由只有一条：内存够就不必建表（建表零收益）；内存不够才必须丢，丢了才需要那张表给它回读。所以表只在"丢"这件事发生的那一刻才有存在理由。

| 问题 | 答案 | 依据 |
|---|---|---|
| 首批就要建表吗 | **不要** | 小/中结果永远不建表；首批建表让每一份结果白付一次写入，且首屏从此要等"建表写完" |
| 那什么时候建 | 累计估算字节**第一次超预算**时 | 那一刻才需要 evict，才需要回读 |
| 建完怎么继续 | 把内存里已有的行**一次灌入**表、释放内存，之后每批只灌表 | 单份权威（本节开头） |
| 一直没超预算 | 一辈子不建表，`Rows` 就是全部 | 绝大多数查询走这条 |

**代价（必须认）**：超预算那一刻要把已抓的 N 行搬进表，是一次 O(N) 写入（96 MiB 预算下约几百毫秒）。这是把成本从"每次查询的首屏"挪到"只有大结果的中途"；要缩短就把预算调小（8–16 MiB，N 降到几万行量级），代价是更早建表。

落点三条（**K10a 已落地，2026-12-22**）：

1. `RowSource::append` 的 `Memory` 分支先推页、再按 `Rows::estimated_bytes()` 判预算（口径：`格数 × 32 B` + 文本 / 内联二进制的堆字节，由 `Rows` 就地增量维护），越预算就地 `spill_rows` 并转 `Spill` 档——实现落在 `RowSource::append_with_limit`（生产入口 `append` 用 96 MiB 阈值）。**列类型没补齐时不建表**（`ResultEntry::has_all_column_types() == false`）：按 `VARCHAR` 兜底建表会把 DECIMAL / 时间 / BLOB 永久写成文本，等下一段再判；
2. `RowSource::for_entry` 与 `spill_if_large` **降为收尾兜底，不删**（防漏判）——`for_entry` 也补了同样的「无列 / 类型不齐不建表」拦截；
3. 那一处已记录的卡顿换位：续取切档发生在追加那一句（`store.rs` 的 `Append` 落点）上，是跨过阈值那一刻的一次 O(N) 灌表；首屏「取全部」仍在取数线程落表（`spill_if_large`）。

**K10a 验收（2026-12-22，全绿）**：`result_panel` 新增 5 项——`estimate_counts_cell_struct_and_text_heap`（估算 = 格数×32 + 文本堆；改格 / 追加增量维护、清空归零）、`estimate_counts_inline_blob_bytes_only_when_kept`（内联 BLOB 按内容计，只记长度时堆上 0）、`text_heap_bytes_decide_the_spill_threshold`（同样 10 行，长文本落表、短文本不落——旧口径两条都在阈内）、`append_crossing_the_limit_switches_to_spill`（600 + 100 行跨段切档、Rust 侧不留全量、段边界内容连续）、`append_without_types_keeps_memory_until_types_arrive`（类型不齐不建表，类型到了下一次追加即切）。result_panel lib 597 → **602**；app lib 115 / `editor_gateway` 91 / `k5_large_result_spill` 5 不变全绿。

**没采纳的两条**：

- **首批建表**：让每一份结果（含几十行的小结果）都付建表 + 一次写入，首屏从此依赖"建表写完"，还把引擎可用性变成**全部**结果集的前置条件。2026-12-21 否决。
- **不攒 `CellValue`、改攒驱动原样 Arrow 批**：阈值点可 `create_from_batches` 零拷贝直灌（K5a 已备），能免掉那一下 O(N) 搬运；但要求渲染按窗口从 Arrow 批 decode，`CellValue` 全族路径要改道，属独立一刀，不与本节混做。

**K5a 已落地（2026-12-04）——先把"落表这一跳"修成不失真、不攒行**：

| 层 | 落点 | 口径 |
|---|---|---|
| 建表 + 灌数 | `DuckDbService::create_temp_table_from_batches_typed(conn, batches, columns, types, owner)`（`duckdb_service.rs`） | 列名 / 列类型取驱动直报（`types` 走 `duckdb_decl` 翻译）；`types` 为空或长度对不上批的列数 → **整份**退回 Arrow 推断，不逐列猜；灌数走 `Appender::append_record_batch`，不经 JSON、不经 `Vec<Vec<CellValue>>` |
| 结果集原语 | `ResultSpill::create_from_batches(columns, types, batches, owner)`（`analysis/result_set.rs`） | 建表即登记为 `TempTableSource::Query`（owner = `process`，表名**无前缀**）；回收仍走 `drop_table` / TTL / 按来源清理 |
| 验收 | `crates/engine/tests/spill_from_arrow_batches.rs`（3 项） | Arrow 侧 `Utf8` + 驱动说 `numeric(10,2)`/`bytea` → 表里就是 `DECIMAL(10,2)`/`BLOB`；列名换成驱动报的名字；类型清单长度不对 → 整份退 Arrow；落表登记进清理面 |

**K5 本体已落地（2026-12-04）——阈值判定前移 + 回执能说"数据在表里"**：

| 层 | 落点 | 口径 |
|---|---|---|
| 阈值判定 | `app/editor_ports/sql.rs::spill_if_large(executed, owner, limit)` | 在 `service.execute` 返回、**物化之前**判：按 Arrow 载荷 `get_array_memory_size()` 求和，过 `RESULT_SPILL_THRESHOLD_BYTES`（96 MiB）即落表；只对列式载荷判，行式载荷不搬 |
| 落表 | `ResultSpill::create_from_batches`（K5a 已备）+ `spill_if_large` 清空 `payload` | 数据从驱动批直灌 DuckDB（Appender），**不物化成行矩阵**；落表后内存里不再留同一份 |
| 回执契约 | `ExecMeta.spill: Option<SpillRef>`（表名 + 真实行数）、`TableData.reported_rows`（`row_count()` 优先读它） | 回执行是空的但行数必须照报——状态栏不能把 142 万行显示成 0 行 |
| 认领 | `entry_of` 见到 `meta.spill` → `ResultEntry::adopt_spill` → `RowSource::spilled`（`ResultSpill::adopt`） | 面板不再自建内存源、不再搬一遍；丢弃时照旧 `drop_table` |
| 边界 | `owner` 为空（导出重查、退化端口）**不落表** | 没有主人就没有人清场，宁可不落 |
| 验收 | `crates/app/tests/k5_large_result_spill.rs`（4 项） | 过阈值 → 载荷清空且行数照报；无主人不落；阈值内零变化；`entry_of` 认领成 Spill 源 |

**还没做的**：① 边取边写——**已落地（K10a，2026-12-22）**：续取不再"取完这一页之后才可能落表"，累计估算越过阈值的那一次追加当场把整份灌表并转档（转档后的追加直灌表，不再经过内存）；② 导出重查（`refetch_full`）的**文本三档**（JSON / INSERT / SQL Updates / WHERE）仍是整份读回内存再编码——CSV 与 Parquet / XLSX 已改由 DuckDB `COPY` 写盘（见下）。

**② 的进展（K5-②，2026-12-05）**：导出不再自研编码器，**复用 DuckDB `COPY`**。

| 档 | 写法 | 内存 |
|---|---|---|
| CSV | `COPY (SELECT * FROM <表>) TO '…' (FORMAT csv, HEADER true)` | 边扫边写，与行数无关 |
| Parquet / XLSX | 同上（原路径不变） | 同上 |
| 落表档（spill） | `export_existing_table_via_duckdb` 直接 COPY 现成表 | **零搬运**（不再读回 Rust 堆） |
| 内存档（小结果） | `export_rows_via_duckdb_batched` 按批喂临时表再 COPY | 只与批大小有关 |

配套：`refetch_full` 的取数主人由空串改为文档 id——**超阈值的结果在取数时就落本地表**，导出直接 COPY，百万行不经过 Rust 堆；口径不变由 `csv_export_keeps_null_blank_string_and_literal_null` 钉住（真 NULL 空字段 / 空串 `""` / 字面 `NULL` 原样 / RFC 4180 转义，与旧编码器逐字节一致）。

**与"解耦"的区别**：解耦说的是"结果集不持有连接和会话"；驻留形态说的是"数据放在哪儿"。两件事，都在 §3，但不要混。

其它约束：

- 结果集只持有 `source` + 列 + 键 + 来源描述（conn_id / sql / 取数时刻），不持有 `EditorSession`；
- 每文档最多 **20 份**结果集（`RESULT_SET_SOFT_LIMIT`，对齐 DBeaver）；这是**提醒阈值**，到点只弹一次警告，**一份都不删**（2026-12-22 S7 起；此前的 5 份 + LRU 硬淘汰已删除）。

### 3.7 分析桥接（结果集 → `rds_tmp`）

**定义**：把一份**已经在结果集里**的数据写进分析引擎的 `rds_tmp`，供后续 SQL（聚合 / 联邦 / 二次分析）使用。这一跳与"驱动 → 结果集"（取数）是两条不同的路，别混：取数是从源库上行，桥接是从结果集下行。

**现状三条（按代码核对）**：

| # | 事实 | 位置 | 问题 |
|---|---|---|---|
| 1 | `request_for` 取 `entry.materialized_rows()`，即"已抓到的行" | `result_panel/src/analysis.rs` | 「全量」名不副实：`has_more` 为真时也只搬已抓部分 |
| 2 | `run_analysis` 既不检查 `has_more`，也不先续取到底 | `app/src/editor_result_actions.rs:1154` | 用户以为在分析全量，实际在分析前 500 行 |
| 3 | `materialize_cells` 只看 `CellValue` 六态推 Arrow 列类型 | `engine/src/analysis/result_set.rs` | `numeric` / `date` / `timestamptz` 建成 `VARCHAR`，`sum()` / 比较语义与源库不一致，且会固化进再从该表导出的文件 |

**失真根因只有一处，不在分析引擎**：类型事实其实没丢——驱动直报的原话类型名存在 `ResultEntry.column_types`（`ColumnType{name, kind}`，`fetch.rs:318` 注明 Arrow 中间态塌 `Utf8` 不可当类型事实）。网格只用它做显示；排序 / 筛选 / 分组下发源库 SQL，不用它；**导出用它**（`editor_result_io.rs::cast_target`，`COPY` 前 `CAST`，放不下退 `VARCHAR`，不静默舍入）。**只有桥接不用它**——`materialize_cells` 没拿到 `column_types`，于是按值反推。修法与导出同构：把 `column_types` 传下去，按声明类型建表。

**还有一趟白搬（分析档）—— 已修（K10c，2026-12-22）**：加速 / 联邦查询在 DuckDB 里算完，结果曾经**又被搬回 Rust**（`QueryOutcome` 带 rows）再显示；用户对这份结果再点分析，`run_analysis` 又 `materialized_rows()` 桥接一遍——同一份数据在 DuckDB → Rust → DuckDB 走了两趟。K10c 的做法是分析档每次执行都 `CREATE TABLE memory.rds_tmp."<名>" AS <用户的 SELECT>`（`AnalysisSession::run_into_temp_table`），回执只带表名 / 列 / 行数（`spill: Some(SpillRef)`），结果集 `adopt` 表名。

> **K10d（2026-12-23）取代 K10c 的"每次落表"**：查询产物**默认不落表**。理由有两条——① 用户口径是"查询产物不落表，只有用户手动才落表"，执行器不该替用户决定在 `rds_tmp` 里留一堆匿名表；② 产物落表就无法续取（表是一次性快照，源查询的口径已丢）。现在分析档与源库档取数口径一致：套 `LIMIT/OFFSET` 窗口重跑（`window_sql`），没有顶层 `ORDER BY` 时先补一个全列稳定序（`ORDER BY ALL`）保证跨页不重不漏，回执走普通结果集；`QueryOutcome.spill` 在分析档恒为 `None`。`rds_tmp` 只在用户主动落表时写入。

**与 §3.6「驻留形态」的关系**：§3.6 说的是"数据住哪儿"，本节说的是"数据要不要搬家"。桥接之所以存在，唯一原因是**结果集主存储不在引擎里**（`Memory` 是默认档）；§3.6.1 的惰性切档把大结果天然落到表上之后，桥接退化成"表 → 表"的一次 `CREATE TABLE AS`，不再是"行 → 表"的搬运。

**已拍板口径**：

1. `rds_tmp` 的「全量」= **源库那条 SQL 的全部行**，不是"结果集已抓到的行"；单开一条任务化路线（任务窗口：id / 阶段 / 进度 / 可取消），不阻塞编辑器会话；失败时那份已抓结果原地不动。
2. 只有**源库档**需要任务化（它是分页的）；分析档的分页是窗口重跑（K10d），也不落表。
3. 结果集标题栏只留 **源库 / 分析** 两档（加速、联邦、本地二次分析都归「分析」）；`ExecChannel` 三档不动，另加 `origin() -> Source | Analysis` 投影。
4. 导出与桥接共用同一套"驱动类型 → DuckDB 声明类型"翻译（`cast_target` / `duckdb_decl`），不另写一套。
5. **「取全部」在分析档只做确认、不设上限**（2026-12-23 用户拍板）：点「取全部」先弹确认
   （与 DBeaver `CONFIRM_RS_FETCH_ALL` 同口径），确认后按原句整取——不套窗口、不套
   `FetchAllBudget` 的双闸门；行数是 DuckDB 自己算的，上限没有意义，截断反而是假话。
   源库档的 100 万行 ∧ 256 MiB 双闸门只管源库档（那一路行要过网络进 Rust）。

---

## 4. 写回

### 4.1 现状问题（P0）

`changes.rs` 生成的是**可直接执行的文本**：

```sql
UPDATE fruit SET price = 1.8 WHERE id = 2;
```

三个硬伤：字面量拼接（注入 / 编码 / `NULL` 丢失）、无单行保证（`id` 不唯一就改多行）、无原子性（第 3 条失败，前 2 条已生效）。

### 4.2 契约

| 项 | 规定 |
|---|---|
| 绑定 | 值走参数绑定（`$1`/`?`），**禁止字面量**；`bytes` 走二进制参数 |
| 单行身份 | WHERE 必须来自 `key_columns`（#13）；**没有主键/唯一键 → 该结果集只读**，不给写入口 |
| 影响行数 | 每条执行后校验 `affected_rows == 1`；`0` = 行已消失，`>1` = 键不唯一 → **整批回滚** |
| 原子性 | 整批包一个事务（驱动 `begin_transaction`）；任一失败全部回滚，不做"部分成功" |
| 冲突 | 默认乐观：`WHERE k = ? AND <旧值> IS NOT DISTINCT FROM ?`；`affected == 0` 报"该行已被他人修改" |
| 归属 | 会话已开事务 → 写回并入该事务（随用户一起提交）；否则独立短事务，立即提交 |
| 写后 | 受影响行**回读刷新**（不做全量重查）；刷新失败则把结果集标为"已过期" |

### 4.3 流程

```
1. 收集脏单元格 → 按行分组
2. 取该行 key_columns 的原值 → 组 WHERE
3. 组参数化语句（UPDATE / INSERT / DELETE）
4. begin / 复用会话事务
5. 逐条执行 + 校验 affected
6. 全成功 → commit；任一异常 → rollback + 报第几条、哪一行
7. 回读受影响行 → 更新 ResultEntry
```

### 4.4 明确不做的形态

- 无键结果集写回（只读）；
- 多表 JOIN 结果集写回（除非明确能定位单表 + 单行）；
- 聚合/分组结果集写回；
- `affected_rows` 拿不到（`None`）时"假装成功"。

---

## 5. 分刀计划（一刀一 commit，可独立回滚）

| 刀 | 内容 | 主要文件 | 验收 |
|---|---|---|---|
| **K1** ✅ | 会话对象落地：`engine/session.rs` 注册表（连接按 id 唯一、记引用者），`ConnectionManager` 持有并提供 `acquire_session` / `release_session` / `session_owners` / `forget_session`；tab 打开即 `acquire`、关闭即 `release`；关 tab 前若"是最后一个使用者 + 连接上欠着未提交事务"弹三态（提交 / 回滚 / 取消）。`engine::session::blocking` 是 GPUI 主线程到 tokio 的同步桥（不改别人的 `EditorGateway`）。**验证**：engine lib 427、workbench 38 套件（主套件 317）全绿 | `engine/src/session.rs`、`connection_manager.rs`、`workbench/src/view/lifecycle.rs` | 事务语义不由会话承担（两 tab 同连接共享事务）；弹确认判据只看"最后使用者 + 有事务"。**2026-12-21 口径变更**：键将由 `conn_id` 改为 session、连接改为会话独占（见 K11）；本刀的判定逻辑与单测保留，只换主键 |
| **K2** ✅ | 拔游标：删 `cursor_session` 优先 + `fetch_via_cursor` + PG 实现；能力表 `server_cursor=false` | `fetch_exec.rs:383`、`postgres_native.rs`、`fetch.rs:162` | PG 首屏 `scanned≈500`，耗时与 200 行档同量级 |
| **K3** ✅ | 窗口 SQL：顶层 ORDER BY 提到**外层**（与 LIMIT 同一句），不留在会被优化的内层；**原句自带顶层 LIMIT 时拒绝套窗口**（整取 + 客户端切行）；外提后列名不解析（`ORDER BY` 引用非输出列）→ 回落客户端跳行。拼装下沉到 `rds_sql::rewrite_as_window` | `sql_service.rs` `window_segment`、`rds-sql/src/filter.rs` | 单测：内层 `SELECT` 里没有 ORDER BY；用户 `LIMIT 10` 不被窗口放大 |
| **K4** ✅ | 事务内取数走窗口 SQL：`tx.query(window_sql(...))`，`after_row` 作 OFFSET，自造 `Applied` 让界面知道还能不能翻；行锁语句不套窗口 | `sql_service.rs` 事务分支 | 事务内首屏 500 行、可续页、顺序正确 |
| **K5a** ✅ | Arrow 批直接落表（不攒行、不失真）：`create_temp_table_from_batches_typed` 按驱动直报建表 + `ResultSpill::create_from_batches` | `duckdb_service.rs`、`analysis/result_set.rs`、`engine/tests/spill_from_arrow_batches.rs` | `numeric(10,2)`/`bytea` 落成 `DECIMAL(10,2)`/`BLOB`；类型清单长度不符整份退 Arrow；落表登记进 Query 档（无前缀）清理面 |
| **K5** ✅ | 大结果落表：阈值前移（`spill_if_large` 在物化之前判 Arrow 字节）+ 回执增 `ExecMeta.spill` / `TableData.reported_rows`，面板认领成 Spill 源不再搬一遍 | `editor_ports/sql.rs`、`editor/model/result.rs`、`editor_result.rs`、`entry.rs`、`engine/analysis/result_set.rs` | 过阈值 → 载荷清空 + 行数照报；无主人不落；`k5_large_result_spill` 4 项全绿 |
| **K5b** ✅ | 类型元数据改为驱动直报：`Page.column_types` → `QueryResult.column_types`，不再从 Arrow 反推；落表 DDL 加"驱动原话 → DuckDB"翻译层，裸十进制按值定标 | `driver/src/fetch.rs`、四库 `execute_paged`/`query`、`shared/models.rs`、`engine/duckdb/temp_table/types.rs`、`result_panel/store/source.rs` | 四库真机类型矩阵全绿；`SELECT SUM(金额)` 在落表后直接可算；50 位整数落文本不截断 |
| **K5d** 🔶 | 导出参数弹窗（不自研编码器，参数全量开放给 DuckDB `COPY`）。**K5d-1 ✅（2026-12-05）**：`ExportDialog` 为 CSV / Parquet / JSON / XLSX 各留一份草稿（切页签只换"看哪一份"，已改值不丢、互不污染）+ 依赖禁用判定（`compression_level` 只跟 zstd、首/尾缀要求无表头、分区路径要先给分区列…）+ 两级校验（`validate` 查路径/扩展名，`validate_options` 只查参数——弹窗确认那一刻还没选路径）+ `preview()` 与真实 `copy_fragment()` 同序（通用组在前、格式组在后）。**K5d-2 ✅（2026-12-05）**：`ExportDialogView`（GPUI）——文本参数走 `InputState` + `InputEvent::Change` 实时回写草稿，底部逐字显示将执行的 `COPY`；确认 = `collect_all` 兜底收值 → `validate_options` → `settings()` → 回调；`ResultRequest::Export` 的 CSV 分支改为先弹窗，确认后仍走 `export_result`（保存对话框与写盘不挪）。**K5d-2b ✅（2026-12-05）**：四档页签（CSV / Parquet / JSON / XLSX）——切页只换"渲染哪一组"，四档输入框开窗时一次建好、草稿各存一份；Parquet 开放压缩 7 档、行组字节、V1/V2、布隆过滤器开关（更多里放压缩级别与误判率），JSON 开放数组/NDJSON、压缩三档、日期与时间戳格式，XLSX 只开放表头；`ResultRequest::Export` 对 `DIALOG_FORMATS` 四档统一开窗。**K5d-3 ✅（2026-12-05）**：目录形态（分区 / 多文件）——workbench 新增 `ExportDirPort` / `ExportDirSlot`（注入 `rfd::pick_folder`），宿主 `EditorResultHost::export_target_path` 按 `writes_multiple_files()` 分叉：目录形态弹文件夹框并把路径补成 `/` 结尾（DuckDB 靠末尾分隔符认目录，不补会把目录名写成同名文件），单文件仍走 `ExportPathPort`；弹窗「更多参数」新增输出形态组（分区列 = 结果集表头按钮、每线程一文件、每文件上限、命名模式、分区路径、分区列落盘、已存在文件四档、写前排序），结果集表头经 `open(format, columns, …)` 传进弹窗当分区列候选。**K5d-3d ✅（2026-12-05）**：Parquet 长尾六参补齐 UI——行组行数、每文件行组数、数据页大小、字典上限（0 = 关字典编码）、列 `field_id`、脚注键值（后两个是表达式级参数，原样拼进选项表）+ INT96 时间戳开关 + `isAdjustedToUTC` 三档（AUTO 写回 `None` = 不传参）。**K5d-3e ✅（2026-12-05）**：通用长尾三参——`PRESERVE_ORDER` / `USE_TMP_FILE` 做成三态（跟随配置 / 是 / 否，`None` 与 `Some(false)` 语义不同）、`FILE_EXTENSION` 文本，并补「行组大小只在保留顺序 = 否时生效」的联动提示。**待做**：XLSX 版式细化（列宽/样式/多 sheet）按用户决定暂缓；弹窗仍只有编译 + 规则层单测，无真机点击验证（headless 点不到 dialog 层） | `result_panel/src/export/dialog.rs`、`app/src/export_dialog_view.rs`、`app/src/editor_result_actions.rs`、`app/src/editor_result_io.rs`、`workbench/src/editor_seam.rs` | `export::dialog` 11 项全绿；`cargo check -p rds-app --lib` 干净；`workbench ui_contract` 9 项全绿；弹窗预览与 `copy_fragment()` 逐字一致 |
| **K6** ✅ | 下线本地重排：分组页/主网格排序筛选全部改下发 SQL + offset 归零。**K6a ✅（2026-12-04）**：`ResultRequest::SortColumn` + `rewrite_with_order` + 主网格 `set_sort_down_hook` 接线（列头菜单「按此列升/降序」→ `SELECT * FROM (<原句>) AS rds_sorted ORDER BY 列 [DESC]`、`Replace`、`FetchDirective::default()`、语句摊到「执行SQL」）。**K6b-1 ✅（2026-12-05）**：列头**点击**（组件 `perform_sort` + 自绘排序图标）与「取消排序」全部改走 `request_sort`——点击 = 下发源库，第三次点击 / 菜单 = `SortReset` 用 `ResultEntry.origin_sql` 重跑；`apply_sort` 只剩只读输出档与白盒夹具在用。**K6b-2 ✅（2026-12-05）**：列级「按值筛选」下发 `SELECT * FROM (<原句>) AS rds_filtered WHERE CAST(列 AS 文本) LIKE '%值%' ESCAPE '!'`（`rewrite_with_column_filter`，`Replace` + offset 归零；MySQL 用 `CHAR`；值空 = 回原句）；主网格首次接上 `set_column_filter_hook`。**保留本地（对齐 DBeaver）**：关键词快速过滤框 `delegate.filter` 即时本地过滤、查找栏 `find_filter`（Show matching）。**K6b-3 ✅（2026-12-05）**：分组页排序下发——`ResultRequest::SortGrouping` 与主网格 `SortColumn` 分家（分组结果不进槽位，`entry.sql` 是上一份主结果，拿它排会排错对象），`PanelFacts.group_sql` 从 `panel.group_query()` 取当前分组语句，`rewrite_with_order` 后落 `Placement::Grouping`、`show_sql: false`（与分组本身同口径）、offset 归零；分组网格注入 `set_sort_down_hook`。验证：`editor_sort_pushdown` 10 项、`editor_column_filter_pushdown` 5 项、`rds-result-panel` 570 项全绿。**遗留**：`editor_result_view` 套件暂不可运行——同工作树他人的历史面板 WIP（`crates/editor/ui/src/history/render.rs` 缺 `Icon` 导入）导致 `rds-editor-ui` 编不过，非本刀引入，待其落定后补跑 | `grid/*`、`ports.rs`、`editor_result_view.rs`、`editor_result_exec.rs`、`rds-sql/src/filter.rs`、`store/entry.rs` | 分组页排序后行数与源库一致；无"本地排序"残留调用 |
| **K7** ✅ | 深翻闸门（`after_row ≥ 10,000` 即停并指路）+ 状态栏口径改正（`Stable` 不再谎称跨页稳定） | `sql_service.rs`、`app/src/editor_result_view.rs` | 翻到第 21 页停并给提示；状态栏显示已取/是否还有更多 |
| **K8** ✅ | 写回：整批事务（`run_atomic`：begin → 整段执行 → commit，失败 rollback）与 affected 校验（`per_line` + 影响 0 行 → 冲突）**原本已有**；**乐观锁** ✅——UPDATE 的 WHERE 在键条件后接每一格的旧值（真 NULL 写 `IS NULL`，因为 `= NULL` 永不成立）。两人同改一格时，后写的那条影响 0 行、面板标冲突，不静默覆盖。**参数绑定** ✅（对齐 DBeaver 的 `prepareStatement` + `bindStatement`，旧路径「把值拼进 SQL 文本」有三处真实失真：字符串 `"true"` 被猜成布尔、字符串 `"123"` 与数字混淆、MySQL 的 `\` 被当转义符吞字符）。**K8a-1 驱动层** ✅：`Transaction::query_with_params`、`PlaceholderStyle{Question,Numbered}`、`Database::placeholder_style` / `query_with_params`；`driver/src/placeholder.rs::bind_positional` 把 `?` 翻成 PG 的 `$n`；PG 侧 `pg_param_boxes_typed` / `pg_null_box` / `execute_writing_prepared`。**K8a-2 引擎/管理器/网关** ✅（`6f890fd0`）：`SqlExecuteOptions.params`、`ConnectionManager::query_in_transaction_with_params`、`query_in_transaction_bounded(manager, tx_key, sql, params, timeout_ms)` 内部分流、`SqlService::execute_in_transaction_with_params`（无事务直接拒）、`SqlGateway::execute_bound` 默认拒绝 + `WorkbenchSqlGateway` 实现；带参数语句不走取数通道（`if is_dql && params.is_empty()`）。**K8b-1 生成侧出模板** ✅（`faa68520`）：`cell::BoundStatement{sql, params: Vec<CellValue>}`（定义在 cell——结果面板与执行契约唯一的共同依赖，`editor_model::contract::exec` re-export）；`result_panel::changes` 新增 `BindColumns` / `CastStyle`——值一律 `CellValue::Text`/`Null` 不再按文本猜类型，只有 PG 需占位符带 cast（实测文本参数绑 int4/numeric/date/timestamp 被服务端拒）写 `?::text::<声明类型>`（类型名取 `ResultEntry.column_types` 的驱动原话，不像类型名退回裸 `?`），MySQL/SQLite/DuckDB 实测可直接绑文本；三个生成器新增 `statements` 产出，`sql` 字段语义收窄为「人读文本」（历史/回显/日志仍用，执行不得再用）；`CommitUpdates`/`CommitInserts`/`CommitDeletes`/`CommitDraft`/`PanelFacts` 的 `Eq` 去掉（`CellValue::Float(f64)` 无全序），`PartialEq` 保留。**K8b-2 执行侧真绑定** ✅（`3b48ace1`）：`ExecRequest.bound: Vec<BoundStatement>`（私有 + `with_bound`/`bound()`）；`Plan::Commit(run, in_flight, statements)` 沿 `EditorAdapter::run_commit` → `run_on_flagged` → `ExecRequest` → `ConnectionExecutor::run_atomic(..., bound)` → `SqlGateway::execute_bound` 透传；`execute_bound` 参数类型 `Vec<Value>` 换成 `Vec<CellValue>`（`Value` 过不了 `editor_model` 这层，宿主 `editor_ports/sql.rs::cell_to_value` 在入口换成引擎值）；`run_atomic` 空 bound 走原 `query_in_schema`（非写回请求一字不变）、非空走新 `run_bound`——**逐条执行不拼段**（`?` 按条计数，拼起来参数串位；驱动只保证单条 `query_with_params` 语义），影响行数求和、表取最后一条、audit/spill 置空，批的原子性由外层 begin/commit/rollback 提供。**事实记录**：驱动没有「可取消的带参数查询」，该分支的中断退化为到点放弃等待（与 `run_plain` 参数分支同口径）。**K8b-4 真机端到端** ✅（`crates/app/tests/k8b_writeback_real.rs`）：生成侧（真类型名 + `?::text::<类型>`）→ `WorkbenchSqlGateway::begin/execute_bound/commit` → 引擎 → 驱动 → 源库，三处旧失真在 **PG 与 MySQL 真机同时消失**（`v_true` 存 `"true"` 文本、`v_num` 存 `"0123"` 前导零一位不丢、`v_bs` 存 `a\b` 反斜杠原样，`char_length` 与 `substr` 双判据）。**这一刀抓出一个真实断裂**：`bind_positional`（K8a-1）此前只被 `driver/tests/tx_param_binding.rs` 自己调用，**生产链路没人调**——PG 收到 `?::text::varchar` 直接报 `语法错误 在 "::" 或附近`。修法按原设计口径落在引擎那一层：`ActiveTransaction` 增 `style: PlaceholderStyle`（`begin_transaction_on` 时从 `Database::placeholder_style()` 取，事务里只剩 `Box<dyn Transaction>` 拿不到方言位），`query_in_transaction_with_params` 执行前 `bind_positional(sql, style)` 翻一次（PG → `$1/$2…`，其余原样）。修后两库真机全绿：`✅ mysql_native：写回读回 = ["true", "0123", "a\\b"]`、`✅ postgres_native：写回读回 = [...]` **K8b-3 测试欠账清零**：`editor_adapter` 真库用例 `a_document_bound_to_a_real_duckdb_connection_gets_a_real_table_back` 曾长期红着——K11b-1 会话独占之后该用例没登记编辑器会话，报 `[CONN_NO_ACTIVE]`（已用 stash 回退到 K8b-2 之前复跑确认与本刀无关）；**已修**：用例在 `open_document` 后按生产口径补 `get_connection_manager().open_session(&conn_id, opened.id.as_str())`（生产由 `workbench/src/view/lifecycle.rs` 在开 tab 时做同一步），target 现 29 passed / 0 failed | `cell/src/lib.rs`、`driver/src/placeholder.rs`、`result_panel/src/changes.rs`、`app/src/{editor_result_exec.rs,editor_adapter.rs,editor_gateway.rs,editor_ports/sql.rs}`、`editor/model/src/contract/exec.rs`、`editor/services/src/sql/executor.rs`、`engine/src/connection_manager.rs`、`app/tests/k8b_writeback_real.rs` | 键不唯一 → 拒绝；无键结果集无写入口；旧值守卫不成立 → 影响 0 行；`result_panel` 608（+3 绑定口径用例：值不进模板、PG cast 按列类型、INSERT/DELETE 同样走绑定）；`editor_services` 全 target 绿（`sql_executor` 20，含「一批逐条执行」「中途失败整批回滚」）；`app --lib` 120、`editor_gateway` 91、`editor_result_edit` 17、`editor_adapter` 29 passed；`engine --lib` 546；**真机**`k8b_writeback_real` 两库各 1 passed（三类失真全消）。**K8c 事务内取消** ✅（2026-12-22，`b1bc9b0f`）：事务分支此前只有墙钟超时、**没有任何取消口**——`cancel_query` 打的是令牌表，而事务内语句没登记令牌，界面上按「停止」对正在跑的写回语句毫无作用（`run_plain` 有、事务没有）。改法：`TransactionBounded` 增 `Cancelled`，`query_in_transaction_bounded` 增 `cancel: Option<CancellationToken>` 并把「timeout 包一层」换成 `tokio::select!` 三路竞争（执行 future / 超时 / 令牌；未给令牌或超时用 `pending` 占位，空参数路径仍一字不差走 `query_in_transaction`）；`execute` 事务分支在调用前按 `run_plain` 同一套键（`{conn}#{seq}`，`new_request_id` + `create_cancel_token`）登记令牌、结束即摘；`Cancelled` 的止损与 `TimedOut` 同一条（弃事务对象 → 断连 → 按原配置重连，服务端随连接断开中止语句），文案走 `CANCELLED_BY_CLIENT_REASON`。**同刀修一处文案自相矛盾**：引擎已把事务随连接丢弃后，`run_atomic` 再 rollback 只会拿到 `NotStarted`，此前会拼成「事务已回滚，未写入」+「回滚也失败：没有活动事务」两句并存，现在 `NotStarted` 不再当回滚失败报。验收：新增真机 `crates/app/tests/k8c_tx_cancel.rs`——PG `select pg_sleep(10)` / MySQL `select sleep(10)` 在事务内跑，700ms 后按停止，两库均 **721ms** 交出回执（语句是 10s，证明是停住不是等完），错误含「已放弃等待」且不含「回滚也失败」；`engine --lib` 546、`editor-services` 全 target、`app --lib` 120、`editor_gateway` 91、`editor_result_edit` 17、`editor_adapter` 29、`k8b_writeback_real` 1 全绿 |
| **K9** ✅ | 写回后回读刷新。**K9a ✅（2026-12-05）**：新请求 `ResultRequest::RefreshAfterCommit`——写回回执 `ok && marked` 时执行泵向该文档宿主发一次，规划路径与「取消排序」同一条：拿 `origin_sql`（不是 `entry.sql`，后者可能已包排序/筛选层）重跑、`Replace` 原位替换、offset 归零（写回可能改行位置）、`show_sql: false` + 提示「写回成功，已重新读取结果」。没留原句 → 如实拒绝并让用户手动重跑。**K9b ✅（2026-12-22）**：重读本身失败时不拿失败条目覆盖结果槽——`ResultStore::push` 的 `Replace` 分支对失败条目没有 `Append` 那样的保护，覆盖会把刚写成功的成果连同变更集一起清掉；改为 `CellChangeStatus` 加 `Stale`（+ `ChangeSet::committed_count` / `mark_committed_stale` / `stales`），`EditorResultStore::record` 在 `Replace` + 错误且该槽仍有 `Committed` 时**早退**：结果与叠加层原样保留、那些格转 `Stale`、返回新回执 `Recorded::RefreshStale{stale}`，泵按失败推一条「写回已成功，但重读结果失败（原因）：已提交的 N 格值可能已过期，请手动重跑确认」。判据用「仍有 Committed」而不是另记刷新标记——生产代码里 `clear_committed` 无调用点，`Committed` 一直留到结果被成功重读替换，这个存量恰好等价于「刚写过、正在等一次成功重读」。**K9b 视觉**：`ResultSyncInput.stale` → `LightGrid::is_stale` → 第三种底色（产品 token `result.cell.stale.background`，回退 `info` 16%），与脏格 / 冲突三色分开 | `editor_exec_pump.rs`、`editor_result_exec.rs`、`editor_result_store.rs`、`result_panel/src/{changes.rs,grid,panel}`、`workbench_shell/src/product_tokens.rs`、`ports.rs` | `editor_commit_refresh` 3 项 + `editor_result_edit` 17 项 + `editor_exec_pump` 14 项 + `result_panel` 605 项 + `workbench_shell` 16 项全绿；K9b 另加两条（失败重读保住结果并转 stale / 无 Committed 时仍按失败落槽）+ 投影断言（`input.stale == [(0,1)]`、dirty / conflict 皆空） |
| **K10** ✅ | 结果集驻留收口（§3.6.1 + §3.7）。**K10a 惰性切档** ✅（2026-12-22）：`RowSource::append` 的 `Memory` 分支先推页、再按 `Rows::estimated_bytes()`（`格数 × 32 B` + 文本 / 内联二进制的堆字节，`Rows` 就地增量维护）判预算，越预算就地 `spill_rows` 转 `Spill`（实现 `append_with_limit`，生产阈值 96 MiB）；列类型没补齐**不建表**（`ResultEntry::has_all_column_types`）。`for_entry` / `spill_if_large` 降为收尾兜底。验收（`result_panel` +5）：未超预算永不建表（全程 `RowSource::Memory`）、跨段切档逐格一致且 Rust 侧不留全量、改格 / 追加的估算增量正确、短文本不落长文本落、类型不齐时不动。**K10b 桥接保真** ✅：`AnalysisRequest` 增 `column_types`（`request_for` 从 `ResultEntry.column_types` 取驱动原话名），`materialize_cells(columns, declared, rows, owner)` 按声明类型建表——判据单点在新 `engine::duckdb::temp_table::types::text_column_decl`（带参 DECIMAL 查位数放得下、裸 `numeric` 按值探 `(p,s)`、DATE/TIME/TIMESTAMP 逐值 ISO 校验；不过就留空串退 Arrow `VARCHAR`，值原文照存、不静默舍入）；数值/布尔列不给声明（Arrow 已是真类型，声明与写入错位会在 Appender 炸）。ISO 三条判据同刀从 `app::editor_result_io` 私有副本收敛进 `types`（桥接与导出同一套）。验收：`numeric(10,2)` 桥接后 `sum` 出 `12.84`、`date` 列 `max` 出真日期；`numeric(3,2)` 收 `12.34` → 列类型 VARCHAR 且值一位不丢。**真机实证（2026-12-22）**：PG 报 `["numeric","date","timestamptz"]`、值文本 `12.34` / `2026-12-22` / `2026-12-22 02:00:00+00` → 桥接表 `DECIMAL(4,2)` / `DATE` / `TIMESTAMP WITH TIME ZONE`、`sum(amount)=12.34`；MySQL 报 `["decimal","date","datetime"]`、值 `12.34` / `2026-12-22` / `2026-12-22 10:00:00` → `DECIMAL(4,2)` / `DATE` / `TIMESTAMP`、`sum=12.34`（两库 `typeof()` 实测）。**K10c 分析档零搬运** ✅（2026-12-22）：分析通道的 SQL 走 `engine::analysis::result_set::create_from_sql` → `AnalysisSession::run_into_temp_table`——在本会话上 `CREATE TABLE memory.rds_tmp."<名>" AS <用户的 SELECT>`，再 `SELECT count(*)` + `DESCRIBE` 取行数与列/类型，**行不出库**；回执 `QueryOutcome { table: 空载荷 + reported_rows, spill: Some(SpillRef{table, rows}) }`，宿主按既有 `meta.spill → adopt_spill` 认领（与 K5 落表档同一消费路径）。三条语句都走 `AnalysisSession::run`：写闸门 / 写车道 / 超时看门狗 / 中断一条不少（不用 `connection_handle` 裸执行，否则长 CTAS 取消不掉）；CTAS 失败或元数据读取失败都幂等 `DROP`，不留半成品；登记在**建表成功且元数据读全之后**（`TempTableSource::Query.default_owner() = process`，与 K5 落表同档同 owner）。验收：`crates/app/tests/k10c_analysis_zero_copy.rs`——分析档 `spill` 有值且 `table.rows()` 为空、`row_count()` 照报、`entry_of` 认领成 `is_spilled()`、窗口读首格是原始值（`Int(1)` / `Text("v1")`）；同一条结果连跑两次各建自己的表、都零搬运；带尾分号的 SQL 正常落表；**重名列**（`SELECT 1 AS a, 2 AS a`）按 DuckDB 2.0.1 行为唯一化成 `a` / `a_1`（**已知差异**：不报错、不丢列，结果集按列序读表，值一位不动；两份同名 `a` 反而在导出 / 引用侧才是歧义）；引擎侧 `duckdb::instance::tests::run_into_temp_table_keeps_the_rows_in_the_engine` 覆盖行数/列/类型/回查 `sum(n)=15`/失败不留表 | `result_panel/src/store/source.rs`、`engine/src/analysis/result_set.rs`、`engine/src/duckdb/instance.rs`、`app/src/editor_ports/{sql.rs,analysis.rs}`、`app/src/editor_result_analysis.rs`、`app/src/editor_result_actions.rs` | 三条验收见左；engine lib 543 / result_panel lib 602 / app lib 115 / `editor_gateway` 91 / `k5_large_result_spill` 5 / `k10c_analysis_zero_copy` 2 全绿 |
| **K11** 🔶 | 会话对齐 DBeaver（§2.1）。**K11a 换键** ✅（`c920ec5c`）：`SessionRegistry` 主键从 `conn_id` 改 `session_id`，`Session{conn_id, opened_at}`，`conn → BTreeSet<session_id>` 反查；判定逻辑与单测保留。**K11b-1 连接独占** ✅（`1eaafee4`）：`Session` 代持 `Option<DynDatabase>`（惰性开、随会话析构），`ensure_session_connection(conn_id, session_id)`（`Ok(None)` = 会话不挂这条连接；未登记会话报 `NoActiveConnection`），`SqlExecuteOptions::session_id` 由执行器填；顺带落地 **K11d 嵌入式回落**（SQLite / DuckDB 共享连接、不缓存句柄）与 MySQL `create_dedicated`（池钉 1 条 + 关 reset）。**K11b-2 / K11c 事务换键** ✅：`tx_owner_key(conn, session)`——有会话 `s:<文档 id>`、无归属 `c:<连接 id>`；`begin_transaction_on(key, db)` 让事务开在**会话独占连接**上，`precheck_begin` 把"重复开"挡在取连接之前（取连接要 `ping`，事务占着排它 gate，顺序反了在嵌入式库上直接死锁——真机踩到）；`SqlService` 增 `begin/commit/rollback_session_transaction`，`execute` 把 `tx_key` 拆成 `conn_key`（db_type / 连接信息 / 缓存键 / applied_schema）与 `owner_key`（has / begin / 事务内查询）；`drop_transaction` 与连接移除按连接整组清 `c:` + 各会话 `s:`；`release_session` 改问会话键（否则关 tab 闸门永远判成"没事务"）。编辑器侧 `ConnectionPort::in_transaction/begin/commit` 的键改为会话（4 处读点 + `sql.tx`），`SqlGateway::begin/commit/rollback` 增 `owner`（写回事务与会话事务同一把键），workbench 关 tab 闸门按会话键判定/提交/回滚。关 tab 的 `HasTransaction` 弹窗判据与文案不动 | `engine/src/session.rs`、`connection_manager.rs`、`services/sql_service.rs`、`driver/src/{factory.rs,native/mysql_native.rs}`、`app/src/{editor_gateway.rs,editor_ports/{connections.rs,sql.rs}}`、`editor/model/src/contract/svc.rs`、`editor/services/src/sql/executor.rs`、`workbench/src/view/lifecycle.rs` | 同库两个 tab → 两条独立连接 ✅、会话级临时表互不可见 ✅（PG/MySQL 真机）、会话事务记在 `s:<文档>` 且不泄漏连接键 ✅、同会话重复开被拒 ✅、PG/MySQL 两会话各持一个事务 ✅、按会话键提交后记账干净 ✅、SQLite 下两个 tab 不互锁 ✅；engine 541 / editor-services 全套 / app `editor_gateway` 91 / workbench 350 全绿 + `--test session_connection` 四库全过 |

依赖：K3 → K4；K1 → K8（写回要挂会话事务）；K5 → K10（落表零件）；K6 依赖 K3；**K11a ✅ → K11b-1 ✅ → K11b-2/K11c ✅**（先换键、再独占连接、最后换事务键），K11d 已随 K11b-1 落地；K11 只动会话/连接层，与 K10 取数链无先后。

**每刀的前置**：`cargo check -p <crate>` 通过 + 该 crate 测试通过 + 不碰工作区里他人未提交文件。

---

## 6. 全局验收

1. PG 大表（100 万行）：首屏 ≤ 0.3s，服务端 `scanned` ≈ 500；
2. 滚到第 10,000 行：不触发整体物化，内存增长与已取行数线性；
3. 翻到第 21 页：停止并给"转分析引擎"提示；
4. 排序后：行序与源库 `ORDER BY` 一致，offset 归零；
5. 1,000 万行取全：进程峰值内存 < 128 MiB（必须落盘）；
6. 写回：制造键不唯一 → 拒绝；制造第 3 条失败 → 前 2 条不存在；
7. 关 tab 有未提交事务 → 必须弹确认，不静默回滚；
8. 断线：结果集仍在，会话标 Broken，重连后新查询可用。
9. **惰性切档**：1,000 万行取全，进程峰值内存 < 128 MiB，且未超预算的结果集全程命中 `RowSource::Memory`（零建表）；
10. **桥接保真**：`numeric(10,2)` 列桥接进 `rds_tmp` 后是 `DECIMAL(10,2)`，`SELECT sum(...)` 与源库同值；`timestamp with time zone` 不塌成文本；
11. **分析档零搬运**：同一结果连续分析两次，只多一张表，不出现"回 Rust 再建表"的重复搬运。
12. **会话隔离**：同库开两个 tab → 两条独立连接；A tab 开事务未提交，B tab 查不到 A 的改动；A 的慢查询不阻塞 B。
13. **连接回收**：关掉该数据源全部 tab 后活动连接数回落；空闲超时关连接但会话仍在（再执行自动重连）；SQLite 下两个 tab 不互锁。

---

## 7. 已拍板（2026-12-04，2026-12-21 增补 6/7）

| # | 决策 | 落点 |
|---|---|---|
| 1 | **跨页一致性**：OFFSET 只取新页，不做整体重取；状态栏标注"分页读取，非同一快照" | §3.3、§3.5 |
| 2 | **首屏 500 行**，允许用户自行调整；**`-1` = 全部获取**（`cap = None`，走 `fetch_all`） | §3.1、`DEFAULT_FETCH_ROWS` |
| 3 | **深翻闸门 = 20 页 / 10,000 行** | §3.4 |
| 4 | **类型失真**：判定为"驱动转 Arrow 时压平成 Utf8"。修法按 §3.5：驱动直报 `db_type` + `CellValue` 补 `Decimal/Date/Time/Timestamp` 变体；Arrow 降为可选加速，不参与类型判定 | §3.5 类型一节、K5b |
| 5 | **写回并发**：默认乐观锁（`WHERE 键 = ? AND 旧值 IS NOT DISTINCT FROM ?`），冲突报"该行已被他人修改" | §4.2 |
| 6 | **切档时机 = 首次需要 evict**（惰性建表）：不首批建表、不在取数结束后才搬；Rust 侧只留窗口。首批建表已否决 | §3.6.1、K10a |
| 7 | **`rds_tmp` 的「全量」= 源库 SQL 全部行**，单开任务化路线（任务窗口、可取消、不阻塞会话）；结果集标题栏只留 源库 / 分析 | §3.7、K10c |
| 8 | **会话身份 = 编辑器**（对齐 DBeaver 默认）：一个编辑器会话独占一条物理连接、独立事务域；嵌入式驱动（SQLite / DuckDB）回落共享单连接。**推翻初版「会话身份 = 连接」** | §2.1、K11 |

`-1 = 全部获取` 的额外约束（必须在实现时守住）：

- 仍受环境策略 `env_row_limit` 与 `FetchAllBudget`（100 万行 ∧ 256 MiB）约束；
- 超过落表阈值必须切表档，**不允许**"全部获取"变成"全部进内存"；
- 状态栏必须显示"已全量取回 N 行"，与"分页中，还有更多"两种态区分开。

---

## 8. 明确不做

- 持久游标 / `DECLARE … WITH HOLD`；
- DBeaver 式 `offset > 0 → 从 0 重读`；
- 本地排序 / 本地筛选 / 本地分组；
- 预分析（EXPLAIN 估算）作为路径判据——只能当提示；
- 无键结果集写回；
- 在事务里做深翻；
- 数据库级共享单连接（嵌入式驱动除外）——一个 tab 的长事务会把其他所有 tab 一起锁死；这也否掉了初版"多 tab 共用一条连接"的形态（见 §2.1）；
- 靠会话映射去猜"哪两个 tab 该共享事务"。

---

## 9. 问题台账（2026-12-21 整理）

§5 的 K 刀回答"怎么落"，本节回答"为什么落"。同一格式：**要解决什么 → 现状（代码为准）→ 怎么处理 → 状态**。分四组：会话与连接 / 结果集驻留 / 分析引擎 / 表现层。

### 9.1 会话与连接（S1–S3）

| # | 问题 | 要解决什么 | 现状（代码） | 处理 | 状态 |
|---|---|---|---|---|---|
| S1 | 会话归属 | 一个 tab 的事务不被别的 tab 影响，一个 tab 的慢查询不卡住别的 tab；同时保持"一条连接一个事务域" | 会话键 = 文档 id（K11a）+ 连接独占（K11b-1）+ **事务键换成会话**（K11c）：`s:<文档>` 开在会话那条连接上，`c:<conn>` 只给无归属调用方 | 已落地（K11a + K11b-1 + K11b-2/K11c，真机四库验证） | ✅ 已落地 |
| S2 | 连接占用 | 编辑器数涨了连接数不能无限涨，又不能为了省连接让 tab 互相锁 | ✅ 会话惰性独占一条（第一次执行才开，随会话析构）；**仍没有空闲关闭**：tab 一直开着就一直占一条连接 | 空闲超时"关连接保会话"：摘 `Session::conn` 保会话，下次执行惰性重建（`SessionRegistry::drop_conns_on` 已有这个动作） | K11b-1 已落地；空闲关闭待做 |
| S3 | 嵌入式驱动 | SQLite / DuckDB 多连接会写锁冲突 | ✅ 已有分支：`is_embedded_connection`（`actual_driver_id` 优先，回落 `db_type`）命中 sqlite/duckdb → 回落数据源共享连接，且不缓存句柄到会话 | 已随 K11b-1 落地（对齐 DBeaver `DEFAULT` 的 `!driver.isEmbedded()`） | ✅ 已落地 + 真机验证 |
| S2′ | MySQL 池语义 | 独占一条 `MySqlNativeDatabase` ≠ 独占一条物理连接 | ✅ 默认池 `reset_connection = true` 且会在语句间换连接：会话自己建的**临时表下一句就报 `Table … doesn't exist`**（真机实测） | `DriverFactory::create_dedicated` + MySQL 覆盖：`PoolConstraints::new(1,1)` + `reset_connection(false)` | ✅ 已落地 + 真机验证 |


**这一组推翻的东西**：初版"会话身份 = 连接"、"多 tab 共享事务"、"为省连接而不给 tab 独立连接"（原 §8 最后一条）。代价已写进 §2.1：同库多 tab 看不到彼此的未提交变更。

### 9.2 结果集驻留（S4–S8）

| # | 问题 | 要解决什么 | 现状（代码） | 处理 | 状态 |
|---|---|---|---|---|---|
| S4 | 建表时机 | 大结果集不能"先全进内存再搬"——峰值仍是全量 | 已修（K10a）：`RowSource::append` 先推页、再按 `Rows::estimated_bytes()` 判预算，越预算就地 `spill_rows` 转档（`append_with_limit`）；`try_spill`（`entry.rs`）与 `spill_if_large`（`editor_ports/sql.rs`）降为**收尾兜底** | K10a 惰性切档 | ✅ 已落地（2026-12-22），result_panel +5 项验收 |
| S5 | 内存估算 | 估算不能低报数倍，否则预算形同虚设 | 已修（K10a，与 S4 同刀）：`Rows` 内置 `estimate`（`格数 × 32 B` + 文本 / 内联二进制堆字节），构造 / 追加 / 改格就地增量维护；`Rows::estimated_bytes()` 是唯一判据口（`for_entry_with_limit` 与追加切档共用） | 先修估算（32 + 文本字节），再谈预算数值 | ✅ 已落地（2026-12-22） |
| S6 | 全局字节预算 | ~~结果集侧要有字节上限~~ | **作废（2026-12-22，用户口径）**：一个编辑器 = 一个会话，结果集就是这次会话跑过的语句留下的成果；不做跨结果集的全局字节预算，也不替用户按字节决定去留。内存压力由用户自己解（关结果集 / 关文档），界面不代劳 | ~~加全局预算~~ → 取消。单份的 `SPILL_THRESHOLD_BYTES = 96 MiB` 惰性切档（K10a）保留，它管的是「一份之内怎么摆」，不是「留几份」 | ❌ 已作废 |
| S7 | 份数上限 | 不能像现在这样硬淘汰，把用户还在看的结果弄丢 | 已修（2026-12-22）：`MAX_RESULT_SETS = 5` + `evict_oldest` 硬淘汰删除；改为 `RESULT_SET_SOFT_LIMIT = 20`（对齐 DBeaver `SQLQueryJob` 的 20 口径）**只提醒不淘汰**——`ResultStore::exceeds_soft_limit` 是唯一判定口，执行泵每份文档「每次跨越阈值」弹一次 `Notification::warning`（关回阈值内自动解除，将来再超可再提醒），一份结果集都不删 | 改成"20 + 提醒"，**必须在 S6 之后**（没有字节预算，放宽份数只会更危险）→ S6 作废后此依赖消失，直接落地 | ✅ 已落地（2026-12-22），result_panel 602 / app 117 / `editor_gateway` 91 |
| S8 | 类型保真 | 进分析引擎后 `SUM(金额)` 不能塌成文本 | 已修（K10b）：`materialize_cells` 收 `declared`（驱动原话名），按 `text_column_decl` 预检后建 DECIMAL / DATE / TIME / TIMESTAMP 列，值放不下才退 VARCHAR（`result_set.rs`、`temp_table/types.rs`）；导出与桥接共用同一套 ISO 判据 | ✅ 已落地 |
| S8b | 落表侧值预检 | 大结果集 `spill_rows` 的 DATE / TIME / TIMESTAMP 列只按类型名建 DDL，遇一格脏文本整份 append 失败 → 退回内存（有兜底，不致命，但白丢落表） | 已修（2026-12-22）：`source.rs::refine_types` 取代只探 decimal 的旧实现，四族（DECIMAL / DATE / TIME / TIMESTAMP）逐个非 NULL 值走 `text_column_decl`，预检不过**整列**退 `VARCHAR`（值原文照存，落表照常成功）；判据单点在 `engine::temp_table::types::needs_value_probe` / `text_column_decl`，与桥接侧 `materialize_cells` 同一套。`needs_decimal_probe` 已被 `needs_value_probe` 覆盖并删除（不留双判据） | `refine_decimal_types` 升级为 `refine_types`，非 decimal 族也走 `text_column_decl` | ✅ 已落地（2026-12-22），result_panel 604 / engine 543 / app 115 / `editor_gateway` 91 / `k5_large_result_spill` 5 |

### 9.3 分析引擎（S9）

| # | 问题 | 要解决什么 | 现状（代码） | 处理 | 状态 |
|---|---|---|---|---|---|
| S9 | `rds_tmp` 的"全量" | 取全量要能跑很久而不卡编辑器：可看进度、可取消、失败时已抓的行不动 | 口径已定"全量 = 源库那条 SQL 的全部行"（§7 #7）。**任务层已存在**（`shared/src/task.rs`，D11 那套：`TaskHandle` / `TaskState` / `TaskProgress` / `CancelToken` / `AwaitInput`，`persist_jobs` 与 insight 取样已接），**本项目侧未接**：`run_analysis`（`editor_result_actions.rs`）走 `background_executor` + `detach`，没有句柄、没有阶段、没有取消 | **分四刀，都接既有任务层，不另起一套**：①**S9a ✅ 2026-12-22**——`editor_result_analysis::run` 收 `&TaskHandle`，两阶段「桥接 / 执行」各写 `Running`，收尾 `Done` / `Cancelled` / `Failed`；`EditorResultHost.analysis_task` 挂句柄（一宿主一条，新发起先取消旧的），`cancel_analysis()` 提供取消入口，取消文案与失败分开；②**S9c-1 ✅ 2026-12-22**——源库分段全量取数收敛为引擎唯一实现 `analysis::source_fetch::fetch_source_segments`（源库 SQL 原样跑、段间 `absorb`、撞预算三出口、取消逐段检查、`truncated` 是事实），insight 取样改为调用它（**不再有第二份取数循环**，D10）；③**S9c-2a ✅ 2026-12-22**——app 分析入口接上这条原语：点「分析 ▾」时若活动结果是源库档且 `has_more`，先弹「分析范围」二选一（**只用已抓 N 行**（默认、现状不变）/ **取全量再分析**）；选全量走 `run_source_full`（取数 → 灌表 → 执行三阶段，全在专用 `rds-analysis-rt` 上跑，经 `run_source_full_blocking` 与 UI 线程解耦），Arrow 批整批直灌、行式载荷回退 JSON 打型；④**S9c-2b ✅ 2026-12-22**——传输预算按用户设置（`fetch_budget_mb`，下限 1 MB）生效；撞预算时任务停在 `AwaitingInput`，宿主 150 ms tick（`watch_analysis_pause`）发现后经 `render` 的 `defer_in` 弹**不可逃逸**暂停卡（`overlay_closable(false)` + `keyboard(false)`，`on_close` 兜底按「就到这里」）：继续拉完 / 就到这里 / 取消；「取消」在引擎侧顺带置 `CancelToken`（任务按 `Cancelled` 收尾，不被误判成 `Failed`） | 已拍板；四刀全部落地 |
| S9b | 分析档白搬 | 加速 / 联邦结果不该"回 Rust 显示"再"桥接回 DuckDB"走两趟 | K10c 曾让分析 SQL 直接 `CREATE TABLE … AS`（回执只带表名 / 列 / 行数）；**K10d 已改回"不落表"**：分析档走窗口重跑 + 普通结果集，产物不写 `rds_tmp`（理由与口径见 §7 K10c 段后的取代说明） | ✅ 已落地（口径为 K10d） |

### 9.4 表现层（S10）

| # | 问题 | 要解决什么 | 现状（代码） | 处理 | 状态 |
|---|---|---|---|---|---|
| S10 | 标题栏口径 | 用户只需要知道"这结果是源库给的还是分析引擎给的" | 已修（2026-12-22）：`ExecChannel::origin()` 新增二值投影（源库 / 分析，加速与联邦都落在分析侧——三档名字仍归 `badge()`，给菜单 / 状态栏用）；`ResultSetTab::badge()` 改用它，本地二次分析（`analysis` 标记）也统一说「分析」，`·旧` 后缀保留 | 加 `origin()` 二值投影（源库 / 分析），`ExecChannel` 三档不动 | ✅ 已落地（2026-12-22），result_panel 602 / `channel` 4 / `editor_result_view` 30 |

### 9.5 顺序

1. **K11（S1–S3）**——P0，它会改变执行路径的形状（连接不再还池），越晚做越贵；
2. **K10a + S5（S4 + 估算）**——同一处代码，一起改；✅ 2026-12-22 已落地；
3. **K10b / K10c（S8 / S9b）**——分析桥接保真与零搬运，同一批；✅ 2026-12-22 已落地；S8b（落表侧同口径预检）同日补刀完成；
4. ~~**S6 → S7**——先有字节预算，再放宽份数；~~ **S6 已作废（不做全局字节预算）**，S7 直接落地：20 份 + 提醒，一份都不删；✅ 2026-12-22；
5. **S9 任务化**——依赖前面口径稳定（S10 已落地：✅ 2026-12-22，标题栏只剩源库 / 分析）。接 `shared/src/task.rs` 既有任务层：**S9a 已落地**（`run_analysis` 挂句柄 + 两阶段 + 取消，✅ 2026-12-22）；**S9c-1 已落地**（源库分段全量取数收敛到 `engine::analysis::source_fetch`，insight 取样改为调用它，✅ 2026-12-22）；**S9c-2a 已落地**（源库档 `has_more` → 「已抓 N 行 / 取全量」二选一 → 全量三阶段任务，✅ 2026-12-22）；**S9c-2b 已落地**（传输预算 + 不可逃逸三出口暂停卡，✅ 2026-12-22）——S9 四刀全部完成。

### 9.6 本组之外的欠账（不在本节展开）

- ~~K9b：重跑失败时已 committed 的格转 stale~~ ✅ 已修（2026-12-22）：`CellChangeStatus::Stale` + `EditorResultStore::record` 的 `Replace`/错误早退（结果与叠加层保留、格转 stale、泵推提示）。视觉也接了：`ResultSyncInput.stale` → `LightGrid::is_stale` → 第三种底色（产品 token `result.cell.stale.background`，资产缺失回退 `info` 16%）——与脏格（warning）/ 冲突（danger）三色分开；`clear` / `set_data` 时一并作废。
- ~~K8 参数绑定：`driver::Database` 与 `SqlGateway` 的 `params` 口，跨三层，独立工程~~ ✅ 已修（2026-12-22，四刀 K8a-1 / K8a-2 / K8b-1 / K8b-2，见上表 K8 行）。**余留**：~~`editor_adapter` 真库用例 `a_document_bound_to_a_real_duckdb_connection_gets_a_real_table_back` 报 `[CONN_NO_ACTIVE]`~~ ✅ 已修（2026-12-22：用例补会话登记，29 passed）；~~`bind_positional` 没接生产链路~~ ✅ 已修（2026-12-22 K8b-4 真机抓出，翻译落回引擎 `query_in_transaction_with_params`）；~~参数化路径没有可取消版本~~ ✅ 已修（2026-12-22，K8c：事务内（含参数化写回）登记取消令牌并三路竞争，"停止"对写回生效，真机 721ms 收尾；**仍是"放弃等待 + 断连止损"**，驱动 `Transaction` trait 无 cancel 入口，PG 事务对象的 `CancelRequest` 真取消未接）；`Value` 是否扩 `Decimal`/`Date`/`Time` 未拍板（当前靠 PG 侧 `?::text::<声明类型>` 规避）；`editor/services` 的 `shared` 依赖已无代码引用；
- 写回脏标记：✅ 已修（2026-12-22）。删除标记仍保留（清了被删的行会在重查前重新出现），但提交成功后从「待提交」搬进 `LocalRowSet::committed`：`is_deleted` 看并集（显示不变）、`deleted_rows()` 只给待提交（下次提交不重复 DELETE）、`deleted_count()` 归零（状态栏不再显脏），重查 / 结果替换时 `clear` 一并作废。
- 真库执行用例缺会话登记：✅ 已修（2026-12-22，K8b-5）。`editor_real_duckdb`（2 条）与 `editor_real_sql`（PG/MySQL 各一条）自 K11b-1 会话独占之后一直报 `[CONN_NO_ACTIVE]`——它们只建连接、没开会话。三处 submit 前按生产口径补 `get_connection_manager().open_session(&conn_id, document.as_str())`，现真机全绿（duckdb 2 passed、real_sql 1 passed，日志实测两库 `select 1` 回表格 1×1）。
- `workbench` 侧 `tmp_q_` 注释与字面量（已在 `analysis-engine-design.md` §9 台账 9.4 登记，刻意避开他人当天提交面）。
