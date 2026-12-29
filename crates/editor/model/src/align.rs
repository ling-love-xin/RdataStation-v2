// 责任: 「按分隔符对齐」的纯计算——选中多行、按用户指定的分隔符（`=` / `AS` / `,` 或任意
// 字符串）把分隔符右侧的值推到同一列：每行取第一个分隔符，左侧补齐空格到「最长左侧 + 1」。
//
// 边界:
//   - 只算不写回：`AlignEdit` 的 `replaced` / `block` 交给内核 `replace`（保留撤销栈），
//     与 `edit::CommentEdit` 同一口径；
//   - 不判只读、不判语言：对齐是纯排版，任何档案（SQL / Python / 纯文本）都能用；
//   - 不带分隔符的行原样保留，也不参与基准列的计算——把跳过行也补齐会让"没这列的行"
//     被凭空塞进一堆空格；
//   - 行首（去掉左侧空白后）就是分隔符的行不参与：它没有左侧内容可对齐。

use std::ops::Range;

use unicode_width::UnicodeWidthChar;

use crate::edit::block_range;

/// 对齐被拒的原因（`Err` 是"没改"，不是"改了一半"）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignProblem {
    /// 分隔符是空串（面板里把输入框清空后点「对齐」就是这一条）
    EmptySeparator,
    /// 参与对齐的行少于两行：没有可对齐的对象（单行对齐是空操作，报错比悄悄不动诚实）
    FewerThanTwoLines,
}

impl AlignProblem {
    /// 给用户看的一句话（面板的 error 行直接用；不在这里拼控件文案）
    pub fn message(self) -> &'static str {
        match self {
            Self::EmptySeparator => "分隔符不能为空",
            Self::FewerThanTwoLines => "选中的行里至少要有两行含这个分隔符",
        }
    }
}

/// `align_lines` 的结果（形状与 `edit::CommentEdit` 一致，调用方走同一条三步落内核）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlignEdit {
    /// 全文（调用方同步服务层 / 测试断言）
    pub text: String,
    /// 原文中被替换的块（按字节，= 选区覆盖的整行）
    pub replaced: Range<usize>,
    /// 替换后的块文本
    pub block: String,
    /// 替换后的块在全文中的范围（落回选区：**整块**，连续对齐同一批行稳定）
    pub selection: Range<usize>,
    /// 实际参与对齐的行数（不含被跳过的行；UI 用它做"对齐了 N 行"的回报）
    pub aligned: usize,
}

/// 选中行按分隔符对齐
///
/// 规则（用户裁决 2026-12-03：A 的变体「把值推到同一列，分隔符可指定」）:
/// - 块 = 选区覆盖的整行（几何在 `edit::block_range`，与注释开关同一份口径）；
/// - 每行取**第一个**分隔符；行首即分隔符的行跳过；参与行须 ≥ 2，否则 [`AlignProblem`]；
/// - 目标列 = 参与行左侧**显示宽度**的最大值 + 1 个空格（宽度按 CJK 占 2 格算，
///   制表符按 `tab_width` 算——Tab 混排时列才是齐的）；
/// - 幂等：对齐过的块再对齐一次，结果不变（目标列已是最大 + 1）。
///
/// 分隔符匹配:
/// - 纯字母数字下划线的分隔符按**整词**匹配、ASCII 大小写不敏感——`AS` 不会命中
///   `CAST`，`as` 与 `AS` 视为同一个关键字（重建时保留原文大小写）；
/// - 其余分隔符（`=` / `,` / `->` 之类）按**字面首次出现**匹配。
pub fn align_lines(
    text: &str,
    selection: Range<usize>,
    separator: &str,
    tab_width: usize,
) -> Result<AlignEdit, AlignProblem> {
    if separator.is_empty() {
        return Err(AlignProblem::EmptySeparator);
    }
    let replaced = block_range(text, selection);
    let source = &text[replaced.clone()];

    // 先量一遍：每行的分隔符位置 + 左侧显示宽度（`None` = 这一行不参与）
    let lines: Vec<&str> = source.split('\n').collect();
    let mut rows: Vec<Option<(usize, usize)>> = Vec::with_capacity(lines.len());
    for line in &lines {
        match split_at_separator(line, separator) {
            // 左侧为空（行首就是分隔符，如续行的 `, b`）不参与：没有左列可对齐
            Some((index, left)) if !left.is_empty() => {
                rows.push(Some((index, display_width(left, tab_width))))
            }
            _ => rows.push(None),
        }
    }

    let aligned = rows.iter().filter(|row| row.is_some()).count();
    if aligned < 2 {
        return Err(AlignProblem::FewerThanTwoLines);
    }
    let target = rows
        .iter()
        .flatten()
        .map(|(_, width)| *width)
        .max()
        .unwrap_or(0)
        + 1;

    let mut block = String::with_capacity(source.len() + aligned * target.min(16));
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            block.push('\n');
        }
        let Some((at, left_width)) = rows[index] else {
            block.push_str(line);
            continue;
        };
        let left = line[..at].trim_end_matches([' ', '\t']);
        block.push_str(left);
        // 至少 1 个空格：目标列是「最长 + 1」，`saturating_sub` 只在宽度算错时兜底
        for _ in 0..target.saturating_sub(left_width) {
            block.push(' ');
        }
        block.push_str(&line[at..]);
    }

    let mut result = String::with_capacity(text.len() + block.len());
    result.push_str(&text[..replaced.start]);
    result.push_str(&block);
    result.push_str(&text[replaced.end..]);
    let selection = {
        let start = replaced.start;
        start..start + block.len()
    };

    Ok(AlignEdit {
        text: result,
        replaced,
        block,
        selection,
        aligned,
    })
}

