// 责任: editor-model 的 L1 单测（语言注册表：内建档案、按 id/扩展名/路径查表、能力链）。

use rds_editor_model::fold::FoldPlan;
use rds_editor_model::lang::registry::LangRegistry;
use rds_editor_model::lang::{
    CommentSyntax, CompletionSource, HighlightPlan, LangProfile, LspPolicy, registry,
};

#[test]
fn every_builtin_is_registered_with_a_distinct_id() {
    let all = LangRegistry::new().all();
    // 7 档核心 + 31 档长尾（`lang::catalog`）
    assert_eq!(all.len(), 7 + 31, "核心七档 + 长尾三十一档");
    let mut ids: Vec<&str> = all.iter().map(|profile| profile.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), all.len(), "id 必须互不相同: {ids:?}");
    assert_eq!(
        LangRegistry::new().get(registry::PLAIN).map(|p| p.label),
        Some("纯文本")
    );
    assert_eq!(
        LangRegistry::new().get(registry::AUTO).map(|p| p.label),
        Some("自动（按扩展名）")
    );
    assert_eq!(
        LangRegistry::new().get(registry::SQL).map(|p| p.label),
        Some("SQL")
    );
    assert_eq!(
        LangRegistry::new().get(registry::PYTHON).map(|p| p.label),
        Some("Python")
    );
    assert_eq!(
        LangRegistry::new().get(registry::JSON).map(|p| p.label),
        Some("JSON")
    );
    assert_eq!(
        LangRegistry::new().get(registry::MARKDOWN).map(|p| p.label),
        Some("Markdown")
    );
    assert_eq!(
        LangRegistry::new().get(registry::RUST).map(|p| p.label),
        Some("Rust")
    );
}

#[test]
fn json_owns_the_json_family_and_highlights_with_tree_sitter() {
    let json = LangRegistry::new()
        .get(registry::JSON)
        .expect("json 已注册");
    assert_eq!(
        json.highlight,
        HighlightPlan::TreeSitter { lang: "json" },
        "本构建编进了 tree-sitter-json，JSON 不该再当纯文本"
    );
    assert_eq!(json.comment, CommentSyntax::NONE, "标准 JSON 没有行注释");
    assert_eq!(json.fold, FoldPlan::CODE);
    // `.json` 已从纯文本的扩展名清单里摘掉，两个档案不能同时认领它
    assert_eq!(
        LangRegistry::new().by_extension("json").map(|p| p.id),
        Some(registry::JSON)
    );
    assert_eq!(
        LangRegistry::new().resolve("json").map(|p| p.id),
        Some(registry::JSON)
    );
}

#[test]
fn no_extension_is_claimed_by_two_languages() {
    // 两个语言抢同一个扩展名 = 打开文件时靠注册顺序碰运气，属于真 bug
    let mut seen: Vec<&str> = Vec::new();
    for profile in LangRegistry::new().all() {
        for extension in profile.extensions {
            assert!(
                !seen.contains(extension),
                "扩展名 {extension} 被 {profile:?} 与已注册的档案重复认领"
            );
            seen.push(extension);
        }
    }
}

#[test]
fn resolve_is_case_insensitive_and_accepts_extension_style_names() {
    let registry = LangRegistry::new();
    assert_eq!(registry.resolve("SQL").map(|p| p.id), Some(registry::SQL));
    assert_eq!(
        registry.resolve("  Python ").map(|p| p.id),
        Some(registry::PYTHON)
    );
    // 扩展名风格的名字也认（`.rdsnote` 里可能存的是这种短名）
    assert_eq!(registry.resolve("py").map(|p| p.id), Some(registry::PYTHON));
    assert_eq!(registry.resolve("").map(|p| p.id), None);
    assert_eq!(
        registry.resolve("rust").map(|p| p.id),
        Some(registry::RUST),
        "Rust 已建档"
    );
    // 2026-12-04 扩表后长尾语言也有档案：`go` 不再是"查不到"
    assert_eq!(registry.resolve("go").map(|p| p.id), Some(registry::GO));
    assert_eq!(registry.resolve("yaml").map(|p| p.id), Some(registry::YAML));
    // 表里没有的名字仍然不兜底（不猜成别的语言）
    assert_eq!(
        registry.resolve("cobol").map(|p| p.id),
        None,
        "表里没有就不兜底"
    );
}

