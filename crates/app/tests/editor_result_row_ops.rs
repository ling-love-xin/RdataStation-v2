// 责任: 结果格行操作的**宿主级**落地断言（M6a-3-6-5 重置格 / 撤销 / 重做，M6a-3-6-6 行增删复制）
//       ——`ResetCell` / `UndoAction` / `RedoAction` / `InsertRowBelow` / `DuplicateRow` /
//       `DeleteRow` / `CopyRowValuesFrom` 七条请求经 `dispatch_requests` 就地改存储、不交回执行层。
//!
//! 为什么这一层要单独测：三条都依赖「视图行 → 数据行」的翻译（`delegate.reference_of`），
//! 面板发的是视图行号，排序 / 筛选之后它不等于数据下标；纯存储单测看不到这一跳。
//!
//! 纪律：`#[gpui_kit::test]` 下不通配导入；实体访问一律包在 `cx.update(|window, cx| …)` 里。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::channel::ExecChannel;
use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::result::{CellValue, Column, Envelope, ExecMeta, Outcome, Placement, TableData};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};
use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use rds_app::editor_result::entry_of;
use rds_app::editor_result_edit::EditInputs;
use rds_app::editor_result_store::EditorResultStore;
use rds_app::editor_result_view::{EditorResultHost, sync_input};
use result_panel::changes::CellChange;
use result_panel::ports::ResultRequest;
use result_panel::rowset::RowOp;
use result_panel::store::ResultPlacement;

fn doc() -> DocumentId {
    DocumentId::new("doc-1")
}

fn panel() -> EditorPanel {
    EditorPanel::new(
        doc(),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

fn envelope() -> Envelope {
    let data = TableData::new(
        vec![Column::new("id", "int8"), Column::new("name", "text")],
        vec![
            vec![CellValue::Int(1), CellValue::Text("甲".into())],
            vec![CellValue::Int(2), CellValue::Null],
        ],
        false,
    )
    .expect("行宽一致");
    Envelope::new("doc-1", "run-1", Some(120), Outcome::Table(data)).with_meta(ExecMeta {
        sql: "select id, name from t".to_string(),
        connection: Some("本地 DuckDB".to_string()),
        channel: ExecChannel::Source,
        placement: Placement::Replace,
        affected_rows: None,
        has_more: false,
        audit: None,
        spill: None,
    })
}

/// 建宿主（与 `editor_exec_pump` 同一范式：窗口里一次建好 editor + host）。
///
/// 返回共享存储（用例直接断言存储真值）与宿主实体。
fn boot(
    cx: &mut TestAppContext,
) -> (
    Rc<RefCell<EditorResultStore>>,
    Entity<EditorResultHost>,
    &mut VisualTestContext,
) {
    cx.update(gpui_kit::init);
    // #39-a 起内层结果 Dock 读外观设置；测试 App 不读磁盘配置，摆一份默认全局 Settings。
    cx.update(|cx| {
        if !cx.has_global::<settings::model::Settings>() {
            cx.set_global(settings::model::Settings::default());
        }
    });
    let store = Rc::new(RefCell::new(EditorResultStore::new()));
    let store_in = Rc::clone(&store);
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx));
        EditorResultHost::new(editor, store_in, window, cx)
    });
    (store, host, cx)
}

/// 造一份「有主键 + 有活动槽」的结果，宿主投影一次（网格与存储对齐）。
fn push_result(
    store: &Rc<RefCell<EditorResultStore>>,
    host: &Entity<EditorResultHost>,
    cx: &mut VisualTestContext,
) {
    let mut entry = entry_of(envelope()).expect("表格回执能转成条目");
    entry.key_columns = Some(vec!["id".to_string()]);
    store
        .borrow_mut()
        .store_mut()
        .push(entry, ResultPlacement::Replace, None);
    // 宿主不再预建占位页：refresh 内部对账发现活动 SetId，经 pending → materialize 建页并投影。
    cx.update(|window, cx| host.update(cx, |host, cx| host.refresh(window, cx)));
}

/// 一格改动：变更集 + 格级历史栈各记一条（面板提交钩子的产物）。
fn dirty_one_cell(store: &Rc<RefCell<EditorResultStore>>) {
    let change = CellChange::pending(0, 1, "甲".to_string(), "乙".to_string());
    let mut guard = store.borrow_mut();
    let inner = guard.store_mut();
    inner.mutate_change_set(&doc(), 0, |changes| {
        changes.upsert(change.clone());
    });
    inner.mutate_history(&doc(), 0, |history| history.push(change));
}

fn dispatch(
    cx: &mut VisualTestContext,
    host: &Entity<EditorResultHost>,
    requests: Vec<ResultRequest>,
) {
    cx.update(|window, cx| {
        host.update(cx, |host, cx| {
            let leftover = host.dispatch_requests(requests, window, cx);
            assert_eq!(leftover.len(), 0, "这些请求是就地落地，不该交回执行层");
        });
    });
}

