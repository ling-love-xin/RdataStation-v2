// 责任: 非 SQL 输出宿主（M6a-3-4a 基础档）的行为断言——回执落进存储后，输出区要能看见：
//       表格 → 只读网格；流 / 富输出 / 提示 / 取消 → 文本卡；失败 → 错误卡；没跑过 → 不占分栏。
//!
//! 纪律：`#[gpui_kit::test]` 下不通配导入；实体访问一律包在 `cx.update(|window, cx| …)` 里。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use editor_model::command::SpecView;
use editor_model::contract::BoxFuture;
use editor_model::contract::exec::{ExecRequest, ExecService};
use editor_model::ids::{ConnRef, DocumentId};
use editor_model::lang::registry::{PYTHON, PYTHON_PROFILE};
use editor_model::result::{
    CellValue, Column, Envelope, ExecMeta, Outcome, ResultKind, RichData, RichOutput, Stream,
    StreamChunk, TableData,
};
use editor_model::session::{BackendKind, ExecTarget};
use editor_model::spec::Shape;
use editor_runtime::exec::{ExecRuntime, Spawner};
use editor_runtime::testing::FakeBackend;
use editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};
use gpui_kit::{AppContext as _, Focusable as _, TestAppContext};
use rds_app::editor_cell_outputs::CellOutputs;
use rds_app::editor_exec_pump::ExecPump;
use rds_app::editor_output_view::EditorOutputHost;
use rds_app::editor_result_store::EditorResultStore;

/// 非 SQL 文档（Python 单篇）：本切片的服务对象
fn doc() -> DocumentId {
    DocumentId::new("note-1")
}

fn panel() -> EditorPanel {
    EditorPanel::new(
        doc(),
        SpecView::new(Shape::Single, PYTHON),
        DocView::new("分析.py", 1),
        SessionView::new(BackendKind::Connection, "本地 Python"),
    )
}

// ---------- 驱动件：手动 spawner + 空 waker（同 `editor_exec_pump` 夹具） ----------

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

/// 一条真通道 + 一个假后端
fn channel(backend: FakeBackend) -> (Arc<ExecRuntime>, ManualSpawner) {
    let spawner = ManualSpawner::default();
    let runtime = Arc::new(ExecRuntime::new(spawner.spawner()).with_backend(Arc::new(backend)));
    (runtime, spawner)
}

fn submit_and_run(runtime: &Arc<ExecRuntime>, spawner: &ManualSpawner, handle: &str, code: &str) {
    let request = ExecRequest::new(
        doc(),
        handle,
        ExecTarget::Connection(ConnRef::new("py")),
        PYTHON,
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

/// 两列三行（`id` 乱序 + `name`）：排序 / 筛选用例要看出「视图行序真的变了」
fn table_of(rows: Vec<Vec<CellValue>>) -> TableData {
    TableData::new(
        vec![Column::new("id", "int8"), Column::new("name", "text")],
        rows,
        false,
    )
    .expect("行宽一致")
}

/// 这份输出表的「当前视图」：列序取 `visible_rows`（按视图行序返回），不是基准数据
fn visible_ids(host: &gpui_kit::Entity<EditorOutputHost>, cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| {
        host.read(cx)
            .grid()
            .read(cx)
            .delegate()
            .visible_rows()
            .iter()
            .map(|row| row[0].clone())
            .collect()
    })
}

/// 起一个输出宿主 + 共用的存储（返回值第二项是宿主所在窗口的上下文）
fn boot(
    cx: &mut TestAppContext,
    store: Rc<RefCell<EditorResultStore>>,
) -> (gpui_kit::Entity<EditorOutputHost>, &mut TestAppContext) {
    let store_in = Rc::clone(&store);
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &PYTHON_PROFILE, "", window, cx));
        EditorOutputHost::new(editor, store_in, window, cx)
    });
    (host, cx)
}

// ---------- 用例 ----------

/// 没跑过：下半栏不挂（`has_content` 为假），编辑器独占整块。
#[gpui_kit::test]
fn nothing_ran_yet_leaves_the_editor_full_height(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let (host, cx) = boot(cx, Rc::clone(&store));

    let snapshot = cx.update(|cx| host.read(cx).snapshot().clone());
    assert!(!snapshot.has_content(), "没跑过不该占分栏：{snapshot:?}");
    assert_eq!(snapshot.kind, None);
}

