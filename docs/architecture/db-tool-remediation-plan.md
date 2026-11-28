# 数据库管理工具修正计划（Remediation Plan）

> **基线**：`main` @ `9f7ef1e0`（2026-11-28）。**证据**：`docs/analysis/2026-11-28-数据库连接与驱动全面审计.md`；
> 定稿口径：`docs/architecture/editor/fetch-contract.md`、`docs/architecture/connection/link-contract.md`。
> **本文只做编排**：每刀为什么做、改哪些文件、怎么验收、坏了怎么退。规模用 S/M/L，不给天数（没有实测数据就不编工期）。

## 0. 一句话

现在最该做的**不是**取数优化，而是把执行层三件"看起来有、实际没有"的事补成真的：**事务不串连接、取消要诚实、池要真存在**。这三件不修，取数方案会在一条串行连接上堵死；修完之后，取数按 B 线走，连接按 C 线走，两条线在 `Endpoint` 与插件协议处汇合。

## 1. 基线：能做什么，不能做什么

| 能力 | 现状 | 缺口 |
|---|---|---|
| 连接四种网络方式（直连/SSL/SSH/HTTP·SOCKS 代理/多跳链） | ✅ 外层化，插件自动继承 | 组合只能靠 `Chain` 档案；`verify-full` 在隧道下必败 |
| 凭据 at-rest 三档 | ✅ 完整 | in-flight 明文走 URL（`SecretRef` 协议有、宿主实现无） |
| 连接审计 | ⚠️ 语句级策略事件已落 `audit.sql` | 三开关无独立消费；无连接级事件 |
| 驱动执行（四个 native） | ⚠️ 能查、能写、能开事务 | 取消假、事务串、单连接串行、无流式原语 |
| 取数（首屏/续取/上限） | ⚠️ 能出数 | 事后截断、SQL 改写续取、类型族丢 |
| 导航（对象树/懒加载/内省） | ✅ 读路径成熟 | 对象写全缺（`Rename/Drop/Truncate` 预留未注册） |
| 属性（列/索引/约束/DDL） | ✅ 4 驱动 provider | 运行时能力位未接（只有静态规则） |
| 数据导入 | ❌ | 只有导出 |
| 驱动管理（安装/更新/回滚） | ⚠️ `install_driver` 占位 | 依赖插件安装通道 |

## 2. 五条不变量（修正期不可破）

1. **正确性优先于性能**：事务、NULL、Decimal 一旦有疑，先修再谈优化。
2. **一条结果集只有一条取数路径**：新旧并存不得超过一刀（`fetch-contract` H5）。
3. **能力位必须表态**：每个驱动对每个能力写 `verified` / `unverified` / `unsupported`，禁止留空（空 = 猜）。
4. **每刀可单独回滚**：一刀一 commit、独立分支、验证后合并删分支。
5. **不改用户 SQL**：唯一例外是明确标注的降级通道，且状态栏必须写明。

## 3. 三条主线 + 四个阶段门

```
A 线（执行正确性）  A1 事务独占 → A2 取消诚实化 → A3 真取消 → A4 池/并发 → A6 缓存 → A7 族回退
                                    │              │
B 线（取数）        B1 类型+能力位 → B2 取数策略 → B3 三档上限 → B4 原语保真 → B5 真 push → B6 窗口化 → B7 物化 → B8 window_sql 退役
                                    │                              │
C 线（连接/驱动）    C1 静默降级 → C2 凭据接线 → C3 插件 TLS → C4 Endpoint → C5 正交层 → C6 审计 → C7 驱动边界
                                     │                          │
S 线（会话共享，插在 C5 之前）  S1 会话身份键 → S2 租约结构（行为等价）→ S3 共享+引用计数 → S4 空闲回收 → S5 插件桥接线 → S6 共享审计
                                     │
D 线（产品补齐，可最后做）  D1 对象写 → D2 数据导入 → D3 运行时能力位
```

