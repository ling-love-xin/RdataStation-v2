//! 洞察元数据存储（SQLite 侧）
//!
//! 管理洞察快照的执行记录与版本追踪。数据存储在项目的 `project.db` 中。
//!
//! 与 DuckDB 侧的 [`super::body`] 配合使用：
//! SQLite 存轻量元数据（实体归属、行数、耗时、版本链），
//! DuckDB 存重量级正文（完整画像 JSON）。两者由 `snapshot_id` / `version_id` 互指。
//!
//! 归属变更（M8 Phase 0 / 0.2）：本文件自 `engine/src/persistence/insight_meta_store.rs` 迁入。

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use shared::error::{CoreError, StorageError};

use engine::persistence::project_db::ProjectSqlitePool;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct InsightSnapshotMeta {
    pub id: String,
    pub entity_type: String,
    pub entity_name: String,
    pub entity_source: Option<String>,
    pub snapshot_id: String,
    pub row_count: Option<i32>,
    pub elapsed_ms: Option<i32>,
    pub version_id: String,
    pub parent_version_id: Option<String>,
    pub checksum: String,
    pub created_at: Option<String>,
    /// 进引擎前源数据的行数（D7；旧快照为 `None`）
    pub source_rows: Option<i64>,
    /// 实际落进洞察表的行数（D7）
    pub sampled_rows: Option<i64>,
    /// 本次取数传输字节（源库路径为实取；文件路径拿不到就是 `None`）
    pub sample_bytes: Option<i64>,
    /// 取数口径人话（全量 / 前 N 行 / 百分比 / 自动）
    pub sample_mode: Option<String>,
    /// reservoir 种子（没配就是 `None`）
    pub sample_seed: Option<i64>,
    /// 这次取数是否被预算 / 硬上限截断过（样本不代表全量）
    pub sample_truncated: Option<bool>,
}

/// 一次取数的**采样身份**（D7）：这份快照的样本是怎么来的。
///
/// 为什么必须落库：快照存的是「结论」，结论基于什么样本是它的一部分——
/// 三个月后回看历史时，`10%` 的样本和全量样本不能长得一样。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SnapshotSampling {
    pub source_rows: Option<u64>,
    pub sampled_rows: Option<u64>,
    pub bytes: Option<u64>,
    /// 人话口径（与确认窗口、报告头用的是同一套说法）
    pub mode: Option<String>,
    pub seed: Option<u64>,
    pub truncated: bool,
}

impl SnapshotSampling {
    /// 历史列表里挂的一行说明（拿不到的关键项就省掉，不编 0）。
    ///
    /// 形如：`源 120,000 行 → 样本 10,000 行 · 自动（超出取 1 万行） · 种子 7 · 已截断`
    pub fn describe(&self) -> String {
        let num = |n: u64| {
            let digits = n.to_string();
            let mut out = String::with_capacity(digits.len() + digits.len() / 3);
            for (i, ch) in digits.chars().enumerate() {
                if i > 0 && (digits.len() - i).is_multiple_of(3) {
                    out.push(',');
                }
                out.push(ch);
            }
            out
        };
        let mut parts: Vec<String> = Vec::new();
        match (self.source_rows, self.sampled_rows) {
            (Some(src), Some(dst)) if src != dst => {
                parts.push(format!("源 {} 行 → 样本 {} 行", num(src), num(dst)))
            }
            (_, Some(dst)) => parts.push(format!("样本 {} 行", num(dst))),
            (Some(src), None) => parts.push(format!("源 {} 行", num(src))),
            (None, None) => {}
        }
        if let Some(mode) = self.mode.as_deref().filter(|m| !m.is_empty()) {
            parts.push(mode.to_string());
        }
        if let Some(seed) = self.seed {
            parts.push(format!("种子 {seed}"));
        }
        if self.truncated {
            parts.push("已截断".to_string());
        }
        parts.join(" · ")
    }
}

pub struct InsightMetaStore {
    sqlite_pool: Arc<ProjectSqlitePool>,
}

impl InsightMetaStore {
    pub fn new(sqlite_pool: Arc<ProjectSqlitePool>) -> Self {
        Self { sqlite_pool }
    }

