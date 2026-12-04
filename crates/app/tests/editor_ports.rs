// 责任: 断言 C 类七个真端口（连接 / 文件 / 项目 / 元数据 / 历史 / 环境 / 内核）的行为口径——快照读、建连回写、编码嗅探、原子替换、缓存投影。
//
// 不碰真连接管理器（建连换成记账闭包）、不碰真项目（`Shared` 手填）、不碰用户历史文件与解释器（读写换成注入快照）；
// 文件与导航缓存只用系统临时目录。

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use editor_model::contract::svc::{
    ColumnInfo, ConnectionPort, EnvInfo, EnvPort, FilePort, HistoryEntry, HistoryPort, KernelInfo,
    KernelPort, MetadataPort, ProjectPort, TableInfo,
};
use editor_model::doc::{Encoding, FileFormat};
use rds_app::editor_ports::connections::WorkbenchConnections;
use rds_app::editor_ports::env::WorkbenchEnv;
use rds_app::editor_ports::files::DiskFiles;
use rds_app::editor_ports::history::{project as project_history, WorkbenchHistory};
use rds_app::editor_ports::kernel::WorkbenchKernels;
use rds_app::editor_ports::metadata::WorkbenchMetadata;
use rds_app::editor_ports::project::WorkbenchProject;
use workbench_shell::model::ConnectionItem;
use workbench::panels::Shared;

// ---- 夹具 -----------------------------------------------------------------------------------

fn item(id: &str, name: &str, driver: &str, connected: bool) -> ConnectionItem {
    ConnectionItem {
        id: id.to_string(),
        name: name.to_string(),
        driver: driver.to_string(),
        connected,
        host: None,
        port: None,
        database: None,
        schema: None,
        description: None,
        environment: None,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

fn shared_with(items: Vec<ConnectionItem>) -> Shared {
    let shared = Shared::new();
    *shared.connections.borrow_mut() = items;
    shared
}

fn temp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "rds-editor-ports-{}-{}-{}",
        std::process::id(),
        tag,
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&dir).expect("临时目录可建");
    dir
}

// ---- 连接端口 ---------------------------------------------------------------------------------

#[test]
fn snapshot_list_and_is_connected_read_the_shared_vec() {
    let shared = shared_with(vec![
        item("c1", "本地", "duckdb", true),
        item("c2", "远端", "postgres", false),
    ]);
    let port = WorkbenchConnections::with_connect(shared, Rc::new(|_, _| Ok(())));

    let list = port.list();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, "c1");
    assert_eq!(list[0].name, "本地");
    assert_eq!(list[0].driver, "duckdb");
    assert!(list[0].connected);
    assert!(!list[1].connected);

    assert!(port.is_connected("c1"));
    assert!(!port.is_connected("c2"));
    assert!(!port.is_connected("不存在"));
}

#[test]
fn ensure_connected_skips_the_channel_when_snapshot_says_connected() {
    let shared = shared_with(vec![item("c1", "本地", "duckdb", true)]);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&calls);
    let port = WorkbenchConnections::with_connect(
        shared,
        Rc::new(move |id, root| {
            seen.borrow_mut().push((id.to_string(), root.map(str::to_string)));
            Ok(())
        }),
    );

    port.ensure_connected("c1").expect("已连直接成功");
    assert!(calls.borrow().is_empty(), "已连不该再走一次建连通道");
}

