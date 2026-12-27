//! 刀 13 端到端探针：「查询前 SQL」必须真的执行，而且失败要吵。
//!
//! 用户口径（2026-12-08）：**必须真正释放**这一项，不做假开关。所以这里不能在
//! 模型层「把值存下来」就收工——要证明三件事，全部落在临时 SQLite 文件上：
//!
//! 1. **每条语句前都跑**：把 `pre_query_sql` 设成 `INSERT INTO pre_log VALUES (1)`，
//!    连跑两条 SELECT，`pre_log` 里就该有 2 行（跑一次 = 2 行的实现是错的）；
//! 2. **失败不静默**：前置语句写错表名时，用户那条 SQL 不能假装成功——必须报错，
//!    且错误里点明来自「查询前 SQL」（否则用户会去查自己那条语句）；
//! 3. **清空即不注入**：把配置改回空，同样的语句应正常跑（不是残留上一份）。
//!
//! 与 `cache_correctness.rs` 同构：`#[test]` + 自建 runtime，驱动注册在 runtime 外做
//! （全局一次性动作，放在里面会和运行时互相等待）。

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rds_engine::connection_manager::ConnectionManager;
use rds_engine::services::sql_service::{SqlExecuteOptions, SqlService};
use rds_engine::{AutoDriverRegistrar, DriverConnectionConfig};

/// 执行选项：关事务、关历史（探针不写库）；缓存开关按需给。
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
        // 探针无编辑器归属：走共享连接
        session_id: None,
        fetch_budget: None,
        fetch_resume_at: None,
        // 探针不带参数：走拼好的文本原样下发那条老路径
        params: None,
    }
}

/// 首行首列（native 驱动只填 `batches`，必须走 `to_rows()`）
fn first_cell(result: &rds_engine::services::sql_service::SqlExecuteResult) -> Option<i64> {
    result
        .result
        .to_rows()
        .first()
        .and_then(|row| row.first())
        .and_then(|value| value.as_int())
}

/// 用 `advanced_options_json` 直接顶掉连接的 advanced_options（模拟「保存过配置」）。
async fn set_pre_query(manager: &ConnectionManager, conn_id: &str, session_json: Option<&str>) {
    let key = conn_id.to_string();
    let mut info = manager
        .get_connection_info(&key)
        .await
        .unwrap_or_else(|| panic!("连接 {conn_id} 的信息不存在"));
    info.advanced_options = session_json.map(|s| s.to_string());
    manager
        .update_connection_info(&key, info)
        .await
        .expect("写入连接信息");
}

