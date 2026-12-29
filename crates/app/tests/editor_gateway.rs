// 责任: M5-3b-2 接缝实现的断言——工作台侧 `EditorGateway` 的八个方法在真实 `EditorAdapter`
// 之上是否成立：钥匙映射、文档清单、活动切换、查询复用、文件只读位、追加、关闭回执。
//
// 范围说明：这里只断言"接缝方法给对了东西"，不做绘制断言（面板能不能画由 M5-3a 的
// `panel_view.rs` 负责；真实 tab 挂到 dock 是 b3 的事）。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use editor_model::contract::ContractError;
use editor_model::contract::exec::{ExecEvent, ExecHandle, ExecPlan, ExecRequest, ExecService};
use editor_model::contract::svc::{
    ColumnInfo, ConnectionInfo, ConnectionPort, DocSnapshot, EnvInfo, EnvPort, FilePort,
    HistoryEntry, HistoryPort, KernelInfo, KernelPort, LoadedText, MetaPort, MetadataPort,
    ProjectPort, TableInfo,
};
use editor_model::doc::FileFormat;
use editor_model::ids::DocumentId;
use editor_model::limits::{HUGE_FILE_BYTES, LARGE_FILE_BYTES};
use editor_model::meta::types::{
    BindingIntent, ConnFingerprint, ConnIdentity, CursorSpot, DocMeta, LocalDocState,
};
use editor_model::session::ExecTarget;
use editor_model::spec::Shape;
use editor_model::spec::mode::Mode;
use gpui_kit::component::Root;
use gpui_kit::{AppContext as _, Context, IntoElement, Render, TestAppContext, Window};
use workbench::editor_seam::{DocKey, DocPreset, DocTier, EditorGateway, EditorSignal};

use rds_app::editor_adapter::EditorAdapter;
use rds_app::editor_gateway::AppEditorGateway;
use rds_app::editor_wiring::{Builder, Ports};

// ---------- 伪装端口（只覆盖接缝走到的那几处：连接已通、文件可读、项目可写） ----------

struct Connected;

impl ConnectionPort for Connected {
    fn list(&self) -> Vec<ConnectionInfo> {
        vec![ConnectionInfo {
            id: "c1".to_string(),
            name: "本地".to_string(),
            driver: "duckdb".to_string(),
            connected: true,
        }]
    }
    fn is_connected(&self, id: &str) -> bool {
        id == "c1"
    }
    fn ensure_connected(&self, id: &str) -> Result<(), ContractError> {
        if id == "c1" {
            Ok(())
        } else {
            Err(ContractError::new("没有这条连接"))
        }
    }
    fn dialect(&self, _id: &str) -> Option<String> {
        Some("duckdb".to_string())
    }
    /// 刀 4 的指纹重连要读它：固定一份身份（端点摘要 / 库名），供便携层 `binding` 对上
    fn identity(&self, id: &str) -> Option<ConnIdentity> {
        (id == "c1").then(|| ConnIdentity {
            id: "c1".to_string(),
            label: "本地".to_string(),
            dialect: "duckdb".to_string(),
            endpoint_digest: "digest-c1".to_string(),
            database: Some("sales".to_string()),
        })
    }
}

/// 离线连接口：`ensure_connected` 把它变成已连，并记下被问过哪些 id。
///
/// 存在的理由：`Connected` 一开始就是通的，`ensure_connected` 永远不会被调到，
/// 「打开文档顺手建连」这条行为只有离线态才看得见（导航入口只传 id、不建连）。
struct OfflineConn {
    id: &'static str,
    name: &'static str,
    connected: Cell<bool>,
    ensured: RefCell<Vec<String>>,
}

impl OfflineConn {
    fn new(id: &'static str, name: &'static str) -> Self {
        Self {
            id,
            name,
            connected: Cell::new(false),
            ensured: RefCell::new(Vec::new()),
        }
    }
}

impl ConnectionPort for OfflineConn {
    fn list(&self) -> Vec<ConnectionInfo> {
        vec![ConnectionInfo {
            id: self.id.to_string(),
            name: self.name.to_string(),
            driver: "duckdb".to_string(),
            connected: self.connected.get(),
        }]
    }
    fn is_connected(&self, id: &str) -> bool {
        id == self.id && self.connected.get()
    }
    fn ensure_connected(&self, id: &str) -> Result<(), ContractError> {
        self.ensured.borrow_mut().push(id.to_string());
        if id == self.id {
            self.connected.set(true);
            Ok(())
        } else {
            Err(ContractError::new("没有这条连接"))
        }
    }
    fn dialect(&self, _id: &str) -> Option<String> {
        Some("duckdb".to_string())
    }
}

/// 方言可配置的连接口：执行计划用例要证明「duckdb 加前缀、mssql 明确拒绝」两条都是真行为
struct DialectPort(&'static str);
impl ConnectionPort for DialectPort {
    fn list(&self) -> Vec<ConnectionInfo> {
        vec![ConnectionInfo {
            id: "c1".to_string(),
            name: "本地".to_string(),
            driver: self.0.to_string(),
            connected: true,
        }]
    }
    fn is_connected(&self, id: &str) -> bool {
        id == "c1"
    }
    fn ensure_connected(&self, id: &str) -> Result<(), ContractError> {
        if id == "c1" {
            Ok(())
        } else {
            Err(ContractError::new("没有这条连接"))
        }
    }
    fn dialect(&self, _id: &str) -> Option<String> {
        Some(self.0.to_string())
    }
}

/// 事务可观测的连接口（刀 9）：`begin/commit` 记调用、`in_transaction` 跟着翻。
///
/// 与 `Connected` 分开而不是改它：其余用例只关心"连接已通"，多一个可变状态会让
/// 那些断言（尤其批量执行互相独立）多一层无关变量。
struct TxnPort {
    open: Cell<bool>,
    calls: RefCell<Vec<&'static str>>,
}

impl TxnPort {
    fn new() -> Self {
        Self {
            open: Cell::new(false),
            calls: RefCell::new(Vec::new()),
        }
    }
}

impl ConnectionPort for TxnPort {
    fn list(&self) -> Vec<ConnectionInfo> {
        vec![ConnectionInfo {
            id: "c1".to_string(),
            name: "本地".to_string(),
            driver: "duckdb".to_string(),
            connected: true,
        }]
    }
    fn is_connected(&self, id: &str) -> bool {
        id == "c1"
    }
    fn ensure_connected(&self, id: &str) -> Result<(), ContractError> {
        if id == "c1" {
            Ok(())
        } else {
            Err(ContractError::new("没有这条连接"))
        }
    }
    fn dialect(&self, _id: &str) -> Option<String> {
        Some("duckdb".to_string())
    }
    fn in_transaction(&self, _session: &str) -> bool {
        self.open.get()
    }
    fn begin_transaction(&self, _session: &str, _conn: &str) -> Result<(), ContractError> {
        self.open.set(true);
        self.calls.borrow_mut().push("begin");
        Ok(())
    }
    fn commit_transaction(&self, _session: &str, _conn: &str) -> Result<(), ContractError> {
        self.open.set(false);
        self.calls.borrow_mut().push("commit");
        Ok(())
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
    /// 磁盘上的内容（`Mutex`：重载用例要在打开之后模拟"别的程序改了这个文件"）
    files: Mutex<HashMap<String, String>>,
    /// 写口收到的内容（另存为要断言「写出来的就是编辑器里的当前文本」）
    writes: Mutex<Vec<(String, String)>>,
    /// 写口收到的格式（`Save with Encoding` 要断言"落盘时用的是所选编码"）
    write_formats: Mutex<Vec<(String, FileFormat)>>,
    /// 声明的文件大小（档位用例：真造 50 MiB 文本没有意义，`size()` 在真端口里本来就
    /// 是独立于 `read()` 的 `fs::metadata`，替身也要能独立声明）
    sizes: Mutex<HashMap<String, u64>>,
    /// 读口收到的路径（"超大文件不读盘"要的是**没读过**的证据，不是内容为空）
    reads: Mutex<Vec<String>>,
}

impl FakeFile {
    fn new(files: &[(&str, &str)]) -> Self {
        Self {
            files: Mutex::new(
                files
                    .iter()
                    .map(|(path, body)| (path.to_string(), body.to_string()))
                    .collect(),
            ),
            writes: Mutex::new(Vec::new()),
            write_formats: Mutex::new(Vec::new()),
            sizes: Mutex::new(HashMap::new()),
            reads: Mutex::new(Vec::new()),
        }
    }

    /// 只声明大小、仍保留小内容（档位用例不必造 50 MiB 真文本）
    fn with_size(self, path: &str, bytes: u64) -> Self {
        if let Ok(mut sizes) = self.sizes.lock() {
            sizes.insert(path.to_string(), bytes);
        }
        self
    }

    fn was_read(&self, path: &str) -> bool {
        self.reads
            .lock()
            .map(|reads| reads.iter().any(|target| target == path))
            .unwrap_or(false)
    }

    /// 模拟"文件在磁盘上被外部改了"（端口没有"外部改动"事件，重载只能靠直接换盘上内容来钉）
    fn put(&self, path: &str, body: &str) {
        if let Ok(mut files) = self.files.lock() {
            files.insert(path.to_string(), body.to_string());
        }
    }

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
            .lock()
            .ok()
            .and_then(|files| files.get(path).cloned())
            .map(|text| LoadedText {
                text,
                format: FileFormat::default(),
            })
            .ok_or_else(|| ContractError::new(format!("文件不存在: {path}")))
    }
    fn write(&self, path: &str, text: &str, format: FileFormat) -> Result<(), ContractError> {
        if let Ok(mut writes) = self.writes.lock() {
            writes.push((path.to_string(), text.to_string()));
        }
        if let Ok(mut formats) = self.write_formats.lock() {
            formats.push((path.to_string(), format));
        }
        Ok(())
    }
    fn size(&self, path: &str) -> Result<u64, ContractError> {
        if let Ok(sizes) = self.sizes.lock()
            && let Some(bytes) = sizes.get(path)
        {
            return Ok(*bytes);
        }
        self.files
            .lock()
            .ok()
            .and_then(|files| files.get(path).map(|body| body.len() as u64))
            .ok_or_else(|| ContractError::new(format!("文件不存在: {path}")))
    }
    fn exists(&self, path: &str) -> bool {
        self.files
            .lock()
            .map(|files| files.contains_key(path))
            .unwrap_or(false)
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

/// 能解析出内核的端口（逐格执行 / 「全部运行」的用例专用）
///
/// 真实实现在宿主侧按注册表挑（`resolve_kernel`）；这里只回答"这一格用 k-<lang>"——
/// 要钉的是排程链，不是挑核策略（那条在 `editor_services::kernel` 自己的用例里）。
struct ResolvingKernel;

impl KernelPort for ResolvingKernel {
    fn list(&self) -> Vec<KernelInfo> {
        Vec::new()
    }
    fn restart(&self, _id: &str) -> Result<(), ContractError> {
        Err(ContractError::new("没有在运行的内核"))
    }
    fn resolve(
        &self,
        _source: Option<&ExecTarget>,
        lang: editor_model::ids::LangId,
    ) -> Result<editor_model::ids::KernelRef, ContractError> {
        Ok(editor_model::ids::KernelRef::new(format!(
            "k-{}",
            lang.as_str()
        )))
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

struct WritableProject;

impl ProjectPort for WritableProject {
    fn root(&self) -> Option<String> {
        Some("D:/proj".to_string())
    }
    fn read_only(&self) -> bool {
        false
    }
}

/// 可切换锁的项目口：模拟"文档打开之后项目被锁上 / 又被解锁"（`project_ui.read_only` 的两种变化）
struct LockableProject(Arc<AtomicBool>);

impl ProjectPort for LockableProject {
    fn root(&self) -> Option<String> {
        Some("D:/proj".to_string())
    }
    fn read_only(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// 文档元数据口：只记下"本机层 / 便携层被写了什么"，读给的快照由夹具按需指定
#[derive(Default)]
struct FakeMeta {
    saved: Mutex<Vec<(String, LocalDocState)>>,
    /// 便携层写的每一份（刀 3：语言落盘要断言）
    docs: Mutex<Vec<(String, DocMeta)>>,
    /// `snapshot` 返回的便携层（默认空；"按元数据覆盖语言"的用例往里塞 `language`）
    portable: Mutex<DocMeta>,
    /// `snapshot` 返回的本机层（默认空；折叠态恢复的用例往里塞 `view.folds`）
    local: Mutex<LocalDocState>,
}

impl MetaPort for FakeMeta {
    fn snapshot(&self, _path: &str) -> Result<DocSnapshot, ContractError> {
        let portable = self
            .portable
            .lock()
            .map(|meta| meta.clone())
            .unwrap_or_default();
        let local = self
            .local
            .lock()
            .map(|state| state.clone())
            .unwrap_or_default();
        Ok(DocSnapshot { portable, local })
    }
    fn save_doc(&self, path: &str, meta: &DocMeta) -> Result<(), ContractError> {
        if let Ok(mut docs) = self.docs.lock() {
            docs.push((path.to_string(), meta.clone()));
        }
        Ok(())
    }
    fn save_local(&self, path: &str, state: &LocalDocState) -> Result<(), ContractError> {
        if let Ok(mut saved) = self.saved.lock() {
            saved.push((path.to_string(), state.clone()));
        }
        Ok(())
    }
}

#[derive(Default)]
struct FakeExec {
    submitted: Mutex<Vec<ExecRequest>>,
    /// 预排的回执（`drain` 一次取走）：逐格排程的用例要自己决定"这一格跑完了没有、成没成"
    events: Mutex<Vec<ExecEvent>>,
    /// 收到的中断请求（刀 D-6）：`(文档, 句柄)`
    cancelled: Mutex<Vec<(String, String)>>,
}

impl FakeExec {
    /// 给刚提交的那一条补一个终态信封（模拟"这一步跑完了"）
    fn finish(&self, request: &ExecRequest, outcome: editor_model::result::Outcome) {
        let envelope = editor_model::result::Envelope::new(
            request.document().as_str(),
            request.handle(),
            Some(1),
            outcome,
        )
        .with_meta(editor_model::result::ExecMeta::default());
        if let Ok(mut events) = self.events.lock() {
            events.push(ExecEvent::Finished { envelope });
        }
    }
}

impl ExecService for FakeExec {
    fn submit(&self, request: ExecRequest) -> Result<ExecPlan, ContractError> {
        let backend = request.backend();
        if let Ok(mut submitted) = self.submitted.lock() {
            submitted.push(request);
        }
        Ok(ExecPlan::new(backend, 0))
    }
    fn cancel(&self, handle: &ExecHandle) -> bool {
        // 受理（真后端分三种：排队中撤出 / 在跑交后端 / 不受理）；本夹具一律受理，
        // "不受理"那条路用"没有在飞的句柄"走（网关根本不发请求）
        if let Ok(mut cancelled) = self.cancelled.lock() {
            cancelled.push((
                handle.document().as_str().to_string(),
                handle.key().to_string(),
            ));
        }
        true
    }
    fn drain(&self) -> Vec<ExecEvent> {
        self.events
            .lock()
            .map(|mut events| std::mem::take(&mut *events))
            .unwrap_or_default()
    }
    fn is_busy(&self) -> bool {
        false
    }
}

fn adapter_with_file(exec: Arc<FakeExec>, file: Arc<FakeFile>) -> EditorAdapter {
    let ports: Ports = Builder::new()
        .connection(Arc::new(Connected))
        .metadata(Arc::new(EmptyMetadata))
        .file(file)
        .env(Arc::new(EmptyEnv))
        .kernel(Arc::new(EmptyKernel))
        .history(Arc::new(EmptyHistory))
        .project(Arc::new(WritableProject))
        .build()
        .unwrap_or_else(|missing| panic!("缺端口: {missing:?}"));
    EditorAdapter::new(ports, exec)
}

/// 方言由调用方指定的装配（执行计划用例专用）
///
/// 建面板要读全局设置（折叠四项 / 行号 / 编辑开关）：生产里由 `settings::init` 装好，
/// 夹具这边摆一份默认值。不摆的话 `materialize` 一读 `cx.global::<Settings>()` 就 panic。
fn ensure_settings(cx: &mut gpui_kit::App) {
    if !cx.has_global::<settings::model::Settings>() {
        cx.set_global(settings::model::Settings::default());
    }
}

/// 连接口同时喂给适配器与诊断端口（同一个 `Arc`）：执行计划读的就是诊断那个口，
/// 装两份实例会让"目录认 duckdb、计划按 mssql 拒"这类分叉变得可能。
fn boot_with_dialect<'a>(
    cx: &'a mut TestAppContext,
    exec: Arc<FakeExec>,
    dialect: &'static str,
) -> (Rc<AppEditorGateway>, &'a mut gpui_kit::VisualTestContext) {
    let slot: Rc<RefCell<Option<Rc<AppEditorGateway>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ensure_settings(cx);
        let connection: Arc<dyn ConnectionPort> = Arc::new(DialectPort(dialect));
        let metadata: Arc<dyn MetadataPort> = Arc::new(EmptyMetadata);
        let ports: Ports = Builder::new()
            .connection(Arc::clone(&connection))
            .metadata(Arc::clone(&metadata))
            .file(Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;")])))
            .env(Arc::new(EmptyEnv))
            .kernel(Arc::new(EmptyKernel))
            .history(Arc::new(EmptyHistory))
            .project(Arc::new(WritableProject))
            .build()
            .unwrap_or_else(|missing| panic!("缺端口: {missing:?}"));
        let gateway =
            AppEditorGateway::new_with_meta(EditorAdapter::new(ports, exec.clone()), None);
        gateway.attach_diagnostics(connection, metadata);
        *slot_in.borrow_mut() = Some(gateway);
        Root::new(cx.new(|_| Blank), window, cx)
    });
    let gateway = slot.borrow().clone().expect("接缝实现已创建");
    (gateway, cx)
}

/// 事务用例专用：连接口由调用方持有（要断言 begin/commit 真的被调）
///
/// 与 `boot_with_dialect` 同形（连接口同一 `Arc` 同时喂适配器与诊断端口），
/// 差别只在连接口不是固定方言的假货，而是记帐的 [`TxnPort`]。
fn boot_with_connection(
    cx: &mut TestAppContext,
    exec: Arc<FakeExec>,
    connection: Arc<dyn ConnectionPort>,
) -> (Rc<AppEditorGateway>, &mut gpui_kit::VisualTestContext) {
    let slot: Rc<RefCell<Option<Rc<AppEditorGateway>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ensure_settings(cx);
        let metadata: Arc<dyn MetadataPort> = Arc::new(EmptyMetadata);
        let ports: Ports = Builder::new()
            .connection(Arc::clone(&connection))
            .metadata(Arc::clone(&metadata))
            .file(Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;")])))
            .env(Arc::new(EmptyEnv))
            .kernel(Arc::new(EmptyKernel))
            .history(Arc::new(EmptyHistory))
            .project(Arc::new(WritableProject))
            .build()
            .unwrap_or_else(|missing| panic!("缺端口: {missing:?}"));
        let gateway =
            AppEditorGateway::new_with_meta(EditorAdapter::new(ports, exec.clone()), None);
        gateway.attach_diagnostics(connection, metadata);
        *slot_in.borrow_mut() = Some(gateway);
        Root::new(cx.new(|_| Blank), window, cx)
    });
    let gateway = slot.borrow().clone().expect("接缝实现已创建");
    (gateway, cx)
}

// ---------- 窗口夹具 ----------

/// 空白宿主视图：只为拿一个真窗口（接缝实现要窗口才能建面板实体）
struct Blank;

impl Render for Blank {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui_kit::div()
    }
}

/// 建窗口并装一个接缝实现，交回（实现, 窗口上下文）
fn boot(
    cx: &mut TestAppContext,
    exec: Arc<FakeExec>,
) -> (Rc<AppEditorGateway>, &mut gpui_kit::VisualTestContext) {
    boot_with_file(
        cx,
        exec,
        Arc::new(FakeFile::new(&[
            ("D:/proj/a.sql", "select 1;"),
            ("D:/proj/notes.md", "# 笔记"),
        ])),
    )
}

/// 同上，但文件端口由调用方持有（另存为要断言写出来的字节）
fn boot_with_file(
    cx: &mut TestAppContext,
    exec: Arc<FakeExec>,
    file: Arc<FakeFile>,
) -> (Rc<AppEditorGateway>, &mut gpui_kit::VisualTestContext) {
    boot_with_meta(cx, exec, file, None)
}

/// 再往上一层：交给调用方的还有文档元数据口（记忆写回要断言落下去的 `local`）
fn boot_with_meta(
    cx: &mut TestAppContext,
    exec: Arc<FakeExec>,
    file: Arc<FakeFile>,
    meta: Option<Rc<dyn MetaPort>>,
) -> (Rc<AppEditorGateway>, &mut gpui_kit::VisualTestContext) {
    let slot: Rc<RefCell<Option<Rc<AppEditorGateway>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        // 同 `boot_with_meta`：面板一建就读设置，夹具自带一份默认
        ensure_settings(cx);
        let gateway = AppEditorGateway::new_with_meta(
            adapter_with_file(exec.clone(), Arc::clone(&file)),
            meta.clone(),
        );
        *slot_in.borrow_mut() = Some(gateway);
        Root::new(cx.new(|_| Blank), window, cx)
    });
    let gateway = slot.borrow().clone().expect("接缝实现已创建");
    (gateway, cx)
}

/// 项目锁可切换的装配（验证"文档打开之后锁还换得动"）
fn adapter_with_lockable(
    exec: Arc<FakeExec>,
    file: Arc<FakeFile>,
    lock: Arc<AtomicBool>,
) -> EditorAdapter {
    let ports: Ports = Builder::new()
        .connection(Arc::new(Connected))
        .metadata(Arc::new(EmptyMetadata))
        .file(file)
        .env(Arc::new(EmptyEnv))
        .kernel(Arc::new(EmptyKernel))
        .history(Arc::new(EmptyHistory))
        .project(Arc::new(LockableProject(lock)))
        .build()
        .unwrap_or_else(|missing| panic!("缺端口: {missing:?}"));
    EditorAdapter::new(ports, exec)
}

fn boot_with_lockable(
    cx: &mut TestAppContext,
    exec: Arc<FakeExec>,
    file: Arc<FakeFile>,
    lock: Arc<AtomicBool>,
) -> (Rc<AppEditorGateway>, &mut gpui_kit::VisualTestContext) {
    let slot: Rc<RefCell<Option<Rc<AppEditorGateway>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        // 同 `boot_with_meta`：面板一建就读设置，夹具自带一份默认
        ensure_settings(cx);
        let gateway = AppEditorGateway::new_with_meta(
            adapter_with_lockable(exec.clone(), Arc::clone(&file), Arc::clone(&lock)),
            None,
        );
        *slot_in.borrow_mut() = Some(gateway);
        Root::new(cx.new(|_| Blank), window, cx)
    });
    let gateway = slot.borrow().clone().expect("接缝实现已创建");
    (gateway, cx)
}

