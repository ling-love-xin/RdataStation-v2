# 数据对象面板：源层带列 + 表源登记（开发计划）

> 2026-12-23。口径来源：与用户逐条对齐的三轮讨论 + 本机实证（探针已跑完并删除）。
> 本文是当时的开发计划；落地后的当前结构以 `data-objects-architecture.md` 与 `data-objects-invariants.md` 为准。
> 2026-12-26 更新：行内身份 pill 已全部删除；状态色为成功绿 / 失败红 / 未挂载中性灰；`duckdb_schemas()`
> 用于保留已挂载 catalog 下的空 schema；空 schema 可展开并显示空态，未挂载 / 未连接的源与文件源根不展开；
> 除顶部工具栏向导外，新增 / 编辑入口统一开单源表单；表组与文件组提示改为标题后短文本。失败 SQL 不进结果槽。
> 下文若仍有「未登记 / 结果集 / 载入小标」或“右侧 ⓘ”等计划期表述，仅作历史刀序记录，不再是现行 UI 口径。

## 0. 已确认的口径（不再讨论）

| # | 口径 | 来源 |
|---|---|---|
| 1 | 源层元数据**直接读 `duckdb_xxxx()`**，不自建一层清单投影；顺序恒为 `catalog → schema → 表/视图 → 列` | 用户：与导航栏对齐 |
| 2 | 列**并进面板**（第 4 层） | 用户本轮 |
| 3 | 远端 ATTACH 源的列**会**出现在 `duckdb_columns()` 里 | 用户真机实测 |
| 4 | 表源撞名**直接覆盖**，不做"收养" | 用户 |
| 5 | `rds_tmp` 重启即消失 ⇒ **不存在"库里有表、登记表无记录"**这种现场，不需要 adopt 入口 | 用户 |
| 6 | 分析档「取全部」**只做确认、不设上限**（不引入 `FetchAllBudget`） | 用户 |
| 7 | 查询产物**不落表**；落表是用户在表层确认表名后的动作 | K10d（已提交 `00f52456`） |
| 8 | **只要"加载"了，就必须展示到字段**——源 / 表 / 文件三段一致 | 用户本轮 |

## 1. 本机实证（决定方案宽度的硬事实）

DuckDB 1.2.0（crate `1.20001.0`），`DESCRIBE SELECT * FROM duckdb_xxxx()` 的真实列：

| 函数 | 可用列（摘掉 `*_oid` / `tags`——`tags` 实测恒空 MAP，oid 重载即变） |
|---|---|
| `duckdb_tables()` | database_name, schema_name, table_name, **comment**, **internal**, temporary, has_primary_key, **estimated_size**, **column_count**, index_count, check_constraint_count, **sql** |
| `duckdb_views()` | database_name, schema_name, view_name, **comment**, **internal**, temporary, **column_count**, **sql**, is_bound |
| `duckdb_columns()` | database_name, schema_name, table_name, column_name, **column_index**, **comment**, internal, **column_default**, **is_nullable**, **data_type**, character_maximum_length, numeric_precision, numeric_scale, is_generated, generation_expression |
| `duckdb_schemas()` | database_name, schema_name, **comment**, internal, **sql**, parent_schema |
| `duckdb_databases()` | database_name, **comment**, internal, type, path, readonly |

覆盖与成本（实测）：

- `duckdb_columns()` **覆盖普通表 / 视图 / TEMP 表**（`memory｜main｜t` 与 `temp｜main｜t` 两种都在）。
- `column_index` = **声明序**（`CREATE TABLE t (b INT, a VARCHAR)` → `b=1, a=2`），列序是信息，不许按名字排。
- 1000 张 × 8 列：对象清单 1000 行 **47 ms**，列清单 8000 行 **85 ms**——一次 `collect` 全读，不需要按表懒加载，也不扫任何数据文件。

## 2. 刀 A：对象清单加宽（含列，源 / 表 / 文件三段统一）

### A1 `crates/engine/src/duckdb/catalog.rs`

- 新类型：

