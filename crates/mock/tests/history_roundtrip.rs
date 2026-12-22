//! 运行日志与设计态存取的端到端（M4）。
//!
//! `persistence_roundtrip.rs` 验的是仓储的读写守恒；这里验的是**它的上一层**：
//! `history::record` / `list` / `delete` 把「一次生成运行」变成日志行，
//! `history::save_workset` / `load_workset` 把整份设计态写进项目库再读回来。
//! 面板侧只提交一件事，其余全在 mock crate 内完成。
//!
//! 每个用例一个临时项目目录（`ProjectDatabaseManager::open` 会跑迁移，互不共享）。

use std::path::PathBuf;

use rds_mock::history::{self, RunKind, RunOutcome, RunRecord};
use rds_mock::persistence::{StoredScene, StoredTable, StoredTableColumn, WorksetSnapshot};

/// 临时项目根（真项目库在 `{根}/.RSmeta/project.db`）。
fn temp_project(tag: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "rds_mock_history_{tag}_{}_{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("临时项目目录");
    root
}

fn table_run(table: &str, succeeded: bool) -> RunRecord {
    RunRecord {
        kind: RunKind::Table,
        table_name: Some(table.to_string()),
        scene_name: None,
        row_count: 250,
        outcome: if succeeded {
            RunOutcome::Succeeded {
                rows: 250,
                elapsed_ms: 31,
            }
        } else {
            RunOutcome::Failed {
                reason: "mock 里已有表 orders：请选择覆盖，或换个表名再落库".to_string(),
            }
        },
        seed: Some(11),
        locale: "EN".to_string(),
    }
}

fn scene_run(name: &str) -> RunRecord {
    RunRecord {
        kind: RunKind::Scene,
        table_name: None,
        scene_name: Some(name.to_string()),
        row_count: 1500,
        outcome: RunOutcome::Succeeded {
            rows: 1500,
            elapsed_ms: 240,
        },
        seed: None,
        locale: "ZH_CN".to_string(),
    }
}

fn snapshot() -> WorksetSnapshot {
    WorksetSnapshot {
        tables: vec![StoredTable {
            id: "1".to_string(),
            table_name: "orders".to_string(),
            row_count: 250,
            seed: Some(11),
            locale: "EN".to_string(),
            comment: None,
            sort_order: 0,
            columns: vec![StoredTableColumn {
                id: "10".to_string(),
                table_id: "1".to_string(),
                column_name: "id".to_string(),
                column_type: "INTEGER".to_string(),
                generator: "auto_increment".to_string(),
                generator_params: None,
                user_generator: None,
                null_ratio: 0.0,
                is_unique: true,
                ref_table: None,
                ref_column: None,
                confidence: Some("high".to_string()),
                sample_value: None,
                comment: None,
                sort_order: 0,
            }],
        }],
        scenes: vec![StoredScene {
            id: "1".to_string(),
            name: "默认".to_string(),
            is_default: true,
            seed: None,
            locale: "ZH_CN".to_string(),
            comment: None,
            sort_order: 0,
            tables: vec!["1".to_string()],
        }],
        generators: Vec::new(),
    }
}

#[tokio::test]
async fn a_run_is_recorded_listed_and_deleted() {
    let root = temp_project("run");

    let listed = history::record(&root, &table_run("orders", true), history::HISTORY_LIMIT)
        .await
        .expect("记录一次运行");
    assert_eq!(listed.len(), 1, "记录后列表应包含这一条");
    let log = &listed[0];
    assert_eq!(log.kind, "table");
    assert_eq!(log.table_name.as_deref(), Some("orders"));
    assert_eq!(log.scene_name, None);
    assert_eq!(log.row_count, 250);
    assert_eq!(log.seed, Some(11));
    assert_eq!(log.locale.as_deref(), Some("EN"), "语言按 serde 名入库");
    assert_eq!(log.status, "success");
    assert_eq!(log.generated_rows, Some(250));
    assert_eq!(log.elapsed_ms, Some(31));
    assert!(log.error_message.is_none());
    assert!(
        log.created_at.is_some(),
        "时间戳由 store 填（面板直接拿它画行尾时间）"
    );

    // 列表读回同一份（面板刷新走这条）
    let again = history::list(&root, history::HISTORY_LIMIT)
        .await
        .expect("读列表");
    assert_eq!(
        again.iter().map(|run| run.id.clone()).collect::<Vec<_>>(),
        vec![log.id.clone()]
    );

    // 删：列表里没了
    let left = history::delete(&root, &log.id, history::HISTORY_LIMIT)
        .await
        .expect("删除");
    assert!(left.is_empty());

    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test]
async fn failures_keep_their_reason_and_scene_runs_keep_their_name() {
    let root = temp_project("kinds");

    history::record(&root, &table_run("orders", false), history::HISTORY_LIMIT)
        .await
        .expect("记录失败运行");
    history::record(&root, &scene_run("订单场景"), history::HISTORY_LIMIT)
        .await
        .expect("记录场景运行");

    let listed = history::list(&root, history::HISTORY_LIMIT)
        .await
        .expect("读列表");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].kind, "scene", "最近的在最前");
    assert_eq!(listed[0].scene_name.as_deref(), Some("订单场景"));
    assert_eq!(listed[0].table_name, None);
    assert_eq!(listed[0].generated_rows, Some(1500));

    let failed = &listed[1];
    assert_eq!(failed.status, "failed");
    assert_eq!(
        failed.error_message.as_deref(),
        Some("mock 里已有表 orders：请选择覆盖，或换个表名再落库"),
        "失败原因随记录保存"
    );
    assert_eq!(failed.generated_rows, None);

    // limit 截尾（面板一次只取最近若干条）
    let only_one = history::list(&root, 1).await.expect("读列表");
    assert_eq!(only_one.len(), 1);
    assert_eq!(only_one[0].kind, "scene");

    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test]
async fn the_workset_round_trips_through_the_project_database() {
    let root = temp_project("workset");

    // 空库：读到一份空设计态（面板据此建默认场景与第一张空表）
    let empty = history::load_workset(&root).await.expect("读空设计态");
    assert!(empty.tables.is_empty());
    assert!(empty.scenes.is_empty());

    history::save_workset(&root, snapshot())
        .await
        .expect("保存设计态");
    let read = history::load_workset(&root).await.expect("读回设计态");
    assert_eq!(read, snapshot());

    // 再存一份空的（用户删光表与场景）：全量对账把库清空
    history::save_workset(&root, WorksetSnapshot::default())
        .await
        .expect("保存空设计态");
    let cleared = history::load_workset(&root).await.expect("读回空设计态");
    assert!(cleared.tables.is_empty());
    assert!(cleared.scenes.is_empty());

    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test]
async fn a_project_root_that_is_a_file_reports_a_readable_error() {
    // 注意：**不存在的目录不算错**——项目库的打开语义是「没有就建」（新项目落地就这么走），
    // 真正的错误是路径不可能是目录（指向一个文件）。
    let parent = temp_project("broken");
    let file = parent.join("not_a_project");
    std::fs::write(&file, "x").expect("写一个文件占位");

    let error = history::list(&file, history::HISTORY_LIMIT)
        .await
        .expect_err("项目根是文件时应报错");
    assert!(error.contains("打开项目库失败"), "{error}");

    std::fs::remove_dir_all(&parent).ok();
}
