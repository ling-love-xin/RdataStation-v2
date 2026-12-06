# 项目级持久化作用域收敛计划

> 范围：`editor_contexts`（编辑器会话）、连接标签关联、SQL 执行历史
> 依据：2026-12-04 对 `D:\RdataStation\RDS\RdataStation-v2` 的代码核查（逐条带文件行号）
> 状态：**执行中**——刀 1 已落码（store + app 接线，见 §3.1），刀 2/3 待开

## 0. 背景

用户已确认三条边界：

1. **无项目不允许打开数据库连接**（B 方案：项目级能力在无项目时一律禁用）。
2. **SQL 历史"各记各的"**——按执行器连接的归属路由：执行器是全局连接 → 进全局库；其余 → 进项目库。不做跨库共享行，全局行仍带 `project_id` 记来源（是否用它过滤见 §6）。
3. **旧历史数据不要**（`sql_history.json` 停读写，不迁移；标签旧关联直接丢弃）。

现状核查发现三块数据各自站在不同口径上，本计划把它们收敛到统一规则。

## 1. 现状证据

| 数据 | 当前载体 | 身份键 | 隔离方式 | 关键证据 |
|---|---|---|---|---|
| 编辑器会话 | **全局** `global.db` 表 `editor_contexts` | `id` = 文档路径键 | 运行时按绝对路径前缀过滤（内存） | `workbench_context_store.rs:135`（全局池）、`:179`（DDL）、`:360`（upsert）、`:520`（全量读）；`editor_gateway.rs:2016`（注释自认"全局表不分项目"）、`:2019-2043`（前缀过滤；注释记录 2026-12-03 实测 A/B 项目会话互串） |
| 连接标签关联 | **按连接 ID 前缀分流**：`G_`/`conn-` → `global.db`，`P_` → `project.db` | `conn_id` | 无项目维度 | `nav_store.rs:40-50`（`open_org_store` 路由）、`:117-127`（`list_tags`/`set_tags`）；`connection_org_store.rs:73-81`（`open_global`/`open_project`） |
| 标签定义 | 双域：`global.db`（scope=global）+ `project.db`（scope=project） | 标签 id | 双域合并展示 | `nav_store.rs:133-158`（`list_all_tags` 合并两库）、`tag/store.rs:86-102`（`open_global`/`open_project`） |
| SQL 执行历史 | **全局 JSON** `<RDS_HOME>/data/sql_history.json` | 记录 id | 无项目维度，仅按 `connection_id` 过滤 | `history_store.rs:875-880`（路径）、`:345`（全量载入）、`:357-368`（整文件 `File::create` 重写、非原子）、`:26`（全局上限 500 条）、`:382-383`（超限截断）；写入 `sql_service.rs:462-498`；读取 `editor_ports/history.rs:61`、`:222-232` |

补充事实：

- 项目有稳定身份 `ProjectInfo.id`（`project/src/models.rs:94`，`project.json` 为权威源）。
- 装配期拿不到该 id：`Shared.project` 是 `Option<project::ui::OpenProject>`，而 `OpenProject` 只有 `root + name`（`project/src/ui.rs:349-352`）。
- 已有"装配期快照项目根、切项目重装"的现成范式：`editor_install.rs:63-65`（`WorkbenchMeta::with_root(shared.project_root())`）。
- `project.db` 里已存在一张 `sql_history` 表（`store/src/persistence/project_store.rs:298-390`），**零外部调用方**，属死路径。
- 全局库无 `schema_migration` / `schema_version` 表；现有迁移惯例是各 store 的 `ensure_tables` + `ensure_column` 幂等补齐。

## 2. 统一口径（本计划采用）

> **作用域跟数据走，不跟库走**：连接标签、SQL 历史都按"这条数据属于哪个作用域"落库——
> 项目作用域写 `project.db`，全局作用域写 `global.db` 并标来源；会话因要跨"同一文件在两个
> 项目各开一份"而必须一行一份，用 `(project_id, id)` 复合主键。

