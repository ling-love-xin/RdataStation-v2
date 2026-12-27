//! CAS 表资产回收（mark-sweep）。
//!
//! parquet 快照是**内容寻址**的：同一份内容只存一份，可能被多个版本、
//! 多个项目、甚至全局与项目同时引用。因此单条快照引用消失（版本裁剪、
//! 资产永久删除）**不能**直接删 blob——那会连累别处还在用的引用。
//!
//! 回收只能整库扫一遍：
//! 1. mark：把所有 project.db / global.db 里 `table_snapshots`（`storage='parquet'`）
//!    的 `physical_table` 收成可达集；
//! 2. sweep：扫 `<CAS>/tables/**` 下的 blob，删掉不在可达集里的。
//!
//! 两道闸门，都是为了“宁可漏删，不可错删”：
//! - **没有给出任何一个库** → 直接跳过，不删任何东西（项目没打开、库读不到时，
//!   可达集是空的，照删就是清库）；
//! - `dry_run` 只算不动，先把将删清单交出来。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use shared::error::CoreError;

use super::parquet::{TableCas, asset_err};

/// 一次回收的结果。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// 扫过的 blob 数。
    pub scanned: usize,
    /// 可达（被引用）而保留下来的 blob 数。
    pub kept: usize,
    /// 将被删 / 已删的 sha256（`dry_run` 时是“将要删”）。
    pub removed: Vec<String>,
    /// 释放的字节数（`dry_run` 时是“将释放”）。
    pub bytes_freed: u64,
    /// 是否因为“没扫到任何库”而整体跳过。
    pub skipped: bool,
}

/// 从一组 SQLite 库里收齐可达的 parquet sha256。
///
/// 库里没有 `table_snapshots`（老库 / 空库）视为“这个库没有可达内容”，
/// 不算错误——扫库这件事本身比单个库的结构更重要。
pub fn reachable_shas(db_paths: &[PathBuf]) -> Result<HashSet<String>, CoreError> {
    let mut reachable = HashSet::new();
    for path in db_paths {
        if !path.is_file() {
            continue;
        }
        let conn =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|error| {
                    asset_err(
                        "sweep_open_db",
                        format!("打开 {} 失败：{error}", path.display()),
                    )
                })?;
        let exists: bool = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='table_snapshots'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map(|count| count > 0)
            .map_err(|error| asset_err("sweep_probe_table", error.to_string()))?;
        if !exists {
            continue;
        }
        let mut stmt = conn
            .prepare("SELECT physical_table FROM table_snapshots WHERE storage = 'parquet'")
            .map_err(|error| asset_err("sweep_prepare", error.to_string()))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| asset_err("sweep_query", error.to_string()))?;
        for row in rows {
            reachable.insert(row.map_err(|error| asset_err("sweep_row", error.to_string()))?);
        }
    }
    Ok(reachable)
}

impl TableCas {
    /// 按可达集回收 CAS 里的表 blob。
    ///
    /// `reachable` 为空时**整支跳过**：那意味着调用方一个库都没扫到，
    /// 此时删除会把整个 CAS 清空。
    pub fn sweep(
        &self,
        reachable: &HashSet<String>,
        dry_run: bool,
    ) -> Result<SweepReport, CoreError> {
        let mut report = SweepReport::default();
        if reachable.is_empty() {
            report.skipped = true;
            return Ok(report);
        }

        let root = self.root().to_path_buf();
        if !root.is_dir() {
            return Ok(report);
        }
        // 布局是 `tables/<hh>/<sha>.parquet`，只扫两层，不递归更深的临时目录。
        for shard in std::fs::read_dir(&root)
            .map_err(|error| asset_err("sweep_read_dir", error.to_string()))?
        {
            let shard = shard.map_err(|error| asset_err("sweep_dir_entry", error.to_string()))?;
            if !shard.path().is_dir() {
                continue;
            }
            for entry in std::fs::read_dir(shard.path())
                .map_err(|error| asset_err("sweep_read_shard", error.to_string()))?
            {
                let entry =
                    entry.map_err(|error| asset_err("sweep_file_entry", error.to_string()))?;
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(sha256) = sha_from_blob_path(&path) else {
                    continue;
                };
                report.scanned += 1;
                if reachable.contains(&sha256) {
                    report.kept += 1;
                    continue;
                }
                let bytes = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
                if !dry_run {
                    std::fs::remove_file(&path).map_err(|error| {
                        asset_err(
                            "sweep_remove",
                            format!("删除 {} 失败：{error}", path.display()),
                        )
                    })?;
                }
                report.bytes_freed += bytes;
                report.removed.push(sha256);
            }
        }
        Ok(report)
    }
}

