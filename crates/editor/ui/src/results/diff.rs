// 责任: 差异视图的展示模型——把 `model::diff` 的逐行结果按 hunk 分块，算出每块表头、行号栏与
// 增删统计，并给整段展示的行数上限。
//
// 边界：
//   - 差异判定归 model（LCS + 4M 格预算已在那里定死），本层不重算；
//   - 本层只决定"先看哪几块、一行怎么摆"：行号按侧分开（删除行只有左号、新增行只有右号）；
//   - 超过上限时截断并置 `truncated`，块数不完整也要说出来（不能让人以为只有这些差异）。

use editor_model::diff::{DiffInput, DiffLine, DiffLineKind, hunks};

/// 整段展示行上限（含块表头；带 `DIFF_` 前缀：与笔记本输出的 `OUTPUT_MAX_LINES` 不是一回事）
pub const DIFF_MAX_LINES: usize = 600;
/// 块上下文的默认行数
pub const DEFAULT_CONTEXT: usize = 3;

/// 增删统计
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub added: usize,
    pub removed: usize,
}

impl Stats {
    /// 状态栏口径：`+3 / -2`；无差异给 `无差异`
    pub fn label(&self) -> String {
        if self.added == 0 && self.removed == 0 {
            "无差异".to_string()
        } else {
            format!("+{} / -{}", self.added, self.removed)
        }
    }
}

/// 一行展示
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// 左侧行号（无则空串）
    pub left_no: String,
    /// 右侧行号（无则空串）
    pub right_no: String,
    /// 行首标记：`+` / `-` / 空格
    pub marker: char,
    pub text: String,
}

impl Row {
    pub fn of(line: &DiffLine) -> Self {
        Self {
            left_no: line
                .line_number_left
                .map(|value| value.to_string())
                .unwrap_or_default(),
            right_no: line
                .line_number_right
                .map(|value| value.to_string())
                .unwrap_or_default(),
            marker: match line.kind {
                DiffLineKind::Unchanged => ' ',
                DiffLineKind::Added => '+',
                DiffLineKind::Removed => '-',
            },
            text: line.content.clone(),
        }
    }

    /// 等宽渲染用的一行（`左号 右号 标记 内容`，空号补空格）
    pub fn text_line(&self) -> String {
        format!(
            "{} {} {} {}",
            pad(&self.left_no, 4),
            pad(&self.right_no, 4),
            self.marker,
            self.text
        )
    }
}

/// 一个差异块
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HunkView {
    /// `@@ -a,n +b,m @@`
    pub header: String,
    pub rows: Vec<Row>,
}

/// 整份差异的展示快照
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub title: String,
    pub left_label: String,
    pub right_label: String,
    pub hunks: Vec<HunkView>,
    pub stats: Stats,
    /// 两侧按行完全相同
    pub identical: bool,
    /// 有块 / 行没显示
    pub truncated: bool,
}

impl View {
    /// 没有差异时的说明（`None` = 有差异）
    pub fn empty_note(&self) -> Option<String> {
        if self.identical {
            Some(format!(
                "{} 与 {} 没有差异",
                self.left_label, self.right_label
            ))
        } else {
            None
        }
    }

    pub fn total_rows(&self) -> usize {
        self.hunks.iter().map(|hunk| hunk.rows.len()).sum()
    }
}

/// 按上下文切块并计算展示（`max_lines` 传 0 用 [`DIFF_MAX_LINES`]）
pub fn view(input: &DiffInput, context: usize, max_lines: usize) -> View {
    let lines = input.lines();
    let stats = stats_of(&lines);
    let identical = input.is_identical();
    let limit = if max_lines == 0 {
        DIFF_MAX_LINES
    } else {
        max_lines
    };

    let mut view_hunks: Vec<HunkView> = Vec::new();
    let mut budget = limit;
    let mut truncated = false;
    for hunk in hunks(&lines, context) {
        let header = header_of(&hunk.left_start, &hunk.right_start, &hunk.lines);
        if budget == 0 {
            truncated = true;
            break;
        }
        let rows: Vec<Row> = hunk.lines.iter().map(Row::of).collect();
        let take = rows.len().min(budget.saturating_sub(1));
        if take < rows.len() {
            truncated = true;
        }
        let mut kept = Vec::with_capacity(take);
        kept.extend(rows.into_iter().take(take));
        budget = budget.saturating_sub(1 + take);
        view_hunks.push(HunkView { header, rows: kept });
        if truncated {
            break;
        }
    }

    View {
        title: input.title().to_string(),
        left_label: input.left_label().to_string(),
        right_label: input.right_label().to_string(),
        hunks: view_hunks,
        stats,
        identical,
        truncated,
    }
}

/// 统计新增 / 删除行数
pub fn stats_of(lines: &[DiffLine]) -> Stats {
    let mut stats = Stats::default();
    for line in lines {
        match line.kind {
            DiffLineKind::Added => stats.added += 1,
            DiffLineKind::Removed => stats.removed += 1,
            DiffLineKind::Unchanged => {}
        }
    }
    stats
}

fn header_of(left_start: &u32, right_start: &u32, lines: &[DiffLine]) -> String {
    let left_count = lines
        .iter()
        .filter(|line| line.line_number_left.is_some())
        .count();
    let right_count = lines
        .iter()
        .filter(|line| line.line_number_right.is_some())
        .count();
    format!("@@ -{left_start},{left_count} +{right_start},{right_count} @@")
}

fn pad(text: &str, width: usize) -> String {
    if text.len() >= width {
        text.to_string()
    } else {
        format!("{text:>width$}")
    }
}
