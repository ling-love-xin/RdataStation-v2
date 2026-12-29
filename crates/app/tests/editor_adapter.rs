// 责任: M5-2 适配器断言——打开语义（复用条件 / 追加 / 文件）、全跑门控、聚焦与出示；全部走伪装端口。
//
// 判据取"导航「查看数据」路径可走通"：一次 `OpenRequest::query(sql, run = true)` 必须产出
// 一份绑好连接的文档、并把该向的执行请求交到编排层；其余三条动词各有正反断言。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use editor_model::contract::ContractError;
use editor_model::contract::exec::{ExecEvent, ExecHandle, ExecPlan, ExecRequest, ExecService};
use editor_model::contract::svc::{
    ColumnInfo, ConnectionInfo, ConnectionPort, EnvInfo, EnvPort, FilePort, HistoryEntry,
    HistoryPort, KernelInfo, KernelPort, LoadedText, MetadataPort, ProjectPort, TableInfo,
};
use editor_model::doc::FileFormat;
use editor_model::ids::{ConnRef, DocumentId, KernelRef, LangId};
use editor_model::lang::registry::{MARKDOWN, SQL};
use editor_model::readonly::LockCause;
use editor_model::result::{Outcome, Placement};
use editor_model::session::{ExecTarget, Presentation};
use editor_model::spec::preset::{ANALYSIS, GENERAL, SQL as SQL_PRESET};
use editor_model::store::DocumentStore;

use rds_app::editor_adapter::{
    DocumentText, EditorAdapter, How, OpenError, OpenRequest, RunError, SaveError, append_sql,
};
use rds_app::editor_ports::exec::assemble_exec;
use rds_app::editor_ports::sql::WorkbenchSqlGateway;
use rds_app::editor_wiring::{Builder, Ports};

// ---------- 伪装端口 ----------

struct EmptyConnection;
impl ConnectionPort for EmptyConnection {
    fn list(&self) -> Vec<ConnectionInfo> {
        Vec::new()
    }
    /// 适配器只问"就绪了没"，假装都就绪；断连口径由 `DownConnection` 单独验
    fn is_connected(&self, _id: &str) -> bool {
        true
    }
    fn ensure_connected(&self, _id: &str) -> Result<(), ContractError> {
        Err(ContractError::new("没有真连接"))
    }
    fn dialect(&self, _id: &str) -> Option<String> {
        None
    }
}

