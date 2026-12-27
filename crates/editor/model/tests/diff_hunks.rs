// 责任: editor-model 的 L1 单测（行级差异与分块）。

use rds_editor_model::diff::{DiffInput, DiffLineKind, diff_lines, hunks};

fn kinds(lines: &[rds_editor_model::diff::DiffLine]) -> Vec<DiffLineKind> {
    lines.iter().map(|line| line.kind).collect()
}

#[test]
fn identical_texts_have_no_change_lines() {
    let input = DiffInput::new("v1 vs v2", "v1", "v2", "a\nb\n", "a\nb");
    assert!(input.is_identical(), "末尾换行差异不算不同");
    assert!(hunks(&input.lines(), 2).is_empty(), "无差异不开窗");
}

#[test]
fn a_one_line_change_becomes_removed_then_added() {
    let lines = diff_lines("a\nb\nc", "a\nB\nc");
    assert_eq!(
        kinds(&lines),
        vec![
            DiffLineKind::Unchanged,
            DiffLineKind::Removed,
            DiffLineKind::Added,
            DiffLineKind::Unchanged
        ]
    );
    let removed = &lines[1];
    assert_eq!(removed.line_number_left, Some(2));
    assert_eq!(removed.line_number_right, None);
    assert_eq!(removed.content, "b");
    let added = &lines[2];
    assert_eq!(added.line_number_left, None);
    assert_eq!(added.line_number_right, Some(2));
    assert_eq!(added.content, "B");
}

#[test]
fn pure_insertion_keeps_left_numbers_absent() {
    let lines = diff_lines("a\nc", "a\nb\nc");
    assert_eq!(
        kinds(&lines),
        vec![
            DiffLineKind::Unchanged,
            DiffLineKind::Added,
            DiffLineKind::Unchanged
        ]
    );
    assert_eq!(lines[1].line_number_right, Some(2));
    assert_eq!(lines[1].line_number_left, None);
    assert_eq!(lines[2].line_number_left, Some(2), "左号不因插入而错位");
}

#[test]
fn pure_deletion_keeps_right_numbers_absent() {
    let lines = diff_lines("a\nb\nc", "a\nc");
    assert_eq!(
        kinds(&lines),
        vec![
            DiffLineKind::Unchanged,
            DiffLineKind::Removed,
            DiffLineKind::Unchanged
        ]
    );
    assert_eq!(lines[1].line_number_left, Some(2));
    assert_eq!(lines[1].line_number_right, None);
    assert_eq!(lines[2].line_number_right, Some(2));
}

#[test]
fn crlf_and_lf_texts_are_not_reported_as_different_lines() {
    let lines = diff_lines("a\r\nb\r\n", "a\nb\n");
    assert!(
        lines.iter().all(|line| !line.is_change()),
        "换行符不该制造差异"
    );
    assert_eq!(lines[0].content, "a", "行内容不带 \\r");
}

#[test]
fn empty_side_is_all_added_or_all_removed() {
    let added = diff_lines("", "x\ny");
    assert_eq!(
        kinds(&added),
        vec![DiffLineKind::Added, DiffLineKind::Added]
    );
    assert_eq!(added[0].line_number_right, Some(1));

    let removed = diff_lines("x\ny", "");
    assert_eq!(
        kinds(&removed),
        vec![DiffLineKind::Removed, DiffLineKind::Removed]
    );
    assert_eq!(removed[1].line_number_left, Some(2));

    assert!(diff_lines("", "").is_empty(), "两边都空 = 没有行");
}

#[test]
fn hunks_keep_context_and_start_at_real_line_numbers() {
    let left: String = (1..=40).map(|n| format!("line{n}\n")).collect();
    let right = left.replace("line20\n", "LINE20\n");
    let lines = diff_lines(&left, &right);

    let chunks = hunks(&lines, 2);
    assert_eq!(chunks.len(), 1, "只有一处改动就该只有一块");
    let hunk = &chunks[0];
    assert_eq!(
        hunk.lines.len(),
        6,
        "改动 2 行（removed+added）+ 前后各 2 行上下文"
    );
    assert_eq!(hunk.left_start, 18, "块首是第 18 行（1 基）");
    assert_eq!(hunk.right_start, 18);
    assert!(hunk.lines[2].is_change());
    assert!(hunk.lines[3].is_change());
    assert!(!hunk.lines[0].is_change() && !hunk.lines[5].is_change());
}

#[test]
fn distant_changes_split_into_separate_hunks() {
    let left: String = (1..=30).map(|n| format!("line{n}\n")).collect();
    let mut right = left.clone();
    right = right
        .replace("line5\n", "LINE5\n")
        .replace("line28\n", "LINE28\n");
    let lines = diff_lines(&left, &right);

    let chunks = hunks(&lines, 1);
    assert_eq!(chunks.len(), 2, "相距很远的改动不能挤成一块");
    assert!(chunks[0].left_start < chunks[1].left_start);
}

#[test]
fn identical_input_reports_nothing_to_compare() {
    let input = DiffInput::new("同名", "旧版 v2", "新版 v3", "select 1", "select 1");
    assert_eq!(input.title(), "同名");
    assert_eq!(input.left_label(), "旧版 v2");
    assert_eq!(input.right_label(), "新版 v3");
    assert!(input.is_identical());
    assert!(hunks(&input.lines(), 3).is_empty());
}
