# 列级血缘（来源链）界面设计建议

日期：2026-11-08（§1–§7 为当时的设计建议）　更新：2026-12-04
状态：**已实现，形态与 §1–§7 的建议不同**——按用户裁决做成「会话级弹窗 + 表级/列级两个 tab」，
不是结果集列头 tooltip，也不进左右 dock。实现口径见 §8。
关联：`sqlglot-rust-0.11.1-upgrade-report.md` §8、`sqlglot-unwired-backlog.md` §3.1、
`editor-prototype-design.md` §7.4（列级血缘行）

## 1. 结论

**先做「列上的一条来源链」，不要一上来做面板。**

数据和 UI 之间已经有一条现成通道（结果集的列注释），补一行调用就能让「表达式列从哪来」可用；
而新增一个右 Dock 面板要动的契约远多于它当期带来的价值。面板留给**多列 / 跨结果集**的真实诉求
（对账、影响分析）出现时再做。

## 2. 为什么先不上面板（代码依据）

右栏面板不是加一个 enum 变体：

| 触点 | 位置 |
| --- | --- |
| 面板分发 | `crates/workbench/src/panels/right.rs:246-249`（`RightPanel::{Insight, Mock, History, Archive}`） |
| 激活态 / 打开列表 / 宽度持久化 | `crates/workbench/src/panels/shared.rs:262-281`、`:411-421` |
| 图标存在性 | `crates/workbench_shell/src/model.rs` 的 `activity_icon_tests`（**图标缺失会渲染空白，曾被误判成没接线**） |

一个新面板 ≈ 5 个触点 + 空态 + 拖拽宽度，约 2–3 天；而它当期要回答的问题只是「这一列从哪来」。

## 3. 现成落点（三件套已经齐了）

| 现有件 | 位置 | 已经有的东西 |
| --- | --- | --- |
| 列注释模型 | `crates/workbench_shell/src/model.rs:322` `ColumnAnnotation` | `source_table`、`source_column`、`comment`、`data_type`、`nullable`、`default_value` |
| 列注释产出 | `crates/editor/src/ports/editor_completion.rs:426` `column_annotations(..)` | 方言从连接驱动推、`SqlEngine::projection_sources` 解析、`meta_map`（NavCache 列名 + 驱动类型名） |
| 列注释消费 | `crates/result_panel/src/grid/header.rs:43-47` `header_tooltip_lines` | 表头 tooltip 已在画「来源：orders.amount」 |

关键点：**SQL、方言、表目录（含类型）三样输入，在 `column_annotations` 里已经同时存在**，
`TypedTable` 可以直接从 `meta_map` 拼出来——不需要新的跨 crate 通路，也不需要新的端口注入。
现状的缺口只有一处：表达式 / 聚合列两处 `None`，tooltip 连「来源」行都不出现。

## 4. 三段式

### 第一段（0.5–1 天，优先做）：把「表达式列无来源」补上

**做法**

1. `ColumnAnnotation` 新增 `upstream: Vec<(name, source, depth)>`（`LineageStep` 的直接投影）；
2. `column_annotations` 里对 `ProjectionSource::Column` 取不到列元数据的项（表达式 / 聚合 / 别名），
   用**输出列名**跑一次 `engine::sql::lineage_of_column(sql, dialect, column, &typed_tables)`；
3. 表头 tooltip 在多跳时多画一行：`来源链：SUM(amount) → orders.amount`。

**入口**：沿用「鼠标停在列头上」，不新增任何入口。

**验收**

- `SELECT SUM(amount) AS total FROM orders` → 该列 tooltip 出现 ≥2 跳来源链；
- 单表裸列（`SELECT id FROM orders`）行为不变，不重复画；
- 未绑定连接 / 目录未载好 → 整行不显示（不猜，与 hover 无目录同口径）；
- `cargo test -p rds-editor --lib` 不新增失败。

**已知性能口径**：lineage 是纯解析，单列毫秒级；但结果集可能上百列。**不在渲染路径同步算**，
放在注释生成阶段（本来就在执行后一次性算）或 tooltip 打开时按列算；需要一条预算测试兜住。

