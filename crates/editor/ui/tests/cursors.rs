// 责任: 多光标 / 列选择这一刀的断言——① 状态栏「N 光标」只在 >1 时出现、且标成可点；
// ② 三条动作真到内核（计数跟着变、塌缩回 1）；③ `Alt+Shift` 拖拽走的那条内核入口
//        （`select_columnar_block` → 每显示行一条选区）真能一次框出多行。
//
// 断言口径：不断言鼠标事件链（那属于 `gpui-base`，它自带 3 条内核测试）；这里钉的是
// "我们的入口调用之后，内核里确实多出了光标 / 选区"——入口错了这条就会红。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::{TestAppContext, VisualTestContext};
use rds_editor_ui::body::colsel::BlockSelect;
use rds_editor_ui::chrome::status_bar::{Segment, SegmentAction, Slot};
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

/// 三行等长文本：列选择有列可言，`Ctrl+Alt+↓` 也有下一行可去
const TEXT: &str = "aaa\nbbb\nccc";

fn panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-cursors"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

/// 状态栏里那一格（单光标时不该存在）
fn cursor_segment(
    slot: &Rc<RefCell<Option<gpui_kit::Entity<EditorView>>>>,
    cx: &mut VisualTestContext,
) -> Option<Segment> {
    let view = slot.borrow().clone().expect("视图已建");
    cx.update(|_window, cx| {
        view.read(cx)
            .status(cx)
            .segments()
            .iter()
            .find(|segment| segment.action == Some(SegmentAction::CursorStat))
            .cloned()
    })
}

#[gpui_kit::test]
fn cursors_reach_the_kernel_and_the_segment_follows(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(gpui_kit::component::init);
    let slot: Rc<RefCell<Option<gpui_kit::Entity<EditorView>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_root, visual) = cx.add_window_view(move |window, cx| {
        use gpui_kit::AppContext as _;
        use gpui_kit::component::Root;
        let view = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, TEXT, window, cx));
        *slot_in.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    draw(visual);
    let view = slot.borrow().clone().expect("视图已建");

    assert_eq!(
        visual.update(|_window, cx| view.read(cx).cursor_count(cx)),
        1
    );
    assert!(cursor_segment(&slot, visual).is_none(), "单光标不摆这一段");

    // 向下加一个：走内核 `AddCursorBelow`（`Ctrl+Alt+↓` 的同一入口）
    visual.update(|window, cx| {
        view.update(cx, |view, view_cx| view.add_cursor_below(window, view_cx));
    });
    draw(visual);
    assert_eq!(
        visual.update(|_window, cx| view.read(cx).cursor_count(cx)),
        2,
        "向下加光标必须真落到内核"
    );
    let segment = cursor_segment(&slot, visual).expect(">1 必须出「N 光标」一段");
    assert_eq!(segment.text, "2 光标", "文案是真实光标数");
    assert_eq!(segment.slot, Slot::Right, "右段徽标条，不是左段文档身份");
    let bounds = visual
        .debug_bounds("editor-cursors")
        .expect("这一格必须真画进状态栏（否则没有入口）");
    assert!(bounds.size.width > gpui_kit::px(0.), "触发器要有宽");

    // 再加一个（两个光标各自向下：第二行的那个落第三行，第一行的那个撞上已存在的第二行被跳过）
    visual.update(|window, cx| {
        view.update(cx, |view, view_cx| view.add_cursor_below(window, view_cx));
    });
    draw(visual);
    assert_eq!(
        visual.update(|_window, cx| view.read(cx).cursor_count(cx)),
        3
    );

    // 只留一个：`Esc` 的同一路径
    visual.update(|window, cx| {
        view.update(cx, |view, view_cx| view.collapse_cursors(window, view_cx));
    });
    draw(visual);
    assert_eq!(
        visual.update(|_window, cx| view.read(cx).cursor_count(cx)),
        1
    );
    assert!(
        cursor_segment(&slot, visual).is_none(),
        "塌缩后这一段必须消失"
    );
    assert!(
        visual.debug_bounds("editor-cursors").is_none(),
        "塌缩后入口不该留在界面上"
    );
}

#[gpui_kit::test]
fn columnar_block_covers_every_row(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(gpui_kit::component::init);
    let slot: Rc<RefCell<Option<gpui_kit::Entity<EditorView>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_root, visual) = cx.add_window_view(move |window, cx| {
        use gpui_kit::AppContext as _;
        use gpui_kit::component::Root;
        let view = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, TEXT, window, cx));
        *slot_in.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    draw(visual);
    let view = slot.borrow().clone().expect("视图已建");

    // 单个光标在 (0,0)，框 (0,1)..(2,1)：跨三行的块 → 内核按显示行各给一条选区
    let outcome = visual
        .update(|_window, cx| view.update(cx, |view, view_cx| view.select_block(1, 9, view_cx)));
    assert_eq!(outcome, BlockSelect::Applied { start: 1, end: 9 });
    draw(visual);
    assert_eq!(
        visual.update(|_window, cx| view.read(cx).cursor_count(cx)),
        3,
        "框三行 = 三条选区（列选择的核心：光标数跟着行数走）"
    );

    // 换个两行的块（第二行到第三行）：光标数跟着选区的行数走
    let two_rows = visual
        .update(|_window, cx| view.update(cx, |view, view_cx| view.select_block(5, 9, view_cx)));
    assert_eq!(two_rows, BlockSelect::Applied { start: 5, end: 9 });
    draw(visual);
    assert_eq!(
        visual.update(|_window, cx| view.read(cx).cursor_count(cx)),
        2,
        "两行块 = 两条选区：光标数由内核按显示行算，不由我们数"
    );
}
