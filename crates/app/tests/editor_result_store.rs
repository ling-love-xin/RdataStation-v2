// 责任: `EditorResultStore` 的行为合同——表格 / 失败入槽、非表格留卡片但不入槽、取段失败保留旧结果、
//       多文档互不干扰、关闭清空。判据只碰存储层，不碰 UI。
//
// 安全模式：显式列举（不做通配导入）；每个用例一条断言链，失败信息写清"期望什么、实际什么"。

use editor_model::channel::ExecChannel;
use editor_model::ids::DocumentId;
use editor_model::result::{CellValue, Column, Envelope, ExecMeta, Outcome, Placement, TableData};
use rds_app::editor_result_store::{EditorResultStore, Latest, Recorded};

fn document(id: &str) -> DocumentId {
    DocumentId::new(id)
}

fn table(rows: Vec<Vec<CellValue>>, truncated: bool) -> Outcome {
    let columns = vec![
        Column::new("id", "integer"),
        Column::new("name", "varchar"),
        Column::new("note", "text"),
    ];
    let data = TableData::new(columns, rows, truncated).expect("测试表格形状合法");
    Outcome::Table(data)
}

fn meta(sql: &str, placement: Placement) -> ExecMeta {
    ExecMeta {
        sql: sql.to_string(),
        connection: Some("conn-a".to_string()),
        channel: ExecChannel::Accelerated,
        placement,
        affected_rows: None,
        has_more: false,
        audit: None,
        spill: None,
    }
}

fn row(id: i64, name: &str, note: Option<&str>) -> Vec<CellValue> {
    vec![
        CellValue::Int(id),
        CellValue::Text(name.to_string()),
        match note {
            Some(text) => CellValue::Text(text.to_string()),
            None => CellValue::Null,
        },
    ]
}

/// 表格回执进槽：列名 / 行 / 类型名 / 耗时 / 连接 / 通道都读得回；NULL 落字面
#[test]
fn a_table_receipt_lands_in_the_document_slot() {
    let mut host = EditorResultStore::new();
    let envelope = Envelope::new(
        "doc-1",
        "h-1",
        Some(45),
        table(vec![row(1, "a", None), row(2, "b", Some(""))], false),
    )
    .with_meta(meta("select id, name, note from t", Placement::Replace));

    assert_eq!(
        host.record(envelope).0,
        Recorded::Table { sets: 1, active: 0 },
        "第一份表格结果落在唯一槽位"
    );

    let entry = host.active(&document("doc-1")).expect("有结果");
    assert_eq!(entry.sql, "select id, name, note from t");
    assert_eq!(entry.elapsed_ms, 45);
    assert_eq!(entry.columns, ["id", "name", "note"]);
    assert_eq!(entry.row_count(), 2);
    assert_eq!(entry.grid_text_at(0, 1).as_deref(), Some("a"));
    assert_eq!(
        entry.grid_text_at(0, 2).as_deref(),
        Some("NULL"),
        "NULL 落字面，与真空串区分"
    );
    assert_eq!(
        entry.grid_text_at(1, 2).as_deref(),
        Some(""),
        "真空串保持空串"
    );
    assert_eq!(entry.connection.as_deref(), Some("conn-a"));
    assert_eq!(entry.channel, ExecChannel::Accelerated);
    assert!(!entry.truncated);
    assert!(!entry.failed(), "表格不是失败");
}

/// 主查询失败不占结果槽、不覆盖旧网格：只留一张错误消息卡（对齐 DBeaver）
#[test]
fn a_failure_receipt_becomes_a_message_card_without_a_new_slot() {
    let mut host = EditorResultStore::new();
    let ok = Envelope::new(
        "doc-1",
        "h-0",
        Some(3),
        table(vec![row(1, "a", None)], false),
    )
    .with_meta(meta("select ok", Placement::Replace));
    assert_eq!(host.record(ok).0, Recorded::Table { sets: 1, active: 0 });

    let envelope = Envelope::new(
        "doc-1",
        "h-1",
        Some(7),
        Outcome::Error("驱动报错：boom".to_string()),
    )
    .with_meta(meta("select boom", Placement::Replace));

    assert_eq!(
        host.record(envelope).0,
        Recorded::Output {
            kind: editor_model::result::ResultKind::Error
        }
    );
    assert_eq!(host.set_count(&document("doc-1")), 1, "失败不新增结果标签");
    let entry = host.active(&document("doc-1")).expect("旧成功网格保留");
    assert!(!entry.failed(), "旧条目仍是成功网格，不被失败覆盖");
    assert_eq!(entry.sql, "select ok");
    assert_eq!(entry.connection.as_deref(), Some("conn-a"));

    let card = host
        .output(&document("doc-1"))
        .expect("错误正文留在消息卡上");
    assert!(
        matches!(&card.outcome, Outcome::Error(reason) if reason.contains("boom")),
        "{:?}",
        card.outcome
    );
    assert_eq!(
        host.latest(&document("doc-1")),
        Some(Latest::Card),
        "当前展示切到消息卡；旧网格仍可从结果标签切回"
    );
}

/// 流 / 富输出 / 提示 / 取消一律不占槽：连空槽都不建，但留成一张卡片快照（3-4a 的数据源）
#[test]
fn non_table_outcomes_become_cards_without_taking_a_slot() {
    let mut host = EditorResultStore::new();
    let cases = vec![
        Outcome::Stream(Vec::new()),
        Outcome::Rich(Vec::new()),
        Outcome::Message("已取消".to_string()),
        Outcome::Cancelled,
    ];
    for (index, outcome) in cases.into_iter().enumerate() {
        let kind = outcome.kind();
        let id = format!("doc-{index}");
        let envelope = Envelope::new(id.as_str(), "h", Some(1), outcome);
        assert_eq!(
            host.record(envelope).0,
            Recorded::Output { kind },
            "第 {index} 种非表格形态要留卡片（不是悄悄跳过）"
        );
        let document = document(&id);
        assert!(
            host.output(&document).is_some(),
            "第 {index} 种：卡片正文要留得下来"
        );
        assert_eq!(
            host.latest(&document),
            Some(Latest::Card),
            "第 {index} 种：最后一次回执的样子是卡片"
        );
    }
    assert_eq!(host.store().len(), 0, "一个槽都不该被建出来");
}