/// 流输出：落成卡片，正文是 `render_output` 的口径（stderr 带 `err│` 前缀），耗时进状态行。
#[gpui_kit::test]
fn a_stream_receipt_turns_into_a_text_card(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let (runtime, spawner) = channel(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Stream(vec![
            StreamChunk::new(Stream::Stdout, "hello\n"),
            StreamChunk::new(Stream::Stderr, "warn"),
        ]),
    ));
    let (host, cx) = boot(cx, Rc::clone(&store));
    let pump = Rc::new(RefCell::new({
        let mut pump = ExecPump::new(
            Arc::clone(&runtime) as Arc<dyn ExecService>,
            Rc::clone(&store),
        );
        pump.register_plain(doc(), host.downgrade());
        pump
    }));

    submit_and_run(&runtime, &spawner, "run-1", "print('hello')");
    let pumped = cx.update(|cx| pump.borrow_mut().pump(cx));
    assert_eq!(pumped.captured, 1, "流输出必须留成卡片：{pumped:?}");
    assert_eq!(pumped.notified, 1, "登记过的输出宿主要被通知：{pumped:?}");

    let snapshot = cx.update(|cx| host.read(cx).snapshot().clone());
    assert!(!snapshot.has_table, "流不是网格：{snapshot:?}");
    assert_eq!(snapshot.kind, Some(ResultKind::Stream));
    assert!(!snapshot.failed);
    let lines = snapshot.lines.expect("卡片必须有正文");
    assert_eq!(
        lines.lines(),
        ["hello", "err│warn"],
        "stdout / stderr 都要露面"
    );
    assert!(
        snapshot.note.contains("段输出"),
        "状态行取 `Outcome::summary`：{}",
        snapshot.note
    );
}

/// 空流（跑完了没说话）也要显式给一行"（无输出）"，不能装作没跑。
#[gpui_kit::test]
fn an_empty_stream_says_no_output_instead_of_showing_nothing(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let (runtime, spawner) = channel(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Stream(vec![]),
    ));
    let (host, cx) = boot(cx, Rc::clone(&store));
    let pump = Rc::new(RefCell::new({
        let mut pump = ExecPump::new(
            Arc::clone(&runtime) as Arc<dyn ExecService>,
            Rc::clone(&store),
        );
        pump.register_plain(doc(), host.downgrade());
        pump
    }));

    submit_and_run(&runtime, &spawner, "run-2", "pass");
    cx.update(|cx| pump.borrow_mut().pump(cx));

    let snapshot = cx.update(|cx| host.read(cx).snapshot().clone());
    assert!(snapshot.has_content(), "空流也是一条结论：{snapshot:?}");
    assert_eq!(
        snapshot.lines.expect("卡片正文").lines(),
        ["（无输出）"],
        "空流的口径由展示模型给，不在这里另编一句"
    );
}

/// 表格：进只读网格（行 / 列数在状态行，可滚），不是文本快照。
#[gpui_kit::test]
fn a_table_receipt_fills_the_read_only_grid(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let (runtime, spawner) = channel(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Table(table()),
    ));
    let (host, cx) = boot(cx, Rc::clone(&store));
    let pump = Rc::new(RefCell::new({
        let mut pump = ExecPump::new(
            Arc::clone(&runtime) as Arc<dyn ExecService>,
            Rc::clone(&store),
        );
        pump.register_plain(doc(), host.downgrade());
        pump
    }));

    submit_and_run(&runtime, &spawner, "run-3", "df.head()");
    let pumped = cx.update(|cx| pump.borrow_mut().pump(cx));
    assert_eq!(pumped.recorded, 1, "表格进结果槽：{pumped:?}");

    let (snapshot, rows) = cx.update(|cx| {
        let host = host.read(cx);
        (
            host.snapshot().clone(),
            host.grid().read(cx).delegate().row_count_for_test(),
        )
    });
    assert!(snapshot.has_table, "表格档要看网格：{snapshot:?}");
    assert_eq!(snapshot.kind, Some(ResultKind::Table));
    assert_eq!(snapshot.note, "1 行 × 1 列");
    assert_eq!(rows, 1, "网格里必须有那一行（不是只有状态行）");
}

