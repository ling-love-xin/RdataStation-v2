//! B5a 回归：SQLite 的 `execute_paged` 必须**真 push**（读到 n+1 行就停），
//! 且如实报 `Applied`。
//!
//! 改前：走 `Database::execute_paged` 的默认实现 —— 先 `query()` 全取 600 行，
//! 再只推一页。出口侧看不出差别，代价在内存与 VM 上（10 万行表首屏 500 仍全扫全存）。
//!
//! 本刀的关键判据是 `scanned_hint`：它记「实际 step 了多少行」。默认实现里这个值
//! 是全部行数（因为它只能全取），覆写后必须是 `n+1` 量级。
//!
//! 无需外部服务：in-memory SQLite，确定性可跑。

use rds_driver::fetch::{Applied, Consistency, Exhausted, FetchLimits, FetchMode, FetchOp, FetchPlan, FETCH_CAPABILITY_TABLE, Flow, LimitImpl, Page, PageSink, PageRows};
use rds_driver::native::sqlite::SqliteDatabase;
use rds_driver::traits::Database;
use rusqlite::Connection;

/// 记账用的 sink：记「推了几页 / 各推多少行 / 每页首行首列」，并按固定策略回复 `Flow`。
struct RecordingSink {
    stop_before_any: bool,
    flow: Flow,
    pages: Vec<(usize, Applied)>,
    columns: Vec<Vec<String>>,
    first_cells: Vec<Option<String>>,
}

impl RecordingSink {
    fn new(flow: Flow) -> Self {
        Self {
            stop_before_any: false,
            flow,
            pages: Vec::new(),
            columns: Vec::new(),
            first_cells: Vec::new(),
        }
    }

    fn stopping() -> Self {
        Self {
            stop_before_any: true,
            flow: Flow::Stop,
            pages: Vec::new(),
            columns: Vec::new(),
            first_cells: Vec::new(),
        }
    }
}

impl PageSink for RecordingSink {
    fn push(&mut self, page: Page) -> Flow {
        let rows = match &page.rows {
            PageRows::Arrow(batches) => {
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
                batches.iter().map(|b| b.num_rows()).sum()
            }
            PageRows::Values(rows) => {
                self.first_cells
                    .push(rows.first().and_then(|r| r.first()).map(|v| v.to_string()));
                rows.len()
            }
        };
        self.columns.push(page.columns.clone());
        self.pages.push((rows, page.applied));
        self.flow
    }

    fn should_stop(&self) -> bool {
        self.stop_before_any
    }
}

fn open_db() -> SqliteDatabase {
    SqliteDatabase::from_connection(Connection::open_in_memory().expect("打开内存 SQLite"))
}

async fn seed(db: &SqliteDatabase, n: i64) {
    db.query("CREATE TABLE t (n INTEGER)").await.expect("建表");
    db.query(&format!(
        "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < {n}) \
         INSERT INTO t SELECT x FROM c"
    ))
    .await
    .expect("灌数据");
}

fn plan(op: FetchOp) -> FetchPlan {
    FetchPlan {
        limits: FetchLimits::DEFAULT,
        mode: FetchMode::Auto,
        op,
    }
}

/// 600 行的表 + `First`（首屏 500）：只推 500 行、报「未到底」、实扫 501 行。
#[tokio::test]
async fn first_page_stops_after_n_plus_one_rows() {
    let db = open_db();
    seed(&db, 600).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged("SELECT n FROM t", &plan(FetchOp::First), &mut sink)
        .await
        .expect("分页取数");

    assert_eq!(sink.pages.len(), 1, "一次 execute_paged 只推一页");
    assert_eq!(sink.pages[0].0, 500, "首屏上限 500");
    assert_eq!(sink.columns[0], vec!["n".to_string()], "列名要随页给出（表头唯一来源）");
    // 独立证据：拿**能力表**里的声明，而不是驱动返回的同一个常量 —— 驱动若自己
    // 写死一个字面量、或表改了驱动没跟上，这里就红。
    let declared = FETCH_CAPABILITY_TABLE
        .iter()
        .find(|e| e.driver_id == "sqlite")
        .expect("sqlite 必须在取数能力表里")
        .caps
        .limit;
    assert_eq!(applied.limit, declared, "Applied.limit 必须等于能力表的声明");
    assert!(applied.truncated, "第 501 行读到了 → 被拦住");
    assert_eq!(applied.exhausted, Exhausted::No);
    // 默认实现这里会是 600（全取）；覆写后必须是 501 量级。
    assert_eq!(applied.scanned_hint, Some(501), "只 step 到第 501 行");
    assert_eq!(
        applied.consistency,
        Consistency::Moving,
        "分页通道是无状态续取：必须如实报「跨页可能漂移」"
    );
}

