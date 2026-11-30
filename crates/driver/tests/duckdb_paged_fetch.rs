//! B5d 回归：DuckDB 的 `execute_paged` 读到 n+1 行就停。
//!
//! DuckDB 与 SQLite 同构（进程内引擎、`Rows` 逐行迭代），所以 `scanned_hint`
//! 能报**实读行数** —— 与 MySQL 那刀（`None`）正好相反：
//! MySQL 的结果集在生产端就已经发满 socket，我们停不停解码都不改变服务端扫描量。
//!
//! 无需外部服务：in-memory DuckDB。

use rds_driver::fetch::{
    Applied, Consistency, Exhausted, FetchLimits, FetchMode, FetchOp, FetchPlan,
    FETCH_CAPABILITY_TABLE, Flow, LimitImpl, Page, PageSink, PageRows,
};
use rds_driver::native::duckdb::DuckDbDatabase;
use rds_driver::traits::Database;

struct RecordingSink {
    flow: Flow,
    rows: Vec<usize>,
    columns: Vec<Vec<String>>,
    first_cells: Vec<Option<String>>,
}

impl RecordingSink {
    fn new(flow: Flow) -> Self {
        Self {
            flow,
            rows: Vec::new(),
            columns: Vec::new(),
            first_cells: Vec::new(),
        }
    }
}

impl PageSink for RecordingSink {
    fn push(&mut self, page: Page) -> Flow {
        self.columns.push(page.columns.clone());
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

fn open_db() -> DuckDbDatabase {
    DuckDbDatabase::from_connection(duckdb::Connection::open_in_memory().expect("打开内存 DuckDB"))
}

async fn seed(db: &DuckDbDatabase, n: i64) {
    db.query(&format!(
        "CREATE OR REPLACE TABLE t AS SELECT range AS n FROM range(1, {})",
        n + 1
    ))
    .await
    .expect("建表");
}

fn plan(op: FetchOp) -> FetchPlan {
    FetchPlan {
        limits: FetchLimits::DEFAULT,
        mode: FetchMode::Auto,
        op,
    }
}

/// 600 行 + First：500 行、报未到底、实读 501 行。
#[tokio::test]
async fn first_page_stops_at_n_plus_one() {
    let db = open_db();
    seed(&db, 600).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged("SELECT n FROM t", &plan(FetchOp::First), &mut sink)
        .await
        .expect("分页取数");

    assert_eq!(sink.rows, vec![500], "首屏上限 500");
    assert_eq!(sink.columns[0], vec!["n".to_string()], "列名随页给出");
    assert_eq!(sink.first_cells[0].as_deref(), Some("1"));
    // 独立证据：与能力表里的声明对账（驱动里写死字面量或表改了没跟上都会红）。
    let declared = FETCH_CAPABILITY_TABLE
        .iter()
        .find(|e| e.driver_id == "duckdb")
        .expect("duckdb 必须在取数能力表里")
        .caps
        .limit;
    assert_eq!(applied.limit, declared, "Applied.limit 必须等于能力表的声明");
    assert!(applied.truncated);
    assert_eq!(applied.exhausted, Exhausted::No);
    assert_eq!(applied.scanned_hint, Some(501), "进程内引擎：实读行数");
    assert_eq!(
        applied.consistency,
        Consistency::Moving,
        "分页通道是无状态续取：必须如实报「跨页可能漂移」"
    );
}

/// 小结果自然到底。
#[tokio::test]
async fn small_result_is_exhausted() {
    let db = open_db();
    seed(&db, 5).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged("SELECT n FROM t", &plan(FetchOp::First), &mut sink)
        .await
        .expect("分页取数");

    assert_eq!(sink.rows, vec![5]);
    assert!(!applied.truncated);
    assert_eq!(applied.exhausted, Exhausted::Yes);
    assert_eq!(applied.scanned_hint, Some(5));
}

/// `Next{offset}`：跳过 offset 行后取下一页。
#[tokio::test]
async fn next_offset_skips_rows() {
    let db = open_db();
    seed(&db, 10).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged("SELECT n FROM t", &plan(FetchOp::Next { offset: 5 }), &mut sink)
        .await
        .expect("续取");

    assert_eq!(sink.rows, vec![5]);
    assert_eq!(sink.first_cells[0].as_deref(), Some("6"));
    assert_eq!(applied.exhausted, Exhausted::Yes);
    assert_eq!(applied.scanned_hint, Some(10), "跳过也要 next()");
}

/// offset 超出表长：0 行 + 已到底。
#[tokio::test]
async fn offset_beyond_table_is_exhausted() {
    let db = open_db();
    seed(&db, 10).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged(
            "SELECT n FROM t",
            &plan(FetchOp::Next { offset: 20 }),
            &mut sink,
        )
        .await
        .expect("续取");

    assert_eq!(sink.rows, vec![0]);
    assert_eq!(applied.exhausted, Exhausted::Yes);
    assert_eq!(applied.scanned_hint, Some(10));
}

/// `Flow::Stop` 不伪装截断。
#[tokio::test]
async fn flow_stop_is_not_truncation() {
    let db = open_db();
    seed(&db, 5).await;

    let mut sink = RecordingSink::new(Flow::Stop);
    let applied = db
        .execute_paged("SELECT n FROM t", &plan(FetchOp::First), &mut sink)
        .await
        .expect("分页取数");

    assert!(!applied.truncated);
    assert_eq!(applied.exhausted, Exhausted::Yes);
}

/// 非只读语句退回默认形状。
#[tokio::test]
async fn non_read_only_falls_back() {
    let db = open_db();

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged(
            "CREATE TABLE w (n INT)",
            &plan(FetchOp::First),
            &mut sink,
        )
        .await
        .expect("写语句分页");

    assert_eq!(applied.limit, LimitImpl::None);
    assert_eq!(applied.exhausted, Exhausted::Yes);
    // 表真的建出来了。
    let r = db.query("SELECT n FROM w").await.expect("查新表");
    assert!(r.batches.is_empty() || r.batches[0].num_rows() == 0);
}
