// 责任: 断言进程树终止的纯判据——两个平台各一次的 argv 形状、降级文案、残留提示。
// 这些断言不真起进程：真起进程的树杀证据在 `process_run.rs`（Windows 专用）。

use rds_editor_services::process::job::{self, KillPlan, KillReport};

#[test]
fn windows_with_pid_plans_taskkill() {
    assert_eq!(
        job::kill_plan(Some(4321), true),
        KillPlan::Taskkill { pid: 4321 }
    );
}

#[test]
fn non_windows_with_pid_degrades_to_direct_only() {
    assert_eq!(
        job::kill_plan(Some(4321), false),
        KillPlan::DirectOnlyUnsupportedTree { pid: 4321 }
    );
}

#[test]
fn missing_pid_never_pretends_to_kill_a_tree() {
    assert_eq!(job::kill_plan(None, true), KillPlan::DirectOnly);
    assert_eq!(job::kill_plan(None, false), KillPlan::DirectOnly);
}

#[test]
fn taskkill_args_keep_terminate_before_force() {
    // 顺序有语义：`/T` 在 `/F` 前（先定"整棵树"再"强制"）。写反在真实机器上表现为
    // "杀了父进程、子进程还在"。
    assert_eq!(
        job::taskkill_args(4321),
        vec![
            "/PID".to_string(),
            "4321".to_string(),
            "/T".to_string(),
            "/F".to_string()
        ]
    );
}

#[test]
fn describe_names_the_actual_command() {
    assert_eq!(
        job::describe(KillPlan::Taskkill { pid: 7 }),
        "taskkill /PID 7 /T /F"
    );
    let degraded = job::describe(KillPlan::DirectOnlyUnsupportedTree { pid: 7 });
    assert!(degraded.contains("孙进程可能残留"), "actual: {degraded}");
    let no_pid = job::describe(KillPlan::DirectOnly);
    assert!(no_pid.contains("整棵树可能残留"), "actual: {no_pid}");
}

#[test]
fn lingering_is_reported_only_when_text_says_so() {
    let degraded = KillReport {
        succeeded: false,
        detail: "非 Windows：孙进程可能残留".to_string(),
    };
    assert!(job::tree_may_linger(&degraded));
    let taskkill_errored = KillReport {
        succeeded: false,
        detail: "taskkill 退出码 Some(128)".to_string(),
    };
    // 失败但没提残留：不能凭"失败"二字就说树还在（可能是进程自己已经退了）
    assert!(!job::tree_may_linger(&taskkill_errored));
}
