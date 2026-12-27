//! 源库**分段全量取数**（唯一实现）。
//!
//! # 为什么在这里
//!
//! 「把源库那条 SQL 的行全部取回来」有两个消费方：洞察取样（`insight/service/persistence`）
//! 与结果集分析（`app` 的分析入口，S9c 起）。两边各自写一份循环，迟早走偏
//! （洞察侧已经踩过一次：`LIMIT` / `COUNT(*)` 被下推到了源库，见
//! `docs/architecture/insight/insight-fetch-budget-decision.md` P1）。
//! 引擎是两边的共同下界，所以收敛到这一处（D10 既定方向）。
//!
//! # 口径（与 A7 / A8 / D2 / D4 一致）
//!
//! - **源库 SQL 原样跑**：不注入 `LIMIT`、不注入采样语法、不为估大小打 `COUNT(*)`；
//!   采样是引擎侧的事，不归这里。
//! - **分段累计**：每段从已取行数续起（`fetch_resume_at`），段间 `QueryResult::absorb`，
//!   中途不物化第二份（累计的只有一份结果）。
//! - **三种停下**：自然到底 / 撞行数硬上限（能力边界，不追问）/ 撞字节预算（可问）；
//!   撞字节预算且给了任务句柄时挂 `AwaitingInput`，按「继续拉完 / 就到这里 / 取消」走；
//!   没给句柄就按「就到这里」处理并在日志里留一句（不假装取全了）。
//! - **取消粒度**：每段发起前查一次 `CancelToken`。正在飞的那一段不可中断
//!   （驱动协议层没有 cancel 通道），取消在最坏情况下要等这一段返回。
//! - **`truncated` 是事实**：只有自然到底才是「全量」。撞上限、用户选「就到这里」、
//!   停因说不清（`Unstated`）都不算全量——`Unstated` 不计入 `truncated`（不猜），
//!   与洞察侧既有判据保持一致。

use crate::driver::fetch::{Exhausted, StopReason};
use crate::get_connection_manager;
use crate::services::fetch_exec::FetchAllBudget;
use crate::services::sql_service::{SqlExecuteOptions, SqlService};
use crate::{CommonError, CoreError};
use shared::QueryResult;
use shared::task::{AwaitInput, ContinueDecision, TaskHandle, TaskProgress};

/// 一次源库分段取数的结果。
#[derive(Debug)]
pub struct SegmentedFetch {
    /// 累计结果（多段 `absorb` 成的一份；列 / 类型以驱动上报为准）
    pub result: QueryResult,
    /// 实际取到多少行（各段 `total_rows` 之和）
    pub rows: u64,
    /// 是否**没取全**（撞闸门 / 用户选「就到这里」）。`false` = 这条 SQL 的全部行
    pub truncated: bool,
}

fn cancelled(label: &str, rows: u64) -> CoreError {
    CoreError::common(CommonError::General(format!(
        "取数已取消（{label}，已取 {rows} 行）"
    )))
}

