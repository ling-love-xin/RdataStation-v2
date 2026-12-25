//! DuckDB 迁移执行器
//!
//! `MigrationManager` 基于 rusqlite（SQLite），无法打开 DuckDB 文件；
//! DuckDB 侧迁移统一走本模块：传入**已打开的** DuckDB 连接执行，
//! 避免对同一文件二次 `open`（Windows 上会因文件锁冲突报
//! "unable to open database file"；项目库初始化曾因此失败）。
//!
//! 迁移版本记录在 DuckDB 内的 `rds_internal.schema_version`（旧 SQLite 后端为
//! `main.schema_version`），SQL 文件来自
//! `migrations/<migration_type.dir_name>/`（编译期嵌入）。

use std::path::Path;

use duckdb::Connection;

use shared::error::{CoreError, StorageError};

use super::MigrationType;

/// DuckDB 原生后端上的框架内部 schema。
///
/// 用户通过「进入分析引擎」创建的持久表仍在 `main`；迁移账本、查询缓存和洞察正文等
/// 框架表统一收敛到这里，数据对象面板会整体隐藏该 schema。
pub const INTERNAL_SCHEMA: &str = "rds_internal";

const LEDGER_TABLE: &str = "schema_version";

/// 用已打开的 DuckDB 连接执行指定类型的迁移，返回本次应用的迁移数。
pub fn apply_migrations(
    conn: &Connection,
    migration_type: MigrationType,
) -> Result<usize, CoreError> {
    warn_if_not_native_backend(conn);

    // 新格式把账本放在内部 schema；旧 SQLite 存储后端不支持 schema，继续使用 main。
    let ledger_schema = prepare_ledger(conn)?;

    // 获取当前版本
    let current_version: u32 = conn
        .query_row(
            &format!("SELECT COALESCE(MAX(version), 0) FROM {ledger_schema}.{LEDGER_TABLE}"),
            [],
            |row| row.get(0),
        )
        .map_err(|e| persistence_error("get_current_version", e))?;

    // 加载待执行迁移
    use include_dir::include_dir;
    const MIGRATIONS_DIR: include_dir::Dir = include_dir!("$CARGO_MANIFEST_DIR/migrations");

    let Some(dir) = MIGRATIONS_DIR.get_dir(migration_type.dir_name()) else {
        return Ok(0);
    };

    let mut migrations: Vec<(u32, String, String)> = dir
        .files()
        .filter_map(|f| {
            let filename = f.path().file_name()?.to_str()?;
            if !filename.ends_with(".sql") {
                return None;
            }
            let stem = filename.strip_suffix(".sql")?;
            let mut parts = stem.splitn(2, '_');
            let version = parts.next()?.parse::<u32>().ok()?;
            let name = parts.next()?.to_string();
            if version <= current_version {
                return None;
            }
            let sql = f.contents_utf8()?.to_string();
            Some((version, name, sql))
        })
        .collect();
    migrations.sort_by_key(|m| m.0);

    // 按版本顺序执行并记录
    //
    // SQLite 存储后端（旧格式分析库）不认 `CREATE SCHEMA`：这类迁移**整条跳过**，
    // 否则一条 schema 迁移会把整条链挡住，存量项目直接打不开分析库。跳过不记账
    // （结构确实没建），下次打开再判一次，代价只是一次判定。
    let native = ledger_schema == INTERNAL_SCHEMA;
    let mut applied = 0usize;
    for (version, name, sql) in migrations {
        if !native && sql.to_ascii_uppercase().contains("CREATE SCHEMA") {
            tracing::warn!(
                migration = %name,
                version,
                "分析库不是 DuckDB 原生存储后端：跳过需要在原生后端执行的迁移"
            );
            continue;
        }
        apply_one(conn, version, &name, &sql, ledger_schema)?;
        tracing::info!("Applied DuckDB migration {} (version {})", name, version);
        applied += 1;
    }

    Ok(applied)
}

