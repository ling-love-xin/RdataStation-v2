//! 取数通道的消费侧（B3）：把 `Database::execute_paged` 接进产品路径。
//!
//! ## 为什么要有这一层
//!
//! 驱动侧 `execute_paged` 一次只交付**一页**；「取多少页、什么时候停、总量上限」
//! 是消费方的意图，不该塞进驱动。本模块把意图变成循环，并把 `Applied`
//! （实际在哪一层停、是否到底、扫了多少）如实带回给调用方。
//!
//! 档位（2026-12-01 口径）：首屏 **500**、每次续取 **500**；`cap = None` 表示
//! 「直接取全部」（用户在设置里选了取全部），一直翻页到驱动报到底。
//!
//! ## 与旧路径的区别（这是本模块存在的唯一理由）
//!
//! 旧路径 `db.query()` + `result.truncate(cap)`：**全量物化后再丢**——一张
//! 100 万行的表跑 `SELECT *` 会把 100 万行全部进内存，然后截到 1 万。
//! 本路径取到 `cap` 就停：内存峰值 = `cap` 行，且首屏之后每一页都能被取消。
//!
//! ## 边界（写清楚，避免误读）
//!
//! - 只用于**非事务、只读**语句。事务对象没有分页通道；写语句的价值是影响行数，
//!   走 `execute_writing` 那条路。
//! - `Next{offset}` 在四个内核驱动都是**无状态续取**（`server_cursor = false`）：
//!   跳过的行仍会被扫描。本层省的是**物化内存与首屏延迟**，不是服务端扫描量。
//! - 取消粒度是**一页**：在途的一页不可中断（四个客户端库都没有中途取消口），
//!   页与页之间检查 `CancellationToken`。

use std::num::NonZeroU32;

use tokio_util::sync::CancellationToken;

use crate::driver::fetch::{
    Applied, Consistency, CursorSession, Exhausted, FetchLimits, FetchMode, FetchOp, FetchPlan,
    Flow, LimitImpl, Page, PageRows, PageSink,
};
use crate::driver::traits::DynDatabase;
use shared::error::{CoreError, DatabaseError};
use shared::models::{ArrowBatch, QueryPayload, QueryResult, Value};

/// 首屏档位（出厂 500：先让人看见前 500 行）。
pub const FIRST_PAGE: u32 = 500;
/// 单次续取档位（与首屏同档：滚动一次取 500，对齐 `FetchLimits::DEFAULT.page`）。
pub const PAGE: u32 = 500;

/// 一次取数的产出：结果 + 实际生效的事实 + 用了几页。
#[derive(Debug)]
pub struct FetchOutcome {
    pub result: QueryResult,
    pub applied: Applied,
    pub pages: u32,
}

/// 一页的落袋。每轮 `execute_paged` 一个新 buffer：驱动一次只推一页，
/// 复用会让「这一页推了几行」和累计量混在一起。
struct PageBuffer {
    cancel: CancellationToken,
    columns: Vec<String>,
    batches: Vec<ArrowBatch>,
    rows: Vec<Vec<Value>>,
    n: u64,
}

impl PageBuffer {
    fn new(cancel: CancellationToken) -> Self {
        Self {
            cancel,
            columns: Vec::new(),
            batches: Vec::new(),
            rows: Vec::new(),
            n: 0,
        }
    }
}

impl PageSink for PageBuffer {
    fn push(&mut self, page: Page) -> Flow {
        if self.columns.is_empty() {
            self.columns = page.columns;
        }
        match page.rows {
            PageRows::Arrow(batches) => {
                self.n += batches.iter().map(|b| b.num_rows() as u64).sum::<u64>();
                self.batches.extend(batches);
            }
            PageRows::Values(rows) => {
                self.n += rows.len() as u64;
                self.rows.extend(rows);
            }
        }
        if self.cancel.is_cancelled() {
            Flow::Stop
        } else {
            Flow::Continue
        }
    }

