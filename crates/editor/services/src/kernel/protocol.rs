// 责任: 内核报文的两端——把 Jupyter 报文解析成编辑器能画的载荷（流 / 富输出 / 错误文本），
//       把一次执行的结束态与"中断能不能真断"翻成模型侧结论。纯映射，不做 I/O、不起进程。
//
// 为什么这里不自己拆帧 / 拼 JSON：ZMQ 四通道、消息签名、header 版本全在 `rds_kernel`
// （`jupyter_zmq_client` + `jupyter_protocol`）。本文件只回答两件事：报文里拿出来的东西
// 对应模型哪个类型；这个平台能不能真的打断内核。

use base64::Engine as _;
use editor_model::contract::ContractError;
use editor_model::result::{RichData, RichOutput, Stream, StreamChunk};
use jupyter_protocol::Media;
use jupyter_protocol::messaging::JupyterMessage;
use rds_kernel::KernelInterruptMode;
use serde_json::Value;

/// 富输出的 MIME 优先级（同一 bundle 里取到的每类最多一条，按此顺序排列）
///
/// 为什么要有固定优先级：内核常同时给 `text/plain` 与 `text/html`（或 `image/png`），
/// 条数随内核版本变。不排序，UI 同一份结果在不同内核上的卡片顺序就会变。
pub const MIME_RANK: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/svg+xml",
    "text/html",
    "text/markdown",
    "text/latex",
    "text/plain",
    "application/vnd.dataresource+json",
    "application/json",
    "application/geo+json",
    "application/vnd.plotly.v1+json",
];

/// 一次执行的结束态（shell 通道 `execute_reply.status` 翻过来）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnEnd {
    Completed,
    Errored,
    Aborted,
}

impl TurnEnd {
    /// 只认 Jupyter 定义的三种；别的字符串说明协议变了——返回 `None`，调用方按"未收口"处理
    pub fn from_reply_status(status: &str) -> Option<Self> {
        match status {
            "ok" => Some(Self::Completed),
            "error" => Some(Self::Errored),
            "abort" => Some(Self::Aborted),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Completed => "完成",
            Self::Errored => "出错",
            Self::Aborted => "已中止",
        }
    }
}

/// 中断该怎么执行：发协议请求，还是只能重启内核
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterruptPlan {
    /// 走 control 通道的 `interrupt_request`（Python 与多数内核）
    Request,
    /// 平台投不了信号：只能重启（内核态丢失），必须先明确提示
    Restart,
}

impl InterruptPlan {
    /// 需要告诉用户的话（`Request` 时为 `None`：什么都没发生，不必提示）
    pub fn notice(self, language: &str) -> Option<String> {
        match self {
            Self::Request => None,
            Self::Restart => Some(format!(
                "{language} 内核声明 signal 式中断，Windows 没有给子进程投递 SIGINT 的标准方式；\
                 本次不发送无效的中断请求，请重启内核（内核里的变量与导入会丢失）"
            )),
        }
    }
}

/// 中断判据的唯一入口（`cfg!` 只在这里读，测试可以对两个平台各断言一次）
pub fn interrupt_plan(mode: KernelInterruptMode, on_windows: bool) -> InterruptPlan {
    match mode {
        KernelInterruptMode::Message => InterruptPlan::Request,
        // signal 在 Unix 上是真的；Windows 上没有标准投递方式（旧实现发 control 请求，
        // 内核不认，表现为"按钮点了没反应"——这里改成明确降级）
        KernelInterruptMode::Signal if on_windows => InterruptPlan::Restart,
        KernelInterruptMode::Signal => InterruptPlan::Request,
    }
}

/// 当前平台是否 Windows（单独成函数，便于测试覆盖两个分支）
pub fn on_windows() -> bool {
    cfg!(windows)
}

/// 一段 stdout / stderr
///
/// 空串不产生块：内核在单元结束时经常补发一个空 `stream`，那是收尾信号不是输出。
/// 未知通道名（协议扩展）丢弃，不猜成 stdout。
pub fn stream_chunk(name: &str, text: &str) -> Option<StreamChunk> {
    if text.is_empty() {
        return None;
    }
    let stream = match name {
        "stdout" => Stream::Stdout,
        "stderr" => Stream::Stderr,
        _ => return None,
    };
    Some(StreamChunk::new(stream, text))
}

