// 责任: 函数手册确认后的「插到光标处」这条落点的窗口级断言——`名字()` 真的进正文、
// 光标停在括号之间、只读文档一个字都不动。
//
// 不拆理由: 三件事共用同一个"建窗口 → 改光标 → 调入口 → 读内核"的短进程，单独再分文件
// 只会把夹具复制三份（与本目录 `panel_view.rs` 头部的拆分理由同一条纪律）。

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

fn sql_panel(read_only: bool) -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-1"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1).with_read_only(read_only),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

#[gpui_kit::test]
fn function_call_lands_at_cursor_with_caret_between_parens(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(false), &SQL_PROFILE, "SELECT 1;", window, cx)
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            // 光标放在行首：插完正文应是"函数调用 + 原句"
            let state = view.body().read(view_cx).state().clone();
            state.update(view_cx, |state, inner| {
                state.set_selected_range(0..0, inner)
            });
            view.insert_function_call("SUBSTR", window, view_cx);
        });

        let view = view.read(cx);
        assert_eq!(
            view.text(cx),
            "SUBSTR()SELECT 1;",
            "确认一条函数后正文里必须真的出现 `名字()`"
        );
        let selection = view.body().read(cx).state().read(cx).selected_range();
        assert_eq!(
            selection,
            7..7,
            "光标必须停在括号之间（`SUBSTR(` 是 7 个字符），否则用户还得自己挪"
        );
    });
}

#[gpui_kit::test]
fn read_only_document_refuses_the_insert(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(true), &SQL_PROFILE, "SELECT 1;", window, cx)
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            let state = view.body().read(view_cx).state().clone();
            state.update(view_cx, |state, inner| {
                state.set_selected_range(0..0, inner)
            });
            view.insert_function_call("SUBSTR", window, view_cx);
        });
        assert_eq!(
            view.read(cx).text(cx),
            "SELECT 1;",
            "只读文档不得被改一个字（插入入口在视图层就拦掉）"
        );
    });
}
