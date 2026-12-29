// M6a-3-4b-2b 翻译层：结果面板「执行类」请求 → 重查参数（纯函数，不需要窗口）。
//
// 断言口径（对齐旧宿主 `host/results/{dispatch,filter,count,export}.rs`）：
// - 刷新 = 原查询原位重跑（`Replace`），连接取条目记的那条；
// - 按条件重查 = `select * from (原SQL) ... where <条件>`，`Replace`，并把改写后的语句交给面板展示；
// - 筛选设置应用 = WHERE + 自定义 ORDER BY 同一套；
// - 历史导航 = 该状态的 SQL + 目标位置交回面板；
// - 分析 / 引用行 = `NewSet`（原结果保留）；
// - 取下一段 = 原查询 + `after_row` + `Append`；取全部 = 原查询 + `all` + `Replace`（刀 1b）；
// - 取全部确认（AskFetchAll）/ 导出 / 行编辑 / 缺口项 = 原样交回（`Unrouted`），
//   不在本层假装能翻（AskFetchAll 的弹层判定在宿主，见 `editor_result_actions`）。

use editor_model::ids::DocumentId;
use editor_model::result::Placement;
use rds_app::editor_result_exec::{PanelFacts, Plan, plan};
use result_panel::ports::ResultRequest;
use result_panel::store::ResultEntry;

/// 一条成功的结果（`select 1` 在 `c1` 上跑出来）
fn entry(sql: &str, connection: Option<&str>) -> ResultEntry {
    ResultEntry::success(
        DocumentId::new("d1"),
        sql.to_string(),
        3,
        false,
        vec!["a".to_string()],
        vec![vec!["1".to_string()]],
    )
    .with_connection(connection.map(|name| name.to_string()))
}

/// 只有筛选文本的面板事实
fn filter(text: &str) -> PanelFacts {
    PanelFacts {
        filter: text.to_string(),
        ..PanelFacts::default()
    }
}

fn run(plan: Plan) -> (String, Placement, Option<String>, Option<usize>, bool) {
    match plan {
        Plan::Run(run) => (
            run.sql,
            run.placement,
            run.connection,
            run.history_pos,
            run.show_sql,
        ),
        other => panic!("期望可以提交，得到 {other:?}"),
    }
}

// ---------------- 刷新 ----------------

#[test]
fn refresh_reruns_original_sql_on_its_own_connection() {
    let item = entry("select 1", Some("c1"));
    let (sql, placement, connection, position, show_sql) = run(plan(
        &ResultRequest::Refresh,
        Some(&item),
        &PanelFacts::default(),
    ));
    assert_eq!(sql, "select 1");
    assert_eq!(placement, Placement::Replace, "刷新是原位换掉当前结果");
    assert_eq!(connection.as_deref(), Some("c1"), "重查按条目记的连接");
    assert_eq!(position, None);
    assert!(!show_sql, "刷新不必把语句摊到「执行SQL」页签");
}

#[test]
fn refresh_without_result_is_refused() {
    let refused = plan(&ResultRequest::Refresh, None, &PanelFacts::default());
    assert!(
        matches!(refused, Plan::Refused(_)),
        "没有结果集就没有可重跑的东西"
    );
}

#[test]
fn refresh_of_analysis_result_is_refused() {
    // 分析结果是当时那份已抓行算出来的，它的 SQL 跑不回原表——如实拒绝，不假装能刷新
    let item = entry("select 1", Some("c1")).with_analysis(true);
    let refused = plan(&ResultRequest::Refresh, Some(&item), &PanelFacts::default());
    assert!(matches!(refused, Plan::Refused(_)));
}

// ---------------- 按条件重查 ----------------

