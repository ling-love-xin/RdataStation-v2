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

use arrow::array::Array;
use tokio_util::sync::CancellationToken;

use crate::driver::fetch::{
    Applied, Consistency, Exhausted, FetchLimits, FetchMode, FetchOp, FetchPlan, Flow, LimitImpl,
    Page, PageRows, PageSink, StopReason,
};
use crate::driver::traits::DynDatabase;
use shared::error::{CoreError, DatabaseError};
use shared::models::{ArrowBatch, QueryPayload, QueryResult, Value};

/// 首屏档位（出厂 500：先让人看见前 500 行）。
pub const FIRST_PAGE: u32 = 500;
/// 单次续取档位（与首屏同档：滚动一次取 500，对齐 `FetchLimits::DEFAULT.page`）。
pub const PAGE: u32 = 500;

/// 「取全部」的双闸门：行数硬上限 ∧ 估算内存预算，任一触发即停（**只对 `cap = None` 生效**）。
///
/// 为什么需要它：`cap = None` 原口径是「一直翻页到底」——真表 5000 万行时会把整表
/// 拉进 Rust 堆（`fetch()` 旧注释自认「没有内存上界」）。行数是用户拍板的 1,000,000；
/// 字节是估算预算 256 MiB（口径见 `fetch-contract.md`:Arrow 数组 `get_array_memory_size`
/// 是**真实分配量**，行值按 `Value` 变体加堆缓冲长度估算，不按列宽猜）。
///
/// 触发时的上报口径：`limit = ClientSideStop` + `truncated = true` + `exhausted = No`
/// （**不**冒充「驱动到底」）。原因细分（行数 / 内存）目前不单列字段：两者都是「客户端
/// 预算停」，界面文案统一为「客户端读到上限就停」——要精确到原因需给 `Applied` 加字段，
/// 属后续刀，不在本刀伪造。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchAllBudget {
    /// 行数硬上限（精确：按剩余额度收窄最后一页，不会冲过这个数）。
    pub rows: u64,
    /// 估算字节预算（软闸门：页边界判定，最多超出当前一页的实际分配量）。
    pub bytes: u64,
}

impl FetchAllBudget {
    /// 出厂口径：100 万行 ∧ 256 MiB。
    pub const DEFAULT: Self = Self {
        rows: 1_000_000,
        bytes: 256 * 1024 * 1024,
    };
}

/// 行值通道的单行估算：`Vec<Value>` 头 + 每格变体大小（`Text` / `Bytes` 含堆缓冲）。
fn rows_bytes(rows: &[Vec<Value>]) -> u64 {
    const ROW_HEADER: u64 = 24;
    const CELL: u64 = 24;
    rows.iter()
        .map(|row| {
            ROW_HEADER
                + row
                    .iter()
                    .map(|value| match value {
                        Value::Text(text) => CELL + text.len() as u64,
                        Value::Bytes(bytes) => CELL + bytes.len() as u64,
                        _ => CELL,
                    })
                    .sum::<u64>()
        })
        .sum()
}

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
    /// 驱动直报的列类型（`Page.column_types` 原样带上；空 = 这通道没有类型可说）
    column_types: Vec<String>,
    batches: Vec<ArrowBatch>,
    rows: Vec<Vec<Value>>,
    n: u64,
    /// 本页估算占用（Arrow 走真实分配量，行值走变体估算）；页落袋时并入累计。
    bytes: u64,
}

impl PageBuffer {
    fn new(cancel: CancellationToken) -> Self {
        Self {
            cancel,
            columns: Vec::new(),
            column_types: Vec::new(),
            batches: Vec::new(),
            rows: Vec::new(),
            n: 0,
            bytes: 0,
        }
    }
}

