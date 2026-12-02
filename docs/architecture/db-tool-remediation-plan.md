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
| 导航（对象树/懒加载/内省） | ✅ 读路径成熟 | 对象写：Drop/Truncate 已注册（B6 staged）、Rename 已注册菜单入口（`c38d0bca`）；仍缺导入 / 二次确认增强 |
| 属性（列/索引/约束/DDL） | ✅ 4 驱动 provider | 运行时能力位未接（只有静态规则） |
| 数据导入 | ❌ | 只有导出 |
| 驱动管理（安装/更新/回滚） | ⚠️ `install_driver` 占位 | 依赖插件安装通道 |

## 2. 五条不变量（修正期不可破）

1. **正确性优先于性能**：事务、NULL、Decimal 一旦有疑，先修再谈优化。
2. **一条结果集只有一条取数路径**：新旧并存不得超过一刀（`fetch-contract` H5）。
3. **能力位必须表态**：每个驱动对每个能力写 `verified` / `unverified` / `unsupported`，禁止留空（空 = 猜）。
4. **每刀可单独回滚**：一刀一 commit、独立分支、验证后合并删分支。
5. **不改用户 SQL**：唯一例外是明确标注的降级通道，且状态栏必须写明。

## 3. 四条主线 + 六个阶段门

```
A 线（执行正确性）  A1 事务独占 → A2 取消诚实化 → A3 真取消 → A4 池/并发 → A6 缓存 → A7 族回退
                                    │              │
B 线（取数）        B1 类型+能力位 → B2 取数策略 → B3 三档上限 → B4 原语保真 → B5 真 push → B6 窗口化 → B7 物化 → B8 window_sql 退役
                                    │                              │
C 线（连接/驱动）    C1 静默降级 → C2 凭据接线 → C3 插件 TLS → C4 Endpoint → C5 正交层 → C6 审计 → C7 驱动边界
                                     │                          │
S 线（会话共享，插在 C5 之前）  S1 会话身份键 → S2 租约结构（行为等价）→ S3a 隧道池 → S3b 真共享验证 → S3c 会话句柄 → S3d 会话池（多转发）→ S4 空闲回收 → S6 审计 → S5a 协议面 → S5b 桥接本体 → S5c 生产配置源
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
| **G5** | S3a–S3d（隧道池 + 会话池 + 多转发）完成 | 允许 C5（`Forward` 层要挂在稳定的会话注册表上，不能在即将被重写的 `TunnelRegistry` 上建层） |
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
| **A7** | 族回退可见：`resolve_family` 结果透到 UI —— **已落 `a2d6abc1`，落点是连接属性面板**：`ConnectionInfo.driver_id`（意图）与 `actual_driver_id`（运行时事实）分排两行，回退时加「驱动回退 · 由 X 替代 Y」 | `driver/src/router.rs:40-51`、`database/src/property_panel.rs`（`driver_truth_rows` / `insert_driver_truth`） | 插件停用时属性面板显示"由 X 替代 Y"（状态栏徽标仍未接，见本节末注） | S |

**A1 的风险写清楚**：独占后，PG 的"全库一条连接"会从"看不见"变成"看得见"（用户会觉得变慢）。所以 A1 的验收必须同时含一条"连接占用提示"，否则这是把隐性问题变成显性抱怨。

**A7 的落点为什么不是状态栏**：状态栏只持有编辑器会话的显示标签，没有连接 id → 连接信息；而属性面板的加载链路本来就带着 `conn_id`，`load_properties` 里已经取过一次 `ConnectionInfo`（同一次 await，零额外 RPC）。真值行放在 provider 分派之后统一插，四个连接 provider 与 fallback 共用一处，不改 provider 契约。语义是"宁缺不谎报"：`actual_driver_id` 为空（没建过连）就一行都不出——不拿用户配置冒充运行时事实；配置 == 实际也不加行，避免与已有「驱动」行重复。状态栏若要显示，复用 `driver_truth_rows` 即可，前提是先给状态栏补连接 id 的绑定。

## 5. 主线 B · 取数

| 刀 | 内容 | 改哪里 | 验收 | 规模 |
|---|---|---|---|---|
| **B1** | `fetch.rs`：`FetchCaps`（limit/transport/control 三组）/`FetchPlan`/`Applied`/`Provenance`/`Degradation`；descriptors 声明，值全 `unverified` | 新文件 `crates/driver/src/fetch.rs`、`registry/descriptors.rs` | 编译；字典测试强制每驱动表态 | S |
| **B2** | `PageSink` + `Database::execute_paged` 默认实现（一次取完、push 一页） | `traits.rs`、四个 native | 既有全绿；mock 驱动断言 push 次数与 `Flow::Stop` | S |
| **B3** | 三档上限 `first_page=500` / `page=1000` / `cap=1,000,000` + 状态栏按 `Applied` 出文案（含"受环境策略限制"取小规则） | `sql_service.rs`、`result_panel/grid/status.rs` | 文案矩阵；`has_more` 由 `Applied.exhausted` 表达（读到 n+1 行判定），不再 `rows.len()==limit` | M |
| **B3 状态** | **引擎侧与接线已落**（第六轮，见 §15）：常量在 driver（**500 / 500**，2026-12-01 口径）、`fetch_exec` 逐页消费、`SqlExecuteResult.applied` 进产品路径、`has_more` 语义统一为"还有更多没取"；**刀 F（`c91ecf15`）**把「直接获取所有结果集」做成设置项（`result_panel.fetch_all`）并接进宿主网关（`cap = None`）。**刀 G（`56af331b`）**把"续取可能漂移"记成事实（`Applied.consistency`：`Moving`/`Stable`，两页以上必 `Moving`）。**UI 侧文案未做**（结果集窗口化 B6 一并处理，按用户口径冻结） | — | — | — |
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
插件侧的申请通道也已设计好（`sidecar/host.rs` 的 `SshOpenTunnelParams{ssh_connection_id, remote_host, remote_port, local_port}`
+ 权限 `host.ssh_tunnel`），当时 `DefaultHostProvider::ssh_open_tunnel` 返回 `Unsupported`；**现已由 S5b 落地**
（`PluginTunnelHost` 接 `open_ssh_forward_for`，与数据库连接同一池同一键）。

对齐结论：**共享键必须能从配置 id 反解**（插件手里只有 id）；**凭据指纹必须进键**（不同凭据绝不共享会话）；
**本地端口一旦分配不再变**（listener 常驻、后端通道热替换，这样会话失效重连时 `Endpoint.dial` 不变）。

| 刀 | 内容 | 改哪里 | 验收 | 规模 |
|---|---|---|---|---|
| **S1** ✅ | 会话身份键：`SessionKey` + `auth_digest`（规范化：kind/host/port/username/凭据指纹/host_key_check），纯函数不改行为 | 新 `connection/src/session_key.rs` | 同资源同凭据 → 同键；换凭据/端口/`host_key_check` → 不同键；空凭据 → `None`（强制独占） | S |
| **S2** ✅ | 租约结构：`TunnelLease`（`Arc<TunnelLeaseInner>`，`_guard` 放 Arc 内，最后一个引用 drop 才关监听）；`TunnelRegistry` 表项改 `Vec<TunnelLease>`，**仍不共享**，行为等价 | `connection/src/chain.rs`、`connector/{mod,ssh}.rs` | 现有集成靶 + `chain.rs` 测试全绿，行为零差异；`insert/take/count/clear` 语义不变 | M |
| **S3a** ✅ | 隧道池：`TunnelShareKey{session, remote_host, remote_port}` + `TunnelPool`（`Weak<TunnelLeaseInner>`，不自持强引用）+ `acquire/publish/unpublish_if_same`；探测路径传 `None`（对齐 DBeaver"测试连接不共享"） | `chain.rs`、`engine/src/connection_manager.rs` | 同键命中复用；探测不复用 | M |
| **S3b** ✅ | 真共享验证（in-process russh 服务端 + 回环 echo）；**修两个真 bug**：`establish_ssh_tunnel` 未查 `AuthResult::success()`、accept 闭包 `fwd.lock().await` guard 跨整条桥接持有导致第二个连接永久阻塞 | `connector/ssh.rs`、新 `connection/tests/ssh_tunnel_share.rs` | 两连接同目标 → 同一端口、握手 1 次、双向往返 | M |
| **S3c** ✅ | 会话句柄抽层：`SshSessionHandle` + `connect_ssh_session` / `open_ssh_forward` 两层拆分，`establish_ssh_tunnel` 退为薄包装 | `connector/ssh.rs` | 原有行为不变 | S |
| **S3d** ✅ | 会话池：`SharedSshSession` + `TunnelPool` 第二张表（`acquire_session/publish_session/unpublish_session_if_same`）；**一条 SSH 会话上开多个转发** | `chain.rs` | 不同 remote 目标 → 两端口但 `handshakes==1`、`session_count==1` | M |
| **S4** ✅ | 空闲回收：`last_used: AtomicU64` + `reap_idle` + 后台 reaper（60s 一跳，`TUNNEL_IDLE_SECS=600`）；`ConnectionManager::Drop` abort | `chain.rs`、`engine/src/connection_manager.rs` | 过期未用 → 回收并摘池；仍被持有 → 不回收 | S |
| **S5a** ✅ | 协议面第八方法 `host.ssh.close_tunnel`（幂等）+ `HostSshTunnel` trait + `HostApiProvider` 默认 Unsupported + `PluginManager::with_ssh_tunnel` / `set_ssh_tunnel` | `plugin/src/sidecar/{host,host_provider,runtime}.rs`、`manager.rs` | 无设施 → Unsupported；注入 → 委托；两个隧道方法走 `spawn_blocking`（worker 上 block_on 会 panic，测试证明不 panic） | M |
| **S5b** ✅ | 桥接本体：`open_ssh_forward_for`（与连接主路径同池同键同审计）+ `sidecar/tunnel_host.rs` 的 `PluginTunnelHost`（`SshConfigSource` 缺口 trait、`session_ref = sht://plugin/...`、幂等 close、`registry` 持有租约） | `connection/src/chain.rs`、新 `plugin/src/sidecar/tunnel_host.rs` | 插件与连接同端口（`is_same_tunnel`）、握手 1 次、插件先还不影响连接、全释放池自清且端口关闭 | M |
| **S5c** ✅ | 生产 `SshConfigSource`：`ProjectNetworkSshSource`（`Handle::block_on(resolve_network_method_with_project)`，只接受 `ConnectionMethod::Ssh`）+ `install(manager)` → `plugin::set_ssh_tunnel` | 新 `workbench/src/services/plugin_tunnel.rs` | 命中解析 / 非 SSH 拒绝 / 缺失档案报错；`workbench --lib` 231 | S |
| **S6** ✅ | 共享审计：`TunnelAuditEvent` 七事件（`session.created/reused/closed`、`forward.created/reused/released`、`pool.reaped`）+ 键序稳定的 `describe()`，`target: "tunnel_audit"` | `chain.rs`、`engine/src/connection_manager.rs` | 事件形状逐字稳定（测试固化）；`forward.released` 只在最后一个引用时发 | S |

**与初版计划的偏差（实证后调整，非缩水）**：

1. S3 拆成 S3a/S3b/S3c/S3d：先建池（a）、再用真 SSH 服务端证伪（b，当场抓出两个潜伏 bug）、
   再把会话与转发分层（c）、最后才让一条会话承载多个转发（d）。合成一刀会让"池命中"与
   "会话可共享"两个不同失败模式混在一条测试里。