/// 准备迁移账本，返回账本所在 schema。
///
/// 存量原生库的账本最初建在 `main.schema_version`。在读取版本号前先把它迁入
/// [`INTERNAL_SCHEMA`]，否则执行器会把已有项目误判成版本 0 并重放全部迁移。
fn prepare_ledger(conn: &Connection) -> Result<&'static str, CoreError> {
    if !is_native_backend(conn) {
        conn.execute(
            "CREATE TABLE IF NOT EXISTS main.schema_version (
                version     INTEGER PRIMARY KEY,
                name        TEXT NOT NULL,
                applied_at  INTEGER NOT NULL
            )",
            [],
        )
        .map_err(|e| persistence_error("create_schema_version", e))?;
        return Ok("main");
    }

    conn.execute_batch(&format!("CREATE SCHEMA IF NOT EXISTS {INTERNAL_SCHEMA}"))
        .map_err(|e| persistence_error("create_internal_schema", e))?;

    let internal_ledger_exists = relation_exists(conn, INTERNAL_SCHEMA, LEDGER_TABLE)?;
    let main_ledger_exists = relation_exists(conn, "main", LEDGER_TABLE)?;

    if !internal_ledger_exists {
        conn.execute_batch(&format!(
            "CREATE TABLE {INTERNAL_SCHEMA}.{LEDGER_TABLE} (
                version     INTEGER PRIMARY KEY,
                name        TEXT NOT NULL,
                applied_at  INTEGER NOT NULL
            )"
        ))
        .map_err(|e| persistence_error("create_internal_schema_version", e))?;

        if main_ledger_exists {
            conn.execute_batch(&format!(
                "INSERT INTO {INTERNAL_SCHEMA}.{LEDGER_TABLE} (version, name, applied_at)
                 SELECT version, name, applied_at FROM main.{LEDGER_TABLE};
                 DROP TABLE main.{LEDGER_TABLE};"
            ))
            .map_err(|e| persistence_error("move_schema_version", e))?;
        }
    }

    Ok(INTERNAL_SCHEMA)
}

fn relation_exists(conn: &Connection, schema: &str, table: &str) -> Result<bool, CoreError> {
    conn.query_row(
        "SELECT count(*) FROM information_schema.tables \
         WHERE table_schema = ?1 AND table_name = ?2",
        [schema, table],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count > 0)
    .map_err(|e| persistence_error("relation_exists", e))
}

/// 当前连接是否为 DuckDB 原生存储后端。
pub fn is_native_backend(conn: &Connection) -> bool {
    storage_backend(conn).as_deref() == Some("duckdb")
}

/// 单条迁移：**把「执行 SQL」与「写版本账本」放进同一个事务**。
///
/// 不分事务的代价：一条迁移里 `CREATE` 成功、后面的语句失败，前面建出来的表就留在库里，
/// 而 `schema_version` 没有这一版——下次启动会再跑一遍，撞上「表已存在」永久卡住，
/// 或把半套结构当完整迁移用下去。DuckDB 的 DDL 是事务性的，回滚能把半截结构收干净。
fn apply_one(
    conn: &Connection,
    version: u32,
    name: &str,
    sql: &str,
    ledger_schema: &str,
) -> Result<(), CoreError> {
    conn.execute_batch("BEGIN TRANSACTION")
        .map_err(|e| persistence_error(&format!("begin_{name}"), e))?;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let insert_ledger = format!(
        "INSERT INTO {ledger_schema}.{LEDGER_TABLE} \
         (version, name, applied_at) VALUES (?1, ?2, ?3)"
    );
    let body = conn.execute_batch(sql).and_then(|()| {
        conn.execute(
            &insert_ledger,
            [
                &version as &dyn duckdb::ToSql,
                &name as &dyn duckdb::ToSql,
                &now as &dyn duckdb::ToSql,
            ],
        )
        .map(|_| ())
    });

    match body {
        Ok(()) => conn
            .execute_batch("COMMIT")
            .map_err(|e| persistence_error(&format!("commit_{name}"), e)),
        Err(error) => {
            if let Err(rollback) = conn.execute_batch("ROLLBACK") {
                tracing::warn!(
                    migration = name,
                    error = %rollback,
                    "迁移失败后回滚也失败：该连接上的后续迁移不可信"
                );
            }
            Err(persistence_error(name, error))
        }
    }
}

