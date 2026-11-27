// 责任: SQL 格式化与方言转译的**规划**（切分→逐条改写→原位回填）+ 设置落盘值→引擎选项的唯一映射。
//
// 为什么规划与落地分开（与旧实现同一理由）：
// - 格式化/转译有三个容易出错的地方，而它们都能在没有窗口的情况下穷举：
//   ① 动哪一段（有选区只动选区；格式化还要**吸附到完整语句**——只选 `where x=1` 时排的是含它的那条 SELECT）；
//   ② 哪几条没动（引擎逐条改写，解析不了的**逐字保留**，数量必须报给用户，"按了没反应"不可接受）；
//   ③ 光标去哪（整篇重排后按"第几条语句里的第几个字节"映射回去，否则按一下就被扔回文首）。
//   落地那一步只剩一次 `replace_all`（内核保留撤销历史）+ 恢复选区/光标。
//
// 方言口径只有一份（本文件不另写匹配表）：
// - 格式化：认不出就用 `Ansi`——排版猜错只是难看；
// - 转译：认不出就是 `None`，由调用方拒绝并说明原因——转译猜错是把语句改成别的意思。
//   两者都走 `metadata::dialect_for_driver`（驱动名的唯一映射点）。
//
// 选区吸附只对**格式化**做：转译的选区是用户"要拿去别的库跑的那一段"，替他扩大范围没有意义
// （旧实现也是这个差别，此处保留）。

use std::ops::Range;

use rds_sql::{
    split_statements, translate_time_format, unsupported_for_target, FormatOptions, SqlDialect,
    SqlEngine,
};

use super::metadata::{dialect_for_driver, dialect_label};

/// 设置页实时预览的固定示例（刻意覆盖全部旋钮的可见效果）
pub const PREVIEW_SAMPLE_SQL: &str = "select u.id, u.name, o.total from users u join orders o on o.user_id = u.id where o.status = 'paid'; select count(*) from users";

/// 设置里的格式化落盘值 → 引擎选项（纯函数；坏值回退默认 / 夹回合法区间，不猜）
///
/// 两个消费方共用这一份：编辑器格式化（Ctrl+Shift+F / 保存时格式化）与设置页实时预览；
/// 改映射只动这里，两边永远一致。
pub fn options_from_settings(prefs: &settings::model::SqlFormat) -> FormatOptions {
    use rds_sql::{ClauseStyle, CommaStyle, IndentChar, KeywordCase, NewLineKind};
    // 忽略标记为空会匹配任何注释（等于"全篇不排版"）：设置层已拒绝空值，
    // 这里兜住"配置文件被手工改坏"的情况，回退引擎默认标记而不是空串。
    let node_mark = prefs.ignore_node_comment_text.trim();
    let file_mark = prefs.ignore_file_comment_text.trim();
    FormatOptions {
        keyword_case: match prefs.keyword_case.as_str() {
            "upper" => KeywordCase::Uppercase,
            "lower" => KeywordCase::Lowercase,
            _ => KeywordCase::Preserve,
        },
        indent_char: if prefs.indent_char == "tab" {
            IndentChar::Tab
        } else {
            IndentChar::Space
        },
        indent_width: prefs.indent_width.clamp(2, 8) as u8,
        line_width: prefs.line_width.clamp(40, 200) as u16,
        clause_style: if prefs.clause_style == "fill" {
            ClauseStyle::Fill
        } else {
            ClauseStyle::Expanded
        },
        comma_style: if prefs.comma_style == "leading" {
            CommaStyle::Leading
        } else {
            CommaStyle::Trailing
        },
        new_line_kind: match prefs.new_line_kind.as_str() {
            "lf" => NewLineKind::Lf,
            "crlf" => NewLineKind::Crlf,
            _ => NewLineKind::Auto,
        },
        ignore_node_comment_text: if node_mark.is_empty() {
            FormatOptions::default().ignore_node_comment_text
        } else {
            node_mark.to_string()
        },
        ignore_file_comment_text: if file_mark.is_empty() {
            FormatOptions::default().ignore_file_comment_text
        } else {
            file_mark.to_string()
        },
        blank_lines_between: prefs.blank_lines_between.clamp(0, 2) as u8,
        normalize_operators: prefs.normalize_operators,
    }
}

/// 格式化用的方言：认不出用 `Ansi`（排版猜错只是难看，不静默改写用户的意思）
pub fn formatting_dialect(db_type: &str) -> SqlDialect {
    dialect_for_driver(db_type).unwrap_or(SqlDialect::Ansi)
}

