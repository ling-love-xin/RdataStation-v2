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
| 库源凭据 | 登记行 + 项目目录凭据 | 登记行恒写；「记住凭据」= 加密写 `analysis_sources.secret_enc`（存整条地址，不再用 `SECRET`） |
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
| v2-3 | 失败原因分类（凭据/扩展/路径/资产/权限/语法/别名/未知） | ✅ 已落（见 8.4.4）；去抖刷新已补（v6，0.4 s×2 拍） |
| v2-5 | 文件层只留文件源；删 `f_*` 老路（数据文件行 + `load_file_global`） | ✅ 已落（见 8.4.2） |
| v2-6 | 库源恒写 `analysis_sources` 登记 | ✅ 登记 + 凭据勾选（`secret_enc`）已落；自写 SQL 执行未做（见 8.4.3） |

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
1. ~~**「持久化凭据」勾选（`PERSISTENT SECRET`）**~~ → **已换口径落地（2026-12-19）**：
   `duckdb_secret_probe` 实测 1.5.5 的 mysql / postgres scanner **不认 Secret**（口令只能随 ATTACH 串走），
   所以勾选不再写 Secret，而是把「整条地址 JSON `{driver,url}`」用 `shared::crypto` 加密写进
   `analysis_sources.secret_enc`；挂载先走连接记录，解析失败再解密回落。见 spec §6.2 / §13。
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
- **已做（2026-12-19，v6）**：资产变化 300–500ms 去抖已落——指纹泵改 0.4 s 一拍，
  且**连两拍算出同一个新指纹才认账**（`data_objects_pending_sig`）；一拍即回的中间态作废。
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
- **已做（2026-12-19，v6）**：UI 的「操作中按钮禁用」——行尾按钮读 `busy_sources`，
  命中即 `.disabled(true)` 且文案改「处理中…」；提交点仍由 `claim_source` 兜底。
- **已落（同日）**：同一源不放第二刀，见 §8.4.8。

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
- **已做（6777bd4）**：范围写进登记行 options_json.scope（挂载成功后 
emember_scope，失败只 warn）；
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

### 8.4.13 映射设计器落地（第 3 步，2026-12-19）

原型 `#stepMap` 那一屏接进真实代码，同时修掉三处 reader bug。刀序：

| 刀 | 内容 | 验收 |
|---|---|---|
| M0 | 原型：第 3 步映射设计器 + `read_xlsx` 口径（提交 `0169dfe6`） | 浏览器里能走完五步 |
| M1 | 引擎 reader 修正：excel → `read_xlsx`（probe / federation / analytics_resource / insight 同步）；`read_text` 去掉 `columns`；文本组兜底改逐文件 `UNION ALL`；按行展开用 `string_split_regex` 吃掉 `\r` | `cargo test -p rds-engine --lib file_source` 绿 |
| M2 | 模型：`ParamSpec`（白名单 + `is_toggle` / `is_select`）、`ColumnMap`、`ProbeColumn` / `ProbeTarget`；`GroupDraft.mapping / params`；`sql::params_sql / project / is_safe_type / target_select` | 单测钉住"参数等于默认不写""非法类型字面量退回原类型" |
| M3 | `file_source::probe`：`DESCRIBE` 拿列与类型 + 合并档抽样覆盖度；`try_read` 只报行数 / 列数 | 真机读 csv / parquet / 文本三档 |
| M4 | 向导：`Step` 加 `Mapping`（5 步）；`can_advance` 要求探测完成且映射无 Error；db 源配置完直接跳完成步并把 ATTACH 预览备好 | `cargo test -p rds-workbench --lib add_source` 17 passed |
| M5 | 面板：三栏（目标组 rail / 列映射表 / 读入参数）+ SQL 预览 + 试查 / 带进编辑器 / 重算；输入框按 `col:/ty:/par:` 懒建缓存 | 目测 + 功能测试 |
| M6 | 启动 `rds-app` 做一次端到端（选目录 → 扫 → 映射 → 试查 → 执行） | 用户验收 |

- 面板上不写说明性长文案：为什么按组映射、SQL 怎么拼、参数白名单从哪来，全部写在
  `dialog.rs` 映射段与 `model.rs::param_specs` 的注释里。
