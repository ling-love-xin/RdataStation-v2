// 责任: editor-model 的 L1 单测（执行与语言服务契约：错误、请求/句柄/计划、事件、trait object、LSP 状态）。

use std::sync::Mutex;

use rds_editor_model::contract::exec::{
    ChunkSink, ExecBackend, ExecEvent, ExecHandle, ExecPlan, ExecRequest, ExecService,
};
use rds_editor_model::contract::lsp::{
    CompletionItem, CompletionKind, CompletionList, HoverInfo, LspPosition, LspService, LspSession,
    LspStatus, ServerCaps, Signature, SignatureHelp,
};
use rds_editor_model::contract::{BoxFuture, ContractError};
use rds_editor_model::ids::{ConnRef, DocumentId, LangId};
use rds_editor_model::lang::registry;
use rds_editor_model::result::{Envelope, Outcome, ResultKind};
use rds_editor_model::session::{BackendKind, ExecTarget};

fn noop_waker() -> std::task::Waker {
    // 不用 `Waker::noop()`（要 1.85+）：手写一个最小 vtable，1.75+ 都能跑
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

fn poll<T>(future: BoxFuture<'_, T>) -> T {
    let mut future = Box::pin(future);
    let waker = noop_waker();
    let mut context = std::task::Context::from_waker(&waker);
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(value) => value,
        std::task::Poll::Pending => panic!("伪装的实现不该挂起"),
    }
}

fn request(code: &str) -> ExecRequest {
    ExecRequest::new(
        DocumentId::new("doc-1"),
        "h-1",
        ExecTarget::Connection(ConnRef::new("pg")),
        registry::SQL,
        code,
    )
}

#[test]
fn contract_errors_say_whether_a_retry_is_worth_it() {
    let plain = ContractError::new("列名不存在");
    assert!(!plain.is_retryable());
    assert_eq!(plain.to_string(), "列名不存在");

    let flaky = ContractError::retryable("连接被重置");
    assert!(flaky.is_retryable());
    assert_eq!(flaky.message(), "连接被重置");

    assert_eq!(ContractError::from("x"), ContractError::new("x"));
    assert_eq!(
        ContractError::from(String::from("y")),
        ContractError::new("y")
    );
}

#[test]
fn request_reports_its_backend_and_rejects_blank_code_before_queueing() {
    let filled = request("select 1");
    assert_eq!(filled.backend(), BackendKind::Connection);
    assert_eq!(filled.handle(), "h-1");
    assert_eq!(filled.document().as_str(), "doc-1");
    assert_eq!(filled.lang(), registry::SQL);
    assert!(!filled.is_empty());

    assert!(request("   \n\t ").is_empty(), "只有空白不进队列");
    assert!(request("").is_empty());
}

#[test]
fn handle_is_derived_from_the_request_and_stays_document_scoped() {
    let handle = ExecHandle::from(&request("select 1"));
    assert_eq!(handle.key(), "h-1");
    assert_eq!(handle.document().as_str(), "doc-1");

    // 同 key 不同文档 = 不同句柄（并排两个面板都在跑 `h-1` 时不能互认）
    let other = ExecHandle::new(DocumentId::new("doc-2"), "h-1");
    assert_ne!(other, handle);
}

#[test]
fn plan_tells_the_status_bar_where_it_sits_in_the_queue() {
    assert!(ExecPlan::new(BackendKind::Connection, 0).is_immediate());
    let queued = ExecPlan::new(BackendKind::Kernel, 2);
    assert!(!queued.is_immediate());
    assert_eq!(queued.backend(), BackendKind::Kernel);
    assert_eq!(queued.queued_ahead(), 2);
}

/// 伪装后端：证明 `ExecBackend` 可以直接当 trait object（M3 的 FakeBackend 就是它）
struct FakeBackend;

