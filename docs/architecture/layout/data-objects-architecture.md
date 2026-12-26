# 数据对象：架构与登记表字段

> 状态：现状描述（2026-12-26）· 依据一律为代码，不引用设计稿
> 相关：`data-objects-invariants.md`（面板口径铁律 A–H）、`add-source-registry.md`（加源与凭据设计）、`analysis-sources-spec.md`（旧通路）

## 0. 一句话

**登记在项目 SQLite（`.RSmeta/project.db`），挂载在进程内唯一的 DuckDB 分析实例；面板、编辑器加速、编辑器联邦、加源向导全部是同一批登记行的消费者，没有第二套参数。**

## 1. 两个存储平面

| 平面 | 载体 | 内容 | 真相归属 |
|---|---|---|---|
| **登记平面** | `{项目}/.RSmeta/project.db`（SQLite） | `analysis_attach_sources` / `analysis_credentials` / `analysis_mount_state` / `analysis_file_sources` / `analysis_primary` / `connections.analysis_alias` | 参数与意图 |
| **运行平面** | 进程内 DuckDB 实例 | `analytics`（项目分析库，`ATTACH … (READ_WRITE)`）/ `memory`（会话库）/ 每条登记行 `ATTACH` 出来的 catalog | 挂没挂、有什么表 |

- 「挂没挂」不是登记字段，是运行态事实（`duckdb_databases()`）；登记表只记**意图**（`enabled`）与**上次结果**（`analysis_mount_state`）。见 `analysis_sources.rs` 模块头。
- 全局 `<RDS_HOME>/data/system/global.db` 只装全局连接（`G_*`）与全局资产元数据，**不含分析库**（见 §8）。
- 资产本体：项目侧在 `analytics.rds_archive.arc_*`；全局侧可由 CAS parquet 快照承载，元数据在 SQLite `table_asset_snapshots`（`table_asset_versions` 记版本链）。**本体与元数据分开，不要把「资产库表信息」理解成 `rds_archive` 里的表；CAS 快照本身也不是文件层面板行，要作为文件型数据进入面板必须经文件源体系。**

## 2. 逐表字段

### 2.1 `analysis_attach_sources` — 源登记（迁移 047；053 补 `conn_id`）

一行 = 一条 `ATTACH` 原文。`crates/store/src/persistence/attach_sources.rs:88-113`

| 字段 | 类型 | 约束 | 语义 |
|---|---|---|---|
| `id` | TEXT | PK | 行 id，`src_<uuid32>` |
| `alias` | TEXT | NOT NULL，**唯一** | ATTACH 后的 catalog 名；面板节点名；受保留字限制 |
| `display_name` | TEXT | NOT NULL DEFAULT `''` | 显示名；空 → 界面回退显示 `alias`。来自连接时 = 连接名 |
| `data_type` | TEXT | NOT NULL | ∈ `["duckdb","sqlite","postgres","mysql","oracle"]`，决定括号里的 `TYPE` |
| `conn_kind` | TEXT | NOT NULL | ∈ `["conn","dbfile"]`：网络连接要凭据 / 库文件只认路径 |
| `conn_id` | TEXT | 索引 | 来自哪条连接（`P_*` / `G_*` 一视同仁）；`NULL` = 手写行 |
| `attach_before` | TEXT | NOT NULL DEFAULT `''` | `AS` 之前原文（`''` / DSN / URI / 路径），可含 `password=:pwd` |
| `attach_after` | TEXT | NOT NULL DEFAULT `'{}'` | `AS` 之后括号的 JSON 键值（`READ_ONLY` 等）；**不存 `TYPE` / `SECRET`** |
| `cred_id` | TEXT | 索引 | → `analysis_credentials.id`；空 = 连接串自带参数，不建 secret |
| `enabled` | INTEGER | NOT NULL DEFAULT 1 | 启动是否重放；`mount_connection` 遇未启用会顺手置真 |
| `created_at` / `updated_at` | TIMESTAMP | 默认当前 | |

- 索引：`alias`（唯一）、`cred_id`、`conn_kind`、`conn_id`。
- `list()` 对未知 `data_type` / `conn_kind` 的行**跳过并 warn**，不把读不懂的行塞进树。
- **加速档的落点就是这张表**：连接表里加速标识有值 ⇒ 必须有这一行（缺行时 `mount_connection` 直接报错，不临场造行）。

