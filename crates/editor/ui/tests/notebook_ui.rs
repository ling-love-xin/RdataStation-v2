// 责任: notebook 两层的 L1 断言——单元格卡片（序号/预览/执行态/列表导航）与输出展示
// （表格行列上限、流输出保尾、富输出占位、错误/取消）。整块面板绘制与排程接线归 M5。

use editor_model::cell::{Cell, CellSpec};
use editor_model::lang::registry::PYTHON_PROFILE;
use editor_model::result::{
    CellValue, Column, Outcome, RichData, RichOutput, Stream, StreamChunk, TableData,
};

use rds_editor_ui::chrome::status_bar::Tone;
use rds_editor_ui::notebook::cell_card::{self, CELL_PREVIEW_CHARS, CellState};
use rds_editor_ui::notebook::output::{self, MAX_TABLE_ROWS, OUTPUT_MAX_LINES};

fn cell(id: &str, body: &str) -> Cell {
    Cell::new(id, CellSpec::new(PYTHON_PROFILE.id), body)
}

fn table(rows: usize, columns: usize, truncated: bool) -> TableData {
    let cols: Vec<Column> = (0..columns)
        .map(|i| Column::new(format!("c{i}"), "text"))
        .collect();
    let data: Vec<Vec<CellValue>> = (0..rows)
        .map(|r| {
            (0..columns)
                .map(|c| CellValue::Text(format!("{r},{c}")))
                .collect()
        })
        .collect();
    TableData::new(cols, data, truncated).expect("列宽一致")
}

#[test]
fn card_preview_skips_blank_lines_and_collapses_space() {
    let body = "\n\n   import   pandas   as  pd   \nprint(1)\n";
    assert_eq!(cell_card::preview(body), "import pandas as pd");
    assert_eq!(cell_card::preview("   \n\t\n"), "（空单元格）");
    let long = "x ".repeat(CELL_PREVIEW_CHARS);
    let preview = cell_card::preview(&long);
    assert!(
        preview.chars().count() <= CELL_PREVIEW_CHARS + 1,
        "截断补一个省略号"
    );
    assert!(preview.ends_with('…'));
}

#[test]
fn card_states_have_label_and_tone() {
    assert_eq!(CellState::Idle.label(), "未执行");
    assert_eq!(CellState::Running.tone(), Tone::Warning);
    assert_eq!(CellState::Ok { elapsed_ms: None }.label(), "完成");
    assert_eq!(
        CellState::Ok {
            elapsed_ms: Some(12)
        }
        .label(),
        "完成 · 12 ms"
    );
    assert_eq!(
        CellState::Ok {
            elapsed_ms: Some(12)
        }
        .tone(),
        Tone::Success
    );
    assert_eq!(
        CellState::Failed {
            reason: "  ".into()
        }
        .label(),
        "失败"
    );
    assert_eq!(
        CellState::Failed {
            reason: " boom ".into()
        }
        .label(),
        "失败：boom"
    );
    assert_eq!(
        CellState::Failed {
            reason: "boom".into()
        }
        .tone(),
        Tone::Danger
    );
    assert_eq!(CellState::Cancelled.tone(), Tone::Muted);
}

#[test]
fn list_numbers_from_one_and_pads_missing_states() {
    let cells = vec![cell("c1", "print(1)"), cell("c2", "")];
    let list = cell_card::build(
        &cells,
        &[CellState::Ok {
            elapsed_ms: Some(3),
        }],
    );
    assert_eq!(list.cards()[0].number, 1);
    assert_eq!(
        list.cards()[0].state,
        CellState::Ok {
            elapsed_ms: Some(3)
        }
    );
    assert_eq!(
        list.cards()[1].state,
        CellState::Idle,
        "未给执行态按未执行补齐"
    );
    assert_eq!(list.cards()[0].lang, "python");
    assert!(!list.cards()[0].exec_override, "默认继承会话执行源");
    assert_eq!(list.current().map(|card| card.id.as_str()), Some("c1"));
}

