//! B5b 回归：PG 的 `execute_paged` 必须走**服务端**上限（`bind` + `query_portal`），
//! 而不是把全部行发回来再丢。
//!
//! 判据同 B5a 的 SQLite 靶：`scanned_hint` 是「实际取回的行数」。
//! 600 行的表、首屏 500，改前（默认实现）这个值是 600；改后必须是 501。
//!
//! 为什么这次能真省服务端扫描：`query_portal(max_rows)` 在协议层让服务端在
//! `max_rows` 处挂起（`PortalSuspended`）—— 与「客户端 drop 流」不同，
//! 后者服务端早已把余下的行发完。
//!
//! 需要真机：`RDS_TEST_PG_URL`（本机 55432）。未设置时整靶跳过。

use rds_driver::fetch::{
    Applied, Exhausted, FetchLimits, FetchMode, FetchOp, FetchPlan, Flow, LimitImpl, Page,
    PageSink, PageRows,
};
use rds_driver::native::postgres_native::PostgresNativeDatabase;
use rds_driver::traits::Database;

struct RecordingSink {
    flow: Flow,
    rows: Vec<usize>,
    first_cells: Vec<Option<String>>,
}

impl RecordingSink {
    fn new(flow: Flow) -> Self {
        Self {
            flow,
            rows: Vec::new(),
            first_cells: Vec::new(),
        }
    }
}

impl PageSink for RecordingSink {
    fn push(&mut self, page: Page) -> Flow {
        match &page.rows {
            PageRows::Arrow(batches) => {
                self.rows.extend(batches.iter().map(|b| b.num_rows()));
                self.first_cells.push(
                    batches
                        .first()
                        .filter(|b| b.num_rows() > 0)
                        .and_then(|b| {
                            b.column(0)
                                .as_any()
                                .downcast_ref::<arrow::array::Int64Array>()
                                .map(|a| a.value(0).to_string())
                        }),
                );
            }
            PageRows::Values(rows) => {
                self.rows.push(rows.len());
                self.first_cells
                    .push(rows.first().and_then(|r| r.first()).map(|v| v.to_string()));
            }
        }
        self.flow
    }

    fn should_stop(&self) -> bool {
        false
    }
}

fn url() -> Option<String> {
    std::env::var("RDS_TEST_PG_URL").ok()
}

async fn open() -> PostgresNativeDatabase {
    PostgresNativeDatabase::new(&url().expect("应已门控"))
        .await
        .expect("连接 PG")
}

fn plan(op: FetchOp) -> FetchPlan {
    FetchPlan {
        limits: FetchLimits::DEFAULT,
        mode: FetchMode::Auto,
        op,
    }
}

/// 建一张 `n` 行的表（每行一个 int64）。
async fn seed(db: &PostgresNativeDatabase, table: &str, n: i64) {
    db.query(&format!("DROP TABLE IF EXISTS {table}"))
        .await
        .expect("drop");
    db.query(&format!(
        "CREATE TABLE {table} AS SELECT g::bigint AS n FROM generate_series(1, {n}) g"
    ))
    .await
    .expect("建表");
}

/// 600 行 + `First`（首屏 500）：推 500、报「未到底」、实取 501 行。
#[tokio::test]
async fn first_page_stops_at_n_plus_one() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = open().await;
    seed(&db, "b5b_six_hundred", 600).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged(
            "SELECT n FROM b5b_six_hundred",
            &plan(FetchOp::First),
            &mut sink,
        )
        .await
        .expect("分页取数");

    assert_eq!(sink.rows, vec![500], "首屏上限 500");
    assert_eq!(sink.first_cells[0].as_deref(), Some("1"));
    assert_eq!(applied.limit, LimitImpl::ServerSide, "PG 走服务端 portal");
    assert!(applied.truncated, "第 501 行取到了 → 被拦住");
    assert_eq!(applied.exhausted, Exhausted::No);
    assert_eq!(
        applied.scanned_hint,
        Some(501),
        "默认实现这里是 600（全取）；改后必须只取 501"
    );
}

/// 行数小于上限：自然到底。
#[tokio::test]
async fn small_result_is_exhausted() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = open().await;
    seed(&db, "b5b_five", 5).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged("SELECT n FROM b5b_five", &plan(FetchOp::First), &mut sink)
        .await
        .expect("分页取数");

    assert_eq!(sink.rows, vec![5]);
    assert!(!applied.truncated);
    assert_eq!(applied.exhausted, Exhausted::Yes);
    assert_eq!(applied.scanned_hint, Some(5));
}

/// `Next{offset}`：先消耗 offset 行，再取下一页；首行是第 offset+1 行。
///
/// 无持久游标，所以跳过的行仍被扫描 —— `scanned_hint = offset + 取到`。
#[tokio::test]
async fn next_offset_consumes_and_reports_real_scan() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = open().await;
    seed(&db, "b5b_ten", 10).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged(
            "SELECT n FROM b5b_ten",
            &plan(FetchOp::Next { offset: 5 }),
            &mut sink,
        )
        .await
        .expect("续取");

    assert_eq!(sink.rows, vec![5], "10 行表从第 6 行取 → 5 行到底");
    assert_eq!(sink.first_cells[0].as_deref(), Some("6"));
    assert_eq!(applied.exhausted, Exhausted::Yes);
    assert_eq!(applied.scanned_hint, Some(10));
}

