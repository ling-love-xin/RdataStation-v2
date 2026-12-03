// 责任: 编辑器正文的词法着色——自研 SQL 词法器（本 crate 不依赖 `engine`），把文本切成
// `Span{start,end,class}`，再经主题词汇名交给编辑器内核的 `HighlightStyleResolver` 上色；
// 视图层不出现任何色值（主题切换自动重着色，门禁 ④ 因此天然为 0）。
//
// 不拆理由: 词法表（关键字 / 类型 / 常量）、扫描循环、缓存与 `InputHighlighter` 接缝是**同一个
// 不变量的四段**——"文本变了才重扫、扫出来的区间必须升序不重叠、上色只按词汇名"。拆成
// `lexer.rs` + `highlighter.rs` 会把「区间结构不变量」横跨两个文件，改词法时得同时改两处、
// 断言也说不清属于哪一段；591 行里约 180 行是纯数据表，实际逻辑密度不高。
//
// 为什么自研而不是复用 `engine::sql::highlight_spans`：新 `rds-editor-ui` 只允许依赖
// `editor_model` + `gpui-kit`（门禁 ②），`engine` 会拉进 duckdb / arrow。词法与“语义正确”
// 的差距是可控的：SQL 着色只需要关键字 / 类型 / 字符串 / 注释 / 数字这几类，方言语义
// （表名、列名）本来也不参与文本着色。
//
// 口径：
//   - 只与 `LangProfile.highlight`（`HighlightPlan`）对齐：`None` 不上色；`Sql{dialect}` 按方言
//     开关 `#` 行注释与反引号标识符（MySQL 系 / SQLite / DuckDB 的书写习惯差异）。
//   - `TreeSitter` 不归这里（那是 `ts_highlight` 的活）；SQL 文档超过 `HIGHLIGHT_MAX_BYTES` 时
//     由 `body/mod.rs` 的 `BodyHighlighter` 降级到 tree-sitter-sql（方案 A，见 `ts_highlight.rs`）。
//   - 超过 `HIGHLIGHT_MAX_BYTES` 不上色：词法扫描是 O(n)，大文件不该每帧跑一遍。
//   - 未闭合字符串 / 块注释按“到行尾”收尾，不影响后续 token。

use std::cell::{Cell, RefCell};
use std::ops::Range;

use editor_model::lang::HighlightPlan;
use gpui_kit::base::input::{FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter};
use gpui_kit::component::input::{EditorState, Rope};
use gpui_kit::*;

/// 超过此字节数不上色（与现状 `HIGHLIGHT_MAX_BYTES` 同档）
pub const HIGHLIGHT_MAX_BYTES: usize = 1_000_000;

/// 词法类别 → 主题词汇名（名字必须落在活跃 `HighlightTheme` 的 `syntax` 里，查不到时内核
/// 静默跳过该 token，不报错）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenClass {
    Keyword,
    Type,
    Function,
    String,
    Number,
    Comment,
    Operator,
    Punctuation,
    Parameter,
    Variable,
    Constant,
    Boolean,
}

impl TokenClass {
    pub fn theme_name(self) -> &'static str {
        match self {
            Self::Keyword => "keyword",
            Self::Type => "type",
            Self::Function => "function",
            Self::String => "string",
            Self::Number => "number",
            Self::Comment => "comment",
            Self::Operator => "operator",
            Self::Punctuation => "punctuation",
            Self::Parameter => "variable",
            Self::Variable => "variable",
            Self::Constant => "constant",
            Self::Boolean => "boolean",
        }
    }
}

/// 一个着色区间（字节，半开）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub class: TokenClass,
}

/// 方言口径（只影响 `#` 行注释与反引号标识符两类书写习惯）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// 不认 `#` / 反引号（标准 SQL、PG 系）
    Standard,
    /// `#` 行注释 + 反引号标识符
    MySql,
    /// 反引号标识符（SQLite / DuckDB）
    Backtick,
}

impl Dialect {
    /// 从 `HighlightPlan::Sql{dialect}` 的方言名映射；认不出按标准 SQL
    pub fn from_name(name: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            "mysql" | "mariadb" | "tidb" => Self::MySql,
            "sqlite" | "duckdb" => Self::Backtick,
            _ => Self::Standard,
        }
    }

    pub fn hash_comment(self) -> bool {
        matches!(self, Self::MySql)
    }

    pub fn backtick_ident(self) -> bool {
        matches!(self, Self::MySql | Self::Backtick)
    }
}

// ---------------------------------------------------------------- 关键字 / 类型表

