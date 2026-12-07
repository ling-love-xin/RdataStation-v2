# W1 接线体检：后端已有、前端未接的能力清单（2026-12-06）

> 审计对象：`crates/` 下全部 33 个 crate 的公开能力，与「谁在调用它」的对应关系。
> 审计方式：**只读**。脚本扫描 + 逐条人工复核 + 现场数据根只读核对；**本轮不改任何代码**。
> 判据口径：见 §2。结论分级：见 §3。
> 范围外：性能、安全（B1/B3）、依赖供应链（B4）、表资产快照闭环（B5 已单独审计）。

---

## 1. 结论

**"没接线"是真的，但它不是均匀分布的——90% 集中在四类地方。**

1. **设置页有开关、后端没读取方**（7 项）。最典型的是编辑器「新文档默认值」4 项：设置页能改，改了没任何效果，因为 `settings::service::editor::editor_defaults` **全仓零调用**，新文档的缩进/换行/编码实际由语言档案和 `FileFormat` 判定决定。
2. **UI 已经把按钮/菜单画出来了，点击是空的**（结果集底部 8 颗写操作钮、标题栏 4 个快速布局预设）。代码自己写了「未接线」「UI 先行」「暂未支持下发」。
3. **子系统整体没装入口**（插件安装、驱动发现、项目级环境配置、工作台布局持久化）。数据层与业务层写完，UI 侧一行都不调。
4. **引擎侧一批能力只有实现没有出口**（导入 CSV 成表、FTS 建索引、查询缓存参数、指标埋点、连接切换）。

**同时要澄清一件事**：全仓 9626 个 `pub` 定义里，有 191 个在「定义文件之外」零引用，但其中 **126 个只是文件内私有工具**（同文件内被调用，完全正常）。真正彻底没人碰的是 **65 个**，再剔除「被同义新实现取代」的旧 API，落到本文的 P0/P1 共 **27 条**（P2 另有 5 组技术债）。不要把 191 当成"191 个功能没接线"。

---

## 2. 口径与取证方法

### 2.1 什么叫「未接线」

| 档 | 判定 | 说明 |
| --- | --- | --- |
| **真未接线** | 能力有实现，**UI 层（workbench / app / settings / 各面板）零调用**，且找不到同义替代 | 计入本文 |
| 文件内私有 | 定义文件外零引用，但同文件内有调用 | 正常，`mod.rs` 内的工具函数都这样 |
| 已废弃旧实现 | 零调用，但同语义的新 API 在跑 | 技术债，不算功能缺失 |
| 自述未接线 | 代码注释 / 设置项 `consumer` 字段自己写着「未接线」「无读取方」 | 直接采信，最高置信度 |

### 2.2 做过哪几步

1. **符号级扫描**（`.rds/tmp/scan_unwired.py` → `scan_v3.py` → `scan_v5.py`）：遍历 `crates/**/*.rs`，对每个 `pub fn` 求「引用它的文件集合 → 所属 crate」，分 Z（定义文件外零引用）/ S（只在自身 crate 内）/ L（只到下层，UI crate 零调用）三档；Z 档再算全仓 token 总数，把 `total==1`（只有定义行）判为彻底孤儿。样本量：原始 `pub` 定义 9626 条（含 impl 方法与泛型名，噪音大）→ 过滤到能力入口后 Z 档 191 条 → 彻底孤儿 65 条。
2. **模块可达性**：对每条零引用，定位其父 `mod.rs` 的声明，区分「公开模块可达」与「私有模块不可达」。
3. **表级读写**：解析 15 个迁移文件里的 `CREATE TABLE`，统计每个表名在代码中的写点（`INSERT/UPDATE/DELETE`）与读点（`FROM/JOIN`）。
4. **设置项台账**：`crates/settings/src/registry/entries/*.rs` 的 130 个 `consumer` 字段逐条读，抽出写明未接线的条目。
5. **反证核查**：每条候选都回头找「是不是有同义新实现」。这一步淘汰了大量假阳性，例如：
   - `settings::service::notifications` 的 11 个 setter —— 初判零调用，复核发现 `settings/src/service/mod.rs:549-559` 有完整 Slot 分派，**已接线，剔除**；
   - `engine::duckdb::export::export_table` —— 被 `export_table_global` 包装、后者在 `workbench/services/export_jobs.rs:35` 调用，**已接线，剔除**；
   - `result_panel::apply_cell_edit` —— 被 `mutate_change_set` + `CellChange::pending` 取代，**旧 API，降级**；
   - `analytics_resource::archive_table` —— 同文件内被上层入口调用，**已接线，剔除**。