| 门 | 条件 | 解锁 |
|---|---|---|
| **G0** | A1 + A2 合并 | B1、B2 可以开工（纯声明与纯默认实现，不依赖并发） |
| **G1** | B4（原语保真）完成 | 允许动 B6（去矩阵化）；**B6 之前不允许** |
| **G2** | A3 + B5 完成 | 允许 B7（边取边落）与 B8（退役旧路径） |
| **G3** | C2 + C3 完成 | 允许 C4（`Endpoint` 一次改签名） |
| **G4** | C4 + C5 完成 | 允许 C6（审计要能看见层） |
| **G5** | S3（会话共享 + 引用计数）完成 | 允许 C5（`Forward` 层要挂在稳定的会话注册表上，不能在即将被重写的 `TunnelRegistry` 上建层） |
| **G6** | S2 完成 | 允许 S3/S5（租约结构定形前不许接插件桥） |

> 顺序硬约束：**B6 必须晚于 B4**（否则失真被固化进新架构）；**B7 必须晚于 A4**（否则"边取边落"撞单连接）；**B8 必须晚于 B5**（否则退役后没有替代路径）。

## 4. 主线 A · 执行正确性（先做，独立可并行）

| 刀 | 内容 | 改哪里 | 验收 | 规模 |
|---|---|---|---|---|
| **A1** | 事务期独占连接：PG `begin_transaction` 持锁到 commit/rollback（或事务期专用连接）；DuckDB/SQLite 同构核对 | `native/postgres_native.rs:744-760`、`duckdb.rs:699-716`、`sqlite.rs` 事务段 | 用例：事务未提交时另开查询 → **阻塞**而非混入；rollback 后另一路径写入不丢；`SELECT` 能看到"连接忙"而不是脏读 | M |
| **A2** | 取消诚实化：`FetchCaps.control.cancel=false`；文案改"已放弃等待（服务端可能仍在执行）"；令牌 `conn_key` → `request_id` | `engine/src/services/sql_service.rs:1250/1267`；结果面板状态文案 | 取消 A 不影响 B；文案矩阵用例；连点两次取消不互杀 | S |
| **A3** | 真取消（按驱动）：PG `CancelToken`、MySQL 另一连接 `KILL QUERY`、SQLite `InterruptHandle`、DuckDB `interrupt()` | 四个 native 的 `query_with_cancel` | `pg_stat_activity` / `SHOW PROCESSLIST` 在取消后消失；DuckDB `interrupt` 后 `Rows::next` 返回错误而非静默 | M |
| **A4** | 池与并发决策：`pool_size` **要么接线要么从 UI 移除**；`StandardPool` 死码二选一（接线或删除） | `registry/config.rs:47`、`connection_service/runtime.rs:729`、`standard_pool.rs` | 高级页无"配了无效"项；`pool_status()` 反映真实连接数 | M |
| **A5** | 两处事后截断改前置：`MAX_QUERY_ROWS`（`sql_service.rs:50/817`）与环境策略 `max_rows` 交给 `FetchPlan.first_page` | `sql_service.rs`、`policy_guard.rs` | 10 万行表只取 500 时，服务端扫描量下降（对比执行计划）；内存曲线不出现全量峰值 | M（依赖 B3） |
| **A6** | 缓存键补 `schema` + 参数摘要 + 事务标识；写后 `clear_by_connection`；否则先关 `query()` 的 `use_cache` | `engine/src/cache/query_cache.rs:26/99-104`、`sql_service.rs:952` | 同 SQL 跨 schema 不串结果；DML 后立刻查不到旧缓存 | S |
| **A7** | 族回退可见：`resolve_family` 结果透到 UI | `driver/src/router.rs:40-51`、结果/状态栏 | 插件停用时状态栏显示"由 X 替代 Y" | S |

**A1 的风险写清楚**：独占后，PG 的"全库一条连接"会从"看不见"变成"看得见"（用户会觉得变慢）。所以 A1 的验收必须同时含一条"连接占用提示"，否则这是把隐性问题变成显性抱怨。

## 5. 主线 B · 取数

