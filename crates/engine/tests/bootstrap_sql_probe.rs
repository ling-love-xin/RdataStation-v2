//! 刀 14 端到端探针：Bootstrap SQL 必须**真的执行**，而且失败要吵。
//!
//! 用户口径（2026-12-08）：这一项要么真释放、要么不发布，不做假开关。所以这里不能在模型层
//! 「把值存下来」就收工，要在真库上证明四件事（全部落在临时 SQLite 文件上）：
//!
//! 1. **真的执行**：`PRAGMA journal_mode = WAL` 之后，再从池里任意取一条连接读
//!    `PRAGMA journal_mode`，必须回 `wal`（写进库文件头，所以不受连接池调度影响——
//!    而 `busy_timeout` 这类纯连接级参数会被池换连接，不能当证据）；
//! 2. **白名单是硬的**：`CREATE TABLE ...` 这类自由 SQL 直接被拒，错误里点明第几条；
//! 3. **未勾「忽略 SQL 错误」时失败即失败**：第二条写坏 → 整次初始化 `Err`，且错误指到第 2 条；
//! 4. **勾了就不阻断**：同样的坏语句，`Ok(2)` 返回。
//!
//! 为什么用 SQLite：它是本仓唯一无需外部服务的真驱动，且 `PRAGMA` 的可读回值让
//! "有没有真的执行"变成一次可断言的事实。

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rds_engine::AutoDriverRegistrar;
use rds_engine::connection_manager::ConnectionManager;
use rds_engine::driver::traits::DynDatabase;
use rds_engine::services::session_init::{apply_bootstrap, bootstrap_statements};

/// 读 `PRAGMA journal_mode` 的文本值（native 驱动只会填 `batches`，必须走 `to_rows()`）。
async fn journal_mode(db: &DynDatabase) -> Option<String> {
    let result = db.query("PRAGMA journal_mode").await.ok()?;
    result
        .to_rows()
        .first()
        .and_then(|row| row.first())
        .and_then(|value| value.as_text())
}

fn opts(sql: &str) -> String {
    serde_json::json!({"session": {"bootstrap_sql": sql}}).to_string()
}

fn opts_ignore(sql: &str) -> String {
    serde_json::json!({"session": {"bootstrap_sql": sql, "bootstrap_ignore_errors": true}})
        .to_string()
}

/// 薄包装：探针里到处是「临时构造的 JSON 字符串 → 借用」，直接写会满地 `Some(&s.as_str())`。
async fn apply(db: &DynDatabase, advanced: Option<String>) -> Result<usize, String> {
    apply_bootstrap(db, advanced.as_deref()).await
}

