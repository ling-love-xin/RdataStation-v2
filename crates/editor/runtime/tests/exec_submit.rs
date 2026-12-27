// 责任: M3-1 的提交/事件/取消判据——空代码不派发、缺后端与不可用同步拒绝、Started→Finished 一定成对、
//       同格不并发两条、取消只认后端受理、跑完必释放名额。全部用假后端 + 手动 spawner，不依赖真 tokio 时钟。

use std::sync::{Arc, Mutex};

use editor_model::contract::BoxFuture;
use editor_model::contract::exec::{ExecEvent, ExecHandle, ExecRequest, ExecService};
use editor_model::ids::{ConnRef, DocumentId};
use editor_model::lang::registry;
use editor_model::result::Outcome;
use editor_model::session::{BackendKind, ExecTarget, RunSpec};

use rds_editor_runtime::exec::{ExecRuntime, Spawner};
use rds_editor_runtime::testing::FakeBackend;

fn noop_waker() -> std::task::Waker {
    // 不用 `Waker::noop()`（要 1.85+）：手写最小 vtable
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

/// 把一条 future poll 到底（yield_now 只会让一次 Pending，重复 poll 必然推进）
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

/// 手动 spawner：提交只入队，由用例决定何时 poll（这样"在跑"是可控状态）
#[derive(Clone, Default)]
struct ManualSpawner {
    queue: Arc<Mutex<Vec<BoxFuture<'static, ()>>>>,
}

impl ManualSpawner {
    fn spawner(&self) -> Arc<Spawner> {
        let queue = Arc::clone(&self.queue);
        Arc::new(move |future: BoxFuture<'static, ()>| {
            let mut guard = queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.push(future);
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

fn sql_request(handle: &str, code: &str) -> ExecRequest {
    ExecRequest::new(
        DocumentId::new("doc-1"),
        handle,
        ExecTarget::Connection(ConnRef::new("pg")),
        registry::SQL,
        code,
    )
}

fn process_request(handle: &str, code: &str) -> ExecRequest {
    ExecRequest::new(
        DocumentId::new("doc-1"),
        handle,
        ExecTarget::Process(RunSpec::new("python")),
        registry::PYTHON,
        code,
    )
}

fn handle(handle: &str) -> ExecHandle {
    ExecHandle::new(DocumentId::new("doc-1"), handle)
}

#[test]
fn submit_runs_once_and_emits_started_then_finished() {
    let spawner = ManualSpawner::default();
    let fake: Arc<FakeBackend> = Arc::new(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Message("完成".into()),
    ));
    let runtime = ExecRuntime::new(spawner.spawner()).with_backend(fake.clone());

    let plan = runtime
        .submit(sql_request("q1", "select 1"))
        .expect("合法请求应被受理");
    assert_eq!(plan.backend(), BackendKind::Connection);
    assert!(plan.is_immediate());
    assert!(runtime.is_busy(), "还没 poll 就是在跑");
    assert!(runtime.drain().is_empty(), "Started 在开始跑时才发");

    for future in spawner.take() {
        poll_to_end(future);
    }

    let events = runtime.drain();
    assert_eq!(events.len(), 2, "{events:?}");
    assert!(matches!(events[0], ExecEvent::Started { .. }));
    assert_eq!(events[1].document(), &DocumentId::new("doc-1"));
    assert_eq!(events[1].handle(), "q1");
    let envelope = events[1].envelope().expect("终态必须带信封");
    assert_eq!(envelope.kind().label(), "提示");
    assert_eq!(fake.runs(), 1);
    assert!(!runtime.is_busy());
    assert_eq!(runtime.running_count(), 0);
    assert!(runtime.drain().is_empty(), "drain 只交上次以来的新事件");
}

#[test]
fn empty_code_is_rejected_before_touching_the_backend() {
    let spawner = ManualSpawner::default();
    let fake: Arc<FakeBackend> = Arc::new(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Message("不该跑到".into()),
    ));
    let runtime = ExecRuntime::new(spawner.spawner()).with_backend(fake.clone());

    let error = runtime
        .submit(sql_request("q1", "   \n\t "))
        .expect_err("空代码不该派发");
    assert!(error.message().contains("没有可执行内容"), "{error}");
    assert_eq!(fake.runs(), 0);
    assert!(!runtime.is_busy());
    assert!(spawner.take().is_empty(), "被拒的请求不该进 spawner");
}

#[test]
fn missing_or_unavailable_backend_is_rejected_with_a_readable_reason() {
    let spawner = ManualSpawner::default();
    let runtime = ExecRuntime::new(spawner.spawner());
    let error = runtime
        .submit(process_request("h1", "print(1)"))
        .expect_err("没注册进程后端");
    assert!(error.message().contains("进程"), "{error}");
    assert!(error.message().contains("没有注册"), "{error}");

    let unavailable: Arc<FakeBackend> = Arc::new(FakeBackend::unavailable(BackendKind::Process));
    let runtime = ExecRuntime::new(spawner.spawner()).with_backend(unavailable.clone());
    let error = runtime
        .submit(process_request("h1", "print(1)"))
        .expect_err("不可用后端不该派发");
    assert!(error.message().contains("不可用"), "{error}");
    assert_eq!(unavailable.runs(), 0);
    assert!(!runtime.is_busy());
}

#[test]
fn backend_failure_still_arrives_as_a_terminal_error_event() {
    let spawner = ManualSpawner::default();
    let fake: Arc<FakeBackend> = Arc::new(FakeBackend::failing(
        BackendKind::Connection,
        "relation does not exist",
    ));
    let runtime = ExecRuntime::new(spawner.spawner()).with_backend(fake);

    runtime
        .submit(sql_request("q-err", "select * from nope"))
        .expect("校验通过就应受理");
    for future in spawner.take() {
        poll_to_end(future);
    }

    let events = runtime.drain();
    match &events[1] {
        ExecEvent::Finished { envelope } => {
            assert_eq!(envelope.kind().label(), "错误");
            assert!(envelope.is_failure());
            assert!(
                envelope.elapsed_ms().is_some(),
                "失败也要带耗时（编排侧掐表）"
            );
            match envelope.outcome() {
                Outcome::Error(message) => assert_eq!(message, "relation does not exist"),
                other => panic!("错的终态形状：{other:?}"),
            }
        }
        other => panic!("最后一条必须是 Finished：{other:?}"),
    }
    assert!(!runtime.is_busy());
}

#[test]
fn the_same_handle_cannot_run_twice_at_once() {
    let spawner = ManualSpawner::default();
    let fake: Arc<FakeBackend> = Arc::new(
        FakeBackend::new(BackendKind::Connection, Outcome::Message("ok".into())).with_yields(3),
    );
    let runtime = ExecRuntime::new(spawner.spawner()).with_backend(fake);

    runtime
        .submit(sql_request("dup", "select 1"))
        .expect("第一条");
    let error = runtime
        .submit(sql_request("dup", "select 2"))
        .expect_err("同一 handle 不能并发两条");
    assert!(error.message().contains("dup"), "{error}");
    assert_eq!(runtime.running_count(), 1);

    for future in spawner.take() {
        poll_to_end(future);
    }
    runtime
        .submit(sql_request("dup", "select 3"))
        .expect("跑完之后可以再提交");
    assert_eq!(runtime.running_count(), 1);
}

#[test]
fn cancel_reaches_the_backend_and_ends_as_cancelled() {
    let spawner = ManualSpawner::default();
    let fake: Arc<FakeBackend> = Arc::new(
        FakeBackend::new(BackendKind::Connection, Outcome::Message("跑完了".into()))
            .waiting_for_cancel(true),
    );
    let runtime = ExecRuntime::new(spawner.spawner()).with_backend(fake.clone());

    runtime
        .submit(sql_request("long", "select pg_sleep(10)"))
        .expect("提交");
    let futures = spawner.take();
    assert!(runtime.cancel(&handle("long")), "后端受理取消应返回 true");
    assert_eq!(fake.cancels(), 1);
    for future in futures {
        poll_to_end(future);
    }

    let events = runtime.drain();
    let envelope = events[1].envelope().expect("终态");
    assert_eq!(envelope.kind().label(), "已取消");
    assert!(!runtime.is_busy(), "取消后也要释放名额");
    assert!(!runtime.cancel(&handle("long")), "已经结束的不再受理取消");
}

#[test]
fn cancel_is_not_promised_when_the_backend_refuses() {
    let spawner = ManualSpawner::default();
    let fake: Arc<FakeBackend> = Arc::new(
        FakeBackend::new(BackendKind::Connection, Outcome::Message("停不下来".into()))
            .waiting_for_cancel(false),
    );
    let runtime = ExecRuntime::new(spawner.spawner()).with_backend(fake.clone());

    runtime
        .submit(sql_request("stuck", "select 1"))
        .expect("提交");
    let mut futures = spawner.take();
    assert!(
        !runtime.cancel(&handle("stuck")),
        "后端拒绝时如实返回 false"
    );
    assert_eq!(fake.cancels(), 1, "拒绝也要让后端知道用户按了取消");
    assert!(!fake.was_cancelled(), "拒绝受理就不能假装置了取消位");

    // 没被真正中断：等到假后端自己的等待上限走完，正常交付结果，不伪造 Cancelled
    poll_to_end(futures.remove(0));
    let events = runtime.drain();
    let envelope = events[1].envelope().expect("终态");
    assert_eq!(envelope.kind().label(), "提示");
    assert!(
        !runtime.cancel(&handle("unknown")),
        "没在跑的 handle 不受理"
    );
}

#[test]
fn registered_lists_what_the_host_wired_up() {
    let spawner = ManualSpawner::default();
    let process: Arc<FakeBackend> = Arc::new(FakeBackend::new(
        BackendKind::Process,
        Outcome::Message("p".into()),
    ));
    let connection: Arc<FakeBackend> = Arc::new(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Message("c".into()),
    ));
    let runtime = ExecRuntime::new(spawner.spawner())
        .with_backend(process)
        .with_backend(connection);
    let kinds = runtime.registered();
    assert_eq!(kinds.len(), 2);
    assert!(kinds.contains(&BackendKind::Connection));
    assert!(kinds.contains(&BackendKind::Process));
    assert!(
        !kinds.contains(&BackendKind::Kernel),
        "没装配的内核不该在表里"
    );
}
