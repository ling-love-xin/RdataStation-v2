// 责任: 执行回执泵（M6a-3-5-1）的行为断言——真通道 + 假后端把一次提交跑成事件，
//       泵把终态落进结果存储并通知已登记宿主；不入槽的形态既不落库也不通知。
//!
//! 纪律：`#[gpui_kit::test]` 下不通配导入；实体访问一律包在 `cx.update(|window, cx| …)` 里。
//! 泵本身不是 GPUI 实体（只有 `schedule` 需要 Entity），所以用例直接拿 `Rc<RefCell<…>>` 驱动。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use editor_model::command::SpecView;
use editor_model::contract::exec::{ExecEvent, ExecHandle, ExecPlan, ExecRequest, ExecService};
use editor_model::contract::{BoxFuture, ContractError};
use editor_model::ids::{ConnRef, DocumentId};
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::result::{CellValue, Column, Outcome, TableData};
use editor_model::session::{BackendKind, ExecTarget};
use editor_model::spec::Shape;
use editor_runtime::exec::{ExecRuntime, Spawner};
use editor_runtime::testing::FakeBackend;
use editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};
use gpui_kit::{AppContext as _, TestAppContext};
use rds_app::editor_exec_pump::{ExecPump, Pumped};
use rds_app::editor_result_store::EditorResultStore;
use rds_app::editor_result_view::EditorResultHost;

fn doc() -> DocumentId {
    DocumentId::new("doc-1")
}

fn panel() -> EditorPanel {
    EditorPanel::new(
        doc(),
        SpecView::new(Shape::Single, editor_model::lang::registry::SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

// ---------- 驱动件：手动 spawner + 空 waker（不睡眠、不依赖真 runtime） ----------

#[derive(Clone, Default)]
struct ManualSpawner {
    queue: Arc<Mutex<Vec<BoxFuture<'static, ()>>>>,
}

impl ManualSpawner {
    fn spawner(&self) -> Arc<Spawner> {
        let queue = Arc::clone(&self.queue);
        Arc::new(move |future: BoxFuture<'static, ()>| {
            let mut guard = queue.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.push(future);
        })
    }

    fn take(&self) -> Vec<BoxFuture<'static, ()>> {
        let mut guard = self.queue.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *guard)
    }
}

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

/// 把一条 future poll 到底（假后端不让出，第一次 poll 就 ready；上限只防死循环）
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

/// 一条真通道 + 一个假后端；提交后由用例 poll 到底（提交只入队）
fn channel(backend: FakeBackend) -> (Arc<ExecRuntime>, ManualSpawner) {
    let spawner = ManualSpawner::default();
    let runtime = Arc::new(ExecRuntime::new(spawner.spawner()).with_backend(Arc::new(backend)));
    (runtime, spawner)
}

fn submit_and_run(runtime: &Arc<ExecRuntime>, spawner: &ManualSpawner, handle: &str, code: &str) {
    let request = ExecRequest::new(
        doc(),
        handle,
        ExecTarget::Connection(ConnRef::new("pg")),
        SQL,
        code,
    );
    runtime.submit(request).expect("合法请求应被受理");
    for future in spawner.take() {
        poll_to_end(future);
    }
}

fn table() -> TableData {
    TableData::new(
        vec![Column::new("id", "int8")],
        vec![vec![CellValue::Int(1)]],
        false,
    )
    .expect("行宽一致")
}

// ---------- 用例 ----------

/// 一次表格执行：事件 → 存储 → 宿主，三个环节都要有可见结果，且宿主只被通知一次。
#[gpui_kit::test]
fn a_table_receipt_lands_and_notifies_the_registered_host(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (runtime, spawner) = channel(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Table(table()),
    ));
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });
    let pump = Rc::new(RefCell::new({
        let mut pump = ExecPump::new(
            Arc::clone(&runtime) as Arc<dyn ExecService>,
            Rc::clone(&store),
        );
        pump.register(doc(), host.downgrade());
        pump
    }));

    submit_and_run(&runtime, &spawner, "run-1", "select 1");
    let pumped = cx.update(|_window, cx| pump.borrow_mut().pump(cx));

    assert_eq!(pumped.finished, 1, "一次提交只产出一个终态：{pumped:?}");
    assert_eq!(pumped.recorded, 1, "表格必须落进结果集：{pumped:?}");
    assert_eq!(pumped.skipped, 0, "{pumped:?}");
    assert_eq!(pumped.notified, 1, "登记的宿主必须被通知一次：{pumped:?}");
    assert_eq!(store.borrow().set_count(&doc()), 1, "结果集条数是唯一的落库判据");
    assert!(!runtime.is_busy(), "跑完之后通道不再忙");
}

