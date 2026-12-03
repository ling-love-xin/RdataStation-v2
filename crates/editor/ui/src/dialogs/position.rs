// 责任: 「转到行列」对话框的内容模型——解析用户输入（VSCode 式 `:行:列`）并按总行数校验。
//
// 边界: 只认文本与行数，不碰内核：`Goto` 的行列是 **1 起**的界面口径，落到内核前由
// `EditorView::reveal` 换算一次。校验失败给出可读原因（对话框里直接显示），不静默吞掉。

/// 用户落点（**1 起**，与状态栏 `Ln N, Col N` 同一口径）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Goto {
    pub line: usize,
    pub column: usize,
}

/// 输入不合法的原因（`message()` 就是对话框里那行红字）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// 空输入（只有空白或一个裸冒号）
    Empty,
    /// 不是数字（含 `10:a`、`十`、多个冒号）
    NotNumber,
    /// 行号是 0（行列都 1 起）
    ZeroLine,
    /// 超过文档行数（空文档不做上限校验）
    OffDocument { total: u64 },
}

impl Problem {
    pub fn message(self) -> String {
        match self {
            Problem::Empty => "请输入行号（可写成 `12` 或 `12:5`）".to_string(),
            Problem::NotNumber => "行号 / 列号只能是数字，例如 `12:5`".to_string(),
            Problem::ZeroLine => "行号从 1 开始".to_string(),
            Problem::OffDocument { total } => match total {
                1 => "这份文档只有 1 行".to_string(),
                _ => format!("这份文档只有 {total} 行"),
            },
        }
    }
}

impl Goto {
    /// 解析一次输入：`12` / `12:5` / `:12:5`（`:` 前缀是 VSCode 命令面板的写法）。
    ///
    /// `total_lines` 来自内核（`EditorBody::total_lines`）；传 0 表示"暂时数不出行数"，
    /// 此时只校验"行号 ≥ 1"，不拿不存在的上限去拒一个合法输入。
    pub fn parse(text: &str, total_lines: u64) -> Result<Goto, Problem> {
        let text = text.trim();
        let text = text.strip_prefix(':').unwrap_or(text).trim();
        if text.is_empty() {
            return Err(Problem::Empty);
        }
        let (line_text, column_text) = match text.split_once(':') {
            Some((line, column)) => (line.trim(), Some(column.trim())),
            None => (text, None),
        };
        if line_text.is_empty() {
            return Err(Problem::Empty);
        }
        let line = parse_positive(line_text, false)?;
        // 第二段为空（`12:`）按"列缺省"处理，不算错——手快多打一个冒号很常见
        let column = match column_text {
            None | Some("") => 1,
            Some(text) => parse_positive(text, true)?,
        };
        if total_lines > 0 && line > total_lines as usize {
            return Err(Problem::OffDocument { total: total_lines });
        }
        Ok(Goto { line, column })
    }
}

/// 解析一段正整数；`zero_is_one` 让列号的 0 退回 1（VSCode 同口径：列从 1 数）
fn parse_positive(text: &str, zero_is_one: bool) -> Result<usize, Problem> {
    let value: u64 = text.parse().map_err(|_| Problem::NotNumber)?;
    if value == 0 {
        return if zero_is_one {
            Ok(1)
        } else {
            Err(Problem::ZeroLine)
        };
    }
    usize::try_from(value).map_err(|_| Problem::NotNumber)
}
