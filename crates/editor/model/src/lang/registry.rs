// 责任: 语言注册表——内建核心档案（plain / auto / sql / python / json / markdown / rust）+
// 长尾档案（`catalog` 里那 31 门 syntect 语言）+ 三种查表方式（按 id、按扩展名、按路径）；
// 查不到就是 `None`，不静默兜底成别的语言。
//
// 边界（设计 §7 / §10.2）：
//   - 表是编译期常量，查表不分配；运行期不改表（要加语言是编译期动作，不是配置项）。
//   - `resolve` 给"从文件里读到任意语言名"的路径用（`.rdsnote` 的 `language` 字段、v1 迁移）：
//     查不到返回 `None`，由调用方决定报错还是降级——本层不替它选默认值。
//   - 默认值都是**现状可复述**：`plain` 不折不上色；`sql` 折括号 + `CASE/BEGIN/END`、
//     走 SQL 词法器、不引 LSP（D11 拍板）；`python` 折括号 + 缩进、LSP 首选
//     `jedi-language-server`；`markdown` / `rust` 走 tree-sitter 着色（见各自档案）。
//   - 2026-12-03 收口：本构建只编 `tree-sitter`（基础 + json）、`-sql` / `-python` /
//     `-rust` / `-markdown` 五份 grammar，**不为了长尾语言把 30+ grammar 编进二进制**。
//   - 2026-12-04 扩表：长尾语言不再"只能走 `auto`"，而是各有一档档案（`lang::catalog`）：
//     着色仍走 syntect，但**语法名写在档案里**（`HighlightPlan::Syntect { syntax: Some(…) }`）——
//     状态栏能显示"YAML"这样的真语言名，显式选它也真的按它上色，不必依赖文件名。
//   - `auto` 仍是"认不出别的档时"的落点（`Syntect { syntax: None }`，按文件名查语法）。

use crate::fold::FoldPlan;
use crate::ids::LangId;
use crate::indent::IndentRules;
use crate::lang::catalog;
use crate::lang::dialect::SqlDialect;
use crate::lang::{
    CommentSyntax, CompletionSource, HighlightPlan, LangProfile, LspFallback, LspLaunch, LspPolicy,
    RunCandidate,
};

/// 长尾语言的 id 常量与档案由 `catalog` 定义，这里原样再导出：
/// 调用方只认 `registry::` 一个入口（`registry::YAML` / `registry::YAML_PROFILE`），
/// 不必知道"核心七档"与"长尾三十一档"分了两张表。
pub use crate::lang::catalog::*;

/// 语言 id 常量（唯一拼写点；`spec::preset` 与本表都从这里取）
pub const PLAIN: LangId = LangId::new("plain");
pub const AUTO: LangId = LangId::new("auto");
pub const SQL: LangId = LangId::new("sql");
pub const PYTHON: LangId = LangId::new("python");
pub const JSON: LangId = LangId::new("json");
pub const MARKDOWN: LangId = LangId::new("markdown");
pub const RUST: LangId = LangId::new("rust");

/// SQL 扩展名（沿用现状 `mode::SQL_EXTENSIONS` 的清单）
const SQL_EXTENSIONS: &[&str] = &["sql", "mysql", "pgsql", "psql", "ddl", "tsql"];
const PYTHON_EXTENSIONS: &[&str] = &["py", "pyw"];
/// JSON 家族（`jsonc` / `geojson` 共用同一份 grammar 与同一套折叠口径）
const JSON_EXTENSIONS: &[&str] = &["json", "jsonc", "geojson"];
const MARKDOWN_EXTENSIONS: &[&str] = &["md", "markdown", "mdown"];
/// Rust 源码（插件是 Rust 写的，打开插件目录里的 `.rs` 要能看清语法）
const RUST_EXTENSIONS: &[&str] = &["rs"];
/// 长尾语言（YAML / TOML / XML / JS / Go / Java …）在 `catalog` 里各自认领扩展名，
/// 纯文本只留"真的没有语法"的三类：`txt` / `log` / `csv`（列分隔靠阅读，不靠着色）。
/// `json` / `yaml` / `yml` / `toml` / `ini` 都不在这里——它们各有自己的档案。
const PLAIN_EXTENSIONS: &[&str] = &["txt", "log", "csv"];
/// 自动档**不认领任何扩展名**：它是"认不出别的档时"的落点，由宿主在按路径查表失败后显式选它。
/// 一旦它认领扩展名，`by_extension` 就会把某个后缀从具体语言那里抢走。
const AUTO_EXTENSIONS: &[&str] = &[];

