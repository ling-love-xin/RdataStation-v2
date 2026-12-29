// 责任: 断言 ConnectionExecutor 的门控口径、信封装填与取消语义（伪装端口，不连库）。
//
// 之所以用伪装而不是真库：这层要验的是"拦不拦、怎么装信封、错误落在哪一态"，
// 与驱动无关；真库留给 M2-9 的一致性测试与 app 侧联调。
//
// 不拆理由: 门控 / 信封 / 取消 / 分析通道四组断言共用同一份伪装端口（`FakeGateway` /
// `FakeAnalysis` / `BlockingAnalysis` 与 `block_on` 脚手架）。拆成四个文件，每份都要重抄一遍
// 这套驱动代码，而"切了通道到底走谁"恰恰要两组后端（驱动 / 分析）同时在场才断言得了；
// 按行为拆反而看不出同一条执行路径上的前后关系。等出现第三种后端（内核 / 进程）再按后端拆。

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
use rds_editor_services::sql::analysis::{AnalysisGateway, AnalysisRequest};
use rds_editor_services::sql::executor::{ConnectionExecutor, QueryOutcome, SqlGateway};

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
        self.calls.lock().unwrap().push(format!("{conn_id}:{sql}"));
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

    fn begin(&self, conn_id: &str, _owner: &str) -> Result<(), ContractError> {
        self.tx.lock().unwrap().push(format!("begin:{conn_id}"));
        Ok(())
    }

    fn commit(&self, conn_id: &str, _owner: &str) -> Result<(), ContractError> {
        self.tx.lock().unwrap().push(format!("commit:{conn_id}"));
        Ok(())
    }

    fn rollback(&self, conn_id: &str, _owner: &str) -> Result<(), ContractError> {
        self.tx.lock().unwrap().push(format!("rollback:{conn_id}"));
        Ok(())
    }

    /// K8b-2：写回的绑定通道——记下模板与参数个数，回一条"影响 1 行"的 DML 回执
    fn execute_bound(
        &self,
        conn_id: &str,
        sql: &str,
        params: Vec<CellValue>,
        _owner: &str,
    ) -> Result<QueryOutcome, ContractError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("bound:{conn_id}:{sql}|{}", params.len()));
        if let Some(message) = self.fail_with {
            return Err(ContractError::new(message));
        }
        Ok(QueryOutcome {
            table: TableData::new(Vec::new(), Vec::new(), false).unwrap(),
            affected_rows: Some(1),
            audit: None,
            spill: None,
        })
    }
}

// ---- 伪装分析通道端口 ------------------------------------------------------------------------

/// 记录每一次被派发的请求（档 / 连接 / owner / SQL），并回一份最小表格
struct FakeAnalysis {
    calls: Mutex<Vec<(ExecChannel, String, String, String)>>,
}

impl FakeAnalysis {
    fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<(ExecChannel, String, String, String)> {
        self.calls.lock().unwrap().clone()
    }
}

fn one_cell_table() -> TableData {
    TableData::new(
        vec![Column::new("a", "INTEGER")],
        vec![vec![CellValue::Int(7)]],
        false,
    )
    .expect("一列一行")
}

impl AnalysisGateway for FakeAnalysis {
    fn run(&self, request: AnalysisRequest<'_>) -> Result<QueryOutcome, ContractError> {
        self.calls.lock().unwrap().push((
            request.channel,
            request.connection.to_string(),
            request.owner.to_string(),
            request.sql.to_string(),
        ));
        Ok(QueryOutcome::from(one_cell_table()))
    }
}

/// 停住不放的端口：用来证明"在飞那次"的取消不会打到源库上
struct BlockingAnalysis {
    entered: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    entered_rx: Mutex<std::sync::mpsc::Receiver<()>>,
    release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    release_tx: std::sync::mpsc::Sender<()>,
}

impl BlockingAnalysis {
    fn new() -> Self {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        Self {
            entered: Mutex::new(Some(entered_tx)),
            entered_rx: Mutex::new(entered_rx),
            release: Mutex::new(Some(release_rx)),
            release_tx,
        }
    }

