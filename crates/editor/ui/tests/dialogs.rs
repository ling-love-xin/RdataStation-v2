// 责任: 四类对话框内容模型的 L1 断言——函数手册过滤/排序/选中、书签说明校验与改动判定、
// 书签管理器列表筛选与说明截断、导出格式与路径校验。对话框本体与保存框归 M5，本套不建窗口。

use rds_editor_ui::dialogs::{
    bookmark_manager::{self, Row},
    bookmark_note::{self, MAX_CHARS, Note, Problem},
    export_result::{self, Export, Format, Invalid},
    function_manual::{self, Entry},
};

fn entries() -> Vec<Entry> {
    vec![
        Entry::new("count", "count(x)", "行数", "count("),
        Entry::new("round", "round(x, d)", "四舍五入", "round("),
        Entry::new("row_number", "row_number()", "行号", "row_number("),
        Entry::new("coalesce", "coalesce(a, b)", "取首个非空", "coalesce("),
    ]
}

#[test]
fn manual_filters_by_prefix_before_substring() {
    let manual = function_manual::build(&entries(), "ro");
    assert_eq!(
        manual
            .items()
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        vec!["round", "row_number"],
        "前缀命中在前，同档按名字升序"
    );
    assert_eq!(manual.current().map(|e| e.name.as_str()), Some("round"));
}

#[test]
fn manual_matches_substring_and_ignores_case() {
    let manual = function_manual::build(&entries(), "OAL");
    assert_eq!(
        manual
            .items()
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        vec!["coalesce"]
    );
    assert!(function_manual::build(&entries(), "zzz").is_empty());
}

#[test]
fn manual_empty_query_lists_everything_sorted() {
    let manual = function_manual::build(&entries(), "  ");
    assert_eq!(
        manual
            .items()
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        vec!["coalesce", "count", "round", "row_number"]
    );
    assert!(!manual.truncated());
}

#[test]
fn manual_selection_wraps_and_clamps() {
    let mut manual = function_manual::build(&entries(), "o");
    let len = manual.items().len();
    assert!(len >= 2);
    manual.step(-1);
    assert_eq!(manual.selected(), len - 1, "上一行从首行绕到末行");
    manual.step(1);
    assert_eq!(manual.selected(), 0);
    manual.select(999);
    assert_eq!(manual.selected(), len - 1, "选中越界夹到末行");
    assert_eq!(
        manual.confirm(),
        Some(manual.items()[len - 1].insert_text.as_str())
    );
}

#[test]
fn manual_caps_results() {
    let many: Vec<Entry> = (0..(function_manual::MAX_RESULTS + 5))
        .map(|i| Entry::new(format!("f{i:03}"), "f()", "", "f("))
        .collect();
    let manual = function_manual::build(&many, "");
    assert_eq!(manual.items().len(), function_manual::MAX_RESULTS);
    assert!(manual.truncated());
}

#[test]
fn note_tracks_changes_and_hides_noops() {
    let mut note = Note::new(12, "");
    assert_eq!(note.title(), "书签说明 · 第 12 行");
    assert!(!note.is_changed(), "初始草稿与已有一致时不算改动");
    assert_eq!(note.apply(), None, "无改动不写盘");
    note.set_draft("  为什么收起  ");
    assert!(note.is_changed());
    assert_eq!(
        note.apply().as_deref(),
        Some("  为什么收起"),
        "只去尾空白，不动前导"
    );
}

#[test]
fn note_rejects_long_text_without_silent_truncation() {
    let text = "字".repeat(MAX_CHARS + 1);
    let mut note = Note::new(3, "");
    note.set_draft(text.clone());
    assert_eq!(note.problem(), Some(Problem::TooLong));
    assert!(!note.can_save());
    assert_eq!(note.apply(), None, "超长时不返回值，也不截断");
    let mut ok = Note::new(3, "");
    ok.set_draft("字".repeat(MAX_CHARS));
    assert!(ok.can_save());
    assert_eq!(bookmark_note::MAX_CHARS, 120);
}

