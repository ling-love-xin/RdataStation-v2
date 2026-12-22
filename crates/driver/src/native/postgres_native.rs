//! PostgreSQL 官方 Rust 驱动实现（基于 tokio-postgres 0.7）
//!
//! 与 sqlx 驱动的区别：
//! - tokio-postgres 是 PostgreSQL 官方维护的异步驱动
//! - 支持 Pipeline 模式、COPY 协议、LISTEN/NOTIFY 等原生活功能
//! - 与 sqlx 驱动并存，用户可在连接时选择驱动

use arrow::array::{
    ArrayRef, BinaryArray, BooleanArray, Float32Array, Float64Array, Int32Array, Int64Array,
    StringArray,
};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::traits::MetadataBrowser;
use crate::utils::{
    PG_LIST_CONSTRAINTS_SQL, PG_LIST_INDEXES_SQL, PG_TABLE_FACTS_SQL, PG_VIEW_SOURCE_SQL, SqlFlavor,
    affected_rows_result, batch_to_string_rows, byte_offset_for_char,
    is_read_only_sql as shared_is_read_only_sql, pg_constraint_kind, pg_fk_action, returns_rows,
    split_csv,
};
use crate::{
    ColumnDetail, ConstraintDetail, DataSourceMeta, Database, IndexDetail, NodeDetail, NodeInfo,
    PoolStatus, SchemaObjectKind, Transaction,
};
use shared::error::{ConnectionError, CoreError, DatabaseError};
use shared::models::{ArrowBatch, QueryResult, Value};

// ============================================================================
// PostgreSQL Native Database 结构体
// ============================================================================

/// 让证书校验认 `server_name`、拨号仍走连接串 host 的 `MakeTlsConnect`。
///
/// # 为什么必须自己包一层（取证）
///
/// `postgres-native-tls 0.5.3` 的 `MakeTlsConnector::make_tls_connect(&mut self, domain)`
/// 直接把 tokio-postgres 传进来的 `domain` 当成 SNI / 校验域名（crate 源码 `src/lib.rs:94-96`），
/// 而 tokio-postgres 的 `domain` 来自**连接串的 host**。隧道起来后连接串 host 被改写成
/// `127.0.0.1`（`connection::chain::apply_network_method`），于是证书校验拿 `127.0.0.1`
/// 去比 `db.prod.example.com` 的证书 —— `verify-full` 在隧道下必然失败。
///
/// 这一层只拦 `domain` 一件事，其余握手逻辑复用 crate 的 `TlsConnector` / `TlsStream`，
/// 不再自己实现一遍 TLS 流。
#[derive(Clone)]
pub(crate) struct DomainTlsConnector {
    connector: native_tls::TlsConnector,
    /// `Some` 时忽略连接串的 host（那是拨号地址），用证书上的名字。
    server_name: Option<String>,
}

impl DomainTlsConnector {
    pub(crate) fn new(connector: native_tls::TlsConnector, server_name: Option<&str>) -> Self {
        Self {
            connector,
            server_name: server_name.map(str::to_string),
        }
    }

    /// 证书该校验哪个名字：有覆盖用覆盖，否则用拨号地址（= 连接串 host，旧行为）。
    ///
    /// 单独抽出来是为了可被单测锁住——`make_tls_connect` 只有真握手才会被调用，
    /// 而"覆盖没被用上"正是本刀要防的那个回归。
    fn cert_domain<'a>(&'a self, dial_domain: &'a str) -> &'a str {
        self.server_name.as_deref().unwrap_or(dial_domain)
    }
}

impl<S> tokio_postgres::tls::MakeTlsConnect<S> for DomainTlsConnector
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + 'static + Send,
{
    type Stream = postgres_native_tls::TlsStream<S>;
    type TlsConnect = postgres_native_tls::TlsConnector;
    type Error = native_tls::Error;

    fn make_tls_connect(&mut self, domain: &str) -> Result<Self::TlsConnect, Self::Error> {
        let effective = self.cert_domain(domain).to_owned();
        Ok(postgres_native_tls::TlsConnector::new(
            self.connector.clone(),
            &effective,
        ))
    }
}

/// PostgreSQL 官方驱动数据库实例
///
/// 封装 `tokio_postgres::Client`，通过 `Database` trait 提供统一的查询/执行接口。
/// 使用单连接模式（非连接池），适合轻量级使用场景。
/// 元数据浏览通过 `MetadataBrowser` trait 实现，查询 `information_schema` 和 `pg_catalog`。
pub struct PostgresNativeDatabase {
    client: Arc<Mutex<tokio_postgres::Client>>,
    server_version: Option<String>,
    /// 事务对象未 commit/rollback 就被丢弃时置位。
    ///
    /// `BEGIN` 是**会话级状态**：事务句柄 drop 后会话仍停在事务里，若直接复用连接，
    /// 后续查询会落进这个未提交事务（读到未提交数据、rollback 连带作废）。
    /// 所以 drop 只能留标记，下一次取连接时补一次 `ROLLBACK` 自愈（见
    /// [`heal_leaked_transaction`]）。
    tx_leaked: Arc<AtomicBool>,
    /// 真取消句柄（A3）：`CancelToken` 走**独立短连接**向服务端发 CancelRequest，
    /// 服务端据此真正中断正在跑的语句。`from_client*` 构造没有建连过程，拿不到它。
    cancel_token: Option<tokio_postgres::CancelToken>,
    /// 取消请求要按建连时**同一款** TLS 连接器再握一次手（tokio-postgres 的接口要求）。
    ///
    /// 存的是带 `server_name` 覆盖的那一层（[`DomainTlsConnector`]），
    /// 取消用的短连接也会认证书上的名字，而不是拨号地址。
    tls_make: Option<DomainTlsConnector>,
}

/// 把 tokio-postgres 的错误展开成能直接定位修法的文本。
///
/// `tokio_postgres::Error` 的 `Display` **只打印分类**：`Kind::Config` 一律
/// "invalid configuration"，真实原因（`password missing`、
/// "both host and hostaddr are missing"、"invalid number of ports"）挂在
/// `source()` 上（tokio-postgres 0.7.18 `src/error/mod.rs:399` / `:408`）。
/// 驱动错误是用户唯一能看到的线索，丢掉 cause 等于让人去猜。
fn connect_error_text(e: &tokio_postgres::Error) -> String {
    match std::error::Error::source(e) {
        Some(cause) => format!("{e}（{cause}）"),
        None => e.to_string(),
    }
}

impl PostgresNativeDatabase {
    /// 从连接 URL 创建新的 PostgreSQL 数据库实例
    pub async fn new(url: &str) -> Result<Self, CoreError> {
        Self::new_with_tls(url, None).await
    }

    /// 从连接 URL + 结构化 TLS 请求创建实例。
    ///
    /// tokio-postgres 的连接串里只有 `sslmode=disable|prefer|require`（无 verify 档、
    /// 无证书参数），所以 **验证书链 / 主机名与证书文件都在这里的连接器上落实**：
    /// `verify-ca` → 校链不校主机名，`verify-full` → 两者都校。
    pub async fn new_with_tls(
        url: &str,
        tls_request: Option<&connection::config::TlsRequest>,
    ) -> Result<Self, CoreError> {
        Self::new_with_tls_server_name(url, tls_request, None).await
    }

    /// 与 [`Self::new_with_tls`] 相同，但显式给出**证书该认的名字**。
    ///
    /// `server_name = None` 时行为与旧路径完全一致（用连接串的 host）。
    /// 有值（隧道 / 代理改写后的场景）时，SNI 与证书校验都用它 —— 拨号地址仍是连接串里的
    /// `127.0.0.1:<port>`。这就是"隧道 + verify-full 同时成立"的实现点。
    pub async fn new_with_tls_server_name(
        url: &str,
        tls_request: Option<&connection::config::TlsRequest>,
        server_name: Option<&str>,
    ) -> Result<Self, CoreError> {
        let tls_connector = pg_tls_connector(tls_request)?;
        let tls_make = DomainTlsConnector::new(tls_connector, server_name);

        let (client, connection) = tokio_postgres::connect(url, tls_make.clone())
            .await
            .map_err(|e| {
                CoreError::database(DatabaseError::Driver {
                    db_type: "postgres_native".to_string(),
                    operation: "connect".to_string(),
                    source: connect_error_text(&e),
                })
            })?;

        // 取消句柄必须在建连时取：它带着服务端分配的 backend pid + secret key
        let cancel_token = client.cancel_token();

        // 在后台任务中驱动连接事件循环
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                tracing::error!(target: "postgres_native", "Connection error: {}", e);
            }
        });

        // 获取服务器版本
        let server_version = {
            
            client
                .query("SELECT version()", &[])
                .await
                .ok()
                .and_then(|rows| rows.first().map(|r| r.get::<_, String>(0)))
        };

        Ok(Self {
            client: Arc::new(Mutex::new(client)),
            server_version,
            tx_leaked: Arc::new(AtomicBool::new(false)),
            cancel_token: Some(cancel_token),
            tls_make: Some(tls_make),
        })
    }

    /// 从现有 Client 创建实例
    pub fn from_client(client: tokio_postgres::Client) -> Self {
        Self {
            client: Arc::new(Mutex::new(client)),
            server_version: None,
            tx_leaked: Arc::new(AtomicBool::new(false)),
            cancel_token: None,
            tls_make: None,
        }
    }

    /// 从现有 Client 及版本信息创建实例
    pub fn from_client_with_version(
        client: tokio_postgres::Client,
        server_version: Option<String>,
    ) -> Self {
        Self {
            client: Arc::new(Mutex::new(client)),
            server_version,
            tx_leaked: Arc::new(AtomicBool::new(false)),
            cancel_token: None,
            tls_make: None,
        }
    }
}