### 2.3 证据等级

- **【自述】**：源码注释或 `consumer` 字段明确写了未接线。
- **【零调用】**：全仓 grep 无人调用，且已人工确认无同义替代。
- **【结构性】**：类型 / 表 / 整个模块没有任何消费者（不是函数没人调，是数据流断在起点）。

---

## 3. 分级统计

| 等级 | 条数 | 判定 | 用户可感知度 |
| --- | --- | --- | --- |
| **P0** | 7 | 界面已经画出来了，或功能整体不可用 | 点了没反应 / 功能不存在 |
| **P1** | 20 | 能力完整、缺入口 | 想用找不到门 |
| **P2** | 5 组 | 死代码 / schema 债 / 旧实现残留 | 一般不直接影响使用，但拖维护与升级 |
| 合计 | **27 + 5 组** | | |

> 初版列为 P0 的 W-01、W-02 在二次复核中被推翻：两条都是**注释滞后于代码**，功能实际已接（详见 §4 各条与 §6.3）。这也是本文最重要的方法教训：**代码自述不能当证据，只能当线索**。

---

## 4. P0：画了但没接

### W-01 结果集底部「提交 / 回滚」两颗钮是**刻意占位**（已排除）

- 初判依据：`status.rs:177` 注释「写操作段仍未接线」+ `:713/:716` 硬编码 `placeholder_btn`。
- 复核结论【已接线】：真实链路完整——
  - 提交：`result_panel/src/panel/keymap.rs:88` 发 `ResultRequest::CommitPending` → `app/src/editor_result_exec.rs:635` 处理 → `build_commit` 生成 `UPDATE`/`INSERT`/`DELETE` 批 → 执行；集成测试 `app/tests/editor_exec_pump.rs:403/416` 覆盖。
  - 回滚：`keymap.rs:163` + `panel/events.rs:667` 发 `RollbackPending` → `app/src/editor_result_actions.rs:711`。
  - `grid/mod.rs:152` 注释明确：「与工具栏那颗『回滚』钮同一条路」→ 真钮在**工具栏 + 快捷键**。
- 状态栏为「不重复挂载」刻意留占位（`status.rs:711` 原文）。**不是缺陷**，属设计取舍。
- 唯一剩余问题：`status.rs:177` 的注释已过时（写操作段实际只剩提交/回滚两颗刻意占位，其余 6 颗已注入真钮）。

### W-02 快速布局预设**已经接线**（已排除，注释漂移）

- 初判依据：`dock.rs:404` 注释「UI 先行，未接线」。
- 复核结论【已接线】：`dock.rs:629 render_quick_layout_button` 已把菜单项绑到 `apply_quick_layout`（`:651`），后者一次性写入 `left_mode`/`right_mode` 并调 `apply_left_mode`/`apply_right_mode` 同步 dock；`:627` 注释已写明「已接线」。
- 只剩 `:404` 那条旧注释没删。**不是缺陷**，是文档漂移（见 §6.3）。

### W-03 编辑器「新文档默认值」4 项设置无效

- 证据【自述】：`crates/settings/src/registry/entries/editor.rs:220 / 239 / 258 / 283`，四项的 `consumer` 都是同一句：
  ```
  未接线：`crates/settings/src/service/editor.rs::editor_defaults` 零调用；…
  ```
  涉及：`editor.default_tab_size`（默认缩进）、`editor.default_hard_tabs`（用制表符）、`editor.default_line_ending`（默认换行）、`editor.default_encoding`（默认编码）。
- 交叉验证【零调用】：`rg -w editor_defaults crates/` 只命中定义行 `settings/src/service/editor.rs:145` 与 4 处注释、1 处文档注释 `settings/src/model/appearance.rs:80`。
- 影响：用户在设置页改这 4 项，新建文档毫无变化（实际由语言档案 registry 与 `editor/services` 的 `FileFormat` 决定）。

### W-04 结果集「列宽跨会话持久化」开关是空开关

