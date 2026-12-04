# 驱动能力矩阵（谁连得上、看得见什么）

> **定位**：一份**横向台账**，回答三个问题——「支持哪个库」「某库的某个能力为什么没有」「新驱动怎么接」。
> 与 `core-design-current.md` §5（驱动与元数据访问，讲**结构**）互补：这里只谈**覆盖面与边界**。
>
> **依据口径**：全部条目来自 2026-09-19 的代码实查（`crates/engine/src/driver/`）与既有探针台账
> （`crates/engine/tests/duckdb_extensions_probe.rs`、`federation_credentials_probe.rs`）。
> 标 ⚠️ 的是「装得上 / 写得有，但**未真机验收**」——按本仓规矩（`federation-architecture.md` D10），
> **未真机验收不算可用**。

---

## 1. 一个库进本仓的三条路

| 路径 | 谁建立连接 | 能做到什么 | 写操作 | 现状 |
| --- | --- | --- | --- | --- |
| **A 原生驱动** | 应用自己（sqlx / rusqlite / duckdb-rs / mysql_async / tokio-postgres） | 完整：查询、事务、元数据内省、结果集进 DuckDB 二次分析 | ✅ 源库档可写 | 6 个驱动活（§3） |
| **B 联邦 scanner** | **DuckDB 自己**（`ATTACH … (TYPE …)`） | 只读跨源查询、跨源 join；**应用不需要该库的驱动** | ⛔ L1 强制只读；L2 无该选项（会话层拒写 + 只读账号兜底） | L1 产品级、L2 Oracle 已真机验收（§4） |
| **C L3 桥接** | 应用（自家驱动拉 Arrow → DuckDB 临时表） | 兜底：两种 scanner 都没有的库（国产库 / 私有协议 / 受限环境） | 语义未定，随 A | 🟡 **仅接口草案**（`federation/bridge.rs`，第二期） |

**判据（选哪条）**：

- 需要**写**、**事务**、或库在 L1 → **A**；
- 只需要**读**、且要**跨库 join** → **B**（B 的前提是那颗库有 scanner，见 §4）；
- 库**没有 scanner、也没有原生驱动**（DB2 / 国产库）→ 只有 **C**，而 C 仍需要一个「能连它的自家驱动」——
  这正是 JDBC / ODBC 唯一真正要解决的场景，**不是** Oracle / SQL Server（那两个 B 已经覆盖）。

---

## 2. 驱动工厂清单（`DriverKind` 枚举 vs 现实）

`DriverKind` 有 8 个取值，但**只有 1 个有实现**：

| `DriverKind` | 实现 | 现状 |
| --- | --- | --- |
| `Native` | `driver/native/*` | ✅ 6 个驱动活（下表） |
| `Jdbc` | `driver/jdbc/*` | ❌ **空壳**：`JdbcDriver` 实现了 `Database` 但全部返回 `NotSupported` / 空 `Vec`；**无 `MetadataBrowser`**（导航树必然为空）；**无 `jni` 依赖**（`jvm_manager.rs` 9 行占位）；`JdbcDriverDiscovery::load_drivers()` 恒返回空 `Vec`。v1 即如此，v2 整份复制 |
| `Odbc` / `Adbc` | 无 | 枚举值，无代码 |
| `Wasm` | `driver/wasm/*` | ❌ 空壳（同 JDBC 形态） |
| `Http` / `Python` / `Js` | 无 | 枚举值，无代码 |

> 历史口径更正：`v1/README.md` 曾写 `[x] Sidecar adapter — JVM bridge (JDBC)`「已实现」，而 v1 的 `jdbc/` 与 v2 逐字相同（都是空壳）。
> v2 文档没有沿用这个宣称（`runtime/data-paths.md` §9.3 明确记为「空实现」）。

**2026-09-19 清理**：原先有**三套**「驱动类型」声明并存，现只留一套：

| 位置 | 性质 | 处置 |
| --- | --- | --- |
| `driver/registry/descriptors.rs`（`DriverKind` + `DriverDescriptor`） | 活：**声明本身**（注册表 key / 工厂 / 界面读的各列）+ `DriverKind` 枚举保留（前瞻） | 保留（升为权威） |
| `driver/metadata.rs`（`DriverType` + `DriverMetadata`，528 行） | **零引用**（v1 复制品，与 `descriptors.rs` 重复） | **已删除** |
| `driver/driver_config.rs`（`DriverConfig`/`DriverRegistryConfig` + 第二个同名 `BuiltinDriverDiscovery`） | **未在 `driver/mod.rs` 声明，根本不参与编译** | **已删除** |

驱动声明的**权威在代码**（2026-09-19 决策 ② 落地）：`registry/descriptors.rs` 声明
`config_schema` / `capabilities` / `supported_auth_types` / `is_file` / `default_port` / `url_template` /
`driver_properties`，启动时由 `driver/declaration.rs::sync_driver_declarations` **幂等 upsert** 进
`drivers` 表；界面与连接链路照旧读表（**读模型**，也让外部驱动有自己的落库位置）。
列归属：声明拥有上述列 + `name` / `driver_kind` / `version`；**库拥有** `enabled`（用户可关）、
`download_url` / `download_checksum`（外部驱动）、`driver_files`（本机安装状态）——upsert 不覆盖库侧列。
迁移 008/013/014/016/017 的种子降为**首装兜底**（表结构仍由迁移建），改声明不需要再写迁移。

---

## 2.1 连接串形态矩阵（谁解析这条 URL，就按谁的词汇写参数）

依据：2026-09-19 依赖源码实查（版本见根 `Cargo.toml`）。**驱动 id 不是数据库族 id**，
而解析连接串的是**具体客户端库**——同族两个实现的 TLS 参数词汇完全不同，
「按数据库族注入 SSL 参数」会直接弄坏 native 驱动。

| driver id | 客户端库 | 必需 scheme | URL 上的 TLS 参数 | 未知参数 | 证书与校验（谁落实） |
| --- | --- | --- | --- | --- | --- |
| `mysql` | sqlx 0.9 | `mysql://` | `ssl-mode` + `ssl-ca` / `ssl-cert` / `ssl-key` | **静默忽略** | 全部在 URL：CA / 客户端 PEM 证书 / 客户端私钥 / 五档模式 |
| `postgres` | sqlx 0.9 | `postgres://`（`postgresql://` 亦可） | `sslmode` + `sslrootcert` / `sslcert` / `sslkey` | **静默忽略** | 全部在 URL（同上） |
| `mysql_native` | mysql_async 0.37 | **仅 `mysql://`** | `require_ssl` / `verify_ca` / `verify_identity`（布尔） | **报错**（`UnknownParameter`） | CA → `SslOpts::with_root_certs`；客户端证书 → **只接受 PKCS#12**（`.p12`/`.pfx`，native-tls 后端限制）；PEM 两件套显式报错；verify 两档 → 两个 `danger_*` 开关 |
| `postgres_native` | tokio-postgres 0.7 | **仅 `postgres://`** / `postgresql://` | `sslmode=disable\|prefer\|require`（**无 verify 档**） | **报错**（`UnknownOption`） | CA → `Certificate::from_pem/from_der`；客户端证书 → `Identity::from_pkcs8`（PEM 即可）；`verify-ca` → 校链、`verify-full` → 链 + 主机名（均在驱动侧连接器） |
| `sqlite` / `duckdb` | rusqlite / duckdb-rs | 无（裸路径） | 无 TLS 语义 | — | — |

**驱动属性（`driver_properties`）同属“词汇”问题**：这张表同时是「哪些键写了会生效」的判据——
所以驱动声明里只写各库真认的键（文件型一个不写：路径由工厂取，查询串会被剥掉）。
旧种子那套 MySQL C-API 名（`connectTimeout` / `useCompression` / `characterEncoding`…）就是反例：
sqlx 静默忽略、mysql_async 报未知参数。接受键清单与测试见
`engine/src/driver/declaration.rs::tests::declared_property_keys_are_accepted_by_the_client_library`。

**源码证据**：`mysql_async-0.37.1/src/opts/mod.rs:1749`（scheme 校验）、`:2048`（未知参数报错）、
`:1999-2033`（TLS 三个布尔）；`tokio-postgres-0.7.18/src/config.rs:584`（sslmode 仅三档）、`:716`（未知键报错）；
`sqlx-mysql-0.9.0/src/options/parse.rs:50-79`、`sqlx-postgres-0.9.0/src/options/parse.rs:52-67`。

**真机验收（2026-09-19，端点见 `connection-user-guide.md` §9.0）**：

