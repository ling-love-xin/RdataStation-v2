// 责任: 断言执行环境目录的判据——版本行解析、内核解释器优先、自定义环境探测、解析与增删改的拒绝条件。
//       探测全部注入假实现：本机装没装 python / ipykernel 不得决定红绿。

use std::collections::BTreeMap;

use rds_editor_services::process::env::{
    self, BUILTIN_ENVS, CustomEnvRow, EnvDraft, EnvError, EnvKind,
};
use rds_kernel::{KernelLanguage, KernelLaunch, KernelSpec};

fn spec(id: &str, language: KernelLanguage, command: &str, ready: bool) -> KernelSpec {
    KernelSpec {
        id: id.to_string(),
        display_name: id.to_string(),
        language,
        command: command.to_string(),
        ready,
        note: None,
        launch: KernelLaunch::placeholder(),
    }
}

/// 假探测：命令 → 版本号；不在表里 = 不可用
fn probe_table(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let table: BTreeMap<String, String> = pairs
        .iter()
        .map(|(command, version)| ((*command).to_string(), (*version).to_string()))
        .collect();
    move |command: &str| table.get(command).cloned()
}

#[test]
fn version_line_takes_the_first_numeric_word() {
    assert_eq!(
        env::parse_version_line("Python 3.12.1"),
        Some("3.12.1".to_string())
    );
    assert_eq!(
        env::parse_version_line("rustc 1.75.0 (82e1608df 2023-12-21)"),
        Some("1.75.0".to_string())
    );
    assert_eq!(
        env::parse_version_line("R scripting front-end version 4.3.2 (2023-10-31)"),
        Some("4.3.2".to_string())
    );
    assert_eq!(env::parse_version_line(""), None);
    assert_eq!(env::parse_version_line("no digits here"), None);
}

#[test]
fn kernelspec_python_is_preferred_over_the_ks_namespace_rule() {
    // `ks:` 条目在前、旧探测条目在后：取 `ks:`（分析单元实际跑的那个解释器）
    let specs = [
        spec("python", KernelLanguage::Python, "/usr/bin/python3", true),
        spec(
            "ks:python3",
            KernelLanguage::Python,
            "/venv/bin/python",
            true,
        ),
    ];
    assert_eq!(
        env::python_command_from_kernelspecs(&specs).as_deref(),
        Some("/venv/bin/python")
    );
}

#[test]
fn not_ready_or_empty_command_specs_are_skipped() {
    let specs = [
        spec(
            "ks:broken",
            KernelLanguage::Python,
            "/venv/bin/python",
            false,
        ),
        spec("ks:empty", KernelLanguage::Python, "", true),
        spec("ks:good", KernelLanguage::Python, "/venv2/bin/python", true),
        spec("ks:r", KernelLanguage::R, "/usr/bin/R", true),
    ];
    assert_eq!(
        env::python_command_from_kernelspecs(&specs).as_deref(),
        Some("/venv2/bin/python")
    );
    assert_eq!(
        env::python_command_from_kernelspecs(&[]),
        None,
        "没有条目时不能编一个命令"
    );
}

#[test]
fn catalog_uses_the_kernel_interpreter_when_it_probes_ok() {
    let probe = probe_table(&[("/venv/bin/python", "3.12.1")]);
    let kernels = [spec(
        "ks:python3",
        KernelLanguage::Python,
        "/venv/bin/python",
        true,
    )];
    let catalog = env::EnvCatalog::discover(&kernels, &[], &probe);
    let python = catalog.get("python").expect("内置 python");
    assert_eq!(python.command, "/venv/bin/python");
    assert!(python.installed);
    assert_eq!(
        catalog.resolve("python").expect("可解析").command,
        "/venv/bin/python"
    );
}

#[test]
fn catalog_falls_back_to_py_when_python_is_a_store_stub() {
    // Windows Store 的 python 桩 `--version` 失败 → 回退 `py`
    let probe = probe_table(&[("py", "3.11.9")]);
    let catalog = env::EnvCatalog::discover(&[], &[], &probe);
    let python = catalog.get("python").expect("内置 python");
    assert_eq!(python.command, "py");
    assert_eq!(
        catalog
            .record("python")
            .expect("内置 python")
            .version
            .as_deref(),
        Some("3.11.9")
    );
}

#[test]
fn catalog_reports_not_installed_without_probing_success() {
    let probe = probe_table(&[]);
    let catalog = env::EnvCatalog::discover(&[], &[], &probe);
    let python = catalog.get("python").expect("内置 python");
    assert!(!python.installed, "一个都没探到就是未安装");
    assert_eq!(python.command, "python", "展示命令用首个候选（不是空串）");
    assert_eq!(catalog.resolve("python"), None, "未安装不能解析成命令");
    assert!(catalog.installed_builtins().is_empty());
}

