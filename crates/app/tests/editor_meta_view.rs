// 责任: 断言属性面板扩组的数据层——给定一个真实文件，两层元数据（便携 sidecar / 本机缓存）
// 与文件头声明被摊成"组 + 行"，来源标签与空态正确；只读，不写任何载体。
//
// 只用系统临时目录，不碰用户项目、不碰全局库。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use editor_model::contract::svc::MetaPort;
use editor_model::meta::types::{
    BindingIntent, Bookmark, ConnFingerprint, CursorSpot, DocMeta, LastUsed, LocalDocState, Pinned,
};
use rds_app::editor_meta_view::groups;
use rds_app::editor_ports::meta::WorkbenchMeta;
use shared::doc_meta_view::{MetaGroup, MetaOrigin};

// ---- 夹具 -----------------------------------------------------------------------------------

fn temp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "rds-editor-meta-view-{}-{}-{}",
        std::process::id(),
        tag,
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&dir).expect("临时目录可建");
    dir
}

fn seed_file(root: &Path, relative: &str, content: &str) -> PathBuf {
    let file = root.join(relative);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).expect("文件目录可建");
    }
    fs::write(&file, content).expect("文件可写");
    file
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
                anchor: String::new(),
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

fn group_like<'a>(groups: &'a [MetaGroup], prefix: &str) -> Option<&'a MetaGroup> {
    groups.iter().find(|group| group.title.starts_with(prefix))
}

fn value_of<'a>(group: &'a MetaGroup, label: &str) -> Option<&'a str> {
    group
        .rows
        .iter()
        .find(|row| row.label == label)
        .map(|row| row.value.as_str())
}

// ---- 空态 / 来源 -----------------------------------------------------------------------------

#[test]
fn a_file_without_editor_metadata_only_reports_where_metadata_would_live() {
    let project = temp_dir("empty");
    let meta = WorkbenchMeta::with_root(Some(project.clone()));
    let file = seed_file(&project, "queries/plain.sql", "select 1;\n");

    let groups = groups(&file, &meta);

    assert_eq!(groups.len(), 1, "没有内容就不该画空组");
    let origin = group_like(&groups, "来源").expect("来源组始终给出");
    assert!(
        value_of(origin, "便携 sidecar")
            .expect("有路径")
            .contains("尚未生成")
    );
    assert!(
        value_of(origin, "本机缓存")
            .expect("有路径")
            .contains("尚未生成")
    );
    assert_eq!(
        value_of(origin, "版本").expect("有版本"),
        "schema_version 2"
    );
    assert!(
        origin
            .rows
            .iter()
            .all(|row| row.origin == MetaOrigin::Derived)
    );
}

// ---- 文档 / 绑定 / 声明 ----------------------------------------------------------------------

#[test]
fn portable_metadata_becomes_document_and_binding_groups() {
    let project = temp_dir("portable");
    let meta = WorkbenchMeta::with_root(Some(project.clone()));
    // 书签只对草稿箱文件持久化（铁律），这条测试看的就是含书签的文档组
    let file = seed_file(&project, "scratchpad/queries/orders.sql", "select 1;\n");
    let key = file.to_string_lossy().to_string();
    meta.save_doc(&key, &rich_meta()).expect("便携层可写");

    let groups = groups(&file, &meta);

    let doc = group_like(&groups, "文档").expect("文档组");
    assert_eq!(value_of(doc, "语言"), Some("sql"));
    assert_eq!(value_of(doc, "编码"), Some("utf-8"));
    assert_eq!(value_of(doc, "换行"), Some("lf"));
    assert_eq!(value_of(doc, "缩进"), Some("4 空格"));
    assert_eq!(value_of(doc, "书签"), Some("2 处"));
    assert_eq!(value_of(doc, "review"), Some("第 3 行（有锚点）"));
    assert_eq!(value_of(doc, "书签 2"), Some("第 9 行"));

    let binding = group_like(&groups, "绑定").expect("绑定组");
    assert_eq!(
        value_of(binding, "声明连接"),
        Some("pg 生产（postgres/sales）")
    );
    assert_eq!(
        value_of(binding, "钉住"),
        Some("conn-pg · pg 生产（postgres/sales）")
    );

    let origin = group_like(&groups, "来源").expect("来源组");
    assert!(
        value_of(origin, "便携 sidecar")
            .expect("有路径")
            .contains("存在")
    );
}

