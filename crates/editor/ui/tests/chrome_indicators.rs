// 责任: 执行器选择器与语言服务指示器的 L1 断言——候选排序与绑定唯一、空态/超限提示、
// `LspStatus` 四态到(String, Tone) 的翻译。不含窗口：下拉与圆点的拼装归 M5。

use editor_model::contract::lsp::{LspStatus, ServerCaps};
use editor_model::session::BackendKind;

use rds_editor_ui::chrome::executor_picker::{self, Candidate, MAX_ROWS};
use rds_editor_ui::chrome::lsp_indicator;
use rds_editor_ui::chrome::status_bar::Tone;

fn cand(kind: BackendKind, label: &str, available: bool) -> Candidate {
    Candidate::new(kind, label, available)
}

#[test]
fn picker_puts_bound_first_then_available_then_unavailable() {
    let candidates = vec![
        cand(BackendKind::Process, "python", false),
        cand(BackendKind::Connection, "连接 conn-1", true),
        cand(BackendKind::Kernel, "内核 k-1", true),
    ];
    let model = executor_picker::build(&candidates, Some("连接 conn-1"));
    assert_eq!(
        model
            .rows()
            .iter()
            .map(|r| r.label.as_str())
            .collect::<Vec<_>>(),
        vec!["连接 conn-1", "内核 k-1", "python"]
    );
    assert!(model.rows()[0].bound);
    assert_eq!(model.bound().map(|r| r.label.as_str()), Some("连接 conn-1"));
    assert_eq!(model.available_count(), 2);
    assert_eq!(
        model.first_selectable().map(|r| r.label.as_str()),
        Some("内核 k-1"),
        "默认落点是首个可用且未绑定的候选"
    );
    assert_eq!(model.note(), None);
}

#[test]
fn picker_marks_only_one_bound_row() {
    let candidates = vec![
        cand(BackendKind::Connection, "同名", true),
        cand(BackendKind::Connection, "同名", true),
    ];
    let model = executor_picker::build(&candidates, Some("同名"));
    assert_eq!(
        model.rows().iter().filter(|r| r.bound).count(),
        1,
        "一份绑定不得标两次"
    );
}

#[test]
fn picker_reports_empty_and_unavailable_states() {
    let empty = executor_picker::build(&[], None);
    assert!(empty.is_empty());
    assert_eq!(empty.note(), Some("没有可选的执行器"));

    let unavailable = executor_picker::build(
        &[
            cand(BackendKind::Process, "python", false),
            cand(BackendKind::Kernel, "k", false),
        ],
        None,
    );
    // 全离线也**不再**出"当前没有可用执行器"：离线连接照样能选（选中即建连，见工具栏连接格），
    // 菜单里再说一句"没得选"会与可点的行自相矛盾
    assert_eq!(unavailable.note(), None);
    assert_eq!(unavailable.available_count(), 0);
    assert_eq!(unavailable.first_selectable(), None);
}

#[test]
fn picker_marks_bound_by_stable_id_even_if_the_label_changed() {
    // 连接候选的身份是 id：用户给连接改名后，勾选不该跟着丢
    let candidates = vec![
        Candidate::for_connection("conn-1", "销售库（改名后）", true),
        Candidate::for_connection("conn-2", "供应库", true),
    ];
    let model = executor_picker::build(&candidates, Some("conn-1"));
    assert_eq!(
        model.bound().map(|row| row.label.as_str()),
        Some("销售库（改名后）"),
        "按 id 认绑定，label 只是给人看的"
    );
    assert_eq!(model.rows()[0].id.as_deref(), Some("conn-1"));
    assert_eq!(
        model.first_selectable().and_then(|row| row.id.as_deref()),
        Some("conn-2"),
        "默认落点是另一条可用连接"
    );
}

#[test]
fn picker_truncates_to_max_rows() {
    let many: Vec<Candidate> = (0..(MAX_ROWS + 3))
        .map(|i| cand(BackendKind::Connection, &format!("conn-{i}"), true))
        .collect();
    let model = executor_picker::build(&many, None);
    assert_eq!(model.rows().len(), MAX_ROWS);
    assert_eq!(model.note(), Some("仅显示前 8 个执行器"));
    // 截断保留入参顺序（不重排）
    assert_eq!(model.rows()[0].label, "conn-0");
}

#[test]
fn indicator_translates_off_and_starting() {
    let off = lsp_indicator::describe(&LspStatus::Off);
    assert_eq!(off.tone, Tone::Muted);
    assert_eq!(off.text, "语言服务未启用");
    assert_eq!(off.caps, None);

    let starting = lsp_indicator::describe(&LspStatus::Starting);
    assert_eq!(
        starting.tone,
        Tone::Warning,
        "启动中不是错误，但也不该显示成就绪"
    );
    assert_eq!(starting.text, "语言服务启动中");
}

#[test]
fn indicator_lists_only_handshaken_caps() {
    let caps = ServerCaps {
        completion: true,
        hover: true,
        signature: false,
        definition: true,
        rename: false,
    };
    let ready = lsp_indicator::describe(&LspStatus::Ready(caps));
    assert_eq!(ready.tone, Tone::Success);
    assert_eq!(ready.text, "语言服务就绪：补全 / 悬停 / 跳转");
    assert!(ready.caps.as_ref().map(|c| c.any()).unwrap_or(false));

    let no_caps = lsp_indicator::describe(&LspStatus::Ready(ServerCaps::NONE));
    assert_eq!(no_caps.text, "语言服务就绪：无语义能力");
}

#[test]
fn indicator_reports_degraded_reason() {
    let degraded = lsp_indicator::describe(&LspStatus::Degraded("  握手超时 ".to_string()));
    assert_eq!(degraded.tone, Tone::Danger);
    assert_eq!(degraded.text, "语言服务已降级：握手超时");
    assert_eq!(degraded.caps, None);

    let blank = lsp_indicator::describe(&LspStatus::Degraded("   ".to_string()));
    assert_eq!(blank.text, "语言服务已降级", "空原因不许留半个句子");
}
