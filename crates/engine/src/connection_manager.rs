use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use tracing::{info, warn};

use specta::Type;

use crate::cache::CacheManager;
use crate::driver::DriverRegistry;
use crate::driver::placeholder::bind_positional;
use crate::driver::registry::DriverConnectionConfig;
use crate::driver::traits::{DynDatabase, PlaceholderStyle, Transaction};
use shared::error::{ConnectionError, CoreError, DatabaseError, TransactionState};
use shared::models::{QueryResult, Value};

/// 连接 ID 类型
pub type ConnId = String;

/// 事务类错误（操作名 + 状态 + 可读原因）
fn transaction_error(operation: &str, state: TransactionState, reason: &str) -> CoreError {
    CoreError::database(DatabaseError::Transaction {
        operation: operation.to_string(),
        state,
        reason: reason.to_string(),
    })
}

/// 事务归属键（K11c）：这条事务是"谁的"。
///
/// 有会话（编辑器文档）→ `s:<文档 id>`：事务开在**会话独占的那条连接**上，只属于这个 tab；
/// 无会话（后台任务 / 无归属调用）→ `c:<连接 id>`：事务开在共享连接上，按连接记。
///
/// 为什么不在 `conn_id` 上直接开：K11b-1 之后一条连接上可以挂着多个编辑器会话，
/// 每个会话有自己的一条物理连接。事务若还记在 `conn_id` 名下，两个 tab 会互相看到、
/// 互相拒绝（"这个连接上已经有事务在跑"），与 DBeaver 的"一编辑器一事务域"相反。
pub fn tx_owner_key(conn_id: &str, session_id: Option<&str>) -> String {
    match session_id {
        Some(session) if !session.is_empty() => format!("s:{session}"),
        _ => format!("c:{conn_id}"),
    }
}

/// 「缺驱动」的可读原因（D8c 留痕用）
///
/// 要点名驱动 id，也要说清**去向**：D4 之后内核只剩 `mysql_native` /
/// `postgres_native` / `sqlite` / `duckdb` 四条官方驱动，`mysql` / `postgres` 这类
/// sqlx 实现已归插件。具体是哪个插件引擎侧看不到（`drivers` 表没有 provider 列、
/// 插件声明也不在引擎进程里），所以这里只说「去插件管理装/启用」，由插件管理页
/// 给出真名——宁可少写，也不编一个 id 出来。
pub fn missing_driver_reason(driver_id: &str) -> String {
    format!(
        "驱动 '{driver_id}' 未注册：内核只内置 mysql_native / postgres_native / sqlite / duckdb；\
         该驱动若由插件提供，请到插件管理安装并启用对应插件"
    )
}

/// 连接类型枚举
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
pub enum ConnectionType {
    /// 全局连接：归属软件，不随项目迁移
    Global,
    /// 项目连接：归属项目，随项目完整迁移
    Project,
}

impl std::fmt::Display for ConnectionType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectionType::Global => write!(f, "global"),
            ConnectionType::Project => write!(f, "project"),
        }
    }
}

/// 连接信息
#[derive(Debug, Clone)]
pub struct ConnectionInfo {
    pub id: ConnId,
    pub name: String,
    pub db_type: String,
    pub url: String,
    pub server_version: Option<String>,
    pub connection_type: ConnectionType,
    pub project_id: Option<String>,
    /// 连接记录里**配的**驱动（用户意图；可能是已停用的插件驱动 id）
    pub driver_id: Option<String>,
    /// 建连时**真正命中**的驱动实现（A7）。
    ///
    /// 族回退时它与 `driver_id` 不同（连接记录写 `mysql`、实际跑 `mysql_native`）。
    /// 分开两个字段而不是覆盖 `driver_id`：前者是用户配置的意图（表单回显要用），
    /// 后者是运行时事实（状态栏 / 诊断要显示）。只有后者能回答「这条 SQL 是谁在跑」。
    pub actual_driver_id: Option<String>,
    pub environment_id: Option<String>,
    pub auth_config_id: Option<String>,
    pub auth_method: Option<String>,
    pub network_config_id: Option<String>,
    pub driver_properties: Option<String>,
    pub advanced_options: Option<String>,
    pub description: Option<String>,
    pub created_at: std::time::Instant,
}

/// 连接管理器
///
/// 负责管理所有数据库连接的生命周期，包括：
/// - 连接的创建和存储
/// - 连接的复用
/// - 活动连接的切换
/// - 连接的关闭和清理
pub struct ConnectionManager {
    /// 存储所有数据库连接
    connections: tokio::sync::RwLock<HashMap<ConnId, DynDatabase>>,
    /// 连接信息映射
    connection_info: tokio::sync::RwLock<HashMap<ConnId, ConnectionInfo>>,
    /// 连接配置缓存（用于断线重连）
    connection_configs: tokio::sync::RwLock<HashMap<ConnId, DriverConnectionConfig>>,
    /// 连接最后访问时间（用于空闲回收）
    last_access: tokio::sync::RwLock<HashMap<ConnId, Instant>>,
    /// 当前活动连接 ID
    active_conn_id: tokio::sync::RwLock<Option<ConnId>>,
    /// 隧道守卫注册表（协议链执行产物）：与连接管理器同生命周期。
    ///
    /// 必须挂在管理器上而不是 `ConnectionService` 实例字段上：生产连接入口是短生命周期的
    /// （每次调用新建服务），守卫若随实例释放，隧道刚建好就会被关掉——真机表现为
    /// 「配了跳板机 / 代理却直连或直接失败」。
    tunnels: connection::chain::TunnelRegistry,
    /// 共享隧道池（S3）：会话身份 + 转发目标 → 隧道弱引用。
    ///
    /// 与 `tunnels` 同生命周期：注册表按**连接**记账（谁欠着一条隧道），池按**坐标**共享
    /// （谁还能复用这条隧道）。两者必须挂在同一个管理器上，否则跨窗口复用会失效。
    tunnel_pool: connection::chain::TunnelPool,
    /// 隧道空闲回收任务（S4）：每 [`TUNNEL_REAP_INTERVAL`] 摘一次超过
    /// [`TUNNEL_IDLE_SECS`] 未复用的池条目；`None` = 创建时不在 tokio runtime 内。
    tunnel_reaper: Option<tokio::task::JoinHandle<()>>,
    /// 取消令牌映射：**按请求登记**，不是按连接。
    ///
    /// 旧实现是 `HashMap<ConnId, Token>`，有两个真实缺陷：
    /// 1. 同一连接上后发起的请求会**覆盖**前一个请求的令牌，前一个从此停不下来；
    /// 2. 取消只能按 `conn_id` 定位，无法只停一个请求。
    ///
    /// 现在键是请求标识（`{conn_id}#{seq}`），值是 `(所属连接, 令牌)`。
    cancel_tokens: tokio::sync::RwLock<HashMap<String, (ConnId, tokio_util::sync::CancellationToken)>>,
    /// 请求序号：请求标识的后半段，只用于区分同一连接上的多次执行。
    request_seq: std::sync::atomic::AtomicU64,
    /// 【B4】活动事务：每个连接至多一个。
    ///
    /// 事务对象**持有那条物理连接**（驱动 `begin_transaction` 时拿的就是它），所以事务内的
    /// 语句必须走这里而不是重新取连接——P0.2c 实测：MySQL / PG 并发下会另开物理连接，
    /// 靠池的顺序巧合做会话亲和不可靠（架构 §12 #2）。
    transactions: tokio::sync::Mutex<HashMap<ConnId, ActiveTransaction>>,
    /// **按库另开**的连接（PG 的跨库浏览）：键 = (主连接 id, 库名)。
    ///
    /// 为什么不进 `connections`：那是**用户可见的连接表**（`get_all_connection_info` 喂连接面板
    /// 与状态栏），跨库连接是派生物 —— 混进去用户会看到一堆自己没建过的连接。
    /// 它的生命周期绑在主连接上：主连接断开 / 移除时一起关掉（见 `drop_scoped_connections`）。
    scoped: tokio::sync::RwLock<HashMap<(ConnId, String), DynDatabase>>,
    /// 「主连接当前绑哪个库」的缓存（[`MetadataBrowser::current_catalog`] 的结果）。
    ///
    /// 只为一件事：判断「要展开的是不是自己这个库」——是就用主连接，不是才另开一条。
    /// 每个连接至多查一次（PG 上那是一次 `SELECT current_database()`）。
    ///
    /// [`MetadataBrowser::current_catalog`]: crate::driver::traits::MetadataBrowser::current_catalog
    current_catalog: tokio::sync::RwLock<HashMap<ConnId, String>>,
    /// 会话注册表（K1）：连接按 id 唯一，这里记"谁在用它"。
    ///
    /// 与 `transactions` 分工：事务是连接上的活动句柄（驱动持有物理连接），会话是纯内存记账。
    /// 关 tab 时先问这里"还有别人在用吗 / 还欠着事务吗"，再由调用方决定弹确认还是直接关。
    sessions: crate::session::SessionRegistry,
    /// 会话独占连接的「建连闸门」（K11b-1）
    ///
    /// 开一条物理连接是低频但不可并发重入的动作：同一会话的两条执行若同时看到"还没连接"
    /// 各建一条，先挂上的留下、后挂上的成孤儿（白开一条连接，还漏掉一条没人关）。
    /// 这把全局异步锁把「判空 → 建连 → 会话初始化 → 挂上」整段串行化——临界区内只有
    /// 握手与初始化，不在查询热路径上，全局串行换的是简单与确定。
    session_conn_gate: tokio::sync::Mutex<()>,
}

