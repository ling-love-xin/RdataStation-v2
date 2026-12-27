//! A4 回归：`pool_status()` 必须报事实，不是报配置愿望。
//!
//! 旧实现两处都在说谎：
//! - PG 写死 `idle: 0 / active: 1`（空闲时也显示「正占着」）；
//! - MySQL 写死 `size = max_connections(10) / idle: 0 / active: 0`
//!   （池里根本没 10 条连接，活跃数更是恒 0）。
//!
//! 属性面板读的就是这个值，所以「编一个数」等于给用户看假状态。
//!
//! 两个用例都需要真机（与 A3 的真机用例同款门控）：
//!   `$env:RDS_TEST_PG_URL='postgres://postgres@127.0.0.1:55432/postgres'`
//!   `$env:RDS_TEST_MYSQL_URL='mysql://root@127.0.0.1:33306/mysql'`

use std::sync::Arc;
use std::time::Duration;

use rds_driver::native::mysql_native::MySqlNativeDatabase;
use rds_driver::native::postgres_native::PostgresNativeDatabase;
use rds_driver::traits::{Database, PoolStatus};
use tokio_util::sync::CancellationToken;

fn assert_counts_are_consistent(status: &PoolStatus, label: &str) {
    assert!(
        status.idle + status.active == status.size,
        "{label}：idle({}) + active({}) 必须等于 size({}) —— 连接要么在池里、要么在用",
        status.idle,
        status.active,
        status.size
    );
}

#[tokio::test]
async fn pg_pool_status_reflects_real_occupancy() {
    let Ok(url) = std::env::var("RDS_TEST_PG_URL") else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = PostgresNativeDatabase::new(&url)
        .await
        .expect("连接测试 PG");

    // 空闲：连接在手里且没人占用 → idle 1 / active 0
    db.query("SELECT 1").await.expect("warmup");
    let idle = db.pool_status().await.expect("PG 必须报状态");
    assert_eq!((idle.size, idle.idle, idle.active), (1, 1, 0), "空闲态");
    assert_counts_are_consistent(&idle, "pg 空闲");

    // 事务期间：A1 的事务独占拿走了这把锁 → active 1 / idle 0
    let tx = db.begin_transaction().await.expect("开事务");
    let busy = db.pool_status().await.expect("PG 必须报状态");
    assert_eq!(
        (busy.size, busy.idle, busy.active),
        (1, 0, 1),
        "事务独占期间必须显示为活跃，否则「连接被占」在 UI 上不可见"
    );
    assert_counts_are_consistent(&busy, "pg 事务中");
    drop(tx);

    // 事务结束后立刻恢复空闲（A1 的 take() 语义）
    let after = db.pool_status().await.expect("PG 必须报状态");
    assert_eq!((after.idle, after.active), (1, 0), "事务结束后必须回到空闲");
}

#[tokio::test]
async fn mysql_pool_status_comes_from_pool_metrics() {
    let Ok(url) = std::env::var("RDS_TEST_MYSQL_URL") else {
        eprintln!("跳过：未设置 RDS_TEST_MYSQL_URL");
        return;
    };
    let db = Arc::new(
        MySqlNativeDatabase::new(&url)
            .await
            .expect("连接测试 MySQL"),
    );

    // 空闲：至少一条真实连接回到池里，活跃 0（旧实现这里恒为 0/0，且 size 报 10）
    db.query("SELECT 1").await.expect("warmup");
    // 归还由 recycler 异步完成，等它落定再读，避免把「回收中的槽位」当成连接
    tokio::time::sleep(Duration::from_millis(200)).await;
    let idle = db.pool_status().await.expect("MySQL 必须报状态");
    assert!(idle.size >= 1, "至少一条真实连接：{idle:?}");
    assert_eq!(idle.active, 0, "空闲时不该有活跃连接：{idle:?}");
    assert!(idle.idle >= 1, "空闲连接应回到池里：{idle:?}");
    assert_counts_are_consistent(&idle, "mysql 空闲");
    // 空闲态所有连接都该在池里：size 与 idle 相等、active 为 0。
    // 注意 size 不必是 1：建连探测（`SELECT VERSION()`）的探测连接归还走异步
    // recycler，warmup 若抢在回收窗口内会再建一条，池里 1~2 条都属正常。
    // 真正要守住的是「size == idle + active」这条恒等式（见 helper）——
    // 误用 `metrics.connection_count` 时它会立刻破掉（实测出现 size=2/idle=1/active=0）。
    assert_eq!(idle.size, idle.idle, "空闲态不该出现游离连接：{idle:?}");
    assert!(
        idle.size <= idle.max_connections,
        "size({}) 不能超过 max_connections({})：{idle:?}",
        idle.size,
        idle.max_connections
    );
    // 连读两次必须自洽（旧实现两次都是「size 10 / active 0」的假数）
    let again = db.pool_status().await.expect("MySQL 必须报状态");
    assert_counts_are_consistent(&again, "mysql 空闲第二次");

    // 查询在跑：active 必须真的动起来
    let token = CancellationToken::new();
    let trigger = token.clone();
    tokio::spawn(async move {
        // 采样点是 600ms，取消必须晚于采样，否则读到的是「已取消并归还」的干净状态
        tokio::time::sleep(Duration::from_millis(1500)).await;
        trigger.cancel();
    });
    let db_for_query = Arc::clone(&db);
    let running = tokio::spawn(async move {
        db_for_query
            .query_with_cancel("SELECT SLEEP(6)", token)
            .await
    });
    tokio::time::sleep(Duration::from_millis(600)).await;

    let busy = db.pool_status().await.expect("MySQL 必须报状态");
    assert!(
        busy.active >= 1,
        "语句在跑时 active 必须 >= 1（旧实现恒 0）：{busy:?}"
    );
    assert_counts_are_consistent(&busy, "mysql 查询中");

    let _ = running.await.expect("取消用例本身不该 panic");
}
