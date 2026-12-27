// 责任: 单元格输出的展示模型——把 `Outcome` 六形态折成"若干行文本 + 是否被截断"，并给表格/流
// 各自的上限。只做展示口径（等宽文本行），不做富渲染（图片交给宿主 loader）。
//
// 边界：
//   - 表格只展示前 `MAX_TABLE_ROWS` 行、前 `MAX_TABLE_COLUMNS` 列，超出补一行"N 行 / N 列未显示"；
//   - 流输出保留**最后** `OUTPUT_MAX_LINES` 行（报错多在末尾），被丢掉的行数写在首行；
//   - 富输出只给 MIME + 占位说明（图片 / 文本 / 二进制 / 文件路径），像素由宿主读。

use editor_model::result::{Outcome, RichData};

/// 文本行上限（带 `OUTPUT_` 前缀：与结果 diff 的 `results::diff::DIFF_MAX_LINES` 不是一回事）
pub const OUTPUT_MAX_LINES: usize = 30;
/// 表格展示行上限
pub const MAX_TABLE_ROWS: usize = 8;
/// 表格展示列上限
pub const MAX_TABLE_COLUMNS: usize = 6;

/// 展示快照
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lines {
    lines: Vec<String>,
    /// 有内容没显示（行数 / 行 / 列被截断）
    truncated: bool,
}

impl Lines {
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// 整段文本（行间 `\n`）
    pub fn join(&self) -> String {
        self.lines.join("\n")
    }
}

/// 一次执行结果的展示
pub fn render(outcome: &Outcome) -> Lines {
    match outcome {
        Outcome::Table(table) => render_table(table),
        Outcome::Stream(chunks) => render_stream(chunks),
        Outcome::Rich(outputs) => render_rich(outputs),
        Outcome::Message(text) => cap_tail(vec![text.trim_end().to_string()], 0),
        Outcome::Error(text) => {
            let text = text.trim();
            let text = if text.is_empty() {
                "（无错误信息）"
            } else {
                text
            };
            Lines {
                lines: vec![format!("[错误] {text}")],
                truncated: false,
            }
        }
        Outcome::Cancelled => Lines {
            lines: vec!["[已取消]".to_string()],
            truncated: false,
        },
    }
}

fn render_table(table: &editor_model::result::TableData) -> Lines {
    if table.is_empty() && table.column_count() == 0 {
        return Lines {
            lines: vec!["（空结果）".to_string()],
            truncated: false,
        };
    }
    let shown_columns = table.column_count().min(MAX_TABLE_COLUMNS);
    let mut header: Vec<String> = table
        .columns()
        .iter()
        .take(shown_columns)
        .map(|column| column.name().to_string())
        .collect();
    if table.column_count() > shown_columns {
        header.push("…".to_string());
    }
    let mut lines = vec![header.join(" | ")];

    let shown_rows = table.row_count().min(MAX_TABLE_ROWS);
    for row in table.rows().iter().take(shown_rows) {
        let mut cells: Vec<String> = row
            .iter()
            .take(shown_columns)
            .map(|cell| cell.as_text())
            .collect();
        if row.len() > shown_columns {
            cells.push("…".to_string());
        }
        lines.push(cells.join(" | "));
    }
    let mut truncated = false;
    if table.row_count() > shown_rows {
        lines.push(format!(
            "… 另有 {} 行未显示",
            table.row_count() - shown_rows
        ));
        truncated = true;
    }
    if table.column_count() > shown_columns {
        lines.push(format!(
            "… 另有 {} 列未显示",
            table.column_count() - shown_columns
        ));
        truncated = true;
    }
    if table.truncated() {
        lines.push("（结果本身已按上限截断）".to_string());
        truncated = true;
    }
    Lines { lines, truncated }
}

fn render_stream(chunks: &[editor_model::result::StreamChunk]) -> Lines {
    if chunks.is_empty() {
        return Lines {
            lines: vec!["（无输出）".to_string()],
            truncated: false,
        };
    }
    let mut all: Vec<String> = Vec::new();
    for chunk in chunks {
        let tag = match chunk.stream() {
            editor_model::result::Stream::Stdout => "",
            editor_model::result::Stream::Stderr => "err│",
        };
        for line in chunk.text().lines() {
            all.push(format!("{tag}{line}"));
        }
    }
    cap_tail(all, 0)
}

fn render_rich(outputs: &[editor_model::result::RichOutput]) -> Lines {
    if outputs.is_empty() {
        return Lines {
            lines: vec!["（无输出）".to_string()],
            truncated: false,
        };
    }
    let lines = outputs
        .iter()
        .map(|output| {
            let what = if output.is_image() {
                "图片".to_string()
            } else {
                match output.data() {
                    RichData::Text(text) => format!("文本 {} 字符", text.chars().count()),
                    RichData::Bytes(bytes) => format!("二进制 {} 字节", bytes.len()),
                    RichData::File(path) => format!("文件 {path}"),
                }
            };
            format!("[{}] {what}", output.mime())
        })
        .collect();
    Lines {
        lines,
        truncated: false,
    }
}

/// 只留最后 `OUTPUT_MAX_LINES` 行；丢掉的行数写在首行
fn cap_tail(lines: Vec<String>, min_keep: usize) -> Lines {
    let keep = OUTPUT_MAX_LINES.max(min_keep);
    if lines.len() <= keep {
        return Lines {
            lines,
            truncated: false,
        };
    }
    let dropped = lines.len() - keep;
    let mut out = vec![format!("… 前 {dropped} 行已省略")];
    out.extend(lines.into_iter().skip(dropped));
    Lines {
        lines: out,
        truncated: true,
    }
}
