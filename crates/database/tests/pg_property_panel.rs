//! 端到端：属性面板对真机 PG 的取数（表 → 合成 DDL / 索引 / 约束；视图 → 源版 DDL）。
//!
//! 驱动层的单测各自证明「这条 catalog 查询对」，但用户看到的是**面板组装之后**的结果：
//! provider 分派、分区标签、`Availability`、门控。任何一环断掉，驱动再对也白搭。本套件
//! 走完整链路 `ConnectionManager → MetadataService → load_properties`，把面板该有的东西
//! 断言在**产物**上（分区是否可用、DDL 文本是源版还是合成、索引行数）。
//!
//! 未设 `RDS_TEST_PG_URL` 时跳过（与仓内其余真机套件同规矩）。

use std::sync::Arc;

use engine::connection_manager::{ConnectionInfo, ConnectionManager, ConnectionType};
use engine::driver::registry::DriverConnectionConfig;
use engine::driver::{AutoDriverRegistrar, DriverRegistry};
use property::PropertyKind;
use rds_database::metadata_service::MetadataService;
use rds_database::model::{NavSource, PropertyRef};
use rds_database::property_panel::load_properties;

const SCHEMA: &str = "rds_prop_pg";

fn url() -> Option<String> {
    std::env::var("RDS_TEST_PG_URL").ok()
}

async fn manager_with(url: &str) -> Arc<ConnectionManager> {
    AutoDriverRegistrar::auto_register();
    let factory = DriverRegistry::get("postgres_native").expect("内核必须有 postgres_native");
    let mut config = DriverConnectionConfig::new("postgres_native");
    config.name = Some("prop-probe".to_string());
    config.url_override = Some(url.to_string());
    let db = factory.create(config.clone()).await.expect("建连成功");
    let manager = Arc::new(ConnectionManager::new());
    manager
        .add_connection(
            "prop-probe".to_string(),
            db,
            ConnectionInfo {
                id: "prop-probe".to_string(),
                name: "prop-probe".to_string(),
                db_type: "postgresql".to_string(),
                url: String::new(),
                server_version: None,
                connection_type: ConnectionType::Global,
                project_id: None,
                driver_id: Some("postgres_native".to_string()),
                actual_driver_id: Some("postgres_native".to_string()),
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

fn ref_for(kind: PropertyKind, name: &str, schema: Option<&str>) -> PropertyRef {
    PropertyRef {
        conn_id: "prop-probe".to_string(),
        kind,
        name: name.to_string(),
        catalog: Some("postgres".to_string()),
        schema: schema.map(str::to_string),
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
async fn pg_property_panel_reads_real_metadata() {
    let Some(url) = url() else {
        eprintln!("⏭️  未设 RDS_TEST_PG_URL，跳过");
        return;
    };
    let manager = manager_with(&url).await;
    let metadata = MetadataService::new(manager.clone());

    {
        let db = manager
            .get_connection(&"prop-probe".to_string())
            .await
            .expect("连接还在");
        db.query(&format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"))
            .await
            .expect("清残留 schema");
        db.query(&format!("CREATE SCHEMA {SCHEMA}"))
            .await
            .expect("建 schema");
        db.query(&format!(
            "CREATE TABLE {SCHEMA}.t (a INT PRIMARY KEY, b TEXT NOT NULL)"
        ))
        .await
        .expect("建表");
        db.query(&format!("CREATE INDEX i_b ON {SCHEMA}.t (b)"))
            .await
            .expect("建索引");
        db.query(&format!(
            "CREATE VIEW {SCHEMA}.v AS SELECT a, b FROM {SCHEMA}.t"
        ))
        .await
        .expect("建视图");
    }

    // ① 表：DDL 走「合成」（PG 没有 SHOW CREATE；声明里也没有 meta_ddl_source）
    let table = load_properties(
        &metadata,
        &ref_for(PropertyKind::Table, "t", Some(SCHEMA)),
        "prop-probe",
        "postgres_native",
        Some("postgresql"),
        Some("postgresql"),
        None,
    )
    .await
    .expect("面板取数成功");

    let ddl = section(&table, "DDL").expect("表必须有 DDL 分区");
    assert_eq!(
        ddl.availability,
        property::model::Availability::Available,
        "PG 表 DDL 由合成器兜底，不该置灰"
    );
    assert!(
        ddl.table
            .rows
            .iter()
            .any(|r| r.iter().any(|c| c.contains("CREATE TABLE"))),
        "合成 DDL 里必须有 CREATE TABLE：{:?}",
        ddl.table.rows
    );

    let indexes = section(&table, "索引")
        .or_else(|| section(&table, "Index"))
        .expect("表必须有索引分区");
    assert_eq!(
        indexes.availability,
        property::model::Availability::Available,
        "mysql/sqlite/duckdb 的索引声明已对齐，PG 更早就支持"
    );
    assert_eq!(
        indexes.table.rows.len(),
        2,
        "主键索引 + i_b 两条，不能是 0 条：{:?}",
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

    // ② 视图：DDL 走「源版」（`pg_get_viewdef` 拼回 CREATE VIEW）
    let view = load_properties(
        &metadata,
        &ref_for(PropertyKind::View, "v", Some(SCHEMA)),
        "prop-probe",
        "postgres_native",
        Some("postgresql"),
        Some("postgresql"),
        None,
    )
    .await
    .expect("面板取数成功");

    let view_ddl = section(&view, "DDL").expect("视图必须有 DDL 分区");
    assert_eq!(
        view_ddl.availability,
        property::model::Availability::Available,
        "视图没有合成器，源版必须在（`should_query_ddl` 对视图绕过声明）"
    );
    assert!(
        view_ddl
            .table
            .rows
            .iter()
            .any(|r| r.iter().any(|c| c.contains("CREATE VIEW"))),
        "视图 DDL 要是源版 `CREATE VIEW`：{:?}",
        view_ddl.table.rows
    );

    {
        let db = manager
            .get_connection(&"prop-probe".to_string())
            .await
            .expect("连接还在");
        db.query(&format!("DROP SCHEMA {SCHEMA} CASCADE"))
            .await
            .expect("清理 schema");
    }
}
