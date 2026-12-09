// 责任: 断言联邦源组装（别名 / 主源 / 未参与说明）与结果区小字、错误归属（纯函数，不连库）。
//
// 依赖引擎的 registry 纯函数是刻意的：别名规则与挂载态只有引擎那一份，
// 这里验的是"组装顺序与判据"，不是再验一遍别名算法。

use editor_model::channel::ExecChannel;
use engine::duckdb::federation::registry::{
    FederatedSource, MountState, MountedSource, SessionSnapshot,
};
use rds_editor_services::sql::channel::status_text;
use rds_editor_services::sql::federation::{
    apply_registered_primary, explain_federation_error, federation_notice, plan_from_records,
    FedSourceRecord, FederationHistory,
};

fn mysql(conn: &str, name: &str) -> FedSourceRecord {
    FedSourceRecord::new(conn, name, "mysql_native", format!("mysql://u:p@h:3306/{conn}"))
}

fn mounted(source: FederatedSource, state: MountState) -> MountedSource {
    MountedSource { source, state }
}

fn snapshot_of(plan_sources: &[FederatedSource], failed: Option<(&str, &str)>) -> SessionSnapshot {
    let mut sources: Vec<MountedSource> = plan_sources
        .iter()
        .cloned()
        .map(|source| {
            let state = match failed {
                Some((alias, reason)) if alias == source.alias => {
                    MountState::Failed(reason.to_string())
                }
                _ => MountState::Ready {
                    tables: 3,
                    note: None,
                },
            };
            mounted(source, state)
        })
        .collect();
    if let Some((alias, _)) = failed {
        sources.retain(|entry| entry.alias() != alias || !entry.is_ready());
    }
    SessionSnapshot {
        primary: sources.first().map(|entry| entry.alias().to_string()),
        sources,
        primary_note: None,
    }
}

#[test]
fn single_source_still_works_and_is_the_primary() {
    let records = vec![mysql("c1", "订单 库")];
    let plan = plan_from_records(&records, &[], "c1", "doc-1").unwrap();

    assert_eq!(plan.owner(), "c1");
    assert_eq!(plan.session_owner(), "doc-1");
    assert_eq!(plan.source_count(), 1);
    // 中文连接名整串折成可写别名（引擎规则：`db`），不是 `_`
    assert_eq!(plan.sources()[0].alias, "db");
    assert_eq!(plan.primary(), Some("db"));
    assert!(plan
        .notes()
        .iter()
        .any(|note| note.contains("只有一条源（db）")));
}

#[test]
fn duplicate_connections_are_counted_once_and_aliases_are_unique() {
    let records = vec![
        mysql("c2", "orders"),
        mysql("c1", "orders"),
        // 记录与运行态同时出现同一条连接
        mysql("c1", "orders（运行态）"),
    ];
    let plan = plan_from_records(&records, &[], "c1", "doc-1").unwrap();

    assert_eq!(plan.source_count(), 2, "同 conn_id 只算一次");
    let aliases: Vec<&str> = plan.sources().iter().map(|s| s.alias.as_str()).collect();
    assert_eq!(aliases, vec!["orders", "orders_2"]);
    // 主源 = 本文档绑定的连接（c1 按 conn_id 排序在前，先拿到 `orders`）
    assert_eq!(plan.primary(), Some("orders"));
}

#[test]
fn unsupported_driver_is_skipped_with_a_note_not_a_failure() {
    let mut bad = FedSourceRecord::new("c9", "神秘库", "mssql_native", "mssql://u:p@h/db");
    bad.alias = None;
    let records = vec![mysql("c1", "main"), bad];
    let plan = plan_from_records(&records, &[], "c1", "doc-1").unwrap();

    assert_eq!(plan.source_count(), 1);
    assert!(plan
        .notes()
        .iter()
        .any(|note| note.contains("连接 神秘库 没参与") && note.contains("mssql_native")));
}

#[test]
fn empty_plan_reports_how_to_get_a_source() {
    let error = plan_from_records(&[], &["读连接库失败".to_string()], "c1", "doc-1").unwrap_err();
    assert!(error.contains("还没有可用作联邦源的连接"));
    assert!(error.contains("登记为分析源"));
}