2. S6 提前落在 S4/S5 之前：审计是 S4（回收）与 S5（跨进程复用）的观测前提，先有事件再谈策略。
3. S5 拆成 S5a/S5b/S5c：协议面（a）、桥接本体（b）、生产配置源（c）分属三个 crate 的依赖层
   （plugin / plugin+connection / workbench），合刀会逼 plugin 反向依赖服务层。
4. `ShareableSession` 这个名字未采用：S2/S3d 里它是 `TunnelLeaseInner` + `SharedSshSession`，
   租约是 `TunnelLease`（`Arc` 计数由 Rust 所有权承担，不再手写 `refs` 字段）。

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

**待产品拍板的三问（不阻塞代码，阻塞 UI 文案与默认值）**：

| # | 问题 | 建议 | 现状 |
|---|---|---|---|
| Q1 | 共享默认开还是关 | 默认开 + 每连接"独占"开关；连接详情显示"此隧道被 N 个连接共用" | 代码按"可共享"实现，无开关 |
| Q2 | 插件 SSH 两条路线分工 | 默认只给反向 `host.ssh.open_tunnel`（省资源、凭据不出宿主）；`x.ssh.*` 仅在插件自管 SSH 场景开放，manifest 互斥声明 | 只落了反向路线（S5a–S5c） |
| Q3 | 会话失效策略 | 整组重连 + 本地端口常驻（S4 只做"摘池、不强杀"） | 无整组重连，无健康检查 |

## 7. 主线 D · 产品补齐（最后做，含产品决策）

| 刀 | 内容 | 前置 | 规模 |
|---|---|---|---|
| **D1** | 对象写：`Rename` **已落地**（`c38d0bca`：菜单项 + `NavOp::Rename` 表/视图能力位，与 `F2` 共用 `begin_object_rename`）；`Drop/Truncate` 走 B6 staged。仍欠：二次确认文案统一 + 影响行数预估 + 撤销窗口 | 权限模型（谁能写）+ 审计（C6） | L（余项）/ S（已落部分） |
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

## 13. 进度（截至 C7/S5 收口，2026-11-29）

A 线 12 刀 + B 线 11 刀已合并进 `main`，每刀独立分支、独立测试、反向验证后 ff 合并（分支已删）。
下表只记「落地了什么、证据在哪」，不回述计划原文。

| 刀 | 落地内容 | 证据 |
|---|---|---|
| A1（3 刀） | 事务期独占连接：PG `OwnedMutexGuard::take()`；DuckDB/SQLite 独立 `tx_gate` + `tx_leaked` 自愈 | `duckdb_transaction_exclusive` 3 / `pg_transaction_exclusive` 2 / `sqlite_transaction_exclusive` 4 |
| A2（2 刀） | 取消令牌改 `request_id → (ConnId, Token)`；`CANCELLED_BY_CLIENT_REASON` 常量 | `cancel_reason_honesty` 2 |
| A3（3 刀） | 真取消：PG `cancel_query`、MySQL 另开连接 `KILL QUERY`、SQLite/DuckDB `InterruptHandle` | `pg_cancel_real` 1 / `mysql_cancel_real` 1 / `local_driver_cancel` 2 |
| A4（2 刀） | `pool_status()` 不再说谎（PG `try_lock`、MySQL pool metrics）；删死配置 `pool_size` | `pool_status_truth` 2 |
| A6 | 缓存键含 schema、写后失效、事务内不读缓存；顺带修 A1 遗留的 `ping()` 死锁 | `rds-engine --lib` 359 |
| A7 `a2d6abc1` | 族回退透到 UI：`driver_truth_rows(configured, actual)`（actual 未知 / 意图已兑现 → 空；回退 → 「实际驱动」+「驱动回退 · 由 {actual} 替代 {configured}」）+ `insert_driver_truth` 插在「驱动」行后；`load_properties` 摘出两个 id，provider 与 fallback 共用一处 | `rds-database --lib` 323（+5） |
| D1（部分）`c38d0bca` | 重命名进右键菜单：`NavActionId::RenameObject`（`nav.rename-object`，Manage order 0，applies=表/视图，`destructive=false`）+ `family_ops` 给表/视图 `NavOp::Rename`（序列/例程/触发器各家不一致，不给位）+ `begin_object_rename` 与 `F2` 共用 | `rds-database --lib` 325（+2）/ `rds-workbench` 269；反向（去视图 Rename 位 → 1 红） |
| B1 | `fetch.rs`：`LimitImpl`/`CancelMode`/`Transport`/`Control`/`FetchCaps`/`FetchLimits`/`FetchOp`/`Applied`/`PageSink`；能力表按 `driver_id` 静态索引 | `rds-driver --lib` 112 |
| B2 | `Database::execute_paged` 默认实现（一次取完、恰好推一页） | `execute_paged_default_tests` 4 |
| B4（6 刀） | 原语保真：SQLite 形状判类型、时间/BLOB 口径归一、`i128` 统计、DuckDB 两遍转换、MySQL DECIMAL/UBIGINT/BINARY、PG `timetz`/`money`/`bit` | `sqlite_mixed_column_fidelity` 4 / `value_fidelity` 8 / `type_fidelity_matrix` 5 / `type_fidelity_remote` 8 |
| B5（4 刀） | 真 push：PG `bind`+`query_portal`（`ServerSide`）、SQLite/MySQL/DuckDB 读到 n+1 即停（`ClientSideStop`） | `pg_paged_fetch` 7 / `sqlite_paged_fetch` 5 / `mysql_paged_fetch` 6 / `duckdb_paged_fetch` 6 |
| B3（4 刀，第六轮） | 取数通道接线：`aef42472` `Page.columns`（表头随页，空页也有列名）→ `7f4845c4` `engine/services/fetch_exec.rs` 逐页消费（**单页额度按剩余量收窄**）+ `SqlExecuteResult.applied` → `15fd61a8` `fetch` 键 `Ready` + 四驱声明 + 与能力表双向互锁 → `0267cf8a` **档位 500 / 500 + `fetch_all`(cap=None) + 缓存旁路**（2026-12-01 拍板） | `fetch_exec` 5 / `select_goes_through_paged_channel` / `fetch_all_takes_whole_result` / `rds-driver --lib` 134→**135** / `rds-engine --lib` 407 / `rds-settings` 56 / `rds-result-panel` 539；反向四处（列名置空、绕过 paged、摘 SQLite 声明、默认档位改回 1 万）均真红 |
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

**S 线进度（已收口，2026-11-29）**：S0（`c7f5f28b` 计划层）→ S1 `5c91c230`（+ lock `0a0d7f74`）
→ S2 `9691ad28` → S3a `72b07561` → S3b `c0bdbcf6` → S3c `08c78088` → S3d `d3a7129f`
→ S4 `c758a4a3` → S6 `629f6553` → S5a `158349fe` → S5b `0bcc15fa` → S5c `a3b2f1bf`，全部 ff 合并进 `main`。

| 刀 | 落地内容 | 证据 |
|---|---|---|
| S0 | §3 加 S 线 + 门表加 **G5**（S3 完成才许 C5）/ **G6**（S2 完成才许 S3、S5）+ §6A | 本文档 §3 / §6A |
| S1 | `session_key.rs`：`SessionKind` / `SessionKey`（`String` newtype，`Hash+Eq`）/ `auth_digest`（sha256 前 8 字节 16 hex）/ `ssh_auth_identity`（`ref:<id>` 优先 → 私钥路径+passphrase 摘要 → `agent`）/ `proxy_auth_identity` / `build`；空凭据 → `None` | `rds-connection --lib` 131（13 条键测试） |
| S2 | `TunnelLease`/`TunnelLeaseInner{port,label,_guard}`（guard 在 Arc 内）+ 手写 `Clone` + `is_same_tunnel`（`Arc::ptr_eq`）+ `ref_count`；`TunnelRegistry` 表项 `Vec<TunnelLease>`；三处 API 返回 `Vec<TunnelLease>` | `rds-connection --lib` 131 / `--test tunnel_roundtrip` 6 |
| S3a | `TunnelShareKey` + `TunnelPool`（`Weak` 条目、`acquire/publish/unpublish_if_same`）+ `TunnelLeaseInner.share` 槽 + `Drop` 摘池；`ConnectionManager::tunnel_pool`；探测传 `None` | `rds-connection --lib` |
| S3b | 新 `tests/ssh_tunnel_share.rs`（in-process russh 服务端 + 回环 echo）；修 `AuthResult::success()` 未检查、accept guard 跨桥接两个 bug；桥接改手写 `wait/data` 循环 | `--test ssh_tunnel_share` 6 |
| S3c | `SshSessionHandle{handle: Arc<Mutex<Handle>>, addr, username}` + `open_direct_tcpip`；`connect_ssh_session` / `open_ssh_forward` 分层 | `--test ssh_tunnel_share` 6 |
| S3d | `SharedSshSession` + `TunnelPool.sessions` 第二表；`create_ssh_tunnel_port` 先取/建会话再开转发；异目标不共享隧道但共会话 | `--test ssh_tunnel_share`（`different_remote_targets...`：两端口 + `handshakes==1` + `session_count==1`） |
| S4 | `last_used` + `ReapStats{forwards,sessions}` + `reap_idle`；`TunnelManager` 起 `reap_tunnels_forever`（无 runtime 跳过）+ `Drop` abort | `rds-connection --lib` / `rds-engine --lib` 363 |
| S6 | `TunnelAuditEvent` 七事件 + `name()` / 键序稳定 `describe()` / `emit()`（`target: "tunnel_audit"`）；`TunnelLease::Drop` 只在最后一个引用发 `forward.released` | `rds-connection --lib` 131（`tunnel_audit_events_have_stable_shape` 逐字比对） |
| S5a | 协议面 `host.ssh.close_tunnel`（幂等）+ `HostSshTunnel` trait + `HostApiProvider` 默认 Unsupported + `DefaultHostProvider::with_ssh_tunnel` + `PluginManager` 字段/注入 + `dispatch_event` 对隧道方法走 `spawn_blocking` | `rds-plugin --lib` 275（`tunnel_methods_drive_the_engine_off_the_runtime_worker`） |
| S5b | `chain::open_ssh_forward_for`（插件与连接共池共键共审计）+ `sidecar/tunnel_host.rs`（`SshConfigSource` / `FnSshConfigSource` / `PluginTunnelHost`，`sht://plugin/...` ref、幂等 close）+ 全局 `SSH_TUNNEL` 注入 | `--test ssh_tunnel_share` 6（`open_ssh_forward_for_reuses_the_same_pool`）/ `rds-plugin --lib` 275 |
| S5c | `workbench::services::plugin_tunnel::ProjectNetworkSshSource`（网络档案 → `SshConfig`，非 SSH 拒绝、缺失报错）+ `install(manager)` → `plugin::set_ssh_tunnel` | `rds-workbench --lib` 231（+3）；反向验证放开非 SSH 分支即红 |

