//! SQLite 数据库驱动实现
//!
//! 使用 `rusqlite`（官方 Rust 绑定）实现 `Database` trait。
//! SQLite 是嵌入式文件数据库，连接以 `Mutex<Connection>` 管理。
//!
//! ## 关键约束
//! - SQLite 不支持 schema 层级 — list_schemas 返回空 vec
//! - 查询结果转成 `RecordBatch` (Arrow) 返回（`sqlite_rows_to_arrow` 逐格转换，
//!   不是零拷贝：SQLite 的 `Value` 与 Arrow 的物理布局无关）
//! - 写操作使用 `query_row` 标记为只读检查（`is_read_only_sql`）

use std::sync::Arc;
use std::sync::Mutex;

use arrow::array::{ArrayRef, BinaryArray, Float64Array, Int64Array, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::utils::{
    SqlFlavor, affected_rows_result, is_read_only_sql as shared_is_read_only_sql, quote_identifier,
    returns_rows,
};
use crate::{
    ColumnDetail, ConstraintDetail, DataSourceMeta, Database, ForeignKeyRef, IndexDetail,
    Transaction,
};
use shared::error::{CoreError, DatabaseError};
use shared::models::{format_bytes_hex, ArrowBatch, QueryResult, Value};

/// 连接属性 → 开库动作（纯函数产物，可测）。
///
/// 键与取值都**白名单校验**后才拼成常量 SQL：属性值来自用户输入，直接拼串就是注入口。
/// 取值的允许集合就是 [`crate::property_spec`] 里 sqlite 条目声明的键。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SqlitePlan {
    /// 打开模式（`mode=ro|rw|rwc`）；`None` = rusqlite 默认（rwc）
    pub flags: Option<OpenFlags>,
    /// 要逐条执行的 PRAGMA
    pub pragmas: Vec<PlannedPragma>,
    /// 清单外的键：不执行（调用方记 warn）
    pub unknown: Vec<String>,
}

/// 一条待执行的 PRAGMA。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlannedPragma {
    /// 用户在属性页里写的键（含别名，报错时要说回他的名字）
    pub key: String,
    /// 规范名（`property_spec` 里的 key，也是 SQLite 认的名字）
    pub applied_as: &'static str,
    /// 设置语句
    pub sql: String,
    /// 应用后读回的语句 + 期望值（`None` = 不校验）
    pub verify: Option<(String, i64)>,
    /// 期望的直接回值（`journal_mode` 会回实际落下的模式）
    pub expect_text: Option<&'static str>,
}

/// 规划连接属性（不碰数据库，纯函数）。
///
/// 失败一律报错并带上键与值（本仓规矩：做不到就报错，不静默降级）——
/// 典型是 `journal_mode=wal` 写成了 `journal_mode=write`（写错了要看得见）。
pub(crate) fn plan_connection(
    props: &std::collections::HashMap<String, String>,
) -> Result<SqlitePlan, CoreError> {
    let mut plan = SqlitePlan {
        flags: None,
        pragmas: Vec::new(),
        unknown: Vec::new(),
    };

    // 按 key 排序后应用：HashMap 迭代顺序不定，顺序稳定才可复现（也让日志可读）
    let mut ordered: Vec<&String> = props.keys().collect();
    ordered.sort();
    for raw_key in ordered {
        let raw_value = &props[raw_key];
        let key = raw_key.trim();
        let value = raw_value.trim();
        // 别名（旧驼峰名）与规范名等价：应用时用规范名（见 `property_spec` 的 sqlite 条目）
        let canonical = match key.to_ascii_lowercase().as_str() {
            "mode" => "mode",
            "journal_mode" | "journalmode" => "journal_mode",
            "synchronous" => "synchronous",
            "busy_timeout" | "busytimeout" => "busy_timeout",
            "foreign_keys" | "foreignkeys" => "foreign_keys",
            "cache_size" | "cachesize" => "cache_size",
            "temp_store" | "tempstore" => "temp_store",
            _ => {
                plan.unknown.push(raw_key.clone());
                continue;
            }
        };

        match canonical {
            "mode" => plan.flags = Some(open_flags(value).map_err(|e| attr_err(key, value, e))?),
            "journal_mode" => {
                let literal = match value.to_ascii_lowercase().as_str() {
                    "delete" => "DELETE",
                    "truncate" => "TRUNCATE",
                    "persist" => "PERSIST",
                    "memory" => "MEMORY",
                    "wal" => "WAL",
                    "off" => "OFF",
                    _ => {
                        return Err(attr_err(
                            key,
                            value,
                            "只支持 delete / truncate / persist / memory / wal / off",
                        ));
                    }
                };
                plan.pragmas.push(PlannedPragma {
                    key: raw_key.clone(),
                    applied_as: "journal_mode",
                    sql: format!("PRAGMA journal_mode = {literal}"),
                    verify: None,
                    // 关键：PRAGMA journal_mode 会回**实际落下**的模式——
                    // `:memory:` 库上写 wal 会静默保持 memory，不比对就是假装配上了。
                    expect_text: Some(literal),
                });
            }
            "synchronous" => {
                let level = match value.to_ascii_lowercase().as_str() {
                    "off" | "0" => 0,
                    "normal" | "1" => 1,
                    "full" | "2" => 2,
                    "extra" | "3" => 3,
                    _ => {
                        return Err(attr_err(
                            key,
                            value,
                            "只支持 off / normal / full / extra（或 0-3）",
                        ));
                    }
                };
                plan.pragmas.push(pragma_with_readback(
                    raw_key,
                    "synchronous",
                    level.to_string(),
                    level,
                ));
            }
            "temp_store" => {
                let where_to = match value.to_ascii_lowercase().as_str() {
                    "default" | "0" => 0,
                    "file" | "1" => 1,
                    "memory" | "2" => 2,
                    _ => {
                        return Err(attr_err(
                            key,
                            value,
                            "只支持 default / file / memory（或 0-2）",
                        ));
                    }
                };
                plan.pragmas.push(pragma_with_readback(
                    raw_key,
                    "temp_store",
                    where_to.to_string(),
                    where_to,
                ));
            }
            "foreign_keys" => {
                let on = match value.to_ascii_lowercase().as_str() {
                    "1" | "true" | "on" | "yes" => 1,
                    "0" | "false" | "off" | "no" => 0,
                    _ => return Err(attr_err(key, value, "只支持 true/false（或 on/off、1/0）")),
                };
                plan.pragmas.push(PlannedPragma {
                    key: raw_key.clone(),
                    applied_as: "foreign_keys",
                    sql: format!(
                        "PRAGMA foreign_keys = {}",
                        if on == 1 { "ON" } else { "OFF" }
                    ),
                    verify: Some(("PRAGMA foreign_keys".to_string(), on)),
                    expect_text: None,
                });
            }
            "busy_timeout" => {
                let ms: i64 = value
                    .parse()
                    .map_err(|_| attr_err(key, value, "应是毫秒数（整数）"))?;
                if ms < 0 {
                    return Err(attr_err(key, value, "不能为负"));
                }
                plan.pragmas.push(pragma_with_readback(
                    raw_key,
                    "busy_timeout",
                    ms.to_string(),
                    ms,
                ));
            }
            "cache_size" => {
                let pages: i64 = value
                    .parse()
                    .map_err(|_| attr_err(key, value, "应是页数（负数 = KiB，如 -2000）"))?;
                // 不读回校验：SQLite 会按平台钳制 cache_size，读回值不等于写入值不代表没生效
                plan.pragmas.push(PlannedPragma {
                    key: raw_key.clone(),
                    applied_as: "cache_size",
                    sql: format!("PRAGMA cache_size = {pages}"),
                    verify: None,
                    expect_text: None,
                });
            }
            other => unreachable!("canonical 已穷举：{other}"),
        }
    }

    Ok(plan)
}

/// 带「应用后读回比对」的 PRAGMA（读回值可能被钳制/归一，比对不过就报错）。
fn pragma_with_readback(
    key: &str,
    applied_as: &'static str,
    literal: String,
    expect: i64,
) -> PlannedPragma {
    PlannedPragma {
        key: key.to_string(),
        applied_as,
        sql: format!("PRAGMA {applied_as} = {literal}"),
        verify: Some((format!("PRAGMA {applied_as}"), expect)),
        expect_text: None,
    }
}

/// `mode` → 打开标志（白名单：ro / rw / rwc）。
fn open_flags(mode: &str) -> Result<OpenFlags, &'static str> {
    let base = OpenFlags::default();
    match mode.to_ascii_lowercase().as_str() {
        "ro" => Ok(OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX),
        "rw" => Ok(base.difference(OpenFlags::SQLITE_OPEN_CREATE)),
        "rwc" => Ok(base),
        _ => Err("只支持 ro / rw / rwc"),
    }
}

/// 属性不合法的统一错误（带键与值，界面与日志都能定位）。
fn attr_err(key: &str, value: &str, reason: &str) -> CoreError {
    CoreError::database(DatabaseError::Driver {
        db_type: "sqlite".to_string(),
        operation: "driver_properties".to_string(),
        source: format!("属性 `{key} = {value}` 不合法：{reason}"),
    })
}

/// SQLite 数据库连接
///
/// 封装 `rusqlite::Connection`，以 `Arc<Mutex<Connection>>` 管理线程安全访问。
/// SQLite 是嵌入式文件数据库，不支持 schema 层级和网络连接。
///
/// # 字段
/// * `conn` - 由 Arc + Mutex 保护的 rusqlite 连接
/// * `server_version` - SQLite 版本号
pub struct SqliteDatabase {
    conn: Arc<Mutex<Connection>>,
    server_version: Option<String>,
    /// 事务门闩：`BEGIN TRANSACTION` 是**连接级状态**，事务期必须挡住其他入口，
    /// 否则它们会落进未提交事务。`rusqlite` 同步、`conn` 是 `std::Mutex`，
    /// guard 不能跨 `await` 持有，所以用一把独立的 tokio 门闩表达"事务占用中"。
    tx_gate: Arc<tokio::sync::Mutex<()>>,
    /// 事务句柄未 commit/rollback 就被丢弃时置位，下一次进入连接先补 `ROLLBACK`。
    tx_leaked: Arc<std::sync::atomic::AtomicBool>,
    /// 真取消句柄（A3）：`sqlite3_interrupt` 能中断另一线程上正在跑的语句。
    interrupt_handle: rusqlite::InterruptHandle,
}

impl SqliteDatabase {
    pub fn new(url: &str) -> Result<Self, CoreError> {
        Self::new_with_properties(url, &std::collections::HashMap::new())
    }

