/**
 * 项目级数据库管理模块
 *
 * 管理项目的事务性数据（SQLite）和分析性数据（DuckDB）
 *
 * 架构设计：
 * - SQLite: 使用连接池 + WAL 模式，支持并发访问
 * - DuckDB: 使用单例长连接，支持分析查询
 */
use std::path::{Path, PathBuf};
use std::sync::Arc;

use duckdb::Connection as DuckConnection;
use rusqlite::Connection as SqliteConnection;
use tokio::sync::Mutex;

use crate::migration::{MigrationManager, MigrationType};
use crate::persistence::{env_store, network_store};
use shared::error::{CommonError, CoreError, DatabaseError, StorageError};

/// 等池归还连接的预算：超过就自愈补一条（见 `ProjectSqlitePool::acquire`）。
const POOL_WAIT_BUDGET: tokio::time::Duration = tokio::time::Duration::from_millis(300);

/// 项目 SQLite 连接池
///
/// 使用 WAL 模式和共享缓存，支持并发读写
pub struct ProjectSqlitePool {
    /// 连接池（使用 Mutex 保护）
    pool: Arc<Mutex<Vec<SqliteConnection>>>,
    /// 数据库路径
    db_path: PathBuf,
    /// 连接池大小
    pool_size: usize,
}

/// SQLite 连接池连接包装器（RAII 模式）
///
/// 在 drop 时自动归还连接到连接池
pub struct SqlitePoolConnection {
    /// 内部连接
    conn: Option<SqliteConnection>,
    /// 连接池引用
    pool: Arc<Mutex<Vec<SqliteConnection>>>,
    /// 池容量上限：归还时超过它就不再入池（自愈时可能短暂多开一条）
    cap: usize,
}

impl SqlitePoolConnection {
    pub fn inner(&self) -> Result<&SqliteConnection, CoreError> {
        self.conn.as_ref().ok_or_else(|| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "pool_acquire".to_string(),
                source: "Connection already taken".to_string(),
            })
        })
    }

    pub fn inner_mut(&mut self) -> Result<&mut SqliteConnection, CoreError> {
        self.conn.as_mut().ok_or_else(|| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "pool_acquire".to_string(),
                source: "Connection already taken".to_string(),
            })
        })
    }
}

impl Drop for SqlitePoolConnection {
    fn drop(&mut self) {
        let Some(conn) = self.conn.take() else {
            return;
        };
        let cap = self.cap;
        let pool = Arc::clone(&self.pool);
        // 另留一份句柄给 `spawn`：`match pool.try_lock()` 的临时借用要活到 match 结束，
        // 不能在分支里把 `pool` move 进协程。
        let pool_for_return = Arc::clone(&pool);
        match pool.try_lock() {
            Ok(mut pool_guard) => {
                if pool_guard.len() < cap {
                    pool_guard.push(conn);
                }
                // 池已满（自愈时多开的那条）：直接关闭，不入池。
            }
            Err(_) => {
                // 旧实现走到这里就把连接扔了：丢一条连接等于让池永久少一格，
                // 反复几次后 `acquire` 就打空池、无限自旋。Drop 不能阻塞等待锁，
                // 所以交给运行时稍后归还；完全没有运行时（进程收尾）才放弃。
                match tokio::runtime::Handle::try_current() {
                    Ok(handle) => {
                        handle.spawn(async move {
                            let mut guard = pool_for_return.lock().await;
                            if guard.len() < cap {
                                guard.push(conn);
                            }
                        });
                    }
                    Err(_) => {
                        tracing::warn!(
                            "Failed to return connection to pool (no runtime, lock unavailable)"
                        );
                    }
                }
            }
        };
    }
}

