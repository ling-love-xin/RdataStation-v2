// 责任: editor-model 的 L1 单测（.rdsnote 落盘形状、v1 迁移、语言解析与不可持久化执行源）。

use rds_editor_model::cell::{
    self, Cell, CellFile, CellSpec, ExecSourceFile, NOTEBOOK_VERSION, NoteError, NoteSessionFile,
    NotebookFile,
};
use rds_editor_model::ids::{ConnRef, KernelRef, LangId};
use rds_editor_model::session::{ExecTarget, RunSpec};

/// 测试用的"注册表"：只认三种语言
fn resolve(key: &str) -> Option<LangId> {
    match key {
        "sql" => Some(LangId::new("sql")),
        "python" => Some(LangId::new("python")),
        "markdown" => Some(LangId::new("markdown")),
        _ => None,
    }
}

fn sql_cell(id: &str, body: &str) -> Cell {
    Cell::new(id, CellSpec::new(LangId::new("sql")), body)
}

#[test]
fn round_trip_preserves_cells() {
    let cells = vec![
        sql_cell("c1", "select 1;"),
        Cell::new(
            "c2",
            CellSpec::new(LangId::new("markdown")),
            "# 说明\n第二行",
        ),
    ];
    let file = NotebookFile::from_cells(NoteSessionFile::default(), &cells)
        .expect("连接/内核以外没有覆盖");
    let json = file.to_json().expect("序列化");

    let back = cell::parse(&json).expect("解析");
    assert_eq!(back.version, NOTEBOOK_VERSION);
    let restored = back.into_cells(resolve).expect("语言都在注册表里");
    assert_eq!(restored, cells, "id / 语言 / 正文必须原样往返");
}

#[test]
fn json_shape_matches_legacy_layout() {
    let cells = vec![sql_cell("c1", "select 1;")];
    let file = NotebookFile::from_cells(NoteSessionFile::default(), &cells).expect("no override");
    let json = file.to_json().expect("serialize");

    assert!(json.contains("\"version\": 2"), "顶层版本号要落盘");
    assert!(json.contains("\"language\": \"sql\""), "语言存持久化键");
    assert!(
        !json.contains("execution_source"),
        "继承会话时该字段应被省略（老文件里 null 与缺省等价）"
    );
    assert!(
        json.contains("\"id\": \"default\""),
        "默认会话 id 与老口径一致"
    );
}

#[test]
fn exec_override_serializes_with_kind_tag() {
    let mut cell = sql_cell("c1", "select 1;");
    cell.set_spec(
        CellSpec::new(LangId::new("sql")).with_override(ExecTarget::Connection(ConnRef::new("c1"))),
    );
    let file = CellFile::from_cell(&cell).expect("连接可持久化");
    assert_eq!(
        file.execution_source,
        Some(ExecSourceFile::Connection("c1".to_string()))
    );

    let json = serde_json::to_string(&file).expect("serialize");
    assert!(
        json.contains("\"kind\":\"connection\"") && json.contains("\"id\":\"c1\""),
        "执行源用 tag=kind / content=id 的扁平形状：{json}"
    );

    let back = CellFile {
        execution_source: Some(ExecSourceFile::Kernel("k1".to_string())),
        ..file
    };
    let cell = back.into_cell(resolve).expect("kernel 可还原");
    match cell.spec().exec_override() {
        Some(ExecTarget::Kernel(k)) => assert_eq!(k.as_str(), "k1"),
        other => panic!("执行源还原错误：{other:?}"),
    }
}

#[test]
fn process_override_is_refused_not_dropped() {
    let cell = Cell::new(
        "c1",
        CellSpec::new(LangId::new("python"))
            .with_override(ExecTarget::Process(RunSpec::new("python"))),
        "print(1)",
    );
    let err = CellFile::from_cell(&cell).expect_err("本地进程不能写进笔记");
    match err {
        NoteError::ProcessNotPersistable(id) => assert_eq!(id, "c1"),
        other => panic!("错误类型不对：{other:?}"),
    }
}

