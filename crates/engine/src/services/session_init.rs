//! 会话初始化：Bootstrap SQL（刀 14，对齐 DBeaver「Initialization › Bootstrap SQL queries」）
//!
//! ## 与「查询前 SQL」的分工（两者不是一回事）
//!
//! | | 时机 | 在哪 |
//! | --- | --- | --- |
//! | Bootstrap SQL（本模块） | **每次建连成功后**执行一次（首连 + 每次重连） | `runtime.rs` 首连 / `ConnectionManager::reconnect_connection` 重连 |
//! | 查询前 SQL | **每条用户语句**下发前执行 | `sql_service::execute` 的非事务分支 |
//!
//! DBeaver 的对应物只有前者：`DBPConnectionBootstrap.initQueries` 是 `List<String>`，
//! 在 `AbstractExecutionContext#initContextBootstrap` 里按序执行，未勾 `ignoreErrors`
//! 时单条失败即抛 `DBCException`（整条连接失败）。我们照这个时机与失败策略，
//! 但**边界更严**（见下），因为在本产品里"连接配置能跑自由 SQL"等于开了一个绕过
//! 环境策略与写守卫的执行面。
//!
//! ## 白名单（这是本模块唯一的安全边界，别放宽）
//!
//! - 只放行会话设置类语句：`SET` / `USE` / `RESET` / `ALTER SESSION` / `PRAGMA`
//!   （后两者分别是 Oracle 与 SQLite 的会话级写法；只允许 `SET/USE` 会让这项在两个方言上
//!   变成一句也写不出来的死开关）；
//! - `SET GLOBAL` / `SET PERSIST` / `SET PERSIST_ONLY` 拒绝：那改的是服务器全局或落盘配置，
//!   超出"会话初始化"的语义，误点一下会影响同实例的其他使用者；
//! - `PRAGMA writable_schema` 拒绝：它直接改库文件结构，不是会话参数；
//! - 含 `rds_global` 的语句拒绝：与 `sql::guard` 同一口径（防本地 DuckDB 的默认目录
//!   被连接配置改到内部目录）；
//! - **白名单违规永远致命**：它不是运行时故障，是配置错误，勾了"忽略错误"也救不回来——
//!   真忽略掉只会让用户以为配好了、实际一句没执行。
//!
//! ## 运行时失败
//!
//! 单条执行出错时看 `advanced_options.session.bootstrap_ignore_errors`：勾了就
//! `warn` 继续下一条（DBeaver 的 Ignore SQL errors），没勾则整条连接失败并说明是第几条。
//!
//! ## 连接池边界（实测，不是推测）
//!
//! 本模块执行的是**建连当下那一条物理连接**的会话状态。DBeaver 每个连接会话只有一条
//! 物理连接，所以「建连后一次」等价于「整个会话都生效」；我们的 `DynDatabase` 里
//! SQLite（`crates/driver/src/native/sqlite_pool.rs` 的 pop / replenish）与 MySQL
//! （`mysql_async::Pool`）是连接池，后续 `db.query` 可能落在另一条连接上，此时
//! 连接级参数（如 `PRAGMA busy_timeout`）不跟过去——端到端探针里能复现：
//! 建连时写 `busy_timeout = 4321`，下一次查询读回旧值。
//! PostgreSQL / DuckDB 原生驱动是单连接（`Mutex<Client>` / `Arc<Mutex<Connection>>`），
//! 不存在这个落差。
//!
//! 因此：要「每条语句都生效」，用户应使用「查询前 SQL」（它在下发语句的同一条连接上执行）。
//! 页面 hint 已写明这条边界；不在此处偷偷 replay —— 那要按驱动补一次会话状态重放机制，
//! 属于另一刀的工程量（MySQL 只为默认 schema 做了 `replay_session_sql`）。

use crate::driver::traits::DynDatabase;
use crate::sql::SqlEngine;
use connection::model::SessionSettings;

/// 从连接配置里取出待执行的 Bootstrap 语句（按 `;` 切分、逐条过白名单，保序）。
///
/// 返回 `Ok(空 Vec)` = 没配（调用方什么都不做）。返回 `Err` = 配置非法，
/// 消息可直接展示给用户（含第几条、第几行、拒绝理由）。
pub fn bootstrap_statements(advanced_options: Option<&str>) -> Result<Vec<String>, String> {
    let settings = SessionSettings::from_advanced_options(advanced_options);
    let Some(text) = settings.bootstrap_sql.as_deref() else {
        return Ok(Vec::new());
    };

    let mut planned: Vec<String> = Vec::new();
    for statement in SqlEngine::split_statements(text) {
        let sql = statement.text(text).trim();
        if sql.is_empty() {
            continue;
        }
        check_allowed(sql).map_err(|reason| {
            format!(
                "Bootstrap SQL 第 {} 条（第 {} 行）不能执行：{reason}",
                planned.len() + 1,
                statement.line
            )
        })?;
        planned.push(sql.to_string());
    }
    Ok(planned)
}

