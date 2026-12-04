# 数据库核心设计（连接 · 驱动 · 执行 · 取数 · 结果集）

> **定位**：把「一条 SQL 从点下执行到出现在网格里」这条链上的**设计骨架**写成一份可核对的东西：
> 每段只管什么、边界在哪、哪些候选方案已被排除、哪些问题已经排除或还挂着。
> **本文不写用户手册，也不写逐刀进度**——进度看 [`db-tool-remediation-plan.md`](db-tool-remediation-plan.md)，
> 取数契约细节看 [`editor/fetch-contract.md`](editor/fetch-contract.md)，驱动横向能力看 [`driver-capability-matrix.md`](driver-capability-matrix.md)。
>
> 基线：2026-12-01，`main` 至 `cbb665f3`（刀 1a）。所有「［验］」条目都在 `wt-fetch` 工作区按代码行核对过。

---

## 0. 一句话

五段一条链，**每段只回答一个问题**：

| 段 | 只回答 | 不回答 |
| --- | --- | --- |
| 连接 | 「怎么到达库」：地址、凭据、SSH/代理、复用键 | 不决定取多少行 |
| 驱动 | 「这条路怎么做」：协议、能力位、错误映射 | 不决定 UI 怎么显示 |
| 执行 | 「这次请求按什么口径跑」：缓存 / 事务与写 / DQL 取数 | 不持有结果集 |
| 取数 | 「拿多少、能不能续、事实是什么」：500 / 续取 / 取全部 / `Applied` | 不格式化值 |
| 结果集 | 「怎么持有与显示」：行值、NULL、类型、截断提示 | 不再回库 |

---

## 1. 五段骨架

| 段 | 入口类型 / 函数 | 代码位置 | 硬边界 |
| --- | --- | --- | --- |
| 连接 | `ConnectionConfig` · `ConnectionFactory` · `chain` · `session_key` · `secret_ref` | `crates/connection/src/{config,connector,chain,session_key,secret,secret_ref,stream,known_hosts}.rs` | 只依赖 `rds-shared`；**不解析 SQL、不取数** |
| 驱动 | `trait Database` · `DriverRegistry` · `execute_paged` · `cursor_session` | `crates/driver/src/{traits,capability,fetch,registry,router,loader}.rs`，四库在 `native/`，插件/JDBC/WASM 在 `jdbc/` `wasm/` | 产出 `QueryResult` / `Page`；**不碰 UI 状态** |
| 执行 | `SqlService::execute` · `SqlExecuteOptions` | `crates/engine/src/services/{sql_service,fetch_exec,execution_service,policy_guard}.rs` | 编排路由与闸门；**不缓存结果集** |
| 取数 | `FetchLimits` · `FetchOp/FetchPlan` · `Applied` · `FetchFacts` | `crates/driver/src/fetch.rs`、`crates/engine/src/services/fetch_exec.rs`、`crates/exec-channel/src/lib.rs` | 只搬事实；**不格式化** |
| 结果集 | `TableData` → `ResultEntry` → 网格 | `crates/editor/model/src/result.rs`、`crates/app/src/editor_result.rs`、`crates/result_panel/src/store/entry.rs`、`grid/` | 只持一份数据；**不重新执行 SQL** |

链路（首屏）：

```
点击执行 → EditorAdapter::run_on → ExecRequest → 执行器
→ SqlService::execute（缓存 / 事务写 / DQL 三分）
→ run_plain_paged → fetch_exec::fetch（cursor_session? → cursor_loop : 无状态分页）
→ 驱动 execute_paged → Page{columns, rows, applied}
→ PageBuffer → FetchOutcome{result, applied, pages}
→ SqlExecuteResult → outcome() → TableData.with_fetch()
→ entry_of() → EditorResultStore → 网格 + 状态行 fetch_note()
```

---

## 2. 十条规定（不可破）