impl ProjectSqlitePool {
    /// 创建新的 SQLite 连接池
    ///
    /// # 参数
    /// * `db_path` - 数据库文件路径
    /// * `pool_size` - 连接池大小
    pub async fn new(db_path: PathBuf, pool_size: usize) -> Result<Self, CoreError> {
        // 确保父目录存在
        if let Some(parent) = db_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| io_error("create_dir", &parent.to_string_lossy(), &e.to_string()))?;
        }

        let mut pool = Vec::with_capacity(pool_size);
        for _ in 0..pool_size {
            let conn = Self::open_connection(&db_path)?;
            pool.push(conn);
        }

        Ok(Self {
            pool: Arc::new(Mutex::new(pool)),
            db_path,
            pool_size,
        })
    }

    /// 打开单个 SQLite 连接（配置 WAL 模式和共享缓存）
    fn open_connection(path: &PathBuf) -> Result<SqliteConnection, CoreError> {
        let conn = SqliteConnection::open(path).map_err(|e| {
            CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: "open".to_string(),
                reason: e.to_string(),
            })
        })?;

        // 启用 WAL 模式（Write-Ahead Logging），支持并发读写
        conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "sqlite".to_string(),
                    operation: "set_wal_mode".to_string(),
                    reason: e.to_string(),
                })
            })?;

        // 设置 WAL 自动 checkpoint 阈值（1000 页）
        conn.query_row("PRAGMA wal_autocheckpoint=1000", [], |_| Ok(()))
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "sqlite".to_string(),
                    operation: "set_wal_autocheckpoint".to_string(),
                    reason: e.to_string(),
                })
            })?;

        // 并发兜底：同一个 project.db 会被「池里的连接 + 其他进程（另一个实例 / 只读
        // 工具）」同时写，WAL 下写锁竞争仍会拿 SQLITE_BUSY。busy_timeout 让竞争方等
        // 5s 而不是立刻失败——与 `metadata_cache.rs` 同一口径（那里有单测锁定）。
        conn.query_row("PRAGMA busy_timeout=5000", [], |_| Ok(()))
            .map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "sqlite".to_string(),
                    operation: "set_busy_timeout".to_string(),
                    reason: e.to_string(),
                })
            })?;

        // 设置缓存大小（-2000 表示 2000 页，约 8MB）
        conn.execute("PRAGMA cache_size=-2000", []).map_err(|e| {
            CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: "set_cache_size".to_string(),
                reason: e.to_string(),
            })
        })?;

        // 启用外键约束
        conn.execute("PRAGMA foreign_keys=ON", []).map_err(|e| {
            CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: "enable_foreign_keys".to_string(),
                reason: e.to_string(),
            })
        })?;

        // 设置同步模式为 NORMAL（平衡性能和安全性）
        conn.execute("PRAGMA synchronous=NORMAL", []).map_err(|e| {
            CoreError::storage(StorageError::Persistence {
                store: "sqlite".to_string(),
                operation: "set_synchronous".to_string(),
                reason: e.to_string(),
            })
        })?;

        Ok(conn)
    }

    /// 获取连接（从连接池）
    ///
    /// 返回 SqlitePoolConnection 包装器，在 drop 时自动归还连接。
    /// 正常情况下等别人归还；**等超时**就自愈补一条，绝不无限自旋——池被泄漏打空时
    /// 无限自旋会让调用方（以及整个后台作业）永久挂住，比多开一条连接糟糕得多。
    pub async fn acquire(&self) -> Result<SqlitePoolConnection, CoreError> {
        let started = tokio::time::Instant::now();
        loop {
            let conn = { self.pool.lock().await.pop() };
            if let Some(conn) = conn {
                return Ok(SqlitePoolConnection {
                    conn: Some(conn),
                    pool: Arc::clone(&self.pool),
                    cap: self.pool_size,
                });
            }
            if started.elapsed() >= POOL_WAIT_BUDGET {
                tracing::warn!(
                    db_path = %self.db_path.display(),
                    "SQLite pool exhausted past wait budget; opening an extra connection"
                );
                let conn = Self::open_connection(&self.db_path)?;
                return Ok(SqlitePoolConnection {
                    conn: Some(conn),
                    pool: Arc::clone(&self.pool),
                    cap: self.pool_size,
                });
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(5)).await;
        }
    }

    /// 获取数据库路径
    pub fn path(&self) -> &PathBuf {
        &self.db_path
    }

    /// 关闭连接池，释放所有文件句柄
    pub async fn close(&self) {
        // 步骤 1：等待所有连接被归还（最多等待 3 秒）
        let timeout = tokio::time::Duration::from_secs(3);
        let start = tokio::time::Instant::now();

        loop {
            let pool = self.pool.lock().await;
            if pool.len() >= self.pool_size {
                break;
            }
            drop(pool);

            if start.elapsed() > timeout {
                tracing::warn!(
                    db_path = %self.db_path.display(),
                    "SQLite pool close timeout: some connections not returned"
                );
                break;
            }

            tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
        }

        // 步骤 2：获取所有连接并执行 WAL checkpoint
        let mut all_conns = {
            let mut pool = self.pool.lock().await;
            pool.drain(..).collect::<Vec<_>>()
        };

        // 步骤 3：对每个连接执行 checkpoint
        for conn in &mut all_conns {
            // 将 WAL 数据合并回主数据库并截断 WAL 文件
            if let Err(e) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)") {
                tracing::warn!(error = %e, "WAL checkpoint failed during pool close");
            }
        }

        // 步骤 4：显式 drop 所有连接（关闭文件句柄）
        drop(all_conns);

        // 步骤 5：等待操作系统释放文件句柄
        tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;

        // 步骤 6：**不删** WAL / SHM。
        //
        // 旧实现在这里 remove_file：`-wal` 里可能还有「已提交但还没来得及 checkpoint」
        // 的记录，而文件可能正被另一个实例 / 只读工具打开——删掉等于把别人的已提交数据
        // 连同恢复依据一起抹了。SQLite 本来就会在下次打开时重放 WAL、在最后一个连接
        // 关闭时自动收掉这两个文件，删除没有任何收益。
        // 这里只做诊断：TRUNCATE 之后 WAL 还有内容，说明仍有别的连接在写，值得记一笔。
        let wal_path = format!("{}-wal", self.db_path.display());
        if let Ok(meta) = std::fs::metadata(&wal_path)
            && meta.len() > 0
        {
            tracing::warn!(
                path = %wal_path,
                bytes = meta.len(),
                "关闭后 WAL 仍有内容（可能被其它连接占用），保留文件交由 SQLite 下次恢复"
            );
        }

        tracing::info!(db_path = %self.db_path.display(), "SQLite pool closed");
    }
}

/// 项目 DuckDB 连接
///
/// DuckDB 使用单例长连接，项目打开时创建，项目关闭时销毁
pub struct ProjectDuckdbConnection {
    /// DuckDB 连接
    conn: Arc<Mutex<Option<DuckConnection>>>,
    /// 数据库路径
    db_path: PathBuf,
}

impl ProjectDuckdbConnection {
    /// 从进程根连接复制出的会话句柄装配（生产路径）。
    ///
    /// 根连接由 `shared::duckdb_root` 独占；这里只持一条 `USE analytics` 的克隆，
    /// 不再对 `analytics.duckdb` 另开文件连接（否则同进程第二连接必撞
    /// `File is already open ... same PID`）。
    pub(crate) fn from_handle(conn: Arc<Mutex<Option<DuckConnection>>>, db_path: PathBuf) -> Self {
        Self { conn, db_path }
    }

    /// 创建新的 DuckDB 连接（测试 / 独立工具用；生产不要再走这里）。
    ///
    /// # 参数
    /// * `db_path` - 数据库文件路径
    ///
    /// # 备注
    /// Windows 上 duckdb 对同一文件仅允许一个连接句柄（不分读写），因此项目 DuckDB
    /// 连接**只在写路径（`ProjectDatabaseManager::open`）打开一次**；读路径通过
    /// `open_read_only` 完全不打开 DuckDB（见 `ProjectDatabaseManager::duckdb_conn`）。
    pub async fn new(db_path: PathBuf) -> Result<Self, CoreError> {
        // 确保父目录存在
        if let Some(parent) = db_path.parent()
            && parent.as_os_str() != ""
        {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| io_error("create_dir", &parent.to_string_lossy(), &e.to_string()))?;
        }

