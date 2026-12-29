//! 项目服务（M1）：项目增删改查与生命周期编排。
//!
//! 统一收口「项目名册」（全局系统库 `project_info`）与「项目本体」（`.RSmeta`），
//! 供项目管理 UI（选择器 / 新建对话框 / 设置视图）调用。语义见
//! `docs/architecture/project/project-prototype-design.md` §2。
//!
//! 按 GPUI-kit 编码指南「feature crate 组织同一业务能力的 model/service/view/command/dialog」，
//! 本模块与 `models` / `store` / `lock` 同属 `rds-project`；同步入口 + 进程级复用 tokio 运行时
//! （`runtime()` 一次建、终身用，见 P0.3「去重复 Runtime::new」）。

use std::path::{Path, PathBuf};

use engine::migration::{MigrationManager, MigrationType};
use engine::persistence::global_db::{GlobalDatabaseManager, ProjectInfoRecord};

use crate::store::check_project_missing_drivers;
use crate::{AcquireOutcome, LockInfo, ProjectLock, ProjectStore};

/// 项目根下的内部元数据目录（统一来源：`store::RS_META_DIR_NAME`）。
pub use crate::store::RS_META_DIR_NAME;

/// 内置示例项目的目录名（落在 `<RDS_HOME>/data/` 下）。
pub const SAMPLE_PROJECT_DIR_NAME: &str = "示例项目";

/// 内置示例项目的落点：`<RDS_HOME>/data/示例项目`。
///
/// 与自建项目**完全同构**（同一套 `.RSmeta/` + `scratchpad/` + `resources/` + `data/`），
/// 只是默认多一个可连的 `data/sales.sqlite` 和一份开箱草稿。
///
/// 放在 service 而不是 UI：名册的「位置是否在默认目录下」判定也要用它，
/// 而 service 不该反向依赖 `ui`。
pub fn sample_project_dir() -> PathBuf {
    paths::data_dir().join(SAMPLE_PROJECT_DIR_NAME)
}

/// 项目名册条目（视图模型：名册记录 + 运行时探测结果）。
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub path: PathBuf,
    pub status: String,
    pub is_pinned: bool,
    pub created_at: String,
    pub updated_at: String,
    pub last_opened_at: Option<String>,
    /// 磁盘上路径是否仍存在。
    pub path_exists: bool,
    /// 项目根是否**不在默认目录**（`<RDS_HOME>/projects`）下。
    ///
    /// 内置示例项目（`<RDS_HOME>/data/示例项目`）按设计就在外面，不算：
    /// 这个标记只为"老版本建在别处的项目"给一句提示，不是警告。
    pub outside_projects_dir: bool,
    /// 是否已被其他实例占用（`probe` 结果）。
    pub lock: Option<LockInfo>,
    /// 缺失驱动名列表（仅最近列表 / 打开时计算）。
    pub missing_drivers: Vec<String>,
}

/// 新建项目输入。
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct CreateProjectInput {
    pub name: String,
    /// 项目根目录（父目录 + 名称由对话框拼好）。
    pub path: PathBuf,
    pub description: Option<String>,
    /// 是否初始化分析库（`analytics.duckdb`）——恒真于 `ProjectStore::create`，保留开关位。
    pub init_analytics: bool,
    /// 是否创建示例草稿。
    pub sample_drafts: bool,
}

impl CreateProjectInput {
    /// 以必填项构造（其余字段走 builder，保证后续新增字段不破坏调用方）。
    pub fn new(name: impl Into<String>, path: PathBuf) -> Self {
        Self {
            name: name.into(),
            path,
            description: None,
            init_analytics: true,
            sample_drafts: false,
        }
    }

    pub fn with_description(mut self, description: Option<String>) -> Self {
        self.description = description;
        self
    }

    pub fn with_sample_drafts(mut self, sample_drafts: bool) -> Self {
        self.sample_drafts = sample_drafts;
        self
    }
}

/// 目标目录状态（新建项目时的冲突判定）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetDirState {
    /// 目录不存在（可直接创建）。
    Missing,
    /// 目录存在但为空（可创建）。
    Empty,
    /// 目录已是有效项目（应改为打开）。
    ExistingProject,
    /// 目录存在且非空且非项目（阻止创建）。
    NonEmpty,
}

/// 打开项目的结果。
#[non_exhaustive]
pub struct OpenedProject {
    pub store: ProjectStore,
    /// 写锁句柄（只读打开时为 `None`）；`Drop` 即释放。
    pub lock: Option<ProjectLock>,
    pub read_only: bool,
    pub summary: ProjectSummary,
}

impl OpenedProject {
    /// 拆解为各部件（`#[non_exhaustive]` 下跨 crate 无法字面解构时的取用方式）。
    pub fn into_parts(self) -> (ProjectStore, Option<ProjectLock>, bool, ProjectSummary) {
        (self.store, self.lock, self.read_only, self.summary)
    }
}

