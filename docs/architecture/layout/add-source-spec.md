# 「加源」规格（数据库源 / 文件源）

**状态**：2026-12-19 **v2 定稿**（用户二次拍板，取代同日 v1 的落点口径）。
**交互基准**：`docs/architecture/layout/add-source-prototype.html`（原型只定交互，实现口径以本文为准）。
**取代**：`analysis-sources-spec.md` 里「加源」部分（该文保留为旧口径记录）；
v1 的「文件源写进项目分析库」已作废，见 §14 变更记录。
**上游约束**：`data-objects-invariants.md` 第 4 / 8 / 17 条（源段四层、表段收窄、文件段只最新版）。

---

## 1. 两种源，两种产物（v2）

| 源 | 输入 | 产物 | 生存期 |
|---|---|---|---|
| **数据库源** | 数据导航栏的一条连接的一个库；或自定义 SQL `ATTACH` 一个不在导航里的库 | 一个 catalog（`别名`），`别名.schema.表` 可查 | 持久化 = 登记行 + `PERSISTENT SECRET`（项目目录），重开项目**默认卸载**；会话级 = 不登记、secret 只在内存，关软件即消失 |
| **文件源** | 一个目录 / 一批文件 / 单个文件 | **一个 schema** `src_<slug>`（在 `memory` 里），内含 N 张视图或物化表 | **对象只在会话里**（退出即失）；元数据（schema + SQL + 路径 + 形态）持久化，重开项目**默认卸载**，点挂载重建 |

- 「自定义 SQL」**不是第三种源**：数据库源里它就是 `ATTACH` / `CREATE [PERSISTENT] SECRET` / `DETACH` 那段；
  文件源里它就是 `read_*` + `CREATE VIEW|TABLE` 那段。
- **一切对象都在 `memory`**：退出即失是刻意的——物化 = 冻结，退出即丢很合理；项目里留的是「怎么建」的记录，不是数据。
- 文件型库（`.duckdb` / `.sqlite`）走**数据库源**（连接模型已有 sqlite 本地连接），不进文件源。

## 2. 文件源落点与命名

- 落点：分析实例的 `memory` catalog（`ATTACH ':memory:' AS memory`，2026-12-19 真机已验证），
  由项目分析实例的克隆连接执行，不抢用户查询的连接。
- **一源一 schema**：`src_<slug>`，`slug` = 源名的 ascii 小写 `[a-z0-9_]`，空则 `src`；重名加 `_2`。
- 表名 = 文件 stem 的 ascii slug；重名加 `_2`；中文/符号文件名折成 `t`。
- 所有标识符双引号，路径单引号转义（`'` → `''`）。
- 显示名自由（可中文），与 schema 名解耦；改名只改显示名时**不动** schema（SQL 引用稳定）。
- 一个源内可以**切形态重建**（合并 ↔ 每文件一表 ↔ 编排），不需要为同一批文件建第二个源。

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

## 4. 数据形态（都在 `memory` 里）

每组独立选择：

| 形态 | 语句 | 语义 |
|---|---|---|
| **视图 · 实时**（默认） | `CREATE OR REPLACE VIEW` | 只存定义，每次查询读源文件；源改跟着变、源挪了就断；不占数据空间 |
| **物化表 · 快照** | `CREATE OR REPLACE TABLE … AS SELECT` | 建时定格（冻结），源变不影响；占内存，**退出即失** |

- 建前估算（组内文件大小求和），超 2 GiB 需显式放行。
- **挂载时若含物化组 → 询问**「本次是否重建 N 张物化表（约 X MiB）」：
  - 「全部重建」= 视图 + 物化都建；
  - 「只建视图」= 物化组不建，行/子节点标「快照待重建」，右键「重建快照」可补做。
- 物化不可退回视图（避免误以为数据还在）；要换形态就整源重建。

## 5. SQL 面板

- 内容 = 由当前配置（类型、路径、分组、形态、编排）生成的**完整** DDL，**两类源都可编辑**。
- 手改后 `sql_edited = true`：执行一律按编辑器内容；「从配置重新生成」直接覆盖
  （按钮只在 `sql_edited` 时可点，点它本身就是"回到配置版"的表态）。