**事实纠正（2026-11-29）**：`plugin::init_plugin_manager` **有**调用点——
`crates/app/src/main.rs`（`init_global_system` 内，`runtime.block_on(...)`）。
此前的"S5 整条链路生产上还缺启动入口"记错了：入口一直在，缺的是**另一半**——
`plugin::set_ssh_tunnel` 是 `OnceLock`（装配只能一次），而 `P_`/`GP_` 前缀的网络档案
必须带 `project_path` 才解得开（传 `None` 直接 `Ok(None)` + warn）。启动时通常还没
打开项目，把路径冻结在装配那一刻 = 插件在项目里发起的隧道永远解析不到档案。
这条已由 C7a–C7c 闭合（见下表续作段）。

**续作（2026-11-29，S 线闭环 + C5/C6 收尾）**：

| 刀 | 落地内容 | 证据 |
|---|---|---|
| C5e | `connection_dialog::services::network_layers::validate_network_node_layers`：保存网络档案**前**跑 `LayerPlan::validate`（双隧道/双代理/TLS 后还有转发/空 host/坏端口当场拒），接在 `DataSourceService::save_network_node` 写库之前（此前只校验字段，层序写反的档案能存进库、到建连才炸） | `rds-connection-dialog --lib` 99（+8）；反向验证（`seen_inject` 判断失效 → `chain_rejects_forward_after_tls` 红） |
| C6b | `engine::services::connection_audit`：`ConnectionAuditEvent{Opened,Reopened,Closed,ConnectFailed}`，与 `audit.sql` 同表同通道（`target="audit.conn"`，不另建表）；接 `reconnect_connection` 成功/耗尽与 `close_connection`；close 路径**先读 ConnectionInfo 再 remove**（顺序写反则关闭事件永远丢）；开关只吃 `operation_record` 档 | `rds-engine --lib` 376（+6）；反向验证（`should_write` 改读 `writes_allow` → 2 红） |
| C6c | `engine::services::audit_read`：三个桶（`audit.sql`/`audit.conn`/`tunnel_audit`）读成同一形状 `AuditEventView`；`fields_lookup` **同时兼容** JSON 对象（直写通道）与 `[[k,v],…]` 数组（tracing 通道）——实测的两种落库形状，不兼容则隧道事件解析出来没有 event；`AuditQuery::to_log_query` 把 target 钉死、分页夹到 500 | `rds-engine --lib` 386（+10）；反向验证（数组分支失效 → 隧道两条红） |
| C6d | `SqlExecuteResult.audit: AuditMark{written, environment}` + `badge()`：结果侧能自己说"本条已记入审计 · 环境"，不回查日志库（避免 flush 竞态）；只有主执行路径填 `writes_allow()`，缓存命中/批处理如实 false | `rds-engine --lib` 389（+3）/ `rds-workbench --lib` 231；反向验证（`written` 门控失效 → 2 红） |
| C7a+C7b | `ProjectPathSlot`（`Arc<RwLock<Option<String>>>`）+ `ProjectNetworkSshSource::new_shared` + `install_shared`（装配一次、槽留全局）+ `set_active_project_path`；app 在 `init_plugin_manager` **之前**注入（init 内部只在"已注入"时才把设施装进管理器） | `rds-workbench --lib` 234 / `cargo check -p rds-app`；反向验证两轮（`set` 空操作 → 2 红；不登记全局槽 → 1 红） |
| C7c | 项目根变化的两个既有同步点（`view::lifecycle` 装配后 / `data_objects::collect` 面板重算时）并列调用 `sync_active_project_root`，与 `analysis_bases::sync` 同一时机 | `rds-workbench --lib` 235（+1）；反向验证（同步点不写槽 → 1 红） |

**续作（2026-11-29，审计面板一条线 C6a → C6m）**：

| 刀 | 落地内容 | 证据 |
|---|---|---|
| C6a `566827d6` | 审计三档 `AuditToggles{operation_record, sql_log, sensitive_table_alert}` + `build_audit_record`（`target=audit.sql`，`fields{conn, environment, outcome, detail}`）；**拦截不受「关日志」影响** | `rds-engine --lib`（见提交消息） |
| C6e `ffa6a7d3` | 编辑器状态栏摆出「已记入审计 · 环境」徽标（`AuditMark::badge()` 的第一个 UI 消费者） | `rds-workbench` / `rds-editor`（见提交消息） |
| C6f `79130c2b` | 右栏「审计」面板：`panels/audit_view/pure.rs`（`BucketTab` / `clamp_page` / `event_line` / `AuditState` / `trait AuditPort`）+ `mod.rs`（`EngineAuditPort` + 渲染）；挂 `RightPanel::Audit` | `rds-workbench --lib` 246 |
| C6g `b34f3def` | 面板自适应新事件：`LogStore::flush_count()` → `audit_read::version()` → `AuditState::poll`（同版本空转、`page<=1` 原地重读、旧页只置「有新事件」）；`AuditView` 1 s 泵 | `rds-workbench` 252 / `rds-engine` 390；反向（`page <= 1` 恒真 → 2 红） |
| C6h `eb3ec870` | 关键词检索覆盖 `fields`：`build_where_clause` 的 LIKE 从 `(message, target)` 扩到三列共用同参数位——拦截原因 / 连接 id / holders 此前**恒 0 条** | `rds-store --lib` 211；反向（删 `OR fields` → 2 红） |
| C6i `5388ccef` | 面板筛选框：`keyword_input`（未提交）与 `applied_keyword`（已生效）两段文字；逐字不查库、Enter 生效、换词回第 1 页、切桶保留过滤、空态文案区分「没有匹配」与「没有记录」 | `rds-workbench` 258；反向（删 `page = 1` → 1 红） |
| C6j `1f90e3a2` | 行可展开看**不截断**明细（`AuditRowView.detail`）：摘要止于 60 字符，SQL 的 WHERE / 表名此前无任何出口 | `rds-workbench` 263；反向两轮（第一轮只红 1 条——另一条被越界兜底掩盖，改夹具后 2 条同红） |
| C6k `255249a3` | 「全部」桶：`LogQuery.targets: Option<Vec<String>>` **精确 `IN`** 三条通道。**不用** `target LIKE '%audit%'`——`plugin_audit` 一类通道会被误收，`total` 就不再是审计总数 | `rds-store` 212 / `rds-engine` 391 / `rds-workbench` 264；反向（忽略 `targets` → 5 vs 3 红） |
| C6l `2fefc708` | 审计行「在导航中定位」：`NavView::reveal_connection(conn_id)`（建连 → 展开连接根 → 写选中 → 挂滚动意图）；可定位判据只认结构化 `conn`/`connection`（会话引用 / 标签不在树里，拿去定位只会「点了没反应」） | `rds-database` 318（+1 窗口级）/ `rds-engine` 392 / `rds-workbench` 265；反向三处各自红（去掉选中 / 把 `session_ref` 也算 conn / `conn_at` 越界借首行） |
| C6m `cfac3841` | 「只看此连接」：复用关键词路径（`fields` 已含 `conn`，C6h 扩过），不新增查询参数；换筛选回第 1 页；提交后回显输入框 | `rds-workbench` 266；反向两轮（第一轮删 `page = 1` **仍绿**——假回包把 page 写回 1 掩盖了规则；改夹具后真红 2 vs 1） |
| C6n `67322d56` | 时间窗（全部 / 1 小时 / 24 小时 / 7 天）：`TimeWindow` 只表达意图，秒数在端口侧由 `audit_read::since_ago(seconds)` 换成与落库**同源**的 `TIMESTAMP_FMT` 串——库侧是 `timestamp >= ?` 的**字符串比较**，格式不一致等于静默错序。非「全部」时文案前置「最近 X · 」 | `rds-engine` 393（+1 `since_ago…`）/ `rds-workbench` 267（+1）；反向（删 `page = 1` → 2 vs 1 红；把格式换成 `%Y-%m-%d %H:%M:%S` → 长度 19 vs 24 红） |
| C6o `8328b642` | 等级下限（全部 / ≥INFO / ≥WARN / 仅 ERROR）：`LogQuery.level_min` + `LogLevel::at_least()`，库侧展开成**显式** `level IN (?,…)`——`'ERROR' < 'WARN'` 按字典序是反的，写成 `level >= ?` 会把最严重的 ERROR 精确排除；`AuditQuery` 原样转发（`pub use … LogLevel`，不另立级别定义） | `rds-store` 213（+1）/ `rds-engine` 394（+1）/ `rds-workbench` 268（+1）；反向三处各自红（只取一档 → SQL 断言红；转发写 `None` → None vs Some(Warn)；删 `page = 1` → 2 vs 1） |
| C6p `d351a59d` | 「复制本页」CSV（剪贴板，不开文件对话框）：`page_csv()` 出 `序号,摘要,连接,明细`，行号是**绝对页行号**（第 3 页的「1、2、3」会被读成第 1 页），明细不截断（留档要整条 SQL），无连接留空不写 `NULL`；空页给空串 → 面板提示「没有可复制的行」，不把上一次剪贴板冒充成功 | `rds-workbench` 269（+1）；反向（行号退成 `i+1`、`csv_field` 不包裹 各红） |

**测试快照（C6p 合并后）**：`rds-store` 213 / `rds-engine` 394 / `rds-database` 318（+1 ignored）/
`rds-workbench` 269 / `rds-driver` 124（8 ignored）/ `rds-connection` 156 + 隧道靶 12 /
`rds-connection-dialog` 99 / `rds-plugin` 275 / `rds-shared` 80 + `value_fidelity` 8 /
`rds-result-panel` 517；`cargo check -p rds-app --bin rds-app` 通过无告警。

**`LogQuery.targets` 口径（C6k 引入的公共契约）**：`targets: Option<Vec<String>>` 与 `target`
互斥使用——`targets` 非空时按**精确 `IN`** 过滤且优先于 `target`；`targets` 为空列表 / 全空白
时退化为 `target` 的 `LIKE`（避免「给空列表 = 不过滤」这类静默错误）。审计 `All` 桶是
`targets` 的唯一使用者；其余调用方走 `..LogQuery::default()`，行为不变。

**本机环境提示**：Windows 提交内存不足会让 rustc 报 `memory allocation … failed` /
`mmap … os error 1455`（不是代码错）。跑测试统一带 `CARGO_PROFILE_TEST_DEBUG=0` + `--jobs 1`。


至此 S 线在生产链路上闭环：启动装配一次 → 项目打开/切换更新路径槽 → 插件
`host.ssh.open_tunnel` 解析到项目的网络档案、与数据库连接共用同一张隧道池
（S5b），凭据全程留在宿主侧。

**续作（2026-11-29，C8 线：NULL 真值贯穿显示 / 导出 / 复制 / 提交 / 引用行 / 统计 / DuckDB 桥接）**

起因：结果集矩阵把 NULL 固化成文本 `"NULL"`（`B4/B5 未闭合第 3 条`）。字符串 `'NULL'`
与真 NULL 同形，凡靠文本判据的路径都会把值当空。整体迁移 `Vec<Vec<Option<String>>>`
已评估为代价过大（26 crate / 300+ 构造点），改为**并行位图**：行文本不动，
真值另存一份 `NullBits`，逐刀把消费点接上位图，`Unknown`（无真值来源）回落文本判据。