/// 一个活动事务（事务对象 + 开始时刻）
///
/// 事务对象本身不能跨驱动统一成 SQL 文本：MySQL 的显式 `BEGIN` 会被 prepared 协议拒绍
/// （1295），必须走驱动的 `begin_transaction`（P0.2 的结论）。
pub struct ActiveTransaction {
    tx: Box<dyn Transaction>,
    /// 开始时刻（界面显示事务时长用；`Instant` 单调，不受系统时间调整影响）
    started_at: std::time::Instant,
    /// 这条连接的占位符写法（K8b-4）：模板统一写 `?`，执行前按它翻一次
    /// （PG 是 `$n`，其余是 `?`）。开事务时从 `Database::placeholder_style()` 取一份存下——
    /// 事务里只剩 `Box<dyn Transaction>`，拿不到原连接的方言位。
    style: PlaceholderStyle,
}

impl ActiveTransaction {
    /// 事务已持续多久
    pub fn elapsed(&self) -> Duration {
        self.started_at.elapsed()
    }
}

impl ConnectionManager {
    /// 创建新的连接管理器
    pub fn new() -> Self {
        let tunnel_pool = connection::chain::TunnelPool::new();
        // S4：空闲回收任务。只摘池条目（停止复用），不强断已有连接；
        // 无 tokio runtime 的调用点（同步测试）跳过，不 panic。
        let tunnel_reaper = tokio::runtime::Handle::try_current()
            .ok()
            .map(|handle| handle.spawn(reap_tunnels_forever(tunnel_pool.clone())));
        Self {
            connections: tokio::sync::RwLock::new(HashMap::new()),
            connection_info: tokio::sync::RwLock::new(HashMap::new()),
            connection_configs: tokio::sync::RwLock::new(HashMap::new()),
            last_access: tokio::sync::RwLock::new(HashMap::new()),
            active_conn_id: tokio::sync::RwLock::new(None),
            tunnels: connection::chain::TunnelRegistry::new(),
            tunnel_pool,
            tunnel_reaper,
            cancel_tokens: tokio::sync::RwLock::new(HashMap::new()),
            request_seq: std::sync::atomic::AtomicU64::new(0),
            transactions: tokio::sync::Mutex::new(HashMap::new()),
            scoped: tokio::sync::RwLock::new(HashMap::new()),
            current_catalog: tokio::sync::RwLock::new(HashMap::new()),
            sessions: crate::session::SessionRegistry::new(),
            session_conn_gate: tokio::sync::Mutex::new(()),
        }
    }

    /// 使用 DriverRegistry 创建数据库连接
    ///
    /// 这是推荐的连接创建方式，通过 DriverRegistry 动态发现和创建连接
    ///
    /// # Arguments
    ///
    /// * `config` - 驱动连接配置（来自 driver/registry.rs）
    ///
    /// 按驱动配置直接建连并登记进管理器（**测试 / 工具入口**，不落库、不走连接对话框）。
    ///
    /// 生产连接入口是 `ConnectionService::connect_with_type`（含持久化、网络链、指纹登记）；
    /// 本方法仅用于需要绕开对话框层、按 `DriverConnectionConfig` 直连的集成测试与诊断工具。
    ///
    /// # Returns
    ///
    /// 返回 (连接ID, 动态数据库实例) 元组
    pub async fn create_connection_with_registry(
        &self,
        config: DriverConnectionConfig,
    ) -> Result<(ConnId, DynDatabase), CoreError> {
        let driver_id = &config.driver;

        // 从 DriverRegistry 获取驱动工厂
        // 先按实现 id 直查，再按族回退：插件被停用 / 卸载后，同族的内置实现仍能接住。
        // 只有两级都落空才算「缺驱动」——回退成功不该被记成缺失，否则审计会把
        // 一条本来能开的连接报成「该去装插件」。
        //
        // A7：回退**不是**内部细节。日志由 `resolve_with_report` 统一写，结论落两处可见位置：
        // `ConnectionInfo::actual_driver_id`（界面能显示真正在跑的驱动）与
        // `driver_operations.driver_fallback`（审计能查到「什么时候、从谁换成了谁」）。
        let (resolution, factory) = match DriverRegistry::resolve_with_report(driver_id) {
            Some(pair) => pair,
            None => {
                // 【D8c】缺驱动被拒要留痕：老连接在「插件没装 / 被停用」后就是这个死法，
                // 而 D4 之后 `mysql` / `postgres` 已经由插件贡献——不记下来，用户只会
                // 看到一句「连不上」，无从知道该去装什么。
                crate::services::driver_audit::record_missing_driver(
                    driver_id,
                    missing_driver_reason(driver_id),
                )
                .await;
                return Err(CoreError::connection(ConnectionError::DriverNotFound {
                    driver: driver_id.clone(),
                }));
            }
        };
        if resolution.is_fallback() {
            crate::services::driver_audit::record_driver_fallback(
                &resolution.requested,
                &resolution.resolved,
            )
            .await;
        }

        // 使用工厂创建数据库连接
        let db = factory.create(config.clone()).await?;

        // 生成连接 ID
        let conn_id = create_connection_id_from_config(&config);

        // 创建连接信息
        let info = ConnectionInfo {
            id: conn_id.clone(),
            name: config.name.clone().unwrap_or_else(|| driver_id.clone()),
            db_type: driver_id.clone(),
            url: config.to_url().unwrap_or_else(|_| String::new()),
            server_version: None,
            connection_type: ConnectionType::Global,
            project_id: None,
            // 意图：这次建连请求的就是 `config.driver`（与旧实现写 `None` 不同——
            // 旧值让状态栏/诊断无法回答「配的是谁、跑的是谁」）
            driver_id: Some(driver_id.clone()),
            actual_driver_id: Some(resolution.resolved.clone()),
            environment_id: None,
            auth_config_id: None,
            auth_method: None,
            network_config_id: None,
            driver_properties: None,
            advanced_options: None,
            description: None,
            // 这条路径（按驱动配置直接建连）不走连接对话框的开关：默认不参与联邦源清单
            created_at: std::time::Instant::now(),
        };

        // 添加到连接管理器
        self.add_connection(conn_id.clone(), db.clone(), info, config)
            .await?;

        Ok((conn_id, db))
    }