/// 逐格执行专用装配：内核端口能解析出目标（`ResolvingKernel`），元数据口由调用方给
///
/// 与 `boot_with_meta` 只差一个端口：默认夹具的内核口如实拒绝解析（老装配的诚实形态），
/// 而"跑一格 / 全部运行"必须真提交到通道上才看得见排程。
fn boot_with_kernel(
    cx: &mut TestAppContext,
    exec: Arc<FakeExec>,
    file: Arc<FakeFile>,
    meta: Option<Rc<dyn MetaPort>>,
) -> (Rc<AppEditorGateway>, &mut gpui_kit::VisualTestContext) {
    let slot: Rc<RefCell<Option<Rc<AppEditorGateway>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        // 同 `boot_with_meta`：面板一建就读设置，夹具自带一份默认
        ensure_settings(cx);
        let ports: Ports = Builder::new()
            .connection(Arc::new(Connected))
            .metadata(Arc::new(EmptyMetadata))
            .file(Arc::clone(&file) as Arc<dyn FilePort>)
            .env(Arc::new(EmptyEnv))
            .kernel(Arc::new(ResolvingKernel))
            .history(Arc::new(EmptyHistory))
            .project(Arc::new(WritableProject))
            .build()
            .unwrap_or_else(|missing| panic!("缺端口: {missing:?}"));
        let gateway =
            AppEditorGateway::new_with_meta(EditorAdapter::new(ports, exec.clone()), meta);
        *slot_in.borrow_mut() = Some(gateway);
        Root::new(cx.new(|_| Blank), window, cx)
    });
    let gateway = slot.borrow().clone().expect("接缝实现已创建");
    (gateway, cx)
}

// ---------- 断言 ----------

#[gpui_kit::test]
fn opening_a_query_gives_one_document_a_key_and_an_active_pointer(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());

    let key: DocKey = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });

    assert_eq!(gateway.documents().len(), 1, "只该有一份文档");
    assert_eq!(gateway.documents()[0].key.as_str(), key.as_str());
    assert_eq!(
        gateway.active().as_ref().map(DocKey::as_str),
        Some(key.as_str())
    );
    assert!(gateway.has_panel(&key), "面板应当挂上");
    assert!(
        gateway.panel(&key).is_some(),
        "已挂的文档必须给得出面板工厂"
    );
    assert_eq!(
        cx.update(|_, cx| gateway.text_of(&key, cx)).as_deref(),
        Some("select 1"),
        "适配器写入的 SQL 必须落到编辑内核"
    );
}

#[gpui_kit::test]
fn an_untitled_document_reports_the_preset_it_was_created_with(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    // 三档各建一份：面上一律要原样回来（不能都落成 SQL）
    let keys: Vec<(DocPreset, DocKey)> = DocPreset::ALL
        .into_iter()
        .map(|preset| {
            let key = cx.update(|window, cx| {
                gateway
                    .open_untitled(preset, None, window, cx)
                    .expect("新建文档")
            });
            (preset, key)
        })
        .collect();

    let faces = gateway.documents();
    assert_eq!(faces.len(), DocPreset::ALL.len(), "三份都要在清单里");
    for (preset, key) in &keys {
        let face = faces
            .iter()
            .find(|face| face.key == *key)
            .expect("新建的文档必须出现在清单里");
        assert_eq!(
            face.preset,
            *preset,
            "形态要原样回来（建 {} 却报成 {}）",
            preset.key(),
            face.preset.key()
        );
        assert!(face.untitled, "新建的文档必须认作未命名");
        assert_eq!(face.connection, None, "不带连接的新建不该凭空长连接");
    }
}

#[gpui_kit::test]
fn an_untitled_query_carries_the_connection_it_was_created_for(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let key = cx.update(|window, cx| {
        gateway
            .open_untitled(DocPreset::Sql, Some("c1"), window, cx)
            .expect("新建查询")
    });

    let face = gateway
        .documents()
        .into_iter()
        .find(|face| face.key == key)
        .expect("新建的查询必须在清单里");
    assert_eq!(face.preset, DocPreset::Sql);
    assert_eq!(
        face.connection.as_deref(),
        Some("c1"),
        "新建时就带的连接不能被丢掉（丢了状态栏就显示未绑定）"
    );
}

/// 控制台档（N-5）：「打开 SQL 控制台」开的文档面自报 `transient`，`Ctrl+S` 只能另存为
/// （`NoPath`），一旦另存为给了落点就退役成普通文档。
#[gpui_kit::test]
fn a_console_is_transient_until_save_as_gives_it_a_path(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/keep.sql", "select 1")]));
    let (gateway, cx) = boot_with_file(cx, exec, Arc::clone(&file));

    let key = cx.update(|window, cx| {
        gateway
            .open_console(DocPreset::Sql, Some("c1"), window, cx)
            .expect("开控制台")
    });

    let face = gateway
        .documents()
        .into_iter()
        .find(|face| face.key == key)
        .expect("控制台必须出现在清单里");
    assert!(
        face.transient,
        "控制台必须自报 transient（否则关它会弹保存框）"
    );
    assert!(face.untitled, "控制台没有落点");
    assert_eq!(
        face.connection.as_deref(),
        Some("c1"),
        "控制台要绑定发起它的连接"
    );

    // 没有落点：接缝这一口必须给 NoPath（调用方据此走另存为），不能真去写盘
    let error = cx
        .update(|_, cx| gateway.save(&key, cx))
        .expect_err("控制台不能直接保存");
    assert!(!error.is_write_failure(), "没有落点不是写盘失败：{}", error);

    // 另存为给了落点 → 退役：从这一刻起它是普通文档（可保存、随会话恢复）
    let target = PathBuf::from(r"D:\proj\keep.sql");
    cx.update(|_, cx| gateway.save_as(&key, &target, cx))
        .expect("另存为应成功");
    let face = gateway
        .documents()
        .into_iter()
        .find(|face| face.key == key)
        .expect("另存为不换文档");
    assert!(!face.transient, "有了落点就不再是控制台");
    assert!(!face.untitled, "有了落点就不是未命名");
}

#[gpui_kit::test]
fn opening_a_document_connects_the_offline_connection_first(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let offline = Arc::new(OfflineConn::new("c1", "本地 DuckDB"));
    let (gateway, cx) = boot_with_connection(cx, exec, offline.clone());

    assert!(!offline.connected.get(), "前提：开局这条连接是离线的");

    // 导航「SQL 编辑器」入口走的就是这一口：只带连接 id，不建连
    let query = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("开查询")
    });
    assert_eq!(
        offline.ensured.borrow().as_slice(),
        ["c1"],
        "开 SQL 编辑器必须先发起建连（否则第一次执行就被「尚未建立」拒）"
    );
    assert!(
        offline.connected.get(),
        "建连结果要落到快照上，后续执行才认"
    );
    let face = gateway
        .documents()
        .into_iter()
        .find(|face| face.key == query)
        .expect("查询必须出现在清单里");
    assert_eq!(face.connection.as_deref(), Some("c1"), "文档仍绑同一条连接");

    // 已通了不再重复发起：第二次开文档不该再问一次建连
    cx.update(|window, cx| {
        gateway
            .open_console(DocPreset::Sql, Some("c1"), window, cx)
            .expect("开控制台")
    });
    assert_eq!(
        offline.ensured.borrow().len(),
        1,
        "已连通的连接不该被重复建连"
    );
}

#[gpui_kit::test]
fn the_same_empty_query_is_reused_so_the_key_does_not_move(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let first = cx.update(|window, cx| {
        gateway
            .open_query("", false, Some("c1"), window, cx)
            .expect("首次打开")
    });
    let second = cx.update(|window, cx| {
        gateway
            .open_query("", false, Some("c1"), window, cx)
            .expect("再次打开")
    });

    assert_eq!(
        first.as_str(),
        second.as_str(),
        "同一无内容查询应复用同一把钥匙"
    );
    assert_eq!(gateway.documents().len(), 1);
}

#[gpui_kit::test]
fn a_file_can_be_opened_read_only_and_says_so(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let key = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/a.sql"),
                true,
                None,
                window,
                cx,
            )
            .expect("打开文件")
            .key
    });

    let face = gateway
        .documents()
        .into_iter()
        .find(|face| face.key.as_str() == key.as_str())
        .expect("文件应在文档清单里");
    assert!(face.read_only, "只读打开必须标只读");
    assert_eq!(face.title, "a.sql", "标题取文件名");
    assert_eq!(
        cx.update(|_, cx| gateway.text_of(&key, cx)).as_deref(),
        Some("select 1;"),
        "文件内容经端口进内核"
    );
}

/// 档位是**读盘之前**的判据：`Huge` 不读内容。
///
/// 这条要的是"没读过"的证据——"内容为空"证明不了它，空文件同样是空的。
#[gpui_kit::test]
fn a_huge_file_opens_read_only_without_touching_the_disk(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let path = "D:/proj/huge.sql";
    let file = Arc::new(FakeFile::new(&[(path, "select 1;")]).with_size(path, HUGE_FILE_BYTES));
    let (gateway, cx) = boot_with_file(cx, exec, Arc::clone(&file));

    let key = cx.update(|window, cx| {
        gateway
            .open_file(std::path::Path::new(path), false, None, window, cx)
            .expect("打开超大文件")
            .key
    });

    let face = gateway
        .documents()
        .into_iter()
        .find(|face| face.key == key)
        .expect("超大文件也要进文档清单：标签要在，提示要说");
    assert_eq!(face.tier, DocTier::Huge);
    assert_eq!(face.tier.label(), "超大文件");
    assert!(
        face.read_only,
        "超大文件必须只读：内容没加载，写回去就是把文件清空"
    );
    assert!(
        !file.was_read(path),
        "超大文件不许读盘（{HUGE_FILE_BYTES} 字节全文进内存就失去了这一档的意义）"
    );
    assert_eq!(
        cx.update(|_, cx| gateway.text_of(&key, cx)).as_deref(),
        Some(""),
        "没有内容——不是读出来是空的"
    );
    let notice = face.notice.expect("只读原因必须说出来，不能静默变灰");
    assert!(notice.contains("未加载"), "{notice}");
}

/// 项目锁换档必须推到**已打开**的面板上（文档不重开、正文与徽标一起翻）。
///
/// 证据链分两段：这里验"接缝真把变化送了进去"——`refresh_locks` → `EditorView::set_lock`
/// → 真的变了才 `emit(StatusChanged)`，信号座里新出现的这条就是"面板实体被 update 过"；
/// "锁落到内核只读位 / 徽标说出原因"由 `ui/tests/panel_view.rs` 的 `set_lock` 用例闭合。
#[gpui_kit::test]
fn a_project_lock_flip_reaches_an_open_panel(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let path = "D:/proj/orders.sql";
    let file = Arc::new(FakeFile::new(&[(path, "select 1;")]));
    let lock = Arc::new(AtomicBool::new(false));
    let (gateway, cx) = boot_with_lockable(cx, exec, file, Arc::clone(&lock));

    let key = cx.update(|window, cx| {
        gateway
            .open_file(std::path::Path::new(path), false, None, window, cx)
            .expect("打开可写文件")
            .key
    });
    let face = |key: &DocKey| {
        gateway
            .documents()
            .into_iter()
            .find(|face| &face.key == key)
            .expect("文件应在文档清单里")
    };
    assert!(!face(&key).read_only, "未上锁时可编辑");

    // 先建面板实体（进 `views` 缓存），再建信号座
    let factory = gateway.panel(&key).expect("已打开文档必须有面板");
    cx.update(|window, cx| factory(window, cx));
    let seat = cx.update(|_, cx| gateway.signals(&key, cx)).expect("座");
    cx.update(|_, cx| {
        assert!(seat.read(cx).pending().is_empty(), "建面板本身不产信号");
    });

    // 上锁 → 推一次：面向宿主的一侧现读为只读，面板实体收到一条 StatusChanged
    lock.store(true, Ordering::SeqCst);
    assert!(face(&key).read_only, "文档面的只读位必须现读项目锁");
    cx.update(|_, cx| gateway.refresh_locks(cx));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let signals = seat.read(cx).pending();
        assert_eq!(signals.len(), 1, "锁变化恰好一条信号，实际 {signals:?}");
        assert!(
            matches!(&signals[0], EditorSignal::StatusChanged(k) if k == &key),
            "只有 StatusChanged 才是「面板快照与内核一起翻了」"
        );
    });

    // 解锁 → 再推一次：又来一条（"关了项目还是打不了字"由这一条挡住）
    lock.store(false, Ordering::SeqCst);
    cx.update(|_, cx| gateway.refresh_locks(cx));
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(seat.read(cx).pending().len(), 2, "解锁同样要推");
    });
    assert!(!face(&key).read_only, "解锁后文档面恢复可编辑");

    // 没变化不重发：宿主每秒泵可能反复喊，假信号会把订阅方刷满
    cx.update(|_, cx| gateway.refresh_locks(cx));
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(seat.read(cx).pending().len(), 2, "不变则不发");
    });
}

/// 大文件（50 MiB–200 MiB）：照常读、仍可写，但档位与降级要说出来。
///
/// 与下面 `a_normal_file_...` 是一对：同一份小内容，只是声明的字节数跨过 50 MiB 门槛。
#[gpui_kit::test]
fn a_large_file_reads_normally_and_reports_its_tier(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let path = "D:/proj/large.sql";
    let file = Arc::new(FakeFile::new(&[(path, "select 1;")]).with_size(path, LARGE_FILE_BYTES));
    let (gateway, cx) = boot_with_file(cx, exec, Arc::clone(&file));

    let key = cx.update(|window, cx| {
        gateway
            .open_file(std::path::Path::new(path), false, None, window, cx)
            .expect("打开大文件")
            .key
    });

    let face = gateway
        .documents()
        .into_iter()
        .find(|face| face.key == key)
        .expect("文件应在文档清单里");
    assert_eq!(face.tier, DocTier::Large);
    assert!(!face.read_only, "大文件不是只读");
    assert!(file.was_read(path), "大文件照常读盘");
    assert_eq!(
        cx.update(|_, cx| gateway.text_of(&key, cx)).as_deref(),
        Some("select 1;")
    );
    let notice = face.notice.expect("降级要说出来");
    assert!(notice.contains("诊断"), "本版真正关掉的是诊断：{notice}");
}

/// 门槛下界：正好 50 MiB 减 1 字节仍是常规档——不贴档位、不给提示。
#[gpui_kit::test]
fn a_normal_file_gets_no_tier_and_no_notice(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let path = "D:/proj/small.sql";
    let file =
        Arc::new(FakeFile::new(&[(path, "select 1;")]).with_size(path, LARGE_FILE_BYTES - 1));
    let (gateway, cx) = boot_with_file(cx, exec, Arc::clone(&file));

    let key = cx.update(|window, cx| {
        gateway
            .open_file(std::path::Path::new(path), false, None, window, cx)
            .expect("打开常规文件")
            .key
    });

    let face = gateway
        .documents()
        .into_iter()
        .find(|face| face.key == key)
        .expect("文件应在文档清单里");
    assert_eq!(face.tier, DocTier::Normal);
    assert_eq!(face.notice, None, "常规档不必多说一句");
    assert!(!face.read_only);
}

/// 打开文件时的形态（`DocPreset`）按路径判定：`.sql` → SQL 档、`.rdsnote` → 分析笔记、
/// 其余 → 通用文本。///
/// 工作台只看得见这个快照位（新建 / 复用 / 三态确认都按它判），所以"判档对不对"必须在这里钉住；
/// 尤其 `.rdsnote`：按扩展名高亮表打开会退化成"一份文本"，笔记模式整个不生效。
#[gpui_kit::test]
fn an_opened_file_reports_the_preset_its_path_implies(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[
        ("D:/proj/a.sql", "select 1;"),
        ("D:/proj/note.rdsnote", "{}"),
        ("D:/proj/run.py", "print(1)"),
    ]));
    let (gateway, cx) = boot_with_file(cx, exec, file);

    for (path, expected) in [
        ("D:/proj/a.sql", DocPreset::Sql),
        ("D:/proj/note.rdsnote", DocPreset::Analysis),
        ("D:/proj/run.py", DocPreset::Text),
    ] {
        let key = cx.update(|window, cx| {
            gateway
                .open_file(std::path::Path::new(path), false, None, window, cx)
                .expect("打开文件")
                .key
        });
        let face = gateway
            .documents()
            .into_iter()
            .find(|face| face.key == key)
            .expect("文件应在文档清单里");
        assert_eq!(face.preset, expected, "{path} 的形态");
    }
}

