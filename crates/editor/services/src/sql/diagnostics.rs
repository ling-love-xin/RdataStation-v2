// 责任: SQL 打字期诊断（M7 F-6 的判据层）——词法三族（括号 / 美元引用 / 未闭合构造）
//       + 语义两族（未知表 / 未知列）。
//
// 口径来源：旧 `editor::language_service::face_diag::diagnostics`（判据与阈值一个不放宽）。
// 语义层本身不在本文件重写：`rds_sql::semantic::diagnose`（sqlglot qualify 前后对比）就是
// 旧实现调用的同一份内核，本层只负责「先算哪几族、怎么合并、怎么排序」。
//
// 边界（为什么在这里，而不在 UI 或宿主）：
//   - 只产出**数据**（code / message / 字节区间），不碰 GPUI、不决定上屏与着色：
//     波浪线、gutter 标记、状态栏摘要都在 `rds_editor_ui::body::diagnostics`；
//   - 不做节流、不决定「算哪份文本」：算不算、多久算一次是宿主的泵（旧实现 1s 一拍、
//     只喂活动文档，非活动文档最多旧 1s 是那条链路的容量，不是本层的口径）；
//   - 级别不在这里定死：`level_hint` 只把 code 映射成「建议级别」，最终呈现由 UI 决定
//     （目录可能不全，语义类降一档；词法类是确定的错，直接 Error）。
//
// 已知限制（口径固定，测试锁定，与旧实现一致）：
//   - 超过 [`SCAN_MAX_BYTES`] 不扫（大文件不每键全扫，与折叠 / 着色同一量级）；
//   - 括号按语句判、一条语句只报一处（后面的错互相牵连，报多了是噪音）；
//   - 「整篇扫不动」只报一处，且用逆向探测定位 opener（每问一次词法都要扫前缀，有预算上限）；
//   - 目录为空 = 调用方没有元数据（未绑定连接 / 缓存未载）→ 语义层静默跳过，宁缺毋滥。

use rds_sql::{
    diagnose as semantic_diagnose, highlight_spans, split_statements, CatalogTable, HighlightSpan,
    SqlDialect, TokenClass,
};

use super::metadata::{dialect_for_driver, Catalog};

/// 超过这个字节数不做打字期扫描（沿用旧 `language_service::SCAN_MAX_BYTES`）
pub const SCAN_MAX_BYTES: usize = 1_000_000;

/// 定位未闭合构造时最多问几次词法（每次都要扫一遍前缀，预算要小；沿用旧 `PROBE_BUDGET`）
const PROBE_BUDGET: usize = 12;

/// 一条诊断（字节区间；行列为派生，与 `rds_editor_ui::body::diagnostics::Diag` 同构）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlDiag {
    /// 稳定标识（去重 / 测试断言 / 以后的面板 code 都用它）
    pub code: &'static str,
    /// 说给人听的一句
    pub message: String,
    pub start: usize,
    pub end: usize,
}

impl SqlDiag {
    fn new(code: &'static str, message: impl Into<String>, start: usize, end: usize) -> Self {
        Self {
            code,
            message: message.into(),
            start,
            end,
        }
    }

    /// 这条诊断建议的级别：词法类是确定的错（Error）；语义类要看目录完不完整，降一档（Warning）
    ///
    /// 只给建议——目录截断（`metadata::MAX_OBJECTS` 到顶）时「未知表」可能是误报，
    /// 红色断言式标记留给确定的错，语义类用黄色提醒。
    pub fn level_hint(&self) -> DiagLevel {
        if self.code.starts_with("unknown_") {
            DiagLevel::Warning
        } else {
            DiagLevel::Error
        }
    }
}

/// 建议级别（与 `rds_editor_ui::body::decorations::DiagnosticLevel` 一一对应，
/// 但本层不依赖 UI crate，只给同形的四个值）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagLevel {
    Error,
    Warning,
    Info,
    Hint,
}