```rust
pub struct CatalogColumn {
    pub name: String,
    pub ordinal: i64,        // column_index，装配时按它升序
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub comment: Option<String>,
}

pub enum CatalogObjectKind { Table, View }

pub struct CatalogObject {
    pub schema: String,
    pub name: String,
    pub kind: CatalogObjectKind,
    pub comment: Option<String>,
    pub estimated_size: Option<i64>,   // 视图没有
    pub column_count: i64,
    pub sql: Option<String>,           // 视图定义 / 表 DDL
    pub temporary: bool,
    pub columns: Vec<CatalogColumn>,   // 升序按 ordinal
}
```

- 新入口 `pub fn objects_by_schema() -> BTreeMap<String, Vec<CatalogObject>>`：
  - 三条查询（tables / views / columns）都带 `WHERE internal = false`（替掉现在硬编码的 `information_schema` / `pg_catalog` 名单）；
  - 列按 `(database_name, schema_name, table_name)` 归到对应对象；找不到宿主对象的列丢弃（视图/表刚被删的竞态）；
  - 全部 `ORDER BY database_name, schema_name, 名字, column_index`。
- `tables_by_schema()` **已删**：唯一消费者就是面板 collect，换成 `objects_by_schema()` 之后没人再要"只有三列"的版本。要对象清单就取带列的那份，不留两套。
- 失败口径不变：读不到就 `unwrap_or_default()`（面板退化为空段），不 panic。

### A2 面板装配 `crates/workbench/src/components/data_objects/mod.rs`

- `Collected.catalog_tables: BTreeMap<String, Vec<(String, String)>>` → `catalog_objects: BTreeMap<String, Vec<CatalogObject>>`。
- `assemble_registered_node`：表/视图叶下挂**列叶**（`loaded = true`，内联）。
- 新增 `NodeKind::Column`：图标取"列/字段"类（落地前先 grep `vendor/gpui-component` 的 `IconName` 变体名，别凭记忆写）。
- 列节点形态：
  - `Object.key = "col:{alias}|{schema}|{table}|{name}"`（身份带表，列名可重名）
  - `name` = 列名，`note` = `data_type`（有注释时 `data_type · 注释`）
  - `sql_ref` = 带引号的列名 → 拖进编辑器落的就是列名
  - 悬停：`nullable` / `default` / `comment`（不铺在行上，面板窄）
- 表节点补上 `comment`（现在 note 只有 `alias.schema`），`kind=View` 与 `kind=Table` 用不同图标。
- 同一份 `catalog_objects` 也供 `assemble_analytics_node` / 文件源节点使用：**统一挂列**，零额外查询。

### A3 守护测试（防 DuckDB 升级后静默漂）

`crates/engine/tests/catalog_metadata_columns.rs`（新）：

1. `meta_columns_we_read_exist`：对 `duckdb_tables()` / `duckdb_views()` / `duckdb_columns()` 做 `DESCRIBE`，断言我们 SELECT 的每个列名都在——升级换了列名就红。
2. `columns_keep_declaration_order`：建 `(b INT, a VARCHAR)`，断言装配出的列序是 `b, a`。
3. `internal_objects_are_filtered`：`information_schema` / `pg_catalog` 不出现在清单里。
4. 面板侧（workbench 单测）：四层树形状、视图的 `sql` 可读、表有注释时 note 拼法。

### A4 三段统一到字段

同一份 `catalog_objects`（含列）驱动三段，形态各异但**末层都是列**：

| 段 | 层级 | 列的来源 |
|---|---|---|
| 源 | `catalog → schema → 表/视图组 → 表/视图 → 列` | `duckdb_columns()`（远端 ATTACH 源经用户真机验证也有） |
| 表 | `表 → 列`（平铺一层，垫 schema 层是多余的：它们都在 `memory.rds_tmp`） | 同上，`database = memory`、`schema = rds_tmp` |
| 文件 | `文件源 → 表/视图组 → 表/视图 → 列`（文件源行本身就是 schema，不垫 schema 层） | 同上（`memory.src_*` / `project` / `global`） |

