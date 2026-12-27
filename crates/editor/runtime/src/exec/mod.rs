// 责任: 编排层门面——装配后端、提交、取消、收事件；排队规则在 `queue.rs`，单次派发在 `dispatch.rs`。
//
// 为什么跑的动作要由宿主注入（`Spawner`）而不是直接 `tokio::spawn`：`submit` 从 UI 线程调用时
// 没有 tokio 上下文，spawn 会 panic；注入后 ui 与测试共用一份实现，测试也不必造真 runtime。
//
// 并发口径（M3-2）：同一文档一次只跑一条（保序：内核有状态、同一连接会被抢），跨文档并行到
// `max_parallel`，超出的排队。释放名额后由跑完的那条 future 继续拉起下一条，队列不会停摆。
//
// 状态只有一份（`Arc<Mutex<State>>`）：事件缓冲 + 在跑登记 + 排队。渲染路径（`is_busy` /
// `drain`）只读这块内存，不做 I/O、不 await。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex, RwLock};

use editor_model::contract::exec::{
    ExecBackend, ExecEvent, ExecHandle, ExecPlan, ExecRequest, ExecService,
};
use editor_model::contract::{BoxFuture, ContractError};
use editor_model::ids::DocumentId;
use editor_model::session::BackendKind;

use self::cancel::{CancelToken, Timeout};

pub mod cancel;
pub mod dispatch;
pub mod event;
pub mod policy;
pub mod queue;

/// 默认全局并发上限：一台机器同时跑起来的内核 / 连接不会太多；4 条够"两个窗口 + 一条查询 +
/// 一条笔记本"同时动，又不会把 CPU 抢空。
pub const DEFAULT_MAX_PARALLEL: usize = 4;

