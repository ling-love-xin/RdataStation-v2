# 分析引擎以项目为根 + 资产 Parquet 化 + 凭证/扩展分层

> 状态：执行中（2026-12-10）。四项决定的方案合并在本文；**§2、§3、§4.3 与 §2.3 的换根闸口
> 已在 `main` 落地**（刀 0 → 3c-6，以及刀 4，落点见 §9.2 / §9.3），§4.2 引擎侧
> 与 §5 扩展 policy 生效待刀 5 / 刀 6（都依赖刀 4 的实例生命周期，现已具备）。
> 前置阅读：`analysis-instance-sessions.md`（单实例 + 每编辑器一条会话）、
> `../analytics_resource/duckdb-ownership-m6-slimming.md`（所有权收口与全局写守卫）。

## 1. 结论先行

| 主题 | 现状 | 目标 |
| --- | --- | --- |
| 引擎根 | `open_in_memory()` + `ATTACH analytics` + `ATTACH rds_global`（两者 RW） | `<项目>/.RSmeta/analytics.duckdb` 为根，另 `ATTACH ':memory:' AS memory` |
| 全局资产库 | `<RDS_HOME>/data/system/analytics.duckdb`（`rds_global`） | **删除**；表型资产改 Parquet + CAS |
| 全局写守卫 | `sql/guard.rs` 拒写 `rds_global`、拒 `USE rds_global` | 整层删除 |
| 引擎 Secret | 全系统一个目录 `data/system/secrets` | 项目级 `<项目>/.RSmeta/secrets/engine` |
| 用户连接 Secret | 项目内所有连接共用一个目录 | **一连接一目录** `secrets/connections/<conn_id>` |
| 引擎扩展 | 系统目录 + `autoload=true` | 系统目录（字节）+ 项目 `engine_extensions.policy`（能力） |
| 用户连接扩展 | 项目目录 + `autoload=true` | 项目目录（字节）+ 项目 `connection_extensions.policy`（能力 + 指纹 + 可选自动加载） |
| 无项目状态 | 合法（`ensure(None, …)`） | **不再存在**：实例只在项目打开时创建 |

四条决定之间是解耦的：Parquet 只解决资产存储，项目为根只解决实例生命周期，Secret 与扩展各自独立。落地顺序见 §9。

## 2. 引擎根：项目文件 + 内存挂载

### 2.1 形态

```text
<项目>/.RSmeta/analytics.duckdb        ← 根（main），catalog 名预期 = analytics
  ├── memory                            ← ATTACH ':memory:' AS memory（临时结果）
  │     └── rds_tmp                     ← 跨会话临时 schema（不落盘）
  └── <源别名>                          ← 联邦 / 加速挂载（只读）
```

- 根库即项目分析库，`query_results` / `analytics` / insight 存储都在这里。
- `ATTACH ':memory:' AS memory` 保留 `memory.rds_tmp` 的全部引用（仓内约 76 处），临时结果仍然不落盘。
- `home_directory` 仍钉在 `<RDS_HOME>`；`temp_directory` 仍钉在 `<RDS_HOME>/tmp`。

### 2.2 已实测（2026-12-10，DuckDB 2.0.1）

起因是根 catalog 名必须等于文件名主干，否则全仓 `analytics.xxx` 与 `USE analytics` 全部失效，且同一文件不允许二次 `ATTACH`、没有别名退路。四条全部成立，已钉成用例 `crates/engine/tests/engine_project_root_probe.rs`：

| 事实 | 实测值 |
| --- | --- |
| 文件根的 `current_database()` | `analytics`（= 文件名主干，`PROJECT_BASE_ALIAS` 不用改） |
| 文件根下 `duckdb_databases()` | `["analytics","system","temp"]`——**不自带 `memory`** |
| `ATTACH ':memory:' AS memory` | 成功；挂完清单变 `["analytics","memory","system","temp"]` |
| `memory.rds_tmp` | 建 schema / 建表 / 读回都成立 |
| `USE analytics` 后未限定名 | 落项目文件（`analytics.bare_probe` 可读） |
| 关库再开 | 项目文件的表还在，`memory` 不会被持久化 |

结论：§2.1 的形态**不需要**退路设计；`ATTACH ':memory:' AS memory` 是必须动作（文件根不自带内存库），不是冗余。

### 2.3 生命周期

- 打开项目 → `analysis_bases::sync(root)` 只**发布路径**（不造文件）→ `drop_instance()` + `duckdb_root::reset()` 拆掉上一个项目的引擎 →
  下一次真正要用分析引擎时才 `Connection::open(<项目>/analytics.duckdb)` → 配置 → 建 `memory.rds_tmp` → 挂源。
- 关闭项目 → 同一个闸口：先拆实例（会话全关、连接克隆全 drop），再放根连接（WAL 落盘、文件句柄还给系统）。
- 切项目 = 关闭 + 打开，**不再有** `DETACH/ATTACH analytics` 这条路径（文件根的 `main` 不是挂上来的，`DETACH` 无从谈起）。
- 同项目第二个实例：撞文件锁，明确报“该项目已在另一个窗口打开”（与今天 `ATTACH ... (READ_WRITE)` 的行为一致，不是新增限制）。
- 崩溃恢复：DuckDB WAL 自动回放；不再有“根是内存、会话全丢但不影响磁盘”的形态。
- **无项目 = 内存根**（`ensure(None)`）：`open_in_memory()` 的 catalog 名本来就叫 `memory`，
  所以无项目路径**不需要**再 `ATTACH ':memory:' AS memory`（2026-12-10 实测会撞
  `database with name "memory" already exists`）。`memory.main` / `memory.rds_tmp` 的限定名两种形态都成立。

