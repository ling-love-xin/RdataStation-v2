// 责任: 宿主事件出口的窗口级断言——`EditorViewEvent` 三条真的从面板发出：
// 「用户改了」→ `StatusChanged`、「执行失败」→ 带文档与原因、「切到联邦」→ 激活事件；
// 并配一条反证：**程序化写入不冒充用户改动**（`set_value` 内部关事件，面板也不该自己发）。
//
// 为什么要这一套：装配点切换后 workbench 不再 import 编辑器 crate，订阅只能由 app 侧的
// adapter 建立并转发。若这层事件不存在，切换会让"全局状态栏不刷新 / 执行失败不弹通知 /
// 联邦首切不展开右侧"三处静默失效——那是最难在界面上发现的一类回归。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::channel::ExecChannel;
use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::{DocSpec, Shape};
use gpui_kit::{App, AppContext as _, Entity, Focusable as _, Subscription, TestAppContext, Window};
use rds_editor_ui::panel::{
    DocView, EditorPanel, EditorView, EditorViewEvent, SessionView,
};

fn sql_panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-1"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

/// 事件记录器：订阅者只能是**别的实体**（`subscribe_in` 要 `Context<订阅者>`），
/// 而测试没有一个带 `Context` 的宿主视图，所以这里建一个只装收集箱的实体。
struct Recorder {
    events: Rc<RefCell<Vec<EditorViewEvent>>>,
}

/// 订阅面板事件：返回收集箱 + 记录器实体 + 订阅句柄。
///
/// 三者都**必须**由测试持有：实体被 drop 或句柄被 drop 都会当场取消订阅（gpui 的语义），
/// 那样断言会变成"什么都没收到"的假红。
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

#[gpui_kit::test]
fn a_real_edit_reports_status_changed(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "select 1", window, cx)
    });
    let (seen, _recorder, _sub) = cx.update(|window, cx| collect(&view, window, cx));

    // 真编辑必须走**用户的输入路径**：内核的编辑信号只在用户输入时发（`set_value` 静默）。
    // 所以先把焦点交给正文内核，出帧后敲一个字符，而不是直接调 `perform`——
    // 后者经 `dispatch_action` 派发，焦点不在内核时根本到不了它（已登记的内核缺口）。
    cx.update(|window, cx| {
        let handle = view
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
    cx.simulate_keystrokes("a");
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    let events = seen.borrow().clone();
    assert_eq!(
        events,
        vec![EditorViewEvent::StatusChanged],
        "用户改动必须报一次状态变化（宿主靠它刷新全局状态栏）"
    );
    cx.update(|_window, cx| {
        assert_ne!(
            view.read(cx).text(cx),
            "select 1",
            "这一条同时验证按键真的进了内核（事件不是凭空发的）"
        );
        assert!(view.read(cx).panel().dirty(), "改动同时翻脏标");
    });
}

#[gpui_kit::test]
fn a_programmatic_write_does_not_report_status_changed(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "select 1", window, cx)
    });
    let (seen, _recorder, _sub) = cx.update(|window, cx| collect(&view, window, cx));

    // 反证：打开文件 / 追加 SQL / 会话恢复都走 `set_value`，内核不发 Change，面板也不许自己发
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.set_text("select 2", window, cx));
    });

    assert!(
        seen.borrow().is_empty(),
        "程序化写入不得冒充用户改动（否则每次恢复会话都会把文档标脏）"
    );
}

#[gpui_kit::test]
fn an_execution_failure_carries_the_document_and_the_reason(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "", window, cx)
    });
    let (seen, _recorder, _sub) = cx.update(|window, cx| collect(&view, window, cx));

    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.report_failure("语法错误：第 1 行缺 FROM", cx)
        });
    });

    let events = seen.borrow().clone();
    assert_eq!(
        events,
        vec![EditorViewEvent::ExecutionFailed {
            document: DocumentId::new("doc-1"),
            reason: "语法错误：第 1 行缺 FROM".to_string(),
        }],
        "失败事件必须带上文档与可直接展示的原因（宿主据此弹全局错误通知）"
    );
}

#[gpui_kit::test]
fn switching_to_federated_reports_activation_and_updates_the_channel(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "", window, cx)
    });
    let (seen, _recorder, _sub) = cx.update(|window, cx| collect(&view, window, cx));

    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.set_channel(ExecChannel::Federated, cx));
    });

    let events = seen.borrow().clone();
    assert_eq!(
        events,
        vec![
            EditorViewEvent::FederatedChannelActivated,
            EditorViewEvent::StatusChanged
        ],
        "切到联邦要报激活（宿主展开右侧数据对象）并刷新状态栏"
    );
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).panel().session().channel(),
            ExecChannel::Federated,
            "面板自己的通道字段必须同步落定（事件是投影，状态才是权威）"
        );
    });

    // 反证：切回源库只报状态，不再误报"联邦激活"（否则宿主会反复抢开右侧面板）
    seen.borrow_mut().clear();
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.set_channel(ExecChannel::Source, cx));
    });
    assert_eq!(
        seen.borrow().clone(),
        vec![EditorViewEvent::StatusChanged],
        "非联邦切换不得报联邦激活"
    );
}

/// 会话恢复是一串静默写入，宿主看到的状态栏要在恢复末尾刷新一次
#[gpui_kit::test]
fn a_session_restore_ends_with_one_status_change(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "", window, cx)
    });
    let (seen, _recorder, _sub) = cx.update(|window, cx| collect(&view, window, cx));

    let snapshot = editor_model::recovery::SavedDoc {
        key: "d:/proj/a.sql".into(),
        path: None,
        spec: DocSpec::single(SQL),
        channel: ExecChannel::Source,
        connection: None,
        content: "select 42".into(),
        cursor: 9,
        selection: None,
        schema: Some("main".into()),
        tab_size: Some(4),
        hard_tabs: Some(false),
        toolbar: None,
    };
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.restore(&snapshot, window, cx));
    });

    assert_eq!(
        seen.borrow().clone(),
        vec![EditorViewEvent::StatusChanged],
        "恢复只报一次状态（内部的 set_value / select_range 都不发事件）"
    );
}

/// 自定义工具栏改布局：真变了报一次状态（宿主靠这条重存 `SavedDoc.toolbar`），空操作不报
#[gpui_kit::test]
fn a_toolbar_customize_change_reports_status_changed(cx: &mut TestAppContext) {
    use editor_model::toolbar::ToolbarItemId;
    use rds_editor_ui::chrome::toolbar_customize::ToolbarOp;

    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "select 1", window, cx)
    });
    let (seen, _recorder, _sub) = cx.update(|window, cx| collect(&view, window, cx));

    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.apply_toolbar_op(
                ToolbarOp::SetVisible {
                    id: ToolbarItemId::ExecCurrent,
                    on: true,
                },
                window,
                cx,
            );
        });
    });
    assert_eq!(
        seen.borrow().clone(),
        vec![EditorViewEvent::StatusChanged],
        "布局真改了必须报一次状态变化"
    );

    // 隐藏「执行」主按钮：模型按 `fixed_visible` 拒绝，属于空操作
    cx.update(|window, cx| {
        let changed = view.update(cx, |view, cx| {
            view.apply_toolbar_op(
                ToolbarOp::SetVisible {
                    id: ToolbarItemId::ExecRun,
                    on: false,
                },
                window,
                cx,
            )
        });
        assert!(!changed, "执行主按钮不可隐藏");
    });
    assert_eq!(
        seen.borrow().clone(),
        vec![EditorViewEvent::StatusChanged],
        "空操作不得重复上报（宿主不该为一次没发生的变化重存）"
    );
}
