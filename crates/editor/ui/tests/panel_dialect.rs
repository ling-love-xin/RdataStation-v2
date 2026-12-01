// 责任: 刀 5b-3（A2 方言）的窗口级断言——方言段落在**左段**、可点、点开有候选；
// `set_dialect` 换值并发出 `DialectChanged`（宿主据此落盘），`clear_dialect` 只收起显示、
// 不冒充"用户选了一个方言"。
//
// 与 `tests/chrome.rs` 分工：那边钉纯模型（文案与色调），这边钉"落到视图之后"的效果——
// 一个只改了 `Input.dialect` 却没人画控件、或换了值状态栏还写着旧方言的实现，都会被这里钉住。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::chrome::status_bar::{SegmentAction, Slot};
use rds_editor_ui::chrome::DialectChoice;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, EditorViewEvent, SessionView};

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

fn panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-dialect"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Process, "进程"),
    )
}

fn dialect(slug: &str, label: &str, selectable: bool) -> DialectChoice {
    DialectChoice {
        slug: slug.to_string(),
        label: label.to_string(),
        selectable,
    }
}

/// 三档候选：两项可点 + 一项社区置灰（顺序就是宿主折好的顺序）
fn choices() -> Vec<DialectChoice> {
    vec![
        dialect("postgres", "PostgreSQL", true),
        dialect("athena", "Athena", true),
        dialect("ansi", "标准 SQL", true),
        dialect("doris", "Doris", false),
    ]
}

#[gpui_kit::test]
fn the_dialect_segment_sits_in_the_left_slot_and_is_clickable(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx)
            .with_dialects(choices())
            .with_dialect(Some(dialect("postgres", "PostgreSQL", true)))
    });
    draw(&mut cx);

    cx.update(|_window, cx| {
        let model = view.read(cx).status(cx);
        let segment = model
            .segments()
            .iter()
            .find(|segment| segment.slot == Slot::Left && segment.text == "PostgreSQL")
            .expect("左段必须有点名方言的那一段");
        assert_eq!(
            segment.action,
            Some(SegmentAction::PickDialect),
            "方言段必须标成可点（否则选择器没有入口）"
        );
        let left = model.text_for(Slot::Left).unwrap_or_default();
        assert!(
            left.contains("单文档") && left.contains("PostgreSQL"),
            "方言跟在文档形状之后（同属\"这份文档是什么\"）：{left}"
        );
        let right = model.text_for(Slot::Right).unwrap_or_default();
        assert!(
            right.contains("SQL") && !right.contains("PostgreSQL"),
            "语言在右段、方言不得跑到右段：{right}"
        );
    });

    assert!(
        cx.debug_bounds("editor-dialect").is_some(),
        "方言段的触发器必须真画进状态栏（模型有文案不等于有人画控件）"
    );
}

#[gpui_kit::test]
fn set_dialect_switches_the_segment_and_repeating_it_is_a_noop(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx)
            .with_dialects(choices())
            .with_dialect(Some(dialect("postgres", "PostgreSQL", true)))
    });
    draw(&mut cx);

    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).dialect().map(|choice| choice.slug.as_str()),
            Some("postgres")
        );
        assert!(
            view.update(cx, |view, cx| {
                view.set_dialect(dialect("athena", "Athena", true), cx)
            }),
            "换到另一项必须报告已换"
        );
        assert_eq!(
            view.read(cx).dialect().map(|choice| choice.slug.as_str()),
            Some("athena"),
            "视图上的方言跟着换"
        );
        let left = view.read(cx).status(cx).text_for(Slot::Left).unwrap_or_default();
        assert!(
            left.contains("Athena") && !left.contains("PostgreSQL"),
            "状态栏跟着换、旧方言不得残留：{left}"
        );
        // 重复点当前项：不重绘（也不该再触发一次落盘）
        assert!(
            !view.update(cx, |view, cx| {
                view.set_dialect(dialect("athena", "Athena", true), cx)
            }),
            "重复点当前方言不该重绘"
        );
    });
}

#[gpui_kit::test]
fn only_a_real_choice_announces_dialect_changed(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx)
            .with_dialects(choices())
            .with_dialect(Some(dialect("postgres", "PostgreSQL", true)))
    });
    draw(&mut cx);

    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&seen);
    let _sub = cx.update(|_window, cx| {
        cx.subscribe(&view, move |_view, event: &EditorViewEvent, _cx| {
            if let EditorViewEvent::DialectChanged { dialect, .. } = event {
                sink.borrow_mut().push(dialect.clone());
            }
        })
    });

    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.set_dialect(dialect("athena", "Athena", true), cx)
        });
        view.update(cx, |view, cx| view.clear_dialect(cx));
        assert!(
            view.read(cx).dialect().is_none(),
            "收起后方言值清空（切回 sql 由宿主按便携层重算）"
        );
        let left = view.read(cx).status(cx).text_for(Slot::Left).unwrap_or_default();
        assert!(!left.contains("Athena") && !left.contains("PostgreSQL"), "收起后左段不得再摆方言：{left}");
    });

    assert_eq!(
        seen.borrow().as_slice(),
        ["athena"],
        "只有用户真选了方言才发事件；收起只是一次显示变化，不得冒充选择（否则宿主会把方言写成空的）"
    );
}
