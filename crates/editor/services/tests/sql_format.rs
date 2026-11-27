// 责任: `sql/format` 的行为合同——方言口径（格式化容忍/转译拒绝）、选区吸附只作用于格式化、
// 光标按语句映射、语句数不丢、目标菜单排除源方言、设置值到引擎选项的夹取与回退。

use std::ops::Range;

use rds_editor_services::sql::format::{
    clamp_range, expand_to_statements, formatting_dialect, label_of, map_offset,
    options_from_settings, plan, targets_for, transpile, transpile_source_dialect,
    PREVIEW_SAMPLE_SQL, TARGETS,
};
use rds_sql::{split_statements, FormatOptions, IndentChar, KeywordCase, NewLineKind, SqlDialect};
use settings::model::SqlFormat;

fn all_dialects() -> [SqlDialect; 10] {
    [
        SqlDialect::Ansi,
        SqlDialect::Mysql,
        SqlDialect::Postgres,
        SqlDialect::Sqlite,
        SqlDialect::Duckdb,
        SqlDialect::MsSQL,
        SqlDialect::Oracle,
        SqlDialect::Snowflake,
        SqlDialect::BigQuery,
        SqlDialect::Redshift,
    ]
}

#[test]
fn formatting_tolerates_unknown_drivers_but_transpile_refuses() {
    assert_eq!(formatting_dialect("mysql_native"), SqlDialect::Mysql);
    assert_eq!(formatting_dialect("clickhouse"), SqlDialect::Ansi, "排版猜错只是难看");
    assert_eq!(formatting_dialect(""), SqlDialect::Ansi);

    assert_eq!(transpile_source_dialect("postgres_native"), Some(SqlDialect::Postgres));
    assert_eq!(transpile_source_dialect("standard-sql"), Some(SqlDialect::Ansi));
    assert_eq!(transpile_source_dialect("clickhouse"), None, "转译猜错是把意思改掉");
    assert_eq!(transpile_source_dialect(""), None, "未绑定连接 = 不知道源方言");
}

#[test]
fn whole_file_format_keeps_every_statement() {
    let text = "select 1;\nselect a,b from t where x=1;\nselect 3;\n";
    let before = split_statements(text).len();

    let formatted = plan(
        text,
        Range { start: 0, end: 0 },
        SqlDialect::Ansi,
        FormatOptions::default(),
    );

    assert_eq!(split_statements(&formatted.text).len(), before, "逐条改写不许丢语句");
    assert!(formatted.formatted > 0, "应至少排好一条");
    assert!(formatted.changes(text), "示例文本应被重排");
    assert!(formatted.selection.is_none(), "整篇格式化不设选区");
}

#[test]
fn selection_is_expanded_to_the_whole_statement_and_stays_selected() {
    let text = "select 1;\nselect a,b from t where x=1;\nselect 3;\n";
    let needle = text.find("from t").expect("示例里应有这一句");
    let raw = Range {
        start: needle,
        end: needle + "from t".len(),
    };
    let expanded = expand_to_statements(text, raw.clone());
    assert!(expanded.start < raw.start, "选区要向左吸附到语句起点");
    assert!(expanded.end > raw.end, "选区要向右吸附到语句终点");

    let formatted = plan(
        text,
        raw,
        SqlDialect::Ansi,
        FormatOptions::default(),
    );

    let selection = formatted.selection.clone().expect("选区格式化要保持选中");
    assert_eq!(
        &formatted.text[..selection.start],
        &text[..expanded.start],
        "吸附范围之外的前缀逐字不动"
    );
    assert_eq!(
        &formatted.text[selection.end..],
        &text[expanded.end..],
        "吸附范围之外的后缀逐字不动"
    );
}

#[test]
fn a_selection_in_the_gap_between_statements_is_not_expanded() {
    // 语句前的注释被切分器算作该语句的一部分，所以"夹缝"只能取**末条语句之后**的注释。
    let text = "select 1;\n\nselect 2;\n\n-- 末尾说明\n";
    let gap = text.find("-- 末尾说明").expect("应有注释");
    let range = Range {
        start: gap,
        end: gap + "-- 末尾说明".len(),
    };
    assert_eq!(
        expand_to_statements(text, range.clone()),
        range,
        "末条语句之后的纯注释不替用户扩大"
    );
}

#[test]
fn cursor_maps_into_the_same_statement() {
    let text = "select 1;\nselect a,b from t where x=1;\n";
    let second = split_statements(text)[1].start;
    let cursor = second + 20;

    let formatted = plan(
        text,
        Range {
            start: cursor,
            end: cursor,
        },
        SqlDialect::Ansi,
        FormatOptions::default(),
    );

    let spans = split_statements(&formatted.text);
    let span = spans.get(1).expect("整篇格式化后仍应有第二条语句");
    assert!(
        formatted.cursor >= span.start && formatted.cursor <= span.end,
        "光标应留在第二条语句里，得到 {} 不在 {}..{}",
        formatted.cursor,
        span.start,
        span.end
    );
    assert!(
        map_offset(text, &formatted.text, text.len() + 100) <= formatted.text.len(),
        "越界偏移钳到新文本长度内（不 panic）"
    );
}

