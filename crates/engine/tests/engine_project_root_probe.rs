//! 引擎根换项目库之前的事实探针（方案 §2.2）。
//!
//! **2026-12-10 已按本探针落地（刀 4）**：进程根不再是内存库，而是
//! `<项目>/.RSmeta/analytics.duckdb` + `ATTACH ':memory:' AS memory`；
//! 本文件保留为**事实钉子**——探针只开裸连接，不依赖 `duckdb_root` 的实现，
//! 所以 DuckDB 升级把哪条事实改掉，这里先红。
//!
//! 当时的事实（内存根：`memory` + `ATTACH` 上来的 `analytics` / `rds_global`）与目标形态
//! （项目文件为根，`memory` 退成附加库）之间的差异，就是下面这四条。
//!
//! 2026-12-10 本机实测（DuckDB 2.0.1，1 passed）四条事实，全部成立：
//!
//! | 事实 | 实测结果 |
//! | --- | --- |
//! | 文件根的 `current_database()` | `analytics` ← 文件名主干，`PROJECT_BASE_ALIAS` 不用改 |
//! | 文件根下有没有 `memory` | **没有**（`["analytics","system","temp"]`）→ `ATTACH ':memory:' AS memory` 确实必须做，且能成 |
//! | 临时表的家 | `CREATE SCHEMA memory.rds_tmp` + 建表 + 读回都成立 |
//! | `USE analytics` 后未限定名 | 落项目文件（`analytics.bare_probe` 可读）——旧 Manager 写句柄靠的正是这条 |
//!
//! 这四条是**换根的前置条件**，所以钉成用例：任何一条被 DuckDB 后续版本改掉，这里先红。
//! 尤其第 1 条——`analytics.xxx` 写满了全仓，catalog 名一变就不是"改个常量"的活儿。

use std::path::PathBuf;

fn temp_dir(tag: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "rds_engine_root_{tag}_{}_{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("临时目录");
    dir
}

fn databases(conn: &duckdb::Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare("SELECT database_name FROM duckdb_databases() ORDER BY 1")
        .expect("准备好查 duckdb_databases()");
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("查 duckdb_databases()");
    rows.map(|row| row.expect("database_name")).collect()
}

fn text(conn: &duckdb::Connection, sql: &str) -> String {
    conn.query_row(sql, [], |row| row.get::<_, String>(0))
        .unwrap_or_else(|error| panic!("读不到 {sql}：{error}"))
}

#[test]
fn project_file_root_facts() {
    let dir = temp_dir("facts");
    let db = dir.join(".RSmeta").join("analytics.duckdb");
    std::fs::create_dir_all(db.parent().expect("父目录")).expect("建 .RSmeta");
    let conn = duckdb::Connection::open(&db).expect("打开项目文件库");

    // 事实 1：文件主干就是根 catalog 名。这一条不成立，全仓 `analytics.xxx` 全废。
    assert_eq!(
        text(&conn, "SELECT current_database()"),
        "analytics",
        "文件根的 catalog 名必须等于文件名主干（PROJECT_BASE_ALIAS = analytics）"
    );

    // 事实 2：文件根下没有 `memory`，所以附加内存库不是冗余动作，而是必须做的一步。
    let before = databases(&conn);
    assert!(
        before.iter().any(|name| name == "analytics"),
        "根 catalog 应在清单里：{before:?}"
    );
    assert!(
        !before.iter().any(|name| name == "memory"),
        "文件根下不该自带 memory（若自带了，ATTACH ':memory:' AS memory 会重名报错）：{before:?}"
    );
    conn.execute_batch("ATTACH ':memory:' AS memory")
        .expect("文件根下必须能挂一个独立内存库");
    assert!(
        databases(&conn).iter().any(|name| name == "memory"),
        "挂完应出现 memory：{:?}",
        databases(&conn)
    );

    // 事实 3：临时表的家还在 `memory.rds_tmp`（2.0.1 踩过：裸 schema 名会跟 `USE` 漂走）。
    conn.execute_batch("CREATE SCHEMA IF NOT EXISTS memory.rds_tmp")
        .expect("memory.rds_tmp 建不出来");
    conn.execute_batch("CREATE TABLE memory.rds_tmp.probe AS SELECT 1 AS a")
        .expect("临时表落不进 memory.rds_tmp");
    assert_eq!(
        text(&conn, "SELECT a::VARCHAR FROM memory.rds_tmp.probe"),
        "1",
        "临时表要从 memory.rds_tmp 读得回来"
    );

    // 事实 4：`USE analytics` 之后未限定名落项目文件——旧 Manager 的写句柄全靠这一条。
    conn.execute_batch("USE analytics")
        .expect("USE analytics 失败");
    conn.execute_batch("CREATE TABLE bare_probe AS SELECT 7 AS a")
        .expect("USE 之后建有未限定名的表失败");
    assert_eq!(
        text(&conn, "SELECT count(*)::VARCHAR FROM analytics.bare_probe"),
        "1",
        "未限定名必须落进项目文件（analytics.bare_probe 找不到就说明落到了别处）"
    );

    // 换根的全部意义在持久化：关掉再开，项目文件里的表还在，临时库自然不在。
    drop(conn);
    let reopened = duckdb::Connection::open(&db).expect("重开项目文件库");
    assert_eq!(
        text(&reopened, "SELECT current_database()"),
        "analytics",
        "重开后根 catalog 名不变"
    );
    assert_eq!(
        text(
            &reopened,
            "SELECT count(*)::VARCHAR FROM analytics.bare_probe"
        ),
        "1",
        "项目文件为根的核心收益：表跟着项目文件活下来"
    );
    let after = databases(&reopened);
    assert!(
        !after.iter().any(|name| name == "memory"),
        "临时库不该被持久化：{after:?}"
    );

    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}