### 2.2 `analysis_credentials` — 凭据（迁移 048）

| 字段 | 类型 | 约束 | 语义 |
|---|---|---|---|
| `id` | TEXT | PK | `cred_<8位>` |
| `display_name` | TEXT | NOT NULL，**唯一** | 凭据名 |
| `secret_type` | TEXT | NOT NULL，索引 | DuckDB secret 类型 |
| `scope` | TEXT | 可空 | 云类必填（`s3://bucket/` 前缀）；数据库类可空 |
| `keys_enc` | TEXT | NOT NULL | 键值 JSON 密文（AES-256-GCM，与连接口令同一密钥档） |
| `note` | TEXT | NOT NULL DEFAULT `''` | 备注 |
| `created_at` / `updated_at` | TIMESTAMP | 默认当前 | |
| `last_used_at` | TIMESTAMP | 可空 | 最近使用 |

- 明文形状 `SecretKeys { v, type, fields, scope }`，`fields` 的键**不做白名单**；明文不出进程、不进 UI 快照。
- 运行时 secret 名 `rds_<id8>`，**不落库**；数据库凭据做引用计数，云凭据常驻（计数恒 0）。

### 2.3 `analysis_mount_state` — 挂载运行态（迁移 049）

| 字段 | 类型 | 语义 |
|---|---|---|
| `owner_kind` | TEXT NOT NULL | `attach` / `file`；与 `owner_id` 组成 PK |
| `owner_id` | TEXT NOT NULL | **登记行 id**（`src_*` / `fsrc_*`），不是 alias |
| `mounted` | INTEGER NOT NULL DEFAULT 0 | 当前是否挂着 |
| `mounted_at` / `last_attempt_at` | TIMESTAMP | 挂上时刻 / 最近尝试 |
| `last_error` / `last_error_at` | TEXT / TIMESTAMP | 最近失败原话（面板红态 tooltip） |
| `fingerprint` | TEXT | 挂载输入哈希；`is_current(fp)` 不一致即需重挂 |

### 2.4 `analysis_file_sources` — 文件源登记（045 / 046 补 `sql_text` / 050 补 `enabled`）

| 字段 | 类型 | 约束 | 语义 |
|---|---|---|---|
| `id` | TEXT | PK | `fsrc_<…>` |
| `display_name` | TEXT | NOT NULL，**唯一** | 面板显示名 |
| `schema_name` | TEXT | NOT NULL，**唯一** | 落库 schema（`src_<slug>`）；SQL 标识符 |
| `roots_json` | TEXT | NOT NULL | 目录/文件绝对路径数组，原样保存 |
| `options_json` | TEXT | NOT NULL DEFAULT `'{}'` | 扫描与编排选项；登记模块不解读 |
| `sql_text` | TEXT | NOT NULL DEFAULT `''` | 源定义 DDL 原文；挂载 = 执行这段；资产变化不自动覆盖 |
| `table_count` | INTEGER | NOT NULL DEFAULT 0 | 上次挂成几张，**只作展示** |
| `enabled` | INTEGER | NOT NULL DEFAULT 1 | 由迁移 050 唯一负责补列 |
| `created_at` / `updated_at` | TIMESTAMP | 默认当前 | |

- 内置 schema 保留字：`project`（项目文件资源）/ `global`（全局资产）；用户源一律 `src_*`。
- 文件源**不持有凭据**：云根能否读，取决于会话里有没有覆盖它的临时 secret。

### 2.5 `analysis_primary` — 主源（迁移 036，单行表）

`singleton`（PK，`CHECK (=1)`）/ `alias` / `updated_at`。未限定名的解析者；只有 attach 行能当主源。

### 2.6 `connections.analysis_alias` — 项目级连接的「已写入分析源」标识（迁移 051）

- 非空 = 这条**项目级**连接已写入本项目分析源，值 = 别名。
- 全局连接（`G_*`，记录在 `global.db`）**没有这一列**：它的「已写入本项目分析源」事实**就是登记行本身**（跨项目不共用别名，所以不往 global.db 写标识）。
- 读侧两处都读：登记行的 `conn_id` + `analysis_alias`，合成进程级快照 `ALIASES_BY_CONN`（执行侧工作线程拿不到项目根，只认快照 + 主源快照）。

### 2.7 已删表

