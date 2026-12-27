// 责任: editor-model 的 L1 单测（文本几何：行索引、行列互转、行内容边界、块选区、选区规范化）。

use rds_editor_model::text::{LineCol, LineIndex, TextRange, columnar_ranges, normalize};

fn idx(text: &str) -> LineIndex {
    LineIndex::new(text)
}

#[test]
fn empty_text_has_one_line() {
    let index = idx("");
    assert_eq!(index.line_count(), 1);
    assert_eq!(index.line_start(0), Some(0));
    assert_eq!(index.line_start(1), None);
    let content = index.line_content("", 0).expect("第一行存在");
    assert!(content.is_empty());
}

#[test]
fn line_starts_count_lf_and_crlf() {
    let text = "a\nbb\r\nccc";
    let index = idx(text);
    assert_eq!(index.line_count(), 3);
    assert_eq!(index.line_start(0), Some(0));
    assert_eq!(index.line_start(1), Some(2));
    assert_eq!(index.line_start(2), Some(6));
}

#[test]
fn line_content_excludes_newline_and_cr() {
    let text = "a\nbb\r\nccc";
    let index = idx(text);
    // "a"
    assert_eq!(index.line_content(text, 0), Some(TextRange::new(0, 1)));
    // "bb"（不含 \r\n）
    assert_eq!(index.line_content(text, 1), Some(TextRange::new(2, 4)));
    // "ccc"（最后一行无换行）
    assert_eq!(index.line_content(text, 2), Some(TextRange::new(6, 9)));
    assert_eq!(index.line_content(text, 3), None);
}

#[test]
fn offset_to_line_col_counts_chars_not_bytes() {
    let text = "郑州\nabc";
    let index = idx(text);
    // "郑州" 各 3 字节，'\n' 在 6
    assert_eq!(index.offset_to_line_col(text, 0), LineCol::new(0, 0));
    assert_eq!(index.offset_to_line_col(text, 3), LineCol::new(0, 1));
    assert_eq!(
        index.offset_to_line_col(text, 6),
        LineCol::new(0, 2),
        "换行符处仍是第一行行尾"
    );
    assert_eq!(index.offset_to_line_col(text, 7), LineCol::new(1, 0));
    assert_eq!(index.offset_to_line_col(text, 8), LineCol::new(1, 1));
    // 越界偏移夹到文末（"abc" 三个字符 → 列 3）
    assert_eq!(index.offset_to_line_col(text, 999), LineCol::new(1, 3));
}

#[test]
fn line_col_to_offset_is_inverse_for_valid_positions() {
    let text = "郑州\nabc";
    let index = idx(text);
    for offset in [0usize, 3, 6, 7, 8, 9] {
        let lc = index.offset_to_line_col(text, offset);
        assert_eq!(
            index.line_col_to_offset(text, lc),
            Some(offset),
            "位置 {offset} 往返应一致"
        );
    }
}

#[test]
fn column_beyond_line_end_clamps() {
    let text = "ab\ncdef";
    let index = idx(text);
    // 第一行只有 2 个字符，列 9 夹到行尾
    assert_eq!(index.line_col_to_offset(text, LineCol::new(0, 9)), Some(2));
    assert_eq!(
        index.line_col_to_offset(text, LineCol::new(1, 4)),
        Some(7),
        "文本总长 7"
    );
    assert_eq!(
        index.line_col_to_offset(text, LineCol::new(2, 0)),
        None,
        "行号越界是 None"
    );
}

#[test]
fn columnar_block_produces_one_piece_per_line() {
    // 列 1..3 的矩形：短行被裁到行尾，起始列越大越少
    let text = "abcd\na\nabcde\n";
    let index = idx(text);
    let pieces = columnar_ranges(&index, text, LineCol::new(0, 1), LineCol::new(2, 3));
    assert_eq!(
        pieces,
        vec![
            TextRange::new(1, 3), // 第 0 行 "bc"
            // 第 1 行 "a" 长度 1，起始列 1 已到行尾 → 不产出
            TextRange::new(8, 10), // 第 2 行 "bc"（行起点 7）
        ]
    );
}

#[test]
fn columnar_block_is_block_order_independent() {
    let text = "abcd\nwxyz";
    let index = idx(text);
    // 反向拖（光标在上、锚点在下）结果必须与正向一致
    let forward = columnar_ranges(&index, text, LineCol::new(0, 1), LineCol::new(1, 3));
    let backward = columnar_ranges(&index, text, LineCol::new(1, 3), LineCol::new(0, 1));
    assert_eq!(forward, backward);
    assert_eq!(forward, vec![TextRange::new(1, 3), TextRange::new(6, 8)]);
}

#[test]
fn columnar_block_zero_width_or_out_of_range_is_empty() {
    let text = "abcd\nwxyz";
    let index = idx(text);
    assert!(
        columnar_ranges(&index, text, LineCol::new(0, 2), LineCol::new(1, 2)).is_empty(),
        "零宽块不产出区间"
    );
    assert!(
        columnar_ranges(&index, text, LineCol::new(0, 9), LineCol::new(1, 99)).is_empty(),
        "整块都在所有行之外时不产出"
    );
    assert!(
        columnar_ranges(&index, text, LineCol::new(9, 0), LineCol::new(99, 5)).is_empty(),
        "行号越界不产出（也不 panic）"
    );
}

#[test]
fn columnar_block_handles_cjk_and_crlf() {
    let text = "郑州\r\nab\r\n";
    let index = idx(text);
    // 取第 0 行的第 1 个字符（"州"），列范围 1..2
    let pieces = columnar_ranges(&index, text, LineCol::new(0, 1), LineCol::new(0, 2));
    assert_eq!(
        pieces,
        vec![TextRange::new(3, 6)],
        "汉字按字符计列，CRLF 不被吞掉"
    );
}

#[test]
fn normalize_drops_empty_sorts_and_merges() {
    let ranges = vec![
        TextRange::new(5, 5), // 空 → 丢
        TextRange::new(3, 6),
        TextRange::new(0, 2),
        TextRange::new(2, 4), // 与 [0,2) 相接 → 合并
        TextRange::new(5, 9), // 与 [0,4) 不相接；与 [3,6) 重叠 → 合并成 [3,9)
        TextRange::new(9, 9), // 空 → 丢
    ];
    assert_eq!(
        normalize(ranges),
        vec![TextRange::new(0, 9)],
        "[0,4) 与 [3,9) 重叠，并集是连续的 [0,9)，应合成一个区间"
    );
}

#[test]
fn normalize_of_block_selection_keeps_pieces_distinct() {
    let text = "abcd\nabcd";
    let index = idx(text);
    let pieces = columnar_ranges(&index, text, LineCol::new(0, 0), LineCol::new(1, 4));
    let normalized = normalize(pieces.clone());
    assert_eq!(normalized, pieces, "两行不相接，不应被合并");
    assert_eq!(normalized.len(), 2);
}

#[test]
fn range_is_order_normalized_on_construction() {
    let r = TextRange::new(9, 3);
    assert_eq!((r.start(), r.end()), (3, 9));
    assert_eq!(r.len(), 6);
    assert!(r.contains(3));
    assert!(!r.contains(9), "右端开区间");
    assert!(TextRange::new(4, 4).is_empty());
}

#[test]
fn display_is_one_based_for_people() {
    assert_eq!(LineCol::new(0, 0).to_string(), "1:1");
    assert_eq!(LineCol::new(4, 7).to_string(), "5:8");
    assert_eq!(TextRange::new(2, 5).to_string(), "[2..5)");
}