    /// 等到执行器真的把请求派进端口（此后再调 `cancel` 才是在飞状态）
    fn wait_until_entered(&self) {
        self.entered_rx
            .lock()
            .unwrap()
            .recv()
            .expect("端口应已进入");
    }

    fn release(&self) {
        let _ = self.release_tx.send(());
    }
}

impl AnalysisGateway for BlockingAnalysis {
    fn run(&self, _request: AnalysisRequest<'_>) -> Result<QueryOutcome, ContractError> {
        if let Some(entered) = self.entered.lock().unwrap().take() {
            let _ = entered.send(());
        }
        if let Some(release) = self.release.lock().unwrap().take() {
            let _ = release.recv();
        }
        Ok(QueryOutcome::from(one_cell_table()))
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

fn executor(gateway: Arc<FakeGateway>, channel: ExecChannel) -> ConnectionExecutor {
    ConnectionExecutor::new(gateway, channel)
}

// ---- 断言 -----------------------------------------------------------------------------------

#[test]
fn successful_run_produces_a_table_envelope_with_elapsed() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway.clone(), ExecChannel::Source);
    assert_eq!(executor.kind(), BackendKind::Connection);

    let envelope = block_on(run(
        &executor,
        request("doc-1", "h-1", connection("c1"), "SELECT 1"),
    ))
    .expect("源库档读语句应放行");

    assert_eq!(envelope.document().as_str(), "doc-1");
    assert_eq!(envelope.handle(), "h-1");
    assert!(envelope.elapsed_ms().is_some());
    assert_eq!(envelope.kind(), editor_model::result::ResultKind::Table);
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
fn local_channels_pass_write_statements_to_the_analysis_port() {
    // SQL 类型前置闸已拆除：分析档里的写语句原样发给分析端口，能不能写由引擎回答。
    let gateway = FakeGateway::ok();
    let analysis = Arc::new(FakeAnalysis::new());
    let executor = ConnectionExecutor::new(gateway.clone(), ExecChannel::Federated)
        .with_analysis(analysis.clone());

    let envelope = block_on(run(
        &executor,
        request("doc-1", "h-1", connection("c1"), "INSERT INTO t VALUES (1)"),
    ))
    .expect("分析档不再由编辑器前置拒绝写语句");

    assert!(
        matches!(envelope.outcome(), Outcome::Table(_)),
        "伪装分析端口回的是表格：{:?}",
        envelope.outcome()
    );
    let calls = analysis.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ExecChannel::Federated);
    assert_eq!(calls[0].3, "INSERT INTO t VALUES (1)");
    assert!(gateway.calls().is_empty(), "分析档不落到驱动端口");
}

/// 只回零列 + 影响行数的写端口（模拟真实驱动的 DML/DDL 回执）
struct DmlGateway {
    affected: Option<u32>,
}

impl SqlGateway for DmlGateway {
    fn query(&self, _conn_id: &str, _sql: &str) -> Result<TableData, ContractError> {
        Ok(TableData::new(Vec::new(), Vec::new(), false).unwrap())
    }

    fn query_with_meta(&self, conn_id: &str, sql: &str) -> Result<QueryOutcome, ContractError> {
        let _ = (conn_id, sql);
        Ok(QueryOutcome {
            table: TableData::new(Vec::new(), Vec::new(), false).unwrap(),
            affected_rows: self.affected,
            audit: None,
            spill: None,
        })
    }
}

#[test]
fn zero_column_write_outcomes_become_messages_not_empty_grids() {
    let write_executor = ConnectionExecutor::new(
        Arc::new(DmlGateway { affected: Some(3) }),
        ExecChannel::Source,
    );

    let envelope = block_on(run(
        &write_executor,
        request("doc-1", "h-1", connection("c1"), "UPDATE t SET a = 1"),
    ))
    .expect("写语句执行成功");

    match envelope.outcome() {
        Outcome::Message(text) => assert!(text.contains("影响 3 行"), "{text}"),
        other => panic!("零列写结果应转消息，实际 {other:?}"),
    }
    assert_eq!(envelope.meta().affected_rows, Some(3));

    // 驱动没报行数（DDL）：不编 0，只说成功
    let ddl_executor =
        ConnectionExecutor::new(Arc::new(DmlGateway { affected: None }), ExecChannel::Source);
    let envelope = block_on(run(
        &ddl_executor,
        request("doc-1", "h-2", connection("c1"), "CREATE TABLE x (a INT)"),
    ))
    .expect("DDL 执行成功");
    match envelope.outcome() {
        Outcome::Message(text) => assert_eq!(text, "执行成功"),
        other => panic!("零列 DDL 应转成功消息，实际 {other:?}"),
    }
}

