// 责任: M3-3 的事件归一判据——三种后端产出同一套形状（Started → Chunk* → Finished）、空串块丢弃、
//       空行保留、失败也落成可读终态、信封的文档/句柄以请求为准、结束之后的迟到块不进事件流。
//       全部假后端 + 手动 spawner，无睡眠、无真 runtime。

use std::sync::{Arc, Mutex};

use editor_model::contract::BoxFuture;
use editor_model::contract::exec::{ChunkSink, ExecEvent, ExecRequest, ExecService};
use editor_model::ids::{ConnRef, DocumentId};
use editor_model::lang::registry;
use editor_model::result::{Envelope, Outcome, ResultKind, Stream, StreamChunk};
use editor_model::session::{BackendKind, ExecTarget};

use rds_editor_runtime::exec::event;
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

fn request(kind: BackendKind, handle: &str) -> ExecRequest {
    let target = match kind {
        BackendKind::Connection => ExecTarget::Connection(ConnRef::new("pg")),
        BackendKind::Kernel => ExecTarget::Kernel(editor_model::ids::KernelRef::new("py")),
        BackendKind::Process => ExecTarget::Process(editor_model::session::RunSpec::new("python")),
        BackendKind::None => ExecTarget::Process(editor_model::session::RunSpec::new("python")),
    };
    ExecRequest::new(
        DocumentId::new("doc-1"),
        handle,
        target,
        registry::SQL,
        "select 1",
    )
}

fn stream(stream: Stream, text: &str) -> StreamChunk {
    StreamChunk::new(stream, text)
}

/// 事件形状（不含内容）：用于断言三种后端的序列一致
fn shapes(events: &[ExecEvent]) -> Vec<&'static str> {
    events
        .iter()
        .map(|event| match event {
            ExecEvent::Started { .. } => "started",
            ExecEvent::Chunk { .. } => "chunk",
            ExecEvent::Finished { .. } => "finished",
        })
        .collect()
}

fn chunk_texts(events: &[ExecEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            ExecEvent::Chunk { chunk, .. } => Some(chunk.text().to_string()),
            _ => None,
        })
        .collect()
}

fn run_once(backend: FakeBackend) -> Vec<ExecEvent> {
    use editor_model::contract::exec::ExecBackend as _;
    let kind = backend.kind();
    let spawner = ManualSpawner::default();
    let runtime = ExecRuntime::new(spawner.spawner()).with_backend(Arc::new(backend));
    runtime.submit(request(kind, "c1")).expect("应受理");
    let futures = spawner.take();
    assert_eq!(futures.len(), 1, "一条提交只该起一个 future");
    for future in futures {
        poll_to_end(future);
    }
    runtime.drain()
}

#[test]
fn 流式后端_块按到达顺序且终态在最后() {
    let events = run_once(
        FakeBackend::new(BackendKind::Process, Outcome::Message("done".to_string())).streaming(
            vec![
                stream(Stream::Stdout, "第一行\n"),
                stream(Stream::Stderr, "警告\n"),
                stream(Stream::Stdout, "第三行"),
            ],
        ),
    );

    assert_eq!(
        shapes(&events),
        vec!["started", "chunk", "chunk", "chunk", "finished"]
    );
    assert_eq!(
        chunk_texts(&events),
        vec!["第一行\n", "警告\n", "第三行"],
        "块必须按后端写入顺序原样交出"
    );
    let finished = events
        .last()
        .and_then(ExecEvent::envelope)
        .expect("最后一条是终态");
    assert_eq!(finished.kind(), ResultKind::Message);
    assert!(finished.elapsed_ms().is_some(), "编排侧要给终态补上耗时");
}

#[test]
fn 空串块丢弃_空行保留() {
    let events = run_once(
        FakeBackend::new(BackendKind::Kernel, Outcome::Message("ok".to_string())).streaming(vec![
            stream(Stream::Stdout, ""),
            stream(Stream::Stdout, "\n"),
            stream(Stream::Stdout, ""),
        ]),
    );

    assert_eq!(shapes(&events), vec!["started", "chunk", "finished"]);
    assert_eq!(
        chunk_texts(&events),
        vec!["\n"],
        "空行是一次真实到达，不能当空串丢掉"
    );
}

