// 责任: 执行回执泵（M6a-3-5-1）的行为断言——真通道 + 假后端把一次提交跑成事件，
//       泵把终态落进结果存储并通知已登记宿主；不入槽的形态既不落库也不通知。
//!
//! 纪律：`#[gpui_kit::test]` 下不通配导入；实体访问一律包在 `cx.update(|window, cx| …)` 里。
//! 泵本身不是 GPUI 实体（只有 `schedule` 需要 Entity），所以用例直接拿 `Rc<RefCell<…>>` 驱动。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use editor_model::channel::ExecChannel;
use editor_model::command::SpecView;
use editor_model::contract::exec::{ExecEvent, ExecHandle, ExecPlan, ExecRequest, ExecService};
use editor_model::contract::{BoxFuture, ContractError};
use editor_model::ids::{ConnRef, DocumentId};
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::result::{CellValue, Column, Envelope, ExecMeta, Outcome, Placement, TableData};
use editor_model::session::{BackendKind, ExecTarget};
use editor_model::spec::Shape;
use editor_runtime::exec::{ExecRuntime, Spawner};
use editor_runtime::testing::FakeBackend;
use editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};
use gpui_kit::{AppContext as _, TestAppContext};
use rds_app::editor_exec_pump::{ExecPump, Failure, Pumped};
use rds_app::editor_result_exec::{CommitDraft, PanelFacts, Reply};
use rds_app::editor_result_store::EditorResultStore;
use rds_app::editor_result_view::EditorResultHost;
use result_panel::changes::CellChange;
use result_panel::ports::ResultRequest;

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

/// 测试 App 装配：`gpui_kit::init` 后摆一份默认全局设置。
///
/// #39-a 起内层结果 Dock（`WorkspaceDock::new`）经 `SettingsService::get` 读外观
/// （标签栏变体 / 最大宽度），而 `EditorResultHost::new` 会构造该 Dock；不注册
/// `Settings` 全局状态会在 `cx.global::<Settings>()` 处 panic（与 `editor_gateway.rs`
/// 的测试夹具同口径：测试不读用户磁盘配置，只给默认值）。
fn init_test_app(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(|cx| {
        if !cx.has_global::<settings::model::Settings>() {
            cx.set_global(settings::model::Settings::default());
        }
    });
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
            let mut guard = queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.push(future);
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
    init_test_app(cx);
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
    assert_eq!(
        store.borrow().set_count(&doc()),
        1,
        "结果集条数是唯一的落库判据"
    );
    assert!(!runtime.is_busy(), "跑完之后通道不再忙");
}

/// 失败回执不占结果集槽：转成消息卡（`captured`），并照常通知宿主刷新消息区。
#[gpui_kit::test]
fn a_failure_receipt_becomes_a_message_card_instead_of_a_set(cx: &mut TestAppContext) {
    init_test_app(cx);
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

    assert_eq!(pumped.recorded, 0, "失败不进结果集槽：{pumped:?}");
    assert_eq!(pumped.captured, 1, "失败转消息卡：{pumped:?}");
    assert_eq!(pumped.notified, 1, "消息区仍要刷新：{pumped:?}");
    assert_eq!(store.borrow().set_count(&doc()), 0);
    let store_ref = store.borrow();
    let receipt = store_ref
        .latest_receipt(&doc())
        .expect("错误正文留在结构化回执日志");
    assert!(matches!(&receipt.outcome, Outcome::Error(reason) if reason == "表不存在"));
}

/// 失败回流（N5-3）：失败即使不占结果槽，也要交出一份"哪份文档 / 为什么"，供失败回流使用
///
/// 断言两条：①回流口拿到的是信封里的原文与正确文档；②没设回流口时不报错
/// （`report` 返回 0）——装配点漏设不该让执行链路崩掉。
#[gpui_kit::test]
fn a_failure_is_reported_back_for_a_global_notification(cx: &mut TestAppContext) {
    init_test_app(cx);
    let (runtime, spawner) = channel(FakeBackend::failing(BackendKind::Connection, "表不存在"));
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let seen: Rc<RefCell<Vec<Failure>>> = Rc::new(RefCell::new(Vec::new()));
    let seen_in = Rc::clone(&seen);
    let pump = Rc::new(RefCell::new(ExecPump::new(
        Arc::clone(&runtime) as Arc<dyn ExecService>,
        Rc::clone(&store),
    )));

    submit_and_run(&runtime, &spawner, "run-3", "select * from nope");

    // 没设回流口：消息卡照旧生成，回流 0 条（不 panic、不吞事件）
    let pumped = cx.update(|cx| pump.borrow_mut().pump(cx));
    assert_eq!(pumped.captured, 1, "{pumped:?}");
    assert_eq!(pumped.recorded, 0, "失败不占结果槽：{pumped:?}");
    assert_eq!(pumped.failures.len(), 1, "{pumped:?}");
    let reported = cx.update(|cx| pump.borrow().report(&pumped.failures, cx));
    assert_eq!(reported, 0, "没设回流口时不该报出去");

    // 设上回流口：同一批失败原样交出
    pump.borrow_mut().set_failure_sink(Rc::new(
        move |failures: &[Failure], _cx: &mut gpui_kit::App| {
            seen_in.borrow_mut().extend(failures.iter().cloned());
        },
    ));
    let reported = cx.update(|cx| pump.borrow().report(&pumped.failures, cx));
    assert_eq!(reported, 1, "设了口就该交出 1 条");
    let seen = seen.borrow();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].document, doc(), "失败要记住是哪份文档");
    assert_eq!(seen[0].reason, "表不存在", "原因必须是信封原文");
}