`analysis_sources`（旧：`connection_id` + `path` + `mount_kind` + `secret_enc`）由迁移 052 删除；047 已把可判定的旧行回填到 `analysis_attach_sources`。

## 3. 字段 → 一条 `ATTACH`

唯一拼装点 `crates/engine/src/duckdb/federation/attachment.rs`（纯函数）。优先级：`AS 后选项 > AS 前连接串 > SECRET > 内置默认`。

| # | 规则 | 字段 |
|---|---|---|
| 1 | `TYPE`：`duckdb` 不带；`oracle` → `oracle_scanner`；其余原值 | `data_type` |
| 2 | `SECRET`：只有 `cred_id` 非空才写，名字是运行时 `rds_<id8>` | `cred_id` |
| 3 | `READ_ONLY`：没给就自动补；`oracle_scanner` 不补 | `attach_after` |
| 4 | `dbfile` → `attach_before` 必须是路径、**不能有凭据** | `conn_kind` + `attach_before` |
| 5 | `:pwd` 只允许在 `attach_before`，且必须有凭据给口令 | `attach_before` + `fields["password"]` |

`attach_after` 的 JSON 值渲染：字符串原样、布尔 → `TRUE/FALSE`、数字原文、`null` 忽略；键统一大写。

## 4. 挂载链

`crates/engine/src/duckdb/federation/attach_mount.rs`

| 入口 | 行为 |
|---|---|
| `mount_row(owner, label, &row, cred)` | **唯一实现**：`ensure_session` → `SecretRuntime::harden` → 有凭据 `acquire` → 先 `DETACH`（不存在不算错）→ `attachment::build` → `execute_batch` |
| `mount_connection(owner, label, conn_id)` | `find_by_conn` → **缺行报错不造行** → 未启用则置真 → 解凭据 → `mount_row` → 成败写 `mount_state` |
| `unmount_row(owner, alias, cred)` | `DETACH` + 归还 secret |

- `owner` = 会话归属（面板 `data_objects`、编辑器各通道）。**catalog 实例级共享，只有 `USE` / `search_path` 是会话级。**
- 参数只来自登记行 + 凭据；连接记录里的 host / 口令**不参与**——所以加源时 host/port 必须进 `attach_before`。
- secret 全实例共享：`acquire` 计数、`release` 归零 `DROP`；`harden` 禁持久 secret。

## 5. 面板四段

| 段 | 数据源 | 现状 |
|---|---|---|
| 源 | `session::bases()`（只有 `analytics` 底座，常驻不可卸）+ `analysis_attach_sources` 每行一个 `reg:<alias>` | 挂载根状态色：成功绿 / 失败红 / 未挂载中性灰；`mounted` 取 `attached_aliases`（实例事实），失败原话取 `mount_state`；已挂载根展开 = schema → 表/视图 → 列，全取自快照，空 schema 显示空态；未挂载 / 未连接的外部源根不显示展开箭头，挂载动作与失败原因走行尾、右键、副标题和 tooltip |
| 表 | 只有 `memory.rds_tmp`：记录驱动（`result:` / `load:` 两条来自 `analysis_table_sources`） | 分析库的表**不**进这一段；行内不挂身份 pill，身份由 `result:` / `load:` key、图标、注释和统计承载；已加载为绿色，未加载为中性灰，`last_error` 为红色 |
| 文件 | 内置 `project` / `global` + `analysis_file_sources` 各行（`filesrc:<schema>`） | 已挂载行 = schema（`memory.<schema>`），下一层直接是表/视图（**不垫 schema 层**）、再下一层列；未挂载文件源不展开，文件源根使用同一状态色；**只出文件源**，文件型资产 / `cas:<sha>` 快照不进面板（2026-12-23） |
| 云 | 一条「后期支持」占位 | 无表 |

### 5.1 只有两条过滤（已实现）

1. **源层不显示内存库**：源行来自 `bases()` + 登记行，`memory` 从来不是 base，也不按 `duckdb_databases()` 生成行。
2. **表层只显示内存库的 `rds_tmp`**：`Group::Table` 的名单来自 **`analysis_table_sources` 记录**（一条登记一行，"用户在不在"由库里 `memory.rds_tmp` 有没有这个名字判三态）；`tmp_m_` / `tmp_i_` / `tmp_p_` 不进面板，匿名查询产物也不进（查询产物不落表）。

