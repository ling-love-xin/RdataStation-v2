// 责任: UTF-16 ↔ 字节偏移换算的边界用例（汉字 / emoji / CRLF / 越界 / 代理对中间）。

use editor_model::contract::lsp::LspPosition;
use editor_model::text::LineIndex;
use rds_editor_services::lsp::positions::{
    line_utf16_len, offset_to_position, position_to_offset, positions_to_range, range_to_positions,
};

#[test]
fn ascii_round_trips_both_ways() {
    let text = "select 1\nfrom t";
    let index = LineIndex::new(text);
    // 第 1 行 "from t" 的第 5 个单元 = "t"（0 基：f=0,r=1,o=2,m=3,空格=4,t=5）
    let position = LspPosition::new(1, 5);
    let offset = position_to_offset(&index, text, position).expect("合法位置");
    assert_eq!(&text[offset..offset + 1], "t");
    assert_eq!(offset_to_position(&index, text, offset), position);
}

#[test]
fn chinese_is_one_utf16_unit_but_three_bytes() {
    let text = "选择表";
    let index = LineIndex::new(text);
    // 汉字是 BMP 字符：1 个 UTF-16 单元、3 个字节
    let offset = position_to_offset(&index, text, LspPosition::new(0, 2)).expect("合法位置");
    assert_eq!(offset, 6, "两个汉字 = 6 字节");
    assert_eq!(offset_to_position(&index, text, 6), LspPosition::new(0, 2));
    assert_eq!(
        line_utf16_len(&index, text, 0),
        Some(3),
        "三个汉字 = 3 个单元"
    );
}

#[test]
fn emoji_is_two_units_one_char() {
    let text = "a🙂b";
    let index = LineIndex::new(text);
    // 🙂 占 UTF-16 的 1..3，之后 b 在 3
    let offset = position_to_offset(&index, text, LspPosition::new(0, 3)).expect("b 的位置");
    assert_eq!(&text[offset..], "b");
    assert_eq!(
        offset_to_position(&index, text, offset),
        LspPosition::new(0, 3)
    );

    // 落在代理对中间（2）没有对应字符边界：返回 None，不猜半字
    assert_eq!(
        position_to_offset(&index, text, LspPosition::new(0, 2)),
        None
    );
}

#[test]
fn crlf_line_end_excludes_the_carriage_return() {
    let text = "ab\r\ncd";
    let index = LineIndex::new(text);
    let end_of_first = line_utf16_len(&index, text, 0).expect("第一行在");
    assert_eq!(end_of_first, 2, "行内容不含 \\r\\n");
    let offset = position_to_offset(&index, text, LspPosition::new(0, 2)).expect("行尾");
    assert_eq!(offset, 2, "行尾在 \\r 之前，编辑范围不会吃掉换行");
    assert_eq!(offset_to_position(&index, text, 2), LspPosition::new(0, 2));
    // 行尾之后的位置也夹到行尾
    assert_eq!(
        position_to_offset(&index, text, LspPosition::new(0, 99)),
        Some(2)
    );
}

#[test]
fn line_out_of_range_is_none_not_last_line() {
    let text = "a\nb";
    let index = LineIndex::new(text);
    assert_eq!(
        position_to_offset(&index, text, LspPosition::new(5, 0)),
        None
    );
    assert_eq!(line_utf16_len(&index, text, 5), None);
}

#[test]
fn offset_beyond_text_is_clamped() {
    let text = "a\nb";
    let index = LineIndex::new(text);
    assert_eq!(offset_to_position(&index, text, 99), LspPosition::new(1, 1));
}

#[test]
fn empty_text_has_one_empty_line() {
    let index = LineIndex::new("");
    assert_eq!(line_utf16_len(&index, "", 0), Some(0));
    assert_eq!(position_to_offset(&index, "", LspPosition::START), Some(0));
    assert_eq!(offset_to_position(&index, "", 0), LspPosition::START);
}

#[test]
fn range_conversion_orders_and_clamps() {
    let text = "abc\ndef";
    let index = LineIndex::new(text);
    // 逆序端点（end 在前）也要收拢成有序区间
    let range = positions_to_range(&index, text, LspPosition::new(1, 1), LspPosition::new(0, 1))
        .expect("合法端点");
    assert_eq!(range, (1, 5));

    let (start, end) = range_to_positions(&index, text, 1, 6);
    assert_eq!(start, LspPosition::new(0, 1));
    assert_eq!(end, LspPosition::new(1, 2));
}

#[test]
fn selection_spanning_lines_maps_each_endpoint() {
    let text = "第一行\n第二行\n第三行";
    let index = LineIndex::new(text);
    let (start, end) = range_to_positions(&index, text, 0, text.len());
    assert_eq!(start, LspPosition::new(0, 0));
    assert_eq!(
        end,
        LspPosition::new(2, 3),
        "末行 3 个汉字 = 3 个 UTF-16 单元"
    );
}
