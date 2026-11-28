# 链路契约（Link Contract）：Endpoint / 正交层 / 凭据与审计 / 驱动边界

> **文档性质**：设计契约，**未实施**。归属连接模块（M3）的传输层，与 `connection-module-spec.md`、`connection-dev-plan.md` 同域；本文只定「驱动 ↔ 传输能力 ↔ 凭据 ↔ 审计」的接口边界，不复述连接对话框的 UI 与落库。
> **取证时间**：2026-11-28（分支 `main`，取证 HEAD `9f7ef1e0`）。每条结论回链源码行号；未回链的一律标「未核实」。
> **配套阅读**：[fetch-contract.md](../editor/fetch-contract.md)（取数契约，共用 `ConnectCaps` 入口）、[连接三处对齐与自研扩展-建议.md](../../analysis/连接三处对齐与自研扩展-建议.md)（UI 呈现层，与本文不同层）、[connection/README.md](README.md)（模块入口）。

## 0. 结论

**传输能力（隧道 / 代理 / TLS）本来就在外层，不在驱动里。** 现状实现方式是「本地端口转发 + 改写连接 URL」：驱动看到的是 `127.0.0.1:local_port`，完全不知道隧道存在。这条路对第三方驱动（含插件）同样成立，**不需要每人事先实现一遍 SSH**。

因此本文不做"外层化"重构，只修三个具体缺口：

| # | 缺口 | 性质 |
|---|---|---|
| **D1** | 能力是互斥 enum（`ConnectionMethod`），组合只能靠 `Chain` | 产品形态：缺三个独立开关 |
| **D2** | URL 改写丢掉原始 host，`verify-full` 在隧道下必失败 | 结构性：domain 只能从 URL 来 |
| **D3** | SSL 参数按驱动 id 分派词汇（`append_ssl_params`） | 唯一实质耦合 |
| **D4** | 插件通道的 TLS 配置被 `#[serde(skip)]` 整段丢弃 | 通道断了一节 |

修法一句话：**把「原貌（target）」与「拨号（dial）」拆开，传输层只准改 dial。**

## 1. 现状（已成立，非待建）

| 事实 | 证据 |
|---|---|
| SSH 隧道**不在连接器里**，连接器对 `Ssh` 直接 `NotSupported`，避免静默直连 | `crates/connection/README.md:53` |
| 隧道 = 本地端口转发 + URL 改写 | `chain.rs:91` `apply_network_method(url, method, conn_id, driver) -> (String, Vec<TunnelGuard>)`；`:101-103` SSH 建转发后 `rewrite_url_host_port(url, "127.0.0.1", local_port)`；`:146-148` 代理同款 |
| 多跳逐跳串联 | `chain.rs:183`、`:208` `connect_override = Some(("127.0.0.1", port))` |
| 生产接线（真实连接） | `connection_dialog/src/services/connection_service/runtime.rs:358` 应用 → `:379-386` 守卫按 `conn_id` 入表 → `:1042-1048` 关闭时 `take`+drop |
| `no_proxy` 规则生效 | `chain.rs:127-135`（命中则跳过代理，不静默） |
| **插件驱动同样继承隧道** | `plugin/src/sidecar/factory.rs:110-118`：`url_override`（= 改写后的 `effective_url`）原样 `serde_json` 交给插件；`DriverConnectionConfig::new` 的 `connection_method` 默认 `Direct`（`driver/src/registry/config.rs:81`），插件不会重复建隧道 |
| `ConnectionStream` 是死代码 | `connection/src/stream.rs` 定义五种流变体（含 `SshTunnel(TcpStream)`），除自身测试外无生产使用点 |

## 2. 缺口清单（D1–D4 链路层，D5–D7 执行层）

### D1 · 能力是互斥 enum

```rust
// crates/connection/src/config.rs:40-54
pub enum ConnectionMethod {
    Direct, Ssl(SslConfig), Ssh(SshConfig),
    HttpProxy(ProxyConfig), SocksProxy(ProxyConfig),
    Chain(Vec<ChainHop>),
}
```

