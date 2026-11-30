//! A3a 回归：PG 取消必须是**真取消**。
//!
//! A2 之前四个驱动的"取消"都只是 `select!` 放弃等待，服务端语句照跑。A3 给 PG 接了
//! `CancelToken`：它带着建连时服务端分配的 backend pid + secret key，取消时用独立短连接
//! 发 CancelRequest，服务端据此中断语句。
//!
//! 这条测试同时验证两件事：
//! 1. 客户端在远小于语句耗时的窗口内返回（不是等 `pg_sleep` 跑完）；
//! 2. 服务端 `pg_stat_activity` 里那条语句**确实消失**（不是"客户端不等了，服务端还在跑"）。
//!
//! 需要真机 PG：设置 `RDS_TEST_PG_URL`。未设置时跳过（不制造假红）。

use std::time::{Duration, Instant};

use rds_driver::native::postgres_native::PostgresNativeDatabase;
use rds_driver::traits::Database;
use tokio_util::sync::CancellationToken;

const SLEEP_SECONDS: u64 = 10;

fn url() -> Option<String> {
    std::env::var("RDS_TEST_PG_URL").ok()
}

async fn connect(url: &str) -> Option<PostgresNativeDatabase> {
    match PostgresNativeDatabase::new(url).await {
        Ok(db) => Some(db),
        Err(e) => {
            eprintln!("跳过：RDS_TEST_PG_URL 连接失败：{e}");
            None
        }
    }
}

/// 观察用独立连接：查服务端还有没有在跑 `pg_sleep`。
///
/// 必须排除 `pg_stat_activity` 自身：这条观察 SQL 的文本里也含 `pg_sleep`，
/// 不排除的话它会把自己算成"仍在执行"，测试永远失败（第一版就踩了这个坑）。
async fn sleeping_queries(url: &str) -> Option<u64> {
    let observer = PostgresNativeDatabase::new(url).await.ok()?;
    let result = observer
        .query(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE state = 'active' \
               AND query LIKE '%pg_sleep%' \
               AND query NOT LIKE '%pg_stat_activity%'",
        )
        .await
        .ok()?;
    let rows = result.to_rows();
    rows.first()
        .and_then(|r| r.first())
        .and_then(|v| v.to_string().parse::<u64>().ok())
}

#[tokio::test]
async fn cancel_really_stops_the_statement_on_the_server() {
    let Some(url) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let Some(db) = connect(&url).await else {
        return;
    };

    let token = CancellationToken::new();
    let trigger = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        trigger.cancel();
    });

    let started = Instant::now();
    let result = db
        .query_with_cancel(&format!("SELECT pg_sleep({SLEEP_SECONDS})"), token)
        .await;
    let elapsed = started.elapsed();

    assert!(
        result.is_err(),
        "取消必须返回错误（不能把 pg_sleep 的结果当成正常结果）"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "取消后必须在 5s 内返回，实际 {:?}（若接近 {}s 说明只是放弃等待）",
        elapsed,
        SLEEP_SECONDS
    );

    // 服务端确认：给服务端一点时间处理 CancelRequest，然后轮询到"没有在跑的 pg_sleep"。
    let mut gone = false;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if let Some(0) = sleeping_queries(&url).await {
            gone = true;
            break;
        }
    }
    assert!(
        gone,
        "客户端返回了，但服务端仍在执行 pg_sleep —— 这是放弃等待，不是真取消"
    );
}
