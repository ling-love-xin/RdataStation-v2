//! SQLite **文件源**进联邦的真机验收（自带数据、不连网、不需要外部库）。
//!
//! 与 `federation_probe.rs` 的分工：那条要外部 MySQL / 真 sqlite 库才跑；这条自己造一个
//! SQLite 文件，只依赖本机 `third_party/duckdb` 里的 `sqlite_scanner` 扩展字节，因此
//! **默认就会跑**，缺字节时整条跳过（CI 上没有 vendored 扩展的机器不该因此变红）。
//!
//! 验的是那条此前只有类型单测覆盖的路：`MountSpec::sqlite_file_as` →`FederatedSource`
//! （kind=`sqlite`）→ 过策略门 → `ensure(sqlite)` → `ATTACH '<file>' AS <alias> (TYPE sqlite, READ_ONLY)`。
//!
//! 单独一个测试二进制：扩展目录由 `paths::extensions_dir()` 在**实例创建时**读一次，
//! 必须在本进程任何实例出现之前把 `RDS_EXTENSIONS_DIR` 指到仓库那份 vendored 扩展，
//! 否则测试构建的数据根（test-support）会把扩展目录指到临时目录、`LOAD sqlite` 必然失败。

use std::path::{Path, PathBuf};

use rds_engine::duckdb::federation::registry::{FederatedSource, MountState};
use rds_engine::duckdb::federation::session::FederatedSession;

/// 仓库根的 `third_party/duckdb`（`CARGO_MANIFEST_DIR` = `crates/engine`）。
fn repo_extensions_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("third_party")
        .join("duckdb")
}

/// 仓库里是否有 sqlite 扩展字节；没有就整条跳过。
fn has_sqlite_extension(root: &Path) -> bool {
    fn scan(dir: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if scan(&path) {
                    return true;
                }
            } else if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with("sqlite_scanner") && name.ends_with(".duckdb_extension")
                })
            {
                return true;
            }
        }
        false
    }
    scan(root)
}

/// 造一个只含 `customers(id, name)` 的 SQLite 文件；建完立刻关连接（Windows 上被占就没法 ATTACH）。
fn make_sqlite_file(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("rds_sqlite_probe");
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let path = dir.join(format!("{name}.sqlite"));
    let _ = std::fs::remove_file(&path);
    {
        let conn = rusqlite::Connection::open(&path).expect("建 sqlite 文件");
        conn.execute_batch(
            "create table customers (id integer primary key, name text);\
             insert into customers values (1, 'x'), (2, 'y');",
        )
        .expect("写测试数据");
    }
    path
}

#[test]
fn sqlite_file_source_mounts_and_is_queryable() {
    let root = repo_extensions_root();
    if !has_sqlite_extension(&root) {
        eprintln!(
            "⏭️ {} 里没有 sqlite_scanner 扩展字节，跳过 SQLite 文件源探针",
            root.display()
        );
        return;
    }
    // 必须在本进程第一个分析实例出现之前指好扩展目录
    unsafe { std::env::set_var("RDS_EXTENSIONS_DIR", &root) };

    let file = make_sqlite_file("legacy");

    let instance = rds_engine::duckdb::instance::AnalysisInstance::open_tagged(
        "sqlite_probe",
        std::time::Duration::from_secs(30),
    )
    .expect("开分析实例");
    let analysis_session = instance
        .open_session("sqlite_probe", "SQLite 文件源探针")
        .expect("开会话");

    let source = FederatedSource::new(
        "file:1",
        "legacy_src",
        "sqlite",
        file.to_str().expect("路径"),
    )
    .expect("组装 SQLite 文件源");
    let session = FederatedSession::open(
        analysis_session,
        std::slice::from_ref(&source),
        Some("legacy_src"),
    )
    .expect("建联邦会话");

    // 1. 挂载状态：真的 Ready，而不是「失败但被静默跳过」
    let snapshot = session.snapshot();
    let entry = snapshot
        .sources
        .iter()
        .find(|entry| entry.alias() == "legacy_src")
        .expect("快照里该有 legacy_src");
    match &entry.state {
        MountState::Ready { tables, .. } => {
            assert!(*tables > 0, "SQLite 源该认出 customers 表：{snapshot:?}");
        }
        MountState::Failed(reason) => panic!("SQLite 文件源没挂上：{reason}"),
    }

    // 2. 真查一次：数据来自那个 .sqlite 文件本身
    let result = session
        .run("select count(*) as n from legacy_src.customers")
        .expect("查 SQLite 源");
    assert!(!result.columns.is_empty(), "应返回结果");

    // 3. 只读：源库写在 DuckDB 侧被拒
    let write = session.run("insert into legacy_src.customers (id, name) values (9, 'z')");
    assert!(write.is_err(), "SQLite 源该是只读挂载，写要被拒");
}