// ============================================================================
// TLS 连接器构造
// ============================================================================

/// 校验策略（纯函数）：`(校验证书链, 校验主机名)`。
///
/// 无请求时保持历史行为（不校验，接受自签）；`verify-ca` / `verify-full` 才开校验，
/// 两者都是「用户显式要验证书」的意图，不允许静默降级。
pub(crate) fn pg_tls_policy(req: Option<&connection::config::TlsRequest>) -> (bool, bool) {
    match req {
        None => (false, false),
        Some(r) => (r.verifies_chain(), r.verifies_hostname()),
    }
}

/// 按 TLS 请求构造 native-tls 连接器（证书文件在这里读，读不到就明确报错）。
pub(crate) fn pg_tls_connector(
    req: Option<&connection::config::TlsRequest>,
) -> Result<native_tls::TlsConnector, CoreError> {
    let (verify_chain, verify_hostname) = pg_tls_policy(req);
    let mut builder = native_tls::TlsConnector::builder();
    builder
        .danger_accept_invalid_certs(!verify_chain)
        .danger_accept_invalid_hostnames(!verify_hostname);

    if let Some(r) = req {
        if let Some(ca) = r.ca_path() {
            let bytes = std::fs::read(ca)
                .map_err(|e| tls_config_err(format!("读取 CA 证书失败（{ca}）：{e}")))?;
            let cert = native_tls::Certificate::from_pem(&bytes)
                .or_else(|_| native_tls::Certificate::from_der(&bytes))
                .map_err(|e| {
                    tls_config_err(format!("CA 证书既不是有效 PEM 也不是 DER（{ca}）：{e}"))
                })?;
            builder.add_root_certificate(cert);
        }

        match (r.client_cert_path(), r.client_key_path()) {
            (None, None) => {}
            (Some(cert), Some(key)) => {
                let cert_pem = std::fs::read(cert)
                    .map_err(|e| tls_config_err(format!("读取客户端证书失败（{cert}）：{e}")))?;
                let key_pem = std::fs::read(key)
                    .map_err(|e| tls_config_err(format!("读取客户端私钥失败（{key}）：{e}")))?;
                let identity =
                    native_tls::Identity::from_pkcs8(&cert_pem, &key_pem).map_err(|e| {
                        tls_config_err(format!(
                            "客户端证书与私钥无法组成 PKCS#8 身份（{cert} + {key}）：{e}"
                        ))
                    })?;
                builder.identity(identity);
            }
            (Some(cert), None) => {
                return Err(tls_config_err(format!(
                    "客户端证书 {cert} 缺少对应私钥：两件套需成对填写"
                )));
            }
            (None, Some(key)) => {
                return Err(tls_config_err(format!(
                    "客户端私钥 {key} 缺少对应证书：两件套需成对填写"
                )));
            }
        }
    }

    builder
        .build()
        .map_err(|e| tls_config_err(format!("TLS 连接器构造失败：{e}")))
}

fn tls_config_err(reason: String) -> CoreError {
    CoreError::connection(ConnectionError::InvalidConfig {
        conn_id: "postgres_native".to_string(),
        reason,
    })
}

// ============================================================================
// SQL 工具函数
// ============================================================================

/// 只读语句判定：口径表在 [`crate::utils::is_read_only_sql`]（六个驱动共用一份）。
fn is_read_only_sql(sql: &str) -> bool {
    shared_is_read_only_sql(sql, SqlFlavor::PostgreSql)
}

/// 查询级超时：15 秒无响应即熔断（任务层 30s 之外的驱动层早熔断，对齐 `postgres.rs`
/// 既有口径；B-2-2 方案 C 补齐 tokio-postgres 单连接路径缺口）。
///
/// 超时打断 `Client::query` 后，后台连接任务会把本查询响应排空到 `ReadyForQuery`，协议状态
/// 保持一致、Client 可复用——**不置空、不重建**，与 sqlx 池变体超时销毁重建语义不同。
const PG_NATIVE_QUERY_TIMEOUT: Duration = Duration::from_secs(15);

/// 写语句（不返回行）走 `Client::execute`，拿**真实影响行数**（B5 / P0.6）
///
/// `execute` 会丢弃结果集，只回报 `CommandComplete` 里的行数；
/// 带 `RETURNING` 的语句要走 `query`，否则数据会被丢掉。
async fn execute_writing(
    client: &tokio_postgres::Client,
    sql: &str,
) -> Result<QueryResult, CoreError> {
    execute_writing_with(client, sql, &[]).await
}

/// 带参数的写语句（K8a）：`Database::query_with_params` 与事务内参数化写回共用
///
/// 影响行数照旧取 `execute` 的返回值（`tokio_postgres::Client::execute` 走的就是
/// 扩展协议 + 参数绑定，值不经过文本）。空参数时与 [`execute_writing`] 完全等价。
async fn execute_writing_with(
    client: &tokio_postgres::Client,
    sql: &str,
    params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
) -> Result<QueryResult, CoreError> {
    let affected = client
        .execute(sql, params)
        .await
        .map_err(|e| query_error(sql, e))?;
    Ok(affected_rows_result(affected))
}

/// 参数盒 → `ToSql` 引用数组（`tokio_postgres` 的调用签名要 `&[&dyn ToSql]`）
fn pg_param_refs<'a>(
    boxes: &'a [Box<dyn tokio_postgres::types::ToSql + Sync + Send>],
) -> Vec<&'a (dyn tokio_postgres::types::ToSql + Sync)> {
    boxes
        .iter()
        .map(|p| p.as_ref() as &(dyn tokio_postgres::types::ToSql + Sync))
        .collect()
}

/// 按**语句声明的参数类型**挑编码（K8a）
///
/// 为什么需要这一步：PG 是强类型协议——`i64` 只被 `INT8` 接受，把它绑到 `int4`
/// 列，服务端会直接回 "error serializing parameter 0"。DBeaver 靠
/// `DBDValueHandler`（按列的 JDBC 类型选 `setInt` / `setLong` / `setBigDecimal`…）
/// 解决；我们对应地按 `prepare` 出来的 `ParamType` 选 Rust 类型。
///
/// 未知 / 未覆盖的目标类型（`numeric`、`date`、`timestamp` 等）回退到值的自然类型，
/// 让服务端**如实报错**——不猜一个可能错的编码把数据写歪。这几类要等 `Value` 扩容
/// （Decimal / Date / Time 变体）才能无损绑定，是 K8b 的欠账。
fn pg_param_boxes_typed(
    params: &[Value],
    types: &[tokio_postgres::types::Type],
) -> Vec<Box<dyn tokio_postgres::types::ToSql + Sync + Send>> {
    use tokio_postgres::types::Type;

    params
        .iter()
        .enumerate()
        .map(|(index, value)| -> Box<dyn tokio_postgres::types::ToSql + Sync + Send> {
            let target = types.get(index);
            match (value, target) {
                (Value::Null, Some(t)) => pg_null_box(t),
                (Value::Int(n), Some(t)) if t == &Type::INT2 => Box::new(*n as i16),
                (Value::Int(n), Some(t)) if t == &Type::INT4 => Box::new(*n as i32),
                (Value::Int(n), Some(t)) if t == &Type::OID => Box::new(*n as u32),
                (Value::Float(f), Some(t)) if t == &Type::FLOAT4 => Box::new(*f as f32),
                (Value::Bool(b), Some(t)) if t == &Type::BOOL => Box::new(*b),
                _ => match value {
                    Value::Null => Box::new(None::<String>),
                    Value::Bool(b) => Box::new(*b),
                    Value::Int(i) => Box::new(*i),
                    Value::Float(f) => Box::new(*f),
                    Value::Text(s) => Box::new(s.clone()),
                    Value::Bytes(b) => Box::new(b.clone()),
                },
            }
        })
        .collect()
}

/// NULL 也要按目标类型编码（`None::<String>` 绑 `int4` 列同样报序列化错）
fn pg_null_box(t: &tokio_postgres::types::Type) -> Box<dyn tokio_postgres::types::ToSql + Sync + Send> {
    use tokio_postgres::types::Type;

    if t == &Type::BOOL {
        Box::new(None::<bool>)
    } else if t == &Type::INT2 {
        Box::new(None::<i16>)
    } else if t == &Type::INT4 {
        Box::new(None::<i32>)
    } else if t == &Type::INT8 {
        Box::new(None::<i64>)
    } else if t == &Type::FLOAT4 {
        Box::new(None::<f32>)
    } else if t == &Type::FLOAT8 {
        Box::new(None::<f64>)
    } else if t == &Type::BYTEA {
        Box::new(None::<Vec<u8>>)
    } else {
        Box::new(None::<String>)
    }
}

/// 走已 prepare 的语句执行写操作（K8a：参数编码已按声明类型选好）
async fn execute_writing_prepared(
    client: &tokio_postgres::Client,
    statement: &tokio_postgres::Statement,
    sql: &str,
    params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
) -> Result<QueryResult, CoreError> {
    let affected = client
        .execute(statement, params)
        .await
        .map_err(|e| query_error(sql, e))?;
    Ok(affected_rows_result(affected))
}