    fn should_stop(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

/// 本轮的计划档位：`page` 必须按**剩余额度**收窄——`FetchLimits` 是意图，
/// 若 `page` 固定 500 而只剩 20 行额度，驱动会多取 480 行再由上层截掉，
/// 结果行数对、`Applied.truncated` 却会撒谎（最后一页「自然到底」）。
///
/// `cap = None` 是「直接取全部」：不设总量、不按剩余收窄，一直翻到驱动报到底。
fn limits_for(cap: Option<u64>, fetched: u64) -> FetchLimits {
    let first = match cap {
        Some(limit) => limit.min(u64::from(FIRST_PAGE)).max(1) as u32,
        None => FIRST_PAGE,
    };
    let page = match cap {
        Some(limit) => limit
            .saturating_sub(fetched)
            .min(u64::from(PAGE))
            .max(1) as u32,
        None => PAGE,
    };
    FetchLimits {
        first_page: NonZeroU32::new(first).expect("first_page ≥ 1"),
        page: NonZeroU32::new(page).expect("page ≥ 1"),
        // 不限时用 `u64::MAX`：驱动只是拿它跟「读到第几行」比较，不会溢出；
        // 这样 `FetchLimits` 不必为一个「本来就允许无上限」的类型承载 Option。
        cap: cap.unwrap_or(u64::MAX),
    }
}

fn cancelled_error(sql: &str) -> CoreError {
    CoreError::database(DatabaseError::Query {
        sql: sql.to_string(),
        reason: "Query cancelled by user".to_string(),
        position: None,
        location: None,
    })
}

/// 有服务端游标会话的驱动走这条：位置在服务端，跨页是**同一快照**。
///
/// 与 [`fetch`] 的差别只有两点：① 取数调 `fetch_cursor` 而不是 `execute_paged`
/// （`want` 是「往后取多少」，不是「从第几行开始」）；② 汇总时**保留**会话自报的
/// `consistency`——它本来就是 `Stable`，硬改成 `Moving` 等于把事实抹掉。
///
/// 游标必须关：成功关、失败也关（失败路径 `?` 会提前返回，所以这里把循环单独包一层）。
async fn fetch_via_cursor(
    session: &dyn CursorSession,
    sql: &str,
    cap: Option<u64>,
    cancel: CancellationToken,
) -> Result<FetchOutcome, CoreError> {
    session.open_cursor(sql).await?;
    let outcome = cursor_loop(session, sql, cap, cancel).await;
    let close = session.close_cursor().await;
    match outcome {
        Ok(out) => {
            close?;
            Ok(out)
        }
        Err(err) => {
            // 关不掉不算致命：`WITH HOLD` 游标在会话结束时由服务端清掉。
            let _ = close;
            Err(err)
        }
    }
}

async fn cursor_loop(
    session: &dyn CursorSession,
    sql: &str,
    cap: Option<u64>,
    cancel: CancellationToken,
) -> Result<FetchOutcome, CoreError> {
    let mut limits = limits_for(cap, 0);
    let mut columns: Vec<String> = Vec::new();
    let mut batches: Vec<ArrowBatch> = Vec::new();
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut fetched = 0u64;
    let mut scanned = 0u64;
    let mut pages = 0u32;

    let last = loop {
        if cancel.is_cancelled() {
            return Err(cancelled_error(sql));
        }
        let want = if fetched == 0 {
            limits.first_page.get()
        } else {
            limits.page.get()
        };
        let mut buffer = PageBuffer::new(cancel.clone());
        let applied = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(cancelled_error(sql)),
            outcome = session.fetch_cursor(want, &mut buffer) => outcome?,
        };
        pages += 1;

        if columns.is_empty() && !buffer.columns.is_empty() {
            columns = std::mem::take(&mut buffer.columns);
        }
        batches.extend(buffer.batches);
        rows.extend(buffer.rows);
        fetched += buffer.n;
        scanned += applied.scanned_hint.unwrap_or(0);

        // 取之前就被叫停：本页没推、事实 Unknown —— 按取消处理，不当成「查了 0 行」。
        if buffer.n == 0 && applied.exhausted == Exhausted::Unknown {
            return Err(cancelled_error(sql));
        }

        if applied.exhausted == Exhausted::Yes {
            break applied;
        }
        if let Some(limit) = cap {
            if fetched >= limit {
                break applied;
            }
        }
        limits = limits_for(cap, fetched);
    };

    let has_more = last.exhausted != Exhausted::Yes;
    let applied = Applied {
        limit: last.limit,
        truncated: has_more,
        exhausted: if has_more { Exhausted::No } else { Exhausted::Yes },
        scanned_hint: Some(scanned),
        // 会话自报的事实（`Stable`）：这正是它相对无状态分页的价值，不覆盖。
        consistency: last.consistency,
    };

    // 装配：批优先（列式单一权威），批全空才说明驱动走的是降级行值通道
    let mut result = if !batches.is_empty() {
        QueryResult::with_batches(columns, batches, Some(true))
    } else {
        QueryResult {
            columns,
            payload: QueryPayload::Rows(rows),
            ..Default::default()
        }
    };

    if let Some(limit) = cap {
        if result.total_rows() as u64 > limit {
            result.truncate(limit as usize);
        }
    }

    Ok(FetchOutcome {
        result,
        applied,
        pages,
    })
}

/// 按 `cap` 逐页取数，直到自然到底、达到上限或被取消。
///
/// `cap = None` = 直接取全部（用户在设置里选了「取全部」时）：一直翻页到驱动报到底。
/// 这条路径**没有**内存上界，它的价值是「仍然逐页取、每页之间可取消」，
/// 不是「不会再吃内存」——把全表拉进堆是它的代价，调用方自己选。
pub async fn fetch(
    db: &DynDatabase,
    sql: &str,
    cap: Option<u64>,
    cancel: CancellationToken,
) -> Result<FetchOutcome, CoreError> {
    if cap == Some(0) {
        return Ok(FetchOutcome {
            result: QueryResult::empty(),
            applied: Applied {
                limit: LimitImpl::None,
                truncated: true,
                exhausted: Exhausted::Unknown,
                scanned_hint: Some(0),
                // cap=0：没取数，后续续取仍是重跑语句。
                consistency: Consistency::Moving,
            },
            pages: 0,
        });
    }

    let mut limits = limits_for(cap, 0);

    // 有服务端游标会话的驱动优先用它：位置留在服务端，跨页同一快照（`Stable`）。
    // 没有（SQLite/DuckDB/MySQL/插件）就还是无状态分页——两条路只在「位置在哪」不同。
    if let Some(session) = db.cursor_session() {
        return fetch_via_cursor(session, sql, cap, cancel).await;
    }
    let mut columns: Vec<String> = Vec::new();
    let mut batches: Vec<ArrowBatch> = Vec::new();
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut fetched = 0u64;
    let mut scanned = 0u64;
    let mut pages = 0u32;

    // 循环至少执行一次（`cap = Some(0)` 已在上面提前返回）：`break` 直接携带本页的
    // `Applied`，不用「给编译器看的 `None` 初值」——那种写法会让初值永远读不到。
    let last = loop {
        if cancel.is_cancelled() {
            return Err(cancelled_error(sql));
        }

        let op = if fetched == 0 {
            FetchOp::First
        } else {
            FetchOp::Next { offset: fetched }
        };
        let plan = FetchPlan {
            limits,
            mode: FetchMode::Auto,
            op,
        };
        let mut buffer = PageBuffer::new(cancel.clone());

        let applied = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(cancelled_error(sql)),
            outcome = db.execute_paged(sql, &plan, &mut buffer) => outcome?,
        };
        pages += 1;

        // 首页的列名最可靠（后续页可能因页内无行而不带列，理论上不会）
        if columns.is_empty() && !buffer.columns.is_empty() {
            columns = std::mem::take(&mut buffer.columns);
        }
        batches.extend(buffer.batches);
        rows.extend(buffer.rows);
        fetched += buffer.n;
        scanned += applied.scanned_hint.unwrap_or(0);

        // 驱动在 push 前就看到取消：本页没推、事实是 Unknown —— 按取消处理，
        // 不能把它当成「查了 0 行」。
        if buffer.n == 0 && applied.exhausted == Exhausted::Unknown {
            return Err(cancelled_error(sql));
        }

        if applied.exhausted == Exhausted::Yes {
            break applied;
        }
        if let Some(limit) = cap {
            if fetched >= limit {
                break applied;
            }
        }
        // 下一轮按剩余额度收窄单页上限（见 `limits_for` 的注释）
        limits = limits_for(cap, fetched);
    };

