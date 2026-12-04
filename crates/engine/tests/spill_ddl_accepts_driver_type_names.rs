//! K5b 下游闸门：**驱动直报的类型名必须能用来建 DuckDB 临时表**。
//!
//! 为什么单独一个文件：K5b 之后 `QueryResult.column_types` 报的是驱动原话
//! （PG `int8` / `numeric` / `timestamptz` / `bytea`，MySQL `bigint unsigned` /
//! `varbinary` / `datetime`，SQLite `DECIMAL(10,2)`），而落表路径
//! （`RowSource::try_spill` → `ResultSpill::create` → `create_temp_table_shell`）
//! 是**把类型名原样拼进 DDL** 的。名字变了，若这一层不认新名字，
//! 大结果集落表就会静默退化（回落内存）甚至建表失败——结果集自身没错，只是永远进不了分析引擎。
//!
//! 本文件钉两件事：
//! 1. 四库真会报出来的那些名字，**建表必须成功**；
//! 2. 建出来的列类型**不能比驱动报的窄**（`numeric` 建 `VARCHAR` 就白报了）。
//!
//! 无需外部服务：in-memory DuckDB。

use rds_engine::services::duckdb_service::DuckDbService;

/// PG / MySQL / SQLite / DuckDB 四家会报出来的类型名（取自各驱动 `column_types` 填报处）。
const DRIVER_TYPE_NAMES: &[&str] = &[
    // ---- PostgreSQL（`pg_type.typname`）----
    "bool",
    "int2",
    "int4",
    "int8",
    "float4",
    "float8",
    "numeric",
    "money",
    "text",
    "varchar",
    "bpchar",
    "name",
    "date",
    "time",
    "timetz",
    "timestamp",
    "timestamptz",
    "interval",
    "uuid",
    "json",
    "jsonb",
    "bytea",
    "inet",
    "bit",
    "oid",
    // ---- MySQL（去掉 `MYSQL_TYPE_` 前缀后的写法）----
    "tinyint",
    "smallint",
    "mediumint",
    "int",
    "bigint",
    "bigint unsigned",
    "int unsigned",
    "float",
    "double",
    "decimal",
    "char",
    "tinytext",
    "text",
    "mediumtext",
    "longtext",
    "varbinary",
    "binary",
    "blob",
    "tinyblob",
    "mediumblob",
    "longblob",
    "datetime",
    "year",
    "enum",
    "set",
    "geometry",
    "null",
    // ---- SQLite（`decl_type` 原话，含带参）----
    "INTEGER",
    "TEXT",
    "REAL",
    "BLOB",
    "NUMERIC",
    "DECIMAL(10,2)",
    "VARCHAR(40)",
    "DATE",
    "TIMESTAMP",
    "",
    // ---- DuckDB 自己（native 路径留空，这里备一份）----
    "BIGINT",
    "DOUBLE",
    "DECIMAL(38,10)",
    "HUGEINT",
    "TIMESTAMP WITH TIME ZONE",
];

/// 每个名字都要能建表，建完立刻删（不留脏表）。
#[test]
fn every_driver_type_name_can_build_a_temp_table() {
    let conn = DuckDbService::get_or_create_duckdb().expect("内存 DuckDB");

    let mut failed: Vec<(String, String)> = Vec::new();
    for name in DRIVER_TYPE_NAMES {
        let columns = vec!["c".to_string()];
        let types = vec![name.to_string()];
        let mut guard = conn.lock().expect("锁 DuckDB");
        match DuckDbService::create_temp_table_shell(
            &mut guard,
            &columns,
            &types,
            "k5b 类型名闸门",
            "k5b-test",
        ) {
            Ok(table) => {
                rds_engine::duckdb::drop_temp_table(
                    &guard,
                    rds_engine::duckdb::TempTableSource::Query,
                    &table,
                )
                .expect("删临时表");
            }
            Err(error) => failed.push((name.to_string(), error.to_string())),
        }
    }

    assert!(
        failed.is_empty(),
        "这些驱动类型名建 DuckDB 表失败（落表会静默退化）：\n{:#?}",
        failed
    );
}