#[gpui_kit::test]
fn reopening_the_same_file_reports_activation_and_keeps_one_document(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);
    let path = std::path::Path::new("D:/proj/a.sql");

    let first = cx.update(|window, cx| {
        gateway
            .open_file(path, false, Some("c1"), window, cx)
            .expect("首次打开")
    });
    assert!(!first.activated, "首次打开是新文档，不是激活");

    // 第二次带的是别的连接：连接归已开的那份文档，不能在这里改绑，也不许重读
    let second = cx.update(|window, cx| {
        gateway
            .open_file(path, false, Some("c2"), window, cx)
            .expect("再次打开")
    });
    assert!(
        second.activated,
        "同路径只能激活，工作台据此跳过一次性副作用"
    );
    assert_eq!(second.key, first.key, "同一把钥匙");
    assert_eq!(gateway.documents().len(), 1, "不产生第二份文档");
}

/// 接缝的 `reveal` 要真的落到内核光标上（"搜索命中 → 打开并跳到第 N 行"的最后一跳）。
///
/// 这里只钉"行列进得了内核"：**滚动进视口**要内核已有布局才成立，而布局只在面板真出帧时才有；
/// 面板在本夹具里没进元素树，所以那一半由 `editor/ui/tests/panel_view.rs` 的窗口用例负责
/// （那里连"首帧之前定位"的延后一帧都覆盖了）。
#[gpui_kit::test]
fn reveal_moves_the_caret_through_the_seam(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let text: String = (0..300).map(|i| format!("select {i};\n")).collect();
    let key = cx.update(|window, cx| {
        gateway
            .open_query(&text, false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    assert_eq!(
        cx.update(|_, cx| gateway.cursor_of(&key, cx)),
        Some((0, 0)),
        "新文档光标在行首"
    );

    cx.update(|window, cx| gateway.reveal(&key, 200, 0, window, cx))
        .expect("定位应成功");
    assert_eq!(
        cx.update(|_, cx| gateway.cursor_of(&key, cx)),
        Some((200, 0)),
        "定位必须落到内核光标（0 起）"
    );

    // 未知钥匙：回错误并指明是哪一步，不能假装成功
    let ghost = DocKey::new("nobody");
    let error = cx
        .update(|window, cx| gateway.reveal(&ghost, 1, 0, window, cx))
        .expect_err("未知钥匙不能定位");
    assert!(error.contains("面板"), "原因应指向'没有面板'：{error}");
}

#[gpui_kit::test]
fn append_sql_adds_a_newline_only_when_needed(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    cx.update(|window, cx| gateway.append_sql(&key, "select 2", window, cx));
    assert_eq!(
        cx.update(|_, cx| gateway.text_of(&key, cx)).as_deref(),
        Some("select 1\nselect 2"),
        "没有尾换行时补一个"
    );

    cx.update(|window, cx| gateway.append_sql(&key, "select 3", window, cx));
    assert_eq!(
        cx.update(|_, cx| gateway.text_of(&key, cx)).as_deref(),
        Some("select 1\nselect 2\nselect 3")
    );
}

#[gpui_kit::test]
fn closing_removes_the_document_and_its_panel(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    let closed = cx.update(|window, cx| gateway.close(&key, window, cx));
    assert!(closed.is_ok(), "干净文档应当关得掉");
    assert!(gateway.documents().is_empty());
    assert!(!gateway.has_panel(&key), "关掉后不该再给面板");
    assert!(gateway.panel(&key).is_none());
}

#[gpui_kit::test]
fn an_unknown_key_gets_nothing_and_closing_it_is_an_error(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let ghost = DocKey::new("nobody");
    assert!(gateway.panel(&ghost).is_none(), "未知钥匙不给面板");
    let closed = cx.update(|window, cx| gateway.close(&ghost, window, cx));
    assert!(closed.is_err(), "未知文档关闭必须回错误，而不是假装成功");
}

/// 真 Dock 里挂一份编辑器面板：这是"面板可停靠"的闭环——
/// `EditorView` 的 Dock trait 实现（标签名 / 脏点槽 / zoom 入口）只有挂进 `DockArea` 才被用到。
#[gpui_kit::test]
fn a_panel_can_be_mounted_into_a_real_dock(cx: &mut TestAppContext) {
    use gpui_kit::component::dock::{DockArea, DockPlacement};

    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });

    let area = cx.update(|window, cx| cx.new(|cx| DockArea::new("editor-dock", None, window, cx)));
    // 中央区的树在 `DockArea::new` 时就存在（`layout(Center)` 恒 `Some`），
    // 所以"空不空"只能问 `is_empty`——它答的是"里面有没有可见面板"。
    assert!(
        cx.update(|_, cx| area.read(cx).is_empty(DockPlacement::Center, cx)),
        "挂之前中央区应没有任何可见面板"
    );

    cx.update(|window, cx| gateway.mount(&key, &area, window, cx))
        .expect("面板应挂进 Dock");
    assert!(
        !cx.update(|_, cx| area.read(cx).is_empty(DockPlacement::Center, cx)),
        "挂之后中央区应有一组可见面板"
    );

    // 未知钥匙：拒绝，且原因要说清是哪一步（不能假装成功）
    let ghost = DocKey::new("nobody");
    let error = cx
        .update(|window, cx| gateway.mount(&ghost, &area, window, cx))
        .expect_err("未知钥匙不能挂");
    assert!(error.contains("面板"), "原因应指向'没有面板'：{error}");
}

/// SQL 文档的面板是「编辑器 + 结果区」的上下组合（宿主），而不是裸编辑器：
/// 生产路径上执行回执只能落进这个宿主，所以进 Dock 的必须是它。
#[gpui_kit::test]
fn a_sql_document_gets_a_result_host_and_that_is_the_docked_panel(cx: &mut TestAppContext) {
    use gpui_kit::component::dock::{DockArea, DockPlacement};

    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });

    let host = gateway.host_of(&key).expect("SQL 文档应当有结果区宿主");
    assert_eq!(
        cx.update(|_, cx| host.read(cx).document(cx)),
        editor_model::ids::DocumentId::new(key.as_str()),
        "宿主的文档身份必须与面板钥匙一致"
    );

    let area = cx.update(|window, cx| cx.new(|cx| DockArea::new("editor-dock", None, window, cx)));
    cx.update(|window, cx| gateway.mount(&key, &area, window, cx))
        .expect("SQL 宿主应能挂进 Dock");
    assert!(
        !cx.update(|_, cx| area.read(cx).is_empty(DockPlacement::Center, cx)),
        "挂之后中央区应有一组可见面板"
    );
}

/// 通用文本没有结果区：挂的是裸编辑器，`panel()` 仍给得出工厂（不能因此挂不上）
#[gpui_kit::test]
fn a_text_document_has_no_result_host_and_still_mounts(cx: &mut TestAppContext) {
    use gpui_kit::component::dock::{DockArea, DockPlacement};

    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let opened = cx.update(|window, cx| {
        gateway
            .open_file(&PathBuf::from("D:/proj/notes.md"), false, None, window, cx)
            .expect("打开文本文件")
    });

    assert!(
        gateway.host_of(&opened.key).is_none(),
        "通用文本不该有结果区宿主"
    );
    assert!(
        gateway.panel(&opened.key).is_some(),
        "没有结果区也必须有面板工厂"
    );

    let area = cx.update(|window, cx| cx.new(|cx| DockArea::new("editor-dock", None, window, cx)));
    cx.update(|window, cx| gateway.mount(&opened.key, &area, window, cx))
        .expect("通用文本面板应能挂进 Dock");
    assert!(
        !cx.update(|_, cx| area.read(cx).is_empty(DockPlacement::Center, cx)),
        "挂之后中央区应有一组可见面板"
    );
}

/// 另存为走宿主既有能力：路径由 UI 层用 `gpui::App::prompt_for_new_path` 选好，
/// 接缝只负责「把当前文本写到那个路径 + 换标题」，绝不自己画对话框。
#[gpui_kit::test]
fn save_as_writes_the_edited_text_and_swaps_the_title(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/notes.md", "# 笔记")]));
    let (gateway, cx) = boot_with_file(cx, exec, Arc::clone(&file));

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    cx.update(|window, cx| gateway.append_sql(&key, "select 2", window, cx));
    let target = PathBuf::from(r"D:\proj\saved.sql");

    cx.update(|_, cx| gateway.save_as(&key, &target, cx))
        .expect("另存为应成功");

    // 写出去的必须是编辑器里的当前文本（带追加后的那行），不是打开时的原内容
    assert_eq!(
        file.written(&target.display().to_string()).as_deref(),
        Some("select 1\nselect 2")
    );
    let faces = gateway.documents();
    assert_eq!(faces.len(), 1, "另存为不产生第二份文档");
    assert_eq!(faces[0].key, key, "身份不变（结果集 / 书签继续有效）");
    assert_eq!(faces[0].title, "saved.sql", "标题换成新文件名");
    assert!(!faces[0].dirty, "存过就不是脏的");

    // 未知钥匙：不能假装存了
    let ghost = DocKey::new("nobody");
    let error = cx
        .update(|_, cx| gateway.save_as(&ghost, &target, cx))
        .expect_err("未知钥匙不能另存为");
    assert!(
        error.to_string().contains("面板"),
        "原因应指向'没有面板'：{error}"
    );
    // 未知钥匙不是写盘失败：不该弹"重试"框
    assert!(!error.is_write_failure(), "面板不在不是写盘失败：{error}");
}

/// Dock 里的标签数（`dump` 的中央节点：`children` 每个标签一项，`active_index` 指前台那个）
fn center_tabs(
    cx: &mut gpui_kit::VisualTestContext,
    area: &gpui_kit::Entity<gpui_kit::component::dock::DockArea>,
) -> (usize, Option<usize>) {
    // 中央顶层不一定是 tabs 节点（空树 / 单面板会是别的层），递归找第一个 tabs
    fn tabs_of(state: &gpui_kit::component::dock::PanelState) -> Option<(usize, Option<usize>)> {
        if state.info.active_index().is_some() {
            return Some((state.children.len(), state.info.active_index()));
        }
        state.children.iter().find_map(tabs_of)
    }

    let state = cx.update(|_, cx| area.read(cx).dump(cx));
    tabs_of(&state.center).unwrap_or((0, None))
}

/// 挂两次同一份文档：**不许长出第二个标签**，第二次必须是切回前台。
///
/// 这是工作台 `show_document` 依赖的语义（"已有面板 → 不重建、切过去"）：
/// 接缝这一侧若不幂等，用户连点两次"打开"就会看到两个同名标签、内容各写各的。
#[gpui_kit::test]
fn mounting_the_same_document_twice_selects_it_instead_of_duplicating_the_tab(
    cx: &mut TestAppContext,
) {
    use gpui_kit::component::dock::DockArea;

    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);
    let area = cx.update(|window, cx| cx.new(|cx| DockArea::new("editor-dock", None, window, cx)));

    let first = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("第一份")
    });
    let second = cx.update(|window, cx| {
        gateway
            .open_query("select 2", false, Some("c1"), window, cx)
            .expect("第二份")
    });

    cx.update(|window, cx| gateway.mount(&first, &area, window, cx))
        .expect("挂第一份");
    cx.update(|window, cx| gateway.mount(&second, &area, window, cx))
        .expect("挂第二份");
    assert_eq!(
        center_tabs(cx, &area),
        (2, Some(1)),
        "两份文档 → 两个标签，前台是后挂的"
    );

    // 再挂第一份：只切前台，不新增
    cx.update(|window, cx| gateway.mount(&first, &area, window, cx))
        .expect("再挂第一份");
    assert_eq!(
        center_tabs(cx, &area),
        (2, Some(0)),
        "重复挂同一份 = 切到它（标签数不变、前台回到 0）"
    );
}

/// 关掉已挂的文档：面板必须从 Dock 摘掉（只清数据会留下一个"空壳标签"）
#[gpui_kit::test]
fn closing_a_mounted_document_removes_its_tab_from_the_dock(cx: &mut TestAppContext) {
    use gpui_kit::component::dock::{DockArea, DockPlacement};

    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);
    let area = cx.update(|window, cx| cx.new(|cx| DockArea::new("editor-dock", None, window, cx)));
    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });

    cx.update(|window, cx| gateway.mount(&key, &area, window, cx))
        .expect("挂上");
    assert_eq!(center_tabs(cx, &area).0, 1);

    cx.update(|window, cx| gateway.close(&key, window, cx))
        .expect("关闭");
    assert_eq!(center_tabs(cx, &area).0, 0, "标签必须一起摘掉");
    assert!(
        cx.update(|_, cx| area.read(cx).is_empty(DockPlacement::Center, cx)),
        "摘完中央区应回到空"
    );
}

/// 脏文档：`close` 拒绝（不静默丢），`discard` 才关得掉（三态里用户选了「不保存」）
#[gpui_kit::test]
fn a_dirty_document_refuses_close_but_accepts_discard(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    // 走内核的用户级编辑入口（与真敲键同一条通路）
    cx.update(|window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        let state = view.read(cx).body().read(cx).state().clone();
        state.update(cx, |state, state_cx| state.insert("x", window, state_cx));
    });
    assert!(gateway.documents()[0].dirty, "先真的弄脏");

    let refused = cx.update(|window, cx| gateway.close(&key, window, cx));
    assert!(
        refused.is_err(),
        "脏文档不许直接关（会丢用户改动）：{refused:?}"
    );
    assert!(!gateway.documents().is_empty(), "拒绝时文档必须还在");

    cx.update(|window, cx| gateway.discard(&key, window, cx))
        .expect("用户确认不保存后应当关得掉");
    assert!(gateway.documents().is_empty(), "丢弃后文档应消失");
}

/// 端到端脏标：用户在内核里真敲键 → 视图变更出口 → 适配器 `store.touch()` →
/// `documents()` 的 `dirty`。这是"脏标回流"从内核到接缝的完整一条链。
#[gpui_kit::test]
fn typing_reaches_the_document_store_as_dirty(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    assert!(!gateway.documents()[0].dirty, "刚打开不得是脏的");

    // 走内核的用户级编辑入口（与真敲键同一条通路）
    cx.update(|window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        let state = view.read(cx).body().read(cx).state().clone();
        state.update(cx, |state, state_cx| state.insert("x", window, state_cx));
    });

    let face = gateway
        .documents()
        .into_iter()
        .find(|face| face.key.as_str() == key.as_str())
        .expect("文档在册");
    assert!(face.dirty, "用户改动必须回流成文档脏标");
}

/// 程序化写入（追加 SQL）不是用户改动：文档保持洁净，关闭也不会被脏标拦下
#[gpui_kit::test]
fn appended_sql_does_not_dirty_the_document(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    cx.update(|window, cx| gateway.append_sql(&key, "select 2", window, cx));

    assert!(!gateway.documents()[0].dirty, "追加 SQL 不得标脏");
    cx.update(|window, cx| gateway.close(&key, window, cx))
        .expect("洁净文档应可直接关闭");
}

/// 保存时把光标位置记进本机层：属性面板的"记忆"组不能只停在 v1 导入的那一刻
#[gpui_kit::test]
fn saving_remembers_the_caret_in_the_local_layer(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[(
        "D:/proj/a.sql",
        "select 1;\nselect 2;\nselect 3;",
    )]));
    let meta = Rc::new(FakeMeta::default());
    let meta_port: Rc<dyn MetaPort> = meta.clone();
    let (gateway, cx) = boot_with_meta(cx, exec, Arc::clone(&file), Some(meta_port));

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                None,
                window,
                cx,
            )
        })
        .expect("打开文件")
        .key
        .clone();
    // 把光标挪到第 3 行第 2 列（0 起）——这一处必须原样出现在本机层里
    cx.update(|window, cx| gateway.reveal(&key, 2, 1, window, cx))
        .expect("跳行");
    cx.update(|_, cx| gateway.save(&key, cx)).expect("保存");

    let saved = meta.saved.lock().map(|s| s.clone()).unwrap_or_default();
    assert_eq!(saved.len(), 1, "保存应当写一次本机层");
    assert_eq!(saved[0].0, "D:/proj/a.sql", "记忆要落在文件自己的键上");
    assert_eq!(
        saved[0].1.cursor,
        Some(CursorSpot { line: 2, column: 1 }),
        "记下的应是内核当前行列"
    );
    assert_eq!(saved[0].1.selection, None, "没有选区时不伪造一段选区");
}

/// 关闭同样是"用到这里"的终点：洁净文档直接关，位置也要先记下
#[gpui_kit::test]
fn closing_remembers_the_caret_before_letting_go(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;\nselect 2;")]));
    let meta = Rc::new(FakeMeta::default());
    let meta_port: Rc<dyn MetaPort> = meta.clone();
    let (gateway, cx) = boot_with_meta(cx, exec, Arc::clone(&file), Some(meta_port));

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                None,
                window,
                cx,
            )
        })
        .expect("打开文件")
        .key
        .clone();
    cx.update(|window, cx| gateway.reveal(&key, 1, 3, window, cx))
        .expect("跳行");
    cx.update(|window, cx| gateway.close(&key, window, cx))
        .expect("洁净文档应可直接关闭");

    let saved = meta.saved.lock().map(|s| s.clone()).unwrap_or_default();
    assert_eq!(saved.len(), 1, "关闭应当写一次本机层");
    assert_eq!(
        saved[0].1.cursor,
        Some(CursorSpot { line: 1, column: 3 }),
        "关掉之前的位置也要记下"
    );
    assert!(gateway.documents().is_empty(), "文档确实已关掉");
}

/// 折叠态（C7 写半）：保存时把"折了哪几块"记进本机层 `view.folds`
///
/// 属性面板的"折叠 N 段"一直读这一格，但此前没有写入方——那份计数永远是 0。
/// 口径与光标一致：只在保存 / 关闭这类接缝写，不随每次折叠写盘。
/// 这条钉的是**建面板还没出帧**时保存：内核候选要等布局才有，账是空的，
/// 此时不能把"还没来得及折"写成"用户全展开了"——队列里的原记忆要原样留住。
#[gpui_kit::test]
fn saving_before_the_first_frame_keeps_the_saved_folds(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // 建面板要读全局设置（折叠四项 / 行号）：先摆默认，不读用户磁盘配置
    cx.update(|cx| cx.set_global(settings::model::Settings::default()));
    let exec = Arc::new(FakeExec::default());
    let text = "SELECT *\nFROM t\nWHERE id IN (\n  1\n);\n";
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", text)]));
    let meta = Rc::new(FakeMeta::default());
    let stored = vec![
        editor_model::meta::types::FoldSpan {
            start_line: 2,
            end_line: 5,
        },
        editor_model::meta::types::FoldSpan {
            start_line: 40,
            end_line: 42,
        },
    ];
    if let Ok(mut local) = meta.local.lock() {
        local.view.folds = stored.clone();
    }
    let meta_port: Rc<dyn MetaPort> = meta.clone();
    let (gateway, cx) = boot_with_meta(cx, exec, Arc::clone(&file), Some(meta_port));

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                None,
                window,
                cx,
            )
        })
        .expect("打开文件")
        .key
        .clone();
    cx.update(|_window, cx| gateway.save(&key, cx))
        .expect("保存");

    let saved = meta.saved.lock().map(|s| s.clone()).unwrap_or_default();
    assert_eq!(saved.len(), 1, "保存应当写一次本机层");
    assert_eq!(
        saved[0].1.view.folds, stored,
        "还没出帧就保存：原记忆不能被空账抹掉"
    );
}