| 项 | 结果 |
| --- | --- |
| `{驱动 id}://…` 连接串（本文件 §2.1 第一行） | ✅ **MySQL / PG 双驱动真机连上并执行查询**（`official_driver_real.rs::official_drivers_connect_from_a_record_built_url`）——这正是修复前必失败的路径（`mysql_async` 报 `UnsupportedScheme`） |
| `mysql_native` + `ssl-mode=require`（即 `require_ssl=true&verify_ca=false`） | ✅ **加密连接成功**且可查询；`verify-full` 则**如预期失败**（schannel：证书链在不受信任的根证书中终止）——证明校验真的在执行（修前不会加密、也不会报） |
| `postgres_native` + `require` / `verify-*` | ⚠️ **真机 PG 未启用 TLS**（诊断：sqlx + `?sslmode=require` 也报 `server does not support TLS`）→ 该项在现有端点无法覆盖；**不是我们的缺陷**（有诊断钉住：`pg_server_tls_capability_diagnostic`） |
| Secret 族解析（§本文件第 ③ 项） | ✅ 真实驱动目录下 `mysql_native → MYSQL`、`postgres_native → POSTGRES` |
| 回归 | ✅ `editor_exec_real`（四库执行链 + 本地加速通道）与 `federation_sources`（`mysql_native` 联邦源）在改后仍全绿 |

**代码落点**：`connection::url_params::{SslMode, append_ssl_params, normalize_url_scheme}`
（模式 → 各库字面量的**唯一分派点**）、`connection::config::TlsRequest`
（URL 表达不了的那部分：证书路径 + 校验意图，随 `DriverConnectionConfig.tls` 进驱动）、
`engine::driver::factory::{mysql_native_url, postgres_native_url}`
（建连前把 scheme 从驱动 id 换成客户端库认的那份）、
`engine::driver::native::{mysql_native::mysql_async_ssl_opts, postgres_native::pg_tls_connector}`
（按请求构造 TLS 连接器）、`workbench::services::connection_service::{tls_request_of, apply_inline_ssl_override}`
（唯一派生点：网络档案 SSL 跳优先 → 「连接安全」内联覆盖）。

**两边必须成对**：`append_ssl_params` 写 URL（sqlx 读的那份 + native 的布尔档位），
`TlsRequest` 进驱动（证书与校验）；派生点同一个，不允许各写一套。
**做不到就报错，不静默降级**：典型是 `mysql_native` + PEM 证书+私钥（native-tls 后端只吃 PKCS#12）——
报可见错误并引导改用 sqlx 驱动，而不是默默丢掉证书。

---

## 3. 原生驱动矩阵

### 3.1 引擎与实现

| 驱动 id | 库 | 客户端 | 备注 |
| --- | --- | --- | --- |
| `duckdb` | DuckDB | `duckdb-rs`（动态链接，见 `dependencies/duckdb-linking.md`） | 分析引擎本体，也是联邦宿主 |
| `sqlite` | SQLite | `rusqlite` | 单文件库 |
| `postgres` | PostgreSQL | `sqlx::Pool<Postgres>` | |
| `postgres_native` | PostgreSQL | `tokio-postgres` | 与上者并存（协议栈不同） |
| `mysql` | MySQL / MariaDB | `sqlx::Pool<MySql>` | |
| `mysql_native` | MySQL / MariaDB | `mysql_async` | 与上者并存 |

### 3.2 元数据内省覆盖（`MetadataBrowser`）

「MB」= 由 `MetadataBrowser` 提供；「list」= 只有 `Database::list_*` 回退实现；「—」= 无（该库没有这类对象，或未实现）。

| 驱动 | catalogs | schemas | tables | 列详情 | 索引 | 约束 | 序列 | 触发器 | 例程源码 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `duckdb` | MB | MB（空¹） | MB | MB | MB² | MB | —³ | —³ | —³ |
| `sqlite` | MB | MB（空¹） | MB | MB | MB | MB | —³ | —³ | —³ |
| `mysql` | MB | MB（空¹） | MB | MB | MB | MB | —³ | —³ | list |
| `mysql_native` | MB | MB（空¹） | MB | MB | MB | MB | —³ | —³ | list |
| `postgres` | MB | MB（真层级） | MB | MB | MB | MB | MB | MB（含所属表） | list |
| `postgres_native` | MB | MB（真层级） | MB | MB | MB | MB | MB | MB（含所属表） | list |

¹ `has_schema_level() = false`：Catalog 即 schema（MySQL 的 database、SQLite / DuckDB 的单库），导航树跳过 Schema 层——`get_schemas` 返回空是**有意**的，不是没实现。
² DuckDB 索引从 `duckdb_indexes()` 表函数取，列名从 `expression` 解析。
³ 该库没有这类对象（DuckDB / SQLite 无存储过程与序列；MySQL 无序列）。
⁴ **列详情从 2026-09-21 起带三样东西**：`ordinal`（1 基，0 = 驱动没给）、`references`（`{table, column}`，**单列**外键的目标）、`is_foreign_key`（**含复合**外键）。分工是钉死的：`is_foreign_key` 答「有没有」，`references` 答「引到哪」——UI 不要用 `references.is_none()` 读成「不是外键」（见 `traits.rs` 的字段文档）。

> **序列 / 触发器为什么要写进 `MetadataBrowser`**：`Database::list_*` 回退路径的前提是「浏览器层返回空」——
> 而 trait 默认实现恰好就是空，「未支持」与「真的没有」分不清。两个 PG 驱动此前一个靠回退、一个完全没有，
> 现在都在浏览器层给真实实现（2026-09-19 补齐）。触发器的所属表由 `NodeInfo::parent_name` 带到属性面板。

### 3.3 能力位（`DataSourceMeta`）

| 驱动 | 事务 | 流式 | Arrow | 联邦 | 并发写 | 内存库 |
| --- | --- | --- | --- | --- | --- | --- |
| `mysql` / `mysql_native` | ✅ | ✅ | ⛔ | ⛔ | ✅ | ⛔ |
| `postgres` / `postgres_native` | ✅ | ✅ | ⛔ | ⛔ | ✅ | ⛔ |
| `sqlite` | ✅ | ⛔ | ⛔ | ⛔ | ⛔ | ⛔ |
| `duckdb` | ✅ | ✅ | **✅** | **✅** | ✅ | ⛔ |

> `supports_arrow` 只有 DuckDB 为真：本仓的 Arrow 通路（结果集 → 分析引擎）读的是**查询结果**的 batch，不依赖该位；
> 该位目前的实际用途是**插件通信能力的声明**。

**2026-09-19 收敛：能力只有一本字典、且按驱动给**（`engine/src/driver/capability.rs`）：

| 面 | 现在 |
| --- | --- |
| 键的语义 | `CAPABILITY_DICTIONARY`（键 → 中文标签 + 可选运行时位 + 真机验收状态）**唯一一处**；对话框不再另存 12 键标签表 |
| 声明（哪个驱动有哪些键） | `drivers.capabilities`（读模型）：权威在代码（`registry/descriptors.rs` 的 `capability_keys()`），启动幂等 upsert 进表——键由 `capabilities` 显式声明 + 网络布尔位派生 |
| 运行时位 | `DataSourceMeta` **按驱动**给：`mysql()` 与 `mysql_native()`、`postgres()` 与 `postgres_native()` 各自一份（目前同值，单列一份是为让差异可表达） |
| 键 ⇄ 位一致性 | 单测 `capability::tests::declared_capabilities_and_runtime_bits_agree` **直接读代码声明**双向盯住（声明了键 ⇒ 位为 true；位为 true 且有键 ⇒ 必须声明） |
| 归属（驱动能力 / 应用级） | `CapabilitySpec::scope`：`export` / `mock` / `resource` 是**应用级**（与驱动无关，没有驱动声明它们），不进能力矩阵逐行对比，改由一句说明带出；单测盯住「应用级键不得被任何驱动声明」+「驱动声明的键必须在驱动能力字典里（否则矩阵漏行）」 |
| 功能是否存在（`Stage`） | `CapabilitySpec::stage`：`Ready`（有功能）/ `NotBuilt`（**字典里留着只为记「打算做什么」，但谁都不许声明**）。当前 `NotBuilt`：`index_analysis`（索引分析）、`table_editor`（表编辑器）——产品里没有这两个入口，此前被六个驱动声明（11 处）是**假承诺**（矩阵里读成「这个驱动支持」），2026-09-20 已全部撤掉；界面显示成「（功能未实现）」且恒不打勾；单测 `capability::tests::not_built_keys_are_claimed_by_nobody` 盯住 |
| 没有界面的位 | `META_BITS_WITHOUT_UI_KEY`（`streaming` / `arrow` / `concurrent_write` / `in_memory`）+ 单测穷尽性检查：新增一个位不表态就红 |
| 门控（键真管事的处） | `federation` → `SqlService::{register_external_database, create_external_table}` 拒非联邦源；`transactions` → `EngineQueryRunner::supports_transactions()` **改读连接的实际 `supports_transaction`**（此前恒 `true`）。**其余 8 个键目前只展示、没有键级消费者**（2026-09-20 实查：`sql_autocomplete` / `schema_browser` / `analytics` / `health_check` / `tree` 在 crates 内无读者；三个网络键的实际闸门在**连接对话框**——文件型驱动隐藏网络 Tab，不是键级门控）——要门控得先定「哪个键管哪个入口」，属产品拍板，不是接线活 |
| 验收标记 | 能力 Tab 行尾 `✓` = 已真机验收（文字另带可复现用例名）；键声明了但无真机证据的键不给 `✓`（D10） |
| 验收证据不烂掉 | `crates/engine/tests/acceptance_evidence_is_real.rs`：字典里每个已验收键引用的用例名必须在工作区真实存在（测试目标文件名或 fn 名）；引用的测试被改名 / 删除而忘了同步字典 → 红。写法约定写在 `Acceptance::verified` 的文档上（多个用 ` + ` 连，补充说明放全角括号） |
| 依赖源码引用不烂掉 | `crates/engine/tests/dependency_citations_match_lock.rs`：代码里形如 `sqlx-mysql-0.9.0/src/…` 的引用必须与 `Cargo.lock` 一致（扫 `crates/**`）；升依赖而没复读源码 → 红（带 `文件:行号` 与“复读结论”的提醒）。行号本身不校验（CI 上未必有源码） |