/// `jedi-language-server` 的首选与回退（现状 `ports/editor_lsp.rs` 实测口径：
/// 0.4x 起包内没有 `__main__`，`python -m jedi_language_server` 会 "No module named ...__main__"）
///
/// 现在是**备用档案**：Python 的语言服务策略已降为 `Off`（见 `PYTHON_PROFILE` 注释）——
/// 起进程的驱动（spawn / 读写循环 / 事件回填）还没写，先不摆一份兑现不了的承诺。
/// 驱动落地时把这里的 `pub` 收回、在档案里写回 `LspPolicy::On { launch: JEDI, autostart }` 即可。
pub const JEDI: LspLaunch = LspLaunch {
    language_id: "python",
    command: "jedi-language-server",
    args: &[],
    fallback: Some(LspFallback {
        command: "python",
        args: &["-m", "jedi_language_server"],
    }),
};

const PYTHON_RUN: &[RunCandidate] = &[RunCandidate {
    label: "用 Python 运行",
    program: "python",
    // `-u` 不缓冲：stdout 要按行流式回灌到输出面板
    args: &["-u", RunCandidate::FILE_PLACEHOLDER],
}];

const PYTHON_COMPLETION: &[CompletionSource] = &[CompletionSource::Lsp];
const SQL_COMPLETION: &[CompletionSource] = &[CompletionSource::Builtin];

pub const PLAIN_PROFILE: LangProfile = LangProfile {
    id: PLAIN,
    label: "纯文本",
    extensions: PLAIN_EXTENSIONS,
    highlight: HighlightPlan::None,
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::NONE,
    fold: FoldPlan::NONE,
};

/// 自动（按扩展名）：认不出的后缀落在这里，按**文件名**去 syntect 的语法集里查一门来着色。
///
/// 与 `纯文本` 的分工是显式的：纯文本是"用户主动关色"（`HighlightPlan::None`，查什么都不上），
/// 自动是"我不知道这是什么，但语法集可能知道"（语法集也查不到时才什么都不上）。
/// 这与 VSCode 的 `files.associations` + 显式 override 同一模型。
///
/// 折叠取 `INDENT`：长尾语言没有 grammar，只能按缩进折（与 VSCode 无 provider 时的兜底同口径）。
pub const AUTO_PROFILE: LangProfile = LangProfile {
    id: AUTO,
    label: "自动（按扩展名）",
    extensions: AUTO_EXTENSIONS,
    highlight: HighlightPlan::Syntect { syntax: None },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::NONE,
    fold: FoldPlan::INDENT,
};

pub const SQL_PROFILE: LangProfile = LangProfile {
    id: SQL,
    label: "SQL",
    extensions: SQL_EXTENSIONS,
    highlight: HighlightPlan::Sql {
        dialect: SqlDialect::Generic,
    },
    indent: IndentRules::spaces_2(),
    completion: SQL_COMPLETION,
    // 语言服务 = 内置引擎（`editor_services::sql` 的目录缓存 / 补全 / 诊断，用户 2026-12-04 口径）：
    // 不拉外部进程，但也不能说"没有语言服务"——`Off` 留给真正什么都不提供的那几档
    lsp: LspPolicy::Builtin,
    // SQL 的执行目标是连接，不是进程：这里没有运行候选
    runnables: &[],
    comment: CommentSyntax::SQL,
    fold: FoldPlan::SQL,
};