| 刀 | 落地内容 | 证据 |
|---|---|---|
| C8a `873f9556` | `shared::NullBits{Unknown, Exact{cols,bits}}`（扁平 `row*cols+col`、`NULL_TEXT`、`from_batches`/`from_values`/`is_exact`/`shape`/`is_null` 越界回落不 panic）+ `FactFrame::null_bits()` + `ResultEntry.nulls/with_nulls/is_null` + `convert::null_bits_of` + `entry_from` 接线（先取位图再取事实档） | `rds-shared` +8；editor/result_panel 既有靶全绿 |
| C8b `f0ab0143` | 导出编码唯一入口 `encode::encode_rows_at(entry, …, row_ixs)` + `RowTruth`；CSV/JSON/INSERT/UPDATES/WHERE 一律吃 `bool`（`sql_literal(text,is_null)` / `cell_literal` / `encode_updates` / `encode_where`）；`row_ixs` 解决筛选/删行后位图错位。**WHERE 档故意不带键**（既有口径） | result_panel/editor 靶；反向验证（忽略位图 → 红） |
| C8c1 `af96ecba` | 位图进 delegate：`GridPayload.nulls` → `set_data` 清位 → `set_nulls` → `is_null(data_row,col,text)`；**列序置换** `NullBits::permute_columns` + `panel/events::order_perm`（`sync` 先搬位图再 `apply_column_order`）；右击复制 `visible_null_flags`；提交 UPDATE `commit_updates_rows(..., nulls)` | result_panel 524；反向验证真红 |
| C8c2 `0e67dd4f` | 显示层真值：`delegate::cell_is_null(view_row,col,text)`（视图→数据列映射，含排序/隐藏列）+ `format_cell_text_with` 唯一实现 + `render_td`/`fit.rs` 同判据。渲染约定：**真 NULL → 占位（灰斜体）；字符串 `'NULL'` → 普通原文** | result_panel 526（+2）；反向两轮真红 |
| C8d1 `208f3047` | 引用行 SQL：`sql_literal_with(value, is_null, data_type)` 唯一实现 + `ReferenceValue.is_null`；`panel/events::reference_rows_sql` 由 `cell_is_null` 给真值（`code = 'NULL'` 不再写成 `code IS NULL`） | result_panel 527（+1）；反向验证（`references.rs:432` left `IS NULL` / right `= 'NULL'`） |
| C8d2 `1720ba58` | 列统计真值：`column_stats_from_values_with` / `column_stats_with` / `text_minmax_with` / `distinct_count_with` / `median_of_with` / `mode_of_with`；`text.rs` 新增 `column_values_with_null` / `column_stats_matrix` / `column_null_flags`（值与位图**一趟同取**，锁住被删行过滤后的对齐）；整列 / 选区两路都带位图 | result_panel 529（+2）；反向验证（median / distinct 各红） |
| C8e `bc4ec7b4` | DuckDB 桥接真值：`cell_json` → `cell_json_with(cell, is_null)`（三条桥接路径逐格判空：降级分析 / 导出 Matrix 档 / 物化临时表）；`AnalysisRequest.nulls` / `DuckDbExportRequest.nulls`；导出侧 `NullBits::gather_rows(row_ixs)` 把整份结果的位图搬成导出子集（筛选/删行后位序≠行号；越界 → Unknown 退文本） | shared 87（+1 `gather_rows…`）/ result_panel 530（+1）/ editor 895 passed + 4 ignored（+2）；反向验证（`cell_json_with` 忽略 `is_null` → 2/2、3/3 红） |

**测试快照（C8e 合并后）**：`rds-shared` 87 + `value_fidelity` 8 / `rds-store` 213 /
`rds-engine` 394 / `rds-database` 318（+1 ignored）/ `rds-workbench` 269 /
`rds-result-panel` **530** / `rds-editor` **895 passed + 4 ignored** / `rds-driver` 124（8 ignored）/
`rds-connection` 156 + 隧道靶 12 / `rds-connection-dialog` 99 / `rds-plugin` 275；
`cargo check -p rds-app --bin rds-app` 通过。

**续作（2026-11-29，C8g/C8h + 清理 T1/T2）**

| 刀 | 落地内容 | 证据 |
|---|---|---|
| C8g `11213129` | 众数逐行判空：`mode_of_with` 旧实现按文本分组后用 `values.iter().position(…)` 取该文本**首行**当整组真值代表 → 一列里真 NULL 与字符串 `'NULL'` 互相冒充（首行真 NULL 则字符串整组被丢、首行是字符串则真 NULL 的票并进字符串组，count 与 tie-break 一起错）。改为逐行 `is_null_at` 判空后按文本计数；`None` 档仍回退文本判据 | `rds-result-panel --lib` 531 → 532；反向验证（还原旧口径 → `Some("x")` vs `Some("NULL")` 红） |
| C8h `e73fbf7f` | 值详情页「保存值到文件 / 在外部程序打开」按**真值**判空：新增 `delegate::is_null_view(view_row, col_ix)`（行号槽恒空、本地行 / 数组子行按非 NULL、底层行走 `is_null` 位图）；`value_can_save_to_file(col_ix, is_null)` 不再按显示文本猜——字面 `'NULL'` 有内容可保存 | `rds-result-panel --lib` 532 → 533（+1）；反向验证（改回 `is_null_cell` 文本判据 → 新用例红） |
| T1 `0f360547` | 切除 D14 后零生产消费者的本地分组内核：`group_by_values` / `group_by_tuples` / `number_group_key` / `group_by_for` / `column_group_keys` / `group_by_columns_for` / `group_by_count` + 4 条对应用例；纯「无 flags」包装 `text_minmax` / `distinct_count` / `median_of` / `mode_of` 标 `#[cfg(test)]`（生产仍走 `_with` 真值版） | `git grep` 排除测试零消费者；`rds-result-panel --lib` 533 → 529（-4）、零告警；`cargo check -p rds-app --bin rds-app` 干净 |
| T2 `511cd5db` | 切除 panel 侧分组死码：`arrange_groups` / `group_table_header` 及对应用例；`group_tab_shows_a_header_row_with_count_star` 只留 D14 渲染断言（重查按钮 / 工具条） | `rds-result-panel --lib` 529 → 528（-1），零告警 |

**测试快照（T2 合并后）**：`rds-result-panel` **528**；其余 crate 与 C8e 快照同值
（`rds-shared` 87 + `value_fidelity` 8 / `rds-store` 213 / `rds-engine` 394 /
`rds-database` 325（+1 ignored）/ `rds-workbench` 269 / `rds-editor` 895 passed + 4 ignored /
`rds-driver` 124（8 ignored）/ `rds-connection` 156 + 隧道靶 12 /
`rds-connection-dialog` 99 / `rds-plugin` 275）。`main` 领先 `origin/main` 94 个 commit（从未 push）。

**续作（2026-11-29，N1/N2 编辑置空语义 + C8i CSV 真值）**

| 刀 | 落地内容 | 证据 |
|---|---|---|
| N1 `a1e78ae2` | `CellChange` 加 `edited_null: bool`（底层承载，零行为变化）：`pending()` 按历史口径派生（typed `NULL` 仍写 SQL NULL）、新增 `pending_null()`；`commit_updates_rows` 的 SET 字面量改读字段而不再看文本 | `rds-result-panel --lib` 528 → 529；反向验证（派生临时改 `false` → SQL 变 `'NULL'` 红） |
| N2 `c3282cf6` | 编辑改值语义**拆两路**：空输入 = 置空意图（`edited_null = true`）、其余文本按字面（`NULL` → `'NULL'`）；新增右键「置为 NULL」（`ContextAction::SetCellNull` → `ResultRequest::SetCellNull` → 宿主 `set_result_cell_null`，走 `pending_null`，已是真 NULL 直接返回）；`validate_edit_value` 去掉 `NULL` 例外（数字列拒、文本列合法）。菜单项与「修改单元格」同组、排在「重置单元格」后，已删行灰、记录视图不摆、行号槽/本地行/数组子行不落变更集 | `rds-result-panel --lib` 529 → 530（`pending_separates_the_null_intent_from_the_literal_text` 三支 + `set_cell_null_item_sits_in_the_edit_group`）；`rds-editor --lib` 895 → 896（`set_cell_null_request_marks_the_cell_as_null_intent`：一条 `edited_null`、原值 `alice`、计数 1、重复置空不叠加）；反向验证（`pending` 派生改回文本判据 → SQL 变裸 `NULL` 红） |
| C8i `707aa304` | CSV 数据区按真值三分：真 NULL → **裸空字段**、空串 → `""`、字面 `'NULL'` → `NULL`；`encode_csv` 收 `bits + row_ixs`（复用 `row_truth`，筛选后导出行下标不错位） | `rds-result-panel --lib` 530 → 531（`csv_separates_null_blank_string_and_literal_null`，含 `encode_rows_at(Some(&[1]))` 支）；反向验证（改回纯文本 `csv_field` → left `1,NULL` vs right `1,` 红） |

**测试快照（C8i 合并后）**：`rds-result-panel` **531** / `rds-editor` **896 passed + 4 ignored**；
其余 crate 与 T2 快照同值。`cargo check -p rds-app --bin rds-app` 干净。
`main` 领先 `origin/main` 96 个 commit（从未 push）。

**C8 线剩余的真值缺口（不含已撤销 / 已完成项）**

1. ~~分组键按文本成组~~（`4d6def2b` 取证撤销，零生产消费者）。
2. 筛选值列表 `column_distinct_values` 按文本去重：列级筛选本身是**子串匹配**
   （`cell_matches`，不是 DBeaver 的等值 + `IS NULL`），真 NULL 与字面 `'NULL'` 在子串
   语义下命中集合本就相同，故暂按可接受保留；若将来把「按值筛选」改成等值语义，
   这一档要同步升级（需要 `is_null` 维度）。
3. ~~编辑 → NULL 意图没有字段承载~~：N1（`a1e78ae2`）+ N2（`c3282cf6`）已闭合。
   **N2 侦察修正**：脏格投影只标 `(row, column)`、不覆盖网格文本（`editor/.../results/grid.rs`
   只 `set_dirty`），因此**不需要**给 `NullBits` 补单格写入——原设计里的那一步已作废。
4. ~~CSV 档是否区分 NULL 与文本 `'NULL'`~~：C8i（`707aa304`）已闭合，口径为
   真 NULL = 裸空字段 / 空串 = `""` / 字面 `'NULL'` = `NULL`（CSV 无 null 概念，用空字段表达）。
5. **降级档 notice** 文案「整列按文本存储，数字类型可能失真」是否仍准确（真值接入后）。

**续作（2026-11-29，反向 Host API 收口：C2c + C2d；结果集模块按范围令暂停）**

范围令：编辑器模块重构会连带调整结果集，`crates/result_panel` 内部与 editor 侧
results 断言**暂停改动**（C8 第 2 条按可接受保留、第 5 条文案未核），改推非结果集面。

