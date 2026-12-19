# 「加源」重设计交付计划与执行记录（数据库源 / 文件源）

**状态：已交付（2026-12-19，`main` 上 13 刀逐刀提交，未 push）。**
交互基准：`docs/architecture/layout/add-source-prototype.html`（原型只定交互）。
口径唯一出处：`docs/architecture/layout/add-source-spec.md`（实现与本文件冲突时以 spec 为准）。
面板铁律：`docs/architecture/layout/data-objects-invariants.md`。

---

## 0. 交付定义（做完是什么样）

1. 数据对象面板工具栏有**「加源」**，打开四步向导：选类型 → 配置 → 预检 SQL → 执行 / 发现。
2. **数据库源**：选一条连接的一个库 → 挂成 catalog（`别名.schema.表` 可查），登记为项目分析源；
   未装对应扩展的连接按能力闸显示「只能查 · 不能挂」，策略闸拒绝时给「启用并继续」。
3. **文件源**：选目录 / 一批文件 / 单个文件 → 按 reader 分组扫描 → 每组选「视图·实时 / 物化表·快照」
   与组形态（合并 / 每文件一表 / 自定义编排）→ 一个源落成**一个 schema** `src_<slug>`，
   里面是 N 张视图或物化表；重开项目仍在；整源移除 = `DROP SCHEMA … CASCADE`。
4. 第三步 SQL 面板显示由当前配置生成的 SQL（全部组都生成），可手改；手改后以编辑器内容为准，
   校验与执行都按编辑内容走。
5. 执行完按 `information_schema` 真实枚举产物并登记，面板源段立刻出现该源节点、可展开到表。
6. 全链路不阻塞 UI（扫描 / 建表在后台线程），失败有可读原因，不静默半成品。

---

## 1. 设计基线（已定，不再讨论）

| # | 决策 | 内容 |
|---|---|---|
| P1 | 文件源落点 | 项目分析库 `<项目>/.RSmeta/analytics.duckdb`，一个源一个 schema `src_<slug>`；**持久**、整建整删；**不引入会话级文件源** |
| P2 | 数据形态 | 视图（默认，零拷贝，源改跟着变）/ 物化表（CTAS 进项目库，体积≈源）；**组粒度**选择 |
| P3 | 类型组 | 按 reader 分：`csv/tsv`、`parquet`、`excel`、`json`、`文本/日志`、`非数据`；**跨组不合并** |
| P4 | 组形态 | `合并成一表`（`union_by_name=true` + `filename`）/ `每文件一表` / `自定义编排`（仅表格组；文本组为「按行展开 / 整文件一行」） |
| P5 | SQL 语义 | 面板内容 = 当前配置的映射 SQL，可手改；校验器只放行 `CREATE SCHEMA` 与 `CREATE [OR REPLACE] VIEW|TABLE`，且目标必须落在 `"src_*"` |
| P6 | 命名 | 显示名自由（可中文）；schema＝`src_<ascii slug>`，表名＝文件 stem 的 ascii slug，冲突加 `_2`；所有标识符双引号、路径单引号转义 |
| P7 | 面板形态 | 文件源＝源段一行（副标「文件源 · N 文件 · M 表」）→ 子节点直接是表/视图（**不再垫 schema 层**）；右键「移除源」「属性」 |
| P8 | 数据库源 | 复用 `mount_network_source` / `ensure_registration` / `rename_catalog`，不新造挂载路径；schema 勾选**只作面板可见性白名单**（DuckDB `ATTACH` 无法按 schema 裁剪） |
| P9 | 明确不做 | 会话级源、跨机路径自动重映射、物化自动刷新、Excel sheet 选择、目录增量追文件 |

**默认动作**：源名默认取目录名 / 文件名（可改），schema 由其派生；物化完成后源文件再变**不主动告警**，
属性里显示「快照时间 / 源文件 mtime」。

---

## 2. 目标架构（已落地）

### 2.1 持久层

