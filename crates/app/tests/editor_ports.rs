// 责任: 断言 C 类三个真端口（连接 / 文件 / 项目）的行为口径——快照读、建连回写、编码嗅探、原子替换。
//
// 不碰真连接管理器（建连换成记账闭包）、不碰真项目（`Shared` 手填），文件只用系统临时目录。

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use editor_model::contract::svc::{ConnectionPort, FilePort, ProjectPort};
use rds_app::editor_ports::connections::WorkbenchConnections;
use rds_app::editor_ports::files::DiskFiles;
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

    DiskFiles.write(&path_text, "SELECT 1").expect("首次写入");
    DiskFiles.write(&path_text, "SELECT 2").expect("覆盖写入");
    assert_eq!(DiskFiles.read(&path_text).expect("读回"), "SELECT 2");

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
    assert_eq!(
        DiskFiles.read(&utf8_bom.to_string_lossy()).expect("读 BOM"),
        "SELECT 1"
    );

    let utf16 = dir.join("utf16.sql");
    let mut bytes = vec![0xFFu8, 0xFE];
    for unit in "中文".encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(&utf16, &bytes).expect("写 UTF-16LE");
    assert_eq!(
        DiskFiles.read(&utf16.to_string_lossy()).expect("读 UTF-16LE"),
        "中文"
    );

    let gbk = dir.join("gbk.sql");
    let source = "-- 注释\nSELECT '中文'";
    let (encoded, _, _) = encoding_rs::GBK.encode(source);
    fs::write(&gbk, encoded.as_ref()).expect("写 GBK");
    assert_eq!(
        DiskFiles.read(&gbk.to_string_lossy()).expect("读 GBK"),
        source
    );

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

    DiskFiles.write(&path_text, "abc").expect("写入");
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