#[test]
fn run_filter_wraps_original_sql_with_condition() {
    let item = entry("select 1", Some("c1"));
    let (sql, placement, connection, _, show_sql) = run(plan(
        &ResultRequest::RunFilterAsQuery,
        Some(&item),
        &filter("a > 0"),
    ));
    assert!(sql.contains("WHERE a > 0"), "条件进 WHERE：{sql}");
    assert!(sql.contains("select 1"), "原查询必须还在：{sql}");
    assert_eq!(placement, Placement::Replace);
    assert_eq!(connection.as_deref(), Some("c1"));
    assert!(
        show_sql,
        "改写后的语句要摊到「执行SQL」页签，用户得能看见下发了什么"
    );
}

#[test]
fn run_filter_uses_origin_sql_instead_of_previous_wrapped_sql() {
    let mut item = entry(
        "SELECT * FROM (select 1) AS rds_filtered WHERE old_condition",
        Some("c1"),
    );
    item.origin_sql = Some("select 1".to_string());

    let (sql, _, _, _, _) = run(plan(
        &ResultRequest::RunFilterAsQuery,
        Some(&item),
        &filter("a > 0"),
    ));

    assert!(sql.contains("WHERE a > 0"), "新条件应进外层 WHERE：{sql}");
    assert!(sql.contains("select 1"), "应以原始 SQL 为内层：{sql}");
    assert!(
        !sql.contains("old_condition"),
        "不能在上一轮包装 SQL 外再套 WHERE，旧条件应由新的自定义条件整体替换：{sql}"
    );
}

#[test]
fn clear_filter_and_ordering_reruns_origin_sql() {
    let mut item = entry(
        "SELECT * FROM (select 1) AS rds_filtered WHERE a > 0 ORDER BY a",
        Some("c1"),
    );
    item.origin_sql = Some("select 1".to_string());

    let (sql, placement, connection, _, show_sql) = run(plan(
        &ResultRequest::ClearFilterAndOrdering,
        Some(&item),
        &PanelFacts::default(),
    ));

    assert_eq!(sql, "select 1");
    assert_eq!(placement, Placement::Replace);
    assert_eq!(connection.as_deref(), Some("c1"));
    assert!(show_sql);
}

#[test]
fn run_filter_with_empty_text_is_refused() {
    let item = entry("select 1", Some("c1"));
    let refused = plan(
        &ResultRequest::RunFilterAsQuery,
        Some(&item),
        &filter("   "),
    );
    assert!(
        matches!(refused, Plan::Refused(_)),
        "空白条件不提交（会变成全表重跑）"
    );
}

#[test]
fn run_filter_without_result_is_refused() {
    let refused = plan(&ResultRequest::RunFilterAsQuery, None, &filter("a > 0"));
    assert!(matches!(refused, Plan::Refused(_)));
}

// ---------------- 筛选设置应用 ----------------

#[test]
fn apply_filter_settings_carries_where_and_order() {
    let item = entry("select 1", Some("c1"));
    let request = ResultRequest::ApplyFilterSettings {
        where_text: "a > 0".to_string(),
        order_text: "b desc".to_string(),
    };
    let (sql, placement, _, _, show_sql) = run(plan(&request, Some(&item), &PanelFacts::default()));
    assert!(sql.contains("WHERE a > 0"), "WHERE 来自设置：{sql}");
    assert!(
        sql.contains("ORDER BY b desc"),
        "自定义排序替换原排序：{sql}"
    );
    assert_eq!(placement, Placement::Replace);
    assert!(show_sql);
}

#[test]
fn apply_filter_settings_without_order_keeps_original_shape() {
    let item = entry("select 1", Some("c1"));
    let request = ResultRequest::ApplyFilterSettings {
        where_text: "a > 0".to_string(),
        order_text: "  ".to_string(),
    };
    let (sql, ..) = run(plan(&request, Some(&item), &PanelFacts::default()));
    assert!(sql.contains("WHERE a > 0"));
    assert!(
        !sql.contains("ORDER BY b"),
        "空白排序不该被当成一条 ORDER BY：{sql}"
    );
}

