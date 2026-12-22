# 分析引擎（Analytics Engine）设计档案

> 状态：**现状梳理稿**（2026-12-20，基于 `main` 工作区代码只读调查）。
> 口径：只写代码可回链的事实；每条结论标注证据位置与等级（confirmed / inferred / unknown）。
> 证据等级：
> - **confirmed**：源码直接表达，可按 `文件:符号` 回查；
> - **inferred**：由相邻实现与注释推断，代码未直接断言；
> - **unknown**：代码未闭合，列入 §10 待补充。
>
> 关联文档：
> - 实例与会话边界：`docs/architecture/database/analysis-instance-sessions.md`（部分口径滞后，见 §9）
> - 加源交付记录：`docs/architecture/layout/add-source-delivery-plan.md`（§8 v2/v3）
> - 状态栏引擎：`docs/architecture/ui/status-bar-analysis-engine.md`
> - 联邦内核：`docs/architecture/federation/`

---

## 1. 一句话定位

**分析引擎 = 进程内唯一的 DuckDB 分析实例**，承载项目分析库（`analytics`）与临时结果内存库（`memory`）；
SQL 编辑器切到「本地加速 / 联邦」通道时，实际执行引擎就是这台实例。

**数据对象面板**不是第二套目录模型，而是**这台实例目录事实的递归画像投影**——与左侧数据导航栏同一套递归目录树画法，分段标题常驻，段内递归展开、懒加载。

| # | 结论 | 等级 | 证据 |
| --- | --- | --- | --- |
| 1.1 | 进程内只有一台分析实例（单例） | confirmed | `crates/engine/src/duckdb/instance.rs` `AnalysisInstance`；`instance::current()` / `drop_instance()` |
| 1.2 | 加速 / 联邦通道在实例上开会话执行；源库档不走分析通道 | confirmed | `crates/app/src/editor_ports/analysis.rs` `execute()`（`Source` 直接报错分流） |
| 1.3 | 面板是实例目录的分离投影，不携带业务可用性判定 | confirmed | `crates/workbench/src/components/data_objects/mod.rs` `Object` 注释（行 65–92） |

---

## 2. 实例模型（根 catalog / memory / rds_tmp / 会话）

### 2.1 根连接形态（2026-12-10 口径）

```text
有项目：
  <项目>/.RSmeta/analytics.duckdb   ← 根（main，catalog 名 = 文件名主干 analytics）【实例本体】
  └── memory                        ← ATTACH ':memory:' AS memory（临时结果，不落盘）
      └── rds_tmp                   ← 实例级共享临时结果 schema（全限定 memory.rds_tmp）

无项目：
  内存根（open_in_memory），catalog 自身就叫 memory。
```

| # | 结论 | 等级 | 证据 |
| --- | --- | --- | --- |
| 2.1.1 | 有项目时根直接就是项目分析库文件，**不是**「内存根 + ATTACH 项目库」 | confirmed | `crates/shared/src/duckdb_root.rs` 模块头（行 7–16）、`open()` 行 153–176；单测 `root_is_the_project_file_and_memory_is_attached` |
| 2.1.2 | `analytics` 是本体 catalog；`memory` 是显式 `ATTACH ':memory:' AS memory` 出来的 | confirmed | `duckdb_root.rs` `attach_memory()` 行 267–270；常量 `PROJECT_ALIAS="analytics"` / `MEMORY_ALIAS="memory"` 行 41–44 |
| 2.1.3 | 无项目时为内存根，catalog 名即 `memory`，不再重复挂同名别名 | confirmed | `duckdb_root.rs` `open_memory()` 行 183–192；单测 `no_project_is_an_in_memory_root_with_the_memory_alias` |
| 2.1.4 | 全局分析库 `rds_global` 已退役，根上不再挂第二个文件底座 | confirmed | `duckdb_root.rs` 行 18–20；`instance.rs` 行 1452 注释；单测行 363–364 |
| 2.1.5 | `rds_tmp` 是实例级共享临时区；`TEMP` 表是会话级、跨会话不可见 | confirmed | `instance.rs` `SHARED_TEMP_SCHEMA="rds_tmp"` 行 41；会话边界用例 `temp_tables_stay_inside_one_session` |

