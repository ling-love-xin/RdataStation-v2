# 数据层接线矩阵（有什么、谁在用、缺在哪）

> **定位**：与 [`driver-capability-matrix.md`](driver-capability-matrix.md) 同一类工具——把**隐性状态摊成表**。
> 它回答的问题是：「这个方法 / 这张表 / 这套抽象，**真的有人用吗**？」
>
> 本仓反复踩同一个坑：实现了 trait、建了表、写了方法，**但没有消费者**。下面每一行都是
> 2026-09-19 实测（`grep` 全仓调用点 + 测试反证），标 ❌ 的都有据可查。
>
> **判据四级**：
> **✅ 活**（有生产消费者，非测试）· **⚠️ 半接线**（读或写缺一半）· **❌ 零调用** · **🔒 有意不做**（附理由）
>
> **⚠ 路径时点（2026-12-06 补记）**：下文的 `engine/src/{persistence,migration,logging}`、`dbi/`、
> `duckdb/{file_reader,extensions}.rs` 是 2026-09-19 实测时的路径。此后 `persistence/migration/logging`
> 已整体迁入 `crates/store`、`dbi/` 已删除、`file_reader.rs` 已归 `duckdb/probe/`。表中的**结论**
> （谁在用、谁零调用）仍按当时成立，读路径前请先过 [`path-migration-map.md`](path-migration-map.md)。

---

## 1. 驱动接口面（本次已统一）

| 类型 / 方法 | 生产者 | 消费者 | 状态 |
| --- | --- | --- | --- |
| `NodeInfo`（对象列表项） | 6 个驱动的 `get_*` / `list_*` | `MetadataService` → `NavigatorService` → `NavCache` | ✅ |
| `ColumnDetail` | 驱动 `get_table_detail` | 导航树列节点、属性面板、SQL 生成、mock 导入 | ✅ |
| `IndexDetail` / `ConstraintDetail` | 驱动 `get_indexes` / `get_constraints` | 属性面板 | ✅ |
| `NodeDetail` | 驱动 `get_table_detail` | `MetadataService::list_columns`（用 `columns` 字段） | ✅ |
| `Database::list_*` | 各驱动 | `MetadataService` 回退路径（browser 无 / 空时） | ✅ |
| `MetadataBrowser::get_*` | 6 个驱动 | `MetadataService` 主路径 | ✅ |
| `ObjectRef`（引用） | 搜索结果 / 导航节点 | Quick Open、属性面板定位、`property_ref_of` | ✅ |

> 2026-09-19 之前 `Database::list_*` 返回另一套 `SchemaObject`（与 `NodeInfo` 重叠），
> 5 个驱动各写一遍「降级映射」——那是本仓最大的一处「同形类型重复」。详见
> [`core-design-current.md`](core-design-current.md) §3.1。

---

## 2. 缓存层

### 2.1 L1（进程内 `MetadataCache`，`engine/src/cache/metadata_cache.rs`）

| 类别（key） | getter / setter | 消费者 | 状态 |
| --- | --- | --- | --- |
| Catalogs | `get_catalogs` / `set_catalogs` | `NavigatorService::load_catalogs` | ✅ |
| Schemas | `get_schemas` / `set_schemas` | `NavigatorService::load_schemas` | ✅ |
| Tables | `get_tables` / `set_tables` | `NavigatorService::collect_objects` | ✅ |
| Views | `get_views` / `set_views` | 同上（分键存储） | ✅ |
| Columns（详情） | `get_columns_detail` / `set_columns_detail` | `NavigatorService::load_columns` | ✅ |
| Procedures | `get_procedures` / `set_procedures` | `NavigatorService::l1_read_routines` / `l1_write_routines` | ✅ **本轮接线** |
| Functions | `get_functions` / `set_functions` | 同上（与 Procedures 成对） | ✅ **本轮接线** |
| Sequences | `get_sequences` / `set_sequences` | `collect_objects` 的 Sequences 分支 | ✅ **本轮接线** |
| Triggers | `get_triggers` / `set_triggers` | `collect_objects` 的 Triggers 分支 | ✅ **本轮接线** |
> **已删除的四组**（2026-09-19）：`Indexes` / `Constraints` / `DataSourceMeta` / `RoutineSource`
> ——它们的消费方都不存在，连 key 变体一并删除。
>
> **索引 / 约束为什么不接线**：它们的消费方本应是属性面板，而属性面板按设计走
> **实时内省**（`property_panel.rs` 模块文档：「数据来自 `MetadataService`（实时内省）」）。
> 给「要看到此刻事实」的界面套一层缓存是错的。**例程源码同理**：它走驱动
> `get_routine_source` 实时查询，缓存会让「查看源码」看到旧定义。

