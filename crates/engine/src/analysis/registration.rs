//! 分析源登记的**幂等写入**：「连接开关有值 → 项目登记表里必须有一行」的唯一落点。
//!
//! 为什么放在 engine 而不是 store 或 UI：
//! - 登记要分配别名（`federation::registry::default_alias`），那个函数在 engine 的
//!   duckdb 模块里；放 `store` 会造出 store → engine 的反向依赖。
//! - 两个入口（数据对象面板「加源」、连接对话框保存 / 只翻开关）都要写这一行，
//!   放在任一边都会逼另一个跨 crate 调 UI 层；放 engine 则谁都能调、且只有一处实现。
//!
//! 只写**意图**（项目级、切项目还在），不碰运行态挂载——挂载是会话事实，
//! 由 `AnalysisInstance` 承担（见 `docs/architecture/database/analysis-instance-sessions.md`）。

use std::path::Path;

/// 把一条连接登记进项目库 `analysis_sources`（**幂等**：同一 `conn_id` 已登记就不再插）。
///
/// 返回 `Some(alias)` = 本次新插（alias 是分配出来的展示名）；`None` = 已登记，未重复写。
///
/// 展示名去重看**全表**（`alias` 是树根的显示名，撞了会出两行同名源），
/// 但加速档的别名不占挂载名（迁移 035 按档位分域）——这里只保证展示名不撞。
pub fn ensure_conn_registered(
    project_root: &Path,
    conn_id: &str,
    name: &str,
) -> Result<Option<String>, String> {
    ensure_conn_registered_as(project_root, conn_id, name, None)
}

/// 同上，但允许调用方**指定别名**（加源向导第 2 步里用户起的 catalog 名）。
///
/// `wanted` 只影响「**这一行还不存在**」时分配出来的别名；行已经在 → 原样返回
/// `None`（幂等，不悄悄改写用户手工改过的那一行——改别名走登记页）。
///
/// 撞名直接报错，不自动加序号：`AS <别名>` 是用户写 SQL 时背下来的标识符，
/// 悄悄变成 `shop_2` 比报一句「已被占用」更难查。
pub fn ensure_conn_registered_as(
    project_root: &Path,
    conn_id: &str,
    name: &str,
    wanted: Option<&str>,
) -> Result<Option<String>, String> {
    let conn = crate::persistence::analysis_sources::open_in_project(project_root)
        .map_err(|error| format!("打开项目库失败：{error}"))?;
    // 判据换成登记行自带的来源连接（053）：**行在 = 已登记**，项目级与全局连接同一套。
    //
    // 「加速档」仍是项目级连接 `connections.analysis_alias` 非空；但标识不是行本身
    // （2026-12-21 用户口径：加速档有值 ⇒ 登记表必须有这行）。只看标识会让「标识有值、行丢了」
    // （手工改库 / 写一半中断 / 旧数据）永远补不上，所以这里按**行 → 标识**两级对齐：
    // 行在 → 什么都不做；行不在但标识有值 → 用标识里的别名补一行（不重分配，
    // 否则连接表那一列就跟登记行对不上了）。
    if crate::persistence::attach_sources::find_by_conn(&conn, conn_id)
        .map_err(|error| format!("读登记表失败：{error}"))?
        .is_some()
    {
        return Ok(None);
    }
    if let Some(alias) = marked_alias(&conn, conn_id) {
        let row = connection_row(&conn, conn_id, &alias, name)?;
        crate::persistence::attach_sources::insert(&conn, &row)
            .map_err(|error| format!("按标识补登记失败：{error}"))?;
        return Ok(Some(alias));
    }
    let taken = crate::persistence::attach_sources::taken_aliases(&conn, None)
        .map_err(|error| format!("读已有别名失败：{error}"))?;
    // 别名缺省就是连接 id（唯一且稳定）；只有被手工登记行占了才退回按名字派生的旧规则。
    let alias = match wanted.map(str::trim).filter(|alias| !alias.is_empty()) {
        Some(wanted) => {
            if taken.iter().any(|existing| existing == wanted) {
                return Err(format!(
                    "别名「{wanted}」已被另一条源占用：换一个，或到登记页改那一行的名字"
                ));
            }
            wanted.to_string()
        }
        None if taken.iter().any(|existing| existing == conn_id) => {
            crate::duckdb::federation::registry::default_alias(name, &taken)
        }
        None => conn_id.to_string(),
    };

    // 与「加数据源」同一套规则，只是字段默认有值：AS 前就是这条连接的连接串。
    let row = connection_row(&conn, conn_id, &alias, name)?;
    crate::persistence::attach_sources::insert(&conn, &row)
        .map_err(|error| format!("登记失败：{error}"))?;
    // 不变式：登记表有这行 ⇒ 连接信息表那一列必须有值。
    crate::persistence::analysis_sources::set_analysis_alias(&conn, conn_id, Some(&alias))
        .map_err(|error| format!("写连接的分析源标识失败：{error}"))?;
    Ok(Some(alias))
}

