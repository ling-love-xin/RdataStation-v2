//! `SELECT *` / `t.*` 展开：`qualify_columns` 在本仓的**唯一血缘侧消费点**。
//!
//! # 为什么需要它
//!
//! 血缘画板的字段清单来自 [`super::parser::output_columns`]，它对通配符只能原样回
//! `*` / `t.*`——卡片于是显示一个星号字段，或（CTE 场景）干脆 0 字段。上游
//! `qualify_columns` 能按表目录把星号换成真实列名，悬停 / 跳转 / 语义诊断早已在用它，
//! 只有血缘链路没接。本模块就是那一接。
//!
//! # 口径（实测 `sqlglot-rust 0.11.2`，探针见 `.rds/tmp/star-probe2.log`）
//!
//! - **单趟就够的场景**：CTE 内星号 + 外层星号、派生表星号、显式列与星号混写，
//!   一次 `qualify_columns` 全部展开成真实列名（列序与 `SELECT *` 的真实语义一致）。
//! - **必须退回的两种场景**：
//!   1. 目录里没有这张表 → 上游把 `*` 展成**空投影**（`SELECT  FROM unknown_table`），
//!      再解析直接失败。这里用「重新 parse 一遍」当闸门，失败就返回 `None`。
//!   2. 多级 CTE 星号链（`WITH a AS (SELECT * FROM t), b AS (SELECT * FROM a) …`）→
//!      上游只展平第一跳，第二跳变成空投影、整句不可再解析，同一条闸门拦下。
//!      退回旧行为（卡片给出口径说明），不做半吊子的"部分展开"。
//!
//! # 边界
//!
//! - **只产出列清单用的 SQL，绝不回写编辑器**：`qualify_columns` 会改写字面（关键字大写、
//!   引号风格、限定名补全），写回会污染原文。回写路径仍走 [`super::rewrite`] 的原位回填。
//! - 没有目录、目录没命中、展开后仍有星号、展开结果不可再解析 —— 一律 `None`，
//!   调用方保持今天的行为（宁可不展开，也不猜）。

use sqlglot_rust::optimizer::qualify_columns::qualify_columns;
use sqlglot_rust::{generate, parse};

use super::analysis::{catalog_of, schema_from_catalog_counted, TableCatalog, TypedTable};
use super::engine::SqlDialect;
use super::parser::output_columns;
use super::refs::to_inner_dialect;
use super::tables::cte_columns;

/// 快照目录版（与 [`super::column_types`] 同口径：`&[TypedTable]`）
pub fn expand_stars(sql: &str, dialect: SqlDialect, tables: &[TypedTable]) -> Option<String> {
    expand_stars_with(sql, dialect, &catalog_of(tables))
}

/// 把 `SELECT *` 展开成真实列名的 SQL（只用于取列清单）
///
/// `None` 的含义是「这次不展开」，不是错误：调用方应按原文继续（并保留口径说明）。
pub fn expand_stars_with(
    sql: &str,
    dialect: SqlDialect,
    catalog: &dyn TableCatalog,
) -> Option<String> {
    // 便宜的前置闸门：没有星号就没有可展开的东西（`count(*)` 也会进来，后面会被判掉）
    if !sql.contains('*') {
        return None;
    }
    let inner = to_inner_dialect(dialect);
    let statement = parse(sql, inner).ok()?;
    let (schema, registered) = schema_from_catalog_counted(dialect, sql, catalog).ok()?;
    // 目录一张表都没命中：上游会把星号展成空投影，不能展开
    if registered == 0 {
        return None;
    }
    let qualified = qualify_columns(statement, &schema);
    let text = generate(&qualified, inner);
    // 闸门一：展开结果必须还能解析（空投影 / 残缺语句在这里被挡下）
    parse(&text, inner).ok()?;
    // 闸门二：输出列里不许再有星号，也不许一条都没有（`count(*)` 这种本来就没可展的）
    let columns = output_columns(&text, dialect).ok()?;
    if columns.is_empty() || columns.iter().any(|column| column.contains('*')) {
        return None;
    }
    // 闸门三：CTE 的列也不许留星号或空（多级 CTE 星号链就在这里被挡下）
    let ctes = cte_columns(&text, dialect);
    if ctes
        .iter()
        .any(|(_, columns)| columns.is_empty() || columns.iter().any(|column| column.contains('*')))
    {
        return None;
    }
    Some(text)
}

#[cfg(test)]
mod tests;
