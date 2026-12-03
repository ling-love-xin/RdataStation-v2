// 责任: editor-model 的 L1 单测（语言注册表：内建档案、按 id/扩展名/路径查表、能力链）。

use rds_editor_model::fold::FoldPlan;
use rds_editor_model::lang::{
    registry, CommentSyntax, CompletionSource, HighlightPlan, LangProfile, LspPolicy,
};
use rds_editor_model::lang::registry::LangRegistry;

#[test]
fn every_builtin_is_registered_with_a_distinct_id() {
    let all = LangRegistry::new().all();
    assert_eq!(all.len(), 7, "plain / auto / sql / python / json / markdown / rust");
    let mut ids: Vec<&str> = all.iter().map(|profile| profile.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 7, "id 必须互不相同: {ids:?}");
    assert_eq!(LangRegistry::new().get(registry::PLAIN).map(|p| p.label), Some("纯文本"));
    assert_eq!(
        LangRegistry::new().get(registry::AUTO).map(|p| p.label),
        Some("自动（按扩展名）")
    );
    assert_eq!(LangRegistry::new().get(registry::SQL).map(|p| p.label), Some("SQL"));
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
    let json = LangRegistry::new().get(registry::JSON).expect("json 已注册");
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
    assert_eq!(registry.resolve("  Python ").map(|p| p.id), Some(registry::PYTHON));
    // 扩展名风格的名字也认（`.rdsnote` 里可能存的是这种短名）
    assert_eq!(registry.resolve("py").map(|p| p.id), Some(registry::PYTHON));
    assert_eq!(registry.resolve("").map(|p| p.id), None);
    assert_eq!(registry.resolve("rust").map(|p| p.id), Some(registry::RUST), "Rust 已建档");
    assert_eq!(registry.resolve("go").map(|p| p.id), None, "未编 grammar 的语言不兜底");
}

#[test]
fn by_extension_ignores_a_leading_dot_and_case() {
    let registry = LangRegistry::new();
    assert_eq!(registry.by_extension(".SQL").map(|p| p.id), Some(registry::SQL));
    assert_eq!(registry.by_extension("psql").map(|p| p.id), Some(registry::SQL));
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
    assert_eq!(registry.by_path("/home/dir.with.dot/file").map(|p| p.id), None);
    assert_eq!(registry.by_path("script.py").map(|p| p.id), Some(registry::PYTHON));
}

#[test]
fn sql_profile_has_no_lsp_no_process_run_and_uses_its_own_lexer() {
    let sql = LangRegistry::new().get(registry::SQL).expect("sql 已注册");
    assert_eq!(sql.lsp, LspPolicy::Off, "v1 不引 SQL 专用语言服务（D11）");
    assert!(matches!(sql.highlight, HighlightPlan::Sql { .. }));
    assert!(!sql.runs_as_process(), "SQL 的执行目标是连接，不是进程");
    assert_eq!(sql.completion_chain(), vec![CompletionSource::Builtin]);
    assert_eq!(sql.comment, CommentSyntax::SQL);
    assert_eq!(sql.fold, FoldPlan::SQL);
}

#[test]
fn python_profile_allows_lsp_and_offers_a_runnable_with_a_file_placeholder() {
    let python = LangRegistry::new().get(registry::PYTHON).expect("python 已注册");
    assert!(python.lsp.is_on());
    assert!(python.lsp.autostarts(), "打开 .py 就拉语言服务");
    let launch = python.lsp.launch().expect("On 必须带 launch");
    assert_eq!(launch.command, "jedi-language-server");
    assert_eq!(launch.language_id, "python");
    assert!(launch.fallback.is_some(), "0.4x 起没有 __main__，必须留回退方式");

    assert!(python.runs_as_process());
    let run = python.runnables[0];
    assert_eq!(run.program, "python");
    assert!(run.args.contains(&rds_editor_model::lang::RunCandidate::FILE_PLACEHOLDER));
    assert_eq!(python.indent.tab_size(), 4, "PEP 8");
    assert_eq!(python.fold, FoldPlan::CODE);
}

