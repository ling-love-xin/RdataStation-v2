# 导航连接右键菜单补齐 + DuckDB 多库（一文件一库）方案

> 来源：用户提供的 DBeaver 连接节点右键菜单截图（8 项）+ DuckDB 导航逻辑提问。
> 原则：只对齐**功能与交互**，视觉走自研皮肤（`mem://preference/p1_AQGhDqt50lQ`）。
> 本稿原为方案与拆刀；2026-12-08 按用户裁剪的范围（只做 SQL 编辑器子菜单 + catalog 映射）执行，D-1 已落码并通过门禁，方案段已回写为实测结论。

---

## 0. 结论先行

**范围（用户 2026-12-08 拍板）**：只做两件事——① 连接行右键菜单**仅对齐「SQL 编辑器 ▸」**；② 导航树 **catalog 映射对齐 DBeaver**（一个 `.duckdb` 文件 = 一个 catalog，`ATTACH` 进来的库是同级 catalog）。截图其余 7 项、「创建 ▸ / 自定义视图 ▸ / 从这里浏览」、连接态三项拆分、F4 默认项加粗、ATTACH 白名单放行与「附加数据库」配置 UI **本批不做**。

**A 部分（截图菜单）**：只保留第 1 项「SQL 编辑器 ▸」，其余按上句裁剪。

**B 部分（DuckDB catalog 映射）**：DBeaver 的导航树是**一套统一装配**（`DBNDatabaseNode` + `GenericDataSource/GenericCatalog/GenericSchema`），DuckDB 不写自己的树逻辑——它以「不声明 `omit-catalog` 参数」的方式让 catalog 层保留，catalog 名直接来自 JDBC `getCatalogs()`（= DuckDB database 名）。我方导航层**同样统一**（`load_children` 在连接节点一律 `load_catalogs()`，名字包成 `NavPath::Catalog`，再由 `has_schema_level()` 决定 schema 层），因此改动只落在**驱动内省**：让 `list_catalogs` 说出真实库名，并把 catalog 条件透到每一条元数据查询。导航层与 `metadata_service` 零改动。

---

## 1. A 部分：截图 8 项逐项定案

> 2026-12-08 用户裁剪：**只做第 1 项**。下表其余「处置」列保留为档案，不代表本批范围。

> 2026-12-08 用户裁剪：**只做第 1 项**。下表其余「处置」列保留为档案，不代表本批范围。

