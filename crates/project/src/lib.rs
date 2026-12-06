//! RdataStation v2 项目 crate（project，M1）
//!
//! 一个实例一个项目：名册在全局库（`project_info` 表），项目磁盘元数据在项目根的
//! `.RSmeta/` 下：
//!
//! - `project.json` — 项目身份（schema 2，**严格**）：`schema / id / name / display_name / description`
//! - `project.db` — 项目库（连接 / 设置 / 历史 / 归档等项目内资产；**不存项目自身信息**）
//! - `analytics.duckdb` — 项目分析库（DuckDB 原生格式）
//! - `config/settings.json` — 项目配置（默认连接、`rds.build_tag` 等扩展键）
//! - `project.lock` / `project.lock.owner` — 实例锁与占用者信息
//!
//! 路径约定只有 `paths::ProjectPaths` 一处权威，其它模块不要再自带一套推导。
//!
//! ## 没有版本概念
//!
//! 项目身份里**不存在**版本字段：`Version` / `Versioned<T>` / `version_count` /
//! `created_by` 已删除（从未接入业务数据）。需要快照台账的地方（分析归档
//! `analytics_resource`）自己维护。设计见
//! `docs/architecture/project/project-directory-layout.md` §4。

pub mod lock;
pub mod models;
pub mod service;
pub mod store;
pub mod ui;

pub use lock::{AcquireOutcome, LockInfo, ProjectLock};
pub use models::{
    PROJECT_FILE_SCHEMA, Project, ProjectConfig, ProjectFile, ProjectInfo, ProjectPath,
    ProjectStatus,
};
pub use service::{OpenOutcome, ProjectSummary};
pub use store::ProjectStore;
pub use ui::{OpenProject, ProjectUiHost};