#[test]
fn by_extension_ignores_a_leading_dot_and_case() {
    let registry = LangRegistry::new();
    assert_eq!(
        registry.by_extension(".SQL").map(|p| p.id),
        Some(registry::SQL)
    );
    assert_eq!(
        registry.by_extension("psql").map(|p| p.id),
        Some(registry::SQL)
    );
    assert_eq!(registry.by_extension("").map(|p| p.id), None);
}

#[test]
fn by_path_only_looks_at_the_last_segment() {
    let registry = LangRegistry::new();
    assert_eq!(
        registry.by_path("C:\\work\\a.b.sql").map(|p| p.id),
        Some(registry::SQL)
    );
    // 目录里的点不算扩展名（没有扩展名的文件就是 None）
    assert_eq!(
        registry.by_path("/home/dir.with.dot/file").map(|p| p.id),
        None
    );
    assert_eq!(
        registry.by_path("script.py").map(|p| p.id),
        Some(registry::PYTHON)
    );
}

#[test]
fn sql_profile_serves_from_the_builtin_engine_and_uses_its_own_lexer() {
    let sql = LangRegistry::new().get(registry::SQL).expect("sql 已注册");
    // 用户 2026-12-04 口径「LSP = 内置引擎」：SQL 不是"没有语言服务"，
    // 而是语言服务在进程内（`editor_services::sql` 的目录缓存 / 补全 / 诊断）
    assert_eq!(sql.lsp, LspPolicy::Builtin, "SQL 的语言服务 = 内置引擎");
    assert!(sql.lsp.has_service(), "内置引擎也算有服务");
    assert!(!sql.lsp.is_on(), "内置引擎不拉外部进程");
    assert!(!sql.lsp.autostarts(), "内置引擎没有启动这一说");
    assert!(sql.lsp.launch().is_none(), "内置引擎没有拉起命令");
    assert!(matches!(sql.highlight, HighlightPlan::Sql { .. }));
    assert!(!sql.runs_as_process(), "SQL 的执行目标是连接，不是进程");
    // 补全链：内置源在，LSP 源不在（`Builtin` 不会凭空塞一个 LSP 源进去）
    assert_eq!(sql.completion_chain(), vec![CompletionSource::Builtin]);
    assert_eq!(sql.comment, CommentSyntax::SQL);
    assert_eq!(sql.fold, FoldPlan::SQL);
}

#[test]
fn python_profile_allows_lsp_and_offers_a_runnable_with_a_file_placeholder() {
    let python = LangRegistry::new()
        .get(registry::PYTHON)
        .expect("python 已注册");
    // 2026-12-06 据实降档：外部 LSP 的协议层与状态机都在，但驱动（拉进程 / 读写循环 /
    // 事件回填）没写。档案先写 `Off`，不许摆一份兑现不了的承诺——状态栏与开关都跟着藏。
    assert_eq!(python.lsp, LspPolicy::Off, "驱动没落之前，档案不许写 On");
    assert!(!python.lsp.autostarts());
    assert!(python.lsp.launch().is_none());
    // 备用档案必须仍然可拉起（驱动落地时档案一行改回去就能用）
    let launch = registry::JEDI;
    assert_eq!(launch.command, "jedi-language-server");
    assert_eq!(launch.language_id, "python");
    assert!(
        launch.fallback.is_some(),
        "0.4x 起没有 __main__，必须留回退方式"
    );

    assert!(python.runs_as_process());
    let run = python.runnables[0];
    assert_eq!(run.program, "python");
    assert!(
        run.args
            .contains(&rds_editor_model::lang::RunCandidate::FILE_PLACEHOLDER)
    );
    assert_eq!(python.indent.tab_size(), 4, "PEP 8");
    assert_eq!(python.fold, FoldPlan::CODE);
}