/// 按路径创建 / 打开 DuckDB 文件并执行指定类型的迁移，返回本次应用条数。
///
/// 与 [`apply_migrations`] 的分工：本函数负责「自开连接」，供**手上还没有 DuckDB
/// 连接**的调用方使用（如 M1 新建项目时建分析库）；项目打开流程已经有连接，
/// 继续直接用 [`apply_migrations`]，避免二次 `open` 触发 Windows 文件锁。
///
/// 为什么必须有它：`MigrationManager`（rusqlite）也能"建出"一个 `.duckdb` 文件，
/// 但那是一个 **SQLite 格式**的文件。这种文件不会报错——DuckDB 内置 SQLite 存储
/// 后端，会以 `duckdb_databases().type = 'sqlite'` 正常读写它，因此「`Connection::open`
/// 成功」这类断言会假通过。真正的代价是：同一个分析库的存储格式取决于它是哪条
/// 代码路径建的、DuckDB 与 SQLite 两侧共用同一张 `schema_version` 迁移账本
/// （编号分叉即静默跳过）、且标准 DuckDB 构建与第三方工具打开该文件会报
/// "not a valid DuckDB database file"。
pub fn migrate_at_path(db_path: &Path, migration_type: MigrationType) -> Result<usize, CoreError> {
    if let Some(parent) = db_path.parent()
        && parent.as_os_str() != ""
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            CoreError::Storage(StorageError::Persistence {
                store: "duckdb".to_string(),
                operation: "create_dir".to_string(),
                reason: format!("{}: {e}", parent.display()),
            })
        })?;
    }

    let conn = Connection::open(db_path).map_err(|e| persistence_error("open", e))?;
    apply_migrations(&conn, migration_type)
}

/// 查询文件的存储后端：`duckdb` = 原生；`sqlite` = 旧格式（rusqlite 建的）；
/// `None` = 查询不可用（旧版本无 `duckdb_databases().type`，或连接已失效）。
pub(crate) fn storage_backend(conn: &Connection) -> Option<String> {
    conn.query_row(
        "SELECT type FROM duckdb_databases() WHERE database_name = current_database()",
        [],
        |row| row.get::<_, String>(0),
    )
    .ok()
}

/// 诊断：该文件的存储后端是否为 DuckDB 原生（best-effort，**绝不阻断迁移**）。
///
/// SQLite 格式的 `.duckdb` 文件 DuckDB 能正常读写，所以问题既不报错也不易察觉，
/// 只会在迁移账本上悄悄串台；这里把它显式暴露到日志，重建与否交给上层决定。
fn warn_if_not_native_backend(conn: &Connection) {
    if let Some(backend) = storage_backend(conn)
        && backend != "duckdb"
    {
        tracing::warn!(
            backend = %backend,
            "分析库不是 DuckDB 原生存储后端（疑似 SQLite 格式）：DuckDB 虽能读写，但迁移账本会与 SQLite 侧共用、且第三方 DuckDB 工具打不开 —— 建议重建该文件"
        );
    }
}

