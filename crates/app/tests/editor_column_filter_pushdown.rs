// 【K6b-2】列级「按值筛选」下发：`FilterColumn` → 单列 `CAST(列 AS 文本) LIKE '%值%'` 重跑。
//
// 口径（对齐 DBeaver「Filter by value」）：把单列条件加进 custom filter 再应用，**替换**
// 当前结果集、offset 归零；不在客户端把已抓的几百行滤一遍。清除（值为空）= 回原句。

use editor_model::contract::exec::FetchDirective;
use editor_model::ids::DocumentId;
use editor_model::result::Placement;
use rds_app::editor_result_exec::{PanelFacts, Plan, plan};
use result_panel::ports::ResultRequest;
use result_panel::store::ResultEntry;

fn entry(sql: &str) -> ResultEntry {
    ResultEntry::success(
        DocumentId::new("d1"),
        sql.to_string(),
        3,
        false,
        vec!["a".to_string()],
        vec![vec!["1".to_string()]],
    )
    .with_connection(Some("c1".to_string()))
}

fn facts(dialect: Option<&str>) -> PanelFacts {
    PanelFacts {
        dialect: dialect.map(|d| d.to_string()),
        ..PanelFacts::default()
    }
}

#[test]
fn column_filter_is_pushed_down_as_a_single_column_condition() {
    let item = entry("select a, b from t");
    let request = ResultRequest::FilterColumn {
        column: "a".to_string(),
        value: "ali".to_string(),
    };
    match plan(&request, Some(&item), &facts(Some("postgres"))) {
        Plan::Run(run) => {
            assert!(
                run.sql.contains("rds_filtered"),
                "按下发口径包一层：{}",
                run.sql
            );
            assert!(
                run.sql.contains("LIKE '%ali%'"),
                "单列 LIKE 条件：{}",
                run.sql
            );
            assert!(
                run.sql.contains("CAST("),
                "数字列也要能筛，走文本化：{}",
                run.sql
            );
            assert!(
                !run.sql.contains(" OR "),
                "只筛这一列，不是关键词那套每列 OR：{}",
                run.sql
            );
            assert_eq!(
                run.placement,
                Placement::Replace,
                "列筛选是原位换掉当前结果"
            );
            assert_eq!(run.connection.as_deref(), Some("c1"));
            assert_eq!(run.fetch, FetchDirective::default(), "offset 归零");
            assert!(run.show_sql, "语句要摊到「执行SQL」页签");
        }
        other => panic!("期望可以提交，得到 {other:?}"),
    }
}

#[test]
fn clearing_a_column_filter_returns_to_the_original_sql() {
    let mut item = entry("SELECT * FROM (\nselect a from t\n) AS rds_filtered\nWHERE x");
    item.origin_sql = Some("select a from t".to_string());
    let request = ResultRequest::FilterColumn {
        column: "a".to_string(),
        value: "   ".to_string(),
    };
    match plan(&request, Some(&item), &facts(Some("postgres"))) {
        Plan::Run(run) => {
            assert_eq!(run.sql, "select a from t", "清除筛选回原句：{}", run.sql);
            assert_eq!(run.placement, Placement::Replace);
        }
        other => panic!("期望可以提交，得到 {other:?}"),
    }
}

#[test]
fn column_filter_without_dialect_is_refused() {
    let item = entry("select a from t");
    let request = ResultRequest::FilterColumn {
        column: "a".to_string(),
        value: "ali".to_string(),
    };
    let refused = plan(&request, Some(&item), &facts(None));
    assert!(
        matches!(refused, Plan::Refused(_)),
        "读不到方言就拼不出 CAST 目标类型，如实拒绝"
    );
}

#[test]
fn column_filter_with_blank_column_is_refused() {
    let item = entry("select a from t");
    let request = ResultRequest::FilterColumn {
        column: "  ".to_string(),
        value: "ali".to_string(),
    };
    let refused = plan(&request, Some(&item), &facts(Some("mysql")));
    assert!(matches!(refused, Plan::Refused(_)), "没有列名不提交");
}

#[test]
fn mysql_uses_char_as_the_cast_target() {
    let item = entry("select a from t");
    let request = ResultRequest::FilterColumn {
        column: "a".to_string(),
        value: "1".to_string(),
    };
    match plan(&request, Some(&item), &facts(Some("mysql"))) {
        Plan::Run(run) => assert!(
            run.sql.contains("AS CHAR"),
            "MySQL 不认 TEXT，要 CAST AS CHAR：{}",
            run.sql
        ),
        other => panic!("期望可以提交，得到 {other:?}"),
    }
}
