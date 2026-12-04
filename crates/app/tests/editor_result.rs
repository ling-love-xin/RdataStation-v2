// 责任: 回执 → 结果条目的形态翻译单测（表 / 失败 / 非表形态 / 落位映射）。

use editor_model::channel::ExecChannel;
use editor_model::result::{CellValue, Column, Envelope, ExecMeta, Outcome, Placement, TableData};
use rds_app::editor_result::{entry_of, placement_of};
use result_panel::store::ResultPlacement;

fn table(truncated: bool) -> TableData {
    TableData::new(
        vec![
            Column::new("id", "int8"),
            Column::new("name", "text"),
            Column::new("note", ""),
        ],
        vec![
            vec![
                CellValue::Int(1),
                CellValue::Text("甲".into()),
                CellValue::Null,
            ],
            vec![
                CellValue::Int(2),
                CellValue::Text("乙".into()),
                CellValue::Text("".into()),
            ],
        ],
        truncated,
    )
    .expect("行宽一致")
}

fn meta() -> ExecMeta {
    ExecMeta {
        sql: "select id, name, note from t".to_string(),
        connection: Some("prod-mysql".to_string()),
        channel: ExecChannel::Accelerated,
        placement: Placement::NewSet,
        affected_rows: Some(3),
        has_more: true,
        audit: None,
        spill: None,
    }
}

#[test]
fn fetch_facts_land_on_the_entry_verbatim() {
    use editor_model::result::{FetchConsistency, FetchFacts, FetchLimit, FetchStop};

    let facts = FetchFacts {
        limit: FetchLimit::ClientSideStop,
        consistency: FetchConsistency::Moving,
        // 本次是「取全部」撞到行数闸门：原因也要原样到条目（这正是新增字段的价值）。
        stop: FetchStop::RowBudget,
    };
    let envelope = Envelope::new(
        "doc-1",
        "run-1",
        Some(35),
        Outcome::Table(table(true).with_fetch(facts)),
    )
    .with_meta(meta());
    let entry = entry_of(envelope).expect("表格要落结果条目");
    assert_eq!(
        entry.fetch, facts,
        "取数事实必须原样到结果条目，不能在路上悄悄降成 Unknown"
    );
}

#[test]
fn fresh_table_stays_unknown_instead_of_pretending_client_side() {
    let envelope = Envelope::new("doc-1", "run-2", Some(35), Outcome::Table(table(false)))
        .with_meta(meta());
    let entry = entry_of(envelope).expect("表格要落结果条目");
    assert_eq!(
        entry.fetch,
        editor_model::result::FetchFacts::default(),
        "没走取数通道就是 Unknown，不得冒充 ClientSideStop"
    );
}

#[test]
fn a_table_envelope_becomes_a_result_entry_with_null_kept_apart_from_empty_text() {
    let envelope = Envelope::new("doc-1", "run-1", Some(35), Outcome::Table(table(true)))
        .with_meta(meta());
    let entry = entry_of(envelope).expect("表格要落结果条目");

    assert_eq!(entry.sql, "select id, name, note from t");
    assert_eq!(entry.elapsed_ms, 35);
    assert!(entry.truncated, "截断要如实带到结果区");
    assert_eq!(entry.affected_rows, Some(3));
    assert_eq!(entry.connection.as_deref(), Some("prod-mysql"));
    assert_eq!(entry.channel, ExecChannel::Accelerated);
    assert!(entry.has_more, "还有下一段要记得");
    assert!(entry.error.is_none());

    assert_eq!(entry.columns, vec!["id", "name", "note"]);
    // 驱动对第三列没报类型 → `None`（"没报"不是"类型叫空串"）
    assert_eq!(entry.column_type(0).map(|t| t.name.as_str()), Some("int8"));
    assert_eq!(entry.column_type(2), None);

    // NULL 落字面，空串仍是空串：两者必须区分得开
    assert_eq!(entry.grid_text_at(0, 2).as_deref(), Some("NULL"));
    assert_eq!(entry.grid_text_at(1, 2).as_deref(), Some(""));
    assert_eq!(entry.grid_text_at(0, 1).as_deref(), Some("甲"));
    // J 刀：行值不再在入口文本化——数值仍是 `Int`，NULL 是真 `CellValue::Null` + 位图
    assert!(matches!(entry.cell_value(0, 0), Some(CellValue::Int(1))));
    assert!(entry.is_null(0, 2));
    assert!(!entry.is_null(1, 2), "空串不是 NULL");
}

#[test]
fn an_error_envelope_becomes_a_failed_entry_that_keeps_where_it_ran() {
    let mut meta = meta();
    meta.affected_rows = None;
    meta.has_more = false;
    let envelope = Envelope::new("doc-2", "run-2", Some(7), Outcome::Error("boom".into()))
        .with_meta(meta);
    let entry = entry_of(envelope).expect("失败也要落条目（结果区要画错误卡）");

    assert_eq!(entry.error.as_deref(), Some("boom"));
    assert_eq!(entry.elapsed_ms, 7);
    assert_eq!(entry.connection.as_deref(), Some("prod-mysql"));
    assert_eq!(entry.channel, ExecChannel::Accelerated);
    assert!(entry.columns.is_empty(), "失败没有列");
    assert!(entry.row_count() == 0);
}

#[test]
fn stream_message_and_cancel_do_not_land_in_the_result_slot() {
    for outcome in [
        Outcome::Message("已复制 12 行".into()),
        Outcome::Cancelled,
    ] {
        let envelope = Envelope::new("doc-3", "run-3", None, outcome);
        assert!(entry_of(envelope).is_none(), "提示与取消不进结果槽");
    }
}

#[test]
fn placement_maps_three_ways_and_defaults_to_replace() {
    assert_eq!(
        placement_of(Placement::Replace),
        Some(ResultPlacement::Replace)
    );
    assert_eq!(
        placement_of(Placement::NewSet),
        Some(ResultPlacement::NewSet)
    );
    assert_eq!(
        placement_of(Placement::Append),
        Some(ResultPlacement::Append)
    );
    assert_eq!(
        placement_of(ExecMeta::default().placement),
        Some(ResultPlacement::Replace),
        "默认档就是替换"
    );
    assert_eq!(
        placement_of(Placement::NoSet),
        None,
        "写回语句的回执没有结果槽落位（不落槽是语义，不是缺省档）"
    );
    assert_eq!(
        placement_of(Placement::Count),
        None,
        "计数回执不落槽（`record` 在映射之前就截走了）"
    );
    assert_eq!(
        placement_of(Placement::Grouping),
        Some(ResultPlacement::Grouping),
        "分组回执映射到面板的分组档——真值，且 `ResultStore::push` 对 Grouping 不建槽"
    );
}