/// 撤登记一条连接（源根「删除」= 卸载并摘除登记行，拍板 B）。
///
/// 与 [`ensure_conn_registered`] 反向，三步：
/// 1. 先从分析实例 DETACH（未挂载算幂等成功；有人还在用则拒绝并回原话，不静默打断）；
/// 2. 删 `analysis_attach_sources` 对应行（来源连接 → 行，回落标识 → 别名 → 行）；
/// 3. 清 `connections.analysis_alias` 标识（全局连接在项目库没有列可写，行删掉即完成）。
///
/// 不删连接记录本身、不动凭据密文（凭据留给其它入口判断）。登记行已不在时按幂等成功收尾。
pub fn deregister_conn(project_root: &Path, conn_id: &str) -> Result<(), String> {
    // 1. 卸载引擎挂载；实例不存在 / 未挂载都不算失败。
    if let Some(instance) = crate::duckdb::instance::current() {
        instance
            .unmount_conn(conn_id, None)
            .map_err(|error| format!("卸载失败：{error}"))?;
    }

    let conn = crate::persistence::analysis_sources::open_in_project(project_root)
        .map_err(|error| format!("打开项目库失败：{error}"))?;

    // 2. 来源连接 → 行；没有就回落 051 标识 → 别名 → 行。都没有说明早已撤过登记，幂等收尾。
    let row = crate::persistence::attach_sources::find_by_conn(&conn, conn_id)
        .map_err(|error| format!("读登记表失败：{error}"))?
        .or_else(|| {
            let alias = marked_alias(&conn, conn_id)?;
            crate::persistence::attach_sources::list(&conn)
                .ok()?
                .into_iter()
                .find(|candidate| candidate.alias == alias)
        });
    let Some(row) = row else {
        return Ok(());
    };
    crate::persistence::attach_sources::delete(&conn, &row.id)
        .map_err(|error| format!("摘除登记行失败：{error}"))?;

    // 3. 清连接上的分析源标识（全局连接没有列可写：行已经删了）。
    crate::persistence::analysis_sources::set_analysis_alias(&conn, conn_id, None)
        .map_err(|error| format!("清除分析源标识失败：{error}"))?;
    Ok(())
}