/// 失败：不占结果槽，转消息卡 → 画错误正文（danger 档），不是一张空网格。
#[gpui_kit::test]
fn a_failure_receipt_becomes_an_error_card(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let (runtime, spawner) = channel(FakeBackend::failing(
        BackendKind::Connection,
        "NameError: x 未定义",
    ));
    let (host, cx) = boot(cx, Rc::clone(&store));
    let pump = Rc::new(RefCell::new({
        let mut pump = ExecPump::new(
            Arc::clone(&runtime) as Arc<dyn ExecService>,
            Rc::clone(&store),
        );
        pump.register_plain(doc(), host.downgrade());
        pump
    }));

    submit_and_run(&runtime, &spawner, "run-4", "print(x)");
    let pumped = cx.update(|cx| pump.borrow_mut().pump(cx));
    assert_eq!(pumped.recorded, 0, "失败不占结果槽：{pumped:?}");
    assert_eq!(pumped.captured, 1, "失败转消息卡：{pumped:?}");

    let snapshot = cx.update(|cx| host.read(cx).snapshot().clone());
    assert!(snapshot.failed, "失败消息要按 danger 画：{snapshot:?}");
    assert!(!snapshot.has_table, "失败没有网格可看");
    assert_eq!(snapshot.kind, Some(ResultKind::Error));
    assert_eq!(
        snapshot.lines.expect("错误卡正文").lines(),
        ["[错误] NameError: x 未定义"]
    );
}

/// 取消：中性结论（不是失败），正文 `[已取消]`。
#[gpui_kit::test]
fn a_cancelled_receipt_is_not_reported_as_a_failure(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let (runtime, spawner) = channel(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Cancelled,
    ));
    let (host, cx) = boot(cx, Rc::clone(&store));
    let pump = Rc::new(RefCell::new({
        let mut pump = ExecPump::new(
            Arc::clone(&runtime) as Arc<dyn ExecService>,
            Rc::clone(&store),
        );
        pump.register_plain(doc(), host.downgrade());
        pump
    }));

    submit_and_run(&runtime, &spawner, "run-5", "sleep(10)");
    cx.update(|cx| pump.borrow_mut().pump(cx));

    let snapshot = cx.update(|cx| host.read(cx).snapshot().clone());
    assert!(!snapshot.failed, "取消不是失败：{snapshot:?}");
    assert_eq!(snapshot.kind, Some(ResultKind::Cancelled));
    assert_eq!(snapshot.lines.expect("卡片正文").lines(), ["[已取消]"]);
}

/// 富输出：只给 MIME + 占位说明（像素由后续宿主 loader 读，本切片不做渲染）。
#[gpui_kit::test]
fn a_rich_receipt_shows_its_mime_and_a_placeholder(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let (runtime, spawner) = channel(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Rich(vec![RichOutput::new(
            "text/plain",
            RichData::Text("hi".to_string()),
        )]),
    ));
    let (host, cx) = boot(cx, Rc::clone(&store));
    let pump = Rc::new(RefCell::new({
        let mut pump = ExecPump::new(
            Arc::clone(&runtime) as Arc<dyn ExecService>,
            Rc::clone(&store),
        );
        pump.register_plain(doc(), host.downgrade());
        pump
    }));

    submit_and_run(&runtime, &spawner, "run-6", "display(x)");
    cx.update(|cx| pump.borrow_mut().pump(cx));

    let snapshot = cx.update(|cx| host.read(cx).snapshot().clone());
    assert_eq!(snapshot.kind, Some(ResultKind::Rich));
    assert_eq!(
        snapshot.lines.expect("卡片正文").lines(),
        ["[text/plain] 文本 2 字符"],
        "富输出给 MIME + 占位，不假装已经渲染"
    );
}

