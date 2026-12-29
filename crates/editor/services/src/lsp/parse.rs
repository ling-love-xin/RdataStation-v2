// 责任: LSP 响应 JSON → 编辑器契约的唯一转换点（completion / hover / signatureHelp / definition）。
//
// 口径：
// - 入参一律 `serde_json::Value`（服务端原样响应），**不**依赖 `lsp-types` 结构体：
//   协议字段名本身就是 JSON 键，多一层结构体只多一处版本耦合。
// - 协议允许的等价形状全在这里抹平（数组 / 包裹对象 / `Location` / `LocationLink` /
//   `MarkedString` 三种写法），上层拿到的永远只有契约类型。
// - 显式不做的转换写在此处，避免被读成"漏了"：
//   * completion 的 `textEdit.range` 不参与——契约只有 `insert_text`，按范围替换属内核职责；
//   * snippet 格式（`insertTextFormat == 2`）的占位符**原样透传**，展开属内核职责；
//   * `labelDetails`（协议新增）忽略，`label` 仍是显示名。
// - 空响应（`null` / 形状不符）一律给"没有"，不造空条目：`CompletionList::EMPTY` /
//   `None` / `SignatureHelp::default()` / 空 `Vec`。

use serde_json::Value;

use editor_model::contract::lsp::{
    CompletionItem, CompletionKind, CompletionList, DefinitionTarget, HoverInfo, LspPosition,
    Signature, SignatureHelp,
};

/// LSP `CompletionItemKind` 里与本仓语义能对上的那几个（其余一律 `Other`）
const KIND_METHOD: u64 = 2;
const KIND_FUNCTION: u64 = 3;
const KIND_KEYWORD: u64 = 14;
const KIND_SNIPPET: u64 = 15;

/// `textDocument/completion` 的响应：`CompletionItem[]` 或 `{ isIncomplete, items }`
pub fn completion(result: &Value) -> CompletionList {
    match result {
        Value::Array(items) => CompletionList {
            items: items.iter().filter_map(completion_item).collect(),
            is_incomplete: false,
        },
        Value::Object(map) => CompletionList {
            items: map
                .get("items")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(completion_item).collect())
                .unwrap_or_default(),
            is_incomplete: map
                .get("isIncomplete")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        _ => CompletionList::EMPTY,
    }
}

fn completion_item(value: &Value) -> Option<CompletionItem> {
    let label = value.get("label").and_then(Value::as_str)?;
    // 插入文本优先级：`textEdit.newText` → `insertText` → `label`（协议三种写法都认）
    let insert_text = value
        .get("textEdit")
        .and_then(|edit| edit.get("newText"))
        .and_then(Value::as_str)
        .or_else(|| value.get("insertText").and_then(Value::as_str))
        .unwrap_or(label);
    Some(CompletionItem::new(
        label,
        value.get("detail").and_then(Value::as_str).unwrap_or(""),
        insert_text,
        completion_kind(value.get("kind")),
    ))
}

fn completion_kind(raw: Option<&Value>) -> CompletionKind {
    match raw.and_then(Value::as_u64) {
        Some(KIND_KEYWORD) => CompletionKind::Keyword,
        Some(KIND_SNIPPET) => CompletionKind::Snippet,
        Some(KIND_METHOD) | Some(KIND_FUNCTION) => CompletionKind::Function,
        _ => CompletionKind::Other,
    }
}

/// `textDocument/hover` 的响应：`{ contents, range? }`；空文本与 `null` 都回 `None`
pub fn hover(result: &Value) -> Option<HoverInfo> {
    let info = HoverInfo::new(contents_text(result.get("contents")?));
    (!info.is_empty()).then_some(info)
}

/// `MarkedString | MarkedString[] | MarkupContent` 的文本化
fn contents_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(contents_text)
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        Value::Object(map) => map
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    }
}

/// `textDocument/signatureHelp` 的响应：`{ signatures, activeSignature?, activeParameter? }`
pub fn signature_help(result: &Value) -> SignatureHelp {
    let signatures = result
        .get("signatures")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(signature).collect())
        .unwrap_or_default();
    SignatureHelp {
        signatures,
        active_signature: index(result.get("activeSignature")),
        active_param: index(result.get("activeParameter")),
    }
}

fn index(raw: Option<&Value>) -> usize {
    raw.and_then(Value::as_u64).map(|n| n as usize).unwrap_or(0)
}

