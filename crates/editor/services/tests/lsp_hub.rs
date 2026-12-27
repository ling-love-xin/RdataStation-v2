// 责任: 语言服务池的四态 / 幂等 / 回退 / 退避耗尽 / 按 uri 认领事件的用例（纯状态机，无进程）。

use editor_model::contract::lsp::{LspStatus, ServerCaps};
use editor_model::ids::LangId;
use editor_model::lang::registry;
use editor_model::lang::{LspFallback, LspLaunch, LspPolicy};
use rds_editor_services::lsp::launch::RestartPolicy;
use rds_editor_services::lsp::{LspHub, RetryDecision, StartDecision, Trigger, degradation_reason};

const PYTHON: LangId = registry::PYTHON;
const SQL: LangId = registry::SQL;

const JEDI: LspLaunch = LspLaunch {
    language_id: "python",
    command: "jedi-language-server",
    args: &[],
    fallback: Some(LspFallback {
        command: "python",
        args: &["-m", "jedi_language_server"],
    }),
};

fn autostart_policy() -> LspPolicy {
    LspPolicy::On {
        launch: JEDI,
        autostart: true,
    }
}

fn manual_policy() -> LspPolicy {
    LspPolicy::On {
        launch: JEDI,
        autostart: false,
    }
}

const CAPS: ServerCaps = ServerCaps {
    completion: true,
    hover: true,
    signature: false,
    definition: true,
    rename: false,
};

#[test]
fn off_policy_leaves_the_pool_off() {
    let mut hub = LspHub::default();
    assert_eq!(
        hub.doc_opened(PYTHON, "file:///a.py", LspPolicy::Off, Trigger::Autostart),
        StartDecision::Disabled
    );
    assert_eq!(
        hub.status(PYTHON),
        LspStatus::Off,
        "Off 是正常状态，不是 Degraded"
    );
    assert!(!hub.can_serve("file:///a.py"));
}

#[test]
fn autostart_off_waits_for_the_user() {
    let mut hub = LspHub::default();
    assert_eq!(
        hub.doc_opened(PYTHON, "file:///a.py", manual_policy(), Trigger::Autostart),
        StartDecision::WaitForUser
    );
    assert_eq!(hub.status(PYTHON), LspStatus::Off);
    // 用户手点：同一套策略就该起
    let decision = hub.request_start(PYTHON, manual_policy(), Trigger::Manual);
    assert!(
        matches!(decision, StartDecision::Launch(_)),
        "得到 {decision:?}"
    );
}

#[test]
fn start_is_idempotent_while_starting_or_ready() {
    let mut hub = LspHub::default();
    let first = hub.doc_opened(
        PYTHON,
        "file:///a.py",
        autostart_policy(),
        Trigger::Autostart,
    );
    let plan = match first {
        StartDecision::Launch(plan) => plan,
        other => panic!("应当是 Launch，得到 {other:?}"),
    };
    assert_eq!(plan.program, "jedi-language-server");
    assert_eq!(hub.status(PYTHON), LspStatus::Starting);

    assert_eq!(
        hub.request_start(PYTHON, autostart_policy(), Trigger::Manual),
        StartDecision::Running,
        "起的过程中再点一次不能拉第二个进程"
    );
    assert_eq!(hub.open_docs(PYTHON), 1, "同一 uri 只记一次");
}

#[test]
fn ready_carries_caps_and_clears_the_round() {
    let mut hub = LspHub::default();
    hub.doc_opened(
        PYTHON,
        "file:///a.py",
        autostart_policy(),
        Trigger::Autostart,
    );
    hub.on_ready(PYTHON, CAPS);

    assert_eq!(hub.status(PYTHON), LspStatus::Ready(CAPS));
    assert!(hub.can_serve("file:///a.py"));
    assert_eq!(hub.indicators(), vec![(PYTHON, "就绪".to_string())]);

    // 握手成功清零：之后的崩溃重新从首选与首次退避开始
    let decision = hub.on_exit(PYTHON, &JEDI, "退出码 1");
    match decision {
        RetryDecision::Retry { plan, delay_ms } => {
            assert_eq!(plan.program, "jedi-language-server");
            assert_eq!(delay_ms, 500, "第一次重启等 500ms");
        }
        other => panic!("应当 Retry，得到 {other:?}"),
    }
}