- 三段都不为"列"单开查询：`collect` 时那一次 `duckdb_columns()` 全实例读回（实测 8000 列 85 ms）。
- **展开只翻这份快照**（2026-12-23 `59fee38d`）：不存在懒加载通道，`loaded` 只表示「在不在快照里」。
- **没有对应 DuckDB 表的节点不展开列**：未加载的表源记录 / 未挂载的文件源不提供对象树展开，避免把“尚未加载 / 挂载”误呈现成“这张表没有列”。（parquet 快照 / 按需型资产这批节点已随 2026-12-23 口径退出面板，不再是这里的例外。）
- 表层“记录在、表不在”的表：不伪造列；重新加载、删除等动作走右键菜单，失败原因由状态色、副标题或属性入口承载。

### A5 不改的东西

- 源层**始终显示**（不沉底）、各段独立滚动、首层左缩进 12px —— 既有布局不动。
- 既有两条过滤不动：源层不显示 `memory` 整库；表层只显示 `memory.rds_tmp` 里的东西。

### A 落地记录（2026-12-23，`feat(panel)` 一刀）

> **口径变更（`88a24182`，同日）**：文件段不再出资产行。`cas:<sha>` parquet 快照 / 「按需型」资产
> 这一档在本仓不存在——凡是要进面板的文件都先登记成文件源；文件段改「一个文件源一棵子树」
> （内置 `project` / `global` 与用户 `src_*` 同一套，表/视图 → 列）。因此上面 A/A5 里
> 「parquet 快照不展开列」这类例外不再有意义；`file_asset_is_analytic` / `asset_blob_present`
> 与 `Object.asset_schema` 一并删除，`asset_sql_ref` 只留物理表形态。

实际落地的形态（与上面计划的差异都写在这里，后来者以本节 + 代码为准）：

1. **取宽**（`crates/engine/src/duckdb/catalog.rs`）
   - 新增 `CatalogObjectKind { Table, View }`、`CatalogColumn { name, data_type, nullable, default, comment }`、
     `CatalogObject { schema, name, kind, comment, estimated_size, column_count, sql, temporary, columns }`；
   - `objects_by_schema()` 三条查询（`duckdb_tables()` ∪ `duckdb_views()` / `duckdb_columns()`），都带
     `WHERE internal = false`；列按 `ORDER BY … column_index` 归到宿主对象，宿主不在就丢；
   - `tables_by_schema()` 删除（无消费者）。
2. **装配**（`crates/workbench/src/components/data_objects/mod.rs`）
   - `Collected.catalog_tables` → `catalog_objects`；
   - 统一入口 `column_nodes(alias, schema, names, parent_key, group, mounted, collected)`：
     三段都用它，名称给候选集（`Object.name` + key 里 `:` 之后的 raw 名，兼容 `persistent:` 的装饰名）；
   - 挂列四处：`assemble_registered_node`（`Group::Source`）、`assemble_analytics_node`
     （alias = `PROJECT_BASE_ALIAS`）、`assemble_file_source_node`（alias = `memory`，
     schema/表名从 `filesrctable:{schema}|{table}` 反解）、`assemble_node` 的 `Group::Table` 分支
     （`memory.rds_tmp`，结果集 / 载入表）；
   - `NodeKind::Column` 新增，图标 `icons/columns-3.svg`（与导航栏列节点同图）；
     列叶 `key = "{父key}|col:{列名}"`、`name` = 列名、`note` = `data_type`、
     `sql_ref` = 带引号列名（拖拽插入 / 复制引用名都走它）。
     > **2026-12-23 晚些的收口**（`29bb472f` / `d0b51d46`）：列叶的 `note` 改为**列注释**
     > （`duckdb_columns().comment`），类型挪到最右格 `Node.stat`；同一刀还给所有行定了三栏口径，
     > 详见 `data-objects-architecture.md` §5.2c 与 `data-objects-invariants.md` 文末「面板收口四刀」。
