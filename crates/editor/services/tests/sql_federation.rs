// 责任: 联邦档执行期的错误归属（纯函数）与通道词汇。
//
// 组装（清单 / 别名 / 主源）已不在 editor-services：源按登记行挂在分析实例上，编辑器只取会话，
// 这里只剩「DuckDB 报 catalog 不存在 → 点名哪个源没挂上」。

use editor_model::channel::ExecChannel;
use engine::duckdb::federation::registry::{
    FederatedSource, MountState, MountedSource, SessionSnapshot,
};
use rds_editor_services::sql::channel::status_text;
use rds_editor_services::sql::federation::explain_federation_error;

fn source(conn: &str, alias: &str) -> FederatedSource {
    FederatedSource::new(
        conn,
        alias,
        "mysql_native",
        &format!("mysql://u:p@h:3306/{conn}"),
    )
    .expect("记录拼得出来")
}

/// 两条源（`db` / `odbc`），按需把其中一条置为挂载失败
fn snapshot_of(failed: Option<(&str, &str)>) -> SessionSnapshot {
    let sources: Vec<MountedSource> = [source("c1", "db"), source("c2", "odbc")]
        .into_iter()
        .map(|entry| {
            let state = match failed {
                Some((alias, reason)) if alias == entry.alias => {
                    MountState::Failed(reason.to_string())
                }
                _ => MountState::Ready {
                    tables: 3,
                    note: None,
                },
            };
            MountedSource {
                source: entry,
                state,
            }
        })
        .collect();
    SessionSnapshot {
        primary: sources.first().map(|entry| entry.alias().to_string()),
        sources,
        primary_note: None,
    }
}

#[test]
fn error_attribution_only_matches_quoted_or_qualified_aliases() {
    let snapshot = snapshot_of(Some(("db", "口令错")));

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
fn status_text_keeps_the_channel_vocabulary() {
    // 与 channel 模块同一套词：联邦档在状态栏提示外部源仍受只读保护
    assert_eq!(
        status_text(ExecChannel::Federated),
        "通道 联邦（外部源只读）"
    );
}