`crates/store/migrations/project_meta/045_analysis_file_sources.sql` + `crates/store/src/persistence/analysis_file_sources.rs`：
`FileSourceRow{id, display_name, schema_name, roots_json, options_json, table_count, created_at, updated_at}`，
`ensure_tables / list_in_project / open_in_project / list / find / find_by_schema / insert / update / delete /
taken_schemas / taken_names`；`display_name` 与 `schema_name` 各一条唯一索引。

### 2.2 引擎层 `crates/engine/src/duckdb/file_source/`

| 文件 | 内容 |
|---|---|
| `model.rs` | `GroupKind / Shape / PoolMode / DataForm / SourceFile / Unit / GroupDraft / Draft / PlannedObject / InstalledObject / Issue / IssueLevel / ScanReport / SkippedFile` |
| `scan.rs` | `classify / scan / is_excluded / unmapped_files`，`MAX_NON_DATA_BYTES = 16 MiB` |
| `sql.rs` | `slug / schema_for / table_name_for / quote_ident / quote_path / plan / planned_objects / check / is_source_schema / SCHEMA_PREFIX / pool_union_name` |
| `install.rs` | `install / uninstall / list_objects / list_source_objects / schema_exists / run_sql`（`run_sql` = 手改 SQL 的整源事务执行，空产物算失败并回滚） |

要点：DDL / CTAS 一律走 `with_analysis_connection` 的克隆连接（不抢全局锁，不阻塞用户查询）；
`BEGIN … COMMIT` 整源事务；`CREATE OR REPLACE` 幂等；物化前按 `sum(size)` 估算，超 2 GiB 需显式放行；
`uninstall` = `DROP SCHEMA IF EXISTS "src_x" CASCADE`（`mount_lock` 内）。

### 2.3 SQL 生成口径

csv/parquet/json 用 `read_csv_auto([...])` / `read_parquet([...], union_by_name=true)` / `read_json_auto([...])`，
合并档加 `filename=true`，**显式文件列表不用 glob**（保证可复现）；excel 用 `read_excel_auto('…')`，每文件第一张表，
未装扩展整组阻断；文本用 `read_text([...], columns={filename:'VARCHAR', content:'VARCHAR'})`，
`Lines` 形态 `unnest(string_split(content, chr(10)))`，`Whole` 形态整文件一行；视图与物化同一条 `SELECT`。

### 2.4 服务层与 UI

- `crates/workbench/src/services/file_source_jobs.rs`：`submit_install / submit_install_sql / submit_remove`，
  静态 `OUTCOMES` 回执表 + `take_for(job)` 由前台泵取回。
- `crates/workbench/src/components/add_source/{mod,state,dialog}.rs`：单 Dialog 四步向导，
  builder 每帧重建 → 可变状态放 `Rc<RefCell<Wizard>>`，改完 `Shared::notify_host(cx)`；
  第 2 步文件源 = 根路径选择器 + 递归 + 非数据开关 + 扫描结果表（类型组 × 形态 × 读取方式）+ 二级「自定义编排」Dialog；
  数据库源 = 连接单选（能力闸两段提示）+ catalog 别名 + schema 白名单；
  第 3 步 `TextareaState` 编辑器（文件源可改 / 库源只读 ATTACH 预览）；
  第 4 步后台执行 + 每 200ms 泵回执 + 后台 `list_objects` 真实枚举。
- 面板：`components/data_objects/mod.rs` 事实源 + `panels/data_objects_tab.rs` 文件源行 / 子树 / 右键移除 / 回执泵 / 工具栏「加源」。

---

## 3. 刀序与执行结果（一刀一 commit）