3. **右键菜单**（`crates/workbench/src/panels/data_objects_tab.rs`）
   - 列行只留「复制引用名」（= 复制列名）+ 挂载后的通用动作里与"对象身份"相关的一律不摆
     （打开编辑器 / 洞察 / Mock / 导出 / 草稿 / 归档 / 属性）；
   - 表行新增「复制列清单（N 列）」（按声明序逗号拼接）。
4. **守护测试**
   - `crates/engine/tests/catalog_metadata_contract.rs`（5 项）：三个目录函数必须还带我们 SELECT 的列名、
     `column_index` 是声明序、`internal = false` 挡掉 `information_schema` / `pg_catalog`；
   - 面板侧：`loaded_objects_carry_column_leaves`（源层 + 表段都挂出列、列序、引用名）、
     `unloaded_object_has_no_column_leaves`（元数据没有就不编造）。
5. **顺带清掉**：`crates/workbench/tests/zz_fixture_probe.rs`（gitignore 的陈旧探针，引用已删除的
   `DataSourceService::with_analysis_db`，让 `--tests` 编译不过）。

## 3. 刀 B：表源登记 + 设置「表」tab

### B1 迁移 `057_analysis_table_sources.sql`

```sql
CREATE TABLE IF NOT EXISTS analysis_table_sources (
  id            TEXT PRIMARY KEY,
  table_name    TEXT NOT NULL UNIQUE,
  comment       TEXT NOT NULL DEFAULT '',
  kind          TEXT NOT NULL,                     -- 'result' | 'load'
  sql_text      TEXT NOT NULL,                     -- 配方：产生这份数据的原句
  requires_json TEXT NOT NULL DEFAULT '[]',        -- 依赖清单
  auto_alias    INTEGER NOT NULL DEFAULT 0,
  last_error    TEXT,
  created_at    TEXT NOT NULL
);
```

`requires_json` 实际落地的元素有三种（以 `crates/engine/src/duckdb/temp_table/requires.rs` 为准）：

| 元素 | 指什么 | 词汇表来源 |
|---|---|---|
| `{"kind":"catalog","catalog":"mysql_src"}` | 挂在实例上的源别名 | `catalog::attached_aliases()`（常驻库除外） |
| `{"kind":"file_source","schema":"src_sales"}` | 文件源 schema（`<src_x>.表` / `memory.src_x.表`） | `analysis_file_sources` 登记行（内置不记） |
| `{"kind":"temp","table":"orders_clean"}` | **别的表源记录**（不是「`rds_tmp` 里的任何表」） | `analysis_table_sources` 登记行 |

早期草案里的 `schema` / `table` 粒度与 `memory` 这个名字都没落地——重挂只要知道**别名**，
`rds_tmp` 就是内存库自己。

顺手补文档债：`docs/architecture/layout/data-objects-architecture.md` §9 迁移索引只列到 `052`，补 `053`–`057`。

### B2 store 层 `crates/engine/src/persistence/analysis_table_sources.rs`

- `upsert(row)`：`ON CONFLICT(table_name) DO UPDATE SET comment, kind, sql_text, requires_json, last_error`（**撞名直接覆盖**，`id` 不动）。
- `list()` / `by_name(name)` / `rename(name -> new_name)` / `delete(id)` / `set_error(name, err)`。
- 事务仍归 DuckDB 管：这张表只承载**配方**，不参与建表/删表的事务。

### B3 落表链路

- 入口：表层右键 / 设置页「表」tab 的"新建" → 先要名字（`[a-z0-9_]{1,32}`、不以数字开头、避 DuckDB 关键字）→ 预览建表 SQL → 确认。
- 执行：`DROP TABLE IF EXISTS memory.rds_tmp."<name>"`（覆盖语义）→ `create_from_sql(handle, sql, name)`（`engine/src/analysis/result_set.rs:111`，已在，K10d 下就是"用户确认落表"的原语）。
- 写记录顺序：**先建表成功、再写记录**；建表失败不写记录（首次），或写 `last_error`（覆盖已有记录时）。

### B4 表层改成"记录驱动"