fn signature(value: &Value) -> Option<Signature> {
    let label = value.get("label").and_then(Value::as_str)?;
    let params = value
        .get("parameters")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|param| param_label(label, param))
                .collect()
        })
        .unwrap_or_default();
    Some(Signature {
        label: label.to_string(),
        params,
        documentation: documentation(value.get("documentation")),
    })
}

/// 参数标签：字符串直接用；`[起, 止]` 是 **UTF-16** 偏移，须按签名 label 切出来
fn param_label(signature_label: &str, param: &Value) -> Option<String> {
    match param.get("label")? {
        Value::String(text) => Some(text.clone()),
        Value::Array(bounds) => {
            let start = bounds.first()?.as_u64()? as usize;
            let end = bounds.get(1)?.as_u64()? as usize;
            utf16_slice(signature_label, start, end)
        }
        _ => None,
    }
}

/// 按 UTF-16 code unit 偏移取子串；起点落在字符内部、区间跑到文本之外都回 `None`
fn utf16_slice(text: &str, start: usize, end: usize) -> Option<String> {
    if start >= end {
        return None;
    }
    let mut units = 0usize;
    let mut out = String::new();
    let mut opened = false;
    for ch in text.chars() {
        let next = units + ch.len_utf16();
        if !opened {
            if units == start {
                opened = true;
            } else if units < start && next > start {
                return None;
            }
            if !opened {
                units = next;
                continue;
            }
        }
        if next > end {
            return None;
        }
        out.push(ch);
        units = next;
        if units == end {
            return Some(out);
        }
    }
    None
}

/// `string | MarkupContent` 的文档文本
fn documentation(raw: Option<&Value>) -> String {
    match raw {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Object(map)) => map
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    }
}

/// `textDocument/definition` 的响应：`Location | Location[] | LocationLink[] | null`
pub fn definition(result: &Value) -> Vec<DefinitionTarget> {
    match result {
        Value::Array(items) => items.iter().filter_map(definition_target).collect(),
        Value::Object(_) => definition_target(result).into_iter().collect(),
        _ => Vec::new(),
    }
}

fn definition_target(value: &Value) -> Option<DefinitionTarget> {
    // `Location { uri, range }`
    if let (Some(uri), Some(range)) = (
        value.get("uri").and_then(Value::as_str),
        value.get("range").and_then(|range| range.get("start")),
    ) {
        return Some(DefinitionTarget {
            uri: uri.to_string(),
            position: position(range)?,
        });
    }
    // `LocationLink { targetUri, targetSelectionRange | targetRange }`
    let uri = value.get("targetUri").and_then(Value::as_str)?;
    let start = value
        .get("targetSelectionRange")
        .or_else(|| value.get("targetRange"))
        .and_then(|range| range.get("start"))?;
    Some(DefinitionTarget {
        uri: uri.to_string(),
        position: position(start)?,
    })
}

fn position(value: &Value) -> Option<LspPosition> {
    Some(LspPosition::new(
        value.get("line")?.as_u64()? as u32,
        value.get("character")?.as_u64()? as u32,
    ))
}

#[cfg(test)]
mod tests {
    // 不用 `use super::*` 之外的隐式导入：本模块没有 glob 导入，但仍显式列函数，便于审阅覆盖面。
    use super::{completion, definition, hover, signature_help};
    use serde_json::json;

    #[test]
    fn a_plain_item_array_maps_kind_detail_and_insert_text() {
        let result = json!([
            { "label": "count", "kind": 3, "detail": "聚合函数", "insertText": "count(" },
            { "label": "SELECT", "kind": 14 },
            { "label": "for_each", "kind": 15, "insertText": "for_each(${1:item})" },
            { "label": "unknown", "kind": 6 }
        ]);
        let list = completion(&result);
        assert_eq!(list.items.len(), 4);
        assert_eq!(list.items[0].label, "count");
        assert_eq!(list.items[0].detail, "聚合函数");
        assert_eq!(list.items[0].insert_text, "count(");
        assert!(
            list.items[1].insert_text == "SELECT",
            "没有 insertText 时以 label 为准"
        );
        assert!(
            list.items[2].insert_text.contains("${1:item}"),
            "snippet 占位符原样透传"
        );
        assert_eq!(
            list.items[3].kind,
            editor_model::contract::lsp::CompletionKind::Other
        );
        assert!(!list.is_incomplete);
    }

