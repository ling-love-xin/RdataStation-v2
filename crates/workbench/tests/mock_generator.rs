//! Mock 装配层集成测试：生成 → 落库（`Create` / `Replace`）/ 导出的端到端语义。
//!
//! 全部走显式路径入口（`*_at`），不经项目管理器。出口（落库 / 导出 / 草稿箱）的输入是
//! **生成结果自己**（`MockGenInfo`：目标表名 + 列定义 + 临时表），不读表配置——场景模板
//! 产出的多张表因此能各自落地。
//!
//! 落库口径（2026-12 用户定稿）：
//! - 工作集落库 → 固定进 `mock` schema（分析库初始化时建好）；
//! - 场景落库 → schema 名 = 场景名；
//! - 同名**不追加**：用户在「覆盖 / 换个表名」之间选，`Create` 撞名一律报错。

use std::path::{Path, PathBuf};

use engine::persistence::project_db::ProjectDatabaseManager;
use mock::mock_view::{LandMode, MockColumnSpec, MockRunOptions, MockTableConfig};
use mock::models::{ColumnDataType, ColumnDef, GeneratorConfig, Locale, MockExportFormat};
use mock::parse_data_type;
use rds_workbench::services::mock_generator::{
    conflicting_tables_at, export_file, generate_at, persist_table_at, save_scratchpad,
};

/// 工作集落库的固定 schema（与分析库初始化里建的那个一致）。
const MOCK_SCHEMA: &str = "mock";