    /// 带**连接属性**开库：属性由本仓驱动侧落实（PRAGMA / 打开标志）。
    ///
    /// 属性键的允许集合与取值见 `driver::property_spec`（键 → 去向）与本文件的
    /// `plan_connection`（取值白名单）；清单外的键**不执行**（记 warn，由属性页如实标注）。
    /// 清单内的键**必须生效**：取值非法或读回不符 → 报错（不静默降级）。
    pub fn new_with_properties(
        url: &str,
        props: &std::collections::HashMap<String, String>,
    ) -> Result<Self, CoreError> {
        let path = if url.starts_with("sqlite://") {
            url.trim_start_matches("sqlite://")
        } else {
            url
        };
        let path = path.split('?').next().unwrap_or(path);

        if let Some(parent) = std::path::Path::new(path).parent()
            && !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    CoreError::database(DatabaseError::Driver {
                        db_type: "sqlite".to_string(),
                        operation: "create_directory".to_string(),
                        source: e.to_string(),
                    })
                })?;
            }

        let plan = plan_connection(props)?;
        let conn = match plan.flags {
            Some(flags) => Connection::open_with_flags(path, flags),
            None => Connection::open(path),
        }
        .map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "connect".to_string(),
                source: e.to_string(),
            })
        })?;

        apply_pragmas(&conn, &plan)?;
        if !plan.unknown.is_empty() {
            tracing::warn!(
                driver = "sqlite",
                keys = ?plan.unknown,
                "属性键不在支持清单里，未应用（属性页会标注「不认这个键」）"
            );
        }

        let server_version = conn
            .query_row("SELECT sqlite_version()", [], |row| row.get::<_, String>(0))
            .ok();
        let interrupt_handle = conn.get_interrupt_handle();
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            server_version,
            tx_gate: Arc::new(tokio::sync::Mutex::new(())),
            tx_leaked: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            interrupt_handle,
        })
    }

    pub fn from_connection(conn: Connection) -> Self {
        let interrupt_handle = conn.get_interrupt_handle();
        Self {
            conn: Arc::new(Mutex::new(conn)),
            server_version: None,
            tx_gate: Arc::new(tokio::sync::Mutex::new(())),
            tx_leaked: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            interrupt_handle,
        }
    }

    /// 进入连接：先拿事务门闩（事务期会被一直挡住），再补掉上一次遗留的未提交事务。
    ///
    /// 返回的 guard 必须在整次取数期间持有——drop 即代表"本次没用连接"。
    /// SQLite 在无事务态执行 `ROLLBACK` 会**报错**（不像 PG 只发 Notice），所以容忍并记 warn。
    async fn enter_connection(&self) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = Arc::clone(&self.tx_gate).lock_owned().await;
        if self
            .tx_leaked
            .swap(false, std::sync::atomic::Ordering::SeqCst)
            && let Ok(conn) = self.conn.lock()
                && let Err(e) = conn.execute("ROLLBACK", []) {
                    tracing::warn!(target: "sqlite", "回滚遗留事务失败: {}", e);
                }
        gate
    }
}

/// 某张表的主键列（SQLite 的 `foreign_key_list.to` 允许为空 —— 那时引用的是对方的整条主键）。
///
/// 复合主键取**序号最小的那一列**：多列主键的配对要按列序做，本函数不猜。
fn primary_key_column(conn: &Connection, table: &str) -> Option<String> {
    let quoted = quote_identifier(table, '"');
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({})", quoted))
        .ok()?;
    let mut rows = stmt.query([]).ok()?;
    let mut best: Option<(i32, String)> = None;
    while let Ok(Some(row)) = rows.next() {
        let name = row.get::<_, String>(1).ok()?;
        let pk = row.get::<_, i32>(5).ok()?;
        if pk > 0 && best.as_ref().is_none_or(|(rank, _)| pk < *rank) {
            best = Some((pk, name));
        }
    }
    best.map(|(_, name)| name)
}

/// 逐条应用 PRAGMA 并**读回校验**（做不到就报错，不静默降级）。
///
/// 两种校验：
/// - `expect_text`：PRAGMA 自己的回值（`journal_mode` 会回实际落下的模式——
///   `:memory:` 库上写 `wal` 会静默保持 `memory`，不比对就是假装配上了）；
/// - `verify`：应用后再读一次（`synchronous` / `busy_timeout` / `foreign_keys` / `temp_store`）。
fn apply_pragmas(conn: &Connection, plan: &SqlitePlan) -> Result<(), CoreError> {
    let mut applied: Vec<&str> = Vec::new();
    for p in &plan.pragmas {
        // PRAGMA 走 `query_row`：会回值的拿得到（`journal_mode` 回文本、`busy_timeout` 回整数），
        // 不回值的报 `QueryReturnedNoRows`（也算成功）——所以回值要按**动态类型**读。
        let reply: Option<rusqlite::types::Value> =
            match conn.query_row(&p.sql, [], |row| row.get::<_, rusqlite::types::Value>(0)) {
                Ok(v) => Some(v),
                Err(rusqlite::Error::QueryReturnedNoRows) => None,
                Err(e) => {
                    return Err(pragma_err(&p.key, &p.sql, e.to_string()));
                }
            };

        if let Some(want) = p.expect_text {
            match reply.as_ref() {
                Some(rusqlite::types::Value::Text(got)) if got.eq_ignore_ascii_case(want) => {}
                Some(rusqlite::types::Value::Text(got)) => {
                    return Err(pragma_err(
                        &p.key,
                        &p.sql,
                        format!("引擎实际落下的值是 `{got}`（期望 `{want}`）——该库不支持这个取值"),
                    ));
                }
                other => {
                    return Err(pragma_err(
                        &p.key,
                        &p.sql,
                        format!("没有拿到预期回值（{other:?}）"),
                    ));
                }
            }
        }

        if let Some((read_sql, want)) = &p.verify {
            match conn.query_row(read_sql, [], |row| row.get::<_, i64>(0)) {
                Ok(got) if got == *want => {}
                Ok(got) => {
                    return Err(pragma_err(
                        &p.key,
                        &p.sql,
                        format!("读回值是 {got}（期望 {want}）——未生效"),
                    ));
                }
                Err(e) => return Err(pragma_err(&p.key, &p.sql, e.to_string())),
            }
        }

        applied.push(p.applied_as);
    }

    if !applied.is_empty() {
        tracing::info!(driver = "sqlite", applied = ?applied, "连接属性已应用（驱动侧 PRAGMA）");
    }
    Ok(())
}

fn pragma_err(key: &str, sql: &str, reason: String) -> CoreError {
    CoreError::database(DatabaseError::Driver {
        db_type: "sqlite".to_string(),
        operation: "driver_properties".to_string(),
        source: format!("属性 `{key}`（{sql}）应用失败：{reason}"),
    })
}

/// 只读语句判定：口径表在 [`crate::utils::is_read_only_sql`]（六个驱动共用一份）。
fn is_read_only_sql(sql: &str) -> bool {
    shared_is_read_only_sql(sql, SqlFlavor::Sqlite)
}

/// rusqlite 错误 → 引擎错误
///
/// `SqlInputError` 的 `Display` 会把 **SQL 原文与偏移拼进文本**（`{msg} in {sql} at offset {n}`）：
/// 位置埋在文本里、SQL 又重复一遍。分段抓取发给驱动的是**窗口包装**（`SELECT * FROM ( … )`），
/// 于是报错会把内部的 `rds_segment` 泄漏给用户，位置也会按错的坐标被解析。这里取出结构化的
/// 「消息 + 出错 token 的字节偏移」（`sqlite3_error_offset`，0 基、相对本次发出的 SQL），
/// 与 PG 两条路径同一口径；`offset` 为负表示拿不到位置。
fn sqlite_error(sql: &str, error: rusqlite::Error) -> CoreError {
    // 对象位置（表 / 列 / 约束）从消息文本里认：SQLite 的协议层没有字段，
    // 但文案很固定（`UNIQUE constraint failed: t.c` / `no such table: t` …），
    // 形态与样本见 `crate::error_location::sqlite`。
    //
    // **SqlInputError 要拿 `msg` 去解析**，不能用 `Display`：那边会把
    // ` in {sql} at offset {n}` 拼在消息后面（真机踩到：列名被解析成
    // `nope in SELECT nope FROM t at offset 7`）。
    if let rusqlite::Error::SqlInputError { msg, offset, .. } = &error {
        let location = crate::error_location::sqlite(msg);
        let mapped = DatabaseError::query(sql, msg.clone()).with_location(location);
        return CoreError::database(if *offset >= 0 {
            mapped.with_position(*offset as usize)
        } else {
            mapped
        });
    }
    let location = crate::error_location::sqlite(&error.to_string());
    CoreError::database(DatabaseError::query(sql, error.to_string()).with_location(location))
}

/// 写语句（不返回行）走 `Connection::execute`，拿**真实影响行数**（B5 / P0.6）
///
/// `Connection::execute` 对会返回行的语句会直接报错（“Execute returned results”），
/// 所以调用方必须先确认语句既不返回行、也不带 `RETURNING`。
fn execute_writing(
    conn: &Connection,
    sql: &str,
    params: &[rusqlite::types::Value],
) -> Result<QueryResult, CoreError> {
    let affected = conn
        .execute(sql, rusqlite::params_from_iter(params.iter()))
        .map_err(|e| sqlite_error(sql, e))?;
    Ok(affected_rows_result(affected as u64))
}

/// `Value` → rusqlite 参数（K8a：事务内外共用**唯一一份**映射）
///
/// 这就是 DBeaver 里 `DBDValueHandler` 的等价物——按类型挑 rusqlite 的原生值，
/// 值不经过文本。新增 `Value` 变体时只改这一处。
fn sqlite_param_values(params: &[Value]) -> Vec<rusqlite::types::Value> {
    params
        .iter()
        .map(|v| match v {
            Value::Null => rusqlite::types::Value::Null,
            Value::Bool(b) => rusqlite::types::Value::Integer(*b as i64),
            Value::Int(i) => rusqlite::types::Value::Integer(*i),
            Value::Float(f) => rusqlite::types::Value::Real(*f),
            Value::Text(s) => rusqlite::types::Value::Text(s.clone()),
            Value::Bytes(b) => rusqlite::types::Value::Blob(b.clone()),
        })
        .collect()
}

