// 责任: `sql/metadata` 的行为合同——目录装配、上限口径（truncated 而非静默截断）、
// 按 schema 过滤、方言映射与主键探测；用伪 `MetadataPort` 覆盖，不连数据库。

use std::collections::BTreeMap;

use editor_model::contract::svc::{ColumnInfo, MetadataPort, TableInfo};
use rds_editor_services::sql::metadata::{
    CatalogBuilder, ColumnMeta, MAX_COLUMNS, MAX_OBJECTS, TableMeta, catalog_from_port,
    dialect_for_driver, dialect_label, filter_by_schema,
};
use rds_sql::SqlDialect;

/// 伪元数据端口：(schema.表) → 列；`tables` 按记录返回，`columns` 只回已登记的
struct FakeMeta {
    tables: Vec<TableInfo>,
    columns: BTreeMap<String, Vec<ColumnInfo>>,
}

impl FakeMeta {
    fn new(tables: Vec<TableInfo>) -> Self {
        Self {
            tables,
            columns: BTreeMap::new(),
        }
    }

    fn with_columns(mut self, table: &str, columns: Vec<ColumnInfo>) -> Self {
        self.columns.insert(table.to_string(), columns);
        self
    }
}

impl MetadataPort for FakeMeta {
    fn tables(&self, _conn_id: &str, schema: Option<&str>) -> Vec<TableInfo> {
        self.tables
            .iter()
            .filter(|table| match (schema, &table.schema) {
                (Some(want), Some(have)) => want == have,
                (Some(_), None) => false,
                (None, _) => true,
            })
            .cloned()
            .collect()
    }

    fn columns(&self, _conn_id: &str, table: &TableInfo) -> Vec<ColumnInfo> {
        self.columns
            .get(&table.qualified())
            .cloned()
            .unwrap_or_default()
    }
}

fn column(name: &str, type_name: &str, nullable: bool, primary_key: bool) -> ColumnInfo {
    ColumnInfo {
        name: name.to_string(),
        type_name: type_name.to_string(),
        nullable,
        primary_key,
    }
}

#[test]
fn catalog_carries_tables_and_their_columns() {
    let port = FakeMeta::new(vec![
        TableInfo::new(Some("public".to_string()), "users"),
        TableInfo::new(Some("public".to_string()), "orders"),
    ])
    .with_columns(
        "public.users",
        vec![
            column("id", "INT", false, true),
            column("name", "TEXT", true, false),
        ],
    );

    let catalog = catalog_from_port(&port, "c1", Some("public"));

    assert_eq!(catalog.objects.len(), 2);
    assert_eq!(catalog.columns_of("public.users").len(), 2);
    assert_eq!(catalog.columns_of("users").len(), 2, "裸名唯一时也认");
    assert_eq!(
        catalog.columns_of("public.orders").len(),
        0,
        "列未加载是空 vec，不是缺表"
    );
    assert!(!catalog.truncated);
}

#[test]
fn primary_key_keeps_structure_order_and_never_invents_one() {
    let mut builder = CatalogBuilder::new();
    let table = TableMeta::new(Some("public"), "composite");
    builder.push_column(&table, ColumnMeta::new("b", "INT").primary_key(true));
    builder.push_column(&table, ColumnMeta::new("a", "INT").primary_key(true));
    builder.push_column(&table, ColumnMeta::new("note", "TEXT"));
    let catalog = builder.finish();

    assert_eq!(
        catalog.primary_key_of("public.composite"),
        Some(vec!["b".to_string(), "a".to_string()]),
        "按表结构顺序，不按字母序"
    );

    let mut no_key = CatalogBuilder::new();
    no_key.push_table(TableMeta::new(None, "logs"));
    let catalog = no_key.finish();
    assert_eq!(
        catalog.primary_key_of("logs"),
        None,
        "没有主键就如实给 None"
    );
}

