// 责任: LSP 能力位映射与 JSON-RPC 语义的单测（四类入站 / 畸形正文 / 参数构造）。

use editor_model::contract::lsp::{LspPosition, ServerCaps};
use rds_editor_services::lsp::caps::{
    caps_from_initialize, degraded_reason, missing_labels, provider,
};
use rds_editor_services::lsp::client::{
    IdGen, Incoming, MessageId, Notification, ProtocolError, Request, completion_params,
    did_change_params, did_close_params, did_open_params, initialize_params, parse_incoming,
    rename_params, text_position_params,
};
use serde_json::{Value, json};

#[test]
fn three_provider_spellings_mean_supported() {
    let caps = json!({
        "completionProvider": true,
        "hoverProvider": { "contentFormat": ["markdown"] },
        "signatureHelpProvider": {},
        "definitionProvider": false,
    });
    assert!(provider(Some(&caps), "completionProvider"));
    assert!(provider(Some(&caps), "hoverProvider"), "对象即支持");
    assert!(
        provider(Some(&caps), "signatureHelpProvider"),
        "空对象也是支持"
    );
    assert!(!provider(Some(&caps), "definitionProvider"));
    assert!(!provider(Some(&caps), "renameProvider"), "缺省即不支持");
    assert!(!provider(None, "completionProvider"));
}

#[test]
fn malformed_provider_values_are_not_support() {
    let caps = json!({ "hoverProvider": "yes", "renameProvider": 1 });
    assert!(!provider(Some(&caps), "hoverProvider"));
    assert!(!provider(Some(&caps), "renameProvider"), "不认识的形状不猜");
}

#[test]
fn initialize_result_maps_to_five_bits() {
    let result = json!({
        "capabilities": {
            "completionProvider": { "triggerCharacters": ["."] },
            "hoverProvider": true,
            "definitionProvider": true
        }
    });
    let caps = caps_from_initialize(&result);
    assert_eq!(
        caps,
        ServerCaps {
            completion: true,
            hover: true,
            signature: false,
            definition: true,
            rename: false,
        }
    );

    let empty = caps_from_initialize(&json!({}));
    assert!(empty.is_none(), "没有 capabilities 就是一项都没有");
}

#[test]
fn degraded_reason_names_every_missing_capability() {
    let caps = ServerCaps {
        completion: true,
        hover: false,
        signature: false,
        definition: true,
        rename: false,
    };
    assert_eq!(missing_labels(caps), vec!["悬停说明", "签名帮助", "重命名"]);
    let reason = degraded_reason(caps).expect("有缺失就有原因");
    assert!(reason.contains("悬停说明") && reason.contains("重命名"));

    let full = ServerCaps {
        completion: true,
        hover: true,
        signature: true,
        definition: true,
        rename: true,
    };
    assert_eq!(degraded_reason(full), None, "全都有就不算降级");

    let reason = degraded_reason(ServerCaps::NONE).expect("一项都没有要给原因");
    assert!(reason.contains("任何能力"), "{reason}");
}

#[test]
fn request_and_notification_bodies_carry_the_version() {
    let request = Request::new(0, "initialize", json!({"a": 1}));
    let body: Value = serde_json::from_slice(&request.body()).expect("合法 JSON");
    assert_eq!(body["jsonrpc"], "2.0");
    assert_eq!(body["id"], 0);
    assert_eq!(body["method"], "initialize");

    let notification = Notification::new("initialized", json!({}));
    let body: Value = serde_json::from_slice(&notification.body()).expect("合法 JSON");
    assert_eq!(body["jsonrpc"], "2.0");
    assert!(body.get("id").is_none(), "通知不带 id");
}

