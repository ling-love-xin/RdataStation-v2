//! 进程级 DuckDB 根连接。
//!
//! **硬约束**：同一个 DuckDB 文件在一个进程里只能有一条根连接；第二条连接即使是
//! `READ_ONLY` 也会失败（`File is already open ... same PID`，2026-11-26 真机探针）。
//! 所以项目分析库 / 分析实例不能再各开各的，必须共用这一条根连接。
//!
//! 2026-12-10（刀 4）：根连接**直接就是项目分析库文件**，不再是"内存根 + ATTACH 项目库"：
//!
//! ```text
//! <项目>/.RSmeta/analytics.duckdb   ← 根（main，catalog 名 = 文件名主干 analytics）
//! └── memory                        ← ATTACH ':memory:' AS memory（临时结果，不落盘）
//! ```
//!
//! 为什么必须再挂一个 `memory`：文件根**不自带**内存库（`duckdb_databases()` 只有
//! `analytics` / `system` / `temp`，见 `crates/engine/tests/engine_project_root_probe.rs`
//! 的实测），而全仓临时结果都写 `memory.rds_tmp`。
//!
//! 2026-12-10：全局分析库（`rds_global` ← `data/system/analytics.duckdb`）退役。
//! 全局表资产改由 CAS 里的 parquet 承载，根连接上不再挂第二个文件底座；跨项目共享
//! 走资源层的读路径，不再走同实例跨 catalog。
//!
//! **切项目 = 换根**：文件根不能就地 `DETACH`，换项目只能丢旧根、开新根。丢根不会
//! 强行关掉别人手里的连接克隆（`control()` / `handle()` 的返回值），所以切项目前必须
//! 先拆掉持有者（分析实例、项目库会话），否则旧项目文件会一直被本进程占着——再切
//! 回去时 `Connection::open` 会撞 `File is already open ... same PID`。
//! 宿主侧的配套动作：关项目时 `engine::duckdb::instance::drop_instance()` + [`reset`]。
//!
//! 需要「默认 catalog 是项目库」的调用方（`ProjectDatabaseManager`）拿
//! [`DuckDbRoot::handle`] 的克隆并 `USE analytics`；`USE` 是会话级设置，不会改根
//! 连接或其他句柄的默认 catalog。
//!
//! 这里是**纯连接层**：不跑迁移、不配置内存上限、不认业务语义。迁移仍由
//! `store::persistence::project_db` 在拿到的句柄上执行。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use duckdb::Connection;

/// 项目分析库的固定 catalog 别名（= 文件名主干；文件根下它就是 `main` 的库名）。
pub const PROJECT_ALIAS: &str = "analytics";

/// 临时结果专用内存库的别名（文件根不自带内存库，必须显式挂）。
pub const MEMORY_ALIAS: &str = "memory";

struct RootState {
    conn: Connection,
    /// 文件根的库文件路径；`None` = 无项目的内存根（测试与"无项目"路径）。
    project: Option<PathBuf>,
}

/// 进程内唯一的 DuckDB 根连接。
pub struct DuckDbRoot {
    state: Mutex<RootState>,
}

static ROOT: OnceLock<Mutex<Option<Arc<DuckDbRoot>>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<Arc<DuckDbRoot>>> {
    ROOT.get_or_init(|| Mutex::new(None))
}

/// 取（必要时建立）进程根连接。
///
/// 有项目 → 根就是该项目的分析库文件（缺文件时**建**：第一次要用分析引擎才建，
/// 不是打开项目的副作用）；无项目 → 内存根（"无项目状态"尚未取消，见文档 §11）。
/// 同项目是幂等；换项目丢旧根、开新根（调用方必须先拆掉旧根的持有者）。
pub fn ensure(project: Option<&Path>) -> Result<Arc<DuckDbRoot>, String> {
    let mut guard = slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(root) = guard.as_ref() {
        if same_project(root.project_path().as_deref(), project) {
            return Ok(root.clone());
        }
        // 换项目：文件根不能就地换底座，只能丢旧根。**不 DETACH**——文件根的 main 不是挂上来的。
        // 旧根真正的关闭取决于持有者的克隆是否已 drop（宿主必须先拆实例，见模块头）。
        *guard = None;
    }
    let root = Arc::new(DuckDbRoot::open(project)?);
    *guard = Some(root.clone());
    Ok(root)
}

