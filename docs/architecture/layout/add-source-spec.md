# 「加源」规格（数据库源 / 文件源）

**状态**：2026-12-19 定稿（用户逐轮拍板）；同日刀 0–12 已全部落地并逐刀提交
（执行记录与手工回归清单见 `add-source-delivery-plan.md`）。
**交互基准**：`docs/architecture/layout/add-source-prototype.html`（原型只定交互，实现口径以本文为准）。
**取代**：`analysis-sources-spec.md` 里「加源」部分（该文保留为旧口径记录）。
**上游约束**：`data-objects-invariants.md` 第 4 / 8 / 17 条（源段四层、表段收窄、文件段只最新版）；
`docs/architecture/database/engine-project-root-and-parquet-assets.md` §2（项目为根）。

---

## 1. 两种源，两种产物

| 源 | 输入 | 产物 | 持久性 |
|---|---|---|---|
| **数据库源** | 一条连接里的一个库 | 一个 catalog（`别名`），`别名.schema.表` 可查 | 项目级（登记行 + `ATTACH`），重开项目重挂 |
| **文件源** | 一个目录 / 一批文件 / 单个文件 | **一个 schema** `src_<slug>`，内含 N 张视图或物化表 | 项目级（写在项目分析库里），重开项目仍在 |

- 「自定义 SQL」**不是第三种源**，是第二步左下角的入口：显示当前配置映射出的 SQL，可改写。
- 文件型库（`.duckdb` / `.sqlite`）走**数据库源**（连接模型已有 sqlite 本地连接），不进文件源。

## 2. 文件源落点与命名

- 落点：`<项目>/.RSmeta/analytics.duckdb`，由 `ProjectDatabaseManager::with_analysis_connection`
  的克隆连接写入（不新开文件、不抢 `DuckDBManager::global()` 的锁）。
- **一源一 schema**：`src_<slug>`，`slug` = 源名的 ascii 小写 `[a-z0-9_]`，空则 `src`；重名加 `_2`。
- 表名 = 文件 stem 的 ascii slug；重名加 `_2`；中文/符号文件名折成 `t`（与既有 `f_file` 口径同思路）。
- 所有标识符双引号，路径单引号转义（`'` → `''`）。
- 显示名自由（可中文），与 schema 名解耦；改名只改显示名时**不动** schema（SQL 引用稳定）。

## 3. 类型组与组形态

按 DuckDB reader 分组，**跨组不合并**（reader 不同）：

| 组 | 扩展名 | reader | 组形态 |
|---|---|---|---|
| csv | `.csv` `.tsv` `.txt` | `read_csv_auto` | 合并 / 每文件一表 / 自定义编排 |
| parquet | `.parquet` | `read_parquet` | 合并 / 每文件一表 / 自定义编排 |
| excel | `.xlsx` `.xls` | `read_excel`（需 `excel` 扩展） | 每文件一表 |
| json | `.json` `.ndjson` | `read_json_auto` | 合并 / 每文件一表 |
| 文本 / 日志 | `.log` | `read_text` + `string_split` | 按行展开 / 整文件一行 |
| 非数据 | 其余（`.md` `.py` `.sql` …） | `read_text` | 默认不读；勾选后每文件一表，整文件一行 |

- `.txt` 归 csv（与 `probe::file_reader_function` 现有归类一致），避免同一扩展名两套行为。

**自定义编排的落点（`Shape::Units`）**：

- 单元（`Unit{name, files}`）是权威清单：一个单元一张表，表名 = 单元名折 slug（中文折不出 → `unit`，
  重名自动加后缀）。
- 「其他」池 = 组里没被任何单元收走的文件，靠 `GroupDraft::pool_mode` 落地：
  `per_file`（默认，每文件一表）或 `union`（全部合成一张，表名 `<池里第一个文件的父目录>_rest`）。
  **池里的文件一个都不许丢**——两种处置都必须把它们变成对象（`object_count` 与 `plan()` 同口径）。