/// 非结果形态（提示 / 流 / 取消）不落槽，但终态仍通知宿主——结果区要能显示"影响 0 行"这类提示，
/// 至于显示成什么由宿主投影决定。
#[gpui_kit::test]
fn a_receipt_without_a_table_or_failure_lands_nowhere_but_still_notifies(cx: &mut TestAppContext) {
    init_test_app(cx);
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
    assert_eq!(
        pumped.notified, 1,
        "终态一律通知（提示 / 取消也要在结果区露面）：{pumped:?}"
    );
    assert_eq!(store.borrow().set_count(&doc()), 0);
    assert!(
        store.borrow().latest_receipt(&doc()).is_some(),
        "非表格回执必须有结构化回执，否则单元输出页拿不到正文"
    );
}

/// 没登记宿主：照样落库（换个窗口打开同一文档时结果还在），只是没人可通知。
#[gpui_kit::test]
fn a_receipt_lands_even_when_no_host_is_registered(cx: &mut TestAppContext) {
    init_test_app(cx);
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
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let (host, _cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });
    let pump = Rc::new(RefCell::new({
        let mut pump = ExecPump::new(
            Arc::new(NoService) as Arc<dyn ExecService>,
            Rc::clone(&store),
        );
        pump.register(doc(), host.downgrade());
        pump.register(doc(), host.downgrade());
        pump
    }));

    assert_eq!(
        pump.borrow().documents(),
        vec![doc()],
        "重复登记必须收敛成一条"
    );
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
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let pump = Rc::new(RefCell::new(ExecPump::new(
        Arc::new(NoService) as Arc<dyn ExecService>,
        Rc::clone(&store),
    )));
    let pumped = cx.update(|cx| pump.borrow_mut().pump(cx));

    assert_eq!(pumped, Pumped::default());
    assert!(!pump.borrow().is_busy());
}

/// 两列网格（提交要「键列 + 被改列」两列才生成得出 UPDATE）
fn two_columns() -> TableData {
    TableData::new(
        vec![Column::new("id", "int8"), Column::new("name", "text")],
        vec![vec![CellValue::Int(1), CellValue::Text("甲".into())]],
        false,
    )
    .expect("行宽一致")
}