#[test]
fn registered_primary_moves_the_primary_and_says_so() {
    let records = vec![mysql("c1", "alpha"), mysql("c2", "beta")];
    let mut plan = plan_from_records(&records, &[], "c1", "doc-1").unwrap();
    assert_eq!(plan.primary(), Some("alpha"));

    apply_registered_primary(&mut plan, Some("beta"));
    assert_eq!(plan.primary(), Some("beta"));
    assert!(plan.notes().iter().any(|note| note.contains("主源按项目登记：beta")));

    // 登记的就是当前主源：不加噪音
    let count = plan.notes().len();
    apply_registered_primary(&mut plan, Some("beta"));
    assert_eq!(plan.notes().len(), count);

    // 空白 / 空串当没登记
    apply_registered_primary(&mut plan, Some("   "));
    assert_eq!(plan.primary(), Some("beta"));
}

#[test]
fn registered_primary_outside_the_list_keeps_the_current_one() {
    let records = vec![mysql("c1", "alpha")];
    let mut plan = plan_from_records(&records, &[], "c1", "doc-1").unwrap();
    apply_registered_primary(&mut plan, Some("gone"));

    assert_eq!(plan.primary(), Some("alpha"), "不能悄悄换主源");
    assert!(plan
        .notes()
        .iter()
        .any(|note| note.contains("项目登记的主源 gone 不在本次清单里")));
}

#[test]
fn notice_lists_ready_sources_usage_hint_and_failures() {
    let plan = plan_from_records(&[mysql("c1", "alpha"), mysql("c2", "beta")], &[], "c1", "doc-1")
        .unwrap();
    let snapshot = snapshot_of(plan.sources(), Some(("beta", "扩展未装")));

    let notice = federation_notice(&plan, &snapshot).unwrap();
    assert!(notice.contains("联邦源 alpha"), "{notice}");
    assert!(notice.contains("跨源请写 别名.schema.表"), "{notice}");
    assert!(notice.contains("源 beta 未挂上：扩展未装"), "{notice}");
}

#[test]
fn notice_mentions_two_segment_rule_for_secret_sources() {
    // Oracle（L2）：凭据走 Secret，限定名两段
    let mut record = FedSourceRecord::new(
        "c8",
        "ora",
        "oracle",
        "oracle://u:p@h:1521/XEPDB1",
    );
    record.alias = Some("ora".to_string());
    let plan = plan_from_records(&[mysql("c1", "alpha"), record], &[], "c1", "doc-1").unwrap();
    let snapshot = snapshot_of(plan.sources(), None);

    let notice = federation_notice(&plan, &snapshot).unwrap();
    assert!(notice.contains("ora 写两段：别名.表，不写 schema"), "{notice}");
}

#[test]
fn error_attribution_only_matches_quoted_or_qualified_aliases() {
    let plan = plan_from_records(&[mysql("c1", "db"), mysql("c2", "odbc")], &[], "c1", "doc-1")
        .unwrap();
    let snapshot = snapshot_of(plan.sources(), Some(("db", "口令错")));

    // 引号里的 catalog 名 → 点名源
    let explained = explain_federation_error(&snapshot, "Catalog \"db\" does not exist".into());
    assert!(explained.contains("源 db 未挂上：口令错"));

    // `别名.` 限定引用 → 点名源
    let explained = explain_federation_error(&snapshot, "Table db.orders not found".into());
    assert!(explained.contains("源 db 未挂上：口令错"));

    // 子串撞上别名（`odbc` 里有 `db`）→ 不属它，原样返回
    let raw = "unknown function odbc_scan";
    assert_eq!(explain_federation_error(&snapshot, raw.into()), raw);
}

#[test]
fn history_carries_primary_kind_and_ready_aliases() {
    let plan = plan_from_records(&[mysql("c1", "alpha"), mysql("c2", "beta")], &[], "c1", "doc-1")
        .unwrap();
    let snapshot = snapshot_of(plan.sources(), Some(("beta", "挂了")));

    let history = FederationHistory::capture(&plan, &snapshot);
    assert_eq!(history.db_type.as_deref(), Some("MySQL"));
    assert_eq!(history.sources.as_deref(), Some("alpha"));
}

#[test]
fn status_text_keeps_the_channel_vocabulary() {
    // 与 channel 模块同一套词：联邦档在状态栏要带"源库只读"
    assert_eq!(status_text(ExecChannel::Federated), "通道 联邦（源库只读）");
}