| 刀 | 内容 | 改哪里 | 验收 | 规模 |
|---|---|---|---|---|
| **B1** | `fetch.rs`：`FetchCaps`（limit/transport/control 三组）/`FetchPlan`/`Applied`/`Provenance`/`Degradation`；descriptors 声明，值全 `unverified` | 新文件 `crates/driver/src/fetch.rs`、`registry/descriptors.rs` | 编译；字典测试强制每驱动表态 | S |
| **B2** | `PageSink` + `Database::execute_paged` 默认实现（一次取完、push 一页） | `traits.rs`、四个 native | 既有全绿；mock 驱动断言 push 次数与 `Flow::Stop` | S |
| **B3** | 三档上限 `first_page=500` / `page=1000` / `cap=1,000,000` + 状态栏按 `Applied` 出文案（含"受环境策略限制"取小规则） | `sql_service.rs`、`result_panel/grid/status.rs` | 文案矩阵；`has_more` 由 `Applied.exhausted` 表达（读到 n+1 行判定），不再 `rows.len()==limit` | M |
| **B4** | **原语保真三清单**（见 `fetch-contract` §5.4）：NULL 口径统一、时间微秒/时区、Decimal256 + `i128` 统计、Bytes 编码、SQLite 解码失败不再填 NULL | `shared/src/fact.rs`、`shared/src/models.rs`、`sqlite.rs:635` | 每驱动一张类型保真矩阵逐格跑；`column_stats` 对 Decimal 返回精确值；>2^53 整数求和正确 | M |
| **B5** | 真 push：PG `query_portal`、MySQL `query_iter`、sidecar `cursor_id`；DuckDB/SQLite 单次取够 n 行 | 四个 native + `plugin/src/sidecar/driver.rs` | `n=10` 只回 10 行；取够即停后服务端活动消失（A3 已修的前提下） | M–L |
| **B6** | `RowWindow` + 窗口文本缓存 + **A 档去矩阵化** + delegate 接窗口 + 消费者六项迁移 | `result_panel/store/*`、`grid/delegate.rs`、`table_impl` | RSS 不随滚动增长；渲染逐像素不回归；编辑走变更集 | L |
| **B7** | B 档 DuckDB 表 / C 档 parquet 落盘 + 重开恢复 + 全局预算 2 GiB + LRU | `result_panel/store/*`、`engine/duckdb_service.rs` | 关 tab 重开行数/列/快照一致并标"非实时"；5 槽叠加不超预算 | L |
| **B8** | `window_sql` / `execute_segment` / `SEGMENT_ROWS` 退役，统一走 `FetchOp::Next` | `sql_service.rs:88-108`、`editor/src/exec/target.rs:197` | `editor_exec_real.rs` 分段用例迁到新路径；`Applied{limit:SqlRewrite}` 不再出现在自产路径 | M |

## 6. 主线 C · 连接与驱动

| 刀 | 内容 | 改哪里 | 验收 | 规模 |
|---|---|---|---|---|
| **C1** | 静默降级修复：`(verify=true, ca=None)` 不落 `Require`，用系统信任库 `VerifyCa`；同步改固化该行为的测试 | `connection/src/url_params.rs:459-464`、`:1108-1113` | 勾"校验"不填 CA → 仍校链；旧测试期望反转 | S |
| **C2** | 凭据引用制**接线**（不是新建）：实现 `HostApiProvider::resolve_secret`（接 `shared::crypto` + 三档 vault）+ `session.open` 传 `SecretRef` + 目标结构 | `plugin/src/sidecar/host_provider.rs:12-16`、`factory.rs:110-118`、`supervisor.rs:775-784` | 插件 `params` 里搜不到明文；`resolve` 走 `secrets.read` 权限闸并留审计；插件目录无凭据文件 | S–M |
| **C3** | 插件 TLS 通道显式化：`tls` 从 `#[serde(skip)]` 改为协议字段；`structured_tls` 能力位 | `registry/config.rs:62-64`、`sidecar/driver.rs` 协议 | 插件能收到 ca/cert/verify 意图；`url_params.rs:593-598` 的"未知驱动直接返回"有替代 | S |
| **C4** | `Endpoint` + `from_endpoint`：`target`（原貌）/`dial`（改写）/`tls.server_name`/`auth(AuthRef)`/`via`/`audit`/`rewrite`；`chain.rs` 返回 `Endpoint` 而非 `(String, guards)`；4 个 native 改签名 | `connection/src/chain.rs:91`、`config.rs`、`url_params.rs:503`；四个 native 连接构造 | 隧道 + `verify-full` 同时成立（真机 PG）；`Opaque` 驱动明确拒绝建隧道 | M |
| **C5** | `Layer` 正交化：`Forward`/`Inject`/`Observe` 任意叠加；UI 三个独立开关替代互斥 enum 的档案 | `config.rs:40-54`、`connection_dialog` 连接表单、`migrations` 网络档案 | SSH + TLS 同时开；一个连接一份能力清单 | M |
| **C6** | 审计三开关分级：`operationRecord`（连接/执行/DDL）→ `sqlLog`（SQL + 参数脱敏）→ `sensitiveTableAlert`；补连接级事件（建立/断开/重连/隧道起落/凭据授予） | `policy_guard.rs:415-442`（已有 `audit.sql` 通道）、`audit` 端点、结果面板徽标 | 驱动漏报率为 0（隧道连接走 `Observe`）；每开关独立可关 | M |
| **C7** | 驱动边界收口：4 个内置=**编译期依赖冻结**；插件准入四条（`ConnectCaps`+`FetchCaps` 表态、类型矩阵、取消探针、可复现用例）；驱动管理入口（安装/更新/回滚） | `loader.rs:103-110`、`manager.rs`、`connection_dialog/driver_service.rs:50` | 新增驱动不改内核 Cargo.toml；插件驱动版本变化后能力位失效重算 | M–L |

