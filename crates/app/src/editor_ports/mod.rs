// 责任: `editor_model::contract::svc` 端口在应用侧的真实实现
// （C 类七口：连接 / 文件 / 项目 / 元数据 / 历史 / 环境 / 内核；外加文档元数据口 `MetaPort`）。
//
// 边界：
//   - 这里是**唯一**把工作台的真实数据源（连接快照、项目打开态、磁盘、导航 L2 缓存、引擎历史、
//     解释器探测、内核注册表）接到编辑器契约上的地方；编辑器 crate 不 import 任何宿主类型；
//   - 端口方法可能被渲染路径调用（工具栏每帧查连接、补全每敲一键查表），因此一律只读内存快照，
//     不做 I/O、不 block_on；真正的 I/O（写盘、读历史、起探测子进程）只在事件路径或后台线程发生；
//   - 未加载一律返回空 vec / 空清单（契约原文），由宿主安排一次后台装载，下一次调用即有真值。
//
// 已接：`ConnectionPort`（连接快照 + 导航的建连通道 + 连接指纹）、`FilePort`（磁盘读写 + 编码嗅探）、
// `ProjectPort`（项目根与只读锁）、`MetadataPort`（导航 L2 缓存 + 内存快照）、
// `HistoryPort`（引擎 SQL 历史）、`EnvPort`（内置解释器探测 + 全局 `script_environments`）、
// `KernelPort`（`rds_kernel::detect_kernels` 快照；`restart` 如实拒绝，缺口见 kernel.rs 头注释）、
// `MetaPort`（两层文档元数据：sidecar + 项目 `.RSmeta/doc-meta/`，原子写）。
//
// 前七口走 `Builder` / `Ports`；`MetaPort` 不进那七个槽（槽数与门禁断言固定），
// 由元数据接缝按需持有，装配在 D 类切换时一并接上。

pub mod analysis;
pub mod channels;
pub mod connections;
pub mod env;
pub mod exec;
pub mod files;
pub mod history;
pub mod kernel;
pub mod meta;
pub mod metadata;
pub mod project;
pub mod session;
pub mod sql;

pub use analysis::WorkbenchAnalysis;
pub use channels::channel_availability;
pub use connections::WorkbenchConnections;
pub use env::WorkbenchEnv;
pub use exec::{
    SCRIPT_TIMEOUT_MS, WorkbenchExec, assemble_exec, assemble_exec_with, assemble_exec_with_kernels,
};
pub use files::DiskFiles;
pub use history::WorkbenchHistory;
pub use kernel::WorkbenchKernels;
pub use meta::WorkbenchMeta;
pub use metadata::WorkbenchMetadata;
pub use project::WorkbenchProject;
pub use session::{WorkbenchSessions, project_id_of};
pub use sql::WorkbenchSqlGateway;

use std::sync::Arc;

use workbench::panels::Shared;

use crate::editor_wiring::{Builder, Ports, Slot};

/// **生产装配的唯一入口**：拿一份工作台 `Shared`，把七个真端口一次装满
///
/// 缺任何一口都返回缺失清单（`Builder::build` 的契约），调用方不需要 `unwrap`：
/// 启动时拿它做自检并写日志，缺谁就报谁。
///
/// 注意：这里只解决"端口从哪来"。执行通道是另一条：`assemble_exec` 把
/// `ConnectionExecutor`（内含 [`sql::WorkbenchSqlGateway`]）与 `ProcessBackend` 装进 `ExecRuntime`。
/// 两者装配完，`EditorAdapter::new(ports, exec)` 才成立；把 gateway 注入 `main.rs`
/// 还差 `WorkbenchView::shared()` 读口。
pub fn assemble(shared: &Shared) -> Result<Ports, Vec<Slot>> {
    assemble_with_kernels(shared, Arc::new(WorkbenchKernels::new()))
}

/// 同 [`assemble`]，但内核端口由调用方给（生产启动用它把同一份探测快照也交给执行侧
/// `KernelBackend`：探一次，菜单与执行读同一份，见 `editor_install`）
pub fn assemble_with_kernels(
    shared: &Shared,
    kernels: Arc<WorkbenchKernels>,
) -> Result<Ports, Vec<Slot>> {
    Builder::new()
        .connection(Arc::new(WorkbenchConnections::new(shared.clone())))
        .metadata(Arc::new(WorkbenchMetadata::new(shared.clone())))
        .file(Arc::new(DiskFiles))
        .env(Arc::new(WorkbenchEnv::new()))
        .kernel(kernels)
        .history(Arc::new(WorkbenchHistory::engine()))
        .project(Arc::new(WorkbenchProject::new(shared.clone())))
        .build()
}