/// 打开项目的三种结果（供「只读打开 / 仍要打开 / 取消」逃生口使用）。
pub enum OpenOutcome {
    Opened(OpenedProject),
    /// 已被其他实例占用，携带占用者信息。
    Busy(LockInfo),
}

/// 服务入口：要求全局系统库已初始化。
fn manager() -> Result<&'static GlobalDatabaseManager, String> {
    engine::migration::get_global_db_manager()
        .ok_or_else(|| "项目服务未就绪：全局系统库未初始化".to_string())
}

/// 进程级 tokio 运行时（一次建、终身用）。
///
/// P0.3「去重复 Runtime::new」：同步项目服务原本每次调用都 `Runtime::new()`（multi-thread，
/// 每次都 spawn 工作线程池再销毁，比 engine 侧 `acquire_sync` 的短命 current-thread runtime
/// 重一个数量级）。这里改为**进程级 multi-thread 运行时复用**：
/// - 第一次调用时初始化，此后所有 `block_on` 走同一 handle；
/// - 用 multi-thread 而非 current-thread，是因为 `current-thread` 的 `Handle::block_on`
///   不支持多线程并发调用——`cargo test` 并行跑、或 UI 与后台线程同时调用时会冲突；
///   multi-thread 的 `Handle::block_on` 可安全并发。
/// - `worker_threads(2)` 限制常驻 worker 数量（全局库已另有 `rds-global-db` runtime，
///   这里只为同步入口提供驱动器，不铺线程池）。
///
/// 若调用方本身已处于 tokio 运行时上下文（异步路径误用同步 API），返回错误而非 panic，
/// 与 `engine::persistence::GlobalDatabaseManager::acquire_sync` 同一口径。
fn runtime() -> Result<&'static tokio::runtime::Handle, String> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err("已在 tokio 运行时上下文内调用同步项目服务：请改用异步 API".to_string());
    }
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    // 手动「取-设-取」：`OnceLock::get_or_try_init` 仍是 unstable（once_cell_try）。
    // 并发下最多重建一次后丢弃多余的（`set` 失败方），service 调用集中在 UI 线程，竞态可忽略。
    if RUNTIME.get().is_none() {
        let built = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| format!("初始化项目服务运行时失败: {e}"))?;
        let _ = RUNTIME.set(built);
    }
    let rt = RUNTIME.get().expect("runtime 初始化后必然可读");
    Ok(rt.handle())
}

/// 校验项目名称（对话框与重命名共用）。
pub fn validate_project_name(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("项目名称不能为空".to_string());
    }
    if n.chars().count() > 64 {
        return Err("项目名称不能超过 64 个字符".to_string());
    }
    if n.chars().any(|c| "\\/:*?\"<>|".contains(c)) {
        return Err("项目名称不能包含 \\ / : * ? \" < > |".to_string());
    }
    Ok(())
}

/// 判断目录是否是有效项目（只认 `.RSmeta`；`.rdata-station` 旧结构本版起不再识别）。
pub fn is_valid_project(path: &Path) -> bool {
    path.join(RS_META_DIR_NAME).exists()
}

/// 探测目标目录状态。
pub fn inspect_target(path: &Path) -> TargetDirState {
    if !path.exists() {
        return TargetDirState::Missing;
    }
    if is_valid_project(path) {
        return TargetDirState::ExistingProject;
    }
    match std::fs::read_dir(path) {
        Ok(mut entries) => {
            if entries.next().is_none() {
                TargetDirState::Empty
            } else {
                TargetDirState::NonEmpty
            }
        }
        Err(_) => TargetDirState::NonEmpty,
    }
}

// ==================== Read ====================

/// 最近项目（按固定 + 最后打开倒序）。
pub fn list_recent(limit: usize) -> Result<Vec<ProjectSummary>, String> {
    let manager = manager()?;
    let runtime = runtime()?;
    let records = runtime
        .block_on(manager.get_recent_projects(limit))
        .map_err(|e| format!("查询最近项目失败: {e}"))?;
    Ok(records.into_iter().map(|r| summarize(r, true)).collect())
}

/// 全部项目（按固定 + 最后打开倒序）。
pub fn list_all() -> Result<Vec<ProjectSummary>, String> {
    let manager = manager()?;
    let runtime = runtime()?;
    let records = runtime
        .block_on(manager.get_all_projects())
        .map_err(|e| format!("查询项目列表失败: {e}"))?;
    Ok(records.into_iter().map(|r| summarize(r, false)).collect())
}

/// 已移除（软删）项目。
pub fn list_removed() -> Result<Vec<ProjectSummary>, String> {
    let manager = manager()?;
    let runtime = runtime()?;
    let records = runtime
        .block_on(manager.list_removed_projects())
        .map_err(|e| format!("查询已移除项目失败: {e}"))?;
    Ok(records.into_iter().map(|r| summarize(r, false)).collect())
}