    /// 添加数据库连接
    ///
    /// # Arguments
    ///
    /// * `conn_id` - 连接唯一标识
    /// * `db` - 数据库连接实例
    /// * `info` - 连接信息
    ///
    /// # Returns
    ///
    /// 如果添加成功返回 Ok(())，否则返回 CoreError
    pub async fn add_connection(
        &self,
        conn_id: ConnId,
        db: DynDatabase,
        info: ConnectionInfo,
        config: DriverConnectionConfig,
    ) -> Result<(), CoreError> {
        // 首次建连的审计在**注册这一刻**写（DBeaver 也只在这里留一次基线）：
        // 之后的重连走 `Reopened`，断开走 `Closed`。少了这一条，日志里第一条
        // 关于这条连接的记录会是"关闭"，看着像从未连上过。
        // 凭据来源由 `config` 单向判出（`Opened` 只带分类词，不带值）。
        let opened = crate::services::connection_audit::ConnectionAuditEvent::Opened {
            credential: crate::services::connection_audit::CredentialSource::of_config(&config),
        };
        let audit_info = info.clone();

        let mut connections = self.connections.write().await;
        let mut conn_info = self.connection_info.write().await;
        let mut conn_configs = self.connection_configs.write().await;
        let mut access = self.last_access.write().await;

        connections.insert(conn_id.clone(), db);
        conn_info.insert(conn_id.clone(), info);
        conn_configs.insert(conn_id.clone(), config);
        access.insert(conn_id.clone(), Instant::now());

        // 如果没有活动连接，将此连接设为活动连接
        let mut active_conn = self.active_conn_id.write().await;
        if active_conn.is_none() {
            *active_conn = Some(conn_id.clone());
        }
        drop(active_conn);
        drop(access);
        drop(conn_configs);
        drop(conn_info);
        drop(connections);

        Self::audit_connection_event_with(Some(&audit_info), &conn_id, opened);

        Ok(())
    }

    /// 记录连接访问时间（重置空闲计时器）
    async fn touch_connection(&self, conn_id: &ConnId) {
        let mut access = self.last_access.write().await;
        access.insert(conn_id.clone(), Instant::now());
    }

    /// 获取指定连接
    ///
    /// 同时更新最后访问时间，用于空闲回收判断。
    ///
    /// # Arguments
    ///
    /// * `conn_id` - 连接唯一标识
    ///
    /// # Returns
    ///
    /// 如果连接存在返回 Some(DynDatabase)，否则返回 None
    pub async fn get_connection(&self, conn_id: &ConnId) -> Option<DynDatabase> {
        let connections = self.connections.read().await;
        let db = connections.get(conn_id).cloned();
        if db.is_some() {
            drop(connections);
            self.touch_connection(conn_id).await;
        }
        db
    }

    /// 获取当前活动连接
    ///
    /// # Returns
    ///
    /// 如果存在活动连接返回 Some((ConnId, DynDatabase))，否则返回 None
    pub async fn get_active_connection(&self) -> Option<(ConnId, DynDatabase)> {
        let active_conn_id = self.active_conn_id.read().await;
        if let Some(conn_id) = active_conn_id.as_ref() {
            self.get_connection(conn_id)
                .await
                .map(|db| (conn_id.clone(), db))
        } else {
            None
        }
    }

    /// 设置当前活动连接
    ///
    /// # Arguments
    ///
    /// * `conn_id` - 要设为活动的连接 ID
    ///
    /// # Returns
    ///
    /// 如果连接存在并设置成功返回 true，否则返回 false
    pub async fn set_active_connection(&self, conn_id: ConnId) -> bool {
        let connections = self.connections.read().await;
        if connections.contains_key(&conn_id) {
            let mut active_conn = self.active_conn_id.write().await;
            *active_conn = Some(conn_id);
            true
        } else {
            false
        }
    }

    /// 获取当前活动连接的 ID
    pub async fn get_active_connection_id(&self) -> Option<ConnId> {
        let active_conn = self.active_conn_id.read().await;
        active_conn.clone()
    }

    /// 获取当前活动连接的 ID（别名）
    pub async fn get_active_conn_id(&self) -> Option<ConnId> {
        self.get_active_connection_id().await
    }

    /// 切换活动连接
    ///
    /// # Arguments
    ///
    /// * `conn_id` - 要切换到的连接 ID
    ///
    /// # Returns
    ///
    /// 如果连接存在返回 Ok(())，否则返回 CoreError
    pub async fn switch_connection(&self, conn_id: &ConnId) -> Result<(), CoreError> {
        if !self.has_connection(conn_id).await {
            return Err(shared::error::CoreError::connection(
                shared::error::ConnectionError::NotFound(conn_id.clone()),
            ));
        }
        self.set_active_connection(conn_id.clone()).await;
        Ok(())
    }

    /// 移除连接
    ///
    /// # Arguments
    ///
    /// * `conn_id` - 要移除的连接 ID
    ///   取（或按需建）一条**连到指定库**的连接。
    ///
    /// ## 谁需要它
    ///
    /// `MetadataBrowser::catalog_is_connection_scoped()` 为真的驱动 —— 目前只有 PostgreSQL：
    /// 一条连接绑定一个数据库，`information_schema` 只看得到当前库。展开服务器上**别的库**
    /// 时要有一条连到那个库的连接（DBeaver 也是这个做法）。
    ///
    /// ## 建连接的方式
    ///
    /// 用**主连接那份完整 URL 只换库名**（`utils::with_database_in_url`），不重建 URL ——
    /// 重建会丢掉 `url_override` 里的连接参数（LAN 直连注入的 `sslmode=disable`、
    /// `application_name`、字符集…），于是跨库连接与主连接行为不一致（连不上 / TLS 行为不同），
    /// 那种不一致排查起来极隐蔽。
    ///
    /// 失败（URL 不是可换库名的形态 / 目标库不允许连接 / 认证不足）**如实报错**，
    /// 由上层显示在那个节点上 —— 不静默回退成「用主连接查」（那会给出别的库的数据）。
    pub async fn get_scoped_connection(
        &self,
        conn_id: &ConnId,
        database: &str,
    ) -> Result<DynDatabase, CoreError> {
        let key = (conn_id.clone(), database.to_string());
        if let Some(db) = self.scoped.read().await.get(&key) {
            return Ok(db.clone());
        }

        let config = self.get_connection_config(conn_id).await.ok_or_else(|| {
            CoreError::connection(ConnectionError::InvalidConfig {
                conn_id: conn_id.clone(),
                reason: format!("跨库内省需要基础连接的配置，但 {conn_id} 没有"),
            })
        })?;

        // URL 形态：只换 path 段；没有 url_override 时才退回「改 database 字段重建」
        let url = match config.url_override.as_deref() {
            Some(url) => {
                crate::driver::utils::with_database_in_url(url, database).ok_or_else(|| {
                    CoreError::connection(ConnectionError::InvalidConfig {
                        conn_id: conn_id.clone(),
                        reason: format!("这条连接串不支持换库名（不是 URL 形式）：{url}"),
                    })
                })?
            }
            None => {
                let mut rebuilt = config.clone();
                rebuilt.database = Some(database.to_string());
                crate::driver::utils::build_connection_url(&rebuilt)?
            }
        };

        let mut scoped_config = config.clone();
        scoped_config.database = Some(database.to_string());
        scoped_config.url_override = Some(url);
        scoped_config.name = Some(format!(
            "{} · {}",
            config.name.clone().unwrap_or_else(|| conn_id.clone()),
            database
        ));

        // 跨库浏览另开的这条连接与主连接同一个驱动，缺实现时同样按族回退。
        // A7：派生物不单独落审计（主连接建立时已记过一次）；回退的日志由
        // `resolve_with_report` 统一写，这里不看结论是有意的（一连接一条记录足够）。
        let (_resolution, factory) =
            match crate::driver::DriverRegistry::resolve_with_report(&scoped_config.driver) {
                Some(pair) => pair,
                None => {
                    return Err(CoreError::database(DatabaseError::DriverNotFound {
                        db_type: scoped_config.driver.clone(),
                    }));
                }
            };
        let db: DynDatabase = factory.create(scoped_config).await?;
        self.scoped.write().await.insert(key, db.clone());
        tracing::info!(conn_id = %conn_id, database = %database, "跨库浏览：已另开一条连到该库的连接");
        Ok(db)
    }