### 2.2 连接与并发车道

| # | 结论 | 等级 | 证据 |
| --- | --- | --- | --- |
| 2.2.1 | 一条控制连接（挂底座 / 维护 rds_tmp / 建会话，不承载用户查询）+ N 条会话连接（`try_clone` 克隆，catalog 共享、`TEMP` 独占） | confirmed | `instance.rs` `AnalysisInstance` 行 180；会话 `open_session()` 行 576 起 |
| 2.2.2 | 单写者车道（读不排队）；每句超时由看门狗中断**本会话**，不拖垮整实例 | confirmed | `instance.rs` `write_lane` / `run_with_timeout` / `spawn_watchdog`；`analysis-instance-sessions.md` §3 |
| 2.2.3 | catalog 与持久表跨会话可见；会话之间不自动感知（A 写持久表，B 刷新后才出现） | confirmed | 用例 `persistent_tables_are_shared_across_sessions`；`analysis-instance-sessions.md` §2 |
| 2.2.4 | 换项目 = 换根：文件根不能就地 DETACH，必须先拆实例与持有者、丢旧根开新根 | confirmed | `duckdb_root.rs` 行 22–26；`instance.rs` `refresh_bases()` 行 522–528 |

### 2.3 会话与主源路径

| # | 结论 | 等级 | 证据 |
| --- | --- | --- | --- |
| 2.3.1 | 每个 SQL 编辑器对应一条会话；关掉编辑器会话回收，`TEMP` 随之消失 | confirmed | `analysis-instance-sessions.md` §2；`instance.rs` 会话注册表 |
| 2.3.2 | 切主源 `USE <源>` 必须同时把 `rds_tmp` 钉回 `search_path`（全限定 `memory.rds_tmp`），否则临时结果在只读源上解析不到 | confirmed | `instance.rs` `use_catalog()` 行 1689–1704；回归用例 `switching_catalog_keeps_shared_temps_visible` |
| 2.3.3 | 卸载主源后会话默认路径退回 `memory`，挂载记录同步清行 | confirmed | `instance.rs` `unmount_conn()` 行 906–977；用例 `unmounting_a_primary_source_falls_back_to_memory` |

---

## 3. 挂载与源模型（ATTACH / DETACH / 登记）

### 3.1 源登记（`analysis_sources` 表，项目库 SQLite）

| # | 结论 | 等级 | 证据 |
| --- | --- | --- | --- |
| 3.1.1 | 源种类 `AnalysisSourceKind`：`Conn`（既有连接，凭据由连接体系持有）/ `DbFile`（数据库文件，路径放 `path`） | confirmed | `crates/store/src/persistence/analysis_sources.rs` 行 167–175 |
| 3.1.2 | 挂载方式 `AnalysisMountKind`：`Federation`（联邦直查，别名自由）/ `Accel`（本地加速，别名固定 `rds_src`，冲突即失败）/ `AttachFile`（库文件挂载，别名自由） | confirmed | 同文件行 198–209；`alias_is_free()` 行 242–244 |
| 3.1.3 | 登记表字段：`id / kind / connection_id / path / alias / mount_kind / secret_enc`；别名唯一索引（accel 单独一份） | confirmed | 同文件行 249–260；建表 SQL 行 266–285 |
| 3.1.4 | 凭据持久化：勾选「记住凭据」不再写 DuckDB Secret，而是把整条地址 JSON `{driver,url}` 用 `shared::crypto` 加密写 `secret_enc`；挂载先走连接记录，解析失败再解密回落 | confirmed | `add-source-delivery-plan.md` §8.4.3；`analysis_sources.rs` `secret_for_connection()` 行 85–98 |
| 3.1.5 | 主源意图单行表 `analysis_primary`（进程缓存 `primary_alias_cached()`） | confirmed | `analysis_sources.rs` 行 12–15、145–156、287–289 |