- 已知取舍：映射是**组级**的（同组多文件共一套投影），组内单表差异走预检编辑器手改 SQL；
  `read_xlsx` 不支持老 `.xls`（BIFF），面板暂时不单独禁用扩展名。

### 8.4.14 逐文件挑选（v13，2026-12-20）

组只是分类，导入粒度下沉到文件；口径见 `add-source-spec.md` §15.10。刀序：

| 刀 | 内容 | 验收 |
|---|---|---|
| F1 | 引擎 `GroupDraft.excluded`（存排除集）+ `is_selected / selected / selected_paths / selected_count / set_selected / select_all / select_none / replace_files / unit_files`；`object_count` / `pool` / `effective_groups` / `ScanReport::total_bytes` / `sql.rs` / `probe.rs` / `install.rs` 全部改读「已选」 | `cargo test -p rds-engine --lib file_source` 47 passed（含 4 个排除集用例） |
| F2 | 向导状态：`set_file_selected / select_all_files / keep_only_files / set_pick_query`；`apply_scan` 合并式重扫（排除项按路径留存、消失的已选文件报 issue）；`begin_compose` 默认单元取已选前 3 | `cargo check -p rds-workbench` 0 error |
| F3 | 面板：组行「文件」列 `已选 / 扫到`（ghost 按钮）→ 打开 `PickFilesShell`（`Render` 实体，订阅 `InputEvent::Change` 即时筛选；勾选框 + 相对路径 + 体积 + 所在单元；最多 400 行）；合计行「合计 N 个文件 · 已选 K · 预计 M 张 · 物化 P 张 · 不读 X 个」 | 目测 + 功能测试 |

- **验证通道说明**：`crates/workbench/src/panels/data_objects_tab.rs` 正处于他人未完成的子清单重构
  （13 个编译错，`analytics_children` 等字段已迁到 `tree`），阻塞主工作区 `cargo check -p rds-workbench`。
  本次用 `git worktree`（HEAD `0169dfe6`）+ 覆盖加源相关 9 个文件 + 独立 `CARGO_TARGET_DIR` 完成编译与启动，
  未改动他人文件。
- 不写说明性长文案：为什么存排除集、为什么单元内取消勾选要移出，全部写在 `model.rs` / `state.rs` 注释里。

### 8.4.15 文件源第 2 步（2B 配置）逐项对齐原型（2026-12-20）

用户指定本轮只对齐 **2B 文件配置屏**（2A 来源、2C SQL 不在本轮范围）。逐项差异与处置：

| 项 | 原型 | 改前 | 处置 |
|---|---|---|---|
| 扫描标题 | 「扫描到 6 组」（组数恒定） | 「扫描到 N 组」（按有文件的组数） | 改 `GroupKind::ALL.len()`，空组也计 |
| 扫描提示 | 「组只是分类；点文件数挑要导入的文件，下一步逐表做列映射」 | 「每组可单独定数据形态与建表方式…」 | 换原型文案 |
| 类型组名 | `<b>组名</b>` + 10px 扩展名 | 11.5px 常规字重 | 加 `FontWeight::SEMIBOLD` |
| 「文件」列 | `<b>9</b> / 12`（已选加粗、扫到暗一档） | ghost `Button` + 一整串 `9 / 12` | 换成可点 `div`（`id` + `cursor_pointer` + `on_click`），已选加粗、扫到 `muted_foreground`；`0` 个文件时压到 0.55 且不可点 |
| 列宽 | colgroup 21 / 7 / 14 / 13 / 26 / 19（%） | 48 + 108 + 120 + 236 + 118（定宽，类型组列被挤到 <150） | 收到 52 / 96 / 104 / 168 / 112，类型组列 `flex_1 min_w 150` 有了余量 |
| 结果列 | `1 张 · 视图` / `忽略` / `—` | 同 | 无需改（已一致） |

- 保留的三处有意差异（非漏对齐）：来源行给「选目录…」「选文件…」两个按钮（用户要求二者都可多选，原型只有一个「更换…」）；
  扫描块右上角「重新扫描」按钮（原型没有，重扫是实际必需）；「全部合成一表」标签未拼表名
  （原型 `sales_rest` 需引擎侧给出单元/池表名，留到 2C SQL 屏一并做）。
