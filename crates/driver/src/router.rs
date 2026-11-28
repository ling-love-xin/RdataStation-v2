//! 数据源路由层
//!
//! 职责：数据源注册、路由、能力发现
//! 不存放具体驱动实现，实现统一在 native/ 中
//!
//! # 架构设计
//!
//! ```text
//! 前端请求
//!     │
//!     ▼
//! DataSourceRouter (路由)
//!     │ 根据 driver_id 查找
//!     ▼
//! DriverRegistry (注册表)
//!     │ 返回 DriverFactory
//!     ▼
//! DriverFactory.create() (创建连接)
//!     │
//!     ▼
//! native/mysql.rs (具体实现)
//! ```

use super::registry::{DriverConnectionConfig, DriverResolution};
use super::{DriverRegistry, DynDatabase};
use shared::error::{ConnectionError, CoreError};

/// 路由结果：连上的实例 + **这次到底用了哪个驱动**
///
/// 为什么不能只返回 `DynDatabase`：族回退时「请求的驱动」和「实际实现」不是同一个，
/// 而 `DynDatabase` 里没有地方放这个事实。只写日志等于对用户隐瞒（A7）——
/// 调用方需要把 `resolution` 落进连接信息（`actual_driver_id`）与审计，
/// 用户才能看到自己其实在用同族的内置实现。
pub struct RoutedDatabase {
    /// 已建好的连接
    pub db: DynDatabase,
    /// 请求 id 与实际命中实现
    pub resolution: DriverResolution,
}

/// 数据源路由器
///
/// 根据驱动 ID 路由到对应的驱动工厂
pub struct DataSourceRouter;

impl DataSourceRouter {
    /// 根据驱动配置创建数据库连接
    pub async fn route(config: DriverConnectionConfig) -> Result<RoutedDatabase, CoreError> {
        let driver_id = &config.driver;

        // 先按实现 id 直查，再按族回退：连接记录指向的插件驱动可能已被停用 / 卸载，
        // 但同族的内置实现还在——那时应当接住这条连接，而不是报「驱动不存在」。
        // 回退的日志与报告都由 `resolve_with_report` 统一产出（A7：此处不再各写一份文案）。
        let (resolution, factory) = DriverRegistry::resolve_with_report(driver_id).ok_or_else(|| {
            CoreError::connection(ConnectionError::DriverNotFound {
                driver: driver_id.clone(),
            })
        })?;

        let db = factory.create(config).await?;
        Ok(RoutedDatabase { db, resolution })
    }

    /// 检查驱动是否已注册
    pub fn is_driver_registered(driver_id: &str) -> bool {
        DriverRegistry::get(driver_id).is_some()
    }

    /// 获取所有已注册的驱动 ID
    pub fn list_registered_drivers() -> Vec<String> {
        DriverRegistry::all_driver_ids()
    }
}