- **不设语句白名单**（2026-12-19 v2 拍板）：数据库源只有 `ATTACH` / `CREATE [PERSISTENT] SECRET` / `DETACH`，
  文件源只有各种 `read_*` + `CREATE VIEW|TABLE`，语义本身已经把面收窄；
  用户要写别的（如 `SET`、`CREATE MACRO`）不拦。
- 唯一保留的收口（不是校验，是**对账**）：
  - 文件源执行后只按**本源 schema** 枚举产物进面板；落在这个 schema 外面的对象不登记、卸载也不会带走
    （第 4 步给一句「另有 K 个对象不在 `src_x` 下，不会被这个源管理」）。
  - 数据库源执行后按 **catalog 是否存在**判定成败。
- 执行：一个事务跑完；失败整源回滚；成功后按 `information_schema` 枚举产物（不靠解析猜）。

## 6. 登记表

### 6.1 文件源 `analysis_file_sources`（语义改为「源定义」）

```sql
CREATE TABLE IF NOT EXISTS analysis_file_sources (
    id            TEXT PRIMARY KEY,
    display_name  TEXT NOT NULL,
    schema_name   TEXT NOT NULL UNIQUE,
    roots_json    TEXT NOT NULL,      -- 选中的目录/文件绝对路径
    options_json  TEXT NOT NULL,      -- 递归 / 排除 / 每组形态 / 数据形态 / 非数据开关
    sql_text      TEXT NOT NULL,      -- 挂载时要执行的那段（手改后的最终版）
    table_count   INTEGER NOT NULL DEFAULT 0, -- 上次挂载后的产物数（只作展示）
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);
```

- **不存对象清单**：对象是会话产物，挂载后以 `information_schema` 为真相源。
- 打开项目时只读这张表 → 文件层出「未挂载」的源行；挂载才执行 `sql_text`。

### 6.2 数据库源 `analysis_sources`（沿用）

- 持久化源：`kind='conn'` 登记行 + 项目目录里的 `PERSISTENT SECRET`；重开项目行在、默认卸载。
- 会话级源：**不写登记行**，secret 只在内存（`CREATE SECRET`），关软件即消失。
- 是否持久化由向导第 2 步的「持久化凭据」勾选决定（= §14）。

## 7. 面板形态

| 层的行 | 来源 | 动作 |
|---|---|---|
| **源层 · 数据库源** | 持久化：`analysis_sources` 登记行（默认卸载）；会话级：本次成功挂上的（关掉即消失） | 行尾「挂载 / 卸载」，默认卸载 |
| **文件层 · 文件源** | `analysis_file_sources` 登记行（默认卸载）；挂载后展开到表/视图 | 行尾「挂载 / 卸载」，默认卸载 |

- 文件源行：身份键 `filesrc:{schema}`，副标「文件源 · N 个根 · M 表（X 视图 / Y 物化）· `src_x`」；
  未挂载时副标加「未挂载」，`M` 取上次挂载的 `table_count`。
- 子节点**直接是表/视图**（不垫 schema 层）：`sql_ref = "src_x"."t"`；叶子副标
  「视图 · 实时读文件」/「物化表 · 快照（退出即失）」。
- 未挂载 = 没有子节点、行尾只有「挂载」；挂载失败 → 行标失败原因（凭据 / 路径 / 扩展），仍是卸载态。
- 断链：roots 任一路径 `fs::metadata` 失败 → 行标「源路径不可达」，**允许挂载但会失败**，不静默删登记。
- 文件层一律**只显示最新版本**，不显版本子节点（版本细节进右键「属性…」）。
- 右键：`挂载 / 卸载`、`重新生成 SQL…`（回向导改配置）、`移除这个源…`（二次确认，只删登记 + DROP 本 schema）、
  `属性…`、`复制引用名`（叶子）。
- 工具栏「加源」为唯一新建入口。

## 8. 生命周期