- 验证：`cargo check -p rds-workbench` 0 error（仍走 worktree，`data_objects_tab.rs` 他人重构未收口），
  构建 exe 后重启给用户目测。

### 8.4.16 第 3 步（映射设计器）对齐原型（2026-12-20）

用户指定在对齐 2B 之后接着对齐映射屏（原型 `#stepMap`）。逐项差异与处置：

| 项 | 原型 | 改前 | 处置 |
|---|---|---|---|
| 顶部两层说明 | `.maphint` 两卡（L0 文件系统 / L1 DuckDB 试读） | 没有 | 新增 `map_hint()`：两枚描边卡，标题 11px 半粗、正文 10.5px 暗色 |
| 探针范围 | `.probe` 两个 radio + mini「重新扫描」 | 两个 `Button`（primary/secondary）+ secondary 重扫 | 换 `radio::Radio`；重扫改 `ghost().small()` |
| 左栏 | `.mapnav` 190px 描边卡 + `.maph` 表头条 + 行间分隔 | 平面列表、220px、无卡 | 190px 卡片（`rounded_md` + `border` + `bg(list)`）、表头贴底、每行一条分隔线；行名改 10.5 等宽、副行 9.5 |
| 中栏顶条 | `.mapbar`：名 11px 等宽、reader / 来源 10.5 暗色、形态 pill | 名 `text_sm`（非等宽）、reader 等宽 | 按原型收口字号与等宽 |
| 冲突清单 | `.mi` 描边告警卡（warning 边） | 裸文字 + `!` | 每条一张描边卡（`border_color(warning)`） |
| 列映射表 | `.tbl-wrap + table.mapcols`：表头贴底、留 46px 居中、来源列等宽+9px 原类型、目标名输入、类型 select、覆盖 9.5px、丢列 `tr.drop` 整行 0.42 | 无容器、留 20px、两列 150px 输入（类型是自由输入）、丢列只改文字色 | 加容器；列宽 46 / flex / 108 / 96 / 72；来源列等宽双行；丢列整行 `opacity(0.42)`；**类型改下拉** |
| 页脚 | 只看冲突 + 「这里只做投影 / 改名 / 类型；要写表达式就点下面「在编辑器里改」」 | 只在 prompt 短语 | 换原型长文案，右对齐 |
| 右栏 | `.mapopts` 250–264px 描边卡 + `.maph` 头（含 `pill.ok` 内核实测）+ 每参数一条 `.opt` | 平面列、无卡、参数挤在 `gap_2` | 250px 卡片 + 表头 + 每个参数一条带分隔线的行；`内核实测` 改 `Tag::success()` |
| SQL 块 | `.mapsql` 单卡：卡头（标题 + 「与配置同源 · 手改后以编辑器为准」）→ `pre` → `.acts` 按钮条 → 试查结果条 | 标题行内混按钮、代码块自带描边、试查区无分隔 | 单卡三段式：卡头 / 代码 / 动作条（`border_t_1`，按钮在左、口径在右）；试查结果挂在 `border_t_1` 下，无结果时不渲染空条 |

- 类型列改下拉的连带影响（已一并处理）：`MapInputs` 不再创建 `ty:` 输入框（`map_key_ty` 删除），
  `commit_map_inputs` 不再写 `ty`，否则下拉选完会被旧输入框的值覆写。下拉项 = 常用 6 类 + 源类型
  + 当前值 + 「原样（不 CAST）」；自定义类型（如 `DECIMAL(18,4)`）走「在编辑器里改」。
- 未搬的两处（有意）：原型 `.capnote` 能力说明段（长说明按用户口径只留注释，不上面板）；
  左栏选中态用 `ListItem` 自带高亮，没照搬原型「左侧珊瑚色内阴影」。
- 验证：`cargo check -p rds-workbench` 0 error + 0 warning（worktree 通道同上），构建后重启目测。

#### 第二轮（版式尺寸与「宽屏」）

第一轮把骨架搬过来后，仍有一批「看着像但一量就不对」的尺寸问题，逐项收口：

