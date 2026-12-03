// 责任: 语言档案 `LangProfile` 的契约（高亮 / 缩进 / 补全 / LSP 策略 / 可运行项 / 注释 / 折叠）。
//
// 边界（设计 §7）：
//   - 这里只放**语言能力**，不放文档内容、不放执行器选择：文档靠 `DocSpec` 说"我是哪个语言"，
//     会话靠 `SessionBind` 说"我跑在哪"，三者互不代答。
//   - LSP 是**可关闭的能力**（对齐 Zed）：`Off` 是正常值，不是异常；`On` 只是"允许启动"，
//     起不来 / 崩了要由 runtime 降级回 `Off` 并记原因，本层不假装可用。
//   - 表是编译期常量：补全源、可运行项都是 `&'static [..]`（查表不分配），注册表见 `registry`。

use crate::fold::FoldPlan;
use crate::ids::LangId;
use crate::indent::IndentRules;
use dialect::SqlDialect;

pub mod catalog;
pub mod dialect;
pub mod quick_open;
pub mod registry;

/// 语言服务策略（四态：`Off` / `On` 未就绪 / `On` 就绪 / `On` 崩了→降级，见设计 §7.1）
///
/// 另有 `Builtin` 一档：语言服务由**进程内的内置引擎**提供（SQL 的目录缓存 / 补全 / 诊断
/// 就在 `editor_services::sql` 里），不起外部进程、也没有握手与就绪态。
/// 用户口径（2026-12-04）：「LSP = 内置引擎」——不是"没有语言服务"，而是"语言服务在本进程里"。
/// 所以 `Off`（明确不提供）与 `Builtin`（内置引擎提供）必须分开表达，
/// 状态栏也不能把 SQL 说成"语言服务未启用"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LspPolicy {
    /// 不启动进程、也没有内置引擎：补全只剩 `completion` 表里列出的内置项
    Off,
    /// 内置引擎（进程内）：不拉外部服务，语义能力表由引擎自己给（见 `LangProfile::completion`）
    Builtin,
    /// 允许启动；`autostart` 决定"打开文档就拉起来"还是"用户点了才拉"
    On {
        launch: LspLaunch,
        autostart: bool,
    },
}

impl LspPolicy {
    /// 是否要拉外部进程（只有 `On`）
    pub const fn is_on(&self) -> bool {
        matches!(self, Self::On { .. })
    }

    /// 内置引擎提供语言服务（只有 `Builtin`）
    pub const fn is_builtin(&self) -> bool {
        matches!(self, Self::Builtin)
    }

    /// 这门语言有没有语言服务可用（内置引擎或外部服务；`Off` 才是"没有"）
    pub const fn has_service(&self) -> bool {
        !matches!(self, Self::Off)
    }

    /// 打开文档时是否自动启动（`Off` / `Builtin` 恒为假：一个不启动、一个不需要启动）
    pub const fn autostarts(&self) -> bool {
        match self {
            Self::Off | Self::Builtin => false,
            Self::On { autostart, .. } => *autostart,
        }
    }

    pub const fn launch(&self) -> Option<LspLaunch> {
        match self {
            Self::Off | Self::Builtin => None,
            Self::On { launch, .. } => Some(*launch),
        }
    }
}

/// 起一个语言服务要执行什么
///
/// `fallback` 是**同一个服务**的第二种拉起方式（现状 `ports/editor_lsp.rs` 的实测口径：
/// `jedi-language-server` 0.4x 起包内没有 `__main__`，`python -m jedi_language_server` 会直接
/// "No module named ...__main__"，所以首选 console script、失败再回退模块方式）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LspLaunch {
    /// LSP 协议里的 `languageId`（不是我们的 `LangId`）
    pub language_id: &'static str,
    pub command: &'static str,
    pub args: &'static [&'static str],
    pub fallback: Option<LspFallback>,
}

/// 拉起失败后的第二种方式
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LspFallback {
    pub command: &'static str,
    pub args: &'static [&'static str],
}

/// SQL 在 gpui-kit `LanguageRegistry` 的注册名。
///
/// 只在 SQL 文档超过 `HIGHLIGHT_MAX_BYTES`、词法放弃时给 tree-sitter-sql 兜底用；
/// 主流法仍是自研（`editor-ui::body::highlight::sql_spans`）。
pub const TREE_SITTER_SQL_LANG: &str = "sql";

/// 着色方案
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightPlan {
    /// 不上色（纯文本 / Markdown 正文）
    None,
    /// 走自研 SQL 词法器（`editor-ui::body::highlight` 的 `sql_spans`）
    ///
    /// 这里只说"用 SQL 词法"，具体谁扫由 ui 决定（model 不认识编辑器实现）。
    Sql {
        /// 词法口径（`generic` / MySQL 系 / SQLite 系）；**不是** `rds-sql` 的 18 档解析方言。
        /// 文档的方言 slug（`DocMeta.dialect`）经 [`SqlDialect::from_slug`] 落到这里。
        dialect: SqlDialect,
    },
    /// 走 gpui-kit 的 tree-sitter 着色（非 SQL 语言）
    ///
    /// `lang` 是 `LanguageRegistry` 的注册名（`python` / `json` …），不是我们的 `LangId`；
    /// 该语言没有 grammar 时上游退化成 inert（不解析、不出样式），不 panic。
    TreeSitter {
        /// tree-sitter 注册名
        lang: &'static str,
    },
    /// 走 syntect（`two-face` 的 `.sublime-syntax` 集，Sublime / TextMate 血统）兜底着色
    ///
    /// `syntax` 决定"哪门语法"，两种口径：
    ///   - `None` = **按文档文件名**查（`config.toml` → TOML、`Makefile` → Makefile）；
    ///     这是 `auto` 档的口径——"我不知道这是什么，让文件名说"。
    ///   - `Some("YAML")` = **按档案写死的语法名**查；显式选了具体语言就用它上色，
    ///     与文档叫什么名字无关（`notes.txt` 选成 YAML 也该按 YAML 上色）。
    ///
    /// 语法名必须是 `two-face::syntax::extra_newlines()` 里真实存在的名字/token
    /// （`crates/editor/ui` 有一条测试逐个档案核对，写错名字会红）。
    ///
    /// 这是「不编 grammar 也要看得懂」的那一档（约 200 门配置 / 脚本语言），**不是**给已经编了
    /// grammar 的语言用的——SQL / Python / Rust / JSON / Markdown 各有自己的档。
    Syntect {
        /// 语法名（`None` = 按文档文件名查）
        syntax: Option<&'static str>,
    },
}

