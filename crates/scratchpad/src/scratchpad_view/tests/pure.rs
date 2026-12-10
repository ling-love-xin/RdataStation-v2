//! 面板内的纯函数语义（排序 / 压平 / 模板后缀 / 请求消费 / 搜索结果映射）。
//!
//! 窗口级交互（真点击、真轮询）不在这一层，见 `scratchpad-user-guide.md` §9 验收清单。

use super::super::{
    DiffLineKind, ScratchpadSearchMode, ScratchpadSearchView,
    ScratchpadSort, ScratchpadTemplate, archive_targets, flatten_scratchpad,
    join_scratchpad_rel, scratchpad_apply_template_ext, scratchpad_diff_marker,
    scratchpad_entry_matches, scratchpad_paste_target_of, scratchpad_shows_dirty_dot,
    scratchpad_size_label, scratchpad_sort_entries, scratchpad_split_name,
    search_view_from_payload,
};
use super::support::{file, folder};
use crate::jobs::SearchPayload;
use std::collections::{HashMap, HashSet};

/// 归档点多选（与行右键「移动到分组」同口径）：点在选中的行上且选了多条 → 整个选择集。
#[test]
fn archive_targets_takes_the_whole_selection_only_when_clicked_row_is_selected() {
    let mut selected = HashSet::new();
    selected.insert("/p/b.sql".to_string());
    selected.insert("/p/a.sql".to_string());
    // 点在选中的行上：整个选择集，且排序（同一批两次点出来的顺序一致）。
    assert_eq!(
        archive_targets("/p/a.sql", &selected),
        vec!["/p/a.sql".to_string(), "/p/b.sql".to_string()]
    );
    // 点在没选中的行上：只有这一条（多选不替用户决定"顺带归档别的"）。
    assert_eq!(
        archive_targets("/p/c.sql", &selected),
        vec!["/p/c.sql".to_string()]
    );
    // 只选了一条：就是这一条。
    let mut single = HashSet::new();
    single.insert("/p/a.sql".to_string());
    assert_eq!(
        archive_targets("/p/a.sql", &single),
        vec!["/p/a.sql".to_string()]
    );
}

/// 粘贴落点（2026-11-28 接线时定的语义）：文件夹 → 自身；文件 → 父目录；
/// 根级文件 → 模块根（空串）。这三个分支决定「粘到哪」，不能靠 UI 手点验证。
#[test]
fn paste_target_puts_files_beside_them_and_folders_inside_them() {
    assert_eq!(scratchpad_paste_target_of("notes", true), "notes");
    assert_eq!(scratchpad_paste_target_of("notes/deep", true), "notes/deep");
    assert_eq!(scratchpad_paste_target_of("notes/a.sql", false), "notes");
    assert_eq!(
        scratchpad_paste_target_of("notes/deep/b.sql", false),
        "notes/deep"
    );
    assert_eq!(
        scratchpad_paste_target_of("root.sql", false),
        "",
        "根级文件没有父目录 → 落到模块根（jobs::Paste 用空串表示）"
    );
}

#[test]
fn diff_markers_follow_unified_diff() {
    assert_eq!(scratchpad_diff_marker(DiffLineKind::Added), "+");
    assert_eq!(scratchpad_diff_marker(DiffLineKind::Removed), "-");
    assert_eq!(
        scratchpad_diff_marker(DiffLineKind::Unchanged),
        " ",
        "未变行占位一个空格，左侧行号列不会错位"
    );
}

#[test]
fn dirty_dot_marks_dirty_files_only() {
    let mut dirty = HashSet::new();
    dirty.insert("/p/a.sql".to_string());

    assert!(
        scratchpad_shows_dirty_dot(&dirty, &file("a.sql", 1, "0")),
        "编辑器里改过的文件要打点"
    );
    assert!(
        !scratchpad_shows_dirty_dot(&dirty, &file("b.sql", 1, "0")),
        "没改过的文件不打点"
    );
    assert!(
        !scratchpad_shows_dirty_dot(&dirty, &folder("a.sql", "0", None)),
        "文件夹不画脏点（即使路径命中）"
    );
    assert!(
        !scratchpad_shows_dirty_dot(&HashSet::new(), &file("a.sql", 1, "0")),
        "没有脏文档时谁都不打点"
    );
}

#[test]
fn template_suffix_rules() {
    // 去模板后只剩空白模板：不补后缀也不剥后缀。
    assert_eq!(
        scratchpad_apply_template_ext("note", ScratchpadTemplate::Blank),
        "note"
    );
    // 用户自写的后缀：尊重不动（模板后缀表已清空，.sql/.md 不再被当作“模板补的”剥掉）。
    assert_eq!(
        scratchpad_apply_template_ext("note.txt", ScratchpadTemplate::Blank),
        "note.txt"
    );
    assert_eq!(
        scratchpad_apply_template_ext("note.sql", ScratchpadTemplate::Blank),
        "note.sql"
    );
    assert_eq!(
        scratchpad_apply_template_ext("note.md", ScratchpadTemplate::Blank),
        "note.md"
    );
}

#[test]
fn name_split_and_relative_join() {
    assert_eq!(
        scratchpad_split_name("a.sql"),
        ("a".to_string(), ".sql".to_string())
    );
    // 前导点的隐藏名不当作后缀（面板不展示隐藏项，但函数本身应一致）。
    assert_eq!(
        scratchpad_split_name(".env"),
        (".env".to_string(), String::new())
    );
    assert_eq!(join_scratchpad_rel("", "a.sql"), "a.sql");
    assert_eq!(join_scratchpad_rel("dir/", "a.sql"), "dir/a.sql");
}

