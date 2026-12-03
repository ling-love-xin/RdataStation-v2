// 责任: 不可见字符这一刀的断言——① 状态栏那一格的文案四态（纯模型，无窗口）；
// ② 两个开关真的落到内核（空白字符进内核字段、隐藏字符进 `RangeDecorationCollection`，
//    后者用 `get_ranges` 从内核读回来）；③ 文本换掉后区间跟着重算（字节偏移会全失效）；
// ④ `editor-invisibles` 触发器真的画进状态栏（否则"有格子点不着"）。
//
// 纪律同 `panel_view.rs` / `status_panels.rs`：`#[gpui_kit::test]` 下不通配导入，
// 实体访问包在 `cx.update` 里；不断言颜色（颜色来自主题）。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::chrome::status_bar::Invisibles;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

/// 带两个隐藏字符的 SQL：`a` + ZWSP(3B) + NBSP(2B) + `b`
const TEXT: &str = "a\u{200B}\u{00A0}b";

fn panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-invisibles"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

#[test]
fn status_label_has_four_states() {
    assert_eq!(Invisibles::default().label(), "不可见", "两个都关：只出标识");
    assert_eq!(Invisibles { spaces: true, hidden: false }.label(), "不可见 · 空白");
    assert_eq!(Invisibles { spaces: false, hidden: true }.label(), "不可见 · 隐藏");
    assert_eq!(Invisibles { spaces: true, hidden: true }.label(), "不可见 · 全部");
    // 色调判据：开一个就翻正常色（关着是 muted 补充说明）
    assert!(!Invisibles::default().any());
    assert!(Invisibles { spaces: true, hidden: false }.any());
    assert!(Invisibles { spaces: false, hidden: true }.any());
}

#[gpui_kit::test]
fn toggles_reach_the_kernel_and_ranges_follow_the_text(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(gpui_kit::component::init);
    let slot: Rc<RefCell<Option<gpui_kit::Entity<EditorView>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_root, mut cx) = cx.add_window_view(move |window, cx| {
        use gpui_kit::component::Root;
        use gpui_kit::AppContext as _;
        let view = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, TEXT, window, cx));
        *slot_in.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("视图已建");
    draw(&mut cx);

    // 起手：两个都关，内核集合空
    assert_eq!(cx.update(|_window, cx| view.read(cx).invisibles(cx)), Invisibles::default());
    assert!(
        cx.update(|_window, cx| view.read(cx).invisible_ranges(cx)).is_empty(),
        "关着时不该有标注区间"
    );

    // 空白字符：只翻视图态（渲染完全在内核，本层没有可断言的产物）
    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| view.set_show_whitespaces(true, window, view_cx));
    });
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).invisibles(cx)),
        Invisibles { spaces: true, hidden: false }
    );
    draw(&mut cx);

    // 隐藏字符：区间必须真进内核（`get_ranges` 从内核集合读回，不是本地缓存）
    cx.update(|_window, cx| {
        view.update(cx, |view, view_cx| view.set_show_invisible(true, view_cx));
    });
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).invisibles(cx)),
        Invisibles { spaces: true, hidden: true }
    );
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).invisible_ranges(cx)),
        vec![1..4, 4..6],
        "ZWSP(3 字节) 与 NBSP(2 字节) 各一段，按字节升序"
    );

    // 文本换掉（`set_value` 不发 Change）：区间要跟着新文本重算，不能留旧偏移
    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| view.set_text("ab\u{3000}", window, view_cx));
    });
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).invisible_ranges(cx)),
        vec![2..5],
        "全角空格 U+3000 在 `ab` 之后，占 3 字节"
    );

    // 关掉：集合清空（句柄留着，再开不重建）
    cx.update(|_window, cx| {
        view.update(cx, |view, view_cx| view.set_show_invisible(false, view_cx));
    });
    assert!(cx.update(|_window, cx| view.read(cx).invisible_ranges(cx)).is_empty());
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).invisibles(cx)),
        Invisibles { spaces: true, hidden: false },
        "两个开关互不影响"
    );
}

#[gpui_kit::test]
fn status_segment_is_drawn_and_clickable(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(gpui_kit::component::init);
    let slot: Rc<RefCell<Option<gpui_kit::Entity<EditorView>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_root, mut cx) = cx.add_window_view(move |window, cx| {
        use gpui_kit::component::Root;
        use gpui_kit::AppContext as _;
        let view = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, TEXT, window, cx));
        *slot_in.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    draw(&mut cx);
    draw(&mut cx);

    let bounds = cx
        .debug_bounds("editor-invisibles")
        .expect("不可见字符那一格必须真画进状态栏（否则没有入口）");
    assert!(bounds.size.width > gpui_kit::px(0.), "触发器要有宽，不能是零宽占位");

    // 状态栏模型那一格：文案 + 可点（点开 = 两项显隐）
    let model = cx.update(|_window, cx| view_model(slot.clone(), cx));
    let segment = model
        .segments()
        .iter()
        .find(|segment| segment.text == "不可见")
        .expect("关着时文案是「不可见」");
    assert_eq!(
        segment.action,
        Some(rds_editor_ui::chrome::status_bar::SegmentAction::PickWhitespace)
    );
    assert_eq!(
        segment.slot,
        rds_editor_ui::chrome::status_bar::Slot::Right,
        "右段徽标条（数据格），不是左段的文档身份"
    );
}

/// 取当前状态栏模型（借视图的 `status` 读口，不自己在测试里重拼 Input）
fn view_model(
    slot: Rc<RefCell<Option<gpui_kit::Entity<EditorView>>>>,
    cx: &gpui_kit::App,
) -> rds_editor_ui::chrome::status_bar::StatusBarModel {
    let view = slot.borrow().clone().expect("视图已建");
    view.read(cx).status(cx)
}
