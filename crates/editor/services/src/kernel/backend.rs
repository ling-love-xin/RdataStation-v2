// 责任: `BackendKind::Kernel` 的执行后端——按内核分槽、同一内核一次只跑一格、把内核事件
//       按 `msg_id` 归属分发给当次执行，再把这一格收口成 `Envelope`。
//
// 不拆理由: "路由（这段输出归哪一格）"与"收口（这一格算成功/失败/取消）"共用同一份归属状态
// （pending / claimed / dead）；拆成两个文件会让两处各自判一次"迟到事件怎么办"，口径必然分叉。
//
// 三条硬约束（改这个文件前先读完）：
//   1. `KernelSession::take_events()` 会把 receiver **move 走**（`crates/kernel/src/session.rs:215`）。
//      一个内核一辈子只能取一次事件流：`take_events` 只许出现在 `slot_for` 的启动分支里，
//      **绝不能在 `run` 里再取**（第二次拿到的是空 channel，第一次的消费方永远收不到东西）。
//   2. `msg_id` 是 `execute()` **之后**才有的，而 `stream` 事件可能先到。所以路由是
//      "begin → claim" 两态：claim 之前到达的事件先压缓冲，claim 时按 `msg_id` 补发；
//      不匹配的丢掉（那是上一格的迟到事件）。
//   3. 内核有状态：会话按 `KernelRef` 常驻，文档关闭**不**杀内核（跨文档共享变量是分析模式的正常预期）。
//      重启语义本版取"如实报错、不自动重启"（自动重启会静默丢变量与导入）。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use editor_model::contract::exec::{ChunkSink, ExecBackend, ExecHandle, ExecRequest};
use editor_model::contract::{BoxFuture, ContractError};
use editor_model::result::{Envelope, ExecMeta, Outcome, RichOutput, Stream, StreamChunk};
use editor_model::session::{BackendKind, ExecTarget};
use rds_kernel::{KernelEvent, KernelEventEnvelope, KernelSpec, KernelStatus};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use super::{KernelClient, protocol};

/// 互斥锁的唯一取法：被毒化（某线程 panic）时取回内部数据继续，不把整条执行链拖崩
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ===== 事件路由 ==============================================================================

/// 一个内核只有一条事件流，必须分发给"当次执行"
///
/// 状态只有三样：有没有执行方在等（`pending`）、这次执行的 `msg_id` 认领了没有（`claimed`）、
/// 会话是不是已经死了（`dead`）。`route` 被常驻 drain 任务调用，`begin/claim/end` 被 `run` 调用。
struct Router {
    state: Mutex<RouterState>,
}

struct RouterState {
    pending: Option<Pending>,
    /// 会话死亡原因（`Failed` / `Status(Stopped)` / 被取消时注入的说明）：此后同槽的请求直接报它
    dead: Option<String>,
}

struct Pending {
    tx: UnboundedSender<KernelEventEnvelope>,
    /// `claim` 之前到达的事件：`msg_id` 还没生成，只能先压着
    buffer: Vec<KernelEventEnvelope>,
    claimed: Option<String>,
}

impl Router {
    fn new() -> Self {
        Self {
            state: Mutex::new(RouterState {
                pending: None,
                dead: None,
            }),
        }
    }