#[test]
fn sort_keeps_folders_first_and_follows_direction() {
    let mut rows = vec![
        file("b.sql", 200, "2026-01-02T00:00:00Z"),
        folder("dir", "2026-01-03T00:00:00Z", None),
        file("a.sql", 100, "2026-01-04T00:00:00Z"),
    ];
    scratchpad_sort_entries(&mut rows, ScratchpadSort::Name, false);
    let names: Vec<&str> = rows.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["dir", "a.sql", "b.sql"],
        "文件夹恒在前，其余按名称升序"
    );

    scratchpad_sort_entries(&mut rows, ScratchpadSort::Size, true);
    let names: Vec<&str> = rows.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["dir", "b.sql", "a.sql"],
        "大小降序（文件夹仍在前）"
    );
}

#[test]
fn flatten_respects_expand_and_filter() {
    let tree = vec![folder(
        "dir",
        "t",
        Some(vec![file("a.sql", 1, "t"), file("b.csv", 2, "t")]),
    )];
    let loaded = HashMap::new();

    // 未展开：只出行本身。
    let mut out = Vec::new();
    flatten_scratchpad(
        &tree,
        0,
        &HashSet::new(),
        &loaded,
        ScratchpadSort::Name,
        false,
        "",
        ScratchpadSearchMode::Name,
        false,
        false,
        // 无标签筛选（测试用例都走树形语义；标签维度由 primitives.rs 单测覆盖）。
        None,
        None,
        &HashMap::new(),
        &mut out,
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].0, 0, "根层级缩进为 0");

    // 展开：子项深度 +1。
    let mut expanded = HashSet::new();
    expanded.insert("/p/dir".to_string());
    let mut out = Vec::new();
    flatten_scratchpad(
        &tree,
        0,
        &expanded,
        &loaded,
        ScratchpadSort::Name,
        false,
        "",
        ScratchpadSearchMode::Name,
        false,
        false,
        // 无标签筛选（测试用例都走树形语义；标签维度由 primitives.rs 单测覆盖）。
        None,
        None,
        &HashMap::new(),
        &mut out,
    );
    assert_eq!(out.len(), 3);
    assert_eq!(out[1].0, 1);

    // 过滤命中子项：父目录保留（且强制展开），命中项在内。
    let mut out = Vec::new();
    flatten_scratchpad(
        &tree,
        0,
        &HashSet::new(),
        &loaded,
        ScratchpadSort::Name,
        false,
        "b.csv",
        ScratchpadSearchMode::Name,
        false,
        false,
        // 无标签筛选（测试用例都走树形语义；标签维度由 primitives.rs 单测覆盖）。
        None,
        None,
        &HashMap::new(),
        &mut out,
    );
    let names: Vec<&str> = out.iter().map(|(_, e)| e.name.as_str()).collect();
    assert_eq!(names, vec!["dir", "b.csv"]);
}

#[test]
fn entry_matches_self_or_loaded_subtree() {
    let mut loaded = HashMap::new();
    loaded.insert("/p/dir".to_string(), vec![file("deep.csv", 1, "t")]);
    let dir = folder("dir", "t", None);

    assert!(
        scratchpad_entry_matches(&dir, "", ScratchpadSearchMode::Name, false, false, &loaded),
        "空过滤全通过"
    );
    assert!(
        scratchpad_entry_matches(
            &dir,
            "di",
            ScratchpadSearchMode::Name,
            false,
            false,
            &loaded
        ),
        "自身命中"
    );
    assert!(
        scratchpad_entry_matches(
            &dir,
            "deep",
            ScratchpadSearchMode::Name,
            false,
            false,
            &loaded
        ),
        "懒加载子树命中"
    );
    assert!(!scratchpad_entry_matches(
        &dir,
        "nope",
        ScratchpadSearchMode::Name,
        false,
        false,
        &loaded
    ));
}

#[test]
fn size_label_uses_readable_units() {
    assert_eq!(scratchpad_size_label(512), "512 B");
    assert_eq!(scratchpad_size_label(2048), "2.0 KB");
    assert_eq!(scratchpad_size_label(3 * 1024 * 1024), "3.0 MB");
}

#[test]
fn search_payload_maps_into_view() {
    let payload = SearchPayload {
        scanned: 4,
        truncated: true,
        matches: vec![crate::SearchMatch {
            file: "a.sql".to_string(),
            line_number: 7,
            line_content: "select id".to_string(),
            before_context: vec!["before".to_string()],
            after_context: vec!["after".to_string()],
            match_spans: vec![(7, 9)],
        }],
        replaced: None,
        skipped: 0,
    };
    let view: ScratchpadSearchView =
        search_view_from_payload("id".to_string(), true, false, payload);
    assert_eq!(view.query, "id");
    assert!(view.is_regex && !view.case_sensitive);
    assert_eq!(view.scanned, 4);
    assert!(view.truncated);
    assert_eq!(view.hits.len(), 1);
    // 命中区间与上下文逐字段带过来（高亮靠它们渲染）。
    assert_eq!(view.hits[0].spans, vec![(7, 9)]);
    assert_eq!(view.hits[0].line, 7);
    assert_eq!(view.hits[0].before, vec!["before".to_string()]);
    assert_eq!(view.hits[0].after, vec!["after".to_string()]);
}

// ===== K10（2026-10-09）：面板层窗口级自动化测试 =====
//
// 此前窗口级交互（点击 / 轮询）靠人工验收；按架构 §11「窗口测试走宿主入口」，
// 这里用 gpui 测试窗口 + 最小宿主（`TestHost`）把「渲染 / 选中 / 打开端口 /
// 只读拒绝」变成可回归的自动化断言。交互走真动作方法（`pub(super)`），不模拟点击。
// 不使用 `use gpui_kit::*` 通配导入（会把 `test` 属性宏带入作用域，见 editor 同款注释）。



