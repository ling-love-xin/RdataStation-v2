// 责任: 拉起计划 / PATH 探测 / 重启退避的用例（探测不执行任何程序，只判断文件在不在）。

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use editor_model::lang::{LspFallback, LspLaunch, LspPolicy};
use rds_editor_services::lsp::launch::{
    LaunchDecision, LaunchError, RestartPolicy, decide, find_program, plan_for,
};

const JEDI: LspLaunch = LspLaunch {
    language_id: "python",
    command: "jedi-language-server",
    args: &[],
    fallback: Some(LspFallback {
        command: "python",
        args: &["-m", "jedi_language_server"],
    }),
};

const NO_FALLBACK: LspLaunch = LspLaunch {
    language_id: "python",
    command: "pyls",
    args: &["--stdio"],
    fallback: None,
};

fn scratch_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("rds_lsp_probe_{tag}_{nanos}"));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

#[test]
fn off_policy_is_disabled_not_an_error() {
    assert_eq!(decide(LspPolicy::Off), LaunchDecision::Disabled);
    let on = LspPolicy::On {
        launch: JEDI,
        autostart: true,
    };
    assert_eq!(decide(on), LaunchDecision::Allowed(JEDI));
}

#[test]
fn first_attempt_is_the_primary_command() {
    let plan = plan_for(NO_FALLBACK, 0);
    assert_eq!(plan.program, "pyls");
    assert_eq!(plan.args, vec!["--stdio"]);
    assert!(!plan.via_fallback);
    assert_eq!(plan.attempt, 0);
    assert_eq!(plan.label(), "pyls --stdio");
}

#[test]
fn later_attempts_use_the_fallback() {
    let plan = plan_for(JEDI, 1);
    assert_eq!(plan.program, "python");
    assert_eq!(plan.args, vec!["-m", "jedi_language_server"]);
    assert!(plan.via_fallback);
    assert_eq!(plan.language_id(), "python");
    // 首选无参数时 label 只给程序名
    assert_eq!(plan_for(JEDI, 0).label(), "jedi-language-server");
}

#[test]
fn without_fallback_restarts_keep_the_primary() {
    let plan = plan_for(NO_FALLBACK, 3);
    assert_eq!(plan.program, "pyls");
    assert_eq!(plan.attempt, 3);
    assert!(!plan.via_fallback);
}

#[test]
fn probe_finds_program_in_path_with_pathext() {
    let dir = scratch_dir("hit");
    std::fs::write(dir.join("tool.exe"), b"").expect("写探测目标");
    let found =
        find_program("tool", dir.to_string_lossy().as_ref(), ".EXE;.CMD").expect("应当找到");
    assert_eq!(found, dir.join("tool.exe"), "PATHEXT 大小写不敏感");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn probe_reports_missing_program_by_name() {
    let dir = scratch_dir("miss");
    let error = find_program("no-such-python-lsp", dir.to_string_lossy().as_ref(), ".EXE")
        .expect_err("应当找不到");
    match error {
        LaunchError::NotFound { program } => assert_eq!(program, "no-such-python-lsp"),
        other => panic!("应当是 NotFound，得到 {other:?}"),
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn probe_does_not_fuzzy_match_a_python_file() {
    // 现状实测口径：只认同名可执行文件，不猜 `jedi_language_server.py`
    let dir = scratch_dir("fuzzy");
    std::fs::write(dir.join("jedi_language_server.py"), b"").expect("写干扰文件");
    let error = find_program(
        "jedi-language-server",
        dir.to_string_lossy().as_ref(),
        ".EXE",
    )
    .expect_err("不能把 .py 当成程序");
    assert!(matches!(error, LaunchError::NotFound { .. }));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn literal_path_is_checked_as_is() {
    let dir = scratch_dir("literal");
    let program = dir.join("server.exe");
    std::fs::write(&program, b"").expect("写目标");
    let found = find_program(program.to_string_lossy().as_ref(), "", ".EXE").expect("字面路径存在");
    assert_eq!(found, program);

    let missing = dir.join("nope.exe");
    let error = find_program(missing.to_string_lossy().as_ref(), "", ".EXE").expect_err("不存在");
    assert!(
        matches!(error, LaunchError::NotFound { .. }),
        "带目录时按字面判断，不补扩展名"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn restart_budget_and_backoff_are_capped() {
    let policy = RestartPolicy::default();
    assert!(policy.allows(0));
    assert!(policy.allows(2));
    assert!(!policy.allows(3), "默认一轮最多重启 3 次");

    assert_eq!(policy.delay_ms(0), 0, "首次启动不等");
    assert_eq!(policy.delay_ms(1), 500);
    assert_eq!(policy.delay_ms(2), 1000);
    assert_eq!(policy.delay_ms(3), 2000);

    let capped = RestartPolicy {
        max_restarts: 10,
        base_delay_ms: 3000,
        max_delay_ms: 5000,
    };
    assert_eq!(capped.delay_ms(1), 3000);
    assert_eq!(capped.delay_ms(2), 5000, "封顶");
    assert_eq!(capped.delay_ms(9), 5000);
}
