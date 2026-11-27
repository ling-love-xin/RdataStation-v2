// 责任: LSP `initialize` 结果 → 五个能力位（菜单可见性与置灰的唯一依据）。
//
// 为什么用 `serde_json::Value` 而不是 lsp-types 的结构体：存进会话里的只是"有没有"这五个
// 布尔位（`ServerCaps`），其余字段（triggerCharacters、workDoneProgress、文档同步方式）
// 这一层用不到，也不需要为它们维护一份版本易变的镜像结构。
//
// 口径（LSP 3.17 的三种写法）：
// - 缺省 / `false` / `null` → 没有这个能力
// - `true` → 有
// - 对象（`{"resolveProvider": true, "triggerCharacters": [...]}`）→ 有（对象本身就是"支持"的证据）
// - 不认识的畸形值（字符串 / 数字）→ 没有（不猜）

use editor_model::contract::lsp::ServerCaps;
use serde_json::Value;

/// 从 `initialize` 的返回体（`{"capabilities": {...}}`）读能力位
pub fn caps_from_initialize(result: &Value) -> ServerCaps {
    let capabilities = result.get("capabilities");
    ServerCaps {
        completion: provider(capabilities, "completionProvider"),
        hover: provider(capabilities, "hoverProvider"),
        signature: provider(capabilities, "signatureHelpProvider"),
        definition: provider(capabilities, "definitionProvider"),
        rename: provider(capabilities, "renameProvider"),
    }
}

/// 某个 provider 字段是否表示"支持"
pub fn provider(capabilities: Option<&Value>, key: &str) -> bool {
    match capabilities.and_then(|caps| caps.get(key)) {
        Some(Value::Bool(true)) => true,
        Some(Value::Object(_)) => true,
        _ => false,
    }
}

/// 缺失能力的人话清单（用于 `LspStatus::Degraded` 的原因与"为什么这个菜单是灰的"）
pub fn missing_labels(caps: ServerCaps) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if !caps.completion {
        missing.push("补全");
    }
    if !caps.hover {
        missing.push("悬停说明");
    }
    if !caps.signature {
        missing.push("签名帮助");
    }
    if !caps.definition {
        missing.push("跳定义");
    }
    if !caps.rename {
        missing.push("重命名");
    }
    missing
}

/// 降级说明：一个能力都没有时不该说"已降级"，而该说"这个服务什么都不支持"
pub fn degraded_reason(caps: ServerCaps) -> Option<String> {
    let missing = missing_labels(caps);
    if missing.len() == 5 {
        return Some("服务未声明任何能力（补全 / 悬停 / 签名 / 跳定义 / 重命名都没有）".to_string());
    }
    if missing.is_empty() {
        return None;
    }
    Some(format!("服务缺少：{}", missing.join("、")))
}
