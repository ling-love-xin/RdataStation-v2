// 责任: quick_open 与 widgets 的 L1 断言——分组与高亮三段、截断计数、空结果文案；省略号（尾部 /
// 路径中部，按字符）、计数文案、标签空文字不画。

use editor_model::lang::quick_open::{Candidate, Query, rank_candidates};

use rds_editor_ui::chrome::status_bar::Tone;
use rds_editor_ui::quick_open;
use rds_editor_ui::widgets::{Badge, count_label, ellipsis, ellipsis_path};

fn candidates() -> Vec<Candidate> {
    vec![
        Candidate::new("file:session.rs", "session.rs", "文件", "rust")
            .with_secondary("crates/editor/model/src")
            .with_match_text("session.rs crates/editor/model/src"),
        Candidate::new("file:mod.rs", "mod.rs", "文件", "rust")
            .with_secondary("crates/editor/ui/src"),
        Candidate::new("cmd:save", "保存", "命令", "动作"),
        Candidate::new("sym:Session", "Session", "符号", "struct"),
    ]
}

#[test]
fn panel_groups_by_first_appearance() {
    let list = candidates();
    let query = Query::parse("session");
    let results = rank_candidates(&list, &query, 50);
    let panel = quick_open::build(&results, &query);
    assert_eq!(
        panel.groups[0].name, "符号",
        "前缀档的 `Session` 排在文件之前"
    );
    assert_eq!(panel.groups.len(), 2, "命中的是符号与两个文件两个组");
    assert_eq!(panel.groups[1].name, "文件");
    assert_eq!(panel.row_count(), results.len());
    assert_eq!(panel.mode, query.mode().label());
    assert!(panel.footer().is_none(), "未截断不给计数文案");
    assert!(panel.empty_note(&query).is_none());
}

#[test]
fn row_splits_title_into_three_segments() {
    let list = candidates();
    let query = Query::parse("sess");
    let results = rank_candidates(&list, &query, 50);
    let row = quick_open::Row::of(&results.hits()[0]);
    assert_eq!(row.head, "");
    assert_eq!(row.matched, "Sess", "命中段保留原文大小写");
    assert_eq!(row.tail, "ion");
    assert!(row.is_highlighted());
    assert_eq!(row.kind, "struct");
    assert!(row.secondary.is_empty());
}

#[test]
fn unmatched_candidate_keeps_full_title() {
    let list = vec![Candidate::new("file:a.rs", "a.rs", "文件", "rust")];
    let query = Query::parse("");
    let results = rank_candidates(&list, &query, 50);
    let row = quick_open::Row::of(&results.hits()[0]);
    assert_eq!(row.head, "a.rs", "空词整串可搜但不切高亮");
    assert!(!row.is_highlighted());
}

#[test]
fn panel_footer_reports_hidden_count() {
    let list = candidates();
    let query = Query::parse("");
    let results = rank_candidates(&list, &query, 2);
    let panel = quick_open::build(&results, &query);
    assert_eq!(panel.row_count(), 2);
    assert_eq!(panel.footer().as_deref(), Some("还有 2 项未显示"));
}

#[test]
fn empty_panel_gives_two_notes() {
    let list = candidates();
    let no_match = Query::parse("zzzz");
    let results = rank_candidates(&list, &no_match, 50);
    let panel = quick_open::build(&results, &no_match);
    assert!(panel.empty);
    assert_eq!(
        panel.empty_note(&no_match).as_deref(),
        Some("没有匹配「zzzz」的条目")
    );

    let blank = Query::parse("");
    let results = rank_candidates(&Vec::new(), &blank, 50);
    let panel = quick_open::build(&results, &blank);
    assert_eq!(
        panel.empty_note(&blank).as_deref(),
        Some("输入关键字以查找文件、命令或符号")
    );
}

#[test]
fn ellipsis_counts_chars_not_bytes() {
    assert_eq!(ellipsis("查询", 5), "查询");
    assert_eq!(ellipsis("abcdef", 3), "abc…");
    assert_eq!(ellipsis("abcdef", 0), "…");
    assert_eq!(
        ellipsis("中文标题超长", 2),
        "中文…",
        "按字符截，不切半个汉字"
    );
}

#[test]
fn ellipsis_path_keeps_head_and_file_name() {
    let path = "D:\\work\\project\\src\\editor\\view\\mod.rs";
    let short = ellipsis_path(path, 60);
    assert_eq!(short, path, "放得下就原样");
    let cut = ellipsis_path(path, 30);
    assert!(cut.starts_with("D:\\work"), "开头保留：{cut}");
    assert!(cut.ends_with("…\\mod.rs"), "末段保留：{cut}");
    assert!(cut.chars().count() <= 30, "长度不超上限：{cut}");
}

#[test]
fn ellipsis_path_falls_back_when_file_name_too_long() {
    let path = "C:\\a\\very_long_file_name_that_does_not_fit.sql";
    let cut = ellipsis_path(path, 10);
    assert!(cut.ends_with('…'), "末段本身放不下就尾部省略：{cut}");
    assert!(cut.chars().count() <= 10);
    assert_eq!(ellipsis_path("single.sql", 20), "single.sql");
}

#[test]
fn count_label_text() {
    assert_eq!(count_label(0, 0), "暂无");
    assert_eq!(count_label(3, 12), "显示 3 / 共 12 项");
    assert_eq!(count_label(12, 12), "显示 12 / 共 12 项");
}

#[test]
fn badge_blank_is_not_drawn() {
    let badge = Badge::new("  ", Tone::Success);
    assert_eq!(badge.label(), None);
    let tone = Badge::new("已就绪", Tone::Success);
    assert_eq!(tone.label(), Some("已就绪"));
}
