# sqlglot 三件能力：现状核对与缺口补齐计划

- 日期：2026-12-05
- 上游版本：`sqlglot-rust 0.11.2`（`Cargo.lock` 锁定）
- 关联文档：`docs/architecture/editor/column-lineage-design.md`（§9.10 单画板 B 方案）、`docs/architecture/sql/sql-language-service-architecture.md`
- 性质：**计划**。本文不改代码，只固定"哪些已经做了、哪些确实缺、按什么顺序补、怎么验收"。

---

## 0. 一句话结论

`build_scope` / `qualify_columns`+`MappingSchema` / `annotate_types` **不是待接能力，而是已经接上的**（`crates/sql/src/analysis.rs` 文件头那张表就是能力台账）。
本期真正要做的是补三个**已证实**的缺口：

| 缺口 | 现象 | 根因（已定位到代码） |
| --- | --- | --- |
| G1 星号不展开 | `SELECT *` 的卡片字段仍是 `*`，或干脆 0 字段 | 血缘链路没走 `qualify_columns` |
| G2 CTE 列无类型 | CTE 卡片字段第二行空白 | `annotate_types` 只标顶层语句，CTE 派生列上游返回 `None` |
| G3 重活同步跑在 UI 线程 | 大 SQL 每次重绘都整条重算 | `sql_lineage_window.rs:239/317` 直接同步调用，无缓存 |

---

## 1. 现状核对（逐条带落点）

| 能力 | 上游 API | 我们的出口 | 消费方 | 实测口径 |
| --- | --- | --- | --- | --- |
| 作用域 | `optimizer::scope_analysis::build_scope` | `rds_sql::scope_report` → `ScopeReport`（`analysis.rs:141`） | `editor/services/src/sql/hint.rs:30`、`resources.rs:24`、`lineage.rs:826`（`normalize_sources`） | 只读 AST，**不需要目录**；root 源 + `cte_scopes` 数 + 列名可用 |
| 列类型 | `optimizer::annotate_types::annotate_types` | `rds_sql::column_types` / `column_types_with`（`analysis.rs:316/331`），目录按 SQL 实际引用的表按需取（`schema_from_catalog` `analysis.rs:257`） | `editor/services/src/sql/lineage.rs` → 卡片字段第二行（用例 `a_catalogued_table_shows_its_column_types`） | **必须有目录**；空目录返回空、不报错 |
| 列限定 | `optimizer::qualify_columns::qualify_columns` | 直接在上游调用 | `crates/sql/src/hover.rs:111`、`jump.rs:92`、`semantic.rs:148` | 已用于悬停/跳转/语义诊断；**血缘链路未用** ← G1 的由来 |

派生结论（不是推测，是上一轮对同一版本源码 + 探针实跑的结果）：

- `annotate_types` 对 **CTE 派生列**、`UNNEST(...)` 一律返回 `None`；`AT TIME ZONE`、`CASE`、`JSON_EXTRACT`、标量子查询正常。→ G2 不是接错，是上游能力边界，必须我们自己按 CTE 逐层补。
- 上游 `lineage` / `lineage_sql` **弱于**我们自研的 `column_lineage`（CTE 只到 depth=1 不下钻、标量子查询 depth=0 不展开、窗口列直接 `ColumnNotFound`）。→ 继续以自研为主链，上游只当测试对拍 oracle。
- 上游 `lineage` 在默认 2MB 栈上会 `0xC00000FD`；真机不受影响，因为应用主循环跑在 64MB 栈线程（`crates/app/src/main.rs:111-120`）。**测试与 example 必须自带大栈**，这是既有约定（`crates/editor/ui/examples/lineage-preview.rs:110`）。

---

## 2. 三处缺口的证据

### G1 星号未展开

- `crates/sql/src/tables.rs:84` 的注释自己写着：「`SELECT *` 的 CTE 会带 `*`」——即我们明知故犯地把星号当字段名传下去。
- `crates/editor/services/src/sql/lineage.rs` 的 `column_state`（`:624`）对含 `*` 的列直接返回「星号没有单列血缘」的面板，属于兜底而非能力。
- 探针已证 `qualify_columns` + `MappingSchema` 能把 `SELECT * FROM customers` 变成真实列名列表，且改后 SQL 可重解析。能力在，接线没接。

### G2 CTE 列无类型

- 类型标注的输入是**整条语句**，CTE body 是它的子作用域，上游不给派生列类型。
- 后果：`customer_sales.month_accum`、`region_rank.region_rank` 这类我们最想标注的列恰好空着，反倒是基表列有类型——观感上像"没做"。

### G3 同步 + 无缓存

- `crates/app/src/sql_lineage_window.rs:239`（画板）与 `:317`（字段链条）都是渲染路径里的直接函数调用，没有 `Task` / 后台执行器、没有结果缓存。
- 栈不是问题（见上），**帧时间是问题**：每次窗口重绘、每次切 tab 都重跑整条 `table_lineage` + `column_types`。具体耗时待刀 C 用固定 bench 出基线，本文不写未测数字。