- 单 method 内部互斥（`chain.rs:97-157` 六分支）；
- 组合只能写 `Chain(Vec<ChainHop>)`（`config.rs:14-23` 含 `Ssh` / `Ssl` / `HttpProxy` / `SocksProxy`），且档案侧必须 `network_type='chain'`（`network.rs:208-215`）；
- 一个连接只挂**一个**网络档案（`network_configs.network_type` 是单值字段，`network.rs:176-190`）。

→ 结论：**能力上能组合，产品形态上缺三个独立勾选**。DBeaver 的 SSH / SSL / Proxy 是三个独立 tab，可同时开。

### D2 · URL 改写丢掉原貌（`verify-full` 必失败）

链路：`rewrite_url_host_port(url, "127.0.0.1", port)` → `tokio_postgres::connect(url, tls)` → domain = URL host。

依赖侧证据：

- `tokio-postgres-0.7.18/src/tls.rs:49-50`：
  ```rust
  /// The domain name is provided for certificate verification and SNI.
  fn make_tls_connect(&mut self, domain: &str) -> Result<Self::TlsConnect, Self::Error>;
  ```
- `postgres-native-tls 0.5.3` 的 `MakeTlsConnector::new(connector)` 只接受 connector，**不接受 domain** → 项目无法干预；
- 本仓 `driver/src/native/postgres_native.rs:57-70` 正是 `new_with_tls(url, tls_request)` → `postgres_native_tls::MakeTlsConnector::new(...)` + `tokio_postgres::connect(url, tls)`。

→ **隧道下 `sslmode=verify-full` 校验的是 `127.0.0.1`，与证书 CN 必然不符**。这不是配置问题，是签名里没有第二个地址。

### D3 · SSL 词汇绑驱动 id

`url_params.rs:503-599` `append_ssl_params(url, driver, mode, config)`：`mysql`/`mariadb` 用 `ssl-mode`+`ssl-ca`，`postgres` 用 `sslmode`+`sslrootcert`，`mysql_native` 用 `require_ssl`/`verify_ca`/`verify_identity`，`postgres_native` 只能 `sslmode=require`，未知驱动直接跳过（`:593-598`）。

→ 每加一个驱动就要在 `chain` 里加分支；外层能力被驱动实现牵着走。

### D3b · 勾了「校验服务器证书」却没在校验（静默降级）

`url_params.rs:459-464` `SslMode::from_ssl_config` 原来按 `(verify_server_cert, ca.is_some())` 两维映射：只有「勾了 **且** 填了 CA」才 `VerifyCa`，其余一律 `Require`。而驱动侧只有模式算数——`config.rs:77-84` `TlsRequest::verifies_chain() = mode.requires_verification()`，`ssl.verify_server_cert` 这个布尔**根本没人读**（`pg_tls_policy:148-152`、`mysql_async_ssl_opts:46-48` 都只看 `verifies_chain()`）。

于是「勾了校验、没填 CA」→ `Require` → `danger_accept_invalid_certs(true)`：用户以为在验证书链，实际接受任意证书，URL 与状态栏都没有一句提示。

**修正**：`verify_server_cert` 是唯一真源，勾了就派 `VerifyCa`（CA 有无只决定根来源：填了用这份，没填用系统信任库）。反方向（给了 CA 但明确不勾校验）保留 `Require`，只打 `warn`。



| 环节 | 证据 | 结果 |
|---|---|---|
| 结构 | `driver/src/registry/config.rs:62-64`，`tls` 标 `#[serde(skip)]`（注释：进程内派生参数，不进序列化） | 序列化时丢弃 |
| 传输 | `sidecar/factory.rs:113` `serde_json::to_value(&config)` | 插件 JSON 里没有 `tls` |
| URL 注入 | `url_params.rs:593-598` 未知驱动 `return Ok(url)`，注释自认"JDBC/ODBC/插件驱动待接" | 连 `sslmode` 之外的参数都没有 |

