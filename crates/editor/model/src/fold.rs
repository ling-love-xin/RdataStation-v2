// 责任: 折叠候选的计算（纯函数）——给定文本与一份 `FoldPlan`，算出"哪些行块可以折起来"，
// 以及把真实末行换算成内核需要的 `end_line`。**不持有折叠状态**：哪一块现在是收起的，
// 归 ui 的 `UiState`（切换文件后展开态由视图恢复，不进文档、不进磁盘）。
//
// 边界（设计 §10.2 / §7）：
//   - `FoldPlan` 是**语言能力**的一部分，挂在 `LangProfile` 上（SQL 折括号 + `CASE/BEGIN/END` +
//     `-- region`，Python 折括号 + 缩进 + `# region`，纯文本不折）；本模块只给预设常量，
//     不认识具体语言名。
//   - **自带最小扫描器**，不依赖 `engine` 的词法器：model 是零依赖层（门禁 ② 白名单只有
//     ids/serde/serde_json），而折叠只关心"哪段是字符串/注释、括号在哪、哪几个词是块关键字"，
//     不需要着色级的完整 token 分类。
//   - 口径与旧实现一致：未闭合字符串/注释退化为不猜结构；只有开没有闭、或只有闭没有开都不产
//     候选（给错折叠点比不给更糟）；同一行内闭合的不折（只藏 0 行，还会在侧边摆一个按不动的
//     假 chevron）；超过 [`MAX_BYTES`] 直接返回空（大文件不每键全扫）。
//
// 不拆理由: 整条链是一条纯函数流水线（`scan` → 括号/块关键字 → `add_indent` → `add_regions`
// → `settle`），四层来源共享同一份 `Tok` 记号与同一套行号换算，拆成子模块就得把私有
// `Tok` / `skip_*` 助手提升成 `pub(crate)`，换来的是"多一层目录"而不是"更少的耦合"；
// 规模用行数上限 + 本头注释管，不按层拆文件。

use crate::text::LineIndex;

/// 超过此字节数不计算折叠候选（与着色门槛 1 MB 同量级）
pub const MAX_BYTES: usize = 1_000_000;

/// 一个可折叠的行区间（**0 基、真实末行**，保证 `start_line < end_line`）
///
/// `end_line` 是折叠块的真实末行（`)` / `END` / `*/` 所在行），**不是**内核 `FoldRange` 的
/// `end_line`；下发给内核时用 [`FoldSpan::end_line_for_kernel`] 换算。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FoldSpan {
    pub start_line: usize,
    pub end_line: usize,
}

impl FoldSpan {
    /// 只接受跨行的区间（同行折了等于没折）
    pub fn new(start_line: usize, end_line: usize) -> Option<Self> {
        if start_line < end_line {
            Some(Self {
                start_line,
                end_line,
            })
        } else {
            None
        }
    }

    /// 该候选下发给内核时应使用的 `end_line`
    ///
    /// 内核（`fold_map`）的语义是"首行与末行都保持可见、只藏中间"，即藏 `[start+1, end-1]`。
    /// 加一让它藏到真实末行：**只留首行**（对齐 VS Code —— `SELECT (` 折起来只剩 `SELECT (`，
    /// 缩进块折起来正文全部不见）。末行恰是文档最后一行也安全（内核 `rebuild` 对越界有兜底）。
    pub fn end_line_for_kernel(&self) -> usize {
        self.end_line + 1
    }

    /// 折叠后藏起来的行数
    pub fn hides_lines(&self) -> usize {
        self.end_line - self.start_line
    }
}

/// 折叠策略（语言能力的一部分，由 `LangProfile` 携带）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoldPlan {
    /// 按缩进折（VS Code 风格）：下一有内容行比当前行深至少 2 列就是一个块
    pub indent: bool,
    /// 折括号组 `(` … `)`、`{` … `}`、`[` … `]`（按同类配对，不跨类）
    pub brackets: bool,
    /// 块关键字对：`(开词, 闭词)`，如 `("CASE", "END")`
    pub blocks: &'static [(&'static str, &'static str)],
    /// 认手动折叠标记（`# region` / `# endregion`、`-- region`、`// region`）
    ///
    /// 单独一位而不是"有折叠方案就认"：Markdown 的 `# ` 是标题，`# region` 在那里是
    /// 一个叫 region 的标题，不是标记——所以 `INDENT` 计划必须显式关掉这一位。
    pub regions: bool,
}