    /// 开一次执行：拿到本次的事件口
    ///
    /// 同一内核的串行由 `Slot::gate` 保证；这里若还有上一份 `pending`（上一格没收干净），
    /// 直接替换——它的事件不会再有人认领，留着只会错发。
    fn begin(&self) -> UnboundedReceiver<KernelEventEnvelope> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        lock(&self.state).pending = Some(Pending {
            tx,
            buffer: Vec::new(),
            claimed: None,
        });
        rx
    }

    /// 认领本次执行的 `msg_id`：缓冲里属于它的事件按到达序补发，别的丢弃
    fn claim(&self, msg_id: &str) {
        let mut state = lock(&self.state);
        let Some(pending) = state.pending.as_mut() else {
            return;
        };
        pending.claimed = Some(msg_id.to_string());
        let buffered = std::mem::take(&mut pending.buffer);
        for envelope in buffered {
            if envelope.msg_id.as_deref() == Some(msg_id) {
                let _ = pending.tx.send(envelope);
            }
        }
    }

    /// 本次执行收尾：清掉等待位（之后的迟到事件直接丢弃）
    fn end(&self) {
        lock(&self.state).pending = None;
    }

    /// 会话死亡原因（`None` = 还活着）
    fn dead(&self) -> Option<String> {
        lock(&self.state).dead.clone()
    }

    /// 注入一条"这次执行到此为止"的说明（取消时用：平台断不了内核，只能如实收口）
    fn abort(&self, text: &str) {
        let mut state = lock(&self.state);
        state.dead = Some(text.to_string());
        if let Some(pending) = &state.pending {
            let _ = pending
                .tx
                .send(KernelEventEnvelope::session(KernelEvent::Failed(
                    text.to_string(),
                )));
        }
    }

    /// 分发一条内核事件（常驻 drain 任务调用，不做 I/O、不 await）
    fn route(&self, envelope: KernelEventEnvelope) {
        let mut state = lock(&self.state);
        if state.dead.is_some() {
            return;
        }
        // 会话级事件（无 parent）：`Failed` / `Stopped` 置槽死，并唤醒当次执行让它如实收口
        let session_dead = matches!(
            &envelope.event,
            KernelEvent::Failed(_) | KernelEvent::Status(KernelStatus::Stopped)
        );
        if session_dead {
            state.dead = Some(match &envelope.event {
                KernelEvent::Failed(text) => text.clone(),
                _ => "内核已停止".to_string(),
            });
            if let Some(pending) = &state.pending {
                let _ = pending.tx.send(envelope);
            }
            return;
        }
        let Some(pending) = state.pending.as_mut() else {
            return;
        };
        match (&envelope.msg_id, &pending.claimed) {
            // 没有归属的事件（status 等）：无条件接受
            (None, _) => {
                let _ = pending.tx.send(envelope);
            }
            (Some(msg_id), Some(claimed)) if msg_id == claimed => {
                let _ = pending.tx.send(envelope);
            }
            // 有归属但不属于本次：上一格迟到的输出，丢弃
            (Some(_), Some(_)) => {}
            // 还没认领：先压着，等 `claim` 按 msg_id 补发
            (Some(_), None) => pending.buffer.push(envelope),
        }
    }
}

// ===== 后端 ==================================================================================

/// 内核后端：`slots` 是"这台机器上活着的内核"，`owner` 是取消反查表（handle 键 → 内核）
pub struct KernelBackend {
    /// 探测快照（与执行源菜单共用同一份：`WorkbenchKernels` 探一次，两边都读它）
    specs: Arc<Mutex<Vec<KernelSpec>>>,
    slots: Mutex<HashMap<String, Arc<Slot>>>,
    owner: Mutex<HashMap<String, String>>,
}

struct Slot {
    /// 内核客户端：只有 `execute` / `input` / `interrupt` 三处短锁（都是同步调用，不跨 await）
    client: Mutex<KernelClient>,
    /// 同一内核一次只跑一格（内核自己就是单命令队列，这里只是把"排队"提前到宿主）
    gate: tokio::sync::Mutex<()>,
    router: Arc<Router>,
    spec: KernelSpec,
}

impl KernelBackend {
    pub fn new(specs: Arc<Mutex<Vec<KernelSpec>>>) -> Self {
        Self {
            specs,
            slots: Mutex::new(HashMap::new()),
            owner: Mutex::new(HashMap::new()),
        }
    }

    fn spec_of(&self, id: &str) -> Option<KernelSpec> {
        lock(&self.specs).iter().find(|spec| spec.id == id).cloned()
    }

    /// 取（必要时启动）一个内核槽
    ///
    /// 启动是同步的（起进程 + 等 connection file，几十到几百毫秒），整段持有 `slots` 锁：
    /// 没有 await，不会把 runtime 的线程挂死；两个文档同时要同一个内核时后到的等它启动完直接复用。
    fn slot_for(&self, id: &str) -> Result<Arc<Slot>, ContractError> {
        let mut slots = lock(&self.slots);
        if let Some(slot) = slots.get(id) {
            return Ok(Arc::clone(slot));
        }
        let spec = self.spec_of(id).ok_or_else(|| {
            ContractError::new(format!("内核「{id}」不在注册表里（重启后可能已被卸载）"))
        })?;
        let mut client = KernelClient::start(&spec)?;
        // 一个内核一辈子只取一次事件流（约束 1）：起一条常驻任务把所有事件交给路由
        let mut events = client.take_events();
        let router = Arc::new(Router::new());
        let drain = Arc::clone(&router);
        // detach：drain 任务与内核同寿命，宿主不持有 JoinHandle；丢弃句柄不会取消任务
        // （写成 `let _ = tokio::spawn(..)` 会被 clippy 当成「误丢 future」，`drop` 才是明确表态）
        drop(tokio::spawn(async move {
            while let Some(envelope) = events.recv().await {
                drain.route(envelope);
            }
        }));
        let slot = Arc::new(Slot {
            client: Mutex::new(client),
            gate: tokio::sync::Mutex::new(()),
            router,
            spec,
        });
        slots.insert(id.to_string(), Arc::clone(&slot));
        Ok(slot)
    }