fn pending(store: &Rc<RefCell<EditorResultStore>>) -> usize {
    store
        .borrow()
        .store()
        .change_set(&doc(), 0)
        .map(|changes| changes.pending_count())
        .unwrap_or(0)
}

fn deleted(store: &Rc<RefCell<EditorResultStore>>) -> bool {
    store
        .borrow()
        .store()
        .local_rows(&doc(), 0)
        .is_some_and(|set| set.is_deleted(0))
}

fn projection(store: &Rc<RefCell<EditorResultStore>>) -> (usize, bool, bool) {
    let guard = store.borrow();
    let input = sync_input(&doc(), guard.store(), &EditInputs::new(ExecChannel::Source));
    (input.pending_changes, input.can_undo, input.can_redo)
}

// ---------- 用例 ----------

/// 重置格：脏格回落到数据原值（这条变更从集合里消失），存储与投影同步。
#[gpui_kit::test]
fn reset_cell_clears_the_dirty_cell(cx: &mut TestAppContext) {
    let (store, host, cx) = boot(cx);
    push_result(&store, &host, cx);
    dirty_one_cell(&store);
    assert_eq!(pending(&store), 1, "铺一条待提交变更");

    // 组件列 2 = 数据列 1（行号槽占 1）
    dispatch(cx, &host, vec![ResultRequest::ResetCell { row: 0, col: 2 }]);

    assert_eq!(pending(&store), 0, "重置后这条变更不存在了");
    assert_eq!(
        projection(&store),
        (0, true, false),
        "撤销栈不参与重置（旧实现同口径）"
    );
}

/// 行号槽（组件列 0）不是数据格：点它不改任何格子。
#[gpui_kit::test]
fn reset_cell_ignores_the_row_number_slot(cx: &mut TestAppContext) {
    let (store, host, cx) = boot(cx);
    push_result(&store, &host, cx);
    dirty_one_cell(&store);

    dispatch(cx, &host, vec![ResultRequest::ResetCell { row: 0, col: 0 }]);

    assert_eq!(pending(&store), 1, "行号槽不接重置，变更原样留着");
}

/// 组合撤销：格级栈优先、空了走行级栈；重做按相反顺序回放两栈。
#[gpui_kit::test]
fn undo_walks_the_cell_stack_then_the_row_stack(cx: &mut TestAppContext) {
    let (store, host, cx) = boot(cx);
    push_result(&store, &host, cx);
    dirty_one_cell(&store);
    {
        let mut guard = store.borrow_mut();
        let inner = guard.store_mut();
        inner.mutate_row_history(&doc(), 0, |history| history.push(RowOp::DeleteData(0)));
        inner.mutate_local_rows(&doc(), 0, |set| set.mark_deleted(0));
    }
    assert!(deleted(&store), "先标删一行");
    assert_eq!(projection(&store), (1, true, false), "两栈各有一步");

    // ① 格级撤销：待提交清零；行级那一步还在（仍可撤销）
    dispatch(cx, &host, vec![ResultRequest::UndoAction]);
    assert_eq!(pending(&store), 0, "格级撤销把这条变更从集合里退掉");
    assert_eq!(
        projection(&store),
        (0, true, true),
        "行级还能撤，格级可重做"
    );

    // ② 再撤销：格级栈空 → 走行级，取消删除标记
    dispatch(cx, &host, vec![ResultRequest::UndoAction]);
    assert!(!deleted(&store), "行级撤销要取消删除标记");
    assert_eq!(projection(&store), (0, false, true), "两栈都空了：只剩重做");

    // ③ 重做：格级栈仍有可重做的一步 → 先回格级（不是先回行级——旧实现同向回放，
    //    两个栈各自 LIFO，跨栈不交错）
    dispatch(cx, &host, vec![ResultRequest::RedoAction]);
    assert_eq!(pending(&store), 1, "格级重做把变更放回集合");
    assert!(!deleted(&store), "行级那一步还在重做栈里，此时不该回放");
    assert_eq!(projection(&store), (1, true, true));

    // ④ 再重做：格级栈空 → 走行级，重新标记删除
    dispatch(cx, &host, vec![ResultRequest::RedoAction]);
    assert!(deleted(&store), "行级重做要重新标记删除");
    assert_eq!(projection(&store), (1, true, false), "重做栈耗尽");
}

/// 空栈上的撤销 / 重做不改任何东西（也不报错）——按钮置灰时误触要静默。
#[gpui_kit::test]
fn undo_and_redo_on_empty_stacks_touch_nothing(cx: &mut TestAppContext) {
    let (store, host, cx) = boot(cx);
    push_result(&store, &host, cx);

    dispatch(cx, &host, vec![ResultRequest::UndoAction]);
    dispatch(cx, &host, vec![ResultRequest::RedoAction]);

    assert_eq!(
        projection(&store),
        (0, false, false),
        "没有历史栈，状态原样"
    );
}

// ---------- 3-6-6：行增删复制 ----------