- 合并档：`read_x([...], union_by_name=true, filename=true)`，显式文件列表（不用 glob，保证可复现）。
- 预检发现列不一致：合并档提示「按列名合并，缺列补 NULL」；类型冲突 → 阻断该组。
- 非数据默认忽略；单文件 > 16 MiB 跳过并列出原因。

## 4. 数据形态

每组独立选择：

| 形态 | 语句 | 语义 |
|---|---|---|
| **视图 · 实时**（默认） | `CREATE OR REPLACE VIEW` | 只存定义，每次查询读源文件；源改跟着变、源挪了就断；不占空间 |
| **物化表 · 快照** | `CREATE OR REPLACE TABLE … AS SELECT` | 建时定格，源变不影响；体积≈源文件，进项目分析库 |

- 建前估算（组内文件大小求和），超 2 GiB 需显式放行。
- 事后只允许「物化」与「刷新快照」，不允许把物化退回视图（避免误删数据）。

## 5. SQL 映射面板

- 内容 = 由当前配置（类型、路径、分组、形态、编排）生成的**完整** DDL。
- 文件源：编辑器可改，手改后 `sql_edited = true`：校验、执行一律按编辑器内容；
  「从配置重新生成」直接覆盖（手改内容丢弃，按钮只在 `sql_edited` 时可点，
  与原型一致，不再加二次确认——点它本身就是"我要回到配置版"的表态）。
- 库源：面板是**只读预览**（`ATTACH '<scheme>://<host:port/db>' AS <alias> (... READ_ONLY)`），
  不含凭据；真正挂载走连接通道，手改不生效（口径见 §13）。
- 校验（纯函数，执行前后都跑）：
  - 只允许多条语句中的 `CREATE SCHEMA [IF NOT EXISTS]` 与 `CREATE [OR REPLACE] VIEW|TABLE`；
  - `CREATE VIEW/TABLE` 的目标必须是 `"src_*"` schema 下的单段名；
  - 出现 `DROP` / `DELETE` / `INSERT` / `ATTACH` / `INSTALL` / `COPY` / 跨 schema 目标 → 拒绝并给原因。
- 执行：事务内跑；失败整源回滚；成功后按 `information_schema` 枚举产物（不靠解析猜）。

## 6. 登记表 `analysis_file_sources`

```sql
CREATE TABLE IF NOT EXISTS analysis_file_sources (
    id            TEXT PRIMARY KEY,
    display_name  TEXT NOT NULL,
    schema_name   TEXT NOT NULL UNIQUE,
    roots_json    TEXT NOT NULL,      -- 选中的目录/文件绝对路径
    options_json  TEXT NOT NULL,      -- 递归 / 排除 / 每组形态 / 数据形态 / 非数据开关 / 手改 SQL
    table_count   INTEGER NOT NULL DEFAULT 0,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);
```

- 登记表**不存表的清单**：产物以 `information_schema` 为真相源（schema 是唯一事实）。
- `display_name` 唯一；`schema_name` 唯一。
- 数据库源继续用 `analysis_sources`（`kind='conn'`），不迁移。

## 7. 面板形态

- 文件源 = 源段一行（身份键 `filesrc:{schema}`）：`名称` + 副标「文件源 · N 个根 · M 表（X 视图 / Y 物化）· src_x」。
- 状态：`State::Ready` 当且仅当清点里见到这个 schema 的产物；登记还在、schema 没了 → 行留源段
  写「分析库里没有 schema `src_x` · 重建或移除这个源」；清点本身失败（句柄被占等）→ 写
  「分析库读不到：…」，**不许**降级成「源没了」。
- 子节点**直接是表/视图**（不再垫一层 schema）；`sql_ref = "src_x"."t"`；叶子副标写
  「视图 · 实时读文件」/「物化表 · 建源时的快照」。这一层是本地清单（`information_schema`），
  与底座一样不走后台列举。
- 右键：`移除这个源…`（二次确认，写明「删 schema 里的全部视图 / 物化表 + 登记行，源文件不动」）、
  `属性…`、`复制引用名`（叶子）。
