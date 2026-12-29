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
use crate::capability::connect_caps_for;
use shared::error::{ConnectionError, CoreError};

/// 入口守门：入口给了证书名（`server_name`），实际建连的驱动就必须真能认它（C7b）。
///
/// 为什么必须在这里拦：`server_name` 从对话框一路传到 `factory`，一旦落到一个**不认它**
/// 的驱动上就被静默吞掉——`verify-full` 会去校验一个错的域名，而错误信息只会说
/// "certificate not valid for 127.0.0.1"，用户和排障者都看不出是入口把信息丢了。
///
/// 三种结局（与 `capability::CONNECT_CAPABILITY_TABLE` 一一对应）：
/// - 驱动明确支持（表里 `tls_server_name == true`）→ 放行；
/// - 驱动明确不支持（表里有该 id、值为 false）→ 拒建，文案直指"该驱动不支持"，
///   而不是让用户去查证书；
/// - 驱动**未表态**（插件驱动 / 拼错 id）→ 放行并 warn。内核替插件猜能力等于造假，
///   但也不能因为"我不知道"就断掉一条本来能用的连接（插件可能真支持）。
///
/// **两条建连通道都要过这道门**：`DataSourceRouter::route`（真连）与
/// `engine::services::connection_probe::test_connection`（测试连接）。只接一条会出现
/// "测试连接通过、保存后打不开"的错位——那正是 A7 想根除的那类两张皮。
pub fn ensure_server_name_is_usable(
    config: &DriverConnectionConfig,
    resolved_id: &str,
) -> Result<(), CoreError> {
    let Some(server_name) = config.server_name.as_deref() else {
        return Ok(());
    };
    let conn_id = config
        .name
        .clone()
        .unwrap_or_else(|| resolved_id.to_string());

    match connect_caps_for(resolved_id) {
        Some(entry) if entry.caps.tls_server_name => Ok(()),
        Some(_) => Err(CoreError::connection(ConnectionError::Tls {
            conn_id,
            reason: format!(
                "驱动 {resolved_id} 不支持独立设置证书域名（server_name = {server_name}）：\
                 它会把拨号地址当作证书名去校验，隧道场景下必然失败。\
                 请改用支持该能力的驱动，或在隧道侧保证证书名与拨号地址一致。"
            ),
        })),
        None => {
            tracing::warn!(
                driver = resolved_id,
                server_name = server_name,
                "驱动未声明连接能力（可能是插件驱动）：无法确认它是否使用 server_name，已放行"
            );
            Ok(())
        }
    }
}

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
        let (resolution, factory) =
            DriverRegistry::resolve_with_report(driver_id).ok_or_else(|| {
                CoreError::connection(ConnectionError::DriverNotFound {
                    driver: driver_id.clone(),
                })
            })?;

        // C7b：入口给了证书名就必须有人认它——否则在隧道 + verify-full 下会静默变成
        // "校验了错误的域名"，报出来的错却在说证书不对。
        ensure_server_name_is_usable(&config, &resolution.resolved)?;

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

#[cfg(test)]
mod tests {
    use super::*;

    fn config_with_server_name(driver: &str, name: &str) -> DriverConnectionConfig {
        let mut config = DriverConnectionConfig::new(driver);
        config.server_name = Some(name.to_string());
        config
    }

    /// 文件型驱动不认证书名：入口给了就必须**当场失败**，不能让它被静默吞掉。
    ///
    /// 静默吞掉的后果不是"慢一点"，而是隧道 + verify-full 时校验了一个错的域名，
    /// 报出来的错却在说"证书不匹配 127.0.0.1"——排障方向被带偏。
    #[test]
    fn file_driver_refuses_a_server_name_it_cannot_use() {
        for id in ["sqlite", "duckdb"] {
            let config = config_with_server_name(id, "db.prod.example.com");
            let err = ensure_server_name_is_usable(&config, id).expect_err("文件型应拒建");
            match err {
                CoreError::Connection(ConnectionError::Tls { reason, conn_id }) => {
                    assert_eq!(conn_id, id);
                    assert!(
                        reason.contains(id) && reason.contains("server_name"),
                        "文案必须指出是驱动不支持，而不是证书有问题：{reason}"
                    );
                }
                other => panic!("{id} 的拒绝应是 CONN_TLS，实得 {other:?}"),
            }
        }
    }

    /// 网络型两个实现都认证书名（C4a/C4b）——守门不得把它们拦下来。
    #[test]
    fn network_drivers_pass_the_gate() {
        for id in ["postgres_native", "mysql_native"] {
            let config = config_with_server_name(id, "db.prod.example.com");
            assert!(
                ensure_server_name_is_usable(&config, id).is_ok(),
                "{id} 已实现证书名覆盖，不应被守门拦住"
            );
        }
    }

    /// 没给证书名就无事可做：守门不该影响普通连接。
    #[test]
    fn no_server_name_means_no_gate() {
        let config = DriverConnectionConfig::new("sqlite").with_url_override("sqlite:///tmp/a.db");
        assert!(ensure_server_name_is_usable(&config, "sqlite").is_ok());
    }

    /// 未表态的驱动（插件 / 拼错 id）放行：内核不替插件猜能力，但也不因"不知道"断连。
    #[test]
    fn unstated_driver_is_let_through() {
        let config = config_with_server_name("rds.driver.sqlx", "db.prod.example.com");
        assert!(
            ensure_server_name_is_usable(&config, "rds.driver.sqlx").is_ok(),
            "插件驱动的连接能力由插件 describe 报，内核不能替它拒绝"
        );
    }
}
