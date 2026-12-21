//! K10c 回归：**分析通道零搬运** —— 结果留在 DuckDB，回执只带"表名 / 行数"，面板认领后再读。
//!
//! ## 钉的是什么
//!
//! 分析通道（本地加速 / 联邦）跑的就是分析实例的 DuckDB 会话：结果本来就在库里。
//! 旧路是「`SESSION.run(sql)` 取回全量行 → `table()` 物化 → 面板 `try_spill` 再建一遍表」，
//! 同一份数据搬两次，大结果时两侧各等一遍。本刀改成会话上 `CREATE TABLE … AS`，
//! 回执只带 `SpillRef`，消费侧与 K5 落表档**同一个认领路径**。
//!
//! 三条口径：
//! 1. 被调用的通道确实落了表：`spill` 有值、`table.rows()` 为空、`row_count()` 照报；
//! 2. 面板认领后 `RowSource` 指向那张表（`is_spilled()`），不再建一份内存源；
//! 3. **读回来的值是真的**：窗口读首格是原始值（不是空串、不是 0 行）。
//!
//! 不连真库：联邦档在没有登记主源时回落 `memory`，`range()` 足够造数据。

use editor_model::channel::ExecChannel;
use editor_model::contract::exec::FetchDirective;
use editor_model::result::{Envelope, ExecMeta, Outcome, Placement};
use editor_services::sql::analysis::{AnalysisGateway, AnalysisRequest};
use rds_app::editor_ports::analysis::WorkbenchAnalysis;
use rds_app::editor_result::entry_of;

/// 跑一次分析通道（联邦档：无登记主源时落 `memory`）
fn run(sql: &str) -> editor_services::sql::executor::QueryOutcome {
    let analysis = WorkbenchAnalysis::new().expect("分析通道起不来");
    analysis
        .run(AnalysisRequest {
            channel: ExecChannel::Federated,
            connection: "",
            owner: "doc-k10c",
            sql,
            fetch: FetchDirective::default(),
        })
        .expect("分析通道执行失败")
}

#[test]
fn analysis_channel_leaves_the_rows_in_duckdb_and_the_panel_claims_the_table() {
    let outcome = run("SELECT i AS n, 'v' || CAST(i AS VARCHAR) AS label FROM range(1, 11) t(i)");

    // ① 回执只带表名与行数：行没有回到 Rust
    let spill = outcome
        .spill
        .clone()
        .expect("分析档必须落表：结果本来就在 DuckDB 里，不该再取回 Rust");
    assert_eq!(spill.rows, 10, "行数照报");
    assert!(!spill.table.is_empty(), "表名不能是空的");
    assert!(
        outcome.table.rows().is_empty(),
        "零搬运：行留在库里，回执不能带一行"
    );
    assert_eq!(outcome.table.row_count(), 10, "行数由 reported_rows 说");
    assert_eq!(outcome.table.column_count(), 2, "列得带回来（面板要用）");
    assert_eq!(outcome.table.columns()[0].name(), "n");
    assert_eq!(outcome.table.columns()[1].name(), "label");

    // ② 宿主认领：与 K5 落表档同一个路径（`meta.spill` → `adopt_spill`）
    let envelope = Envelope::new(
        "doc-k10c",
        "run-k10c",
        Some(1),
        Outcome::Table(outcome.table),
    )
    .with_meta(ExecMeta {
        sql: "SELECT i AS n, 'v' || CAST(i AS VARCHAR) AS label FROM range(1, 11) t(i)"
            .to_string(),
        connection: None,
        channel: ExecChannel::Federated,
        placement: Placement::NewSet,
        affected_rows: None,
        has_more: false,
        audit: None,
        spill: Some(spill),
    });
    let entry = entry_of(envelope).expect("表格回执应当成条目");
    assert_eq!(entry.row_count(), 10, "行数照报，不能显示 0 行");
    assert!(
        entry.source.is_spilled(),
        "落表回执必须认领成 Spill 源，不能在面板里再搬一份"
    );

    // ③ 读回来的值是真的：窗口读第一行
    let mut window = entry.source.window(0, 2).expect("读表失败");
    assert_eq!(window.len(), 2, "窗口读该给两行");
    let first = window.remove(0);
    assert_eq!(
        first[0],
        editor_model::result::CellValue::Int(1),
        "首格是原始值：落表 / 认领链路不能把数据弄丢"
    );
    assert_eq!(
        first[1],
        editor_model::result::CellValue::Text("v1".to_string()),
        "文本列也照原样回来"
    );
}

/// 同一条结果连跑两次：第二次读的是第一张表（不重新回 Rust），两次都能认领成独立表
#[test]
fn analyzing_the_same_result_twice_never_returns_to_rust() {    let first = run("SELECT i AS n FROM range(1, 6) t(i)");
    let first_table = first.spill.clone().expect("第一次落表").table;

    let second = run(&format!(
        "SELECT n * 2 AS doubled FROM memory.rds_tmp.\"{first_table}\""
    ));
    let second_spill = second.spill.clone().expect("第二次落表");
    assert_ne!(
        second_spill.table, first_table,
        "每次分析都建自己的表：表名唯一，互不覆盖"
    );
    assert_eq!(second_spill.rows, 5);
    assert!(second.table.rows().is_empty(), "第二次同样零搬运");
}

/// 编辑器里粘来的 SQL 常带尾分号：CTAS 拼装必须能吃下它
#[test]
fn trailing_semicolon_does_not_break_the_create_table_as() {
    let outcome = run("SELECT 1 AS n;\n");
    let spill = outcome.spill.expect("带尾分号也要落表");
    assert_eq!(spill.rows, 1);
    assert_eq!(outcome.table.column_count(), 1);
}

/// 重名列：DuckDB 的 CTAS 会把第二个 `a` 改成 `a_1`（2.0.1 实测）。
///
/// 这里钉住的是"**不能丢列、也不能失败**"——列名唯一化是已知差异：结果集只按列序读表
/// （`SELECT *`），值一位不动；反过来拿两份同名 `a` 拼导出 / 引用才真会歧义。
#[test]
fn duplicate_column_names_keep_every_column() {
    let outcome = run("SELECT 1 AS a, 2 AS a");
    let names: Vec<String> = outcome
        .table
        .columns()
        .iter()
        .map(|column| column.name().to_string())
        .collect();
    assert_eq!(names, vec!["a".to_string(), "a_1".to_string()], "两列都得在");
    assert_eq!(outcome.table.row_count(), 1);
    assert_eq!(outcome.spill.expect("照样落表").rows, 1);
}


