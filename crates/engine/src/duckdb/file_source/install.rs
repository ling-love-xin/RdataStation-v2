//! 文件源安装 / 卸载 / 清点（只碰会话实例的 `memory`）。
//!
//! 口径见 `docs/architecture/layout/add-source-spec.md`（v4）§5 / §8：
//! - 一个文件源 = 会话实例 `memory` 里的一个 schema（用户 `src_*`，内置 `project` / `global`），
//!   **整建整删**；对象**不落盘**，退出即失；
//! - 执行走事务：任一语句失败整源回滚，不留半个 schema；
//! - 产物清单以 `information_schema` 为真相源（不靠解析 SQL 猜）；
//! - 没有语句白名单（v2 起撤）：真正的边界是"整源一个事务 + 只登记本 schema 的产物"。
//!
//! 分两层：`install_with` / `uninstall_with` 只认一条 `&Connection`（可单测、可复用），
//! `install` / `uninstall` 才是"会话实例"入口（负责借连接 + 拿挂载锁）。

use std::path::Path;

use duckdb::Connection;

use super::model::{Draft, InstalledObject, PlannedObject};
use super::sql::{is_managed_schema, plan, planned_objects, quote_ident};

/// 在会话实例（`memory`）上装一个文件源。
///
/// `replace = false`：schema 必须不存在（新建源）；
/// `replace = true`：同 schema 里 `CREATE OR REPLACE`（重建源，不删用户手加的对象）。
///
/// 注意：重建只覆盖**本次计划里出现的名字**；上一版有、这一版没有的对象会留在 schema 里
/// （这是 spec §8 的取舍：宁可留残留，也不整 schema 删掉用户手加的东西）。
pub fn install(draft: &Draft, replace: bool) -> Result<Vec<InstalledObject>, String> {
    // 装扩展 / ATTACH / DDL 都动同一批进程级资源，串起来（见 `accel::mount_lock`）
    let _mount = crate::duckdb::accel::mount_lock();
    // 源级锁（v4 第 5 条）：同一个 schema 的挂载 / 重建 / 移除串行，不同源并行。
    crate::duckdb::file_source::lock::with_schema(&draft.schema, || {
        with_memory_connection(|conn| install_with(conn, draft, replace))
    })
}

/// 按**编辑器里那段 SQL**装一个文件源（第 3 步手改过的 SQL 走这里）。
///
/// 与 [`install`] 只差一处对账口径：对象清单不再拿 `plan()` 比，而是执行完按
/// `information_schema` 的真实枚举收口——**手改后建了什么，登记的就是什么**。
/// 事务边界与 [`install`] 相同：整源一个事务，失败整源回滚。
pub fn run_sql(schema: &str, sql: &str, replace: bool) -> Result<Vec<InstalledObject>, String> {
    crate::duckdb::file_source::lock::with_schema(schema, || {
        let _mount = crate::duckdb::accel::mount_lock();
        with_memory_connection(|conn| run_sql_with(conn, schema, sql, replace))
    })
}

/// 移除一个文件源（`DROP SCHEMA … CASCADE`；schema 不存在则视为已移除）。
pub fn uninstall(schema: &str) -> Result<(), String> {
    crate::duckdb::file_source::lock::with_schema(schema, || {
        let _mount = crate::duckdb::accel::mount_lock();
        with_memory_connection(|conn| uninstall_with(conn, schema))
    })
}

/// 清点某个 schema 里的产物（schema 不存在 → 空清单，不报错）。
pub fn list_objects(schema: &str) -> Result<Vec<InstalledObject>, String> {
    with_memory_connection(|conn| list_objects_with(conn, schema))
}

/// 一次清点会话实例里**所有**受管 schema 的产物（面板一屏要用）。
///
/// 面板每刷新一次就要知道"每个源现在还剩哪些表"，逐源调 [`list_objects`] 会为 N 个源
/// 各开一次会话查询（N 次往返）；这里一条语句取全量，按 `table_schema` 分组交给调用方。
/// 只认 [`is_managed_schema`] 认得出的 schema（`src` / `src_*` / 内置 `project` / `global`）。
pub fn list_source_objects() -> Result<Vec<InstalledObject>, String> {
    with_memory_connection(list_source_objects_with)
}

/// schema 是否已存在（新建源前的占用检查）。
pub fn schema_exists(schema: &str) -> Result<bool, String> {
    with_memory_connection(|conn| schema_exists_with(conn, schema))
}

