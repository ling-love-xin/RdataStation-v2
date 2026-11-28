// 责任: `editor_model::contract::svc` 七个端口在应用侧的真实实现（C 类第一批：连接 / 文件 / 项目）。
//
// 边界：
//   - 这里是**唯一**把工作台的真实数据源（连接快照、项目打开态、磁盘）接到编辑器契约上的地方；
//     编辑器 crate 不 import 任何宿主类型，端口是唯一通道；
//   - 端口方法可能被渲染路径调用（工具栏每帧查连接），因此一律只读内存快照，不做 I/O、不 block_on；
//   - 需要真干活的方法（建连、写盘）只从事件路径进来。
//
// 本批已接：`ConnectionPort`（连接快照 + 导航的建连通道）、`FilePort`（磁盘读写 + 编码嗅探）、
// `ProjectPort`（项目根与只读锁）。
//
// **尚未接（第二批，不得用占位冒充）**：
//   - `MetadataPort`：表/列缓存归导航与后台元数据加载，新契约要的"未加载返回空 vec"口径要先核清缓存源；
//   - `EnvPort`：脚本环境（解释器可达性）现在挂在旧 `editor::env` 与设置里，需要先定新家；
//   - `KernelPort`：今天没有内核管理，实现只能是"空清单 + 重启报错"，要先确认这是产品事实而不是缺功能；
//   - `HistoryPort`：历史在引擎 `history_store`，写入时机与去重口径要核。
//
// 七个口没齐之前**不装配 `Ports`、不往 `main.rs` 注入**：半个插座比不插更难查。

pub mod connections;
pub mod files;
pub mod project;

pub use connections::WorkbenchConnections;
pub use files::DiskFiles;
pub use project::WorkbenchProject;