/// 写路径专用：语义已与 [`ensure`] 合并（文件根总是在需要时建库）。
///
/// 保留这个入口是因为 `ProjectDatabaseManager` 的写路径在语义上要说"我要写"。
pub fn ensure_write(project: Option<&Path>) -> Result<Arc<DuckDbRoot>, String> {
    ensure(project)
}

/// 当前根连接（没有就是 `None`；**不做 I/O**）。
pub fn current() -> Option<Arc<DuckDbRoot>> {
    slot()
        .lock()
        .ok()?
        .as_ref()
        .map(|root| root.clone())
}

/// 当前根挂在哪个项目库文件上（没有根 / 无项目内存根都是 `None`；不做 I/O）。
///
/// 给"要不要拆实例"这类判断用：调用方拿目标项目路径跟它比，不一致就走拆重建，
/// 而不是指望 [`ensure`] 就地换根（换了之后旧实例上的克隆会悬空）。
pub fn current_project() -> Option<PathBuf> {
    current().and_then(|root| root.project_path())
}

/// 两个项目库路径指的是不是同一份（规范化比较；任一侧不存在时退回字面比较）。
pub fn same_project_path(left: &Path, right: &Path) -> bool {
    same_path(left, right)
}

/// 从项目分析库路径反推项目根：`<root>/.RSmeta/analytics.duckdb` → `<root>`。
///
/// 布局不在本模块定义（权威在 `paths::ProjectPaths::analytics_db`），这里只做**形状校验**：
/// 文件名必须是 `analytics.duckdb`、父目录必须是 `.RSmeta`，否则返回 `None`——
/// 宁可让调用方走"没有项目"的退路，也不要按猜出来的目录去建凭据。
pub fn project_root_of(db_path: &Path) -> Option<PathBuf> {
    let rsmeta = db_path.parent()?;
    if rsmeta.file_name()? != ".RSmeta" {
        return None;
    }
    if db_path.file_name()? != paths::project::ANALYTICS_DB_FILE {
        return None;
    }
    Some(rsmeta.parent()?.to_path_buf())
}

/// 建一条**不登记**的根连接（测试 / 独立实例用）。
///
/// 生产只应有 [`ensure`] 那一条进程根连接；测试里多个 `AnalysisInstance::open_tagged`
/// 若都共用进程根，`main` 里的持久表会跨用例泄漏（2026-11-26 engine 库 4 个失败的真因）。
/// 这里给测试一条独立的 **`memory` 根**，底座照常挂——测试刻意不占文件根：
/// 一条用例一个临时文件会让 439 个 engine 用例的耗时与句柄都翻倍，而「文件根的形态」
/// 已由 `engine_project_root_probe` 单独钉住。
pub fn isolated(project: Option<&Path>) -> Result<Arc<DuckDbRoot>, String> {
    let root = Arc::new(DuckDbRoot::open_memory()?);
    root.ensure_bases(project)?;
    Ok(root)
}

/// 放掉进程根连接（测试 / 切项目 / 退出用；还有句柄存活时文件句柄要等句柄先 drop）。
pub fn reset() {
    let mut guard = slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = guard.take();
}