### 第二段（0.5 天）：右键列头「查看血缘」→ 小弹层

tooltip 撑不住多跳（CTE + 子查询 + 表达式）。右键列头弹 `Popover` / `Dialog`，表格两列：

```
深度缩进 | 节点             | 来源
0        | total            | （输出列）
1        | SUM(amount)      | （表达式）
2        | amount           | orders
```

并给**「复制为文本」**——对账 / 写工单的人要的是能贴走的东西，不是一张图。

**不要先做 mermaid 图**：右栏约 320px，图在小宽度下不可读；mermaid 只适合导出。

### 第三段（2–3 天，等真实诉求）：右 Dock 面板

只在出现「**多列 / 跨结果集**」需求时才做：

- 输入不是「当前文档」，而是「当前结果集 + 选中的列集合」；
- 多列并排看共同上游（对账：两份报表是否同源）；
- 反向影响分析（改基表某列 → 影响哪些输出列）需要对每个输出列各跑一次再求并集，成本线性、可后台跑。

## 5. 要定死的口径

1. **只认单条语句**：`lineage_of_column` 吃一条 SQL。结果集存的是原文，多语句脚本要先
   `split_statements` 定位「产生这份结果的那条」，别把整段脚本丢进去（解析失败 → 一条链都画不出）。
2. **中间节点与实体表必须可区分**：CTE 名、派生表别名不是真实表，加前缀（`CTE:` / `子查询`），
   否则用户会去导航树找一张不存在的表。
3. **拆不开就直说**：`COUNT(DISTINCT …)`、窗口函数、部分方言特有时上游可能给不出。
   此时显示「由表达式计算，无法拆到基列」，不画断链——与「宁缺毋滥」一致。
4. **不做跨结果 diff**：血缘只回答「这列从哪来」，不回答「两份结果是否同源」；
   后者是 `diff_summaries` + 版本链的职责，不要混进同一个面板。
5. **面板名**：主标「血缘（来源链）」，副标说明；单独叫「血缘」对非数据从业者不自解释。

## 6. 未验证 / 待定（实现前先补探针）

- **UNION / INTERSECT 的输出列**：上游 `lineage_sql` 对多分支的选择行为**未实测**，可能只取一支或报错；
  做第一段前先用探针确认（`crates/sql/src/analysis/tests.rs` 加一条）。
- **`SELECT *` 展开**下的列血缘：靠目录展开（`meta_map` 有），但派生表的 `*` 无法展开，需如实降级。
- **性能预算数字**：没有真实 100 列结果集的耗时基线，第一段落地时补一次测量再定阈值。
- 多语句脚本「哪条语句产生这份结果」目前靠 `projection_sources` 的解析结果反推，**没有语句级定位 API**，
  若后续出现需要，再考虑在 `engine::sql` 加 `statement_at(sql, byte)` 出口。

## 7. 与相邻能力的边界

| 能力 | 回答的问题 | 不做什么 |
| --- | --- | --- |
| 本设计（列级血缘） | 这一列**从哪来**（逐跳） | 不做两份结果是否同源、不做版本链 |
| `diff_summaries` | 两段 SQL **结构改了什么** | 不解释数据来源 |
| `plan_summary` | sqlglot 自建的算子图 | **不是源库 EXPLAIN**，不给普通用户 |
| hover「来源」行 | 当前语句引用了哪些表 | 不追到基列 |

## 8. 已实现形态（2026-12-04）

### 8.1 入口与作用域

- 入口：编辑器工具栏「血缘」（`editor.lineage`，GitBranch 图标），**只开弹窗，不进 dock**。
- 作用域只有两种：**选区**、**文档**（无选区）。「光标所在语句」**不是**血缘入口——那是编辑器
  悬浮提示的职责，两者不共用同一套定位。
- 文档里有多条语句时**不猜**：先给语句选择器（行号 + 种类 + 首行预览 → 目标），选一条再分析。
- **不支持跨语句串联**：N 条语句的合并视图不做，避免把脚本里的中间表串成一张假图。
- 选区不是一条完整语句（解析不出语句）时**明确告知并停住**，不静默退回整篇文档。