| # | 截图项 | DBeaver 真实实现（证据） | 我方现状（证据） | 处置 |
| --- | --- | --- | --- | --- |
| 1 | **SQL 编辑器 ▸**（SQL 编辑器 F3 / 最近编辑的 SQL 脚本 Ctrl+Enter / 新建 SQL 编辑器 Ctrl+] / 打开 SQL 控制台 Ctrl+Alt+Enter） | `org.jkiss.dbeaver.core.connection.sqleditor` 子菜单，4 条命令，全部门控 `reference:org.jkiss.dbeaver.sql.canOpenEditor`（`ui.editors.sql/plugin.xml` :1226 附近的 menuContribution） | 连接行只有一条「在 SQL 编辑器中打开」，语义 = 新建空白查询（`QueryRequest{sql:"",run:false}`；`workbench_shell/src/model.rs`） | **补**：拆成子菜单 3 项（新建空白查询 / 打开最近编辑 / 打开 SQL 控制台）。F3「SQL 编辑器」不做——对象级入口已有 `OpenSql`，重复 |
| 2 | **新建 连接**（Alt+Insert） | `org.jkiss.dbeaver.core.new.connection` | **已有**：面板头 `＋`（`nav_view/chrome.rs:309-318`）与空态按钮（:2067-2069），均调 `host.new_connection` | 菜单内**补一条**（同一动作，零新逻辑），快捷键待定（见决策 D2） |
| 3 | **创建 ▸** | `dbeaver-menu-create`，`canCreateMulti` 门控，动态项由驱动的 `DBXTreeFolder` 元数据现场生成（`NavigatorHandlerObjectCreateNew.java` :243-305、:345+） | **完全没有**（L3 方言 SPI 只有 rename / drop / truncate / row_estimate / table_size） | **不做**（本批）。要做得先有 `create_*` DDL SPI + 类型表单，属独立立项 |
| 4 | **编辑 连接**（F4，加粗 = 菜单默认项） | `org.jkiss.dbeaver.core.object.open`，`menu.setDefaultItem` 设默认项（`NavigatorUtils.java` :244-265） | **已有**「编辑连接…」→ `host.edit_connection`（`rows.rs:1936-1945`），无键位、不设默认项 | **补**：绑 F4 + 菜单默认项加粗（加粗需先确认 `PopupMenuItem` 是否支持强调样式，见 §4 待查项） |
| 5 | **自定义视图 ▸** | `org.jkiss.dbeaver.core.view.toggle` = `NavigatorHandlerToggleView`，枚举 **Eclipse 视图注册表全部视图**做显隐切换 + checked 态（`NavigatorHandlerToggleView.java` :84-95） | 无对应物 | **不做进右键**。它与导航树无关，是「面板显隐」，属我们「视图」菜单的活 |
| 6 | **从这里浏览** | `org.jkiss.dbeaver.core.navigator.open.browser` | 无 Browser 视图；`查看洞察` 覆盖了"从该对象看进去"的部分意图 | **不做**（无承载体） |
| 7 | **连接 / 断开重连 / 断开连接**（三项分离，后两项在已连接时可点、未连接置灰） | `core.connect` / `core.invalidate`（Invalidate-Reconnect）/ `core.disconnect`，均 `instanceof DBNDataSource` 门控 | **二态合一**：「连接 / 断开」一条（`rows.rs:1904-1915` → `toggle_connection`） | **补**：拆三项。`reconnect` 能力已有（`ConnectionManager::reconnect_connection`），只是没接菜单 |
| 8 | 截图顶部被裁部分 | —— | —— | 不在本稿范围。若需要，请补一张完整截图 |

### 补齐后的连接行菜单（目标形态）

```
SQL 编辑器 ▸            新建空白查询 / 打开最近编辑的脚本 / 打开 SQL 控制台
新建连接
创建 ▸                  （不做）
编辑连接…  F4
自定义视图 ▸            （不做 —— 归视图菜单）
从这里浏览              （不做）
──────────────────
连接
断开/重新连接
断开连接
──────────────────
测试连接 / 编辑连接… / 打标签… / 数据库可见性… / 对象名过滤器…   ← 我方自有，保留
──────────────────
查看属性 / 移动到分组… / 设为主组▸ / 复制连接（模板）… / 删除连接… / 复制名称 / 刷新元数据
──────────────────
在 SQL 编辑器中打开 / 查看洞察                                  ← 我方自有，保留
```
> 注意：新增「编辑连接…」与已有项重名 → 保留上方那条（F4 带键位），下方连接管理段那条改名为「连接设置…」避免重复。

---

## 2. B 部分：DuckDB「一文件一库 + 多库挂载」

### 2.1 DBeaver 的模型（实测源码）

| 事实 | 证据 |
| --- | --- |
| DuckDB 走**泛型 JDBC** 模型，连接串 `jdbc:duckdb:{file}`，embedded | `ext.duckdb/plugin.xml` :24-43 |
| 元模型 `DuckMetaModel extends GenericMetaModel`，`createCatalogImpl` → `DuckDBGenericCatalog` | `DuckMetaModel.java` :46, :174-177 |
| **catalog = DuckDB database**：所有元数据查询都按 `database_name = <catalog 名>` 过滤，而不是 `current_database()` | `DuckMetaModel.java` :98（DDL）、:134（序列） |
| 连接页**没有** ATTACH 相关 UI（只有 `$$` 引号显示偏好） | `DuckDBConnectionPageAdvanced.java` 全文 |
| 多库靠通用 **Initialization / Bootstrap SQL**（`DBPConnectionBootstrap.initQueries`，`List<String>`，失败策略 `ignoreErrors`） | 我方 `engine/services/session_init.rs` 头部注释已对齐此实现 |

