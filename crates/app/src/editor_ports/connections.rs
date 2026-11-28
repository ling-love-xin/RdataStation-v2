// 责任: `ConnectionPort` 的工作台实现——把导航的连接快照与「把某个连接连起来」接到编辑器契约。
//
// 口径（与旧 `editor::ports::editor_connections` 一致，逐条保留理由）：
//   - `list()` / `is_connected()` 只读**内存快照**：这两个方法会在渲染路径被调（工具栏选择器每帧画），
//     查连接管理器是 `block_on`，绝不能进帧；快照就是界面上看到的那一份，不存在第二份真值。
//   - `ensure_connected()` 是事件路径：先看快照，已连直接成功；否则走导航同一条建连通道
//     （`nav_runtime::connect_entry`），**成功后回写快照**——否则状态栏刚绑上却显示空心点。
//   - `dialect()` 只认驱动名前缀（与旧 `dialect_of_known` 同口径），认不出返回 `None`；
//     不兜底成通用方言：方言猜错会让转译把语句改成别的意思。

use std::rc::Rc;

use editor_model::contract::svc::{ConnectionInfo, ConnectionPort};
use editor_model::contract::ContractError;
use workbench::panels::Shared;

/// 建连通道（可注入：真机走导航运行时，测试换成记账闭包）
pub type ConnectFn = Rc<dyn Fn(&str, Option<&str>) -> Result<(), ContractError>>;

/// 连接端口：快照读取 + 建连回写
pub struct WorkbenchConnections {
    shared: Shared,
    connect: ConnectFn,
}

impl WorkbenchConnections {
    /// 生产装配：建连走导航运行时（与导航展开时的隐式建连是同一条通道）
    pub fn new(shared: Shared) -> Self {
        let connect: ConnectFn = Rc::new(|id, project_root| {
            workbench::services::nav_runtime::connect_entry(id, project_root)
                .map_err(ContractError::new)
        });
        Self {
            shared,
            connect,
        }
    }

    /// 测试装配：建连换成给定闭包（不碰真连接管理器）
    pub fn with_connect(shared: Shared, connect: ConnectFn) -> Self {
        Self { shared, connect }
    }
}

impl ConnectionPort for WorkbenchConnections {
    fn list(&self) -> Vec<ConnectionInfo> {
        self.shared
            .connections
            .borrow()
            .iter()
            .map(|item| ConnectionInfo {
                id: item.id.clone(),
                name: item.name.clone(),
                driver: item.driver.clone(),
                connected: item.connected,
            })
            .collect()
    }

    fn is_connected(&self, id: &str) -> bool {
        self.shared
            .connections
            .borrow()
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.connected)
            .unwrap_or(false)
    }

    fn ensure_connected(&self, id: &str) -> Result<(), ContractError> {
        if self.is_connected(id) {
            return Ok(());
        }
        let root = self
            .shared
            .project_root()
            .map(|path| path.to_string_lossy().to_string());
        (self.connect)(id, root.as_deref())?;
        // 快照跟真状态走（与导航建连成功后的回写同口径）
        if let Some(item) = self
            .shared
            .connections
            .borrow_mut()
            .iter_mut()
            .find(|item| item.id == id)
        {
            item.connected = true;
        }
        Ok(())
    }

    fn dialect(&self, id: &str) -> Option<String> {
        let driver = self
            .shared
            .connections
            .borrow()
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.driver.clone())?;
        dialect_of(&driver).map(|dialect| dialect.to_string())
    }
}

/// 驱动名 → 方言名（口径同旧 `dialect_of_known`；认不出 `None`）
///
/// `pg` 判定必须放在 `postgres` 之后仍安全（两者都映射到 `postgres`），但**不能**放宽成
/// 任意包含匹配：驱动名里带 `pg` 字样的第三方驱动会被误判成 PostgreSQL。
fn dialect_of(driver: &str) -> Option<&'static str> {
    let normalized = driver.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    if normalized.starts_with("mysql") {
        Some("mysql")
    } else if normalized.starts_with("postgres") || normalized.starts_with("pg") {
        Some("postgres")
    } else if normalized.starts_with("sqlite") {
        Some("sqlite")
    } else if normalized.starts_with("duckdb") {
        Some("duckdb")
    } else if normalized.starts_with("mssql") || normalized.starts_with("sqlserver") {
        Some("mssql")
    } else if normalized.starts_with("oracle") {
        Some("oracle")
    } else if normalized.starts_with("ansi")
        || normalized.starts_with("standard")
        || normalized.starts_with("generic")
    {
        Some("ansi")
    } else {
        None
    }
}