/// offset 超出表长：0 行，但必须报「已到底」而不是「还有更多」。
#[tokio::test]
async fn offset_beyond_table_is_exhausted_not_more() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = open().await;
    seed(&db, "b5b_short", 10).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged(
            "SELECT n FROM b5b_short",
            &plan(FetchOp::Next { offset: 20 }),
            &mut sink,
        )
        .await
        .expect("续取");

    assert_eq!(sink.rows, vec![0]);
    assert_eq!(applied.exhausted, Exhausted::Yes);
    assert_eq!(applied.scanned_hint, Some(10), "实际只有 10 行可扫");
}

/// 大表（2000 行）首屏：实取仍是 501，不随表变大。
#[tokio::test]
async fn large_table_first_page_cost_is_constant() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = open().await;
    seed(&db, "b5b_two_thousand", 2000).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged(
            "SELECT n FROM b5b_two_thousand",
            &plan(FetchOp::First),
            &mut sink,
        )
        .await
        .expect("分页取数");

    assert_eq!(sink.rows, vec![500]);
    assert_eq!(applied.scanned_hint, Some(501), "首屏代价与表大小无关");
}

/// `Flow::Stop` 不伪装成「被上限截断」。
#[tokio::test]
async fn flow_stop_is_not_truncation() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = open().await;
    seed(&db, "b5b_stop", 5).await;

    let mut sink = RecordingSink::new(Flow::Stop);
    let applied = db
        .execute_paged("SELECT n FROM b5b_stop", &plan(FetchOp::First), &mut sink)
        .await
        .expect("分页取数");

    assert!(!applied.truncated, "5 行没有上限可撞");
    assert_eq!(applied.exhausted, Exhausted::Yes);
}

/// 写语句走 `execute_paged`：退回「全取一页」，不报服务端上限（也不该丢影响行数）。
#[tokio::test]
async fn non_read_only_falls_back_and_reports_none_limit() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = open().await;
    let _ = db.query("DROP TABLE IF EXISTS b5b_write").await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged(
            "CREATE TABLE b5b_write (n int)",
            &plan(FetchOp::First),
            &mut sink,
        )
        .await
        .expect("写语句分页");

    assert_eq!(applied.limit, LimitImpl::None, "写语句不借 portal");
    assert_eq!(applied.exhausted, Exhausted::Yes);

    // 表真的建出来了：退回路径没有把 DDL 变成空转。
    let r = db
        .query("SELECT count(*)::int AS c FROM b5b_write")
        .await
        .expect("查新表");
    assert_eq!(r.columns, vec!["c".to_string()]);
    let _ = db.query("DROP TABLE IF EXISTS b5b_write").await;
}

/// 真机探针：`DECLARE ... WITH HOLD` 能否**跨事务**继续 `FETCH`。
///
/// 这是 `session_cursor` 能力位的前提。走 `query_portal` 需要持有 `Transaction`
/// （`deadpool_postgres::Transaction<'a>` 借用连接 guard，不能跨请求存活），而
/// `WITH HOLD` 游标在**声明它的那个事务提交之后仍然存在**——只要还是同一个 PG 会话。
/// 所以这一刀不必重构连接持有方式，只要「同一物理连接」这一条成立。
///
/// 本用例同时验证第二件事：`db.query` 连续三次调用是不是落在同一条连接上。
/// 若 PG 池每次给不同物理连接，这里的 `FETCH` 会报 cursor does not exist。
///
/// **实测结论（2026-12-01，PG 18.6 @ 192.168.3.138）**：`DECLARE ... CURSOR WITH HOLD FOR`
/// 语法通过（第一次写成 `DECLARE c WITH HOLD CURSOR FOR` 报语法错，正解是
/// `CURSOR [WITH HOLD] FOR`），但 `FETCH FORWARD 500` 经 `Database::query` 回来
/// `total_rows = 0` —— 因为 `is_read_only_sql` 不认 `FETCH`，走了 `execute_writing`。
/// 所以在驱动补上「游标命令走查询通道」之前，这个探针必然红，先标 `#[ignore]` 留档。
#[ignore = "前置未就绪：FETCH/DECLARE/CLOSE 尚未被判定为查询语句（见 fetch-contract §16）"]
#[tokio::test]
async fn hold_cursor_survives_across_transactions() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = open().await;
    let _ = db.query("CLOSE probe_hold_cur").await;

    db.query(
        "DECLARE probe_hold_cur CURSOR WITH HOLD FOR \
         SELECT g::bigint AS n FROM generate_series(1, 1200) g",
    )
    .await
    .expect("DECLARE ... WITH HOLD 应当成功");

    let first = db
        .query("FETCH FORWARD 500 FROM probe_hold_cur")
        .await
        .expect("WITH HOLD 游标在 commit 之后仍可 FETCH（跨事务）");
    assert_eq!(first.total_rows, 500, "第 1 页 500 行");

    let second = db
        .query("FETCH FORWARD 500 FROM probe_hold_cur")
        .await
        .expect("第 2 页");
    assert_eq!(second.total_rows, 500, "游标位置在两次调用之间保持");

    let third = db
        .query("FETCH FORWARD 500 FROM probe_hold_cur")
        .await
        .expect("第 3 页");
    assert_eq!(third.total_rows, 200, "剩下 200 行，取完为止");

    db.query("CLOSE probe_hold_cur")
        .await
        .expect("CLOSE 应当成功");
}