1. **依赖只向下**：`shared → connection / driver → engine → feature crates → app/workbench`；内核不得依赖 feature。
2. **连接 ≠ 驱动**：连接是「怎么到达」（传输 + 凭据 + 复用），驱动是「怎么做」（协议 + 能力 + 错误映射）。
3. **凭据不出界**：会话键只落 `ref:<id>` 或 sha256 前 8 字节摘要（`crates/connection/src/session_key.rs`）；插件通过宿主端口拿连接，不拿明文。
4. **复用按端点 + 凭据 + 跳板键控**：`TunnelShareKey` 命中即复用既有端口（`chain.rs:1043-1057`），同跳板异目标复用同一 SSH 会话（`chain.rs:1060`）。
5. **能力位只声明「我们做到了什么」**：不是「客户端库支持什么」。`driver/src/fetch.rs:5-16` 记着旧 `supports_streaming` 把「没做」显示成「支持」的坑；现在拆成 `LimitImpl` / `Transport` / `Control` 三正交组。
6. **取数事实必须随数据回到产品路径**：`Applied` 五字段 → `FetchFacts` → 状态行文案；只进日志等于没上报。
7. **一次执行的三条路由必须显式**：缓存命中（`applied = None`）/ 事务与写（`run_plain`，无 take 事实）/ DQL 非事务（`run_plain_paged`）。三者不可相互冒充。
8. **续取不留隐式状态**：跨请求续取由调用方显式给 `after_row`（= 已加载行数）；引擎不猜、不从连接状态里捞。
9. **上限与降级必须可解释**：`LimitImpl` 四档（服务端真上限 / 客户端停 / 没有 / 未探测）与 `Consistency` 三档（Moving / Stable / Unknown）不得合并；客户端停不许写成服务端上限。
10. **结果集只持一份权威数据**，显示期再格式化；Arrow 与行值不双存。（**当前两条均被违反**，见 §10）

---

## 3. 连接层

- **模型**：`ConnectionConfig`（作用域 / 驱动 / URL / SSH / Proxy / SSL）→ `ConnectionFactory` 建连 → `Connection`。
- **SSH 链**：`chain::open_ssh_forward_for` 逐跳建隧道；同一 `TunnelShareKey`（端点 + 凭据引用 + 跳板）复用端口并 `emit ForwardReused`；空闲回收由宿主 `TunnelPool::reap_idle` 统一驱动（600s），**插件没有自己的空闲参数**（刀 O 删掉 `idle_secs` 即因此）。
- **固定本地端口**：明确 `Rejected`（`plugin/src/sidecar/tunnel_host.rs`），因为「同目标共用一个端口」与「插件钉死端口」语义冲突，且有越权监听风险。
- **凭据**：`secret` + `secret_ref` 两段；会话键与审计记录只带引用/摘要。

## 4. 驱动层

- **四条内置**：`native/{postgres_native, mysql_native, sqlite, duckdb}.rs`；注册表 `registry/mod.rs` 守护「只有四个」。
- **通道分级**：原生（默认）→ 联邦 scanner（DuckDB 挂外部库）→ JDBC/ODBC 保底 → WASM（现状死代码，不排期）。
- **取数能力**［验］：
  - `streaming` 四库全 `false`；
  - `server_cursor` **四库全 `false`**（2026-12-04 起是决定：跨调用游标已否决，见
    `database/session-fetch-writeback-plan.md` §3.2）；续取一律无状态分页；
  - 之后的页靠 SQL 窗口 / 客户端跳行，跨页漂移由 `Applied.consistency` 如实上报。

### 4.1 新增一个驱动要写什么（插件 / SDK 契约）

**渲染永远只有宿主一份**——这是类型层面的事实，不是约定：

- `crates/result_panel/Cargo.toml:9-18` 的生产依赖是 `gpui-kit / engine / workbench_shell / exec-channel / shared / chrono / tracing / serde_json / serde / regex`，**不含 `rds-driver`**；`arrow` 只在 `[dev-dependencies]`（`:36-42`）。驱动数量对渲染层不可见。
- 渲染读的是 `ResultEntry`（`store/entry.rs:296-374`）与 `FetchFacts`（`exec-channel`），不读任何驱动类型。
- 驱动与宿主之间只有一个类型面：`Page { columns, rows: PageRows::{Values|Arrow}, applied }`（`driver/src/fetch.rs:306-315`）。

**必写三项**（`trait Database`，`traits.rs:275-395`）：

