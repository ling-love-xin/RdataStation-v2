//! 只读渲染边界守卫（2026-12-10 刀57，建议 4）。
//!
//! `render_*` 一律挂在 `impl<'a> ScratchpadChrome<'a>` 上，只持 `&ScratchpadView`；
//! 于是「渲染期改状态」在编译期就不可达（`&mut self` 动作方法拿不到接收者）。
//!
//! 这个用例把边界钉成可回归的事实：源码里任何 `fn render_*` 都不许带 `&mut self`，
//! 且六个渲染文件都必须真的挂着 `ScratchpadChrome`。用 `include_str!` 在编译期
//! 读源码，不依赖工作目录、也不需要跑起来的窗口。

/// 渲染文件 → 源码（编译期内联，路径相对本文件）。
const CHROME_SOURCES: &[(&str, &str)] = &[
    ("chrome.rs", include_str!("../chrome.rs")),
    ("chrome_header.rs", include_str!("../chrome_header.rs")),
    ("chrome_search.rs", include_str!("../chrome_search.rs")),
    ("chrome_tree.rs", include_str!("../chrome_tree.rs")),
    (
        "chrome_refs_trash.rs",
        include_str!("../chrome_refs_trash.rs"),
    ),
    ("chrome_dialogs.rs", include_str!("../chrome_dialogs.rs")),
    ("rows.rs", include_str!("../rows.rs")),
];

/// 找出所有带 `&mut self` 的 `fn render_*`（返回 「函数名 @ 行号」）。
///
/// 唯一豁免是视图侧入口壳 `render_scratchpad`：它必须先做两件 render 期副作用
/// （首帧触发加载、懒建输入框）再交出渲染，所以必须持 `&mut self`；它自己不出元素结构。
fn render_fns_taking_mut(src: &str) -> Vec<String> {
    const ALLOWED: &[&str] = &["render_scratchpad"];
    let mut hits = Vec::new();
    let mut offset = 0usize;
    while let Some(pos) = src[offset..].find("fn render_") {
        let start = offset + pos;
        // 参数区到 `->`（或下一个 `{`）为止：足够覆盖签名，不会误扫进函数体。
        let rest = &src[start..];
        let end = rest
            .find("->")
            .or_else(|| rest.find('{'))
            .unwrap_or(rest.len());
        let signature = &rest[..end];
        let name: String = rest[3..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if signature.contains("&mut self") && !ALLOWED.contains(&name.as_str()) {
            let line = src[..start].matches('\n').count() + 1;
            hits.push(format!("{name} @ {line}"));
        }
        offset = start + 3;
    }
    hits
}

#[test]
fn render_fns_never_take_mut_self() {
    let mut offenders = Vec::new();
    for (file, src) in CHROME_SOURCES {
        for hit in render_fns_taking_mut(src) {
            offenders.push(format!("{file}: {hit}"));
        }
    }
    assert!(
        offenders.is_empty(),
        "渲染函数必须挂在 ScratchpadChrome(&self) 上，禁止 `&mut self`：\n{}",
        offenders.join("\n")
    );
}

#[test]
fn all_chrome_files_carry_the_read_only_boundary() {
    let missing: Vec<&str> = CHROME_SOURCES
        .iter()
        .filter(|(_, src)| !src.contains("ScratchpadChrome"))
        .map(|(file, _)| *file)
        .collect();
    assert!(
        missing.is_empty(),
        "这些渲染文件没挂到只读边界上：{missing:?}"
    );
}

/// 入口壳只有一份，且必须把渲染交给只读边界——否则守卫可被「再开一个壳」绕过。
#[test]
fn view_side_shell_delegates_to_the_boundary() {
    let chrome = CHROME_SOURCES[0].1;
    assert_eq!(
        chrome.matches("fn render_scratchpad(").count(),
        1,
        "`render_scratchpad` 入口壳应当只有一个"
    );
    assert!(
        chrome.contains("ScratchpadChrome::new(self).render_body(window, cx)"),
        "入口壳必须委派给 `ScratchpadChrome::new(self).render_body(...)`"
    );
}
