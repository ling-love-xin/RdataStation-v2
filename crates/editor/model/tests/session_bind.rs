// 责任: editor-model 的 L1 单测（会话绑定默认值 / 合法组合矩阵 / RunSpec 数据合同）。

use std::collections::BTreeMap;
use std::path::PathBuf;

use rds_editor_model::ids::{ConnRef, KernelRef};
use rds_editor_model::session::{
    BackendKind, BindError, ExecTarget, Presentation, ResultShape, RunSpec, SessionBind,
};

fn conn() -> ExecTarget {
    ExecTarget::Connection(ConnRef::new("c1"))
}

fn kernel() -> ExecTarget {
    ExecTarget::Kernel(KernelRef::new("k1"))
}

fn process() -> ExecTarget {
    ExecTarget::Process(RunSpec::new("python").with_args(["-u", "a.py"]))
}

#[test]
fn default_is_readonly_no_exec() {
    let b = SessionBind::default();
    assert!(b.exec().is_none());
    assert_eq!(b.presentation(), Presentation::None);
    assert_eq!(b.backend(), BackendKind::None);
    assert!(!b.is_runnable(), "新建 py 文件默认不执行，这正是需求");
}

#[test]
fn diff_bind_has_no_exec() {
    let b = SessionBind::diff();
    assert!(b.exec().is_none());
    assert_eq!(b.presentation(), Presentation::Diff);
}

#[test]
fn legal_matrix_is_exhaustive() {
    // None -> {None, Diff}
    assert!(SessionBind::new(None, Presentation::None).is_ok());
    assert!(SessionBind::new(None, Presentation::Diff).is_ok());
    assert!(matches!(
        SessionBind::new(None, Presentation::Inline),
        Err(BindError::IllegalPresentation { .. })
    ));
    assert!(matches!(
        SessionBind::new(None, Presentation::Dock),
        Err(BindError::IllegalPresentation { .. })
    ));

    // Connection -> {Dock, File}
    assert!(SessionBind::new(Some(conn()), Presentation::Dock).is_ok());
    assert!(SessionBind::new(Some(conn()), Presentation::File).is_ok());
    assert!(matches!(
        SessionBind::new(Some(conn()), Presentation::Inline),
        Err(BindError::IllegalPresentation {
            exec: BackendKind::Connection,
            ..
        })
    ));

    // Kernel -> {Dock, Inline}
    assert!(SessionBind::new(Some(kernel()), Presentation::Dock).is_ok());
    assert!(SessionBind::new(Some(kernel()), Presentation::Inline).is_ok());
    assert!(matches!(
        SessionBind::new(Some(kernel()), Presentation::Diff),
        Err(BindError::IllegalPresentation {
            exec: BackendKind::Kernel,
            ..
        })
    ));

    // Process -> {Dock, File}
    assert!(SessionBind::new(Some(process()), Presentation::Dock).is_ok());
    assert!(SessionBind::new(Some(process()), Presentation::File).is_ok());
    assert!(matches!(
        SessionBind::new(Some(process()), Presentation::Inline),
        Err(BindError::IllegalPresentation {
            exec: BackendKind::Process,
            ..
        })
    ));
}

#[test]
fn with_exec_never_builds_illegal_combo() {
    // 内核执行器默认落到 Inline；切换不会沿用旧的 Dock/File 之外的值
    let b = SessionBind::default()
        .with_exec(kernel())
        .expect("内核 + 默认呈现位应合法");
    assert_eq!(b.backend(), BackendKind::Kernel);
    assert_eq!(b.presentation(), Presentation::Inline);

    let b = SessionBind::default()
        .with_exec(conn())
        .expect("连接 + 默认呈现位应合法");
    assert_eq!(b.backend(), BackendKind::Connection);
    assert_eq!(b.presentation(), Presentation::Dock);

    let b = SessionBind::default()
        .with_exec(process())
        .expect("进程 + 默认呈现位应合法");
    assert_eq!(b.backend(), BackendKind::Process);
    assert_eq!(b.presentation(), Presentation::Dock);
}

#[test]
fn clear_exec_returns_to_readonly() {
    let b = SessionBind::default()
        .with_exec(conn())
        .unwrap()
        .clear_exec();
    assert!(!b.is_runnable());
    assert_eq!(b.presentation(), Presentation::None);
}

#[test]
fn result_shape_follows_backend() {
    assert_eq!(conn().result_shape(), ResultShape::Table);
    assert_eq!(kernel().result_shape(), ResultShape::RichOutput);
    assert_eq!(process().result_shape(), ResultShape::Stream);
}

#[test]
fn run_spec_is_ordered_and_labeled() {
    let r = RunSpec::new("python")
        .with_args(["-m", "pytest"])
        .with_cwd(PathBuf::from("D:/proj"))
        .with_env("PYTHONUTF8", "1");
    assert_eq!(r.program(), "python");
    assert_eq!(r.args(), &["-m".to_string(), "pytest".to_string()]);
    assert_eq!(r.cwd(), Some(&PathBuf::from("D:/proj")));
    assert_eq!(r.env().get("PYTHONUTF8").map(|s| s.as_str()), Some("1"));
    assert_eq!(r.label(), "python -m pytest");

    // 同样的规格必须给出同样的环境顺序（BTreeMap 保证）
    let mut keys = Vec::new();
    let r2 = r.with_env("A", "1").with_env("Z", "26");
    keys.extend(r2.env().keys().cloned());
    let sorted: BTreeMap<String, String> = r2.env().clone();
    assert_eq!(
        keys,
        sorted.keys().cloned().collect::<Vec<_>>(),
        "环境键按字典序，不受插入顺序影响"
    );
}

#[test]
fn exec_labels_are_human_readable() {
    assert_eq!(conn().label(), "连接 c1");
    assert_eq!(kernel().label(), "内核 k1");
    assert_eq!(process().label(), "python -u a.py");
    assert_eq!(RunSpec::new("node").label(), "node");
}
