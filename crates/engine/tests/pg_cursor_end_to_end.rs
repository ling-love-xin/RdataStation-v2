//! engine 侧真机端到端：PG 600 行经 `fetch_exec::fetch()` 之后，
//! 事实必须是 `Stable`/`ServerSide`，而不是「跨页一律 Moving」。
//!
//! 这一条是两头夹击中间那段：驱动套件证明 `CursorSession` 本身对，engine 假会话
//! 证明循环对；这里证明**接线在真机上真的走通了会话**（`fetch()` → `cursor_session()`
//! → `DECLARE/FETCH/CLOSE`）。
//!
//! 需要真机：`RDS_TEST_PG_URL`。未设置时跳过。

use std::sync::Arc;

use rds_engine::services::fetch_exec::fetch;
use rds_driver::native::postgres_native::PostgresNativeDatabase;
use rds_driver::traits::Database;
use tokio_util::sync::CancellationToken;

fn url() -> Option<String> {
    std::env::var("RDS_TEST_PG_URL").ok()
}

#[tokio::test]
async fn pg_fetch_goes_through_the_cursor_session() {
    let Some(url) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };

    let raw = PostgresNativeDatabase::new(&url).await.expect("连接 PG");
    let _ = raw.query("DROP TABLE IF EXISTS e2e_cursor").await;
    raw.query(
        "CREATE TABLE e2e_cursor AS \
         SELECT g::bigint AS n FROM generate_series(1, 600) g",
    )
    .await
    .expect("建表");

    let db: Arc<dyn Database + Send + Sync> = Arc::new(raw);
    let outcome = fetch(
        &db,
        "SELECT n FROM e2e_cursor ORDER BY n",
        // 不设上限：一直取到驱动报到底（600 行 = 两页：500 + 100）。
        None,
        CancellationToken::new(),
    )
    .await
    .expect("fetch 走通");

    assert_eq!(outcome.result.total_rows(), 600, "600 行一行不少");
    assert_eq!(outcome.pages, 2, "500 + 100 正好两页");
    assert_eq!(
        outcome.applied.consistency,
        rds_driver::fetch::Consistency::Stable,
        "走的是会话（同一快照）：跨页也必须是 Stable——这条断言是「接线真生效」的判据"
    );
    assert_eq!(
        outcome.applied.limit,
        rds_driver::fetch::LimitImpl::ServerSide,
        "位置在服务端"
    );
    assert!(!outcome.applied.truncated, "取完了");

    let _ = db.query("DROP TABLE IF EXISTS e2e_cursor").await;
}

/// 对照：同一张表但走 `execute_paged`（无会话驱动）时，跨页必须 `Moving`。
/// 这里用 SQLite 内存库造同样的形状，证明两条路的分歧是**能力决定的**，不是巧合。
#[tokio::test]
async fn sqlite_fetch_stays_moving_without_a_cursor() {
    use rds_driver::native::sqlite::SqliteDatabase;

    let conn = rusqlite::Connection::open_in_memory().expect("内存库");
    let raw = SqliteDatabase::from_connection(conn);
    raw.query("CREATE TABLE t (n INTEGER)").await.expect("建表");
    for i in 1..=600 {
        raw.query(&format!("INSERT INTO t VALUES ({i})")).await.expect("插行");
    }

    let db: Arc<dyn Database + Send + Sync> = Arc::new(raw);
    let outcome = fetch(&db, "SELECT n FROM t", None, CancellationToken::new())
        .await
        .expect("fetch");

    assert_eq!(outcome.result.total_rows(), 600);
    assert_eq!(outcome.pages, 2, "500 + 100");
    assert_eq!(
        outcome.applied.consistency,
        rds_driver::fetch::Consistency::Moving,
        "没有会话的驱动，跨页是重跑：必须是 Moving"
    );
}