- 断链：roots 有任一路径 `fs::metadata` 失败 → 行标「源路径不可达」（`State::Failed`），不删登记、不删 schema。
- 工具栏「加源」为唯一新建入口；旧「加源 / 存快照」链路（`LoadScope` / `open_load_*` / `confirm`）退役。

## 8. 生命周期

| 动作 | 行为 |
|---|---|
| 新建 | 校验 schema 未占用 → 事务建 schema + 对象 → 写登记行 → 标记面板 dirty |
| 重建 | `replace=true`：同 schema 内 `CREATE OR REPLACE`；不删 schema，避免误删用户手加的对象 |
| 移除 | `DROP SCHEMA IF EXISTS "src_x" CASCADE` + 删登记行（同一操作，失败不删行） |
| 换机 / 路径变 | 视图里是绝对路径，断链只标记；不做自动重映射 |
| 新文件 | 不自动追；重建源才纳入 |

## 9. 明确不做（本期）

- 会话级文件源（不落 `memory`）。
- 物化自动刷新 / 定时快照 / 源变更提示。
- Excel 多 sheet、CSV 编码与分隔符手调。
- 数据库源按 schema 物理裁剪（见 §10）。
- 目录增量追文件。

## 10. 能力边界

- **`ATTACH` 不能按 schema 裁剪**：数据库源里勾选 schema 只作面板可见性白名单，不是物理隔离。
  需要物理隔离时二期做「按 schema 建代理视图」，本期不做。
- **`f_*` 视图不在新口径**：`file_view` 只继续服务「文件型库 ATTACH」与「用 vN 分析」；
  文件源一律 `src_*` schema，不再往 `f_*` 建视图。
- 扩展能力（excel / sqlite）由项目 `engine_extensions.policy` 决定；缺能力时向导给「一键启用」，
  不静默跳过。

---

## 11. 向导第 2 步（文件源）实现口径

2026-12-19 落地（`components/add_source/{state,dialog}.rs`），与原型的两处差异在此定稿：

- **来源用选择器，不做可编辑路径框**：`选目录…` / `选文件…（可多选）` 往列表里加根，
  每个根一行 + `×` 移除；路径原样显示（不截断，长路径换行）。全路径手打容易打错且要额外做
  存在性校验，这一期先不给。
- **扫描是后台任务**（`cx.background_executor()`，回执回 foreground 再写状态）：
  选完来源立刻扫；`重新扫描` 随时可再跑；扫描中「下一步」置灰，避免拿旧结论提交。
- **每组两个开关**：数据形态（视图 · 实时 / 物化表 · 快照）、组形态（按 reader 限定：
  csv/parquet 可合并 / 每文件一表 / 自定义编排，json 可合并 / 每文件一表，excel 固定每文件一表，
  文本 按行 / 整文件，非数据固定整文件）。
  改形态只动 `draft.groups`，不改扫描结果；目标张数每帧按 `GroupDraft::object_count` 重算。
- **非数据组**单独一行、灰显，勾「按原文读」才进 `effective_groups()`；`合计` 行照原型给
  「N 文件 · 预计 M 张 · 物化 K 张 · 非数据 X 个不读」。
- **源名 / schema**：源名是唯一输入（`InputState`），schema 每帧由
  `file_source::schema_for(name, taken_schemas)` 派生并只读显示；`taken_schemas` 取自
  `analysis_file_sources::list_in_project`，避免和已有文件源撞名。
- 第 2 步的「下一步」放行条件：源名非空 + 至少一个根 + 扫描完成且无 `Error` 级问题 +
  至少一个有效组。

---

## 12. 自定义编排（二级弹窗）实现口径

2026-12-19 落地（`components/add_source/{state,dialog}.rs` + `file_source::{model,sql}.rs`）：

- **入口**：第 2 步组形态列里 csv / parquet 多一个「自定义编排…」按钮（已成编排时显示
  「编辑编排…」+ `N 单元 · 其他 M`）。它不是 Radio：点它是"开门"（`begin_compose`），
  不参与三选一的选中态。
- **打开即建首单元**（照原型）：单元为空时把前 3 个文件收进一个单元（名字 = 首文件 stem 折
  slug），其余进「其他」。`取消` 时若一个单元都没有 → 形态退回「每文件一表」，不留 0 张的
  units。