        let conn = Self::open_conn(&db_path).await?;

        Ok(Self {
            conn: Arc::new(Mutex::new(Some(conn))),
            db_path,
        })
    }

    /// 在 blocking 线程池打开 DuckDB 连接。
    async fn open_conn(db_path: &Path) -> Result<DuckConnection, CoreError> {
        let path = db_path.to_path_buf();
        tokio::task::spawn_blocking(move || {
            DuckConnection::open(&path).map_err(|e| {
                CoreError::storage(StorageError::Persistence {
                    store: "duckdb".to_string(),
                    operation: "open".to_string(),
                    reason: e.to_string(),
                })
            })
        })
        .await
        .map_err(|e| CoreError::common(CommonError::General(format!("Task panicked: {}", e))))?
    }

    /// 获取 DuckDB 连接
    pub async fn acquire(&self) -> Result<Arc<Mutex<Option<DuckConnection>>>, CoreError> {
        if self.conn.lock().await.is_none() {
            return Err(CoreError::common(CommonError::General(
                "DuckDB connection is closed".to_string(),
            )));
        }
        Ok(self.conn.clone())
    }

    /// 获取数据库路径
    pub fn path(&self) -> &PathBuf {
        &self.db_path
    }

    /// 关闭 DuckDB 会话句柄（只放掉克隆，不动根连接持有的文件）。
    ///
    /// 文件级 WAL/SHM 清理由 `shared::duckdb_root` 在根连接真正 `DETACH` / drop 时负责；
    /// 这里删文件会误伤同一根连接上的全局库或分析实例。
    pub async fn close(&self) -> Result<(), CoreError> {
        let mut conn = self.conn.lock().await;
        *conn = None;
        tracing::info!(db_path = %self.db_path.display(), "Project DuckDB session handle released");
        Ok(())
    }
}

/// IO错误辅助函数
fn io_error(operation: &str, path: &str, reason: &str) -> CoreError {
    CoreError::Common(CommonError::General(format!(
        "IO error in {} for {}: {}",
        operation, path, reason
    )))
}

/// 项目分析库里的一个对象（schema + 表名）。
///
/// 面板 / 选择器需要 schema 才能拼全限定名（`catalog.schema.table`）并按真实 schema
/// 分层；只回裸表名会让 `mock` / 场景 schema 的对象无处安放。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct AnalysisObject {
    pub schema: String,
    pub name: String,
}

/// 项目数据库管理器
///
/// 统一管理项目的 SQLite 池，并持有项目分析库的 **`USE analytics` 会话句柄**。
pub struct ProjectDatabaseManager {
    /// 项目路径
    project_path: PathBuf,
    /// SQLite 连接池
    sqlite_pool: Arc<ProjectSqlitePool>,
    /// DuckDB **会话句柄**（不是文件连接）。
    ///
    /// `open`（写路径）持有一条 `USE analytics` 的根连接克隆；`open_read_only`
    /// （读路径）为 `None`——读路径只走 SQLite，不抢 DuckDB 文件。
    /// 真正的文件连接由 `shared::duckdb_root` 独占，见该模块头注释。
    duckdb_conn: Option<Arc<ProjectDuckdbConnection>>,
}

impl ProjectDatabaseManager {
    /// 项目分析库（DuckDB）在项目内的固定位置：`{项目}/.RSmeta/analytics.duckdb`。
    ///
    /// 单独暴露的原因：调用方常常只拿到「项目根」就要往分析库写（如 mock 的落库出口），
    /// 而这里正是这份布局的唯一定义处——别处再拼一遍路径就会与它漂移。
    pub fn analysis_db_path(project_root: &Path) -> PathBuf {
        project_root.join(".RSmeta").join("analytics.duckdb")
    }

    /// 项目分析库里的表名（`main` + 归档 `rds_archive`），**只读展示用**（数据对象面板 / 来源选择器）。
    ///
    /// 只是 [`Self::list_analysis_objects`] 的一个**过滤视图**（保持旧调用方签名）；
    /// 需要 schema 维度（面板按真实 schema 分层）请直接用 `list_analysis_objects`。
    ///
    /// 四条硬约束，缺一条就会重新踩「文件已被占用」或凭空建库：
    /// 1. **不再开第二条连接**：文件由 `shared::duckdb_root` 的进程根连接独占，第二次
    ///    `Connection::open`（哪怕 `READ_ONLY`）必报「另一个程序正在使用此文件」；
    /// 2. **文件不存在 → 空清单**：打开项目不建分析库，第一次真正用引擎才建，读方不做副作用；
    /// 3. 根连接已挂本项目 → 借一条 `USE analytics` 的会话克隆读 `information_schema`；
    /// 4. 根连接挂在**别的**项目 → 报错，不替宿主换根（换根必须先拆实例，见 `duckdb_root` 模块头）。
    pub fn list_analysis_tables(project_root: &Path) -> Result<Vec<String>, String> {
        Ok(Self::list_analysis_objects(project_root)?
            .into_iter()
            .filter(|object| object.schema == "main" || object.schema == "rds_archive")
            .map(|object| object.name)
            .collect())
    }