→ **插件驱动 = 只加密、零校验、证书路径无处可去**。

### D5 · PG / DuckDB 事务把别人的查询卷进来（**正确性缺陷，优先级最高**）

```rust
// crates/driver/src/native/postgres_native.rs:744-760
let client = self.client.lock().await;
client.batch_execute("BEGIN").await?;
drop(client);                                    // ← 释放锁
Ok(Box::new(PostgresNativeTransaction { client: self.client.clone(), active: true }))
```

`BEGIN` 是**会话状态**，锁一放，任何其他 `query()` 拿同一 client 执行都会落进这个未提交事务：读到未提交数据；rollback 时一并作废；其中报错会把事务置 failed。DuckDB 同构（`duckdb.rs:699-716`）。MySQL 正确（事务绑池内独立 `Conn`）。

**修法**：事务期独占连接（持锁到 commit/rollback，或事务期开专用连接）。这会暴露"单连接串行"的代价（PG `pool_status` 硬编码 `size: 1`，`postgres_native.rs:780-788`），所以必须与 D7 一起解。

### D6 · 取消只是"客户端放弃等待"

四驱动统一 `tokio::select!` + drop future（`postgres_native.rs:728`、`mysql_native.rs:742`、`duckdb.rs:688`、`sqlite.rs:662`）。本地驱动更糟：`spawn_blocking` 任务无法 drop，std Mutex 仍被占，后续查询阻塞。`sql_service.rs:1251` 的 timeout 同层。**协议层不能承诺"已取消"**，只能"已放弃等待"。

### D7 · 连接池是死代码，`pool_size` 是死配置

`StandardPool`（385 行）仅单测引用（`standard_pool.rs:429`）；`DriverConnectionConfig.pool_size`（`config.rs:47`）只被 `runtime.rs:729` 写入、无消费点。→ 高级页的池大小调控无效。

另有一条轻缺陷：`driver/src/router.rs:40-51` 插件驱动缺失时按同族**静默回退**，只 `tracing::warn!`，UI 无提示（能力可能不同）。

## 3. 设计：`Endpoint` + 三类正交层

```rust
// crates/connection/src/endpoint.rs（新文件）
pub struct Target { pub host: String, pub port: u16, pub database: Option<String> }  // 原貌
pub struct DialAddr { pub host: String, pub port: u16 }                              // 拨号（可能是 127.0.0.1）

pub enum RewriteKind { Url, HostPort, Opaque }   // Opaque = 改不了（TNS / named instance / 云托管路由）

pub struct TlsPlan {
    pub mode: SslMode,
    pub server_name: String,          // = target.host，用于 SNI 与证书校验
    pub ca: Option<PathBuf>,
    pub client_cert: Option<PathBuf>,
    pub client_key: Option<PathBuf>,
}

pub struct Endpoint {
    pub target: Target,
    pub dial: DialAddr,
    pub tls: Option<TlsPlan>,
    pub auth: AuthRef,                // 引用，不是明文
    pub via: Vec<LinkHop>,            // 人读：ssh:bastion → proxy:corp
    pub audit: Option<AuditHandle>,
    pub rewrite: RewriteKind,
}

/// 三类层，可任意叠加（修 D1）
pub enum Layer {
    Forward(SshConfig | ProxyConfig), // 只改 dial，建本地监听
    Inject(TlsConfig),                // 只填 tls 计划，永不改 dial
    Observe(AuditSink),               // 零改动，旁挂计量
}
```

**编排规则（硬约束）**

1. `Forward` 只改 `dial`，**永不改 `target`**；
2. `Inject` 只填 `tls`，**永不改 `dial`**；
3. `Observe` 不改任何字段；
4. 层顺序由能力清单决定，不靠 enum 嵌套；
5. 一个连接 = 一份能力清单（`Vec<Layer>`），不是"一个档案类型"。

**驱动侧（唯一改动点）**