#[test]
fn local_channel_routes_to_the_analysis_port_not_the_driver() {
    // 刀 4：加速 / 联邦两档的执行面是分析会话端口，**不是**驱动端口。
    // 这条断言防的就是"切了通道还在源库上跑"——两种后端各记各的调用，谁被调了一目了然。
    let gateway = FakeGateway::ok();
    let analysis = Arc::new(FakeAnalysis::new());
    let executor = ConnectionExecutor::new(gateway.clone(), ExecChannel::Accelerated)
        .with_analysis(analysis.clone());
    assert!(executor.has_analysis());

    let envelope = block_on(run(
        &executor,
        request("doc-1", "h-1", connection("c1"), "SELECT 1"),
    ))
    .expect("加速档读语句应放行");
    assert_eq!(envelope.kind(), editor_model::result::ResultKind::Table);

    let calls = analysis.calls();
    assert_eq!(calls.len(), 1);
    let (channel, conn, owner, sql) = &calls[0];
    assert_eq!(*channel, ExecChannel::Accelerated);
    assert_eq!(conn, "c1");
    // owner = 文档 id（D17：两条文档绑同一连接也不能共用临时表）
    assert_eq!(owner, "doc-1");
    assert_eq!(sql, "SELECT 1");
    assert!(gateway.calls().is_empty(), "分析档不许再落到驱动端口");
}

#[test]
fn local_channel_without_analysis_port_refuses_instead_of_falling_back() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway.clone(), ExecChannel::Accelerated);

    // 失败按既有口径装成 `Outcome::Error` 回执（与驱动报错同一条路），不是后端 Err
    let envelope = block_on(run(
        &executor,
        request("doc-1", "h-1", connection("c1"), "SELECT 1"),
    ))
    .expect("后端本身没崩");
    match envelope.outcome() {
        Outcome::Error(message) => assert!(message.contains("还没接上"), "{message}"),
        other => panic!("期望错误回执，得到 {other:?}"),
    }
    // 关键：没接上就**不许悄悄回落到源库档**
    assert!(gateway.calls().is_empty(), "不许回落源库执行");
}

#[test]
fn cancel_on_analysis_channel_does_not_hit_the_driver() {
    // 分析档的语句不在源库连接上：拿 `gateway.cancel(conn)` 去打会误伤同一条连接上
    // 别的窗口正在跑的查询。所以取消要按**派发那一刻的通道**判，判成分析档就如实返 false。
    let gateway = FakeGateway::ok();
    let analysis = Arc::new(BlockingAnalysis::new());
    let executor = Arc::new(
        ConnectionExecutor::new(gateway.clone(), ExecChannel::Accelerated)
            .with_analysis(analysis.clone()),
    );

    let pending = request("doc-1", "h-1", connection("c1"), "SELECT 1");
    let handle = ExecHandle::from(&pending);
    let runner = Arc::clone(&executor);
    let worker = std::thread::spawn(move || block_on(run(&runner, pending)));

    analysis.wait_until_entered();
    assert!(
        !executor.cancel(&handle),
        "分析档没有可打到源库的取消入口，必须如实返 false"
    );
    assert_eq!(gateway.cancels(), 0, "取消不许打到源库连接上");
    analysis.release();

    let envelope = worker.join().expect("线程不该 panic").expect("跑完");
    assert_eq!(envelope.kind(), editor_model::result::ResultKind::Table);
}

