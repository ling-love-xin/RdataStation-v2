//! 参数占位符的方言翻译（K8a）
//!
//! ## 为什么需要这一层
//!
//! DBeaver 写回时生成的语句用 `?`，绑定走 `PreparedStatement`——它能这么做是因为
//! **JDBC 规范**把 `?` 定成所有驱动都必须支持的通用占位符。我们是四个各自独立的
//! 客户端：`mysql_async` / `rusqlite` / `duckdb` 认 `?`，而 `tokio_postgres`（PG 的
//! 原生协议）只认 `$1` / `$2`。所以「模板统一写 `?`」这件事在我们这边**不免费**，
//! 需要一次翻译。
//!
//! 翻译放在驱动侧、只在执行前发生一次：上游（引擎 / 写回语句生成）永远只见 `?`，
//! 不出现方言分支；方言知识收在它唯一该在的地方——知道自己连的是什么库的那一层。
//!
//! ## 边界（自用模板，不是通用 SQL 重写器）
//!
//! 只用于**我们自己生成的**语句模板（`update … set c = ? where id = ?`）。扫描会跳过
//! 单引号字符串、双引号标识符、美元引用与注释里的 `?`，但**不试图**区分 PG 的 `?`
//! 运算符（`jsonb_col ? 'key'`）：那种语法不会出现在我们生成的模板里，若真的遇见，
//! 翻译出来的 `$1` 会让 PG 报语法错——这比悄悄当运算符放过、把值绑到错误位置要好。

use std::borrow::Cow;

use crate::traits::PlaceholderStyle;

/// 把模板里的 `?` 翻译成目标方言的占位符（K8a）
///
/// - [`PlaceholderStyle::Question`]：原样返回（不复制）；
/// - [`PlaceholderStyle::Numbered`]：按出现顺序换 `$1`、`$2` …
///
/// 字符串字面量 / 引号标识符 / 美元引用 / 注释里的 `?` 是数据，不编号。
pub fn bind_positional(sql: &str, style: PlaceholderStyle) -> Cow<'_, str> {
    if style == PlaceholderStyle::Question {
        return Cow::Borrowed(sql);
    }

    let bytes = sql.as_bytes();
    let mut out = String::with_capacity(sql.len() + 8);
    let mut next = 1usize;
    let mut i = 0usize;
    // 上一个有意义的字符是否可能是 PG 的 `::` 类型转换（`?::numeric`）——不需要，
    // `?` 后面跟什么都不影响它是占位符。

    while i < bytes.len() {
        let byte = bytes[i];
        match byte {
            // 单引号字符串：内部 `''` 是转义的单引号，继续留在字符串里
            b'\'' => {
                let start = i;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\'' {
                        if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                out.push_str(&sql[start..i]);
            }
            // 双引号标识符：同样允许 `""` 转义
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'"' {
                        if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                out.push_str(&sql[start..i]);
            }
            // 行注释
            b'-' if i + 1 < bytes.len() && bytes[i + 1] == b'-' => {
                let start = i;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                out.push_str(&sql[start..i]);
            }
            // 块注释（不嵌套，与四个方言的默认行为一致）
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                let start = i;
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                out.push_str(&sql[start..i]);
            }
            // 美元引用（`$tag$ … $tag$`）：整段跳过，内部的 `?` 是字符串内容
            b'$' => {
                if let Some(end) = dollar_quoted_end(sql, i) {
                    out.push_str(&sql[i..end]);
                    i = end;
                } else {
                    out.push('$');
                    i += 1;
                }
            }
            b'?' => {
                out.push('$');
                out.push_str(&next.to_string());
                next += 1;
                i += 1;
            }
            _ => {
                // 按 UTF-8 字符边界推进（非 ASCII 字节只在多字节序列里出现）
                let ch_len = utf8_char_len(byte);
                let end = (i + ch_len).min(bytes.len());
                out.push_str(&sql[i..end]);
                i = end;
            }
        }
    }
    Cow::Owned(out)
}

