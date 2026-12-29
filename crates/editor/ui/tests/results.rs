// 责任: results 两层的 L1 断言——`QueryData` → `TableData` 翻译（NULL / 数字往返 / 行宽容错 /
// 状态说明）与差异视图（块表头、行号分侧、增删统计、行数上限）。

use editor_model::diff::DiffInput;
use editor_model::result::CellValue;

use rds_editor_ui::results::adapter::{self, AdapterError, QueryData};
use rds_editor_ui::results::diff::{self, Stats};

fn query(columns: &[&str], rows: Vec<Vec<&str>>) -> QueryData {
    QueryData {
        columns: columns.iter().map(|name| name.to_string()).collect(),
        rows: rows
            .into_iter()
            .map(|row| row.into_iter().map(|cell| cell.to_string()).collect())
            .collect(),
        ..QueryData::default()
    }
}

#[test]
fn adapt_maps_columns_types_and_cells() {
    let mut data = query(&["id", "name", "ratio"], vec![vec!["1", "NULL", "2.5"]]);
    data.column_types = vec!["bigint".into(), "text".into(), String::new()];
    data.elapsed_ms = 12;
    data.truncated = true;
    data.has_more = true;
    data.affected_rows = Some(3);
    data.notice = Some(" 已去掉 LIMIT ".into());

    let adapted = adapter::adapt(&data).expect("shape 一致");
    assert!(adapted.types_known);
    let table = &adapted.data;
    assert_eq!(table.column_count(), 3);
    assert_eq!(table.columns()[0].type_name(), "bigint");
    assert_eq!(table.columns()[2].type_name(), "", "缺类型按空");
    assert_eq!(table.rows()[0][0], CellValue::Int(1));
    assert_eq!(table.rows()[0][1], CellValue::Null, "NULL 字面量不是空串");
    assert_eq!(table.rows()[0][2], CellValue::Float(2.5));
    assert!(table.truncated());
    assert_eq!(
        adapted.note().as_deref(),
        Some("12 ms · 影响 3 行 · 结果已截断 · 还有下一段 · 已去掉 LIMIT")
    );
}

#[test]
fn value_of_keeps_text_when_number_does_not_round_trip() {
    assert_eq!(adapter::value_of("007"), CellValue::Text("007".into()));
    assert_eq!(adapter::value_of("1.50"), CellValue::Text("1.50".into()));
    assert_eq!(adapter::value_of("+1"), CellValue::Text("+1".into()));
    assert_eq!(adapter::value_of("-12"), CellValue::Int(-12));
    assert_eq!(adapter::value_of(""), CellValue::Text(String::new()));
    assert_eq!(adapter::value_of("null"), CellValue::Text("null".into()));
}

#[test]
fn adapt_reports_shape_mismatch_and_missing_columns() {
    let bad = query(&["a", "b"], vec![vec!["1"]]);
    let err = adapter::adapt(&bad).expect_err("行宽不符要报错");
    assert!(matches!(err, AdapterError::Shape(_)));
    assert_eq!(err.message(), "第 1 行有 1 列，表头是 2 列");

    let no_columns = QueryData {
        rows: vec![vec!["1".into()]],
        ..QueryData::default()
    };
    let err = adapter::adapt(&no_columns).expect_err("有行无列要报错");
    assert_eq!(err, AdapterError::NoColumns { rows: 1 });
    assert_eq!(err.message(), "有 1 行数据但没有列定义");

    let empty = adapter::adapt(&QueryData::default()).expect("空结果合法");
    assert_eq!(empty.data.row_count(), 0);
    assert_eq!(empty.note(), None, "没什么可说就不说");
}

#[test]
fn adapt_without_types_is_untyped_band() {
    let data = query(&["a"], vec![vec!["x"]]);
    let adapted = adapter::adapt(&data).expect("合法");
    assert!(!adapted.types_known);
    assert_eq!(adapted.data.columns()[0].type_name(), "");
}

#[test]
fn diff_stats_and_identical_note() {
    let input = DiffInput::new("a.sql", "草稿", "已保存", "select 1\n", "select 2\n");
    let view = diff::view(&input, 3, 0);
    assert!(!view.identical);
    assert!(view.empty_note().is_none());
    assert_eq!(
        view.stats,
        Stats {
            added: 1,
            removed: 1
        }
    );
    assert_eq!(view.stats.label(), "+1 / -1");
    assert_eq!(view.hunks.len(), 1);

    let same = DiffInput::new("a.sql", "草稿", "已保存", "select 1\n", "select 1");
    let view = diff::view(&same, 3, 0);
    assert!(view.identical, "仅末尾换行不同不算差异");
    assert_eq!(view.stats, Stats::default());
    assert_eq!(view.stats.label(), "无差异");
    assert!(view.empty_note().unwrap().contains("没有差异"));
    assert!(view.hunks.is_empty());
}

#[test]
fn diff_rows_split_line_numbers_by_side() {
    let input = DiffInput::new("t", "L", "R", "a\nb\nc\n", "a\nc\n");
    let view = diff::view(&input, 3, 0);
    let hunk = &view.hunks[0];
    assert_eq!(hunk.header, "@@ -1,3 +1,2 @@", "表头按块内两侧行数计");
    let removed = hunk
        .rows
        .iter()
        .find(|row| row.marker == '-')
        .expect("有删除行");
    assert_eq!(removed.left_no, "2");
    assert_eq!(removed.right_no, "", "删除行没有右号");
    assert!(removed.text_line().contains("- b"));
    let kept = &hunk.rows[0];
    assert_eq!(kept.marker, ' ');
    assert_eq!(kept.left_no, "1");
    assert_eq!(kept.right_no, "1");
}

#[test]
fn diff_hunks_split_on_far_changes() {
    let left: String = (1..=30).map(|i| format!("line{i}\n")).collect();
    let mut right = left.clone();
    right = right.replace("line2\n", "line2 changed\n");
    right = right.replace("line28\n", "line28 changed\n");
    let input = DiffInput::new("t", "L", "R", left, right);
    let view = diff::view(&input, 1, 0);
    assert_eq!(view.hunks.len(), 2, "两处远隔的改动各成一块");
    assert_eq!(
        view.stats,
        Stats {
            added: 2,
            removed: 2
        }
    );
}

#[test]
fn diff_caps_displayed_lines_and_marks_truncation() {
    let left: String = (1..=200).map(|i| format!("line{i}\n")).collect();
    let mut right = String::new();
    for i in 1..=200 {
        right.push_str(&format!("changed{i}\n"));
    }
    let input = DiffInput::new("t", "L", "R", left, right);
    let full = diff::view(&input, 0, 0);
    assert!(!full.truncated, "200 行在 600 上限内");
    let capped = diff::view(&input, 0, 20);
    assert!(capped.truncated);
    assert!(capped.total_rows() <= 20);
    assert!(capped.total_rows() < full.total_rows());
}

#[test]
fn diff_reports_no_change_with_zero_stats() {
    assert_eq!(diff::stats_of(&[]), Stats::default());
}
