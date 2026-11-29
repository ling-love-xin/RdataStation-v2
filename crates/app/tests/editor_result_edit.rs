// 责任: SQL 结果区编辑域（M6a-3-6-2）的投影断言——
//       判据输入（通道 / 行定位）→ `editable`；面板存储的变更集槽 → `dirty` / `pending_changes` /
//       `can_undo` / `can_redo`。写库（点「提交」时的 UPDATE 下发）不在本切片，断言里也不碰。
//!
//! 为什么这些断言要落在 `sync_input` 上：编辑的表现层（双击进编辑、脏格、撤销钮）全由
//! `result_panel` 渲染，宿主唯一的产出就是 `ResultSyncInput`——投影错了，面板再对也白搭。

use editor_model::channel::ExecChannel;
use editor_model::ids::DocumentId;
use editor_model::result::{CellValue, Column, Envelope, ExecMeta, Outcome, Placement, TableData};
use rds_app::editor_result::entry_of;
use rds_app::editor_result_edit::EditInputs;
use rds_app::editor_result_view::sync_input;
use result_panel::changes::CellChange;
use result_panel::store::{ResultPlacement, ResultStore};

fn doc() -> DocumentId {
    DocumentId::new("doc-1")
}

fn table_data() -> TableData {
    TableData::new(
        vec![Column::new("id", "int8"), Column::new("name", "text")],
        vec![
            vec![CellValue::Int(1), CellValue::Text("甲".into())],
            vec![CellValue::Int(2), CellValue::Null],
        ],
        false,
    )
    .expect("行宽一致")
}

fn meta(channel: ExecChannel, sql: &str) -> ExecMeta {
    ExecMeta {
        sql: sql.to_string(),
        connection: Some("本地 DuckDB".to_string()),
        channel,
        placement: Placement::Replace,
        affected_rows: None,
        has_more: false,
    }
}

fn envelope(channel: ExecChannel) -> Envelope {
    Envelope::new(
        "doc-1",
        "run-1",
        Some(120),
        Outcome::Table(table_data()),
    )
    .with_meta(meta(channel, "select id, name from t"))
}

/// 一份落进槽位的表格结果；`key` 就是条目自带的 `key_columns`（主键探测的产物）
fn store_with_key(key: Option<Vec<String>>, channel: ExecChannel) -> ResultStore {
    let mut store = ResultStore::new();
    let mut entry = entry_of(&envelope(channel)).expect("表格回执能转成条目");
    entry.key_columns = key;
    store.push(entry, ResultPlacement::Replace, None);
    store
}

#[test]
fn a_result_with_a_row_key_on_the_source_channel_is_editable() {
    let store = store_with_key(Some(vec!["id".to_string()]), ExecChannel::Source);
    let input = sync_input(&doc(), &store, &EditInputs::new(ExecChannel::Source));

    assert!(input.editable, "有主键 + 源库档：编辑入口要亮");
    assert_eq!(input.pending_changes, 0, "没改过就没有待提交");
    assert!(input.dirty.is_empty());
    assert!(!input.can_undo);
}

#[test]
fn a_result_without_a_row_key_stays_read_only() {
    let store = store_with_key(None, ExecChannel::Source);
    let input = sync_input(&doc(), &store, &EditInputs::new(ExecChannel::Source));

    assert!(!input.editable, "没有主键 = NoRowKey：整表只读，不假装能写回");
}

#[test]
fn a_read_only_channel_or_locked_project_keeps_it_read_only() {
    // 加速档跑出来的结果：数据是源库的，但写回被拒（只读挂载）
    let accelerated = store_with_key(Some(vec!["id".to_string()]), ExecChannel::Accelerated);
    let input = sync_input(&doc(), &accelerated, &EditInputs::new(ExecChannel::Accelerated));
    assert!(!input.editable, "加速档不能写源库");

    // 同一条目、同通道，项目锁上后也不可编辑
    let locked = sync_input(
        &doc(),
        &accelerated,
        &EditInputs::new(ExecChannel::Source).project_read_only(true),
    );
    assert!(!locked.editable, "项目只读时编辑入口置灰");

    // 查看态（文档只读）
    let viewing = sync_input(
        &doc(),
        &accelerated,
        &EditInputs::new(ExecChannel::Source).editor_read_only(true),
    );
    assert!(!viewing.editable, "查看态不能改结果");
}