/// 转译用的源方言：**认不出返回 `None`**（未绑定连接 / 未知驱动一律拒绝，不猜）
pub fn transpile_source_dialect(db_type: &str) -> Option<SqlDialect> {
    dialect_for_driver(db_type)
}

/// 一次格式化要做的全部事情（纯计算，不碰窗口）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatPlan {
    /// 替换后的整篇文本
    pub text: String,
    /// 成功格式化的语句数
    pub formatted: usize,
    /// 解析失败、逐字保留的语句数（要报给用户）
    pub kept_verbatim: usize,
    /// 替换后该选中的区间（选区格式化时 = 那段新文本；整篇时 = `None`）
    pub selection: Option<Range<usize>>,
    /// 替换后光标该在哪（字节偏移）
    pub cursor: usize,
}

impl FormatPlan {
    pub fn changes(&self, original: &str) -> bool {
        self.text != original
    }
}

/// 规划一次格式化
///
/// 有选区时**只动这一片**（用户选了一段就是想只动那一段），并把边界吸附到完整语句；
/// 无选区时整篇重排，光标按语句内偏移映射回新文本。
pub fn plan(
    text: &str,
    selection: Range<usize>,
    dialect: SqlDialect,
    options: FormatOptions,
) -> FormatPlan {
    let has_selection = selection.end > selection.start;
    if has_selection {
        let clamped = expand_to_statements(text, clamp_range(text, selection));
        let report = SqlEngine::format_report(&text[clamped.clone()], dialect, options);
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..clamped.start]);
        out.push_str(&report.text);
        out.push_str(&text[clamped.end..]);
        let start = clamped.start;
        let end = start + report.text.len();
        return FormatPlan {
            text: out,
            formatted: report.formatted,
            kept_verbatim: report.kept_verbatim,
            selection: Some(start..end),
            cursor: end,
        };
    }

    let report = SqlEngine::format_report(text, dialect, options);
    let cursor = map_offset(text, &report.text, selection.start);
    FormatPlan {
        text: report.text,
        formatted: report.formatted,
        kept_verbatim: report.kept_verbatim,
        selection: None,
        cursor,
    }
}

/// 选区钳制（只做边界钳制，不判断是否切断字符串/注释——那是吸附的职责）
pub fn clamp_range(text: &str, range: Range<usize>) -> Range<usize> {
    let len = text.len();
    let start = range.start.min(len);
    let end = range.end.min(len).max(start);
    start..end
}

/// 选区吸附：把落在语句内部的选区扩到**完整语句**边界
///
/// 规则：与选区相交的所有语句首尾相接（选到两句中间就两句一起排）。
/// 没有相交时原样返回——选区落在语句之间的空白/纯注释区，那是真的只想选空白。
pub fn expand_to_statements(text: &str, range: Range<usize>) -> Range<usize> {
    if range.end <= range.start {
        return range;
    }
    let mut hit: Option<Range<usize>> = None;
    for span in split_statements(text) {
        // 相交（左闭右开）：`span.end` 不含分隔分号，所以"只选了分号"不会吸附
        if span.start < range.end && range.start < span.end {
            hit = Some(match hit {
                Some(prev) => prev.start.min(span.start)..prev.end.max(span.end),
                None => span.start..span.end,
            });
        }
    }
    hit.unwrap_or(range)
}

/// 把光标从旧文本映射到新文本：先找它落在第几条语句，再按语句内偏移映射
///
/// 落在语句之外（注释 / 空行）或找不到对应语句时，钳到新文本长度。
pub fn map_offset(old: &str, new: &str, offset: usize) -> usize {
    let offset = offset.min(old.len());
    let old_spans = split_statements(old);
    let index = old_spans
        .iter()
        .position(|span| offset >= span.start && offset <= span.end);
    let Some(index) = index else {
        return offset.min(new.len());
    };
    let within = offset - old_spans[index].start;
    let new_spans = split_statements(new);
    match new_spans.get(index) {
        Some(span) => (span.start + within).min(span.end),
        None => offset.min(new.len()),
    }
}

/// 可选的转译目标（顺序即菜单顺序：常用库在前，标准 SQL 收尾）
pub const TARGETS: &[SqlDialect] = &[
    SqlDialect::Postgres,
    SqlDialect::Mysql,
    SqlDialect::Sqlite,
    SqlDialect::Duckdb,
    SqlDialect::MsSQL,
    SqlDialect::Oracle,
    SqlDialect::Snowflake,
    SqlDialect::BigQuery,
    SqlDialect::Redshift,
    SqlDialect::Ansi,
];

