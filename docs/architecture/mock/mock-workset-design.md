# Mock 模块：工作集 / 场景 / 表 三层模型设计

> 状态：**草案 v5（设计稿）· 部分已实现，§5 数据模型仍未落地**
>
> **实现状态（2026-12-22 复核，与代码冲突时以此为准）**
>
> | 段落 | 状态 |
> | --- | --- |
> | 三层模型（表 = 最小单元 / 工作集唯一 / 场景 = 容器 / 历史） | ✅ 已实现（M3） |
> | 场景编辑弹窗（加表 / 移出）、引用缺口提示、列级跨表引用 | ✅ 已实现（M3c） |
> | 落库 schema 化：工作集落 `mock`，场景落「场景名 = schema 名」，撞名弹框给「覆盖 / 改名新建」，**无追加** | ✅ 已实现（D45） |
> | 导出 / 草稿箱文件名 = 表名（无前后缀，撞名 ` (2)`） | ✅ 已实现 |
> | §5 `project.db` 数据模型（`mock_tables` / `mock_scenes` / `mock_scene_tables`）与 `schema_name` 清洗 | ❌ **未实现**：表与场景仍在内存态 `MockPanel.tables` / `MockPanel.scenes`，没有 `schema_name` 列、没有清洗规则 |
> | A10 / A15 / A17 里的「按场景建 schema + 默认场景兜底 + 表名唯一索引」 | ⚠️ 前半（按场景建 schema）已落地；「默认场景兜底落点」被 D45 取代——工作集落库恒进 `mock` |
>
> 下面 §5 按**目标形态**描述，读的时候请对照上表；已被 D45 取代的旧口径（默认场景兜底、追加、schema_name 清洗）保留在文内只作决策留痕，不作为实现依据。
>
> v1 → v5 的修订轨迹：
> - v1：把最小单元从「场景」收到「表」，容器交给「工作集」。
> - v2：工作集多套、关系只是逻辑关系、旧数据直删。
> - v3：场景下沉为工作集内的一层（= 落库 schema）、表全局复用、默认场景兜底、落库只是出口之一。
> - v4：**工作集只有一套**——它就是「全部设计的表」，不是可切换的 catalog。v2/v3 的「工作集可多套」作废；「多套」这个属性转移给场景。
> - **v5（本轮）**：默认场景不可删除只能改名、且只作落库兜底（表可以不归属任何场景）；删场景 = 删容器不动表与临时表；多选表未选场景落默认场景；删被引用的表先列场景再确认一并移出。
>
> 范围：`crates/mock` 全模块 + `crates/workbench` 侧装配（`services/mock_generator.rs` / `services/mock_jobs.rs` / `components/mock_host.rs`）+ `project.db` 迁移
> 本文**只描述方案**，不含代码改动。结论均可在 `file:line` 处核对。

---

## 1. 一句话结论

**表是唯一设计单元，工作集是「全部设计的表」（全区唯一一套），场景是它的分组，关系是表上的逻辑边；落库时一个场景对应分析库里一个 schema。**

三层各管一件事：

| 层 | 管什么 | 对应实体 | 有几种 | 类比 |
|---|---|---|---|---|
| 工作集 | 全部设计的表 | 无独立表，就是 `mock_tables` 全集 | **只有一套** | 一个数据库里全部的表 |
| 场景 | 分组 + 落库落点 | `mock_scenes` | 多套（默认 + 自建） | 一个 schema |
| 表 | 结构 + 参数 + 关系 | `mock_tables` | 多张 | 一张表 |

由此：现在的两套运行时结构（单表 `configs` / 场景 `scenario.tables`）合并成一套；`project.db` 的 mock 部分收敛为 **6 张语义清晰的表**（迁移 `055_mock_workset.sql`：`mock_tables` / `mock_table_columns` / `mock_scenes` / `mock_scene_tables` / `mock_generators` / `mock_run_log`，不再有 workset 实体）；用户模板、旧生成历史的列快照全部退场；「场景」从内存态升为可持久化的分组，但**不再是独立的设计实体**。

---

## 2. 现状：同一个「表」有 4 套表示

| # | 表示 | 定义位置 | 具备字段 | 缺什么 |
|---|---|---|---|---|
| ① | 引擎入参 `MockConfig` | `crates/mock/src/models.rs:11-17` | table_name / row_count / seed / locale / columns | —— |
| ② | 视图草稿 `MockTableConfig` | `crates/mock/src/mock_view/contract.rs:30-37` | table_name / columns（带 UI 元信息）/ options{rows, seed, locale} | —— |
| ③ | 场景表 `TemplateTable` | `crates/mock/src/models.rs:609-613` | name / row_count / columns | **seed / locale** |
| ④ | 持久化 `MockUserTemplate` + `MockTemplateColumn` | `crates/mock/src/persistence.rs:49-78` | row_count / seed / locale / 列 / ref_table / ref_column | **table_name**（name 是模板名） |

四者字段几乎一一对应，差异全在「谁少了什么」。

---

## 3. 问题清单

