//! Driver 注册表
//!
//! 提供类似 DBeaver 的驱动管理能力，包括：
//! - 驱动工厂 trait（DriverFactory）
//! - 全局注册表（DriverRegistry）
//! - 连接配置模型（config 子模块）
//! - 驱动描述符定义（descriptors 子模块）

pub mod config;
pub mod descriptors;

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, OnceLock, RwLock};

use crate::traits::Database;
use shared::error::CoreError;

pub use config::DriverConnectionConfig;
pub use descriptors::{
    DriverDescriptor, DriverField, DriverFieldType, DriverKind, DriverOption, DriverOptionType,
    duckdb_driver, get_all_drivers, get_driver, mysql_native_driver, postgres_native_driver,
    sqlite_driver,
};

/// 动态数据库类型
pub type DynDatabase = Arc<dyn Database + Send + Sync>;

/// Driver 工厂 Trait
///
/// 每个数据库驱动需要实现此 trait，并在启动时注册到 DriverRegistry
///
/// # 示例
///
/// ```ignore
/// pub struct MySqlNativeDriverFactory;
///
/// impl DriverFactory for MySqlNativeDriverFactory {
///     fn descriptor(&self) -> DriverDescriptor {
///         mysql_native_driver()
///     }
///
///     fn create(&self, config: DriverConnectionConfig) -> Pin<Box<dyn Future<Output = Result<DynDatabase, CoreError>> + Send>> {
///         Box::pin(async move {
///             let url = config.to_url()?;
///             let db = MySqlNativeDatabase::new(&url).await?;
///             Ok(Arc::new(db))
///         })
///     }
/// }
/// ```
pub trait DriverFactory: Send + Sync {
    /// 获取驱动描述符（用于前端渲染表单）
    fn descriptor(&self) -> DriverDescriptor;

