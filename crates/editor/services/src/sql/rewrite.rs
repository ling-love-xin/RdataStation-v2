// 责任: 结果集重查语句的改写出口（「按条件重查 / 筛选设置应用」用）——把原查询与用户给的
//       WHERE（可带自定义 ORDER BY）拼成一条可直接下发的语句，并交回被去掉的 LIMIT 原文。
//
// 分工（设计 §10.3）：实现只有一份，在 `rds-sql` 的 `filter` 模块（sqlglot tokenizer 定位顶层
// 子句，字符串 / 注释里的 limit、order by 不算子句）。本文件不重写拼接逻辑，只把结果类型的
// 名字收在本层（app 不必为了一个类型去依赖 `rds-sql`），并保留"改写失败即拒绝"的语义。
// 依赖方向：只依赖 `rds-sql`，不碰 GPUI、不碰 runtime。
//
// 口径（对齐 DBeaver 与旧宿主 `host/results/filter.rs`）：
// - `rewrite_with_where`：条件**原样**进 WHERE（筛选条里的文本本身就是一条 WHERE 条件）；
// - `rewrite_with_where_order`：多一个自定义 ORDER BY，给了就替换原排序；
// - 两者都会去掉原查询的顶层 LIMIT，`dropped_limit` 交回给界面提示（不说用户会以为行变多了）。

pub use rds_sql::{
    rewrite_as_count, rewrite_with_column_filter, rewrite_with_filter, rewrite_with_grouping,
    rewrite_with_order, rewrite_with_where, rewrite_with_where_order, Rewrite as SqlRewrite,
};
