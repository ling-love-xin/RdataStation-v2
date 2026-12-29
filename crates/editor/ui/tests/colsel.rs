// 责任: 列编辑入口的纯判据断言——单行拒收、空文本拒收、越界裁剪与端点排序。
//
// 断言口径: 不测内核的矩形换算（那属于 `gpui-base` 的 `display_row_column_to_offset`，
// 含软换行与折叠，重算一份就是漂）；只钉"交给内核之前必须成立的区间合法性"。
// 真到内核的框选路径（`select_columnar_block` → 每行一条选区）需要有窗口的 L3 组，
// 与 M4-12 一起做。

use rds_editor_ui::body::colsel::{BlockSelect, is_multi_line, normalize_offsets};

#[test]
fn single_line_text_is_rejected_for_column_editing() {
    assert!(!is_multi_line(""));
    assert!(!is_multi_line("SELECT 1;"));
    assert!(is_multi_line("a\nb"));
    assert!(is_multi_line("a\nb\n"));
    assert!(is_multi_line("\r\n"), "CRLF 也算跨行");
}

#[test]
fn offsets_are_clamped_into_the_text() {
    assert_eq!(
        normalize_offsets(0, 10, 6),
        Some((0, 6)),
        "右端越界夹到文本长度"
    );
    assert_eq!(normalize_offsets(10, 2, 6), Some((2, 6)), "两端越界且倒序");
    assert_eq!(
        normalize_offsets(0, 0, 6),
        Some((0, 0)),
        "零宽区间合法（只放光标）"
    );
    assert_eq!(normalize_offsets(6, 6, 6), Some((6, 6)), "端点在文末合法");
}

#[test]
fn offsets_are_ordered_when_given_backwards() {
    let (start, end) = normalize_offsets(9, 3, 20).expect("非空文本必有区间");
    assert_eq!((start, end), (3, 9), "倒序输入必须排好序");
}

#[test]
fn empty_text_has_nothing_to_select() {
    assert_eq!(normalize_offsets(0, 10, 0), None);
    assert_eq!(normalize_offsets(5, 5, 0), None);
}

#[test]
fn block_select_outcomes_are_distinguishable() {
    // 三种"没框成"的原因必须能分开：界面要分别给出不同提示
    let single = BlockSelect::SingleLine;
    let empty = BlockSelect::Empty;
    let applied = BlockSelect::Applied { start: 1, end: 7 };
    assert_ne!(single, empty);
    assert_ne!(single, applied);
    assert_ne!(empty, applied);
    assert_eq!(
        BlockSelect::Applied { start: 1, end: 7 },
        applied,
        "结果按端点比较"
    );
}