| 数据 | 目标载体 | 身份 | 说明 |
|---|---|---|---|
| 编辑器会话 | `global.db` 表重建为 `editor_contexts`（复合主键） | `(project_id, id)` | 同一外部文件在两个项目打开互不覆盖 |
| 连接标签关联 | `{项目}/.RSmeta/project.db` 的 `connection_tags` | `(conn_id, tag_id)` | 与分组对齐：全局连接 A 在项目 A/B 可有不同标签 |
| 标签定义 | 维持双域 | 标签 id | 全局词表跨项目复用，项目词表项目私有；只有**关联**下沉到项目 |
| SQL 历史（项目连接） | `{项目}/.RSmeta/project.db` 的 `sql_history`（现成死表） | `(id)`，带 `connection_id` | 执行器是 `P_` 连接 → 各项目各记各的 |
| SQL 历史（全局连接） | `global.db` 新表 `sql_history` | `(project_id, id)`，带 `connection_id` | 执行器是 `G_`/`conn-` 连接 → 进全局，`project_id` 只记来源 |
| 数据库连接（运行时） | — | — | 无项目一律禁止打开（`nav_runtime::connect_entry` 硬门）；「测试连接」不受限 |

被否决的形态及理由：

- **会话/历史全部进项目库**：历史里全局连接那半会随项目删除而丢，与"全局连接是共享资产"冲突。
- **历史全部进全局单表 + `project_id` 过滤**：项目删除后的行要靠软删清理，容量与收藏语义都变复杂；用户已改口为"各记各的"。
- **引用表 / 多项目共享同一行**：跨项目泄漏 SQL 原文与表名；全局容量裁剪会让引用悬空；收藏与删除语义歧义。放弃。

## 3. 刀次拆分

每刀独立 commit、独立验收、独立回滚；`-p` 编译、`-j 1`、不 push。

### 刀 1｜`editor_contexts` 加 `project_id`（修泄漏）

**范围**

- `crates/store/src/persistence/workbench_context_store.rs`
  - 原地改 DDL：`project_id TEXT NOT NULL DEFAULT ''` + `id TEXT NOT NULL`，`PRIMARY KEY (project_id, id)`；
  - `save_editor_context(project_id, …)` upsert 冲突目标 `(project_id, id)`；
  - `load_editor_context` / `load_latest_editor_context` / `load_all_editor_contexts` 全带 `WHERE project_id = ?`；
  - 启动迁移 `migrate_editor_contexts_scope`：~~没有 `project_id` 列的老表 `RENAME` 成 `editor_contexts_legacy_v1` 让位~~ **已撤销**——现在打开旧布局库直接返回错误（"editor_contexts 缺少 project_id：旧版库不再兼容，请删除 global.db 后重开"），不改名、不删表、不动数据。
- `crates/app/src/editor_gateway.rs`
  - 网关持 `project_id: RefCell<String>` 快照 + `set_project_id`；`save_sessions` / `restore_sessions` 传作用域；
  - 删除 `:2019-2043` 的路径前缀过滤（`comparable_path*` 三个函数降为 `#[cfg(test)]` 只留 Windows 路径回归用例）。
- `crates/app/src/editor_ports/session.rs`
  - `load_all(project_id)` / `save(project_id, doc)`；新增 `project_id_of(root)` 直读 `.RSmeta/project.json` 的 `id`（不碰异步项目库）。
- `crates/app/src/editor_install.rs`
  - 装配期 `shared.project_root()` → `project_id_of` → `gateway.set_project_id`（与 `WorkbenchMeta::with_root` 同点位、同生命周期）。
- `crates/app/src/editor_meta_migrate.rs`
  - ~~旧会话一次性导入退场；纯函数 `import_rows` / `project_row` 与测试保留。~~ **已整文件删除**（2026-12-07）：模块生产入口早已是空操作，只剩测试在用；旧版本不兼容，不再保留任何导入代码。

**旧行处理**：不做任何迁移。旧布局库（会话表无 `project_id`）在打开时被**明确拒绝**，错误信息指向根因并建议清库；用户的表与行原样留在磁盘上，不被改名、不被删除。理由：会话恢复是便利数据，不是用户资产；按"猜一个项目"迁移比丢弃更糟，而静默按 `id` 单主键继续跑会互相覆盖，比报错更坏。

**验收**

