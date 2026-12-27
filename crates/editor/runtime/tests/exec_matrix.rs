// 责任: L2 矩阵——把队列 / 上限 / 取消 / 超时 / 错误 / 首批渲染 / 批不中断七件事放在同一套
//       驱动件上跑一遍，确认它们串起来仍各自成立。手动 spawner + 假后端：无睡眠、无真 runtime。

use std::sync::{Arc, Mutex};

use editor_model::contract::BoxFuture;
use editor_model::contract::exec::{ExecEvent, ExecHandle, ExecRequest, ExecService};
use editor_model::ids::{ConnRef, DocumentId};
use editor_model::lang::registry;
use editor_model::result::{Outcome, ResultKind};
use editor_model::session::{BackendKind, ExecTarget};

use rds_editor_runtime::exec::cancel::{CancelState, StopCause, Timeout};
use rds_editor_runtime::exec::policy::BatchPolicy;
use rds_editor_runtime::exec::{ExecRuntime, Spawner};
use rds_editor_runtime::notebook::{NotebookRunner, RunCell};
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

#[derive(Clone, Default)]
struct Driver {
    queue: Arc<Mutex<Vec<BoxFuture<'static, ()>>>>,
}

impl Driver {
    fn spawner(&self) -> Arc<Spawner> {
        let queue = Arc::clone(&self.queue);
        Arc::new(move |future: BoxFuture<'static, ()>| {
            queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(future);
        })
    }

    fn pending(&self) -> usize {
        self.queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// 只 poll 一轮（用来制造"已 Started、还没 Finished"的中间态）
    fn poll_once(&self) {
        let mut futures = self.take();
        for future in futures.iter_mut() {
            let waker = noop_waker();
            let mut context = std::task::Context::from_waker(&waker);
            let _ = future.as_mut().poll(&mut context);
        }
        // 没收敛的放回队列（下一轮接着 poll）
        self.queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extend(futures);
    }

    /// 跑到没有待办：future 归零后队列里也不再冒出新的（pump 会接着造）
    fn settle(&self) {
        for _ in 0..10_000 {
            if self.pending() == 0 {
                return;
            }
            let mut futures = self.take();
            for future in futures.iter_mut() {
                let waker = noop_waker();
                let mut context = std::task::Context::from_waker(&waker);
                let _ = future.as_mut().poll(&mut context);
            }
        }
        panic!("矩阵驱动没收敛：假后端里存在不会结束的执行");
    }

    fn take(&self) -> Vec<BoxFuture<'static, ()>> {
        let mut guard = self
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *guard)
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

fn handle(document: &str, handle: &str) -> ExecHandle {
    ExecHandle::new(DocumentId::new(document), handle)
}

fn stream_backend() -> Arc<FakeBackend> {
    Arc::new(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Message("ok".to_string()),
    ))
}