#[test]
fn manager_filters_by_line_and_label_without_case() {
    let rows = vec![
        Row {
            line: 3,
            label: Some("为什么收起 Subquery".into()),
        },
        Row {
            line: 12,
            label: None,
        },
        Row {
            line: 130,
            label: Some("待确认".into()),
        },
    ];
    assert_eq!(
        bookmark_manager::filtered(&rows, ""),
        rows,
        "空查询原样返回"
    );
    assert_eq!(
        bookmark_manager::filtered(&rows, "   "),
        rows,
        "全空白等同空查询"
    );
    // 行号包含：13 命中 130，不命中 3 / 12
    assert_eq!(
        bookmark_manager::filtered(&rows, "13")
            .iter()
            .map(|row| row.line)
            .collect::<Vec<_>>(),
        vec![130]
    );
    // 说明包含且不分大小写
    assert_eq!(
        bookmark_manager::filtered(&rows, "SUBQUERY")
            .iter()
            .map(|row| row.line)
            .collect::<Vec<_>>(),
        vec![3]
    );
    assert!(bookmark_manager::filtered(&rows, "zzz").is_empty());
}

#[test]
fn manager_truncates_long_labels_by_chars() {
    assert_eq!(bookmark_manager::truncate_label("短说明", 8), "短说明");
    let long = "字".repeat(bookmark_manager::MAX_LABEL_CHARS + 4);
    let shown = bookmark_manager::truncate_label(&long, bookmark_manager::MAX_LABEL_CHARS);
    assert_eq!(
        shown.chars().count(),
        bookmark_manager::MAX_LABEL_CHARS + 1,
        "截断后补一个省略号"
    );
    assert!(shown.ends_with('…'));
    // 按字符而非字节：中文 4 字上限截 4 字，不是截出 1 个多字节残片
    assert_eq!(
        bookmark_manager::truncate_label("一二三四五", 4),
        "一二三四…"
    );
}

#[test]
fn export_requires_result_and_path() {
    let mut export = Export::new(false);
    export.set_path("a.csv");
    assert_eq!(export.validate(), Err(Invalid::NoResult));

    let mut export = Export::new(true);
    assert_eq!(export.validate(), Err(Invalid::EmptyPath));
    export.set_path("   ");
    assert_eq!(export.validate(), Err(Invalid::EmptyPath));
    assert_eq!(export.format(), Format::Csv, "默认格式是 CSV");
}

#[test]
fn export_appends_missing_extension_and_rejects_mismatch() {
    let mut export = Export::new(true);
    export.set_path("out");
    assert_eq!(export.validate().as_deref(), Ok("out.csv"));
    export.set_path("out.CSV");
    assert_eq!(
        export.validate().as_deref(),
        Ok("out.CSV"),
        "扩展名大小写不敏感"
    );
    export.set_path("out.json");
    assert_eq!(
        export.validate(),
        Err(Invalid::ExtensionMismatch { expected: "csv" })
    );
    export.set_format(Format::Parquet);
    export.set_path("out.parquet");
    assert_eq!(export.validate().as_deref(), Ok("out.parquet"));
}

#[test]
fn export_confirm_returns_path_and_format() {
    let mut export = Export::new(true);
    export.set_format(Format::Xlsx);
    export.set_path(" 结果.xlsx ");
    assert_eq!(
        export.confirm(),
        Ok(("结果.xlsx".to_string(), Format::Xlsx))
    );
    assert!(export_result::Format::ALL.contains(&Format::Xlsx));
}

#[test]
fn export_default_name_swaps_extension() {
    assert_eq!(
        export_result::default_file_name("query.sql", Format::Csv),
        "query.csv"
    );
    assert_eq!(
        export_result::default_file_name("  ", Format::Parquet),
        "result.parquet"
    );
}
