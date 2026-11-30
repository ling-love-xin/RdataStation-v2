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

struct FakeGateway {
    calls: Mutex<Vec<String>>,
    cancels: AtomicUsize,
    fail_with: Option<&'static str>,
    /// 返回的表是否"被截断"（结果区据此亮"还有下一段"）
    truncated: bool,
    /// 事务三连的调用次序（M7-2：原子写回要能证明是 begin→commit 还是 begin→rollback）
    tx: Mutex<Vec<String>>,
}

impl FakeGateway {
    fn ok() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            cancels: AtomicUsize::new(0),
            fail_with: None,
            truncated: false,
            tx: Mutex::new(Vec::new()),
        })
    }

    /// 表被截断的那种成功：`has_more` 必须跟着翻
    fn ok_truncated() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            cancels: AtomicUsize::new(0),
            fail_with: None,
            truncated: true,
            tx: Mutex::new(Vec::new()),
        })
    }

    fn failing(message: &'static str) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            cancels: AtomicUsize::new(0),
            fail_with: Some(message),
            truncated: false,
            tx: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn cancels(&self) -> usize {
        self.cancels.load(Ordering::SeqCst)
    }

    fn tx(&self) -> Vec<String> {
        self.tx.lock().unwrap().clone()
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
            self.truncated,
        )
        .unwrap())
    }

    fn cancel(&self, _conn_id: &str) -> bool {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        true
    }

    fn begin(&self, conn_id: &str) -> Result<(), ContractError> {
        self.tx.lock().unwrap().push(format!("begin:{conn_id}"));
        Ok(())
    }

    fn commit(&self, conn_id: &str) -> Result<(), ContractError> {
        self.tx.lock().unwrap().push(format!("commit:{conn_id}"));
        Ok(())
    }

    fn rollback(&self, conn_id: &str) -> Result<(), ContractError> {
        self.tx
            .lock()
            .unwrap()
            .push(format!("rollback:{conn_id}"));
        Ok(())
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
    ConnectionExecutor::new(gateway, channel)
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

#[test]
fn the_envelope_carries_the_meta_the_result_panel_reads() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway, ExecChannel::Source);
    let envelope = block_on(run(
        &executor,
        request("doc-A", "h-9", connection("c1"), " SELECT 1 ")
            .with_placement(editor_model::result::Placement::Append),
    ))
    .expect("跑得通");

    let meta = envelope.meta();
    assert_eq!(meta.sql, " SELECT 1 ", "SQL 原样带回（标签显示的就是跑的那句）");
    assert_eq!(
        meta.connection.as_deref(),
        Some("c1"),
        "结果区要说明在哪条连接上跑的"
    );
    assert_eq!(meta.channel, ExecChannel::Source, "通道随执行器");
    assert_eq!(
        meta.placement,
        editor_model::result::Placement::Append,
        "落位随请求走，执行器不得改写成替换"
    );
    assert_eq!(
        meta.affected_rows, None,
        "端口没给写语句行数：宁可缺省，不编 0"
    );
    assert_eq!(meta.audit, None, "端口没给审计徽标：不摆");
    assert!(!meta.has_more, "未截断的表不该亮'还有下一段'");
}

/// 带伴随事实的端口：覆写 `query_with_meta`，表之外多给影响行数与审计徽标（C6e）
struct MetaGateway(Arc<FakeGateway>);

impl SqlGateway for MetaGateway {
    fn query(&self, conn_id: &str, sql: &str) -> Result<TableData, ContractError> {
        self.0.query(conn_id, sql)
    }

    fn query_with_meta(
        &self,
        conn_id: &str,
        sql: &str,
    ) -> Result<rds_editor_services::sql::executor::QueryOutcome, ContractError> {
        self.query(conn_id, sql).map(|table| {
            rds_editor_services::sql::executor::QueryOutcome {
                table,
                affected_rows: Some(3),
                audit: Some("已记入审计 · prod".to_string()),
            }
        })
    }
}

