//! DuckDB 数据库驱动实现
//!
//! 使用 `duckdb-rs`（官方 Rust 绑定）实现 `Database` trait。
//! DuckDB 是嵌入式分析型数据库，专为 OLAP 场景优化。
//!
//! ## 关键约束
//! - catalog = DuckDB **database**（一个 `.duckdb` 文件一个 catalog，`ATTACH` 进来的
//!   库是同级 catalog）；schema 是真实层级（`CREATE SCHEMA`），见 `has_schema_level`
//! - Statement 必须先执行 `query([])` 才能访问 column metadata
//! - 多进程同时打开同一 .duckdb 文件可能导致锁冲突

use std::sync::Arc;
use std::sync::Mutex;

use arrow::array::StringArray;
use duckdb::{AccessMode, Config, Connection};

use crate::traits::MetadataBrowser;
use crate::utils::{
    SqlFlavor, affected_rows_result, is_read_only_sql as shared_is_read_only_sql, returns_rows,
};
use crate::{ColumnDetail, ConstraintDetail, DataSourceMeta, Database, IndexDetail, Transaction};
use shared::duckdb_rows::duckdb_rows_to_arrow;
use shared::error::{CoreError, DatabaseError};
use shared::models::{ArrowBatch, QueryPayload, QueryResult, Value};

/// 连接属性 → 开库动作（纯函数产物，可测）。
///
/// 键与取值都**白名单校验**后才拼成常量 SQL：属性值来自用户输入，直接拼串就是注入口。
/// 允许的键就是 [`crate::property_spec`] 里 duckdb 条目声明的那些。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DuckDbPlan {
    /// 开库时定的模式（`access_mode`，运行期改不了）
    pub access_mode: Option<AccessMode>,
    /// 开库后逐条执行的 `SET`（用户值排在 `DuckDBManager::configure_connection` 之后 → 用户赢）
    pub settings: Vec<PlannedSetting>,
    /// 清单外的键：不执行（调用方记 warn）
    pub unknown: Vec<String>,
}

/// 一条待执行的 `SET`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlannedSetting {
    /// 用户写的键（含别名）
    pub key: String,
    /// 规范名（DuckDB 认的设置名）
    pub applied_as: &'static str,
    /// 设置语句
    pub sql: String,
    /// 应用后读回比对的值（字符串比对；`None` = 不校验）
    pub verify: Option<String>,
}

/// 规划连接属性（不碰数据库，纯函数）。
///
/// 取值非法 → 报错带键与值；清单外的键 → 记入 `unknown`（不执行）。
pub(crate) fn plan_connection(
    props: &std::collections::HashMap<String, String>,
) -> Result<DuckDbPlan, CoreError> {
    let mut plan = DuckDbPlan {
        access_mode: None,
        settings: Vec::new(),
        unknown: Vec::new(),
    };

    // 按 key 排序后应用：HashMap 迭代顺序不定，顺序稳定才可复现（也让日志可读）
    let mut ordered: Vec<&String> = props.keys().collect();
    ordered.sort();
    for raw_key in ordered {
        let raw_value = &props[raw_key];
        let key = raw_key.trim();
        let value = raw_value.trim();
        match key.to_ascii_lowercase().as_str() {
            "access_mode" | "accessmode" => {
                let mode = match value.to_ascii_lowercase().as_str() {
                    "automatic" | "auto" => AccessMode::Automatic,
                    "read_only" | "readonly" | "ro" => AccessMode::ReadOnly,
                    "read_write" | "readwrite" | "rw" => AccessMode::ReadWrite,
                    _ => {
                        return Err(attr_err(
                            key,
                            value,
                            "只支持 automatic / read_only / read_write",
                        ));
                    }
                };
                plan.access_mode = Some(mode);
            }
            "threads" => {
                let n: i64 = value
                    .parse()
                    .map_err(|_| attr_err(key, value, "应是线程数（正整数）"))?;
                if n < 1 {
                    return Err(attr_err(key, value, "至少为 1"));
                }
                plan.settings.push(set_number(raw_key, "threads", n));
            }
            "memory_limit" | "memorylimit" => {
                let size = size_literal(value).map_err(|e| attr_err(key, value, e))?;
                plan.settings.push(PlannedSetting {
                    key: raw_key.clone(),
                    applied_as: "memory_limit",
                    sql: format!("SET memory_limit = '{size}'"),
                    // 读回是归一化后的文本（如 `256.0 MiB`），只校验“非空且不报错”
                    verify: None,
                });
            }
            "max_temp_directory_size" | "maxtempdirectorysize" => {
                let size = size_literal(value).map_err(|e| attr_err(key, value, e))?;
                plan.settings.push(PlannedSetting {
                    key: raw_key.clone(),
                    applied_as: "max_temp_directory_size",
                    sql: format!("SET max_temp_directory_size = '{size}'"),
                    verify: None,
                });
            }
            "temp_directory" | "tempdirectory" => {
                let dir = directory_literal(value).map_err(|e| attr_err(key, value, e))?;
                plan.settings.push(PlannedSetting {
                    key: raw_key.clone(),
                    applied_as: "temp_directory",
                    sql: format!("SET temp_directory = '{dir}'"),
                    verify: Some(value.to_string()),
                });
            }
            // —— 三个落盘目录 ——
            //
            // `configure_connection` 给的是**引擎默认**（系统级：`<RDS_HOME>` /
            // `third_party/duckdb` / `data/system/secrets`）。用户直连的 DuckDB 文件不是
            // 引擎的库，凭据与扩展应跟着**项目**走：不写 `~/.duckdb`（C 盘），也不与
            // 别的项目共用系统级目录。这三个键让属性页能显式覆盖默认，顺序上排在后、
            // 用户值赢（见 `new_with_properties` 的头注释）。
            //
            // 不读回校验：DuckDB 会把目录归一化（去尾分隔符 / 反斜杠形态），
            // 字符串比对会误报「未生效」，而 SET 本身失败已经足够暴露问题。
            "home_directory" | "homedirectory" => {
                let dir = directory_literal(value).map_err(|e| attr_err(key, value, e))?;
                plan.settings.push(PlannedSetting {
                    key: raw_key.clone(),
                    applied_as: "home_directory",
                    sql: format!("SET home_directory = '{dir}'"),
                    verify: None,
                });
            }
            "extension_directory" | "extensiondirectory" => {
                let dir = directory_literal(value).map_err(|e| attr_err(key, value, e))?;
                plan.settings.push(PlannedSetting {
                    key: raw_key.clone(),
                    applied_as: "extension_directory",
                    sql: format!("SET extension_directory = '{dir}'"),
                    verify: None,
                });
            }
            "secret_directory" | "secretdirectory" => {
                let dir = directory_literal(value).map_err(|e| attr_err(key, value, e))?;
                plan.settings.push(PlannedSetting {
                    key: raw_key.clone(),
                    applied_as: "secret_directory",
                    sql: format!("SET secret_directory = '{dir}'"),
                    verify: None,
                });
            }
            "preserve_insertion_order" | "preserveinsertionorder" => {
                let on = match value.to_ascii_lowercase().as_str() {
                    "1" | "true" | "on" | "yes" => true,
                    "0" | "false" | "off" | "no" => false,
                    _ => return Err(attr_err(key, value, "只支持 true/false（或 on/off、1/0）")),
                };
                plan.settings.push(PlannedSetting {
                    key: raw_key.clone(),
                    applied_as: "preserve_insertion_order",
                    sql: format!("SET preserve_insertion_order = {on}"),
                    verify: Some(if on { "true" } else { "false" }.to_string()),
                });
            }
            _ => plan.unknown.push(raw_key.clone()),
        }
    }

    Ok(plan)
}

fn set_number(key: &str, applied_as: &'static str, n: i64) -> PlannedSetting {
    PlannedSetting {
        key: key.to_string(),
        applied_as,
        sql: format!("SET {applied_as} = {n}"),
        verify: Some(n.to_string()),
    }
}

/// 尺寸字面量白名单（如 `1GB` / `512MB` / `1024`）——防止任意文本进 SQL。
fn size_literal(value: &str) -> Result<String, &'static str> {
    let v = value.trim();
    if v.is_empty() {
        return Err("不能为空");
    }
    let (num, unit) = v.split_at(v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len()));
    let ok_num = !num.is_empty()
        && num.chars().all(|c| c.is_ascii_digit() || c == '.')
        && num.chars().any(|c| c.is_ascii_digit());
    let ok_unit = matches!(
        unit.to_ascii_uppercase().as_str(),
        "" | "B" | "KB" | "MB" | "GB" | "TB" | "KIB" | "MIB" | "GIB" | "TIB"
    );
    if !ok_num || !ok_unit {
        return Err("应形如 1GB / 512MB / 1024");
    }
    Ok(v.to_string())
}

/// 目录字面量：转义单引号并**拒绝分号**（单语句执行下也不给拼接留余地）。
fn directory_literal(value: &str) -> Result<String, &'static str> {
    let v = value.trim();
    if v.is_empty() {
        return Err("不能为空");
    }
    if v.contains(';') {
        return Err("不能含分号");
    }
    if v.contains('\'') {
        return Err("不能含单引号");
    }
    Ok(v.to_string())
}

/// 属性不合法的统一错误（带键与值）。
fn attr_err(key: &str, value: &str, reason: &str) -> CoreError {
    CoreError::database(DatabaseError::Driver {
        db_type: "duckdb".to_string(),
        operation: "driver_properties".to_string(),
        source: format!("属性 `{key} = {value}` 不合法：{reason}"),
    })
}

/// DuckDB 数据库连接
///
/// 封装 `duckdb::Connection`，以 `Arc<Mutex<Connection>>` 管理线程安全访问。
/// DuckDB 是嵌入式分析型数据库，专为 OLAP 场景优化，支持外部数据库注册。
///
/// # 字段
/// * `conn` - 由 Arc + Mutex 保护的 duckdb-rs 连接
/// * `server_version` - DuckDB 版本号
pub struct DuckDbDatabase {
    conn: Arc<Mutex<Connection>>,
    server_version: Option<String>,
    /// 事务门闩：`BEGIN TRANSACTION` 是**连接级状态**，事务期必须挡住其他入口，
    /// 否则它们会落进未提交事务。`duckdb-rs` 是同步库、`conn` 是 `std::Mutex`，
    /// guard 不能跨 `await` 持有，所以用一把独立的 tokio 门闩表达"事务占用中"。
    tx_gate: Arc<tokio::sync::Mutex<()>>,
    /// 事务句柄未 commit/rollback 就被丢弃时置位，下一次进入连接先补 `ROLLBACK`。
    tx_leaked: Arc<std::sync::atomic::AtomicBool>,
    /// 真取消句柄（A3）：`duckdb_interrupt` 能打断另一线程上正在跑的语句。
    interrupt_handle: Arc<duckdb::InterruptHandle>,
}

impl DuckDbDatabase {
    pub fn new(url: &str) -> Result<Self, CoreError> {
        Self::new_with_properties(url, &std::collections::HashMap::new())
    }