#[test]
fn apply_filter_settings_with_empty_where_is_refused() {
    let item = entry("select 1", Some("c1"));
    let request = ResultRequest::ApplyFilterSettings {
        where_text: "   ".to_string(),
        order_text: "b desc".to_string(),
    };
    assert!(matches!(
        plan(&request, Some(&item), &PanelFacts::default()),
        Plan::Refused(_)
    ));
}

// ---------------- 历史导航 ----------------

#[test]
fn navigate_history_reruns_target_state_and_reports_position() {
    let item = entry("select 1", Some("c1"));
    let facts = PanelFacts {
        history: Some((0, "select 2".to_string())),
        ..PanelFacts::default()
    };
    let (sql, placement, connection, position, show_sql) = run(plan(
        &ResultRequest::NavigateHistory(-1),
        Some(&item),
        &facts,
    ));
    assert_eq!(sql, "select 2", "后退 = 重跑那一格的 SQL");
    assert_eq!(placement, Placement::Replace);
    assert_eq!(connection.as_deref(), Some("c1"));
    assert_eq!(position, Some(0), "位置要交回面板，否则箭头按了不动");
    assert!(!show_sql);
}

#[test]
fn navigate_history_without_target_is_refused() {
    let item = entry("select 1", Some("c1"));
    let refused = plan(
        &ResultRequest::NavigateHistory(-1),
        Some(&item),
        &PanelFacts::default(),
    );
    assert!(matches!(refused, Plan::Refused(_)), "到头了就不提交");
}

#[test]
fn navigate_history_to_position_uses_that_state() {
    let item = entry("select 1", Some("c1"));
    let facts = PanelFacts {
        history_at: Some("select 3".to_string()),
        ..PanelFacts::default()
    };
    let (sql, _, _, position, _) = run(plan(
        &ResultRequest::NavigateHistoryTo(2),
        Some(&item),
        &facts,
    ));
    assert_eq!(sql, "select 3");
    assert_eq!(position, Some(2));
}

#[test]
fn navigate_history_to_stale_position_is_refused() {
    let item = entry("select 1", Some("c1"));
    let refused = plan(
        &ResultRequest::NavigateHistoryTo(9),
        Some(&item),
        &PanelFacts::default(),
    );
    assert!(matches!(refused, Plan::Refused(_)));
}

// ---------------- 分析 / 引用行 ----------------

#[test]
fn analysis_is_not_the_exec_channel_business() {
    // 刀 10 起分析的归属是宿主 + 进程内 DuckDB 的桥接表（`editor_result_analysis`）。
    // 有人绕开宿主直接把 `Analysis` 推到翻译层时，必须如实拒绝——不能拿源库连接去跑
    // 一条引用 `tmp_q_` 的语句（源库上只会「表不存在」）。
    let item = entry("select 1", Some("c1"));
    let refused = plan(
        &ResultRequest::Analysis {
            sql: "select count(*) as \"行数\" from {table}".to_string(),
        },
        Some(&item),
        &PanelFacts::default(),
    );
    assert!(matches!(refused, Plan::Refused(_)));
}

#[test]
fn reference_rows_open_a_new_result_set() {
    let item = entry("select 1", Some("c1"));
    let (sql, placement, _, _, _) = run(plan(
        &ResultRequest::OpenReferenceRows {
            sql: "select * from ref where id = 7".to_string(),
        },
        Some(&item),
        &PanelFacts::default(),
    ));
    assert_eq!(sql, "select * from ref where id = 7");
    assert_eq!(placement, Placement::NewSet);
}

// ---------------- 下发筛选（关键词 → 每列 CAST … LIKE） ----------------