| 动作 | 行为 |
|---|---|
| 新建（文件源） | 校验 schema 未占用 → 在 `memory` 建 schema + 对象（事务）→ 写登记行（含 `sql_text`）→ 面板出已挂载行 |
| 新建（数据库源·持久化） | 写 `PERSISTENT SECRET`（项目目录）→ `ATTACH` → 写登记行 → 面板出已挂载行 |
| 新建（数据库源·会话级） | `CREATE SECRET`（内存）→ `ATTACH` → 不写登记 → 面板出本次行 |
| 打开项目 | 只读登记表，**全部按卸载状态显示**；物化表不自动重建 |
| 挂载（文件源） | 执行 `sql_text`；含物化组先问「是否重建物化」（§4） |
| 挂载（数据库源） | 取项目 secret 挂 `ATTACH`；凭据缺失/失效 → 提示「请重新填写凭据」，保持卸载态 |
| 卸载 | 文件源 = `DROP SCHEMA IF EXISTS "src_x" CASCADE`；数据库源 = `DETACH`；**不删登记行** |
| 移除 | 卸载 + 删登记行（文件源再删 `sql_text` 记录；源文件不动） |
| 关软件 | 一切 `memory` 对象消失；登记行留着 |
| 换机 / 路径变 | 视图里是绝对路径，断链只标记；不做自动重映射 |
| 新文件 | 不自动追；重建源才纳入 |

## 9. 明确不做（本期）

- 对象的持久化（文件源物化表落项目库）——v2 已否，只在 `memory`。
- 物化自动刷新 / 定时快照 / 源变更告警。
- Excel 多 sheet、CSV 编码与分隔符手调。
- 数据库源按 schema 物理裁剪（见 §10）。
- 目录增量追文件。

## 10. 能力边界

- **`ATTACH` 不能按 schema 裁剪**：数据库源里勾选 schema 只作面板可见性白名单，不是物理隔离。
- **`f_*` 视图不在加源口径**：`file_view` 只继续服务「文件型库 ATTACH」与编辑器「加载文件」旧路；
  加源一律走 `src_*` schema。
- 扩展能力（excel / sqlite / postgres 等）由项目 `engine_extensions.policy` 决定；缺能力时向导给
  「一键启用」，不静默跳过。
- **`memory` 里的 schema 在退出后一定消失**：面板不得把「昨天挂过」当成「今天还在」。

---

## 11. 向导第 2 步（文件源）实现口径

2026-12-19 落地（`components/add_source/{state,dialog}.rs`），与原型的两处差异在此定稿：

- **来源用选择器，不做可编辑路径框**：`选目录…` / `选文件…（可多选）` 往列表里加根，
  每个根一行 + `×` 移除；路径原样显示（不截断，长路径换行）。
- **扫描是后台任务**（`cx.background_executor()`，回执回 foreground 再写状态）：
  选完来源立刻扫；`重新扫描` 随时可再跑；扫描中「下一步」置灰，避免拿旧结论提交。
- **每组两个开关**：数据形态（视图 · 实时 / 物化表 · 快照）、组形态（按 reader 限定：
  csv/parquet 可合并 / 每文件一表 / 自定义编排，json 可合并 / 每文件一表，excel 固定每文件一表，
  文本 按行 / 整文件，非数据固定整文件）。
- **非数据组**单独一行、灰显，勾「按原文读」才进 `effective_groups()`；`合计` 行给
  「N 文件 · 预计 M 张 · 物化 K 张 · 非数据 X 个不读」。
- **源名 / schema**：源名是唯一输入（`InputState`），schema 每帧由
  `file_source::schema_for(name, taken_schemas)` 派生并只读显示；`taken_schemas` 取自
  `analysis_file_sources::list_in_project`（含未挂载的），避免和已有源撞名。
- 第 2 步的「下一步」放行条件：源名非空 + 至少一个根 + 扫描完成且无 `Error` 级问题 +
  至少一个有效组。

---

## 12. 自定义编排（二级弹窗）实现口径

2026-12-19 落地（`components/add_source/{state,dialog}.rs` + `file_source::{model,sql}.rs`）：

- **入口**：第 2 步组形态列里 csv / parquet 多一个「自定义编排…」按钮（已成编排时显示
  「编辑编排…」+ `N 单元 · 其他 M`）。它不是 Radio：点它是"开门"（`begin_compose`），
  不参与三选一的选中态。