| 项 | 作用 | 位置 |
| --- | --- | --- |
| `query(&str) -> QueryResult` | 唯一数据出入口：行放 `rows`，或 Arrow 放 `batches` | `traits.rs:279` |
| `meta() -> DataSourceMeta` | 能力声明；`supports_arrow` 决定页类型走哪条 | `traits.rs:364` |
| `begin_transaction()` | 不支持就显式 `NotSupported`，不许静默退化成「没有事务」 | `traits.rs:361`；`sidecar/driver.rs:1325-1338` 即此例 |

**可选覆写**：

- `execute_paged`（`traits.rs:318-358`）：默认实现 = 调 `query()` 一次、推一页、`Applied::complete`。**只有对端有真实分页 / 上限语义才覆写**。sidecar 覆写了（`sidecar/driver.rs:1230-1323`），因为必须把 `has_more / truncated` 翻进 `Applied`，否则超过 `max_rows` 的结果被静默截断（`:1212-1217` 自述这是一处已知失真）。
- `cursor_session`（`traits.rs:387`）：实现了才许声明 `server_cursor: true`，且必须进白名单（`fetch.rs:602`），否则守护测试红。
- 元数据树（`list_catalogs / list_schemas / list_tables / list_columns`）：导航要显示才写。

**驱动不用写**：格式化、类型→显示文本、NULL 呈现、截断提示文案、分页策略、降级判断——全在宿主（`store/entry.rs`、`grid/`、`grid/status.rs`）。

**驱动自己承担的两件事（属「协议差异」，不属「渲染差异」）**：原生类型→`Value`/`FactValue` 的解码；原生错误→`CoreError` 的映射。

**现状**：`wasm/driver.rs:30` 与 `jdbc/driver.rs:30` 是桩（`query` 返回 `NotSupported`）；真正能出数的是 sidecar 通道（`plugin/src/sidecar/driver.rs:1154` `impl Database for SidecarDatabase`；`:854` `into_query_result` 只填 `batches`；`:1317-1321` 推 `Page { rows: PageRows::Arrow }`）。所以「插件新增一个库」= 在 sidecar 端写一个实现 + 宿主侧零改动。

### 4.2 DuckDB 原生 Arrow 直读（S0c，已落 `60af5f64`）

能力已在：`duckdb = { version = "=1.20001.0", features = ["appender-arrow"] }`（`Cargo.toml:154`），该 feature 带 `Statement::query_arrow` / `stream_arrow`（`Cargo.toml:147-150` 注释即此用途；crate 侧 `duckdb-1.20001.0/src/arrow_batch.rs`）。

落地前驱动走「行 → Arrow 转置」：`duckdb.rs` 调 `shared::duckdb_rows_to_arrow(&columns, &row_data)`。S0c 换成 `stmt.stream_arrow` 批级直读，列名取执行后的 `stmt.column_name(i)`，直接推 `PageRows::Arrow`。

**为什么是 `stream_arrow` 而不是 `query_arrow`**：`Arrow` 迭代器在取批 / 转 Arrow 失败时 `panic!`（`arrow_batch.rs:48`），错误退化成 `JoinError`；`ArrowStream` 把同样条件作为 `Err` 项返回（`arrow_batch.rs:78-96`），错误保真不受损。

- **收益**：省一次全量转置；类型保真（Arrow schema 带 DECIMAL / DATE / TIMESTAMP）；与分析引擎 `append_record_batch`（`duckdb_service.rs:274-282`）同构，结果集→分析表零转换。
- **分页**：`RecordBatch::slice` 零拷贝切窗口——整批在 skip 之前的直接丢，跨边界那批切出 `[local_start, local_start+take)`；「多要一行」仍是到底判据，出页前裁掉。
- **前提**：排在 S0a-2（`QueryResult` 枚举化）之后，否则 `with_batches` 会把 Arrow 反展开成行，收益被吃掉一半。
- **`scanned_hint` 口径**：批级一次交付 2048 行，报下界 `min(已交付行数, skip+want+1)`，与逐行通道「读到 n+1 就停」一致（`driver/tests/duckdb_paged_fetch.rs` 断言 `Some(501)` 即守此口径）。

## 5. 执行层

