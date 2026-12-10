//! External references and import: add/remove/update/rename, status, file and dir import.
//
//! Split out of `store.rs` (W5) - pure move, behavior unchanged.

use std::path::{Path, PathBuf};

use chrono::Utc;
use tokio::fs;

use crate::models::{
    ExternalReference,
    ExternalReferenceStatus,
    ScratchpadEntry, ScratchpadEntryKind,
};
use shared::error::{CoreError, StorageError};


use super::*;
use super::path_ops::*;

impl ScratchpadStore {
    pub async fn import_external_file(&self, source: &Path) -> Result<ScratchpadEntry, CoreError> {
        self.import_external_entry(source, "").await
    }
    /// 把一个**外部**条目（文件或目录）复制进草稿箱的 `target_parent`（空串 = 模块根）。
    ///
    /// 与 `import_external_file` 的差别只有三点（2026-12-10 追加，W7 双向互通）：
    /// 1. 目录也认：先建同名目录，再递归复制内容（复用 `copy_dir_contents` 的同一套
    ///    `.RSmeta` / 点文件过滤，不会把外部仓库的 `.git` 带进来）；
    /// 2. 落点可指定：从系统剪贴板粘贴时尊重「选中目录 → 粘进该目录」的既有落点口径；
    /// 3. 撞名沿用导入链原本的 `unique_path`（`x_1.csv`），与「复制」的 `_copy` 后缀
    ///    保持两条独立规则——统一改名规则仍在 backlog §9.2 待拍板。
    pub async fn import_external_entry(
        &self,
        source: &Path,
        target_parent: &str,
    ) -> Result<ScratchpadEntry, CoreError> {
        self.ensure_dir().await?;

        if !source.exists() {
            return Err(CoreError::storage(StorageError::io(
                source.display().to_string(),
                "import",
                "source not found".to_string(),
            )));
        }

        let file_name = source
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .ok_or_else(|| {
                CoreError::storage(StorageError::io(
                    source.display().to_string(),
                    "import",
                    "invalid source path: no file name",
                ))
            })?;

        let base_dir = if target_parent.is_empty() {
            self.scratchpad_dir.clone()
        } else {
            let parent = self.resolve_path(target_parent)?;
            if !parent.is_dir() {
                return Err(CoreError::storage(StorageError::io(
                    parent.display().to_string(),
                    "import",
                    "target path is not a directory".to_string(),
                )));
            }
            parent
        };

        if !source.is_dir() {
            let dest = unique_path(base_dir.join(&file_name));
            fs::copy(source, &dest).await.map_err(|e| {
                CoreError::storage(StorageError::io(
                    source.display().to_string(),
                    "copy",
                    e.to_string(),
                ))
            })?;

            let size = fs::metadata(&dest)
                .await
                .map_err(|e| {
                    CoreError::storage(StorageError::io(
                        dest.display().to_string(),
                        "metadata",
                        e.to_string(),
                    ))
                })?
                .len();

            return Ok(ScratchpadEntry {
                name: dest
                    .file_name()
                    .ok_or_else(|| {
                        CoreError::storage(StorageError::io(
                            dest.display().to_string(),
                            "import",
                            "invalid dest path: no file name",
                        ))
                    })?
                    .to_string_lossy()
                    .to_string(),
                path: dest,
                kind: ScratchpadEntryKind::File,
                size,
                modified_at: Some(Utc::now().to_rfc3339()),
                children: None,
            });
        }

        // 目录：先占住（可能被 `unique_path` 改名后的）目录名，再递归灌内容。
        let dest = unique_path(base_dir.join(&file_name));
        let dest_name = dest
            .file_name()
            .ok_or_else(|| {
                CoreError::storage(StorageError::io(
                    dest.display().to_string(),
                    "import",
                    "invalid dest path: no file name",
                ))
            })?
            .to_string_lossy()
            .to_string();
        let parent_arg = if target_parent.is_empty() {
            None
        } else {
            Some(target_parent)
        };
        let entry = self.create_entry(&dest_name, parent_arg, true).await?;
        let dest_relative = join_relative(target_parent, &dest_name);
        self.copy_dir_contents(source, &dest_relative).await?;
        Ok(entry)
    }
    pub async fn add_external_reference(
        &self,
        alias: String,
        path: PathBuf,
    ) -> Result<ExternalReference, CoreError> {
        let mut config = self.load_config().await?;

        if config.external_references.iter().any(|r| r.alias == alias) {
            return Err(CoreError::storage(StorageError::persistence(
                "scratchpad_config",
                "add_reference",
                format!("alias '{}' already exists", alias),
            )));
        }

        let reference = ExternalReference {
            alias,
            path,
            created_at: Utc::now(),
        };

        config.external_references.push(reference.clone());
        self.save_config(&config).await?;

        Ok(reference)
    }
    pub async fn remove_external_reference(&self, alias: &str) -> Result<(), CoreError> {
        let mut config = self.load_config().await?;

        let len_before = config.external_references.len();
        config.external_references.retain(|r| r.alias != alias);

        if config.external_references.len() == len_before {
            return Err(CoreError::storage(StorageError::persistence(
                "scratchpad_config",
                "remove_reference",
                format!("alias '{}' not found", alias),
            )));
        }

        self.save_config(&config).await?;
        Ok(())
    }
    /// 重命名外部引用别名（仅改别名，路径不变）。
    pub async fn rename_external_reference(
        &self,
        old_alias: &str,
        new_alias: &str,
    ) -> Result<(), CoreError> {
        let new_alias = new_alias.trim();
        if new_alias.is_empty()
            || new_alias.contains('/')
            || new_alias.contains('\\')
            || new_alias.contains("..")
        {
            return Err(CoreError::storage(StorageError::persistence(
                "scratchpad_config",
                "rename_reference",
                format!("invalid alias: '{new_alias}'"),
            )));
        }

        let mut config = self.load_config().await?;
        if config
            .external_references
            .iter()
            .any(|r| r.alias == new_alias)
        {
            return Err(CoreError::storage(StorageError::persistence(
                "scratchpad_config",
                "rename_reference",
                format!("alias '{new_alias}' already exists"),
            )));
        }

        let mut found = false;
        for reference in config.external_references.iter_mut() {
            if reference.alias == old_alias {
                reference.alias = new_alias.to_string();
                found = true;
                break;
            }
        }
        if !found {
            return Err(CoreError::storage(StorageError::persistence(
                "scratchpad_config",
                "rename_reference",
                format!("alias '{old_alias}' not found"),
            )));
        }

        self.save_config(&config).await
    }
    /// 重新定位外部引用（仅改路径，别名与创建时间不变）。
    ///
    /// 源文件被移动/重命名后用它恢复链接（与新增引用一样不校验路径是否存在，
    /// 可用性仍由 `external_reference_status` 探测）。
    pub async fn update_external_reference_path(
        &self,
        alias: &str,
        new_path: PathBuf,
    ) -> Result<(), CoreError> {
        let mut config = self.load_config().await?;
        let mut found = false;
        for reference in config.external_references.iter_mut() {
            if reference.alias == alias {
                reference.path = new_path.clone();
                found = true;
                break;
            }
        }
        if !found {
            return Err(CoreError::storage(StorageError::persistence(
                "scratchpad_config",
                "relink_reference",
                format!("alias '{alias}' not found"),
            )));
        }
        self.save_config(&config).await
    }
    /// 外部引用可用性（加载时探测路径是否存在；失效项供 UI 置灰并允许重新定位）。
    pub async fn external_reference_status(
        &self,
    ) -> Result<Vec<ExternalReferenceStatus>, CoreError> {
        let config = self.load_config().await?;
        Ok(config
            .external_references
            .into_iter()
            .map(|r| ExternalReferenceStatus {
                exists: r.path.exists(),
                is_dir: r.path.is_dir(),
                alias: r.alias,
                path: r.path,
            })
            .collect())
    }

    // ===== per-file sidecar 元信息（第③步：连接元信息迁移到 rds-file-meta sidecar）=====
}
