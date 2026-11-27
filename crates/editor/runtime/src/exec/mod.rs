// 责任: `ExecService` 的唯一实现——持有后端表与派发状态，把"提交 / 取消 / 取事件 / 忙闲"接起来。
//
// 线程模型：`submit` 是**同步**返回计划（UI 线程可直接调），真正的跑交给宿主注入的
// `Spawner`。为什么注入而不是 `tokio::spawn`：`submit` 从 UI 线程调时没有 tokio 上下文，
// 直接 spawn 会 panic；注入后 ui 与测试用同一份实现，测试也不必造真 runtime。
//
// 状态只有一份（`Arc<Mutex<State>>`）：事件缓冲 + 在跑登记。渲染路径（`is_busy` / `drain`）
// 只读这块内存，不做 I/O、不 await。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use editor_model::contract::exec::{ExecBackend, ExecEvent, ExecHandle, ExecPlan, ExecRequest, ExecService};
use editor_model::contract::{BoxFuture, ContractError};
use editor_model::ids::DocumentId;
use editor_model::session::BackendKind;

use self::cancel::CancelToken;
use self::dispatch::{lock, Prepared};

pub mod cancel;
pub mod dispatch;

/// 发起一个 future 的方式（app 传 tokio 句柄，测试传可驱动的 runtime）
pub type Spawner = dyn Fn(BoxFuture<'static, ()>) + Send + Sync;

/// 一条在跑的执行：按 (文档, handle) 认领，同一格不并发两条
pub(crate) type RunKey = (DocumentId, String);

pub(crate) struct Running {
    pub token: CancelToken,
    pub backend: BackendKind,
}

#[derive(Default)]
pub(crate) struct State {
    events: Vec<ExecEvent>,
    running: HashMap<RunKey, Running>,
}

impl State {
    pub(crate) fn push(&mut self, event: ExecEvent) {
        self.events.push(event);
    }

    pub(crate) fn release(&mut self, key: &RunKey) {
        self.running.remove(key);
    }
}

/// 编排门面
pub struct ExecRuntime {
    backends: HashMap<BackendKind, Arc<dyn ExecBackend>>,
    spawner: Arc<Spawner>,
    state: Arc<Mutex<State>>,
}

impl ExecRuntime {
    /// 只装一个 spawner；后端在装配期用 `with_backend` 逐个加（缺谁就报谁的错）
    pub fn new(spawner: Arc<Spawner>) -> Self {
        Self {
            backends: HashMap::new(),
            spawner,
            state: Arc::new(Mutex::new(State::default())),
        }
    }

    /// 加一个后端；同种类后加覆盖先加（替换实现而不改调用方）
    pub fn with_backend(mut self, backend: Arc<dyn ExecBackend>) -> Self {
        self.backends.insert(backend.kind(), backend);
        self
    }

    /// 已注册的后端种类（装配自检：缺哪一种就在启动日志里说清楚）
    pub fn registered(&self) -> Vec<BackendKind> {
        let mut kinds: Vec<BackendKind> = self.backends.keys().copied().collect();
        kinds.sort_by_key(|kind| *kind as u8);
        kinds
    }

    /// 正在跑几条（`is_busy` 与诊断都读它）
    pub fn running_count(&self) -> usize {
        lock(&self.state).running.len()
    }
}

impl ExecService for ExecRuntime {
    fn submit(&self, request: ExecRequest) -> Result<ExecPlan, ContractError> {
        let Prepared { plan, future } = dispatch::prepare(request, &self.backends, &self.state)?;
        // 先解锁再发起：spawner 若同步 poll（测试用假实现）不会与登记锁互相等
        (self.spawner)(future);
        Ok(plan)
    }

    fn cancel(&self, handle: &ExecHandle) -> bool {
        dispatch::cancel(handle, &self.backends, &self.state)
    }

    fn drain(&self) -> Vec<ExecEvent> {
        std::mem::take(&mut lock(&self.state).events)
    }

    fn is_busy(&self) -> bool {
        self.running_count() > 0
    }
}