/// 名册记录 → 视图模型（`with_drivers` 控制是否做缺失驱动自检，列表页仅最近项计算）。
fn summarize(record: ProjectInfoRecord, with_drivers: bool) -> ProjectSummary {
    let path = PathBuf::from(&record.path);
    let path_exists = path.is_dir();
    let lock = if path_exists {
        ProjectLock::probe(&path).ok().flatten()
    } else {
        None
    };
    let missing_drivers = if with_drivers && path_exists {
        missing_driver_names(&path)
    } else {
        Vec::new()
    };
    let outside_projects_dir = path_exists && outside_default_dir(&path);
    ProjectSummary {
        id: record.id,
        name: record.name,
        description: record.description,
        path,
        status: record.status,
        is_pinned: record.is_pinned,
        created_at: record.created_at,
        updated_at: record.updated_at,
        last_opened_at: record.last_opened_at,
        path_exists,
        outside_projects_dir,
        lock,
        missing_drivers,
    }
}

/// 项目根是否在默认目录之外（示例项目不算）。
///
/// 纯路径比较，不碰磁盘：名册里的 `path` 已经是绝对路径，`starts_with` 足够；
/// 示例项目两侧都试一下 canonicalize（目录可能还没建）。
fn outside_default_dir(path: &Path) -> bool {
    if path.starts_with(paths::projects_dir()) {
        return false;
    }
    let sample = sample_project_dir();
    let same = match (path.canonicalize(), sample.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => path == sample,
    };
    !same
}

fn missing_driver_names(path: &Path) -> Vec<String> {
    let Ok(runtime) = runtime() else {
        return Vec::new();
    };
    match runtime.block_on(check_project_missing_drivers(path)) {
        Ok(list) => list.into_iter().map(|d| d.driver_name).collect(),
        Err(_) => Vec::new(),
    }
}

// ==================== Create ====================

/// 新建项目：建 `.RSmeta` → 迁移 project.db / analytics.duckdb → 登记名册 → 驱动自检。
pub fn create(input: CreateProjectInput) -> Result<ProjectSummary, String> {
    validate_project_name(&input.name)?;

    match inspect_target(&input.path) {
        TargetDirState::ExistingProject => {
            return Err("该目录已是项目，请直接打开".to_string());
        }
        TargetDirState::NonEmpty => {
            return Err("目录非空，请选择空目录".to_string());
        }
        TargetDirState::Missing | TargetDirState::Empty => {}
    }

    let name = input.name.trim().to_string();
    let store =
        ProjectStore::create(&name, &input.path).map_err(|e| format!("创建项目失败: {e}"))?;
    // `sample_drafts` 以前是死字段（只存不用）：现在真正落地成草稿箱里的一份草稿。
    // 失败不阻断创建（示例草稿只是开箱体验，缺了也能用）。
    if input.sample_drafts
        && let Err(e) = ensure_sample_draft(&input.path)
    {
        tracing::warn!("写入示例草稿失败：{e}");
    }
    if input.description.is_some() {
        // ProjectStore::create 后补写描述（保持单一写入入口）。
        // 失败不阻断创建，仅记录。
        let mut store = store;
        let desc = input.description.clone();
        if let Err(e) = store.update_info(|info| info.description = desc.clone()) {
            tracing::warn!("写入项目描述失败: {e}");
        }
        return register_and_summarize(store.info());
    }
    register_and_summarize(store.info())
}

/// 登记名册（upsert）并返回视图模型。
fn register_and_summarize(info: &crate::ProjectInfo) -> Result<ProjectSummary, String> {
    let manager = manager()?;
    let runtime = runtime()?;
    let path_str = info
        .path
        .local_path()
        .map(|p| p.to_string_lossy().to_string());
    let Some(path_str) = path_str else {
        return Err("项目路径无效".to_string());
    };
    runtime
        .block_on(manager.save_project_info_smart(
            &info.id,
            &info.name,
            info.description.as_deref(),
            &path_str,
            "active",
            None,
        ))
        .map_err(|e| format!("登记项目失败: {e}"))?;

    let records = runtime
        .block_on(manager.get_all_projects())
        .map_err(|e| format!("回读项目失败: {e}"))?;
    records
        .into_iter()
        .find(|r| r.id == info.id)
        .map(|r| summarize(r, true))
        .ok_or_else(|| "项目登记后未找到记录".to_string())
}

// ==================== Sample ====================

/// 示例项目自带业务库的文件名（落在 `<root>/data/` 下）。
///
/// 只保留**一个**可直接连的示例库：示例项目不预置 DuckDB 业务库（要对照方言请自建连接），
/// 也不往全局连接里塞东西——它是这个项目自己的 `P_` 连接。
pub const SAMPLE_SQLITE_FILE: &str = "sales.sqlite";

/// 示例草稿：草稿箱模块根下（`<root>/scratchpad/welcome.sql`）。
///
/// 草稿箱的扫描根是 `scratchpad::MODULE_DIR_NAME`（`<root>/scratchpad/`），
/// 写到项目根不算草稿——`create_sample` 以前就是这么写的，于是示例项目打开后
/// 草稿箱是空的（2026-11-27 用户实测发现）。
pub const SAMPLE_DRAFT_REL: &str = "scratchpad/welcome.sql";

