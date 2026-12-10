//! Read side: lazy listing, full tree scan, analyzable files, bookmark scan.
//
//! Split out of `store.rs` (W5) - pure move, behavior unchanged.

use std::path::{Path, PathBuf};

use tokio::fs;

use crate::models::{
    AnalyzableFile, BookmarkScope, FlatFile, ScratchpadBookmarkRow,
    ScratchpadEntry, ScratchpadEntryKind, ScratchpadResponse,
};
use shared::error::{CoreError, StorageError};


use super::*;
use super::entries::*;

impl ScratchpadStore {
    /// 执行回执 → 要回写的草稿（只保留模块目录内的文件），`(相对路径, 连接 id)`。
    ///
    /// 宿主拿到的是编辑器的一串「文件 + 用过的连接」；这里回答「哪些属于草稿箱、该写回什么」：
    /// - 模块外的路径（`resources/`、`mock/`、临时文件）一律跳过；
    /// - 同一份草稿有多条回执时**后到者胜**（最后一次执行用的那个连接才是“上次用的”）。
    pub fn draft_targets(
        &self,
        receipts: impl IntoIterator<Item = (PathBuf, Option<String>)>,
    ) -> Vec<(String, Option<String>)> {
        let mut targets: Vec<(String, Option<String>)> = Vec::new();
        for (path, connection) in receipts {
            let Some(relative) = self.relative_path_of(&path) else {
                continue;
            };
            match targets.iter_mut().find(|(rel, _)| rel == &relative) {
                Some(slot) => slot.1 = connection,
                None => targets.push((relative, connection)),
            }
        }
        targets
    }
    /// 列草稿箱条目。`depth` 是**懒加载粒度**，不是安全阀：
    /// `0` = 只列这一层（文件夹的 `children` 为 `None`，面板展开时再取）；
    /// [`UNBOUNDED_DEPTH`] = 整棵树一撸到底。
    pub async fn list_local_entries(&self, depth: u32) -> Result<Vec<ScratchpadEntry>, CoreError> {
        self.ensure_dir().await?;
        self.scan_dir_tree(&self.scratchpad_dir, 0, depth).await
    }
    /// 树 → **扁平文件清单**（Quick Open 的文件源；目录不占行，它已体现在 `folder` 上）。
    ///
    /// - 内部 / 隐藏路径沿用 [`Self::relative_path_of`] 的守卫（与草稿箱自己的 API 同一口径，
    ///   不在这里重写一份“哪些算草稿”的判定）；
    /// - 排序用相对路径：稳定、可解释（文件系统顺序与 `read_dir` 平台行为有关，不能当展示顺序）；
    /// - 超 `limit` 就截断并回传 `true`——**调用方要把「没全列」说出来**，不当成「就这么多」。
    pub fn flatten_files(
        &self,
        entries: &[ScratchpadEntry],
        limit: usize,
    ) -> (Vec<FlatFile>, bool) {
        let mut out = Vec::new();
        self.collect_files(entries, &mut out);
        out.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        let truncated = out.len() > limit;
        out.truncate(limit);
        (out, truncated)
    }
    pub(super) fn collect_files(&self, entries: &[ScratchpadEntry], out: &mut Vec<FlatFile>) {
        for entry in entries {
            match entry.kind {
                ScratchpadEntryKind::File => {
                    let Some(relative_path) = self.relative_path_of(&entry.path) else {
                        continue;
                    };
                    out.push(FlatFile {
                        folder: relative_path
                            .rsplit_once('/')
                            .map(|(dir, _)| dir.to_string())
                            .unwrap_or_default(),
                        relative_path,
                        name: entry.name.clone(),
                        path: entry.path.clone(),
                    });
                }
                ScratchpadEntryKind::Folder => {
                    if let Some(children) = entry.children.as_ref() {
                        self.collect_files(children, out);
                    }
                }
            }
        }
    }
    pub(super) async fn scan_dir_tree(
        &self,
        dir: &Path,
        current_depth: u32,
        max_depth: u32,
    ) -> Result<Vec<ScratchpadEntry>, CoreError> {
        if current_depth > max_depth {
            return Ok(Vec::new());
        }

        let mut read_dir = fs::read_dir(dir).await.map_err(|e| {
            CoreError::storage(StorageError::io(
                dir.display().to_string(),
                "read_dir",
                e.to_string(),
            ))
        })?;

        let mut entries = Vec::new();

        while let Ok(Some(entry)) = read_dir.next_entry().await {
            let name = entry.file_name().to_string_lossy().to_string();

            // 隐藏项（`.RSmeta`、`.git`、点文件）一律不进入树；内部元数据因此天然不可见。
            if name.starts_with('.') {
                continue;
            }

            let file_type = entry.file_type().await.map_err(|e| {
                CoreError::storage(StorageError::io(
                    entry.path().display().to_string(),
                    "file_type",
                    e.to_string(),
                ))
            })?;

            let metadata = entry.metadata().await.map_err(|e| {
                CoreError::storage(StorageError::io(
                    entry.path().display().to_string(),
                    "metadata",
                    e.to_string(),
                ))
            })?;

            let modified_at = metadata
                .modified()
                .ok()
                .and_then(|t| {
                    t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| {
                        chrono::DateTime::from_timestamp(d.as_secs() as i64, d.subsec_nanos())
                            .map(|dt| dt.to_rfc3339())
                    })
                })
                .flatten();

            if file_type.is_dir() {
                let children = if current_depth < max_depth {
                    Some(
                        Box::pin(self.scan_dir_tree(&entry.path(), current_depth + 1, max_depth))
                            .await?,
                    )
                } else {
                    None
                };

                entries.push(ScratchpadEntry {
                    name: name.clone(),
                    path: entry.path(),
                    kind: ScratchpadEntryKind::Folder,
                    size: 0,
                    modified_at,
                    children,
                });
            } else if file_type.is_file() {
                entries.push(ScratchpadEntry {
                    name,
                    path: entry.path(),
                    kind: ScratchpadEntryKind::File,
                    size: metadata.len(),
                    modified_at,
                    children: None,
                });
            }
        }

