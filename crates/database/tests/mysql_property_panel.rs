//! 端到端：属性面板对真机 MySQL 的取数（表 → 源版 DDL（`SHOW CREATE TABLE`）/ 索引 / 约束，
//! 视图 → SQL 里的 `CREATE … VIEW`）。
//!
//! 与 `pg_property_panel.rs` 成对：PG 是「表走合成、视图走源版」，MySQL 相反方向——
//! 它的 `meta_ddl_source` 是**声明**的（`SHOW CREATE TABLE` 对表与视图都有效），所以表的
//! DDL 标签也该是 `DDL（源版）`。这条把「声明 → 门控 → 标签」的链在真机钉住。
//!
//! MySQL 的 catalog 就是 database（没有 schema 层），所以 `PropertyRef` 给
//! `catalog=Some(db) / schema=None`。
//!
//! 未设 `RDS_TEST_MYSQL_URL` 时跳过。

use std::sync::Arc;

use engine::connection_manager::{ConnectionInfo, ConnectionManager, ConnectionType};
use engine::driver::registry::DriverConnectionConfig;
use engine::driver::{AutoDriverRegistrar, DriverRegistry};
use property::PropertyKind;
use rds_database::metadata_service::MetadataService;
use rds_database::model::{NavSource, PropertyRef};
use rds_database::property_panel::load_properties;

const DB: &str = "rds_prop_my";

fn url() -> Option<String> {
    std::env::var("RDS_TEST_MYSQL_URL").ok()
}

async fn manager_with(url: &str) -> Arc<ConnectionManager> {
    AutoDriverRegistrar::auto_register();
    let factory = DriverRegistry::get("mysql_native").expect("内核必须有 mysql_native");
    let mut config = DriverConnectionConfig::new("mysql_native");
    config.name = Some("my-prop-probe".to_string());
    config.url_override = Some(url.to_string());
    let db = factory.create(config.clone()).await.expect("建连成功");
    let manager = Arc::new(ConnectionManager::new());
    manager
        .add_connection(
            "my-prop-probe".to_string(),
            db,
            ConnectionInfo {
                id: "my-prop-probe".to_string(),
                name: "my-prop-probe".to_string(),
                db_type: "mysql".to_string(),
                url: String::new(),
                server_version: None,
                connection_type: ConnectionType::Global,
                project_id: None,
                driver_id: Some("mysql_native".to_string()),
                actual_driver_id: Some("mysql_native".to_string()),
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
    manager
}

fn ref_for(kind: PropertyKind, name: &str) -> PropertyRef {
    PropertyRef {
        conn_id: "my-prop-probe".to_string(),
        kind,
        name: name.to_string(),
        catalog: Some(DB.to_string()),
        schema: None,
        parent: None,
        source: NavSource::Project,
    }
}

fn section<'a>(
    props: &'a property::ObjectProperties,
    needle: &str,
) -> Option<&'a property::PropertySection> {
    props.sections.iter().find(|s| s.label.contains(needle))
}

#[tokio::test]
async fn mysql_property_panel_reads_real_metadata() {
    let Some(url) = url() else {
        eprintln!("⏭️  未设 RDS_TEST_MYSQL_URL，跳过");
        return;
    };
    let manager = manager_with(&url).await;
    let metadata = MetadataService::new(manager.clone());

    {
        let db = manager
            .get_connection(&"my-prop-probe".to_string())
            .await
            .expect("连接还在");
        db.query(&format!("DROP DATABASE IF EXISTS {DB}"))
            .await
            .expect("清残留 db");
        db.query(&format!("CREATE DATABASE {DB}"))
            .await
            .expect("建 db");
        db.query(&format!(
            "CREATE TABLE {DB}.t (a INT PRIMARY KEY, b VARCHAR(8) NOT NULL)"
        ))
        .await
        .expect("建表");
        db.query(&format!("CREATE INDEX i_b ON {DB}.t (b)"))
            .await
            .expect("建索引");
        db.query(&format!("CREATE VIEW {DB}.v AS SELECT a, b FROM {DB}.t"))
            .await
            .expect("建视图");
    }

    // ① 表：MySQL 有 `SHOW CREATE TABLE`，声明里有 `meta_ddl_source` → 标签必须是源版
    let table = load_properties(
        &metadata,
        &ref_for(PropertyKind::Table, "t"),
        "my-prop-probe",
        "mysql_native",
        Some("mysql"),
        Some("mysql"),
        None,
    )
    .await
    .expect("面板取数成功");

    eprintln!(
        "sections = {:?}",
        table
            .sections
            .iter()
            .map(|s| s.label.clone())
            .collect::<Vec<_>>()
    );

    let ddl = section(&table, "DDL").expect("表必须有 DDL 分区");
    assert_eq!(
        ddl.availability,
        property::model::Availability::Available,
        "MySQL 表明明有 SHOW CREATE TABLE，不该置灰"
    );
    assert!(
        ddl.label.contains("源版"),
        "声明了 meta_ddl_source，标签必须是 `DDL（源版）`，实际 `{}`",
        ddl.label
    );
    assert!(
        // MySQL 的 `SHOW CREATE TABLE` **不带库名前缀**（真机实测就是 ``CREATE TABLE `t` (``），
        // 所以这里只钉表名，不钉 db 名。
        ddl.table.rows.iter().any(|r| r
            .iter()
            .any(|c| c.contains("CREATE TABLE") && c.contains('t'))),
        "源版 DDL 里必须有 CREATE TABLE 与表名：{:?}",
        ddl.table.rows
    );

    let indexes = section(&table, "索引")
        .or_else(|| section(&table, "Index"))
        .expect("表必须有索引分区");
    assert_eq!(
        indexes.availability,
        property::model::Availability::Available,
        "list_indexes 已覆写（第 9 刀），索引分区该是 Available"
    );
    assert_eq!(
        indexes.table.rows.len(),
        2,
        "主键 + i_b 两条，不能是 0 条：{:?}",
        indexes.table.rows
    );

    let constraints = section(&table, "约束").or_else(|| section(&table, "Constraint"));
    if let Some(c) = constraints {
        assert_eq!(c.availability, property::model::Availability::Available);
        assert!(
            c.table
                .rows
                .iter()
                .any(|r| r.iter().any(|cell| cell.to_uppercase().contains("PRIMARY"))),
            "主键约束必须在约束分区里：{:?}",
            c.table.rows
        );
    }

    // ② 视图：`SHOW CREATE TABLE` 对视图同样给定义（MySQL 8 实测），所以也是源版
    let view = load_properties(
        &metadata,
        &ref_for(PropertyKind::View, "v"),
        "my-prop-probe",
        "mysql_native",
        Some("mysql"),
        Some("mysql"),
        None,
    )
    .await
    .expect("面板取数成功");

    eprintln!(
        "view sections = {:?}",
        view.sections
            .iter()
            .map(|s| s.label.clone())
            .collect::<Vec<_>>()
    );

    let view_ddl = section(&view, "DDL").expect("视图必须有 DDL 分区");
    assert_eq!(
        view_ddl.availability,
        property::model::Availability::Available,
        "视图 DDL 不该置灰（源版在）"
    );
    assert!(
        view_ddl
            .table
            .rows
            .iter()
            .any(|r| r.iter().any(|c| c.to_uppercase().contains("VIEW"))),
        "视图 DDL 里必须有 VIEW：{:?}",
        view_ddl.table.rows
    );

    {
        let db = manager
            .get_connection(&"my-prop-probe".to_string())
            .await
            .expect("连接还在");
        db.query(&format!("DROP DATABASE {DB}"))
            .await
            .expect("清理 db");
    }
}