const SAMPLE_DRAFT_SQL: &str = r"-- RdataStation 示例项目 · 开箱草稿
-- 数据源（导航树 → 项目连接）：
--   示例 SQLite（销售库）  →  data/sales.sqlite（customers 6 行 / orders 12 行）
-- 选中这个连接，再执行下面这条。
select * from orders order by order_id;
";

/// 示例连接 id（固定 → 重复调用是覆盖，不是新增）。
///
/// 它是**项目连接**（`P_` 前缀，落在本项目 `.RSmeta/project.db` 的 `connections` 表），
/// 不会污染全局连接列表，也不会出现在自建项目里。
pub const SAMPLE_SQLITE_CONN: &str = "P_conn_sample_sales";

const SAMPLE_SQLITE_SQL: &str = r"
CREATE TABLE IF NOT EXISTS customers (
    customer_id INTEGER PRIMARY KEY,
    name        TEXT NOT NULL,
    segment     TEXT,
    country     TEXT,
    city        TEXT
);
CREATE TABLE IF NOT EXISTS orders (
    order_id    INTEGER PRIMARY KEY,
    customer_id INTEGER NOT NULL,
    region      TEXT,
    amount      DECIMAL(12,2),
    status      TEXT,
    created_at  TEXT
);
DELETE FROM customers;
DELETE FROM orders;
INSERT INTO customers VALUES (101,'张伟','企业','中国','上海');
INSERT INTO customers VALUES (102,'李娜','个人','中国','北京');
INSERT INTO customers VALUES (103,'Alice Chen','企业','美国','New York');
INSERT INTO customers VALUES (104,'王强','个人','中国','深圳');
INSERT INTO customers VALUES (105,'Bob Miller','企业','德国','Berlin');
INSERT INTO customers VALUES (106,'赵敏','个人','中国','成都');
INSERT INTO orders VALUES (1,101,'华东',1299.00,'paid','2026-08-01 09:12:44');
INSERT INTO orders VALUES (2,102,'华北',88.50,'paid','2026-08-01 09:15:02');
INSERT INTO orders VALUES (3,103,'北美',2450.00,'pending','2026-08-02 11:03:19');
INSERT INTO orders VALUES (4,104,'华南',560.00,'paid','2026-08-03 14:22:51');
INSERT INTO orders VALUES (5,101,'华东',320.00,'refunded','2026-08-04 08:40:10');
INSERT INTO orders VALUES (6,105,'欧洲',7800.00,'paid','2026-08-05 16:05:33');
INSERT INTO orders VALUES (7,106,'西南',150.00,'paid','2026-08-06 10:30:00');
INSERT INTO orders VALUES (8,102,'华北',990.00,'pending','2026-08-07 13:47:28');
INSERT INTO orders VALUES (9,103,'北美',3100.00,'paid','2026-08-08 09:02:15');
INSERT INTO orders VALUES (10,104,'华南',210.00,'paid','2026-08-09 17:55:42');
INSERT INTO orders VALUES (11,105,'欧洲',520.00,'refunded','2026-08-10 12:18:03');
INSERT INTO orders VALUES (12,106,'西南',880.00,'paid','2026-08-11 15:33:27');
";

/// 生成示例项目自带的业务库：`data/sales.sqlite`（一个库两张表，12 行订单）。
///
/// 幂等：`CREATE TABLE IF NOT EXISTS` + 先清后插；重复调用不会翻倍。
pub fn ensure_sample_data(root: &Path) -> Result<(), String> {
    let data = root.join("data");
    std::fs::create_dir_all(&data).map_err(|e| format!("创建示例数据目录失败: {e}"))?;

    let sqlite_path = data.join(SAMPLE_SQLITE_FILE);
    let sqlite = rusqlite::Connection::open(&sqlite_path)
        .map_err(|e| format!("打开示例 SQLite 失败: {e}"))?;
    sqlite
        .execute_batch(SAMPLE_SQLITE_SQL)
        .map_err(|e| format!("写入示例 SQLite 失败: {e}"))?;
    Ok(())
}