impl FoldPlan {
    /// 什么都不折（纯文本）
    pub const NONE: Self = Self {
        indent: false,
        brackets: false,
        blocks: &[],
        regions: false,
    };

    /// 只按缩进折（Markdown / 纯缩进文本）；不认 `# region`（见 `regions` 的字面理由）
    pub const INDENT: Self = Self {
        indent: true,
        brackets: false,
        blocks: &[],
        regions: false,
    };

    /// 通用代码：括号组 + 缩进 + `// region` / `# region`（Python / JS / Rust 这类）
    pub const CODE: Self = Self {
        indent: true,
        brackets: true,
        blocks: &[],
        regions: true,
    };

    /// SQL / PL·pgSQL：括号组 + 缩进 + `CASE/BEGIN/IF/LOOP … END` 块 + `-- region`
    pub const SQL: Self = Self {
        indent: true,
        brackets: true,
        blocks: SQL_BLOCKS,
        regions: true,
    };

    /// 这一位不参与判据：`regions` 只是"多认一种标记"，单独存在构不成一种折叠方案
    pub const fn is_none(&self) -> bool {
        !self.indent && !self.brackets && self.blocks.is_empty()
    }

    /// 叠加运行期覆盖后还折不折（宿主判断"要不要装折叠"用这一条，别用 `is_none`：
    /// 纯文本档案 + 用户自定义关键字是能折的）
    pub fn foldable_with(&self, over: &FoldOverrides) -> bool {
        over.indent.unwrap_or(self.indent)
            || self.brackets
            || !self.blocks.is_empty()
            || !over.blocks.is_empty()
    }
}

impl Default for FoldPlan {
    fn default() -> Self {
        Self::NONE
    }
}

/// 运行期折叠口径（宿主设置推来的**覆盖层**，不改语言档案本身）
///
/// 档案里的 [`FoldPlan`] 是"这门语言**能**折什么"（编译期常量，`blocks` 是 `&'static`）；
/// 设置里的 `editor.indent_folding` / `fold_open_keywords` / `fold_close_keywords` 是
/// "用户**要**折什么"，只能运行期叠加。两层分开的好处：同一份档案被多个文档共用，
/// 谁改设置都不会污染别人。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoldOverrides {
    /// 缩进折叠的运行期开关：`None` = 听语言档案；`Some(false)` = 关掉（`Some(true)` 不会
    /// 给原本不按缩进折的语言硬开——那是档案的判断，不是设置的）
    pub indent: Option<bool>,
    /// 用户自定义块关键字对（开词, 闭词）；与档案的 `blocks` 一起参与配对，用户词优先
    pub blocks: Vec<(String, String)>,
}

impl FoldOverrides {
    /// 空覆盖（什么都听档案）
    pub const EMPTY: Self = Self {
        indent: None,
        blocks: Vec::new(),
    };

    pub fn is_empty(&self) -> bool {
        self.indent.is_none() && self.blocks.is_empty()
    }
}

/// 解析设置里的自定义块关键字两串（`editor.fold_open_keywords` / `fold_close_keywords`）
///
/// 口径：半角与全角逗号都认，逐个 `trim`，空项丢掉；两张表**按序号配对**，取较短的长度
/// （并排写 `CASE,BEGIN` / `END,END` 就是两条对；多出来的那一个没有配对对象，不猜）。
/// 词本身不做大小写归一：匹配时按 `eq_ignore_ascii_case` 比（与档案里的关键字同一条判据）。
pub fn parse_pairs(opens: &str, closes: &str) -> Vec<(String, String)> {
    let split = |s: &str| -> Vec<String> {
        s.split([',', '，'])
            .map(|word| word.trim())
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect()
    };
    split(opens)
        .into_iter()
        .zip(split(closes))
        .collect()
}

