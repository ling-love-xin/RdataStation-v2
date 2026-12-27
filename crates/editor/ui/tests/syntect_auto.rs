// 责任: syntect 兜底档（「自动（按扩展名）」）的验收入口——不跑窗口，`sync_text` / `styles`
// 都是纯逻辑。
//
// 四条断言对应这一刀的四个承诺：
//   1. 文件名查得到语法（`config.toml` → TOML）并真的产出样式，不是空跑；
//   2. 语法集里没有的名字 / 本来就"无语法"的纯文本 → 不建着色器（退回只渲染 + 缩进折叠）；
//   3. 超过 `SYNTECT_SYNC_MAX_BYTES` 不上色（整篇默认样式），不把长文本解析摊到每帧；
//   4. 区间契约与 tree-sitter 那条一致：有序、不重叠、覆盖满 `range`。

use std::ops::Range;
use std::sync::Mutex;

use gpui_kit::base::input::{HighlightStyleResolver, InputHighlighter};
use gpui_kit::component::input::Rope;
// 不通配导入：`gpui_kit::*` 会把 `gpui::test` 属性宏带进来，与内置 `#[test]` 互相展开到递归上限
use editor_model::fold::FoldPlan;
use gpui_kit::{HighlightStyle, hsla};
use rds_editor_ui::body::{SYNTECT_SYNC_MAX_BYTES, SyntectHighlighter};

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
fn toml_is_found_by_file_name_and_gets_styles() {
    let text = "# 注释\nname = \"demo\"\nport = 8080\n";
    let rope: Rope = text.into();
    let mut hl = SyntectHighlighter::for_name("config.toml", FoldPlan::INDENT)
        .expect("TOML 语法必须在语法集里");
    assert_eq!(hl.syntax_name(), "TOML", "按文件名查到的是 TOML 那门语法");
    assert_eq!(hl.language().to_string(), "TOML");
    hl.sync_text(&rope);

    let probe = Probe::default();
    let runs = hl.styles(&(0..text.len()), &probe);
    assert_covers(&runs, 0..text.len());

    // 词表必须落在 TokenClass 那一套名字里（主题只认识这一套）
    let names = probe.names.lock().unwrap();
    assert!(
        names.iter().any(|name| name == "comment"),
        "TOML 的注释应被认出来，实际问到的词汇名: {names:?}"
    );
    assert!(
        names
            .iter()
            .any(|name| name == "string" || name == "keyword"),
        "键值对的字符串 / 关键字至少一段要上色，实际: {names:?}"
    );
}

#[test]
fn unknown_names_and_plain_text_build_no_highlighter() {
    assert!(
        SyntectHighlighter::for_name("blob.zzz9", FoldPlan::INDENT).is_none(),
        "语法集里没有这门语法 → 不建着色器（调用方退回只渲染 + 缩进折叠）"
    );
    // `.txt` 在语法集里对应 "Plain Text"：那等于不上色，建了也是白建
    assert!(
        SyntectHighlighter::for_name("notes.txt", FoldPlan::INDENT).is_none(),
        "Plain Text 不该被当成一门语法"
    );
}

#[test]
fn oversized_text_is_left_uncolored() {
    let mut text = String::from("key = \"v\"\n");
    while text.len() <= SYNTECT_SYNC_MAX_BYTES {
        text.push_str("k = \"v\"\n");
    }
    let rope: Rope = text.clone().into();
    let mut hl = SyntectHighlighter::for_name("config.toml", FoldPlan::INDENT)
        .expect("TOML 语法必须在语法集里");
    hl.sync_text(&rope);

    let runs = hl.styles(&(0..text.len()), &Probe::default());
    assert_eq!(runs.len(), 1, "超限不上色：整篇一段默认样式");
    assert_eq!(runs[0].0, 0..text.len());
    assert!(runs[0].1.color.is_none());
}

#[test]
fn sync_parse_cost_curve() {
    // 【C2 证据】同步解析的成本曲线：上限该定在哪要用数说话，不靠猜。
    // 三点都在上限之内（超限那条根本不解析，量不到），斜率即"每 KiB 多少钱"，
    // 256 KiB / 1 MiB 的成本按斜率外推（syntect 按行线性推进，斜率稳定）。
    // 只打数（`--nocapture`），不设阈值——真机与 CI 差异太大，阈值只会变成噪音。
    let mut hl = SyntectHighlighter::for_name("config.toml", FoldPlan::INDENT).expect("TOML");
    for kib in [16usize, 32, 64] {
        let mut text = String::new();
        while text.len() < kib * 1024 {
            text.push_str("key = \"value\" # note\n");
        }
        let rope: Rope = text.clone().into();
        let started = std::time::Instant::now();
        hl.sync_text(&rope);
        eprintln!(
            "syntect 同步解析 {} KiB → {:?}",
            text.len() / 1024,
            started.elapsed()
        );
    }
}