### 8.2 两个 tab，同一份快照

| tab | 回答 | 落库 |
| --- | --- | --- |
| 表级 | 这张表的数据**从哪些表流来 / 写到哪去** | 写入目标（INSERT/UPDATE/DELETE/MERGE/CTAS/CREATE VIEW）为真实落点 |
| 列级 | 这一列**逐跳从哪来** | 不涉及 |

表级里纯 `SELECT` 没有真实落点，挂固定虚拟目标 **「结果集」**：连**虚线边** + 次要色 + 文字
「不落库」，三重表达「这不是一张真实的表」；真实写入用实线。没有虚线能力时退到颜色 + 文字。

### 8.3 分工

- **血缘**＝流向（图）；**SQL 资源**＝清单与用量（表/列/函数被引用了多少次）。两者不合并，
  同一个数不出来两遍。
- 数据与图模型归 `crates/sql`（`table_lineage.rs`、`parser.rs::output_columns`），服务层归
  `crates/editor/services/src/sql/lineage.rs`，绘制归 `crates/editor/ui/src/chrome/sql_lineage_graph.rs`，
  宿主弹窗归 `crates/app/src/sql_lineage_dialog.rs`。

### 8.4 已知边界（如实告知，不做静默降级）

- `WITH c AS (…) INSERT INTO t SELECT * FROM c`：上游 `sqlglot-rust 0.11.2` 把 `Insert` 的
  `ctes` 解析为空，CTE 定义整段丢失、`c` 被当真实表。当前在 `note` 里写明，不假装追全。
  （`WITH … SELECT` 不受影响。）
- `SELECT *` 不展开：列级 tab 里 `*` 不进列 chip，并给一句说明；表级不受影响。
- 图规模上限：表级 12 个节点、列级 24 个节点，超限退回清单视图。
- 节点卡片**没有虚线边框**（vendor 无 `border_dashed`），虚框只出现在边上。

## 9. 树形重构方案（2026-12-04 讨论稿，**未实现**）

### 9.1 结论先说

几百字段的场景，问题不是「图的上限」，是**读法**：N 列 × M 跳画成一张图，必然要靠缩放才能看。
树把「大图」拆成「一条链」，规模问题从「布局」变成「虚拟化」，因此**不需要上限**。

### 9.2 形态：收起是表关系，展开是字段血缘

```text
▾ dw.daily               目标表 · INSERT
    ▾ id                 输出列（点开才追链，≈5ms）
        shop.orders.id   来源列
    ▸ amount
    ▸ …（几百个，虚拟化滚动）
▾ shop.orders            来源表（收起态 = 表级血缘）
```

- 收起态每张表一行，层级就是「目标表 → 来源表」——与现有表级图同一副骨架（用户已确认方向对）。
- 展开表 → 输出列行，来自 `output_columns`（**不需要目录**）；`SELECT *` 只给一行且不可展开。
- 点列 → 该列链条插成子行；算过就缓存，来回点不重算。
- 纯 `SELECT` 的根是「结果集」行，与表级图同一口径。
- 树顶一个**过滤框**（表名 / 列名，含限定名末段匹配）：几百列没有过滤等于没有列表。
  过滤时把命中的列自动展开到可见，父行保留（`TreeState::set_items` 重建即可，成本 O(行数)）。

### 9.3 组件：全部用现成件（先查过 vendor）

| 需求 | 用哪个 | 依据 |
| --- | --- | --- |
| 虚拟化树（几百上千行） | `gpui_base::TreeState` + `gpui_component::tree::tree()` | `vendor/gpui-base/src/tree.rs:192`（内部就是 `uniform_list` + `UniformListScrollHandle`）；`vendor/gpui-component/src/tree.rs:18` 是它的薄包装 |
| 缩进 / 展开槽 / 激活条 / 行高预算 | `workbench_shell::tree::{indent_rem, disclosure_slot, disclosure_icon, active_bar, RowHeight, row_sizes}` | `crates/workbench_shell/src/tree.rs`（导航 / 草稿箱 / 资产库 / Mock 四处共用） |
| 大列表切虚拟视口的先例 | `source_picker::render::{VIRTUALIZE_AFTER, virtual_viewport_rem}` | 现成实现，阈值 60 行 |