### 5.1b 表怎么进去：「进入分析引擎」窗口（2026-12-23）

表段每一行都对应一次用户确认，没有"自动进段"的路径：

- 入口：**结果网格或结果 tab 右键** / **源表行右键** → 窗口「进入分析引擎」；
- 窗口只有 **表名 + 注释** 两个字段，两个去处：**临时表**（`memory.rds_tmp`，撞名直接覆盖）/
  **持久表**（项目分析库 `analytics.main`，撞名不覆盖、报错让改名）；
- **一律无前缀**：`res_` / `tmp_q_` / `tmp_l_` 这类机器名不再出现在用户可命名的表上；
- 落临时档时同步写 `analysis_table_sources`（`kind = result | load`，`sql_text` 存配方），
  删记录 = `DROP TABLE`；改名联动 `ALTER TABLE … RENAME TO`；
- **配方带依赖清单**（`requires_json`，2026-12-23 `bbc3d1ca` → `242ee0f7`）：落表时从原句里文本级提取
  三种依赖——「用到的已挂 catalog」「用到的**文件源 schema**（`src_<slug>`）」与「用到的别的**表源**」
  （后两种的词汇表只认登记表里的行，不按库里有什么；内置 `project` / `global` 由启动重放兜着，不记）；
  `reload_table_source` 重跑前先把缺的 catalog 按登记行 `mount_connection` 挂回去（`36de8974`）、
  缺的文件源按登记行 `sql_text` 重装（幂等 DDL），挂不上 / 没登记 / 没 DDL 的进失败原话；
  缺的临时表不递归重载，只点名；改名 / 删除 / 改别名只做反查通知（`catalog_dependents` /
  `file_source_dependents` / `temp_dependents`），不阻断、不改别人的配方；
- 持久档不进表段（它在 `analytics` 节点下），要变资产走面板「归档为表资产」或草稿箱。

### 5.1c 新增与编辑入口（2026-12-26）

- 数据对象面板顶部工具栏的大「加源」是唯一完整向导入口（`open_add_source`）。
- 源段 / 文件段标题的 `+` 分别直接打开新增态单源表单：`open_source_form(None)` 与
  `open_file_form_detached(None)`。
- 源登记行右键「编辑登记…」按 alias 反查 `analysis_attach_sources.id`，再打开 `Some(id)` 的源表单；
  用户文件源行右键「编辑文件源…」按 schema 反查 `analysis_file_sources.id`，再打开文件表单。
- 内置 `project` / `global` 的根路径和 schema 由产品内置逻辑管理，当前只开放显示名重命名，不伪装成普通用户文件源编辑表单。

### 5.2 `analytics` 展开：schema → 表/视图 → 列（2026-12-22 起；2026-12-23 加分组与列）

- 形态是**三层**：`analytics` → schema 容器 → 「表 / 视图」两组 → 表（→ 列）。
- schema 集合以 DuckDB 实例快照 `duckdb_schemas()` 为基础，并合并 `ProjectDatabaseManager::list_analysis_objects`
  读回的 `(schema, table)`；因此刚创建但还没有表的 `main` 也保留节点和 `0 张表` 统计。项目库清单读取失败时，
  `analytics` 根保留展开槽并显示错误，不把失败伪装成空库。
  - 排除 `information_schema` / `pg_catalog` / `pg_temp*` 与框架内部 schema `rds_internal`；旧 SQLite 存储后端不支持 schema 迁移，其留在 `main` 的 `schema_version`、`query_results`、`analytics`、`insight_*` 按保留表名兜底过滤。
  - `main`（用户持久表 / 结果集落库 / 自建）、`rds_archive`（表型资产本体）、`mock` / `mock_<场景名>` 都按各自 schema 出段。
  - `rds_internal` 只承载迁移账本、查询缓存、旧分析记录和洞察正文；SQL 仍可显式查询，但不进数据对象面板、来源选择器和裸表计数。
  - `list_analysis_tables`（只剩裸表名、限 `main` + `rds_archive`）保留为**过滤视图**，供概览计数 / 来源选择器这些不关心 schema 的调用方。