| 刀 | 范围 | 提交 | 结果 |
|---|---|---|---|
| 刀0 | 规格定稿 `add-source-spec.md` | `76f0381b` | 完成 |
| 刀1 | 登记表 + store API（`045`） | `2667a5e2` | 完成，`rds-store` 测试绿 |
| 刀2 | 引擎模型 / SQL 计划与校验 | `ce63d8c8` | 完成 |
| 刀3 | 扫描与预检 | `21e78200` | 完成 |
| 刀4 | 安装 / 卸载 / 清点 | `7eed505f` | 完成（含事务回滚用例） |
| 刀5 | 服务层后台通道 | `59da53be` | 完成 |
| 刀6 | 面板接线（源行 + 子表 + 移除） | `ef367e14` | 完成 |
| 刀7 | 向导外壳 + 第 1 步 | `ca4b80c1` | 完成 |
| 刀8 | 文件源第 2 步（来源 / 扫描 / 形态 / 估算） | `0bbc649c` | 完成 |
| 刀9 | 自定义编排二级弹窗 | `8ffbbb08` | 完成（7 files / +1094 / −41） |
| 刀10 | 数据库源第 2 步 | `702f7321` | 完成（2 files / +345 / −24） |
| 刀11 | SQL 面板 + 执行 + 发现登记 | `55a14203` | 完成（8 files / +981 / −40） |
| 刀12 | 退役旧链路 + 文档定稿 | `e067b414` | 完成（4 files / +45 / −301） |

### 与最初计划的偏差（已按实际落法收敛）

1. **分支**：计划写「开发走 `feat/add-source`，验完合 main」；执行期按用户口径**直接在 `main` 逐刀提交**，未开分支、未 push。
2. **文件拆分**：计划里的 `file_step.rs / compose.rs / db_step.rs / sql_step.rs` 未拆成独立文件，
   全部落在 `add_source/dialog.rs` + `state.rs`（同一状态机、同一 Dialog 栈，拆文件会切碎每帧重建的 builder）。
3. **自定义编排**：计划写「优先同 Dialog 二级页面」；实际验证 `open_dialog` 叠层可用，按原型做成**真二级 Dialog**。
4. **策略闸**：数据库源不硬拒，改为「拒绝 → 弹『启用并继续』→ 用户确认后再挂」。
5. **手改 SQL**：「从配置重新生成」**直接覆盖**，不做二次确认（spec §5 已按实现改写）。

---

## 4. 验证

- `cargo check -p rds-workbench --all-targets -j 4` → 0 error / 0 warning。
- `cargo test -p rds-workbench --lib` → 365 passed / 0 failed；`add_source` 17 条、`file_source_jobs` 7 条全过。
- `cargo test -p rds-engine --lib` → 34 passed（`file_source` 纯函数与安装用例）。
- 引擎真机（DuckDB 2.0.1）：多路径 `read_csv_auto + union_by_name + filename`、`read_text(... columns=)`、
  `CREATE SCHEMA` / CTAS 事务回滚、`DROP SCHEMA ... CASCADE`、`ATTACH` 别名冲突。

### 手工回归清单（发版前逐条走）

1. 加源 → 文件源 → 选测试目录 → 扫描分组对。
2. csv 组合并 → 执行 → 源段出现源节点，展开有 1 张表，`SELECT count(*)` 通。
3. 同源改「每文件一表」重建 → 表数变化，旧对象不残留。
4. 物化一组 → 查体积变化；改源文件 → 视图组跟着变、物化组不变。
5. 移除源 → 节点消失、`duckdb_schemas()` 无 `src_*`。
6. 重开项目 → 源还在、可查。
7. 数据库源挂一条 mysql/pg → 别名可查；Oracle 显示「只能查」。
8. 断链：把源目录改名 → 面板标「源路径不可达」，不崩。

---

## 5. 风险与对策（留存）

| 风险 | 对策 |
|---|---|
| `ATTACH` 不能按 schema 裁剪（P8） | 勾选只作面板白名单；需要物理隔离时二期做「按 schema 建代理视图」 |
| 物化把项目库撑大 | 建前估算 + 阈值二次确认；属性里显示每表体积 |
| 扫描大目录慢 | 默认快速档（`DESCRIBE` + 文件大小），行数超阈值显示「未统计」，全程后台 |
| 绝对路径跨机器 | 视图里就是绝对路径；面板做断链标记，不做自动重映射 |
| 与用户查询抢锁 | DDL / CTAS 走 `with_analysis_connection` 克隆连接；`INSTALL` 才进 `mount_lock` |
| 误删 | 移除源二次确认（写明「将删除 N 张表/视图，源文件不动」） |

---

## 6. 本期不做

会话级文件源、物化自动刷新 / 定时快照、Excel 多 sheet 选择、CSV 编码 / 分隔符手调、
目录增量追文件、数据库源按 schema 物理裁剪。