/// 打字期诊断入口
///
/// - `text`：文档全文（不是某一条语句）；
/// - `dialect`：当前连接的方言（决定语义层的解析口径）；
/// - `tables`：表目录（空 = 没有元数据 → 语义层跳过）；列跟着表走，孤儿列不产出诊断；
/// - `semantic`：语义层开关（宿主传设置项 `rds_sql::prefs().semantic_diagnostics`，
///   关掉后只留词法层，省下每次打字的解析开销——大文件打字卡顿的退路）。
///
/// 输出按 `(start, end, code)` 排序：同一位置的多条诊断顺序稳定，UI 叠放不会每次刷新跳位。
pub fn diagnose_text(
    text: &str,
    dialect: SqlDialect,
    tables: &[CatalogTable<'_>],
    semantic: bool,
) -> Vec<SqlDiag> {
    if text.len() > SCAN_MAX_BYTES || text.trim().is_empty() {
        return Vec::new();
    }

    let mut found = dollar_quote_diagnostics(text);
    found.extend(paren_diagnostics(text));
    // 整篇扫不动：词法层只说「扫不动」，说不出是哪儿——那正是下面这条要补的那点信息
    if highlight_spans(text).is_empty() {
        if let Some(one) = unterminated_diagnostic(text) {
            found.push(one);
        }
    }

    // 语义层：有目录才做（未知表 / 未知列）。空目录的退化在 `rds_sql::diagnose` 内部同口径。
    if semantic && !tables.is_empty() {
        for issue in semantic_diagnose(text, dialect, tables) {
            found.push(SqlDiag::new(
                issue.code,
                issue.message,
                issue.start,
                issue.end,
            ));
        }
    }

    found.sort_by(|a, b| (a.start, a.end, a.code).cmp(&(b.start, b.end, b.code)));
    found
}

/// 从一份**内存目录快照** + 连接驱动名出发的诊断（宿主泵专用的组合入口）。
///
/// 为什么把组合放在这里：`Catalog` → [`CatalogTable`] 的搬运（限定名、列名、借用存活期）
/// 是服务层自己的类型转换，宿主不该为了传参先学会它；宿主手上真有的只有三样东西——
/// 文档文本、连接驱动名、一份目录快照。拆成三个函数让宿主自己拼，等于把这张表的知识
/// 复制到 app 侧，改目录形状时要改两处。
///
/// 语义（与旧 `face_diag::diagnostics` 同口径）：
/// - `catalog = None` / 空目录 → 只跑词法层（语义层在没有目录时静默跳过）；
/// - 驱动名认不出方言 → 按 `Ansi` 解析（不猜成某个具体方言，宁少报不误报）；
/// - 列还没加载完的表（列 vec 为空）**照样进目录**：它至少能证明"这张表存在"，
///   未知表诊断照报；这是旧实现的既有取舍，不在这一层收紧。
pub fn diagnose_catalog(
    text: &str,
    driver: Option<&str>,
    catalog: Option<&Catalog>,
    semantic: bool,
) -> Vec<SqlDiag> {
    let dialect = driver
        .and_then(dialect_for_driver)
        .unwrap_or(SqlDialect::Ansi);
    let owned = catalog.map(catalog_columns_owned).unwrap_or_default();
    let tables: Vec<CatalogTable<'_>> = owned
        .iter()
        .map(|(qualified_name, columns)| CatalogTable {
            qualified_name,
            columns: columns.iter().map(|column| column.as_str()).collect(),
        })
        .collect();
    diagnose_text(text, dialect, &tables, semantic)
}

/// 目录 → `(限定名, 列名)` 的 owned 表：`CatalogTable` 借用列名，容器必须先活下来
fn catalog_columns_owned(catalog: &Catalog) -> Vec<(String, Vec<String>)> {
    catalog
        .objects
        .iter()
        .map(|table| {
            let qualified = table.qualified();
            let columns = catalog
                .columns_of(&qualified)
                .iter()
                .map(|column| column.name.clone())
                .collect();
            (qualified, columns)
        })
        .collect()
}

/// 括号不平衡（**按语句判**：语句是执行的单位，整篇配平可能只是两条错互相抵消）
///
/// 一条语句只报一处：第一处之后就说不清后面的括号该跟谁配对了。
fn paren_diagnostics(text: &str) -> Vec<SqlDiag> {
    let mut found = Vec::new();
    for statement in split_statements(text) {
        let sql = statement.text(text);
        let spans = highlight_spans(sql);
        // 这一句自己就扫不动（未闭合的字符串 / 注释）→ 交给那条规则，不在这里猜
        if spans.is_empty() {
            continue;
        }
        if let Some(one) = paren_diagnostic(sql, &spans, statement.start) {
            found.push(one);
        }
    }
    found
}

/// 一条语句里的第一处括号不平衡（偏移回到**文档**坐标系）
fn paren_diagnostic(sql: &str, spans: &[HighlightSpan], base: usize) -> Option<SqlDiag> {
    let mut open: Vec<(usize, usize)> = Vec::new();
    for span in spans {
        // 只有标点类的 `(` / `)` 算括号：字符串与注释里的括号在词法层已经是别的类
        if span.class != TokenClass::Punctuation {
            continue;
        }
        match span.text(sql) {
            "(" => open.push((span.start, span.end)),
            ")" => {
                if open.pop().is_none() {
                    return Some(SqlDiag::new(
                        "stray-close-paren",
                        "这个「)」没有配对的「(」",
                        base + span.start,
                        base + span.end,
                    ));
                }
            }
            _ => {}
        }
    }
    // 还有没闭合的：指**最靠里的那个**（用户多半正在写它，范围也最小最有用）
    let (start, end) = open.last().copied()?;
    Some(SqlDiag::new(
        "unbalanced-paren",
        "这个「(」没有闭合",
        base + start,
        base + end,
    ))
}

/// 未闭合的美元引用（**token 级**：`$tag$…` 开了头却没以同一个标签收尾）
///
/// 为什么要这一条：词法层有时会把 `$$abc` 直接接住成一个字符串 token（不是失败），
/// 于是「整篇扫不动」那条规则看不到它。判据仍然只用词法层给的 token（不看 token 内部），
/// 所以不会和词法层打架。
fn dollar_quote_diagnostics(text: &str) -> Vec<SqlDiag> {
    highlight_spans(text)
        .iter()
        .filter_map(|span| {
            // 只有这两种类可能出现 `$tag$` 开头：字符串（`$$a`），标识符（`$tag$a`）
            if !matches!(span.class, TokenClass::String | TokenClass::Identifier) {
                return None;
            }
            let raw = span.text(text);
            let tag = dollar_tag(raw)?;
            // 收尾了就不算：token 里既要有开标签又要有闭标签（`$$$$` 这种空体也算收尾）
            if raw.len() >= tag.len() * 2 && raw.ends_with(tag) {
                return None;
            }
            Some(SqlDiag::new(
                "unterminated-dollar-quote",
                "美元引用没有闭合（开头的标签之后没再出现同一个标签）",
                span.start,
                span.start + tag.len(),
            ))
        })
        .collect()
}

/// 整篇扫不动时定位那个没闭合的构造
///
/// 推理链（词法是**顺序**扫的）：扫不动说明某个 opener 一直没闭合；它之前的构造都是闭合的
/// （否则早就在那儿失败了），它之后的每个位置都还「在它里面」。于是——
///
/// > 从文末往前找 opener，**第一个「它之前的前缀扫得动」的那个**就是它。
///
/// 每问一次词法都要扫一遍前缀，所以有 [`PROBE_BUDGET`] 上限：费不起就一条都不报（不猜）。
fn unterminated_diagnostic(text: &str) -> Option<SqlDiag> {
    let mut probes = 0usize;
    for (start, _) in text.char_indices().rev() {
        let Some(opener) = Opener::at(text, start) else {
            continue;
        };
        probes += 1;
        if probes > PROBE_BUDGET {
            return None;
        }
        // 这个 opener 之前就已经扫不动了 → 不是它，往更早找
        if !prefix_scans(text, start) {
            continue;
        }
        // 后面还有能合上的东西，整篇却扫不动 → 不是「没闭合」这一条管的事，不猜
        if has_closer(text, start) {
            return None;
        }
        return Some(SqlDiag::new(
            opener.code,
            opener.message,
            start,
            start + opener.len,
        ));
    }
    None
}

/// 未闭合构造的开头
struct Opener {
    code: &'static str,
    message: &'static str,
    /// 开头的字节长度（诊断范围就指这一段）
    len: usize,
}

impl Opener {
    /// `start` 处是不是一个能开启构造的东西
    fn at(text: &str, start: usize) -> Option<Self> {
        let rest = text.get(start..)?;
        let bytes = rest.as_bytes();
        let first = *bytes.first()?;
        match first {
            b'\'' => Some(Self {
                code: "unterminated-string",
                message: "字符串字面量没有闭合",
                len: 1,
            }),
            b'"' | b'`' => Some(Self {
                code: "unterminated-quoted-identifier",
                message: "引号标识符没有闭合",
                len: 1,
            }),
            b'/' if bytes.get(1) == Some(&b'*') => Some(Self {
                code: "unterminated-comment",
                message: "块注释没有闭合",
                len: 2,
            }),
            b'$' => Some(Self {
                code: "unterminated-dollar-quote",
                message: "美元引用没有闭合",
                len: dollar_tag(rest)?.len(),
            }),
            _ => None,
        }
    }
}

/// `text[..end]` 这段前缀**词法层扫得动**吗（纯空白没有 token，也算扫得动）
fn prefix_scans(text: &str, end: usize) -> bool {
    let prefix = &text[..end];
    prefix.trim().is_empty() || !highlight_spans(prefix).is_empty()
}

/// `start` 处的 opener 之后还有没有闭合符（**保守检查**：有就不报）
///
/// 判据与 `rds_sql::split` 的引号口径一致：双写算转义、**不认反斜杠**；
/// 块注释按 PostgreSQL 语义可嵌套。这一步只做「还能不能合上」的判断，不做词法。
fn has_closer(text: &str, start: usize) -> bool {
    let bytes = text.as_bytes();
    match bytes.get(start) {
        Some(&b'\'') | Some(&b'"') | Some(&b'`') => {
            let quote = bytes[start];
            let mut index = start + 1;
            while index < bytes.len() {
                if bytes[index] == quote {
                    if bytes.get(index + 1) == Some(&quote) {
                        index += 2; // 双写 = 转义，还在字面量里
                        continue;
                    }
                    return true;
                }
                index += 1;
            }
            false
        }
        Some(&b'/') => {
            let mut depth = 0usize;
            let mut index = start;
            while index < bytes.len() {
                match (bytes[index], bytes.get(index + 1)) {
                    (b'/', Some(&b'*')) => {
                        depth += 1;
                        index += 2;
                    }
                    (b'*', Some(&b'/')) => {
                        depth = depth.saturating_sub(1);
                        index += 2;
                        if depth == 0 {
                            return true;
                        }
                    }
                    _ => index += 1,
                }
            }
            false
        }
        Some(&b'$') => match dollar_tag(&text[start..]) {
            Some(tag) => text
                .get(start + tag.len()..)
                .is_some_and(|rest| rest.contains(tag)),
            None => false,
        },
        _ => false,
    }
}

/// 开头的美元标签（`$$` 或 `$tag$`）；不是标签就 `None`（`$1` 这类参数不会被认成引用）
fn dollar_tag(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'$') {
        return None;
    }
    let mut index = 1usize;
    while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_') {
        index += 1;
    }
    (bytes.get(index) == Some(&b'$')).then(|| &text[..index + 1])
}
