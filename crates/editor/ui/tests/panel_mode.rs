// 责任: 刀 4（模式切换）的窗口级断言——模式段是可点段、触发器真画出来、
// 切到分析把全文包成**一个**单元外壳、切回 SQL 拆掉外壳，语言与模式两轴互不动。
//
// 与 `tests/panel_language.rs` 分工：那条钉语言轴（着色 / 缩进重装），这边钉外壳轴——
// 只改状态栏文案却没换渲染外壳的实现，会让状态栏写着「分析」而正文还是裸编辑器。
//
// 纪律同 `panel_toolbar_chrome.rs`：`#[gpui_kit::test]` 下不通配导入，实体访问包在 `cx.update` 里。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{PYTHON, SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::mode::Mode;
use editor_model::spec::Shape;
use gpui_kit::{App, AppContext as _, Entity, Subscription, TestAppContext, Window};
use rds_editor_ui::chrome::status_bar::{SegmentAction, Slot};
use rds_editor_ui::panel::{
    DocView, EditorPanel, EditorView, EditorViewEvent, SessionView,
};

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

/// 造一个 SQL 单文档面板（模式由 `SpecView` 推出来：`Single` + SQL = SQL 模式）
fn panel(title: &str) -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-mode"),
        SpecView::new(Shape::Single, SQL),
        DocView::new(title, 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

/// 事件收集器（订阅者必须是另一个实体：`subscribe_in` 要 `Context<订阅者>`）
struct Recorder {
    events: Rc<RefCell<Vec<EditorViewEvent>>>,
}

fn collect(
    view: &Entity<EditorView>,
    window: &mut Window,
    cx: &mut App,
) -> (Rc<RefCell<Vec<EditorViewEvent>>>, Entity<Recorder>, Subscription) {
    let events: Rc<RefCell<Vec<EditorViewEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let recorder = cx.new(|_cx| Recorder {
        events: events.clone(),
    });
    let sub = recorder.update(cx, |_, rec_cx| {
        rec_cx.subscribe_in(
            view,
            window,
            |rec, _view, event: &EditorViewEvent, _window, _cx| {
                rec.events.borrow_mut().push(event.clone());
            },
        )
    });
    (events, recorder, sub)
}

#[gpui_kit::test]
fn the_mode_segment_is_clickable_and_the_picker_is_drawn(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel("query.sql"), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(&mut cx);

    cx.update(|_window, cx| {
        let model = view.read(cx).status(cx);
        let mode = model
            .segments()
            .iter()
            .find(|segment| segment.slot == Slot::Left && segment.text == "SQL")
            .expect("左段必须有点名模式的那一段");
        assert_eq!(
            mode.action,
            Some(SegmentAction::PickMode),
            "模式段必须标成可点（否则刀 4 的入口又退回成纯文字）"
        );
        // 反证：右段语言段仍是自己的动作，没被模式段顶掉
        let language = model
            .segments()
            .iter()
            .find(|segment| segment.slot == Slot::Right && segment.text.contains("SQL"))
            .expect("右段语言段在位");
        assert_eq!(language.action, Some(SegmentAction::PickLanguage));
    });

    assert!(
        cx.debug_bounds("editor-mode").is_some(),
        "模式段的触发器必须真画进状态栏（有 `PickMode` 不等于有人画控件）"
    );
}

#[gpui_kit::test]
fn switching_to_analysis_wraps_the_whole_text_in_one_cell(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel("query.sql"),
            &SQL_PROFILE,
            "select 1;\nselect 2;",
            window,
            cx,
        )
    });
    draw(&mut cx);
    cx.update(|_window, cx| {
        assert_eq!(view.read(cx).mode(), Mode::Sql, "SQL 文档开局是 SQL 模式");
        assert_eq!(view.read(cx).spec().shape, Shape::Single);
    });
    assert!(
        cx.debug_bounds("editor-cell-1").is_none(),
        "单文档模式不画单元外壳"
    );

    cx.update(|_window, cx| {
        assert!(
            view.update(cx, |view, cx| view.set_mode(Mode::Analysis, cx)),
            "换成分析必须报告已换"
        );
        assert_eq!(view.read(cx).mode(), Mode::Analysis);
        assert_eq!(
            view.read(cx).spec().shape,
            Shape::Cells,
            "形态位由模式派生，不能两边各说一套"
        );
        let left = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Left)
            .unwrap_or_default();
        assert!(left.contains("分析"), "状态栏模式段跟着换：{left}");
        assert!(!left.contains("SQL"), "旧模式不得残留在左段：{left}");
    });
    draw(&mut cx);
    assert!(
        cx.debug_bounds("editor-cell-1").is_some(),
        "分析模式必须把全文包成一个单元（外壳没画 = 只换了文案的假切换）"
    );

    // 切回 SQL：外壳拆掉、形态回单文档；文本与语言一律不动
    cx.update(|_window, cx| {
        assert!(view.update(cx, |view, cx| view.set_mode(Mode::Sql, cx)));
        assert_eq!(view.read(cx).spec().shape, Shape::Single);
        assert_eq!(view.read(cx).language(), SQL, "换模式不得顺手换语言");
    });
    draw(&mut cx);
    assert!(
        cx.debug_bounds("editor-cell-1").is_none(),
        "切回 SQL 必须拆掉单元外壳"
    );

    // 同模式重复点：不重排
    cx.update(|_window, cx| {
        assert!(
            !view.update(cx, |view, cx| view.set_mode(Mode::Sql, cx)),
            "同模式必须返回 false"
        );
    });
}