    /// 保存洞察快照元数据
    ///
    /// `sampling` 是本次取数的采样身份（D7）：旧调用方传 `None`，各列留空——
    /// 界面读不到就不显示，不编一个「全量」出来。
    #[allow(clippy::too_many_arguments)]
    pub async fn save_meta(
        &self,
        entity_type: &str,
        entity_name: &str,
        entity_source: Option<&str>,
        snapshot_id: &str,
        row_count: Option<i32>,
        elapsed_ms: Option<i32>,
        version_id: &str,
        parent_version_id: Option<&str>,
        checksum: &str,
        sampling: Option<&SnapshotSampling>,
    ) -> Result<String, CoreError> {
        let id = Uuid::new_v4().to_string();
        let conn = self.sqlite_pool.acquire().await?;

        let to_i64 = |v: Option<u64>| v.map(|n| n.min(i64::MAX as u64) as i64);
        conn.inner()?.execute(
            "INSERT INTO insight_snapshots (id, entity_type, entity_name, entity_source, snapshot_id, row_count, elapsed_ms, version_id, parent_version_id, checksum, source_rows, sampled_rows, sample_bytes, sample_mode, sample_seed, sample_truncated)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            rusqlite::params![
                &id,
                entity_type,
                entity_name,
                &entity_source.map(|s| s.to_string()),
                snapshot_id,
                row_count,
                elapsed_ms,
                version_id,
                &parent_version_id.map(|s| s.to_string()),
                checksum,
                to_i64(sampling.and_then(|s| s.source_rows)),
                to_i64(sampling.and_then(|s| s.sampled_rows)),
                to_i64(sampling.and_then(|s| s.bytes)),
                sampling.and_then(|s| s.mode.clone()),
                to_i64(sampling.and_then(|s| s.seed)),
                sampling.map(|s| if s.truncated { 1i64 } else { 0i64 }),
            ],
        ).map_err(|e| CoreError::storage(StorageError::Persistence {
            store: "sqlite".to_string(),
            operation: "save_insight_meta".to_string(),
            reason: e.to_string(),
        }))?;