/// SQL 关键字（小写；不区分大小写比较）
const KEYWORDS: &[&str] = &[
    "add", "all", "alter", "analyze", "and", "any", "as", "asc", "begin", "between", "by",
    "call", "cascade", "case", "cast", "check", "cluster", "collate", "column", "commit",
    "constraint", "create", "cross", "current", "database", "deallocate", "declare", "default",
    "delete", "desc", "describe", "distinct", "do", "drop", "else", "end", "escape", "except",
    "exists", "explain", "false", "fetch", "filter", "for", "foreign", "from", "full", "function",
    "grant", "group", "having", "if", "ilike", "in", "index", "inner", "insert", "intersect",
    "into", "is", "join", "lateral", "left", "like", "limit", "loop", "materialized", "merge",
    "natural", "not", "null", "offset", "on", "only", "or", "order", "outer", "over",
    "partition", "primary", "procedure", "qualify", "references", "replace", "return",
    "returning", "revoke", "right", "rollback", "row", "rows", "schema", "select", "set",
    "some", "table", "temp", "temporary", "then", "to", "transaction", "trigger", "truncate",
    "union", "unique", "update", "use", "using", "values", "view", "when", "where", "while",
    "window", "with",
];

/// SQL 类型名（小写）
const TYPES: &[&str] = &[
    "bigint", "binary", "bit", "blob", "bool", "boolean", "bytea", "char", "character",
    "clob", "date", "datetime", "decimal", "double", "float", "int", "integer", "interval",
    "json", "jsonb", "long", "money", "nchar", "numeric", "nvarchar", "real", "serial",
    "smallint", "text", "time", "timestamp", "timestamptz", "tinyint", "uuid", "varbinary",
    "varchar", "year",
];

/// 字面量常量（小写）
const CONSTANTS: &[&str] = &[
    "null", "current_date", "current_time", "current_timestamp", "current_user", "now",
];

const BOOLEANS: &[&str] = &["true", "false"];

fn is_keyword(word: &str) -> bool {
    KEYWORDS.contains(&word)
}

fn is_type(word: &str) -> bool {
    TYPES.contains(&word)
}

fn is_constant(word: &str) -> bool {
    CONSTANTS.contains(&word)
}

fn is_boolean(word: &str) -> bool {
    BOOLEANS.contains(&word)
}

// ---------------------------------------------------------------- 词法扫描

/// 取 `text[i..]` 的首字符与字节长（越界返回 `None`）
fn char_at(text: &str, i: usize) -> Option<(char, usize)> {
    text[i..].chars().next().map(|c| (c, c.len_utf8()))
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$' || !c.is_ascii()
}

fn is_ident_body(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$' || !c.is_ascii()
}