---

## 7. 变更记录

- 2026-12-19：刀 0–12 全部落地并逐刀提交；旧加源链路（`LoadScope` / `open_load_*` / `confirm` /
  `mark_connections`）退役；`data-objects-invariants.md` 第 5 / 6 / 7 / 41 / 42 条按新口径定稿。
- 2026-12-19：本文件与交互原型 `add-source-prototype.html` 从 `docs/analysis/`（gitignore 过程资料）
  移入 `docs/architecture/layout/` 入库，作为交付记录长期保留。

---

## 8. v2 重做（2026-12-19 二次口径，进行中）

> v1（§1–§7 与刀 0–12）在**落点**上被推翻：文件源不再写项目分析库，一切对象回 `memory`。
> 校验 / 扫描 / 编排 / 面板骨架这些可复用；变的是「建在哪、何时存在、怎么回来」。
> 口径见 `add-source-spec.md` v2。

### 8.1 v1 → v2 差异

| 维度 | v1（已落地） | v2（待落地） |
|---|---|---|
| 文件源落点 | 项目 `analytics.duckdb` 的 `src_<slug>`（持久） | `memory` 的 `src_<slug>`（会话对象，退出即失） |
| 文件源登记 | schema + roots + options + `table_count` | 再加 `sql_text`（挂载时执行的那段） |
| 生命周期 | 建好就在，移除才没 | 重开项目 **默认卸载**，点挂载执行 `sql_text` 重建 |
| 物化表 | 进项目库，持久 | 进 `memory`，退出即失；挂载时问「是否重建」 |
| 库源凭据 | 登记行 + 项目目录凭据 | 持久化 = `PERSISTENT SECRET` + 登记行；会话级 = 内存 secret、不登记 |
| 库源 SQL | 第 3 步只读预览 | 可编辑并直接执行（支持挂导航里没有的连接） |
| 语句校验 | 白名单（只放行 CREATE SCHEMA/VIEW/TABLE） | 撤掉；只保留「按本 schema 对账 + 整源事务回滚」 |
| 面板归层 | 文件源在源段 | 文件源在**文件层**；数据库源在源段 |

### 8.2 刀序（草案，待确认后执行）

| 刀 | 范围 | 验收 |
|---|---|---|
| v2-0 | 文档：spec v2 + 铁律第 3/5/6/7/17/42 条 | 文档自洽，无代码改动 |
| v2-1 | 登记表 `sql_text` 列（`046` migration）+ store API `update_sql` | `rds-store` 测试绿 |
| v2-2 | `file_source` 执行面改 `memory`：`install / run_sql / list_objects / uninstall` 的目标连接与 schema 归属 | 引擎真机：`memory` 建 `src_x` → 查询通 → `DROP SCHEMA` 无残留 |
| v2-3 | 撤 SQL 白名单（`check` 降级为对账提示），执行收口改为「本 schema 枚举」 | 手改 SQL 落 schema 外 → 不登记、给提示 |
| v2-4 | 文件源挂载 / 卸载通道（`file_source_jobs` 加 mount/unmount）+ 物化询问 | 重开项目 → 行在、卸载态 → 挂载 → 子节点出现 |
| v2-5 | 面板：文件源行移到文件层、行尾挂载/卸载、默认卸载态、`table_count` 展示 | `cargo test -p rds-workbench --lib` 绿 |
| v2-6 | 数据库源：第 2 步「持久化凭据」勾选 + 第 3 步可编辑执行 + 会话级不登记 | 持久化源重开在、默认卸载；会话级关掉消失 |
| v2-7 | 收尾：旧口径清理（项目库残留 `src_*` 的一次性清理提示、文档定稿） | `cargo check --all-targets` 0 warning |

### 8.3 已定（v3 二次澄清，2026-12-19）

- **文件段只留文件源**：`f_*` 按需视图 / 单条资产行全部撤掉；`f_*` 老路（编辑器「加载文件」入口 +
  `file_view::load_file_global`）**直接删除**。