### 3.4 trait 实现面（补一个驱动要写什么）

| trait | 必需性 | 方法数 | 说明 |
| --- | --- | --- | --- |
| `Database` | **必需** | 4 必需 + 其余有默认实现 | `query` / `query_with_cancel` / `begin_transaction` / `meta`；`list_*`、`get_routine_source` 与 `get_table_ddl` 有默认（空 / `None`，2026-09-21 加） |
| `MetadataBrowser` | 强烈建议 | 4 必需（`get_catalogs` / `get_schemas` / `get_tables` / `get_table_detail`）+ 4 可选 | **不实现它，导航树拿不到任何对象**——`MetadataService` 回退到 `list_*`，而只实现 `Database` 的桥接驱动那里通常是空的 |
| `DbPool` | 池化时必需 | 4 | `acquire` / `close` / `is_closed` / `status` |
| `Transaction` | 支持事务时必需 | 3 | `query` / `commit` / `rollback` |

**关键**：`Database::list_*` 与 `MetadataBrowser::get_*` 现在返回**同一套类型**（`NodeInfo` / `ColumnDetail` / `IndexDetail` / `ConstraintDetail`），
实现了浏览器的驱动直接转发（`list_tables` → `get_tables`），**不再需要写一遍降级映射**（2026-09-19 统一，此前 5 个驱动共约 120 行空转）。

### 3.5 取数能力位（`execute_paged` 是契约，游标只是加速档）

**契约**：`Database::execute_paged`（`crates/driver/src/traits.rs`，默认实现落到 `query` 后 `slice`）。
一个驱动「能不能续取」看这一个方法，**不看**有没有游标。

| 面 | 谁声明 | 现状（代码实测） |
| --- | --- | --- |
| 上限在哪层生效（`LimitImpl`） | `crates/driver/src/fetch.rs` 的 `FETCH_CAPABILITY_TABLE` | 四库各自一行，`ServerSide` / `ClientSideStop` 分开写——`ServerSide` 与「拉回来再丢」的服务端代价差一个数量级 |
| 流式（`Transport::streaming`） | 同上 | **四库全 `false`**（`duckdb` 走 `stream_arrow` 是批级直读，不是逐行流式交付） |
| 控制（`Control::{cancel, server_cursor}`） | 同上 | `server_cursor` **四库全 `false`**（2026-12-04 起是决定），由单测 `no_driver_claims_a_cross_call_cursor` 守死 |

> **2026-12-04 变更（K2）**：`CursorSession` 连同 PG 实现、`cursor_session()` 入口、三套真机套件
> （`pg_cursor_session` / `pg_cursor_end_to_end` / `pg_cursor_vs_offset_cost`）已整体删除。
> 下面 §3.4 保留原文**只作决策档案与代价测量留档**，读到时请以本条为准：
> 跨调用游标被否决的原因不是"不是契约"，而是**它把首屏拖慢**（`DECLARE … WITH HOLD` 开放时
> 就要把整份结果物化）且把连接与快照钉在服务端。续取统一走窗口 SQL + 深翻闸门，
> 决策全文见 `database/session-fetch-writeback-plan.md` §3.2 / §3.4。

**`CursorSession`（`crates/driver/src/fetch.rs`）的定位——读这段前先记住三条**：

1. **它是可选加速档，不是契约**。契约是 `execute_paged`；没有游标的驱动照样续取，靠
   `LIMIT/OFFSET` 窗口 SQL（`sql_service::window_sql`）或方言不认时的客户端跳行
   （`Continuation::ClientSideSkip`，等价 DBeaver 的 `setMaxRows(offset+limit)` + 跳行）。
   删掉 `CursorSession` 整个产品功能不缺，只少一条「不重跑查询」的快路径。
2. **目前只有 `postgres_native` 实现**（`WITH HOLD` 游标 + 单连接）。另外三个在
   `postgres`（sqlx）/ `mysql` / `mysql_native` / `sqlite` / `duckdb` 上都**没有**游标概念，
   它们的 `server_cursor = false` 是**如实**，不是没做。
3. **代价写在能力位里**：一条游标会话要**独占一条连接**并**把事务开着**（`WITH HOLD` 才能活过
   `COMMIT`），所以它是「长查询 + 多次翻页」才划算的档——普通取数走无状态窗口即可。
   `fetch_exec` 的 `cursor_loop` 因此必须保证会话关闭（`cursor_session_keeps_stable_and_closes` 钉住）。

> **与 DBeaver 的差别（不是缺陷）**：DBeaver 读路径是「单次 execute 内 JDBC forward-only 游标逐行 `nextRow()`」，
> **跨段续取 = 重新执行整条 SQL**（`ResultSetJobDataRead.java:129-137`），`RESULT_SET_REREAD_ON_SCROLLING`
> 打开时用 `maxRows += offset; offset = 0`；写走 `executeStatement()` 取 update count——**写从不走结果集游标**。
> 我们的 `execute_paged` + 窗口/跳行是同一族做法（都靠「重跑 + 跳过」），游标档是我们多出来的**可选**能力。

**实测代价（2026-12-01，真机 PG 18.6 @ 192.168.3.138，`crates/driver/tests/pg_cursor_vs_offset_cost.rs`）**：

1,000,000 行 × 3 列，每页 500，逐页下翻 20 页：

| 场景 | 耗时 | 说明 |
| --- | --- | --- |
| 游标（`open_cursor` + `fetch_cursor`×20） | **279.8 ms** 合计 | 位置在服务端前进，每页 10–24 ms |
| `LIMIT/OFFSET` 窗口（`execute_paged` First + Next×19） | **12,455.4 ms** 合计 | 每页 542–702 ms，随页号缓慢上升（每页都从头重算） |
| 深跳一页（`OFFSET 900,000`） | **17,350.1 ms** | **游标做不了**：没有随机访问 |

⇒ 逐页下翻场景游标约快 **44×**，这个差距随结果集变大而扩大；但深跳/随机访问只能走窗口 SQL，
而游标要独占连接 + 事务。所以定位不变：**默认走窗口，游标只在「长查询 + 连续下翻」的档里开**，
且**不要**为了随机访问去改造游标（那会把 17 s 换成一个更复杂的失败模式）。
测的是服务端重算量；两个出口都用 `PageSink` 丢弃页，客户端都不留整集，内存不是这两条路的差别所在。


---

## 4. 联邦 scanner 矩阵（DuckDB 连）

依据：`crates/engine/tests/duckdb_extensions_probe.rs` 与 `federation-architecture.md`。

| 层 | 库 | 扩展 | 挂载形态 | 只读 | 验收状态 |
| --- | --- | --- | --- | --- | --- |
| **L1 官方** | MySQL | `mysql` | `ATTACH … (TYPE mysql, READ_ONLY)` | ✅ | ✅ INSTALL + LOAD 通过；**跨源真机验收**（见下） |
| **L1 官方** | PostgreSQL | `postgres` | 同上 | ✅ | ✅ |
| **L1 官方** | SQLite | `sqlite` | 同上 | ✅ | ✅ INSTALL + LOAD 通过；**跨源真机验收**（见下） |
| **L1 官方** | 文件（CSV / Parquet / JSON / httpfs） | 内核自带 / `httpfs` | `read_*` 表函数 | 天然只读 | ✅ |
| **L2 社区** | **Oracle** | `oracle_scanner`（`INSTALL … FROM community`） | `ATTACH '<secret>' AS 别名 (TYPE oracle_scanner)`，**凭据只能走会话级 Secret**，表挂 `main` schema ⇒ **两段名** | ⛔ **扩展不接受 `READ_ONLY`** | ✅ **真机验收完成**（v0.2.2，2026-09-18，见 §2.1）；引擎侧写拒绝 + 编辑器闸门 + 只读账号三道兜底 |
| **L2 社区** | **SQL Server** | `mssql`（native TDS，**无需 ODBC / FreeTDS**） | 待验 | 待验 | ⚠️ INSTALL + LOAD 通过，**连通与下推未真机验收** |
| **L2 社区** | Firebird / Snowflake / BigQuery / Mongo … | 各自扩展 | 待验 | 待验 | ⚠️ 装得上，未验收 |
| **L3 桥接** | 任意（只要有自家驱动） | 不需要扩展 | 应用拉 Arrow → DuckDB 临时表 → 参与 join | 随 A | 🟡 **接口草案**（`federation/bridge.rs`） |