**结论**：DBeaver 并不"专门支持 ATTACH"，它靠两件事自然成立——① 树上有 catalog 层，catalog 直接映射 DuckDB database；② 建连时跑一段初始化 SQL。用户在初始化 SQL 里 `ATTACH` 后，挂载的库在同一连接里成为新的 catalog，树里就多出同级节点。

### 2.2 我方模型（实测源码）：真正要改的只有驱动内省

**导航层本来就和 DBeaver 一样是统一的**，不存在"DuckDB 专用树"：

| 环节 | 现状（实测） | 结论 |
| --- | --- | --- |
| 树装配 | `navigator_service::load_children` 在 `NavPath::Connection` **一律** `load_catalogs()`，每个名字包成 `NavPath::Catalog`；空名单回落 `FALLBACK_CONTAINER = "main"`；`NavPath::Catalog` 再按 `metadata.has_schema_level()` 决定 `load_schemas` 还是直接 `load_folders`（`crates/database/src/navigator_service.rs` :201-239、:88） | 与 DBeaver「通用引擎 + 声明位」同构，**无需改动** |
| 连接语义 | 一个连接 = 一个 `.duckdb` 文件；`has_schema_level = true`；`catalog_is_connection_scoped` 仅 PG 为 true（`nav/family_profile.rs` :444-459、`driver/src/traits.rs` :136） | DuckDB 的 attached 库共用同一连接，走默认 false 正好正确 |
| **catalog 列表（已修）** | 改动前 `list_catalogs()` 硬编码 `vec!["main"]` → 挂载库在树里**永远不出现** | 改为 `SELECT database_name FROM duckdb_databases() WHERE NOT internal`；`get_catalogs` 委托它 |
| **元数据串库（已修）** | 改动前 `get_schemas` 无 catalog 条件、靠 `DISTINCT` 压同名 `main`；`get_tables` / `get_table_detail` 只有 schema 条件 → attached 库的对象混进本库 | 六条内省全部补 catalog 条件：`get_schemas`(`catalog_name`)、`get_tables`/`get_table_detail`(`table_catalog`)、`list_sequences`/`list_indexes`/`list_constraints`/`get_table_ddl`(`database_name`)；空串 catalog 一律 `COALESCE(NULLIF(?, ''), current_database())` 落回当前库 |
| 行估计 | `row_estimate_sql(schema)` 写死 `database_name = current_database()` | 新增方言位 `row_estimate_sql_in(catalog, schema)`（默认委托旧方法，PG/MySQL 零影响），DuckDB 覆盖；worker 传 catalog |
| Bootstrap 白名单 | `check_allowed` 只放行 `SET / USE / RESET / ALTER SESSION / PRAGMA`，单测把 `"ATTACH 'x.db'"` 列为必须拒绝（`engine/services/session_init.rs` :137-169、:282-295） | **本批不动**（用户已排除 B3）；ATTACH 仍由用户手动 SQL 完成，树刷新后新库即成为同级 catalog |

> 关键更正：此前本稿把"导航开 catalog 层"列为必做项（B2），实际取证证明 catalog 层**本来就通用**——`load_catalogs` 不带任何族判断。这样改完之后，单库形态只是把节点名从 `main` 变成文件主干名（如 `probe_main`），不再出现 `main → main` 的同名两层；多库则并列出现 `probe_main` 与 `att1`。

### 2.3 候选方案与最终定案

