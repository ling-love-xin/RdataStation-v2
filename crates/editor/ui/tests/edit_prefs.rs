// 责任: 编辑行为三开关（自动换行 / 自动闭合括号 / 智能缩进）的窗口级断言——`set_edit_prefs`
// 推的是期望值，真正生效必须落在**内核**（`is_soft_wrap` / `is_auto_close` / `is_smart_indent`
// 三个读口，vendor patch 加的回读口），而不是正文自记的账。
// 不拆理由: 一条链路（推 → 渲染同步点 → 内核）一处夹具，规模远低于门禁 ⑦ 的 500 行门槛。

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::body::EditPrefs;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

fn sql_panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-prefs"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

/// 内核此刻的三档（读 vendor patch 加的回读口——不是正文的期望值）
fn kernel(
    view: &gpui_kit::Entity<EditorView>,
    cx: &mut gpui_kit::VisualTestContext,
) -> (bool, bool, bool) {
    cx.update(|_window, cx| {
        let state = view.read(cx).body().read(cx).state().clone();
        let state = state.read(cx);
        (
            state.is_soft_wrap(),
            state.is_auto_close(),
            state.is_smart_indent(),
        )
    })
}

fn push(
    view: &gpui_kit::Entity<EditorView>,
    cx: &mut gpui_kit::VisualTestContext,
    prefs: EditPrefs,
) {
    cx.update(|_window, cx| {
        view.update(cx, |view, view_cx| view.set_edit_prefs(prefs, view_cx));
    });
    // 落值在正文 render 的同步点：出一帧才写内核
    draw(cx);
}

#[gpui_kit::test]
fn edit_prefs_reach_the_kernel(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(),
            &SQL_PROFILE,
            "SELECT *\nFROM t\nWHERE id IN (\n  1\n);\n",
            window,
            cx,
        )
    });
    draw(cx);

    // 出厂三档与内核默认一致（`code_editor` 的 auto_close / smart_indent 都是 true，
    // soft_wrap 也是 true）：建正文没推设置时不能与设置出厂值打架
    assert_eq!(kernel(&view, cx), (true, true, true));

    push(
        &view,
        cx,
        EditPrefs {
            soft_wrap: false,
            auto_close: false,
            smart_indent: false,
        },
    );
    assert_eq!(
        kernel(&view, cx),
        (false, false, false),
        "三档必须真的落到内核（只记期望值 = 开关照样不管用）"
    );

    // 再推回去：已落值与期望值相同就不重复写内核，但值本身要能回来
    push(&view, cx, EditPrefs::default());
    assert_eq!(kernel(&view, cx), (true, true, true));
}

#[gpui_kit::test]
fn pushing_the_same_prefs_does_not_touch_the_kernel(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "SELECT 1;\n", window, cx)
    });
    draw(cx);

    // 与出厂值一致的一推：正文不该因为"推了一次"就重绘或重写内核
    let before = kernel(&view, cx);
    push(&view, cx, EditPrefs::default());
    assert_eq!(kernel(&view, cx), before);
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).body().read(cx).prefs()),
        EditPrefs::default()
    );
}
