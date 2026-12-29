// 责任: M3-4 的中断 / 超时 / 批量策略判据——取消三态可读、后端拒绝不伪造、超时先记账再请求、
//       批量一条失败不影响后续（且用户取消一定停）。手动闹钟 + 假后端，无睡眠、无真 runtime。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use editor_model::contract::BoxFuture;
use editor_model::contract::exec::{ExecHandle, ExecRequest, ExecService};
use editor_model::ids::{ConnRef, DocumentId};
use editor_model::lang::registry;
use editor_model::result::{Outcome, ResultKind};
use editor_model::session::{BackendKind, ExecTarget};

use rds_editor_runtime::exec::cancel::{Alarm, CancelState, StopCause, Timeout};
use rds_editor_runtime::exec::policy::{BatchAction, BatchPolicy};
use rds_editor_runtime::exec::{ExecRuntime, Spawner};
use rds_editor_runtime::testing::FakeBackend;

fn noop_waker() -> std::task::Waker {
    fn clone(_: *const ()) -> std::task::RawWaker {
        std::task::RawWaker::new(std::ptr::null(), &VTABLE)
    }
    fn wake(_: *const ()) {}
    fn wake_by_ref(_: *const ()) {}
    fn drop_ref(_: *const ()) {}
    static VTABLE: std::task::RawWakerVTable =
        std::task::RawWakerVTable::new(clone, wake, wake_by_ref, drop_ref);
    // SAFETY: vtable 的函数都不解引用指针，`null` 数据指针是允许的
    unsafe { std::task::Waker::from_raw(std::task::RawWaker::new(std::ptr::null(), &VTABLE)) }
}

fn poll_until_pending_or_done(future: &mut BoxFuture<'static, ()>) -> bool {
    let waker = noop_waker();
    let mut context = std::task::Context::from_waker(&waker);
    future.as_mut().poll(&mut context).is_ready()
}

fn poll_to_end(mut future: BoxFuture<'static, ()>) {
    let waker = noop_waker();
    let mut context = std::task::Context::from_waker(&waker);
    for _ in 0..200_000 {
        if future.as_mut().poll(&mut context).is_ready() {
            return;
        }
    }
    panic!("future 没有收敛：假后端的等待上限失效");
}

#[derive(Clone, Default)]
struct ManualSpawner {
    queue: Arc<Mutex<Vec<BoxFuture<'static, ()>>>>,
}

impl ManualSpawner {
    fn spawner(&self) -> Arc<Spawner> {
        let queue = Arc::clone(&self.queue);
        Arc::new(move |future: BoxFuture<'static, ()>| {
            queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(future);
        })
    }

    fn take(&self) -> Vec<BoxFuture<'static, ()>> {
        let mut guard = self
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *guard)
    }
}

/// 手动闹钟：不在提交时点火，由用例决定什么时候"到点"
#[derive(Clone, Default)]
struct ManualAlarm {
    pending: Arc<Mutex<Vec<Box<dyn FnOnce() + Send + Sync>>>>,
}

impl ManualAlarm {
    fn alarm(&self) -> Arc<Alarm> {
        let pending = Arc::clone(&self.pending);
        Arc::new(
            move |_after: Duration, fire: Box<dyn FnOnce() + Send + Sync>| {
                pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(fire);
            },
        )
    }

    fn fire(&self) -> usize {
        let fires = {
            let mut guard = self
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::take(&mut *guard)
        };
        let count = fires.len();
        for fire in fires {
            fire();
        }
        count
    }
}

fn request(handle: &str) -> ExecRequest {
    ExecRequest::new(
        DocumentId::new("doc-1"),
        handle,
        ExecTarget::Connection(ConnRef::new("pg")),
        registry::SQL,
        "select 1",
    )
}

fn handle(claim: &str) -> ExecHandle {
    ExecHandle::new(DocumentId::new("doc-1"), claim)
}

fn cancelling_runtime(spawner: &ManualSpawner, accepted: bool) -> ExecRuntime {
    let backend = Arc::new(
        FakeBackend::new(BackendKind::Connection, Outcome::Message(String::new()))
            .waiting_for_cancel(accepted),
    );
    ExecRuntime::new(spawner.spawner()).with_backend(backend)
}

#[test]
fn 取消三态_未请求到已请求到已收尾() {
    let spawner = ManualSpawner::default();
    let runtime = cancelling_runtime(&spawner, true);

    runtime.submit(request("c1")).expect("应受理");
    assert_eq!(runtime.cancel_state(&handle("c1")), CancelState::Idle);

    let mut future = spawner.take().into_iter().next().expect("有一条 future");
    poll_until_pending_or_done(&mut future);

    assert!(runtime.cancel(&handle("c1")), "后端受理了");
    assert_eq!(
        runtime.cancel_state(&handle("c1")),
        CancelState::Requested(StopCause::User)
    );
    assert_eq!(runtime.cancel_state(&handle("c1")).label(), "正在中断…");

    for _ in 0..200_000 {
        let waker = noop_waker();
        let mut context = std::task::Context::from_waker(&waker);
        if future.as_mut().poll(&mut context).is_ready() {
            break;
        }
    }
    assert_eq!(
        runtime.cancel_state(&handle("c1")),
        CancelState::Settled(StopCause::User)
    );
    assert_eq!(
        runtime.cancel_state(&handle("c1")).label(),
        StopCause::User.label()
    );
}

