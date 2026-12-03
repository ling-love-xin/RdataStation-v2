// 责任: 不可见字符的**纯判据**——哪些字节区间属于「需要标出来」的隐藏字符
// （零宽 / 特殊空格 / 双向控制 / C0·C1 控制字符）。给视图层喂装饰用，本层不碰渲染、不碰主题。
//
// 边界: 只回答"哪些区间要标"，不回答"怎么标"（填充色 / 图标 / 开关都是 UI 的事），
// 也不改文本——标注不参与编辑、不进撤销栈。
//
// 口径来源: 旧栈 `crates/editor/src/hidden.rs`（`f0ace9b9` 2c 补记落地的同一份判据，
// VSCode `unicodeHighlight` 的收敛版）。`\t` `\n` `\r` **不**算隐藏字符：它们有正常语义，
// 由内核「显示空白字符」那条通道（`•` / `→`）负责可视化，两条通道互不重叠。

use std::ops::Range;

/// 隐藏字符的字节区间（不重叠、按出现顺序、都在字符边界上）
pub fn hidden_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut byte = 0usize;
    for ch in text.chars() {
        let start = byte;
        byte += ch.len_utf8();
        if is_hidden(ch) {
            ranges.push(start..byte);
        }
    }
    ranges
}

/// 单个字符是否属于「不可见 / 需标注」集合
pub fn is_hidden(ch: char) -> bool {
    let cp = ch as u32;
    matches!(cp,
        // C0 控制字符（排除 \t(09) \n(0A) \r(0D)：有正常换行/缩进语义）
        0x0000..=0x0008
        | 0x000B..=0x000C
        | 0x000E..=0x001F
        // DEL + C1 控制字符
        | 0x007F..=0x009F
        // NBSP / 古爱尔兰空格 / 各种 Unicode 空格
        | 0x00A0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000
        // 零宽 + 连字控制（ZWSP / ZWNJ / ZWJ / 词连接符）
        | 0x200B..=0x200D | 0x2060
        // 双向控制（RTL 混淆：这堆字符能把 SQL 读成另一个意思）
        | 0x202A..=0x202E | 0x2066..=0x2069
        // BOM / 文内 ZWSP
        | 0xFEFF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 探针：某字符在文本里的字节区间（找不到直接 panic，因为用例的文本是自己拼的）
    ///
    /// 不用 `unwrap()` / `expect()`：门禁 ⑤ 对生产文件扫全文件（含 `#[cfg(test)]`），
    /// 测试辅助也不许留这两个方法。
    fn range(text: &str, needle: char) -> Range<usize> {
        match text.find(needle) {
            Some(offset) => {
                let start = text[..offset].len();
                start..start + needle.len_utf8()
            }
            None => panic!("探针字符不在用例文本里"),
        }
    }

    #[test]
    fn zero_width_chars_are_hidden() {
        for ch in ['\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}', '\u{FEFF}'] {
            let text = format!("select {ch} 1");
            let ranges = hidden_ranges(&text);
            assert_eq!(ranges, vec![range(&text, ch)], "{ch:?} 应在列表里");
        }
    }

    #[test]
    fn special_spaces_are_hidden() {
        for ch in ['\u{00A0}', '\u{1680}', '\u{2000}', '\u{200A}', '\u{202F}', '\u{205F}', '\u{3000}'] {
            let text = format!("a{ch}b");
            let ranges = hidden_ranges(&text);
            assert_eq!(ranges, vec![range(&text, ch)], "{ch:?} 应在列表里");
        }
    }

    #[test]
    fn control_chars_are_hidden_but_not_tab_newline_cr() {
        for cp in [0x0001u32, 0x000B, 0x001F, 0x007F, 0x0085, 0x009F] {
            let Some(ch) = char::from_u32(cp) else {
                panic!("U+{cp:04X} 不是合法码点");
            };
            let text = format!("a{ch}b");
            let ranges = hidden_ranges(&text);
            assert_eq!(ranges.len(), 1, "U+{cp:04X} 应被标出");
        }
        // 正常的 \t \n \r 不标：它们走内核「显示空白字符」，两条通道互不重叠
        for ch in ['\t', '\n', '\r'] {
            let text = format!("a{ch}b");
            assert!(hidden_ranges(&text).is_empty(), "{ch:?} 有正常语义，不应标");
        }
    }

    #[test]
    fn plain_ascii_and_cjk_have_no_hidden_chars() {
        assert!(hidden_ranges("select * from 用户表 where id = 1;").is_empty());
        assert!(hidden_ranges("").is_empty());
    }

    #[test]
    fn ranges_are_in_byte_offsets_and_cover_each_hit_once() {
        let text = "a\u{200B}b\u{3000}c\u{200B}d";
        let ranges = hidden_ranges(text);
        assert_eq!(ranges.len(), 3);
        let mut prev_end = 0;
        for r in &ranges {
            assert!(r.start >= prev_end, "区间不重叠");
            assert!(text.is_char_boundary(r.start) && text.is_char_boundary(r.end), "区间在字符边界");
            prev_end = r.end;
        }
        assert_eq!(ranges[0], 1..4); // a + ZWSP(3字节)
        assert_eq!(ranges[1], 5..8); // b + 全角空格(3字节)
        assert_eq!(ranges[2], 9..12); // c + ZWSP(3字节)
    }

    #[test]
    fn hidden_inside_multibyte_text_keeps_absolute_offsets() {
        let text = "中文\u{200B}x";
        let ranges = hidden_ranges(&text);
        assert_eq!(ranges, vec![6..9]); // "中文" 占 6 字节
    }
}