#[gpui_kit::test]
fn mode_and_language_move_independently(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel("query.sql"), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(&mut cx);

    // `.sql` 切成 python 语言：模式仍是 SQL（模式不由语言反推，共识 §5）
    cx.update(|_window, cx| {
        assert!(view.update(cx, |view, cx| view.set_language(PYTHON, cx)));
        assert_eq!(view.read(cx).language(), PYTHON);
        assert_eq!(view.read(cx).mode(), Mode::Sql, "换语言不得改模式");
    });

    // python 语言再切分析：语言仍是 python，形态变单元
    cx.update(|_window, cx| {
        assert!(view.update(cx, |view, cx| view.set_mode(Mode::Analysis, cx)));
        assert_eq!(view.read(cx).language(), PYTHON, "换模式不得改语言");
        assert_eq!(view.read(cx).spec().shape, Shape::Cells);
        assert_eq!(view.read(cx).mode(), Mode::Analysis);
    });
}

#[gpui_kit::test]
fn switching_mode_emits_mode_changed_once(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel("query.sql"), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(&mut cx);
    let (events, _recorder, _sub) = cx.update(|window, cx| collect(&view, window, cx));

    cx.update(|_window, cx| {
        assert!(view.update(cx, |view, cx| view.set_mode(Mode::Analysis, cx)));
    });
    draw(&mut cx);
    let changed = events
        .borrow()
        .iter()
        .filter(|event| matches!(event, EditorViewEvent::ModeChanged { .. }))
        .count();
    assert_eq!(changed, 1, "一次切换只发一条 ModeChanged（宿主据此解绑 / 重连）");
    assert!(
        events.borrow().iter().any(|event| matches!(
            event,
            EditorViewEvent::ModeChanged { mode: Mode::Analysis, .. }
        )),
        "事件必须带新模式（宿主不回来再读视图）"
    );

    // 同模式：一条事件都不许再加
    let before = events.borrow().len();
    cx.update(|_window, cx| {
        assert!(!view.update(cx, |view, cx| view.set_mode(Mode::Analysis, cx)));
    });
    draw(&mut cx);
    assert_eq!(events.borrow().len(), before, "同模式不得再发任何事件");
}
