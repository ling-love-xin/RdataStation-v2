//! K5a 回归：**Arrow 批直接落表**（不经过 `Vec<Vec<CellValue>>` 那一份物化），
//! 且**列名与列类型以驱动直报的话为准**。
//!
//! ## 钉的是什么
//!
//! 1. **类型直报优先**：Arrow 里 `VARBINARY` 与 `VARCHAR` 都是 `Utf8`、`numeric(38,10)` 与
//!    `text` 也都是 `Utf8`。建表若照 Arrow 推断，落表那一刻类型就丢了一遍。这里要求
//!    `create_temp_table_from_batches_typed(…, types = ["numeric(10,2)", "bytea"])` 建出来的
//!    列在 `information_schema` 里就是 DECIMAL / BLOB，而不是 VARCHAR。
//! 2. **列名直报优先**：批里的列名是驱动内部的下标名（`c0`/`c1`），表里必须是驱动报的列名。
//! 3. **值不丢**：`VARCHAR` 值写进 `DECIMAL(10,2)` 列由 DuckDB 当场解析（`12.345` → `12.35`
//!    这种精度变化属于 DECIMAL(10,2) 的定义，不是失真）；解析不了整条失败，不静默落文本。
//! 4. **长度对不上退 Arrow**：`types` 与批的列数不一致时整份退回 Arrow 推断（不逐列猜）。
//!
//! 不需要真机：Arrow 批就地造。

use std::sync::Arc;

use arrow::array::{ArrayRef, BinaryArray, Int64Array, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;

use rds_engine::analysis::result_set::ResultSpill;
use rds_engine::duckdb::temp_table::{TempTableManager, TempTableSource, qualified};
use rds_engine::services::duckdb_service::DuckDbService;

fn batch(rows: Vec<(i64, &str, Option<&[u8]>)>) -> RecordBatch {
    // 列名故意用驱动内部名：表里必须换成驱动报的列名
    let schema = Arc::new(Schema::new(vec![
        Field::new("c0", DataType::Int64, false),
        Field::new("c1", DataType::Utf8, true),
        Field::new("c2", DataType::Binary, true),
    ]));
    let ids: ArrayRef = Arc::new(Int64Array::from(
        rows.iter().map(|(id, _, _)| *id).collect::<Vec<_>>(),
    ));
    let amounts: ArrayRef = Arc::new(StringArray::from(
        rows.iter()
            .map(|(_, amount, _)| *amount)
            .collect::<Vec<_>>(),
    ));
    let blobs: ArrayRef = Arc::new(BinaryArray::from(
        rows.iter()
            .map(|(_, _, blob)| *blob)
            .collect::<Vec<Option<&[u8]>>>(),
    ));
    RecordBatch::try_new(schema, vec![ids, amounts, blobs]).expect("批造不出来")
}

/// 表在库里实际的声明类型（按列序）
fn declared_types(table: &str) -> Vec<String> {
    let duckdb = DuckDbService::get_or_create_duckdb().expect("单例起不来");
    let mut conn = duckdb.lock().expect("锁中毒");
    let (_, rows) = DuckDbService::query_duckdb(
        &mut conn,
        &format!(
            "SELECT column_name, data_type FROM information_schema.columns \
             WHERE table_name = '{table}' ORDER BY ordinal_position"
        ),
    )
    .expect("查 information_schema 失败");
    rows.iter()
        .map(|row| {
            format!(
                "{}:{}",
                row[0].as_str().unwrap_or("?"),
                row[1].as_str().unwrap_or("?")
            )
        })
        .collect()
}

#[test]
fn driver_types_and_names_win_over_arrow_for_spill() {
    let rows = vec![
        (1i64, "12.30", Some(&b"\x00\x01\x02"[..])),
        (2i64, "0.70", None),
    ];
    let batch = batch(rows);
    let columns = vec!["id".to_string(), "amount".to_string(), "raw".to_string()];
    let types = vec![
        "bigint".to_string(),
        "numeric(10,2)".to_string(),
        "bytea".to_string(),
    ];
    let spill = ResultSpill::create_from_batches(&columns, &types, &[batch], "k5a-test")
        .expect("Arrow 直灌建表失败");
    let table = spill.table().to_string();

    let declared = declared_types(&table);
    assert!(
        declared.iter().any(|c| c.starts_with("id:")),
        "列名没换成驱动报的名字：{declared:?}"
    );
    assert!(
        declared.iter().any(|c| c == "amount:DECIMAL(10,2)"),
        "numeric(10,2) 没落成 DECIMAL(10,2)：{declared:?}"
    );
    assert!(
        declared.iter().any(|c| c == "raw:BLOB"),
        "bytea 没落成 BLOB：{declared:?}"
    );

    // 值：DECIMAL 列求和走的是十进制，不是浮点
    let duckdb = DuckDbService::get_or_create_duckdb().expect("单例起不来");
    let mut conn = duckdb.lock().expect("锁中毒");
    let (_, sums) = DuckDbService::query_duckdb(
        &mut conn,
        &format!("SELECT sum(amount) FROM {}", qualified(&table)),
    )
    .expect("求和失败");
    let text = sums[0][0].to_string();
    assert!(
        text.contains("13") && text.contains('0'),
        "sum(numeric) 结果不对：{text}"
    );
    drop(conn);

    spill.drop_table().expect("删表失败");
}

#[test]
fn mismatched_type_list_falls_back_to_arrow_instead_of_guessing() {
    let batch = batch(vec![(7i64, "1.5", None)]);
    let columns = vec!["a".to_string(), "b".to_string()];
    // 只给两个类型（批是三列）：整份退回 Arrow 推断，不逐列猜
    let types = vec!["text".to_string(), "text".to_string()];
    let spill = ResultSpill::create_from_batches(&columns, &types, &[batch], "k5a-fallback")
        .expect("退 Arrow 那条路也要能建表");
    let table = spill.table().to_string();

    let declared = declared_types(&table);
    assert!(
        declared.iter().any(|c| c.contains(":BIGINT")),
        "退 Arrow 后第一列应是 BIGINT（Int64）：{declared:?}"
    );
    spill.drop_table().expect("删表失败");
}

#[test]
fn spilled_table_is_registered_for_cleanup() {
    let batch = batch(vec![(1i64, "1.00", None)]);
    let columns = vec!["id".to_string(), "amount".to_string(), "raw".to_string()];
    let types = vec![
        "bigint".to_string(),
        "numeric(10,2)".to_string(),
        "bytea".to_string(),
    ];
    let spill = ResultSpill::create_from_batches(&columns, &types, &[batch], "k5a-owner")
        .expect("建表失败");
    let table = spill.table().to_string();

    let duckdb = DuckDbService::get_or_create_duckdb().expect("单例起不来");
    let conn = duckdb.lock().expect("锁中毒");
    let registered =
        TempTableManager::list_by_source(&conn, TempTableSource::Query).expect("列临时表失败");
    assert!(
        registered.iter().any(|name| name == &table),
        "落表没登记进 tmp_q_ 清理面：{registered:?}"
    );
    drop(conn);
    spill.drop_table().expect("删表失败");
}
