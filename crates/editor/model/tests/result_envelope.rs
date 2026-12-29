// 责任: editor-model 的 L1 单测（结果形态与回执信封：单元格、行宽校验、摘要、序列化）。

use rds_editor_model::channel::ExecChannel;
use rds_editor_model::result::{
    BlobRef, CellValue, Column, Envelope, ExecMeta, Outcome, Placement, ResultKind, RichData,
    RichOutput, Stream, StreamChunk, TableData,
};

fn columns(names: &[(&str, &str)]) -> Vec<Column> {
    names
        .iter()
        .map(|(name, type_name)| Column::new(*name, *type_name))
        .collect()
}

fn table() -> TableData {
    TableData::new(
        columns(&[("id", "int8"), ("name", "text")]),
        vec![
            vec![CellValue::Int(1), CellValue::Text("甲".into())],
            vec![CellValue::Int(2), CellValue::Null],
        ],
        false,
    )
    .expect("行宽一致")
}

#[test]
fn kinds_carry_their_own_flags() {
    assert_eq!(ResultKind::Table.label(), "表格");
    assert!(!ResultKind::Cancelled.is_failure(), "取消不是失败");
    assert!(ResultKind::Error.is_failure());
    assert!(ResultKind::Stream.is_exportable());
    assert!(!ResultKind::Message.is_exportable(), "提示没有可导出的内容");
    assert!(!ResultKind::Error.is_exportable());
}

#[test]
fn cell_values_render_the_value_not_a_debug_dump() {
    assert_eq!(CellValue::Null.as_text(), "");
    assert_eq!(CellValue::Int(-7).as_text(), "-7");
    assert_eq!(
        CellValue::Float(1.0).as_text(),
        "1.0",
        "整值浮点不能退化成 1"
    );
    assert_eq!(CellValue::Float(1.25).as_text(), "1.25");
    assert_eq!(CellValue::Bool(true).as_text(), "true");
    assert_eq!(CellValue::Text("a b".into()).as_text(), "a b");
    assert_eq!(CellValue::Bytes(BlobRef::from_len(3)).as_text(), "(3 字节)");
}

#[test]
fn numeric_and_null_are_distinguishable_before_formatting() {
    assert!(CellValue::Int(1).is_numeric());
    assert!(CellValue::Float(0.5).is_numeric());
    assert!(
        !CellValue::Text("1".into()).is_numeric(),
        "文本里的数字不右对齐"
    );
    assert!(!CellValue::Null.is_numeric());
    assert!(CellValue::Null.is_null());
    assert!(!CellValue::Text(String::new()).is_null(), "空串不是 NULL");
}

#[test]
fn ragged_rows_are_refused_at_construction() {
    let error = TableData::new(
        columns(&[("a", "int"), ("b", "int")]),
        vec![
            vec![CellValue::Int(1), CellValue::Int(2)],
            vec![CellValue::Int(3)],
        ],
        false,
    )
    .expect_err("第二行少一格必须被拒");
    assert_eq!(error.row, 1);
    assert_eq!(error.expected, 2);
    assert_eq!(error.got, 1);
    assert_eq!(error.to_string(), "第 2 行有 1 个单元格，列定义却是 2 个");
}

#[test]
fn zero_columns_zero_rows_is_a_valid_empty_result() {
    let empty = TableData::new(Vec::new(), Vec::new(), false).expect("零列零行合法");
    assert!(empty.is_empty());
    assert_eq!(empty.row_count(), 0);
    assert_eq!(empty.column_count(), 0);
    assert_eq!(empty.cell(0, 0), None);
}

#[test]
fn cell_lookup_is_bounds_safe() {
    let table = table();
    assert_eq!(table.cell(0, 0), Some(&CellValue::Int(1)));
    assert_eq!(table.cell(1, 1), Some(&CellValue::Null));
    assert_eq!(table.cell(2, 0), None, "越界返回 None，不 panic");
    assert_eq!(table.cell(0, 2), None);
    assert_eq!(table.columns()[1].type_name(), "text");
}

#[test]
fn table_summary_says_truncated_out_loud() {
    let full = Outcome::Table(table());
    assert_eq!(full.summary(), "2 行 × 2 列");

    let cut = TableData::new(
        columns(&[("a", "int")]),
        vec![vec![CellValue::Int(1)]],
        true,
    )
    .unwrap();
    assert_eq!(Outcome::Table(cut).summary(), "1 行 × 1 列（已截断）");
}

#[test]
fn other_outcomes_summarize_without_inventing_numbers() {
    assert_eq!(Outcome::Stream(Vec::new()).summary(), "0 段输出");
    assert_eq!(
        Outcome::Stream(vec![StreamChunk::new(Stream::Stdout, "hi")]).summary(),
        "1 段输出"
    );
    assert_eq!(Outcome::Rich(Vec::new()).summary(), "0 条富输出");
    assert_eq!(
        Outcome::Message("已复制 12 行".into()).summary(),
        "已复制 12 行"
    );
    assert_eq!(Outcome::Error("boom".into()).summary(), "boom");
    assert_eq!(Outcome::Cancelled.summary(), "已取消");
}