        Ok(id)
    }

    /// 获取指定实体的最新快照元数据
    pub async fn get_latest_meta(
        &self,
        entity_type: &str,
        entity_name: &str,
    ) -> Result<Option<InsightSnapshotMeta>, CoreError> {
        let conn = self.sqlite_pool.acquire().await?;

        let result = conn.inner()?.query_row(
            "SELECT id, entity_type, entity_name, entity_source, snapshot_id, row_count, elapsed_ms, version_id, parent_version_id, checksum, created_at, source_rows, sampled_rows, sample_bytes, sample_mode, sample_seed, sample_truncated
             FROM insight_snapshots WHERE entity_type = ?1 AND entity_name = ?2 ORDER BY created_at DESC, rowid DESC LIMIT 1",
            rusqlite::params![entity_type, entity_name],
            |row| {
                Ok(InsightSnapshotMeta {
                    id: row.get(0)?,
                    entity_type: row.get(1)?,
                    entity_name: row.get(2)?,
                    entity_source: row.get(3)?,
                    snapshot_id: row.get(4)?,
                    row_count: row.get(5)?,
                    elapsed_ms: row.get(6)?,
                    version_id: row.get(7)?,
                    parent_version_id: row.get(8)?,
                    checksum: row.get(9)?,
                    created_at: row.get(10)?,
                    source_rows: row.get(11)?,
                    sampled_rows: row.get(12)?,
                    sample_bytes: row.get(13)?,
                    sample_mode: row.get(14)?,
                    sample_seed: row.get(15)?,
                    sample_truncated: row.get::<_, Option<i64>>(16)?.map(|v| v != 0),
                })
            },
        );

        match result {
            Ok(meta) => Ok(Some(meta)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: "get_latest_insight_meta".to_string(),
                reason: e.to_string(),
            })),
        }
    }

    /// 获取指定实体的所有历史版本元数据（从新到旧）
    pub async fn get_history_meta(
        &self,
        entity_type: &str,
        entity_name: &str,
        limit: Option<usize>,
    ) -> Result<Vec<InsightSnapshotMeta>, CoreError> {
        let conn = self.sqlite_pool.acquire().await?;
        let limit_val = limit.unwrap_or(20) as i32;

        let mut stmt = conn.inner()?.prepare(
            "SELECT id, entity_type, entity_name, entity_source, snapshot_id, row_count, elapsed_ms, version_id, parent_version_id, checksum, created_at, source_rows, sampled_rows, sample_bytes, sample_mode, sample_seed, sample_truncated
             FROM insight_snapshots WHERE entity_type = ?1 AND entity_name = ?2 ORDER BY created_at DESC, rowid DESC LIMIT ?3"
        ).map_err(|e| CoreError::storage(StorageError::Persistence {
            store: "sqlite".to_string(),
            operation: "prepare_history_meta".to_string(),
            reason: e.to_string(),
        }))?;

        let entries: Vec<InsightSnapshotMeta> = stmt
            .query_map(
                rusqlite::params![entity_type, entity_name, limit_val],
                |row| {
                    Ok(InsightSnapshotMeta {
                        id: row.get(0)?,
                        entity_type: row.get(1)?,
                        entity_name: row.get(2)?,
                        entity_source: row.get(3)?,
                        snapshot_id: row.get(4)?,
                        row_count: row.get(5)?,
                        elapsed_ms: row.get(6)?,
                        version_id: row.get(7)?,
                        parent_version_id: row.get(8)?,
                        checksum: row.get(9)?,
                        created_at: row.get(10)?,
                        source_rows: row.get(11)?,
                        sampled_rows: row.get(12)?,
                        sample_bytes: row.get(13)?,
                        sample_mode: row.get(14)?,
                        sample_seed: row.get(15)?,
                        sample_truncated: row.get::<_, Option<i64>>(16)?.map(|v| v != 0),
                    })
                },
            )
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "sqlite".to_string(),
                    operation: "query_history_meta".to_string(),
                    reason: e.to_string(),
                })
            })?
            // 逐行错误**向上抛**，不用 filter_map 丢弃（历史列表静默少行比报错难查得多）。
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "sqlite".to_string(),
                    operation: "read_history_meta_row".to_string(),
                    reason: e.to_string(),
                })
            })?;

        Ok(entries)
    }

    /// 按版本 ID 获取元数据
    pub async fn get_meta_by_version(
        &self,
        version_id: &str,
    ) -> Result<Option<InsightSnapshotMeta>, CoreError> {
        let conn = self.sqlite_pool.acquire().await?;

        let result = conn.inner()?.query_row(
            "SELECT id, entity_type, entity_name, entity_source, snapshot_id, row_count, elapsed_ms, version_id, parent_version_id, checksum, created_at, source_rows, sampled_rows, sample_bytes, sample_mode, sample_seed, sample_truncated
             FROM insight_snapshots WHERE version_id = ?1",
            rusqlite::params![version_id],
            |row| {
                Ok(InsightSnapshotMeta {
                    id: row.get(0)?,
                    entity_type: row.get(1)?,
                    entity_name: row.get(2)?,
                    entity_source: row.get(3)?,
                    snapshot_id: row.get(4)?,
                    row_count: row.get(5)?,
                    elapsed_ms: row.get(6)?,
                    version_id: row.get(7)?,
                    parent_version_id: row.get(8)?,
                    checksum: row.get(9)?,
                    created_at: row.get(10)?,
                    source_rows: row.get(11)?,
                    sampled_rows: row.get(12)?,
                    sample_bytes: row.get(13)?,
                    sample_mode: row.get(14)?,
                    sample_seed: row.get(15)?,
                    sample_truncated: row.get::<_, Option<i64>>(16)?.map(|v| v != 0),
                })
            },
        );

        match result {
            Ok(meta) => Ok(Some(meta)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: "get_meta_by_version".to_string(),
                reason: e.to_string(),
            })),
        }
    }

    /// 删除指定洞察的元数据记录
    pub async fn delete_meta(&self, id: &str) -> Result<(), CoreError> {
        let conn = self.sqlite_pool.acquire().await?;

        conn.inner()?
            .execute(
                "DELETE FROM insight_snapshots WHERE id = ?1",
                rusqlite::params![id],
            )
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "sqlite".to_string(),
                    operation: "delete_insight_meta".to_string(),
                    reason: e.to_string(),
                })
            })?;

        Ok(())
    }

    /// 统计指定类型洞察的总数
    pub async fn count_by_type(&self, entity_type: &str) -> Result<i32, CoreError> {
        let conn = self.sqlite_pool.acquire().await?;

        let count: i32 = conn
            .inner()?
            .query_row(
                "SELECT COUNT(*) FROM insight_snapshots WHERE entity_type = ?1",
                rusqlite::params![entity_type],
                |row| row.get(0),
            )
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "sqlite".to_string(),
                    operation: "count_insight_meta".to_string(),
                    reason: e.to_string(),
                })
            })?;

        Ok(count)
    }

    /// 按 snapshot_id 删除元数据记录
    pub async fn delete_meta_by_snapshot_id(&self, snapshot_id: &str) -> Result<usize, CoreError> {
        let conn = self.sqlite_pool.acquire().await?;

        let deleted = conn
            .inner()?
            .execute(
                "DELETE FROM insight_snapshots WHERE snapshot_id = ?1",
                rusqlite::params![snapshot_id],
            )
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "sqlite".to_string(),
                    operation: "delete_meta_by_snapshot_id".to_string(),
                    reason: e.to_string(),
                })
            })?;

        Ok(deleted)
    }

    /// 统计某列的版本总数
    pub async fn count_versions_for_column(&self, column_name: &str) -> Result<usize, CoreError> {
        let conn = self.sqlite_pool.acquire().await?;

        let count: i64 = conn.inner()?.query_row(
            "SELECT COUNT(*) FROM insight_snapshots WHERE entity_type = 'column' AND entity_name = ?1",
            rusqlite::params![column_name],
            |row| row.get(0),
        ).map_err(|e| CoreError::storage(StorageError::Persistence {
            store: "sqlite".to_string(),
            operation: "count_versions_for_column".to_string(),
            reason: e.to_string(),
        }))?;

        Ok(count as usize)
    }

    /// 按天数清理过期元数据
    ///
    /// 返回清理的条目数
    pub async fn cleanup_older_than(&self, days: i32) -> Result<usize, CoreError> {
        let conn = self.sqlite_pool.acquire().await?;

        let deleted = conn
            .inner()?
            .execute(
                "DELETE FROM insight_snapshots
             WHERE created_at < datetime('now', ?1 || ' days')",
                rusqlite::params![format!("-{}", days)],
            )
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "sqlite".to_string(),
                    operation: "cleanup_older_than".to_string(),
                    reason: e.to_string(),
                })
            })?;

        Ok(deleted)
    }
}