/// 从 `$` 开始判断是不是美元引用，返回整段结束位置
///
/// PostgreSQL 的形态：`$tag$ ... $tag$`（`tag` 可为空，即 `$$ ... $$`）。
fn dollar_quoted_end(sql: &str, start: usize) -> Option<usize> {
    let bytes = sql.as_bytes();
    debug_assert_eq!(bytes.get(start), Some(&b'$'));
    let mut i = start + 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if bytes.get(i) != Some(&b'$') {
        return None;
    }
    let tag = &sql[start..i + 1]; // 含首尾 `$`
    let body_start = i + 1;
    match sql[body_start..].find(tag) {
        Some(offset) => Some(body_start + offset + tag.len()),
        // 没闭合：按普通字符处理，交给上层报语法错，不在这里吞掉
        None => None,
    }
}

/// UTF-8 首字节 → 该字符的字节数（单字节返回 1）
fn utf8_char_len(byte: u8) -> usize {
    match byte {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn question_style_is_passed_through_without_copying() {
        let sql = "update t set a = ? where id = ?";
        let out = bind_positional(sql, PlaceholderStyle::Question);
        assert!(matches!(out, Cow::Borrowed(_)));
        assert_eq!(out, sql);
    }

    #[test]
    fn numbered_style_counts_in_order() {
        let out = bind_positional(
            "update t set a = ?, b = ? where id = ?",
            PlaceholderStyle::Numbered,
        );
        assert_eq!(out, "update t set a = $1, b = $2 where id = $3");
    }

    #[test]
    fn placeholders_inside_string_literals_are_not_numbered() {
        let out = bind_positional(
            "update t set a = '?', b = ? where id = ?",
            PlaceholderStyle::Numbered,
        );
        assert_eq!(out, "update t set a = '?', b = $1 where id = $2");
    }

    #[test]
    fn escaped_single_quote_inside_literal_is_kept() {
        let out = bind_positional(
            "update t set a = 'it''s ?' where id = ?",
            PlaceholderStyle::Numbered,
        );
        assert_eq!(out, "update t set a = 'it''s ?' where id = $1");
    }

    #[test]
    fn quoted_identifier_question_is_not_numbered() {
        let out = bind_positional(
            "update \"we?ird\" set a = ? where id = ?",
            PlaceholderStyle::Numbered,
        );
        assert_eq!(out, "update \"we?ird\" set a = $1 where id = $2");
    }

    #[test]
    fn comments_are_kept_verbatim() {
        let out = bind_positional(
            "-- what? no\nupdate t set a = ? /* really? */ where id = ?",
            PlaceholderStyle::Numbered,
        );
        assert_eq!(
            out,
            "-- what? no\nupdate t set a = $1 /* really? */ where id = $2"
        );
    }

    #[test]
    fn dollar_quoted_body_is_skipped() {
        let out = bind_positional(
            "update t set a = $$ x?y $$ where id = ?",
            PlaceholderStyle::Numbered,
        );
        assert_eq!(out, "update t set a = $$ x?y $$ where id = $1");
    }

    #[test]
    fn tagged_dollar_quote_is_skipped() {
        let out = bind_positional(
            "update t set a = $tag$ ? $tag$ where id = ?",
            PlaceholderStyle::Numbered,
        );
        assert_eq!(out, "update t set a = $tag$ ? $tag$ where id = $1");
    }

    #[test]
    fn multi_byte_text_survives_translation() {
        let out = bind_positional(
            "update \"表格\" set \"姓名\" = ? where \"主键\" = ?",
            PlaceholderStyle::Numbered,
        );
        assert_eq!(out, "update \"表格\" set \"姓名\" = $1 where \"主键\" = $2");
    }

    #[test]
    fn no_placeholder_is_unchanged() {
        let out = bind_positional("select 1", PlaceholderStyle::Numbered);
        assert_eq!(out, "select 1");
    }
}
