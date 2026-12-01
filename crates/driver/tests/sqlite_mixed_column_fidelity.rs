//! B4a 回归：SQLite 混合类型列**不得丢值**。
//!
//! 缺陷背景（`native/sqlite.rs` 的 `sqlite_rows_to_arrow` 旧实现）：它按「列内最宽
//! 类型」选 Arrow 类型，却只为被选中的那一类填值。一列里混进一个 TEXT，列类型变
//! Utf8，所有 INTEGER / REAL / BLOB 行在 `string_values` 里是 `None` → 被写成 NULL。
//!
//! SQLite 是动态类型，这种列是合法数据（`CREATE TABLE t(v)` 后混插是日常）：
//! `SELECT 100 … UNION SELECT 'x'` 里 100 会直接消失。这不是显示问题，是数据丢失。
//!
//! 无需外部服务：in-memory SQLite，确定性可跑。

use arrow::array::{Array, Float64Array, Int64Array, StringArray};
use arrow::datatypes::DataType;
use rds_driver::native::sqlite::SqliteDatabase;
use rds_driver::traits::Database;
use rusqlite::Connection;

fn open_db() -> SqliteDatabase {
    SqliteDatabase::from_connection(Connection::open_in_memory().expect("打开内存 SQLite"))
}

fn string_column(result: &shared::models::QueryResult) -> (&StringArray, DataType) {
    let batch = match &result.payload {
        shared::models::QueryPayload::Batches(b) => b.first().expect("应有批次"),
        shared::models::QueryPayload::Rows(_) => panic!("走 Arrow 通道"),
    };
    let data_type = batch.schema().field(0).data_type().clone();
    let array = batch
        .column(0)
        .as_any()
        .downcast_ref::<StringArray>()
        .expect("混合列应落 Utf8");
    (array, data_type)
}

/// 整数 / 文本 / 实数 / 二进制 / NULL 混在一列：每个非 NULL 值都必须还在。
#[tokio::test]
async fn a_mixed_column_keeps_every_non_text_value() {
    let db = open_db();
    db.query("CREATE TABLE t (v)")
        .await
        .expect("建表");
    db.query("INSERT INTO t VALUES (1), ('abc'), (2.5), (x'00ff'), (NULL)")
        .await
        .expect("插入混合值");

    let result = db.query("SELECT v FROM t").await.expect("查询");
    assert_eq!(result.columns, vec!["v".to_string()]);

    let (array, data_type) = string_column(&result);
    assert_eq!(data_type, DataType::Utf8, "混合列落 Utf8 是既定降级");
    assert_eq!(array.len(), 5);

    assert!(!array.is_null(0), "整数行不能变 NULL（旧实现就丢在这里）");
    assert_eq!(array.value(0), "1");
    assert_eq!(array.value(1), "abc");
    assert!(!array.is_null(2), "实数行不能变 NULL");
    assert_eq!(array.value(2), "2.5");
    assert!(!array.is_null(3), "二进制行不能变 NULL");
    assert_eq!(array.value(3), "0x00ff", "BLOB 在混合列用可逆的 0x<hex>");
    assert!(array.is_null(4), "真 NULL 仍然是 NULL");
}

/// 纯整数列不受混合逻辑影响：必须还是 Int64（不能一刀切全变文本）。
#[tokio::test]
async fn a_pure_integer_column_stays_int64() {
    let db = open_db();
    db.query("CREATE TABLE t (i INTEGER)")
        .await
        .expect("建表");
    db.query("INSERT INTO t VALUES (1), (2), (-3)")
        .await
        .expect("插入");

    let result = db.query("SELECT i FROM t").await.expect("查询");
    let batch = match &result.payload {
        shared::models::QueryPayload::Batches(b) => b.first().expect("应有批次"),
        shared::models::QueryPayload::Rows(_) => panic!("走 Arrow 通道"),
    };
    assert_eq!(batch.schema().field(0).data_type(), &DataType::Int64);
    let array = batch
        .column(0)
        .as_any()
        .downcast_ref::<Int64Array>()
        .expect("纯整数列应是 Int64");
    assert_eq!(array.values().to_vec(), vec![1, 2, -3]);
}

/// INTEGER + REAL 且整数可被 f64 精确表示 → Float64（这是数值列，不该退化成文本）。
#[tokio::test]
async fn int_and_real_merge_to_float64_when_exactly_representable() {
    let db = open_db();
    db.query("CREATE TABLE t (n NUMERIC)")
        .await
        .expect("建表");
    db.query("INSERT INTO t VALUES (1), (2.5)")
        .await
        .expect("插入");

    let result = db.query("SELECT n FROM t").await.expect("查询");
    let batch = match &result.payload {
        shared::models::QueryPayload::Batches(b) => b.first().expect("应有批次"),
        shared::models::QueryPayload::Rows(_) => panic!("走 Arrow 通道"),
    };
    assert_eq!(batch.schema().field(0).data_type(), &DataType::Float64);
    let array = batch
        .column(0)
        .as_any()
        .downcast_ref::<Float64Array>()
        .expect("应是 Float64");
    assert_eq!(array.value(0), 1.0);
    assert_eq!(array.value(1), 2.5);
}

/// 超出 2^53 的整数与实数同列：**不许**静默转 f64（那会改值），落文本并保留原值。
#[tokio::test]
async fn a_huge_integer_next_to_real_falls_back_to_text_instead_of_changing_its_value() {
    let db = open_db();
    db.query("CREATE TABLE t (n NUMERIC)")
        .await
        .expect("建表");
    // 9007199254740993 = 2^53 + 1：f64 无法精确表示，`as f64` 会变成 9007199254740992。
    db.query("INSERT INTO t VALUES (9007199254740993), (1.5)")
        .await
        .expect("插入");

    let result = db.query("SELECT n FROM t").await.expect("查询");
    let (array, data_type) = string_column(&result);
    assert_eq!(
        data_type,
        DataType::Utf8,
        "整数超出 f64 精确范围时必须落文本，而不是把值改掉"
    );
    assert_eq!(array.value(0), "9007199254740993", "原值必须一字不差");
    assert_eq!(array.value(1), "1.5");
}