/// 执行 Bootstrap SQL。返回实际执行的条数（`Ok(0)` = 没配）。
///
/// 白名单违规直接 `Err`（不管是否勾了忽略）；单条运行时失败按
/// `bootstrap_ignore_errors` 决定 `warn` 继续还是 `Err`。
pub async fn apply_bootstrap(
    db: &DynDatabase,
    advanced_options: Option<&str>,
) -> Result<usize, String> {
    let statements = bootstrap_statements(advanced_options)?;
    if statements.is_empty() {
        return Ok(0);
    }
    let ignore_errors =
        SessionSettings::from_advanced_options(advanced_options).bootstrap_ignore_errors;

    for (index, sql) in statements.iter().enumerate() {
        if let Err(error) = db.query(sql).await {
            let brief = one_line(sql);
            if ignore_errors {
                tracing::warn!(
                    statement = %brief,
                    error = %error,
                    "Bootstrap SQL 执行失败（连接配置里勾了「忽略 SQL 错误」，继续建连）"
                );
                continue;
            }
            return Err(format!(
                "Bootstrap SQL 第 {} 条执行失败：{}（{}）。\
                 若这句在目标库上本来就会失败，可在连接设置的「忽略 SQL 错误」里放过它。",
                index + 1,
                brief,
                error
            ));
        }
    }
    Ok(statements.len())
}

/// 单条语句的白名单判定（纯函数，可单测）。
///
/// 允许的是「各家的会话设置写法」，不是"看起来像配置"的任意 DDL/DML：
///
/// | 方言 | 会话设置写法 | 这里怎么处理 |
/// | --- | --- | --- |
/// | PG / MySQL / DuckDB | `SET x = y`、`RESET x`、`USE db` | 放行（`SET GLOBAL/PERSIST` 除外） |
/// | Oracle | `ALTER SESSION SET x = y` | 放行 `ALTER SESSION`；其他 `ALTER` 拒绝 |
/// | SQLite | `PRAGMA x = y` | 放行（`PRAGMA writable_schema` 除外：它能改库文件结构） |
fn check_allowed(sql: &str) -> Result<(), String> {
    if sql.to_ascii_lowercase().contains("rds_global") {
        return Err(
            "语句引用了内部目录 rds_global。连接配置不能改内部目录（与 SQL 写守卫同口径）"
                .to_string(),
        );
    }
    let (keyword, rest) = first_word(sql);
    let (second, _) = first_word(rest);
    match keyword.as_str() {
        "SET" => {
            if matches!(second.as_str(), "GLOBAL" | "PERSIST" | "PERSIST_ONLY") {
                return Err(format!(
                    "`SET {second}` 改的是服务器全局或落盘配置，不属于会话初始化；只允许改当前会话"
                ));
            }
            Ok(())
        }
        // Oracle：会话级设置只有 `ALTER SESSION SET`，其余 `ALTER`（表 / 用户 / 系统）都不是会话初始化
        "ALTER" => {
            if second == "SESSION" {
                Ok(())
            } else {
                Err(format!(
                    "`ALTER {second}` 不是会话级语句；只有 `ALTER SESSION SET` 属于会话初始化"
                ))
            }
        }
        // SQLite：等价于 `SET`；`writable_schema` 能直接改库文件结构，单独拦掉
        "PRAGMA" => {
            if second == "WRITABLE_SCHEMA" {
                Err("`PRAGMA writable_schema` 会改库文件结构，不属于会话初始化".to_string())
            } else {
                Ok(())
            }
        }
        "USE" | "RESET" => Ok(()),
        "" => Err("语句是空的（只有注释或空白）".to_string()),
        other => Err(format!(
            "只允许会话设置类语句（SET / USE / RESET / ALTER SESSION / PRAGMA），这条是 `{other}`"
        )),
    }
}

/// 取首个关键字（大写）与它之后剩下的原文；跳过前导空白、`--` 行注释、`/* */` 块注释。
fn first_word(sql: &str) -> (String, &str) {
    let bytes = sql.as_bytes();
    let mut i = 0usize;
    loop {
        // 空白
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        // 行注释
        if bytes.get(i) == Some(&b'-') && bytes.get(i + 1) == Some(&b'-') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // 块注释
        if bytes.get(i) == Some(&b'/') && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i < bytes.len() && !(bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/')) {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        break;
    }
    let start = i;
    while i < bytes.len() && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
        i += 1;
    }
    (sql[start..i].to_ascii_uppercase(), &sql[i..])
}