#[test]
fn non_connection_target_and_empty_code_are_refused() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway, ExecChannel::Source);

    // 内核目标不该进连接后端
    let error = block_on(run(
        &executor,
        request(
            "doc-1",
            "h-1",
            ExecTarget::Kernel(editor_model::ids::KernelRef::new("k1")),
            "SELECT 1",
        ),
    ))
    .unwrap_err();
    assert!(error.message().contains("连接目标"));

    let error = block_on(run(
        &executor,
        request("doc-1", "h-1", connection("c1"), "   "),
    ))
    .unwrap_err();
    assert!(error.message().contains("没有可执行内容"));
}

#[test]
fn check_no_longer_gates_statement_types_on_local_channels() {
    // 本地校验只剩目标 / 空代码：DELETE 在联邦档也能过，执行期由引擎回答。
    let gateway = FakeGateway::ok();
    let executor = executor(gateway.clone(), ExecChannel::Federated);

    assert!(
        executor
            .check(&request("doc-1", "h-1", connection("c1"), "SELECT 1"))
            .is_ok()
    );
    assert!(
        executor
            .check(&request("doc-1", "h-1", connection("c1"), "DELETE FROM t"))
            .is_ok()
    );
    assert!(gateway.calls().is_empty(), "check 不执行 SQL");
}