#[test]
fn turning_lsp_off_removes_it_from_the_completion_chain() {
    let without = LangProfile {
        lsp: LspPolicy::Off,
        ..registry::PYTHON_PROFILE
    };
    assert_eq!(without.completion_chain(), Vec::new(), "Off 时链里不再有 LSP 源");
    // 反过来：On 时它就在链里
    assert_eq!(
        registry::PYTHON_PROFILE.completion_chain(),
        vec![CompletionSource::Lsp]
    );
}

#[test]
fn plain_is_deliberately_light_and_markdown_highlights_by_grammar() {
    let plain = LangRegistry::new().get(registry::PLAIN).expect("plain 已注册");
    assert!(plain.highlight.is_none());
    assert_eq!(plain.fold, FoldPlan::NONE);
    assert_eq!(plain.comment, CommentSyntax::NONE);
    assert!(plain.completion.is_empty());

    // Markdown 不再是"只折不上色"：本构建编了 `tree-sitter-markdown`（含 inline 子语法）
    let markdown = LangRegistry::new().get(registry::MARKDOWN).expect("markdown 已注册");
    assert_eq!(markdown.highlight, HighlightPlan::TreeSitter { lang: "markdown" });
    assert_eq!(markdown.fold, FoldPlan::INDENT, "折叠口径未变：仍按缩进折");
    assert_eq!(markdown.comment, CommentSyntax::HTML);
}

#[test]
fn rust_profile_is_grammar_backed_without_lsp_or_run() {
    let rust = LangRegistry::new().get(registry::RUST).expect("rust 已注册");
    assert_eq!(
        rust.highlight,
        HighlightPlan::TreeSitter { lang: "rust" },
        "插件是 Rust 写的，`.rs` 必须按 grammar 上色"
    );
    assert_eq!(rust.fold, FoldPlan::CODE, "括号 + 缩进，与 Rust 代码块同口径");
    assert_eq!(rust.comment, CommentSyntax::SLASH);
    assert_eq!(rust.indent.tab_size(), 4, "rustfmt 默认 4 空格");
    assert_eq!(rust.lsp, LspPolicy::Off, "不接 rust-analyzer（v1 不引语言服务）");
    assert!(!rust.runs_as_process(), "插件构建归插件系统，不是编辑器运行候选");
    assert_eq!(LangRegistry::new().by_path("src/lib.rs").map(|p| p.id), Some(registry::RUST));
}

#[test]
fn auto_profile_is_the_syntect_fallback_for_unrecognized_extensions() {
    let registry = LangRegistry::new();
    let auto = registry.get(registry::AUTO).expect("auto 已注册");
    assert_eq!(auto.highlight, HighlightPlan::Syntect, "自动档按文件名查 syntect 语法");
    assert_eq!(auto.fold, FoldPlan::INDENT, "长尾语言没有 grammar，只能按缩进折");
    assert_eq!(auto.comment, CommentSyntax::NONE, "语法集不告诉我们行注释前缀");
    assert!(!auto.runs_as_process(), "自动档不给运行候选");
    assert!(auto.completion.is_empty(), "自动档不猜补全来源");

    // 它**不认领任何扩展名**：认领了就会把某个后缀从具体语言那里抢走
    // （它是宿主在 `by_path` 查表失败后的落点，不是查表结果）
    assert!(auto.extensions.is_empty(), "自动档不得认领扩展名");
    assert_eq!(registry.by_extension("auto").map(|p| p.id), None);

    // syntect 认得的配置格式不再落进纯文本（纯文本 = 用户主动关色）
    for extension in ["toml", "yaml", "yml", "ini"] {
        assert_eq!(
            registry.by_extension(extension).map(|p| p.id),
            None,
            "{extension} 应由自动档按语法集上色，不该被纯文本认领"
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
fn comment_syntax_reports_line_support() {
    assert!(CommentSyntax::SQL.has_line());
    assert!(CommentSyntax::HASH.has_line());
    assert!(CommentSyntax::SLASH.has_line(), "Rust 的 `//` 行注释");
    assert_eq!(CommentSyntax::SLASH.line, Some("//"));
    assert_eq!(CommentSyntax::SLASH.block, Some(("/*", "*/")));
    assert!(!CommentSyntax::HTML.has_line(), "HTML 块注释没有行前缀");
    assert!(!CommentSyntax::NONE.has_line());
}