/// 折叠态（C7 读半的接线）：打开时把本机层记的区间排进正文的待恢复队列
///
/// 队列 → 内核这一跳在 `crates/editor/ui/tests/fold_persist.rs` 用真实渲染钉住
/// （headless 网关里的面板不挂窗，内核候选要等布局，这里只验接线）。
#[gpui_kit::test]
fn opening_queues_the_saved_folds_for_restore(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(|cx| cx.set_global(settings::model::Settings::default()));
    let exec = Arc::new(FakeExec::default());
    let text = "SELECT *\nFROM t\nWHERE id IN (\n  1\n);\n";
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", text)]));
    let meta = Rc::new(FakeMeta::default());
    if let Ok(mut local) = meta.local.lock() {
        local.view.folds = vec![
            editor_model::meta::types::FoldSpan {
                start_line: 2,
                end_line: 5,
            },
            // 文本里已没有的起点：内核那一步会跳过，接线这一层原样带着
            editor_model::meta::types::FoldSpan {
                start_line: 40,
                end_line: 42,
            },
        ];
    }
    let meta_port: Rc<dyn MetaPort> = meta.clone();
    let (gateway, cx) = boot_with_meta(cx, exec, Arc::clone(&file), Some(meta_port));

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                None,
                window,
                cx,
            )
        })
        .expect("打开文件")
        .key
        .clone();

    let queued = cx.update(|_window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        view.read(cx).body().read(cx).pending_fold_spans().to_vec()
    });
    assert_eq!(
        queued,
        vec![(2, 5), (40, 42)],
        "本机层记的区间要原样排进待恢复队列（真正的落值在渲染同步点）"
    );
}

/// 打开路径的读侧（刀 3）：便携层 `DocMeta.language` 优先于扩展名判定。
///
/// 夹具故意让扩展名（`.sql`）与覆盖（`python`）不一致：只按路径判的实现会让这条红，
/// 而"覆盖生效"不仅要求状态栏换字，还要求正文缩进跟着换（Python 4 空格）——
/// 只改了规格没换正文档案的假切换同样会在这条上暴露。
#[gpui_kit::test]
fn opening_honours_the_language_override_in_the_portable_layer(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "print(1)")]));
    let meta = Rc::new(FakeMeta::default());
    if let Ok(mut portable) = meta.portable.lock() {
        portable.language = Some("python".to_string());
    }
    let meta_port: Rc<dyn MetaPort> = meta.clone();
    let (gateway, cx) = boot_with_meta(cx, exec, Arc::clone(&file), Some(meta_port));

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                None,
                window,
                cx,
            )
        })
        .expect("打开文件")
        .key
        .clone();

    cx.update(|_window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        assert_eq!(
            view.read(cx).language(),
            editor_model::lang::registry::PYTHON,
            "便携层语言覆盖必须压过 .sql 后缀"
        );
        assert_eq!(
            view.read(cx).body().read(cx).indent().tab_size(),
            4,
            "覆盖生效后正文缩进也要按 Python（只换状态栏不算）"
        );
    });
}

/// 切换语言的写侧（刀 3）：视图事件 → 适配器规格 + 便携层 `DocMeta.language`。
///
/// 走真实入口 `EditorView::set_language`（语言选择器点下去的就是它），不直接调适配器——
/// 要钉的是"点一下之后盘上真写了"，而不是"有个函数能写"。
#[gpui_kit::test]
fn switching_language_in_the_view_writes_the_portable_layer(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;")]));
    let meta = Rc::new(FakeMeta::default());
    let meta_port: Rc<dyn MetaPort> = meta.clone();
    let (gateway, cx) = boot_with_meta(cx, exec, Arc::clone(&file), Some(meta_port));

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                None,
                window,
                cx,
            )
        })
        .expect("打开文件")
        .key
        .clone();

    cx.update(|_window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        assert!(
            view.update(cx, |view, cx| {
                view.set_language(editor_model::lang::registry::PYTHON, cx)
            }),
            "换语言要报告已换"
        );
        assert_eq!(
            view.read(cx).language(),
            editor_model::lang::registry::PYTHON
        );
    });

    let docs = meta
        .docs
        .lock()
        .map(|docs| docs.clone())
        .unwrap_or_default();
    assert_eq!(docs.len(), 1, "切一次语言应写一次便携层");
    assert_eq!(docs[0].0, "D:/proj/a.sql", "写回原路径（不是另存路径）");
    assert_eq!(
        docs[0].1.language.as_deref(),
        Some("python"),
        "语言覆盖写进便携层（打开侧按 `resolve` 认回来）"
    );
    assert_eq!(docs[0].1.tab_size, None, "只改语言，不顺手写别的字段");
    assert!(docs[0].1.bookmarks.is_empty(), "书签不动");
}

/// 打开路径的读侧（B 口径）：便携层 `DocMeta.mode` 优先于扩展名推断的形态。
///
/// 夹具是 `.md`（按扩展名推通用）被上次切成分析：只按扩展名判的实现会让这条红；
/// "覆盖生效"要求外壳也换（分析 = 全文一个单元卡），只看 `mode` 字段的假恢复会在这条上暴露。
#[gpui_kit::test]
fn opening_honours_the_mode_override_in_the_portable_layer(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/notes.md", "# hi")]));
    let meta = Rc::new(FakeMeta::default());
    if let Ok(mut portable) = meta.portable.lock() {
        portable.mode = Some("analysis".to_string());
    }
    let meta_port: Rc<dyn MetaPort> = meta.clone();
    let (gateway, cx) = boot_with_meta(cx, exec, Arc::clone(&file), Some(meta_port));

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/notes.md"),
                false,
                None,
                window,
                cx,
            )
        })
        .expect("打开文件")
        .key
        .clone();

    cx.update(|_window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        assert_eq!(
            view.read(cx).mode(),
            Mode::Analysis,
            "便携层模式覆盖必须压过 .md 后缀"
        );
        assert_eq!(
            view.read(cx).spec().shape,
            Shape::Cells,
            "覆盖生效后外壳也要换（分析不换单元卡不算）"
        );
    });
}

/// 切换模式的写侧（B 口径）：视图事件 → 便携层 `DocMeta.mode`，且按合并语义不冲掉别的字段。
///
/// 走真实入口 `EditorView::set_mode`（模式选择器点下去的就是它）；夹具的便携层预置了
/// `binding`，断言它原样还在——整份重造的实现会在这条上把绑定冲掉。
#[gpui_kit::test]
fn switching_mode_in_the_view_writes_the_portable_layer(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;")]));
    let meta = Rc::new(FakeMeta::default());
    if let Ok(mut portable) = meta.portable.lock() {
        portable.binding = Some(declared_binding("digest-c1"));
    }
    let meta_port: Rc<dyn MetaPort> = meta.clone();
    let (gateway, cx) = boot_with_meta(cx, exec, Arc::clone(&file), Some(meta_port));

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                None,
                window,
                cx,
            )
        })
        .expect("打开文件")
        .key
        .clone();

    cx.update(|_window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        assert!(
            view.update(cx, |view, cx| view.set_mode(Mode::Analysis, cx)),
            "换模式要报告已换"
        );
    });

    let docs = meta
        .docs
        .lock()
        .map(|docs| docs.clone())
        .unwrap_or_default();
    assert_eq!(docs.len(), 1, "切一次模式写一次便携层");
    assert_eq!(docs[0].0, "D:/proj/a.sql", "写回原路径");
    assert_eq!(
        docs[0].1.mode.as_deref(),
        Some("analysis"),
        "模式写进便携层（`Mode::key()`，打开侧按 `of_key` 认回来）"
    );
    assert!(
        docs[0].1.binding.is_some(),
        "合并写回：`binding` 不能被模式落盘冲掉"
    );
}

/// 便携层绑定意图的夹具：只有 `declared` 指纹（无钉住），指纹对齐 `Connected::identity`
fn declared_binding(digest: &str) -> BindingIntent {
    BindingIntent {
        declared: Some(ConnFingerprint {
            dialect: "duckdb".to_string(),
            endpoint_digest: digest.to_string(),
            database: Some("sales".to_string()),
            label: "销售库".to_string(),
        }),
        pinned: None,
    }
}

/// 切模式的宿主动作（刀 4）：SQL → 分析解绑执行目标，切回 SQL 按便携层指纹重连。
///
/// 走真实入口 `EditorView::set_mode`（模式选择器点下去的就是它），不直接调适配器——
/// 要钉的是"点一下之后绑定真的解了 / 真的接回去了"，以及 `subscribe_mode` 的接线在。
#[gpui_kit::test]
fn switching_to_analysis_unbinds_and_switching_back_reconnects_by_fingerprint(
    cx: &mut TestAppContext,
) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;")]));
    let meta = Rc::new(FakeMeta::default());
    if let Ok(mut portable) = meta.portable.lock() {
        portable.binding = Some(declared_binding("digest-c1"));
    }
    let meta_port: Rc<dyn MetaPort> = meta.clone();
    let (gateway, cx) = boot_with_meta(cx, exec, Arc::clone(&file), Some(meta_port));

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                Some("c1"),
                window,
                cx,
            )
        })
        .expect("打开文件")
        .key
        .clone();

    cx.update(|_window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        assert_eq!(view.read(cx).mode(), Mode::Sql, ".sql 打开即 SQL 模式");
        assert!(
            view.read(cx).session().exec().is_some(),
            "打开时绑着连接（前提：否则解绑断言没有对照）"
        );
        assert!(
            view.update(cx, |view, cx| view.set_mode(Mode::Analysis, cx)),
            "切分析要报告已换"
        );
    });
    cx.run_until_parked();
    cx.update(|_window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        assert!(
            view.read(cx).session().exec().is_none(),
            "切到分析必须解绑执行目标（否则还能往源库跑）"
        );
        assert_eq!(view.read(cx).spec().shape, Shape::Cells);
        assert!(view.update(cx, |view, cx| view.set_mode(Mode::Sql, cx)));
    });
    cx.run_until_parked();
    cx.update(|_window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        let target = view.read(cx).session().exec().cloned();
        assert!(
            matches!(target, Some(ExecTarget::Connection(ref conn)) if conn.as_str() == "c1"),
            "切回 SQL 必须按端点指纹重连到 c1：{target:?}"
        );
    });
}

/// 切回 SQL 但连接池里没有那条：不解绑成"随便绑一条"，而是保持只读并说清上次是哪条。
#[gpui_kit::test]
fn switching_back_to_sql_says_which_connection_is_gone(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;")]));
    let meta = Rc::new(FakeMeta::default());
    if let Ok(mut portable) = meta.portable.lock() {
        portable.binding = Some(declared_binding("digest-gone"));
    }
    let meta_port: Rc<dyn MetaPort> = meta.clone();
    let (gateway, cx) = boot_with_meta(cx, exec, Arc::clone(&file), Some(meta_port));

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                None,
                window,
                cx,
            )
        })
        .expect("打开文件")
        .key
        .clone();
    let seat = cx
        .update(|_, cx| gateway.signals(&key, cx))
        .expect("已开文档必须有座");

    cx.update(|_window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        assert!(view.update(cx, |view, cx| view.set_mode(Mode::Analysis, cx)));
    });
    cx.run_until_parked();
    cx.update(|_window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        assert!(view.update(cx, |view, cx| view.set_mode(Mode::Sql, cx)));
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        assert!(
            view.read(cx).session().exec().is_none(),
            "指纹对不上不得乱绑（绑错库比不绑更糟）"
        );
        let pending = seat.read(cx).pending();
        assert!(
            pending.iter().any(|signal| matches!(
                signal,
                EditorSignal::ExecutionFailed { reason, .. } if reason.contains("上次是 销售库")
            )),
            "必须说清上次是哪条连接，而不是只说不可用：{pending:?}"
        );
    });
}

/// 两条连接的诊断口：工具栏「换连接」要证明"换一条库 = 整份会话重绑"
struct TwoConnPort;

impl ConnectionPort for TwoConnPort {
    fn list(&self) -> Vec<ConnectionInfo> {
        vec![
            ConnectionInfo {
                id: "c1".to_string(),
                name: "销售库".to_string(),
                driver: "duckdb".to_string(),
                connected: true,
            },
            ConnectionInfo {
                id: "c2".to_string(),
                name: "供应库".to_string(),
                driver: "postgres".to_string(),
                connected: true,
            },
        ]
    }
    fn is_connected(&self, id: &str) -> bool {
        matches!(id, "c1" | "c2")
    }
    fn ensure_connected(&self, id: &str) -> Result<(), ContractError> {
        if matches!(id, "c1" | "c2") {
            Ok(())
        } else {
            Err(ContractError::new("没有这条连接"))
        }
    }
    fn dialect(&self, id: &str) -> Option<String> {
        match id {
            "c1" => Some("duckdb".to_string()),
            "c2" => Some("postgres".to_string()),
            _ => None,
        }
    }
    fn identity(&self, id: &str) -> Option<ConnIdentity> {
        let (label, dialect, digest, database) = match id {
            "c1" => ("销售库", "duckdb", "digest-c1", "sales"),
            "c2" => ("供应库", "postgres", "digest-c2", "supply"),
            _ => return None,
        };
        Some(ConnIdentity {
            id: id.to_string(),
            label: label.to_string(),
            dialect: dialect.to_string(),
            endpoint_digest: digest.to_string(),
            database: Some(database.to_string()),
        })
    }
}

/// 工具栏连接格换库：执行目标 / 连接方言 / 候选勾选 / 便携层钉住四处都要跟着换
///
/// 只换执行目标是不够的——方言不换，`#` 注释与反引号还按旧库上色（P0-a 同款）；
/// 便携层不换，下次打开又回到旧库。
#[gpui_kit::test]
fn switching_the_connection_rebinds_the_whole_session(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;")]));
    let meta = Rc::new(FakeMeta::default());
    let meta_port: Rc<dyn MetaPort> = meta.clone();
    let (gateway, cx) = boot_with_meta(cx, exec, Arc::clone(&file), Some(meta_port));
    gateway.attach_diagnostics(Arc::new(TwoConnPort), Arc::new(EmptyMetadata));

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                Some("c1"),
                window,
                cx,
            )
        })
        .expect("打开文件")
        .key
        .clone();

    cx.update(|window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        assert!(
            matches!(
                view.read(cx).session().exec(),
                Some(ExecTarget::Connection(conn)) if conn.as_str() == "c1"
            ),
            "前提：打开时绑在 c1"
        );
        assert_eq!(
            view.read(cx).session().executor_candidates().len(),
            2,
            "候选 = 宿主可见连接（两条都摆出来）"
        );
        assert_eq!(
            view.read(cx).session().connection_dialect(),
            Some("DuckDB"),
            "c1 的连接方言"
        );
        assert!(
            view.read(cx).right_cluster().connection_switchable(),
            "还有另一条可用连接 → 连接格能点开"
        );
        view.update(cx, |view, view_cx| {
            view.request_bind("c2".to_string(), window, view_cx);
        });
    });
    // 重绑走 `window.defer`（命令由工具栏点击同步转进来，同步 update 会撞"already being updated"）
    cx.run_until_parked();
    cx.update(|_window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        let session = view.read(cx).session();
        assert!(
            matches!(
                session.exec(),
                Some(ExecTarget::Connection(conn)) if conn.as_str() == "c2"
            ),
            "换连接要落到执行目标上：{:?}",
            session.exec()
        );
        assert_eq!(
            session.connection_dialect(),
            Some("PostgreSQL"),
            "连接方言必须跟着新绑定走"
        );
        assert!(
            view.read(cx).right_cluster().connection_switchable(),
            "两条连接里选一条之后另一条仍可切"
        );
        let bound = view
            .read(cx)
            .right_cluster()
            .executor()
            .and_then(|model| model.bound().map(|row| row.label.clone()));
        assert_eq!(bound.as_deref(), Some("供应库"), "下拉里的勾选跟着换");
    });

    // 便携层钉住新连接：只对有路径的文档写（查询面板没有跟随文件的元数据）。
    // 断言"落过一次带 c2 钉住的写"，不假定它是最后一次——`bind_session` 之后模式/语言
    // 订阅还会再写一次（真实 `MetaPort` 的 snapshot 会带回刚写下的 binding，假体不会）。
    let pinned = meta
        .docs
        .lock()
        .map(|docs| {
            docs.iter()
                .filter(|(path, _)| path == "D:/proj/a.sql")
                .filter_map(|(_, doc)| doc.binding.clone()?.pinned)
                .find(|pinned| pinned.id == "c2")
        })
        .unwrap_or(None)
        .expect("重绑要把新连接钉进便携层");
    assert_eq!(
        pinned
            .fingerprint
            .map(|fingerprint| fingerprint.endpoint_digest),
        Some("digest-c2".to_string()),
        "钉住要带端点指纹（下次打开按它认连接）"
    );
}

/// 下拉里的 id 不在宿主清单里：不绑（绑一条不存在的库等于造一份永远连不上的文档）
#[gpui_kit::test]
fn binding_to_a_connection_that_is_gone_keeps_the_old_one(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;")]));
    let (gateway, cx) = boot_with_file(cx, exec, Arc::clone(&file));
    gateway.attach_diagnostics(Arc::new(TwoConnPort), Arc::new(EmptyMetadata));

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                Some("c1"),
                window,
                cx,
            )
        })
        .expect("打开文件")
        .key
        .clone();

    // 工作台在文档挂载时就拿座订阅（`lifecycle.rs` 的 `signals`），这里按同样顺序先取座，
    // 否则 `signals` 到断言时才第一次调用，前面发出的信号就没人接。
    let seat = cx.update(|_window, cx| gateway.signals(&key, cx).expect("已开文档必须有座"));
    cx.update(|window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        view.update(cx, |view, view_cx| {
            view.request_bind("c9".to_string(), window, view_cx);
        });
    });
    cx.run_until_parked();
    // 拒因要上屏：命令出口返回 `Ran::Failed` 时排一帧把原因交给视图，
    // 视图转成 `ExecutionFailed`，工作台据此弹通知。只落 trace 等于"点了没反应"。
    cx.update(|_window, cx| {
        let pending = seat.read(cx).pending().to_vec();
        assert!(
            pending.iter().any(|signal| matches!(
                signal,
                EditorSignal::ExecutionFailed { reason, .. } if reason.contains("已不在当前清单")
            )),
            "绑不上要把原因送给界面：{pending:?}"
        );
    });
    cx.update(|_window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        assert!(
            matches!(
                view.read(cx).session().exec(),
                Some(ExecTarget::Connection(conn)) if conn.as_str() == "c1"
            ),
            "绑不上就保持原样，不是解绑也不是乱绑：{:?}",
            view.read(cx).session().exec()
        );
    });
}

/// 保存后同一份文档回到洁净：store 与视图两侧都要翻回（视图不翻回就永远显示"未保存"）
#[gpui_kit::test]
fn save_as_cleans_both_the_store_and_the_view(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/notes.md", "# 笔记")]));
    let (gateway, cx) = boot_with_file(cx, exec, Arc::clone(&file));

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    // 先制造一次真实改动
    cx.update(|window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        let state = view.read(cx).body().read(cx).state().clone();
        state.update(cx, |state, state_cx| {
            state.insert("-- tweak\n", window, state_cx)
        });
    });
    assert!(gateway.documents()[0].dirty, "改动后应是脏的");

    let target = PathBuf::from(r"D:\proj\saved.sql");
    cx.update(|_, cx| gateway.save_as(&key, &target, cx))
        .expect("另存为应成功");

    assert!(!gateway.documents()[0].dirty, "存过后 store 不得仍是脏的");
    assert!(
        !cx.update(|_, cx| gateway
            .view_of(&key)
            .expect("面板在")
            .read(cx)
            .panel()
            .dirty()),
        "视图快照也必须翻回洁净"
    );
}