/// SQL 块关键字对（闭词统一是 `END`；`END IF` / `END CASE` / `END LOOP` 按一个闭合词算）
///
/// 刻意**不含** `WHILE` / `FOR` / `REPEAT`：它们在 SQL 里歧义太大（`FOR UPDATE`、`FOR EACH ROW`），
/// 配上一个不相干的 `END` 就会折错地方。
const SQL_BLOCKS: &[(&str, &str)] = &[
    ("CASE", "END"),
    ("BEGIN", "END"),
    ("IF", "END"),
    ("LOOP", "END"),
];

/// 扫描器产出的一小类记号（只够折叠用，不是着色级的 token）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok {
    /// ASCII 标识符/关键字 `[start, end)`（非 ASCII 字符不进词，关键字本来就是 ASCII）
    Word(usize, usize),
    /// 开括号：种类字节 + 偏移。只跟**同类**配对（`(a { b )` 里的 `)` 不收 `{`）
    OpenBracket(u8, usize),
    CloseBracket(u8, usize),
    /// 已闭合的字符串或注释：可能跨行（跨行时自身就是一个折叠候选）
    ///
    /// 未闭合的不产出这一条（见 [`scan`]）：它们吃到文末，但不该变成一个"折到末行"的候选。
    Quoted { start: usize, end: usize },
}

/// 计算折叠候选（纯函数）
///
/// 四层来源，最后按"起始行唯一、留范围最大"收口（内核按起始行去重，我们这边先收好，
/// 一个起始行只发一条）：
/// 1. 括号组：`(` 所在行 → 配对 `)` 所在行
/// 2. 块关键字：`FoldPlan::blocks` 的开/闭词对（另含 `CREATE FUNCTION|PROCEDURE|TRIGGER` 这种复合开词）
/// 3. 缩进块：`FoldPlan::indent` 打开时，下一有内容行比当前行深至少 2 列
/// 4. 手动标记：`FoldPlan::regions` 打开时，`-- region` / `# region` / `// region` 与 `endregion`
///
/// 字符串与注释**自身跨行**时也产候选（多行 `/* … */`、Python 三引号 docstring）。
pub fn spans(text: &str, plan: &FoldPlan) -> Vec<FoldSpan> {
    spans_with(text, plan, &FoldOverrides::EMPTY)
}