**联邦硬约束**（改这块前先读 `federation/README.md`）：**L1 一律 `ATTACH … (READ_ONLY)`**；
**L2（Oracle）扩展不接受该选项**，靠会话层拒写（`session.rs::l2_write_refusal`）+ 编辑器闸门 + 只读账号；
扩展显式管理（关掉 `autoinstall_known_extensions` /
`autoload_known_extensions`，否则 SQL 里一出现扩展函数名就**静默联网下载**）；主源语义（未限定名只在主源解析，同名表报错）；
资源边界（会话级 `memory_limit` / `temp_directory`）；状态如实（挂不上的源留清单 + 原话原因）。

**L1 跨源真机验收（2026-09-20，端点 `192.168.3.138` + `D:\FossilT\T.fossil`）**：
`crates/workbench/tests/federation_sources.rs`（`RDS_TEST_MYSQL_URL` + `RDS_TEST_SQLITE_PATH`，**两个变量都要设**，
只设一个时用例会静默跳过——只看“测试通过”会被跳过骗到）验了四条：

| 项 | 结果 |
| --- | --- |
| 跨源查询（两条标记过的连接，**应用不先建连**，由 DuckDB 自己 `ATTACH`） | ✅ `mysql_src.mysql.user JOIN sqlite_src.main.blob` 聚合回 1 行（count = 5）；结果区小字如实列出两个源 |
| 换主源（未限定名的解析者） | ✅ 切到 `sqlite_src` 后全限定名查询照常 |
| 重挂（新表可见） | ✅ 重新挂载 `mysql_src` → 354 张表 |
| 撤掉标记后如实拒绝 | ✅ “联邦查询至少需要两个源（现在只有 mysql_src）” |

这是在本轮驱动侧改动（声明单源 / 属性下发 / 连接串拼装）之后复跑的——即 §2.1 那条
“源组装时把驱动 id 归一成扫描器认的 scheme”（`accel::normalize_scheme`）仍然成立。

---

## 5. 空壳与死路（别当成方案用）

| 位置 | 看起来像 | 实际是 |
| --- | --- | --- |
| `engine/src/driver/jdbc/` | 「支持 Oracle / SQL Server / DB2」 | 4 个空 struct；`JdbcDriver` 无 `MetadataBrowser`；无 JNI；零实例化；发现器恒返回空 |
| `engine/src/driver/wasm/` | WASM 驱动宿主 | 同 JDBC 形态（`WasmDriver` 全 `NotSupported`） |
| `engine/src/driver/manager.rs` | 驱动生命周期管理（load / unload / status） | **零调用**（`DriverManager` / `init_driver_manager` / `DRIVER_MANAGER` 只有定义与重导出；运行时注册走 `DriverRegistry`）——留作 M9 插件驱动的接口预演，**不要当成现成能力用** |
| `engine/src/driver/loader.rs` 的 `DriverLoader` / `WasmDriverDiscovery` / `JdbcDriverDiscovery` | 多类型驱动发现 | **零调用**（唯一活的是 `BuiltinDriverDiscovery::builtin_factories()`）；且两个 discovery 的目录是 CWD 相对路径 + `~` 不展开 |
| `plugin/src/sidecar/driver.rs` | Sidecar 数据库驱动 | **已于 P0（2026-09-20）删除**：用的 `DriverFactory` 签名（`id/name/kind/default_port/create_pool`）与 v2（`descriptor/create`）不匹配，而且它的传输假设（HTTP + 单端口 + JSON 行）与 D5/D4（stdio 分帧 + Arrow）相反 —— 不是“补个声明”能救的。驱动桥在 P1 按三层对象模型**新建** |
| `plugin/src/{host,model,plugin_view}.rs` | 插件宿主 | 3 行空壳；`health_checker.rs` / `hot_reload_manager.rs` 为 **0 字节** |
| `plugin/src/federation/legacy.rs` | 联邦旧实现 | 标「已被取代」，待退役 |

---

## 6. 新驱动怎么接（两步）

1. **定类型 + 声明**：在 `registry/descriptors.rs` 写一个工厂函数（id / 显示名 / 默认端口 /
   是否需要库名 / 是否需要文件 / 是否支持 SSL / SSH / 代理 / 字段 / 能力键 / 属性默认值），
   并在 `loader.rs::BuiltinDriverDiscovery::builtin_factories()` 加一行。
   **就这两处**：启动时 `driver/declaration.rs` 会把声明 upsert 进 `drivers` 表
   （`config_schema` / `capabilities` / `supported_auth_types` / `is_file` / `default_port` / `url_template` / 属性）——
   **不要再手写种子迁移**（那是旧流程，见 §7 缺口 6）。
   注意三件事：
   - `target_database` 写**族 id**（`data_source_types.id`，如 `postgresql`），不是驱动 id；写错会让整行挂不上外键（批量里被跳过并告警）；
   - 能力键要么在 `capability.rs::CAPABILITY_DICTIONARY` 里，要么声明时就想清楚只给内部用——不在字典里的话界面只能原样显示键名（测试会红）；
   - `driver_properties` 只写**该客户端库真认的键**（§2.1 的「未知参数」列）；网络能力键不用手写，由 `supports_*` 布尔位派生。
2. **实现 trait**：按 §3.4 的面实现 `Database` + `MetadataBrowser`（**必做**）+ 需要的 `DbPool` / `Transaction`。
   内省 SQL 各库不同，但返回类型是同一套；表 / 视图 / 列 / 索引 / 约束照抄同族驱动（MySQL 抄 `mysql.rs`、PG 抄 `postgres.rs`）。
   **若新驱动的连接串语法与现有库不同**：在 §2.1 的连接串矩阵里补一行（scheme + TLS 参数词汇），
   并在 `connection::url_params::append_ssl_params` 里加一条分支——不要拿数据库族去猜。

**注册后的接线自动完成**：`AutoDriverRegistrar`（内置发现器）把工厂放进 `DriverRegistry`，
`MetadataService` 自动接上——**不需要改 `database` / `workbench` 一行**（唯一闸门在 `MetadataService`，导航树只认 `NavPath`）。

**认证与网络**（SSH 隧道 / SSL / 代理 / 凭据加密）不在驱动里，在 `connection` crate（M3）的协议链上；驱动只拿最终 URL。

---

## 7. 已知缺口（权威清单）