`SqlService::execute`（`sql_service.rs:600` 起）顺序固定：

1. 空语句拒绝 → `SqlEngine::parse_and_route` 分类（`is_ddl / is_dml / is_dql`，`:616-625`）；
2. **策略闸门**：`policy_guard::resolve_for_connection` + `AuditToggles`；被拦语句也留痕（`:640-657`）；
3. **缓存**：DQL + `use_cache` 命中即回（`applied = None`，`:800-816`）；
4. **事务**：`use_transaction` 走事务连接（`:819-830`）；
5. **cap 计算**：`fetch_all ? 策略上限 : row_cap(DEFAULT_FETCH_ROWS)`（`:842-847`）；
6. **DQL 非事务** → `run_plain_paged`（`:912-922`）；`after_row > 0` 且非 `fetch_all` 时先 `window_sql` 包窗口（刀 1a）；
7. **写 / DDL** → `run_plain`（`:924`），**没有 `Applied`**——写路径不该有取数事实。

## 6. 取数层

**默认口径**：首屏 500（`DEFAULT_FETCH_ROWS`，`sql_service.rs:119`）；页大小 500；硬上限 1,000,000 行（`FetchLimits::DEFAULT`）。

**三条路径**（`fetch_exec.rs:280-284`）：

1. 驱动有 `cursor_session()` → `cursor_loop`：位置留服务端，跨页同快照 → `Consistency::Stable`（当前只有 PG）；
2. 无游标 → 无状态分页：每页一次 `execute_paged`，`FetchOp::Next{offset: fetched}` → `Moving`；
3. **跨请求续取**（用户点「取下一段」）→ 新一次 execute 带 `after_row`；落法按**驱动能力位**选（`Database::supports_offset_fetch()`）：认 `LIMIT/OFFSET` → 引擎包 `SELECT * FROM (Q) .. LIMIT n OFFSET m`；不认（SQL Server 的 JDBC/ODBC、插件方言未知）→ **客户端跳行**（取 `offset+page` 再切掉前 `offset` 行），两条都 `Moving`。

**事实三件套**：

| 字段 | 取值 | 消费者 |
| --- | --- | --- |
| `Applied.limit` | `LimitImpl::{ServerSide, ClientSideStop, None, Unknown}` | 状态行「结果不完整：<原因>」 |
| `Applied.exhausted` | `Yes / No / Unknown` | 是否还有更多 |
| `Applied.consistency` | `Moving / Stable / Unknown` | 续取提示（「跨页可能重复或跳过」/「服务端游标 · 跨页稳定」） |

**闸门（已落 `FetchAllBudget`，提交见台账 #6）**：`fetch_all` 时 `cap = None`，但双闸门生效——**1,000,000 行 ∧ 256 MiB 估算占用**，任一触发即停：

- 行闸门精确（`fetched >= budget.rows`，页边界判定，最多超出当前一页 ≤500 行）；
- 字节闸门口径：Arrow 页取**真实分配量**（`Array::get_array_memory_size` 逐列累加），行值页按 `Value` 变体估算（`Text`/`Bytes` 含堆缓冲长度 + 每格 24B + 每行 24B），不按列宽猜；
- 上报：`limit = ClientSideStop`、`truncated = true`、`exhausted = No`，**不冒充驱动到底**；原因细分（行数 / 内存）暂不单列字段，界面统一文案「客户端读到上限就停」；
- 只在 `cap = None` 生效：滚动续取（`cap = Some`）口径不变，预算再小也不影响；
- 阈值可配：`fetch_with_budget(...)` 供测试与将来的设置项使用，`fetch()` 走出厂 `FetchAllBudget::DEFAULT`。

## 7. 结果集层

**现状表示**［验］：

```
TableData   { rows: Vec<Vec<CellValue>>, truncated, fetch }        editor/model/src/result.rs:143-157
ResultEntry { rows: Vec<Vec<String>>, nulls: NullBits, ... }        result_panel/src/store/entry.rs:296-372
```

`rows` 在 `store/entry.rs:348-351` 注释里自认「已字符串化；NULL 与字符串 "NULL" 同形」，靠 `NullBits` 补区分；改类型会牵动 26 个 crate 文件，所以先留位图。

