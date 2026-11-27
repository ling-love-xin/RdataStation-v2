// 责任: 断言 Process 后端的三件事——真跑出结果并装成信封、非零退出给原因、
//       取消真的停在那条句柄上（别把"受理"当成"停下"）。Windows 专用（用 cmd）。

use std::sync::{Arc, Mutex};

use editor_model::contract::exec::{ChunkSink, ExecBackend, ExecHandle, ExecRequest};
use editor_model::ids::{DocumentId, LangId};
use editor_model::result::{Outcome, ResultKind, StreamChunk};
use editor_model::session::{ExecTarget, RunSpec};
use rds_editor_services::backend::ProcessBackend;

fn request(handle: &str, script: &str) -> ExecRequest {
    ExecRequest::new(
        DocumentId::new("doc-1"),
        handle,
        ExecTarget::Process(
            RunSpec::new("cmd").with_args(["/C", script]),
        ),
        LangId::new("plain"),
        "",
    )
}

fn silent() -> ChunkSink {
    Arc::new(|_chunk: StreamChunk| {})
}

#[cfg(windows)]
#[tokio::test]
async fn echo_output_arrives_as_stream_chunks_and_envelope() {
    let backend = ProcessBackend::new(5_000);
    let chunks = Arc::new(Mutex::new(Vec::new()));
    let sink: ChunkSink = {
        let chunks = Arc::clone(&chunks);
        Arc::new(move |chunk: StreamChunk| {
            chunks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(chunk.text().to_string());
        })
    };

    let envelope = backend
        .run(request("p1", "echo hi"), sink)
        .await
        .expect("应跑完");
    assert_eq!(envelope.document().as_str(), "doc-1");
    assert_eq!(envelope.handle(), "p1");
    assert!(envelope.elapsed_ms().is_some());
    assert_eq!(envelope.kind(), ResultKind::Stream);

    let seen = chunks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    assert!(
        seen.iter().any(|chunk| chunk.contains("hi")),
        "sink 没收到输出: {seen:?}"
    );
    // 流式块与最终信封的文本一致（不然界面"先看到"和"最后留下"的两份内容会打架）
    match envelope.outcome() {
        Outcome::Stream(collected) => {
            let joined: String = collected.iter().map(|chunk| chunk.text()).collect();
            assert_eq!(joined, seen.concat());
        }
        other => panic!("成功且有输出应是 Stream: {other:?}"),
    }
}

#[cfg(windows)]
#[tokio::test]
async fn nonzero_exit_reports_reason_not_fake_success() {
    let backend = ProcessBackend::new(5_000);
    let envelope = backend
        .run(request("p2", "echo oops 1>&2 & exit 3"), silent())
        .await
        .expect("应跑完");
    assert_eq!(envelope.kind(), ResultKind::Error);
    match envelope.outcome() {
        Outcome::Error(reason) => {
            assert!(reason.contains("oops"), "原因应带 stderr 原文: {reason}")
        }
        other => panic!("非零退出必须是 Error: {other:?}"),
    }
}

#[cfg(windows)]
#[tokio::test]
async fn missing_program_is_an_error_text_not_a_recorded_success() {
    let backend = ProcessBackend::new(5_000);
    let request = ExecRequest::new(
        DocumentId::new("doc-1"),
        "p3",
        ExecTarget::Process(RunSpec::new("definitely-not-a-program-xyz")),
        LangId::new("plain"),
        "echo 1",
    );
    match backend.run(request, silent()).await {
        Err(error) => assert!(error.message().contains("启动失败"), "{}", error.message()),
        Ok(envelope) => panic!("不存在的程序不能被当成成功: {envelope:?}"),
    }
}

#[cfg(windows)]
#[tokio::test]
async fn cancel_stops_the_in_flight_request_and_queued_runs_are_not_faked() {
    let backend = Arc::new(ProcessBackend::new(30_000));
    let handle = ExecHandle::new(DocumentId::new("doc-1"), "p4");

    // 还没开跑：不该声称受理
    assert!(!backend.cancel(&handle), "没有在跑的进程就不能说受理");

    let running = {
        let backend = Arc::clone(&backend);
        tokio::spawn(async move {
            backend
                .run(request("p4", "ping -n 30 127.0.0.1"), silent())
                .await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    assert!(backend.cancel(&handle), "已经在跑的必须受理");

    let envelope = running.await.expect("任务不该 panic").expect("取消也是结论");
    assert_eq!(
        envelope.kind(),
        ResultKind::Cancelled,
        "实际: {:?}",
        envelope.outcome()
    );
}