/// 每个用例独占一个项目目录：先把进程根连接归零，否则「分析实例还挂在别的项目上」。
fn temp_dir(tag: &str) -> PathBuf {
    shared::duckdb_root::reset();
    let d = std::env::temp_dir().join(format!("rds_mg_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("create temp dir");
    d
}

/// 用例串行化 + 独立项目目录。
///
/// 进程根连接 `shared::duckdb_root` 是全局单例：两个用例并行时会把根抢到各自的项目上，
/// 后到的那个就报「分析实例还挂在别的项目上」。锁 + 归零让每个用例都从干净根开始。
fn setup(tag: &str) -> (PathBuf, std::sync::MutexGuard<'static, ()>) {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    let guard = LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    (temp_dir(tag), guard)
}

/// 读一行一个整数。
fn scalar(db: &Path, sql: &str) -> i64 {
    ProjectDatabaseManager::with_analysis_connection(db, |conn| {
        conn.query_row(sql, [], |r| r.get(0))
            .map_err(|e| e.to_string())
    })
    .expect("scalar")
}

/// 表注释（`None` = 库里没写注释）。走 `duckdb_tables()`：注释只有它能观测。
fn table_comment(db: &Path, schema: &str, table: &str) -> Option<String> {
    let sql = format!(
        "SELECT comment FROM duckdb_tables() WHERE schema_name = '{schema}' AND table_name = '{table}'"
    );
    ProjectDatabaseManager::with_analysis_connection(db, |conn| {
        conn.query_row(&sql, [], |r| r.get::<_, Option<String>>(0))
            .map_err(|e| e.to_string())
    })
    .expect("table_comment")
}

/// 列注释（`None` = 库里没写注释）。
fn column_comment(db: &Path, schema: &str, table: &str, column: &str) -> Option<String> {
    let sql = format!(
        "SELECT comment FROM duckdb_columns() \
         WHERE schema_name = '{schema}' AND table_name = '{table}' AND column_name = '{column}'"
    );
    ProjectDatabaseManager::with_analysis_connection(db, |conn| {
        conn.query_row(&sql, [], |r| r.get::<_, Option<String>>(0))
            .map_err(|e| e.to_string())
    })
    .expect("column_comment")
}

fn column(name: &str, generator: GeneratorConfig) -> MockColumnSpec {
    MockColumnSpec {
        id: 0,
        def: ColumnDef {
            name: name.to_string(),
            data_type: ColumnDataType::Integer,
            generator,
            nullable_ratio: 0.0,
            unique: false,
            dependency: None,
        },
        confidence: "high".to_string(),
        sample_value: "1, 2, 3...".to_string(),
        user_generator: None,
        comment: String::new(),
    }
}

/// 三列表配置：自增主键 + 随机整数 + 常量文本。
fn draft(table: &str, rows: u32) -> MockTableConfig {
    MockTableConfig {
        table_name: table.to_string(),
        table_comment: String::new(),
        columns: vec![
            column("id", GeneratorConfig::AutoIncrement { start: 1, step: 1 }),
            column("amount", GeneratorConfig::RandomInt { min: 1, max: 100 }),
            MockColumnSpec {
                def: ColumnDef {
                    name: "status".to_string(),
                    data_type: ColumnDataType::Varchar { length: None },
                    generator: GeneratorConfig::Constant {
                        value: "new".to_string(),
                    },
                    nullable_ratio: 0.0,
                    unique: false,
                    dependency: None,
                },
                ..column(
                    "status",
                    GeneratorConfig::Constant {
                        value: "new".to_string(),
                    },
                )
            },
        ],
        options: MockRunOptions::new(rows, Some(42), Locale::ZhCn),
    }
}

fn count_rows(db: &Path, schema: &str, table: &str) -> i64 {
    scalar(
        db,
        &format!("SELECT COUNT(*) FROM \"{schema}\".\"{table}\""),
    )
}

#[test]
fn generate_does_not_touch_the_analysis_db() {
    let (dir, _serial) = setup("gen_only");
    let db = dir.join("analytics.duckdb");

    let draft = draft("t_gen_only", 50);
    let info = generate_at(&draft).expect("generate");
    assert_eq!(info.row_count, 50);
    assert_eq!(info.temp_table_name, "temp_mock_t_gen_only");
    assert_eq!(info.preview.columns, ["id", "amount", "status"]);
    assert!(!info.preview.rows.is_empty(), "应带预览");

    // 关键语义：生成只产内存临时表，分析库里连库文件都不该被建出来
    assert!(!db.exists(), "生成不碰分析库：{:?} 不该出现", db.display());
    assert!(
        conflicting_tables_at(&db, MOCK_SCHEMA, &["t_gen_only".to_string()]).is_empty(),
        "临时表不算既有表"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn persist_lands_into_the_project_rsmeta_layout() {
    // 生产布局：`<项目>/.RSmeta/analytics.duckdb`。这里的重点是**根能反推出项目**
    // （secret / 扩展目录都靠它），所以不能只在临时目录里放一个裸 `analytics.duckdb`。
    let (dir, _serial) = setup("persist_layout");
    let db = dir.join(".RSmeta").join("analytics.duckdb");
    std::fs::create_dir_all(db.parent().expect("父目录")).expect("建 .RSmeta");
    let draft = draft("t_layout", 10);

    let info = generate_at(&draft).expect("generate");
    assert_eq!(
        shared::duckdb_root::project_root_of(&db).as_deref(),
        Some(dir.as_path()),
        "生产布局要能被根反推"
    );
    let rows = persist_table_at(&db, &info, MOCK_SCHEMA, LandMode::Create).expect("persist");
    assert_eq!(rows, 10);
    assert_eq!(count_rows(&db, MOCK_SCHEMA, "t_layout"), 10);
    assert_eq!(
        conflicting_tables_at(&db, MOCK_SCHEMA, &["t_layout".to_string()]),
        ["t_layout".to_string()],
        "落库后应能被撞名探测看见"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 分析库初始化就要有 `mock` schema：工作集落库不必自己建。
///
/// 走的是「建分析库」那条入口（`migrate_at_path`）；开项目时的 `open` 用的也是同一套迁移。
#[test]
fn the_mock_schema_exists_right_after_init() {
    let (dir, _serial) = setup("mock_schema");
    let db = dir.join(".RSmeta").join("analytics.duckdb");
    std::fs::create_dir_all(db.parent().expect("父目录")).expect("建 .RSmeta");

    engine::migration::duckdb::migrate_at_path(
        &db,
        engine::migration::MigrationType::ProjectAnalysis,
    )
    .expect("初始化分析库");
    let hit = scalar(
        &db,
        "SELECT COUNT(*) FROM duckdb_schemas() WHERE schema_name = 'mock'",
    );
    assert_eq!(hit, 1, "初始化后应有 mock schema");

    let _ = std::fs::remove_dir_all(&dir);
}

/// `Create` 撞名 → 报可读原因、不动既有数据；`Replace` → 整表重建（**不追加**）。
#[test]
fn create_rejects_a_name_clash_and_replace_rebuilds() {
    let (dir, _serial) = setup("persist");
    let db = dir.join("analytics.duckdb");
    let draft = draft("t_persist", 50);

    let info = generate_at(&draft).expect("generate");
    let rows = persist_table_at(&db, &info, MOCK_SCHEMA, LandMode::Create).expect("persist");
    assert_eq!(rows, 50);
    assert_eq!(count_rows(&db, MOCK_SCHEMA, "t_persist"), 50);

    // 二次 Create：拒绝，且提示里只说「覆盖 / 换个表名」，不许再提追加
    let again = generate_at(&draft).expect("regenerate");
    let err = persist_table_at(&db, &again, MOCK_SCHEMA, LandMode::Create).expect_err("应拒绝同名");
    assert!(err.contains("已有表 t_persist"), "err: {err}");
    assert!(err.contains("覆盖"), "err: {err}");
    assert!(!err.contains("追加"), "追加已删除，不该出现在提示里: {err}");
    assert_eq!(
        count_rows(&db, MOCK_SCHEMA, "t_persist"),
        50,
        "既有数据不应被覆盖"
    );

    // Replace：整表重建，行数仍是 50（不累计到 100）
    let replaced = generate_at(&draft).expect("regenerate for replace");
    let rows = persist_table_at(&db, &replaced, MOCK_SCHEMA, LandMode::Replace).expect("replace");
    assert_eq!(rows, 50, "覆盖是重建，不是追加");
    assert_eq!(count_rows(&db, MOCK_SCHEMA, "t_persist"), 50);

    let _ = std::fs::remove_dir_all(&dir);
}

/// 注释**只在落库这一条出口消费**：表注释 / 列注释写进 DuckDB；
/// 没写注释的列留 NULL；导出不带注释（CSV 里不该出现注释文本）。
#[test]
fn persist_writes_table_and_column_comments() {
    let (dir, _serial) = setup("persist_comments");
    let db = dir.join("analytics.duckdb");
    let mut draft = draft("t_comments", 8);
    // 中文 + 单引号：注释是自由文本，落库前要按 SQL 字面量转义
    draft.table_comment = "订单主表（含 'quote'）".to_string();
    draft.columns[0].comment = "主键 id".to_string();
    // 下面两列不写注释：落库应跳过（库里是 NULL，不是空串）

    let info = generate_at(&draft).expect("generate");

    // 导出不带注释：CSV 只有表头 + 数据行，注释文本一个字符都不该出现。
    // 必须排在落库之前：落库成功会收掉临时表，之后就没东西可导了。
    let csv = dir.join("t_comments.csv");
    export_file(
        &info,
        &MockExportFormat::Csv,
        csv.to_str().expect("utf-8 path"),
    )
    .expect("export");
    let text = std::fs::read_to_string(&csv).expect("read csv");
    assert!(!text.contains("订单主表"), "导出不该带表注释: {text}");
    assert!(!text.contains("主键 id"), "导出不该带列注释: {text}");

    let rows = persist_table_at(&db, &info, MOCK_SCHEMA, LandMode::Create).expect("persist");
    assert_eq!(rows, 8);
    assert_eq!(
        table_comment(&db, MOCK_SCHEMA, "t_comments").as_deref(),
        Some("订单主表（含 'quote'）"),
        "表注释要原样写进 duckdb_tables()"
    );
    assert_eq!(
        column_comment(&db, MOCK_SCHEMA, "t_comments", "id").as_deref(),
        Some("主键 id"),
        "列注释要原样写进 duckdb_columns()"
    );
    assert_eq!(
        column_comment(&db, MOCK_SCHEMA, "t_comments", "amount"),
        None,
        "没写注释的列留 NULL"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 覆盖落库的注释口径：`CREATE OR REPLACE` 会把旧注释清空（DuckDB 实测），
/// 所以注释必须**按当前设计态重写**——清空的注释不能残留旧值。
#[test]
fn replace_rewrites_comments_instead_of_leaving_stale_ones() {
    let (dir, _serial) = setup("replace_comments");
    let db = dir.join("analytics.duckdb");

    let mut first = draft("t_re", 4);
    first.table_comment = "旧注释".to_string();
    first.columns[0].comment = "旧列注释".to_string();
    let info = generate_at(&first).expect("generate");
    persist_table_at(&db, &info, MOCK_SCHEMA, LandMode::Create).expect("create");
    assert_eq!(
        table_comment(&db, MOCK_SCHEMA, "t_re").as_deref(),
        Some("旧注释")
    );

    // 设计态里把注释清空 → 覆盖落库后库里也不该再有旧注释
    let mut second = draft("t_re", 4);
    second.table_comment = String::new();
    second.columns[0].comment = String::new();
    let info = generate_at(&second).expect("generate");
    persist_table_at(&db, &info, MOCK_SCHEMA, LandMode::Replace).expect("replace");
    assert_eq!(
        table_comment(&db, MOCK_SCHEMA, "t_re"),
        None,
        "覆盖后旧表注释要消失"
    );
    assert_eq!(
        column_comment(&db, MOCK_SCHEMA, "t_re", "id"),
        None,
        "覆盖后旧列注释要消失"
    );

    // 改成新注释再来一遍：写的是新值
    let mut third = draft("t_re", 4);
    third.table_comment = "新注释".to_string();
    let info = generate_at(&third).expect("generate");
    persist_table_at(&db, &info, MOCK_SCHEMA, LandMode::Replace).expect("replace again");
    assert_eq!(
        table_comment(&db, MOCK_SCHEMA, "t_re").as_deref(),
        Some("新注释")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 场景落库：schema 名就是场景名，第一次落库时按需建出来。
#[test]
fn scene_persist_creates_a_schema_named_after_the_scene() {
    let (dir, _serial) = setup("persist_scene");
    let db = dir.join("analytics.duckdb");
    let draft = draft("orders", 12);

    let info = generate_at(&draft).expect("generate");
    let rows = persist_table_at(&db, &info, "电商场景", LandMode::Create).expect("persist");
    assert_eq!(rows, 12);
    assert_eq!(count_rows(&db, "电商场景", "orders"), 12);

    // 同一个表名进不同 schema：互不冲突
    let other = generate_at(&draft).expect("regenerate");
    let rows = persist_table_at(&db, &other, "另一个场景", LandMode::Create).expect("persist");
    assert_eq!(rows, 12);
    assert_eq!(count_rows(&db, "另一个场景", "orders"), 12);
    assert!(
        conflicting_tables_at(&db, MOCK_SCHEMA, &["orders".to_string()]).is_empty(),
        "场景的表不算进 mock schema"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 目标 schema 为空 / 结果表名为空：可读拒绝，不建任何东西。
#[test]
fn persist_rejects_an_empty_schema_or_table() {
    let (dir, _serial) = setup("persist_empty_names");
    let db = dir.join("analytics.duckdb");
    let info = generate_at(&draft("t_named", 5)).expect("generate");

    let err = persist_table_at(&db, &info, "  ", LandMode::Create).expect_err("schema 不许空");
    assert!(err.contains("schema 不能为空"), "err: {err}");

    let mut blank = info.clone();
    blank.table_name = "   ".to_string();
    let err = persist_table_at(&db, &blank, MOCK_SCHEMA, LandMode::Create).expect_err("表名不许空");
    assert!(err.contains("表名不能为空"), "err: {err}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 大行数一次落库（直写路径：数据经 parquet 中转，不拼 INSERT 文本）。
#[test]
fn persist_writes_many_rows_in_one_go() {
    let (dir, _serial) = setup("persist_many");
    let db = dir.join("analytics.duckdb");
    let draft = draft("t_many", 20_000);

    let info = generate_at(&draft).expect("generate");
    let rows = persist_table_at(&db, &info, MOCK_SCHEMA, LandMode::Create).expect("persist");
    assert_eq!(rows, 20_000);
    assert_eq!(count_rows(&db, MOCK_SCHEMA, "t_many"), 20_000);

    let _ = std::fs::remove_dir_all(&dir);
}

/// 落地成功后临时表就收掉（用户口径「落地完即关」）；建出来的列与预览一致。
#[test]
fn persisting_drops_the_temp_table_and_keeps_the_column_set() {
    let (dir, _serial) = setup("persist_drop");
    let db = dir.join("analytics.duckdb");
    let info = generate_at(&draft("t_drop", 5)).expect("generate");

    persist_table_at(&db, &info, MOCK_SCHEMA, LandMode::Create).expect("persist");
    let left = mock::MockEngine::temp_tables().expect("列临时表");
    assert!(
        !left.contains(&info.temp_table_name),
        "落地后临时表应已被收起，仍在: {left:?}"
    );
    let columns = scalar(
        &db,
        "SELECT COUNT(*) FROM information_schema.columns \
         WHERE table_schema = 'mock' AND table_name = 't_drop'",
    );
    assert_eq!(columns, 3, "id / amount / status 三列");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn generate_without_columns_errors() {
    let empty = MockTableConfig {
        table_name: "empty_t".to_string(),
        table_comment: String::new(),
        columns: Vec::new(),
        options: MockRunOptions::new(10, Some(42), Locale::ZhCn),
    };
    let err = generate_at(&empty).expect_err("应报错");
    assert!(err.contains("没有可用的列"), "err: {err}");
}

#[test]
fn export_writes_csv_with_header() {
    let (dir, _serial) = setup("export");
    let draft = draft("t_export", 20);
    let info = generate_at(&draft).expect("generate");

    let csv = dir.join("t_export.csv");
    let message = export_file(
        &info,
        &MockExportFormat::Csv,
        csv.to_str().expect("utf-8 path"),
    )
    .expect("export csv");
    assert!(message.contains("已导出"), "{message}");

    let text = std::fs::read_to_string(&csv).expect("read csv");
    assert!(text.starts_with("id,amount,status"), "首行应为表头: {text}");
    assert_eq!(text.lines().count(), 21, "表头 + 20 行");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scratchpad_without_project_errors() {
    let (dir, _serial) = setup("scratch_none");
    let draft = draft("t_scratch", 5);
    let info = generate_at(&draft).expect("generate");

    let err = save_scratchpad(&info, &MockExportFormat::Csv, None).expect_err("应报错");
    assert!(err.contains("未打开项目"), "err: {err}");

    // 有项目根：写入 {项目}/scratchpad/mock/{表}.csv（必须落在草稿箱扫描的 scratchpad 树下；
    // 文件名与表名逐字一致，不加前缀与时间戳）
    let message =
        save_scratchpad(&info, &MockExportFormat::Csv, Some(&dir)).expect("save to scratchpad");
    assert!(message.contains("已保存到草稿箱"), "{message}");
    let mock_dir = dir.join("scratchpad").join("mock");
    let saved: Vec<String> = std::fs::read_dir(&mock_dir)
        .expect("mock dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(saved[0], "t_scratch.csv", "{saved:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 撞名探测是只读的：库文件不存在 → 空清单，不会顺手把库建出来。
#[test]
fn conflict_probe_never_creates_the_db() {
    let (dir, _serial) = setup("probe_missing");
    let db = dir.join("analytics.duckdb");

    let hit = conflicting_tables_at(&db, MOCK_SCHEMA, &["nope".to_string()]);
    assert!(hit.is_empty());
    assert!(!db.exists(), "探测不该建库");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn schema_sources_carry_connection_defaults() {
    let item = rds_workbench::view::ConnectionItem {
        id: "G_pg".to_string(),
        name: "生产库".to_string(),
        driver: "postgresql".to_string(),
        connected: true,
        host: Some("db.local".to_string()),
        port: Some(5432),
        database: Some("shop".to_string()),
        schema: Some("public".to_string()),
        description: None,
        environment: None,
        created_at: String::new(),
        updated_at: String::new(),
    };
    let sources = rds_workbench::services::mock_generator::schema_sources(&[item]);
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].conn_id, "G_pg");
    assert_eq!(sources[0].label, "生产库");
    assert_eq!(sources[0].catalog, "shop", "对话框预填库名");
    assert_eq!(sources[0].schema, "public", "对话框预填 schema");
}

#[test]
fn parse_data_type_maps_common_types() {
    // 类型串解析的权威在 mock crate（`schema_map`）；本用例锁住它对导航树类型的表现。
    assert!(matches!(
        parse_data_type("INTEGER").unwrap(),
        ColumnDataType::Integer
    ));
    assert!(matches!(
        parse_data_type("VARCHAR(64)").unwrap(),
        ColumnDataType::Varchar { .. }
    ));
    assert!(matches!(
        parse_data_type("DECIMAL(12,2)").unwrap(),
        ColumnDataType::Decimal { .. }
    ));
    assert!(matches!(
        parse_data_type("BOOLEAN").unwrap(),
        ColumnDataType::Boolean
    ));
    assert!(matches!(
        parse_data_type("TIMESTAMP").unwrap(),
        ColumnDataType::Timestamp
    ));
    assert!(matches!(
        parse_data_type("WEIRD").unwrap(),
        ColumnDataType::Text
    ));
}
