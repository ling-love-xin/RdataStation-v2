// 责任: 一次提交的派发——校验、选后端、登记、产出"要跑的 future"；队列与并发上限不在本文件（M3-2）。
//
// 为什么把"校验"与"跑"分成两步：校验失败要同步返回给调用方（空代码 / 没执行器 / 不可用都
// 不该排队再失败），而跑是异步的；只有校验全过才占一个 `running` 名额。
//
// 事件口径：`Started` 一定先于 `Finished`，且**必然是最后一条**——后端返回 `Err` 也翻成
// `Outcome::Error` 的信封，界面永远有一个终态可等（不会出现"按钮一直转"）。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use editor_model::contract::exec::{ExecEvent, ExecHandle, ExecPlan, ExecRequest, ExecBackend};
use editor_model::contract::{BoxFuture, ContractError};
use editor_model::result::{Envelope, Outcome};
use editor_model::session::BackendKind;

use crate::exec::{RunKey, Running, State};

/// 后端种类的中文名（错误文案里说人话，不打印枚举）
pub fn backend_label(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::None => "无执行器",
        BackendKind::Connection => "SQL 连接",
        BackendKind::Kernel => "内核",
        BackendKind::Process => "进程",
    }
}

/// 校验通过后待跑的一次执行
pub struct Prepared {
    pub plan: ExecPlan,
    /// 由宿主 spawner 发起；跑完会自行落事件并释放名额
    pub future: BoxFuture<'static, ()>,
}

/// 校验 + 登记；失败时状态不变（不留半条登记）
pub(crate) fn prepare(
    request: ExecRequest,
    backends: &HashMap<BackendKind, Arc<dyn ExecBackend>>,
    state: &Arc<Mutex<State>>,
) -> Result<Prepared, ContractError> {
    if request.is_empty() {
        return Err(ContractError::new("没有可执行内容：代码是空的"));
    }

    let kind = request.backend();
    if kind == BackendKind::None {
        return Err(ContractError::new(
            "这条会话没有绑定执行器：先选一个连接 / 内核 / 解释器",
        ));
    }
    let backend = backends.get(&kind).cloned().ok_or_else(|| {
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

    let key: RunKey = (request.document().clone(), request.handle().to_string());
    let token = crate::exec::cancel::CancelToken::new();
    let plan = {
        let mut guard = lock(state);
        if guard.running.contains_key(&key) {
            return Err(ContractError::new(format!(
                "同一条 {} 已经在执行：等它结束，或先取消它",
                request.handle()
            )));
        }
        guard.running.insert(
            key.clone(),
            Running {
                token: token.clone(),
                backend: kind,
            },
        );
        // M3-1 直接派发；排队数由 M3-2 的队列给出
        ExecPlan::new(kind, 0)
    };

    let state = Arc::clone(state);
    let document = request.document().clone();
    let claim = request.handle().to_string();
    let future: BoxFuture<'static, ()> = Box::pin(async move {
        lock(&state).push(ExecEvent::Started {
            document: document.clone(),
            handle: claim.clone(),
        });

        let started = std::time::Instant::now();
        let outcome = match backend.run(request).await {
            Ok(envelope) => envelope,
            Err(error) => Envelope::new(
                document.as_str(),
                claim.as_str(),
                Some(started.elapsed().as_millis() as u64),
                Outcome::Error(error.message().to_string()),
            ),
        };

        let mut guard = lock(&state);
        guard.push(ExecEvent::Finished { envelope: outcome });
        guard.release(&key);
    });

    Ok(Prepared { plan, future })
}

/// 取消一条：没在跑 → 不受理；在跑但后端拒绝 → 不受理（照实说"停不下来"）
pub(crate) fn cancel(
    handle: &ExecHandle,
    backends: &HashMap<BackendKind, Arc<dyn ExecBackend>>,
    state: &Arc<Mutex<State>>,
) -> bool {
    let key: RunKey = (handle.document().clone(), handle.key().to_string());
    let running = {
        let guard = lock(state);
        guard
            .running
            .get(&key)
            .map(|entry| (entry.backend, entry.token.clone()))
    };
    let Some((kind, token)) = running else {
        return false;
    };
    let accepted = backends
        .get(&kind)
        .map(|backend| backend.cancel(handle))
        .unwrap_or(false);
    if accepted {
        token.request();
    }
    accepted
}

/// 互斥锁的唯一取法：被毒化（某线程 panic）时取回内部数据继续，不把 UI 一起拖崩
pub(crate) fn lock(state: &Arc<Mutex<State>>) -> std::sync::MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