---

## 3. 四个刀（一刀一分支、一刀一 commit）

### 刀 A —— 星号展开（G1）

- 新增 `crates/sql/src/expand.rs`：
  - `pub fn expand_stars(sql: &str, dialect: SqlDialect, tables: &[CatalogTable]) -> Option<String>`
  - 内部：`parse` → `MappingSchema`（复用 `analysis::schema_from_catalog` 的填充口径）→ `qualify_columns` → `generate`。
  - 只在「SQL 里确实有 `*` 或 `t.*`」且「目录非空」时执行；解析失败 / 无目录 / 生成失败一律返回 `None`，调用方保持旧行为。
- `crates/sql/src/table_lineage.rs` 增带目录入口（旧签名保留，避免一次改穿所有调用方）：
  - `pub fn table_lineage_with(sql, dialect, tables: &[CatalogTable]) -> Result<TableLineage, String>`
- 消费侧：`editor/services/src/sql/lineage.rs::canvas_view` 改调 `table_lineage_with`，目录由现有 `TableCatalog` 适配成 `CatalogTable`（两者都是"限定名 + 列名"，`semantic.rs:63` 的 `qualified_name` 注释即同形约定）。
- 验收：
  1. `WITH cs AS (SELECT * FROM shop.orders) SELECT * FROM cs` → 卡片字段是真实列名，**不含 `*`**；
  2. 同一句在空目录下 → 与今天完全一致（测试固定旧行为）；
  3. 用户那条 CTE 大 SQL 的 `SELECT *` 变体 → 结果集卡片字段数 > 0（当前 0 字段病例）。

### 刀 B —— CTE 列类型（G2）

- `crates/sql/src/analysis.rs` 增 `pub fn cte_column_types(sql, dialect, tables) -> HashMap<String, Vec<TypedColumn>>`：
  - 按 CTE **声明序**逐个处理，body 直接复用同文件已有的 `own_cte_bodies`（`:793`，返回 `(名字, body SQL)`，已按声明顺序）；
  - 注意 `ScopeReport` **只计数不展开**（`analysis.rs:134` 的 `nested_scopes`），所以不要指望它给层级；本期也不扩 scope tree，画板仍按"层号算坐标"的既有口径排布；
  - 每个 CTE body 单独作为语句 `annotate_types`；body 引用上游 CTE 时，用上游 CTE 的列名+已得类型先灌进 `MappingSchema` 再标（逐层递推，不做全量内联展开）；
  - 拿不到类型的列**不填**，UI 显示「未知」，不猜。
- `table_lineage` 把结果写进 CTE 卡片字段的第二行（与今天基表列同一渲染口径）。
- 验收：
  1. 用户那条 SQL：`customer_sales.month_accum`、`customer_sales.rn`、`region_rank.total_sales` 有类型；
  2. `tag_item`（`UNNEST`）仍显示「未知」——把上游边界写成断言，防止后来者以为是 bug；
  3. 多级 CTE（CTE 引用 CTE）不 panic、不串类型。

### 刀 C —— 计算离屏 + 缓存（G3）

- `crates/app/src/sql_lineage_window.rs`：`lineage_panel_with` / `column_chain_with` 改 `cx.spawn` 后台执行，UI 先出卡片骨架 + 「计算中」，回填后 `window.refresh()`。
- 缓存：键 `(sql 文本 hash, dialect, 目录版本号)`，值 `SqlPanelState`；目录版本号由现有 catalog 刷新点递增（没有就退化到不缓存，不伪造）。
- 验收：
  1. 连续重绘 10 次，第 2 次起不再重算（用计数器断言）；
  2. 大 SQL 下窗口打开与切换 tab 不卡帧（以刀 C 自带的 bench 基线为准）；
  3. 后台失败 → 面板显示既有 `problem` 文案，不白屏。

### 刀 D —— 上游对拍 oracle（可选，只进测试）

- `crates/sql/tests/` 增对拍用例：同一列分别用自研 `column_lineage` 与上游 `lineage_sql` 求值，记录**差异清单**（CTE 深度、窗口列、标量子查询）作为回归基线。
- 定位明确：**不替换主链**，只防"以后升级 sqlglot 时悄悄变差/变好"。
- 需要 `thread::Builder::stack_size(64MB)`（上游限制，见 §1）。

---

## 4. 顺序与依赖

```
刀 A（星号）──┐
刀 B（CTE 类型）├─ 都要动 table_lineage 的输出结构 → 先 A 后 B，避免两次改同一处签名
刀 C（离屏）───┘  独立，可在 A/B 之后做（否则缓存的是旧结果）
刀 D（对拍）    随时可做，不阻塞
```

每刀收尾口径沿用本仓约定：`cargo test -p rds-sql --lib` / `-p rds-editor-services` / `-p rds-app --lib` 全绿 + `cargo build -p rds-app` 零 warning + 分支合并后删除。