    /// 带**连接属性**开库：属性由本仓驱动侧落实（开库配置 + `SET`）。
    ///
    /// 应用顺序有意如此：先按 `access_mode` 开库（运行期改不了）→ 跑
    /// `DuckDBManager::configure_connection`（扩展目录 / Secret 目录 / 内存闸等应用默认）→
    /// **最后**逐条 `SET` 用户的属性（所以 `memory_limit` / `temp_directory` 这类键能覆盖应用默认，
    /// 这正是属性页标注“会覆盖”的含义）。
    /// 清单内的键必须生效：取值非法或读回不符 → 报错（不静默降级）。
    pub fn new_with_properties(
        url: &str,
        props: &std::collections::HashMap<String, String>,
    ) -> Result<Self, CoreError> {
        let path = if url.starts_with("duckdb://") {
            url.trim_start_matches("duckdb://")
        } else {
            url
        };
        let path = path.split('?').next().unwrap_or(path);

        // 确保父目录存在
        if let Some(parent) = std::path::Path::new(path).parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| {
                CoreError::database(DatabaseError::Driver {
                    db_type: "duckdb".to_string(),
                    operation: "create_directory".to_string(),
                    source: e.to_string(),
                })
            })?;
        }

        let plan = plan_connection(props)?;
        // `AccessMode` 不是 Copy：先取一份给开库配置，`plan` 后续还要用（applied 日志 / 未知键）
        let open_mode = plan.access_mode.clone();
        let conn = match open_mode {
            Some(mode) => {
                let described = mode.to_string();
                let config = Config::default()
                    .access_mode(mode)
                    .map_err(|e| attr_err("access_mode", &described, &e.to_string()))?;
                Connection::open_with_flags(path, config)
            }
            None => Connection::open(path),
        }
        .map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "connect".to_string(),
                source: e.to_string(),
            })
        })?;
        // 与其它 DuckDB 连接同一套纪律（扩展目录 / 内存闸 / 溢写口 / 不静默联网）：
        // 不配的话，用户 SQL 里的 `read_parquet` 会把扩展静默下到 `~/.duckdb`（C 盘）
        rds_store::duckdb_config::configure_connection(&conn).map_err(|error| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "configure".to_string(),
                source: error.to_string(),
            })
        })?;
        // 用户属性排在应用默认之后：显式写的值赢（见函数头注释）
        apply_settings(&conn, &plan)?;
        if !plan.unknown.is_empty() {
            tracing::warn!(
                driver = "duckdb",
                keys = ?plan.unknown,
                "属性键不在支持清单里，未应用（属性页会标注「不认这个键」）"
            );
        }
        let server_version = conn
            .query_row("PRAGMA version", [], |row| row.get::<_, String>(0))
            .ok();
        let interrupt_handle = conn.interrupt_handle();
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            server_version,
            tx_gate: Arc::new(tokio::sync::Mutex::new(())),
            tx_leaked: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            interrupt_handle,
        })
    }

    pub fn from_connection(conn: Connection) -> Self {
        let interrupt_handle = conn.interrupt_handle();
        Self {
            conn: Arc::new(Mutex::new(conn)),
            server_version: None,
            tx_gate: Arc::new(tokio::sync::Mutex::new(())),
            tx_leaked: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            interrupt_handle,
        }
    }

    /// 交出原生连接句柄（`EXPLAIN (FORMAT JSON)` / 剖析开关这类引擎私有语法用）
    ///
    /// 只给计划解析用：`rds-engine` 拿它锁住跑一条 `EXPLAIN`，不经过取数通道。
    /// 事务门闩不在这里抢——`EXPLAIN` 是只读规划，不落数据。
    pub fn connection(&self) -> Arc<Mutex<Connection>> {
        Arc::clone(&self.conn)
    }

    /// 进入连接：先拿事务门闩（事务期会被一直挡住），再补掉上一次遗留的未提交事务。
    ///
    /// 返回的 guard 必须在整次取数期间持有——drop 即代表"本次没用连接"。
    async fn enter_connection(&self) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = Arc::clone(&self.tx_gate).lock_owned().await;
        if self
            .tx_leaked
            .swap(false, std::sync::atomic::Ordering::SeqCst)
            && let Ok(conn) = self.conn.lock()
            && let Err(e) = conn.execute("ROLLBACK", [])
        {
            tracing::warn!(target: "duckdb", "回滚遗留事务失败: {}", e);
        }
        gate
    }
}

/// 逐条应用 `SET` 并**读回校验**（做不到就报错，不静默降级）。
///
/// 读回用 `current_setting('名字')`：DuckDB 会把值归一化（`256MB` → `256.0 MiB`），
/// 所以只对**能精确比对**的键（整数 / 布尔 / 目录路径）校验；尺寸类不比对（写过即认）。
fn apply_settings(conn: &Connection, plan: &DuckDbPlan) -> Result<(), CoreError> {
    let mut applied: Vec<&str> = Vec::new();
    for s in &plan.settings {
        if let Err(e) = conn.execute(&s.sql, []) {
            // DuckDB 2.0 的硬限制：secret manager 一经使用，`secret_directory` 就改不动
            // （`Changing Secret Manager settings after the secret manager is used`）。
            // 同一进程里同一 `.duckdb` 文件被第二次打开时必然撞上；此时旧目录仍在用，
            // 报致命错只会把「切回一条已存在的连接」变成「建连失败」。只吞这一句，
            // 其余键照旧严格（取值非法 / 权限问题仍然报错）。
            if s.applied_as == "secret_directory"
                && e.to_string().contains("secret manager is used")
            {
                tracing::warn!(
                    driver = "duckdb",
                    key = %s.key,
                    "secret_directory 本次未生效（{e}）：本进程的 secret manager 已被占用，\
                     DuckDB 不允许再改目录；需重开应用才能切到新目录"
                );
                continue;
            }
            return Err(setting_err(&s.key, &s.sql, e.to_string()));
        }

        if let Some(want) = &s.verify {
            // `current_setting` 的原生类型五花八门（threads → 整数、preserve_insertion_order → 布尔），
            // 统一 `CAST(... AS VARCHAR)` 再比对。
            let got = conn
                .query_row(
                    &format!(
                        "SELECT CAST(current_setting('{}') AS VARCHAR)",
                        s.applied_as
                    ),
                    [],
                    |row| row.get::<_, String>(0),
                )
                .map_err(|e| setting_err(&s.key, &s.sql, e.to_string()))?;
            if !got.eq_ignore_ascii_case(want) {
                return Err(setting_err(
                    &s.key,
                    &s.sql,
                    format!("读回值是 `{got}`（期望 `{want}`）——未生效"),
                ));
            }
        }
        applied.push(s.applied_as);
    }

    if plan.access_mode.is_some() {
        applied.push("access_mode");
    }
    if !applied.is_empty() {
        tracing::info!(driver = "duckdb", applied = ?applied, "连接属性已应用（驱动侧 SET）");
    }
    Ok(())
}

fn setting_err(key: &str, sql: &str, reason: String) -> CoreError {
    CoreError::database(DatabaseError::Driver {
        db_type: "duckdb".to_string(),
        operation: "driver_properties".to_string(),
        source: format!("属性 `{key}`（{sql}）应用失败：{reason}"),
    })
}

/// DuckDB 的列表列以**文本**返回（`[a, b]` / `[]`）：拆方括号、去空白与可选引号。
///
/// 用于 `duckdb_constraints()` 的 `constraint_column_names` / `referenced_column_names`
/// —— 它们不是分隔字符串，而是列表的文本表示。
fn parse_duckdb_list(text: &str) -> Vec<String> {
    text.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_matches('"').to_string())
        .collect()
}

/// 只读语句判定：口径表在 [`crate::utils::is_read_only_sql`]（六个驱动共用一份）。
fn is_read_only_sql(sql: &str) -> bool {
    shared_is_read_only_sql(sql, SqlFlavor::DuckDb)
}

/// 写语句（不返回行）走 `Statement::execute`，拿**真实影响行数**（B5 / P0.6）
///
/// `execute` 对会返回行的语句会直接报错（要调 `query`），所以调用方必须先确认
/// 语句既不返回行、也不带 `RETURNING`。
/// duckdb 错误 → 引擎错误；**带上数据库指认的对象**（表 / 列 / 约束）。
///
/// DuckDB 的协议层没有这些字段（那是 PG 才有的），所以从消息文本里认 ——
/// 形态与样本见 `crate::error_location::duckdb`。拿不到就是 `None`，
/// 界面不写一句空话。
fn duckdb_query_error(sql: &str, error: &duckdb::Error) -> CoreError {
    let message = error.to_string();
    let location = crate::error_location::duckdb(&message);
    CoreError::database(DatabaseError::query(sql, message).with_location(location))
}

fn execute_writing(conn: &Connection, sql: &str) -> Result<QueryResult, CoreError> {
    let mut stmt = conn.prepare(sql).map_err(|e| duckdb_query_error(sql, &e))?;
    let affected = stmt.execute([]).map_err(|e| duckdb_query_error(sql, &e))?;
    Ok(affected_rows_result(affected as u64))
}

/// `Value` → duckdb 参数（K8a：事务内外共用**唯一一份**映射）
///
/// DBeaver 的 `DBDValueHandler` 在我们这边的等价物：按类型挑 duckdb 的原生值，
/// 值不经过文本。新增 `Value` 变体时只改这一处。
fn duckdb_param_values(params: &[Value]) -> Vec<duckdb::types::Value> {
    params
        .iter()
        .map(|v| match v {
            Value::Null => duckdb::types::Value::Null,
            Value::Bool(b) => duckdb::types::Value::Boolean(*b),
            Value::Int(i) => duckdb::types::Value::BigInt(*i),
            Value::Float(f) => duckdb::types::Value::Double(*f),
            Value::Text(s) => duckdb::types::Value::Text(s.clone()),
            Value::Bytes(b) => duckdb::types::Value::Blob(b.clone()),
        })
        .collect()
}