| 刀 | 落地内容 | 证据 |
|---|---|---|
| C2c `bbf42ae9` | `host.request_credential` 按设施接线：`HostCredentialPrompt` trait（设施回**引用**不回明文，值的来源与落点都归外层）+ provider `credential_prompt` 字段/注入 + 实现（无设施 → `Unsupported`；`kind` 空白 → `InvalidParams` 且**不惊动设施**；有设施 → 委派 + 一条不含值的审计 `plugin_credential`）+ `PluginRuntimeLoop`/`PluginManager`/全局 `CREDENTIAL_PROMPT` 三级注入（分发时取 manager 当前值、再退回循环自带那份，晚注入也生效） | `rds-plugin --lib` 275 → 277（4 条新用例：无设施 Unsupported / 委派 + 原样下传 + 空 kind 拒绝 / manager 默认空 / 循环与 manager 两条来源） |
| C2d `b067b371` | `host.notify` 按设施接线：`HostNotifier` trait + provider `notifier` 字段/注入 + 实现（无设施 → `Unsupported`；有设施 → 委派 + 审计 `plugin_notify` 只记 级别/标题/按钮数/被点 id，**不记 body**，正文可能带查询文本或数据片段）+ 同三级注入。至此反向 Host API 七个方法全部有实现面：`storage.get/set`（落盘）、`log`、`secret.resolve`（`SecretStore`）、`request_credential`（`HostCredentialPrompt`）、`notify`（`HostNotifier`）、`ssh.open/close_tunnel`（`HostSshTunnel`） | `rds-plugin --lib` 277 → **281**（`notify_without_facility_is_unsupported` / `notify_with_facility_delegates_and_passes_clicked_through`，含「`clicked: None` 原样回来 ≠ 失败」支） |
| C2b-1 `daa8c7cd` | 凭据引用进驱动配置（行为不变的双轨第一步）：`connection::secret_ref`（引用词汇唯一出处 `kss://auth/<id>/password` + 形状判定）+ `DriverConnectionConfig.auth_ref`（`serde(default, skip_serializing_if)`）+ `with_auth_ref`（空白归一 `None`）+ 连接入口三处填引用（真实建连 `create_database` / 重连 `driver_config` / 测试连接 `build_probe_config`） | `rds-connection --lib` 156 → 159 / `rds-driver --lib` 124 → 125（`auth_ref_serializes_only_when_present_and_rejects_blank`）/ `rds-connection-dialog` 99 |
| C2b-2 `2a393962` | 引用制驱动不再收明文：清单 `[capabilities.driver] credentials = "inline" \| "ref"`（`CredentialMode`，默认 inline）+ `session_params(config, mode)` + `strip_inline_credentials`（`ref` 时抽 `password` 与 `url_override` 的 `user:pass`，要求合法 `auth_ref`，缺失/形状非法**拒参**不降级）+ `SidecarDriverFactory.with_credentials_mode` + `url::strip_password_from_url` | `rds-plugin --lib` 281 → **285**（`ref_mode_strips_password_and_keeps_only_the_reference` / `ref_mode_without_a_reference_is_rejected` / `inline_mode_keeps_the_plaintext_wire_contract` / `driver_credential_mode_defaults_to_inline_and_reads_ref`）/ `rds-connection` `url::` 12 → 13；反向验证（`Ref` 分支短路 → 2 红） |

**仍未闭合 → 已闭合（C2b 双侧到位）**：C2b 拆成两步走完。

- 第一步 `daa8c7cd`：`connection::secret_ref` 定义引用词汇
  `kss://auth/<auth_config_id>/password`；`DriverConnectionConfig.auth_ref` 进 serde
  （直连不出现键、旧配置可读）；连接入口三处同口径填引用（真实建连 / 重连配置 /
  测试连接）。行为不变（明文仍在，存量驱动忽略新键）。
- 第二步 `2a393962`：清单开关 `[capabilities.driver] credentials = "inline" | "ref"`；
  `ref` 时 `session_params` 抽掉 `password` 字段与 `url_override` 的 `user:pass` 段
  （`url::strip_password_from_url` 留用户名），并**要求合法 `auth_ref`**——缺失或
  形状非法直接拒参，不降级成明文。

为什么开关只能看清单：口令是 `session.open` 的参数，会话打开前没有 `driver.describe`。
代价是清单可撒谎，但后果是**连不上**（宿主拒参并报缺 `auth_ref`），不是静默送明文——
安全开关宁可 loud-fail。剩余工作：插件侧把某个驱动改成 `ref` 并做真机连通验证。

**测试快照（C2b 第二步合并后）**：`rds-plugin` **285**；`rds-connection` **159**
（`url::` 13）；`rds-driver` **125**；`rds-connection-dialog` 99；`cargo check -p rds-app
--bin rds-app` 干净。`main` 领先 `origin/main` **102** 个 commit（从未 push）。




**续作（2026-11-29 第二轮，宿主侧闸门：storage / log / notify / 建连审计）**

同一范围令下（结果集暂停），把反向 Host API 从"接上线"推进到"接上线之后仍守规矩"：
设施齐了不代表体积、并发、语义与审计都齐。四刀都是取证驱动，取证里两条是**真缺陷**
（临时文件竞态、`Opened` 死变体）。

| 刀 | 落地内容 | 证据 |
|---|---|---|
| `b6577e56` | `host.storage` 复核四件事：①写临时文件竞态（固定 `key.json.tmp`，多实例并发写同一 key 互相截断 → `key.json.<pid>.<seq>.tmp`）②`ttl_secs = 0` 从未定义（原实现 `now + 0` = 写下去即过期 → 与 `None` 同义永久）③单值无上限（`MAX_VALUE_BYTES = 1 MiB` 哨兵，超限 `Rejected` 并指路插件自己的数据目录）④写操作无审计（`plugin_storage`：插件/namespace/key/字节数/ttl，**不记值**）。取证否掉了"跨插件越权"：base 是每插件自己的 `plugin_data_dir(id)`，`namespace` 只是子桶 | `rds-plugin --lib` 285 → **288**（`storage_zero_ttl_means_permanent` / `storage_rejects_oversized_values` / `storage_leaves_no_temp_files_and_repeated_writes_win`）；反向验证（零 TTL 过滤还原 → 1 红） |
| `86e7a1a1` | 首次建连审计落地 + 凭据来源：`Opened` 此前**只在测试里被构造**（全仓无 emit 调用点），导致连接审计第一条记录常是 `closed`。改在唯一注册点 `add_connection` 写 `Opened`，并带 `credential: CredentialSource`（`ref` / `inline` / `none`）——回答"插件当时拿的是引用还是明文"只能靠审计；双轨配置**先引用后明文**（按生效那条记，否则把已迁移误报成仍在送明文） | `rds-engine --lib` 394 → **396**（`opened_carries_credential_source_without_any_value` / `credential_source_reference_wins_over_residual_plaintext`）；反向验证（引用分支短路 → 1 红） |
| `55996dfa` | `host.log` 按字符过窗截断：`message` ≤ 4096 / `fields` ≤ 16384 / `module` ≤ 64 字符，超限拼 `…[truncated]` 并记 `truncated` 字段。按**字符**不按字节（CJK 3 字节/字，按字节切会把中文砍到 1/3 并切坏字符）。截断而非拒绝：整条丢弃等于"插件日志消失" | `rds-plugin --lib` 288 → **290**（`log_caps_message_fields_and_module_by_chars` / `log_through_provider_does_not_panic_on_huge_input`） |
| `d6ac2c89` | `host.notify` 过窗截断：`title` ≤ 120（**它会进 `plugin_notify` 审计**，否则插件可绕开 `host.log` 的体积约束往 `app_logs` 写长文本）/ `body` ≤ 2000 / 按钮 ≤ 4（尾部丢弃并记 `actions_dropped`，`id`/`label` ≤ 40）。短参数一字不改，避免"所有通知都带标记" | `rds-plugin --lib` 290 → **291**（`notify_params_are_windowed_before_they_reach_the_ui_or_the_log`） |

**测试快照（本轮四刀合并后）**：`rds-plugin` **291**；`rds-engine` **396**；其余基线未动
（`rds-connection` 159 / `rds-driver` 125 / `rds-connection-dialog` 99 / `rds-result-panel` 531 不变）；
`cargo check -p rds-app --bin rds-app` 干净。`main` 领先 `origin/main` **109** 个 commit（从未 push）。

**本轮取证中新发现（未决，需产品口径，不擅自改语义）**

- **Host API 的门控早就存在，脱节在登记面（本轮已修，`a7a341d6`）**

前一段初稿曾写「Host API 没有权限模型」——**取证纠正**：`sidecar/host.rs` 的
`HostApiHandler` 构造时收清单权限 glob，逐请求 `HostApiHandler::ensure_permission`
（默认拒绝，未声明即 `PermissionDenied`），runtime 从 `p.manifest.permissions.host`
取值传入，链路完整。真正的洞在**登记表**：`permission.rs` 里没有
`secrets.read` / `notifications.show` / `storage.read` / `storage.write` /
`logs.write` / `host.ssh_tunnel` 这六个运行时门控键（安装页显示成未知权限、
`grant_permission` 直接失败），且 `get_required_permissions` / `unknown_permissions`
的链漏了 `permissions.host`（只声明 host 权限的插件在安装页等于什么都没说）。
`a7a341d6` 补齐登记 + 两条链，并加漂移测试
`every_host_gate_permission_is_registered`（`permission_for` 的键必须在登记表里）。
仍待产品口径：门控键的**中文文案**是否按轨别（`Sidecar`）在安装页单列，
以及"未声明 = 全拒绝"是否为最终口径（当前就是默认拒绝，不是"未声明 = 全允许"）。

- **C5 UI 三独立开关**（network / SSH / proxy 各自启用）控件形态未定，仍等拍板。
- 插件侧仍无驱动声明 `credentials = "ref"`，真机"引用制连通"验证未做。


**续作（2026-11-29 第三轮，审计闭环：写得出的东西要能被人看见）**

第二轮把宿主给了插件的能力"装上闸门"；这一轮的取证标准换成**消费端**：一条审计 /
一条事件到底有没有读者。三条都是"生产端齐全、消费端为零"，其中第一条是安全面
（凭据出境无人可见），第二条是可用性面（插件崩了用户看不见原因）。

| 刀 | 落地内容 | 证据 |
|---|---|---|
| `29e965b2` | 插件崩溃 / 会话失效不再只打日志：`dispatch_event` 的兜底分支把 `SessionInvalidated` / `ProcessError` 接成 `HostNotifier` 的 `Error` 级通知（正文按字符过窗 200，全文仍在 `app_logs`）；`Issue`（错位帧 / 迟到响应）保持只打日志——那是排障细节，不是用户能行动的坏消息；设施取值与反向请求同口径（先 `manager.notifier()`、再循环自带那份），没有设施就只打日志、**不假装通知过** | `rds-plugin --lib` 294 → **296**（`issue_notification_is_error_level_and_caps_detail` / `session_invalidated_reaches_the_notifier`，后者含"无设施不 panic"与两条正文逐字断言） |
| `f09c2915` | 插件动宿主能力的审计进面板：`plugin_credential` / `plugin_secret` / `plugin_storage` / `plugin_notify` / `plugin_tunnel` 五条 target 此前**只有生产端**（`host_provider.rs:175/201/229/254/280`、`factory.rs:177`），审计面板读的三个桶一条都不含它们。最重的是 `plugin_secret`：插件取走凭据（明文离开宿主就收不回来），用户在任何界面都看不到。引擎新增 `AuditBucket::Plugin`（**一桶多通道**，`PLUGIN_TARGETS` 列全五条），`targets()` 对 `All` 改 `flat_map`、`to_log_query()` 按 targets 长度决定 `target` / `targets`（两者都是精确 `IN`）；主体字段候选补 `plugin`；明细改由 `plugin_detail` 摊 `reference`/`bytes`/`namespace`/`key`/`method`/`session_ref`/`actions_dropped`。面板 `BucketTab` 加「插件」页签（4→5） | `rds-engine --lib` 396 → **398**（`plugin_secret_resolution_is_readable_as_an_audit_event` / `plugin_channels_use_exact_target_lists`）；`rds-workbench --lib` 269 → **270**（`plugin_tab_requests_the_five_plugin_channels`）；反向验证（`to_log_query` 的 `single` 改回"非 All 即单通道" → 真红 `left: Some("plugin_credential")`，已还原） |
| `47da7533` | 代理隧道进审计：`TunnelAuditEvent` 七个事件全是 SSH，代理（HTTP CONNECT / SOCKS5）只打 `proxy_tunnel` 普通日志，任何审计通道都读不到"连接当时是不是走了代理、哪台、用没用认证"。新增 `ProxyTunnelCreated`（`proxy.created`，串为 `proxy=<host:port> target=<host:port> port=<local> socks=<bool> auth=yes|no`），建隧道处发出；`has_auth` 按**用户名非空白**判（空用户名 = 没认证），口令与用户名都不进串 | `rds-connection --lib` 161 → **162**（`proxy_tunnel_audit_never_carries_credentials`，含"串里没有口令/用户名"+ 空用户名 `auth=no`）；反向验证（`has_auth` 改回 `auth.is_some()` → 真红，已还原） |