fn local_count(store: &Rc<RefCell<EditorResultStore>>) -> usize {
    store
        .borrow()
        .store()
        .local_rows(&doc(), 0)
        .map(|set| set.local_rows().len())
        .unwrap_or(0)
}

fn local_cells(store: &Rc<RefCell<EditorResultStore>>, index: usize) -> Vec<String> {
    store
        .borrow()
        .store()
        .local_rows(&doc(), 0)
        .and_then(|set| set.local_rows().get(index))
        .map(|row| row.cells.clone())
        .unwrap_or_default()
}

fn row_undo_len(store: &Rc<RefCell<EditorResultStore>>) -> usize {
    store
        .borrow()
        .store()
        .row_history(&doc(), 0)
        .map(|history| history.undo_len())
        .unwrap_or(0)
}

fn edited_of(store: &Rc<RefCell<EditorResultStore>>, row: usize, column: usize) -> Option<String> {
    store
        .borrow()
        .store()
        .change_set(&doc(), 0)
        .and_then(|changes| {
            changes
                .pending()
                .into_iter()
                .find(|change| change.row == row && change.column == column)
                .map(|change| change.edited.clone())
        })
}

/// 新增行：本地叠加层多一条空行 + 行级栈记一步（锚点取选中数据行）。
#[gpui_kit::test]
fn insert_row_appends_a_local_row_and_a_row_op(cx: &mut TestAppContext) {
    let (store, host, cx) = boot(cx);
    push_result(&store, &host, cx);

    dispatch(cx, &host, vec![ResultRequest::InsertRowBelow(Some(0))]);

    assert_eq!(local_count(&store), 1, "末尾区段多一条本地行");
    assert_eq!(
        local_cells(&store, 0),
        vec![String::new(), String::new()],
        "空行按列数铺空串"
    );
    assert_eq!(row_undo_len(&store), 1, "行级栈记一步（可撤销）");
}

/// 复制行：底层行整行快照落成本地行（不是改写现有行）。
#[gpui_kit::test]
fn duplicate_row_copies_the_data_row_snapshot(cx: &mut TestAppContext) {
    let (store, host, cx) = boot(cx);
    push_result(&store, &host, cx);

    dispatch(cx, &host, vec![ResultRequest::DuplicateRow(0)]);

    assert_eq!(local_count(&store), 1);
    assert_eq!(
        local_cells(&store, 0),
        vec!["1".to_string(), "甲".to_string()]
    );
    assert_eq!(row_undo_len(&store), 1);
}

/// 删除行：底层行只打删除标记，撤销后恢复（不是物理移除）。
#[gpui_kit::test]
fn delete_row_marks_the_data_row_and_undo_restores_it(cx: &mut TestAppContext) {
    let (store, host, cx) = boot(cx);
    push_result(&store, &host, cx);

    dispatch(cx, &host, vec![ResultRequest::DeleteRow(0)]);
    assert!(deleted(&store), "底层行只打删除标记");
    assert_eq!(local_count(&store), 0, "不新增本地行");

    dispatch(cx, &host, vec![ResultRequest::UndoAction]);
    assert!(!deleted(&store), "撤销取消删除标记");
}

/// 邻行复制：逐格改写现有行的变更集（可撤销、可提交），不新增本地行。
#[gpui_kit::test]
fn copy_row_values_from_above_writes_the_dirty_cells(cx: &mut TestAppContext) {
    let (store, host, cx) = boot(cx);
    push_result(&store, &host, cx);

    // 视图行 1 复制上一行（视图行 0）的值：两列都不同 → 写两格
    dispatch(
        cx,
        &host,
        vec![ResultRequest::CopyRowValuesFrom {
            row: 1,
            above: true,
        }],
    );

    assert_eq!(local_count(&store), 0, "邻行复制不新增本地行");
    assert_eq!(pending(&store), 2, "两列都写进变更集");
    assert_eq!(
        edited_of(&store, 1, 0).as_deref(),
        Some("1"),
        "id 列取源行值"
    );
    assert_eq!(
        edited_of(&store, 1, 1).as_deref(),
        Some("甲"),
        "name 列取源行值"
    );
}

/// 没有活动结果集时四条行动作都静默（不建槽、不写历史）。
#[gpui_kit::test]
fn row_actions_without_a_result_set_touch_nothing(cx: &mut TestAppContext) {
    let (store, host, cx) = boot(cx);
    // 刻意不 push_result

    dispatch(cx, &host, vec![ResultRequest::InsertRowBelow(None)]);
    dispatch(cx, &host, vec![ResultRequest::DuplicateRow(0)]);
    dispatch(cx, &host, vec![ResultRequest::DeleteRow(0)]);
    dispatch(
        cx,
        &host,
        vec![ResultRequest::CopyRowValuesFrom {
            row: 1,
            above: true,
        }],
    );

    assert!(
        store.borrow().store().local_rows(&doc(), 0).is_none(),
        "不建本地叠加层"
    );
    assert_eq!(row_undo_len(&store), 0, "行级栈仍是空的");
}
