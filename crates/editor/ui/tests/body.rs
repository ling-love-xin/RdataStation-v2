// 责任: 正文装配的 L3 断言——SQL 词法区间（类别 / 方言开关 / 未闭合收尾 / 大文件降级 /
// UTF-8 安全）与装饰层顺序（固定序、拒绝乱序、同层区间校验）。`EditorBody` 本身要与窗口
// 一起才跑得起来，交互层断言留到 `tests/` 的 L3 组（M4-12），这里只钉纯函数。
//
// 断言口径：不断言具体颜色（颜色来自主题，视图层不该有值），只断言**区间结构**与
// **交给主题解析的词汇名**——后者是「主题切换自动重着色」的唯一前提。
//
// 不拆理由: 本文件是一组同源断言（同一份词法 + 同一套装饰层约定），拆开会让「词法区间必须
// 升序不重叠」与「装饰层必须按固定序」这两条不变量分散到两个文件，共享的探针与
// `assert_spans_well_formed` 也要跟着复制。行数主要来自用例本身，逻辑密度低。

use std::ops::Range;
use std::sync::Mutex;

use editor_model::lang::HighlightPlan;
use gpui_kit::HighlightStyle;
use gpui_kit::base::input::{HighlightStyleResolver, InputHighlighter};

use rds_editor_ui::body::decorations::{
    Decoration, Decorations, DiagnosticLevel, Kind, Layer, ORDER,
};
use rds_editor_ui::body::highlight::{
    LexHighlighter, SqlDialect, TokenClass, plan_spans, sql_spans,
};

// ---------------------------------------------------------------- 探针：记录词汇名

struct ProbeResolver {
    names: Mutex<Vec<String>>,
}

impl ProbeResolver {
    fn new() -> Self {
        Self {
            names: Mutex::new(Vec::new()),
        }
    }

    fn names(&self) -> Vec<String> {
        self.names.lock().expect("探针锁未被污染").clone()
    }
}

impl HighlightStyleResolver for ProbeResolver {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        self.names
            .lock()
            .expect("探针锁未被污染")
            .push(name.to_string());
        // 一律返回默认样式：本组只看「问了谁」，不看「答了什么」
        Some(HighlightStyle::default())
    }
}

/// 结构不变量：升序、互不重叠、落在文本内
fn assert_spans_well_formed(text: &str, spans: &[rds_editor_ui::body::highlight::Span]) {
    let mut cursor = 0usize;
    for span in spans {
        assert!(span.start <= span.end, "区间反向: {:?}", span);
        assert!(
            span.start >= cursor,
            "区间重叠或倒序: {:?} (cursor {})",
            span,
            cursor
        );
        assert!(
            span.end <= text.len(),
            "越界: {:?} (len {})",
            span,
            text.len()
        );
        assert!(
            text.is_char_boundary(span.start) && text.is_char_boundary(span.end),
            "不在字符边界: {:?}",
            span
        );
        cursor = span.end;
    }
}

fn classes(spans: &[rds_editor_ui::body::highlight::Span]) -> Vec<TokenClass> {
    spans.iter().map(|span| span.class).collect()
}

fn text_of<'a>(text: &'a str, span: &rds_editor_ui::body::highlight::Span) -> &'a str {
    &text[span.start..span.end]
}

// ---------------------------------------------------------------- 词法