/// 会话实例（`memory`）上跑一小段：文件源的对象**不落盘**，退出即失。
///
/// 为什么单开一条 owner = `file_source` 的会话：`USE` / `search_path` 是会话状态，
/// 借用 `process` 会话会把结果集临时表的解析路径一起挪走；catalog 本身是实例级共享的，
/// 单开一条不影响别的会话看见这些 schema。
///
/// `pub(super)`：探测（`probe`）要用同一把连接，别另开一条会话。
pub(super) fn with_memory_connection<T>(
    f: impl FnOnce(&Connection) -> Result<T, String>,
) -> Result<T, String> {
    let instance = crate::duckdb::instance::instance()?;
    let session = instance.ensure_session("file_source", "文件源")?;
    session.with_connection(f)
}

/// [`list_source_objects`] 的主体：一条语句取全量，按 schema 粗筛后用 `is_managed_schema` 收口。
pub(super) fn list_source_objects_with(conn: &Connection) -> Result<Vec<InstalledObject>, String> {
    let mut statement = conn
        .prepare(
            "SELECT table_schema, table_name, table_type \
             FROM information_schema.tables \
             WHERE table_catalog = 'memory' \
             ORDER BY table_schema, table_name",
        )
        .map_err(|error| format!("准备清点语句失败：{error}"))?;
    let rows = statement
        .query_map([], |row| {
            Ok(InstalledObject {
                schema: row.get(0)?,
                name: row.get(1)?,
                table_type: row.get(2)?,
            })
        })
        .map_err(|error| format!("清点文件源失败：{error}"))?;
    let mut objects = Vec::new();
    for row in rows {
        let object = row.map_err(|error| format!("读取清点结果失败：{error}"))?;
        if is_managed_schema(&object.schema) {
            objects.push(object);
        }
    }
    Ok(objects)
}
// ===== 只认连接的一层（可单测） =============================================

/// 在给定连接上装源：校验 → 事务执行 → 清点对账 → 提交。
pub(super) fn install_with(
    conn: &Connection,
    draft: &Draft,
    replace: bool,
) -> Result<Vec<InstalledObject>, String> {
    if !is_managed_schema(&draft.schema) {
        return Err(format!(
            "schema 名必须是 `src_*` 或内置 `project` / `global`，收到 `{}`",
            draft.schema
        ));
    }
    let expected = planned_objects(draft);
    if expected.is_empty() {
        return Err("没有可建的产物（没有生效的组，或组内没有文件）".to_string());
    }
    ensure_files_exist(draft)?;
    // excel 组要扩展在位：`LOAD` 失败就当场说清，别等 `CREATE VIEW` 落到
    // `read_xlsx` 才抛一个用户看不懂的 Catalog Error。
    if draft
        .group(crate::duckdb::file_source::model::GroupKind::Excel)
        .is_some()
    {
        crate::duckdb::extensions::ensure(conn, crate::duckdb::extensions::ExtensionAbility::Excel)
            .map_err(|error| format!("excel 扩展不可用，先到扩展页启用：{error}"))?;
    }
    // 写了 `encoding` 就必须要 encodings：码表在扩展里，内核没有内置清单。
    if draft.uses_encoding() {
        crate::duckdb::extensions::ensure(
            conn,
            crate::duckdb::extensions::ExtensionAbility::Encodings,
        )
        .map_err(|error| format!("encodings 扩展不可用（读非 UTF-8 码表要用它）：{error}"))?;
    }

    let ddl = plan(draft);

    if !replace && schema_exists_with(conn, &draft.schema)? {
        return Err(format!(
            "schema `{}` 已被占用；换个源名，或按「重建」覆盖",
            draft.schema
        ));
    }

    conn.execute_batch("BEGIN TRANSACTION")
        .map_err(|error| format!("开启事务失败：{error}"))?;

    let outcome = run_and_verify(conn, &ddl, &expected, &draft.schema);
    match outcome {
        Ok(objects) => {
            conn.execute_batch("COMMIT")
                .map_err(|error| format!("提交事务失败：{error}"))?;
            Ok(objects)
        }
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(error)
        }
    }
}

/// 在给定连接上按 SQL 装源：校验 → 事务执行 → `information_schema` 收口 → 提交。
///
/// 「一条对象都没建出来」算失败：登记行说 0 张对象没有任何意义，回滚比留个空 schema 好。
pub(super) fn run_sql_with(
    conn: &Connection,
    schema: &str,
    sql: &str,
    replace: bool,
) -> Result<Vec<InstalledObject>, String> {
    if !is_managed_schema(schema) {
        return Err(format!(
            "schema 名必须是 `src_*` 或内置 `project` / `global`，收到 `{}`",
            schema
        ));
    }
    if !replace && schema_exists_with(conn, schema)? {
        return Err(format!(
            "schema `{}` 已被占用；换个源名，或按「重建」覆盖",
            schema
        ));
    }

    conn.execute_batch("BEGIN TRANSACTION")
        .map_err(|error| format!("开启事务失败：{error}"))?;

    let outcome = run_sql_uncommitted(conn, sql, schema);
    match outcome {
        Ok(objects) => {
            conn.execute_batch("COMMIT")
                .map_err(|error| format!("提交事务失败：{error}"))?;
            Ok(objects)
        }
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(error)
        }
    }
}