/// tokio-postgres 错误 → 引擎错误（**把服务器说的话原样带出来**，B6）
///
/// `tokio_postgres::Error` 的 `Display` 只有 “db error” 这种看不出所以然的话；真正的消息
/// （+ `DETAIL` / `HINT`）在 `as_db_error()` 里。错误文本是用户唯一能看到的线索，
/// 不能只剩 “db error”。
///
/// 位置同理：`ErrorPosition::Original` 是 **1 基的字符位置**（PG 协议定义），
/// 换算成 SQL 的**字节偏移**给上层用；`Internal` 说的是服务器自己生成的语句，与我们
/// 的 SQL 无关，不能用。
fn query_error(sql: &str, error: tokio_postgres::Error) -> CoreError {
    let Some(db) = error.as_db_error() else {
        // 不是数据库报的错（IO / 连接断了）：原样带上
        return CoreError::database(DatabaseError::query(sql, error.to_string()));
    };

    let mut reason = db.message().to_string();
    if let Some(detail) = db.detail() {
        reason.push_str(&format!("（{detail}）"));
    }
    if let Some(hint) = db.hint() {
        reason.push_str(&format!("；建议：{hint}"));
    }

    // 同 sqlx 那条：位置走协议字段，不解析文本（locale 无关）
    let location = crate::error_location::postgres_from_tokio(&error);
    let mut mapped = DatabaseError::query(sql, reason).with_location(location);
    if let Some(tokio_postgres::error::ErrorPosition::Original(position)) = db.position()
        && let Some(offset) = byte_offset_for_char(sql, *position as usize)
    {
        mapped = mapped.with_position(offset);
    }
    CoreError::database(mapped)
}

/// 查询超时错误：单连接路径不重建 Client，文案不带「连接已重建」，与 sqlx 池变体区分。
fn postgres_native_timeout_error(sql: &str) -> CoreError {
    CoreError::database(DatabaseError::query(
        sql.to_string(),
        format!(
            "查询超时（{} 秒无响应），请重试",
            PG_NATIVE_QUERY_TIMEOUT.as_secs()
        ),
    ))
}

// ============================================================================
// Arrow 转换
// ============================================================================