/// 把 mime bundle 翻成富输出（按 [`MIME_RANK`] 排序、每类最多一条）
///
/// 取舍：
/// - 图片（png/jpeg/gif）解成 `RichData::Bytes`：UI 的 loader 只吃字节，不吃 base64 串；
///   解不开（内核给了坏串）就丢掉这一类，`text/plain` 兜底仍在，不整条失败。
/// - svg / html / markdown / latex / plain / json 一律 `RichData::Text`：GPUI 没有 DOM，
///   这些要么当文本卡、要么由 UI 自己挑渲染器，模型层不解释内容。
/// - widget / vdom / vega 之类的交互载荷不认：没有 DOM 就没有宿主，收进来只会显示空白卡。
pub fn rich_outputs(media: &Media) -> Vec<RichOutput> {
    let mut slots: Vec<Option<RichOutput>> = vec![None; MIME_RANK.len()];
    for item in &media.content {
        let mime = item.mime_type();
        let Some(rank) = MIME_RANK.iter().position(|known| *known == mime) else {
            continue;
        };
        if slots[rank].is_some() {
            continue;
        }
        slots[rank] = convert(item, mime);
    }
    slots.into_iter().flatten().collect()
}

/// 单条 MIME → 富输出（解不开返回 `None`）
fn convert(item: &jupyter_protocol::MediaType, mime: &str) -> Option<RichOutput> {
    match item {
        jupyter_protocol::MediaType::Png(text)
        | jupyter_protocol::MediaType::Jpeg(text)
        | jupyter_protocol::MediaType::Gif(text) => decode_image(mime, text),
        jupyter_protocol::MediaType::Svg(text) => {
            Some(RichOutput::new(mime, RichData::Text(text.clone())))
        }
        jupyter_protocol::MediaType::Html(text) => {
            Some(RichOutput::new(mime, RichData::Text(text.clone())))
        }
        jupyter_protocol::MediaType::Markdown(text) => {
            Some(RichOutput::new(mime, RichData::Text(text.clone())))
        }
        jupyter_protocol::MediaType::Latex(text) => {
            Some(RichOutput::new(mime, RichData::Text(text.clone())))
        }
        jupyter_protocol::MediaType::Plain(text) => {
            Some(RichOutput::new(mime, RichData::Text(text.clone())))
        }
        jupyter_protocol::MediaType::Json(value) => json_output(mime, value),
        jupyter_protocol::MediaType::GeoJson(value) => json_output(mime, value),
        jupyter_protocol::MediaType::Plotly(value) => json_output(mime, value),
        jupyter_protocol::MediaType::DataTable(value) => {
            let text = serde_json::to_string(value.as_ref()).ok()?;
            Some(RichOutput::new(mime, RichData::Text(text)))
        }
        // 交互载荷与未知类型：不认（`MediaType` 是 non_exhaustive，必须有兜底）
        _ => None,
    }
}

/// JSON 类载荷：序列化回字符串（模型层只存文本，不解释结构）
fn json_output(mime: &str, value: &Value) -> Option<RichOutput> {
    let text = value.to_string();
    if text == "null" {
        return None;
    }
    Some(RichOutput::new(mime, RichData::Text(text)))
}

/// base64 图片 → 字节（空白先剔掉：部分内核按行折行，严格解码会整类失败）
fn decode_image(mime: &str, encoded: &str) -> Option<RichOutput> {
    let cleaned: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .ok()?;
    if bytes.is_empty() {
        return None;
    }
    Some(RichOutput::new(mime, RichData::Bytes(bytes)))
}

/// 执行的错误文本：traceback 逐行保留（内核给的就是给人看的）
///
/// traceback 为空时退到 `ename: evalue`；两者都空才给一句兜底，绝不返回空串
/// （空串在 UI 上等于"什么错都没说"）。
pub fn error_text(ename: &str, evalue: &str, traceback: &[String]) -> String {
    if !traceback.is_empty() {
        return traceback.join("\n");
    }
    let head = match (ename.is_empty(), evalue.is_empty()) {
        (false, false) => format!("{ename}: {evalue}"),
        (false, true) => ename.to_string(),
        (true, false) => evalue.to_string(),
        (true, true) => String::new(),
    };
    if head.is_empty() {
        "内核报告了错误，但没有给出原因".to_string()
    } else {
        head
    }
}

/// 解析一条线上报文（`JupyterMessage::from_value` 是 crate 的官方入口，不自己 match msg_type）
pub fn parse_message(value: Value) -> Result<JupyterMessage, ContractError> {
    JupyterMessage::from_value(value)
        .map_err(|error| ContractError::new(format!("内核报文解析失败：{error}")))
}

/// 把报文序列化回 JSON（对照测试 / 日志用；`JupyterMessage` 只有 `Serialize`）
pub fn message_value(message: &JupyterMessage) -> Result<Value, ContractError> {
    serde_json::to_value(message)
        .map_err(|error| ContractError::new(format!("内核报文序列化失败：{error}")))
}
