// 责任: 版本对比的输入形状与行级差异（`DiffInput` / `DiffLine` / `Hunk`）；只算差异，不取版本、不弹窗。
//
// 口径：
// - 版本存取（读历史版本、生成 patch）归 `analytics_resource`；本模块只吃两份文本，
//   出"一行一行"的差异行与分块。这样 diff 的正确性能在 model 层单测，不用连项目库。
// - 行模型与 `scratchpad::models::DiffLine` 同名同义（`Unchanged/Added/Removed` +
//   左右行号 Option），两边对同一条差异不会各说一套。

/// 对比输入：标题与两侧标签 + 两份文本
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffInput {
    title: String,
    left_label: String,
    right_label: String,
    left: String,
    right: String,
}

impl DiffInput {
    pub fn new(
        title: impl Into<String>,
        left_label: impl Into<String>,
        right_label: impl Into<String>,
        left: impl Into<String>,
        right: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            left_label: left_label.into(),
            right_label: right_label.into(),
            left: left.into(),
            right: right.into(),
        }
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn left_label(&self) -> &str {
        &self.left_label
    }

    pub fn right_label(&self) -> &str {
        &self.right_label
    }

    /// 两侧内容一样：宿主据此决定"没有差异要不要开窗"
    ///
    /// **按行判定**而不是比原串：`"a\nb\n"` 与 `"a\nb"` 只是末尾换行不同，内容没变
    /// （比原串会让"保存时自动补了末尾换行"变成一个假差异）。
    pub fn is_identical(&self) -> bool {
        !self.lines().iter().any(DiffLine::is_change)
    }

    /// 逐行差异（未分块）
    pub fn lines(&self) -> Vec<DiffLine> {
        diff_lines(&self.left, &self.right)
    }
}

/// 一行差异的种类（与草稿箱同一命名）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffLineKind {
    Unchanged,
    Added,
    Removed,
}

/// 一行差异：行号按侧分开（删除行只有左号，新增行只有右号）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub line_number_left: Option<u32>,
    pub line_number_right: Option<u32>,
    pub kind: DiffLineKind,
    pub content: String,
}

impl DiffLine {
    pub fn is_change(&self) -> bool {
        !matches!(
            self,
            Self {
                kind: DiffLineKind::Unchanged,
                ..
            }
        )
    }
}

/// 一个差异块（含上下文行）：`left_start` / `right_start` 是块首行的 1 基行号
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub left_start: u32,
    pub right_start: u32,
    pub lines: Vec<DiffLine>,
}

/// LCS 表的单元格上限：超过它就退化成"整段替换"
///
/// 4M 格 ≈ 16 MB 的 `u32` 表，换来的是"两份 2k 行的文件还能算得动"；
/// 再大就没有交互意义了（真要看也看不清），退化结果仍然正确、只是不精细。
const LCS_CELL_BUDGET: usize = 4_000_000;

/// 逐行差异（LCS）
pub fn diff_lines(left: &str, right: &str) -> Vec<DiffLine> {
    let a = split_lines(left);
    let b = split_lines(right);
    let mut out = Vec::with_capacity(a.len().max(b.len()));

    if a.len().saturating_mul(b.len()) > LCS_CELL_BUDGET {
        push_all(&mut out, &a, &b);
        return out;
    }

    // 反向 DP：`table[i][j]` = a[i..] 与 b[j..] 的 LCS 长度
    let columns = b.len() + 1;
    let mut table = vec![0u32; (a.len() + 1) * columns];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i * columns + j] = if a[i] == b[j] {
                table[(i + 1) * columns + j + 1] + 1
            } else {
                table[(i + 1) * columns + j].max(table[i * columns + j + 1])
            };
        }
    }

    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            out.push(DiffLine {
                line_number_left: Some(i as u32 + 1),
                line_number_right: Some(j as u32 + 1),
                kind: DiffLineKind::Unchanged,
                content: a[i].to_string(),
            });
            i += 1;
            j += 1;
        } else if table[(i + 1) * columns + j] >= table[i * columns + j + 1] {
            out.push(DiffLine {
                line_number_left: Some(i as u32 + 1),
                line_number_right: None,
                kind: DiffLineKind::Removed,
                content: a[i].to_string(),
            });
            i += 1;
        } else {
            out.push(DiffLine {
                line_number_left: None,
                line_number_right: Some(j as u32 + 1),
                kind: DiffLineKind::Added,
                content: b[j].to_string(),
            });
            j += 1;
        }
    }
    push_tail(&mut out, a, i, b, j);
    out
}

