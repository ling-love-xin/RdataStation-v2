// 责任: 工具栏「设为默认」的窗口级断言——重置回的是**用户存的默认**而不是出厂序、
// 清掉默认后重置才回出厂、「设为默认」把当前编码串抛给宿主且本会话布局一动不动。
//
// 为什么单开一个文件：`panel_view.rs` 已顶到门禁 ⑦ 的 1200 行硬拦（同它头部第 11-13 行
// 记的那次拆分），而这几条断言要的是"先灌默认 → 再改布局 → 再重置"的连续状态，
// 塞进工具栏右簇那套夹具里会把它变成两个主题混住的大文件。
//
// 纪律同 `panel_view.rs` / `host_events.rs`：`#[gpui_kit::test]` 下不通配导入，
// 实体访问包在 `cx.update` 里，事件订阅必须由测试持有实体与句柄（drop 即取消）。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use editor_model::toolbar::{ToolbarItemId, ToolbarLayout};
use gpui_kit::{App, AppContext as _, Entity, Subscription, TestAppContext, Window};
use rds_editor_ui::chrome::toolbar_customize::ToolbarOp;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, EditorViewEvent, SessionView};

fn sql_panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-toolbar-default"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

/// 事件记录器：`subscribe_in` 要一个 `Context<订阅者>`，测试没有宿主视图，
/// 所以造一个只装收集箱的实体（同 `host_events.rs` 的做法）。
struct Recorder {
    events: Rc<RefCell<Vec<EditorViewEvent>>>,
}

/// 订阅面板事件；三个返回值都必须由测试持有，否则订阅当场被取消（假红）。
fn collect(
    view: &Entity<EditorView>,
    window: &mut Window,
    cx: &mut App,
) -> (
    Rc<RefCell<Vec<EditorViewEvent>>>,
    Entity<Recorder>,
    Subscription,
) {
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

/// 「重置」的落点是用户存的默认；没有默认时才回出厂九组序。
///
/// 反证方向：把 `EditorPanel::reset_toolbar` 改回无脑 `self.toolbar.reset()`，
/// 第一条断言就红——这正是刀 3 要修的"重置把用户排的布局丢回出厂"。
#[gpui_kit::test]
fn reset_returns_to_the_saved_default_or_the_factory_order(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "select 1", window, cx)
    });

    // 用户存的默认：藏掉「全部运行」（与出厂序必然不同）
    let mut saved = ToolbarLayout::default_layout();
    assert!(
        saved.set_visible(ToolbarItemId::ExecAll, false),
        "夹具前提：这一项必须可藏"
    );
    assert_ne!(
        saved.encode(),
        ToolbarLayout::default_layout().encode(),
        "夹具前提：默认与出厂必须是两份不同的布局"
    );
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.set_toolbar_default(Some(saved.clone()), cx)
        });
    });

    // 本次会话又改了一处（藏「保存」），与默认不同
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.apply_toolbar_op(
                ToolbarOp::SetVisible {
                    id: ToolbarItemId::Save,
                    on: false,
                },
                window,
                cx,
            );
        });
    });
    cx.update(|_window, cx| {
        assert_ne!(
            view.read(cx).toolbar_layout(),
            &saved,
            "夹具前提：本次改动必须与默认不同，否则重置看不出差别"
        );
    });

    // 重置 → 回默认，不是回出厂
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.apply_toolbar_op(ToolbarOp::Reset, window, cx);
        });
    });
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).toolbar_layout(),
            &saved,
            "有默认时「重置」必须回到用户存的那份"
        );
        assert_ne!(
            view.read(cx).toolbar_layout(),
            &ToolbarLayout::default_layout(),
            "有默认时不得退回出厂序"
        );
    });

    // 清掉默认（宿主可以在设置里清）→ 重置回出厂
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.set_toolbar_default(None, cx));
        view.update(cx, |view, cx| {
            view.apply_toolbar_op(ToolbarOp::Reset, window, cx);
        });
    });
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).toolbar_layout(),
            &ToolbarLayout::default_layout(),
            "没有默认时「重置」回到出厂九组序"
        );
    });
}

/// 「设为默认」只上报事实：带出当前编码串，且当前布局一动不动。
///
/// 反证方向：让 `apply_toolbar_op` 在这一支顺手 `reset` 或重建布局，第二条断言就红；
/// 不发事件则第一条红——那正是宿主写不进设置库的失败面。
#[gpui_kit::test]
fn save_as_default_reports_the_code_and_leaves_the_layout_alone(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "select 1", window, cx)
    });
    let (events, _recorder, _sub) = cx.update(|window, cx| collect(&view, window, cx));

    // 先排一份与出厂不同的布局，作为"要存下来的那一份"
    let mut arranged = ToolbarLayout::default_layout();
    assert!(arranged.set_visible(ToolbarItemId::ExecAll, false));
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.set_toolbar_layout(arranged.clone(), cx));
    });
    let expected = arranged.encode();

    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.apply_toolbar_op(ToolbarOp::SaveAsDefault, window, cx);
        });
    });

    let seen = events.borrow();
    // 面板在同一会话里还发过 `StatusChanged`（`set_toolbar_layout` 的落盘信号），
    // 所以这里只挑本刀关心那一条来数
    let reported: Vec<&EditorViewEvent> = seen
        .iter()
        .filter(|event| matches!(event, EditorViewEvent::ToolbarDefaultRequested { .. }))
        .collect();
    assert_eq!(reported.len(), 1, "「设为默认」恰好上报一次");
    assert!(
        matches!(reported[0], EditorViewEvent::ToolbarDefaultRequested { code } if code == &expected),
        "事件必须带出当前布局的编码串，实际收到 {:?}",
        reported[0]
    );
    drop(seen);

    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).toolbar_layout(),
            &arranged,
            "存默认不改布局本身"
        );
    });
}