/// 一条连接在登记表里应有的行（标识补行与首次登记共用，保证两条来源产出同一形状）。
fn connection_row(
    conn: &rusqlite::Connection,
    conn_id: &str,
    alias: &str,
    name: &str,
) -> Result<crate::persistence::attach_sources::AttachSourceRow, String> {
    let info = connection_attach_info(conn, conn_id)?;
    let mut row = crate::persistence::attach_sources::AttachSourceRow::draft(
        format!("src_{}", uuid::Uuid::new_v4().simple()),
        alias,
    );
    row.display_name = name.to_string();
    // 连接表里的 `sqlite` / `duckdb` 连接本身就是**库文件**（`database` 字段是路径）：
    // 登记成 `dbfile` 行，路径进 AS 前，与「加源 → 库文件」同一形状；其它类型才是 `conn`。
    row.conn_kind = if matches!(info.data_type.as_str(), "duckdb" | "sqlite") {
        "dbfile".to_string()
    } else {
        "conn".to_string()
    };
    row.data_type = info.data_type;
    // 053：行自己记住来自哪条连接（全局 `G_*` 在项目库没有别的落点；库文件形态的连接同样保留来源）。
    row.conn_id = Some(conn_id.to_string());
    row.attach_before = info.attach_before;
    Ok(row)
}

/// 项目级连接侧的「已写入分析源」标识（051），**只读那一列**。
///
/// 不回落登记行：这里回答的是「标识有值、行没了」这一种缺口，行本身另判
/// （见 [`ensure_conn_registered`] 第一步）。
fn marked_alias(conn: &rusqlite::Connection, conn_id: &str) -> Option<String> {
    use rusqlite::OptionalExtension;

    conn.query_row(
        "SELECT analysis_alias FROM connections WHERE id = ?1",
        [conn_id],
        |row| row.get::<_, Option<String>>(0),
    )
    .optional()
    .ok()
    .flatten()
    .flatten()
}

/// 进项目时的一次对账（**只补、不删**）：让「连接开关有值 ⇒ 登记表有行」在读取侧也成立。
///
/// 三个方向：
/// - `analysis_alias` 有值但登记表缺行 → 按标识里的别名补一行（复用
///   [`ensure_conn_registered`]，于是手工改库、写一半中断留下的缺口下次进项目就自愈）；
/// - 登记行的来源连接（`conn_id`）在项目库与全局库都查不到 → 只报 `broken`（连接可能已删；
///   行里的 ATTACH 原文还在，删不删由用户决定）；
/// - `conn_kind = conn` 的登记行既没有来源连接、也没有任何连接指向它（`unlinked`）：
///   只报出来，**不删**——连接串直接写在 `attach_before` 里的手写行本来就没有连接记录，
///   删了就是替用户撤销决定。
///
/// 全局连接（`G_*`）不需要"标识扫描"这一步：它在项目库没有列可写，登记行就是
/// 「已写入**本项目**分析源」的事实（跨项目不共用别名，所以也不往 global.db 写标识）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ReconcileReport {
    /// 本次补出来的别名（按发现顺序）。
    pub added: Vec<String>,
    /// 没有连接指向的 `conn` 行别名（只报，不动）。
    pub unlinked: Vec<String>,
    /// 来源连接查不到的登记行别名（只报，不动）。
    pub broken: Vec<String>,
}

impl ReconcileReport {
    pub fn is_clean(&self) -> bool {
        self.added.is_empty() && self.unlinked.is_empty() && self.broken.is_empty()
    }
}

