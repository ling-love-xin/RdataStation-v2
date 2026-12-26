//! 数据对象面板「表段」的数据源：项目库被根连接独占时，清单还读不读得到。
//!
//! 背景（2026-12-10 实测）：面板原先用 `analysis_tables_of` 自己 `Connection::open`
//! （只读）读 `{项目}/.RSmeta/analytics.duckdb`。但文件由 `shared::duckdb_root` 的进程根
//! 连接独占，第二条连接必报「另一个程序正在使用此文件」，而失败被吞成空清单 →
//! 表段恒空、每个表型资产被判「分析库里的表已不在」。
//!
//! 本用例把顺序照原样走一遍：项目以写模式打开（根连接持有文件）→ 建表 →
//! `ProjectDatabaseManager::list_analysis_tables` 必须读得到；
//! 顺带钉住「第二条连接确实开不出来」，免得有人又去 open 一条。

use std::path::PathBuf;

use engine::persistence::project_db::ProjectDatabaseManager;

fn temp_root(tag: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "rds_do_tables_{tag}_{}_{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("临时项目目录");
    root
}

#[tokio::test(flavor = "multi_thread")]
async fn tables_are_listed_through_the_project_handle_not_a_second_connection() {
    let root = temp_root("list");
    let manager = ProjectDatabaseManager::open(&root, 2)
        .await
        .expect("打开项目库（写模式，根连接持有文件）");

    // 项目自建表 + 归档 schema 各一张：两个 schema 都要列出来（漏 rds_archive 会让资产误判失效）
    {
        let handle = manager.duckdb_conn().expect("项目写句柄");
        let guard = handle.acquire().await.expect("句柄");
        let mut slot = guard.lock().await;
        let conn = slot.as_mut().expect("连接");
        conn.execute_batch(
            "CREATE TABLE analytics.项目自建(id INTEGER);\
             CREATE SCHEMA IF NOT EXISTS analytics.rds_archive;\
             CREATE TABLE analytics.rds_archive.arc_快照(id INTEGER);\
             CREATE TABLE memory.tmp_q_不该被列(id INTEGER);",
        )
        .expect("建表");
    }

    let tables = ProjectDatabaseManager::list_analysis_tables(&root).expect("清单要读得到");
    assert!(
        tables.iter().any(|name| name == "项目自建"),
        "项目自建表必须在清单里：{tables:?}"
    );
    assert!(
        tables.iter().any(|name| name == "arc_快照"),
        "归档 schema 的表也要在：{tables:?}"
    );
    assert!(
        !tables.iter().any(|name| name == "tmp_q_不该被列"),
        "临时表在 memory 里，不属于项目库：{tables:?}"
    );

    let objects =
        ProjectDatabaseManager::list_analysis_objects(&root).expect("带 schema 的对象清单要读得到");
    assert!(
        objects.iter().all(|object| object.schema != "rds_internal"),
        "框架内部 schema 不能出现在数据对象清单：{objects:?}"
    );
    assert!(
        objects
            .iter()
            .any(|object| object.schema == "main" && object.name == "项目自建"),
        "main 下的用户表必须保留：{objects:?}"
    );
    assert!(
        objects
            .iter()
            .any(|object| { object.schema == "rds_archive" && object.name == "arc_快照" }),
        "rds_archive 下的资产表必须保留：{objects:?}"
    );
    for framework_table in [
        "schema_version",
        "query_results",
        "analytics",
        "insight_column_snapshots",
        "insight_table_reports",
        "insight_schema_reports",
    ] {
        assert!(
            !objects.iter().any(|object| object.name == framework_table),
            "框架表 {framework_table} 不能出现在用户对象清单：{objects:?}"
        );
    }

    // 顺带钉住根因：别人再 open 一条（哪怕只读）都开不出来
    let db_path = ProjectDatabaseManager::analysis_db_path(&root);
    let read_only = duckdb::Config::default()
        .access_mode(duckdb::AccessMode::ReadOnly)
        .and_then(|config| duckdb::Connection::open_with_flags(&db_path, config));
    assert!(
        read_only.is_err(),
        "根连接持有文件时，第二条只读连接必须失败（这就是原来表段为空的原因）"
    );

    drop(manager);
    shared::duckdb_root::reset();
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_without_analytics_db_reports_no_tables_and_creates_nothing() {
    let root = temp_root("fresh");
    let db_path = ProjectDatabaseManager::analysis_db_path(&root);
    assert!(!db_path.exists(), "前置：还没有分析库");

    let tables = ProjectDatabaseManager::list_analysis_tables(&root).expect("缺文件不算错误");
    assert!(tables.is_empty(), "没有库就没有表：{tables:?}");
    assert!(!db_path.exists(), "读清单不该把项目分析库创建出来");

    let _ = std::fs::remove_dir_all(&root);
}
