// 责任: `ConnectionPort` 的工作台实现——把导航的连接快照与「把某个连接连起来」接到编辑器契约。
//
// 口径（与旧 `editor::ports::editor_connections` 一致，逐条保留理由）：
//   - `list()` / `is_connected()` 只读**内存快照**：这两个方法会在渲染路径被调（工具栏选择器每帧画），
//     查连接管理器是 `block_on`，绝不能进帧；快照就是界面上看到的那一份，不存在第二份真值。
//   - `ensure_connected()` 是事件路径：先看快照，已连直接成功；否则走导航同一条建连通道
//     （`nav_runtime::connect_entry`），**成功后回写快照**——否则状态栏刚绑上却显示空心点。
//   - `dialect()` 只认驱动名前缀（与旧 `dialect_of_known` 同口径），认不出返回 `None`；
//     不兜底成通用方言：方言猜错会让转译把语句改成别的意思。
//   - 事务（刀 9）：`in_transaction()` **只读内存集合**（渲染路径每帧可能问），集合由
//     `begin/commit_transaction` 成功后回写；`begin/commit` 是事件路径，走本端口自建的
//     单线程 runtime（与 `WorkbenchSqlGateway` 的 2 线程 rt 分开：事务量小、不必抢执行通道）。
//     已知缺口：集合是**进程内**快照——外部（别处 / 重启前）开的事务看不见，连接断开后
//     引擎已回收的事务也不会自动清位；首次 BEGIN 仍以引擎回报为准（失败不记位）。

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::{mpsc, OnceLock};

use editor_model::contract::svc::{ConnectionInfo, ConnectionPort};
use editor_model::contract::ContractError;
use editor_model::meta::types::ConnIdentity;
use workbench::panels::Shared;

/// 建连通道（可注入：真机走导航运行时，测试换成记账闭包）
pub type ConnectFn = Rc<dyn Fn(&str, Option<&str>) -> Result<(), ContractError>>;

