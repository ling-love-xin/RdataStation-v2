// 责任: 断言 M3-7 的两条判据——富输出的 MIME 择优顺序正确（含参数、同等位次、纯文本兜底），
//       历史的内容判据不含界面逻辑（标题取首行、同码去重、上限截断、空代码不记）。

use editor_model::contract::svc::HistoryEntry;
use editor_model::result::{RichData, RichOutput};

use rds_editor_runtime::history;
use rds_editor_runtime::output::{PREFERENCE, pick, pick_with_note, rank};

fn text(mime: &str, body: &str) -> RichOutput {
    RichOutput::new(mime, RichData::Text(body.to_string()))
}

fn png() -> RichOutput {
    RichOutput::new("image/png", RichData::Bytes(vec![1, 2, 3]))
}

// ---- MIME 择优 ----

#[test]
fn html_wins_over_png_and_plain_text() {
    let outputs = [
        text("text/plain", "1"),
        text("text/html", "<b>1</b>"),
        png(),
    ];
    let picked = pick(&outputs).expect("应挑出一条");
    assert_eq!(picked.mime(), "text/html");
}

#[test]
fn png_wins_over_plain_text_but_loses_to_svg() {
    let image_first = [text("text/plain", "x"), png()];
    assert_eq!(pick(&image_first).unwrap().mime(), "image/png");

    let svg_first = [png(), text("image/svg+xml", "<svg/>")];
    assert_eq!(pick(&svg_first).unwrap().mime(), "image/svg+xml");
}

#[test]
fn mime_parameters_do_not_change_the_ranking() {
    assert_eq!(rank("text/html; charset=utf-8"), rank("text/html"));
    let outputs = [
        text("text/plain", "x"),
        text("text/html; charset=utf-8", "<b/>"),
    ];
    assert_eq!(pick(&outputs).unwrap().mime(), "text/html; charset=utf-8");
}

#[test]
fn same_rank_keeps_the_first_one_from_the_kernel() {
    let outputs = [text("text/html", "first"), text("text/html", "second")];
    match pick(&outputs).unwrap().data() {
        RichData::Text(body) => assert_eq!(body, "first"),
        other => panic!("应是文本: {other:?}"),
    }
}

#[test]
fn unknown_mime_falls_back_to_a_text_payload_and_says_so() {
    // 自造 MIME 不在优先序里，但它是文本 → 仍可展示，且要标出"不是原生渲染"
    let outputs = [text("application/x-custom", "payload")];
    let (picked, native) = pick_with_note(&outputs).expect("文本兜底");
    assert_eq!(picked.mime(), "application/x-custom");
    assert!(!native, "不在优先序里就不能宣称原生渲染");

    // 全是不认识的二进制 → 挑不出来，调用方显示"无可展示输出"
    let binary_only = [RichOutput::new(
        "application/x-custom",
        RichData::Bytes(vec![7]),
    )];
    assert_eq!(pick(&binary_only), None);

    // 优先序里的任意一条都算原生
    let (_, native) = pick_with_note(&[png()]).expect("图片");
    assert!(native);
}

#[test]
fn the_preference_table_is_unique_and_ends_with_plain_text() {
    let mut seen = std::collections::BTreeSet::new();
    for mime in PREFERENCE {
        assert!(seen.insert(*mime), "优先序里有重复: {mime}");
    }
    assert_eq!(PREFERENCE.last().copied(), Some("text/plain"));
}

// ---- 历史内容判据 ----

#[test]
fn title_is_the_first_non_empty_line_without_indent() {
    assert_eq!(history::title_of("\n\n   select 1\nfrom t"), "select 1");
    assert_eq!(history::title_of("    "), "");
}

#[test]
fn title_is_cut_at_a_character_boundary() {
    let long: String = "中".repeat(history::TITLE_CHARS + 5);
    let title = history::title_of(&long);
    assert_eq!(
        title.chars().count(),
        history::TITLE_CHARS + 1,
        "截断后加一个省略号"
    );
    assert!(title.ends_with('…'));
    assert!(!title.contains('\u{fffd}'), "不许把汉字切坏");
}

#[test]
fn empty_code_is_not_recorded() {
    let (entries, wrote) = history::record(Vec::new(), "  \n ", 1, history::DEFAULT_LIMIT);
    assert!(entries.is_empty());
    assert!(!wrote);
    assert_eq!(history::entry_of("   ", 1), None);
}

#[test]
fn same_code_is_deduplicated_and_moved_to_the_front() {
    let first = history::entry_of("select 1", 100).unwrap();
    let other = history::entry_of("select 2", 200).unwrap();
    let again = history::entry_of("select 1", 300).unwrap();

    let entries = history::push(Vec::new(), first, 10);
    let entries = history::push(entries, other, 10);
    let entries = history::push(entries, again, 10);

    assert_eq!(entries.len(), 2, "同码只留一条");
    assert_eq!(entries[0].code, "select 1");
    assert_eq!(entries[0].at_ms, 300, "留最新的时间戳");
    assert_eq!(entries[1].code, "select 2");
}

#[test]
fn history_is_truncated_at_the_limit_keeping_newest() {
    let mut entries = Vec::new();
    for index in 0..(history::DEFAULT_LIMIT + 5) {
        let entry = history::entry_of(&format!("select {index}"), index as i64).unwrap();
        entries = history::push(entries, entry, history::DEFAULT_LIMIT);
    }
    assert_eq!(entries.len(), history::DEFAULT_LIMIT);
    assert_eq!(
        entries[0].code,
        format!("select {}", history::DEFAULT_LIMIT + 4),
        "最新一条在最前"
    );
    // 上限 0 也不能清空历史（按 1 处理）
    let kept = history::push(
        vec![HistoryEntry {
            title: "t".to_string(),
            code: "c".to_string(),
            at_ms: 1,
        }],
        history::entry_of("other", 2).unwrap(),
        0,
    );
    assert_eq!(kept.len(), 1);
}
