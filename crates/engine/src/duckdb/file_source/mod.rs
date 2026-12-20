//! 文件源（数据对象面板「加源」→ 文件源）。
//!
//! 分工（口径见 `docs/architecture/layout/add-source-spec.md`，v4）：
//! - [`model`]：用户选了什么（纯数据）；
//! - [`sql`]：怎么落成 DDL、怎么命名（纯文本，可单测）；
//! - [`scan`]：目录 → 分组 + 预检（只读文件系统）；
//! - [`install`]：在会话实例 `memory` 的事务里建 / 删（对象不落盘，退出即失）。
//!
//! 本模块**不碰全局实例锁**：DDL / CTAS 借用 `file_source` 会话的原始连接（见 `install`），
//! 与结果集 / 载入那条 `process` 会话分开，避免互相挪 `search_path`。

pub mod builtin;
pub mod cloud;
pub mod install;
pub mod lock;
pub mod model;
pub mod probe;
pub mod scan;
pub mod sql;

pub use builtin::{
    BuiltinAsset, BuiltinFile, BuiltinPlanItem, BuiltinScope, merge_same_name, merged_table,
    plan_builtin, prefix_for,
};
pub use cloud::{CloudRoot, classify_root, is_cloud, missing_credential_message};
pub use install::{
    install, list_objects, list_source_objects, run_sql, schema_exists, uninstall,
};
pub use lock::with_schema;
pub use model::*;
pub use probe::{TRY_LIMIT, probe, probe_all, try_read};
pub use scan::{MAX_NON_DATA_BYTES, classify, is_excluded, scan, unmapped_files};
pub use sql::{
    BUILTIN_SCHEMAS, SCHEMA_PREFIX, check, is_builtin_schema, is_managed_schema,
    is_source_schema, plan, planned_objects, pool_union_name, quote_ident, quote_path, schema_for,
    slug, source_select, table_name_for, target_select, unique_name,
};