- 证据【自述】：`crates/settings/src/registry/entries/result_panel.rs:230`
  ```
  未接线：列宽落库在 crates/app/src/editor_ports/session.rs（`workbench_context_store.result_column_widths`），本开关目前没有读取方
  ```
- 影响：开关摆着，打开关闭都不影响列宽是否落库。

### W-05 保存时自动格式化没接进保存流程

- 证据【自述】：`crates/settings/src/registry/entries/sql_format.rs:222`
  ```
  未接线：保存时格式化还没接进保存流程（`doc.save` 走工作台文档命令口）。Ctrl+Shift+F 已接…
  ```
- 影响：设置页有开关，Ctrl+S 不会格式化；只有手动 Ctrl+Shift+F 生效。

### W-06 工作台面板布局完全不持久化

- 证据【结构性】：`WorkbenchLayout` 这个类型全仓只有定义与 re-export（`store/src/persistence/mod.rs:103`），**没有任何地方构造它**；`WorkbenchContextStore::save_layout`（`:305`）/ `load_layout`（`:331`）零调用。
- 对照：同一 store 里的 `save_editor_context` / `load_all_editor_contexts` 是**接了的**（`app/src/editor_ports/session.rs` 在用）。断的只是「布局」这一半。
- 影响：关掉软件再打开，Dock 面板的排列、宽窄、哪几栏开着全部回到默认。**这正是「打开软件不能回到关闭时状态」的主因**（项目本身能恢复，见 §6）。
- 补充：`delete_connection_contexts`（`:608`）同样零调用 —— 删掉连接后，该连接的编辑器上下文不会被清理。

### W-07 插件：能卸载，不能安装；启动不加载

- 证据【零调用 + 自述】：
  - `plugin/src/plugin_service.rs:151 install_plugin` —— 全仓零调用；
  - `:445 load_enabled_plugins_on_startup` —— 零调用，函数内自述 `PluginManager 未初始化，跳过启动加载（宿主尚未接入，见 README D7）`；
  - `:483 load_project_plugins_on_open` —— 零调用，自述 `宿主尚未接入`；
  - `manager.rs:638 scan_plugins`、`permission.rs:290 reset_plugin_permissions`、`plugin_bridge.rs:36 register_permissions` —— 零调用。
- 对照：**卸载链路是通的**（`workbench/src/panels/plugin_manager/widgets.rs:723`、`panels/left_tabs/plugin_tab/panel.rs:490` 都调 `manager.uninstall_plugin`）。
- 影响：插件管理面板里能卸不能装；装了也不会在启动时自动加载。

### W-08 驱动加载器从未被实例化

- 证据【结构性】：`DriverLoader`（`driver/src/loader.rs:13`）全仓**没有任何构造点**（只有定义、`impl Default` 与 `lib.rs:89` 的 re-export）。随之 `load_all_drivers` / `load_builtin_drivers` / `load_wasm_drivers` / `load_jdbc_drivers` / 三个 `load_drivers` 重载全部零调用。
- 影响：WASM 插件驱动与 JDBC 驱动的**发现**环节不存在。当前实际驱动注册走的是另一条（`registry::register_by_factory`，`engine` 在调），所以内置驱动能用，但插件/JDBC 驱动装进来也不会被发现。

### W-09 内存守卫的定期驱逐从未启动

- 证据【零调用】：`engine/src/cache/memory_guard.rs:181 start_periodic_check` 全仓零调用。
- 影响：`MemoryGuardConfig` 的 `check_interval` 配置形同虚设；内存超限只在命中某些路径时被动处理，没有周期回收。

---

## 5. P1：能力完整、缺入口

### 5.1 引擎（engine）