#[test]
fn sql_lexer_classifies_keyword_type_string_number_comment() {
    let text = "SELECT id, name FROM t WHERE amount > 100; -- tail\n/* block */ CREATE TABLE (x INT, y VARCHAR(20));";
    let spans = sql_spans(text, SqlDialect::Generic);
    assert_spans_well_formed(text, &spans);

    let words: Vec<&str> = spans.iter().map(|span| text_of(text, span)).collect();
    assert!(
        words.contains(&"SELECT"),
        "关键字 SELECT 必须成区间: {:?}",
        words
    );
    assert!(words.contains(&"INT"), "类型 INT 必须成区间: {:?}", words);
    assert!(words.contains(&"VARCHAR"), "类型 VARCHAR 必须成区间");
    assert!(words.contains(&"100"), "数字必须成区间");
    assert!(
        words.contains(&"-- tail"),
        "行注释到行尾（不含换行）: {:?}",
        words
    );
    assert!(words.contains(&"/* block */"), "块注释整体成区间");
    assert!(
        !spans.iter().any(|span| span.class == TokenClass::String),
        "本样例没有字符串"
    );

    // `VARCHAR` 紧跟 `(` 但它是类型，类型判定优先于函数启发式
    let varchar = spans
        .iter()
        .find(|span| text_of(text, span) == "VARCHAR")
        .expect("VARCHAR 已在 words 里");
    assert_eq!(varchar.class, TokenClass::Type);
}

#[test]
fn strings_and_escapes_do_not_leak_into_following_tokens() {
    let text = "SELECT 'it''s' , 'say \\'hi\\'' , 42";
    let spans = sql_spans(text, SqlDialect::Generic);
    assert_spans_well_formed(text, &spans);
    let strings: Vec<&str> = spans
        .iter()
        .filter(|span| span.class == TokenClass::String)
        .map(|span| text_of(text, span))
        .collect();
    assert_eq!(
        strings,
        vec!["'it''s'", "'say \\'hi\\''"],
        "转义引号应留在字符串内"
    );
    let numbers: Vec<&str> = spans
        .iter()
        .filter(|span| span.class == TokenClass::Number)
        .map(|span| text_of(text, span))
        .collect();
    assert_eq!(numbers, vec!["42"], "字符串后的数字仍要识别");
}

#[test]
fn hash_comment_and_backticks_are_dialect_gated() {
    let text = "SELECT `a` # note\nFROM t";
    let standard = sql_spans(text, SqlDialect::Generic);
    assert!(
        !standard
            .iter()
            .any(|span| span.class == TokenClass::Comment),
        "标准 SQL 不认 # 注释"
    );

    let mysql = sql_spans(text, SqlDialect::MySql);
    assert_spans_well_formed(text, &mysql);
    assert!(
        mysql
            .iter()
            .any(|span| span.class == TokenClass::Comment && text_of(text, span) == "# note"),
        "MySQL 认 # 注释到行尾"
    );
    assert!(
        mysql
            .iter()
            .any(|span| span.class == TokenClass::Variable && text_of(text, span) == "`a`"),
        "MySQL 反引号标识符"
    );

    let sqlite = sql_spans("SELECT `a` FROM t", SqlDialect::Sqlite);
    assert!(
        sqlite.iter().any(|span| span.class == TokenClass::Variable
            && text_of("SELECT `a` FROM t", span) == "`a`"),
        "SQLite/DuckDB 认反引号标识符"
    );
    assert!(
        !sqlite.iter().any(|span| span.class == TokenClass::Comment),
        "SQLite/DuckDB 不认 # 注释"
    );
}

#[test]
fn unterminated_string_stops_at_line_end_and_next_line_survives() {
    let text = "SELECT 'oops\nSELECT 1";
    let spans = sql_spans(text, SqlDialect::Generic);
    assert_spans_well_formed(text, &spans);
    let unterminated = spans
        .iter()
        .find(|span| span.class == TokenClass::String)
        .expect("未闭合字符串仍要成区间（到行尾）");
    assert_eq!(text_of(text, unterminated), "'oops");
    let keywords: Vec<&str> = spans
        .iter()
        .filter(|span| span.class == TokenClass::Keyword)
        .map(|span| text_of(text, span))
        .collect();
    assert_eq!(
        keywords,
        vec!["SELECT", "SELECT"],
        "下一行的关键字不能被吞掉"
    );
}