/// 发起一个 future 的方式（app 传 tokio 句柄，测试传可驱动的队列）
pub type Spawner = dyn Fn(BoxFuture<'static, ()>) + Send + Sync;

/// (文档, 格) —— 同一条不允许并发，也不允许重复排队
pub(crate) type RunKey = (DocumentId, String);

pub(crate) struct Running {
    pub token: CancelToken,
    pub backend: BackendKind,
}

pub(crate) struct State {
    events: Vec<ExecEvent>,
    running: HashMap<RunKey, Running>,
    queues: BTreeMap<DocumentId, VecDeque<queue::Pending>>,
    /// 取消记账：只留三态，收尾后仍保留原因（结果面板要写"为什么停了"）
    cancels: HashMap<RunKey, cancel::CancelState>,
    max_parallel: usize,
}

impl State {
    fn new(max_parallel: usize) -> Self {
        Self {
            events: Vec::new(),
            running: HashMap::new(),
            queues: BTreeMap::new(),
            cancels: HashMap::new(),
            max_parallel: max_parallel.max(1),
        }
    }

    pub(crate) fn push(&mut self, event: ExecEvent) {
        self.events.push(event);
    }

    /// 还掉一条名额（跑完 / 失败 / 取消后的统一出口）
    pub(crate) fn release(&mut self, key: &RunKey) {
        self.running.remove(key);
    }

    pub(crate) fn queued_total(&self) -> usize {
        self.queues.values().map(VecDeque::len).sum()
    }

    /// 开跑前清掉上一条的口径（同一格重复执行不该继承旧的"已中断"）
    pub(crate) fn clear_cancel(&mut self, key: &RunKey) {
        self.cancels.remove(key);
    }

    /// 已发出中断请求（后端还没停）
    pub(crate) fn mark_requested(&mut self, key: &RunKey, cause: cancel::StopCause) {
        if !matches!(self.cancels.get(key), Some(cancel::CancelState::Settled(_))) {
            self.cancels
                .insert(key.clone(), cancel::CancelState::Requested(cause));
        }
    }

    /// 这条执行收尾：把 Requested 翻成 Settled；没请求过的不记账
    pub(crate) fn mark_settled(&mut self, key: &RunKey) {
        if let Some(cancel::CancelState::Requested(cause)) = self.cancels.get(key).copied() {
            self.cancels
                .insert(key.clone(), cancel::CancelState::Settled(cause));
        }
    }

    pub(crate) fn cancel_state(&self, key: &RunKey) -> cancel::CancelState {
        self.cancels.get(key).copied().unwrap_or_default()
    }
}

/// 内部共享体：future 跑完要靠它继续拉起下一条，所以整块可克隆。
/// 后端表带写锁：M5 热切连接 / 内核时换的是表里的项，不需要重建 runtime。
pub(crate) struct Inner {
    backends: RwLock<HashMap<BackendKind, Arc<dyn ExecBackend>>>,
    spawner: Arc<Spawner>,
    state: Arc<Mutex<State>>,
    /// 超时设置（M3-4）：`None` = 不设超时，跑多久算多久
    timeout: RwLock<Option<Timeout>>,
}

impl Inner {
    /// 取一份后端表快照：条目只有几种、克隆的只是 Arc，比"持锁读表再持锁改状态"的锁序风险划算
    pub(crate) fn backend_snapshot(&self) -> HashMap<BackendKind, Arc<dyn ExecBackend>> {
        self.backends
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(crate) fn timeout_setting(&self) -> Option<Timeout> {
        self.timeout
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// 编排门面
#[derive(Clone)]
pub struct ExecRuntime {
    inner: Arc<Inner>,
}

impl ExecRuntime {
    /// 只装一个 spawner；后端在装配期用 `with_backend` 逐个加（缺谁就报谁的错）
    pub fn new(spawner: Arc<Spawner>) -> Self {
        Self {
            inner: Arc::new(Inner {
                backends: RwLock::new(HashMap::new()),
                spawner,
                state: Arc::new(Mutex::new(State::new(DEFAULT_MAX_PARALLEL))),
                timeout: RwLock::new(None),
            }),
        }
    }

    /// 改全局并发上限（0 按 1 处理）
    pub fn with_parallelism(self, limit: usize) -> Self {
        lock(&self.inner.state).max_parallel = limit.max(1);
        self
    }

    /// 设一条超时：到点先记 `Requested(Timeout)` 并请求后端中断，终态仍等后端交（不伪造）
    pub fn with_timeout(self, timeout: Timeout) -> Self {
        *self
            .inner
            .timeout
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(timeout);
        self
    }

    /// 取消三态：`Idle` / `Requested(原因)` / `Settled(原因)`
    pub fn cancel_state(&self, handle: &ExecHandle) -> cancel::CancelState {
        let key: RunKey = (handle.document().clone(), handle.key().to_string());
        lock(&self.inner.state).cancel_state(&key)
    }

    /// 装 / 换一个后端；同种类后加覆盖先加（替换实现而不改调用方）。
    /// 不需要独占：表带写锁，M5 在运行期换连接 / 内核也走这条。
    pub fn with_backend(self, backend: Arc<dyn ExecBackend>) -> Self {
        self.inner
            .backends
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(backend.kind(), backend);
        self
    }

    /// 已注册的后端种类，按稳定顺序（装配自检：缺哪一种就在启动日志里说清楚）
    pub fn registered(&self) -> Vec<BackendKind> {
        let mut kinds: Vec<BackendKind> = self
            .inner
            .backends
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .keys()
            .copied()
            .collect();
        kinds.sort_by_key(|kind| *kind as u8);
        kinds
    }

    /// 正在跑几条
    pub fn running_count(&self) -> usize {
        lock(&self.inner.state).running.len()
    }

    /// 还在排队几条
    pub fn queued_count(&self) -> usize {
        lock(&self.inner.state).queued_total()
    }
}

impl ExecService for ExecRuntime {
    fn submit(&self, request: ExecRequest) -> Result<ExecPlan, ContractError> {
        let backends = self.inner.backend_snapshot();
        dispatch::validate(&request, &backends)?;

        let kind = request.backend();
        let key: RunKey = (request.document().clone(), request.handle().to_string());
        let ahead = {
            let mut guard = lock(&self.inner.state);
            if queue::occupied(&guard, &key) {
                return Err(ContractError::new(format!(
                    "同一条 {} 已经在执行或排队：等它结束，或先取消它",
                    request.handle()
                )));
            }
            let ahead = queue::ahead_of(&guard, request.document());
            queue::enqueue(&mut guard, request, CancelToken::new());
            ahead
        };

        // 先解锁再拉起：spawner 若同步 poll（测试的假实现）不会与登记锁互相等
        pump(&self.inner);
        Ok(ExecPlan::new(kind, ahead))
    }

    fn cancel(&self, handle: &ExecHandle) -> bool {
        dispatch::cancel(handle, &self.inner)
    }

    fn drain(&self) -> Vec<ExecEvent> {
        std::mem::take(&mut lock(&self.inner.state).events)
    }

    fn is_busy(&self) -> bool {
        let guard = lock(&self.inner.state);
        !guard.running.is_empty() || guard.queued_total() > 0
    }
}

/// 能拉就拉：反复取"下一条可以跑的"，造 future、交给 spawner；没有可跑的即停
pub(crate) fn pump(inner: &Arc<Inner>) {
    let backends = inner.backend_snapshot();
    loop {
        let job = {
            let mut guard = lock(&inner.state);
            queue::next_runnable(&mut guard, &backends)
        };
        let Some(job) = job else { break };
        let future = dispatch::start(job, Arc::clone(inner));
        (inner.spawner)(future);
    }
}

/// 互斥锁的唯一取法：被毒化（某线程 panic）时取回内部数据继续，不把 UI 一起拖崩
pub(crate) fn lock(state: &Arc<Mutex<State>>) -> std::sync::MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