impl DuckDbRoot {
    /// 建根连接：有项目就是文件根（再挂一个 `memory`），无项目就是内存根（它自己就叫 `memory`）。
    fn open(project: Option<&Path>) -> Result<Self, String> {
        match project {
            Some(path) => {
                if let Some(parent) = path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent).map_err(|error| {
                        format!("建项目分析库目录 {} 失败：{error}", parent.display())
                    })?;
                }
                let conn = Connection::open(path).map_err(|error| {
                    format!("开项目分析库 {} 失败：{error}", path.display())
                })?;
                attach_memory(&conn)?;
                Ok(Self {
                    state: Mutex::new(RootState {
                        conn,
                        project: Some(path.to_path_buf()),
                    }),
                })
            }
            None => Self::open_memory(),
        }
    }

    /// 无项目的内存根（测试与"无项目"路径）。
    ///
    /// 内存根**不需要** `ATTACH ':memory:'`：它自己的 catalog 就叫 `memory`
    /// （`open_in_memory()` 的库名 = 文件名主干 `memory`），再挂一个同名别名会撞
    /// `database with name "memory" already exists`（2026-12-10 单测实测）。
    fn open_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory()
            .map_err(|error| format!("开 DuckDB 内存根连接失败：{error}"))?;
        Ok(Self {
            state: Mutex::new(RootState {
                conn,
                project: None,
            }),
        })
    }

    /// 内存根专用：把项目库挂上来（`isolated` 走这条；生产文件根不用）。
    fn ensure_bases(&self, project: Option<&Path>) -> Result<(), String> {
        let Some(path) = project else {
            return Ok(());
        };
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.project.is_some() {
            return Ok(());
        }
        if !path.is_file() {
            // 空底座：先让 DuckDB 自己建出库文件，再挂（ATTACH 不建文件）。
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent).map_err(|error| {
                    format!("建项目分析库目录 {} 失败：{error}", parent.display())
                })?;
            }
            Connection::open(path)
                .map_err(|error| format!("预建底座 {} 失败：{error}", path.display()))?;
        }
        attach(&state.conn, PROJECT_ALIAS, path)?;
        state.project = Some(path.to_path_buf());
        Ok(())
    }

    /// 复制一条**控制连接**（默认 catalog 仍是 `main`，不跑用户查询）。
    pub fn control(&self) -> Result<Connection, String> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state
            .conn
            .try_clone()
            .map_err(|error| format!("复制 DuckDB 控制连接失败：{error}"))
    }

    /// 复制一条会话连接，并把默认 catalog 指到 `alias`。
    ///
    /// 用途：旧 Manager 的写入句柄（`ProjectDatabaseManager`）仍然按未限定表名写，
    /// 必须让它落到项目库，而不是根连接自己的默认 catalog。
    pub fn handle(&self, alias: &str) -> Result<Connection, String> {
        if alias != PROJECT_ALIAS {
            return Err(format!("不认识的底座别名：{alias}"));
        }
        let conn = self.control()?;
        conn.execute_batch(&format!("USE {alias}"))
            .map_err(|error| format!("把会话默认 catalog 切到 {alias} 失败：{error}"))?;
        Ok(conn)
    }

    /// 已挂的项目库路径（只读快照；没挂就是 `None`）。
    pub fn project_path(&self) -> Option<PathBuf> {
        self.state.lock().ok()?.project.clone()
    }

    /// 这条根是不是文件根（`false` = 无项目的内存根 / 测试用 `isolated`）。
    pub fn is_file_backed(&self) -> bool {
        self.state
            .lock()
            .map(|state| state.project.is_some())
            .unwrap_or(false)
    }
}

/// 给**文件根**挂一个独立内存库给临时结果用（文件根不自带 `memory`）。
///
/// 无项目的内存根不要调这个：它自己的 catalog 就叫 `memory`，再挂同名别名必撞
/// `database with name "memory" already exists`。
fn attach_memory(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(&format!("ATTACH ':memory:' AS {MEMORY_ALIAS}"))
        .map_err(|error| format!("挂载临时结果内存库 {MEMORY_ALIAS} 失败：{error}"))
}