/// 成功连上的名字都算就绪，`loose` 永远没连上
struct DownConnection(&'static str);
impl ConnectionPort for DownConnection {
    fn list(&self) -> Vec<ConnectionInfo> {
        Vec::new()
    }
    fn is_connected(&self, id: &str) -> bool {
        id != self.0
    }
    fn ensure_connected(&self, _id: &str) -> Result<(), ContractError> {
        Ok(())
    }
    fn dialect(&self, _id: &str) -> Option<String> {
        None
    }
}

/// 带名字的断连口：拒因要报连接名（用户不该在文案里看到内部 id）
struct NamedDownConnection {
    id: &'static str,
    name: &'static str,
}
impl ConnectionPort for NamedDownConnection {
    fn list(&self) -> Vec<ConnectionInfo> {
        vec![ConnectionInfo {
            id: self.id.to_string(),
            name: self.name.to_string(),
            driver: "postgres".to_string(),
            connected: false,
        }]
    }
    fn is_connected(&self, id: &str) -> bool {
        id != self.id
    }
    fn ensure_connected(&self, _id: &str) -> Result<(), ContractError> {
        Ok(())
    }
    fn dialect(&self, _id: &str) -> Option<String> {
        None
    }
}

struct EmptyMetadata;
impl MetadataPort for EmptyMetadata {
    fn tables(&self, _conn: &str, _schema: Option<&str>) -> Vec<TableInfo> {
        Vec::new()
    }
    fn columns(&self, _conn: &str, _table: &TableInfo) -> Vec<ColumnInfo> {
        Vec::new()
    }
}

struct FakeFile {
    files: HashMap<String, String>,
    reads: Mutex<Vec<String>>,
    /// 写口收到的内容（另存为要断言「写出来的就是编辑器里的当前文本」）
    writes: Mutex<Vec<(String, String)>>,
}

impl FakeFile {
    fn new(files: &[(&str, &str)]) -> Self {
        Self {
            files: files
                .iter()
                .map(|(path, body)| (path.to_string(), body.to_string()))
                .collect(),
            reads: Mutex::new(Vec::new()),
            writes: Mutex::new(Vec::new()),
        }
    }

    fn read_count(&self) -> usize {
        self.reads.lock().map(|reads| reads.len()).unwrap_or(0)
    }

    /// 最后一次写到 `path` 的字节
    fn written(&self, path: &str) -> Option<String> {
        self.writes
            .lock()
            .ok()?
            .iter()
            .rev()
            .find(|(target, _)| target == path)
            .map(|(_, body)| body.clone())
    }
}

impl FilePort for FakeFile {
    fn read(&self, path: &str) -> Result<LoadedText, ContractError> {
        if let Ok(mut reads) = self.reads.lock() {
            reads.push(path.to_string());
        }
        self.files
            .get(path)
            .cloned()
            .map(|text| LoadedText {
                text,
                format: FileFormat::default(),
            })
            .ok_or_else(|| ContractError::new(format!("文件不存在: {path}")))
    }

    fn write(&self, path: &str, text: &str, _format: FileFormat) -> Result<(), ContractError> {
        if let Ok(mut writes) = self.writes.lock() {
            writes.push((path.to_string(), text.to_string()));
        }
        Ok(())
    }

    fn size(&self, path: &str) -> Result<u64, ContractError> {
        self.files
            .get(path)
            .map(|body| body.len() as u64)
            .ok_or_else(|| ContractError::new(format!("文件不存在: {path}")))
    }

    fn exists(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }
}

struct EmptyEnv;
impl EnvPort for EmptyEnv {
    fn list(&self) -> Vec<EnvInfo> {
        Vec::new()
    }
}

struct EmptyKernel;
impl KernelPort for EmptyKernel {
    fn list(&self) -> Vec<KernelInfo> {
        Vec::new()
    }
    fn restart(&self, _id: &str) -> Result<(), ContractError> {
        Err(ContractError::new("没有在运行的内核"))
    }
}

/// 能解析出内核的替身：解析口径（优先级 / ready）归端口，适配器只该拿到一个 `KernelRef`
struct KernelStub;
impl KernelPort for KernelStub {
    fn list(&self) -> Vec<KernelInfo> {
        Vec::new()
    }
    fn restart(&self, _id: &str) -> Result<(), ContractError> {
        Err(ContractError::new("没有在运行的内核"))
    }
    fn resolve(
        &self,
        _source: Option<&ExecTarget>,
        lang: LangId,
    ) -> Result<KernelRef, ContractError> {
        Ok(KernelRef::new(format!("ks:{}", lang.as_str())))
    }
}

struct EmptyHistory;
impl HistoryPort for EmptyHistory {
    fn recent(&self, _limit: usize) -> Vec<HistoryEntry> {
        Vec::new()
    }
    fn record(&self, _entry: HistoryEntry) {}
    fn page(
        &self,
        _query: &editor_model::history::HistoryQuery,
        _limit: usize,
        _offset: usize,
    ) -> Result<Vec<editor_model::history::HistoryItem>, ContractError> {
        Ok(Vec::new())
    }
    fn remove(&self, _id: &str) -> Result<(), ContractError> {
        Ok(())
    }
    fn clear(&self) -> Result<(), ContractError> {
        Ok(())
    }
}

struct FakeProject {
    /// 项目锁用原子位：适配器必须**逐次现读**它，解锁要立刻反映到已打开的文档上
    read_only: Arc<AtomicBool>,
}

impl ProjectPort for FakeProject {
    fn root(&self) -> Option<String> {
        Some("D:/proj".to_string())
    }
    fn read_only(&self) -> bool {
        self.read_only.load(Ordering::SeqCst)
    }
}

// ---------- 伪装文本视图 / 执行服务 ----------

#[derive(Default)]
struct MemText {
    bodies: HashMap<String, String>,
}

impl DocumentText for MemText {
    fn text(&self, id: &DocumentId) -> Option<String> {
        self.bodies.get(id.as_str()).cloned()
    }

    fn set_text(&mut self, id: &DocumentId, text: &str) {
        self.bodies
            .insert(id.as_str().to_string(), text.to_string());
    }
}

#[derive(Default)]
struct FakeExec {
    submitted: Mutex<Vec<ExecRequest>>,
    fail: Option<String>,
}

impl FakeExec {
    fn submitted(&self) -> Vec<ExecRequest> {
        self.submitted
            .lock()
            .map(|requests| requests.clone())
            .unwrap_or_default()
    }
}

impl ExecService for FakeExec {
    fn submit(&self, request: ExecRequest) -> Result<ExecPlan, ContractError> {
        if let Some(reason) = &self.fail {
            return Err(ContractError::new(reason.clone()));
        }
        let backend = request.backend();
        if let Ok(mut requests) = self.submitted.lock() {
            requests.push(request);
        }
        Ok(ExecPlan::new(backend, 0))
    }

    fn cancel(&self, _handle: &ExecHandle) -> bool {
        false
    }

    fn drain(&self) -> Vec<ExecEvent> {
        Vec::new()
    }

    fn is_busy(&self) -> bool {
        false
    }
}

fn ports(read_only: bool, file: Arc<FakeFile>) -> Ports {
    ports_with_lock(Arc::new(AtomicBool::new(read_only)), file)
}

fn ports_with_lock(lock: Arc<AtomicBool>, file: Arc<FakeFile>) -> Ports {
    Builder::new()
        .connection(Arc::new(EmptyConnection))
        .metadata(Arc::new(EmptyMetadata))
        .file(file)
        .env(Arc::new(EmptyEnv))
        .kernel(Arc::new(EmptyKernel))
        .history(Arc::new(EmptyHistory))
        .project(Arc::new(FakeProject { read_only: lock }))
        .build()
        .unwrap_or_else(|missing| panic!("缺端口: {missing:?}"))
}

/// 能解析内核的装配（分析模式的本格执行要它）
fn ports_with_kernel(read_only: bool, file: Arc<FakeFile>) -> Ports {
    Builder::new()
        .connection(Arc::new(EmptyConnection))
        .metadata(Arc::new(EmptyMetadata))
        .file(file)
        .env(Arc::new(EmptyEnv))
        .kernel(Arc::new(KernelStub))
        .history(Arc::new(EmptyHistory))
        .project(Arc::new(FakeProject {
            read_only: Arc::new(AtomicBool::new(read_only)),
        }))
        .build()
        .unwrap_or_else(|missing| panic!("缺端口: {missing:?}"))
}

fn setup(read_only: bool) -> (EditorAdapter, Arc<FakeExec>, MemText, Arc<FakeFile>) {
    let file = Arc::new(FakeFile::new(&[]));
    let exec = Arc::new(FakeExec::default());
    let exec_port: Arc<dyn ExecService> = exec.clone();
    let adapter = EditorAdapter::new(ports(read_only, Arc::clone(&file)), exec_port);
    (adapter, exec, MemText::default(), file)
}

/// 可翻转项目锁的装置：验证"逐次现读"——解锁后同一份文档立刻可编辑
fn setup_lockable(read_only: bool) -> (EditorAdapter, MemText, Arc<FakeFile>, Arc<AtomicBool>) {
    let file = Arc::new(FakeFile::new(&[("D:/proj/orders.sql", "select 1;")]));
    let lock = Arc::new(AtomicBool::new(read_only));
    let exec: Arc<dyn ExecService> = Arc::new(FakeExec::default());
    let adapter = EditorAdapter::new(ports_with_lock(Arc::clone(&lock), Arc::clone(&file)), exec);
    (adapter, MemText::default(), file, lock)
}

fn conn(id: &str) -> ConnRef {
    ConnRef::new(id)
}

// ---------- 写回提交（M7-2） ----------

/// 写回提交与普通重查走同一条闸序，唯一差别必须落在请求的 `atomic` 位上——
/// 这是"失败能回滚"唯一的开关：漏了它，事务链整条是空转。
#[test]
fn run_commit_marks_the_request_atomic_and_run_on_does_not() {
    let (mut adapter, exec, mut text, _) = setup(false);
    let opened = adapter
        .open_document(
            OpenRequest::query("SELECT 1", false).with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect("打开");

    adapter
        .run_on(
            &opened.id,
            ExecTarget::Connection(conn("pg")),
            "SELECT 1",
            editor_model::result::Placement::Replace,
            editor_model::contract::exec::FetchDirective::default(),
        )
        .expect("普通重查");
    adapter
        .run_commit(
            &opened.id,
            ExecTarget::Connection(conn("pg")),
            "INSERT INTO t VALUES (1);",
            editor_model::result::Placement::Replace,
            // K8b-2：写回的绑定语句（这里是显式一条，执行器据此走逐条绑定通道）
            vec![editor_model::contract::exec::BoundStatement {
                sql: "INSERT INTO t VALUES (?)".to_string(),
                params: vec![editor_model::result::CellValue::Int(1)],
            }],
        )
        .expect("写回提交");

    let submitted = exec.submitted();
    assert_eq!(submitted.len(), 2, "两次都应交到编排层");
    assert!(
        !submitted[0].atomic(),
        "普通执行不额外开事务（事务会把用户的显式事务撞掉）"
    );
    assert!(submitted[1].atomic(), "写回提交必须整段一个事务");
}

// ---------- 打开 ----------

#[test]
fn empty_query_reuses_the_same_untitled_document() {
    let (mut adapter, _, mut text, _) = setup(false);
    let first = adapter
        .open_document(
            OpenRequest::query("", false).with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect("第一次打开");
    let second = adapter
        .open_document(
            OpenRequest::query("   ", false).with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect("第二次打开");

    assert_eq!(first.id, second.id);
    assert_eq!(second.how, How::Reused);
    assert_eq!(adapter.store().len(), 1);
    assert_eq!(
        adapter.binding(&first.id).map(|bind| bind.presentation()),
        Some(Presentation::Dock)
    );
}

#[test]
fn query_with_sql_always_opens_a_new_document() {
    let (mut adapter, _, mut text, _) = setup(false);
    let a = adapter
        .open_document(
            OpenRequest::query("SELECT 1", false).with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect("打开 A");
    let b = adapter
        .open_document(
            OpenRequest::query("SELECT 2", false).with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect("打开 B");

    assert_ne!(a.id, b.id);
    assert_eq!(adapter.store().len(), 2);
    assert_eq!(text.text(&a.id).as_deref(), Some("SELECT 1"));
    assert_eq!(text.text(&b.id).as_deref(), Some("SELECT 2"));
}

#[test]
fn different_connection_does_not_reuse() {
    let (mut adapter, _, mut text, _) = setup(false);
    let pg = adapter
        .open_document(
            OpenRequest::query("", false).with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect("pg");
    let duck = adapter
        .open_document(
            OpenRequest::query("", false).with_connection(Some(conn("duck"))),
            &mut text,
        )
        .expect("duck");
    assert_ne!(pg.id, duck.id);
    assert_eq!(adapter.store().len(), 2);
}

#[test]
fn view_data_runs_immediately_through_the_exec_service() {
    let (mut adapter, exec, mut text, _) = setup(false);
    let opened = adapter
        .open_document(
            OpenRequest::query("SELECT * FROM t", true).with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect("查看数据");

    let run = opened.run.clone().expect("run=true 必须马上跑");
    let requests = exec.submitted();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].document(), &opened.id);
    assert_eq!(requests[0].code(), "SELECT * FROM t");
    assert_eq!(requests[0].lang(), SQL);
    assert_eq!(requests[0].target(), &ExecTarget::Connection(conn("pg")));
    assert_eq!(run.handle.document(), &opened.id);
    assert_eq!(run.plan.queued_ahead(), 0);
    assert_eq!(adapter.store().active_id(), Some(&opened.id));
}

#[test]
fn appending_to_an_existing_draft_keeps_the_text() {
    let (mut adapter, _, mut text, _) = setup(false);
    let first = adapter
        .open_document(
            OpenRequest::query("SELECT 1", false).with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect("打开");
    // 复用条件要求内容为空：这份已有内容，所以新开一份（老草稿不被动）
    let second = adapter
        .open_document(
            OpenRequest::query("SELECT 2", false).with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect("再打开");
    assert_ne!(first.id, second.id);
    assert_eq!(text.text(&first.id).as_deref(), Some("SELECT 1"));
    assert_eq!(append_sql("SELECT 1\n", "SELECT 2"), "SELECT 1\nSELECT 2");
    assert_eq!(append_sql("   ", "SELECT 2"), "SELECT 2");
}

#[test]
fn file_open_reads_through_the_file_port_and_skips_the_second_read() {
    let file = Arc::new(FakeFile::new(&[("D:/q/a.sql", "SELECT 1\n")]));
    let exec = Arc::new(FakeExec::default());
    let mut adapter = EditorAdapter::new(ports(false, Arc::clone(&file)), exec);
    let mut text = MemText::default();

    let opened = adapter
        .open_document(OpenRequest::file("D:/q/a.sql"), &mut text)
        .expect("打开文件");
    assert_eq!(text.text(&opened.id).as_deref(), Some("SELECT 1\n"));
    assert_eq!(adapter.spec(&opened.id).map(|spec| spec.lang()), Some(SQL));
    assert_eq!(
        adapter
            .store()
            .get(&opened.id)
            .and_then(|doc| doc.path())
            .map(|path| path.display().to_string()),
        Some("D:/q/a.sql".to_string())
    );

    let again = adapter
        .open_document(OpenRequest::file("D:/q/a.sql"), &mut text)
        .expect("再打开同一路径");
    assert_eq!(again.id, opened.id);
    assert_eq!(again.how, How::AlreadyOpen);
    assert_eq!(file.read_count(), 1);
}

#[test]
fn file_open_with_a_connection_binds_it_and_puts_results_in_the_dock() {
    let file = Arc::new(FakeFile::new(&[("D:/q/a.sql", "SELECT 1\n")]));
    let exec = Arc::new(FakeExec::default());
    let mut adapter = EditorAdapter::new(ports(false, Arc::clone(&file)), exec);
    let mut text = MemText::default();

    let opened = adapter
        .open_document(
            OpenRequest::file("D:/q/a.sql").with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect("打开文件");

    let bind = adapter.binding(&opened.id).expect("带连接打开应有会话绑定");
    assert!(
        matches!(bind.exec(), Some(ExecTarget::Connection(c)) if c.as_str() == "pg"),
        "连接必须落到会话绑定上：{:?}",
        bind.exec()
    );
    assert_eq!(
        bind.presentation(),
        Presentation::Dock,
        "SQL 文件结果进底部 dock"
    );
    assert!(bind.is_runnable(), "绑了连接就不再是只读文档");
}

#[test]
fn file_open_without_a_connection_stays_read_only() {
    let file = Arc::new(FakeFile::new(&[("D:/q/b.sql", "SELECT 2\n")]));
    let exec = Arc::new(FakeExec::default());
    let mut adapter = EditorAdapter::new(ports(false, Arc::clone(&file)), exec);
    let mut text = MemText::default();

    let opened = adapter
        .open_document(OpenRequest::file("D:/q/b.sql"), &mut text)
        .expect("打开文件");

    let bind = adapter.binding(&opened.id).expect("文件文档也要有绑定");
    assert!(bind.exec().is_none(), "不带连接 = 不出现执行控件");
    assert!(!bind.is_runnable());
}

#[test]
fn unknown_extension_falls_back_to_plain_not_sql() {
    let file = Arc::new(FakeFile::new(&[("D:/q/notes.md", "# t\n")]));
    let mut adapter = EditorAdapter::new(ports(false, file), Arc::new(FakeExec::default()));
    let mut text = MemText::default();
    let opened = adapter
        .open_document(OpenRequest::file("D:/notes.md"), &mut text)
        .err();
    assert!(opened.is_some(), "不存在的路径必须报错，不许静默降级");
    let opened = adapter
        .open_document(OpenRequest::file("D:/q/notes.md"), &mut text)
        .expect("markdown");
    assert_eq!(
        adapter.spec(&opened.id).map(|spec| spec.lang()),
        Some(MARKDOWN)
    );
}

// ---------- 全跑门控 ----------

#[test]
fn run_all_refuses_a_document_without_executor() {
    let (mut adapter, exec, mut text, _) = setup(false);
    let opened = adapter
        .open_document(OpenRequest::untitled(SQL_PRESET), &mut text)
        .expect("新建 SQL");
    assert_eq!(
        adapter.run_all(&opened.id, &text),
        Err(RunError::NotRunnable)
    );
    assert!(exec.submitted().is_empty());
}

#[test]
fn run_all_refuses_empty_text_and_unknown_documents() {
    let (mut adapter, exec, mut text, _) = setup(false);
    let opened = adapter
        .open_document(
            OpenRequest::query("", false).with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect("打开");
    assert_eq!(adapter.run_all(&opened.id, &text), Err(RunError::Empty));

    let unknown = DocumentId::new("nope");
    assert_eq!(
        adapter.run_all(&unknown, &text),
        Err(RunError::Unknown(unknown))
    );
    assert!(exec.submitted().is_empty());
}

#[test]
fn run_all_refuses_when_the_project_is_read_only() {
    let (mut adapter, exec, mut text, _) = setup(true);
    let error = adapter
        .open_document(
            OpenRequest::query("SELECT 1", true).with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect_err("只读项目不许执行");
    match error {
        OpenError::Run(RunError::ReadOnly) => {}
        other => panic!("期望 ReadOnly，实得 {other:?}"),
    }
    assert!(exec.submitted().is_empty());
}

#[test]
fn run_all_refuses_cells_documents() {
    let (mut adapter, _, mut text, _) = setup(false);
    let opened = adapter
        .open_document(
            OpenRequest::untitled(editor_model::spec::preset::ANALYSIS),
            &mut text,
        )
        .expect("新建分析");
    assert_eq!(adapter.run_all(&opened.id, &text), Err(RunError::NotSingle));
}

#[test]
fn submit_failure_is_reported_with_the_orchestrator_reason() {
    let file = Arc::new(FakeFile::new(&[]));
    let exec = FakeExec {
        fail: Some("同一条 run-1 已经在执行或排队".to_string()),
        ..Default::default()
    };
    let mut adapter = EditorAdapter::new(ports(false, file), Arc::new(exec));
    let mut text = MemText::default();
    let opened = adapter
        .open_document(
            OpenRequest::query("SELECT 1", false).with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect("打开");
    assert_eq!(
        adapter.run_all(&opened.id, &text),
        Err(RunError::Submit(
            "同一条 run-1 已经在执行或排队".to_string()
        ))
    );
}

#[test]
fn disconnected_connection_is_refused_before_submit() {
    let file = Arc::new(FakeFile::new(&[]));
    let exec = Arc::new(FakeExec::default());
    let exec_port: Arc<dyn ExecService> = exec.clone();
    let mut ports = ports(false, file);
    ports.connection = Arc::new(DownConnection("pg"));
    let mut adapter = EditorAdapter::new(ports, exec_port);
    let mut text = MemText::default();
    let opened = adapter
        .open_document(
            OpenRequest::query("SELECT 1", false).with_connection(Some(conn("pg"))),
            &mut text,
        )
        .expect("打开");
    assert_eq!(
        adapter.run_all(&opened.id, &text),
        Err(RunError::NotConnected("pg".to_string()))
    );
    assert!(exec.submitted().is_empty(), "未连接不该进队列");
}

/// 拒因要说连接名，不是连接 id：`P_conn_xxx` 这种内部键不该出现在用户读到的句子里
#[test]
fn not_connected_refusal_speaks_the_connection_name() {
    let file = Arc::new(FakeFile::new(&[]));
    let exec = Arc::new(FakeExec::default());
    let exec_port: Arc<dyn ExecService> = exec.clone();
    let mut ports = ports(false, file);
    ports.connection = Arc::new(NamedDownConnection {
        id: "c-sales",
        name: "销售库",
    });
    let mut adapter = EditorAdapter::new(ports, exec_port);
    let mut text = MemText::default();
    let opened = adapter
        .open_document(
            OpenRequest::query("SELECT 1", false).with_connection(Some(conn("c-sales"))),
            &mut text,
        )
        .expect("打开");
    let error = adapter.run_all(&opened.id, &text).unwrap_err();
    assert_eq!(error, RunError::NotConnected("销售库".to_string()));
    let shown = error.to_string();
    assert!(shown.contains("销售库"), "文案要点名连接：{shown}");
    assert!(!shown.contains("c-sales"), "文案不该漏内部 id：{shown}");
}

// ---------- 聚焦 / 出示 / 关闭 ----------

#[test]
fn focus_and_reveal_move_the_activation_and_describe_the_document() {
    let (mut adapter, _, mut text, _) = setup(false);
    let a = adapter
        .open_document(OpenRequest::untitled(GENERAL), &mut text)
        .expect("通用");
    let b = adapter
        .open_document(OpenRequest::untitled(SQL_PRESET), &mut text)
        .expect("SQL");
    assert_eq!(adapter.store().active_id(), Some(&b.id));

    adapter.focus(&a.id).expect("聚焦 A");
    assert_eq!(adapter.store().active_id(), Some(&a.id));

    let reveal = adapter.reveal_document(&b.id).expect("出示 B");
    assert_eq!(reveal.id, b.id);
    assert_eq!(reveal.title, "未命名.sql");
    assert_eq!(reveal.path, None);
    assert_eq!(adapter.store().active_id(), Some(&b.id));

    let unknown = DocumentId::new("ghost");
    assert!(adapter.focus(&unknown).is_err());
    assert!(adapter.reveal_document(&unknown).is_err());
}

#[test]
fn closing_a_document_drops_its_view_and_moves_the_activation() {
    let (mut adapter, _, mut text, _) = setup(false);
    let a = adapter
        .open_document(OpenRequest::untitled(GENERAL), &mut text)
        .expect("通用");
    let b = adapter
        .open_document(OpenRequest::untitled(SQL_PRESET), &mut text)
        .expect("SQL");

    let removed = adapter.close_document(&b.id).expect("关闭 B");
    assert_eq!(removed.id(), &b.id);
    assert!(adapter.binding(&b.id).is_none());
    assert_eq!(adapter.store().len(), 1);
    assert_eq!(adapter.store().active_id(), Some(&a.id));
}

#[test]
fn store_is_the_single_owner_of_identity() {
    let (mut adapter, _, mut text, _) = setup(false);
    let opened = adapter
        .open_document(OpenRequest::untitled(GENERAL), &mut text)
        .expect("通用");
    let store: &DocumentStore = adapter.store();
    assert!(store.contains(&opened.id));
    assert_eq!(store.docs().len(), 1);
}

// ---------- 另存为 ----------

#[test]
fn save_as_writes_the_current_text_and_renames_the_tab() {
    let (mut adapter, _, mut text, file) = setup(false);
    let opened = adapter
        .open_document(OpenRequest::untitled(GENERAL), &mut text)
        .expect("通用");
    text.set_text(&opened.id, "hello 另存为");
    let target = PathBuf::from(r"C:\tmp\notes.md");

    adapter
        .save_as(
            &opened.id,
            target.clone(),
            &text.text(&opened.id).unwrap_or_default(),
        )
        .expect("另存为");

    // 写出来的就是编辑器里的当前文本（不是打开时的旧内容）
    assert_eq!(
        file.written(&target.display().to_string()).as_deref(),
        Some("hello 另存为")
    );
    // 标题 / 路径跟着换，身份不变
    assert_eq!(adapter.title(&opened.id).as_deref(), Some("notes.md"));
    let doc = adapter.store().get(&opened.id).expect("文档还在");
    assert_eq!(
        doc.path().map(|path| path.as_path()),
        Some(target.as_path())
    );
    assert!(!doc.is_dirty(), "存过就不该再是脏的");
    // 扩展名变了，高亮规格跟着换（.md → markdown）
    assert_eq!(
        adapter.spec(&opened.id).map(|spec| spec.lang()),
        Some(MARKDOWN)
    );
}

#[test]
fn save_as_refuses_a_read_only_document_and_writes_nothing() {
    let file = Arc::new(FakeFile::new(&[("D:/proj/archive.sql", "select 1;")]));
    let exec = Arc::new(FakeExec::default());
    let exec_port: Arc<dyn ExecService> = exec;
    let mut adapter = EditorAdapter::new(ports(false, Arc::clone(&file)), exec_port);
    let mut text = MemText::default();
    let opened = adapter
        .open_document(
            OpenRequest::file("D:/proj/archive.sql").read_only(true),
            &mut text,
        )
        .expect("只读打开");

    let target = PathBuf::from(r"C:\tmp\copy.sql");
    match adapter.save_as(&opened.id, target.clone(), "select 1;") {
        Err(SaveError::ReadOnly) => {}
        other => panic!("只读文档另存为必须被拒: {other:?}"),
    }
    assert!(
        file.written(&target.display().to_string()).is_none(),
        "被拒就不许落盘"
    );
    assert_eq!(adapter.title(&opened.id).as_deref(), Some("archive.sql"));
}

#[test]
fn project_lock_reaches_an_already_open_document() {
    // 旧口径把连接只读折进项目锁、又在打开时折进文档只读位；折进去之后项目解锁
    // 无法如实还原。这里钉住"四维独立 + 逐次现读"。
    let (mut adapter, mut text, _, lock) = setup_lockable(false);
    let opened = adapter
        .open_document(OpenRequest::file("D:/proj/orders.sql"), &mut text)
        .expect("打开");
    assert!(adapter.lock(&opened.id).can_edit(), "项目未锁时可编辑");
    assert!(!adapter.read_only(&opened.id));

    lock.store(true, Ordering::SeqCst);
    assert_eq!(
        adapter.lock(&opened.id).first(),
        Some(LockCause::Project),
        "项目锁要立刻反映到已打开的文档上"
    );
    assert!(adapter.read_only(&opened.id), "布尔口径也要跟着变");

    lock.store(false, Ordering::SeqCst);
    assert!(
        adapter.lock(&opened.id).can_edit(),
        "解锁后同一份文档立刻可编辑（锁是现读的，不是打开时拍的快照）"
    );
}

#[test]
fn project_lock_blocks_save_and_writes_nothing() {
    let (mut adapter, mut text, file, lock) = setup_lockable(false);
    let opened = adapter
        .open_document(OpenRequest::file("D:/proj/orders.sql"), &mut text)
        .expect("打开");

    lock.store(true, Ordering::SeqCst);
    match adapter.save(&opened.id, "select 1;") {
        Err(SaveError::ReadOnly) => {}
        other => panic!("项目只读时必须拒绝保存: {other:?}"),
    }
    assert!(
        file.written("D:/proj/orders.sql").is_none(),
        "被项目锁拒掉就不许写盘"
    );

    // 另存为同一条闸：换落点也不能绕过项目锁
    let target = PathBuf::from(r"C:\tmp\copy.sql");
    match adapter.save_as(&opened.id, target.clone(), "select 1;") {
        Err(SaveError::ReadOnly) => {}
        other => panic!("项目只读时另存为也必须被拒: {other:?}"),
    }
    assert!(file.written(&target.display().to_string()).is_none());
}

// ---------- 分析模式：本格提交（刀 D-2） ----------

/// 两格：SQL（没绑连接）+ Python
const NOTE: &str = "# %% [sql] 取数\nSELECT 1;\n# %% [python]\nprint(2)\n";

fn analysis_setup(read_only: bool) -> (EditorAdapter, Arc<FakeExec>, MemText, DocumentId) {
    let file = Arc::new(FakeFile::new(&[]));
    let exec = Arc::new(FakeExec::default());
    let exec_port: Arc<dyn ExecService> = exec.clone();
    let mut adapter =
        EditorAdapter::new(ports_with_kernel(read_only, Arc::clone(&file)), exec_port);
    let mut text = MemText::default();
    let opened = adapter
        .open_document(OpenRequest::untitled(ANALYSIS), &mut text)
        .expect("打开分析模式文档");
    (adapter, exec, text, opened.id)
}

/// 本格提交：句柄带格号与序号；正文只取格体（不含分隔行）；语言 / 目标按格翻译。
#[test]
fn run_cell_submits_the_cell_under_the_cursor_with_a_cell_handle() {
    let (mut adapter, exec, _text, id) = analysis_setup(false);

    let cursor = NOTE.find("print(2)").expect("第二格");
    let (index, _) = rds_app::editor_run::cell_at(NOTE, cursor).expect("落在第二格");
    assert_eq!(index, 1);

    let outcome = adapter.run_cell(&id, NOTE, index).expect("提交成功");
    assert!(
        outcome.handle.key().starts_with("cell-1-"),
        "句柄要带格号与序号: {}",
        outcome.handle.key()
    );

    let submitted = exec.submitted();
    assert_eq!(submitted.len(), 1);
    let request = &submitted[0];
    assert_eq!(
        request.code(),
        "print(2)\n",
        "提交的是格体，不含 `# %%` 分隔行"
    );
    assert_eq!(request.lang().as_str(), "python");
    assert_eq!(
        request.target().label(),
        "内核 ks:python",
        "内核由端口解析，适配器不认识注册表"
    );
    assert_eq!(
        request.placement(),
        Placement::NewSet,
        "分析 / 笔记本格执行固定新结果集，不随 SQL 主执行的 Replace 默认"
    );
}

/// 四类拒绝各有各的理由，且一条都不许进队列。
#[test]
fn run_cell_refuses_what_it_cannot_run_and_never_queues_it() {
    let (mut adapter, exec, _text, id) = analysis_setup(false);

    match adapter.run_cell(&id, "# %% [markdown] 说明\n文字\n", 0) {
        Err(RunError::CellLanguage { index: 0, .. }) => {}
        other => panic!("markdown 说明格必须被拒: {other:?}"),
    }

    match adapter.run_cell(&id, NOTE, 0) {
        Err(RunError::CellSqlWithoutConnection(0)) => {}
        other => panic!("SQL 格没绑连接必须明说: {other:?}"),
    }

    match adapter.run_cell(&id, NOTE, 9) {
        Err(RunError::CellMissing(9)) => {}
        other => panic!("越界格号必须被拒: {other:?}"),
    }

    match adapter.run_cell(&id, "# %% [python]\n   \n", 0) {
        Err(RunError::CellEmpty(0)) => {}
        other => panic!("空格子不该派发: {other:?}"),
    }

    assert!(exec.submitted().is_empty(), "被拒的一条都不许交给编排层");
}

/// 形态互斥：单文档没有格（`NotCells`），分析文档不走语句口径（`NotSingle`）。
#[test]
fn cell_and_statement_paths_refuse_each_others_shape() {
    let (mut adapter, _exec, mut text, cells_id) = analysis_setup(false);
    match adapter.run_with(&cells_id, "SELECT 1", Placement::NewSet) {
        Err(RunError::NotSingle) => {}
        other => panic!("分析文档不许走语句执行: {other:?}"),
    }

    let opened = adapter
        .open_document(OpenRequest::query("SELECT 1", false), &mut text)
        .expect("打开单文档");
    match adapter.run_cell(&opened.id, "SELECT 1", 0) {
        Err(RunError::NotCells) => {}
        other => panic!("单文档没有格: {other:?}"),
    }
}

/// 项目只读是同一把锁：格执行不能绕开它。
#[test]
fn run_cell_honours_the_project_lock() {
    let (mut adapter, exec, _text, id) = analysis_setup(true);
    match adapter.run_cell(&id, NOTE, 1) {
        Err(RunError::ReadOnly) => {}
        other => panic!("项目只读时格执行必须被拒: {other:?}"),
    }
    assert!(exec.submitted().is_empty());
}

// ---------- 真库一条（任务板 #13 第二刀） ----------

/// 编辑器入口（`run` → `run_on` 的整条闸序）对着**真** DuckDB 连接跑一条真 SQL：
/// 适配器受理、编排层回执里是一张 1 行 1 列的表。
///
/// 与 `editor_real_duckdb.rs` 的分工：那边从 `assemble_exec` 起、绕开适配器；
/// 这边从 `EditorAdapter::run` 起，验的是"文档绑真连接 → 过闸 → 真库 → 真回执"。
/// 端口只有连接就绪是假口径（`EmptyConnection` 一律报就绪，与其余用例同源），
/// 执行面露 `WorkbenchSqlGateway` + 引擎 + DuckDb 驱动，全是生产实现。
#[test]
fn a_document_bound_to_a_real_duckdb_connection_gets_a_real_table_back() {
    // 内置驱动（含 DuckDbDriverFactory）先注册，否则引擎 `resolve_with_report` 报 DriverNotFound。
    engine::driver::AutoDriverRegistrar::auto_register();

    let runtime = tokio::runtime::Runtime::new().expect("测试 runtime");
    let conn_id = runtime.block_on(async {
        let mut config = engine::driver::DriverConnectionConfig::new("duckdb");
        config.name = Some("editor_adapter 真库".to_string());
        // `:memory:`：不与其它测试抢同一个 DuckDB 文件句柄（Windows 上同文件同进程只允许 1 个）
        config.database = Some(":memory:".to_string());
        engine::connection_manager::get_connection_manager()
            .create_connection_with_registry(config)
            .await
            .expect("建 DuckDB 连接")
            .0
    });
    drop(runtime);

    let file = Arc::new(FakeFile::new(&[]));
    let exec = assemble_exec(
        Arc::new(WorkbenchSqlGateway::new().expect("SQL 网关")),
        editor_model::channel::ExecChannel::Source,
        60_000,
    )
    .expect("装配执行面");
    let service = exec.service();
    let mut adapter = EditorAdapter::new(ports(false, Arc::clone(&file)), Arc::clone(&service));
    let mut text = MemText::default();

    let opened = adapter
        .open_document(
            OpenRequest::query("select 1;", false).with_connection(Some(conn(&conn_id))),
            &mut text,
        )
        .expect("打开查询文档");

    // 【K11b-1】之后执行器按「文档 id = 会话 id」取该会话独占的连接，会话没登记
    // 就直接报 `[CONN_NO_ACTIVE]`。生产由工作台开 tab 时调 `open_session`
    // （`workbench/src/view/lifecycle.rs`），测试得自己补这一步——本用例此前漏了，
    // 一直红着（与写回参数绑定无关，K8b-2 期间用 stash 回退确认过）。
    engine::connection_manager::get_connection_manager().open_session(&conn_id, opened.id.as_str());

    adapter
        .run(&opened.id, "select 1;")
        .expect("真连接下的整篇执行必须被受理，不许被闸拒");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut table = None;
    while table.is_none() {
        for event in service.drain() {
            let ExecEvent::Finished { envelope } = event else {
                continue;
            };
            match envelope.into_outcome() {
                Outcome::Table(data) => table = Some(data),
                other => panic!("真库执行应回表格，实际 {other:?}"),
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "20 秒内没有收到真库回执"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    let table = table.expect("已收到表格");
    assert_eq!(table.row_count(), 1, "select 1 应回 1 行：{table:?}");
    assert_eq!(table.columns().len(), 1, "select 1 应回 1 列：{table:?}");
    assert_eq!(
        table.rows()[0].first().map(|cell| cell.as_text()),
        Some("1".to_string()),
        "单元格应是 1：{table:?}"
    );
}