/// 事务外 / 事务内**同一份**执行体（K8a 抽取）
///
/// 抽出来的理由：事务侧此前只支持无参数（`stmt.query([])`），与事务外的参数化
/// 路径是两份拷贝；写回要在事务里用参数，两处口径必须完全一致。
fn duckdb_execute_blocking(
    conn: Arc<Mutex<Connection>>,
    sql_owned: String,
    params: Vec<Value>,
) -> Result<QueryResult, CoreError> {
    let conn = conn.lock().map_err(|e| {
        CoreError::database(DatabaseError::Driver {
            db_type: "duckdb".to_string(),
            operation: "lock".to_string(),
            source: e.to_string(),
        })
    })?;

    let mut stmt = conn
        .prepare(&sql_owned)
        .map_err(|e| duckdb_query_error(&sql_owned, &e))?;

    let duckdb_params = duckdb_param_values(&params);

    let params_slice: Vec<&dyn duckdb::ToSql> = duckdb_params
        .iter()
        .map(|v| v as &dyn duckdb::ToSql)
        .collect();

    // B5 / P0.6：带参数的写语句同样给真实影响行数
    if !is_read_only_sql(&sql_owned) && !returns_rows(&sql_owned) {
        let affected = stmt
            .execute(params_slice.as_slice())
            .map_err(|e| duckdb_query_error(&sql_owned, &e))?;
        return Ok(affected_rows_result(affected as u64));
    }

    let row_data: Vec<Vec<duckdb::types::Value>>;
    {
        let mut rows = stmt
            .query(params_slice.as_slice())
            .map_err(|e| duckdb_query_error(&sql_owned, &e))?;

        let mut data: Vec<Vec<duckdb::types::Value>> = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| duckdb_query_error(&sql_owned, &e))?
        {
            let mut values: Vec<duckdb::types::Value> = Vec::new();
            // 行自己知道有几列（与执行前无关）
            for i in 0..row.as_ref().column_count() {
                match row.get::<usize, duckdb::types::Value>(i) {
                    Ok(v) => values.push(v),
                    Err(_) => values.push(duckdb::types::Value::Null),
                }
            }
            data.push(values);
        }
        row_data = data;
    }

    // **列名要等执行完再取**：duckdb-rs 的 `column_count` / `column_name` 读的是
    // 「执行结果」上的 schema，执行前调用直接 panic（`The statement was not executed
    // yet`）。
    let column_count = if let Some(first) = row_data.first() {
        first.len()
    } else {
        stmt.column_count()
    };
    let columns: Vec<String> = (0..column_count)
        .map(|i| {
            stmt.column_name(i)
                .map(|n| n.to_string())
                .unwrap_or_else(|_| format!("column_{}", i))
        })
        .collect();

    let is_read_only = is_read_only_sql(&sql_owned);
    let row_count = row_data.len();

    let batch = if row_count > 0 {
        duckdb_rows_to_arrow(&columns, &row_data)?
    } else {
        return Ok(QueryResult::with_batches(
            columns,
            vec![],
            Some(is_read_only),
        ));
    };

    Ok(QueryResult::with_batches(
        columns,
        vec![batch],
        Some(is_read_only),
    ))
}

#[async_trait::async_trait]
/// Database trait 实现：DuckDB
///
/// 核心查询通过 `duckdb::Connection::prepare()` 执行，
/// 然后将结果集转换为 Arrow `RecordBatch`。
impl Database for DuckDbDatabase {
    async fn query(&self, sql: &str) -> Result<QueryResult, CoreError> {
        let _gate = self.enter_connection().await;
        let conn = Arc::clone(&self.conn);
        let sql_owned = sql.to_string();

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| {
                CoreError::database(DatabaseError::Driver {
                    db_type: "duckdb".to_string(),
                    operation: "lock".to_string(),
                    source: e.to_string(),
                })
            })?;

            // B5 / P0.6：不返回行的写语句走 `execute`，拿驱动的真实影响行数
            if !is_read_only_sql(&sql_owned) && !returns_rows(&sql_owned) {
                return execute_writing(&conn, &sql_owned);
            }

            let mut stmt = conn
                .prepare(&sql_owned)
                .map_err(|e| duckdb_query_error(&sql_owned, &e))?;

            let row_data: Vec<Vec<duckdb::types::Value>>;

            {
                let mut rows = stmt
                    .query([])
                    .map_err(|e| duckdb_query_error(&sql_owned, &e))?;

                let mut data: Vec<Vec<duckdb::types::Value>> = Vec::new();
                while let Some(row) = rows
                    .next()
                    .map_err(|e| duckdb_query_error(&sql_owned, &e))?
                {
                    let mut values: Vec<duckdb::types::Value> = Vec::new();
                    for i in 0.. {
                        match row.get::<usize, duckdb::types::Value>(i) {
                            Ok(v) => values.push(v),
                            Err(_) => break,
                        }
                    }
                    data.push(values);
                }
                row_data = data;
            }

            let column_count: usize = if let Some(first) = row_data.first() {
                first.len()
            } else {
                stmt.column_count()
            };

            let columns: Vec<String> = if column_count > 0 {
                (0..column_count)
                    .map(|i| {
                        stmt.column_name(i)
                            .map_or("unknown".to_string(), |v| v.to_string())
                    })
                    .collect()
            } else {
                Vec::new()
            };

            let is_read_only = is_read_only_sql(&sql_owned);
            let row_count = row_data.len();

            let batch = if row_count > 0 {
                duckdb_rows_to_arrow(&columns, &row_data)?
            } else {
                return Ok(QueryResult::with_batches(
                    columns,
                    vec![],
                    Some(is_read_only),
                ));
            };