- **内置文件源两个**：`project`（项目文件资产）/ `global`（全局表资产）。与用户源**同一套交互**
  （挂载/卸载、改显示名、改视图范围、SQL 可手改），差别只有 schema 名固定（保留字）、不可移除、只出视图。
- **所有文件源默认卸载**（内置也一样），打开项目只出「未挂载」行。
- 内置源默认范围 = **仅最新版、多资产合并一表**（`union_by_name` + `filename`），表名 `P_` / `G_` + 文件名 stem；
  「视图范围」可选全部版本 / 每资产一表 / 自定义单元。
- 内置源 SQL 手改后，资产变化**不覆盖**（B 方案）：行标「资产已变，SQL 未跟随」，右键「按资产重建 SQL…」。
- 资产增删 / 新版本 → **立刻通知文件层刷新**（未挂载只更新统计，已挂载 `CREATE OR REPLACE VIEW` 重建）。

### 8.4 刀序增量（v3 并入 v2 刀序）

| 刀 | 追加范围 | 状态 |
|---|---|---|
| v2-1 | `046` migration 加 `sql_text`；`set_sql()` / `BUILTIN_SCHEMAS` / `is_builtin_schema()` | ✅ `046` + `analysis_file_sources`（9 单测） |
| v2-2 | `memory` 执行面：`install / run_sql / list_objects / uninstall` 全部改会话实例；撤语句白名单 | ✅ `d04c30ec` |
| v2-4 | 内置源 `project` / `global`：`P_` / `G_` 命名、最新版 / 全部版本 / 合并一张；面板行 + 挂载/卸载 | ✅ `7c9b73ac` |
| v2-3 | 失败原因分类（凭据/扩展/路径/资产/权限/语法/别名/未知） | ✅ 已落（见 8.4.4）· 去抖刷新未做 |
| v2-5 | 文件层只留文件源；删 `f_*` 老路（数据文件行 + `load_file_global`） | ✅ 已落（见 8.4.2） |
| v2-6 | 库源恒写 `analysis_sources` 登记 | ✅ 已落（凭据勾选 / 自写 SQL 未做，见 8.4.3） |

### 8.4.1 v2-4 落地事实（与 8.5 的差异点）

- **多版本并表的版本列**：原型口径写「`filename` 带 `vN`」，代码落成自算的 `version` 整数列
  （`SELECT *, <N> AS version`）。原因：`read_csv_auto` / `read_parquet` / `read_json_auto` /
  `read_excel` 的 `filename` 参数支持不一致，靠它会把某一种格式的并表直接打死。
- **资产 → 视图**（默认 `latest`）：项目侧只认结构化文件资产，表型资产（本体是项目分析库里的表）
  不进文件层；引用型资产按源路径读。全局侧文件资产读 `system/resources/<rel>`，
  **表型资产读 CAS 里的 parquet 快照**（`read_parquet('<blob>')`，缺 blob 的资产跳过）。
- **内置源登记**：schema 是保留字，未登记也出现在文件层（默认名「<项目名> · 文件」/「全局资产」），
  改过显示名 / 视图范围时才在 `analysis_file_sources` 有行；**挂载 = 按当前范围
  `CREATE OR REPLACE VIEW` 重建**，卸载 = `DROP SCHEMA`，都不写登记。
- **段归属**：文件源行（含内置）归**文件层**；源段只剩连接 / 底座 / 会话源。
  `source_section()` / `rank()` 对 `filesrc:` 行在两个段里同样分段（已生效在上、待重挂在下）。
- **内置源「手改 SQL / 改显示名 / 视图范围」的界面还没接**：现在只有行尾「挂载 / 卸载」，范围恒取默认 `latest`；
  落点已备好（`options_json` + `sql_text`），缺的是第 2 步对话框的内置源分支。
- **全部版本（`all_versions`）目前只接了项目侧**：历史版本经 `analytics_resource::version_file`
  按需物化；全局侧历史版本要经 manifest 取回，留给版本对话框那条路，暂按最新版出视图。
### 8.4.2 v2-5 落地事实（文件层只剩文件源）

