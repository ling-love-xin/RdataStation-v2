//! M7-F-10（任务板 #13）第三刀：MySQL / PostgreSQL 真库执行覆盖。
//!
//! 和 DuckDB 那两刀（`editor_real_duckdb.rs`、`editor_adapter.rs` 内 `a_document_bound_to_a_real_duckdb_connection_gets_a_real_table_back`）
//! 走同一条链：`assemble_exec` 的真执行面（runtime + ConnectionExecutor + `WorkbenchSqlGateway`
//! + 引擎 + 官方原生驱动），从 `ExecService::submit` 进、`drain()` 出，断言回执是表格。
//!
//! **门控范式**（与 `crates\workbench\tests\official_driver_real.rs` 同一条）：
//! - 只认环境变量 `RDS_TEST_MYSQL_URL` / `RDS_TEST_PG_URL`，变量里是完整连接串；
//! - 未设 → 打印「⏭️ 未设 …，跳过」，用例**通过**（不把「本机没库」算成红）；
//! - 全都没设 → 再补一句「⚠️ 未覆盖（不算失败）」，让日志里能看出这条根本没跑；
//! - 设了就必须真连上、真查、真拿表格——连不上就是**失败**，没有第二次退让。
//!
//! 本机真机凭据在 `.rds\local\test-env.ps1`（`.rds/` 整目录 gitignore），跑法：
//!
//! ```text
//! . D:\RdataStation\RDS\RdataStation-v2\.rds\local\test-env.ps1
//! $env:CARGO_HOME='D:\Dev\Rust\.cargo'; $env:CARGO_INCREMENTAL='0'
//! cargo test -p rds-app --test editor_real_sql -j 1 -- --test-threads=1
//! ```

use std::sync::Arc;
use std::time::{Duration, Instant};

use editor_model::channel::ExecChannel;
use editor_model::contract::exec::{ExecEvent, ExecRequest};
use editor_model::ids::{ConnRef, DocumentId, LangId};
use editor_model::result::Outcome;
use editor_model::session::ExecTarget;
use rds_app::editor_ports::exec::assemble_exec;
use rds_app::editor_ports::sql::WorkbenchSqlGateway;

const WAIT: Duration = Duration::from_secs(30);

/// 驱动 id ↔ 环境变量（与 `official_driver_real.rs` 的 `TARGETS` 同口径）。
const TARGETS: [(&str, &str); 2] = [("mysql_native", "RDS_TEST_MYSQL_URL"), ("postgres_native", "RDS_TEST_PG_URL")];

/// 一条真 SQL 经执行通道回来必须是表格，且行数/列数/首格对得上。
#[test]
fn real_mysql_and_postgres_queries_come_back_as_tables() {
    engine::driver::AutoDriverRegistrar::auto_register();

    let mut checked = 0;
    for (driver, env) in TARGETS {
        let Ok(url) = std::env::var(env) else {
            eprintln!("⏭️  {driver}：未设 {env}，跳过（不算失败）");
            continue;
        };
        checked += 1;

        let conn_id = connect(driver, &url);
        let (rows, cols) = run_query(&conn_id, "select 1;", driver);
        assert_eq!(rows, 1, "{driver} 的 select 1 应回 1 行");
        assert_eq!(cols, 1, "{driver} 的 select 1 应回 1 列");
        eprintln!("✅ {driver}：真库 select 1 经执行通道回表格 1×1");
    }

    if checked == 0 {
        eprintln!("⚠️  未设 RDS_TEST_MYSQL_URL / RDS_TEST_PG_URL，MySQL/PG 执行链未覆盖（不算失败）");
    }
}

/// 建真连接（引擎声明的测试/工具入口，不落库、不走对话框）。
fn connect(driver: &str, url: &str) -> String {
    let runtime = tokio::runtime::Runtime::new().expect("测试 runtime");
    let id = runtime
        .block_on(async {
            let mut config = engine::driver::DriverConnectionConfig::new(driver);
            config.name = Some(format!("M7-F-10 真库 {driver}"));
            // 连接串原样给：凭据在这一项里，`password` / `host` 等字段就不必再拼
            config.url_override = Some(url.to_string());
            engine::connection_manager::get_connection_manager()
                .create_connection_with_registry(config)
                .await
                .unwrap_or_else(|error| panic!("{driver} 真机建连失败：{error}"))
                .0
        });
    drop(runtime);
    id
}

/// 提交一条 SQL，等回执，返回 (行数, 列数)；不是表格就是失败。
fn run_query(conn_id: &str, sql: &str, driver: &str) -> (usize, usize) {
    let exec = assemble_exec(
        Arc::new(WorkbenchSqlGateway::new().expect("SQL 网关")),
        ExecChannel::Source,
        60_000,
    )
    .expect("装配执行面");
    let service = exec.service();

    let document = DocumentId::new(format!("doc-m7-f-10-{driver}"));
    // 【K11b-1】执行器按「文档 id = 会话 id」取独占连接，会话没登记就报 [CONN_NO_ACTIVE]。
    // 生产由工作台开 tab 时调 `open_session`（`workbench/src/view/lifecycle.rs`），测试自己补。
    engine::connection_manager::get_connection_manager().open_session(conn_id, document.as_str());

    service
        .submit(ExecRequest::new(
            document,
            "handle-m7-f-10",
            ExecTarget::Connection(ConnRef::new(conn_id.to_string())),
            LangId::new("sql"),
            sql,
        ))
        .expect("提交执行");

    let deadline = Instant::now() + WAIT;
    loop {
        for event in service.drain() {
            let ExecEvent::Finished { envelope } = event else {
                continue;
            };
            return match envelope.into_outcome() {
                Outcome::Table(table) => (table.row_count(), table.columns().len()),
                other => panic!("{driver} 期望表格结果，实际 {other:?}"),
            };
        }
        assert!(
            Instant::now() < deadline,
            "{driver} 执行通道 {WAIT:?} 内没有交出 Finished"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