### 3.2 挂载 / 卸载引擎路径

| # | 结论 | 等级 | 证据 |
| --- | --- | --- | --- |
| 3.2.1 | 面板挂载 / 卸载对齐既有引擎路径，**不另造挂载链路**：挂载 = `ensure_on_instance` / `mount_sources`；卸载 = `DETACH <alias>` | confirmed | 面板模块注释 `data_objects_tab.rs` 行 13–14；引擎 `instance.rs` `attach_source()` / `unmount_conn()` |
| 3.2.2 | ATTACH 是实例级事实，挂一次所有会话可见；卸载前先查持有者（catalog_holders），有文档会话持有则拒绝卸载并点名 | confirmed | `instance.rs` 行 818、906–910、924 |
| 3.2.3 | 网络库源凭据只在分析通道宿主装配处解密；引擎不解密、不读连接库 | confirmed | `app/src/editor_ports/analysis.rs` 模块头行 4–8；`runtime_connection()` 行 321–352（活连接 → 保存记录两级回落） |
| 3.2.4 | 库文件挂载：`.duckdb` 内核原生；`.sqlite/.sqlite3/.db` 走 `TYPE sqlite`（扩展授权 / 安装由引擎 `ensure_extension` 负责） | confirmed | `analysis.rs` `file_source_records()` 行 246–251；`file_db_type()` 行 295–309 |
| 3.2.5 | 未挂载候选 = 登记过但当前实例未挂的连接 / 库文件；与已挂载源同层展示，挂载事实只作 `mounted` 节点标记 | confirmed | `data_objects/mod.rs` `Object.mounted` 行 80–82；`ConnRow` 登记行（见 §10 #18） |

---

## 4. 数据对象面板 = 实例目录画像

### 4.1 四段结构（固定顺序，唯一权威）

| 段 | 标题 | 范围 | 层级 | 证据 |
| --- | --- | --- | --- | --- |
| `Source` | 源 | 实例本体 `analytics` + 外部 ATTACH catalog（网络库 / 库文件）；含已挂载节点与未挂载候选（登记连接 / 登记库文件） | catalog → schema → 表 | `Group::Source` 行 35–37；`ALL` 行 53 |
| `Table` | 表 | `memory.rds_tmp` 下的临时表（结果集 / 载入副本） | schema → 表 | `Group::Table` 行 38 |
| `File` | 文件 | 文件源 schema 下的视图 / 物化表（内置 `project` / `global` 与用户 `src_*` 同一套） | 文件源节点 → 表 / 视图 → 列 | `Group::File` 行 40–41 |
| `Cloud` | 云 | 远端 / 云上数据源接入位；当前仅占位「后期支持」 | 占位叶子 | `Group::Cloud` 行 42–43 |

### 4.2 树模型与取数口径

| # | 结论 | 等级 | 证据 |
| --- | --- | --- | --- |
| 4.2.1 | 递归 `Node.children`，与导航栏 `NavNode` 同构；本地三层内联 `loaded=true`，远端连接 / 联邦源先挂待加载标记，后台列举回执回填 | confirmed | `data_objects/mod.rs` `Node` 行 115–139；面板 `source_kids_jobs` 通道 |
| 4.2.2 | 取数在事件路径（构造 / 刷新）跑一次写进缓存，渲染只读；`collect` 内含读盘 / 查库，不进 render 帧 | confirmed | `data_objects_tab.rs` 行 4–7、`refresh()` 行 124–148 |
| 4.2.3 | 事实源两侧都读：登记表（意图）× 会话实例 `information_schema`（事实）；读失败把原话带上去，不装成「源没了」 | confirmed | `data_objects/mod.rs` 文件源段行 1750–1761 |
| 4.2.4 | 面板留一份扁平清单 `Shared::data_objects` 供右栏 / 属性面板等既有消费方读取；递归树是主画法 | confirmed | `data_objects_tab.rs` 行 6–7、136–139 |
| 4.2.5 | 搜索按名字命中，命中的祖先保留展开上下文；段头常驻（空段也占位），计数从树清点叶子 | confirmed | `data_objects_tab.rs` 行 387、835–855 |