        Ok(entries)
    }
    pub(super) fn flatten_entries_from_ref(entries: &[ScratchpadEntry]) -> Vec<&ScratchpadEntry> {
        let mut result = Vec::new();
        for entry in entries {
            result.push(entry);
            if let Some(ref children) = entry.children {
                result.extend(Self::flatten_entries_from_ref(children));
            }
        }
        result
    }
    pub async fn get_full_response(&self) -> Result<ScratchpadResponse, CoreError> {
        let config = self.load_config().await?;
        let local_entries = self.list_local_entries(0).await?;

        // per-file sidecar → 连接元信息 map（前端结构不变）：只收有实际记录的（读侧返回 None 跳过）。
        let mut file_meta = std::collections::HashMap::new();
        for entry in Self::flatten_entries_from_ref(&local_entries) {
            if entry.kind != ScratchpadEntryKind::File {
                continue;
            }
            let Ok(relative) = entry.path.strip_prefix(&self.scratchpad_dir) else {
                continue;
            };
            let rel_str = relative.to_string_lossy().replace('\\', "/");
            if let Some(meta) = self.read_sidecar(&rel_str).await? {
                file_meta.insert(rel_str, meta);
            }
        }

        Ok(ScratchpadResponse {
            local_entries,
            external_references: config.external_references.clone(),
            scratchpad_path: self.scratchpad_dir.clone(),
            file_meta,
        })
    }
    pub async fn list_directory_entries(
        &self,
        parent_path: &str,
    ) -> Result<Vec<ScratchpadEntry>, CoreError> {
        self.ensure_dir().await?;
        let parent = self.resolve_path(parent_path)?;
        if !parent.is_dir() {
            return Err(CoreError::storage(StorageError::io(
                parent.display().to_string(),
                "list_directory",
                "path is not a directory".to_string(),
            )));
        }
        self.scan_dir_tree(&parent, 0, 0).await
    }
    /// 跨文件书签扫描（书签管理面，2026-11-25）：两处载体都要列。
    ///
    /// ① 草稿箱文件：全树逐个读**集中 sidecar**（`.RSmeta/scratchpad/meta/**`）。全树遍历 +
    ///    逐文件小读盘 → 归「重操作」走 jobs 工作线程（K1b 判据）。
    /// ② 项目内其他文件：书签在项目库 `file_bookmarks` 表（编辑器那侧写的），一次 `list_all`
    ///    取回。漏了这一段，那些书签在 UI 上就没有管理入口——用户口径是「单文件书签归编辑器，
    ///    跨文件管理归草稿箱书签分组」，分组必须覆盖两个载体。
    ///
    /// 结果按（scope 草稿箱在前, 相对路径, 行号）升序；无 sidecar / 读失败的文件跳过
    /// （与编辑器「缺失返回空」口径一致，不让一个坏文件拖垮整次扫描）。
    pub async fn scan_bookmarks(&self) -> Result<Vec<ScratchpadBookmarkRow>, CoreError> {
        let response = self.get_full_response().await?;
        let mut rows = Vec::new();
        for entry in Self::flatten_entries_from_ref(&response.local_entries) {
            if entry.kind != ScratchpadEntryKind::File {
                continue;
            }
            let Ok(relative) = entry.path.strip_prefix(&self.scratchpad_dir) else {
                continue;
            };
            let relative_path = relative.to_string_lossy().replace('\\', "/");
            // 书签与草稿箱其他元数据同源：只读 `.RSmeta/scratchpad/meta/` 的集中 sidecar。
            let meta = file_meta::read_meta_at(&self.sidecar_path(&relative_path))
                .unwrap_or_default();
            for bookmark in &meta.bookmarks {
                rows.push(ScratchpadBookmarkRow {
                    relative_path: relative_path.clone(),
                    name: entry.name.clone(),
                    line: bookmark.line as u32,
                    label: bookmark.label.clone(),
                    scope: BookmarkScope::Scratchpad,
                });
            }
        }

        // ② 项目库里的普通文件书签。库打不开 / 读失败不影响草稿箱那一段（管理面降级为
        //    只列草稿箱），但原因要进日志，不能静默当"没有书签"。
        match engine::persistence::file_bookmark_store::FileBookmarkStore::open_project(
            &self.project_root,
        )
        .and_then(|store| store.list_all())
        {
            Ok(found) => {
                for (path_key, bookmarks) in found {
                    // 展示主文本用项目内相对路径：项目里 `q.sql` 可能不止一份，只写文件名分不清。
                    for bookmark in bookmarks {
                        rows.push(ScratchpadBookmarkRow {
                            relative_path: path_key.clone(),
                            name: path_key.clone(),
                            line: bookmark.line as u32,
                            label: bookmark.label.clone(),
                            scope: BookmarkScope::Project,
                        });
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, "草稿箱: 项目书签表读取失败，书签分组只列草稿箱");
            }
        }

        rows.sort_by(|a, b| {
            let rank = |scope: BookmarkScope| match scope {
                BookmarkScope::Scratchpad => 0u8,
                BookmarkScope::Project => 1u8,
            };
            rank(a.scope)
                .cmp(&rank(b.scope))
                .then(a.relative_path.cmp(&b.relative_path))
                .then(a.line.cmp(&b.line))
        });
        Ok(rows)
    }
    pub async fn get_analyzable_files(&self) -> Result<Vec<AnalyzableFile>, CoreError> {
        let response = self.get_full_response().await?;
        let flat = Self::flatten_entries_from_ref(&response.local_entries);
        let analyzable_extensions: std::collections::HashSet<&str> = [
            "csv", "tsv", "parquet", "json", "ndjson", "xlsx", "xls", "sqlite", "db", "duckdb",
        ]
        .iter()
        .cloned()
        .collect();

        let mut results = Vec::new();
        for entry in &flat {
            let ext = entry
                .path
                .extension()
                .map(|e| e.to_string_lossy().to_string())
                .unwrap_or(String::new())
                .to_lowercase();

            if !analyzable_extensions.contains(ext.as_str()) {
                continue;
            }

            let hint = duckdb_query_hint(&ext, &entry.name);

            if let Ok(rel_path) = entry.path.strip_prefix(&self.scratchpad_dir) {
                results.push(AnalyzableFile {
                    name: entry.name.clone(),
                    relative_path: rel_path.to_string_lossy().to_string(),
                    file_type: ext,
                    size_bytes: entry.size,
                    duckdb_query_hint: hint,
                });
            }
        }

        Ok(results)
    }
}