**方案 A（最小放行）**：只把 `ATTACH` 加进 duckdb 家族的 bootstrap 白名单。
- 后果：挂载成功但树里看不见、且触发串库。**已否决**。

**方案 B（原推荐，分三段）→ 实际执行 B1 + B2 的"驱动版"**

1. **B1 修正确性（已落地）**
   - 六条内省补 catalog 维度：`get_schemas` / `get_tables` / `get_table_detail` / `list_sequences` / `list_indexes` / `list_constraints` / `get_table_ddl`；`DUCK_TABLE_DETAIL_SQL` 改三参并给三处 `duckdb_constraints()` 关联补 `database_name`。
   - `list_catalogs` 改 `duckdb_databases() WHERE NOT internal`；`get_catalogs` 委托。
   - 行估计新增方言位 `row_estimate_sql_in` + DuckDB 覆盖 + worker 接线。
   - 验收用例：`attached_databases_are_sibling_catalogs`（`crates/driver/src/native/duckdb.rs` 测试模块）——两库同名 `s1.t`，列 / 索引 / 约束 / DDL 全部按 catalog 命中，catalog 名单 = `["att1","primary_db"]` 且不含 internal 库。
2. **B2 导航开 catalog 层 → 取消（取证后证明无需改）**
   - 导航层 `load_catalogs` 不带族判断，catalog 节点已通用；DuckDB 之前只是"驱动的 catalog 名单只有一个 main"。
   - **单库不折叠**：与 DBeaver 默认一致（DuckDB 驱动未声明 `omit-single-catalog`，`GenericDataSource` :586 只在声明为 true 且 totalCatalogs==1 时才跳过 catalog 层）。折叠若将来要做，加族档案位，不在树里写 `if driver == duckdb`。
3. **B3 放行 ATTACH + 结构化配置 → 本批不做**（用户已排除）。ATTACH 继续由用户手写 SQL；树刷新后新库成为同级 catalog。

**方案 C（只修正确性）**：等价于本轮实际范围（B1 + B2 归零），已采纳。

---

## 3. 实施拆刀（建议顺序，每刀独立可验收）

| 刀 | 内容 | 状态 / 验收 |
| --- | --- | --- |
| N-1 | 连接行菜单：拆「连接 / 断开重连 / 断开连接」 | **本批不做**（用户裁剪） |
| N-2 | 连接行菜单：`SQL 编辑器 ▸` 子菜单 | **已完成**：`rows.rs:1904-1945`，菜单首项即子菜单，落 2 条真实动作——「新建 SQL 编辑器」（`open_query` 空查询 + 绑定连接）与「最近编辑的 SQL 脚本」（`RightPanel::History`）；末尾原「在 SQL 编辑器中打开」单项同步删除（同一处理器，避免重复入口）；i18n 三键已进 `zh.json` / `en.json`。DBeaver 的「打开 SQL 控制台」由 N-5 补齐（第三项） |
| N-3 | 「新建连接」「编辑连接…」F4 + 默认项强调 | **本批不做** |
| N-4 | 连接菜单迁进 L4 注册表 | **本批不做**（菜单仍在 `rows.rs` 手写 builder） |
| D-1 | 驱动 catalog 维度修正（B1） | **已完成**：`cargo check -p rds-driver -p rds-database` 通过；`cargo test -p rds-driver --lib duckdb` 19/19 通过（含新增 attach 用例） |
| D-2 | 导航 catalog 层（B2） | **取消**：取证证明 catalog 层本就通用，改动已全部落在驱动内省 |
| D-3 | ATTACH 放行 + 附加数据库配置（B3） | **本批不做** |
| N-5 | 连接行菜单：`SQL 编辑器 ▸ → 打开 SQL 控制台` | **已完成**（2026-12-08）：`DocumentFace` 新增 `transient` 位 + `EditorGateway::open_console`（app 侧用旁表 `transient: HashSet<DocumentId>` 记档，`save_as` 成功即退役、`close_inner` 清键）。语义四条全落：① `Ctrl+S` 只能另存为（控制台本来就无落点 → `SaveError::NoPath` → `save_active` / `save_then_close` 走 `offer_save_as`）；② 关闭即丢弃（`close_editor_document` 在事务闸门之后对 `transient` 直接 `discard_document`，不弹三态）；③ 不进会话库（`save_sessions` 的 `worth_saving()` 本就拒 `path.is_none()`，无需改）；④ 项目切换不收成草稿（`project_host::drafts_from` 过滤 `transient`；`close_untitled_editor_documents` 反向豁免，不把用户敲着的控制台 SQL 顺手抹掉）。隧道口 `NavHost::open_console` → `Shared::request_console/take_console_request` → 宿主 `render` → `open_console_document` |