/// 同一文档再执行一次替换：仍是一份；另一份文档的结果互不干扰；关闭只清自己
#[test]
fn documents_are_isolated_and_close_only_drops_its_own_results() {
    let mut host = EditorResultStore::new();
    let first = Envelope::new(
        "doc-1",
        "h",
        Some(254),
        table(vec![row(1, "a", None)], false),
    )
    .with_meta(meta("select 1", Placement::Replace));
    let second = Envelope::new(
        "doc-1",
        "h",
        Some(250),
        table(vec![row(2, "b", None), row(3, "c", None)], false),
    )
    .with_meta(meta("select 2", Placement::Replace));
    let other = Envelope::new(
        "doc-2",
        "h",
        Some(10),
        table(vec![row(9, "z", None)], false),
    )
    .with_meta(meta("select 9", Placement::Replace));

    host.record(first);
    host.record(second);
    host.record(other);

    assert_eq!(host.set_count(&document("doc-1")), 1, "同一次执行不叠加");
    assert_eq!(
        host.active(&document("doc-1")).expect("有结果").row_count(),
        2,
        "替换成最新那份的数据"
    );
    assert_eq!(host.set_count(&document("doc-2")), 1);

    host.clear(&document("doc-1"));
    assert_eq!(host.set_count(&document("doc-1")), 0, "关闭的文档不留结果");
    assert_eq!(host.set_count(&document("doc-2")), 1, "别的文档不受影响");
}

/// 取下一段失败：不入槽、如实报 `Skipped`，已经抓到的行原样保留
#[test]
fn a_failed_append_keeps_the_rows_already_captured() {
    let mut host = EditorResultStore::new();
    let first = Envelope::new(
        "doc-1",
        "h",
        Some(12),
        table(vec![row(1, "a", None)], false),
    )
    .with_meta(meta("select * from big", Placement::Replace));
    host.record(first);
    assert_eq!(
        host.active(&document("doc-1")).expect("有结果").row_count(),
        1
    );

    let failed_segment = Envelope::new(
        "doc-1",
        "h",
        Some(3),
        Outcome::Error("第二段超时".to_string()),
    )
    .with_meta(ExecMeta {
        placement: Placement::Append,
        ..meta("select * from big", Placement::Append)
    });
    assert_eq!(
        host.record(failed_segment).0,
        Recorded::Skipped,
        "取段失败不占槽、不覆盖旧结果"
    );

    let entry = host.active(&document("doc-1")).expect("旧结果还在");
    assert_eq!(entry.row_count(), 1, "已抓到的行不能被失败的取段清掉");
    assert_eq!(host.set_count(&document("doc-1")), 1);
}

/// 分组回执（`Grouping`）：不落槽、不覆盖当前结果，只把「查成功 / 查失败」报给面板分组页
#[test]
fn a_grouping_receipt_never_touches_the_result_slots() {
    let mut host = EditorResultStore::new();
    let main = Envelope::new("doc-1", "h", Some(9), table(vec![row(1, "a", None)], false))
        .with_meta(meta("select id, name, note from t", Placement::Replace));
    host.record(main);

    let grouped = Envelope::new(
        "doc-1",
        "h",
        Some(21),
        table(vec![row(2, "a", None)], false),
    )
    .with_meta(meta(
        "select name, count(*) from (...)",
        Placement::Grouping,
    ));
    assert_eq!(
        host.record(grouped).0,
        Recorded::Grouped { ok: true },
        "分组成功只报结局，不建槽"
    );
    assert_eq!(host.set_count(&document("doc-1")), 1, "槽位数量不变");
    assert_eq!(
        host.active(&document("doc-1")).expect("主结果还在").sql,
        "select id, name, note from t",
        "主结果不能被分组结果顶掉"
    );

    let failed = Envelope::new(
        "doc-1",
        "h",
        Some(4),
        Outcome::Error("分组重查超时".to_string()),
    )
    .with_meta(meta(
        "select name, count(*) from (...)",
        Placement::Grouping,
    ));
    assert_eq!(
        host.record(failed).0,
        Recorded::Grouped { ok: false },
        "分组失败也只报结局（原因由面板原地摆）"
    );
    assert_eq!(host.set_count(&document("doc-1")), 1, "失败也不建槽");
}

/// 新开一份（`NewSet`）：追加成第二个标签并选中它（"每次执行看新结果"）
#[test]
fn a_new_set_lands_as_a_second_tab_and_gets_selected() {
    let mut host = EditorResultStore::new();
    let first = Envelope::new("doc-1", "h", Some(5), table(vec![row(1, "a", None)], false))
        .with_meta(meta("select 1", Placement::Replace));
    let second = Envelope::new("doc-1", "h", Some(6), table(vec![row(2, "b", None)], false))
        .with_meta(meta("select 2", Placement::NewSet));

    host.record(first);
    assert_eq!(
        host.record(second).0,
        Recorded::Table { sets: 2, active: 1 }
    );
    assert_eq!(host.set_count(&document("doc-1")), 2);
    assert_eq!(
        host.store().active_index(&document("doc-1")),
        Some(1),
        "新结果被选中"
    );
    assert_eq!(
        host.active(&document("doc-1")).expect("有结果").sql,
        "select 2"
    );
}
