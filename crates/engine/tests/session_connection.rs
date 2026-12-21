//! K11b-1 探针：**会话独占连接**（真实端点；未设置环境变量则跳过）
//!
//! ## 为什么需要这个探针
//!
//! K11b-1 让「一个编辑器会话 = 一条独立物理连接」（对齐 DBeaver
//! `SQLEditorUtils.isOpenSeparateConnection` 的 DEFAULT 分支）。这件事**不能靠读代码
//! 判定**：驱动层里池、单连接锁、族回退都可能让"以为独占、其实共享"。必须拿真端点验。
//!
//! ## 判据两组
//!
//! 1. **结构**：同库两个会话拿到的句柄
//!    - 网络型库（PG / MySQL）→ **不是同一条**（`Arc::ptr_eq` = false）；
//!    - 嵌入式库（SQLite / DuckDB）→ **是同一条**（共享，DBeaver 的 `driver.isEmbedded()`
//!      同策），且会话上**不缓存**句柄（`Session::conn()` = None）。
//! 2. **语义**（只对网络型库）：会话 A 建的**临时表**在会话 B 里**看不见**。
//!    `Arc::ptr_eq` 只是结构证据；临时表只属于创建它的连接，这才是"独占"的真凭据。
//!
//! ## 不改动用户数据
//!
//! 只建**临时表**（连接一断就没），连接移除后什么都不留。文件型库只做结构判定、不写任何东西。
//!
//! ## 运行方式
//!
//! ```sh
//! # PowerShell（凭据只从环境变量读，不写进仓库）
//! $env:RDS_TEST_PG_URL="postgres://postgres:postgresql@192.168.3.138:5432/postgres"
//! $env:RDS_TEST_MYSQL_URL="mysql://root:root@192.168.3.138:3306/mysql"
//! $env:RDS_TEST_SQLITE_PATH="D:\FossilT\T.fossil"
//! $env:RDS_TEST_DUCKDB_PATH="D:\data\123"
//! cargo test -p rds-engine --test session_connection -j 2 -- --nocapture --test-threads=1
//! ```

use std::sync::Arc;

use rds_engine::connection_manager::ConnectionManager;
use rds_engine::services::sql_service::{SqlExecuteOptions, SqlService};
use rds_engine::{AutoDriverRegistrar, DriverConnectionConfig};