- 表层名单来源从 `list_result_sets()` + `list_loaded_tables()` 改为 **`analysis_table_sources` 记录**；
- "表在不在"仍由库判（`duckdb_tables()` 里 `memory.rds_tmp` 有没有这个名字），用于三态：已加载 / 未加载 / 上次加载失败（`last_error`）；
- 口径结果：**手写 SQL 跑出的匿名结果集不进表层**（与"查询产物不落表"一致）；
- 改名 = `ALTER TABLE memory.rds_tmp."旧" RENAME TO "新"` + 更新记录；删除 = `DROP TABLE IF EXISTS` + 删记录；
- 两者都先查引用：反查 `requires_json` 里有没有指向它的条目 → 弹"影响 N 处"让用户决定，不阻断。

### B5 设置窗口第 5 个 tab「表」

原计划与实际落地不一致的两处（以实际为准）：**没有「依赖数」列**（依赖清单在面板属性窗的
「配方依赖」行里看，不在这张表里摊开），**没有「新建」与「改注释」**（表源只能由落表产生，
配方保存后只有表名可改）。

实际列 / 动作（代码：`add_source::registry_view::tables_table`）：

- 列：表名 / 注释 / 类型（结果集·载入）/ 状态（已加载 · 未加载 · 加载失败）/ 上次错误 / 操作；
- 操作：重新加载、改名（未加载时禁用，库里没有名字可 `ALTER`）、删除；
- 云 tab 保持"等待后期实现"占位。

### B 落地记录（2026-12-23）

落地时的编号与本节标题的小差异，按下表对照，别按编号找代码：

| 提交 | 对应本文章节 | 落地内容 |
|---|---|---|
| `05073b8c` | §3 B1 + B2 | 迁移 `057_analysis_table_sources.sql` + `crates/store/src/persistence/analysis_table_sources.rs` 全套 CRUD（4 项单测） |
| `97b93076` | §3 B4（表层记录驱动） | 表段改记录驱动 + 三态 + 重新加载 + 改名/删除双向同步 + 列行菜单闸门（workbench lib 353 ✓） |

与计划的偏离（都是实证逼出来的）：

1. **新增 `run_into_temp_table_named` / `create_from_sql_named`**：原 `create_from_sql` →
   `run_into_temp_table` 会生成 `tmp_q_<描述>_<时间戳>_<随机>`，记录里的表名与库里的表名永远对不上
   （改名联动、删记录 = DROP 表、重载全都失效）。named 版用记录里的裸名 + `DROP TABLE IF EXISTS` 覆盖语义，
   单测 `run_into_temp_table_named_keeps_the_user_name_and_overwrites`。
2. **重载失败只写 `last_error`，不删记录**：配方是用户资产，失败可重试。
3. **删表与销记录是同一条动作**：表本来不在（重启后）也照样销记录——语义是"这张表我不要了"。
4. **`last_error` 不参与"配方冻结"**：冻结的是 `sql_text` / `kind` / 表名之外的一切。

## 4. 刀序、依赖、验收

| 刀 | 内容 | 依赖 | 验收 |
|---|---|---|---|
| A | catalog 加宽 + 面板 4 层 + 守护测试 | 无 | engine/workbench 单测全绿；手测：`analytics → schema → 表 → 列`，列序与 `DESCRIBE` 一致 |
| B1 | 迁移 057 + store CRUD | 无（可与 A 并行） | up 幂等；CRUD 单测；撞名覆盖后 `id` 不变 |
| B2 | 落表链路（确认名字 → DROP → 建表 → 写记录） | B1 | 建表失败不写记录；覆盖时 `last_error` 落库 |
| B3 | 表层改记录驱动 + 改名/删除联动 + 引用提示 | B2 | 重启后表层名单仍在、表不在显示"未加载"；改名后表名与记录一致 |
| B4 | 设置「表」tab | B3 | 表单校验、预览 SQL、引用提示三态 |

## 5. 风险与未决