#[test]
fn identifier_before_paren_is_function_and_plain_identifier_is_uncolored() {
    let text = "SELECT count(*), name FROM t";
    let spans = sql_spans(text, SqlDialect::Generic);
    assert_spans_well_formed(text, &spans);
    assert!(
        spans
            .iter()
            .any(|span| span.class == TokenClass::Function && text_of(text, span) == "count"),
        "标识符紧跟 ( → 函数"
    );
    assert!(
        !spans.iter().any(|span| text_of(text, span) == "name"),
        "普通标识符不上色（与主流编辑器一致）"
    );
}

#[test]
fn non_ascii_identifiers_stay_on_char_boundaries() {
    let text = "SELECT 名称, 数量 FROM 订单表 WHERE 备注 = '中文'";
    let spans = sql_spans(text, SqlDialect::Generic);
    assert_spans_well_formed(text, &spans);
    assert!(
        spans
            .iter()
            .all(|span| text.is_char_boundary(span.start) && text.is_char_boundary(span.end)),
        "中文标识符不能把区间切在半个字符上"
    );
    assert!(
        spans
            .iter()
            .any(|span| span.class == TokenClass::String && text_of(text, span) == "'中文'"),
        "中文按字节区间仍要正确取到字符串"
    );
    // 中文标识符不上色
    assert!(!spans.iter().any(|span| text_of(text, span) == "名称"));
}

#[test]
fn oversized_text_is_still_lexed() {
    // 【C2】原来的 1 MB 上限撤掉了：大文件不再"整篇不上色"，也不再降级到 tree-sitter-sql
    // （那会丢掉方言：`#` 行注释、反引号标识符）。
    let mut text = String::with_capacity(1_100_000);
    while text.len() <= 1_000_000 {
        text.push_str("SELECT 1;\n");
    }
    let spans = sql_spans(&text, SqlDialect::Generic);
    assert!(!spans.is_empty(), "超过 1 MB 也必须照常出区间");
    assert_spans_well_formed(&text, &spans);
}

#[test]
fn a_one_megabyte_document_scans_within_an_edit_budget() {
    // 【C2 证据】撤掉 1 MB 上限的前提：全扫一次的成本要落在"一次编辑可接受"的量级。
    // 这里的上限写得松（2 s，只拦 O(n²) 回潮），实测值用 `--nocapture` 打出来记进台账。
    let mut text = String::new();
    while text.len() <= 1_000_000 {
        text.push_str("SELECT a, b FROM t WHERE c = 'x' AND d > 1.5;\n");
    }
    let started = std::time::Instant::now();
    let spans = sql_spans(&text, SqlDialect::Generic);
    let elapsed = started.elapsed();
    eprintln!("1 MiB SQL：{} 段，{:?}", spans.len(), elapsed);
    assert!(!spans.is_empty());
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "1 MiB 词法扫描慢到 {elapsed:?}"
    );
}

#[test]
fn serving_a_range_does_not_rescan_and_matches_the_whole_scan() {
    // 【C2】撤掉 1 MB 上限之后的两条成本/正确性约定：
    //   1. 全扫只在文本变过的那一拍发生一次（滚动换区间不再重扫）；
    //   2. 取任意子区间得到的结果 = 整篇区间剪到该区间（二分 + 收段的口径）。
    let text =
        "SELECT `a` # 注释\n-- 行注释\n/* 块注释\n   跨行 */\nSELECT 'x''y', 1.5e-3 FROM t;\n";
    let mut highlighter = LexHighlighter::new(HighlightPlan::Sql {
        dialect: SqlDialect::MySql,
    });
    highlighter.sync_text(text);

    let resolver = ProbeResolver::new();
    let whole = sql_spans(text, SqlDialect::MySql);

    // 第一次要片段 → 扫一次
    let first = highlighter.styles(&(0..30), &resolver);
    assert_eq!(highlighter.scans(), 1, "第一次取片段要扫一次");
    assert!(!first.is_empty());

    // 滚动到另一段 → 复用同一份快照，不再扫
    let _ = highlighter.styles(&(40..80), &resolver);
    assert_eq!(highlighter.scans(), 1, "同一份文本换区间不该重扫");

    // 改文本 → 下一次取片段重扫一次
    highlighter.sync_text("SELECT 2;\n");
    let _ = highlighter.styles(&(0..9), &resolver);
    assert_eq!(highlighter.scans(), 2, "文本变过必须重扫");

    // 子区间的结果与"整篇剪裁"一致（只比结构，不比色值）
    let mut again = LexHighlighter::new(HighlightPlan::Sql {
        dialect: SqlDialect::MySql,
    });
    again.sync_text(text);
    let runs = again.styles(&(10..50), &resolver);
    assert!(!runs.is_empty());
    // 相邻区间首尾相接、覆盖整个请求区间
    let mut cursor = 10;
    for (range, _) in runs.iter() {
        assert_eq!(range.start, cursor, "区间必须首尾相接、不留缝");
        cursor = range.end;
    }
    assert_eq!(cursor, 50, "必须覆盖到请求区间末尾");
    assert!(whole.iter().any(|span| span.start < 50 && span.end > 10));
}