| # | 级别 | 缺口 | 影响 | 建议 |
| --- | --- | --- | --- | --- |
| 1 | 🟡 | **JDBC / ODBC / ADBC / HTTP / Python / JS 六种 `DriverKind` 无实现** | 长尾库（DB2 / 国产库）只能靠 L3 桥接，而 L3 仍需自家驱动 | 按 §1 判据决定：先推 L3 桥接，JDBC 留到有客户点名再做 |
| 2 | 🟡 | **L2 scanner 未真机验收**（SQL Server / Firebird / Snowflake / BigQuery / Mongo） | 「装得上」≠「连得上、推得下去」 | 有端点就补真机用例；界面按 D10 如实标注 |
| 3 | ⚪ | **`JdbcDriverDiscovery` 路径依赖 CWD**（`./jdbc-drivers`）+ `~` 不展开 | 空实现，暂无影响 | 随 P3-a（插件路径统一）一起定 |
| 4 | ⚪ | **`DriverKind` 里 7 个无实现的取值** | 读代码的人容易高估覆盖面 | 保留（前瞻），但**新文档不要再写「支持 JDBC」** |
| 5 | ⚪ | **DuckDB / SQLite 无 `get_routine_source`** | 无影响（这两库没有存储过程） | 不做 |
| 6 | ✅ | ~~**驱动声明两处写**~~（**已处置 2026-09-19**）：权威在代码（`registry/descriptors.rs`）+ 启动幂等 upsert（`driver/declaration.rs`）；迁移种子降为首装兜底 | `loader.rs` 里「加驱动只改一行」的承诺现在成立（descriptors 一处 + loader 一行）；声明不会再与表漂 | 已落地：列归属写进 `declaration.rs` 头注（声明拥有 name/type_id/kind/is_file/port/url_template/version/config_schema/auth/capabilities/属性默认值；库拥有 `enabled` / `download_*` / `driver_files`），新增驱动不再写种子迁移（§6） |
| 7 | ✅ | ~~**Official 驱动的 TLS 能力边界**~~（**已补齐 2026-09-19**）：新增结构化 `TlsRequest`（`DriverConnectionConfig.tls`）+ 驱动侧构造器——`postgres_native` 支持 CA / PEM 客户端证书 / `verify-ca` / `verify-full`；`mysql_native` 支持 CA / verify 两档，**客户端证书只接受 PKCS#12**（native-tls 后端限制，PEM 两件套报可见错误并引导用 sqlx） | 用户选 Official 驱动也能真要证书；只剩 MySQL 客户端的存档格式限制 | **MySQL 侧已真机验收**：`require` 加密成功 + `verify-full` 如预期失败；**PG 侧卡在端点**（服务端未启 TLS，已诊断）；若 MySQL 官方驱动后续支持 PEM（或换 rustls 后端），把 `mysql_async_ssl_opts` 的分支扩开即可（唯一改动点，有单测钉住） |
| 8 | ✅ | ~~**`postgres_native` 的 TLS 连接器无条件 `danger_accept_invalid_certs(true)`**~~（**已修 2026-09-19**）：校验策略改为由请求决定（`pg_tls_policy`）——无请求 = 历史行为（不校验），`verify-ca`/`verify-full` = 真校验（链 / 链+主机名） | 「填了 verify 却明文信任」的静默降级被消除 | 历史默认（无请求时不校验）有意保留：改成默认校验会让内网自签用户集体连不上，属产品决策 |
| 9 | ✅ | ~~**sqlx 静默忽略未知 URL 参数**（§2.1），而 `driver_properties` 的旧种子值是**MySQL C-API 名**（`connectTimeout` / `useCompression` / `characterEncoding`…）~~ | 驱动属性页里的这些键**写了也不生效**（不报错、无提示）；对 Official 驱动则是**直接报错** | **已收口（2026-09-19，三阶段）**：① 声明里只写各库真认的键（`mysql` 空、`postgres`/`postgres_native` 写 `application_name`、`mysql_native` 写 `max_allowed_packet`）；② 新增**属性规格** `engine/src/driver/property_spec.rs`（每驱动：键清单 + 中文标签 + 未知键的效果），属性页逐行标**去向**并列出常用键，未知参数会报错的驱动标危险色；③ **文件型属性真下发**：SQLite 的 `journal_mode` / `synchronous` / `busy_timeout` / `foreign_keys` / `cache_size` / `temp_store` / `mode`（PRAGMA + 开库标志）与 DuckDB 的 `access_mode` / `threads` / `memory_limit` / `temp_directory` / `max_temp_directory_size` / `preserve_insertion_order`（开库配置 + `SET`）由驱动侧在**开库时**应用，取值白名单校验 + **应用后读回比对**（做不到就报错，不静默降级）；旧驼峰名作为别名仍能生效；④ 顺手修掉根因 bug：`append_query_params` 硬拼 `?`（已有查询串时会把已有参数并进上一个键的值 → `unknown value`）· **剩余（阶段 4，未做）**：把属性页手填的**任意**键做“规格化下发”（当前不认的键只记 warn + 界面告知，不会拿用户输入去拼 SQL）；文件型属性的**声明默认值**有意不设（`WAL` / `foreign_keys=ON` 会改变用户库的行为，属产品决策） |
| 10 | ✅ | ~~**导航类型显示硬编码**~~（**已处置 2026-09-19**）：`driver_catalog::DriverMeta` 增 `type_name` / `type_category`（同一次只读扫描带出 `data_source_types`，**不按 `enabled` 过滤**——已保存的连接可能引用已禁用类型）；`nav_view::{nav_type_label, nav_type_short_label}` 改目录优先、内置表降为兜底（新增库族不用改 UI）；属性面板「数据库类型」行也改显目录名（`panels/editor.rs`） | 同一库在对话框 / 导航 / 属性面板三处不再出现两套名字 | **保留**：徽标**形状 + 2 字母**仍为硬编码映射——那是原型 §2.3 的有意设计（「字母是权威识别，形状是冗余强化」），不是遗漏；后续若要接类型目录的 emoji 图标，属产品决策 |
| 11 | 🟡→⚪ | **`driver` 与 `driver_id` 双列**（global `global_connections` / project `connections`）：两条写入路径写同一个值（驱动 id），而**读路径走的是旧的 `driver`** | 一列一个概念存两份，改一处不知另一处是否也该改 | **已登记待办（需拍板）**：建议分三步收敛——① 读改 `COALESCE(NULLIF(driver_id,''), driver)`（老库兼容，无迁移）；② 新写入只写 `driver_id`；③ 列永不删，文档标 legacy。**字段改名**（`db_type` → `driver_id`）与列收口同批做（v2 无 TS 绑定消费者，属编译器兜底的机械改）；待并发会话落地后再动，避免合并冲突 |
| 12 | ✅ | ~~**能力/属性声明的单源未定**~~（**决策 ②/③ 已落地 2026-09-19**）：① 代码声明为准 + 启动幂等 upsert（`driver/declaration.rs`，启动失败仅告警）；② 属性键按各库真认的名字重写（§7 #9）；③ 网络能力键（`ssh_tunnel` / `ssl_tls` / `proxy`）进入能力字典，并由 `supports_*` 布尔位**派生**（不再手写第三份）；④ 能力键 ↔ 运行时位的双向一致由 `capability::tests::declared_capabilities_and_runtime_bits_agree` 直接读代码声明盯住 | 改能力 / 属性只需改 `descriptors.rs`；「声明了但没证据」仍如实展示（`✓` 只给有真机用例的键） | 已落地；剩余待办是 §7 #9 的阶段 2（属性规格化）与「用能力键门控 UI」（当前只展示，不做门控——有意，需产品拍板） |
| 13 | ✅ | ~~**声明跑在功能前面（假承诺）**~~（**已处置 2026-09-20**）：`index_analysis`（索引分析）与 `table_editor`（表编辑器）产品里没有入口（全仓无索引分析功能、无表编辑器），却被**六个驱动**声明（11 处） | 能力矩阵里读成「这个驱动能做这件事」——测试者会去找一个不存在的入口，或者把「没实现」当缺陷报回来 | 已落地：字典加 `Stage`（`Ready` / `NotBuilt`），两键标 `NotBuilt` 并从六个驱动撤掉声明；界面标「（功能未实现）」；`capability::tests::not_built_keys_are_claimed_by_nobody` 盯住「未实现的键不许被声明、不得标已验收」 |
| 14 | ✅ | ~~**`mysql`（sqlx）在明文信道上连不上 MySQL 8+**~~（**已处置 2026-09-21**）：工作区 `sqlx` 的 features 有 `mysql` 但没有 **`mysql-rsa`**，于是 `caching_sha2_password`（MySQL 8+ 默认认证插件）在非 TLS 连接上无法用服务端公钥加密口令，建连报 `RSA auth backend disabled; … or use TLS` | **两个各自合理的默认值相遇成缺陷**：`connection_service::apply_lan_tls_default` 对 LAN 直连注入 `ssl-mode=DISABLED`，`MySqlDatabase::new` 在 URL 无 ssl 键时也补 `ssl-mode=disabled` ⇒ 网段内的 MySQL 8+ 一律连不上（9.7.2 端点实测）。这也解释了「为什么只有 MySQL 挂、PG 没事」：PG 的 SCRAM 不需要 RSA | 已修：workspace `Cargo.toml` 的 sqlx features 补 `mysql-rsa`（只多 `rand` / `rsa` 两个**已在依赖树里**的包，`Cargo.lock` +2 行）；新增真机回归 `crates/engine/tests/mysql_rsa_auth_probe.rs`（明文信道 RSA 认证 + TLS 对照，未设 `RDS_TEST_MYSQL_URL` 时跳过）；`editor_exec_real` 四库 26 项全绿。**教训**：真机套件「未设环境变量即静默跳过」＝ 平时不跑 = 缺 feature 这类缺陷可以活过很多轮 |
| 15 | ✅ | ~~**日期 / 金额 / JSON / UUID 静默变 NULL**~~（**已处置 2026-09-21**）：两个独立成因叠加——① workspace 的 sqlx **没开类型解码 features**（`chrono` / `bigdecimal` / `uuid` / `json`），`tokio-postgres` 也没开 `with-serde_json-1` / `with-uuid-1`；② **四个转换器的解码链里没试这些类型**（探测表只有 `bool/i16/i32/i64/f32/f64/Vec<u8>/String`）⇒ 试探全失败 → 整列声明 Utf8 → 解码再失败 → `.ok().flatten()` 给 `None` | **「读不出来」与「值就是 NULL」在出口层不可区分** —— 界面显示空白格，用户以为是数据本身为空。真机实测修复前：PG(sqlx) **19 列里 12 列**、PG(Official) **11 列**、MySQL(sqlx) **5 列**（含 `DECIMAL` 与 `NOW()`）静默 NULL；MySQL(Official) 因为一律出文本而不受影响。另有「`DECIMAL` 被声明成 `Float64` 而值是 NULL」的类型/值不一致形态 | 已修：① features——`sqlx` 行加 `bigdecimal`，`chrono`/`uuid`/`json` **只能开在后端 crate**（`sqlx-postgres` / `sqlx-mysql`：sqlx 的同名 feature 带 `sqlx-sqlite?/…` 弱引用，会把 sqlx-sqlite 拉进版本解析并与 rusqlite 的 `links = "sqlite3"` 硬冲突，交集为空无解）；`tokio-postgres` 加 `with-serde_json-1` / `with-uuid-1`。② 解码链——新增 `utils.rs::sqlx_cell_as_text!`（**一处定义**，四个转换器共用）+ `sqlx_value_is_null`（区分协议层 NULL）；`postgres.rs` 补 `i16`（`int2`）与文本链，`mysql.rs` 把 `DECIMAL`/`NUMERIC` 移出 f64 档改走 `BigDecimal::to_string()`（**标度保住**：`numeric(10,2)` 出 `"1234.5600"`），`postgres_native.rs` 补 `i16` 与文本链、`NUMERIC` 改走文本档。③ 解不出来时**留痕**（列级 `tracing::warn!`，带列名 / 声明类型 / 计数）。真机回归 `crates/engine/tests/type_decode_fidelity.rs`（4 项断言，含精度与 Binary 不被当文本）。**效果**：PG(sqlx) 12→4、PG(Official) 11→5、MySQL(sqlx) 5→**0**；引擎 493 项单测与真机执行套件全绿。~~**仍不可解码**（有意留白）~~ → **2026-09-21 第二批补上，见 #20**：PG `interval` / 数组 / `inet` / `point` 与 PG(Official) 的 `numeric` 现在都读得出来（做法是自己按 wire 格式解，`driver/native/pg_wire.rs`）；**仍不保证** `range` / 复合类型 / 几何族除 `point` 外 / `hstore` / 位串 / `tsvector` |
| 16 | ✅ | ~~**`list_constraints` 六个驱动一个都没实现**~~（**已处置 2026-09-21**）：每个驱动的 `MetadataBrowser::get_constraints` 都写成 `self.list_constraints(...)` 纯转发，而 `list_constraints` 落到 trait **默认空实现**（返回 `Ok(vec![])`）→ **属性面板的「约束」分区对所有库恒为空白**（主键 / 外键 / 唯一 / CHECK 全不显示）。与已修的 §7 #10（序列 / 触发器被空实现遮蔽）**是同一形态**，那一次只排查了序列与触发器 | ① 属性面板的「约束」分区此前是**死**的；② 合成 DDL 拿不到主键 / 外键 / 唯一（只能靠列上的 `is_primary_key` 兜主键）；③ **同一族还有 `list_indexes` 未实现在 `postgres` / `postgres_native` / `mysql_native`** （另三个有）→ 这三个驱动的「索引」分区为空。**真机还抳出第四个**：DuckDB 的 `list_indexes` 查了 `duckdb_indexes()` 里**不存在**的列（`index_type` / `expression`，真列是 `expressions`）→ 每次 `Binder Error`，而上层把 `get_indexes` 的错误吞成空 → **DuckDB「索引」分区恒空且无痕迹** | ✅ **六个驱动全部补齐**（2026-09-21）：PG 两个驱动走 `pg_constraint`（`unnest ... WITH ORDINALITY` 按列序拼名，`contype` / `confupdtype` / `confdeltype` 映射），MySQL 两个驱动走三张 `information_schema` 表（`GROUP_CONCAT ... ORDER BY ORDINAL_POSITION` 保列序），SQLite 走 `table_info` 的 `pk` 列 + `foreign_key_list` + `index_list` 的 `origin='u'`，DuckDB 走 `duckdb_constraints()`（含 `constraint_name` 与 `referenced_table`）；DuckDB 的 `list_indexes` 一并按真列重写。**SQL 与辅助函数都收敛在 `engine/src/driver/utils.rs`**（`PG_LIST_*_SQL` / `MY_LIST_CONSTRAINTS_SQL`，两个同族驱动共用一份，勿抄第二份）。真机回归 `crates/database/tests/ddl_from_real_schema.rs`（**6 个用例：四个主驱动 + 两个 Official**，每例一个独立表名 —— 并行跑同名探针表会撞 `Table already exists`）。**仍未做**：SQLite 的 `CHECK`（要解析建表 SQL）、DuckDB 的外键动作（`duckdb_constraints()` 不暴露） |
| 17 | ✅ | ~~**列详情缺「引到哪」与「第几列」**~~（**已处置 2026-09-21**）：`ColumnDetail` 只有 `is_foreign_key: bool`，而六个驱动**没有一个**填对——PG / SQLite / DuckDB 硬编码 `false`，MySQL 用 `column_key = 'MUL'` 顶替；列序号则根本没有字段 | ① 属性面板的「外键」列对 PG / SQLite / DuckDB **恒空**、对 MySQL 把**非唯一索引**（`MUL`）误报成外键；② 「引到哪」只能去约束分区反推（也就复合外键才列得全）；③ 序号靠数组下标 ⇒ 列表一旦筛选 / 重排就错位 | ✅ **六个驱动全部接上**：`ColumnDetail` 加 `references: Option<ForeignKeyRef{table, column}>`（**目标挂在列上**，取法照 dbui 的 `Column.references`，MIT）与 `ordinal: u32`（1 基，0 = 没给）；表详情 SQL 收敛成 `utils::{PG,MY,DUCK}_TABLE_DETAIL_SQL`（**列序契约**写在 `PG_TABLE_DETAIL_SQL` 的文档上）+ `utils::columns_from_detail_rows` **一处映射**——此前六个驱动各抄一份 `downcast_ref::<StringArray>` 循环，其中 `postgres.rs` 的字段序与 SQL 列序**对不上**（`r[9]` 会越界 panic，属未引爆的炸弹）；SQLite 走 `PRAGMA foreign_key_list`（`to` 为空 = 隐式引对方主键，**去查** `PRAGMA table_info` 的 pk 列，多列主键取序号最小的）。**复合外键两档一律按同口径处理**：`is_foreign_key` 照标、`references` 留空（配对要按列序做，交给约束分区）。面板：「外键」列改「引用」列（`表.列`；只有「是外键」时写 `FK`，不另开一列——面板是等宽 flex 列）+ `#` 用真序号 + 单列属性页补「序号 / 引用」两行。**顺带修一个潜伏 panic**：`duckdb::query_with_params` 在 `stmt.query()` **之前**取列名（duckdb-rs 的 `column_count` / `column_name` 读的是执行结果 → `The statement was not executed yet`），换用这条参数化路径时立刻炸——`query()` 里是执行后取的，所以至今没暴露。真机回归：`crates/database/tests/ddl_from_real_schema.rs` 六个用例各加 `assert_column_detail_refs`（序号连续 1 基 + `parent_id → 目标表.id` + 非外键列不得带引用；Official 两个探针表为此各补一列自引用外键）+ SQLite 离线单测三档（单列 / 隐式 / 复合） |
| 18 | ✅ | ~~**面板的 DDL 只能合成**~~（**已处置 2026-09-21**）：合成器吃不下的东西（存储引擎 / 字符集与排序规则 / 分区 / 表级选项 / `CHECK` 表达式 / **视图定义**）在**源版原文里本来就有**，而六个驱动里三个给得出原文（MySQL `SHOW CREATE TABLE`、SQLite `sqlite_master.sql`、DuckDB `duckdb_tables().sql`），此前一律走合成 | ① 面板给出的 DDL 与用户库里那份不等价，复制出去执行会丢引擎 / 字符集 / CHECK；② **视图没有 DDL 可看**（合成器要视图定义，目录数据里没有）—— 视图分区干脆不摆 | ✅ **三分落地**：`Database::get_table_ddl`（默认 `None` = 该库给不出，**不是**对象不存在 —— 后者是 `Err`）+ `MetadataService::get_table_ddl`。MySQL 两个驱动走 `SHOW CREATE TABLE`（**对视图同样有效**，返回 `Create View` 列 —— 真机确认，不必再分一套 `SHOW CREATE VIEW`）、SQLite 走 `sqlite_master.sql`、DuckDB 走 `duckdb_tables()` / `duckdb_views()` 的 `sql` 列；**PostgreSQL 没有等价物，恒定走合成**（要原文得自己用 `pg_get_*def` 拼装，那已经是合成）。面板按来源标 `DDL（源版）` / `DDL（合成）`，视图只在有源版时才出分区。顺带把两个 MySQL 驱动里**抄了两遍**的「`SHOW CREATE` 取值」收成 `utils::create_statement`（按列名 `Create …` 定位 —— 恒取列 1 会拿到 `sql_mode`，那是旧缺陷的成因）。真机回归 `crates/database/tests/source_ddl_from_real_schema.rs`（5 例：MySQL / MySQL(Official) / SQLite / DuckDB 各验表与视图的**原文特征**（`ENGINE=InnoDB` / `CHECK` / `DEFAULT 'x'` / `CREATE VIEW`），外加一条 PG 的**否定式**断言钉住「PG 给不出源版」） |
| 19 | ✅ | ~~**错误只给文本、不给对象**~~（**已处置 2026-09-21**）：撞约束时用户拿到的是一整段文本，界面原样糊上去 —— 里面其实有可操作的信息（`UNIQUE constraint failed: orders.tag` 就写着表 `orders`、列 `tag`），但没有任何结构化出口；`DatabaseError` 里那两个结构化变体（`ConstraintViolation` / `ColumnNotFound`）**建了却从来没人构造** | 「约束冲突了」这句话本身不可操作：用户得自己从文本里认出表 / 列 / 约束名，再去导航树里找。日志与历史面板里也只能按文本搜 | ✅ **六个驱动都填上了**（2026-09-21）：`DatabaseError::Query` 加 `location: Option<ErrorLocation>`（`ErrorLocation{schema,table,column,constraint}`，取法照 dbflux 的 `ErrorLocation`，MIT），`Display` 把它接在原因后面（`…（public.orders.tag，约束 uq_tag） (SQL: …)`）。**两条取法**：PG 两个驱动走**协议字段**（`PgDatabaseError` / `DbError` 的 schema / table / column / constraint）——**必须如此**：端点 locale 是中文时消息文本也是中文（`字段 "nope" 不存在`），文本解析当场失效；MySQL / SQLite / DuckDB 协议层没这些字段，走**消息解析**（`engine/src/driver/error_location.rs`，形态按真机样本写，离线单测用同一批样本）。口径：拿不到就不填（**不猜名字**）、复合键只给表不给列、外键冲突填子表（被引用父表不填）。真机回归 `crates/engine/tests/error_location_from_real_errors.rs`（6 例，postgres / postgres_native / mysql / mysql_native / sqlite / duckdb 各一，含 4 条**如实登记的边界**：PG 的未定义列/表不带字段（协议字段只覆盖约束类错误）、sqlx 那条 MySQL 路径真机没报出 FK 错、SQLite 与 DuckDB 的外键报错不点名） |
| 20 | ✅ | ~~**PG 的五类值静默变 NULL**~~（**已处置 2026-09-21，第二批**）：`postgres-types` 0.2.x 对 `NUMERIC` / `INTERVAL` **没有任何 `FromSql`**（也没有 decimal feature），`inet` / `point` 的解码器在 `postgres-protocol` 里但没接上，数组则**从来没试过** —— 于是「金额 · 时间间隔 · 网络地址 · 几何点 · 数组」一律交成空白格，而且 sqlx 与 Official **两个驱动的行为还不一致**（sqlx 有 `BigDecimal` 与 `PgInterval`，Official 什么都没有） | 同一个库两个驱动、同一列两种结果；金额与时间间隔恰恰是用户最常看的两类；`warn` 留痕只说明「解不出来」，不说明「差在哪一步」 | ✅ **五类全部补上**：新增 `crates/engine/src/driver/native/pg_wire.rs` —— 按协议文档自己解 wire 二进制（`NUMERIC` 的 base-10000 组、`INTERVAL` 的三个分量、`INET`/`CIDR` 的地址族+网段、`POINT` 的两个 f64），并**一份解析两边用**（tokio-postgres 侧实现 `FromSql`、sqlx 侧实现 `Type` + `Decode`，OID 一律按 `pg_type` 常量认）；数组在两边解出 `Vec<T>` 后按 **PG 数组字面量**拼（元素含逗号 / 引号 / 空串时按规矩加引号，否则分不回来）。格式化对齐 **PG 自己的文本输出**（`interval` → `1 day 02:03:04`、满位网段不打 `/32`、`point` → `(1.5,-2.25)`）。**一处有意留下的差异**：`numeric` 的 sqlx 那条走 `BigDecimal::to_string()`（按 4 位组拼，`numeric(10,2)` 出 `1234.5600`），Official 那条按 `dscale` 出 `1234.56` —— 值相等、写法差尾零，真机用例各按各的口径断言（不掩盖差异）。回归：`pg_wire` 离线单测 5 项（手拼字节）+ 真机 `type_decode_fidelity.rs` 扩到 20 列（`num` / `iv` / `arr` / `tarr` / `ip` / `pt` 进 `PG_COMMON`，两个 PG 驱动都断言具体文本）。**仍不保证**：`range` / 复合类型 / 几何族除 `point` 外 / `hstore` / 位串 / `tsvector` |
| 21 | ✅ | ~~**导航后台任务没有隔离：一次 panic 永久卡死整棵树**~~（**已处置 2026-09-22**）：`database/src/nav_jobs.rs` 用**单一工作线程**串行跑全部导航任务（加载 / 属性 / 搜索 / 预取），任务体里没有任何 `catch_unwind` —— 任一次 panic（驱动的越界 / `unwrap` / 断言）都会让这条**唯一**的 worker 线程退出；而 `enqueue_*` 的 `tx.send` 失败被 `let _ =` 吞掉，于是：① 界面那个节点永远停在「加载中」；② 各分支自己做的 `pending_*.fetch_sub` 漏执行 → `has_pending_loads()` 恒真、进度条停在半路；③ 之后**所有**展开都没有回音 | 一个坏表 / 一段坏驱动代码就能让整个导航模块不可用，且**不可自愈**（worker 死了没人重启）。现象是「卡住」而不是「报错」，排查时最容易当成慢查询。本仓有真实 panic 源：PG 列详情字段序与 SQL 列序对不上（`r[9]` 越界，见 §7 #17）—— 那正是「展开任意 PG 表」这条路 | ✅ **三层加固**：① **任务级隔离** —— 每个 job 执行前先取「失败凭据」（`Ticket`），`catch_unwind` 包住执行体，panic 变成**该节点上一条可见的错误**（不再无声）；② **计数配平** —— `pending_*` 的减一从各分支挪到 worker 层，无论成功 / 失败 / panic 都配平；③ **自愈** —— `Shared.tx` 改 `Mutex<Sender>`，`submit` 见 `worker_alive` 为假（由线程 Drop 落下）就换通道重启并重投一次，仍失败则回填错误 + 配平。回归 `nav_jobs::tests::worker_isolates_panics_and_recovers_from_a_dead_channel`（真投一个 panic 任务 + 一个正常任务：两者都要有回音、计数归零；再把通道换成断开的，断言自愈） |
| 22 | ✅ | ~~**PG 内省三处失真**~~（**已处置 2026-09-22**，真机实测）：① **不同 schema 下的同名表**—— 列详情的注释子查询只按 `relname` 匹配 `pg_class`（没有 schema / relkind 限定），两张同名表就是「子查询返回了多行」→ **展开直接报错**；② `information_schema.schemata` 会把 `pg_toast*` / `pg_temp_*` 一起列出来（真机 28 个 schema 里 26 个是这类噪音）；③ **物化视图 / 外部表 / 分区表不在 `information_schema.tables` 里** → 导航里根本看不到 | ① 重名表在 PG 里极其常见（`public.t_log` 与 `audit.t_log`…），一旦撞上这张表就**打不开**；② 用户要在 26 个噪音里找自己那一两个 schema；③ 物化视图是 PG 的常规对象，看不到等于「展示不全」 | ✅ 三条都改走 **`pg_catalog`**（顺带提速与更准）：列详情 → `pg_class` + `pg_attribute` + `pg_attrdef`（`format_type` 出带长度/精度的类型、`pg_get_expr` 出默认值、`col_description` 出注释；索引/外键子查询一律带 `conrelid`/`indrelid` 限定，**同名表不再互相串**），schema → `pg_namespace`（滤 `pg_\_%` 与 `information_schema`，并按 `has_schema_privilege` 过滤无权限者），对象 → `pg_class`（`relkind` `r`/`p`/`v`/`m`/`f`，物化视图并入「视图」口径）。真机实测：28 → 3 个 schema、物化视图与分区表可见、同名表两边都能展开、61 列的表内省 **150-180 ms → 13-48 ms**。三个 SQL 收敛成 `utils::{PG_TABLE_DETAIL_SQL, PG_LIST_SCHEMAS_SQL, PG_LIST_TABLES_SQL}`（两个 PG 驱动共用）。回归 `crates/database/tests/postgres_nav_introspection.rs`（两个驱动各一条：同名表 / 无噪音 / 物化视图与分区表 / 类型带精度 / 序号连续） |
| 23 | ✅ | ~~**PG 只看得见当前库（跨库浏览未做）**~~（**已处置 2026-09-22**）：`get_catalogs` 返回 `current_database()` 一个库（一条连接只绑一个库，`information_schema` 仅暴露当前库的对象），服务器上其余库既不显示也不可展开 —— MySQL / SQLite / DuckDB 没有这个问题（catalog = database / 单库） | 用户以为「库不见了」：实测端点上 `pg_database` 有 2 个库（`postgres` 与 `warehouse_supply_chain`），导航只出 1 个 | ✅ **跨库落地（DBeaver 式）**：① `get_catalogs` 列 `pg_database` 里全部可连接的库（`datallowconn AND NOT datistemplate`）；② `MetadataBrowser` 加两个方法 —— `catalog_is_connection_scoped()`（这条连接是否只覆盖一个 catalog：PG `true`，其余默认 `false`）与 `current_catalog()`（这条连接绑的库）；③ `MetadataService::database_for(conn_id, catalog)` 据此选连接：**自己的库用主连接**（判断结果按连接缓存，一个连接只多一次 `SELECT current_database()`），**别的库**向 `ConnectionManager::get_scoped_connection` 要一条连到那个库的连接；④ 跨库连接用主连接那份 URL **只换库名**（`utils::with_database_in_url` 只动 path 段）—— 重建 URL 会静默丢掉 `url_override` 里的连接参数（LAN 注入的 `sslmode`、`application_name`、字符集…），「跨库那条连接行为与主连接不一致」这类问题极难排查；按 `(conn_id, 库名)` 缓存复用、**不进用户可见的连接表**（派生物，不进连接面板 / 状态栏），主连接断开 / 移除 / 全关时一并清掉。真机：端点第二个库 `warehouse_supply_chain`（**513 个 schema**）能列出 schema / 表 / 列，且连接列表仍只有主连接 —— `crates/database/tests/postgres_cross_database.rs`（两个 PG 驱动各一条），另有换库名 / 读库名的离线单测（查询串保留、无 path 段、编码往返、DSN 如实拒绝） |
| 24 | ✅ | ~~**导航节点失败后不可重试；一类内省失败拖垮整层**~~（**已处置 2026-09-23**）：① `attempted`（已请求过就跳过）只增不减，失败的节点**收起再展开也不会重试** —— 红字像焊在树上，用户只剩右键「刷新元数据」（那条路还是跳过 L2 的重查）；② `load_folders` 逐类收集，任何一类失败都 `?` 冒泡 —— 例程 / 触发器要的权限常比表清单高（PG 尤其），一类失败就让**整个 schema** 变成一行红字，明明读得到的表也拿不到 | ① 用户看到红字以为「坏了」，实际重试一次多半就好（并发 DROP / 临时权限 / 服务刚重启）；② 权限受限的库上导航几乎不可用 | ✅ ① 新增显式重试入口 `NavView::retry_nav_node`（清失败 / 已请求 / 加载中三样痕迹后按 **cache-aside** 重排，不走 `refresh` 的跳过缓存重查），错误行改成**可点**（左段截断 + 右侧固定「重试」，高度仍 `ui::NAV_SUBLINE`），「收起再展开」也走它（判据 `nav_load_is_retry` = 失败且手里没有子节点；**渲染路径不查它**，否则失败节点会被每帧重排）；② `load_folders` 逐类 try：表之外的类别失败只留日志并跳过，**「表」失败仍冒泡**，一类都没读成才返回错误（不给空树假装 schema 是空的）。回归：`nav_view::tests` 判据 2 项 + `navigator_service::l1_tests` 类别级 2 项（详见 `database/database-nav-dev-plan.md` §0） |
| 25 | ✅ | ~~**`is_read_only` 算了不用；`QueryResult` 三个口径各自为政**~~（**已处置 2026-09-23**）：① 六个驱动各写一份 `is_read_only_sql`（**四种前缀表**），四个 `build_query_result` 的参数带下划线**把结论丢掉**（SQLite 两条路径同样），DuckDB 的直连路径还自己内联了一份只认 `SELECT` / `SHOW` / `DESCRIBE` 的判定 —— `EXPLAIN SELECT 1` 被判成写语句，同一句话在 `query` 与事务两条路上结论不同。唯一消费者（`sql_service` 的历史记录：`Some(false)` 才记 `rows_affected`）因此在查询路径上永远拿不到值。② `rows` / `total_rows` **字段**、Arrow `batches`、`total_rows()` **方法**三个口径互不一致：字段只在 `from_batches` / `truncate` 之后才有值，方法只认 `batches`，而契约序列化只输出字段 —— `serde_json::to_value(&QueryResult)` 的 JSON 里 `rows` 恒为 `[]`，读它的人永远拿到「有列名、零行」 | ① 「这条语句是只读」算出来了没人用，等于没算；② 跨进程 JSON 契约形同虚设，且**失败是静默的**（临时表建空、报 0 行）——洞察侧先踩（结构洞察恒报 0 张表），**结果筛选**后踩（`re_execute_with_filter` 的临时表恒空） | ✅ ① `driver::utils::is_read_only_sql(sql, SqlFlavor)`：**一份实现、四种方言并排**（`show` / `describe` / `desc` 只有 MySQL / PG 有；`set` 只有 MySQL / PG 有——不改数据但不返回行，漏判会被当写语句执行；`pragma` 是 SQLite / DuckDB 的查询式语句），判定改用**首个关键字**（与 `returns_rows` 同口径，旧写法会被前置注释骗到）；六个驱动各留一行方言声明，四个 `build_query_result` 与 SQLite 两条路径把结论真的填进字段；DuckDB 的内联判定改走同一份。② **三口径合一**：`total_rows()` / `to_rows()` 有 `batches` 以它为准、否则回退字段（`truncate` / `slice` 同样两条路，不再报一个没做成的截断数）；`Serialize` 在**序列化这一刻**按 `batches` 现算 `rows` / `total_rows`（跨进程契约变成真的）；新增 `duckdb_service::rows_as_json` **直读 Arrow**，删掉读 JSON `["batches"]` 的 `extract_rows_from_serialized`；洞察侧重复的 `value_to_json` 收敛成 `shared::models::Value::to_json`（一处实现）。回归：`utils::read_only_tests`（四方言口径表）、`crates/engine/tests/read_only_flag_from_real_servers.rs`（4 例：PG / MySQL 各两个驱动 + SQLite + DuckDB）、`crates/engine/tests/result_rows_reach_the_temp_table.rs`（4 例：真机查 3 行 → 直读 → 建临时表 → **查回来还是 3 行**）、`shared` 的 `serializing_batches_only_result_fills_the_json_contract`（含 JSON 往返后方法仍认行） |