`TreeItem` 只带 `id / label / children / expanded`，**业务载荷按 id 反查**（对话框 state 里一张
`HashMap<SharedString, RowPayload>`），不给 `TreeItem` 加字段。

分工：行模型与拍平 → `editor/model`（纯数据、可单测）；列链计算 → `editor/services`（复用现有
`lineage_column_panel`）；渲染 → `crates/app/src/sql_lineage_dialog.rs`（`app` 已依赖
`workbench_shell`，`editor/ui` 不依赖它，所以树不放 `editor/ui`）。

### 9.4 高亮：路径高亮，不重画线

树里没有「边」，只有**缩进引导线**（`depth × TREE_INDENT` 的竖线 + 肘线，自绘 1px）。

- 选中某列 → 该列到根的路径：引导线换 `colors.primary`、行底 `colors.list_active`、左缘 2px 激活条；
  非路径行降到 `muted_foreground`。
- 这是「点击字段，相关连线高亮」在树里的等价物：状态只有「当前路径的 id 集合」，不触发布局重算。
- 想要**真线**时，右侧仍可挂现有 `sql_lineage_graph` 的小图（节点数 = 链长，≤5，天然不触上限）。

### 9.5 规模核算（本机实测，探针已删）

| 动作 | 实测 | 说明 |
| --- | --- | --- |
| 1 次解析（200 列 SELECT） | 1.4 ms | `table_lineage` 计时 |
| 单列全链（解析 + schema + lineage） | 4.5 / 4.6 / 5.3 ms | 200 列语句上取 o0 / o99 / o199 |
| 300 列全量预算 | ≈1.4 s | **不可**在打开弹窗时做 |
| 300 行树 | ≈0 | `uniform_list` 只渲染可见行 |

结论：**打开时只解析一次**（拿表 + 列名），列链按点击算；上限没有存在的理由，删掉。

### 9.6 CTE：资源面板同样丢，但文本侧能还原（实测）

用户设想「资源处应该不会丢，血缘就能连出来」——**不成立**，资源面板和血缘吃的是同一次解析：

| 输入 `WITH c AS (SELECT id, amount FROM shop.orders) INSERT INTO dw.daily SELECT id, amount FROM c` | `table_paths` | `cte_names` |
| --- | --- | --- |
| 现状 | `["c"]` | `[]` |
| 切出 WITH 前缀再拼 `SELECT 1` 解析 | `["shop.orders"]` | `["c"]` |

根因（查过源码，不是猜）：`sqlglot-rust 0.11.2` 的 `InsertStatement` **没有 `ctes` 字段**
（`ast/types.rs`），只有 `SelectStatement` 有；WITH 块在解析时被整段丢弃，既不报错也不留痕。

可行做法：token 扫描括号深度，取 depth 0 的第一个主动词（`INSERT/UPDATE/DELETE/MERGE/SELECT`），
切出 `WITH …` 前缀，拼 `SELECT 1` 再解析一次，读 `SelectStatement.ctes` 拿名字与 `cte.body`。
落点 `crates/sql/src/tables.rs` 新增 `cte_defs()`，`table_paths` / `cte_names` 用它补全；
`table_lineage` 把 CTE 加成中间节点：`shop.orders → c → dw.daily`。

影响面要说清：`analysis.rs:265` 建 schema 也走 `table_paths`，所以改动后「CTE 名不再当真实表」
（现在这是误报来源），CTE 体里的表进入执行前校验。属于修正，但要单独验证一次预检行为。

### 9.7 待定（需拍板）

1. **默认展开层级**：只展开「目标表 → 来源表」（列要手动点开），还是默认展开第一张表的列？
2. **CTE 节点**：显示成中间节点（异色 + 「CTE」标签），还是折叠掉、只连真实表？
   —— 已按「中间节点」落地，见 §9.8。
3. **表级 tab**：保留现有图（骨架已确认对）还是也并进这棵树？

### 9.8 已实现：`SELECT` 上的 CTE 直接解析，无需文本侧还原（2026-12-04）