- **数据文件不再出行**：`objects()` 遍历 `loaded_files` 时对非库文件直接跳过——数据文件的入口只有
  「加源 → 文件源」。`fileview:f_*` 行、它上面的「已加载」小标与「归档为快照」动作一并消失
  （文件源自己的视图/物化在映射表行上区分，见 8.3）。
- **库文件保留**：`.duckdb` / `.sqlite` 的 ATTACH 行仍在源段（它是 catalog，不是文件源能替的东西）。
- **`load_file_global` 删除**：生产路径已无人调用；历史版本分析用 `load_file_as_global`（显式别名）保留。
  项目切换清场口的单测改用它建视图，断言语义不变。
- **没删的**：`file_entries()`（面板/属性面板回查路径仍在用）、`load_database_as_global`（库文件 ATTACH 仍走它）。
### 8.4.3 v2-6 已落一半：库源恒写登记

- 挂载成功后调 `ensure_registration`（幂等，与「登记为项目源」同一处实现），失败只报不推翻挂载。
  效果：库源「源定义恒持久」成立——关项目再开，源段仍有这一行（未挂载态）。
- 第 3 步预览文案改口径：「源定义会写进项目登记（`analysis_sources`），重开项目仍在」。

**没做的两件，为什么停在这里**：
1. **「持久化凭据」勾选（`PERSISTENT SECRET`）**：`SourceSecret` 目前只有 Oracle 一条路走 Secret，
   MySQL / PostgreSQL 在 DuckDB 2.x 扫描器里**不吃 Secret、口令随 ATTACH 串走**。要让勾选产生真效果，
   得先跑 `crates/connection/tests/duckdb_secret_probe.rs` 那条既有探针，确认这两类 driver 在
   2.0.1 上「PERSISTENT SECRET + 无口令 ATTACH」到底成不成立——不成立的话勾选框就是摆设。
2. **第 3 步库源自写 SQL 并执行**：这条要一条「在分析实例上跑用户 SQL」的通道（现在只有文件源有
   `run_sql`，库源走 `ensure_on_instance`）。它是铁律 #2「自定义 SQL 支持数据导航栏里没有的连接」的落点，
   但会引入「用户 SQL 能 ATTACH 任意串」的新面，得单独一刀做（含护栏与失败原因）。
### 8.4.4 v2-3 已落一半：失败原因分类

- 新模块 `crates/workbench/src/services/source_errors.rs`：`SourceFailure` 八类
  （凭据 / 扩展 / 路径 / 资产 / 权限 / 语法 / 别名 / 未知）+ 每类一句「怎么办」。
- 只做**分类与拼接**：`explain(head, reason)` 产出 `加源失败（文件 CSV） · 路径（确认文件还在原位置…）：<原文>`，
  原文一字不改地留在最后——排查靠它，归类只影响那句提示。
- 接线三处：`file_source_jobs`（装 / 移除）、`builtin_sources`（内置源挂载 / 卸载）、
  `mount_network_source_as`（库源挂载，原 `.map_err("挂载失败：…")` 收口到一处）。
- 判据是关键字不是错误码：DuckDB 没稳定错误码、跨 driver 也不统一；归错只会让提示不准，不会丢数据，
  所以宁可粗。`Catalog Error` 归「别名」而不是「语法」（它在 `already attached` / `already exists` 场景最常见），
  顺序上别名先于语法判。
- **未做**：资产变化 300–500ms 去抖刷新（要动面板刷新链路，单独一刀）。
### 8.4.5 内置源范围入口（右键三档）

- 面板内置源行（`filesrc:project` / `filesrc:global`）右键新增三项：
  「只取最新版（一个资产一张）」「并上全部版本（同资产多份一表）」「所有资产并成一张」。
- 点了直接 `submit_mount(schema, root, scope)`：`mount` 内部先 `DROP SCHEMA` 再按范围重建，
  所以换范围不需要先卸载，也不产生"两份并存"的中间态。
- 范围**不持久**：内置源不写登记（v2-4 决定），所以下次挂载仍从默认 `latest` 起——
  这是刻意的，避免"上次试了合并、重开变了一张大表"这种难解释的状态。