**C2 的关键认知**（写进实现注释）：协议面早就存在——`sidecar/host.rs:38-42` 的 `SecretRef` 引用制、`:55` 的 `host.secret.resolve`、`:84` 的 `secrets.read` 权限闸；缺的只是 `host_provider.rs` 里那一个 `Unsupported`。**不要重造通道**。

## 6A. 主线 S · 会话共享与复用（插在 C5 之前）

**为什么单列一条线**：配置层的复用已经存在——`NetResource(id)` ← `NetChain(hops)` ← `DataSourceConfig.network_config_id`
（`crates/connection/src/model.rs:77`、`connection_dialog/src/services/connection_service/network.rs:130-147` 的 `two_layer_lookup`、
`resolve_network_method_with_project` 运行时解析）。缺的是**运行时**：`TunnelRegistry` 是 `HashMap<conn_id, Vec<TunnelGuard>>`
（`connection/src/chain.rs:26-28`），`TunnelGuard` 是所有权式（`connector/mod.rs:71-82`，drop 即关），
`SshTunnelConnector` 每连接新建一条 russh 会话 → **N 个连接 = N 条 SSH 会话**。
插件侧的申请通道也已设计好（`sidecar/host.rs:335-365` 的 `SshOpenTunnelParams{ssh_connection_id, remote_host, remote_port, local_port, idle_secs}`
+ 权限 `host.ssh_tunnel`），只是 `DefaultHostProvider::ssh_open_tunnel` 返回 `Unsupported`（`host.rs:458-466`）。

对齐结论：**共享键必须能从配置 id 反解**（插件手里只有 id）；**凭据指纹必须进键**（不同凭据绝不共享会话）；
**本地端口一旦分配不再变**（listener 常驻、后端通道热替换，这样会话失效重连时 `Endpoint.dial` 不变）。

| 刀 | 内容 | 改哪里 | 验收 | 规模 |
|---|---|---|---|---|
| **S1** | 会话身份键：`SessionKey` + `auth_fingerprint`（规范化：kind/host/port/username/凭据指纹/host_key_check），纯函数不改行为 | 新 `connection/src/session_key.rs` | 同资源同凭据 → 同键；换凭据/端口/`host_key_check` → 不同键；同 host 不同 `auth_config_id` 必须不同键 | S |
| **S2** | 租约结构：`ShareableSession{key, handle, forwards, refs}` / `ForwardLease{local_port, guard, refs}` / `Lease`（RAII）；`TunnelRegistry` 改双层表（`conn_id → Lease` 一对一，**不共享**，行为等价） | `connection/src/chain.rs:26-79`、`connector/{mod,ssh}.rs` | 现有 16 个集成靶 + `chain.rs` 5 条测试全绿，行为零差异；`take()`/`count()`/`clear()` 签名不变 | M |
| **S3** | 开共享 + 引用计数：同 `SessionKey` 只建一条 SSH；`refs` 归零才关会话；`ForwardKey(remote_host,remote_port)` 同目标复用一个本地端口 | `chain.rs`、`connector/ssh.rs:142` 起 | 两条连接同 key → 会话数 1、`refs=2`；关一条 → 会话在；关两条 → 会话关；两条连接同 key 的 `local_port` 相同 | M |
| **S4** | 空闲回收：后台 reaper（60s 一跳），`refs==0 && idle > idle_secs` 才关；连接级租约不参与回收 | `chain.rs`、`plugin/src/sidecar/host.rs:355` 的默认值 | `idle_secs=1` → 释放后 2s 内会话被回收；仍被持有 → 不回收 | S |
| **S5** | 插件桥接线：`DefaultHostProvider::ssh_open_tunnel` → 解析 `NetResource`（kind=ssh）→ `acquire_session` + `acquire_forward` → 返回 `session_ref`/`local_port`；凭据不出宿主 | `plugin/src/sidecar/host_provider.rs:73` 起 | 合法 id → 返回端口；未知 id → `Rejected`；无 `host.ssh_tunnel` → `PermissionDenied`；插件拿不到任何凭据字段 | M |
| **S6** | 共享审计：`acquire/reuse/release/failover` 四事件（谁借了哪条会话、复用了几次），为 C6 消费 | `chain.rs` + `policy_guard.rs` 审计通道 | 每开关独立可关；驱动漏报率为 0 | S |