### 2.4 连带删除

| 位置 | 动作 |
| --- | --- |
| `shared/src/duckdb_root.rs` | `ensure/ensure_write/isolated` 的 `global` 参数删除；`GLOBAL_ALIAS` 删除；`ensure_bases` 只保项目 + `memory` |
| `engine/src/duckdb/instance.rs` | `instance()` 语义从“进程单例”改为“当前项目实例”；`drop_instance` 常驻路径 |
| `store/src/persistence/global_db.rs` | 删 `duckdb_conn` 句柄与 `init_duckdb_tables` |
| `sql/src/guard.rs` | 删全局写守卫（`writes_global` / `touches_global_catalog` 及相关测试） |
| `engine/src/services/session_init.rs` | 删 `rds_global` 拒绝规则 |
| `store/src/persistence/analysis_sources.rs` | `PROJECT_ROOT` / `current_project_root` 的全局分支删除 |

## 3. 资产：**全局库**表型改 Parquet

**适用范围（2026-12-10 定稿）**：本节只改全局库那一侧的能力。项目侧的资产形态不动——
项目表资产仍是 `analytics.rds_archive.arc_<snapshot>` 物理表，项目文件资产仍是文件，
两者跟着项目文件走、不搬 CAS。所以项目侧不需要预取，§3.6 的预取只服务全局资产。

"表型资产换 Parquet"的理由是**换掉全局 duckdb 这个存储容器**，不是要统一两侧形态；
项目侧本来就有自己的 duckdb 文件，没有要换的东西。

### 3.1 落点

```text
<RDS_HOME>/data/system/
├── global.db                                   ← 资产元数据（不变）
└── cas/                                        ← 内容寻址（沿用）
    ├── objects/<hh>/<sha256>                   ← 文件型资产 blob（现状）
    └── tables/<hh>/<sha256>.parquet            ← 表型资产 blob（新增）
```

全局库表型资产**不再有** `rds_global.res_*` 表；一个版本 = 一个不可变 parquet + 一条 manifest。
项目侧 `analytics.rds_archive.arc_*` 不受影响，继续保持表形态。

### 3.2 manifest 扩展

在现有文件 manifest 基础上增加表相关字段：

| 字段 | 含义 |
| --- | --- |
| `kind = "table"` | 区分文件 / 表 |
| `schema` | 列名 + DuckDB 类型（按顺序） |
| `rows` | 行数 |
| `blob_sha256` / `bytes` | 与文件型一致 |
| `source_hash` | 上游内容指纹（升级自哪个项目表 + 该表的 `content_hash`） |
| `duckdb_version` | 写入时版本（读取兼容性排查用） |

### 3.3 动作映射

| 现有 | 新形态 |
| --- | --- |
| `CREATE TABLE rds_global.res_x_<ts> AS SELECT * FROM analytics.y` | `COPY (SELECT * FROM analytics.y) TO '<cas>/tables/staging/<tmp>.parquet' (FORMAT parquet, COMPRESSION zstd)` → 校验 → rename → 登记 |
| `SELECT * FROM rds_global.res_x` | `SELECT * FROM read_parquet('<abs>')`；需要常用名时在项目库建视图 `analytics.v_<asset>` |
| `table_ref` 指向全局表名 | 指向 manifest（与文件型相同结构） |
| `restore_global_table_version` | 新 head 指向旧 manifest，不复制字节 |
| `prune_version_tables` | 删 blob，交给 CAS mark-sweep（24h grace） |
| `rds_global.rds_archive.arc_*` 存档 | 同样落 parquet，schema 归 `arc`；项目侧 `rds_archive` 仍是物理表 |

**表形态存量行的处置（2026-12-10 落地）**：`rds_global` 一旦不再挂载，历史上按表形态登记的
全局行 / 全局引用在本机**没有任何连接能读到**。这一档不做兼容读取，也不改造成“读 CAS 目录”
（那是另一套读取面），而是统一按“存量版本不可用”处理：

| 入口 | 行为 |
| --- | --- |
| `GlobalTableVersionRow::present()` | 表形态恒 `false`（与项目侧同一口径：parquet 查 blob） |
| `GlobalTableVersionRow::read_expr()` | 表形态返回错误，不再拼 `rds_global.<schema>.<table>` |
| 资产库详情打开（`open_analytics_table` / `open_global_ref`） | `cas:` → 本机 blob 取样；表形态 → 提示“全局分析库已退役，请重新升级一次生成 parquet 快照” |
| 分发到项目（`distribute`） | 同上：表形态直接报错，parquet 形态按本机 CAS 路径读 |
| 升级 / 分叉的 `definition_sql` | 只写内容寻址说明（`-- … sha256=<hash>`），不写 catalog 名、不写绝对路径 |
| 分叉的 `analytics_table` | 写 `cas:<sha256>`（与父行同一套编码）；`source_path` 置空 |

### 3.4 类型边界

升级前探测列类型：`ENUM` / `UNION` / `HUGEINT` / `BIT` 等 Parquet 往返有风险的，**拒绝升级并说明列名与类型**，不静默降精度。
`STRUCT/LIST/MAP/DECIMAL/TIMESTAMP` 按 Parquet 标准往返，需一次真机回归。

### 3.5 存量迁移