/// 把多行语句压成一行并截断，只用于日志与错误消息（不改真正执行的 SQL）。
fn one_line(sql: &str) -> String {
    let flattened = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    if flattened.chars().count() <= 80 {
        return flattened;
    }
    let truncated: String = flattened.chars().take(80).collect();
    format!("{truncated}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 构造 `advanced_options`：走 serde_json，免得手写转义（引号、换行都要原样进去）
    fn raw(sql: &str) -> String {
        serde_json::json!({"session": {"bootstrap_sql": sql}}).to_string()
    }

    #[test]
    fn splits_in_order_and_skips_comment_only_segments() {
        let opts = raw("SET TIME ZONE 'UTC'; -- 注释段\n/* 块注释 */ ; USE \"sales\";");
        let planned = bootstrap_statements(Some(&opts)).expect("应当合法");
        assert_eq!(
            planned,
            vec![
                "SET TIME ZONE 'UTC'".to_string(),
                "USE \"sales\"".to_string()
            ]
        );
    }

    #[test]
    fn unset_or_blank_means_nothing_to_do() {
        assert!(bootstrap_statements(None).expect("无配置").is_empty());
        assert!(
            bootstrap_statements(Some(r#"{"session":{"pre_query_sql":"SET a=1"}}"#))
                .expect("只有查询前 SQL")
                .is_empty(),
            "查询前 SQL 不能被执行两次（它是另一条通道）"
        );
        assert!(
            bootstrap_statements(Some(&raw("   ")))
                .expect("空白")
                .is_empty()
        );
    }

    #[test]
    fn allows_session_settings_only() {
        for ok in [
            "SET search_path TO public",
            "SET TIME ZONE 'Asia/Shanghai'",
            "SET SESSION sql_mode = 'STRICT_TRANS_TABLES'",
            "USE analytics",
            "RESET search_path",
            // Oracle 的会话级写法、SQLite 的会话级写法：漏了这两条，这项在那边就是死开关
            "ALTER SESSION SET NLS_DATE_FORMAT = 'YYYY-MM-DD HH24:MI:SS'",
            "PRAGMA foreign_keys = ON",
            "  -- 前置注释\nSET work_mem = '64MB'",
        ] {
            assert!(
                bootstrap_statements(Some(&raw(ok))).is_ok(),
                "应当放行：{ok}"
            );
        }
    }

    #[test]
    fn rejects_global_state_and_non_session_statements() {
        // GLOBAL / PERSIST：改的是服务器，不是会话
        for bad in ["SET GLOBAL max_connections = 500", "SET PERSIST autocommit = 0"] {
            let err = bootstrap_statements(Some(&raw(bad))).expect_err("应当拒绝");
            assert!(err.contains("服务器全局"), "错误要说清原因：{err}");
        }
        // 自由 SQL 一律拒绝，且错误里带语句序号
        for bad in [
            "SELECT 1",
            "INSERT INTO t VALUES (1)",
            "ATTACH 'x.db'",
            "DROP TABLE t",
            "ALTER TABLE t ADD COLUMN c INT",
            "PRAGMA writable_schema = ON",
        ] {
            let err = bootstrap_statements(Some(&raw(bad))).expect_err("应当拒绝");
            assert!(
                err.contains("第 1 条"),
                "错误要指出第几条：{err}"
            );
        }
        // 内部目录
        let err = bootstrap_statements(Some(&raw("SET search_path TO rds_global")))
            .expect_err("应当拒绝");
        assert!(err.contains("rds_global"), "错误要点明内部目录：{err}");
    }

    #[test]
    fn violation_is_reported_with_its_position() {
        let opts = raw("SET TIME ZONE 'UTC'; SELECT 1");
        let err = bootstrap_statements(Some(&opts)).expect_err("第二条非法");
        assert!(err.contains("第 2 条"), "错误要指向违规的那条：{err}");
    }

    #[test]
    fn first_word_skips_comments_and_normalizes_case() {
        assert_eq!(first_word("set a = 1").0, "SET");
        assert_eq!(first_word("-- c\n  use db").0, "USE");
        assert_eq!(first_word("/* c */ Reset all").0, "RESET");
        assert_eq!(first_word("   ").0, "");
    }

    #[test]
    fn one_line_flattens_and_truncates() {
        assert_eq!(one_line("SET a = 1;\n  SET b = 2"), "SET a = 1; SET b = 2");
        let long = format!("SET x = '{}'", "y".repeat(200));
        let brief = one_line(&long);
        assert!(brief.chars().count() <= 81, "截断后不该过长：{}", brief.chars().count());
        assert!(brief.ends_with('…'));
    }
}