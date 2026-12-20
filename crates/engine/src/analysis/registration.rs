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
    if crate::persistence::analysis_sources::analysis_alias_of(&conn, conn_id).is_some() {
        return Ok(None);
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
    let info = connection_attach_info(&conn, conn_id)?;
    let mut row = crate::persistence::attach_sources::AttachSourceRow::draft(
        format!("src_{}", uuid::Uuid::new_v4().simple()),
        alias.clone(),
    );
    row.display_name = name.to_string();
    row.data_type = info.data_type;
    row.conn_kind = "conn".to_string();
    row.attach_before = info.attach_before;
    crate::persistence::attach_sources::insert(&conn, &row)
        .map_err(|error| format!("登记失败：{error}"))?;
    // 不变式：登记表有这行 ⇒ 连接信息表那一列必须有值。
    crate::persistence::analysis_sources::set_analysis_alias(&conn, conn_id, Some(&alias))
        .map_err(|error| format!("写连接的分析源标识失败：{error}"))?;

    // 旧表这行只服务尚未切换的旧读者；第 3 刀随表一起删。
    let now = chrono::Utc::now().to_rfc3339();
    let legacy = crate::persistence::analysis_sources::AnalysisSourceRow {
        id: format!("src_{}", uuid::Uuid::new_v4().simple()),
        name: name.to_string(),
        kind: crate::persistence::analysis_sources::AnalysisSourceKind::Conn,
        connection_id: Some(conn_id.to_string()),
        path: None,
        alias: alias.clone(),
        mount_kind: crate::persistence::analysis_sources::AnalysisMountKind::Federation,
        created_at: now.clone(),
        updated_at: now,
    };
    crate::persistence::analysis_sources::insert(&conn, &legacy)
        .map_err(|error| format!("登记失败：{error}"))?;
    Ok(Some(alias))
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

/// 把**已加密**的凭据写进这条连接的登记行 / 清掉。
///
/// 明文只到 workbench 那一层为止（它用 `shared::crypto` 加解密）；engine 只当它是一串
/// 密文落库，不去理解它是什么。返回 `false` = 这条连接还没登记（先挂载 / 登记再存）。
pub fn set_conn_secret(
    project_root: &Path,
    conn_id: &str,
    secret_enc: Option<&str>,
) -> Result<bool, String> {
    let conn = crate::persistence::analysis_sources::open_in_project(project_root)
        .map_err(|error| format!("打开项目库失败：{error}"))?;
    crate::persistence::analysis_sources::set_secret(&conn, conn_id, secret_enc)
        .map_err(|error| format!("写凭据失败：{error}"))
}
