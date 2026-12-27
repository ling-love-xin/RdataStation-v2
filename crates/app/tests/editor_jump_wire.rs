// 责任: 刀 C「跳转定义」的窗口级接线断言——供给层装进内核之后，`definition_provider` 与
//       `show_document` 两槽**同时**在位（缺一条都等于跳不动），撤方言或撤落点时两槽一起摘净。
//
// 只钉"装/摘"这条缝：链接怎么算（目录 qualify、裸列归位、关键字不给）与 URI 编解码在
// `crates\app\src\sql_jump.rs` 的单测里钉；落点怎么交给导航树在网关（`jump_sink`）。
//
// 纪律：`#[gpui_kit::test]` 下不通配导入；实体访问一律包在 `cx.update(|window, cx| …)` 里。

use std::rc::Rc;

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry;
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use editor_services::sql::metadata::{Catalog, TableMeta};
use editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};
use gpui_kit::component::input::EditorState;
use gpui_kit::{Entity, TestAppContext};
use rds_app::sql_completion::CatalogSource;
use rds_app::sql_jump::JumpSink;
use rds_app::sql_supply::install_sql_supply;
use rds_sql::SqlDialect;

fn catalog() -> Catalog {
    let mut catalog = Catalog::new();
    catalog
        .objects
        .push(TableMeta::new(Some("public"), "orders"));
    catalog
}

fn panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-jump"),
        SpecView::new(Shape::Single, registry::SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

fn source() -> CatalogSource {
    Rc::new(|| Some(catalog()))
}

/// 一个什么都不做的落点（这里只验"装上了"，落点行为由网关与单测管）
fn sink() -> JumpSink {
    Rc::new(|_object| true)
}

/// 读内核三槽是否在位：`(definition_provider, show_document, semantic_tokens_provider)`
fn wiring(view: &Entity<EditorView>, cx: &mut gpui_kit::VisualTestContext) -> (bool, bool, bool) {
    cx.update(|_, cx| {
        let state: Entity<EditorState> = view.read(cx).editor_state(cx);
        state.update(cx, |state, _| {
            let lsp = state.lsp_mut();
            (
                lsp.definition_provider.is_some(),
                lsp.show_document.is_some(),
                lsp.semantic_tokens_provider.is_some(),
            )
        })
    })
}

#[gpui_kit::test]
fn a_dialect_with_catalog_and_sink_installs_both_slots(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(),
            &registry::SQL_PROFILE,
            "select * from orders",
            window,
            cx,
        )
    });

    cx.update(|_, cx| {
        install_sql_supply(
            &view,
            Some(&SqlDialect::Postgres),
            Some(source()),
            Some(sink()),
            cx,
        );
    });

    assert_eq!(
        wiring(&view, cx),
        (true, true, true),
        "有方言 + 目录 + 落点：跳转 / show_document / 语义高亮要一起在位"
    );
}

#[gpui_kit::test]
fn without_a_sink_neither_slot_is_installed(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(),
            &registry::SQL_PROFILE,
            "select * from orders",
            window,
            cx,
        )
    });

    // 目录有、落点没有（宿主没接导航定位口）→ 跳转两槽不许装：点了没反应的下划线比没有更糟。
    // 语义高亮不依赖落点（只上色、不跳），照装。
    cx.update(|_, cx| {
        install_sql_supply(&view, Some(&SqlDialect::Postgres), Some(source()), None, cx);
    });
    assert_eq!(wiring(&view, cx), (false, false, true));
}

#[gpui_kit::test]
fn switching_the_dialect_away_clears_both_slots(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(),
            &registry::SQL_PROFILE,
            "select * from orders",
            window,
            cx,
        )
    });

    cx.update(|_, cx| {
        install_sql_supply(
            &view,
            Some(&SqlDialect::Postgres),
            Some(source()),
            Some(sink()),
            cx,
        );
    });
    assert_eq!(wiring(&view, cx), (true, true, true), "先装上");

    // 切走 SQL（切语言 / 卸方言都走同一入口）
    cx.update(|_, cx| {
        install_sql_supply(&view, None, None, None, cx);
    });
    assert_eq!(
        wiring(&view, cx),
        (false, false, false),
        "摘供给层必须连 show_document 与语义高亮一起摘：留一条钩子会接走别处的 URI"
    );
}
