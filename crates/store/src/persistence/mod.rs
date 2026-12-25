//! 持久化存储模块
//!
//! 负责系统数据的持久化存储，包括：
//! - 最近使用的数据库连接信息
//! - SQL 执行历史记录（`sql_history_store`：全局库 / 项目库按连接归属分账）
//! - 项目级数据（SQLite + DuckDB）
//!
//! ## SQL 安全性保障
//! 本模块所有 SQL 查询遵循以下安全模式：
//! - 系统内部查询（migration/schema）: 使用 PRAGMA / 参数化 DDL，无用户输入
//! - 运行时查询（log_store/sql_history_store）: 参数通过 rusqlite `?N` 占位符绑定，禁止拼接
//! - 标识符拼接（global_db repair）：使用 `quote_identifier()` 安全包裹
//! - 全文搜索（metadata_cache）：FTS5 MATCH 模式通过参数绑定传递
//!
//! 所有 IO 错误都在此模块转换为 CoreError，确保上下文不丢失。

pub mod analysis_file_sources;
pub mod analysis_sources;
pub mod analysis_table_sources;
pub mod attach_sources;
pub mod auth_store;
pub mod cache_version_migration;
pub mod connection_draft_store;
pub mod connection_org_store;
pub mod connection_store;
pub mod credential_vault;
pub mod credentials;
pub mod driver_catalog;
pub mod driver_operation_store;
pub mod driver_store;
pub mod env_store;
pub mod extension_store;
pub mod file_bookmark_store;
pub mod global_db;
pub mod global_paths;
pub mod global_registry;
pub mod history_store;
pub mod id_prefix;
pub mod legacy_import;
pub mod log_store;
pub mod metadata_cache;
pub mod metadata_cache_index;
pub mod metadata_cache_pool;
pub mod metadata_identity;
pub mod metadata_identity_registry;
pub mod mount_state;
pub mod navigator_state;
pub mod network_store;
pub mod network_two_layer;
pub mod plugin_driver_store;
pub mod plugin_store;
pub mod project_audit;
pub mod project_connection_store;
pub mod project_db;
pub mod project_migrate;
pub mod project_store;
pub mod script_env_store;
pub mod sql_history_store;
pub mod sql_template_store;
pub mod trash;
pub mod vault_switch;
pub mod workbench_context_store;

/// 插件存储的 manager 级集成测试（真实 SQLite + DuckDB 临时库）。
/// 2026-10-16 才注册：该文件此前从未被编译，字段与构造函数签名都已过时。
#[cfg(test)]
mod plugin_store_tests;

pub use cache_version_migration::{CURRENT_CACHE_VERSION, CacheVersionManager};
pub use connection_draft_store::{ConnectionDraftRow, ConnectionDraftStore};
pub use connection_org_store::{
    ConnectionGroup, ConnectionOrgStore, MEMBER_ORDER_UNSET, UNGROUPED_SCOPE,
};
pub use file_bookmark_store::{BookmarkRow, FileBookmarkStore, FileBookmarks};
pub use global_db::{GlobalDatabaseManager, GlobalPooledConnection, GlobalSqlitePool};
// 全局数据库管理器注册表（单例）：自 engine `migration::global_init` 下沉，
// 启动编排（依赖驱动声明同步）与日志落库两侧共用。
pub use global_registry::{get_global_db_manager, install_global_db_manager};
// 全局数据库路径助手：自 engine `migration::global_init` 下沉，
// store 各 store 与 engine 启动编排两侧共用（engine 经薄壳重导出保持路径）。
pub use global_paths::{
    get_global_data_dir, get_global_db_path, get_secrets_dir, get_system_dir,
};
pub use metadata_cache::{
    ChunkResult, ConnectionType, FtsSearchResult, IndexEntry, IndexSearchHit, MetadataCacheManager,
    MetadataCacheOps, NameMatchMode, SchemaObjectCounts, TriggerInfo,
};
pub use metadata_cache_index::{
    CacheDomain, CacheIndexEntry, CacheScope, OrphanCacheEntry, cleanup_orphan_cache_files,
    list as list_cache_index, list_orphan_cache_entries, orphans as orphans_cache_index,
    prune_orphans as prune_cache_index_orphans, record as record_cache_index,
    release as release_cache_index,
};
pub use metadata_cache_pool::{MetadataCachePool, PooledMetadataConnection};
pub use metadata_identity::{
    ConnectionIdentity, NetworkAuthority, cache_file_name, identity_from_url,
};
pub use metadata_identity_registry::{
    identity_canonical, identity_fingerprint, register_identity, registered_identity_count,
    unregister_identity,
};
pub use navigator_state::{NavState, NavigatorStateStore, PANEL_STATE_CONN_ID};
pub use project_db::{ProjectDatabaseManager, ProjectDuckdbConnection, ProjectSqlitePool};
pub use script_env_store::{ScriptEnvRow, ScriptEnvStore};
pub use sql_history_store::{
    GLOBAL_HISTORY_LIMIT, HistoryRow, HistoryScope, PROJECT_HISTORY_LIMIT, SqlHistoryStore,
};
pub use sql_template_store::{SqlTemplate, SqlTemplateStore};
pub use workbench_context_store::{EditorContext, WorkbenchContextStore, WorkbenchLayout};

pub use driver_catalog::{DriverMeta, load as load_driver_catalog};
pub use log_store::LogStore;
pub use trash::{ProjectTrash, TrashEntry, TrashKind, TrashManifest, TrashRestoreOutcome};

use shared::error::{CoreError, StorageError};
use std::path::Path;

/// 将 IO 错误转换为 CoreError（显式转换，保留完整上下文）
///
/// # Arguments
///
/// * `err` - IO 错误
/// * `path` - 操作路径
/// * `operation` - 操作描述（如 "read", "write", "create"）
///
/// # Returns
///
/// 返回包含完整上下文的 CoreError
pub fn io_to_core_error(err: std::io::Error, path: &Path, operation: &str) -> CoreError {
    CoreError::storage(StorageError::io(
        path.display().to_string(),
        operation.to_string(),
        err.to_string(),
    ))
}

/// 将序列化错误转换为 CoreError
pub fn serialize_to_core_error(format: &str, reason: &str) -> CoreError {
    CoreError::storage(StorageError::Serialization {
        format: format.to_string(),
        reason: reason.to_string(),
    })
}

/// 将反序列化错误转换为 CoreError
pub fn deserialize_to_core_error(format: &str, data: &str, reason: &str) -> CoreError {
    CoreError::storage(StorageError::Deserialization {
        format: format.to_string(),
        data: data.to_string(),
        reason: reason.to_string(),
    })
}

/// 将持久化错误转换为 CoreError
pub fn persistence_to_core_error(store: &str, operation: &str, reason: &str) -> CoreError {
    CoreError::storage(StorageError::Persistence {
        store: store.to_string(),
        operation: operation.to_string(),
        reason: reason.to_string(),
    })
}