#[test]
fn pushdown_expands_each_column_into_a_like_and_opens_a_new_set() {
    // 断言口径对齐旧宿主：关键词不是一条 WHERE 条件，而是**每列**都转成文本后 LIKE；
    // 结局面是新结果集（原结果保留，原型 §5.5）
    let item = entry("select a from t", Some("c1"));
    let facts = PanelFacts {
        dialect: Some("mysql".to_string()),
        ..PanelFacts::default()
    };
    let (sql, placement, connection, _, show_sql) = run(plan(
        &ResultRequest::PushdownFilter {
            value: "7".to_string(),
        },
        Some(&item),
        &facts,
    ));
    assert_eq!(
        sql,
        "SELECT * FROM (\nselect a from t\n) AS rds_filtered\nWHERE (CAST(a AS CHAR) LIKE '%7%' ESCAPE '!')",
        "MySQL 侧 CAST 目标是 CHAR，不是 TEXT；原查询被包成子查询（列名据此保持原样）"
    );
    assert_eq!(
        placement,
        Placement::NewSet,
        "下发产生新结果集，不替换当前结果"
    );
    assert_eq!(connection.as_deref(), Some("c1"));
    assert!(show_sql, "改写后的语句要让用户看得见");
}

#[test]
fn pushdown_cast_type_follows_the_dialect() {
    use rds_app::editor_result_exec::filter_cast_type;
    assert_eq!(filter_cast_type("mysql"), Some("CHAR"));
    assert_eq!(filter_cast_type("oracle"), Some("VARCHAR2(4000)"));
    assert_eq!(filter_cast_type("mssql"), Some("NVARCHAR(MAX)"));
    for dialect in ["postgres", "duckdb", "sqlite", "ansi"] {
        assert_eq!(filter_cast_type(dialect), Some("TEXT"), "{dialect} 用 TEXT");
    }
    assert_eq!(
        filter_cast_type("foxpro"),
        None,
        "认不出的方言不许猜一个类型"
    );
}

#[test]
fn pushdown_without_dialect_is_refused() {
    let item = entry("select a from t", Some("c1"));
    let refusal = match plan(
        &ResultRequest::PushdownFilter {
            value: "7".to_string(),
        },
        Some(&item),
        &PanelFacts::default(),
    ) {
        Plan::Refused(text) => text,
        other => panic!("期望拒绝，得到 {other:?}"),
    };
    assert!(
        refusal.contains("方言"),
        "拒绝文案要说清是方言读不到：{refusal}"
    );
}

#[test]
fn pushdown_with_unknown_dialect_is_refused_not_guessed() {
    let item = entry("select a from t", Some("c1"));
    let facts = PanelFacts {
        dialect: Some("foxpro".to_string()),
        ..PanelFacts::default()
    };
    let refusal = match plan(
        &ResultRequest::PushdownFilter {
            value: "7".to_string(),
        },
        Some(&item),
        &facts,
    ) {
        Plan::Refused(text) => text,
        other => panic!("期望拒绝，得到 {other:?}"),
    };
    assert!(
        refusal.contains("foxpro"),
        "拒绝文案要点名是哪个方言：{refusal}"
    );
}

#[test]
fn pushdown_with_empty_needle_is_refused() {
    let item = entry("select a from t", Some("c1"));
    let facts = PanelFacts {
        dialect: Some("postgres".to_string()),
        ..PanelFacts::default()
    };
    assert!(matches!(
        plan(
            &ResultRequest::PushdownFilter {
                value: "   ".to_string(),
            },
            Some(&item),
            &facts,
        ),
        Plan::Refused(_)
    ));
}

// ---------------- 取下一段 / 取全部（刀 1b） ----------------

#[test]
fn fetch_more_appends_the_next_page_from_loaded_rows() {
    // 续取 = 原查询 + `after_row`(已加载行数) + `Append`（新段 move 并入当前那份）
    let item = entry("select 1", Some("c1")).with_has_more(true); // 报过「还有一段」才许续取
    match plan(
        &ResultRequest::FetchMore,
        Some(&item),
        &PanelFacts::default(),
    ) {
        Plan::Run(run) => {
            assert_eq!(run.sql, "select 1", "续取跑的就是原查询");
            assert_eq!(run.placement, Placement::Append, "新段接在当前那份后面");
            assert_eq!(
                run.fetch.after_row,
                Some(1),
                "after_row = 已加载行数（测试条目只有 1 行）"
            );
            assert!(!run.fetch.all, "取下一段不是取全部");
            assert_eq!(run.connection.as_deref(), Some("c1"));
            let notice = run
                .notice
                .expect("窗口重跑的取舍要如实说，不能装作游标稳定");
            assert!(notice.contains("ORDER BY"), "{notice}");
        }
        other => panic!("期望可以提交，得到 {other:?}"),
    }
}

