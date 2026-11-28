// 责任: `ProjectPort` 的工作台实现——项目根与只读锁。
//
// 判据与草稿箱 / 资产库 / 连接对话框同一份：`read_only` 为真时所有写操作都要拒绝，
// 编辑器据此把"保存 / 另存"置灰。未打开项目：`root() = None`、`is_open() = false`、
// `read_only()` 仍照实报当前锁位（打开新项目前残留的锁由工作台自己维护，这里不猜）。

use editor_model::contract::svc::ProjectPort;
use workbench::panels::Shared;

/// 项目端口
pub struct WorkbenchProject {
    shared: Shared,
}

impl WorkbenchProject {
    pub fn new(shared: Shared) -> Self {
        Self { shared }
    }

    /// 项目只读锁（`project_ui.read_only` 是工作台唯一权威）
    pub fn locked(&self) -> bool {
        self.shared.project_ui.borrow().read_only
    }
}

impl ProjectPort for WorkbenchProject {
    fn root(&self) -> Option<String> {
        self.shared
            .project_root()
            .map(|path| path.to_string_lossy().to_string())
    }

    fn read_only(&self) -> bool {
        self.locked()
    }
}
