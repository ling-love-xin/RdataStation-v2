//! 星号展开的口径单测：每条锁一个上游实测行为（探针 `.rds/tmp/star-probe2.log`）。
//!
//! 这里断言的全是**列清单**，不是文本：展开结果只给卡片取字段用，不回写编辑器。

use super::*;

fn orders() -> TypedTable {
    TypedTable {
        qualified_name: "shop.orders".to_string(),
        columns: vec![
            ("id".to_string(), "int".to_string()),
            ("amount".to_string(), "decimal(12,2)".to_string()),
            ("note".to_string(), "varchar".to_string()),
        ],
    }
}

fn customers() -> TypedTable {
    TypedTable {
        qualified_name: "customers".to_string(),
        columns: vec![
            ("customer_id".to_string(), "int".to_string()),
            ("name".to_string(), "varchar".to_string()),
        ],
    }
}

fn columns_of(sql: &str) -> Vec<String> {
    output_columns(sql, SqlDialect::Duckdb).unwrap_or_default()
}

#[test]
fn cte_star_and_outer_star_both_expand() {
    let tables = [orders()];
    let text = expand_stars(
        "WITH picked AS (SELECT * FROM shop.orders) SELECT * FROM picked",
        SqlDialect::Duckdb,
        &tables,
    )
    .expect("目录命中就应展开");

    let ctes = cte_columns(&text, SqlDialect::Duckdb);
    assert_eq!(ctes.len(), 1, "CTE 应还在：{text}");
    assert_eq!(
        ctes[0].1,
        vec!["id".to_string(), "amount".to_string(), "note".to_string()],
        "CTE 的星号应换成目录列：{text}"
    );
    assert_eq!(
        columns_of(&text),
        vec!["id".to_string(), "amount".to_string(), "note".to_string()],
        "外层星号同样展开：{text}"
    );
    assert!(!text.contains('*'), "展开后不该再有星号：{text}");
}

#[test]
fn derived_table_star_expands() {
    let tables = [customers()];
    let text = expand_stars(
        "SELECT * FROM (SELECT * FROM customers) x",
        SqlDialect::Duckdb,
        &tables,
    )
    .expect("派生表星号也能展开");
    assert_eq!(
        columns_of(&text),
        vec!["customer_id".to_string(), "name".to_string()],
        "派生表星号展开：{text}"
    );
}

#[test]
fn explicit_column_and_star_mix_keeps_both() {
    let tables = [customers()];
    let text = expand_stars(
        "WITH picked AS (SELECT customer_id, name FROM customers) \
         SELECT picked.customer_id, * FROM picked",
        SqlDialect::Duckdb,
        &tables,
    )
    .expect("混写应展开星号部分");
    assert_eq!(
        columns_of(&text),
        vec![
            "customer_id".to_string(),
            "customer_id".to_string(),
            "name".to_string()
        ],
        "写明的列保留、星号补在后面：{text}"
    );
}

#[test]
fn join_star_keeps_both_sides_and_duplicate_names() {
    let tables = [customers(), orders()];
    let text = expand_stars(
        "SELECT * FROM customers c JOIN shop.orders o ON c.customer_id = o.id",
        SqlDialect::Duckdb,
        &tables,
    )
    .expect("两表都在目录里就能展开");
    let columns = columns_of(&text);
    assert!(columns.contains(&"customer_id".to_string()), "{columns:?}");
    assert!(columns.contains(&"amount".to_string()), "{columns:?}");
    assert_eq!(
        columns.iter().filter(|c| *c == "customer_id").count(),
        1,
        "普通列名只出现一次（同名列在左侧表）：{columns:?}"
    );
}

#[test]
fn unknown_table_is_refused_instead_of_emptying_the_projection() {
    // 上游对目录外表的星号会生成 `SELECT  FROM t`（空投影、不可再解析），必须退回
    let text = expand_stars("SELECT * FROM missing_table", SqlDialect::Duckdb, &[]);
    assert!(text.is_none(), "目录没命中就不展开：{text:?}");
}

#[test]
fn multi_level_cte_star_chain_is_refused() {
    // 实测：上游只展平第一跳，第二跳成了空投影、整句不可再解析 —— 宁可退回旧行为
    let tables = [orders()];
    let text = expand_stars(
        "WITH a AS (SELECT * FROM shop.orders), b AS (SELECT * FROM a) SELECT * FROM b",
        SqlDialect::Duckdb,
        &tables,
    );
    assert!(text.is_none(), "多级 CTE 星号链不展开：{text:?}");
}

#[test]
fn no_star_means_no_work() {
    let tables = [orders()];
    assert!(
        expand_stars("SELECT id FROM shop.orders", SqlDialect::Duckdb, &tables).is_none(),
        "没有星号就直接不做"
    );
    assert!(
        expand_stars(
            "SELECT count(*) FROM shop.orders",
            SqlDialect::Duckdb,
            &tables
        )
        .is_none(),
        "count(*) 不是通配投影，不展开"
    );
}