- **未接**：改显示名（内置源无登记行可写）、手改 SQL（内置源 SQL 由资产清单现算，
  改了就与资产脱钩，等"手改 SQL 归谁"这条定稿再做）。
### 8.4.6 卸载 / 移除前清点与确认

- **文件源「移除这个源…」**：确认框文案改写，明说「含你在该 schema 里手建的对象」；
  执行前先 `list_objects(schema)` 取数量，回执写「删掉 N 个对象」——先删后报会说不清删了什么。
  清点失败不算错，照删（`unwrap_or(0)`），因为删的动作本身是幂等的。
- **内置源「卸载」**：从"点一下就 DROP SCHEMA"改成先确认（挂载是纯重建、无损，不确认）。
  这也是 `DROP SCHEMA … CASCADE`，用户手建的对象同样会被带走。
- **没做的**：区分「本源产物」与「用户手建」——登记表没记对象清单，现在做不到按来源分类；
  要做得先扩 `options_json` 记产物名单，属于新一篇（且会把"手改 SQL"那条未定规则一起牵出来）。
### 8.4.7 按 schema 的源级锁

- 新模块 `engine/src/duckdb/file_source/lock.rs`：`with_schema(schema, f)`，
  同一 schema 串行、不同 schema 并行（`Arc<Mutex<()>>` 登记在 `HashMap` 里）。
- 接线：`install` / `run_sql` / `uninstall` 三个**公共入口**各包一层；
  `accel::mount_lock` 保留，顺序固定「先 schema 锁、后全局锁」，两条路径一致、不成环。
- 为什么需要：`mount_lock` 只护「装扩展 + ATTACH」这段进程级资源，挡不住
  「同一 schema 两次操作互相覆盖」——A 在建、B 的 `DROP SCHEMA` 插进来，A 提交就看到别人的 schema。
- **未做**：UI 的「操作中按钮禁用」（避免连点排两次队）——引擎层现在只会排队不会互相破坏，
  界面层禁用是体验问题，不是正确性问题。
- **未做**：UI 的「操作中按钮禁用」——引擎层现在只会排队不会互相破坏，
  界面层禁用是体验问题，不是正确性问题。（→ 见 §8.4.8，已补）

### 8.4.8 未挂载行报上次张数 + 同一源不放第二刀

- 未挂载行文案：登记行里有 `table_count`（上次挂载成功后写的），
  `table_count > 0` 时写「未挂载 · 上次挂成 M 张 · 需重新挂载」，
  否则仍写「会话库里没有 schema `x` · 重新挂载这个源」。
  差别是"挂过但对象没了"和"从来没挂过"能分清。
- 同一源不放第二刀：面板加 `busy_sources: HashSet<String>`（键 = schema）。
  挂载 / 卸载 / 右键换范围三处提交前先 `claim_source(&schema)`，
  已占着就直接提示「这个源上一次操作还没结束，稍等」并返回；
  回执到达时由 `watch_source_job` 释放（并在同一处 `say` / `mark_data_objects_dirty`）。
- 为什么不靠按钮置灰：按钮状态要等下一帧才重画，连点仍然会进同一个闭包；
  挡在提交点是唯一可靠的。按钮视觉置灰留作后续（需要 `Button::disabled` 的确认）。
- **未覆盖**：「移除这个源…」（走 `watch_file_source`，没有 schema 参数可释放）；
  它前面有确认框、且登记行删除是幂等的，风险低于连点挂载。

### 8.4.9 内置源改显示名

- `services/builtin_sources.rs` 加 `rename(root, schema, display)`：只允许 `project` / `global`，
  空名拒绝；**首次改名现建一条登记行**（`roots` 空、`sql_text` 空、`table_count = 0`），
  已有行就 `update(display_name)`。面板 `collect` 本来就有「有登记用登记名、没有用默认名」的分支，
  所以不需要第二套取名字的逻辑；`FileSourceRow` 合成逻辑也会因为「schema 已登记」自动跳过，不会出重行。
- 只改显示名，**不动 `schema_name`**：`project.P_x` 这类限定名是 SQL 契约，改名要连带
  `ALTER SCHEMA` / 重建视图，且正在用它的文档会话会被拒——不在"起个名"的范围里。
