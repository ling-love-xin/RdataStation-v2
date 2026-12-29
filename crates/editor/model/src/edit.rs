// 责任: 文本改写类的纯计算与它共用的**行块几何**——行注释开关（`Ctrl+/`，规则与 VSCode /
// DataGrip 对齐）与按分隔符对齐（`crate::align`）都从这里取「选区覆盖哪几行」。
//
// 边界（设计 §10.2 把 `support/edit.rs` 归到 `text.rs`；此处**拆开**）：
//   - `text.rs` 的责任是**坐标几何**（偏移 / 行列 / 选区），这里改的是**文本内容**；
//     两者混在一个文件里，"一个文件一个责任"就不成立了。
//   - 这里不写回、不标脏：调用方拿着 [`CommentEdit`] 的 `replaced` / `block` 走内核的
//     `replace`（保留撤销栈），再由 runtime 的编辑入口落盘。
//   - 语言差异只来自 [`CommentSyntax`]（前缀是数据，不是 if-else）；没有行注释语法的语言
//     返回 `None`，调用方据此不点亮命令。

use std::ops::Range;

use crate::lang::CommentSyntax;

/// `toggle_line_comment` 的结果
///
/// 拆出 `replaced` / `block` 是给内核用的：`EditorState::replace` 替换的是**当前选区**，
/// 所以调用方顺序是「选中 `replaced` → `replace(block)` → 选中 `selection`」。
/// 走 `replace` 而不是 `set_value`，因为后者会**清掉撤销栈**（注释必须可撤销）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentEdit {
    /// 全文（调用方同步服务层 / 测试断言）
    pub text: String,
    /// 原文中被替换的块（按字节）
    pub replaced: Range<usize>,
    /// 替换后的块文本
    pub block: String,
    /// 替换后的块在全文中的范围（落回选区的值：**整块**，连续按 `Ctrl+/` 行为稳定）
    pub selection: Range<usize>,
    /// 操作后是否处于注释态（`true` = 加了注释）
    pub commented: bool,
}

/// 行注释开关（`Ctrl+/`）
///
/// 规则（与 VSCode / DataGrip 一致）：
/// - 选区覆盖的行构成"块"；**选区结束恰在行首时不吞下一行**（拖选到行尾的常见结果）；
/// - 块内**空行不参与**：给空行插 `--` 只是噪点；
/// - 所有非空行都已注释 → 去注释（删前缀与紧随的**一个**空格）；否则 → 加注释（保持缩进）；
/// - 前缀判定按 `trim_start` 之后的文本，所以 `---- 分隔线` 算已注释（再按一次能去掉一层）。
///
/// 语言没有行注释语法（`CommentSyntax::line` 为 `None`）→ 返回 `None`。
pub fn toggle_line_comment(
    syntax: CommentSyntax,
    text: &str,
    selection: Range<usize>,
) -> Option<CommentEdit> {
    let prefix = syntax.line?;

    let blocked = block_range(text, selection);
    let block_start = blocked.start;
    let block_end = blocked.end;
    let block = &text[block_start..block_end];

    let lines: Vec<&str> = block.split('\n').collect();
    let state = comment_state(&lines, prefix);
    let strip = matches!(state, Some(true));
    let mut out = String::with_capacity(block.len() + lines.len() * (prefix.len() + 1));
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        write_line(&mut out, line, prefix, strip);
    }

    let mut result = String::with_capacity(text.len() + out.len());
    result.push_str(&text[..block_start]);
    result.push_str(&out);
    result.push_str(&text[block_end..]);
    let selection_end = block_start + out.len();

    Some(CommentEdit {
        text: result,
        replaced: block_start..block_end,
        block: out,
        selection: block_start..selection_end,
        // 无内容可注释时（空文档 / 全是空行）结果仍是"未注释"
        commented: state.is_some() && !strip,
    })
}

/// 块内是否存在非空行，以及它们是否都已带前缀（`None` = 全是空行）
fn comment_state(lines: &[&str], prefix: &str) -> Option<bool> {
    let mut saw_content = false;
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        saw_content = true;
        if !line.trim_start().starts_with(prefix) {
            return Some(false);
        }
    }
    saw_content.then_some(true)
}

/// 写出一行（加注释 / 去注释 / 原样）
fn write_line(out: &mut String, line: &str, prefix: &str, commented: bool) {
    if line.trim().is_empty() {
        out.push_str(line);
        return;
    }
    let indent = line.len() - line.trim_start().len();
    out.push_str(&line[..indent]);
    if commented {
        let rest = &line[indent + prefix.len()..];
        out.push_str(rest.strip_prefix(' ').unwrap_or(rest));
    } else {
        out.push_str(prefix);
        out.push(' ');
        out.push_str(&line[indent..]);
    }
}

/// 所在行的行首（`offset` 必须是字符边界）
fn line_start(text: &str, offset: usize) -> usize {
    text[..offset].rfind('\n').map_or(0, |index| index + 1)
}

/// 选区覆盖的整行块（字节区间）——行注释开关与按分隔符对齐**共用这一份几何**
///
/// 口径（与注释开关的历史行为逐条一致，两处不许各写一份）：
/// - 两端先落到字符边界；
/// - **选区结束恰在行首时不吞下一行**（拖选到行尾的常见结果）；
/// - 块从起始行行首到结束行行尾（不含换行符，CRLF 的 `\r` 留在块里由调用方处理）。
pub(crate) fn block_range(text: &str, selection: Range<usize>) -> Range<usize> {
    let start = floor_char_boundary(text, selection.start);
    let end = floor_char_boundary(text, selection.end).max(start);
    let end_offset = if end > start && end == line_start(text, end) {
        end - 1
    } else {
        end
    };
    line_start(text, start)..line_end(text, end_offset)
}

/// 所在行的行尾（不含换行符）
fn line_end(text: &str, offset: usize) -> usize {
    text[offset..]
        .find('\n')
        .map_or(text.len(), |index| offset + index)
}

/// 向前找到最近的字符边界（`str::floor_char_boundary` 还未稳定）
fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}