/// 源库分段全量取数。
///
/// `budget_bytes` 是**传输预算**（体验阈值：值不值得等），不是能力边界；
/// 行数硬上限固定用 [`FetchAllBudget::DEFAULT`] 的 `rows`（100 万），
/// 由 [`ContinueDecision::Continue`] 之外无人能越过。
///
/// `session_id`：给了就走那条编辑器会话（K11 一个编辑器一个会话），
/// `None` = 走共享连接（洞察取样就是这样）。
pub async fn fetch_source_segments(
    conn_id: &str,
    sql: &str,
    label: &str,
    budget_bytes: u64,
    session_id: Option<&str>,
    task: Option<&TaskHandle>,
) -> Result<SegmentedFetch, CoreError> {
    let service = SqlService::new(get_connection_manager().clone());
    let mut budget = FetchAllBudget {
        rows: FetchAllBudget::DEFAULT.rows,
        bytes: budget_bytes,
    };
    let mut start = 0u64;
    let mut accumulated: Option<QueryResult> = None;
    // 「继续拉完」只答一次：之后再撞闸门（= 绝对硬上限）就停，不反复追问。
    let mut continue_answered = false;
    // 是否**没取全**：撞硬上限、或在预算处选择「就到这里」都算。
    let mut truncated = false;

    loop {
        if let Some(task) = task {
            if task.is_cancelled() {
                return Err(cancelled(label, start));
            }
            task.set_running(
                TaskProgress::new("取数").with_note(format!("{label}：已取 {start} 行")),
            );
        }

        let opts = SqlExecuteOptions {
            channel: None,
            record_history: false,
            use_transaction: false,
            timeout_ms: Some(60_000),
            use_cache: false,
            // 扫描用三段限定名（`db`.`schema`.`table`），无需会话上下文
            schema: None,
            lineage: None,
            dml_confirmed: false,
            // 取到底：500 行是编辑器首屏口径，不是取数口径。兜底是本段的 `budget`。
            fetch_all: true,
            // 一次取完，不续取
            after_row: None,
            session_id: session_id.map(str::to_string),
            // 本段闸门 + 续段起点（分段累计，段间可暂停问用户）
            fetch_budget: Some(budget),
            fetch_resume_at: Some(start),
            // 取数语句是拼好的整段 SQL，无参数（K8a 的绑定通道只服务写回）
            params: None,
        };
        let part = service
            .execute(Some(conn_id.to_string()), sql, opts)
            .await?;
        let seg_rows = part.result.total_rows() as u64;
        // `applied` 缺省（占位驱动 / 无 fetch 通道）按「什么都没说」读：不给假答案
        let stop = part.applied.map(|a| a.stop).unwrap_or(StopReason::Unstated);
        let exhausted = part
            .applied
            .map(|a| a.exhausted)
            .unwrap_or(Exhausted::Unknown);

        match accumulated.as_mut() {
            Some(acc) => acc.absorb(part.result),
            None => accumulated = Some(part.result),
        }
        start += seg_rows;

        if exhausted == Exhausted::Yes {
            break;
        }
        if stop != StopReason::ByteBudget || continue_answered {
            tracing::warn!(
                "[engine] 取数在 {start} 行处到达取数上限（{label}，原因 {stop:?}）：\
                 结果基于已取数据，不覆盖源表全部"
            );
            // 「说不清」不算截断（不猜）；其余原因的停下都意味着没取全
            truncated = stop != StopReason::Unstated;
            break;
        }
        let Some(task) = task else {
            tracing::warn!(
                "[engine] 取数超过传输预算（{label}）：无回答入口，按「就到这里」处理，\
                 已取 {start} 行"
            );
            truncated = true;
            break;
        };

        task.ask(
            AwaitInput::new(format!("源库扫描已超过传输预算，还要继续吗？（{label}）")).with_note(
                format!(
                    "已取 {start} 行。继续拉完可能较慢并占更多内存；就到这里则用已取部分继续。"
                ),
            ),
        );
        let decision = loop {
            if task.is_cancelled() {
                break ContinueDecision::Cancel;
            }
            if let Some(answer) = task.take_answer() {
                break answer;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        };
        match decision {
            ContinueDecision::Cancel => {
                // 「取消」是回答，但语义就是取消：顺手置取消位，让上层按 `Cancelled`
                // 收尾（否则只回一句错误，任务会被当成 `Failed`）。
                task.cancel();
                return Err(cancelled(label, start));
            }
            ContinueDecision::StopHere => {
                truncated = true;
                break;
            }
            ContinueDecision::Continue => {
                continue_answered = true;
                // 「继续拉完」：不再按传输预算停，只受行数硬上限约束
                budget = FetchAllBudget::DEFAULT;
            }
        }
    }

    let result = accumulated.ok_or_else(|| {
        CoreError::common(CommonError::General(format!(
            "取数没有拿到结果（来源：{label}）"
        )))
    })?;
    Ok(SegmentedFetch {
        result,
        rows: start,
        truncated,
    })
}