| # | 问题 | 证据 |
|---|---|---|
| P1 | **单表设好的 seed / locale 在折进场景时被丢掉** | `mock_view/panel/scenario.rs:46-50` 只搬 `name / row_count / columns` |
| P2 | **带 `dependency` 的列在单表生成时静默失效**：不报错，按自身 generator 取值 | `engine/mod.rs:126` 传空 `domains`；`:131-134` 注释明写"不报错" |
| P3 | **场景是纯运行时状态，没有存储位置** | `MockPanel.scenario: Option<ScenarioTemplate>`（`panel/mod.rs:92`），内存即全部 |
| P4 | **多表设计其实已经存在，但只活在会话里** | `MockPanel.configs: HashMap<u64, MockTableConfig>`（`panel/mod.rs:54`） |
| P5 | **出口不对称**：场景有落库/草稿箱批量，没有批量导出 | `job.rs:15-55` 八种任务，`PersistAll` / `ScratchpadAll` 有，`ExportAll` 无 |
| P6 | **持久化 4 表里两张是重复结构** | `mock_generation_columns` 与 `mock_template_columns` 字段完全相同（`009_mock_generation.sql:22-39` vs `:52-69`） |
| P7 | **死字段**：`is_primary_key` 恒 false、`table_alias` 恒 None、`is_foreign_key` 是 `dependency.is_some()` 的冗余副本 | `history.rs:585`、`:605`、`:302`、`:567` |
| P8 | **落库无命名空间**：裸表名直接进分析库默认 schema，多套测试数据互相踩 | `services/mock_generator.rs:506` / `:536` 建表用裸名 |

P1 与 P2 合起来就是「隔离太大」——两套结构、两套参数、关系只在其中一套里成立。P8 是场景下沉为 schema 的直接动因。

---

## 4. 目标模型

```
工作集（全区唯一一套：全部设计的表）
│   orders 5,000 · users 1,000 · order_items 15,000 · risk_events 800
│   逻辑关系：orders.user_id → users.id
│             order_items.order_id → orders.id
│
├─ 场景「默认」      → 落库 schema "默认"（兜底，自动存在）
│    └ 引用：(空)
│
├─ 场景「订单域」    → 落库 schema "订单域"
│    └ 引用：orders · users · order_items
│
└─ 场景「风控域」    → 落库 schema "风控域"
     └ 引用：users（同一张，复用）· risk_events

        │ 选场景（或选表子集）+「生成」
        ▼
   临时结果 temp_mock_*（memory.main，进程级）
        │ 三个平级出口
        ├─► 存草稿箱（文件）
        ├─► 导出文件（文件）
        └─► 落库：CREATE SCHEMA IF NOT EXISTS "订单域"
                  CREATE OR REPLACE TABLE "订单域"."orders" …
```

五条规则：

1. **表是唯一设计单元**。行数 / seed / locale / 列 / 关系全在表上，不在场景上。
2. **工作集只有一套**。所有表都设计在它里面，没有「切换工作集 / 新建工作集」这个概念；它不是一个可命名实体，只是「本项目的全部 mock 表」这件事本身。
3. **场景是引用集合 + 落库落点**。一个场景 = 一个 schema = 一套可直接 JOIN 的测试数据；同一张表可被多个场景引用，定义共享一份。
4. **关系的作用域是整个工作集**（列定义属于表，表都在同一套工作集里）；**生成的作用域是场景**（或显式选中的表子集）。
5. **关系是逻辑关系**：只用于生成时算取值域，**落库不建外键约束**。

> 「场景」不是被取消，而是被拆薄：它不承载表定义，只承载「选了哪些表」和「落到哪个 schema」。要另一组表，就新建一个场景往里面挑表；不存在「另一套工作集」。

---

## 5. 数据模型（`project.db`）

### 5.1 新表（5 张）