### 2.2 L2（每连接 `conn_{id}.sqlite`，`engine/src/persistence/metadata_cache.rs`）

| 表 | 写入方 | 读取方 | 状态 |
| --- | --- | --- | --- |
| `schemata` | `NavCache::put_schemas` | `NavCache::{schemas, all_schemas, schema_id}` | ✅ |
| `tables` | `NavCache::put_objects`、`save_trigger_for_table`、`save_node_detail` | `NavCache::{objects, objects_chunk, object_counts}` | ✅ |
| `columns` | `NavCache::put_columns` | `NavCache::columns` | ✅ |
| `view_definitions` | `NavCache::put_objects`（`save_view`） | `NavCache::objects`（按 `table_type` 过滤） | ✅ |
| `routines` | `NavCache::put_routines` | `NavCache::routines` | ✅ **本轮接线** |
| `sequences` | `NavCache::put_sequences` | `NavCache::list_sequences` | ✅ **本轮接线** |
| `triggers` | `NavCache::put_triggers` | `NavCache::list_triggers` | ✅ **本轮接线** |
| `metadata_index` | `rebuild_schema_index`（冷启动那趟） | `search_index`、`objects_chunk`、`object_counts`、`object_position`（搜索结果定位：位次 → 那一页） | ✅ |
| `metadata_fts` | `rebuild_fts_schema`（与索引同批、schema 级幂等） | Quick Open `#` 档（`search_fts`） | ✅ |
| `indexes` / `index_columns` | ——（`save_table_indexes` 有实现，无人调） | ——（`load_table_indexes` 有实现，无人调） | 🔒 **有意不做**（属性面板实时语义） |
| `foreign_keys` / `foreign_key_columns` / `check_constraints` | ——（`save_table_constraints`） | ——（`load_table_foreign_keys`） | 🔒 **有意不做**（同上；且 `ConstraintDetail` 的四种约束散在三张表，往返语义不完整——接了会出「主键消失」这类 bug） |
| `routine_parameters` | ——（`save_routine_parameter`） | ——（`list_routine_parameters`，被 `list_routines` 内部调用） | ⚠️ 半接线（参数只在写侧缺，读侧已接进 `RoutineDetailInfo`） |
| `sync_snapshot` / `sync_operations` / `sync_marker` | —— | —— | 🔒 有意不做（增量同步未立项） |
| `compressed_metadata` / `cache_version` / `cache_migration_history` / `sync_log` / `search_history` | —— | —— | ❌ 零调用（v1 遗留，见 §5） |

---

## 3. 持久化层的方法面（规模）

`persistence/metadata_cache.rs` 约 5.6k 行、**200+ 公开方法**。按本轮实测：

| 分组 | 代表方法 | 状态 |
| --- | --- | --- |
| 规范化读写（表 / 列 / 视图 / 例程 / 序列 / 触发器 / schema） | `save_table` / `list_tables_normalized` / … | ✅ 活（本轮补齐例程 / 序列 / 触发器的读侧） |
| 索引与约束 | `save_table_indexes` / `load_table_foreign_keys` / … | 🔒 有实现、无消费者（见 §2.2） |
| 索引与搜索（V6） | `rebuild_schema_index` / `search_index` / `search_fts` / `get_objects_chunk` | ✅ 活 |
| 旧接口（v1 `metadata` 单表） | `save_table_metadata` / `save_column_metadata` / `list_tables` / `list_columns` | ✅ **已删除**（2026-09-19；被 004 的规范化表取代） |
| 同步与变更检测（V7） | `incremental_sync` / `detect_changes` / `apply_sync_operations` … | ✅ **已删除**（2026-09-19，整块约 620 行） |
| 同步状态与任务队列（V6） | `update_sync_status` / `enqueue_sync_task` … | ✅ **已删除**（2026-09-19，约 380 行） |
| 压缩（V2） | `compress_data` / `decompress_data` | ✅ **已删除**（2026-09-19，连带 `flate2` 依赖） |

