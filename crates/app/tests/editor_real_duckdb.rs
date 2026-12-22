//! M7-F-10（任务板 #13）第一刀：**真库**覆盖执行通道，不碰外部服务。
//!
//! 为什么是 DuckDB：本机内嵌、`:memory:` 开库即可，CI 上不需要 MySQL/PG 容器；
//! `crates\workbench\tests\official_driver_real.rs` 那套要环境变量喂 URL，覆盖的是
//! Official 驱动的 TLS/URL 归一，与「编辑器执行通道能不能把真 SQL 跑出结果」不是一回事。
//!
//! 验什么：`assemble_exec` 装配出来的**真** `ExecService`（4 worker tokio runtime +
//! `ConnectionExecutor` + `WorkbenchSqlGateway` + 引擎 + 驱动）收到 `select 1;` 之后，
//! `drain()` 必须交出一条 `Finished`，信封里是**表格**（1 行 1 列），不是 `Error` / `Message`。
//! 这条链上的每一跳都是生产实现，没有 `FakeExec`、没有假网关。
//!
//! 建连为什么走 `create_connection_with_registry`：引擎在 `connection_manager.rs:216` 明写
//! 它是「测试 / 工具入口」（不落库、不走对话框），生产入口 `ConnectionService::connect_with_type`
//! 要项目上下文与持久化，测试里不该拖进来。

use std::sync::Arc;
use std::time::{Duration, Instant};

use editor_model::channel::ExecChannel;
use editor_model::contract::exec::{ExecEvent, ExecRequest};
use editor_model::ids::{ConnRef, DocumentId, LangId};
use editor_model::result::Outcome;
use editor_model::session::ExecTarget;
use rds_app::editor_ports::exec::assemble_exec;
use rds_app::editor_ports::sql::WorkbenchSqlGateway;

/// 提交后最多等多久收终态（真 DuckDB 跑 `select 1` 是毫秒级，余量给首次建库与线程起转）
const WAIT: Duration = Duration::from_secs(20);

/// 真库一条：`select 1;` 经执行通道回来是表格，且值就是 1。
#[test]
fn a_real_duckdb_select_comes_back_as_a_table_through_the_exec_channel() {
    let (id, table) = run_real_duckdb("select 1;");
    assert!(!id.is_empty(), "真建连应拿到连接 id");
    assert_eq!(table.row_count(), 1, "select 1 应回 1 行：{table:?}");
    assert_eq!(table.columns().len(), 1, "select 1 应回 1 列：{table:?}");
    assert_eq!(
        table.rows()[0].first().map(|c| c.as_text()),
        Some("1".to_string()),
        "单元格应是 1：{table:?}"
    );
}

/// 同一条链再跑一次带列的项目式写法：两列两行，确认不是「恰好一条语句能过」。
#[test]
fn a_real_duckdb_multi_row_query_keeps_both_rows() {
    let (_id, table) = run_real_duckdb("select 1 as a, 'x' as b union all select 2, 'y';");
    assert_eq!(table.row_count(), 2, "union all 应回 2 行：{table:?}");
    assert_eq!(table.columns().len(), 2, "应回 2 列：{table:?}");
}

/// 建真连接 → 装配真执行面 → 提交 → 等到 `Finished` → 断言是表格。
fn run_real_duckdb(
    sql: &str,
) -> (String, editor_model::result::TableData) {
    // 内置驱动（含 DuckDbDriverFactory）要先注册，否则 `create_connection_with_registry`
    // 的 `DriverRegistry::resolve_with_report` 直接报 DriverNotFound。
    engine::driver::AutoDriverRegistrar::auto_register();

    let runtime = tokio::runtime::Runtime::new().expect("测试 runtime");
    let conn_id = runtime
        .block_on(async {
            let mut config = engine::driver::DriverConnectionConfig::new("duckdb");
            config.name = Some("M7-F-10 真库覆盖".to_string());
            // `:memory:` 每次都是独立库：不与其它测试抢同一个 DuckDB 文件句柄
            // （Windows 上同一文件同进程只允许 1 个连接）。
            config.database = Some(":memory:".to_string());
            engine::connection_manager::get_connection_manager()
                .create_connection_with_registry(config)
                .await
                .expect("建 DuckDB 连接")
                .0
        });
    drop(runtime);

    let gateway = WorkbenchSqlGateway::new().expect("装配 SQL 网关");
    let exec = assemble_exec(Arc::new(gateway), ExecChannel::Source, 60_000)
        .expect("装配执行面");
    let service = exec.service();

    // 【K11b-1】执行器按「文档 id = 会话 id」取独占连接，会话没登记就报 [CONN_NO_ACTIVE]。
    // 生产由工作台开 tab 时调 `open_session`（`workbench/src/view/lifecycle.rs`），测试自己补。
    let document = DocumentId::new("doc-m7-f-10-real");
    engine::connection_manager::get_connection_manager().open_session(&conn_id, document.as_str());

    service
        .submit(ExecRequest::new(
            document,
            "handle-m7-f-10",
            ExecTarget::Connection(ConnRef::new(conn_id.clone())),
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
                Outcome::Table(table) => (conn_id, table),
                other => panic!("期望表格结果，实际 {other:?}（SQL：{sql}）"),
            };
        }
        assert!(
            Instant::now() < deadline,
            "执行通道 {WAIT:?} 内没有交出 Finished（SQL：{sql}）"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