/// 扫描 SQL 词法区间（字节偏移，升序、互不重叠）
pub fn sql_spans(text: &str, dialect: Dialect) -> Vec<Span> {
    let mut spans = Vec::new();
    if text.len() > HIGHLIGHT_MAX_BYTES {
        return spans;
    }
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < text.len() {
        let Some((c, len)) = char_at(text, i) else {
            break;
        };

        // 空白
        if c.is_whitespace() {
            i += len;
            continue;
        }

        // 行注释：`--` 总是；`#` 仅 MySQL 系
        if c == '-' && bytes.get(i + 1) == Some(&b'-') {
            let start = i;
            let mut j = i + 2;
            while j < text.len() && bytes[j] != b'\n' {
                j += 1;
            }
            spans.push(Span { start, end: j, class: TokenClass::Comment });
            i = j;
            continue;
        }
        if c == '#' && dialect.hash_comment() {
            let start = i;
            let mut j = i + 1;
            while j < text.len() && bytes[j] != b'\n' {
                j += 1;
            }
            spans.push(Span { start, end: j, class: TokenClass::Comment });
            i = j;
            continue;
        }

        // 块注释 `/* … */`（未闭合到文末）
        if c == '/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            let mut j = i + 2;
            let mut closed = false;
            while j < text.len() {
                if bytes[j] == b'*' && bytes.get(j + 1) == Some(&b'/') {
                    j += 2;
                    closed = true;
                    break;
                }
                j += 1;
            }
            if !closed {
                j = line_end(text, start);
            }
            spans.push(Span { start, end: j, class: TokenClass::Comment });
            i = j;
            continue;
        }

        // 字符串：单 / 双引号；`''` 与 `\` 转义；未闭合到行尾
        if c == '\'' || c == '"' {
            let start = i;
            let quote = c;
            let mut j = i + len;
            let mut closed = false;
            while j < text.len() {
                let Some((ch, clen)) = char_at(text, j) else {
                    break;
                };
                if ch == '\\' {
                    j += clen;
                    if let Some((_, next)) = char_at(text, j) {
                        j += next;
                    }
                    continue;
                }
                if ch == quote {
                    if char_at(text, j + clen).map(|(next, _)| next) == Some(quote) {
                        j += clen * 2;
                        continue;
                    }
                    j += clen;
                    closed = true;
                    break;
                }
                if ch == '\n' {
                    break;
                }
                j += clen;
            }
            if !closed {
                j = line_end(text, start).max(j);
            }
            spans.push(Span { start, end: j, class: TokenClass::String });
            i = j;
            continue;
        }

        // 反引号标识符（MySQL / SQLite / DuckDB 方言）
        if c == '`' && dialect.backtick_ident() {
            let start = i;
            let mut j = i + 1;
            while j < text.len() && bytes[j] != b'`' && bytes[j] != b'\n' {
                j += 1;
            }
            if j < text.len() && bytes[j] == b'`' {
                j += 1;
            }
            spans.push(Span { start, end: j, class: TokenClass::Variable });
            i = j;
            continue;
        }

        // 数字：123 / 1.5 / 1e-3 / 0x1f
        if c.is_ascii_digit() {
            let start = i;
            let mut j = i;
            let hex = bytes.get(j) == Some(&b'0')
                && matches!(bytes.get(j + 1), Some(b'x') | Some(b'X'));
            if hex {
                j += 2;
                while j < text.len() && bytes[j].is_ascii_hexdigit() {
                    j += 1;
                }
            } else {
                while j < text.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if bytes.get(j) == Some(&b'.') && bytes.get(j + 1).is_some_and(|b| b.is_ascii_digit()) {
                    j += 1;
                    while j < text.len() && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                if bytes.get(j) == Some(&b'e') || bytes.get(j) == Some(&b'E') {
                    let mut k = j + 1;
                    if bytes.get(k) == Some(&b'+') || bytes.get(k) == Some(&b'-') {
                        k += 1;
                    }
                    if bytes.get(k).is_some_and(|b| b.is_ascii_digit()) {
                        j = k;
                        while j < text.len() && bytes[j].is_ascii_digit() {
                            j += 1;
                        }
                    }
                }
            }
            spans.push(Span { start, end: j, class: TokenClass::Number });
            i = j;
            continue;
        }

        // 参数：`:name` / `@name` / 单个 `?`（`$` 归标识符，不在这里抢）
        if c == '?' {
            spans.push(Span { start: i, end: i + len, class: TokenClass::Parameter });
            i += len;
            continue;
        }
        if c == ':' || c == '@' {
            if let Some((ch, clen)) = char_at(text, i + len) {
                if is_ident_start(ch) {
                    let start = i;
                    let mut j = i + len + clen;
                    while let Some((ch, clen)) = char_at(text, j) {
                        if !is_ident_body(ch) {
                            break;
                        }
                        j += clen;
                    }
                    spans.push(Span { start, end: j, class: TokenClass::Parameter });
                    i = j;
                    continue;
                }
            }
            // 冒号 / at 后面不是名字：当标点（`a::b`、`x: y`）
            spans.push(Span { start: i, end: i + len, class: TokenClass::Punctuation });
            i += len;
            continue;
        }

        // 标识符 / 关键字 / 类型 / 函数
        if is_ident_start(c) {
            let start = i;
            let mut j = i + len;
            while let Some((ch, clen)) = char_at(text, j) {
                if !is_ident_body(ch) {
                    break;
                }
                j += clen;
            }
            let word = text[start..j].to_ascii_lowercase();
            let class = if is_boolean(&word) {
                Some(TokenClass::Boolean)
            } else if is_constant(&word) {
                Some(TokenClass::Constant)
            } else if is_keyword(&word) {
                Some(TokenClass::Keyword)
            } else if is_type(&word) {
                Some(TokenClass::Type)
            } else if followed_by_paren(text, j) {
                Some(TokenClass::Function)
            } else {
                // 普通标识符不上色（与主流编辑器一致：正文色，避免整篇花绿）
                None
            };
            if let Some(class) = class {
                spans.push(Span { start, end: j, class });
            }
            i = j;
            continue;
        }

        // 运算符（连续同类合并）
        if is_operator(c) {
            let start = i;
            let mut j = i;
            while j < text.len() {
                let Some((ch, clen)) = char_at(text, j) else {
                    break;
                };
                if !is_operator(ch) {
                    break;
                }
                j += clen;
            }
            spans.push(Span { start, end: j, class: TokenClass::Operator });
            i = j;
            continue;
        }

        // 标点（连续合并）
        if is_punctuation(c) {
            let start = i;
            let mut j = i;
            while j < text.len() {
                let Some((ch, clen)) = char_at(text, j) else {
                    break;
                };
                if !is_punctuation(ch) {
                    break;
                }
                j += clen;
            }
            spans.push(Span { start, end: j, class: TokenClass::Punctuation });
            i = j;
            continue;
        }

        i += len;
    }
    spans
}