```rust
// DriverFactory 增
fn from_endpoint(&self, ep: &Endpoint) -> Pin<Box<dyn Future<Output = Result<DynDatabase, CoreError>> + Send>>;
```

- 4 个 native 驱动各改一处签名：`new_with_tls(url, tls)` → `new_with_endpoint(dial, server_name, tls)`；
- `tokio_postgres`：连 `dial`，`make_tls_connect(server_name)` 用 `TlsPlan` 构造 connector（自定义 `MakeTlsConnect` 才能指定 domain）；
- `mysql_async::Opts`：拨号地址与 `SslOpts` 的校验名字分离；
- **方向反转**：从"`chain` 猜驱动词汇"（D3）变成"驱动解释自己的词汇"。

**插件侧**

```json
// session.open params（在现有 DriverConnectionConfig 之上显式补三项）
{ "dial": "127.0.0.1:41234",
  "url": "jdbc:postgresql://127.0.0.1:41234/db",
  "server_name": "db.prod.example.com",
  "tls": { "mode": "verify-full", "ca": "…", "cert": "…", "key": "…" } }
```

- 认 `server_name` 的插件可在隧道下 `verify-full`；
- 不认的 → 显式降级（见 `ConnectCaps.tls_server_name`），UI 明示"该驱动无法在隧道下校验证书主机名"；
- `tls` 字段必须**显式进协议**（现状被 `#[serde(skip)]` 丢弃，D4）。

**C3a 已落地的部分（2026-11-28）**：`tls` 已进协议，键名 `tls`，由
`plugin/src/sidecar/tls_intent.rs` 生成、`factory::session_params` 注入（唯一实现点，
`session_params_carry_tls_intent_when_the_profile_asked_for_it` 锁着它）：

```json
"tls": { "mode": "verify-ca", "verify_chain": true, "verify_hostname": false,
         "require_encryption": true, "ca": "…", "cert": "…", "key": "…" }
```

- `mode` 词汇 = `SslMode::as_str()`（`disable/prefer/require/verify-ca/verify-full`），
  与 UI 内联覆盖结构同词；
- 三个布尔是给非 Rust 插件的冗余说明（不必解析 mode 词表）：`require_encryption` 与
  `verify_chain` 必须分开 —— **加密 ≠ 校验**；
- `dial` / `server_name` 曾属 C4（`Endpoint`）。

**C4a/C4b 已落地的部分（2026-11-28）**：`server_name` 已进 `DriverConnectionConfig`
（`#[serde(default, skip_serializing_if="Option::is_none")]`，所以 `session.open params`
里直连不带这个键、隧道场景才出现），`dial` 仍是 `url` 的既有语义（连接串就是拨号串）：

- `Endpoint{target, dial, server_name}`：判据是 **host 变了才算改写**（`connection/src/config.rs`
  的 `rewritten`）——直连 `server_name = None`，行为与 C4 之前逐字一致；
- PG：`DomainTlsConnector::cert_domain()` 决定 SNI/校验域名，握手流复用
  `postgres_native_tls` 的 `TlsConnector`/`TlsStream`（不自己实现 TLS 流），
  取消用的短连接也带同一层覆盖；
- MySQL：`mysql_async` 官方覆盖点 `with_danger_tls_hostname_override`
  （`opts/mod.rs:303-313`，文档原话就是"经隧道连、host 与证书名不一致"的场景）；
- 真机证据：临时 PG 55432 开 `ssl`、服务端证书 SAN=`db.prod.example.com`，
  从 `127.0.0.1` 拨号 —— 带 `server_name` 覆盖 `verify-full` 成功；不带覆盖被拒
  （`crates/driver/tests/pg_tls_server_name.rs`）。**"隧道 + verify-full"因此成立**。

⚠️ **注入词汇必须按实现 id**（C4b 查出的跨层缺陷）：入口注入 SSL 参数时若拿族 id
（`postgres`），`append_ssl_params` 会写 sqlx 词汇 `sslmode=verify-full`，而内置实现是
`postgres_native`（tokio-postgres 只认 `disable|prefer|require`）→ 真机 `invalid connection string`。
修法是先 `DriverRegistry::resolve_with_report()` 取实际实现 id 再注入（与 A7 同源）。

