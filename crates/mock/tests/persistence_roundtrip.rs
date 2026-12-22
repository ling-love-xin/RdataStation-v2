//! 设计态（工作集 / 场景 / 生成器）与运行日志的真库往返（迁移 055 / 056）。
//!
//! 单测只验「快照 ↔ 内存态」的转换，SQL 列名 / 可空列 / 布尔位 / 排序键 / 级联删除 /
//! 部分唯一索引 / 注释列这些只有真库能验。这里每个用例一个临时项目目录，走完整迁移链。

use std::path::PathBuf;

use engine::persistence::project_db::ProjectDatabaseManager;
use rds_mock::persistence::{
    MockRunLog, MockStore, StoredGenerator, StoredScene, StoredTable, StoredTableColumn,
    WorksetSnapshot,
};

/// 建临时项目目录并打开真项目库（`.RSmeta/project.db`，迁移 055 已应用）。
async fn new_store(tag: &str) -> (MockStore, PathBuf) {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "rds_mock_workset_{tag}_{}_{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("临时项目目录");
    let manager = ProjectDatabaseManager::open(&root, 2)
        .await
        .expect("打开项目库（含迁移 055）");
    (MockStore::new(manager.sqlite_pool()), root)
}

fn column(id: &str, table_id: &str, name: &str, sort_order: i64) -> StoredTableColumn {
    StoredTableColumn {
        id: id.to_string(),
        table_id: table_id.to_string(),
        column_name: name.to_string(),
        column_type: "DECIMAL(12,2)".to_string(),
        generator: "random_decimal".to_string(),
        generator_params: Some(r#"{"min":1,"max":9}"#.to_string()),
        user_generator: None,
        null_ratio: 0.25,
        is_unique: false,
        ref_table: None,
        ref_column: None,
        confidence: Some("high".to_string()),
        sample_value: Some("3.14".to_string()),
        comment: None,
        sort_order,
    }
}

fn table(id: &str, name: &str, sort_order: i64) -> StoredTable {
    StoredTable {
        id: id.to_string(),
        table_name: name.to_string(),
        row_count: 500,
        seed: Some(42),
        locale: "ZH_CN".to_string(),
        comment: None,
        sort_order,
        columns: Vec::new(),
    }
}

fn scene(id: &str, name: &str, is_default: bool, sort_order: i64, tables: &[&str]) -> StoredScene {
    StoredScene {
        id: id.to_string(),
        name: name.to_string(),
        is_default,
        seed: Some(7),
        locale: "ZH_CN".to_string(),
        comment: None,
        sort_order,
        tables: tables.iter().map(|id| (*id).to_string()).collect(),
    }
}

fn generator(id: &str, name: &str, sort_order: i64) -> StoredGenerator {
    StoredGenerator {
        id: id.to_string(),
        name: name.to_string(),
        data_type: "VARCHAR(64)".to_string(),
        category: Some("Text".to_string()),
        base: "Sentence".to_string(),
        base_params: Some(r#"{"count":3}"#.to_string()),
        sort_order,
    }
}

fn run(id: &str, status: &str, created_at: &str) -> MockRunLog {
    MockRunLog {
        id: id.to_string(),
        kind: "table".to_string(),
        table_name: Some("orders".to_string()),
        scene_name: None,
        row_count: 500,
        generated_rows: (status == "success").then_some(500),
        elapsed_ms: Some(123),
        status: status.to_string(),
        error_message: (status != "success").then(|| "项目分析库已存在表 orders".to_string()),
        seed: Some(42),
        locale: Some("ZH_CN".to_string()),
        created_at: Some(created_at.to_string()),
    }
}

fn names_of<'a>(snapshot: &'a WorksetSnapshot, table_id: &str) -> Vec<&'a str> {
    snapshot
        .tables
        .iter()
        .find(|table| table.id == table_id)
        .map(|table| {
            table
                .columns
                .iter()
                .map(|column| column.column_name.as_str())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn workset_round_trips_every_field() {
    let (store, root) = new_store("roundtrip").await;

    let mut orders = table("1", "orders", 0);
    // 表注释：只有落库消费，但设计态必须存得住、读得回来（用户口径：项目库里要可观测）
    orders.comment = Some("订单主表".to_string());
    orders.columns = vec![
        column("10", "1", "id", 0),
        column("11", "1", "name", 1),
        column("12", "1", "amount", 2),
    ];
    // 自动编号没有参数：这条同时验「没传的参数回来是 NULL 而不是空串」
    orders.columns[0].generator_params = None;
    orders.columns[0].is_unique = true;
    orders.columns[0].null_ratio = 0.0;
    orders.columns[0].confidence = None;
    orders.columns[0].sample_value = None;
    // 列注释同理：读回要一模一样（含中文）
    orders.columns[1].comment = Some("客户姓名".to_string());

    let mut users = table("2", "users", 1);
    let mut fk = column("20", "2", "order_id", 0);
    fk.ref_table = Some("orders".to_string());
    fk.ref_column = Some("id".to_string());
    fk.user_generator = Some("我的编号".to_string());
    users.columns = vec![fk];

    let snapshot = WorksetSnapshot {
        tables: vec![orders, users],
        scenes: vec![
            scene("1", "默认", true, 0, &["1"]),
            {
                // 场景注释：只存设计态（DuckDB 不支持 schema 注释），照样要往返
                let mut shop = scene("2", "订单场景", false, 1, &["1", "2"]);
                shop.comment = Some("电商下单链路".to_string());
                shop
            },
        ],
        generators: vec![generator("我的编号", "我的编号", 0)],
    };
    store.save(&snapshot).await.expect("保存设计态");

    let read = store.load().await.expect("读回设计态");
    assert_eq!(read, snapshot, "整份快照要能原样读回");

    // 逐项再钉一遍最容易写错的地方
    let orders = read.tables.iter().find(|t| t.id == "1").expect("orders");
    assert_eq!(orders.row_count, 500);
    assert_eq!(orders.seed, Some(42));
    assert_eq!(names_of(&read, "1"), vec!["id", "name", "amount"]);
    let id_column = &orders.columns[0];
    assert_eq!(id_column.generator_params, None, "没传的参数是 NULL 不是空串");
    assert_eq!(id_column.confidence, None);
    assert_eq!(id_column.sample_value, None);
    assert!(id_column.is_unique, "布尔位按 0/1 存");
    let fk_column = &read.tables[1].columns[0];
    assert_eq!(fk_column.ref_table.as_deref(), Some("orders"));
    assert_eq!(fk_column.ref_column.as_deref(), Some("id"));
    assert_eq!(fk_column.user_generator.as_deref(), Some("我的编号"));
    assert_eq!(
        read.scenes[1].tables,
        vec!["1".to_string(), "2".to_string()],
        "场景引用按加入顺序读回"
    );
    // 三处注释：表 / 列 / 场景（空注释回来是 NULL，不是空串）
    assert_eq!(orders.comment.as_deref(), Some("订单主表"));
    assert_eq!(orders.columns[1].comment.as_deref(), Some("客户姓名"));
    assert_eq!(orders.columns[0].comment, None, "没写注释是 NULL");
    assert_eq!(read.scenes[1].comment.as_deref(), Some("电商下单链路"));
    assert_eq!(read.scenes[0].comment, None);

    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test]
async fn save_reconciles_the_whole_snapshot() {
    let (store, root) = new_store("reconcile").await;

    let mut kept = table("1", "orders", 0);
    kept.columns = vec![column("10", "1", "id", 0), column("11", "1", "name", 1)];
    let mut dropped = table("2", "users", 1);
    dropped.columns = vec![column("20", "2", "id", 0)];
    store
        .save(&WorksetSnapshot {
            tables: vec![kept.clone(), dropped],
            scenes: vec![scene("1", "默认", true, 0, &["1", "2"])],
            generators: vec![generator("我的编号", "我的编号", 0)],
        })
        .await
        .expect("保存第一份");

    // 第二份：删掉 users、删掉 orders 的一列、删掉自定义生成器
    kept.columns = vec![column("10", "1", "id", 0)];
    store
        .save(&WorksetSnapshot {
            tables: vec![kept],
            scenes: vec![scene("1", "默认", true, 0, &["1"])],
            generators: Vec::new(),
        })
        .await
        .expect("保存第二份");

    let read = store.load().await.expect("读回");
    assert_eq!(read.tables.len(), 1, "快照里没有的表要被删掉");
    assert_eq!(names_of(&read, "1"), vec!["id"], "快照里没有的列要被删掉");
    assert_eq!(read.scenes[0].tables, vec!["1".to_string()], "引用跟着走");
    assert!(read.generators.is_empty(), "快照里没有的生成器要被删掉");

    // 被删的表 / 列 / 生成器，其 id 可以原样复用（说明旧行真的没了，不是靠主键躲着）
    store
        .save(&WorksetSnapshot {
            tables: vec![table("2", "users", 0)],
            scenes: vec![scene("1", "默认", true, 0, &["2"])],
            generators: vec![generator("我的编号", "我的编号", 0)],
        })
        .await
        .expect("同样的 id 应可复用");

    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test]
async fn only_one_scene_can_be_default() {
    let (store, root) = new_store("default_scene").await;

    store
        .save(&WorksetSnapshot {
            tables: Vec::new(),
            scenes: vec![scene("1", "默认", true, 0, &[])],
            generators: Vec::new(),
        })
        .await
        .expect("第一个默认场景");

    // 换一个默认：旧的那个必须被降级（部分唯一索引 `ux_mock_scenes_default`）
    store
        .save(&WorksetSnapshot {
            tables: Vec::new(),
            scenes: vec![
                scene("1", "默认", false, 0, &[]),
                scene("2", "订单场景", true, 1, &[]),
            ],
            generators: Vec::new(),
        })
        .await
        .expect("换默认场景");

    let read = store.load().await.expect("读回");
    let defaults: Vec<&str> = read
        .scenes
        .iter()
        .filter(|scene| scene.is_default)
        .map(|scene| scene.name.as_str())
        .collect();
    assert_eq!(defaults, vec!["订单场景"], "任何时候最多一个默认场景");

    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test]
async fn run_log_is_newest_first_limited_and_deletable() {
    let (store, root) = new_store("run_log").await;

    for (id, at) in [
        ("r_a", "2026-09-16T10:00:00Z"),
        ("r_b", "2026-09-16T11:00:00Z"),
        ("r_c", "2026-09-16T12:00:00Z"),
    ] {
        store
            .append_run(&run(id, "success", at), 0)
            .await
            .expect("追加日志");
    }
    // 失败的一行：原因要能原样读回（历史行直接显示它）
    let mut failed = run("r_d", "failed", "2026-09-16T13:00:00Z");
    failed.generated_rows = None;
    failed.elapsed_ms = None;
    store.append_run(&failed, 0).await.expect("追加失败日志");

    let all = store.list_runs(10).await.expect("读日志");
    let ids: Vec<&str> = all.iter().map(|run| run.id.as_str()).collect();
    assert_eq!(ids, vec!["r_d", "r_c", "r_b", "r_a"], "最近的在最前");
    assert_eq!(
        all[0].error_message.as_deref(),
        Some("项目分析库已存在表 orders")
    );
    assert_eq!(all[0].generated_rows, None);
    assert_eq!(all[0].elapsed_ms, None);

    let two = store.list_runs(2).await.expect("读两条");
    assert_eq!(two.len(), 2, "limit 截的是尾部");

    store.delete_run("r_c").await.expect("删一条");
    let after = store.list_runs(10).await.expect("读日志");
    let ids: Vec<&str> = after.iter().map(|run| run.id.as_str()).collect();
    assert_eq!(ids, vec!["r_d", "r_b", "r_a"], "删掉的那条不该还在");

    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test]
async fn run_log_trim_keeps_only_the_newest() {
    let (store, root) = new_store("trim").await;

    for index in 0..5 {
        let at = format!("2026-09-16T1{index}:00:00Z");
        store
            .append_run(&run(&format!("r{index}"), "success", &at), 3)
            .await
            .expect("追加日志");
    }

    let kept = store.list_runs(10).await.expect("读日志");
    let ids: Vec<&str> = kept.iter().map(|run| run.id.as_str()).collect();
    assert_eq!(ids, vec!["r4", "r3", "r2"], "只留最新的 keep 条");

    // 删日志不动设计态：工作集还在库里
    store
        .save(&WorksetSnapshot {
            tables: vec![table("1", "orders", 0)],
            scenes: vec![scene("1", "默认", true, 0, &["1"])],
            generators: Vec::new(),
        })
        .await
        .expect("保存设计态");
    store.delete_run("r4").await.expect("删一条日志");
    let read = store.load().await.expect("读回设计态");
    assert_eq!(read.tables.len(), 1, "删运行日志不该影响工作集");

    std::fs::remove_dir_all(&root).ok();
}