#[test]
fn clamp_range_never_panics_on_out_of_bounds() {
    let text = "abc";
    assert_eq!(clamp_range(text, Range { start: 99, end: 100 }), 3..3);
    assert_eq!(clamp_range(text, Range { start: 2, end: 99 }), 2..3);
    assert_eq!(clamp_range(text, Range { start: 2, end: 1 }), 2..2, "逆序选区归一为空选区");
}

#[test]
fn transpile_selection_leaves_outside_bytes_untouched() {
    let text = "select 1;\nselect DATE_FORMAT(now(), '%Y') from t;\nselect 3;\n";
    let start = text.find("select DATE_FORMAT").expect("应有第二条语句");
    let end = text.find(";\nselect 3").expect("应有第三条语句");
    let plan_text_length_before = text.len();

    let converted = transpile(
        text,
        Range { start, end },
        SqlDialect::Mysql,
        SqlDialect::Postgres,
    );

    assert_eq!(&converted.text[..start], &text[..start], "选区之前逐字不动");
    let selection = converted.selection.clone().expect("转译选区保持选中");
    assert_eq!(
        &converted.text[selection.end..],
        &text[end..],
        "选区之后逐字不动"
    );
    assert_eq!(
        converted.text.len(),
        plan_text_length_before - (end - start) + selection.len(),
        "只有选区那一段被替换"
    );
    assert!(
        !converted.notes.is_empty(),
        "`%Y` 会被改写，必须提前告诉用户；实际 notes={:?}",
        converted.notes
    );
    assert!(
        converted.notes.iter().any(|note| note.contains("时间格式")),
        "notes 里应说明时间格式被改写：{:?}",
        converted.notes
    );
}

#[test]
fn every_dialect_is_offered_once_and_never_for_itself() {
    let mut seen = std::collections::BTreeSet::new();
    for dialect in all_dialects() {
        assert!(seen.insert(format!("{dialect:?}")), "目标表里有重复项");
    }
    assert_eq!(TARGETS.len(), 10, "十个方言都要能作为目标");

    for source in all_dialects() {
        let targets = targets_for(source);
        assert_eq!(targets.len(), 9, "排除源方言自己");
        assert!(
            !targets.contains(&source),
            "{source:?} 不该出现在自己的目标菜单里"
        );
    }
}

#[test]
fn labels_come_from_one_mapping() {
    assert_eq!(label_of(SqlDialect::Ansi), "标准 SQL");
    assert_eq!(label_of(SqlDialect::Postgres), "PostgreSQL");
    assert_eq!(label_of(SqlDialect::Duckdb), "DuckDB");
    assert_eq!(label_of(SqlDialect::MsSQL), "SQL Server");
    assert!(!PREVIEW_SAMPLE_SQL.is_empty(), "预览示例不能为空");
}

#[test]
fn settings_values_are_clamped_and_broken_ones_fall_back() {
    let mut prefs = SqlFormat::default();
    prefs.indent_width = 1;
    prefs.line_width = 500;
    prefs.keyword_case = "随便写的".to_string();
    prefs.ignore_node_comment_text = "   ".to_string();
    prefs.blank_lines_between = 9;

    let options = options_from_settings(&prefs);

    assert_eq!(options.indent_width, 2, "缩进宽度夹到合法下界");
    assert_eq!(options.line_width, 200, "行宽夹到合法上界");
    assert!(
        matches!(options.keyword_case, KeywordCase::Preserve),
        "未知大小写档回退 Preserve"
    );
    assert!(
        !options.ignore_node_comment_text.trim().is_empty(),
        "空忽略标记会匹配一切注释，必须回退默认"
    );
    assert_eq!(options.blank_lines_between, 2, "空行数夹到 0..=2");
}

#[test]
fn settings_values_map_to_the_right_engine_knobs() {
    let mut prefs = SqlFormat::default();
    prefs.keyword_case = "upper".to_string();
    prefs.indent_char = "tab".to_string();
    prefs.clause_style = "fill".to_string();
    prefs.comma_style = "leading".to_string();
    prefs.new_line_kind = "crlf".to_string();
    prefs.normalize_operators = true;

    let options = options_from_settings(&prefs);

    assert!(matches!(options.keyword_case, KeywordCase::Uppercase));
    assert!(options.normalize_operators, "补空格开关原样透传");
    assert!(matches!(options.indent_char, IndentChar::Tab));
    assert!(matches!(options.new_line_kind, NewLineKind::Crlf));
}