**同轮补记（未单列 commit 的技术口径）**

- `6c58c55f` URL userinfo 按 authority 内**最后一个 `@`** 切：`mask_password_in_url` /
  `extract_credentials_from_url` / `strip_password_from_url` / `url_has_plaintext_password`
  原来都取第一个 `@`，口令含裸 `@`（`u:p@ss@db:5432`）时会产出"半截口令留在后面"的
  假脱敏，C2b-2 引用制的 strip 产物还会把残留当主机名交给插件。`rds-connection --lib`
  159 → **161**；反向验证（`rfind` → `find` 真红）。
- `491dfabe` 代理隧道补**关闭**事件（`proxy.closed`，`port=<local>`）：在 accept 循环退出后
  发一条，只动代理链路，不碰 `TunnelGuard::drop`（它被 SSH 共享路径复用，那边已有
  `forward.released` / `session.closed`，再加一遍就是重复事件）。仍未端到端断言
  "任务退出时真的发了一条"——需要把 tracing 采集层拉进单测，`rds-connection` 的 dev-deps
  里没有 `tracing-subscriber`，不为一条断言新引依赖。

**测试快照（第三轮合并后）**：`rds-plugin` **296** / `rds-engine` **398** /
`rds-workbench` **270** / `rds-connection` **162**；`rds-result-panel` **531** 冻结未动；
`cargo check -p rds-app --bin rds-app` 干净。`main` 领先 `origin/main` **118** 个 commit（从未 push）。

**续作（2026-11-29 第四轮，两条"仓里有设施、链路无证据"）**

第三轮把审计的消费端补齐；这一轮补的是**行为证据**：两个能力都早已实现，
但没有任何一条用例能证明它在真实边界上成立。