**核对与拒绝（C3a 第二半）**：意图交出去不等于生效。`create_database` 在
`driver.describe` 之后按进程自报的能力键核对（清单可以撒谎，进程不会）：

| 用户要求 | 驱动声明 | 处理 |
|---|---|---|
| `verify_chain = true` | 无 `structured_tls` | **拒绝建连**（关掉刚开的会话，`ConnectionError::Tls`），文案指向"改用驱动自带 SSL 属性或关闭校验" |
| 只要加密（`require`） | 无 `ssl` 也无 `structured_tls` | 放行但 `plugin_tls` 留痕：宿主无法核实是否生效 |
| 任意 | 有 `structured_tls` | 放行 |

判据只认 `structured_tls`，**不拿 `ssl` 当"能校验"的证据**：`ssl` 只说明"支持 SSL"，
可能只到加密。这是 C1 在插件侧的镜像（勾了校验、实际只加密 = 静默降级）。

## 4. `ConnectCaps`（驱动能力声明，三项）

```rust
pub struct ConnectCaps {
    pub endpoint_shape: EndpointShape, // Url | HostPort | Opaque
    pub tls_server_name: bool,         // 接受 dial 与 server_name 分离
    pub structured_tls: bool,          // 能消费 tls 结构（而非仅 URL 参数）
}
```

- **边界不是"能否自建连"**（现状已经统一为"宿主改写 endpoint，驱动自己拨号"），而是"endpoint 能否被改写"；
- `Opaque` 是硬边界，目前已知四类：Oracle TNS 描述符、SQL Server named instance、Snowflake、BigQuery（host 即路由）——只能 `Direct`，UI 必须明示"不支持隧道/代理"；
- **落地位置**（C7a）：`driver::capability::{ConnectCaps, ConnectCapabilityEntry, CONNECT_CAPABILITY_TABLE}` + `connect_caps_for(id)`，
  与 `fetch::FETCH_CAPABILITY_TABLE` 同构（值绑 `driver_version` + `Acceptance`），**不进 `DriverDescriptor`** ——
  `descriptors.rs:8-11` 是跨前端与插件的 JSON 契约，不为一个 bool 改 schema。
  内置四个的表态：`postgres_native` / `mysql_native` = `Url` + 两项 TLS true（MySQL 只有单测，故 `unverified`）；
  `sqlite` / `duckdb` = `Opaque` + 两项 false。未收录 id（插件 / 族 id）一律 `None`，内核不替插件表态。
- **谁读这张表**（C7b）：`driver::router::ensure_server_name_is_usable`。入口给了 `server_name`、
  而驱动明确不支持 → `CONN_TLS` 拒建（文案指向"驱动不支持独立设置证书域名"，不是让用户查证书）；
  未表态 → 放行 + warn。**两条建连通道同门**：`DataSourceRouter::route` 与
  `engine::services::connection_probe::test_connection`（此前后者自己 create，完全绕过 route）。
- **边界本身有测试把门**（C7c）：`builtin_registry_is_exactly_the_four_kernel_drivers` 断言内核注册集合
  恰好 `{sqlite, duckdb, mysql_native, postgres_native}`，且族 id `mysql` / `postgres` / `postgresql` 不在其中。

## 5. 凭据与审计的真实状态

### 凭据