/// 连接端口：快照读取 + 建连回写 + 事务开关
pub struct WorkbenchConnections {
    shared: Shared,
    connect: ConnectFn,
    /// 事务专用 runtime（惰性建：点过「事务」按钮才起这一个线程）
    tx_rt: OnceLock<tokio::runtime::Runtime>,
    /// 已 `BEGIN` 未 `COMMIT` 的连接（渲染路径只读它，不碰引擎）
    tx_open: RefCell<HashSet<String>>,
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
            tx_rt: OnceLock::new(),
            tx_open: RefCell::new(HashSet::new()),
        }
    }

    /// 测试装配：建连换成给定闭包（不碰真连接管理器）
    pub fn with_connect(shared: Shared, connect: ConnectFn) -> Self {
        Self {
            shared,
            connect,
            tx_rt: OnceLock::new(),
            tx_open: RefCell::new(HashSet::new()),
        }
    }

    /// 事务 runtime（惰性、单线程；建不起来 = 事务通道没有，调用方据此报错）
    fn tx_runtime(&self) -> Result<&tokio::runtime::Runtime, ContractError> {
        if let Some(runtime) = self.tx_rt.get() {
            return Ok(runtime);
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .thread_name("rds-editor-tx-rt")
            .build()
            .map_err(|error| ContractError::new(format!("事务通道建不起来：{error}")))?;
        let _ = self.tx_rt.set(runtime);
        self.tx_rt
            .get()
            .ok_or_else(|| ContractError::new("事务通道初始化失败"))
    }

    /// `BEGIN` / `COMMIT` 的实际下发：与 `WorkbenchSqlGateway` 同一条 spawn + recv 手法
    /// （不 `block_on`，调用线程可能已在别的 runtime 里）。
    ///
    /// K11c：走**会话事务**入口（`s:<会话>`），事务开在会话独占的那条连接上；
    /// `conn_id` 只是用来找会话归属的连接，不再当事务键。
    fn tx(&self, session: &str, conn_id: &str, begin: bool) -> Result<(), ContractError> {
        use engine::services::sql_service::SqlService;

        let conn = conn_id.to_string();
        let session = session.to_string();
        let (sender, receiver) = mpsc::channel();
        self.tx_runtime()?.spawn(async move {
            let manager = engine::connection_manager::get_connection_manager().clone();
            let service = SqlService::new(manager);
            let outcome = if begin {
                service
                    .begin_session_transaction(Some(conn), &session)
                    .await
            } else {
                service
                    .commit_session_transaction(Some(conn), &session)
                    .await
            };
            let _ = sender.send(outcome.map(|_| ()).map_err(|error| error.to_string()));
        });
        match receiver.recv() {
            Ok(Ok(())) => Ok(()),
            Ok(Err(reason)) => Err(ContractError::new(reason)),
            Err(_) => Err(ContractError::new("事务通道没有返回（后台任务被丢弃）")),
        }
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

    /// 连接身份（绑定指纹用）：事件路径，打开文档时算一次。
    ///
    /// 从导航侧的连接领域模型取 `db_type / host / port / database`——这三个是"哪一台库"的
    /// 判据；摘要只给比较用，明文 host 不进元数据。取不到（连接已删 / 全局库未就绪）返回
    /// `None`，绑定解析自然退化为"只认 id"。
    fn identity(&self, id: &str) -> Option<ConnIdentity> {
        let root = self
            .shared
            .project_root()
            .map(|path| path.to_string_lossy().to_string());
        let entry = workbench::services::nav_runtime::load_entry(id, root.as_deref()).ok()?;
        let dialect = dialect_of(&entry.db_type)?.to_string();
        let endpoint = endpoint_digest(
            &entry.db_type,
            entry.host.as_deref(),
            entry.port,
            entry.database.as_deref(),
        );
        Some(ConnIdentity {
            id: entry.id,
            label: entry.name,
            dialect,
            endpoint_digest: endpoint,
            database: entry.database,
        })
    }

    /// 渲染路径可读：只查内存集合（不碰引擎、不阻塞）；键是**会话**（文档 id）
    fn in_transaction(&self, session: &str) -> bool {
        self.tx_open.borrow().contains(session)
    }

    /// schema 候选：读导航侧 L2 索引（`NavCache`），**不连库**。
    ///
    /// 为什么不现查库：这个表是工具栏下拉的内容，打开 / 切换绑定时就要有；现查要把
    /// 一次网络往返塞进切换动作里，而且离线 / 只读环境照样得能选。导航展开过的 schema
    /// 已经落在缓存里，够用；缓存还没有就返回空表（那一格退化成纯显示，用户先去导航里展开）。
    ///
    /// `catalog` 传库名：PG 是真 schema 层，MySQL / SQLite / DuckDB 的导航把 schema 当 catalog 用。
    fn schemas(&self, id: &str, database: Option<&str>) -> Vec<String> {
        let Some(database) = database.map(str::trim).filter(|name| !name.is_empty()) else {
            return Vec::new();
        };
        let root = self
            .shared
            .project_root()
            .map(|path| path.to_string_lossy().to_string());
        let Some(cache) = database::cache::NavCache::open(id, root.as_deref()) else {
            return Vec::new();
        };
        cache.schemas(database).unwrap_or_default()
    }

    /// 幂等：已经在事务里就直接成功（重复点不该再发一条 `BEGIN`）
    fn begin_transaction(&self, session: &str, conn: &str) -> Result<(), ContractError> {
        if self.in_transaction(session) {
            return Ok(());
        }
        self.tx(session, conn, true)?;
        // 只有引擎回报成功才记位：失败不留下"假事务"
        self.tx_open.borrow_mut().insert(session.to_string());
        Ok(())
    }

    /// 幂等：不在事务里就直接成功（`COMMIT` 没有效果时不该报错打断用户）
    fn commit_transaction(&self, session: &str, conn: &str) -> Result<(), ContractError> {
        if !self.in_transaction(session) {
            return Ok(());
        }
        self.tx(session, conn, false)?;
        self.tx_open.borrow_mut().remove(session);
        Ok(())
    }
}

/// 端点摘要：`db_type|host|port|database` 的 FNV-1a 64。
///
/// 只回答"是不是同一台库"（比较用），不需要密码学强度；选 FNV 是为了与 model 侧锚点同一套
/// 零依赖算法，且跨进程稳定（`DefaultHasher` 有随机种子，不能用）。
fn endpoint_digest(
    db_type: &str,
    host: Option<&str>,
    port: Option<u16>,
    database: Option<&str>,
) -> String {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let port = port.map(|value| value.to_string()).unwrap_or_default();
    let text = format!(
        "{}|{}|{}|{}",
        db_type,
        host.unwrap_or_default(),
        port,
        database.unwrap_or_default()
    );
    let mut hash = OFFSET;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    format!("{hash:016x}")
}

/// 驱动名 → 方言名（口径同旧 `dialect_of_known`；认不出 `None`）
///
/// `pg` 判定必须放在 `postgres` 之后仍安全（两者都映射到 `postgres`），但**不能**放宽成
/// 任意包含匹配：驱动名里带 `pg` 字样的第三方驱动会被误判成 PostgreSQL。
pub(crate) fn dialect_of(driver: &str) -> Option<&'static str> {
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