#[test]
fn ensure_connected_goes_through_the_channel_and_writes_back() {
    let dir = temp_dir("root");
    let shared = Shared::new();
    *shared.project.borrow_mut() = Some(project::ui::OpenProject::new(
        dir.clone(),
        "演示项目",
    ));
    *shared.connections.borrow_mut() = vec![item("c2", "远端", "mysql", false)];

    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&calls);
    let port = WorkbenchConnections::with_connect(
        shared.clone(),
        Rc::new(move |id, root| {
            seen.borrow_mut().push((id.to_string(), root.map(str::to_string)));
            Ok(())
        }),
    );

    port.ensure_connected("c2").expect("建连成功");
    let got = calls.borrow();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, "c2");
    assert_eq!(
        got[0].1.as_deref(),
        Some(dir.to_string_lossy().as_ref()),
        "项目根要随建连一起交出去"
    );
    drop(got);

    // 快照跟真状态走，否则状态栏刚绑上却显示空心点
    assert!(port.is_connected("c2"));
    assert!(shared.connections.borrow()[0].connected);

    // 第二次不用再建
    port.ensure_connected("c2").expect("再调一次也成功");
    assert_eq!(calls.borrow().len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ensure_connected_failure_keeps_the_snapshot_disconnected() {
    let shared = shared_with(vec![item("c9", "坏库", "oracle", false)]);
    let port = WorkbenchConnections::with_connect(
        shared.clone(),
        Rc::new(|_, _| Err(editor_model::contract::ContractError::new("密码不对"))),
    );

    let error = port.ensure_connected("c9").unwrap_err();
    assert_eq!(error.message(), "密码不对");
    assert!(!port.is_connected("c9"));
    assert!(!shared.connections.borrow()[0].connected);
}

#[test]
fn dialect_maps_driver_prefixes_and_refuses_to_guess() {
    let shared = shared_with(vec![
        item("m", "m", "mysql", true),
        item("p", "p", "postgresql", true),
        item("g", "g", "PG", true),
        item("d", "d", " DuckDB ", true),
        item("s", "s", "sqlite3", true),
        item("o", "o", "oracle", true),
        item("x", "x", "sqlserver", true),
        item("a", "a", "ansi", true),
        item("u", "u", "clickhouse", true),
    ]);
    let port = WorkbenchConnections::with_connect(shared, Rc::new(|_, _| Ok(())));

    assert_eq!(port.dialect("m").as_deref(), Some("mysql"));
    assert_eq!(port.dialect("p").as_deref(), Some("postgres"));
    assert_eq!(port.dialect("g").as_deref(), Some("postgres"));
    assert_eq!(port.dialect("d").as_deref(), Some("duckdb"));
    assert_eq!(port.dialect("s").as_deref(), Some("sqlite"));
    assert_eq!(port.dialect("o").as_deref(), Some("oracle"));
    assert_eq!(port.dialect("x").as_deref(), Some("mssql"));
    assert_eq!(port.dialect("a").as_deref(), Some("ansi"));
    // 认不出不兜底：方言猜错会让转译改语句本意
    assert!(port.dialect("u").is_none());
    assert!(port.dialect("不存在").is_none());
}

// ---- 文件端口 ---------------------------------------------------------------------------------

#[test]
fn write_replaces_an_existing_target_without_leaving_temp_files() {
    let dir = temp_dir("replace");
    let path = dir.join("查询.sql");
    let path_text = path.to_string_lossy().to_string();

    DiskFiles
        .write(&path_text, "SELECT 1", FileFormat::default())
        .expect("首次写入");
    DiskFiles
        .write(&path_text, "SELECT 2", FileFormat::default())
        .expect("覆盖写入");
    assert_eq!(
        DiskFiles.read(&path_text).expect("读回").text,
        "SELECT 2"
    );

    let leftovers: Vec<_> = fs::read_dir(&dir)
        .expect("列目录")
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_string_lossy().contains("rds-tmp"))
        .collect();
    assert!(leftovers.is_empty(), "临时文件要清干净");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn read_handles_bom_and_falls_back_to_gbk() {
    let dir = temp_dir("decode");

    let utf8_bom = dir.join("bom.sql");
    fs::write(&utf8_bom, b"\xEF\xBB\xBFSELECT 1").expect("写 BOM");
    let loaded = DiskFiles.read(&utf8_bom.to_string_lossy()).expect("读 BOM");
    assert_eq!(loaded.text, "SELECT 1");
    assert_eq!(loaded.format.encoding, Encoding::Utf8Bom, "BOM 要识别成 UTF-8 BOM");

    let utf16 = dir.join("utf16.sql");
    let mut bytes = vec![0xFFu8, 0xFE];
    for unit in "中文".encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(&utf16, &bytes).expect("写 UTF-16LE");
    let loaded = DiskFiles
        .read(&utf16.to_string_lossy())
        .expect("读 UTF-16LE");
    assert_eq!(loaded.text, "中文");
    assert_eq!(loaded.format.encoding, Encoding::Utf16Le, "FF FE 要识别成 UTF-16 LE");

    let gbk = dir.join("gbk.sql");
    let source = "-- 注释\nSELECT '中文'";
    let (encoded, _, _) = encoding_rs::GBK.encode(source);
    fs::write(&gbk, encoded.as_ref()).expect("写 GBK");
    let loaded = DiskFiles.read(&gbk.to_string_lossy()).expect("读 GBK");
    assert_eq!(loaded.text, source);
    assert_eq!(loaded.format.encoding, Encoding::Gbk, "非法 UTF-8 要回落到 GBK");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn size_exists_and_missing_path_report_the_truth() {
    let dir = temp_dir("meta");
    let path = dir.join("a.sql");
    let path_text = path.to_string_lossy().to_string();

    assert!(!DiskFiles.exists(&path_text));
    let error = DiskFiles.size(&path_text).unwrap_err();
    assert!(error.message().contains(&path_text), "错误里要带路径");

    DiskFiles
        .write(&path_text, "abc", FileFormat::default())
        .expect("写入");
    assert!(DiskFiles.exists(&path_text));
    assert_eq!(DiskFiles.size(&path_text).expect("大小"), 3);
    let _ = fs::remove_dir_all(&dir);
}

// ---- 项目端口 ---------------------------------------------------------------------------------

#[test]
fn project_reports_root_and_lock_from_the_workbench() {
    let dir = temp_dir("project");
    let shared = Shared::new();
    let port = WorkbenchProject::new(shared.clone());

    assert!(port.root().is_none());
    assert!(!port.is_open());
    assert!(!port.read_only());

    *shared.project.borrow_mut() = Some(project::ui::OpenProject::new(dir.clone(), "p"));
    assert_eq!(
        port.root().as_deref(),
        Some(dir.to_string_lossy().as_ref())
    );
    assert!(port.is_open());

    shared.project_ui.borrow_mut().read_only = true;
    assert!(port.read_only());
    assert!(port.locked());
    let _ = fs::remove_dir_all(&dir);
}

// ---- 元数据端口 ---------------------------------------------------------------------------------

fn column(name: &str, data_type: &str, nullable: bool, pk: bool) -> shared::meta::ColumnDetail {
    use std::collections::HashMap;
    shared::meta::ColumnDetail {
        name: name.to_string(),
        data_type: data_type.to_string(),
        nullable,
        is_primary_key: pk,
        is_foreign_key: false,
        references: None,
        ordinal: 0,
        default_value: None,
        comment: None,
        is_identity: false,
        identity_generation: None,
        collation: None,
        extra: HashMap::new(),
    }
}

/// 在临时项目根里装满导航缓存：`rdb` 下两个 schema，`public` 里两张表，`orders` 两列
fn seed_nav_cache(root: &str, conn: &str) {
    use shared::meta::{NodeInfo, SchemaObjectKind};
    let cache = database::cache::NavCache::open(conn, Some(root)).expect("打开导航缓存");
    cache.put_schemas("rdb", &["public".to_string(), "analytics".to_string()]);
    let sid = cache.schema_id("rdb", "public").expect("schema 有 id");
    cache.put_objects(
        sid,
        &[
            NodeInfo::new("orders", SchemaObjectKind::Table),
            NodeInfo::new("users", SchemaObjectKind::Table),
        ],
    );
    cache.put_columns(
        sid,
        "orders",
        &[column("id", "bigint", false, true), column("note", "text", true, false)],
    );
}

/// 等后台装载完成（端口首调返回空是契约，装载在后台线程）
fn wait_until<T>(mut read: impl FnMut() -> Vec<T>) -> Vec<T> {
    for _ in 0..200 {
        let got = read();
        if !got.is_empty() {
            return got;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Vec::new()
}

#[test]
fn metadata_tables_and_columns_come_from_the_nav_cache() {
    let dir = temp_dir("nav");
    let root = dir.to_string_lossy().to_string();
    seed_nav_cache(&root, "c1");

    let shared = Shared::new();
    *shared.project.borrow_mut() = Some(project::ui::OpenProject::new(dir.clone(), "p"));
    let port = WorkbenchMetadata::new(shared);

    // 首调：未加载 → 空 vec（契约原文），装载在后台
    let first = port.tables("c1", None);
    assert!(first.is_empty(), "未加载不该阻塞等待");
    let mut tables = wait_until(|| port.tables("c1", None));
    tables.sort_by_key(|a| (a.schema.clone(), a.name.clone()));
    assert_eq!(
        tables,
        vec![
            TableInfo { schema: Some("public".to_string()), name: "orders".to_string() },
            TableInfo { schema: Some("public".to_string()), name: "users".to_string() },
        ]
    );

    // 按 schema 过滤：analytics 里没有对象 → 空
    assert!(wait_until(|| port.tables("c1", Some("analytics"))).is_empty());

    let orders = TableInfo { schema: Some("public".to_string()), name: "orders".to_string() };
    let columns = wait_until(|| port.columns("c1", &orders));
    assert_eq!(
        columns,
        vec![
            ColumnInfo { name: "id".to_string(), type_name: "bigint".to_string(), nullable: false, primary_key: true },
            ColumnInfo { name: "note".to_string(), type_name: "text".to_string(), nullable: true, primary_key: false },
        ]
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn metadata_reports_empty_for_a_connection_the_cache_never_saw() {
    let dir = temp_dir("nav_ghost");
    let shared = Shared::new();
    *shared.project.borrow_mut() = Some(project::ui::OpenProject::new(dir.clone(), "p"));
    let port = WorkbenchMetadata::new(shared);

    // 缓存里没有这条连接：装载完就是空（不造项、不 panic）
    let tables = wait_until(|| port.tables("ghost", None));
    assert!(tables.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

// ---- 历史端口 ---------------------------------------------------------------------------------

fn history_record(sql: &str) -> engine::persistence::history_store::SqlHistoryRecord {
    engine::persistence::history_store::SqlHistoryRecord {
        id: "h1".to_string(),
        sql: sql.to_string(),
        conn_id: None,
        db_type: None,
        channel: None,
        sources: None,
        lineage: None,
        driver_id: None,
        executed_at: chrono::Utc::now(),
        duration_ms: Some(12),
        success: Some(true),
        error_message: None,
        rows_affected: None,
        rows_returned: Some(1),
        is_favorite: false,
    }
}

#[test]
fn history_projection_takes_title_from_the_first_line_and_keeps_the_timestamp() {
    let at = chrono::Utc::now();
    let mut record = history_record("  SELECT 1\nFROM t");
    record.executed_at = at;
    let entry = project_history(&record);
    assert_eq!(entry.code, "  SELECT 1\nFROM t");
    assert_eq!(entry.title, "SELECT 1");
    assert_eq!(entry.at_ms, at.timestamp_millis());
}

#[test]
fn history_port_delegates_reads_and_writes_to_the_hooks() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::new(RefCell::new(Vec::new()));
    let seen_read = Rc::clone(&seen);
    let seen_write = Rc::clone(&recorded);
    let port = WorkbenchHistory::with_hooks(
        Arc::new(move |limit| {
            seen_read.borrow_mut().push(limit);
            vec![HistoryEntry { title: "SELECT 1".to_string(), code: "SELECT 1".to_string(), at_ms: 5 }]
        }),
        Arc::new(move |entry| {
            seen_write.borrow_mut().push(entry.code.clone());
            Err(editor_model::contract::ContractError::new("磁盘满"))
        }),
    );

    let entries = port.recent(7);
    assert_eq!(seen.borrow().as_slice(), &[7]);
    assert_eq!(entries.len(), 1);

    // `record` 在契约上不返回错误：写失败不该 panic（面板侧另有重试/提示口）
    port.record(HistoryEntry { title: "x".to_string(), code: "SELECT 2".to_string(), at_ms: 6 });
    assert_eq!(recorded.borrow().as_slice(), &["SELECT 2".to_string()]);
}

#[test]
fn history_port_hands_the_panel_query_straight_to_the_storage() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let seen_page = Rc::clone(&seen);
    let favorites = Rc::new(RefCell::new(Vec::new()));
    let favorites_hook = Rc::clone(&favorites);
    let port = WorkbenchHistory::with_hooks(
        Arc::new(|_| Vec::new()),
        Arc::new(|_| Ok(())),
    )
    .with_panel_hooks(
        Arc::new(move |query: &editor_model::history::HistoryQuery, limit, offset| {
            seen_page
                .borrow_mut()
                .push((query.db_type.clone(), query.success, limit, offset));
            Ok(Vec::new())
        }),
        Arc::new(|id| {
            if id == "rec-1" {
                Ok(())
            } else {
                Err(editor_model::contract::ContractError::new("没有这条记录"))
            }
        }),
        Arc::new(|| Err(editor_model::contract::ContractError::new("历史文件不可写"))),
    )
    .with_favorite_hook(Arc::new(move |id, on| {
        favorites_hook.borrow_mut().push((id.to_string(), on));
        if id == "rec-1" {
            Ok(())
        } else {
            Err(editor_model::contract::ContractError::new("没有这条记录"))
        }
    }));

    // 条件原样透传：面板只翻页 / 换筛选，不做二次加工
    let query = editor_model::history::HistoryQuery {
        db_type: Some("mysql".to_string()),
        success: Some(false),
        ..editor_model::history::HistoryQuery::default()
    };
    port.page(&query, 200, 400).expect("空页不是错误");
    assert_eq!(
        seen.borrow().as_slice(),
        &[(Some("mysql".to_string()), Some(false), 200, 400)]
    );

    // 删除 / 清空的失败必须变成 `ContractError`（面板据此提示，不能静默成功）
    assert!(port.remove("rec-1").is_ok());
    let refused = port.remove("rec-2").expect_err("没有的记录要报错");
    assert!(refused.to_string().contains("没有这条记录"), "{refused}");
    assert!(port.clear().is_err());

    // 收藏写口同样只做转交；失败也必须是 `ContractError`
    assert!(port.set_favorite("rec-1", true).is_ok());
    assert!(port.set_favorite("rec-9", false).is_err());
    assert_eq!(
        favorites.borrow().as_slice(),
        &[("rec-1".to_string(), true), ("rec-9".to_string(), false)]
    );
}
// ---- 环境端口 ---------------------------------------------------------------------------------

#[test]
fn env_port_lists_the_given_snapshot_and_refuses_to_guess_unknown_ids() {
    let port = WorkbenchEnv::with_envs(vec![
        EnvInfo { id: "python".to_string(), label: "Python".to_string(), kind: "python".to_string(), command: "py".to_string(), installed: true },
        EnvInfo { id: "rscript".to_string(), label: "R".to_string(), kind: "rscript".to_string(), command: "Rscript".to_string(), installed: false },
    ]);

    assert_eq!(port.list().len(), 2);
    let python = port.get("python").expect("按 id 找得到");
    assert_eq!(python.command, "py");
    assert!(python.installed);
    // 找不到就是 None：不兜底到第一项
    assert!(port.get("julia").is_none());
}

#[test]
fn env_probe_treats_a_missing_command_as_not_installed() {
    assert!(!rds_app::editor_ports::env::probe_version("rds-surely-missing-binary-xyz"));
}

// ---- 内核端口 ---------------------------------------------------------------------------------

fn spec(id: &str, label: &str, language: rds_kernel::KernelLanguage, ready: bool) -> rds_kernel::KernelSpec {
    rds_kernel::KernelSpec {
        id: id.to_string(),
        display_name: label.to_string(),
        language,
        command: "python".to_string(),
        ready,
        note: if ready { None } else { Some("未安装 ipykernel") },
        launch: rds_kernel::KernelLaunch {
            argv: vec!["python".to_string(), "-m".to_string(), "ipykernel_launcher".to_string()],
            env: Vec::new(),
            interrupt_mode: rds_kernel::KernelInterruptMode::Message,
        },
    }
}

#[test]
fn kernel_port_reports_only_ready_kernels_with_language_keys() {
    let port = WorkbenchKernels::with_specs(vec![
        spec("ks:python3", "Python 3.12", rds_kernel::KernelLanguage::Python, true),
        spec("ks:ir", "IRkernel", rds_kernel::KernelLanguage::R, true),
        spec("ks:julia", "Julia 1.10", rds_kernel::KernelLanguage::Julia, false),
    ]);

    assert_eq!(
        port.list(),
        vec![
            KernelInfo { id: "ks:python3".to_string(), label: "Python 3.12".to_string(), language: "python".to_string() },
            KernelInfo { id: "ks:ir".to_string(), label: "IRkernel".to_string(), language: "r".to_string() },
        ]
    );
}

#[test]
fn kernel_restart_is_refused_with_a_readable_reason_until_sessions_exist() {
    let port = WorkbenchKernels::with_specs(vec![spec("ks:python3", "Python 3.12", rds_kernel::KernelLanguage::Python, true)]);
    let error = port.restart("ks:python3").expect_err("本版没有内核会话，重启如实拒绝");
    assert!(error.message().contains("内核"), "原因要说人话：{}", error.message());
    assert!(!error.is_retryable(), "重试也不会成功，别让界面自动重试");
}

// ---- 生产装配 ---------------------------------------------------------------------------------

#[test]
fn assemble_fills_all_seven_slots_from_a_workbench_shared() {
    let shared = Shared::new();
    let ports = rds_app::editor_ports::assemble(&shared).expect("七个口应当一次装满");
    // 空工作台：连接清单为空、没有打开项目——端口如实回答，不兜底造项
    assert!(ports.connection.list().is_empty());
    assert!(ports.project.root().is_none());
    assert!(!ports.project.read_only());
}
// ---- 执行桥 -----------------------------------------------------------------------------------

#[test]
fn sql_bridge_maps_engine_values_to_cells_and_pads_missing_column_types() {
    use rds_app::editor_ports::sql::{cell, table};
    use shared::models::{QueryResult, Value};

    let mut result = QueryResult::empty();
    result.columns = vec!["id".to_string(), "note".to_string()];
    // 只给一列类型：第二列按空串（不在翻译层编类型名）
    result.column_types = vec!["Int64".to_string()];
    result.payload = shared::models::QueryPayload::Rows(vec![vec![Value::Int(7), Value::Null], vec![Value::Int(8), Value::Bytes(vec![1, 2, 3])]]);

    let data = table(result, true).expect("列宽一致");
    assert!(data.truncated());
    let columns: Vec<_> = data.columns().iter().map(|c| (c.name().to_string(), c.type_name().to_string())).collect();
    assert_eq!(columns, vec![("id".to_string(), "Int64".to_string()), ("note".to_string(), String::new())]);

    // NULL 与空串必须分得开；二进制只留长度
    assert_eq!(cell(Value::Null), editor_model::result::CellValue::Null);
    assert_eq!(cell(Value::Text(String::new())), editor_model::result::CellValue::Text(String::new()));
    assert_eq!(cell(Value::Bytes(vec![1, 2, 3])), editor_model::result::CellValue::Bytes(editor_model::result::BlobRef::new(vec![1, 2, 3])));
}

#[test]
fn sql_bridge_moves_text_values_without_copying_the_string_buffer() {
    use rds_app::editor_ports::sql::cell;
    use shared::models::Value;

    let text = "一段足够长、必然在堆上分配的文本".repeat(4);
    let before = text.as_ptr();
    match cell(Value::Text(text)) {
        editor_model::result::CellValue::Text(after) => {
            assert_eq!(after.as_ptr(), before, "文本值应 move，不得 clone 出第二份堆缓冲");
            assert_eq!(after, "一段足够长、必然在堆上分配的文本".repeat(4));
        }
        other => panic!("文本值应保持 Text 变体，实际：{other:?}"),
    }
}

#[test]
fn sql_bridge_refuses_a_row_whose_width_does_not_match_the_columns() {
    use rds_app::editor_ports::sql::table;
    use shared::models::{QueryResult, Value};

    let mut result = QueryResult::empty();
    result.columns = vec!["a".to_string(), "b".to_string()];
    result.column_types = vec!["Int64".to_string(), "Utf8".to_string()];
    // 少一列：#翻译层 bug 不能被网格吞掉
    result.payload = shared::models::QueryPayload::Rows(vec![vec![Value::Int(1)]]);

    let error = table(result, false).expect_err("行宽不符要报错");
    assert!(error.message().contains('列') || error.message().contains("column"), "{}", error.message());
}
// ---- 执行通道 ---------------------------------------------------------------------------------

/// 把 SQL 原文回声成单格表：能证明"请求里的代码确实走到了端口"，不需要真库
struct EchoGateway;

impl editor_services::sql::executor::SqlGateway for EchoGateway {
    fn query(
        &self,
        conn_id: &str,
        sql: &str,
    ) -> Result<editor_model::result::TableData, editor_model::contract::ContractError> {
        let table = editor_model::result::TableData::new(
            vec![editor_model::result::Column::new("echo", "Text")],
            vec![vec![editor_model::result::CellValue::Text(format!("{conn_id}|{sql}"))]],
            false,
        )
        .map_err(|shape| editor_model::contract::ContractError::new(shape.to_string()))?;
        Ok(table)
    }
}

#[test]
fn exec_channel_registers_all_three_chains_and_runs_one_query_end_to_end() {
    use editor_model::channel::ExecChannel;
    use editor_model::contract::exec::{ExecEvent, ExecRequest};
    use editor_model::ids::{ConnRef, DocumentId};
    use editor_model::lang::registry::SQL;
    use editor_model::result::Outcome;
    use editor_model::session::{BackendKind, ExecTarget};
    use rds_app::editor_ports::exec::{assemble_exec, SCRIPT_TIMEOUT_MS};

    let exec = assemble_exec(std::sync::Arc::new(EchoGateway), ExecChannel::Source, SCRIPT_TIMEOUT_MS)
        .expect("执行通道要能装配");
    // 装配自检：两类后端都得在（缺一类就是启动日志里的错）
    assert_eq!(
        exec.registered(),
        vec![
            BackendKind::Connection,
            BackendKind::Kernel,
            BackendKind::Process
        ],
        "三条执行链都要装：连接 / 内核（空快照时 available=false，但后端在位）/ 进程"
    );

    let service = exec.service();
    assert!(!service.is_busy(), "刚装配完不该有在跑的东西");

    let request = ExecRequest::new(
        DocumentId::new("doc-exec"),
        "cell-1",
        ExecTarget::Connection(ConnRef::new("conn-1")),
        SQL,
        "select 42",
    );
    let plan = service.submit(request).expect("第一次提交不该被拒");
    assert!(plan.is_immediate(), "没有在跑的东西，应该是立即开跑");

    // 真正的执行发生在另一条 runtime 的线程上：这里只能等事件。
    // 通道会先交 `Started`（排队结束，见 `ExecEvent` 文档）、完成时才交 `Finished`——
    // 所以要找的是**终态**事件，不能「pop 一个就断言是 Finished」：那样只要 `Started`
    // 先到就 panic（实测偶发：`期望 Finished，实际 Started { document: doc-exec … }`，
    // 只是事件顺序，不是通道丢结果）。`envelope()` 只有终态才有。
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let event = loop {
        if let Some(event) = service.drain().into_iter().find(|e| e.envelope().is_some()) {
            break event;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "执行通道五秒内没有交回终态事件"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let ExecEvent::Finished { envelope, .. } = &event else {
        panic!("期望 Finished，实际 {event:?}");
    };
    assert_eq!(envelope.document().as_str(), "doc-exec");
    assert_eq!(envelope.handle(), "cell-1");
    match envelope.outcome() {
        Outcome::Table(table) => {
            assert_eq!(table.columns()[0].name(), "echo");
            // 连接 id 与代码都原样传到了端口，没有被中间层改写
            assert_eq!(
                table.rows()[0][0],
                editor_model::result::CellValue::Text("conn-1|select 42".to_string())
            );
        }
        other => panic!("期望表格，实际 {other:?}"),
    }
}

#[test]
fn exec_channel_reports_the_write_refusal_when_the_channel_does_not_allow_source_writes() {
    use editor_model::channel::ExecChannel;
    use editor_model::contract::exec::ExecRequest;
    use editor_model::ids::{ConnRef, DocumentId};
    use editor_model::lang::registry::SQL;
    use editor_model::result::Outcome;
    use editor_model::session::ExecTarget;
    use rds_app::editor_ports::exec::{assemble_exec, SCRIPT_TIMEOUT_MS};

    let exec = assemble_exec(std::sync::Arc::new(EchoGateway), ExecChannel::Accelerated, SCRIPT_TIMEOUT_MS)
        .expect("执行通道要能装配");
    let service = exec.service();
    let request = ExecRequest::new(
        DocumentId::new("doc-exec"),
        "cell-2",
        ExecTarget::Connection(ConnRef::new("conn-1")),
        SQL,
        "delete from t",
    );
    service.submit(request).expect("通道闸是执行期的判断，不是提交期的");

    // 同上：要的是**终态**事件（`Started` 可能先到，`envelope()` 只有终态才有）
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let event = loop {
        if let Some(event) = service.drain().into_iter().find(|e| e.envelope().is_some()) {
            break event;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "执行通道五秒内没有交回终态事件"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let editor_model::contract::exec::ExecEvent::Finished { envelope, .. } = &event else {
        panic!("期望 Finished，实际 {event:?}");
    };
    // 加速档不许写源库：端口根本没被调到，原因就是通道闸那句话
    match envelope.outcome() {
        Outcome::Error(message) => {
            assert_eq!(message, &ExecChannel::Accelerated.write_refusal_reason().to_string())
        }
        other => panic!("期望错误，实际 {other:?}"),
    }
}

/// 【C6e】引擎执行产出 → 回执：表之外的两项伴随事实只做搬运——
/// 审计徽标问引擎的成品文案，影响行数照抄驱动报的数（没报就是 `None`，不编 0）。
#[test]
fn the_engine_outcome_carries_affected_rows_and_the_audit_badge_as_is() {
    use engine::services::sql_service::{AuditMark, SqlExecuteResult};
    use rds_app::editor_ports::sql::outcome;
    use shared::models::{QueryResult, Value};

    let mut result = QueryResult::empty();
    result.columns = vec!["a".to_string()];
    result.column_types = vec!["Int64".to_string()];
    result.payload = shared::models::QueryPayload::Rows(vec![vec![Value::Int(7)]]);
    result.affected_rows = Some(3);

    let audited = outcome(SqlExecuteResult {
        result: result.clone(),
        elapsed_ms: 12,
        truncated: false,
        audit: AuditMark {
            written: true,
            environment: Some("prod".to_string()),
        },
        applied: None,
    }, None)
    .expect("行宽一致");
    assert_eq!(audited.affected_rows, Some(3), "驱动报了就带回");
    assert_eq!(
        audited.audit.as_deref(),
        Some("已记入审计 · prod"),
        "徽标是引擎的成品文案，桥不改写"
    );
    assert_eq!(audited.table.rows().len(), 1);

    // 没写审计（档位没开 / 缓存命中）：没有徽标，不凭空说「已记入审计」
    let plain = outcome(SqlExecuteResult {
        result: result.clone(),
        elapsed_ms: 12,
        truncated: false,
        audit: AuditMark::default(),
        applied: None,
    }, None)
    .expect("行宽一致");
    assert_eq!(plain.audit, None);

    // 驱动没报影响行数：缺省，不编 0
    result.affected_rows = None;
    let unreported = outcome(SqlExecuteResult {
        result,
        elapsed_ms: 12,
        truncated: true,
        audit: AuditMark::default(),
        applied: None,
    }, None)
    .expect("行宽一致");
    assert_eq!(unreported.affected_rows, None);
    assert!(unreported.table.truncated(), "截断标记照搬引擎");
}