    /// 读「主连接当前绑的库」的缓存（没缓存过 = `None`，由调用方查一次再写回）。
    pub async fn cached_current_catalog(&self, conn_id: &ConnId) -> Option<String> {
        self.current_catalog.read().await.get(conn_id).cloned()
    }

    /// 记下「主连接当前绑的库」。
    pub async fn remember_current_catalog(&self, conn_id: &ConnId, database: &str) {
        self.current_catalog
            .write()
            .await
            .insert(conn_id.clone(), database.to_string());
    }

    /// 关掉某条主连接的**全部**跨库连接（主连接断开 / 移除时调用）。
    async fn drop_scoped_connections(&self, conn_id: &ConnId) {
        let dropped = {
            let mut scoped = self.scoped.write().await;
            let before = scoped.len();
            scoped.retain(|(base, _), _| base != conn_id);
            before - scoped.len()
        };
        self.current_catalog.write().await.remove(conn_id);
        if dropped > 0 {
            tracing::info!(conn_id = %conn_id, dropped, "主连接已断开：跨库连接一并关掉");
        }
    }

    pub async fn remove_connection(&self, conn_id: &ConnId) {
        let mut connections = self.connections.write().await;
        let mut conn_info = self.connection_info.write().await;
        let mut conn_configs = self.connection_configs.write().await;
        let mut access = self.last_access.write().await;

        connections.remove(conn_id);
        conn_info.remove(conn_id);
        conn_configs.remove(conn_id);
        access.remove(conn_id);
        // 跨库连接是这条连接的派生物：主连接没了，它们也不该留着
        self.drop_scoped_connections(conn_id).await;
        // 会话记账同理：连接没了，指向死连接的会话不该留着（结果集不受影响——它们不持会话）
        // 事务要先清：归属键里 `s:<doc>` 是从会话表推出来的，会话摘掉就再也算不出来了。
        self.drop_transaction(conn_id).await;
        let dropped_sessions = self.forget_sessions_on(conn_id);
        if dropped_sessions > 0 {
            tracing::info!(conn_id = %conn_id, dropped = dropped_sessions, "连接已移除：名下会话一并摘除");
        }

        // 如果移除的是活动连接，清空活动连接
        let mut active_conn = self.active_conn_id.write().await;
        if active_conn.as_ref() == Some(conn_id) {
            *active_conn = None;
        }
        drop(active_conn);

        // 连接没了，挂在上面的取消令牌也要清掉：否则"取消"会命中一个已不存在的连接
        self.remove_cancel_tokens_for_connection(conn_id).await;

        // 清理与该连接相关的所有缓存
        let cache_manager = CacheManager::instance();
        let conn_id_str = conn_id.to_string();
        std::thread::spawn(move || {
            if let Ok(manager) = cache_manager.lock() {
                manager.invalidate_connection(&conn_id_str);
            }
        });
    }

    /// 获取所有连接 ID
    pub async fn get_all_connection_ids(&self) -> Vec<ConnId> {
        let connections = self.connections.read().await;
        connections.keys().cloned().collect()
    }

    /// 获取所有连接信息
    pub async fn get_all_connection_info(&self) -> Vec<ConnectionInfo> {
        let conn_info = self.connection_info.read().await;
        conn_info.values().cloned().collect()
    }

    /// 获取指定连接的信息
    pub async fn get_connection_info(&self, conn_id: &ConnId) -> Option<ConnectionInfo> {
        let conn_info = self.connection_info.read().await;
        conn_info.get(conn_id).cloned()
    }

    /// 更新连接信息（用于连接类型转换）
    ///
    /// # Arguments
    ///
    /// * `conn_id` - 连接 ID
    /// * `info` - 新的连接信息
    ///
    /// # Returns
    ///
    /// 如果连接存在并更新成功返回 Ok(())，否则返回 CoreError
    pub async fn update_connection_info(
        &self,
        conn_id: &ConnId,
        info: ConnectionInfo,
    ) -> Result<(), CoreError> {
        let mut conn_info = self.connection_info.write().await;
        if conn_info.contains_key(conn_id) {
            conn_info.insert(conn_id.clone(), info);
            Ok(())
        } else {
            Err(shared::error::CoreError::connection(
                shared::error::ConnectionError::NotFound(conn_id.clone()),
            ))
        }
    }

    /// 检查连接是否存在
    pub async fn has_connection(&self, conn_id: &ConnId) -> bool {
        let connections = self.connections.read().await;
        connections.contains_key(conn_id)
    }

    /// 获取连接数量
    pub async fn connection_count(&self) -> usize {
        let connections = self.connections.read().await;
        connections.len()
    }

    /// 关闭所有连接
    pub async fn close_all_connections(&self) {
        let mut connections = self.connections.write().await;
        let mut conn_info = self.connection_info.write().await;
        let mut conn_configs = self.connection_configs.write().await;
        let mut access = self.last_access.write().await;

        connections.clear();
        conn_info.clear();
        conn_configs.clear();
        access.clear();
        self.scoped.write().await.clear();
        self.current_catalog.write().await.clear();

        let mut active_conn = self.active_conn_id.write().await;
        *active_conn = None;
    }

    /// 关闭指定连接
    ///
    /// # Arguments
    ///
    /// * `conn_id` - 要关闭的连接 ID
    ///
    /// # Returns
    ///
    /// 如果连接存在并关闭成功返回 true，否则返回 false
    pub async fn close_connection(&self, conn_id: &ConnId) -> bool {
        if self.has_connection(conn_id).await {
            // 审计开关要先从 info 读出来——`remove_connection` 会连带删掉 info，
            // 之后就读不到 `advanced_options` 了（顺序写反 = 关闭事件永远丢）。
            let info = self.get_connection_info(conn_id).await;
            self.remove_connection(conn_id).await;
            Self::audit_connection_event_with(
                info.as_ref(),
                conn_id,
                crate::services::connection_audit::ConnectionAuditEvent::Closed,
            );
            true
        } else {
            false
        }
    }

