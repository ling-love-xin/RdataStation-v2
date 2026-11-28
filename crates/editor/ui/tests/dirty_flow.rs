// 责任: M5-5 脏标回流的窗口级断言——用户真敲键后（1）面板快照翻脏、状态栏出现脏标；
// （2）变更出口带出 `DocumentId`（宿主由此写文档存储）；（3）程序化 `set_text` 不冒充用户改动；
// （4）落盘路径可把脏标翻回洁净。
//!
//! 纪律：`#[gpui_kit::test]` 下不通配导入；实体访问一律包在 `cx.update(|window, cx| …)` 里。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::SQL_PROFILE;
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::{Entity, TestAppContext};
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

fn sql_panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-1"),
        SpecView::new(Shape::Single, editor_model::lang::registry::SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

/// 走内核的用户级编辑入口（与真敲键同一条通路：入撤销栈 + 发 `InputEvent::Change`）
fn type_into(cx: &mut gpui_kit::VisualTestContext, view: &Entity<EditorView>, text: &str) {
    cx.update(|window, cx| {
        let state = view.read(cx).body().read(cx).state().clone();
        state.update(cx, |state, state_cx| state.insert(text, window, state_cx));
    });
}

fn dirty_of(cx: &mut gpui_kit::VisualTestContext, view: &Entity<EditorView>) -> bool {
    cx.update(|_window, cx| view.read(cx).panel().dirty())
}

#[gpui_kit::test]
fn typing_flips_dirty_and_reports_to_the_host(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let hits: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&hits);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "SELECT 1;", window, cx).with_change_sink(
            move |id: &DocumentId, _window, _cx| recorded.borrow_mut().push(id.as_str().to_string()),
        )
    });
    draw(&mut cx);

    assert!(!dirty_of(&mut cx, &view), "刚打开不得是脏的");

    type_into(&mut cx, &view, "x");
    draw(&mut cx);

    assert!(dirty_of(&mut cx, &view), "用户敲键后必须翻脏");
    let reported = hits.borrow().clone();
    assert_eq!(reported, vec!["doc-1".to_string()], "每次改动都要带出文档身份");

    // 状态栏是脏标的消费端：同一份面板快照必须显示"未保存"
    cx.update(|_window, cx| {
        let status = view.read(cx).status(cx);
        let lefts: Vec<String> = status
            .text_for(rds_editor_ui::chrome::status_bar::Slot::Left)
            .into_iter()
            .collect();
        assert!(
            lefts.iter().any(|text| text.contains("未保存")),
            "状态栏左段要出现脏标，实际：{lefts:?}"
        );
    });

    // 第二、三次改动同样上报（不是只报第一次）
    type_into(&mut cx, &view, "y");
    assert_eq!(hits.borrow().len(), 2, "每次改动都上报，不得去重成一次");
}

#[gpui_kit::test]
fn programmatic_write_does_not_look_like_user_editing(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let hits: Rc<RefCell<usize>> = Rc::new(RefCell::new(0));
    let recorded = Rc::clone(&hits);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "SELECT 1;", window, cx).with_change_sink(
            move |_id: &DocumentId, _window, _cx| *recorded.borrow_mut() += 1,
        )
    });
    draw(&mut cx);

    // 打开文件 / 追加 SQL / 另存回填都走这条：不得冒充用户改动
    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| view.set_text("SELECT 2;", window, view_cx));
    });
    draw(&mut cx);

    assert!(!dirty_of(&mut cx, &view), "程序化写入不得把文档标脏");
    assert_eq!(*hits.borrow(), 0, "程序化写入不得触发变更出口");
}

#[gpui_kit::test]
fn saved_document_returns_to_clean(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "SELECT 1;", window, cx)
    });
    draw(&mut cx);

    type_into(&mut cx, &view, "x");
    assert!(dirty_of(&mut cx, &view));

    // 落盘成功后宿主翻回洁净（`set_dirty` 不推进 rev、不清折叠/滚动）
    cx.update(|_window, cx| {
        view.update(cx, |view, view_cx| {
            view.set_dirty(false);
            view_cx.notify();
        });
    });
    draw(&mut cx);
    assert!(!dirty_of(&mut cx, &view), "保存后必须回到洁净");
}

#[gpui_kit::test]
fn dirty_flip_is_idempotent_and_rev_stays_put(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "SELECT 1;", window, cx)
    });
    draw(&mut cx);

    // 已经脏了再标脏：不推进代次（`rev` 是"换了一版内容"，敲键不动它）
    type_into(&mut cx, &view, "x");
    let rev = cx.update(|_window, cx| view.read(cx).panel().rev());
    cx.update(|_window, cx| {
        view.update(cx, |view, view_cx| {
            view.set_dirty(true);
            view_cx.notify();
        });
    });
    assert_eq!(cx.update(|_window, cx| view.read(cx).panel().rev()), rev);
    assert!(dirty_of(&mut cx, &view));
}