#[test]
fn ready_with_no_capabilities_is_not_usable() {
    let mut hub = LspHub::default();
    hub.doc_opened(
        PYTHON,
        "file:///a.py",
        autostart_policy(),
        Trigger::Autostart,
    );
    hub.on_ready(PYTHON, ServerCaps::NONE);
    assert_eq!(hub.status(PYTHON), LspStatus::Ready(ServerCaps::NONE));
    assert!(
        !hub.can_serve("file:///a.py"),
        "Ready 但一项能力都没有：按钮照样置灰"
    );
}

#[test]
fn first_launch_failure_switches_to_fallback_immediately() {
    let mut hub = LspHub::default();
    hub.doc_opened(
        PYTHON,
        "file:///a.py",
        autostart_policy(),
        Trigger::Autostart,
    );
    let decision = hub.on_launch_failed(PYTHON, &JEDI, "找不到 jedi-language-server");
    match decision {
        RetryDecision::Retry { plan, delay_ms } => {
            assert_eq!(plan.program, "python");
            assert_eq!(plan.args, vec!["-m", "jedi_language_server"]);
            assert!(plan.via_fallback);
            assert_eq!(delay_ms, 0, "换回退不是崩溃，不需要退避");
        }
        other => panic!("应当 Retry，得到 {other:?}"),
    }
    assert_eq!(hub.status(PYTHON), LspStatus::Starting);
}

#[test]
fn restart_budget_exhausts_into_degraded_with_reason() {
    let mut hub = LspHub::new(RestartPolicy {
        max_restarts: 2,
        base_delay_ms: 10,
        max_delay_ms: 40,
    });
    hub.doc_opened(
        PYTHON,
        "file:///a.py",
        autostart_policy(),
        Trigger::Autostart,
    );

    // 第一次失败：换回退
    assert!(matches!(
        hub.on_launch_failed(PYTHON, &JEDI, "起不来"),
        RetryDecision::Retry { delay_ms: 0, .. }
    ));
    // 第二次失败：第一次重启，等 10ms
    match hub.on_launch_failed(PYTHON, &JEDI, "还是起不来") {
        RetryDecision::Retry { delay_ms, .. } => assert_eq!(delay_ms, 10),
        other => panic!("应当 Retry，得到 {other:?}"),
    }
    // 第三次失败：第二次重启，等 20ms
    match hub.on_launch_failed(PYTHON, &JEDI, "第三次") {
        RetryDecision::Retry { delay_ms, .. } => assert_eq!(delay_ms, 20),
        other => panic!("应当 Retry，得到 {other:?}"),
    }
    // 第四次：预算用完，落 Degraded 并带原因
    match hub.on_launch_failed(PYTHON, &JEDI, "第四次") {
        RetryDecision::GiveUp(status) => {
            assert!(matches!(status, LspStatus::Degraded(ref reason) if reason.contains("第四次")));
            assert_eq!(hub.status(PYTHON).label(), "已降级：第四次");
        }
        other => panic!("应当 GiveUp，得到 {other:?}"),
    }
}

#[test]
fn exhausted_pool_does_not_autostart_but_manual_click_retries() {
    let mut hub = LspHub::new(RestartPolicy {
        max_restarts: 1,
        base_delay_ms: 10,
        max_delay_ms: 10,
    });
    hub.doc_opened(
        PYTHON,
        "file:///a.py",
        autostart_policy(),
        Trigger::Autostart,
    );
    // 第一次失败换回退（不消耗重启预算）；第二次失败才开始计退避；第三次耗尽
    hub.on_launch_failed(PYTHON, &JEDI, "失败一次");
    hub.on_launch_failed(PYTHON, &JEDI, "失败两次");
    hub.on_launch_failed(PYTHON, &JEDI, "失败三次");
    assert!(matches!(hub.status(PYTHON), LspStatus::Degraded(_)));

    match hub.request_start(PYTHON, autostart_policy(), Trigger::Autostart) {
        StartDecision::Exhausted(reason) => assert!(reason.contains("失败三次")),
        other => panic!("自动触发应当 Exhausted，得到 {other:?}"),
    }
    assert!(
        matches!(
            hub.request_start(PYTHON, autostart_policy(), Trigger::Manual),
            StartDecision::Launch(_)
        ),
        "用户手点给新一轮"
    );
}

