// 责任: 取数事实 → 界面投影（`SqlExecuteResult::fetch_facts`）的纯函数断言。
//
// 为什么单独一个文件：这条映射是"引擎事实"跨到"界面语义"的唯一一道门，
// 少一条分支就可能让状态栏把 `Unknown` 说成 `ClientSideStop`（用户看到的是假话）。

use exec_channel::{FetchConsistency, FetchFacts, FetchLimit, FetchStop};
use rds_engine::driver::fetch::{Applied, Consistency, Exhausted, LimitImpl, StopReason};
use rds_engine::services::sql_service::fetch_facts;

fn applied(limit: LimitImpl, consistency: Consistency) -> Applied {
    Applied {
        limit,
        truncated: matches!(limit, LimitImpl::ServerSide | LimitImpl::ClientSideStop),
        exhausted: Exhausted::Unknown,
        scanned_hint: Some(501),
        consistency,
        stop: if limit == LimitImpl::ServerSide {
            StopReason::ServerLimit
        } else {
            // 只验层次映射的用例：原因留「说不清」，别让它们顺带断言一个编出来的原因。
            StopReason::Unstated
        },
    }
}

/// 没走取数通道（事务 / 写语句 / 缓存命中）：两项都必须 `Unknown`。
#[test]
fn legacy_path_is_unknown_not_client_side() {
    assert_eq!(fetch_facts(None), FetchFacts::default());
}

/// 服务端上限 + `Stable`：状态栏只能说「单次取完、无跨页」。
///
/// K2 拔掉服务端游标后 `Stable` 不再表示"跨页有快照保证"，只是"这一份取完了"；
/// 这个映射本身（`Stable → FetchConsistency::Stable`）没变，改的只是界面措辞。
#[test]
fn stable_and_server_side_maps_through() {
    let facts = fetch_facts(Some(applied(LimitImpl::ServerSide, Consistency::Stable)));
    assert_eq!(
        facts,
        FetchFacts {
            limit: FetchLimit::ServerSide,
            consistency: FetchConsistency::Stable,
            stop: FetchStop::ServerLimit,
        }
    );
}

/// 新语句续取 + 客户端停：这是"服务端可能已扫全表"的如实说法。
#[test]
fn client_side_stop_maps_to_moving() {
    let facts = fetch_facts(Some(applied(
        LimitImpl::ClientSideStop,
        Consistency::Moving,
    )));
    assert_eq!(
        facts,
        FetchFacts {
            limit: FetchLimit::ClientSideStop,
            consistency: FetchConsistency::Moving,
            // 这一条只验层次映射：原因由 `stop` 单独一条盯着（默认 = 没说原因）。
            stop: FetchStop::Unknown,
        }
    );
}

/// 【#6】两道预算闸门与页上限必须映射成不同的界面原因：同一句「已截断」，
/// 「到 100 万行」与「到 256 MiB」的下一步完全不同。
#[test]
fn budget_reasons_reach_the_ui_distinctly() {
    use rds_engine::driver::fetch::StopReason;

    let with = |stop: StopReason| Applied {
        limit: LimitImpl::ClientSideStop,
        truncated: true,
        exhausted: Exhausted::No,
        scanned_hint: Some(1_000_000),
        consistency: Consistency::Moving,
        stop,
    };
    assert_eq!(
        fetch_facts(Some(with(StopReason::RowBudget))).stop,
        FetchStop::RowBudget
    );
    assert_eq!(
        fetch_facts(Some(with(StopReason::ByteBudget))).stop,
        FetchStop::ByteBudget
    );
    assert_eq!(
        fetch_facts(Some(with(StopReason::Cap))).stop,
        FetchStop::PageCap
    );
    // 驱动的「说不清」不得被抬成任何一个具体原因（否则界面会编理由）。
    assert_eq!(
        fetch_facts(Some(with(StopReason::Unstated))).stop,
        FetchStop::Unknown
    );
}

/// 驱动自己说"没有上限参数"与"没探测"必须分开：前者是事实，后者是不知道。
#[test]
fn none_and_unknown_stay_distinct() {
    assert_eq!(
        fetch_facts(Some(applied(LimitImpl::None, Consistency::Moving))).limit,
        FetchLimit::None
    );
    assert_eq!(
        fetch_facts(Some(applied(LimitImpl::Unknown, Consistency::Moving))).limit,
        FetchLimit::Unknown
    );
}
