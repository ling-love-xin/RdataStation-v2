//! A3b 回归：SQLite / DuckDB 的取消必须是**真中断**。
//!
//! A2 之前本地驱动的"取消"只是 `select!` 放弃等待：语句仍在 `spawn_blocking` 线程里
//! 继续扫，`Arc<Mutex<Connection>>` 也一直被占。A3 给两个嵌入式驱动接了中断句柄
//! （`sqlite3_interrupt` / `duckdb_interrupt`）。
//!
//! 怎么证明是"真中断"而不是"客户端不等了"：
//! 中断生效后阻塞线程会以错误结束并**释放连接锁**，所以取消返回后立刻再查一次，
//! 必须在很短的窗口内完成。若语句还在跑，那次查询会卡在 `Mutex` 上超时。
//!
//! 无需外部服务：in-memory 引擎，确定性可跑。

use std::time::{Duration, Instant};

use duckdb::Connection as DuckConnection;
use rds_driver::native::duckdb::DuckDbDatabase;
use rds_driver::native::sqlite::SqliteDatabase;
use rds_driver::traits::Database;
use rusqlite::Connection as SqliteConnection;
use tokio_util::sync::CancellationToken;

/// 刻意很慢的递归：够长到"取消一定发生在它跑完之前"。
const SQLITE_SLOW_SQL: &str = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 20000000) \
                               SELECT sum(x * x) FROM c";
/// DuckDB 递归 CTE 是向量化流水，2e9 行只要 ~270ms（探针实测），撑不住取消窗口；
/// 换成无法被基数优化折叠的交叉积聚合。
const DUCKDB_SLOW_SQL: &str =
    "SELECT sum(a.range + b.range) FROM range(50000) a, range(50000) b";

/// 复查窗口必须比慢语句的剩余时间短得多，否则"没中断但语句自己跑完了"也会通过。
const RECOVERY_WINDOW: Duration = Duration::from_millis(1500);

async fn assert_really_interrupted<F>(db: &F, slow_sql: &str, label: &str)
where
    F: Database,
{
    let token = CancellationToken::new();
    let trigger = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        trigger.cancel();
    });

    let started = Instant::now();
    let result = db.query_with_cancel(slow_sql, token).await;
    let elapsed = started.elapsed();
    assert!(
        result.is_err(),
        "{label}：取消必须返回错误（不能把慢语句的结果当正常结果）"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "{label}：取消后必须在 3s 内返回，实际 {:?}",
        elapsed
    );

    // 关键证据：锁必须已经释放。旧实现在这里会卡到慢语句自己跑完。
    let after = tokio::time::timeout(RECOVERY_WINDOW, db.query("SELECT 1")).await;
    assert!(
        after.is_ok(),
        "{label}：取消返回后 {RECOVERY_WINDOW:?} 内查询仍拿不到连接 —— 语句没被中断，只是客户端不等了"
    );
    after.unwrap().expect("中断后连接必须仍可用");
}

#[tokio::test]
async fn sqlite_cancel_interrupts_the_statement() {
    let db = SqliteDatabase::from_connection(
        SqliteConnection::open_in_memory().expect("打开内存 SQLite"),
    );
    assert_really_interrupted(&db, SQLITE_SLOW_SQL, "sqlite").await;
}

#[tokio::test]
async fn duckdb_cancel_interrupts_the_statement() {
    let db =
        DuckDbDatabase::from_connection(DuckConnection::open_in_memory().expect("打开内存 DuckDB"));
    assert_really_interrupted(&db, DUCKDB_SLOW_SQL, "duckdb").await;
}
