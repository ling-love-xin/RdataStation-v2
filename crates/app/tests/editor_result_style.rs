// 责任: M7 F-1「结果集即时换样式」的行为断言——设置页改了结果集偏好之后，
//       已经上屏的结果面板立刻读到新值，不必重开文档。
//!
//! 纪律：`#[gpui_kit::test]` 下不通配导入（会把 `test` 宏带进来与属性宏自相冲突）；
//! 实体访问一律包在 `cx.update(|window, cx| …)` 里。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::SQL_PROFILE;
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};
use gpui_kit::AppContext as _;
use gpui_kit::TestAppContext;
use rds_app::editor_result_store::EditorResultStore;
use rds_app::editor_result_view::EditorResultHost;
use workbench_shell::result_style::ColumnHeaderExtra;

fn doc() -> DocumentId {
    DocumentId::new("doc-1")
}

fn panel() -> EditorPanel {
    EditorPanel::new(
        doc(),
        SpecView::new(Shape::Single, editor_model::lang::registry::SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

/// 设置页改了 `column_header_extra` → 同一份已上屏的面板读到新值（F-1）。
#[gpui_kit::test]
fn a_settings_change_reaches_an_open_result_panel(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // 构造前先把全局设置摆成“列头不画第二行”：面板应照它上屏。
    cx.update(|cx| {
        let mut settings = settings::model::Settings::default();
        settings.result_panel.column_header_extra = ColumnHeaderExtra::Nothing;
        cx.set_global(settings);
    });
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    let before = cx.update(|_window, cx| {
        host.read(cx).panel().read(cx).column_header_extra()
    });
    assert_eq!(before, ColumnHeaderExtra::Nothing, "构造时按全局设置上屏");

    // 用户改设置（已落盘），**不重开文档**——只调重应用口。
    cx.update(|_window, cx| {
        let mut settings = cx.global::<settings::model::Settings>().clone();
        settings.result_panel.column_header_extra = ColumnHeaderExtra::Description;
        cx.set_global(settings);
    });
    cx.update(|_window, cx| host.update(cx, |host, cx| host.reapply_result_style(cx)));

    let after = cx.update(|_window, cx| {
        host.read(cx).panel().read(cx).column_header_extra()
    });
    assert_eq!(
        after,
        ColumnHeaderExtra::Description,
        "同一份已上屏面板必须拿到新值（M7 F-1）"
    );
}