**两次全量复制**［验］：`editor_ports/sql.rs:157` `table(&executed.result,…)` 按引用借用、`cell()` 内 `Text(s) => s.clone()`；`editor_result.rs:35-39` 再 `map(cell_text)`。稳态仍是 1 份，但中途**两次峰值 2 份**。真问题是「该 move 的地方用了 borrow + clone」。**两处均已消除**：第一处在 S0a-1（`15c25173`，`outcome/table/cell` 消费式）；第二处在 S0a-1b（信封消费式落库：`entry_of`/`record`/`apply_group_reply`/执行泵全链路 move，非表格回执的 `Captured` 也由 clone 改整份 move）。

**命名冲突提醒**：`result_panel/src/rowset.rs` 已占用「行级叠加层」（本地新增行 / 删除标记 / `RowRef`），**不是**数据持有层。将来引入「唯一持有层」请另取名（如 `TableBuffer`），不要叫 `RowSet`。

---

## 8. 与 DBeaver 的机制对照（实读 `dbeaver-ref`）

| 维度 | DBeaver | 我们 | 判定 |
| --- | --- | --- | --- |
| 一次执行内读 | `while (resultSet.nextRow())` 逐行，`setFetchSize` 控网络批量（`SQLQueryDataContainer.java:173-176`、`DBExecUtils.java:308-321`） | `fetch_exec::fetch` 逐页 + cap | 同构 |
| 跨段续取 | **重新执行整条 SQL**（`ResultSetJobDataRead.java:129-137`） | 新 execute + `after_row` 窗口 | 同族 |
| 跳 offset | `absolute()` 优先，不支持则 `next()` 循环丢弃（`JDBCUtils.java:513-533`） | `LIMIT n OFFSET m` 下推服务端 | 我们网络更省，但要求方言支持 |
| 持久游标 | **没有**（`try (resultSet)` 内即关） | 也没有（`CursorSession` 已于 2026-12-04 删除） | 对齐；见下结论 |
| 写 | `executeStatement()` 取 update count（`JDBCStatementImpl.java:278-281`） | `run_plain` | 同构 |
| 能力差异 | `supportsResultSetScroll/Limit` 能力位 + 通用回落 | `FETCH_CAPABILITY_TABLE` + 白名单守护 | 同构 |

**结论**：DBeaver 不需要「每个库都实现游标」，因为它的续取是「重跑 + 跳行」，JDBC 最低能力即可。我们的主路径与它同族。原先的 `CursorSession`（仅 PG）作为可选加速档**已于 2026-12-04 删除**——真机测量显示它确实更快（见 §13 表格），但代价是 `DECLARE … WITH HOLD` 在开放时就把整份结果物化，首屏被拖慢，且游标把连接与快照钉在服务端（关 tab / 断线 / 切库都漏）。现改为「首屏靠服务端限行、续取靠窗口 SQL + 深翻闸门」，见 `database/session-fetch-writeback-plan.md`。

---

## 9. 已排除的设计（候选 → 为何否 → 替代）

| 候选 | 为何否 | 替代 |
| --- | --- | --- |
| sqlx 进内核 | 抽象层盖不住四库差异（游标、Arrow、取消），且引入第二套连接池 | 原生四驱动 + 统一 `trait Database` |
| 内核直连 JDBC/ODBC | JVM/ODBC 生命周期与桌面进程耦合，崩溃面不可控 | 独立 sidecar 保底通道（未排期） |
| 全量流式拉进 Rust 堆 | 无上界、无降级、UI 首屏被拖死 | 分页 + cap + 1M 行闸门 |
| 无界 `fetch_all` 作默认 | 用户勾「取全部」是显式选择，不是默认路径 | 默认 500，取全部显式 + 内存闸门 |
| 持久游标作为所有驱动的契约 | MySQL/SQLite/DuckDB 无此概念，强推等于逼迫造假能力位 | `server_cursor` 能力位 + 无状态分页回落 |
| `SELECT * FROM (Q) LIMIT/OFFSET` 作唯一路径 | SQL Server 等无该语法；meta 语句不可包装 | 方言能力位 + 客户端跳行回落（DBeaver 式） |
| 结果集权威表示用字符串 | 类型失真（`insight-architecture.md:349` 已吃到 D58：DOUBLE 被当字符串） | 原值表示 + 显示期格式化 |
| Arrow 与行值双存 | 稳态内存翻倍，且两套真值易分叉 | 二选一 + 按需展开 |
| 续取隐式沿用上次游标 | 跨请求状态不可恢复（进程重启/连接回收即失效） | 显式 `after_row`，失败可重试 |

