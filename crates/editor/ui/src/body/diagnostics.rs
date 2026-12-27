// 责任: 诊断的数据模型与装饰装配——把服务端回执的诊断（级别 / 区间 / 文案 / 来源）规范化，
// 算出状态栏摘要，并装进 `Decorations` 的 Diagnostics 层。**只产出数据**：波浪线与 gutter 标记的
// 绘制由宿主负责（M4-12 之后）。
//
// 边界：
//   - 区间一律按字节、夹到文本长度内；`start > end` 的服务端脏数据按交换处理（不丢诊断）。
//   - 同一区间同一级别同一文案只留一条（服务端常把"同一条错"按不同 source 报两遍）。
//   - 级别排序只影响**同一位置**内的叠加顺序（错误最上），不影响区间先后。

use editor_model::contract::lsp::LspPosition;

use crate::body::decorations::{Decorations, DiagnosticLevel, Kind, Layer, OutOfOrder};

/// 一条诊断（与服务端 DTO 解耦：ui 不依赖 lsp-types，由宿主在边界上转换）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diag {
    pub start: usize,
    pub end: usize,
    pub level: DiagnosticLevel,
    pub message: String,
    /// 产生者（`sql` / `lsp:sqlls` / `engine`），状态栏悬停时显示
    pub source: String,
}

impl Diag {
    pub fn new(
        start: usize,
        end: usize,
        level: DiagnosticLevel,
        message: impl Into<String>,
    ) -> Self {
        Self {
            start,
            end,
            level,
            message: message.into(),
            source: String::new(),
        }
    }

    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = source.into();
        self
    }

    /// 零宽诊断（服务端把范围给成空时的兜底）：gutter 标记用，正文波浪线不画
    pub fn is_point(&self) -> bool {
        self.start == self.end
    }

    pub fn rank(&self) -> u8 {
        level_rank(self.level)
    }
}

/// 位置 → 字节偏移（0 基行列，`text` 用来定位；行/列越界返回文本末尾）
///
/// UTF-16 列换算不在本层做：服务端 DTO 的 `character` 已经是客户端换算过的口子（见
/// `contract::lsp` 的注释），这里只按 Rust 字符边界前进。
pub fn offset_of(text: &str, position: LspPosition) -> usize {
    let mut line_start = 0usize;
    for _ in 0..position.line {
        match text[line_start..].find('\n') {
            Some(index) => line_start += index + 1,
            None => return text.len(),
        }
    }
    let line_end = text[line_start..]
        .find('\n')
        .map_or(text.len(), |index| line_start + index);
    let mut offset = line_start;
    let mut remaining = position.character as usize;
    for ch in text[line_start..line_end].chars() {
        if remaining == 0 {
            break;
        }
        offset += ch.len_utf8();
        remaining -= 1;
    }
    offset.min(line_end)
}

/// 规范化：夹区间 → 排序 → 去重（同位置先按级别）
pub fn normalize(mut items: Vec<Diag>, text_len: usize) -> Vec<Diag> {
    for item in &mut items {
        let start = item.start.min(text_len);
        let end = item.end.min(text_len);
        item.start = start.min(end);
        item.end = start.max(end);
        item.message = item.message.trim().to_string();
    }
    items.retain(|item| !item.message.is_empty());
    items.sort_by(|left, right| {
        left.start
            .cmp(&right.start)
            .then(left.end.cmp(&right.end))
            .then(left.rank().cmp(&right.rank()))
            .then(left.message.cmp(&right.message))
    });
    items.dedup_by(|left, right| {
        left.start == right.start
            && left.end == right.end
            && left.level == right.level
            && left.message == right.message
    });
    items
}

/// 装进装饰集合的 Diagnostics 层（返回装入条数）
///
/// 层序越界（集合里已经有更后面的层）直接报错，由调用方修正装配顺序——不静默丢弃诊断。
pub fn to_decorations(diags: &[Diag], decorations: &mut Decorations) -> Result<usize, OutOfOrder> {
    let mut pushed = 0;
    for diag in diags {
        let decoration = crate::body::decorations::Decoration {
            layer: Layer::Diagnostics,
            start: diag.start,
            end: diag.end,
            kind: Kind::Diagnostic {
                level: diag.level,
                message: diag.message.clone(),
            },
        };
        decorations.push(decoration)?;
        pushed += 1;
    }
    Ok(pushed)
}

/// 状态栏摘要
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Summary {
    pub errors: usize,
    pub warnings: usize,
    /// Info + Hint
    pub others: usize,
}

impl Summary {
    pub fn total(&self) -> usize {
        self.errors + self.warnings + self.others
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }

    /// 状态栏文案（空 → `None`，不显示 "0 个问题"）
    pub fn label(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut parts = Vec::new();
        if self.errors > 0 {
            parts.push(format!("{} 个错误", self.errors));
        }
        if self.warnings > 0 {
            parts.push(format!("{} 个警告", self.warnings));
        }
        if self.others > 0 {
            parts.push(format!("{} 条提示", self.others));
        }
        Some(parts.join(" · "))
    }
}

pub fn summary(diags: &[Diag]) -> Summary {
    let mut summary = Summary::default();
    for diag in diags {
        match diag.level {
            DiagnosticLevel::Error => summary.errors += 1,
            DiagnosticLevel::Warning => summary.warnings += 1,
            DiagnosticLevel::Info | DiagnosticLevel::Hint => summary.others += 1,
        }
    }
    summary
}

/// 某偏移上（或零宽落在该偏移）的诊断，错误优先
///
/// 状态栏与悬浮提示用：一行里可能同时有错误和警告，先给最重的那个。
pub fn at(diags: &[Diag], offset: usize) -> Option<&Diag> {
    diags
        .iter()
        .filter(|diag| {
            if diag.is_point() {
                diag.start == offset
            } else {
                offset >= diag.start && offset < diag.end
            }
        })
        .min_by_key(|diag| diag.rank())
}

fn level_rank(level: DiagnosticLevel) -> u8 {
    match level {
        DiagnosticLevel::Error => 0,
        DiagnosticLevel::Warning => 1,
        DiagnosticLevel::Info => 2,
        DiagnosticLevel::Hint => 3,
    }
}
