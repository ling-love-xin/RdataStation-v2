// 责任: `SavedDoc` 的判据自证——值不值得落库、偏移怎么钳、路径键怎么归一、外来键怎么拒。

use std::path::PathBuf;

use rds_editor_model::channel::ExecChannel;
use rds_editor_model::ids::LangId;
use rds_editor_model::recovery::SavedDoc;
use rds_editor_model::spec::DocSpec;
use rds_editor_model::toolbar::{ToolbarItemId, ToolbarLayout};

fn doc(path: Option<&str>) -> SavedDoc {
    SavedDoc {
        key: path
            .map(|raw| SavedDoc::key_of(&PathBuf::from(raw)))
            .unwrap_or_default(),
        path: path.map(PathBuf::from),
        spec: DocSpec::single(LangId::new("sql")),
        channel: ExecChannel::Source,
        connection: None,
        content: String::new(),
        cursor: 0,
        selection: None,
        schema: None,
        tab_size: None,
        hard_tabs: None,
        toolbar: None,
    }
}

/// 未命名文档恒不恢复；空文档 + 全默认也不落库（否则每次开 app 都多一条空记录）
#[test]
fn an_empty_untitled_scratch_is_never_worth_saving() {
    assert!(
        !doc(Some("D:/proj/a.sql")).worth_saving(),
        "空内容 + 光标 0 + 默认缩进 + 无 schema：不该落库"
    );

    let mut untitled = doc(None);
    untitled.content = "select 1".into();
    untitled.cursor = 8;
    assert!(
        !untitled.worth_saving(),
        "未命名文档即使有内容也不恢复：重启后没有『某份没名字的文档』"
    );
}

/// 旧判据的每一条理由都必须单独成立（去掉结果集存档那一项）
#[test]
fn every_documented_reason_alone_keeps_the_snapshot() {
    let reasons: [(&str, Box<dyn Fn(&mut SavedDoc)>); 5] = [
        (
            "内容非空白",
            Box::new(|d: &mut SavedDoc| d.content = " x".to_string()),
        ),
        ("光标不在 0", Box::new(|d: &mut SavedDoc| d.cursor = 1)),
        (
            "有选区",
            Box::new(|d: &mut SavedDoc| d.selection = Some((0, 0))),
        ),
        (
            "绑了 schema",
            Box::new(|d: &mut SavedDoc| d.schema = Some("public".to_string())),
        ),
        (
            "缩进显式非默认",
            Box::new(|d: &mut SavedDoc| d.tab_size = Some(4)),
        ),
    ];

    for (reason, apply) in reasons {
        let mut snapshot = doc(Some("D:/proj/a.sql"));
        apply(&mut snapshot);
        assert!(snapshot.worth_saving(), "理由『{reason}』应当足以落库");
    }

    let mut tabs = doc(Some("D:/proj/a.sql"));
    tabs.hard_tabs = Some(true);
    assert!(tabs.worth_saving(), "理由『制表符缩进』应当足以落库");

    // 「存的就是默认值」不算理由：否则每次启动都会把一份默认快照当会话恢复
    let mut plain_defaults = doc(Some("D:/proj/a.sql"));
    plain_defaults.tab_size = Some(2);
    plain_defaults.hard_tabs = Some(false);
    assert!(
        !plain_defaults.worth_saving(),
        "缩进等于默认值不构成落库理由"
    );

    // 工具栏布局同理：只有显式非默认才算"用户花时间排过"
    let mut default_toolbar = doc(Some("D:/proj/a.sql"));
    default_toolbar.toolbar = Some(ToolbarLayout::default_layout().encode());
    assert!(
        !default_toolbar.worth_saving(),
        "工具栏等于出厂布局不构成落库理由"
    );

    let mut custom_toolbar = doc(Some("D:/proj/a.sql"));
    let mut layout = ToolbarLayout::default_layout();
    assert!(layout.set_visible(ToolbarItemId::ExecBatch, true));
    custom_toolbar.toolbar = Some(layout.encode());
    assert!(custom_toolbar.worth_saving(), "排过的工具栏必须落库");
}

/// 恢复时偏移一律钳到当前文本长度：两端各自钳，不交换
#[test]
fn offsets_are_clamped_to_the_current_text_length() {
    let mut stale = doc(Some("D:/proj/a.sql"));
    stale.content = "select 1\nselect 2".into();
    stale.cursor = 99;
    stale.selection = Some((7, 120));

    let fitted = stale.fitted(4);
    assert_eq!(fitted.cursor, 4, "光标必须钳到末尾");
    assert_eq!(
        fitted.selection,
        Some((4, 4)),
        "选区两端各自钳到末尾，不交换、不丢弃"
    );
    assert_eq!(fitted.content, stale.content, "钳制只动偏移，不动文本");

    // 长度够用时原样返回（不误伤合法会话）
    let mut legal = doc(Some("D:/proj/a.sql"));
    legal.content = "select 1\nselect 2".into();
    legal.cursor = 7;
    legal.selection = Some((0, 7));
    assert_eq!(
        legal.fitted(legal.content.len()),
        legal,
        "长度够用时必须原样回放"
    );
}

/// 路径键：分隔符归一，Windows 再转小写（大小写不敏感的文件系统）
#[test]
fn path_keys_normalise_separators_and_windows_case() {
    let key = SavedDoc::key_of(&PathBuf::from("D:\\Proj\\a.SQL"));
    assert!(!key.contains('\\'), "分隔符必须统一成 /：{key}");
    if cfg!(windows) {
        assert_eq!(key, "d:/proj/a.sql", "Windows 上路径键必须小写");
    } else {
        assert_eq!(key, "D:/Proj/a.SQL", "非 Windows 保留原大小写");
    }
}

/// 存储里读回的键必须与它自己的路径同源，否则不能按这个键找文档
#[test]
fn a_foreign_key_is_rejected() {
    let own = doc(Some("D:/proj/a.sql"));
    assert!(own.key_matches_path(), "自己算出来的键必须自洽");

    let mut foreign = own.clone();
    foreign.key.push_str("-other");
    assert!(!foreign.key_matches_path(), "键与路径不同源必须报否");

    let untitled = doc(None);
    assert!(
        !untitled.key_matches_path(),
        "没有路径就没有『同源』可言，一律报否"
    );
}
