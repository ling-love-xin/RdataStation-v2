// 责任: 弹层内容模型的断言——补全的过滤/排序/去重/截断与选中，hover 的围栏解析与摘要，
// 签名的参数区间与高亮，诊断的规范化/装配/摘要。
//
// 断言口径: 只测纯数据。真正的浮层绘制（补全菜单 / hover 卡片 / 签名条）要等宿主把数据交给
// 内核的 provider 接缝（M5 `app/editor_adapter`）与有窗口的 L3（M4-12），本文件不假装它们已通。

use editor_model::contract::lsp::{
    CompletionItem as ModelItem, CompletionKind, LspPosition, Signature, SignatureHelp,
};
use rds_editor_ui::body::completion::{build, Match, MAX_ITEMS};
use rds_editor_ui::body::decorations::{
    Decorations, DiagnosticLevel, Kind, Layer, OutOfOrder, ORDER,
};
use rds_editor_ui::body::diagnostics::{at, normalize, offset_of, summary, to_decorations, Diag};
use rds_editor_ui::body::hover::{from_markdown, Block, HOVER_MAX_BYTES};
use rds_editor_ui::body::signature::{from_help, SignatureView};

fn item(label: &str, insert: &str, kind: CompletionKind) -> ModelItem {
    ModelItem::new(label, "", insert, kind)
}

// ---------------------------------------------------------------- 补全

#[test]
fn completion_orders_by_match_quality_then_kind() {
    let items = vec![
        item("select_col", "select_col", CompletionKind::Other),
        item("col", "col", CompletionKind::Column),
        item("column_x", "column_x", CompletionKind::Column),
        item("mycolumn", "mycolumn", CompletionKind::Column),
    ];
    let view = build(&items, "col");
    let labels: Vec<&str> = view.items().iter().map(|item| item.label.as_str()).collect();
    assert_eq!(labels[0], "col", "完全相同排最前");
    assert_eq!(labels[1], "column_x", "同为前缀时列名优先");
    assert_eq!(labels[2], "mycolumn", "包含在后");
    assert_eq!(labels[3], "select_col", "散落最后");
    assert_eq!(view.items()[0].matched, Match::Exact);
}

#[test]
fn completion_dedupes_same_label_and_insert_text() {
    let items = vec![
        item("id", "id", CompletionKind::Column),
        item("id", "id", CompletionKind::Column),
        item("id", "t.id", CompletionKind::Column),
    ];
    let view = build(&items, "id");
    assert_eq!(view.items().len(), 2, "同插入文本去重，不同插入文本保留");
}

#[test]
fn completion_drops_unusable_items() {
    let items = vec![
        item("", "x", CompletionKind::Keyword),
        item("y", "", CompletionKind::Keyword),
        item("z", "z", CompletionKind::Keyword),
    ];
    let view = build(&items, "");
    assert_eq!(view.items().len(), 1);
    assert_eq!(view.current().map(|item| item.label.as_str()), Some("z"));
}

#[test]
fn completion_caps_the_list_and_reports_incomplete() {
    let items: Vec<ModelItem> = (0..20)
        .map(|index| item(&format!("c{index:02}"), &format!("c{index:02}"), CompletionKind::Column))
        .collect();
    let view = build(&items, "");
    assert_eq!(view.items().len(), MAX_ITEMS);
    assert!(view.is_incomplete(), "超出上限要透出 incomplete");
    let exact = build(&items[..3], "");
    assert!(!exact.is_incomplete());
}

#[test]
fn completion_selection_wraps_and_clamps() {
    let items = vec![
        item("a", "a", CompletionKind::Column),
        item("b", "b", CompletionKind::Column),
        item("c", "c", CompletionKind::Column),
    ];
    let mut view = build(&items, "");
    assert_eq!(view.selected(), 0);
    view.prev();
    assert_eq!(view.selected(), 2, "上一个从 0 绕到末尾");
    view.next();
    assert_eq!(view.selected(), 0);
    view.select(99);
    assert_eq!(view.selected(), 2, "越界夹到末尾");
    assert_eq!(view.insert_text(), Some("c"));
}

#[test]
fn empty_completion_view_has_no_current_item() {
    let view = build(&[], "x");
    assert!(view.is_empty());
    assert_eq!(view.current(), None);
    assert_eq!(view.insert_text(), None);
}

// ---------------------------------------------------------------- hover