---

## 8. 实现位置映射

| 内容 | 落点 |
| --- | --- |
| 两层 trait 与结构对象 | `crates/engine/src/driver/traits.rs`（`Database` / `MetadataBrowser` / `NodeInfo` / `ColumnDetail` / `IndexDetail` / `ConstraintDetail` / `NodeDetail`） |
| 原生驱动 | `crates/engine/src/driver/native/{duckdb,sqlite,mysql,mysql_native,postgres,postgres_native}.rs` |
| 驱动注册与发现 | `crates/engine/src/driver/{registry/,loader.rs,auto_register.rs,missing_driver.rs}` |
| 驱动声明（**权威在代码**） | `crates/engine/src/driver/registry/descriptors.rs`（声明）+ `crates/engine/src/driver/declaration.rs`（启动幂等 upsert） |
| 驱动目录（读模型） | `drivers` 表：读侧 `engine::persistence::{driver_store, driver_catalog}`；表结构与首装兜底种子 `engine/migrations/global/{008,013,014,016,017}_*.sql`（改声明**不要**改这里） |
| 能力字典（键 ⇄ 运行时位 ⇄ 验收 ⇄ 功能是否存在） | `crates/engine/src/driver/capability.rs`（`CAPABILITY_DICTIONARY` 15 键 / `MetaBit` / `Acceptance` / `Stage` / `META_BITS_WITHOUT_UI_KEY`）；消费：`connection_dialog::{helpers::capability_rows, render.rs}`、`services::editor_exec::supports_transactions` |
| 运行时能力位（按驱动） | `crates/engine/src/driver/traits.rs`（`DataSourceMeta::{mysql, mysql_native, postgres, postgres_native, sqlite, duckdb}`）+ 各驱动 `meta()` |
| 驱动 id → 数据库族 | `engine::persistence::driver_store::get_type_id`（SQL） · `driver_catalog::type_id_of`（只读入口） |
| 属性规格（键 → 去向） | `crates/engine/src/driver/property_spec.rs`（`verdict` / `known_keys` / `accepts`；依据 = 各客户端库源码，行号引用写在模块头）；消费：对话框属性页（`connection_dialog::{helpers::property_note, render.rs}`）、声明自检（`driver/declaration.rs` 的接受键测试） |
| 驱动侧落实属性（文件型） | `engine/src/driver/native/sqlite.rs`（`plan_connection` / `apply_pragmas`：PRAGMA + 开库标志，白名单 + 读回比对） · `native/duckdb.rs`（`plan_connection` / `apply_settings`：`access_mode` 开库配置 + `SET`，顺序在 `DuckDBManager::configure_connection` 之后→用户赢）；接线：`driver/factory.rs` 的两个文件型工厂 + 接线回归测试 |
| 连接串拼装（属性 / 参数的唯一出口） | `engine/src/driver/registry/config.rs::DriverConnectionConfig::{to_url, append_query_params}`（**分隔符按有无查询串选 `?` / `&`**，有单测钉住） |
| 连接串 scheme 归一 | `connection::url_params::normalize_url_scheme`；建连侧 `engine::driver::factory::{mysql_native_url, postgres_native_url}` |
| SSL 参数分派（驱动词汇） | `connection::url_params::{SslMode, append_ssl_params}`；「连接安全」表单 → URL 在 `workbench::services::connection_service::apply_inline_ssl_override` |
| 结构化 TLS 请求（证书 / 校验） | `connection::config::TlsRequest` → `engine::driver::registry::config::DriverConnectionConfig.tls`（`with_tls`）；派生点 `workbench::services::connection_service::{tls_request_of, profile_ssl_config}` |
| 驱动侧 TLS 连接器 | `engine::driver::native::mysql_native::{mysql_async_ssl_opts, is_pkcs12_archive}` · `postgres_native::{pg_tls_connector, pg_tls_policy}` |
| DuckDB Secret 类型 | `workbench::services::secret_integration::{secret_type_of, db_type_to_secret_type}` |
| 元数据唯一闸门 | `crates/database/src/metadata_service.rs`（`MetadataBrowser` 优先 → `Database::list_*` 回退，**纯转发**） |
| 空壳驱动 | `crates/engine/src/driver/{jdbc,wasm}/`（见 §5） |
| 联邦三层 | `crates/engine/src/duckdb/{accel.rs,federation/}`；设计见 `federation/federation-architecture.md` |
| 扩展探针 | `crates/engine/tests/{duckdb_extensions_probe.rs,federation_credentials_probe.rs}` |
| **Official 驱动 + TLS 真机验收** | `crates/workbench/tests/official_driver_real.rs`（环境变量 `RDS_TEST_MYSQL_URL` / `RDS_TEST_PG_URL`；含 PG 服务端 TLS 能力诊断） |
| Oracle 真机验收 | `crates/workbench/tests/oracle_federation.rs` |
