// 责任: SQL 资源清单——把 `table_paths` / `cte_names` / `scope_report` 三个静态出口合成一份
// 给人看的清单（表 / CTE / 列引用 / 派生来源）。
//
// 边界：
//   - **不需要连接、不需要表目录**：全部来自解析器的 AST，光标所在的整篇文本即可算（A 口径）。
//   - 只产出 `editor_model::sql_panel::SqlPanelState` 快照：渲染在 `editor-ui`，对话框在 `app`。
//   - "表"含视图：静态分析分不出表与视图（那需要目录），行标签统一写"表"，由面板摘要说明。
//   - 解析失败不静默吞：`problem` 直接给解析器原话，用户知道是"这条语句没解析过"而不是"没有资源"。

use editor_model::sql_panel::{PanelRow, SqlPanelKind, SqlPanelState};
use rds_sql::{SqlDialect, cte_names, scope_report, table_paths};

/// 一条语句的资源清单（A 口径：语句引用的表 / 视图 / CTE / 列）
pub fn resource_panel(sql: &str, dialect: SqlDialect) -> SqlPanelState {
    let paths = match table_paths(sql, dialect) {
        Ok(paths) => paths,
        Err(error) => {
            return SqlPanelState::new(SqlPanelKind::Resources, "无法解析")
                .with_problem(format!("语句解析失败：{error}"));
        }
    };
    // 同一趟解析已经成功过；这里再失败只可能是作用域构建的边界情况，按"没有这一栏"降级
    let ctes = cte_names(sql, dialect).unwrap_or_default();
    let scope = scope_report(sql, dialect).ok();

    let mut tables: Vec<String> = Vec::new();
    for path in &paths {
        push_unique(&mut tables, &path.qualified());
    }
    let mut columns: Vec<String> = Vec::new();
    let mut derived: Vec<String> = Vec::new();
    if let Some(scope) = &scope {
        for source in scope.sources.iter().filter(|source| source.derived) {
            // CTE 已单列一行，这里不再重复成"派生"（剩下的派生才是真正的匿名子查询别名）
            if ctes.iter().any(|cte| cte == &source.alias.to_lowercase()) {
                continue;
            }
            push_unique(&mut derived, &source.alias);
        }
        for column in &scope.columns {
            push_unique(&mut columns, column);
        }
    }

    let summary = format!(
        "{0} 张表/视图 · {1} 个 CTE · {2} 个列引用",
        tables.len(),
        ctes.len(),
        columns.len()
    );
    let mut state = SqlPanelState::new(SqlPanelKind::Resources, summary);
    for name in &tables {
        state.rows.push(PanelRow::new("表", name.clone()));
    }
    for name in &ctes {
        state.rows.push(PanelRow::new("CTE", name.clone()));
    }
    for name in &derived {
        state.rows.push(PanelRow::new(
            "派生",
            format!("{name}（子查询 / CTE 别名）"),
        ));
    }
    for name in &columns {
        state.rows.push(PanelRow::new("列", name.clone()));
    }
    if state.rows.is_empty() {
        state.problem = Some("这条语句没有引用任何表 / CTE / 列".to_string());
    }
    state
}

/// 保序去重（清单是给人看的：先出现的先列，重复只留一条）
fn push_unique(out: &mut Vec<String>, value: &str) {
    if !out.iter().any(|seen| seen == value) {
        out.push(value.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::resource_panel;
    use editor_model::sql_panel::SqlPanelKind;
    use rds_sql::SqlDialect;

    fn labels(state: &editor_model::sql_panel::SqlPanelState) -> Vec<(&str, &str)> {
        state
            .rows
            .iter()
            .map(|row| (row.label.as_str(), row.value.as_str()))
            .collect()
    }

    #[test]
    fn a_cte_query_lists_tables_ctes_and_columns() {
        let state = resource_panel(
            "WITH totals AS (SELECT o.id, o.amount FROM shop.orders o) \
             SELECT t.id, SUM(t.amount) AS total FROM totals t GROUP BY t.id",
            SqlDialect::Duckdb,
        );
        assert_eq!(state.kind, SqlPanelKind::Resources);
        assert_eq!(
            state.rows[0],
            editor_model::sql_panel::PanelRow::new("表", "shop.orders")
        );
        assert_eq!(
            state.rows[1],
            editor_model::sql_panel::PanelRow::new("CTE", "totals")
        );
        assert!(
            labels(&state)
                .iter()
                .any(|(label, value)| *label == "列" && *value == "t.amount"),
            "列引用按顶层作用域的限定名列出：{:?}",
            labels(&state)
        );
        assert!(state.problem.is_none());
    }

    #[test]
    fn a_plain_expression_statements_still_lists_columns() {
        let state = resource_panel("SELECT 1 + 2 AS three", SqlDialect::Duckdb);
        assert_eq!(state.kind, SqlPanelKind::Resources);
        assert_eq!(state.rows.len(), 0, "没有表也没有列引用");
        assert!(state.problem.is_some(), "空清单要说原因");
    }

    #[test]
    fn a_parse_error_is_reported_with_the_parser_message() {
        let state = resource_panel("SELECT FROM", SqlDialect::Duckdb);
        assert!(state.is_empty());
        let Some(problem) = state.problem else {
            panic!("解析失败要说明")
        };
        assert!(problem.contains("解析失败"), "问题句：{problem}");
    }
}