- 扫描 `rds_global` 中所有 `res_*` / `arc_*` 表 → 逐张导出 parquet → 写 manifest → 回填登记行的 `analytics_table` 为 `cas:<sha256>`。
- 本机实测该库 798 KB、无 `res_*` / `rds_archive`（二进制扫描零命中），迁移成本为零；他人环境需一次性脚本。
- 迁移完成后 `analytics.duckdb`（全局）可删。

### 3.6 跨机器与预取缓存

**先解决一个设计前提：不在 SQL / 视图里持久化绝对路径。**

- manifest 只存 `blob_sha256` 与相对键；登记行存逻辑引用 `cas:<sha256>`。

**读取面实际口径（2026-12-10 落地，与本节原方案不同）**：采用**读时解析**，不做物化视图。

- 面板引用名 / 导出 / 取样 / 列结构一律在读取那一刻把 `cas:<sha>` 解析成本机绝对路径，拼成 `read_parquet('<本机 CAS 绝对路径>')`（`workbench::components::data_objects::{asset_sql_ref,asset_blob_present}`、`engine::duckdb::export::export_from_expr`、`mock_generator::columns_of_from_expr`、`analytics_resource::resource_host::detail_actions::open_blob_sample`）。
- 绝对路径只出现在**运行时 SQL** 里，不进任何持久化字段——这一条与原方案一致，所以“项目被移动 / 换机器后留下失效绝对路径”的风险同等规避。
- **为什么没走 `analytics.v_<asset>`**：视图会把绝对路径写进 DuckDB catalog，而它正好是我们明确不持久化的东西；另外视图名与用户自己的表同名时谁赢，属产品决策（改名 → 用户 SQL 失效；覆盖 → 用户的表被抢）。等这两条定了再谈视图化。
- 现状代价：同一份 blob 在多个文档里被反复 `read_parquet` 解析（每次都是新扫描）。若后续测到明显开销，再考虑按需在内存库建视图（`memory.v_<asset>`，内存库不持久化，正好绕开上面两条）。

**缺 blob 时**：明确报“资产不在本机（附资产名与 sha 前 12 位）”，不把 DuckDB 的 `No files found` 抛给用户。

**预取**：

1. 打开项目时扫描该项目 pin 的 manifest（`table_ref`、分发引用的 `origin`），对照本机 CAS；
2. 缺的进“待取”队列，后台按来源拉取到 `cas/tables/`；
3. 拉取完成前该资产状态为“取回中”，不被标记为可用（不做半可用）；
4. 拉取失败保留在待取清单，管理面可重试。

**与 GC 的关系**：blob 去留由“是否有存活引用”（`global.db` / `project.db` 的 manifest 引用）决定，与文件型资产同一套 mark-sweep。预取在写 blob 的同时写引用；没有引用的预取对象才会被回收。缓存目录就是资产 CAS，不另设一层缓存树（内容寻址天然去重）。

**来源**：见 §11。可能是项目包内相对路径、共享盘或对象存储；解析顺序放配置里，不写死在代码中。

## 4. Secret 分层

### 4.1 目录

```text
<项目>/.RSmeta/secrets/
├── engine/                      ← 分析引擎实例（一个项目一份）
└── connections/<conn_id>/       ← 用户连接（一个连接一份）
```

分两棵子树的原因：DuckDB 启动时会把 `secret_directory` 下**直接**存放的 `.duckdb_secret` 自动载入。混在一层，引擎会看到用户连接的全部凭据，隔离失效。

### 4.2 引擎

- **已落地（2026-12-10，刀 5）**：实例打开时按 `DuckDbScope::Engine { project }` 配置，
  `SET secret_directory = <项目>/.RSmeta/secrets/engine`（`instance.rs::open_tagged`）。
  此时 SecretManager 未被使用，设置必成功；实例关闭即释放，“用过不能再改”不再是问题。
- 凭据目录与引擎同源：`secret_integration::resolve_target` 从目标库路径
  （`<root>/.RSmeta/analytics.duckdb`）反推项目根（`shared::duckdb_root::project_root_of`），
  再取 `ProjectPaths::secrets_engine_dir()`；推不出项目才退回 `{system}/secrets`
  （无项目时引擎自己也是 `DuckDbScope::System`，两边仍对齐）。
- `analysis_db_for_scope`：有项目时 `G_` 与 `P_` **都落当前项目分析库**（因此两者凭据都进
  该项目引擎目录）；无项目时 `P_` 明确 `None`、`G_` 退旧全局路径。
- 联邦凭据：**PERSISTENT** 落该目录。G_（全局登记）连接被多个项目当源时，凭据会在每个项目各存一份。
  - 接受这个复制：文件约 400 B，磁盘成本可忽略。
  - 轮换代价：改一次 G_ 密码不会自动同步到各项目；认证失败时给明确提示——“该连接的凭据可能已在别处轮换，请在连接属性里更新后重试”，并附项目路径。
- 同时**保留**会话级 Secret 作为可选路径（`CREATE OR REPLACE SECRET` 不带 PERSISTENT）：Oracle 已是此路径（`federation/session.rs`）；不想落盘的 L1 源也可走它。
  - 前置：挂载时需拿到明文连接串。`FederatedSource::new` 注释写“`url` 是运行时连接串（含凭据）”，但 `duckdb_config.rs` 又记着“连接串里的口令是脱敏的，靠 Secret 目录补”。**这两处必须核对 `federated_records()` 的取数路径后再决定 L1 默认走哪条。**

### 4.3 用户连接

