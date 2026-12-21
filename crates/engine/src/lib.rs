//! RdataStation v2 引擎 crate（engine）
//!
//! 承载 M2 双引擎基础设施与统一数据访问层。
//!
//! ## 迁移进度
//! - ✅ Round 1：DuckDB 分析引擎（`duckdb`，自 v1 `core/duckdb`）
//! - ✅ Round 2：驱动层（`driver`，自 v1 `core/driver` 全量）+ 多级缓存（`cache`）
//!   + 连接管理（`connection_manager`）
//! - ✅ Round 5：元数据持久化（`persistence`，自 v1 `core/persistence`，不含 analytics_resource_store）
//!   + 日志（`logging`）+ 迁移（`migration` + `migrations/` SQL 资源）
//! - ✅ Round 6：SQL 语言服务（`sql` + `script`）抽为 rds-sql；persistence/migration/logging
//!   抽为 rds-store；驱动层抽为 rds-driver——本 crate 对六个子模块保留命名空间薄壳，
//!   外部 `engine::…` 路径零改动（详见 `docs/architecture/layout/crate-slimming-engine.md`）
//!
//! 依赖方向：engine → rds-shared / rds-sql / rds-store / rds-driver / rds-paths / rds-connection；
//! Feature crates → engine；engine 不得依赖 Feature。

pub mod analysis;
pub mod cache;
pub mod connection_manager;
pub mod csv;
pub mod driver;
pub mod duckdb;
pub mod logging;
pub mod migration;
pub mod persistence;
pub mod refs;
pub mod script;
pub mod services;
pub mod session;
pub mod sql;

// 重新导出常用错误类型（与 v1 core/mod.rs 一致）
pub use shared::error::{
    CommonError, ConnectionError, CoreError, CoreResult, DatabaseError, ErrorCategory,
    StorageError, TransactionState, common_err, conn_err, invalid_arg, not_supported, query_err,
    storage_err, timeout,
};

// 重新导出驱动层
pub use driver::{
    AutoDriverRegistrar, DataSourceMeta, Database, DbPool, DriverConnectionConfig,
    DriverDescriptor, DriverFactory, DriverRegistry, DriverResolution, DynDatabase, PoolStatus,
    SchemaObjectKind, Transaction,
};

// 重新导出驱动注册表函数
pub use driver::registry::{get_all_drivers, get_driver};

// 取数事实类型：`SqlExecuteResult.applied` 的判读要用（洞察取数的「预算停 / 到底」
// 分流就看 `StopReason` 与 `Exhausted`，不让消费方自己去猜 truncated 的语义）
pub use driver::fetch::{Applied, Exhausted, StopReason};

// 重新导出数据源路由层（`RoutedDatabase` 带「实际命中的驱动」，A7）
pub use driver::router::{DataSourceRouter, RoutedDatabase};

// 重新导出连接管理层
pub use connection_manager::{
    ConnId, ConnectionInfo, ConnectionManager, ConnectionType, get_connection_manager,
};

// 重新导出缓存层
pub use cache::{
    CacheConfig, CacheEntry, CacheLevel, CacheManager, CacheManagerStats, CachePolicy, CacheStats,
    LruCache, MetadataCache, MetadataCacheConfig, MetadataCacheKey, MetadataCacheValue,
};

// 重新导出结构对象引用（跨模块寻址的唯一类型）
pub use refs::{ObjectKind, ObjectRef};

// 重新导出日志模块
pub use logging::{
    config::LogConfig,
    flush_logs, init_app_logging,
    record::{LogLevel, LogLevelCounts, LogPage, LogQuery, LogRecord, LogStats, TargetStat},
    reload_log_level,
};

// 重新导出 SQL 服务（查询执行链）
pub use services::sql_service::{SqlExecuteOptions, SqlService};
pub use sql::{
    AlterOperation, ColumnDefInfo, DdlInfo, HighlightSpan, SqlDialect, SqlEngine, SqlStatement,
    SqlStatementType, TokenClass, highlight_spans, split_statements,
};

// 重新导出连接探测（测试连接）
pub use services::connection_probe::{test_connection, test_connection_result};

// 重新导出 DuckDB 分析引擎模块
pub use duckdb::{
    DataFormat, DuckDBExecutor, DuckDBManager, DuckDBResult, ExplainAnalyzer, ExportConfig,
    FTSManager, ImportConfig, ImportExportManager, PlanNode, PluginConnection,
    PluginManager, PluginPermissionLevel, SourceScanFacts, TempTableConfig, TempTableManager,
    TempTableSource, file_reader_function, is_federated_operator,
};
