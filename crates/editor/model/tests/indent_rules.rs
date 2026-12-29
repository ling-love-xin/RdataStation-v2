// 责任: editor-model 的 L1 单测（缩进规则：检测 / 转换 / 裁剪行尾空白）。

use rds_editor_model::indent::{IndentRules, trim_trailing_whitespace};

#[test]
fn detect_tab_indent() {
    assert_eq!(IndentRules::detect("a\n\tselect 1\n"), IndentRules::tabs());
    assert_eq!(IndentRules::detect("\t\tfoo\n"), IndentRules::tabs());
}

#[test]
fn detect_space_indent_uses_first_indented_line_width() {
    assert_eq!(
        IndentRules::detect("no indent\n    select\n"),
        IndentRules::new(4, false)
    );
    assert_eq!(
        IndentRules::detect("  x\n        y\n"),
        IndentRules::new(2, false)
    );
}

#[test]
fn detect_defaults_to_spaces_two_when_there_is_no_indent() {
    assert_eq!(IndentRules::detect("select 1;\n"), IndentRules::spaces_2());
    assert_eq!(IndentRules::detect(""), IndentRules::spaces_2());
    assert_eq!(IndentRules::detect("\n\n"), IndentRules::spaces_2());
}

#[test]
fn tab_size_zero_is_normalized_to_one() {
    // 0 会让整除/取余退化（转换时除零 panic 的根源），构造时就夹到 1
    assert_eq!(IndentRules::new(0, false).tab_size(), 1);
    assert_eq!(IndentRules::new(0, true).convert("\tX\n"), "\tX\n");
}

#[test]
fn convert_tabs_to_spaces_expands_each_tab_to_tab_width() {
    let out = IndentRules::new(4, false).convert("\tselect 1;\n\t\tfrom t;\n");
    assert_eq!(out, "    select 1;\n        from t;\n");
}

#[test]
fn convert_spaces_to_tabs_uses_div_and_remainder() {
    assert_eq!(IndentRules::new(2, true).convert("     x\n"), "\t\t x\n");
    assert_eq!(IndentRules::new(2, true).convert("    y\n"), "\t\ty\n");
}

#[test]
fn convert_preserves_body_and_newlines() {
    assert_eq!(
        IndentRules::new(4, true).convert("select 1;\n"),
        "select 1;\n"
    );
    // 最后一行没有换行也原样保留
    assert_eq!(IndentRules::new(4, false).convert("  z"), "  z");
    // CRLF 的 \r 属于行尾，不参与缩进
    assert_eq!(IndentRules::new(2, false).convert("\tA\r\n"), "  A\r\n");
}

#[test]
fn unit_reports_what_one_level_looks_like() {
    assert_eq!(IndentRules::new(4, false).unit(), "    ");
    assert_eq!(IndentRules::new(3, true).unit(), "\t");
}

#[test]
fn trim_removes_trailing_spaces_and_tabs_keeps_newlines() {
    assert_eq!(trim_trailing_whitespace("a  \t\nb\t\nc\n"), "a\nb\nc\n");
    assert_eq!(trim_trailing_whitespace("x   "), "x");
    // 行内空格保留（只裁行尾）
    assert_eq!(trim_trailing_whitespace("a  b  \n"), "a  b\n");
    // CRLF 保留 \r
    assert_eq!(trim_trailing_whitespace("a  \r\n"), "a\r\n");
    // 本来就干净的行不动
    assert_eq!(trim_trailing_whitespace("a\n\nb"), "a\n\nb");
}