```sql
-- 场景：表的分组，同时是落库落点（schema）。项目内多套，含且仅含一个默认场景
CREATE TABLE IF NOT EXISTS mock_scenes (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,               -- 显示名，如「订单域」
    schema_name TEXT NOT NULL,               -- 落库 schema 名，默认由 name 清洗得到
    is_default  INTEGER NOT NULL DEFAULT 0,  -- 有且仅有一个默认场景
    sort_order  INTEGER NOT NULL DEFAULT 0,
    created_at  TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at  TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_mock_scenes_name ON mock_scenes(name);
CREATE UNIQUE INDEX IF NOT EXISTS idx_mock_scenes_schema ON mock_scenes(schema_name);
-- 部分唯一索引保证默认场景唯一（SQLite 支持 WHERE 子句）
CREATE UNIQUE INDEX IF NOT EXISTS idx_mock_scenes_default
    ON mock_scenes(is_default) WHERE is_default = 1;

-- 表：「工作集」就是这张表的全集；项目内表名唯一；不记归属场景
CREATE TABLE IF NOT EXISTS mock_tables (
    id          TEXT PRIMARY KEY,
    table_name  TEXT NOT NULL,
    row_count   INTEGER NOT NULL DEFAULT 1000,
    seed        INTEGER,
    locale      TEXT NOT NULL DEFAULT 'ZH_CN',
    sort_order  INTEGER NOT NULL DEFAULT 0,
    created_at  TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at  TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_mock_tables_name ON mock_tables(table_name);

-- 场景引用：多对多。删场景只删引用，不删表
CREATE TABLE IF NOT EXISTS mock_scene_tables (
    scene_id    TEXT NOT NULL,
    table_id    TEXT NOT NULL,
    sort_order  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (scene_id, table_id),
    FOREIGN KEY (scene_id) REFERENCES mock_scenes(id) ON DELETE CASCADE,
    FOREIGN KEY (table_id) REFERENCES mock_tables(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_mock_scene_tables_t ON mock_scene_tables(table_id);

-- 列：ref_table / ref_column 是**逻辑关系**，不产生任何 DDL 约束
CREATE TABLE IF NOT EXISTS mock_table_columns (
    id               TEXT PRIMARY KEY,
    table_id         TEXT NOT NULL,
    column_name      TEXT NOT NULL,
    column_type      TEXT NOT NULL,
    generator        TEXT NOT NULL,
    generator_params TEXT,
    null_ratio       REAL NOT NULL DEFAULT 0,
    is_unique        INTEGER NOT NULL DEFAULT 0,
    ref_table        TEXT,          -- 引用父表名（限同工作集）
    ref_column       TEXT,
    comment          TEXT,
    confidence       TEXT,
    user_generator   TEXT,          -- 自定义生成器 id（现在不落库）
    sort_order       INTEGER NOT NULL,
    FOREIGN KEY (table_id) REFERENCES mock_tables(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_mock_table_cols ON mock_table_columns(table_id);

-- 运行日志：只记摘要，不存列定义
CREATE TABLE IF NOT EXISTS mock_runs (
    id            TEXT PRIMARY KEY,
    scene_id      TEXT,              -- 场景内生成时记录，单表生成可空
    scope         TEXT NOT NULL,     -- 'table' | 'scene'
    table_names   TEXT NOT NULL,     -- JSON 数组
    table_count   INTEGER NOT NULL,
    total_rows    INTEGER NOT NULL,
    elapsed_ms    INTEGER,
    status        TEXT NOT NULL,     -- 'success' | 'failed' | 'cancelled'
    error_message TEXT,
    created_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX IF NOT EXISTS idx_mock_runs_time ON mock_runs(created_at DESC);
```

### 5.2 与旧表的对应

| 旧 | 新 | 说明 |
|---|---|---|
| —— | `mock_scenes` + `mock_scene_tables` | 新增。场景从内存态升为持久化分组 + schema 落点 |
| `mock_user_templates` + `mock_template_columns` | `mock_tables` + `mock_table_columns` | 用户模板退役：它本来就是「一张表的预设」，现在是工作集里的表 |
| `mock_generation_tasks` | `mock_run_log` | 只留运行摘要（kind / 表名 / 场景名 / 行数 / 耗时 / 失败原因 / seed / locale），不存列快照 |
| `mock_generation_columns` | —— | 撤除（列已在工作集里） |
| 场景（内存态，无存储） | `mock_scenes` | 升为持久实体，但只存引用，不存表定义 |
| ——（v3 设想的 `mock_worksets`） | 撤除 | 工作集唯一，不需要实体表；它就是 `mock_tables` 的全集 |

### 5.3 关系不落外键

`ref_table` / `ref_column` 只在两处被读：生成时算子列取值域（`engine/scenario.rs:18`）、UI 画 `↳` 子行。落库走 `CREATE [OR REPLACE] TABLE … AS SELECT * FROM read_parquet('…')`（生成结果先落 parquet 中转），**不带任何 `REFERENCES`**。

理由：目标是造测试数据，不是造约束。带 FK 会让落库顺序变成硬依赖（父表必须先落），也会让重复落库、部分落库变难。当前代码本来也没建——这里只是把"本来没有"写成"有意不建"。

### 5.4 为什么参数归表

`MockConfig`（引擎入参）本来就是表级的（`models.rs:11-17`）。把 seed / locale 放回表之后：

- `ScenarioTemplate.seed + 表下标派生`（S5，`models.rs:599-604`）**可以退役**：每张表自带 seed，「整组可复现」自然成立，且比派生更精确。
- P1 消失：不再有「折进场景时丢参数」这个动作。
- 同一张表被两个场景引用时，行数 / seed 是同一份——要不同行数就复制一张表，这保证「表」的定义唯一。

### 5.5 三层落点：定义 / 临时 / 交付

这是最容易混淆的一点。**第 1 层不存测试数据**，它只描述「要造什么表」。

| 层 | 位置 | 存什么 | 行数量级 | 生命周期 |
|---|---|---|---|---|
| **定义** | `project.db` | 表 / 场景 / 列 / 引用 / 运行摘要 | 十~百行 | 项目生命，随项目走 |
| **临时** | `memory.main`（分析实例会话） | `temp_mock_*` | 万~百万行 | 落库成功即清；导出/草稿箱清；切项目清；进程退出消失 |
| **交付** | `analytics.duckdb` | 工作集 → `mock."表名"`；场景集 → `"场景名"."表名"` | 万~百万行 | 持久，属用户资产 |

举例：工作集里 `orders` 只有 **1 行描述**（叫 orders、5000 行、seed 42、有哪些列）。生成 5000 行后，这 5000 行在 `memory.main.temp_mock_orders`。落库后，才在 `analytics.duckdb.mock.orders`（或某个场景的 schema 下）成为持久数据。

### 5.6 场景即 schema 的实现口径

> ① ④ 属未落地的目标形态（M4），② 已按 D45 定稿并落地，③ 已成立。

