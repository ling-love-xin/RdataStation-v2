// 责任: 单元格卡片的内容模型——每个格子一行摘要：序号、语言、执行态、代码首行预览、输出一句话。
// 不持有单元格正文的编辑态（正文归内核编辑器）、不驱动执行（排程在 runtime，接线在 M5）。
//
// 边界：列表顺序 = 文档顺序；序号 1 基（与界面上"第 N 格"一致）。执行态由入参给（runtime 的
// `BatchAction` / `ResultKind` 翻译成这里四态），本层不推断。

use editor_model::cell::Cell;

use crate::chrome::status_bar::Tone;

/// 一格的执行态
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellState {
    /// 还没跑过
    Idle,
    /// 排队或正在跑
    Running,
    /// 跑完了（带耗时毫秒，`None` = 内核没给）
    Ok { elapsed_ms: Option<u64> },
    /// 失败（带原因原文）
    Failed { reason: String },
    /// 被取消
    Cancelled,
}

impl CellState {
    pub fn label(&self) -> String {
        match self {
            CellState::Idle => "未执行".to_string(),
            CellState::Running => "执行中".to_string(),
            CellState::Ok { elapsed_ms } => match elapsed_ms {
                None => "完成".to_string(),
                Some(ms) => format!("完成 · {ms} ms"),
            },
            CellState::Failed { reason } => {
                if reason.trim().is_empty() {
                    "失败".to_string()
                } else {
                    format!("失败：{}", reason.trim())
                }
            }
            CellState::Cancelled => "已取消".to_string(),
        }
    }

    pub fn tone(&self) -> Tone {
        match self {
            CellState::Idle => Tone::Muted,
            CellState::Running => Tone::Warning,
            CellState::Ok { .. } => Tone::Success,
            CellState::Failed { .. } => Tone::Danger,
            CellState::Cancelled => Tone::Muted,
        }
    }
}

/// 一格的摘要
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// 1 基序号
    pub number: usize,
    pub id: String,
    /// 语言 id 原文（`python` / `sql` / …）
    pub lang: String,
    pub state: CellState,
    /// 代码首行预览（空格给占位文案）
    pub preview: String,
    /// 输出一句话（`None` = 没有输出或不显示）
    pub output_note: Option<String>,
    /// 这一格自己另绑了执行器（不是继承会话的）
    pub exec_override: bool,
}

/// 代码预览的字符上限（单元格卡首行；与历史条目预览 `editor_model::history::PREVIEW_CHARS`
/// 的 72 不是一回事，裸名在 `ui_guard` 同名常量守门里撞成分叉）
pub const CELL_PREVIEW_CHARS: usize = 60;

/// 一格的摘要
pub fn card_of(index: usize, cell: &Cell, state: CellState, output_note: Option<String>) -> Card {
    Card {
        number: index + 1,
        id: cell.id().to_string(),
        lang: cell.spec().lang().to_string(),
        state,
        preview: preview(cell.body()),
        output_note,
        exec_override: cell.spec().exec_override().is_some(),
    }
}

/// 首行预览：跳空行、折叠行内空白、超 `CELL_PREVIEW_CHARS` 截断补省略号
pub fn preview(body: &str) -> String {
    let first = body.lines().find(|line| !line.trim().is_empty());
    match first {
        None => "（空单元格）".to_string(),
        Some(line) => {
            let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
            let count = collapsed.chars().count();
            if count > CELL_PREVIEW_CHARS {
                let head: String = collapsed.chars().take(CELL_PREVIEW_CHARS).collect();
                format!("{head}…")
            } else {
                collapsed
            }
        }
    }
}

/// 单元格列表快照
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellList {
    cards: Vec<Card>,
    selected: usize,
}

impl CellList {
    pub fn cards(&self) -> &[Card] {
        &self.cards
    }

    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn current(&self) -> Option<&Card> {
        self.cards.get(self.selected)
    }

    /// 上下移动（绕回；空列表不动）
    pub fn step(&mut self, delta: i32) {
        if self.cards.is_empty() {
            return;
        }
        let count = self.cards.len() as i32;
        self.selected = ((self.selected as i32 + delta).rem_euclid(count)) as usize;
    }

    pub fn select(&mut self, index: usize) {
        self.selected = if self.cards.is_empty() {
            0
        } else {
            index.min(self.cards.len() - 1)
        };
    }

    /// 有格子在跑（渲染侧据此禁用"全部执行"）
    pub fn running_any(&self) -> bool {
        self.cards
            .iter()
            .any(|card| matches!(card.state, CellState::Running))
    }

    pub fn failed_count(&self) -> usize {
        self.cards
            .iter()
            .filter(|card| matches!(card.state, CellState::Failed { .. }))
            .count()
    }
}

/// 从文档顺序的格子 + 对应执行态算出列表
///
/// `states` 长度不足时后面按 [`CellState::Idle`] 补齐（调用方只需给"有变化的"前缀）。
pub fn build(cells: &[Cell], states: &[CellState]) -> CellList {
    let cards = cells
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            let state = states.get(index).cloned().unwrap_or(CellState::Idle);
            card_of(index, cell, state, None)
        })
        .collect();
    CellList {
        cards,
        selected: 0,
    }
}