/// 把示例业务库登记成**本项目自己的连接**（`P_` 前缀，落 `.RSmeta/project.db`）。
///
/// 三条口径：
/// - **不进全局连接列表**：示例库是示例项目的一部分，删项目即消失，不该污染全局名册；
/// - **只有示例项目有**：`prepare_sample_project` 只在示例项目上调用，自建项目默认没有任何连接；
/// - 登记后再登记成项目源（`analysis_sources`），源段可直接用。
pub fn ensure_sample_connections(root: &Path) -> Result<(), String> {
    use engine::persistence::ProjectDatabaseManager;
    use engine::persistence::project_connection_store::{
        ProjectConnection, ProjectConnectionStore,
    };

    let path = root.join("data").join(SAMPLE_SQLITE_FILE);
    if !path.is_file() {
        return Err(format!("示例业务库不存在：{}", path.display()));
    }
    let name = "示例 SQLite（销售库）";
    let rt = runtime()?;
    rt.block_on(async {
        let manager = ProjectDatabaseManager::open(root, 2)
            .await
            .map_err(|e| format!("打开项目库失败: {e}"))?;
        let store = ProjectConnectionStore::new(std::sync::Arc::new(manager));
        // 幂等：已经登记过就只更新指向的文件（项目可能被挪过），不重复插入。
        let existing = store
            .get_connection(SAMPLE_SQLITE_CONN)
            .await
            .map_err(|e| format!("读取示例连接失败: {e}"))?;
        if existing.is_some() {
            return Ok(());
        }
        store
            .create_connection(&ProjectConnection {
                id: SAMPLE_SQLITE_CONN.to_string(),
                name: name.to_string(),
                driver: "sqlite".to_string(),
                host: None,
                port: None,
                database: Some(path.to_string_lossy().to_string()),
                schema_name: None,
                username: None,
                password_encrypted: None,
                options: None,
                tags: Some(r#"["sample"]"#.to_string()),
                metadata_path: None,
                is_active: true,
                server_version: None,
                description: Some("RdataStation 示例项目自带".to_string()),
                driver_id: Some("sqlite".to_string()),
                environment_id: None,
                auth_config_id: None,
                auth_method: None,
                network_config_id: None,
                network_refs: None,
                driver_properties: None,
                advanced_options: None,
                created_at: String::new(),
                updated_at: String::new(),
            })
            .await
            .map_err(|e| format!("登记示例连接「{name}」失败: {e}"))
    })?;

    // 登记成项目源（`analysis_sources`）：源段直接可用、别名稳定。
    // 登记只是意图；挂载与否是会话事实。幂等（已登记就不重复写），失败只记日志。
    if let Err(e) =
        engine::analysis::registration::ensure_conn_registered(root, SAMPLE_SQLITE_CONN, name)
    {
        tracing::warn!("示例连接「{name}」登记为项目源失败：{e}");
    }
    Ok(())
}

/// 示例草稿：写进草稿箱模块根本（`<root>/scratchpad/welcome.sql`），幂等。
///
/// **已存在就不覆盖**——用户可能已经改过这份草稿，每次进入示例项目只负责"有"，
/// 不负责"还原"。目录不存在时一并建出来（新建项目走 `ProjectStore::create` 时
/// 并不建 `scratchpad/`）。
pub fn ensure_sample_draft(root: &Path) -> Result<(), String> {
    let draft = root.join(SAMPLE_DRAFT_REL);
    if draft.is_file() {
        return Ok(());
    }
    if let Some(parent) = draft.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        return Err(format!("创建草稿箱目录失败: {e}"));
    }
    std::fs::write(&draft, SAMPLE_DRAFT_SQL).map_err(|e| format!("写入示例草稿失败: {e}"))
}

/// 示例项目一整套准备（数据 + 连接 + 草稿）。失败只记日志，不阻断打开。
pub fn prepare_sample_project(root: &Path) {
    if let Err(e) = ensure_sample_data(root) {
        tracing::warn!("示例项目业务数据准备失败：{e}");
        return;
    }
    if let Err(e) = ensure_sample_connections(root) {
        tracing::warn!("示例项目连接登记失败：{e}");
    }
    if let Err(e) = ensure_sample_draft(root) {
        tracing::warn!("示例项目草稿准备失败：{e}");
    }
}

// ==================== Open / Close ====================

/// 打开项目：校验结构 → 抢项目锁 → 载入 → 更新最后打开时间。
pub fn open(root: &Path) -> Result<OpenOutcome, String> {
    if !root.is_dir() {
        return Err(format!("项目路径不存在: {}", root.display()));
    }
    // I4：数据根不是项目。先给一句能看懂的话，再落到"结构不完整"的通用错误上——
    // 这两条永远同时成立（数据根没有 `.RSmeta`），但报错信息的好坏差很多。
    if paths::selfcheck::looks_like_data_root(root) {
        return Err(format!(
            "这个目录是数据根（RDS_HOME），不是项目目录：{}\n请选择 {} 下的具体项目",
            root.display(),
            paths::projects_dir().display()
        ));
    }
    if !is_valid_project(root) {
        return Err(format!(
            "项目结构不完整（缺少 {}）: {}",
            RS_META_DIR_NAME,
            root.display()
        ));
    }

    // 抢锁：被占用则交回调用方决定（只读 / 仍要 / 取消）。
    match ProjectLock::acquire(root).map_err(|e| format!("获取项目锁失败: {e}"))? {
        AcquireOutcome::Busy(info) => Ok(OpenOutcome::Busy(info)),
        AcquireOutcome::Acquired(lock) => {
            let opened = load_and_register(root, Some(lock), false)?;
            Ok(OpenOutcome::Opened(opened))
        }
    }
}