pub fn reconcile_project_sources(project_root: &Path) -> Result<ReconcileReport, String> {
    let conn = crate::persistence::analysis_sources::open_in_project(project_root)
        .map_err(|error| format!("打开项目库失败：{error}"))?;

    // 1. 连接侧：项目级标识有值的连接逐个对齐（借用先在作用域内结束，下面 ensure 会另开连接）。
    //    裸项目（还没跑过迁移，没有 `connections`）没有标识可对，直接跳过。
    let marked: Vec<(String, String)> = if !has_connections_table(&conn) {
        Vec::new()
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT id, COALESCE(name, '') FROM connections
                  WHERE analysis_alias IS NOT NULL AND analysis_alias <> ''",
            )
            .map_err(|error| format!("读连接标识失败：{error}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            .map_err(|error| format!("读连接标识失败：{error}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("读连接标识失败：{error}"))?
    };

    let mut report = ReconcileReport::default();
    for (conn_id, name) in marked {
        match ensure_conn_registered(project_root, &conn_id, &name) {
            Ok(Some(alias)) => report.added.push(alias),
            Ok(None) => {}
            // 一条连接补不上不该挡住别的（连接被删、驱动挂不进 DuckDB 都是合法情况）。
            Err(error) => tracing::warn!(conn_id = %conn_id, "登记对账：这条连接补不出行：{error}"),
        }
    }

    // 2. 登记侧：来源连接查不到 / 完全无连接指向，只记清单。
    let aliases: std::collections::HashSet<String> = if !has_connections_table(&conn) {
        std::collections::HashSet::new()
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT analysis_alias FROM connections
                  WHERE analysis_alias IS NOT NULL AND analysis_alias <> ''",
            )
            .map_err(|error| format!("读连接标识失败：{error}"))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| format!("读连接标识失败：{error}"))?;
        rows.collect::<Result<std::collections::HashSet<_>, _>>()
            .map_err(|error| format!("读连接标识失败：{error}"))?
    };
    for row in crate::persistence::attach_sources::list(&conn)
        .map_err(|error| format!("读登记表失败：{error}"))?
    {
        if row.conn_kind != "conn" {
            continue;
        }
        match row.conn_id.as_deref() {
            Some(conn_id) => {
                if connection_attach_info(&conn, conn_id).is_err() {
                    tracing::warn!(alias = %row.alias, conn_id = %conn_id,
                        "登记对账：这一行的来源连接查不到（连接可能已删）");
                    report.broken.push(row.alias);
                }
            }
            None if !aliases.contains(&row.alias) => {
                tracing::warn!(alias = %row.alias, "登记对账：这一行没有连接指向（手写连接串或旧数据）");
                report.unlinked.push(row.alias);
            }
            None => {}
        }
    }
    Ok(report)
}

/// 一条连接在登记行里要落的「类型 + AS 前连接串」。
struct AttachInfo {
    data_type: String,
    attach_before: String,
}

/// 连接记录的基本字段（`driver, host, port, username, database`）。
type ConnFields = (
    String,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<String>,
);