| 层 | 现状 | 证据 |
|---|---|---|
| at-rest | **有**：三档（`machine` 机器绑定 / `os` DPAPI(仅 Windows) / `master` 主密码），切档重加密 | `shared/src/vault_source.rs`；编排 `store/src/persistence/vault_switch.rs`；服务 `engine/src/services/vault_service.rs`；UI `connection_dialog/src/components/config_center_vault.rs`；契约测试 `workbench/tests/connection_config_center.rs:202-204` |
| 引用制协议 | **协议已存在；`secret.resolve` 宿主侧已接线（C2a），`session.open` 仍传明文（C2b 待插件侧）** | 协议面：`plugin/src/sidecar/host.rs:38-42`（`SecretRef` 引用制，`host.request_credential` 只返引用）、`:55` `host.secret.resolve`、`:84` 权限 `secrets.read`、逐方法 glob + 默认拒绝（`:34-36`）。宿主面：`sidecar/secret_store.rs`（`SecretStore` trait + `AuthConfigSecretStore` 读全局库 `auth_configs`，ref 词汇 `kss://auth/<id>/<field>`）、`sidecar/host_provider.rs` 的 `resolve_secret` 已实现（未注入后端仍 `Unsupported`）、`sidecar/runtime.rs` 的 `PluginRuntimeLoop::with_secret_store`、生产接线在 `manager.rs` 的运行时循环；每次成功解析留 `plugin_secret` 审计（插件 id / ref / 字节数，不含值） |
| in-flight | **无**：口令注入 URL，原样交给驱动 | `runtime.rs:335-346` 注入；`factory.rs:111-118` `serde_json::to_value(&config)` 原样；`supervisor.rs:775-784` 进 `params`；`url_override` 含 `u:p@` |

**已做对的 5 项**（不要当缺口）：① IPC 走 stdio、不走 argv（`sidecar/process.rs:341-346`）；② 子进程 env 只三个 `RDS_*` 变量，不含凭据（`spawn_env:107-113`）；③ 日志双端 redact（URL 密码 + `password/pwd/pass/passwd/secret` 键，`store/src/logging/redact.rs`）；④ 错误消息不带 URL（`factory.rs:187-217` 只带 `session_id`）；⑤ at-rest 三档加密 + 切档重加密。

**唯一的缺口是一条线**：`session.open` 走明文 URL，而不是走已有 `SecretRef`。修法按性价比排序，**A 档优先**：

| 档 | 做法 | 成本 | 收益 |
|---|---|---|---|
| **A（推荐，最小改动）** | 实现 `HostApiProvider::resolve_secret`（接 `shared::crypto` + 三档 vault），驱动 `session.open` 传 `SecretRef` + 目标结构（host/port/db/user），明文只在插件执行 `resolve` 的那一瞬间存在 | 低（1 个 trait 方法 + 1 处序列化 + 1 处插件侧调用） | 明文不进长期驻留的 `params`；插件目录无明文；权限闸与审计点现成。**进度：宿主侧已落地（C2a）；`session.open` 侧未动 —— 已装插件（Oracle / SQL Server / JDBC / ODBC）都读 `params.password`，它们是本仓库之外的产物，改协议必须与插件侧同步，否则存量驱动立刻失效** |
| B | `SecretRef` + 短时令牌（TTL 30s、绑 `conn_id`、一次即废） | 中 | 再压缩窗口，但需宿主维护令牌表 |
| C | 分级：T1 原生驱动在进程内直取，不经 IPC | 中 | 只对 4 个内置有效 |
| D | 免密认证（Kerberos / SSO / 云 IAM）；`url_params.rs:38` 已认 kerberos principal / keytabPath | 高（依赖环境） | 根本消除口令 |

不做：同用户进程"Do it yourself 加密传输"（没意义）、内核 MITM 代理（等于 T4）、承诺"凭据不出内核"。

**JDBC 协议层要求真实口令，所以"运行时凭据不出内核"做不到。** 文档与 UI 都不能这么写；能承诺的只有"明文不长期驻留、不进日志、不进插件目录"。DBeaver 也是同一条线：`JDBCConnectionOpener.java:110-113` 把 `connectProps`（明文 `Properties`）交给 `DriverManager`，同 JVM 内明文。

### 审计

现状**部分实现**（不是零）：`engine/src/services/policy_guard.rs:415-442` 的 `audit_sql` 已落全局库 `app_logs`，`target` 固定 `"audit.sql"`（`:470`），带 `conn_id` / `environment` / `outcome`；异步写、失败只 `warn`。三处调用：`denied`（`sql_service.rs:566`）、`confirm_required`（`:595`）、`allowed`（`:624`）。