---

## 5. 非目标（明确不做）

- 不替换自研 `column_lineage` 主链（上游更弱的证据见 §1）。
- 不引入 `parse_with_comments`（0.11.2 在 select list 内任何注释都 `UnexpectedToken`）。
- 不用 `planner::plan` 当血缘/计划图（对 CTE 大 SQL 只出 5 步，太粗）。
- 不做 `ffi`（同进程 Rust，无收益）、不做 `executor`（教学用内存引擎）。
- 不为了"看起来完整"给 `None` 编类型。

---

## 6. 风险

| 风险 | 影响 | 对策 |
| --- | --- | --- |
| `qualify_columns` 会改写 SQL 文本（关键字大写、引号风格） | 若误把展开结果写回编辑器会污染原文 | 展开结果**只用于列清单**，绝不回写；回写路径仍走原 `rewrite` 原位回填 |
| 目录缺失或过期时展开出错误列 | 卡片显示不存在的列 | 无目录 / 目录版本不匹配 → 直接 `None` 退回旧行为 |
| 环形 CTE | 死循环 | 声明序 + 递归标记 + 层数上限 |
| 离屏计算与目录刷新竞态 | 回填旧结果 | 回填前校验缓存键里的目录版本号 |

---

## 7. 能力台账：血缘与方言转换两域（2026-12-05 核对）

口径：`0.11.2` 源码 + 本仓 `crates/sql/src` 的 `use` 与调用点逐个核对，不凭记忆。

### 7.1 血缘域

| 上游 | 我们 | 落点 | 结论 |
| --- | --- | --- | --- |
| `scope_analysis::build_scope` | 已用，**只到摘要** | `analysis.rs:141` `ScopeReport` | 未榨：作用域树。`ScopeReport.nested_scopes` 只计数（`:134`），拿不到多级 CTE 层级 → 画板分层仍靠自研层号 |
| `qualify_columns` | **未接** | 仅 `hover/jump/semantic` | 刀 A 补，收益见 §2 G1 |
| `annotate_types` | 已用 | `analysis.rs:331` | 刀 B 补 CTE 逐层，收益见 §2 G2 |
| `lineage::lineage_sql` | 已接但**无 UI 消费** | `analysis.rs:464` `lineage_of_column_with` | 全仓只有 analysis.rs 自循环 + 一句注释，产品路径走自研 `column_lineage`。保留作对拍（刀 D） |
| `pushdown_predicates` | 已用 | `analysis.rs` `pushdown_sql` | 榨干 |
| `unnest_subqueries` | **完全未用**（唯一未接的 optimizer 模块） | — | 可把标量子查询/`IN` 子查询摊平，`max_single_order` 这类列的类型与血缘可能更完整；但改 AST，必须先做小探针验证不破坏原位回填 |
| `planner::plan` | 已用 | `analysis.rs:1203/1239` | 粒度粗（大 SQL 5 步），只当速览 |
| `optimize` | 已用 | `analysis.rs:1182` | 榨干 |
| `diff_ast` | 已用 | `analysis.rs:1099` `diff_summaries` | 榨干 |

### 7.2 方言转换域

| 上游 | 我们 | 落点 | 结论 |
| --- | --- | --- | --- |
| `transpile_with_comments` | 已用（单条） | `transpiler.rs:69` | 多语句不走它：上游 `transpile` 会静默丢语句（`transpiler.rs:5-13` 有实测），我们自研 `rewrite` 逐条 |
| `validate_dialect_support` | 已用 | `transpiler.rs:280`、`analysis.rs:1318` | 转译前预检，面板「不支持」那一行就来自它 |
| `generate_pretty` | 已用 | `transpiler.rs:272` | 榨干 |
| `diff_ast` / `ChangeAction` | 已用 | `transpiler.rs:283` | 变更台账的来源 |
| `format_time_dialect` | 已用 | `analysis.rs:1310` | 榨干 |
| `DialectPlugin` / `register_dialect` / `transpile_ext` | **未用** | — | 唯一官方扩展点：将来遇到上游方言 bug 或要加私有方言时，这是不 fork 的修法。当前无需求，登记为储备 |
| `schema::ensure_schema(_nested)` | 未用 | 我们手写 `schema_from_catalog`（`analysis.rs:257`） | 等价替代，无用户可见收益，不改 |

### 7.3 结论

- 核心路径**基本榨干**：血缘 4/6 个 optimizer 模块在用，方言 7 个入口在用。
- 仍有真实收益的三处：`qualify_columns`（刀 A）、`annotate_types` 的 CTE 逐层（刀 B）、`unnest_subqueries`（待探针）。其余是"有 API、无收益"或明确不适用。
- 上游硬边界（不是接线问题，写在这里免得反复怀疑）：select list 内注释、CTE 派生列类型、`UNNEST` 类型、`planner` 粒度、`lineage` 的 CTE 下钻。