**S 线的三条硬约束**：

1. **不许把共享做进 `ConnectionMethod`**。共享是执行策略，不是配置语义；配置仍是"一条连接一份 `ConnectionMethod`"。
2. **端口稳定性优先于会话复用率**。宁可少复用一条会话，也不许为了复用而让已连的库换端口（换端口 = URL 变 = 上层重算）。
3. **`auth_fingerprint` 缺失时必须独占**（算不出指纹就退化为"每连接一条"，不得猜）。

**与 DBeaver 的差异（实现依据，不是评价）**：

| 维度 | DBeaver | 本方案 |
|---|---|---|
| 共享键 | `SSHHostConfiguration`（值，auth 参与 equals，`AbstractSessionController.java:49/219-224`） | `SessionKey`（资源 id 反解 + 凭据指纹） |
| 转发复用 | `(local,remote)` + `usages` 计数（`:411-415/484-495`） | `(remote_host,remote_port)` + `refs` |
| 配置复用 | `DBWNetworkProfile` 内联 handler 列表（`DBWNetworkProfile.java:61`） | 资源 → 链 → 连接三层引用（已有） |
| 跨进程复用 | 无（同 JVM） | `host.ssh.open_tunnel`（sidecar 只拿端口） |
| 凭据可见性 | 进程内共享 | 插件只见 `local_port` |
| 端口稳定性 | `invalidate` 时换端口（`:288-296`） | listener 常驻，后端通道热替换 |

**已知风险（写进 S3 的实现注释）**：会话共享是单点——一条 SSH 断，N 个连接同时断。缓解：会话级健康检查 + 整组重连 + S6 审计可见"谁在共用"。

## 7. 主线 D · 产品补齐（最后做，含产品决策）

| 刀 | 内容 | 前置 | 规模 |
|---|---|---|---|
| **D1** | 对象写：`Rename/Drop/Truncate` 从预留位注册为动作（`nav/capability.rs:37-40`），加二次确认 + 影响行数预估 + 撤销窗口 | 权限模型（谁能写）+ 审计（C6） | L |
| **D2** | 数据导入（CSV/Excel → 表）：列映射、类型推断、批量 insert、失败行隔离 | B4（类型保真） | L |
| **D3** | 导航运行时能力位：`nav/capability.rs:5-8` 的"运行时实测位"经 `MetadataService` 桥接 `supports_*` | 无 | M |

D 线是"像 DBeaver 的工程级"最直接的部分，但它**不影响正确性**，所以排在 A/B/C 之后。D1 尤其要先有产品结论：这个工具是"查询分析器"还是"IDE 式对象管理"。

## 8. 每刀的完成定义（DoD）

一刀算完成，必须五件齐：

1. **代码 + 单测**：`cargo test -p <改动的 crate>`（注意根 `Cargo.toml:37` `default-members = ["crates/app"]`，裸 `cargo test` 不覆盖其他 crate）；
2. **真机用例**：涉及驱动的刀必须在 `crates/workbench/tests/` 或 `.rds/tmp/` 留下可复现记录（探针结论进 `Acceptance::verified`）；
3. **契约同步**：改到 `fetch-contract` / `link-contract` 的对应小节，不许"代码改了文档没改"；
4. **能力位表态**：新能力要么 `verified` + 证据，要么 `unverified`，禁止留空；
5. **回滚点**：feature flag 或单 commit 可 revert；分支合并后删除分支。

