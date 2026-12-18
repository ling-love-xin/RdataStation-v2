# 数据对象面板修订（2026-12-18）

> 上位规格：`data-objects-invariants.md`（第 1–42 条，2026-12-18 已按本方案改写）、
> `analysis-sources-spec.md`（源的登记与归段）。本文只记**本次修订本身**：为什么改、
> 改成什么样、按什么顺序落地、怎么验、怎么退。铁律原文以 invariants 为准，本文不重复抄。
>
> **2026-12-19 补记**：本修订里"源段四层 + 行尾唯一挂载位"的**树形与层级仍然有效**，
> 但所有**加源入口**（挂载 / 卸载 / 重新挂载 / 登记 / 选源器旁路 / 工具栏两粒按钮）
> 已随「加源」整套设计下线、等重设计；`analysis-sources-spec.md` 已标废弃。
> 读本文 §2.1 时，把"只有这一层有 挂载 / 卸载"理解为**设计意图的承载位置**，不是当前的 UI 事实。

## 1. 改之前的四个病灶

| 现象 | 代码事实 | 用户侧后果 |
| --- | --- | --- |
| 源段只有三级（连接 → `catalog.schema` 合成的一层 → 表） | `data_objects::conn_schema_groups` 把 catalog 与 schema 拼成一个层名（`mod.rs:1380`），叶子 note 也是 `catalog.schema`（`source_table_object`，`mod.rs:1310`） | 挂上之后的**别名（catalog）看不见**，用户不知道该在 SQL 里写哪个限定名，更没法改 |
| 同一张表出两行 | 资产行走 `asset:<resource_id>`（`mod.rs:973`），库表行走 `persistent:` / `project:`（`mod.rs:918`/`937`） | 选中一个等于选中两个；「这张表到底是不是资产」说不清 |
| 表段混进分析库的表 | 表段 = analytics 表（`project:`/`persistent:`）+ 表型资产 + `result:` + `load:` | 「表」这段既不是临时表、也不是资产，混成一锅 |
| 文件段平铺所有版本 | 文件型资产按 `asset:` 出行、`f_*` 另出 | 版本号散在行上，用户以为能选旧版 |

外加一处误读：执行通道列写「→ 联邦」，容易被理解成"分布式执行器"。实际是**多源查询**：
每个源各挂一个 catalog，一条 SQL 里跨 catalog 关联，执行仍在本进程的 DuckDB 实例里。

## 2. 目标模型（三段各答一个问题）

### 2.1 源段：分析实例的 catalog 树

层级固定四层，**与数据导航栏同形**：

```
连接名（只有这一层有 挂载 / 卸载）
└── 数据库（ATTACH 后的 catalog，名字 = alias，可重命名）
    └── schema
        └── 表 / 视图
```

- 连接行：唯一的动作位是挂载 / 卸载；不再显示「底座」「联邦」「项目持久」这类标签，
  会话级源只留极简标记（`已挂载 · 会话级`）。
- 数据库层：**catalog 的显示名 = 登记表的 `alias`**（`analysis_sources.alias`，唯一、
  就是今后 SQL 里写的那一段）。右键「重命名」写回这一列；已挂载时 `DETACH` 后用新名
  `ATTACH`，**当场生效**。拒绝：`memory` / `analytics` / `rds_tmp`、与其它已登记源冲突、
  非法标识符。会话级源（没登记）不改名——它下次进来还是原名。
- 未挂载的连接**不出子节点**（没有 chevron，行上只有「挂载」）。
- `analytics`（项目分析库底座）常驻、不给挂载按钮；读不到时给一行说明。
- 文件库（`.duckdb` / `.sqlite`）的源行**本身就是 catalog**（行名 = 别名），
  所以它从 schema 层开始，不再重复一层数据库。

### 2.2 表段：只放临时表

- 只列 `memory.rds_tmp` 下的 `tmp_q_`（结果集）与 `tmp_l_`（载入内存）。
- `tmp_i_`（洞察样本）/ `tmp_m_`（mock）/ `tmp_p_`（插件）照旧不进面板。
- **分析库里的表不再进表段**：它们只在源段的 `analytics` 节点下出现。
- **一行一身份**：表型资产的 `asset:` 行与库表行合并成一行，版本 / 行数 / 只读等细节
  进右键「属性…」。

### 2.3 文件段：一切 `read_*` 对象，只给最新版

- `f_*` 视图（数据文件按需读）、文件型资产的副本、表型资产的 CAS parquet。
- **只加载最新版、只显示最新版**；要旧版先去资产面板回退。
- 全局表资产（CAS parquet）也落在这一段。

### 2.4 执行通道列

