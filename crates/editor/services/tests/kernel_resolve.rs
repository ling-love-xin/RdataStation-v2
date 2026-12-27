// 责任: 内核解析策略的断言——注册表顺序、显式 id（`ks:` 与旧探测 id 两种命运）、
//       会话默认失效回退、无可用内核时的原因清单、非内核语言被拒（M2-6 的验收项）。

use editor_model::ids::{KernelRef, LangId};
use editor_model::session::ExecTarget;
use rds_editor_services::kernel::{kernel_language_of, resolve_kernel};
use rds_kernel::{KernelLanguage, KernelLaunch, KernelSpec};

fn spec(id: &str, language: KernelLanguage, ready: bool) -> KernelSpec {
    KernelSpec {
        id: id.to_string(),
        display_name: id.to_string(),
        language,
        command: id.to_string(),
        ready,
        note: if ready { None } else { Some("未装内核包") },
        launch: if ready {
            KernelLaunch::ipykernel(id)
        } else {
            KernelLaunch::placeholder()
        },
    }
}

const PY: LangId = LangId::new("python");

#[test]
fn kernel_language_only_for_kernel_cells() {
    assert_eq!(kernel_language_of(PY), Some(KernelLanguage::Python));
    assert_eq!(
        kernel_language_of(LangId::new("r")),
        Some(KernelLanguage::R)
    );
    assert_eq!(
        kernel_language_of(LangId::new("julia")),
        Some(KernelLanguage::Julia)
    );
    assert_eq!(kernel_language_of(LangId::new("sql")), None);
    assert_eq!(kernel_language_of(LangId::new("markdown")), None);
}

#[test]
fn first_ready_kernel_wins_in_registry_order() {
    let specs = vec![
        spec("python-venv", KernelLanguage::Python, false),
        spec("python", KernelLanguage::Python, true),
    ];
    let resolved = resolve_kernel(&specs, None, None, PY).expect("应有一个可用内核");
    assert_eq!(resolved.id, "python", "未 ready 的排在前面也不能选");
}

#[test]
fn explicit_ks_id_missing_is_an_error() {
    let specs = vec![spec("ks:python3", KernelLanguage::Python, true)];
    let source = ExecTarget::Kernel(KernelRef::new("ks:gone"));
    let error =
        resolve_kernel(&specs, Some(&source), None, PY).expect_err("ks: 命名空间的缺失是真失效");
    assert!(
        error.message().contains("不在注册表里"),
        "{}",
        error.message()
    );
}

#[test]
fn legacy_explicit_id_falls_back_instead_of_blocking() {
    let specs = vec![spec("ks:python3", KernelLanguage::Python, true)];
    let source = ExecTarget::Kernel(KernelRef::new("python"));
    let resolved =
        resolve_kernel(&specs, Some(&source), None, PY).expect("旧探测 id 退化为同语言第一个可用");
    assert_eq!(resolved.id, "ks:python3");
}

#[test]
fn explicit_unready_kernel_reports_reason() {
    let specs = vec![spec("ks:r", KernelLanguage::R, false)];
    let source = ExecTarget::Kernel(KernelRef::new("ks:r"));
    let error = resolve_kernel(&specs, Some(&source), None, LangId::new("r"))
        .expect_err("显式指定的未 ready 内核要报错");
    assert!(error.message().contains("不可用"), "{}", error.message());
    assert!(
        error.message().contains("未装内核包"),
        "{}",
        error.message()
    );
}

#[test]
fn session_default_beats_order_but_stale_default_falls_back() {
    let specs = vec![
        spec("python-venv", KernelLanguage::Python, true),
        spec("python", KernelLanguage::Python, true),
    ];
    let resolved = resolve_kernel(&specs, None, Some("python"), PY).expect("默认内核可用");
    assert_eq!(resolved.id, "python", "上次用过的优先，不被顺序抢");

    let stale = vec![
        spec("python-venv", KernelLanguage::Python, true),
        spec("python", KernelLanguage::Python, false),
    ];
    let resolved =
        resolve_kernel(&stale, None, Some("python"), PY).expect("默认失效时回退，不硬报错");
    assert_eq!(resolved.id, "python-venv");
}

#[test]
fn no_ready_kernel_lists_each_reason() {
    let specs = vec![
        spec("python", KernelLanguage::Python, false),
        spec("r", KernelLanguage::R, false),
    ];
    let error = resolve_kernel(&specs, None, None, PY).expect_err("一个可用的都没有");
    assert!(error.message().contains("Python"), "{}", error.message());
    assert!(
        error.message().contains("未装内核包"),
        "{}",
        error.message()
    );
    assert!(!error.message().contains("R："), "只列同语言的原因");
}

#[test]
fn non_kernel_language_is_rejected() {
    let error = resolve_kernel(&[], None, None, LangId::new("sql")).expect_err("SQL 单元不跑内核");
    assert!(error.message().contains("不跑内核"), "{}", error.message());
}
