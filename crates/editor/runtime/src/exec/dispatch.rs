// 责任: 单次派发——提交前校验、把一条"轮到跑"的执行变成 future、以及取消的两条分支。
// 队列与并发上限不在这里（`queue.rs`）：本文件假设交进来的 job 已经占好名额。
//
// 为什么校验要在入队前做：空代码 / 没执行器 / 后端不可用都属于"现在就知道跑不起来"，
// 不该排进队列再失败；而且校验失败不留任何登记，界面也不会闪一下"排队中"。
//
// 事件口径：`Started` 一定先于 `Finished`，且**必然是最后一条**——后端返回 `Err` 也翻成
// `Outcome::Error` 的信封，界面永远有一个终态可等（不会出现"按钮一直转"）。

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use editor_model::contract::exec::{ExecBackend, ExecHandle, ExecRequest};
use editor_model::contract::{BoxFuture, ContractError};
use editor_model::result::{Envelope, Outcome, ResultKind, StreamChunk};
use editor_model::session::BackendKind;

use crate::exec::event;
use crate::exec::queue::Job;
use crate::exec::{RunKey, lock, pump};

/// 后端种类的中文名（错误文案里说人话，不打印枚举）
pub fn backend_label(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::None => "无执行器",
        BackendKind::Connection => "SQL 连接",
        BackendKind::Kernel => "内核",
        BackendKind::Process => "进程",
    }
}

/// 提交前能查出来的失败：一次查完，文案各自说清楚"该去做什么"
pub(crate) fn validate(
    request: &ExecRequest,
    backends: &HashMap<BackendKind, Arc<dyn ExecBackend>>,
) -> Result<(), ContractError> {
    // 进程目标的"代码"本来就是可空的（程序与参数在 RunSpec 里，代码走 stdin）：只有
    // 连接 / 内核这类"内容就是语句"的目标才把空代码当错误
    let code_carries_body = !matches!(
        request.target(),
        editor_model::session::ExecTarget::Process(_)
    );
    if code_carries_body && request.is_empty() {
        return Err(ContractError::new("没有可执行内容：代码是空的"));
    }

    let kind = request.backend();
    if kind == BackendKind::None {
        return Err(ContractError::new(
            "这条会话没有绑定执行器：先选一个连接 / 内核 / 解释器",
        ));
    }
    let backend = backends.get(&kind).ok_or_else(|| {
        ContractError::new(format!(
            "没有注册{}后端：宿主尚未装配它",
            backend_label(kind)
        ))
    })?;
    if !backend.available() {
        return Err(ContractError::new(format!(
            "{}当前不可用：连接断开或解释器未安装",
            backend_label(kind)
        )));
    }
    Ok(())
}

/// 造出"跑这一条"的 future：名额已在 `queue::next_runnable` 里登记，本函数负责开始 / 途中输出 /
/// 收尾三件事，以及"结束之后不再接受块"的那道闸。
pub(crate) fn start(job: Job, inner: Arc<crate::exec::Inner>) -> BoxFuture<'static, ()> {
    let Job {
        request,
        backend,
        token,
    } = job;
    let document = request.document().clone();
    let claim = request.handle().to_string();
    let key: RunKey = (document.clone(), claim.clone());

    // 收流线程可能比 future 晚一步：先关闸再落终态，迟到的块直接丢，不会出现"结束又冒输出"
    let open = Arc::new(AtomicBool::new(true));
    let sink: editor_model::contract::exec::ChunkSink = {
        let open = Arc::clone(&open);
        let document = document.clone();
        let claim = claim.clone();
        let state = Arc::clone(&inner.state);
        Arc::new(move |chunk: StreamChunk| {
            if !open.load(Ordering::Acquire) {
                return;
            }
            if let Some(event) = event::chunk(&document, &claim, chunk) {
                lock(&state).push(event);
            }
        })
    };

    // 开跑前清掉上一条的口径：同一格重复执行不该继承旧的"已中断"
    lock(&inner.state).clear_cancel(&key);

    // 超时（M3-4）：到点先记账再请求后端；闹钟是注入的，测试里可以手动点火
    if let Some(timeout) = inner.timeout_setting() {
        let state = Arc::clone(&inner.state);
        let backend = Arc::clone(&backend);
        let token = token.clone();
        let alarm_key = key.clone();
        let alarm_handle = ExecHandle::new(document.clone(), claim.clone());
        (timeout.alarm)(
            timeout.after,
            Box::new(move || {
                lock(&state).mark_requested(&alarm_key, crate::exec::cancel::StopCause::Timeout);
                if backend.cancel(&alarm_handle) {
                    token.request();
                }
            }),
        );
    }

    Box::pin(async move {
        lock(&inner.state).push(event::started(&document, &claim));

        let started = Instant::now();
        let result = backend.run(request, sink).await;
        let elapsed = Some(started.elapsed().as_millis() as u64);

        // 先关闸（块不再进事件流），再落终态
        open.store(false, Ordering::Release);
        let finished = event::finished(&document, &claim, elapsed, result);
        let cancelled = finished
            .envelope()
            .map(|envelope| envelope.kind() == ResultKind::Cancelled)
            .unwrap_or(false);
        {
            let mut guard = lock(&inner.state);
            guard.push(finished);
            // 真的停下了才记"已收尾"；超时到了但后端照跑完，就清掉，免得界面假称"已终止"
            if cancelled {
                guard.mark_settled(&key);
            } else {
                guard.clear_cancel(&key);
            }
            guard.release(&key);
        }

        // 名额刚还回去：立刻把下一条拉起来（否则队列会一直停着，等下一次 submit 才动）
        pump(&inner);
    })
}

/// 取消：还没开跑的直接从队列撤掉并补一条终态；在跑的交给后端，后端说停不下来就照实返回 false
pub(crate) fn cancel(handle: &ExecHandle, inner: &Arc<crate::exec::Inner>) -> bool {
    let key: RunKey = (handle.document().clone(), handle.key().to_string());

    {
        let mut guard = lock(&inner.state);
        if let Some(request) = crate::exec::queue::withdraw(&mut guard, &key) {
            guard.push(event::finished(
                request.document(),
                request.handle(),
                None,
                Ok(Envelope::new(
                    request.document().as_str(),
                    request.handle(),
                    None,
                    Outcome::Cancelled,
                )),
            ));
            // 它本来就没跑：直接记成"已收尾"，不再有 Requested 阶段
            guard.mark_requested(&key, crate::exec::cancel::StopCause::User);
            guard.mark_settled(&key);
            return true;
        }
    }

    let running = {
        let guard = lock(&inner.state);
        guard
            .running
            .get(&key)
            .map(|entry| (entry.backend, entry.token.clone()))
    };
    let Some((kind, token)) = running else {
        return false;
    };
    let accepted = inner
        .backend_snapshot()
        .get(&kind)
        .map(|backend| backend.cancel(handle))
        .unwrap_or(false);
    if accepted {
        token.request();
        lock(&inner.state).mark_requested(&key, crate::exec::cancel::StopCause::User);
    }
    accepted
}