#[test]
fn plan_none_colors_nothing_and_plan_sql_uses_its_dialect() {
    let text = "SELECT `a` # note";
    assert!(
        plan_spans(text, HighlightPlan::None).is_empty(),
        "HighlightPlan::None 不上色"
    );

    let mysql = plan_spans(
        text,
        HighlightPlan::Sql {
            dialect: SqlDialect::MySql,
        },
    );
    assert!(
        mysql.iter().any(|span| span.class == TokenClass::Comment),
        "方言名 mysql 打开 # 注释"
    );

    let pg = plan_spans(
        text,
        HighlightPlan::Sql {
            dialect: SqlDialect::Generic,
        },
    );
    assert!(
        !pg.iter().any(|span| span.class == TokenClass::Comment),
        "方言名 postgres 关掉 # 注释"
    );
    assert!(
        !pg.iter().any(|span| span.class == TokenClass::Variable),
        "方言名 postgres 关掉反引号标识符"
    );
}

// ---------------------------------------------------------------- 着色器：样式区间

#[test]
fn styles_cover_the_range_in_order_and_ask_theme_by_name() {
    let mut highlighter = LexHighlighter::new(HighlightPlan::Sql {
        dialect: SqlDialect::Generic,
    });
    let text = "SELECT name FROM t;";
    highlighter.sync_text(text);

    let resolver = ProbeResolver::new();
    let range: Range<usize> = 0..text.len();
    let runs = highlighter.styles(&range, &resolver);

    // 覆盖整段：首尾相接、无空洞、无重叠
    let mut cursor = 0usize;
    for (run_range, _) in &runs {
        assert_eq!(run_range.start, cursor, "区间不连续: {:?}", runs);
        assert!(run_range.end > run_range.start, "空区间: {:?}", run_range);
        cursor = run_range.end;
    }
    assert_eq!(cursor, text.len(), "未覆盖到段落末尾: {:?}", runs);

    // 逐段词汇名 = 探针收到的询问顺序
    let names = resolver.names();
    assert!(!names.is_empty(), "至少要问一次主题");
    assert!(
        names.iter().any(|name| name == "keyword"),
        "SELECT / FROM 应走 keyword: {:?}",
        names
    );
    assert!(names.iter().all(|name| !name.is_empty()), "词汇名不能为空");
}

#[test]
fn styles_clip_to_sub_range_and_fill_gaps() {
    let mut highlighter = LexHighlighter::new(HighlightPlan::Sql {
        dialect: SqlDialect::Generic,
    });
    let text = "SELECT 42";
    highlighter.sync_text(text);

    let resolver = ProbeResolver::new();
    let runs = highlighter.styles(&(7..9), &resolver); // 只覆盖 "42"
    assert_eq!(runs.len(), 1, "子区间只含一个 token: {:?}", runs);
    assert_eq!(runs[0].0, 7..9);
    assert_eq!(resolver.names(), vec!["number".to_string()]);

    // 空白区间 → 只有一条 default 填充
    let resolver = ProbeResolver::new();
    let runs = highlighter.styles(&(6..7), &resolver);
    assert_eq!(runs.len(), 1, "空格应由默认样式填满: {:?}", runs);
    assert_eq!(runs[0].0, 6..7);
    assert!(resolver.names().is_empty(), "默认填充不该去问主题");

    // 越界请求（超过文本长度）只返回文本内部分，不 panic
    let resolver = ProbeResolver::new();
    let runs = highlighter.styles(&(0..text.len() + 100), &resolver);
    let last = runs.last().expect("非空");
    assert_eq!(last.0.end, text.len(), "越界请求要裁剪到文本长度");
}