            Ok(QueryResult::with_batches(
                columns,
                vec![batch],
                Some(is_read_only),
            ))
        })
        .await
        .map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "spawn_blocking".to_string(),
                source: e.to_string(),
            })
        })?
    }

    /// B5d / S0c：DuckDB 的真 push —— 批级迭代，读到 want+1 行就停。
    ///
    /// DuckDB 引擎在本进程内，`ArrowStream` 一 drop 就不再执行剩余批，
    /// 所以 `scanned_hint` 报的是**已交付给我们的行数**（下界，不是引擎内部扫描量；
    /// 与 MySQL 不同 —— 那边 `QueryResult` 归还池时会把剩余结果 drain 掉，扫描量拿不到）。
    ///
    /// 走引擎原生 Arrow（S0c）：`stmt.stream_arrow` 直接交 `RecordBatch`，
    /// 不再 `duckdb_rows_to_arrow` 逐格转置。分页靠批切片完成——跳过的整批直接丢，
    /// 跨边界那批 `slice` 出窗口；多要一行照旧用来判 `extra`。
    /// 代价：分页时列形状以批的 schema 为准（同 SQLite / DBeaver：本页没出现的类型不参与判定）。
    ///
    /// `Next{offset}`：DuckDB 没有游标，跳过的批仍要取出来再丢——省的是保留，不是读取。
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
            FetchOp::Range { lo, hi } => (hi.saturating_sub(lo), lo),
        };

        // 非只读 / 不返回行的语句：退回默认形状（全取一页）。写语句走
        // `execute_writing` 才拿得到真实影响行数，不为它开销逐行通道。
        if !is_read_only_sql(sql) {
            let result = self.query(sql).await?;
            let QueryResult {
                columns,
                column_types,
                payload,
                ..
            } = result;
            let (n, page_rows) = match payload {
                QueryPayload::Rows(rows) => (rows.len() as u64, PageRows::Values(rows)),
                QueryPayload::Batches(batches) => (
                    batches.iter().map(|b| b.num_rows() as u64).sum::<u64>(),
                    PageRows::Arrow(batches),
                ),
            };
            let applied = Applied::complete(n);
            let _flow = sink.push(Page {
                columns,
                column_types,
                rows: page_rows,
                applied,
            });
            return Ok(applied);
        }

        let _gate = self.enter_connection().await;
        let conn = Arc::clone(&self.conn);
        let sql_owned = sql.to_string();

        let (columns, batches, extra, scanned) = tokio::task::spawn_blocking(
            move || -> Result<(Vec<String>, Vec<ArrowBatch>, bool, u64), CoreError> {
                let conn = conn.lock().map_err(|e| {
                    CoreError::database(DatabaseError::Driver {
                        db_type: "duckdb".to_string(),
                        operation: "lock".to_string(),
                        source: e.to_string(),
                    })
                })?;

                let mut stmt = conn
                    .prepare(&sql_owned)
                    .map_err(|e| duckdb_query_error(&sql_owned, &e))?;

                // 走引擎原生 Arrow（S0c）：`stream_arrow` 是批级惰性迭代，取批 / 转 Arrow
                // 的失败以 `Err` 项返回；`query_arrow` 的迭代器在同条件下 panic，不能用。
                //
                // 多要一行仍是「是否到底」的唯一判据（与逐行通道同一口径）：第 want+1 行
                // 只用来判 `extra`，出页前裁掉。`RecordBatch::slice` 是零拷贝引用，裁行不搬数据。
                let need = want.saturating_add(1);
                let mut kept: Vec<ArrowBatch> = Vec::new();
                let mut kept_rows: u64 = 0;
                let mut position: u64 = 0;

                {
                    let stream = stmt
                        .stream_arrow([])
                        .map_err(|e| duckdb_query_error(&sql_owned, &e))?;
                    for batch in stream {
                        let batch = batch.map_err(|e| duckdb_query_error(&sql_owned, &e))?;
                        let n = batch.num_rows() as u64;
                        let batch_start = position;
                        position += n;
                        // 整批都在 skip 之前：这条批只推进位置，不保留。
                        if position <= skip {
                            continue;
                        }
                        let local_start = skip.saturating_sub(batch_start) as usize;
                        let avail = n - local_start as u64;
                        let take = (need - kept_rows).min(avail);
                        if take == 0 {
                            continue;
                        }
                        kept.push(if take == avail && local_start == 0 {
                            batch
                        } else {
                            batch.slice(local_start, take as usize)
                        });
                        kept_rows += take;
                        if kept_rows >= need {
                            break;
                        }
                    }
                }

                // 列名要在 `stream` drop 之后取（Statement 执行完才认列）。
                let column_count = stmt.column_count();
                let columns: Vec<String> = (0..column_count)
                    .map(|i| {
                        stmt.column_name(i)
                            .map_or("unknown".to_string(), |v| v.to_string())
                    })
                    .collect();

                // 只保留前 `want` 行；`extra` 说明还有第 want+1 行。
                let extra = kept_rows > want;
                let mut out: Vec<ArrowBatch> = Vec::new();
                let mut remaining = want;
                for batch in kept {
                    if remaining == 0 {
                        break;
                    }
                    let n = batch.num_rows() as u64;
                    let take = n.min(remaining);
                    out.push(if take == n {
                        batch
                    } else {
                        batch.slice(0, take as usize)
                    });
                    remaining -= take;
                }

                // 批级迭代一次交付整批（DuckDB 出批 2048 行），但「读了多少」要报**下界**：
                // 停条件只要求 skip+want+1 行，多出来的批内行不是我们主动取的，
                // 报上限会与逐行通道的口径（读到 n+1 就停）不一致。
                let scanned = position.min(skip.saturating_add(need));

                Ok((columns, out, extra, scanned))
            },
        )
        .await
        .map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "spawn_blocking".to_string(),
                source: e.to_string(),
            })
        })??;

        let applied = Applied {
            // 声明值取能力表（`fetch::declared_limit`），不在驱动里写第二份。
            limit: declared_limit("duckdb"),
            truncated: extra,
            exhausted: if extra { Exhausted::No } else { Exhausted::Yes },
            scanned_hint: Some(scanned),
            // 续取 = 重新 `prepare` + 从头 drain：期间有写入就可能重复/漏行。
            consistency: Consistency::Moving,
            // `extra` = 多读一行判到底。
            stop: if extra {
                StopReason::ServerLimit
            } else {
                StopReason::Exhausted
            },
        };

        let page_rows = if batches.is_empty() {
            PageRows::Values(Vec::new())
        } else {
            PageRows::Arrow(batches)
        };
        let _flow = sink.push(Page {
            columns,
            // DuckDB 的类型就是 Arrow schema 本身（同一套类型系统），这里没东西可"直报"——
            // 留空让下游按 Arrow schema 取，与本次改动前完全一致。
            column_types: Vec::new(),
            rows: page_rows,
            applied,
        });

        Ok(applied)
    }

    async fn query_with_params(
        &self,
        sql: &str,
        params: Vec<Value>,
    ) -> Result<QueryResult, CoreError> {
        let _gate = self.enter_connection().await;
        let conn = Arc::clone(&self.conn);
        let sql_owned = sql.to_string();

        tokio::task::spawn_blocking(move || duckdb_execute_blocking(conn, sql_owned, params))
            .await
            .map_err(|e| {
                CoreError::database(DatabaseError::Driver {
                    db_type: "duckdb".to_string(),
                    operation: "spawn_blocking".to_string(),
                    source: e.to_string(),
                })
            })?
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
                    db_type: "duckdb".to_string(),
                    operation: "lock".to_string(),
                    source: e.to_string(),
                }))?;

                // B5 / P0.6：不返回行的写语句走 `execute`，拿驱动的真实影响行数
                if !is_read_only_sql(&sql_owned) && !returns_rows(&sql_owned) {
                    return execute_writing(&conn, &sql_owned);
                }

                let mut stmt = conn.prepare(&sql_owned)
                    .map_err(|e| duckdb_query_error(&sql_owned, &e))?;

                let row_data: Vec<Vec<duckdb::types::Value>>;

                {
                    let mut rows = stmt.query([]).map_err(|e| {
                        duckdb_query_error(&sql_owned, &e)
                    })?;

                    let mut data: Vec<Vec<duckdb::types::Value>> = Vec::new();
                    while let Ok(Some(row)) = rows.next() {
                        let mut values: Vec<duckdb::types::Value> = Vec::new();
                        for i in 0.. {
                            match row.get::<usize, duckdb::types::Value>(i) {
                                Ok(v) => values.push(v),
                                Err(_) => break,
                            }
                        }
                        data.push(values);
                    }
                    row_data = data;
                }

                let column_count: usize = if let Some(first) = row_data.first() {
                    first.len()
                } else {
                    stmt.column_count()
                };

                let columns: Vec<String> = if column_count > 0 {
                    (0..column_count)
                        .map(|i| stmt.column_name(i).map_or("unknown", |v| v).to_string())
                        .collect()
                } else {
                    Vec::new()
                };

                let is_read_only = is_read_only_sql(&sql_owned);
                let row_count = row_data.len();

                let batch = if row_count > 0 {
                    duckdb_rows_to_arrow(&columns, &row_data)?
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
                // A3：真取消。`duckdb_interrupt` 从任意线程打断另一线程上正在跑的语句，
                // 阻塞线程里的 `Rows::next` 会以 DuckDB 错误失败（不是继续扫完）。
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
        // 原实现只 `BEGIN TRANSACTION` 就返回共享 `Arc<Mutex<conn>>`，别的查询会混进未提交事务。
        let gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;

        conn.execute("BEGIN TRANSACTION", []).map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "begin_transaction".to_string(),
                source: e.to_string(),
            })
        })?;
        drop(conn);

        Ok(Box::new(DuckDbTransaction::new(
            Arc::clone(&self.conn),
            Arc::clone(&self.tx_leaked),
            gate,
        )))
    }

    fn meta(&self) -> DataSourceMeta {
        DataSourceMeta {
            server_version: self.server_version.clone(),
            ..DataSourceMeta::duckdb()
        }
    }

    async fn ping(&self) -> Result<(), CoreError> {
        let _gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;
        conn.query_row("SELECT 1", [], |r| r.get::<_, i32>(0))
            .map_err(|e| CoreError::database(DatabaseError::query("SELECT 1", e.to_string())))?;
        Ok(())
    }

    /// 目录（catalog）名单 = DuckDB **database** 名单。
    ///
    /// 口径与 DBeaver 的 DuckDB 模型一致（`DuckMetaModel.createCatalogImpl` →
    /// `DuckDBGenericCatalog`）：一个 `.duckdb` 文件就是一个 database、树上一个 catalog；
    /// 通过 `ATTACH` 挂进来的库是**同级** catalog，而不是这个库里的一个 schema。
    ///
    /// 此前写死 `vec!["main"]`：挂载多库后树上永远只有一个 `main`，其余库的对象要么
    /// 完全看不到（`get_schemas` 又按 schema 名跨库串），要么混进 `main` 的名单里。
    ///
    /// `internal = true` 的 `system` / `temp` 是引擎自带库，不是用户数据库，不进名单
    /// （真机探针 2.0.1：`duckdb_databases()` = database_name, database_oid, path,
    /// comment, tags, internal, type, readonly, encrypted, cipher, options）。
    async fn list_catalogs(&self) -> Result<Vec<String>, CoreError> {
        let result = self
            .query(
                "SELECT database_name FROM duckdb_databases() \
                 WHERE NOT internal ORDER BY database_name",
            )
            .await?;
        Ok(crate::utils::batch_to_string_rows(&result)
            .into_iter()
            .filter_map(|row| row.into_iter().next())
            .collect())
    }

    async fn list_tables(
        &self,
        catalog: &str,
        schema: Option<&str>,
    ) -> Result<Vec<crate::NodeInfo>, CoreError> {
        self.get_tables(
            catalog,
            schema.filter(|s| !s.trim().is_empty()).unwrap_or("main"),
        )
        .await
    }

    async fn list_columns(
        &self,
        catalog: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<Vec<ColumnDetail>, CoreError> {
        let detail = self
            .get_table_detail(
                catalog,
                schema.filter(|s| !s.trim().is_empty()).unwrap_or("main"),
                table,
            )
            .await?;
        Ok(detail.columns)
    }

    /// 列举表的所有索引
    ///
    /// DuckDB 通过 `duckdb_indexes()` 表函数获取索引。
    ///
    /// **2026-09-21 真机修正**：原实现查 `index_type` 与 `expression` 两列，而当前
    /// DuckDB（1.5.5）的 `duckdb_indexes()` **两列都不存在**（真实列是 `expressions`，
    /// 复数，且没有索引方法列）—— 于是查询每次都以
    /// `Binder Error: Referenced column "index_type" not found in FROM clause` 失败，
    /// 而属性面板把 `get_indexes` 的错误吞成空 → **DuckDB 的「索引」分区恒为空白，
    /// 且不留任何痕迹**。这类"错在 SQL 里、被上层静默吞掉"的缺陷只有真机套件能抓。
    ///
    /// `expressions` 是**列表**，必须在 SQL 里 `array_to_string`（duckdb-rs 的
    /// `row.get::<String>` 对 `List` 列直接报 `Invalid column type List`）。
    ///
    /// 注：DuckDB 的**主键 / 唯一**走 `duckdb_constraints()`，不在 `duckdb_indexes()` 里
    /// —— 所以这里列出的就是用户显式建的索引。
    /// 列举序列 —— `supports_sequences`（default true）的实现面。
    ///
    /// 此前只声明了能力位、没有实现 → 导航「序列」分区显示了却**永远空**。
    /// `duckdb_sequences()` 的列名是 `sequence_name`（真机核对；不是
    /// `information_schema` 那套三层命名）。
    async fn list_sequences(
        &self,
        catalog: &str,
        schema: Option<&str>,
    ) -> Result<Vec<crate::NodeInfo>, CoreError> {
        // 目录条件与 schema 条件都要有：`duckdb_sequences()` 是全引擎视图，attached 库的
        // 序列会跟在主库序列后面一起返回（此前两者都没过滤）。
        let mut params = vec![Value::Text(catalog.trim().to_string())];
        let mut sql = format!(
            "SELECT sequence_name FROM duckdb_sequences() WHERE {}",
            duckdb_catalog_predicate("database_name")
        );
        if let Some(schema) = schema.filter(|s| !s.trim().is_empty()) {
            sql.push_str(" AND schema_name = ?");
            params.push(Value::Text(schema.to_string()));
        }
        sql.push_str(" ORDER BY sequence_name");
        let result = self.query_with_params(&sql, params).await?;
        Ok(crate::utils::batch_to_string_rows(&result)
            .into_iter()
            .map(|row| crate::NodeInfo::new(row[0].clone(), crate::SchemaObjectKind::Sequence))
            .collect())
    }

    /// 表的汇总事实：行数估计 + 索引个数（一次查 `duckdb_tables()`）。
    ///
    /// 探针实测（本地文件库、2 行 1 索引）：
    /// `estimated_size = 2`、`index_count = 1`、`column_count = 2`。`estimated_size`
    /// 是 DuckDB 维护的**行数估计**（memory/parquet 上通常精确，压缩列存上是估计），
    /// 所以只当估计用。`database_name` 必须一起过滤：attached database 里同名
    /// schema.table 会串；查不到（catalog 对不上）回 `None`，不编 0。
    async fn table_facts(
        &self,
        catalog: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<Option<crate::TableFacts>, CoreError> {
        let schema_name = schema.filter(|s| !s.trim().is_empty()).unwrap_or("main");
        let result = self
            .query_with_params(
                "SELECT estimated_size, index_count FROM duckdb_tables() \
                  WHERE database_name = ? AND schema_name = ? AND table_name = ?",
                vec![
                    Value::Text(catalog.to_string()),
                    Value::Text(schema_name.to_string()),
                    Value::Text(table.to_string()),
                ],
            )
            .await?;

        let rows = crate::utils::batch_to_string_rows(&result);
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        Ok(Some(crate::TableFacts {
            index_count: row[1].parse::<u32>().ok(),
            row_count: row[0].parse::<u64>().ok(),
        }))
    }

    async fn list_indexes(
        &self,
        catalog: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<Vec<IndexDetail>, CoreError> {
        let _gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;

        // duckdb_indexes() 的真实列（1.5.5 实测）：index_name, is_unique, is_primary,
        // expressions（列表）…；**没有** index_type / expression
        // （1.20001.0 / DuckDB 2.0.1 复核：列集扩到 14 列——database_name, database_oid,
        //  schema_name, schema_oid, index_name, index_oid, table_name, table_oid, comment,
        //  tags, is_unique, is_primary, expressions, sql；本查询用到的四列及"没有 index_type /
        //  expression"的结论不变）
        // `database_name` 条件必须有：attached 库里同名 schema.table 的索引会一起返回。
        let mut stmt = conn
            .prepare(&format!(
                "SELECT index_name, is_unique, is_primary,
                        COALESCE(array_to_string(expressions, ','), '')
                   FROM duckdb_indexes()
                  WHERE {} AND schema_name = ? AND table_name = ?
                  ORDER BY index_name",
                duckdb_catalog_predicate("database_name")
            ))
            .map_err(|e| {
                CoreError::database(DatabaseError::query("list_indexes", e.to_string()))
            })?;

        let schema = schema.filter(|s| !s.trim().is_empty()).unwrap_or("main");
        let rows = stmt
            .query_map([catalog.trim(), schema, table], |row| {
                Ok((
                    row.get::<_, String>(0)?,         // index_name
                    row.get::<_, bool>(1)?,           // is_unique
                    row.get::<_, bool>(2)?,           // is_primary
                    row.get::<_, Option<String>>(3)?, // expressions（已 array_to_string）
                ))
            })
            .map_err(|e| {
                CoreError::database(DatabaseError::query("list_indexes", e.to_string()))
            })?;

        let mut indexes = Vec::new();
        for row in rows {
            match row {
                Ok((name, is_unique, is_primary, expressions)) => {
                    // `expressions` 已经是 `col1,col2` 形态（`array_to_string` 的产物）。
                    // 索引表达式（如 `lower(name)`）原样保留 —— 那是用户写的东西，
                    // 不要在这里"洗"成列名。
                    let column_names: Vec<String> = expressions
                        .as_deref()
                        .map(|e| {
                            e.split(',')
                                .map(|s| s.trim().trim_matches('"').to_string())
                                .filter(|s| !s.is_empty())
                                .collect()
                        })
                        .unwrap_or_default();

                    indexes.push(IndexDetail {
                        name,
                        table_name: table.to_string(),
                        column_names,
                        is_unique,
                        is_primary,
                        // 索引方法（btree / art…）当前 DuckDB 不暴露，如实留空
                        index_type: None,
                        comment: None,
                    });
                }
                Err(e) => {
                    tracing::warn!("DuckDB list_indexes row error: {}", e);
                }
            }
        }

        Ok(indexes)
    }

    async fn register_external_database(
        &self,
        name: &str,
        driver: &str,
        connection_string: &str,
    ) -> Result<(), CoreError> {
        let _gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;

        let sql = format!(
            "ATTACH '{}' AS {} (TYPE '{}')",
            connection_string, name, driver
        );
        conn.execute(&sql, []).map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "register_external_database".to_string(),
                source: e.to_string(),
            })
        })?;

        Ok(())
    }

    async fn create_external_table(
        &self,
        external_db_name: &str,
        schema_name: &str,
        table_name: &str,
        external_table_name: &str,
    ) -> Result<(), CoreError> {
        let _gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;

        let sql = format!(
            "CREATE EXTERNAL TABLE {}.{} AS SELECT * FROM {}.{}",
            schema_name, table_name, external_db_name, external_table_name
        );
        conn.execute(&sql, []).map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "create_external_table".to_string(),
                source: e.to_string(),
            })
        })?;

        Ok(())
    }

    /// 列举约束（`duckdb_constraints()`）。
    ///
    /// 为什么必须补：本方法此前**没实现**，而 `MetadataBrowser::get_constraints` 是
    /// `self.list_constraints(...)` 的纯转发 → 落到 trait 默认空实现 →
    /// **属性面板的「约束」分区恒为空**（与已修的「序列 / 触发器被空实现遮蔽」同一形态）。
    ///
    /// DuckDB 有现成的 `duckdb_constraints()`，而且比 `information_schema` 更全：
    /// `constraint_name`（真名字，如 `t_id_pkey`）、`referenced_table` /
    /// `referenced_column_names`（外键目标）都是它独有的。
    ///
    /// 两点要注意：
    /// * 列表列（`constraint_column_names` / `referenced_column_names`）**以文本返回**
    ///   （`[a, b]` / `[]`），不是分隔字符串，所以要拆方括号；
    /// * `duckdb_constraints()` 把 `NOT NULL` 也算一类约束 —— **有意过滤掉**：
    ///   属性面板「列」分区里已有「非空」一列，再来一行约束是重复噪音。
    async fn list_constraints(
        &self,
        catalog: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<Vec<ConstraintDetail>, CoreError> {
        let _gate = self.enter_connection().await;
        let conn = self.conn.lock().map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "lock".to_string(),
                source: e.to_string(),
            })
        })?;

        let mut stmt = conn
            .prepare(&format!(
                // 列表列**必须在 SQL 里转成文本**：duckdb-rs 的 `row.get::<String>` 对
                // `List` 类型的列会直接报 `Invalid column type List`（探针实测）。
                // `array_to_string` 比 `CAST(... AS VARCHAR)` 更干净（不用再拆方括号）。
                // `database_name` 条件：attached 库同名 schema.table 的约束不混进来。
                "SELECT constraint_name, constraint_type,
                        COALESCE(array_to_string(constraint_column_names, ','), ''),
                        COALESCE(referenced_table, ''),
                        COALESCE(array_to_string(referenced_column_names, ','), '')
                   FROM duckdb_constraints()
                  WHERE {} AND schema_name = ? AND table_name = ? AND constraint_type <> 'NOT NULL'
                  ORDER BY constraint_index",
                duckdb_catalog_predicate("database_name")
            ))
            .map_err(|e| {
                CoreError::database(DatabaseError::query("list_constraints", e.to_string()))
            })?;

        let schema = schema.filter(|s| !s.trim().is_empty()).unwrap_or("main");
        let rows = stmt
            .query_map([catalog.trim(), schema, table], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?, // constraint_name
                    row.get::<_, String>(1)?,         // constraint_type
                    row.get::<_, Option<String>>(2)?, // constraint_column_names（已 array_to_string）
                    row.get::<_, String>(3)?,         // referenced_table
                    row.get::<_, Option<String>>(4)?, // referenced_column_names（已 array_to_string）
                ))
            })
            .map_err(|e| {
                CoreError::database(DatabaseError::query("list_constraints", e.to_string()))
            })?;

        let mut out: Vec<ConstraintDetail> = Vec::new();
        for row in rows {
            let (name, kind, cols, ref_table, ref_cols) = row.map_err(|e| {
                CoreError::database(DatabaseError::query("list_constraints_row", e.to_string()))
            })?;
            out.push(ConstraintDetail {
                name: name.unwrap_or_default(),
                table_name: table.to_string(),
                constraint_type: kind,
                column_names: parse_duckdb_list(&cols.unwrap_or_default()),
                referenced_table: (!ref_table.is_empty()).then_some(ref_table),
                referenced_columns: parse_duckdb_list(&ref_cols.unwrap_or_default()),
                // DuckDB 的外键规则目前不在 duckdb_constraints() 里 —— 如实留空，
                // 不猜一个 "NO ACTION" 出来
                update_rule: None,
                delete_rule: None,
            });
        }
        Ok(out)
    }

    fn as_metadata_browser(&self) -> Option<&dyn crate::MetadataBrowser> {
        Some(self)
    }

    /// 结构化执行计划只在本驱动上实现（其余方言走 sqlglot 静态计划）
    fn as_duckdb(&self) -> Option<&crate::native::duckdb::DuckDbDatabase> {
        Some(self)
    }

    /// 源版 DDL：`duckdb_tables()` / `duckdb_views()` 的 `sql` 列存着建对象的原文
    /// （真机确认：表与视图都有，临时表也在 `duckdb_tables()` 里）。
    async fn get_table_ddl(
        &self,
        catalog: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<Option<String>, CoreError> {
        // 三条件缺一不可：attached 库的同名视图 / 表会跟主库一起返回（`UNION ALL` 还会
        // 让两份 DDL 都进结果集）。catalog 空串按当前库处理，与其它内省同一口径。
        let schema = schema.filter(|s| !s.trim().is_empty()).unwrap_or("main");
        let result = self
            .query_with_params(
                "SELECT sql FROM duckdb_tables() \
                  WHERE database_name = COALESCE(NULLIF(?1, ''), current_database()) \
                    AND schema_name = ?2 AND table_name = ?3 \
                 UNION ALL \
                 SELECT sql FROM duckdb_views() \
                  WHERE database_name = COALESCE(NULLIF(?1, ''), current_database()) \
                    AND schema_name = ?2 AND view_name = ?3",
                vec![
                    Value::Text(catalog.trim().to_string()),
                    Value::Text(schema.to_string()),
                    Value::Text(table.to_string()),
                ],
            )
            .await?;
        Ok(result
            .columns
            .iter()
            .position(|c| c == "sql")
            .and_then(|idx| {
                crate::utils::batch_to_string_rows(&result)
                    .into_iter()
                    .next()
                    .and_then(|row| row.get(idx).cloned())
            })
            .filter(|s| !s.trim().is_empty()))
    }
}