#[test]
fn the_gateway_may_bring_back_affected_rows_and_the_audit_badge() {
    // 【C6e】端口给了就随信封带回——影响行数走 `ResultEntry.affected_rows` 进网格状态行，
    // 审计徽标走 `ExecMeta.audit` 进编辑器状态栏；两条链都只认这一个来源
    let gateway = Arc::new(MetaGateway(FakeGateway::ok()));
    let executor = ConnectionExecutor::new(gateway, ExecChannel::Source);
    let envelope = block_on(run(
        &executor,
        request("doc-A", "h-10", connection("c1"), "update t set a = 1"),
    ))
    .expect("跑得通");
    assert_eq!(envelope.meta().affected_rows, Some(3), "驱动报了就带回");
    assert_eq!(
        envelope.meta().audit.as_deref(),
        Some("已记入审计 · prod"),
        "审计徽标原样带回，执行器不改写文案"
    );

    // 失败回执：两项都清空——失败的语句没写审计，更不该顶着上一份的徽标
    let failing = Arc::new(MetaGateway(FakeGateway::failing("syntax error")));
    let executor = ConnectionExecutor::new(failing, ExecChannel::Source);
    let envelope = block_on(run(
        &executor,
        request("doc-A", "h-11", connection("c1"), "selec 1"),
    ))
    .expect("失败也是一张信封");
    assert!(matches!(envelope.outcome(), Outcome::Error(_)));
    assert_eq!(envelope.meta().audit, None, "失败回执不带徽标");
    assert_eq!(envelope.meta().affected_rows, None);
}

#[test]
fn a_truncated_table_flips_has_more() {
    let gateway = FakeGateway::ok_truncated();
    let executor = executor(gateway, ExecChannel::Source);
    let envelope =
        block_on(run(&executor, request("doc-A", "h-9", connection("c1"), "SELECT * FROM t")))
            .expect("跑得通");
    assert!(
        envelope.meta().has_more,
        "表被截断时结果区必须知道还有下一段"
    );
}

#[test]
fn a_failed_query_still_says_which_sql_and_connection_it_was() {
    let gateway = FakeGateway::failing("表不存在");
    let executor = executor(gateway, ExecChannel::Federated);
    let envelope =
        block_on(run(&executor, request("doc-A", "h-9", connection("c1"), "SELECT * FROM t")))
            .expect("驱动报错不是后端失败");

    let meta = envelope.meta();
    assert_eq!(meta.sql, "SELECT * FROM t", "失败也得说明是哪句");
    assert_eq!(meta.connection.as_deref(), Some("c1"));
    assert!(!meta.has_more);
}


// ---- M7-2：原子写回（整段一个事务） ----------------------------------------------------------

/// 成功路径：`begin` → 执行 → `commit`，一次查询、不多开事务。
#[test]
fn an_atomic_request_commits_the_whole_batch() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway.clone(), ExecChannel::Source);
    let envelope = block_on(run(
        &executor,
        request("doc-1", "h-1", connection("c1"), "INSERT INTO t VALUES (1);").with_atomic(true),
    ))
    .expect("原子写回成功应照常交信封");

    assert_eq!(envelope.kind(), editor_model::result::ResultKind::Table);
    assert_eq!(
        gateway.tx(),
        vec!["begin:c1".to_string(), "commit:c1".to_string()],
        "成功路径必须先开事务再提交"
    );
    assert_eq!(gateway.calls(), vec!["c1:INSERT INTO t VALUES (1);".to_string()]);
}

/// 失败路径：`begin` → 执行报错 → `rollback`；错误里要写明"已回滚"，不能只说失败。
#[test]
fn a_failed_atomic_request_rolls_the_batch_back() {
    let gateway = FakeGateway::failing("duplicate key value violates unique constraint");
    let executor = executor(gateway.clone(), ExecChannel::Source);
    let envelope = block_on(run(
        &executor,
        request("doc-1", "h-1", connection("c1"), "INSERT INTO t VALUES (1);").with_atomic(true),
    ))
    .expect("驱动报错不是后端失败");

    assert!(envelope.is_failure());
    let summary = envelope.outcome().summary();
    assert!(
        summary.contains("已回滚"),
        "失败必须说清楚没写进库：{summary}"
    );
    assert_eq!(
        gateway.tx(),
        vec!["begin:c1".to_string(), "rollback:c1".to_string()],
        "失败路径必须回滚，且不回滚后再提交"
    );
}

/// 普通查询不开事务：`atomic` 缺省为假，执行路径与 3-6-4 之前完全一致。
#[test]
fn a_plain_request_never_touches_transactions() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway.clone(), ExecChannel::Source);
    let _ = block_on(run(&executor, request("doc-1", "h-1", connection("c1"), "SELECT 1")));
    assert!(gateway.tx().is_empty(), "普通查询不该开事务");
}