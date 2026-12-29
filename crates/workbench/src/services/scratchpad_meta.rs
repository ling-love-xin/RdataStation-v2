//! 草稿执行回执 → 草稿元数据回写（M5 Phase C-2 后半；刀 B-2f 改走接缝）
//!
//! 「哪份文档、用了哪个连接、跑没跑成」由编辑器侧收集，经接缝的
//! `EditorGateway::take_exec_receipts` 交给工作台（一次取清空）；
//! 这里每秒收一次，只对**落在草稿箱模块目录里**的文件写回 `file_meta`
//! （`last_connection_id` / `last_executed_at`）。
//!
//! 写的是元数据（`{项目}/.RSmeta/scratchpad/config.json`）：按架构 K1c，元数据级操作
//! 保持同步（一次小 JSON 写，微秒~毫秒级），不开后台任务也不必新起线程。
//! 写失败进状态栏提示，不静默。
//!
//! 边界：编辑器不认识草稿箱，这里也不改编辑器——回执是**加法**（结果仍归编辑区）；
//! 「哪些路径算草稿、同一草稿取哪条」是草稿箱的领域规则，落在
//! `ScratchpadStore::draft_targets`（crate 内、带单测）。
//!
//! 刀 B-2f 之前这里读的是旧 `EditorShared::drain_exec_receipts`（`ExecReceipt` 带
//! 文档 id / 连接 / 成败）。接缝只给"成功过的 DocKey"：连接与路径改从
//! `EditorGateway::documents()` 的同一份快照取——旧实现里 `ExecReceipt.connection`
//! 也就是"执行时文档上绑的那个连接"，与 `DocumentFace.connection` 同源。

use std::path::PathBuf;

use gpui_kit::App;

use crate::editor_seam::{DocKey, DocumentFace};
use crate::panels::Shared;

/// 一拍：取回执 → 落到模块内的草稿 → 写回元数据。
///
/// 无回执时只花一次空 `Vec` 比较；未打开项目时回执直接丢弃（草稿箱此时不存在，不是错误）。
pub fn write_back(shared: &Shared, cx: &mut App) {
    let Some(gateway) = shared.editor_gateway() else {
        return;
    };
    let receipts = gateway.take_exec_receipts();
    if receipts.is_empty() {
        return;
    }

    let attempts = targets_among(&receipts, &gateway.documents());
    if attempts.is_empty() {
        return;
    }

    let Ok((store, runtime)) = shared.scratchpad_store() else {
        // 未打开项目：草稿箱此时不存在，回执丢弃（不是错误）。
        return;
    };
    for (relative, connection) in store.draft_targets(attempts) {
        if let Err(error) = runtime.block_on(store.update_file_meta(&relative, connection)) {
            // 治理（2026-10-30）：写失败进 error 日志（say_error 内含 notice + notify_host）。
            shared.say_error(format!("草稿元数据写入失败（{relative}）: {error}"), cx);
        }
    }
}

/// 成功过的文档 → `(绝对路径, 连接 id)`：纯函数，按回执顺序，只保留有落点的文档。
///
/// 未命名文档没有路径，不可能是草稿箱里的文件（草稿箱按项目目录扫），跳过；
/// 文档面上查不到的 `DocKey` 也跳过（文档在两次快照之间被关了）。
pub fn targets_among(
    receipts: &[DocKey],
    faces: &[DocumentFace],
) -> Vec<(PathBuf, Option<String>)> {
    receipts
        .iter()
        .filter_map(|key| {
            let face = faces.iter().find(|face| &face.key == key)?;
            let path = face.path.as_deref()?;
            Some((PathBuf::from(path), face.connection.clone()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::targets_among;
    use crate::editor_seam::{DocKey, DocPreset, DocumentFace};

    fn face(key: &str, path: Option<&str>, connection: Option<&str>) -> DocumentFace {
        DocumentFace {
            key: DocKey::new(key),
            title: format!("{key}.sql"),
            preset: DocPreset::Sql,
            untitled: path.is_none(),
            transient: false,
            connection: connection.map(str::to_string),
            path: path.map(str::to_string),
            dirty: false,
            executing: false,
            read_only: false,
            tier: crate::editor_seam::DocTier::Normal,
            notice: None,
        }
    }

    #[test]
    fn only_docs_with_a_path_become_targets() {
        let faces = vec![
            face(
                "doc:p1",
                Some("C:/proj/.RSmeta/scratchpad/q.sql"),
                Some("P_1"),
            ),
            face("doc:untitled", None, Some("P_9")),
        ];
        assert_eq!(
            targets_among(
                &[DocKey::new("doc:p1"), DocKey::new("doc:untitled")],
                &faces
            ),
            vec![(
                std::path::PathBuf::from("C:/proj/.RSmeta/scratchpad/q.sql"),
                Some("P_1".to_string())
            )],
            "未命名文档没有落点，不该被当成草稿"
        );
    }

    #[test]
    fn receipts_keep_their_order_and_carry_the_bound_connection() {
        let faces = vec![
            face("a", Some("C:/proj/.RSmeta/scratchpad/a.sql"), None),
            face("b", Some("C:/proj/.RSmeta/scratchpad/b.sql"), Some("G_2")),
        ];
        let got = targets_among(&[DocKey::new("b"), DocKey::new("a")], &faces);
        assert_eq!(
            got,
            vec![
                (
                    std::path::PathBuf::from("C:/proj/.RSmeta/scratchpad/b.sql"),
                    Some("G_2".to_string())
                ),
                (
                    std::path::PathBuf::from("C:/proj/.RSmeta/scratchpad/a.sql"),
                    None
                ),
            ],
            "顺序按回执；连接取文档面（与执行时绑的那个是同一份）"
        );
    }

    #[test]
    fn a_receipt_for_a_closed_document_is_dropped() {
        let faces = vec![face("a", Some("C:/proj/.RSmeta/scratchpad/a.sql"), None)];
        assert!(
            targets_among(&[DocKey::new("gone")], &faces).is_empty(),
            "两次快照之间被关掉的文档不该凭空造出一个目标"
        );
    }
}