#[test]
fn incoming_distinguishes_four_kinds() {
    let response =
        parse_incoming(br#"{"jsonrpc":"2.0","id":3,"result":{"ok":true}}"#).expect("应答");
    match response {
        Incoming::Response { id, result } => {
            assert_eq!(id, MessageId::Number(3));
            assert_eq!(result["ok"], true);
        }
        other => panic!("应当是 Response，得到 {other:?}"),
    }

    let failure =
        parse_incoming(br#"{"jsonrpc":"2.0","id":4,"error":{"code":-32601,"message":"no"}}"#)
            .expect("错误应答");
    match failure {
        Incoming::Failure { id, code, message } => {
            assert_eq!(id, MessageId::Number(4));
            assert_eq!(code, -32601);
            assert_eq!(message, "no");
        }
        other => panic!("应当是 Failure，得到 {other:?}"),
    }

    let notification = parse_incoming(
        br#"{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{}}"#,
    )
    .expect("推送");
    match notification {
        Incoming::Notification { method, params } => {
            assert_eq!(method, "textDocument/publishDiagnostics");
            assert_eq!(params, json!({}));
        }
        other => panic!("应当是 Notification，得到 {other:?}"),
    }

    let server_request =
        parse_incoming(br#"{"jsonrpc":"2.0","id":"srv-1","method":"workspace/configuration"}"#)
            .expect("服务端反向请求");
    match server_request {
        Incoming::Request { id, method, .. } => {
            assert_eq!(
                id,
                MessageId::Text("srv-1".into()),
                "字符串 id 必须原样带回"
            );
            assert_eq!(method, "workspace/configuration");
        }
        other => panic!("应当是 Request，得到 {other:?}"),
    }
}

#[test]
fn request_with_unusable_id_is_an_error_not_a_notification() {
    // 带 id 但不是数字/字符串：既不是通知，也不该被静默忽略（否则对端永久等待应答）
    assert!(matches!(
        parse_incoming(br#"{"jsonrpc":"2.0","id":true,"method":"workspace/configuration"}"#),
        Err(ProtocolError::Unclassified)
    ));
}

#[test]
fn error_response_without_message_still_parses() {
    let failure =
        parse_incoming(br#"{"jsonrpc":"2.0","id":5,"error":{"code":-32602}}"#).expect("错误应答");
    match failure {
        Incoming::Failure { message, .. } => assert_eq!(message, "未知错误"),
        other => panic!("应当是 Failure，得到 {other:?}"),
    }
}

#[test]
fn malformed_bodies_are_rejected_with_reasons() {
    assert!(matches!(
        parse_incoming(b"not json"),
        Err(ProtocolError::Json(_))
    ));
    assert!(matches!(
        parse_incoming(b"[]"),
        Err(ProtocolError::NotObject)
    ));
    assert!(matches!(
        parse_incoming(br#"{"jsonrpc":"1.0","id":1,"result":null}"#),
        Err(ProtocolError::BadVersion)
    ));
    assert!(matches!(
        parse_incoming(br#"{"jsonrpc":"2.0"}"#),
        Err(ProtocolError::Unclassified)
    ));
}

#[test]
fn id_generator_is_monotonic() {
    let mut ids = IdGen::default();
    assert_eq!(ids.last(), 0);
    assert_eq!(ids.next_id(), 1);
    assert_eq!(ids.next_id(), 2);
    assert_eq!(ids.last(), 2);
}

#[test]
fn initialize_params_declare_only_implemented_capabilities() {
    let params = initialize_params(None);
    assert_eq!(
        params["capabilities"]["workspace"]["configuration"], false,
        "不支持 workspace/configuration 就不声明"
    );
    assert_eq!(
        params["capabilities"]["textDocument"]["completion"]["completionItem"]["snippetSupport"],
        false
    );
    assert!(
        params["processId"].is_number(),
        "要带 pid，服务端据此回收孤儿进程"
    );
    assert!(params.get("rootUri").is_none(), "没有根目录就不发该字段");

    let with_root = initialize_params(Some("file:///D:/proj"));
    assert_eq!(with_root["rootUri"], "file:///D:/proj");
}

#[test]
fn document_sync_params_send_whole_text() {
    let open = did_open_params("file:///a.sql", "sql", 1, "select 1");
    assert_eq!(open["textDocument"]["text"], "select 1");
    assert_eq!(open["textDocument"]["languageId"], "sql");

    let change = did_change_params("file:///a.sql", 2, "select 2");
    assert_eq!(change["contentChanges"][0]["text"], "select 2");
    assert!(
        change["contentChanges"][0].get("range").is_none(),
        "整篇同步不发 range（发了就是增量语义）"
    );

    assert_eq!(
        did_close_params("file:///a.sql")["textDocument"]["uri"],
        "file:///a.sql"
    );
}

#[test]
fn position_params_lay_out_line_and_character() {
    let params = text_position_params("file:///a.sql", LspPosition::new(3, 7));
    assert_eq!(params["position"]["line"], 3);
    assert_eq!(params["position"]["character"], 7);
    assert_eq!(
        completion_params("file:///a.sql", LspPosition::new(0, 0)),
        params_with("file:///a.sql")
    );

    let rename = rename_params("file:///a.sql", LspPosition::new(1, 2), "new_t");
    assert_eq!(rename["newName"], "new_t");
    assert_eq!(rename["position"]["line"], 1);
}

fn params_with(uri: &str) -> Value {
    json!({ "textDocument": { "uri": uri }, "position": { "line": 0, "character": 0 } })
}