**① 建 schema**（M4 未做）：`CREATE SCHEMA IF NOT EXISTS "订单域"`——已落地的是**每个场景落库时**由 `mock_generator::land_temp_table` 现建（`CREATE SCHEMA IF NOT EXISTS`，中文名双引号包裹，不裸拼）。**没有** `schema_name` 列、**没有** `file_stem()` 清洗：场景名原样当 schema 名（仓内无拼音 / 转写依赖）。

**② 落库撞名：弹框二选一，不做数据追加**（D45 定稿）：

| 出口 | 撞名行为 | 理由 |
|---|---|---|
| 草稿箱 / 导出文件 | `orders (2).csv`、`(3)`…（落盘前由 `unique_export_path` 算） | 文件系统没有「更新」语义，不覆盖 |
| 落库 schema | 弹框：**覆盖**（`CREATE OR REPLACE TABLE`）或**用户自己填新表名** | 数据库有更新语义，但「悄悄覆盖」和「悄悄追加」都会让用户以为多了一张表；改名要用户自己给，不由程序递补序号 |

**③ 一张表被 3 个场景引用，落库就是 3 份**。定义只有一份，数据按「场景 × 表」各一份。这是正确分界：逻辑关系一份，物理数据按场景复制。

**④ 删场景不默认删 schema**（M4 未做，当前删场景根本不碰分析库）。目标形态：分析库里的数据已是用户交付物，删场景只删定义，弹窗给一个非默认勾选「同时删除分析库中 schema「订单域」」，默认不勾。

### 5.7 默认场景

> 状态：默认场景本身已落地（`is_default`，不可删，只能改名）；但下面「`schema_name = '默认'`」「落库兜底」两条属 M4 / 旧 v5 口径，**已被 D45 取代**——工作集落库恒进 `mock` schema。

每个项目有且仅有一个 `is_default` 的场景，面板首次打开时自动创建，名为「默认」。

- **不可删除、只能改名**（A9）。UI 上这一行的 ✕ 不出现，`title` 提示「默认场景不可删除」。
- 表不必归属任何场景：表刚设计完可以还没进任何场景，落库时照样进 `mock`（A15，D45）。
- 删掉别的场景不会把它的表扫地出门——那些表退回「不属于任何场景」，仍留在工作集里（A14）。

---

## 6. 运行时状态

### 6.1 `MockPanel` 字段改造

| 现在 | 改为 | 理由 |
|---|---|---|
| `draft: MockTableConfig`（`:48`） | `current_table: Option<String>` | 表统一存进工作集，不再有「活动草稿 + 其余配置」两套 |
| `configs: HashMap<u64, MockTableConfig>`（`:54`） | `tables: Vec<TableSpec>`（全部设计的表，有序） | 顺序即列表顺序，与 `sort_order` 一致 |
| `config_id: u64` / `next_id: u64`（`:50`、`:56`） | —— | 表的身份 = 表名（项目内唯一），不再需要代理 id |
| `scenario: Option<ScenarioTemplate>`（`:92`） | `scenes: Vec<SceneRef>` + `current_scene: Option<String>` + `scene_filter: bool` | 场景下沉为分组；`scene_filter` 控制工作集显示「全部设计的表」还是「当前场景的表」 |
| `results: Vec<MockGenInfo>`（`:58`） | 保留 | 单表 1 条、多表 N 条已统一 |
| `current: usize`（`:74`） | 按表名定位 | 结果列表会重建，下标做身份不稳（D35 已踩过） |
| `scenario_source: Option<String>`（`:76`） | 删除 | 来源信息由 `current_workset` / `current_scene` 与 `mock_runs.scope` 表达 |

### 6.2 `DetailTarget` 收敛

现在两种 tab：`Config(u64)` 与 `Table(String)`（`detail/mod.rs:120-126`）。表与配置合并后只剩一种：

```rust
pub enum DetailTarget { Table(String) }   // 设计态与已生成态是同一张表的两个阶段
```

`detail/mod.rs:132` 的 `config:{id}` 键随之退役。

---

## 7. 关系语义

| 项 | 规则 | 依据 / 现状 |
|---|---|---|
| 定义位置 | 写在**子列**上（`ref_table` / `ref_column`） | `ColumnDependency { ref_table, ref_column }`（`models.rs:650-657`） |
| 作用域 | **全池**：`ref_table` 指向的表必须存在（工作集唯一，不存在跨池引用） | 列定义属于表，所有表都在同一套工作集里 |
| 性质 | **逻辑关系**：只算取值域，不落 FK、不读已落地数据 | §5.3 |
| 取值域 | 父列自增参数 + 父表行数算出 | `engine/scenario.rs:18`、`models.rs:649` |
| 建边 | 写在子列上，并把生成器对齐到父域 | 现有 D29 行为，照搬 |
| 删表 | 连带清掉指向它的入边，并报「清了几条」 | `panel/scenario.rs:61-70` |
| 改名 | 入边自动重定向 | 现有 D32 行为，照搬 |
| 父列非自增 | 拒绝建边并给原因 | 现有行为 |
| **首张表** | 工作集里只有一张表时不可能有可用关系——UI 显示「需要先有父表」 | 新增，取代 P2 的静默降级 |
| **单表生成** | 该表引用了同工作集内其他表、但只选了这一张：**生成前提示**并让用户确认（加入父表 / 用独立取值） | 新增，P2 的正确修法 |
| **场景内生成** | 引用的表不在本场景里：**生成前拦截**，提示「订单域引用了 users（未加入本场景）」，让用户一键加入 | 新增。这是「表全局、场景是引用」带来的必守规则 |
| 跨池引用 | 不存在：只有一套工作集，所有表都在同一池里 | 工作集唯一（A1） |
| 落库 | 不建 `REFERENCES`，父表也不需要先落 | §5.3 |