> **纪律推论**：本文件的每一行 ❌ 都是「先写实现、后找消费者」的产物。新增持久化表 / 方法时，
> **同一批里给出消费者**——否则它大概率会加入这张表。这不是洁癖：本轮接线就是被这些
> 「有读无写 / 有写无读」的半成品挡住了（见 §6）。

---

## 4. 缓存的「事实源」纪律（复述，但值得重复）

| 层 | 是什么 | 谁写 | 谁读 |
| --- | --- | --- | --- |
| **L1** | 进程内内存，**不是事实源** | 导航命中 L2 / 实时内省后回填 | 导航（`fresh` 模式一律跳过） |
| **L2** | 每连接 SQLite，**可管理资产** | 冷启动内省 / L2 未命中后的实时内省 | 导航、SQL 补全预载、Quick Open 搜索 |
| **L3** | 实时内省，**不是缓存** | —— | L2 未命中时的事实源；属性面板与例程源码**总是**走它 |

---

## 5. 「缓做三项」的调查结论（2026-09-19）

上一轮把它们列为「等触发条件」，这里给出调查结果。

### 5.1 稳定 ID（`TableId` / `SchemaId`）——**不做，且理由已经从「待观察」变成「设计已回避」**

调查对象：M6 资产库的「远端引用」档（最需要稳定 ID 的场景）。

结论：`ArchiveKind::TableRef` 在本仓被**有意设计为「不承诺」**——`analytics_resource/src/model.rs`
写明「本体不在本机，失效风险最高（不承诺，见架构 §2.2）」，复现强度 `Weak`，
`present.rs` 对它的展示是「无指纹」，`detail_view.rs` 的常态提示是「源表可能已变更或被删除，使用前建议立即校验」。

**所以「引用必须跨重命名存活」这个需求在当前产品语义里是被显式放弃的**，而不是「暂未实现」。
既然连「本体还在不在」都不承诺，为它引入 `TableId` 没有意义。`ObjectRef`（按名字）够用。

> **触发条件更新**：只有当产品决定把 `TableRef` 从「提示用户校验」升级为「自动定位」时，才需要稳定 ID。
> 那时要改的是 M6 的语义，不是数据层的类型。

### 5.2 L2 行类型 ↔ 驱动类型合并——**不做，转换点仍是 1 处（干净）**

调查：统计「行类型 → 驱动类型」的手工映射点。

结论：**只有 `NavCache`（`database/src/cache.rs`）一处**——`columns()` / `put_columns()` 一对，
外加 `put_objects` 的 `save_table`。`persistence` 层内部返回行类型（`ColumnDetailInfo` 等），
**不向上暴露**给导航；`save_node_detail` / `load_node_detail` 是唯一的例外（它直接吃 `NodeDetail`），
但它服务的是同一层（引擎内的 `Database::list_columns` 回退），不构成第二处映射。

→ **保持不动**。触发条件仍是「出现第三处转换点」。

### 5.3 `dbi` 与 `services` 两条执行入口——**调查完成：不是两条活入口，是「设计的那条已经死了」（已处置）**

这是本轮调查最重要的发现。

**设计的执行路径**（`dbi/mod.rs` 与 `driver/mod.rs` 的模块文档都写着）：

```
commands → services → dbi → driver → native
```

**实际的执行路径**：

```
editor_exec / insight / result_service → SqlService（services）→ ConnectionManager → Database trait
```

| `dbi` 成员 | 行数 | 消费者 | 状态 |
| --- | --- | --- | --- |
| `DBI`（门面：router + session） | 71 | **无人构造**（`DBI::new` 零调用） | ❌ 死门面 |
| `QueryRouter`（多引擎路由） | 287 | 只有 `DBI` | ❌ 随 DBI 死 |
| `DriverEngine` | 90 | 只有 `QueryRouter` | ❌ 死 |
| `StreamEngine` | 363 | 只有 `QueryRouter` | ❌ 死 |
| `QueryContext` / `ExecutionContext` | 107 | 上述三者 | ❌ 死 |
| `Session` | 191 | 只有 `DBI` | ❌ 死 |
| `PerformanceCollector` | 270 | 只有 `QueryRouter` | ❌ 死 |
| `DuckDBEngine` | 704 | ① `duckdb_service::accelerate_query`（**该方法本身零调用**）；② 静态 `file_reader_function` ← **3 个 crate 在用** | ⚠️ **只有那一个静态方法活** |