pub const PYTHON_PROFILE: LangProfile = LangProfile {
    id: PYTHON,
    label: "Python",
    extensions: PYTHON_EXTENSIONS,
    highlight: HighlightPlan::TreeSitter { lang: "python" },
    // PEP 8：4 空格
    indent: IndentRules::new(4, false),
    completion: PYTHON_COMPLETION,
    // 语言服务：**暂为 Off**（2026-12-06 据实降档）。外部 LSP 的协议层（framing / client /
    // launch / parse）与状态机（`editor_services::lsp`）都在，但**没有驱动**——拉进程、读写
    // 循环、把 completion/definition 回填内核槽位这一层没写，`LspHub` 在生产里零构造。
    // 写 `On { autostart: true }` 的代价是：状态栏永远「未就绪」、`editor.toggle-lsp` 摆一个
    // 按了没反应的开关（宿主对这个标签没有处理器）。据实降 `Off`：状态栏不摆语言服务、
    // 开关按 `lsp_switchable` 谓词自动收起，用户看到的与系统实际能做的一致。
    // 驱动落地后改回 `LspPolicy::On { launch: JEDI, autostart: true }`（档案一行）。
    lsp: LspPolicy::Off,
    runnables: PYTHON_RUN,
    comment: CommentSyntax::HASH,
    fold: FoldPlan::CODE,
};

/// JSON：本构建编进了 `tree-sitter-json`（`gpui-kit` 的 `tree-sitter` 特性 → `Language::all()`
/// 含 `json`），所以它不再落进纯文本，而是真上色 + 按括号折叠。
///
/// 注释口径取 `NONE`：标准 JSON 没有注释，`Ctrl+/` 往 `{}` 里写 `//` 会直接写坏文件；
/// `jsonc` 的注释由 grammar 自己着色，不需要行注释前缀。
pub const JSON_PROFILE: LangProfile = LangProfile {
    id: JSON,
    label: "JSON",
    extensions: JSON_EXTENSIONS,
    highlight: HighlightPlan::TreeSitter { lang: "json" },
    // JSON 生态的通行缩进是 2 空格（`prettier` / `JSON.stringify(v, null, 2)` 同口径）
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::NONE,
    fold: FoldPlan::CODE,
};

pub const MARKDOWN_PROFILE: LangProfile = LangProfile {
    id: MARKDOWN,
    label: "Markdown",
    extensions: MARKDOWN_EXTENSIONS,
    // 本构建编进了 `tree-sitter-markdown`（markdown + markdown_inline 两份 grammar），
    // 标题 / 强调 / 代码围栏由 grammar 自己给样式；行内元素靠 inline 那份，不需要另开特性。
    highlight: HighlightPlan::TreeSitter { lang: "markdown" },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HTML,
    // 折叠仍按缩进：markdown 的块语义（标题层级）没有走 grammar，改成标题折叠是另一刀，
    // 这里先保持"缩进折"这个可复述的现状。
    fold: FoldPlan::INDENT,
};

/// Rust：插件源码（`plugins/*/src/*.rs`）要用得上，所以本构建编了 `tree-sitter-rust`。
///
/// 只做"看得懂 + 折得动"：不接 rust-analyzer（`LspPolicy::Off`），也没有 `cargo run`
/// 这类运行候选——插件构建走插件系统自己的流程，不是编辑器进程后端。
pub const RUST_PROFILE: LangProfile = LangProfile {
    id: RUST,
    label: "Rust",
    extensions: RUST_EXTENSIONS,
    highlight: HighlightPlan::TreeSitter { lang: "rust" },
    // rustfmt 默认 4 空格
    indent: IndentRules::new(4, false),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::CODE,
};

