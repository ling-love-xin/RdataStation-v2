//! 结果存储（**结果集的唯一权威**）
//!
//! 视图只是投影：结果网格从 `ResultStore` 读列与行，自己不缓存数据（架构 §4 状态地图、
//! 不变式"结果只有 `ResultStore`"）。这样将来加第二个视图（内联输出 / 导出 / 洞察）
//! 时不会出现"两个视图各存一份、对不上"。
//!
//! ## 每份文档一份**结果集列表**（B2）
//!
//! 每份文档记的是 `Vec<ResultEntry>` + **当前选中项**，落位由发起边界按口径 A 决定
//! （刀 3b-2b-4，对齐 DBeaver 重跑语义）：
//!
//! - [`ResultPlacement::Replace`]：替换**当前选中**的那一份——普通运行默认走这里（复用当前
//!   页，空槽时自建第一份），「刷新」/ 筛选 / 提交回读等原地重查也走这里；
//! - [`ResultPlacement::NewSet`]：追加一份新的并**切到新结果**——显式「追加结果页」、钉住页
//!   重跑、批量执行每句一个、EXPLAIN 与分析派生等需要并排保留的路径。
//!
//! 上限 [`RESULT_SET_SOFT_LIMIT`]（对齐 DBeaver：20 份）是**提醒阈值**，不是淘汰阈值——
//! 到 20 份只提醒一次，一份都不删（结果集是这次会话的成果，删掉就是丢用户的数据）。
//!
//! ## 行数据（typed + 分页共享）
//!
//! [`ResultEntry::rows`] 是 [`Rows`]（`CellValue` 页 + `Arc` 快照）：NULL 在类型上就是
//! `CellValue::Null`（与字面 `"NULL"` 的字符串不同形），数值 / 布尔不再压成字符串；
//! 快照克隆只加一次引用计数，追加只推入新页。**文本只在边界物化**（导出、剪贴板、洞察端口），
//! 网格路径走 `as_grid_text`（NULL → `NULL`）、复制 / 导出走 `as_text`（NULL → 空字段）。
//! 只给文本矩阵的历史回执仍从 [`ResultEntry::success`] 进来（按 `CellValue::Text` 收），
//! 那种入口的「真 NULL」只能靠 `nulls` 位图（`is_null` 两种来源都覆盖）。
//!
//! ## 列类型
//!
//! [`ResultEntry::column_types`] 记**每列的语义类型**（[`ColumnKind`]）：渲染据此决定数字右对齐、
//! 布尔 / 时间用等宽字体、表头显示类型小标签。类型缺失 = 「没报」，渲染走「无类型」一档，
//! 不会因为“不知道类型”就错位；驱动没报时形状仍是空 vec，上游接上后只需
//! [`ResultEntry::with_column_types`] 一处填值。
//!
//! ## 模块拆分（2026-10-29）
//!
//! 原单文件 2272 行按职责拆成三个子模块，**对外 API 不变**（`crate::store::*` 路径由本文件
//! 重导出保持；editor 侧经 `crate::store` 引用的 `ResultPlacement` 等不受影响）：
//!
//! - [`entry`]：结果条目（`ResultEntry`）+ 列类型（`ColumnKind` / `ColumnType`）+ 落位语义
//!   （`ResultPlacement` / `Pushdown`）+ 提醒阈值常量（`RESULT_SET_SOFT_LIMIT`），含条目相关测试；
//! - [`array`]：PG 数组字面量解析（`{a,b}` / `{}` / `{{1,2},{3,4}}`，含引号 / NULL 元素），
//!   给「数组列展开」用（`ColumnKind::Array` 的值侧）；
//! - [`fact`]：事实档载体状态（`FactState` 三态状态机，L0 事实层）；
//! - [`rows`]：行数据容器（`Rows`：`CellValue` 页 + `Arc` 快照 + 修订号），含分页 / 快照 / 页级复制测试；
//! - [`store`]：`ResultStore` 集合与逐文档结果槽（`DocumentResults`）、追加合并
//!   （`merge_fact_state`），含集合相关测试。

mod array;
mod entry;
mod fact;
mod rows;
mod source;
mod store;

pub use array::{ArrayItem, format_array_items, parse_pg_array_literal};
pub use entry::{
    ColumnKind, ColumnType, Pushdown, RESULT_SET_SOFT_LIMIT, ResultEntry, ResultPlacement,
};
pub use fact::FactState;
pub use rows::{PAGE_ROWS, Row, Rows};
pub use source::{RowSource, WINDOW_ROWS, WindowCache};
pub use store::{CountState, ResultStore, SetId};
