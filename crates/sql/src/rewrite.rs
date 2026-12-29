//! 脚本级重写骨架：**逐条改写 + 原位回填**
//!
//! ## 为什么需要它
//!
//! sqlglot 的**整篇接口对脚本不安全**：`transpile("SELECT 1; SELECT 2;")` 会
//! **静默丢弃**第二条及以后的语句（实测，架构 §12 #19）——生产路径
//! `SqlEngine::transpile` 同样如此，而且调用方拿到的是 `Ok`，看不出少了东西。
//! 另一头，整篇 `parse_statements` 也不行：脚本里有一句没写完，**整篇**都失败。
//!
//! 所以凡“把脚本换成另一份文本”的动作（格式化、方言转译）都走同一条路：
//!
//! 1. 用 P0.4 的词法切分（[`super::split::split_statements`]）拿到每条语句的**字节区间**；
//! 2. 逐条交给调用方的改写函数（拿不到结果就**原样保留**并计数，不静默丢）；
//! 3. 回填原位——区间之外的注释 / 空行 / 没写完的那半句**一个字节都不动**。
//!
//! 语句之间的**空白**会被规整为「`;` + 两个换行」（读感，DBeaver 也这么做；
//! 格式化按 [`FormatOptions::blank_lines_between`](super::formatter::FormatOptions::blank_lines_between)
//! 配置空行数，走 [`rewrite_statements_with_gap`]）；但只要那一段里含注释或其它内容，
//! 就**原样保留**（注释归用户，不归我们）。

use super::split::split_statements;

/// 一条语句在**输出文本**里的字节区间
///
/// `rewritten == false` 表示这一条被**逐字保留**（解析 / 改写失败）。界面要"把没翻的那条标出来"
/// 只能靠这个区间——计数（`kept_verbatim`）只说得出"有几条"，说不出"哪几条"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RewriteSegment {
    /// 区间起点（字节，含）
    pub start: usize,
    /// 区间终点（字节，不含；不含尾分号）
    pub end: usize,
    /// 这条是否被改写成功
    pub rewritten: bool,
}

/// 一次脚本级改写的结果（[`super::formatter::FormatReport`] 与
/// [`super::transpiler::TranspileReport`] 都是它的投影）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptRewrite {
    /// 改写后的整篇文本（改写不了的语句**逐字保留**）
    pub text: String,
    /// 成功改写的语句数
    pub rewritten: usize,
    /// 改写不了、逐字保留的语句数（要报给用户，别让人以为“按了没反应”）
    pub kept_verbatim: usize,
    /// 逐条语句在 `text` 里的区间（按出现顺序；语句之间的注释 / 空行不在任何区间内）
    pub segments: Vec<RewriteSegment>,
}

/// 逐条改写脚本（语句间空行数 = 1，即 `;\n\n`；方言转译等默认场景用这个）
///
/// `rewrite` 收一条语句的原文，返回改写后的文本；返回 `None` 表示这一条改写不了
/// （解析失败 / 未写完），调用方（这里）会把它逐字保留。
pub fn rewrite_statements(sql: &str, rewrite: impl FnMut(&str) -> Option<String>) -> ScriptRewrite {
    rewrite_statements_with_gap(sql, 1, rewrite)
}

/// 逐条改写脚本，语句间空行数可配（0 = 语句紧挨 `;\n`；N = `;` + (N+1) 个换行）
///
/// 换行符固定 `\n`。需要跟随原文 / 强制 CRLF 的调用方用
/// [`rewrite_statements_with_gap_nl`]——**语句之间的空白也必须和语句体内的换行同一种**，
/// 否则同一篇文本里会同时出现 `\r\n` 与 `\n`（Windows 上观感是"半截文件"）。
pub fn rewrite_statements_with_gap(
    sql: &str,
    blank_lines: u8,
    rewrite: impl FnMut(&str) -> Option<String>,
) -> ScriptRewrite {
    rewrite_statements_with_gap_nl(sql, blank_lines, "\n", rewrite)
}

/// 同 [`rewrite_statements_with_gap`]，但可指定换行符（`"\n"` / `"\r\n"`）
pub fn rewrite_statements_with_gap_nl(
    sql: &str,
    blank_lines: u8,
    newline: &str,
    mut rewrite: impl FnMut(&str) -> Option<String>,
) -> ScriptRewrite {
    let spans = split_statements(sql);
    if spans.is_empty() {
        return ScriptRewrite {
            text: sql.to_string(),
            rewritten: 0,
            kept_verbatim: 0,
            segments: Vec::new(),
        };
    }
    let separator = format!(";{}", newline.repeat(blank_lines as usize + 1));

    let mut out = String::with_capacity(sql.len() + sql.len() / 8);
    let mut cursor = 0usize;
    let mut rewritten = 0usize;
    let mut kept_verbatim = 0usize;
    let mut segments: Vec<RewriteSegment> = Vec::with_capacity(spans.len());

    for (index, span) in spans.iter().enumerate() {
        if span.start < cursor || span.end > sql.len() {
            continue; // 防御：区间不合法就跳过（不该发生）
        }
        // 语句之间的内容：注释与空行都在这里
        let gap = &sql[cursor..span.start];
        out.push_str(&normalize_gap(gap, index == 0, &separator));

        let body = span.text(sql);
        let start = out.len();
        let ok = match rewrite(body) {
            Some(text) => {
                out.push_str(&text);
                rewritten += 1;
                true
            }
            None => {
                out.push_str(body);
                kept_verbatim += 1;
                false
            }
        };
        segments.push(RewriteSegment {
            start,
            end: out.len(),
            rewritten: ok,
        });
        cursor = span.end;
    }
    // 尾部（最后一句之后的分号 / 空白 / 注释）
    out.push_str(&normalize_tail(&sql[cursor..], newline));

    ScriptRewrite {
        text: out,
        rewritten,
        kept_verbatim,
        segments,
    }
}