**dbi 层合计 2124 行，唯一的生产消费者是 `DuckDBEngine::file_reader_function`**（把文件扩展名映射到
`read_csv_auto` / `read_parquet` / `read_excel_auto` / `read_json_auto` 的小工具）。

连带发现：**扩展清单有三套，两套死**：

| 清单 | 位置 | 状态 |
| --- | --- | --- |
| `AccelKind::extension()` + `install_sql` | `duckdb/accel.rs` | ✅ 活（加速档 / 联邦用） |
| `EXTENSION_MANIFEST`（P0/P1 优先级） | `dbi/engine/duckdb_engine.rs` | ❌ 零调用（唯一入口 `init_extensions` 只被零调用的 `accelerate_query` 调） |
| `ExtensionManager`（install / load / discover / validate） | `duckdb/extensions.rs`（约 570 行） | ❌ 零调用（**只有自己的测试在用**） |

**处置（2026-09-19 已执行）**：

1. `DuckDBEngine::file_reader_function` 摘出为 `crates/engine/src/duckdb/file_reader.rs`（那个唯一活的成员，
   静态函数不需要那个类），三个调用方改走 `engine::file_reader_function`。
2. **整个 `dbi/` 目录删除**（2124 行）；`lib.rs` 的 `pub mod dbi;`、`DuckDbService::accelerate_query`
   （零调用且依赖死类）一并删除。
3. 分层图改正：`driver/mod.rs` 模块头与 `engine/README.md` 都改为实际路径 `services → driver → native`。
4. `duckdb/extensions.rs`（570 行、仅自己的测试在用）删除——扩展清单收敛到 `accel.rs` 一处。

**保留下来的判断**：`SqlService` 保持不动。它的位置（services）与它承载的语义（历史 / 事务 /
超时 / 执行通道）都是真的，没有理由为了迁就一张过时的图而动它。

---

## 6. 本轮接线做了什么（2026-09-19）

| 项 | 内容 |
| --- | --- |
| **补读侧** | `list_sequences(schema_id)` / `list_triggers(schema_id)`（持久化层此前**只有写没有读**） |
| **补写侧** | `save_sequence_name`（只存名字，避免为凑字段造数据）、`save_trigger_for_table`（自动补齐最小表行——`triggers.table_id` 是 `NOT NULL`） |
| **`NavCache` 包装** | `routines` / `put_routines`、`sequences` / `put_sequences`、`triggers` / `put_triggers` |
| **导航接线** | `collect_objects` 的 Routines / Sequences / Triggers 三个分支改为 cache-aside（L1 → L2 → L3，与表 / 视图同构） |
| **L1 接线** | 上述三类 + 例程的「过程 / 函数」双键合并读写（`l1_read_routines` / `l1_write_routines`） |
| **测试** | 4 条 L2 命中测试（「空连接管理器」反证法）+ 2 条触发器所属表往返测试 |
| **顺带修的两个真 bug** | `save_trigger` / `save_sequence` 的 SQL 引用了**不存在的 `last_accessed` 列**（`sequences` / `triggers` 建表时就没这列）——语句一直报 `no such column`，因零调用而被掩盖；接线时才暴露 |
| **有意不做** | 索引 / 约束的 L2 缓存（属性面板实时语义，见 §2.2）；`routine_parameters` 写侧 |

**效果**：展开「例程 / 序列 / 触发器」三类文件夹，从「每次回源库」变为「命中 L2（<5ms）」；
大库上这三类的首次展开仍走实时内省（内容照旧写进缓存供下次用）。

### 6.1 同批的死代码清理（2026-09-19）

