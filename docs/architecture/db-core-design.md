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
  - `server_cursor` 只有 `postgres_native` 为 `true`（`WITH HOLD` 游标 + 单连接）；
  - 其余三库无游标概念 → 走无状态分页（`FetchOp::First/Next{offset}`）。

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
3. **跨请求续取**（用户点「取下一段」）→ 新一次 execute 带 `after_row`，引擎包 `SELECT * FROM (Q) .. LIMIT n OFFSET m` → `Moving`。

**事实三件套**：

| 字段 | 取值 | 消费者 |
| --- | --- | --- |
| `Applied.limit` | `LimitImpl::{ServerSide, ClientSideStop, None, Unknown}` | 状态行「结果不完整：<原因>」 |
| `Applied.exhausted` | `Yes / No / Unknown` | 是否还有更多 |
| `Applied.consistency` | `Moving / Stable / Unknown` | 续取提示（「跨页可能重复或跳过」/「服务端游标 · 跨页稳定」） |

**闸门（待落）**：`fetch_all` 时 `cap = None`，当前**没有内存上界**（`fetch_exec.rs:123`）。已拍板 1,000,000 行；内存门槛建议 256MB 估算字节，**尚未拍板**。

## 7. 结果集层

**现状表示**［验］：

```
TableData   { rows: Vec<Vec<CellValue>>, truncated, fetch }        editor/model/src/result.rs:143-157
ResultEntry { rows: Vec<Vec<String>>, nulls: NullBits, ... }        result_panel/src/store/entry.rs:296-372
```

`rows` 在 `store/entry.rs:348-351` 注释里自认「已字符串化；NULL 与字符串 "NULL" 同形」，靠 `NullBits` 补区分；改类型会牵动 26 个 crate 文件，所以先留位图。

**两次全量复制**［验］：`editor_ports/sql.rs:157` `table(&executed.result,…)` 按引用借用、`cell()` 内 `Text(s) => s.clone()`；`editor_result.rs:35-39` 再 `map(cell_text)`。稳态仍是 1 份，但中途**两次峰值 2 份**。真问题是「该 move 的地方用了 borrow + clone」。

**命名冲突提醒**：`result_panel/src/rowset.rs` 已占用「行级叠加层」（本地新增行 / 删除标记 / `RowRef`），**不是**数据持有层。将来引入「唯一持有层」请另取名（如 `TableBuffer`），不要叫 `RowSet`。

---

## 8. 与 DBeaver 的机制对照（实读 `dbeaver-ref`）

| 维度 | DBeaver | 我们 | 判定 |
| --- | --- | --- | --- |
| 一次执行内读 | `while (resultSet.nextRow())` 逐行，`setFetchSize` 控网络批量（`SQLQueryDataContainer.java:173-176`、`DBExecUtils.java:308-321`） | `fetch_exec::fetch` 逐页 + cap | 同构 |
| 跨段续取 | **重新执行整条 SQL**（`ResultSetJobDataRead.java:129-137`） | 新 execute + `after_row` 窗口 | 同族 |
| 跳 offset | `absolute()` 优先，不支持则 `next()` 循环丢弃（`JDBCUtils.java:513-533`） | `LIMIT n OFFSET m` 下推服务端 | 我们网络更省，但要求方言支持 |
| 持久游标 | **没有**（`try (resultSet)` 内即关） | `CursorSession`（仅 PG） | 我们的增量能力，不是契约 |
| 写 | `executeStatement()` 取 update count（`JDBCStatementImpl.java:278-281`） | `run_plain` | 同构 |
| 能力差异 | `supportsResultSetScroll/Limit` 能力位 + 通用回落 | `FETCH_CAPABILITY_TABLE` + 白名单守护 | 同构 |

**结论**：DBeaver 不需要「每个库都实现游标」，因为它的续取是「重跑 + 跳行」，JDBC 最低能力即可。我们的主路径与它同族；`CursorSession` 是可选加速档，不是「所有驱动都得有」的契约。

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
| 1 | 「取下一段 / 取全部」按钮仍 `Plan::Unrouted`，宿主 `Reply::Unrouted => {}` | `editor_result_exec.rs:426`、`editor_result_view.rs:838` | 刀 1b：`FetchMore/FetchAll → Plan::Run(+after_row/all)`，改掉 `:344-354` 的 Unrouted 断言 |
| 2 | 两次全量复制（borrow + clone） | `editor_ports/sql.rs:157,190`、`editor_result.rs:35-39` | 改 move：`QueryResult` 消费式转 `TableData`；`entry_of` 直接接 `CellValue` |
| 3 | Arrow 与展开行双存 | `shared/src/models.rs:95-105` | `with_batches` 懒展开，Arrow 批次为唯一来源 |
| 4 | 权威表示全字符串化（每格 ~32-40B） | `store/entry.rs:352` 自认 | `ResultEntry` 改持原值；显示期 `as_display()`；`nulls` 位图退役 |
| 5 | 类型族窄（无 Decimal / Date / Time / Timestamp） | `shared/src/fact.rs:25-32`（`Date32 → Other` 断言 `:632-633`） | 扩 `FactKind` 与 `CellValue`，同步 Arrow 映射 |
| 6 | `fetch_all` 无内存上界 | `fetch_exec.rs:123`（`cap.unwrap_or(u64::MAX)`） | 双闸门：1M 行 ∧ 256MB（**内存数值待拍板**），触发时 `ClientSideStop` + 原因「内存预算」 |
| 7 | `window_sql` 假设方言支持 `LIMIT/OFFSET` | `sql_service.rs:175` | 加能力位 `supports_limit_offset`；JDBC/ODBC 通道改 DBeaver 式 `setMaxRows` + 客户端跳行 |
| 8 | `CursorSession` 定位未成文，易被误读为「所有驱动都要有」 | `driver/src/fetch.rs:25-26` | 文档 + 能力表写死「可选加速」；补 PG cursor vs OFFSET 的耗时/内存量化 |
| 9 | 插件协议缺 `query.close`，`StreamData/StreamEof` 宿主无消费者 | `plugin/src/sidecar/driver.rs:1315` 自认；`runtime.rs:39` 只打 debug | 补关闭语义；或明确「不接终端面板」并从协议删字段 |
| 10 | 文档失真：`duckdb/federation/bridge.rs:15` 仍称「复用 `execute_segment` 分页」 | `window_sql`/`execute_segment` 生产调用点为 0 | 改注释指向真实链路（`fetch_exec`） |

---

## 11. 验收与守护

| 守护 | 位置 | 断言 |
| --- | --- | --- |
| 能力表白名单 | `driver/src/fetch.rs:593-607` | 新增驱动必须显式声明三组能力，不许留空 |
| 取数事实四档 | `engine/tests/fetch_facts.rs`（4 条） | `applied = None` 不得冒充 `ClientSideStop`；`LimitImpl::None` 与 `Unknown` 不合并 |
| 续取跳行 | `engine/src/services/sql_service.rs::after_row_continues_from_the_next_page` | 600 行表首屏 500、续取 100、`exhausted=Yes`、`Moving` |
| 状态行文案 | `app/tests/editor_result_view.rs`（5 条 `fetch_note`） | 逐字校验（反向改文案即红） |
| 结果进条目 | `app/tests/editor_result.rs`（2 条 fetch 断言） | 事实原样落到 `ResultEntry.fetch` |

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