/// 只读打开：不获取写锁（逃生口「只读打开」）。
pub fn open_read_only(root: &Path) -> Result<OpenedProject, String> {
    if !is_valid_project(root) {
        return Err(format!("项目结构不完整: {}", root.display()));
    }
    load_and_register(root, None, true)
}

/// 载入项目并登记/更新名册（打开路径的公共部分）。
fn load_and_register(
    root: &Path,
    lock: Option<ProjectLock>,
    read_only: bool,
) -> Result<OpenedProject, String> {
    let store = ProjectStore::load(root).map_err(|e| format!("加载项目失败: {e}"))?;
    // 「最后打开时间」是名册字段（用户视角），由下面 `open_project_by_path` 落库；
    // `project.json` 只存身份四项，这里不再为打开动作改写项目文件。

    let info = store.info().clone();
    let manager = manager()?;
    let runtime = runtime()?;
    let path_str = root.to_string_lossy().to_string();
    let existing = runtime
        .block_on(manager.open_project_by_path(&path_str))
        .map_err(|e| format!("更新项目打开记录失败: {e}"))?;
    if existing.is_none() {
        runtime
            .block_on(manager.save_project_info_smart(
                &info.id,
                &info.name,
                info.description.as_deref(),
                &path_str,
                "active",
                None,
            ))
            .map_err(|e| format!("登记项目失败: {e}"))?;
        // 二次打开以写入 last_opened_at，使其进入最近列表。
        let _ = runtime.block_on(manager.open_project_by_path(&path_str));
    }

    let records = runtime
        .block_on(manager.get_all_projects())
        .map_err(|e| format!("回读项目失败: {e}"))?;
    let summary = records
        .into_iter()
        .find(|r| r.id == info.id)
        .map(|r| summarize(r, true))
        .ok_or_else(|| "项目登记后未找到记录".to_string())?;

    Ok(OpenedProject {
        store,
        lock,
        read_only,
        summary,
    })
}

/// 关闭项目：释放锁（`ProjectLock::release`）。
pub fn close(opened: OpenedProject) {
    if let Some(lock) = opened.lock {
        let _ = lock.release();
    }
}

// ==================== Update ====================

/// 重命名（仅显示名 + 描述）：同步名册与项目 `project.json`。
pub fn update_meta(
    id: &str,
    root: &Path,
    name: &str,
    description: Option<&str>,
) -> Result<(), String> {
    validate_project_name(name)?;
    let manager = manager()?;
    let runtime = runtime()?;
    runtime
        .block_on(manager.update_project_info(id, name.trim(), description))
        .map_err(|e| format!("更新项目信息失败: {e}"))?;

    // 同步项目本体（project.json / project.db）；失败仅告警，不阻断名册更新。
    if is_valid_project(root) {
        match ProjectStore::load(root) {
            Ok(mut store) => {
                let name = name.trim().to_string();
                let desc = description.map(|s| s.to_string());
                if let Err(e) = store.update_info(|info| {
                    info.name = name.clone();
                    info.description = desc.clone();
                }) {
                    tracing::warn!("同步项目 project.json 失败: {e}");
                }
            }
            Err(e) => tracing::warn!("加载项目以同步重命名失败: {e}"),
        }
    }
    Ok(())
}

/// 固定 / 取消固定。
pub fn set_pinned(id: &str, pinned: bool) -> Result<(), String> {
    let manager = manager()?;
    let runtime = runtime()?;
    runtime
        .block_on(manager.set_project_pinned(id, pinned))
        .map_err(|e| format!("更新固定状态失败: {e}"))
}

/// 归档 / 取消归档（`ProjectStatus::Active ↔ Archived`）。
pub fn set_archived(id: &str, root: &Path, archived: bool) -> Result<(), String> {
    let status = if archived { "archived" } else { "active" };
    let manager = manager()?;
    let runtime = runtime()?;
    let path_str = root.to_string_lossy().to_string();
    // 复用 upsert，仅改状态；`name` / `description` 从名册原值回填，
    // 避免"只切个归档开关"把用户的显示名与备注冲掉（upsert 是整行 UPDATE）。
    let existing = runtime
        .block_on(manager.get_project_by_id(id))
        .map_err(|e| format!("读取项目名册失败: {e}"))?;
    let (name, description) = match existing {
        Some(r) => (r.name, r.description),
        None => (
            root.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            None,
        ),
    };
    runtime
        .block_on(manager.save_project_info_smart(
            id,
            &name,
            description.as_deref(),
            &path_str,
            status,
            None,
        ))
        .map_err(|e| format!("更新归档状态失败: {e}"))?;
    Ok(())
}

// ==================== 默认连接（U3） ====================

