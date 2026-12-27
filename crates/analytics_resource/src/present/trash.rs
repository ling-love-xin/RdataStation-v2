//! 回收站行：实体条目与引用条目。

use super::*;

/// 回收站快照（宿主工作线程用）：本模块的条目 + 别人条目的统计。
///
/// “别人的条目”只给 `origin` 与条数：显示名是宿主的事（crate 不认识别的模块叫什么）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashSnapshot {
    pub rows: Vec<TrashRow>,
    /// `origin` → 条数（不含本模块）。
    pub foreign: Vec<(String, usize)>,
}
/// 回收站条目 → 对话框行（**只收本模块的**：别人的条目在这里没有可做的动作）。
///
/// 排序沿用 `ProjectTrash::list` 的口径（删除时间倒序），这里不再排一次——两处各排一次，
/// 将来口径一变就会打架。
pub fn build_trash_snapshot(entries: &[TrashEntry]) -> TrashSnapshot {
    let mut rows = Vec::new();
    let mut foreign: Vec<(String, usize)> = Vec::new();
    for entry in entries {
        if entity_trash_row(entry).is_none() {
            let origin = entry.manifest.origin.clone();
            match foreign.iter_mut().find(|(o, _)| o == &origin) {
                Some((_, count)) => *count += 1,
                None => foreign.push((origin, 1)),
            }
            continue;
        }
        rows.push(entity_trash_row(entry).expect("上面已判 Some").1);
    }
    TrashSnapshot { rows, foreign }
}
/// 实体回收站条目 → 对话框行（copy 口径：本体在 `ProjectTrash`）。
///
/// 返回删除时间供双来源归并排序；非本模块条目返回 `None`（留给 `build_trash_snapshot`
/// 统计 foreign 条数）。
pub fn entity_trash_row(entry: &TrashEntry) -> Option<(DateTime<Utc>, TrashRow)> {
    let manifest = &entry.manifest;
    if manifest.origin != ORIGIN_RESOURCES {
        return None;
    }
    // “原位置”回答的是“还原到哪”：rel_path 为空（极端旧条目）时退回到文件名。
    let original_label = if manifest.original_rel_path.trim().is_empty() {
        manifest.name.clone()
    } else {
        format!("{RESOURCES_DIR_NAME}/{}", manifest.original_rel_path)
    };
    let row = TrashRow {
        trash_id: manifest.id.clone(),
        name: manifest.name.clone(),
        original_label,
        kind_label: match manifest.kind {
            TrashKind::File => "文件".to_string(),
            TrashKind::Folder => "目录".to_string(),
        },
        // 绝对时间：回收站是查凭证的地方（行上用相对时间的口径不适用于对话框）。
        time_label: format_timestamp(manifest.deleted_at),
        size_label: match manifest.kind {
            TrashKind::File => format_size(Some(manifest.size.min(i32::MAX as u64) as i32)),
            // 目录的“大小”没意义（要递归统计才有值），留空而不是写 0。
            TrashKind::Folder => String::new(),
        },
        payload_mode: PayloadMode::Copy,
        resource_id: String::new(),
        is_global: false,
        has_payload: true,
    };
    Some((manifest.deleted_at, row))
}
/// 全局回收站条目 → 回收站行（与项目条目同一个对话框）。
///
/// `trash_id` 前缀 `global:` 是动作分派的唯一依据：还原 / 永久删除要转到全局实例，
/// 不走项目的 `ProjectTrash`。
pub fn global_trash_row(entry: &crate::global::GlobalTrashEntry) -> (DateTime<Utc>, TrashRow) {
    let (kind_label, original_label) = if entry.has_file_payload {
        (
            "全局文件".to_string(),
            entry
                .file_rel_path
                .as_deref()
                .map(|rel| format!("全局库文件 {rel}（v{}）", entry.version))
                .unwrap_or_else(|| format!("全局库文件（v{}）", entry.version)),
        )
    } else {
        (
            "全局表".to_string(),
            // 全局表资产的本体是 CAS 里的 parquet 快照（`analytics_table = cas:<sha>`）；
            // 裸表名属 `rds_global` 当存储容器时代的存量，已退役。
            entry
                .analytics_table
                .as_deref()
                .map(|table| match table.starts_with("cas:") {
                    true => format!("全局表快照（v{}）", entry.version),
                    false => format!("全局表 {table}（v{}）", entry.version),
                })
                .unwrap_or_else(|| format!("全局表快照（v{}）", entry.version)),
        )
    };
    let row = TrashRow {
        trash_id: format!("{GLOBAL_TRASH_ID_PREFIX}{}", entry.name),
        name: entry.name.clone(),
        original_label,
        kind_label,
        time_label: format_timestamp(entry.trashed_at),
        size_label: String::new(),
        payload_mode: PayloadMode::Copy,
        resource_id: String::new(),
        is_global: true,
        has_payload: entry.has_file_payload,
    };
    (entry.trashed_at, row)
}

