// 责任: 列（块）编辑的入口与判据——界面上"框一块"的动作换内核调用，以及偏移裁剪 / 单行拒收
// 两条前置判断。**不做矩形几何**：列宽的换算是内核的事（`display_row_column_to_offset`
// 含软换行与折叠，自己再算一份必然漂）。
//
// 已否决项（用户 2026-11-29）：光标闪烁动画属纯审美，本任务不做——内核自带 `CursorBlink`，
// 视图不另造相位模型。

use gpui_kit::component::input::EditorState;
use gpui_kit::*;

/// 框选结果（让调用方能区分"没框成"的三种原因）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockSelect {
    /// 已交给内核（端点是裁剪后的字节偏移）
    Applied { start: usize, end: usize },
    /// 单行文本没有列可言
    SingleLine,
    /// 空文本，无区间可框
    Empty,
}

/// 文本是否跨行（列编辑只在多行时有意义）
pub fn is_multi_line(text: &str) -> bool {
    text.contains('\n')
}

/// 把任意输入的两个偏移裁到文本内并排好序；空文本返回 `None`
///
/// 越界不报错而是夹到 `[0, len]`：用户拖到文末之后是常态（内核自己也会 `clip_offset`），
/// 这里只保证"交给内核的区间一定合法"。
pub fn normalize_offsets(start: usize, end: usize, text_len: usize) -> Option<(usize, usize)> {
    if text_len == 0 {
        return None;
    }
    let a = start.min(text_len);
    let b = end.min(text_len);
    Some((a.min(b), a.max(b)))
}

/// 框选一块（同 Alt+Shift 拖拽产出的矩形选区，每显示行一条）
///
/// 前置判断在这里做完；交给内核后它还会自己判 `is_multi_line` 并 `clip_offset`。
pub fn select_block(
    state: &mut EditorState,
    start: usize,
    end: usize,
    cx: &mut Context<EditorState>,
) -> BlockSelect {
    let text_len = state.text().len();
    let multi_line = state.text().chars().any(|ch| ch == '\n');
    if !multi_line {
        return BlockSelect::SingleLine;
    }
    match normalize_offsets(start, end, text_len) {
        None => BlockSelect::Empty,
        Some((a, b)) => {
            state.select_columnar_block(a, b, cx);
            BlockSelect::Applied { start: a, end: b }
        }
    }
}
