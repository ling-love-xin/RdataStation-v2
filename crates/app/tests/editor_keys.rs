//! 责任: `editor_keys` 表的自检——同一 context 下不得重复绑同一个键。
//!
//! 为什么值得有：gpui 同一 context 下重复绑同一个键是**静默覆盖**（后注册的赢），
//! 不报错、不警告，只有按下去行为不对才发现。这张表里有两组"同键不同
//! context"（`ctrl-s` / `ctrl-` 的父子层关系），正是最容易手滑写成同 context 的地方。

use rds_app::editor_keys;

#[test]
fn no_key_is_bound_twice_inside_the_same_context() {
    let pairs = editor_keys::pairs();
    let mut seen: Vec<(&str, &str)> = Vec::with_capacity(pairs.len());
    for pair in &pairs {
        if seen.contains(pair) {
            panic!("同一 context 重复绑定：{pair:?}");
        }
        seen.push(*pair);
    }
    assert_eq!(seen.len(), pairs.len());
}

#[test]
fn the_table_actually_produces_one_binding_per_row() {
    // 唯一性只在 `pairs()` 上判，这条兜住"表加了行但生成器漏了"或反过来。
    assert_eq!(editor_keys::bindings().len(), editor_keys::pairs().len());
    assert!(
        editor_keys::pairs().len() >= 40,
        "编辑器键位不该少到 {} 条",
        editor_keys::pairs().len()
    );
}

#[test]
fn the_same_key_may_serve_different_contexts() {
    // 这是设计事实，不是缺陷：网格 / 面板层比 `editor` 更深，同键按 context 深度分流。
    let pairs = editor_keys::pairs();
    let ctrl_s: Vec<&str> = pairs
        .iter()
        .filter(|(keys, _)| *keys == "ctrl-s")
        .map(|(_, context)| *context)
        .collect();
    assert_eq!(
        ctrl_s.len(),
        2,
        "`ctrl-s` 应同时服务编辑器（保存）与网格（提交）"
    );
    assert_ne!(ctrl_s[0], ctrl_s[1], "两个 context 必须不同");
}

#[test]
fn cell_jumps_are_bound_in_the_editor_context() {
    // 【C4】分析模式的跳格键：绑在 `editor` context（面板根），不是结果网格。
    // 这两条是"键盘也能跳格"的唯一入口，掉了就只剩状态栏那一颗 ghost 按钮够得着。
    let pairs = editor_keys::pairs();
    for keys in ["ctrl-alt-pagedown", "ctrl-alt-pageup"] {
        assert!(
            pairs.iter().any(|(k, c)| *k == keys && *c == "editor"),
            "缺 `{keys}`（editor context）"
        );
    }
}

#[test]
fn no_row_left_the_three_known_contexts() {
    // 边界写死在文件头：只收 editor / 结果网格 / 结果面板。多出一个 context 说明
    // 有人往这张表里塞了不属于编辑器栈的键位（应留在 `main.rs`）。
    let allowed = ["editor", "editor-result-grid", "editor-result-panel"];
    for (keys, context) in editor_keys::pairs() {
        assert!(
            allowed.contains(&context),
            "键 {keys} 落在不该管的 context {context} 上"
        );
    }
}
