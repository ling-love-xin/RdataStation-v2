// 责任: `editor_model::contract::svc` 七个端口在应用侧的真实实现（C 类：连接 / 文件 / 项目 / 元数据 / 历史 / 环境 / 内核）。
//
// 边界：
//   - 这里是**唯一**把工作台的真实数据源（连接快照、项目打开态、磁盘、导航 L2 缓存、引擎历史、
//     解释器探测、内核注册表）接到编辑器契约上的地方；编辑器 crate 不 import 任何宿主类型；
//   - 端口方法可能被渲染路径调用（工具栏每帧查连接、补全每敲一键查表），因此一律只读内存快照，
//     不做 I/O、不 block_on；真正的 I/O（写盘、读历史、起探测子进程）只在事件路径或后台线程发生；
//   - 未加载一律返回空 vec / 空清单（契约原文），由宿主安排一次后台装载，下一次调用即有真值。
//
// 已接：`ConnectionPort`（连接快照 + 导航的建连通道）、`FilePort`（磁盘读写 + 编码嗅探）、
// `ProjectPort`（项目根与只读锁）、`MetadataPort`（导航 L2 缓存 + 内存快照）、
// `HistoryPort`（引擎 SQL 历史）、`EnvPort`（内置解释器探测 + 全局 `script_environments`）、
// `KernelPort`（`rds_kernel::detect_kernels` 快照；`restart` 如实拒绝，缺口见 kernel.rs 头注释）。
//
// 七个口齐了，但**装配 `Ports` 与往 `main.rs` 注入**仍在下一步（b3 的 A/D/B 类）；
// 在那之前这些实现只有测试在调。

pub mod connections;
pub mod env;
pub mod files;
pub mod history;
pub mod kernel;
pub mod metadata;
pub mod project;

pub use connections::WorkbenchConnections;
pub use env::WorkbenchEnv;
pub use files::DiskFiles;
pub use history::WorkbenchHistory;
pub use kernel::WorkbenchKernels;
pub use metadata::WorkbenchMetadata;
pub use project::WorkbenchProject;
