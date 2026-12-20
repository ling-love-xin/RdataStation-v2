//! 持久化存储模块（rds-store 抽取后的命名空间保真薄壳）
//!
//! 实现已迁至 `crates/store`（rds-store），本模块仅做重导出，
//! `engine::persistence::*` 路径对外零改动。

pub use rds_store::persistence::*;

// 凭据字段档案在 store 根（不在 `persistence` 下）：界面做"缺 host / 缺 key"判定要读它，
// 走这里再导出，免得 workbench 为一个纯数据表新增对 rds-store 的直接依赖。
pub use rds_store::secret_profile;