| ID | 能力 | 证据 | 影响 |
| --- | --- | --- | --- |
| W-10 | **查询缓存 4 个参数查询** | `cache/cache_manager.rs:253/298/304/310`（`query_hit_rate` / `query_cache_enabled` / `query_cache_max_entries` / `query_cache_default_ttl`）零调用；且设置页**没有任何 cache 分组**（`entries/` 16 个文件里 0 个 cache 键） | 缓存开着但用户看不到命中率，也调不了容量/TTL |
| W-11 | **引擎指标 5 个埋点一条都没接** | `duckdb/metrics.rs:48 record_query` / `:71 record_write` / `:80 record_error` / `:85 record_connection_created` / `:92 record_connection_closed` **全部零跨文件调用**（`record_connection_created` 常被误认为已接：`driver/smart_pool.rs:595` 有一个同名私有方法，但那是 `SmartConnectionPool` 自己的计数，本身也零调用） | 状态栏「引擎健康」拿不到查询量、错误率、连接数变化——`DuckdbMetrics` 是个自洽但无人投喂的黑盒 |
| W-12 | **CSV / Parquet 导入成表** | `duckdb/transfer/import_export.rs:102 import_csv_to_table` / `:137 import_parquet_to_table` / `:172 export_to_csv` / `:202 export_to_parquet` / `:232 export_to_json` 零调用 | 「把文件导成表」没有出口。注意：文件**当视图查询**是通的（`file_view` + `read_csv_auto`），断的是「落成表」这一支 |
| W-13 | **DuckDB 全文检索建索引** | `duckdb/search/fts.rs:30 create_index` / `:151 index_exists` 零调用（只有 `rebuild_index` 被 `database` 调） | FTS 只有重建/查询，没有「为某张表建索引」的入口 |
| W-14 | **连接切换** | `connection_manager.rs:427 switch_connection` / `:608 update_connection_info` 零调用 | 多连接快速切换无入口（只能走面板重新选） |
| W-15 | **DuckDB executor 整个模块死** | `duckdb/executor.rs:76-160` 的 `execute_read` / `execute_write` / `execute_read_with_params` / `execute_write_with_params` / `execute_transaction`；模块 `mod executor;` 是私有的 | 死代码。更要紧的是**事务通道没人用**——写操作若需要事务，现在没有调用方 |
| W-16 | **扩展管理零 UI** | `ExtensionInventory` / `inventory()` / `verify()` / `reconcile_extension()` 全仓只在 engine 与 store 出现 | 已在 `docs/architecture/plugin/engine-extensions.md` 立设计稿，未实现 |

### 5.2 持久化（store / project）

| ID | 能力 | 证据 | 影响 |
| --- | --- | --- | --- |
| W-17 | **项目级环境 / 环境策略 / 网络配置 11 个 API 零调用** | `store/persistence/project_db.rs:625/655/664/697/706/729/739/765/804/813/839`（create/list/update/delete × 环境、环境策略、网络配置）——全仓仅测试引用 | 项目级环境与网络策略管理**没有 UI**。注意：连接对话框用的是**全局** `environment_policies`（`global_db.list_environment_policies`），项目级这套是并行的一套，建了没用 |
| W-18 | **删连接不清理项目元数据** | `project/src/store.rs:658 delete_connection_metadata` 零调用（`create_connection_metadata` 还在用） | 删连接后 `project_metadata` 残留孤儿行 |
| W-19 | **6 张僵尸表** | `001_init.sql` 建的 `app_info` / `credential_slots` / `favorite_objects` / `global_settings` / `recent_connections` / `global_saved_queries`，代码中**零读写**（`recent_connections` 只以 json 文件名出现）；`global_drivers` 已被 `008` DROP | schema 债：每次迁移都要带着它们走；`global_settings`/`favorite_objects` 看起来像「本该有但目前没有的功能」 |
| W-20 | **metadata_cache 一批旧批量 API 零调用** | `metadata_cache.rs:1792 save_tables_batch` / `:1847 save_columns_batch` / `:1918 save_node_detail` / `:2256 save_indexes_for_table` / `:2298 save_constraints_for_table` / `:2469 load_table_indexes` / `:2558 load_table_foreign_keys` | 元数据缓存的写入已改走 `metadata_cache_index`（`metadata_identity_registry` 在写），这批是旧路径残留 |
| W-21 | **`list_enabled_drivers` 零调用** | `project_connection_store.rs:629` | 项目级「启用的驱动」列表无消费者 |

### 5.3 洞察（insight）

| ID | 能力 | 证据 | 影响 |
| --- | --- | --- | --- |
| W-22 | **表质量 / schema 洞察不落库** | `insight/src/store/body.rs:428 save_table_quality` / `:463 load_table_quality` / `:492 save_schema_insight` / `:527 load_schema_insight` 零调用 | `quality_scorer::compute_table_quality` 算得出来，但**算完就丢**，没有历史、不能对比两次分析 |
| W-23 | **快照元数据删不掉** | `insight/src/store/meta.rs:224 delete_meta` / `:266 delete_meta_by_snapshot_id` 零调用 | 快照清理只删 body 不删 meta，长期会积累孤儿元数据 |

