//! Entry-level writes: create / rename / move / recursive copy / read-write / metadata / reveal.
//
//! Split out of `store.rs` (W5) - pure move, behavior unchanged.

use std::path::Path;

use chrono::Utc;
use tokio::fs;

use crate::models::{
    ScratchpadEntry, ScratchpadEntryKind,
};
use shared::error::{CoreError, StorageError};


use super::*;
use super::path_ops::*;

impl ScratchpadStore {
    pub async fn create_entry(
        &self,
        name: &str,
        parent_path: Option<&str>,
        is_folder: bool,
    ) -> Result<ScratchpadEntry, CoreError> {
        self.ensure_dir().await?;
        self.validate_name(name)?;

        let base_dir = match parent_path {
            Some(p) if !p.is_empty() => {
                let parent = self.resolve_path(p)?;
                if !parent.is_dir() {
                    return Err(CoreError::storage(StorageError::io(
                        parent.display().to_string(),
                        "create",
                        "parent path is not a directory".to_string(),
                    )));
                }
                parent
            }
            _ => self.scratchpad_dir.clone(),
        };

        let target_path = base_dir.join(name);

        if target_path.exists() {
            return Err(CoreError::storage(StorageError::io(
                target_path.display().to_string(),
                "create",
                "entry already exists".to_string(),
            )));
        }

        if is_folder {
            fs::create_dir(&target_path).await.map_err(|e| {
                CoreError::storage(StorageError::io(
                    target_path.display().to_string(),
                    "create_dir",
                    e.to_string(),
                ))
            })?;
        } else {
            fs::write(&target_path, "").await.map_err(|e| {
                CoreError::storage(StorageError::io(
                    target_path.display().to_string(),
                    "create_file",
                    e.to_string(),
                ))
            })?;
        }

        Ok(ScratchpadEntry {
            name: name.to_string(),
            path: target_path,
            kind: if is_folder {
                ScratchpadEntryKind::Folder
            } else {
                ScratchpadEntryKind::File
            },
            size: 0,
            modified_at: Some(Utc::now().to_rfc3339()),
            children: if is_folder { Some(Vec::new()) } else { None },
        })
    }
    pub async fn delete_entry(&self, relative_path: &str) -> Result<(), CoreError> {
        let target_path = self.resolve_path(relative_path)?;
        self.trash
            .move_to_trash(&target_path, ORIGIN_SCRATCHPAD, relative_path)
            .await?;
        // 快照语义：源文件离开草稿箱 → 清理其 sidecar（回收站还原不恢复连接预选）。
        if target_path.is_file() {
            self.remove_sidecar(relative_path).await?;
        }
        Ok(())
    }
    pub async fn rename_entry(
        &self,
        relative_path: &str,
        new_name: &str,
    ) -> Result<ScratchpadEntry, CoreError> {
        let old_path = self.resolve_path(relative_path)?;
        self.validate_name(new_name)?;

        if !old_path.exists() {
            return Err(CoreError::storage(StorageError::io(
                old_path.display().to_string(),
                "rename",
                "source not found".to_string(),
            )));
        }

        let parent = old_path.parent().ok_or_else(|| {
            CoreError::storage(StorageError::io(
                old_path.display().to_string(),
                "rename",
                "invalid path: no parent directory",
            ))
        })?;
        let new_path = parent.join(new_name);

        if new_path.exists() {
            return Err(CoreError::storage(StorageError::io(
                new_path.display().to_string(),
                "rename",
                "target already exists".to_string(),
            )));
        }

        let is_dir = fs::metadata(&old_path)
            .await
            .map_err(|e| {
                CoreError::storage(StorageError::io(
                    old_path.display().to_string(),
                    "metadata",
                    e.to_string(),
                ))
            })?
            .is_dir();

        fs::rename(&old_path, &new_path).await.map_err(|e| {
            CoreError::storage(StorageError::io(
                old_path.display().to_string(),
                "rename",
                e.to_string(),
            ))
        })?;

        // sidecar 随文件迁移（仅文件；目录无 sidecar）。快照跟随文件走。
        if !is_dir {
            let old_sidecar = self.sidecar_path(relative_path);
            if let Ok(new_relative) = new_path.strip_prefix(&self.scratchpad_dir) {
                let new_rel = new_relative.to_string_lossy().to_string();
                let new_sidecar = self.sidecar_path(&new_rel);
                let old_disp = old_sidecar.clone();
                tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
                    if old_sidecar.exists() && !new_sidecar.exists() {
                        if let Some(parent) = new_sidecar.parent() {
                            std::fs::create_dir_all(parent)
                                .map_err(|e| io_err(parent, "create_sidecar_dir", e.to_string()))?;
                        }
                        std::fs::rename(&old_sidecar, &new_sidecar)
                            .map_err(|e| io_err(&old_sidecar, "rename_meta", e.to_string()))?;
                    }
                    Ok(())
                })
                .await
                .map_err(|e| io_err(&old_disp, "spawn_blocking", e.to_string()))??;
            }
        }

        Ok(ScratchpadEntry {
            name: new_name.to_string(),
            path: new_path,
            kind: if is_dir {
                ScratchpadEntryKind::Folder
            } else {
                ScratchpadEntryKind::File
            },
            size: 0,
            modified_at: Some(Utc::now().to_rfc3339()),
            children: if is_dir { Some(Vec::new()) } else { None },
        })
    }
    pub async fn read_file(&self, relative_path: &str) -> Result<String, CoreError> {
        let file_path = self.resolve_path(relative_path)?;

        fs::read_to_string(&file_path).await.map_err(|e| {
            CoreError::storage(StorageError::io(
                file_path.display().to_string(),
                "read",
                e.to_string(),
            ))
        })
    }
    /// 判断相对路径是否为目录（不存在则报错）。
    pub async fn is_directory(&self, relative_path: &str) -> Result<bool, CoreError> {
        let path = self.resolve_path(relative_path)?;
        let metadata = fs::metadata(&path)
            .await
            .map_err(|e| io_err(&path, "metadata", e.to_string()))?;
        Ok(metadata.is_dir())
    }
    pub async fn check_file_size(&self, relative_path: &str) -> Result<u64, CoreError> {
        let file_path = self.resolve_path(relative_path)?;
        let metadata = fs::metadata(&file_path).await.map_err(|e| {
            CoreError::storage(StorageError::io(
                file_path.display().to_string(),
                "metadata",
                e.to_string(),
            ))
        })?;
        Ok(metadata.len())
    }
    pub async fn get_entry_metadata(
        &self,
        relative_path: &str,
    ) -> Result<Option<ScratchpadEntry>, CoreError> {
        let file_path = self.resolve_path_maybe_missing(relative_path)?;
        if !file_path.exists() {
            return Ok(None);
        }

        let metadata = fs::metadata(&file_path).await.map_err(|e| {
            CoreError::storage(StorageError::io(
                file_path.display().to_string(),
                "metadata",
                e.to_string(),
            ))
        })?;

        let name = file_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .ok_or_else(|| {
                CoreError::storage(StorageError::io(
                    file_path.display().to_string(),
                    "metadata",
                    "invalid file path: no file name component",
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

        let kind = if metadata.is_dir() {
            ScratchpadEntryKind::Folder
        } else {
            ScratchpadEntryKind::File
        };

        let size = if metadata.is_file() {
            metadata.len()
        } else {
            0
        };

        Ok(Some(ScratchpadEntry {
            name,
            path: file_path,
            kind: kind.clone(),
            size,
            modified_at,
            children: if matches!(kind, ScratchpadEntryKind::Folder) {
                Some(Vec::new())
            } else {
                None
            },
        }))
    }
    /// 用系统默认应用打开条目（`opener::open`：SQL → 本机编辑器、MD → 默认阅读器）。
    ///
    /// 名字里的 explorer 是历史遗留（行为是 open，不是文件管理器定位）；定位请用
    /// [`Self::reveal_in_file_manager`]。
    pub async fn open_in_system_explorer(&self, path_to_open: &Path) -> Result<(), CoreError> {
        opener::open(path_to_open).map_err(|e| {
            CoreError::storage(StorageError::io(
                path_to_open.display().to_string(),
                "open_explorer",
                e.to_string(),
            ))
        })
    }
    /// 在系统文件管理器中**定位**条目（与 `open` 语义分离：不改文件、只把资源管理器
    /// 打开到该文件所在目录并选中它）。
    ///
    /// Windows 用 `explorer /select,<path>`；其他平台退化到“打开父目录”。
    pub async fn reveal_in_file_manager(&self, path_to_open: &Path) -> Result<(), CoreError> {
        #[cfg(target_os = "windows")]
        {
            use std::process::Command;
            let arg = format!("/select,{}", path_to_open.display());
            Command::new("explorer.exe")
                .arg(&arg)
                .spawn()
                .map(|_| ())
                .map_err(|e| {
                    CoreError::storage(StorageError::io(
                        path_to_open.display().to_string(),
                        "reveal_explorer",
                        e.to_string(),
                    ))
                })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let parent = path_to_open.parent().unwrap_or(path_to_open);
            opener::open(parent).map_err(|e| {
                CoreError::storage(StorageError::io(
                    path_to_open.display().to_string(),
                    "reveal_explorer",
                    e.to_string(),
                ))
            })
        }
    }
    pub async fn save_file(&self, relative_path: &str, content: &str) -> Result<(), CoreError> {
        let file_path = self.resolve_path(relative_path)?;

        let tmp_ext = file_path
            .extension()
            .map(|e| e.to_string_lossy().to_string())
            .unwrap_or_else(|| String::from("tmp"));
        let tmp_path = file_path.with_extension(format!("{}.tmp", tmp_ext));

        fs::write(&tmp_path, content).await.map_err(|e| {
            CoreError::storage(StorageError::io(
                tmp_path.display().to_string(),
                "write_tmp",
                e.to_string(),
            ))
        })?;

        fs::rename(&tmp_path, &file_path).await.map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            CoreError::storage(StorageError::io(
                file_path.display().to_string(),
                "rename_tmp",
                e.to_string(),
            ))
        })
    }
    pub async fn move_entry(
        &self,
        from_relative_path: &str,
        to_parent_path: &str,
    ) -> Result<ScratchpadEntry, CoreError> {
        let source_path = self.resolve_path(from_relative_path)?;
        let dest_parent = if to_parent_path.is_empty() {
            self.scratchpad_dir.clone()
        } else {
            let parent = self.resolve_path(to_parent_path)?;
            if !parent.is_dir() {
                return Err(CoreError::storage(StorageError::io(
                    parent.display().to_string(),
                    "move",
                    "destination parent is not a directory".to_string(),
                )));
            }
            parent
        };

        if !source_path.exists() {
            return Err(CoreError::storage(StorageError::io(
                source_path.display().to_string(),
                "move",
                "source not found".to_string(),
            )));
        }

        let source_name = source_path
            .file_name()
            .ok_or_else(|| {
                CoreError::storage(StorageError::io(
                    source_path.display().to_string(),
                    "move",
                    "invalid source path: no file name",
                ))
            })?
            .to_string_lossy()
            .to_string();

        let dest_path = dest_parent.join(&source_name);

        if dest_path == source_path {
            return Err(CoreError::storage(StorageError::io(
                source_path.display().to_string(),
                "move",
                "source and destination are the same".to_string(),
            )));
        }

        if dest_path.exists() {
            return Err(CoreError::storage(StorageError::io(
                dest_path.display().to_string(),
                "move",
                "destination already exists".to_string(),
            )));
        }

        let is_dir = fs::metadata(&source_path)
            .await
            .map_err(|e| {
                CoreError::storage(StorageError::io(
                    source_path.display().to_string(),
                    "metadata",
                    e.to_string(),
                ))
            })?
            .is_dir();

        fs::rename(&source_path, &dest_path).await.map_err(|e| {
            CoreError::storage(StorageError::io(
                source_path.display().to_string(),
                "move",
                e.to_string(),
            ))
        })?;

        // sidecar 随文件迁移（仅文件；目录无 sidecar）。快照跟随文件走。
        if !is_dir {
            let old_sidecar = self.sidecar_path(from_relative_path);
            if let Ok(new_relative) = dest_path.strip_prefix(&self.scratchpad_dir) {
                let new_rel = new_relative.to_string_lossy().to_string();
                let new_sidecar = self.sidecar_path(&new_rel);
                let old_disp = old_sidecar.clone();
                tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
                    if old_sidecar.exists() && !new_sidecar.exists() {
                        if let Some(parent) = new_sidecar.parent() {
                            std::fs::create_dir_all(parent)
                                .map_err(|e| io_err(parent, "create_sidecar_dir", e.to_string()))?;
                        }
                        std::fs::rename(&old_sidecar, &new_sidecar)
                            .map_err(|e| io_err(&old_sidecar, "move_meta", e.to_string()))?;
                    }
                    Ok(())
                })
                .await
                .map_err(|e| io_err(&old_disp, "spawn_blocking", e.to_string()))??;
            }
        }

        Ok(ScratchpadEntry {
            name: source_name,
            path: dest_path,
            kind: if is_dir {
                ScratchpadEntryKind::Folder
            } else {
                ScratchpadEntryKind::File
            },
            size: 0,
            modified_at: Some(Utc::now().to_rfc3339()),
            children: if is_dir { Some(Vec::new()) } else { None },
        })
    }
    /// 复制条目（文件或文件夹，文件夹递归）到目标目录。
    ///
    /// - 命名：**同目录**复制用 `name_copy` / `name_copy_1` …（原名必然撞源文件）；
    ///   **跨目录**复制先按原名落，撞名才退回 `name_copy` / `name_copy_1` …
    ///   （2026-12-10 修：之前一律加 `_copy`，与资源管理器 / VSCode 语义不符）；
    /// - `target_parent` 为空串表示模块根；
    /// - 拒绝把文件夹复制到自身或其子树内（否则递归无界）。
    pub async fn copy_entry(
        &self,
        relative_path: &str,
        target_parent: &str,
    ) -> Result<ScratchpadEntry, CoreError> {
        let source_path = self.resolve_path(relative_path)?;
        let source_name = source_path
            .file_name()
            .ok_or_else(|| {
                CoreError::storage(StorageError::io(
                    source_path.display().to_string(),
                    "copy",
                    "invalid source path: no file name",
                ))
            })?
            .to_string_lossy()
            .to_string();
        let is_dir = fs::metadata(&source_path)
            .await
            .map_err(|e| {
                CoreError::storage(StorageError::io(
                    source_path.display().to_string(),
                    "metadata",
                    e.to_string(),
                ))
            })?
            .is_dir();
        let parent = if target_parent.is_empty() {
            None
        } else {
            Some(target_parent)
        };
        // 目标目录的绝对路径：同目录 / 跨目录判定与目录自嵌套检查共用一次解析。
        let dest_parent_path = match parent {
            Some(p) => self.resolve_path(p)?,
            None => self.scratchpad_dir.clone(),
        };
        // 「复制到别的目录」应当保留原名（资源管理器 / VSCode 语义）；只有**同目录**
        // 复制才需要 `_copy` 后缀——同目录原名必然撞上源文件本身。
        // 之前一律加 `_copy`，导致 `notes/1.sql` 复制到根目录变成 `1_copy.sql`。
        let same_dir = source_path
            .parent()
            .map(|parent_dir| parent_dir == dest_parent_path.as_path())
            .unwrap_or(false);
        if is_dir && (dest_parent_path == source_path || dest_parent_path.starts_with(&source_path)) {
            return Err(CoreError::storage(StorageError::io(
                relative_path.to_string(),
                "copy",
                "cannot copy a folder into itself",
            )));
        }

        let (stem, ext) = split_name_ext(&source_name);
        let mut last_error: Option<CoreError> = None;
        for i in 0..MAX_COPY_ATTEMPTS {
            // 同目录：`name_copy` → `name_copy_1` …；跨目录：原名 → `name_copy` → `name_copy_1` …
            let candidate = if same_dir {
                if i == 0 {
                    format!("{stem}_copy{ext}")
                } else {
                    format!("{stem}_copy_{i}{ext}")
                }
            } else if i == 0 {
                source_name.clone()
            } else if i == 1 {
                format!("{stem}_copy{ext}")
            } else {
                format!("{stem}_copy_{}{ext}", i - 1)
            };
            match self.create_entry(&candidate, parent, is_dir).await {
                Ok(entry) => {
                    let dest_rel = join_relative(target_parent, &candidate);
                    if is_dir {
                        Box::pin(self.copy_dir_contents(&source_path, &dest_rel)).await?;
                    } else {
                        let dest_path = self.resolve_path(&dest_rel)?;
                        // 二进制安全：直接拷字节，不做 UTF-8 解码。
                        fs::copy(&source_path, &dest_path).await.map_err(|e| {
                            CoreError::storage(StorageError::io(
                                source_path.display().to_string(),
                                "copy",
                                e.to_string(),
                            ))
                        })?;
                    }
                    return Ok(entry);
                }
                Err(e) => last_error = Some(e),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            CoreError::storage(StorageError::io(
                source_path.display().to_string(),
                "copy",
                "too many name collisions",
            ))
        }))
    }
    /// 递归复制目录内容（**不限深度**——以前卡 4 层，第 5 层起静默不复制＝丢数据）。
    pub(super) async fn copy_dir_contents(
        &self,
        source_dir: &Path,
        dest_relative: &str,
    ) -> Result<(), CoreError> {
        let children = self.scan_dir_tree(source_dir, 0, 0).await?;
        for child in children {
            let name = child.name.clone();
            let is_dir = child.kind == ScratchpadEntryKind::Folder;
            self.create_entry(&name, Some(dest_relative), is_dir)
                .await?;
            let child_dest = join_relative(dest_relative, &name);
            if is_dir {
                Box::pin(self.copy_dir_contents(&child.path, &child_dest)).await?;
            } else {
                let dest_path = self.resolve_path(&child_dest)?;
                fs::copy(&child.path, &dest_path).await.map_err(|e| {
                    CoreError::storage(StorageError::io(
                        child.path.display().to_string(),
                        "copy",
                        e.to_string(),
                    ))
                })?;
            }
        }
        Ok(())
    }
}

pub(super) fn duckdb_query_hint(ext: &str, name: &str) -> String {
    let escaped = name.replace('\'', "''");
    match ext {
        "csv" => format!("SELECT * FROM read_csv_auto('{}');", escaped),
        "tsv" => format!("SELECT * FROM read_csv_auto('{}', delim='\\t');", escaped),
        "parquet" => format!("SELECT * FROM read_parquet('{}');", escaped),
        "json" | "ndjson" => format!("SELECT * FROM read_json_auto('{}');", escaped),
        "xlsx" | "xls" => format!("SELECT * FROM st_read('{}');", escaped),
        "sqlite" | "db" => format!("ATTACH '{}' AS sqlite_db (TYPE sqlite);", escaped),
        "duckdb" => format!("ATTACH '{}' AS duckdb_db;", escaped),
        _ => format!("-- Unsupported type: {}", ext),
    }
}
