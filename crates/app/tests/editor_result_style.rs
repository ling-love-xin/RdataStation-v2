// 责任: M7 F-1「结果集即时换样式」的行为断言——设置页改了结果集偏好之后，
//       已经上屏的结果面板立刻读到新值，不必重开文档。
//!
//! 纪律：`#[gpui_kit::test]` 下不通配导入（会把 `test` 宏带进来与属性宏自相冲突）；
//! 实体访问一律包在 `cx.update(|window, cx| …)` 里。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::channel::ExecChannel;
use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::SQL_PROFILE;
use editor_model::result::{CellValue, Column, Envelope, ExecMeta, Outcome, Placement, TableData};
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

/// 落一份最小表格结果，供宿主 materialize 出活动结果页（宿主不再预建占位页）。
fn seed_table(store: &Rc<RefCell<EditorResultStore>>) {
    let data = TableData::new(
        vec![Column::new("id", "int8"), Column::new("name", "text")],
        vec![vec![CellValue::Int(1), CellValue::Text("甲".into())]],
        false,
    )
    .expect("行宽一致");
    let envelope = Envelope::new("doc-1", "run-1", Some(120), Outcome::Table(data)).with_meta(
        ExecMeta {
            sql: "select id, name from t".to_string(),
            connection: Some("本地 DuckDB".to_string()),
            channel: ExecChannel::Source,
            placement: Placement::Replace,
            affected_rows: None,
            has_more: false,
            audit: None,
            spill: None,
        },
    );
    store.borrow_mut().record(envelope);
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
    seed_table(&store);
    let store_in = store.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });

    let before = cx.update(|window, cx| {
        host.update(cx, |host, cx| host.refresh(window, cx));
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