#[test]
fn hover_splits_fenced_code_from_text() {
    let markdown = "`concat` 拼接两个值。\n\n```sql\nSELECT concat(a, b);\n```\n";
    let content = from_markdown(markdown);
    assert_eq!(content.blocks().len(), 2);
    assert!(matches!(content.blocks()[0], Block::Text(_)));
    match &content.blocks()[1] {
        Block::Code { lang, body } => {
            assert_eq!(lang.as_deref(), Some("sql"));
            assert!(body.contains("concat(a, b)"));
        }
        other => panic!("期望代码块，实际 {other:?}"),
    }
    assert_eq!(content.summary().as_deref(), Some("`concat` 拼接两个值。"));
}

#[test]
fn hover_without_fence_is_one_text_block() {
    let content = from_markdown("第一行\n第二行");
    assert_eq!(content.blocks().len(), 1);
    assert_eq!(content.summary().as_deref(), Some("第一行"));
    assert!(!content.is_empty());
}

#[test]
fn hover_caps_total_bytes_and_marks_truncation() {
    let long = "x".repeat(HOVER_MAX_BYTES + 100);
    let content = from_markdown(&long);
    assert!(content.truncated(), "超上限必须标记截断");
    assert!(content.summary().is_some());
}

#[test]
fn hover_summary_clips_long_lines() {
    let content = from_markdown(&"字".repeat(200));
    let summary = content.summary().expect("有内容就有摘要");
    assert_eq!(summary.chars().count(), 81, "80 个字符 + 省略号");
    assert!(summary.ends_with('…'));
}

#[test]
fn empty_hover_markdown_stays_empty() {
    let content = from_markdown("   \n\n");
    assert!(content.is_empty());
    assert_eq!(content.summary(), None);
}

// ---------------------------------------------------------------- 签名

fn signature(label: &str, params: &[&str]) -> Signature {
    Signature {
        label: label.to_string(),
        params: params.iter().map(|param| param.to_string()).collect(),
        documentation: String::new(),
    }
}

#[test]
fn signature_segments_land_on_the_real_parameters() {
    let view = SignatureView::new(&signature("concat(a TEXT, b TEXT)", &["a TEXT", "b TEXT"]), 1);
    assert_eq!(view.segments.len(), 2);
    let active = view.segments.iter().find(|segment| segment.index == 1).expect("有第二个参数");
    assert!(active.contains(active.start));
    assert!(!view.is_active_at(view.segments[0].start), "第一个参数不是当前高亮");
    assert_eq!(view.active_text().map(|text| text.trim()), Some("b TEXT"));
}

#[test]
fn signature_out_of_range_active_lights_nothing() {
    let view = SignatureView::new(&signature("f(a, b)", &["a", "b"]), 9);
    assert_eq!(view.active, None, "越界不猜");
    assert!(!view.is_active_at(2));
    assert_eq!(view.active_text(), None);
}

#[test]
fn signature_skips_parameters_not_present_in_label() {
    // 服务端给的参数名在标签里找不到（例如标签只给类型）→ 该参数没有区间，不硬塞
    let view = SignatureView::new(&signature("f(INT, TEXT)", &["first", "second"]), 0);
    assert!(view.segments.is_empty());
    assert_eq!(view.active, Some(0), "下标本身仍在范围内");
}

#[test]
fn signature_help_filters_blank_and_clamps_active() {
    let help = SignatureHelp {
        signatures: vec![
            signature("   ", &[]),
            signature("f(a)", &["a"]),
            signature("g(b)", &["b"]),
        ],
        active_signature: 9,
        active_param: 0,
    };
    let view = from_help(&help);
    assert_eq!(view.views().len(), 2, "空白标签的候选被过滤");
    assert_eq!(view.active_signature(), 0, "越界下标退回 0");
    assert!(view.current().is_some());
    let mut view = view;
    view.next();
    assert_eq!(view.active_signature(), 1);
    view.shift_param(3);
    assert_eq!(view.current().and_then(|current| current.active), Some(0), "参数下标夹住");
}

// ---------------------------------------------------------------- 诊断

fn diag(start: usize, end: usize, level: DiagnosticLevel, message: &str) -> Diag {
    Diag::new(start, end, level, message)
}