| 项 | 原型 | 处置 |
|---|---|---|
| 对话框宽度 | `.dlg.wide` 只在第 3 步生效，`min(1180px,100%)`；其余步 920 | 进入映射步时 dialog 宽 1180、其余步 900（`dialog_width`）。900 下主栏只剩 ~390px，列映射根本摆不开 |
| 列映射列宽 | colgroup 46px / 29% / 26% / 21% / 剩余 | 按 1180 预算换算成 46 / flex / 178 / 144 / 120，主栏约 690px 时与原型比例一致 |
| 左栏徽标位置 | `.tgt .tags`：徽标单独一行、在「reader · 来源」下面 | 从 `ListItem` 的 `suffix`（右对齐一列）改到列内第三行；表名再长也挤不掉徽标 |
| 右栏枚举参数 | `select.sel{width:100%}` 整行下拉 | 从「一排 primary/secondary 按钮」改为整宽 dropdown（与类型列同一种控件） |
| SQL 代码区高度 | `.mapsql pre{max-height:178px}` | `max_h(px(178.0))`（原 `rems(7.0)`≈112px 太矮） |
| 动作条右侧口径 | 按形态两句话：视图「只存定义 · 每次查询读原文件」/ 物化「建时快照，数据复制进分析库」 | 原来写死一句；现在跟当前组的 `form` 走——这句是用户分清实时 / 快照的唯一落点 |
| L1 说明卡 | 正文里 `DESCRIBE SELECT * FROM read_xx(样本)` 是 `.lay code`（等宽 9.5px），后半句另起 | 拆成「等宽调用行 + 正文行」，并补全原型后半句「缺失列与类型冲突在这里暴露」 |

- 另删掉一处死代码：类型下拉接管后 `map_key_ty` 与 `MapInputs` 里的 `ty:` 输入框全部移除
  （否则提交输入框时会把下拉选中的类型覆写回旧值）。
- 验证：`cargo check -p rds-workbench` 0 error；`cargo build -p rds-app` 只有 DUCKDB_LIB_DIR 的环境告警，
  代码侧 0 warning（`let mut badge` 已改 `let badge`）。

#### 第三轮（整屏定高 + 内部滚动 + 底栏 SQL 入口）

用户口径：桌面端弹窗**高度不随内容拉伸**，装不下就滚动；「要设计的表」要能看到全部；底栏左端要有
一个「映射 SQL 预览与编辑」的入口。

| 项 | 处置 |
|---|---|
| 整屏高度 | 映射步的根容器 `h(body_h)`，`body_h = 视口高度 × 0.70`（调用方在 dialog builder 里算，不写死像素）。内容再多也不把弹窗撑高，底栏不会被顶出屏幕 |
| 三栏高度 | 三栏 `flex_1 + min_h(0)`，各自 `h_full()`；左栏表头固定、行列表 `overflow_y_scrollbar`（目标多时只滚行）；右栏表头固定、参数区滚动；中栏表头固定、列行区滚动，页脚「只看冲突」常驻 |
| SQL 块 | 保持 `max_h(178px)` 自滚，不参与 `flex_1` 争夺 |
| 底栏新入口 | 映射步底栏左端加「映射 SQL 预览与编辑」ghost 小按钮，走和「在编辑器里改」同一条 `advance_wizard` 路径（进第 4 步预检屏，那里才是整段 SQL 的编辑器） |

- 未做：**弹窗外框拖拽缩放**。gpui-kit 的 `Dialog` 只暴露 `w / max_w / margin_top / centered`，
  没有 `resizable`/`h`，框架级缩放要自绘模态层（遮罩 + 焦点 + 入场动画都得自己扛），不在本次范围。
- 验证：`cargo check` 0 error；构建后重启目测（pid 见交付说明）。



#### 第四轮（从 Dialog 迁到独立窗口 + 追加语义定调）

用户口径：加源这块**应该用真实的窗口**——这样能正常拖拽调整大小；配置页要有「追加」概念，
不是每加一次源就多一个节点。随后确认：**追加只属于文件源/内置资产侧，数据库源没有追加**
（一个连接就是一个源、一个节点，只是用不同参数复用已有 SECRET）。