/// 写回提交（M6a-3-6-4）：宿主把 `CommitPending` 交出口时，事实里必须**已经带好**一批
/// `UPDATE` 草稿（含逐条行映射），出口拿到就能直接发、不用回手读宿主（那是 gpui 硬 panic）。
#[gpui_kit::test]
fn a_commit_request_reaches_the_sink_with_an_update_draft(cx: &mut TestAppContext) {
    init_test_app(cx);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    {
        let mut landed = store.borrow_mut();
        landed.record(
            Envelope::new("doc-1", "run-1", Some(10), Outcome::Table(two_columns())).with_meta(
                ExecMeta {
                    sql: "select id, name from t".to_string(),
                    connection: Some("本地 DuckDB".to_string()),
                    channel: ExecChannel::Source,
                    placement: Placement::Replace,
                    affected_rows: None,
                    has_more: false,
                    audit: None,
                    spill: None,
                },
            ),
        );
        // 主键探测的产物（3-6-3）先回填，再改一格
        assert!(
            landed
                .store_mut()
                .set_key_columns(&doc(), 0, Some(vec!["id".to_string()])),
            "空键槽应能被回填"
        );
        landed.store_mut().mutate_change_set(&doc(), 0, |changes| {
            changes.upsert(CellChange::pending(0, 1, "甲", "乙"));
        });
    }

    type DraftSlot = Option<Result<CommitDraft, String>>;
    let seen: Rc<RefCell<Vec<DraftSlot>>> = Rc::new(RefCell::new(Vec::new()));
    let seen_in = seen.clone();
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx).with_exec_sink(Rc::new(
            move |pairs: Vec<(ResultRequest, PanelFacts)>, _window, _cx| {
                pairs
                    .into_iter()
                    .map(|(request, facts)| {
                        assert_eq!(
                            request,
                            ResultRequest::CommitPending,
                            "这一轮只该有一条提交请求"
                        );
                        seen_in.borrow_mut().push(facts.commit);
                        Reply::Submitted(Vec::new())
                    })
                    .collect()
            },
        ))
    });

    cx.update(|window, cx| {
        host.update(cx, |host, cx| {
            // 宿主不再预建占位页：先 refresh 让已落库的结果经 pending → materialize 建页并激活，
            // 提交请求才有活动结果队列与面板事实可投递。
            host.refresh(window, cx);
            host.request(ResultRequest::CommitPending, cx);
            let leftover = host.flush_actions(window, cx);
            assert!(leftover.is_empty(), "装了出口就不该有请求剩在宿主手里");
        })
    });

    let seen = seen.borrow();
    assert_eq!(seen.len(), 1, "提交请求必须真的到了出口");
    let draft = seen[0]
        .clone()
        .expect("宿主必须把草稿算好递出去")
        .expect("有键 + 有变更：草稿要能生成");
    assert!(
        draft.sql.contains("UPDATE t SET name = '乙'") && draft.sql.contains("WHERE id = 1"),
        "UPDATE 文本要带来源表与定位键：{}",
        draft.sql
    );
    assert_eq!(
        draft.in_flight.per_line,
        vec![(0, vec![1])],
        "逐条行映射要能回投冲突"
    );
    assert_eq!(draft.in_flight.set_index, 0);
    assert!(
        store.borrow().commit_in_flight().is_none(),
        "宿主只算草稿，不发也不登记：登记在途是出口发出去之后的事"
    );
}

/// 审计回流（C6e）：每条终态信封都把 `(文档, 徽标)` 交给回流口——`None` 也交（这次没写审计），
/// 没设口则不交。面板侧 `set_audit` 真的变了才发 `StatusChanged`。
#[gpui_kit::test]
fn every_receipt_hands_its_audit_badge_to_the_sink_and_the_view_shows_it(cx: &mut TestAppContext) {
    init_test_app(cx);
    let (runtime, spawner) = channel(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Table(table()),
    ));
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let seen: Rc<RefCell<Vec<(DocumentId, Option<String>)>>> = Rc::new(RefCell::new(Vec::new()));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });
    let editor = cx.update(|_window, cx| host.read(cx).editor().clone());
    let editor_in = editor.downgrade();
    let seen_in = Rc::clone(&seen);
    let pump = Rc::new(RefCell::new({
        let mut pump = ExecPump::new(
            Arc::clone(&runtime) as Arc<dyn ExecService>,
            Rc::clone(&store),
        );
        // 回流口里直接把徽标写进面板（装配点经网关做同一件事，这里不装整套网关）
        pump.set_audit_sink(Rc::new(move |document, audit, cx| {
            seen_in
                .borrow_mut()
                .push((document.clone(), audit.map(str::to_string)));
            if let Some(view) = editor_in.upgrade() {
                view.update(cx, |view, view_cx| {
                    view.set_audit(audit.map(str::to_string), view_cx)
                });
            }
        }));
        pump
    }));

    submit_and_run(&runtime, &spawner, "run-1", "select 1");
    cx.update(|_window, cx| pump.borrow_mut().pump(cx));

    let seen = seen.borrow();
    assert_eq!(seen.len(), 1, "一条终态交一次：{seen:?}");
    assert_eq!(seen[0].0, doc(), "要记住是哪份文档");
    assert_eq!(
        seen[0].1, None,
        "假后端的信封没带徽标：照实交 `None`，不编一句「已记入审计」"
    );

    // 面板侧：给了就摆；`None` 把上一条摘掉（失败回执不该顶着上一条的徽标）
    cx.update(|window, cx| {
        editor.update(cx, |view, view_cx| {
            view.set_audit(Some("已记入审计 · prod".to_string()), view_cx);
            assert_eq!(view.audit(), Some("已记入审计 · prod"));
            view.set_audit(None, view_cx);
            assert_eq!(view.audit(), None);
        });
        let _ = window;
    });
}