#[test]
fn events_are_claimed_by_document_uri() {
    let mut hub = LspHub::default();
    hub.doc_opened(
        PYTHON,
        "cell://note-1/0",
        autostart_policy(),
        Trigger::Autostart,
    );
    assert_eq!(hub.owner_of("cell://note-1/0"), Some(PYTHON));
    assert_eq!(
        hub.owner_of("file:///other.py"),
        None,
        "没登记的 uri 不认领"
    );

    hub.on_ready(PYTHON, CAPS);
    assert!(hub.can_serve("cell://note-1/0"));
}

#[test]
fn closing_the_last_document_returns_off() {
    let mut hub = LspHub::default();
    hub.doc_opened(
        PYTHON,
        "file:///a.py",
        autostart_policy(),
        Trigger::Autostart,
    );
    hub.doc_opened(
        PYTHON,
        "file:///b.py",
        autostart_policy(),
        Trigger::Autostart,
    );
    hub.on_ready(PYTHON, CAPS);

    assert_eq!(hub.open_docs(PYTHON), 2);
    assert_eq!(hub.doc_closed("file:///a.py"), Some(PYTHON));
    assert!(!hub.stop_if_idle(PYTHON), "还有 b.py，不能停");
    assert_eq!(hub.doc_closed("file:///b.py"), Some(PYTHON));
    assert!(hub.stop_if_idle(PYTHON), "最后一格关掉就该停");
    assert_eq!(
        hub.status(PYTHON),
        LspStatus::Off,
        "回去是 Off，不是 Degraded"
    );
    assert_eq!(hub.owner_of("file:///b.py"), None);
}

#[test]
fn opening_the_same_uri_under_another_language_moves_the_claim() {
    let mut hub = LspHub::default();
    hub.doc_opened(SQL, "untitled://1", LspPolicy::Off, Trigger::Autostart);
    assert_eq!(hub.owner_of("untitled://1"), Some(SQL));
    hub.doc_opened(
        PYTHON,
        "untitled://1",
        autostart_policy(),
        Trigger::Autostart,
    );
    assert_eq!(hub.owner_of("untitled://1"), Some(PYTHON));
    assert_eq!(hub.open_docs(SQL), 0, "旧语言不该还记着它");
}

#[test]
fn indicators_are_sorted_and_labeled_once() {
    let mut hub = LspHub::default();
    hub.doc_opened(SQL, "untitled://sql", LspPolicy::Off, Trigger::Manual);
    hub.doc_opened(
        PYTHON,
        "file:///a.py",
        autostart_policy(),
        Trigger::Autostart,
    );
    hub.on_ready(PYTHON, CAPS);
    hub.doc_opened(
        registry::MARKDOWN,
        "untitled://md",
        LspPolicy::Off,
        Trigger::Manual,
    );

    let indicators = hub.indicators();
    let langs: Vec<&str> = indicators.iter().map(|(lang, _)| lang.as_str()).collect();
    assert_eq!(
        langs,
        vec!["markdown", "python", "sql"],
        "按 LangId 稳定排序"
    );
    assert_eq!(indicators[1].1, "就绪");
}

#[test]
fn degradation_reason_names_the_language_and_cause() {
    let error = rds_editor_services::lsp::launch::find_program("jedi-language-server", "", ".EXE")
        .expect_err("空 PATH 应当找不到");
    let reason = degradation_reason(PYTHON, &error);
    assert!(reason.starts_with("python："), "得到 {reason}");
    assert!(reason.contains("jedi-language-server"));
}