### 4.3 面板工具栏现状

| # | 结论 | 等级 | 证据 |
| --- | --- | --- | --- |
| 4.3.1 | 工具栏：左侧搜索框（`Input`，无边框填充底），右侧「加源」ghost 按钮 + 口径提示按钮 | confirmed | `data_objects_tab.rs` 行 772–825 |
| 4.3.2 | 「加源」打开独立窗口向导（四 / 五步：登记页 → 类型 → 配置 → 探测 / 映射 → 预检 → 执行） | confirmed | `components/add_source/window.rs`；`add-source-delivery-plan.md` §8.4.13–8.4.22 |
| 4.3.3 | 面板工具栏常驻「密钥管理」按钮，管理项目库 `analysis_credentials` 表：数据库凭据（给 ATTACH 用）+ 云凭据（按 scope 自动生效）；类型清单来自 `secret_profile::known_kinds()`，云/库分类由 `is_cloud()` 判定 | confirmed（表与分类）/ 决策（面板常驻入口） | `crates/store/src/persistence/credentials.rs` 建表 SQL 行 132–146；`registry_host.rs` `open_cred_picker()` 行 206–229；面板入口待接（§10 #4） |

### 4.4 文件段（内置源 + 用户文件源）

| # | 结论 | 等级 | 证据 |
| --- | --- | --- | --- |
| 4.4.1 | 内置文件源两个：`project`（项目文件资产，表名 `P_` 前缀）/ `global`（全局表资产，表名 `G_` 前缀）；schema 是保留字，未登记也出现在文件层 | confirmed | `add-source-delivery-plan.md` §8.3、§8.4.1；`data_objects/mod.rs` 行 1762–1792 |
| 4.4.2 | 所有文件源默认卸载（内置也一样），打开项目只出「未挂载」行；挂载 = 按当前范围 `CREATE OR REPLACE VIEW` 重建，卸载 = `DROP SCHEMA`，都不写登记 | confirmed | §8.3、§8.4.1 |
| 4.4.3 | 文件源产物落点在 `memory` 的 `src_<slug>`（会话对象，退出即失）；登记表存 `sql_text`，重开项目默认卸载、点挂载执行重建 | confirmed | §8.1 v1→v2 差异表；§8.4.2 |
| 4.4.4 | 内置源范围档：`project` 三档（最新版 / 全部版本 / 合并一表）；`global` 两档（最新版 / 合并一表，历史版本走 manifest 暂未接） | confirmed | §8.4.5、§8.4.10 |
| 4.4.5 | 资产增删 / 新版本经指纹泵去抖通知；内置 `project` 已挂载时只提示「视图还是旧的」，不自动重挂 | confirmed | §8.4.11 |

---

## 5. 编辑器执行通道

### 5.1 通道枚举与门控

| # | 结论 | 等级 | 证据 |
| --- | --- | --- | --- |
| 5.1.1 | 三档：`Source`（源库直查，驱动端口）/ `Accelerated`（本地加速）/ `Federated`（联邦） | confirmed | `engine::analysis::channel::AnalysisChannel`；`editor_model::channel::ExecChannel`；`analysis.rs` 行 94–103 |
| 5.1.2 | 加速档门控三处事实：① 文档绑定一条连接；② 该连接登记成 `Accel` 档；③ 驱动 `local_accel_support()` 通过（Oracle 类只能做联邦源） | confirmed | `app/src/editor_ports/channels.rs` `accelerated_of()` 行 65–87 |
| 5.1.3 | 联邦档门控：可用源 ≥ 1（登记过的 ∪ 本文档绑定，去重） | confirmed | `channels.rs` `federated_of()` 行 89–96 |
| 5.1.4 | 取联邦源记录：登记连接 ∪ 文档绑定；取不到运行时连接串的连接跳过并点名（`notes`），不拖垮整份清单 | confirmed | `analysis.rs` `federated_records()` 行 200–235 |