fn finished_handles(events: &[ExecEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            ExecEvent::Finished { envelope } => Some(envelope.handle().to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn matrix_order_same_document_runs_one_by_one_in_submission_order() {
    let driver = Driver::default();
    let runtime = ExecRuntime::new(driver.spawner())
        .with_parallelism(1)
        .with_backend(stream_backend());

    runtime.submit(request("doc", "c1")).expect("受理");
    runtime.submit(request("doc", "c2")).expect("受理");
    runtime.submit(request("doc", "c3")).expect("受理");
    driver.settle();

    assert_eq!(
        finished_handles(&runtime.drain()),
        vec!["c1".to_string(), "c2".to_string(), "c3".to_string()]
    );
    assert!(!runtime.is_busy());
}

#[test]
fn matrix_limit_only_runs_up_to_the_cap_and_resumes_after() {
    let driver = Driver::default();
    let runtime = ExecRuntime::new(driver.spawner())
        .with_parallelism(2)
        .with_backend(stream_backend());

    for document in ["d1", "d2", "d3"] {
        runtime.submit(request(document, "run")).expect("受理");
    }
    // 提交即登记：两路占满名额，第三路排队（此时 future 还没被 poll）
    assert_eq!(runtime.running_count(), 2);
    assert_eq!(runtime.queued_count(), 1);

    driver.settle();
    assert_eq!(runtime.running_count(), 0);
    assert_eq!(runtime.queued_count(), 0);
    assert_eq!(finished_handles(&runtime.drain()).len(), 3);
}

#[test]
fn matrix_cancel_ends_as_cancelled_on_the_same_handle() {
    let driver = Driver::default();
    let backend = Arc::new(
        FakeBackend::new(BackendKind::Connection, Outcome::Message(String::new()))
            .waiting_for_cancel(true),
    );
    let runtime = ExecRuntime::new(driver.spawner()).with_backend(backend);

    runtime.submit(request("doc", "c1")).expect("受理");
    driver.poll_once();
    assert!(runtime.cancel(&handle("doc", "c1")), "后端受理中断");
    driver.settle();

    let events = runtime.drain();
    assert_eq!(finished_handles(&events), vec!["c1".to_string()]);
    match &events.last() {
        Some(ExecEvent::Finished { envelope }) => {
            assert_eq!(envelope.outcome(), &Outcome::Cancelled)
        }
        other => panic!("终态应是 Finished: {other:?}"),
    }
}

#[test]
fn matrix_timeout_fires_the_alarm_and_ends_cancelled_with_a_cause() {
    let driver = Driver::default();
    let backend = Arc::new(
        FakeBackend::new(BackendKind::Connection, Outcome::Message(String::new()))
            .waiting_for_cancel(true),
    );
    let fired = Arc::new(Mutex::new(Vec::new()));
    let alarm: Arc<rds_editor_runtime::exec::cancel::Alarm> = {
        let fired = Arc::clone(&fired);
        Arc::new(move |_after, fire: Box<dyn FnOnce() + Send + Sync>| {
            fired
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(fire);
        })
    };
    let runtime = ExecRuntime::new(driver.spawner())
        .with_backend(backend)
        .with_timeout(Timeout {
            after: std::time::Duration::from_secs(1),
            alarm,
        });

    runtime.submit(request("doc", "c1")).expect("受理");
    driver.poll_once();
    let fires = {
        let mut guard = fired
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *guard)
    };
    assert_eq!(fires.len(), 1, "提交时挂了一个闹钟");
    for fire in fires {
        fire();
    }
    assert_eq!(
        runtime.cancel_state(&handle("doc", "c1")),
        CancelState::Requested(StopCause::Timeout)
    );
    driver.settle();
    assert_eq!(
        runtime.cancel_state(&handle("doc", "c1")),
        CancelState::Settled(StopCause::Timeout)
    );
}

#[test]
fn matrix_backend_failure_still_produces_a_terminal_error() {
    let driver = Driver::default();
    let runtime = ExecRuntime::new(driver.spawner()).with_backend(Arc::new(FakeBackend::failing(
        BackendKind::Connection,
        "驱动挂了",
    )));

    runtime.submit(request("doc", "c1")).expect("受理");
    driver.settle();
    match runtime.drain().last() {
        Some(ExecEvent::Finished { envelope }) => {
            assert_eq!(envelope.kind(), ResultKind::Error);
            match envelope.outcome() {
                Outcome::Error(reason) => assert!(reason.contains("驱动挂了"), "{reason}"),
                other => panic!("失败信封应是 Error: {other:?}"),
            }
        }
        other => panic!("失败也必须有终态事件: {other:?}"),
    }
}

#[test]
fn matrix_first_chunk_arrives_before_finished() {
    let driver = Driver::default();
    let backend = Arc::new(
        FakeBackend::new(BackendKind::Connection, Outcome::Message(String::new())).streaming(vec![
            editor_model::result::StreamChunk::new(
                editor_model::result::Stream::Stdout,
                "第一行\n",
            ),
            editor_model::result::StreamChunk::new(
                editor_model::result::Stream::Stdout,
                "第二行\n",
            ),
        ]),
    );
    let runtime = ExecRuntime::new(driver.spawner()).with_backend(backend);

    runtime.submit(request("doc", "c1")).expect("受理");
    driver.settle();
    let events = runtime.drain();

    let first_chunk = events
        .iter()
        .position(|event| matches!(event, ExecEvent::Chunk { .. }))
        .expect("必须有块");
    let finished = events
        .iter()
        .position(|event| matches!(event, ExecEvent::Finished { .. }))
        .expect("必须有终态");
    assert!(first_chunk < finished, "首批必须早于终态: {events:?}");
    assert_eq!(finished, events.len() - 1, "终态必须是最后一条");
}

#[test]
fn matrix_batch_keeps_going_after_a_failure() {
    let driver = Driver::default();
    let runtime = ExecRuntime::new(driver.spawner()).with_backend(Arc::new(FakeBackend::failing(
        BackendKind::Connection,
        "第一格炸了",
    )));
    let mut runner = NotebookRunner::new(
        BatchPolicy::ContinueOnError,
        vec![
            RunCell::new("c1", registry::SQL),
            RunCell::new("c2", registry::SQL),
        ],
    );

    // 驱动"全部运行"：取格 → 提交 → 跑到终态 → 回喂 → 再取格
    let mut seen = Vec::new();
    while let Some(cell) = runner.next() {
        let id = cell.id().to_string();
        runtime.submit(request("doc", &id)).expect("受理");
        driver.settle();
        let kind = match runtime.drain().last() {
            Some(ExecEvent::Finished { envelope }) => envelope.kind(),
            other => panic!("没有终态: {other:?}"),
        };
        seen.push((id, kind));
        runner.finished(kind, "");
    }

    assert_eq!(seen.len(), 2, "第一格失败后仍跑第二格");
    assert_eq!(seen[0].1, ResultKind::Error);
    assert_eq!(seen[1].1, ResultKind::Error);
    assert_eq!(runner.stop(), None, "继续模式下没有停止原因");
}