/// 先后顺序：先表格后提示 → 当前样子翻成卡片；先提示后表格 → 翻回网格。
///
/// 判据是 `EditorResultStore::latest`（最后一次回执的样子），不是"哪份数据更新鲜"的猜测。
#[gpui_kit::test]
fn the_latest_receipt_decides_between_grid_and_card(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let (host, cx) = boot(cx, Rc::clone(&store));

    // 1) 先一条表格
    cx.update(|cx| {
        store
            .borrow_mut()
            .record(editor_model::result::Envelope::new(
                doc().as_str(),
                "run-7a",
                Some(12),
                Outcome::Table(table()),
            ));
        host.update(cx, |host, cx| host.resync(cx));
    });
    let snapshot = cx.update(|cx| host.read(cx).snapshot().clone());
    assert!(snapshot.has_table, "{snapshot:?}");

    // 2) 再来一条提示：当前样子是卡片，但结果槽没被抹掉
    cx.update(|cx| {
        store
            .borrow_mut()
            .record(editor_model::result::Envelope::new(
                doc().as_str(),
                "run-7b",
                None,
                Outcome::Message("影响 0 行".to_string()),
            ));
        host.update(cx, |host, cx| host.resync(cx));
    });
    let snapshot = cx.update(|cx| host.read(cx).snapshot().clone());
    assert!(!snapshot.has_table, "提示之后网格不该再露头：{snapshot:?}");
    assert_eq!(snapshot.kind, Some(ResultKind::Message));
    assert_eq!(snapshot.note, "影响 0 行");
    assert_eq!(
        store.borrow().set_count(&doc()),
        1,
        "提示不该抹掉上次的网格数据"
    );

    // 3) 再跑一条表格：翻回网格
    cx.update(|cx| {
        store
            .borrow_mut()
            .record(editor_model::result::Envelope::new(
                doc().as_str(),
                "run-7c",
                Some(7),
                Outcome::Table(table()),
            ));
        host.update(cx, |host, cx| host.resync(cx));
    });
    let snapshot = cx.update(|cx| host.read(cx).snapshot().clone());
    assert!(
        snapshot.has_table,
        "新表格必须重新占住当前样子：{snapshot:?}"
    );
}

/// 未登记的输出宿主不影响落库：存储照收，只是没人可通知（与泵的「没宿主照样落」同口径）。
#[gpui_kit::test]
fn a_plain_receipt_still_lands_without_a_registered_host(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let (runtime, spawner) = channel(FakeBackend::new(
        BackendKind::Connection,
        Outcome::Stream(vec![StreamChunk::new(Stream::Stdout, "ok")]),
    ));
    let pump = Rc::new(RefCell::new(ExecPump::new(
        Arc::clone(&runtime) as Arc<dyn ExecService>,
        Rc::clone(&store),
    )));

    submit_and_run(&runtime, &spawner, "run-8", "print('ok')");
    let pumped = cx.update(|cx| pump.borrow_mut().pump(cx));
    assert_eq!(pumped.captured, 1, "{pumped:?}");
    assert_eq!(pumped.notified, 0, "没有宿主可通知");
    assert!(
        store.borrow().output(&doc()).is_some(),
        "卡片数据源必须落在存储里，重开窗口才看得到"
    );
}

/// 只读档的两条列头入口都装了钩子——没装时 `apply_item` 根本不摆这两项，用户看不到排序 / 筛选。
#[gpui_kit::test]
fn the_read_only_grid_accepts_both_column_hooks(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let (host, cx) = boot(cx, Rc::clone(&store));

    let (sort_hook, filter_hook) = cx.update(|cx| {
        let delegate = host.read(cx).grid().read(cx).delegate();
        (
            delegate.has_sort_down_hook(),
            delegate.has_column_filter_hook(),
        )
    });
    assert!(sort_hook, "「按「X」升序 / 降序」必须有落点");
    assert!(filter_hook, "「按值筛选此列 / 清除」必须有落点");
}

/// 表格 + 列头「按此列升序」：**本地**重排视图行序（`visible_rows` 真的变了），数据行数不动；
/// 列名查不到时保持原样（不静默乱排）。
#[gpui_kit::test]
fn sorting_by_a_column_reorders_the_read_only_grid_locally(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let (host, cx) = boot(cx, Rc::clone(&store));

    cx.update(|cx| {
        store
            .borrow_mut()
            .record(editor_model::result::Envelope::new(
                doc().as_str(),
                "run-9",
                None,
                Outcome::Table(table_of(vec![
                    vec![CellValue::Int(3), CellValue::Text("cid".to_string())],
                    vec![CellValue::Int(1), CellValue::Text("ali".to_string())],
                    vec![CellValue::Int(2), CellValue::Text("bob".to_string())],
                ])),
            ));
        host.update(cx, |host, cx| host.resync(cx));
    });
    assert_eq!(visible_ids(&host, cx).join(","), "3,1,2", "入库按原序");

    cx.update(|cx| host.update(cx, |host, cx| host.sort_by_column("id", false, cx)));

    assert_eq!(
        visible_ids(&host, cx).join(","),
        "1,2,3",
        "升序后视图行序必须真的换过来（不是只改了个标签）"
    );
    let (sort, rows) = cx.update(|cx| {
        let delegate = host.read(cx).grid().read(cx).delegate();
        (delegate.sort_state(), delegate.row_count_for_test())
    });
    assert_eq!(
        sort,
        Some((0, false)),
        "排序态落在 id 列（数据列 0）且是升序"
    );
    assert_eq!(rows, 3, "本地排序不动数据：基准行数还是 3");

    // 列名查不到：保持当前顺序与排序态，不 panic、不静默改序
    cx.update(|cx| host.update(cx, |host, cx| host.sort_by_column("nope", true, cx)));
    assert_eq!(
        visible_ids(&host, cx).join(","),
        "1,2,3",
        "未知列名不该改视图行序"
    );
    let sort = cx.update(|cx| host.read(cx).grid().read(cx).delegate().sort_state());
    assert_eq!(sort, Some((0, false)), "未知列名不该替换掉当前排序");
}