    /// 项目分析库里的**用户可见**对象（`(schema, table)`，排除系统与框架内部对象）。
    ///
    /// 与 [`Self::list_analysis_tables`] 同一套根连接规则（不开第二条连接 / 缺文件空清单 /
    /// 换项目报错）；差别只在**不去掉 schema、也不过滤 schema 名单**：
    /// - `rds_archive`（资产本体）与 `main`（结果集落库 / 自建）之外，
    ///   `mock`、`mock_场景名` 等场景 schema 也必须出现，否则面板的 `analytics` 子树会缺段；
    /// - 系统 schema（`information_schema` / `pg_catalog`）不是用户对象，排除；
    /// - `rds_internal` 是迁移账本、查询缓存和洞察正文等框架表，整体排除；
    /// - 旧 SQLite 存储后端不支持迁移到独立 schema，框架表仍在 `main`，按保留表名兜底排除。
    pub fn list_analysis_objects(project_root: &Path) -> Result<Vec<AnalysisObject>, String> {
        let db_path = Self::analysis_db_path(project_root);
        if !db_path.is_file() {
            return Ok(Vec::new());
        }
        let root = match shared::duckdb_root::current() {
            Some(root) => {
                let same = root
                    .project_path()
                    .is_some_and(|open| shared::duckdb_root::same_project_path(&open, &db_path));
                if !same {
                    return Err("分析实例还挂在别的项目上（切项目要先关闭再打开）".to_string());
                }
                root
            }
            // 文件在、根还没建：借 `ensure` 建一条（文件已存在，不会新建库）。
            None => shared::duckdb_root::ensure(Some(&db_path))?,
        };
        let conn = root.handle(shared::duckdb_root::PROJECT_ALIAS)?;
        let mut stmt = conn
            .prepare(
                "SELECT table_schema, table_name FROM information_schema.tables \
                 WHERE table_catalog = ?1 \
                   AND table_schema NOT IN ('information_schema', 'pg_catalog', 'rds_internal') \
                   AND NOT (
                       table_schema = 'main'
                       AND table_name IN (
                           'schema_version',
                           'query_results',
                           'analytics',
                           'insight_column_snapshots',
                           'insight_table_reports',
                           'insight_schema_reports'
                       )
                   ) \
                 ORDER BY 1, 2",
            )
            .map_err(|error| format!("读项目分析库表清单失败：{error}"))?;
        let rows = stmt
            .query_map([shared::duckdb_root::PROJECT_ALIAS], |row| {
                Ok(AnalysisObject {
                    schema: row.get::<_, String>(0)?,
                    name: row.get::<_, String>(1)?,
                })
            })
            .map_err(|error| format!("读项目分析库表清单失败：{error}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("读项目分析库表清单失败：{error}"))
    }

    /// 框架表所在 schema。
    ///
    /// DuckDB 原生库由 004 迁移收敛到 [`crate::migration::duckdb::INTERNAL_SCHEMA`]；
    /// 旧 SQLite 存储后端不支持 schema，仍使用 `main`。领域 SQL 必须经此拼限定名，
    /// 不能把 `rds_internal` 写死，否则旧格式项目的洞察读写会找不到表。
    pub fn framework_schema(conn: &duckdb::Connection) -> &'static str {
        if crate::migration::duckdb::is_native_backend(conn) {
            crate::migration::duckdb::INTERNAL_SCHEMA
        } else {
            "main"
        }
    }

    /// 拼出框架表的安全限定名。表名均来自代码内常量，不接受用户输入。
    pub fn framework_table(conn: &duckdb::Connection, table: &str) -> String {
        format!("{}.{table}", Self::framework_schema(conn))
    }