#[test]
fn yaml_and_ini_are_also_recognized() {
    // 这两类上一版被纯文本认领（等于明明能上色却不上），这一刀必须真的能着色
    for name in ["a.yaml", "a.yml", "a.ini"] {
        let mut hl = SyntectHighlighter::for_name(name, FoldPlan::INDENT)
            .unwrap_or_else(|| panic!("{name} 应在语法集里"));
        let text = "key: 1\n# c\n";
        let rope: Rope = text.into();
        hl.sync_text(&rope);
        let runs = hl.styles(&(0..text.len()), &Probe::default());
        assert_covers(&runs, 0..text.len());
        assert!(
            runs.iter().any(|(_, style)| style.color.is_some()),
            "{name} 必须至少有一段带样式"
        );
    }
}

/// 语言档案里写的每个语法名都必须是语法集里**真实存在**的那一门。
///
/// 写错名字不会崩、不会报错，只会"选了这个语言却一片黑白"——所以钉一条逐个核对的测试：
/// 加一档档案就得在这里被核到，凭记忆编一个名字会红。
#[test]
fn every_profile_syntax_name_exists_in_the_syntax_set() {
    use editor_model::lang::HighlightPlan;
    use editor_model::lang::registry::LangRegistry;

    let registry = LangRegistry::new();
    let mut checked = Vec::new();
    for profile in registry.all() {
        let HighlightPlan::Syntect { syntax } = profile.highlight else {
            continue;
        };
        let Some(name) = syntax else {
            // 只有 `auto` 档允许"按文件名查"
            assert_eq!(
                profile.id,
                editor_model::lang::registry::AUTO,
                "{}",
                profile.label
            );
            continue;
        };
        let highlighter =
            SyntectHighlighter::for_syntax(name, FoldPlan::INDENT).unwrap_or_else(|| {
                panic!(
                    "档案 {} 的语法名 `{name}` 在 two-face 语法集里查不到",
                    profile.label
                )
            });
        assert_eq!(
            highlighter.syntax_name(),
            name,
            "档案 {} 写的是 `{name}`，解析到的却是别的语法",
            profile.label
        );
        checked.push(name);
    }
    assert!(
        checked.len() >= 30,
        "长尾档案至少 30 档，实际 {}",
        checked.len()
    );
}

/// 显式选语言时**与文件名无关**：`notes.txt` 按名字查是 Plain Text（不建着色器），
/// 但选成 YAML 之后必须按 YAML 上色——这是"文件语言 → 渲染器"那条链的兜底口径。
#[test]
fn explicit_language_beats_the_file_name() {
    assert!(
        SyntectHighlighter::for_name("notes.txt", FoldPlan::INDENT).is_none(),
        "按文件名查：`.txt` 是 Plain Text，等于不上色"
    );

    let text = "name: demo\nport: 8080\n# c\n";
    let rope: Rope = text.into();
    let mut hl =
        SyntectHighlighter::for_syntax("YAML", FoldPlan::INDENT).expect("YAML 语法必须在语法集里");
    assert_eq!(hl.syntax_name(), "YAML");
    hl.sync_text(&rope);

    let probe = Probe::default();
    let runs = hl.styles(&(0..text.len()), &probe);
    assert_covers(&runs, 0..text.len());
    let names = probe.names.lock().unwrap();
    assert!(
        names.iter().any(|name| name == "comment"),
        "选了 YAML 就该认出 `#` 注释，实际: {names:?}"
    );
    assert!(
        runs.iter().any(|(_, style)| style.color.is_some()),
        "至少一段要带颜色"
    );

    // token 形式也认（档案写显示名，调用方写小写 token 都能落到同一门）
    assert_eq!(
        SyntectHighlighter::for_syntax("yaml", FoldPlan::INDENT)
            .expect("token 也认")
            .syntax_name(),
        "YAML"
    );
    // 写错名字 → 不建着色器（调用方退回只渲染），不 panic
    assert!(SyntectHighlighter::for_syntax("YAMLX", FoldPlan::INDENT).is_none());
}
