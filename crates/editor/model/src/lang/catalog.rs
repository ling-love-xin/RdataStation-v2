// 责任: 长尾语言的档案表——本构建**不编 grammar** 的那些语言（YAML / TOML / XML / HTML /
// JS / TS / Go / Java / …）在这里各有一档，着色交给 syntect（`two-face` 的 `.sublime-syntax` 集），
// 折叠按缩进、注释按各自的行/块前缀。核心七档（plain / auto / sql / python / json / markdown /
// rust）留在 `registry.rs`，本文件只放"靠语法集而不是语法树"的那一批。
//
// 边界（与 `registry.rs` 同口径）：
//   - 表是编译期常量，查表不分配；运行期不改表。
//   - 每档的 `highlight` 必须是 `HighlightPlan::Syntect { syntax: Some(名字) }`，名字取自
//     `two-face::syntax::extra_newlines()` 的**真实**语法名（`YAML` / `C++` / `Protocol Buffer` …）。
//     写错名字不会崩，只会上不了色——所以 `crates/editor/ui/tests/syntect_catalog.rs` 逐个核对，
//     谁也不许凭记忆添一档。
//   - `fold` 一律 `INDENT`：没有语法树，只能按缩进折（与 `auto` 档同一口径）。
//   - 没有 `runnables`：这些语言的"执行"不在编辑器里（批处理 / 脚本由用户自己开终端），
//     给的话就是一条跑不起来的菜单项。
//   - 单文件着色的上限沿用 `SyntectHighlighter::SYNTECT_SYNC_MAX_BYTES`（64 KiB）：
//     超限不上色、只留折叠，这是 syntect 没有增量 API 的直接后果。
//
// 不拆理由: 31 档是**同一张表**——`BUILTINS` 的顺序同时决定"按扩展名查表谁先命中"，
// 拆成多个文件会让查表顺序横跨文件（改一个扩展名要同时看两处），断言也说不清属于哪一段。
// 表里没有逻辑，只有数据（每档一段常量），实际密度很低。

use crate::fold::FoldPlan;
use crate::ids::LangId;
use crate::indent::IndentRules;
use crate::lang::{CommentSyntax, HighlightPlan, LangProfile, LspPolicy};

pub const YAML: LangId = LangId::new("yaml");
pub const TOML: LangId = LangId::new("toml");
pub const INI: LangId = LangId::new("ini");
pub const PROPERTIES: LangId = LangId::new("properties");
pub const XML: LangId = LangId::new("xml");
pub const HTML: LangId = LangId::new("html");
pub const CSS: LangId = LangId::new("css");
pub const SCSS: LangId = LangId::new("scss");
pub const JAVASCRIPT: LangId = LangId::new("javascript");
pub const TYPESCRIPT: LangId = LangId::new("typescript");
pub const TSX: LangId = LangId::new("tsx");
pub const SHELL: LangId = LangId::new("shell");
pub const BATCH: LangId = LangId::new("batch");
pub const DOCKERFILE: LangId = LangId::new("dockerfile");
pub const MAKEFILE: LangId = LangId::new("makefile");
pub const DIFF: LangId = LangId::new("diff");
pub const GO: LangId = LangId::new("go");
pub const JAVA: LangId = LangId::new("java");
pub const KOTLIN: LangId = LangId::new("kotlin");
pub const C: LangId = LangId::new("c");
pub const CPP: LangId = LangId::new("cpp");
pub const CSHARP: LangId = LangId::new("csharp");
pub const PHP: LangId = LangId::new("php");
pub const RUBY: LangId = LangId::new("ruby");
pub const LUA: LangId = LangId::new("lua");
pub const SCALA: LangId = LangId::new("scala");
pub const SWIFT: LangId = LangId::new("swift");
pub const R: LangId = LangId::new("r");
pub const GRAPHQL: LangId = LangId::new("graphql");
pub const PROTOBUF: LangId = LangId::new("protobuf");
pub const TERRAFORM: LangId = LangId::new("terraform");

/// Batch 的行注释是 `REM`（不是符号）：`Ctrl+/` 会写成 `REM 原行`
const BATCH_COMMENT: CommentSyntax = CommentSyntax {
    line: Some("REM"),
    block: None,
};