#[test]
fn 后端拒绝取消时不留已请求假象() {
    let spawner = ManualSpawner::default();
    let runtime = cancelling_runtime(&spawner, false);

    runtime.submit(request("c1")).expect("应受理");
    assert!(!runtime.cancel(&handle("c1")), "后端不受理");
    assert_eq!(
        runtime.cancel_state(&handle("c1")),
        CancelState::Idle,
        "不受理就什么都没发生，不能显示'正在中断'"
    );

    for future in spawner.take() {
        poll_to_end(future);
    }
    assert_eq!(
        runtime.cancel_state(&handle("c1")),
        CancelState::Idle,
        "后端照跑完，也不该留下中断记录"
    );
}

#[test]
fn 排队中取消_直接记成已收尾且不留名额() {
    let spawner = ManualSpawner::default();
    let runtime = cancelling_runtime(&spawner, true);

    runtime.submit(request("c1")).expect("应受理");
    runtime.submit(request("c2")).expect("应受理");
    assert!(runtime.cancel(&handle("c2")));
    assert_eq!(
        runtime.cancel_state(&handle("c2")),
        CancelState::Settled(StopCause::User)
    );
    assert_eq!(runtime.queued_count(), 0);

    for future in spawner.take() {
        poll_to_end(future);
    }
    assert!(!runtime.is_busy());
}

#[test]
fn 超时到点先记已请求再等后端停下() {
    let spawner = ManualSpawner::default();
    let alarm = ManualAlarm::default();
    let backend = Arc::new(
        FakeBackend::new(BackendKind::Connection, Outcome::Message(String::new()))
            .waiting_for_cancel(true),
    );
    let runtime = ExecRuntime::new(spawner.spawner())
        .with_backend(backend)
        .with_timeout(Timeout {
            after: Duration::from_millis(30_000),
            alarm: alarm.alarm(),
        });

    runtime.submit(request("c1")).expect("应受理");
    let mut future = spawner.take().into_iter().next().expect("有一条 future");
    poll_until_pending_or_done(&mut future);
    assert_eq!(
        runtime.cancel_state(&handle("c1")),
        CancelState::Idle,
        "还没到点"
    );

    assert_eq!(alarm.fire(), 1, "提交时应挂上一个闹钟");
    assert_eq!(
        runtime.cancel_state(&handle("c1")),
        CancelState::Requested(StopCause::Timeout)
    );
    assert_eq!(
        runtime.cancel_state(&handle("c1")).label(),
        "超时，正在终止…"
    );

    for _ in 0..200_000 {
        let waker = noop_waker();
        let mut context = std::task::Context::from_waker(&waker);
        if future.as_mut().poll(&mut context).is_ready() {
            break;
        }
    }
    assert_eq!(
        runtime.cancel_state(&handle("c1")),
        CancelState::Settled(StopCause::Timeout),
        "后端真的停下了才记已收尾"
    );
}

#[test]
fn 超时但后端停不下来时不假称已终止() {
    let spawner = ManualSpawner::default();
    let alarm = ManualAlarm::default();
    let backend = Arc::new(
        FakeBackend::new(
            BackendKind::Connection,
            Outcome::Message("跑完了".to_string()),
        )
        .waiting_for_cancel(false),
    );
    let runtime = ExecRuntime::new(spawner.spawner())
        .with_backend(backend)
        .with_timeout(Timeout {
            after: Duration::from_millis(30_000),
            alarm: alarm.alarm(),
        });

    runtime.submit(request("c1")).expect("应受理");
    let mut future = spawner.take().into_iter().next().expect("有一条 future");
    poll_until_pending_or_done(&mut future);
    assert_eq!(alarm.fire(), 1);
    assert_eq!(
        runtime.cancel_state(&handle("c1")),
        CancelState::Requested(StopCause::Timeout)
    );

    for _ in 0..300_000 {
        let waker = noop_waker();
        let mut context = std::task::Context::from_waker(&waker);
        if future.as_mut().poll(&mut context).is_ready() {
            break;
        }
    }
    assert_eq!(
        runtime.cancel_state(&handle("c1")),
        CancelState::Idle,
        "后端照跑完就不能显示'超时已终止'"
    );
}

#[test]
fn 批量失败不中断_遇错即停才会停() {
    assert_eq!(
        BatchPolicy::default().after(ResultKind::Error),
        BatchAction::RunNext
    );
    assert!(BatchPolicy::ContinueOnError.keeps_going(ResultKind::Error));
    assert_eq!(
        BatchPolicy::StopOnError.after(ResultKind::Error),
        BatchAction::Stop
    );
    assert_eq!(
        BatchPolicy::from_stop_on_failure(false),
        BatchPolicy::ContinueOnError
    );
    assert_eq!(
        BatchPolicy::from_stop_on_failure(true),
        BatchPolicy::StopOnError
    );

    for policy in [BatchPolicy::ContinueOnError, BatchPolicy::StopOnError] {
        assert_eq!(
            policy.after(ResultKind::Cancelled),
            BatchAction::Stop,
            "用户取消必须停，与遇错策略无关"
        );
        assert_eq!(policy.after(ResultKind::Table), BatchAction::RunNext);
        assert_eq!(policy.after(ResultKind::Message), BatchAction::RunNext);
        assert_eq!(policy.after(ResultKind::Stream), BatchAction::RunNext);
    }
}
