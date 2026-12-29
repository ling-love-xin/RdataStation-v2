// 责任: SQL 语义提示的供给——把 `rds_sql` 的两项分析结果翻成编辑器可消费的两样东西：
//       ① hover 的「来源」行（`scope_report`，只读 AST 作用域、不查表目录）；
//       ② 「把 WHERE 下推进子查询」动作（`pushdown_sql`，给出原语句 span + 改写后全文）。
//       两个设置开关（`hover_scope` / `predicate_pushdown`）在这一层读，视图与宿主都不重复判。
//
// 边界：
//   - 纯函数：输入全文 + 字节偏移 + 方言，输出可渲染文本 / 改写计划；不碰窗口、不碰 `EditorState`；
//   - 语句定位复用 `super::scope::statement_span`（与"执行哪一段"同一套口径，不另写一份切分）；
//   - 解析失败：hover 静默给 `None`（悬停不该弹错误），动作返回 `Err` 交给调用方决定是否提示；
//   - 改写前后一模一样时不产动作：菜单里不该摆一条点了没反应的项。

use std::ops::Range;

use rds_sql::{SqlDialect, prefs, pushdown_sql, scope_report};

use super::scope::statement_span;

/// 动作标题（菜单上那一行；与旧栈 `face_actions.rs` 的文案一致）
pub const PUSHDOWN_TITLE: &str = "把 WHERE 下推进子查询";

/// hover 时补的一行 Markdown：光标所在语句的来源表
///
/// 只回答"这条语句从哪儿取数"（别名 + 真实表名），**不查元数据**——列类型 / 主键属于
/// 结果区与导航，不是悬停要背的负担。
pub fn hover_scope_markdown(text: &str, offset: usize, dialect: SqlDialect) -> Option<String> {
    if !prefs().hover_scope {
        return None;
    }
    let span = statement_span(text, offset)?;
    let report = scope_report(&text[span], dialect).ok()?;
    if report.sources.is_empty() {
        return None;
    }
    let parts: Vec<String> = report
        .sources
        .iter()
        .map(|source| {
            if source.derived {
                format!("`{}`（子查询）", source.alias)
            } else if !source.table.is_empty() && source.alias != source.table {
                format!("`{}`（{}）", source.alias, source.table)
            } else if !source.table.is_empty() {
                format!("`{}`", source.table)
            } else {
                format!("`{}`", source.alias)
            }
        })
        .collect();
    Some(format!("**来源**：{}", parts.join("、")))
}

/// 一条待应用的改写（宿主据此造 code action，落到 `EditorState::replace_all`）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushdownPlan {
    /// 原语句在全文里的字节区间（与 `split_statements` 同口径：不含分隔分号与首尾空白）
    pub span: Range<usize>,
    /// 改写后的语句（原方言重新生成）
    pub replacement: String,
}

impl PushdownPlan {
    /// 动作标题
    pub fn title(&self) -> &'static str {
        PUSHDOWN_TITLE
    }
}

/// 光标所在语句的谓词下推计划
///
/// `Ok(None)` = 开关关闭 / 没有语句 / 改写后与原句一致（没有可做的动作）；
/// `Err` = 解析失败，调用方可以提示，也可以按菜单语义静默。
pub fn pushdown_plan(
    text: &str,
    offset: usize,
    dialect: SqlDialect,
) -> Result<Option<PushdownPlan>, String> {
    if !prefs().predicate_pushdown {
        return Ok(None);
    }
    let Some(span) = statement_span(text, offset) else {
        return Ok(None);
    };
    let original = &text[span.clone()];
    let replacement = pushdown_sql(original, dialect)?;
    if replacement.trim() == original.trim() {
        return Ok(None);
    }
    Ok(Some(PushdownPlan { span, replacement }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_names_alias_and_table_of_the_statement_under_the_cursor() {
        let sql = "SELECT o.amount FROM orders o JOIN users u ON o.user_id = u.id";
        // 光标落在 `o.amount` 的标识符中间
        let offset = sql.find("amount").map(|at| at + 2).unwrap_or(0);
        let line = hover_scope_markdown(sql, offset, SqlDialect::Postgres);
        let Some(line) = line else {
            panic!("作用域应当解析成功");
        };
        assert!(line.contains("来源"), "缺少来源标题: {line}");
        assert!(line.contains("orders"), "缺少真实表名: {line}");
        assert!(line.contains("o"), "缺少别名: {line}");
    }

    #[test]
    fn hover_is_silent_when_the_statement_does_not_parse() {
        assert!(hover_scope_markdown("SELECT FROM WHERE", 0, SqlDialect::Ansi).is_none());
    }

    #[test]
    fn pushdown_rewrites_a_filter_on_a_derived_table() {
        let sql = "SELECT * FROM (SELECT id, amount FROM orders) AS s WHERE s.amount > 10";
        let plan = pushdown_plan(sql, 8, SqlDialect::Postgres);
        let Ok(Some(plan)) = plan else {
            panic!("子查询外的谓词应当能下推");
        };
        assert_eq!(plan.span, 0..sql.len());
        assert!(
            plan.replacement.contains("amount > 10"),
            "下推后丢了谓词: {}",
            plan.replacement
        );
    }

    #[test]
    fn pushdown_is_none_when_the_statement_has_nothing_to_push() {
        let sql = "SELECT id FROM orders WHERE id = 1";
        assert_eq!(pushdown_plan(sql, 0, SqlDialect::Postgres), Ok(None));
    }

    #[test]
    fn pushdown_picks_the_statement_after_the_cursor_in_blank_space() {
        let sql =
            "SELECT 1;\n\nSELECT * FROM (SELECT id, amount FROM orders) s WHERE s.amount > 10";
        let second = sql.find("SELECT *").unwrap_or(0);
        let plan = pushdown_plan(sql, second - 1, SqlDialect::Postgres);
        let Ok(Some(plan)) = plan else {
            panic!("空白处应当落到其后最近的一条");
        };
        assert_eq!(plan.span.start, second);
    }
}
