//! A1b 回归：**事务必须独占连接**（DuckDB native）。
//!
//! 缺陷背景（`native/duckdb.rs:699-717` 旧写法）：`BEGIN TRANSACTION` 后立刻
//! `drop(conn)`，事务句柄只持 `Arc<Mutex<Connection>>`。事务是**连接级状态**，
//! 锁一放，别的查询拿同一连接执行就会落进未提交事务——读到未提交数据、
//! rollback 时被一起作废。
//!
//! 修法：独立 tokio 门闩（`tx_gate`）由事务句柄持有到 commit/rollback；
//! 句柄被丢弃则置 `tx_leaked`，下一次进连接先补 `ROLLBACK`（自愈）。
//! 门闩而非常规锁：`duckdb-rs` 同步、`conn` 是 `std::Mutex`，guard 不能跨 `await`。
//!
//! 无需外部服务：用 in-memory DuckDB，确定性可跑。

use std::time::Duration;

use duckdb::Connection;
use rds_driver::native::duckdb::DuckDbDatabase;
use rds_driver::traits::Database;

fn open_db() -> DuckDbDatabase {
    DuckDbDatabase::from_connection(Connection::open_in_memory().expect("打开内存 DuckDB"))
}

/// 事务未结束时，另一条查询必须被挡住（而不是落进事务里执行完）。
#[tokio::test]
async fn transaction_holds_connection_until_commit() {
    let db = open_db();
    let tx = db.begin_transaction().await.expect("begin_transaction");

    // 800ms 内拿不到连接 = 被事务独占。若这里反而成功，说明查询挤进了未提交事务。
    let blocked = tokio::time::timeout(Duration::from_millis(800), db.query("SELECT 1")).await;
    assert!(
        blocked.is_err(),
        "事务期另一条查询完成了 → 连接未被独占，查询会落进未提交事务"
    );

    drop(tx);
    // 丢弃后门闩释放，但连接还停在事务里：下一次进连接自愈 ROLLBACK 后必须可用。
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
    db.query("CREATE TABLE rds_a1b_probe (x INTEGER)")
        .await
        .expect("建表");

    {
        let mut tx = db.begin_transaction().await.expect("begin_transaction");
        tx.query("INSERT INTO rds_a1b_probe VALUES (1)")
            .await
            .expect("事务内写入");
        // 不 commit、不 rollback，直接丢弃
    }

    let count = tokio::time::timeout(
        Duration::from_secs(5),
        db.query("SELECT count(*) FROM rds_a1b_probe"),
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
    db.query("CREATE TABLE rds_a1b_commit (x INTEGER)")
        .await
        .expect("建表");

    let mut tx = db.begin_transaction().await.expect("begin_transaction");
    tx.query("INSERT INTO rds_a1b_commit VALUES (7)")
        .await
        .expect("事务内写入");
    tx.commit().await.expect("commit");

    // 句柄还活着（未 drop），连接必须已可用——这正是 A1 在 PG 上暴露的第二个缺陷。
    let count = tokio::time::timeout(
        Duration::from_secs(5),
        db.query("SELECT count(*) FROM rds_a1b_commit"),
    )
    .await
    .expect("commit 后连接必须立刻可用")
    .expect("查询失败");
    let rows = count.to_rows();
    let cell = rows.first().and_then(|r| r.first()).map(|v| v.to_string());
    assert_eq!(cell.as_deref(), Some("1"), "已提交的写入必须留下");
}
