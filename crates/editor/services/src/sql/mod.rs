// 责任: SQL 数据面的模块出口——通道门控（channel）、连接后端（executor）、联邦源（federation）、
// 元数据（metadata）、补全缓存（completion）、格式化与转译的规划（format）、执行段定位（scope）。
//
// 分工（设计 §10.3 / §10.5）：`channel` 回答"能不能发"；`executor` 回答"怎么跑、跑完装成信封"；
// `federation` 回答"哪些连接可以一起查、别名怎么叫"；`metadata` 回答"这条连接上有什么表和列"；
// `completion` 回答"按键那一刻，内存里有没有一份可交付的目录"（以及之后怎么重载）；
// `format` 回答"格式化/转译要动哪一段、哪几条没动、光标去哪"；
// `scope` 回答"这次执行到底该提交哪一段"（选区 / 光标所在语句 / 整篇）；
// `rewrite` 回答"按条件重查该下发哪条语句"（原查询 + WHERE / ORDER BY 的改写与 LIMIT 摘除）；
// `diagnostics` 回答"这份文本现在该报哪几条诊断"（词法三族 + 语义两族，只产出数据）；
// `hint` 回答"悬停该补哪一行来源、光标这句能不能下推断言"（`scope_report` / `pushdown_sql` 的唯一消费点）。
// `resources` / `lineage` 回答"这条语句用到哪些表与列、光标这列从哪来"（`table_paths` / `cte_names` /
// `scope_report` / `lineage_of_column` 的静态消费点；不需要连接与目录）。
// `plan` 回答"这句会被拆成哪些算子"（上游 `planner::plan` 的静态消费点；**不是**源库 EXPLAIN，
// 想看数据库自己的计划走执行通道的「执行计划」）。
// `translate` 回答"把这篇 SQL 换成目标方言后长什么样、哪几条翻不了"（`transpile_with_report` 的唯一消费点；
// 只产出预览态，替换正文与撤销由宿主落）。
// 依赖方向：本目录只依赖 `editor_model` 与引擎 / 外部能力 crate，不碰 GPUI、不碰 runtime。

pub mod analysis;
pub mod channel;
pub mod completion;
pub mod diagnostics;
pub mod executor;
pub mod federation;
pub mod format;
pub mod hint;
pub mod lineage;
pub mod metadata;
pub mod plan;
pub mod resources;
pub mod rewrite;
pub mod scope;
pub mod translate;