### 5.2 执行面装配

| # | 结论 | 等级 | 证据 |
| --- | --- | --- | --- |
| 5.2.1 | 分析通道独立 runtime（2 worker，`rds-editor-analysis-rt`）；`AnalysisGateway::run` 同步契约，内部 spawn 阻塞等结果 | confirmed | `analysis.rs` `WorkbenchAnalysis` 行 37–59、61–85 |
| 5.2.2 | 加速档：一条连接 → 一条 `AccelSource` → 实例按文档取会话；联邦档：计划 → `MountSpec`（网络库 / sqlite 文件 / duckdb 文件）→ `plan_for()` 组计划 → `open_with_owner` 开会话 | confirmed | `analysis.rs` `open_accelerated()` 行 134–141；`open_federated()` 行 144–194 |
| 5.2.3 | 失败就是失败：取连接串 / 拼计划 / 开会话 / 执行任一环节失败回明确原因，**不回落源库档** | confirmed | `analysis.rs` 模块头行 12–13；`execute()` 行 104–119 |
| 5.2.4 | 分析通道不支持续取（`after_row`）：会话一次取回全部结果，续取请求如实拒绝 | confirmed | `analysis.rs` 行 65–70 |
| 5.2.5 | 联邦最后一公里：DuckDB 只会说 `Catalog "x" does not exist`，把挂载失败原话缀上去（仅联邦档） | confirmed | `analysis.rs` 行 106–117；`explain_federation_error` |

---

## 6. 状态栏两条线：能力策略 / 资源详情

| # | 结论 | 等级 | 证据 |
| --- | --- | --- | --- |
| 6.1 | **能力策略** = 引擎扩展的唯一管理面：状态栏「能力」chip 四态（`能力 ?` / `能力 · N 处偏差` / `能力 {ready}/{abilities}`），点击进独立窗口（清单 + 详情 + 策略 + 连接策略） | confirmed | `components/engine_capabilities.rs` 行 1–19、`chip_text()` 行 52–60 |
| 6.2 | **资源详情** = 分析引擎健康度面板：后台轮询 `EngineSnapshot`（连接数 / 内存 / 临时表 / 会话列表），渲染只读快照；写限制走 `settings::SettingsService`，面板自己不发 SQL | confirmed | `components/engine_health/view.rs` 行 1–10、`probe_once()` 行 40–50；`status-bar-analysis-engine.md` §4 |
| 6.3 | 扩展加载只认项目 `engine_extensions.policy`；字节在系统目录共一份；打开项目不联网，缺字节的那一格记日志不阻塞实例 | confirmed | `instance.rs` 行 426–439；`extensions::load_by_engine_policy` |

---

## 7. 导航栏与面板的关系（同构，非两套模型）

| # | 结论 | 等级 | 证据 |
| --- | --- | --- | --- |
| 7.1 | 面板行本体与导航栏对齐：缩进 `pl(rems(indent_rem(...)))`、行高 `NAV_ROW_TREE`、标题 `text_xs`、副标同行内联弱色省略号、图标 `size_3p5` | confirmed | 本轮对齐记录；`crates/workbench_shell/src/tree.rs` / `ui.rs` 尺寸常量 |
| 7.2 | 导航栏是连接（外部源）的树；面板是分析实例目录的树。两者节点形态同构（Section / Catalog / Schema / Table / FileSource / File），不共享选中态与连接级动作（重命名 / 拖拽 / 2px 激活条） | inferred | 面板当前无单行选中态；`Shared.selected` 属导航连接选择器（见 §10 #选中态） |
| 7.3 | 导航栏中标识为「本地加速」的连接（标识来自连接属性，§10.5），经登记进入分析实例挂载清单；面板源段按实例 `mounted_conns()` 与会话挂载快照回显 | inferred（标识→登记链路）/ 决策（标识来源） | `data_objects/mod.rs` `accel_sources` 行 1856–1877、`session_sources` 行 1806–1851；连接属性字段落点待核 |

