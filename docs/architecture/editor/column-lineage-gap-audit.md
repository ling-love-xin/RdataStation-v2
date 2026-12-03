# 列血缘（血缘弹窗）现状核查与完善清单

日期：2026-12-03　状态：**第一刀已落地（D1 + D2 + D5）**，第二刀（目录）待开工
关联：`docs/architecture/editor/column-lineage-design.md`（界面设计定稿）、
`crates/editor/services/src/sql/lineage.rs`、`crates/sql/src/analysis.rs` §3–§3.6、
`crates/editor/ui/src/chrome/sql_lineage*.rs`

## 1. 结论

**链路是通的，但"内容"只有一半。**

弹窗、图/源码切换、结果集定位按钮、工具栏入口都已接通（`cargo check -p rds-app` 通过）；
真正缺的是**分析结果本身**：真实文档里只要有两句以上 SQL 就直接失败；图里每个叶子节点标的是
**表别名**而不是表名（`o`、`a`），`SUM(…)` 这一层算子根本不出现；`SELECT *` 与窗口函数给不出上游。

也就是说，现在这张图能读，但读出来的是"两跳以内的骨架"，不是"这列从哪来"。

## 2. 实测矩阵

探针：`crates/sql` 临时集成测试（`column_lineage` / `lineage_diagram`，Postgres 方言，
目录给 `shop.orders` / `shop.customers` 两张表），全部为实跑输出，非推断。

| # | SQL 形状 | 光标列 | 实际输出 | 判定 |
|---|---|---|---|---|
| 1 | `SELECT o.amount * 2 AS doubled FROM shop.orders o` | `doubled` | `doubled → amount`，`source = "o"` | ⚠ 别名当表名，schema 丢失 |
| 2 | 同上，**给目录** | `doubled` | 与无目录**完全一致** | ⚠ 目录没产生任何增益 |
| 3 | `SELECT c.name, SUM(o.amount) AS total FROM …JOIN…` | `total` | `total → amount`，**1 条边** | ❌ 聚合算子节点缺失 |
| 4 | `WITH t AS (…) SELECT SUM(amount*qty) AS s FROM t` | `s` | 5 节点树，`amount(表达式)→amount(源)` | ✅ 形状可用，⚠ CTE 名丢失 |
| 5 | `SELECT x.total FROM (SELECT SUM(amount) AS total …) x` | `total` | `total → total → amount` | ✅ 派生表穿透成功 |
| 6 | `SELECT o.amount FROM shop.orders o` | `amount` | `amount → amount`（同名两张卡） | ⚠ 同名直传重复节点 |
| 7 | `SELECT a.id AS aid, b.id AS bid FROM …JOIN…` | `aid` | `aid → id (a)` | ⚠ 两表同名列无法区分来源 |
| 8 | `SELECT * FROM shop.orders` | `*` | `ERR Column not found in output: *` | ❌ 星号不可分析 |
| 9 | 同上 | `amount` | 单节点，无上游 | ❌ 星号未展开（**给目录也不展开**） |
| 10 | `SELECT 1 AS a; SELECT 2 AS b` | `a` | `ERR Unexpected token: Select` | ❌ 多语句直接失败 |
| 11 | `SELECT o.amount AS x FROM … UNION ALL SELECT c.id AS x FROM …` | `x` | 5 节点，两支都在 | ✅（设计稿 §6 的"未实测"项可关闭） |
| 12 | `SELECT COUNT(DISTINCT amount) AS n FROM shop.orders` | `n` | `n → amount` | ✅ |
| 13 | `SELECT ROW_NUMBER() OVER (…) AS rn FROM shop.orders` | `rn` | 单节点，**无上游、无说明** | ❌ 断链且静默 |
| 14 | 节点数 > 24（`MAX_GRAPH_NODES`） | — | 图消失，退回清单，**problem 为空** | ⚠ 降级无提示 |

## 3. 根因（按修复成本排序）

### D1 · 多语句必然失败（P0）

`lineage_panel(sql, …)` 收到的是**整篇正文**（`crates/editor/ui/src/panel/view/mod.rs:894` 的
`HostCommand.text` = 全文），`offset` 却是**整篇字符偏移**。上游 `lineage_sql` 只吃单条语句，
第二句的 `SELECT` 就是语法错——**脚本里有两条 SQL，血缘面板整个不可用**。

修法：`split_statements`（已有）按**字节**定位光标所在语句 → 取 `statement.text(sql)` 再分析；
`offset` 需从整篇字符偏移换算成语句内字符偏移（`split` 是字节口径，`identifier_at` 是字符口径，
这是最容易错的一处，必须单独加测试）。

### D2 · 来源是别名，schema 永远丢失（P0）