impl PageSink for PageBuffer {
    fn push(&mut self, mut page: Page) -> Flow {
        if self.columns.is_empty() {
            self.column_types = std::mem::take(&mut page.column_types);
            self.columns = std::mem::take(&mut page.columns);
        }
        match page.rows {
            PageRows::Arrow(batches) => {
                self.n += batches.iter().map(|b| b.num_rows() as u64).sum::<u64>();
                self.bytes += batches
                    .iter()
                    .flat_map(|batch| batch.columns())
                    .map(|array| array.get_array_memory_size() as u64)
                    .sum::<u64>();
                self.batches.extend(batches);
            }
            PageRows::Values(rows) => {
                self.n += rows.len() as u64;
                self.bytes += rows_bytes(&rows);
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
        Some(limit) => limit.saturating_sub(fetched).min(u64::from(PAGE)).max(1) as u32,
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

/// 按 `cap` 逐页取数，直到自然到底、达到上限或被取消。///
/// `cap = None` = 直接取全部（用户在设置里选了「取全部」时）：一直翻页到驱动报到底，
/// 但受 [`FetchAllBudget`] 双闸门约束（行数 / 估算字节，任一触发即停）。
/// 这条路径的价值仍是「逐页取、每页之间可取消」；闸门保证它**不会**把整表无界拉进堆。
pub async fn fetch(
    db: &DynDatabase,
    sql: &str,
    cap: Option<u64>,
    cancel: CancellationToken,
) -> Result<FetchOutcome, CoreError> {
    run(db, sql, 0, cap, cancel, FetchAllBudget::DEFAULT).await
}

/// 同一条取数通道的预算可配版：`fetch` 用出厂 [`FetchAllBudget::DEFAULT`]，
/// 测试与将来的「设置里改预算」走这里，避免为调阈值再造第二条循环。
pub async fn fetch_with_budget(
    db: &DynDatabase,
    sql: &str,
    cap: Option<u64>,
    cancel: CancellationToken,
    budget: FetchAllBudget,
) -> Result<FetchOutcome, CoreError> {
    run(db, sql, 0, cap, cancel, budget).await
}

/// 「取全部」从第 `start` 行之后继续取一段（洞察取数的分段累计，D4）。
///
/// 与 [`fetch_with_budget`] 是**同一条循环**，只把起点从 0 换成 `start`：
/// 返回的 `result` **只含本次新取的行**（前 `start` 行留在调用方手里）。
/// 洞察取数的三种回答就落在这条入口上——
///
/// - 「就到这里」= 不再调下一段；
/// - 「继续拉完」= 以更大的预算再调一段（`start` 传已取行数）；
/// - 「取消」= 取消令牌置位，本段按取消返回，调用方清理半成品。
///
/// 不复制循环是本函数存在的理由：阈值 / 续段是**消费方意图**，不该让引擎长出
/// 第二条取数实现（`fetch_all_stops_at_byte_budget` 与 `fetch_all_from` 共用同一份
/// 页边界判定，语义不会走偏）。
pub async fn fetch_all_from(
    db: &DynDatabase,
    sql: &str,
    start: u64,
    cancel: CancellationToken,
    budget: FetchAllBudget,
) -> Result<FetchOutcome, CoreError> {
    run(db, sql, start, None, cancel, budget).await
}

async fn run(
    db: &DynDatabase,
    sql: &str,
    start: u64,
    cap: Option<u64>,
    cancel: CancellationToken,
    budget: FetchAllBudget,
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
                // 一行都没取（调用方给的页上限是 0）：不是预算闸门，如实留白。
                stop: StopReason::Unstated,
            },
            pages: 0,
        });
    }

    let mut limits = limits_for(cap, start);