    /// 连接级审计（C6b）：只有 `operation_record` 档开着才写。
    ///
    /// 开关来源 = 连接自己的 `advanced_options.audit`（**不**回落到环境策略布尔：
    /// 这里拿不到环境解析结果，按"未显式配置 = 不写"处理，保证升级不改变现网日志量）。
    async fn audit_connection_event(
        &self,
        conn_id: &ConnId,
        event: crate::services::connection_audit::ConnectionAuditEvent,
    ) {
        let info = self.get_connection_info(conn_id).await;
        Self::audit_connection_event_with(info.as_ref(), conn_id, event);
    }

    fn audit_connection_event_with(
        info: Option<&ConnectionInfo>,
        conn_id: &ConnId,
        event: crate::services::connection_audit::ConnectionAuditEvent,
    ) {
        let Some(info) = info else {
            return;
        };
        let toggles = crate::services::policy_guard::AuditToggles::from_advanced_options(
            info.advanced_options.as_deref(),
            false,
        );
        if event.should_write(toggles) {
            event.emit(conn_id);
        }
    }

    /// 生成请求标识（`{conn_id}#{seq}`）：同一连接上的多次执行互不覆盖。
    pub fn new_request_id(&self, conn_id: &str) -> String {
        let seq = self
            .request_seq
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        format!("{conn_id}#{seq}")
    }

    /// 为**一次请求**登记取消令牌。
    ///
    /// 与旧实现不同：不再"每次插入覆盖同连接的旧令牌"，前一个请求的令牌仍然有效。
    pub async fn create_cancel_token(
        &self,
        request_id: &str,
        conn_id: &ConnId,
    ) -> tokio_util::sync::CancellationToken {
        let token = tokio_util::sync::CancellationToken::new();
        let mut tokens = self.cancel_tokens.write().await;
        tokens.insert(request_id.to_string(), (conn_id.clone(), token.clone()));
        token
    }

    /// 取消该连接上**所有**在跑的请求，返回被取消的请求数。
    ///
    /// 单连接串行时通常只有 1 个；排队中的请求在真正开始时发现令牌已取消就立刻退出——
    /// 这正是"点一次停止"该有的效果，且不会波及**别的连接**上的请求。
    pub async fn cancel_query(&self, conn_id: &ConnId) -> usize {
        let tokens = self.cancel_tokens.read().await;
        let mut cancelled = 0;
        for (owner, token) in tokens.values() {
            if owner == conn_id {
                token.cancel();
                cancelled += 1;
            }
        }
        cancelled
    }

    /// 按请求取消（比按连接更精确）：存在并已触发返回 true。
    pub async fn cancel_request(&self, request_id: &str) -> bool {
        let tokens = self.cancel_tokens.read().await;
        match tokens.get(request_id) {
            Some((_, token)) => {
                token.cancel();
                true
            }
            None => false,
        }
    }

    /// 请求结束：**只删自己**的令牌，不误删同连接上其他请求的。
    pub async fn remove_cancel_token(&self, request_id: &str) {
        self.cancel_tokens.write().await.remove(request_id);
    }

    /* ===== 事务（B4） ===== */

    /// 开始事务（**按连接记**）：无会话归属的调用方用这个
    ///
    /// 已有活动事务时拒绝并给可读原因：嵌套事务是 `SAVEPOINT` 的事，不在这里假装支持。
    /// 事务对象持有那条物理连接，后续语句必须走 [`Self::query_in_transaction`]。
    pub async fn begin_transaction(&self, conn_id: &str) -> Result<(), CoreError> {
        let key = tx_owner_key(conn_id, None);
        // 先查注册表再取连接：取连接会 `ping`，而事务对象可能正占着排他 gate
        //（嵌入式库第二次开事务曾因此永久卡死）。重复开事务在这里就该被拒。
        self.precheck_begin(&key).await?;
        let db = self.get_or_reconnect(&conn_id.to_string()).await?;
        self.begin_transaction_on(&key, db).await
    }

    /// 开事务前的注册表预检（K11c）：`Ok` = 这把键上还没有事务
    ///
    /// 单独一层是为了让调用方能**先**拒绝重复开、**再**去取连接。取连接会 `ping`，
    /// 而事务对象已经占着那条物理连接（嵌入式库是排他 gate），顺序反了就是死锁。
    pub async fn precheck_begin(&self, key: &str) -> Result<(), CoreError> {
        if self.transactions.lock().await.contains_key(key) {
            return Err(transaction_error(
                "begin",
                TransactionState::InProgress,
                "已经有一个事务在跑（先提交或回滚）",
            ));
        }
        Ok(())
    }

    /// 在**给定的连接实例**上开事务，记在 `key` 名下（K11c）
    ///
    /// 会话事务必须走这里：`db` 是会话独占的那条连接（`ensure_session_connection` 给出的），
    /// `key` 是 `s:<文档 id>`。拿 `conn_id` 去 `get_or_reconnect` 会开到共享连接上——
    /// 结果就是"tab 开了事务，却管别人连接上的事"。
    pub async fn begin_transaction_on(
        &self,
        key: &str,
        db: DynDatabase,
    ) -> Result<(), CoreError> {
        let mut transactions = self.transactions.lock().await;
        if transactions.contains_key(key) {
            return Err(transaction_error(
                "begin",
                TransactionState::InProgress,
                "已经有一个事务在跑（先提交或回滚）",
            ));
        }
        let style = db.placeholder_style();
        let tx = db.begin_transaction().await?;
        transactions.insert(
            key.to_string(),
            ActiveTransaction {
                tx,
                started_at: Instant::now(),
                style,
            },
        );
        Ok(())
    }

    /// 提交并移除活动事务，返回它持续了多久（消息里用得上）
    ///
    /// `key` 是**归属键**（[`tx_owner_key`]），不是连接 id。
    pub async fn commit_transaction(&self, key: &str) -> Result<Duration, CoreError> {
        let mut transactions = self.transactions.lock().await;
        let Some(mut active) = transactions.remove(key) else {
            return Err(transaction_error(
                "commit",
                TransactionState::NotStarted,
                "这个会话上没有活动事务",
            ));
        };
        let elapsed = active.elapsed();
        active.tx.commit().await.map_err(|error| {
            // 提交失败就不再把它当成“还开着”：如实报错，比留一个说不清状态的句柄强
            transaction_error(
                "commit",
                TransactionState::Failed(error.to_string()),
                &error.to_string(),
            )
        })?;
        Ok(elapsed)
    }

    /// 回滚并移除活动事务，返回它持续了多久
    pub async fn rollback_transaction(&self, key: &str) -> Result<Duration, CoreError> {
        let mut transactions = self.transactions.lock().await;
        let Some(mut active) = transactions.remove(key) else {
            return Err(transaction_error(
                "rollback",
                TransactionState::NotStarted,
                "这个会话上没有活动事务",
            ));
        };
        let elapsed = active.elapsed();
        active.tx.rollback().await.map_err(|error| {
            transaction_error(
                "rollback",
                TransactionState::Failed(error.to_string()),
                &error.to_string(),
            )
        })?;
        Ok(elapsed)
    }

    /// 事务已开了多久（`None` = 没有活动事务）——界面上的 TX 时长读的就是它
    pub async fn transaction_elapsed(&self, key: &str) -> Option<Duration> {
        self.transactions
            .lock()
            .await
            .get(key)
            .map(ActiveTransaction::elapsed)
    }

    /// 这个**归属键**上有没有活动事务（`key` 见 [`tx_owner_key`]）
    pub async fn has_transaction(&self, key: &str) -> bool {
        self.transactions.lock().await.contains_key(key)
    }