impl ExecBackend for FakeBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Connection
    }

    fn available(&self) -> bool {
        true
    }

    fn run<'a>(
        &'a self,
        request: ExecRequest,
        _sink: ChunkSink,
    ) -> BoxFuture<'a, Result<Envelope, ContractError>> {
        Box::pin(async move {
            if request.is_empty() {
                return Err(ContractError::new("没有可执行内容"));
            }
            Ok(Envelope::new(
                request.document().as_str(),
                request.handle(),
                Some(1),
                Outcome::Message("ok".into()),
            ))
        })
    }

    fn cancel(&self, handle: &ExecHandle) -> bool {
        handle.key() == "h-1"
    }
}

/// 不覆盖 `cancel` 的后端：取消永远是"不受理"（能力，不是承诺）
struct StubbornBackend;

impl ExecBackend for StubbornBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Process
    }
    fn available(&self) -> bool {
        false
    }
    fn run<'a>(
        &'a self,
        _request: ExecRequest,
        _sink: ChunkSink,
    ) -> BoxFuture<'a, Result<Envelope, ContractError>> {
        Box::pin(async move { Err(ContractError::new("未启动")) })
    }
}

#[test]
fn backends_are_usable_as_trait_objects() {
    let backend: Box<dyn ExecBackend> = Box::new(FakeBackend);
    let sink: ChunkSink = std::sync::Arc::new(|_chunk| {});
    let envelope = poll(backend.run(request("select 1"), sink.clone())).expect("伪装后端成功");
    assert_eq!(envelope.handle(), "h-1");
    assert_eq!(envelope.document().as_str(), "doc-1");
    assert_eq!(envelope.kind(), ResultKind::Message);

    let failed = poll(backend.run(request("   "), sink)).expect_err("空代码失败");
    assert_eq!(failed.message(), "没有可执行内容");

    assert!(backend.cancel(&ExecHandle::from(&request("select 1"))));
    assert!(!backend.cancel(&ExecHandle::new(DocumentId::new("doc-1"), "h-9")));
}

#[test]
fn cancel_defaults_to_not_supported_instead_of_lying() {
    let backend: Box<dyn ExecBackend> = Box::new(StubbornBackend);
    assert!(!backend.available(), "解释器没装就是不亮");
    assert!(!backend.cancel(&ExecHandle::new(DocumentId::new("d"), "h")));
    assert_eq!(backend.kind(), BackendKind::Process);
}

/// 伪装编排门面：submit 记一条 Started，drain 只交出新事件
struct FakeService {
    queue: Mutex<Vec<ExecEvent>>,
}

impl ExecService for FakeService {
    fn submit(&self, request: ExecRequest) -> Result<ExecPlan, ContractError> {
        if request.is_empty() {
            return Err(ContractError::new("没有可执行内容"));
        }
        self.queue.lock().unwrap().push(ExecEvent::Started {
            document: request.document().clone(),
            handle: request.handle().to_string(),
        });
        Ok(ExecPlan::new(request.backend(), 0))
    }

    fn cancel(&self, _handle: &ExecHandle) -> bool {
        false
    }

    fn drain(&self) -> Vec<ExecEvent> {
        std::mem::take(&mut *self.queue.lock().unwrap())
    }

    fn is_busy(&self) -> bool {
        !self.queue.lock().unwrap().is_empty()
    }
}

#[test]
fn service_contract_delivers_only_new_events() {
    let service: Box<dyn ExecService> = Box::new(FakeService {
        queue: Mutex::new(Vec::new()),
    });
    assert!(
        service
            .submit(request("select 1"))
            .expect("非空可提交")
            .is_immediate()
    );
    assert!(service.is_busy());

    let events = service.drain();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].handle(), "h-1");
    assert!(events[0].envelope().is_none(), "Started 不带结果");
    assert!(!service.is_busy(), "drain 之后队列空了");
    assert!(service.drain().is_empty(), "第二次 drain 不重复交");
}