fn run_sql_uncommitted(
    conn: &Connection,
    sql: &str,
    schema: &str,
) -> Result<Vec<InstalledObject>, String> {
    conn.execute_batch(sql)
        .map_err(|error| format!("执行失败（已回滚）：{error}"))?;
    let objects = list_objects_with(conn, schema)?;
    if objects.is_empty() {
        return Err(format!(
            "SQL 执行完了，但 `{schema}` 里没建出任何对象（已回滚）"
        ));
    }
    Ok(objects)
}

fn run_and_verify(
    conn: &Connection,
    ddl: &str,
    expected: &[PlannedObject],
    schema: &str,
) -> Result<Vec<InstalledObject>, String> {
    conn.execute_batch(ddl)
        .map_err(|error| format!("建对象失败（已回滚）：{error}"))?;
    let objects = list_objects_with(conn, schema)?;
    let missing: Vec<&PlannedObject> = expected
        .iter()
        .filter(|planned| {
            !objects
                .iter()
                .any(|object| object.name.eq_ignore_ascii_case(&planned.name))
        })
        .collect();
    if !missing.is_empty() {
        let names = missing
            .iter()
            .map(|object| object.name.as_str())
            .collect::<Vec<_>>()
            .join(" / ");
        return Err(format!("计划里有对象没建出来：{names}（已回滚）"));
    }
    Ok(objects)
}

pub(super) fn uninstall_with(conn: &Connection, schema: &str) -> Result<(), String> {
    if !is_managed_schema(schema) {
        return Err(format!("拒绝删除非受管 schema：`{schema}`"));
    }
    conn.execute_batch(&format!(
        "DROP SCHEMA IF EXISTS {} CASCADE;",
        quote_ident(schema)
    ))
    .map_err(|error| format!("删除 schema `{schema}` 失败：{error}"))
}

pub(super) fn list_objects_with(
    conn: &Connection,
    schema: &str,
) -> Result<Vec<InstalledObject>, String> {
    let mut statement = conn
        .prepare(
            "SELECT table_schema, table_name, table_type \
             FROM information_schema.tables \
             WHERE table_catalog = 'memory' AND table_schema = ?1 \
             ORDER BY table_name",
        )
        .map_err(|error| format!("准备清点语句失败：{error}"))?;
    let rows = statement
        .query_map([schema], |row| {
            Ok(InstalledObject {
                schema: row.get(0)?,
                name: row.get(1)?,
                table_type: row.get(2)?,
            })
        })
        .map_err(|error| format!("清点 schema `{schema}` 失败：{error}"))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("读取清点结果失败：{error}"))
}

pub(super) fn schema_exists_with(conn: &Connection, schema: &str) -> Result<bool, String> {
    let mut statement = conn
        .prepare(
            "SELECT count(*) FROM information_schema.schemata \
             WHERE catalog_name = 'memory' AND schema_name = ?1",
        )
        .map_err(|error| format!("准备 schema 检查失败：{error}"))?;
    let count: i64 = statement
        .query_row([schema], |row| row.get(0))
        .map_err(|error| format!("检查 schema `{schema}` 失败：{error}"))?;
    Ok(count > 0)
}

