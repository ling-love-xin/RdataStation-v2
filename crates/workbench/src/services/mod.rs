//! 工作台服务层（自 v1 `core/services` 迁移）
//!
//! - `connection_service`：用户数据源连接管理（测试/CRUD/路由）
//! - `data_source_service`：数据源连接服务（Phase A：元数据 + 测试 + CRUD）
//! - `driver_service`：驱动管理（注册/文件/数据源类型）
//! - `editor_file_dialogs`：编辑器文档的系统文件对话框（打开 / 另存为）
//!
//! 编辑器本身的宿主端口实现（执行 / 连接 / 补全 / schema / 会话 / 通道 / 联邦源）自 M6 起
//! 不在本层：新栈由 `crates/app` 的 `editor_ports::*` 直接装配（门禁 ②：只有 `rds-app`
//! 可以依赖 editor_* 四 crate），工作台不再经 `pub use` 中转。
//!
//! 下沉（2026-10-15）：`connection_service` / `data_source_service` / `driver_service` /
//! `workspace_loader` / `secret_integration` 已迁至 `rds-connection-dialog`（只依赖 engine /
//! connection / shared / workbench_shell）。此处 `pub use` 重导，保持 `crate::services::*` 路径不变，
//! 本 crate 内既有引用点（connection_dialog / nav_host / editor_exec / nav_runtime / view 等）零改动。
//!
//! 下沉（2026-10-29，P2-a）：`editor_env/exec/files/kernels/session/sources`、`result_service`
//! 与全部 Shared 依赖端口（catalog/channels/completion/connections/history/insight/project/
//! schema/table_keys）已迁至 `rds-editor::ports`（不再依赖 `workbench::panels::Shared`，
//! 只依赖 `editor::host::{EditorHost, FederatedSourcePort}`）。此处 `pub use` 重导保持
//! `crate::services::*` 路径不变，本 crate 内既有引用点（view / resource_host 等）零改动。
//!
//! 收口（2026-11-30，刀 B-2e）：`result_service` 重导与 `rds_workbench::ResultService` 对外导出
//! 已删——两者都没有消费者（结果集侧在工作台内另有落库通道）。其余重导仍被
//! `view/lifecycle.rs::assemble` 的端口注入段使用，按 M7 能力重建顺序逐批退场。
//!
//! 收口（M7 F-5，口径 ①）：`editor_lsp` 重导（旧 `WorkbenchLsp`，Python 语言服务）已删——
//! 其唯一调用者是自 B-1b 起不再上屏的旧 `EditorHostPanel`；本版如实不提供语言服务，
//! 状态栏显示「本版未启用」（矩阵 §7.7）。
//!
//! 收口（M6，2026-11-30）：`editor_catalog / editor_channels / editor_completion /
//! editor_connections / editor_files / editor_kernels / editor_project / editor_schema /
//! editor_sources / editor_table_keys` 十条重导已删——生产侧（`view/lifecycle.rs::assemble`）
//! 最后三条 attach 已整体退场。
//!
//! 收口（M6-2b，2026-11-30）：余下 `editor_env / editor_exec / editor_history / editor_insight /
//! editor_session` 五条重导随旧 `rds-editor` crate 整体退役——它们唯一的消费者是
//! `crates/workbench/tests/` 里直接测旧 `EditorShared` / 旧执行链的四个真库用例
//! （`editor_exec_real` / `editor_session_real` / `federation_sources` / `oracle_federation`），
//! 这四个用例连同旧 crate 一并退役（备份标签 `backup/m6-pre-delete-old-crate-20261130`）。
//! 新栈执行链（`editor_services::sql::executor::ConnectionExecutor` + `crates/app` 的
//! `WorkbenchSqlGateway`）的真库覆盖是待补项，见 `docs/architecture/editor/editor-progress.md` M6-2b。

pub use connection_dialog::services::connection_service;
pub use connection_dialog::services::data_source_service;
/// 分析底座接线：把项目 / 全局分析库发布给联邦会话（`analytics` / `rds_global` 只读挂载）
pub mod analysis_bases;
pub mod builtin_sources;
pub mod db_navigator;
/// 数据对象「导出 / 存到草稿」的写盘通道（worker 线程 + 回执队列 + UI 泵；铁律 E 组第 25 条）
pub mod export_jobs;
pub use connection_dialog::services::driver_service;
/// 编辑器文档的系统文件对话框（打开 / 另存为）——工作台自有实现，不依赖编辑器 crate
pub mod editor_file_dialogs;
pub mod mock_generator;
pub mod mock_jobs;
pub mod nav_runtime;
/// 结果集「持久化为项目表」的落库通道（worker 线程 + 单槽 + UI 泵；见模块头）
pub mod persist_jobs;
/// 文件源「加源 → 文件源」的装 / 卸通道（worker 线程 + 按任务号认领的回执）
pub mod file_source_jobs;
/// 源表「载入内存」通道（worker 线程 + 按任务号认领的回执；铁律 H 组第 35 条）
pub mod load_jobs;
/// 源表「归档到分析库」通道（worker 线程 + 按任务号认领的回执 + 登记资产；铁律 H 组第 35 条前半）
pub mod archive_jobs;
/// 工作台「业务数据概览」计数（连接 / 项目元数据 / 洞察画像 / 分析库表；见 panels/overview.rs）
pub mod overview;
/// 插件 SSH 隧道的配置源（S5c）：把 `ssh_connection_id` 接到现有网络档案解析，
/// 并在启动时注入 `plugin::set_ssh_tunnel`（见模块头"装配口径"）
pub mod plugin_tunnel;
pub mod project_session;
/// 示例项目演示资产种子（刀 D2）：`resources/` 文件档 + 分析库表档，走真实归档链路
pub mod sample_seed;
pub mod query_export;
pub mod query_history;
pub use analytics_resource::jobs as resource_jobs;
pub mod scratchpad_meta;
pub use connection_dialog::services::secret_integration;
/// 源行展开的列举通道（worker 线程 + 结果队列 + UI 泵；见模块头）
pub mod source_errors;
pub mod source_kids_jobs;
/// 数据对象「工作集」的按文档落盘（`{项目}/.RSmeta/workbench/working_set.json`）
pub mod working_set;

pub use connection_dialog::services::workspace_loader;