### 5.4 其他

| ID | 能力 | 证据 | 影响 |
| --- | --- | --- | --- |
| W-24 | **数据库类型徽标组件整文件孤儿** | `workbench_shell/src/db_icons.rs` 的 `DbIcon` / `brand_path` / `db_icon_of` 零引用；文件头自述「**尚未接线**：导航与对话框的类型徽标今天仍走 emoji（`helpers::type_badge`）」 | 导航栏和连接对话框的库类型图标还是 emoji，统一图标体系没落地 |
| W-25 | **结果集列头筛选无入口** | `result_panel/src/panel/events.rs:3054 apply_column_filter` 零调用（`apply_filter` / `commit_filter` 在用） | 列头筛选下拉可能没有接到这条路径（**待运行时确认**：也可能筛选走的是 `commit_filter` + 列条件） |
| W-26 | **CAS 内容校验零调用** | `analytics_resource/src/payload/cas.rs:335 verify_blob` | 分析资源库没有「校验这份内容是否损坏」的入口 |
| W-27 | **驱动安装无入口** | `connection_dialog/src/services/driver_service.rs:51 install_driver`、`data_source_service.rs:190 list_drivers_by_type` 零调用 | 驱动安装/按类型列驱动没有 UI 调用方（可能被数据源页的别的实现取代，**待确认**） |
| W-28 | **书签列表无消费者** | `file-meta/src/lib.rs:223 list_bookmarks` 零调用 | 编辑器书签有存储（`file_bookmark_store`），但没有「列出全书签」的入口 |
| W-29 | **工作台零散入口** | `components/file_actions.rs:113 export_table_to` / `:156 snapshot_placement`、`services/source_kids_jobs.rs:140 load_kids`、`version.rs:152 commit_time_text`；`panels/shared.rs:1119 refresh_mock_panel`（私有模块内零调用） | 逐条影响小，但 `load_kids` 关系到「数据源子节点懒加载」是否还有一条死路径 |

---

## 6. 澄清：这两件事**不是**未接线

### 6.1 「打开软件不能打开关闭时的项目」

链路是完整的，我逐段核过，并查了你本机的真实数据：

1. `workbench/src/view/lifecycle.rs:39` → `services/project_session::resolve(cx)`；
2. `resolve` 先看环境变量 `RDS_PROJECT_PATH`，再看设置 `startup.restore_last_workspace`，为真则取最近项目里第一个**有效**的；
3. 你本机 `.rds/config/settings.json` 里 `"restore_last_workspace": true`（2026-12-04 04:49 写入）；
4. `.rds/data/system/global.db` 的 `project_info` 有 4 条记录，最近的是 `A1`（`D:\data\A1\A1`，`last_opened_at=2026-12-03T20:48Z`），目录存在、`.RSmeta` 完整；
5. `open()` 会 `UPDATE ... last_opened_at` 并清理 `removed_at`，锁用 OS 文件锁（`lock.rs:88 file.try_lock()`），进程死了自动释放 —— `.RSmeta` 里那个 `project.lock.owner` 写着 pid 13088（已退出），**不会**造成误判占用。

所以**项目本身是能自动打开的**。你感知到的"打不开"，实际是 **W-06：布局与打开的文档没有被持久化** —— 项目进来了，但面板排列、标签页、结果集全是空的，看起来就像"没恢复"。

### 6.2 「主题少了好多」

- `settings/src/theme_pack.rs:27` 的 `BUILTIN` 只登记 `rds` / `qinghua` 两个；
- 而 `assets/themes/packs/` 下有 **8 套**：`coral-graphite` / `forest-teal` / `ink-oled` / `mopin` / `qinghua` / `slate-azure` / `warm-umber` / `zhusha`；
- 设置页的选项直接取自 `BUILTIN`（`entries/appearance.rs:35`），所以**7 套选不到**。
- 这是**有意为之**，不是漏接：`BUILTIN` 上方注释写明「第 3 个包之前必须先把 `ProductTokenSet` 升级成按包解析（见 `docs/architecture/theme/palette-options.md` §5）」，而 `palette-options.md` §6 第 9 条明确"不建议一次内置 8 套"。**要不要放开是一个产品决策，不是 bug。**（注意：该注释里"第 3 个包需先升级 ProductTokenSet"这句本身可能已过时，需要与 `product-tokens.json` 的现状对一遍。）