/// 视图是惰性的（建视图不读文件），所以"文件还在不在"必须在装之前自己查。
fn ensure_files_exist(draft: &Draft) -> Result<(), String> {
    let mut missing: Vec<&str> = Vec::new();
    for group in draft.effective_groups() {
        for file in group.selected() {
            if !Path::new(&file.path).is_file() {
                missing.push(&file.path);
            }
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let detail = missing
        .iter()
        .take(5)
        .copied()
        .collect::<Vec<_>>()
        .join(" / ");
    let more = if missing.len() > 5 {
        format!("（另有 {} 个）", missing.len() - 5)
    } else {
        String::new()
    };
    Err(format!("源文件不在了：{detail}{more}；重新扫描再装"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::duckdb::file_source::model::{DataForm, GroupDraft, GroupKind, SourceFile};
    use std::fs;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rds-install-{tag}-{nanos}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn csv(dir: &Path, name: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        let mut file = fs::File::create(&path).expect("create csv");
        file.write_all(b"id,name\n1,x\n2,y\n").expect("write csv");
        path
    }

    fn draft_with(schema: &str, files: Vec<std::path::PathBuf>, form: DataForm) -> Draft {
        let mut draft = Draft::empty();
        draft.name = "测试源".to_string();
        draft.schema = schema.to_string();
        draft.roots = files
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        let mut group = GroupDraft::new(
            GroupKind::Csv,
            files
                .iter()
                .map(|path| SourceFile {
                    path: path.display().to_string(),
                    size: fs::metadata(path).map(|meta| meta.len()).unwrap_or(0),
                })
                .collect(),
        );
        group.form = form;
        draft.groups = vec![group];
        draft
    }

    fn memory() -> Connection {
        Connection::open_in_memory().expect("open memory duckdb")
    }

    /// 手改后的 SQL 按"建出来的"收口：视图 + 表都算，清单以 `information_schema` 为准。
    #[test]
    fn edited_sql_is_installed_by_what_it_actually_creates() {
        let conn = memory();
        let sql = "CREATE SCHEMA IF NOT EXISTS src_hand;\
                   CREATE OR REPLACE VIEW src_hand.only_v AS SELECT 1 AS x;\
                   CREATE OR REPLACE TABLE src_hand.only_t AS SELECT 2 AS y;";
        let objects = run_sql_with(&conn, "src_hand", sql, false).expect("run edited sql");
        assert_eq!(
            objects
                .iter()
                .map(|object| (object.name.as_str(), object.is_view()))
                .collect::<Vec<_>>(),
            vec![("only_t", false), ("only_v", true)]
        );
        // 同 schema 再跑（非 replace）必须拒绝
        let error = run_sql_with(&conn, "src_hand", sql, false).expect_err("占用");
        assert!(error.contains("已被占用"), "{error}");
        // replace 允许覆盖
        run_sql_with(&conn, "src_hand", sql, true).expect("replace");
    }

    /// 执行失败整源回滚：schema 都不该留下（新建源不能有"空壳"）。
    #[test]
    fn broken_sql_leaves_no_schema_behind() {
        let conn = memory();
        let sql = "CREATE SCHEMA IF NOT EXISTS src_broken;\
                   CREATE VIEW src_broken.v AS SELECT * FROM nowhere.at_all;";
        let error = run_sql_with(&conn, "src_broken", sql, false).expect_err("坏 SQL");
        assert!(error.contains("已回滚"), "{error}");
        assert!(!schema_exists_with(&conn, "src_broken").expect("exists"));
    }

    /// 一段合法但什么都不建的 SQL 也算失败（别留 0 张对象的登记行）。
    #[test]
    fn sql_that_creates_nothing_is_refused() {
        let conn = memory();
        let sql = "CREATE SCHEMA IF NOT EXISTS src_empty;";
        let error = run_sql_with(&conn, "src_empty", sql, false).expect_err("空源");
        assert!(error.contains("没建出任何对象"), "{error}");
        assert!(!schema_exists_with(&conn, "src_empty").expect("exists"));
    }

    /// v2 起**没有语句白名单**：只剩「schema 必须是受管名」这一道闸 + 整源事务。
    ///
    /// 手写 SQL 是用户自己的活（自定义 ATTACH / 自定义视图 / 把几个文件合成一张表），
    /// 拦截它等于把能力砍掉；对象清单照样按 `information_schema` 收口。
    #[test]
    fn edited_sql_has_no_statement_allowlist() {
        let conn = memory();
        let error = run_sql_with(&conn, "main", "CREATE TABLE main.t (x INTEGER);", false)
            .expect_err("main 不是受管 schema");
        assert!(error.contains("必须是"), "{error}");

        // 受管 schema 里：DROP / INSERT / 跨 schema 读，都不再被拦
        let sql = "CREATE SCHEMA IF NOT EXISTS src_guard;
                   CREATE TABLE src_guard.t (x INTEGER);
                   INSERT INTO src_guard.t VALUES (1);
                   CREATE VIEW src_guard.v AS SELECT x FROM src_guard.t;";
        let objects = run_sql_with(&conn, "src_guard", sql, false).expect("不再白名单拦截");
        assert_eq!(
            objects
                .iter()
                .map(|object| (object.name.as_str(), object.is_view()))
                .collect::<Vec<_>>(),
            vec![("t", false), ("v", true)]
        );

        // 内置 schema 也走同一条路（project / global 是本模块的邻居，不是外人）
        let sql = "CREATE SCHEMA IF NOT EXISTS project;
                   CREATE OR REPLACE VIEW project.P_demo AS SELECT 1 AS x;";
        run_sql_with(&conn, "project", sql, false).expect("内置 schema 可建");
        assert!(schema_exists_with(&conn, "project").expect("exists"));
    }
    #[test]
    fn view_and_materialized_are_built_then_uninstalled() {
        let dir = temp_dir("build");
        let a = csv(&dir, "a.csv");
        let b = csv(&dir, "b.csv");
        let conn = memory();

        let draft = draft_with("src_demo", vec![a.clone(), b.clone()], DataForm::View);
        let objects = install_with(&conn, &draft, false).expect("install view");
        assert_eq!(objects.len(), 1, "合并档应是一张对象");
        assert!(objects[0].is_view());
        assert!(
            objects[0].name.ends_with("_csv"),
            "合并档名字按 `<父目录>_csv` 派生，实际 {}",
            objects[0].name
        );

        // 同名再装一次（非 replace）必须拒绝
        let error = install_with(&conn, &draft, false).expect_err("schema 已占用");
        assert!(error.contains("已被占用"), "{error}");

        // 重建：CREATE OR REPLACE 成功
        install_with(&conn, &draft, true).expect("replace view");

        uninstall_with(&conn, "src_demo").expect("uninstall");
        assert_eq!(list_objects_with(&conn, "src_demo").expect("list"), vec![]);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn per_file_materialized_creates_tables() {
        let dir = temp_dir("perfile");
        let a = csv(&dir, "a.csv");
        let b = csv(&dir, "b.csv");
        let conn = memory();

        let mut draft = draft_with(
            "src_mat",
            vec![a.clone(), b.clone()],
            DataForm::Materialized,
        );
        draft.groups[0].shape = crate::duckdb::file_source::model::Shape::PerFile;
        let objects = install_with(&conn, &draft, false).expect("install tables");
        assert_eq!(objects.len(), 2);
        assert!(objects.iter().all(|object| !object.is_view()));
        assert_eq!(
            objects
                .iter()
                .map(|object| object.name.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_files_block_install_and_bad_schema_is_rejected() {
        let dir = temp_dir("missing");
        let a = csv(&dir, "a.csv");
        let conn = memory();
        let draft = draft_with("src_gone", vec![a.clone()], DataForm::View);
        fs::remove_file(&a).expect("remove csv");
        let error = install_with(&conn, &draft, false).expect_err("file gone");
        assert!(error.contains("源文件不在了"), "{error}");

        let mut bad = draft.clone();
        bad.schema = "main".to_string();
        let error = install_with(&conn, &bad, false).expect_err("bad schema");
        assert!(error.contains("src"), "{error}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn uninstall_refuses_foreign_schema_and_is_idempotent() {
        let conn = memory();
        let error = uninstall_with(&conn, "main").expect_err("must refuse");
        assert!(error.contains("拒绝删除"), "{error}");
        // 不存在也算成功
        uninstall_with(&conn, "src_absent").expect("idempotent");
    }

    #[test]
    fn list_objects_is_empty_for_unknown_schema() {
        let conn = memory();
        assert_eq!(list_objects_with(&conn, "src_none").expect("list"), vec![]);
        assert!(!schema_exists_with(&conn, "src_none").expect("exists"));
    }

    /// 一把清点只收文件源 schema：`src_*` 与 `src` 进来，`srccache` / 用户手建的不混进来。
    #[test]
    fn bulk_list_counts_only_source_schemas() {
        let conn = memory();
        conn.execute_batch(
            "CREATE SCHEMA src_a; CREATE TABLE src_a.t1 (x INTEGER);
             CREATE VIEW src_a.v1 AS SELECT 1 AS x;
             CREATE SCHEMA src; CREATE TABLE src.t2 (x INTEGER);
             CREATE SCHEMA srccache; CREATE TABLE srccache.keep (x INTEGER);
             CREATE SCHEMA hand_made; CREATE TABLE hand_made.keep (x INTEGER);",
        )
        .expect("seed schemas");
        let objects = list_source_objects_with(&conn).expect("list");
        let schemas: Vec<&str> = objects
            .iter()
            .map(|object| object.schema.as_str())
            .collect();
        // `src_a` 一表一视图 + `src` 一张表；`srccache` / `hand_made` 不算文件源
        assert_eq!(objects.len(), 3, "{schemas:?}");
        assert!(!schemas.contains(&"srccache"), "{schemas:?}");
        assert!(!schemas.contains(&"hand_made"), "{schemas:?}");
        let views = objects.iter().filter(|object| object.is_view()).count();
        assert_eq!(views, 1);
    }
}