/// 读取项目默认连接：`.RSmeta/config/settings.json` 的 `default_connection_id`。
///
/// `None` = 不设默认（新建项目的初始态，不是错误）。
pub fn load_default_connection(root: &Path) -> Result<Option<String>, String> {
    if !is_valid_project(root) {
        return Ok(None);
    }
    let mut store = ProjectStore::load(root).map_err(|e| format!("加载项目配置失败: {e}"))?;
    let config = store
        .load_config()
        .map_err(|e| format!("读取项目配置失败: {e}"))?;
    Ok(config.default_connection_id)
}

/// 写入项目默认连接（U3）：空值 = 不设默认（写回 `null`）。
///
/// 只动项目本体的 `settings.json`；不在名册上记账（默认连接是项目内部偏好，不参与列表）。
pub fn save_default_connection(root: &Path, connection_id: Option<&str>) -> Result<(), String> {
    let mut store = ProjectStore::load(root).map_err(|e| format!("加载项目失败: {e}"))?;
    let connection_id = connection_id.map(str::to_string);
    store
        .update_config(|config| config.default_connection_id = connection_id)
        .map_err(|e| format!("保存默认连接失败: {e}"))
}

// ==================== Delete ====================

/// 软删：移出名册（磁盘保留，可经 `restore` 找回）。
pub fn soft_remove(id: &str) -> Result<(), String> {
    let manager = manager()?;
    let runtime = runtime()?;
    runtime
        .block_on(manager.soft_delete_project(id))
        .map_err(|e| format!("移除项目失败: {e}"))
}

/// 恢复被软删的项目。
pub fn restore(id: &str) -> Result<(), String> {
    let manager = manager()?;
    let runtime = runtime()?;
    runtime
        .block_on(manager.restore_project(id))
        .map_err(|e| format!("恢复项目失败: {e}"))
}

/// 硬删：删除项目内部元数据 `.RSmeta`（保留用户文件），并清理名册登记。
///
/// 删除前应由 UI 完成「输入项目名」二次确认；调用方须保证项目已关闭（锁已释放）。
pub fn delete_disk(id: &str, root: &Path) -> Result<(), String> {
    let meta_dir = root.join(RS_META_DIR_NAME);
    if meta_dir.exists() {
        std::fs::remove_dir_all(&meta_dir)
            .map_err(|e| format!("删除项目元数据失败（{}）: {e}", meta_dir.display()))?;
    }
    let manager = manager()?;
    let runtime = runtime()?;
    runtime
        .block_on(manager.delete_project_info(id))
        .map_err(|e| format!("清理项目登记失败: {e}"))?;
    Ok(())
}

/// 移除名册登记但不动磁盘（用于路径已失效的项目「移出列表」）。
pub fn forget(id: &str) -> Result<(), String> {
    let manager = manager()?;
    let runtime = runtime()?;
    runtime
        .block_on(manager.delete_project_info(id))
        .map_err(|e| format!("移出列表失败: {e}"))
}

/// 会话解析用：是否已有可用项目（供 `project_session` 收敛）。
pub fn has_recent_available() -> bool {
    list_recent(1)
        .map(|v| v.iter().any(|p| p.path_exists))
        .unwrap_or(false)
}

/// 重新定位：旧路径失效时，把项目指到新目录（**只改名册**）。
///
/// `project.json` 不存路径（schema 2），打开时的实际路径就是权威；这里无需改写
/// 项目文件，只更新名册 `path`，并保留原有 `status`（归档态不能被"重新定位"冲掉）。
pub fn relocate(id: &str, new_root: &Path) -> Result<(), String> {
    if !is_valid_project(new_root) {
        return Err(format!(
            "目标目录不是有效项目（缺少 {}）: {}",
            RS_META_DIR_NAME,
            new_root.display()
        ));
    }
    let store = ProjectStore::load(new_root).map_err(|e| format!("加载项目失败: {e}"))?;
    let info = store.info().clone();

    let manager = manager()?;
    let runtime = runtime()?;
    let status = runtime
        .block_on(manager.get_project_by_id(id))
        .ok()
        .flatten()
        .map(|r| r.status)
        .unwrap_or_else(|| "active".to_string());
    let path_str = new_root.to_string_lossy().to_string();
    runtime
        .block_on(manager.save_project_info_smart(
            id,
            &info.name,
            info.description.as_deref(),
            &path_str,
            &status,
            None,
        ))
        .map_err(|e| format!("更新名册路径失败: {e}"))?;
    Ok(())
}

/// 项目版本台账行（只读展示）。
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ProjectVersionRow {
    pub id: String,
    pub parent_id: Option<String>,
    pub message: String,
    pub created_by: Option<String>,
    pub created_at: String,
}

/// 确保项目元数据库存在且迁移到最新（项目版本表可能需要补齐）。
fn ensure_project_meta(root: &Path) -> Result<std::path::PathBuf, String> {
    let db_path = paths::ProjectPaths::new(root).project_db();
    if !db_path.exists() {
        return Err(format!("项目元数据库不存在: {}", db_path.display()));
    }
    MigrationManager::new()
        .migrate(&db_path, MigrationType::ProjectMeta)
        .map_err(|e| format!("项目迁移失败: {e}"))?;
    Ok(db_path)
}

