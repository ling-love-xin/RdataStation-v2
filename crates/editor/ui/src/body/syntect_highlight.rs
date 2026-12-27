// 责任: 长尾语言的 syntect 兜底着色——把 `two-face` 的 `.sublime-syntax` 集（Sublime /
// TextMate 血统，与 VSCode 的 TextMate 语法同一个设计）包成编辑器内核认的 `InputHighlighter`；
// 语法按**文档文件名**查（`config.toml` → TOML、`Makefile` → Makefile），查不到就不上色。
//
// 为什么自建而不是复用上游：`gpui-component 0.10.0` 的 syntect 后台是被 feature 互斥掉的
// （`vendor/gpui-component/src/highlighter/mod.rs:16-20`
// `#[cfg(all(feature = "syntect", not(feature = "tree-sitter")))]`），本构建必须开
// `tree-sitter`（sql / python / rust / markdown 的 grammar），那 545 行根本不参与编译；
// 上游自己在 `syntect_backend.rs:1-12` 写明了取舍——syntect 是"200 门语言换几 MB、没有语法树"，
// tree-sitter 是"有结构、几十 MB"。我们要的恰恰是**两者共存**：有 grammar 的语言走 grammar，
// 其余走 syntect。所以这里按同一份内核接缝自己实现一份（先例：`LexHighlighter`，§5.12 ②）。
//
// 口径（与上游 backend 有意不同，均为可复述的边界）：
//   - **不做增量**：syntect 没有增量 API（`ParseState` 只能从头喂行），每次 `update` 整篇重解析。
//     因此设 `SYNTECT_SYNC_MAX_BYTES`（64 KiB，与上游 `SYNC_PARSE_MAX_BYTES` 同档）：
//     超限不上色、只留折叠，绝不把长文本的解析摊到每一帧。
//     **上限是量出来的，不是抄来的**（2026-12-04，debug 构建，`tests/syntect_auto.rs::sync_parse_cost_curve`）：
//     16 KiB → 79 ms、32 KiB → 161 ms（≈5 ms/KiB，按行线性）⇒ 64 KiB 约 320 ms，
//     256 KiB 更是 1.3 s 量级。抬上限之前必须先有"解析离开主线程"的通道（上游用 150 ms debounce），
//     否则就是把 300 ms 的卡顿塞进每一次按键。
//   - **不做后台 debounce**：上游那条链（150 ms 后重解析）要靠 `pub(crate)` 的内部状态，
//     外部不可用；这里宁可"大文件不上色"，也不在主线程排一条看不见的重活。
//   - **词表只有一套**：scope → 主题词汇名（`keyword` / `string` / …），与自研 SQL 词法器
//     (`highlight::TokenClass::theme_name`) 完全同一套名字，主题只需认识一次；
//     查不到的名字由内核 `HighlightStyleResolver` 静默跳过，不报错。
//   - **折叠仍走文本启发**（`fold::ranges`）：syntect 没有语法树，与"无 provider 时按缩进折"
//     是同一口径。
//   - 语法集是进程级 `LazyLock`：首次用到时反序列化一次（几十毫秒），之后只读共享。

use std::collections::HashMap;
use std::ops::Range;
use std::sync::LazyLock;

use gpui_kit::base::input::{FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter};
use gpui_kit::component::input::{EditorState, Rope};
use gpui_kit::*;
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

use super::FoldSpec;

/// 同步解析上限（与上游 `syntect_backend.rs:35` 的 `SYNC_PARSE_MAX_BYTES` 同档）
pub const SYNTECT_SYNC_MAX_BYTES: usize = 64 * 1024;

/// 语法集：`two-face::syntax::extra_newlines`（bat 维护的 default + extra 两份集合，
/// 带换行版正则——按行喂 `parse_line` 时必须用它）
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// 语法集里"什么都没有"的那门（`txt` 这类扩展开出来就是它，等于不上色，不值得建着色器）
const PLAIN_TEXT_SYNTAX: &str = "Plain Text";

/// syntect 兜底着色器（一个文档一个，随正文实体存活）
pub struct SyntectHighlighter {
    /// 语法集里的那门语法（`SYNTAXES` 是 'static，引用可以活到进程结束）
    syntax: &'static SyntaxReference,
    lang: SharedString,
    /// 折叠口径（档案能力 + 宿主设置的运行期覆盖，见 `body::fold::FoldSpec`）
    fold: FoldSpec,
    /// 解析出来的着色区间（字节、升序、不重叠；`update` 整篇重算）
    runs: Vec<(Range<usize>, &'static str)>,
}

impl SyntectHighlighter {
    fn with_syntax(syntax: &'static SyntaxReference, fold: impl Into<FoldSpec>) -> Self {
        Self {
            syntax,
            lang: syntax.name.clone().into(),
            fold: fold.into(),
            runs: Vec::new(),
        }
    }

