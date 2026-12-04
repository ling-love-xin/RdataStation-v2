// 责任: 断言 v1 每文档会话 → v2 两层元数据的折算口径——光标偏移换算成行列、缩进/高度
// 的旧库哨兵不当用户偏好、连接落本机记忆、结果布局拆串、幂等跳过、sidecar 旧字段只抄不删。
//
// 只用系统临时目录；全局库一律不碰（行对象手工构造）。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use editor_model::contract::svc::MetaPort;
use engine::persistence::workbench_context_store::EditorContext;
use rds_app::editor_meta_migrate::{import_row, import_rows, position_of, project_row};
use rds_app::editor_ports::meta::WorkbenchMeta;

// ---- 夹具 -----------------------------------------------------------------------------------

fn temp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "rds-editor-meta-migrate-{}-{}-{}",
        std::process::id(),
        tag,
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&dir).expect("临时目录可建");
    dir
}

fn seed_file(root: &Path, relative: &str, content: &str) -> String {
    let file = root.join(relative);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).expect("文件目录可建");
    }
    fs::write(&file, content).expect("文件可写");
    file.to_string_lossy().to_string()
}

fn row(id: &str, content: &str) -> EditorContext {
    EditorContext {
        id: id.to_string(),
        connection_id: String::new(),
        mode: "sql".into(),
        channel: "source".into(),
        content: content.into(),
        cursor_position: 0,
        selection_start: None,
        selection_end: None,
        toolbar: String::new(),
        schema: String::new(),
        tab_size: 2,
        hard_tabs: false,
        result_height: 20.0,
        result_column_order: String::new(),
        result_column_widths: String::new(),
        result_column_hidden: String::new(),
        result_column_frozen: String::new(),
        updated_at_ms: 1_764_000_000_000,
        result_saved_filter: String::new(),
    }
}

// ---- 纯函数：偏移换算与逐行折算 ---------------------------------------------------------------

#[test]
fn a_byte_offset_maps_to_a_zero_based_line_and_char_column() {
    // "select 1;\nselect 2;" —— 第二行第 1 列的字节偏移是 10
    let text = "select 1;\nselect 2;";
    let spot = position_of(text, 10);
    assert_eq!(spot.line, 1);
    assert_eq!(spot.column, 0);
    assert_eq!(position_of(text, 7).line, 0);
    assert_eq!(position_of(text, 7).column, 7);
    // 末尾之后
    assert_eq!(position_of(text, 999).line, 1);
    assert_eq!(position_of(text, 999).column, 9);
}

#[test]
fn a_byte_offset_inside_a_multibyte_char_snaps_back_to_a_char_boundary() {
    // "中文" 两个字符 6 字节：偏移 1 落在第一个字符中间
    let shot = position_of("中文", 1);
    assert_eq!(shot.line, 0);
    assert_eq!(shot.column, 0, "不 panic，也不把半个字符算一列");

    let text = "a 中 b"; // `a` ` ` 之后才是 3 字节的「中」
    let spot = position_of(text, 4);
    assert_eq!(spot.line, 0);
    assert_eq!(spot.column, 2, "偏移落进「中」内部时收到它之前，且按字符数列");
    let after = position_of(text, 5);
    assert_eq!(after.column, 3, "「中」之后一列");
}

#[test]
fn the_legacy_rows_defaults_are_not_written_as_user_preferences() {
    let plain = row("d:/sql/a.sql", "select 1;");
    let (portable, local) = project_row(&plain);
    assert!(portable.is_empty(), "tab_size=2 / hard_tabs=false 是旧库默认，不当用户设置");
    assert!(local.result.is_empty(), "高度 20 是「没拖过」的语义默认");

    let mut custom = row("d:/sql/a.sql", "select 1;");
    custom.tab_size = 4;
    custom.hard_tabs = true;
    let (portable, _) = project_row(&custom);
    assert_eq!(portable.tab_size, Some(4));
    assert_eq!(portable.hard_tabs, Some(true));
}