    // ─── 会话（K1 / K11a：会话键 = 编辑器文档 id）────────────────────

    /// 登记一个编辑器会话（文档挂上即登记），返回登记后的会话。
    ///
    /// 同一文档重复登记幂等；**同一连接上可以有多个会话**——这是"一编辑器一会话"的前提，
    /// K11a 只换记账键，连接独占在 K11b 落地。
    pub fn open_session(&self, conn_id: &str, session_id: &str) -> crate::session::Session {
        self.sessions.open(conn_id, session_id)
    }

    /// 注销一个编辑器会话。
    ///
    /// 返回 [`ReleaseOutcome::HasTransaction`] 时**什么都没动**（会话还在）：调用方据此
    /// 弹"该 tab 还有未提交事务"，用户确认后再调 [`Self::forget_session`]。
    ///
    /// K11c 起事务按**会话键**记账（`s:<文档 id>`）：这里必须问会话自己的那把键，
    /// 问连接键只会得到"没有事务"（会话的事务从来不在连接键上）。
    pub async fn release_session(&self, session_id: &str) -> crate::session::ReleaseOutcome {
        let Some(session) = self.sessions.get(session_id) else {
            return crate::session::ReleaseOutcome::Unknown;
        };
        let has_tx = self
            .has_transaction(&tx_owner_key(session.conn_id(), Some(session_id)))
            .await;
        self.sessions.release(session_id, has_tx)
    }

    /// 某个会话的快照（`None` = 没登记过）
    pub fn session_of(&self, session_id: &str) -> Option<crate::session::Session> {
        self.sessions.get(session_id)
    }

    /// 这条连接上的会话（文档 id，字典序）
    pub fn sessions_on(&self, conn_id: &str) -> Vec<String> {
        self.sessions.sessions_on(conn_id)
    }

    /// 无条件摘除会话（用户确认关闭带事务的 tab 之后）
    pub fn forget_session(&self, session_id: &str) -> bool {
        self.sessions.forget(session_id)
    }

    /// 一条连接没了：把它名下的会话整组摘掉，返回摘掉的个数
    pub fn forget_sessions_on(&self, conn_id: &str) -> usize {
        self.sessions.forget_conn(conn_id)
    }

    /// **取会话独占的物理连接**（K11b-1），没有就惰性建一条。
    ///
    /// 对齐 DBeaver：默认每个 SQL 编辑器独占一条物理连接
    /// （`SQLEditorUtils.isOpenSeparateConnection` 的 `DEFAULT` = `!forceUseSingleConnection
    /// && !driver.isEmbedded()`；上下文与连接一对一 `JDBCExecutionContext:114`）。
    /// 独占的收益是**会话级状态可信**：`SET` / `USE` / 临时表 / 未提交事务都只属于这个 tab，
    /// 别的 tab 看不到、也不会互相把连接上的状态改掉。
    ///
    /// 返回：
    /// - `Ok(Some(db))` — 这条执行该用的会话连接；
    /// - `Ok(None)` — **会话挂的不是这条连接**（典型：同一条 SQL 走分析通道时传的是 DuckDB
    ///   连接的 `conn_id`，而会话属于源库连接）。调用方按传入的 `conn_id` 走共享连接，
    ///   不在这里替它换连接——换了就等于在源库上跑分析语句；
    /// - `Err(NoActiveConnection)` — 会话没登记（tab 已关 / 键传错）。如实报错，
    ///   **不**静默回退共享连接：静默回退等于"以为独占、其实共享"，那是最难查的一类错。
    ///
    /// 另两条口径：
    /// - **嵌入式驱动（SQLite / DuckDB）不独占**，直接给数据源那条共享连接——DBeaver 同策；
    ///   同一个库文件再开一条连接只会让写锁互撞，不会多出任何隔离。
    /// - **惰性 + 只有一条**：第一次真执行才建；并发两条执行由 `session_conn_gate` 串行化，
    ///   后到的看到已挂上就复用。
    pub async fn ensure_session_connection(
        &self,
        conn_id: &str,
        session_id: &str,
    ) -> Result<Option<DynDatabase>, CoreError> {
        let Some(session) = self.sessions.get(session_id) else {
            return Err(CoreError::connection(ConnectionError::NoActiveConnection));
        };
        if session.conn_id() != conn_id {
            return Ok(None);
        }
        if let Some(conn) = session.conn() {
            return Ok(Some(conn.clone()));
        }
        let conn_id = session.conn_id().to_string();
        if self.is_embedded_connection(&conn_id).await {
            // 嵌入式：共享数据源那条连接。不缓存到会话上——它是共享句柄，
            // 缓存了会让"会话独占"这件事在记账上看起来成立、实际仍是共享。
            return self.get_or_reconnect(&conn_id).await.map(Some);
        }

        let _gate = self.session_conn_gate.lock().await;
        // 双检：等锁期间可能已有另一条执行把连接挂上了
        if let Some(conn) = self.sessions.conn_of(session_id) {
            return Ok(Some(conn));
        }
        let config = self
            .get_connection_config(&conn_id)
            .await
            .ok_or_else(|| CoreError::connection(ConnectionError::NotFound(conn_id.clone())))?;
        let driver_id = config.driver.clone();
        let (resolution, factory) = match DriverRegistry::resolve_with_report(&driver_id) {
            Some(pair) => pair,
            None => {
                crate::services::driver_audit::record_missing_driver(
                    &driver_id,
                    missing_driver_reason(&driver_id),
                )
                .await;
                return Err(CoreError::connection(ConnectionError::DriverNotFound {
                    driver: driver_id,
                }));
            }
        };
        if resolution.is_fallback() {
            crate::services::driver_audit::record_driver_fallback(
                &resolution.requested,
                &resolution.resolved,
            )
            .await;
        }

        // `create_dedicated` 而不是 `create`：池化驱动（MySQL）要在这里把池钉成一条物理连接、
        // 且归还时不 reset 会话状态，否则"独占"只独占了一个池对象，会话状态照样一句话就丢。
        let db = factory.create_dedicated(config).await?;
        // 新连接是白纸：Bootstrap SQL + 默认 schema 必须补一次，否则"换了条连接"就等于
        // "换了个会话"（用户配的前置语句、默认 schema 全丢）。口径同重连路径。
        if let Err(reason) = self.apply_session_init(&conn_id, &db).await {
            warn!(
                session_id = %session_id,
                conn_id = %conn_id,
                reason = %reason,
                "会话独占连接的 Bootstrap SQL 失败，本次建连作废"
            );
            return Err(CoreError::common(shared::error::CommonError::General(
                reason,
            )));
        }
        if !self.sessions.attach_conn(session_id, db.clone()) {
            // 会话在等锁期间被关掉了：这条连接没人认领，如实报错（不返回一条来路不明的连接）
            return Err(CoreError::connection(ConnectionError::NoActiveConnection));
        }
        info!(
            session_id = %session_id,
            conn_id = %conn_id,
            driver = %driver_id,
            "会话独占连接已建立"
        );
        Ok(Some(db))
    }

    /// 这条连接是不是嵌入式驱动（SQLite / DuckDB）
    ///
    /// 判据取**运行时事实** `actual_driver_id`（族回退后真正在跑的实现），缺了再退到
    /// `db_type`。DBeaver 用的是 `driver.isEmbedded()`，这里没有那个方法，就只能认驱动 id。
    async fn is_embedded_connection(&self, conn_id: &ConnId) -> bool {
        let Some(info) = self.get_connection_info(conn_id).await else {
            return false;
        };
        let probe = info
            .actual_driver_id
            .clone()
            .unwrap_or_else(|| info.db_type.clone())
            .to_ascii_lowercase();
        probe.starts_with("sqlite") || probe.starts_with("duckdb")
    }