---

## 8. 生成与出口

### 8.1 任务种类（已落地形态）

| 任务 | 携带 | 说明 |
|---|---|---|
| `Generate` | 当前表的 `MockGenInfo` | 单表生成 |
| `Scenario(Box<ScenarioTemplate>)` | 整组表定义 | 场景一次生成（场景在内存态带表定义，尚未持久化，见状态表） |
| `PersistBatch(Vec<LandItem>)` | `LandItem { schema, info, mode }` | **批量落库**：每条自带 schema（工作集 = `mock`，场景 = 场景名）与 `LandMode`（`Create` / `Replace`） |
| `Export` | `MockGenInfo` + 格式 | 单表导出，写 `{表名}.{ext}`（撞名 ` (2)`） |
| `Scratchpad` / `ScratchpadAll` | 一张 / 多张 | 存草稿箱，同样按表名命名 |

> `AppendTo` / `Persist` / `PersistAll` / `Appended` 已随 D45 删除：落库不再区分「新建 / 追加」，schema 与撞名策略都在提交前定好。

### 8.2 出口是三个平级动作（2026-12-22 拍板）

> **落库只是一个出口，不是必须的。** 生成完不落库、只导出 CSV，是完全正常的使用路径。

| 出口 | 对象 | 落点 | 撞名 | 清临时表 |
|---|---|---|---|---|
| 存草稿箱 | 单表 / 多表 | `{项目}/scratchpad/mock/{表名}.{ext}` | 加 `(2)`、`(3)` | **不删** |
| 导出文件 | 单表 / 多表 | 用户选路径 / 目录 | 加 `(2)`、`(3)` | **不删** |
| 落库（工作集） | 单表 / 多表 | `analytics.duckdb` 的 **`mock`** schema | 弹框：覆盖（`CREATE OR REPLACE`）或用户自己填新表名 | **成功即删** |
| 落库（场景集） | 单场景 / 多场景 | `analytics.duckdb` 的 **「场景名」** schema（场景名 = schema 名，一对一） | 同上 | **成功即删** |

UI 上三者等权：同一条出口栏、同样按钮样式、无主次色。**不做**「未落库」这种待办提示，也不把落库做成流程终点。

### 8.3 临时表生命周期

| 触发 | 行为 |
|---|---|
| 生成（`RunTables`） | 建 `temp_mock_*`；同名先 `DROP IF EXISTS` |
| **落库成功** | 删该临时表（`mock_generator.rs:490-496`） |
| **导出 / 草稿箱** | **不删**（同一份结果可连导多格式） |
| 切项目 / 关项目 | 批量清 `temp_mock_*`（`clear_temp_tables`） |
| 切场景 | **不清**（同项目内、同内存库；结果表按表名区分） |
| 进程退出 | 内存库消失 |

落点事实：临时表在 **`memory.main`**。`get_or_create_in_memory()` 返回分析实例的 `process` 会话（`manager.rs:79-88`），其 `search_path = 'memory.main, memory.rds_tmp'`（`instance.rs:1961`），裸名建表落 `main`。Mock 档**无 TTL、无上限**（`temp_table.rs:109`、`:272`）。结果集表在 `memory.rds_tmp`，同 catalog，故 `temp_mock_orders JOIN <结果集表>` 成立。

---

## 9. UI 变化

### 9.1 右栏四区

| 区 | 内容 |
|---|---|
| ① 工具栏 | 一行三个控件：`＋ 表` / `＋ 场景` / 搜索框（表名过滤） |
| ② 工作集 | **全部设计的表**（唯一一套）。勾选场景后只显示该场景的表（多个场景 = 并集，0 个 = 全部）；每行：表名 + 行数 + 状态点，表下挂 `↳` 关系子行。**可多选表**，选中 ≥2 张时区底出现「多选出口条」 |
| ③ 场景集 | 默认 + 各场景。每行：名字 + 表数 + 状态点 + hover 出 ✎ / ✕ + 行尾一个 ⤓（= 该场景的批量出口）。**可多选场景**，选中后区底出现「多选出口条」，同时反向过滤工作集 |
| ④ 历史 | 运行日志：场景标签 + 时间 + 结果 + 行数（定高、可滚） |

三处设计取舍：

- **没有「工具集」这一层**。上一版把表清单单独放一个区，等于工作集和工具集各画一遍表。现在表清单就是工作集的正文，工具栏只放三个控件。
- **场景的勾选一物两用**：既决定工作集显示哪些表，也决定多选出口条作用于哪些场景。
- **场景行只放一个 ⤓，不放三个按钮**。300px 宽摆三个按钮是按钮墙，未生成时还全是禁用噪音；一个 ⤓ 点开就是三件。
- **「全部表」不是场景，是「没勾任何场景」的状态**，所以不混进场景集（否则它会变成一个没有 schema 的伪场景）。

### 9.2 中央四段 + 出口栏