/// 事务外 / 事务内**同一份**执行体（K8a 抽取）
///
/// 抽出来的理由：`Database::query_with_params` 与 `Transaction::query*` 之前是两份
/// 拷贝（事务侧还不支持参数），任何一处改了取数口径另一处就漂。现在两者只差
/// 「谁持有连接」——这里统一处理写/查分流、参数绑定、0 行的列结构。
fn sqlite_execute_blocking(
    conn: Arc<Mutex<Connection>>,
    sql_owned: String,
    params: Vec<Value>,
) -> Result<QueryResult, CoreError> {
    let conn = conn.lock().map_err(|e| {
        CoreError::database(DatabaseError::Driver {
            db_type: "sqlite".to_string(),
            operation: "lock".to_string(),
            source: e.to_string(),
        })
    })?;

    let params_slice = sqlite_param_values(&params);

    // B5 / P0.6：不返回行的写语句走 `execute`，拿驱动的真实影响行数
    if !is_read_only_sql(&sql_owned) && !returns_rows(&sql_owned) {
        return execute_writing(&conn, &sql_owned, &params_slice);
    }

    let mut stmt = conn
        .prepare(&sql_owned)
        .map_err(|e| sqlite_error(&sql_owned, e))?;

    let columns: Vec<String> = stmt
        .column_names()
        .iter()
        .map(|name| name.to_string())
        .collect();
    let column_types = sqlite_column_decl_types(&stmt);

    let mut rows = match params_slice.len() {
        0 => stmt.query([]),
        1 => stmt.query([&params_slice[0]]),
        2 => stmt.query([&params_slice[0], &params_slice[1]]),
        3 => stmt.query([&params_slice[0], &params_slice[1], &params_slice[2]]),
        4 => stmt.query([
            &params_slice[0],
            &params_slice[1],
            &params_slice[2],
            &params_slice[3],
        ]),
        5 => stmt.query([
            &params_slice[0],
            &params_slice[1],
            &params_slice[2],
            &params_slice[3],
            &params_slice[4],
        ]),
        _ => {
            let params_refs: Vec<&dyn rusqlite::ToSql> = params_slice
                .iter()
                .take(16)
                .map(|v| v as &dyn rusqlite::ToSql)
                .collect();
            stmt.query(rusqlite::params_from_iter(params_refs))
        }
    }
    .map_err(|e| sqlite_error(&sql_owned, e))?;

    let mut row_data: Vec<Vec<rusqlite::types::Value>> = Vec::new();
    while let Ok(Some(row)) = rows.next() {
        let values: Vec<rusqlite::types::Value> = columns
            .iter()
            .enumerate()
            .map(|(i, _)| {
                row.get::<usize, rusqlite::types::Value>(i)
                    .unwrap_or(rusqlite::types::Value::Null)
            })
            .collect();
        row_data.push(values);
    }

    // `is_read_only` 如实填（出口层的历史记录据它分「返回行」与「影响行」）。
    let is_read_only = is_read_only_sql(&sql_owned);
    let row_count = row_data.len();

    let batch = if row_count > 0 {
        sqlite_rows_to_arrow(&columns, &row_data)?
    } else {
        return Ok(QueryResult::with_batches_and_types(
            columns,
            column_types,
            vec![],
            Some(is_read_only),
        ));
    };

    Ok(QueryResult::with_batches_and_types(
        columns,
        column_types,
        vec![batch],
        Some(is_read_only),
    ))
}

#[async_trait::async_trait]
impl Database for SqliteDatabase {
    async fn query(&self, sql: &str) -> Result<QueryResult, CoreError> {
        self.query_with_params(sql, vec![]).await
    }

    async fn query_with_params(
        &self,
        sql: &str,
        params: Vec<Value>,
    ) -> Result<QueryResult, CoreError> {
        let _gate = self.enter_connection().await;
        let conn = Arc::clone(&self.conn);
        let sql_owned = sql.to_string();
        tokio::task::spawn_blocking(move || sqlite_execute_blocking(conn, sql_owned, params))
            .await
            .map_err(|e| {
                CoreError::database(DatabaseError::Driver {
                    db_type: "sqlite".to_string(),
                    operation: "spawn_blocking".to_string(),
                    source: e.to_string(),
                })
            })?
    }

