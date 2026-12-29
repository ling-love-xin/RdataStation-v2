//! 引擎侧「扩展 → Secret」链路的事实钉子（2026-12-11 本机实测，DuckDB 2.0.1）。
//!
//! 四条被钉住的事实，任何一条变了都说明 DuckDB 升级改了口径：
//!
//! | 事实 | 实测 | 为什么必须钉住 |
//! | --- | --- | --- |
//! | `DuckDbScope::Engine` 的扩展目录 | `third_party/duckdb`（debug 构建） | `LOAD <name>` 靠它解析 `<dir>/v2.0.1/<平台>/` |
//! | 引擎作用域的 `autoload_known_extensions` | `false` | 白名单显式 `LOAD` 的前提 |
//! | 裸 `CREATE SECRET` | `persistent=false`、`storage=memory`、**不落盘** | 谁写成裸 `CREATE SECRET`，凭据就只活到本条连接 |
//! | `CREATE PERSISTENT SECRET` | 落 `secret_directory/<name>.duckdb_secret`，**重开的连接看得见** | 「Secret 是持久化的、不是会话的」这条口径全靠它 |
//!
//! 另有一条**已知陷阱**也钉在这里：同名 `CREATE OR REPLACE SECRET`（会话级）**不会**
//! 覆盖持久化的那一条，`duckdb_secrets()` 会同时出现两行同名记录。运行期若拿它给同一条
//! 连接「刷口令」，刷新只落在 memory 那一行，落盘那份还是旧值。
//!
//! 扩展字节不在本机时整条用例跳过（CI 上没有 `third_party/duckdb` 的机器不该因此变红）。

use std::path::{Path, PathBuf};

/// 仓库根的 `third_party/duckdb`（`CARGO_MANIFEST_DIR` = `crates/engine`）。
fn repo_extensions_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("third_party")
        .join("duckdb")
}

fn temp_project(tag: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "rds_engine_secret_{tag}_{}_{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("临时目录");
    dir
}

fn configure_engine(conn: &duckdb::Connection, project: &Path) {
    rds_store::duckdb_config::configure(
        conn,
        rds_store::duckdb_config::DuckDbScope::Engine { project },
    )
    .expect("配置引擎作用域");
}