/// 同 [`spans`]，外加一层运行期覆盖（宿主设置：缩进开关、自定义关键字对）
///
/// 覆盖只动两处口径：缩进折叠那一层按 `overrides.indent` 决定跑不跑；块关键字配对时
/// 用户词表**排在档案前面**（同名开词以用户写的闭词为准）。括号组与 `region` 标记不受覆盖影响
/// ——它们没有对应的设置项。
pub fn spans_with<'a>(text: &'a str, plan: &'a FoldPlan, over: &'a FoldOverrides) -> Vec<FoldSpan> {
    if !plan.foldable_with(over) || text.len() > MAX_BYTES {
        return Vec::new();
    }
    let indent = over.indent.unwrap_or(plan.indent);

    let index = LineIndex::new(text);
    let toks = scan(text);
    let mut found: Vec<FoldSpan> = Vec::new();
    // 括号组区间单独留一份：缩进折叠要排除"括号组内部"（括号已经覆盖那片区域）
    let mut brackets: Vec<FoldSpan> = Vec::new();
    // 未闭合的开括号：`(种类, 行)`。只跟**同类**配对（`(a { b )` 里的 `)` 只收 `(`）。
    let mut brackets_open: Vec<(u8, u32)> = Vec::new();
    // 未闭合块：`(开词所在行, 闭词)`。SQL 里括号与块可以互相嵌套（`(CASE … END)`），
    // 所以闭词只找**最近**的那个同类，中间夹着别的类不影响。
    let mut blocks: Vec<(u32, &'a str)> = Vec::new();

    let mut i = 0usize;
    while i < toks.len() {
        match toks[i] {
            Tok::Quoted { start, end } => {
                let last = end.saturating_sub(1).max(start);
                let start_line = index.line_of(start) as usize;
                let end_line = index.line_of(last) as usize;
                if let Some(span) = FoldSpan::new(start_line, end_line) {
                    found.push(span);
                }
            }
            Tok::OpenBracket(kind, at) => {
                if plan.brackets {
                    brackets_open.push((kind, index.line_of(at)));
                }
            }
            Tok::CloseBracket(kind, at) => {
                if plan.brackets
                    && let Some(pos) = brackets_open.iter().rposition(|(k, _)| *k == kind) {
                        let (_, open_line) = brackets_open.remove(pos);
                        let start_line = open_line as usize;
                        let end_line = index.line_of(at) as usize;
                        if let Some(span) = FoldSpan::new(start_line, end_line) {
                            brackets.push(span);
                            found.push(span);
                        }
                    }
            }
            Tok::Word(start, end) => {
                let word = &text[start..end];
                if word.eq_ignore_ascii_case("CREATE") {
                    // 例程体（FUNCTION / PROCEDURE / TRIGGER）以 END 收尾。
                    // 刻意不含 TABLE / VIEW / INDEX：它们的体没有 END，参与配对只会去等一个
                    // 不相干的 END，是纯粹的误折（括号组已经覆盖这些 DDL 的体）。
                    if let Some(Tok::Word(ns, ne)) = toks.get(i + 1).copied() {
                        let head = &text[ns..ne];
                        if matches_any(head, &["FUNCTION", "PROCEDURE", "TRIGGER"]) {
                            blocks.push((index.line_of(start), "END"));
                        }
                    }
                } else if let Some(close_kw) = close_for(plan, over, word) {
                    blocks.push((index.line_of(start), close_kw));
                } else if let Some(pos) = blocks
                    .iter()
                    .rposition(|(_, kw)| word.eq_ignore_ascii_case(kw))
                {
                    let (open_line, _) = blocks.remove(pos);
                    let start_line = open_line as usize;
                    let end_line = index.line_of(start) as usize;
                    if let Some(span) = FoldSpan::new(start_line, end_line) {
                        found.push(span);
                    }
                    // `END IF` / `END CASE` / `END LOOP` 在词法上是两个词：后一个属于同一个
                    // 闭合词，不能当开词用（否则 `IF` 会再开一个永远闭不上的块）
                    if let Some(Tok::Word(ns, ne)) = toks.get(i + 1).copied()
                        && matches_any(
                            &text[ns..ne],
                            &["IF", "CASE", "LOOP", "WHILE", "FOR", "REPEAT"],
                        ) {
                            i += 1;
                        }
                }
            }
        }
        i += 1;
    }

    if indent {
        add_indent(text, &mut found, &brackets);
    }
    if plan.regions {
        add_regions(text, &mut found, &toks);
    }
    settle(found)
}

/// 反查开词对应的闭词：**用户词表优先**（同名开词以设置里写的为准），再查语言档案
fn close_for<'a>(plan: &'a FoldPlan, over: &'a FoldOverrides, word: &str) -> Option<&'a str> {
    if let Some((_, close)) = over
        .blocks
        .iter()
        .find(|(open, _)| word.eq_ignore_ascii_case(open))
    {
        return Some(close.as_str());
    }
    plan.blocks
        .iter()
        .find(|(open, _)| word.eq_ignore_ascii_case(open))
        .map(|(_, close)| *close)
}

/// 收口：排序 + **同一起始行只留范围最大**的那条
///
/// 内核 `fold_map` 按起始行去重（`dedup_by_key(start_line)`），同一行既有结构块又有缩进块时它
/// 只会留一个；我们这边先按"折一次收起的行最多"选好，保证发出去的就是想折的那个。
fn settle(mut found: Vec<FoldSpan>) -> Vec<FoldSpan> {
    found.sort_by(|a, b| {
        a.start_line
            .cmp(&b.start_line)
            .then_with(|| b.end_line.cmp(&a.end_line))
    });
    found.dedup_by(|later, earlier| earlier.start_line == later.start_line);
    found
}

/// 基于缩进的折叠（VS Code 风格）：下一有内容行比当前行深至少 2 列 → 当前行开一个块
///
/// 排除：
///   - 空行、纯注释行（`--`、`/*`、`*`、`#`）不参与缩进比较；
///   - 块尾取"最后一个缩进更深的**内容**行"，尾部的空行/注释不吞进折叠范围；
///   - 起始行落在括号组内部（`start <= 行 <= end`）的块不产：括号组已经覆盖那片区域，
///     内部再折只是重复候选（旧实现 2026-10-29 修过同一个问题）。
///
/// 已知口径：缩进按**字节**数比较，制表符计 1 列；同一文件混用 tab/空格时块界限会偏保守。
fn add_indent(text: &str, found: &mut Vec<FoldSpan>, brackets: &[FoldSpan]) {
    let lines: Vec<&str> = text.lines().collect();
    let count = lines.len();
    if count < 2 {
        return;
    }

    let mut indents: Vec<Option<usize>> = Vec::with_capacity(count);
    for line in &lines {
        let trimmed = line.trim_start();
        if trimmed.is_empty()
            || trimmed.starts_with("--")
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
            || trimmed.starts_with('#')
        {
            indents.push(None);
        } else {
            indents.push(Some(line.len() - trimmed.len()));
        }
    }

    let mut i = 0usize;
    while i < count {
        let current = match indents[i] {
            Some(depth) => depth,
            None => {
                i += 1;
                continue;
            }
        };

        // 下一个有内容行
        let mut next = i + 1;
        while next < count && indents[next].is_none() {
            next += 1;
        }
        let next_depth = match indents.get(next) {
            Some(Some(depth)) => *depth,
            _ => break,
        };
        // 至少深 2 列才算一个块（1 列的差多半是对齐，不是层级）
        if next_depth <= current + 1 {
            i += 1;
            continue;
        }

        // 块尾：从 next 起，最后一个比当前行深的内容行
        let mut end = next;
        let mut k = next + 1;
        while k < count {
            match indents[k] {
                Some(depth) if depth > current => end = k,
                Some(_) => break,
                None => {}
            }
            k += 1;
        }

        let inside_bracket = brackets
            .iter()
            .any(|b| i >= b.start_line && i <= b.end_line);
        if !inside_bracket
            && let Some(span) = FoldSpan::new(i, end) {
                found.push(span);
            }
        i += 1;
    }
}

/// 手动折叠标记（`#region` / `#endregion`，VS Code / JetBrains 同族语法）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegionMark {
    Open,
    Close,
}

