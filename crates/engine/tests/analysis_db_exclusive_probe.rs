//! 所有权收口真机探针：项目 Manager 与分析实例必须共用一条根连接。
//!
//! 2026-11-26 真机事实：
//! - 同一 DuckDB 文件在进程里只能有一条根连接，第二条即使 `READ_ONLY` 也会
//!   `File is already open ... same PID`；
//! - 因此 `ProjectDatabaseManager` 不再自己打开文件，而是从 `shared::duckdb_root`
//!   取 `USE analytics` 的会话克隆；
//! - 分析实例用同一条根连接，同一实例内跨 schema CTAS 直接成立。
//!
//! 全局分析库（`rds_global`）已于 2026-12-10 退役：全局表资产改由 CAS 里的
//! parquet 承载，`GlobalDatabaseManager` 只剩 SQLite 池，不再参与本探针。

use std::path::PathBuf;

use rds_engine::duckdb::federation::session::{BaseMount, PROJECT_BASE_ALIAS, set_bases};
use rds_engine::persistence::project_db::ProjectDatabaseManager;

fn temp_root(tag: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "rds_ownership_{tag}_{}_{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("临时项目目录");
    root
}

#[tokio::test(flavor = "multi_thread")]
async fn project_manager_and_instance_share_one_root() {
    let root = temp_root("shared");
    let project_db = ProjectDatabaseManager::analysis_db_path(&root);

    // 写模式打开项目：根连接此时挂上 analytics（外加 memory）。
    let project = ProjectDatabaseManager::open(&root, 2)
        .await
        .expect("项目库写模式打开");

    // 分析实例复用同一条根连接，不另开文件。
    let _ = rds_engine::duckdb::instance::drop_instance();
    set_bases(vec![BaseMount {
        alias: PROJECT_BASE_ALIAS.to_string(),
        path: project_db.to_string_lossy().into_owned(),
    }]);
    let instance = rds_engine::duckdb::instance::instance().expect("分析实例应能打开");
    let session = instance.process_session().expect("process 会话");

    // 项目 Manager 的句柄写项目库。
    {
        let handle = project.duckdb_conn().expect("项目写句柄");
        let guard = handle.acquire().await.expect("项目句柄");
        let mut slot = guard.lock().await;
        let conn = slot.as_mut().expect("项目连接");
        conn.execute_batch("CREATE TABLE analytics.owner_probe AS SELECT 1 AS id")
            .expect("项目句柄写项目库");
    }

    // 实例看得到项目表，并能同实例内跨 schema CTAS（memory 落临时表）。
    let result = session
        .run("SELECT count(*) AS n FROM analytics.owner_probe")
        .expect("实例读项目表");
    assert_eq!(result.to_rows()[0][0].to_string(), "1");
    session
        .run("CREATE TABLE memory.owner_copy AS SELECT * FROM analytics.owner_probe")
        .expect("同实例跨 schema CTAS");
    let result = session
        .run("SELECT count(*) AS n FROM memory.owner_copy")
        .expect("读跨库副本");
    assert_eq!(result.to_rows()[0][0].to_string(), "1");

    drop(session);
    let _ = rds_engine::duckdb::instance::drop_instance();
    set_bases(Vec::new());
    drop(project);
    shared::duckdb_root::reset();
    let _ = std::fs::remove_dir_all(&root);
}
