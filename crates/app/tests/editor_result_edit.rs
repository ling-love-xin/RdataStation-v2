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
use rds_app::editor_result_edit::{EditGate, EditInputs};
use rds_app::editor_result_exec::build_commit;
use rds_app::editor_result_store::{CommitInFlight, EditorResultStore};
use rds_app::editor_result_view::sync_input;
use result_panel::changes::{CastStyle, CellChange};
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
        audit: None,
        spill: None,
    }
}

fn envelope(channel: ExecChannel) -> Envelope {
    Envelope::new("doc-1", "run-1", Some(120), Outcome::Table(table_data()))
        .with_meta(meta(channel, "select id, name from t"))
}

/// 一份落进槽位的表格结果；`key` 就是条目自带的 `key_columns`（主键探测的产物）
fn store_with_key(key: Option<Vec<String>>, channel: ExecChannel) -> ResultStore {
    let mut store = ResultStore::new();
    let mut entry = entry_of(envelope(channel)).expect("表格回执能转成条目");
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

    assert!(
        !input.editable,
        "没有主键 = NoRowKey：整表只读，不假装能写回"
    );
}

#[test]
fn a_read_only_channel_or_locked_project_keeps_it_read_only() {
    // 加速档跑出来的结果：数据是源库的，但写回被拒（只读挂载）
    let accelerated = store_with_key(Some(vec!["id".to_string()]), ExecChannel::Accelerated);
    let input = sync_input(
        &doc(),
        &accelerated,
        &EditInputs::new(ExecChannel::Accelerated),
    );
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
    let mut entry = entry_of(envelope).expect("表格回执能转成条目");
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

/// 连接只读闸（3-6-4 补齐）：旧 `ReadOnly{editor, connection}` 的第二维，与项目锁分开。
#[test]
fn a_read_only_connection_keeps_it_read_only() {
    let store = store_with_key(Some(vec!["id".to_string()]), ExecChannel::Source);
    let input = sync_input(
        &doc(),
        &store,
        &EditInputs::new(ExecChannel::Source).connection_read_only(true),
    );
    assert!(
        !input.editable,
        "连接只读时不能写回数据库（项目锁未上也不行）"
    );
    assert_eq!(
        EditGate::ConnectionReadOnly.reason(),
        "连接为只读，不能写回数据库",
        "状态栏文案要对得上，不能只是内部枚举值"
    );
}

/// 写回草稿：一批 `UPDATE` + 逐条行映射 + 槽位；表名从结果 SQL 抽。
#[test]
fn a_commit_draft_carries_the_update_and_the_row_map() {
    let mut store = store_with_key(Some(vec!["id".to_string()]), ExecChannel::Source);
    store.mutate_change_set(&doc(), 0, |changes| {
        changes.upsert(CellChange::pending(0, 1, "甲", "乙"));
    });

    let entry = store.active(&doc()).expect("有一条结果");
    let draft = build_commit(
        &doc(),
        0,
        entry,
        store.change_set(&doc(), 0),
        store.local_rows(&doc(), 0),
        CastStyle::None,
        result_panel::changes::QuoteStyle::Double,
    )
    .expect("能生成");
    assert!(
        draft.sql.contains("UPDATE t SET name = '乙'"),
        "生成的 UPDATE 要带来源表名与只改的列：{}",
        draft.sql
    );
    assert!(
        draft.sql.contains("WHERE id = 1"),
        "键列进 WHERE：{}",
        draft.sql
    );
    assert_eq!(
        draft.in_flight.per_line,
        vec![(0, vec![1])],
        "逐条行映射要能回投"
    );
    assert_eq!(draft.in_flight.set_index, 0);
    assert_eq!(draft.in_flight.skipped, 0);
    assert_eq!(draft.in_flight.document, doc());
}

#[test]
fn a_commit_without_pending_changes_is_refused() {
    let store = store_with_key(Some(vec!["id".to_string()]), ExecChannel::Source);
    let entry = store.active(&doc()).expect("有一条结果");
    // 没有变更集槽时也报「没有待提交的变更」——入口提示同一句话
    let err = build_commit(
        &doc(),
        0,
        entry,
        store.change_set(&doc(), 0),
        store.local_rows(&doc(), 0),
        CastStyle::None,
        result_panel::changes::QuoteStyle::Double,
    )
    .unwrap_err();
    assert!(
        err.contains("没有变更集") || err.contains("没有待提交的变更"),
        "{err}"
    );
}

#[test]
fn a_commit_without_a_row_key_is_refused_at_the_source() {
    let mut store = store_with_key(None, ExecChannel::Source);
    store.mutate_change_set(&doc(), 0, |changes| {
        changes.upsert(CellChange::pending(0, 1, "甲", "乙"));
    });
    let entry = store.active(&doc()).expect("有一条结果");
    let err = build_commit(
        &doc(),
        0,
        entry,
        store.change_set(&doc(), 0),
        store.local_rows(&doc(), 0),
        CastStyle::None,
        result_panel::changes::QuoteStyle::Double,
    )
    .unwrap_err();
    assert!(err.contains("主键"), "没有主键就不能生成 UPDATE：{err}");
}

/// 提交回执回投：成功 → 这批逐格 committed；失败 → 这批逐格 conflict；无在途登记 → 不动。
#[test]
fn a_commit_receipt_marks_the_batch_committed_or_conflicted() {
    fn store_with_pending() -> EditorResultStore {
        let mut store = EditorResultStore::new();
        let mut entry = entry_of(envelope(ExecChannel::Source)).expect("表格回执能转成条目");
        entry.key_columns = Some(vec!["id".to_string()]);
        store
            .store_mut()
            .push(entry, ResultPlacement::Replace, None);
        store.store_mut().mutate_change_set(&doc(), 0, |changes| {
            changes.upsert(CellChange::pending(0, 1, "甲", "乙"));
        });
        store
    }

    let in_flight = CommitInFlight {
        document: doc(),
        set_index: 0,
        per_line: vec![(0, vec![1])],
        inserts: Vec::new(),
        deletes: Vec::new(),
        skipped: 0,
    };

    // 成功
    let mut ok = store_with_pending();
    ok.begin_commit(in_flight.clone());
    let receipt = Envelope::new(
        "doc-1",
        "commit-1",
        Some(12),
        Outcome::Message("1 行受影响".into()),
    )
    .with_meta(ExecMeta {
        placement: Placement::NoSet,
        ..meta(ExecChannel::Source, "update t set name = '乙' where id = 1")
    });
    let recorded = ok.record(receipt).0;
    assert!(
        matches!(
            recorded,
            rds_app::editor_result_store::Recorded::Commit {
                ok: true,
                marked: true
            }
        ),
        "{recorded:?}"
    );
    assert!(ok.commit_in_flight().is_none(), "回执回来后在途登记要清掉");
    assert_eq!(
        ok.store().change_set(&doc(), 0).map(|c| c.pending_count()),
        Some(0),
        "成功回执后不再有待提交"
    );
    assert_eq!(
        ok.store().active(&doc()).map(|e| e.row_count()),
        Some(2),
        "提交不落槽：原结果集原样留着"
    );

    // 失败
    let mut bad = store_with_pending();
    bad.begin_commit(in_flight);
    let receipt = Envelope::new(
        "doc-1",
        "commit-2",
        Some(9),
        Outcome::Error("duplicate key".into()),
    )
    .with_meta(ExecMeta {
        placement: Placement::NoSet,
        ..meta(ExecChannel::Source, "update t set name = '乙' where id = 1")
    });
    let recorded = bad.record(receipt).0;
    assert!(
        matches!(
            recorded,
            rds_app::editor_result_store::Recorded::Commit {
                ok: false,
                marked: true
            }
        ),
        "{recorded:?}"
    );
    assert_eq!(
        bad.store()
            .change_set(&doc(), 0)
            .map(|changes| changes.conflicts()),
        Some(vec![(0, 1)]),
        "失败回执把这批标成冲突（保留证据，不悄悄丢掉）"
    );
}

/// 【K9 收尾】删除行提交成功后：这行仍然不显示（标记留着），但不再算「待提交」。
///
/// 现实动机：删除标记清了，被删的行会在重查前重新出现；留着，状态栏就永远显脏、
/// 下次提交还会把同一行再 DELETE 一遍。所以标记搬去「已提交」那一档。
#[test]
fn a_committed_delete_stays_hidden_but_stops_being_pending() {
    let mut store = EditorResultStore::new();
    let mut entry = entry_of(envelope(ExecChannel::Source)).expect("表格回执能转成条目");
    entry.key_columns = Some(vec!["id".to_string()]);
    store
        .store_mut()
        .push(entry, ResultPlacement::Replace, None);
    store
        .store_mut()
        .mutate_local_rows(&doc(), 0, |set| set.mark_deleted(1));
    assert_eq!(
        store
            .store()
            .local_rows(&doc(), 0)
            .map(|set| set.deleted_count()),
        Some(1),
        "提交前是待提交"
    );

    store.begin_commit(CommitInFlight {
        document: doc(),
        set_index: 0,
        per_line: Vec::new(),
        inserts: Vec::new(),
        deletes: vec![1],
        skipped: 0,
    });
    let receipt = Envelope::new(
        "doc-1",
        "commit-del",
        Some(8),
        Outcome::Message("1 行受影响".into()),
    )
    .with_meta(ExecMeta {
        placement: Placement::NoSet,
        ..meta(ExecChannel::Source, "delete from t where id = 2")
    });
    let recorded = store.record(receipt).0;
    assert!(
        matches!(
            recorded,
            rds_app::editor_result_store::Recorded::Commit {
                ok: true,
                marked: true
            }
        ),
        "{recorded:?}"
    );

    let set = store.store().local_rows(&doc(), 0).expect("叠加层还在");
    assert!(
        set.is_deleted(1),
        "被删的行仍然不显示（重查前不能让它回来）"
    );
    assert_eq!(set.deleted_count(), 0, "待提交清零：状态栏不再显脏");
    assert_eq!(set.committed_deleted_count(), 1);
    assert!(
        !set.deleted_rows().contains(&1),
        "下次提交不会再对同一行发 DELETE"
    );
}

/// 没有在途登记的回执不碰变更集：来路不明的 `NoSet` 回执不该改别人的格子。
#[test]
fn a_commit_receipt_without_a_registration_touches_nothing() {
    let receipt = Envelope::new(
        "doc-1",
        "commit-3",
        Some(9),
        Outcome::Message("1 行受影响".into()),
    )
    .with_meta(ExecMeta {
        placement: Placement::NoSet,
        ..meta(ExecChannel::Source, "update t set name = '乙' where id = 1")
    });
    let mut store = EditorResultStore::new();
    let recorded = store.record(receipt).0;
    assert!(
        matches!(
            recorded,
            rds_app::editor_result_store::Recorded::Commit {
                ok: false,
                marked: false
            }
        ),
        "{recorded:?}"
    );
    assert!(
        store.store().active(&doc()).is_none(),
        "没有在途登记：也不落槽"
    );
}

/// M7-2：草稿要带上行叠加层的两类——新增行出 `INSERT`、标删行出 `DELETE`，
/// 且顺序是"先加后删"（外键约束下先插后删更安全），映射分三条渠道各记各的。
#[test]
fn a_commit_draft_carries_inserts_and_deletes_from_the_row_overlay() {
    let mut store = store_with_key(Some(vec!["id".to_string()]), ExecChannel::Source);
    // 新增一行（id = 3、name = 丙）
    store.mutate_local_rows(&doc(), 0, |set| {
        let id = set.next_id();
        set.push_local(result_panel::rowset::LocalRow::new(
            id,
            vec!["3".to_string(), "丙".to_string()],
        ));
    });
    // 删掉数据行 1（id = 2）
    store.mutate_local_rows(&doc(), 0, |set| set.mark_deleted(1));

    let entry = store.active(&doc()).expect("有一条结果");
    let draft = build_commit(
        &doc(),
        0,
        entry,
        store.change_set(&doc(), 0),
        store.local_rows(&doc(), 0),
        CastStyle::None,
        result_panel::changes::QuoteStyle::Double,
    )
    .expect("行叠加层本身就能生成草稿");
    assert!(
        draft
            .sql
            .contains("INSERT INTO t (id, name) VALUES (3, '丙');"),
        "{}",
        draft.sql
    );
    assert!(
        draft.sql.contains("DELETE FROM t WHERE id = 2;"),
        "{}",
        draft.sql
    );
    assert!(
        draft.sql.find("INSERT").unwrap() < draft.sql.find("DELETE").unwrap(),
        "先加后删：{}",
        draft.sql
    );
    assert_eq!(draft.in_flight.inserts.len(), 1, "INSERT 按本地行 id 记");
    assert_eq!(draft.in_flight.deletes, vec![1], "DELETE 按数据行号记");
    assert!(draft.in_flight.per_line.is_empty(), "没有改格就没有 UPDATE");
    assert_eq!(draft.in_flight.skipped, 0);
}

/// M7-2：新增行写成功后从叠加层摘掉——留在叠加层会在下一次提交时再插一遍。
#[test]
fn a_commit_receipt_drops_the_committed_local_rows() {
    let mut store = EditorResultStore::new();
    let mut entry = entry_of(envelope(ExecChannel::Source)).expect("表格回执能转成条目");
    entry.key_columns = Some(vec!["id".to_string()]);
    store
        .store_mut()
        .push(entry, ResultPlacement::Replace, None);
    let mut local_id = 0u64;
    store.store_mut().mutate_local_rows(&doc(), 0, |set| {
        local_id = set.next_id();
        set.push_local(result_panel::rowset::LocalRow::new(
            local_id,
            vec!["3".to_string(), "丙".to_string()],
        ));
    });
    assert_eq!(
        store
            .store()
            .local_rows(&doc(), 0)
            .map(|set| set.local_count()),
        Some(1),
        "先有一行待插入"
    );

    store.begin_commit(CommitInFlight {
        document: doc(),
        set_index: 0,
        per_line: Vec::new(),
        inserts: vec![local_id],
        deletes: Vec::new(),
        skipped: 0,
    });
    let receipt = Envelope::new(
        "doc-1",
        "commit-4",
        Some(9),
        Outcome::Message("1 行受影响".into()),
    )
    .with_meta(ExecMeta {
        placement: Placement::NoSet,
        ..meta(
            ExecChannel::Source,
            "insert into t (id, name) values (3, '丙')",
        )
    });
    let recorded = store.record(receipt).0;
    assert!(matches!(
        recorded,
        rds_app::editor_result_store::Recorded::Commit { ok: true, .. }
    ));
    assert_eq!(
        store
            .store()
            .local_rows(&doc(), 0)
            .map(|set| set.local_count()),
        Some(0),
        "写进库的本地行不该留在叠加层（否则下次提交重复插入）"
    );
}

/// 【K9b】写回后的重读失败：结果槽**不被失败条目覆盖**，已提交的格转「可能已过期」。
///
/// 现实动机：重读走 `RefreshAfterCommit` → `Replace`，而 `ResultStore::push` 的 `Replace`
/// 分支对失败条目没有 `Append` 那样的保护——直接覆盖会把用户刚写成功的成果连同变更集
/// 一起清掉，用户看到一张错误卡，却不知道库里的值其实已经改了。
#[test]
fn a_failed_refresh_keeps_the_result_and_marks_the_committed_cells_stale() {
    let mut store = EditorResultStore::new();
    let mut entry = entry_of(envelope(ExecChannel::Source)).expect("表格回执能转成条目");
    entry.key_columns = Some(vec!["id".to_string()]);
    store
        .store_mut()
        .push(entry, ResultPlacement::Replace, None);
    // 一格改过、并已写回成功（Committed）
    store.store_mut().mutate_change_set(&doc(), 0, |changes| {
        changes.upsert(CellChange::pending(0, 1, "甲", "乙"));
    });
    store.begin_commit(CommitInFlight {
        document: doc(),
        set_index: 0,
        per_line: vec![(0, vec![1])],
        inserts: Vec::new(),
        deletes: Vec::new(),
        skipped: 0,
    });
    let receipt = Envelope::new(
        "doc-1",
        "commit-5",
        Some(11),
        Outcome::Message("1 行受影响".into()),
    )
    .with_meta(ExecMeta {
        placement: Placement::NoSet,
        ..meta(ExecChannel::Source, "update t set name = '乙' where id = 1")
    });
    assert!(
        matches!(
            store.record(receipt).0,
            rds_app::editor_result_store::Recorded::Commit {
                ok: true,
                marked: true
            }
        ),
        "先造出「已提交、等重读确认」的存量"
    );
    assert_eq!(
        store
            .store()
            .change_set(&doc(), 0)
            .map(|changes| changes.committed_count()),
        Some(1)
    );

    // 重读失败：`RefreshAfterCommit` 被翻译成 `Replace`，失败就是 `Outcome::Error`
    let failed = Envelope::new(
        "doc-1",
        "refresh-1",
        Some(6),
        Outcome::Error("连接已断开".into()),
    )
    .with_meta(meta(ExecChannel::Source, "select id, name from t"));
    let recorded = store.record(failed).0;
    assert!(
        matches!(
            recorded,
            rds_app::editor_result_store::Recorded::RefreshStale { stale: 1 }
        ),
        "{recorded:?}"
    );
    assert_eq!(
        store.store().active(&doc()).map(|item| item.row_count()),
        Some(2),
        "失败的重读不该清掉刚写成功的结果"
    );
    assert!(
        !store
            .store()
            .active(&doc())
            .is_some_and(|item| item.failed()),
        "槽位里不能变成一张错误卡"
    );
    let set = store.store().change_set(&doc(), 0).expect("变更集还在");
    assert_eq!(set.committed_count(), 0, "已提交的格转走了");
    assert_eq!(set.stales(), vec![(0, 1)], "转成「可能已过期」");
    assert_eq!(
        set.overlay().len(),
        1,
        "overlay 仍显示写回的值：写是成功的，撤掉等于把成果换成没核实的旧读数"
    );
    // 投影到面板：第三种底色（stale）要真的到网格，不能只活在变更集里
    let input = sync_input(&doc(), store.store(), &EditInputs::new(ExecChannel::Source));
    assert_eq!(input.stale, vec![(0, 1)], "过期格交给面板着色");
    assert!(input.dirty.is_empty(), "过期格不是待提交（不会再写一遍）");
    assert!(input.conflict.is_empty(), "也不是冲突（写是成功的）");
}

/// 【K9b 反面】没有「已提交」存量的失败也不覆盖旧网格：错误走消息卡，旧结果保留。
#[test]
fn a_failed_replace_without_committed_cells_keeps_the_grid_and_shows_a_message() {
    let mut store = EditorResultStore::new();
    let mut entry = entry_of(envelope(ExecChannel::Source)).expect("表格回执能转成条目");
    entry.key_columns = Some(vec!["id".to_string()]);
    store
        .store_mut()
        .push(entry, ResultPlacement::Replace, None);

    let failed = Envelope::new("doc-1", "run-9", Some(6), Outcome::Error("表不存在".into()))
        .with_meta(meta(ExecChannel::Source, "select * from nope"));
    let recorded = store.record(failed).0;
    assert!(
        matches!(
            recorded,
            rds_app::editor_result_store::Recorded::Output { .. }
        ),
        "{recorded:?}"
    );
    assert!(
        store
            .store()
            .active(&doc())
            .is_some_and(|item| !item.failed()),
        "失败不覆盖上一次成功网格"
    );
    let receipt = store
        .latest_receipt(&doc())
        .expect("错误正文留在结构化回执日志");
    assert!(
        matches!(&receipt.outcome, Outcome::Error(reason) if reason.contains("表不存在")),
        "{:?}",
        receipt.outcome
    );
}