---

## 8. 关键边界与不变量

1. **单实例**：进程内一台 `AnalysisInstance`；源库档不进实例。
2. **根即本体**：项目文件 `analytics.duckdb` 是根 catalog；`memory` 是 ATTACH 出来的临时库；`rds_global` 退役。
3. **目录即画像**：面板只投影实例目录事实，不叠加可用性 / 选用 / 状态文案；挂载事实仅作 `mounted` 标记。
4. **挂载对齐引擎路径**：挂载走 `ensure_on_instance` / `mount_sources`，卸载走 `DETACH <alias>`，不另造链路。
5. **凭据不出引擎**：连接 id → 运行时连接串只在分析通道宿主装配处解密；引擎不解密、不读连接库。
6. **失败不回落**：分析通道任何一环失败如实报错，不静默退回源库档。
7. **会话边界**：`TEMP` 表会话级不可见；持久表实例级共享；切主源必须钉回 `rds_tmp`。
8. **文件源会话化**：文件源产物落 `memory` 的 `src_*`，退出即失；内置 `project` / `global` 默认卸载，挂载 = 重建视图。
9. **写并发**：单写者车道；超时中断本会话；DDL / CTAS 走克隆连接，不抢全局锁。
10. **云段占位**：`Cloud` 段当前只有「后期支持」叶子，不是真实目录对象，不计入叶子总数。

---

## 9. 已滞后 / 需同步的既有文档与注释

| # | 位置 | 滞后内容 | 建议 |
| --- | --- | --- | --- |
| 9.1 | `instance.rs` 模块头行 5–6 | 仍写「一条内存库（`open_in_memory`），底座 `analytics` / `rds_global` 挂在它上面」 | ✅ 2026-12-21 已改：根即文件（`<项目>/.RSmeta/analytics.duckdb` + `ATTACH ':memory:' AS memory`），`rds_global` 已退役 |
| 9.2 | `analysis-instance-sessions.md` §1 形态图 | 仍画 `analytics` / `rds_global` 挂在内存根上 | ✅ 2026-12-21 已改：形态图去掉 `rds_global`、补退役说明；§4 标注「仍在保留名单防撞名」 |
| 9.3 | `data-objects-invariants.md`、`panels-modules.md` §3 | 仍含旧谓词 / 清理 / 转换器口径 | 待 §10 待定调后一并回写 |
| 9.4 | 全仓注释里的 `tmp_q_` | 结果集表 2026-11 起**去前缀**（`TempTableSource::prefixes()` 的 `Query` = `&[]`），但大量注释仍按 `tmp_q_` 前缀描述表名 | 2026-12-21 已清 engine / result_panel / editor-model / app / shared 的口径源头；workbench 侧注释与测试字面量待下一刀（测试字面量无害，只改说明） |

---

## 10. 口径拍板记录（2026-12-20）

### 10.1 已定调