| 刀 | 落地内容 | 证据 |
|---|---|---|
| `83c7d495` | **引用制的真进程端到端**：C2b-2 的 strip 只有单元测试的嘴——仓内没有任何插件声明过 `credentials = "ref"`。靶子新增 `Fixture::session_seen`（`session.open` 成功后原样存收到的 `params`），并提供 `select fixture.session` 把该串塞进一行数据的 `name` 列（引擎 `QueryResult` 不带 `notices`，只能靠真实数据带回观测值）。用例把双轨现场摆全：配置里既有 `password` 又有 `auth_ref`、`url_override` 口令带裸 `@`；断言插件进程收到的参数**无 `password` 字段、无 `p@ss`、有 `auth_ref`** | `rds-plugin --tests` 全绿（lib 296 + 集成 5/8/7/6/2/3/**5**）；反向验证（摘掉 `obj.remove("password")` → 真红并报出 `"password":"p"`，同时确认 raw-`@` 被剥成 `postgres://u@127.0.0.1:15432/demo`） |
| `68d6dbe7` | **代理隧道复用池**：此前每条连接各建一个 accept 循环与本地端口（同库两窗口 = 两端口 + 两份桥接），SSH 侧早有弱引用池、代理侧一直是例外。新增 `ProxyShareKey`（代理配置含认证 + 目标 + socks + `connect_override` + `wrap_ssl` 全部进 key；刻意不实现 `Debug`，避免口令经 `{:?}` 进日志）、`TunnelPool::proxies` 第二张弱引用表、`acquire_proxy` / `proxy_count`；`ShareSlot` 的 key 改 `ShareKey::{Ssh, Proxy}`，登记/摘除同一套"只摘自己那条"；`proxy_tunnel_lease` 池命中即复用并发 `proxy.reused`；`proxy.closed` 语义随之收紧为"最后一个持有者释放"；`reap_idle` 一并扫代理表，`ReapStats.proxies` + `pool.reaped` 带 `proxies=` | `rds-connection --lib` 162 → **163**（`proxy_tunnels_are_shared_by_proxy_and_target`：同端口 / ref_count=2 / 最后释放自清 / 不同目标另开一条）；`tunnel_audit_events_have_stable_shape` 补 `proxy.reused` 与 `proxies=2`；反向验证（`acquire_proxy` 恒 `None` → 真红 `3679 vs 3680`） |
| `10e447fd` | 回收审计的消费端同步（engine `reap_tunnels_forever` 带上 `stats.proxies`），否则"代理条目被回收却一条审计都不发" | `cargo check -p rds-app --bin rds-app` 干净 |

**同轮补记（未单列）**

- 引用制这条仍是"真实进程 + 靶子驱动"，不是真机数据库（靶子不解 `auth_ref`，
  它只负责证明线路上没有明文）。"插件侧某个真驱动改成 `ref` 并连真库"仍待做。
- 代理复用不覆盖链式跳（`process_chain` 无池、且 `connect_override` 每链各异），
  与既有"链式不共享"口径一致。

**测试快照（第四轮合并后）**：`rds-plugin` **296**（集成 `factory_real_process` 4 → **5**）/
`rds-engine` **398** / `rds-connection` **163** / `rds-workbench` **270**；
`rds-result-panel` **531** 冻结未动；`cargo check -p rds-app --bin rds-app` 干净。
`main` 领先 `origin/main` **123** 个 commit（从未 push）。

**续作（2026-11-29 第五轮，16 刀：四库内省补齐 + 属性面板端到端）**

第四轮补的是"设施有没有行为证据"；这一轮换成**四库逐项对账**：拿真机产物当判据，
而不是拿代码里有没有那段 SQL 当判据。开局先审计出七个内省缺口（索引 / 触发器 /
序列 / DuckDB schema 层 / 写路径 1295 / 表事实 / 声明与实现对不上），逐条落刀。

| 刀 | 落地内容 | 证据 |
|---|---|---|
| `769850f3` | **DuckDB 恢复真实 schema 层**：`has_schema_level=true`；`get_schemas` 用 `SELECT DISTINCT schema_name FROM information_schema.schemata`（**DISTINCT 必需**——attached 库会让 `main` 出现三次）；`DUCK_TABLE_DETAIL_SQL` 改两参数（`table_schema` + `table_name`），`duckdb_constraints()` 子查询补 `k.schema_name = c.table_schema`；`list_indexes` / `list_constraints` 带 schema | `rds-driver` 用例（`schema_layer_is_real_and_introspection_is_schema_aware`）；反向验证把 `table_schema=?` 拿掉 → 非 main 表丢列 |
| `72c20e93` | **MySQL 写路径按语句类别切文本协议**：`utils::mysql_requires_text_protocol`（跳前导注释、取前两词；DDL + `CREATE OBJECTS`（procedure/function/trigger/event/server）+ `SERVER_STMTS`（install/uninstall/flush/reset/kill/shutdown/lock/unlock），**宁宽勿窄**）；`execute_writing_text`（`query_drop`）接 4 条写路径 | 真机原文错误从 `ERROR 1295 (HY000): This command is not supported in the prepared statement protocol yet` 变成语句成功 |
| `716a4025` / `84ec4ba3` / `e8303cc1` / `80bebacb` | **四库 `table_facts`**：MySQL `INFORMATION_SCHEMA.TABLES.TABLE_ROWS` + `STATISTICS` 的 `COUNT(DISTINCT INDEX_NAME)`（schema 缺省回落 catalog）；DuckDB `duckdb_tables()` 的 `estimated_size` / `index_count`（**必须按 `database_name` 过滤**，attached 同名库会串）；SQLite 只给 `index_count`、行数**显式 `None`**；PG `pg_class.reltuples` + `pg_index` 计数，**`reltuples = -1`（未 ANALYZE）→ `None`** | 各自真机/本地用例（MySQL 用 MyISAM 表证精确 3 行；DuckDB 两行 + 1 索引；SQLite `INTEGER PRIMARY KEY` 是 rowid 别名**不建 autoindex**）；PG 新增集成套件 `crates/driver/tests/pg_table_facts.rs` |
| `bf82a73c` | **元数据声明与实现对齐**：`sqlite` 补 `meta_triggers`、`duckdb` 补 `meta_sequences`、`mysql_native` 补 `meta_index_detail` + `meta_triggers` 并明确**不声明** `meta_sequences`（MySQL 无序列）；`capability.rs` 断言反转并扩到四驱动 | `rds-driver --lib capability` 19 passed；两次反向真红（`capability.rs:735/747`） |
| `c8c88a78` | **PG 视图 / 物化视图源版 DDL**：`PG_VIEW_SOURCE_SQL`（`relkind` + `pg_get_viewdef(oid,true)`）；拼 `CREATE [MATERIALIZED] VIEW "s"."n" AS …`；`property_panel::should_query_ddl` 改为**表按声明、视图无条件问一次**（视图没有合成器） | 真机 `pg_view_ddl` 4 断言；反向把视图分支改 `Ok(None)` → 真红 |
| `225dc5dd` | **PG 属性面板端到端**：`ConnectionManager → MetadataService → load_properties` | 真机产物 `["列 (2)", "索引 (2)", "约束 (3)", "DDL（合成）", "数据"]`；反向改门控 → 视图断言真红 |
| `8a61abab` | **本地两库面板端到端**（SQLite / DuckDB）：两库都有 `SHOW CREATE` 等价物，表 DDL 标签必须是 `DDL（源版）` | 反向去掉 duckdb 的 `meta_ddl_source` → `实际 DDL（合成）`，红在 `local_property_panel.rs:123` |
| `b2873704` | **MySQL 真机用例统一入口** `mysql_test_url()`：此前新用例读 env、老用例吃 `MYSQL_URL` 常量，`--ignored` 跑整模块必红 4 条，把环境问题伪装成驱动缺陷 | 内网 `192.168.3.138:3306` 上模块 8 测一次运行全绿 |
| `324b0026` | **MySQL 面板三处真缺口**：① `get_indexes` / `get_constraints` 把空 `schema` 当 database（`TABLE_SCHEMA=''` → 索引/约束恒 0），`list_constraints` 的 `unwrap_or_default()` 连 `None` 都成全空；② `register_all` 漏注册 `MysqlViewProvider`，视图落「通用」兜底；③ 新增真机面板套件 | 修复前真机 `["列 (2)", "索引 (0)", "约束 (0)", "DDL（源版）", "数据"]` + 视图 `["通用"]`；修复后 `索引 (2) 约束 (1)` / 视图 `["列 (2)", "DDL（源版）", "数据"]`；三条各自反向真红 |
| `41c5f31a` | **空 schema 收口**：`MetadataService` 新增 `schema_arg()`（空白 → `None`），12 个方法统一；DuckDB 5 处 `schema.unwrap_or("main")` 改为 `filter(非空).unwrap_or("main")`（`Some("")` 不触发 unwrap） | `schema_arg` 单测 + `duckdb::tests::blank_schema_falls_back_to_main`（真库）；反向退 filter → `duckdb.rs:1693` 真红 |
| `cfa426fb` | 修 `traits.rs::introspect_schema_objects` 的**注释失真**（原文称「PG/MySQL 覆盖为单连接批量」，实际**无任何驱动覆写**，展开一个 schema 走 5 次查询）；新增 DuckDB 空 schema 的整链用例 | `rds-driver` 134 passed；**否定了一个方案**：trait 层也加空串 filter 属冗余（拆掉后测试仍全绿，因为驱动内部已兜），故不写 |

**本轮真机环境（更正一条旧结论）**

- PG / MySQL **不在本机**，在局域网 `192.168.3.138`：PG `5432`（实测 **PostgreSQL 18.6**，
  `postgres://postgres:postgresql@192.168.3.138:5432/postgres`）、MySQL `3306`（`root/root`）。
  此前「本机起 PG 判死」的结论只适用于本机 `gnucash` 自带的 17.5（缺
  `share/postgresql/postgres.bki`），不代表没有真机。
- 本轮真机全绿套件：`pg_table_facts` 1 / `pg_view_ddl` 1 / `pg_property_panel` 1 /
  `local_property_panel` 2 / `postgres_nav_introspection` 2 / `pg_cancel_real` 1 /
  `pg_paged_fetch` 7 / `pg_transaction_exclusive` 2 / `type_fidelity_remote` 8（PG+MySQL）/
  `ddl_from_real_schema` 6 / `postgres_cross_database` 2 / `mysql_property_panel` 1；
  MySQL 模块内 8 个 ignored 用例一次跑全绿。

**同轮纠偏：A4「`pool_size` 未接线」已不是缺口**

`driver/src/registry/config.rs:415` 写得很清楚：`pool_size` **已从配置模型里删掉**
（内核没有消费点，留着就是「配了无效」），并用 `legacy_pool_size_is_ignored_and_never_serialized`
守住两件事——旧 JSON 带 `pool_size` 仍能反序列化、序列化输出不再出现它。
`connection_dialog/runtime.rs:777` 也有「历史上读进 `config.pool_size` 后就再没人用过」的记录。
口径是**删掉假开关**而不是接线，所以计划表里 A4 的「未处理」应划掉。

**本轮新发现（未决，需口径）**

- DuckDB `catalog/schema` 传空 → `list_columns` 静默 0 列（已在本轮兜到 `main`，
  但「调用方传空」本身是上游路径问题，是否在 `MetadataService` 之外再报错待定）。
- `type_id` 缺失时属性面板降级为「通用」分区且**无提示**（`property_panel` 以 `type_id` 分派，
  不是 driver id；传 `postgres_native` 会落兜底）。是否加一句可见文案待决。
- 四库 `server_cursor = false`（`Next{offset}` / `Range` 都是跳行）仍是结果集面的开放项，
  按范围令冻结，不在本轮动。

**测试快照（第五轮合并后）**：`rds-driver` **134** / `rds-driver-sql` **11** /
`rds-database` **328** / `rds-connection` **163** / `rds-shared` **87** / `rds-store` **213** /
`rds-engine` **398** / `rds-workbench` **270** / `rds-plugin` **296** /
`rds-connection-dialog` **99**；`rds-result-panel` **531** 冻结未动。
`main` 领先 `origin/main` **145** 个 commit（从未 push）。

## 15. 第六轮 · 取数通道接线（B3）

第五轮把四库的分页原语（B5）与类型保真（B4）落了地，但**产品路径上没人用**：
`sql_service` 仍是 `db.query()` 全量取 + 事后 `truncate(MAX_QUERY_ROWS=10_000)`，
`execute_paged` 在 `crates` 非测试代码里零消费者（`Select *` 一张百万行表仍会把百万行
全进内存再丢弃）；`fetch` 能力键还是 `NotBuilt`，且守护测试
`fetch_key_is_in_the_dictionary_but_unclaimed` 明令**禁止**任何驱动声明它。

这一轮只做接线，不改结果集（用户口径：结果集窗口化留给 B6，避免与编辑器后续改动互撞）。

| 刀 | 落地内容 | 证据 |
|---|---|---|
| `aef42472` | `fetch::Page` 增 `columns: Vec<String>`：此前只有 `rows`，0 行页 / 写回退页 / offset 耗尽空页推 `Values(空)` 时**表头无处可取**（界面会变成无列名的空网格）。9 处构造全改，PG 的列名定义前移到 `bind` 之后（空页也要表头）。顺带纠正模块头那句已过期的"trait 上没有 `execute_paged`" | `sqlite_paged_fetch` 5 / `duckdb_paged_fetch` 6；反向（sqlite 列名置空 → `列名要随页给出（表头唯一来源）` 真红） |
| `7f4845c4` | `engine/services/fetch_exec.rs`：按 `FetchLimits` 逐页 `First` → `Next{offset}`，`tokio::select!` 与取消令牌竞速；`PageBuffer` 实现 `PageSink`。**`limits_for` 把单页额度按剩余量收窄**——否则 cap 只剩 20 行时驱动仍取 1000 行、上层再截，行数对但 `Applied.truncated` 会撒谎。`SqlService::execute` 把只读非事务语句改走 `run_plain_paged`（事务内 / 写语句 / 缓存命中不变），`SqlExecuteResult` 增 `applied: Option<Applied>`，`truncated` 统一为"还有更多没取" | `fetch_exec` 4（跨页 520 行且报还有更多 / 自然到底 / cap 0 / 开始前取消）/ `select_goes_through_paged_channel` 1（SQLite 600 行端到端）；反向（绕过 paged → 断言真红） |
| `15fd61a8` | `fetch` 键 `Stage::Ready` + `verified("select_goes_through_paged_channel + sqlite_paged_fetch + pg_paged_fetch")`；四个内核驱动声明 `fetch`；守护测试反转为双向互锁（键必须 Ready 且已验收、每个 Native descriptor 必须同时有表条目与声明） | `rds-driver --lib` 134 / `acceptance_evidence_is_real` 2；反向（摘 SQLite 声明 → `sqlite 有分页通道，必须声明 fetch` 真红） |
| `0267cf8a` | **档位口径（2026-12-01 拍板）**：默认取值 500、滚动每次 500；`fetch_all` 走 `cap = None`（不设上限，不是把上限调大）。driver `FetchLimits::DEFAULT` 500/500、engine `DEFAULT_FETCH_ROWS=500`（原 `MAX_QUERY_ROWS=10_000` 删除）、`SqlExecuteOptions::fetch_all`、环境策略只经 `PolicyGuard::env_row_limit`；**`fetch_all` 不进也不读查询缓存**（缓存存的是某一档行数，冒充"全部"就是失真）；UI 段默认 `RESULT_SEGMENT_ROWS_DEFAULT` 1000 → 500 | `fetch_exec` 5（含新增取全部）/ `select_goes_through_paged_channel`（默认 500、`ClientSideStop`、报还有更多）/ `fetch_all_takes_whole_result` / `rds-engine --lib` 407 / `rds-settings` 56 / `rds-result-panel` 539；反向（`DEFAULT_FETCH_ROWS` 改回 10_000 → `默认首屏 500 行` 真红，left 600 / right 500） |

**这一刀没有改变的东西（如实记）**

- 取消粒度仍是**一页之内不可中断**（四个客户端库都没有中途取消口），只有页间可取消——注释已写进 `fetch_exec`。
- 服务端游标仍未做（四库 `server_cursor=false`，`Next{offset}` 是跳行读取）。这是 `fetch::Control` 的独立能力位，不是 `fetch` 键的事。
- `fetch_all` **没有内存上界**：它省的是「先取 500 就能看」，不是「全部也更省内存」。每页之间可取消，页内不可。
- `fetch_all` 的**设置项 UI 与宿主网关接线未做**（要碰 `app/editor_result*.rs` / `result_panel/*`，那里正被另一条线占用）；能力已就位，任何调用方传 `SqlExecuteOptions::fetch_all = true` 即生效。
- `window_sql` / `execute_segment` / `SEGMENT_ROWS` 仍在（B8 未做），自产路径不会再产生 `Applied{limit: SqlRewrite}`，但退役要等 B8。
- UI 侧按 `Applied` 出文案（状态栏 / 结果面板）未做，`has_more` 走的是既有 `truncated → TableData::truncated → has_more` 链，语义已正确、文案未细化（`result_panel/grid/status.rs` 里"对齐 `MAX_QUERY_ROWS = 10_000`"的注释已随口径过时，等 B6 一并改）。

**测试快照（第六轮合并后，含刀 G）**：`rds-driver` **135** / `duckdb_paged_fetch` 6 /
`sqlite_paged_fetch` 5 / `rds-engine --lib` **407 passed / 1 failed**
（唯一失败 `duckdb::health::tests::snapshot_reads_the_engine_structure_and_sessions`，
`current_setting('threads')` 返回 BigInt 而代码按 i64 读——**既有问题**，本分支五刀均未触及
`duckdb/health.rs`，刀 B 之前的基线同样是这一条红）/ `acceptance_evidence_is_real` 2 /
`rds-settings` **56** / `rds-result-panel` **539** / `rds-app --tests` 编译通过。

**刀 F：设置项 + 宿主网关接线（把上文"未做"那条补上）**

`fetch_all` 之前只有引擎能力位（`SqlExecuteOptions::fetch_all`）而无人把设置翻进去，
用户口径「也可以设置直接获取所有结果集」等于只落了引擎侧。这一刀补三层：

- **设置项**：`result_panel.fetch_all`（布尔、默认关、"数据与显示"组、`NextUse`）。
  提示文案如实写代价——无内存上界、这一档不进查询缓存、关闭时是「首屏 500 + 每次 500」。
- **进程内镜像**：`settings::model::result_panel::fetch_all_now()` / `publish_fetch_all()`。
  **唯一写入点**是 `persistence`（加载时与每次落盘同步），执行侧只读。为什么要有它：
  执行网关在 tokio 线程里跑，没有 `App`，拿不到 `cx.global::<Settings>()`；
  镜像只解决跨线程读取，不构成第二份真值（UI 仍以 `Settings` 为准）。
- **网关**：`app/editor_ports/sql.rs::run_engine` 每次执行读镜像填
  `SqlExecuteOptions::fetch_all`；`true` → 引擎 `cap = None` 一直取到底。

**没改的**：结果集侧不读这个开关（它只决定"下一次执行取多少"，不改变已加载数据的
行为）；`fetch_all = true` 时引擎既不读也不写查询缓存（刀 E 已落）。

**刀 G：`Applied.consistency`（把"续取可能漂移"从注释变成事实）**

`FetchOp::Next{offset}` 是**无状态续取**：每个驱动重新执行语句再跳到 offset——PG 一次
调用一个新事务（`postgres_native.rs` 里 `transaction` + portal + rollback）、MySQL
`query_iter` 从头 drain、SQLite/DuckDB `prepare` 后从头 `step`。所以第 2 页可能是"新快照
里的第 500-1000 行"，会有重复或漏行。这件事此前只写在 `FetchOp::Next` 的注释里，
**界面与审计都看不见**——对"数据是否失真"这个问题，这是最该先记账的一笔。

- `Consistency { Moving, Stable }`（`Default = Moving`，保守），`Applied` 增字段。
- `Applied::complete` → `Stable`：不是夸口有游标，而是"没有下一页可能来自另一个快照"
  这件事本身成立。
- 四驱每页 → `Moving`；`fetch_exec` 汇总：**两页以上必 `Moving`**，单页按驱动自报。

| 证据 | 结果 |
|---|---|
| `rds-driver --lib` | **135 passed / 0 failed**（新增 `complete_is_stable_while_paged_defaults_to_moving`） |
| `duckdb_paged_fetch` / `sqlite_paged_fetch` | **6 / 5 passed**（各加 `consistency == Moving` 断言） |
| `rds-engine --lib` | **407 passed / 1 failed**（唯一失败仍是既有 `duckdb::health`） |

**刀 G 没做的**：不把 `Consistency` 呈现到界面（等 B6 与按钮文案一起）；不做 PG 会话游标
（`fetch-contract.md` §12.3 已记路线：`open_session/fetch/close` + `session_cursor` 能力键）。

**刀 H：插件通道（T3）的 `execute_paged`——修掉「静默少给行」**

内核四驱都覆写了 `execute_paged`，插件通道一直没覆写，于是走默认实现：`query()` →
`QueryRequest.max_rows`（默认 1000）→ `into_query_result()` 把 `has_more` /
`cursor_id` / `truncated` **三个字段丢掉** → 收尾 `Applied::complete`（刀 G 之后即
`Stable`）。结果是 3000 行的插件结果被截成 1000 行、还报「已取完」——这是所有通道里
唯一真会「看错行数」的一条。

- `SidecarDatabase::execute_paged` 自己发请求：`max_rows = skip + want + 1`（多要一行
  才能判定「自然到底」），`slice_batches` 零拷贝丢掉前 `skip` 行，`has_more` /
  `truncated` 原样翻进 `Applied`（`No` / `Yes` / 正好相等时 `Unknown`，不谎报）。
- `consistency: Moving`（对端从头重跑）；`limit: ClientSideStop`（对端是否真在服务端
  挂起未核实，不夸成 `ServerSide`）。
- **不走 `query.fetch(cursor_id, offset, limit)`**：`offset` 语义（游标内相对 / 绝对行号）
  协议未写死、参考实现不在本仓，猜错会重复或漏行；先「重跑 + 跳行」，真机核验后再开游标。
- 测试靶子新增 `paged` 标记（按 `max_rows` 真截断 + 报 `has_more`/`cursor_id`），旧用例行为不变。

| 证据 | 结果 |
|---|---|
| `database_real_process::paged_fetch_asks_for_a_page_and_reports_has_more` | **1 passed**（500 行首页 / `truncated` / `exhausted=No` / `scanned=501` / `Moving`；续取 500；越界页 0 行且 `Yes`；小结果 10 行不谎报） |
| 反向（覆写改名 → 走默认实现） | **红**（默认实现把 3000 行全推、`exhausted=Yes`，exit 101） |
| `cargo test -p rds-plugin` | **19 个 test result 全 ok** |
| `cargo check -p rds-engine -p rds-plugin --lib` | 无 error（13.87s） |

**刀 H 没做的**：游标无释放口（`method.rs` 没有 `query.close`，只能等会话收摊）；
`Applied` 还没进插件线格式（H10）；`Flow::Stop` 只省宿主内存、不省对端扫描。

**刀 I：`Applied.limit` 收归能力表（声明与事实对账）**

`Applied.limit` 此前是各驱动手写的字面量，与 `FETCH_CAPABILITY_TABLE` 是两份真源；
刀 H 里插件通道写 `ClientSideStop` 更是**替对端宣称**。改为唯一来源：

- 新增 `fetch::declared_limit(driver_id)`：表里有 → 声明值；没有（插件/第三方）→ `Unknown`；
- 四驱正常取数路径改用它；「一页没取」的早退改报 `LimitImpl::None`；
- 插件通道同样走它 → 插件驱动一律 `Unknown`（对端到底在服务端停还是全取后按
  `max_rows` 回传，宿主看不见，H10 才把细节放进协议）。

| 证据 | 结果 |
|---|---|
| `fetch::tests::declared_limit_reads_the_table_and_defaults_to_unknown` | 通过（四驱与表逐一相等；三个未收录 id → `Unknown`） |
| `sqlite_paged_fetch` / `duckdb_paged_fetch` 首屏断言 | 改成**读能力表**比对（不经 `declared_limit`），通过 |
| 反向（sqlite 正常路径写死 `ServerSide`） | **红**：`left: ServerSide, right: ClientSideStop` |
| `rds-driver --lib` / 两套 paged / `database_real_process` | **136 / 6+5 / 8 全绿** |

**刀 J：插件通道的 `applied`（H10）——「对端的事实」搬过线路**

刀 I 之后插件驱动的 `limit` 只能是 `Unknown`，因为协议里**没有这个字段**。宿主看不见
对端在服务端挂起还是全取后回传，也看不见它扫了多少行——只能猜，而猜出来的值会被
界面当事实展示。`QueryPage` 增 `applied: Option<WireApplied>`（协议 `result.applied`，
可选对象，三个字段都可缺）：

| 字段 | 取值 | 缺失时 |
|---|---|---|
| `limit` | `server_side` / `client_side_stop` / `none` / `unknown` | 落回能力表（插件 → `Unknown`） |
| `scanned` | 整数 | 退到「这一页取回多少」（下界，注释写明） |
| `consistency` | `moving` / `stable` | 一律 `Moving` |

不认识的值/类型 → 该字段当作没给（不报错、不阻断）。字段可选是协议形状，**不是兼容
层**：不按「老插件/新插件」分叉，`has_more` 语义也不做双轨。

| 证据 | 结果 |
|---|---|
| `paged_fetch_asks_for_a_page_and_reports_has_more` | 对端报 `client_side_stop` / `scanned=3000` / `moving`，宿主三条断言逐一相等 |
| 反向（强制忽略 `peer_claims.limit`） | **红**：`left: Unknown, right: ClientSideStop` |
| `cargo test -p rds-plugin`（全包） | 296（lib）+ 各集成全绿 |

**刀 K：`session_cursor` 前置探针（真机 PG 18.6 @ 192.168.3.138）**

合并 B3 线（刀 A–J）进 main（`3f0df942`）后开的分支。这一刀不写实现，只把「PG 服务端
游标到底能不能做」实测清楚，两个坑都踩了：

| 坑 | 实测 |
|---|---|
| `WITH HOLD` 的前提是同一物理连接 | `DECLARE probe_hold_cur CURSOR WITH HOLD FOR SELECT …` **成功**；语法是 `DECLARE name CURSOR [WITH HOLD] FOR`（写成 `WITH HOLD CURSOR` 报 `syntax error at or near "WITH"`） |
| `FETCH` 被当成写语句 | `Database::query("FETCH FORWARD 500 FROM c")` 返回 `total_rows = 0`——`is_read_only_sql` 不认 `FETCH`/`DECLARE`/`CLOSE`，走了 `execute_writing` |

结论写进 `fetch-contract.md` §16：实现顺序必须是「钉连接 → 游标三命令走底层
`client.query`（不复用通用只读口径）→ 能力键 `session_cursor = Ready` → `CLOSE` 兜底」。
探针 `hold_cursor_survives_across_transactions` 标 `#[ignore]` 留档，不假装绿。
真机跑 `pg_paged_fetch`：**7 passed / 1 ignored**。

**刀 L：`session_cursor` 落地（PG）**

按 §16 清单实现，只有一处与预想不同——真机打出来的：

- `fetch.rs` 新增对象安全契约 `CursorSession`（`open_cursor` / `fetch_cursor` /
  `close_cursor`（幂等）/ `has_cursor`）；
- PG：本来就是**单连接**（非池），`DECLARE rds_fetch_cursor CURSOR WITH HOLD FOR …`，
  游标命令直接走底层 `client.query`（绕开 `is_read_only_sql`）；
- 能力表 PG `server_cursor = true`；守护测试改成**白名单双向**（实现了才许声明）。

真机 bug：`want + 1` 判到底会**吃掉一行**（`FETCH` 不能回退）→ 第 2 页从 502 开始
（`left: [Some(502)] / right: [Some(501)]`）。修法：驱动内留一行 carry
（`cursor_pending`），下一页先交 carry 再补取 → 首行回到 1 / 501 / 1001。

| 证据（真机） | 结果 |
|---|---|
| `pg_cursor_session` 3 条 | 3 passed（位置保持 / 幂等关闭 / 取前停） |
| 反向（PG 表改 `server_cursor = false`） | **红**：`left: false, right: true` |
| `rds-driver --lib` | **136 passed** |

**边界**：engine 尚未接线（`execute_paged` 仍是默认路径）；`Range`/跳行不支持；
连接被替换时游标消失（`has_cursor` 是唯一判据）；占连接 → 可选会话，非统一能力位。

**刀 M：消费侧接线（`fetch_exec` 按能力选路）**

`fetch_exec` 拿的是 `DynDatabase`，够不到会话，所以入口挂到 `Database` 上：
`fn cursor_session(&self) -> Option<&dyn CursorSession> { None }`，PG 覆写成 `Some(self)`。
`fetch()` 一句判断：有会话走 `fetch_via_cursor`（`open → 循环 fetch_cursor → close`），
没有就走原 `execute_paged` 循环。

两处必须做对：
- **游标一定关**：`open` 成功后把循环包一层，`Ok/Err` 都 `close`（失败路径 `?` 会提前返回）；
- **`Stable` 不许被抹**：会话汇总保留 `last.consistency`，不沿用「跨页必 `Moving`」的旧规则。

| 证据 | 结果 |
|---|---|
| `cursor_session_keeps_stable_and_closes`（假会话 1200 行） | 3 页、`Stable`、`close` 1 次 |
| `cursor_session_stops_at_cap`（上限 700） | 取 700、`truncated`、游标仍关 |
| 反向（汇总强制 `Moving`） | **红**：`left: Moving, right: Stable` |
| `rds-engine --lib fetch_exec` | **7 passed** |

**未做**：engine 侧真机端到端（PG 600 行经 `fetch()` → `Stable`）；目前是驱动真机套件
+ engine 假会话两头夹。

**刀 N：端到端真机取证**

合并 L/M 进 main（`a6913e47`）后补中间那段，`crates/engine/tests/pg_cursor_end_to_end.rs`：

| 用例 | 结果 |
|---|---|
| `pg_fetch_goes_through_the_cursor_session`（真机 PG 600 行） | 600 行 / `pages == 2` / `Stable` / `ServerSide` |
| `sqlite_fetch_stays_moving_without_a_cursor`（内存库同形状） | `Moving`（对照：分歧由能力决定） |
| 反向（会话分支强制 `None`） | **红**：`left: Moving, right: Stable` |

反向是核心证据：`Stable` 只可能来自会话路径，不是别处漏进来的。