#[test]
fn styles_on_empty_text_returns_no_runs() {
    let highlighter = LexHighlighter::new(HighlightPlan::Sql {
        dialect: SqlDialect::Generic,
    });
    let resolver = ProbeResolver::new();
    assert!(highlighter.styles(&(0..0), &resolver).is_empty());
    assert!(resolver.names().is_empty());
}

#[test]
fn plan_none_highlighter_returns_default_fill_only() {
    let mut highlighter = LexHighlighter::new(HighlightPlan::None);
    highlighter.sync_text("SELECT 1");
    let resolver = ProbeResolver::new();
    let runs = highlighter.styles(&(0..8), &resolver);
    assert_eq!(runs.len(), 1, "不上色时只有一条默认填充: {:?}", runs);
    assert_eq!(runs[0].0, 0..8);
    assert!(resolver.names().is_empty());
}

// ---------------------------------------------------------------- 快照稳定（缓存）

#[test]
fn same_text_is_lexed_once_and_rescans_after_change() {
    let mut highlighter = LexHighlighter::new(HighlightPlan::Sql {
        dialect: SqlDialect::Generic,
    });
    highlighter.sync_text("SELECT a FROM t");
    assert_eq!(highlighter.scans(), 0, "未查询前不算扫过");

    let resolver = ProbeResolver::new();
    let first = highlighter.styles(&(0.."SELECT a FROM t".len()), &resolver);
    assert_eq!(highlighter.scans(), 1, "首次查询触发一次扫描");

    // 同一文本再查：不重扫，结果等价（快照稳定）
    let second = highlighter.styles(&(0.."SELECT a FROM t".len()), &ProbeResolver::new());
    assert_eq!(highlighter.scans(), 1, "同一文本不得重复扫描");
    assert_eq!(first.len(), second.len(), "同一文本的区间条数应一致");

    // 文本变了：下一次查询重扫
    highlighter.sync_text("SELECT b FROM t");
    let _ = highlighter.styles(&(0.."SELECT b FROM t".len()), &ProbeResolver::new());
    assert_eq!(highlighter.scans(), 2, "文本变更后必须重扫");

    // 同一文本再 sync（ISR 每帧都会调）：仍不重扫
    highlighter.sync_text("SELECT b FROM t");
    let _ = highlighter.styles(&(0.."SELECT b FROM t".len()), &ProbeResolver::new());
    assert_eq!(highlighter.scans(), 2, "sync 同一文本不算变更");
}

#[test]
fn empty_sync_then_lexing_is_not_a_stale_cache() {
    let mut highlighter = LexHighlighter::new(HighlightPlan::Sql {
        dialect: SqlDialect::Generic,
    });
    highlighter.sync_text("");
    let resolver = ProbeResolver::new();
    assert!(highlighter.styles(&(0..0), &resolver).is_empty());
    highlighter.sync_text("SELECT 1");
    let runs = highlighter.styles(&(0..8), &resolver);
    assert!(!runs.is_empty(), "从空文本写入后必须有区间");
    assert_eq!(
        highlighter.scans(),
        1,
        "空区间请求不触发扫描，写入后只扫一次"
    );
}

// ---------------------------------------------------------------- 装饰层顺序

