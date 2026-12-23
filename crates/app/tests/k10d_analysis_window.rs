//! K10d 回归：**分析通道只取一页、产物不落表** —— 取代 K10c 的「每次 `CREATE TABLE AS`」。
//!
//! ## 为什么改成钉 K10d
//!
//! K10c 当年把分析档做成「每次执行都 `CREATE TABLE … AS`，回执只带 `SpillRef`」，
//! 于是分析一句 `SELECT` 也会在 `rds_tmp` 里留下匿名表。K10d 把它反过来：
//! **查询产物默认只渲染、行回 Rust**；要不要落表是用户在表层主动确认的动作，执行器不代劳。
//! 原来钉 K10c 的用例（`k10c_analysis_zero_copy.rs`）断言的是「必须落表」，
//! 与新契约相反——留着只会一直红，所以整体换成这一份。
//!
//! ## 钉的是哪几条
//!
//! 1. 分析档跑完 `spill` **必须为空**：`rds_tmp` 里不留匿名表，行在回执里；
//! 2. 首屏只取一页（`DEFAULT_FETCH_ROWS` + 1 行探针），`truncated` 如实说「还有更多」；
//! 3. 续取是「套窗口重跑」：`page_after(n)` 跳掉前 n 行，首格就是第 n+1 行（跳行真生效）；
//! 4. 「取全部」不套窗口，一次取到底且不报截断；
//! 5. 编辑器里粘来的尾分号不炸窗；重名列不丢列。
//!
//! 不连真库：联邦档在没有登记主源时落 `memory`，`range()` 足够造数据。

use editor_model::channel::ExecChannel;
use editor_model::contract::exec::FetchDirective;
use editor_model::result::CellValue;
use editor_services::sql::analysis::{AnalysisGateway, AnalysisRequest};
use rds_app::editor_ports::analysis::WorkbenchAnalysis;
use engine::services::sql_service::DEFAULT_FETCH_ROWS;

/// 跑一次分析通道（联邦档：无登记主源时落 `memory`）
fn run_with(sql: &str, fetch: FetchDirective) -> editor_services::sql::executor::QueryOutcome {
    let analysis = WorkbenchAnalysis::new().expect("分析通道起不来");
    analysis
        .run(AnalysisRequest {
            channel: ExecChannel::Federated,
            connection: "",
            owner: "doc-k10d",
            sql,
            fetch,
        })
        .expect("分析通道执行失败")
}

/// 首屏一页
fn run(sql: &str) -> editor_services::sql::executor::QueryOutcome {
    run_with(sql, FetchDirective::default())
}

/// 一行里的值（越界直接 panic：行宽由 `TableData::new` 保证过）
fn cell(outcome: &editor_services::sql::executor::QueryOutcome, row: usize, col: usize) -> String {
    match &outcome.table.rows()[row][col] {
        CellValue::Int(value) => value.to_string(),
        CellValue::Text(text) => text.clone(),
        other => format!("{other:?}"),
    }
}

#[test]
fn analysis_channel_returns_rows_without_spilling() {
    let outcome = run("SELECT i AS n, 'v' || CAST(i AS VARCHAR) AS label FROM range(1, 11) t(i)");

    // ① 不落表：`rds_tmp` 里不留匿名表，行就在回执里
    assert!(
        outcome.spill.is_none(),
        "分析档不再落表（K10d）：产物只渲染，落表是用户在表层确认的动作"
    );
    assert_eq!(outcome.table.row_count(), 10, "行回 Rust，行数照报");
    assert_eq!(outcome.table.column_count(), 2, "列得带回来（面板要用）");
    assert_eq!(outcome.table.columns()[0].name(), "n");
    assert_eq!(outcome.table.columns()[1].name(), "label");
    assert_eq!(cell(&outcome, 0, 0), "1", "首格是原始值");
    assert_eq!(cell(&outcome, 0, 1), "v1", "文本列也照原样回来");
    assert!(!outcome.table.truncated(), "10 行一页装得下，不许报截断");
}

#[test]
fn first_page_stops_at_the_fetch_rows_and_says_there_is_more() {
    let outcome = run("SELECT i AS n FROM range(1, 1201) t(i)");

    assert_eq!(
        outcome.table.row_count(),
        DEFAULT_FETCH_ROWS,
        "首屏只取一页：多取的那一行是探针，不进网格"
    );
    assert!(
        outcome.table.truncated(),
        "1200 行没取完，必须如实说「还有更多」"
    );
    assert_eq!(cell(&outcome, 0, 0), "1", "首屏从第 1 行开始");
}

#[test]
fn resuming_skips_the_loaded_rows() {
    let first = run("SELECT i AS n FROM range(1, 1201) t(i)");
    let loaded = first.table.row_count();

    let next = run_with(
        "SELECT i AS n FROM range(1, 1201) t(i)",
        FetchDirective::page_after(loaded),
    );
    assert_eq!(next.table.row_count(), DEFAULT_FETCH_ROWS, "续取也是一页");
    assert_eq!(
        cell(&next, 0, 0),
        (loaded + 1).to_string(),
        "跳行没生效就会又给第 1 行——这一行就是证据"
    );
    assert!(next.spill.is_none(), "续取同样不落表");
}

#[test]
fn fetch_all_skips_the_window() {
    let outcome = run_with(
        "SELECT i AS n FROM range(1, 1201) t(i)",
        FetchDirective::everything(),
    );

    assert_eq!(outcome.table.row_count(), 1200, "取全部一行不少");
    assert!(!outcome.table.truncated(), "取到底不算截断");
    assert!(outcome.spill.is_none(), "取全部也不落表");
}

/// 编辑器里粘来的 SQL 常带尾分号：窗口包装必须能吃下它
#[test]
fn trailing_semicolon_does_not_break_the_window() {
    let outcome = run("SELECT 1 AS n;\n");

    assert_eq!(outcome.table.row_count(), 1);
    assert_eq!(outcome.table.column_count(), 1);
    assert_eq!(cell(&outcome, 0, 0), "1");
}

/// 重名列：DuckDB 会把第二个 `a` 改名（2.0.1 实测 `a_1`）。
///
/// 这里钉住的是「**不能丢列、也不能失败**」：名字唯一化是已知差异，值一位不动。
#[test]
fn duplicate_column_names_keep_every_column() {
    let outcome = run("SELECT 1 AS a, 2 AS a");

    assert_eq!(outcome.table.column_count(), 2, "两列都得在");
    assert_eq!(outcome.table.row_count(), 1);
    assert_eq!(cell(&outcome, 0, 0), "1");
    assert_eq!(cell(&outcome, 0, 1), "2");
    let names: Vec<&str> = outcome
        .table
        .columns()
        .iter()
        .map(|column| column.name())
        .collect();
    assert_ne!(names[0], names[1], "两列不能同名：面板按列名索引");
}
