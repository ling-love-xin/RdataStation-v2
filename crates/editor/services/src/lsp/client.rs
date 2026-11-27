// 责任: JSON-RPC 2.0 消息的构造与识别（LSP 的语义层；不含进程、线程与超时）。
//
// 分工：`framing` 只管"字节 ↔ 正文"；本文件管"正文 → 哪一类消息 / 参数长什么样"；
// 拉起进程、写 stdin、按 `uri` 分发事件在 M2-2 的 `lsp/mod.rs`（池化）里做。
//
// 口径：
// - 出站：自己发的永远只有 `Request`（要应答）与 `Notification`（不要应答）两种。
// - 入站：四类都要认——`Response`（对我们请求的应答）/ `Failure`（带 error 的应答）/
//   `Notification`（无 id 的服务端推送）/ `Request`（**服务端反向请求**，例如
//   `workspace/configuration`、`window/workDoneProgress/create`；不认它会导致客户端卡住）。
// - 文本同步一律**整篇发送**（Full sync）：编辑器正文由 UI 层持有，这里不做增量计算；
//   增量同步要在客户端维护一份镜像，收益（省带宽）远小于"镜像不同步"的风险。
// - `initialize` 的 `capabilities` 只声明我们真的实现了的：多声明一项，服务端就会发来
//   我们答不出的请求（例如 workspace edit），表现为功能"半死"。

use editor_model::contract::lsp::LspPosition;
use serde_json::{json, Value};

/// JSON-RPC 版本字面串（每个消息都必须带）
pub const JSONRPC_VERSION: &str = "2.0";

/// 出站请求（要应答）
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub id: i64,
    pub method: String,
    pub params: Value,
}

/// 出站通知（不要应答）
#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    pub method: String,
    pub params: Value,
}

impl Request {
    pub fn new(id: i64, method: impl Into<String>, params: Value) -> Self {
        Self {
            id,
            method: method.into(),
            params,
        }
    }

    /// 序列化成可直接交给 `framing::encode` 的正文
    pub fn body(&self) -> Vec<u8> {
        json!({"jsonrpc": JSONRPC_VERSION, "id": self.id, "method": self.method, "params": self.params})
            .to_string()
            .into_bytes()
    }
}

impl Notification {
    pub fn new(method: impl Into<String>, params: Value) -> Self {
        Self {
            method: method.into(),
            params,
        }
    }

    pub fn body(&self) -> Vec<u8> {
        json!({"jsonrpc": JSONRPC_VERSION, "method": self.method, "params": self.params})
            .to_string()
            .into_bytes()
    }
}

/// 消息 id（LSP 允许数字或字符串；应答必须用**同一种类型**的同值 id 回去）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageId {
    Number(i64),
    Text(String),
}

impl MessageId {
    pub fn to_value(&self) -> Value {
        match self {
            Self::Number(value) => Value::from(*value),
            Self::Text(value) => Value::String(value.clone()),
        }
    }

    fn from_json(value: &Value) -> Option<Self> {
        match value {
            Value::Number(number) => number.as_i64().map(Self::Number),
            Value::String(text) => Some(Self::Text(text.clone())),
            _ => None,
        }
    }
}

/// 入站消息（四类都要区分，不能"只认应答"）
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// 对我们请求的应答（`result` 可能是 `null`）
    Response { id: MessageId, result: Value },
    /// 带 error 的应答（`code` / `message` 原样保留：`-32601` 不等于"没实现"以外的任何东西）
    Failure {
        id: MessageId,
        code: i64,
        message: String,
    },
    /// 服务端推送（`textDocument/publishDiagnostics`、`$/progress`…）
    Notification { method: String, params: Value },
    /// 服务端反向请求（要我们回一个应答；id 可能是字符串，**必须原样带回**）
    Request {
        id: MessageId,
        method: String,
        params: Value,
    },
}

/// 正文解析错误（对端丢来坏 JSON 或形状不对）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    /// 不是合法 JSON
    Json(String),
    /// 顶层不是对象
    NotObject,
    /// 缺少 `jsonrpc` 或不是 `"2.0"`
    BadVersion,
    /// 既不是应答也不是通知（没有 `id` 也没有 `method`）
    Unclassified,
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(raw) => write!(f, "LSP 正文不是合法 JSON：{raw}"),
            Self::NotObject => write!(f, "LSP 消息顶层不是对象"),
            Self::BadVersion => write!(f, "LSP 消息缺少 jsonrpc=2.0"),
            Self::Unclassified => write!(f, "LSP 消息既没有 id 也没有 method"),
        }
    }
}

impl std::error::Error for ProtocolError {}