    /// 摘掉一个槽（会话已死 / 重启时）：下次请求重新启动，不把半死会话留在表里
    fn forget(&self, id: &str) {
        lock(&self.slots).remove(id);
    }

    async fn run_inner(
        &self,
        request: ExecRequest,
        sink: ChunkSink,
    ) -> Result<Envelope, ContractError> {
        let id = match request.target() {
            ExecTarget::Kernel(kernel) => kernel.as_str().to_string(),
            other => {
                return Err(ContractError::new(format!(
                    "内核后端收到了不是内核的目标：{other:?}"
                )));
            }
        };
        let slot = self.slot_for(&id)?;
        lock(&self.owner).insert(request.handle().to_string(), id.clone());

        let _gate = slot.gate.lock().await;
        if let Some(reason) = slot.router.dead() {
            self.forget(&id);
            return Err(ContractError::new(format!("内核会话不可用：{reason}")));
        }

        let started = Instant::now();
        let mut rx = slot.router.begin();
        let msg_id = lock(&slot.client).execute(request.code().to_string());
        slot.router.claim(&msg_id);

        let mut chunks: Vec<StreamChunk> = Vec::new();
        let mut rich: Vec<RichOutput> = Vec::new();
        let mut error: Option<String> = None;
        let mut notice: Option<String> = None;
        let mut turn: Option<protocol::TurnEnd> = None;

        while let Some(envelope) = rx.recv().await {
            match envelope.event {
                KernelEvent::Stream { name, text } => {
                    if let Some(chunk) = protocol::stream_chunk(&name, &text) {
                        // 边到边交：流式输出不必等这一格跑完
                        sink(chunk.clone());
                        chunks.push(chunk);
                    }
                }
                KernelEvent::Display(media) => rich.extend(protocol::rich_outputs(&media)),
                KernelEvent::Error {
                    ename,
                    evalue,
                    traceback,
                } => {
                    let text = protocol::error_text(&ename, &evalue, &traceback);
                    error = Some(match error.take() {
                        Some(prev) => format!("{prev}\n{text}"),
                        None => text,
                    });
                }
                KernelEvent::ExecuteReply { status, .. } => {
                    turn = protocol::TurnEnd::from_reply_status(&status);
                    if turn.is_some() {
                        break;
                    }
                }
                KernelEvent::InputRequest { prompt, .. } => {
                    // 本版不弹输入框：不回送内核会永久阻塞，回送空串让后续格还能跑。
                    // 代价必须写在输出第一行，否则用户看到的是"点了没反应"。
                    lock(&slot.client).input(String::new());
                    notice.get_or_insert_with(|| {
                        format!("该单元要求输入（{prompt}），本版自动回送空串")
                    });
                }
                KernelEvent::Status(_) => {}
                KernelEvent::Failed(text) => {
                    slot.router.end();
                    lock(&self.owner).remove(request.handle());
                    self.forget(&id);
                    return Err(ContractError::new(format!("内核会话失败：{text}")));
                }
            }
        }

        slot.router.end();
        lock(&self.owner).remove(request.handle());

        if let Some(text) = notice {
            chunks.insert(0, StreamChunk::new(Stream::Stderr, text));
        }
        let outcome = if let Some(text) = error {
            Outcome::Error(text)
        } else if turn == Some(protocol::TurnEnd::Aborted) {
            Outcome::Cancelled
        } else if !rich.is_empty() {
            Outcome::Rich(rich)
        } else if !chunks.is_empty() {
            Outcome::Stream(chunks)
        } else if turn.is_none() {
            // 事件流断了却没有 `execute_reply`：会话中途死掉，照实报
            return Err(ContractError::new("内核事件流中断，本次执行没有收口"));
        } else {
            Outcome::Message("执行完成，没有输出".to_string())
        };

        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let meta = ExecMeta {
            sql: request.code().to_string(),
            ..ExecMeta::default()
        };
        Ok(Envelope::new(
            request.document().as_str(),
            request.handle(),
            Some(elapsed_ms),
            outcome,
        )
        .with_meta(meta))
    }
}