/// 手动标记折叠：`region` 开、`endregion` 收，按**栈**配对（可嵌套）
///
/// 口径：
///   - 行注释的三种前缀都认：`--`（SQL）、`#`（Python / shell）、`//`（Rust / JS）；
///     标记词紧跟分隔符，中间空格随意，后面可以跟一个名字（名字不校验，VS Code 也不校验）；
///   - 只有开没有收 → 不产候选（折到文末是假块，和"只有闭没有开"同一条降级口径）；
///   - 标记落在**多行字符串 / 块注释内部** → 不算（与"扫不出来就不猜结构"同口径；
///     典型反例：Python 三引号 docstring 里贴着一段 `# region` 示例）。
fn add_regions(text: &str, found: &mut Vec<FoldSpan>, toks: &[Tok]) {
    let mut open: Vec<usize> = Vec::new();
    let mut offset = 0usize;
    for (line, raw) in text.split_inclusive('\n').enumerate() {
        let body = raw.strip_suffix('\n').unwrap_or(raw);
        if let Some((mark, at)) = region_mark(body)
            && !inside_quoted(offset + at, toks)
        {
            match mark {
                RegionMark::Open => open.push(line),
                RegionMark::Close => {
                    if let Some(start) = open.pop()
                        && let Some(span) = FoldSpan::new(start, line)
                    {
                        found.push(span);
                    }
                }
            }
        }
        offset += raw.len();
    }
}

/// 这一行是不是折叠标记；返回 `(种类, 分隔符在行内的字节偏移)`
fn region_mark(line: &str) -> Option<(RegionMark, usize)> {
    let indent = line.len() - line.trim_start().len();
    let rest = &line[indent..];
    let after = rest
        .strip_prefix("--")
        .or_else(|| rest.strip_prefix("//"))
        .or_else(|| rest.strip_prefix('#'))?;
    let word = after.trim_start();
    let end = word
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(word.len());
    let word = &word[..end];
    if word.eq_ignore_ascii_case("region") {
        Some((RegionMark::Open, indent))
    } else if word.eq_ignore_ascii_case("endregion") {
        Some((RegionMark::Close, indent))
    } else {
        None
    }
}

