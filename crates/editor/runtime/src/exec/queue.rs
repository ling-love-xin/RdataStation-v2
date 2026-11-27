// 责任: 排队——每文档 FIFO（同一文档一次只跑一条）+ 全局并发上限；本文件只决定"下一条该谁跑"。
//
// 为什么同文档要串行：笔记本"全部运行"按 cell 顺序提交，内核是有状态的，并行会把输出与
// execution_count 搅在一起；SQL 面板同一文档连跑两条也会争同一连接与结果格。
// 跨文档则并行到上限：两个编辑器窗口各跑各的，不该互相等。
//
// 排队项只持请求与取消令牌：校验在入队前就完成（不合法的不进队列），真正的后端对象在轮到
// 它时才取——排队期间后端被替换（M5 热切）也不会把旧句柄交给新活。

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use editor_model::contract::exec::{ExecBackend, ExecRequest};
use editor_model::ids::DocumentId;
use editor_model::session::BackendKind;

use crate::exec::cancel::CancelToken;
use crate::exec::{RunKey, Running, State};

/// 已在队列里等的一条
pub(crate) struct Pending {
    pub request: ExecRequest,
    pub token: CancelToken,
}

impl Pending {
    pub(crate) fn key(&self) -> RunKey {
        (
            self.request.document().clone(),
            self.request.handle().to_string(),
        )
    }
}

/// 轮到跑的一条（已从队列取出，同时在 `running` 里登记过）
///
/// 后端对象在轮到它时才从装配表取：排队期间后端被替换（M5 热切），拿到的就是新的那份。
pub(crate) struct Job {
    pub request: ExecRequest,
    pub backend: Arc<dyn ExecBackend>,
    /// 取消位：编排层在超时闹钟与用户取消时都要用它，所以随 job 一起交出去
    pub token: CancelToken,
}

/// 该文档有没有在跑的（同文档串行的判据）
pub(crate) fn document_busy(state: &State, document: &DocumentId) -> bool {
    state.running.keys().any(|(doc, _)| doc == document)
}

/// 同文档已有多少条挡在前面：0 = 立刻能跑；1 = 有一条在跑；2 = 在跑 + 一条排队
///
/// 同时要看全局：名额已满时，即便本条是该文档第一条，也得等别处腾位子——所以取两者较大值。
/// 只取"较大"而不相加：同文档挡路与全局排队说的是同一批前面的活，相加会重复计数。
pub(crate) fn ahead_of(state: &State, document: &DocumentId) -> usize {
    let queued = state.queues.get(document).map_or(0, VecDeque::len);
    let same_document = if document_busy(state, document) {
        queued + 1
    } else {
        queued
    };
    let global = (state.running.len() + state.queued_total() + 1)
        .saturating_sub(state.max_parallel);
    same_document.max(global)
}

/// 同一 (文档, handle) 是否已在跑 / 已在排队
pub(crate) fn occupied(state: &State, key: &RunKey) -> bool {
    if state.running.contains_key(key) {
        return true;
    }
    state
        .queues
        .get(&key.0)
        .is_some_and(|queue| queue.iter().any(|pending| pending.key() == *key))
}

/// 入队（调用方保证校验已通过）
pub(crate) fn enqueue(state: &mut State, request: ExecRequest, token: CancelToken) {
    state
        .queues
        .entry(request.document().clone())
        .or_default()
        .push_back(Pending { request, token });
}

/// 找出下一条可以开跑的：全局未到上限，且该文档当前没有在跑的
///
/// 取值即登记：`running` 在这里插入，`dispatch::start` 只负责把 future 造出来。
pub(crate) fn next_runnable(
    state: &mut State,
    backends: &HashMap<BackendKind, Arc<dyn ExecBackend>>,
) -> Option<Job> {
    if state.running.len() >= state.max_parallel {
        return None;
    }
    let candidate = state
        .queues
        .iter()
        .find(|(document, queue)| {
            !queue.is_empty() && !document_busy(state, document)
        })
        .map(|(document, _)| document.clone())?;

    let pending = state.queues.get_mut(&candidate)?.pop_front()?;
    let kind = pending.request.backend();
    let backend = backends.get(&kind)?.clone();
    let key = pending.key();
    state.running.insert(
        key,
        Running {
            token: pending.token.clone(),
            backend: kind,
        },
    );
    Some(Job {
        request: pending.request,
        backend,
        token: pending.token,
    })
}

/// 从队列里撤掉一条还没开跑的；返回它（调用方据此补一条已取消的终态事件）
pub(crate) fn withdraw(state: &mut State, key: &RunKey) -> Option<ExecRequest> {
    let queue = state.queues.get_mut(&key.0)?;
    let index = queue.iter().position(|pending| pending.key() == *key)?;
    let request = queue.remove(index).map(|pending| pending.request);
    prune(state);
    request
}

/// 清掉空队列（不留空条目，`ahead_of` 与遍历都更干净）
pub(crate) fn prune(state: &mut State) {
    state.queues.retain(|_, queue| !queue.is_empty());
}