列头加「?」：说明这里标的是**怎么读**（源库下推 / 进程临时表 / 分析库 / 文件 /
资产 / 多源查询），并点明「多源查询 = 多个 catalog 一条 SQL，不是分布式执行」。
行内文案不变（`Channel::label()` 已经足够短）。

## 3. 刀序（一刀一 commit，不 push、不开 PR）

| 刀 | 范围 | 主要文件 | 完成判据 |
| --- | --- | --- | --- |
| 0 | 铁律与归段表改写 | `data-objects-invariants.md`、`analysis-sources-spec.md` | 已提交（`40a928de`） |
| 0b | 本文档 | `data-objects-revision.md` | 已提交（`d68b7903`） |
| 1 | 源段四层 + 未挂载不出节点 | `components/data_objects/mod.rs`、`services/source_kids_jobs.rs`、`panels/data_objects_tab.rs` | 已提交（`bf58d070`）：连接行展开是「数据库（别名）→ schema → 表」 |
| 2 | 资产行与库表行合并、表段收窄 | `components/data_objects/mod.rs`、`panels/data_objects_tab.rs` | 同一张表只出一行；表段只剩 `tmp_q_`/`tmp_l_`；`analytics` 的表只在源段 `analytics` 节点下（含表型资产，全局 `cas:` 快照在文件段） |
| 3 | catalog 重命名 | `engine`（改 alias + 重挂）、`panels/data_objects_tab.rs` | 数据库层右键「重命名…」：写 `analysis_sources.alias`，已挂载则 DETACH + 以新名 ATTACH 当场生效；保留名 / 冲突 / 别的会话持有旧名 → 拒；失败回滚登记 |
| 4 | `analytics` 原因行 + 通道「?」+ 死代码清理 | `panels/data_objects_tab.rs`、`components/data_objects/mod.rs` | 已提交（刀 4，§3.3）：空清单四态分明；联邦档通道格带「?」；本轮过期注释清空 |

### 3.1 刀 2 落地记实（2026-12-18）

- `objects()` 不再产出 `project:` / `persistent:`，表型资产**只出 `cas:<sha>`**（归文件段）；
- 新增纯函数 `analytics_children()`（返回 `(schema, 行)`）与 `analytics_schema_groups()`：
  schema 归属按形态推（项目侧表 → `main`、表型资产本体 → `rds_archive`），
  因为 `list_analysis_tables` 只返回裸表名、读不到 schema；
- 面板：`analytics` 节点可展开（本地清单，不走向 worker），下面是 schema 层 + 表行；
  表行共用 `source_table_leaf_row`（多一个 `depth` 参数），右键动作与平铺行同一套
  （`with_reference_actions` 抽出「在编辑器打开 / 洞察 / Mock / 导出 / 存草稿」）。
- 判据：`cargo test -p rds-workbench --lib` **334 passed**（新增
  `analytics_node_lists_its_tables_with_merged_identity`）。

### 3.2 刀 3 落地记实（2026-12-18）

改名对象是「数据库」层那个名字，也就是 `analysis_sources.alias`——用户今后 SQL 里
真正写的那一段。DuckDB 没有 `RENAME CATALOG`，所以改名只有一条路：

1. `store::analysis_sources::update_alias` 先写登记（唯一索引在库那层挡重名）；
2. `AnalysisInstance::rename_conn_alias(source)`：没挂就返回 `Ok(None)`（只改登记）；
   挂了就 `USE memory; DETACH <旧名>` + 以新名 `mount_into`，再换实例里的别名登记
   （`conn_alias` / `MountRegistry`），并把挂过旧名的会话记录换到新名、主源是它的
   跟着 `use_catalog(新名)`；
3. 任一步失败：实例尽力挂回旧名、登记回滚旧值，对话框里给原话（不静默）。

拒绝口径（都在动 SQL 之前）：空名 / 非标识符、底座保留名（`analytics` / `memory` /
`rds_tmp` …）、被别的源占用的名字、**别的文档会话还挂着旧名**（点名是谁，先关或先卸）。
本条源自己的会话（`accel:<conn_id>`）与面板会话（`data_objects`）不算持有者。
只有「数据库」层有这粒菜单：schema 是源库自己的分段，改不了；`analytics` / 联邦 /
文件库源行没有登记行可写。

判据：`cargo test -p rds-engine --lib` **459 passed**（新增
`renaming_a_mounted_source_swaps_the_catalog_in_place`：换名后旧 catalog 不可达、
新名可查、主源跟着走、保留名与被占名都拒且状态不变）、`-p rds-workbench --lib` 334 passed。

### 3.3 刀 4 落地记实（2026-12-18）