/// 表格 + 列头「按值筛选此列」：**本地**按列包含匹配收窄视图行；空值 = 清除（回全部行）。
#[gpui_kit::test]
fn filtering_a_column_narrows_the_read_only_grid_locally(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let (host, cx) = boot(cx, Rc::clone(&store));

    cx.update(|cx| {
        store
            .borrow_mut()
            .record(editor_model::result::Envelope::new(
                doc().as_str(),
                "run-10",
                None,
                Outcome::Table(table_of(vec![
                    vec![CellValue::Int(3), CellValue::Text("cid".to_string())],
                    vec![CellValue::Int(1), CellValue::Text("ali".to_string())],
                    vec![CellValue::Int(2), CellValue::Text("bob".to_string())],
                ])),
            ));
        host.update(cx, |host, cx| host.resync(cx));
    });

    // name 是数据列 1
    cx.update(|cx| host.update(cx, |host, cx| host.filter_column(1, "ali", cx)));
    assert_eq!(
        visible_ids(&host, cx),
        vec!["1".to_string()],
        "只剩命中 ali 的那一行"
    );

    let (len, filter, rows) = cx.update(|cx| {
        let delegate = host.read(cx).grid().read(cx).delegate();
        (
            delegate.view_len(),
            delegate.column_filter().map(|(c, v)| (c, v.to_string())),
            delegate.row_count_for_test(),
        )
    });
    assert_eq!(len, 1, "视图行数收窄");
    assert_eq!(filter, Some((1, "ali".to_string())), "筛选态落在 name 列");
    assert_eq!(rows, 3, "本地筛选不动数据：基准行数还是 3");

    // 空串 = 清除（列头菜单「清除」项的口径）
    cx.update(|cx| host.update(cx, |host, cx| host.filter_column(1, "", cx)));
    assert_eq!(
        visible_ids(&host, cx).join(","),
        "3,1,2",
        "清除后回到原序、全部行可见"
    );
    // 借出的是 `&str`，跨 `update` 只能带一个 owned 判据
    let filter = cx.update(|cx| {
        host.read(cx)
            .grid()
            .read(cx)
            .delegate()
            .column_filter()
            .is_some()
    });
    assert!(!filter, "清除后不该留着筛选态");
}

