// 责任: editor-model 的 L1 单测（行注释开关：加/去注释、空行、缩进、CRLF、语言无语法）。

use std::ops::Range;

use rds_editor_model::edit::{toggle_line_comment, CommentEdit};
use rds_editor_model::lang::CommentSyntax;

fn at(text: &str, selection: Range<usize>) -> CommentEdit {
    toggle_line_comment(CommentSyntax::SQL, text, selection)
        .expect("SQL 有行注释语法，必须给出结果")
}

fn all(text: &str) -> Range<usize> {
    0..text.len()
}

#[test]
fn comments_every_selected_line_and_keeps_indent() {
    let text = "select 1\n  where x = 2";
    let edit = at(text, all(text));
    assert_eq!(edit.text, "-- select 1\n  -- where x = 2");
    assert!(edit.commented);
    assert_eq!(edit.selection, 0..edit.text.len(), "整块落回选区");
}

#[test]
fn second_press_removes_the_prefix_and_the_single_space() {
    let text = "-- select 1\n  -- where x = 2";
    let edit = at(text, all(text));
    assert_eq!(edit.text, "select 1\n  where x = 2");
    assert!(!edit.commented);
}

#[test]
fn a_double_dash_inside_the_text_is_not_a_prefix() {
    let text = "-- select a - -1 as v";
    let edit = at(text, all(text));
    assert_eq!(edit.text, "select a - -1 as v");
}

#[test]
fn mixed_block_gets_commented_wholesale() {
    let text = "-- select 1\nselect 2";
    let edit = at(text, all(text));
    assert_eq!(edit.text, "-- -- select 1\n-- select 2");
    assert!(edit.commented);
}

#[test]
fn blank_lines_are_left_alone() {
    let text = "select 1\n\nselect 2";
    let edit = at(text, all(text));
    assert_eq!(edit.text, "-- select 1\n\n-- select 2");
}

#[test]
fn only_the_lines_touched_by_the_selection_change() {
    let text = "select 1\nselect 2\nselect 3";
    let caret = 12;
    let edit = at(text, caret..caret);
    assert_eq!(edit.text, "select 1\n-- select 2\nselect 3");
}

#[test]
fn selection_ending_at_line_start_does_not_take_the_next_line() {
    let text = "select 1\nselect 2";
    let edit = at(text, 0..9);
    assert_eq!(edit.text, "-- select 1\nselect 2");
}

#[test]
fn last_line_without_a_trailing_newline_is_handled() {
    let text = "select 1\nselect 2";
    let caret = text.len();
    let edit = at(text, caret..caret);
    assert_eq!(edit.text, "select 1\n-- select 2");
}

#[test]
fn empty_document_and_blank_only_document_are_no_ops() {
    let edit = at("", 0..0);
    assert_eq!(edit.text, "");
    assert!(!edit.commented, "没有内容可注释，不算处于注释态");

    let text = "\n\n";
    let edit = at(text, all(text));
    assert_eq!(edit.text, text);
    assert!(!edit.commented);
}

#[test]
fn utf8_selection_is_clamped_to_char_boundaries() {
    let text = "-- 中文注释\nselect 1";
    let edit = at(text, 0..text.len());
    assert_eq!(edit.text, "-- -- 中文注释\n-- select 1");
    assert!(edit.commented);
    assert!(edit.text.is_char_boundary(edit.selection.end));

    // 选区起点落在"中"字中间（'中' 占 3 字节）→ 向前收敛，不 panic、不切坏字符
    let edit = at(text, 2..5);
    assert_eq!(edit.text, "中文注释\nselect 1");
    assert!(!edit.commented);
}

#[test]
fn crlf_lines_keep_their_carriage_return_out_of_the_prefix() {
    let text = "select 1\r\nselect 2\r\n";
    let edit = at(text, all(text));
    assert_eq!(edit.text, "-- select 1\r\n-- select 2\r\n");
}

#[test]
fn block_replaces_exactly_the_recorded_range() {
    // 不变量：`text` == 把 `replaced` 换成 `block` 的结果（视图层就是按这个顺序写回内核）
    let cases: [(&str, Range<usize>); 4] = [
        ("select 1\nselect 2", 0..15),
        ("-- select 1\nselect 2\n", 0..21),
        ("a\n\nb", 0..1),
        ("-- a\n-- b", 0..8),
    ];
    for (text, selection) in cases {
        let edit = at(text, selection);
        let mut expected = text.to_string();
        expected.replace_range(edit.replaced.clone(), &edit.block);
        assert_eq!(edit.text, expected, "块与全文不一致：{text:?}");
        assert_eq!(
            edit.selection,
            edit.replaced.start..edit.replaced.start + edit.block.len()
        );
    }
}

#[test]
fn hash_languages_use_their_own_prefix() {
    let edit = toggle_line_comment(CommentSyntax::HASH, "x = 1", 0..5).expect("Python 有 # 前缀");
    assert_eq!(edit.text, "# x = 1");
    // SQL 前缀不认 `#`，所以对同一段文本是"加注释"而不是"去注释"
    let sql_on_hash = at("# x = 1", 0..6);
    assert_eq!(sql_on_hash.text, "-- # x = 1");
}

#[test]
fn languages_without_line_comments_have_no_edit() {
    assert!(toggle_line_comment(CommentSyntax::HTML, "text", 0..4).is_none());
    assert!(toggle_line_comment(CommentSyntax::NONE, "text", 0..4).is_none());
}