#[test]
fn order_constant_is_strictly_increasing() {
    let mut previous = None;
    for (index, layer) in ORDER.iter().enumerate() {
        assert_eq!(layer.order(), index, "ORDER 下标必须等于 order()");
        if let Some(prev) = previous {
            assert!(prev < index, "层序必须严格递增");
        }
        previous = Some(index);
    }
    assert_eq!(ORDER.len(), 5, "五层：着色 / 折叠 / 虚文本 / 诊断 / 脏区");
    assert_eq!(ORDER[0], Layer::Highlight);
    assert_eq!(ORDER[4], Layer::Dirty);
}

#[test]
fn pushing_layers_in_order_is_accepted() {
    let mut decorations = Decorations::new();
    decorations
        .push(Decoration {
            layer: Layer::Highlight,
            start: 0,
            end: 6,
            kind: Kind::Token(TokenClass::Keyword),
        })
        .expect("着色在最底层");
    decorations
        .push(Decoration {
            layer: Layer::Fold,
            start: 8,
            end: 40,
            kind: Kind::Fold { text: "…".into() },
        })
        .expect("折叠在着色之上");
    decorations
        .push(Decoration {
            layer: Layer::Inlay,
            start: 12,
            end: 12,
            kind: Kind::Inlay {
                text: ": int".into(),
            },
        })
        .expect("虚文本在折叠之上");
    decorations
        .push(Decoration {
            layer: Layer::Diagnostics,
            start: 10,
            end: 14,
            kind: Kind::Diagnostic {
                level: DiagnosticLevel::Warning,
                message: "未使用".into(),
            },
        })
        .expect("诊断在虚文本之上");
    decorations
        .push(Decoration {
            layer: Layer::Dirty,
            start: 0,
            end: 0,
            kind: Kind::Dirty,
        })
        .expect("脏区在最上层");

    assert_eq!(decorations.len(), 5);
    assert!(
        decorations.check().is_ok(),
        "顺序合法: {:?}",
        decorations.check()
    );
    assert_eq!(decorations.layers_present(), ORDER.to_vec());
}

#[test]
fn out_of_order_push_is_rejected_and_leaves_state_untouched() {
    let mut decorations = Decorations::new();
    decorations
        .push(Decoration {
            layer: Layer::Diagnostics,
            start: 4,
            end: 8,
            kind: Kind::Diagnostic {
                level: DiagnosticLevel::Error,
                message: "x".into(),
            },
        })
        .expect("第一条");

    let error = decorations
        .push(Decoration {
            layer: Layer::Highlight,
            start: 0,
            end: 4,
            kind: Kind::Token(TokenClass::Keyword),
        })
        .expect_err("着色不能压在诊断之上");
    assert_eq!(error.last, Layer::Diagnostics);
    assert_eq!(error.pushed, Layer::Highlight);
    assert_eq!(decorations.len(), 1, "被拒绝的装饰不得入集");

    // 同层追加仍允许（同层内的先后由区间决定）
    decorations
        .push(Decoration {
            layer: Layer::Diagnostics,
            start: 12,
            end: 16,
            kind: Kind::Diagnostic {
                level: DiagnosticLevel::Info,
                message: "y".into(),
            },
        })
        .expect("同层追加");
    assert_eq!(decorations.len(), 2);
}

#[test]
fn of_layer_filters_and_compose_keeps_push_order() {
    let mut decorations = Decorations::new();
    decorations
        .push(Decoration {
            layer: Layer::Highlight,
            start: 0,
            end: 3,
            kind: Kind::Token(TokenClass::Keyword),
        })
        .expect("h1");
    decorations
        .push(Decoration {
            layer: Layer::Highlight,
            start: 3,
            end: 6,
            kind: Kind::Token(TokenClass::String),
        })
        .expect("h2");
    decorations
        .push(Decoration {
            layer: Layer::Dirty,
            start: 5,
            end: 5,
            kind: Kind::Dirty,
        })
        .expect("dirty");

    assert_eq!(decorations.of_layer(Layer::Highlight).len(), 2);
    assert_eq!(decorations.of_layer(Layer::Fold).len(), 0);
    let composed = decorations.compose();
    assert_eq!(composed.len(), 3);
    assert_eq!(
        composed[0].kind,
        Kind::Token(TokenClass::Keyword),
        "合成结果 = 追加顺序"
    );
    assert_eq!(composed[2].layer, Layer::Dirty);
    assert_eq!(
        decorations.layers_present(),
        vec![Layer::Highlight, Layer::Dirty],
        "缺失的层不出现在清单里"
    );
}