建议提交粒度：`fix(driver): 事务期独占连接（A1）` / `feat(fetch): FetchCaps 声明（B1）` / `fix(connection): verify 勾选不再静默降级（C1）`。

## 9. 探针归属（谁先要，谁先跑）

| 探针 | 归属刀 | 判定 |
|---|---|---|
| PG `CancelToken` 是否真停 | A3 | `pg_stat_activity` 消失 = 真 |
| MySQL 另一连接 `KILL QUERY` 可行性 | A3 | 需要独立连接池，验证权限 |
| SQLite `InterruptHandle` / DuckDB `interrupt()` 在 `spawn_blocking` 中的效果 | A3 | 中断后 `next` 报错 = 真 |
| 单连接下"首屏 500 + 后台落盘"吞吐 | A4 | 量化串行代价，决定是否必须多连接 |
| `window_sql` 分段在 `ORDER BY` 不稳时的重复/丢行率 | B8 | 决定 UI 提示强度 |

## 10. 风险与回滚

| 风险 | 触发刀 | 缓解 |
|---|---|---|
| 事务独占后"变慢"的体感 | A1 | 同步加"连接忙"提示；先量后调（A4 决定是否加连接） |
| 类型族扩张波及序列化/测试 | B4 | 两步走：先加族不删旧，再切消费者；`FactFrame` 不进跨进程契约这条不破 |
| `Endpoint` 改签名面大 | C4 | 双轨一个版本：保留旧 `(String, guards)` 路径，新路径并行，下个版本删旧 |
| 去掉 `pool_size` 引起"功能缩水"观感 | A4 | UI 文案改为"连接数由驱动自动管理"，不留空控件 |
| 去矩阵化导致一半读窗口一半读矩阵 | B6 | 严格按 §5.3 六项依次迁，每项单独 commit |

## 11. 明确不做（沿用既有拍板）

- 不做全量流式拉入到 Rust 堆（dbdelve 路线）；表档不随机读回 Rust 堆；
- 渲染路径不读 `FactFrame`、不逐格查 DuckDB；事实档不落盘、不进跨进程 JSON 契约；
- 内核不直连 JDBC/ODBC（T4），由 T3 插件承接；
- 不把 `SELECT * FROM (Q) LIMIT n` 作为**新增**正式路径（存量 `window_sql` 是退役对象，不是方案）；
- 不承诺"凭据不出内核"；不做内核 MITM 代理。

## 12. 与既有文档关系

| 文档 | 关系 |
|---|---|
| `docs/analysis/2026-11-28-数据库连接与驱动全面审计.md` | 本计划的证据来源（缺陷编号 A/C 与 D5–D7 对应） |
| `docs/architecture/editor/fetch-contract.md` | B 线的类型与契约定义（§3–§5、§9 H1–H18） |
| `docs/architecture/connection/link-contract.md` | C 线的 `Endpoint`/`ConnectCaps`/凭据/审计（§2–§7） |
| `docs/architecture/connection/connection-dev-plan.md` | 连接模块的历史排期，本计划只做修正与收口，不重排它 |
| `docs/analysis/结果集数据流-事实层显示层分离方案.md` | A/B/C 档与双产物的上游拍板 |

## 13. 进度（截至 C7c 收口）

A 线 12 刀 + B 线 11 刀已合并进 `main`，每刀独立分支、独立测试、反向验证后 ff 合并（分支已删）。
下表只记「落地了什么、证据在哪」，不回述计划原文。