pub const YAML_PROFILE: LangProfile = LangProfile {
    id: YAML,
    label: "YAML",
    extensions: &["yaml", "yml"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("YAML"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HASH,
    fold: FoldPlan::INDENT,
};

pub const TOML_PROFILE: LangProfile = LangProfile {
    id: TOML,
    label: "TOML",
    extensions: &["toml"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("TOML"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HASH,
    fold: FoldPlan::INDENT,
};

/// INI / 配置：语法集里同一门也认 `reg` / `desktop` 这些；这里只认领最常见的三个后缀，
/// 不抢 `.conf`（那多半是 nginx / 各种服务的自有格式，按扩展名猜会把它们染成 INI）
pub const INI_PROFILE: LangProfile = LangProfile {
    id: INI,
    label: "INI",
    extensions: &["ini", "cfg", "inf"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("INI"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HASH,
    fold: FoldPlan::INDENT,
};

pub const PROPERTIES_PROFILE: LangProfile = LangProfile {
    id: PROPERTIES,
    label: "Properties",
    extensions: &["properties"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Java Properties"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HASH,
    fold: FoldPlan::INDENT,
};

pub const XML_PROFILE: LangProfile = LangProfile {
    id: XML,
    label: "XML",
    extensions: &["xml", "xsd", "xslt", "svg", "xaml", "rss"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("XML"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HTML,
    fold: FoldPlan::INDENT,
};

pub const HTML_PROFILE: LangProfile = LangProfile {
    id: HTML,
    label: "HTML",
    extensions: &["html", "htm", "xhtml"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("HTML"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HTML,
    fold: FoldPlan::INDENT,
};

/// CSS 只有块注释：`CommentSyntax::BLOCK_C`（写成 `//` 会把样式表写坏）
pub const CSS_PROFILE: LangProfile = LangProfile {
    id: CSS,
    label: "CSS",
    extensions: &["css"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("CSS"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::BLOCK_C,
    fold: FoldPlan::INDENT,
};

pub const SCSS_PROFILE: LangProfile = LangProfile {
    id: SCSS,
    label: "SCSS",
    extensions: &["scss"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("SCSS"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    // SCSS 两种都合法（`//` 与 `/* */`）
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

pub const JAVASCRIPT_PROFILE: LangProfile = LangProfile {
    id: JAVASCRIPT,
    label: "JavaScript",
    extensions: &["js", "mjs", "cjs"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("JavaScript"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

pub const TYPESCRIPT_PROFILE: LangProfile = LangProfile {
    id: TYPESCRIPT,
    label: "TypeScript",
    extensions: &["ts", "mts", "cts"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("TypeScript"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

/// `.tsx` 在语法集里是独立一门（`TypeScriptReact`）
pub const TSX_PROFILE: LangProfile = LangProfile {
    id: TSX,
    label: "TSX",
    extensions: &["tsx"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("TypeScriptReact"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

pub const SHELL_PROFILE: LangProfile = LangProfile {
    id: SHELL,
    label: "Shell",
    extensions: &["sh", "bash", "zsh"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Bourne Again Shell (bash)"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HASH,
    fold: FoldPlan::INDENT,
};

/// Windows 批处理：行注释是 `REM`（`::` 是同义但非官方写法，这里只用 `REM`）
pub const BATCH_PROFILE: LangProfile = LangProfile {
    id: BATCH,
    label: "Batch",
    extensions: &["bat", "cmd"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Batch File"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: BATCH_COMMENT,
    fold: FoldPlan::INDENT,
};

/// `Dockerfile` 没有扩展名，靠**整个文件名**命中（`LangRegistry::by_path` 先比全名）；
/// `containerfile` 是同一格式的另一个标准叫法
pub const DOCKERFILE_PROFILE: LangProfile = LangProfile {
    id: DOCKERFILE,
    label: "Dockerfile",
    extensions: &["dockerfile", "containerfile"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Dockerfile"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HASH,
    fold: FoldPlan::INDENT,
};

/// Makefile 的缩进是**制表符**，写成空格会让规则失效——这条是硬约束，不是风格偏好
pub const MAKEFILE_PROFILE: LangProfile = LangProfile {
    id: MAKEFILE,
    label: "Makefile",
    extensions: &["makefile", "mk", "make"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Makefile"),
    },
    indent: IndentRules::tabs(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HASH,
    fold: FoldPlan::INDENT,
};

/// 补丁文件不能"加注释"：`Ctrl+/` 会把 diff 写坏，所以 `CommentSyntax::NONE`
pub const DIFF_PROFILE: LangProfile = LangProfile {
    id: DIFF,
    label: "Diff",
    extensions: &["diff", "patch"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Diff"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::NONE,
    fold: FoldPlan::INDENT,
};

/// Go 官方风格是制表符（`gofmt` 强制）
pub const GO_PROFILE: LangProfile = LangProfile {
    id: GO,
    label: "Go",
    extensions: &["go"],
    highlight: HighlightPlan::Syntect { syntax: Some("Go") },
    indent: IndentRules::tabs(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

pub const JAVA_PROFILE: LangProfile = LangProfile {
    id: JAVA,
    label: "Java",
    extensions: &["java"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Java"),
    },
    indent: IndentRules::new(4, false),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

pub const KOTLIN_PROFILE: LangProfile = LangProfile {
    id: KOTLIN,
    label: "Kotlin",
    extensions: &["kt", "kts"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Kotlin"),
    },
    indent: IndentRules::new(4, false),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

pub const C_PROFILE: LangProfile = LangProfile {
    id: C,
    label: "C",
    extensions: &["c", "h"],
    highlight: HighlightPlan::Syntect { syntax: Some("C") },
    indent: IndentRules::new(4, false),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

pub const CPP_PROFILE: LangProfile = LangProfile {
    id: CPP,
    label: "C++",
    extensions: &["cpp", "cc", "cxx", "c++", "hpp", "hh", "hxx"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("C++"),
    },
    indent: IndentRules::new(4, false),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

pub const CSHARP_PROFILE: LangProfile = LangProfile {
    id: CSHARP,
    label: "C#",
    extensions: &["cs"],
    highlight: HighlightPlan::Syntect { syntax: Some("C#") },
    indent: IndentRules::new(4, false),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

pub const PHP_PROFILE: LangProfile = LangProfile {
    id: PHP,
    label: "PHP",
    extensions: &["php"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("PHP"),
    },
    indent: IndentRules::new(4, false),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

pub const RUBY_PROFILE: LangProfile = LangProfile {
    id: RUBY,
    label: "Ruby",
    extensions: &["rb"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Ruby"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HASH,
    fold: FoldPlan::INDENT,
};

pub const LUA_PROFILE: LangProfile = LangProfile {
    id: LUA,
    label: "Lua",
    extensions: &["lua"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Lua"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::DASH_BLOCK,
    fold: FoldPlan::INDENT,
};

pub const SCALA_PROFILE: LangProfile = LangProfile {
    id: SCALA,
    label: "Scala",
    extensions: &["scala", "sc"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Scala"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

pub const SWIFT_PROFILE: LangProfile = LangProfile {
    id: SWIFT,
    label: "Swift",
    extensions: &["swift"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Swift"),
    },
    indent: IndentRules::new(4, false),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

pub const R_PROFILE: LangProfile = LangProfile {
    id: R,
    label: "R",
    extensions: &["r"],
    highlight: HighlightPlan::Syntect { syntax: Some("R") },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HASH,
    fold: FoldPlan::INDENT,
};

pub const GRAPHQL_PROFILE: LangProfile = LangProfile {
    id: GRAPHQL,
    label: "GraphQL",
    extensions: &["graphql", "gql"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("GraphQL"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HASH,
    fold: FoldPlan::INDENT,
};

pub const PROTOBUF_PROFILE: LangProfile = LangProfile {
    id: PROTOBUF,
    label: "Protobuf",
    extensions: &["proto"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Protocol Buffer"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

pub const TERRAFORM_PROFILE: LangProfile = LangProfile {
    id: TERRAFORM,
    label: "Terraform",
    extensions: &["tf", "tfvars", "hcl"],
    highlight: HighlightPlan::Syntect {
        syntax: Some("Terraform"),
    },
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::SLASH,
    fold: FoldPlan::INDENT,
};

/// 本表全部档案（顺序 = `BUILTINS` 里"按扩展名谁先命中"的顺序，与 `registry.rs` 拼在一起）
pub const PROFILES: &[LangProfile] = &[
    YAML_PROFILE,
    TOML_PROFILE,
    INI_PROFILE,
    PROPERTIES_PROFILE,
    XML_PROFILE,
    HTML_PROFILE,
    CSS_PROFILE,
    SCSS_PROFILE,
    JAVASCRIPT_PROFILE,
    TYPESCRIPT_PROFILE,
    TSX_PROFILE,
    SHELL_PROFILE,
    BATCH_PROFILE,
    DOCKERFILE_PROFILE,
    MAKEFILE_PROFILE,
    DIFF_PROFILE,
    GO_PROFILE,
    JAVA_PROFILE,
    KOTLIN_PROFILE,
    C_PROFILE,
    CPP_PROFILE,
    CSHARP_PROFILE,
    PHP_PROFILE,
    RUBY_PROFILE,
    LUA_PROFILE,
    SCALA_PROFILE,
    SWIFT_PROFILE,
    R_PROFILE,
    GRAPHQL_PROFILE,
    PROTOBUF_PROFILE,
    TERRAFORM_PROFILE,
];