#[test]
fn a_binding_a_cursor_and_a_schema_become_local_memory() {
    let mut legacy = row("d:/sql/orders.sql", "select 1;\nselect 2;");
    legacy.connection_id = "P_orders".into();
    legacy.cursor_position = 10;
    legacy.selection_start = Some(0);
    legacy.selection_end = Some(9);
    legacy.schema = "analytics".into();

    let (_, local) = project_row(&legacy);
    let memory = local.last_used.expect("连接落本机记忆");
    assert_eq!(memory.id, "P_orders");
    assert_eq!(memory.label, "", "旧库没有显示名，不编一个");
    assert_eq!(memory.at_ms, legacy.updated_at_ms);
    assert_eq!(local.cursor.expect("光标"), editor_model::meta::types::CursorSpot { line: 1, column: 0 });
    assert_eq!(local.selection.expect("选区").start, 0);
    assert_eq!(local.schema.as_deref(), Some("analytics"));
}

#[test]
fn the_result_layout_is_split_from_the_comma_strings_and_fake_heights_stay_unset() {
    let mut legacy = row("d:/sql/orders.sql", "select 1;");
    legacy.result_column_order = "name,id".into();
    legacy.result_column_widths = "name=120,id=80.5".into();
    legacy.result_column_hidden = "secret".into();
    legacy.result_column_frozen = "id".into();
    legacy.result_height = 32.5;
    legacy.result_saved_filter = r#"{"filter":"id in (1,2)"}"#.into();

    let (_, local) = project_row(&legacy);
    let layout = local.result;
    assert_eq!(layout.column_order, vec!["name".to_string(), "id".to_string()]);
    assert_eq!(layout.column_widths.len(), 2);
    assert_eq!(layout.column_widths[0], ("name".to_string(), 120.0));
    assert_eq!(layout.column_hidden, vec!["secret".to_string()]);
    assert_eq!(layout.column_frozen, vec!["id".to_string()]);
    assert_eq!(layout.height, Some(32.5));
    assert_eq!(layout.saved_filter.as_deref(), Some(r#"{"filter":"id in (1,2)"}"#));

    // 旧桥接层的假高度 18 同样不当用户偏好
    let mut fake = row("d:/sql/orders.sql", "select 1;");
    fake.result_height = 18.0;
    let (_, local) = project_row(&fake);
    assert_eq!(local.result.height, None);
}

#[test]
fn a_broken_width_string_is_ignored_whole() {
    let mut legacy = row("d:/sql/orders.sql", "select 1;");
    legacy.result_column_widths = "name=120,bad".into();
    let (_, local) = project_row(&legacy);
    assert!(local.result.column_widths.is_empty(), "坏串宁可回默认档");
}

// ---- 落盘：幂等与"只抄不删" ---------------------------------------------------------------

#[test]
fn import_writes_local_memory_once_and_skips_on_the_second_pass() {
    let project = temp_dir("once");
    let meta = WorkbenchMeta::with_root(Some(project.clone()));
    let path = seed_file(&project, "queries/orders.sql", "select 1;\n");
    let mut legacy = row(&path, "select 1;\n");
    legacy.connection_id = "P_orders".into();
    legacy.cursor_position = 10;
    legacy.schema = "public".into();

    assert!(import_row(&meta, &legacy).expect("首轮导入"), "首轮应写盘");
    let snapshot = meta.snapshot(&path).expect("快照可读");
    assert_eq!(snapshot.local.schema.as_deref(), Some("public"));
    assert_eq!(snapshot.local.last_used.expect("记忆").id, "P_orders");

    assert!(
        !import_row(&meta, &legacy).expect("二轮导入"),
        "本机层已有内容就跳过（新编辑器写的比旧行新）"
    );
}

#[test]
fn the_sidecar_legacy_last_connection_lands_in_local_while_the_file_stays_untouched() {
    let project = temp_dir("sidecar");
    let meta = WorkbenchMeta::with_root(Some(project.clone()));
    let path = seed_file(&project, "queries/old.sql", "select 1;\n");

    // 模拟 v1 sidecar：只有 file-meta 的 last_connection（没有 editor.doc 段）
    let sidecar = file_meta::meta_path(std::path::Path::new(&path));
    let shell = file_meta::FileMeta {
        last_connection: Some("legacy-conn".into()),
        ..Default::default()
    };
    fs::write(&sidecar, serde_json::to_string_pretty(&shell).unwrap()).expect("sidecar 可写");
    let before = fs::read(&sidecar).expect("可读");

    let legacy = row(&path, "select 1;\n");
    assert!(import_row(&meta, &legacy).expect("导入"), "应把旧连接抄进本机层");

    let snapshot = meta.snapshot(&path).expect("快照可读");
    assert_eq!(
        snapshot.local.last_used.expect("本机记忆").id,
        "legacy-conn",
        "sidecar 的旧字段经快照兜底后落盘到本机层"
    );
    assert_eq!(
        fs::read(&sidecar).expect("可读"),
        before,
        "sidecar 一个字都不改（旧编辑器还要读它）"
    );
}

#[test]
fn a_batch_reports_counts_and_keeps_going_after_one_bad_row() {
    let project = temp_dir("batch");
    let meta = WorkbenchMeta::with_root(Some(project.clone()));
    let good = seed_file(&project, "queries/ok.sql", "select 1;\n");
    let rows = vec![
        {
            let mut legacy = row(&good, "select 1;\n");
            legacy.schema = "public".into();
            legacy
        },
        // 键指向一个不存在的目录 + 空内容：`save_local` 仍能写（目录会建），
        // 这里只验证计数与"不中断后续行"
        {
            let mut legacy = row("Z:/nowhere/never.sql", "");
            legacy.connection_id = "P_other".into();
            legacy
        },
    ];

    let summary = import_rows(&meta, &rows, usize::MAX);
    assert_eq!(summary.total, 2);
    assert_eq!(summary.remaining, 0);
    assert!(summary.imported >= 1, "至少第一行落盘");
    assert_eq!(summary.imported + summary.skipped + summary.failed.len(), 2);
    assert!(summary.line().contains("旧会话导入"), "摘要可直接写日志：{}", summary.line());
}

#[test]
fn a_start_limit_counts_real_writes_so_the_next_start_moves_on() {
    let project = temp_dir("limit");
    let meta = WorkbenchMeta::with_root(Some(project.clone()));
    let first = seed_file(&project, "queries/a.sql", "select 1;\n");
    let second = seed_file(&project, "queries/b.sql", "select 2;\n");
    let mut rows = vec![row(&first, "select 1;\n"), row(&second, "select 2;\n")];
    rows[0].schema = "public".into();
    rows[1].schema = "analytics".into();

    // 第一轮上限 1：只写 a；b 计进剩余
    let summary = import_rows(&meta, &rows, 1);
    assert_eq!(summary.imported, 1);
    assert_eq!(summary.remaining, 1);
    assert!(summary.line().contains("剩余 1（下次启动继续）"), "{}", summary.line());
    assert!(meta.snapshot(&first).expect("快照").local.schema.is_some());
    assert!(meta.snapshot(&second).expect("快照").local.schema.is_none(), "b 还没写");

    // 第二轮上限 1：a 已存在只算跳过（不占名额），b 真正落盘
    let summary = import_rows(&meta, &rows, 1);
    assert_eq!(summary.skipped, 1, "已导过的行算跳过，不重写");
    assert_eq!(summary.imported, 1);
    assert_eq!(summary.remaining, 0, "跳过不占上限，b 本轮就能导进来");
    assert_eq!(
        meta.snapshot(&second).expect("快照").local.schema.as_deref(),
        Some("analytics")
    );

    // 第三轮：两行都已存在，一次写入都没有
    let summary = import_rows(&meta, &rows, 1);
    assert_eq!((summary.imported, summary.skipped, summary.remaining), (0, 2, 0));
}

#[test]
fn the_switch_treats_off_values_as_off_and_anything_else_as_on() {
    use rds_app::editor_meta_migrate::{switch_on_from, ENV_SWITCH};
    assert!(!switch_on_from(Some("0")));
    assert!(!switch_on_from(Some("OFF")));
    assert!(!switch_on_from(Some(" false ")));
    assert!(!switch_on_from(Some("no")));
    assert!(switch_on_from(Some("1")));
    assert!(switch_on_from(Some("yes")));
    assert!(switch_on_from(Some("")));
    assert!(switch_on_from(None), "没设 = 默认开");
    assert_eq!(ENV_SWITCH, "RDS_EDITOR_META_IMPORT");
}