impl HighlightPlan {
    pub const fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    /// 是否按文档文件名在运行期查语法（只有 syntect 这一档是）
    pub const fn is_syntect(&self) -> bool {
        matches!(self, Self::Syntect { .. })
    }

    /// 把 SQL 词法档换成文档当前的方言；非 SQL 档原样返回。
    ///
    /// 这是"文档方言 → 着色"的唯一接缝：档案里的 `Sql{dialect}` 只是**默认值**（`generic`），
    /// 真正的口径由文档说了算（宿主把 `DocMeta.dialect` 折成 `SqlDialect` 交给正文）。
    pub const fn with_sql_dialect(self, dialect: SqlDialect) -> Self {
        match self {
            Self::Sql { .. } => Self::Sql { dialect },
            other => other,
        }
    }
}

/// 补全来源（链式顺序由 `LangProfile::completion` 的排列表达：LSP → 内置 → 无）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionSource {
    /// 语言服务（`LspPolicy::Off` 时自动从链里剔除）
    Lsp,
    /// 内置源（SQL 关键字 / 函数手册这类不依赖外部进程的数据）
    Builtin,
}

/// 进程后端的一个运行候选（"这个文档能怎么跑"）
///
/// `args` 里的 [`RunCandidate::FILE_PLACEHOLDER`] 由 runtime 替换成实际文件路径；
/// 不在这里拼路径（model 不认识文件系统）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunCandidate {
    /// 菜单/按钮上的文案
    pub label: &'static str,
    /// 可执行程序（在 PATH 上查找，或绝对路径）
    pub program: &'static str,
    pub args: &'static [&'static str],
}

impl RunCandidate {
    /// 参数里的文件占位符（按单个参数整体替换，不做字符串拼接）
    pub const FILE_PLACEHOLDER: &'static str = "{file}";
}

/// 注释语法
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CommentSyntax {
    /// 行注释前缀（`Ctrl+/` 用它）
    pub line: Option<&'static str>,
    /// 块注释的（开, 闭）
    pub block: Option<(&'static str, &'static str)>,
}

impl CommentSyntax {
    pub const NONE: Self = Self {
        line: None,
        block: None,
    };
    /// `--` / `/* … */`
    pub const SQL: Self = Self {
        line: Some("--"),
        block: Some(("/*", "*/")),
    };
    /// `#`（Python / shell；三引号不当注释语法用）
    pub const HASH: Self = Self {
        line: Some("#"),
        block: None,
    };
    /// `<!-- … -->`
    pub const HTML: Self = Self {
        line: None,
        block: Some(("<!--", "-->")),
    };
    /// `//` / `/* … */`（Rust / C 家族这类双斜杠语言）
    pub const SLASH: Self = Self {
        line: Some("//"),
        block: Some(("/*", "*/")),
    };
    /// 只有块注释 `/* … */`（CSS / SCSS 这类：写 `//` 会把样式表写坏）
    pub const BLOCK_C: Self = Self {
        line: None,
        block: Some(("/*", "*/")),
    };
    /// `--` / `--[[ … ]]`（Lua）
    pub const DASH_BLOCK: Self = Self {
        line: Some("--"),
        block: Some(("--[[", "]]")),
    };

    /// 能行注释吗（不能就没有 `Ctrl+/` 这条命令可用）
    pub const fn has_line(&self) -> bool {
        self.line.is_some()
    }
}

/// 语言档案
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LangProfile {
    pub id: LangId,
    /// 展示名（状态栏、单元语言选择、命令标题里用）
    pub label: &'static str,
    /// 认领该语言的扩展名（小写、不带点）；打开文件时按它查表
    pub extensions: &'static [&'static str],
    pub highlight: HighlightPlan,
    pub indent: IndentRules,
    pub completion: &'static [CompletionSource],
    pub lsp: LspPolicy,
    pub runnables: &'static [RunCandidate],
    pub comment: CommentSyntax,
    pub fold: FoldPlan,
}

impl LangProfile {
    /// 实际生效的补全链：`LspPolicy::Off` 时 LSP 源自动消失（不是"在链里但返回空"）
    pub fn completion_chain(&self) -> Vec<CompletionSource> {
        self.completion
            .iter()
            .copied()
            .filter(|source| match source {
                CompletionSource::Lsp => self.lsp.is_on(),
                CompletionSource::Builtin => true,
            })
            .collect()
    }

    /// 这个文档能不能按进程跑（没有运行候选就只能走连接/内核）
    pub fn runs_as_process(&self) -> bool {
        !self.runnables.is_empty()
    }
}
