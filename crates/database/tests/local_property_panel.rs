//! 端到端：属性面板对**本地两库**（SQLite / DuckDB）的取数。
//!
//! 覆盖的是「源版 DDL」这条路径：两库都有 `SHOW CREATE` 等价物（`sqlite_master.sql` /
//! `duckdb_tables()|duckdb_views().sql`），所以面板上的 DDL 分区标签必须是 `DDL（源版）`，
//! 内容必须是库里的原文。这也顺带验收第 12 刀补上的两个声明（`meta_triggers` /
//! `meta_sequences`）不会把别的分区挤掉。
//!
//! 不需要真机：临时文件即库。跑完删文件。

use std::sync::Arc;

use engine::connection_manager::{ConnectionInfo, ConnectionManager, ConnectionType};
use engine::driver::registry::DriverConnectionConfig;
use engine::driver::{AutoDriverRegistrar, DriverRegistry};
use property::PropertyKind;
use rds_database::metadata_service::MetadataService;
use rds_database::model::{NavSource, PropertyRef};
use rds_database::property_panel::load_properties;

fn section<'a>(
    props: &'a property::ObjectProperties,
    needle: &str,
) -> Option<&'a property::PropertySection> {
    props.sections.iter().find(|s| s.label.contains(needle))
}

async fn panel_case(driver: &str, ddl_needle: &str, ext: &str) {
    AutoDriverRegistrar::auto_register();
    let Some(factory) = DriverRegistry::get(driver) else {
        eprintln!("⏭️  驱动 {driver} 未注册，跳过");
        return;
    };

    let file = std::env::temp_dir().join(format!("rds_prop_{driver}.{ext}"));
    let _ = std::fs::remove_file(&file);
    let url = format!("{driver}://{}", file.display());

    let mut config = DriverConnectionConfig::new(driver);
    config.name = Some("prop-local".to_string());
    config.url_override = Some(url.clone());
    let db = factory.create(config.clone()).await.expect("建连成功");

    let manager = Arc::new(ConnectionManager::new());
    manager
        .add_connection(
            "prop-local".to_string(),
            db,
            ConnectionInfo {
                id: "prop-local".to_string(),
                name: "prop-local".to_string(),
                db_type: driver.to_string(),
                url: String::new(),
                server_version: None,
                connection_type: ConnectionType::Global,
                project_id: None,
                driver_id: Some(driver.to_string()),
                actual_driver_id: Some(driver.to_string()),
                environment_id: None,
                auth_config_id: None,
                auth_method: None,
                network_config_id: None,
                driver_properties: None,
                advanced_options: None,
                description: None,
                created_at: std::time::Instant::now(),
            },
            config,
        )
        .await
        .expect("注册连接");

    {
        let db = manager
            .get_connection(&"prop-local".to_string())
            .await
            .expect("连接还在");
        db.query("CREATE TABLE t (a INTEGER PRIMARY KEY, b TEXT)")
            .await
            .expect("建表");
        db.query("CREATE INDEX i_b ON t (b)").await.expect("建索引");
        db.query("CREATE VIEW v AS SELECT a, b FROM t")
            .await
            .expect("建视图");
    }

    let metadata = MetadataService::new(manager.clone());
    // DuckDB（`1d64417f` 起）一文件一库：catalog 名取自 `duckdb_databases()`（= 文件主干名），
    // 不再是 `main`；元数据层「未指定」用空串，驱动侧落回 `current_database()`。
    // schema 仍是一层真实结构（`main`）。SQLite 没有 schema 概念（两段都留空）。
    let (catalog, schema) = if driver == "duckdb" {
        (None, Some("main"))
    } else {
        (None, None)
    };
    let ref_for = |kind: PropertyKind, name: &str| PropertyRef {
        conn_id: "prop-local".to_string(),
        kind,
        name: name.to_string(),
        catalog: catalog.map(str::to_string),
        schema: schema.map(str::to_string),
        parent: None,
        source: NavSource::Project,
    };

    // ① 表：DDL 必须是源版（两库都有 SHOW CREATE 等价物）
    let table = load_properties(
        &metadata,
        &ref_for(PropertyKind::Table, "t"),
        "prop-local",
        driver,
        Some(driver),
        None,
        None,
    )
    .await
    .expect("面板取数成功");

    let ddl = section(&table, "DDL").expect("表必须有 DDL 分区");
    assert_eq!(
        ddl.availability,
        property::model::Availability::Available,
        "本地库的源版 DDL 不该置灰：{ddl:?}"
    );
    assert!(
        ddl.label.contains("源版"),
        "SQLite/DuckDB 有 SHOW CREATE 等价物，标签必须是 `DDL（源版）`，实际 `{}`",
        ddl.label
    );
    assert!(
        ddl.table
            .rows
            .iter()
            .any(|r| r.iter().any(|c| c.contains(ddl_needle))),
        "源版 DDL 内容要含 `{ddl_needle}`：{:?}",
        ddl.table.rows
    );

    // ② 列 / 索引 / 数据三个核心分区仍在（第 12 刀的声明补齐不该挤掉任何一项）
    let columns = section(&table, "列").expect("表必须有列分区");
    assert_eq!(
        columns.table.rows.len(),
        2,
        "a / b 两列：{:?}",
        columns.table.rows
    );
    let indexes = section(&table, "索引").expect("表必须有索引分区");
    assert!(
        !indexes.table.rows.is_empty(),
        "主键 + i_b 至少一条：{:?}",
        indexes.table.rows
    );
    assert!(section(&table, "数据").is_some(), "表必须有数据页签分区");

    // ③ 视图：源版（`sqlite_master.sql` / `duckdb_views().sql`）
    let view = load_properties(
        &metadata,
        &ref_for(PropertyKind::View, "v"),
        "prop-local",
        driver,
        Some(driver),
        None,
        None,
    )
    .await
    .expect("面板取数成功");
    let view_ddl = section(&view, "DDL").expect("视图必须有 DDL 分区");
    assert!(
        view_ddl
            .table
            .rows
            .iter()
            .any(|r| r.iter().any(|c| c.contains("CREATE VIEW"))),
        "视图源版要含 CREATE VIEW：{:?}",
        view_ddl.table.rows
    );

    drop(manager);
    let _ = std::fs::remove_file(&file);
}

#[tokio::test]
async fn sqlite_panel_shows_source_ddl() {
    panel_case("sqlite", "CREATE TABLE", "db").await;
}

#[tokio::test]
async fn duckdb_panel_shows_source_ddl() {
    panel_case("duckdb", "CREATE TABLE", "duckdb").await;
}