### 6.3 「注释漂移」：两条被注释骗过的判断（W-01 / W-02）

这两条初判为 P0，二次复核全部推翻。共同点：**代码已经接好，注释还停在未接线的版本**。

| 位置 | 注释怎么说 | 代码实际 |
| --- | --- | --- |
| `dock.rs:404` | 「快速布局预设（UI 先行，未接线）…点击暂不改变布局状态」 | `:629` 菜单已绑 `:651 apply_quick_layout`，写入 `left_mode`/`right_mode` 并同步 dock；`:627` 注释已写「已接线」 |
| `status.rs:177` | 「写操作段的**占位动作钮**（写操作段仍未接线…）」 | 8 颗里 6 颗由面板注入真钮（`render.rs:1080/1095/1112/1136/1150` + `edit_row`）；只剩提交/回滚刻意占位，而它们的真入口在工具栏 + 快捷键（`CommitPending` / `RollbackPending` 全链路通） |

**教训**：注释只能当线索、不能当证据。本文定稿时对全部「自述未接线」条目都做了代码侧反查，并对 `CommitPending` / `RollbackPending` / `persist_column_widths` / `format_on_save` 四个符号求了全仓引用分布。

建议顺手订正这两处注释（与功能修复分开提交）。

---

## 7. P2：死代码与技术债（不影响使用，但该清）

| 项 | 位置 | 说明 |
| --- | --- | --- |
| 孤儿模块 5 个 | `editor/ui/src/chrome/indent_panel.rs`（4 个 pub，全零引用）、`chrome/language_panel.rs`（2 个）、`plugin/src/wasm/api.rs`（4 个）、`plugin/src/sidecar/ssh.rs`（18 个）、`workbench_shell/src/db_icons.rs`（3 个，见 W-24） | 整个文件没有外部消费者 |
| 设置侧可见性可收窄 | `settings/src/service/notifications.rs` 的 11 个 `set_notify_*` 是 `pub`，但只被同文件 `apply_slot` 调用（`apply_slot` 本身被 `service/mod.rs:549-559` 分派）。功能没问题，`pub` 多余 | 不是缺陷，顺手可收窄 |
| 驱动注册旧 API | `driver/src/registry/mod.rs:131 register_batch`、`:171 resolve_family`、`router.rs:124 list_registered_drivers`、`smart_pool.rs:579 record_acquire` | 与 `register_by_factory` 并存的旧路径 |
| 连接旧 API | `connection/src/factory.rs:61 create_stream`、`config.rs:131 attach_plan`、`model.rs:212 apply_to_advanced_options`、`known_hosts.rs:91 load_default`、`chain.rs:984 apply_network_method_endpoint` | 连接装配已换路 |
| 项目旧 API | `project/src/models.rs:185 create_child`、`:204 verify_checksum`、`service.rs:446/470/538 ensure_sample_*`、`store.rs:434 save_info` | 示例项目准备链路只被 `prepare_sample_project` 间接用一部分 |
| 其他零散 | `shared/src/error.rs:618 load_failed`、`shared/src/fact.rs:498 export_mode`、`scratchpad/src/store.rs:1219 bind_connections`、`app/src/theme_pack.rs:81 load_pair_from_str`、`workbench_shell/src/product_tokens.rs:205 apply_from_str` | 逐个确认后可直接删 |

---

## 8. 为什么这些不是「一行就能接上」

二次复核时逐条追到了数据流起点，发现共同形态**不是「忘了调某个函数」，而是「能力没有生命周期主人」**：

| 能力 | 起点缺什么 | 证据 |
| --- | --- | --- |
| 列宽持久化 | 面板**发了** `ResultRequest::ColumnWidthsChanged`（`panel/lifecycle.rs:653`），宿主**收到后直接 `None`**（`app/src/editor_result_actions.rs:649`，代码自标「缺口 3」）；且 store 的 `save_editor_context` 的 upsert **有意不写 `result_*` 列**（`workbench_context_store.rs:383-395`），全仓唯一写入方是一次性迁移 `editor_meta_migrate.rs:211` | 需要「面板发 → 宿主接 → 新增只更新一列的方法 → 恢复时应用」四段 |
| 内存守卫 | `init_memory_guard` / `get_memory_guard` **都是零调用**，`MemoryGuard` 从未被构造，`start_periodic_check` 自然无从 spawn | 需要一个启动期装配点 + tokio runtime 判定 |
| 引擎指标 | `DuckdbMetrics` 5 个埋点零调用，`record_connection_created` 常被误认已接（同名私有方法在 `smart_pool`，也零调用） | 需要把 metrics 实例注入查询/写/错误三条路径 |
| 驱动发现 | `DriverLoader` 无构造点 → WASM/JDBC 发现链整体不存在 | 需要装配点 + registry 交接 |

