//! K5 回归：**大结果按阈值落本地表，回执只带"表在哪、多少行"**。
//!
//! ## 钉的是什么
//!
//! 取数百万行时，把行物化成 `Vec<Vec<CellValue>>` 进内存是唯一走不通的一步：DBeaver 的
//! 1 GB 堆在约 4.3 万行就见底，而这里要的是"取完还能活着给出结果"。所以执行端口在取数
//! 收尾时按 **Arrow 载荷** 估算字节，过阈值就落 `tmp_q_`，回执只带表名与行数。
//!
//! 四条口径：
//! 1. 过阈值 → `Some(SpillRef)`，载荷清空（同一份数据不在内存里再活一遍）；
//! 2. 行数照报：`TableData::row_count()` 读 `reported_rows`，不能在状态栏说谎成 0 行；
//! 3. **没有主人不落表**（`owner` 为空 = 没人负责清场，宁可不落）；
//! 4. 阈值内行为零变化（载荷原样、`None`）。
//!
//! 不连真库：Arrow 批就地造。

use std::sync::Arc;

use arrow::array::{ArrayRef, Int64Array, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;

use engine::services::sql_service::{AuditMark, SqlExecuteResult};
use rds_app::editor_ports::sql::{outcome, spill_if_large};
use shared::models::{QueryPayload, QueryResult};

fn executed(rows: i64) -> SqlExecuteResult {
    let schema = Arc::new(Schema::new(vec![
        Field::new("id", DataType::Int64, false),
        Field::new("name", DataType::Utf8, true),
    ]));
    let ids: ArrayRef = Arc::new(Int64Array::from_iter_values(0..rows));
    let names: ArrayRef = Arc::new(StringArray::from_iter_values(
        (0..rows).map(|i| format!("row-{i}")),
    ));
    let batch = RecordBatch::try_new(schema, vec![ids, names]).expect("批造不出来");
    SqlExecuteResult {
        result: QueryResult::with_batches_and_types(
            vec!["id".to_string(), "name".to_string()],
            vec!["int8".to_string(), "text".to_string()],
            vec![batch],
            Some(true),
        ),
        elapsed_ms: 5,
        truncated: false,
        audit: AuditMark::default(),
        applied: None,
    }
}

#[test]
fn oversized_result_spills_and_reports_its_row_count() {
    let mut ran = executed(3_000);
    // 阈值给 1 字节：一份正常大小的批必然超过它（只为触发分支，不是真跑 96 MiB）
    let spill = spill_if_large(&mut ran, "doc-k5", 1)
        .expect("落表失败")
        .expect("超过阈值却没落表");

    assert_eq!(spill.rows, 3_000, "回执要带表里的真实行数");
    assert!(!spill.table.is_empty(), "表名不能是空的");
    assert!(
        matches!(&ran.result.payload, QueryPayload::Batches(batches) if batches.is_empty()),
        "落表之后载荷必须清空：同一份数据不该在内存里再活一遍"
    );

    // 行数照报：状态栏读 row_count，不能在 0 行上撒谎
    let projected = outcome(ran, Some(spill)).expect("回执翻译失败");
    assert_eq!(projected.table.row_count(), 3_000);
    assert_eq!(projected.table.rows().len(), 0, "行不在回执里");
}

#[test]
fn without_an_owner_nothing_is_spilled() {
    let mut ran = executed(10);
    let spill = spill_if_large(&mut ran, "", 1).expect("判定不该失败");
    assert!(spill.is_none(), "没有主人就不落表（没人清场等于泄漏）");
    assert!(
        matches!(&ran.result.payload, QueryPayload::Batches(batches) if !batches.is_empty()),
        "不落表时载荷必须原样留着"
    );
}

#[test]
fn within_threshold_behaviour_is_unchanged() {    let mut ran = executed(10);
    let spill = spill_if_large(&mut ran, "doc-k5", usize::MAX).expect("判定不该失败");
    assert!(spill.is_none(), "阈值内不该落表");
    let projected = outcome(ran, None).expect("回执翻译失败");
    assert_eq!(projected.table.row_count(), 10);
    assert_eq!(projected.table.rows().len(), 10, "行照旧随回执回来");
    assert!(projected.spill.is_none());
}

#[test]
fn typed_estimate_over_threshold_spills_even_when_arrow_bytes_are_under() {
    // 判据取两个口径的较大者（`editor_ports/sql.rs::spill_if_large`）：
    // Arrow 实测（下界）没到阈值、面板侧 `行数 × 列数 × 32 B`（上界）过了阈值的那一档，
    // 也必须在 tokio 线程上落表——否则留给 UI 线程的 `ResultEntry::try_spill` 同步灌 DuckDB，
    // 就是「取全量落地时卡一下」的那一处。
    let rows = 1_000i64;
    let mut ran = executed(rows);
    let QueryPayload::Batches(batches) = &ran.result.payload else {
        panic!("用例前提：列式载荷");
    };
    let arrow_bytes: usize = batches
        .iter()
        .map(|batch| batch.get_array_memory_size())
        .sum();
    let typed_bytes = (rows as usize)
        * ran.result.columns.len()
        * result_panel::store::RowSource::CELL_ESTIMATE_BYTES;
    assert!(
        arrow_bytes < typed_bytes,
        "用例前提：Arrow 实测（{arrow_bytes}）必须小于 typed 估算（{typed_bytes}）"
    );
    // 阈值卡在两者之间：只按 Arrow 判不会落表，按取大判必须落表
    let limit = typed_bytes - 1;
    assert!(
        arrow_bytes <= limit,
        "Arrow 实测（{arrow_bytes}）必须仍在阈内（{limit}），否则测不到新判据"
    );

    let spill = spill_if_large(&mut ran, "doc-k5", limit)
        .expect("判定不该失败")
        .expect("typed 估算超阈值就该落表");
    assert_eq!(spill.rows, rows as usize, "回执要带表里的真实行数");
}

#[test]
fn entry_of_adopts_the_spilled_table_instead_of_copying_rows() {
    use editor_model::result::{Column, Envelope, ExecMeta, Outcome, SpillRef, TableData};
    use rds_app::editor_result::entry_of;

    let columns = vec![
        Column::new("id".to_string(), "int8".to_string()),
        Column::new("name".to_string(), "text".to_string()),
    ];
    // 落表档的回执：列在、行不在、行数由 `reported_rows` 说
    let table = TableData::new(columns, Vec::new(), false)
        .expect("空行不会破坏行宽")
        .with_reported_rows(3_000);
    let envelope = Envelope::new("doc-k5", "run-k5", Some(5), Outcome::Table(table)).with_meta(
        ExecMeta {
            sql: "select * from big".to_string(),
            connection: None,
            channel: Default::default(),
            placement: Default::default(),
            affected_rows: None,
            has_more: false,
            audit: None,
            spill: Some(SpillRef {
                table: "tmp_q_k5_entry_adopt".to_string(),
                rows: 3_000,
            }),
        },
    );

    let entry = entry_of(envelope).expect("落表回执应当成条目");
    assert_eq!(entry.row_count(), 3_000, "行数照报，不能显示 0 行");
    assert!(
        entry.source.is_spilled(),
        "落表回执必须认领成 Spill 源，不能再建一份内存源"
    );
    assert!(entry.spill_degraded.is_none(), "认领成功没有降级原因");
}