    /// **事务内**执行一条语句
    ///
    /// 返回 `None` = 这个归属键上没有活动事务（调用方自己回退到普通执行路径）。
    /// 全程持有槽位：一个事务同时只跑一条语句（事务对象不是可重入的）。
    ///
    /// 注意：驱动 `Transaction` trait 没有**取消**入口（要补得先开取消口）；
    /// **超时**由调用方包墙钟限时（`sql_service::query_in_transaction_bounded`，
    /// 到点弃事务 + 断连重连止损）。
    pub async fn query_in_transaction(
        &self,
        key: &str,
        sql: &str,
    ) -> Option<Result<QueryResult, CoreError>> {
        let mut transactions = self.transactions.lock().await;
        let active = transactions.get_mut(key)?;
        Some(active.tx.query(sql).await)
    }

    /// **事务内**执行一条**带参数**的语句（K8a：写回的参数绑定）
    ///
    /// 与 [`Self::query_in_transaction`] 同一条路径（同一把归属键、同一把锁），
    /// 差别只在值走绑定通道而不是拼进 SQL 文本。`params` 为空时两者完全等价。
    pub async fn query_in_transaction_with_params(
        &self,
        key: &str,
        sql: &str,
        params: Vec<Value>,
    ) -> Option<Result<QueryResult, CoreError>> {
        let mut transactions = self.transactions.lock().await;
        let active = transactions.get_mut(key)?;
        // 模板统一写 `?`（生成侧不出现方言分支），这里按连接的能力位翻一次：PG → `$1`/`$2`…，
        // 其余原样。**漏掉这一步 PG 会直接把 `?` 当语法错**（报在 `::` 附近）——K8b-4 真机实测。
        let bound = bind_positional(sql, active.style).into_owned();
        Some(active.tx.query_with_params(&bound, params).await)
    }

    /// 连接断开时丢掉它的事务（重连后原来的事务已经不在了，留着只会骗界面）
    ///
    /// 一条连接上可能有好几把归属键：共享连接的 `c:<conn>` 和挂在这条连接上各会话的
    /// `s:<doc>`——整组清掉，不能只清 `c:`。
    pub async fn drop_transaction(&self, conn_id: &str) {
        let keys = self.transaction_keys_on(conn_id);
        if !keys.is_empty() {
            let mut transactions = self.transactions.lock().await;
            for key in keys {
                transactions.remove(&key);
            }
        }
        // 事务没了就不该再拦关 tab。**K11b-1 起这里只摘会话独占的连接句柄、不摘会话**：
        // 会话键已经是编辑器文档 id（K11a），而且连接断了不等于编辑器关了——留着会话，
        // 下一次执行会在重连后的连接上惰性重建（摘句柄见 `SessionRegistry::drop_conns_on`）。
        // （K11a 之前这里写的是 `sessions.forget(conn_id)`：那时键是连接 id 才碰巧对，
        //  换键后它只会按连接 id 去会话表里找一条同名会话，永远找不到。）
        self.sessions.drop_conns_on(conn_id);
    }

    /// 这条连接名下所有事务归属键（`c:<conn>` + 各会话的 `s:<doc>`）
    ///
    /// 供 [`Self::drop_transaction`] 与连接移除共用：两处都要"整组"清理。
    /// 不存在的键跟着一起 `remove` 是无害的（空删），所以这里不做存在性过滤。
    fn transaction_keys_on(&self, conn_id: &str) -> Vec<String> {
        let mut keys = vec![tx_owner_key(conn_id, None)];
        keys.extend(
            self.sessions
                .sessions_on(conn_id)
                .into_iter()
                .map(|session| tx_owner_key(conn_id, Some(&session))),
        );
        keys
    }

    /// 获取连接配置（用于重连）"
    pub async fn get_connection_config(&self, conn_id: &ConnId) -> Option<DriverConnectionConfig> {
        let configs = self.connection_configs.read().await;
        configs.get(conn_id).cloned()
    }

    /// 断线重连（exponential backoff）
    ///
    /// 尝试使用原始配置重新建立数据库连接。
    /// 重试策略：100ms → 200ms → 400ms（最多 3 次）
    ///
    /// # Arguments
    ///
    /// * `conn_id` - 要重连的连接 ID
    ///
    /// # Returns
    ///
    /// 成功返回新的数据库连接实例，失败返回 CoreError
    pub async fn reconnect_connection(&self, conn_id: &ConnId) -> Result<DynDatabase, CoreError> {
        let config = self
            .get_connection_config(conn_id)
            .await
            .ok_or_else(|| CoreError::connection(ConnectionError::NotFound(conn_id.clone())))?;

        let driver_id = config.driver.clone();
        // 重连同样按族回退：插件在会话期间被停用，不该让这条连接永久断掉。
        // A7：重连时回退要留审计——这是「同一个 conn_id 换了实现」的证据，
        // 否则用户只会看到「重连成功」，不知道跑这条连接的已经是另一套驱动。
        let (resolution, factory) = match DriverRegistry::resolve_with_report(&driver_id) {
            Some(pair) => pair,
            None => {
                // 【D8c】重连同样会因为「插件被停用/卸载」而缺驱动，这条也要留痕
                crate::services::driver_audit::record_missing_driver(
                    &driver_id,
                    missing_driver_reason(&driver_id),
                )
                .await;
                return Err(CoreError::connection(ConnectionError::DriverNotFound {
                    driver: driver_id,
                }));
            }
        };
        if resolution.is_fallback() {
            crate::services::driver_audit::record_driver_fallback(
                &resolution.requested,
                &resolution.resolved,
            )
            .await;
        }

        let base_backoff_ms: u64 = 100;
        let max_retries: u32 = 3;

        for attempt in 0..=max_retries {
            match factory.create(config.clone()).await {
                Ok(db) => {
                    let mut connections = self.connections.write().await;
                    connections.insert(conn_id.clone(), db.clone());
                    drop(connections);
                    info!(
                        conn_id = %conn_id,
                        driver = %driver_id,
                        attempt = attempt + 1,
                        "Connection re-established"
                    );
                    self.audit_connection_event(
                        conn_id,
                        crate::services::connection_audit::ConnectionAuditEvent::Reopened {
                            attempts: attempt + 1,
                            driver: driver_id.clone(),
                        },
                    )
                    .await;
                    // 【刀 6 / 刀 14】会话初始化是**会话级**状态：物理连接重建后就丢了，必须补一次。
                    // 顺序照 DBeaver `initContextBootstrap`：先 Bootstrap SQL，再落默认 schema
                    // （后者是用户显式设的默认值，排在后面才不会被打架的前置语句盖掉）。
                    if let Err(reason) = self.apply_session_init(conn_id, &db).await {
                        // 未勾「忽略 SQL 错误」时 Bootstrap 失败 = 建连失败（DBeaver 同策）。
                        // 这条新连接不能让调用方拿到：拿走了就是一条"看着连上了、会话没初始化"的连接。
                        warn!(
                            conn_id = %conn_id,
                            reason = %reason,
                            "Bootstrap SQL 失败，本次重连作废"
                        );
                        self.connections.write().await.remove(conn_id);
                        return Err(CoreError::common(shared::error::CommonError::General(
                            reason,
                        )));
                    }
                    return Ok(db);
                }
                Err(e) if attempt < max_retries => {
                    let delay_ms = base_backoff_ms * 2u64.pow(attempt);
                    warn!(
                        conn_id = %conn_id,
                        driver = %driver_id,
                        attempt = attempt + 1,
                        delay_ms = delay_ms,
                        error = %e,
                        "Reconnect attempt failed, retrying"
                    );
                    tokio::time::sleep(tokio::time::Duration::from_millis(delay_ms)).await;
                }
                Err(e) => {
                    warn!(
                        conn_id = %conn_id,
                        driver = %driver_id,
                        total_attempts = attempt + 1,
                        error = %e,
                        "All reconnect attempts exhausted"
                    );
                    self.audit_connection_event(
                        conn_id,
                        crate::services::connection_audit::ConnectionAuditEvent::ConnectFailed {
                            attempts: attempt + 1,
                            driver: driver_id.clone(),
                        },
                    )
                    .await;
                    return Err(e);
                }
            }
        }

        Err(CoreError::connection(ConnectionError::Other {
            conn_id: conn_id.clone(),
            reason: "Reconnect exhausted all retries".to_string(),
        }))
    }

