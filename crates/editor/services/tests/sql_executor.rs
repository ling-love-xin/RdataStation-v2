// 责任: 断言 ConnectionExecutor 的门控口径、信封装填与取消语义（伪装端口，不连库）。
//
// 之所以用伪装而不是真库：这层要验的是"拦不拦、怎么装信封、错误落在哪一态"，
// 与驱动无关；真库留给 M2-9 的一致性测试与 app 侧联调。

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

use editor_model::channel::ExecChannel;
use editor_model::contract::exec::{ChunkSink, ExecBackend, ExecHandle, ExecRequest};
use editor_model::contract::svc::{ConnectionInfo, ConnectionPort};
use editor_model::contract::{BoxFuture, ContractError};
use editor_model::ids::{ConnRef, DocumentId, LangId};
use editor_model::result::{CellValue, Column, Envelope, Outcome, TableData};
use editor_model::session::{BackendKind, ExecTarget};
use rds_editor_services::sql::executor::{ConnectionExecutor, SqlGateway};

// ---- 伪装端口 -------------------------------------------------------------------------------

/// 表格后端不产生块：统一给一个空 sink，免得每个调用点重复
fn run<'a>(
    executor: &'a ConnectionExecutor,
    request: ExecRequest,
) -> BoxFuture<'a, Result<Envelope, ContractError>> {
    let sink: ChunkSink = Arc::new(|_chunk| {});
    executor.run(request, sink)
}

struct FakeConnections {
    id: &'static str,
}

impl ConnectionPort for FakeConnections {
    fn list(&self) -> Vec<ConnectionInfo> {
        vec![ConnectionInfo {
            id: self.id.to_string(),
            name: "本地库".to_string(),
            driver: "duckdb".to_string(),
            connected: self.id == "c1",
        }]
    }

    fn is_connected(&self, id: &str) -> bool {
        id == self.id
    }

    fn ensure_connected(&self, _id: &str) -> Result<(), ContractError> {
        Ok(())
    }

    fn dialect(&self, _id: &str) -> Option<String> {
        Some("duckdb".to_string())
    }
}

struct FakeGateway {
    calls: Mutex<Vec<String>>,
    cancels: AtomicUsize,
    fail_with: Option<&'static str>,
}

impl FakeGateway {
    fn ok() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            cancels: AtomicUsize::new(0),
            fail_with: None,
        })
    }

    fn failing(message: &'static str) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            cancels: AtomicUsize::new(0),
            fail_with: Some(message),
        })
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn cancels(&self) -> usize {
        self.cancels.load(Ordering::SeqCst)
    }
}

impl SqlGateway for FakeGateway {
    fn query(&self, conn_id: &str, sql: &str) -> Result<TableData, ContractError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("{conn_id}:{sql}"));
        if let Some(message) = self.fail_with {
            return Err(ContractError::new(message));
        }
        Ok(TableData::new(
            vec![Column::new("a", "INTEGER")],
            vec![vec![CellValue::Int(7)]],
            false,
        )
        .unwrap())
    }

    fn cancel(&self, _conn_id: &str) -> bool {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        true
    }
}

// ---- 驱动辅助（std-only，不引 futures crate） ------------------------------------------------

fn noop_waker() -> Waker {
    unsafe fn clone(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    unsafe fn wake(_: *const ()) {}
    unsafe fn wake_by_ref(_: *const ()) {}
    unsafe fn drop(_: *const ()) {}
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, wake, wake_by_ref, drop);
    unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) }
}

fn block_on<F: Future>(future: F) -> F::Output {
    let waker = noop_waker();
    let mut context = Context::from_waker(&waker);
    let mut pinned: Pin<Box<F>> = Box::pin(future);
    loop {
        match pinned.as_mut().poll(&mut context) {
            Poll::Ready(value) => return value,
            Poll::Pending => continue,
        }
    }
}

fn request(document: &str, handle: &str, target: ExecTarget, code: &str) -> ExecRequest {
    ExecRequest::new(
        DocumentId::new(document),
        handle,
        target,
        LangId::new("sql"),
        code,
    )
}

fn connection(id: &str) -> ExecTarget {
    ExecTarget::Connection(ConnRef::new(id))
}

fn executor(
    gateway: Arc<FakeGateway>,
    channel: ExecChannel,
) -> ConnectionExecutor {
    ConnectionExecutor::new(gateway, Arc::new(FakeConnections { id: "c1" }), channel)
}

// ---- 断言 -----------------------------------------------------------------------------------