/// 执行选项：关缓存/关历史（探针不污染），**带会话归属**时走会话独占连接
fn opts(session_id: Option<&str>) -> SqlExecuteOptions {
    SqlExecuteOptions {
        channel: None,
        record_history: false,
        use_transaction: false,
        timeout_ms: Some(15_000),
        use_cache: false,
        schema: None,
        lineage: None,
        dml_confirmed: false,
        fetch_all: false,
        after_row: None,
        session_id: session_id.map(str::to_string),
        fetch_budget: None,
        fetch_resume_at: None,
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

/// `exclusive = true`：网络型库（期望独占）；`false`：嵌入式（期望回落共享）
async fn probe(
    driver: &str,
    url_override: Option<String>,
    file_path: Option<String>,
    exclusive: bool,
) {
    let manager = Arc::new(ConnectionManager::new());

    let mut config = DriverConnectionConfig::new(driver);
    config.name = Some(format!("K11b-1 探针（{driver}）"));
    config.url_override = url_override;
    config.file_path = file_path;

    let (conn_id, _db) = match manager.create_connection_with_registry(config).await {
        Ok(pair) => pair,
        Err(err) => {
            panic!("{driver}：建连失败 —— {err}");
        }
    };
    eprintln!("➡️  {driver}：已连接（conn_id = {conn_id}）");

    // 两个编辑器会话挂在**同一条**连接上（同库两个 tab 的常态）
    let a_id = "doc:k11b-a";
    let b_id = "doc:k11b-b";
    manager.open_session(&conn_id, a_id);
    manager.open_session(&conn_id, b_id);

    // ① 会话挂的不是这条连接 → 如实回 None（分析通道那条路径靠它别在源库上跑分析语句）
    match manager.ensure_session_connection("conn:not-mine", a_id).await {
        Ok(None) => eprintln!("   ✅ 会话不属于该连接时回 None（不换连接）"),
        Ok(Some(_)) => panic!("{driver}：会话与连接不匹配时不该拿到连接（实得 Some）"),
        Err(err) => panic!("{driver}：会话与连接不匹配时应回 Ok(None)，实得错误 {err}"),
    }
    // ② 没登记的会话 → 如实报错，不静默回退共享连接
    if manager
        .ensure_session_connection(&conn_id, "doc:never-opened")
        .await
        .is_ok()
    {
        panic!("{driver}：未登记的会话不该拿到连接");
    }
    eprintln!("   ✅ 未登记会话如实报错");

    let a = manager
        .ensure_session_connection(&conn_id, a_id)
        .await
        .expect("会话 A 取连接")
        .expect("会话 A 该拿到连接");
    let b = manager
        .ensure_session_connection(&conn_id, b_id)
        .await
        .expect("会话 B 取连接")
        .expect("会话 B 该拿到连接");

    // ③ 结构判据
    if exclusive {
        if Arc::ptr_eq(&a, &b) {
            panic!("{driver}：两个会话拿到了**同一条**连接（独占没生效）");
        }
        eprintln!("   ✅ 两个会话是两条不同物理连接");

        // 同会话再取一次必须是同一条（不会每次执行都开新连接）
        let a_again = manager
            .ensure_session_connection(&conn_id, a_id)
            .await
            .expect("会话 A 再取")
            .expect("会话 A 再取该拿到连接");
        if !Arc::ptr_eq(&a, &a_again) {
            panic!("{driver}：同一会话取了两次拿到两条连接（会漏连接）");
        }
        eprintln!("   ✅ 同会话重复取回同一条连接");
    } else {
        if !Arc::ptr_eq(&a, &b) {
            panic!("{driver}：嵌入式驱动应回落共享连接，实际开成了两条");
        }
        if manager
            .session_of(a_id)
            .expect("会话 A 在册")
            .conn()
            .is_some()
        {
            panic!("{driver}：嵌入式驱动不该把共享句柄缓存到会话上");
        }
        eprintln!("   ✅ 嵌入式驱动回落共享连接，且会话不缓存句柄");
    }

    // ④ 语义判据（只对网络型库：临时表属于建它的连接）
    if exclusive {
        let service = SqlService::new(manager.clone());
        let create = service
            .execute(
                Some(conn_id.clone()),
                "CREATE TEMPORARY TABLE rds_k11b_sess (id INT)",
                opts(Some(a_id)),
            )
            .await;
        if let Err(err) = create {
            panic!("{driver}：会话 A 建临时表失败 —— {err}");
        }

        let seen_by_a = service
            .execute(
                Some(conn_id.clone()),
                "SELECT COUNT(*) AS n FROM rds_k11b_sess",
                opts(Some(a_id)),
            )
            .await;
        match seen_by_a {
            Ok(result) => eprintln!("   ✅ 会话 A 看得见自己的临时表（计数 {:?}）", first_cell(&result)),
            Err(err) => panic!("{driver}：会话 A 看不见自己的临时表 —— {err}"),
        }

        let seen_by_b = service
            .execute(
                Some(conn_id.clone()),
                "SELECT COUNT(*) AS n FROM rds_k11b_sess",
                opts(Some(b_id)),
            )
            .await;
        match seen_by_b {
            Ok(result) => panic!(
                "{driver}：会话 B 竟看见了会话 A 的临时表（计数 {:?}）—— 连接其实是共享的",
                first_cell(&result)
            ),
            Err(_) => eprintln!("   ✅ 会话 B 看不见会话 A 的临时表（独占成立）"),
        }
    }

    manager.remove_connection(&conn_id).await;
    eprintln!("—— {driver} 会话独占探针结束\n");
}

/// 文件型库（SQLite / DuckDB）走路径，网络型库走 URL
fn run(driver: &str, env_var: &str, exclusive: bool) {
    let Some(value) = std::env::var(env_var).ok().filter(|v| !v.trim().is_empty()) else {
        eprintln!("⏭️  跳过 {driver}：未设置 {env_var}");
        return;
    };

    // 驱动注册是全局一次性动作（应用启动时也会做）
    AutoDriverRegistrar::register_builtin_drivers();

    let is_file_db = matches!(driver, "sqlite" | "duckdb");
    let (url_override, file_path) = if is_file_db {
        (None, Some(value))
    } else {
        (Some(value), None)
    };

    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    runtime.block_on(probe(driver, url_override, file_path, exclusive));
}

#[test]
fn postgres_session_owns_its_connection() {
    run("postgres", "RDS_TEST_PG_URL", true);
}

#[test]
fn mysql_session_owns_its_connection() {
    run("mysql", "RDS_TEST_MYSQL_URL", true);
}

#[test]
fn sqlite_session_shares_connection() {
    run("sqlite", "RDS_TEST_SQLITE_PATH", false);
}

#[test]
fn duckdb_session_shares_connection() {
    run("duckdb", "RDS_TEST_DUCKDB_PATH", false);
}