/// 普通保存：写回文档**当前**路径（不换路径、不换标题），两侧脏标同帧翻回，随后关得掉
#[gpui_kit::test]
fn save_writes_back_the_current_path_and_cleans_both_sides(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;")]));
    let (gateway, cx) = boot_with_file(cx, exec, Arc::clone(&file));

    // 打开的是有路径的文件（不是查询），所以"保存"有落点
    let opened = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                None,
                window,
                cx,
            )
            .expect("打开文件")
    });
    let key = opened.key.clone();

    cx.update(|window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        let state = view.read(cx).body().read(cx).state().clone();
        state.update(cx, |state, state_cx| {
            state.insert("-- tweak\n", window, state_cx)
        });
    });
    assert!(gateway.documents()[0].dirty, "改动后应是脏的");

    let saved = cx
        .update(|_, cx| gateway.save(&key, cx))
        .expect("有路径的文档应可直接保存");
    assert_eq!(saved, PathBuf::from("D:/proj/a.sql"), "保存不得换路径");

    let writes = file.writes.lock().map(|w| w.clone()).unwrap_or_default();
    assert_eq!(writes.len(), 1, "应当只落盘一次");
    assert!(writes[0].1.contains("-- tweak"), "写出的应是编辑后的文本");

    assert!(!gateway.documents()[0].dirty, "存过后 store 不得仍是脏的");
    assert!(
        !cx.update(|_, cx| gateway
            .view_of(&key)
            .expect("面板在")
            .read(cx)
            .panel()
            .dirty()),
        "视图快照也必须翻回洁净"
    );

    cx.update(|window, cx| gateway.close(&key, window, cx))
        .expect("保存之后应当能关掉（脏拒绝已解除）");
}

/// 没有落点的文档（新建查询）：保存要明确说"先另存为"，不能替它猜文件名
#[gpui_kit::test]
fn saving_a_pathless_document_asks_for_save_as(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    cx.update(|window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        let state = view.read(cx).body().read(cx).state().clone();
        state.update(cx, |state, state_cx| state.insert("x", window, state_cx));
    });

    let error = cx
        .update(|_, cx| gateway.save(&key, cx))
        .expect_err("查询没有路径，保存必须被拒");
    assert!(
        error.to_string().contains("另存为"),
        "拒绝理由要指向另存为，实际：{error}"
    );
    // 无落点不是写盘失败：重试同一个路径不会长出路径来
    assert!(!error.is_write_failure(), "无落点不该弹重试框：{error}");
}

// ---------- 刀 B-2c-1：照磁盘重载（草稿箱冲突消解的接缝口） ----------

/// 磁盘被外部改过 → 缓冲区**整篇**换成磁盘版（不是拼接），两侧脏标同时翻回。
///
/// 为什么钉"整篇"与"翻回"两条：这个口唯一的生产用途是消解「本地有改动、磁盘也变了」的冲突，
/// 拼接会把用户没说留下的本地改动混进去，脏标不翻回则下次 close 仍被拒。
#[gpui_kit::test]
fn reload_pulls_the_disk_version_and_cleans_both_sides(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;")]));
    let (gateway, cx) = boot_with_file(cx, exec, Arc::clone(&file));

    let opened = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                None,
                window,
                cx,
            )
            .expect("打开文件")
    });
    let key = opened.key.clone();

    // 缓冲区别人改了一笔（脏），磁盘同时被另一个程序改成新版本
    cx.update(|window, cx| {
        let view = gateway.view_of(&key).expect("面板已挂");
        let state = view.read(cx).body().read(cx).state().clone();
        state.update(cx, |state, state_cx| {
            state.insert("-- local\n", window, state_cx)
        });
    });
    assert!(gateway.documents()[0].dirty, "本地改过应是脏的");
    file.put("D:/proj/a.sql", "select 2;");

    cx.update(|window, cx| gateway.reload(&key, window, cx))
        .expect("有路径的文档可以照磁盘重载");

    let text = cx
        .update(|_, cx| gateway.content(&key, cx))
        .expect("内容可读");
    assert_eq!(
        text, "select 2;",
        "缓冲区应整篇换成磁盘版，不得保留本地改动"
    );
    assert!(
        !gateway.documents()[0].dirty,
        "重载后与磁盘一致，store 不得仍脏"
    );
    assert!(
        !cx.update(|_, cx| gateway
            .view_of(&key)
            .expect("面板在")
            .read(cx)
            .panel()
            .dirty()),
        "视图脏标也必须同帧翻回"
    );
}

/// 未命名查询没有磁盘落点：重载必须明确拒绝，不能拿空文本冲掉用户的草稿
#[gpui_kit::test]
fn reloading_a_pathless_document_is_refused(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    let error = cx
        .update(|window, cx| gateway.reload(&key, window, cx))
        .expect_err("没有落点的查询不能重载");
    assert!(
        error.contains("落点"),
        "拒绝理由要说明没有磁盘版本可读，实际：{error}"
    );
}

// ---------- 刀 12：状态栏编码段（Reopen / Save with Encoding） ----------

/// `Reopen with Encoding`：按指定编码重读磁盘，整篇换缓冲区并把格式改成实际识别到的档。
///
/// 为什么让磁盘先变一版再重开：缓冲区与磁盘不同才看得出"重开真的重新读了盘"，
/// 否则内容恰好相同，就算命令没落地也照样通过。
#[gpui_kit::test]
fn reopening_with_another_encoding_rereads_the_disk_and_swaps_the_buffer(cx: &mut TestAppContext) {
    use editor_model::doc::Encoding;

    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/gbk.sql", "select 1;")]));
    let (gateway, cx) = boot_with_file(cx, exec, Arc::clone(&file));
    let key = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/gbk.sql"),
                false,
                Some("c1"),
                window,
                cx,
            )
            .expect("打开文件")
            .key
    });
    let view = gateway.view_of(&key).expect("面板在");
    file.put("D:/proj/gbk.sql", "select 2; -- 按 GBK 重读的磁盘版");

    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.request_reopen_encoding(Encoding::Gbk, window, view_cx);
        });
    });
    // 正文回写在 `window.defer` 里（命令分发退栈后才改视图，见网关注释）
    cx.run_until_parked();

    let text = cx
        .update(|_, cx| gateway.text_of(&key, cx))
        .expect("内容可读");
    assert_eq!(
        text, "select 2; -- 按 GBK 重读的磁盘版",
        "重开必须整篇换成磁盘版"
    );
    let format = cx.update(|_, cx| view.read(cx).format());
    assert_eq!(
        format.map(|format| format.encoding),
        Some(Encoding::Gbk),
        "格式要跟着换成 GBK（状态栏编码格读这一份）"
    );
    assert!(
        !cx.update(|_, _cx| gateway.documents()[0].dirty),
        "重开后与磁盘一致，store 不得仍脏"
    );
    assert!(
        !cx.update(|_, cx| view.read(cx).panel().dirty()),
        "视图脏标也必须同帧翻回"
    );
}

/// 脏缓冲区上重开必须被拒：重开等于丢弃未保存改动，宿主这一层不替用户做决定。
///
/// 拒绝原因要走到座（工作台据此弹错误通知）——只回 `Ran::Failed` 的话用户什么都看不见。
#[gpui_kit::test]
fn reopening_with_another_encoding_is_refused_while_the_buffer_is_dirty(cx: &mut TestAppContext) {
    use editor_model::doc::Encoding;
    use workbench::editor_seam::EditorSignal;

    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;")]));
    let (gateway, cx) = boot_with_file(cx, exec, file);
    let key = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                Some("c1"),
                window,
                cx,
            )
            .expect("打开文件")
            .key
    });
    let view = gateway.view_of(&key).expect("面板在");
    // 造一次真正的用户改动（`replace_text` 走内核 Change → 变更出口把 store 标脏）
    let body = cx.update(|_, cx| view.read(cx).body().clone());
    cx.update(|window, cx| {
        body.update(cx, |body, body_cx| {
            body.replace_text("select 1; -- 还没保存的改动", window, body_cx);
        });
    });
    cx.run_until_parked();
    assert!(
        cx.update(|_, _cx| gateway.documents()[0].dirty),
        "夹具前提：这次改动必须真的把文档标脏"
    );

    // 先挂座再发命令：失败原因是在 defer 里 emit 的，座必须已在订阅侧
    let seat = cx
        .update(|_, cx| gateway.signals(&key, cx))
        .expect("已开文档必须有座");
    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.request_reopen_encoding(Encoding::Utf8, window, view_cx);
        });
    });
    cx.run_until_parked();

    assert_eq!(
        cx.update(|_, cx| gateway.text_of(&key, cx))
            .expect("内容可读"),
        "select 1; -- 还没保存的改动",
        "被拒之后缓冲区一个字都不许动"
    );
    let pending = cx.update(|_, cx| seat.read(cx).pending().to_vec());
    assert!(
        pending.iter().any(|signal| matches!(
            signal,
            EditorSignal::ExecutionFailed { reason, .. } if reason.contains("未保存改动")
        )),
        "拒绝原因要走到座（工作台据此弹通知），实际：{pending:?}"
    );
}

/// `Save with Encoding`：按所选编码写回当前路径、正文取视图此刻的内容、换行沿用原值。
///
/// 三件事一起钉：写出来的**编码**是所选档、写出来的**正文**是缓冲区里的当前文本、
/// 写完后文档的磁盘格式与脏标一起更新（否则下次普通保存又回到旧编码 / 状态栏仍说脏）。
#[gpui_kit::test]
fn saving_with_another_encoding_writes_with_it_and_keeps_the_text(cx: &mut TestAppContext) {
    use editor_model::doc::{Encoding, Newline};

    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;")]));
    let (gateway, cx) = boot_with_file(cx, exec, Arc::clone(&file));
    let key = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                Some("c1"),
                window,
                cx,
            )
            .expect("打开文件")
            .key
    });
    let view = gateway.view_of(&key).expect("面板在");
    // 缓冲里改成"用户想存出去的那一版"（走内核 Change：脏标与正文都变）
    let body = cx.update(|_, cx| view.read(cx).body().clone());
    cx.update(|window, cx| {
        body.update(cx, |body, body_cx| {
            body.replace_text("select 2; -- 用 GBK 存", window, body_cx);
        });
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.request_save_encoding(Encoding::Gbk, window, view_cx);
        });
    });
    cx.run_until_parked();

    let format = file
        .write_formats
        .lock()
        .expect("锁没坏")
        .last()
        .cloned()
        .expect("应以所选编码写过盘");
    assert_eq!(format.0, "D:/proj/a.sql", "写回的是文档当前路径");
    assert_eq!(format.1.encoding, Encoding::Gbk, "落盘编码必须是所选的 GBK");
    assert_eq!(
        format.1.newline,
        Newline::Lf,
        "换行沿用原来那一档，不跟着一起换"
    );
    assert_eq!(
        file.written("D:/proj/a.sql").as_deref(),
        Some("select 2; -- 用 GBK 存"),
        "写出去的是缓冲区此刻的正文"
    );
    let now = cx.update(|_, cx| view.read(cx).format());
    assert_eq!(
        now.map(|format| format.encoding),
        Some(Encoding::Gbk),
        "写完文档格式要换成 GBK（否则下次普通保存又回 UTF-8）"
    );
    assert!(
        !cx.update(|_, _cx| gateway.documents()[0].dirty),
        "写盘成功即与磁盘一致，脏标翻回"
    );
}

// ---------- 执行入口（M6a-3-5-2） ----------
// 这些用例只钉"命令 → 提交了什么"：取段（选区 / 光标所在语句 / 整篇）与落位（NewSet）
// 是执行入口独有的判断，后面落库与出面由 3-5-1 的泵用例负责。

/// 走真实命令出口：从视图实体按一次工具栏（与 `chrome` 里的回调同一条路）
fn press(
    gateway: &Rc<AppEditorGateway>,
    key: &DocKey,
    tag: &'static str,
    cx: &mut gpui_kit::VisualTestContext,
) {
    let view = gateway.view_of(key).expect("面板已挂");
    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| view.fire(tag, window, view_cx));
    });
}

/// 当前已有的窗口数
///
/// 独立窗口（血缘 / 方言转换）在 headless 下不会进入测试自己那扇窗的元素树，
/// `debug_bounds` 查不到；「命令是否真的开了窗」用窗口数增长来钉。
fn open_window_count(cx: &mut gpui_kit::VisualTestContext) -> usize {
    cx.update(|_window, cx| cx.windows().len())
}

/// 已提交的请求（取最近一条；没有就 panic 指明"一条都没提交"）
fn last_submitted(exec: &Arc<FakeExec>) -> ExecRequest {
    exec.submitted
        .lock()
        .expect("锁没坏")
        .last()
        .cloned()
        .expect("应当提交过一条")
}

// ---------- 刀 B-1b：宿主类文档命令都交到工作台的文档命令口 ----------

/// 宿主类文档命令（打开 / 保存 / 另存为 / 关闭 / 历史）**都不在本网关落地**，只按标签转交工作台。
///
/// 为什么钉这条：面板把 `doc.*` / `panel.close` 当宿主命令交出来，而落点（系统文件对话框、
/// 「当前是哪份文档」、未保存三态确认）全在工作台。工作台不许 import 编辑器动作类型
/// （门禁 ② 之三），两边只能靠标签对齐——这张表就是那个契约的可执行版本。
/// 未装口时必须记成"未接线"（`Ran::Unrouted`），不能假装做完。
#[gpui_kit::test]
fn host_document_commands_are_handed_to_the_workbench_port(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());
    let key: DocKey = cx.update(|window, cx| {
        gateway
            .open_query("select 1;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });

    // ① 口未装：命令被吞成"未接线"，绝不误当执行命令提交
    press(&gateway, &key, "doc.save", cx);
    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "文档命令不该提交 SQL 执行"
    );

    // ② 装口后：五条逐条按标签转交，且执行通道依旧干净
    let seen: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let seen_in = Rc::clone(&seen);
    let port: workbench::editor_seam::DocCommandPort = Rc::new(
        move |tag: &'static str, _window: &mut Window, _cx: &mut gpui_kit::App| {
            seen_in.borrow_mut().push(tag);
        },
    );
    gateway.attach_doc_commands(Rc::new(RefCell::new(Some(port))));

    for tag in [
        "doc.open",
        "doc.save",
        "doc.save-as",
        "panel.close",
        "view.history",
    ] {
        press(&gateway, &key, tag, cx);
    }

    assert_eq!(
        *seen.borrow(),
        vec![
            "doc.open",
            "doc.save",
            "doc.save-as",
            "panel.close",
            "view.history"
        ],
        "每条都要按原标签交到工作台（历史面板的 tab 挂载只在那一边做得到）"
    );
    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "转交文档命令不得顺手提交执行"
    );
}

// ---------- 刀 7：血缘 / SQL 资源 = 宿主直开静态对话框，不走执行通道 ----------

/// 两条 `sql.*` 命令在 `run_command` 里被**前置拦截**：services 算快照、宿主开对话框，
/// 一次执行也不提交。钉这条是因为它们与 `run.*` 共用同一个 sink 出口——若拦截写在
/// `RunCommand::parse` 之后，标签会先被当执行命令解析或落进"未认领"，按钮看着能点、
/// 点了却什么也不发生。
#[gpui_kit::test]
fn static_analysis_commands_open_a_dialog_and_never_reach_the_exec_channel(
    cx: &mut TestAppContext,
) {
    // 对话框走 `WindowExt::open_dialog`，需要组件层先 init（否则 `Root` 报
    // "component window state is missing"）；既有的窗口用例都没开过弹层，故这里自己装。
    cx.update(gpui_kit::component::init);
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());
    let key: DocKey = cx.update(|window, cx| {
        gateway
            .open_query(
                "select amount * 2 as doubled from orders o",
                false,
                Some("c1"),
                window,
                cx,
            )
            .expect("打开查询")
    });

    press(&gateway, &key, "sql.resources", cx);
    assert!(
        cx.debug_bounds("sql-resources-body").is_some(),
        "资源清单对话框应当已经开出来"
    );
    let before = open_window_count(cx);
    press(&gateway, &key, "sql.lineage", cx);
    // 0.13 起 `open_window` 是异步的（`Task<Result<WindowHandle>>`），窗口在任务被
    // 调度后才落进 `cx.windows`；断言前要把执行器跑到静止。
    cx.run_until_parked();
    // 血缘是**独立窗口**（2026-12-04 起），headless 的 `debug_bounds` 只看测试自己那扇窗
    assert_eq!(open_window_count(cx), before + 1, "血缘窗口应当已经开出来");
    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "两个静态面板都不该提交 SQL 执行"
    );
}

/// 这三格都不依赖连接器：文档**没有绑定任何连接**（`conn = None`）时也要能点开。
///
/// 依据：两条静态清单由解析器算（方言认不出退 Ansi），转译只管正文写法；三者都不需要
/// 执行器。钉这条是因为"没连库 → 按钮灰"是最容易凭直觉加上的门禁，而它会让用户以为
/// 功能坏了（按钮看着在、点了没反应的那种更糟）。
#[gpui_kit::test]
fn static_analysis_commands_need_no_connection(cx: &mut TestAppContext) {
    cx.update(gpui_kit::component::init);
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());
    let key: DocKey = cx.update(|window, cx| {
        gateway
            .open_query(
                "select amount * 2 as doubled from orders o",
                false,
                None,
                window,
                cx,
            )
            .expect("无连接也要能打开查询")
    });

    press(&gateway, &key, "sql.resources", cx);
    assert!(
        cx.debug_bounds("sql-resources-body").is_some(),
        "资源清单是静态解析，没有连接也能开"
    );
    // 血缘 / 方言转换是**独立窗口**（不是弹窗）：headless 的 `debug_bounds` 只看测试自己那扇窗，
    // 所以这里钉「多了一扇窗」这个事实，而不是某个选择器。
    let before = open_window_count(cx);
    press(&gateway, &key, "sql.lineage", cx);
    cx.run_until_parked();
    assert_eq!(
        open_window_count(cx),
        before + 1,
        "血缘是静态解析，没有连接也能开出一扇窗"
    );
    let before = open_window_count(cx);
    press(&gateway, &key, "sql.translate", cx);
    cx.run_until_parked();
    assert_eq!(
        open_window_count(cx),
        before + 1,
        "转译的源方言退回 Ansi 即可，没有连接也能开出一扇窗"
    );
    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "三条都不该提交 SQL 执行"
    );
}

/// 方言转译：命令只开预览窗（换正文要用户点「替换正文」），执行通道一条都不收。
///
/// 为什么钉这条：转译是"会改文档"的命令，最容易顺手接成"打开即替换"或"顺带执行"；
/// 这里证明它停在预览层。
#[gpui_kit::test]
fn translate_opens_a_preview_and_never_reaches_the_exec_channel(cx: &mut TestAppContext) {
    cx.update(gpui_kit::component::init);
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());
    let key: DocKey = cx.update(|window, cx| {
        gateway
            .open_query("select `a` from t", false, Some("c1"), window, cx)
            .expect("打开查询")
    });

    let before = open_window_count(cx);
    press(&gateway, &key, "sql.translate", cx);
    cx.run_until_parked();
    assert_eq!(
        open_window_count(cx),
        before + 1,
        "转译预览窗应当已经开出来（独立窗口）"
    );
    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "转译只预览，不该提交 SQL 执行"
    );
}

#[gpui_kit::test]
fn picking_a_dialect_in_the_status_bar_opens_the_translate_preview(cx: &mut TestAppContext) {
    cx.update(gpui_kit::component::init);
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());
    let key: DocKey = cx.update(|window, cx| {
        gateway
            .open_query("select `a` from t", false, Some("c1"), window, cx)
            .expect("打开查询")
    });

    // 状态栏点的是「另一个方言」：走 `request_dialect`（picker 的回调就是这一条）
    let view = gateway.view_of(&key).expect("面板已挂");
    let before = open_window_count(cx);
    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            let current = view.dialect().map(|choice| choice.slug.clone());
            let target = view
                .dialects()
                .iter()
                .find(|choice| choice.selectable && Some(&choice.slug) != current.as_ref())
                .cloned()
                .expect("候选表里必须有别的可选方言");
            view.request_dialect(target, window, view_cx);
        });
    });
    // 异步开窗：把执行器跑到静止，窗口才落进 `cx.windows`。
    cx.run_until_parked();

    assert_eq!(
        open_window_count(cx),
        before + 1,
        "换方言必须先开预览窗（确认前方言不换；预览是独立窗口）"
    );
    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "转译只预览，不该提交 SQL 执行"
    );
}