- `secret_directory = <项目>/.RSmeta/secrets/connections/<conn_id>`；建连时 `create_dir_all`，删连接时删整个目录。
  - **已落地**（`connection_dialog::services::connection_service::runtime::duckdb_scope_dir_defaults`）：建连与重连配置两个注入点都带上 `conn_id`，写成驱动属性 `secret_directory` / `extension_directory`（属性赢过 `configure_connection` 的系统级默认，顺序见 `native::duckdb::new_with_properties`）。
  - 曾按 `<项目>/.RSmeta/secrets`（项目共用一层）注入过一版，与本节口径不符：那会让 DuckDB 把该目录下直接存放的 `.duckdb_secret` 全量载入，A 连接的口令进 B 连接的实例，同名 secret 互相覆盖。已改。
- 扩展目录**按项目共用一份**（`.RSmeta/duckdb/extensions`），不按连接复制：字节大，且同项目内多条连接用同一份扩展没有隔离诉求。
- 因为目录已按连接分，文件名不必再带前缀，直接用 secret 名。
- 全局作用域连接（若仍允许在项目中打开）同样落当前项目的 `connections/<conn_id>`——“无项目状态”取消后，不存在没有项目归属的连接。

### 4.4 存量迁移

- `{system}/secrets/*.duckdb_secret` 中，`p_…` 前缀的按连接所属项目分发到 `secrets/engine/`；
- `g_…` 前缀的不迁移，标记为“待重建”，首次使用时按连接重新注册（避免猜它属于哪个项目）；
- 迁移脚本幂等，失败不阻塞启动，只在管理面留一条待处理项。

## 5. 扩展：两个 policy 文件

### 5.1 文件

```text
<项目>/.RSmeta/duckdb/
├── engine_extensions.policy        ← 引擎扩展的能力白名单（字节在系统目录）
├── connection_extensions.policy    ← 用户连接扩展的白名单 + 指纹 + 是否自动加载（字节在项目目录）
└── extensions/v<ver>/<platform>/   ← 用户连接扩展的字节（现状位置，保留）
```

两个文件分开：用户可单独控制两侧，`connection` 侧允许 `auto_load = true` 而不影响引擎。

### 5.2 格式

`engine_extensions.policy`：

```toml
allow = ["mysql", "postgres", "sqlite"]
pin = "v2.0.1"          # 可选：锁版本；空 = 跟随内核
```

- 引擎侧恒为显式加载：`autoload_known_extensions = false`，打开项目时按 `allow` 逐个 `LOAD`。
- 引擎会话里 `LOAD` / `INSTALL` 语句一律拒绝（SQL 守卫），否则用户一条语句就能绕过 policy。

`connection_extensions.policy`：

```toml
auto_load = false        # 用户可单独打开
allow = ["httpfs"]
require_sha256 = true

[files]
httpfs = "9f2c…"          # 安装时写入
```

- `auto_load = true` 时：**不用 DuckDB 的 `autoload`**，而是在连接建立时按 `allow` 逐个校验指纹再 `LOAD`。用户感知是“自动”，机制是“显式且可校验”——指纹校验不会被绕过。
- `auto_load = false` 时：用户 SQL 用到未加载扩展 → 明确报“本项目未安装/未启用 x”，附“安装到本项目”入口。
- `require_sha256 = true`（默认）：磁盘文件与登记指纹不符 → 拒绝加载并提示；未登记的 `.duckdb_extension` → 跳过并提示“检测到未登记文件，是否登记”。
- 用户显式在连接属性里写的 `extension_directory` / `secret_directory` 仍然优先（属性赢），但**必须过同一条指纹规则**。

### 5.3 信任边界

`LOAD` 等于执行原生代码。引擎扩展由我们分发、位于 `<RDS_HOME>`，按“可信代码”处理；项目目录里的 `.duckdb_extension` 随项目走、可能来自他人，按**不可信输入**处理，故有指纹校验与“未登记不加载”。

**已落地（2026-12-10，刀 6）**：

- 引擎能力入口只有一个：`engine::duckdb::extensions::load_by_engine_policy(conn, project_root)`
  —— 读 `<项目>/.RSmeta/duckdb/engine_extensions.policy`，对 `allow` 里的每个扩展发一次
  **显式 `LOAD`**（已装的秒过，缺字节只降级那一格并给出"字节该放哪"的可读原因）；
  **不 `INSTALL`**（打开项目不该联网，方案 §10.1）。文件不存在 = 未表态 → 用随包默认白名单
  （`mysql` / `postgres` / `sqlite`）。调用点在 `instance::open_tagged`，逐扩展 warn 不阻塞实例。
- 用户 SQL 里的 `LOAD` / `INSTALL` 仍然被写闸门挡在"分类不了"一档（`sql::guard`，
  用例 `unclassifiable_commands_are_denied` 已钉），只有系统会话能发——否则一条 `LOAD`
  就绕过 policy。`autoload_known_extensions = false` 与这条是同一层防线。
- `connection_extensions.policy`（`auto_load` / 指纹）**尚未接线**：用户连接侧只在建连时注入
  三个目录属性，指纹校验与"未登记不加载"待后续刀。

### 5.4 配置项的形状也要改

现状 `store/src/duckdb_config.rs::configure_connection(conn)` 隐式假设“系统级默认”，用户连接再靠属性反向覆盖。项目为根之后这个假设不成立，改成显式作用域：