- 新增测试：两个 `project_id` 各写一条同路径会话，互不覆盖、互不可见。
- `cargo test -p rds-app --test editor_meta --test editor_meta_view`、`cargo test -p rds-store`。
- 手工：项目 A 打开若干标签 → 切项目 B → B 不出现 A 的标签 → 切回 A 恢复。

**风险**：`project.json` 读取失败（项目被手工改坏）→ 退化为 `project_id` 为空，会话不恢复，不报错阻塞启动。

### 刀 2｜连接标签关联下沉到项目库（已落码）

**落地形态**

- `crates/database/src/nav_store.rs`
  - `list_tags` / `set_tags` 改走 `open_org_project(root)`：不论 `G_` / `P_` 前缀，关联都落 `{项目}/.RSmeta/project.db`；
  - `list_all_tags` 只读项目库关联（全局库那份不再参与渲染）；
  - 删掉只为标签路由存在的 `open_org_store`；`open_org_project` 报错文案改为"未打开项目，无法读写分组与连接标签"。
- 无项目：`set_tags` 返回错误（不静默吞编辑），`list_tags` / `list_all_tags` 为空。
- 全局库 `connection_tags`：停写、停读、不删。

**已知限制**：`tag_assign_dialog` 保存失败仍只记日志（既有行为，本轮未改 UI 反馈）；刀 4 的无项目硬门落地后此路径不可达。

**验收（已过）**

- `nav_store` 新增两例：`G_` 连接在项目 A 打「销售」、项目 B 打「供应」互不影响且落项目库；无项目写入报错 / 读取为空。
- `cargo test -p rds-database --lib` → 331 passed；`cargo check -p rds-database -p rds-workbench` → EXIT 0 无 warning。

**语义变更（需写进发布说明）**：升级后第一次打开项目，所有连接标签为空（旧关联不继承）。

### 刀 2.5｜无项目禁止打开数据库连接（已落码）

**落地形态**：`crates/workbench/src/services/nav_runtime.rs` `connect_entry` 第一条语句硬门——`project_path` 为 `None` 直接返回 `"未打开项目，禁止打开数据库连接"`，不再走到取单例 / 组 URL / 起建连线程。

**为什么放最前**：分组 / 标签 / 历史 / 书签都是项目作用域；放在服务初始化之后会被"服务未就绪"这类偶发错误掩盖。

**验收**：`cargo test -p rds-workbench --lib connecting_without_a_project` → 1 passed（不依赖全局单例即可断言）。
**未覆盖**：连接对话框的「测试连接」（`test_entry`）不受此门限制——那是新建前的连通性探测，不产生会话归属。

### 刀 3｜SQL 历史：按执行器连接归属"各记各的"（已落码）

**路由规则**（与 `nav_store` 旧前缀判定同源：连接 ID 前缀即归属）

| 执行器连接 | 落点 | 读取 |
|---|---|---|
| `P_*`（项目库连接） | `{项目}/.RSmeta/project.db` 的 `sql_history`（现成死表，启用并补列） | 当前项目库全部 |
| `G_*` / `conn-*`（全局连接） | `global.db` 新表 `sql_history` | 按 `project_id` 过滤，只出本项目跑的行 |

**实际落码**（与原计划的差异也写在这里，不装扮成同一套）

- 新增 `crates/store/src/persistence/sql_history_store.rs`：
  - `HistoryScope::of_connection` 用 `id_prefix::uses_project_storage` 判归属；认不出的前缀落全局（历史不因脏 ID 丢）。
  - `SqlHistoryStore` 同步 rusqlite：`open_global()` / `open_project(root)` / 表 `sql_history` 统一列集；项目库不写 `project_id`（整库即一个项目），全局库用它记来源。
  - 老项目表（8 列：`id/connection_id/sql_text/execution_time_ms/rows_affected/error_message/is_favorite/created_at`）自动补列；**补列在建索引之前**（否则老表被索引引用会 `no such column`）；文本列按 NULL 容忍读取（老列没有 NOT NULL）。
  - 读侧：`query`（`HistoryFilter` 全维度，关键词 `LIKE` 已转义）/ `query_of_project` / `recent_of_project` / `remove_of_project` / `clear_of_project`。
  - `ScopedHistory`：项目库全部 + 全局库本项目行，合并排序后统一分页；`record` 按归属路由，`clear/remove` 只碰本项目视野。
  - `project_id_of(root)` 读 `{项目}/.RSmeta/project.json` 的 `id`（与 app 侧 `editor_ports::session::project_id_of` 同口径）。