| 项 | 处置 |
|---|---|
| 载体 | 新增 crates/workbench/src/components/add_source/window.rs：AddSourceWindow 实现 Render，向导本体整体搬进系统窗口；mod.rs 的 pub use 改指 window::open_add_source |
| 旧入口 | dialog.rs 里的 open_add_source 与整段 window.open_dialog 闭包删除（约 250 行），文件只留各步渲染与动作；被复用的十三个项（step_bar / kind_step / file_step / db_step / mapping_step / check_step / run_step / placeholder_step / ensure_map_inputs / name_of / taken_schemas / advance_wizard / MapInputs）改 pub(super) |
| 窗口尺寸 | 默认 1180×840，最小 960×620（TitleBar::window_options() + WindowBounds::Windowed(Bounds::centered(None, ...)) + window_min_size）；拖边框改大小是原生行为，内容 size_full() 填满 |
| 高度策略 | 去掉 ody_h = 视口 × 0.70 与 dialog 宽度切换：映射步根容器改 h_full()，由窗口的 lex_1 + min_h(0) 给高度，三栏各自内部滚动；其余步整页 overflow_y_scrollbar，底栏常驻 |
| 重绘桥 | Shared::host_redraw 是 pub 的 Rc<RefCell<Option<Rc<dyn Fn(&mut App)>>>>：窗口内深拷贝一份 Shared，把该槽换成「通知本视图 cx.notify()」。各步动作仍调 shared.notify_host(cx)，一行没改就跟着窗口刷新 |
| 关窗 | 「取消 / 完成」走 origin.notify_host(cx) → window.remove_window()：先让主窗口重画（数据面板的源段、文件层要跟着变），再移除窗口 |
| 单实例 | 	hread_local! 槽位存 (AnyWindowHandle, WeakEntity<AddSourceWindow>)：重复点「加源」只把已有窗口提到前面（一份草稿开两个窗口会互相看不见对方扫出来的结果） |
| 底栏 | 步进按钮（上一步 / 取消 / 主按钮）与「改 SQL（配置映射）」「映射 SQL 预览与编辑」入口都落在窗口底栏；主按钮文案随步变（挂载 / 扫描并映射 / 确认映射 / 去执行） |
| 未做 | 「追加到已有源」开关（第 2 步）与同名冲突策略（默认「跳过并计数」）——口径已定：只给文件源，数据库源不参与 |

- 验证：worktree 内 cargo check -p rds-workbench 0 error / 0 warning；cargo build -p rds-app 通过；
  重启后目测窗口可拖拽、映射步三栏随窗口伸缩。

#### 第五轮（窗口化之后的口径收敛：编排结果入面板 / schema 追加 / 预检页成形）

用户口径：
1. 6 个类型组恒显已满足，但**自定义编排的结果要落到面板上**（Tab1 多文件 / Tab2 多文件 / other）；
2. 视图与物化表的解释**不单独占一行**，放合适位置做提示；
3. 源名加「?」说明（= 数据面板上节点显示名），schema 同样加说明，且输入框改成**可输入的下拉**——
   选已有 schema 就是「追加到那个源」；
4. 映射页的「L0 文件系统 / L1 DuckDB 试读」保留骨架，但**说明性文字不上界面**；
5. 映射页原来那一行「SQL 预览」改成**消息行**，预览与编辑走底栏按钮；
6. 预检页要说明白「放什么」。