#[test]
fn turning_lsp_off_removes_it_from_the_completion_chain() {
    let without = LangProfile {
        lsp: LspPolicy::Off,
        ..registry::PYTHON_PROFILE
    };
    assert_eq!(
        without.completion_chain(),
        Vec::new(),
        "Off 时链里不再有 LSP 源"
    );
    // 内置引擎同理：不是"LSP 源换一种写法"，而是这条链里只有档案自己列的内置源
    let builtin = LangProfile {
        lsp: LspPolicy::Builtin,
        ..registry::PYTHON_PROFILE
    };
    assert_eq!(
        builtin.completion_chain(),
        Vec::new(),
        "Builtin 不等于 On：不会因为有了内置引擎就把 LSP 源算进来"
    );
    // 反过来：On 时它就在链里（Python 档案现为 `Off`，这里临时装一条 On 再验证）
    let on = LangProfile {
        lsp: LspPolicy::On {
            launch: registry::JEDI,
            autostart: true,
        },
        ..registry::PYTHON_PROFILE
    };
    assert_eq!(on.completion_chain(), vec![CompletionSource::Lsp]);
    assert!(registry::PYTHON_PROFILE.completion_chain().is_empty());
}

/// 三档策略的判据必须互不重叠（否则状态栏与命令谓词会各说一套）
#[test]
fn lsp_policy_states_are_mutually_exclusive() {
    let states = [
        LspPolicy::Off,
        LspPolicy::Builtin,
        // Python 档案现为 `Off`（外部驱动未落），第三档用备用档案临时装一条
        LspPolicy::On {
            launch: registry::JEDI,
            autostart: true,
        },
    ];
    for policy in states {
        let flags = [policy.is_on(), policy.is_builtin(), policy.has_service()];
        match policy {
            LspPolicy::Off => assert_eq!(flags, [false, false, false]),
            LspPolicy::Builtin => assert_eq!(flags, [false, true, true]),
            LspPolicy::On { .. } => assert_eq!(flags, [true, false, true]),
        }
    }
}

#[test]
fn plain_is_deliberately_light_and_markdown_highlights_by_grammar() {
    let plain = LangRegistry::new()
        .get(registry::PLAIN)
        .expect("plain 已注册");
    assert!(plain.highlight.is_none());
    assert_eq!(plain.fold, FoldPlan::NONE);
    assert_eq!(plain.comment, CommentSyntax::NONE);
    assert!(plain.completion.is_empty());

    // Markdown 不再是"只折不上色"：本构建编了 `tree-sitter-markdown`（含 inline 子语法）
    let markdown = LangRegistry::new()
        .get(registry::MARKDOWN)
        .expect("markdown 已注册");
    assert_eq!(
        markdown.highlight,
        HighlightPlan::TreeSitter { lang: "markdown" }
    );
    assert_eq!(markdown.fold, FoldPlan::INDENT, "折叠口径未变：仍按缩进折");
    assert_eq!(markdown.comment, CommentSyntax::HTML);
}

#[test]
fn rust_profile_is_grammar_backed_without_lsp_or_run() {
    let rust = LangRegistry::new()
        .get(registry::RUST)
        .expect("rust 已注册");
    assert_eq!(
        rust.highlight,
        HighlightPlan::TreeSitter { lang: "rust" },
        "插件是 Rust 写的，`.rs` 必须按 grammar 上色"
    );
    assert_eq!(
        rust.fold,
        FoldPlan::CODE,
        "括号 + 缩进，与 Rust 代码块同口径"
    );
    assert_eq!(rust.comment, CommentSyntax::SLASH);
    assert_eq!(rust.indent.tab_size(), 4, "rustfmt 默认 4 空格");
    assert_eq!(
        rust.lsp,
        LspPolicy::Off,
        "不接 rust-analyzer（v1 不引语言服务）"
    );
    assert!(
        !rust.runs_as_process(),
        "插件构建归插件系统，不是编辑器运行候选"
    );
    assert_eq!(
        LangRegistry::new().by_path("src/lib.rs").map(|p| p.id),
        Some(registry::RUST)
    );
}

