// 责任: Quick Open 匹配纯逻辑的 L1 单测（查询解析 / 档位 / 排序稳定性 / 高亮区间 / 截断）。

use rds_editor_model::lang::quick_open::{
    Candidate, Query, QuickMode, Tier, apply_mode, match_span, rank_candidate, rank_candidates,
};

const COMMANDS: &str = "命令";

fn candidate(title: &str) -> Candidate {
    Candidate::new(format!("k:{title}"), title, "文档", "文件")
}

#[test]
fn prefix_selects_command_mode_and_only_halfwidth_counts() {
    let query = Query::parse("  >  save  ");
    assert_eq!(query.mode(), QuickMode::Command);
    assert_eq!(query.needle(), "save");

    let fullwidth = Query::parse("＞save");
    assert_eq!(
        fullwidth.mode(),
        QuickMode::All,
        "全角 ＞ 是普通词，避免输入法误触发"
    );
    assert_eq!(fullwidth.needle(), "＞save");

    let plain = Query::parse("订单");
    assert_eq!(plain.mode(), QuickMode::All);
    assert_eq!(plain.needle(), "订单");
}

#[test]
fn empty_query_lists_everything_and_needs_no_backend_search_in_command_mode() {
    let query = Query::parse("");
    assert!(query.is_empty());
    assert!(!query.is_active());
    assert!(QuickMode::All.needs_backend_search());
    assert!(!QuickMode::Command.needs_backend_search());
}

#[test]
fn tiers_are_ordered_exact_prefix_wordstart_substring() {
    let needle = "items";
    let exact = candidate("items");
    let prefix = candidate("items_backup");
    let word_start = candidate("order_items");
    let substring = candidate("myitemsx");

    let results = rank_candidates(
        &[
            substring.clone(),
            word_start.clone(),
            prefix.clone(),
            exact.clone(),
        ],
        &Query::parse(needle),
        0,
    );
    let tiers: Vec<Tier> = results.hits().iter().map(|hit| hit.tier()).collect();
    assert_eq!(
        tiers,
        vec![Tier::Exact, Tier::Prefix, Tier::WordStart, Tier::Substring]
    );

    assert_eq!(
        rank_candidate(&candidate("orderItems"), needle).map(|r| r.tier()),
        Some(Tier::WordStart),
        "小驼峰边界也算词首"
    );
    assert_eq!(
        rank_candidate(&substring, needle).map(|r| r.tier()),
        Some(Tier::Substring)
    );
}

#[test]
fn exact_comparison_ignores_ascii_case() {
    let rank = rank_candidate(&candidate("SAVE"), "save").expect("命中");
    assert_eq!(rank.tier(), Tier::Exact);
    assert_eq!(rank.span(), (0, 4), "区间按原文定位，长度与词相同");
}

#[test]
fn alias_matches_but_single_char_alias_is_noise() {
    let save = Candidate::new("editor.save", "保存", COMMANDS, "命令").with_match_text("save 存盘");
    assert_eq!(
        rank_candidate(&save, "save").map(|r| r.tier()),
        Some(Tier::Prefix),
        "别名命中（title 里没有 save，别名以 save 开头就算前缀档）"
    );
    assert!(
        rank_candidate(&save, "s").is_none(),
        "单字符搜别名是噪声：title 不含 s、别名不参与"
    );
    assert_eq!(
        rank_candidate(&candidate("s"), "s").map(|r| r.tier()),
        Some(Tier::Exact),
        "单字符搜展示名仍然有效（本地源）"
    );
}

#[test]
fn title_wins_when_alias_would_outrank_it() {
    let command = Candidate::new("editor.settings", "打开设置", COMMANDS, "命令")
        .with_match_text("打开设置 settings preferences");
    let rank = rank_candidate(&command, "打开设置").expect("命中");
    assert_eq!(rank.tier(), Tier::Exact, "输入完整展示名必须仍是精确命中");
}

#[test]
fn hidden_needle_lowercases_only_for_search_not_highlight() {
    // title 比折叠串短时（全角/特殊 Unicode）放弃精确定位，退化为整串可搜不高亮
    let title = "İstanbul";
    assert_eq!(match_span(title, "stanbul"), Some((0, 0)));
    assert_eq!(match_span(title, "xyz"), None);
}

#[test]
fn byte_spans_are_correct_for_chinese_titles() {
    let title = "保存全部文档";
    let span = match_span(title, "全部").expect("命中");
    assert_eq!(&title[span.0..span.1], "全部");
    assert_eq!(span, (6, 12));
}

#[test]
fn empty_needle_highlights_nothing() {
    let rank = rank_candidate(&candidate("任意"), "").expect("空词命中");
    assert_eq!(rank.span(), (0, 0));
    assert_eq!(rank.tier(), Tier::Substring);
}

#[test]
fn ordering_is_a_total_order_and_stable_across_runs() {
    let rows = vec![
        candidate("b_tail"),
        candidate("a_tail"),
        candidate("tail_longer_name"),
        candidate("tail"),
    ];
    let first = rank_candidates(&rows, &Query::parse("tail"), 0);
    let second = rank_candidates(
        &rows.iter().rev().cloned().collect::<Vec<_>>(),
        &Query::parse("tail"),
        0,
    );
    let keys_first: Vec<&str> = first.hits().iter().map(|hit| hit.key()).collect();
    let keys_second: Vec<&str> = second.hits().iter().map(|hit| hit.key()).collect();
    assert_eq!(keys_first, keys_second, "输入顺序不同、结果顺序必须一致");
    assert_eq!(
        keys_first.first().copied(),
        Some("k:tail"),
        "同档内短标题优先"
    );
}

#[test]
fn earlier_span_wins_inside_the_same_tier() {
    let needle = "id";
    let early = candidate("id_extra_long_name");
    let late = candidate("xyz_id");
    let results = rank_candidates(&[late.clone(), early.clone()], &Query::parse(needle), 0);
    let keys: Vec<&str> = results.hits().iter().map(|hit| hit.key()).collect();
    assert_eq!(
        keys,
        vec!["k:id_extra_long_name", "k:xyz_id"],
        "前缀档压过子串档"
    );
}

#[test]
fn weight_puts_recent_items_first() {
    let recent = candidate("zzz_recent").with_weight(-1);
    let plain = candidate("aaa_plain");
    let results = rank_candidates(&[plain, recent], &Query::parse(""), 0);
    assert_eq!(results.hits()[0].key(), "k:zzz_recent");
}

#[test]
fn limit_truncates_and_reports_the_rest() {
    let rows = vec![candidate("a"), candidate("b"), candidate("c")];
    let results = rank_candidates(&rows, &Query::parse(""), 2);
    assert_eq!(results.len(), 2);
    assert_eq!(results.hidden(), 1);
    assert_eq!(results.hits()[0].key(), "k:a", "同档同长按标题字典序");

    let open = rank_candidates(&rows, &Query::parse("c"), 0);
    assert_eq!(open.len(), 1);
    assert_eq!(open.hidden(), 0, "limit=0 不限，也不报截断");
}

#[test]
fn command_mode_keeps_only_the_command_group() {
    let command = Candidate::new("editor.save", "保存", COMMANDS, "命令");
    let document = Candidate::new("doc:1", "订单.sql", "文档", "文件");
    let all = vec![command.clone(), document.clone()];

    assert_eq!(
        apply_mode(&all, &Query::parse(">保存"), COMMANDS).len(),
        1,
        "命令档过滤掉文档"
    );
    assert_eq!(
        apply_mode(&all, &Query::parse("保存"), COMMANDS).len(),
        2,
        "全部档不过滤"
    );
}