#[test]
fn successful_run_produces_a_table_envelope_with_elapsed() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway.clone(), ExecChannel::Source);
    assert_eq!(executor.kind(), BackendKind::Connection);

    let envelope = block_on(run(&executor, request("doc-1", "h-1", connection("c1"), "SELECT 1")))
        .expect("源库档读语句应放行");

    assert_eq!(envelope.document().as_str(), "doc-1");
    assert_eq!(envelope.handle(), "h-1");
    assert!(envelope.elapsed_ms().is_some());
    assert_eq!(
        envelope.kind(),
        editor_model::result::ResultKind::Table
    );
    match envelope.outcome() {
        Outcome::Table(table) => {
            assert_eq!(table.row_count(), 1);
            assert_eq!(table.column_count(), 1);
        }
        other => panic!("期望表格，得到 {other:?}"),
    }
    assert_eq!(gateway.calls(), vec!["c1:SELECT 1".to_string()]);
}

#[test]
fn local_channels_refuse_writes_before_touching_the_gateway() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway.clone(), ExecChannel::Federated);

    let error = block_on(run(&executor, request(
        "doc-1",
        "h-1",
        connection("c1"),
        "INSERT INTO t VALUES (1)",
    )))
    .unwrap_err();

    assert_eq!(error.message(), ExecChannel::Federated.write_refusal_reason());
    assert!(!error.is_retryable());
    assert!(gateway.calls().is_empty(), "拦截必须发生在执行之前");
}

#[test]
fn read_statements_pass_on_local_channels() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway.clone(), ExecChannel::Accelerated);

    let envelope = block_on(run(&executor, request("doc-1", "h-1", connection("c1"), "SELECT 1")))
        .expect("加速档读语句应放行");
    assert_eq!(envelope.kind(), editor_model::result::ResultKind::Table);
}

#[test]
fn unconnected_target_is_a_retryable_refusal() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway.clone(), ExecChannel::Source);

    let error = block_on(run(&executor, request("doc-1", "h-1", connection("c2"), "SELECT 1")))
        .unwrap_err();
    assert!(error.is_retryable());
    assert!(error.message().contains("c2"));
    assert!(gateway.calls().is_empty());
}

#[test]
fn non_connection_target_and_empty_code_are_refused() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway, ExecChannel::Source);

    // 内核目标不该进连接后端
    let error = block_on(run(&executor, request(
        "doc-1",
        "h-1",
        ExecTarget::Kernel(editor_model::ids::KernelRef::new("k1")),
        "SELECT 1",
    )))
    .unwrap_err();
    assert!(error.message().contains("连接目标"));

    let error = block_on(run(&executor, request("doc-1", "h-1", connection("c1"), "   ")))
        .unwrap_err();
    assert!(error.message().contains("没有可执行内容"));
}

#[test]
fn check_exposes_the_same_verdict_before_running() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway.clone(), ExecChannel::Federated);

    assert!(executor
        .check(&request("doc-1", "h-1", connection("c1"), "SELECT 1"))
        .is_ok());
    let reason = executor
        .check(&request("doc-1", "h-1", connection("c1"), "DELETE FROM t"))
        .unwrap_err();
    assert_eq!(reason.message(), ExecChannel::Federated.write_refusal_reason());
    assert!(gateway.calls().is_empty());
}

#[test]
fn gateway_failure_becomes_an_error_outcome_not_a_backend_error() {
    let gateway = FakeGateway::failing("表不存在");
    let executor = executor(gateway.clone(), ExecChannel::Source);

    let envelope = block_on(run(&executor, request("doc-1", "h-1", connection("c1"), "SELECT * FROM t")))
        .expect("驱动报错不是后端失败，信封照常交出");

    assert_eq!(envelope.kind(), editor_model::result::ResultKind::Error);
    assert_eq!(envelope.outcome().summary(), "表不存在");
    assert!(envelope.is_failure());
}

#[test]
fn cancel_only_reaches_the_gateway_for_inflight_handles() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway.clone(), ExecChannel::Source);

    // 从没派发过的句柄：没有可取消的东西，且不惊动端口
    let handle = ExecHandle::new(DocumentId::new("doc-1"), "h-1");
    assert!(!executor.cancel(&handle));
    assert_eq!(gateway.cancels(), 0);
}

#[test]
fn channel_is_reported_verbatim() {
    for channel in ExecChannel::ALL {
        let gateway = FakeGateway::ok();
        let executor = executor(gateway, channel);
        assert_eq!(executor.channel(), channel);
    }
}

#[test]
fn envelope_keeps_handle_and_document_of_the_request() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway, ExecChannel::Source);
    let envelope: Envelope =
        block_on(run(&executor, request("doc-A", "h-9", connection("c1"), "SELECT 1"))).unwrap();
    assert_eq!(envelope.document().as_str(), "doc-A");
    assert_eq!(envelope.handle(), "h-9");
}