/// 列出项目版本（新的在前）。
pub fn list_versions(root: &Path) -> Result<Vec<ProjectVersionRow>, String> {
    let db_path = ensure_project_meta(root)?;
    let conn = rusqlite::Connection::open(&db_path).map_err(|e| format!("打开项目库失败: {e}"))?;
    let mut stmt = conn
        .prepare(
            "SELECT id, parent_id, message, created_by, created_at \
             FROM project_versions ORDER BY created_at DESC",
        )
        .map_err(|e| format!("查询版本失败: {e}"))?;
    let rows = stmt
        .query_map([], |r| {
            Ok(ProjectVersionRow {
                id: r.get(0)?,
                parent_id: r.get(1).ok(),
                message: r.get(2)?,
                created_by: r.get(3).ok(),
                created_at: r.get(4)?,
            })
        })
        .map_err(|e| format!("读取版本失败: {e}"))?;
    Ok(rows.flatten().collect())
}

/// 创建版本快照（手动记录）。
pub fn create_version(root: &Path, message: &str) -> Result<(), String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("版本说明不能为空".to_string());
    }
    let db_path = ensure_project_meta(root)?;
    let conn = rusqlite::Connection::open(&db_path).map_err(|e| format!("打开项目库失败: {e}"))?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO project_versions (id, parent_id, message, created_by, created_at) \
         VALUES (?1, NULL, ?2, NULL, ?3)",
        rusqlite::params![id, message, now],
    )
    .map_err(|e| format!("写入版本失败: {e}"))?;
    Ok(())
}

/// 删除一条版本台账记录（按 `project_versions.id`）。
///
/// 只删台账行：快照内容本就未落盘（`create_version` 只记说明与时间），没有
/// 需要一并清理的物理数据。先把指向它的 `parent_id` 置空再删，避免留下悬空
/// 引用（当前 `create_version` 恒写 `NULL`，但台账允许外部写入 parent）。
pub fn delete_version(root: &Path, id: &str) -> Result<(), String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("版本 id 不能为空".to_string());
    }
    let db_path = ensure_project_meta(root)?;
    let conn = rusqlite::Connection::open(&db_path).map_err(|e| format!("打开项目库失败: {e}"))?;
    conn.execute(
        "UPDATE project_versions SET parent_id = NULL WHERE parent_id = ?1",
        rusqlite::params![id],
    )
    .map_err(|e| format!("解除版本引用失败: {e}"))?;
    let removed = conn
        .execute(
            "DELETE FROM project_versions WHERE id = ?1",
            rusqlite::params![id],
        )
        .map_err(|e| format!("删除版本失败: {e}"))?;
    if removed == 0 {
        return Err(format!("版本记录不存在: {id}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_name_rules() {
        assert!(validate_project_name("营销分析").is_ok());
        assert!(validate_project_name("  ").is_err());
        assert!(validate_project_name("a/b").is_err());
        assert!(validate_project_name("a:b").is_err());
        assert!(validate_project_name(&"x".repeat(65)).is_err());
        assert!(validate_project_name(&"x".repeat(64)).is_ok());
    }

    #[test]
    fn inspect_target_states() {
        let base = std::env::temp_dir().join(format!("rds_proj_svc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);

        // 不存在 → Missing
        assert_eq!(inspect_target(&base), TargetDirState::Missing);

        // 空目录 → Empty
        std::fs::create_dir_all(&base).expect("mkdir");
        assert_eq!(inspect_target(&base), TargetDirState::Empty);

        // 含 .RSmeta → ExistingProject
        std::fs::create_dir_all(base.join(RS_META_DIR_NAME)).expect("mkdir meta");
        assert_eq!(inspect_target(&base), TargetDirState::ExistingProject);
        assert!(is_valid_project(&base));

        // 非空非项目 → NonEmpty
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("mkdir2");
        std::fs::write(base.join("a.txt"), "x").expect("write");
        assert_eq!(inspect_target(&base), TargetDirState::NonEmpty);

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 名册的「位置提示」判据：默认目录内 / 示例项目 / 别处，三档各归各位。
    ///
    /// 这是纯路径判断（不碰磁盘），所以测试不需要真建目录；关键是不能把示例项目
    /// 也标成"在外面"——它按设计就在 `data/` 下，标了就成天天响的假提示。
    #[test]
    fn outside_default_dir_separates_projects_sample_and_elsewhere() {
        assert!(
            !outside_default_dir(&paths::projects_dir().join("alpha")),
            "默认父目录下的项目不提示"
        );
        assert!(
            !outside_default_dir(&sample_project_dir()),
            "内置示例项目在 data/ 下是设计如此，不算"
        );
        assert!(
            outside_default_dir(Path::new("D:/data/A1/A1")),
            "别处的老项目要提示"
        );
        assert!(
            outside_default_dir(&paths::data_dir().join("自建的同名项目")),
            "名字像示例项目但路径不同 -> 别处，仍要提示"
        );
    }
}