/// 找一个分隔符：返回（分隔符在行内的字节位置，参与对齐的左侧文本）
///
/// 左侧文本已去掉行尾空白——空格与制表符都算："`a   = 1` 的列是 `a` 的宽度 + 1"，
/// 不是"`a   ` 的宽度 + 1"（否则右侧值会被旧空白顶得更远，且不幂等）。
fn split_at_separator<'a>(line: &'a str, separator: &str) -> Option<(usize, &'a str)> {
    let index = find_separator(line, separator)?;
    let left = line[..index].trim_end_matches([' ', '\t']);
    Some((index, left))
}

/// 分隔符在行内的字节位置（整词 / 字面两套口径，见 [`align_lines`]）
fn find_separator(line: &str, separator: &str) -> Option<usize> {
    if is_word(separator) {
        find_word(line, separator)
    } else {
        line.find(separator)
    }
}

/// 分隔符是不是"标识符形"（纯 ASCII 字母数字下划线）——只有这种才按整词匹配
///
/// 为什么不做成开关：`AS` / `ON` / `WHERE` 这些关键字天然是词，`=` / `,` 天然不是；
/// 分类由分隔符本身决定，比多一个用户看不懂的选项更贴近"选中多行按分隔符对齐"的意图。
fn is_word(separator: &str) -> bool {
    !separator.is_empty()
        && separator
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 整词、ASCII 大小写不敏感地找第一个分隔符（`AS` 不命中 `CAST`，命中 ` as `）
fn find_word(line: &str, word: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut from = 0;
    while from < line.len() {
        let found = find_ascii_ci(&line[from..], word)?;
        let start = from + found;
        let end = start + word.len();
        let before_ok = start == 0 || !is_word_byte(bytes[start - 1]);
        let after_ok = end >= bytes.len() || !is_word_byte(bytes[end]);
        if before_ok && after_ok {
            return Some(start);
        }
        // 挪过这一个命中点再找（行里有非 ASCII 字符，只能按字符边界挪）
        from = start + line[start..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

/// ASCII 大小写不敏感的子串查找（只在字符边界上比；`word` 由 [`is_word`] 保证是 ASCII）
fn find_ascii_ci(line: &str, word: &str) -> Option<usize> {
    let raw = line.as_bytes();
    let needle = word.as_bytes();
    if needle.is_empty() || needle.len() > raw.len() {
        return None;
    }
    (0..=raw.len() - needle.len()).find(|start| {
        line.is_char_boundary(*start)
            && raw[*start..*start + needle.len()].eq_ignore_ascii_case(needle)
    })
}

/// ASCII 标识符字节（与 `is_word` 同一个字符集）
fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// 一段文本的显示宽度（CJK / 全角 2 格、组合符 0 格、制表符按 `tab_width`）
fn display_width(text: &str, tab_width: usize) -> usize {
    text.chars()
        .map(|ch| {
            if ch == '\t' {
                tab_width
            } else {
                UnicodeWidthChar::width(ch).unwrap_or(0)
            }
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 整篇都选中（最常见的调用形态：用户全选后对齐）
    fn whole(text: &str, separator: &str) -> Result<AlignEdit, AlignProblem> {
        align_lines(text, 0..text.len(), separator, 4)
    }

    #[test]
    fn equals_pushes_values_to_one_column() {
        let text = "let a = 1;\nlet bbbb = 2;\nlet cc = 3;";
        let edit = whole(text, "=").unwrap();
        assert_eq!(edit.block, "let a    = 1;\nlet bbbb = 2;\nlet cc   = 3;");
        assert_eq!(edit.aligned, 3);
        assert_eq!(edit.text, edit.block);
        assert_eq!(edit.replaced, 0..text.len());
        assert_eq!(edit.selection, 0..edit.block.len());
    }

    #[test]
    fn alignment_is_idempotent() {
        let text = "let a = 1;\nlet bbbb = 2;";
        let once = whole(text, "=").unwrap();
        let twice = whole(&once.block, "=").unwrap();
        assert_eq!(once.block, twice.block);
    }

    #[test]
    fn cjk_counts_two_columns() {
        // 「名字」4 格 vs 「id」2 格 → 目标列 5（中文注释与 ASCII 混排也要齐）
        let text = "名字 = 张三\nid = 1";
        let edit = whole(text, "=").unwrap();
        assert_eq!(edit.block, "名字 = 张三\nid   = 1");
    }

    #[test]
    fn tab_width_comes_from_the_caller() {
        // 制表符不是 1 格：同一份文本按 4 / 8 格算出来的列不同（口径由视图把 tab stop 传进来）
        let text = "\tab = 1\nab = 2";
        let four = align_lines(text, 0..text.len(), "=", 4).unwrap();
        let eight = align_lines(text, 0..text.len(), "=", 8).unwrap();
        assert_eq!(four.block, "\tab = 1\nab     = 2");
        assert_eq!(eight.block, "\tab = 1\nab         = 2");
    }

    #[test]
    fn word_separator_matches_whole_words_only() {
        // `CAST` 里的 as 不算；`AS` 与 `as` 同等，重建时保留原文写法
        let text = "SELECT CAST(x AS int) AS a\nSELECT y as b";
        let edit = whole(text, "AS").unwrap();
        assert_eq!(edit.block, "SELECT CAST(x AS int) AS a\nSELECT y      as b");
        assert_eq!(edit.aligned, 2);
    }

    #[test]
    fn lines_without_separator_stay_untouched() {
        let text = "a = 1\n-- 注释行\nbbbb = 2";
        let edit = whole(text, "=").unwrap();
        assert_eq!(edit.block, "a    = 1\n-- 注释行\nbbbb = 2");
    }

    #[test]
    fn fewer_than_two_rows_is_rejected() {
        assert_eq!(whole("a = 1", "="), Err(AlignProblem::FewerThanTwoLines));
        // 只有一行含分隔符时同样拒绝（另一行没有这一列）
        assert_eq!(
            whole("a = 1\n-- 注", "="),
            Err(AlignProblem::FewerThanTwoLines)
        );
    }

    #[test]
    fn empty_separator_is_rejected() {
        assert_eq!(whole("a = 1\nb = 2", ""), Err(AlignProblem::EmptySeparator));
    }

    #[test]
    fn selection_ending_at_line_start_does_not_swallow_next_line() {
        // 选区到第三行行首（拖到行尾的常见结果）：第三行不算进块，也不被改写
        let text = "a = 1\nbbbb = 2\nzzz";
        let selection = 0.."a = 1\nbbbb = 2\n".len();
        let edit = align_lines(text, selection, "=", 4).unwrap();
        assert_eq!(edit.block, "a    = 1\nbbbb = 2");
        assert_eq!(edit.text, "a    = 1\nbbbb = 2\nzzz");
    }

    #[test]
    fn crlf_line_endings_are_kept() {
        // CRLF 的 `\r` 留在行尾：它属于上一行的内容，不参与左侧宽度，也不能被吃掉
        let text = "a = 1\r\nbbbb = 2\r";
        let edit = whole(text, "=").unwrap();
        assert_eq!(edit.block, "a    = 1\r\nbbbb = 2\r");
    }

    #[test]
    fn row_starting_with_separator_is_skipped() {
        // 续行 `, 2`：行首就是分隔符，没有左列可对齐，原样保留也不参与基准列
        let text = "a, 1\n, 2\ncc, 3";
        let edit = whole(text, ",").unwrap();
        assert_eq!(edit.aligned, 2);
        assert_eq!(edit.block, "a  , 1\n, 2\ncc , 3");
    }
}
