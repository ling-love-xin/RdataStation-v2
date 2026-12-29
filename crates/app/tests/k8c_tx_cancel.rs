//! K8c：**事务内（写回）语句能被用户取消**（真机）。
//!
//! 此前事务分支只有墙钟超时、没有任何取消口：`cancel_query` 打的是令牌表，而事务内
//! 语句没登记令牌，所以界面上按「停止」对正在跑的写回语句毫无作用。这一刀把事务内
//! 语句也登记进同一套令牌（`{conn}#{seq}`），并在 `tokio::select!` 里与执行 future 竞争。
//!
//! 断言三件事：
//! 1. `cancel` 被受理（执行器说得到停）；
//! 2. 回执在语句自己跑完之前就到（< 6s，而语句是 10s 的 sleep）——证明是"停住"而不是"等完"；
//! 3. 错误文案如实说「已放弃等待（服务端可能仍在执行）」并注明事务已回滚。
//!
//! 门控与 `editor_real_sql.rs` 同一条：只认 `RDS_TEST_MYSQL_URL` / `RDS_TEST_PG_URL`，
//! 未设跳过（通过）；设了连不上就是失败。

use std::sync::Arc;
use std::time::{Duration, Instant};

use editor_model::channel::ExecChannel;
use editor_model::contract::exec::{ExecEvent, ExecHandle, ExecRequest};
use editor_model::ids::{ConnRef, DocumentId, LangId};
use editor_model::result::Outcome;
use editor_model::session::ExecTarget;
use rds_app::editor_ports::exec::assemble_exec;
use rds_app::editor_ports::sql::WorkbenchSqlGateway;

/// 驱动 id ↔ 环境变量（口径同 `editor_real_sql.rs` / `k8b_writeback_real.rs`）
const TARGETS: [(&str, &str); 2] = [
    ("mysql_native", "RDS_TEST_MYSQL_URL"),
    ("postgres_native", "RDS_TEST_PG_URL"),
];

/// 拿不到的"长语句"：两库各自的 sleep，控制在 10s——取消若无效，用例会撞 6s 死线。
const SLOW_POSTGRES: &str = "select pg_sleep(10)";
const SLOW_MYSQL: &str = "select sleep(10)";

#[test]
fn tx_statement_stops_when_the_user_cancels_on_real_servers() {
    engine::driver::AutoDriverRegistrar::auto_register();

    let mut checked = 0;
    for (driver, env) in TARGETS {
        let Ok(url) = std::env::var(env) else {
            eprintln!("⏭️  {driver}：未设 {env}，跳过（不算失败）");
            continue;
        };
        checked += 1;
        check_one(driver, &url);
    }

    if checked == 0 {
        eprintln!(
            "⚠️  未设 RDS_TEST_MYSQL_URL / RDS_TEST_PG_URL，K8c 事务取消链未覆盖（不算失败）"
        );
    }
}

fn check_one(driver: &str, url: &str) {
    let gateway = WorkbenchSqlGateway::new().expect("SQL 网关");
    let conn = connect(driver, url);
    let document = DocumentId::new(format!("doc-k8c-{driver}"));

    // 会话连接：事务挂在 `s:<文档>` 上（K11c），没登记就开不出会话事务（同生产开 tab 的一步）
    engine::connection_manager::get_connection_manager().open_session(&conn, document.as_str());

    let exec = assemble_exec(Arc::new(gateway), ExecChannel::Source, 60_000).expect("装配执行面");
    let service = exec.service();

    let slow = if driver.starts_with("postgres") {
        SLOW_POSTGRES
    } else {
        SLOW_MYSQL
    };
    let request = ExecRequest::new(
        document,
        "handle-k8c",
        ExecTarget::Connection(ConnRef::new(conn)),
        LangId::new("sql"),
        slow,
    )
    .with_atomic(true);
    let handle = ExecHandle::from(&request);

    let started = Instant::now();
    service.submit(request).expect("提交事务内语句");

    // 等语句真的跑起来（700ms 足够下发到服务端并进入 sleep）
    std::thread::sleep(Duration::from_millis(700));
    assert!(
        service.cancel(&handle),
        "{driver} 停止未被受理：事务内语句还是停不下来"
    );

    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        for event in service.drain() {
            let ExecEvent::Finished { envelope } = event else {
                continue;
            };
            let elapsed = started.elapsed();
            let outcome = envelope.into_outcome();
            let Outcome::Error(error) = outcome else {
                panic!("{driver} 取消后期望失败回执，实际 {outcome:?}");
            };
            eprintln!("✅ {driver}：取消后 {elapsed:?} 收尾 = {error}");
            assert!(
                error.contains("已放弃等待"),
                "{driver} 文案没说明是用户取消：{error}"
            );
            // 事务已随连接被丢弃：再 rollback 的 `NotStarted` 不是"回滚失败"，
            // 不许拼到用户眼前（否则和"事务已回滚"自相矛盾）。
            assert!(
                !error.contains("回滚也失败"),
                "{driver} 文案自相矛盾（已回滚却又报回滚失败）：{error}"
            );
            assert!(
                elapsed < Duration::from_secs(6),
                "{driver} 没真停下（语句本身 10s），耗时 {elapsed:?}"
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{driver} 取消后 6s 内没交回执：事务内语句没有响应停止"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// 建真连接（与 `k8b_writeback_real.rs` 同一条引擎测试入口）
fn connect(driver: &str, url: &str) -> String {
    let runtime = tokio::runtime::Runtime::new().expect("测试 runtime");
    let id = runtime.block_on(async {
        let mut config = engine::driver::DriverConnectionConfig::new(driver);
        config.name = Some(format!("K8c 真库 {driver}"));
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