/// 分析模式（`Shape::Cells`）：下半栏换档成**逐格卡片栈**——一格一张卡、按格号排，
/// 正文走 `render_output` 的同一份口径，失败格单独标色。
#[gpui_kit::test]
fn cells_mode_stacks_one_card_per_cell(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let cells = Rc::new(RefCell::new(CellOutputs::new()));
    {
        let mut ledger = cells.borrow_mut();
        // 先跑完第 2 格、再跑第 1 格：卡片顺序必须按格号，不按到账顺序
        ledger.started(&doc(), "cell-1-1");
        ledger.chunk(
            &doc(),
            "cell-1-1",
            &StreamChunk::new(Stream::Stdout, "loading\n"),
        );
        ledger.finish(
            &Envelope::new(
                doc().as_str(),
                "cell-1-1",
                Some(9),
                Outcome::Stream(vec![StreamChunk::new(Stream::Stdout, "loading\ndone\n")]),
            )
            .with_meta(ExecMeta::default()),
        );
        ledger.finish(
            &Envelope::new(
                doc().as_str(),
                "cell-0-1",
                Some(3),
                Outcome::Error("boom".into()),
            )
            .with_meta(ExecMeta::default()),
        );
    }
    let cells_in = Rc::clone(&cells);
    let store_in = Rc::clone(&store);
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| {
            EditorView::new(
                cells_panel(),
                &PYTHON_PROFILE,
                "# %% [python]\nprint(1)",
                window,
                cx,
            )
        });
        EditorOutputHost::new(editor, store_in, window, cx).with_cells(cells_in)
    });
    cx.update(|_window, cx| host.update(cx, |host, cx| host.resync(cx)));

    let cards = cx.update(|_window, cx| host.read(cx).cards().to_vec());
    assert_eq!(cards.len(), 2, "一格一张卡");
    assert_eq!(cards[0].index, 0, "第 1 格排在前（按格号，不按到账顺序）");
    assert_eq!(cards[1].index, 1);
    assert!(cards[0].failed, "错误格要单独标失败：{cards:?}");
    assert!(
        cards[0].header.contains("第 1 格") && cards[0].header.contains("失败"),
        "{}",
        cards[0].header
    );
    assert!(
        cards[1].header.contains("第 2 格") && cards[1].header.contains("9 ms"),
        "耗时进卡头：{}",
        cards[1].header
    );
    assert!(
        cards[0].header.starts_with("In [2]") && cards[1].header.starts_with("In [1]"),
        "卡头摆执行序号（按执行先后发号，不按格号）：{} / {}",
        cards[0].header,
        cards[1].header
    );
    assert_eq!(
        cards[1].lines.as_ref().map(|lines| lines.join()),
        Some("loading\ndone".to_string()),
        "正文取该格终态（跑时收到的块拼成的流）"
    );
    assert!(!cards[0].running && !cards[1].running, "两个格都已收尾");

    // 没跑过任何格：下半栏不挂（与单卡档同一条口径）
    let fresh = Rc::new(RefCell::new(CellOutputs::new()));
    let store_two = Rc::new(RefCell::new(EditorResultStore::new()));
    let (empty_host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(cells_panel(), &PYTHON_PROFILE, "", window, cx));
        EditorOutputHost::new(editor, store_two, window, cx).with_cells(fresh)
    });
    cx.update(|_window, cx| empty_host.update(cx, |host, cx| host.resync(cx)));
    assert!(
        cx.update(|_window, cx| empty_host.read(cx).cards().is_empty()),
        "没有格卡就不摆卡片栈"
    );
}

/// 编辑一格之后，那张卡的输出要挂「内容已变」——不是静默显示旧结果
#[gpui_kit::test]
fn editing_a_cell_marks_its_output_stale(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let cells = Rc::new(RefCell::new(CellOutputs::new()));
    let text = "# %%\na = 1\n";
    {
        // 提交那一刻的指纹（生产侧由网关在 `run_cell` 成功后写，这里直接按同一口径写）
        let fingerprint = rds_app::editor_cell_outputs::fingerprints(text)[0];
        let mut ledger = cells.borrow_mut();
        ledger.intend(&doc(), "cell-0-1", fingerprint);
        ledger.started(&doc(), "cell-0-1");
        ledger.finish(&Envelope::new(
            doc().as_str(),
            "cell-0-1",
            Some(4),
            Outcome::Message("1".into()),
        ));
    }
    let cells_in = Rc::clone(&cells);
    let store_in = Rc::clone(&store);
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(cells_panel(), &PYTHON_PROFILE, text, window, cx));
        EditorOutputHost::new(editor, store_in, window, cx).with_cells(cells_in)
    });
    cx.update(|_window, cx| host.update(cx, |host, cx| host.resync(cx)));
    assert!(
        cx.update(|_window, cx| !host.read(cx).cards()[0].stale),
        "正文没动过：卡不该挂陈旧"
    );

    // 改正文必须走**用户输入路径**：内核只在用户输入时发 `Change` → 面板发
    // `StatusChanged` → 宿主 deferred 重扫格账判陈旧。`set_text` 是程序化写入，
    // 按契约一个事件都不发（`editor_ui` 的 `tests/host_events.rs` 钉死：打开文件 /
    // 会话恢复不能冒充用户改动），拿它当"编辑"这条用例的前提就不成立。
    cx.update(|window, cx| {
        let handle = host
            .read(cx)
            .editor()
            .read(cx)
            .body()
            .read(cx)
            .state()
            .read(cx)
            .focus_handle(cx);
        window.focus(&handle, cx);
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.simulate_keystrokes("b");
    // deferred 重扫在下一次出帧时落地（0.10.0 下只改状态不刷新会读到上一帧）
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });

    let card = cx.update(|_window, cx| host.read(cx).cards()[0].clone());
    assert!(card.stale, "正文改了：卡要标陈旧（{card:?}）");
    assert!(
        card.header.contains("内容已变"),
        "卡头要如实说这条输出是旧的：{}",
        card.header
    );
}