fn secret_rows(conn: &duckdb::Connection) -> Vec<(String, String, bool, String)> {
    let mut stmt = conn
        .prepare(
            "SELECT name, type, persistent, storage FROM duckdb_secrets() ORDER BY name, storage",
        )
        .expect("准备 duckdb_secrets()");
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .expect("查 duckdb_secrets()");
    rows.filter_map(Result::ok).collect()
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|iter| {
            iter.filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn engine_scope_extends_and_persists_secrets() {
    let ext_dir = repo_extensions_dir();
    if !ext_dir.is_dir() {
        eprintln!(
            "⏭️ {} 不存在，跳过（本机没有预置扩展字节）",
            ext_dir.display()
        );
        return;
    }
    // SAFETY: 本进程内唯一设置点（用例串行）
    unsafe { std::env::set_var("RDS_EXTENSIONS_DIR", &ext_dir) };

    let root = temp_project("pin");
    let project = root.join("proj");
    let db = project.join(".RSmeta").join("analytics.duckdb");
    std::fs::create_dir_all(db.parent().expect("父目录")).expect("建 .RSmeta");
    let secrets_dir = project.join(".RSmeta").join("secrets").join("engine");

    let conn = duckdb::Connection::open(&db).expect("打开项目库");
    conn.execute_batch("ATTACH ':memory:' AS memory")
        .expect("附加内存库");
    configure_engine(&conn, &project);

    // 事实 1：扩展目录 = 仓库 third_party（`LOAD` 的解析根）
    let ext_setting: String = conn
        .query_row("SELECT current_setting('extension_directory')", [], |row| {
            row.get(0)
        })
        .expect("读 extension_directory");
    assert_eq!(
        PathBuf::from(&ext_setting),
        ext_dir,
        "引擎作用域的扩展目录应为仓库 third_party/duckdb（实际 {ext_setting}）"
    );

    // 事实 2：自动加载恒关（白名单显式 LOAD 的前提）
    let autoload: bool = conn
        .query_row(
            "SELECT current_setting('autoload_known_extensions')",
            [],
            |row| row.get(0),
        )
        .expect("读 autoload_known_extensions");
    assert!(
        !autoload,
        "引擎作用域必须关掉自动加载，否则一条 LOAD 就能绕过 policy"
    );

    // 事实 3：`LOAD <name>` 能从 third_party 真的加载（缺字节时跳过余下断言）
    if let Err(error) = conn.execute_batch("LOAD postgres_scanner") {
        eprintln!("⏭️ 本机没有 postgres_scanner 字节，跳过扩展与 Secret 断言：{error}");
        return;
    }

    // 事实 4：裸 `CREATE SECRET` 是**会话级**，不落盘
    conn.execute_batch(
        "CREATE SECRET probe_session (TYPE postgres, HOST '127.0.0.1', PORT 5432, \
         DATABASE 'd', USER 'u', PASSWORD 'p')",
    )
    .expect("LOAD 之后 TYPE postgres 应可用");
    let session_rows = secret_rows(&conn);
    let session_row = session_rows
        .iter()
        .find(|row| row.0 == "probe_session")
        .expect("会话级 Secret 应出现在 duckdb_secrets()");
    assert!(
        !session_row.2 && session_row.3 == "memory",
        "裸 CREATE SECRET 必须仍然是不落盘的会话级（persistent={}, storage={}）——\
         若这条变了，所有靠「默认持久化」的写法都要重新审",
        session_row.2,
        session_row.3
    );
    assert!(
        files_in(&secrets_dir).is_empty(),
        "会话级 Secret 不该在 secret_directory 里留文件"
    );

    // 事实 5：`CREATE PERSISTENT SECRET` 落 secret_directory
    conn.execute_batch(
        "CREATE PERSISTENT SECRET probe_persist (TYPE postgres, HOST '127.0.0.1', PORT 5432, \
         DATABASE 'd', USER 'u', PASSWORD 'p')",
    )
    .expect("CREATE PERSISTENT SECRET");
    assert_eq!(
        files_in(&secrets_dir),
        vec!["probe_persist.duckdb_secret".to_string()],
        "持久 Secret 必须落 <项目>/.RSmeta/secrets/engine/"
    );

    // 事实 6：**重开的连接**（= 重开项目）看得见落盘的那条
    drop(conn);
    let reopened = duckdb::Connection::open(&db).expect("重开项目库");
    configure_engine(&reopened, &project);
    let reopened_names: Vec<String> = secret_rows(&reopened)
        .into_iter()
        .map(|row| row.0)
        .collect();
    assert!(
        reopened_names.iter().any(|name| name == "probe_persist"),
        "重开的引擎连接应读到落盘的 Secret（实际 {reopened_names:?}）"
    );

    // 已知陷阱：同名会话级 `CREATE OR REPLACE` 不覆盖落盘那条，只多出一行 memory
    let _ = reopened.execute_batch("LOAD postgres_scanner");
    reopened
        .execute_batch(
            "CREATE OR REPLACE SECRET probe_persist (TYPE postgres, HOST '127.0.0.1', PORT 5432, \
             DATABASE 'd', USER 'u', PASSWORD 'p2')",
        )
        .expect("同名 CREATE OR REPLACE");
    let shadowed: Vec<(String, bool, String)> = secret_rows(&reopened)
        .into_iter()
        .filter(|row| row.0 == "probe_persist")
        .map(|row| (row.0, row.2, row.3))
        .collect();
    assert_eq!(
        shadowed.len(),
        2,
        "同名「会话级 CREATE OR REPLACE + 落盘那条」会并存两行（实际 {shadowed:?}）；\
         这一条若变成 1 行，说明覆盖语义变了，联邦的凭据刷新写法可以简化"
    );

    let _ = std::fs::remove_dir_all(&root);
}