    /// B5a：SQLite 的真 push —— 只读到 `n+1` 行就停。
    ///
    /// 为什么不用「拼 `LIMIT n`」：那是改写用户 SQL（`WITH` / 窗口函数 /
    /// `ORDER BY ... LIMIT` 的语义都会被改坏），`FetchMode::SqlRewrite` 在契约里
    /// 已明确**不作为新增方案**。`Rows` 逐个 `step` 才是原生上限：SQLite 是进程内
    /// VM，`Rows` 一 drop 就不再 `step` 剩余行——停读就是真停。
    ///
    /// 本页走 `sqlite_rows_to_arrow`（不是 `PageRows::Values`）：首屏与全量必须用
    /// **同一套**列形状判定，否则 B4a 的保真只在「取完」那条路上成立。代价是分页时
    /// 列形状只按**本页**判：若前 n 行全是 INTEGER、后面才出现 REAL，两页的 Arrow
    /// 类型会不同（DBeaver 同样按页缩放，这是分页的固有可能）。
    ///
    /// `FetchOp::Next{offset}` 要跳过 `offset` 行——SQLite 没有游标，跳过的行仍需
    /// `step`。所以续取省的是**读取**，不省**扫描**；`scanned_hint` 如实报实扫行数。
    async fn execute_paged(
        &self,
        sql: &str,
        plan: &crate::fetch::FetchPlan,
        sink: &mut dyn crate::fetch::PageSink,
    ) -> Result<crate::fetch::Applied, CoreError> {
        use crate::fetch::{
            Applied, Consistency, Exhausted, FetchOp, LimitImpl, Page, PageRows, StopReason,
            declared_limit,
        };

        if sink.should_stop() {
            return Ok(Applied {
                // 一页都没取：没有「在哪一层停」这件事，报 `None` 而不是声称客户端停。
                limit: LimitImpl::None,
                truncated: false,
                exhausted: Exhausted::Unknown,
                scanned_hint: None,
                consistency: Consistency::Moving,
                stop: StopReason::Unstated,
            });
        }

        let (want, skip) = match plan.op {
            FetchOp::First => (u64::from(plan.limits.first_page.get()), 0u64),
            FetchOp::Next { offset } => (u64::from(plan.limits.page.get()), offset),
            // SQLite 的 `server_cursor = false`，所以 `Range` 退化成「跳 lo、读 hi-lo」，
            // 与 `Next` 等价；不假装有游标。
            FetchOp::Range { lo, hi } => (hi.saturating_sub(lo), lo),
        };

        let _gate = self.enter_connection().await;
        let conn = Arc::clone(&self.conn);
        let sql_owned = sql.to_string();

        let (columns, column_types, data, extra, scanned) = tokio::task::spawn_blocking(
            move || -> Result<(Vec<String>, Vec<String>, Vec<Vec<rusqlite::types::Value>>, bool, u64), CoreError> {
                let conn = conn.lock().map_err(|e| {
                    CoreError::database(DatabaseError::Driver {
                        db_type: "sqlite".to_string(),
                        operation: "lock".to_string(),
                        source: e.to_string(),
                    })
                })?;

                let mut stmt = conn
                    .prepare(&sql_owned)
                    .map_err(|e| sqlite_error(&sql_owned, e))?;
                let columns: Vec<String> = stmt
                    .column_names()
                    .iter()
                    .map(|name| name.to_string())
                    .collect();
                // SQLite 的**声明类型**（`Column::decl_type`）：表达式列 / 无类型列给空，
                // 那些位置如实留空（下游才知道"这一列没有类型可说"，而不是编一个）。
                // 注意它是"声明"不是"实际存储类"：`CREATE TABLE t(x DATE)` 存文本也报 `DATE`，
                // 这正是驱动该报的口径——类型是 schema 的事实，不是这一行碰巧存了什么。
                let column_types = sqlite_column_decl_types(&stmt);

                let mut rows = stmt.query([]).map_err(|e| sqlite_error(&sql_owned, e))?;
                let mut data: Vec<Vec<rusqlite::types::Value>> = Vec::new();
                let mut extra = false;
                let mut position = 0u64;

                while let Some(row) = rows.next().map_err(|e| sqlite_error(&sql_owned, e))? {
                    if position >= skip {
                        if (data.len() as u64) < want {
                            // 逐格 `row.get` 失败只可能是列越界（`columns` 与 `row` 同源，
                            // 正常不会），兜 `Null` 而不是让整页失败——与
                            // `query_with_params` 保持同一行为。
                            let values: Vec<rusqlite::types::Value> = columns
                                .iter()
                                .enumerate()
                                .map(|(i, _)| {
                                    row.get::<usize, rusqlite::types::Value>(i)
                                        .unwrap_or(rusqlite::types::Value::Null)
                                })
                                .collect();
                            data.push(values);
                        } else {
                            // 第 n+1 行读到了：这就是「自然到底」与否的唯一可靠判据。
                            extra = true;
                            position += 1;
                            break;
                        }
                    }
                    position += 1;
                }

                Ok((columns, column_types, data, extra, position))
            },
        )
        .await
        .map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "spawn_blocking".to_string(),
                source: e.to_string(),
            })
        })??;

        let n = data.len() as u64;
        let applied = Applied {
            // 声明值取能力表（`fetch::declared_limit`）：这里写死一个字面量，改表时就会
            // 出现「界面说服务端停、实际客户端停」两张皮。
            limit: declared_limit("sqlite"),
            truncated: extra,
            exhausted: if extra {
                Exhausted::No
            } else {
                Exhausted::Yes
            },
            scanned_hint: Some(scanned),
            // 续取 = 重新 `prepare` + 从头 `step`：期间有写入就可能重复/漏行。
            consistency: Consistency::Moving,
            // `extra` = 多读一行判到底：停下就是驱动/语句自己的上限，不是预算闸门。
            stop: if extra {
                StopReason::ServerLimit
            } else {
                StopReason::Exhausted
            },
        };

        // 0 行时与默认实现同形（`Values(空)`），不硬造一个 0 行的 `RecordBatch`
        // ——那会把「没有列」和「有列但没有行」混成一件事。
        let page_rows = if n == 0 {
            PageRows::Values(Vec::new())
        } else {
            PageRows::Arrow(vec![sqlite_rows_to_arrow(&columns, &data)?])
        };
        // `Flow::Stop` 只表示「消费方不要下一页」：本页已经推出去，事实照报。
        let _flow = sink.push(Page {
            columns,
            column_types,
            rows: page_rows,
            applied,
        });

        Ok(applied)
    }

    async fn query_with_cancel(
        &self,
        sql: &str,
        cancel_token: tokio_util::sync::CancellationToken,
    ) -> Result<QueryResult, CoreError> {
        let _gate = self.enter_connection().await;
        let conn = Arc::clone(&self.conn);
        let sql_owned = sql.to_string();
        let sql_for_error = sql.to_string();

        tokio::select! {
            result = tokio::task::spawn_blocking(move || {
                let conn = conn.lock().map_err(|e| CoreError::database(DatabaseError::Driver {
                    db_type: "sqlite".to_string(),
                    operation: "lock".to_string(),
                    source: e.to_string(),
                }))?;

                // B5 / P0.6：不返回行的写语句走 `execute`，拿驱动的真实影响行数
                if !is_read_only_sql(&sql_owned) && !returns_rows(&sql_owned) {
                    return execute_writing(&conn, &sql_owned, &[]);
                }

                let mut stmt = conn.prepare(&sql_owned)
                    .map_err(|e| sqlite_error(&sql_owned, e))?;

                let columns: Vec<String> = stmt.column_names()
                    .iter()
                    .map(|name| name.to_string())
                    .collect();

                let mut rows = stmt.query([])
                    .map_err(|e| sqlite_error(&sql_owned, e))?;

                let mut row_data: Vec<Vec<rusqlite::types::Value>> = Vec::new();
                while let Ok(Some(row)) = rows.next() {
                    let values: Vec<rusqlite::types::Value> = columns.iter().enumerate()
                        .map(|(i, _)| {
                            row.get::<usize, rusqlite::types::Value>(i).unwrap_or(rusqlite::types::Value::Null)
                        })
                        .collect();
                    row_data.push(values);
                }

                // `is_read_only` 如实填（出口层的历史记录据它分「返回行」与「影响行」）。
                let is_read_only = is_read_only_sql(&sql_owned);
                let row_count = row_data.len();

                let batch = if row_count > 0 {
                    sqlite_rows_to_arrow(&columns, &row_data)?
                } else {
                    return Ok(QueryResult::with_batches(
                        columns,
                        vec![],
                        Some(is_read_only),
                    ));
                };

                Ok(QueryResult::with_batches(columns, vec![batch], Some(is_read_only)))
            }) => {
                result.map_err(|e| CoreError::database(DatabaseError::query(
                    &sql_for_error,
                    format!("Task panicked: {}", e),
                )))?
            }
            _ = cancel_token.cancelled() => {
                // A3：真取消。`sqlite3_interrupt` 从任意线程打断另一线程上正在跑的语句，
                // 阻塞线程里的 `Rows::next` 会以 SQLITE_INTERRUPT 失败（不是继续扫完）。
                self.interrupt_handle.interrupt();
                Err(CoreError::database(DatabaseError::Query {
                    sql: sql_for_error,
                    reason: crate::traits::CANCELLED_BY_CLIENT_REASON.to_string(),
                    position: None,
                    location: None,
                }))
            }
        }
    }

    async fn begin_transaction(&self) -> Result<Box<dyn Transaction>, CoreError> {
        // 事务是**连接级状态**：门闩在这里拿到并移进事务句柄，commit/rollback 成功后释放。
        let gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;

        conn.execute("BEGIN TRANSACTION", []).map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "begin_transaction".to_string(),
                source: e.to_string(),
            })
        })?;
        drop(conn);

        Ok(Box::new(SqliteTransaction::new(
            Arc::clone(&self.conn),
            Arc::clone(&self.tx_leaked),
            gate,
        )))
    }

    fn meta(&self) -> DataSourceMeta {
        DataSourceMeta {
            server_version: self.server_version.clone(),
            ..DataSourceMeta::sqlite()
        }
    }

    async fn ping(&self) -> Result<(), CoreError> {
        let _gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;
        conn.query_row("SELECT 1", [], |_| Ok(()))
            .map_err(|e| CoreError::database(DatabaseError::query("SELECT 1", e.to_string())))?;
        Ok(())
    }

    async fn list_catalogs(&self) -> Result<Vec<String>, CoreError> {
        Ok(vec!["main".to_string()])
    }

    async fn list_tables(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
    ) -> Result<Vec<crate::NodeInfo>, CoreError> {
        let _gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;

        let mut stmt = conn
            .prepare(
                "SELECT name, type FROM sqlite_master \
                 WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' \
                 ORDER BY name",
            )
            .map_err(|e| CoreError::database(DatabaseError::query("list_tables", e.to_string())))?;

        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| CoreError::database(DatabaseError::query("list_tables", e.to_string())))?;

        let mut objects = Vec::new();
        for row in rows {
            match row {
                Ok((name, obj_type)) => {
                    let kind = match obj_type.as_str() {
                        "view" => crate::SchemaObjectKind::View,
                        _ => crate::SchemaObjectKind::Table,
                    };
                    objects.push(crate::NodeInfo::new(name, kind));
                }
                Err(e) => {
                    tracing::warn!("SQLite list_tables row error: {}", e);
                }
            }
        }

        Ok(objects)
    }

    async fn list_columns(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
        table: &str,
    ) -> Result<Vec<ColumnDetail>, CoreError> {
        let _gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;

        let quoted = quote_identifier(table, '"');
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({})", quoted))
            .map_err(|e| {
                CoreError::database(DatabaseError::query("list_columns", e.to_string()))
            })?;

        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i32>(0)?,            // cid
                    row.get::<_, String>(1)?,         // name
                    row.get::<_, String>(2)?,         // type
                    row.get::<_, i32>(3)?,            // notnull
                    row.get::<_, Option<String>>(4)?, // dflt_value
                    row.get::<_, i32>(5)?,            // pk
                ))
            })
            .map_err(|e| {
                CoreError::database(DatabaseError::query("list_columns", e.to_string()))
            })?;

        // 外键：`PRAGMA foreign_key_list` 一次给全表（id, seq, 目标表, 本表列, 目标列, …）。
        // 同一个 id 的多行 = 复合外键 —— 那种**只标记、不给目标**：目标要按列序配对，
        // 与四个网络驱动同口径（见 `utils::PG_TABLE_DETAIL_SQL` 的说明）。
        let mut fk_rows: Vec<(i64, String, String, Option<String>)> = Vec::new();
        if let Ok(mut fk_stmt) = conn.prepare(&format!("PRAGMA foreign_key_list({})", quoted))
            && let Ok(fk_mapped) = fk_stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,            // id
                    row.get::<_, String>(2)?,         // 被引用表
                    row.get::<_, String>(3)?,         // 本表列
                    row.get::<_, Option<String>>(4)?, // 被引用列（可空 = 隐式指对方主键）
                ))
            }) {
                fk_rows.extend(fk_mapped.flatten());
            }
        let mut fk_count: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
        for (id, _, _, _) in &fk_rows {
            *fk_count.entry(*id).or_default() += 1;
        }
        // 单列外键 → 目标；复合外键 → 只进 `fk_members`（列上标「是外键」，不标引到哪）
        let mut fk_map: std::collections::HashMap<String, ForeignKeyRef> =
            std::collections::HashMap::new();
        let mut fk_members: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (id, ref_table, from_col, ref_col) in &fk_rows {
            fk_members.insert(from_col.clone());
            if fk_count.get(id).copied().unwrap_or(0) != 1 {
                continue;
            }
            let target = match ref_col.clone() {
                Some(col) => col,
                // `to` 为空 = 引用对方的整条主键：去问它（多列主键取序号最小的那列）
                None => match primary_key_column(&conn, ref_table) {
                    Some(col) => col,
                    None => continue,
                },
            };
            fk_map.insert(
                from_col.clone(),
                ForeignKeyRef {
                    table: ref_table.clone(),
                    column: target,
                },
            );
        }

        let mut columns = Vec::new();
        for row in rows {
            match row {
                Ok((cid, name, col_type, notnull, default_val, pk)) => {
                    let references = fk_map.remove(&name);
                    let is_foreign_key = references.is_some() || fk_members.contains(&name);
                    columns.push(ColumnDetail {
                        name,
                        data_type: col_type,
                        nullable: notnull == 0,
                        is_primary_key: pk > 0,
                        is_foreign_key,
                        references,
                        // cid 从 0 起，对外统一 **1 基**（与 information_schema 同口径）
                        ordinal: u32::try_from(cid + 1).unwrap_or(0),
                        default_value: default_val,
                        comment: None,
                        // SQLite 无原生标识 / 排序规则概念：INTEGER PRIMARY KEY 是
                        // rowid 别名（隐式自增），但不表标识生成方式，一律填保守值。
                        is_identity: false,
                        identity_generation: None,
                        collation: None,
                        extra: std::collections::HashMap::new(),
                    });
                }
                Err(e) => {
                    tracing::warn!("SQLite list_columns row error: {}", e);
                }
            }
        }

        Ok(columns)
    }

    /// 表的汇总事实：本轮只给 `index_count`（与导航「索引」分区**同源**：
    /// `PRAGMA index_list`，含 `sqlite_autoindex_*` 隐式索引）。
    ///
    /// `row_count` 故意留 `None`：SQLite 没有统计目录，唯一拿真数的手段是全表
    /// `SELECT COUNT(*)`；本仓是本地文件库，几十万行就能把属性面板卡住。
    /// 上层对 `None` 显示「—」，比显示一个卡死的结果好。
    async fn table_facts(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
        table: &str,
    ) -> Result<Option<crate::TableFacts>, CoreError> {
        let _gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;

        // PRAGMA 对不存在的表只是返回 0 行，看不出「表不存在」；先判存在，
        // 免得把「没有这张表」当成「0 个索引」。
        let exists: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master \
                  WHERE type IN ('table', 'view') AND name = ?1",
                [table],
                |row| row.get(0),
            )
            .map_err(|e| {
                CoreError::database(DatabaseError::query("table_facts_exists", e.to_string()))
            })?;
        if exists == 0 {
            return Ok(None);
        }

        let quoted = quote_identifier(table, '"');
        let mut stmt = conn
            .prepare(&format!("PRAGMA index_list({})", quoted))
            .map_err(|e| {
                CoreError::database(DatabaseError::query("table_facts_indexes", e.to_string()))
            })?;
        let count = stmt
            .query_map([], |_row| Ok(()))
            .map_err(|e| {
                CoreError::database(DatabaseError::query(
                    "table_facts_indexes_query",
                    e.to_string(),
                ))
            })?
            .count();

        Ok(Some(crate::TableFacts {
            index_count: Some(count as u32),
            row_count: None,
        }))
    }

    /// 列举表的所有索引
    ///
    /// SQLite 通过 PRAGMA index_list(table) 获取索引列表，
    /// 再通过 PRAGMA index_info(index) 获取每个索引的列名。
    async fn list_indexes(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
        table: &str,
    ) -> Result<Vec<IndexDetail>, CoreError> {
        let _gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;

        // PRAGMA index_list(table) 返回: seq, name, unique, origin, partial
        let quoted = quote_identifier(table, '"');
        let sql = format!("PRAGMA index_list({})", quoted);
        let mut stmt = conn.prepare(&sql).map_err(|e| {
            CoreError::database(DatabaseError::query("list_indexes", e.to_string()))
        })?;

        let index_rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i32>(0)?,    // seq
                    row.get::<_, String>(1)?, // name
                    row.get::<_, i32>(2)?,    // unique (1=unique, 0=not)
                    row.get::<_, String>(3)?, // origin (c/pk/u)
                ))
            })
            .map_err(|e| {
                CoreError::database(DatabaseError::query("list_indexes_query", e.to_string()))
            })?;

        let mut indexes = Vec::new();
        for index_row in index_rows {
            match index_row {
                Ok((_seq, name, unique, origin)) => {
                    // origin: "c"=user-created, "pk"=PRIMARY KEY, "u"=UNIQUE constraint
                    let is_primary = origin == "pk";

                    // 获取索引的列名
                    let info_sql = format!("PRAGMA index_info({})", quote_identifier(&name, '"'));
                    let mut col_stmt = conn.prepare(&info_sql).map_err(|e| {
                        CoreError::database(DatabaseError::query(
                            "list_indexes_info",
                            e.to_string(),
                        ))
                    })?;

                    let col_rows = col_stmt
                        .query_map([], |row| {
                            row.get::<_, String>(2) // name (seqno=0, cid=1, name=2)
                        })
                        .map_err(|e| {
                            CoreError::database(DatabaseError::query(
                                "list_indexes_info_query",
                                e.to_string(),
                            ))
                        })?;

                    let mut column_names = Vec::new();
                    for col_row in col_rows {
                        match col_row {
                            Ok(col_name) => column_names.push(col_name),
                            Err(e) => {
                                tracing::warn!("SQLite list_indexes column row error: {}", e);
                            }
                        }
                    }

                    if !column_names.is_empty() {
                        indexes.push(IndexDetail {
                            name,
                            table_name: table.to_string(),
                            column_names,
                            is_unique: unique != 0,
                            is_primary,
                            index_type: None,
                            comment: None,
                        });
                    }
                }
                Err(e) => {
                    tracing::warn!("SQLite list_indexes row error: {}", e);
                }
            }
        }

        Ok(indexes)
    }

    /// 列举约束（主键 / 外键 / 唯一）。
    ///
    /// 为什么必须补：本方法此前**没实现**，而 `MetadataBrowser::get_constraints` 是
    /// `self.list_constraints(...)` 的纯转发 → 落到 trait 默认空实现 →
    /// **属性面板的「约束」分区恒为空**（与已修的「序列 / 触发器被空实现遮蔽」同一形态）。
    ///
    /// SQLite 的三个来源各不相同（没有 `information_schema` 可用）：
    /// * 主键 —— `PRAGMA table_info` 的 `pk` 列（`> 0` 即属于主键，**值就是列序**，按它排）；
    /// * 外键 —— `PRAGMA foreign_key_list`（同一外键的多列共用一个 `id`，`seq` 是列序）；
    /// * 唯一 —— `PRAGMA index_list` 里 `origin = 'u'` 的自动索引（`c` 是用户建的普通索引、
    ///   `pk` 是主键，都不算约束）。
    ///
    /// **SQLite 不为约束存名字**：主键与外键的名称是本驱动**合成**的（`{表}_pkey` /
    /// `{表}_{列}_fkey`），只为在属性面板里有个可读标识；唯一约束用 SQLite 自己的自动索引名
    /// （`sqlite_autoindex_*`，那是真实存在的）。`CHECK` 要解析建表 SQL 才能拿到表达式，
    /// **有意不做**（宁可不显示，也不显示一个错的）。
    async fn list_constraints(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
        table: &str,
    ) -> Result<Vec<ConstraintDetail>, CoreError> {
        let _gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;

        let quoted = quote_identifier(table, '"');
        let mut out: Vec<ConstraintDetail> = Vec::new();

        // ---- 主键 ----
        {
            let mut stmt = conn
                .prepare(&format!("PRAGMA table_info({quoted})"))
                .map_err(|e| {
                    CoreError::database(DatabaseError::query("constraints_pk", e.to_string()))
                })?;
            // 列: cid, name, type, notnull, dflt_value, pk
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(5)?, row.get::<_, String>(1)?))
                })
                .map_err(|e| {
                    CoreError::database(DatabaseError::query("constraints_pk_q", e.to_string()))
                })?;
            let mut pk: Vec<(i64, String)> = Vec::new();
            for r in rows {
                let (order, name) = r.map_err(|e| {
                    CoreError::database(DatabaseError::query("constraints_pk_row", e.to_string()))
                })?;
                if order > 0 {
                    pk.push((order, name));
                }
            }
            pk.sort_by_key(|(order, _)| *order);
            if !pk.is_empty() {
                out.push(ConstraintDetail {
                    name: format!("{table}_pkey"),
                    table_name: table.to_string(),
                    constraint_type: "PRIMARY KEY".to_string(),
                    column_names: pk.into_iter().map(|(_, n)| n).collect(),
                    referenced_table: None,
                    referenced_columns: Vec::new(),
                    update_rule: None,
                    delete_rule: None,
                });
            }
        }

        // ---- 外键：同一 id 的多列拼成一个约束 ----
        {
            let mut stmt = conn
                .prepare(&format!("PRAGMA foreign_key_list({quoted})"))
                .map_err(|e| {
                    CoreError::database(DatabaseError::query("constraints_fk", e.to_string()))
                })?;
            // 列: id, seq, table, from, to, on_update, on_delete, match
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                    ))
                })
                .map_err(|e| {
                    CoreError::database(DatabaseError::query("constraints_fk_q", e.to_string()))
                })?;

            // id → (引用表, 更新规则, 删除规则, [(seq, 本表列, 引用列)])
            let mut by_id: std::collections::BTreeMap<
                i64,
                (String, String, String, Vec<(i64, String, Option<String>)>),
            > = std::collections::BTreeMap::new();
            for r in rows {
                let (id, seq, ref_table, from_col, to_col, on_update, on_delete) =
                    r.map_err(|e| {
                        CoreError::database(DatabaseError::query(
                            "constraints_fk_row",
                            e.to_string(),
                        ))
                    })?;
                by_id
                    .entry(id)
                    .or_insert((ref_table, on_update, on_delete, Vec::new()))
                    .3
                    .push((seq, from_col, to_col));
            }
            for (_id, (ref_table, on_update, on_delete, mut cols)) in by_id {
                cols.sort_by_key(|(seq, _, _)| *seq);
                let from: Vec<String> = cols.iter().map(|(_, f, _)| f.clone()).collect();
                let to: Vec<String> = cols.iter().filter_map(|(_, _, t)| t.clone()).collect();
                out.push(ConstraintDetail {
                    name: format!("{table}_{}_fkey", from.join("_")),
                    table_name: table.to_string(),
                    constraint_type: "FOREIGN KEY".to_string(),
                    column_names: from,
                    referenced_table: Some(ref_table),
                    referenced_columns: to,
                    update_rule: Some(on_update),
                    delete_rule: Some(on_delete),
                });
            }
        }

        // ---- 唯一约束：origin = 'u' 的自动索引 ----
        {
            let mut stmt = conn
                .prepare(&format!("PRAGMA index_list({quoted})"))
                .map_err(|e| {
                    CoreError::database(DatabaseError::query("constraints_uq", e.to_string()))
                })?;
            // 列: seq, name, unique, origin, partial
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })
                .map_err(|e| {
                    CoreError::database(DatabaseError::query("constraints_uq_q", e.to_string()))
                })?;
            let uniques: Vec<String> = rows
                .filter_map(|r| r.ok())
                .filter(|(_, unique, origin)| *unique != 0 && origin == "u")
                .map(|(name, _, _)| name)
                .collect();

            for index_name in uniques {
                let mut info = conn
                    .prepare(&format!(
                        "PRAGMA index_info({})",
                        quote_identifier(&index_name, '"')
                    ))
                    .map_err(|e| {
                        CoreError::database(DatabaseError::query(
                            "constraints_uq_info",
                            e.to_string(),
                        ))
                    })?;
                // 列: seqno, cid, name
                let cols: Vec<String> = info
                    .query_map([], |row| row.get::<_, String>(2))
                    .map_err(|e| {
                        CoreError::database(DatabaseError::query(
                            "constraints_uq_info_q",
                            e.to_string(),
                        ))
                    })?
                    .filter_map(|r| r.ok())
                    .collect();
                if !cols.is_empty() {
                    out.push(ConstraintDetail {
                        name: index_name,
                        table_name: table.to_string(),
                        constraint_type: "UNIQUE".to_string(),
                        column_names: cols,
                        referenced_table: None,
                        referenced_columns: Vec::new(),
                        update_rule: None,
                        delete_rule: None,
                    });
                }
            }
        }

        Ok(out)
    }

    /// 列举触发器：`sqlite_master` 内省 —— `supports_triggers` 默认 `true` 的实现面。
    ///
    /// 此前只声明了能力位、没有实现：导航的「触发器」分区会显示出来但**永远空**，
    /// 且不留痕迹（trait 默认返回空 vec）。
    async fn list_triggers(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
    ) -> Result<Vec<crate::NodeInfo>, CoreError> {
        let _gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;

        let mut stmt = conn
            .prepare(
                "SELECT name, tbl_name FROM sqlite_master \
                 WHERE type = 'trigger' AND name NOT LIKE 'sqlite_%' \
                 ORDER BY name",
            )
            .map_err(|e| {
                CoreError::database(DatabaseError::query("list_triggers", e.to_string()))
            })?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| {
                CoreError::database(DatabaseError::query("list_triggers_q", e.to_string()))
            })?;

        let mut out = Vec::new();
        for row in rows {
            match row {
                Ok((name, table)) => {
                    // `parent_name` = 触发器所属表（NodeInfo 的唯一约定用途）。
                    let mut node =
                        crate::NodeInfo::new(name, crate::SchemaObjectKind::Trigger);
                    node.parent_name = Some(table);
                    out.push(node);
                }
                Err(e) => tracing::warn!("SQLite list_triggers row error: {}", e),
            }
        }
        Ok(out)
    }

    fn as_metadata_browser(&self) -> Option<&dyn crate::MetadataBrowser> {
        Some(self)
    }

    /// 源版 DDL：`sqlite_master.sql` **就是用户写下的原文**（表与视图都在这里，
    /// 含 `REFERENCES` / `DEFAULT` / 约束名）。`CREATE TABLE … AS SELECT` 存的也是原文。
    async fn get_table_ddl(
        &self,
        _catalog: &str,
        _schema: Option<&str>,
        table: &str,
    ) -> Result<Option<String>, CoreError> {
        let _gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;
        let found: Option<Option<String>> = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = ?1 AND type IN ('table', 'view')",
                rusqlite::params![table],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()
            .map_err(|e| {
                CoreError::database(DatabaseError::query("get_table_ddl", e.to_string()))
            })?;
        Ok(found.flatten().filter(|s| !s.trim().is_empty()))
    }
}