上游 `sqlglot-rust` 注册 FROM/JOIN 时用的是 **别名优先**的键：
`sqlglot-rust-0.11.2/src/optimizer/lineage.rs:828`
（`table_ref.alias.as_ref().unwrap_or(&table_ref.name)`），而 `TableRef.name` 只含表名不含 schema
（同文件 `:830`）。所以链路里的 `source_name` 只能是 `o` / `orders`，**不可能**是 `shop.orders`。

我们这层已经有正确的映射：`scope_report(...).sources` 给出 `alias → 真实限定表名`
（`crates/sql/src/analysis.rs:146-161`，`ScopeSource { alias, table, derived }`）。
修法：`graph_view` 之后做一次 `source` 归一化——别名命中的换成 `table`；`derived = true` 的按设计稿
§5.2 标成 `CTE:` / `子查询`，不冒充真实表。顺带修好 mermaid 标签（现在写 `o.amount`）。

### D3 · 表达式/聚合算子节点缺失（P1）

`build_lineage_for_expr`（`lineage.rs:708`）把节点名取成 alias，`downstream` 直接是列引用，
**`SUM(...)` / `a*b` 这一层不产生节点**。只有 CTE/派生表内层投影因为走了子语句才偶然有一层
（矩阵 #4 的 `amount(表达式)`）。

后果：`SUM(o.amount)` 的图是 `total → amount`，用户看不出"做了求和"，也看不出 `amount*qty`
是一个乘法。修法：在我们这层为根节点补一层算子节点（表达式文本取 select item 的 expr，
`rds_sql` 已有 `node_text`/`generate` 能力），节点类型沿用 `Expression`。

### D4 · 同名直传产生重复卡片（P1）

`SELECT amount FROM t` → `amount → amount`（矩阵 #6）。图里两张同名卡、一条边，读者会以为中间有变换。
修法：补完 D3 后，若某表达式节点名与其唯一子节点同名且子是源列，合并为一张卡。

### D5 · `SELECT *` 展不开（P1）

上游展开星号依赖 `ctx.schema.column_names(&[&source_name])`（`lineage.rs:638`），
`source_name` 是**别名**，而目录注册用的是**限定表名** → 查不到列 → 不展开（矩阵 #9）。
以 `*` 本身查询则直接报 "Column not found in output"（矩阵 #8）。

修法两条腿：①D2 的别名归一顺手让展开可用（注册 schema 时补别名键）；
②`identifier_at` 命中 `*` 时不出错，改为「列出自此语句的全部输出列」入口（与 D6 的查询级视图合并做）。

### D6 · 窗口函数断链且静默（P1）

矩阵 #13：`rn` 单节点、无上游。设计稿 §5.3 已经定过口径——"拆不开就直说"，
当前却因为 `steps.len()==1` 走的是"需要表目录"那句**错误**文案（D7），用户被指向一个不存在的解法。

### D7 · 单节点时的原因文案失真（P0，一句话的事）

`lineage_panel` 里 `steps.len() == 1` 一律提示"上游仍是基表，穿透需要该连接的表目录"。
实测 #9 / #13 的实际原因是"星号未展开" / "窗口函数不可拆"，与目录无关。

### 附 · 目录没有增益（矩阵 #2）

`lineage_panel` 以 `&[]` 空目录调用，`MetadataPort` → `Catalog` 的装配（`sql::metadata::catalog_from_port`）
和网关的 `catalog_snapshot` 都已存在，只是没接到血缘上。D2/D5 修完后，目录才真正开始起作用
（决定"叶子是不是基表列""星号能展开成哪些列"）。**注意：目录为空时必须保持现状，不能变成空面板。**

## 4. 界面层缺口

| # | 缺口 | 位置 |
|---|---|---|
| U1 | 只能看**光标那一列**，没有输出列清单可切 | `services/sql/lineage.rs`（`identifier_at` 唯一入口） |
| U2 | 节点卡片本身不可点，定位只能走页脚按钮 | `sql_lineage_graph.rs:251`（需 `track_focus` + `tab_stop` 或 R3 台账） |
| U3 | 图宽封顶 760px、无缩放；> 24 节点静默降级 | `sql_lineage_graph.rs:245`、`lineage.rs:18` |
| U4 | Mermaid 源码只能看不能复制 | `chrome/sql_panel.rs:63` |
| U5 | 图里节点名与 Mermaid 标签不一致（`amount` vs `o.amount`） | D2 修完自然一致 |

## 5. 建议顺序（每步都能独立验收）

**第一刀 · 可用性（D1 + D7 + D2）**——半天量级，全部是服务层改动 + 单测：
多语句按光标切句、单节点原因分句、来源别名归一化为限定表名。
验收：矩阵 #1/#3/#10/#13 四行从 ⚠/❌ 变为 ✅；`cargo test -p rds-editor-services --lib sql::lineage` 全绿。