    /// 【刀 6 / 刀 14】把连接记录里的会话初始化项落到**新建立的**会话上。
    ///
    /// 顺序固定：先 Bootstrap SQL（刀 14，用户自己写的会话设置），再默认 schema（刀 6）。
    /// 反过来会让「默认 schema」被用户 Bootstrap 里那句 `SET search_path` 盖掉——
    /// 默认 schema 是页面上显式选的那一项，得赢。
    ///
    /// 两个入口共用同一套纯函数（`runtime.rs` 首连也走这条口径），否则首连与重连会分叉。
    ///
    /// 失败策略分两种，别混：
    /// - **Bootstrap SQL**：`Err` 返回给调用方（未勾「忽略 SQL 错误」时建连失败）；
    /// - **默认 schema**：只 `warn` 不阻断。schema 设错 / 已被删除不该让重连结论变成失败，
    ///   用户跑查询时会收到服务端自己的报错，那比「连不上库」更接近真相（DBeaver 同策略）。
    async fn apply_session_init(&self, conn_id: &ConnId, db: &DynDatabase) -> Result<(), String> {
        let Some(info) = self.get_connection_info(conn_id).await else {
            // 重连路径刚用过 config，正常不会缺；缺了也不该 panic 或阻断
            return Ok(());
        };
        crate::services::session_init::apply_bootstrap(db, info.advanced_options.as_deref())
            .await?;
        let Some(sql) = crate::driver::utils::session_default_schema_sql(
            info.advanced_options.as_deref(),
            &info.db_type,
        ) else {
            return Ok(());
        };
        if let Err(e) = db.query(&sql).await {
            warn!(
                conn_id = %conn_id,
                schema_sql = %sql,
                error = %e,
                "重连后默认 schema 未能落到会话上（连接可用，未阻断）"
            );
        }
        Ok(())
    }

    /// 检查连接健康状态并尝试重连
    ///
    /// 先 ping 检查连接，若失败则尝试重连。
    ///
    /// # Returns
    ///
    /// 返回健康的数据库连接（可能是重连后的新连接）
    pub async fn get_or_reconnect(&self, conn_id: &ConnId) -> Result<DynDatabase, CoreError> {
        if let Some(db) = self.get_connection(conn_id).await {
            match db.ping().await {
                Ok(()) => {
                    self.touch_connection(conn_id).await;
                    return Ok(db);
                }
                Err(e) => {
                    warn!(
                        conn_id = %conn_id,
                        error = %e,
                        "Connection ping failed, attempting reconnect"
                    );
                }
            }
        }

        self.reconnect_connection(conn_id).await
    }

    /// 隧道注册表（协议链执行产物；与连接管理器同生命周期）。
    ///
    /// 供 `ConnectionService` 取用：同一个管理器下的所有服务实例共用一张隧道表，
    /// 保证「建隧道的实例」与「断开时释放隧道的实例」可以是不同实例。
    pub fn tunnels(&self) -> &connection::chain::TunnelRegistry {
        &self.tunnels
    }

    /// 共享隧道池（S3）：同会话 + 同转发目标的连接复用同一条隧道。
    ///
    /// 与 [`Self::tunnels`] 同源（都挂在管理器上），保证跨服务实例、跨连接窗口的复用成立。
    pub fn tunnel_pool(&self) -> &connection::chain::TunnelPool {
        &self.tunnel_pool
    }

    /// 移除指定**连接**上的全部取消令牌（连接关闭时兜底清理）。
    ///
    /// 日常请求结束请用 [`Self::remove_cancel_token`]（按请求，只删自己那条）。
    pub async fn remove_cancel_tokens_for_connection(&self, conn_id: &ConnId) {
        let mut tokens = self.cancel_tokens.write().await;
        tokens.retain(|_, (owner, _)| owner != conn_id);
    }
}

impl Drop for ConnectionManager {
    fn drop(&mut self) {
        if let Some(task) = self.tunnel_reaper.take() {
            task.abort();
        }
    }
}

impl Default for ConnectionManager {
    fn default() -> Self {
        Self::new()
    }
}

/// 隧道空闲回收的检查周期（S4）。
const TUNNEL_REAP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// 隧道/会话空闲多久后不再复用（S4）。
///
/// 与插件 `host.ssh_tunnel` 的 `idle_secs` 默认（600s）同口径：一半是"复用窗口"，
/// 超时只停止复用，已有连接不受影响。
const TUNNEL_IDLE_SECS: u64 = 600;

/// 周期性摘除空闲隧道/会话池条目（S4）。
async fn reap_tunnels_forever(pool: connection::chain::TunnelPool) {
    let mut tick = tokio::time::interval(TUNNEL_REAP_INTERVAL);
    // interval 的第一次 tick 立即就绪：跳过，避免启动瞬间就扫一遍空池
    tick.tick().await;
    loop {
        tick.tick().await;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let stats = pool.reap_idle(now, TUNNEL_IDLE_SECS);
        if stats.forwards > 0 || stats.proxies > 0 || stats.sessions > 0 {
            connection::chain::TunnelAuditEvent::Reaped {
                forwards: stats.forwards,
                proxies: stats.proxies,
                sessions: stats.sessions,
            }
            .emit();
        }
    }
}

/// 全局连接管理器实例
pub static CONNECTION_MANAGER: OnceLock<Arc<ConnectionManager>> = OnceLock::new();

/// 获取全局连接管理器实例
///
/// 使用 OnceLock 确保全局只有一个连接管理器实例
///
/// # Returns
///
/// 返回全局连接管理器的静态引用
pub fn get_connection_manager() -> &'static Arc<ConnectionManager> {
    CONNECTION_MANAGER.get_or_init(|| Arc::new(ConnectionManager::new()))
}

/// 从 DriverConnectionConfig 创建连接 ID
///
/// 根据驱动配置生成唯一的连接 ID
///
/// # Arguments
///
/// * `config` - 驱动连接配置
///
/// # Returns
///
/// 返回生成的连接 ID
fn create_connection_id_from_config(config: &DriverConnectionConfig) -> ConnId {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    config.driver.hash(&mut hasher);
    config.host.hash(&mut hasher);
    config.port.hash(&mut hasher);
    config.database.hash(&mut hasher);
    let hash = hasher.finish();

    format!("{}-{:x}", config.driver, hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_connection_manager_new() {
        let manager = ConnectionManager::new();
        assert_eq!(manager.connection_count().await, 0);
    }
}
