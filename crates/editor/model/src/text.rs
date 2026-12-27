// 责任: 提供偏移 / 行列 / 区间 / 选区的规范化纯函数（含列选择的数据侧表示）。
//
// 边界（设计 §10.2）：
//   - **字节偏移是唯一的权威坐标**（Rust 与 GPUI 内核都按字节算）；行列只用于"给人看"
//     与按行操作（状态栏、块选区、导航），列按**字符**计（一个汉字算 1 列，与用户预期一致）。
//   - UTF-16 换算**不在这里**：那是 LSP 协议的要求，集中在 `services/lsp/positions.rs`。
//   - 这里不持有文本：所有函数都以 `&str` 为输入，避免出现"另一份文本真相"。

use std::fmt;

/// 行/列（0 基；`col` 按字符计，不是字节）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct LineCol {
    pub line: u32,
    pub col: u32,
}

impl LineCol {
    pub const fn new(line: u32, col: u32) -> Self {
        Self { line, col }
    }
}

impl fmt::Display for LineCol {
    /// 给人看的位置：1 基，与编辑器状态栏一致
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line + 1, self.col + 1)
    }
}

/// 字节区间 `[start, end)`，构造即规范化（`start <= end`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct TextRange {
    start: usize,
    end: usize,
}

impl TextRange {
    /// 自动交换两端，`start > end` 不再可能
    pub const fn new(a: usize, b: usize) -> Self {
        if a <= b {
            Self { start: a, end: b }
        } else {
            Self { start: b, end: a }
        }
    }

    pub const fn start(self) -> usize {
        self.start
    }

    pub const fn end(self) -> usize {
        self.end
    }

    pub const fn is_empty(self) -> bool {
        self.start == self.end
    }

    pub const fn len(self) -> usize {
        self.end - self.start
    }

    pub fn contains(self, offset: usize) -> bool {
        self.start <= offset && offset < self.end
    }
}

impl fmt::Display for TextRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}..{})", self.start, self.end)
    }
}

/// 行索引：每行的起始字节偏移
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    /// 扫描一遍换行符建索引。空文本也有一行（`[0]`），与编辑器"总有第一行"一致。
    pub fn new(text: &str) -> Self {
        let mut starts = Vec::with_capacity(text.len() / 32 + 1);
        starts.push(0);
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i + 1);
            }
        }
        Self { starts }
    }

    pub fn line_count(&self) -> usize {
        self.starts.len()
    }

    /// 第 `line` 行的起始字节偏移（行号越界返回 `None`）
    pub fn line_start(&self, line: u32) -> Option<usize> {
        self.starts.get(line as usize).copied()
    }

    /// 第 `line` 行的**内容**区间：不含 `\n`，也不含 CRLF 里的 `\r`
    pub fn line_content(&self, text: &str, line: u32) -> Option<TextRange> {
        let start = self.line_start(line)?;
        let end = match self.starts.get(line as usize + 1) {
            Some(next_start) => {
                // next_start 指向上一行 '\n' 之后；回退 '\n'，若是 CRLF 再回退 '\r'
                let mut e = next_start.saturating_sub(1).max(start);
                let bytes = text.as_bytes();
                if e > start && bytes.get(e - 1) == Some(&b'\r') {
                    e -= 1;
                }
                e
            }
            None => text.len(),
        };
        Some(TextRange::new(start, end))
    }

    /// 字节偏移 → 行/列（`col` 按字符计）
    pub fn offset_to_line_col(&self, text: &str, offset: usize) -> LineCol {
        let clamped = offset.min(text.len());
        let line = self.starts.partition_point(|&start| start <= clamped) - 1;
        let line_start = self.starts[line];
        let col = text[line_start..clamped].chars().count() as u32;
        LineCol::new(line as u32, col)
    }

    /// 字节偏移 → 行号（只做二分、不算列；折叠与装饰这类"按行处理"的场景用这个）
    ///
    /// 偏移超出文本长度时返回最后一行（`starts[0]` 恒为 `0`，二分结果至少为 1，不会下溢）。
    pub fn line_of(&self, offset: usize) -> u32 {
        self.starts
            .partition_point(|&start| start <= offset)
            .saturating_sub(1) as u32
    }

    /// 行/列 → 字节偏移；列超出该行长度时夹到行尾（"按列跳"不越界）
    pub fn line_col_to_offset(&self, text: &str, pos: LineCol) -> Option<usize> {
        let range = self.line_content(text, pos.line)?;
        let line_text = &text[range.start()..range.end()];
        Some(range.start() + byte_offset_for_col(line_text, pos.col))
    }
}

/// 行内第 `col` 个字符处的字节偏移（列超出 → 行长度）
fn byte_offset_for_col(line_text: &str, col: u32) -> usize {
    let mut byte = 0usize;
    for (i, ch) in line_text.chars().enumerate() {
        if i as u32 == col {
            return byte;
        }
        byte += ch.len_utf8();
    }
    byte
}

/// 块选区（列编辑）的数据侧：给定锚点与游标的行列，产出每行一个区间
///
/// 规则（对齐主流编辑器的矩形选择）：
///   - 行范围取 `[min(line), max(line)]`，列范围取 `[min(col), max(col))`；
///   - 每行只取**内容**，跨过行尾就截断（不把换行符吞进去）；
///   - 起始列已超出该行长度 → 该行没有区间（短行不产生残段）；
///   - 零宽（`min(col) == max(col)`）→ 返回空，调用方保留光标。
pub fn columnar_ranges(
    index: &LineIndex,
    text: &str,
    from: LineCol,
    to: LineCol,
) -> Vec<TextRange> {
    let top = from.line.min(to.line);
    let bottom = from.line.max(to.line);
    let col_start = from.col.min(to.col);
    let col_end = from.col.max(to.col);
    if col_start == col_end {
        return Vec::new();
    }

    let mut out = Vec::with_capacity((bottom - top + 1) as usize);
    for line in top..=bottom {
        let range = match index.line_content(text, line) {
            Some(r) => r,
            None => continue,
        };
        let line_text = &text[range.start()..range.end()];
        let start = byte_offset_for_col(line_text, col_start);
        if start >= line_text.len() {
            continue;
        }
        let end = byte_offset_for_col(line_text, col_end);
        let piece = TextRange::new(range.start() + start, range.start() + end);
        if !piece.is_empty() {
            out.push(piece);
        }
    }
    out
}

/// 选区规范化：丢掉空区间、排序、合并重叠与首尾相接的区间
///
/// 用途：多选区（多光标）与块选区都产出 `Vec<TextRange>`，传给内核前先规范化，
/// 否则"两个光标碰在一起"会变成两次重复插入。
pub fn normalize(mut ranges: Vec<TextRange>) -> Vec<TextRange> {
    ranges.retain(|r| !r.is_empty());
    ranges.sort_by_key(|r| (r.start(), r.end()));
    let mut out: Vec<TextRange> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match out.last_mut() {
            Some(prev) if r.start() <= prev.end() => {
                if r.end() > prev.end() {
                    *prev = TextRange::new(prev.start(), r.end());
                }
            }
            _ => out.push(r),
        }
    }
    out
}