| 段 | 内容 |
|---|---|
| 表名 | 表名输入 + 临时表名 + 状态点 |
| 表级参数 | 行数 / 种子 / 语言 / 唯一主键（+ 进度、失败原因） |
| 列构造 | 一行一列：列名 / 类型 / 生成器 / 参数摘要 / 操作 |
| 数据预览 | 前 N 行 + 临时表 + 行数 + 耗时 |
| **出口栏**（底部固定） | `存草稿箱` / `导出文件` / `写到库` 三个平级按钮 + 所属场景提示 |

出口栏是「单表出口」的落点，与右栏场景行上的「批量出口」共用同一套 sink。

### 9.3 与旧 UI 的差异

| 区域 | 现在 | 改为 |
|---|---|---|
| 右 Dock 顶部 | 无工作集概念 | ① 工作集（唯一，只做身份声明） |
| 右 Dock 表清单 | 结果表清单 + 「当前表」选择器 | ② 场景集（每行带 ⤓）+ ③ 工具集（本场景 / 全部表 开关 + 清单） |
| 右 Dock 动作组 | 生成 / 场景模板 ▾ / 加表 / 退出场景 | 生成选中 / 选中 ▾ / ＋ 新建表 |
| 中央 tab | 配置 tab（可编辑）+ 结果 tab（只读） | **一张表一个 tab**：设计态 / 已生成态同一 tab |
| 场景入口 | 「场景模板 ▾」先选模板再改 | 场景集 ＋（新建空场景 / 从全部表挑表建场景 / 从内置模板加载成场景） |
| 出口位置 | 集中在右栏动作组 | 单表 → 中央出口栏；场景 → 场景集行尾 ⤓；勾选子集 → 生成按钮旁「选中 ▾」 |

步骤侧仍然成立：

1. 设计第一张表 → 落在工作集；此时关系不可用（工作集里只有这一张）。要不要顺手加进某个场景，随你。
2. 第二张表进来 → 指向它的关系立即可建。
3. 想要一套落库到独立 schema 的表 → 新建场景，把已有表加进去（有引用关系时提示「订单域引用了 users，是否一并加入」）；或者先建空场景再挑表。

> 「暂存到工作集（我记得是有位置的）」——那个位置现在是**用户模板**（`mock_user_templates`）。它退役后由 `mock_tables` 接替；不再需要单独的「存」动作，表建好就在工作集里。

---

## 10. 迁移步骤

每步独立可验证、可回滚，一步一分支一提交。

| 步 | 内容 | 验收 | 风险 |
|---|---|---|---|
| M1 | **表携带参数**：`TemplateTable` 加 `seed: Option<u32>` / `locale: Option<Locale>`（`None` = 跟随场景）；`add_draft_to_scenario` 保留 seed/locale；生成时表级优先、场景级兜底（`table_seed` / `table_locale`）。**结构退役推迟到 M3**——`TemplateTable` 与 `MockConfig` 真正合并要等面板状态重写，否则同样的 40 处构造点要改两遍。顺带删三个恒常量死字段：`MockGenerationTask.table_alias`、`MockGenerationColumn` / `MockTemplateColumn` 的 `is_primary_key` / `is_foreign_key`（SQL 列保留，`010` 重建时消失） | ✅ 2026-12-22 完成：`cargo test -p rds-mock` 296 全绿（原 294 + 表种子/语言 2 项），`-p rds-workbench` 三个 mock 测试文件 25 全绿，两 crate 零告警 | 低 |
| M2 | **P2 修法**：`RunTables` 带选中集合，单表生成前做「有未选中引用」的提示。**核实后并入 M3c**：M3 之前不存在"引用指向未选中表"的状态——建引用的唯一入口在场景态（`panel/scenario.rs:583`），父表下拉只能选本场景内的表；历史重放明确清空 `dependency`（`history.rs:461`）；列编辑器没有设引用入口。所以 M2 独立做等于给一条走不到的路径写弹窗 | ✅ 随 M3 完成：`scene_dangling` 场景级缺口提示 + 列对话框「引用（跨表）」入口 | — |
| M3 | **表 + 场景状态**：`tables` / `scenes` / `current_scene` / `scene_filter` 取代 `draft`+`configs`+`scenario`；`DetailTarget` 收敛为 `Table`。切三刀：**M3a** 状态层替换（UI 不动，旧 296 项先保住）、**M3b** 右栏四区 + 中央四段（按原型 v10）、**M3c** 引用缺口提示 + 场景编辑弹窗（原 M2 的内容归此） | ✅ 2026-12-22 完成：`cargo test -p rds-mock` 291 全绿、`-p rds-workbench` 四个 mock 测试文件 26 全绿、零告警；M3c 追加列对话框「引用（跨表）」后 294 全绿（验收清单见 [`mock-acceptance-inventory.md`](./mock-acceptance-inventory.md)） | **中**。触及 `panel/`（14 文件约 4000 行）与 `detail/`（7 文件约 2000 行）大量调用点，`mock_view/tests.rs` 6380 行随刀分档处置 |
| M4 | **持久化**：迁移 `store/migrations/project_meta/055_mock_workset.sql`——**DROP 旧 4 表，重建 6 张新表**；`MockStore` 读写新表 | ✅ 2026-12-22 完成：设计态整份快照往返（`workset_round_trips_every_field`）、全量对账（`save_reconciles_the_whole_snapshot`）、默认场景唯一、运行日志裁剪；`cargo test -p rds-mock` 278 全绿、`-p rds-workbench` 四个 mock 测试文件 27 全绿、零告警。写路径 = 快照 + 指纹 + 900ms 节拍（`panel/store.rs`），加载完成前不写 | 低（旧数据不迁移，beta 期可接受） |
| M5 | **模板降级为加载器**：内置 6 套模板 → 「加载成一个场景」（表若已存在则复用不重复建），`col_ref!` 的关系声明照旧转成 `ref_table/ref_column` | ✅ 已完成（「＋ 场景 → 从模板新建场景」装载工作副本；`apply_scene_template` 的同名复用口径）；空工作集给一句指向该入口的引导 | — |
| M6 | **出口对称**：落库收成带集合的单一任务，schema 由出口决定 | ✅ 已随 D45 完成：`PersistBatch(Vec<LandItem>)`，工作集 → `mock`、场景集 → 场景名 schema；撞名弹框「覆盖 / 改名」；`Export` / `Scratchpad(All)` 文件名 = 表名（撞名 ` (2)`） |