    /// 创建数据库连接
    ///
    /// # Arguments
    ///
    /// * `config` - 连接配置
    ///
    /// # Returns
    ///
    /// 返回动态数据库实例的 Future
    fn create(
        &self,
        config: DriverConnectionConfig,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<DynDatabase, CoreError>> + Send>>;

    /// 创建一条**会话独占**的连接实例（K11b-1）
    ///
    /// 默认实现 = [`Self::create`]：单物理连接的驱动（PostgreSQL native 就是
    /// `Arc<Mutex<Client>>`）本来就"一条实例一条连接"，不需要额外动作。
    ///
    /// **池化驱动必须 override**：MySQL native 的 `Pool` 会在语句之间换物理连接、
    /// 并且在连接归还时发 `COM_RESET_CONNECTION`（`PoolOpts::reset_connection` 默认 true），
    /// 结果就是临时表 / 用户变量 / `SET` 下一句就没了——而这正是"会话独占"要买到的东西。
    /// 覆盖方式是把池钉成 1 条连接并关掉归还时的 reset。
    fn create_dedicated(
        &self,
        config: DriverConnectionConfig,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<DynDatabase, CoreError>> + Send>> {
        self.create(config)
    }
}

/// 全局 Driver Registry 存储
static DRIVER_REGISTRY: OnceLock<RwLock<HashMap<String, Arc<dyn DriverFactory>>>> = OnceLock::new();

/// Driver Registry
///
/// 管理所有已注册的驱动工厂，提供驱动发现和创建功能
///
/// # 使用示例
///
/// ```ignore
/// // 注册驱动（在 lib.rs 或 main.rs 中）
/// DriverRegistry::register(MySqlDriverFactory);
/// DriverRegistry::register(PostgresDriverFactory);
///
/// // 获取驱动
/// if let Some(factory) = DriverRegistry::get("mysql") {
///     let db = factory.create(config).await?;
/// }
/// ```
pub struct DriverRegistry;

impl DriverRegistry {
    /// 注册驱动工厂
    ///
    /// # Arguments
    ///
    /// * `factory` - 实现 DriverFactory 的驱动工厂实例
    ///
    /// # Example
    ///
    /// ```ignore
    /// DriverRegistry::register(MySqlDriverFactory);
    /// ```
    pub fn register<F>(factory: F)
    where
        F: DriverFactory + 'static,
    {
        let registry = DRIVER_REGISTRY.get_or_init(|| RwLock::new(HashMap::new()));
        let descriptor = factory.descriptor();
        let id = descriptor.id.clone();

        if let Ok(mut reg) = registry.write() {
            reg.insert(id, Arc::new(factory));
        }
    }

    /// 注册已构建的驱动工厂 Arc（配合 BuiltinDriverDiscovery 使用）
    ///
    /// 与 register() 不同，此方法接受已构建的 Arc<dyn DriverFactory>，
    /// 避免二次包装。主要用于批量注册场景。
    pub fn register_by_factory(id: String, factory: Arc<dyn DriverFactory>) {
        let registry = DRIVER_REGISTRY.get_or_init(|| RwLock::new(HashMap::new()));
        if let Ok(mut reg) = registry.write() {
            reg.insert(id, factory);
        }
    }

    /// 批量注册驱动工厂
    ///
    /// 一次性注册多个驱动工厂，减少锁竞争。
    pub fn register_batch(factories: Vec<(String, Arc<dyn DriverFactory>)>) {
        if factories.is_empty() {
            return;
        }
        let registry = DRIVER_REGISTRY.get_or_init(|| RwLock::new(HashMap::new()));
        if let Ok(mut reg) = registry.write() {
            for (id, factory) in factories {
                reg.insert(id, factory);
            }
        }
    }

    /// 根据 ID 获取驱动工厂
    ///
    /// # Arguments
    ///
    /// * `id` - 驱动 ID，如 "mysql", "postgres"
    ///
    /// # Returns
    ///
    /// 返回驱动工厂的 Arc 引用，如果不存在返回 None
    pub fn get(id: &str) -> Option<Arc<dyn DriverFactory>> {
        DRIVER_REGISTRY
            .get()
            .and_then(|registry| registry.read().ok().and_then(|reg| reg.get(id).cloned()))
    }

    /// 按「实现 id → 族」两级解析驱动工厂。
    ///
    /// 先按 id 直查（用户明确选中的那套实现）；查不到再把入参当作**族名**，
    /// 在同族已注册的实现里挑一个。
    ///
    /// 为什么要这一步：连接记录里的 `driver` / `driver_id` 可能指向一套已被停用或
    /// 卸载的插件驱动，而同族的内置实现仍在注册表里——那时应当回退，而不是直接报
    /// 「驱动不存在」，把一条本来能开的连接变成打不开。
    ///
    /// 返回 `(实际命中的 id, 工厂)`；命中 id 与入参不同即说明发生了回退。
    ///
    /// **不写日志**：需要「请求 vs 命中」这个结论本身时用 [`Self::resolve_with_report`]
    /// （它统一记一次日志并给出 [`DriverResolution`]）。
    pub fn resolve_family(driver_id: &str) -> Option<(String, Arc<dyn DriverFactory>)> {
        let registry = DRIVER_REGISTRY.get()?;
        let reg = registry.read().ok()?;
        resolve_in(&reg, driver_id)
    }

    /// 解析驱动并**把「请求了什么 / 实际命中了什么」一起返回**（A7）。
    ///
    /// 为什么必须带报告：族回退意味着「用户以为在跑的驱动」和「真正在跑的驱动」
    /// 不是同一个 —— 方言、取数路径、类型保真都可能不同。旧实现在四处各写一句
    /// `tracing::warn!`：日志里有、界面上没有，用户不知道自己其实在用内置实现。
    /// 现在日志只在这一处写（文案不再分叉），报告交给调用方落到可见位置
    /// （`ConnectionInfo::actual_driver_id` / `driver_operations.driver_fallback`）。
    pub fn resolve_with_report(
        driver_id: &str,
    ) -> Option<(DriverResolution, Arc<dyn DriverFactory>)> {
        let (resolved, factory) = Self::resolve_family(driver_id)?;
        let resolution = DriverResolution {
            requested: driver_id.to_string(),
            resolved,
        };
        if resolution.is_fallback() {
            tracing::warn!(
                requested = %resolution.requested,
                resolved = %resolution.resolved,
                "驱动未注册，已按同族回退（插件可能已停用或卸载）"
            );
        }
        Some((resolution, factory))
    }

    /// 获取所有已注册驱动的描述符
    ///
    /// # Returns
    ///
    /// 返回所有驱动描述符列表
    pub fn all_descriptors() -> Vec<DriverDescriptor> {
        DRIVER_REGISTRY
            .get()
            .map(|registry| {
                registry
                    .read()
                    .ok()
                    .map(|reg| reg.values().map(|f| f.descriptor()).collect())
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }

    /// 获取所有已注册的驱动 ID
    ///
    /// # Returns
    ///
    /// 返回驱动 ID 列表
    pub fn all_driver_ids() -> Vec<String> {
        DRIVER_REGISTRY
            .get()
            .map(|registry| {
                registry
                    .read()
                    .ok()
                    .map(|reg| reg.keys().cloned().collect())
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }

    /// 检查驱动是否已注册
    ///
    /// # Arguments
    ///
    /// * `id` - 驱动 ID
    ///
    /// # Returns
    ///
    /// 如果驱动已注册返回 true
    pub fn is_registered(id: &str) -> bool {
        DRIVER_REGISTRY
            .get()
            .map(|registry| {
                registry
                    .read()
                    .ok()
                    .map(|reg| reg.contains_key(id))
                    .unwrap_or(false)
            })
            .unwrap_or(false)
    }

    /// 注销驱动
    ///
    /// # Arguments
    ///
    /// * `id` - 驱动 ID
    ///
    /// # Returns
    ///
    /// 如果成功注销返回 true
    pub fn unregister(id: &str) -> bool {
        DRIVER_REGISTRY
            .get()
            .and_then(|registry| {
                registry
                    .write()
                    .ok()
                    .map(|mut reg| reg.remove(id).is_some())
            })
            .unwrap_or(false)
    }

    /// 清空所有注册的驱动
    pub fn clear() {
        if let Some(registry) = DRIVER_REGISTRY.get()
            && let Ok(mut reg) = registry.write()
        {
            reg.clear();
        }
    }
}

/// 一次驱动解析的结论：请求了什么、实际命中了什么。
///
/// 「不一致」不是错误——它表示同族回退发生了（插件驱动被停用 / 卸载，内置实现接住），
/// 但**必须让用户看到**：两套实现的方言 / 取数 / 类型保真可能不同。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverResolution {
    /// 连接记录 / 调用方请求的驱动 id（可能是族名，也可能是已停用的插件驱动 id）
    pub requested: String,
    /// 注册表里真正命中的实现 id —— 建连时用的就是它
    pub resolved: String,
}

impl DriverResolution {
    /// 请求的 id 与实际实现不一致 = 发生了同族回退
    pub fn is_fallback(&self) -> bool {
        self.resolved != self.requested
    }
}

/// 在给定的注册表快照里解析（纯函数，不碰全局表、不写日志）
fn resolve_in(
    reg: &HashMap<String, Arc<dyn DriverFactory>>,
    driver_id: &str,
) -> Option<(String, Arc<dyn DriverFactory>)> {
    if let Some(factory) = reg.get(driver_id) {
        return Some((driver_id.to_string(), Arc::clone(factory)));
    }
    first_in_family(reg, normalize_family(driver_id))
}

/// 族名别名：历史 id 与 `data_source_types.id` 并不总是同名。
///
/// **PG 是唯一的已确认对子**：连接记录 / sqlx 插件驱动写 `postgres`
/// （`store::persistence::global_db` 的 `db_type`、`history_store` 的 `db_type`），
/// 而官方实现的族是 `postgresql`（`descriptors.rs` 的 `postgres_native_driver()`，
/// 取值来自 `data_source_types.id`）。不归一的话，「插件缺席 → 回退内置」在 PG 上
/// **永远不成立**：明明内置 `postgres_native` 可用，用户却会被要求去装插件（A7）。
///
/// 为什么是显式表而不是前缀/包含匹配：族名是配置数据，猜出来的映射无法审计。
/// 同类归一的先例见 `store::persistence::metadata_identity`（它把
/// `postgres` / `postgres_native` / `postgresql` 三者归一成容器指纹用的 `postgres`）。
fn normalize_family(id: &str) -> &str {
    match id {
        "postgres" => "postgresql",
        other => other,
    }
}

/// 在**同族**的已注册实现里挑一个。
///
/// 按 id 字典序取第一个：`HashMap` 的遍历顺序不定，不排序会让同一份数据每次挑到
/// 不同的实现（用户会看到「今天走 A 驱动、明天走 B 驱动」）。
///
/// 族的权威字段是 `DriverDescriptor::target_database`——内置 4 个驱动都显式写了，
/// 插件驱动的族由清单 `type_id` 喂进来；**不要按 id 字符串前缀猜**。
fn first_in_family(
    reg: &HashMap<String, Arc<dyn DriverFactory>>,
    family: &str,
) -> Option<(String, Arc<dyn DriverFactory>)> {
    reg.iter()
        .filter(|(_, factory)| factory.descriptor().target_database.as_deref() == Some(family))
        .min_by_key(|(id, _)| (*id).clone())
        .map(|(id, factory)| (id.clone(), Arc::clone(factory)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只放两个内置实现（`mysql_native` 族 `mysql`、`sqlite` 族 `sqlite`）。
    /// 用局部 map 而不是全局注册表，避免测试之间互相污染。
    fn sample_registry() -> HashMap<String, Arc<dyn DriverFactory>> {
        let mut map: HashMap<String, Arc<dyn DriverFactory>> = HashMap::new();
        map.insert(
            "mysql_native".to_string(),
            Arc::new(crate::factory::MySqlNativeDriverFactory),
        );
        map.insert(
            "sqlite".to_string(),
            Arc::new(crate::factory::SqliteDriverFactory),
        );
        map
    }

    #[test]
    fn family_picks_an_implementation_within_the_same_family() {
        let reg = sample_registry();
        // 只给族名 → 回退到同族的实现
        let (id, _) = first_in_family(&reg, "mysql").expect("mysql 族应当有实现");
        assert_eq!(id, "mysql_native");
        // 族名与实现同名时也不冲突（sqlite 既是族也是实现 id）
        let (id, _) = first_in_family(&reg, "sqlite").expect("sqlite 族");
        assert_eq!(id, "sqlite");
        // 不存在的族不凭空造工厂
        assert!(first_in_family(&reg, "no_such_family_at_all").is_none());
    }

    /// 报告的语义：「请求 vs 命中」不一致才算回退，直查不算。
    #[test]
    fn resolution_report_tells_the_truth_about_fallback() {
        let reg = sample_registry();

        // 直查：请求即命中
        let (resolved, _) = resolve_in(&reg, "mysql_native").expect("直查命中");
        let direct = DriverResolution {
            requested: "mysql_native".to_string(),
            resolved,
        };
        assert!(!direct.is_fallback());

        // 族名入参：命中同族实现，请求与命中不同 = 回退
        let (resolved, _) = resolve_in(&reg, "mysql").expect("mysql 族");
        let fallback = DriverResolution {
            requested: "mysql".to_string(),
            resolved,
        };
        assert!(fallback.is_fallback());
        assert_eq!(fallback.resolved, "mysql_native");

        // 完全没有实现：不造假报告
        assert!(resolve_in(&reg, "nope").is_none());
    }

    /// 走真实注册表：内核只注册 `mysql_native`，所以请求 `mysql` 必须被判为回退，
    /// 且报告里点名的是真正在跑的实现 —— 这条结论会被连接信息与审计取用。
    #[test]
    fn fallback_report_names_the_implementation_actually_used() {
        crate::AutoDriverRegistrar::register_builtin_drivers();

        let (report, factory) =
            DriverRegistry::resolve_with_report("mysql").expect("mysql 族应当有内置实现");
        assert!(report.is_fallback(), "内核不注册 id 'mysql'，应当回退");
        assert_eq!(report.resolved, "mysql_native");
        assert_eq!(
            factory.descriptor().id,
            "mysql_native",
            "报告里的 resolved 必须与工厂自述一致"
        );

        let (direct, _) = DriverRegistry::resolve_with_report("sqlite").expect("sqlite 直查");
        assert!(!direct.is_fallback());
        assert_eq!(direct.requested, direct.resolved);
    }

    /// PG 的族名别名：连接记录写 `postgres`，族是 `postgresql`。
    /// 不归一的话内置 `postgres_native` 永远接不住这条连接（A7）。
    #[test]
    fn postgres_history_id_falls_back_to_the_native_implementation() {
        crate::AutoDriverRegistrar::register_builtin_drivers();

        let (report, factory) = DriverRegistry::resolve_with_report("postgres")
            .expect("历史 id 'postgres' 必须能回退到内置 PG 实现");
        assert!(report.is_fallback());
        assert_eq!(report.resolved, "postgres_native");
        assert_eq!(factory.descriptor().id, "postgres_native");

        // 族名直查同样成立（`data_source_types.id` 就是 `postgresql`）
        let (by_family, _) =
            DriverRegistry::resolve_with_report("postgresql").expect("族名 postgresql");
        assert_eq!(by_family.resolved, "postgres_native");
        assert!(by_family.is_fallback());
    }

    /// C7：内核内置**恰好四个**，往后不再增加——其余驱动一律从插件进入。
    ///
    /// 这条是「驱动边界」的把门：内置集合一旦变大（有人图省事把新驱动塞进内核），
    /// 它就红。新增内置必须同时改 `capability::CONNECT_CAPABILITY_TABLE`、
    /// `fetch::FETCH_CAPABILITY_TABLE` 与 `docs/architecture/connection/link-contract.md`
    /// §6，不能只改注册器。
    ///
    /// 为什么内核不许注册族 id：`mysql` / `postgres` 是 sidecar 插件（`rds.driver.sqlx`）
    /// 贡献的实现 id。内核若也注册同名 id，插件的 describe 会与内置声明撞车，
    /// 能力表与回退报告都会指向一个「两个来源都声称自己拥有」的 id。
    #[test]
    fn builtin_registry_is_exactly_the_four_kernel_drivers() {
        crate::AutoDriverRegistrar::register_builtin_drivers();

        let mut ids = DriverRegistry::all_driver_ids();
        ids.sort();
        assert_eq!(
            ids,
            vec![
                "duckdb".to_string(),
                "mysql_native".to_string(),
                "postgres_native".to_string(),
                "sqlite".to_string()
            ],
            "内核内置驱动集合变了：其余驱动一律从插件进入（C7 边界）"
        );

        for family in ["mysql", "postgres", "postgresql"] {
            assert!(
                !ids.iter().any(|id| id == family),
                "内核不许注册族 id {family}：它由插件贡献，注册进内核会与插件撞车"
            );
        }
    }
}
