// 责任: 断言文档元数据端口的两条载体（便携 sidecar / 本机 `.RSmeta/doc-meta`）的读写口径——
// 往返一致、旧字段只读兜底、清空即清理、别人的 key 不被误删、本机层不在项目内落到应用数据根。
//
// 只用系统临时目录，不碰用户项目、不碰全局库。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use editor_model::contract::svc::MetaPort;
use editor_model::meta::codec::EXTRA_DOC;
use editor_model::meta::types::{
    BindingIntent, Bookmark, ConnFingerprint, DocMeta, LocalDocState, Pinned,
};
use rds_app::editor_ports::meta::WorkbenchMeta;

// ---- 夹具 -----------------------------------------------------------------------------------

fn temp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "rds-editor-meta-{}-{}-{}",
        std::process::id(),
        tag,
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&dir).expect("临时目录可建");
    dir
}

/// 在项目里放一个文件并返回它的路径字符串
fn seed_file(root: &Path, relative: &str) -> String {
    let file = root.join(relative);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).expect("文件目录可建");
    }
    fs::write(&file, "select 1;\n").expect("文件可写");
    file.to_string_lossy().to_string()
}

fn fingerprint() -> ConnFingerprint {
    ConnFingerprint {
        dialect: "postgres".into(),
        endpoint_digest: "0123456789abcdef".into(),
        database: Some("sales".into()),
        label: "pg 生产".into(),
    }
}

fn rich_meta() -> DocMeta {
    DocMeta {
        language: Some("sql".into()),
        encoding: Some("utf-8".into()),
        newline: Some("lf".into()),
        tab_size: Some(4),
        hard_tabs: Some(false),
        bookmarks: vec![
            Bookmark {
                line: 3,
                label: "review".into(),
                anchor: "abc123".into(),
            },
            Bookmark {
                line: 9,
                label: String::new(),
                anchor: "def456".into(),
            },
        ],
        binding: Some(BindingIntent {
            declared: Some(fingerprint()),
            pinned: Some(Pinned {
                id: "conn-pg".into(),
                fingerprint: Some(fingerprint()),
            }),
        }),
        ..DocMeta::default()
    }
}

// ---- 便携层 ---------------------------------------------------------------------------------

#[test]
fn portable_round_trip_keeps_legacy_bookmarks_and_schema_version() {
    let project = temp_dir("portable");
    let store = WorkbenchMeta::with_root(Some(project.clone()));
    // 书签只对草稿箱文件持久化（铁律），往返测试必须走草稿箱路径。
    let path = seed_file(&project, "scratchpad/queries/orders.sql");
    let meta = rich_meta();

    store.save_doc(&path, &meta).expect("便携层可写");

    // 与草稿箱自身元数据同源：集中目录，不是文件旁
    let sidecar = scratchpad::sidecar_path_for(&project, "queries/orders.sql");
    assert!(sidecar.exists(), "草稿箱文件的 sidecar 落在集中元数据目录");
    assert!(
        !file_meta::meta_path(std::path::Path::new(&path)).exists(),
        "不再往草稿目录写 .{{name}}.meta.json"
    );
    let shell: file_meta::FileMeta =
        serde_json::from_str(&fs::read_to_string(&sidecar).expect("sidecar 可读")).expect("合法 JSON");
    assert_eq!(
        shell.schema_version,
        file_meta::FileMeta::default().schema_version,
        "不得改动 file-meta 的 schema_version（归档 hash 会失配）"
    );
    assert_eq!(shell.bookmarks.len(), 2, "旧字段 bookmarks 同步一份");
    assert_eq!(shell.bookmarks[0].line, 3);
    assert_eq!(shell.bookmarks[0].label, "review");
    assert!(shell.extra.contains_key(EXTRA_DOC), "新语义进编辑器命名空间");

    let snapshot = store.snapshot(&path).expect("快照可读");
    assert_eq!(snapshot.portable, meta, "往返一致（含书签锚点与绑定意图）");
    assert!(snapshot.local.is_empty());
}