```rust
pub enum DuckDbScope<'a> {
    Engine { project: &'a Path },
    UserConnection { project: &'a Path, conn_id: &'a str },
}
pub fn configure(conn: &Connection, scope: DuckDbScope<'_>) -> Result<(), CoreError>;
```

| 项 | Engine | UserConnection |
| --- | --- | --- |
| `home_directory` | `<RDS_HOME>` | `<RDS_HOME>` |
| `extension_directory` | `<RDS_HOME>/third_party/duckdb` | `<项目>/.RSmeta/duckdb/extensions` |
| `secret_directory` | `<项目>/.RSmeta/secrets/engine` | `<项目>/.RSmeta/secrets/connections/<conn_id>` |
| `autoload_known_extensions` | `false` | 由 policy 决定 |
| `autoinstall_known_extensions` | `false` | `false` |
| `memory_limit` / `temp_directory` | 同现状 | 同现状 |

属性覆盖仍保留在 `driver/src/native/duckdb.rs`（用户值最后应用），但 `configure` 已是正确的作用域默认值，不再是“先给错的再改回来”。

## 6. 数据流总览

```text
打开项目
└── DuckDbEngine（根 = <项目>/.RSmeta/analytics.duckdb）
    ├── configure(Engine{project})
    │     ├── extension_directory = <RDS_HOME>/third_party/duckdb
    │     ├── secret_directory    = <项目>/.RSmeta/secrets/engine
    │     └── autoload = false
    ├── 跑 project_analysis 迁移
    ├── ATTACH ':memory:' AS memory → CREATE SCHEMA rds_tmp
    ├── 按 engine_extensions.policy 逐个 LOAD（失败 → 该项目能力缺失，明确报）
    └── 每个文档一个 AnalysisSession
          └── 联邦源 ATTACH（Secret 走 secrets/engine 或会话级）

用户连接自己的 DuckDB 文件
└── Connection::open(<file>)   ← 独立实例
    ├── configure(UserConnection{project, conn_id})
    ├── 按 connection_extensions.policy 校验 + LOAD
    └── 用户属性最后覆盖

进程内其他要写项目分析库的模块（mock 落库 / 洞察画像 / 工作台概览）
└── ProjectDatabaseManager::with_analysis_connection(db_path, work)
    ├── 根已是本项目 → 借一条 `USE analytics` 会话克隆
    ├── 根是**无项目内存根** → 换成该项目的文件根（内存根不持文件锁，换根安全）
    ├── 根是**别的项目**的文件根 → Err（换根必须先拆实例）
    └── 绝不第二次 `Connection::open` 同一个 `.duckdb`
```

**为什么这条通道是硬约束**：同进程对同一个 `.duckdb` 文件开第二条连接（`READ_ONLY` 也算）
必报 `IO Error: Cannot open file ...: 另一个程序正在使用此文件`；从另一个 DuckDB 实例
`ATTACH` 同一文件同样失败。2026-12-10 实测记录：

```text
第二连接打开分析库：失败 → IO Error: Cannot open file "...analytics.duckdb":
  另一个程序正在使用此文件，进程无法访问。
```

连带后果（同一根因，本轮一起修）：

| 位置 | 症状 | 修法 |
| --- | --- | --- |
| 数据对象面板表段 | 表清单恒空、项目表型资产被标「表已不在」 | 刀 A：`ProjectDatabaseManager::list_analysis_tables` |
| mock 落库 / 追加 | 建表失败、表清单空 | 刀 B：见下 |
| 工作台概览「表数」 | 打开项目就报「打开分析库失败」 | 刀 B：借 `with_analysis_connection` |

### 6.1 mock 落库改 parquet 桥（刀 B）

`MockEngine` 的临时表在**它自己的进程内存库**里，与项目分析库不是同一个实例，因此原来那条
「`ATTACH` 项目库 → `INSERT SELECT` → `DETACH`」的跨库直写在根连接独占文件后**必然失败**。
现在改成两段，写入方变成本来就持有文件的那条根会话：

```text
mock 内存实例：  COPY "temp_mock_x" TO '<tmp>/rds_mock_land_<pid>_<nano>.parquet' (FORMAT PARQUET)
项目库根会话：   CREATE TABLE "目标" AS SELECT * FROM read_parquet('<tmp>/...')        ← 新建
                INSERT INTO "目标" (列…) SELECT 列… FROM read_parquet('<tmp>/...')     ← 追加
                （追加前：目标缺列直接报；`unique: true` 的列先做冲突预检，撞了整批拒绝）
无论成败：删中转文件；只有落地成功才收临时表（失败留着给重试）
```

语义不变的部分：同名不覆盖（建表失败报「请改用追加」）、列清单取自结果自身、追加时目标表
多出的列走默认值。变的部分：建表由显式 DDL 变成 `CREATE TABLE AS`，因此**不再带 NOT NULL /
唯一约束**——v2 本来就不建主键 DDL，`unique` 一直靠追加前预检，口径未变。

## 7. 风险