#[test]
fn fetch_more_without_more_is_refused_not_rerun() {
    // 没有下一段还按按钮：拒绝并说清，不白跑一遍窗口
    let item = entry("select 1", Some("c1")); // has_more 缺省 false
    let refusal = match plan(
        &ResultRequest::FetchMore,
        Some(&item),
        &PanelFacts::default(),
    ) {
        Plan::Refused(text) => text,
        other => panic!("期望拒绝，得到 {other:?}"),
    };
    assert!(refusal.contains("取完"), "{refusal}");
}

#[test]
fn fetch_more_of_analysis_result_is_refused() {
    // 分析结果是当时那份已抓行算出来的，续取拿不回它的源数据
    let item = entry("select 1", Some("c1"))
        .with_analysis(true)
        .with_has_more(true);
    assert!(matches!(
        plan(
            &ResultRequest::FetchMore,
            Some(&item),
            &PanelFacts::default()
        ),
        Plan::Refused(_)
    ));
}

#[test]
fn fetch_all_reruns_everything_and_replaces_the_slot() {
    // 取全部 = 从头取到底 + `Replace`：引擎口径是「取全部时 after_row 作废」，
    // 接在已加载段后面（Append）会整段重行——落位必须是原位换掉
    let item = entry("select 1", Some("c1")).with_has_more(true);
    match plan(
        &ResultRequest::FetchAll,
        Some(&item),
        &PanelFacts::default(),
    ) {
        Plan::Run(run) => {
            assert_eq!(run.sql, "select 1");
            assert_eq!(
                run.placement,
                Placement::Replace,
                "取全部从第 0 行取到底，Append 会整段重行"
            );
            assert!(run.fetch.all);
            assert_eq!(run.fetch.after_row, None);
            assert_eq!(run.connection.as_deref(), Some("c1"));
        }
        other => panic!("期望可以提交，得到 {other:?}"),
    }
}

#[test]
fn ask_fetch_all_is_left_to_the_host_not_the_translator() {
    // 「先问一声」是宿主的事（弹确认浮层读 `can_fetch_more`），不是一次执行：
    // 就算漏到翻译层，诚实结局也是交回，而不是替用户决定取全部
    let item = entry("select 1", Some("c1"));
    assert_eq!(
        plan(
            &ResultRequest::AskFetchAll,
            Some(&item),
            &PanelFacts::default()
        ),
        Plan::Unrouted,
        "AskFetchAll 属宿主确认流程，不在翻译层"
    );
}

// ---------------- 统计行数（CountRows） ----------------

#[test]
fn row_count_runs_a_count_query_without_touching_the_slot() {
    // 已接（M7 缺口 `CountRows`）：包成 `SELECT COUNT(*)` 下发，落位 `Count`——
    // 原结果必须留着，用户要的只是「一共多少行」，不是一份新结果
    let item = entry("select * from orders ORDER BY id LIMIT 100", Some("c1"));
    match plan(
        &ResultRequest::CountRows,
        Some(&item),
        &PanelFacts::default(),
    ) {
        Plan::Run(run) => {
            assert_eq!(
                run.sql, "SELECT COUNT(*) FROM (\nselect * from orders\n) rds_count",
                "只包一层，顶层 ORDER BY / LIMIT 都去掉：{}",
                run.sql
            );
            assert_eq!(run.placement, Placement::Count, "计数不落槽");
            assert_eq!(run.connection.as_deref(), Some("c1"));
            assert!(
                !run.show_sql,
                "计数语句是自动生成的，摊到「执行SQL」页签会让人以为自己执行了它"
            );
            let notice = run
                .notice
                .expect("去掉了 LIMIT 要说明，否则数字变大无从解释");
            assert!(notice.contains("LIMIT 100"), "{notice}");
        }
        other => panic!("期望可以提交，得到 {other:?}"),
    }
}