缺口两层：
1. **三开关无独立消费**：`sqlLog` / `operationRecord` / `sensitiveTableAlert` 只在 `migrations/global/009` 的种子行出现，`crates/` 无按开关分流的逻辑；
2. **覆盖面只有"语句级策略事件"**：无连接级（建立/断开/重连/隧道起落）、无驱动级（族回退、版本不符）、无凭据授予事件。

要做，三件事缺一不可：

1. `Observe` 层：有隧道时在本地监听两端计量，**驱动无法漏报**；
2. 落库表 + 查询入口；
3. 三开关分级：`operationRecord`（连接/执行/DDL，先做）→ `sqlLog`（SQL 全文 + 参数脱敏，后置）→ `sensitiveTableAlert`（依赖库表敏感度标注，最晚）。

`Direct` 连接没有中间点，覆盖率只能退化为"驱动上报"——口径必须写明，不能对外说"全量审计"。

## 6. 驱动边界：五类，内核只留 4 个

| 类 | 内容 | 定位 | 状态 |
|---|---|---|---|
| **T0 本地源** | SQLite / DuckDB / Parquet / CSV / JSON | 文件源，无网络语义 | ✅ |
| **T1 原生 Rust** | `tokio-postgres` / `mysql_async` / `rusqlite` / `duckdb-rs` | 主力，能力位最细 | ✅ 4 个，**冻结** |
| **T2 ADBC** | `adbc_driver_manager` + 厂商 driver | 标准 + Arrow 原生；`set_max_rows` / `set_batch_size` 对得上 `FetchCaps` | ❌ 未引入 |
| **T3 sidecar 插件** | 任意语言（sqlx 存量、JVM-JDBC、Python、ODBC 桥） | 长尾与隔离 | ✅ 已接线（`SidecarDriverFactory`） |
| **T4 内核直连 JDBC/ODBC** | —— | **不做** | `JdbcDriverDiscovery` 空实现 |

**"内核 4 个、之后全走插件"的三个前提**（缺一个就退化成"开箱只有 4 种库"）：

1. **内置插件包**：随安装包分发 Oracle / SQL Server / 达梦 / 金仓；
2. **4 个原生也走同一协议**（in-tree fast path），否则两条通道的 `Applied` / `len_hint` / 取消语义分叉；
3. **允许同族替换**："冻结"冻结的是**编译期依赖集合**，不是"永不换实现"——`duckdb = "=1.20001.0"` 与 `arrow = "60.1.0"` 已互为约束（根 `Cargo.toml:116-137`）。

**准入四条**（T2 / T3 通用）：能声明 `ConnectCaps`+`FetchCaps`；过类型保真矩阵；过取消活性探针；有 `Acceptance::verified` 的可复现用例。

**内核保底**：`Cargo.toml:149-153` 明写"再引用 sqlx 就等于把剥离掉的内核又长回来"，建议加 CI 检查而非只留注释。

## 7. 落刀顺序

