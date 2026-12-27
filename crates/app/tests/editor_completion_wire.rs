// 责任: 刀 A「SQL 补全弹层接线」的窗口级断言——目录源经 `install_sql_supply` 装进内核之后，
//       请求补全（`ShowCompletions`，即 `edit.complete` 的落点）能真的把菜单打开、候选是目录里的表，
//       类别按候选种类给出；没有方言或没有目录源时如实不装，菜单不开。
//
// 只钉"装载 → 内核请求 → 菜单 open"这条缝：候选怎么挑（前缀/包含/类别/去重/截断）在
// `editor-services` 的 `sql::completion` 单测里钉，这里断言的是宿主装进去之后用户真的看得到。
//
// 纪律：`#[gpui_kit::test]` 下不通配导入；实体访问一律包在 `cx.update(|window, cx| …)` 里。

use std::rc::Rc;

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::SQL_PROFILE;
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use editor_services::sql::metadata::{Catalog, ColumnMeta, TableMeta};
use editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};
use gpui_kit::component::input::{EditorState, Position};
use gpui_kit::{Entity, TestAppContext};
use rds_app::sql_completion::CatalogSource;
use rds_app::sql_supply::install_sql_supply;
use rds_sql::SqlDialect;

/// 一份最小的目录：两张表、三列
fn catalog() -> Catalog {
    let mut catalog = Catalog::new();
    catalog
        .objects
        .push(TableMeta::new(Some("public"), "orders"));
    catalog
        .objects
        .push(TableMeta::new(Some("public"), "users"));
    catalog.columns.insert(
        "public.orders".to_string(),
        vec![
            ColumnMeta::new("id", "int4").primary_key(true),
            ColumnMeta::new("total", "numeric"),
        ],
    );
    catalog.columns.insert(
        "public.users".to_string(),
        vec![ColumnMeta::new("email", "text")],
    );
    catalog
}

fn panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-completion"),
        SpecView::new(Shape::Single, editor_model::lang::registry::SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

/// 读内核的补全菜单快照（`open` / `query` / 候选）
fn menu(
    cx: &mut gpui_kit::VisualTestContext,
    view: &Entity<EditorView>,
) -> (
    bool,
    String,
    Vec<(String, Option<lsp_types::CompletionItemKind>)>,
) {
    cx.update(|_, cx| {
        let state: Entity<EditorState> = view.read(cx).editor_state(cx);
        let state = state.read(cx);
        let menu = state.completion_menu_state();
        (
            menu.open,
            menu.query.clone(),
            menu.items
                .iter()
                .map(|item| (item.label.clone(), item.kind))
                .collect(),
        )
    })
}

/// 请求一次补全（与 `edit.complete` → `input::ShowCompletions` 同一条内核入口）
///
/// 先把光标摆到 `offset`（`EditorView::new` 把光标放在文首），否则补全请求看的是
/// "整句开头该补什么"，跟用例要验的位置对不上。
fn ask(view: &Entity<EditorView>, offset: u32, cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        let state = view.read(cx).editor_state(cx);
        state.update(cx, |state, cx| {
            state.set_cursor_position(
                Position {
                    line: 0,
                    character: offset,
                },
                window,
                cx,
            );
            state.show_completions(window, cx);
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_catalog_source_opens_the_completion_menu_with_tables(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select * from ", window, cx)
    });

    let source: CatalogSource = Rc::new(|| Some(catalog()));
    cx.update(|_, cx| {
        install_sql_supply(&view, Some(&SqlDialect::Postgres), Some(source), None, cx);
    });
    ask(&view, 14, cx);

    let (open, _, items) = menu(cx, &view);
    assert!(open, "目录源装上了就必须弹层");
    let labels: Vec<&str> = items.iter().map(|(label, _)| label.as_str()).collect();
    assert!(
        labels.contains(&"public.orders"),
        "表位候选要带上目录里的表：{labels:?}"
    );
    assert!(
        labels.contains(&"public.users"),
        "第二张表也要在：{labels:?}"
    );
    let kind = items
        .iter()
        .find(|(label, _)| label == "public.orders")
        .and_then(|(_, kind)| *kind);
    assert_eq!(
        kind,
        Some(lsp_types::CompletionItemKind::STRUCT),
        "表候选的类别要让菜单画成表"
    );
}

#[gpui_kit::test]
fn a_qualified_dot_completes_that_tables_columns(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(),
            &SQL_PROFILE,
            "select * from public.orders.",
            window,
            cx,
        )
    });

    let source: CatalogSource = Rc::new(|| Some(catalog()));
    cx.update(|_, cx| {
        install_sql_supply(&view, Some(&SqlDialect::Postgres), Some(source), None, cx);
    });
    ask(&view, 28, cx);

    let (open, query, items) = menu(cx, &view);
    assert!(open, "限定名之后也要弹");
    assert_eq!(query, "", "`.` 之后还没敲字，prefill 为空");
    let labels: Vec<&str> = items.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(labels, vec!["id", "total"], "只该给那张表的列：{labels:?}");
    assert_eq!(
        items[0].1,
        Some(lsp_types::CompletionItemKind::FIELD),
        "列候选画成字段"
    );
}

#[gpui_kit::test]
fn without_a_catalog_source_the_menu_stays_closed(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select * from ", window, cx)
    });

    // 有方言、没目录源（无绑定连接）→ 只装悬停与动作，补全如实不装
    cx.update(|_, cx| {
        install_sql_supply(&view, Some(&SqlDialect::Postgres), None, None, cx);
    });
    ask(&view, 14, cx);

    let (open, _, items) = menu(cx, &view);
    assert!(!open, "没有目录源就不许弹一屏空菜单");
    assert!(items.is_empty(), "{items:?}");
}

#[gpui_kit::test]
fn a_non_sql_document_gets_no_provider(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select * from ", window, cx)
    });

    let source: CatalogSource = Rc::new(|| Some(catalog()));
    cx.update(|_, cx| {
        install_sql_supply(&view, Some(&SqlDialect::Postgres), Some(source), None, cx);
    });
    // 切走 SQL（方言缺席）= 摘掉供给层
    cx.update(|_, cx| {
        install_sql_supply(&view, None, None, None, cx);
    });
    ask(&view, 14, cx);

    let (open, _, items) = menu(cx, &view);
    assert!(!open, "摘掉供给层之后不许还留旧候选");
    assert!(items.is_empty(), "{items:?}");
}