    /// 借项目分析库的**会话句柄**跑一段工作（`USE analytics` 已切好，连接归进程根持有）。
    ///
    /// 与 [`Self::list_analysis_tables`] 同一套规则，这里是它的通用形态：
    /// 1. **不开第二条连接**：同进程第二次 `Connection::open` 同一个 `.duckdb` 必报
    ///    「另一个程序正在使用此文件」——读写都只能借根连接克隆出来的会话；
    /// 2. 根挂在**别的**项目 → 报错（换根必须先拆实例，见 `shared::duckdb_root` 模块头）；
    /// 3. 根还没建 → `ensure_write` 建一条（会创建库文件；只想读的调用方先自查文件存在）。
    pub fn with_analysis_connection<T>(
        db_path: &Path,
        work: impl FnOnce(&duckdb::Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let root = match shared::duckdb_root::current() {
            Some(root) if root.is_file_backed() => {
                let same = root
                    .project_path()
                    .is_some_and(|open| shared::duckdb_root::same_project_path(&open, db_path));
                if !same {
                    return Err("分析实例还挂在别的项目上（切项目要先关闭再打开）".to_string());
                }
                root
            }
            // 没有根 / 根是**无项目内存根**：换成这个项目的文件根是安全的。
            //
            // 内存根不持有任何文件锁，也没有「别的项目的数据」可言——mock 这类
            // 「先用进程内存库跑一遍」的模块会把根落到内存根上，随后要写项目库时
            // 不换根就永远写不进去（2026-12-10 实测：报「挂在别的项目上」）。
            _ => shared::duckdb_root::ensure_write(Some(db_path))?,
        };
        let conn = root.handle(shared::duckdb_root::PROJECT_ALIAS)?;
        work(&conn)
    }

    /// 创建或打开项目数据库
    ///
    /// # 参数
    /// * `project_path` - 项目根目录路径
    /// * `sqlite_pool_size` - SQLite 连接池大小
    pub async fn open(project_path: &Path, sqlite_pool_size: usize) -> Result<Self, CoreError> {
        Self::open_inner(project_path, sqlite_pool_size, false).await
    }

    /// 以**只读语义**打开项目库：只建 SQLite 池，不碰 DuckDB，跳过 DuckDB 迁移。
    ///
    /// 用于连接列表刷新、导航等**只读**场景：分析库文件的唯一根连接归
    /// `shared::duckdb_root`，读路径再 open 一条只会撞「文件已被占用」。
    ///
    /// 调用方必须预先确认项目根已存在且含 `.RSmeta`（否则本方法会 `create_dir_all`
    /// 造出假项目骨架，见 `workspace_loader::load_project_connections` 的预检）。
    pub async fn open_read_only(
        project_path: &Path,
        sqlite_pool_size: usize,
    ) -> Result<Self, CoreError> {
        Self::open_inner(project_path, sqlite_pool_size, true).await
    }

    /// `open` / `open_read_only` 的共同实现。`read_only = true` 时**不碰 DuckDB**：
    /// 不取会话、不跑 DuckDB 迁移；分析库的读写一律走写路径（根连接 + 实例）。
    async fn open_inner(
        project_path: &Path,
        sqlite_pool_size: usize,
        read_only: bool,
    ) -> Result<Self, CoreError> {
        let rsmeta_path = project_path.join(".RSmeta");
        let config_path = rsmeta_path.join("config");

        tokio::fs::create_dir_all(&rsmeta_path)
            .await
            .map_err(|e| io_error("create_dir", &rsmeta_path.to_string_lossy(), &e.to_string()))?;
        tokio::fs::create_dir_all(&config_path)
            .await
            .map_err(|e| io_error("create_dir", &config_path.to_string_lossy(), &e.to_string()))?;
        // 只建 `.RSmeta` 与 `config/`：`project_metadata/` 属旧布局（缓存改到 `metadata/conn`），
        // 之前这里还在建它，导致每打开一次项目就凭空冒出一个空目录（刀 A 漏点）。

        let sqlite_db_path = rsmeta_path.join(paths::project::PROJECT_DB_FILE);
        let sqlite_pool = ProjectSqlitePool::new(sqlite_db_path, sqlite_pool_size).await?;

        let duckdb_path = Self::analysis_db_path(project_path);
        let duckdb_conn = if read_only {
            // 读路径不打开 DuckDB：Windows 单连接句柄限制下，再 open 一个连接
            // 会与主写连接撞「文件被占用」。读路径只走 SQLite。
            None
        } else {
            // 生产路径：项目库挂在 `shared::duckdb_root` 的进程根连接上，
            // 这里只拿一条 `USE analytics` 的会话克隆，不再对文件另开连接。
            let root = shared::duckdb_root::ensure_write(Some(&duckdb_path)).map_err(|error| {
                CoreError::common(CommonError::General(format!(
                    "建立 DuckDB 根连接失败：{error}"
                )))
            })?;
            let handle = root
                .handle(shared::duckdb_root::PROJECT_ALIAS)
                .map_err(|error| {
                    CoreError::common(CommonError::General(format!(
                        "取项目分析库会话失败：{error}"
                    )))
                })?;
            Some(Arc::new(ProjectDuckdbConnection::from_handle(
                Arc::new(Mutex::new(Some(handle))),
                duckdb_path,
            )))
        };

        let manager = Self {
            project_path: project_path.to_path_buf(),
            sqlite_pool: Arc::new(sqlite_pool),
            duckdb_conn,
        };

        // 使用迁移系统初始化数据库表结构
        manager.init_sqlite_tables().await?;
        if !read_only {
            manager.init_duckdb_tables().await?;
        }

        Ok(manager)
    }

    /// 初始化 SQLite 表结构（使用迁移系统）
    async fn init_sqlite_tables(&self) -> Result<(), CoreError> {
        let _sqlite = self.sqlite_pool.acquire().await?;
        let db_path = self.sqlite_pool.path().clone();

        // 执行项目元数据迁移
        let migration_manager = MigrationManager::new();
        migration_manager
            .migrate(&db_path, MigrationType::ProjectMeta)
            .map_err(|e| {
                CoreError::Storage(StorageError::Persistence {
                    store: "sqlite".to_string(),
                    operation: "migrate_project_meta".to_string(),
                    reason: e.to_string(),
                })
            })?;

        tracing::info!(db_path = %db_path.display(), "Project SQLite tables initialized via migrations");

        // 存量连接标签回填（一次性、幂等）。
        //
        // 时序问题：项目库的 `connection_tags` 由**项目迁移**创建，而启动时的全局
        // 迁移（`migration::global_init::migrate_legacy_data`）早于项目被打开——那时
        // 旧项目库还没这张表，回填只能返回 0（不建表）。若只靠下次启动补，就会出现
        // “升级后第一次打开项目看不到旧标签，要重启一次才回来”。
        // 因此在这里（迁移刚建好表之后）立即回填一次；失败仅告警，不阻断项目打开。
        if let Err(e) = crate::persistence::connection_org_store::backfill_project_connection_tags(
            &self.project_path,
        ) {
            tracing::warn!(
                project = %self.project_path.display(),
                error = %e,
                "项目库连接标签回填失败（标签读取降级为空，非阻断）"
            );
        }

        // sqlite 在 drop 时自动归还到连接池
        Ok(())
    }

    /// 初始化 DuckDB 表结构（复用已打开的 DuckDB 连接执行迁移）。
    ///
    /// 不使用 `MigrationManager`（rusqlite）：它无法打开 DuckDB 文件，且对同一文件
    /// 二次 open 会因文件锁冲突失败（Windows 报 "unable to open database file"）。
    async fn init_duckdb_tables(&self) -> Result<(), CoreError> {
        // 仅读写路径（open）持有 duckdb_conn；open_inner 只在 Some 时调用本方法。
        let duckdb = self.duckdb_conn.as_ref().ok_or_else(|| {
            CoreError::common(CommonError::General(
                "DuckDB connection is not opened (read-only path)".to_string(),
            ))
        })?;
        let conn_arc = duckdb.acquire().await?;
        let guard = conn_arc.lock().await;
        let conn = guard.as_ref().ok_or_else(|| {
            CoreError::common(CommonError::General(
                "DuckDB connection is closed".to_string(),
            ))
        })?;

        let applied =
            crate::migration::duckdb::apply_migrations(conn, MigrationType::ProjectAnalysis)?;

        tracing::info!(
            db_path = %duckdb.path().display(),
            applied,
            "Project DuckDB tables initialized via migrations"
        );

        Ok(())
    }

    /// 获取 SQLite 连接池
    pub fn sqlite_pool(&self) -> Arc<ProjectSqlitePool> {
        self.sqlite_pool.clone()
    }

    /// 获取 DuckDB 连接。
    ///
    /// `open`（读写路径）返回 `Some`；`open_read_only`（读路径不打开 DuckDB）返回 `None`。
    /// 写场景（如 insight 存储）必须用 `open` 打开的项目库并在此 `expect`。
    pub fn duckdb_conn(&self) -> Option<Arc<ProjectDuckdbConnection>> {
        self.duckdb_conn.clone()
    }

    /// 获取项目路径
    pub fn project_path(&self) -> &PathBuf {
        &self.project_path
    }

    // ========== 项目级环境管理 ==========

    /// 在项目数据库中创建环境
    pub async fn create_project_environment(
        &self,
        name: &str,
        description: Option<&str>,
        color: Option<&str>,
        sort_order: Option<i32>,
    ) -> Result<env_store::Environment, CoreError> {
        let sqlite = self.sqlite_pool.acquire().await?;
        let conn = sqlite.inner()?;
        let id = format!(
            "P_env_{}",
            uuid::Uuid::new_v4().to_string().replace('-', "")
        );
        let now = chrono::Utc::now().to_rfc3339();
        let env = env_store::Environment {
            id: id.clone(),
            name: name.to_string(),
            description: description.map(|s| s.to_string()),
            color: color.map(|s| s.to_string()),
            sort_order: sort_order.unwrap_or(0),
            origin: Some("project".to_string()),
            source_id: None,
            snapshot_at: None,
            created_at: now,
        };
        env_store::create_environment(conn, &env)?;
        Ok(env)
    }

    /// 列出项目数据库中的所有环境
    pub async fn list_project_environments(
        &self,
    ) -> Result<Vec<env_store::Environment>, CoreError> {
        let sqlite = self.sqlite_pool.acquire().await?;
        let conn = sqlite.inner()?;
        env_store::list_environments(conn)
    }

    /// 更新项目数据库中的环境名称、描述、颜色和排序
    pub async fn update_project_environment(
        &self,
        id: &str,
        name: Option<&str>,
        description: Option<&str>,
        color: Option<&str>,
        sort_order: Option<i32>,
    ) -> Result<(), CoreError> {
        let sqlite = self.sqlite_pool.acquire().await?;
        let conn = sqlite.inner()?;
        let mut env = env_store::get_environment(conn, id)?.ok_or_else(|| {
            CoreError::storage(StorageError::Persistence {
                store: "env_store".to_string(),
                operation: "update_environment".to_string(),
                reason: format!("environment not found: {}", id),
            })
        })?;
        if let Some(n) = name {
            env.name = n.to_string();
        }
        if let Some(d) = description {
            env.description = Some(d.to_string());
        }
        if let Some(c) = color {
            env.color = Some(c.to_string());
        }
        if let Some(s) = sort_order {
            env.sort_order = s;
        }
        env_store::update_environment(conn, &env)
    }

    /// 从项目数据库中删除环境
    pub async fn delete_project_environment(&self, id: &str) -> Result<(), CoreError> {
        let sqlite = self.sqlite_pool.acquire().await?;
        let conn = sqlite.inner()?;
        env_store::delete_environment(conn, id)
    }

    // ========== 项目级环境策略管理 ==========

    /// 在项目数据库中创建环境策略
    pub async fn create_project_environment_policy(
        &self,
        environment_id: &str,
        policy_type: &str,
        policy_config: Option<&str>,
    ) -> Result<env_store::EnvironmentPolicy, CoreError> {
        let sqlite = self.sqlite_pool.acquire().await?;
        let conn = sqlite.inner()?;
        let id = format!("pol_{}", uuid::Uuid::new_v4().to_string().replace('-', ""));
        let now = chrono::Utc::now().to_rfc3339();
        let policy = env_store::EnvironmentPolicy {
            id: id.clone(),
            environment_id: environment_id.to_string(),
            policy_type: policy_type.to_string(),
            policy_config: policy_config.map(|s| s.to_string()),
            enabled: true,
            created_at: now,
        };
        env_store::create_policy(conn, &policy)?;
        Ok(policy)
    }

    /// 列出项目数据库中指定环境的所有策略
    pub async fn list_project_environment_policies(
        &self,
        environment_id: &str,
    ) -> Result<Vec<env_store::EnvironmentPolicy>, CoreError> {
        let sqlite = self.sqlite_pool.acquire().await?;
        let conn = sqlite.inner()?;
        env_store::list_policies(conn, environment_id)
    }

    /// 更新项目数据库中的环境策略配置
    pub async fn update_project_environment_policy(
        &self,
        id: &str,
        policy_config: Option<&str>,
        enabled: Option<bool>,
    ) -> Result<(), CoreError> {
        let sqlite = self.sqlite_pool.acquire().await?;
        let conn = sqlite.inner()?;
        let policies = env_store::list_policies(conn, "")?;
        let mut policy = policies.into_iter().find(|p| p.id == id).ok_or_else(|| {
            CoreError::storage(StorageError::Persistence {
                store: "env_store".to_string(),
                operation: "update_policy".to_string(),
                reason: format!("policy not found: {}", id),
            })
        })?;
        if let Some(cfg) = policy_config {
            policy.policy_config = Some(cfg.to_string());
        }
        if let Some(e) = enabled {
            policy.enabled = e;
        }
        env_store::update_policy(conn, &policy)
    }

    /// 从项目数据库中删除环境策略
    pub async fn delete_project_environment_policy(&self, id: &str) -> Result<(), CoreError> {
        let sqlite = self.sqlite_pool.acquire().await?;
        let conn = sqlite.inner()?;
        env_store::delete_policy(conn, id)
    }

    // ========== 项目级网络配置管理 ==========

    /// 在项目数据库中创建网络配置
    pub async fn create_project_network_config(
        &self,
        name: Option<&str>,
        network_type: &str,
        config: &str,
    ) -> Result<network_store::NetworkConfig, CoreError> {
        let sqlite = self.sqlite_pool.acquire().await?;
        let conn = sqlite.inner()?;
        let id = format!(
            "P_net_{}",
            uuid::Uuid::new_v4().to_string().replace('-', "")
        );
        let now = chrono::Utc::now().to_rfc3339();
        let nc = network_store::NetworkConfig {
            id: id.clone(),
            name: name.map(|s| s.to_string()),
            network_type: network_type.to_string(),
            config: config.to_string(),
            auth_config_id: None,
            origin: Some("project".to_string()),
            source_id: None,
            snapshot_at: None,
            created_at: now.clone(),
            updated_at: now,
        };
        network_store::create_network_config(conn, &nc)?;
        Ok(nc)
    }

    /// 列出项目数据库中的所有网络配置
    pub async fn list_project_network_configs(
        &self,
    ) -> Result<Vec<network_store::NetworkConfig>, CoreError> {
        let sqlite = self.sqlite_pool.acquire().await?;
        let conn = sqlite.inner()?;
        network_store::list_network_configs(conn, None)
    }

    /// 更新项目数据库中的网络配置
    pub async fn update_project_network_config(
        &self,
        id: &str,
        name: Option<&str>,
        config: Option<&str>,
    ) -> Result<(), CoreError> {
        let sqlite = self.sqlite_pool.acquire().await?;
        let conn = sqlite.inner()?;
        let mut nc = network_store::get_network_config(conn, id)?.ok_or_else(|| {
            CoreError::storage(StorageError::Persistence {
                store: "network_store".to_string(),
                operation: "update_network_config".to_string(),
                reason: format!("network config not found: {}", id),
            })
        })?;
        if let Some(n) = name {
            nc.name = Some(n.to_string());
        }
        if let Some(c) = config {
            nc.config = c.to_string();
        }
        nc.updated_at = chrono::Utc::now().to_rfc3339();
        network_store::update_network_config(conn, &nc)
    }

    /// 从项目数据库中删除网络配置
    pub async fn delete_project_network_config(&self, id: &str) -> Result<(), CoreError> {
        let sqlite = self.sqlite_pool.acquire().await?;
        let conn = sqlite.inner()?;
        network_store::delete_network_config(conn, id)
    }

    // ========== 项目侧不再保存全局快照 ==========
    // 认证 / 网络 / 连接环境只存全局库，项目通过引用（ID 直接指向 G_xxx）使用，
    // 原「全局 → 项目」快照（GP_）已整体退役，见 docs/architecture/connection/scope-and-reuse-rules.md。

    /// 关闭数据库连接
    pub async fn close(&self) -> Result<(), CoreError> {
        // 关闭 SQLite 连接池，释放所有文件句柄
        self.sqlite_pool.close().await;

        // 关闭 DuckDB 连接（读路径未打开时跳过）
        if let Some(duckdb) = &self.duckdb_conn {
            duckdb.close().await?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn test_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rdata_test_project_db_{}", name));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    /// 池里每条连接都必须带 `busy_timeout`：并发写撞上 SQLITE_BUSY 时应当等，
    /// 而不是立刻失败——后者在界面上表现为「偶尔保存失败」，且不可复现。
    #[tokio::test]
    async fn pool_connections_wait_on_busy() {
        let project_path = test_temp_dir("busy_timeout");
        let db_path = project_path.join(".RSmeta").join("project.db");
        let pool = ProjectSqlitePool::new(db_path, 1).await.expect("建池");

        let conn = pool.acquire().await.expect("取连接");
        let timeout: i64 = conn
            .inner()
            .expect("连接可用")
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .expect("读 busy_timeout");
        assert_eq!(timeout, 5000, "池连接必须带 5s 的 busy_timeout");
    }

    /// 池被打空（连接泄漏）时不能无限自旋：等满预算就自愈补一条，让调用方继续走。
    /// 归还时用容量兜底，池不会被自愈撑大。
    #[tokio::test]
    async fn exhausted_pool_heals_instead_of_spinning() {
        let project_path = test_temp_dir("pool_heal");
        let db_path = project_path.join(".RSmeta").join("project.db");
        let pool = ProjectSqlitePool::new(db_path, 1).await.expect("建池");

        let held = pool.acquire().await.expect("取唯一的连接");
        let second = tokio::time::timeout(std::time::Duration::from_secs(3), pool.acquire())
            .await
            .expect("池打空后必须在预算内自愈，不能挂死")
            .expect("自愈取连接");
        drop(second);
        drop(held);

        // 自愈多开的那条在归还时因容量已满被丢弃，池不会被撑大。
        assert!(
            pool.pool.lock().await.len() <= 1,
            "归还后池容量不得超过 pool_size"
        );
        let again = pool.acquire().await.expect("归还后仍能取到连接");
        drop(again);
    }

    /// 归还时撞上「池锁正被占用」：旧实现 try_lock 失败就把连接扔了，池永久少一格。
    /// 现在应交由运行时稍后归还，竞争结束后池里仍是满的。
    #[tokio::test]
    async fn connection_survives_a_contended_pool_lock() {
        let project_path = test_temp_dir("pool_drop_contended");
        let db_path = project_path.join(".RSmeta").join("project.db");
        let pool = ProjectSqlitePool::new(db_path, 1).await.expect("建池");

        let held = pool.acquire().await.expect("取唯一连接");
        let guard = pool.pool.lock().await; // 占住池锁，让 drop 的 try_lock 失败
        drop(held);
        tokio::time::sleep(tokio::time::Duration::from_millis(30)).await;
        drop(guard); // 放锁后，spawn 出去的归还应完成
        tokio::time::sleep(tokio::time::Duration::from_millis(60)).await;

        assert_eq!(pool.pool.lock().await.len(), 1, "池锁竞争下也不能丢连接");
    }

    /// `close()` 过去会 remove_file 掉 `-wal` / `-shm`：WAL 里可能还有已提交但没 checkpoint
    /// 的记录，文件也可能正被另一个实例按着——删掉就是抹别人的已提交数据。
    /// 现在只 checkpoint + 放句柄，文件留给 SQLite 自己收。
    #[tokio::test]
    async fn close_leaves_the_wal_of_another_open_handle_intact() {
        let project_path = test_temp_dir("close_wal");
        let _ = std::fs::remove_dir_all(&project_path);
        let db_path = project_path.join(".RSmeta").join("project.db");
        let pool = ProjectSqlitePool::new(db_path.clone(), 1)
            .await
            .expect("建池");
        {
            let conn = pool.acquire().await.expect("取连接");
            conn.inner()
                .expect("连接可用")
                .execute_batch("CREATE TABLE t (id INTEGER); INSERT INTO t VALUES (1);")
                .expect("写入");
        }

        // 另一个连接（第二个实例 / 只读工具）仍然开着，WAL 文件归它继续持有。
        let other = rusqlite::Connection::open(&db_path).expect("第二个连接");
        other
            .execute_batch("PRAGMA journal_mode=WAL;")
            .expect("对齐 WAL 模式");

        let wal = PathBuf::from(format!("{}-wal", db_path.display()));
        let wal_had_bytes = std::fs::metadata(&wal)
            .map(|meta| meta.len() > 0)
            .unwrap_or(false);
        assert!(wal_had_bytes, "前置条件：另一个连接还开着时 WAL 应仍有内容");

        pool.close().await;

        assert!(
            wal.exists(),
            "close 不得删掉另一个连接还在用的 WAL（里面有它尚未 checkpoint 的提交）"
        );

        // 数据仍然完整：重新打开还能读到那一行。
        let reopened = rusqlite::Connection::open(&db_path).expect("重开");
        let rows: i64 = reopened
            .query_row("SELECT count(*) FROM t", [], |row| row.get(0))
            .expect("读回");
        assert_eq!(rows, 1, "close 之后已提交数据不能丢");
        drop(other);
    }

    #[tokio::test]
    async fn test_project_db_creation() {
        let project_path = test_temp_dir("creation");
        // 目录是固定名的（复用上一轮），先清干净，否则读到的“旧目录”是上轮产物。
        let _ = std::fs::remove_dir_all(&project_path);
        let _ = std::fs::create_dir_all(&project_path);

        let manager = ProjectDatabaseManager::open(&project_path, 3).await;
        assert!(manager.is_ok(), "创建项目数据库失败: {:?}", manager.err());
        assert!(
            project_path.join(".RSmeta").join("config").is_dir(),
            "`.RSmeta/config` 应被建出来"
        );
        assert!(
            !project_path
                .join(".RSmeta")
                .join("project_metadata")
                .exists(),
            "旧布局 `.RSmeta/project_metadata` 不该再被创建"
        );
    }

    /// 打开项目时立即回填存量标签：旧项目库（行内 `tags` JSON 有值、权威表无记录）
    /// 在 `open` 走完迁移后，权威表就应有标签——否则“升级后第一次打开项目看不到旧标签，
    /// 要重启一次才回来”（启动时的全局迁移那时还没看到这张表）。
    ///
    /// 用例按真实时间线：先用 `open` 建立真实表结构，再手写一条“升级前形态”的行
    /// （绕开服务层，模拟旧版产品写入的数据），再打开一次。
    #[tokio::test]
    async fn opening_project_backfills_legacy_connection_tags() {
        let project_path = test_temp_dir("tag_backfill_on_open");
        let _ = std::fs::remove_dir_all(&project_path);
        let db_path = project_path.join(".RSmeta").join("project.db");

        // 第一次打开：跑迁移建表（此时无存量行）。
        let first = ProjectDatabaseManager::open(&project_path, 2)
            .await
            .expect("first open");
        drop(first);

        // 模拟“升级前”的数据：行内 JSON 有标签，权威表为空。
        {
            let conn = rusqlite::Connection::open(&db_path).expect("open raw");
            conn.execute(
                "INSERT INTO connections (id, name, driver, tags) VALUES ('P_legacy', 'legacy', 'sqlite', '[\"prod\"]')",
                [],
            )
            .expect("seed legacy row");
        }

        // 再打开（等价于升级后第一次打开旧项目）→ 回填应已生效。
        let second = ProjectDatabaseManager::open(&project_path, 2)
            .await
            .expect("second open");
        drop(second);

        let conn = rusqlite::Connection::open(&db_path).expect("reopen");
        let tag: String = conn
            .query_row(
                "SELECT tag FROM connection_tags WHERE connection_id = 'P_legacy'",
                [],
                |r| r.get(0),
            )
            .expect("legacy tag should be backfilled on project open");
        assert_eq!(tag, "prod");

        let _ = std::fs::remove_dir_all(&project_path);
    }

    /// 关键行为裁决：项目主写连接存活期间，读路径（`open_read_only`）必须成功，
    /// 且**不打开 DuckDB**（Windows 上 duckdb 对同一文件仅允许一个连接句柄，不分读写；
    /// 读路径只走 SQLite，才能与主写连接共存，规避 IO 锁）。
    #[tokio::test]
    async fn read_only_open_coexists_with_writer() {
        let project_path = test_temp_dir("read_only_coexist");
        let _ = std::fs::remove_dir_all(&project_path);

        let writer = ProjectDatabaseManager::open(&project_path, 2)
            .await
            .expect("writer open");

        // 读路径（连接列表刷新）：项目主写连接存活时读打开。
        let reader = ProjectDatabaseManager::open_read_only(&project_path, 2)
            .await
            .expect("读路径（open_read_only）应在主写连接存活时成功");
        assert!(
            reader.duckdb_conn().is_none(),
            "读路径不应打开 DuckDB（Windows 单连接句柄限制下，再 open 会与主写连接撞「文件被占用」）"
        );

        // 读路径应能读到 SQLite 连接列表（与主写连接共存）。
        let store = crate::persistence::project_connection_store::ProjectConnectionStore::new(
            Arc::new(reader),
        );
        let conns = store
            .get_all_connections()
            .await
            .expect("读路径应能读 SQLite connections 表");
        assert!(conns.is_empty(), "新项目连接表应为空");

        drop(writer);
        let _ = std::fs::remove_dir_all(&project_path);
    }
}
