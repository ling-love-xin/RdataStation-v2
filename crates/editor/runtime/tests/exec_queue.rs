// 责任: M3-2 的排队判据——同文档保序、跨文档并行到上限、超限排队、队列可见（ahead 数）、
//       排队中取消不启动也不留名额外泄。全部假后端 + 手动 spawner，无睡眠、无真 runtime。

use std::sync::{Arc, Mutex};

use editor_model::contract::BoxFuture;
use editor_model::contract::exec::{ExecEvent, ExecHandle, ExecRequest, ExecService};
use editor_model::ids::{ConnRef, DocumentId};
use editor_model::lang::registry;
use editor_model::result::{Outcome, ResultKind};
use editor_model::session::{BackendKind, ExecTarget};

use rds_editor_runtime::exec::{DEFAULT_MAX_PARALLEL, ExecRuntime, Spawner};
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

    fn len(&self) -> usize {
        self.queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }
}

fn request(document: &str, handle: &str) -> ExecRequest {
    ExecRequest::new(
        DocumentId::new(document),
        handle,
        ExecTarget::Connection(ConnRef::new("pg")),
        registry::SQL,
        "select 1",
    )
}

fn runtime(spawner: &ManualSpawner) -> ExecRuntime {
    let backend = Arc::new(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Message("ok".to_string()),
    ));
    ExecRuntime::new(spawner.spawner()).with_backend(backend)
}

fn started_handles(events: &[ExecEvent]) -> Vec<String> {
    events
        .iter()
        .filter(|event| matches!(event, ExecEvent::Started { .. }))
        .map(|event| event.handle().to_string())
        .collect()
}

fn finished_kinds(events: &[ExecEvent]) -> Vec<ResultKind> {
    events
        .iter()
        .filter_map(|event| match event {
            ExecEvent::Finished { envelope } => Some(envelope.kind()),
            _ => None,
        })
        .collect()
}

#[test]
fn 同文档按提交顺序执行_前一条结束前下一条不启动() {
    let spawner = ManualSpawner::default();
    let runtime = runtime(&spawner);

    for handle in ["c1", "c2", "c3"] {
        runtime.submit(request("doc-a", handle)).expect("应受理");
    }
    assert_eq!(spawner.len(), 1, "同文档一次只该拉起一条");
    assert_eq!(runtime.running_count(), 1);
    assert_eq!(runtime.queued_count(), 2);

    let mut order = Vec::new();
    while spawner.len() > 0 {
        let futures = spawner.take();
        assert_eq!(futures.len(), 1, "每还一个名额只补一条");
        for future in futures {
            poll_to_end(future);
            let events = runtime.drain();
            order.extend(started_handles(&events));
        }
    }

    assert_eq!(order, vec!["c1", "c2", "c3"], "执行顺序必须与提交顺序一致");
    assert!(!runtime.is_busy());
}

#[test]
fn 超全局上限的文档排队_名额回来后立刻接上() {
    let spawner = ManualSpawner::default();
    let runtime = runtime(&spawner).with_parallelism(1);

    runtime.submit(request("doc-a", "a1")).expect("应受理");
    let plan = runtime.submit(request("doc-b", "b1")).expect("应受理");
    assert_eq!(plan.queued_ahead(), 1, "上限 1 时第二条要排一条");
    assert_eq!(spawner.len(), 1);
    assert_eq!(runtime.queued_count(), 1);

    let futures = spawner.take();
    for future in futures {
        poll_to_end(future);
    }
    assert_eq!(spawner.len(), 1, "a1 结束应立刻拉起 b1");
    assert_eq!(runtime.running_count(), 1);
    assert_eq!(runtime.queued_count(), 0);

    let futures = spawner.take();
    for future in futures {
        poll_to_end(future);
    }
    assert!(!runtime.is_busy());
}

#[test]
fn 计划里的排队数按同文档真实挡路条数给出() {
    let spawner = ManualSpawner::default();
    let runtime = runtime(&spawner);

    assert_eq!(
        runtime
            .submit(request("doc-a", "c1"))
            .unwrap()
            .queued_ahead(),
        0
    );
    assert_eq!(
        runtime
            .submit(request("doc-a", "c2"))
            .unwrap()
            .queued_ahead(),
        1
    );
    assert_eq!(
        runtime
            .submit(request("doc-a", "c3"))
            .unwrap()
            .queued_ahead(),
        2
    );
    assert_eq!(
        runtime
            .submit(request("doc-b", "b1"))
            .unwrap()
            .queued_ahead(),
        0
    );
}

