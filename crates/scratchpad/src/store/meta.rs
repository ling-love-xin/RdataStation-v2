//! File metadata: per-file sidecar read-write, binding, last-run recall.
//
//! Split out of `store.rs` (W5) - pure move, behavior unchanged.

use chrono::Utc;

use crate::models::FileMeta;
use shared::error::CoreError;

use super::path_ops::*;
use super::*;

impl ScratchpadStore {
    /// 读单个草稿的 sidecar（无记录返回 `None`）。同步 IO 走 `spawn_blocking`，不阻塞事件线程。
    pub(super) async fn read_sidecar(
        &self,
        relative_path: &str,
    ) -> Result<Option<FileMeta>, CoreError> {
        let sidecar = self.sidecar_path(relative_path);
        tokio::task::spawn_blocking(move || -> Result<Option<FileMeta>, CoreError> {
            if !sidecar.exists() {
                return Ok(None);
            }
            let fm = file_meta::read_meta_at(&sidecar)
                .map_err(|e| io_err(&sidecar, "read_meta", e.to_string()))?;
            Ok(Some(FileMeta::from_file_meta(&fm)))
        })
        .await
        .map_err(|e| {
            io_err(
                &self.sidecar_path(relative_path),
                "spawn_blocking",
                e.to_string(),
            )
        })?
    }
    /// read-modify-write：读全量 sidecar（无则默认）→ `f` 只改调用方关心的字段 → 写回。
    ///
    /// 保留 sidecar 里其他模块的字段（书签 / 折叠等）。`f` 在 `spawn_blocking` 内执行，
    /// 必须 `Send + 'static`（捕获调用方的数据）。
    pub(super) async fn update_sidecar(
        &self,
        relative_path: &str,
        f: impl FnOnce(&mut file_meta::FileMeta) + Send + 'static,
    ) -> Result<(), CoreError> {
        let sidecar = self.sidecar_path(relative_path);
        tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
            let mut fm = file_meta::read_meta_at(&sidecar)
                .map_err(|e| io_err(&sidecar, "read_meta", e.to_string()))?;
            f(&mut fm);
            file_meta::write_meta_at(&sidecar, &fm)
                .map_err(|e| io_err(&sidecar, "write_meta", e.to_string()))?;
            Ok(())
        })
        .await
        .map_err(|e| {
            io_err(
                &self.sidecar_path(relative_path),
                "spawn_blocking",
                e.to_string(),
            )
        })?
    }
    /// 删除某文件的 sidecar（快照语义：源文件离开草稿箱时清理；回收站还原不恢复连接预选）。
    pub(super) async fn remove_sidecar(&self, relative_path: &str) -> Result<(), CoreError> {
        let sidecar = self.sidecar_path(relative_path);
        tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
            if sidecar.exists() {
                std::fs::remove_file(&sidecar)
                    .map_err(|e| io_err(&sidecar, "remove_meta", e.to_string()))?;
            }
            Ok(())
        })
        .await
        .map_err(|e| {
            io_err(
                &self.sidecar_path(relative_path),
                "spawn_blocking",
                e.to_string(),
            )
        })?
    }
    /// 绑定文件使用的数据源（仅存连接 ID，不落凭据）。
    pub async fn bind_connections(
        &self,
        relative_path: &str,
        connections: Vec<String>,
    ) -> Result<(), CoreError> {
        self.update_sidecar(relative_path, move |fm| {
            let mut meta = FileMeta::from_file_meta(fm);
            meta.bound_connections = connections;
            meta.apply_to(fm);
        })
        .await
    }
    pub async fn update_file_meta(
        &self,
        relative_path: &str,
        connection_id: Option<String>,
    ) -> Result<(), CoreError> {
        self.update_sidecar(relative_path, move |fm| {
            let mut meta = FileMeta::from_file_meta(fm);
            if let Some(cid) = connection_id {
                meta.last_connection_id = Some(cid);
            }
            meta.last_executed_at = Some(Utc::now());
            meta.apply_to(fm);
        })
        .await
    }
    /// 读取单个草稿的元数据（连接绑定 / 最近执行）——打开草稿预选连接的读侧。
    ///
    /// 无记录时返回默认值（空绑定、无最近执行）：调用方只需问「该用哪个连接」，
    /// 不需要区分「没有记录」与「记录为空」。
    pub async fn file_meta(&self, relative_path: &str) -> Result<FileMeta, CoreError> {
        Ok(self.read_sidecar(relative_path).await?.unwrap_or_default())
    }
}