| 项 | 规模 | 处置 |
| --- | --- | --- |
| `crates/engine/src/dbi/`（整个目录） | 2124 行 | **删除**；唯一活的 `DuckDBEngine::file_reader_function` 摘为 `duckdb/file_reader.rs`（+2 测试） |
| `DuckDbService::accelerate_query` | 55 行 | **删除**（零调用且依赖 `dbi`） |
| `crates/engine/src/duckdb/extensions.rs` | 570 行 | **删除**（仅自己的测试在用）；扩展清单收敛到 `accel.rs` 一处 |
| L1 缓存四组零调用（`indexes` / `constraints` / `data_source_meta` / `routine_source`） | 8 个方法 + 4 个 key 变体 + 4 个 value 变体 | **删除** |
| 文档同步 | —— | `driver/mod.rs` 与 `engine/README.md` 的分层图改为实际路径；`dependency-strategy.md` 与 `federation-architecture.md` 的 `extensions.rs` / `init_extensions` 引用改指 `accel.rs` |

**净效果**：engine 测试 451 → **441**（删掉 12 个仅测试死代码的用例 + 新增 2 个 `file_reader` 用例），
代码净减约 **2700 行**，而**功能一条没少**（所有外部调用方改一个导入路径即可）。

### 6.2 持久化层零调用清理（2026-09-19）

`persistence/metadata_cache.rs` 单文件 **净减 1636 行**（约 5.6k → 4.0k）。删除的五组：

| 组 | 内容 | 依据 |
| --- | --- | --- |
| **v1 单表接口** | `list_tables` / `list_columns` / `save_table_metadata` / `save_column_metadata` + `TableInfo` / `ColumnInfo` | 004 迁移的规范化表已取代 `metadata` 单表 |
| **V7 增量同步**（整块） | `calculate_object_hash` / `incremental_sync` / `detect_changes` / 快照与变更操作那套 + `ChangeDetectionResult` / `SyncOperation` / `SyncSnapshot` | `core-design-current.md` 已记「增量同步有意不补」 |
| **V6 同步状态与任务队列** | `update_sync_status` / `get_sync_status` / `is_syncing` / `cancel_sync` / `enqueue_sync_task(s)` / `get_next_sync_task` / `claim_sync_task` / `complete_sync_task` / `get_pending_task_count` / `enqueue_indexing_tasks` + `SyncStatusInfo` / `SyncTaskInput` / `SyncTaskInfo` | 同一批（状态表与任务表都没有写入方之外的消费者） |
| **压缩** | `compress_data` / `decompress_data` / `is_compressed` / `with_compression` / `compression_threshold` 字段（**以及 `flate2` 依赖**） | `compressed_metadata` 表那套零调用 |
| **杂项** | `log_sync` / `build_metadata_index` / `save_index_entries_internal` / `get_cache_stats` / `get_last_sync_time` / `CacheStats`（persistence 版） | 内部互调链的根零调用 |

**保留的**：`save_index_entries_batch`（被活的 `rebuild_schema_index` 用）、`get_connection`（迁移与测试路径用）、
`clear_metadata`、索引 / 搜索 / 分页 / 预热那批（全部有生产消费者）。

**教训（值得单独记一笔）**：这次有一条**误删**——`get_connection` 与压缩方法相邻，被一起删掉，靠**测试编译失败**才发现
（`cargo check` 不会报，因为它是 `pub`）。按行号批量删除时，**边界必须从文件里读出来**（不能凭 grep 的行号推断），
且**删完立刻跑测试**（而不只是 `check`）。

---

## 7. 已知缺口（权威清单）