/// catalog 谓词：`{column} = COALESCE(NULLIF(?, ''), current_database())`。
///
/// 元数据层把"未指定 catalog"归一成空串传下来（`metadata_service` 的口径注释），
/// 空串在这里落回当前库 —— 不必为了一次过滤多发一条 `SELECT current_database()`。
/// 绑定参数时 catalog 必须排在**第一个**占位符位。
///
/// 真机口径（DuckDB 2.0.1 探针）：`duckdb_databases()` / `duckdb_tables()` /
/// `duckdb_views()` / `duckdb_indexes()` / `duckdb_constraints()` / `duckdb_sequences()`
/// 都有 `database_name` 列；`information_schema.schemata` 是 `catalog_name`，
/// `information_schema.tables` / `.columns` 是 `table_catalog`。
fn duckdb_catalog_predicate(column: &str) -> String {
    format!("{column} = COALESCE(NULLIF(?, ''), current_database())")
}

/// DuckDB 事务句柄
///
/// 持有事务门闩（`OwnedMutexGuard<()>`）直到 commit/rollback：DuckDB 的
/// `BEGIN TRANSACTION` 是连接级状态，不挡住其他入口就会被卷进未提交事务。
/// 事务结束后立刻 `take()` 释放门闩；未结束就被丢弃则留标记，下一次进连接补 `ROLLBACK`。
pub struct DuckDbTransaction {
    conn: Arc<Mutex<Connection>>,
    leaked: Arc<std::sync::atomic::AtomicBool>,
    gate: Option<tokio::sync::OwnedMutexGuard<()>>,
    committed: bool,
}

impl DuckDbTransaction {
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
impl Transaction for DuckDbTransaction {
    async fn query(&mut self, sql: &str) -> Result<QueryResult, CoreError> {
        if self.gate.is_none() {
            return Err(CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "query".to_string(),
                source: "Transaction already closed".to_string(),
            }));
        }
        // duckdb crate 是同步库：事务内语句必须挪进阻塞线程池，否则 (a) 单任务 runtime
        // 被 sync 代码占死，`tokio::time::timeout` 到点也无法 poll（事务超时是摆设）；
        // (b) 外层超时放弃等待后，阻塞线程里的语句虽会被继续执行，但连接关闭
        //（ConnectionManager 的止损路径）即触发服务端中止。与 `Database::query`
        // 同款包法（见本文件 :404）。
        let conn = Arc::clone(&self.conn);
        let sql_owned = sql.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().map_err(|e| {
                CoreError::database(DatabaseError::Driver {
                    db_type: "duckdb".to_string(),
                    operation: "lock".to_string(),
                    source: e.to_string(),
                })
            })?;