#[test]
fn row_count_without_result_is_refused() {
    assert!(matches!(
        plan(&ResultRequest::CountRows, None, &PanelFacts::default()),
        Plan::Refused(_)
    ));
}

#[test]
fn row_count_of_analysis_result_is_refused() {
    // 分析结果是当时那份已抓行算出来的：它的 SQL 数不到源表总行数，如实拒绝
    let item = entry("select 1", Some("c1")).with_analysis(true);
    assert!(matches!(
        plan(
            &ResultRequest::CountRows,
            Some(&item),
            &PanelFacts::default()
        ),
        Plan::Refused(_)
    ));
}

#[test]
fn grouping_runs_a_group_query_and_keeps_the_main_result() {
    // 已接（M7 缺口 `RunGroupingQuery`）：分组落 `Grouping` 档——表不进结果槽，
    // 由执行泵交给面板「分组」页的内嵌网格（DBeaver `GroupingResultsContainer` 同口径）
    let item = entry(
        "select id, name from users ORDER BY id LIMIT 100",
        Some("c1"),
    );
    match plan(
        &ResultRequest::RunGroupingQuery {
            columns: vec!["name".to_string()],
            duplicates_only: true,
        },
        Some(&item),
        &PanelFacts::default(),
    ) {
        Plan::Run(run) => {
            assert_eq!(
                run.sql,
                "SELECT name, COUNT(*) AS count\nFROM (\nselect id, name from users\n) AS src\nGROUP BY name\nHAVING COUNT(*) > 1",
                "分组包一层派生表（分组键是结果集的列），顶层 ORDER BY / LIMIT 都去掉：{}",
                run.sql
            );
            assert_eq!(run.placement, Placement::Grouping, "分组结果不顶主结果");
            assert_eq!(run.connection.as_deref(), Some("c1"));
            assert!(!run.show_sql, "分组语句是替用户拼的，不摊到「执行SQL」页签");
            let notice = run
                .notice
                .expect("去掉的 LIMIT 要说明，否则分组数变小无从解释");
            assert!(notice.contains("LIMIT 100"), "{notice}");
        }
        other => panic!("期望可以提交，得到 {other:?}"),
    }
}

#[test]
fn grouping_without_columns_is_refused() {
    let item = entry("select id from users", Some("c1"));
    match plan(
        &ResultRequest::RunGroupingQuery {
            columns: Vec::new(),
            duplicates_only: false,
        },
        Some(&item),
        &PanelFacts::default(),
    ) {
        Plan::Refused(reason) => assert!(reason.contains("分组列"), "{reason}"),
        other => panic!("期望拒绝，得到 {other:?}"),
    }
}

#[test]
fn grouping_without_result_is_refused() {
    match plan(
        &ResultRequest::RunGroupingQuery {
            columns: vec!["id".to_string()],
            duplicates_only: false,
        },
        None,
        &PanelFacts::default(),
    ) {
        Plan::Refused(reason) => assert!(reason.contains("没有可分组"), "{reason}"),
        other => panic!("期望拒绝，得到 {other:?}"),
    }
}

#[test]
fn row_editing_requests_are_left_to_m7() {
    let item = entry("select 1", Some("c1"));
    for request in [
        ResultRequest::InsertRowBelow(None),
        ResultRequest::DeleteRow(0),
    ] {
        assert_eq!(
            plan(&request, Some(&item), &PanelFacts::default()),
            Plan::Unrouted,
            "{request:?} 是写库路径（M7-6），翻译层不碰"
        );
    }
}