#[test]
fn auto_profile_is_the_syntect_fallback_for_unrecognized_extensions() {
    let registry = LangRegistry::new();
    let auto = registry.get(registry::AUTO).expect("auto 已注册");
    assert_eq!(
        auto.highlight,
        HighlightPlan::Syntect { syntax: None },
        "自动档按文件名查 syntect 语法"
    );
    assert_eq!(
        auto.fold,
        FoldPlan::INDENT,
        "长尾语言没有 grammar，只能按缩进折"
    );
    assert_eq!(
        auto.comment,
        CommentSyntax::NONE,
        "语法集不告诉我们行注释前缀"
    );
    assert!(!auto.runs_as_process(), "自动档不给运行候选");
    assert!(auto.completion.is_empty(), "自动档不猜补全来源");

    // 它**不认领任何扩展名**：认领了就会把某个后缀从具体语言那里抢走
    // （它是宿主在 `by_path` 查表失败后的落点，不是查表结果）
    assert!(auto.extensions.is_empty(), "自动档不得认领扩展名");
    assert_eq!(registry.by_extension("auto").map(|p| p.id), None);

    // syntect 认得的配置格式各有一档（2026-12-04 扩表）：不再全靠自动档按文件名猜
    for (extension, id) in [
        ("toml", registry::TOML),
        ("yaml", registry::YAML),
        ("yml", registry::YAML),
        ("ini", registry::INI),
        ("cfg", registry::INI),
    ] {
        assert_eq!(
            registry.by_extension(extension).map(|p| p.id),
            Some(id),
            "{extension} 有独立档案，应被它认领"
        );
    }
    // 真的没有语法的三类仍留在纯文本
    for extension in ["txt", "log", "csv"] {
        assert_eq!(
            registry.by_extension(extension).map(|p| p.id),
            Some(registry::PLAIN),
            "{extension} 没有语法，留在纯文本"
        );
    }
    // 认不出的扩展名在注册表层面仍然是 `None`：兜底成自动档是宿主的显式一步
    assert_eq!(registry.by_path("config.unknownext").map(|p| p.id), None);
}

#[test]
fn tail_languages_claim_their_own_syntax_names() {
    let registry = LangRegistry::new();
    // 每一档长尾语言都必须是"指定语法名"的 syntect 档，且折叠按缩进、不接 LSP
    for profile in registry.all() {
        if let HighlightPlan::Syntect { syntax } = profile.highlight {
            assert_eq!(
                syntax.is_none(),
                profile.id == registry::AUTO,
                "{} 的 syntect 档必须带语法名（只有 auto 是 None）",
                profile.id.as_str()
            );
            if syntax.is_some() {
                assert_eq!(profile.fold, FoldPlan::INDENT, "{}", profile.label);
                assert_eq!(profile.lsp, LspPolicy::Off, "{}", profile.label);
                assert!(profile.runnables.is_empty(), "{}", profile.label);
            }
        }
    }
    // 同一后缀只能被一档认领这条不变式由 `no_extension_is_claimed_by_two_languages` 钉住，
    // 这里只管"哪一档是 syntect 指定语法名"。
}

#[test]
fn file_name_only_languages_are_recognized_by_full_name() {
    let registry = LangRegistry::new();
    assert_eq!(
        registry.by_path("D:\\work\\Dockerfile").map(|p| p.id),
        Some(registry::DOCKERFILE)
    );
    assert_eq!(
        registry.by_path("Makefile").map(|p| p.id),
        Some(registry::MAKEFILE)
    );
    // 扩展名口径不受影响：`x.yaml` 仍按扩展名命中 YAML
    assert_eq!(
        registry.by_path("x.yaml").map(|p| p.id),
        Some(registry::YAML)
    );
    // `CMakeLists.txt` 这类"全名不是档案、扩展名是 txt"的仍落纯文本（不猜）
    assert_eq!(
        registry.by_path("CMakeLists.txt").map(|p| p.id),
        Some(registry::PLAIN)
    );
}

#[test]
fn comment_syntax_reports_line_support() {
    assert!(CommentSyntax::SQL.has_line());
    assert!(CommentSyntax::HASH.has_line());
    assert!(CommentSyntax::SLASH.has_line(), "Rust 的 `//` 行注释");
    assert_eq!(CommentSyntax::SLASH.line, Some("//"));
    assert_eq!(CommentSyntax::SLASH.block, Some(("/*", "*/")));
    assert!(!CommentSyntax::HTML.has_line(), "HTML 块注释没有行前缀");
    assert!(!CommentSyntax::NONE.has_line());
}