/// `port` 在两张表里都可能是 TEXT（真实机上全局连接就是空串 / 字符串存端口）：
/// 按值取再转，别让一条坏类型把整条源挡掉。
fn port_value(value: rusqlite::types::Value) -> Option<i64> {
    use rusqlite::types::Value;
    match value {
        Value::Integer(number) => Some(number),
        Value::Real(number) => Some(number as i64),
        Value::Text(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// 从一行里取 (driver, host, port, username, database)——两张表列名一致、顺序一致。
fn conn_fields_of(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConnFields> {
    Ok((
        row.get::<_, String>(0)?,
        row.get::<_, Option<String>>(1)?,
        port_value(row.get::<_, rusqlite::types::Value>(2)?),
        row.get::<_, Option<String>>(3)?,
        row.get::<_, Option<String>>(4)?,
    ))
}

/// 从连接信息表读基本字段并按驱动拼 AS 前（口令不在串里：只进 `keys_enc`，由 SECRET 供）。
///
/// **作用域按连接 id 走，不按"哪张表好查"走**（2026-12-21 用户指出只处理了项目级连接）：
/// - 项目级 `P_*`（以及项目库里的其它 id）→ 项目库 `.RSmeta/project.db` 的 `connections`；
/// - 全局 `G_*` → 全局库 `global.db` 的 `global_connections`（会话里也已经这样解析：
///   `nav_runtime::resolve_source_target` 同一分派规则）。
///
/// 先查项目库、再查全局库：同一个 id 两处都在时以项目库为准（项目覆盖全局，与连接列表
/// `load_connections_for_scope` 的合并顺序一致）。
fn connection_attach_info(
    conn: &rusqlite::Connection,
    conn_id: &str,
) -> Result<AttachInfo, String> {
    let fields = project_conn_fields(conn, conn_id)?
        .or(global_conn_fields(conn_id)?)
        .ok_or_else(|| format!("连接不存在：{conn_id}"))?;
    let (driver, host, port, username, database) = fields;

    let driver_lc = driver.to_lowercase();
    let data_type = if driver_lc.starts_with("mysql") {
        "mysql"
    } else if driver_lc.starts_with("postgres") || driver_lc.starts_with("pg") {
        "postgres"
    } else if driver_lc.starts_with("oracle") || driver_lc.starts_with("ora") {
        "oracle"
    } else if driver_lc.starts_with("duckdb") {
        "duckdb"
    } else if driver_lc.starts_with("sqlite") {
        "sqlite"
    } else {
        return Err(format!("这个驱动挂不进 DuckDB，不能登记为分析源：{driver}"));
    }
    .to_string();

    let host = host.unwrap_or_default();
    let port = port.map(|value| value.to_string()).unwrap_or_default();
    let username = username.unwrap_or_default();
    let database = database.unwrap_or_default();
    let attach_before = match data_type.as_str() {
        "postgres" => format!(
            "host={host} port={port} user={username} dbname={database}"
        ),
        "mysql" => format!(
            "host={host} port={port} user={username} database={database}"
        ),
        "oracle" => format!(
            "host={host} port={port} user={username} service_name={database}"
        ),
        _ => database,
    };
    Ok(AttachInfo {
        data_type,
        attach_before,
    })
}

/// 项目库里有没有 `connections` 表（还没跑过迁移的裸项目 → 只有登记表）。
fn has_connections_table(conn: &rusqlite::Connection) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'connections')",
        [],
        |row| row.get(0),
    )
    .unwrap_or(false)
}

/// 项目库 `connections` 里的一条（没有表 / 没有这行 → `None`）。
fn project_conn_fields(
    conn: &rusqlite::Connection,
    conn_id: &str,
) -> Result<Option<ConnFields>, String> {
    use rusqlite::OptionalExtension;

    if !has_connections_table(conn) {
        return Ok(None);
    }
    conn.query_row(
        "SELECT driver, host, port, username, database FROM connections WHERE id = ?1",
        [conn_id],
        conn_fields_of,
    )
    .optional()
    .map_err(|error| format!("读连接失败：{error}"))
}

/// 全局库 `global_connections` 里的一条（没有库 / 没有表 / 没有这行都算 `None`）。
///
/// 只读打开：登记是项目库的写操作，不碰全局库；打不开就当作"没有这条连接"，
/// 由调用方把原因落到界面上（全局库还没初始化时这是正常状态）。
fn global_conn_fields(conn_id: &str) -> Result<Option<ConnFields>, String> {
    use rusqlite::{OpenFlags, OptionalExtension};

    if !conn_id.starts_with("G_") {
        return Ok(None);
    }
    let path = match crate::persistence::get_global_db_path() {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!("读全局连接：解析全局库路径失败：{error}");
            return Ok(None);
        }
    };
    if !path.is_file() {
        return Ok(None);
    }
    let opened = rusqlite::Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| format!("打开全局库失败：{error}"))?;
    opened
        .query_row(
            "SELECT driver, host, port, username, database FROM global_connections WHERE id = ?1",
            [conn_id],
            conn_fields_of,
        )
        .optional()
        .map_err(|error| format!("读全局连接失败：{error}"))
}

#[cfg(test)]
mod tests {
    //! 「加速档有值 ⇒ 登记表有行」这条不变式的两个方向（2026-12-21 用户指出缺口后补）。
    //!
    //! 只用临时项目根 + 项目库，不起 GUI、不连库。