M1 / M2 / M3 / M4 / M5 / M6 **全部完成**（2026-12-22）：设计态已随项目库持久化（迁移 `055_mock_workset.sql`），
内置模板已降级为「加载成场景」的入口。

> M4 的迁移脚本形态（已落地，见 `crates/store/migrations/project_meta/055_mock_workset.sql`）：
> `DROP TABLE IF EXISTS mock_generation_columns, mock_generation_tasks, mock_template_columns, mock_user_templates;`
> 再 `CREATE` 新 6 表（`mock_tables` / `mock_table_columns` / `mock_scenes` / `mock_scene_tables` /
> `mock_generators` / `mock_run_log`）。不可逆——beta 期可接受，成本是旧项目的 Mock 历史与模板丢失（已拍板）。
> 注意：默认场景不靠迁移补，由面板加载后 `ensure_default_scene()` 兜住（迁移只建结构）。

---

## 11. 影响面清单

**代码**

| 文件 | 影响 |
|---|---|
| `crates/mock/src/models.rs`（767） | 部分：`ScenarioTemplate` 仍被 `MockJobKind::Scenario` 使用，未退役 |
| `crates/mock/src/mock_view/panel/mod.rs` | ✅ `MockPanel` 改为 `tables` / `scenes` / `scene_filter` / `picked_tables` / `picked_scenes` / `landed` / `land_pick` |
| ~~`crates/mock/src/mock_view/panel/scenario.rs`~~（855） | **已删除**（M3）；场景逻辑拆进 `panel/scenes.rs`（建/改名/校验/模板应用）与 `panel/dialogs.rs`（场景编辑弹窗） |
| `crates/mock/src/mock_view/detail/mod.rs`（431） | ✅ `DetailTarget` 收敛为单表 |
| `crates/mock/src/mock_view/job.rs` | ✅ D45：`Generate` / `Scenario` / `PersistBatch(Vec<LandItem>)` / `Export` / `Scratchpad` / `ScratchpadAll` |
| `crates/mock/src/persistence.rs`（653） | ❌ 未重写（M4）：没有场景 / 表 / 引用的 CRUD |
| `crates/mock/src/history.rs`（1056） | 部分：`RunRecord::of` 去掉草稿参数、`save_format` 恒 `None`、删 `SAVE_FORMAT_TABLE`；仍未降级为纯运行日志 |
| `crates/workbench/src/services/mock_generator.rs` | ✅ 落库入口为 `land_temp_table(db, temp, schema, target, mode)` + `persist_table_at(db, info, schema, mode)`，先 `CREATE SCHEMA IF NOT EXISTS` 再 `CREATE [OR REPLACE] TABLE … AS SELECT * FROM read_parquet(...)`；`append_table_at` 已删 |
| `crates/workbench/src/services/mock_jobs.rs` | ✅ `PersistBatch` 逐条按 `LandItem.schema` 落库，成败都按 `schema.表名` 记账 |
| `crates/store/migrations/project_meta/010_mock_scenes.sql` | ❌ **不存在**（M4 未做）。已落地的只有 `project_analysis/003_mock_schema.sql`（建 `mock` schema） |

**测试**（现有基线，2026-12-22 实测）

| 目标 | 数量 | 需要改动 |
|---|---|---|
| `cargo test -p rds-mock` 单元 | 245（含视图 140） | 场景态相关约 20 项已随 M3 重写完毕 |
| 引擎集成 | 36 | 4 条直写 `write_temp_table_to_database` 的用例已随死代码删除 |
| 持久化 / 历史 / 清理 | 5 / 4 / 2 | M4 做时重写持久化 5 项 |
| workbench 装配 / 任务 / 取消 / 面板探针 | 14 / 11 / 1 / 1 | ✅ 已按新落库语义整份重写 |

**文档**：`mock-architecture.md`（D43/D44 与 §2 三层模型、§4.3 场景流、§11 映射）、`mock-user-guide.md`（工作集/场景/关系语义、三出口口径）、`README.md`（代码地图与表结构）。原型 `mock-prototype.html` 已按三层重画。

---

## 12. 已定 / 待定

**已定（2026-12-22）**

