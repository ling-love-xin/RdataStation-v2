// 责任: editor-model 的 L1 单测（文档规格两轴 + 三份预设的数据合同）。

use rds_editor_model::ids::LangId;
use rds_editor_model::spec::preset::{self, ANALYSIS, GENERAL, SQL};
use rds_editor_model::spec::{DocSpec, Shape};

#[test]
fn single_keeps_shape_and_lang() {
    let s = DocSpec::single(LangId::new("python"));
    assert_eq!(s.shape(), Shape::Single);
    assert_eq!(s.lang().as_str(), "python");
    assert!(!s.is_cells());
}

#[test]
fn cells_marks_unit_shape() {
    let s = DocSpec::cells(LangId::new("markdown"));
    assert_eq!(s.shape(), Shape::Cells);
    assert!(s.is_cells());
    assert_eq!(s.lang().as_str(), "markdown");
}

#[test]
fn with_lang_keeps_shape() {
    let s = DocSpec::cells(LangId::new("markdown")).with_lang(LangId::new("python"));
    assert!(s.is_cells(), "换语言不应改变形态");
    assert_eq!(s.lang().as_str(), "python");

    let s = DocSpec::single(LangId::new("plain")).with_lang(LangId::new("sql"));
    assert_eq!(s.shape(), Shape::Single);
    assert_eq!(s.lang().as_str(), "sql");
}

#[test]
fn three_presets_have_distinct_specs() {
    assert_eq!(GENERAL.spec, DocSpec::single(LangId::new("plain")));
    assert_eq!(SQL.spec, DocSpec::single(LangId::new("sql")));
    assert_eq!(ANALYSIS.spec, DocSpec::cells(LangId::new("markdown")));
    // 分析是唯一的单元形态 —— 这是三预设唯一的结构性差异
    assert!(!GENERAL.spec.is_cells());
    assert!(!SQL.spec.is_cells());
    assert!(ANALYSIS.spec.is_cells());
}

#[test]
fn persistence_keys_are_legacy_stable() {
    // 通用模式的键是历史值 "text"：改了老会话就读不回来
    assert_eq!(GENERAL.key, "text");
    assert_eq!(SQL.key, "sql");
    assert_eq!(ANALYSIS.key, "analysis");
}

#[test]
fn by_key_round_trips_and_rejects_unknown() {
    for p in preset::ALL {
        let found = preset::by_key(p.key).expect("自己表里的键必须查得到");
        assert_eq!(found, p);
    }
    // 不静默充当 SQL：拼错的键必须返回 None，让调用方决定回退
    assert!(preset::by_key("sqll").is_none());
    assert!(preset::by_key("").is_none());
}

#[test]
fn menu_order_is_general_sql_analysis() {
    let keys: Vec<&str> = preset::ALL.iter().map(|p| p.key).collect();
    assert_eq!(keys, vec!["text", "sql", "analysis"]);
}

#[test]
fn untitled_names_match_shape() {
    assert!(GENERAL.default_file_name.ends_with(".txt"));
    assert!(SQL.default_file_name.ends_with(".sql"));
    assert!(ANALYSIS.default_file_name.ends_with(".rdsnote"));
}

#[test]
fn labels_are_distinct() {
    assert_eq!(GENERAL.label, "通用");
    assert_eq!(SQL.label, "SQL");
    assert_eq!(ANALYSIS.label, "分析");
    assert_eq!(ANALYSIS.short_label, "NOTE");
    assert_eq!(Shape::Single.label(), "单篇");
    assert_eq!(Shape::Cells.label(), "单元");
}