/// 行数小于上限：自然到底，不算截断。
#[tokio::test]
async fn small_result_is_reported_as_exhausted() {
    let db = open_db();
    seed(&db, 5).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged("SELECT n FROM t", &plan(FetchOp::First), &mut sink)
        .await
        .expect("分页取数");

    assert_eq!(sink.pages[0].0, 5);
    assert!(!applied.truncated, "5 行没有上限可撞");
    assert_eq!(applied.exhausted, Exhausted::Yes);
    assert_eq!(applied.scanned_hint, Some(5), "读到 NULL 结束也计 step 次数");
}

/// `Flow::Stop` 只是「不要下一页」，不得伪装成「被上限截断」。
#[tokio::test]
async fn flow_stop_does_not_fake_truncation() {
    let db = open_db();
    seed(&db, 5).await;

    let mut sink = RecordingSink::new(Flow::Stop);
    let applied = db
        .execute_paged("SELECT n FROM t", &plan(FetchOp::First), &mut sink)
        .await
        .expect("分页取数");

    // 数据本来就 5 行，消费方停止不改变事实。
    assert!(!applied.truncated);
    assert_eq!(applied.exhausted, Exhausted::Yes);
    assert_eq!(sink.pages.len(), 1, "本页已经推出去了");
}

/// 开始前就叫停：一行都不读，也不谎报「查了但 0 行」。
#[tokio::test]
async fn stop_before_any_work_reads_nothing() {
    let db = open_db();
    seed(&db, 600).await;

    let mut sink = RecordingSink::stopping();
    let applied = db
        .execute_paged("SELECT n FROM t", &plan(FetchOp::First), &mut sink)
        .await
        .expect("分页取数");

    assert!(sink.pages.is_empty(), "没开始就不该有页");
    assert_eq!(applied.exhausted, Exhausted::Unknown);
    assert_eq!(applied.scanned_hint, None, "没读就不能报扫描量");
    assert_eq!(
        applied.limit,
        LimitImpl::None,
        "一页都没取，就没有「在哪一层停」这件事"
    );
}

/// `Next{offset}`：跳过 offset 行后继续取，首行是第 offset+1 行。
///
/// SQLite 没有游标，跳过的行仍要 `step` —— 所以 `scanned_hint` 是 `offset + 取到行数`，
/// 不是「续取省了多少」。这条断言把「省读取不省扫描」写死，避免以后有人拿它当
/// 「续取不花钱」的证据。
#[tokio::test]
async fn next_offset_skips_rows_and_reports_real_scan() {
    let db = open_db();
    seed(&db, 10).await;

    let mut sink = RecordingSink::new(Flow::Continue);
    let applied = db
        .execute_paged(
            "SELECT n FROM t",
            &plan(FetchOp::Next { offset: 5 }),
            &mut sink,
        )
        .await
        .expect("续取");

    assert_eq!(sink.pages[0].0, 5, "10 行表从第 6 行取 → 5 行到底");
    assert_eq!(sink.first_cells[0].as_deref(), Some("6"), "首行是第 6 行");
    assert_eq!(applied.exhausted, Exhausted::Yes);
    assert_eq!(
        applied.scanned_hint,
        Some(10),
        "跳过的 5 行也要 step（无游标）"
    );
}