#[test]
fn finished_events_carry_the_envelope_for_claiming() {
    let envelope = Envelope::new("doc-1", "cell-2", Some(5), Outcome::Cancelled);
    let event = ExecEvent::Finished {
        envelope: envelope.clone(),
    };
    assert_eq!(event.document().as_str(), "doc-1");
    assert_eq!(event.handle(), "cell-2");
    assert_eq!(event.envelope(), Some(&envelope));
}

#[test]
fn lsp_status_is_a_displayable_state_not_a_boolean() {
    assert_eq!(LspStatus::Off.label(), "未启用");
    assert_eq!(LspStatus::Starting.label(), "启动中");
    assert_eq!(
        LspStatus::Degraded("找不到 jedi".into()).label(),
        "已降级：找不到 jedi"
    );
    assert!(!LspStatus::Off.is_ready(), "Off 不是就绪");
    assert!(
        LspStatus::Ready(ServerCaps {
            completion: true,
            ..ServerCaps::NONE
        })
        .is_ready()
    );
    assert!(
        !LspStatus::Ready(ServerCaps::NONE).is_ready(),
        "握手说啥都不支持 = 不算就绪"
    );
    assert!(LspStatus::Off.caps().is_none());
}

/// `Off` 的伪装实现：判据是"请求仍可构造且返回没有能力"，而不是报错
struct OffService;

impl LspService for OffService {
    fn status(&self) -> LspStatus {
        LspStatus::Off
    }
    fn start<'a>(&'a self, _lang: LangId) -> BoxFuture<'a, Result<ServerCaps, ContractError>> {
        Box::pin(async move { Ok(ServerCaps::NONE) })
    }
    fn stop(&self) {}
    fn completion<'a>(
        &'a self,
        _session: &'a LspSession,
        _text: &'a str,
        _position: LspPosition,
    ) -> BoxFuture<'a, Result<CompletionList, ContractError>> {
        Box::pin(async move { Ok(CompletionList::EMPTY) })
    }
    fn hover<'a>(
        &'a self,
        _session: &'a LspSession,
        _text: &'a str,
        _position: LspPosition,
    ) -> BoxFuture<'a, Result<Option<HoverInfo>, ContractError>> {
        Box::pin(async move { Ok(None) })
    }
    fn signature_help<'a>(
        &'a self,
        _session: &'a LspSession,
        _text: &'a str,
        _position: LspPosition,
    ) -> BoxFuture<'a, Result<SignatureHelp, ContractError>> {
        Box::pin(async move { Ok(SignatureHelp::default()) })
    }
    fn definition<'a>(
        &'a self,
        _session: &'a LspSession,
        _text: &'a str,
        _position: LspPosition,
    ) -> BoxFuture<
        'a,
        Result<Option<rds_editor_model::contract::lsp::DefinitionTarget>, ContractError>,
    > {
        Box::pin(async move { Ok(None) })
    }
}

#[test]
fn off_state_keeps_every_request_answerable() {
    let service: Box<dyn LspService> = Box::new(OffService);
    assert_eq!(service.status(), LspStatus::Off);
    let completion = poll(service.completion(
        &LspSession::new(DocumentId::new("d"), "file:///a.py", 1, registry::PYTHON),
        "import ",
        LspPosition::new(0, 7),
    ));
    assert!(completion.expect("Off 不报错").is_empty());
    service.stop();
}

#[test]
fn completion_and_signature_dtos_keep_the_display_rules() {
    let item = CompletionItem::new("len", "def len(x)", "len()", CompletionKind::Function);
    assert!(item.has_detail());
    assert!(!CompletionItem::new("x", "", "x", CompletionKind::Column).has_detail());

    assert!(CompletionList::EMPTY.is_empty());
    assert!(CompletionList::default().is_empty());

    let help = SignatureHelp {
        signatures: vec![Signature {
            label: "f(a, b)".into(),
            params: vec!["a".into(), "b".into()],
            documentation: "做一个事".into(),
        }],
        active_signature: 7,
        active_param: 1,
    };
    assert_eq!(help.active().expect("越界退回第一条").label, "f(a, b)");
    assert!(SignatureHelp::default().is_empty());
}