/// 5b-3 第 3 项：连接方言要随会话快照进状态栏——文档方言改了、连接没变，左段必须对照
#[gpui_kit::test]
fn the_status_bar_contrasts_the_connection_dialect_after_the_document_dialect_changes(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::component::init);
    let exec = Arc::new(FakeExec::default());
    // 连接 c1 的方言是 mysql：打开时文档方言与它一致，左段不该出对照段
    let (gateway, cx) = boot_with_dialect(cx, exec.clone(), "mysql");
    let key: DocKey = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    let view = gateway.view_of(&key).expect("面板已挂");

    cx.update(|_window, cx| {
        let model = view.read(cx).status(cx);
        let left = model
            .text_for(editor_ui::chrome::status_bar::Slot::Left)
            .unwrap_or_default();
        assert!(
            left.contains("MySQL") && !left.contains("连接"),
            "一致时不该出对照段：{left}"
        );
    });

    // 文档方言改到 PostgreSQL（连接仍是 mysql）：左段要各摆一份并给警告色
    cx.update(|_window, cx| {
        view.update(cx, |view, view_cx| {
            let target = view
                .dialects()
                .iter()
                .find(|choice| choice.slug == "postgres" && choice.selectable)
                .cloned()
                .expect("候选表里必须有 PostgreSQL");
            view.set_dialect(target, view_cx);
        });
    });

    cx.update(|_window, cx| {
        let model = view.read(cx).status(cx);
        let left = model
            .text_for(editor_ui::chrome::status_bar::Slot::Left)
            .unwrap_or_default();
        assert!(
            left.contains("PostgreSQL") && left.contains("连接 MySQL"),
            "不一致时文档方言与连接方言都要摆出来：{left}"
        );
        assert_eq!(
            model.tone_for(editor_ui::chrome::status_bar::Slot::Left),
            editor_ui::chrome::status_bar::Tone::Warning,
            "对照段把左段压到警告色"
        );
    });
}

#[gpui_kit::test]
fn executing_takes_the_statement_under_the_caret_not_the_whole_document(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;\nselect 2;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    press(&gateway, &key, "run.execute", cx);

    let request = last_submitted(&exec);
    assert_eq!(
        exec.submitted.lock().expect("锁没坏").len(),
        1,
        "只该提交一条"
    );
    assert_eq!(request.code(), "select 1", "光标在文首，跑第一条");
    assert_eq!(
        request.placement(),
        editor_model::result::Placement::Replace,
        "普通运行默认替换当前结果页（口径 A）；无结果宿主时等同首跑，空槽自建第一份"
    );
    assert_eq!(request.document().as_str(), key.as_str(), "归属不能错");

    // 光标挪到第二句：同一份文本再按一次，提交的必须是第二条
    cx.update(|window, cx| gateway.reveal(&key, 1, 0, window, cx))
        .expect("定位第二行");
    press(&gateway, &key, "run.execute", cx);
    let request = last_submitted(&exec);
    assert_eq!(request.code(), "select 2", "跟着光标走");
    assert_eq!(
        exec.submitted.lock().expect("锁没坏").len(),
        2,
        "两次执行两条请求"
    );
}

#[gpui_kit::test]
fn execute_all_takes_the_whole_document(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;\nselect 2;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    press(&gateway, &key, "run.execute-all", cx);

    let request = last_submitted(&exec);
    assert_eq!(request.code(), "select 1;\nselect 2;", "整篇，不丢语句");
    assert_eq!(
        request.placement(),
        editor_model::result::Placement::Replace,
        "执行全部同属普通运行：默认替换当前页（钉住才新开）"
    );
}

// ---------- 刀 D-4：分析模式的「全部运行」按 `# %%` 逐格排程 ----------
//
// 这条链有三段：命令 → 排程器（`NotebookRunner`）→ 终态续跑（泵的 `advance_sink`）。
// 夹具因此要三样都在：能解析内核的端口（否则第一格就被拒）、真回执泵（`advance_sink` 的
// 调用方）、以及能把终态塞进事件队列的 `FakeExec`。

/// 一格交出去、终态到账再交下一格；说明格与空格不排；发完为止不多发一条
#[gpui_kit::test]
fn execute_all_hands_the_cells_out_one_at_a_time(cx: &mut TestAppContext) {
    let note = "# %% 第一格\nprint(1)\n# %% [markdown] 说明\n这不是代码\n# %% 第三格\nprint(2)\n";
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/notes.md", note)]));
    let meta = Rc::new(FakeMeta::default());
    if let Ok(mut portable) = meta.portable.lock() {
        portable.language = Some("python".to_string());
        portable.mode = Some("analysis".to_string());
    }
    let meta_port: Rc<dyn MetaPort> = meta.clone();
    let (gateway, cx) = boot_with_kernel(cx, exec.clone(), Arc::clone(&file), Some(meta_port));

    // 回执泵：与 `editor_install` 同一条接线（弱引用捕获网关，避免 Rc 环）
    let store = Rc::new(RefCell::new(
        rds_app::editor_result_store::EditorResultStore::new(),
    ));
    let pump = Rc::new(RefCell::new(rds_app::editor_exec_pump::ExecPump::new(
        exec.clone(),
        store,
    )));
    {
        let weak = Rc::downgrade(&gateway);
        pump.borrow_mut()
            .set_advance_sink(Rc::new(move |id, handle, kind, reason| {
                if let Some(gateway) = weak.upgrade() {
                    gateway.advance_batch_queue(id, handle, kind, reason);
                }
            }));
    }
    gateway.attach_pump(Rc::clone(&pump));

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/notes.md"),
                false,
                None,
                window,
                cx,
            )
        })
        .expect("打开笔记")
        .key
        .clone();
    cx.update(|_window, cx| {
        assert_eq!(
            gateway
                .view_of(&key)
                .expect("面板已挂")
                .read(cx)
                .spec()
                .shape,
            Shape::Cells,
            "前提：这份文档是单元序列（便携层模式覆盖生效）"
        );
    });

    press(&gateway, &key, "run.execute-all", cx);
    assert_eq!(submitted_codes(&exec), vec!["print(1)\n"], "先只交第一格");
    assert_eq!(last_submitted(&exec).handle(), "cell-0-1", "句柄带着格号");

    // 进度账在开跑时就有数：`total` 是**排进去的格数**（3 格切分里说明格不排 → 2）
    let document = DocumentId::new(key.as_str());
    let progress = pump.borrow().cells().borrow().run(&document);
    assert_eq!(
        progress.map(|run| (run.done, run.total, run.stopped)),
        Some((0, 2, false)),
        "开跑：一格都还没收终态"
    );

    // 第一格失败：默认策略是"不中断"，照样交下一格
    exec.finish(
        &last_submitted(&exec),
        editor_model::result::Outcome::Error("boom".into()),
    );
    cx.update(|_window, cx| pump.borrow_mut().pump(cx));
    assert_eq!(
        submitted_codes(&exec),
        vec!["print(1)\n", "print(2)\n"],
        "说明格（第 2 格）不排，下一格是第 3 格"
    );
    assert_eq!(last_submitted(&exec).handle(), "cell-2-2", "跳过了说明格");
    assert_eq!(
        pump.borrow()
            .cells()
            .borrow()
            .run(&document)
            .map(|run| run.done),
        Some(1),
        "失败也算跑过一格"
    );

    // 最后一格跑完：不再凭空提交
    exec.finish(
        &last_submitted(&exec),
        editor_model::result::Outcome::Message("ok".into()),
    );
    cx.update(|_window, cx| pump.borrow_mut().pump(cx));
    assert_eq!(submitted_codes(&exec).len(), 2, "排完就停，不多发一条");
    assert_eq!(
        pump.borrow().cells().borrow().run(&document),
        None,
        "整批跑完：进度摘掉，状态栏不留\"已跑 2/2\""
    );

    // 格账里两张卡各就各位（失败原文原样留着，不加工）
    let pump = pump.borrow();
    let cells = pump.cells().borrow();
    let cards = cells.cells(&document);
    assert_eq!(
        cards.iter().map(|card| card.index).collect::<Vec<_>>(),
        vec![0, 2],
        "跳过的说明格不该有卡"
    );
    assert!(
        matches!(
            cards[0].state,
            rds_app::editor_cell_outputs::CellState::Failed(ref reason) if reason == "boom"
        ),
        "第一格的失败原文原样进账：{:?}",
        cards[0].state
    );
    assert!(
        matches!(
            cards[1].state,
            rds_app::editor_cell_outputs::CellState::Done { .. }
        ),
        "第二张卡是成功的：{:?}",
        cards[1].state
    );
}

// ---------- 刀 D-8：「遇错即停」开关 ----------
//
// 开关位在宿主（`Entry::stop_on_error`），读它的是「全部运行」建排程器那一步。
// 默认仍是"一格失败照跑下一格"（既有行为不动），打开才切 `BatchPolicy::StopOnError`。

/// 开关打开后：第一格失败就不再交下一格，进度账留成"已停止"
#[gpui_kit::test]
fn stop_on_error_makes_run_all_stop_at_the_first_failure(cx: &mut TestAppContext) {
    use editor_model::ids::DocumentId;

    let note = "# %% 第一格\nprint(1)\n# %% 第二格\nprint(2)\n";
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/stop.md", note)]));
    let meta = Rc::new(FakeMeta::default());
    if let Ok(mut portable) = meta.portable.lock() {
        portable.language = Some("python".to_string());
        portable.mode = Some("analysis".to_string());
    }
    let meta_port: Rc<dyn MetaPort> = meta.clone();
    let (gateway, cx) = boot_with_kernel(cx, exec.clone(), Arc::clone(&file), Some(meta_port));
    let pump = attach_test_pump(&gateway, &exec);

    let key = cx
        .update(|window, cx| {
            gateway.open_file(
                std::path::Path::new("D:/proj/stop.md"),
                false,
                None,
                window,
                cx,
            )
        })
        .expect("打开笔记")
        .key
        .clone();
    let document = DocumentId::new(key.as_str());

    // 默认关：菜单勾选态是面板快照，开跑前必须是"未勾选"
    cx.update(|_window, cx| {
        assert!(
            !gateway
                .view_of(&key)
                .expect("面板已挂")
                .read(cx)
                .panel()
                .stop_on_error(),
            "默认不中断"
        );
    });

    press(&gateway, &key, "run.toggle-stop-on-error", cx);
    // 开关位回写面板走 window.defer（与 sql.tx 同一个坑），退栈后才落
    cx.run_until_parked();
    cx.update(|_window, cx| {
        assert!(
            gateway
                .view_of(&key)
                .expect("面板已挂")
                .read(cx)
                .panel()
                .stop_on_error(),
            "按一下要回写到面板（菜单勾选态读它）"
        );
    });

    press(&gateway, &key, "run.execute-all", cx);
    assert_eq!(submitted_codes(&exec), vec!["print(1)\n"], "先只交第一格");
    assert_eq!(
        pump.borrow()
            .cells()
            .borrow()
            .run(&document)
            .map(|run| run.total),
        Some(2),
        "两格都排了"
    );

    // 第一格失败：开关已开 → 不再交第二格
    exec.finish(
        &last_submitted(&exec),
        editor_model::result::Outcome::Error("boom".into()),
    );
    cx.update(|_window, cx| pump.borrow_mut().pump(cx));
    assert_eq!(
        submitted_codes(&exec),
        vec!["print(1)\n"],
        "遇错即停：第二格不许再发出去"
    );
    let progress = pump.borrow().cells().borrow().run(&document);
    assert_eq!(
        progress.map(|run| (run.done, run.stopped)),
        Some((1, true)),
        "进度账留成「已跑 1/2 · 已停止」"
    );

    // 再按一次开关回到"照跑"，避免下一批被上一批的口径拖住
    press(&gateway, &key, "run.toggle-stop-on-error", cx);
    // 开关位回写面板走 window.defer（与 sql.tx 同一个坑），退栈后才落
    cx.run_until_parked();
    cx.update(|_window, cx| {
        assert!(
            !gateway
                .view_of(&key)
                .expect("面板已挂")
                .read(cx)
                .panel()
                .stop_on_error(),
            "再按一下关掉"
        );
    });
}

// ---------- 刀 D-6：停止执行 ----------
//
// 两件事分开验：① 中断请求真的发到了通道、句柄对得上；② 终态到账后句柄摘掉，
// 下一拍再按停止不会再指向一条已经结束的执行。排程（批量 / 逐格）另有一条用例。

/// 给网关接上真回执泵（与 `editor_install` 同一条接线：终态 → 泵 → `advance_batch_queue`）
fn attach_test_pump(
    gateway: &Rc<AppEditorGateway>,
    exec: &Arc<FakeExec>,
) -> Rc<RefCell<rds_app::editor_exec_pump::ExecPump>> {
    let store = Rc::new(RefCell::new(
        rds_app::editor_result_store::EditorResultStore::new(),
    ));
    let pump = Rc::new(RefCell::new(rds_app::editor_exec_pump::ExecPump::new(
        exec.clone(),
        store,
    )));
    {
        let weak = Rc::downgrade(gateway);
        pump.borrow_mut()
            .set_advance_sink(Rc::new(move |id, handle, kind, reason| {
                if let Some(gateway) = weak.upgrade() {
                    gateway.advance_batch_queue(id, handle, kind, reason);
                }
            }));
    }
    gateway.attach_pump(Rc::clone(&pump));
    pump
}

#[gpui_kit::test]
fn stop_asks_the_channel_to_cancel_the_run_in_flight(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());
    let pump = attach_test_pump(&gateway, &exec);

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    press(&gateway, &key, "run.execute", cx);
    let submitted = last_submitted(&exec);

    press(&gateway, &key, "run.cancel", cx);
    let cancelled = exec.cancelled.lock().expect("锁没坏").clone();
    assert_eq!(cancelled.len(), 1, "按一次只发一条中断");
    assert_eq!(cancelled[0].0, key.as_str(), "中断必须落在这份文档上");
    assert_eq!(
        cancelled[0].1,
        submitted.handle(),
        "中断的句柄必须是刚提交出去的那条"
    );

    // 终态到账 → 句柄摘掉：再按停止不指向一条已经结束的执行
    exec.finish(&submitted, editor_model::result::Outcome::Cancelled);
    cx.update(|_window, cx| pump.borrow_mut().pump(cx));
    press(&gateway, &key, "run.cancel", cx);
    assert_eq!(
        exec.cancelled.lock().expect("锁没坏").len(),
        1,
        "已经结束的那条不该再收到第二条中断请求"
    );
}

#[gpui_kit::test]
fn stop_also_drops_the_rest_of_a_batch_queue(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());
    let pump = attach_test_pump(&gateway, &exec);

    let key = cx.update(|window, cx| {
        gateway
            .open_query(
                "select 1;\nselect 2;\nselect 3;",
                false,
                Some("c1"),
                window,
                cx,
            )
            .expect("打开查询")
    });
    press(&gateway, &key, "run.execute-batch", cx);
    assert_eq!(submitted_codes(&exec), vec!["select 1"], "先只交第一条");

    press(&gateway, &key, "run.cancel", cx);
    assert_eq!(
        exec.cancelled.lock().expect("锁没坏").len(),
        1,
        "在飞那条要中断"
    );

    // 中断后的终态到账：队列已被摘掉，后面两条不该再发出去
    exec.finish(
        &last_submitted(&exec),
        editor_model::result::Outcome::Cancelled,
    );
    cx.update(|_window, cx| pump.borrow_mut().pump(cx));
    assert_eq!(
        submitted_codes(&exec),
        vec!["select 1"],
        "停止之后不再交下一条"
    );
}

// ---------- M7-F-4 `ExecBatch`：整篇切语句、逐条提交 ----------
// 批执行的路是"提交一条 → 回执到账 → 再提交下一条"：这里不用真通道（`FakeExec` 不产回执），
// 直接调续跑口 `advance_batch_queue` 模拟"这条的终态信封到了"，钉住**不并发**与队列耗尽。

/// 已提交请求的 SQL 原文（顺序 = 提交顺序）
fn submitted_codes(exec: &Arc<FakeExec>) -> Vec<String> {
    exec.submitted
        .lock()
        .expect("锁没坏")
        .iter()
        .map(|request| request.code().to_string())
        .collect()
}

#[gpui_kit::test]
fn batch_execution_submits_every_statement_one_at_a_time(cx: &mut TestAppContext) {
    use editor_model::ids::DocumentId;

    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());

    let key = cx.update(|window, cx| {
        gateway
            .open_query(
                "select 1;\nselect 2;\nselect 3;",
                false,
                Some("c1"),
                window,
                cx,
            )
            .expect("打开查询")
    });
    press(&gateway, &key, "run.execute-batch", cx);
    assert_eq!(
        submitted_codes(&exec),
        vec!["select 1"],
        "先只发第一条：同一会话不能并发跑语句"
    );
    assert_eq!(
        exec.submitted.lock().expect("锁没坏")[0].placement(),
        editor_model::result::Placement::NewSet,
        "每条各占一个结果集"
    );

    let document = DocumentId::new(key.as_str());
    terminal(&gateway, &document);
    assert_eq!(
        submitted_codes(&exec),
        vec!["select 1", "select 2"],
        "上一条的终态到了才发下一条"
    );

    terminal(&gateway, &document);
    assert_eq!(
        submitted_codes(&exec),
        vec!["select 1", "select 2", "select 3"]
    );

    // 队列空了：再推也不会凭空多提交
    terminal(&gateway, &document);
    assert_eq!(submitted_codes(&exec).len(), 3, "队列耗尽后不再提交");
}

/// 模拟"泵收到一条终态信封"（SQL 批执行只关心"这条到账了"：句柄与种类它都不看）
fn terminal(gateway: &Rc<AppEditorGateway>, document: &DocumentId) {
    gateway.advance_batch_queue(
        document,
        "run-1",
        editor_model::result::ResultKind::Message,
        "",
    );
}

#[gpui_kit::test]
fn a_batch_without_runnable_statements_is_refused(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());

    for text in ["", "-- 只有注释\n/* 还是注释 */"] {
        let key = cx.update(|window, cx| {
            gateway
                .open_query(text, false, Some("c1"), window, cx)
                .expect("打开查询")
        });
        press(&gateway, &key, "run.execute-batch", cx);
    }

    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "没有可执行语句时不提交任何一条（不拿空串 / 注释去 prepare）"
    );
}

// ---------- M7-F-4a：工具栏目录里补的四条命令 ----------
// 四条都只是"命令 → 取哪一段"的差别：选区 / 光标语句的取舍在 `editor_run`，这里钉住
// 命令标签确实接到了那条路上（标签拼错就会退回 `Ran::Unrouted`，一条都不会提交）。

