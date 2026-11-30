//! A1 回归：**事务必须独占连接**（PostgreSQL native）。
//!
//! 缺陷背景（`native/postgres_native.rs:744-760` 旧写法）：`BEGIN` 后立刻 `drop(client)`，
//! 事务句柄只持 `Arc<Mutex<Client>>`。`BEGIN` 是**会话级状态**，锁一放，另一个查询拿同一
//! client 执行就会落进这个未提交事务——读到未提交数据、rollback 时被一起作废。
//!
//! 修法：句柄持 `OwnedMutexGuard` 到 commit/rollback；drop 时留"待回滚"标记，下一次取连接自愈。
//!
//! 需要真机 PG：设置 `RDS_TEST_PG_URL`（如 `postgres://postgres:postgres@127.0.0.1:5432/postgres`）。
//! 未设置时用例自行跳过（不制造假红），设置后必须通过。

use std::time::Duration;

use rds_driver::native::postgres_native::PostgresNativeDatabase;
use rds_driver::traits::Database;

async fn connect() -> Option<PostgresNativeDatabase> {
    let url = std::env::var("RDS_TEST_PG_URL").ok()?;
    match PostgresNativeDatabase::new(&url).await {
        Ok(db) => Some(db),
        Err(e) => {
            eprintln!("跳过：RDS_TEST_PG_URL 连接失败：{e}");
            None
        }
    }
}

/// 事务未结束时，另一条查询必须被挡住（而不是落进事务里执行完）。
#[tokio::test]
async fn transaction_holds_connection_until_commit() {
    let Some(db) = connect().await else {
        return;
    };

    let mut tx = db.begin_transaction().await.expect("begin_transaction");

    // 800ms 内拿不到连接 = 被事务独占。若这里反而成功，说明查询挤进了未提交事务。
    let blocked = tokio::time::timeout(Duration::from_millis(800), db.query("SELECT 1")).await;
    assert!(
        blocked.is_err(),
        "事务期另一条查询完成了 → 连接未被独占，查询会落进未提交事务"
    );

    tx.rollback().await.expect("rollback");

    // 回滚后立刻可用
    let ok = tokio::time::timeout(Duration::from_secs(5), db.query("SELECT 1"))
        .await
        .expect("回滚后查询应在 5s 内完成")
        .expect("回滚后查询应成功");
    assert_eq!(ok.columns.len(), 1);
}

/// 事务句柄没 commit/rollback 就被丢弃时，下一次取连接必须先补 ROLLBACK（自愈）。
///
/// 否则会话仍停在事务里，下一条查询会看到未提交的写入、或直接撞上 "in failed transaction"。
#[tokio::test]
async fn dropped_transaction_is_healed_on_next_use() {
    let Some(db) = connect().await else {
        return;
    };

    db.query("CREATE TEMP TABLE rds_a1_probe (x int)")
        .await
        .expect("建临时表");

    {
        let mut tx = db.begin_transaction().await.expect("begin_transaction");
        tx.query("INSERT INTO rds_a1_probe VALUES (1)")
            .await
            .expect("事务内写入");
        // 不 commit、不 rollback，直接丢弃
    }

    let count = db
        .query("SELECT count(*) FROM rds_a1_probe")
        .await
        .expect("丢弃事务后下一次查询应成功（自愈 ROLLBACK）");
    let rows = count.to_rows();
    // `to_rows()` 给的是 `Value`，这里要的是它的显示口径（`0`）
    let cell = rows
        .first()
        .and_then(|r| r.first())
        .map(|v| v.to_string());
    assert_eq!(
        cell.as_deref(),
        Some("0"),
        "未提交的写入必须被回滚掉"
    );
}
