// 【K6】列头排序下发：`SortColumn` → `select * from (原句) rds_sorted order by 列` 重跑。
//
// 口径（用户已拍板「不做本地排序，一律下发 SQL」）：
// - 升序/降序都拼进 SQL，由源库排（作用于全量结果，不是已抓的这几百行本地重排）；
// - 原位替换当前结果集（`Replace`），`fetch` 走默认档 = offset 归零、首屏一页；
// - 改写后的语句必须摊到「执行SQL」页签（用户得能看见下发了什么）；
// - 没有结果集 / 列名空 → 如实拒绝，不假装排了。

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

fn run(plan: Plan) -> (String, Placement, Option<String>, bool) {
    match plan {
        Plan::Run(run) => (run.sql, run.placement, run.connection, run.show_sql),
        other => panic!("期望可以提交，得到 {other:?}"),
    }
}

#[test]
fn sort_column_ascending_is_pushed_down_to_the_source() {
    let item = entry("select a from t order by a");
    let request = ResultRequest::SortColumn {
        column: "a".to_string(),
        descending: false,
    };
    let (sql, placement, connection, show_sql) =
        run(plan(&request, Some(&item), &PanelFacts::default()));
    assert!(sql.contains("rds_sorted"), "按下发口径包一层子查询：{sql}");
    assert!(sql.contains("ORDER BY"), "顺序交给源库：{sql}");
    assert!(!sql.contains("DESC"), "升序不追加方向：{sql}");
    assert_eq!(placement, Placement::Replace, "排序是原位换掉当前结果");
    assert_eq!(connection.as_deref(), Some("c1"), "重查走条目记的连接");
    assert!(show_sql, "改写后的语句要摊到「执行SQL」页签");
}

#[test]
fn sort_column_descending_appends_desc() {
    let item = entry("select a from t");
    let request = ResultRequest::SortColumn {
        column: "a".to_string(),
        descending: true,
    };
    let (sql, ..) = run(plan(&request, Some(&item), &PanelFacts::default()));
    assert!(sql.contains("DESC"), "降序要带方向：{sql}");
}

#[test]
fn sort_column_clears_offset_so_it_starts_from_the_first_page() {
    let item = entry("select a from t");
    let request = ResultRequest::SortColumn {
        column: "a".to_string(),
        descending: false,
    };
    match plan(&request, Some(&item), &PanelFacts::default()) {
        Plan::Run(run) => {
            assert_eq!(
                run.fetch,
                FetchDirective::default(),
                "排序后必须从头看：默认档 = offset 归零、首屏一页"
            );
        }
        other => panic!("期望可以提交，得到 {other:?}"),
    }
}

#[test]
fn sort_column_without_result_is_refused() {
    let request = ResultRequest::SortColumn {
        column: "a".to_string(),
        descending: false,
    };
    let refused = plan(&request, None, &PanelFacts::default());
    assert!(matches!(refused, Plan::Refused(_)), "没有结果集就排不了");
}

#[test]
fn sort_column_with_blank_name_is_refused() {
    let item = entry("select a from t");
    let request = ResultRequest::SortColumn {
        column: "   ".to_string(),
        descending: false,
    };
    let refused = plan(&request, Some(&item), &PanelFacts::default());
    assert!(matches!(refused, Plan::Refused(_)), "空白列名不提交");
}

// ---------------- 取消排序：回原句 ----------------

#[test]
fn success_entry_keeps_the_original_sql() {
    let item = entry("select a from t");
    assert_eq!(
        item.origin_sql.as_deref(),
        Some("select a from t"),
        "首次执行就把原句留底（排序改写只覆盖 sql）"
    );
}

#[test]
fn sort_reset_reruns_the_original_sql_not_the_rewritten_one() {
    // 排序后 entry.sql 是包了子查询的改写句，origin_sql 仍是用户原句
    let mut item = entry("SELECT * FROM (\nselect a from t\n) AS rds_sorted\nORDER BY a");
    item.origin_sql = Some("select a from t".to_string());
    let (sql, placement, _, show_sql) = run(plan(
        &ResultRequest::SortReset,
        Some(&item),
        &PanelFacts::default(),
    ));
    assert_eq!(sql, "select a from t", "取消排序回到原句：{sql}");
    assert_eq!(placement, Placement::Replace, "取消排序是原位换掉当前结果");
    assert!(show_sql, "重跑的语句要摊到「执行SQL」页签");
}

#[test]
fn sort_reset_without_origin_is_refused() {
    let mut item = entry("select a from t");
    item.origin_sql = None;
    let refused = plan(
        &ResultRequest::SortReset,
        Some(&item),
        &PanelFacts::default(),
    );
    assert!(
        matches!(refused, Plan::Refused(_)),
        "没留原句就回不到未排序状态，如实拒绝"
    );
}

// ---------------- 分组页排序下发（K6b-3） ----------------

fn grouping(sql: &str) -> PanelFacts {
    PanelFacts {
        group_sql: Some(sql.to_string()),
        ..PanelFacts::default()
    }
}

#[test]
fn grouping_sort_reruns_the_grouping_sql_with_order_by() {
    let item = entry("select a from t");
    let request = ResultRequest::SortGrouping {
        column: "count".to_string(),
        descending: true,
    };
    match plan(
        &request,
        Some(&item),
        &grouping("SELECT a, COUNT(*) AS count FROM t GROUP BY a"),
    ) {
        Plan::Run(run) => {
            assert!(
                run.sql.contains("GROUP BY a"),
                "分组语义要留着：{}",
                run.sql
            );
            assert!(run.sql.contains("ORDER BY"), "排序交给源库：{}", run.sql);
            assert!(run.sql.contains("DESC"), "降序带方向：{}", run.sql);
            assert_eq!(run.placement, Placement::Grouping, "分组页重跑落回分组档");
            assert!(!run.show_sql, "分组语句是替用户拼的，不摊进「执行SQL」");
            assert_eq!(run.fetch, FetchDirective::default(), "offset 归零");
        }
        other => panic!("期望可以提交，得到 {other:?}"),
    }
}

#[test]
fn grouping_sort_without_grouping_sql_is_refused() {
    let item = entry("select a from t");
    let request = ResultRequest::SortGrouping {
        column: "count".to_string(),
        descending: false,
    };
    let refused = plan(&request, Some(&item), &PanelFacts::default());
    assert!(
        matches!(refused, Plan::Refused(_)),
        "没有当前分组语句就排不了分组页"
    );
}
