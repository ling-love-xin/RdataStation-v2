// 责任: 内核报文翻译的断言——MIME 优先级与解码、流通道判据、错误文本、结束态、中断判据、
//       以及"报文序列化后还能解析回同一形状"（M2-6 的验收项）。

use editor_model::result::{RichData, Stream};
use jupyter_protocol::messaging::{ExecuteRequest, JupyterMessage};
use jupyter_protocol::{Media, MediaType};
use rds_editor_services::kernel::protocol::{
    InterruptPlan, TurnEnd, error_text, interrupt_plan, message_value, parse_message, rich_outputs,
    stream_chunk,
};
use rds_kernel::KernelInterruptMode;

#[test]
fn image_first_then_text_fallback_in_fixed_order() {
    let media = Media::new(vec![
        MediaType::Plain("7".to_string()),
        MediaType::Html("<b>7</b>".to_string()),
    ]);
    let outputs = rich_outputs(&media);
    assert_eq!(outputs.len(), 2, "两个 mime 各留一条");
    assert_eq!(outputs[0].mime(), "text/html", "html 排在 plain 前面");
    assert_eq!(outputs[1].mime(), "text/plain");
}

#[test]
fn png_is_decoded_to_bytes_and_plain_fallback_survives() {
    let media = Media::new(vec![
        MediaType::Plain("<Figure>".to_string()),
        MediaType::Png("eA==".to_string()),
    ]);
    let outputs = rich_outputs(&media);
    assert_eq!(outputs.len(), 2);
    assert!(outputs[0].is_image(), "图片在首位");
    assert_eq!(outputs[0].mime(), "image/png");
    assert_eq!(outputs[0].data(), &RichData::Bytes(vec![b'x']));
    assert_eq!(outputs[1].data(), &RichData::Text("<Figure>".to_string()));
}

#[test]
fn broken_base64_image_is_dropped_not_fatal() {
    let media = Media::new(vec![
        MediaType::Png("不是 base64".to_string()),
        MediaType::Plain("ok".to_string()),
    ]);
    let outputs = rich_outputs(&media);
    assert_eq!(outputs.len(), 1, "坏图弃掉，纯文本兜底仍在");
    assert_eq!(outputs[0].mime(), "text/plain");
}

#[test]
fn wrapped_base64_is_decoded() {
    let media = Media::new(vec![MediaType::Png("eA\n==".to_string())]);
    let outputs = rich_outputs(&media);
    assert_eq!(outputs.len(), 1, "折行的 base64 先剔空白再解码");
    assert_eq!(outputs[0].data(), &RichData::Bytes(vec![b'x']));
}

#[test]
fn interactive_payloads_and_unknown_mime_are_skipped() {
    let media = Media::new(vec![
        MediaType::WidgetView(serde_json::json!({"model_id": "x"})),
        MediaType::Plain("10".to_string()),
    ]);
    let outputs = rich_outputs(&media);
    assert_eq!(outputs.len(), 1, "没有 DOM 就没有宿主，交互载荷不认");
    assert_eq!(outputs[0].mime(), "text/plain");
}

#[test]
fn duplicate_mime_keeps_first() {
    let media = Media::new(vec![
        MediaType::Plain("first".to_string()),
        MediaType::Plain("second".to_string()),
    ]);
    let outputs = rich_outputs(&media);
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].data(), &RichData::Text("first".to_string()));
}

#[test]
fn stream_requires_known_channel_and_non_empty_text() {
    let stdout = stream_chunk("stdout", "hi\n").expect("stdout 有内容");
    assert_eq!(stdout.stream(), Stream::Stdout);
    let stderr = stream_chunk("stderr", "warn\n").expect("stderr 有内容");
    assert_eq!(stderr.stream(), Stream::Stderr);
    assert!(
        stream_chunk("stdout", "").is_none(),
        "空串是收尾信号，不是输出"
    );
    assert!(
        stream_chunk("stdin", "x").is_none(),
        "未知通道不猜成 stdout"
    );
}

#[test]
fn error_text_prefers_traceback_and_never_empty() {
    let traceback = vec![
        "Traceback (most recent call last):".to_string(),
        "ValueError: x".to_string(),
    ];
    let from_traceback = error_text("ValueError", "x", &traceback);
    assert!(from_traceback.contains("ValueError: x"));
    assert!(from_traceback.contains('\n'), "traceback 逐行保留");

    let head_only = error_text("NameError", "undefined", &[]);
    assert_eq!(head_only, "NameError: undefined");

    let nothing = error_text("", "", &[]);
    assert!(!nothing.is_empty(), "空错误在 UI 上等于什么都没说");
}

#[test]
fn turn_end_maps_three_states_only() {
    assert_eq!(TurnEnd::from_reply_status("ok"), Some(TurnEnd::Completed));
    assert_eq!(TurnEnd::from_reply_status("error"), Some(TurnEnd::Errored));
    assert_eq!(TurnEnd::from_reply_status("abort"), Some(TurnEnd::Aborted));
    assert_eq!(
        TurnEnd::from_reply_status("busy"),
        None,
        "协议外的状态按未收口处理"
    );
}

#[test]
fn interrupt_plan_respects_declared_mode_and_platform() {
    assert_eq!(
        interrupt_plan(KernelInterruptMode::Message, true),
        InterruptPlan::Request,
        "Python 类走协议请求，任何平台都能发"
    );
    assert_eq!(
        interrupt_plan(KernelInterruptMode::Signal, false),
        InterruptPlan::Request
    );
    let degraded = interrupt_plan(KernelInterruptMode::Signal, true);
    assert_eq!(degraded, InterruptPlan::Restart, "Windows 投不了 SIGINT");
    let notice = degraded.notice("R").expect("降级必须提示");
    assert!(notice.contains("重启内核"), "{notice}");
    assert!(
        interrupt_plan(KernelInterruptMode::Message, true)
            .notice("R")
            .is_none()
    );
}

#[test]
fn execute_request_round_trips_through_json() {
    let message: JupyterMessage = ExecuteRequest::new("print(1)".to_string()).into();
    assert_eq!(message.message_type(), "execute_request");

    let value = message_value(&message).expect("序列化");
    let parsed = parse_message(value).expect("反序列化");
    assert_eq!(parsed.message_type(), "execute_request");
    match parsed.content {
        jupyter_protocol::JupyterMessageContent::ExecuteRequest(request) => {
            assert_eq!(request.code, "print(1)")
        }
        other => panic!("解析成了别的类型：{other:?}"),
    }
}

#[test]
fn malformed_message_reports_readable_error() {
    let error = parse_message(serde_json::json!({"header": {}, "content": {}}))
        .expect_err("缺 header 字段必须失败");
    assert!(
        error.message().contains("内核报文解析失败"),
        "{}",
        error.message()
    );
}