| 项 | 处置 |
|---|---|
| 编排结果 | `units_summary` 由 chips 改成逐行清单：每行 `Tab{n}` + 单元名 + `多文件一表` + `N 个文件`；「其他」行保留两种落地（每文件一表 / 全部合成一表）+ 「编辑…」 |
| 视图/物化说明 | 删除表尾两栏图例与「引用名形如 …」整行；改成表头「形态」旁的「?」悬停提示，以及预检页「代价」块 |
| 源名 / schema | 新增 `field_label_hint`（字段名 + 「?」+ `Button::tooltip`）；schema 由只读展示改为 `Input` + 「选已有」下拉（第一项「新建（按源名）」，其余为 `Wizard::taken_schemas`） |
| schema 追加语义 | `Wizard` 新增 `schema_pinned`；`apply_name` 在钉住时不再按名字派生；`pin_schema("")` 回到自动派生。`advance_wizard` 对文件源先 `pin_schema(&schemas)` |
| 映射页 L0/L1 | 两张说明卡缩成两枚阶段标：「L0 文件系统」「L1 DuckDB 试读」，正文全部删除（进注释） |
| 映射页消息行 | `map_sql_preview` 重写为一条消息条：`映射已生成 · N 条语句 · 视图 a / 物化 b`（手改过则提示「执行以编辑器为准」），右侧只留「试查 100 行」「重算」；整段 SQL 的预览与编辑走底栏按钮 |
| 预检页 | 重写为五块：① 将要执行（语句逐条：序号 + SCHEMA/VIEW/TABLE/ATTACH 标签 + 首行，220px 内滚动）② 校验（无问题给「通过」牌，有问题逐条列出）③ 代价（视图 = 0 行落库 / 物化 = 复制进分析库；库源 = 不复制、查询下推）④ 回滚（整源一个事务 / 库源 DETACH 即撤）⑤ SQL（手改入口，库源只读） |

- 验证：worktree `cargo check -p rds-workbench` 0 error / 0 warning；`cargo build -p rds-app` 通过；重启目测。

### 8.4.20 映射页收口（探针全量 / 进度条 / 三栏拖拽 / SQL 弹窗）

| 项 | 处置 |
|---|---|
| 探针范围 | 删掉「抽查 8 个 / 全量 N 个」单选：**一律全量探**，`Wizard::probe_all` 状态与 `set_probe_all` 一并退役，换成 `probe_done / probe_plan` |
| 探针执行 | `start_probe` 改成**逐组探**（每组单独 `probe_all`，一次一组），每组回来即 `push_probe` 写进状态并刷新界面；组间失败整源停下（`fail_probe`），可「重新扫描」重来 |
| 离开闸门 | `can_advance(Step::Mapping)` 改判 `probe_complete()`：`!probing && probe.is_some() && probe_plan > 0 && probe_done >= probe_plan`——没全部探完，底栏「确认映射」保持灰 |
| 阶段进度 | `map_hint` → `map_stages`：两行长条进度 `L0 文件系统`（已扫 N 个文件 / 扫描中）、`L1 DuckDB 试读`（已探 a/b 组）；说明文案只进「?」的 `Button::tooltip`；L1 行右侧挂「重新扫描」 |
| 三栏 | 表 / 列映射 / 参数改为 `h_resizable("add-source-map-split")` + 三个 `resizable_panel`（左右两栏给 `size + size_range`，中间吃剩余宽），左右可拖；两栏卡片去掉固定宽，改 `size_full()` 吃满分栏高度，三栏等高 |
| 映射页高度 | 窗口里映射步外层容器补 `h_full()`（此前内容高度不受窗口约束，三栏高度靠内容撑） |
| 消息行 | `map_sql_preview` → `map_probe_msg`：`已探 N 表 · M 列 · 冲突 K 处`（探完圆点转绿；进行中显示 `正在试读 a/b 组…`）；冲突数可点 → 冲突明细弹窗（按表列逐条，只读）；右侧保留「试查 100 行」「重算」 |
| SQL 预览与编辑 | 不再跳预检步：映射步底栏按钮改为弹窗编辑器（`Dialog` + `Textarea`，`overlay_closable(false)`）。「应用」= `set_sql`（`sql_edited = true`）；「取消」不改状态；弹窗内「从配置重新生成」= `regenerate_sql` |

- 验证：worktree `cargo check -p rds-workbench` 0 error / 0 warning；`cargo build -p rds-app` 通过；已启动供目测。

### 8.4.21 配置页 6 组恒显 / 映射页阶段条一行 / 三栏等高（2026-12-20）