/// 统一的持久化错误包装（store = duckdb）。
fn persistence_error(operation: &str, e: duckdb::Error) -> CoreError {
    CoreError::Storage(StorageError::Persistence {
        store: "duckdb".to_string(),
        operation: operation.to_string(),
        reason: e.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 独立的临时库路径（每次用前清空同名目录）。
    fn temp_db_path(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rds_duckdb_mig_{}_{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("analytics.duckdb")
    }

    /// 建库产物必须是 DuckDB **原生**格式。
    ///
    /// 反例即本函数的由来：rusqlite 建出的同扩展名文件是 SQLite 格式，而 DuckDB
    /// 内置 SQLite 存储后端仍能打开它，所以只断言「能 open」测不出这个缺陷。
    #[test]
    fn migrate_at_path_creates_native_format() {
        let path = temp_db_path("native");
        let applied = migrate_at_path(&path, MigrationType::ProjectAnalysis).expect("迁移失败");
        assert!(applied >= 1, "首次至少应用 1 条迁移，实际 {applied}");

        // 判定口径收敛到 `shared::duckdb_open::assert_native_format`：
        // DuckDB 存储头是「前 8 字节校验和 + 偏移 8 处 4 字节魔数 DUCK」，
        // 这里只负责调它，生产打开路径用的是同一个函数。
        shared::duckdb_open::assert_native_format(&path).expect("分析库必须是 DuckDB 原生格式");
    }

    /// 存储后端自报 duckdb —— 与上面的魔数断言互为佐证。
    #[test]
    fn backend_reports_native() {
        let path = temp_db_path("backend");
        migrate_at_path(&path, MigrationType::ProjectAnalysis).expect("迁移失败");

        let conn = Connection::open(&path).expect("打开分析库");
        let backend: String = conn
            .query_row(
                "SELECT type FROM duckdb_databases() WHERE database_name = current_database()",
                [],
                |row| row.get(0),
            )
            .expect("查询存储后端");
        assert_eq!(backend, "duckdb");
    }

    /// 一条迁移中途失败必须整条回滚：半截结构留在库里、账本却没记版本，
    /// 下次启动会撞「表已存在」或把半套结构当完整迁移用下去。
    #[test]
    fn failed_migration_rolls_back_partial_schema() {
        let path = temp_db_path("rollback");
        std::fs::create_dir_all(path.parent().expect("父目录")).expect("建目录");
        let conn = Connection::open(&path).expect("打开分析库");
        conn.execute_batch(
            "CREATE TABLE schema_version (
                version     INTEGER PRIMARY KEY,
                name        TEXT NOT NULL,
                applied_at  INTEGER NOT NULL
            )",
        )
        .expect("建账本");

        let error = apply_one(
            &conn,
            7,
            "half_done",
            "CREATE TABLE half_made (id BIGINT); SELECT * FROM no_such_table;",
            "main",
        )
        .expect_err("语句失败必须报错");

        let created: i64 = conn
            .query_row(
                "SELECT count(*) FROM duckdb_tables() WHERE table_name = 'half_made'",
                [],
                |row| row.get(0),
            )
            .expect("查表");
        assert_eq!(created, 0, "失败迁移建出来的表必须被回滚掉");
        let recorded: i64 = conn
            .query_row("SELECT count(*) FROM schema_version", [], |row| row.get(0))
            .expect("查账本");
        assert_eq!(recorded, 0, "失败迁移不能留下版本记录");
        assert!(
            error.to_string().contains("half_done"),
            "错误要指出是哪条迁移，实际：{error}"
        );
    }

    /// 存量库的 main 账本和框架表必须整体迁入 rds_internal，且保留数据与用户表。
    #[test]
    fn existing_main_framework_tables_move_to_internal_schema() {
        let path = temp_db_path("internal-schema");
        std::fs::create_dir_all(path.parent().expect("父目录")).expect("建目录");
        let conn = Connection::open(&path).expect("打开分析库");
        conn.execute_batch(include_str!(
            "../../migrations/project_analysis/001_init.sql"
        ))
        .expect("构造 001 表");
        conn.execute_batch(include_str!(
            "../../migrations/project_analysis/002_insight_storage.sql"
        ))
        .expect("构造 002 表");
        conn.execute_batch(
            "CREATE TABLE schema_version (
                version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at INTEGER NOT NULL
            );
            INSERT INTO schema_version VALUES (3, 'old_version', 0);
            INSERT INTO query_results (id) VALUES ('qr_1');
            CREATE TABLE user_persisted (id INTEGER);",
        )
        .expect("构造存量迁移账本与用户表");

        let applied = apply_migrations(&conn, MigrationType::ProjectAnalysis)
            .expect("内部 schema 迁移应成功");
        assert_eq!(applied, 1, "只应执行 004 迁移");

        let main_framework_tables: i64 = conn
            .query_row(
                "SELECT count(*) FROM information_schema.tables
                 WHERE table_schema = 'main'
                   AND table_name IN (
                       'schema_version', 'query_results', 'analytics',
                       'insight_column_snapshots', 'insight_table_reports',
                       'insight_schema_reports'
                   )",
                [],
                |row| row.get(0),
            )
            .expect("查 main 残留框架表");
        assert_eq!(main_framework_tables, 0, "框架表必须全部离开 main");

        let preserved: i64 = conn
            .query_row(
                "SELECT count(*) FROM rds_internal.query_results WHERE id = 'qr_1'",
                [],
                |row| row.get(0),
            )
            .expect("框架数据应随表迁移");
        assert_eq!(preserved, 1);

        let ledger_versions: i64 = conn
            .query_row(
                "SELECT count(*) FROM rds_internal.schema_version WHERE version IN (3, 4)",
                [],
                |row| row.get(0),
            )
            .expect("迁移账本应保留旧版本并记录 004");
        assert_eq!(ledger_versions, 2);

        let user_table: i64 = conn
            .query_row(
                "SELECT count(*) FROM information_schema.tables
                 WHERE table_schema = 'main' AND table_name = 'user_persisted'",
                [],
                |row| row.get(0),
            )
            .expect("查用户表");
        assert_eq!(user_table, 1, "用户持久表不能被迁入内部 schema");
    }

    /// 重跑必须幂等（账本落在 DuckDB 自己的 schema_version 表里）。
    #[test]
    fn migrate_at_path_is_idempotent() {
        let path = temp_db_path("idempotent");
        migrate_at_path(&path, MigrationType::ProjectAnalysis).expect("首次迁移失败");
        let again = migrate_at_path(&path, MigrationType::ProjectAnalysis).expect("二次迁移失败");
        assert_eq!(again, 0, "已应用的迁移不应重复执行");
    }

    /// 旧格式（rusqlite 建出的 SQLite 格式）的分析库：
    /// ① 迁移不应被阻断（存量项目仍可用）；② 存储后端必须能被识别出来。
    ///
    /// 这条测试固定的是「检测能力」本身——它是该格式分裂缺陷唯一能被自动化发现的地方。
    #[test]
    fn detects_legacy_sqlite_backend() {
        let path = temp_db_path("legacy");
        std::fs::create_dir_all(path.parent().expect("父目录")).expect("建目录");

        // 故意用 rusqlite 造一个 SQLite 格式的 `.duckdb`（旧实现的产物）。
        {
            let conn = rusqlite::Connection::open(&path).expect("建 SQLite 文件");
            conn.execute_batch(
                "CREATE TABLE schema_version (version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at INTEGER NOT NULL);",
            )
            .expect("建 schema_version");
        }
        let head = std::fs::read(&path).expect("读文件");
        assert_eq!(&head[..6], b"SQLite", "前置条件：该文件应为 SQLite 格式");

        let applied =
            migrate_at_path(&path, MigrationType::ProjectAnalysis).expect("旧格式不应阻断迁移");
        // `mock_schema` 用的是 `CREATE SCHEMA`（SQLite 后端不支持），因此被跳过；
        // 其余迁移照跑——这正是"降级可用"的含义：一条不适用不该挡住整条链。
        assert_eq!(
            applied, 2,
            "SQLite 侧账本为空，除 schema 类迁移外应全部应用"
        );

        let conn = Connection::open(&path).expect("打开分析库");
        assert_eq!(
            storage_backend(&conn).as_deref(),
            Some("sqlite"),
            "应识别出 SQLite 存储后端（告警路径据此触发）"
        );
    }
}