fn same_project(left: Option<&Path>, right: Option<&Path>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => same_path(left, right),
        _ => false,
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn attach(conn: &Connection, alias: &str, path: &Path) -> Result<(), String> {
    let literal = path.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!("ATTACH '{literal}' AS {alias} (READ_WRITE)"))
        .map_err(|error| format!("挂载底座 {alias}（{}）失败：{error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "rds_duckdb_root_{tag}_{}_{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("临时目录");
        root
    }

    /// 根连接上挂了哪些 catalog（`duckdb_databases()` 的库名，按名字排序）。
    fn database_names(conn: &Connection) -> Vec<String> {
        let mut statement = conn
            .prepare("SELECT database_name FROM duckdb_databases() ORDER BY 1")
            .expect("准备查库清单");
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("查库清单")
            .collect::<Result<Vec<String>, _>>()
            .expect("收集库清单")
    }

    #[test]
    fn root_is_the_project_file_and_memory_is_attached() {
        let root = temp_root("share");
        let project = root.join("project/.RSmeta/analytics.duckdb");

        let host = ensure(Some(&project)).expect("建根连接");
        assert!(host.is_file_backed(), "有项目时根必须是文件根");
        assert_eq!(
            host.project_path().as_deref(),
            Some(project.as_path()),
            "根记住的是项目分析库路径"
        );
        // 文件根直接就是项目库：catalog 名 = 文件名主干，`analytics.xxx` 全仓限定名照旧可用。
        let control = host.control().expect("控制连接");
        let current: String = control
            .query_row("SELECT current_database()", [], |row| row.get(0))
            .expect("读默认库");
        assert_eq!(current, PROJECT_ALIAS);
        // 文件根不自带内存库：`memory` 必须由根连接显式挂上（`memory.rds_tmp` 全靠它）。
        let names = database_names(&control);
        assert!(names.contains(&MEMORY_ALIAS.to_string()), "库清单里要有 memory：{names:?}");
        assert!(names.contains(&PROJECT_ALIAS.to_string()), "库清单里要有 analytics：{names:?}");

        let project_handle = host.handle(PROJECT_ALIAS).expect("项目句柄");
        project_handle
            .execute_batch("CREATE TABLE project_probe AS SELECT 1 AS a")
            .expect("项目句柄写项目库");
        assert!(project.is_file(), "根就是文件根，库文件必须落盘");

        let count: i64 = control
            .query_row(
                "SELECT count(*) FROM analytics.project_probe",
                [],
                |row| row.get(0),
            )
            .expect("从根连接读项目表");
        assert_eq!(count, 1);

        // 根连接上不再有第二个文件底座：`rds_global` 已随全局库退役。
        assert!(host.handle("rds_global").is_err());

        drop(project_handle);
        drop(control);
        drop(host);
        reset();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn switching_project_replaces_the_root_and_drops_the_old_file() {
        let root = temp_root("switch");
        let first = root.join("a/.RSmeta/analytics.duckdb");
        let second = root.join("b/.RSmeta/analytics.duckdb");

        let host = ensure(Some(&first)).expect("建第一个项目的根");
        host.handle(PROJECT_ALIAS)
            .expect("项目句柄")
            .execute_batch("CREATE TABLE only_in_first AS SELECT 1 AS a")
            .expect("写第一个项目");
        drop(host);

        let host = ensure(Some(&second)).expect("换项目：丢旧根开新根");
        assert_eq!(host.project_path().as_deref(), Some(second.as_path()));
        let control = host.control().expect("控制连接");
        let visible: i64 = control
            .query_row(
                "SELECT count(*) FROM duckdb_tables() WHERE table_name = 'only_in_first'",
                [],
                |row| row.get(0),
            )
            .expect("查表清单");
        assert_eq!(visible, 0, "切到第二个项目后不该再看见第一个项目的表");
        drop(control);
        drop(host);

        // 切回第一个项目：旧根已丢，文件必须能重新打开（旧句柄不残留）。
        let host = ensure(Some(&first)).expect("切回第一个项目");
        let count: i64 = host
            .control()
            .expect("控制连接")
            .query_row(
                "SELECT count(*) FROM analytics.only_in_first",
                [],
                |row| row.get(0),
            )
            .expect("读回第一个项目的表");
        assert_eq!(count, 1);
        drop(host);
        reset();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_project_is_an_in_memory_root_with_the_memory_alias() {
        let host = ensure(None).expect("无项目的内存根");
        assert!(!host.is_file_backed());
        let control = host.control().expect("控制连接");
        let names = database_names(&control);
        assert!(names.contains(&MEMORY_ALIAS.to_string()), "库清单里要有 memory：{names:?}");
        drop(control);
        drop(host);
        reset();
    }
}