#[test]
fn v1_file_migrates_kind_to_language() {
    // v1：kind: "sql" | "text"，没有 execution_source
    let json = r#"{
      "version": 1,
      "session": { "id": "default" },
      "cells": [
        { "id": "c1", "kind": "sql", "body": "select 1;" },
        { "id": "c2", "kind": "text", "body": "备注文本" }
      ]
    }"#;
    let file = cell::parse(json).expect("v1 应被迁移");
    assert_eq!(file.version, NOTEBOOK_VERSION, "读进来就落在当前版本");
    assert_eq!(file.cells[0].language, "sql");
    assert_eq!(
        file.cells[1].language, "markdown",
        "v1 的 text 一律迁移为 markdown"
    );
    assert!(file.cells[1].execution_source.is_none());

    let cells = file.into_cells(resolve).expect("注册表里有 sql / markdown");
    assert_eq!(cells.len(), 2);
    assert_eq!(cells[0].id(), "c1");
    assert_eq!(cells[1].spec().lang().as_str(), "markdown");
}

#[test]
fn unknown_and_missing_version_are_errors() {
    let err = cell::parse(r#"{"version": 99, "cells": []}"#).expect_err("未知版本必须拒绝");
    assert_eq!(err, NoteError::UnknownVersion(99));

    let err = cell::parse(r#"{"cells": []}"#).expect_err("没有版本号必须拒绝");
    assert_eq!(err, NoteError::MissingVersion);

    let err = cell::parse("not json").expect_err("坏 JSON 必须拒绝");
    assert!(matches!(err, NoteError::Json(_)));
}

#[test]
fn unregistered_language_is_an_error_naming_the_key() {
    let json = r#"{"version": 2, "session": {"id": "default"}, "cells": [{"id": "c1", "language": "r", "body": "x <- 1"}]}"#;
    let file = cell::parse(json).expect("JSON 合法");
    let err = file.into_cells(resolve).expect_err("r 未注册");
    assert_eq!(
        err,
        NoteError::UnknownLanguage("r".to_string()),
        "错误要说出是哪个键"
    );
}

#[test]
fn order_and_unicode_survive_round_trip() {
    let cells = vec![
        sql_cell("c3", "select '郑州';"),
        sql_cell("c1", "select 1;"),
        sql_cell("c2", "line1\r\nline2\ttab"),
    ];
    let file = NotebookFile::from_cells(NoteSessionFile::default(), &cells).expect("no override");
    let back = cell::parse(&file.to_json().expect("serialize")).expect("parse");
    let restored = back.into_cells(resolve).expect("resolve");
    assert_eq!(
        restored, cells,
        "顺序（新建顺序，不是排序）与文本必须逐字保留"
    );
}

#[test]
fn empty_notebook_is_valid() {
    let file = NotebookFile::from_cells(NoteSessionFile::default(), &[]).expect("空笔记合法");
    let back = cell::parse(&file.to_json().expect("serialize")).expect("parse");
    assert!(back.cells.is_empty());
    assert!(back.into_cells(resolve).expect("resolve").is_empty());
}

#[test]
fn cell_spec_inherit_vs_override() {
    let inherit = CellSpec::new(LangId::new("sql"));
    assert!(inherit.is_inherited());
    assert!(inherit.exec_override().is_none());

    let overridden = CellSpec::new(LangId::new("python"))
        .with_override(ExecTarget::Kernel(KernelRef::new("k1")));
    assert!(!overridden.is_inherited());
    assert_eq!(overridden.lang().as_str(), "python");
}

#[test]
fn body_and_spec_can_be_replaced_without_changing_id() {
    let mut cell = sql_cell("c1", "select 1;");
    cell.set_body("select 2;");
    cell.set_spec(CellSpec::new(LangId::new("python")));
    assert_eq!(cell.id(), "c1", "改正文/换语言不得换身份");
    assert_eq!(cell.body(), "select 2;");
    assert_eq!(cell.spec().lang().as_str(), "python");
}