> N-2 的能力现实：我方「新建 SQL 编辑器」与「打开 SQL 编辑器」是同一个动作（`QueryRequest{sql:"",run:false}`），不能像 DBeaver 拆成两条；「最近编辑的 SQL 脚本」没有按连接分组的脚本历史，只有全局**执行历史**（`HistoryPort`，过滤维度无连接），所以落到「打开历史面板」。「SQL 控制台」在 N-5 之前全仓无概念，现已按「用完即弃的临时文档」补齐（见 §3 N-5）。

**D6｜控制台语义**（用户 2026-12-08 定义）：打开一份**不可以保存**的文件（`Ctrl+S` 只能另存为），关闭文件即删除。据此取舍三点：① 不新增编辑器预设，用文档面上的 `transient` 位表达"寿命"而不是"形态"；② 关闭不问三态（问了也等于给缓存弹保存框），但**事务闸门照过**——连接上未提交事务是引擎事实；③ 项目切换不关它（避免抹掉用户正敲的 SQL），同时不把它收进项目根草稿。

---

## 4. 决策记录（已拍板）

**D1｜A 部分范围**：用户 2026-12-08 拍板「右键菜单**只需要对齐 SQL 编辑器**」→ 只做 N-2；「新建连接 / 创建 ▸ / 编辑连接 F4 / 自定义视图 ▸ / 从这里浏览 / 连接态三项拆分」全部不做。

**D2｜快捷键**：随之不做（菜单目前不渲染快捷键提示；`registry.shortcut` 只有 `ShowProperties` 带值）。N-2 不带键位。

**D3｜DuckDB 多库**：用户 2026-12-08 拍板「对齐 DBeaver 的 catalog 映射逻辑」→ 执行 D-1；D-2 经取证取消（导航层无需改）；D-3 不做。

**D4｜单库 catalog 命名**：用户 2026-12-08 接受「一个 `.duckdb` 文件在树上就是一个 catalog 节点，名字取文件主干（如 `probe_main`）」的多一层观感，**不做**单库折叠 / 改名。

**D5｜`system` / `temp` 是否显示**（2026-12-08 修正上一版的"仍然开放"表述）：开关本来就存在——连接属性页「显示系统对象」→ `advanced_options.navigator.show_system_objects`，消费点 `navigator_service` 的 `nav_keep_object`（`load_catalogs` `:417` / `load_schemas` `:475`）。但对 DuckDB 的 `system` / `temp` 这开关**当前无效**，两个原因叠加：`nav_is_system_catalog`（`:88-93`）的名单里没有这两个名字；驱动 `list_catalogs` 已 `WHERE NOT internal` 提前滤掉，导航层根本收不到这两行。要让开关真正管到它们，需驱动返回含 internal 的全量 + 导航层按 **DuckDB 族**补系统名单（不能全局加 `system` / `temp`，会误伤 PG / MySQL 的同名用户库）。默认观感与 DBeaver 一致，故本批不动。