    use super::*;
    use rusqlite::params;

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "rds_registration_{tag}_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("建临时项目根");
        root
    }

    /// 造一条连接（`analysis_alias` 非空 = 加速档有值）。
    fn seed_connection(root: &std::path::Path, id: &str, name: &str, alias: Option<&str>) {
        let conn = crate::persistence::analysis_sources::open_in_project(root).expect("项目库");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS connections (
                id TEXT PRIMARY KEY,
                name TEXT,
                driver TEXT,
                host TEXT,
                port INTEGER,
                username TEXT,
                database TEXT,
                analysis_alias TEXT,
                updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
            );",
        )
        .expect("造连接表");
        conn.execute(
            "INSERT INTO connections (id, name, driver, host, port, username, database, analysis_alias)
             VALUES (?1, ?2, 'postgres_native', '10.0.0.9', 5432, 'rds', 'shop', ?3)",
            params![id, name, alias],
        )
        .expect("插连接");
    }

    fn rows(root: &std::path::Path) -> Vec<crate::persistence::attach_sources::AttachSourceRow> {
        let conn = crate::persistence::analysis_sources::open_in_project(root).expect("项目库");
        crate::persistence::attach_sources::list(&conn).expect("读登记表")
    }

    #[test]
    fn a_marked_alias_without_a_row_is_backfilled_to_that_alias() {
        let root = temp_root("backfill");
        // 标识有值、登记行不在（手工改库 / 上次写一半）：这正是旧判据补不回来的形状。
        seed_connection(&root, "P_conn_1", "销售", Some("P_conn_1"));
        assert!(rows(&root).is_empty(), "前提：登记表里还没有行");

        let added = ensure_conn_registered(&root, "P_conn_1", "销售").expect("补行");
        assert_eq!(added.as_deref(), Some("P_conn_1"), "补出来的别名应取标识值");

        let saved = rows(&root);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].alias, "P_conn_1");
        assert_eq!(saved[0].display_name, "销售");
        assert_eq!(saved[0].data_type, "postgres");
        assert_eq!(saved[0].conn_kind, "conn");
        assert_eq!(
            saved[0].attach_before,
            "host=10.0.0.9 port=5432 user=rds dbname=shop",
            "AS 前必须与加源同一套规则拼出来"
        );

        // 幂等：行在了就不再插第二行。
        assert_eq!(
            ensure_conn_registered(&root, "P_conn_1", "销售").expect("再跑一次"),
            None
        );
        assert_eq!(rows(&root).len(), 1);
    }

    #[test]
    fn a_connection_without_a_mark_gets_a_row_and_the_mark() {
        let root = temp_root("fresh");
        seed_connection(&root, "P_conn_2", "供应", None);

        assert_eq!(
            ensure_conn_registered(&root, "P_conn_2", "供应").expect("登记"),
            Some("P_conn_2".to_string()),
            "别名缺省 = 连接 id"
        );
        let conn = crate::persistence::analysis_sources::open_in_project(&root).expect("项目库");
        assert_eq!(
            crate::persistence::analysis_sources::analysis_alias_of(&conn, "P_conn_2").as_deref(),
            Some("P_conn_2"),
            "不变式：行在 ⇒ 标识有值"
        );
    }

    #[test]
    fn a_wanted_alias_lands_on_the_row_and_a_taken_one_is_refused() {
        let root = temp_root("wanted");
        seed_connection(&root, "P_conn_3", "订单", None);
        seed_connection(&root, "P_conn_4", "客户", None);

        // 向导第 2 步起的 catalog 名 = 这一行的别名（不再另分配）
        assert_eq!(
            ensure_conn_registered_as(&root, "P_conn_3", "订单", Some("shop"))
                .expect("按指定别名登记"),
            Some("shop".to_string())
        );
        let saved = rows(&root);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].alias, "shop");
        assert_eq!(saved[0].conn_id.as_deref(), Some("P_conn_3"));
        let conn = crate::persistence::analysis_sources::open_in_project(&root).expect("项目库");
        assert_eq!(
            crate::persistence::analysis_sources::analysis_alias_of(&conn, "P_conn_3").as_deref(),
            Some("shop"),
            "标识也要跟着写，两侧同一份"
        );

        // 撞名不自动加序号：`AS shop` 是用户写进 SQL 的标识符，悄悄变成 shop_2 更难查
        let err = ensure_conn_registered_as(&root, "P_conn_4", "客户", Some("shop"))
            .expect_err("别名已被占用");
        assert!(err.contains("shop"), "{err}");
        assert_eq!(rows(&root).len(), 1, "被拒时不能落下第二行");
    }

    #[test]
    fn reconcile_backfills_missing_rows_and_only_reports_unlinked_ones() {
        let root = temp_root("reconcile");
        seed_connection(&root, "P_conn_a", "A", Some("a_alias"));
        seed_connection(&root, "P_conn_b", "B", None);
        // 手写连接串的登记行：没有连接指向，属于合法行（只报不删）。
        {
            let conn = crate::persistence::analysis_sources::open_in_project(&root).expect("项目库");
            let mut row = crate::persistence::attach_sources::AttachSourceRow::draft(
                "src_manual",
                "manual",
            );
            row.display_name = "手写".into();
            row.data_type = "mysql".into();
            row.conn_kind = "conn".into();
            row.attach_before = "host=10.0.0.8 port=3306 user=root".into();
            crate::persistence::attach_sources::insert(&conn, &row).expect("插手写行");
        }

        let report = reconcile_project_sources(&root).expect("对账");
        assert_eq!(report.added, vec!["a_alias".to_string()]);
        assert_eq!(report.unlinked, vec!["manual".to_string()]);
        assert!(!report.is_clean());

        // B 没有标识，对账不替它做决定；只补了标识有值的那一条。
        let aliases: Vec<String> = rows(&root).into_iter().map(|row| row.alias).collect();
        assert_eq!(aliases, vec!["a_alias".to_string(), "manual".to_string()]);

        // 幂等：第二次对账不再补行，但 unlinked 仍如实报。
        let again = reconcile_project_sources(&root).expect("再对账");
        assert!(again.added.is_empty());
        assert_eq!(again.unlinked, vec!["manual".to_string()]);
        assert!(again.broken.is_empty(), "两条连接都在，没有查不到的来源");
    }

    #[test]
    fn a_global_connection_is_registered_from_the_global_db() {
        // 全局连接记录在 `<数据根>/data/system/global.db` 的 `global_connections`（测试构建是隔离根）。
        let global_path = crate::persistence::get_global_db_path().expect("全局库路径");
        {
            let global = rusqlite::Connection::open(&global_path).expect("打开全局库");
            global
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS global_connections (
                        id TEXT PRIMARY KEY,
                        name TEXT,
                        driver TEXT NOT NULL,
                        host TEXT,
                        port INTEGER,
                        database TEXT,
                        schema_name TEXT,
                        username TEXT,
                        password_encrypted TEXT,
                        options TEXT,
                        tags TEXT,
                        metadata_path TEXT,
                        is_active BOOLEAN DEFAULT 1,
                        created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
                        updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
                    );",
                )
                .expect("造全局连接表");
            global
                .execute(
                    "INSERT OR REPLACE INTO global_connections
                        (id, name, driver, host, port, database, username)
                     VALUES ('G_conn_geo', '地理', 'postgres_native', '10.1.2.3', 5432, 'geo', 'geo_user')",
                    [],
                )
                .expect("插全局连接");
        }

        let root = temp_root("global");
        assert_eq!(
            ensure_conn_registered(&root, "G_conn_geo", "地理").expect("登记全局连接"),
            Some("G_conn_geo".to_string()),
            "全局连接的别名缺省同样是连接 id"
        );
        let saved = rows(&root);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].data_type, "postgres");
        assert_eq!(
            saved[0].attach_before,
            "host=10.1.2.3 port=5432 user=geo_user dbname=geo",
            "AS 前要与项目级连接同一套规则拼（网络参数都得在这行里）"
        );
        assert_eq!(
            saved[0].conn_id.as_deref(),
            Some("G_conn_geo"),
            "行要记住来源连接：全局连接在项目库没有 051 那列可写"
        );

        // 幂等：行在就不再插
        assert_eq!(
            ensure_conn_registered(&root, "G_conn_geo", "地理").expect("再跑一次"),
            None
        );
        assert_eq!(rows(&root).len(), 1);

        // 对账认得它：来源连接能解析，不报 broken/unlinked
        let report = reconcile_project_sources(&root).expect("对账");
        assert!(report.is_clean(), "{report:?}");

        // 撤登记：行删掉、不因项目库没有这条连接而报错
        deregister_conn(&root, "G_conn_geo").expect("撤登记");
        assert!(rows(&root).is_empty());
    }

    #[test]
    fn a_global_file_connection_is_registered_as_a_dbfile_row() {
        // 真实机上全局连接里就有 sqlite / duckdb 两种"连接"（`database` 字段是库文件路径）：
        // 它们要登记成 dbfile 行（路径进 AS 前），而不是 conn 行。
        let global_path = crate::persistence::get_global_db_path().expect("全局库路径");
        {
            let global = rusqlite::Connection::open(&global_path).expect("打开全局库");
            global
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS global_connections (
                        id TEXT PRIMARY KEY, name TEXT, driver TEXT NOT NULL,
                        host TEXT, port INTEGER, database TEXT, schema_name TEXT,
                        username TEXT, password_encrypted TEXT, options TEXT, tags TEXT,
                        metadata_path TEXT, is_active BOOLEAN DEFAULT 1,
                        created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
                        updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
                    );",
                )
                .expect("造全局连接表");
            global
                .execute(
                    "INSERT OR REPLACE INTO global_connections
                        (id, name, driver, host, port, database, username)
                     VALUES ('G_conn_sample_sqlite', '示例 SQLite', 'sqlite', '', '', 'D:/samples/sample.sqlite', '')",
                    [],
                )
                .expect("插全局 sqlite 连接");
        }

        let root = temp_root("global_file");
        assert_eq!(
            ensure_conn_registered(&root, "G_conn_sample_sqlite", "示例 SQLite").expect("登记"),
            Some("G_conn_sample_sqlite".to_string())
        );
        let saved = rows(&root);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].data_type, "sqlite");
        assert_eq!(saved[0].conn_kind, "dbfile", "sqlite 连接就是库文件源");
        assert_eq!(saved[0].attach_before, "D:/samples/sample.sqlite");
        assert_eq!(saved[0].cred_id, None, "库文件源不持有凭据");
        assert_eq!(saved[0].conn_id.as_deref(), Some("G_conn_sample_sqlite"));
    }

    #[test]
    fn reconcile_reports_rows_whose_source_connection_is_gone() {
        let root = temp_root("broken");
        {
            let conn = crate::persistence::analysis_sources::open_in_project(&root).expect("项目库");
            let mut row = crate::persistence::attach_sources::AttachSourceRow::draft(
                "src_orphan",
                "orphan",
            );
            row.data_type = "postgres".into();
            row.conn_kind = "conn".into();
            row.conn_id = Some("G_conn_gone".into());
            row.attach_before = "host=10.0.0.1 port=5432 user=x dbname=y".into();
            crate::persistence::attach_sources::insert(&conn, &row).expect("插手行");
        }
        let report = reconcile_project_sources(&root).expect("对账");
        assert_eq!(report.broken, vec!["orphan".to_string()]);
        assert!(report.unlinked.is_empty(), "有来源连接的行不算 unlinked");
        assert!(!report.is_clean());
        assert_eq!(rows(&root).len(), 1, "只报不删");
    }
}