/// 批执行续跑（M7-F-4 `ExecBatch`）：每条终态信封到账都要问一次「这条文档还有下一条吗」——
/// 成功与失败都推进（批的口径是逐条独立、失败不中断）；没设口则不交。
#[gpui_kit::test]
fn every_receipt_asks_the_advance_sink_whether_another_statement_is_queued(
    cx: &mut TestAppContext,
) {
    init_test_app(cx);
    let (runtime, spawner) = channel(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Table(table()),
    ));
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let seen: Rc<RefCell<Vec<DocumentId>>> = Rc::new(RefCell::new(Vec::new()));
    let seen_in = Rc::clone(&seen);
    let pump = Rc::new(RefCell::new({
        let mut pump = ExecPump::new(
            Arc::clone(&runtime) as Arc<dyn ExecService>,
            Rc::clone(&store),
        );
        pump.set_advance_sink(Rc::new(move |document, handle, kind, reason| {
            // 三样事实都要递到：句柄认格号、种类与原文认成败（逐格「全部运行」靠它们推进）
            assert!(
                handle.starts_with("run-"),
                "句柄原样递出去（收到 {handle}）"
            );
            assert_ne!(
                kind,
                editor_model::result::ResultKind::Error,
                "这两条都是表格回执"
            );
            assert!(reason.is_empty(), "没有失败原文：{reason}");
            seen_in.borrow_mut().push(document.clone());
        }));
        pump
    }));

    submit_and_run(&runtime, &spawner, "run-1", "select 1");
    cx.update(|cx| pump.borrow_mut().pump(cx));
    submit_and_run(&runtime, &spawner, "run-2", "select 2");
    cx.update(|cx| pump.borrow_mut().pump(cx));

    let seen = seen.borrow();
    assert_eq!(seen.len(), 2, "两条终态各问一次：{seen:?}");
    assert!(
        seen.iter().all(|document| document == &doc()),
        "问的是回执所属的那份文档：{seen:?}"
    );
}

/// 逐格输出（刀 D-3）：`Started` / `Chunk` / `Finished` 三路都进格账，流式文本按句柄累积；
/// 单文档执行的句柄（`run-N`）不进格账——那是 SQL 结果区的事。
#[gpui_kit::test]
fn cell_events_fill_the_cell_ledger_and_plain_handles_stay_out(cx: &mut TestAppContext) {
    use editor_model::result::{Stream, StreamChunk};

    init_test_app(cx);
    let service = Arc::new(ScriptedService::new(vec![
        ExecEvent::Started {
            document: doc(),
            handle: "cell-1-1".into(),
        },
        ExecEvent::Chunk {
            document: doc(),
            handle: "cell-1-1".into(),
            chunk: StreamChunk::new(Stream::Stdout, "hello "),
        },
        ExecEvent::Chunk {
            document: doc(),
            handle: "cell-1-1".into(),
            chunk: StreamChunk::new(Stream::Stdout, "world\n"),
        },
        ExecEvent::Finished {
            envelope: Envelope::new(
                doc().as_str(),
                "cell-1-1",
                Some(7),
                Outcome::Message("ok".into()),
            )
            .with_meta(ExecMeta::default()),
        },
        // 单文档执行：不该在格账里留痕
        ExecEvent::Started {
            document: doc(),
            handle: "run-9".into(),
        },
    ]));
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let pump = Rc::new(RefCell::new(ExecPump::new(
        Arc::clone(&service) as Arc<dyn ExecService>,
        Rc::clone(&store),
    )));

    let pumped = cx.update(|cx| pump.borrow_mut().pump(cx));

    assert_eq!(pumped.started, 2, "{pumped:?}");
    assert_eq!(pumped.chunks, 2, "{pumped:?}");
    assert_eq!(pumped.finished, 1, "{pumped:?}");
    assert_eq!(
        pumped.cells, 4,
        "格账只记 cell- 句柄的三条路（1 受理 + 2 段 + 1 终态）：{pumped:?}"
    );

    let cells = pump.borrow().cells().clone();
    let cards = cells.borrow();
    let card = cards.get(&doc(), "cell-1-1").expect("这一格有卡");
    assert_eq!(card.index, 1);
    assert_eq!(card.stream, "hello world\n", "流式文本按到达顺序拼");
    assert_eq!(
        card.state,
        rds_app::editor_cell_outputs::CellState::Done {
            elapsed_ms: Some(7)
        }
    );
    assert!(cards.get(&doc(), "run-9").is_none(), "单文档句柄不进格账");
}

/// 一次 drain 就交完的桩：把预置事件原样吐出（不接提交）
struct ScriptedService {
    events: Mutex<Vec<ExecEvent>>,
}

impl ScriptedService {
    fn new(events: Vec<ExecEvent>) -> Self {
        Self {
            events: Mutex::new(events),
        }
    }
}

impl ExecService for ScriptedService {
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
        let mut guard = self
            .events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *guard)
    }

    fn is_busy(&self) -> bool {
        false
    }
}
