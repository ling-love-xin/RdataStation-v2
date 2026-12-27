//! 分析实例 · 会话层。
//!
//! **形态**（2026-11-26 用户裁决，替代"多实例各一条连接"）：
//!
//! - 一个进程内**只有一个分析实例**（2026-12-10 起"根即文件"）：根连接是
//!   `<项目>/.RSmeta/analytics.duckdb`（catalog 名 `analytics`），另 `ATTACH ':memory:' AS memory`
//!   承接临时结果；全局库 `rds_global` **已退役**（全局表资产改 CAS parquet），源 `ATTACH`
//!   别名都挂在同一个根上，**实例级共享**；
//! - 每个 SQL 编辑器 = 这个实例上的**一条会话**（`Connection::try_clone()`，实测可用）：
//!   catalog 看得到，`TEMP` 表**会话级不可见**（DuckDB 语义，不是我们的限制）；
//! - 会话之间不通信：A 里写的**持久**表，B 里刷新后才出现；A 里的 `TEMP` 表，B 永远看不到；
//! - 需要跨会话共享的临时结果放 `rds_tmp` 这一层 schema（实例级），由
//!   [`AnalysisInstance::register_temp`] 登记，**只登记不静默删**，清理走
//!   [`AnalysisInstance::drop_temp`]（面板给手动入口）。
//!
//! 为什么不是每个编辑器一条内存库：那样结果集表与联邦源根本不在一个实例里，
//! 「结果集表 JOIN mysql_src」会直接报 Catalog Error（这是第 ⑪ 条遗留的真因）。
//!
//! **保护**（共享一个实例的代价，必须有）：
//! 1. 写语句走单写者车道 [`AnalysisInstance::write_lane`]，读并发不排队；
//! 2. 每句都有超时，超了调**本会话**的 `InterruptHandle`（不打断别人的语句）；
//! 3. 内存上限由 `DuckDBManager::configure_connection` 统一设（默认 2GB / 环境变量可覆盖）；
//! 4. 任何一句话失败只影响本会话，实例不跟着倒（错误不跨会话传播）。
//!
//! 这里的 API 只做「实例 / 会话 / 车道 / 登记」四件事；挂载源的 SQL 仍由
//! `federation::session` 提供，避免两处各写一套 `ATTACH`。

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use duckdb::{Connection, InterruptHandle};

use super::accel::run_sql_on;
use super::manager::DuckDBManager;
use super::temp_table::temp_schema::{SHARED_MAIN_PATH, SHARED_TEMP_PATH, ensure_shared_schema};
use shared::error::CoreError;

/// 实例级共享临时结果所在的 schema（跨会话可见，手动清理）。
pub const SHARED_TEMP_SCHEMA: &str = "rds_tmp";

/// 单句默认超时（毫秒）。超时只中断**这一条会话**上的语句。
pub const DEFAULT_STATEMENT_TIMEOUT_MS: u64 = 30_000;

/// 不能拿来当源别名的名字（挂了它就盖住底座 / 系统 catalog）。
pub const RESERVED_ALIASES: &[&str] = &[
    "memory",
    "system",
    "temp",
    "main",
    "analytics",
    "rds_global",
    "rds_tmp",
    "information_schema",
    "pg_catalog",
];

/// 一条会话的对外摘要（**纯内存读**，界面可直接拿它渲染）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    pub label: String,
    /// 归属：文档 id / owner 之类的调用方口径，引擎不解释它
    pub owner: String,
    /// 会话角色（用户 / 进程 / 系统）；健康度面板按它给行分类
    pub role: SessionRole,
    pub created_at_ms: u64,
    pub last_used_ms: u64,
    pub queries: u64,
    pub open: bool,
    /// 当前是否有一条语句在执行（含等待写车道的时间窗）
    pub running: bool,
    /// 正在执行的语句开头（最多 [`RUNNING_SQL_HEAD_CHARS`] 字）；空闲时为 `None`
    pub current_sql: Option<String>,
    /// 这条语句开始执行的时刻（毫秒时间戳）；空闲时为 `None`
    pub running_since_ms: Option<u64>,
}

/// 正在执行的一条语句：只留开头若干字，避免长脚本常驻内存。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningQuery {
    pub sql: String,
    pub started_at_ms: u64,
}

/// `RunningQuery::sql` 保留的最多字数（按字符计，不是字节）。
pub const RUNNING_SQL_HEAD_CHARS: usize = 200;

/// 会话角色：决定它能不能绕过「分类不了就拒」的写闸门。
///
/// 口径：归档快照 `rds_archive` 对**所有**角色只读；用户编辑器 / 进程面还额外拒绝
/// 分类不了的语句（`ATTACH` / `INSTALL` / `EXPORT` …），只有系统会话（引擎自己的
/// 迁移与资产动作）走这些写法。角色不是权限系统，只是把「谁能逃过保守判定」收在
/// 一个可审计的枚举里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionRole {
    /// 用户 SQL 编辑器 / 文档会话：可写项目库与临时表。
    User,
    /// 进程面（导出 / 洞察取样）：可写临时表与项目库。
    Process,
    /// 系统会话：引擎迁移 / 资产动作的通道，写闸门放行分类不了的语句。
    System,
}

/// `rds_tmp` 里一件被登记过的临时结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TempEntry {
    /// `rds_tmp` 下的表名
    pub name: String,
    /// 谁建的（会话 id 或调用方口径）
    pub created_by: String,
    /// 一句话说明（面板提示用，例如「结果集 3 行 · 12 列」）
    pub note: String,
    pub created_at_ms: u64,
    /// 最后被读的时间（只用于展示"多久没用了"，**不作为自动删的依据**）
    pub last_read_ms: u64,
}

/// 别名登记：一个实例里别名必须唯一，**冲突即失败**（不改名让位）。
///
/// 让位（`mysql_src_2`）会让同一份 SQL 在不同时刻指向不同的库——别名是用户 SQL 的契约，
/// 系统无权改它（`catalog-context-model.md` §2.3）。同一条源重复申请是幂等。
#[derive(Debug, Default, Clone)]
struct MountRegistry {
    /// 实际别名 → 源连接 id
    aliases: HashMap<String, String>,
}

impl MountRegistry {
    /// 申请一个别名：空名 / 保留名 / 已被**别的**源占用 → 一律报错并点名占用者。
    fn reserve(&mut self, wanted: &str, conn_id: &str) -> Result<String, String> {
        let base = wanted.trim();
        if base.is_empty() {
            return Err("源别名不能为空".to_string());
        }
        if RESERVED_ALIASES.contains(&base) {
            return Err(format!(
                "别名 {base} 是底座 / 系统 catalog 的名字，换一个（建议用连接名）"
            ));
        }
        if let Some(existing) = self.aliases.get(base) {
            if existing == conn_id {
                // 同一条源重复申请：幂等（重挂 / 二次打开面板不该报冲突）
                return Ok(base.to_string());
            }
            return Err(format!(
                "别名 {base} 已被连接 {existing} 占用；换一个别名，或先卸掉那条源"
            ));
        }
        self.aliases.insert(base.to_string(), conn_id.to_string());
        Ok(base.to_string())
    }

    fn release(&mut self, alias: &str) {
        self.aliases.remove(alias);
    }

    /// 这个别名此刻归谁（纯内存读；没人占就是 `None`）
    fn owner_of(&self, alias: &str) -> Option<&String> {
        self.aliases.get(alias)
    }
}

struct InstanceState {
    sessions: HashMap<String, Arc<AnalysisSession>>,
    /// owner（文档 / 源连接 / 通道）→ 会话 id：同一 owner 再要会话时复用同一条，
    /// 这样"同一份文档两次执行"不会每次都换一条 `TEMP` 世界
    owners: HashMap<String, String>,
    /// 源连接 id → (实际挂载别名, 源的命名口径)。别名由 [`MountRegistry`] 单点保证唯一
    /// （冲突即失败，不再有后缀别名）；界面要按这个查表，限定名要按这个 kind 拼。
    conn_alias: HashMap<String, (String, crate::duckdb::accel::AccelKind)>,
    mounts: MountRegistry,
    temps: Vec<TempEntry>,
    next_session: u64,
}

/// 分析实例：进程内一份，持有控制连接与全部会话。
pub struct AnalysisInstance {
    /// 控制连接：建会话、挂载底座、`rds_tmp` 维护。**不承载用户查询**。
    control: Mutex<Connection>,
    write_lane: Mutex<()>,
    state: Mutex<InstanceState>,
    /// 每句默认超时（毫秒；**0 = 不限时**）。可运行时改（设置页「语句超时」→ 这里），
    /// 所以是原子量而不是普通字段：会话 `run` 每次都现读。
    timeout_ms: AtomicU64,
    /// 内存库统一前缀，测试用它区分不同实例（生产恒为 `analysis`）
    tag: String,
}

impl std::fmt::Debug for AnalysisInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.state.lock();
        f.debug_struct("AnalysisInstance")
            .field("tag", &self.tag)
            .field(
                "sessions",
                &state.as_ref().map(|s| s.sessions.len()).unwrap_or(0),
            )
            .field("temps", &state.as_ref().map(|s| s.temps.len()).unwrap_or(0))
            .finish()
    }
}

impl SessionRole {
    /// 给错误文案用的角色名。
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "用户",
            Self::Process => "进程",
            Self::System => "系统",
        }
    }
}

/// 一条会话：`try_clone` 出来的第二连接，catalog 共享、`TEMP` 独占。
pub struct AnalysisSession {
    id: String,
    label: String,
    owner: String,
    conn: Arc<Mutex<Connection>>,
    interrupt: Arc<InterruptHandle>,
    running: AtomicBool,
    closed: AtomicBool,
    created_at_ms: AtomicU64,
    last_used_ms: AtomicU64,
    queries: AtomicU64,
    /// 本会话最近一次挂载的结果（逐源状态：`Ready` / `Failed` 的原话都在这里）。
    ///
    /// 为什么要存：`ATTACH` 出去以后，某条源为什么不可用只有挂载那一步知道；
    /// 面板 / 全局库核对想报原话时，不该再挂一遍去找原因。
    mounted: Mutex<Vec<super::federation::registry::MountedSource>>,
    /// 会话角色：系统会话可绕过「不可分类则拒」的写闸门（见 [`SessionRole`]）。
    role: SessionRole,
    /// 最近一次 `USE` 切过去的主源别名（纯展示：面板要在源行上区分「主源 / 已挂载」）。
    ///
    /// 存这里而不是每次现查 `current_database()`：面板是渲染路径，不能为一行小标跑 SQL。
    primary: Mutex<Option<String>>,
    /// 最近一次「要的主源没切成」的原因（界面要能说出来，不能悄悄换）
    ///
    /// 与 [`Self::primary`] 同构：真值放在会话上，联邦门面 / 数据对象面板 / 源清单浮层
    /// 读的都是这一份，不再各自持一份副本。
    primary_note: Mutex<Option<String>>,
    /// 正在执行的语句（健康度面板读它显示「当前语句」）。
    ///
    /// 置位/清位都走 [`RunningSqlGuard`]：清位靠 `Drop`，所以超时、中断、提前返回
    /// 的路径都不会留下一条"永远在跑"的幽灵语句。
    running_sql: Mutex<Option<RunningQuery>>,
    /// 弱引用：实例持有会话，会话反向取车道 / 登记册，不能成环
    instance: Weak<AnalysisInstance>,
}

impl std::fmt::Debug for AnalysisSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnalysisSession")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("owner", &self.owner)
            .field("role", &self.role)
            .field("open", &!self.closed.load(Ordering::SeqCst))
            .finish()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// 一条 SQL 直接落成临时表之后的回执（K10c）。
///
/// 只报"表在哪、长什么样、多少行"，**不带行值**：行留在库里，调用方认领表名即可。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedTempTable {
    /// 裸表名（物理落点在 `memory.rds_tmp`，引用按裸名解析）
    pub table: String,
    pub columns: Vec<String>,
    /// 列类型是 **DuckDB 自己定的**（CTAS 的产物），不是驱动原话
    pub column_types: Vec<String>,
    pub rows: usize,
}

