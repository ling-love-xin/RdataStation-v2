// 【K9】写回成功后的回读刷新：`RefreshAfterCommit` → 按 `origin_sql` 重跑、原位替换。
//
// 口径：
// - 必须用 `origin_sql`（用户原句），不是 `entry.sql`——后者可能已包了排序/筛选层，
//   拿来重跑会一层层往里套；
// - 原位替换（`Replace`）、offset 归零：写回可能改了行位置，停在旧 offset 会错位；
// - 不摊到「执行SQL」页签（`show_sql: false`）：用户没写这句，是我们替他回读；
// - 给一条提示说明结果是被我们重读的，免得用户以为手动跑了什么；
// - 没留原句 / 没有结果集 → 如实拒绝，不假装刷新了。

use editor_model::contract::exec::FetchDirective;
use editor_model::ids::DocumentId;
use editor_model::result::Placement;
use rds_app::editor_result_exec::{PanelFacts, Plan, SqlRun, plan};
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

fn run(plan: Plan) -> SqlRun {
    match plan {
        Plan::Run(run) => run,
        other => panic!("期望可以提交，得到 {other:?}"),
    }
}

#[test]
fn refresh_after_commit_reruns_the_original_sql() {
    // 写回前用户看到的可能是包了排序的结果；重读要回用户原句
    let mut item = entry("SELECT * FROM (\nselect a from t\n) AS rds_sorted\nORDER BY a");
    item.origin_sql = Some("select a from t".to_string());
    let run = run(plan(
        &ResultRequest::RefreshAfterCommit,
        Some(&item),
        &PanelFacts::default(),
    ));
    assert_eq!(run.sql, "select a from t", "回读用原句：{}", run.sql);
    assert_eq!(run.placement, Placement::Replace, "原位换掉当前结果");
    assert_eq!(run.connection.as_deref(), Some("c1"), "回读走条目记的连接");
    assert!(!run.show_sql, "用户没写这句，不摊到「执行SQL」页签");
    assert_eq!(
        run.fetch,
        FetchDirective::default(),
        "offset 归零：写回可能改了行位置，停在旧 offset 会错位"
    );
    assert!(
        run.notice
            .as_deref()
            .is_some_and(|note| note.contains("写回")),
        "要说明这份结果是写回后重读的"
    );
}

#[test]
fn refresh_after_commit_without_origin_is_refused() {
    let mut item = entry("select a from t");
    item.origin_sql = None;
    let refused = plan(
        &ResultRequest::RefreshAfterCommit,
        Some(&item),
        &PanelFacts::default(),
    );
    assert!(
        matches!(refused, Plan::Refused(_)),
        "没留原句就刷新不了，如实拒绝而不是拿改写句凑"
    );
}

#[test]
fn refresh_after_commit_without_result_is_refused() {
    let refused = plan(
        &ResultRequest::RefreshAfterCommit,
        None,
        &PanelFacts::default(),
    );
    assert!(matches!(refused, Plan::Refused(_)), "没有结果集就没得刷");
}