#[test]
fn bookmarks_of_project_files_land_in_the_project_db() {
    let project = temp_dir("db-bookmarks");
    let store = WorkbenchMeta::with_root(Some(project.clone()));
    // 项目内、但不在 `scratchpad/` 下：书签进项目库，不进 sidecar
    let path = seed_file(&project, "queries/orders.sql");
    let meta = rich_meta();

    store.save_doc(&path, &meta).expect("书签可落库");

    let sidecar = file_meta::meta_path(std::path::Path::new(&path));
    let shell: file_meta::FileMeta =
        serde_json::from_str(&fs::read_to_string(&sidecar).expect("sidecar 可读")).expect("合法 JSON");
    assert!(shell.bookmarks.is_empty(), "普通文件的书签不再写 sidecar 旧字段");
    assert!(shell.extra.contains_key(EXTRA_DOC), "编码 / 换行 / 绑定意图仍写");

    assert!(
        project.join(".RSmeta").join("project.db").exists(),
        "书签落在项目库 .RSmeta/project.db"
    );

    // 换一个端口实例（模拟重开工作台）：书签从库里读回，其余便携字段照旧
    let reopened = WorkbenchMeta::with_root(Some(project.clone()));
    let snapshot = reopened.snapshot(&path).expect("快照可读");
    assert_eq!(snapshot.portable.bookmarks, meta.bookmarks, "跨实例复现书签");
    assert_eq!(snapshot.portable.encoding.as_deref(), Some("utf-8"));

    // 清空书签 = 删行，不留空记录
    let mut cleared = meta.clone();
    cleared.bookmarks.clear();
    reopened.save_doc(&path, &cleared).expect("清书签");
    let after = reopened.snapshot(&path).expect("快照可读");
    assert!(after.portable.bookmarks.is_empty(), "清空后读回为空");
    assert_eq!(after.portable.encoding.as_deref(), Some("utf-8"), "其余字段不受影响");
}

#[test]
fn bookmarks_left_in_a_legacy_sidecar_are_read_once_for_migration() {
    let project = temp_dir("legacy-bookmarks");
    let store = WorkbenchMeta::with_root(Some(project.clone()));
    let path = seed_file(&project, "queries/legacy.sql");
    let sidecar = file_meta::meta_path(std::path::Path::new(&path));

    // 旧版把非草稿箱书签写进文件旁 sidecar
    let shell = file_meta::FileMeta {
        bookmarks: vec![file_meta::Bookmark {
            line: 7,
            label: "old".into(),
        }],
        ..Default::default()
    };
    fs::write(&sidecar, serde_json::to_string_pretty(&shell).expect("可编码")).expect("可写");

    let snapshot = store.snapshot(&path).expect("快照可读");
    assert_eq!(snapshot.portable.bookmarks.len(), 1, "库里没有时用旧 sidecar 兜底");
    assert_eq!(snapshot.portable.bookmarks[0].line, 7);
    assert!(snapshot.portable.bookmarks[0].anchor.is_empty(), "旧记录没有行锚");

    // 下次保存即入库，同时把 sidecar 的旧书签清掉
    store.save_doc(&path, &snapshot.portable).expect("迁移写回");
    let again = store.snapshot(&path).expect("快照可读");
    assert_eq!(again.portable.bookmarks.len(), 1, "迁移后仍可读");
}

#[test]
fn bookmarks_of_files_outside_any_project_are_session_only() {
    let outside = temp_dir("outside-bookmarks");
    let file = outside.join("one-off.sql");
    fs::write(&file, "select 1;\n").expect("可写");
    let path = file.to_string_lossy().to_string();
    let store = WorkbenchMeta::with_root(None);

    store.save_doc(&path, &rich_meta()).expect("其余字段照写");
    let snapshot = store.snapshot(&path).expect("快照可读");
    assert!(snapshot.portable.bookmarks.is_empty(), "项目外没有归属库，书签不落盘");
    assert_eq!(
        snapshot.portable.encoding.as_deref(),
        Some("utf-8"),
        "其余便携字段不受影响"
    );
}

#[test]
fn clearing_portable_removes_the_sidecar_it_created() {
    let project = temp_dir("clear");
    let store = WorkbenchMeta::with_root(Some(project.clone()));
    let path = seed_file(&project, "queries/plain.sql");
    let sidecar = file_meta::meta_path(std::path::Path::new(&path));

    store.save_doc(&path, &rich_meta()).expect("先写");
    assert!(sidecar.exists());
    store.save_doc(&path, &DocMeta::default()).expect("再清");
    assert!(!sidecar.exists(), "没有别人的 key 时整个 sidecar 应被清理");

    let snapshot = store.snapshot(&path).expect("缺失不报错");
    assert!(snapshot.is_empty());
}