/// `SELECT count(*)` 的单值结果 → 行数。
///
/// DuckDB 回 `BIGINT`，映射到 [`shared::models::Value::Int`]；真给了文本也认（不编 0 以外的事）。
fn counted_row(result: shared::models::QueryResult) -> Option<usize> {
    let (_, _, mut rows) = result.into_parts();
    let value = rows.pop()?.into_iter().next()?;
    match value {
        shared::models::Value::Int(count) => usize::try_from(count).ok(),
        shared::models::Value::Text(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// `DESCRIBE <表>` 的结果 → （列名, 列类型）。
///
/// DuckDB 的 `DESCRIBE` 每行是一个列：`column_name` / `column_type` / `null` / `key` / …
/// 这里只取前两格；取值按文本回退，不把"列名叫 unknown"这类意外当成功——
/// 列数为 0 由调用方按"表没建对"处理。
fn described_columns(result: shared::models::QueryResult) -> (Vec<String>, Vec<String>) {
    let (_, _, rows) = result.into_parts();
    let mut columns = Vec::with_capacity(rows.len());
    let mut types = Vec::with_capacity(rows.len());
    for row in rows {
        let mut cells = row.into_iter();
        let name = cells.next().map(text_of).unwrap_or_default();
        let ty = cells.next().map(text_of).unwrap_or_default();
        columns.push(name);
        types.push(ty);
    }
    (columns, types)
}

fn text_of(value: shared::models::Value) -> String {
    match value {
        shared::models::Value::Text(text) => text,
        shared::models::Value::Int(number) => number.to_string(),
        shared::models::Value::Float(number) => number.to_string(),
        shared::models::Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

/// 按 owner 推默认角色：`process` 是进程面，`system:` 前缀是系统通道，其余都是用户会话。
fn default_role_for_owner(owner: &str) -> SessionRole {
    if owner == "process" {
        SessionRole::Process
    } else if owner.starts_with("system:") {
        SessionRole::System
    } else {
        SessionRole::User
    }
}

/// 某个别名是否已经挂在这个实例上（`ATTACH` 是实例级事实，查 `duckdb_databases()`）。
fn control_has_database(conn: &Connection, alias: &str) -> bool {
    conn.query_row(
        "SELECT count(*) FROM duckdb_databases() WHERE database_name = ?",
        [alias],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count > 0)
    .unwrap_or(false)
}

/// 进程内分析实例槽：强引用活到 `drop_instance`。
static INSTANCE: OnceLock<Mutex<Option<Arc<AnalysisInstance>>>> = OnceLock::new();

/// 别名白名单：拼进 SQL 前只认标识符字符（与 `MountRegistry` 的登记口径一致）。
///
/// 抽成一处是因为 `USE` / `SET search_path` / `DETACH` 三处都在拼别名，
/// 各写一份迟早漏掉一处。
fn valid_alias(alias: &str) -> bool {
    !alias.is_empty()
        && alias
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// 引用计数：从「会话 owner + 标签 + 它持有的别名」里挑出持有目标的那些（纯函数，便于断言）。
///
/// 返回**标签**而不是 owner：错误的读者是用户，`doc-7f3a…` 这种 id 帮不上忙。
fn holders_of(
    alias: &str,
    except: &[&str],
    sessions: &[(String, String, Vec<String>)],
) -> Vec<String> {
    sessions
        .iter()
        .filter(|(owner, _, _)| !except.iter().any(|skip| skip == owner))
        .filter(|(_, _, aliases)| aliases.iter().any(|seen| seen == alias))
        .map(|(_, label, _)| label.clone())
        .collect()
}

/// 卸载前的闸：有人持有就给出错误话术（`None` = 放行）。
///
/// 点睛之处是把「谁在用」写进原话（`编辑器 · 分析.sql` 这类 owner）：只说"正被使用"
/// 用户不知道去关哪个。不变量 §6：有人持有就拒绝，不静默打断正在跑的查询。
pub(crate) fn detach_refusal(alias: &str, holders: &[String]) -> Option<String> {
    (!holders.is_empty()).then(|| {
        format!(
            "{alias} 正被 {} 个文档会话使用（{}）：先关掉它们，或在那些文档里卸掉这条源",
            holders.len(),
            holders.join("、")
        )
    })
}

fn instance_slot() -> &'static Mutex<Option<Arc<AnalysisInstance>>> {
    INSTANCE.get_or_init(|| Mutex::new(None))
}

/// 取（必要时建立）进程内分析实例。
///
/// **会做 I/O**（首次建库、挂底座），属事件路径；渲染路径用
/// [`crate::duckdb::instance::current`] 取已有实例（不建）。
///
/// 槽里放的是 **强引用**：会话只持有 `Weak`，若这里也放 `Weak`，最后一个调用方
/// 一放手实例就没了、所有会话跟着失效（"进程单例"必须活到 `drop_instance`）。
pub fn instance() -> Result<Arc<AnalysisInstance>, String> {
    let slot = instance_slot();
    let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(instance) = guard.as_ref() {
        return Ok(instance.clone());
    }
    let instance = AnalysisInstance::open()?;
    *guard = Some(instance.clone());
    Ok(instance)
}

/// 已经建好的实例（**不做 I/O**；没有就是 `None`）。
pub fn current() -> Option<Arc<AnalysisInstance>> {
    instance_slot()
        .lock()
        .ok()?
        .as_ref()
        .map(|instance| instance.clone())
}

/// 放掉全局实例（测试 / 切项目重建时用：会话全关、连接释放）。
pub fn drop_instance() -> bool {
    instance_slot()
        .lock()
        .map(|mut slot| slot.take().is_some())
        .unwrap_or(false)
}

impl AnalysisInstance {
    /// 开实例（**只由 [`instance`] 与测试调用**）：项目库文件为根 + 产品纪律配置 + `rds_tmp`。
    ///
    /// 根由 [`shared::duckdb_root::ensure`] 给：有项目就是该项目的 `analytics.duckdb`，
    /// 无项目才是内存根。换项目不在这里换根——宿主先 `drop_instance` + `duckdb_root::reset`
    /// （见 `workbench::components::project_host` 的重建闸口），下一次用引擎时按新底座懒建。
    pub fn open() -> Result<Arc<Self>, String> {
        Self::open_tagged(
            "analysis",
            Duration::from_millis(DEFAULT_STATEMENT_TIMEOUT_MS),
        )
    }

    /// 测试用：不登记全局，超时与 tag 可指定（避免用例之间互相踩 `rds_tmp`）。
    pub fn open_tagged(tag: &str, timeout: Duration) -> Result<Arc<Self>, String> {
        // 底座走进程根连接：项目库在同一根连接上 ATTACH，
        // 不再各开一条文件连接（同进程第二连接必撞单句柄）。
        let bases = super::federation::session::bases();
        let project = bases
            .iter()
            .find(|base| base.alias == super::federation::session::PROJECT_BASE_ALIAS)
            .map(|base| std::path::PathBuf::from(&base.path));
        let root = if tag == "analysis" {
            shared::duckdb_root::ensure(project.as_deref())
                .map_err(|error| format!("建立 DuckDB 根连接失败：{error}"))?
        } else {
            // 测试用 `open_tagged`：独立 `memory` 根，避免多个用例共享 `main` 的持久表
            // （2026-11-26 串行跑 engine 库时 4 个计数用例互相污染的根因）。
            shared::duckdb_root::isolated(project.as_deref())
                .map_err(|error| format!("建立独立 DuckDB 根连接失败：{error}"))?
        };
        let conn = root
            .control()
            .map_err(|error| format!("取 DuckDB 控制连接失败：{error}"))?;
        // 刀 5：分析引擎的 Secret 落**项目**目录（`<项目>/.RSmeta/secrets/engine`），
        // 扩展目录仍是系统级（字节共用一份，能力由 `engine_extensions.policy` 管）。
        // 无项目（内存根）没有项目目录可放，退回系统级默认。
        match project
            .as_deref()
            .and_then(shared::duckdb_root::project_root_of)
        {
            Some(root_dir) => rds_store::duckdb_config::configure(
                &conn,
                rds_store::duckdb_config::DuckDbScope::Engine { project: &root_dir },
            )
            .map_err(|error| format!("配置分析实例失败：{error}"))?,
            None => DuckDBManager::configure_connection(&conn)
                .map_err(|error| format!("配置分析实例失败：{error}"))?,
        }
        // 第 3b 项：控制连接也要认 `rds_tmp` 裸名（照看临时表、诊断、`drop_temp` 都走它）。
        // 落点与 `search_path` 都写**全限定**（`memory.rds_tmp`）：裸 schema 名会跟着会话的
        // `USE` 漂到只读源 catalog 上，2.0.1 当场报 "No catalog + schema named …"。
        // 刀 6：引擎扩展能力只认项目 `engine_extensions.policy`（字节在系统目录共一份）。
        // 只 LOAD 已装的：打开项目不联网；缺字节的那一格报给日志、不阻塞实例可用。
        let project_dir = project
            .as_deref()
            .and_then(shared::duckdb_root::project_root_of);
        if let Some(dir) = project_dir.as_deref() {
            for (extension, outcome) in super::extensions::load_by_engine_policy(&conn, dir) {
                if let Err(reason) = outcome {
                    tracing::warn!(extension = %extension, reason = %reason, "引擎扩展未加载（该能力本轮不可用）");
                }
            }
        }
        ensure_shared_schema(&conn).map_err(|error| format!("配置分析实例失败：{error}"))?;
        // 底座在**实例**上挂（只剩 `analytics`，全局库 `rds_global` 已退役）：
        // `ATTACH` 是实例级事实，挂一次所有会话都看得见；挂不上只让那一格缺席，不把实例带下去
        for (alias, outcome) in super::federation::session::attach_bases(&conn) {
            if let Err(reason) = outcome {
                tracing::warn!(alias = %alias, reason = %reason, "底座没挂上（这一格本轮不可用）");
            }
        }
        Ok(Arc::new(Self {
            control: Mutex::new(conn),
            write_lane: Mutex::new(()),
            state: Mutex::new(InstanceState {
                sessions: HashMap::new(),
                owners: HashMap::new(),
                conn_alias: HashMap::new(),
                mounts: MountRegistry::default(),
                temps: Vec::new(),
                next_session: 0,
            }),
            timeout_ms: AtomicU64::new(timeout.as_millis() as u64),
            tag: tag.to_string(),
        }))
    }

    pub fn tag(&self) -> &str {
        &self.tag
    }

    /// 每句默认超时（`0` = 不限时；看门狗对零时长直接不启）。
    pub fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms.load(Ordering::SeqCst))
    }

    /// 改每句默认超时（毫秒）。**只影响之后开始的语句**：正在跑的那句按它启动时的值走。
    pub fn set_timeout_ms(&self, ms: u64) {
        self.timeout_ms.store(ms, Ordering::SeqCst);
        tracing::info!(timeout_ms = ms, "分析实例语句超时已更新");
    }

    /// 设置临时目录溢写上限（GB；`0` = 恢复 DuckDB 默认「可用空间 90%」）。
    ///
    /// 2.0.1 实测（`docs/architecture/ui/status-bar-analysis-engine.md` §9）：
    /// - 这个设置是**实例级**的：一条连接 `SET`，别的连接立刻读到同一个值；
    /// - `SET … = '90%'` 是语法错误（解析器只认 KiB…TiB 单位），所以「跟随磁盘」只能 `RESET`；
    /// - 回读会把 `2GB` 打印成 `1.8 GiB`（近似读数），所以界面显示要另给精确口径。
    pub fn set_max_temp_size_gb(&self, gb: u64) -> Result<(), String> {
        let sql = if gb == 0 {
            "RESET max_temp_directory_size".to_string()
        } else {
            format!("SET max_temp_directory_size = '{gb}GB'")
        };
        self.run_control(&sql)?;
        tracing::info!(gb, "分析引擎临时溢写上限已更新");
        Ok(())
    }

    /// 在控制连接上执行一句（底座挂载 / `rds_tmp` 维护用；不承载用户查询）。
    pub fn run_control(&self, sql: &str) -> Result<(), String> {
        let conn = self
            .control
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        conn.execute_batch(sql)
            .map_err(|error| format!("实例控制语句失败：{error}"))
    }

    /// 换项目时重挂底座：**先摘旧再挂新**，返回逐底座结果。
    ///
    /// 为什么必须摘：`analytics` 指向的是"当前项目"的分析库文件，切项目后旧的那份如果还挂着，
    /// 用户会对着上个项目的表查数据（比"重建慢一点"严重得多）。
    /// 本方法是**事件路径**（有 I/O）；纯内存读看 [`Self::sessions`] / [`Self::temps`]。
    ///
    /// **2026-12-10（刀 4）起本方法不再承担"换项目"**：根连接就是项目库文件本身，
    /// 实例的 `control` 是根连接的克隆，换根会让它当场悬空（还指着旧文件，且旧文件被
    /// 本进程占着）。换项目只能由宿主**拆实例 + 放根**（`project_host::rebuild_analysis_engine`）
    /// 后懒建。因此这里只做"同一项目内底座清单的幂等确认"，跨项目直接报错。
    pub fn refresh_bases(&self) -> Vec<(String, Result<(), String>)> {
        let bases = super::federation::session::bases();
        let project = bases
            .iter()
            .find(|base| base.alias == super::federation::session::PROJECT_BASE_ALIAS)
            .map(|base| std::path::PathBuf::from(&base.path));
        let swapped = match (shared::duckdb_root::current_project(), project.as_deref()) {
            (Some(current), Some(target)) => {
                !shared::duckdb_root::same_project_path(&current, target)
            }
            _ => false,
        };
        if swapped {
            let reason =
                "分析引擎的根是项目库文件，换项目必须拆实例重建（refresh_bases 不再就地换根）";
            return bases
                .into_iter()
                .map(|base| (base.alias, Err(reason.to_string())))
                .collect();
        }

        let conn = self
            .control
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        super::federation::session::attach_bases(&conn)
    }

    /// 确保一台库以**底座**身份挂在实例上（`ATTACH ... READ_ONLY`）。
    ///
    /// 为什么单独开一个入口：`analytics` 是保留别名（`rds_global` 已退役，但仍在保留名单里
    /// 防撞），源别名册（[`Self::reserve_alias`]）一律拒——那道闸门是为了不让**源连接**
    /// 盖住底座；但引擎自己挂底座这条路径本来就不该走别名册（底座不是源）。
    ///
    /// 幂等：已挂着**同一份文件**就算成；挂着别的文件（切 `RDS_HOME`）就摘了重挂。
    pub fn ensure_base(&self, alias: &str, path: &Path) -> Result<(), String> {
        let conn = self
            .control
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if control_has_database(&conn, alias) {
            let attached = conn
                .query_row(
                    "SELECT path FROM duckdb_databases() WHERE database_name = ?",
                    [alias],
                    |row| row.get::<_, Option<String>>(0),
                )
                .ok()
                .flatten();
            let wanted = path.to_string_lossy();
            if attached.as_deref() == Some(wanted.as_ref()) {
                return Ok(());
            }
            // `DETACH` 之前先回默认 catalog：当前默认就是它时 DuckDB 拒绝摘
            conn.execute_batch(&format!("USE memory; DETACH {alias}"))
                .map_err(|error| format!("底座 {alias} 摘不掉（可能正被写入方持有）：{error}"))?;
        }
        let literal = path.to_string_lossy().replace('\'', "''");
        conn.execute_batch(&format!("ATTACH '{literal}' AS {alias} (READ_ONLY)"))
            .map_err(|error| format!("底座 {alias} 挂不上（可能正被写入方持有）：{error}"))?;
        Ok(())
    }

    /// 开一条会话：`try_clone` 出第二连接（catalog 共享、`TEMP` 独立）。
    ///
    /// `self: &Arc<Self>`：会话要反向拿实例（写车道 / 登记册），用弱引用避免成环。
    pub fn open_session(
        self: &Arc<Self>,
        owner: &str,
        label: &str,
    ) -> Result<Arc<AnalysisSession>, String> {
        self.open_session_with_role(owner, label, default_role_for_owner(owner))
    }

    /// 开一条**指定角色**的会话（系统会话 / 测试用）。
    pub fn open_session_with_role(
        self: &Arc<Self>,
        owner: &str,
        label: &str,
        role: SessionRole,
    ) -> Result<Arc<AnalysisSession>, String> {
        if owner.trim().is_empty() {
            return Err("会话必须有归属（owner 不能为空）".to_string());
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.next_session += 1;
        let id = format!("s{}", state.next_session);
        let conn = {
            let control = self
                .control
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            control
                .try_clone()
                .map_err(|error| format!("分析实例不支持开第二条会话（try_clone 失败）：{error}"))?
        };
        let interrupt = conn.interrupt_handle();
        // 第 3b 项：每条会话都认 `rds_tmp` 裸名。克隆虽继承控制连接的设置，
        // 但这里是「临时表能不能被看见」的唯一前提，显式设一次（幂等）。
        // 全限定写法（`memory.rds_tmp`）：会话随后会 `USE <源>`（加速 / 联邦），
        // 裸 schema 名在那之后解析不到只读源上的临时区（实测 2.0.1 报 No catalog + schema）。
        ensure_shared_schema(&conn)
            .map_err(|error| format!("会话 {id} 设 {SHARED_TEMP_SCHEMA} 落点失败：{error}"))?;
        let stamp = now_ms();
        let session = Arc::new(AnalysisSession {
            id: id.clone(),
            label: label.to_string(),
            owner: owner.to_string(),
            conn: Arc::new(Mutex::new(conn)),
            interrupt,
            running: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            created_at_ms: AtomicU64::new(stamp),
            last_used_ms: AtomicU64::new(stamp),
            queries: AtomicU64::new(0),
            mounted: Mutex::new(Vec::new()),
            role,
            primary: Mutex::new(None),
            primary_note: Mutex::new(None),
            running_sql: Mutex::new(None),
            instance: Arc::downgrade(self),
        });
        state.sessions.insert(id.clone(), session.clone());
        tracing::info!(session = %id, owner = %owner, label = %label, role = ?role, tag = %self.tag, "分析会话已开");
        Ok(session)
    }

    /// 取一条已开的会话（不做 I/O）。
    pub fn session(&self, id: &str) -> Option<Arc<AnalysisSession>> {
        self.state.lock().ok()?.sessions.get(id).cloned()
    }

    /// 按 owner 取一条**已经开着**的会话（纯内存读）。
    ///
    /// 与 [`Self::ensure_session`] 的区别是这里**不新建**：面板「刷新源 / 切主源」、
    /// 载入 / 归档 拿不到会话时应该明说“会话已经不在了”，而不是悄悄开一条空会话，
    /// 让后续 SQL 报「表不见了」。
    pub fn session_for_owner(&self, owner: &str) -> Option<Arc<AnalysisSession>> {
        let state = self.state.lock().ok()?;
        let id = state.owners.get(owner)?;
        state.sessions.get(id).cloned()
    }

    /// 按 owner 取（必要时建立）会话：同一 owner 复用同一条，`TEMP` 世界不来回换。
    ///
    /// 典型 owner：文档 id（编辑器联邦 / 加速档用 `accel:<源连接 id>`）、`process`。
    /// 会话被关掉后再要，会开一条**新的**（旧会话的 `TEMP` 已随关闭消失，这是正确语义）。
    pub fn ensure_session(
        self: &Arc<Self>,
        owner: &str,
        label: &str,
    ) -> Result<Arc<AnalysisSession>, String> {
        self.ensure_session_with_role(owner, label, default_role_for_owner(owner))
    }

    /// 按 owner 取（必要时建立）**指定角色**的会话。
    pub fn ensure_session_with_role(
        self: &Arc<Self>,
        owner: &str,
        label: &str,
        role: SessionRole,
    ) -> Result<Arc<AnalysisSession>, String> {
        if owner.trim().is_empty() {
            return Err("会话必须有归属（owner 不能为空）".to_string());
        }
        {
            let state = self
                .state
                .lock()
                .map_err(|_| "实例状态锁被污染".to_string())?;
            if let Some(id) = state.owners.get(owner)
                && let Some(session) = state.sessions.get(id)
                && session.is_open()
            {
                return Ok(session.clone());
            }
        }
        let session = self.open_session_with_role(owner, label, role)?;
        if let Ok(mut state) = self.state.lock() {
            state
                .owners
                .insert(owner.to_string(), session.id().to_string());
        }
        Ok(session)
    }

    /// 系统会话：全局迁移 / 全局资产动作的唯一写入通道。
    ///
    /// owner 必须带 `system:` 前缀，避免和用户 / 进程会话共用同一条（共用就会把
    /// 用户的默认 catalog 和 `TEMP` 世界一起改掉）。
    pub fn ensure_system_session(
        self: &Arc<Self>,
        owner: &str,
    ) -> Result<Arc<AnalysisSession>, String> {
        if !owner.starts_with("system:") {
            return Err("系统会话的 owner 必须以 `system:` 开头".to_string());
        }
        self.ensure_session_with_role(owner, "system", SessionRole::System)
    }

    /// 所有会话摘要（**渲染路径可调**）。
    pub fn sessions(&self) -> Vec<SessionInfo> {
        let Ok(state) = self.state.lock() else {
            return Vec::new();
        };
        state.sessions.values().map(|s| s.info()).collect()
    }

    /// 自检专用：拿实例的 `control` 连接。
    ///
    /// 这条连接按设计**不承载用户查询**（只建会话 / 挂载 / 维护），所以健康度面板在它上面
    /// 跑内省 SQL 不会被用户的长查询堵住——那正是「体检」能随时点开的前提。
    ///
    /// 可见性收到 `duckdb` 内部：对外的读数入口是 [`super::health::AnalysisInstance::snapshot`]，
    /// 别让调用方拿着控制连接自己去跑任意 SQL。
    pub(super) fn control_connection(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, duckdb::Connection>, CoreError> {
        self.control
            .lock()
            .map_err(|_| common_error("控制连接锁被污染（上一次自检崩了），重启分析引擎再试"))
    }

    /// 一条会话是不是「分析会话」（挂着源、会进数据对象源段的会话）。
    ///
    /// 判据是**挂着源**，不是 `label`：`ensure_session` 对同一 owner 是 1:1 复用——早先为
    /// 某个档位建下的会话之后会被另一档复用，label 不会改。把 label 当角色判据，
    /// 「先建会话、再切档查询」这条常见路径上的源就会在面板里整段消失
    /// （2026-11-26 合入 main 的 `871b9325` 之后露出来的）。
    ///
    /// 排除两类 owner：`process`（导出 / 取样 / 结果集的进程面会话）与
    /// `accel:<连接 id>`（本地加速档：挂着 `rds_src`，但加速档不占源段，只在连接行上写「已挂载」）。
    pub fn is_analysis_session(info: &SessionInfo, session: &AnalysisSession) -> bool {
        if !session.is_open() || info.owner == "process" || Self::is_accel_owner(&info.owner) {
            return false;
        }
        !session.mounted_sources().is_empty()
    }

    /// 关一条会话（再开就是新 id：`TEMP` 表随之消失，这是正确语义）。
    pub fn close_session(&self, id: &str) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let Some(session) = state.sessions.remove(id) else {
            return false;
        };
        // owner 映射要跟着销：否则下次 `ensure_session` 会拿到一条已关的会话再开新的却记旧 id
        let owners: Vec<String> = state
            .owners
            .iter()
            .filter(|(_, session_id)| session_id.as_str() == id)
            .map(|(owner, _)| owner.clone())
            .collect();
        for owner in owners {
            state.owners.remove(&owner);
        }
        session.close();
        true
    }

    /// 关全部会话（切项目 / 退出前）。`rds_tmp` 里的东西**不跟着消失**，仍可手动清理。
    pub fn close_all_sessions(&self) -> usize {
        let Ok(mut state) = self.state.lock() else {
            return 0;
        };
        let sessions: Vec<_> = state.sessions.drain().map(|(_, s)| s).collect();
        state.owners.clear();
        for session in &sessions {
            session.close();
        }
        sessions.len()
    }

    /// 为源连接申请实例级别名（唯一性由实例单点决定；**冲突即失败**，返回占用者）。
    ///
    /// `kind` 一起记下来：面板要给出的限定名取决于源的命名口径（两段 / 三段），
    /// 而那个 kind 只有挂载方（内核）知道，事后没人能反推。
    pub fn reserve_alias(
        &self,
        wanted: &str,
        conn_id: &str,
        kind: crate::duckdb::accel::AccelKind,
    ) -> Result<String, String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "实例状态锁被污染".to_string())?;
        // 同一个源重复挂 → 回原别名（幂等；`rds_src` 这类固定别名尤其要紧）
        if let Some((alias, _)) = state.conn_alias.get(conn_id) {
            return Ok(alias.clone());
        }
        let alias = state.mounts.reserve(wanted, conn_id)?;
        state
            .conn_alias
            .insert(conn_id.to_string(), (alias.clone(), kind));
        // 并发下可能刚有人用同一别名挂了 ATTACH：这里只登记不重复挂，
        // 真挂载由 federation::session / 调用方负责（按别名判重）。
        Ok(alias)
    }

    /// 这个别名此刻归哪个源连接（纯内存读；没人占就是 `None`）。
    ///
    /// 用途：联邦挂载前**先看归属**（第 2g 项）——`ATTACH` 是实例级事实，
    /// 同一个别名被两个源看中时，先挂的那个才是库里的真身；后到的必须报失败，
    /// 不能"看到别名已存在就算自己挂上了"（那样查询会静默指到别人的库）。
    pub fn alias_owner(&self, alias: &str) -> Option<String> {
        self.state.lock().ok()?.mounts.owner_of(alias).cloned()
    }

    /// **进程面**会话（owner `process`）：导出、结果集表、洞察取样都落在这条上。
    ///
    /// 与文档会话共享 catalog（底座 + 源别名），`TEMP` / 临时表也彼此可见——这正是
    /// "取样的 `tmp_i_` 与源、与结果集表能一起 JOIN"的前提。
    pub fn process_session(self: &Arc<Self>) -> Result<Arc<AnalysisSession>, String> {
        self.ensure_session("process", "process")
    }

    /// 本地加速档 owner 的前缀：`accel:{conn_id}`。
    ///
    /// 这里与 [`Self::accel_owner`] / [`Self::is_accel_owner`] / [`Self::is_analysis_session`]
    /// 是**同一个键的唯一来源**——别在别处再拼字符串或再比前缀（D17 收口口径）。
    pub const ACCEL_OWNER_PREFIX: &'static str = "accel:";

    /// 本地加速档的 owner 键（内核与工作台共用一份，别各自拼字符串）。
    pub fn accel_owner(conn_id: &str) -> String {
        format!("{}{conn_id}", Self::ACCEL_OWNER_PREFIX)
    }

    /// 某个 owner 是不是本地加速档的键（空尾巴不算，防止 `accel:` 这种残键混进来）。
    pub fn is_accel_owner(owner: &str) -> bool {
        owner
            .strip_prefix(Self::ACCEL_OWNER_PREFIX)
            .is_some_and(|rest| !rest.is_empty())
    }

    /// 某源连接此刻的会话（没有就开一条）。
    ///
    /// 用途：载入 / 归档这类「在那个源上再跑一条 SQL」的活。catalog 是实例级共享的，
    /// 新会话照样看得见已挂载的源；**这里不负责挂载**——挂载是实例级事实，
    /// 没挂过先用 [`Self::alias_for_conn`] 判断，别在取会话时悄悄挂上去。
    pub fn session_for_conn(
        self: &Arc<Self>,
        conn_id: &str,
    ) -> Result<Arc<AnalysisSession>, String> {
        self.ensure_session(&Self::accel_owner(conn_id), "本地加速")
    }

    /// 中断某个源连接上的会话（界面「取消」按的是源，不是某条会话 id）。
    pub fn interrupt_conn(&self, conn_id: &str) -> Result<bool, String> {
        let session = {
            let state = self
                .state
                .lock()
                .map_err(|_| "实例状态锁被污染".to_string())?;
            let id = state
                .owners
                .get(&Self::accel_owner(conn_id))
                .ok_or_else(|| "这个源还没有会话（没跑过加速档查询）".to_string())?;
            state
                .sessions
                .get(id)
                .cloned()
                .ok_or_else(|| "这个源还没有会话（没跑过加速档查询）".to_string())?
        };
        Ok(session.interrupt())
    }

    /// 此刻挂在实例上的所有源连接：`(conn_id, 实际别名, 源的命名口径)`。
    ///
    /// 面板的「会话源」树根按它渲染——树根必须与 `duckdb_databases()` 里的 catalog 名
    /// 一致，所以给的是**实际别名**（就是申请到的那个，冲突已被拒绝，不存在后缀别名）。
    pub fn mounted_conns(&self) -> Vec<(String, String, crate::duckdb::accel::AccelKind)> {
        let Ok(state) = self.state.lock() else {
            return Vec::new();
        };
        state
            .conn_alias
            .iter()
            .map(|(conn_id, (alias, kind))| (conn_id.clone(), alias.clone(), *kind))
            .collect()
    }

    /// 卸下某个源连接的挂载（面板右键「卸载」）：`DETACH` + 放别名 + 关它在实例上的会话。
    ///
    /// `acting` = 谁在发起：`None` 表示不代表任何文档会话（面板/项目意图层），此时
    /// **凡有文档会话挂着的别名一律拒绝**；`Some(owner)` 表示某个文档会话替自己卸，
    /// 它自己的会话不算持有者（否则自己挂着就永远卸不掉）。
    ///
    /// 只断挂载，不动连接本身；返回 `false` = 这个源本来就没挂（调用方据此提示）。
    ///
    /// **引用计数拒绝（不变量 §6，2026-11-27）**：还有别的文档会话挂着它（挂着 = `mounted_sources`
    /// 里有 Ready 记录）时**拒绝卸载并点名**——`ATTACH` 是实例级事实，摘掉会让那些文档当场
    /// 报 catalog 不存在，还会打断正在跑的查询。加速档自己的会话（`accel:<conn_id>`）恒不算持有者。
    ///
    /// 2026-11-27：卸完还要**收拾悬空会话**——凡是以它为「主源」的会话，`USE <别名>` 指向的
    /// catalog 已经没了，之后任何未限定名的查询都会报 catalog 不存在。这里逐个重建默认路径
    /// （[`AnalysisSession::reset_search_path`] 发现主源不在会清记录并退回 `memory`），
    /// 并把该别名从各会话的挂载记录里摘掉（面板「会话源」跟着少一行）。
    pub fn unmount_conn(&self, conn_id: &str, acting: Option<&str>) -> Result<bool, String> {
        let Some(alias) = self.alias_for_conn(conn_id) else {
            return Ok(false);
        };
        if !valid_alias(&alias) {
            return Err(format!("别名 {alias:?} 里有不允许的字符，拒绝拿去拼 SQL"));
        }
        // 引用计数闸：有人还在用就不摘（先把"谁在用"说清，别静默打断）
        let accel = Self::accel_owner(conn_id);
        let mut except = vec![accel.as_str()];
        except.extend(acting);
        let holders = self.catalog_holders(&alias, &except);
        if let Some(refusal) = detach_refusal(&alias, &holders) {
            return Err(refusal);
        }
        {
            let conn = self
                .control
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // 控制连接可能停在别的 catalog 上；`DETACH` 前先回 memory，
            // 否则"正被使用"会让卸下失败
            let _ = conn.execute_batch("USE memory");
            conn.execute_batch(&format!("DETACH {alias}"))
                .map_err(|error| format!("卸下 {alias} 失败：{error}"))?;
        }
        self.release_alias(&alias);
        // 会话一并关掉：源都不在了，留着它只会让面板看到一条空会话
        let session = {
            let mut state = self
                .state
                .lock()
                .map_err(|_| "实例状态锁被污染".to_string())?;
            let owner = Self::accel_owner(conn_id);
            state
                .owners
                .remove(&owner)
                .and_then(|id| state.sessions.remove(&id))
        };
        if let Some(session) = session {
            session.close();
        }
        // 其余会话：摘掉这个别名（主源 → 退回 memory）
        for info in self.sessions() {
            let Some(session) = self.session(&info.id) else {
                continue;
            };
            if !session.is_open() {
                continue;
            }
            session.forget_mounted(&alias);
            if session.primary_alias().as_deref() == Some(alias.as_str())
                && let Err(reason) = session.reset_search_path()
            {
                tracing::warn!(
                    alias = %alias,
                    session = %session.id(),
                    reason = %reason,
                    "卸载后会话默认路径没能重建（该会话后续查询可能落到 memory）"
                );
            }
        }
        Ok(true)
    }

    /// 把一条**已挂载**的源连接改成新 catalog 名（面板「数据库」层右键「重命名」）。
    ///
    /// 为什么只能 `DETACH` + 重挂：catalog 名是 `ATTACH … AS <别名>` 那一刻定的，DuckDB 没有
    /// `RENAME CATALOG`。改名因此是「换名重挂」，**当场生效**；登记表里的 `alias` 由宿主先写，
    /// 这里失败时宿主负责回滚那一列（本函数只保证实例层面回到原名或给出原话）。
    ///
    /// 三道前置闸都在动 SQL 之前：新名必须是标识符、不是底座保留名、没被别的源占；
    /// 另有文档会话正挂着旧名 → **拒绝并点名**（改名会让它们的 `USE` / `search_path` 当场失效）。
    /// 本条源自己的会话（`accel:<conn_id>`）与面板会话（`data_objects`）不算持有者：
    /// 换名成功后它们跟着把主源指到新名。
    ///
    /// 返回 `Ok(None)` = 这条连接**本来就没挂**（宿主只改登记即可，实例上无事可做）。
    pub fn rename_conn_alias(
        &self,
        source: &super::federation::registry::FederatedSource,
    ) -> Result<Option<String>, String> {
        let conn_id = source.conn_id.as_str();
        let new_alias = source.alias.as_str();
        let Some(old) = self.alias_for_conn(conn_id) else {
            return Ok(None);
        };
        if old == new_alias {
            return Ok(Some(old));
        }
        if !valid_alias(new_alias) {
            return Err(format!(
                "别名 {new_alias:?} 只能用字母、数字与下划线（它要拼进 SQL）"
            ));
        }
        if RESERVED_ALIASES.contains(&new_alias) {
            return Err(format!(
                "别名 {new_alias} 是底座 / 系统 catalog 的名字，换一个"
            ));
        }
        if let Some(held) = self.alias_owner(new_alias)
            && held != conn_id
        {
            return Err(format!(
                "别名 {new_alias} 已被连接 {held} 占用；换一个，或先卸掉那条源"
            ));
        }
        let accel = Self::accel_owner(conn_id);
        let except = [accel.as_str(), "data_objects"];
        if let Some(refusal) = detach_refusal(&old, &self.catalog_holders(&old, &except)) {
            return Err(refusal);
        }

        // 借「正挂着旧名的那条会话」换名：L2（Oracle）的 Secret 是**会话级**的，
        // 换到别的连接上 `ATTACH` 会找不到 Secret。挑不到会话就用控制连接（L1 都行）。
        let sessions: Vec<(String, std::sync::Arc<AnalysisSession>)> = self
            .sessions()
            .into_iter()
            .filter_map(|info| self.session(&info.id).map(|session| (info.owner, session)))
            .collect();
        let holder = sessions
            .iter()
            .find(|(owner, _)| owner == &accel)
            .or_else(|| sessions.iter().find(|(owner, _)| owner == "data_objects"))
            .or_else(|| {
                sessions.iter().find(|(_, session)| {
                    session
                        .mounted_sources()
                        .iter()
                        .any(|entry| entry.is_ready() && entry.alias() == old)
                })
            });

        let attempt = |conn: &Connection| -> Result<(), String> {
            // 先回 memory：默认 catalog 停在它上面时 DuckDB 会拒 `DETACH`
            let _ = conn.execute_batch("USE memory");
            conn.execute_batch(&format!("DETACH {old}"))
                .map_err(|error| format!("卸下旧名 {old} 失败：{error}"))?;
            let mounted =
                super::federation::session::mount_into(conn, std::slice::from_ref(source))?;
            match mounted.first().map(|entry| &entry.state) {
                Some(super::federation::registry::MountState::Ready { .. }) => Ok(()),
                Some(super::federation::registry::MountState::Failed(reason)) => {
                    Err(reason.clone())
                }
                None => Err("换名重挂没有回执".to_string()),
            }
        };
        // 重挂失败时把旧名尽力挂回（登记由宿主回滚；这里至少让实例回到改名前的样子）
        let attempt_with_rollback = |conn: &Connection| -> Result<(), String> {
            match attempt(conn) {
                Ok(()) => Ok(()),
                Err(reason) => {
                    let mut fallback = source.clone();
                    fallback.alias = old.clone();
                    let restored = super::federation::session::mount_into(
                        conn,
                        std::slice::from_ref(&fallback),
                    )
                    .ok()
                    .and_then(|entries| entries.first().map(|entry| entry.is_ready()))
                    .unwrap_or(false);
                    Err(if restored {
                        reason
                    } else {
                        format!("{reason}；旧名 {old} 也没能挂回，先「卸载」再「挂载」这条源")
                    })
                }
            }
        };

        match holder {
            Some((_, session)) => session.with_connection(attempt_with_rollback)?,
            None => {
                let conn = self
                    .control
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                attempt_with_rollback(&conn)?
            }
        }

        // 实例上的 catalog 已经叫新名了：登记表跟过来（同一个锁里换，面板下一次读就是新名）
        {
            let mut state = self
                .state
                .lock()
                .map_err(|_| "实例状态锁被污染".to_string())?;
            state.mounts.release(&old);
            state
                .mounts
                .reserve(new_alias, conn_id)
                .map_err(|conflict| format!("实例别名登记没换成新名：{conflict}"))?;
            if let Some(slot) = state.conn_alias.get_mut(conn_id) {
                slot.0 = new_alias.to_string();
            }
        }

        // 挂过旧名的会话：记录换到新名；主源是它的，跟着指过去（否则裸表名解析到 memory）
        for (owner, session) in &sessions {
            let had = session
                .mounted_sources()
                .iter()
                .any(|entry| entry.alias() == old);
            if !had {
                continue;
            }
            session.forget_mounted(&old);
            // 实例上已经挂着（`attach_source` 认已挂 = 幂等），这一步只为把记录补回来
            if let Err(error) = session.mount_sources(std::slice::from_ref(source)) {
                tracing::warn!(
                    owner = %owner, old = %old, new = %new_alias, reason = %error,
                    "换名后会话挂载记录没能重建（实例上的 catalog 已经是新名）"
                );
            }
            if session.primary_alias().as_deref() == Some(old.as_str())
                && let Err(error) = session.use_catalog(new_alias)
            {
                tracing::warn!(
                    owner = %owner, old = %old, new = %new_alias, reason = %error,
                    "换名后会话主源没能跟着切（该会话的裸表名可能落到 memory）"
                );
            }
        }
        Ok(Some(new_alias.to_string()))
    }

    /// 此刻正持有某别名的会话 owner 列表（**引用计数的读口**，不变量 §6）。
    ///
    /// `except` 排除不算持有者的会话（加速档自己的 `accel:<conn_id>`、以及发起卸载的那个文档会话）。
    /// 只数 **Ready** 的挂载记录：失败记录没有 `search_path` 指向它，不算"在用"。
    pub fn catalog_holders(&self, alias: &str, except: &[&str]) -> Vec<String> {
        let mut sessions: Vec<(String, String, Vec<String>)> = Vec::new();
        for info in self.sessions() {
            let aliases = self
                .session(&info.id)
                .map(|session| {
                    session
                        .mounted_sources()
                        .into_iter()
                        .filter(|entry| entry.is_ready())
                        .map(|entry| entry.alias().to_string())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            sessions.push((info.owner, info.label, aliases));
        }
        holders_of(alias, except, &sessions)
    }

    /// 某个源连接此刻挂在实例上的别名（**纯内存读**；没挂过就是 `None`）。
    ///
    /// 数据对象面板按它查表清单：挂载是实例级事实，不该再由"那个源自己有没有会话"回答。
    pub fn alias_for_conn(&self, conn_id: &str) -> Option<String> {
        self.state
            .lock()
            .ok()?
            .conn_alias
            .get(conn_id)
            .map(|(alias, _)| alias.clone())
    }

    /// 列出某个源连接挂载下的表 / 视图（**事件路径**：要查 DuckDB 元数据）。
    ///
    /// 用控制连接查——它不属于任何会话，不受某条会话的 `USE` / `TEMP` 影响；
    /// 挂载是实例级事实，所以这里看到的正是"实例此刻能查到什么"。
    /// 限定名按挂载时登记的 kind 算（两段 / 三段），与面板的「复制」一致。
    pub fn list_mounted_tables_for_conn(
        &self,
        conn_id: &str,
    ) -> Result<Vec<crate::duckdb::accel::MountedTable>, String> {
        let (alias, kind) = {
            let state = self
                .state
                .lock()
                .map_err(|_| "实例状态锁被污染".to_string())?;
            state
                .conn_alias
                .get(conn_id)
                .cloned()
                .ok_or_else(|| "这个源还没挂进分析实例".to_string())?
        };
        let conn = self
            .control
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::duckdb::accel::list_mounted_tables(&conn, &alias, kind)
    }

    /// 列出某个别名下的表 / 视图名（**事件路径**：要查 DuckDB 元数据）。
    ///
    /// 只给名字、不拼限定名：限定名的口径随源 kind 变，那种事归
    /// [`Self::list_mounted_tables_for_conn`]。这里留给「只想知道有没有表」的场景。
    pub fn list_tables_of_alias(&self, alias: &str) -> Result<Vec<String>, String> {
        let conn = self
            .control
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut statement = conn
            .prepare(
                "SELECT table_name FROM duckdb_tables() WHERE database_name = ? \
                 UNION ALL SELECT view_name FROM duckdb_views() WHERE database_name = ?",
            )
            .map_err(|error| format!("列不出 {alias} 的表：{error}"))?;
        let rows = statement
            .query_map([alias, alias], |row| row.get::<_, String>(0))
            .map_err(|error| format!("列不出 {alias} 的表：{error}"))?;
        let mut tables: Vec<String> = rows.filter_map(Result::ok).collect();
        tables.sort();
        Ok(tables)
    }

    /// 一次性列出**全部 catalog** 的表 / 视图名（`(别名, 名)`，不分 kind、不过滤系统库）。
    ///
    /// 预检要回答「这个未限定名在几个源里命中」，逐个别名查是 N 次往返；
    /// `duckdb_tables()` 本身就是一次全量读，这里只做批量版。与
    /// [`Self::list_tables_of_alias`] 同一份事实（表 + 视图），不另立口径。
    pub fn catalog_table_names(&self) -> Result<Vec<(String, String)>, String> {
        let conn = self
            .control
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut statement = conn
            .prepare(
                "SELECT database_name, table_name FROM duckdb_tables() \
                 UNION ALL SELECT database_name, view_name FROM duckdb_views()",
            )
            .map_err(|error| format!("列不出实例上的表：{error}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| format!("列不出实例上的表：{error}"))?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// 放掉别名（卸载源时调）。
    pub fn release_alias(&self, alias: &str) {
        if let Ok(mut state) = self.state.lock() {
            state.mounts.release(alias);
            state.conn_alias.retain(|_, (value, _)| value != alias);
        }
    }

    /// 登记一件 `rds_tmp` 临时结果（**只登记，不删**）。
    pub fn register_temp(&self, name: &str, created_by: &str, note: &str) -> TempEntry {
        let stamp = now_ms();
        let entry = TempEntry {
            name: name.to_string(),
            created_by: created_by.to_string(),
            note: note.to_string(),
            created_at_ms: stamp,
            last_read_ms: stamp,
        };
        if let Ok(mut state) = self.state.lock() {
            state.temps.retain(|existing| existing.name != entry.name);
            state.temps.push(entry.clone());
        }
        entry
    }

    /// 已登记的临时结果（渲染路径可调；按创建时间倒序）。
    pub fn temps(&self) -> Vec<TempEntry> {
        let Ok(state) = self.state.lock() else {
            return Vec::new();
        };
        let mut temps = state.temps.clone();
        temps.sort_by_key(|t| std::cmp::Reverse(t.created_at_ms));
        temps
    }

    /// 手动清理一件（用户点"清理"才走这里，**绝不自动删**）。
    ///
    /// 先删表再销登记：表已经不在也把登记销掉（返回 `true` 表示登记被清掉）。
    ///
    /// 两处都删：`rds_tmp.<名>`（新口径的共享临时区）与 `<名>`（留在 `memory.main` 的旧口径表）。
    /// 为什么容这两处：结果集 / 洞察样本是历史上建在 `memory.main` 的，名字（那时的口径
    /// 还带 `tmp_q_` 前缀）已经被洞察的引用模板按裸标识符吃进 SQL，搬 schema 会连带改一片
    /// 模板；所以这一刀先做到"登记 + 手工清得掉"，两处都认。
    pub fn drop_temp(&self, name: &str) -> Result<bool, String> {
        if name.trim().is_empty() {
            return Err("临时结果名不能为空".to_string());
        }
        let bare = name
            .strip_prefix(&format!("{SHARED_TEMP_PATH}."))
            .or_else(|| name.strip_prefix(&format!("{SHARED_TEMP_SCHEMA}.")))
            .unwrap_or(name);
        let quoted = bare.replace('"', "\"\"");
        // 钉死 `memory.rds_tmp`：控制连接哪天被 `USE` 过也不至于删到源上的同名表
        self.run_control(&format!(
            "DROP TABLE IF EXISTS {SHARED_TEMP_PATH}.\"{quoted}\""
        ))?;
        // 旧口径（`memory.main`）的同一张表：不在就静默跳过，删成功与否都继续走销登记
        let _ = self.run_control(&format!("DROP TABLE IF EXISTS \"{quoted}\""));
        super::DuckDBManager::temp_table_manager().unregister(bare);
        let removed = self
            .state
            .lock()
            .map(|mut state| {
                let before = state.temps.len();
                state
                    .temps
                    .retain(|entry| entry.name != name && entry.name != bare);
                before != state.temps.len()
            })
            .unwrap_or(false);
        Ok(removed)
    }

    /// 清空一件临时结果（`rds_tmp` 表只留结构、删掉全部行）。
    ///
    /// 与 [`Self::drop_temp`] 的分工：**不删表、不销登记**，表名与来源身份保持不变，
    /// 因此不会影响面板按前缀列出的行。落点钉死 `memory.rds_tmp`，与删除同一条控制通道。
    pub fn truncate_temp(&self, name: &str) -> Result<(), String> {
        if name.trim().is_empty() {
            return Err("临时结果名不能为空".to_string());
        }
        let bare = name
            .strip_prefix(&format!("{SHARED_TEMP_PATH}."))
            .or_else(|| name.strip_prefix(&format!("{SHARED_TEMP_SCHEMA}.")))
            .unwrap_or(name);
        let quoted = bare.replace('"', "\"\"");
        self.run_control(&format!("TRUNCATE TABLE {SHARED_TEMP_PATH}.\"{quoted}\""))
    }

    /// 把一件表层临时结果改名为 `new_name`，并同步全局登记表与实例登记册。
    ///
    /// 校验顺序：空名 → 底座 / 系统 catalog 保留名 → 新名已被占用（实例册 + 全局登记表）。
    /// 落点钉死 `memory.rds_tmp`；旧口径 `memory.main` 的同名历史表不在重命名范围。
    /// 成功后表名与两份登记册一致，面板按新名列出。
    pub fn rename_temp(&self, old_name: &str, new_name: &str) -> Result<String, String> {
        let bare_old = old_name
            .strip_prefix(&format!("{SHARED_TEMP_PATH}."))
            .or_else(|| old_name.strip_prefix(&format!("{SHARED_TEMP_SCHEMA}.")))
            .unwrap_or(old_name)
            .trim()
            .to_string();
        if bare_old.is_empty() {
            return Err("临时结果名不能为空".to_string());
        }
        let cleaned = super::temp_table::temp_table::sanitize_description(new_name);
        if cleaned.is_empty() {
            return Err("新表名不能为空".to_string());
        }
        if RESERVED_ALIASES.contains(&cleaned.as_str()) {
            return Err(format!(
                "名字 `{cleaned}` 是底座 / 系统 catalog 的名字，换一个"
            ));
        }
        if cleaned == bare_old {
            return Ok(cleaned);
        }
        // 占用校验：实例登记册在册、或全局登记表已被占用，都不让位
        let taken_by_instance = self.temps().iter().any(|entry| entry.name == cleaned);
        let taken_by_registry = DuckDBManager::temp_table_manager()
            .owner_of(&cleaned)
            .is_some();
        if taken_by_instance || taken_by_registry {
            return Err(format!("名字 `{cleaned}` 已被占用，换一个"));
        }

        let old_quoted = bare_old.replace('"', "\"\"");
        let new_quoted = cleaned.replace('"', "\"\"");
        self.run_control(&format!(
            "ALTER TABLE {SHARED_TEMP_PATH}.\"{old_quoted}\" RENAME TO \"{new_quoted}\""
        ))?;

        // 两份登记册同步换名（保留 owner / 备注）
        DuckDBManager::temp_table_manager().rename(&bare_old, &cleaned);
        self.rename_temp_registration(&bare_old, &cleaned);
        Ok(cleaned)
    }

    /// 实例登记册（`state.temps`）里的表换名：保留 `created_by` / `note` / 时间戳。
    ///
    /// 旧名不在册时静默返回（登记表那一份才是按档收批的凭据，实例册只是展示投影）。
    pub fn rename_temp_registration(&self, old_name: &str, new_name: &str) {
        if let Ok(mut state) = self.state.lock()
            && let Some(entry) = state.temps.iter_mut().find(|entry| entry.name == old_name)
        {
            entry.name = new_name.to_string();
        }
    }

    /// 收掉某个 owner 名下的临时结果（关文档 / 关模块时调）。
    ///
    /// 名单是**两处并集**：实例登记册（用户看得见、点得掉的那一份）与临时表管理器
    /// （TTL / 上限用的那一份）。控制连接重开过时实例册可能先空、管理器那份还在，
    /// 只查一处会漏收。
    ///
    /// 单张删除复用 [`Self::drop_temp`]（同一套落点 + 销登记），失败不阻断其余表，
    /// 收完回第一条错。
    pub fn drop_temps_of(&self, owner: &str) -> Result<usize, String> {
        let mut names: Vec<String> = self
            .temps()
            .into_iter()
            .filter(|entry| entry.created_by == owner)
            .map(|entry| entry.name)
            .collect();
        for name in super::DuckDBManager::temp_table_manager().list_by_owner(owner) {
            if !names.iter().any(|existing| existing == &name) {
                names.push(name);
            }
        }
        let mut dropped = 0;
        let mut first_error: Option<String> = None;
        for name in names {
            match self.drop_temp(&name) {
                Ok(true) => dropped += 1,
                Ok(false) => {}
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(dropped),
        }
    }

    /// 清空 `rds_tmp` 里**所有已登记**的临时结果（用户点"全部清理"）。
    pub fn drop_all_temps(&self) -> Result<usize, String> {
        let names: Vec<String> = self.temps().into_iter().map(|entry| entry.name).collect();
        let mut dropped = 0;
        for name in names {
            if self.drop_temp(&name).unwrap_or(false) {
                dropped += 1;
            }
        }
        Ok(dropped)
    }

    /// 写语句的车道：拿它的语句之间串行，读语句不拿（并发不被写阻塞）。
    ///
    /// 锁被前一句的 panic 污染时**恢复它**（`into_inner`），别让整个实例从此不能写。
    fn write_lane(&self) -> std::sync::MutexGuard<'_, ()> {
        self.write_lane
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl AnalysisSession {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn is_open(&self) -> bool {
        !self.closed.load(Ordering::SeqCst)
    }

    /// 底层连接的**共享句柄**（`Arc<Mutex<Connection>>`）。
    ///
    /// 给"进程单例"这类历史入口用：它们要的是 `lock()` 之后直接 `prepare` / `execute`，
    /// 不想改签名。注意走这里**绕开**写车道与超时——只给内部短语句（CTAS 临时表、TTL 清理）用；
    /// 用户 SQL 一律走 [`Self::run`]。
    pub fn connection_handle(&self) -> Arc<Mutex<Connection>> {
        self.conn.clone()
    }

    /// 本会话的写角色（全局库是否可写由它决定）。
    pub fn role(&self) -> SessionRole {
        self.role
    }

    pub fn info(&self) -> SessionInfo {
        let running_sql = self
            .running_sql
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        SessionInfo {
            id: self.id.clone(),
            label: self.label.clone(),
            owner: self.owner.clone(),
            role: self.role,
            created_at_ms: self.created_at_ms.load(Ordering::SeqCst),
            last_used_ms: self.last_used_ms.load(Ordering::SeqCst),
            queries: self.queries.load(Ordering::SeqCst),
            open: self.is_open(),
            running: running_sql.is_some(),
            current_sql: running_sql.as_ref().map(|running| running.sql.clone()),
            running_since_ms: running_sql.as_ref().map(|running| running.started_at_ms),
        }
    }

    /// 归档写闸门：任何会话都不能写 `rds_archive`（冻结快照只读）。
    fn guard_archive_write(
        &self,
        report: &rds_sql::guard::SqlWriteReport,
    ) -> Result<(), CoreError> {
        if report.touches_archive_schema {
            return Err(common_error(
                "归档 schema rds_archive 不能 ATTACH / DETACH / 切 schema / 改 search_path；\
                 表资产是冻结快照，请先分发或引用到项目再修改",
            ));
        }
        if report.writes_archive {
            return Err(common_error(
                "归档 schema rds_archive 只读：这条语句会改写表资产快照。\
                 请先把资产分发 / 引用到项目，在 analytics 里改完再归档",
            ));
        }
        Ok(())
    }

    /// 写闸门：归档快照全角色只读；分类不了的语句除系统会话外一律拒。
    ///
    /// 全局分析库（`rds_global`）已退役，这里不再有「拒写全局」这一层——全局表资产
    /// 走 CAS 里的 parquet，写入只发生在资产动作里，不经过分析会话。
    fn guard_writes(&self, sql: &str) -> Result<(), CoreError> {
        let report = rds_sql::guard::write_report(sql, rds_sql::SqlDialect::Duckdb);
        self.guard_archive_write(&report)?;
        if self.role == SessionRole::System {
            return Ok(());
        }
        if let Some(reason) = report.unclassifiable {
            return Err(common_error(format!(
                "写闸门无法确认这条语句不会改动库文件，已拒绝：{reason}"
            )));
        }
        Ok(())
    }

    /// 在**本条会话**上执行一句：写语句走实例写车道，超时只中断本会话。
    pub fn run(&self, sql: &str) -> Result<shared::models::QueryResult, CoreError> {
        let timeout = self
            .instance
            .upgrade()
            .map(|instance| instance.timeout())
            .unwrap_or(Duration::from_millis(DEFAULT_STATEMENT_TIMEOUT_MS));
        self.run_with_timeout(sql, timeout)
    }

    /// 带超时的执行（超时 = 中断本会话的语句，返回一句可读错误）。
    ///
    /// 读语句不进写车道：共享实例的好处是读能并发，别被写排队拖住。
    pub fn run_with_timeout(
        &self,
        sql: &str,
        timeout: Duration,
    ) -> Result<shared::models::QueryResult, CoreError> {
        if !self.is_open() {
            return Err(common_error("这条分析会话已经关了，重新开一条再执行"));
        }
        // 闸门放在 `is_write` 之前：被拒绝的语句不该再进写车道 / 起看门狗。
        self.guard_writes(sql)?;
        let is_write = !crate::driver::utils::returns_rows(sql);
        // `upgrade` 出来的 Arc 必须活在 guard 之前：guard 借着它（只在 Arc 存活期间有效）
        let instance = self.instance.upgrade();
        let _lane = if is_write {
            instance.as_ref().map(|instance| instance.write_lane())
        } else {
            None
        };

        let done = Arc::new(AtomicBool::new(false));
        let timed_out = Arc::new(AtomicBool::new(false));
        // 健康度面板要能说出「谁在跑、跑的是哪一条」：真正开跑前置位，
        // 走人（含超时 / 中断 / 锁污染这些提前返回）由 `Drop` 清位。
        let _running = RunningSqlGuard::enter(&self.running_sql, sql);
        let watchdog = spawn_watchdog(
            timeout,
            done.clone(),
            timed_out.clone(),
            self.interrupt.clone(),
        );

        let outcome = {
            let conn = self
                .conn
                .lock()
                .map_err(|_| common_error("会话连接锁被污染（上一条语句崩了），重开一条会话"))?;
            run_sql_on(&conn, &self.running, sql)
        };

        done.store(true, Ordering::SeqCst);
        if let Some(handle) = watchdog {
            let _ = handle.join();
        }

        self.queries.fetch_add(1, Ordering::SeqCst);
        self.last_used_ms.store(now_ms(), Ordering::SeqCst);

        match outcome {
            Ok(result) => Ok(result),
            Err(error) => {
                if timed_out.load(Ordering::SeqCst) {
                    return Err(common_error(format!(
                        "语句超过 {} ms 被中断（本会话已恢复，可继续执行）",
                        timeout.as_millis()
                    )));
                }
                // 用户点「取消」也走同一条中断：DuckDB 回的是 INTERRUPT 原文，
                // 面板上要能一眼看出「这是被中断，不是 SQL 写错」——所以换成人话再交出去。
                let text = error.to_string();
                let lowered = text.to_lowercase();
                if lowered.contains("interrupt")
                    || lowered.contains("cancelled")
                    || lowered.contains("canceled")
                {
                    return Err(common_error(format!(
                        "查询已被中断（本会话已恢复，可继续执行）：{text}"
                    )));
                }
                Err(error)
            }
        }
    }

    /// 一条 SQL 在本会话里**直接落成一张 Query 档临时表**（`CREATE TABLE … AS`），
    /// 数据不过 Rust：回表名 + 列 + 行数，行留在库里。
    ///
    /// 与 [`Self::run`] 的分工：`run` 把结果全部取回（行进内存），这个方法只留表。
    /// 分析通道的编辑器结果本来就在引擎里——取回 Rust 再建一遍表等于白搬一份（K10c）。
    ///
    /// 三条语句都走 [`Self::run`]：闸门 / 写车道 / 超时 / 中断一条都不少。
    /// CTAS 是重活，取消按钮必须按得断——所以**不能**借 [`Self::connection_handle`]
    /// 裸执行（那条路绕开看门狗，长 CTAS 会挂住到天亮）。
    pub fn run_into_temp_table(
        &self,
        sql: &str,
        description: &str,
    ) -> Result<CreatedTempTable, CoreError> {
        let table =
            crate::duckdb::generate_unique_name(crate::duckdb::TempTableSource::Query, description);
        self.ctas_into_temp_table(table, sql, description)
    }

    /// 同 [`Self::run_into_temp_table`]，但**表名由用户给**（数据对象面板表层）：
    /// 结果集 / 载入副本进 `memory.rds_tmp` 后，挤在 SQL 里的名字就是用户确认过的那个裸名，
    /// 不能再挂时间戳与随机尾——否则每次重载都换名字，配方（记录）与库里的表永远对不上。
    ///
    /// 撞名按**覆盖**语义（先 `DROP TABLE IF EXISTS`）：记录驱动的表层不做"收养"，
    /// 同名 = 同一张表，重载就是把旧表换掉。
    pub fn run_into_temp_table_named(
        &self,
        sql: &str,
        name: &str,
    ) -> Result<CreatedTempTable, CoreError> {
        let target = crate::duckdb::temp_table::qualified(name);
        // 覆盖：残留旧表会让 `CREATE TABLE` 撞名
        if let Err(error) = self.run(&format!("DROP TABLE IF EXISTS {target}")) {
            return Err(common_error(format!("清旧表失败（{name}）：{error}")));
        }
        self.ctas_into_temp_table(name.to_string(), sql, name)
    }

    /// `CREATE TABLE target AS sql` + 行数 / 列 / 类型，末尾登记。
    ///
    /// `table` 是**裸名**（登记表与 `CreatedTempTable` 都以裸名认领），`target` 由此处按
    /// `memory.rds_tmp` 拼；`description` 只用于报错原话。
    fn ctas_into_temp_table(
        &self,
        table: String,
        sql: &str,
        description: &str,
    ) -> Result<CreatedTempTable, CoreError> {
        let target = crate::duckdb::temp_table::qualified(&table);
        if let Err(error) = self.run(&format!("CREATE TABLE {target} AS {sql}")) {
            // CTAS 在失败时是否留半成品随版本变：幂等收一次，别留空壳表
            let _ = self.run(&format!("DROP TABLE IF EXISTS {target}"));
            return Err(common_error(format!(
                "分析结果建表失败（{description}）：{error}"
            )));
        }
        let counted = self.run(&format!("SELECT count(*) FROM {target}"));
        // 列 / 类型走 `DESCRIBE`：`SELECT * FROM t LIMIT 0` 取不到类型——
        // `run_sql_on` 在没有任何行时回的是"带列名、不带 Arrow 批"的空结果，
        // 类型事实只能从 catalog 这一侧拿（`column_name` / `column_type` 两列）。
        let described = self.run(&format!("DESCRIBE {target}"));
        let (rows, columns, column_types) = match (counted, described) {
            (Ok(counted), Ok(described)) => {
                let rows = counted_row(counted).unwrap_or(0);
                let (columns, column_types) = described_columns(described);
                (rows, columns, column_types)
            }
            (counted, described) => {
                // 表已经建好但读不出元数据：收掉它，别留一张没人认领的表
                let _ = self.run(&format!("DROP TABLE IF EXISTS {target}"));
                let error = counted
                    .err()
                    .or_else(|| described.err())
                    .map(|error| error.to_string())
                    .unwrap_or_default();
                return Err(common_error(format!(
                    "分析结果建表后读元数据失败（{description}）：{error}"
                )));
            }
        };
        // 登记放在最后：登记 = 宣告"这张表可以被清理口径看见"，半成品不该进登记表
        DuckDBManager::register_temp_table(
            &table,
            crate::duckdb::TempTableSource::Query.default_owner(),
        );
        Ok(CreatedTempTable {
            table,
            columns,
            column_types,
            rows,
        })
    }

    /// 中断本会话正在跑的语句（**只影响自己**）。返回"有没有语句可中断"。
    pub fn interrupt(&self) -> bool {
        if !self.running.load(Ordering::SeqCst) {
            return false;
        }
        self.interrupt.interrupt();
        true
    }

    /// 把一批源挂进**本会话**（`ATTACH` 出的 catalog 是实例级的，所有会话都能看见）。
    ///
    /// 为什么挂在会话连接上、不挂控制连接：L2（Oracle）的凭据是**会话级** `SECRET`，
    /// 与 `ATTACH` 必须落在同一个会话；挂在控制连接上，查询方会话里没有那个 Secret。
    ///
    /// 挂载实现只有一处（`federation::session::mount_into`），这里不另写一套。
    /// 单个源挂不上不抛（状态即结论）；只有「别名重复 / 扩展装不上」这类整批失败才返回 `Err`。
    pub fn mount_sources(
        &self,
        sources: &[super::federation::registry::FederatedSource],
    ) -> Result<Vec<super::federation::registry::MountedSource>, String> {
        use super::federation::registry::{MountState, MountedSource};

        if !self.is_open() {
            return Err("这条分析会话已经关了，重新开一条再挂源".to_string());
        }
        // 第 2g 项：先按实例的别名登记核对归属，再决定挂哪些。
        // 别名被**别的源**占着 → 这个源判 Failed（原话说明），绝不"看到已存在就算挂上"；
        // 名额归自己（同 conn_id 重复挂）→ 幂等，照常挂（`attach_source` 会认已挂）。
        let instance = self.instance.upgrade();
        let mut granted: Vec<super::federation::registry::FederatedSource> = Vec::new();
        let mut refusals: Vec<(String, String)> = Vec::new();
        for source in sources {
            let owner = instance
                .as_ref()
                .and_then(|instance| instance.alias_owner(&source.alias));
            match owner {
                Some(held) if held != source.conn_id => refusals.push((
                    source.alias.clone(),
                    format!(
                        "源 {}：别名 {} 已被另一个源（连接 {held}）占用，换个别名再挂；\
                         这个源本批不参与查询（别名是实例级的，不会替你改名）",
                        source.alias, source.alias
                    ),
                )),
                _ => granted.push(source.clone()),
            }
        }
        // 自己的源登记进别名表（`conn_id → 别名`）：之后冲突判定、面板查挂载都靠它。
        if let Some(instance) = instance.as_ref() {
            for source in &granted {
                instance.reserve_alias(&source.alias, &source.conn_id, source.kind)?;
            }
        }
        let mounted = if granted.is_empty() {
            Vec::new()
        } else {
            let conn = self
                .conn
                .lock()
                .map_err(|_| "会话连接锁被污染（上一条语句崩了），重开一条会话".to_string())?;
            super::federation::session::mount_into(&conn, &granted)?
        };
        // 按原顺序拼回去：被拒的源以 Failed 出现（界面上一眼看到是"谁被占了"）
        let mut ordered = Vec::with_capacity(sources.len());
        let mut mounted_iter = mounted.into_iter();
        for source in sources {
            if let Some((_, reason)) = refusals.iter().find(|(alias, _)| alias == &source.alias) {
                ordered.push(MountedSource {
                    source: source.clone(),
                    state: MountState::Failed(reason.clone()),
                });
            } else if let Some(next) = mounted_iter.next() {
                ordered.push(next);
            }
        }
        if let Ok(mut stored) = self.mounted.lock() {
            for entry in &ordered {
                stored.retain(|existing| existing.alias() != entry.alias());
                stored.push(entry.clone());
            }
        }
        Ok(ordered)
    }

    /// 本会话最近一次挂载的逐源状态（纯内存读，渲染路径可调）。
    pub fn mounted_sources(&self) -> Vec<super::federation::registry::MountedSource> {
        self.mounted
            .lock()
            .map(|stored| stored.clone())
            .unwrap_or_default()
    }

    /// 把本会话的挂载**记录**对齐到给定别名集合（**只动记录，不 `DETACH`**）。
    ///
    /// 用途：一条文档从联邦切回本地加速（或反过来）时，会话按 owner 复用，
    /// 旧通道挂的源会一直留在 `mounted_sources()` 里，面板的「会话源」就同时显示
    /// 两套通道的源。`ATTACH` 是实例级事实（可能还有别的会话在用），所以这里只清
    /// 本会话的视图，源段的「已挂载」仍由实例事实回答——用户没点卸载就不替它卸。
    ///
    /// `aliases` 是**本通道真正要用**的那些别名；按别名比对（会保留冲突让位后的实际名）。
    pub fn retain_mounted(&self, aliases: &[String]) {
        if let Ok(mut stored) = self.mounted.lock() {
            stored.retain(|entry| aliases.iter().any(|alias| alias == entry.alias()));
        }
    }

    /// 把某一条挂载从本会话的记录里摘掉（源段「卸载」时对**所有**会话调一次）。
    ///
    /// 与 `retain_mounted` 的分工：那个按"本通道要哪几个"整体对齐，这个只摘一个名字；
    /// 两者都**不动实例上的 `ATTACH`**——真 `DETACH` 只由 [`Self::unmount_conn`] 做一次。
    pub fn forget_mounted(&self, alias: &str) {
        if let Ok(mut stored) = self.mounted.lock() {
            stored.retain(|entry| entry.alias() != alias);
        }
    }

    /// 借本会话的连接跑一小段逻辑（**不接管执行**：只给需要直接 `execute_batch` 的调用方，
    /// 例如 `DETACH` / `CREATE VIEW` 这类必须拿到原始连接的活）。
    ///
    /// 走这里**不经过**写车道与超时（调用方自己是事件路径、语句都很短）；要执行用户 SQL
    /// 一律用 [`Self::run`] / [`Self::run_with_timeout`]。
    pub fn with_connection<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        if !self.is_open() {
            return Err("这条分析会话已经关了，重新开一条再执行".to_string());
        }
        let conn = self
            .conn
            .lock()
            .map_err(|_| "会话连接锁被污染（上一条语句崩了），重开一条会话".to_string())?;
        f(&conn)
    }

    /// 切本会话的默认 catalog（联邦主源 / 本地加速用），并把共享临时区**钉回** `search_path`。
    ///
    /// 为什么必须一起设：`USE <源>` 会把 `search_path` 重置成 `<源>.main`，`rds_tmp` 里的
    /// 临时结果集当场"消失"（2.0.1 实测：此时裸 schema 名报 `No catalog + schema named "rds_tmp"`）。
    /// 这里写全限定 `memory.rds_tmp`，主源与临时表都能按裸名解析，底座（`analytics`，
    /// 全局库 `rds_global` 已退役）则**不在默认路径里**——本地加速因此看不见底座
    /// （显式限定仍可达）。
    ///
    /// 只接受标识符字符：别名来自 `MountRegistry` 与驱动的校验，但这里是拼 SQL 的地方，
    /// 宁可多一条白名单检查，也不让一个精心构造的别名变成第二条语句。
    pub fn use_catalog(&self, alias: &str) -> Result<(), String> {
        if !valid_alias(alias) {
            return Err(format!("别名 {alias:?} 里有不允许的字符，拒绝拿去拼 SQL"));
        }
        // 两条语句必须同一次 `execute_batch`：`USE` 成功而 `SET` 没跟上，会话就停在
        // "主源切了、临时表却看不见"的半截状态。
        let sql = format!("USE {alias}; SET search_path = '{alias}.main,{SHARED_TEMP_PATH}'");
        let outcome = self
            .with_connection(|conn| conn.execute_batch(&sql).map_err(|error| error.to_string()));
        match outcome {
            Ok(()) => {
                // 内部切库是引擎自己的动作（联邦主源切别名）；切成功才记：
                // 失败时主源没变，记下来会让面板把小标写错
                if let Ok(mut primary) = self.primary.lock() {
                    *primary = Some(alias.to_string());
                }
                if let Ok(mut note) = self.primary_note.lock() {
                    *note = None; // 用户显式选过了，回退说明就该收起来
                }
                Ok(())
            }
            Err(error) => {
                let reason = format!("切主源到 {alias} 失败：{error}");
                // 失败也要说出来：否则用户只看到“怎么没换”
                if let Ok(mut note) = self.primary_note.lock() {
                    *note = Some(reason.clone());
                }
                Err(reason)
            }
        }
    }

    /// 按会话**当前**的主源重建 `search_path`（`USE memory; DETACH …` 之后必调）。
    ///
    /// 重挂 / 卸源这类动作先把会话拽回 `memory`，`search_path` 也跟着变成 `memory.main`；
    /// 不重建就会出现"主源还在、临时表却解析不到"。主源已经不在（被卸掉）时退到 `memory`
    /// 并把原因写在 `primary_note` 上，不让会话卡在一个不存在的 catalog 上。
    pub fn reset_search_path(&self) -> Result<(), String> {
        match self.primary_alias().as_deref() {
            Some(alias) if valid_alias(alias) => {
                let sql = format!("SET search_path = '{alias}.main,{SHARED_TEMP_PATH}'");
                let outcome = self.with_connection(|conn| {
                    conn.execute_batch(&sql).map_err(|error| error.to_string())
                });
                if outcome.is_ok() {
                    return Ok(());
                }
                // 主源已被卸（catalog 不在了）：清记录、留说明，再退到 memory
                if let Ok(mut slot) = self.primary.lock() {
                    *slot = None;
                }
                if let Ok(mut note) = self.primary_note.lock() {
                    *note = Some(format!(
                        "主源 {alias} 已不在，默认目录回退到 memory：{}",
                        outcome.err().unwrap_or_default()
                    ));
                }
                self.reset_search_path()
            }
            _ => {
                let sql = format!("SET search_path = '{SHARED_MAIN_PATH},{SHARED_TEMP_PATH}'");
                self.with_connection(|conn| {
                    conn.execute_batch(&sql)
                        .map_err(|error| format!("设 search_path 失败：{error}"))
                })
            }
        }
    }

    /// 本会话当前的主源别名（纯内存读；没切过就是 `None`）。
    pub fn primary_alias(&self) -> Option<String> {
        self.primary.lock().ok().and_then(|slot| slot.clone())
    }

    /// 本会话「主源为什么不是你要的那个」的说明（纯内存读）
    pub fn primary_note(&self) -> Option<String> {
        self.primary_note.lock().ok().and_then(|slot| slot.clone())
    }

    /// 记一条主源回退说明（`None` = 收起来）
    pub(crate) fn set_primary_note(&self, note: Option<String>) {
        if let Ok(mut slot) = self.primary_note.lock() {
            *slot = note;
        }
    }

    fn close(&self) {
        // 先中断：关会话时正在跑的语句不该把界面卡住
        self.interrupt();
        self.closed.store(true, Ordering::SeqCst);
    }
}

/// 「正在执行的语句」槽位的进入 / 离开守卫。
///
/// 清位放 `Drop` 而不是逐个 `return` 前手写：`run_with_timeout` 有五条提前返回
/// （超时中断、取消中断、连接锁污染……），漏掉任何一条都会让健康度面板看到
/// 一条永远在跑的幽灵语句。
struct RunningSqlGuard<'a> {
    slot: &'a Mutex<Option<RunningQuery>>,
}

impl<'a> RunningSqlGuard<'a> {
    fn enter(slot: &'a Mutex<Option<RunningQuery>>, sql: &str) -> Self {
        let mut current = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *current = Some(RunningQuery {
            sql: running_sql_head(sql),
            started_at_ms: now_ms(),
        });
        drop(current);
        Self { slot }
    }
}

impl Drop for RunningSqlGuard<'_> {
    fn drop(&mut self) {
        let mut current = self
            .slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *current = None;
    }
}

/// 记录用的语句开头：按字符裁到 [`RUNNING_SQL_HEAD_CHARS`]，超长补省略号。
fn running_sql_head(sql: &str) -> String {
    let trimmed = sql.trim();
    let total = trimmed.chars().count();
    if total <= RUNNING_SQL_HEAD_CHARS {
        return trimmed.to_string();
    }
    let mut head: String = trimmed.chars().take(RUNNING_SQL_HEAD_CHARS).collect();
    head.push('…');
    head
}

fn spawn_watchdog(
    timeout: Duration,
    done: Arc<AtomicBool>,
    timed_out: Arc<AtomicBool>,
    interrupt: Arc<InterruptHandle>,
) -> Option<thread::JoinHandle<()>> {
    if timeout.is_zero() || timeout == Duration::from_secs(u64::MAX / 1000) {
        return None;
    }
    let started = Instant::now();
    Some(thread::spawn(move || {
        loop {
            if done.load(Ordering::SeqCst) {
                return;
            }
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                timed_out.store(true, Ordering::SeqCst);
                interrupt.interrupt();
                return;
            }
            let remaining = timeout - elapsed;
            thread::sleep(remaining.min(Duration::from_millis(20)));
        }
    }))
}

fn common_error(message: impl Into<String>) -> CoreError {
    CoreError::common(shared::error::CommonError::General(message.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(tag: &str) -> Arc<AnalysisInstance> {
        AnalysisInstance::open_tagged(tag, Duration::from_millis(3000)).expect("开实例")
    }

    /// 引用计数（不变量 §6）：只数「真挂着」的会话，排除发起卸载者；有人持有时话术要点名。
    #[test]
    fn holders_count_only_the_sessions_that_really_hold_the_alias() {
        let sessions = vec![
            (
                "doc-a".to_string(),
                "编辑器 · 分析.sql".to_string(),
                vec!["shop".to_string()],
            ),
            (
                "doc-b".to_string(),
                "编辑器 · 报表.sql".to_string(),
                vec!["warehouse".to_string()],
            ),
            (
                "accel:C1".to_string(),
                "加速档 C1".to_string(),
                vec!["shop".to_string()],
            ),
        ];
        assert_eq!(
            holders_of("shop", &["accel:C1"], &sessions),
            ["编辑器 · 分析.sql".to_string()],
            "发起者自己的会话要排除，没挂它的会话不算；返回标签而不是 owner id"
        );
        assert_eq!(holders_of("shop", &[], &sessions).len(), 2);
        assert!(holders_of("gone", &[], &sessions).is_empty());

        let holders = holders_of("shop", &[], &sessions);
        let refusal = detach_refusal("shop", &holders).expect("有人持有必须拒");
        assert!(refusal.contains("2 个文档会话"), "{refusal}");
        assert!(
            refusal.contains("编辑器 · 分析.sql") && refusal.contains("加速档 C1"),
            "要点名谁在用，用户才知道去关哪个：{refusal}"
        );
        assert!(
            detach_refusal("shop", &[]).is_none(),
            "没人持有要放行（别把正常卸载也拦下）"
        );
    }

    /// D17：`accel:` 键只有一处来源；残键 `accel:`（空连接 id）不算加速 owner。
    #[test]
    fn accel_owner_key_is_single_sourced() {
        assert_eq!(AnalysisInstance::accel_owner("C_x"), "accel:C_x");
        assert!(AnalysisInstance::is_accel_owner("accel:C_x"));
        assert!(
            !AnalysisInstance::is_accel_owner("accel:"),
            "空尾巴是残键，不能当加速档"
        );
        assert!(!AnalysisInstance::is_accel_owner("C_x"));
        assert!(!AnalysisInstance::is_accel_owner("process"));
    }

    /// `rds_archive` 是只读快照层：任何会话的 DDL/DML 都必须在 SQL 闸门被拒。
    #[test]
    fn archive_schema_rejects_writes_for_every_session() {
        let instance = instance("t_archive_guard");
        let session = instance.open_session("doc-a", "编辑器 A").expect("开 A");

        let err = session
            .run_with_timeout(
                "CREATE TABLE rds_archive.arc_should_not_exist AS SELECT 1 AS id",
                Duration::from_secs(3),
            )
            .expect_err("归档 schema 不能写");
        let text = format!("{err}");
        assert!(
            text.contains("rds_archive") && text.contains("只读"),
            "拒绝原因要指向归档 schema 只读：{text}"
        );

        let err = session
            .run_with_timeout("USE rds_archive", Duration::from_secs(3))
            .expect_err("不能切到归档 schema");
        assert!(format!("{err}").contains("rds_archive"), "拒绝原因：{err}");

        instance.close_all_sessions();
    }

    /// 会话 A 在 `main` 里建的**持久**表，会话 B 立刻看得见（catalog 实例级共享）。
    #[test]
    fn persistent_tables_are_shared_across_sessions() {
        let instance = instance("t_share");
        let left = instance.open_session("doc-a", "编辑器 A").expect("开 A");
        let right = instance.open_session("doc-b", "编辑器 B").expect("开 B");

        left.run_with_timeout(
            "CREATE TABLE shared_orders(id INTEGER, amount INTEGER)",
            Duration::from_secs(3),
        )
        .expect("建表");
        left.run_with_timeout(
            "INSERT INTO shared_orders VALUES (1, 10), (2, 20)",
            Duration::from_secs(3),
        )
        .expect("插行");

        let result = right
            .run_with_timeout(
                "SELECT id, amount FROM shared_orders ORDER BY id",
                Duration::from_secs(3),
            )
            .expect("B 读 A 建的表");
        assert_eq!(result.total_rows(), 2, "catalog 共享：B 应看到 A 的持久表");

        instance.close_all_sessions();
    }

    /// `TEMP` 表**会话级**：这是 DuckDB 语义，也正是"一个编辑器一条会话"的边界。
    #[test]
    fn temp_tables_stay_inside_one_session() {
        let instance = instance("t_temp");
        let left = instance.open_session("doc-a", "编辑器 A").expect("开 A");
        let right = instance.open_session("doc-b", "编辑器 B").expect("开 B");

        left.run_with_timeout(
            "CREATE TEMP TABLE scratch_only_here AS SELECT 42 AS answer",
            Duration::from_secs(3),
        )
        .expect("建 TEMP");
        left.run_with_timeout("SELECT * FROM scratch_only_here", Duration::from_secs(3))
            .expect("自己看得见");

        let other =
            right.run_with_timeout("SELECT * FROM scratch_only_here", Duration::from_secs(3));
        let message = other.expect_err("另一个会话不该看到 TEMP 表").to_string();
        assert!(
            message.contains("scratch_only_here")
                || message.to_lowercase().contains("does not exist"),
            "应为 Catalog Error，实际：{message}"
        );
    }

    /// `rds_tmp` 是实例级共享层：跨会话可见，清理只在手动调用时发生。
    #[test]
    fn shared_temp_schema_is_visible_and_only_cleaned_manually() {
        let instance = instance("t_tmp");
        let left = instance.open_session("doc-a", "编辑器 A").expect("开 A");
        let right = instance.open_session("doc-b", "编辑器 B").expect("开 B");

        left.run_with_timeout(
            "CREATE TABLE rds_tmp.result_set_1 AS SELECT * FROM range(3)",
            Duration::from_secs(3),
        )
        .expect("写共享临时");
        instance.register_temp("result_set_1", left.id(), "结果集 1 · 3 行");

        let seen = right
            .run_with_timeout("SELECT * FROM rds_tmp.result_set_1", Duration::from_secs(3))
            .expect("B 读共享临时");
        assert_eq!(seen.total_rows(), 3, "rds_tmp 跨会话可见");

        assert_eq!(instance.temps().len(), 1, "只登记一件");
        assert!(
            instance.drop_temp("result_set_1").expect("清理"),
            "手动清理应成功"
        );
        assert!(instance.temps().is_empty(), "登记应销掉");
        assert!(
            right
                .run_with_timeout(
                    "SELECT count(*) FROM rds_tmp.result_set_1",
                    Duration::from_secs(3)
                )
                .is_err(),
            "清理后两个会话都读不到"
        );
    }

    /// 清空只删行、不删表、不销登记：表名与来源身份保持，面板按前缀仍列得到。
    #[test]
    fn truncate_temp_keeps_table_and_registration() {
        let instance = instance("t_trunc");
        let left = instance.open_session("doc-a", "编辑器 A").expect("开 A");
        left.run_with_timeout(
            "CREATE TABLE rds_tmp.truncated_1 AS SELECT * FROM range(3)",
            Duration::from_secs(3),
        )
        .expect("写共享临时");
        instance.register_temp("truncated_1", left.id(), "结果集 1 · 3 行");

        instance.truncate_temp("truncated_1").expect("清空");

        let seen = left
            .run_with_timeout("SELECT * FROM rds_tmp.truncated_1", Duration::from_secs(3))
            .expect("清空后仍可读");
        assert_eq!(seen.total_rows(), 0, "清空后表留结构、无行");
        assert_eq!(instance.temps().len(), 1, "清空不销登记");
    }

    /// 重命名：表改到新名，实例登记册与全局登记表同步换名、保留 owner；占用名 / 保留名拒绝。
    #[test]
    fn rename_temp_swaps_table_and_registration() {
        let instance = instance("t_rename_temp");
        let session = instance.open_session("doc-a", "编辑器").expect("开会话");
        session
            .run_with_timeout(
                "CREATE TABLE rds_tmp.old_name AS SELECT 3 AS n",
                Duration::from_secs(3),
            )
            .expect("建共享临时");
        // 全局登记表 + 实例登记册两处都登记（与 register_temp_table 同一口径）
        DuckDBManager::register_temp_table("old_name", "process");
        // 测试实例走 open_tagged、不进全局 slot：实例册这里直接补登记，对齐生产 register_temp_table
        instance.register_temp("old_name", "process", "结果集 1 · 3 行");

        let new = instance.rename_temp("old_name", "new_name").expect("改名");
        assert_eq!(new, "new_name");

        // 旧名没了、新名可读，数据保留
        let seen = session
            .run_with_timeout("SELECT n FROM rds_tmp.new_name", Duration::from_secs(3))
            .expect("新名可读");
        assert_eq!(seen.to_rows()[0][0].to_string(), "3");
        let old_gone = session
            .run_with_timeout("SELECT 1 FROM rds_tmp.old_name", Duration::from_secs(3))
            .is_err();
        assert!(old_gone, "旧名应当已不存在");

        // 实例登记册换名、owner 保留
        let entry = instance
            .temps()
            .into_iter()
            .find(|entry| entry.name == "new_name")
            .expect("新名在册");
        assert_eq!(entry.created_by, "process");
        assert!(instance.temps().iter().all(|e| e.name != "old_name"));

        // 全局登记表 owner 跟着保留
        assert_eq!(
            DuckDBManager::temp_table_manager()
                .owner_of("new_name")
                .as_deref(),
            Some("process")
        );
        assert!(
            DuckDBManager::temp_table_manager()
                .owner_of("old_name")
                .is_none()
        );

        // 保留名拒绝
        let reserved = instance.rename_temp("new_name", "analytics");
        assert!(reserved.is_err(), "底座名不能用作临时表名");
        // 占用名拒绝：再建一张占住 second，改名指向 second 应失败
        session
            .run_with_timeout(
                "CREATE TABLE rds_tmp.second AS SELECT 1 AS n",
                Duration::from_secs(3),
            )
            .expect("占住 second");
        let conflict = instance.rename_temp("new_name", "second");
        assert!(conflict.is_err(), "已占用的名字不让位");
    }

    /// 切主源（本地加速 / 联邦都要 `USE <源>`）之后，共享临时表仍按裸名可见。
    ///
    /// 2.0.1 实测：`USE src` 会把 `search_path` 重置成 `src.main`，此时
    /// `SET search_path = 'main,rds_tmp'` 直接报 `No catalog + schema named "rds_tmp" found`。
    /// 所以 `use_catalog` 必须写全限定 `memory.rds_tmp`——这条用例就是那件事的回归。
    #[test]
    fn switching_catalog_keeps_shared_temps_visible() {
        let instance = instance("t_switch_path");
        let session = instance.open_session("doc-a", "编辑器").expect("开会话");
        session
            .run_with_timeout(
                "CREATE TABLE rds_tmp.tmp_q_keep AS SELECT 7 AS n",
                Duration::from_secs(3),
            )
            .expect("建共享临时");

        // 测试里用可写内存库代替只读源文件：要验的只是 catalog 切换与 search_path
        instance
            .run_control("ATTACH ':memory:' AS src_a")
            .expect("挂测试源");
        session.use_catalog("src_a").expect("切主源");

        let seen = session
            .run_with_timeout("SELECT n FROM tmp_q_keep", Duration::from_secs(3))
            .expect("切源后临时表应仍按裸名可见");
        assert_eq!(seen.to_rows()[0][0].to_string(), "7");

        let path = session
            .run_with_timeout(
                "SELECT value FROM duckdb_settings() WHERE name = 'search_path'",
                Duration::from_secs(3),
            )
            .expect("读 search_path");
        let path = path.to_rows()[0][0].to_string();
        assert_eq!(
            path,
            format!("src_a.main,{SHARED_TEMP_PATH}"),
            "默认路径只能有主源与共享临时区"
        );
        // 底座口径：默认路径里没有 `analytics`（`rds_global` 已退役，断言一并留着防回归）
        // —— 本地加速因此看不见底座，显式限定（`analytics.…`）仍可达。
        assert!(!path.contains("analytics") && !path.contains("rds_global"));
        instance.close_all_sessions();
    }

    /// 换通道只换**会话视图**：`retain_mounted` 清掉上一通道的源记录，实例上的挂载不动。
    #[test]
    fn retain_mounted_only_trims_the_session_view() {
        use super::super::federation::registry::FederatedSource;

        let dir = std::env::temp_dir().join(format!("rds_retain_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建目录");
        let path = dir.join("src.duckdb");
        Connection::open(&path)
            .expect("建源")
            .execute_batch("CREATE TABLE t AS SELECT 1 AS n")
            .expect("建表");

        let instance = instance("t_retain");
        let session = instance.open_session("doc-a", "编辑器").expect("开会话");
        let source =
            FederatedSource::new("conn-a", "fed_a", "duckdb", path.to_str().expect("路径"))
                .expect("造源");
        session.mount_sources(&[source]).expect("挂源");
        assert_eq!(session.mounted_sources().len(), 1);

        session.retain_mounted(&["rds_src".to_string()]);
        assert!(
            session.mounted_sources().is_empty(),
            "非本通道的源记录应退场，否则面板会把两套通道的源一起列出来"
        );
        assert!(
            instance.alias_owner("fed_a").is_some(),
            "实例上的别名归属不动：源段的卸载是另一颗两态按钮"
        );
        instance.close_all_sessions();
    }

    /// 源段卸载之后，用它当主源的会话不能悬空：默认路径退回 memory，挂载记录里少这一行。
    #[test]
    fn unmounting_a_primary_source_falls_back_to_memory() {
        use super::super::federation::registry::FederatedSource;

        let dir = std::env::temp_dir().join(format!("rds_unmount_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建目录");
        let path = dir.join("src.duckdb");
        Connection::open(&path)
            .expect("建源")
            .execute_batch("CREATE TABLE t AS SELECT 1 AS n")
            .expect("建表");

        let instance = instance("t_unmount");
        let session = instance.open_session("doc-a", "编辑器").expect("开会话");
        let source =
            FederatedSource::new("conn-a", "fed_a", "duckdb", path.to_str().expect("路径"))
                .expect("造源");
        session.mount_sources(&[source]).expect("挂源");
        session.use_catalog("fed_a").expect("设主源");
        assert_eq!(session.primary_alias().as_deref(), Some("fed_a"));

        // 面板（不代表任何文档会话）来卸：该会话正挂着它 → 必须拒绝并点名
        let refusal = instance
            .unmount_conn("conn-a", None)
            .expect_err("面板卸载要过引用计数闸");
        assert!(refusal.contains("1 个文档会话"), "{refusal}");
        assert!(refusal.contains("编辑器"), "要点名谁在用：{refusal}");
        assert_eq!(
            session.primary_alias().as_deref(),
            Some("fed_a"),
            "被拒之后状态不许变"
        );

        // 该文档会话自己来卸：它自己的会话不算持有者 → 放行
        assert!(
            instance
                .unmount_conn("conn-a", Some("doc-a"))
                .expect("自己的会话发起要放行")
        );
        assert_eq!(session.primary_alias(), None, "主源记录该清掉");
        assert!(
            session.mounted_sources().is_empty(),
            "挂载记录里不该再留着 fed_a"
        );
        session
            .run_with_timeout("SELECT 1 AS ok", Duration::from_secs(3))
            .expect("卸载后会话仍可用（退回 memory）");
        let path_after = session
            .run_with_timeout(
                "SELECT value FROM duckdb_settings() WHERE name = 'search_path'",
                Duration::from_secs(3),
            )
            .expect("读 search_path")
            .to_rows()[0][0]
            .to_string();
        assert_eq!(
            path_after,
            format!("{SHARED_MAIN_PATH},{SHARED_TEMP_PATH}"),
            "默认路径该退回 memory，且临时区仍在"
        );
        instance.close_all_sessions();
    }

    /// 换名重挂：catalog 当场从旧名换到新名，主源跟着走，旧名不可达、新名可查。
    ///
    /// DuckDB 没有 `RENAME CATALOG`，所以「重命名」只能是 `DETACH` + 以新名 `ATTACH`；
    /// 这条用例守的就是那一步别把会话状态落下（主源还指着旧名 = 裸表名全落到 memory）。
    #[test]
    fn renaming_a_mounted_source_swaps_the_catalog_in_place() {
        use super::super::federation::registry::FederatedSource;

        let dir = std::env::temp_dir().join(format!("rds_rename_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建目录");
        let path = dir.join("src.duckdb");
        Connection::open(&path)
            .expect("建源")
            .execute_batch("CREATE TABLE t AS SELECT i AS n FROM range(3) AS r(i)")
            .expect("建表");
        let path_text = path.to_str().expect("路径").to_string();

        let instance = instance("t_rename");
        // 加速档自己的会话（`accel:<conn_id>`）：它是这条源真正的持有者，不算"别的文档在用"
        let session = instance
            .open_session("accel:conn-a", "本地加速")
            .expect("开会话");
        let source = FederatedSource::new("conn-a", "old_src", "duckdb", &path_text).expect("造源");
        assert!(session.mount_sources(&[source]).expect("挂源")[0].is_ready());
        session.use_catalog("old_src").expect("设主源");

        let renamed =
            FederatedSource::new("conn-a", "new_src", "duckdb", &path_text).expect("造新源");
        assert_eq!(
            instance.rename_conn_alias(&renamed).expect("换名"),
            Some("new_src".to_string())
        );
        assert_eq!(
            instance.alias_for_conn("conn-a").as_deref(),
            Some("new_src"),
            "实例别名登记要跟着换"
        );
        assert_eq!(
            session.primary_alias().as_deref(),
            Some("new_src"),
            "主源还指着旧名的话，裸表名会静默落到 memory"
        );
        assert!(
            session
                .run_with_timeout("SELECT * FROM old_src.main.t", Duration::from_secs(3))
                .is_err(),
            "旧 catalog 该没了"
        );
        let rows = session
            .run_with_timeout("SELECT * FROM new_src.main.t", Duration::from_secs(3))
            .expect("新名可查");
        assert_eq!(rows.total_rows(), 3);

        // 保留名 / 被别的源占着的名字：都在动 SQL 之前拒，实例保持原样
        let reserved =
            FederatedSource::new("conn-a", "analytics", "duckdb", &path_text).expect("造源");
        let refusal = instance
            .rename_conn_alias(&reserved)
            .expect_err("底座名要拒");
        assert!(refusal.contains("底座"), "{refusal}");
        let other = FederatedSource::new("conn-b", "taken", "duckdb", &path_text).expect("造源");
        assert!(session.mount_sources(&[other]).expect("挂 conn-b")[0].is_ready());
        let conflict = FederatedSource::new("conn-a", "taken", "duckdb", &path_text).expect("造源");
        let refusal = instance
            .rename_conn_alias(&conflict)
            .expect_err("被占用的名字要拒");
        assert!(refusal.contains("conn-b"), "要点名占用者：{refusal}");
        assert_eq!(
            instance.alias_for_conn("conn-a").as_deref(),
            Some("new_src"),
            "被拒之后状态不许变"
        );
        instance.close_all_sessions();
    }

    ///
    /// 为什么容两处：结果集 / 洞察样本的名字（历史口径带 `tmp_q_` 前缀）已经被洞察的引用模板按
    /// 裸标识符吃进 SQL，整体搬 schema 会连带改一片模板；这一版先做到「登记 + 手工清得掉」。
    #[test]
    fn manual_cleanup_drops_either_schema_and_unregisters() {
        let instance = instance("t_drop_locations");
        let session = instance.open_session("doc-a", "编辑器 A").expect("开会话");

        // ① 历史口径：裸名建表（默认 catalog/schema = memory.main）
        session
            .run_with_timeout(
                "CREATE TABLE tmp_q_legacy (id INTEGER)",
                Duration::from_secs(3),
            )
            .expect("建历史口径表");
        instance.register_temp("tmp_q_legacy", "用例", "历史口径");
        assert!(
            session
                .run_with_timeout("SELECT count(*) FROM tmp_q_legacy", Duration::from_secs(3))
                .is_ok(),
            "建在前该读得到"
        );
        assert!(
            instance.drop_temp("tmp_q_legacy").expect("清理"),
            "登记该销掉"
        );
        assert!(
            session
                .run_with_timeout("SELECT count(*) FROM tmp_q_legacy", Duration::from_secs(3))
                .is_err(),
            "清理后表该没了"
        );

        // ② 新口径：`rds_tmp.<名>`；登记时带不带 schema 前缀都要能清
        session
            .run_with_timeout(
                "CREATE TABLE rds_tmp.tmp_i_sample_1 AS SELECT 1 AS a",
                Duration::from_secs(3),
            )
            .expect("建共享临时");
        instance.register_temp("tmp_i_sample_1", "用例", "新口径");
        assert!(
            instance
                .drop_temp("rds_tmp.tmp_i_sample_1")
                .expect("带前缀清理"),
            "该清掉"
        );
        assert!(
            session
                .run_with_timeout(
                    "SELECT count(*) FROM rds_tmp.tmp_i_sample_1",
                    Duration::from_secs(3)
                )
                .is_err(),
            "清理后 rds_tmp 里也不该有"
        );
        assert!(instance.temps().is_empty(), "两件都应销掉登记");
    }

    /// 按 owner 收批：只动这个 owner 的表，别人的表与登记都不碰。
    ///
    /// 这是「关文档收掉这份工作的结果集」的唯一凭据——A 建的表不能因为关 B 就没了，
    /// 也不能因为 A 关了就把 B 一起带走。
    #[test]
    fn dropping_temps_of_one_owner_spares_the_others() {
        let instance = instance("t_drop_owner");
        let session = instance.open_session("doc-a", "编辑器 A").expect("开会话");
        session
            .run_with_timeout(
                "CREATE TABLE rds_tmp.tmp_q_a AS SELECT 1 AS v; \
                 CREATE TABLE rds_tmp.tmp_q_b AS SELECT 2 AS v",
                Duration::from_secs(3),
            )
            .expect("建两张表");
        instance.register_temp("tmp_q_a", "doc-a", "A 的结果集");
        instance.register_temp("tmp_q_b", "doc-b", "B 的结果集");

        assert_eq!(instance.drop_temps_of("doc-a").expect("收 A 一批"), 1);
        assert!(
            session
                .run_with_timeout(
                    "SELECT count(*) FROM rds_tmp.tmp_q_a",
                    Duration::from_secs(3)
                )
                .is_err(),
            "A 的表该没了"
        );
        assert!(
            session
                .run_with_timeout(
                    "SELECT count(*) FROM rds_tmp.tmp_q_b",
                    Duration::from_secs(3)
                )
                .is_ok(),
            "B 的表不该被牵连"
        );
        assert_eq!(instance.temps().len(), 1, "只剩 B 的登记");
    }

    /// 关会话 = TEMP 跟着消失（再开新会话是新世界），别的会话不受影响。
    #[test]
    fn closing_a_session_drops_its_temp_tables_and_spares_others() {
        let instance = instance("t_close");
        let survivor = instance.open_session("doc-a", "编辑器 A").expect("开 A");
        let doomed = instance.open_session("doc-b", "编辑器 B").expect("开 B");

        survivor
            .run_with_timeout(
                "CREATE TEMP TABLE keep_me AS SELECT 1 AS v",
                Duration::from_secs(3),
            )
            .expect("建 TEMP");
        doomed
            .run_with_timeout(
                "CREATE TEMP TABLE gone_soon AS SELECT 1 AS v",
                Duration::from_secs(3),
            )
            .expect("建 TEMP");

        assert!(instance.close_session(doomed.id()), "关 B");
        assert_eq!(instance.sessions().len(), 1, "只剩 A");
        assert!(instance.session(doomed.id()).is_none(), "B 取不到");
        survivor
            .run_with_timeout("SELECT * FROM keep_me", Duration::from_secs(3))
            .expect("A 的 TEMP 不跟着消失");
    }

    /// 别名冲突**即失败**（与联邦路径同口径）；同一条源重复申请幂等；底座名不许占。
    #[test]
    fn alias_conflicts_are_refused_by_the_instance_single_point() {
        let instance = instance("t_alias");
        use crate::duckdb::accel::AccelKind;
        assert_eq!(
            instance
                .reserve_alias("mysql_src", "conn-1", AccelKind::MySql)
                .expect("首个"),
            "mysql_src"
        );
        let conflict = instance
            .reserve_alias("mysql_src", "conn-2", AccelKind::MySql)
            .expect_err("别名是用户 SQL 的契约，冲突只能失败");
        assert!(
            conflict.contains("conn-1") && conflict.contains("mysql_src"),
            "要点名占用者与别名：{conflict}"
        );
        assert_eq!(
            instance
                .reserve_alias("mysql_src", "conn-1", AccelKind::MySql)
                .expect("同一源重挂是幂等"),
            "mysql_src"
        );
        assert!(
            instance
                .reserve_alias("analytics", "conn-3", AccelKind::DuckDb)
                .is_err(),
            "底座名要拒"
        );

        // 面板按连接 id 查挂载事实：冲突失败的那个不该有映射
        assert_eq!(
            instance.alias_for_conn("conn-1").as_deref(),
            Some("mysql_src")
        );
        assert_eq!(instance.alias_for_conn("conn-2"), None, "拒绝后不得留映射");
        assert_eq!(instance.alias_for_conn("conn-9"), None);

        instance.release_alias("mysql_src");
        assert_eq!(
            instance.alias_for_conn("conn-1"),
            None,
            "放掉别名要同时清映射"
        );
        assert_eq!(
            instance
                .reserve_alias("mysql_src", "conn-2", AccelKind::MySql)
                .expect("放掉后可用"),
            "mysql_src"
        );
    }

    /// 超时会中断本会话的语句并给出可读错误，之后这条会话还能继续用。
    #[test]
    fn timeout_interrupts_the_statement_then_session_stays_usable() {
        let instance = instance("t_timeout");
        let session = instance.open_session("doc-a", "编辑器 A").expect("开 A");

        // 用一句**真的跑不完**的连表聚合（`range(1e5) × range(1e5)` = 10^10 行）
        let outcome = session.run_with_timeout(
            "SELECT count(*) FROM range(0, 100000) a(x), range(0, 100000) b(y)",
            Duration::from_millis(30),
        );
        let error = outcome.expect_err("应超时中断").to_string();
        assert!(error.contains("被中断"), "错误应说明中断，实际：{error}");

        let after = session
            .run_with_timeout("SELECT 1 AS ok", Duration::from_secs(3))
            .expect("中断后仍可用");
        assert_eq!(after.total_rows(), 1);
    }

    /// 超时值可运行时改（设置页「语句超时」走这条），并且**会话 `run` 每次都现读**。
    #[test]
    fn the_default_timeout_is_read_at_runtime() {
        let instance = instance("t_timeout_runtime");
        let session = instance.open_session("doc-a", "编辑器 A").expect("开 A");
        assert_eq!(
            instance.timeout(),
            Duration::from_millis(3000),
            "用例实例的初始值"
        );

        // 改到 30ms：无超时的 `run` 也该被掐掉（说明 run 没有缓存旧值）
        instance.set_timeout_ms(30);
        let error = session
            .run("SELECT count(*) FROM range(0, 100000) a(x), range(0, 100000) b(y)")
            .expect_err("该被 30ms 掐掉")
            .to_string();
        assert!(error.contains("被中断"), "{error}");

        // 关掉超时（0 = 不限时）：同一句前缀的规模缩小后能正常跑完
        instance.set_timeout_ms(0);
        assert_eq!(instance.timeout(), Duration::ZERO);
        let ok = session
            .run("SELECT count(*) AS n FROM range(0, 1000)")
            .expect("不限时该跑完");
        assert_eq!(ok.total_rows(), 1);
    }

    /// 挂源入口：整批失败（别名重复）不留半挂状态，会话照常可用。
    #[test]
    fn mounting_rejects_duplicate_aliases_and_leaves_the_session_usable() {
        use super::super::federation::registry::FederatedSource;
        let instance = instance("t_mount");
        let session = instance.open_session("doc-a", "编辑器 A").expect("开 A");

        let make = |alias: &str| {
            FederatedSource::new("conn-1", alias, "sqlite", "C:/data/probe.db")
                .expect("造源（不连库，只验别名判定）")
        };
        let outcome = session.mount_sources(&[make("dup"), make("dup")]);
        let error = outcome.expect_err("别名重复应整批拒").to_string();
        assert!(
            error.contains("出现了两次"),
            "错误要说清重复，实际：{error}"
        );

        session
            .run_with_timeout("SELECT 1 AS ok", Duration::from_secs(3))
            .expect("拒绝后会话仍可用");
    }

    /// 第 2g 项：同一个别名被两个源看中时，**后到的判失败**，不静默指到先挂的库。
    #[test]
    fn an_alias_held_by_another_source_is_refused_not_hijacked() {
        use super::super::federation::registry::{FederatedSource, MountState};

        let dir = std::env::temp_dir().join(format!("rds_alias_owner_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建目录");
        let first_path = dir.join("first.duckdb");
        let second_path = dir.join("second.duckdb");
        for (path, rows) in [(&first_path, 3), (&second_path, 5)] {
            let conn = Connection::open(path).expect("建源文件");
            conn.execute_batch(&format!(
                "CREATE TABLE items AS SELECT i AS id FROM range({rows}) AS r(i)"
            ))
            .expect("建表");
        }

        let instance = instance("t_alias_owner");
        let session_a = instance.open_session("doc-a", "编辑器 A").expect("开 A");
        let session_b = instance.open_session("doc-b", "编辑器 B").expect("开 B");

        let source_a = FederatedSource::new(
            "conn-a",
            "shared",
            "duckdb",
            first_path.to_str().expect("路径"),
        )
        .expect("造源 A");
        let mounted_a = session_a.mount_sources(&[source_a]).expect("挂 A");
        assert!(
            mounted_a[0].is_ready(),
            "第一个源该挂上：{:?}",
            mounted_a[0].state
        );

        let source_b = FederatedSource::new(
            "conn-b",
            "shared",
            "duckdb",
            second_path.to_str().expect("路径"),
        )
        .expect("造源 B");
        let mounted_b = session_b
            .mount_sources(&[source_b])
            .expect("挂 B（不该整批报错）");
        match &mounted_b[0].state {
            MountState::Failed(reason) => {
                assert!(reason.contains("已被另一个源"), "要说清被谁占了：{reason}");
                assert!(reason.contains("conn-a"), "要点名占位的源：{reason}");
            }
            other => panic!("后到的源应判失败，实际：{other:?}"),
        }

        // 别名仍指向 A 的库（3 行），而不是 B 的 5 行——没有被静默劫持
        let count = session_b
            .run_with_timeout(
                "SELECT count(*) AS n FROM shared.items",
                Duration::from_secs(3),
            )
            .expect("查别名");
        assert_eq!(count.to_rows()[0][0].to_string(), "3");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 写语句走车道、读语句不排队：两句写串行执行（不会互相踩连接）。
    #[test]
    fn writes_are_serialized_on_the_lane_while_reads_run_on_the_session() {
        let instance = instance("t_lane");
        let session = instance.open_session("doc-a", "编辑器 A").expect("开 A");
        session
            .run_with_timeout(
                "CREATE TABLE lane_orders(id INTEGER)",
                Duration::from_secs(3),
            )
            .expect("建表");

        let left = Arc::clone(&session);
        let right = Arc::clone(&session);
        let first = thread::spawn(move || {
            left.run_with_timeout("INSERT INTO lane_orders VALUES (1)", Duration::from_secs(3))
        });
        let second = thread::spawn(move || {
            right.run_with_timeout("INSERT INTO lane_orders VALUES (2)", Duration::from_secs(3))
        });
        first.join().expect("线程").expect("第一句写");
        second.join().expect("线程").expect("第二句写");

        let count = session
            .run_with_timeout("SELECT * FROM lane_orders", Duration::from_secs(3))
            .expect("读");
        assert_eq!(count.total_rows(), 2);
    }

    /// 记录用的语句头：按**字符**裁，不按字节；超长补省略号。
    #[test]
    fn running_sql_head_counts_characters_not_bytes() {
        let short = "  SELECT 1  ";
        assert_eq!(running_sql_head(short), "SELECT 1", "前后空白要去掉");

        let cjk: String = "查".repeat(RUNNING_SQL_HEAD_CHARS + 5);
        let head = running_sql_head(&cjk);
        assert_eq!(
            head.chars().count(),
            RUNNING_SQL_HEAD_CHARS + 1,
            "正好留 N 个字 + 一个省略号；按字节裁会把中文切坏"
        );
        assert!(head.ends_with('…'));
        assert_eq!(
            running_sql_head(&"查".repeat(RUNNING_SQL_HEAD_CHARS)),
            "查".repeat(RUNNING_SQL_HEAD_CHARS),
            "刚好 N 字不补省略号"
        );
    }

    /// 置位/清位走同一把守卫：离开作用域（含提前返回）必须把槽位清回去。
    #[test]
    fn running_sql_guard_sets_and_clears_the_slot() {
        let slot: Mutex<Option<RunningQuery>> = Mutex::new(None);
        {
            let _guard = RunningSqlGuard::enter(&slot, "SELECT 1");
            let held = slot.lock().expect("锁").clone().expect("置位");
            assert_eq!(held.sql, "SELECT 1");
            assert!(
                held.started_at_ms > 0,
                "要记开始时刻，面板才算得出现在跑了多久"
            );
        }
        assert!(
            slot.lock().expect("锁").is_none(),
            "守卫落了必须清位，否则面板会看到一条永远在跑的幽灵语句"
        );
    }

    /// 会话摘要要自带角色与运行态；跑完一句之后必须回到「空闲」。
    #[test]
    fn session_info_carries_role_and_run_state() {
        let instance = instance("t_info");
        let session = instance.open_session("doc-a", "编辑器 A").expect("开 A");
        let info = session.info();
        assert_eq!(info.role, SessionRole::User);
        assert!(!info.running, "还没跑就是空闲");
        assert!(info.current_sql.is_none());
        assert!(info.running_since_ms.is_none());

        session
            .run_with_timeout("SELECT 1", Duration::from_secs(3))
            .expect("跑一句");

        let info = session.info();
        assert!(!info.running, "跑完必须清位");
        assert!(
            info.current_sql.is_none(),
            "空闲时不该还挂着上一句 SQL：{info:?}"
        );
        assert_eq!(info.queries, 1, "查询计数照旧");
    }

    /// 表层口径：表名由用户给，重载 = 同名覆盖，名字不许带时间戳尾。
    #[test]
    fn run_into_temp_table_named_keeps_the_user_name_and_overwrites() {
        let instance = instance("t_named");
        let session = instance
            .open_session("doc-named", "表层重载")
            .expect("开会话");

        let first = session
            .run_into_temp_table_named("SELECT 1 AS n", "orders_副本")
            .expect("建表");
        assert_eq!(first.table, "orders_副本", "裸名就是用户确认的那个");
        assert_eq!(first.rows, 1);
        assert_eq!(first.columns, vec!["n".to_string()]);

        // 同名再落一次：覆盖（不撞名、不留两张），行数是新配方的
        let second = session
            .run_into_temp_table_named("SELECT i AS n FROM range(1, 4) t(i)", "orders_副本")
            .expect("覆盖建表");
        assert_eq!(second.table, "orders_副本");
        assert_eq!(second.rows, 3, "覆盖后是新配方的行数");

        let count = session
            .run(&format!(
                "SELECT count(*) FROM {}",
                crate::duckdb::temp_table::qualified(&second.table)
            ))
            .expect("回查");
        let (_, _, rows) = count.into_parts();
        assert_eq!(rows[0][0], shared::models::Value::Int(3));
    }

    /// K10c：一条 SQL 直接落成 Query 档临时表 ── 行留在库里，回执只带表名 / 列 / 行数。
    #[test]
    fn run_into_temp_table_keeps_the_rows_in_the_engine() {
        let instance = instance("t_k10c");
        let session = instance
            .open_session("doc-k10c", "编辑器 K10C")
            .expect("开会话");

        let created = session
            .run_into_temp_table(
                "SELECT i AS n, 'v' || CAST(i AS VARCHAR) AS label FROM range(1, 6) t(i)",
                "analysis",
            )
            .expect("建表");
        assert_eq!(created.rows, 5, "行数要照报，不能因为没回传行就当 0");
        assert_eq!(created.columns, vec!["n".to_string(), "label".to_string()]);
        assert!(
            !created.column_types.is_empty(),
            "列类型由 DuckDB 定，必须带回来（面板要按它显示）"
        );

        // 表真在库里、行也是真的：回查拿得到 sum
        let probe = session
            .run(&format!(
                "SELECT sum(n) FROM {}",
                crate::duckdb::temp_table::qualified(&created.table)
            ))
            .expect("回查建好的表");
        let (_, _, rows) = probe.into_parts();
        assert_eq!(
            rows[0][0],
            shared::models::Value::Int(15),
            "落表不能丢行：1..=5 的和是 15"
        );
        assert!(
            created.table.starts_with("analysis_"),
            "Query 档去前缀，名字应直接用描述名：{}",
            created.table
        );

        // 登记表看得见它（清理口径靠登记识别），且能被 Query 档的删除原语收掉
        let handle = session.connection_handle();
        let listed = {
            let guard = handle.lock().expect("锁");
            crate::duckdb::temp_table::TempTableManager::list_by_source(
                &guard,
                crate::duckdb::TempTableSource::Query,
            )
            .expect("列 Query 档")
        };
        assert!(
            listed.contains(&created.table),
            "建表后必须登记：{listed:?}"
        );

        // 失败的一刀不留半成品：库里不该多出第二张 analysis_ 表
        let failed = session.run_into_temp_table("SELECT * FROM no_such_table", "analysis");
        assert!(failed.is_err(), "坏 SQL 必须失败");
        let count = session
            .run(
                "SELECT count(*) FROM information_schema.tables WHERE table_name LIKE 'analysis_%'",
            )
            .expect("数表");
        let (_, _, rows) = count.into_parts();
        assert_eq!(
            rows[0][0],
            shared::models::Value::Int(1),
            "失败路径要把半成品收掉，只留成功那张"
        );
    }
}