/// 解析一条正文（来自 `framing::Frame::body`）
pub fn parse_incoming(body: &[u8]) -> Result<Incoming, ProtocolError> {
    let text = std::str::from_utf8(body).map_err(|err| ProtocolError::Json(err.to_string()))?;
    let value: Value = serde_json::from_str(text).map_err(|err| ProtocolError::Json(err.to_string()))?;
    let object = value.as_object().ok_or(ProtocolError::NotObject)?;
    if object.get("jsonrpc").and_then(Value::as_str) != Some(JSONRPC_VERSION) {
        return Err(ProtocolError::BadVersion);
    }

    let method = object.get("method").and_then(Value::as_str);
    let id = object.get("id");
    match (method, id) {
        (Some(method), Some(id_value)) => {
            let params = object.get("params").cloned().unwrap_or(Value::Null);
            // 带 id 但不是合法 id 类型的"请求"：不是通知，也不能当没看见（会永久悬挂）
            let id = MessageId::from_json(id_value).ok_or(ProtocolError::Unclassified)?;
            Ok(Incoming::Request {
                id,
                method: method.to_string(),
                params,
            })
        }
        (Some(method), None) => Ok(Incoming::Notification {
            method: method.to_string(),
            params: object.get("params").cloned().unwrap_or(Value::Null),
        }),
        (None, Some(id)) => {
            let id = MessageId::from_json(id).ok_or(ProtocolError::Unclassified)?;
            if let Some(error) = object.get("error") {
                return Ok(Incoming::Failure {
                    id,
                    code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
                    message: error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("未知错误")
                        .to_string(),
                });
            }
            Ok(Incoming::Response {
                id,
                result: object.get("result").cloned().unwrap_or(Value::Null),
            })
        }
        (None, None) => Err(ProtocolError::Unclassified),
    }
}

/// 请求 id 生成器（单调递增；`shutdown` 之后不再发放）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdGen {
    next: i64,
}

impl Default for IdGen {
    fn default() -> Self {
        Self { next: 0 }
    }
}

impl IdGen {
    pub fn next_id(&mut self) -> i64 {
        self.next += 1;
        self.next
    }

    pub fn last(&self) -> i64 {
        self.next
    }
}

/// 我们声明的客户端能力（**只写真的实现了的**）
pub fn client_capabilities() -> Value {
    json!({
        "textDocument": {
            // 整篇同步：不声明增量，服务端就不会发 range 型 didChange
            "synchronization": { "dynamicRegistration": false, "willSave": false, "willSaveWaitUntil": false, "didSave": true },
            "hover": { "contentFormat": ["plaintext", "markdown"] },
            "completion": { "completionItem": { "snippetSupport": false } },
            "publishDiagnostics": { "relatedInformation": true }
        },
        "workspace": { "workspaceFolders": false, "configuration": false }
    })
}

/// `initialize` 请求的参数（`root_uri` 为 `None` 时不发该字段）
pub fn initialize_params(root_uri: Option<&str>) -> Value {
    let mut params = json!({
        "processId": std::process::id(),
        "clientInfo": { "name": "RdataStation", "version": env!("CARGO_PKG_VERSION") },
        "capabilities": client_capabilities(),
        "trace": "off"
    });
    if let Some(uri) = root_uri {
        params["rootUri"] = Value::String(uri.to_string());
    }
    params
}

/// `textDocument/didOpen` 的参数（整篇正文）
pub fn did_open_params(uri: &str, language_id: &str, version: i64, text: &str) -> Value {
    json!({
        "textDocument": { "uri": uri, "languageId": language_id, "version": version, "text": text }
    })
}

/// `textDocument/didChange` 的参数（整篇替换，不用 `range`）
pub fn did_change_params(uri: &str, version: i64, text: &str) -> Value {
    json!({
        "textDocument": { "uri": uri, "version": version },
        "contentChanges": [ { "text": text } ]
    })
}

/// `textDocument/didClose` 的参数
pub fn did_close_params(uri: &str) -> Value {
    json!({ "textDocument": { "uri": uri } })
}

/// 位置类请求的公共参数（hover / signature / definition 共用）
pub fn text_position_params(uri: &str, position: LspPosition) -> Value {
    json!({
        "textDocument": { "uri": uri },
        "position": { "line": position.line, "character": position.character }
    })
}

/// `textDocument/completion` 的参数
pub fn completion_params(uri: &str, position: LspPosition) -> Value {
    text_position_params(uri, position)
}

/// `textDocument/rename` 的参数
pub fn rename_params(uri: &str, position: LspPosition, new_name: &str) -> Value {
    let mut params = text_position_params(uri, position);
    params["newName"] = Value::String(new_name.to_string());
    params
}