/// 菜单里该摆的目标：**排除源方言自己**（"MySQL 转 MySQL"没有意义，那是格式化的活）
///
/// 排除而不是置灰：置灰要在行尾解释"因为你现在就是 MySQL"，而菜单里少一项本来就不会让人以为坏了。
pub fn targets_for(source: SqlDialect) -> Vec<SqlDialect> {
    TARGETS
        .iter()
        .copied()
        .filter(|dialect| *dialect != source)
        .collect()
}

/// 目标方言的展示名（与状态栏同一份：`metadata::dialect_label`）
pub fn label_of(dialect: SqlDialect) -> &'static str {
    dialect_label(dialect)
}

/// 一次方言转译要做的全部事情（纯计算，不碰窗口）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranspilePlan {
    /// 替换后的整篇文本
    pub text: String,
    /// 成功转译的语句数
    pub transpiled: usize,
    /// 解析不了、逐字保留的语句数（要报给用户）
    pub kept_verbatim: usize,
    /// 替换后该选中的区间（选区转译时 = 那段新文本；整篇时 = `None`）
    pub selection: Option<Range<usize>>,
    /// 替换后光标该在哪（字节偏移）
    pub cursor: usize,
    /// 给用户看的提示（目标方言不支持的特性、被顺带改掉的时间格式）
    ///
    /// 不阻断转译（用户可能就是要先翻过去再手改），但必须摆出来：
    /// 转译后的 SQL 在目标库里跑不起来时，用户得知道这里先说过了。
    pub notes: Vec<String>,
}

impl TranspilePlan {
    pub fn changes(&self, original: &str) -> bool {
        self.text != original
    }
}

/// 规划一次转译：有选区**只转译选区**（不吸附），无选区整篇
pub fn transpile(
    text: &str,
    selection: Range<usize>,
    source: SqlDialect,
    target: SqlDialect,
) -> TranspilePlan {
    let has_selection = selection.end > selection.start;
    if has_selection {
        let clamped = clamp_range(text, selection);
        let slice = &text[clamped.clone()];
        let report = SqlEngine::transpile_report(slice, source, target);
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..clamped.start]);
        out.push_str(&report.text);
        out.push_str(&text[clamped.end..]);
        let start = clamped.start;
        let end = start + report.text.len();
        return TranspilePlan {
            text: out,
            transpiled: report.transpiled,
            kept_verbatim: report.kept_verbatim,
            selection: Some(start..end),
            cursor: end,
            notes: notes(slice, source, target),
        };
    }

    let report = SqlEngine::transpile_report(text, source, target);
    let cursor = map_offset(text, &report.text, selection.start);
    TranspilePlan {
        text: report.text,
        transpiled: report.transpiled,
        kept_verbatim: report.kept_verbatim,
        selection: None,
        cursor,
        notes: notes(text, source, target),
    }
}

/// 转译前先算提示：目标方言不支持的特性（最多两条，其余给总数）+ 会被改写的时间格式
///
/// 只算**用户给的那段 SQL**（选区转译就只算选区）：整篇的提示在选区场景里是噪音。
fn notes(sql: &str, source: SqlDialect, target: SqlDialect) -> Vec<String> {
    let mut notes = Vec::new();
    if let Ok(unsupported) = unsupported_for_target(sql, target) {
        for item in unsupported.iter().take(2) {
            notes.push(format!("目标方言不支持：{item}"));
        }
        if unsupported.len() > 2 {
            notes.push(format!("另有 {} 项同样不支持", unsupported.len() - 2));
        }
    }
    for (from, to) in time_formats(sql, source, target) {
        notes.push(format!("时间格式 {from} → {to}"));
    }
    notes
}

/// 找出会被改写的格式串：引号内、含 `%` 指令的字面量（同一对被改的格式串只报一次）
///
/// 不做正则：只在 `'` / `"` 配对之间取内容，逐段交给上游 `translate_time_format` 判。
fn time_formats(sql: &str, source: SqlDialect, target: SqlDialect) -> Vec<(String, String)> {
    let bytes = sql.as_bytes();
    let mut found: Vec<(String, String)> = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let quote = bytes[index];
        if quote != b'\'' && quote != b'"' {
            index += 1;
            continue;
        }
        let start = index + 1;
        let mut end = start;
        while end < bytes.len() && bytes[end] != quote {
            end += 1;
        }
        if end >= bytes.len() {
            break;
        }
        let literal = &sql[start..end];
        if literal.contains('%') {
            let converted = translate_time_format(literal, source, target);
            if converted != literal && !found.iter().any(|(from, _)| *from == literal) {
                found.push((literal.to_string(), converted));
            }
        }
        index = end + 1;
    }
    found
}