#[test]
fn in_file_declarations_are_read_from_the_head_comment_block() {
    let project = temp_dir("declaration");
    let meta = WorkbenchMeta::with_root(Some(project.clone()));
    let file = seed_file(
        &project,
        "queries/bound.sql",
        "-- @rds:connection=pg-prod\n-- @rds:env=py39\nselect 1;\n",
    );

    let groups = groups(&file, &meta);

    let declared = group_like(&groups, "文件内声明").expect("有声明就该有组");
    assert_eq!(value_of(declared, "连接"), Some("pg-prod"));
    assert_eq!(value_of(declared, "环境"), Some("py39"));
    assert!(
        declared
            .rows
            .iter()
            .all(|row| row.origin == MetaOrigin::Portable)
    );
}

#[test]
fn declarations_after_the_first_comment_block_are_ignored() {
    let project = temp_dir("declaration-late");
    let meta = WorkbenchMeta::with_root(Some(project.clone()));
    let file = seed_file(
        &project,
        "queries/late.sql",
        "select 1;\n-- @rds:connection=pg-prod\n",
    );

    let groups = groups(&file, &meta);
    assert!(
        group_like(&groups, "文件内声明").is_none(),
        "非文件头注释块里的声明不生效"
    );
}

// ---- 记忆 ------------------------------------------------------------------------------------

#[test]
fn local_memory_reports_last_connection_cursor_and_layout() {
    let project = temp_dir("memory");
    let meta = WorkbenchMeta::with_root(Some(project.clone()));
    let file = seed_file(&project, "queries/orders.sql", "select 1;\n");
    let key = file.to_string_lossy().to_string();

    let state = LocalDocState {
        last_used: Some(LastUsed {
            id: "conn-pg".into(),
            label: "pg 生产".into(),
            fingerprint: None,
            at_ms: 1_764_000_000_000,
        }),
        cursor: Some(CursorSpot { line: 0, column: 0 }),
        selection: Some(editor_model::meta::types::Selection { start: 0, end: 9 }),
        execution_mode: Some("current".into()),
        last_line: Some(1),
        schema: Some("public".into()),
        ..LocalDocState::default()
    };
    meta.save_local(&key, &state).expect("本机层可写");

    let groups = groups(&file, &meta);

    let memory = group_like(&groups, "记忆").expect("记忆组");
    let last = value_of(memory, "上次连接").expect("上次连接");
    assert!(last.starts_with("pg 生产 于 "), "实际：{last}");
    assert_eq!(value_of(memory, "光标"), Some("第 1 行 第 1 列"));
    assert_eq!(value_of(memory, "选区"), Some("0 – 9"));
    assert_eq!(value_of(memory, "执行模式"), Some("current"));
    assert_eq!(value_of(memory, "上次执行行"), Some("第 2 行"));
    assert_eq!(value_of(memory, "schema"), Some("public"));
    assert!(
        memory
            .rows
            .iter()
            .all(|row| row.origin == MetaOrigin::Local)
    );

    let origin = group_like(&groups, "来源").expect("来源组");
    assert!(
        value_of(origin, "本机缓存")
            .expect("有路径")
            .contains("存在")
    );
}

#[test]
fn a_file_that_was_never_seen_reads_as_no_content_but_still_names_the_carriers() {
    let project = temp_dir("unseen");
    let meta = WorkbenchMeta::with_root(Some(project.clone()));
    let file = project.join("queries/never-written.sql");

    let groups = groups(&file, &meta);
    assert_eq!(groups.len(), 1, "只有来源组");
    assert!(group_like(&groups, "来源").is_some());
}