/// 选中整篇（光标被内核放到选区尾端），然后按「执行选区」
fn select_everything(
    gateway: &Rc<AppEditorGateway>,
    key: &DocKey,
    cx: &mut gpui_kit::VisualTestContext,
) {
    // 顺序必须"先光标后选区"：内核的 `set_cursor_position` 会清掉选区，反过来选区就没了
    cx.update(|window, cx| gateway.reveal(key, 1, 0, window, cx))
        .expect("定位第二行");
    let view = gateway.view_of(key).expect("面板已挂");
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.body()
                .update(cx, |body, cx| body.select_range(0, 20, cx));
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_explicit_selection_command_takes_only_the_selection(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;\nselect 2;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    select_everything(&gateway, &key, cx);
    press(&gateway, &key, "run.execute-selection", cx);

    let request = last_submitted(&exec);
    assert_eq!(request.code(), "select 1;\nselect 2;", "选区就是提交内容");
    assert_eq!(
        request.placement(),
        editor_model::result::Placement::Replace,
        "执行选区同属普通运行：默认替换当前页"
    );
    assert_eq!(
        exec.submitted.lock().expect("锁没坏").len(),
        1,
        "只提交一条"
    );
}

#[gpui_kit::test]
fn execute_current_ignores_the_selection_and_runs_the_caret_statement(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;\nselect 2;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    // 同一份夹具里选区覆盖整篇：主执行会吃选区，显式「执行当前语句」必须不吃
    select_everything(&gateway, &key, cx);
    press(&gateway, &key, "run.execute", cx);
    assert_eq!(
        last_submitted(&exec).code(),
        "select 1;\nselect 2;",
        "夹具前提：主执行走选区"
    );
    press(&gateway, &key, "run.execute-current", cx);
    let current = last_submitted(&exec);
    assert_eq!(
        current.code(),
        "select 2",
        "光标在文末（选区尾端）：只跑光标那条语句，选区不参与"
    );
    assert_eq!(
        current.placement(),
        editor_model::result::Placement::Replace,
        "执行当前语句同属普通运行：默认替换当前页"
    );
}

#[gpui_kit::test]
fn the_selection_command_is_refused_when_nothing_is_selected(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;\nselect 2;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    press(&gateway, &key, "run.execute-selection", cx);

    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "没有选区就不提交：显式命令不回退到光标语句"
    );
}

#[gpui_kit::test]
fn execute_new_set_uses_the_main_target_and_lands_in_a_new_set(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;\nselect 2;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    // 光标在文首、无选区：取段口径与主执行一致（第一条语句）
    press(&gateway, &key, "run.execute-new-set", cx);

    let request = last_submitted(&exec);
    assert_eq!(request.code(), "select 1", "取段同主执行：光标所在语句");
    assert_eq!(
        request.placement(),
        editor_model::result::Placement::NewSet,
        "显式「追加结果页」恒新开，不看活动页是否钉住"
    );
    assert_eq!(request.document().as_str(), key.as_str(), "归属不能错");
}

/// 执行计划：前缀是**方言的函数**，取段仍与主执行一致；结果落新结果集与原结果并排看
#[gpui_kit::test]
fn explain_wraps_the_statement_with_the_dialect_prefix(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot_with_dialect(cx, exec.clone(), "duckdb");

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;\nselect 2;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    press(&gateway, &key, "run.explain", cx);

    let request = last_submitted(&exec);
    assert_eq!(
        request.code(),
        "EXPLAIN select 1",
        "光标在文首：取第一条语句，前面加方言前缀"
    );
    assert_eq!(
        request.placement(),
        editor_model::result::Placement::NewSet,
        "计划落新结果集：与上一条普通结果并排比对才有用"
    );
    assert_eq!(
        exec.submitted.lock().expect("锁没坏").len(),
        1,
        "只提交一条"
    );
}

/// 本刀不覆盖的方言（MSSQL / Oracle 要多条下发，超出「前缀 + 语句」的形态）必须**明确拒绝**：
/// 不拼一条必然报错的 SQL，也不假装成功
#[gpui_kit::test]
fn explain_is_refused_for_a_dialect_out_of_scope(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot_with_dialect(cx, exec.clone(), "mssql");

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    press(&gateway, &key, "run.explain", cx);

    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "方言不支持时不许下发任何东西"
    );
}

#[gpui_kit::test]
fn an_empty_document_is_refused_without_submitting_anything(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());

    let key = cx.update(|window, cx| {
        gateway
            .open_query("", false, Some("c1"), window, cx)
            .expect("打开空查询")
    });
    press(&gateway, &key, "run.execute", cx);
    press(&gateway, &key, "run.execute-all", cx);
    press(&gateway, &key, "run.script", cx);

    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "空文档没有可执行内容：提示，不提交"
    );
}

/// 未绑定连接的文档：命令走到底，在适配器闸上被拒——**不提交**，也不 panic
#[gpui_kit::test]
fn a_document_without_a_connection_is_refused_at_the_adapter_gate(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;")]));
    let (gateway, cx) = boot_with_file(cx, exec.clone(), Arc::clone(&file));

    let opened = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                None,
                window,
                cx,
            )
            .expect("打开文件")
    });
    let key = opened.key;
    press(&gateway, &key, "run.execute", cx);
    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "没有连接就没有提交动作"
    );
}

/// 泵已接上时，执行入口必须把这份文档登记进泵（否则回执到了没人收）
#[gpui_kit::test]
fn a_submission_registers_the_document_with_the_pump(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());
    let service: Arc<dyn ExecService> = exec.clone();
    let pump = Rc::new(RefCell::new(rds_app::editor_exec_pump::ExecPump::new(
        service,
        gateway.result_store(),
    )));
    gateway.attach_pump(Rc::clone(&pump));

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    assert!(
        pump.borrow().documents().is_empty(),
        "还没执行时泵里不该有登记"
    );
    press(&gateway, &key, "run.execute", cx);
    assert_eq!(
        pump.borrow().documents().len(),
        1,
        "执行后这份文档必须登记进泵"
    );
    assert_eq!(pump.borrow().documents()[0].as_str(), key.as_str());

    // 再按一次不产生第二条登记（同一文档收敛成一条）
    press(&gateway, &key, "run.execute", cx);
    assert_eq!(pump.borrow().documents().len(), 1, "同文档不得重复登记");
}

// ---------- M6a-3-4b-2b：结果区请求 → 执行通道 ----------

/// 往这份文档的结果槽里摆一条结果（刷新 / 按条件重查都要有东西可重跑）
fn seed_result(gateway: &Rc<AppEditorGateway>, key: &DocKey, sql: &str, connection: &str) {
    use editor_model::ids::DocumentId;
    use result_panel::store::{ResultEntry, ResultPlacement};
    let document = DocumentId::new(key.as_str());
    let item = ResultEntry::success(
        document,
        sql.to_string(),
        5,
        false,
        vec!["a".to_string()],
        vec![vec!["1".to_string()]],
    )
    .with_connection(Some(connection.to_string()));
    gateway
        .result_store()
        .borrow_mut()
        .store_mut()
        .push(item, ResultPlacement::Replace, None);
}

/// 把请求投给宿主并立刻分派（不走渲染帧：测试里没有绘制循环）
fn deliver(
    gateway: &Rc<AppEditorGateway>,
    key: &DocKey,
    request: result_panel::ports::ResultRequest,
    cx: &mut gpui_kit::VisualTestContext,
) {
    let host = gateway.host_of(key).expect("SQL 文档有结果区");
    cx.update(|window, app| {
        host.update(app, |host, host_cx| host.request(request, host_cx));
        host.update(app, |host, host_cx| {
            let _ = host.flush_actions(window, host_cx);
        });
    });
}

#[gpui_kit::test]
fn result_refresh_is_submitted_on_the_entry_connection(cx: &mut TestAppContext) {
    use editor_model::result::Placement;
    use result_panel::ports::ResultRequest;
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());
    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 9;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    seed_result(&gateway, &key, "select 1", "c1");
    // 多槽架构下 `request` 只投给已 materialize 的活动结果页；headless 测试没有渲染帧，
    // 需显式走一次 `refresh` 完成「对账 → 建页 → 投影」，与真实回执路径同口径。
    let host = gateway.host_of(&key).expect("SQL 文档有结果区");
    cx.update(|window, app| {
        host.update(app, |host, host_cx| host.refresh(window, host_cx));
    });

    deliver(&gateway, &key, ResultRequest::Refresh, cx);

    let request = last_submitted(&exec);
    assert_eq!(request.code(), "select 1", "刷新 = 重跑结果集的原查询");
    assert_eq!(request.placement(), Placement::Replace, "刷新是原位换掉");
    match request.target() {
        editor_model::session::ExecTarget::Connection(conn) => assert_eq!(conn.as_str(), "c1"),
        other => panic!("刷新应跑在条目记的连接上，得到 {other:?}"),
    }
}

#[gpui_kit::test]
fn result_run_filter_with_empty_condition_is_not_submitted(cx: &mut TestAppContext) {
    use result_panel::ports::ResultRequest;
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());
    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 9;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    seed_result(&gateway, &key, "select 1", "c1");

    deliver(&gateway, &key, ResultRequest::RunFilterAsQuery, cx);

    // 筛选框没填内容：翻译层拒绝，不提交（也不该退回全表重跑）
    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "空条件不提交"
    );
}

#[gpui_kit::test]
fn result_segmented_fetch_is_not_submitted_as_a_whole_rerun(cx: &mut TestAppContext) {
    use result_panel::ports::ResultRequest;
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());
    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 9;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    seed_result(&gateway, &key, "select 1", "c1");

    deliver(&gateway, &key, ResultRequest::FetchMore, cx);

    // 反证：取下一段在新契约里没有对应形态，翻译层必须交回；若谁把它当重查，
    // 这里就会看到一条整条 SQL 的提交（用户点「取下一段」却重跑了全量）。
    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "分段取数不得被当成整条重查"
    );
}

#[gpui_kit::test]
fn result_request_without_result_set_is_not_submitted(cx: &mut TestAppContext) {
    use result_panel::ports::ResultRequest;
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());
    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 9;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    // 一条结果都没跑过：刷新没有可重跑的东西
    deliver(&gateway, &key, ResultRequest::Refresh, cx);
    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "没有结果集时不提交"
    );
}

// ---------- 刀 A：文档信号座（工作台只认接缝，不认得 `EditorViewEvent`） ----------

/// 座是惰性的——建了视图才有；同一份文档只有一个座；文档关掉，座与订阅一起消失
#[gpui_kit::test]
fn a_seat_is_lazy_one_per_document_and_dies_with_the_document(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);
    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });

    let first = cx
        .update(|_, cx| gateway.signals(&key, cx))
        .expect("已开文档必须有座");
    let second = cx
        .update(|_, cx| gateway.signals(&key, cx))
        .expect("第二次也要给同一个");
    assert_eq!(
        first.entity_id(),
        second.entity_id(),
        "工作台可能在多处订阅，造第二个座就会漏信号"
    );
    assert!(
        cx.update(|_, cx| gateway.signals(&DocKey::new("doc-not-open"), cx))
            .is_none(),
        "没有视图的文档不给座"
    );

    cx.update(|window, cx| gateway.close(&key, window, cx))
        .expect("关闭");
    assert!(
        cx.update(|_, cx| gateway.signals(&key, cx)).is_none(),
        "文档关掉后座必须一起消失（不许给死实体留信使）"
    );
}

/// 切到联邦通道 → 订阅方按序收到两条接缝信号（`FederatedChannelActivated` 在前）
#[gpui_kit::test]
fn a_channel_switch_reaches_the_subscriber_as_two_seam_signals(cx: &mut TestAppContext) {
    use editor_model::channel::ExecChannel;
    use workbench::editor_seam::{EditorSignal, EditorSignalSeat};

    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);
    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    let seat = cx
        .update(|_, cx| gateway.signals(&key, cx))
        .expect("已开文档必须有座");
    let view = gateway.view_of(&key).expect("视图实体");

    let seen: Rc<RefCell<Vec<EditorSignal>>> = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&seen);
    let _sub = cx.update(|_, cx| {
        cx.subscribe(
            &seat,
            move |_seat: gpui_kit::Entity<EditorSignalSeat>,
                  event: &EditorSignal,
                  _cx: &mut gpui_kit::App| {
                log.borrow_mut().push(event.clone());
            },
        )
    });

    cx.update(|_, cx| {
        view.update(cx, |view, cx| view.set_channel(ExecChannel::Federated, cx));
    });
    // `Context::emit` 只入队，派发等 flush：订阅方收到什么要等这一帧跑完再看
    cx.run_until_parked();
    assert_eq!(
        seen.borrow().as_slice(),
        &[
            EditorSignal::FederatedChannelActivated(key.clone()),
            EditorSignal::StatusChanged(key.clone()),
        ],
        "联邦切换要先报激活、再报状态变化"
    );
    cx.update(|_, cx| {
        assert_eq!(seat.read(cx).pending().len(), 2, "座里同时留一份（诊断用）");
    });
}

/// 空文档按执行：必须给一句人话，而不是"点了没反应"
///
/// 以前 `Ran::Refused` 只落一条 debug trace——用户按 F5，界面毫无变化，只能判断成功能坏了。
#[gpui_kit::test]
fn an_empty_document_says_there_is_nothing_to_run(cx: &mut TestAppContext) {
    use workbench::editor_seam::EditorSignal;

    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);
    let key = cx.update(|window, cx| {
        gateway
            .open_query("", false, Some("c1"), window, cx)
            .expect("打开空查询")
    });
    let seat = cx
        .update(|_, cx| gateway.signals(&key, cx))
        .expect("已开文档必须有座");
    let view = gateway.view_of(&key).expect("视图实体");

    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.fire("run.execute", window, cx));
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let pending = seat.read(cx).pending();
        assert!(
            pending.iter().any(|signal| matches!(
                signal,
                EditorSignal::ExecutionFailed { reason, .. } if reason.contains("没有可执行的内容")
            )),
            "空文档执行必须说明原因，实际到座的是 {pending:?}"
        );
    });
}

/// 提交成功但没有结果区：必须说清"结果不会显示"
///
/// `Submitted { notified: false }` 是最容易装成"执行了但什么都没发生"的一档：
/// 请求确实发出去了，回执却没有结果区可落。装配里没装回执泵（本夹具即如此）就会走到这一档。
#[gpui_kit::test]
fn a_submit_without_a_result_area_says_the_results_will_not_show(cx: &mut TestAppContext) {
    use workbench::editor_seam::EditorSignal;

    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);
    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    let seat = cx
        .update(|_, cx| gateway.signals(&key, cx))
        .expect("已开文档必须有座");
    let view = gateway.view_of(&key).expect("视图实体");

    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.fire("run.execute", window, cx));
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let pending = seat.read(cx).pending();
        assert!(
            pending.iter().any(|signal| matches!(
                signal,
                EditorSignal::ExecutionFailed { reason, .. } if reason.contains("结果不会显示")
            )),
            "没有结果区时不能装作跑完了，实际到座的是 {pending:?}"
        );
    });
}

#[gpui_kit::test]
fn an_execution_failure_reaches_the_seat_with_its_reason(cx: &mut TestAppContext) {
    use workbench::editor_seam::EditorSignal;

    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);
    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    let seat = cx
        .update(|_, cx| gateway.signals(&key, cx))
        .expect("已开文档必须有座");
    let view = gateway.view_of(&key).expect("视图实体");

    cx.update(|_, cx| {
        view.update(cx, |view, cx| view.report_failure("连接已断开", cx));
    });
    // 同上：`emit` 入队、派发等 flush，座是在订阅回调里才被写的
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(
            seat.read(cx).pending(),
            &[EditorSignal::ExecutionFailed {
                document: key.clone(),
                reason: "连接已断开".to_string(),
            }],
            "失败原因必须原样到座，宿主不再自己拼文案"
        );
    });
}

// ---------- 刀 B 前置：会话快照的组装点（宿主保存 / 恢复唯一一处） ----------

/// 快照必须带全文档事实：路径 / 正文 / 光标 / 选区 / schema / 缩进 / 通道 / 连接 / 工具栏
#[gpui_kit::test]
fn a_snapshot_carries_every_document_fact_and_no_result_columns(cx: &mut TestAppContext) {
    use editor_model::channel::ExecChannel;
    use editor_model::indent::IndentRules;
    use editor_model::recovery::SavedDoc;
    use editor_model::toolbar::{ToolbarItemId, ToolbarLayout};

    let exec = Arc::new(FakeExec::default());
    // 文件本身两行：光标要落在第二行，得靠一个真的存在的第二行（不靠事后改文本）
    let file = Arc::new(FakeFile::new(&[("D:/proj/a.sql", "select 1;\nselect 2;")]));
    let (gateway, cx) = boot_with_file(cx, exec, Arc::clone(&file));
    let key = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                Some("c1"),
                window,
                cx,
            )
            .expect("打开 SQL")
            .key
    });
    let view = gateway.view_of(&key).expect("视图实体");

    // 一份非默认的布局：把 `ExecAll` 隐掉（默认可见），编码出来就是要落库的那一列
    let mut layout = ToolbarLayout::default_layout();
    layout.set_visible(ToolbarItemId::ExecAll, false);
    let code = layout.encode();

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_channel(ExecChannel::Accelerated, cx);
            view.set_schema(Some("public".into()), cx);
            view.set_indent(IndentRules::new(4, true), cx);
            view.set_toolbar_layout(layout.clone(), cx);
        });
    });
    // 光标落到第二行行首：字节偏移 = 第一行的长度
    cx.update(|window, cx| gateway.reveal(&key, 1, 0, window, cx))
        .expect("定位第二行");
    cx.run_until_parked();

    let snap: SavedDoc = cx
        .update(|_, cx| gateway.snapshot_of(&key, cx))
        .expect("已打开的文档必须给快照");
    assert_eq!(
        snap.path.as_deref(),
        Some(std::path::Path::new("D:/proj/a.sql"))
    );
    assert_eq!(
        snap.key,
        SavedDoc::key_of(std::path::Path::new("D:/proj/a.sql"))
    );
    assert!(
        snap.key_matches_path(),
        "键必须由自己的路径算出（续存时按它找同一文件）"
    );
    assert_eq!(snap.content, "select 1;\nselect 2;", "正文取当前内核内容");
    assert_eq!(snap.cursor, "select 1;\n".len(), "光标是字节偏移");
    assert_eq!(snap.selection, None, "没有选区就不编一个出来");
    assert_eq!(snap.schema.as_deref(), Some("public"));
    assert_eq!(snap.channel, ExecChannel::Accelerated);
    assert_eq!(
        snap.connection.as_deref(),
        Some("c1"),
        "连接绑定要能重建执行目标"
    );
    assert_eq!(snap.tab_size, Some(4));
    assert_eq!(snap.hard_tabs, Some(true));
    assert_eq!(snap.toolbar.as_deref(), Some(code.as_str()));
    assert!(
        snap.worth_saving(),
        "有内容 + 有偏移 + 非默认布局，必须可恢复"
    );

    // 有选区时：快照记 `[start, end)`，光标落在选区尾端（内核语义），恢复时由 `select_range` 还原
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.body()
                .update(cx, |body, cx| body.select_range(3, 9, cx));
        });
    });
    let selected = cx
        .update(|_, cx| gateway.snapshot_of(&key, cx))
        .expect("快照仍可得");
    assert_eq!(selected.selection, Some((3, 9)), "选区按字节偏移存");
    assert_eq!(selected.cursor, 9, "光标在选区尾端");
}

/// 全部快照：每份已挂面板都在，未命名那份在但 `worth_saving` 恒假（判据只有一处）
#[gpui_kit::test]
fn snapshots_cover_every_open_document_and_never_claim_an_untitled_one(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);
    let file = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                Some("c1"),
                window,
                cx,
            )
            .expect("打开 SQL")
            .key
    });
    let untitled = cx.update(|window, cx| {
        gateway
            .open_query("", false, None, window, cx)
            .expect("新建查询")
    });
    assert_ne!(file, untitled, "两份是不同的文档");

    let all = cx.update(|_, cx| gateway.snapshots(cx));
    assert_eq!(all.len(), 2, "两份面板都要有快照（是否落库由判据决定）");
    let saved = all
        .iter()
        .find(|snap| snap.path.as_deref() == Some(std::path::Path::new("D:/proj/a.sql")))
        .expect("有路径那份要给路径");
    assert!(saved.worth_saving());
    let unnamed = all
        .iter()
        .find(|snap| snap.path.is_none())
        .expect("未命名那份也要出快照");
    assert!(
        !unnamed.worth_saving(),
        "未命名文档重启后没有对应文件，不许落库"
    );
}