    /// 按文档名建：认不出这门语法时返回 `None`（调用方退回"只渲染 + 缩进折叠"）
    ///
    /// `name` 可以是文件名（`config.toml`）、路径（`D:\work\a.yml`）或裸扩展名（`toml`）。
    /// 这是 `auto` 档的口径——用哪门语法由文档名说。
    pub fn for_name(name: &str, fold: impl Into<FoldSpec>) -> Option<Self> {
        let syntax = find_syntax(&SYNTAXES, name)?;
        Some(Self::with_syntax(syntax, fold))
    }

    /// 按**语法名**建：显式选了具体语言时与文件名无关
    /// （`notes.txt` 选成 YAML 也该按 YAML 上色）。
    ///
    /// 认的写法：显示名精确（`YAML` / `C++` / `Protocol Buffer`）、或语法集里的 token
    /// （`yaml` / `c++`）。名字写错 → `None`，调用方退回"只渲染 + 缩进折叠"。
    pub fn for_syntax(syntax: &str, fold: impl Into<FoldSpec>) -> Option<Self> {
        let found = find_syntax_by_name(&SYNTAXES, syntax)?;
        Some(Self::with_syntax(found, fold))
    }

    /// 实际选中的语法名（测试与排障用：`TOML` / `YAML` / `Makefile` …）
    pub fn syntax_name(&self) -> &str {
        &self.syntax.name
    }

    /// 文本同步（纯逻辑：`InputHighlighter::update` 只是把它接上内核事件）
    ///
    /// 超过 [`SYNTECT_SYNC_MAX_BYTES`] 时不解析：`runs` 清空 = 整篇默认样式，折叠照旧。
    pub fn sync_text(&mut self, text: &Rope) {
        self.runs.clear();
        if text.len() > SYNTECT_SYNC_MAX_BYTES {
            return;
        }
        self.runs = parse(self.syntax, &text.to_string());
    }
}

impl InputHighlighter for SyntectHighlighter {
    fn language(&self) -> SharedString {
        self.lang.clone()
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        self.sync_text(text);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let runs = self
            .runs
            .iter()
            .filter(|(span, _)| span.start < range.end && span.end > range.start)
            .filter_map(|(span, name)| resolver.style(name).map(|style| (span.clone(), style)))
            .collect();
        super::ts_highlight::fill_runs(runs, range)
    }

    fn fold_ranges(&self, text: &Rope) -> Vec<FoldRange> {
        self.fold.ranges(&text.to_string())
    }