    // 只有一条取数路：无状态分页（`FetchOp::First` / `Next{offset}`）。
    // 跨调用的服务端游标（`DECLARE … WITH HOLD`）已否决——它把连接与快照钉在服务端，
    // 关 tab / 断线 / 切库都会漏。跨页漂移由 `Applied.consistency` 如实上报。
    let mut columns: Vec<String> = Vec::new();
    // 首页带来的驱动直报类型；整份结果集共用一份（同一语句的列类型不会逐页变）
    let mut column_types: Vec<String> = Vec::new();
    let mut batches: Vec<ArrowBatch> = Vec::new();
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut fetched = start;
    let mut scanned = 0u64;
    let mut pages = 0u32;
    let mut fetched_bytes = 0u64;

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
        if column_types.is_empty() && !buffer.column_types.is_empty() {
            column_types = std::mem::take(&mut buffer.column_types);
        }
        batches.extend(buffer.batches);
        rows.extend(buffer.rows);
        fetched += buffer.n;
        fetched_bytes += buffer.bytes;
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
                break Applied {
                    limit: applied.limit,
                    truncated: true,
                    exhausted: Exhausted::No,
                    scanned_hint: Some(scanned),
                    consistency: applied.consistency,
                    stop: StopReason::Cap,
                };
            }
        } else if fetched >= budget.rows || fetched_bytes >= budget.bytes {
            // 「取全部」双闸门：行数或估算字节到顶。页边界判定（最多超出当前一页），
            // 如实报「客户端预算停」，不冒充驱动到底。**两道闸门分别报**：行数到顶该改
            // 筛选条件，内存到顶该落盘 / 换表档，处置建议不同，不能合并成一句。
            break Applied {
                limit: LimitImpl::ClientSideStop,
                truncated: true,
                exhausted: Exhausted::No,
                scanned_hint: Some(scanned),
                consistency: applied.consistency,
                stop: if fetched >= budget.rows {
                    StopReason::RowBudget
                } else {
                    StopReason::ByteBudget
                },
            };
        }
        // 下一轮按剩余额度收窄单页上限（见 `limits_for` 的注释）
        limits = limits_for(cap, fetched);
    };

    let has_more = last.exhausted != Exhausted::Yes;
    // 跨页一定 `Moving`：本函数每页都是一次新的 `execute_paged`（各驱动内部重跑语句），
    // 跨调用游标已否决，没有"服务端持有点"可以标 `Stable`；单页时按驱动自报
    // （`Applied::complete` = 一次取完、无续取 → `Stable`）。
    let consistency = if pages > 1 {
        Consistency::Moving
    } else {
        last.consistency
    };
    let applied = Applied {
        limit: last.limit,
        truncated: has_more,
        exhausted: if has_more {
            Exhausted::No
        } else {
            Exhausted::Yes
        },
        scanned_hint: Some(scanned),
        consistency,
        stop: if has_more {
            last.stop
        } else {
            StopReason::Exhausted
        },
    };

    // 装配：批优先（列式单一权威），批全空才说明驱动走的是降级行值通道
    let mut result = if !batches.is_empty() {
        // 类型用驱动直报的原话；驱动没报（空）时才退回 Arrow schema 反推
        QueryResult::with_batches_and_types(columns, column_types, batches, Some(true))
    } else {
        QueryResult {
            columns,
            column_types,
            payload: QueryPayload::Rows(rows),
            ..Default::default()
        }
    };

    // 保险：页档与 cap 不整除时（环境策略给的任意值）多取的行在这里切掉。
    // 「取全部」（cap=None）不做这一步——那正是它要的东西。
    if let Some(limit) = cap
        && result.total_rows() as u64 > limit
    {
        result.truncate(limit as usize);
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
        db.query("CREATE TABLE t (n INTEGER)").await.expect("建表");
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
        assert_eq!(
            outcome.result.columns,
            vec!["n".to_string()],
            "表头来自第一页"
        );
    }

    /// 「取全部」行闸门：用窄预算替身验证闸门本身（不等 100 万行进测试）。
    #[tokio::test]
    async fn fetch_all_stops_at_row_budget() {
        let db = db_with_rows(600).await;
        let outcome = fetch_with_budget(
            &db,
            "SELECT n FROM t",
            None,
            CancellationToken::new(),
            FetchAllBudget {
                rows: 500,
                bytes: u64::MAX,
            },
        )
        .await
        .expect("取全部");

        assert_eq!(outcome.result.total_rows(), 500, "取满行预算即停");
        assert!(outcome.applied.truncated, "表里还有 100 行没取");
        assert_eq!(outcome.applied.exhausted, Exhausted::No);
        assert_eq!(
            outcome.applied.limit,
            LimitImpl::ClientSideStop,
            "预算停是客户端停，不冒充驱动到底"
        );
        // 【#6 原因细分】行闸门必须自报 `RowBudget`：界面的下一步是「加筛选 / 少取列」，
        // 与内存闸门的「落盘 / 换表档」不是同一句话。
        assert_eq!(outcome.applied.stop, StopReason::RowBudget);
    }

    /// 「取全部」字节闸门：第一页落袋后估算占用就过预算 → 立刻停。
    #[tokio::test]
    async fn fetch_all_stops_at_byte_budget() {
        let db = db_with_rows(600).await;
        let outcome = fetch_with_budget(
            &db,
            "SELECT n FROM t",
            None,
            CancellationToken::new(),
            FetchAllBudget {
                rows: u64::MAX,
                bytes: 1,
            },
        )
        .await
        .expect("取全部");

        assert_eq!(outcome.result.total_rows(), 500, "页边界判定：第一页停");
        assert!(outcome.applied.truncated, "还有下一页没取");
        assert_eq!(outcome.applied.exhausted, Exhausted::No);
        // 同一句「已截断」，原因是**内存**而不是行数：界面给的建议必须不同。
        assert_eq!(outcome.applied.stop, StopReason::ByteBudget);
    }

    /// 滚动档（`cap = Some`）不受「取全部」预算影响：预算再小也按 cap 取满。
    #[tokio::test]
    async fn capped_fetch_ignores_fetch_all_budget() {
        let db = db_with_rows(600).await;
        let outcome = fetch_with_budget(
            &db,
            "SELECT n FROM t",
            Some(520),
            CancellationToken::new(),
            FetchAllBudget { rows: 1, bytes: 1 },
        )
        .await
        .expect("按 cap 取数");

        assert_eq!(outcome.result.total_rows(), 520, "cap 是唯一口径");
        assert!(outcome.applied.truncated);
        // 被 cap 拦住 ≠ 撞预算：滚动续取的「还有下一段」原因单独一格。
        assert_eq!(outcome.applied.stop, StopReason::Cap);
    }

    /// 500 行表 + 不设小上限：一页取完、如实报「到底」。
    #[tokio::test]
    async fn natural_end_does_not_report_more() {
        let db = db_with_rows(500).await;
        let outcome = fetch(
            &db,
            "SELECT n FROM t",
            Some(10_000),
            CancellationToken::new(),
        )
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
        assert!(
            error.to_string().contains("cancelled"),
            "错误要能说明是取消"
        );
    }

    /// D4 分段累计：从第 500 行之后继续取一段，返回的**只有新取的行**（100），
    /// 且如实报「这一段到底」——洞察取数的「继续拉完」就是再调一次这条入口。
    #[tokio::test]
    async fn fetch_all_from_continues_after_offset() {
        let db = db_with_rows(600).await;
        let outcome = fetch_all_from(
            &db,
            "SELECT n FROM t",
            500,
            CancellationToken::new(),
            FetchAllBudget::DEFAULT,
        )
        .await
        .expect("续段取数");

        assert_eq!(outcome.result.total_rows(), 100, "只含新取的行");
        assert_eq!(outcome.pages, 1, "600 行表从 500 起只需一页");
        assert_eq!(outcome.applied.exhausted, Exhausted::Yes, "这一段到底了");
        assert!(!outcome.applied.truncated, "到底不是截断");
    }

    /// D4：续段也吃预算闸门——预算过小时该段在页边界停，原因报 `ByteBudget`
    /// （洞察侧据此进入「停下问用户」，而不是静默截断）。
    #[tokio::test]
    async fn fetch_all_from_respects_byte_budget() {
        let db = db_with_rows(600).await;
        let outcome = fetch_all_from(
            &db,
            "SELECT n FROM t",
            0,
            CancellationToken::new(),
            FetchAllBudget {
                rows: u64::MAX,
                bytes: 1,
            },
        )
        .await
        .expect("首段取数");

        assert_eq!(outcome.result.total_rows(), 500, "页边界判定：第一页停");
        assert_eq!(outcome.applied.stop, StopReason::ByteBudget);
        assert!(outcome.applied.truncated, "还有下一页没取");
    }
}