#[test]
fn clearing_the_editor_segment_keeps_foreign_keys() {
    let project = temp_dir("foreign");
    let store = WorkbenchMeta::with_root(Some(project.clone()));
    let path = seed_file(&project, "queries/shared.sql");
    let sidecar = file_meta::meta_path(std::path::Path::new(&path));

    // 草稿箱先写了自己的 key（模拟同目录 sidecar 的共用方）
    let mut shell = file_meta::FileMeta::default();
    shell
        .extra
        .insert("scratchpad.file".to_string(), serde_json::json!({ "tag": "hot" }));
    fs::write(&sidecar, serde_json::to_string_pretty(&shell).expect("可编码")).expect("可写");

    store.save_doc(&path, &rich_meta()).expect("编辑器段可写");
    store.save_doc(&path, &DocMeta::default()).expect("编辑器段可清");

    assert!(sidecar.exists(), "别人的 key 还在，文件不能删");
    let shell: file_meta::FileMeta =
        serde_json::from_str(&fs::read_to_string(&sidecar).expect("可读")).expect("合法 JSON");
    assert!(!shell.extra.contains_key(EXTRA_DOC), "编辑器段已移除");
    assert!(shell.extra.contains_key("scratchpad.file"), "草稿箱段原样保留");
    assert!(shell.bookmarks.is_empty());
}

#[test]
fn legacy_last_connection_is_read_as_memory_without_writing_back() {
    let project = temp_dir("legacy");
    let store = WorkbenchMeta::with_root(Some(project.clone()));
    let path = seed_file(&project, "queries/old.sql");
    let sidecar = file_meta::meta_path(std::path::Path::new(&path));

    let shell = file_meta::FileMeta {
        last_connection: Some("conn-legacy".into()),
        ..Default::default()
    };
    fs::write(&sidecar, serde_json::to_string_pretty(&shell).expect("可编码")).expect("可写");
    let before = fs::read_to_string(&sidecar).expect("可读");

    let snapshot = store.snapshot(&path).expect("快照可读");
    let last = snapshot.local.last_used.expect("旧字段兜底成本机记忆");
    assert_eq!(last.id, "conn-legacy");
    assert!(snapshot.portable.is_empty(), "旧字段不升级为绑定意图");

    assert_eq!(
        fs::read_to_string(&sidecar).expect("可读"),
        before,
        "读路径不得回写 sidecar"
    );
}

// ---- 本机层 ---------------------------------------------------------------------------------

#[test]
fn local_state_lands_under_project_doc_meta() {
    let project = temp_dir("local");
    let store = WorkbenchMeta::with_root(Some(project.clone()));
    let path = seed_file(&project, "queries/orders.sql");

    let mut state = LocalDocState::default();
    state.view.font_size = Some(13.0);
    state.cursor = Some(editor_model::meta::types::CursorSpot { line: 4, column: 2 });
    store.save_local(&path, &state).expect("本机层可写");

    let expected = project
        .join(".RSmeta")
        .join("doc-meta")
        .join("queries")
        .join("orders.sql.json");
    assert!(expected.exists(), "项目内按相对路径分层落盘");
    let snapshot = store.snapshot(&path).expect("快照可读");
    assert_eq!(snapshot.local, state);

    store.save_local(&path, &LocalDocState::default()).expect("可清");
    assert!(!expected.exists(), "空状态删除本机缓存文件");
}

#[test]
fn local_state_for_outside_files_lands_in_the_data_root() {
    let outside = temp_dir("outside");
    let file = outside.join("one-off.sql");
    fs::write(&file, "select 1;\n").expect("可写");
    let path = file.to_string_lossy().to_string();

    let store = WorkbenchMeta::with_root(None);
    let mut state = LocalDocState::default();
    state.view.font_size = Some(12.0);
    store.save_local(&path, &state).expect("项目外可写");

    let dir = paths::data_dir().join(".RSmeta").join("doc-meta");
    let entries: Vec<_> = fs::read_dir(&dir)
        .expect("数据根可读")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        entries.iter().any(|name| name.ends_with(".json")),
        "项目外的本机层应落在应用数据根: {entries:?}"
    );
    let snapshot = store.snapshot(&path).expect("快照可读");
    assert_eq!(snapshot.local, state);
    assert!(snapshot.portable.is_empty());
}

#[test]
fn snapshot_of_an_unseen_file_is_empty() {
    let project = temp_dir("empty");
    let store = WorkbenchMeta::with_root(Some(project.clone()));
    let path = seed_file(&project, "fresh.sql");
    let snapshot = store.snapshot(&path).expect("缺失不报错");
    assert!(snapshot.is_empty());
}
