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
    let conn = crate::persistence::analysis_sources::open_in_project(project_root)
        .map_err(|error| format!("打开项目库失败：{error}"))?;
    // 判据换成连接信息表那一列（迁移 051）：非空 = 这条连接已写入分析源。
    //
    // **但标识不是行本身**（2026-12-21 用户口径：加速档有值 ⇒ 登记表必须有这行）：
    // 只看标识会让「标识有值、行丢了」（手工改库 / 写一半中断 / 旧数据）永远补不上。
    // 所以这里按标识**对齐**：行在 → 什么都不做；行不在 → 用标识里的别名补一行（不重分配，
    // 否则连接表那一列就跟登记行对不上了）。
    if let Some(alias) = crate::persistence::analysis_sources::analysis_alias_of(&conn, conn_id) {
        let registered = crate::persistence::attach_sources::list(&conn)
            .map_err(|error| format!("读登记表失败：{error}"))?
            .into_iter()
            .any(|row| row.alias == alias);
        if registered {
            return Ok(None);
        }
        let row = connection_row(&conn, conn_id, &alias, name)?;
        crate::persistence::attach_sources::insert(&conn, &row)
            .map_err(|error| format!("按标识补登记失败：{error}"))?;
        return Ok(Some(alias));
    }
    let taken = crate::persistence::attach_sources::taken_aliases(&conn, None)
        .map_err(|error| format!("读已有别名失败：{error}"))?;
    // 别名缺省就是连接 id（唯一且稳定）；只有被手工登记行占了才退回按名字派生的旧规则。
    let alias = if taken.iter().any(|existing| existing == conn_id) {
        crate::duckdb::federation::registry::default_alias(name, &taken)
    } else {
        conn_id.to_string()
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
/// 2. 删 `analysis_attach_sources` 对应行（连接标识 → 别名 → 行）；
/// 3. 清 `connections.analysis_alias` 标识。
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

    // 2. 连接标识 → 别名 → 登记行；标识已空说明早已撤过登记，幂等收尾。
    let Some(alias) = crate::persistence::analysis_sources::analysis_alias_of(&conn, conn_id)
    else {
        return Ok(());
    };
    let row = crate::persistence::attach_sources::list(&conn)
        .map_err(|error| format!("读登记表失败：{error}"))?
        .into_iter()
        .find(|candidate| candidate.alias == alias);
    if let Some(row) = row {
        crate::persistence::attach_sources::delete(&conn, &row.id)
            .map_err(|error| format!("摘除登记行失败：{error}"))?;
    }

    // 3. 清连接上的分析源标识。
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
    row.data_type = info.data_type;
    row.conn_kind = "conn".to_string();
    row.attach_before = info.attach_before;
    Ok(row)
}

/// 进项目时的一次对账（**只补、不删**）：让「连接开关有值 ⇒ 登记表有行」在读取侧也成立。
///
/// 两个方向：
/// - `analysis_alias` 有值但登记表缺行 → 按标识里的别名补一行（复用
///   [`ensure_conn_registered`]，于是手工改库、写一半中断留下的缺口下次进项目就自愈）；
/// - `conn_kind = conn` 的登记行没有任何连接指向（`unlinked`）：只报出来，**不删**——
///   连接串直接写在 `attach_before` 里的手写行本来就没有连接记录，删了就是替用户撤销决定。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ReconcileReport {
    /// 本次补出来的别名（按发现顺序）。
    pub added: Vec<String>,
    /// 没有连接指向的 `conn` 行别名（只报，不动）。
    pub unlinked: Vec<String>,
}

impl ReconcileReport {
    pub fn is_clean(&self) -> bool {
        self.added.is_empty() && self.unlinked.is_empty()
    }
}

pub fn reconcile_project_sources(project_root: &Path) -> Result<ReconcileReport, String> {
    let conn = crate::persistence::analysis_sources::open_in_project(project_root)
        .map_err(|error| format!("打开项目库失败：{error}"))?;

    // 1. 连接侧：标识有值的连接逐个对齐（借用先在作用域内结束，下面 ensure 会另开连接）。
    let marked: Vec<(String, String)> = {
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

    // 2. 登记侧：`conn` 行反向查不到连接，只记清单。
    let aliases: std::collections::HashSet<String> = {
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
        if row.conn_kind == "conn" && !aliases.contains(&row.alias) {
            tracing::warn!(alias = %row.alias, "登记对账：这一行没有连接指向（手写连接串或连接已删）");
            report.unlinked.push(row.alias);
        }
    }
    Ok(report)
}

/// 一条连接在登记行里要落的「类型 + AS 前连接串」。
struct AttachInfo {
    data_type: String,
    attach_before: String,
}

/// 从连接信息表读基本字段并按驱动拼 AS 前（口令不在串里：只进 `keys_enc`，由 SECRET 供）。
fn connection_attach_info(
    conn: &rusqlite::Connection,
    conn_id: &str,
) -> Result<AttachInfo, String> {
    use rusqlite::OptionalExtension;

    let (driver, host, port, username, database) = conn
        .query_row(
            "SELECT driver, host, port, username, database FROM connections WHERE id = ?1",
            [conn_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            },
        )
        .optional()
        .map_err(|error| format!("读连接失败：{error}"))?
        .ok_or_else(|| format!("连接不存在：{conn_id}"))?;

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
    }
}
