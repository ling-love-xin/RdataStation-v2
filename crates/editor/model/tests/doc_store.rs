// 责任: editor-model 的 L1 单测（文档元数据与文档集合的行为合同，无 GPUI / 无 tokio）。

use std::path::PathBuf;

use rds_editor_model::doc::{Doc, Encoding, Newline};
use rds_editor_model::ids::DocumentId;
use rds_editor_model::store::{DocumentStore, OpenOutcome, StoreError};

fn doc(id: &str, path: Option<&str>) -> Doc {
    Doc::new(DocumentId::new(id), path.map(PathBuf::from))
}

#[test]
fn open_activates_the_document() {
    let mut s = DocumentStore::new();
    assert!(s.is_empty());
    assert_eq!(s.open(doc("a", Some("a.sql"))), OpenOutcome::Opened);
    assert_eq!(s.len(), 1);
    assert_eq!(s.active_id().map(|i| i.as_str()), Some("a"));
    assert_eq!(
        s.active()
            .and_then(|d| d.path())
            .map(|p| p.to_string_lossy().to_string()),
        Some("a.sql".into())
    );
}

#[test]
fn reopen_same_id_does_not_overwrite() {
    let mut s = DocumentStore::new();
    s.open(doc("a", Some("a.sql")));
    s.touch(&DocumentId::new("a")).unwrap();
    // 第二次打开同一 id：只激活，不能把刚改过的 rev 抹掉
    assert_eq!(
        s.open(doc("a", Some("elsewhere.sql"))),
        OpenOutcome::AlreadyOpen
    );
    let d = s.get(&DocumentId::new("a")).unwrap();
    assert_eq!(d.rev(), 1);
    assert_eq!(
        d.path().map(|p| p.to_string_lossy().to_string()),
        Some("a.sql".into())
    );
}

#[test]
fn untitled_ids_are_unique_and_sequential() {
    let mut s = DocumentStore::new();
    let a = s.new_untitled();
    let b = s.new_untitled();
    assert_ne!(a, b);
    assert_eq!(a.as_str(), "untitled-1");
    assert_eq!(b.as_str(), "untitled-2");
    assert_eq!(s.active_id(), Some(&b));
    assert!(s.get(&a).unwrap().path().is_none());
}

#[test]
fn close_non_active_keeps_active() {
    let mut s = DocumentStore::new();
    s.open(doc("a", None));
    s.open(doc("b", None));
    s.open(doc("c", None));
    s.activate(&DocumentId::new("c")).unwrap();
    let closed = s.close(&DocumentId::new("a")).unwrap();
    assert_eq!(closed.id().as_str(), "a");
    assert_eq!(s.active_id().map(|i| i.as_str()), Some("c"));
    assert_eq!(s.len(), 2);
}

#[test]
fn close_active_falls_to_next_then_prev() {
    let mut s = DocumentStore::new();
    s.open(doc("a", None));
    s.open(doc("b", None));
    s.open(doc("c", None));

    // 关中间的 b：激活顺延到同位置的下一个（c）
    s.activate(&DocumentId::new("b")).unwrap();
    s.close(&DocumentId::new("b")).unwrap();
    assert_eq!(s.active_id().map(|i| i.as_str()), Some("c"));

    // 关末尾的 c：没有下一个，回退到前一个（a）
    s.close(&DocumentId::new("c")).unwrap();
    assert_eq!(s.active_id().map(|i| i.as_str()), Some("a"));

    // 关唯一剩下的 a：激活位清空
    s.close(&DocumentId::new("a")).unwrap();
    assert!(s.active_id().is_none());
    assert!(s.is_empty());
}

#[test]
fn touch_bumps_rev_and_dirty_until_saved() {
    let mut s = DocumentStore::new();
    s.open(doc("a", None));
    let id = DocumentId::new("a");

    assert_eq!(s.get(&id).unwrap().rev(), 0);
    assert!(!s.get(&id).unwrap().is_dirty());

    assert_eq!(s.touch(&id).unwrap(), 1);
    assert!(s.get(&id).unwrap().is_dirty());

    s.mark_saved(&id).unwrap();
    assert!(!s.get(&id).unwrap().is_dirty());
    assert_eq!(s.get(&id).unwrap().saved_rev(), 1);

    // 再改一次又脏；撤销回原文本不会自动变干净（保守语义，见 doc.rs）
    assert_eq!(s.touch(&id).unwrap(), 2);
    assert!(s.get(&id).unwrap().is_dirty());
}

#[test]
fn save_as_keeps_identity() {
    let mut s = DocumentStore::new();
    let id = DocumentId::new("a");
    s.open(doc("a", Some("old.sql")));
    s.touch(&id).unwrap();
    s.save_as(&id, PathBuf::from("new.sql")).unwrap();

    // id 不变、rev 不变、路径变了 —— 这正是 v1 用路径当 id 时出问题的地方
    assert_eq!(s.active_id().map(|i| i.as_str()), Some("a"));
    assert_eq!(s.get(&id).unwrap().rev(), 1);
    assert_eq!(
        s.get(&id)
            .unwrap()
            .path()
            .map(|p| p.to_string_lossy().to_string()),
        Some("new.sql".into())
    );
    assert!(s.contains(&id));
}

#[test]
fn unknown_document_is_an_explicit_error() {
    let mut s = DocumentStore::new();
    let id = DocumentId::new("absent");
    assert!(matches!(
        s.activate(&id),
        Err(StoreError::UnknownDocument(_))
    ));
    assert!(matches!(s.touch(&id), Err(StoreError::UnknownDocument(_))));
    assert!(matches!(
        s.mark_saved(&id),
        Err(StoreError::UnknownDocument(_))
    ));
    assert!(matches!(
        s.save_as(&id, PathBuf::from("x")),
        Err(StoreError::UnknownDocument(_))
    ));
    assert!(matches!(s.close(&id), Err(StoreError::UnknownDocument(_))));
}

#[test]
fn encoding_and_newline_defaults_and_labels() {
    let mut s = DocumentStore::new();
    s.open(doc("a", None));
    let d = s.active().unwrap();
    assert_eq!(d.encoding(), Encoding::Utf8);
    assert_eq!(d.encoding().label(), "UTF-8");
    assert_eq!(d.newline(), Newline::Lf);
    assert_eq!(d.newline().label(), "LF");
    assert_eq!(Encoding::Gbk.label(), "GBK");
    assert_eq!(Newline::Crlf.label(), "CRLF");
}

#[test]
fn docs_preserve_open_order() {
    let mut s = DocumentStore::new();
    for id in ["c", "a", "b"] {
        s.open(doc(id, None));
    }
    let order: Vec<&str> = s.docs().iter().map(|d| d.id().as_str()).collect();
    assert_eq!(order, vec!["c", "a", "b"]);
}