| 刀 | 落地内容 | 证据 |
|---|---|---|
| A1（3 刀） | 事务期独占连接：PG `OwnedMutexGuard::take()`；DuckDB/SQLite 独立 `tx_gate` + `tx_leaked` 自愈 | `duckdb_transaction_exclusive` 3 / `pg_transaction_exclusive` 2 / `sqlite_transaction_exclusive` 4 |
| A2（2 刀） | 取消令牌改 `request_id → (ConnId, Token)`；`CANCELLED_BY_CLIENT_REASON` 常量 | `cancel_reason_honesty` 2 |
| A3（3 刀） | 真取消：PG `cancel_query`、MySQL 另开连接 `KILL QUERY`、SQLite/DuckDB `InterruptHandle` | `pg_cancel_real` 1 / `mysql_cancel_real` 1 / `local_driver_cancel` 2 |
| A4（2 刀） | `pool_status()` 不再说谎（PG `try_lock`、MySQL pool metrics）；删死配置 `pool_size` | `pool_status_truth` 2 |
| A6 | 缓存键含 schema、写后失效、事务内不读缓存；顺带修 A1 遗留的 `ping()` 死锁 | `rds-engine --lib` 359 |
| A7 | 族回退显式化：`normalize_family()` 别名表 + `DriverResolution{requested, resolved}` | `driver_fallback` 落审计 |
| B1 | `fetch.rs`：`LimitImpl`/`CancelMode`/`Transport`/`Control`/`FetchCaps`/`FetchLimits`/`FetchOp`/`Applied`/`PageSink`；能力表按 `driver_id` 静态索引 | `rds-driver --lib` 112 |
| B2 | `Database::execute_paged` 默认实现（一次取完、恰好推一页） | `execute_paged_default_tests` 4 |
| B4（6 刀） | 原语保真：SQLite 形状判类型、时间/BLOB 口径归一、`i128` 统计、DuckDB 两遍转换、MySQL DECIMAL/UBIGINT/BINARY、PG `timetz`/`money`/`bit` | `sqlite_mixed_column_fidelity` 4 / `value_fidelity` 8 / `type_fidelity_matrix` 5 / `type_fidelity_remote` 8 |
| B5（4 刀） | 真 push：PG `bind`+`query_portal`（`ServerSide`）、SQLite/MySQL/DuckDB 读到 n+1 即停（`ClientSideStop`） | `pg_paged_fetch` 7 / `sqlite_paged_fetch` 5 / `mysql_paged_fetch` 6 / `duckdb_paged_fetch` 6 |
| C1 | `verify_server_cert` 成为唯一真源：勾了校验无 CA 也派 `VerifyCa`（用系统信任库）；反方向给 CA 不勾校验只 `warn` | `rds-connection --lib` 104 / `rds-connection-dialog --lib` 88 |
| C2a | `host.secret.resolve` 宿主侧接线：`SecretStore` trait + `AuthConfigSecretStore`（读全局库 `auth_configs`，ref 词汇 `kss://auth/<id>/<field>`）+ `PluginRuntimeLoop::with_secret_store` + 生产装配 + `plugin_secret` 审计（只记 ref/字节数）；未注入后端仍 `Unsupported` | `rds-plugin --lib` 259（含 3 条新增）/ `--tests` 25 靶全绿 |
| C3a | 插件 TLS 通道显式化：`sidecar/tls_intent.rs`（`params.tls = {mode, verify_chain, verify_hostname, require_encryption, ca, cert, key}`，词汇同 `SslMode::as_str()`）+ `factory::session_params` 唯一注入点 + `driver.describe` 后按 `structured_tls` 核对（要求校验而驱动没声明 → 关会话并 `ConnectionError::Tls` 拒绝） | `rds-plugin --lib` 268（含 9 条新增）/ `--tests` 25 靶全绿 |
| C4a | `connection::config::Endpoint{target,dial,server_name}`（判据：host 变了才算改写；直连 `server_name=None`）+ `chain::apply_network_method_endpoint` + `DriverConnectionConfig.server_name`（进 serde，插件从 `session.open params` 拿）+ PG `DomainTlsConnector`（`cert_domain()` 决定证书名，握手流复用 crate 的 `TlsConnector`/`TlsStream`；取消短连接同一层覆盖）+ 入口主路径/test_connection/`create_database` 接线 | `rds-connection --lib` 107（+3）/ `rds-driver --lib` 115（+3）/ 真机 PG 自签证书（SAN=db.prod.example.com、`ssl=on`）：带覆盖成功、不带覆盖被拒（`crates/driver/tests/pg_tls_server_name.rs` 2 条） |
| C4b | MySQL 侧同一件事：`mysql_async_ssl_opts(req, server_name)` 用官方覆盖点 `with_danger_tls_hostname_override`（`opts/mod.rs:303-313`）+ `MySqlNativeDatabase::new_with_tls_server_name` + 工厂接线；并固化"族 id ≠ 实现 id"这条跨层结论（族 id 注入 → `sslmode=verify-full` → tokio-postgres `invalid connection string`；实现 id 注入 → `sslmode=require` → 连得上） | `rds-driver --lib` 116（+1）/ 真机 PG 第 3 条口径证据测试 |
| C4c | 入口按**实现 id** 选 SSL 词汇：`ssl_vocabulary_driver` 用 `resolve_with_report().resolved`，注册表未初始化时回落族 id；`create_connection` 与 `test_connection` 两个调用点同改 | `rds-connection-dialog --lib` 89（+1）；反向验证（退回族 id → `postgres` vs `postgres_native` 红） |
| C7a | 连接能力成表：`capability::ConnectCaps{endpoint_shape, tls_server_name, structured_tls}` + `CONNECT_CAPABILITY_TABLE`（四个内置逐行表态，MySQL 因只有单测故 `unverified`）+ `connect_caps_for`；放在能力表而非 `DriverDescriptor`（守 `descriptors.rs` 头部约定） | `rds-driver --lib` 119（+3）；反向验证两条（sqlite 声明 TLS / 两表驱动集合漂移 各红） |
| C7b | 入口守门 `router::ensure_server_name_is_usable`：驱动明确不支持 → `CONN_TLS` 拒建；未表态（插件）→ 放行 + warn；**两条建连通道同门**（`DataSourceRouter::route` + `engine::connection_probe::test_connection`） | `rds-driver --lib` 123（+4）/ `rds-engine --lib connection_probe` 3；反向验证（去掉守门后 sqlite 带 `server_name` 真连上，"连接成功 · 2 ms"） |
| C7c | 边界把门：`builtin_registry_is_exactly_the_four_kernel_drivers` 断言内核注册集合**恰好** `{sqlite, duckdb, mysql_native, postgres_native}`，且族 id `mysql`/`postgres`/`postgresql` 不在其中 | `rds-driver --lib` 124（+1）；反向验证（`ids.push("surprise_extra")` 立即红并打印 left/right） |