| 风险 | 说明 | 缓解 |
| --- | --- | --- |
| catalog 名不是 `analytics` | 限定名全仓要改 | 动根前实测一次 |
| `memory.rds_tmp` 的 `search_path` | `USE <源>` 会重置 search_path | 已有“切回后重新钉 `memory.rds_tmp`”的逻辑（`accel.rs`），换根后要重验 |
| 切项目成本 | 关实例 = 全部会话失效 | 确认切项目流程本来就重建工作区；否则先补“等待、提示” |
| 测试隔离 | engine 441 个单测目前用内存根 `isolated()`，换文件根后每例一个临时库 | 保留 `isolated()` 用内存根（测试专用），生产路径才用文件根 |
| Parquet 类型边界 | ENUM/UNION/HUGEINT/BIT | 升级前探测，拒绝而非降精度 |
| 指纹校验误伤存量 | 已有项目没有 policy | 首次打开时按磁盘现状生成 policy（`require_sha256=false` 起步，用户可改 true） |
| G_ 凭据轮换不同步 | 每项目一份 | 认证失败文案点明“可能已轮换 + 项目路径” |
| 项目体积 | 扩展目录 + 几十 MB | 确认 `.RSmeta/duckdb/extensions` 在 `.gitignore`；项目导出清单排除它 |

## 8. 验收口径

1. `cargo test -p rds-engine --lib`、`-p rds-sql --lib`、`-p rds-analytics-resource --lib -- --test-threads=1` 全绿。
2. `--test global_write_guard` 随守卫一起删除；不得留下引用。
3. 真机：打开项目 A → 根 `current_database() = analytics`；`memory.rds_tmp` 可见；联邦 MySQL + SQLite 同会话 join 通过。
4. 打开项目 B 的第二个实例 → 明确报“已在本窗口打开”，不是 DuckDB 原文。
5. 表型资产升级 → CAS 出现 parquet；`read_parquet` 行数与原表一致；版本恢复不复制字节。
   升级 / 分叉写进 `definition_sql` 的只有 `-- … sha256=<hash>`，`analytics_table` 是 `cas:<sha256>`。
6. Secret：项目 A 的 `secrets/engine` 里没有项目 B 的凭据文件；用户连接 A 看不到连接 B 的目录。
7. 扩展：删掉 policy 里的一项 → 该项目立即失去该能力；往项目目录塞一个未登记 `.duckdb_extension` → 不加载且提示。
8. 全局库退役后：资产库里表形态的存量行点开 → 提示“请重新升级一次生成 parquet 快照”（不是 Catalog Error）；
   数据面板 / 洞察新建里**不存在**任何“全局分析表”入口。

## 9. 落地顺序（一刀一 commit）

| 刀 | 内容 | 可独立回退 | 状态 |
| --- | --- | --- | --- |
| 0 | `DuckDbScope` + 两个 policy 文件的读写与默认值（行为不变） | 是 | 已提交 |
| 1 | Parquet 表资产写入路径（新资产走新路，旧路径保留） | 是 | 已提交 |
| 1b | CAS mark-sweep 回收（`TableCas::sweep` + `reachable_shas`） | 是 | 已提交 |
| 1c | 读取面按形态分派（引用名 / 失效判定 / 导出 / 列结构 / 取样 / 升级源） | 是 | 已提交 |
| 2 | 存量 `res_*` 导出 + 全局库停写 | 是 | 本机存量为零，无需脚本 |
| 2b | §2.2 四条事实钉成用例 | 是 | 已提交（`engine_project_root_probe`） |
| 3 | 摘 `rds_global` + 删全局守卫 / `global_db` duckdb 句柄 | 是 | **已提交，拆成 3a → 3c-6（见 §9.2）** |
| 3b | 用户连接凭据目录按连接分（§4.3） | 是 | 已提交 |
| 4 | 引擎根换项目库 + `ATTACH ':memory:' AS memory` + 关项目拆引擎放根 | 是（回退到 memory 根） | 已提交（见 §9.3） |
| 5 | Secret 分层（引擎项目级 + 用户连接按连接）+ 存量迁移 | 是 | 引擎侧已提交（见 §9.4）；存量迁移未做 |
| 6 | 扩展双 policy 生效 + `autoload` 改造 + `LOAD/INSTALL` 守卫 | 是 | 引擎侧已提交（见 §5.3 / §9.5）；用户连接侧指纹未接 |
| 7 | 文档回写（README / 架构文档 / 用户手册） | — | 本文档已随刀回写 |

0–3 不依赖 4，可先做；4 是引擎内部改动，5/6 又依赖 4 的实例生命周期。

### 9.1 刀 3 的真实障碍（2026-12-10 实测）

`GlobalInstanceStore::with_duckdb` 表面是“全局库句柄”，实际上被当成了**通用 SQL 执行器**：parquet 导出（`TableCas::export_query(conn, read_expr)`）、manifest 计算（`manifest_for_source(conn, …)`）、源表存在性判断都跑在它上面。生产连接由 `production()` 注入 `GlobalDatabaseManager::duckdb_conn()` —— 那是共享根连接的一个 `USE rds_global` 克隆，所以 `analytics.*` 的源它也看得见，一直是“能用但语义错”。

因此摘 `rds_global` 前必须先定一件事：**这些 SQL 换谁执行**。三个候选：

| 候选 | 优点 | 代价 |
| --- | --- | --- |
| 分析实例会话（`instance.process_session()` / `process()`） | 它就是应用里 SQL 的规范执行者，指标/闸门/取消都在它身上 | `with_duckdb` 收的是 `&mut duckdb::Connection`，与 session 接口不同 → 约 19 处闭包要改写 |
| 项目写句柄（`ProjectDatabaseManager::duckdb_conn()`） | 接口最接近，改动最小 | 全局侧（无项目时）不可用；且会让全局 store 依赖项目生命周期 |
| 短命只读连接（每次导出开一条，用完即关） | 隔离干净，不受项目切换影响 | 每条导出多一次打开开销；跨库读 `analytics.*` 需要先 `ATTACH` 项目库 |