## 10. 问题台账

### 已排除（已修，带提交）

| 问题 | 处理 | 提交 |
| --- | --- | --- |
| 插件隧道参数「声明了不生效」（`idle_secs`、`local_port` 被静默忽略） | 删 `idle_secs`；`local_port` 显式 `Rejected` + 测试 | `061371a2` |
| `Applied` 在编辑器边界被丢弃（只搬 `truncated`） | 类型落 `exec-channel`，`TableData.with_fetch` 全链透传 | `808c39d5` |
| 状态行从未读 `truncated_hint`；截断/续取文案函数零调用 | `fetch_note()` 纯函数 + 状态行中段渲染 + 反向断言 | `fb5e1acb` |
| 6 项死代码 + 2 条只测死函数的用例 + 3 处过时文案（1000 → 500） | 删除与订正 | `545bf350` |
| 引擎没有「从第 n 行继续」的入口 | `SqlExecuteOptions::after_row` + 窗口包装 + 边界测试 | `cbb665f3` |

### 待排除（挂账，按顺序）

| # | 问题 | 证据 | 处理方向 |
| --- | --- | --- | --- |
| 1 | ~~「取下一段 / 取全部」按钮仍 `Plan::Unrouted`~~ | ~~`editor_result_exec.rs:426`、`editor_result_view.rs:838`~~ | **已兑现**（`ce3a71e2`）：`FetchDirective{after_row,all}` 随 `ExecRequest` 全链透传；`FetchMore → Run(Append)`、`FetchAll → Run(Replace)`；`AskFetchAll` 由宿主按 `can_fetch_more` 弹确认 / 回「已经取完了」 |
| 2 | 两次全量复制（borrow + clone） | `editor_ports/sql.rs:157,190`、`editor_result.rs:35-39` | **已兑现**：S0a-1（`15c25173`）+ S0a-1b（信封消费式落库）——`QueryResult` 消费式转 `TableData`；`entry_of` 按值接信封，`CellValue`/`Text` 行值整页 move |
| 3 | Arrow 与展开行双存（`QueryResult` 同时持 `batches` 与展开后的 `rows`） | ~~`shared/src/models.rs:22-36,95-105`~~ | **已兑现**（S0a-2）：`QueryResult` 枚举化 `payload: QueryPayload = Rows \| Batches`，`with_batches` 不再预展开行值，`total_rows` 字段与 `recompute_computed_fields` 删除（行数从载荷现算），编译期杜绝双存。载体由驱动协议决定，不写「Arrow 为唯一来源」（`result-buffer-single-copy-design.md` §3） |
| 4 | 权威表示全字符串化（每格 ~32-40B） | `store/entry.rs:352` 自认 | `ResultEntry` 改持原值；显示期 `as_display()`；`nulls` 位图退役 |
| 5 | ~~类型族窄（无 Decimal / Date / Time / Timestamp）~~ | ~~`shared/src/fact.rs:25-32`（`Date32 → Other` 断言）~~ | **已兑现**（`fa7b7cd2`，S1 首刀）：`FactKind` 增补 `Decimal / Date / Time / Timestamp`，Arrow 映射同步；**Decimal 是真缺陷**——文本序里 `"9.50" > "10.50"`，排序错、统计不出，现走原始 i128 精确键（`column_decimal_i128`，与整数 i128 分用）+ `column_stats` i128 累计。时间族 ISO 文本序 == 时间序，排序走文本兜底正确，统计按文本口径算完整结果（`column_stats` 返回 `None`，不出半截统计）。**剩余**：`CellValue` 仍五变体（十进制右对齐 / 日期类型标注属显示层重写，随 #4 走） |
| 6 | ~~`fetch_all` 无内存上界~~ | ~~`fetch_exec.rs:123`（`cap.unwrap_or(u64::MAX)`）~~ | **已兑现**（`FetchAllBudget`）：`cap = None` 时双闸门 1,000,000 行 ∧ 256 MiB；行闸门精确、字节闸门按 Arrow 真实分配量 + 行值估算累计；触发即 `ClientSideStop` + `truncated` + `exhausted = No`；`fetch_with_budget` 可调阈值（测试用窄预算替代 100 万行）。**原因细分已补**（`Applied.stop: StopReason = Exhausted / ServerLimit / Cap / RowBudget / ByteBudget / Unstated`，界面投影 `FetchStop`）：状态行现在分别说「到行数上限（1,000,000 行）——加筛选条件或减少列」与「到内存上限（约 256 MiB，估算）——该落盘或改用表档」；插件对端不带原因时报 `Unknown`，不替它猜 |
| 7 | ~~`window_sql` 假设方言支持 `LIMIT/OFFSET`~~ | ~~`sql_service.rs` 续取分支~~ | **已兑现**：能力位 `Database::supports_offset_fetch()`（默认 `true` = 四个内置驱动；JDBC 面与插件 sidecar 覆盖为 `false`）；`continuation_plan()` 纯函数决定落法——认 → 窗口；不认 → **客户端跳行**（发原句、取 `offset+page`、`QueryResult::slice` 切掉前 `offset` 行，等价 DBeaver `setMaxRows(offset+limit)` + 跳行）。附带修掉一个老坑：`window_sql` 返回 `None` 时原来回落成「重取首屏」，现在按客户端跳行正确续取 |
| 8 | ~~`CursorSession` 定位未成文，易被误读为「所有驱动都要有」~~ | ~~`driver/src/fetch.rs:25-26`~~ | **已终结**（2026-12-04，K2）：`CursorSession` 连同 PG 实现与三套真机套件整体删除，`server_cursor` 四库全 `false` 由测试守死。原因不是"定位不清"，而是它**把首屏拖慢**（`DECLARE … WITH HOLD` 开放时整份物化）且把连接与快照钉在服务端。续取统一走无状态分页 + 窗口 SQL；深翻代价由闸门（20 页 / 10,000 行）兜住 |
| 9 | ~~插件协议缺 `query.close`，`StreamData/StreamEof` 宿主无消费者~~ | ~~`plugin/src/sidecar/driver.rs:1315` 自认；`runtime.rs:39` 只打 debug~~ | **关闭语义已兑现**（`56de4169`）：协议新增 `query.close{session_id, cursor_id}`；两个「整份交付、不留游标」出口（`SidecarDatabase::run()` 与 `execute_paged()`）拿到 `cursor_id` 后都走同一个 `release_cursor` best-effort 释放（老驱动回 `-32601` 只记 debug，不许因清理失败丢数据）。`applied.stop` 已进线格式（`exhausted`/`server_limit`），插件驱动的截断原因不再恒 `Unknown`。**未接**：`StreamData/StreamEof` 宿主仍无消费者（终端/流式面板未立项，故不接） |
| 10 | ~~文档失真：`duckdb/federation/bridge.rs:15` 仍称「复用 `execute_segment` 分页」~~ | ~~`window_sql`/`execute_segment` 生产调用点为 0~~ | **已订正（本刀）**：`bridge.rs` 改指 `fetch_exec::fetch` 逐页 `execute_paged`；`driver/src/utils.rs:587` 的「原路执行分支」同样改指 `Continuation::Whole`；两个死 API（`execute_first_segment` / `execute_segment`）**已删除**，`unwrap_segment_error<T>` 泛型化并接进**活路径**（续取报错位置/回显 SQL 才算真的还原——此前只挂在没人调用的死函数上，是 S7 留下的真缺陷） |
| 11 | ~~DuckDB 结果走「行 → Arrow 转置」而非引擎原生 Arrow~~ | ~~`duckdb.rs:502/685`~~；`Cargo.toml:154` 已启 `appender-arrow` | **已兑现**（`60af5f64`，S0c）：`stmt.stream_arrow` 批级直读（可失败迭代，不用会 panic 的 `query_arrow`）；分页靠批切片；`scanned_hint` 取下界 `min(交付, skip+want+1)` |

