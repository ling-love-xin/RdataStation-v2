//! A6 回归：查询缓存不得把「别处的数据」当成本次查询的答案。
//!
//! 三条独立缺陷，全部落在临时 SQLite 文件上（无需外部服务）：
//!
//! 1. **写后不失效**：原来写语句既不走缓存也不清缓存，于是 `INSERT` 之后
//!    同一条 `SELECT COUNT(*)` 会命中写之前的旧结果 —— 用户看到的是陈旧数据。
//! 2. **事务内的读被缓存**：会话里已有事务时（`use_transaction=false`，但连接上
//!    挂着事务对象），原实现只看 `options.use_transaction`，于是把**未提交快照**
//!    写进缓存，事务外再查就命中了脏数据。
//! 3. **键不含 schema**：同一连接 `USE db` / `SET search_path` 之后，未限定表名的
//!    同一条 SQL 会命中切库前的结果（跨库串数据）。这条在 `query_cache` 的单测里
//!    用键本身验证（SQLite 没有 schema 上下文，端到端造不出来）。
//!
//! 用 `#[test]` + 自建 runtime（与 `transaction_affinity.rs` 探针同构）：
//! 驱动注册是全局一次性动作，放在 runtime **外**做，避免与运行时互相等待。

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rds_engine::connection_manager::ConnectionManager;
use rds_engine::services::sql_service::{SqlExecuteOptions, SqlService};
use rds_engine::{AutoDriverRegistrar, DriverConnectionConfig};
use shared::models::QueryResult;

/// 执行选项：缓存开关显式给，其余按默认
fn opts(use_cache: bool) -> SqlExecuteOptions {
    SqlExecuteOptions {
        record_history: false,
        use_transaction: false,
        timeout_ms: Some(15_000),
        use_cache,
        schema: None,
        channel: None,
        lineage: None,
        dml_confirmed: false,
        fetch_all: false,
        after_row: None,
        // 探针无编辑器归属：走共享连接（缓存键仍按连接 + schema）
        session_id: None,
        fetch_budget: None,
        fetch_resume_at: None,
        // 探针不带参数：走拼好的文本原样下发那条老路径
        params: None,
    }
}

/// 取结果集首行首列
///
/// 走 `to_rows()` / `as_int()`（由 Arrow `batches` 派生），**不用 `rows` 字段**：
/// native 驱动只填 `batches`。
fn count_cell(result: &QueryResult) -> Option<i64> {
    result
        .to_rows()
        .first()
        .and_then(|row| row.first())
        .and_then(|value| value.as_int())
}

async fn run(conn_id: &String, service: SqlService, manager: Arc<ConnectionManager>) {
    let count_sql = "SELECT COUNT(*) AS n FROM a6_t";

    // 准备：表 + 1 行
    for sql in [
        "CREATE TABLE a6_t (id INT)",
        "INSERT INTO a6_t (id) VALUES (1)",
    ] {
        service
            .execute(Some(conn_id.to_string()), sql, opts(false))
            .await
            .unwrap_or_else(|err| panic!("`{sql}` 失败：{err}"));
    }
    eprintln!("① 准备完成（1 行）");

    // ---- 缺陷 1：写后不失效 ----
    let first = service
        .query(Some(conn_id.to_string()), count_sql)
        .await
        .expect("首次计数");
    assert_eq!(count_cell(&first), Some(1), "准备阶段应只有 1 行");
    eprintln!("② 首次计数 = 1（已进缓存）");

    service
        .execute(
            Some(conn_id.to_string()),
            "INSERT INTO a6_t (id) VALUES (2)",
            opts(false),
        )
        .await
        .expect("写入第 2 行");
    eprintln!("③ 已写入第 2 行");

    let after_write = service
        .query(Some(conn_id.to_string()), count_sql)
        .await
        .expect("写后计数");
    assert_eq!(
        count_cell(&after_write),
        Some(2),
        "写之后的同一条 SELECT 必须看到新数据；返回 1 = 命中了写之前的旧缓存"
    );
    eprintln!("④ 写后计数 = 2（缓存已失效）");

    // ---- 缺陷 2：事务内的读不许进缓存 ----
    let status = service
        .begin_transaction(Some(conn_id.to_string()))
        .await
        .expect("开事务");
    assert!(status.is_in_transaction, "事务应已开启");
    eprintln!("⑤ 事务已开启");

    service
        .execute(
            Some(conn_id.to_string()),
            "INSERT INTO a6_t (id) VALUES (3)",
            opts(false),
        )
        .await
        .expect("事务内写入第 3 行");
    eprintln!("⑥ 事务内已写入第 3 行");

    let in_tx = service
        .query(Some(conn_id.to_string()), count_sql)
        .await
        .expect("事务内计数");
    assert_eq!(count_cell(&in_tx), Some(3), "事务内应看到自己未提交的写入");
    eprintln!("⑦ 事务内计数 = 3");

    service
        .rollback_transaction(Some(conn_id.to_string()))
        .await
        .expect("回滚");
    eprintln!("⑧ 已回滚");

    let after_rollback = service
        .query(Some(conn_id.to_string()), count_sql)
        .await
        .expect("回滚后计数");
    assert_eq!(
        count_cell(&after_rollback),
        Some(2),
        "回滚后必须是 2：既不是事务内的 3（说明事务内的结果被缓存了），也不是 1（旧缓存没清）"
    );
    eprintln!("⑨ 回滚后计数 = 2（事务内的结果没有泄漏）");

    manager.remove_connection(conn_id).await;
}

#[test]
fn cache_is_never_stale_after_writes_and_never_leaks_out_of_transactions() {
    // 驱动注册是全局一次性动作：在 runtime 外做（应用启动时也是这么做的）
    AutoDriverRegistrar::register_builtin_drivers();

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let db_path = std::env::temp_dir().join(format!("rds-cache-a6-{stamp}.db"));
    let _ = std::fs::remove_file(&db_path);

    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let manager = Arc::new(ConnectionManager::new());

    let (conn_id, service) = runtime.block_on(async {
        let mut config = DriverConnectionConfig::new("sqlite");
        config.name = Some("A6 缓存正确性".to_string());
        config.file_path = Some(db_path.to_string_lossy().to_string());

        let (conn_id, _db) = manager
            .create_connection_with_registry(config)
            .await
            .expect("SQLite 建连");
        eprintln!("⓿ 已连接（conn_id = {conn_id}）");
        let service = SqlService::new(manager.clone());
        (conn_id, service)
    });

    // 60s 硬超时：这类用例的死锁形态是「安静地等一把排他锁」，
    // 没有超时就会把测试进程挂到天荒地老（本机已经踩过一次）。
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.block_on(async {
            match tokio::time::timeout(
                std::time::Duration::from_secs(60),
                run(&conn_id, service, manager.clone()),
            )
            .await
            {
                Ok(()) => {}
                Err(_) => panic!("60s 未跑完：某一步卡死（最可能是事务态下 ping / 等排他锁）"),
            }
        });
    }));

    let _ = std::fs::remove_file(&db_path);
    if let Err(payload) = outcome {
        std::panic::resume_unwind(payload);
    }
}
