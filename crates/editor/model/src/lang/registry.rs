// 责任: 语言注册表——内建四个语言档案（plain / sql / python / markdown）+ 三种查表方式
// （按 id、按扩展名、按路径）；查不到就是 `None`，不静默兜底成别的语言。
//
// 边界（设计 §7 / §10.2）：
//   - 表是编译期常量，查表不分配；运行期不改表（要加语言是编译期动作，不是配置项）。
//   - `resolve` 给"从文件里读到任意语言名"的路径用（`.rdsnote` 的 `language` 字段、v1 迁移）：
//     查不到返回 `None`，由调用方决定报错还是降级——本层不替它选默认值。
//   - 默认值都是**现状可复述**的：`plain` 不折不上色；`sql` 折括号 + `CASE/BEGIN/END`、
//     走 SQL 词法器、不引 LSP（D11 拍板）；`python` 折括号 + 缩进、LSP 首选
//     `jedi-language-server`；`markdown` 只按缩进折。

use crate::fold::FoldPlan;
use crate::ids::LangId;
use crate::indent::IndentRules;
use crate::lang::{
    CommentSyntax, CompletionSource, HighlightPlan, LangProfile, LspFallback, LspLaunch, LspPolicy,
    RunCandidate,
};

/// 语言 id 常量（唯一拼写点；`spec::preset` 与本表都从这里取）
pub const PLAIN: LangId = LangId::new("plain");
pub const SQL: LangId = LangId::new("sql");
pub const PYTHON: LangId = LangId::new("python");
pub const MARKDOWN: LangId = LangId::new("markdown");

/// SQL 扩展名（沿用现状 `mode::SQL_EXTENSIONS` 的清单）
const SQL_EXTENSIONS: &[&str] = &["sql", "mysql", "pgsql", "psql", "ddl", "tsql"];
const PYTHON_EXTENSIONS: &[&str] = &["py", "pyw"];
const MARKDOWN_EXTENSIONS: &[&str] = &["md", "markdown", "mdown"];
const PLAIN_EXTENSIONS: &[&str] = &["txt", "log", "csv", "json", "yaml", "yml", "toml", "ini"];

/// `jedi-language-server` 的首选与回退（现状 `ports/editor_lsp.rs` 实测口径：
/// 0.4x 起包内没有 `__main__`，`python -m jedi_language_server` 会 "No module named ...__main__"）
const JEDI: LspLaunch = LspLaunch {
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

pub const SQL_PROFILE: LangProfile = LangProfile {
    id: SQL,
    label: "SQL",
    extensions: SQL_EXTENSIONS,
    highlight: HighlightPlan::Sql { dialect: "generic" },
    indent: IndentRules::spaces_2(),
    completion: SQL_COMPLETION,
    // v1 不引 SQL 专用语言服务（D11 拍板）：诊断与函数手册都走内置源
    lsp: LspPolicy::Off,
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
    // 允许启动；打开 `.py` 就拉起来（补全 / 定义 / inlay 是 Python 的主要价值）
    lsp: LspPolicy::On {
        launch: JEDI,
        autostart: true,
    },
    runnables: PYTHON_RUN,
    comment: CommentSyntax::HASH,
    fold: FoldPlan::CODE,
};

pub const MARKDOWN_PROFILE: LangProfile = LangProfile {
    id: MARKDOWN,
    label: "Markdown",
    extensions: MARKDOWN_EXTENSIONS,
    highlight: HighlightPlan::None,
    indent: IndentRules::spaces_2(),
    completion: &[],
    lsp: LspPolicy::Off,
    runnables: &[],
    comment: CommentSyntax::HTML,
    fold: FoldPlan::INDENT,
};

/// 注册顺序 = 状态栏 / 语言选择列表的顺序
pub const BUILTINS: &[LangProfile] = &[
    PLAIN_PROFILE,
    SQL_PROFILE,
    PYTHON_PROFILE,
    MARKDOWN_PROFILE,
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

    /// 按路径查（只看最后一个点之后的部分；没有点就是没有扩展名）
    pub fn by_path(&self, path: &str) -> Option<&'static LangProfile> {
        let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        match file_name.rsplit_once('.') {
            Some((_, extension)) => self.by_extension(extension),
            None => None,
        }
    }
}