**① 通道格的「?」**：只挂在 `Channel::Federated` 那一档。这一档写「联邦」，但软件并没有
分布式执行——把「?」点开就说清：本质是多源查询，会话内 DuckDB 把各源 `ATTACH` 成 catalog
去读，能下推的交源端、剩下的拉本机算，大表跨源 JOIN 吃本机内存。做法是行内复用工具栏
那粒 `Button::ghost().xsmall().icon(IconName::Info).tooltip(...)`（`Div` 没有 `.tooltip()`，
0.13 的 `tooltip` 只在 `Button` / `Toggle` / `Checkbox` / `Switch` / `Radio` / `Clipboard` /
`InputGroup` 上）。

**② `analytics` 展开为空时的说明行**：空清单有四种来源，说错一种用户就会去修错地方——
新增纯函数 `analytics_empty_notice(hidden, project_open, tables_error)`：

| 条件 | 文案 | 颜色 |
| --- | --- | --- |
| `hidden_bases` 含 `analytics` | 已从视图卸下（只影响这个列表，库还挂着：SQL 里写 `analytics.表名` 仍可查） | muted |
| `tables_error` 有值 | 项目分析库的表清单没读到：{原因} | danger |
| 没开项目 | 还没打开项目：分析库随项目一起打开，项目打开后这里才列得出表 | muted |
| 其余 | 项目分析库里还没有表（归档的结果集、项目自建表会出现在这里） | muted |

判「卸下」在前：「卸下」时清单本来就该是空的，此时报「没读到」是假故障。
不用真去查库——`refresh` 早把 `project_open` / `tables_error` / `is_analytics_hidden`
算好了，渲染仍是纯读。

**③ 本轮死代码 / 过期注释**：`Channel::Process` 改为「表段只留 `tmp_q_`/`tmp_l_`，
`tmp_i_` 不进面板（第 12 条）」，`Channel::Local` 去掉「含全局那份」（`rds_global`
已于 2026-12-10 退役为 CAS parquet），`Group::Table` / `pill` / `pill_text` 三处
`未登记 · 全局`、`「全局」` 的措辞一并去掉。

判据：`cargo test -p rds-workbench --lib` **335 passed**（新增
`analytics_empty_notice_tells_the_four_causes_apart`：四态文案互不撞、只有读失败算错误）、
`cargo check -p rds-workbench --all-targets` 与 `cargo check --workspace --all-targets` 均
exit 0。

## 4. 影响面（改之前实测）

- `crates/workbench/src/components/data_objects/mod.rs`：48 条单测，`objects()` 576–1127，
  `conn_schema_groups()` 1380，`source_table_object()` 1310。
- `crates/workbench/src/panels/data_objects_tab.rs`：1 条单测；右键菜单 1751–2165；
  连接行叶子渲染 2201–2288；`source_schema_row()` 2620；`source_table_leaf_row()` 2835。
- `crates/workbench/src/services/source_kids_jobs.rs`：`Kids::Connection(Vec<Object>)`
  要带上 catalog 名（数据库层的显示名）。
- 与 `asset` / `persistent:` / `未登记` / `result:` 相关的断言 **133 处**，刀 1、刀 2 会连带重挂。

## 5. 验收

```powershell
cargo test -p rds-workbench --lib -j 1
cargo check --workspace --all-targets -j 1
```

口径：

1. 同一张表**不会**同时以 `asset:` 与 `project:`/`persistent:` 两种身份出现；
2. 连接行展开的第一层是**别名**，与 `analysis_sources.alias` 逐字一致；
3. 未挂载连接的行没有 chevron，右键里没有「展开」；
4. 表段里不出现 `analytics` 的表；
5. 文件段里同一资产只出现一次，且是最新版本。

## 6. 风险与回退

| 风险 | 处置 |
| --- | --- |
| 重命名后 `DETACH` 成功、`ATTACH` 失败 | 先写 `alias`，重挂失败则用旧名挂回并把 `alias` 回滚，面板给原话 |
| 改名撞上正在被别的会话使用的 catalog | `catalog_holders()` 有持有者就拒绝，提示「先卸载再改」 |
| 合并行后工作集里残留旧 key（`persistent:` / `project:`） | `objects()` 落空即跳过，不报错；用户在面板重新选一次 |
| 四层树让窄面板行更挤 | 缩进走 `ui::TREE_INDENT` 常量，列预算仍由 `layout.rs` 纯函数管 |

## 7. 不在本次范围

- 引擎扩展（系统级）/ DuckDB 扩展（连接级）/ 两个 policy 文件的设计与实现——已落地，
  见 `docs/architecture/plugin/engine-extensions.md`。
- 全局资产库退役为 CAS parquet——已落地，见 `docs/architecture/layout/analysis-sources-spec.md`。
- 洞察 / mock / 插件产物进面板——明确不进（第 12 条）。