用户拿 `WITH customer_sales AS (…), region_rank AS (…) SELECT … FROM customer_sales cs LEFT JOIN region_rank rr`
验证时，图只剩「2 张源表 → 结果集」——原因是**当时 CTE 从来没有成为节点**，与解析器无关：
`SelectStatement.ctes` 在 0.11.2 里是完整的，被丢的只有 `INSERT/UPDATE/DELETE/MERGE` 上的 WITH 块。
所以 9.6 那条「切前缀再解析」对纯查询并不需要。

落地口径（`crates/sql`）：

| 位置 | 内容 |
| --- | --- |
| `tables.rs::cte_defs_in` | 每个 CTE 的**读取集合**：真实表 + 它引用的前序 CTE（递归 CTE 允许引用自身） |
| `tables.rs::main_reads_in` | 主体（去掉 CTE 定义后的查询体）读的东西；CTE 体里的表**不算**主体直接来源 |
| `table_lineage.rs::graph_of` | 上游表 → CTE → 下游 CTE/目标；边去重，自环（递归 CTE）不画 |

画法：表与 CTE 之间、CTE 与 CTE 之间都是**实线**；只有进 `结果集` 才是虚线（「不落库」的唯一标记）。
CTE 在 Mermaid 里是六边形 `{{"c"}}`，节点说明写「CTE · 中间集合」。

同一句 SQL 的期望边（`sql` 侧测试 `the_users_real_query_keeps_both_ctes` 逐条钉住）：

```
customers -> customer_sales ;  sales -> customer_sales
customer_sales -> region_rank ;  customer_sales -> 结果集 ;  region_rank -> 结果集
sales -> 结果集      ← SELECT 清单里的标量子查询 (SELECT MAX(sub.amount) FROM sales sub …)
```

最后一条容易被当成多余：它确实直接读了 `sales`，删掉就是漏报。

仍未做：`WITH … INSERT` 的 CTE 还原（`InsertStatement` 没有 `ctes` 字段，仍需 9.6 的文本侧切前缀），
以及 `table_paths` 未改动——执行前预检语义保持原样，本次只新增了 `cte_defs_in` / `main_reads_in` 两个入口。

### 9.9 列级 CTE 穿透（2026-12-04 已实现）

表级能连 CTE 了，列级还停在 CTE 边界：`sales_level` 的链到 `cs.month_accum` 就断，看不到
`SUM(s.amount) OVER (…)` 和 `sales.amount`。原因不是能力缺失，是 sqlglot 的 lineage 走到「引用 CTE」
那一跳就收工（节点 `source = "cs"`、`derived = true`）。

做法（`analysis.rs`，入口仍是 `column_lineage_with`，签名不变）：

| 步骤 | 内容 |
| --- | --- |
| `base_column_lineage` | 一层语句的老三步：`lineage_graph_with` → `structured_lineage` → `normalize_sources` |
| `own_cte_bodies` | 本条语句的 `CTE 名(小写) → body SQL`（`generate(cte.query)`，实测不丢窗口函数） |
| `cte_aliases` | 主查询体 `FROM/JOIN` 里 `alias → CTE 名`（`ScopeReport` 对 CTE 引用的 `table` 为空，只能从 AST 的 `TableRef` 拿） |
| 穿透循环 | 找 `derived` 且 `source` 命中别名的节点 → 递归该 CTE 体里的同名列 → `splice` 接回，别名换成 CTE 名 |
| `splice` | CTE 体那一层带表达式时**留成一层**（界面上的 `SUM(s.amount) OVER (…)`），不带就直连；边的下标整体平移 |
| `canonicalize` | 同名同源的节点合并、边去重去自环、深度从输出列重算（顺带解决 `CASE` 里同一列被引用两次的双份节点） |
| `requalify` | 收尾再过一遍别名→表名（节点可能来自 CTE 体那一层，带的是 `s` 这种别名） |

防环：`MAX_CTE_DEPTH = 8` + 递归栈 `seen[(cte 名, 列名)]`；递归 CTE 命中即停。
接不上（CTE 体里没这一列、窗口套聚合 sqlglot 不往下走）就**只改源名不硬编**，界面上留成 CTE 边界。