- 入口：文件层 `project` / `global` 行右键「重命名…」→ `open_rename_file_source_dialog`
  （输入框 + 行内错误提示，模板抄 catalog 改名那个弹窗），保存后 `refresh`。
- 单测：`analysis_file_sources::builtin_schema_can_be_registered_and_renamed`
  （内置 schema 能插、能改名、schema_name 不变）。
- **已做（6777bd4）**：范围写进登记行 options_json.scope（挂载成功后 emember_scope，失败只 warn）；
  面板普通「挂载」传 scope = None → 按上次用的范围重挂（没登记回默认 latest），右键选档仍显式覆盖。
  口径：范围是**偏好**不是真相——读不懂 / 没登记就回默认，不让挂载因偏好损坏而失败。

### 8.4.10 全局源不摆「并上全部版本」

- `global_assets` 本来就只有最新版（历史版本要经 manifest 物化），右键菜单却给了
  「并上全部版本」——点了与「只取最新版」没有差别，是**假入口**。
- 现在 `global` 行只给两档：只取最新版 / 所有资产并成一张；`project` 行保持三档。
- 这不是"补上功能"，是把说不到的话先收回来：全局历史版本接 manifest 时再把这一档放回去。

### 8.4.11 资产变化只提示不重挂（在指纹泵上接，不另埋点）

- 原计划写的是「资产变化 300–500ms 去抖 + 后台刷新」。落地时发现**骨架已经在**：
  `view/workspace.rs` 有一个 1s 的清单指纹泵，指纹里就有 `assets`（资产行数）这一维，
  变了就发 `mark_data_objects_dirty`；泵本身在后台 executor 上按拍比较，天然带批处理，
  不需要再叠一层去抖，也不用在五个以上的生产点逐个埋事件。
- 新增的只有**告知**：指纹里 `assets` 变了、且内置 `project` 已挂载时，提示
  「资产登记变了：`project` 源里的视图还是旧的，右键「只取最新版（一个资产一张）」重挂即可」。
  **不自动重挂**——v4 定的是只通知；也不做资产指纹去猜"用户手改过 SQL"。
- `project_mounted` 由后台线程 `file_source::schema_exists("project")` 取（`memory` 上
  一次 information_schema 查询，毫秒级），不在 UI 线程做。
- 判定抽成纯函数 `stale_assets_notice(previous, current, mounted)`，单测钉住：
  数量没变不提示、没挂载不提示、两者都成立才提示。
### 8.4.12 文件源对齐原型（2026-12-19，用户指出"文件源瞎写、没对齐原型"）

逐行比对原型 `add-source-prototype.html` 2B 节（组表 / legend / 编排 / excel 门）后收敛成三刀：

| 刀 | 提交 | 内容 |
|---|---|---|
| A | `cbdc8033` | `.txt` 移到文本组（`read_text`），`GroupDraft::new` 默认形态对齐原型（csv 合并 / parquet 每文件 / json 一表 / excel 每文件）；json 形态收成一档；「自定义编排…」只给 csv |
| B | `92055c13` | 引擎新增 `extensions::ability_available`（只读 inventory，不联网）；`ScanReport.excel_ready`；excel 未就绪 → 形态置灰 + 「启用 excel 扩展」（后台 INSTALL，装完提示重扫）；表尾补「视图 · 实时 / 物化表 · 快照」legend |
| C | `b381db59` | 排除规则从一行灰字升级为 chips（`×` 删 / 输入框追加，写进 `draft.excludes`，改动即重扫）；底栏最左「自定义 SQL」（等同下一步，进第 3 步改映射 SQL）；数据形态文案改「视图 · 实时 / 物化表 · 快照」 |

- 验证：`cargo check -p rds-workbench --all-targets` 0 error；`cargo test -p rds-workbench --lib add_source` 17 passed；
  `cargo test -p rds-engine file_source --lib` 43 passed。
- **保留的偏离**：来源是多根列表（原型单路径 + 更换…）、路径不截断换行——这是有意加强，不是漏改。
- 口径回写：`add-source-spec.md` §3 组表 / §11 第 2 步口径 + v5 变更记录。