            // B5 / P0.6：事务内的写语句同样要真实影响行数
            if !is_read_only_sql(&sql_owned) && !returns_rows(&sql_owned) {
                return execute_writing(&conn, &sql_owned);
            }

            let mut stmt = conn
                .prepare(&sql_owned)
                .map_err(|e| duckdb_query_error(&sql_owned, &e))?;

            let row_data: Vec<Vec<duckdb::types::Value>>;

            {
                let mut rows = stmt
                    .query([])
                    .map_err(|e| duckdb_query_error(&sql_owned, &e))?;

                let mut data: Vec<Vec<duckdb::types::Value>> = Vec::new();
                while let Ok(Some(row)) = rows.next() {
                    let mut values: Vec<duckdb::types::Value> = Vec::new();
                    for i in 0.. {
                        match row.get::<usize, duckdb::types::Value>(i) {
                            Ok(v) => values.push(v),
                            Err(_) => break,
                        }
                    }
                    data.push(values);
                }
                row_data = data;
            }

            let column_count: usize = if let Some(first) = row_data.first() {
                first.len()
            } else {
                stmt.column_count()
            };

            let columns: Vec<String> = if column_count > 0 {
                (0..column_count)
                    .map(|i| stmt.column_name(i).map_or("unknown", |v| v).to_string())
                    .collect()
            } else {
                Vec::new()
            };

            // 与其它路径同一口径：这里的旧写法还漏了 EXPLAIN / PRAGMA（同一条查询在
            // `query` 与事务两条路上会被判成不同的东西）。
            let is_read_only = is_read_only_sql(&sql_owned);
            let row_count = row_data.len();

            let batch = if row_count > 0 {
                duckdb_rows_to_arrow(&columns, &row_data)?
            } else {
                return Ok(QueryResult::with_batches(
                    columns,
                    vec![],
                    Some(is_read_only),
                ));
            };