#[test]
fn 取消排队中的一条_它不会启动且补一条已取消终态() {
    let spawner = ManualSpawner::default();
    let runtime = runtime(&spawner);

    runtime.submit(request("doc-a", "c1")).expect("应受理");
    runtime.submit(request("doc-a", "c2")).expect("应受理");
    runtime.submit(request("doc-a", "c3")).expect("应受理");

    let handle = ExecHandle::new(DocumentId::new("doc-a"), "c2".to_string());
    assert!(runtime.cancel(&handle), "排队中的应能撤回");
    let events = runtime.drain();
    assert_eq!(finished_kinds(&events), vec![ResultKind::Cancelled]);
    assert!(started_handles(&events).is_empty(), "撤回的不该有 Started");
    assert_eq!(
        events
            .iter()
            .filter_map(|event| match event {
                ExecEvent::Finished { envelope } => Some(envelope.status_line()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["已取消"],
    );

    assert_eq!(runtime.queued_count(), 1, "撤掉一条后只剩 c3");

    let futures = spawner.take();
    for future in futures {
        poll_to_end(future);
    }
    let started = started_handles(&runtime.drain());
    assert_eq!(
        started,
        vec!["c1"],
        "c1 跑完后接的应是 c3，而不是被撤掉的 c2"
    );

    let futures = spawner.take();
    for future in futures {
        poll_to_end(future);
    }
    assert_eq!(started_handles(&runtime.drain()), vec!["c3"]);
    assert!(!runtime.is_busy());
}

#[test]
fn 同一条在排队时重复提交被拒() {
    let spawner = ManualSpawner::default();
    let runtime = runtime(&spawner);

    runtime.submit(request("doc-a", "c1")).expect("应受理");
    runtime.submit(request("doc-a", "c2")).expect("应受理");
    let error = runtime
        .submit(request("doc-a", "c2"))
        .expect_err("同一条已在排队应拒绝");
    assert!(error.message().contains("已经"), "{}", error.message());
}

#[test]
fn 默认上限允许多文档并行_超出才排队() {
    let spawner = ManualSpawner::default();
    let runtime = runtime(&spawner);
    assert_eq!(DEFAULT_MAX_PARALLEL, 4);

    for index in 0..DEFAULT_MAX_PARALLEL {
        runtime
            .submit(request(&format!("doc-{index}"), "c1"))
            .expect("应受理");
    }
    assert_eq!(spawner.len(), DEFAULT_MAX_PARALLEL);
    assert_eq!(runtime.queued_count(), 0);

    let plan = runtime.submit(request("doc-5", "c1")).expect("应受理");
    assert_eq!(plan.queued_ahead(), 1, "名额已满，应报排一条");
    assert_eq!(spawner.len(), DEFAULT_MAX_PARALLEL);
    assert_eq!(runtime.queued_count(), 1);

    for future in spawner.take() {
        poll_to_end(future);
    }
    assert_eq!(spawner.len(), 1, "有名额回来就该拉起排队的第五条");
    assert!(!runtime.is_busy() || runtime.queued_count() == 0);
}

#[test]
fn 在跑的取消仍以后端受理为准_终态是已取消() {
    let spawner = ManualSpawner::default();
    let backend = Arc::new(
        FakeBackend::new(BackendKind::Connection, Outcome::Message(String::new()))
            .waiting_for_cancel(true),
    );
    let runtime = ExecRuntime::new(spawner.spawner()).with_backend(backend);

    runtime.submit(request("doc-a", "c1")).expect("应受理");
    let futures = spawner.take();
    assert_eq!(futures.len(), 1);

    let waker = noop_waker();
    let mut context = std::task::Context::from_waker(&waker);
    let mut future = futures.into_iter().next().unwrap();
    assert!(
        future.as_mut().poll(&mut context).is_pending(),
        "等取消的后端不会一次跑完"
    );

    let handle = ExecHandle::new(DocumentId::new("doc-a"), "c1".to_string());
    assert!(runtime.cancel(&handle), "后端受理了就该返回 true");
    assert!(poll_to_end_cancelable(future, &mut context), "取消后应收敛");

    let events = runtime.drain();
    assert_eq!(finished_kinds(&events), vec![ResultKind::Cancelled]);
    assert!(!runtime.is_busy());
}

fn poll_to_end_cancelable(
    mut future: BoxFuture<'static, ()>,
    context: &mut std::task::Context<'_>,
) -> bool {
    for _ in 0..200_000 {
        if future.as_mut().poll(context).is_ready() {
            return true;
        }
    }
    false
}