- **偏离计划的一处**：没有给 `WorkbenchSqlGateway` 注入 `HistoryScope` 快照。实际复用了既有的进程级"当前项目"（`rds-store::analysis_sources::{publish_project, clear_project}`，项目开关时已发布/清空），engine 与 app 都按它解析，避免再引一条需要两处手工同步的作用域参数。
- `crates/engine/src/services/sql_service.rs`：`record_history` 走 `ScopedHistory::open_current()` 并 `spawn_blocking`（落库模块明确"不在 tokio 运行时上调用"）；四个历史服务方法改读合并视图。
- `crates/app/src/editor_ports/history.rs`：`WorkbenchHistory::engine()` 五个闭包全切到 `ScopedHistory`，模块头口径说明同步改写。
- `sql_history.json` 停止读写（`history_store` 的 JSON 函数保留实现，暂无调用方）；引擎里 4 个只会读写真实 `global.db` 的旧冒烟测试删除。

**容量**（已按默认落地，可改）：项目库每项目 2000 条；全局库总量 20000 条；按 `created_at_ms` 倒序保留，`is_favorite = 1` 不裁。

**旧数据**：不迁移；`sql_history.json` 文件留原地不删（按"旧数据不要"的拍板）。

**收藏**：存储层已有 `set_favorite` + 裁剪豁免 + 测试；**历史面板的收藏按钮 / 「只看收藏」过滤仍未做**（见 §7）。

**验收（已跑）**

- `cargo test -p rds-store --lib` → 224 passed（含 9 个历史用例：往返/补列/幂等/裁剪保收藏/前缀路由/合并视图/路由落库/清理不误伤）。
- `cargo check -p rds-engine -p rds-app -j 1` → EXIT 0、无 warning。
- `cargo test -p rds-engine --lib services::sql_service` → 36 passed。
- **未做**：手工验收（项目 A/B 互不可见、重启后收藏仍在）——待用户跑 `target\debug\rds-app.exe`。

**风险**：一次执行可能同时写两个库（同一条 SQL 用两条连接跑）——这是"各记各的"的预期，不是重复记录。

### 刀 4｜非草稿箱文件书签落点（已落码）

**病根**：书签只有两个落点——草稿箱文件的集中 sidecar（`.RSmeta/scratchpad/meta/**`）与会话内存。
`WorkbenchMeta::save_doc` 对非草稿箱文件先 `meta.bookmarks.clear()` 再写便携层，`read_portable`
读回也清空 → **项目普通文件（如 `queries/a.sql`）的书签一关就丢**。

**实际落码**

| 层 | 内容 |
|---|---|
| 存储 | 新增 `crates/store/src/persistence/file_bookmark_store.rs`：项目库 `file_bookmarks` 表，主键 = **项目内相对路径**（正斜杠归一），值 = `[{line,label,anchor}]` JSON + `updated_at_ms`；空集合删行、整份覆盖、读取按行号升序 |
| 归属 | 每项目一库（`{项目}/.RSmeta/project.db`），随项目删除；**不进全局库**——书签描述"这份文件的这一行"，文件属项目，项目间同名路径不许串 |
| app | `WorkbenchMeta::bookmark_scope()` 三个落点：草稿箱 → sidecar（不变）；项目内普通文件 → 项目库；项目外文件 → 会话内临时（不落盘，无归属库） |
| 读 | 库里有记录 → 用之；库中无记录 → 用旧 sidecar 的 `bookmarks` 做**一次性迁移**（下次保存入库） |
| 写 | 先写库，再清空便携层书签 → sidecar 不再存普通文件的书签，旧编辑器读到的 `bookmarks` 为空 |
| 并发 | 短命 rusqlite 连接（与 `sql_history_store` 同口径）+ `busy_timeout=5s`（与项目库池一致） |

**与计划的偏离**：计划原写"复用 `(project_id, id)` 复合主键"——实际项目库本身就是单项目，
不需要 `project_id` 列，主键直接是相对路径（少一列、少一处可写错的作用域）。