            Ok(QueryResult::with_batches(
                columns,
                vec![batch],
                Some(is_read_only),
            ))
        })
        .await
        .map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "spawn_blocking".to_string(),
                source: e.to_string(),
            })
        })?
    }

    /// 带参数的语句（K8a）：与事务外走**同一个执行体**（`duckdb_execute_blocking`）
    ///
    /// 为什么不复用上面的 `query`：那条是既有行为（无参数、`row.get` 逐格取），
    /// 不动它就没有回归面；参数化是新增能力，落在 helper 上，将来两条可以合并。
    async fn query_with_params(
        &mut self,
        sql: &str,
        params: Vec<Value>,
    ) -> Result<QueryResult, CoreError> {
        if self.gate.is_none() {
            return Err(CoreError::database(DatabaseError::Driver {
                db_type: "duckdb".to_string(),
                operation: "query_with_params".to_string(),
                source: "Transaction already closed".to_string(),
            }));
        }
        let conn = Arc::clone(&self.conn);
        let sql_owned = sql.to_string();
        tokio::task::spawn_blocking(move || duckdb_execute_blocking(conn, sql_owned, params))
            .await
            .map_err(|e| {
                CoreError::database(DatabaseError::Driver {
                    db_type: "duckdb".to_string(),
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
                        db_type: "duckdb".to_string(),
                        operation: "lock".to_string(),
                        source: e.to_string(),
                    })
                })?;

                conn.execute("COMMIT", []).map_err(|e| {
                    CoreError::database(DatabaseError::Driver {
                        db_type: "duckdb".to_string(),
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
                        db_type: "duckdb".to_string(),
                        operation: "lock".to_string(),
                        source: e.to_string(),
                    })
                })?;

                if let Err(e) = conn.execute("ROLLBACK", []) {
                    tracing::warn!("DuckDB transaction rollback error: {}", e);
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

impl Drop for DuckDbTransaction {
    fn drop(&mut self) {
        if !self.committed {
            self.leaked.store(true, std::sync::atomic::Ordering::SeqCst);
            tracing::warn!(
                target: "duckdb",
                "事务未经 commit/rollback 被丢弃：下次进连接会补 ROLLBACK"
            );
        }
    }
}

#[async_trait::async_trait]
impl crate::MetadataBrowser for DuckDbDatabase {
    /// DuckDB 的 schema 是**真实层级**（`CREATE SCHEMA s1` 是一等对象）。此前按
    /// 「单库 main」压平（`has_schema_level = false`）→ 非 `main` schema 的对象在
    /// 导航里完全不可见。现已按传入 schema 内省（表 / 列 / 索引 / 约束同步）。
    fn has_schema_level(&self) -> bool {
        true
    }

    // S5-A① 能力位：DuckDB 支持视图 / 序列内省；无存储过程（标量/表函数
    // 走宏，无独立例程序语义）与触发器（`CREATE TRIGGER` 不支持）。
    fn supports_routines(&self) -> bool {
        false
    }

    fn supports_triggers(&self) -> bool {
        false
    }

    async fn get_catalogs(&self) -> Result<Vec<crate::NodeInfo>, CoreError> {
        Ok(self
            .list_catalogs()
            .await?
            .into_iter()
            .map(|name| crate::NodeInfo::new(name, crate::SchemaObjectKind::Catalog))
            .collect())
    }

    async fn get_schemas(&self, catalog: &str) -> Result<Vec<crate::NodeInfo>, CoreError> {
        // `catalog_name` 必须过滤：每个 attached database 都有自己的 `main`
        // （真机探针 2.0.1：attach 后 schemata 里 att1.main 与主库 main 各一行）。
        // 旧实现没有 catalog 条件、只能靠 `DISTINCT` 把同名 `main` 压成一行——代价是
        // 别人库里的 schema（as1 / s1）全混进同一个节点，等于串库。
        // 系统 schema 在 2.0.1 里挂在 `system` **库**下而不是用户库下（探针实测：
        // `system.information_schema` / `system.main` / `system.pg_catalog`），
        // 按 catalog 过滤后本就列不出来 —— 也就是说 DuckDB 的「显示系统对象」开关
        // 在 schema 层没有可显示对象。真要看系统表得单独查 `system` 库，
        // 而不是把这里的 catalog 条件放宽（那会重新串库）。
        let result = self
            .query_with_params(
                &format!(
                    "SELECT schema_name FROM information_schema.schemata \
                     WHERE {} ORDER BY schema_name",
                    duckdb_catalog_predicate("catalog_name")
                ),
                vec![Value::Text(catalog.trim().to_string())],
            )
            .await?;
        Ok(crate::utils::batch_to_string_rows(&result)
            .into_iter()
            .map(|row| crate::NodeInfo::new(row[0].clone(), crate::SchemaObjectKind::Schema))
            .collect())
    }

    async fn get_tables(
        &self,
        catalog: &str,
        schema: &str,
    ) -> Result<Vec<crate::NodeInfo>, CoreError> {
        let result = self
            .query_with_params(
                &format!(
                    "SELECT table_name, table_type FROM information_schema.tables \
                     WHERE {} AND table_schema = ? ORDER BY table_name",
                    duckdb_catalog_predicate("table_catalog")
                ),
                vec![
                    Value::Text(catalog.trim().to_string()),
                    Value::Text(schema.to_string()),
                ],
            )
            .await?;
        let nodes: Vec<crate::NodeInfo> = match &result.payload {
            QueryPayload::Batches(batches) => batches
                .iter()
                .flat_map(|batch| (0..batch.num_rows()).map(move |row_idx| (batch, row_idx)))
                .filter_map(|(batch, row_idx)| {
                    if let (Some(name_arr), Some(type_arr)) = (
                        batch.column(0).as_any().downcast_ref::<StringArray>(),
                        batch.column(1).as_any().downcast_ref::<StringArray>(),
                    ) {
                        let table_type = type_arr.value(row_idx);
                        let kind = if table_type == "VIEW" {
                            crate::SchemaObjectKind::View
                        } else {
                            crate::SchemaObjectKind::Table
                        };
                        Some(crate::NodeInfo::new(
                            name_arr.value(row_idx).to_string(),
                            kind,
                        ))
                    } else {
                        None
                    }
                })
                .collect(),
            QueryPayload::Rows(_) => Vec::new(),
        };
        Ok(nodes)
    }

    async fn get_table_detail(
        &self,
        catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<crate::NodeDetail, CoreError> {
        // 列序契约见 `utils::PG_TABLE_DETAIL_SQL` 的文档；catalog / schema / 表名都走参数绑定。
        // catalog 这一条不能省：attached 库里有同名 schema.table 时，不带 catalog 会把
        // 别人库的列拼进来（真机探针：`t1` 在主库与 att1 的 s1 下各有一份）。
        let result = self
            .query_with_params(
                crate::utils::DUCK_TABLE_DETAIL_SQL,
                vec![
                    Value::Text(catalog.trim().to_string()),
                    Value::Text(schema.to_string()),
                    Value::Text(table.to_string()),
                ],
            )
            .await?;
        let columns = crate::utils::columns_from_detail_rows(&result);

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// DuckDB 的 schema 是**真实层级**：此前按「单库 main」压平
    /// （`has_schema_level = false`），且表 / 列 / 索引 / 约束四处都硬编码
    /// `main` → `CREATE SCHEMA s1` 里的对象在导航、属性面板里都不可见。
    /// 属性面板要的「行数估计 + 索引个数」此前恒空（`table_facts` 未覆写）。
    /// 探针核实 `duckdb_tables()` 带 `estimated_size` / `index_count`，一条 SQL 即可；
    /// 这里同时钉住「非 main schema 也要按 schema 命中」与「查不到回 None」。
    #[tokio::test]
    async fn table_facts_reads_the_duck_catalog() -> Result<(), CoreError> {
        let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("rds_duckdb_facts_{id}"));
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join("facts.duckdb");
        let db = DuckDbDatabase::new(&format!("duckdb://{}", path.display()))?;

        db.query("DROP SCHEMA IF EXISTS s1 CASCADE").await?;
        db.query("CREATE SCHEMA s1").await?;
        db.query("CREATE TABLE s1.t(a INT, b INT)").await?;
        db.query("CREATE INDEX i_a ON s1.t(a)").await?;
        db.query("INSERT INTO s1.t VALUES (1,2),(3,4)").await?;

        let facts = db
            .table_facts("facts", Some("s1"), "t")
            .await?
            .expect("存在的表必须给出事实");
        assert_eq!(facts.row_count, Some(2), "两行；estimated_size 即行数估计");
        assert_eq!(facts.index_count, Some(1), "一个二级索引");

        assert!(
            db.table_facts("facts", Some("s1"), "nope").await?.is_none(),
            "查不到的表不能编一个 0 出来"
        );
        Ok(())
    }

    /// 面板 / 导航给 DuckDB 传空 schema（无 schema 层调用方的默认）时，`table_schema = ?`
    /// 绑定空串会**静默 0 行 / 0 列**——面板显示「没有列」而不是报错。真机踩过（见
    /// `crates/database/tests/mysql_property_panel.rs` 的同构故障），这里把空串兜到 `main`。
    #[tokio::test]
    async fn blank_schema_falls_back_to_main() -> Result<(), CoreError> {
        let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("rds_duckdb_blank_{id}"));
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join("blank.duckdb");
        let db = DuckDbDatabase::new(&format!("duckdb://{}", path.display()))?;

        db.query("DROP TABLE IF EXISTS t").await?;
        db.query("CREATE TABLE t(a INT, b TEXT)").await?;
        db.query("CREATE INDEX i_a ON t(a)").await?;

        // catalog 两档都要通：显式真名（文件主干 `blank`）与空串（→ current_database()）。
        let explicit = db.list_columns("blank", Some("main"), "t").await?;
        let blank = db.list_columns("", Some(""), "t").await?;
        let missing = db.list_columns("", None, "t").await?;
        assert_eq!(explicit.len(), 2, "对照：显式 catalog + main 应有两列");
        assert_eq!(
            blank.len(),
            2,
            "空 schema 必须兜到 main，不能静默 0 列：{:?}",
            blank
        );
        assert_eq!(missing.len(), 2, "None 也走同一兜底");

        let idx_explicit =
            <DuckDbDatabase as crate::MetadataBrowser>::get_indexes(&db, "blank", "main", "t")
                .await?;
        let idx_blank =
            <DuckDbDatabase as crate::MetadataBrowser>::get_indexes(&db, "", "", "t").await?;
        assert_eq!(
            idx_blank.len(),
            idx_explicit.len(),
            "空 schema 的索引条数必须与显式 main 一致"
        );
        assert!(!idx_blank.is_empty(), "索引不能是 0 条：{:?}", idx_blank);
        Ok(())
    }

    /// trait 默认 `introspect_schema_objects` 的空 schema 口径。DuckDB 有真实 schema 层，
    /// `list_tables` 会把空串原样绑进 `table_schema = ?` → 一条都列不出来；而导航
    /// worker 对「无 schema 层调用方」传的正是空串。SQLite 对这个用例不敏感（它忽略
    /// `schema` 只用 catalog），所以钉在 DuckDB 上。
    #[tokio::test]
    async fn introspect_schema_objects_accepts_blank_schema() -> Result<(), CoreError> {
        let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("rds_duck_introspect_{id}"));
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join("introspect.duckdb");
        let db = DuckDbDatabase::new(&format!("duckdb://{}", path.display()))?;

        db.query("DROP VIEW IF EXISTS v").await?;
        db.query("DROP TABLE IF EXISTS t").await?;
        db.query("CREATE TABLE t(a INT, b TEXT)").await?;
        db.query("CREATE VIEW v AS SELECT a FROM t").await?;

        let objs =
            <DuckDbDatabase as crate::Database>::introspect_schema_objects(&db, "", "").await?;
        let names: Vec<&str> = objs.tables.iter().map(|n| n.name.as_str()).collect();
        assert!(
            names.contains(&"t"),
            "空 schema 必须兜到 main，实际 {names:?}"
        );
        assert!(
            names.contains(&"v"),
            "视图也在 list_tables 结果里，实际 {names:?}"
        );

        let control = db.list_tables("", Some("main")).await?;
        assert_eq!(
            objs.tables.len(),
            control.len(),
            "空串口径必须与显式 main 一致"
        );
        Ok(())
    }

    #[tokio::test]
    async fn schema_layer_is_real_and_introspection_is_schema_aware() -> Result<(), CoreError> {
        let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("rds_duckdb_schema_{id}"));
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join("schema.duckdb");
        let db = DuckDbDatabase::new(&format!("duckdb://{}", path.display()))?;
        assert!(
            <DuckDbDatabase as crate::MetadataBrowser>::has_schema_level(&db),
            "DuckDB 有真实 schema 层，导航不能把它压平成 main"
        );

        db.query("DROP SCHEMA IF EXISTS s1 CASCADE").await?;
        db.query("CREATE SCHEMA s1").await?;
        db.query("CREATE TABLE s1.t(a INT, b INT, PRIMARY KEY(b))")
            .await?;
        db.query("CREATE INDEX i_s1_t ON s1.t(a)").await?;
        // 故意在 main 放同名表、列数不同（1 列）：若内省仍按 `main` 取，
        // `s1.t` 的列详情会串成 `main.t` 的那一列。
        db.query("DROP TABLE IF EXISTS main.t").await?;
        db.query("CREATE TABLE main.t(x BIGINT)").await?;

        let schemas = <DuckDbDatabase as crate::MetadataBrowser>::get_schemas(&db, "").await?;
        let names: Vec<&str> = schemas.iter().map(|n| n.name.as_str()).collect();
        assert!(names.contains(&"main"), "main 必须在：{names:?}");
        assert!(names.contains(&"s1"), "用户 schema 必须在：{names:?}");
        assert_eq!(
            names.iter().filter(|n| **n == "main").count(),
            1,
            "main 不能重复（schemata 每个 attached db 各给一行）：{names:?}"
        );
        assert!(
            !names.contains(&"information_schema") && !names.contains(&"pg_catalog"),
            "系统 schema 挂在 system 库下，不应混进用户库：{names:?}"
        );

        let catalogs = <DuckDbDatabase as crate::MetadataBrowser>::get_catalogs(&db).await?;
        let cat_names: Vec<&str> = catalogs.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(
            cat_names,
            vec!["schema"],
            "catalog 名单 = 数据库名（文件主干），且 internal 的 system / temp 不出现"
        );

        let s1_tables = db.list_tables("", Some("s1")).await?;
        assert_eq!(s1_tables.len(), 1, "{s1_tables:?}");
        assert_eq!(s1_tables[0].name, "t");

        let main_tables = db.list_tables("", None).await?;
        assert!(
            main_tables.iter().any(|n| n.name == "t"),
            "main schema 里的同名表也必须在：{main_tables:?}"
        );

        let cols = db.list_columns("", Some("s1"), "t").await?;
        assert_eq!(
            cols.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"],
            "列详情必须按 schema 取（不能串到 main.t 的 x）"
        );
        assert!(
            cols.iter().any(|c| c.is_primary_key),
            "主键列要标出来：{cols:?}"
        );

        let idx = db.list_indexes("", Some("s1"), "t").await?;
        assert_eq!(idx.len(), 1, "{idx:?}");
        assert_eq!(idx[0].name, "i_s1_t");

        let cons = db.list_constraints("", Some("s1"), "t").await?;
        assert!(
            cons.iter().any(|c| c.constraint_type == "PRIMARY KEY"),
            "约束必须按 schema 取：{cons:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// ATTACH 进来的库是**同级 catalog**，不是主库里的一个 schema —— 对齐 DBeaver 的
    /// DuckDB 模型（`DuckMetaModel.createCatalogImpl` → `DuckDBGenericCatalog`：一个
    /// `.duckdb` 文件就是一个 database / catalog）。
    ///
    /// 这条用例钉的是「旧实现必串库」的三个点：`list_catalogs` 写死 `main`（attached 库
    /// 根本不出现在树上）、`get_schemas` 无 catalog 条件（只能靠 DISTINCT 压同名 `main`，
    /// 别人的 `as1` 会混进来）、`get_tables` 只有 `table_schema` 条件（同名
    /// `s1.t` 两库各一份，取到哪份看引擎顺序）。
    #[tokio::test]
    async fn attached_databases_are_sibling_catalogs() -> Result<(), CoreError> {
        let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("rds_duckdb_attach_{}_{id}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).ok();
        let main_path = dir.join("primary_db.duckdb");
        let att_path = dir.join("attached_db.duckdb");
        let db = DuckDbDatabase::new(&format!("duckdb://{}", main_path.display()))?;

        // 两库放同名 schema + 同名表，列数不同：串库时列详情会立刻对不上。
        db.query("DROP SCHEMA IF EXISTS s1 CASCADE").await?;
        db.query("CREATE SCHEMA s1").await?;
        db.query("CREATE TABLE s1.t(a INT, b INT, PRIMARY KEY(a))")
            .await?;
        db.query("CREATE INDEX i_main ON s1.t(b)").await?;
        db.query(&format!(
            "ATTACH '{}' AS att1",
            att_path.display().to_string().replace('\\', "/")
        ))
        .await?;
        db.query("DROP SCHEMA IF EXISTS att1.as1 CASCADE").await?;
        db.query("CREATE SCHEMA att1.as1").await?;
        db.query("CREATE TABLE att1.as1.t(x BIGINT)").await?;

        // 1) catalog 层：主库 + attached 库各一个，internal 的 system / temp 不出现。
        let catalogs = <DuckDbDatabase as crate::MetadataBrowser>::get_catalogs(&db).await?;
        let mut cat_names: Vec<&str> = catalogs.iter().map(|n| n.name.as_str()).collect();
        cat_names.sort_unstable();
        assert_eq!(
            cat_names,
            vec!["att1", "primary_db"],
            "catalog 名单必须是数据库名，且不含 internal 库"
        );

        // 2) schema 层按 catalog 隔离：att1 的 as1 不能出现在主库节点下。
        let main_schemas =
            <DuckDbDatabase as crate::MetadataBrowser>::get_schemas(&db, "primary_db").await?;
        let main_names: Vec<&str> = main_schemas.iter().map(|n| n.name.as_str()).collect();
        assert!(main_names.contains(&"s1"), "主库要有 s1：{main_names:?}");
        assert!(
            !main_names.contains(&"as1"),
            "attached 库的 schema 不能混进主库：{main_names:?}"
        );
        let att_schemas =
            <DuckDbDatabase as crate::MetadataBrowser>::get_schemas(&db, "att1").await?;
        let att_names: Vec<&str> = att_schemas.iter().map(|n| n.name.as_str()).collect();
        assert!(att_names.contains(&"as1"), "att1 要有 as1：{att_names:?}");

        // 3) 表 / 列 / 索引 / 约束 / DDL 全部按 catalog 命中，不串到同名 s1.t。
        let main_tables = db.list_tables("primary_db", Some("s1")).await?;
        assert_eq!(main_tables.len(), 1, "{main_tables:?}");
        let main_cols = db.list_columns("primary_db", Some("s1"), "t").await?;
        assert_eq!(
            main_cols
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "b"],
            "主库 s1.t 是两列"
        );
        let att_cols = db.list_columns("att1", Some("as1"), "t").await?;
        assert_eq!(
            att_cols.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec!["x"],
            "att1 的同名表只有一列（串库时会读成主库那份）"
        );
        assert_eq!(
            db.list_indexes("primary_db", Some("s1"), "t").await?.len(),
            1,
            "主库索引只算自己那份"
        );
        assert!(
            db.list_indexes("att1", Some("as1"), "t").await?.is_empty(),
            "att1 没有二级索引，不能把主库的算进来"
        );
        assert!(
            db.list_constraints("primary_db", Some("s1"), "t")
                .await?
                .iter()
                .any(|c| c.constraint_type == "PRIMARY KEY"),
            "主库主键要在"
        );

        let main_ddl = db
            .get_table_ddl("primary_db", Some("s1"), "t")
            .await?
            .expect("主库表的 DDL 必须取到");
        let att_ddl = db
            .get_table_ddl("att1", Some("as1"), "t")
            .await?
            .expect("att1 表的 DDL 必须取到");
        // DuckDB 的 `CREATE TABLE` 不给列名加引号，按类型片段核对。
        assert!(
            main_ddl.contains("b INTEGER") && !main_ddl.contains("x BIGINT"),
            "DDL 不能串库：{main_ddl}"
        );
        assert!(
            att_ddl.contains("x BIGINT") && !att_ddl.contains("b INTEGER"),
            "DDL 不能串库：{att_ddl}"
        );

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// 序列：`supports_sequences`（default true）必须有实现面，否则导航
    /// 「序列」分区显示了却**永远空**。
    #[tokio::test]
    async fn list_sequences_reads_duckdb_catalog() -> Result<(), CoreError> {
        let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("rds_duckdb_seq_{id}"));
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join("seq.duckdb");
        let db = DuckDbDatabase::new(&format!("duckdb://{}", path.display()))?;

        // 临时库文件按序号命名，重跑会命中上一次的库文件；先清掉残留对象。
        db.query("DROP SEQUENCE IF EXISTS seq_a").await?;
        db.query("CREATE SEQUENCE seq_a START 1").await?;
        let sequences = db.list_sequences("", None).await?;
        assert_eq!(
            sequences.len(),
            1,
            "空库里只有这一条用户序列：{sequences:?}"
        );
        let found = sequences.iter().find(|n| n.name == "seq_a");
        assert!(found.is_some(), "序列必须被内省出来：{sequences:?}");
        assert_eq!(found.unwrap().kind, crate::SchemaObjectKind::Sequence);

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    fn props(pairs: &[(&str, &str)]) -> std::collections::HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// 取开库错误的消息（`DuckDbDatabase` 不是 `Debug`，用不了 `expect_err`）。
    fn open_err(url: &str, props: &std::collections::HashMap<String, String>) -> String {
        match DuckDbDatabase::new_with_properties(url, props) {
            Ok(_) => panic!("本该开库失败却成功了：{url}"),
            Err(e) => e.to_string(),
        }
    }

    /// 取值白名单：合法值能规划出 `SET`，非法值报错并带上键与值。
    #[test]
    fn planning_accepts_whitelisted_values_and_rejects_the_rest() {
        let plan = plan_connection(&props(&[
            ("memoryLimit", "256MB"), // 旧驼峰名 → 规范名
            ("threads", "2"),
            ("preserveInsertionOrder", "false"),
            ("accessMode", "read_only"),
            ("无关键", "1"),
        ]))
        .expect("合法属性应能规划");
        let applied: Vec<&str> = plan.settings.iter().map(|s| s.applied_as).collect();
        assert_eq!(
            applied,
            vec!["memory_limit", "preserve_insertion_order", "threads"],
            "按 key 排序、别名归到规范名"
        );
        assert_eq!(plan.access_mode, Some(AccessMode::ReadOnly));
        assert_eq!(plan.unknown, vec!["无关键".to_string()]);

        // 三个落盘目录（用户连接库的项目级默认）必须能规划出 SET，且不进「未识别」
        let dirs = plan_connection(&props(&[
            ("secret_directory", "D:/p/.RSmeta/secrets"),
            ("extensionDirectory", "D:/p/.RSmeta/duckdb/extensions"),
            ("home_directory", "D:/p"),
        ]))
        .expect("目录键应在白名单内");
        let dir_applied: Vec<&str> = dirs.settings.iter().map(|s| s.applied_as).collect();
        assert_eq!(
            dir_applied,
            vec!["extension_directory", "home_directory", "secret_directory"],
            "按 key 排序"
        );
        assert!(
            dirs.unknown.is_empty(),
            "目录键不该落进未识别：{:?}",
            dirs.unknown
        );

        // 非法值：报错要能看见键与值
        let err = plan_connection(&props(&[("threads", "many")]))
            .expect_err("线程数必须是整数")
            .to_string();
        assert!(err.contains("threads") && err.contains("many"), "{err}");
        let err = plan_connection(&props(&[("memory_limit", "lots")]))
            .expect_err("尺寸字面量必须白名单")
            .to_string();
        assert!(err.contains("1GB"), "{err}");
        let err = plan_connection(&props(&[("temp_directory", "C:\\tmp'; DROP TABLE t")]))
            .expect_err("目录不能带引号 / 分号")
            .to_string();
        assert!(err.contains("temp_directory"), "{err}");
        assert!(plan_connection(&props(&[("access_mode", "maybe")])).is_err());
    }

    /// 端到端：`SET` 真的落了（读回为准），且未知键不影响开库。
    #[tokio::test]
    async fn driver_properties_are_applied_and_verifiable() -> Result<(), CoreError> {
        let dir = std::env::temp_dir().join(format!(
            "rd_duckdb_props_{}",
            TEST_COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).ok();
        let spill = dir.join("spill");
        std::fs::create_dir_all(&spill).ok();

        let db = DuckDbDatabase::new_with_properties(
            &dir.join("props.duckdb").to_string_lossy(),
            &props(&[
                ("threads", "2"),
                ("temp_directory", &spill.to_string_lossy()),
                ("preserve_insertion_order", "false"),
                ("memory_limit", "256MB"),
                ("无关键", "1"),
            ]),
        )?;

        let read = |name: &str| -> String {
            let conn = db.conn.lock().expect("lock");
            conn.query_row(
                &format!("SELECT CAST(current_setting('{name}') AS VARCHAR)"),
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap_or_default()
        };
        assert_eq!(read("threads"), "2", "用户写的线程数应胜过应用默认");
        assert_eq!(read("preserve_insertion_order"), "false");
        assert_eq!(
            read("temp_directory"),
            spill.to_string_lossy().to_string(),
            "用户写的溢写目录应胜过应用默认"
        );
        assert!(
            read("memory_limit").to_lowercase().contains("mi"),
            "内存上限应已设置：{}",
            read("memory_limit")
        );
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// `access_mode=read_only` 在开库时定：只读连接写不进去（证明它真的生效）。
    #[tokio::test]
    async fn read_only_access_mode_rejects_writes() -> Result<(), CoreError> {
        let dir = std::env::temp_dir().join(format!(
            "rd_duckdb_ro_{}",
            TEST_COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join("ro.duckdb");
        let path_str = path.to_string_lossy().to_string();
        {
            let seed = DuckDbDatabase::new(&path_str)?;
            seed.query("CREATE TABLE t AS SELECT 1 AS a").await?;
        }

        let ro = DuckDbDatabase::new_with_properties(
            &path_str,
            &props(&[("access_mode", "read_only")]),
        )?;
        let ok = ro.query("SELECT a FROM t").await;
        assert!(ok.is_ok(), "只读连接应能查询：{ok:?}");
        let write = ro.query("INSERT INTO t VALUES (2)").await;
        assert!(write.is_err(), "只读连接必须拒绝写入：{write:?}");

        // 非法取值不静默忽略
        let err = open_err(&path_str, &props(&[("access_mode", "maybe")]));
        assert!(err.contains("access_mode"), "{err}");

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    fn unique_db_path() -> String {
        let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("rd_duckdb_test_{}", id));
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join("test.duckdb");
        let _ = std::fs::remove_file(&path);
        path.to_string_lossy().to_string()
    }

    fn db() -> Result<DuckDbDatabase, CoreError> {
        let path = unique_db_path();
        DuckDbDatabase::new(&path)
    }

    #[test]
    fn test_connect() -> Result<(), CoreError> {
        DuckDbDatabase::new(&unique_db_path())?;
        Ok(())
    }

    /// 解释查询要的不是「另开一条连接」，而是**文档这一条**：
    /// 走 `Database::as_duckdb` → `connection()` 拿到的句柄，必须能看到 `db.query` 刚写进去的行。
    ///
    /// 这条同时钉住两件事：trait 上的默认实现（`None`）被 DuckDB 覆盖成 `Some(self)`；
    /// `connection()` 交出去的是同一个 `Arc<Mutex<Connection>>`，不是新连接。
    #[tokio::test]
    async fn as_duckdb_hands_out_the_same_connection() -> Result<(), CoreError> {
        let db = db()?;
        db.query("CREATE TABLE _rd_explain_probe (id INTEGER)")
            .await?;
        db.query("INSERT INTO _rd_explain_probe VALUES (7)").await?;

        let as_trait: &dyn Database = &db;
        let handle = as_trait
            .as_duckdb()
            .map(|native| native.connection())
            .expect("DuckDB 应当暴露原生连接");
        {
            let guard = handle.lock().expect("解释查询取连接锁");
            let count: i64 = guard
                .query_row("SELECT count(*) FROM _rd_explain_probe", [], |row| {
                    row.get(0)
                })
                .expect("原生连接应能读到刚写入的表");
            assert_eq!(count, 1, "拿到的必须是同一条连接（能看到刚写入的行）");
        }

        db.query("DROP TABLE IF EXISTS _rd_explain_probe").await?;
        Ok(())
    }

    #[tokio::test]
    async fn test_query_select_one() -> Result<(), CoreError> {
        let db = db()?;
        let result = db.query("SELECT 1 AS val").await?;
        assert_eq!(result.columns, vec!["val"]);
        Ok(())
    }

    #[tokio::test]
    async fn test_crud_roundtrip() -> Result<(), CoreError> {
        let db = db()?;

        db.query("CREATE TABLE IF NOT EXISTS _rd_test (id INTEGER, name VARCHAR, value DOUBLE)")
            .await?;

        db.query("INSERT INTO _rd_test VALUES (1, 'hello', 3.14)")
            .await?;

        let result = db
            .query("SELECT id, name, value FROM _rd_test WHERE id = 1")
            .await?;
        assert_eq!(result.columns, vec!["id", "name", "value"]);

        db.query("DROP TABLE IF EXISTS _rd_test").await?;

        Ok(())
    }

    #[tokio::test]
    async fn test_error_handling() -> Result<(), CoreError> {
        let db = db()?;
        let result = db.query("SELECT * FROM _non_existent_table_rd").await;
        assert!(result.is_err(), "Expected error for non-existent table");
        Ok(())
    }

    #[tokio::test]
    async fn test_list_tables() -> Result<(), CoreError> {
        let db = db()?;
        let tables = db.list_tables("main", None).await;
        assert!(tables.is_ok(), "list_tables failed: {:?}", tables.err());
        Ok(())
    }

    #[tokio::test]
    async fn test_meta() -> Result<(), CoreError> {
        let db = db()?;
        let meta = db.meta();
        assert!(meta.supports_arrow);
        assert!(meta.supports_federated);
        Ok(())
    }

    #[tokio::test]
    async fn test_is_read_only_flag() -> Result<(), CoreError> {
        let db = db()?;
        let result = db.query("SELECT 1").await?;
        assert_eq!(result.is_read_only, Some(true));
        Ok(())
    }
}
