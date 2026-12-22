//! 数据对象面板的元数据契约（守 `catalog::objects_by_schema` 的取宽）。
//!
//! `objects_by_schema()` 直接 `SELECT` 了 DuckDB 目录函数的若干列名。上游一改列名，
//! 那段 SQL 会**静默失败**（`unwrap_or_default()` → 面板一个对象都不显示，不报错），
//! 这是最难查的一类回归。所以这里把「必须存在的列」钉成断言：升级 duckdb crate
//! 时先在这里红一次，比在真机上点开面板看到空列表强。
//!
//! 同时钉两条口径：
//! 1. `duckdb_columns().column_index` 是**声明序**（不是字母序），列序是信息；
//! 2. `internal = false` 能把 `information_schema` / `pg_catalog` 挡掉——
//!    面板不再维护硬编码的系统 schema 黑名单。

use rds_engine::services::duckdb_service::DuckDbService;

fn connection() -> std::sync::Arc<std::sync::Mutex<duckdb::Connection>> {
    DuckDbService::get_or_create_duckdb().expect("进程面句柄")
}

/// 某个目录函数当前返回的列名（`DESCRIBE SELECT * FROM fn()`）。
fn describe(sql: &str) -> Vec<String> {
    let conn = connection();
    let conn = conn.lock().expect("锁");
    let mut statement = conn
        .prepare(&format!("DESCRIBE SELECT * FROM {sql}"))
        .expect("准备 DESCRIBE");
    let mut rows = statement.query([]).expect("查 DESCRIBE");
    let mut out = Vec::new();
    while let Some(row) = rows.next().expect("取行") {
        out.push(row.get::<_, String>(0).expect("列名"));
    }
    out
}

fn assert_has(columns: &[String], needed: &[&str], who: &str) {
    for name in needed {
        assert!(
            columns.iter().any(|column| column == name),
            "`{who}` 少了列 `{name}`（现有：{columns:?}）；\
             `catalog::objects_by_schema()` 的取宽要跟着改"
        );
    }
}

#[test]
fn tables_function_still_has_the_columns_we_select() {
    let columns = describe("duckdb_tables()");
    assert_has(
        &columns,
        &[
            "database_name",
            "schema_name",
            "table_name",
            "comment",
            "estimated_size",
            "column_count",
            "sql",
            "temporary",
            "internal",
        ],
        "duckdb_tables()",
    );
}

#[test]
fn views_function_still_has_the_columns_we_select() {
    let columns = describe("duckdb_views()");
    assert_has(
        &columns,
        &[
            "database_name",
            "schema_name",
            "view_name",
            "comment",
            "column_count",
            "sql",
            "temporary",
            "internal",
        ],
        "duckdb_views()",
    );
}

#[test]
fn columns_function_still_has_the_columns_we_select() {
    let columns = describe("duckdb_columns()");
    assert_has(
        &columns,
        &[
            "database_name",
            "schema_name",
            "table_name",
            "column_name",
            "column_index",
            "data_type",
            "is_nullable",
            "column_default",
            "comment",
            "internal",
        ],
        "duckdb_columns()",
    );
}

#[test]
fn column_index_is_declaration_order() {
    let conn = connection();
    let conn = conn.lock().expect("锁");
    conn.execute_batch(
        "DROP TABLE IF EXISTS memory.main.rds_meta_probe; \
         CREATE TABLE memory.main.rds_meta_probe (b INTEGER, a VARCHAR);",
    )
    .expect("建探针表");
    let mut statement = conn
        .prepare(
            "SELECT column_name FROM duckdb_columns() \
             WHERE database_name = 'memory' AND schema_name = 'main' \
               AND table_name = 'rds_meta_probe' \
             ORDER BY column_index",
        )
        .expect("准备");
    let names: Vec<String> = statement
        .query_map([], |row| row.get::<_, String>(0))
        .expect("查")
        .filter_map(Result::ok)
        .collect();
    conn.execute_batch("DROP TABLE memory.main.rds_meta_probe")
        .expect("收掉探针表");
    assert_eq!(
        names,
        vec!["b".to_string(), "a".to_string()],
        "`column_index` 必须是声明序（b 先建就是第 1 列），按它排才能还原 DDL 的列序"
    );
}

#[test]
fn internal_false_hides_system_catalogues() {
    let conn = connection();
    let conn = conn.lock().expect("锁");
    let mut statement = conn
        .prepare("SELECT count(*) FROM duckdb_schemas() WHERE internal = false AND schema_name IN ('information_schema', 'pg_catalog')")
        .expect("准备");
    let mut rows = statement.query([]).expect("查");
    let row = rows.next().expect("取行").expect("有行");
    let internal_hidden: i64 = row.get(0).expect("计数");
    assert_eq!(
        internal_hidden, 0,
        "`internal = false` 应当挡掉 information_schema / pg_catalog"
    );
}