async fn run(conn_id: &str, service: &SqlService, manager: &Arc<ConnectionManager>) {
    let conn = Some(conn_id.to_string());

    // 准备：日志表（此时还没配查询前 SQL，建表本身不该受它影响）
    service
        .execute(conn.clone(), "CREATE TABLE pre_log (id INT)", opts(false))
        .await
        .expect("建日志表");

    // ---- ① 每条语句前都跑 ----
    set_pre_query(
        manager,
        conn_id,
        Some(r#"{"session":{"pre_query_sql":"INSERT INTO pre_log (id) VALUES (1)"}}"#),
    )
    .await;

    for sql in ["SELECT 1 AS a", "SELECT 2 AS a"] {
        service
            .execute(conn.clone(), sql, opts(false))
            .await
            .unwrap_or_else(|err| panic!("`{sql}` 失败：{err}"));
    }
    let counted = service
        .execute(
            conn.clone(),
            "SELECT COUNT(*) AS n FROM pre_log",
            opts(false),
        )
        .await
        .expect("数日志");
    assert_eq!(
        first_cell(&counted),
        Some(3),
        "两条查询 + 这条 COUNT 自己 → 查询前 SQL 应执行 3 次；\
         返回 1 说明只在第一次（或建连时）跑过，返回 2 说明这条 COUNT 没跑"
    );
    eprintln!("① 两条查询 + COUNT 自身 → pre_log = 3 行（每条语句前都跑，含这条计数语句）");

    // ---- ② 失败不静默 ----
    set_pre_query(
        manager,
        conn_id,
        Some(r#"{"session":{"pre_query_sql":"INSERT INTO no_such_table (id) VALUES (1)"}}"#),
    )
    .await;
    let err = service
        .execute(conn.clone(), "SELECT 3 AS a", opts(false))
        .await
        .expect_err("查询前 SQL 写错表名时，本次查询必须失败（不能静默跳过）");
    let text = err.to_string();
    assert!(
        text.contains("查询前 SQL"),
        "错误里必须点明来源，否则用户会去查自己那条语句：{text}"
    );
    assert!(
        text.contains("no_such_table"),
        "错误里要带上真正失败的那句：{text}"
    );
    eprintln!("② 前置语句失败 → 本次查询失败并点明来源：{text}");

    // ---- ③ 清空即不注入 ----
    set_pre_query(manager, conn_id, None).await;
    service
        .execute(conn.clone(), "SELECT 4 AS a", opts(false))
        .await
        .expect("清空查询前 SQL 后应完全正常");
    let after_clear = service
        .execute(
            conn.clone(),
            "SELECT COUNT(*) AS n FROM pre_log",
            opts(false),
        )
        .await
        .expect("数日志");
    assert_eq!(
        first_cell(&after_clear),
        Some(3),
        "清空后不该再往 pre_log 里写（写进去 = 旧配置残留）；\
         失败那次也没写，所以仍是 3"
    );
    eprintln!("③ 清空后不再注入（pre_log 仍是 3 行）");

    // ---- ④ 有查询前 SQL 时不吃结果缓存 ----
    // 这是「假释放」最容易漏的一处：缓存命中会**直接返回**，前置语句根本没机会跑。
    // 打开 `use_cache` 连跑同一条 COUNT：第二次若命中缓存就不会再插入，
    // 计数会与第一次相同——所以"第二次比第一次多 1"正好证明缓存被让位了。
    set_pre_query(
        manager,
        conn_id,
        Some(r#"{"session":{"pre_query_sql":"INSERT INTO pre_log (id) VALUES (1)"}}"#),
    )
    .await;
    let count_sql = "SELECT COUNT(*) AS n FROM pre_log";
    let first = service
        .execute(conn.clone(), count_sql, opts(true))
        .await
        .expect("带缓存开关的首次计数");
    let second = service
        .execute(conn.clone(), count_sql, opts(true))
        .await
        .expect("带缓存开关的第二次计数");
    let (a, b) = (first_cell(&first), first_cell(&second));
    assert_eq!(
        b,
        a.map(|n| n + 1),
        "第二次计数必须比第一次多 1：相等说明命中了缓存、查询前 SQL 被跳过（假释放）；\
         a={a:?} b={b:?}"
    );
    eprintln!("④ 开缓存后仍每次执行前置语句（{a:?} → {b:?}）");
}

#[test]
fn pre_query_sql_runs_before_every_statement_and_fails_loudly() {
    // 驱动注册是全局一次性动作：在 runtime 外做（应用启动时也这么做）
    AutoDriverRegistrar::register_builtin_drivers();

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let db_path = std::env::temp_dir().join(format!("rds-pre-query-{stamp}.db"));
    let _ = std::fs::remove_file(&db_path);

    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let manager = Arc::new(ConnectionManager::new());

    let (conn_id, service) = runtime.block_on(async {
        let mut config = DriverConnectionConfig::new("sqlite");
        config.name = Some("查询前 SQL 探针".to_string());
        config.file_path = Some(db_path.to_string_lossy().to_string());

        let (conn_id, _db) = manager
            .create_connection_with_registry(config)
            .await
            .expect("SQLite 建连");
        let service = SqlService::new(manager.clone());
        (conn_id, service)
    });

    // 60s 硬超时：这类用例挂住的形态是「安静地等锁」，没有超时会把测试进程吊死。
    let manager_for_run = manager.clone();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.block_on(async {
            match tokio::time::timeout(
                std::time::Duration::from_secs(60),
                run(&conn_id, &service, &manager_for_run),
            )
            .await
            {
                Ok(()) => {}
                Err(_) => panic!("60s 未跑完：某一步卡死"),
            }
        });
    }));

    let _ = std::fs::remove_file(&db_path);
    if let Err(payload) = outcome {
        std::panic::resume_unwind(payload);
    }
}