**验收（已跑）**：`cargo test -p rds-store --lib file_bookmark` → 4 passed；
`cargo test -p rds-app --test editor_meta` → 10 passed（含"落项目库 + 跨实例复现 + 清空删行"
"旧 sidecar 一次性迁移""项目外会话内临时"三例）；`cargo check -p rds-app` EXIT 0。

**未做**
- ~~草稿箱「书签」分组仍只扫草稿箱树，不列项目普通文件的书签~~ → **已落地（2026-12-05）**：
  `ScratchpadStore::scan_bookmarks` 第二段读项目库 `FileBookmarkStore::list_all()`，
  行带 `BookmarkScope::{Scratchpad, Project}`；跳转口径由 `ScratchpadBookmarkRow::hit_file`
  给出（草稿箱行保持模块内相对路径、项目行还原绝对路径），宿主 `open_search_hit` 认绝对路径；
  项目文件书签一变也 `mark_bookmarks_dirty`（新增 `MetaPort::bookmarks_are_listed`）。
  用例：`scan_bookmarks_also_lists_project_files_from_the_bookmark_table`、
  `bookmark_rows_resolve_the_hit_file_by_scope`、`list_all_snapshots_every_file_and_skips_a_corrupt_row`。
- 手工验收（重开工作台后项目文件书签仍在）：待用户跑 `target\debug\rds-app.exe`。

## 4. 迁移与旧数据总表

| 数据 | 旧数据处置 | 可回滚性 |
|---|---|---|
| 编辑器会话 | 不迁移、不改名；旧布局库（无 `project_id`）打开即报错拒绝，数据留在原表 | 数据未动，清库即彻底重来 |
| 标签关联 | 直接丢弃；全局表停写停读、不删 | 全局表未删，可重建 |
| SQL 历史 | 不迁移；`sql_history.json` 停读写、文件保留 | 代码回滚后仍读 JSON（旧数据已停写，按决定丢弃） |

## 5. 验证矩阵

| 项 | 命令 | 通过标准 |
|---|---|---|
| 编译 | `cargo check -p rds-app -p rds-engine -p rds-store -p rds-workbench -p rds-project -p rds-database -p rds-editor-ui -j 1` | EXIT 0、无 warning |
| 单元/集成 | `cargo test -p rds-store -j 1`、`cargo test -p rds-database -j 1`、`cargo test -p rds-app --test editor_meta --test editor_meta_view -j 1`、`cargo test -p rds-engine -j 1` | 全绿 |
| 门禁 | `tools\editor-gates.ps1` ⓪–⑥ | PASS（⑦ 仍会 FAIL 于三处他人文件，非本计划范围） |
| 手工 | 用户自行跑 `target\debug\rds-app.exe` | 两项目会话/历史/标签互不串 |

## 6. 待拍板

1. ~~编辑器会话旧行~~ → 已拍板：丢弃。
2. ~~标签旧关联~~ → 已拍板：丢弃。
3. **历史容量**：已按"每项目 2000 / 全局总量 20000、收藏不裁"落码；要改数字只动 `PROJECT_HISTORY_LIMIT` / `GLOBAL_HISTORY_LIMIT` 两个常量。
4. **全局连接历史行的可见性**：已按"按 `project_id` 过滤（项目内只看自己跑的）"落码；改成全项目共享可见 = 去掉 `ScopedHistory` 里的 `recent_of_project` / `query_of_project` 过滤。
5. ~~`editor_meta_migrate` 旧会话导入~~ → 已拍板：整文件删除（2026-12-07），旧版本不兼容。
6. **`sql_history.json` 文件是否删除**：目前留原地不删（代码已不读不写）；要彻底清掉需要你点头。

## 7. 范围外（登记，不在本计划）

- `workbench_layouts` 死表（`workbench_context_store.rs:297`/`:323`，0 调用方）。
- 历史面板的**收藏 UI**（收藏按钮 + 「只看收藏」过滤）：存储层 `set_favorite` 与裁剪豁免已就位，界面未做。
- 草稿箱「书签」分组是否列出**项目普通文件**的书签（刀 4 已把这类书签落库，但分组仍只扫草稿箱树）。
- `project-data-dictionary.md` 需在前三刀落地后同步更新三张表的归属说明。