#[test]
fn 三种后端的事件形状一致() {
    let mut sequences = Vec::new();
    for kind in [
        BackendKind::Connection,
        BackendKind::Kernel,
        BackendKind::Process,
    ] {
        let events = run_once(
            FakeBackend::new(kind, Outcome::Message("ok".to_string())).streaming(vec![
                stream(Stream::Stdout, "首批\n"),
                stream(Stream::Stdout, "追加\n"),
            ]),
        );
        sequences.push((kind, shapes(&events), chunk_texts(&events)));
    }

    let reference = sequences[0].1.clone();
    for (kind, shape, texts) in &sequences {
        assert_eq!(shape, &reference, "{kind:?} 的事件序列应与其它后端一致");
        assert_eq!(texts, &vec!["首批\n".to_string(), "追加\n".to_string()]);
    }
}

#[test]
fn 失败也落成同一形状_且终态是错误() {
    let events = run_once(FakeBackend::failing(BackendKind::Process, "编译失败"));

    assert_eq!(shapes(&events), vec!["started", "finished"]);
    let finished = events.last().and_then(ExecEvent::envelope).expect("有终态");
    assert_eq!(finished.kind(), ResultKind::Error);
    assert!(finished.is_failure());
    // status_line 带耗时（"编译失败 · 0 ms"）；这里只断错误正文
    assert!(
        finished.status_line().starts_with("编译失败"),
        "{}",
        finished.status_line()
    );
    assert!(finished.elapsed_ms().is_some());
}

#[test]
fn 失败且后端没给原因时补兜底文案() {
    let events = run_once(FakeBackend::failing_blank(BackendKind::Kernel));

    let finished = events.last().and_then(ExecEvent::envelope).expect("有终态");
    assert_eq!(finished.kind(), ResultKind::Error);
    assert!(
        finished.status_line().starts_with(event::EMPTY_ERROR),
        "{}",
        finished.status_line()
    );
    assert!(!finished.status_line().is_empty(), "不能把空消息当成成功");
}

#[test]
fn 后端抄错文档与句柄时以请求为准() {
    let document = DocumentId::new("doc-1");
    let envelope = Envelope::new("doc-9", "h-9", Some(7), Outcome::Message("ok".to_string()));

    let finished = event::finished(&document, "c1", Some(99), Ok(envelope));
    let envelope = finished.envelope().expect("是终态");

    assert_eq!(
        envelope.document().as_str(),
        "doc-1",
        "文档以请求为准，ui 才不会找错格"
    );
    assert_eq!(envelope.handle(), "c1");
    assert_eq!(envelope.elapsed_ms(), Some(7), "后端给了耗时就保留后端的");
}

#[test]
fn 结束之后的迟到块不进事件流() {
    let cell: Arc<Mutex<Option<ChunkSink>>> = Arc::new(Mutex::new(None));
    let spawner = ManualSpawner::default();
    let backend = FakeBackend::new(BackendKind::Process, Outcome::Message("done".to_string()))
        .streaming(vec![stream(Stream::Stdout, "正常块\n")])
        .retain_sink(Arc::clone(&cell));
    let runtime = ExecRuntime::new(spawner.spawner()).with_backend(Arc::new(backend));

    runtime
        .submit(request(BackendKind::Process, "c1"))
        .expect("应受理");
    for future in spawner.take() {
        poll_to_end(future);
    }

    let events = runtime.drain();
    assert_eq!(shapes(&events), vec!["started", "chunk", "finished"]);

    let sink = cell
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .expect("后端应把 sink 扣下来");
    sink(stream(Stream::Stdout, "迟到块\n"));

    let late = runtime.drain();
    assert!(
        late.is_empty(),
        "结束之后的块应被丢弃，实际多出 {:?}",
        shapes(&late)
    );
}