#[test]
fn diagnostics_normalize_clamps_and_orders() {
    let text_len = 10;
    let items = vec![
        diag(5, 3, DiagnosticLevel::Warning, "倒序区间"),
        diag(20, 30, DiagnosticLevel::Error, "越界"),
        diag(1, 2, DiagnosticLevel::Hint, "  "),
        diag(1, 2, DiagnosticLevel::Error, "真问题"),
    ];
    let out = normalize(items, text_len);
    assert_eq!(out.len(), 3, "空白文案被丢弃");
    assert_eq!((out[0].start, out[0].end), (1, 2));
    assert_eq!(out[0].level, DiagnosticLevel::Error, "同区间错误优先");
    assert_eq!((out[1].start, out[1].end), (3, 5), "倒序区间被交换");
    assert_eq!(out[2].start, 10, "越界夹到文本长度");
    assert_eq!(out[2].end, 10, "两端都夹住（零宽）");
}

#[test]
fn diagnostics_dedupe_identical_and_keep_other_sources() {
    let items = vec![
        diag(0, 1, DiagnosticLevel::Error, "x"),
        diag(0, 1, DiagnosticLevel::Error, "x"),
        diag(0, 1, DiagnosticLevel::Error, "y"),
    ];
    let out = normalize(items, 5);
    assert_eq!(out.len(), 2);
}

#[test]
fn diagnostics_install_into_the_diagnostics_layer_only() {
    let items = normalize(vec![diag(0, 2, DiagnosticLevel::Error, "x")], 5);
    let mut decorations = Decorations::new();
    let pushed = to_decorations(&items, &mut decorations).expect("空集合可以装诊断");
    assert_eq!(pushed, 1);
    assert_eq!(decorations.layers_present(), vec![Layer::Diagnostics]);
    match &decorations.compose()[0].kind {
        Kind::Diagnostic { level, message } => {
            assert_eq!(*level, DiagnosticLevel::Error);
            assert_eq!(message, "x");
        }
        other => panic!("期望诊断装饰，实际 {other:?}"),
    }

    let mut late = Decorations::new();
    late.push(rds_editor_ui::body::decorations::Decoration {
        layer: Layer::Dirty,
        start: 0,
        end: 1,
        kind: Kind::Dirty,
    })
    .expect("脏区可以单独装");
    let error = to_decorations(&items, &mut late).expect_err("诊断不能压在脏区之后");
    assert_eq!(error, OutOfOrder { last: Layer::Dirty, pushed: Layer::Diagnostics });
    assert_eq!(ORDER.len(), 5);
}

#[test]
fn diagnostics_summary_counts_by_level() {
    let items = vec![
        diag(0, 1, DiagnosticLevel::Error, "e1"),
        diag(1, 2, DiagnosticLevel::Error, "e2"),
        diag(2, 3, DiagnosticLevel::Warning, "w"),
        diag(3, 4, DiagnosticLevel::Info, "i"),
        diag(4, 5, DiagnosticLevel::Hint, "h"),
    ];
    let items = normalize(items, 10);
    let totals = summary(&items);
    assert_eq!((totals.errors, totals.warnings, totals.others, totals.total()), (2, 1, 2, 5));
    assert_eq!(
        totals.label().as_deref(),
        Some("2 个错误 · 1 个警告 · 2 条提示")
    );
    assert_eq!(summary(&[]).label(), None, "没有问题时不出文案");
}

#[test]
fn diagnostics_at_offset_prefers_the_heaviest() {
    let items = normalize(
        vec![
            diag(2, 8, DiagnosticLevel::Warning, "w"),
            diag(4, 6, DiagnosticLevel::Error, "e"),
            diag(9, 9, DiagnosticLevel::Hint, "point"),
        ],
        12,
    );
    assert_eq!(at(&items, 5).map(|item| item.message.as_str()), Some("e"));
    assert_eq!(at(&items, 2).map(|item| item.message.as_str()), Some("w"));
    assert_eq!(at(&items, 9).map(|item| item.message.as_str()), Some("point"));
    assert_eq!(at(&items, 20), None, "超出所有区间");
}

#[test]
fn diagnostics_offset_of_maps_line_and_character() {
    let text = "SELECT 1;\nSELECT 22;\n";
    assert_eq!(offset_of(text, LspPosition::new(0, 0)), 0);
    assert_eq!(offset_of(text, LspPosition::new(1, 0)), 10);
    assert_eq!(offset_of(text, LspPosition::new(1, 4)), 14);
    assert_eq!(offset_of(text, LspPosition::new(9, 0)), text.len(), "行越界给文末");
    assert_eq!(offset_of(text, LspPosition::new(0, 99)), 9, "列越界夹到行尾");
}