| 项 | 处置 |
|---|---|
| 配置页只剩一个分组 | 根因在 `group_table`：按「扫描结果里有哪些组」画行，缺组直接 `continue`。改为按 `GroupKind::ALL` 恒定 6 行，缺的组 `GroupDraft::new(kind, Vec::new())` 补空行（文件 0/0、控件灰、结果「—」），空组不再退化成整行消失 |
| 扫描中撤表 | `scan_section` 不再用一条进度线**替换**整张表：改成表上方追加一条扫描状态行，6 组表原地留着，扫完原地刷新 |
| 源名 / schema | 两块收进同一张描边卡：左「源名」、右「schema」（竖线分隔），各带一行 9.5px 注脚；「选已有」仍贴在 schema 输入框右侧 |
| 映射页 L0/L1 | `map_stages` 由两行压成一行：`L0 文件系统 ▬ 已扫 N 个 · L1 DuckDB 试读 ▬ 已探 a/b 组`，说明挂到阶段名自身的 `Button::tooltip` |
| 三栏等高 | 窗口内容容器原为 auto 高，`h_full` 传不下去，三栏 `size_full` 全退化。`content` 按 `wizard.step == Step::Mapping` 加 `h_full()` |
| 左栏徽标拉成整行 | `Tag` 放在 `v_flex` 里被 stretch，改为包一层 `h_flex` 按内容宽显示 |
| 参数占位 | 默认值为空串（不限 / 自动）时占位也空，看不出是默认；占位改「空 = 内核默认」 |

- 验证：worktree `cargo check -p rds-workbench` 0 error / 0 warning；`cargo build -p rds-app` 通过；重启目测。

### 8.4.22 视觉统一：面板卡片语言 + 两处语义收敛（2026-12-20）

统一口径：**一屏就是几张卡从上往下排**，卡内分「头 / 身 / 脚」，不再有裸摆在背景上的行；说明性文案继续只进 tooltip 与注释。

| 项 | 处置 |
|---|---|
| 卡片壳 | 新增 `panel_card!` 宏（描边 + 圆角 + `theme.colors.list` 底 + `overflow_hidden`）。写成宏而非函数，是因为要继续 `.child(...)` 链，`impl IntoElement` 签名的返回值链不上 |
| 区块标题 | `section_title` 改成「2.5px 主色竖标 + 11.5px 半粗标题 + 右侧 10px 暗色提示」，三步的块首节奏一致 |
| 配置页 · 来源 | 路径行 + 多根行 + 排除 chips 整块进一张卡（`px_3 py_2`），与下面两块同级 |
| 配置页 · 扫描结果 | 头（标题 + 重新扫描）、身（6 组表）、脚（估算 / 跳过 / 问题）合成**一张卡**；`group_table` 不再自己描边，消掉卡里套卡 |
| 映射页 · 阶段条 | 进卡；阶段号做成等宽 9px 小徽标（描边），阶段名半粗，进度条 96px，结论 10px 暗色——一行里三层视觉层级 |
| 映射页 · 产物头 | `map_bar` 改成两行卡：第一行产物名（等宽 12.5 半粗）+ 右侧「视图 · 实时」pill；第二行 `read_csv · N 个文件 · 合并成一表`（10px 暗色，reader 等宽） |
| 映射页 · 左栏 | 头条改半粗 + 计数 pill；选中行在左缘挂 2px 主色竖标；最后一行不画底边，不贴卡片底 |
| 映射页 · 列映射 | 表头 `bg(background)` 贴底、`px_3 py_1p5`；行同步 `px_3` 保证列对齐；空态补内边距；页脚文案收短为「投影 / 改名 / 类型；表达式走底栏「映射 SQL」」 |
| 映射页 · 消息行 | 进卡（`px_3 py_2`）：7px 状态圆点 + 11px 正文 + 冲突数可点 + 分隔线 + 右侧「试查 100 行」 |
| 收敛一：「重算」 | 从消息行删除。按当前映射重生成 SQL 的入口只在 SQL 弹窗的「从配置重新生成」，面板上不再放语义相近的第二颗按钮，避免与「重新扫描」混淆 |
| 收敛二：「内核实测」 | 删除常显绿色 Tag，换成右端「N 项」参数计数（参数名后已带 `· key`，不必再自证"是内核真名"） |

- 验证：worktree `cargo check -p rds-workbench` 0 error / 0 warning；`cargo build -p rds-app` 通过；已重启供目测。