**待查项（动手前必须先确认，不能猜）**：`PopupMenuItem` 是否支持菜单项强调/加粗样式（决定 N-3 的"默认项加粗"怎么做）；`reconnect_connection` 现签名与调用约束（`engine` 侧已有，但导航侧是否已有调用点）。

---

## 5. 证据索引

- 我方：`crates/database/src/nav_view/rows.rs`（连接行菜单 `:1864` 起，`SQL 编辑器 ▸` 子菜单 `:1904-1945`，对象菜单 2657-3117 起）、`crates/database/src/nav_view/chrome.rs`（:309-318 面板头 `＋`、:2067-2069 空态按钮）、`crates/workbench_shell/src/model.rs`（`QueryRequest`）、`crates/engine/src/services/session_init.rs`（白名单 137-169、ATTACH 拒绝用例 282-295）、`crates/database/src/navigator_service.rs`（`load_children` 201-239、`nav_is_system_catalog` :88、`FALLBACK_CONTAINER` :37）、`crates/database/src/metadata_service.rs`（`database_for` 57-85、`list_catalogs` :87）、`crates/database/src/nav/family_profile.rs`（DUCKDB 档案 444-459）、`crates/database/src/nav/dialect/{mod.rs,duckdb.rs}`（`row_estimate_sql_in`）、`crates/database/src/sql_gen.rs`（`row_estimate_sql_in` + 测试 `row_estimate_sql_in_by_catalog`）、`crates/database/src/nav_jobs/worker.rs`（`Job::RowEstimate` 分支）、`crates/driver-sql/src/meta_sql.rs`（`DUCK_TABLE_DETAIL_SQL` 三参）、`crates/driver/src/native/duckdb.rs`（`list_catalogs` / `duckdb_catalog_predicate` / `impl MetadataBrowser` 段；测试 `attached_databases_are_sibling_catalogs`、`schema_layer_is_real_and_introspection_is_schema_aware`）、`crates/connection/src/model.rs`（`bootstrap_sql` / `pre_query_sql` / `bootstrap_ignore_errors`）。
- 真机口径（DuckDB 2.0.1 C API 探针）：`duckdb_databases()` 含 `system` / `temp` 且 `internal = true`；`information_schema.schemata` 是 `catalog_name`，`system` 库下才有 `information_schema` / `pg_catalog`；`duckdb_tables/views/indexes/constraints/sequences` 均有 `database_name`。产物见 `.rds/tmp/duck-probe*-out.txt`（过程产物，不入库）。
- DBeaver：`plugins/org.jkiss.dbeaver.ui.navigator/src/.../NavigatorUtils.java`（`setDefaultItem` 244-265）、`.../actions/NavigatorHandlerToggleView.java`（84-95）、`.../actions/NavigatorHandlerObjectCreateNew.java`（243-305）、`plugins/org.jkiss.dbeaver.ui.editors.sql/plugin.xml`（connection.sqleditor 子菜单）、`plugins/org.jkiss.dbeaver.core/plugin.xml`（:409-412、:461、:598 相关命令）、`plugins/org.jkiss.dbeaver.ext.duckdb/plugin.xml`（驱动定义；**无 `omit-*` 参数**）、`.../model/DuckMetaModel.java`（:46 `extends GenericMetaModel`、:98、:134、:170、:174-177）、`plugins/org.jkiss.dbeaver.ext.duckdb.ui/src/.../DuckDBConnectionPageAdvanced.java`（全文，确认无 ATTACH UI）、`plugins/org.jkiss.dbeaver.ext.generic/src/.../model/GenericDataSource.java`（:487-547 装载顺序、:521-522 catalog 为空退根 schema、:544-546 退 `GenericDataSourceObjectContainer`、:586 `omitSingleCatalog` 判定、:607/:611 参数读取）、`plugins/org.jkiss.dbeaver.model/src/.../navigator/DBNDatabaseNode.java`（:221 `getChildren`、:693-758 子项装载与刷新合并、:705-706 单 system catalog/schema 例外）。