倾向第一个：与“分析实例是唯一 SQL 执行面”的口径一致，也顺手把 `global` 侧从“另一个 DuckDB 库的主人”降回“元数据仓库”。定了再动手，避免改两遍。

**结论（2026-12-10）**：按“谁的数据谁执行”拆分，没有引入新的执行面。
表型升级 / 分发跑在**项目连接**上（源本来就在项目库里）；文件型升级只要一个
`engine::duckdb::ephemeral_connection()` 短命执行器（源是 `read_csv_auto` 之类的表达式，不需要挂库）。
`GlobalInstanceStore` 于是彻底不再持有 DuckDB 句柄。

### 9.2 刀 3 的实际落地（2026-12-10，全部在 `main`）

| 刀 | 内容 |
| --- | --- |
| 3a | 表型升级的 manifest 与导出改走项目连接（不再借全局句柄） |
| 3b | 项目侧归档回表形态（确认 Parquet 只服务全局） |
| 3c-1 | `shared::duckdb_root` 摘掉全局底座句柄 |
| 3c-2 | `GlobalDatabaseManager` 只留 SQLite（删 `duckdb_conn` / `init_duckdb_tables`） |
| 3c-3 / 3c-3b | 删 `global_write_guard` 用例；写闸门只保留归档判定（`sql::guard`） |
| 3c-4 | 进程根连接与底座清单只剩项目分析库；`RootState` / `attach_bases` 去 `global` |
| 3c-5 | 删「全局分析表」数据源：`SourceKind::AnalysisGlobal` / `Picked::AnalysisGlobal` / `ArchiveScope` / `Collected.global_tables` / `SampleSource::global` / `engine::analysis::global` 模块整条摘除 |
| 3c-6 | 全局表快照的定义文本与登记列一律按 parquet 写（`analytics_table = cas:<sha>`）；`distribute` 的表形态分支改为明确报错 |

连带口径变化：
- `SessionRole` 不再有“全局库主人”那一档；底座清单（`duckdb_root::RootState` / `attach_bases`）里没有 `rds_global`。
  `RESERVED_ALIASES` 里**仍保留** `rds_global`：它不再是底座，但老项目里可能还有 `rds_global.xxx` 的 SQL，
  把名字占住可以让这类语句尽早报“别名不可用”，而不是被用户自己的源悄悄顶上。
- 资产库的 `RowScope::Global` 仍然保留（登记层要区分来源），但它不再是“能读的库”，只是“存量标记”。
- `crates/analytics_resource/src/global/` 目录名保留（指“全局资产登记”，不指“全局 DuckDB 库”）。

### 9.3 刀 4 的实际落地（2026-12-10）

| 面 | 改动 |
| --- | --- |
| `crates/shared/src/duckdb_root.rs` | 根从"内存库 + `ATTACH analytics`"改成**项目文件为根 + `ATTACH ':memory:' AS memory`**；`ensure` / `ensure_write`（`ensure` 别名）/ `isolated`（测试内存根）/ `reset` 语义重写；新增 `is_file_backed()` / `current_project()` / `same_project_path()` |
| 无项目路径 | `open_memory()` **不再**挂 `memory`（它自带同名 catalog，再挂撞 `already exists`） |
| `crates/engine/src/duckdb/instance.rs` | `refresh_bases()` 不再就地换根：目标项目与根不一致时**直接报错**（换项目必须拆实例重建），只保留同项目内的幂等确认 |
| `crates/workbench/src/components/project_host.rs` | 新增 `rebuild_analysis_engine()`：`drop_instance()` → `duckdb_root::reset()`；`on_opened` / `on_closed` 都先过闸口，并同步 `analysis_bases::sync` |
| `crates/workbench/src/services/analysis_bases.rs` | 注释回写：`sync` 只发布路径，建库发生在第一次用引擎时 |

三条实测事实（已写进用例 / 注释）：

1. **无项目的内存根自带 `memory`**：`open_in_memory()` 的 catalog 名 = `memory`，再 `ATTACH ':memory:' AS memory` 报
   `database with name "memory" already exists`。所以"必须挂 memory"只对**文件根**成立。
2. **换项目不能就地换根**：根连接是文件连接，实例的 `control` 是它的克隆；`ensure` 换根后克隆仍指着旧文件，
   且旧文件被本进程占着 → 切回去撞 `File is already open ... same PID`。所以闸口在宿主：先拆实例再放根。
3. **打开项目不建文件**：`analysis_bases::sync` 只发布路径，`.RSmeta/analytics.duckdb` 在第一次真正用分析引擎时创建
   （仍是"打开项目的副作用为零"这一条口径）。

验证（全绿）：`rds-shared --lib` 102、`rds-engine --lib` 439、`rds-workbench --lib` 326、
`rds-workbench --tests` 全部通过；`engine` 四个集成探针（`engine_project_root_probe` / `analysis_db_exclusive_probe` /
`federation_credentials_probe` / `duckdb_accel_probe`）通过。

### 9.4 刀 5 的实际落地（2026-12-10，引擎侧）

