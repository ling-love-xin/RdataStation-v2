// 责任: LSP 位置与编辑器字节偏移的唯一换算点（UTF-16 code unit ↔ UTF-8 字节）。
//
// 为什么要单独一个文件（设计 §10.3）：LSP 的 `Position.character` 是 **UTF-16 code unit**，
// 而编辑器内部一切偏移都是 **UTF-8 字节**。这个换算在旧代码里散在 8 处（每处各写一遍
// 汉字 / emoji 的边界处理），只要有 1 处算错，hover 就指向隔壁字符、code action 的编辑范围
// 会切在半个字中间。所以：整个编辑器只此一处，别的地方一律调用这里。
//
// 口径：
// - `line` 越界 → `None`（不猜"最后一行"：越界位置没有正确含义）
// - `character` 超出该行长度 → 夹到行尾（与 VSCode 客户端一致：拖到行尾之外仍算行尾）
// - 目标落在代理对中间（emoji `🙂` 的 UTF-16 是 2 个单元、1 个字符）→ `None`
// - 行尾位置不含 `\r\n`：CRLF 文件的"行末"在 `\r` 之前，否则编辑范围会把换行符吃掉

use editor_model::contract::lsp::LspPosition;
use editor_model::text::LineIndex;

/// 一行内容的 UTF-16 长度（不含换行符；行号越界返回 `None`）
pub fn line_utf16_len(index: &LineIndex, text: &str, line: u32) -> Option<u32> {
    let range = index.line_content(text, line)?;
    Some(
        text[range.start()..range.end()]
            .chars()
            .map(|ch| ch.len_utf16() as u32)
            .sum(),
    )
}

/// LSP 位置 → 字节偏移（`text` 的绝对偏移）
pub fn position_to_offset(index: &LineIndex, text: &str, position: LspPosition) -> Option<usize> {
    let range = index.line_content(text, position.line)?;
    let line_start = index.line_start(position.line)?;
    let content = &text[range.start()..range.end()];

    let mut units = 0u32;
    let mut bytes = 0usize;
    for ch in content.chars() {
        if units == position.character {
            return Some(line_start + bytes);
        }
        let width = ch.len_utf16() as u32;
        // 目标落在代理对中间：没有对应的字符边界，宁可失败也不猜
        if units < position.character && position.character < units + width {
            return None;
        }
        units += width;
        bytes += ch.len_utf8();
    }
    // 超出行长：夹到行尾
    Some(line_start + bytes)
}

/// 字节偏移 → LSP 位置（`offset` 越界夹到文本长度）
pub fn offset_to_position(index: &LineIndex, text: &str, offset: usize) -> LspPosition {
    let clamped = offset.min(text.len());
    let line = index.line_of(clamped);
    let line_start = index.line_start(line).unwrap_or(0);
    let units: u32 = text[line_start..clamped]
        .chars()
        .map(|ch| ch.len_utf16() as u32)
        .sum();
    LspPosition::new(line, units)
}

/// 一段字节范围（如选中区）→ LSP 的 `(start, end)` 端点，用于 code action / rename
pub fn range_to_positions(
    index: &LineIndex,
    text: &str,
    start: usize,
    end: usize,
) -> (LspPosition, LspPosition) {
    (
        offset_to_position(index, text, start),
        offset_to_position(index, text, end),
    )
}

/// 把 LSP 的 `(start, end)` 端点夹成合法的字节区间（越界/逆序都收拢成一个有序区间）
pub fn positions_to_range(
    index: &LineIndex,
    text: &str,
    start: LspPosition,
    end: LspPosition,
) -> Option<(usize, usize)> {
    let a = position_to_offset(index, text, start)?;
    let b = position_to_offset(index, text, end)?;
    Some((a.min(b), a.max(b)))
}