#[test]
fn ambiguous_bare_name_is_not_guessed() {
    let mut builder = CatalogBuilder::new();
    builder.push_column(&TableMeta::new(Some("a"), "t"), ColumnMeta::new("x", "INT"));
    builder.push_column(&TableMeta::new(Some("b"), "t"), ColumnMeta::new("y", "INT"));
    builder.push_table(TableMeta::new(Some("a"), "t"));
    builder.push_table(TableMeta::new(Some("b"), "t"));
    let catalog = builder.finish();

    assert!(catalog.columns_of("t").is_empty(), "同名跨 schema 不猜");
    assert_eq!(catalog.columns_of("a.t").len(), 1);
}

#[test]
fn schema_filter_keeps_only_selected_schema() {
    let mut builder = CatalogBuilder::new();
    builder.push_table(TableMeta::new(Some("public"), "users"));
    builder.push_table(TableMeta::new(Some("sales"), "orders"));
    let catalog = builder.finish();

    let filtered = filter_by_schema(catalog.clone(), Some("sales"));
    assert_eq!(filtered.objects.len(), 1);
    assert_eq!(filtered.objects[0].qualified(), "sales.orders");

    let untouched = filter_by_schema(catalog.clone(), None);
    assert_eq!(untouched.objects.len(), 2, "未选 schema 不过滤");

    let empty = filter_by_schema(catalog, Some(""));
    assert_eq!(empty.objects.len(), 2, "空字符串按未选处理");
}

#[test]
fn object_limit_marks_truncated_instead_of_silently_cutting() {
    let mut builder = CatalogBuilder::new();
    for i in 0..=MAX_OBJECTS {
        builder.push_table(TableMeta::new(None, format!("t{i}")));
    }
    let catalog = builder.finish();

    assert_eq!(catalog.objects.len(), MAX_OBJECTS);
    assert!(catalog.truncated, "到上限必须标 truncated");
}

#[test]
fn column_limit_marks_truncated() {
    let mut builder = CatalogBuilder::new();
    let table = TableMeta::new(None, "wide");
    for i in 0..=MAX_COLUMNS {
        builder.push_column(&table, ColumnMeta::new(format!("c{i}"), "INT"));
    }
    let catalog = builder.finish();

    assert_eq!(catalog.columns_of("wide").len(), MAX_COLUMNS);
    assert!(catalog.truncated);
}

#[test]
fn driver_names_map_to_dialects_and_unknown_stays_unknown() {
    assert_eq!(dialect_for_driver("MySQL"), Some(SqlDialect::Mysql));
    assert_eq!(dialect_for_driver("mariadb"), Some(SqlDialect::Mysql));
    assert_eq!(dialect_for_driver("postgresql"), Some(SqlDialect::Postgres));
    assert_eq!(dialect_for_driver("pg"), Some(SqlDialect::Postgres));
    assert_eq!(dialect_for_driver("duckdb"), Some(SqlDialect::Duckdb));
    assert_eq!(dialect_for_driver("oracle"), Some(SqlDialect::Oracle));
    assert_eq!(dialect_for_driver("sqlite3"), Some(SqlDialect::Sqlite));
    assert_eq!(
        dialect_for_driver("some-custom-driver"),
        None,
        "认不出就如实 None"
    );
}

#[test]
fn every_dialect_has_a_distinct_label() {
    let all = [
        SqlDialect::Ansi,
        SqlDialect::Mysql,
        SqlDialect::Postgres,
        SqlDialect::Sqlite,
        SqlDialect::Duckdb,
        SqlDialect::MsSQL,
        SqlDialect::Oracle,
        SqlDialect::Snowflake,
        SqlDialect::BigQuery,
        SqlDialect::Redshift,
    ];
    let mut labels = std::collections::BTreeSet::new();
    for dialect in all {
        let label = dialect_label(dialect);
        assert!(!label.is_empty(), "{dialect:?} 没有展示名");
        assert!(labels.insert(label), "{dialect:?} 的展示名与其他方言重复");
    }
    assert_eq!(labels.len(), all.len());
}

#[test]
fn table_meta_drops_empty_schema_and_qualifies() {
    assert_eq!(TableMeta::new(Some(""), "t").qualified(), "t");
    assert_eq!(TableMeta::new(Some("s"), "t").qualified(), "s.t");
    assert_eq!(TableMeta::new(None, "t").qualified(), "t");
}