#[test]
fn list_navigation_wraps_and_counts_states() {
    let cells = vec![cell("c1", "a"), cell("c2", "b"), cell("c3", "c")];
    let mut list = cell_card::build(
        &cells,
        &[
            CellState::Failed { reason: "x".into() },
            CellState::Running,
            CellState::Failed { reason: "y".into() },
        ],
    );
    assert!(list.running_any());
    assert_eq!(list.failed_count(), 2);
    list.step(-1);
    assert_eq!(list.selected(), 2);
    list.step(1);
    assert_eq!(list.selected(), 0);
    list.select(99);
    assert_eq!(list.selected(), 2);
}

#[test]
fn output_table_caps_rows_and_columns() {
    let table_data = table(MAX_TABLE_ROWS + 4, 9, false);
    let lines = output::render(&Outcome::Table(table_data));
    assert_eq!(lines.lines()[0], "c0 | c1 | c2 | c3 | c4 | c5 | …");
    assert_eq!(lines.lines()[1], "0,0 | 0,1 | 0,2 | 0,3 | 0,4 | 0,5 | …");
    assert!(lines.truncated());
    assert!(
        lines
            .lines()
            .iter()
            .any(|line| line.contains("另有 4 行未显示"))
    );
    assert!(
        lines
            .lines()
            .iter()
            .any(|line| line.contains("另有 3 列未显示"))
    );
}

#[test]
fn output_stream_keeps_tail_and_marks_stderr() {
    let mut chunks = Vec::new();
    for i in 0..(OUTPUT_MAX_LINES + 10) {
        chunks.push(StreamChunk::new(Stream::Stdout, format!("line{i}\n")));
    }
    chunks.push(StreamChunk::new(Stream::Stderr, "Traceback\n".to_string()));
    let lines = output::render(&Outcome::Stream(chunks));
    assert!(lines.truncated());
    assert_eq!(
        lines.lines()[0],
        format!("… 前 {} 行已省略", OUTPUT_MAX_LINES + 11 - OUTPUT_MAX_LINES)
    );
    let last = lines.lines().last().map(|s| s.as_str());
    assert_eq!(last, Some("err│Traceback"), "末尾报错必须留下");
}

#[test]
fn output_empty_stream_and_table_placeholders() {
    let empty_stream = output::render(&Outcome::Stream(Vec::new()));
    assert_eq!(empty_stream.lines(), &["（无输出）".to_string()]);
    assert!(!empty_stream.truncated());

    let empty_table = output::render(&Outcome::Table(TableData::default()));
    assert_eq!(empty_table.lines(), &["（空结果）".to_string()]);
}

#[test]
fn output_rich_gives_placeholders() {
    let rich = vec![
        RichOutput::new("image/png", RichData::Bytes(vec![0; 3])),
        RichOutput::new("text/html", RichData::Text("<b>x</b>".to_string())),
        RichOutput::new("text/plain", RichData::File("tmp/a.txt".to_string())),
    ];
    let lines = output::render(&Outcome::Rich(rich));
    assert_eq!(lines.lines()[0], "[image/png] 图片");
    assert_eq!(lines.lines()[1], "[text/html] 文本 8 字符");
    assert_eq!(lines.lines()[2], "[text/plain] 文件 tmp/a.txt");
    assert!(!lines.truncated());
}

#[test]
fn output_error_and_cancel_are_tagged() {
    let lines = output::render(&Outcome::Error("  division by zero ".to_string()));
    assert_eq!(lines.lines(), &["[错误] division by zero".to_string()]);
    let blank = output::render(&Outcome::Error("  ".to_string()));
    assert_eq!(blank.lines(), &["[错误] （无错误信息）".to_string()]);
    let cancelled = output::render(&Outcome::Cancelled);
    assert_eq!(cancelled.lines(), &["[已取消]".to_string()]);
}

#[test]
fn output_truncated_table_notes_limit() {
    let lines = output::render(&Outcome::Table(table(3, 3, true)));
    assert!(lines.truncated());
    assert!(
        lines
            .lines()
            .last()
            .map(|s| s.contains("按上限截断"))
            .unwrap_or(false)
    );
}