#[cfg(test)]
mod tests {
    use super::SnapshotSampling;

    fn sampling(
        source_rows: Option<u64>,
        sampled_rows: Option<u64>,
        mode: Option<&str>,
        seed: Option<u64>,
        truncated: bool,
    ) -> SnapshotSampling {
        SnapshotSampling {
            source_rows,
            sampled_rows,
            bytes: None,
            mode: mode.map(str::to_string),
            seed,
            truncated,
        }
    }

    #[test]
    fn describe_says_both_sides_and_mode() {
        let s = sampling(Some(120_000), Some(10_000), Some("自动"), Some(7), false);
        assert_eq!(
            s.describe(),
            "源 120,000 行 → 样本 10,000 行 · 自动 · 种子 7"
        );
    }

    #[test]
    fn describe_marks_truncation() {
        // 「就到这里」/ 撞硬上限：样本不代表全量，这一条必须留在历史里
        let s = sampling(
            Some(210_000),
            Some(180_000),
            Some("50 MB 处停下"),
            None,
            true,
        );
        assert_eq!(
            s.describe(),
            "源 210,000 行 → 样本 180,000 行 · 50 MB 处停下 · 已截断"
        );
    }

    #[test]
    fn describe_omits_unknown_instead_of_zero() {
        // 没有的东西不许编：全空就是空串（界面据此整行不渲染）
        assert_eq!(sampling(None, None, None, None, false).describe(), "");
        // 只知源行数（全量取完，没采样）
        assert_eq!(
            sampling(Some(999), None, Some("全量"), None, false).describe(),
            "源 999 行 · 全量"
        );
        // 空口径字符串当没有
        assert_eq!(
            sampling(None, Some(1_000), Some(""), Some(0), false).describe(),
            "样本 1,000 行 · 种子 0"
        );
    }
}
