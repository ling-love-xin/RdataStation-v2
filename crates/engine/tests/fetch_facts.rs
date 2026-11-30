// 责任: 取数事实 → 界面投影（`SqlExecuteResult::fetch_facts`）的纯函数断言。
//
// 为什么单独一个文件：这条映射是"引擎事实"跨到"界面语义"的唯一一道门，
// 少一条分支就可能让状态栏把 `Unknown` 说成 `ClientSideStop`（用户看到的是假话）。

use exec_channel::{FetchConsistency, FetchFacts, FetchLimit};
use rds_engine::driver::fetch::{Applied, Consistency, Exhausted, LimitImpl};
use rds_engine::services::sql_service::fetch_facts;

fn applied(limit: LimitImpl, consistency: Consistency) -> Applied {
    Applied {
        limit,
        truncated: matches!(limit, LimitImpl::ServerSide | LimitImpl::ClientSideStop),
        exhausted: Exhausted::Unknown,
        scanned_hint: Some(501),
        consistency,
    }
}

/// 没走取数通道（事务 / 写语句 / 缓存命中）：两项都必须 `Unknown`。
#[test]
fn legacy_path_is_unknown_not_client_side() {
    assert_eq!(fetch_facts(None), FetchFacts::default());
}

/// 服务端游标 + 服务端上限：状态栏要能说"跨页稳定"。
#[test]
fn server_cursor_maps_to_stable_and_server_side() {
    let facts = fetch_facts(Some(applied(LimitImpl::ServerSide, Consistency::Stable)));
    assert_eq!(
        facts,
        FetchFacts {
            limit: FetchLimit::ServerSide,
            consistency: FetchConsistency::Stable,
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
        }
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