**C4 已收口（C4c 随 settings 修复合入）**：

1. 入口接线已落地：`ssl_vocabulary_driver` 取 `resolve_with_report().resolved`，两个调用点同改（C4c）。
   它此前被工作区里别人在途的 `crates/settings` 半成品（`E0432`）挡住，settings 修复后单独成刀提交。
2. `auth(AuthRef)` / `via` / `audit` 字段仍未进 `Endpoint`：C4 只做 `target`/`dial`/`server_name`
   三件（隧道 + `verify-full` 成立的最小闭环）。`AuthRef` 与审计归 C5/C6。

**B4/B5 未闭合的三处**（不并入 B 线余刀，需先拍板）：

1. `FetchLimits` 三档（首屏 500）尚未接线到 `SqlService`（现状一次取 10_000 行）——改它会同时影响导出/洞察，属产品口径，即原计划的 **B3**。
2. Decimal 类型族未进 `FactKind`；DuckDB `Decimal` 在 crate API 封死（width/scale 私有）无法落 `Decimal128`，两库口径无法统一。
3. NULL 口径：结果集矩阵把 NULL 固化成字符串 `"NULL"`，而表数据预览走 `Option`；属渲染/导出契约改造。

> G2 门（A3 + B5 完成）**已满足**，B7（边取边落）/B8（`window_sql` 退役）可以开工；G1 门（B4）名义满足，B6 可开工。

**C2 拆两半的原因（外部门）**：`session.open` 的 `params` 由 `sidecar/factory.rs:113` 的 `serde_json::to_value(&config)` 生成，`DriverConnectionConfig.password` 必然在里面。插件驱动装在 `.rds/plugins/<package_id>`，源码不在本仓库（Oracle / SQL Server / JDBC / ODBC 已存档），**从这里移除明文会让存量驱动当场连不上**。所以 C2a 先把通道打通并留审计，C2b（`session.open` 双轨：`secret_ref` + 明文并存一个版本，插件侧改用 `resolve` 后再删明文）必须等插件侧同步。G3 门仍以 C2b + C3 计。

**S 线进度**：§6A 已落盘（计划层），代码从 **S1** 开始。S1 之前不碰 `TunnelRegistry`，因为 S2 会成为 C5 的底座（见 G5 门）。

