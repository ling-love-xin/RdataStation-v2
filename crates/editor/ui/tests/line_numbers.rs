// 责任: 「显示行号」开关（`editor.show_line_numbers`）的窗口级接线断言。与 `fold_options.rs`
// 同一条纪律：推的是期望值，真正生效的必须是**内核**（vendor patch 的 `is_line_number` 回读口），
// 只改正文字段不落内核就等于开关没用。只断这一条链，行号槽画成什么样不归本文件。
// 不拆理由: 两个用例共用一份建窗夹具，规模远低于门禁 ⑦ 的 500 行门槛。

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

fn panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-line-numbers"),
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

/// 内核此刻的行号开关（读 vendor patch 加的回读口，不是正文的期望值）
fn kernel_line_number(
    view: &gpui_kit::Entity<EditorView>,
    cx: &mut gpui_kit::VisualTestContext,
) -> bool {
    cx.update(|_window, cx| {
        let state = view.read(cx).body().read(cx).state().clone();
        state.read(cx).is_line_number()
    })
}

fn push(view: &gpui_kit::Entity<EditorView>, cx: &mut gpui_kit::VisualTestContext, on: bool) {
    cx.update(|_window, cx| {
        view.update(cx, |view, view_cx| view.set_line_numbers(on, view_cx));
    });
    // 期望值在正文 render 的同步点落内核：出一帧才写
    draw(cx);
    draw(cx);
}

#[gpui_kit::test]
fn show_line_numbers_reaches_the_kernel(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(cx);
    assert!(kernel_line_number(&view, cx), "出厂就是开着的");

    push(&view, cx, false);
    assert!(
        !view.read_with(cx, |view, cx| view.body().read(cx).line_numbers()),
        "期望值先要进正文"
    );
    assert!(
        !kernel_line_number(&view, cx),
        "关行号必须真的落到内核（只记期望值 = 开关照样不管用）"
    );

    push(&view, cx, true);
    assert!(kernel_line_number(&view, cx), "再打开要能回来");
}

/// 重复推同一个值不写内核、也不每帧重写：渲染两帧后值仍是期望值（无重绘回环）
#[gpui_kit::test]
fn same_value_is_not_rewritten(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(cx);
    push(&view, cx, false);
    draw(cx);
    draw(cx);
    assert!(
        !kernel_line_number(&view, cx),
        "已落值稳定，不会被下一帧抹回"
    );
    assert!(!view.read_with(cx, |view, cx| view.body().read(cx).line_numbers()));
}