| # | 议题 | 决策 | 代码落点 / 备注 |
| --- | --- | --- | --- |
| 10.1 | 源层三态叠加（`attach_capable / registered / ability / ability_block` pill） | **全部清除**：扁平成只留 `mounted` 挂载事实；能力 / 登记 / 不可用原因不在行上展示 | 模型 `ConnRow` 字段与面板 pill 分支摘除；对应待办 #18 |
| 10.2 | 面板资产产出菜单（「归档为表资产」`archive_table_asset` / 「存为快照」`archive_file_as_snapshot`） | **先摘除菜单**；服务函数暂留，二次清理 | 对应待办 #19；摘除范围 = 右键菜单项与面板接线，不动资产模型 / 展示 |
| 10.3 | `temp_source_for`（仅自身单测调用） | **直接退役**，连同 `maps_prefixes_to_sources` 单测 | 对应待办 #20 |
| 10.4 | 密钥管理入口 | **面板常驻按钮**，管理项目库 `analysis_credentials` 表（库凭据给 ATTACH 用 + 云凭据按 scope 生效） | 表与分类已存在；面板入口待接，见 §10.2 待澄清 |
| 10.5 | 导航栏「加速」标识来源 | **连接属性**；不是手动标记或向导单独写回 | 面板源段按实例 `mounted_conns()` / 会话挂载快照回显；连接属性字段落点待核 |
| 10.6 | 面板选中态与连接级动作 | **需要**，对齐导航栏已有动作（选中高亮 / 激活条 / 重命名 / 拖拽等） | 具体动作清单见 §10.2 待澄清 |
| 10.7 | 库源自写 SQL | **设计支持**（加源设计里已有）；现状第 3 步库源 SQL 仍是只读预览，可编辑执行通道未落地 | 见 §10.2 待澄清 |
| 10.8 | 云段范围 | 按 DuckDB secret 类型里**非数据库**的对象存储 / 远程目录类划分（`azure / ducklake / gcs / http / huggingface / iceberg / r2 / s3 / aws` 等）；**暂不实现，待考虑中** | 截图：DuckDB secret 类型表；数据库类（mysql/postgres/quack…）归源段，不进云段 |
| 10.10 | 无项目形态 | **不支持分析引擎** | 内存根下不提供分析实例能力；面板 / 入口呈现方式见 §10.2 待澄清 |

### 10.2 仍需澄清

**A. 内置源三个未接线项（原 #9，用户表示未理解，先解释）**

内置文件源 `project`（项目文件资产）/ `global`（全局表资产）现状：

1. **改显示名**：服务 `rename(root, schema, display)` 与右键「重命名…」入口已落地（首次改名现建一条登记行）；`global` 历史版本不接。
2. **手改 SQL**：内置源 SQL 由资产清单现算；用户直接改这段映射 SQL 的入口**未接**。脱钩后的归属规则也未定——改完资产再变，是保留用户 SQL、还是提示「资产已变 SQL 未跟随」。
3. **全局历史版本**：`global` 目前只出最新版；历史版本要经 manifest 物化取回，**未接**。

待拍板：这三项本期做哪些？手改 SQL 脱钩后按哪条规则处理（保留 / 提示重建 / 覆盖）？

**B. 密钥管理面板形态**

- 点开后是独立窗口 / 弹窗列出 `analysis_credentials`（增 / 删 / 改、选类型、填 scope、看引用数），还是复用加源向导里的凭据选择器？
- 与设置页「密钥来源」vault（加密档 / 机器绑定 / 主密码）是什么关系：同一摊凭据的两个入口，还是两套独立存储？

**C. 面板选中态动作清单**

- 要从导航栏搬入的具体动作：单行选中高亮 + 2px 激活条、F2 重命名、拖拽到编辑器、复制引用名——哪些进面板？
- 面板源行重命名对应引擎 `DETACH + 重挂`；文件源 / 内置源重命名走登记行改名，两类动作在面板上是否都给右键？

**D. 库源自写 SQL 落地边界**

- 本期是否落地「在分析实例上跑用户 SQL 挂任意源」的通道？
- 护栏：允许的语句类型（只放行 ATTACH / CREATE）、别名规则、凭据边界、失败分类口径。

**E. 无项目时的界面呈现**

- 不支持分析引擎时，面板整体隐藏 / 禁用并给提示，还是保留框架、各段空态提示「无项目不可用」？

**F. 执行顺序**

- 10.1（清三态）/ 10.2（摘菜单）/ 10.3（退役 `temp_source_for`）是否现在就动手改代码？还是先只定稿档案、排期后再做？
