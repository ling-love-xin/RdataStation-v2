//! Config: directory creation, config.json read-write.
//
//! Split out of `store.rs` (W5) - pure move, behavior unchanged.

use tokio::fs;

use crate::models::ScratchpadConfig;
use shared::error::{CoreError, StorageError};

use super::path_ops::*;
use super::*;

impl ScratchpadStore {
    pub async fn ensure_dir(&self) -> Result<(), CoreError> {
        fs::create_dir_all(&self.scratchpad_dir)
            .await
            .map_err(|e| io_err(&self.scratchpad_dir, "create_module_dir", e.to_string()))?;
        fs::create_dir_all(&self.meta_dir)
            .await
            .map_err(|e| io_err(&self.meta_dir, "create_meta_dir", e.to_string()))?;
        self.trash.ensure_dir().await?;
        Ok(())
    }
    pub async fn load_config(&self) -> Result<ScratchpadConfig, CoreError> {
        {
            let cache = self.config_cache.lock().await;
            if let Some(ref config) = *cache {
                return Ok(config.clone());
            }
        }

        let config = if !self.config_path.exists() {
            ScratchpadConfig::default()
        } else {
            let content = fs::read_to_string(&self.config_path).await.map_err(|e| {
                CoreError::storage(StorageError::io(
                    self.config_path.display().to_string(),
                    "read",
                    e.to_string(),
                ))
            })?;
            serde_json::from_str(&content).map_err(|e| {
                CoreError::storage(StorageError::Deserialization {
                    format: "JSON".to_string(),
                    data: content[..content.len().min(200)].to_string(),
                    reason: e.to_string(),
                })
            })?
        };

        {
            let mut cache = self.config_cache.lock().await;
            *cache = Some(config.clone());
        }
        Ok(config)
    }
    pub async fn save_config(&self, config: &ScratchpadConfig) -> Result<(), CoreError> {
        self.ensure_dir().await?;
        self.write_config_direct(config).await
    }
    /// 写 config 文件 + 更新缓存（**不**调 [`Self::ensure_dir`]，供 `ensure_dir` 内部路径
    /// 使用，避免递归）。调用方需保证 `.RSmeta/scratchpad/` 已存在。
    pub(super) async fn write_config_direct(
        &self,
        config: &ScratchpadConfig,
    ) -> Result<(), CoreError> {
        let json = serde_json::to_string_pretty(config).map_err(|e| {
            CoreError::storage(StorageError::Serialization {
                format: "JSON".to_string(),
                reason: e.to_string(),
            })
        })?;
        fs::write(&self.config_path, &json).await.map_err(|e| {
            CoreError::storage(StorageError::io(
                self.config_path.display().to_string(),
                "write",
                e.to_string(),
            ))
        })?;

        {
            let mut cache = self.config_cache.lock().await;
            *cache = Some(config.clone());
        }
        Ok(())
    }
}
