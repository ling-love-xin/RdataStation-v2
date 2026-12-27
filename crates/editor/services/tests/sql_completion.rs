// 责任: `sql/completion` 的行为合同——TTL 边界（过期即不交付）、代际丢弃、
// 载入去重、预热只挑未命中、联邦源合并（两段/三段名）、模板集合；全部用注入时钟，不睡等。

use engine::duckdb::accel::AccelKind;
use engine::duckdb::federation::registry::{FederatedSource, MountState, MountedSource};
use rds_editor_services::sql::completion::{
    CACHE_TTL_MS, CatalogCache, Commit, Lookup, TemplateSet, TemplateSnippet, merge_mounted,
};
use rds_editor_services::sql::metadata::{Catalog, CatalogBuilder, ColumnMeta, TableMeta};

fn catalog_with(table: &str, column: &str) -> Catalog {
    let mut builder = CatalogBuilder::new();
    let meta = TableMeta::new(None, table);
    builder.push_column(&meta, ColumnMeta::new(column, "INT"));
    builder.push_table(meta);
    builder.finish()
}

fn mounted(conn: &str, alias: &str, kind: AccelKind) -> MountedSource {
    MountedSource {
        source: FederatedSource {
            conn_id: conn.to_string(),
            alias: alias.to_string(),
            kind,
            connection_string: String::new(),
            secret: None,
        },
        state: MountState::Ready {
            tables: 1,
            note: None,
        },
    }
}

#[test]
fn missing_and_expired_are_both_misses() {
    let mut cache = CatalogCache::new();
    assert!(matches!(cache.lookup("c1", 1000), Lookup::Missing));
    assert!(cache.lookup("c1", 1000).needs_load());

    let generation = cache.begin_load("c1", 1000).expect("未载过就必须开载");
    assert_eq!(
        cache.commit("c1", generation, catalog_with("t", "id"), 1000),
        Commit::Accepted
    );
    assert_eq!(
        cache.generation_of("c1"),
        Some(generation),
        "快照记得自己是哪一代"
    );
    assert!(matches!(cache.lookup("c1", 1000), Lookup::Fresh(_)));

    // TTL 边界：恰好 TTL 内仍新鲜，多 1ms 就过期
    let ttl = cache.ttl_ms();
    assert_eq!(ttl, CACHE_TTL_MS);
    assert!(matches!(cache.lookup("c1", 1000 + ttl), Lookup::Fresh(_)));
    let expired = cache.lookup("c1", 1000 + ttl + 1);
    assert!(matches!(expired, Lookup::Expired), "过期不再交付旧目录");
    assert_eq!(expired.catalog(), None);
}

#[test]
fn begin_load_is_deduped_and_skipped_when_fresh() {
    let mut cache = CatalogCache::new();
    let first = cache.begin_load("c1", 0).expect("首次开载");
    assert_eq!(cache.begin_load("c1", 0), None, "同一连接同时只载一次");
    assert_eq!(cache.in_flight(), 1);

    cache.commit("c1", first, catalog_with("t", "id"), 0);
    assert_eq!(cache.begin_load("c1", 0), None, "新鲜就不必重载");
    assert_eq!(cache.in_flight(), 0);
}

#[test]
fn abort_lets_the_next_keypress_retry() {
    let mut cache = CatalogCache::new();
    let generation = cache.begin_load("c1", 0).expect("首次开载");
    assert!(cache.abort("c1", generation));
    assert!(!cache.abort("c1", generation), "同一代只清一次");
    assert!(cache.begin_load("c1", 0).is_some(), "失败后可重试");
}

#[test]
fn stale_result_is_discarded_after_invalidate() {
    let mut cache = CatalogCache::new();
    let generation = cache.begin_load("c1", 0).expect("首次开载");
    cache.invalidate("c1");
    assert_eq!(
        cache.commit("c1", generation, catalog_with("old", "id"), 0),
        Commit::Superseded,
        "失效后回来的旧结果不能写回"
    );
    assert!(matches!(cache.lookup("c1", 0), Lookup::Missing));
}

#[test]
fn higher_generation_wins() {
    let mut cache = CatalogCache::new();
    let stale = cache.begin_load("c1", 0).expect("首次开载");
    cache.invalidate("c1");
    let fresh = cache.begin_load("c1", 0).expect("失效后可重开");
    assert_ne!(stale, fresh);

    assert_eq!(
        cache.commit("c1", stale, catalog_with("old", "id"), 0),
        Commit::Superseded
    );
    assert_eq!(
        cache.commit("c1", fresh, catalog_with("new", "id"), 0),
        Commit::Accepted
    );
    match cache.lookup("c1", 0) {
        Lookup::Fresh(catalog) => assert_eq!(catalog.objects[0].name, "new"),
        other => panic!("应当交付新快照，得到 {other:?}"),
    }
}

#[test]
fn prewarm_only_starts_connections_that_need_a_load() {
    let mut cache = CatalogCache::new();
    let generation = cache.begin_load("fresh", 0).unwrap();
    cache.commit("fresh", generation, catalog_with("t", "id"), 0);

    let started = cache.prewarm(&["fresh".to_string(), "stale".to_string()], 0);
    assert_eq!(started.len(), 1, "只给未命中的那条开载");
    assert_eq!(started[0].0, "stale");
}

#[test]
fn merge_mounted_prefixes_alias_for_three_part_sources() {
    let mut target = catalog_with("public.users", "id");
    let source = catalog_with("public.orders", "total");
    let entry = mounted("c2", "pg", AccelKind::MySql);

    assert!(merge_mounted(&mut target, &entry, Some(&source)));

    assert!(
        target
            .objects
            .iter()
            .any(|o| o.qualified() == "pg.public.orders"),
        "L1 源保留三段名，只加别名前缀"
    );
    assert_eq!(
        target.columns_of("pg.public.orders").len(),
        1,
        "列键同样加前缀"
    );
}

#[test]
fn merge_mounted_keeps_two_part_names_for_secret_sources() {
    let mut target = Catalog::new();
    let source = catalog_with("main.employees", "id");
    let entry = mounted("c3", "ora", AccelKind::Oracle);

    assert!(merge_mounted(&mut target, &entry, Some(&source)));
    assert_eq!(
        target.objects[0].qualified(),
        "ora.employees",
        "Oracle 只两段"
    );
}

#[test]
fn merge_mounted_skips_until_source_catalog_is_loaded() {
    let mut target = Catalog::new();
    let entry = mounted("c2", "pg", AccelKind::PostgreSql);
    let before = target.clone();

    assert!(
        !merge_mounted(&mut target, &entry, None),
        "源目录没载好就不并"
    );
    assert_eq!(target, before, "没并成功就不能改动目标目录");
}

#[test]
fn merge_mounted_propagates_truncated() {
    let mut target = Catalog::new();
    let mut source = catalog_with("t", "id");
    source.truncated = true;
    let entry = mounted("c2", "pg", AccelKind::PostgreSql);

    assert!(merge_mounted(&mut target, &entry, Some(&source)));
    assert!(target.truncated, "源的截断状态必须传上来");
}

#[test]
fn template_set_replaces_wholesale() {
    let mut set = TemplateSet::new();
    assert!(set.is_empty());

    set.replace(vec![TemplateSnippet {
        id: "select".into(),
        name: "查询".into(),
        content: "SELECT * FROM {table};".into(),
        description: None,
    }]);
    assert_eq!(set.len(), 1);

    set.replace(Vec::new());
    assert!(set.is_empty(), "整体替换，不是追加");
}