- **数据只有一处**：`GroupDraft.units`（权威清单）+ `GroupDraft.pool_mode`；弹窗状态
  `Wizard.compose` 只放页签 / 池里勾了谁 / 新表名输入 / 提示行。
- **单元名**是按钮级输入框：值在动作发生时统一回收（切页 / 移文件 / 删单元 / 合成 / 完成），
  空名、折不出 ascii、与别的单元重名都由 state 拒绝（界面保持原值，不静默改写）。
- **「其他」两种处置**（`PoolMode`）：`每文件一表`（默认）/ `全部合成一表`（预览名
  `<池首文件父目录>_rest`）。勾选若干文件 + 「新表名」→「合成一张」把它们搬进一个新单元；
  `×`（单元页）把文件放回池；单元被移空即删。
- **验收口径**：`plan()` 生成的对象数必须等于 `GroupDraft::object_count()`，
  池里文件"一个都不许丢"（`sql.rs` 的 `units_leave_no_file_behind` / `empty_pool_contributes_nothing`
  两条测试钉住）；汇总行照原型给
  `N 个文件 → M 张（K 个单元 + 其他 X）`。
- 与原型的差异：单元名用输入框 + 动作时提交（原型是 `change` 事件即改）；池页提示行放在
  池列表上方（原型用 toast）。

---

## 13. 预检 / 执行两步的实现口径

2026-12-19 落地（`components/add_source/{state,dialog}.rs` + `file_source::run_sql` +
`services/file_source_jobs::submit_install_sql` + `accel::ensure_on_instance_as`）：

- **编辑器是每帧现读的**：打字只改 `TextareaState`，不写 `Wizard`；只有「下一步 / 执行」
  才把那段收进 `Wizard.sql`。放行判据因此走 `Wizard::can_advance_with_sql(name, alias, sql)`，
  预检步的 `can_advance` 看的是状态里最后收口的那份。
- **进第 3 步时灌一次**：`advance` 进 `Scan` 调 `prepare_check()`（文件源 = 未手改才刷 `plan()`；
  库源 = 按最新别名重生预览），footer 再把 `Wizard.sql` `set_value` 进编辑器。
- **库源的第 3 步是只读预览**：`db_attach_preview` 只拼 `scheme://host:port/db`（`DbPick.endpoint`），
  不拼口令、不拼 Secret；第 4 步执行走 `mount_network_source_as`（见下），**编辑器内容不参与**。
- **catalog 别名按用户给的名字挂**：`ensure_on_instance_as(source, owner, wanted)` 把 `wanted`
  直接交给实例的 `reserve_alias`——用户起的 `shop` 就挂成 `shop`；被占用时实例会加序号
  （`shop_2`），**第 4 步显示的是返回值**，不拿输入框当结论。
- **策略闸不硬拒**：本项目未启用该扩展时，挂载入口弹「启用并继续」，第 4 步当场给失败原因
  「已弹出启用入口，启用后再点一次执行」，不假装挂上。
- **文件源执行 = 用编辑器里那段 SQL 装**：`file_source::run_sql(db_path, schema, sql, replace)`，
  与 `install()` 同一套三道闸（schema 必须 `src_*`、`check()` 不放行不执行、整源一个事务），
  差别只在收口——对象清单按执行后的 `information_schema` 取，**建了什么就登记什么**；
  「一条对象都没建出来」算失败并回滚，不留 0 张的登记行。
- **后台 + 一次性泵**：`submit_install_sql` 在 worker 线程装库、写登记；向导用
  `watch_run` 每 200ms 取回执，成功后在**后台**再 `list_objects` 枚举（不在 UI 线程开分析库），
  把对象清单写进第 4 步；同时把新 schema 记进 `taken_schemas`，紧接着「再建一个」不会撞名。
- **收尾**：成功后 footer 出现「完成」（关窗）、正文出现「再建一个」（`restart()` 回第 1 步，
  清 SQL / 结果、保留占用名单）；失败留「重试」，第 4 步正文给原因。