**所以处理顺序按「共享同一个装配点」聚合，比按编号顺序更省工**：引擎侧四条（W-09/W-11/W-08 + W-10 缓存）都缺同一个「启动装配」，可以一次接完；编辑器/结果集侧（W-03/W-04/W-05）各自缺消费点，需逐条。

## 9. 建议处理顺序

1. **三个"设置开关没读取方"**（W-03 编辑器默认值、W-04 列宽开关、W-05 保存格式化）—— 都是几十行的活，直接消除"设置改了没用"的观感。
2. **W-06 布局持久化** —— "像换了台电脑"的根因，工作量中等（`save_layout`/`load_layout` 已就绪，缺 Dock 状态序列化 + 两处调用点）。
3. **W-09 内存守卫定期驱逐** —— 在缓存管理器初始化处 spawn 一次即可。
4. **W-07 / W-08 插件与驱动** —— 属于子系统开关，建议先决策"这一版要不要开放"；不开放就把入口藏掉，别留半开状态。
5. **P2 清理** —— 与功能无关，可攒一次专门的"删死代码"提交。

---

## 10. 验证记录

| 项 | 方式 | 结果 |
| --- | --- | --- |
| 符号级扫描 | `scan_unwired.py` / `scan_v3.py` / `scan_v5.py`（`.rds/tmp/`，不入库） | 原始 `pub` 定义 9626；零外部引用 1069；过滤后 Z 档 191；同文件内私有 126；彻底孤儿 65 |
| 模块可达性 | `scan_v4.py` 解析父 `mod.rs` 声明 | 私有模块 16 条（含 `duckdb::executor` 5 条、`metrics` 4 条） |
| 表读写 | 解析 15 个迁移文件 + 全 crate 源码词边界统计 | 46 张表；6 张零读写；`recent_connections` 只有 json 文件名 |
| 设置项台账 | 逐条读 130 个 `consumer` | 7 条自述未接线（其中 5 条已确认、1 条为 NULL 占位说明不计） |
| 真机数据 | 只读打开 `.rds/config/settings.json`、`.rds/data/system/global.db`、`D:\data\A1\A1\.RSmeta` | `restore_last_workspace=true`；最近项目 A1 有效；`project.lock.owner` 的 pid 13088 已退出 |
| 假阳性复核 | 对 5 组候选逐一找同义实现 | 剔除 4 组（通知 setter、export_table、archive_table、apply_cell_edit 降级） |
| **二次复核（以代码为准）** | `.rds/tmp/verify_wiring.py`（22 个符号的全仓出现次数）+ `.rds/tmp/q.py`（通用引用分布） | **推翻 W-01、W-02**（注释滞后于代码）；确认 W-03/W-04/W-05/W-06/W-07/W-09 零调用；**发现 metrics 5 个埋点全空**（原判「connection_created 已接」有误）；发现列宽唯一写入方是一次性迁移 |

**未覆盖 / 待确认**：
- W-25（列头筛选）、W-27（驱动安装）标注为待运行时确认，未跑界面验证；
- 未检查 `crates/*/tests/` 以外的集成测试对能力的间接覆盖；
- 未评估「接线」所需的 UI 工作量（只给方向，未排期）。

---

## 11. 附：过程产物

均落 `.rds/tmp/`，不入库：

- `scan_unwired.py` / `unwired-scan.txt` —— 首轮（1375 条，噪音大，仅作底稿）
- `scan_v2.py` / `unwired-v2.txt` —— 孤儿模块 + 表读写点
- `scan_v3.py` / `unwired-v3.txt` —— Z/S/L 三档
- `scan_v4.py` / `unwired-v4.txt` —— 模块可达性
- `scan_v5.py` / `unwired-v5.txt` —— 彻底孤儿（65 条）
- `q_projects.py` —— 项目名册只读查询