//! B5c 回归：MySQL 的 `execute_paged` 逐行读到 n+1 行就停**解码**。
//!
//! 这一靶钉两件事：
//! 1. **行为**：首屏只保留 500 行、`truncated` 由「第 501 行读到了」判定；
//! 2. **诚实**：`scanned_hint` 必须是 `None` —— mysql_async 的 `QueryResult`
//!    在连接归还池时会把剩余结果读完丢弃（`conn/mod.rs:1328` 的 `drop_result`），
//!    所以「服务端扫了多少」我们**拿不到**。报 `Some(501)` 会让人以为服务端
//!    只算了 501 行，那是假数字。
//!
//! 需要真机：`RDS_TEST_MYSQL_URL`（本机 33306）。未设置时整靶跳过。

use rds_driver::fetch::{
    Applied, Exhausted, FetchLimits, FetchMode, FetchOp, FetchPlan, Flow, LimitImpl, Page,
    PageSink, PageRows,
};
use rds_driver::native::mysql_native::MySqlNativeDatabase;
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
    std::env::var("RDS_TEST_MYSQL_URL").ok()
}

async fn open() -> MySqlNativeDatabase {
    MySqlNativeDatabase::new(&url().expect("应已门控"))
        .await
        .expect("连接 MySQL")
}

fn plan(op: FetchOp) -> FetchPlan {
    FetchPlan {
        limits: FetchLimits::DEFAULT,
        mode: FetchMode::Auto,
        op,
    }
}

async fn seed(db: &MySqlNativeDatabase, table: &str, n: i64) {
    let _ = db.query(&format!("DROP TABLE IF EXISTS {table}")).await;
    db.query(&format!("CREATE TABLE {table} (n BIGINT)"))
        .await
        .expect("建表");
    let values: Vec<String> = (1..=n).map(|i| format!("({i})")).collect();
    db.query(&format!(
        "INSERT INTO {table} (n) VALUES {}",
        values.join(",")
    ))
    .await
    .expect("灌数据");
}

/// 600 行 + `First`：500 行、报未到底、`scanned_hint` 不编。
#[tokio::test]
async fn first_page_keeps_500_and_does_not_fake_scan() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_MYSQL_URL");
        return;
    };
    let db = open().await;
    seed(&db, "b5c_six_hundred", 600).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged(
            "SELECT n FROM b5c_six_hundred",
            &plan(FetchOp::First),
            &mut sink,
        )
        .await
        .expect("分页取数");

    assert_eq!(sink.rows, vec![500], "首屏上限 500");
    assert_eq!(sink.first_cells[0].as_deref(), Some("1"));
    assert_eq!(applied.limit, LimitImpl::ClientSideStop);
    assert!(applied.truncated, "第 501 行读到了 → 被拦住");
    assert_eq!(applied.exhausted, Exhausted::No);
    assert_eq!(
        applied.scanned_hint, None,
        "MySQL 侧服务端会发完剩余行（drop_result 会 drain），拿不到扫描量就不能编"
    );
}

/// 小结果：自然到底。
#[tokio::test]
async fn small_result_is_exhausted() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_MYSQL_URL");
        return;
    };
    let db = open().await;
    seed(&db, "b5c_five", 5).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged("SELECT n FROM b5c_five", &plan(FetchOp::First), &mut sink)
        .await
        .expect("分页取数");

    assert_eq!(sink.rows, vec![5]);
    assert!(!applied.truncated);
    assert_eq!(applied.exhausted, Exhausted::Yes);
}

/// `Next{offset}`：跳过 offset 行后取下一页，首行是第 offset+1 行。
#[tokio::test]
async fn next_offset_skips_rows() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_MYSQL_URL");
        return;
    };
    let db = open().await;
    seed(&db, "b5c_ten", 10).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged(
            "SELECT n FROM b5c_ten",
            &plan(FetchOp::Next { offset: 5 }),
            &mut sink,
        )
        .await
        .expect("续取");

    assert_eq!(sink.rows, vec![5], "10 行表从第 6 行取 → 5 行到底");
    assert_eq!(sink.first_cells[0].as_deref(), Some("6"));
    assert_eq!(applied.exhausted, Exhausted::Yes);
}

/// offset 超出表长：0 行 + 「已到底」。
#[tokio::test]
async fn offset_beyond_table_is_exhausted() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_MYSQL_URL");
        return;
    };
    let db = open().await;
    seed(&db, "b5c_short", 10).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged(
            "SELECT n FROM b5c_short",
            &plan(FetchOp::Next { offset: 20 }),
            &mut sink,
        )
        .await
        .expect("续取");

    assert_eq!(sink.rows, vec![0]);
    assert_eq!(applied.exhausted, Exhausted::Yes);
}

/// `Flow::Stop` 不伪装截断。
#[tokio::test]
async fn flow_stop_is_not_truncation() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_MYSQL_URL");
        return;
    };
    let db = open().await;
    seed(&db, "b5c_stop", 5).await;

    let mut sink = RecordingSink::new(Flow::Stop);
    let applied = db
        .execute_paged("SELECT n FROM b5c_stop", &plan(FetchOp::First), &mut sink)
        .await
        .expect("分页取数");

    assert!(!applied.truncated);
    assert_eq!(applied.exhausted, Exhausted::Yes);
}

/// 非只读语句退回「全取一页」，不报客户端上限以外的假事实。
#[tokio::test]
async fn non_read_only_falls_back() {
    let Some(_) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_MYSQL_URL");
        return;
    };
    let db = open().await;
    let _ = db.query("DROP TABLE IF EXISTS b5c_write").await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged(
            "CREATE TABLE b5c_write (n INT)",
            &plan(FetchOp::First),
            &mut sink,
        )
        .await
        .expect("写语句分页");

    assert_eq!(applied.limit, LimitImpl::None, "写语句不走逐行通道");
    assert_eq!(applied.exhausted, Exhausted::Yes);

    let r = db
        .query("SELECT COUNT(*) AS c FROM b5c_write")
        .await
        .expect("查新表");
    assert_eq!(r.columns, vec!["c".to_string()]);
    let _ = db.query("DROP TABLE IF EXISTS b5c_write").await;
}