#[async_trait::async_trait]
impl crate::MetadataBrowser for SqliteDatabase {
    fn has_schema_level(&self) -> bool {
        // SQLite 为单库，database 内无独立 Schema 层。
        false
    }

    // S5-A① 能力位：SQLite 无存储过程 / 序列概念（自增走 AUTOINCREMENT），
    // 视图与触发器支持（sqlite_master 内省）。default true 的类别不覆写。
    fn supports_routines(&self) -> bool {
        false
    }

    fn supports_sequences(&self) -> bool {
        false
    }

    async fn get_catalogs(&self) -> Result<Vec<crate::NodeInfo>, CoreError> {
        Ok(vec![crate::NodeInfo::new(
            "main",
            crate::SchemaObjectKind::Catalog,
        )])
    }

    async fn get_schemas(&self, _catalog: &str) -> Result<Vec<crate::NodeInfo>, CoreError> {
        Ok(vec![])
    }

    async fn get_tables(
        &self,
        catalog: &str,
        _schema: &str,
    ) -> Result<Vec<crate::NodeInfo>, CoreError> {
        // 一次内省：本方法不再重写 SQL（2026-09-19 统一前这里是「调 list_tables 再加 icon」，
        // 而 icon 没有任何消费者）。
        self.list_tables(catalog, None).await
    }

    async fn get_table_detail(
        &self,
        catalog: &str,
        _schema: &str,
        table: &str,
    ) -> Result<crate::NodeDetail, CoreError> {
        let columns = self.list_columns(catalog, None, table).await?;
        Ok(crate::NodeDetail {
            node: crate::NodeInfo::new(table, crate::SchemaObjectKind::Table),
            columns,
            index_count: None,
            row_count_estimate: None,
        })
    }