**第二刀 · 目录接上（附 + D5）**——把 `catalog_snapshot` 的 `Catalog` 传进 `lineage_panel`，
实现 `TableCatalog for Catalog`，星号展开；空目录行为不变。
验收：矩阵 #9 从单节点变为"每列一条"，无连接时弹窗与今天完全一致。

**第三刀 · 图的信息量（D3 + D4）**——补算子节点、合并同名直传。
验收：矩阵 #3 从 1 条边变为 `total → SUM(o.amount) → amount`；#6 合并为单卡。

**第四刀 · 形态（U1 + U3）**——输出列清单切换、节点数超限如实提示、宽度自适应。
U2/U4 属于交互细活，单独排。

## 6. 需要拍板的取舍

1. **算子节点文案**：`SUM(o.amount)` 带限定名，还是 `SUM(amount)`？带限定名与"来源归一"一致，但卡片变长。
2. **CTE / 派生表前缀**：设计稿写 `CTE:`／`子查询`，是否改成更短的中文标签（`CTE` / `子查询` 徽标）而不进节点名。
3. **目录缺失时的降级**：是保持"两跳骨架 + 一句说明"，还是干脆隐藏图只留清单（当前是前者，建议不动）。

## 7. 实施记录 · 第一刀（2026-12-03）

### 用户裁决（推翻了本文 §4 U2 的前提）

**血缘不接结果集**：血缘只看 SQL 本身，"在结果集定位列"是宿主侧的另一件事，不属于血缘弹窗。
U2 作废，页脚不再有定位按钮；随该裁决一并删掉 `crates/app/src/sql_panel.rs` 里的 `locate_target` 设想。

### 改了什么

| 项 | 落点 | 做法 |
|---|---|---|
| D1 多语句 | `editor-services::sql::scope::statement_and_cursor`（新增） | 整篇**字符**偏移 → 字节（`byte_of_char`）→ `split_statements` 定位语句 → 取 `stmt.text()` 与**句内字符**偏移；`trim` 后重算偏移，落在尾部空白里的光标收敛到句末 |
| D1 服务层 | `sql::lineage::lineage_panel` | 只把光标所在那一条语句交给 `rds_sql`；星号单独一条文案 |
| D2 来源归一 | `rds-sql::analysis::normalize_sources`（新增，私有）+ `column_lineage_with`（新增公开） | `scope_report().sources` 把别名换成**语句里写明的**限定名；`derived` 的来源只打 `ColumnNode::derived` 标记不改名；未命中作用域（CTE 内层裸表名）再问 `TableCatalog::qualified_name_of`，问不到就保持原样 |
| D2 图/源码同源 | `ColumnLineage::to_mermaid`（新增） | 面板源码档改由**同一份结构化图**生成，标签与卡片一致（`shop.orders.amount`）；不再走 `lineage_diagram` 的上游 `to_mermaid`（那条只给 `o.amount`） |
| D2 界面口径 | `editor-services::sql::lineage::graph_view` | `derived` → 「CTE / 子查询 · t」，否则「基表 · shop.orders」；Mermaid 派生来源标 `t · col` |
| D5 文案 | 同上 | 单节点不再一律说"缺表目录"，改为"常量 / 窗口序号（本无上游）**或**缺表目录"；星号单独一句 |

### 一个与原判断不同的实测结论

**D2 不需要目录**：`scope_report` 来自 AST，`SELECT … FROM shop.orders o` 的 `o → shop.orders`
纯靠语句本身就能拿到。所以"给目录和不给目录输出完全一致"（矩阵 #2）的根因是
**服务层根本没做归一**，不是目录没接。目录只剩两个用途：裸表名补 schema、`SELECT *` 展开。

### 验收（实跑）

| 检查 | 结果 |
|---|---|
| `cargo test -p rds-sql --lib analysis` | `21 passed`（新增 4 条：别名→限定名 / 裸名不编造 / 派生打标记 / mermaid 标签） |
| `cargo test -p rds-editor-services --lib sql::lineage` | `9 passed`（新增 3 条：只分析光标语句 / 星号文案 / 多字节前缀偏移） |
| `cargo check -p rds-app -p rds-editor-ui` | `Finished`，无 error / warning |
| 探针复跑（`.rds/tmp/lineage_probe.rs.txt`） | 矩阵 #1/#2/#3/#4/#5 的来源全部变 `shop.orders`；**#10 多语句在服务层已绿**（探针走的是 `rds_sql` 直调，所以仍显示语法错——切句在服务层，不在 sql crate） |

### 仍然缺（未做）

- **D3 算子节点**：`SUM(o.amount)` 那一层仍不出现（矩阵 #3 还是 1 条边）；
- **D4 同名直传合并**：`amount → amount` 两张卡；
- **D5 星号展开 / 窗口函数断链**：要等目录接入（第二刀）+ 上游口径；
- **U1/U3**：输出列清单切换、> 24 节点提示（提示已补，清单未做）。