- **打开即建首单元**（照原型）：单元为空时把前 3 个文件收进一个单元（名字 = 首文件 stem 折
  slug），其余进「其他」。`取消` 时若一个单元都没有 → 形态退回「每文件一表」，不留 0 张的 units。
- **数据只有一处**：`GroupDraft.units`（权威清单）+ `GroupDraft.pool_mode`；弹窗状态
  `Wizard.compose` 只放页签 / 池里勾了谁 / 新表名输入 / 提示行。
- **单元名**是按钮级输入框：值在动作发生时统一回收（切页 / 移文件 / 删单元 / 合成 / 完成），
  空名、折不出 ascii、与别的单元重名都由 state 拒绝（界面保持原值，不静默改写）。
- **「其他」两种处置**（`PoolMode`）：`每文件一表`（默认）/ `全部合成一表`（预览名
  `<池首文件父目录>_rest`）。
- **验收口径**：`plan()` 生成的对象数必须等于 `GroupDraft::object_count()`，
  池里文件"一个都不许丢"（`sql.rs` 的 `units_leave_no_file_behind` / `empty_pool_contributes_nothing`
  两条测试钉住）。
- 与原型的差异：单元名用输入框 + 动作时提交（原型是 `change` 事件即改）；池页提示行放在
  池列表上方（原型用 toast）。

---

## 13. 预检 / 执行两步的实现口径（v2）

- **编辑器每帧现读**：打字只改 `TextareaState`，不写 `Wizard`；「下一步 / 执行」才把那段收进
  `Wizard.sql`。放行判据走 `Wizard::can_advance_with_sql(...)`。
- **进第 3 步灌一次**：文件源 = 未手改才刷 `plan()`；库源 = 按最新别名重生 `ATTACH` 预览
  （v2 起可编辑，生成的内容含 `CREATE SECRET` 占位注释，口令不落日志）。
- **凭据**：
  - 持久化：`CREATE PERSISTENT SECRET rds_<conn> (...) IN '<项目>/secrets'`（项目目录，`G_` 复制 N 份的既有口径不变）；
  - 会话级：`CREATE SECRET rds_<conn> (...)`（内存）；
  - 挂载时 secret 取不到 → 第 4 步给「请重新填写凭据」，保持卸载态，不硬挂。
- **catalog 别名按用户给的名字挂**：`ensure_on_instance_as(source, owner, wanted)`；
  被占用时实例加序号（`shop_2`），第 4 步显示返回值。
- **策略闸不硬拒**：未启用扩展 → 弹「启用并继续」，第 4 步当场给失败原因。
- **文件源执行 = 用编辑器里那段 SQL**：在分析实例的 `memory` 上 `BEGIN … COMMIT`，
  先 `CREATE SCHEMA`，再按语句建对象；任一失败整源回滚；
  成功后按 `information_schema` 枚举 `src_x` 下的产物，**建了什么就登记什么**；
  「一条对象都没建出来」算失败并回滚，不留 0 张的登记行。
- **后台 + 一次性泵**：worker 线程执行、写登记；向导 `watch_run` 每 200ms 取回执。
- **收尾**：成功后「完成」/「再建一个」；失败留「重试」+ 可读原因。

---

## 14. 变更记录

- 2026-12-19 v1：两种源；文件源写项目分析库 `src_<slug>`、持久；库源第 3 步只读、语句白名单。
- 2026-12-19 **v2**（本版）：按用户「加源铁律」改口径——
  ① 一切对象回 `memory`，退出即失；视图=实时、物化=快照（冻结）。
  ② 文件源 = 会话对象 + 持久化的**源定义**（`sql_text`），重开项目默认卸载、手点挂载；
     挂载含物化组时问「是否重建」；一个源内可切形态重建。
  ③ 数据库源 = `ATTACH`；持久与否 = `PERSISTENT SECRET` 写不写项目目录；
     持久化写登记行、会话级不写，关软件即消失；可自定义 SQL 挂导航里没有的连接。
  ④ 撤掉语句白名单，只保留「按本 schema 对账 + 整源事务回滚」。
  ⑤ 面板归层：数据库源 → 源层；文件源 → 文件层；两者行尾都是挂载/卸载，默认卸载。