---

## 11. 验收与守护

| 守护 | 位置 | 断言 |
| --- | --- | --- |
| 能力表白名单 | `driver/src/fetch.rs:593-607` | 新增驱动必须显式声明三组能力，不许留空 |
| 取数事实四档 | `engine/tests/fetch_facts.rs`（4 条） | `applied = None` 不得冒充 `ClientSideStop`；`LimitImpl::None` 与 `Unknown` 不合并 |
| 续取跳行 | `engine/src/services/sql_service.rs::after_row_continues_from_the_next_page` | 600 行表首屏 500、续取 100、`exhausted=Yes`、`Moving` |
| 状态行文案 | `app/tests/editor_result_view.rs`（5 条 `fetch_note`） | 逐字校验（反向改文案即红） |
| 结果进条目 | `app/tests/editor_result.rs`（2 条 fetch 断言） | 事实原样落到 `ResultEntry.fetch` |
| Decimal 精确序 | `result_panel/src/grid/tests.rs::sort_decimal_column_ignores_text_order` | 文本序反例（10.50 / 9.50）升序必须给 9.50 在前；改回文本比较即红 |
| 续取报错还原（活路径） | `engine/src/services/sql_service.rs` 的 `unwrap_segment_error` 一组 | 位置落在写错的词上、落在包装上给 `None`、回显 SQL 换原句；**必须挂在续取活路径**（本刀把死 API 删掉后才真的挂上） |
| 截断原因分档 | `engine/src/services/fetch_exec.rs` 的 3 条预算用例 + `engine/tests/fetch_facts.rs::budget_reasons_reach_the_ui_distinctly` + `app/tests/editor_result_view.rs::fetch_all_budget_reasons_are_told_apart` | `RowBudget` / `ByteBudget` / `Cap` 三档必须映射成不同文案；把任一档并回另一档即红（同一句「已截断」给不出正确的下一步） |
| 插件游标释放 | `plugin/src/sidecar/driver.rs::a_page_that_hands_out_a_cursor_keeps_it_for_release` + `plugin/tests/database_real_process.rs::paged_fetch_asks_for_a_page_and_reports_has_more` | 带 `cursor_id` 的页解析不许丢它（丢了就没人发 `query.close`）；对端自报 `applied.stop` 必须原样进 `Applied.stop` 并随 `Page` 推给上层 |
| 游标 vs 窗口的代价（真机测量，**2026-12-04 存档**） | ~~`driver/tests/pg_cursor_vs_offset_cost.rs`~~（随 `CursorSession` 一并删除，数据留档） | 100 万行 / 每页 500 / 20 页：游标 279.8 ms vs 窗口 12,455.4 ms（约 44×）；深跳 `OFFSET 900,000` 一页 17,350.1 ms。**结论改变了**：不再"默认窗口 + 游标加速"，而是"默认窗口 + 深翻闸门"——游标的首屏整份物化代价与连接钉死不可接受；窗口的深翻代价由 20 页 / 10,000 行闸门 + 转分析引擎兜住 |

复跑命令（真机 PG 见 `crates/driver/tests/pg_*.rs`，env `RDS_TEST_PG_URL`）：

```powershell
$env:CARGO_TARGET_DIR='D:\RdataStation\RDS\RdataStation-v2\target'
cargo test -p rds-engine --lib --jobs 1
cargo test -p rds-app --test editor_result_view --jobs 1
cargo test -p rds-result-panel --lib --jobs 1
```

---

## 12. 与既有文档的关系

| 文档 | 分工 |
| --- | --- |
| 本文 | **设计骨架 + 排除项 + 问题台账**（改设计先改这里） |
| `db-tool-remediation-plan.md` | **执行计划与逐刀记录**（A–N、O–P、刀 1a/1b） |
| `editor/fetch-contract.md` | **取数契约细则**（类型定义、四正交事实、用例矩阵） |
| `driver-capability-matrix.md` | **驱动横向台账**（连得上什么、看得见什么） |
| `core-design-current.md` | **全系统现状版**（含非数据库模块） |