- 身份合并规则不变：同一张表只出一行，资产命中用 `asset:<resource_id>`，其余 `project:`；资产行的 schema 取清单里的真实值，找不到（没开项目 / 表已消失）才退回 `rds_archive` 并在项目开着时按未挂载处理。
  - 2026-12-26 起行内身份 pill 全部删除：不再显示「未登记」「资产」等小标，也不写「项目分析库 · 未登记」占位副标题；`asset:` / `project:` key、图标、名字、注释和右侧统计足以承载身份，细节进属性窗。
  - `persistent:` 前缀档已退役：落表由用户命名，不能再靠 `res_` 前缀反推来源。
- 组是 `database::model::NavFolder::{Tables, Views}`（与导航栏同一枚举）：空组不出行、组默认展开、组 key = `{父 key}|/tables` / `|/views`，叶子 key 不变。

### 5.2b 展开只读一份 DuckDB 快照（2026-12-23，`59fee38d`）

- `collect()` 里 `schema_names_by_database()` 与 `objects_by_schema()` 一次读全所有 database（含远端 ATTACH）的
  `duckdb_schemas()`、`duckdb_tables()/duckdb_views()/duckdb_columns()`，装配只在这个内存快照里做，**没有懒加载、没有按源分派的列举任务、
  没有回执回填，也不要求数据库导航栏先建立活连接**；
- 所以 `Node.loaded` 只表示「这个对象在快照里在不在」，展开任何一行都不触发查询——早先的 `source_kids_jobs`
  与面板 `request_source_children` / `apply_kids` 已整层删除；
- 代价说明：远端源的目录由这次 `collect` 一次取完（一次 ATTACH 库的元数据往返），点开与否不再产生额外往返；
  缓存 / 指纹（何时重取）留作后续单独一刀。

### 5.2c 行内三栏口径（2026-12-23，`29bb472f`）

一行三格：**名字（左锚）· 注释/显示名（紧随名字）· 统计或类型（最右）**。

| 行 | 中间格 | 最右格 |
|---|---|---|
| catalog / 登记行 | 显示名（人话名，注释型副文本） | `N 个 schema` |
| schema 行 | 对象注释（DuckDB `COMMENT ON SCHEMA` 目前不支持，实际多为空） | `N 张表`（有视图再带 `· M 个视图`） |
| 表行 | `duckdb_tables().comment` | `N 行 · M 列`（行数取 `estimated_size`，缺就只报列） |
| 视图行 | `duckdb_views().comment`（**视图同样显示注释**） | `M 列` |
| 列行 | `duckdb_columns().comment` | 数据类型 |
| 文件源行（= schema） | 源显示名 | 其下表 / 视图清点 |

- 未挂载、未加载或运行时行数取不到时，对应统计留空，不伪造行数；但 schema 名单来自 `duckdb_schemas()`，
  空 schema 的 `0 张表` 是真实清点结果，需要显示。
- 宽度预算复用导航栏常量：`ui::NAV_NAME_MIN_W` / `NAV_NAME_MAX_W` / `NAV_COMMENT_SUBLINE_W`——名称是主语，
  注释可收缩先让位，统计靠弹性空档顶到行右缘；注释斜体弱色，与导航行同形。

### 5.2d 属性窗（右键「属性…」）字段

名称 / 身份键 / 所在段 / 挂载状态 / SQL 引用名 / 注释 / 估算行数 / 列数 / 定义（视图或表 SQL）/
行内说明（资产版本、物化表语义）/ 本体文件（`fileview:` 行）/ 列结构（只对 `project:` / `asset:` 行读项目库；
`result:` / `load:` 的临时表活在**当前会话** `memory.rds_tmp`，项目库连接看不到，列在面板字段层看）。
这些值来自装配时挂到节点上的 `ObjectFacts`（注释 / `estimated_size` / `column_count` / 定义 SQL），
窗口渲染期不查库。

### 5.3 主源与临时表（原型要求）

- 原型里表层看不到 schema，未限定名必须能命中 `rds_tmp`，因此**主源 = 项目库 main + `memory.rds_tmp`**，当前 `use_catalog` 拼的就是 `SET search_path='<alias>.main,memory.rds_tmp'`。
- 现状只包含 `memory.rds_tmp`，**不含** `memory.main`，也不含文件源 schema（`project` / `global` / `src_*` 必须限定名访问）。

## 6. 一个实例，多个会话