1. **图标名**：`NodeKind::Column` 的图标要在 vendor 里查实（0.13.0 的 `IconName` 变体正在被另一路改动牵动，落地前 grep，不凭记忆）。
2. **渲染成本**：文件源可能上千表，挂列后节点数上万。
   **已定（2026-12-23 `59fee38d`）**：树在 `collect` 时一次装成（含列），展开只翻本地节点、不触发查询；
   宿主面板用 `expanded` 集合控制铺开，上万节点的构建成本随每次 `refresh` 走一遍——
   若实机卡顿，下一步才做「按展开态懒装 `children`」，账要先用量测说话（这一刀没做，别当已做）。
3. **`duckdb_schemas().sql` 对 ATTACH 源的含义**：本机只验了 `memory`，远端源的 `sql` 可能是空——面板不依赖它，只做"可选显示"。
4. **表源的 `kind`**：`result` / `load` 两档先够用；将来若出现"从资产复制出来的表"，再加第三档，别提前设计。

### 5.1 落表入口：已定为「进入分析引擎」窗口（2026-12-23 收口）

B4 落地时表层只读 `analysis_table_sources` 而**没有任何写入入口**（分析档 K10d 之后产物不落表，
`spill: None`）——这个缺口现在补上了，形态是用户拍板的**一个窗口**，不是状态栏按钮、也不是面板里"新建"：

- 窗口标题 **「进入分析引擎」**（不叫"落表"、不叫"持久化"）；
- 字段**只有两个**：**表名** + **注释**；
- 两档去处：**临时表**（`memory.rds_tmp`，撞名直接覆盖）/ **持久表**（项目分析库 `analytics` 的 `main`
  schema，撞名**不覆盖**、报「项目分析库已存在表 X」让用户改名）；
- **一律无前缀**：用户给什么名字就落什么名字；
- 入口：**结果集右键（网格 + 标签）** 与 **源表行右键**；
- 资产不进这个窗口：资产只有两个入口——**草稿箱**，与**数据对象面板对 `analytics.main` 已有表的
  「归档为表资产」**。

落地位置（本仓实证，按代码找，别按编号找）：

| 面 | 文件 | 要点 |
|---|---|---|
| 窗口 | `crates/workbench/src/components/engine_table_dialog.rs` | 两个 `Input`（表名预填建议名、注释）；按钮 `取消` / `持久表` / `临时表`(primary)，回车 = 临时档；**同步**执行（与 `reload_table_source` 同口径），成功后 `analysis_table_sources::upsert` |
| 引擎原语 | `duckdb/temp_table/temp_table.rs::rename_temp_table`、`analysis/result_set.rs::materialize_cells_named` | 落表 = 先按系统名物化、再改名（不重搬数据）；改名撞名先 `DROP TABLE IF EXISTS` |
| 持久档 | `analysis/persist_jobs::with_project_write_connection` + `promote::write_shared_temp_to_project(PromoteMode::Create)` + 尽力 `COMMENT ON TABLE` | 撞名报错不覆盖 |
| 跨层接缝 | `workbench::editor_seam::EngineTablePort` / `panels::shared::engine_table_slot` | 编辑器宿主装端口，窗口本体留在 workbench |
| 结果集入口 | `result_panel::{ports::ResultRequest::EnterEngine, grid/menu.rs, sets.rs}` | 网格与标签右键同一条请求；开窗要 `&mut Window`，故走 `action_queue` 入队、宿主 drain 时开窗 |
| 宿主 | `app::editor_result_actions::{open_enter_engine, staging_table_name, materialize_named}` | 先把这份结果物化成一张暂存临时表（系统名），窗口确认后改名或搬去项目库；`consume = true` 时丢掉暂存 |
| 源表行入口 | `panels/data_objects_tab.rs::build_menu` | 判据：表叶（key 里两级管道）+ `Group::Source` + 已挂载 + 有引用名；`kind = Load`，配方 = `SELECT * FROM <引用名>` |

### 5.2 前缀与旧持久化通道：全部退役（2026-12-23）

无前缀不是"改个命名"，它连带废掉整条按前缀认表的链路，一并删掉：

