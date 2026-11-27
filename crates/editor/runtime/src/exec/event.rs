// 责任: 事件归一——把三种后端（连接 / 内核 / 进程）的产出收成同一套 `Started → Chunk* → Finished`，
//        并保证终态信封的 document / handle / elapsed 与请求一致。
//
// 为什么需要这一层：后端只认识"交信封"与"往 sink 写"，它们各自的做法不同（表格后端不产生块、
// 进程后端边跑边写、内核后端块与富输出混在一起）。若让 ui 自己兼容三种形状，每加一种后端都要
// 改界面；归一后 ui 只需认一条规则：
//   - 空串块不产生事件（空行仍是块，`StreamChunk::is_blank` 与"空串"是两件事）；
//   - 结束之后的迟到块直接丢（后端收流线程可能比 future 晚一步），不产生"结束又冒出来的输出"；
//   - 失败也一定落成 `Outcome::Error` 信封（消息为空时补一句可读的兜底），终态永远可等。
// "首批 vs 追加"不额外打标：ui 按"这一格此前有没有块"自己判断，事件形状保持最小。

use editor_model::contract::exec::ExecEvent;
use editor_model::contract::ContractError;
use editor_model::ids::DocumentId;
use editor_model::result::{Envelope, Outcome, StreamChunk};

/// 失败且后端没给原因时的兜底文案（不把空错误当成"成功"）
pub const EMPTY_ERROR: &str = "执行失败（后端未给出原因）";

pub fn started(document: &DocumentId, handle: &str) -> ExecEvent {
    ExecEvent::Started {
        document: document.clone(),
        handle: handle.to_string(),
    }
}

/// 一段途中输出：空串丢弃（返回 `None`），其余原样包成事件
pub fn chunk(document: &DocumentId, handle: &str, chunk: StreamChunk) -> Option<ExecEvent> {
    if chunk.text().is_empty() {
        return None;
    }
    Some(ExecEvent::Chunk {
        document: document.clone(),
        handle: handle.to_string(),
        chunk,
    })
}

/// 终态：把"后端交的信封 / 后端报的错"归一成一条 `Finished`
///
/// 归一的三件事：① 文档与 handle 以请求为准（后端抄错也不会让 ui 找错格）；
/// ② elapsed 缺失时用编排侧掐的表补上；③ 错误消息为空时补兜底文案。
pub fn finished(
    document: &DocumentId,
    handle: &str,
    elapsed_ms: Option<u64>,
    result: Result<Envelope, ContractError>,
) -> ExecEvent {
    let envelope = match result {
        Ok(envelope) => {
            let document_ok = envelope.document() == document;
            let handle_ok = envelope.handle() == handle;
            let elapsed = envelope.elapsed_ms().or(elapsed_ms);
            if document_ok && handle_ok && envelope.elapsed_ms().is_some() {
                envelope
            } else {
                Envelope::new(
                    document.as_str(),
                    handle,
                    elapsed,
                    envelope.outcome().clone(),
                )
            }
        }
        Err(error) => {
            let message = error.message().trim();
            let message = if message.is_empty() {
                EMPTY_ERROR.to_string()
            } else {
                message.to_string()
            };
            Envelope::new(
                document.as_str(),
                handle,
                elapsed_ms,
                Outcome::Error(message),
            )
        }
    };
    ExecEvent::Finished { envelope }
}