| 刀 | 内容 | 风险 | 验收 |
|---|---|---|---|
| **L-1a** | 修 D5 事务独占连接（PG 持锁到 commit/rollback；DuckDB/SQLite 同构核对） | 中 | 事务未提交时另开查询 → 阻塞而非混入；rollback 后另存数据不丢 |
| **L-1b** | 修 D6 取消诚实化：能力位 `cancel=false` + 文案"已放弃等待"；令牌改 per-request（`sql_service.rs:1250/1267`） | 低 | 取消 A 不影响 B；文案矩阵 |
| **L-1c** | 修 D7：`pool_size` 要么接线要么从 UI 移除；`resolve_family` 回退在 UI 明示 | 低 | 高级页不再有"配了无效"项 |
| **L-1d** | 凭据接线（A 档）：实现 `HostApiProvider::resolve_secret` + `session.open` 传 `SecretRef` | 低 | 插件 `params` 里搜不到明文；`resolve` 有审计 |
| **L0** | 修静默降级：`(verify=true, ca=None)` 不再落 `Require`，改用系统信任库 `VerifyCa`（`url_params.rs:459-464` + 改 `:1112-1113` 测试期望） | 极低 | 勾"校验"不填 CA → 仍校链 |
| **L1** | `ConnectCaps` 三项**进能力表**（不是 `descriptors.rs`，见 §4），逐驱动表态 —— **已做（C7a）**：`capability::CONNECT_CAPABILITY_TABLE` + 3 条对齐测试；入口守门与两条建连通道同门 **已做（C7b）**；内置恰好四个的把门 **已做（C7c）** | 零 | 编译 + 字典测试强制表态 + 反向验证（改真值/漂移 id 各红） |
| **L2** | 插件 TLS 通道：`tls` 显式进 `session.open` 协议；`structured_tls` 能力位 | 低 | 插件能拿到 ca/cert/verify 意图 —— **已做（C3a）**：`params.tls` 注入 + `driver.describe` 后按 `structured_tls` 核对，要求校验而驱动没声明即拒绝建连 |
| **L3** | `Endpoint` + `from_endpoint`；4 个 native 驱动改签名；`chain.rs` 返回 `Endpoint` | 中 | 隧道 + `verify-full` 同时成立（真机 PG）—— **已做（C4a/C4b/C4c）**：`Endpoint{target,dial,server_name}` + `apply_network_method_endpoint` + PG `DomainTlsConnector` + MySQL `with_danger_tls_hostname_override` + 入口按**实现 id** 注入（`ssl_vocabulary_driver`），真机 PG 一绿一红互为证据。剩：`auth`/`via`/`audit` 字段（归 C5/C6） |
| **L4** | `Layer` 正交化：一个连接一份能力清单；UI 三个独立开关 | 中 | SSH + TLS 同时开 |
| **L5** | 审计三开关分级（`audit.sql` 已有通道，扩覆盖面）+ 连接级事件 | 中高 | 驱动漏报率为 0（隧道连接） |

L-1a/b/c/d 是**正确性修刀**，与 L0–L5 的架构刀互不依赖、可并行；但 L-1a 会暴露串行代价，**先于任何"边取边落"的承诺**。L3 是 L4 的前提。

## 8. 明确不做

- **不做"凭据不出内核"**（JDBC 做不到，只有缩短窗口）；
- **不做内核直连 JDBC/ODBC**（T4），交给 T3；
- **不改写用户给连接信息的习惯**：地址仍是唯一真相源（`README` §1「地址单一权威」），`Endpoint` 是内部派生，不上升为用户字段；
- **不为 `Opaque` 驱动造隧道**（改不了 endpoint 就别假装支持）；
- **不声称"全量审计"**（`Direct` 连接的覆盖率必须如实标注）。

## 9. 与既有文档的关系

| 文档 | 层次 | 与本文关系 |
|---|---|---|
| `connection/README.md`、`connection-module-spec.md`、`connection-dev-plan.md` | 模块规范与实施计划 | 本文是它们的**传输层契约补充**；实施刀应并入 dev-plan |
| `connection-dialog-architecture.md`、`execution-context-model.md` | 对话框与执行上下文 | 本文不改 UI 编排；`execution-context-model.md` 未开工部分（0.2.4）与本文的"job 句柄"问题相邻 |
| `docs/analysis/连接三处对齐与自研扩展-建议.md` | UI 呈现（导航角标 / 属性分节 / 驱动二级选择） | 不同层：本文定接口，它定呈现 |
| `editor/fetch-contract.md` | 取数 | 共用 `ConnectCaps`；`FetchCaps` 可先落，不依赖本文 L3 |
| `docs/analysis/驱动类型保真与结果集行数上限-DBeaver机制对标.md` | 取数起点调研 | 事实层失真口径的唯一来源 |