    async fn get_indexes(
        &self,
        catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<Vec<crate::IndexDetail>, CoreError> {
        self.list_indexes(catalog, Some(schema), table).await
    }

    async fn get_constraints(
        &self,
        catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<Vec<crate::ConstraintDetail>, CoreError> {
        self.list_constraints(catalog, Some(schema), table).await
    }
}

pub struct SqliteTransaction {
    conn: Arc<Mutex<Connection>>,
    leaked: Arc<std::sync::atomic::AtomicBool>,
    gate: Option<tokio::sync::OwnedMutexGuard<()>>,
    committed: bool,
}

impl SqliteTransaction {
    fn new(
        conn: Arc<Mutex<Connection>>,
        leaked: Arc<std::sync::atomic::AtomicBool>,
        gate: tokio::sync::OwnedMutexGuard<()>,
    ) -> Self {
        Self {
            conn,
            leaked,
            gate: Some(gate),
            committed: false,
        }
    }
}

#[async_trait::async_trait]
impl Transaction for SqliteTransaction {
    async fn query(&mut self, sql: &str) -> Result<QueryResult, CoreError> {
        if self.gate.is_none() {
            return Err(CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "query".to_string(),
                source: "Transaction already closed".to_string(),
            }));
        }
        // rusqlite 是同步库：事务内语句必须挪进阻塞线程池，否则 (a) 单任务 runtime
        // 被 sync 代码占死，`tokio::time::timeout` 到点也无法 poll（事务超时是摆设）；
        // (b) 外层超时放弃等待后，阻塞线程里的语句虽会被继续执行，但连接关闭
        //（ConnectionManager 的止损路径）即触发服务端中止。与 `Database::query_with_params`
        // 同款包法（见本文件 :490）。
        let conn = Arc::clone(&self.conn);
        let sql_owned = sql.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| {
                CoreError::database(DatabaseError::Driver {
                    db_type: "sqlite".to_string(),
                    operation: "lock".to_string(),
                    source: e.to_string(),
                })
            })?;

            // B5 / P0.6：事务内的写语句同样要真实影响行数
            if !is_read_only_sql(&sql_owned) && !returns_rows(&sql_owned) {
                return execute_writing(&conn, &sql_owned, &[]);
            }

            let mut stmt = conn
                .prepare(&sql_owned)
                .map_err(|e| sqlite_error(&sql_owned, e))?;

            let columns: Vec<String> = stmt
                .column_names()
                .iter()
                .map(|name| name.to_string())
                .collect();
            let column_types = sqlite_column_decl_types(&stmt);

            let mut rows = stmt.query([]).map_err(|e| sqlite_error(&sql_owned, e))?;

            let mut row_data: Vec<Vec<rusqlite::types::Value>> = Vec::new();
            while let Ok(Some(row)) = rows.next() {
                let mut values: Vec<rusqlite::types::Value> = Vec::with_capacity(columns.len());
                for (i, _) in columns.iter().enumerate() {
                    let v = row.get::<usize, rusqlite::types::Value>(i).map_err(|e| {
                        CoreError::database(DatabaseError::Driver {
                            db_type: "sqlite".to_string(),
                            operation: "row_parsing".to_string(),
                            source: e.to_string(),
                        })
                    })?;
                    values.push(v);
                }
                row_data.push(values);
            }

            let sql_upper = sql_owned.trim_start().to_uppercase();
            let _is_read_only = sql_upper.starts_with("SELECT") || sql_upper.starts_with("PRAGMA");
            let row_count = row_data.len();

            let batch = if row_count > 0 {
                sqlite_rows_to_arrow(&columns, &row_data)?
            } else {
                return Ok(QueryResult::with_batches_and_types(
                    columns,
                    column_types,
                    vec![],
                    None,
                ));
            };

            Ok(QueryResult::with_batches_and_types(
                columns,
                column_types,
                vec![batch],
                None,
            ))
        })
        .await
        .map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "spawn_blocking".to_string(),
                source: e.to_string(),
            })
        })?
    }

    /// 带参数的语句（K8a）：与事务外走**同一个执行体**（`sqlite_execute_blocking`）
    ///
    /// 为什么不复用上面的 `query`：那条路径是既有行为（无参数、`row.get` 直接 `?`），
    /// 不动它就没有回归面；参数化是新增能力，落同一份 helper 上，将来两条可以合并。
    async fn query_with_params(
        &mut self,
        sql: &str,
        params: Vec<Value>,
    ) -> Result<QueryResult, CoreError> {
        if self.gate.is_none() {
            return Err(CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "query_with_params".to_string(),
                source: "Transaction already closed".to_string(),
            }));
        }
        let conn = Arc::clone(&self.conn);
        let sql_owned = sql.to_string();
        tokio::task::spawn_blocking(move || sqlite_execute_blocking(conn, sql_owned, params))
            .await
            .map_err(|e| {
                CoreError::database(DatabaseError::Driver {
                    db_type: "sqlite".to_string(),
                    operation: "spawn_blocking".to_string(),
                    source: e.to_string(),
                })
            })?
    }

    async fn commit(&mut self) -> Result<(), CoreError> {
        if !self.committed {
            {
                let conn = self.conn.lock().map_err(|e| {
                    CoreError::database(DatabaseError::Driver {
                        db_type: "sqlite".to_string(),
                        operation: "lock".to_string(),
                        source: e.to_string(),
                    })
                })?;

                conn.execute("COMMIT", []).map_err(|e| {
                    CoreError::database(DatabaseError::Driver {
                        db_type: "sqlite".to_string(),
                        operation: "commit".to_string(),
                        source: e.to_string(),
                    })
                })?;
            }

            self.committed = true;
            // 事务已结束：立刻释放连接，别再挡着后续查询。
            self.gate.take();
        }
        Ok(())
    }

    async fn rollback(&mut self) -> Result<(), CoreError> {
        if !self.committed {
            let mut failed = false;
            {
                let conn = self.conn.lock().map_err(|e| {
                    CoreError::database(DatabaseError::Driver {
                        db_type: "sqlite".to_string(),
                        operation: "lock".to_string(),
                        source: e.to_string(),
                    })
                })?;

                if let Err(e) = conn.execute("ROLLBACK", []) {
                    tracing::warn!("SQLite transaction rollback error: {}", e);
                    failed = true;
                }
            }

            if failed {
                // 连接状态未知：交给下一次进连接补 ROLLBACK。
                self.leaked.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            self.committed = true;
            self.gate.take();
        }
        Ok(())
    }
}

impl Drop for SqliteTransaction {
    fn drop(&mut self) {
        if !self.committed {
            self.leaked.store(true, std::sync::atomic::Ordering::SeqCst);
            tracing::warn!(
                target: "sqlite",
                "事务未经 commit/rollback 被丢弃：下次进连接会补 ROLLBACK"
            );
        }
    }
}