/// 注册顺序（`plain` 固定第一）。状态栏语言列表另行按展示名排序，
/// 本表顺序只保证"纯文本永远在最前"、"`auto` 紧挨其后"和"id 查表稳定"；
/// 同时它也是 `by_extension` 的命中顺序——同一后缀只允许出现在一档里（有测试钉住）。
pub const BUILTINS: &[LangProfile] = &[
    PLAIN_PROFILE,
    AUTO_PROFILE,
    SQL_PROFILE,
    PYTHON_PROFILE,
    JSON_PROFILE,
    MARKDOWN_PROFILE,
    RUST_PROFILE,
    // 长尾语言：着色走 syntect，语法名写在档案里（见 `catalog`）
    catalog::YAML_PROFILE,
    catalog::TOML_PROFILE,
    catalog::INI_PROFILE,
    catalog::PROPERTIES_PROFILE,
    catalog::XML_PROFILE,
    catalog::HTML_PROFILE,
    catalog::CSS_PROFILE,
    catalog::SCSS_PROFILE,
    catalog::JAVASCRIPT_PROFILE,
    catalog::TYPESCRIPT_PROFILE,
    catalog::TSX_PROFILE,
    catalog::SHELL_PROFILE,
    catalog::BATCH_PROFILE,
    catalog::DOCKERFILE_PROFILE,
    catalog::MAKEFILE_PROFILE,
    catalog::DIFF_PROFILE,
    catalog::GO_PROFILE,
    catalog::JAVA_PROFILE,
    catalog::KOTLIN_PROFILE,
    catalog::C_PROFILE,
    catalog::CPP_PROFILE,
    catalog::CSHARP_PROFILE,
    catalog::PHP_PROFILE,
    catalog::RUBY_PROFILE,
    catalog::LUA_PROFILE,
    catalog::SCALA_PROFILE,
    catalog::SWIFT_PROFILE,
    catalog::R_PROFILE,
    catalog::GRAPHQL_PROFILE,
    catalog::PROTOBUF_PROFILE,
    catalog::TERRAFORM_PROFILE,
];

/// 语言注册表（无状态：只有一张编译期常量表）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LangRegistry;

impl LangRegistry {
    pub const fn new() -> Self {
        Self
    }

    pub fn all(&self) -> &'static [LangProfile] {
        BUILTINS
    }

    /// 按 id 精确查
    pub fn get(&self, id: LangId) -> Option<&'static LangProfile> {
        BUILTINS.iter().find(|profile| profile.id == id)
    }

    /// 按语言名查（大小写不敏感）；给"从文件里读到的语言名"用
    ///
    /// 也认扩展名风格的名字（`py` → `python`），但**不**兜底成任何默认语言。
    pub fn resolve(&self, name: &str) -> Option<&'static LangProfile> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        BUILTINS
            .iter()
            .find(|profile| profile.id.as_str().eq_ignore_ascii_case(trimmed))
            .or_else(|| self.by_extension(trimmed))
    }

    /// 按扩展名查（不带点、大小写不敏感）
    pub fn by_extension(&self, extension: &str) -> Option<&'static LangProfile> {
        let extension = extension.trim_start_matches('.').to_ascii_lowercase();
        if extension.is_empty() {
            return None;
        }
        BUILTINS.iter().find(|profile| {
            profile
                .extensions
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(&extension))
        })
    }

    /// 按路径查：**先看整个文件名，再看最后一个点之后的扩展名**
    ///
    /// 两种口径各解决一类文件：
    ///   - `Dockerfile` / `Makefile` 这类"文件名即语言"的没有扩展名，只能按全名命中
    ///     （档案里把 `dockerfile` / `makefile` 写在 `extensions` 里，全名比对是同一个表）；
    ///   - `a.sql` / `x.yaml` 走扩展名。
    ///
    /// 全名优先是刻意的：`CMakeLists.txt` 的扩展名是 `txt`，若先按扩展名查就会落进纯文本。
    pub fn by_path(&self, path: &str) -> Option<&'static LangProfile> {
        let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        self.by_extension(file_name)
            .or_else(|| match file_name.rsplit_once('.') {
                Some((_, extension)) => self.by_extension(extension),
                None => None,
            })
    }
}