/// 偏移是否落在某个**已闭合**的字符串 / 注释记号内部（只可能跨行时才为真）
fn inside_quoted(offset: usize, toks: &[Tok]) -> bool {
    toks.iter()
        .any(|tok| matches!(tok, Tok::Quoted { start, end } if *start < offset && offset < *end))
}

fn matches_any(word: &str, candidates: &[&str]) -> bool {
    candidates.iter().any(|c| word.eq_ignore_ascii_case(c))
}

/// 最小扫描器：只认"字符串 / 注释 / 括号 / ASCII 词"，其余字节一律跳过
///
/// 认的形态：`'…'`（`''` 转义，`\` 转义也认）、`"…"`、`` `…` ``、`'''…'''` / `"""…"""`
/// （Python docstring，可跨行）、`-- …` 行注释、`/* … */` 块注释（不嵌套，第一个 `*/` 收）。
/// **未闭合的字符串或注释吃到文末但不出记号**：里面的内容不会被当成结构（与"扫不出来就不上色"
/// 同一降级口径），外面也不会得到一个"折到末行"的假候选。
fn scan(text: &str) -> Vec<Tok> {
    let bytes = text.as_bytes();
    let mut out: Vec<Tok> = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        let byte = bytes[i];
        match byte {
            b'\'' | b'"' => {
                let start = i;
                let triple = bytes.len() >= i + 3 && bytes[i + 1] == byte && bytes[i + 2] == byte;
                i += if triple { 3 } else { 1 };
                let (end, closed) = skip_quoted(bytes, i, byte, triple);
                if closed {
                    out.push(Tok::Quoted { start, end });
                }
                i = end;
            }
            b'`' => {
                let start = i;
                let (end, closed) = skip_quoted(bytes, i + 1, b'`', false);
                if closed {
                    out.push(Tok::Quoted { start, end });
                }
                i = end;
            }
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                let start = i;
                i = skip_to_line_end(bytes, i + 2);
                out.push(Tok::Quoted { start, end: i });
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let start = i;
                let (end, closed) = skip_block_comment(bytes, i + 2);
                if closed {
                    out.push(Tok::Quoted { start, end });
                }
                i = end;
            }
            b'(' | b'{' | b'[' => {
                out.push(Tok::OpenBracket(byte, i));
                i += 1;
            }
            b')' | b'}' | b']' => {
                // 记号里带的是**开括号**的种类字节，配对时才比得上
                let opener = match byte {
                    b')' => b'(',
                    b'}' => b'{',
                    _ => b'[',
                };
                out.push(Tok::CloseBracket(opener, i));
                i += 1;
            }
            _ => {
                if byte.is_ascii_alphanumeric() || byte == b'_' {
                    let start = i;
                    let mut j = i;
                    while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                        j += 1;
                    }
                    out.push(Tok::Word(start, j));
                    i = j;
                } else {
                    i += 1;
                }
            }
        }
    }
    out
}

/// 从 `from` 起找收尾引号：返回 `(收尾之后的偏移, 是否闭合)`；找不到 → `(文末, false)`
fn skip_quoted(bytes: &[u8], from: usize, quote: u8, triple: bool) -> (usize, bool) {
    let mut i = from;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'\\' {
            i += 2;
            continue;
        }
        if byte != quote {
            i += 1;
            continue;
        }
        if triple {
            if i + 3 <= bytes.len() && bytes[i + 1] == quote && bytes[i + 2] == quote {
                return (i + 3, true);
            }
            i += 1;
            continue;
        }
        // `''` 是转义，不是收尾
        if i + 1 < bytes.len() && bytes[i + 1] == quote {
            i += 2;
            continue;
        }
        return (i + 1, true);
    }
    (bytes.len(), false)
}

fn skip_to_line_end(bytes: &[u8], from: usize) -> usize {
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            return i;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_block_comment(bytes: &[u8], from: usize) -> (usize, bool) {
    let mut i = from;
    while i + 1 < bytes.len() {
        if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            return (i + 2, true);
        }
        i += 1;
    }
    (bytes.len(), false)
}