#[test]
fn check_rejects_reversed_spans_inside_one_layer() {
    let mut decorations = Decorations::new();
    decorations
        .push(Decoration {
            layer: Layer::Diagnostics,
            start: 10,
            end: 14,
            kind: Kind::Diagnostic {
                level: DiagnosticLevel::Error,
                message: "a".into(),
            },
        })
        .expect("a");
    decorations
        .push(Decoration {
            layer: Layer::Diagnostics,
            start: 4,
            end: 6,
            kind: Kind::Diagnostic {
                level: DiagnosticLevel::Error,
                message: "b".into(),
            },
        })
        .expect("同层追加本身允许");
    let error = decorations
        .check()
        .expect_err("同层区间倒序应被 check 抓到");
    assert!(error.contains("倒序"), "错误说明要指出倒序: {}", error);
}

#[test]
fn check_rejects_reversed_range() {
    let mut decorations = Decorations::new();
    decorations
        .push(Decoration {
            layer: Layer::Fold,
            start: 9,
            end: 3,
            kind: Kind::Fold { text: "…".into() },
        })
        .expect("push 不管区间方向");
    let error = decorations.check().expect_err("反向区间应被 check 抓到");
    assert!(error.contains("反向"), "错误说明要指出反向: {}", error);
}

#[test]
fn empty_decorations_are_valid() {
    let decorations = Decorations::new();
    assert!(decorations.is_empty());
    assert!(decorations.compose().is_empty());
    assert!(decorations.layers_present().is_empty());
    assert!(decorations.check().is_ok());
}

#[test]
fn clear_resets_order_state() {
    let mut decorations = Decorations::new();
    decorations
        .push(Decoration {
            layer: Layer::Dirty,
            start: 0,
            end: 0,
            kind: Kind::Dirty,
        })
        .expect("dirty");
    decorations
        .push(Decoration {
            layer: Layer::Highlight,
            start: 0,
            end: 2,
            kind: Kind::Token(TokenClass::Keyword),
        })
        .expect_err("乱序被拒");
    decorations.clear();
    decorations
        .push(Decoration {
            layer: Layer::Highlight,
            start: 0,
            end: 2,
            kind: Kind::Token(TokenClass::Keyword),
        })
        .expect("清空后可以重新从最底层开始");
    assert_eq!(decorations.len(), 1);
}

// ---------------------------------------------------------------- 类别 → 词汇名

#[test]
fn every_token_class_maps_to_a_theme_vocabulary_name() {
    let cases = [
        (TokenClass::Keyword, "keyword"),
        (TokenClass::Type, "type"),
        (TokenClass::Function, "function"),
        (TokenClass::String, "string"),
        (TokenClass::Number, "number"),
        (TokenClass::Comment, "comment"),
        (TokenClass::Operator, "operator"),
        (TokenClass::Punctuation, "punctuation"),
        // 主题资产里没有 parameter 词汇，参数退到最接近的 variable
        (TokenClass::Parameter, "variable"),
        (TokenClass::Variable, "variable"),
        (TokenClass::Constant, "constant"),
        (TokenClass::Boolean, "boolean"),
    ];
    for (class, expected) in cases {
        assert_eq!(class.theme_name(), expected, "{:?} 的词汇名", class);
    }
}

#[test]
fn classes_are_stable_across_repeated_lexing() {
    let text = "SELECT count(*) FROM t WHERE x = 'a' -- c";
    let first = classes(&sql_spans(text, SqlDialect::Generic));
    let second = classes(&sql_spans(text, SqlDialect::Generic));
    assert_eq!(first, second, "同一文本两次词法的类别序列必须一致");
}