/// 全局回收站条目的 `trash_id` 前缀。
pub const GLOBAL_TRASH_ID_PREFIX: &str = "global:";

/// registry-only 软删登记行 → 回收站行（第二来源；§12.1.1 ③）。
///
/// 两类条目没有实体 manifest：引用型（本体一直在源位置）与表型（本体在项目分析库）。
/// 回收站清单要把它们一并列出；带上实体 manifest 的 copy 行已由实体条目覆盖，
/// 这里跳过，避免同一行出现两次。返回删除时间供归并。
pub fn registry_trash_rows(deleted: &[AnalyticsResource]) -> Vec<(DateTime<Utc>, TrashRow)> {
    deleted
        .iter()
        .filter_map(|r| {
            let mode = PayloadMode::from_db_str(&r.payload_mode);
            let is_reference = mode == PayloadMode::Reference;
            // 表型：copy 档但没有文件路径（本体是分析库里的表）。
            let is_table = mode == PayloadMode::Copy && r.file_rel_path.is_none();
            if !is_reference && !is_table {
                return None;
            }
            let kind = ArchiveKind::resolve(&r.kind, r.analytics_table.as_deref());
            let original_label = if is_table {
                r.analytics_table
                    .as_deref()
                    .map(|table| format!("分析库表 {table}"))
                    .unwrap_or_else(|| r.name.clone())
            } else {
                r.source_path
                    .clone()
                    .or_else(|| r.file_rel_path.clone())
                    .unwrap_or_else(|| r.name.clone())
            };
            let trash_id = if is_table {
                format!("{TRASH_ID_TABLE_PREFIX}{}", r.id)
            } else {
                format!("{TRASH_ID_REF_PREFIX}{}", r.id)
            };
            let when = r.deleted_at.unwrap_or(r.updated_at);
            let row = TrashRow {
                trash_id,
                name: r.name.clone(),
                original_label,
                kind_label: crate::detail_view::kind_label(kind).to_string(),
                time_label: format_timestamp(when),
                size_label: format_size(r.file_size),
                payload_mode: mode,
                resource_id: r.id.clone(),
                is_global: false,
                has_payload: false,
            };
            Some((when, row))
        })
        .collect()
}

/// 按资源的分组映射：`resource_id → folder_id`（来自 `folders_by_resource`，一次查完；
/// 单层分组下最多一条，所以是 `Option` 语义的映射而不是列表）。
pub type FolderMemberships = std::collections::HashMap<String, String>;

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        name: &str,
        table: Option<&str>,
        file: Option<&str>,
    ) -> crate::global::GlobalTrashEntry {
        crate::global::GlobalTrashEntry {
            name: name.to_string(),
            version: 2,
            analytics_table: table.map(str::to_string),
            file_rel_path: file.map(str::to_string),
            trashed_at: Utc::now(),
            version_count: 3,
            trash_dir: std::path::PathBuf::from("trash/global/x"),
            has_file_payload: file.is_some(),
        }
    }

    /// 全局条目的 `trash_id` 前缀是动作分派的依据：丢了前缀，还原 / 永久删除会走到
    /// 项目回收站并按名字查不到，动作静默失败。
    #[test]
    fn global_rows_carry_the_routing_prefix_and_kind() {
        let (_, table_row) = global_trash_row(&entry("dau", Some("dau"), None));
        assert!(table_row.is_global);
        assert!(table_row.trash_id.starts_with(GLOBAL_TRASH_ID_PREFIX));
        assert_eq!(
            table_row.trash_id,
            format!("{GLOBAL_TRASH_ID_PREFIX}dau"),
            "还原按名字找最新 manifest，id 里必须只剩名字"
        );
        assert_eq!(table_row.kind_label, "全局表");
        assert!(!table_row.has_payload, "全局表没有文件本体，还原只复活登记");

        let (_, file_row) = global_trash_row(&entry("sales.csv", None, Some("files/sales.csv")));
        assert_eq!(file_row.kind_label, "全局文件");
        assert!(file_row.has_payload, "全局文件的副本在回收站里");
        assert!(file_row.original_label.contains("files/sales.csv"));
    }
}
