//! A3c 回归：MySQL 驱动的取消必须是服务端真中断（`KILL QUERY`）。
//!
//! A2 之前 MySQL 的"取消"只是 `select!` 放弃等待：语句在服务端继续跑到底。
//! 这一刀在**另一条连接**上发 `KILL QUERY <thread_id>`，让服务端真的停下来。
//!
//! 需要真机：`$env:RDS_TEST_MYSQL_URL='mysql://root@127.0.0.1:33306/mysql'`
//! 未设置则跳过（与 `pg_cancel_real.rs` 同款门控，不让无服务的机器红）。

use std::time::{Duration, Instant};

use rds_driver::native::mysql_native::MySqlNativeDatabase;
use rds_driver::traits::Database;
use tokio_util::sync::CancellationToken;

/// 慢到足以撑住取消窗口、又能被 `KILL QUERY` 打断的语句。
const SLOW_SQL: &str = "SELECT SLEEP(6)";

fn test_url() -> Option<String> {
    std::env::var("RDS_TEST_MYSQL_URL")
        .ok()
        .filter(|u| !u.trim().is_empty())
}

/// 数一数服务端上还有几条我们在跑的慢语句（排除观察语句自己）。
async fn still_running(db: &MySqlNativeDatabase) -> i64 {
    let sql = "SELECT COUNT(*) FROM information_schema.processlist \
               WHERE info LIKE '%SLEEP(6)%' AND id <> CONNECTION_ID()";
    let result = db.query(sql).await.expect("查 processlist");
    let batch = match &result.payload {
        shared::models::QueryPayload::Batches(b) => b.first().expect("processlist 有结果"),
        shared::models::QueryPayload::Rows(_) => panic!("走 Arrow 通道"),
    };
    use arrow::array::Int64Array;
    let col = batch
        .column(0)
        .as_any()
        .downcast_ref::<Int64Array>()
        .expect("COUNT(*) 是 Int64");
    col.value(0)
}

#[tokio::test]
async fn mysql_cancel_kills_the_statement_on_the_server() {
    let Some(url) = test_url() else {
        eprintln!("跳过：未设置 RDS_TEST_MYSQL_URL");
        return;
    };

    let db = MySqlNativeDatabase::new(&url)
        .await
        .expect("连接测试 MySQL");

    let token = CancellationToken::new();
    let trigger = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        trigger.cancel();
    });

    let started = Instant::now();
    let result = db.query_with_cancel(SLOW_SQL, token).await;
    let elapsed = started.elapsed();
    assert!(result.is_err(), "取消必须返回错误");
    assert!(
        elapsed < Duration::from_secs(3),
        "取消后必须在 3s 内返回，实际 {elapsed:?}"
    );

    // 关键证据：服务端那条 SLEEP 必须已经消失。只是客户端不等的话，
    // 它还会在 processlist 里躺满 6 秒。
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let left = still_running(&db).await;
        if left == 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "取消返回 3s 后服务端仍有 {left} 条 SLEEP(6) 在跑 —— 语句没被 KILL"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    // 杀完查询后，连接池与驱动必须仍可用
    let after = db.query("SELECT 1").await.expect("KILL 之后连接仍应可用");
    assert_eq!(after.total_rows(), 1);
}