// ---------- 3-4a：两档宿主的分叉（SQL 完整档 / 非 SQL 基础档 / 通用文本无分栏） ----------

/// 带三份文件的窗口夹具：SQL 脚本、Python 脚本、Markdown 笔记
fn boot_with_three_files(
    cx: &mut TestAppContext,
    exec: Arc<FakeExec>,
) -> (Rc<AppEditorGateway>, &mut gpui_kit::VisualTestContext) {
    boot_with_file(
        cx,
        exec,
        Arc::new(FakeFile::new(&[
            ("D:/proj/a.sql", "select 1;"),
            ("D:/proj/notes.md", "# 笔记"),
            ("D:/proj/run.py", "print(1)"),
        ])),
    )
}

/// SQL 单篇：挂统一结果区宿主（SQL 模式，完整结果页档）
#[gpui_kit::test]
fn a_sql_document_gets_the_result_host(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot_with_three_files(cx, exec);
    let key = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                Some("c1"),
                window,
                cx,
            )
            .expect("打开 SQL")
            .key
    });

    assert!(
        gateway.host_of(&key).is_some(),
        "SQL 单篇必须挂统一结果区宿主"
    );
    assert!(
        gateway.panel(&key).is_some(),
        "宿主就是交给 Dock 的那个面板"
    );
}

/// 非 SQL 可执行文档（Python 单篇）：挂同一个宿主的「单元输出」档（`sql_mode=false`）
#[gpui_kit::test]
fn a_python_document_gets_the_unified_cells_host(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot_with_three_files(cx, exec);
    let key = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/run.py"),
                false,
                None,
                window,
                cx,
            )
            .expect("打开 Python")
            .key
    });

    assert!(
        gateway.host_of(&key).is_some(),
        "能跑的非 SQL 文档也挂统一宿主（内部切单元输出页，不再有独立输出宿主表）"
    );
    assert!(gateway.panel(&key).is_some());
}

/// 通用文本（Markdown，无运行候选）：不建宿主，panel() 交裸编辑器视图
#[gpui_kit::test]
fn a_plain_text_document_gets_no_result_host(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot_with_three_files(cx, exec);
    let key = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/notes.md"),
                false,
                None,
                window,
                cx,
            )
            .expect("打开笔记")
            .key
    });

    assert!(
        gateway.host_of(&key).is_none(),
        "Markdown 没有运行候选，不该为一个永远没结果的文档占一条分栏"
    );
    assert!(gateway.panel(&key).is_some(), "裸编辑器视图照样要交得出去");
}

/// 成功回执是「同一拍去重 + 取一次清空」：工作台每秒取走，网关不攒历史
#[gpui_kit::test]
fn success_receipts_are_deduped_within_a_tick_and_taken_once(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let (gateway, _cx) = boot_with_meta(cx, exec, Arc::new(FakeFile::new(&[])), None);

    gateway.push_execution_succeeded(&DocumentId::new("doc:a"));
    gateway.push_execution_succeeded(&DocumentId::new("doc:a"));
    gateway.push_execution_succeeded(&DocumentId::new("doc:b"));

    assert_eq!(
        gateway.take_exec_receipts(),
        vec![DocKey::new("doc:a"), DocKey::new("doc:b")],
        "同一份文档一拍里跑两次只交一次，顺序按首次成功"
    );
    assert!(
        gateway.take_exec_receipts().is_empty(),
        "取过就清空：第二拍不能重复回写草稿元数据"
    );
}

// ---------- 诊断链路（M7 F-6c） ----------

/// 有目录的元数据口：`tables()` 的调用次数用来验「同一连接只载一次目录」
struct CatalogMetadata {
    tables: Vec<TableInfo>,
    columns: Vec<ColumnInfo>,
    loads: Arc<Mutex<usize>>,
}

impl CatalogMetadata {
    /// 目录里只有 `public.users(id, name)`——别的表都是"未知表"
    fn users_only(loads: Arc<Mutex<usize>>) -> Self {
        Self {
            tables: vec![TableInfo::new(Some("public".to_string()), "users")],
            columns: vec![
                ColumnInfo {
                    name: "id".to_string(),
                    type_name: "bigint".to_string(),
                    nullable: false,
                    primary_key: true,
                },
                ColumnInfo {
                    name: "name".to_string(),
                    type_name: "text".to_string(),
                    nullable: true,
                    primary_key: false,
                },
            ],
            loads,
        }
    }
}

impl MetadataPort for CatalogMetadata {
    fn tables(&self, _conn: &str, _schema: Option<&str>) -> Vec<TableInfo> {
        if let Ok(mut count) = self.loads.lock() {
            *count += 1;
        }
        self.tables.clone()
    }
    fn columns(&self, _conn: &str, _table: &TableInfo) -> Vec<ColumnInfo> {
        self.columns.clone()
    }
}

/// 建窗口并装接缝实现 + 诊断端口（元数据口由调用方持有，才能断言目录载了几次）
fn boot_with_diagnostics(
    cx: &mut TestAppContext,
    exec: Arc<FakeExec>,
    file: Arc<FakeFile>,
    metadata: Arc<dyn MetadataPort>,
) -> (Rc<AppEditorGateway>, &mut gpui_kit::VisualTestContext) {
    let slot: Rc<RefCell<Option<Rc<AppEditorGateway>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ensure_settings(cx);
        let connection: Arc<dyn ConnectionPort> = Arc::new(Connected);
        let file_port: Arc<dyn FilePort> = file;
        let ports: Ports = Builder::new()
            .connection(Arc::clone(&connection))
            .metadata(Arc::clone(&metadata))
            .file(file_port)
            .env(Arc::new(EmptyEnv))
            .kernel(Arc::new(EmptyKernel))
            .history(Arc::new(EmptyHistory))
            .project(Arc::new(WritableProject))
            .build()
            .unwrap_or_else(|missing| panic!("缺端口: {missing:?}"));
        let gateway =
            AppEditorGateway::new_with_meta(EditorAdapter::new(ports, exec.clone()), None);
        // 诊断端口与适配器共用同一份 `Arc`：两处读的必须是同一套连接与元数据
        gateway.attach_diagnostics(connection, metadata);
        *slot_in.borrow_mut() = Some(gateway);
        Root::new(cx.new(|_| Blank), window, cx)
    });
    let gateway = slot.borrow().clone().expect("接缝实现已创建");
    (gateway, cx)
}

/// 活动 SQL 文档的诊断要落到面板上（状态栏摘要可见），且目录只载一次
#[gpui_kit::test]
fn a_sql_document_gets_diagnostics_from_the_catalog(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let loads = Arc::new(Mutex::new(0usize));
    let metadata: Arc<dyn MetadataPort> = Arc::new(CatalogMetadata::users_only(Arc::clone(&loads)));
    let file = Arc::new(FakeFile::new(&[(
        "D:/proj/a.sql",
        "select * from public.orders;\n",
    )]));
    let (gateway, cx) = boot_with_diagnostics(cx, exec, file, metadata);

    let key = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                Some("c1"),
                window,
                cx,
            )
            .expect("打开 SQL")
            .key
    });
    cx.update(|_, cx| gateway.pump_diagnostics(cx));

    let summary = cx.update(|_, cx| {
        gateway
            .view_of(&key)
            .expect("已开文档必须有视图")
            .read(cx)
            .diagnostic_summary(cx)
    });
    assert_eq!(
        summary.warnings, 1,
        "目录里没有 public.orders → 一条语义 Warning：{summary:?}"
    );
    assert_eq!(summary.errors, 0, "词法层没坏，不该有红色错：{summary:?}");
    assert_eq!(
        *loads.lock().expect("锁可用"),
        1,
        "目录一连接只载一次（诊断不该每拍重建 3000 张表）"
    );
}

/// 非 SQL 预设不产 SQL 诊断：哪怕内容是坏 SQL，也不该在文本文件上画波浪线
#[gpui_kit::test]
fn a_text_document_gets_no_sql_diagnostics_even_with_broken_sql_inside(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let loads = Arc::new(Mutex::new(0usize));
    let metadata: Arc<dyn MetadataPort> = Arc::new(CatalogMetadata::users_only(loads));
    let file = Arc::new(FakeFile::new(&[("D:/proj/notes.md", "select (1;\n")]));
    let (gateway, cx) = boot_with_diagnostics(cx, exec, file, metadata);

    let key = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/notes.md"),
                false,
                Some("c1"),
                window,
                cx,
            )
            .expect("打开笔记")
            .key
    });
    let face = gateway
        .documents()
        .into_iter()
        .find(|face| face.key == key)
        .expect("笔记必须在清单里");
    assert_eq!(face.preset, DocPreset::Text, "前置条件：这一份是文本预设");

    cx.update(|_, cx| gateway.pump_diagnostics(cx));
    let summary = cx.update(|_, cx| {
        gateway
            .view_of(&key)
            .expect("已开文档必须有视图")
            .read(cx)
            .diagnostic_summary(cx)
    });
    assert_eq!(
        (summary.errors, summary.warnings),
        (0, 0),
        "非 SQL 预设不跑 SQL 诊断（口径：只有 SQL 模式对齐 DBeaver）"
    );
}

/// 大文件不跑打字期诊断——这是 `Large` 档在本栈**唯一真实生效**的降级：
/// 同一份会报"目录里没有那张表"的 SQL，跨过 50 MiB 门槛后一条都不出，目录也不载。
#[gpui_kit::test]
fn a_large_file_skips_typing_diagnostics(cx: &mut TestAppContext) {
    let exec = Arc::new(FakeExec::default());
    let loads = Arc::new(Mutex::new(0usize));
    let metadata: Arc<dyn MetadataPort> = Arc::new(CatalogMetadata::users_only(Arc::clone(&loads)));
    let path = "D:/proj/big.sql";
    let file = Arc::new(
        FakeFile::new(&[(path, "select * from public.orders;\n")])
            .with_size(path, LARGE_FILE_BYTES),
    );
    let (gateway, cx) = boot_with_diagnostics(cx, exec, file, metadata);

    let key = cx.update(|window, cx| {
        gateway
            .open_file(std::path::Path::new(path), false, Some("c1"), window, cx)
            .expect("打开大文件")
            .key
    });
    let face = gateway
        .documents()
        .into_iter()
        .find(|face| face.key == key)
        .expect("文件应在文档清单里");
    assert_eq!(face.tier, DocTier::Large, "前置条件：这一份是大文件档");

    cx.update(|_, cx| gateway.pump_diagnostics(cx));
    let summary = cx.update(|_, cx| {
        gateway
            .view_of(&key)
            .expect("已开文档必须有视图")
            .read(cx)
            .diagnostic_summary(cx)
    });
    assert_eq!(
        (summary.errors, summary.warnings),
        (0, 0),
        "大文件不跑诊断（每一拍都要全文重扫）：{summary:?}"
    );
    assert_eq!(
        *loads.lock().expect("锁可用"),
        0,
        "档位门在取目录之前就返回了（大文件连目录都不该载）"
    );
}

/// 文本没变时第二拍不推送：状态栏不该每秒抖一下（也证明目录不重复载）
#[gpui_kit::test]
fn the_second_tick_skips_an_unchanged_document(cx: &mut TestAppContext) {
    use workbench::editor_seam::{EditorSignal, EditorSignalSeat};

    let exec = Arc::new(FakeExec::default());
    let loads = Arc::new(Mutex::new(0usize));
    let metadata: Arc<dyn MetadataPort> = Arc::new(CatalogMetadata::users_only(Arc::clone(&loads)));
    let file = Arc::new(FakeFile::new(&[(
        "D:/proj/a.sql",
        "select * from public.orders;\n",
    )]));
    let (gateway, cx) = boot_with_diagnostics(cx, exec, file, metadata);

    let key = cx.update(|window, cx| {
        gateway
            .open_file(
                std::path::Path::new("D:/proj/a.sql"),
                false,
                Some("c1"),
                window,
                cx,
            )
            .expect("打开 SQL")
            .key
    });
    let seat = cx
        .update(|_, cx| gateway.signals(&key, cx))
        .expect("已开文档必须有座");
    let seen: Rc<RefCell<Vec<EditorSignal>>> = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&seen);
    let _sub = cx.update(|_, cx| {
        cx.subscribe(
            &seat,
            move |_seat: gpui_kit::Entity<EditorSignalSeat>,
                  event: &EditorSignal,
                  _cx: &mut gpui_kit::App| {
                log.borrow_mut().push(event.clone());
            },
        )
    });

    cx.update(|_, cx| gateway.pump_diagnostics(cx));
    cx.run_until_parked();
    assert_eq!(seen.borrow().len(), 1, "第一拍要推一次（诊断已算出来）");

    cx.update(|_, cx| gateway.pump_diagnostics(cx));
    cx.run_until_parked();
    assert_eq!(
        seen.borrow().len(),
        1,
        "文本与目录代际都没变 → 第二拍不推送（否则状态栏每秒抖一下）"
    );
    assert_eq!(
        *loads.lock().expect("锁可用"),
        1,
        "目录也只载一次：第二拍走缓存"
    );
}

#[gpui_kit::test]
fn the_tx_switch_begins_then_commits_on_the_bound_connection(cx: &mut TestAppContext) {
    // 刀 9：同一颗按钮两态——第一次点 = BEGIN，第二次点 = COMMIT；
    // 开关态回写到会话快照（状态栏 TX 段 / 工具栏「事务」格都读它）。
    let exec = Arc::new(FakeExec::default());
    let txn = Arc::new(TxnPort::new());
    let connection: Arc<dyn ConnectionPort> = txn.clone();
    let (gateway, cx) = boot_with_connection(cx, exec.clone(), connection);
    let key: DocKey = cx.update(|window, cx| {
        gateway
            .open_query("select 1", false, Some("c1"), window, cx)
            .expect("打开查询")
    });

    // 第一次：不在事务里 → BEGIN
    press(&gateway, &key, "sql.tx", cx);
    // 事务态回写放在 `window.defer`（命令分发退栈后才改会话快照，见 `run_command` 注释）
    cx.run_until_parked();
    assert_eq!(
        *txn.calls.borrow(),
        vec!["begin"],
        "第一次点必须是 BEGIN（不是切 autocommit）"
    );
    assert!(
        cx.update(|_, cx| {
            gateway
                .view_of(&key)
                .expect("面板在")
                .read(cx)
                .panel()
                .session()
                .in_transaction()
        }),
        "BEGIN 成功后视图会话要亮起来（状态栏 TX 段 / 工具栏开关态读它）"
    );
    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "事务开关不提交 SQL 执行"
    );

    // 第二次：已在事务里 → COMMIT
    press(&gateway, &key, "sql.tx", cx);
    cx.run_until_parked();
    assert_eq!(
        *txn.calls.borrow(),
        vec!["begin", "commit"],
        "第二次点必须是 COMMIT"
    );
    assert!(
        !cx.update(|_, cx| {
            gateway
                .view_of(&key)
                .expect("面板在")
                .read(cx)
                .panel()
                .session()
                .in_transaction()
        }),
        "COMMIT 成功后开关态回落"
    );
}

// ---------- 刀 P0-a：`edit.format`（Ctrl+Shift+F）真的落地 ----------
// 以前这条标签落在 `doc_commands` 端口的 `_ =>` 上、被当成"文档命令"静默丢弃：算法（切分→吸附→
// 逐条改写→原位回填）、设置、撤销栈都在，只有末环没接。本用例走真实命令出口（`press`）钉接线本身：
// 输出与 `format::plan` 的规划逐字一致，光标按语句内偏移映射回去，且不碰执行通道。

/// 整篇重排 + 光标回到"原来那条语句里的同一位置"（不是文首）
#[gpui_kit::test]
fn format_command_rewrites_the_document_and_keeps_the_cursor(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // 格式化读全局设置（`SettingsService::sql_format`）：先摆默认六旋钮，不读用户磁盘配置
    cx.update(|cx| cx.set_global(settings::model::Settings::default()));
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec.clone());
    let source = "select  1 from t;\nselect  2 from t;";
    let key: DocKey = cx.update(|window, cx| {
        gateway
            .open_query(source, false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    let view = gateway.view_of(&key).expect("面板在");
    // 光标落在第二条语句中间：整篇重排后要映射回新文本的同一语句内位置
    let cursor = source.rfind('2').expect("第二条语句里有 2");
    cx.update(|_window, cx| {
        let body = view.read(cx).body().clone();
        body.update(cx, |body, body_cx| {
            body.select_range(cursor, cursor, body_cx)
        });
    });

    press(&gateway, &key, "edit.format", cx);
    cx.run_until_parked();

    let options = editor_services::sql::format::options_from_settings(
        &settings::model::Settings::default().sql_format,
    );
    let expected = editor_services::sql::format::plan(
        source,
        cursor..cursor,
        rds_sql::SqlDialect::Ansi,
        options,
    );
    assert_ne!(expected.text, source, "前提：默认旋钮确实会改写这段 SQL");

    let (text, caret) = cx.update(|_, cx| {
        let view = view.read(cx);
        (view.text(cx), view.body().read(cx).cursor_offsets(cx))
    });
    assert_eq!(text, expected.text, "正文按规划逐字重排（方言 Ansi）");
    assert_eq!(
        caret.first().copied(),
        Some(expected.cursor),
        "光标按语句内偏移映射，不会被扔回文首"
    );
    assert!(
        exec.submitted.lock().expect("锁没坏").is_empty(),
        "格式化不是执行命令，不该提交 SQL"
    );
}

// ---------- 刀 P0-b：`result.export` + `has_result` 谓词 ----------
// 以前两处都是空壳：标签 `result.export` 落 `_ =>` 静默丢弃；`has_result` 字段只有 setter、
// 零生产调用，导出按钮永远置灰。本用例钉两件事：谓词跟着存储翻、命令真把导出参数窗开出来。

/// 导出命令必须走到结果宿主的导出链路，谓词跟着结果集翻转
#[gpui_kit::test]
fn export_command_walks_the_result_export_chain(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    cx.update(gpui_kit::init);
    let exec = Arc::new(FakeExec::default());
    let (gateway, cx) = boot(cx, exec);
    // 导出口照装配时那样递进来：CSV 在 `DIALOG_FORMATS` 里，先开参数窗，确认后才问存哪；
    // 这条用例只钉"命令把链路走到第一步"，保存对话框本身归 `editor_result_*` 的用例。
    gateway.attach_result_io(
        workbench::editor_seam::export_path_slot(),
        workbench::editor_seam::export_dir_slot(),
        workbench::editor_seam::reveal_object_slot(),
        workbench::editor_seam::engine_table_slot(),
        workbench::editor_seam::insight_result_set_slot(),
    );

    let key = cx.update(|window, cx| {
        gateway
            .open_query("select 1;", false, Some("c1"), window, cx)
            .expect("打开查询")
    });
    let view = gateway.view_of(&key).expect("面板已挂");
    let has_result = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|_, cx| view.read(cx).panel().has_result())
    };
    assert!(!has_result(cx), "还没跑过：导出按钮应当置灰");
    assert!(
        !cx.update(|window, cx| window.has_active_dialog(cx)),
        "前提：没有别的弹窗挡着"
    );

    seed_result(&gateway, &key, "select 1;", "c1");
    let host = gateway.host_of(&key).expect("SQL 文档有结果区");
    // 同刷新用例：headless 无渲染帧，显式 `refresh` 建出活动结果页，导出命令才投得到页队列。
    cx.update(|window, cx| {
        host.update(cx, |host, host_cx| host.refresh(window, host_cx));
    });
    assert!(
        has_result(cx),
        "摆进结果后谓词必须翻真（否则按钮永远点不动）"
    );

    press(&gateway, &key, "result.export", cx);
    cx.run_until_parked();
    assert!(
        cx.update(|window, cx| window.has_active_dialog(cx)),
        "导出命令必须打开导出参数窗，不是空转"
    );
}