| 面 | 改动 |
| --- | --- |
| `shared::duckdb_root::project_root_of` | 从 `<root>/.RSmeta/analytics.duckdb` 反推项目根（形状校验：父目录必须是 `.RSmeta`、文件名必须是 `analytics.duckdb`） |
| `engine::instance::open_tagged` | 有项目 → `DuckDbScope::Engine { project }`（`secret_directory` = `<项目>/.RSmeta/secrets/engine`，扩展目录仍系统级）；无项目 → `System`（过渡） |
| `connection_dialog::secret_integration::resolve_target` | 凭据目录跟着项目根走（与引擎同源）；推不出项目才退回 `{system}/secrets` |
| `connection_dialog::secret_integration::analysis_db_for_scope` | 有项目时 `G_` / `P_` 都落当前项目分析库（`G_` 凭据因此"每项目一份"）；无项目时 `P_` → `None`、`G_` → 旧全局路径 |

验证：`rds-connection-dialog --lib` 186、`rds-shared --lib` 102、`rds-engine --lib` 439 全绿。

**未做**（明确留口）：§4.4 的存量迁移（`{system}/secrets` 里 `p_…` 前缀按项目分发）还没写脚本。
用户口径是"本轮 Secret 改口径的副作用直接删除即可"，所以旧目录里的凭据不做迁移，首次使用按连接重新注册。

### 9.5 刀 6 的实际落地（2026-12-10，引擎侧）

| 面 | 改动 |
| --- | --- |
| `engine::duckdb::extensions::load_by_engine_policy` | 新函数：读项目 `engine_extensions.policy`，对 `allow` 逐个发**显式 `LOAD`**（不 `INSTALL`）；文件不存在 → 默认白名单；返回逐扩展结果 |
| `engine::instance::open_tagged` | 实例打开时按项目 policy 加载（项目根由 `project_root_of` 反推），逐扩展 warn、不阻塞 |
| `sql::guard` | `LOAD` / `INSTALL` 留在"分类不了"一档（用户 / 进程会话拒），用例钉住 |
| 验证 | `rds-engine --lib` 440（新增 `engine_policy_drives_what_gets_loaded`：默认白名单条数 / 空 `allow` 一条不加载 / 不存在的扩展报 Err 不 panic）、`rds-sql --lib` 328 |

**未做**：`connection_extensions.policy` 的指纹校验与"未登记不加载"（用户连接侧）；`pin` 版本警告的呈现。

### 9.6 刀 A / 刀 B 的实际落地（2026-12-10，独占锁连带面）

根因只有一条：**同进程对同一项目库的第二次 `Connection::open` 必失败**（§6 实测）。刀 A、刀 B
把「谁在开第二条连接」逐个清掉。

| 刀 | 面 | 改动 |
| --- | --- | --- |
| A（`73c9bee6`） | 数据对象面板表段 | 新增 `ProjectDatabaseManager::list_analysis_tables`（文件不存在→空清单、根在别的项目→Err、借根会话读 `information_schema`），`source_picker::load::analysis_tables_of`（自开 `READ_ONLY` 连接）删除；面板 `Collected.tables_error` + 状态栏原因；新增集成用例 `data_objects_project_tables` |
| B | store | 新增 `ProjectDatabaseManager::with_analysis_connection(db_path, work)`：根同项目→借会话克隆；根是**无项目内存根**→换成本项目文件根（内存根不持文件锁）；根是别的项目→Err |
| B | `services::mock_generator` | 读路径（`existing_tables_at` / `table_append_status` / 追加生成期的自增接续）改走 `with_analysis_connection`；写路径改 parquet 桥（§6.1），`persist_table_at` 的同名预检放在导出之前（临时表落地即被收掉，二次点击要报「已存在」而不是「临时表不存在」） |
| B | `crates/mock` | 新增 `export_temp_to_parquet` / `drop_temp_table`；`write_temp_table_to_database` 保留但注释收窄（目标库被根连接持有时不可用） |
| B | `services::overview` | `analysis_counts` 不再自开连接（借 `with_analysis_connection` + `list_analysis_tables`） |
| B | 测试 | `mock_generator` / `mock_jobs` 里的「自开连接读库」改成借根会话；用例串行化 + 每次 `duckdb_root::reset()`（根是全局单例）；删过期探针 `mock_persist_exclusive.rs` |

验证：`rds-store --lib` 219、`rds-workbench --lib` 326、`rds-mock --lib` 243、`mock_generator` 12、
`mock_jobs` 11、`data_objects_project_tables` 2 全绿；`clippy -p rds-workbench -p rds-store -p rds-mock -p rds-engine --lib` 干净。

**仍未做**：`engine::analysis::persistent`（`list_persistent_tables` / `drop_persistent_table`）仍自开连接，
目前只有引擎单测在用，生产入口已无调用方（模块头已标注）。

## 10. 已定事项（2026-12-09）

1. **policy 随项目走，扩展字节不走。**
   `engine_extensions.policy` 与 `connection_extensions.policy` 都进项目、随项目导出/共享；`extensions/` 目录排除在导出与打包之外。
   打开项目时 policy 存在但字节缺失：按 policy 尝试加载，失败只降级该能力并给出“扩展未随项目携带，请安装到本项目”，不阻塞打开。

2. **`pin` 与系统实际版本不一致：用系统版本 + 警告。**
   不拒绝启动。日志 warn + 管理面状态行一条（“项目 pin v2.0.1，系统实际 v2.0.2，已按系统版本加载”）。
   理由：扩展是能力而不是数据契约，版本差异最多表现为行为变化，不该把项目挡在门外。

3. **跨机器预取缓存：做。** 形态见 §3.6。

## 11. 未决

1. 预取缓存的**来源**还没有定义：跨机器意味着 blob 必须来自某处（共享盘 / 对象存储 / 用户同步目录）。在来源确定前，缺 blob 只能报“资产不在本机”，不能猜路径。