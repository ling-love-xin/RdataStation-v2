//! A2 回归：取消令牌必须**按请求**登记，而不是按连接。
//!
//! 缺陷背景（`connection_manager.rs:618-639` 旧写法）：`cancel_tokens` 是
//! `HashMap<ConnId, CancellationToken>`，`create_cancel_token` 每次插入都**覆盖**同连接的
//! 旧令牌。实际后果有两条，都不是"设计取舍"而是错：
//!
//! 1. 同一连接上后发起的请求把前一个的令牌顶掉 → 前一个请求从此**无法被取消**；
//! 2. 取消只能按 `conn_id` 定位，无法"只停一个请求"。
//!
//! 现在：键是请求标识（`{conn_id}#{seq}`），值是 `(所属连接, 令牌)`；
//! `cancel_query(conn)` 取消该连接下的全部活动请求（互不波及其他连接），
//! `remove_cancel_token(request)` 只删自己那条。

use rds_engine::connection_manager::ConnectionManager;

/// 同一连接上，后发起的请求不得覆盖前一个请求的令牌。
#[tokio::test]
async fn later_request_does_not_steal_previous_token() {
    let manager = ConnectionManager::new();
    let conn = "conn-a".to_string();

    let first = manager.new_request_id(&conn);
    let second = manager.new_request_id(&conn);
    assert_ne!(first, second, "同一连接上的请求标识必须可区分");

    let first_token = manager.create_cancel_token(&first, &conn).await;
    let second_token = manager.create_cancel_token(&second, &conn).await;
    assert!(!first_token.is_cancelled());
    assert!(!second_token.is_cancelled());

    // 只取消第一个请求
    assert!(manager.cancel_request(&first).await);
    assert!(first_token.is_cancelled(), "第一个请求必须能被取消");
    assert!(
        !second_token.is_cancelled(),
        "取消第一个请求不得波及第二个（旧实现会覆盖令牌，前一个反而停不下来）"
    );
}

/// 按连接取消只命中该连接自己的请求，不波及别的连接。
#[tokio::test]
async fn cancel_connection_only_hits_its_own_requests() {
    let manager = ConnectionManager::new();
    let conn_a = "conn-a".to_string();
    let conn_b = "conn-b".to_string();

    let a1 = manager.new_request_id(&conn_a);
    let a2 = manager.new_request_id(&conn_a);
    let b1 = manager.new_request_id(&conn_b);

    let a1_token = manager.create_cancel_token(&a1, &conn_a).await;
    let a2_token = manager.create_cancel_token(&a2, &conn_a).await;
    let b1_token = manager.create_cancel_token(&b1, &conn_b).await;

    let cancelled = manager.cancel_query(&conn_a).await;
    assert_eq!(cancelled, 2, "conn-a 上两个活动请求都应被取消");
    assert!(a1_token.is_cancelled());
    assert!(a2_token.is_cancelled());
    assert!(!b1_token.is_cancelled(), "conn-b 上的请求不得被误杀");
}

/// 连点两次取消是幂等的：第二次仍能命中（返回 true），不会互相抵消。
#[tokio::test]
async fn cancel_twice_is_idempotent() {
    let manager = ConnectionManager::new();
    let conn = "conn-a".to_string();
    let request = manager.new_request_id(&conn);
    let token = manager.create_cancel_token(&request, &conn).await;

    assert!(manager.cancel_request(&request).await);
    assert!(manager.cancel_request(&request).await, "第二次点击仍应命中");
    assert!(token.is_cancelled());
}

/// 请求结束时只删自己的令牌，同连接上其他请求的仍可取消。
#[tokio::test]
async fn remove_only_removes_own_entry() {
    let manager = ConnectionManager::new();
    let conn = "conn-a".to_string();

    let first = manager.new_request_id(&conn);
    let second = manager.new_request_id(&conn);
    let first_token = manager.create_cancel_token(&first, &conn).await;
    let second_token = manager.create_cancel_token(&second, &conn).await;

    manager.remove_cancel_token(&first).await;
    assert!(
        !manager.cancel_request(&first).await,
        "已结束的请求不该还能命中"
    );
    assert!(
        manager.cancel_request(&second).await,
        "并发的第二个请求必须仍然有效"
    );
    assert!(!first_token.is_cancelled(), "删登记不等于取消");
    assert!(second_token.is_cancelled());
}

/// 连接关闭时清掉挂在该连接上的全部令牌（不留悬空入口）。
#[tokio::test]
async fn connection_teardown_clears_its_tokens() {
    let manager = ConnectionManager::new();
    let conn_a = "conn-a".to_string();
    let conn_b = "conn-b".to_string();
    let a1 = manager.new_request_id(&conn_a);
    let b1 = manager.new_request_id(&conn_b);
    manager.create_cancel_token(&a1, &conn_a).await;
    let b1_token = manager.create_cancel_token(&b1, &conn_b).await;

    manager.remove_cancel_tokens_for_connection(&conn_a).await;

    assert!(
        !manager.cancel_request(&a1).await,
        "conn-a 的令牌必须已清除"
    );
    assert!(manager.cancel_request(&b1).await, "conn-b 的令牌必须保留");
    assert!(b1_token.is_cancelled());
}