| 删的东西 | 原用途 | 为什么必须删 |
|---|---|---|
| `promote::PERSIST_PREFIX` / `persistent_table_name` | 生成 `res_<描述>_<时间戳>` | 命名权归用户，机器名不再存在 |
| `analysis::persistent::{list,drop}_persistent_tables` | 按前缀列/删持久表 | 无前缀可依，且生产无调用者；该文件只留 `project_analysis_db_path` |
| `services::persist_jobs` 的异步落库层（`submit` / `PersistRequest` / 结果槽 / UI 泵） | 结果集后台落项目表 | 落表已是用户当场确认的一步，同步做完；`workspace::ensure_persist_pump` 只留归档回执 |
| `components::archive_dialog` + `services::archive_jobs` | 源表 → 项目库的确认窗 + 后台 CTAS | 入口换成「进入分析引擎」，两套 CTAS 链合并为一条 |
| `services::load_jobs` | 源表载入内存的后台通道 | 零调用者 |
| `components::result_set_actions::persist_to_project` | 结果集 → 项目表 | 同上，入口统一 |
| `source_picker` 的 `persistent_table_*` / `split_persistent_tables` / `is_persistent_table` | 选择器里把持久表单列一段 | 库里已无从区分；改 `visible_analysis_tables`（只滤 `arc_*` / `wrk_*` 快照表） |
| 面板 `analytics` 节点的 `persistent:` 身份与前缀备注 | 「结果集落库 · 可删除释放空间」 | 一律 `project:` + 「未登记」小标（行内中间格只放对象注释，2026-12-23 晚些起） |
| `workbench/tests/persist_result_table.rs` | 前缀命名 / 落库契约 | 随被删函数一起删 |

**已完成（2026-12-23）**：`requires_json` 记依赖 + 重载前挂回。
早期设想的 `{"channel":"accelerated|federated","primary":"<别名>"}` 没采用（通道是编辑器的事，
表源只关心「点到了谁」）：

- `bbc3d1ca`：`engine::duckdb::temp_table::requires`（`RecipeDep::{Catalog,Temp}`、`extract` 文本级提取、
  `dependents` / `temp_dependents` 反查 + 10 项单测）；`catalog::temp_table_names()`；
  `engine_table_dialog` 落临时档时写 `requires_json`；属性窗加「配方依赖」行；
  改名对话框 / 面板删除确认追加「有 N 张表把它当原料」影响面（只通知）。
- `36de8974`：`reload_table_source` 重跑前按 `requires_json` 把缺的 catalog 按登记行
  `mount_connection` 挂回；挂不上 / 没登记的进失败原话（`缺源：…`），缺的临时表不递归重载、
  只在失败时点名（`配方还依赖未加载的临时表：…`）。
- `242ee0f7`：依赖种类补第三种 **文件源**（`{"kind":"file_source","schema":"src_sales"}`，`<src_x>.表`
  与 `memory.src_x.表` 都认）；重载时缺的文件源按登记行 `sql_text` 重装（幂等 DDL）；
  删源 / 改别名 / 删文件源的路径接上反查通知（`catalog_dependents` / `file_source_dependents`）。
- 未覆盖：远端源结构变化导致配方失效，仍走 `last_error` 三态如实呈现，不做自动修配方。

**已有相关设计（避免重复造）**：
- `docs/architecture/analytics/analysis-engine-design.md:105`：`Group::Table` = `memory.rds_tmp` 下的临时表（结果集 / 载入副本）。
- `docs/reports/analysis-engine-data-panel-audit-2026-11-27.md:69`：「临时表 / 结果集」闭环，落点钉 `memory.rds_tmp`。
- `docs/architecture/database/session-fetch-writeback-plan.md`：结果集落表档（96 MiB 阈值 spill）与类型翻译层。


## 6. 与已完成工作的接缝

- K10d（`00f52456`）已把分析档改成"不落表 + 窗口续取"，`create_from_sql` 现在**无生产消费者**，正是 B3 要接的原语；本轮不动它。
- 「取全部不设上限」= 现状即是（结果区的确认浮层 → `FetchDirective::everything()`），**无需改代码**，仅在 `fetch-contract` 相关文档里把分析档这条口径写明。