/// 有格在跑时，状态栏要如实点名是哪一格；终态到了就撤掉
#[gpui_kit::test]
fn a_running_cell_is_reported_in_the_status_bar(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let cells = Rc::new(RefCell::new(CellOutputs::new()));
    let ledger = Rc::clone(&cells);
    let cells_in = Rc::clone(&cells);
    let store_in = Rc::clone(&store);
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx
            .new(|cx| EditorView::new(cells_panel(), &PYTHON_PROFILE, "# %%\na = 1\n", window, cx));
        EditorOutputHost::new(editor, store_in, window, cx).with_cells(cells_in)
    });

    // 受理一格：卡进 `Running`，状态栏左段应出现「第 1 格执行中」
    ledger.borrow_mut().started(&doc(), "cell-0-1");
    cx.update(|_window, cx| host.update(cx, |host, cx| host.resync(cx)));
    let left = cx
        .update(|_window, cx| {
            host.read(cx)
                .editor()
                .read(cx)
                .status(cx)
                .text_for(editor_ui::chrome::status_bar::Slot::Left)
        })
        .expect("左段总有文档身份");
    assert!(left.contains("第 1 格执行中"), "左段 = {left}");

    // 终态到了：执行中撤掉，位置仍报（`1/1`）
    ledger.borrow_mut().finish(&Envelope::new(
        doc().as_str(),
        "cell-0-1",
        Some(5),
        Outcome::Message("1".into()),
    ));
    cx.update(|_window, cx| host.update(cx, |host, cx| host.resync(cx)));
    let left = cx
        .update(|_window, cx| {
            host.read(cx)
                .editor()
                .read(cx)
                .status(cx)
                .text_for(editor_ui::chrome::status_bar::Slot::Left)
        })
        .expect("左段总有文档身份");
    assert!(!left.contains("执行中"), "左段 = {left}");
    assert!(left.contains("1/1"), "位置段仍在：左段 = {left}");
}

/// 「全部运行」的进度：网关写账 → 宿主每拍搬一次 → 状态栏摆字（跑完摘掉、停下留一句）
#[gpui_kit::test]
fn a_batch_progress_is_reported_in_the_status_bar(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let cells = Rc::new(RefCell::new(CellOutputs::new()));
    let ledger = Rc::clone(&cells);
    let cells_in = Rc::clone(&cells);
    let store_in = Rc::clone(&store);
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| {
            EditorView::new(
                cells_panel(),
                &PYTHON_PROFILE,
                "# %%\na = 1\n# %%\nb = 2\n",
                window,
                cx,
            )
        });
        EditorOutputHost::new(editor, store_in, window, cx).with_cells(cells_in)
    });

    // 开跑：一格都还没收终态
    ledger.borrow_mut().begin_run(&doc(), 2);
    cx.update(|_window, cx| host.update(cx, |host, cx| host.resync(cx)));
    let left = cx
        .update(|_window, cx| {
            host.read(cx)
                .editor()
                .read(cx)
                .status(cx)
                .text_for(editor_ui::chrome::status_bar::Slot::Left)
        })
        .expect("左段总有文档身份");
    assert!(left.contains("已跑 0/2"), "左段 = {left}");
    assert_eq!(
        cx.update(|_window, cx| host.read(cx).editor().read(cx).cells_run()),
        Some(editor_ui::panel::CellsRun {
            done: 0,
            total: 2,
            stopped: false
        }),
        "视图态拿到的是宿主的数，不自己数"
    );

    // 跑完一格（失败也算）：`done` 进一位
    ledger.borrow_mut().started(&doc(), "cell-0-1");
    ledger.borrow_mut().settle_run(&doc());
    cx.update(|_window, cx| host.update(cx, |host, cx| host.resync(cx)));
    let left = cx
        .update(|_window, cx| {
            host.read(cx)
                .editor()
                .read(cx)
                .status(cx)
                .text_for(editor_ui::chrome::status_bar::Slot::Left)
        })
        .expect("左段总有文档身份");
    assert!(left.contains("已跑 1/2"), "左段 = {left}");

    // 整批跑完：进度摘掉（不留"已跑 2/2"）
    ledger.borrow_mut().finish_run(&doc(), false);
    cx.update(|_window, cx| host.update(cx, |host, cx| host.resync(cx)));
    let left = cx
        .update(|_window, cx| {
            host.read(cx)
                .editor()
                .read(cx)
                .status(cx)
                .text_for(editor_ui::chrome::status_bar::Slot::Left)
        })
        .expect("左段总有文档身份");
    assert!(!left.contains("已跑"), "左段 = {left}");
    assert_eq!(
        cx.update(|_window, cx| host.read(cx).editor().read(cx).cells_run()),
        None
    );

    // 停下：一句"已停止"留着，用户要知道"排到哪就不跑了"
    ledger.borrow_mut().begin_run(&doc(), 2);
    ledger.borrow_mut().settle_run(&doc());
    ledger.borrow_mut().finish_run(&doc(), true);
    cx.update(|_window, cx| host.update(cx, |host, cx| host.resync(cx)));
    let left = cx
        .update(|_window, cx| {
            host.read(cx)
                .editor()
                .read(cx)
                .status(cx)
                .text_for(editor_ui::chrome::status_bar::Slot::Left)
        })
        .expect("左段总有文档身份");
    assert!(left.contains("已跑 1/2 · 已停止"), "左段 = {left}");
}