#[test]
fn a_pending_change_is_reported_as_dirty_and_counts() {
    let mut store = store_with_key(Some(vec!["id".to_string()]), ExecChannel::Source);
    let change = CellChange::pending(0, 1, "甲".to_string(), "乙".to_string());
    store.mutate_change_set(&doc(), 0, |changes| {
        changes.upsert(change.clone());
    });
    store.mutate_history(&doc(), 0, |history| history.push(change));

    let input = sync_input(&doc(), &store, &EditInputs::new(ExecChannel::Source));

    assert_eq!(input.dirty, vec![(0, 1)], "脏格按 (数据行, 数据列) 报");
    assert_eq!(input.pending_changes, 1, "状态栏「修改」钮靠这个数");
    assert!(input.can_undo, "改过一格，撤销栈里就该有一格");
    assert!(!input.can_redo, "新编辑入栈会清空重做栈");
}

/// 主键列没被 `SELECT` 出来时仍然只读：没有可绑的键值，写 UPDATE 会定位不到行。
///
/// 这条是判据口径的区分性证明：旧写法只问「条目有没有 `key_columns`」（这条会误判可编辑），
/// 现写法走 `ResultEntry::row_key()`（键列里结果集真选中的那些，一列都没有就 `None`）。
#[test]
fn a_row_key_outside_the_result_columns_keeps_it_read_only() {
    let data = TableData::new(
        vec![Column::new("name", "text")],
        vec![vec![CellValue::Text("甲".into())]],
        false,
    )
    .expect("行宽一致");
    let envelope = Envelope::new("doc-1", "run-1", Some(120), Outcome::Table(data))
        .with_meta(meta(ExecChannel::Source, "select name from t"));
    let mut entry = entry_of(&envelope).expect("表格回执能转成条目");
    // 表里确实有主键 `id`（探测是成功的），只是结果没选它
    entry.key_columns = Some(vec!["id".to_string()]);
    let mut store = ResultStore::new();
    store.push(entry, ResultPlacement::Replace, None);

    let input = sync_input(&doc(), &store, &EditInputs::new(ExecChannel::Source));
    assert!(
        !input.editable,
        "主键列没被 SELECT 出来：没有可绑的键值，判据必须给 NoRowKey 而不是放行"
    );
}

/// 复合键：判据层只看「有没有可用于定位的键列」，不要求每个键列都在结果里。
///
/// 口径同旧宿主（`crates/editor/src/view/host/results/grid.rs:213-223` 传的正是
/// `entry.row_key()`）：`row_key()` 只保留**结果里真实存在的**键列，所以 `(id, tenant)`
/// 缺 `tenant` 时退化成 `[id]`，判据层仍算「有键」；真正拒绝生成 UPDATE 的是写库编码层
/// （`RowKey::indices` 任一列找不到 = `None`）。回绝位置不能在这里复制一份。
#[test]
fn a_partial_composite_key_is_still_a_row_key_at_the_gate() {
    let both = store_with_key(
        Some(vec!["id".to_string(), "name".to_string()]),
        ExecChannel::Source,
    );
    let input = sync_input(&doc(), &both, &EditInputs::new(ExecChannel::Source));
    assert!(input.editable, "(id, name) 两列都在结果里：复合键成立");

    let partial = store_with_key(
        Some(vec!["id".to_string(), "tenant".to_string()]),
        ExecChannel::Source,
    );
    let input = sync_input(&doc(), &partial, &EditInputs::new(ExecChannel::Source));
    assert!(
        input.editable,
        "缺 tenant 时 row_key() 退化成 [id]，判据层仍算有键（回绝在写库编码层）"
    );
}