| 概念 | 含义 | 代码 |
|---|---|---|
| 实例 | 进程内一条根连接；根连接本身就是项目库文件（刀 4 后不再 ATTACH 自身） | `shared::duckdb_root` |
| 会话 | `ensure_session(owner, tag)`，按 owner 复用 | `engine::duckdb::instance` |
| 底座 | `set_bases([BaseMount{alias:"analytics", path}])`；无项目 → 空清单，`analytics` 不挂 | `workbench::services::analysis_bases::sync` |
| 加速 | `mount_connection` → `use_catalog(alias)`，默认 catalog = 该源，`search_path` = 它的 main + 共享临时区 | `app::editor_ports::analysis::open_accelerated` |
| 联邦 | 现状只取主源：`primary_alias_cached()` → `use_catalog(alias)`，其余源必须写全限定名 | `open_federated` |

### 6.1 联邦：两种实现的优劣

| 维度 | 现状：只切主源 | 方案：`search_path` 列所有已挂 catalog |
|---|---|---|
| 未限定名 | 只命中主源 | 按顺序命中，跨源可用，SQL 可移植 |
| 写入落点 | 明确（主源） | **落 search_path 第一项**——若第一项是只读源，DDL 直接失败 |
| 重名 | 不存在歧义 | 两个源同表名 → 静默取第一个，难察觉 |
| 挂载变化 | 与主源同步 | 每次挂/卸都要重建 `search_path`；未挂载别名写进去会让 `SET` 直接报错（2.0.1 实测） |
| 稳定性 | 高 | 需要固定排序（按 alias）并写进会话指纹 |
| 换源 | 要重跑 `USE` / `SET` | 天然多源，但"谁是第一"仍要定义 |

实现建议（若要落地）：`search_path = analytics.main, memory.rds_tmp, <主源>.main, <其余已挂源按 alias 排序>.main`——写默认落项目库、临时表可见、主源次之、其余兜底；候选集取「`duckdb_databases()` 真挂着 ∩ `enabled`」，避免 `SET` 报错；UI 上可显示当前解析顺序，重名时用户能看出取的是哪一份。

### 6.2 三档的执行通道口径（2026-12-22 落定）

| 档 | 控制源 | 落点 | 工具栏右簇 |
|---|---|---|---|
| 源库 | **文档绑定**（连接 / 库 / schema） | 语句直发该连接，跑在源数据库引擎上；DDL/DML 写回源库 | `[ⓘ 源库 ▾] 连接名  public@业务库` |
| 加速 | **文档绑定**（连接 id → `analysis_attach_sources` 登记行 → `mount_row` → `use_catalog`） | 分析引擎实例的会话，默认 catalog = 该源；提示用户优先查本库对象（文件源 / 结果集 / 其它源可能需要限定名或解析失败），但**不按 SQL 类型前置拦截** | `[ⓘ 加速 ▾] 连接名  public@业务库` |
| 联邦 | **只受数据对象面板控制**（主源 + 登记表）；文档绑定顶多是进档默认值 | 分析引擎实例会话 + `use_catalog(主源)`；其余源写全限定 `catalog.schema.table` | `[ⓘ 联邦 ▾] 分析引擎  <主源> + 内存` |

- `ⓘ` 常驻在通道格内（文字左侧、▾ 之前，同一热区），悬停给该档的坑；**不弹窗提醒**（切换是高频动作）。
- 三档文案来源：`editor/ui/src/chrome/toolbar_right.rs` 的 `SOURCE_HINT` / `ACCEL_HINT` / `FEDERATED_HINT`；联邦两格由 `RightCluster::with_federated(primary_alias)` 投影（连接格 / schema 格在这档没有文档绑定可言，故不摆下拉）。
- 面板表组 / 文件组的位置提示是段标题后的短文本 `memory.rds_tmp`、`memory.src_*`；完整限定名说明挂在 tooltip，不再使用右侧 `ⓘ` 按钮。
- **取数与落表（K10d，2026-12-23）**：三档同一条取数口径——套 `LIMIT/OFFSET` 窗口重跑（`window_sql`），首屏 500 行、`has_more` 由"多取一行探测"得出。**查询产物一律不落表**：加速 / 联邦跑完只回普通结果集，`rds_tmp` 里的表只在用户主动落表（表层确认名字）时才建。分析档额外守一条：原句没有顶层 `ORDER BY` 时先补 `ORDER BY ALL` 再套窗口，续取跨页不重不漏（源库档做不到，两档提示文案分开）。
- **SQL 类型与失败回执（2026-12-26）**：分析 / 联邦通道不再由应用层按 `SELECT/INSERT/CREATE/DDL` 类型前置拒绝；语句原样发给 DuckDB，外部 catalog 自身的只读 ATTACH / L2 写保护仍由引擎保留。零列写语句不构造空网格，转为消息回执并保留影响行数。主查询失败不新增结果集槽、不抢结果 tab、不覆盖上一次成功网格，错误进入消息卡；续取失败仍保留已取片段，已提交网格变更的 stale 保护不变。