/// SQLite 结果集 → Arrow 批次。
///
/// ## 为什么这里必须「先判形状、再填值」
///
/// SQLite 是**动态类型**：同一列的不同行可以是 INTEGER / REAL / TEXT / BLOB / NULL
/// （`CREATE TABLE t(v)` 后 `INSERT 1, 'abc', 2.5, x'00ff'` 是合法数据）。Arrow 的列
/// 必须是单一类型，所以要先看「这列有哪些类型」，再选一个能装下全部值的 Arrow 类型。
///
/// **旧实现的失真**（本刀修的）：它选「最宽类型」，却只为被选中的那一类填值——
/// 一列里混进一个 TEXT，列类型变 Utf8，而所有 INTEGER / REAL / BLOB 行在
/// `string_values` 里是 `None`，于是**被写成 NULL**。`SELECT 100, 'a' UNION SELECT 'x', 1`
/// 这类查询里，100 会直接消失。这是数据丢失，不是显示问题。
///
/// ## 现行规则（宁可降级成文本，也不丢值）
///
/// | 列内类型集合 | Arrow 类型 | 依据 |
/// | --- | --- | --- |
/// | 纯 INTEGER | Int64 | 原样 |
/// | 纯 REAL | Float64 | 原样 |
/// | 纯 BLOB | Binary | 原样 |
/// | 纯 TEXT / 全 NULL | Utf8 | 原样 |
/// | INTEGER + REAL | Float64（整数都 ≤ 2^53） | f64 可精确表示；超过则落 Utf8 |
/// | 其余任何混合 | Utf8 | 每个值按**自身类型**渲染（`0x<hex>` 表示 BLOB，可逆） |
///
/// 混合列落 Utf8 是**有意的降级**：SQLite 官方 CLI 也按值自身类型显示。比丢值好，
/// 但分析侧会把它当文本——这类列的 `Degradation` 记录留给 B4b 的类型保真矩阵
/// （`QueryResult` 目前没有承载 `degraded` 的字段，硬塞一个字符串进去等于又编了一份事实）。
/// SQLite 的**声明类型**（`Column::decl_type`），用于“驱动直报类型”。
///
/// 为什么要它：`sqlite_rows_to_arrow` 按运行时值猜列类型（混合列尤其明显），
/// 那是**值的样子**不是**schema 的事实**。`CREATE TABLE t(d DATE)` 里存的是文本，
/// Arrow 侧看就是 `Utf8`——下游据此建表会把日期列建成 `VARCHAR`，`ORDER BY d` 就按字典序了。
///
/// 表达式列 / 无类型列拿不到声明类型，这里如实给空串（下游据此退回 Arrow 反推），
/// 不编一个 `TEXT` 出来。
fn sqlite_column_decl_types(stmt: &rusqlite::Statement<'_>) -> Vec<String> {
    stmt.columns()
        .iter()
        .map(|column| {
            column
                .decl_type()
                .map(str::trim)
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

fn sqlite_rows_to_arrow(
    columns: &[String],
    rows: &[Vec<rusqlite::types::Value>],
) -> Result<ArrowBatch, CoreError> {
    let mut arrays: Vec<ArrayRef> = Vec::with_capacity(columns.len());

    for (col_idx, name) in columns.iter().enumerate() {
        let mut ints = 0usize;
        let mut reals = 0usize;
        let mut blobs = 0usize;
        let mut texts = 0usize;
        // 有超出 f64 精确整数范围的 INTEGER：`INTEGER + REAL` 就不能落 Float64。
        let mut ints_beyond_f64 = false;

        for (row_idx, row) in rows.iter().enumerate() {
            match row.get(col_idx) {
                // 行比列短：驱动内部错误。旧实现把它补成 NULL，等于把 bug 写成数据。
                None => {
                    return Err(CoreError::database(DatabaseError::Driver {
                        db_type: "sqlite".to_string(),
                        operation: "row_decode".to_string(),
                        source: format!(
                            "第 {row_idx} 行缺第 {col_idx} 列（{name}）：结果行数与列名不一致"
                        ),
                    }))
                }
                Some(rusqlite::types::Value::Null) => {}
                Some(rusqlite::types::Value::Integer(i)) => {
                    ints += 1;
                    if i.unsigned_abs() > (1u64 << 53) {
                        ints_beyond_f64 = true;
                    }
                }
                Some(rusqlite::types::Value::Real(_)) => reals += 1,
                Some(rusqlite::types::Value::Blob(_)) => blobs += 1,
                Some(rusqlite::types::Value::Text(_)) => texts += 1,
            }
        }

        // `(纯 INTEGER, 纯 REAL, 纯 BLOB, 纯 TEXT)` → Arrow 类型。
        // 全 NULL（四项皆 0）落 Utf8：0 行无法从数据推断类型，文本是安全默认。
        let data_type = match (ints > 0, reals > 0, blobs > 0, texts > 0) {
            (true, false, false, false) => DataType::Int64,
            (false, true, false, false) => DataType::Float64,
            (false, false, true, false) => DataType::Binary,
            (false, false, false, true) => DataType::Utf8,
            (false, false, false, false) => DataType::Utf8,
            (true, true, false, false) if !ints_beyond_f64 => DataType::Float64,
            // 其余混合：Utf8，每个值按自身类型渲染（不丢值）。
            _ => DataType::Utf8,
        };

        let array: ArrayRef = match data_type {
            DataType::Int64 => {
                let values: Vec<Option<i64>> = rows
                    .iter()
                    .map(|row| row_value(row, col_idx))
                    .map(|v| match v {
                        rusqlite::types::Value::Integer(i) => Some(i),
                        rusqlite::types::Value::Null => None,
                        // 决策已保证这里只有 INTEGER；走到这里说明判定逻辑与填充逻辑分叉了。
                        other => panic!("纯整数列出现非整数值：{other:?}"),
                    })
                    .collect();
                Arc::new(Int64Array::from(values))
            }
            DataType::Float64 => {
                let values: Vec<Option<f64>> = rows
                    .iter()
                    .map(|row| row_value(row, col_idx))
                    .map(|v| match v {
                        rusqlite::types::Value::Integer(i) => Some(i as f64),
                        rusqlite::types::Value::Real(f) => Some(f),
                        rusqlite::types::Value::Null => None,
                        other => panic!("纯浮点列出现非数值：{other:?}"),
                    })
                    .collect();
                Arc::new(Float64Array::from(values))
            }
            DataType::Binary => {
                // 先 clone 成拥有所有权的 Vec：`row_value` 返回临时值，直接借 `&[u8]`
                // 会在 collect 之后悬空。Arrow 的 `from` 会把数据复制进自己的 buffer，
                // 所以 `owned` 活到构造完成即可。
                let owned: Vec<Option<Vec<u8>>> = rows
                    .iter()
                    .map(|row| match row_value(row, col_idx) {
                        rusqlite::types::Value::Blob(b) => Some(b),
                        rusqlite::types::Value::Null => None,
                        // 决策已保证这里只有 BLOB；分叉说明判定与填充不一致。
                        other => panic!("纯二进制列出现非二进制值：{other:?}"),
                    })
                    .collect();
                let refs: Vec<Option<&[u8]>> =
                    owned.iter().map(|opt| opt.as_deref()).collect();
                Arc::new(BinaryArray::from(refs))
            }
            _ => {
                let values: Vec<Option<String>> = rows
                    .iter()
                    .map(|row| match row_value(row, col_idx) {
                        rusqlite::types::Value::Null => None,
                        rusqlite::types::Value::Integer(i) => Some(i.to_string()),
                        rusqlite::types::Value::Real(f) => Some(format_real(f)),
                        rusqlite::types::Value::Text(s) => Some(s),
                        // BLOB 在混合列里用 `0x<hex>` 渲染：可逆，且与真实文本 `0x…` 的
                        // 撞车概率远低于裸 hex（裸 hex 与普通字符串完全不可区分）。
                        rusqlite::types::Value::Blob(b) => Some(format_bytes_hex(&b)),
                    })
                    .collect();
                Arc::new(StringArray::from(values))
            }
        };

        arrays.push(array);
    }

    let fields: Vec<Field> = columns
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let data_type = arrays[i].data_type().clone();
            Field::new(name, data_type, true)
        })
        .collect();

    let schema = Arc::new(Schema::new(fields));

    RecordBatch::try_new(schema, arrays).map_err(|e| {
        CoreError::database(DatabaseError::Driver {
            db_type: "sqlite".to_string(),
            operation: "arrow_conversion".to_string(),
            source: e.to_string(),
        })
    })
}

/// 取一行某列的值；缺列已在扫描阶段报错，这里只是把 `Option` 收成值。
///
/// 单列扫描已保证「行长度 ≥ 列数」，所以这里的 `None` 是**不可能**的；仍返回 `Null`
/// 而不是 panic，是因为 panic 在驱动里会把整个应用带下去，而这处只影响一格显示。
fn row_value(row: &[rusqlite::types::Value], col: usize) -> rusqlite::types::Value {
    row.get(col)
        .cloned()
        .unwrap_or(rusqlite::types::Value::Null)
}

/// `f64` 的展示口径：保持最短往返表示（`1.5` 不会变成 `1.500000`）。
fn format_real(f: f64) -> String {
    if f == f.trunc() && f.abs() < 1e16 {
        // SQLite 的 REAL 1.0 与 1 在值上是同一个数；保留 `.0` 会让它与整数列看起来不一样。
        // 这里与 SQLite CLI 一致：整数值的 REAL 显示为 `1.0`（可区分存储类）。
        format!("{f:.1}")
    } else {
        format!("{f}")
    }
}

// BLOB → `0x<hex>`：统一走 `shared::models::format_bytes_hex`，与 `Value::Display`
// / `to_json` / 洞察文本化同一套口径（B4b 之前这里有四套写法）。

#[cfg(test)]
mod tests {
    use super::*;

    fn props(pairs: &[(&str, &str)]) -> std::collections::HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// 取值白名单：合法值能规划出 SQL，非法值报错**并带上键与值**。
    #[test]
    fn planning_accepts_whitelisted_values_and_rejects_the_rest() {
        let plan = plan_connection(&props(&[
            ("journalMode", "wal"), // 旧驼峰名 → 规范名
            ("busyTimeout", "3000"),
            ("foreign_keys", "true"),
            ("synchronous", "normal"),
            ("魔改键", "1"),
        ]))
        .expect("合法属性应能规划");
        let applied: Vec<&str> = plan.pragmas.iter().map(|p| p.applied_as).collect();
        assert_eq!(
            applied,
            vec![
                "busy_timeout",
                "foreign_keys",
                "journal_mode",
                "synchronous"
            ],
            "按 key 排序、且别名归到规范名"
        );
        assert_eq!(plan.unknown, vec!["魔改键".to_string()]);

        // 取值非法：报错里要能看见键与值（不静默忽略）
        let err = plan_connection(&props(&[("journal_mode", "write")]))
            .expect_err("write 不是合法日志模式")
            .to_string();
        assert!(
            err.contains("journal_mode") && err.contains("write"),
            "{err}"
        );
        let err = plan_connection(&props(&[("busy_timeout", "3s")]))
            .expect_err("毫秒数不能带单位")
            .to_string();
        assert!(err.contains("busy_timeout"), "{err}");
        let err = plan_connection(&props(&[("mode", "rwx")]))
            .expect_err("只有 ro/rw/rwc")
            .to_string();
        assert!(err.contains("ro / rw / rwc"), "{err}");

        // 注入尝试：值里有分号 / 引号也只会在白名单比对时被拒
        assert!(plan_connection(&props(&[("journal_mode", "wal; DROP TABLE t")])).is_err());
    }

    /// 端到端：属性真的落到库上（PRAGMA 读回为准），且未知键不影响开库。
    #[tokio::test]
    async fn driver_properties_are_applied_and_verifiable() -> Result<(), CoreError> {
        let url = temp_db_path("props_applied")?;
        let db = SqliteDatabase::new_with_properties(
            &url,
            &props(&[
                ("journal_mode", "wal"),
                ("busy_timeout", "3000"),
                ("foreign_keys", "true"),
                ("synchronous", "normal"),
                ("temp_store", "memory"),
                ("cache_size", "-2000"),
                ("无关键", "1"),
            ]),
        )?;

        let read = |sql: &str| -> String {
            let conn = db.conn.lock().expect("lock");
            conn.query_row(sql, [], |row| row.get::<_, rusqlite::types::Value>(0))
                .map(|v| match v {
                    rusqlite::types::Value::Integer(i) => i.to_string(),
                    rusqlite::types::Value::Text(t) => t,
                    other => format!("{other:?}"),
                })
                .unwrap_or_default()
        };
        assert_eq!(read("PRAGMA journal_mode").to_lowercase(), "wal");
        assert_eq!(read("PRAGMA busy_timeout"), "3000");
        assert_eq!(read("PRAGMA foreign_keys"), "1");
        assert_eq!(read("PRAGMA synchronous"), "1", "normal = 1");
        assert_eq!(read("PRAGMA temp_store"), "2", "memory = 2");
        assert_eq!(read("PRAGMA cache_size"), "-2000");
        Ok(())
    }

    /// 取开库错误的消息（`SqliteDatabase` 不是 `Debug`，用不了 `expect_err`）。
    fn open_err(url: &str, props: &std::collections::HashMap<String, String>) -> String {
        match SqliteDatabase::new_with_properties(url, props) {
            Ok(_) => panic!("本该开库失败却成功了：{url}"),
            Err(e) => e.to_string(),
        }
    }

    /// `journal_mode=wal` 在**内存库**上不可能生效：必须报错，不能假装配上了。
    #[tokio::test]
    async fn unimplementable_pragma_fails_loudly() {
        let err = open_err(":memory:", &props(&[("journal_mode", "wal")]));
        assert!(err.contains("journal_mode"), "{err}");
        assert!(err.contains("memory"), "错误里要能看出实际落下的值：{err}");
    }

    /// `mode=rw` 不建新文件：库不存在时开库必失败（证明打开标志真的生效了）。
    #[tokio::test]
    async fn open_mode_is_applied() {
        let dir =
            std::env::temp_dir().join(format!("rdata_test_sqlite_mode_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("missing.db");
        let _ = std::fs::remove_file(&path);

        // rwc（默认）会建文件
        SqliteDatabase::new_with_properties(
            &format!("sqlite://{}", path.display()),
            &props(&[("mode", "rwc")]),
        )
        .expect("rwc 应能建库");
        assert!(path.exists());

        // rw 不会建（文件已存在 → 能开；删掉后 → 必须失败）
        std::fs::remove_file(&path).expect("rm");
        let err = open_err(
            &format!("sqlite://{}", path.display()),
            &props(&[("mode", "rw")]),
        );
        assert!(!path.exists(), "rw 不该创建文件：{err}");

        // ro 打开已有库后写不进去
        std::fs::create_dir_all(&dir).ok();
        {
            let c = Connection::open(&path).expect("seed");
            c.execute("CREATE TABLE t(a)", []).expect("ddl");
        }
        let ro = SqliteDatabase::new_with_properties(
            &format!("sqlite://{}", path.display()),
            &props(&[("mode", "ro")]),
        )
        .expect("ro 应能开已有库");
        let write = {
            let conn = ro.conn.lock().expect("lock");
            conn.execute("INSERT INTO t VALUES (1)", [])
        };
        assert!(write.is_err(), "ro 连接必须拒绝写入");

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_db_path(name: &str) -> Result<String, CoreError> {
        let dir = std::env::temp_dir().join(format!("rdata_test_sqlite_{}", name));
        std::fs::create_dir_all(&dir).map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "sqlite".to_string(),
                operation: "create_test_dir".to_string(),
                source: e.to_string(),
            })
        })?;
        let path = dir.join("test.db");
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| {
                CoreError::database(DatabaseError::Driver {
                    db_type: "sqlite".to_string(),
                    operation: "remove_test_file".to_string(),
                    source: e.to_string(),
                })
            })?;
        }
        Ok(format!("sqlite://{}", path.display()))
    }

    #[tokio::test]
    async fn test_sqlite_connect_ping() -> Result<(), CoreError> {
        let path = temp_db_path("ping")?;
        let db = SqliteDatabase::new(&path)?;
        db.ping().await?;
        Ok(())
    }

    /// 中文路径库的打开 + 列表查询（驱动层直连，覆盖 rusqlite 的中文路径处理）。
    ///
    /// 早期版本硬编码了 `.rds\data\samples\示例项目\demo-sqlite.db`（真机诊断遗留）：
    /// 那份文件随示例项目改版被删掉后，这个测试就变成"依赖本机磁盘布局"的假失败源。
    /// 现在自建**中文名**临时目录 + 中文名库文件 + 建表，结论一致且可重复。
    #[tokio::test]
    async fn cn_path_open_and_list() -> Result<(), CoreError> {
        let dir = std::env::temp_dir().join(format!("rdata_test_中文路径_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建中文目录");
        let path = dir.join("示例库.db");
        {
            let seed = Connection::open(&path).expect("seed 中文路径库");
            seed.execute_batch(
                "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT);\n\
                 CREATE TABLE products (id INTEGER PRIMARY KEY, title TEXT);\n\
                 CREATE VIEW v_order_overview AS SELECT * FROM customers;",
            )
            .expect("建表 / 建视图");
        }

        let db = SqliteDatabase::new(&format!("sqlite://{}", path.display()))?;
        let tables = db.list_tables("main", None).await?;
        assert!(
            tables.len() >= 2,
            "中文路径库应能列出表（实际拿到 {} 项）",
            tables.len()
        );

        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[tokio::test]
    async fn test_sqlite_query() -> Result<(), CoreError> {
        let path = temp_db_path("query")?;
        let db = SqliteDatabase::new(&path)?;
        db.query("SELECT sqlite_version() AS version").await?;
        Ok(())
    }

    /// 触发器：`supports_triggers`（default true）必须有实现面，否则导航
    /// 「触发器」分区**显示了却永远空**。
    #[tokio::test]
    async fn list_triggers_reads_sqlite_master() -> Result<(), CoreError> {
        let path = temp_db_path("triggers")?;
        let db = SqliteDatabase::new(&path)?;
        db.query("CREATE TABLE t(a INTEGER)").await?;
        db.query(
            "CREATE TRIGGER tr_after_insert AFTER INSERT ON t \
             BEGIN UPDATE t SET a = a; END",
        )
        .await?;

        let triggers = db.list_triggers("main", None).await?;
        assert_eq!(triggers.len(), 1, "{triggers:?}");
        assert_eq!(triggers[0].name, "tr_after_insert");
        assert_eq!(triggers[0].kind, crate::SchemaObjectKind::Trigger);
        assert_eq!(
            triggers[0].parent_name.as_deref(),
            Some("t"),
            "触发器的所属表要带出去（属性面板与树都用 parent_name）"
        );
        Ok(())
    }

    /// 表汇总事实：SQLite 只承诺索引个数，且必须与「索引」分区同源；
    /// 行数故意不给（没有统计目录，`COUNT(*)` 会卡大表）。
    #[tokio::test]
    async fn table_facts_reports_the_index_partition_only() -> Result<(), CoreError> {
        let path = temp_db_path("facts")?;
        let db = SqliteDatabase::new(&path)?;
        // 注意：`INTEGER PRIMARY KEY` 是 rowid 别名，SQLite **不**为它建独立索引
        // （实测 `PRAGMA index_list` 只有 1 条）。要隐式索引得用非 INTEGER 的 PK。
        db.query("CREATE TABLE t(a INT PRIMARY KEY, b TEXT)").await?;
        db.query("CREATE INDEX i_b ON t(b)").await?;

        let indexes = db.list_indexes("main", None, "t").await?;
        let facts = db
            .table_facts("main", None, "t")
            .await?
            .expect("存在的表必须给出事实");
        assert_eq!(indexes.len(), 2, "PRIMARY KEY 自动索引 + i_b：{indexes:?}");
        assert_eq!(
            facts.index_count,
            Some(indexes.len() as u32),
            "事实与导航「索引」分区必须同源（含 autoindex）"
        );
        assert_eq!(facts.row_count, None, "行数不给，不扫全表");

        assert!(
            db.table_facts("main", None, "nope").await?.is_none(),
            "查不到的表不能编一个 0 出来"
        );
        Ok(())
    }

    /// P0：驱动直连结果必须带列类型（此前直接 `QueryResult { .. }` 构造把
    /// `column_types` 落在空档，界面表头一直按「无类型」渲染）。
    ///
    /// K5b 起类型名 = **建表时的声明原话**（`INTEGER` / `TEXT` / `REAL` / `BLOB`），
    /// 不是 arrow 映射名（`INT64` / `VARCHAR` …）：后者是有损中间态的档名，
    /// `DATE` / `DECIMAL(10,2)` 这类声明在 arrow 侧根本认不出来。
    #[tokio::test]
    async fn query_reports_column_types() -> Result<(), CoreError> {
        let path = temp_db_path("coltypes")?;
        let db = SqliteDatabase::new(&path)?;
        db.query("CREATE TABLE t(id INTEGER, name TEXT, price REAL, data BLOB)")
            .await?;
        db.query("INSERT INTO t VALUES (1, 'a', 1.5, x'0A')")
            .await?;
        let result = db.query("SELECT * FROM t").await?;
        assert_eq!(
            result.column_types,
            vec![
                "INTEGER".to_string(),
                "TEXT".to_string(),
                "REAL".to_string(),
                "BLOB".to_string()
            ],
            "列类型要报声明原话（SQLite 的 `decl_type`）"
        );
        assert_eq!(result.columns.len(), result.column_types.len());
        Ok(())
    }

    /// P0 边界：0 行结果（空表 SELECT）没有 arrow batch 也能给列类型——
    /// 声明类型来自语句的列描述，与行无关（空表取样建临时表靠的就是这个）。
    #[tokio::test]
    async fn query_zero_rows_keeps_columns_and_types() -> Result<(), CoreError> {
        let path = temp_db_path("coltypes_empty")?;
        let db = SqliteDatabase::new(&path)?;
        db.query("CREATE TABLE t(id INTEGER, name TEXT)").await?;
        let result = db.query("SELECT * FROM t").await?;
        assert_eq!(result.columns, vec!["id".to_string(), "name".to_string()]);
        assert_eq!(
            result.column_types,
            vec!["INTEGER".to_string(), "TEXT".to_string()],
            "0 行也要给列类型（列描述不依赖行）"
        );
        assert!(result.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn test_sqlite_transaction_commit() -> Result<(), CoreError> {
        let path = temp_db_path("tx_commit")?;
        let db = SqliteDatabase::new(&path)?;
        db.query("CREATE TABLE IF NOT EXISTS t (id INTEGER)")
            .await?;

        let mut tx = db.begin_transaction().await?;
        tx.query("INSERT INTO t VALUES (1)").await?;
        tx.commit().await?;

        let result = db.query("SELECT COUNT(*) AS cnt FROM t").await?;
        assert!(!result.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn test_sqlite_transaction_rollback() -> Result<(), CoreError> {
        let path = temp_db_path("tx_rollback")?;
        let db = SqliteDatabase::new(&path)?;
        db.query("CREATE TABLE IF NOT EXISTS t (id INTEGER)")
            .await?;

        let mut tx = db.begin_transaction().await?;
        tx.query("INSERT INTO t VALUES (999)").await?;
        tx.rollback().await?;

        let result = db
            .query("SELECT COUNT(*) AS cnt FROM t WHERE id = 999")
            .await?;
        assert_eq!(result.total_rows(), 1);
        Ok(())
    }

    /// 列详情要带出「第几列」与「引到哪」——属性面板的 `#` 与「引用」两列吃这两样。
    ///
    /// 三档一起验（驱动侧口径，见 `list_columns`）：
    /// * 单列外键 → 给目标；
    /// * `REFERENCES 父表` 不写列 → 隐式引用对方主键，**去问**（不能猜空）；
    /// * 复合外键 → 只标「是外键」，目标留给约束分区（配对要按列序做）。
    #[tokio::test]
    async fn test_sqlite_columns_references_and_ordinal() -> Result<(), CoreError> {
        let path = temp_db_path("column_refs")?;
        let db = SqliteDatabase::new(&path)?;
        db.query("CREATE TABLE parent (id INTEGER PRIMARY KEY, code TEXT, UNIQUE (id, code))")
            .await?;
        db.query(
            "CREATE TABLE child (\
                 id INTEGER PRIMARY KEY, \
                 p_id INTEGER REFERENCES parent(id), \
                 implicit_id INTEGER REFERENCES parent, \
                 c_id INTEGER, \
                 c_code TEXT, \
                 FOREIGN KEY (c_id, c_code) REFERENCES parent(id, code))",
        )
        .await?;

        let cols = db.list_columns("main", None, "child").await?;
        let by_name = |n: &str| {
            cols.iter()
                .find(|c| c.name == n)
                .unwrap_or_else(|| panic!("缺列 {n}：{cols:?}"))
        };

        let ordinals: Vec<u32> = cols.iter().map(|c| c.ordinal).collect();
        assert_eq!(ordinals, vec![1, 2, 3, 4, 5], "序号应是连续的 1 基");

        let p_id = by_name("p_id");
        assert!(p_id.is_foreign_key, "{p_id:?}");
        let r = p_id.references.as_ref().expect("单列外键应带目标");
        assert_eq!((r.table.as_str(), r.column.as_str()), ("parent", "id"));

        let implicit = by_name("implicit_id");
        let r = implicit
            .references
            .as_ref()
            .expect("隐式目标应去问对方主键，不能留空");
        assert_eq!((r.table.as_str(), r.column.as_str()), ("parent", "id"));

        // 复合外键的两列：标外键，但不给目标（不猜配对）
        for name in ["c_id", "c_code"] {
            let c = by_name(name);
            assert!(c.is_foreign_key, "{name} 应标为外键：{c:?}");
            assert!(c.references.is_none(), "{name} 不该猜出单列目标：{c:?}");
        }

        let id = by_name("id");
        assert!(!id.is_foreign_key && id.references.is_none(), "{id:?}");
        Ok(())
    }
}