#[test]
fn custom_rows_are_probed_and_marked_editable() {
    let probe = probe_table(&[("C:/R/bin/Rscript.exe", "4.3.2")]);
    let rows = [CustomEnvRow {
        id: "custom-1".to_string(),
        name: "项目 R".to_string(),
        kind_key: "rscript".to_string(),
        command: "C:/R/bin/Rscript.exe".to_string(),
        args: vec!["--vanilla".to_string()],
    }];
    let catalog = env::EnvCatalog::discover(&[], &rows, &probe);
    let record = catalog.record("custom-1").expect("自定义环境");
    assert!(!record.readonly);
    assert_eq!(record.kind, EnvKind::RScript);
    assert_eq!(record.version.as_deref(), Some("4.3.2"));
    let resolved = catalog.resolve("custom-1").expect("可解析");
    assert_eq!(resolved.args.len(), 1);
    assert_eq!(resolved.args[0], "--vanilla");
}

#[test]
fn unknown_kind_key_does_not_silently_become_python() {
    // 库里存了未知 kind：目录仍要能列出来（else 用户看不到自己建的行），但按声明类型走
    let rows = [CustomEnvRow {
        id: "custom-x".to_string(),
        name: "神秘".to_string(),
        kind_key: "julia".to_string(),
        command: "julia".to_string(),
        args: Vec::new(),
    }];
    let catalog = env::EnvCatalog::discover(&[], &rows, &probe_table(&[]));
    assert!(catalog.record("custom-x").is_some());
    assert_eq!(EnvKind::from_key("julia"), None);
}

#[test]
fn add_custom_validates_name_command_and_id() {
    let probe = probe_table(&[("python3", "3.12.1")]);
    let mut catalog = env::EnvCatalog::discover(&[], &[], &probe);
    let draft = EnvDraft {
        name: "   ".to_string(),
        kind: EnvKind::Python,
        command: "python3".to_string(),
        args: Vec::new(),
    };
    assert_eq!(
        catalog.add_custom("custom-a", &draft, &probe),
        Err(EnvError::EmptyName)
    );

    let draft = EnvDraft {
        name: "venv".to_string(),
        kind: EnvKind::Python,
        command: "  ".to_string(),
        args: Vec::new(),
    };
    assert_eq!(
        catalog.add_custom("custom-a", &draft, &probe),
        Err(EnvError::EmptyCommand)
    );

    let draft = EnvDraft {
        name: "venv".to_string(),
        kind: EnvKind::Python,
        command: "python3".to_string(),
        args: Vec::new(),
    };
    let record = catalog
        .add_custom("custom-a", &draft, &probe)
        .expect("新增");
    assert_eq!(record.label, "venv");
    assert!(record.installed());
    assert_eq!(
        catalog.resolve("custom-a").expect("可解析").command,
        "python3"
    );
    assert_eq!(
        catalog.add_custom("custom-a", &draft, &probe),
        Err(EnvError::DuplicateId)
    );
}

#[test]
fn builtin_envs_are_read_only_for_update_and_remove() {
    let probe = probe_table(&[("python", "3.12.1")]);
    let mut catalog = env::EnvCatalog::discover(&[], &[], &probe);
    let draft = EnvDraft {
        name: "改内置".to_string(),
        kind: EnvKind::Python,
        command: "python".to_string(),
        args: Vec::new(),
    };
    assert_eq!(
        catalog.update_custom("python", &draft, &probe),
        Err(EnvError::BuiltinReadOnly)
    );
    assert_eq!(catalog.remove("python"), Err(EnvError::BuiltinReadOnly));
    assert!(catalog.record("python").is_some(), "拒绝后内置环境仍在");
}

#[test]
fn update_reprobes_and_remove_clears_resolution() {
    let probe = probe_table(&[("python3", "3.12.1"), ("python3.9", "3.9.18")]);
    let mut catalog = env::EnvCatalog::discover(&[], &[], &probe);
    let draft = EnvDraft {
        name: "venv".to_string(),
        kind: EnvKind::Python,
        command: "python3".to_string(),
        args: Vec::new(),
    };
    catalog
        .add_custom("custom-a", &draft, &probe)
        .expect("新增");
    assert_eq!(
        catalog.record("custom-a").expect("在").version.as_deref(),
        Some("3.12.1")
    );

    let changed = EnvDraft {
        command: "python3.9".to_string(),
        ..draft
    };
    let record = catalog
        .update_custom("custom-a", &changed, &probe)
        .expect("更新");
    assert_eq!(
        record.version.as_deref(),
        Some("3.9.18"),
        "命令变了必须重新探测，不能沿用旧版本号"
    );

    let removed = catalog.remove("custom-a").expect("删除");
    assert_eq!(removed.command, "python3.9");
    assert_eq!(catalog.resolve("custom-a"), None, "删除后不能再解析出命令");
    assert!(catalog.record("custom-a").is_none());
    assert_eq!(catalog.remove("custom-a"), Err(EnvError::NotFound));
}

#[test]
fn builtin_table_covers_the_three_supported_interpreters() {
    let ids: Vec<&str> = BUILTIN_ENVS.iter().map(|item| item.id).collect();
    assert_eq!(ids, vec!["python", "rscript", "rustc"]);
    // python 必须有回退候选（Store 桩问题）
    let python = BUILTIN_ENVS[0];
    assert_eq!(python.candidates.len(), 2);
    assert_eq!(python.candidates[1], "py", "python 失败时要回退 py");
    assert_eq!(python.args.len(), 1);
    assert_eq!(python.args[0], "-u");
}