| # | 级别 | 缺口 | 影响 | 建议 |
| --- | --- | --- | --- | --- |
| 1 | ⚪ | ~~`dbi` 层 2100 行死代码~~ + ~~扩展清单三套~~ | —— | ✅ **已处置（2026-09-19）**：`dbi/` 与 `duckdb/extensions.rs` 删除，`file_reader` 摘出，清单收敛到 `accel.rs` |
| 2 | ⚪ | ~~L1 的 `indexes` / `constraints` / `data_source_meta` / `routine_source` 四组零调用~~ | —— | ✅ **已处置（2026-09-19）**：四组方法连同 key 变体一并删除 |
| 3 | ⚪ | ~~`persistence` 的 v1 旧接口与 V7 同步那批零调用~~ | —— | ✅ **已处置（2026-09-19）**：见 §6.2，单文件净减 1636 行 |
| 4 | 🟡 | `duckdb/plugin.rs`（`PluginManager` / `PluginConnection` / `PluginPermissionLevel`）同样只被自己的测试用 | 与刚删的两处同类 | 判断与前两处不同：它是 M9 插件（三期）的接口预演，**删了要重设计**。建议：要么标注「未接线，M9 立项时重审」，要么随 M9 一并处置——**别当成现成能力用** |
| 5 | ⚪ | `federation/legacy.rs` 的 `FederationManager` 同为零调用 | 已在其模块文档记为待退役 | 维持原计划：`session.rs` 覆盖四类源后一并退役（不静默删） |
| 6 | ⚪ | `routine_parameters` 只有读侧接进 `list_routines`，写侧无人调 | 例程参数永不落盘（读时为空 vec） | 属性面板若要显示参数签名，接线时补上写侧。**注**：驱动层当前**没有**提供参数的接口（`MetadataBrowser` 只有 `get_table_detail` 带列），所以这不是「接线」而是「新增能力」——等属性面板真要展示签名时再做 |
| 7 | ⚪ | ~~缓存写侧用 `let _ =` 吞错~~ | —— | ✅ **已处置（2026-09-19）**：`NavCache` 的六处写侧（schema / 对象 / 视图 / 列 / 例程 / 序列 / 触发器）全改为 `tracing::warn!` 留痕（与既有的 `prune_schema` / `rebuild_index` 同一风格） |
| 8 | ⚪ | ~~切换驱动声明的三套定义并存~~（`driver/metadata.rs` 零引用 528 行 + `driver/driver_config.rs` 未编译 500 行） | 读代码的人会把 Rust 声明当成真相，实际界面读的是 `drivers` 表 | ✅ **已处置（2026-09-19）**：两份都删除；声明权威定为**代码**（`registry/descriptors.rs`）+ 启动幂等 upsert（`driver/declaration.rs`），`drivers` 表是读模型——当天先定为「表是唯一真相」，同日决策 ② 落地后改以此为准（台账 `driver-capability-matrix.md` §2/§6、§7 #6/#12） |
| 9 | 🟡 | **`db_type` 字段名承载驱动 id**：`DataSource.db_type` / `ConnectRequest.db_type` / `global_connections.driver` 存的是 `mysql_native`，而注释与下游多处按「数据库族」理解 | 两处静默失效已修（SSL 参数、DuckDB Secret 类型）；剩余语义债：字段名与文档口径不一致、按族匹配的新代码还会踩 | 已收敛：SSL 改为**按驱动分派**（`url_params::append_ssl_params`）、族解析收敛到 `driver_store::get_type_id` / `driver_catalog::type_id_of` / `secret_integration::secret_type_of`；**URL 表达不了的 TLS 配置**（证书路径 / 校验意图）走结构化 `connection::config::TlsRequest` → `DriverConnectionConfig.tls`（唯一派生点 `connection_service::tls_request_of`）；**改名留给 beta2**（涉及迁移与全链路） |
| 10 | 🟡 | **驱动 id 被当 scheme 用**：`connection::url::build_connection_url` 直接拿 `db_type` 拼 `{driver}://`，而 `mysql_async` / `tokio-postgres` 只认自己的 scheme | 选 Official 驱动保存后，导航点「连接」会拿 `mysql_native://…` 去建连（驱动当场报 scheme 错） | ✅ **已处置 + 已真机验收（2026-09-19）**：建连前归一（`factory::{mysql_native_url, postgres_native_url}` + `url_params::normalize_url_scheme`）；真机（192.168.3.138）MySQL / PG 双驱动连上并执行查询，见 `official_driver_real.rs` |

---

## 8. 实现位置映射

| 内容 | 落点 |
| --- | --- |
| L1 缓存 | `crates/engine/src/cache/metadata_cache.rs` |
| L2 读写（规范化表） | `crates/engine/src/persistence/metadata_cache.rs` |
| L2 包装（导航域） | `crates/database/src/cache.rs`（`NavCache`） |
| 导航 cache-aside | `crates/database/src/navigator_service.rs`（`collect_objects` / `load_columns` / `index_page`） |
| 元数据唯一闸门 | `crates/database/src/metadata_service.rs` |
| 属性面板（**有意实时**） | `crates/database/src/property_panel.rs` |
| 连接池（每缓存文件一次固定开销） | `crates/engine/src/persistence/metadata_cache_pool.rs` |
| 文件读取映射（从已删的 `dbi` 摘出） | `crates/engine/src/duckdb/file_reader.rs` |
| 扩展清单（唯一一处） | `crates/engine/src/duckdb/accel.rs` |