/// 语句之间的空白：只有空白与分号时规整成 `separator`（默认 `;\n\n`）；
/// 含注释或其它内容就原样保留
fn normalize_gap(gap: &str, is_first: bool, separator: &str) -> String {
    // 分号属于 gap（语句区间不含尾分号），所以“只有空白 + 分号”才是可规整的形状
    let only_separators = gap.chars().all(|ch| ch.is_whitespace() || ch == ';');
    if only_separators {
        if is_first {
            // 开头到第一条语句之间：只留空白（不凭空插换行）
            return String::new();
        }
        return separator.to_string();
    }
    // 含注释：原样（注释归用户）
    gap.to_string()
}

/// 尾部：空白规整成单个换行；有注释就原样
fn normalize_tail(tail: &str, newline: &str) -> String {
    if tail.trim().is_empty() {
        return if tail.is_empty() {
            String::new()
        } else {
            newline.to_string()
        };
    }
    tail.to_string()
}

#[cfg(test)]
mod tests {
    // 安全模式：**不通配导入**
    use super::rewrite_statements;

    #[test]
    fn every_statement_gets_rewritten_in_place() {
        let out = rewrite_statements("select 1;\nselect 2;", |body| Some(body.to_uppercase()));
        assert_eq!(out.rewritten, 2);
        assert_eq!(out.kept_verbatim, 0);
        assert!(out.text.contains("SELECT 1"), "{:?}", out.text);
        assert!(out.text.contains("SELECT 2"), "{:?}", out.text);
        assert!(out.text.contains(";\n\n"), "语句之间要拉开：{:?}", out.text);
    }

    #[test]
    fn statements_the_rewriter_rejects_are_kept_verbatim() {
        let out = rewrite_statements("select 1;\nselect (\nselect 3;", |body| {
            if body.contains("select (") {
                None
            } else {
                Some(body.to_uppercase())
            }
        });
        assert_eq!(out.rewritten, 1);
        assert_eq!(out.kept_verbatim, 1);
        assert!(out.text.contains("select (\nselect 3"), "{:?}", out.text);
    }

    #[test]
    fn comments_outside_statements_are_left_alone() {
        let out = rewrite_statements("-- 头注释\nselect 1; -- 尾注释\nselect 2;", |body| {
            Some(body.to_uppercase())
        });
        assert!(out.text.contains("-- 头注释"), "{:?}", out.text);
        assert!(out.text.contains("-- 尾注释"), "{:?}", out.text);
    }

    #[test]
    fn an_empty_script_comes_back_unchanged() {
        let out = rewrite_statements("   \n", |body| Some(body.to_uppercase()));
        assert_eq!(out.text, "   \n");
        assert_eq!(out.rewritten, 0);
    }

    #[test]
    fn segments_locate_every_statement_in_the_output() {
        let out = rewrite_statements("-- 头\nselect 1; select (", |body| {
            if body.starts_with("select (") {
                None
            } else {
                Some(body.to_uppercase())
            }
        });
        assert_eq!(out.segments.len(), 2, "两条语句各一段：{:?}", out.segments);
        let first = out.segments[0];
        assert!(first.rewritten);
        let first_text = &out.text[first.start..first.end];
        // 前导注释跟着语句走（`transpile_with_comments` 的同一口径）：段里既有注释也有语句
        assert!(first_text.contains("SELECT 1"), "第一段：{first_text:?}");
        assert!(
            first_text.contains("-- 头"),
            "前导注释算在语句段内：{first_text:?}"
        );
        let second = out.segments[1];
        assert!(!second.rewritten, "第二条要能被界面标出来");
        assert_eq!(&out.text[second.start..second.end], "select (");
    }

    #[test]
    fn gap_is_configurable() {
        use super::rewrite_statements_with_gap;
        // 0 空行：`;` + 单换行
        let compact =
            rewrite_statements_with_gap("select 1; select 2;", 0, |body| Some(body.to_string()));
        assert!(compact.text.contains(";\nselect"), "{:?}", compact.text);
        assert!(!compact.text.contains(";\n\n"), "{:?}", compact.text);
        // 2 空行：`;` + 三个换行
        let airy =
            rewrite_statements_with_gap("select 1; select 2;", 2, |body| Some(body.to_string()));
        assert!(airy.text.contains(";\n\n\nselect"), "{:?}", airy.text);
    }
}