/// 将 tokio_postgres Row 转换为 Arrow 批处理
/// 把一个单元格解成展示文本（tokio-postgres 版，对应 sqlx 侧的 `sqlx_cell_as_text!`）。
///
/// 顺序与 sqlx 侧同口径：`String` → 时间族 → UUID → JSON → 字节 lossy。
/// `timestamptz` 只能按带时区解、`timestamp` 只能按无时区解，所以两个都要试。
///
/// **NUMERIC 不在这条链里**：`postgres-types` 0.2.13 没有任何 decimal feature，
/// `NUMERIC` 当前**没有** `FromSql` 实现 —— 要么等上游加，要么自己按 wire 格式写一个。
/// 在那之前它只能交出 NULL，并由调用方的 warn 留痕。
fn pg_native_cell_as_text(row: &tokio_postgres::Row, idx: usize) -> Option<String> {
    if let Ok(Some(v)) = row.try_get::<_, Option<String>>(idx) {
        return Some(v);
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<chrono::DateTime<chrono::Utc>>>(idx) {
        return Some(v.format("%Y-%m-%d %H:%M:%S%.f+00").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<chrono::NaiveDateTime>>(idx) {
        return Some(v.format("%Y-%m-%d %H:%M:%S%.f").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<chrono::NaiveDate>>(idx) {
        return Some(v.format("%Y-%m-%d").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<chrono::NaiveTime>>(idx) {
        return Some(v.format("%H:%M:%S%.f").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<uuid::Uuid>>(idx) {
        return Some(v.to_string());
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<serde_json::Value>>(idx) {
        return Some(v.to_string());
    }
    // PG 专有的那五类：`postgres-types` 对 `NUMERIC` / `INTERVAL` 压根没有 `FromSql`，
    // `inet` / `point` 有解码器但没接上，数组则从来没试过 —— 它们此前一律交 NULL
    // （真机实测：金额、时间间隔、网络地址、几何点、数组全是空白格）。
    use crate::native::pg_wire;
    if let Ok(Some(v)) = row.try_get::<_, Option<pg_wire::PgNumeric>>(idx) {
        return Some(v.0);
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<pg_wire::PgInterval>>(idx) {
        return Some(v.0);
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<pg_wire::PgInet>>(idx) {
        return Some(v.0);
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<pg_wire::PgPoint>>(idx) {
        return Some(v.0);
    }
    // B4e：`timetz` / `money` / `bit`（`varbit`）此前同样取回 NULL（真机实测。
    if let Ok(Some(v)) = row.try_get::<_, Option<pg_wire::PgTimeTz>>(idx) {
        return Some(v.0);
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<pg_wire::PgMoney>>(idx) {
        return Some(v.0);
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<pg_wire::PgBit>>(idx) {
        return Some(v.0);
    }
    // 数组：`postgres-types` 对 `Vec<T>`（`T: FromSql`）本来就有实现，只是从没试过
    if let Ok(Some(v)) = row.try_get::<_, Option<Vec<i32>>>(idx) {
        return Some(pg_wire::array_literal(v.into_iter().map(|x| x.to_string())));
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<Vec<i64>>>(idx) {
        return Some(pg_wire::array_literal(v.into_iter().map(|x| x.to_string())));
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<Vec<f64>>>(idx) {
        return Some(pg_wire::array_literal(v.into_iter().map(|x| x.to_string())));
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<Vec<bool>>>(idx) {
        return Some(pg_wire::array_literal(v.into_iter().map(|x| x.to_string())));
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<Vec<String>>>(idx) {
        return Some(pg_wire::array_literal(v));
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<Vec<pg_wire::PgNumeric>>>(idx) {
        return Some(pg_wire::array_literal(v.into_iter().map(|x| x.0)));
    }
    if let Ok(Some(v)) = row.try_get::<_, Option<Vec<u8>>>(idx) {
        return Some(String::from_utf8_lossy(&v).into_owned());
    }
    None
}

fn postgres_native_rows_to_arrow(
    columns: &[String],
    rows: &[tokio_postgres::Row],
) -> Result<ArrowBatch, CoreError> {
    let num_rows = rows.len();
    let num_cols = columns.len();
    let mut arrays: Vec<ArrayRef> = Vec::with_capacity(num_cols);

    for (col_idx, column) in columns.iter().enumerate() {
        let mut string_values: Vec<Option<String>> = Vec::with_capacity(num_rows);
        let mut int32_values: Vec<Option<i32>> = Vec::with_capacity(num_rows);
        let mut int64_values: Vec<Option<i64>> = Vec::with_capacity(num_rows);
        let mut float32_values: Vec<Option<f32>> = Vec::with_capacity(num_rows);
        let mut float64_values: Vec<Option<f64>> = Vec::with_capacity(num_rows);
        let mut bool_values: Vec<Option<bool>> = Vec::with_capacity(num_rows);
        let mut binary_values: Vec<Option<Vec<u8>>> = Vec::with_capacity(num_rows);

        // 遍历所有行确定最宽类型（0=Null, 1=Bool, 2=Int32, 3=Int64, 4=Float32, 5=Float64, 6=Binary, 7=Utf8）
        let mut detected_rank: u8 = 0;

        for row in rows {
            let col_type = row.columns()[col_idx].type_();

            let row_rank = if *col_type == tokio_postgres::types::Type::BOOL {
                1
            } else if *col_type == tokio_postgres::types::Type::INT2
                || *col_type == tokio_postgres::types::Type::INT4
            {
                2
            } else if *col_type == tokio_postgres::types::Type::INT8 {
                3
            } else if *col_type == tokio_postgres::types::Type::FLOAT4 {
                4
            } else if *col_type == tokio_postgres::types::Type::FLOAT8 {
                5
            } else if *col_type == tokio_postgres::types::Type::BYTEA {
                6
            } else {
                7 // 其他类型 → Utf8
            };

            if row_rank > detected_rank {
                detected_rank = row_rank;
            }
            if detected_rank == 7 {
                break; // Utf8 为最宽类型
            }
        }

        let effective_type = match detected_rank {
            1 => DataType::Boolean,
            2 => DataType::Int32,
            3 => DataType::Int64,
            4 => DataType::Float32,
            5 => DataType::Float64,
            6 => DataType::Binary,
            _ => DataType::Utf8,
        };

        // 按确定的类型收集值
        for row in rows {
            match effective_type {
                DataType::Boolean => {
                    bool_values.push(row.try_get::<_, Option<bool>>(col_idx).ok().flatten());
                }
                DataType::Int32 => {
                    // `int2` 只能按 `i16` 解（tokio-postgres 不放宽），加宽进 Int32 列
                    let value = row
                        .try_get::<_, Option<i32>>(col_idx)
                        .ok()
                        .flatten()
                        .or_else(|| {
                            row.try_get::<_, Option<i16>>(col_idx)
                                .ok()
                                .flatten()
                                .map(i32::from)
                        });
                    int32_values.push(value);
                }
                DataType::Int64 => {
                    int64_values.push(row.try_get::<_, Option<i64>>(col_idx).ok().flatten());
                }
                DataType::Float32 => {
                    float32_values.push(row.try_get::<_, Option<f32>>(col_idx).ok().flatten());
                }
                DataType::Float64 => {
                    float64_values.push(row.try_get::<_, Option<f64>>(col_idx).ok().flatten());
                }
                DataType::Binary => {
                    binary_values.push(row.try_get::<_, Option<Vec<u8>>>(col_idx).ok().flatten());
                }
                _ => {
                    // 通用文本链：真文本列先命中；时间 / UUID / JSON 由 `pg_native_cell_as_text`
                    // 解成文本。2026-09-21 之前这里只试 `String` 加几个标量，于是
                    // timestamptz / date / time / jsonb / uuid 全部静默变 NULL。
                    string_values.push(pg_native_cell_as_text(row, col_idx));
                }
            }
        }

        // 解不出来 ≠ 值为 NULL：整列取不到任何值、而库里确实有行时留痕。
        // （tokio-postgres 的 `Row` 没有公开的 is_null，所以这里按「整列全空」判定；
        //  数值列全都是真 NULL 时会多报一条 —— 宁可多报，不可静默。）
        if effective_type == DataType::Utf8
            && !rows.is_empty()
            && string_values.iter().all(Option::is_none)
        {
            tracing::warn!(
                driver = "postgres_native",
                column = %column,
                declared_type = %rows[0].columns()[col_idx].type_().name(),
                total_rows = num_rows,
                "整列没能取出任何值（该类型当前没有解码器，或整列都是 SQL NULL）——\
                 出口层目前不区分这两者，界面会显示为空"
            );
        }

        let array: ArrayRef = match effective_type {
            DataType::Boolean => Arc::new(BooleanArray::from(bool_values)),
            DataType::Int32 => Arc::new(Int32Array::from(int32_values)),
            DataType::Int64 => Arc::new(Int64Array::from(int64_values)),
            DataType::Float32 => Arc::new(Float32Array::from(float32_values)),
            DataType::Float64 => Arc::new(Float64Array::from(float64_values)),
            DataType::Binary => {
                let refs: Vec<Option<&[u8]>> = binary_values
                    .iter()
                    .map(|opt| opt.as_ref().map(|v| v.as_slice()))
                    .collect();
                Arc::new(BinaryArray::from(refs))
            }
            _ => Arc::new(StringArray::from(string_values)),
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
            db_type: "postgres_native".to_string(),
            operation: "arrow_conversion".to_string(),
            source: e.to_string(),
        })
    })
}

// ============================================================================
// 辅助函数
// ============================================================================

/// 把查询结果装进 `QueryResult`（`is_read_only` 如实填，理由见 sqlx 那份）。
/// 0 行结果的列名兜底：`SELECT` 空表 / 过滤后无匹配行时 `rows` 为空，
/// 但结果集**仍有列结构**（洞察的空表取样靠列名建「有列无行」的临时表，
/// 此前 0 行直接给空列，导致 `result_columns_and_rows` 报「取样没有拿到列」）。
///
/// tokio-postgres 的 `prepare` 只准备语句不执行（列描述可从 `statement.columns()` 取）。
async fn describe_columns_pg_native(
    client: &tokio_postgres::Client,
    sql: &str,
) -> Result<Vec<String>, CoreError> {
    let statement = client.prepare(sql).await.map_err(|e| query_error(sql, e))?;
    Ok(statement
        .columns()
        .iter()
        .map(|c| c.name().to_string())
        .collect())
}

fn build_query_result(
    columns: &[String],
    rows: &[tokio_postgres::Row],
    is_read_only: bool,
) -> Result<QueryResult, CoreError> {
    let batch = postgres_native_rows_to_arrow(columns, rows)?;
    // 类型取**语句列描述的原话**（`int8` / `numeric` / `timestamptz`），不从 Arrow 反推：
    // `postgres_native_rows_to_arrow` 只认 7 种 Arrow 类型，其余整列塌成 `Utf8`，
    // 下游就只能把金额、日期当文本（落表 `VARCHAR`、分析引擎 `SUM` 报错）。
    // 0 行时 `rows` 里没有列描述，留空让 `with_batches_and_types` 退回 Arrow（与旧行为一致）。
    let driver_types: Vec<String> = rows
        .first()
        .map(|row| {
            row.columns()
                .iter()
                .map(|c| c.type_().name().to_string())
                .collect()
        })
        .unwrap_or_default();
    Ok(QueryResult::with_batches_and_types(
        columns.to_vec(),
        driver_types,
        vec![batch],
        Some(is_read_only),
    ))
}

fn rows_to_node_info(result: &QueryResult, kind: SchemaObjectKind) -> Vec<NodeInfo> {
    use arrow::array::{Array, StringArray};
    let mut nodes: Vec<NodeInfo> = Vec::new();
    if let shared::models::QueryPayload::Batches(batches) = &result.payload {
        for batch in batches {
            if let Some(arr) = batch.column(0).as_any().downcast_ref::<StringArray>() {
                for row_idx in 0..arr.len() {
                    let name = arr.value(row_idx);
                    if !name.is_empty() {
                        nodes.push(NodeInfo::new(name.to_string(), kind.clone()));
                    }
                }
            }
        }
    }
    nodes
}

/// 触发器结果集 → 对象列表（第 2 列是所属表，进 `parent_name`）。
fn names_to_trigger_nodes(result: &QueryResult) -> Vec<NodeInfo> {
    use arrow::array::{Array, StringArray};
    let mut nodes: Vec<NodeInfo> = Vec::new();
    let batch = match &result.payload {
        shared::models::QueryPayload::Batches(batches) if !batches.is_empty() => &batches[0],
        // 行式载荷（或空批）没有可读批：没有触发器可解析
        _ => return nodes,
    };
    let Some(name_arr) = batch.column(0).as_any().downcast_ref::<StringArray>() else {
        return nodes;
    };
    for row_idx in 0..name_arr.len() {
        let name = name_arr.value(row_idx);
        if name.is_empty() {
            continue;
        }
        let mut node = NodeInfo::new(name.to_string(), SchemaObjectKind::Trigger);
        if let Some(table_arr) = batch.column(1).as_any().downcast_ref::<StringArray>()
            && !table_arr.is_null(row_idx) {
                node = node.with_parent(table_arr.value(row_idx));
            }
        nodes.push(node);
    }
    nodes
}

/// 自愈：上一次事务句柄未 commit/rollback 就被丢弃时，会话仍停在事务里。
///
/// 取到连接的第一件事就是补一次 `ROLLBACK`。PG 在"本来就不在事务中"时收到
/// `ROLLBACK` 只发 Notice（warning）而不是 Error，所以无条件可调。
async fn heal_leaked_transaction(client: &tokio_postgres::Client, leaked: &AtomicBool) {
    if leaked.swap(false, Ordering::SeqCst)
        && let Err(e) = client.batch_execute("ROLLBACK").await {
            tracing::warn!(target: "postgres_native", "回滚遗留事务失败: {}", e);
        }
}

// ============================================================================
// Database trait 实现
// ============================================================================

/// `query_portal` 的 `max_rows` 是 `i32`；`≤ 0` 在 tokio-postgres 里表示「全取」，
/// 所以这里**永远不返回 0**（`want + 1` 至少是 1）。
fn pg_portal_limit(rows: u64) -> i32 {
    rows.max(1).min(i32::MAX as u64) as i32
}

#[async_trait::async_trait]
impl Database for PostgresNativeDatabase {
    async fn query(&self, sql: &str) -> Result<QueryResult, CoreError> {
        let is_read_only = is_read_only_sql(sql);
        let client = self.client.lock().await;
        heal_leaked_transaction(&client, &self.tx_leaked).await;

        // B5 / P0.6：不返回结果集的写语句走 `execute`，拿驱动的真实影响行数
        if !is_read_only && !returns_rows(sql) {
            return execute_writing(&client, sql).await;
        }

        // 查询级 15s 超时：包主查询；锁等待、写语句与空结果集 describe 二次内省在超时外，
        // 对齐 `postgres.rs:368-380` 口径。超时后 Client 可复用，不置空不重建。
        let rows = tokio::time::timeout(PG_NATIVE_QUERY_TIMEOUT, client.query(sql, &[]))
            .await
            .map_err(|_| postgres_native_timeout_error(sql))?
            .map_err(|e| query_error(sql, e))?;

        if rows.is_empty() {
            // 0 行也要给列名（空表/无匹配行的 SELECT 仍有结果集结构，洞察空表取样靠它）
            let columns = describe_columns_pg_native(&client, sql).await?;
            return Ok(QueryResult::simple(columns, None, Some(is_read_only)));
        }

        let columns: Vec<String> = rows[0]
            .columns()
            .iter()
            .map(|c| c.name().to_string())
            .collect();

        build_query_result(&columns, &rows, is_read_only)
    }

    /// B5b：PG 的真 push —— `bind` + `query_portal(max_rows)` 让**服务端**在
    /// `max_rows` 处挂起（协议里的 `PortalSuspended`），而不是把全部行发回来再丢。
    ///
    /// 为什么必须借事务：`Portal` 只在创建它的事务内有效（tokio-postgres
    /// `portal.rs:29` 的注释），`Client` 上没有 `bind` / `query_portal`——
    /// 这两个方法只在 `Transaction` 上（`transaction.rs:214/246`）。只读查询
    /// 用事务 + `rollback` 收尾：不提交任何写，语义与直接 `query` 等价。
    ///
    /// **一次往返判「到底没有」**：`max_rows = want + 1`。
    /// - 返回 `want + 1` 行 ⇒ 服务端在挂起点被拦住、确实还有更多 → 取前 `want` 行、
    ///   报 `truncated` / `Exhausted::No`；
    /// - 返回 ≤ `want` 行 ⇒ 服务端在到达挂起点之前就给完了 → `Exhausted::Yes`。
    ///
    /// 这样不需要「再探一行」的第二次往返。
    ///
    /// `Next{offset}` 的 skip 必须**真消耗**：portal 只能前进。所以先按
    /// `query_portal(≤1000)` 分块把 offset 行取走（每块立即 drop，内存恒定），
    /// 再取下一页。跳过的行仍会被扫描——`scanned_hint` 如实报 `skip + 实取`。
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
                // 一页都没取：没有「在哪一层停」这件事，报 `None` 而不是声称服务端停。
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
            // PG 的 `server_cursor = false`（portal 活不过这一次调用），所以 `Range`
            // 按「跳 lo、取 hi-lo」处理，与 `Next` 同义。
            FetchOp::Range { lo, hi } => (hi.saturating_sub(lo), lo),
        };

        // 非只读语句：不为它开 portal。写语句的价值是「影响行数」，那条路在
        // `query` 的 `execute` 分支；这里退回默认实现的形状（全取一页）。
        if !is_read_only_sql(sql) {
            let result = self.query(sql).await?;
            let QueryResult {
                columns,
                column_types,
                payload,
                ..
            } = result;
            let (n, page_rows) = match payload {
                shared::models::QueryPayload::Rows(rows) => {
                    (rows.len() as u64, PageRows::Values(rows))
                }
                shared::models::QueryPayload::Batches(batches) => (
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

        let mut guard = self.client.lock().await;
        heal_leaked_transaction(&guard, &self.tx_leaked).await;

        let tx = guard
            .transaction()
            .await
            .map_err(|e| query_error(sql, e))?;
        let stmt = tx.prepare(sql).await.map_err(|e| query_error(sql, e))?;
        // 列名先捞出来：offset 耗尽那条路会推一个**空页**，此时也要有表头。
        let columns: Vec<String> = stmt
            .columns()
            .iter()
            .map(|c| c.name().to_string())
            .collect();
        // 类型也在这里捞：**空页同样要能给出类型**（0 行结果的分析 / 建表都靠它），
        // 而 `rows[i].columns()` 在 0 行时根本不存在。
        let column_types: Vec<String> = stmt
            .columns()
            .iter()
            .map(|c| c.type_().name().to_string())
            .collect();
        let portal = tx
            .bind(&stmt, &[])
            .await
            .map_err(|e| query_error(sql, e))?;

        // ── 1) 消耗 offset（分块，内存恒定） ──
        let mut remaining = skip;
        let mut consumed = 0u64;
        while remaining > 0 {
            let chunk = remaining.min(1000);
            let rows = tx
                .query_portal(&portal, pg_portal_limit(chunk))
                .await
                .map_err(|e| query_error(sql, e))?;
            let got = rows.len() as u64;
            drop(rows);
            consumed += got;
            if got < chunk {
                // 表比 offset 短：没有下一页，如实报「已到底」。
                drop(portal);
                let _ = tx.rollback().await;
                let applied = Applied {
                    // 声明值取能力表（`fetch::declared_limit`），不在驱动里写第二份。
                    limit: declared_limit("postgres_native"),
                    truncated: false,
                    exhausted: Exhausted::Yes,
                    scanned_hint: Some(consumed),
                    // 每次续取各开一个事务：portal 只活在一次调用内，跨页是新快照。
                    consistency: Consistency::Moving,
                    // 表比 offset 还短 = 自然到底，不是被谁拦住。
                    stop: StopReason::Exhausted,
                };
                let _flow = sink.push(Page {
                    columns,
                    // 空页：类型仍来自语句元数据，照样报（否则下游会把整列建成 VARCHAR）
                    column_types,
                    rows: PageRows::Values(Vec::new()),
                    applied,
                });
                return Ok(applied);
            }
            remaining -= chunk;
        }

        // ── 2) 取本页（多要一行用来判到底） ──
        let fetched = tx
            .query_portal(&portal, pg_portal_limit(want + 1))
            .await
            .map_err(|e| query_error(sql, e))?;

        drop(portal);
        // 只读查询：rollback 与 commit 等价，rollback 不写 WAL、不等提交确认。
        let _ = tx.rollback().await;

        let total = fetched.len() as u64;
        let extra = total > want;
        let keep = if extra { want } else { total } as usize;

        let applied = Applied {
            // 声明值取能力表（`fetch::declared_limit`），不在驱动里写第二份。
            limit: declared_limit("postgres_native"),
            truncated: extra,
            exhausted: if extra {
                Exhausted::No
            } else {
                Exhausted::Yes
            },
            scanned_hint: Some(consumed + total),
            consistency: Consistency::Moving,
            // `extra` = 多要一行判到底：停下就是驱动/语句自己的上限。
            stop: if extra {
                StopReason::ServerLimit
            } else {
                StopReason::Exhausted
            },
        };

        let page_rows = if keep == 0 {
            PageRows::Values(Vec::new())
        } else {
            PageRows::Arrow(vec![postgres_native_rows_to_arrow(
                &columns,
                &fetched[..keep],
            )?])
        };
        let _flow = sink.push(Page {
            columns,
            column_types,
            rows: page_rows,
            applied,
        });

        Ok(applied)
    }

    /// PostgreSQL 原生协议只认 `$1/$2`（`tokio_postgres` 不做 `?` 转换）——
    /// 模板写 `?`，执行前由引擎按这个能力位翻译（`driver::placeholder`）。
    fn placeholder_style(&self) -> crate::traits::PlaceholderStyle {
        crate::traits::PlaceholderStyle::Numbered
    }

    async fn query_with_params(
        &self,
        sql: &str,
        params: Vec<Value>,
    ) -> Result<QueryResult, CoreError> {
        // 空参数走原路径：不 prepare（多语句 / DDL / 会话语句由 `query` 自己处理，
        // 老调用方行为完全不变）
        if params.is_empty() {
            return self.query(sql).await;
        }

        let is_read_only = is_read_only_sql(sql);
        let client = self.client.lock().await;
        heal_leaked_transaction(&client, &self.tx_leaked).await;

        // PG 的参数类型由**语句**声明，必须 prepare 才能拿到（见 `pg_param_boxes_typed`）
        let statement = client
            .prepare(sql)
            .await
            .map_err(|e| query_error(sql, e))?;
        let param_types = statement.params().to_vec();
        let pg_params = pg_param_boxes_typed(&params, &param_types);
        let param_refs = pg_param_refs(&pg_params);

        // B5 / P0.6：带参数的写语句同样给真实影响行数
        if !is_read_only && !returns_rows(sql) {
            return execute_writing_prepared(&client, &statement, sql, &param_refs).await;
        }

        // 查询级 15s 超时：包主查询，口径同 `query`。
        let rows = tokio::time::timeout(
            PG_NATIVE_QUERY_TIMEOUT,
            client.query(&statement, &param_refs),
        )
        .await
        .map_err(|_| postgres_native_timeout_error(sql))?
        .map_err(|e| query_error(sql, e))?;

        if rows.is_empty() {
            // 0 行也要给列名（空表/无匹配行的 SELECT 仍有结果集结构，洞察空表取样靠它）
            let columns = describe_columns_pg_native(&client, sql).await?;
            return Ok(QueryResult::simple(columns, None, Some(is_read_only)));
        }

        let columns: Vec<String> = rows[0]
            .columns()
            .iter()
            .map(|c| c.name().to_string())
            .collect();

        build_query_result(&columns, &rows, is_read_only)
    }

    async fn query_with_cancel(
        &self,
        sql: &str,
        cancel_token: tokio_util::sync::CancellationToken,
    ) -> Result<QueryResult, CoreError> {
        let sql_owned = sql.to_string();
        let sql_for_cancel = sql.to_string();
        let client = self.client.clone();
        let leaked = self.tx_leaked.clone();
        // A3 真取消：句柄与 TLS 连接器都可 Clone，移进 select 的取消分支。
        let cancel_handle = self.cancel_token.clone();
        let cancel_connector = self.tls_make.clone();

        tokio::select! {
            result = async move {
                let is_read_only = is_read_only_sql(&sql_owned);
                let guard = client.lock().await;
                heal_leaked_transaction(&guard, &leaked).await;

                // B5 / P0.6：不返回结果集的写语句走 `execute`，拿驱动的真实影响行数
                if !is_read_only && !returns_rows(&sql_owned) {
                    return execute_writing(&guard, &sql_owned).await;
                }

                let rows = guard
                    .query(&sql_owned, &[])
                    .await
                    .map_err(|e| query_error(&sql_owned, e))?;

                if rows.is_empty() {
                    // 0 行也要给列名（空表/无匹配行的 SELECT 仍有结果集结构，洞察空表取样靠它）
                    let columns = describe_columns_pg_native(&guard, &sql_owned).await?;
                    return Ok(QueryResult::simple(columns, None, Some(is_read_only)));
                }

                let columns: Vec<String> = rows[0]
                    .columns()
                    .iter()
                    .map(|c| c.name().to_string())
                    .collect();

                build_query_result(&columns, &rows, is_read_only)
            } => result,
            _ = cancel_token.cancelled() => {
                // A3：**真取消**。`CancelToken` 里带着建连时服务端分配的 backend pid + secret key，
                // 用一条独立短连接发 CancelRequest，服务端会真的中断正在跑的那条语句。
                // 失败不升级为返回错误：取消本身就是"尽力而为"，且连接已断/语句已结束时
                // 服务端也无从回报（tokio-postgres 文档：只有连不上才报错）。
                if let (Some(handle), Some(connector)) = (cancel_handle, cancel_connector) {
                    // 取消走独立短连接，也必须认同一张证书名（`DomainTlsConnector` 里带着它）
                    if let Err(e) = handle.cancel_query(connector).await {
                        tracing::warn!(target: "postgres_native", "发送取消请求失败: {}", e);
                    }
                }
                Err(CoreError::database(DatabaseError::Query {
                    sql: sql_for_cancel,
                    reason: crate::traits::CANCELLED_BY_CLIENT_REASON.to_string(),
                    position: None,
                    location: None,
                }))
            }
            // 查询级 15s 超时兜底：与取消分支并列竞争，先到先胜出；查询完成后 sleep 被 drop，
            // 无副作用。超时错误与 `Query cancelled` 分属两类，不混类。
            _ = tokio::time::sleep(PG_NATIVE_QUERY_TIMEOUT) => {
                Err(postgres_native_timeout_error(&sql_for_cancel))
            }
        }
    }

    async fn begin_transaction(&self) -> Result<Box<dyn Transaction>, CoreError> {
        // 事务是**会话级状态**：整个事务期必须独占这条连接，否则并发查询会落进
        // 这个未提交事务（`BEGIN` 之后同一会话的任何语句天然属于本事务）。
        // 用 `lock_owned` 把 guard 直接移进事务句柄，commit/rollback 或 drop 时释放——
        // 原先"BEGIN 后 drop(client)"的写法会让锁在事务期空转，等于没有隔离。
        let client = Arc::clone(&self.client).lock_owned().await;
        // 上一次事务句柄被丢弃时留下的未提交事务，先补一次 ROLLBACK（否则 BEGIN 会变成嵌套）。
        heal_leaked_transaction(&client, &self.tx_leaked).await;
        client.batch_execute("BEGIN").await.map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "postgres_native".to_string(),
                operation: "begin_transaction".to_string(),
                source: e.to_string(),
            })
        })?;

        Ok(Box::new(PostgresNativeTransaction {
            client: Some(client),
            leaked: Arc::clone(&self.tx_leaked),
            active: true,
        }))
    }

    fn meta(&self) -> DataSourceMeta {
        DataSourceMeta {
            server_version: self.server_version.clone(),
            ..DataSourceMeta::postgres_native()
        }
    }

    async fn ping(&self) -> Result<(), CoreError> {
        let client = self.client.lock().await;
        client.query_one("SELECT 1", &[]).await.map_err(|e| {
            CoreError::connection(ConnectionError::Other {
                conn_id: "postgres_native".to_string(),
                reason: format!("Ping failed: {}", e),
            })
        })?;
        Ok(())
    }

    async fn pool_status(&self) -> Option<PoolStatus> {
        // A4：报真实占用，别再写死 `idle: 0 / active: 1`。
        // 单连接模式下「锁是否被拿走」就是全部事实：能 try_lock 到 = 空闲，
        // 拿不到 = 有人（事务 / 查询）正占着。A1 之后事务独占这条连接，
        // 这里也就成了「事务正在占用」的可见信号。
        let busy = self.client.try_lock().is_err();
        Some(PoolStatus {
            size: 1,
            idle: usize::from(!busy),
            active: usize::from(busy),
            waiting: 0,
            max_connections: 1,
            min_connections: 1,
        })
    }

    /// 表的汇总事实：`pg_class.reltuples`（行数估计）+ `pg_index` 计数。
    ///
    /// **未 ANALYZE 过的表 `reltuples = -1`** → 这里返回 `None`（不知道），不把它
    /// 当成 0 行；索引个数含主键索引（与 `list_indexes` 的明细同源）。
    async fn table_facts(
        &self,
        _catalog: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<Option<crate::TableFacts>, CoreError> {
        let result = self
            .query_with_params(
                PG_TABLE_FACTS_SQL,
                vec![
                    Value::Text(schema.unwrap_or("public").to_string()),
                    Value::Text(table.to_string()),
                ],
            )
            .await?;

        let rows = crate::utils::batch_to_string_rows(&result);
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let row_count = row[0]
            .parse::<i64>()
            .ok()
            .and_then(|n| (n >= 0).then_some(n as u64));
        Ok(Some(crate::TableFacts {
            index_count: row[1].parse::<u32>().ok(),
            row_count,
        }))
    }

    /// 视图 / 物化视图的**源版** `CREATE ... VIEW`；普通表返回 `None`（交给上层合成器）。
    ///
    /// `ddl_source` 此前只在 SQLite / DuckDB 上声明（PG 确实没有 `SHOW CREATE TABLE`），
    /// 于是 PG 视图的「DDL」分区一直置灰。视图没有合成器（`create_table_ddl` 生不出
    /// `CREATE VIEW`），源版是唯一来源，而 `relkind = 'v'|'m'` 的 `AS` 之后那段 SELECT
    /// 在 catalog 里就是原文（`pg_get_viewdef`）。视图属性面板现在绕过驱动声明直接问一次
    /// （见 `database::property_panel::should_query_ddl`），这里负责回答。
    async fn get_table_ddl(
        &self,
        _catalog: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<Option<String>, CoreError> {
        let result = self
            .query_with_params(
                PG_VIEW_SOURCE_SQL,
                vec![
                    Value::Text(schema.unwrap_or("public").to_string()),
                    Value::Text(table.to_string()),
                ],
            )
            .await?;

        let rows = crate::utils::batch_to_string_rows(&result);
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let body = row.get(1).map(String::as_str).unwrap_or("");
        if body.trim().is_empty() {
            return Ok(None);
        }
        let qualified = format!(
            "{}.{}",
            pg_quote_ident(schema.unwrap_or("public")),
            pg_quote_ident(table)
        );
        match row[0].as_str() {
            "v" => Ok(Some(format!("CREATE VIEW {qualified} AS\n{body}"))),
            "m" => Ok(Some(format!("CREATE MATERIALIZED VIEW {qualified} AS\n{body}"))),
            _ => Ok(None),
        }
    }

    /// 列举索引 —— **与 `postgres`（sqlx）共用同一份 SQL**（`utils::PG_LIST_INDEXES_SQL`）。
    ///
    /// 本方法此前没实现 → 落到 trait 默认空实现 → 属性面板的「索引」分区为空。
    async fn list_indexes(
        &self,
        _catalog: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<Vec<IndexDetail>, CoreError> {
        let result = self
            .query_with_params(
                PG_LIST_INDEXES_SQL,
                vec![
                    Value::Text(schema.unwrap_or("public").to_string()),
                    Value::Text(table.to_string()),
                ],
            )
            .await?;

        Ok(batch_to_string_rows(&result)
            .into_iter()
            .map(|r| IndexDetail {
                name: r[0].clone(),
                table_name: table.to_string(),
                column_names: split_csv(&r[4]),
                is_unique: r[1] == "true",
                is_primary: r[2] == "true",
                index_type: (!r[3].is_empty()).then(|| r[3].clone()),
                comment: None,
            })
            .collect())
    }

    /// 列举约束 —— **与 `postgres`（sqlx）共用同一份 SQL**。
    ///
    /// 本方法此前没实现 → 属性面板的「约束」分区对官方 PG 驱动同样恒为空。
    async fn list_constraints(
        &self,
        _catalog: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<Vec<ConstraintDetail>, CoreError> {
        let result = self
            .query_with_params(
                PG_LIST_CONSTRAINTS_SQL,
                vec![
                    Value::Text(schema.unwrap_or("public").to_string()),
                    Value::Text(table.to_string()),
                ],
            )
            .await?;

        Ok(batch_to_string_rows(&result)
            .into_iter()
            .map(|r| ConstraintDetail {
                name: r[0].clone(),
                table_name: table.to_string(),
                constraint_type: pg_constraint_kind(&r[1]),
                column_names: split_csv(&r[2]),
                referenced_table: (!r[3].is_empty()).then(|| r[3].clone()),
                referenced_columns: split_csv(&r[4]),
                update_rule: pg_fk_action(&r[5]),
                delete_rule: pg_fk_action(&r[6]),
            })
            .collect())
    }

    fn as_metadata_browser(&self) -> Option<&dyn MetadataBrowser> {
        Some(self)
    }

    async fn list_catalogs(&self) -> Result<Vec<String>, CoreError> {
        self.get_catalogs()
            .await
            .map(|nodes| nodes.into_iter().map(|n| n.name).collect())
    }

    async fn list_schemas(&self, catalog: &str) -> Result<Vec<String>, CoreError> {
        self.get_schemas(catalog)
            .await
            .map(|nodes| nodes.into_iter().map(|n| n.name).collect())
    }

    async fn list_tables(
        &self,
        catalog: &str,
        schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        let schema_name = schema.unwrap_or("public");
        self.get_tables(catalog, schema_name).await
    }

    async fn list_columns(
        &self,
        _catalog: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<Vec<ColumnDetail>, CoreError> {
        let schema_name = schema.unwrap_or("public");
        let detail = self.get_table_detail(_catalog, schema_name, table).await?;
        Ok(detail.columns)
    }

    async fn list_procedures(
        &self,
        _catalog: &str,
        schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        let schema_name = schema.unwrap_or("public");
        let sql = "SELECT p.proname FROM pg_catalog.pg_proc p \
                   JOIN pg_catalog.pg_namespace n ON p.pronamespace = n.oid \
                   WHERE n.nspname = $1 AND p.prokind = 'p' \
                   ORDER BY p.proname";
        let result = self
            .query_with_params(sql, vec![Value::Text(schema_name.to_string())])
            .await?;
        Ok(rows_to_node_info(&result, SchemaObjectKind::Procedure))
    }

    async fn list_functions(
        &self,
        _catalog: &str,
        schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        let schema_name = schema.unwrap_or("public");
        let sql = "SELECT p.proname FROM pg_catalog.pg_proc p \
                   JOIN pg_catalog.pg_namespace n ON p.pronamespace = n.oid \
                   WHERE n.nspname = $1 AND p.prokind = 'f' \
                   ORDER BY p.proname";
        let result = self
            .query_with_params(sql, vec![Value::Text(schema_name.to_string())])
            .await?;
        Ok(rows_to_node_info(&result, SchemaObjectKind::Function))
    }

    async fn list_sequences(
        &self,
        catalog: &str,
        schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        self.get_sequences(catalog, schema.unwrap_or("public"))
            .await
    }

    async fn list_triggers(
        &self,
        catalog: &str,
        schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        self.get_triggers(catalog, schema.unwrap_or("public")).await
    }

    async fn get_routine_source(
        &self,
        _catalog: &str,
        schema: Option<&str>,
        name: &str,
        kind: SchemaObjectKind,
    ) -> Result<Option<String>, CoreError> {
        let schema_name = schema.unwrap_or("public");
        let prokind = match kind {
            SchemaObjectKind::Procedure => "p",
            SchemaObjectKind::Function => "f",
            _ => return Ok(None),
        };
        let sql = "\
            SELECT pg_get_functiondef(p.oid) \
             FROM pg_catalog.pg_proc p \
             JOIN pg_catalog.pg_namespace n ON p.pronamespace = n.oid \
             WHERE n.nspname = $1 AND p.proname = $2 AND p.prokind = $3";
        let result = self
            .query_with_params(
                sql,
                vec![
                    Value::Text(schema_name.to_string()),
                    Value::Text(name.to_string()),
                    Value::Text(prokind.to_string()),
                ],
            )
            .await?;
        if let shared::models::QueryPayload::Batches(batches) = &result.payload
            && let Some(batch) = batches.first()
                && batch.num_rows() > 0
                    && let Some(col) = batch
                        .column(0)
                        .as_any()
                        .downcast_ref::<arrow::array::StringArray>()
                    {
                        return Ok(Some(col.value(0).to_string()));
                    }
        Ok(None)
    }
}

// ============================================================================
// Transaction 实现
// ============================================================================

/// PostgreSQL 本地事务句柄
///
/// **持有连接独占锁**（`OwnedMutexGuard`）直到 commit/rollback。`BEGIN` 是会话级
/// 状态，不独占就会出现"另一个查询落进本事务"（读未提交数据 / 被一起回滚）。
/// commit/rollback 成功后立刻 `take()` 释放 guard——事务都结束了还占着连接，
/// 会让后续查询白等到事务句柄被丢弃为止（A1 测试实测到这一点）。
/// Drop 时若事务仍活跃，只能在数据库对象上留"待回滚"标记，由下一次取连接自愈。
pub struct PostgresNativeTransaction {
    client: Option<OwnedMutexGuard<tokio_postgres::Client>>,
    leaked: Arc<AtomicBool>,
    active: bool,
}

#[async_trait::async_trait]
impl Transaction for PostgresNativeTransaction {
    async fn query(&mut self, sql: &str) -> Result<QueryResult, CoreError> {
        let Some(client) = self.client.as_ref() else {
            return Err(CoreError::database(DatabaseError::Driver {
                db_type: "postgres_native".to_string(),
                operation: "query".to_string(),
                source: "Transaction already closed".to_string(),
            }));
        };
        let is_read_only = is_read_only_sql(sql);

        // B5 / P0.6：事务内的写语句同样要真实影响行数
        if !is_read_only && !returns_rows(sql) {
            return execute_writing(client, sql).await;
        }

        let rows = client
            .query(sql, &[])
            .await
            .map_err(|e| query_error(sql, e))?;

        if rows.is_empty() {
            // 0 行也要给列名（空表/无匹配行的 SELECT 仍有结果集结构，洞察空表取样靠它）
            let columns = describe_columns_pg_native(client, sql).await?;
            return Ok(QueryResult::simple(columns, None, Some(is_read_only)));
        }

        let columns: Vec<String> = rows[0]
            .columns()
            .iter()
            .map(|c| c.name().to_string())
            .collect();

        build_query_result(&columns, &rows, is_read_only)
    }

    /// 带参数的语句（K8a）：写回事务里值走绑定通道，不进文本
    ///
    /// 与 `Database::query_with_params` 同一条口径——写语句走 `execute`（真实影响行数）、
    /// 查询走 `query`（结果集），0 行时用 `describe` 补列名（`prepare` 只解析语句、
    /// 不需要值，带 `$1` 的语句同样能拿到列结构）。
    async fn query_with_params(
        &mut self,
        sql: &str,
        params: Vec<Value>,
    ) -> Result<QueryResult, CoreError> {
        // 空参数等价于普通 `query`（含关闭检查），不走 prepare
        if params.is_empty() {
            return self.query(sql).await;
        }
        let Some(client) = self.client.as_ref() else {
            return Err(CoreError::database(DatabaseError::Driver {
                db_type: "postgres_native".to_string(),
                operation: "query_with_params".to_string(),
                source: "Transaction already closed".to_string(),
            }));
        };
        let is_read_only = is_read_only_sql(sql);

        // 参数编码按语句声明的类型选（`pg_param_boxes_typed` 的注释解释了为什么必须这样）
        let statement = client
            .prepare(sql)
            .await
            .map_err(|e| query_error(sql, e))?;
        let param_types = statement.params().to_vec();
        let pg_params = pg_param_boxes_typed(&params, &param_types);
        let param_refs = pg_param_refs(&pg_params);

        // B5 / P0.6：事务内的写语句同样要真实影响行数
        if !is_read_only && !returns_rows(sql) {
            return execute_writing_prepared(client, &statement, sql, &param_refs).await;
        }

        let rows = client
            .query(&statement, &param_refs)
            .await
            .map_err(|e| query_error(sql, e))?;

        if rows.is_empty() {
            let columns = describe_columns_pg_native(client, sql).await?;
            return Ok(QueryResult::simple(columns, None, Some(is_read_only)));
        }

        let columns: Vec<String> = rows[0]
            .columns()
            .iter()
            .map(|c| c.name().to_string())
            .collect();

        build_query_result(&columns, &rows, is_read_only)
    }

    async fn commit(&mut self) -> Result<(), CoreError> {
        if !self.active {
            return Ok(());
        }
        let Some(client) = self.client.as_ref() else {
            self.active = false;
            return Ok(());
        };
        // 借用只跨这一句 await，随后才能 `take()` 释放
        let outcome = client.batch_execute("COMMIT").await;
        outcome.map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "postgres_native".to_string(),
                operation: "commit".to_string(),
                source: e.to_string(),
            })
        })?;
        self.active = false;
        // 立刻归还连接：事务已结束，不再需要独占
        self.client.take();
        Ok(())
    }

    async fn rollback(&mut self) -> Result<(), CoreError> {
        if !self.active {
            return Ok(());
        }
        let Some(client) = self.client.as_ref() else {
            self.active = false;
            return Ok(());
        };
        let outcome = client.batch_execute("ROLLBACK").await;
        if let Err(e) = outcome {
            tracing::warn!("PostgreSQL native transaction rollback error: {}", e);
            // 回滚失败：保留 guard，交给 drop → 下一次取连接自愈，不能假装干净
            return Ok(());
        }
        self.active = false;
        self.client.take();
        Ok(())
    }
}

impl Drop for PostgresNativeTransaction {
    fn drop(&mut self) {
        // 不能在这里做异步清理（drop 里没法 await），只能把"会话可能仍在事务中"
        // 的事实留给数据库对象：下一次取连接时先补 ROLLBACK。
        if self.active {
            self.leaked.store(true, Ordering::SeqCst);
            tracing::warn!(
                "PostgresNativeTransaction dropped without commit/rollback; \
                 the session will be rolled back on next connection use"
            );
        }
    }
}

// ============================================================================
// MetadataBrowser trait 实现
// ============================================================================

#[async_trait::async_trait]
impl MetadataBrowser for PostgresNativeDatabase {
    /// 列出**服务器上所有可连接的库**（同 sqlx 驱动）。
    async fn get_catalogs(&self) -> Result<Vec<NodeInfo>, CoreError> {
        let result = self.query(crate::utils::PG_LIST_CATALOGS_SQL).await?;
        Ok(rows_to_node_info(&result, SchemaObjectKind::Catalog))
    }

    /// PG 一条连接只绑一个库：展开别的库要另开连接。
    fn catalog_is_connection_scoped(&self) -> bool {
        true
    }

    /// 这条连接绑的库（上层只查一次，之后走缓存）。
    async fn current_catalog(&self) -> Option<String> {
        let result = self
            .query(crate::utils::PG_CURRENT_DATABASE_SQL)
            .await
            .ok()?;
        crate::utils::batch_to_string_rows(&result)
            .into_iter()
            .next()
            .and_then(|row| row.into_iter().next())
            .filter(|name| !name.is_empty())
    }

    /// 一条连接只绑一个库，schema 内省只在当前库里做 —— 所以 `catalog` 参数**不用**
    /// （跨库浏览要靠「按库另开连接」，见 `get_catalogs` 的说明）。
    async fn get_schemas(&self, _catalog: &str) -> Result<Vec<NodeInfo>, CoreError> {
        let sql = crate::utils::PG_LIST_SCHEMAS_SQL;
        let result = self.query(sql).await?;
        Ok(rows_to_node_info(&result, SchemaObjectKind::Schema))
    }

    async fn get_tables(&self, _catalog: &str, schema: &str) -> Result<Vec<NodeInfo>, CoreError> {
        use arrow::array::StringArray;
        let sql = crate::utils::PG_LIST_TABLES_SQL;
        let result = self
            .query_with_params(sql, vec![Value::Text(schema.to_string())])
            .await?;
        let mut nodes: Vec<NodeInfo> = Vec::new();
        if let shared::models::QueryPayload::Batches(batches) = &result.payload {
            for batch in batches {
                if let (Some(name_arr), Some(type_arr)) = (
                    batch.column(0).as_any().downcast_ref::<StringArray>(),
                    batch.column(1).as_any().downcast_ref::<StringArray>(),
                ) {
                    for row_idx in 0..batch.num_rows() {
                        let table_type = type_arr.value(row_idx);
                        let kind = if table_type == "VIEW" {
                            SchemaObjectKind::View
                        } else {
                            SchemaObjectKind::Table
                        };
                        // S3-②：第 3/4 列 = 父表名 / 分区标记（PG 子表折叠进父表）。
                        // arrow StringArray 对 NULL 的 `value()` 返回空串，无需判 is_null。
                        let mut node = NodeInfo::new(name_arr.value(row_idx).to_string(), kind);
                        if let Some(parent_arr) =
                            batch.column(2).as_any().downcast_ref::<StringArray>()
                        {
                            let parent = parent_arr.value(row_idx);
                            if !parent.is_empty() {
                                node = node.with_parent(parent);
                                if let Some(part_arr) = batch
                                    .column(3)
                                    .as_any()
                                    .downcast_ref::<arrow::array::BooleanArray>(
                                )
                                    && part_arr.value(row_idx) {
                                        node = node.with_partition();
                                    }
                            }
                        }
                        nodes.push(node);
                    }
                }
            }
        }
        Ok(nodes)
    }

    async fn get_table_detail(
        &self,
        _catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<NodeDetail, CoreError> {
        let sql = crate::utils::PG_TABLE_DETAIL_SQL;
        // SQL 走 pg_catalog：`$1` = schema、`$2` = 表名（catalog 不用，见 `get_schemas`）
        let result = self
            .query_with_params(
                sql,
                vec![
                    Value::Text(schema.to_string()),
                    Value::Text(table.to_string()),
                ],
            )
            .await?;
        let columns = crate::utils::columns_from_detail_rows(&result);

        Ok(NodeDetail {
            node: NodeInfo::new(table, SchemaObjectKind::Table),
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
    ) -> Result<Vec<IndexDetail>, CoreError> {
        self.list_indexes(catalog, Some(schema), table).await
    }

    async fn get_constraints(
        &self,
        catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<Vec<ConstraintDetail>, CoreError> {
        self.list_constraints(catalog, Some(schema), table).await
    }

    /// 序列与触发器在 PostgreSQL 走**浏览器层**（而不是 `Database::list_*` 回退）：
    /// 回退路径要先让 `get_sequences` 返回空才算数，而 trait 默认实现就是空——
    /// 那是“未支持”与“真的没有”分辨不清的写法。这里直接给真实实现。
    async fn get_sequences(
        &self,
        _catalog: &str,
        schema: &str,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        let sql = "SELECT sequence_name FROM information_schema.sequences \
                   WHERE sequence_schema = $1 ORDER BY sequence_name";
        let result = self
            .query_with_params(sql, vec![Value::Text(schema.to_string())])
            .await?;
        Ok(rows_to_node_info(&result, SchemaObjectKind::Sequence))
    }

    async fn get_triggers(&self, _catalog: &str, schema: &str) -> Result<Vec<NodeInfo>, CoreError> {
        // 只取「名字 + 所属表」：触发事件（event_manipulation）当前没有展示位，不查。
        let sql = "SELECT trigger_name, event_object_table \
                   FROM information_schema.triggers \
                   WHERE trigger_schema = $1 ORDER BY trigger_name";
        let result = self
            .query_with_params(sql, vec![Value::Text(schema.to_string())])
            .await?;
        Ok(names_to_trigger_nodes(&result))
    }
}

/// PG 标识符引用：双引号包住，内部的双引号按 SQL 规则翻倍。
///
/// 视图的 `CREATE VIEW` 文本要能直接粘回 psql 执行，所以名字必须带引号：`My View`
/// 或不间大小写混排的标识符不加引号会变成另一张表。
fn pg_quote_ident(ident: &str) -> String {
    let mut out = String::with_capacity(ident.len() + 2);
    out.push('"');
    for ch in ident.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;

    const PG_URL: &str = "postgresql://postgres:postgresql@localhost:5432/business_db";

    /// 校验策略（纯函数）：无请求 = 历史行为（不校验）；verify 档才开校验，
    /// 视图 DDL 里的标识符必须带引号：空格、混排大小写、内嵌双引号都要能原样拼回。
    #[test]
    fn view_ddl_identifiers_are_quoted() {
        assert_eq!(super::pg_quote_ident("public"), "\"public\"");
        assert_eq!(super::pg_quote_ident("My View"), "\"My View\"");
        assert_eq!(super::pg_quote_ident("a\"b"), "\"a\"\"b\"");
    }

    /// `verify-ca` 不校主机名、`verify-full` 两者都校。
    #[test]
    fn tls_policy_follows_the_request() {
        use connection::config::{SslConfig, TlsRequest};
        use connection::url_params::SslMode;

        assert_eq!(pg_tls_policy(None), (false, false));

        let require = TlsRequest::new(
            SslMode::Require,
            SslConfig {
                verify_server_cert: false,
                ..Default::default()
            },
        );
        assert_eq!(
            pg_tls_policy(Some(&require)),
            (false, false),
            "require 只管加密"
        );

        let ca = TlsRequest::new(
            SslMode::VerifyCa,
            SslConfig {
                verify_server_cert: true,
                ..Default::default()
            },
        );
        assert_eq!(pg_tls_policy(Some(&ca)), (true, false));

        let full = TlsRequest::new(
            SslMode::VerifyFull,
            SslConfig {
                verify_server_cert: true,
                ..Default::default()
            },
        );
        assert_eq!(pg_tls_policy(Some(&full)), (true, true));
    }

    /// 证书文件读不到 / 两件套不齐 → **可见错误**（不静默变成不校验）。
    #[test]
    fn broken_cert_material_is_a_visible_error() {
        use connection::config::{SslConfig, TlsRequest};
        use connection::url_params::SslMode;

        let missing = std::env::temp_dir().join("rds_no_such_ca_file_9f3a.pem");
        let _ = std::fs::remove_file(&missing);
        let req = TlsRequest::new(
            SslMode::VerifyCa,
            SslConfig {
                verify_server_cert: true,
                ca_cert_path: Some(missing.to_string_lossy().to_string()),
                ..Default::default()
            },
        );
        let err = pg_tls_connector(Some(&req)).expect_err("缺文件应报错");
        assert!(err.to_string().contains("读取 CA 证书失败"), "{err}");

        let half = TlsRequest::new(
            SslMode::Require,
            SslConfig {
                verify_server_cert: false,
                client_cert_path: Some("D:/certs/only-cert.pem".to_string()),
                ..Default::default()
            },
        );
        let err = pg_tls_connector(Some(&half)).expect_err("缺私钥应报错");
        assert!(err.to_string().contains("缺少对应私钥"), "{err}");

        // 不提供任何请求：旧行为（不校验）仍然可构造连接器
        assert!(pg_tls_connector(None).is_ok());
    }

    /// C4a 回归：没有 `server_name` 时，证书认的就是连接串 host（旧行为逐字保持）。
    #[test]
    fn cert_domain_without_override_is_the_dial_host() {
        let base = native_tls::TlsConnector::builder()
            .danger_accept_invalid_certs(true)
            .build()
            .expect("构造 TLS 连接器");
        let connector = DomainTlsConnector::new(base, None);
        assert_eq!(connector.cert_domain("127.0.0.1"), "127.0.0.1");
        assert_eq!(connector.cert_domain("db.prod.example.com"), "db.prod.example.com");
    }

    /// C4a 回归：隧道把拨号地址改写成 127.0.0.1 之后，证书仍必须认原来那个 host。
    ///
    /// 这条是本刀的判据本身——`postgres-native-tls` 直接拿连接串 host 当 SNI/校验域名，
    /// 没有这层覆盖，"隧道 + verify-full"必然校验失败。
    #[test]
    fn cert_domain_prefers_the_configured_server_name() {
        let base = native_tls::TlsConnector::builder()
            .danger_accept_invalid_certs(true)
            .build()
            .expect("构造 TLS 连接器");
        let connector = DomainTlsConnector::new(base, Some("db.prod.example.com"));
        assert_eq!(
            connector.cert_domain("127.0.0.1"),
            "db.prod.example.com",
            "拨号地址不能拿来校验证书"
        );
    }

    /// 触发器结果集 → 对象列表：第 2 列（所属表）进 `parent_name`，NULL 时不填。
    /// 与 sqlx 驱动那份是各自的实现，所以两边各钉一遍。
    #[test]
    fn trigger_rows_carry_their_table_into_parent_name() {
        let schema = std::sync::Arc::new(Schema::new(vec![
            Field::new("trigger_name", DataType::Utf8, false),
            Field::new("event_object_table", DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                std::sync::Arc::new(StringArray::from(vec!["audit_trg", "orphan_trg"])),
                std::sync::Arc::new(StringArray::from(vec![Some("orders"), None])),
            ],
        )
        .expect("构造批次");
        let result = QueryResult::from_batches(
            vec!["trigger_name".to_string(), "event_object_table".to_string()],
            vec![batch],
        );

        let nodes = names_to_trigger_nodes(&result);
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].name, "audit_trg");
        assert_eq!(nodes[0].parent_name.as_deref(), Some("orders"));
        assert_eq!(nodes[1].parent_name, None, "NULL 所属表不该被填成空串");
    }

    #[tokio::test]
    #[ignore = "需要运行中的 PostgreSQL 服务"]
    async fn test_connect() {
        let db = PostgresNativeDatabase::new(PG_URL).await;
        assert!(db.is_ok(), "连接 PostgreSQL 失败: {:?}", db.err());
    }

    #[tokio::test]
    #[ignore = "需要运行中的 PostgreSQL 服务"]
    async fn test_query_select_one() -> Result<(), CoreError> {
        let db = PostgresNativeDatabase::new(PG_URL).await?;
        let result = db.query("SELECT 1 AS val").await?;
        assert_eq!(result.columns, vec!["val"]);
        Ok(())
    }

    #[tokio::test]
    #[ignore = "需要运行中的 PostgreSQL 服务"]
    async fn test_meta() -> Result<(), CoreError> {
        let db = PostgresNativeDatabase::new(PG_URL).await?;
        let meta = db.meta();
        assert!(meta.supports_transaction);
        Ok(())
    }

    #[tokio::test]
    #[ignore = "需要运行中的 PostgreSQL 服务"]
    async fn test_is_read_only_flag() -> Result<(), CoreError> {
        let db = PostgresNativeDatabase::new(PG_URL).await?;
        let result = db.query("SELECT 1").await?;
        assert_eq!(result.is_read_only, Some(true));
        Ok(())
    }
}
