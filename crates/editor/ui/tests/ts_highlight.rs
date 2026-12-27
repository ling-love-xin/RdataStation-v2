// 责任: 非 SQL 语言 tree-sitter 着色的验收入口（不跑窗口：`sync_text` 与 `styles` 都是纯逻辑）
//
// 四条断言对应刀 1 的四个承诺：
//   1. 样式区间"有序、不重叠、完整覆盖"（内核契约；`fill_runs` 在 ui 侧统一收口）；
//   2. 重叠区间只让位不重复（内核要求不重叠）；
//   3. Python 源码真的被 tree-sitter 认出来（有关键字 / 函数名着色，不是 inert 空跑）；
//   4. 没有 grammar 的语言退化成纯文本，不 panic（`SyntaxHighlighter` 内部回退 `text`）。

use std::ops::Range;
use std::sync::Mutex;

use gpui_kit::base::input::{HighlightStyleResolver, InputHighlighter};
use gpui_kit::component::input::Rope;
// 不通配导入：`gpui_kit::*` 会把 `gpui::test` 属性宏带进来，与内置 `#[test]` 互相展开到递归上限
use gpui_kit::{HighlightStyle, hsla};
use rds_editor_ui::body::{TreeSitterHighlighter, fill_runs};

/// 记录被问到的词汇名，并给一个"看得见"的样式（颜色非空 = 这一段真被上色）
#[derive(Default)]
struct Probe {
    names: Mutex<Vec<String>>,
}

impl HighlightStyleResolver for Probe {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        self.names.lock().unwrap().push(name.to_owned());
        Some(HighlightStyle {
            color: Some(hsla(0.0, 1.0, 0.5, 1.0)),
            ..Default::default()
        })
    }
}

/// 内核契约：有序、不重叠、首尾相接、覆盖满 `range`
fn assert_covers(runs: &[(Range<usize>, HighlightStyle)], range: Range<usize>) {
    let mut cursor = range.start;
    for (span, _) in runs {
        assert_eq!(span.start, cursor, "区间必须首尾相接、按序推进");
        assert!(span.end > span.start, "空区间不算覆盖");
        cursor = span.end;
    }
    assert_eq!(cursor, range.end, "必须覆盖到 range.end");
}

#[test]
fn fill_runs_pads_gaps_and_keeps_styles() {
    let runs = vec![(
        3..5,
        HighlightStyle {
            color: Some(hsla(0.0, 1.0, 0.5, 1.0)),
            ..Default::default()
        },
    )];
    let out = fill_runs(runs, &(0..10));
    assert_covers(&out, 0..10);
    assert_eq!(out.len(), 3, "前后两段空洞都要补默认样式");
    assert!(out[0].1.color.is_none(), "补出来的空洞是默认样式");
    assert!(out[1].1.color.is_some(), "中间的原始区间要保留样式");
    assert!(out[2].1.color.is_none());
}

#[test]
fn fill_runs_drops_overlap() {
    let style = || HighlightStyle {
        color: Some(hsla(0.0, 1.0, 0.5, 1.0)),
        ..Default::default()
    };
    let out = fill_runs(vec![(0..6, style()), (4..9, style())], &(0..10));
    assert_covers(&out, 0..10);
    assert_eq!(out.len(), 3, "重叠部分不重复写：0..6 / 6..9 / 9..10");
    assert_eq!(out[1].0, 6..9);
}

#[test]
fn python_source_is_highlighted() {
    let text = "def f(x):\n    return x + 1\n";
    let rope: Rope = text.into();
    let mut hl = TreeSitterHighlighter::new("python");
    assert!(hl.sync_text(&rope), "小文本应在 2 ms 预算内解析完");

    let probe = Probe::default();
    let runs = hl.styles(&(0..text.len()), &probe);
    assert_covers(&runs, 0..text.len());

    let names = probe.names.lock().unwrap();
    assert!(
        names
            .iter()
            .any(|name| name.contains("keyword") || name.contains("function")),
        "Python 关键字应被 tree-sitter 认出来，实际问到的词汇名: {names:?}"
    );
}

#[test]
fn rust_and_markdown_sources_are_highlighted() {
    // 本构建只编五份 grammar（基础 + json / sql / python / rust / markdown），
    // 这两条钉的是"bundle 承诺的 grammar 真在二进制里、且真能被问到词汇名"——
    // 少了 `tree-sitter-rust` / `tree-sitter-markdown` 特性时这里会退化成 inert 单段默认样式。
    let rust_text = "fn main() {\n    let value = 1;\n}\n";
    let rope: Rope = rust_text.into();
    let mut rust = TreeSitterHighlighter::new("rust");
    assert!(rust.sync_text(&rope), "小文本应在 2 ms 预算内解析完");
    let probe = Probe::default();
    let runs = rust.styles(&(0..rust_text.len()), &probe);
    assert_covers(&runs, 0..rust_text.len());
    let names = probe.names.lock().unwrap();
    assert!(
        names
            .iter()
            .any(|name| name.contains("keyword") || name.contains("function")),
        "Rust 关键字应被 tree-sitter 认出来，实际问到的词汇名: {names:?}"
    );
    drop(names);

    let md_text = "# 标题\n\n正文 `code` 强调\n";
    let rope: Rope = md_text.into();
    let mut md = TreeSitterHighlighter::new("markdown");
    let started = std::time::Instant::now();
    let first = md.sync_text(&rope);
    let first_elapsed = started.elapsed();
    eprintln!("markdown 首帧解析耗时 = {first_elapsed:?}（首帧预算 8 ms，之后每帧 2 ms）");
    assert!(
        first,
        "markdown 首帧（block 树 + inline 注入层）应在首帧预算内解析完，实测 {first_elapsed:?}"
    );
    // 首帧宽预算只花一次：拿到树之后的同步回到 2 ms 档（复用树、只重算变更范围），不该退化
    assert!(md.sync_text(&rope), "已有树之后的同步应仍在预算内完成");
    let runs = md.styles(&(0..md_text.len()), &Probe::default());
    assert_covers(&runs, 0..md_text.len());
    assert!(
        runs.iter().any(|(_, style)| style.color.is_some()),
        "markdown 标题 / 行内代码必须至少有一段带样式（不是 inert 空跑）"
    );
}

#[test]
fn unknown_language_degrades_to_plain() {
    let text = "whatever\n";
    let rope: Rope = text.into();
    let mut hl = TreeSitterHighlighter::new("no-such-language");
    hl.sync_text(&rope);

    let runs = hl.styles(&(0..text.len()), &Probe::default());
    assert_eq!(runs.len(), 1, "inert 高亮器只回一段默认样式");
    assert_eq!(runs[0].0, 0..text.len());
    assert!(runs[0].1.color.is_none());
}