    let has_more = last.exhausted != Exhausted::Yes;
    // 跨页一定 `Moving`：本函数每页都是一次新的 `execute_paged`（各驱动内部重跑语句），
    // 只有"服务端持有点"（PG 会话游标，未实现）才能跨页标 `Stable`；单页时按驱动自报
    // （`Applied::complete` = 一次取完、无续取 → `Stable`）。
    let consistency = if pages > 1 {
        Consistency::Moving
    } else {
        last.consistency
    };
    let applied = Applied {
        limit: last.limit,
        truncated: has_more,
        exhausted: if has_more { Exhausted::No } else { Exhausted::Yes },
        scanned_hint: Some(scanned),
        consistency,
    };

    // 装配：批优先（列式单一权威），批全空才说明驱动走的是降级行值通道
    let mut result = if !batches.is_empty() {
        QueryResult::with_batches(columns, batches, Some(true))
    } else {
        QueryResult {
            columns,
            payload: QueryPayload::Rows(rows),
            ..Default::default()
        }
    };

    // 保险：页档与 cap 不整除时（环境策略给的任意值）多取的行在这里切掉。
    // 「取全部」（cap=None）不做这一步——那正是它要的东西。
    if let Some(limit) = cap {
        if result.total_rows() as u64 > limit {
            result.truncate(limit as usize);
        }
    }