| # | 结论 |
|---|---|
| A1 | **工作集只有一套**：它就是「全部设计的表」，不是可切换的命名单元（**v4 修正**，作废 v2/v3 的「多套」） |
| A2 | 关系是逻辑关系：只在生成时算取值域，落库不建 FK |
| A3 | 旧 `project.db` 数据直接删除，不迁移（`010` 里 DROP 后重建） |
| A4 | 导出与草稿箱都不删临时表；落库成功才删 |
| A5 | 导出/草稿箱文件名逐字用表名，撞名加 `(2)`、`(3)`，不加前后缀 |
| A6 | 导出只走 DuckDB 一条路（不做纯 Rust 编码器） |
| A7 | 场景不取消，是工作集的分组（多套）；最小设计单元是表 |
| A8 | 表全局复用，场景持有引用；一张表可被多个场景使用 |
| A9 | **默认场景不可删除、只能改名**；表不必归属任何场景（v5）。**D45 修正**：默认场景**不再是落库兜底落点**——工作集落库恒进 `mock` schema，与场景无关 |
| A10 | **D45 定稿**：落库 schema 由出口决定——工作集（单表 / 多选表）→ `mock`（分析库初始化时由 `003_mock_schema.sql` 建好）；场景集（单 / 多选）→ **场景名 = schema 名**（一对一、不许另填、不许空名 / 重名）。schema 内撞名 → 弹框「覆盖（`CREATE OR REPLACE`）」或「用户自己填新表名」；**不做数据追加** |
| A11 | **落库只是出口之一**，与草稿箱、导出文件等权，不做流程必经、不做特殊化 |
| A12 | 删场景不默认删分析库 schema，给非默认勾选框 |
| A13 | **工作集不设实体表**：`mock_tables` 的全集就是工作集（v4 新增） |
| A14 | **删场景 = 删容器**：只删 `mock_scenes` 行与 `mock_scene_tables` 引用；表定义（`mock_tables` / `mock_table_columns`）与它们的临时表都不动 |
| A15 | **D45 修正**：工作集多选表落库**恒进 `mock`**（不追问、不置灰）；场景多选落库各自进「场景名」schema，没表的场景跳过并在回执里说明 |
| A16 | **删一张被场景引用的表**：先列出引用它的场景与依赖它的列，确认后一并移出引用再删表（不静默级联、不阻断） |
| A17 | **表名项目内唯一**。⭐ 状态：M4 未做，`mock_tables` 唯一索引还不存在；当前由内存态 `free_table_name` 避让（撞名追加 `_2`）。要两个规模就建 `orders_debug` / `orders_stress`——`ref_table`、落库表名、导出文件名三处都以名字为准，同名会歧义 |
| A18 | ~~中央只编辑一张表（删掉多 tab 机制）~~ **未采纳**：中央仍是一张表一个 tab（`open_table_detail_by_id` + dock 多 tab）。本设计稿 v5 之后未再提，按现状理解即可 |
| A19 | **历史存场景名快照**：`mock_runs` 存 `scene_name` 快照 + 可空 `scene_id`；场景删了，历史仍显示「（已删除）订单域」，表名列表照旧可读（**默认采纳，待确认**） |
| A20 | **模板加载撞名 → 复用同名表**：模板只是同一张表的另一种写法，加载即覆盖列定义，不新建 `xxx (2)`（**默认采纳，待确认**） |
| A21 | **运行日志最近 200 条**（UI 展示仍取最近 20） | 
| A22 | **场景数量不设硬上限**，超过 12 个时在「＋」旁提示一句 |

**已关闭**

| # | 问题 | 结论 |
|---|---|---|
| Q1 | 删场景时它的临时表要不要一起清 | **不清**。删场景只删容器（A14），临时表留着，下次生成同名表本就会先 `DROP IF EXISTS` |
| Q2 | 模板加载成场景时表名冲突怎么办 | 复用同名表（A20） |
| Q3 | 运行日志保留多少 | 最近 200 条（A21） |
| Q4 | 场景数量上限 | 不设硬上限、超 12 个提示一句（A22） |

> A17–A22 是 2026-12-22 我在用户离线时按推荐值写入的默认口径，**标注「待确认」**；用户回来点头即转正，改主意直接改这一张表即可。

---

## 13. 附：与洞察工作集的对照

| 能力 | 洞察 | 本方案 |
|---|---|---|
| 容器 | `InsightSetEntry` 集合（源表/结果集/文件三来源） | 工作集（唯一，= 全部表）+ 场景 `mock_scenes`（多套分组） |
| 保护名单 | `protect/unprotect`，集合内临时表跳过 TTL（`temp_table.rs:279-315`） | 不需要：Mock 档本就无 TTL（`temp_table.rs:109`） |
| 超限提示 | `insight.work_set_limit`（默认 30） | 可选：场景数 > 12 提示一句 |
| 动作 | 对比 / 关系排查 / 归档 | 生成 / 落库（schema）/ 导出 / 新建场景 |
| 多选 | `working_set` 多选链路 | 场景即「一组表」，比多选更稳 |

注意：洞察的 `working_set` **多选 UI 链路已于 2026-12-20 整体退役**（`docs/architecture/layout/panels-modules.md:65`）。本方案借的是「容器 + 分组」的语义，不借那套交互。