/// 失败回执同样占一份结果（标签条标红、正文是错误卡），不是"什么都没发生"。
#[gpui_kit::test]
fn a_failure_receipt_lands_as_a_failed_set(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (runtime, spawner) = channel(FakeBackend::failing(BackendKind::Connection, "表不存在"));
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });
    let pump = Rc::new(RefCell::new({
        let mut pump = ExecPump::new(
            Arc::clone(&runtime) as Arc<dyn ExecService>,
            Rc::clone(&store),
        );
        pump.register(doc(), host.downgrade());
        pump
    }));

    submit_and_run(&runtime, &spawner, "run-2", "select * from nope");
    let pumped = cx.update(|_window, cx| pump.borrow_mut().pump(cx));

    assert_eq!(pumped.recorded, 1, "{pumped:?}");
    assert_eq!(store.borrow().set_count(&doc()), 1);
    let entry = store.borrow().active(&doc()).cloned().expect("失败也要有条目");
    assert!(entry.failed(), "失败条目必须自报失败");
    assert_eq!(entry.error.as_deref(), Some("表不存在"));
}

/// 非结果形态（提示 / 流 / 取消）不落槽，但终态仍通知宿主——结果区要能显示"影响 0 行"这类提示，
/// 至于显示成什么由宿主投影决定。
#[gpui_kit::test]
fn a_receipt_without_a_table_or_failure_lands_nowhere_but_still_notifies(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (runtime, spawner) = channel(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Message("影响 0 行".into()),
    ));
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });
    let pump = Rc::new(RefCell::new({
        let mut pump = ExecPump::new(
            Arc::clone(&runtime) as Arc<dyn ExecService>,
            Rc::clone(&store),
        );
        pump.register(doc(), host.downgrade());
        pump
    }));

    submit_and_run(&runtime, &spawner, "run-3", "update t set x = 1");
    let pumped = cx.update(|_window, cx| pump.borrow_mut().pump(cx));

    assert_eq!(pumped.finished, 1);
    assert_eq!(pumped.recorded, 0, "{pumped:?}");
    assert_eq!(pumped.captured, 1, "提示要留成卡片快照：{pumped:?}");
    assert_eq!(pumped.skipped, 0, "{pumped:?}");
    assert_eq!(pumped.notified, 1, "终态一律通知（提示 / 取消也要在结果区露面）：{pumped:?}");
    assert_eq!(store.borrow().set_count(&doc()), 0);
    assert!(
        store.borrow().output(&doc()).is_some(),
        "非表格回执必须有卡片数据源，否则宿主拿不到正文"
    );
}

/// 没登记宿主：照样落库（换个窗口打开同一文档时结果还在），只是没人可通知。
#[gpui_kit::test]
fn a_receipt_lands_even_when_no_host_is_registered(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (runtime, spawner) = channel(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Table(table()),
    ));
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let pump = Rc::new(RefCell::new(ExecPump::new(
        Arc::clone(&runtime) as Arc<dyn ExecService>,
        Rc::clone(&store),
    )));

    submit_and_run(&runtime, &spawner, "run-4", "select 1");
    let pumped = cx.update(|cx| pump.borrow_mut().pump(cx));

    assert_eq!(pumped.recorded, 1, "{pumped:?}");
    assert_eq!(pumped.notified, 0, "没有宿主可通知");
    assert_eq!(store.borrow().set_count(&doc()), 1, "落库不依赖界面在不在");
}

/// 同一份文档重复登记只保留最后一个：一个文档只有一个结果区，不能两份宿主都被刷。
#[gpui_kit::test]
fn registering_the_same_document_twice_keeps_only_the_last_host(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let (host, _cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });
    let pump = Rc::new(RefCell::new({
        let mut pump = ExecPump::new(Arc::new(NoService) as Arc<dyn ExecService>, Rc::clone(&store));
        pump.register(doc(), host.downgrade());
        pump.register(doc(), host.downgrade());
        pump
    }));

    assert_eq!(pump.borrow().documents(), vec![doc()], "重复登记必须收敛成一条");
}

/// 空通道：泵取不到事件、不通知、不忙——空闲时不误报。
struct NoService;

impl ExecService for NoService {
    fn submit(&self, request: ExecRequest) -> Result<ExecPlan, ContractError> {
        Err(ContractError::new(format!(
            "测试桩不接受提交：{}",
            request.handle()
        )))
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

#[gpui_kit::test]
fn an_idle_channel_pumps_nothing(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let pump = Rc::new(RefCell::new(ExecPump::new(
        Arc::new(NoService) as Arc<dyn ExecService>,
        Rc::clone(&store),
    )));
    let pumped = cx.update(|cx| pump.borrow_mut().pump(cx));

    assert_eq!(pumped, Pumped::default());
    assert!(!pump.borrow().is_busy());
}