    Ok(FetchOutcome {
        result,
        applied,
        pages,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use crate::driver::traits::Database;
    use rds_driver::native::sqlite::SqliteDatabase;

    /// 600 行内存库：`first_page` 500 之后还有更多，正好逼出第二页。
    async fn db_with_rows(n: u32) -> DynDatabase {
        let conn = rusqlite::Connection::open_in_memory().expect("打开内存 SQLite");
        let db = SqliteDatabase::from_connection(conn);
        db.query("CREATE TABLE t (n INTEGER)")
            .await
            .expect("建表");
        let sql = format!(
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < {n}) \
             INSERT INTO t SELECT x FROM c"
        );
        db.query(&sql).await.expect("灌数据");
        Arc::new(db)
    }

    /// 上限 520：首屏 500，第二页只剩 20 行额度 —— 结果 520 行，报「还有更多」。
    #[tokio::test]
    async fn cap_is_enforced_across_pages() {
        let db = db_with_rows(600).await;
        let outcome = fetch(&db, "SELECT n FROM t", Some(520), CancellationToken::new())
            .await
            .expect("分页取数");

        assert_eq!(outcome.result.total_rows(), 520, "上限就是 520 行");
        assert_eq!(outcome.pages, 2, "500 + 20 两页");
        assert!(outcome.applied.truncated, "表里还有 80 行没取");
        assert_eq!(outcome.applied.exhausted, Exhausted::No);
        assert_eq!(outcome.result.columns, vec!["n".to_string()], "表头来自第一页");
    }

    /// 500 行表 + 不设小上限：一页取完、如实报「到底」。
    #[tokio::test]
    async fn natural_end_does_not_report_more() {
        let db = db_with_rows(500).await;
        let outcome = fetch(&db, "SELECT n FROM t", Some(10_000), CancellationToken::new())
            .await
            .expect("分页取数");

        assert_eq!(outcome.result.total_rows(), 500);
        assert_eq!(outcome.pages, 1);
        assert!(!outcome.applied.truncated);
        assert_eq!(outcome.applied.exhausted, Exhausted::Yes);
    }

    /// 「直接取全部」（`cap = None`）：600 行两页取完、如实报到底，不误报「还有更多」。
    /// 这条路径没有内存上界——它验的是「确实一直取到驱动报到底」，不是省内存。
    #[tokio::test]
    async fn fetch_all_takes_every_page() {
        let db = db_with_rows(600).await;
        let outcome = fetch(&db, "SELECT n FROM t", None, CancellationToken::new())
            .await
            .expect("取全部");

        assert_eq!(outcome.result.total_rows(), 600, "一行都不许少");
        assert_eq!(outcome.pages, 2, "500 + 100 两页");
        assert!(!outcome.applied.truncated, "取到底不是截断");
        assert_eq!(outcome.applied.exhausted, Exhausted::Yes);
        assert_eq!(
            outcome.result.columns,
            vec!["n".to_string()],
            "表头仍来自第一页"
        );
    }

    /// 上限 0：一行都不取，也不假装「查询成功且没有数据」。
    #[tokio::test]
    async fn zero_cap_returns_empty_and_reports_more() {
        let db = db_with_rows(10).await;
        let outcome = fetch(&db, "SELECT n FROM t", Some(0), CancellationToken::new())
            .await
            .expect("上限 0");

        assert!(outcome.result.is_empty());
        assert_eq!(outcome.pages, 0);
        assert!(outcome.applied.truncated, "有数据、但产品不允许取");
    }

    /// 开始前已取消：报错，不返回「0 行的成功结果」。
    #[tokio::test]
    async fn cancel_before_start_is_error() {
        let db = db_with_rows(10).await;
        let cancel = CancellationToken::new();
        cancel.cancel();

        let error = fetch(&db, "SELECT n FROM t", Some(10_000), cancel)
            .await
            .expect_err("已取消必须报错");
        assert!(error.to_string().contains("cancelled"), "错误要能说明是取消");
    }

    /// 假会话：按 `want` 往后给，位置存在自己身上（模拟 PG 的 `WITH HOLD` 游标）。
    struct FakeCursor {
        total: usize,
        taken: std::sync::Mutex<usize>,
        opened: std::sync::atomic::AtomicUsize,
        closed: std::sync::atomic::AtomicUsize,
    }

    impl FakeCursor {
        fn new(total: usize) -> Self {
            Self {
                total,
                taken: std::sync::Mutex::new(0),
                opened: std::sync::atomic::AtomicUsize::new(0),
                closed: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    #[async_trait::async_trait]
    impl CursorSession for FakeCursor {
        async fn open_cursor(&self, _sql: &str) -> Result<(), CoreError> {
            self.opened
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *self.taken.lock().expect("锁") = 0;
            Ok(())
        }

        async fn fetch_cursor(
            &self,
            want: u32,
            sink: &mut dyn PageSink,
        ) -> Result<Applied, CoreError> {
            let mut taken = self.taken.lock().expect("锁");
            let start = *taken;
            let end = (start + want as usize).min(self.total);
            *taken = end;
            let n = end - start;
            let rows: Vec<Vec<Value>> = (start..end)
                .map(|i| vec![Value::Int(i as i64 + 1)])
                .collect();
            let more = end < self.total;
            let applied = Applied {
                limit: LimitImpl::ServerSide,
                truncated: more,
                exhausted: if more { Exhausted::No } else { Exhausted::Yes },
                scanned_hint: Some(n as u64),
                consistency: Consistency::Stable,
            };
            sink.push(Page {
                columns: vec!["n".to_string()],
                rows: PageRows::Values(rows),
                applied,
            });
            Ok(applied)
        }

        async fn close_cursor(&self) -> Result<(), CoreError> {
            self.closed
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }

        fn has_cursor(&self) -> bool {
            self.opened.load(std::sync::atomic::Ordering::SeqCst)
                > self.closed.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// 会话路径：三页 500/500/200，汇总必须是 `Stable`，且游标一定被关掉。
    #[tokio::test]
    async fn cursor_session_keeps_stable_and_closes() {
        let cursor = FakeCursor::new(1200);
        let outcome = fetch_via_cursor(&cursor, "SELECT n", Some(1200), CancellationToken::new())
            .await
            .expect("会话取数");

        assert_eq!(outcome.result.total_rows(), 1200, "1200 行一行不少");
        assert!(outcome.pages >= 3, "500 一页，1200 行至少三页");
        assert_eq!(
            outcome.applied.consistency,
            Consistency::Stable,
            "会话跨页同一快照：汇总不许被抹成 Moving"
        );
        assert_eq!(outcome.applied.limit, LimitImpl::ServerSide);
        assert!(!outcome.applied.truncated, "取完了就不该报还有更多");
        assert_eq!(
            cursor.closed.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "成功路径必须关游标"
        );
        assert!(!cursor.has_cursor());
    }

    /// 上限先到：停在上限，剩余不取，游标同样要关。
    #[tokio::test]
    async fn cursor_session_stops_at_cap() {
        let cursor = FakeCursor::new(3000);
        let outcome = fetch_via_cursor(&cursor, "SELECT n", Some(700), CancellationToken::new())
            .await
            .expect("会话取数");

        assert_eq!(outcome.result.total_rows(), 700, "上限 700 就取 700");
        assert!(outcome.applied.truncated, "还有剩余，必须报 truncated");
        assert_eq!(
            cursor.closed.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "达到上限也不是取消：游标必须关"
        );
    }
}