/// 把两份文本按 `context` 行上下文切成差异块（无差异时返回空）
pub fn hunks(lines: &[DiffLine], context: usize) -> Vec<Hunk> {
    let touched: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.is_change())
        .map(|(index, _)| index)
        .collect();
    if touched.is_empty() {
        return Vec::new();
    }

    let mut hunks: Vec<Hunk> = Vec::new();
    let mut start = touched[0].saturating_sub(context);
    let mut end = (touched[0] + context).min(lines.len().saturating_sub(1));
    for &index in &touched[1..] {
        if index <= end + context + 1 {
            end = (index + context).min(lines.len().saturating_sub(1));
            continue;
        }
        push_hunk(&mut hunks, lines, start, end);
        start = index.saturating_sub(context);
        end = (index + context).min(lines.len().saturating_sub(1));
    }
    push_hunk(&mut hunks, lines, start, end);
    hunks
}

fn push_hunk(hunks: &mut Vec<Hunk>, lines: &[DiffLine], start: usize, end: usize) {
    hunks.push(Hunk {
        left_start: next_number(lines, start, |line| line.line_number_left),
        right_start: next_number(lines, start, |line| line.line_number_right),
        lines: lines[start..=end].to_vec(),
    });
}

/// 块首的行号：块里若没有任何该侧的行（纯新增/纯删除），按"块前最后一条该侧行号 + 1"
fn next_number(lines: &[DiffLine], start: usize, pick: fn(&DiffLine) -> Option<u32>) -> u32 {
    lines[..start]
        .iter()
        .rev()
        .find_map(pick)
        .map_or(1, |number| number + 1)
}

/// 按 `\n` 切行；末尾换行不产生空行（"a\n" 与 "a" 都是 1 行）
fn split_lines(text: &str) -> Vec<&str> {
    let body = text.strip_suffix('\n').unwrap_or(text);
    if body.is_empty() {
        return Vec::new();
    }
    body.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// 超预算时的退化：左全删、右全增（结果仍逐行可读，只是没有"哪些行没变"）
fn push_all(out: &mut Vec<DiffLine>, a: &[&str], b: &[&str]) {
    for (index, line) in a.iter().enumerate() {
        out.push(DiffLine {
            line_number_left: Some(index as u32 + 1),
            line_number_right: None,
            kind: DiffLineKind::Removed,
            content: (*line).to_string(),
        });
    }
    for (index, line) in b.iter().enumerate() {
        out.push(DiffLine {
            line_number_left: None,
            line_number_right: Some(index as u32 + 1),
            kind: DiffLineKind::Added,
            content: (*line).to_string(),
        });
    }
}

fn push_tail(out: &mut Vec<DiffLine>, a: Vec<&str>, i: usize, b: Vec<&str>, j: usize) {
    for (offset, line) in a[i..].iter().enumerate() {
        out.push(DiffLine {
            line_number_left: Some((i + offset) as u32 + 1),
            line_number_right: None,
            kind: DiffLineKind::Removed,
            content: (*line).to_string(),
        });
    }
    for (offset, line) in b[j..].iter().enumerate() {
        out.push(DiffLine {
            line_number_left: None,
            line_number_right: Some((j + offset) as u32 + 1),
            kind: DiffLineKind::Added,
            content: (*line).to_string(),
        });
    }
}