    /// 候选由文本算出：空结果 = 真的没有可折的块
    fn fold_candidates_are_authoritative(&self) -> bool {
        true
    }
}

/// 文档名 → 语法。分层找，先具体后宽：
///   1. 最后一个点之后的扩展名（`config.toml` → `toml`）；
///   2. 整个文件名当 token（`Makefile` / `Dockerfile` 这类无扩展名或"文件名即类型"的）；
///   3. 语法显示名（用户手工填了 `TOML` 这种名字时）。
///
/// 命中 `Plain Text` 视为没命中——那门语法本身就是"不上色"，建着色器等于空转，
/// 但它会挡住后面的候选（`.txt` 之后就该走纯文本），所以候选里逐个跳过再取第一个有效的。
fn find_syntax(syntaxes: &'static SyntaxSet, name: &str) -> Option<&'static SyntaxReference> {
    let file_name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let extension = file_name
        .rsplit_once('.')
        .map(|(_, ext)| ext)
        .filter(|ext| !ext.is_empty());
    let candidates = [
        extension.and_then(|ext| syntaxes.find_syntax_by_extension(ext)),
        syntaxes.find_syntax_by_token(file_name),
        syntaxes.find_syntax_by_name(file_name),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|syntax| syntax.name != PLAIN_TEXT_SYNTAX)
}

/// 语法名 → 语法：先按显示名精确（`YAML` / `C++`），再按 token 小写（`yaml` / `c++`）。
///
/// 只认这两层：档案里写的是**人可读的名字**，而语法集的 token 表是大小写不敏感的扩展名/名字，
/// 两层都试就够覆盖 `two-face` 的写法；不猜同义词（`Shell` 不是语法名，档案写 `Bourne Again Shell (bash)`）。
fn find_syntax_by_name(
    syntaxes: &'static SyntaxSet,
    name: &str,
) -> Option<&'static SyntaxReference> {
    let lowered = name.to_ascii_lowercase();
    [
        syntaxes.find_syntax_by_name(name),
        syntaxes.find_syntax_by_token(&lowered),
        syntaxes.find_syntax_by_token(name),
    ]
    .into_iter()
    .flatten()
    .find(|syntax| syntax.name != PLAIN_TEXT_SYNTAX)
}

/// 整篇解析成 `(字节区间, 主题词汇名)`：相邻同名词并入一段，空洞不产生区间
/// （空洞由 `fill_runs` 补默认样式，这里是"只报有颜色的段"的口径）
fn parse(syntax: &SyntaxReference, text: &str) -> Vec<(Range<usize>, &'static str)> {
    let syntaxes: &SyntaxSet = &SYNTAXES;
    let mut parser = ParseState::new(syntax);
    let mut scopes = ScopeStack::new();
    let mut names: HashMap<Scope, Option<&'static str>> = HashMap::new();
    let mut runs: Vec<(Range<usize>, &'static str)> = Vec::new();
    let mut offset = 0;
    for line in LinesWithEndings::from(text) {
        // 某一行解析失败时保留进入该行时的 scope，下一行接着来——不整篇放弃
        if let Ok(operations) = parser.parse_line(line, syntaxes) {
            let mut cursor = 0;
            for (index, operation) in operations {
                push(
                    &mut runs,
                    offset + cursor..offset + index,
                    &scopes,
                    &mut names,
                );
                let _ = scopes.apply(&operation);
                cursor = index;
            }
            push(
                &mut runs,
                offset + cursor..offset + line.len(),
                &scopes,
                &mut names,
            );
        }
        offset += line.len();
    }
    runs
}

/// 把一段区间的"最内层有名字的 scope"记进 `runs`（名字翻译见 [`scope_name`]）
fn push(
    runs: &mut Vec<(Range<usize>, &'static str)>,
    range: Range<usize>,
    scopes: &ScopeStack,
    names: &mut HashMap<Scope, Option<&'static str>>,
) {
    if range.is_empty() {
        return;
    }
    // 最内层的说得出名字的 scope 胜出：字符串里的引号（`punctuation.definition.string`）
    // 跟着字符串上色，不该单独算标点
    let name = scopes
        .scopes
        .iter()
        .rev()
        .find_map(|scope| *names.entry(*scope).or_insert_with(|| scope_name(*scope)));
    let Some(name) = name else {
        return;
    };
    match runs.last_mut() {
        Some((last, last_name)) if last.end == range.start && *last_name == name => {
            last.end = range.end;
        }
        _ => runs.push((range, name)),
    }
}

/// TextMate scope → 主题词汇名（**只**用 `highlight::TokenClass` 那一套名字）
///
/// 判定顺序即优先级：`keyword.operator` 必须先于 `keyword`，`constant.numeric` 必须
/// 先于 `constant`，否则运算符会被当成关键字、数字会被当成普通常量。
/// 容器类（`meta` / `source` / `text`）与非法片段返回 `None`：它们本身没有颜色。
fn scope_name(scope: Scope) -> Option<&'static str> {
    let text = scope.build_string();
    let is = |prefix: &str| {
        text == prefix
            || text
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('.'))
    };

    if is("punctuation.definition.string")
        || is("punctuation.definition.comment")
        || is("invalid")
        || is("meta")
        || is("source")
        || is("text")
    {
        // 定界符属于它括起来的东西；其余是纯容器
        return None;
    }
    if is("comment") {
        return Some("comment");
    }
    if is("constant.character.escape") || is("string") {
        return Some("string");
    }
    if is("constant.numeric") {
        return Some("number");
    }
    if is("constant.language.boolean") {
        return Some("boolean");
    }
    if is("constant") || is("support.constant") {
        return Some("constant");
    }
    if is("keyword.operator") {
        return Some("operator");
    }
    if is("keyword") || is("storage.modifier") {
        return Some("keyword");
    }
    if is("storage.type") {
        // `fn` / `class` / `let` 是声明关键字，`int` / `bool` 才是类型
        const DECLARATIONS: &[&str] = &[
            "class",
            "enum",
            "function",
            "impl",
            "interface",
            "module",
            "namespace",
            "struct",
            "trait",
            "type",
            "let",
            "var",
            "const",
        ];
        if DECLARATIONS.iter().any(|word| text.contains(word)) {
            return Some("keyword");
        }
        return Some("type");
    }
    if is("entity.name.function") || is("support.function") || is("variable.function") {
        return Some("function");
    }
    if is("entity.name.type")
        || is("entity.name.class")
        || is("entity.name.struct")
        || is("entity.name.enum")
        || is("entity.name.trait")
        || is("entity.name.interface")
        || is("support.type")
    {
        return Some("type");
    }
    if is("entity.name.tag") {
        // 标签名在多数主题里与关键字同色（`<div>` 不该是一片黑）
        return Some("keyword");
    }
    if is("entity.other.attribute-name") {
        return Some("variable");
    }
    if is("variable") {
        return Some("variable");
    }
    if is("punctuation") {
        return Some("punctuation");
    }
    None
}