/// 行尾（不含换行；CRLF 的 `\r` 也不算内容）
fn line_end(text: &str, from: usize) -> usize {
    let mut j = from;
    let bytes = text.as_bytes();
    while j < text.len() && bytes[j] != b'\n' {
        j += 1;
    }
    if j > from && bytes.get(j.wrapping_sub(1)) == Some(&b'\r') {
        j - 1
    } else {
        j
    }
}

/// 标识符后（跳过空白）是否紧跟 `(`——函数启发式
fn followed_by_paren(text: &str, from: usize) -> bool {
    let mut j = from;
    while let Some((ch, clen)) = char_at(text, j) {
        if !ch.is_whitespace() {
            return ch == '(';
        }
        j += clen;
    }
    false
}

fn is_operator(c: char) -> bool {
    matches!(c, '+' | '-' | '*' | '/' | '%' | '=' | '<' | '>' | '!' | '|' | '&' | '^' | '~')
}

fn is_punctuation(c: char) -> bool {
    matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '.' | ':')
}

/// 按 `HighlightPlan` 取区间：`None` 不上色
pub fn plan_spans(text: &str, plan: HighlightPlan) -> Vec<Span> {
    match plan {
        HighlightPlan::None => Vec::new(),
        HighlightPlan::Sql { dialect } => sql_spans(text, Dialect::from_name(dialect)),
        // 树着色 / 语法集着色都不归词法层：`TreeSitter` 由 `ts_highlight::TreeSitterHighlighter`
        // 接内核，`Syntect` 由 `syntect_highlight::SyntectHighlighter` 接内核
        HighlightPlan::TreeSitter { .. } | HighlightPlan::Syntect => Vec::new(),
    }
}

// ---------------------------------------------------------------- 着色器（内核入口）

/// 词法快照缓存：文本没变就不重扫（「SQL 着色快照稳定」的判据）
#[derive(Debug, Default)]
struct Cache {
    text_len: usize,
    spans: Vec<Span>,
    dirty: bool,
}

/// 装进编辑内核的高亮器（自研词法 → 主题词汇名 → `HighlightStyle`）
pub struct LexHighlighter {
    plan: HighlightPlan,
    text: String,
    cache: RefCell<Cache>,
    scans: Cell<usize>,
}

impl LexHighlighter {
    pub fn new(plan: HighlightPlan) -> Self {
        Self {
            plan,
            text: String::new(),
            cache: RefCell::new(Cache {
                text_len: 0,
                spans: Vec::new(),
                dirty: true,
            }),
            scans: Cell::new(0),
        }
    }

    /// 文本同步（纯逻辑：`InputHighlighter::update` 只是把它接上内核事件）
    ///
    /// 文本没变就只清脏标记、不重扫——这就是「快照稳定」：同一份文本每帧拿到同一批区间。
    pub fn sync_text(&mut self, text: &str) {
        let mut cache = self.cache.borrow_mut();
        if text.len() != cache.text_len || self.text.as_str() != text {
            self.text.clear();
            self.text.push_str(text);
            cache.dirty = true;
        }
    }

    /// 当前文本的区间（必要时重扫）
    fn spans(&self) -> std::cell::Ref<'_, Cache> {
        {
            let mut cache = self.cache.borrow_mut();
            if cache.dirty {
                cache.spans = plan_spans(&self.text, self.plan);
                cache.text_len = self.text.len();
                cache.dirty = false;
                self.scans.set(self.scans.get() + 1);
            }
        }
        self.cache.borrow()
    }

    /// 已重扫次数（测试用：证明同一文本不会反复扫描）
    pub fn scans(&self) -> usize {
        self.scans.get()
    }
}

impl InputHighlighter for LexHighlighter {
    fn language(&self) -> SharedString {
        // 只作高亮器标识，不参与语言配置查找
        "rds-lex".into()
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        let next = text.to_string();
        self.sync_text(&next);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut runs: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let text_len = self.text.len();
        let start = range.start.min(text_len);
        let end = range.end.min(text_len);
        if start >= end {
            return runs;
        }
        let spans = self.spans();
        let mut cursor = start;
        for span in spans.spans.iter() {
            if span.end <= start {
                continue;
            }
            if span.start >= end {
                break;
            }
            let from = span.start.max(start);
            let to = span.end.min(end);
            if from > cursor {
                runs.push((cursor..from, HighlightStyle::default()));
            }
            let style = resolver
                .style(span.class.theme_name())
                .unwrap_or_default();
            runs.push((from..to, style));
            cursor = to;
        }
        if cursor < end {
            runs.push((cursor..end, HighlightStyle::default()));
        }
        runs
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        // 折叠候选来自 `model::fold`（M4-3 装到内核），这里不猜
        Vec::new()
    }
}