impl ExecBackend for KernelBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Kernel
    }

    /// 注册表里至少有一条 ready 的内核
    fn available(&self) -> bool {
        lock(&self.specs).iter().any(|spec| spec.ready)
    }

    fn run<'a>(
        &'a self,
        request: ExecRequest,
        sink: ChunkSink,
    ) -> BoxFuture<'a, Result<Envelope, ContractError>> {
        Box::pin(self.run_inner(request, sink))
    }

    /// 取消：按平台算得出"能不能真断"
    ///
    /// `Request`（control 通道）→ 发中断、返回 `true`，终态等内核下一次 `execute_reply{abort}`；
    /// `Restart`（Windows 上 signal 内核）→ **不发无效请求**，把说明注入当次执行让它如实收口，
    /// 返回 `false`（调用方据此说"这个内核停不下来，只能重启"）。
    fn cancel(&self, handle: &ExecHandle) -> bool {
        let Some(id) = lock(&self.owner).get(handle.key()).cloned() else {
            return false;
        };
        let Some(slot) = lock(&self.slots).get(&id).map(Arc::clone) else {
            return false;
        };
        match lock(&slot.client).interrupt() {
            protocol::InterruptPlan::Request => true,
            protocol::InterruptPlan::Restart => {
                let language = match slot.spec.language {
                    rds_kernel::KernelLanguage::Python => "Python",
                    rds_kernel::KernelLanguage::R => "R",
                    rds_kernel::KernelLanguage::Julia => "Julia",
                };
                let notice = protocol::interrupt_plan(
                    slot.spec.launch.interrupt_mode,
                    protocol::on_windows(),
                )
                .notice(language)
                .unwrap_or_else(|| format!("{language} 内核在这个平台上断不了，只能重启"));
                slot.router.abort(&notice);
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rds_kernel::KernelEvent;

    fn stream(msg_id: Option<&str>, text: &str) -> KernelEventEnvelope {
        KernelEventEnvelope::for_execution(
            msg_id.map(str::to_string),
            KernelEvent::Stream {
                name: "stdout".to_string(),
                text: text.to_string(),
            },
        )
    }

    fn texts(rx: &mut UnboundedReceiver<KernelEventEnvelope>) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(envelope) = rx.try_recv() {
            if let KernelEvent::Stream { text, .. } = envelope.event {
                out.push(text);
            }
        }
        out
    }

    #[test]
    fn events_that_arrive_before_the_claim_are_replayed_in_order() {
        let router = Router::new();
        let mut rx = router.begin();
        // execute() 还没返回 msg_id 就先到了两段输出
        router.route(stream(Some("m1"), "a"));
        router.route(stream(Some("m1"), "b"));
        assert!(texts(&mut rx).is_empty(), "认领之前不交出去");

        router.claim("m1");
        assert_eq!(texts(&mut rx), vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn a_late_event_from_the_previous_cell_is_dropped() {
        let router = Router::new();
        let mut rx = router.begin();
        router.route(stream(Some("m0"), "上一格"));
        router.claim("m1");
        // 认领后到达的、属于上一格的事件：不进本次
        router.route(stream(Some("m0"), "还是上一格"));
        router.route(stream(Some("m1"), "本格"));
        assert_eq!(texts(&mut rx), vec!["本格".to_string()]);
    }

    #[test]
    fn session_level_events_pass_without_a_claim() {
        let router = Router::new();
        let mut rx = router.begin();
        router.route(KernelEventEnvelope::session(KernelEvent::Status(
            KernelStatus::Busy,
        )));
        assert!(matches!(
            rx.try_recv().map(|envelope| envelope.event),
            Ok(KernelEvent::Status(KernelStatus::Busy))
        ));
    }

    #[test]
    fn a_failed_session_kills_the_slot_and_wakes_the_current_run() {
        let router = Router::new();
        let mut rx = router.begin();
        router.route(KernelEventEnvelope::session(KernelEvent::Failed(
            "通道断开".to_string(),
        )));

        // 当次执行被唤醒（收口成 Err 的凭据），槽也记下了死因
        let woken = rx.try_recv().expect("要唤醒当次执行");
        assert!(matches!(woken.event, KernelEvent::Failed(_)));
        assert_eq!(router.dead().as_deref(), Some("通道断开"));

        // 死掉之后再来什么事件都不再分发
        router.route(stream(Some("m1"), "死后"));
        assert!(texts(&mut rx).is_empty());
    }

    #[test]
    fn aborting_marks_dead_and_speaks_through_the_current_run() {
        let router = Router::new();
        let mut rx = router.begin();
        router.claim("m1");
        router.abort("这个内核停不下来，只能重启");

        let told = rx.try_recv().expect("取消说明要交到当次执行");
        match told.event {
            KernelEvent::Failed(text) => assert!(text.contains("只能重启"), "{text}"),
            other => panic!("取消说明应当以 Failed 收口：{other:?}"),
        }
        assert!(router.dead().is_some());
    }

    #[test]
    fn begin_replaces_a_stale_pending_instead_of_mixing_two_runs() {
        let router = Router::new();
        let mut first = router.begin();
        router.claim("m1");
        // 上一格没收干净就开了下一格：旧口再也收不到东西
        let mut second = router.begin();
        router.route(stream(Some("m2"), "第二格"));
        router.claim("m2");
        assert!(texts(&mut first).is_empty(), "旧执行口不该混进新一格的事件");
        assert_eq!(texts(&mut second), vec!["第二格".to_string()]);
    }
}