    #[test]
    fn a_wrapped_list_reports_incomplete_and_text_edit_wins() {
        let result = json!({
            "isIncomplete": true,
            "items": [
                { "label": "to_date", "insertText": "to_date", "textEdit": { "newText": "to_date(" } }
            ]
        });
        let list = completion(&result);
        assert!(list.is_incomplete);
        assert_eq!(list.items.len(), 1);
        assert_eq!(
            list.items[0].insert_text, "to_date(",
            "textEdit.newText 优先"
        );
    }

    #[test]
    fn an_unexpected_shape_yields_an_empty_list() {
        assert!(completion(&json!("nope")).is_empty());
        assert!(completion(&json!(null)).is_empty());
        assert!(completion(&json!({ "items": "nope" })).is_empty());
    }

    #[test]
    fn hover_reads_markup_content_and_joins_marked_strings() {
        let markup = hover(&json!({ "contents": { "kind": "markdown", "value": "**count**" } }));
        assert_eq!(
            markup.map(|info| info.markdown),
            Some("**count**".to_string())
        );

        let joined = hover(&json!({
            "contents": [
                { "language": "sql", "value": "count(*)" },
                "第二段",
                { "language": "sql", "value": "" }
            ]
        }));
        assert_eq!(
            joined.map(|info| info.markdown),
            Some("count(*)\n\n第二段".to_string())
        );
    }

    #[test]
    fn blank_hover_is_reported_as_none() {
        assert!(hover(&json!({ "contents": "" })).is_none());
        assert!(hover(&json!({ "contents": { "kind": "plaintext", "value": "   " } })).is_none());
        assert!(hover(&json!(null)).is_none());
    }

    #[test]
    fn numeric_param_bounds_slice_the_signature_label_by_utf16_units() {
        // `substr(text: string, start: int)` 里 `text` 是第 7 到第 11 个 UTF-16 unit
        let result = json!({
            "signatures": [
                {
                    "label": "substr(text: string, start: int) -> string",
                    "parameters": [{ "label": [7, 11] }, { "label": "start: int" }],
                    "documentation": { "kind": "markdown", "value": "子串" }
                }
            ],
            "activeSignature": 0,
            "activeParameter": 1
        });
        let help = signature_help(&result);
        assert_eq!(help.signatures.len(), 1);
        assert_eq!(
            help.signatures[0].params,
            vec!["text".to_string(), "start: int".to_string()]
        );
        assert_eq!(help.signatures[0].documentation, "子串");
        assert_eq!(help.active_param, 1);
        assert_eq!(
            help.active().map(|sig| sig.label.as_str()),
            Some(help.signatures[0].label.as_str())
        );
    }

    #[test]
    fn signature_indexes_past_the_end_fall_back_to_the_first_signature() {
        let result = json!({
            "signatures": [{ "label": "f(a)" }, { "label": "f(a, b)" }],
            "activeSignature": 9,
            "activeParameter": 3
        });
        let help = signature_help(&result);
        assert_eq!(
            help.active_signature, 9,
            "越界原样保留，是否退回由 `active()` 决定"
        );
        assert_eq!(help.active_param, 3);
        assert_eq!(help.active().map(|sig| sig.label.as_str()), Some("f(a)"));
        assert!(signature_help(&json!({ "signatures": [] })).is_empty());
    }

    #[test]
    fn definition_accepts_locations_location_links_and_single_objects() {
        let locations = definition(&json!([
            { "uri": "file:///a.sql", "range": { "start": { "line": 3, "character": 5 }, "end": { "line": 3, "character": 9 } } },
            { "targetUri": "file:///b.sql", "targetRange": { "start": { "line": 1, "character": 0 } }, "targetSelectionRange": { "start": { "line": 2, "character": 1 } } }
        ]));
        assert_eq!(locations.len(), 2);
        assert_eq!(locations[0].uri, "file:///a.sql");
        assert_eq!(locations[0].position.line, 3);
        assert_eq!(
            locations[1].position.line, 2,
            "LocationLink 取 targetSelectionRange"
        );

        let single = definition(
            &json!({ "uri": "file:///c.sql", "range": { "start": { "line": 0, "character": 0 } } }),
        );
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].uri, "file:///c.sql");
        assert!(definition(&json!(null)).is_empty());
    }
}