## 7. 全局 `analytics.duckdb` 退役口径

**已退役的**：全局 DuckDB 底座（`rds_global`）不再 `ATTACH`、不再作为资产存储；全局表资产改 CAS parquet；`sync()` 只发布项目底座；实例保留名单里仍留着 `rds_global` 仅作防回归。

**2026-12-22：旧路径残留清零（§7.1 原三处已全部处理）**

| 原残留 | 处理 | 现状 |
|---|---|---|
| `store::persistence::global_paths::get_global_duckdb_path` / `GLOBAL_DUCKDB_NAME` | 删除（含 `store/persistence/mod.rs`、`engine/migration/mod.rs` 两处 re-export） | 全仓不再有该路径函数 |
| `connection_dialog::workspace_loader::global_analysis_db_path` | 删除 | 不再算 `<RDS_HOME>/data/system/analytics.duckdb` |
| `connection_dialog::secret_integration::analysis_db_path`（旧） | 重构为 `SecretScope { Project(根), System }` + `secret_scope_for(conn_id, project_path) -> Option<SecretScope>` + `resolve_target(scope) -> Option<PathBuf>` | 不再借"归属库路径"暗示作用域；项目作用域 = `{项目}/.RSmeta/secrets/engine`（引擎 `secret_directory` 的同一处），系统作用域 = `get_secrets_dir()` |
| `workbench::panels::editor::ensure_analysis_tree` | 改为 `ensure_analysis_tables(项目根)`：读**项目**分析库表清单（`ProjectDatabaseManager::list_analysis_tables`，走运行实例会话，不开第二条连接） | 连接详情卡 / Quick Open 表分组有真实内容；缓存键从连接 id 改为项目根 |

`workbench::services::db_navigator`（表→列探针）**保留但已无生产消费者**：它按参数路径工作、不绑死全局库，同时是驱动能力 `tree` 的验收凭据（`driver/src/capability.rs` 的 `Acceptance::verified("db_navigator")`），删掉会让该能力悬空。

## 8. 已知缺口（按优先级）

1. **清单的 schema 维度已补**（2026-12-22，`ede2c6a0`）：`list_analysis_objects` 回 `(schema, table)` 并驱动面板分层；`list_analysis_tables` 保留为"只回裸表名、限 `main` + `rds_archive`"的过滤视图，给不关心 schema 的调用方（概览计数 / 来源选择器）。
   **元数据直读已落地**（2026-12-23，`a0ca99de`）：源段表的对象/列信息改为 `engine::duckdb::catalog::objects_by_schema()` 直读
   `duckdb_tables()` ∪ `duckdb_views()` + `duckdb_columns()`（全 `WHERE internal = false`），
   面板不再自己投影 comment / 列 / 估算行数；`duckdb_schemas()` 的 `tags` 在 1.2.0 恒空、`*_oid` 重载即变，两者都不取。
2. **联邦只切主源**（§6.1）。
3. **`search_path` 缺 `memory.main`**：文件源 schema 只能限定名访问，与"内存是主源一部分"的口径仍有差距。

## 9. 迁移索引（项目库 `project_meta`）

| 迁移 | 内容 |
|---|---|
| 036 | `analysis_primary` |
| 045 / 046 / 050 | `analysis_file_sources`（建表 / `sql_text` / `enabled`） |
| 047 / 053 | `analysis_attach_sources`（建表 / `conn_id`） |
| 048 | `analysis_credentials` |
| 049 | `analysis_mount_state` |
| 051 | `connections.analysis_alias` |
| 052 | 删 `analysis_sources` |
| 054 | `insight_snapshot_sampling`（洞察取样快照） |
| 055 / 056 | Mock 工作集（建表 / 注释） |
| 057 | `analysis_table_sources`（表层临时表的配方：表名 / 注释 / 类型 / 原句 SQL / 依赖 / 上次错误） |