async fn run(db: &DynDatabase) {
    // ---- ① 真的执行 ----
    let before = journal_mode(db).await;
    let applied = apply(db, Some(opts("PRAGMA journal_mode = WAL")))
        .await
        .expect("合法的会话设置语句不该失败");
    assert_eq!(applied, 1, "只有一条语句，应报告执行 1 条");
    let after = journal_mode(db).await;
    assert_eq!(
        after.as_deref(),
        Some("wal"),
        "Bootstrap 没真的执行：journal_mode 从 {before:?} 没变成 wal（这属于假释放）"
    );
    eprintln!("① PRAGMA journal_mode {before:?} → {after:?}（真的执行了）");

    // ---- ② 白名单是硬的（配置错误，勾了忽略也拦） ----
    let err = apply(
        db,
        Some(opts("CREATE TABLE boot_should_not_exist (id INT)")),
    )
    .await
    .expect_err("自由 SQL 必须被白名单拦下");
    assert!(
        err.contains("第 1 条") && err.contains("只允许会话设置类语句"),
        "错误要指出第几条与允许范围：{err}"
    );
    let err_ignored = apply(
        db,
        Some(opts_ignore("CREATE TABLE boot_should_not_exist (id INT)")),
    )
    .await
    .expect_err("白名单违规不受「忽略 SQL 错误」影响");
    assert!(
        err_ignored.contains("只允许会话设置类语句"),
        "{err_ignored}"
    );
    eprintln!("② 白名单拦住自由 SQL（勾忽略也拦）：{err}");

    // ---- ③ 未勾忽略 → 第二条**运行期**失败即整体失败 ----
    // 用 `SET timezone = 'UTC'` 当坏语句：它是白名单内的合法会话设置（PG/MySQL 都认），
    // 只是 SQLite 不认，于是失败发生在**执行**阶段而不是白名单阶段——这样 ③/④ 量的是
    // 「失败是否阻断」，不至于和 ② 的白名单规则混成一件事。
    //
    // 断言口径：`PRAGMA` 是**连接级**状态，而 SQLite 驱动是连接池
    // （`sqlite_pool.rs` 里 pop / replenish），两次 `db.query` 未必落在同一条物理连接上，
    // 所以不拿 pragma 值证明"第一条已生效"，改用**错误指向第 2 条**证明按序执行过。
    let two_step = "PRAGMA journal_mode = WAL; SET timezone = 'UTC'";
    let err = apply(db, Some(opts(two_step)))
        .await
        .expect_err("第二条执行失败时整次初始化应失败");
    assert!(
        err.contains("第 2 条"),
        "错误要指向真正失败的那条（用户会照着改）：{err}"
    );
    eprintln!("③ 第二条运行期失败 → 整体 Err 且带序号：{err}");

    // ---- ④ 勾了忽略 → 只告警，继续 ----
    let applied = apply(db, Some(opts_ignore(two_step)))
        .await
        .expect("勾了「忽略 SQL 错误」时不该整次失败");
    assert_eq!(applied, 2, "两条都算已处理（一条成功、一条被放过）");
    eprintln!("④ 勾忽略 → Ok(2)，坏语句只记 warn");

    // ---- ⑤ 没配 = 什么都不做（查询前 SQL 不会被当 Bootstrap 跑） ----
    assert_eq!(
        apply(db, None).await.expect("无配置"),
        0,
        "没配 Bootstrap 时不该执行任何语句"
    );
    assert!(
        bootstrap_statements(Some(r#"{"session":{"pre_query_sql":"SET a = 1"}}"#))
            .expect("只有查询前 SQL")
            .is_empty(),
        "查询前 SQL 是另一条通道，不能被 Bootstrap 再执行一次"
    );
    eprintln!("⑤ 无配置 / 只有查询前 SQL → 0 条");
}

#[test]
fn bootstrap_sql_executes_once_per_connect_and_fails_loudly() {
    // 驱动注册是全局一次性动作：在 runtime 外做（应用启动时也这么做）
    AutoDriverRegistrar::register_builtin_drivers();

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let db_path = std::env::temp_dir().join(format!("rds-bootstrap-{stamp}.db"));
    let _ = std::fs::remove_file(&db_path);

    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let manager = Arc::new(ConnectionManager::new());

    let (conn_id, db) = runtime.block_on(async {
        let mut config = rds_engine::DriverConnectionConfig::new("sqlite");
        config.name = Some("Bootstrap SQL 探针".to_string());
        config.file_path = Some(db_path.to_string_lossy().to_string());
        manager
            .create_connection_with_registry(config)
            .await
            .expect("SQLite 建连")
    });

    // 60s 硬超时：这类用例挂住的形态是「安静地等锁」，没有超时会把测试进程吊死。
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.block_on(async {
            match tokio::time::timeout(std::time::Duration::from_secs(60), run(&db)).await {
                Ok(()) => {}
                Err(_) => panic!("60s 未跑完：某一步卡死"),
            }
        });
    }));

    runtime.block_on(async {
        manager.close_connection(&conn_id).await;
    });
    let _ = std::fs::remove_file(&db_path);
    if let Err(payload) = outcome {
        std::panic::resume_unwind(payload);
    }
}