/// 折叠态：新到的卡默认展开；`Accordion` 的回写只记「被折叠的句柄」
#[gpui_kit::test]
fn cells_cards_default_open_and_fold_writes_back(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let cells = Rc::new(RefCell::new(CellOutputs::new()));
    {
        let mut ledger = cells.borrow_mut();
        for (index, ms) in [(0usize, 5u64), (1, 6)] {
            let handle = format!("cell-{index}-1");
            ledger.finish(&Envelope::new(
                doc().as_str(),
                handle.as_str(),
                Some(ms),
                Outcome::Stream(vec![StreamChunk::new(Stream::Stdout, "x\n")]),
            ));
        }
    }
    let cells_in = Rc::clone(&cells);
    let store_in = Rc::clone(&store);
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(cells_panel(), &PYTHON_PROFILE, "", window, cx));
        EditorOutputHost::new(editor, store_in, window, cx).with_cells(cells_in)
    });
    cx.update(|_window, cx| host.update(cx, |host, cx| host.resync(cx)));

    let handles = cx.update(|_window, cx| {
        host.read(cx)
            .cards()
            .iter()
            .map(|card| card.cell.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(handles.len(), 2, "两格两卡：{handles:?}");
    assert!(
        cx.update(
            |_window, cx| host.read(cx).is_open(&handles[0]) && host.read(cx).is_open(&handles[1])
        ),
        "新到的卡默认展开（折叠动作不该埋掉刚跑完的输出）"
    );

    // 组件回写的是「展开的下标」（第 2 台开着，第 1 台被折叠）
    cx.update(|_window, cx| host.update(cx, |host, cx| host.set_open_cells(&[1], cx)));
    assert!(
        cx.update(|_window, cx| !host.read(cx).is_open(&handles[0])),
        "第 1 格被折叠"
    );
    assert!(
        cx.update(|_window, cx| host.read(cx).is_open(&handles[1])),
        "第 2 格仍展开"
    );

    // 折叠态跟着句柄走：重排投影后仍是同一格的折叠，而不是同一格号
    cx.update(|_window, cx| host.update(cx, |host, cx| host.resync(cx)));
    assert!(
        cx.update(|_window, cx| !host.read(cx).is_open(&handles[0])),
        "重投影后折叠态不丢"
    );
}

/// 分析模式面板（`Shape::Cells`）
fn cells_panel() -> EditorPanel {
    EditorPanel::new(
        doc(),
        SpecView::new(Shape::Cells, PYTHON),
        DocView::new("分析.py", 1),
        SessionView::new(BackendKind::Connection, "本地 Python"),
    )
}