用户那条 SQL 的实测结果（ad-hoc 探针跑出，探针已删）：

| 列 | 链（跳数） | 说明 |
| --- | --- | --- |
| `sales_level` | 4 | `结果集 → CASE … → customer_sales.month_accum → SUM(s.amount) OVER (…) → sales.amount` |
| `order_dt` | 4 | `… → customer_sales.order_date → s.order_date → sales.order_date` |
| `tag_item` | 4 | `UNNEST(cs.tags)` → `customer_sales.tags` → `s.tags` → `sales.tags` |
| `region_rank` | 3 | 停在 `RANK() OVER (ORDER BY SUM(amount) DESC)`：**窗口套聚合时 sqlglot 不给下游**（`SUM(amount)` 单独查能到底） |
| `channel` | 2 | 停在 `customer_sales.meta`——该 CTE 根本没投影 `meta`，这条 SQL 在真引擎上会报错，图里如实停住 |
| `max_single_order` | 1 | 标量子查询的投影在上游没有下游节点，只有自身表达式 |

界面口径（对 §9.2 的补充）：CTE 节点标签走「`CTE 列`」+ 虚线边框即可，不需要新色；
右侧链条面板对 3 跳与 4 跳一视同仁，只是叶子不同（叶子是 CTE 边界时，在面板底部写一行原因）。

### 9.10 已实现：单画板 B 方案（2026-12-04，`feat/lineage-canvas`）

§9 的树形方案**没有采用**：树能把「几百列」压成虚拟行，但把表关系与列关系拆成了两种读法。
用户拍板改为**一张画板**：卡片收起 = 表级血缘，展开 = 字段；画板右侧再挂一棵悬浮的链条树。

| 层 | 落点 | 内容 |
| --- | --- | --- |
| 数据 | `crates/sql/src/tables.rs::cte_columns` | CTE body 重新生成后取输出列（`SELECT *` 保留星号，不猜） |
| 快照 | `editor/model/src/sql_panel.rs` | `LineageCanvasView{cards,edges,target}` / `LineageCardView{name,cte,result_set,fields,note}` / `LineageFieldView{name,expression,stop}`；`LineageView.canvas`；`ColumnChainView{column,root,hops,notes}` + `ChainStepView` |
| 计算 | `editor/services/src/sql/lineage.rs` | `canvas_view`（三类卡片字段来源分明）、`result_expressions`（表达式预算 60 列）、`column_chain[_with]`、`chain_step` |
| 绘制 | `editor/ui/src/chrome/sql_lineage_cards.rs` | `Metrics`（rem 派生）/ `layout`（来源在左、目标最右，卡片高度按展开行算）/ `render` |
| 宿主 | `app/src/sql_lineage_dialog.rs` | 单画板 + 工具条（全部展开 / 链条面板）+ 悬浮链条树（默认关、点字段自动开） |

定死的口径：

1. **卡片字段第二行**：结果集 = sqlglot 原文表达式；真实表 = 会话目录里的列类型；
   CTE = 空（body 只给列名，不编表达式）。超过 60 列不算表达式，只留字段名（点字段照算链条）。
2. **高亮两态**：卡片展开 → 描字段行；卡片收起 → 高亮卡片头表名（用户裁决）。
3. **链条树**：穿透 CTE 后 CTE 那一跳留在树上；断在表达式 / CTE 边界时，节点下方写原因；
   浮层`absolute` 贴画板右上，**不参与画板布局**，所以显隐不会挪动卡片坐标。
4. **规模**：表级 12 / 列级 24 的旧上限删除；几百字段照画，滚动交给外层。
5. **去掉两个 tab**：`lineage_column_panel*` 与 `LineageView.columns` 保留（列 chip 与测试在用），
   但弹窗不再用它们。

已知未覆盖：`WITH … INSERT` 的 CTE 仍丢（`InsertStatement` 没有 `ctes`，见 §9.6）；
`region_rank` 这类「窗口套聚合」的链停在表达式层，按 §9.9 如实标「断」。


