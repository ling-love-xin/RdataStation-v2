//! A1c 回归：**事务必须独占连接**（SQLite native）。
//!
//! 缺陷背景（`native/sqlite.rs:673-691` 旧写法）：`BEGIN TRANSACTION` 后立刻
//! `drop(conn)`，事务句柄只持 `Arc<Mutex<Connection>>`。事务是**连接级状态**，
//! 锁一放，别的查询拿同一连接执行就会落进未提交事务。
//!
//! 修法：独立 tokio 门闩（`tx_gate`）由事务句柄持有到 commit/rollback；
//! 句柄被丢弃则置 `tx_leaked`，下一次进连接先补 `ROLLBACK`（自愈）。
//! 门闩而非常规锁：`rusqlite` 同步、`conn` 是 `std::Mutex`，guard 不能跨 `await`。
//!
//! 无需外部服务：in-memory SQLite，确定性可跑。

use std::time::Duration;

use rds_driver::native::sqlite::SqliteDatabase;
use rds_driver::traits::Database;
use rusqlite::Connection;

fn open_db() -> SqliteDatabase {
    SqliteDatabase::from_connection(Connection::open_in_memory().expect("打开内存 SQLite"))
}

/// 事务未结束时，另一条查询必须被挡住（而不是落进事务里执行完）。
#[tokio::test]
async fn transaction_holds_connection_until_commit() {
    let db = open_db();
    let tx = db.begin_transaction().await.expect("begin_transaction");

    let blocked = tokio::time::timeout(Duration::from_millis(800), db.query("SELECT 1")).await;
    assert!(
        blocked.is_err(),
        "事务期另一条查询完成了 → 连接未被独占，查询会落进未提交事务"
    );

    drop(tx);
    let ok = tokio::time::timeout(Duration::from_secs(5), db.query("SELECT 1"))
        .await
        .expect("事务丢弃后查询应在 5s 内完成")
        .expect("事务丢弃后查询应成功");
    assert_eq!(ok.columns.len(), 1);
}

/// 事务句柄没 commit/rollback 就被丢弃时，下一次取连接必须先补 ROLLBACK（自愈）。
#[tokio::test]
async fn dropped_transaction_is_healed_on_next_use() {
    let db = open_db();
    db.query("CREATE TABLE rds_a1c_probe (x INTEGER)")
        .await
        .expect("建表");

    {
        let mut tx = db.begin_transaction().await.expect("begin_transaction");
        tx.query("INSERT INTO rds_a1c_probe VALUES (1)")
            .await
            .expect("事务内写入");
        // 不 commit、不 rollback，直接丢弃
    }

    let count = tokio::time::timeout(
        Duration::from_secs(5),
        db.query("SELECT count(*) FROM rds_a1c_probe"),
    )
    .await
    .expect("丢弃事务后下一次查询应成功（自愈 ROLLBACK）")
    .expect("查询失败");
    let rows = count.to_rows();
    let cell = rows.first().and_then(|r| r.first()).map(|v| v.to_string());
    assert_eq!(cell.as_deref(), Some("0"), "未提交的写入必须被回滚掉");
}

/// commit 之后门闩必须立刻归还：不能"事务结束了但仍占着连接"。
#[tokio::test]
async fn commit_releases_gate() {
    let db = open_db();
    db.query("CREATE TABLE rds_a1c_commit (x INTEGER)")
        .await
        .expect("建表");

    let mut tx = db.begin_transaction().await.expect("begin_transaction");
    tx.query("INSERT INTO rds_a1c_commit VALUES (7)")
        .await
        .expect("事务内写入");
    tx.commit().await.expect("commit");

    let count = tokio::time::timeout(
        Duration::from_secs(5),
        db.query("SELECT count(*) FROM rds_a1c_commit"),
    )
    .await
    .expect("commit 后连接必须立刻可用")
    .expect("查询失败");
    let rows = count.to_rows();
    let cell = rows.first().and_then(|r| r.first()).map(|v| v.to_string());
    assert_eq!(cell.as_deref(), Some("1"), "已提交的写入必须留下");
}

/// 事务结束后再用句柄执行语句必须报错，不能静默跑到自动提交态。
#[tokio::test]
async fn query_after_commit_is_rejected() {
    let db = open_db();
    let mut tx = db.begin_transaction().await.expect("begin_transaction");
    tx.commit().await.expect("commit");
    let err = tx.query("SELECT 1").await;
    assert!(err.is_err(), "已关闭的事务句柄不应再执行语句");
}