## 7. 收口四刀（2026-12-23，`59fee38d` → `45cc661f` → `29bb472f` → `d0b51d46`）

四刀都在「面板自己不查库、只摆快照」这一条上收口，落地细节以代码为准：

| 刀 | 提交 | 改了什么 | 净变化 |
|---|---|---|---|
| 1 | `59fee38d` | 展开收口到 DuckDB 元数据快照：删 `services/source_kids_jobs.rs`、面板 `request_source_children` / `apply_kids` / `loading_sources`、`Node.source_ref` / `catalog` / `Node::remote` / `attach_children`；`ensure_source_kids_pump` 改名 `ensure_receipt_pump`（只剩导出回执） | +135 / −847 |
| 2 | `45cc661f` | `NodeKind::Folder` + `folder_nodes()`：schema 下按 `NavFolder::{Tables,Views}` 出组，空组不出行、组默认展开、组 key `\|/tables` `\|/views`、叶子 key 不变；`catalog_object()` 收成一处回查 | +184 / −44 |
| 3 | `29bb472f` | 行内三栏：`Node.stat`（最右统计 / 列类型）+ 中间格改注释；渲染按导航槽位（`NAV_NAME_MIN_W` / `NAV_NAME_MAX_W` / `NAV_COMMENT_SUBLINE_W`） | +204 / −23 |
| 4 | `d0b51d46` | 属性窗：去掉退役 `persistent` 判据、补 `ObjectFacts`（注释 / 估算行数 / 列数 / 定义）、清「全局库是另一个文件」等文案债 | +126 / −23 |

验收口径：`cargo check -p rds-app` 干净；`cargo test -p rds-workbench --lib` 348 通过（新增
`folders_group_tables_and_views_without_empty_groups`、`rows_carry_comment_in_the_middle_and_stats_on_the_right`）。
已知旁路红灯：`crates/workbench/tests/insight_source_real.rs` 因另一路的 `SqlExecuteOptions.params`
新增字段未跟进而编译失败（与面板无关，留给该路处理）。

## 8. 配方依赖三刀（2026-12-23，`bbc3d1ca` → `36de8974` → `242ee0f7`）

表源从「只有一句 SQL」补到「能冷启动复现」：配方知道自己点了谁，重载前把源 / 文件源装回来，
改动前告诉受影响的表。

| 刀 | 提交 | 改了什么 |
|---|---|---|
| 6a | `bbc3d1ca` | 新增 `engine/src/duckdb/temp_table/requires.rs`（`RecipeDep` / `parse` / `render` / `extract` / `dependents` / `temp_dependents` + 10 项单测）；`catalog::temp_table_names()`；`land_temporary` 写 `requires_json`；`ObjectFacts.requires` + 属性窗「配方依赖」行；改名 / 删除前反查影响面（只通知） |
| 6b | `36de8974` | `reload_table_source` 重跑前按依赖挂回缺的 catalog（`mount_connection`，owner `data_objects`）；缺失临时表只点名不递归 |
| 6c | `23fda0f3` | 词汇表收回「表源」本身（不再取 `memory.main` / 非表源产物） |
| 7 | `242ee0f7` | 第三种依赖**文件源**（`file_source`）+ 重载按登记行 `sql_text` 重装；删源 / 改别名 / 删文件源接反查通知（`catalog_dependents` / `file_source_dependents`） |

提取是**文本级**不是血缘分析（剔除 `'…'` / `--` / `/*…*/`，只认「标识符后跟点」的 catalog 别名、
文件源 schema 限定、`rds_tmp.<表>`、已知表源裸名；`memory` / `system` / `temp` / `analytics` 不记）。
宁漏不错：把字面量误当依赖会让重载去挂一个不存在的源。

验收口径：`cargo check -p rds-workbench` 干净；`cargo test -p rds-workbench --lib` 348 通过；
`cargo test -p rds-engine --lib requires` 14 通过。真机端到端（依赖真写进列、改名 / 删源提示观感）尚未跑。