#[test]
fn gateway_failure_becomes_an_error_outcome_not_a_backend_error() {
    let gateway = FakeGateway::failing("表不存在");
    let executor = executor(gateway.clone(), ExecChannel::Source);

    let envelope = block_on(run(
        &executor,
        request("doc-1", "h-1", connection("c1"), "SELECT * FROM t"),
    ))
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
    let envelope: Envelope = block_on(run(
        &executor,
        request("doc-A", "h-9", connection("c1"), "SELECT 1"),
    ))
    .unwrap();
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
    assert_eq!(
        meta.sql, " SELECT 1 ",
        "SQL 原样带回（标签显示的就是跑的那句）"
    );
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
        self.query(conn_id, sql)
            .map(|table| rds_editor_services::sql::executor::QueryOutcome {
                table,
                affected_rows: Some(3),
                audit: Some("已记入审计 · prod".to_string()),
                spill: None,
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
fn a_user_cancellation_is_a_cancelled_outcome_not_an_error() {
    // 真机 PG 取消竞争胜出时，网关带回的是服务端 57014 文案（完整 Display 形态）；
    // 执行器必须把它归成 Cancelled，而不是普通 Error（否则会触发全局红色失败通知）。
    let gateway = FakeGateway::failing(
        "[DB_QUERY] Query failed: Query cancelled by user (SQL: select pg_sleep(10))",
    );
    let executor = ConnectionExecutor::new(gateway, ExecChannel::Source);
    let envelope = block_on(run(
        &executor,
        request("doc-A", "h-cancel", connection("c1"), "select pg_sleep(10)"),
    ))
    .expect("取消也是一张信封，不是执行器 Err");
    assert_eq!(envelope.outcome(), &Outcome::Cancelled);
    assert!(!envelope.is_failure(), "取消不算失败，不弹红条");
    assert_eq!(
        envelope.kind(),
        editor_model::result::ResultKind::Cancelled
    );
}

#[test]
fn a_truncated_table_flips_has_more() {
    let gateway = FakeGateway::ok_truncated();
    let executor = executor(gateway, ExecChannel::Source);
    let envelope = block_on(run(
        &executor,
        request("doc-A", "h-9", connection("c1"), "SELECT * FROM t"),
    ))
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
    let envelope = block_on(run(
        &executor,
        request("doc-A", "h-9", connection("c1"), "SELECT * FROM t"),
    ))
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
        request(
            "doc-1",
            "h-1",
            connection("c1"),
            "INSERT INTO t VALUES (1);",
        )
        .with_atomic(true),
    ))
    .expect("原子写回成功应照常交信封");

    assert_eq!(envelope.kind(), editor_model::result::ResultKind::Table);
    assert_eq!(
        gateway.tx(),
        vec!["begin:c1".to_string(), "commit:c1".to_string()],
        "成功路径必须先开事务再提交"
    );
    assert_eq!(
        gateway.calls(),
        vec!["c1:INSERT INTO t VALUES (1);".to_string()]
    );
}

/// 失败路径：`begin` → 执行报错 → `rollback`；错误里要写明"已回滚"，不能只说失败。
#[test]
fn a_failed_atomic_request_rolls_the_batch_back() {
    let gateway = FakeGateway::failing("duplicate key value violates unique constraint");
    let executor = executor(gateway.clone(), ExecChannel::Source);
    let envelope = block_on(run(
        &executor,
        request(
            "doc-1",
            "h-1",
            connection("c1"),
            "INSERT INTO t VALUES (1);",
        )
        .with_atomic(true),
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
/// 【K8b-2】带绑定语句的原子批：逐条走 `execute_bound`，整段人读文本不执行
#[test]
fn a_bound_atomic_batch_runs_statement_by_statement() {
    use editor_model::contract::exec::BoundStatement;

    let gateway = FakeGateway::ok();
    let executor = executor(gateway.clone(), ExecChannel::Source);
    let envelope = block_on(run(
        &executor,
        request(
            "doc-1",
            "h-1",
            connection("c1"),
            "UPDATE t SET a = 'x' WHERE id = 1;\nDELETE FROM t WHERE id = 2;",
        )
        .with_atomic(true)
        .with_bound(vec![
            BoundStatement {
                sql: "UPDATE t SET a = ? WHERE id = ?".to_string(),
                params: vec![CellValue::Text("x".to_string()), CellValue::Int(1)],
            },
            BoundStatement {
                sql: "DELETE FROM t WHERE id = ?".to_string(),
                params: vec![CellValue::Int(2)],
            },
        ]),
    ))
    .expect("绑定批成功应照常交信封");

    // 绑定批是 DML：零列结果转消息（影响行数累计为 2），不造假网格
    assert_eq!(envelope.kind(), editor_model::result::ResultKind::Message);
    assert_eq!(envelope.meta().affected_rows, Some(2));
    assert_eq!(
        gateway.calls(),
        vec![
            "bound:c1:UPDATE t SET a = ? WHERE id = ?|2".to_string(),
            "bound:c1:DELETE FROM t WHERE id = ?|1".to_string(),
        ],
        "逐条按模板执行、参数个数随条走；整段人读文本一条也不发"
    );
    assert_eq!(
        gateway.tx(),
        vec!["begin:c1".to_string(), "commit:c1".to_string()],
        "绑定批仍是 begin → commit 的原子批"
    );
}

/// 【K8b-2】绑定批里中途失败：后面的语句不再发，整批回滚，错误里写明「已回滚」
#[test]
fn a_failed_bound_batch_rolls_the_whole_batch_back() {
    use editor_model::contract::exec::BoundStatement;

    let gateway = FakeGateway::failing("ERROR 1406 (22001): Data too long for column 'name'");
    let executor = executor(gateway.clone(), ExecChannel::Source);
    let envelope = block_on(run(
        &executor,
        request("doc-1", "h-1", connection("c1"), "人读文本")
            .with_atomic(true)
            .with_bound(vec![
                BoundStatement {
                    sql: "INSERT INTO t (name) VALUES (?)".to_string(),
                    params: vec![CellValue::Text("too long".to_string())],
                },
                BoundStatement {
                    sql: "DELETE FROM t WHERE id = ?".to_string(),
                    params: vec![CellValue::Int(1)],
                },
            ]),
    ))
    .expect("驱动报错不是后端失败");

    assert!(envelope.is_failure());
    let summary = envelope.outcome().summary();
    assert!(summary.contains("已回滚"), "失败要说清没写进库：{summary}");
    assert_eq!(
        gateway.calls().len(),
        1,
        "第一条就失败，第二条不得再发：{:?}",
        gateway.calls()
    );
    assert_eq!(
        gateway.tx(),
        vec!["begin:c1".to_string(), "rollback:c1".to_string()],
        "失败路径必须回滚，且不回滚后再提交"
    );
}

#[test]
fn a_plain_request_never_touches_transactions() {
    let gateway = FakeGateway::ok();
    let executor = executor(gateway.clone(), ExecChannel::Source);
    let _ = block_on(run(
        &executor,
        request("doc-1", "h-1", connection("c1"), "SELECT 1"),
    ));
    assert!(gateway.tx().is_empty(), "普通查询不该开事务");
}