#[test]
fn status_line_omits_the_elapsed_part_when_unknown() {
    let with_ms = Envelope::new("doc-1", "h-1", Some(45), Outcome::Cancelled);
    assert_eq!(with_ms.status_line(), "已取消 · 45 ms");
    assert!(!with_ms.is_failure(), "取消不弹错误");

    let without = Envelope::new("doc-1", "h-2", None, Outcome::Error("超时".into()));
    assert_eq!(without.status_line(), "超时", "缺耗时不写 0 ms");
    assert!(without.is_failure());
    assert_eq!(without.kind(), ResultKind::Error);
}

#[test]
fn envelope_keeps_document_and_handle_for_claiming() {
    let envelope = Envelope::new("note-a", "cell-3", None, Outcome::Table(table()));
    assert_eq!(envelope.document().as_str(), "note-a");
    assert_eq!(envelope.handle(), "cell-3", "笔记本连跑时要靠 handle 认领");
    assert_eq!(envelope.elapsed_ms(), None);
    assert_eq!(envelope.status_line(), "2 行 × 2 列");

    let outcome = envelope.into_outcome();
    assert_eq!(outcome.kind(), ResultKind::Table);
}

#[test]
fn the_persistable_piece_is_the_outcome_not_the_envelope() {
    // 信封是运行期中转对象（不序列化）；要落盘的只有结果本体（M7-7 结果会话恢复挂在这上面）
    let outcome = Outcome::Table(table());
    let json = serde_json::to_string(&outcome).expect("可序列化");
    assert!(
        json.contains("\"kind\":\"table\""),
        "形态是标签，不是下标：{json}"
    );
    let back: Outcome = serde_json::from_str(&json).expect("可反序列化");
    assert_eq!(back, outcome);

    let envelope = Envelope::new("doc-1", "h-1", Some(3), outcome);
    assert!(envelope.status_line().starts_with("2 行 × 2 列 · 3 ms"));
}

#[test]
fn envelope_meta_defaults_are_the_safe_side_and_survive_the_trip() {
    // 未给伴随信息：源库 / 替换 / 未绑定 / 不编影响行数 / 没有下一段
    let bare = Envelope::new("doc-1", "h-1", Some(3), Outcome::Cancelled);
    assert_eq!(bare.meta().sql, "");
    assert_eq!(bare.meta().connection, None);
    assert_eq!(bare.meta().channel, ExecChannel::Source);
    assert_eq!(bare.meta().placement, Placement::Replace);
    assert_eq!(bare.meta().affected_rows, None, "驱动没报就不能编 0");
    assert!(!bare.meta().has_more);

    // 带上之后逐字段读回（结果区 / 历史 / 状态栏都从这读）
    let meta = ExecMeta {
        sql: "update t set a = 1".to_string(),
        connection: Some("prod-mysql".to_string()),
        channel: ExecChannel::Accelerated,
        placement: Placement::Append,
        affected_rows: Some(3),
        has_more: true,
        audit: None,
        spill: None,
    };
    let with = Envelope::new("doc-1", "h-2", Some(35), Outcome::Message("ok".into()))
        .with_meta(meta.clone());
    assert_eq!(with.meta(), &meta);
    // 伴随信息不影响结果本体与状态行
    assert_eq!(with.status_line(), "ok · 35 ms");
    assert!(!with.is_failure());
}

#[test]
fn placement_is_replace_by_default_and_every_variant_is_distinct() {
    assert_eq!(
        Placement::default(),
        Placement::Replace,
        "第一次执行就是唯一一份"
    );
    assert_ne!(Placement::Replace, Placement::NewSet);
    assert_ne!(Placement::NewSet, Placement::Append);
}

#[test]
fn stream_chunks_keep_stderr_and_blank_lines_apart() {
    let out = StreamChunk::new(Stream::Stdout, "value");
    let err = StreamChunk::new(Stream::Stderr, "Traceback: ...");
    let blank = StreamChunk::new(Stream::Stdout, "   ");
    assert_eq!(out.stream(), Stream::Stdout);
    assert_eq!(err.stream().label(), "stderr");
    assert_eq!(out.text(), "value");
    assert!(!out.is_blank());
    assert!(blank.is_blank(), "只有空白的行也是空行");
    assert_eq!(Stream::Stdout.label(), "stdout");
}

#[test]
fn rich_output_is_image_only_for_image_mime() {
    let image = RichOutput::new("image/png", RichData::Bytes(vec![1, 2]));
    assert!(image.is_image());
    assert_eq!(image.mime(), "image/png");
    assert!(matches!(image.data(), RichData::Bytes(_)));

    let html = RichOutput::new("text/html", RichData::Text("<b>x</b>".into()));
    assert!(!html.is_image());

    let file = RichOutput::new("image/svg+xml", RichData::File("/tmp/a.svg".into()));
    assert!(file.is_image(), "svg 也是 image/*");
}