/// `tables/<hh>/<sha256>.parquet` → sha256。
fn sha_from_blob_path(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    if stem.len() != 64 || !stem.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(stem.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cas() -> (TableCas, PathBuf) {
        let dir = crate::tests::temp_project_dir("cas-sweep");
        (TableCas::new(dir.join("cas")), dir)
    }

    fn put(cas: &TableCas, content: &[u8]) -> String {
        let sha = {
            use sha2::{Digest, Sha256};
            let mut hasher = Sha256::new();
            hasher.update(content);
            hex::encode(hasher.finalize())
        };
        let path = cas.blob_path(&sha).expect("blob path");
        std::fs::create_dir_all(path.parent().unwrap()).expect("mk shard");
        std::fs::write(&path, content).expect("write blob");
        sha
    }

    #[test]
    fn empty_reachable_set_skips_instead_of_wiping_the_cas() {
        let (cas, dir) = cas();
        put(&cas, b"keep-me");
        let report = cas.sweep(&HashSet::new(), false).expect("sweep");
        assert!(report.skipped, "没扫到库时必须整体跳过");
        assert!(report.removed.is_empty());
        assert_eq!(
            std::fs::read_dir(dir.join("cas").join("tables"))
                .unwrap()
                .count(),
            1
        );
    }

    #[test]
    fn dry_run_reports_without_deleting() {
        let (cas, _dir) = cas();
        let keep = put(&cas, b"keep");
        let drop = put(&cas, b"drop");
        let reachable: HashSet<String> = [keep.clone()].into_iter().collect();

        let report = cas.sweep(&reachable, true).expect("dry run");
        assert_eq!(report.scanned, 2);
        assert_eq!(report.kept, 1);
        assert_eq!(report.removed, vec![drop.clone()]);
        assert!(report.bytes_freed > 0, "要报出将释放的字节数");
        assert!(cas.has(&keep) && cas.has(&drop), "dry run 不许动文件");
    }

    #[test]
    fn sweep_deletes_only_unreachable_blobs() {
        let (cas, _dir) = cas();
        let keep = put(&cas, b"keep");
        let drop = put(&cas, b"drop");
        let reachable: HashSet<String> = [keep.clone()].into_iter().collect();

        let report = cas.sweep(&reachable, false).expect("sweep");
        assert_eq!(report.removed, vec![drop.clone()]);
        assert!(cas.has(&keep), "可达的 blob 必须留着");
        assert!(!cas.has(&drop), "不可达的 blob 要被删掉");
    }

    #[test]
    fn reachable_set_comes_from_both_project_and_global_snapshots() {
        let dir = crate::tests::temp_project_dir("cas-sweep-db");
        let project = dir.join("project.db");
        let global = dir.join("global.db");
        for (path, sha) in [(&project, "a"), (&global, "b")] {
            let conn = rusqlite::Connection::open(path).expect("open");
            conn.execute_batch(
                "CREATE TABLE table_snapshots (snapshot_id TEXT, physical_table TEXT, storage TEXT);
                 CREATE TABLE table_snapshots_other (x TEXT);",
            )
            .expect("ddl");
            conn.execute(
                "INSERT INTO table_snapshots VALUES ('s', ?1, 'parquet')",
                rusqlite::params![format!("{sha:0>64}")],
            )
            .expect("insert");
            // 表形态的引用不进可达集。
            conn.execute(
                "INSERT INTO table_snapshots VALUES ('t', 'arc_x', 'table')",
                [],
            )
            .expect("insert table form");
        }

        let reachable = reachable_shas(&[project, global]).expect("collect reachable");
        assert_eq!(reachable.len(), 2, "两个库各一条 parquet 引用");
        assert!(!reachable.contains("arc_x"), "表形态不参与 CAS 可达集");
    }

    #[test]
    fn missing_db_files_are_ignored_not_fatal() {
        let dir = crate::tests::temp_project_dir("cas-sweep-missing");
        let reachable = reachable_shas(&[dir.join("nope.db")]).expect("tolerate missing");
        assert!(reachable.is_empty());
    }
}
