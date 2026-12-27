//! MySQL 官方 Rust 驱动实现（基于 mysql_async 0.34）
//!
//! 与 sqlx 驱动的区别：
//! - mysql_async 是 MySQL 官方维护的纯 Rust 异步驱动
//! - 支持更多 MySQL 特定功能（协议压缩、原生认证插件等）
//! - 与 sqlx 驱动并存，用户可在连接时选择驱动

use arrow::array::{ArrayRef, BinaryArray, BooleanArray, Float64Array, Int64Array, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;

use crate::traits::MetadataBrowser;
use crate::utils::MY_LIST_CONSTRAINTS_SQL;
use crate::utils::{
    SqlFlavor, affected_rows_result, is_read_only_sql as shared_is_read_only_sql, returns_rows,
};
use crate::{
    ColumnDetail, ConstraintDetail, DataSourceMeta, Database, IndexDetail, NodeDetail, NodeInfo,
    PoolStatus, SchemaObjectKind, Transaction,
};
use shared::error::{ConnectionError, CoreError, DatabaseError};
use shared::models::{ArrowBatch, QueryResult, Value};

// ============================================================================
// TLS 连接器构造
// ============================================================================

/// 按 TLS 请求构造 mysql_async 的 `SslOpts`（纯函数，可测）。
///
/// 依据（`mysql_async 0.37` + `native-tls` 后端，改前复读 `src/opts/mod.rs` 与
/// `src/opts/native_tls_opts.rs`）：
/// - 证书链 / 主机名校验是两个 `danger_*` 开关，默认**都是开校验**——
///   「加密不校验」必须显式关掉（与 URL 上的 `verify_ca=false` 同一口径）；
/// - CA 走 `with_root_certs`——注意其元素类型 `PathOrBuf` **未在 crate 根导出**
///   （`mod opts` 是私有的），但类型推断可用：`vec![PathBuf::from(ca).into()]` 能解析到
///   `From<PathBuf> for PathOrBuf<'static>`（已实测可编译）；
/// - **客户端证书只接受 PKCS#12 存档**（`ClientIdentity::new(pkcs12)`），
///   PEM 证书 + 私钥两件套在该后端下无法表达 → 明确报错并引导用 sqlx 驱动，不静默丢弃。
pub(crate) fn mysql_async_ssl_opts(
    req: &connection::config::TlsRequest,
    server_name: Option<&str>,
) -> Result<mysql_async::SslOpts, CoreError> {
    let mut opts = mysql_async::SslOpts::default()
        .with_danger_accept_invalid_certs(!req.verifies_chain())
        .with_danger_skip_domain_validation(!req.verifies_hostname());
    // 证书该校验哪个名字：隧道把拨号地址改写成 127.0.0.1 之后，证书仍是原来那个 host 的。
    // `mysql_async` 自己拿 `host` 当校验域名，这里是它给的官方覆盖点（C4b，与 PG 的
    // `DomainTlsConnector` 同一件事）。
    if let Some(name) = server_name {
        opts = opts.with_danger_tls_hostname_override(Some(name.to_string()));
    }

    if let Some(ca) = req.ca_path() {
        opts = opts.with_root_certs(vec![std::path::PathBuf::from(ca).into()]);
    }

    match (req.client_cert_path(), req.client_key_path()) {
        (None, None) => {}
        (Some(cert), None) if is_pkcs12_archive(cert) => {
            opts = opts.with_client_identity(Some(mysql_async::ClientIdentity::new(
                std::path::PathBuf::from(cert).into(),
            )));
        }
        (Some(cert), None) => {
            return Err(tls_unsupported(format!(
                "客户端证书 `{cert}` 不是 PKCS#12 存档（.p12 / .pfx）：\
                 mysql_async 的 native-tls 后端只接受 PKCS#12 客户端身份。\
                 请改用「MySQL (sqlx)」驱动（它直接接受 PEM 证书 + 私钥）"
            )));
        }
        (Some(_), Some(_)) => {
            return Err(tls_unsupported(
                "mysql_async 的 native-tls 后端不接受 PEM 证书 + 私钥两件套\
                 （只接受 PKCS#12 存档）：请改用「MySQL (sqlx)」驱动，\
                 或把证书导出为 .p12/.pfx 后只填「客户端证书」一栏"
                    .to_string(),
            ));
        }
        (None, Some(_)) => {
            return Err(tls_unsupported(
                "填了客户端私钥但没有客户端证书：两者需成对（或只给 PKCS#12 存档）".to_string(),
            ));
        }
    }

    Ok(opts)
}

/// 是否像 PKCS#12 存档（按扩展名，大小写不敏感）。
fn is_pkcs12_archive(path: &str) -> bool {
    let lower = path.trim().to_ascii_lowercase();
    lower.ends_with(".p12") || lower.ends_with(".pfx")
}

fn tls_unsupported(reason: String) -> CoreError {
    CoreError::connection(ConnectionError::NotSupported(format!(
        "mysql_native: {reason}"
    )))
}

// ============================================================================
// MySQL Native Database 结构体
// ============================================================================

/// MySQL 官方驱动数据库实例
///
/// 封装 `mysql_async::Pool` 连接池，通过 `Database` trait 提供统一的查询/执行接口。
/// 元数据浏览通过 `MetadataBrowser` trait 实现，查询 `information_schema`。
pub struct MySqlNativeDatabase {
    pool: mysql_async::Pool,
    /// 会话级默认 schema：最后一次成功的 `USE ...`（文本原样）
    ///
    /// `USE` 是**连接级**状态，而 `pool.get_conn()` 每次可能给不同连接。只发一次的话，
    /// 紧随其后的用户语句可能落在另一条连接上，未限定名就回到连接默认库（真机实测：
    /// 切 schema 后 `SELECT count(*) FROM t` 报 `Table 'mysql.t' doesn't exist`）。
    /// 所以每拿到一条连接都要把这条状态补上——见 [`replay_session_sql`]。
    session_sql: Arc<Mutex<Option<String>>>,
    server_version: Option<String>,
    max_connections: usize,
    min_connections: usize,
    /// 取消用：建连参数副本。取消要在**另一条**连接上发 `KILL QUERY <thread_id>`，
    /// 因为正在跑语句的那条连接被占住，发不出任何新语句。
    kill_opts: mysql_async::Opts,
}

/// sqlx 词汇的 SSL 参数（`mysql` 驱动拼进 URL 的就是这一套）。
///
/// 内核把 `mysql` 这个名字解析到本驱动时，URL 里已经带着 `ssl-mode` / `ssl-ca` ……
/// 而 `mysql_async::Opts::from_url` 遇到未知键**直接报错**（不是忽略），
/// 于是「用 MySQL 官方实现 + 开了 SSL」会连不上。剥掉再解析，证书与校验语义由
/// [`MySqlNativeDatabase::new_with_tls`] 的 `TlsRequest` 承担。
fn strip_sqlx_ssl_params(url: &str) -> Option<String> {
    const SQLX_ONLY: [&str; 4] = ["ssl-mode", "ssl-ca", "ssl-cert", "ssl-key"];
    let (head, query) = url.split_once('?')?;
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let key = pair.split('=').next().unwrap_or_default();
            !SQLX_ONLY.iter().any(|name| key.eq_ignore_ascii_case(name))
        })
        .filter(|pair| !pair.is_empty())
        .collect();
    if kept.len() == query.split('&').filter(|p| !p.is_empty()).count() {
        return None; // 没有 sqlx 专属参数，别动原串
    }
    Some(if kept.is_empty() {
        head.to_string()
    } else {
        format!("{head}?{}", kept.join("&"))
    })
}

impl MySqlNativeDatabase {
    /// 从连接 URL 创建新的 MySQL 数据库实例
    pub async fn new(url: &str) -> Result<Self, CoreError> {
        Self::new_with_tls(url, None).await
    }

    /// 从连接 URL + 结构化 TLS 请求创建实例。
    ///
    /// URL 上的 `require_ssl` / `verify_ca` / `verify_identity` 只能表达「要不要加密」，
    /// **CA 与客户端证书必须走这里**（`SslOpts`）。
    pub async fn new_with_tls(
        url: &str,
        tls: Option<&connection::config::TlsRequest>,
    ) -> Result<Self, CoreError> {
        Self::new_with_tls_server_name(url, tls, None).await
    }

    /// 与 [`Self::new_with_tls`] 相同，但显式给出**证书该认的名字**（C4b）。
    ///
    /// `server_name = None` 时行为与旧路径完全一致（用连接串 host）。
    /// 有值（隧道 / 代理改写后的场景）时，`mysql_async` 的域名校验用它，
    /// 拨号地址仍是连接串里的 `127.0.0.1:<port>`。
    pub async fn new_with_tls_server_name(
        url: &str,
        tls: Option<&connection::config::TlsRequest>,
        server_name: Option<&str>,
    ) -> Result<Self, CoreError> {
        Self::build(url, tls, server_name, false).await
    }

    /// 与 [`Self::new_with_tls_server_name`] 相同，但建一条**会话独占**的实例（K11b-1）。
    ///
    /// 差别只有池参数：`min = max = 1`（一个会话只有一条物理连接）且
    /// `reset_connection = false`（归还时不发 `COM_RESET_CONNECTION`）。
    ///
    /// 为什么必须两者一起改：默认池会在语句之间换连接、并在归还时 reset 会话状态，
    /// 于是 `CREATE TEMPORARY TABLE` / `SET @x` / `USE` 下一句就失效（真机实测：会话自己刚建的
    /// 临时表，下一句就报 `Table ... doesn't exist`）。池钉成 1 条后，语句在池上排队，
    /// 这正是"一条连接一个事务域"该有的语义。
    pub async fn new_with_tls_server_name_dedicated(
        url: &str,
        tls: Option<&connection::config::TlsRequest>,
        server_name: Option<&str>,
    ) -> Result<Self, CoreError> {
        Self::build(url, tls, server_name, true).await
    }

    async fn build(
        url: &str,
        tls: Option<&connection::config::TlsRequest>,
        server_name: Option<&str>,
        dedicated: bool,
    ) -> Result<Self, CoreError> {
        let opts = match mysql_async::Opts::from_url(url) {
            Ok(opts) => opts,
            Err(original) => {
                // `mysql`（sqlx）词汇的 SSL 参数会原样带到这里：剥掉重试一次
                let Some(cleaned) = strip_sqlx_ssl_params(url) else {
                    return Err(CoreError::database(DatabaseError::Driver {
                        db_type: "mysql_native".to_string(),
                        operation: "parse_url".to_string(),
                        source: original.to_string(),
                    }));
                };
                tracing::warn!(
                    "连接 URL 含 sqlx 专属 SSL 参数（ssl-mode / ssl-ca / ssl-cert / ssl-key），已剥离后解析；证书与校验走 TlsRequest"
                );
                mysql_async::Opts::from_url(&cleaned).map_err(|e| {
                    CoreError::database(DatabaseError::Driver {
                        db_type: "mysql_native".to_string(),
                        operation: "parse_url".to_string(),
                        source: e.to_string(),
                    })
                })?
            }
        };
        let kill_opts = opts.clone();
        let mut builder = mysql_async::OptsBuilder::from_opts(opts);
        if dedicated {
            // 会话独占：池钉成一条物理连接 + 归还时不 reset 会话状态（见
            // `new_with_tls_server_name_dedicated` 的注释）。
            // `PoolConstraints::new(1, 1)` 一定成立（min <= max 且 max > 0）。
            let constraints =
                mysql_async::PoolConstraints::new(1, 1).expect("1 <= 1 且 1 > 0，约束必然成立");
            builder = builder.pool_opts(
                mysql_async::PoolOpts::default()
                    .with_constraints(constraints)
                    .with_reset_connection(false),
            );
        }
        if let Some(req) = tls {
            builder = builder.ssl_opts(Some(mysql_async_ssl_opts(req, server_name)?));
        }
        let pool = mysql_async::Pool::new(builder);
        // 验证连接并获取版本号
        let mut conn = pool.get_conn().await.map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "mysql_native".to_string(),
                operation: "connect".to_string(),
                source: e.to_string(),
            })
        })?;
        let server_version = {
            use mysql_async::prelude::Queryable;
            let mut result = conn.query_iter("SELECT VERSION()").await.map_err(|e| {
                CoreError::database(DatabaseError::Driver {
                    db_type: "mysql_native".to_string(),
                    operation: "version".to_string(),
                    source: e.to_string(),
                })
            })?;
            let rows: Vec<mysql_async::Row> = result.collect().await.map_err(|e| {
                CoreError::database(DatabaseError::Driver {
                    db_type: "mysql_native".to_string(),
                    operation: "version".to_string(),
                    source: e.to_string(),
                })
            })?;
            rows.first().and_then(|r| {
                let val: mysql_async::Value = r.get(0).unwrap_or(mysql_async::Value::NULL);
                match val {
                    mysql_async::Value::Bytes(b) => String::from_utf8(b).ok(),
                    _ => None,
                }
            })
        };
        Ok(Self {
            pool,
            session_sql: Arc::new(Mutex::new(None)),
            server_version,
            max_connections: 10,
            min_connections: 0,
            kill_opts,
        })
    }
}

// ============================================================================
// SQL 工具函数
// ============================================================================

/// 查询级超时：15 秒无响应即熔断（任务层 30s 之外的驱动层早熔断，对齐 `mysql.rs` /
/// `postgres.rs` 既有口径；B-2-2 方案 C 补齐 mysql_async 池路径缺口）。
///
/// 池连接超时后由 recycler 自动识别脏连接清理（排空未读完结果包 / 回滚事务，清理失败即
/// 丢弃重建），业务侧不手动 reset、不做连接置空——与 sqlx 单连接复用路径的 `*guard = None`
/// 销毁重建语义不同。
const MYSQL_NATIVE_QUERY_TIMEOUT: Duration = Duration::from_secs(15);

/// 只读语句判定：口径表在 [`crate::utils::is_read_only_sql`]（六个驱动共用一份）。
fn is_read_only_sql(sql: &str) -> bool {
    shared_is_read_only_sql(sql, SqlFlavor::MySql)
}

/// 每次查询独立的「正在跑的线程 id」登记槽。
///
/// 为什么是每次调用一个：驱动实例可以被并发调用，一个共享的 `Option<u64>` 会让
/// 两次取消互相覆盖，`KILL QUERY` 就可能打到别人的查询上。
///
/// 为什么是 `u64` 而不是 `u32`：`CONNECTION_ID()` 的类型是 `BIGINT UNSIGNED`，
/// 用 `u32` 解码会被 mysql_async 判类型不符而整体失败（一次真机测试就栽在这）。
type ThreadSlot = Arc<std::sync::Mutex<Option<u64>>>;

fn new_thread_slot() -> ThreadSlot {
    Arc::new(std::sync::Mutex::new(None))
}

fn lock_slot(slot: &ThreadSlot) -> std::sync::MutexGuard<'_, Option<u64>> {
    // 中毒（持锁线程 panic）时仍取回内层数据：这里只有 `Option<u64>`，不存在中间态
    slot.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// 登记守卫：`Drop` 时清空槽位。
///
/// 必须 drop-safe：`query_with_cancel` 里有多条提前返回（会话语句、写语句、错误），
/// 残留一个陈旧的线程 id，可能被服务端回收复用后打到别人的查询上。
struct ActiveThread(ThreadSlot);

impl Drop for ActiveThread {
    fn drop(&mut self) {
        *lock_slot(&self.0) = None;
    }
}

fn register_active_thread(slot: &ThreadSlot, thread_id: u64) -> ActiveThread {
    *lock_slot(slot) = Some(thread_id);
    ActiveThread(Arc::clone(slot))
}

/// 「已放弃等待」错误：真取消已经发出，但极端情形（KILL 未生效）下语句仍可能在跑，
/// 所以文案不承诺「已停止」（与其余驱动共用 [`crate::traits::CANCELLED_BY_CLIENT_REASON`]）。
fn cancelled_query_error(sql: String) -> CoreError {
    CoreError::database(DatabaseError::Query {
        sql,
        reason: crate::traits::CANCELLED_BY_CLIENT_REASON.to_string(),
        position: None,
        location: None,
    })
}

/// 在**另一条**连接上执行 `KILL QUERY`。
///
/// 只能这样：正在跑语句的连接被占住，同一个连接发不出第二条语句。
/// 失败只记账不报错——取消已经发出，此时把「杀不掉」升级成查询错误会掩盖
/// 用户的真实意图（用户要的是停下来）。
async fn kill_mysql_thread(opts: &mysql_async::Opts, thread_id: u64) {
    use mysql_async::prelude::Queryable;
    let mut killer = match mysql_async::Conn::new(opts.clone()).await {
        Ok(conn) => conn,
        Err(e) => {
            tracing::warn!("MySQL 取消：无法另开连接执行 KILL QUERY {thread_id}：{e}");
            return;
        }
    };
    // 文本协议：`KILL` 属于 MySQL 拒绝在 prepared 协议里执行的那批语句
    match killer.query_drop(format!("KILL QUERY {thread_id}")).await {
        // 语句已经自己跑完 / 连接已回收 → 服务端回 Unknown thread id，属正常竞态
        Err(e) => tracing::debug!("MySQL 取消：KILL QUERY {thread_id} 未生效（多半已结束）：{e}"),
        Ok(()) => tracing::debug!("MySQL 取消：已 KILL QUERY {thread_id}"),
    }
}

/// 把记下的**会话级默认 schema**（最后一次 `USE ...`）补到本次拿到的连接上。
///
/// 为什么必须有：`USE` 是连接级状态，而 `pool.get_conn()` 每次可能给不同连接——
/// 只发一次的话，紧随其后的用户语句可能落在另一条连接上，未限定名回到连接默认库。
async fn replay_session_sql(
    session: &Mutex<Option<String>>,
    conn: &mut mysql_async::Conn,
) -> Result<(), CoreError> {
    use mysql_async::prelude::Queryable;
    let sql = session.lock().await.clone();
    let Some(sql) = sql else {
        return Ok(());
    };
    conn.query_drop(&sql).await.map_err(|e| {
        CoreError::database(DatabaseError::Driver {
            db_type: "mysql_native".to_string(),
            operation: "session_context".to_string(),
            source: e.to_string(),
        })
    })
}

/// 跑一句「改会话默认 schema」的语句（`USE ...`），并把它记成当前会话状态。
///
/// 必须走**文本协议**（`query_drop`）：MySQL 对 prepared 里的 `USE` 直接回
/// `ERROR 1295: This command is not supported in the prepared statement protocol yet`
/// （真机实测。`execute_writing` 用的 `exec_drop` 就是 prepared，所以 `USE` 不能走那儿）。
async fn run_session_statement(
    session: &Mutex<Option<String>>,
    conn: &mut mysql_async::Conn,
    sql: &str,
) -> Result<QueryResult, CoreError> {
    use mysql_async::prelude::Queryable;
    conn.query_drop(sql)
        .await
        .map_err(|e| mysql_native_query_error(sql, &e))?;
    *session.lock().await = Some(sql.trim().to_string());
    // `USE` 不改数据：影响行数按 0 如实报（不是「没结果」）
    Ok(affected_rows_result(0))
}

/// 写语句（不返回行）跑 `exec_drop`，再从连接上读**真实影响行数**（B5 / P0.6）
///
/// `exec_iter` 路径对 DML 只能给出「无结果集」这个事实，拿不到计数；
/// `exec_drop` 会丢弃结果集，随后 `Conn::affected_rows()` 给出服务器报的行数。
/// mysql_async 错误 → 引擎错误；**带上数据库指认的对象**（表 / 列 / 约束）。
///
/// MySQL 的协议层没有这些字段（那是 PG 才有的），所以从消息文本里认 ——
/// 形态与样本见 `crate::error_location::mysql`。拿不到就是 `None`，
/// 界面不写一句空话。
fn mysql_native_query_error(sql: &str, error: &mysql_async::Error) -> CoreError {
    let message = error.to_string();
    let location = crate::error_location::mysql(&message);
    CoreError::database(DatabaseError::query(sql, message).with_location(location))
}

/// 查询超时错误：池路径不销毁重建连接，文案不带「连接已重建」，与 sqlx 单连接复用路径区分。
fn mysql_native_timeout_error(sql: &str) -> CoreError {
    CoreError::database(DatabaseError::query(
        sql.to_string(),
        format!(
            "查询超时（{} 秒无响应），请重试",
            MYSQL_NATIVE_QUERY_TIMEOUT.as_secs()
        ),
    ))
}

async fn execute_writing(
    conn: &mut mysql_async::Conn,
    sql: &str,
    params: mysql_async::Params,
) -> Result<QueryResult, CoreError> {
    use mysql_async::prelude::Queryable;
    conn.exec_drop(sql, params)
        .await
        .map_err(|e| mysql_native_query_error(sql, &e))?;
    Ok(affected_rows_result(conn.affected_rows()))
}

/// 文本协议版写语句（`query_drop`）。
///
/// MySQL 8 的 prepared 协议对 `CREATE TRIGGER / PROCEDURE / FUNCTION / EVENT`
/// 等直接报 `ERROR 1295`（真机实证）。这些语句只能走文本协议；`affected_rows`
/// 同样来自 OK packet，B5 的「真实影响行数」语义不变。
async fn execute_writing_text(
    conn: &mut mysql_async::Conn,
    sql: &str,
) -> Result<QueryResult, CoreError> {
    use mysql_async::prelude::Queryable;
    conn.query_drop(sql)
        .await
        .map_err(|e| mysql_native_query_error(sql, &e))?;
    Ok(affected_rows_result(conn.affected_rows()))
}

/// `Value` → mysql_async 参数（K8a：事务内外共用**唯一一份**映射）
///
/// DBeaver 的 `DBDValueHandler` 在我们这边的等价物：按类型挑 mysql 的原生值，
/// 值不经过文本（`Text` 走 `Bytes` 是 MySQL 协议的原样载荷，不是拼 SQL 字面量）。
/// 新增 `Value` 变体时只改这一处。
fn mysql_param_values(params: &[Value]) -> Vec<mysql_async::Value> {
    params
        .iter()
        .map(|v| match v {
            Value::Null => mysql_async::Value::NULL,
            Value::Bool(b) => mysql_async::Value::Int(if *b { 1 } else { 0 }),
            Value::Int(i) => mysql_async::Value::Int(*i),
            Value::Float(f) => mysql_async::Value::Double(*f),
            Value::Text(s) => mysql_async::Value::Bytes(s.as_bytes().to_vec()),
            Value::Bytes(b) => mysql_async::Value::Bytes(b.clone()),
        })
        .collect()
}

// ============================================================================
// Arrow 转换
// ============================================================================

/// 按列的**声明类型**决定 Arrow 类型。
///
/// 必须看声明，不能只看行值：`mysql_async` 走文本协议时数值也以 `Value::Bytes` 回，
/// 按值猜会把 `INT` / `DECIMAL` 全判成字符串（真机实证：`CAST(1 AS SIGNED)` 得
/// `Utf8`），下游（洞察判型 / 结果区列类型 / 取样保型）跟着一起失真。
///
/// 【B4e 真机实测，三处改判】
/// - `DECIMAL` 过去落 `Float64`：`DECIMAL(38,10)` 取回 `Float(1e28)`，38 位有效数字
///   全部丢光。文本协议与二进制协议下 `mysql_async` 都把它解成**精确十进制字符串**
///   （实测 `Bytes("1234…0123456789")`），所以落 `Utf8` 即保精度（类型降级，值不丢）。
/// - `BIGINT UNSIGNED` 过去落 `Int64`：文本协议解析失败 → 静默 `Null`；
///   二进制协议 `UInt(18446744073709551615)` → `as i64` → `-1`。两种协议两种失真。
///   现在**按取值判越界**：列里只要有一个值装不进 i64，整列升 `Utf8`（20 位十进制保精度）；
///   不越界的 `UNSIGNED` 列仍是 `Int64`（不能只看声明——`CAST(42 AS UNSIGNED)` 也是
///   `LONGLONG + UNSIGNED_FLAG`，按声明升文本会把正常整数一起降级）。
/// - `BLOB` / `VARBINARY` / `BIT` / `GEOMETRY` 过去落 `Utf8`：二进制被
///   `from_utf8_lossy` 洗成 `"\0\ufffd"`（0xFF → U+FFFD），**不可逆**。现在落 `Binary`。
fn declared_arrow_type(column: &mysql_async::Column) -> DataType {
    use mysql_async::consts::ColumnType;
    match column.column_type() {
        ColumnType::MYSQL_TYPE_TINY
        | ColumnType::MYSQL_TYPE_SHORT
        | ColumnType::MYSQL_TYPE_LONG
        | ColumnType::MYSQL_TYPE_INT24
        | ColumnType::MYSQL_TYPE_LONGLONG
        | ColumnType::MYSQL_TYPE_YEAR => DataType::Int64,
        ColumnType::MYSQL_TYPE_FLOAT | ColumnType::MYSQL_TYPE_DOUBLE => DataType::Float64,
        // 值保真、类型降级：DECIMAL 的十进制文本原样保留（含 scale 尾零）。
        ColumnType::MYSQL_TYPE_DECIMAL | ColumnType::MYSQL_TYPE_NEWDECIMAL => DataType::Utf8,
        // 二进制列：字节必须按字节取，不许当文本。
        //
        // 注意：`BLOB` 族（252/249/250/251）与 `STRING`/`VAR_STRING`（254/253）
        // **同一组常量被文本列共用**（`TEXT` / `VARCHAR` / `CHAR` 也是这些类型），
        // 协议里唯一的区分是字符集：二进制 collation id = 63。按类型名硬判会把
        // 所有 VARCHAR 变成 BLOB，故必须看 `character_set()`。
        ColumnType::MYSQL_TYPE_TINY_BLOB
        | ColumnType::MYSQL_TYPE_BLOB
        | ColumnType::MYSQL_TYPE_MEDIUM_BLOB
        | ColumnType::MYSQL_TYPE_LONG_BLOB
        | ColumnType::MYSQL_TYPE_STRING
        | ColumnType::MYSQL_TYPE_VAR_STRING
        | ColumnType::MYSQL_TYPE_VARCHAR => {
            if column.character_set() == BINARY_CHARSET_ID {
                DataType::Binary
            } else {
                DataType::Utf8
            }
        }
        // 位串与几何：协议层无字符集，恒为字节。
        ColumnType::MYSQL_TYPE_BIT | ColumnType::MYSQL_TYPE_GEOMETRY => DataType::Binary,
        _ => DataType::Utf8,
    }
}

/// MySQL 二进制字符集（binary collation）的 id。
const BINARY_CHARSET_ID: u16 = 63;

/// 取值成 `i64`：文本协议下数值以字节串回来，必须能解析。
///
/// `UInt` 不许 `as i64`（B4e 实测：`BIGINT UNSIGNED` 上限会变 `-1`）。
fn value_as_i64(value: &mysql_async::Value) -> Option<i64> {
    match value {
        mysql_async::Value::Int(v) => Some(*v),
        mysql_async::Value::UInt(v) => i64::try_from(*v).ok(),
        mysql_async::Value::Bytes(b) => std::str::from_utf8(b).ok()?.trim().parse().ok(),
        _ => None,
    }
}

/// 取值成 `f64`：同上，允许从字节串解析。
fn value_as_f64(value: &mysql_async::Value) -> Option<f64> {
    match value {
        mysql_async::Value::Float(v) => Some(*v as f64),
        mysql_async::Value::Double(v) => Some(*v),
        mysql_async::Value::Int(v) => Some(*v as f64),
        mysql_async::Value::UInt(v) => Some(*v as f64),
        mysql_async::Value::Bytes(b) => std::str::from_utf8(b).ok()?.trim().parse().ok(),
        _ => None,
    }
}

/// 没有列元数据时的兜底：遍历行值取最宽类型（0=Null, 1=Bool, 2=Int64, 3=Float64, 4=Binary, 5=Utf8）。
fn detect_by_values(rows: &[mysql_async::Row], col_idx: usize) -> u8 {
    let mut detected_rank: u8 = 0;
    for row in rows {
        let val: mysql_async::Value = row.get(col_idx).unwrap_or(mysql_async::Value::NULL);
        let row_rank = match &val {
            mysql_async::Value::NULL => 0,
            mysql_async::Value::Int(0) | mysql_async::Value::Int(1) if detected_rank < 1 => 1,
            mysql_async::Value::Int(_) => 2,
            // 越界 u64 装不进 i64：按最宽类型收成文本（旧实现 `as i64` 会改值）。
            mysql_async::Value::UInt(v) => {
                if i64::try_from(*v).is_ok() {
                    2
                } else {
                    5
                }
            }
            mysql_async::Value::Float(_) | mysql_async::Value::Double(_) => 3,
            mysql_async::Value::Bytes(b) => {
                if std::str::from_utf8(b).is_ok() {
                    5
                } else {
                    4
                }
            }
            mysql_async::Value::Date(..) | mysql_async::Value::Time(..) => 5,
        };
        if row_rank > detected_rank {
            detected_rank = row_rank;
        }
        if detected_rank == 5 {
            break;
        }
    }
    detected_rank
}

/// 整数列里是否有装不进 `i64` 的值。
///
/// 文本协议下数值以 `Bytes` 回（`"18446744073709551615"`），二进制协议下是 `UInt`。
/// 两者都要判：能按 `u64` 解析但按 `i64` 解析失败的，就是越界。
fn column_overflows_i64(rows: &[mysql_async::Row], col_idx: usize) -> bool {
    rows.iter()
        .any(|row| match row.get::<mysql_async::Value, _>(col_idx) {
            None | Some(mysql_async::Value::NULL) => false,
            Some(mysql_async::Value::UInt(v)) => i64::try_from(v).is_err(),
            Some(mysql_async::Value::Bytes(b)) => match std::str::from_utf8(&b) {
                Ok(s) => {
                    let t = s.trim();
                    t.parse::<i64>().is_err() && t.parse::<u64>().is_ok()
                }
                Err(_) => false,
            },
            Some(_) => false,
        })
}

/// MySQL 列元数据 → 类型名（**驱动原话**，不经过 Arrow）
///
/// 为什么不能靠 Arrow：`mysql_native_rows_to_arrow` 里 `DECIMAL|NEWDECIMAL → Utf8`、
/// 时间族同样落 `Utf8`。一旦下游只能看 Arrow，金额与日期就永远只是"文本"。
///
/// 名字用 MySQL 用户熟悉的写法（`decimal` / `datetime` / `varchar`），不是
/// `MYSQL_TYPE_NEWDECIMAL` 这种协议常量——它会原样出现在结果集的类型提示与建表 DDL 里。
///
/// 两处必须看元数据而不能只看类型常量：
/// - **二进制 vs 文本**：`VAR_STRING` / `STRING` / `BLOB` 族被 `VARCHAR` / `CHAR` / `TEXT`
///   共用（见 `declared_arrow_type` 同一处注释），唯一区分是字符集（binary collation = 63）。
///   不判字符集，`VARBINARY` 会报成 `varchar`——下游把字节当文本，渲染就是乱码。
/// - **无符号**：`LONGLONG + UNSIGNED_FLAG` 的上限 `18446744073709551615` 装不进 `i64`，
///   报 `bigint unsigned` 让下游知道"这列不是可 i64 的整数"，而不是假装 `bigint`。
fn mysql_native_column_type_name(column: &mysql_async::Column) -> String {
    let raw = format!("{:?}", column.column_type());
    let bare = raw.strip_prefix("MYSQL_TYPE_").unwrap_or(&raw);
    let binary = column.character_set() == BINARY_CHARSET_ID;
    let unsigned = column
        .flags()
        .contains(mysql_async::consts::ColumnFlags::UNSIGNED_FLAG);
    let name = match bare {
        "NEWDECIMAL" | "DECIMAL" => "decimal",
        "VAR_STRING" => {
            if binary {
                "varbinary"
            } else {
                "varchar"
            }
        }
        "VARCHAR" => {
            if binary {
                "varbinary"
            } else {
                "varchar"
            }
        }
        "STRING" => {
            if binary {
                "binary"
            } else {
                "char"
            }
        }
        "TINY_BLOB" => {
            if binary {
                "tinyblob"
            } else {
                "tinytext"
            }
        }
        "BLOB" => {
            if binary {
                "blob"
            } else {
                "text"
            }
        }
        "MEDIUM_BLOB" => {
            if binary {
                "mediumblob"
            } else {
                "mediumtext"
            }
        }
        "LONG_BLOB" => {
            if binary {
                "longblob"
            } else {
                "longtext"
            }
        }
        "GEOMETRY" => "geometry",
        "TINY" => "tinyint",
        "SHORT" => "smallint",
        "INT24" => "mediumint",
        "LONG" => "int",
        "LONGLONG" => "bigint",
        "DATETIME" | "DATETIME2" | "TIMESTAMP" | "TIMESTAMP2" => "datetime",
        "TIME" | "TIME2" => "time",
        "DATE" | "NEWDATE" => "date",
        "DOUBLE" => "double",
        "FLOAT" => "float",
        "BIT" => "bit",
        "JSON" => "json",
        "ENUM" => "enum",
        "SET" => "set",
        "YEAR" => "year",
        "NULL" => "null",
        _ => return bare.to_ascii_lowercase(),
    }
    .to_string();
    // 只有整数族带 `unsigned`：`decimal unsigned` 是 MySQL 不允许的写法，别造出来。
    if unsigned
        && matches!(
            name.as_str(),
            "tinyint" | "smallint" | "mediumint" | "int" | "bigint"
        )
    {
        return format!("{name} unsigned");
    }
    name
}

/// 将 mysql_async Row 转换为 Arrow 批处理
fn mysql_native_rows_to_arrow(
    columns: &[String],
    rows: &[mysql_async::Row],
    meta: Option<&[mysql_async::Column]>,
) -> Result<ArrowBatch, CoreError> {
    let num_rows = rows.len();
    let num_cols = columns.len();
    let mut arrays: Vec<ArrayRef> = Vec::with_capacity(num_cols);

    for col_idx in 0..num_cols {
        let mut string_values: Vec<Option<String>> = Vec::with_capacity(num_rows);
        let mut int_values: Vec<Option<i64>> = Vec::with_capacity(num_rows);
        let mut float_values: Vec<Option<f64>> = Vec::with_capacity(num_rows);
        let mut bool_values: Vec<Option<bool>> = Vec::with_capacity(num_rows);
        let mut binary_values: Vec<Option<Vec<u8>>> = Vec::with_capacity(num_rows);

        // 有列元数据就按声明类型走（权威）；没有才退回「遍历行值取最宽类型」
        let mut effective_type = match meta.and_then(|meta| meta.get(col_idx)) {
            Some(column) => declared_arrow_type(column),
            None => match detect_by_values(rows, col_idx) {
                1 => DataType::Boolean,
                2 => DataType::Int64,
                3 => DataType::Float64,
                4 => DataType::Binary,
                _ => DataType::Utf8,
            },
        };
        // 声明是整数、但取值越过 i64（BIGINT UNSIGNED 上限）：整列升文本保精度。
        if effective_type == DataType::Int64 && column_overflows_i64(rows, col_idx) {
            effective_type = DataType::Utf8;
        }

        for row in rows {
            let val: mysql_async::Value = row.get(col_idx).unwrap_or(mysql_async::Value::NULL);
            match effective_type {
                DataType::Boolean => {
                    let b = match value_as_i64(&val) {
                        Some(1) => Some(true),
                        Some(0) => Some(false),
                        _ => None,
                    };
                    bool_values.push(b);
                }
                DataType::Int64 => {
                    int_values.push(value_as_i64(&val));
                }
                DataType::Float64 => {
                    float_values.push(value_as_f64(&val));
                }
                DataType::Binary => {
                    let b = match &val {
                        mysql_async::Value::Bytes(v) => Some(v.clone()),
                        mysql_async::Value::NULL => None,
                        _ => None,
                    };
                    binary_values.push(b);
                }
                _ => {
                    let s = match &val {
                        mysql_async::Value::NULL => None,
                        mysql_async::Value::Bytes(b) => {
                            Some(String::from_utf8_lossy(b).to_string())
                        }
                        mysql_async::Value::Int(v) => Some(v.to_string()),
                        mysql_async::Value::UInt(v) => Some(v.to_string()),
                        mysql_async::Value::Float(v) => Some(v.to_string()),
                        mysql_async::Value::Double(v) => Some(v.to_string()),
                        mysql_async::Value::Date(y, m, d, h, min, s, _us) => Some(format!(
                            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                            y, m, d, h, min, s
                        )),
                        mysql_async::Value::Time(neg, days, hours, minutes, seconds, _us) => {
                            let days = *days as i64;
                            let hours = *hours as i64;
                            let minutes = *minutes as i64;
                            let seconds = *seconds as i64;
                            let total = if *neg {
                                -(days * 86400 + hours * 3600 + minutes * 60 + seconds)
                            } else {
                                days * 86400 + hours * 3600 + minutes * 60 + seconds
                            };
                            Some(total.to_string())
                        }
                    };
                    string_values.push(s);
                }
            }
        }

        let array: ArrayRef = match effective_type {
            DataType::Boolean => Arc::new(BooleanArray::from(bool_values)),
            DataType::Int64 => Arc::new(Int64Array::from(int_values)),
            DataType::Float64 => Arc::new(Float64Array::from(float_values)),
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
            db_type: "mysql_native".to_string(),
            operation: "arrow_conversion".to_string(),
            source: e.to_string(),
        })
    })
}

// ============================================================================
// 辅助: 从 QueryResult 解析 NodeInfo 列表
// ============================================================================

/// 单列名字结果集 → 对象列表（catalog / schema / 例程等只在内省里露名字的类别）。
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

// ============================================================================
// build_query_result 辅助函数
// ============================================================================

/// 把查询结果装进 `QueryResult`（`is_read_only` 如实填，理由见 sqlx 那份）。
fn build_query_result(
    columns: &[String],
    rows: &[mysql_async::Row],
    is_read_only: bool,
) -> Result<QueryResult, CoreError> {
    if rows.is_empty() {
        return Ok(QueryResult::with_batches(
            columns.to_vec(),
            vec![],
            Some(is_read_only),
        ));
    }
    let meta = rows.first().map(|row| row.columns_ref());
    let batch = mysql_native_rows_to_arrow(columns, rows, meta)?;
    // 类型取列元数据原话（`decimal` / `datetime` / `varchar`），不从 Arrow 反推：
    // Arrow 侧 `NEWDECIMAL` 与时间族都塌成 `Utf8`，那是**有损中间态**，当不了类型事实。
    let driver_types: Vec<String> = meta
        .map(|columns| columns.iter().map(mysql_native_column_type_name).collect())
        .unwrap_or_default();
    Ok(QueryResult::with_batches_and_types(
        columns.to_vec(),
        driver_types,
        vec![batch],
        Some(is_read_only),
    ))
}

// ============================================================================
// Database trait 实现
// ============================================================================

#[async_trait::async_trait]
impl Database for MySqlNativeDatabase {
    async fn query(&self, sql: &str) -> Result<QueryResult, CoreError> {
        use mysql_async::prelude::Queryable;
        let is_read_only = is_read_only_sql(sql);
        let mut conn = self.pool.get_conn().await.map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "mysql_native".to_string(),
                operation: "acquire".to_string(),
                source: e.to_string(),
            })
        })?;
        // 换到池里另一条连接时，会话默认 schema 要补上（见 `session_sql`）
        replay_session_sql(&self.session_sql, &mut conn).await?;

        // `USE` 只能走文本协议（1295），且要记成会话状态
        if crate::utils::is_session_schema_statement(sql) {
            return run_session_statement(&self.session_sql, &mut conn, sql).await;
        }

        // B5 / P0.6：不返回结果集的写语句走 `exec_drop`，拿驱动的真实影响行数。
        // 例外：prepared 协议不接受的 DDL（`CREATE TRIGGER / PROCEDURE / …`，报
        // 1295）走文本协议；`affected_rows` 两边同源（OK packet）。
        if !is_read_only && !returns_rows(sql) {
            if crate::utils::mysql_requires_text_protocol(sql) {
                return execute_writing_text(&mut conn, sql).await;
            }
            return execute_writing(&mut conn, sql, mysql_async::Params::Empty).await;
        }

        // 查询级 15s 超时：包「发查询 + 拉完全部行」整段；取连接等待与写语句在超时外，
        // 对齐 `mysql.rs:333-344` 口径。超时后 conn 局部 drop，由池 recycler 自动清理脏连接。
        let (columns, rows) = tokio::time::timeout(MYSQL_NATIVE_QUERY_TIMEOUT, async {
            let mut result = conn
                .query_iter(sql)
                .await
                .map_err(|e| mysql_native_query_error(sql, &e))?;
            let columns: Vec<String> = result
                .columns_ref()
                .iter()
                .map(|c| c.name_str().to_string())
                .collect();
            let rows: Vec<mysql_async::Row> = result
                .collect()
                .await
                .map_err(|e| mysql_native_query_error(sql, &e))?;
            Ok::<(Vec<String>, Vec<mysql_async::Row>), CoreError>((columns, rows))
        })
        .await
        .map_err(|_| mysql_native_timeout_error(sql))??;

        build_query_result(&columns, &rows, is_read_only)
    }

    /// B5c：MySQL 的 `execute_paged` —— 逐行读到 n+1 行就停**解码**。
    ///
    /// 这一刀先说清它省什么、不省什么（否则就是自我表扬）：
    ///
    /// - **省**：不再把整张结果集解码成 `mysql_async::Row` 再转 Arrow。10 万行的表，
    ///   首屏 500 只需 501 个 `Row` 留在内存里。
    /// - **不省服务端扫描**：`QueryResult` 没有 `Drop` impl，连接归还池时
    ///   `Conn::drop_result()`（`mysql_async conn/mod.rs:1328`）会把 socket 上剩下的
    ///   结果**读完再丢**——服务端该发多少还是发多少。
    /// - 所以 `scanned_hint` 报 `None`（契约 §3.4：能拿才拿，拿不到不编）。
    ///   报 `Some(501)` 会让人以为「服务端只算了 501 行」，那是假数字；
    ///   PG 那边敢报 501 是因为 `query_portal` 真让服务端在 501 处挂起，两库不是一回事。
    ///
    /// 想真省 MySQL 侧扫描只能改 SQL（`LIMIT`），而 `SqlRewrite` 在契约里
    /// 明确不作为新增方案（会把 `WITH` / 窗口函数 / `FOR UPDATE` 改坏）。
    ///
    /// `Next{offset}` 的跳过行同样要 `next()` 读出来再丢：MySQL 没有游标，
    /// 省的是「保留」不是「读取」。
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
        use mysql_async::prelude::Queryable;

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
            // MySQL 的 `server_cursor = false`，`Range` 按「跳 lo、取 hi-lo」处理。
            FetchOp::Range { lo, hi } => (hi.saturating_sub(lo), lo),
        };

        // 非只读语句：不为它开逐行通道（写语句的价值是影响行数，在 `query` 的
        // `exec_drop` 分支）。退回默认实现的形状：全取一页。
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

        let mut conn = self.pool.get_conn().await.map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "mysql_native".to_string(),
                operation: "acquire".to_string(),
                source: e.to_string(),
            })
        })?;
        replay_session_sql(&self.session_sql, &mut conn).await?;

        // 取数级 15s 超时（与 `query` 同口径）；超时后 conn 局部 drop，由池清理脏连接。
        let (columns, meta, collected, extra) =
            tokio::time::timeout(MYSQL_NATIVE_QUERY_TIMEOUT, async {
                let mut result = conn
                    .query_iter(sql)
                    .await
                    .map_err(|e| mysql_native_query_error(sql, &e))?;
                let meta: Vec<mysql_async::Column> = result.columns_ref().to_vec();
                let columns: Vec<String> = meta.iter().map(|c| c.name_str().to_string()).collect();

                let mut collected: Vec<mysql_async::Row> = Vec::new();
                let mut seen = 0u64;
                let mut extra = false;
                while let Some(row) = result
                    .next()
                    .await
                    .map_err(|e| mysql_native_query_error(sql, &e))?
                {
                    if seen >= skip {
                        if (collected.len() as u64) < want {
                            collected.push(row);
                        } else {
                            // 第 want+1 行：唯一可靠的「还有更多」判据。
                            extra = true;
                            break;
                        }
                    }
                    seen += 1;
                }
                // 这里 drop `result`：剩余的 socket 数据由池在归还时 `drop_result()` 读完。
                Ok::<
                    (
                        Vec<String>,
                        Vec<mysql_async::Column>,
                        Vec<mysql_async::Row>,
                        bool,
                    ),
                    CoreError,
                >((columns, meta, collected, extra))
            })
            .await
            .map_err(|_| mysql_native_timeout_error(sql))??;

        let applied = Applied {
            // 声明值取能力表（`fetch::declared_limit`），不在驱动里写第二份。
            limit: declared_limit("mysql_native"),
            truncated: extra,
            exhausted: if extra { Exhausted::No } else { Exhausted::Yes },
            scanned_hint: None,
            // 续取 = 重新 `query_iter` + 逐行 drain：服务端全跑，快照逐语句变化。
            consistency: Consistency::Moving,
            // `extra` = 多读一行判到底。
            stop: if extra {
                StopReason::ServerLimit
            } else {
                StopReason::Exhausted
            },
        };

        let page_rows = if collected.is_empty() {
            PageRows::Values(Vec::new())
        } else {
            PageRows::Arrow(vec![mysql_native_rows_to_arrow(
                &columns,
                &collected,
                Some(&meta),
            )?])
        };
        // 类型取列元数据（`Column::column_type`），**不是**从 Arrow 反推：
        // `NEWDECIMAL` 在 Arrow 那边塌成 `Utf8`，下游就再也认不出这是金额了。
        let column_types: Vec<String> = meta.iter().map(mysql_native_column_type_name).collect();
        let _flow = sink.push(Page {
            columns,
            column_types,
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
        use mysql_async::prelude::Queryable;
        let is_read_only = is_read_only_sql(sql);
        let mut conn = self.pool.get_conn().await.map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "mysql_native".to_string(),
                operation: "acquire".to_string(),
                source: e.to_string(),
            })
        })?;
        replay_session_sql(&self.session_sql, &mut conn).await?;
        if crate::utils::is_session_schema_statement(sql) {
            return run_session_statement(&self.session_sql, &mut conn, sql).await;
        }

        let mysql_params = mysql_param_values(&params);

        // B5 / P0.6：带参数的写语句同样给真实影响行数；prepared 不接受的 DDL
        // （`CREATE PROCEDURE` 一类，报 1295）改走文本协议（DDL 不带占位符）。
        if !is_read_only && !returns_rows(sql) {
            if crate::utils::mysql_requires_text_protocol(sql) {
                return execute_writing_text(&mut conn, sql).await;
            }
            return execute_writing(
                &mut conn,
                sql,
                mysql_async::Params::Positional(mysql_params),
            )
            .await;
        }

        let params_ref: Vec<&mysql_async::Value> = mysql_params.iter().collect();

        // 查询级 15s 超时：包「发查询 + 拉完全部行」整段，口径同 `query`。
        let (columns, rows) = tokio::time::timeout(MYSQL_NATIVE_QUERY_TIMEOUT, async {
            let mut result = conn
                .exec_iter(sql, params_ref)
                .await
                .map_err(|e| mysql_native_query_error(sql, &e))?;
            let columns: Vec<String> = result
                .columns_ref()
                .iter()
                .map(|c| c.name_str().to_string())
                .collect();
            let rows: Vec<mysql_async::Row> = result
                .collect()
                .await
                .map_err(|e| mysql_native_query_error(sql, &e))?;
            Ok::<(Vec<String>, Vec<mysql_async::Row>), CoreError>((columns, rows))
        })
        .await
        .map_err(|_| mysql_native_timeout_error(sql))??;

        build_query_result(&columns, &rows, is_read_only)
    }

    async fn query_with_cancel(
        &self,
        sql: &str,
        cancel_token: tokio_util::sync::CancellationToken,
    ) -> Result<QueryResult, CoreError> {
        let sql_owned = sql.to_string();
        let sql_for_cancel = sql.to_string();
        let is_read_only = is_read_only_sql(&sql_owned);
        let session = self.session_sql.clone();

        if cancel_token.is_cancelled() {
            return Err(cancelled_query_error(sql_for_cancel));
        }

        use mysql_async::prelude::Queryable;
        // 取连接 + 登记线程 id 必须在 `select!` **外面**：取消分支胜出时，另一个分支的
        // future 会先被 drop，future 里的局部变量与 Drop 守卫一起清空 —— 放在里面的话，
        // 取消分支读到的永远是 `None`（真机测试里表现为「3s 后语句还在服务端跑」）。
        let mut conn = self.pool.get_conn().await.map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "mysql_native".to_string(),
                operation: "acquire".to_string(),
                source: e.to_string(),
            })
        })?;
        replay_session_sql(&session, &mut conn).await?;

        let thread_slot = new_thread_slot();
        let slot_for_cancel = Arc::clone(&thread_slot);
        let thread_id = match conn.query_first::<u64, _>("SELECT CONNECTION_ID()").await {
            Ok(Some(id)) => Some(id),
            Ok(None) => None,
            Err(e) => {
                // 拿不到 id 只让取消退化为「放弃等待」，不打断查询本身；但必须留痕
                tracing::warn!("MySQL 取消：取 CONNECTION_ID() 失败，取消将退化为放弃等待：{e}");
                None
            }
        };
        // 守卫绑在函数作用域（不是 future 里）：它到 `select!` 结束才 drop，
        // 保证取消分支执行时仍能读到「要杀哪条线程」。
        let _active = thread_id.map(|id| register_active_thread(&thread_slot, id));
        let kill_opts = self.kill_opts.clone();

        tokio::select! {
            result = async move {

                if crate::utils::is_session_schema_statement(&sql_owned) {
                    return run_session_statement(&session, &mut conn, &sql_owned).await;
                }

                // B5 / P0.6：不返回结果集的写语句走 `exec_drop`，拿驱动的真实影响行数；
                // prepared 不接受的 DDL（1295）改走文本协议。
                if !is_read_only && !returns_rows(&sql_owned) {
                    if crate::utils::mysql_requires_text_protocol(&sql_owned) {
                        return execute_writing_text(&mut conn, &sql_owned).await;
                    }
                    return execute_writing(&mut conn, &sql_owned, mysql_async::Params::Empty)
                        .await;
                }

                let mut query_result = conn.query_iter(&sql_owned).await.map_err(|e| {
                    mysql_native_query_error(&sql_owned, &e)
                })?;

                let columns: Vec<String> = query_result
                    .columns_ref()
                    .iter()
                    .map(|c| c.name_str().to_string())
                    .collect();

                let rows: Vec<mysql_async::Row> = query_result.collect().await.map_err(|e| {
                    mysql_native_query_error(&sql_owned, &e)
                })?;

                build_query_result(&columns, &rows, is_read_only)
            } => result,
            _ = cancel_token.cancelled() => {
                // A3：真取消。取本次查询跑在哪条线程上，另开连接 `KILL QUERY`。
                // 登记槽是本次调用独占的，不会被并发查询覆盖。
                let thread_id = *lock_slot(&slot_for_cancel);
                if let Some(id) = thread_id {
                    kill_mysql_thread(&kill_opts, id).await;
                }
                Err(cancelled_query_error(sql_for_cancel))
            }
            // 查询级 15s 超时兜底：与取消分支并列竞争，先到先胜出；查询完成后 sleep 被 drop，
            // 无副作用。超时错误与 `Query cancelled` 分属两类，不混类。
            _ = tokio::time::sleep(MYSQL_NATIVE_QUERY_TIMEOUT) => {
                Err(mysql_native_timeout_error(&sql_for_cancel))
            }
        }
    }

    async fn begin_transaction(&self) -> Result<Box<dyn Transaction>, CoreError> {
        use mysql_async::prelude::Queryable;
        let mut conn = self.pool.get_conn().await.map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "mysql_native".to_string(),
                operation: "acquire".to_string(),
                source: e.to_string(),
            })
        })?;
        // 事务连接同样要带上会话默认 schema（引擎在事务内发的上下文语句由
        // `MySqlTransaction::query` 执行；这里补的是「开事务前就绑好的那个」）。
        replay_session_sql(&self.session_sql, &mut conn).await?;
        conn.query_drop("START TRANSACTION").await.map_err(|e| {
            CoreError::database(DatabaseError::Driver {
                db_type: "mysql_native".to_string(),
                operation: "begin_transaction".to_string(),
                source: e.to_string(),
            })
        })?;

        Ok(Box::new(MySqlNativeTransaction {
            conn: Mutex::new(Some(conn)),
            session_sql: self.session_sql.clone(),
        }))
    }

    fn meta(&self) -> DataSourceMeta {
        DataSourceMeta {
            server_version: self.server_version.clone(),
            ..DataSourceMeta::mysql_native()
        }
    }

    async fn ping(&self) -> Result<(), CoreError> {
        use mysql_async::prelude::Queryable;
        let mut conn = self.pool.get_conn().await.map_err(|e| {
            CoreError::connection(ConnectionError::Other {
                conn_id: "mysql_native".to_string(),
                reason: format!("Ping failed: {}", e),
            })
        })?;
        conn.ping().await.map_err(|e| {
            CoreError::connection(ConnectionError::Other {
                conn_id: "mysql_native".to_string(),
                reason: format!("Ping failed: {}", e),
            })
        })
    }

    async fn pool_status(&self) -> Option<PoolStatus> {
        // A4：`mysql_async::Pool::metrics()` 就是事实来源。
        // 旧实现写死 `size = max_connections(10) / idle = 0 / active = 0`——
        // 那不是「池的状态」，那是「配置的愿望」。
        //
        // 注意：**不要**用 `metrics.connection_count` 当 size。它背后是
        // `exchange.exist`，把「正在创建」和「正在回收」的槽位也计入，而连接归还
        // 是由 recycler 异步完成的。实测：刚跑完一条 `SELECT 1` 时它会给出
        // `connection_count = 2 / in_pool = 1 / in_use = 0` —— 账当场就对不上
        // （2 ≠ 1 + 0），报出去就是新的谎话。
        // 池真正持有的连接 = 在池的 + 被借出去的，这个口径任何时刻都自洽。
        let metrics = self.pool.metrics();
        let idle = metrics
            .connections_in_pool
            .load(std::sync::atomic::Ordering::Relaxed);
        let active = metrics
            .connections_in_use
            .load(std::sync::atomic::Ordering::Relaxed);
        let waiting = metrics
            .active_wait_requests
            .load(std::sync::atomic::Ordering::Relaxed);
        Some(PoolStatus {
            size: idle + active,
            idle,
            active,
            waiting,
            max_connections: self.max_connections,
            min_connections: self.min_connections,
        })
    }

    /// 列举约束 —— **与 `mysql`（sqlx）共用同一份 SQL**（`utils::MY_LIST_CONSTRAINTS_SQL`）。
    ///
    /// 本方法此前没实现 → 落到 trait 默认空实现 → 属性面板的「约束」分区对官方 MySQL
    /// 驱动同样恒为空。
    async fn list_constraints(
        &self,
        catalog: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<Vec<ConstraintDetail>, CoreError> {
        // MySQL 无 schema 层：`schema` 缺省时就是 catalog（database）。此前用
        // `unwrap_or_default()`，调用方传 `Some("")` 或 `None` 都得到空串 →
        // `TABLE_SCHEMA = ''` 静默 0 行（属性面板「约束 (0)」，真机已复现）。
        let schema = schema.filter(|s| !s.is_empty()).unwrap_or(catalog);
        let sql = MY_LIST_CONSTRAINTS_SQL;
        let result = self
            .query_with_params(
                sql,
                vec![
                    Value::Text(schema.to_string()),
                    Value::Text(table.to_string()),
                ],
            )
            .await?;

        let mut out: Vec<ConstraintDetail> = Vec::new();
        let batch = match &result.payload {
            shared::models::QueryPayload::Batches(batches) if !batches.is_empty() => &batches[0],
            // 行式载荷（或空批）没有可读批：没有外键细节可解析
            _ => return Ok(out),
        };
        let col = |name: &str| {
            batch
                .column_by_name(name)
                .and_then(|c| c.as_any().downcast_ref::<arrow::array::StringArray>())
        };
        let (
            Some(cname),
            Some(ctype),
            Some(cols),
            Some(ref_table),
            Some(ref_cols),
            Some(upd),
            Some(del),
        ) = (
            col("cname"),
            col("ctype"),
            col("cols"),
            col("ref_table"),
            col("ref_cols"),
            col("upd"),
            col("del"),
        )
        else {
            return Ok(out);
        };

        let split = |text: &str| -> Vec<String> {
            text.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        };

        for row in 0..batch.num_rows() {
            let ref_table = ref_table.value(row);
            out.push(ConstraintDetail {
                name: cname.value(row).to_string(),
                table_name: table.to_string(),
                constraint_type: ctype.value(row).to_string(),
                column_names: split(cols.value(row)),
                referenced_table: (!ref_table.is_empty()).then(|| ref_table.to_string()),
                referenced_columns: split(ref_cols.value(row)),
                update_rule: (!upd.value(row).is_empty()).then(|| upd.value(row).to_string()),
                delete_rule: (!del.value(row).is_empty()).then(|| del.value(row).to_string()),
            });
        }
        Ok(out)
    }

    /// 源版 DDL：`SHOW CREATE TABLE`（对视图也有效 —— 返回的列名是 `Create View`）。
    async fn get_table_ddl(
        &self,
        catalog: &str,
        _schema: Option<&str>,
        table: &str,
    ) -> Result<Option<String>, CoreError> {
        use crate::utils::quote_identifier;
        let sql = format!(
            "SHOW CREATE TABLE {}.{}",
            quote_identifier(catalog, '`'),
            quote_identifier(table, '`')
        );
        let result = self.query(&sql).await?;
        Ok(crate::utils::create_statement(&result))
    }

    fn as_metadata_browser(&self) -> Option<&dyn MetadataBrowser> {
        Some(self)
    }

    async fn list_catalogs(&self) -> Result<Vec<String>, CoreError> {
        self.get_catalogs()
            .await
            .map(|nodes| nodes.into_iter().map(|n| n.name).collect())
    }

    async fn list_tables(
        &self,
        catalog: &str,
        _schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        // MySQL 的 database 即 schema（见 `has_schema_level`）。
        self.get_tables(catalog, catalog).await
    }

    async fn list_columns(
        &self,
        catalog: &str,
        _schema: Option<&str>,
        table: &str,
    ) -> Result<Vec<ColumnDetail>, CoreError> {
        let detail = self.get_table_detail(catalog, catalog, table).await?;
        Ok(detail.columns)
    }

    /// 表的汇总事实：行数估计 + 索引个数（属性面板与导航行尾徽标消费）。
    ///
    /// `information_schema.TABLES.TABLE_ROWS` 对 InnoDB 是**估算**（可能为 0，或
    /// 与真实行数相差一个数量级），所以只当估计用，不承诺精确；MyISAM 则精确。
    /// 取不到（NULL / 行不存在）就回 `None`——上层回退到自己的计数，不把未知当 0。
    async fn table_facts(
        &self,
        catalog: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<Option<crate::TableFacts>, CoreError> {
        let schema = schema.unwrap_or(catalog);
        let sql = "\
            SELECT t.TABLE_ROWS, \
                   (SELECT COUNT(DISTINCT s.INDEX_NAME) \
                      FROM INFORMATION_SCHEMA.STATISTICS s \
                     WHERE s.TABLE_SCHEMA = t.TABLE_SCHEMA \
                       AND s.TABLE_NAME = t.TABLE_NAME) \
              FROM INFORMATION_SCHEMA.TABLES t \
             WHERE t.TABLE_SCHEMA = ? AND t.TABLE_NAME = ?";
        let result = self
            .query_with_params(
                sql,
                vec![
                    Value::Text(schema.to_string()),
                    Value::Text(table.to_string()),
                ],
            )
            .await?;

        let rows = crate::utils::batch_to_string_rows(&result);
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        // 空串 = 该列为 NULL（C8 真值贯穿），`parse` 失败自然落成 `None`。
        Ok(Some(crate::TableFacts {
            index_count: row[1].parse::<u32>().ok(),
            row_count: row[0].parse::<u64>().ok(),
        }))
    }

    /// 列举索引 —— 导航树的「索引」分区与属性面板**共用这一条**。
    ///
    /// 此前本方法未覆写：`get_indexes` 虽然写了实现，但它内部调的正是
    /// `self.list_indexes(...)`，落到 trait 默认空实现 → MySQL 的索引在导航与
    /// 属性面板**两处都恒为空白**。这里按 `INFORMATION_SCHEMA.STATISTICS`
    /// 逐列一行、按索引名聚合（列顺序即 `SEQ_IN_INDEX`）。
    async fn list_indexes(
        &self,
        catalog: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<Vec<IndexDetail>, CoreError> {
        let schema = schema.unwrap_or(catalog);
        let sql = "\
            SELECT INDEX_NAME, COLUMN_NAME, NON_UNIQUE, INDEX_TYPE \
              FROM INFORMATION_SCHEMA.STATISTICS \
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
             ORDER BY INDEX_NAME, SEQ_IN_INDEX";
        let result = self
            .query_with_params(
                sql,
                vec![
                    Value::Text(schema.to_string()),
                    Value::Text(table.to_string()),
                ],
            )
            .await?;

        let mut out: Vec<IndexDetail> = Vec::new();
        for row in crate::utils::batch_to_string_rows(&result) {
            let name = row[0].clone();
            let column = row[1].clone();
            match out.last_mut() {
                Some(last) if last.name == name => last.column_names.push(column),
                _ => out.push(IndexDetail {
                    name: name.clone(),
                    table_name: table.to_string(),
                    column_names: vec![column],
                    is_unique: row[2] == "0",
                    is_primary: name == "PRIMARY",
                    index_type: (!row[3].is_empty()).then(|| row[3].clone()),
                    comment: None,
                }),
            }
        }
        Ok(out)
    }

    async fn list_procedures(
        &self,
        catalog: &str,
        _schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        let sql = "\
            SELECT ROUTINE_NAME FROM INFORMATION_SCHEMA.ROUTINES \
             WHERE ROUTINE_SCHEMA = ? AND ROUTINE_TYPE = 'PROCEDURE' \
             ORDER BY ROUTINE_NAME";
        let result = self
            .query_with_params(sql, vec![Value::Text(catalog.to_string())])
            .await?;
        Ok(rows_to_node_info(&result, SchemaObjectKind::Procedure))
    }

    async fn list_functions(
        &self,
        catalog: &str,
        _schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        let sql = "\
            SELECT ROUTINE_NAME FROM INFORMATION_SCHEMA.ROUTINES \
             WHERE ROUTINE_SCHEMA = ? AND ROUTINE_TYPE = 'FUNCTION' \
             ORDER BY ROUTINE_NAME";
        let result = self
            .query_with_params(sql, vec![Value::Text(catalog.to_string())])
            .await?;
        Ok(rows_to_node_info(&result, SchemaObjectKind::Function))
    }

    /// 列举触发器 —— `supports_triggers` 默认 `true` 的实现面。
    ///
    /// 此前只声明了能力位、没有实现 → 导航「触发器」分区显示出来却**永远空**。
    /// `INFORMATION_SCHEMA.TRIGGERS` 一表一名；`EVENT_OBJECT_TABLE` 是所属表，
    /// 填进 `NodeInfo::parent_name`（NodeInfo 对该字段的唯一约定用途）。
    async fn list_triggers(
        &self,
        catalog: &str,
        _schema: Option<&str>,
    ) -> Result<Vec<NodeInfo>, CoreError> {
        let sql = "\
            SELECT TRIGGER_NAME, EVENT_OBJECT_TABLE FROM INFORMATION_SCHEMA.TRIGGERS \
             WHERE TRIGGER_SCHEMA = ? \
             ORDER BY TRIGGER_NAME";
        let result = self
            .query_with_params(sql, vec![Value::Text(catalog.to_string())])
            .await?;

        Ok(crate::utils::batch_to_string_rows(&result)
            .into_iter()
            .map(|row| {
                let mut node = NodeInfo::new(row[0].clone(), SchemaObjectKind::Trigger);
                node.parent_name = Some(row[1].clone());
                node
            })
            .collect())
    }

    async fn get_routine_source(
        &self,
        catalog: &str,
        _schema: Option<&str>,
        name: &str,
        kind: SchemaObjectKind,
    ) -> Result<Option<String>, CoreError> {
        let stmt_type = match kind {
            SchemaObjectKind::Procedure => "PROCEDURE",
            SchemaObjectKind::Function => "FUNCTION",
            _ => return Ok(None),
        };
        let esc_catalog = catalog.replace('`', "``");
        let esc_name = name.replace('`', "``");
        let sql = format!("SHOW CREATE {} `{}`.`{}`", stmt_type, esc_catalog, esc_name);
        let result = self.query(&sql).await?;
        Ok(crate::utils::create_statement(&result))
    }
}

// ============================================================================
// Transaction 实现
// ============================================================================

/// MySQL 原生事务句柄
///
/// 封装 `mysql_async::Conn` 并保持事务状态。
/// Drop 时连接归还池（mysql_async 会自动回滚未提交的事务）。
pub struct MySqlNativeTransaction {
    conn: Mutex<Option<mysql_async::Conn>>,
    /// 与所属连接共享的会话状态：事务内发的 `USE` 也要记下（提交后主连接继续沿用）
    session_sql: Arc<Mutex<Option<String>>>,
}

#[async_trait::async_trait]
impl Transaction for MySqlNativeTransaction {
    async fn query(&mut self, sql: &str) -> Result<QueryResult, CoreError> {
        use mysql_async::prelude::Queryable;
        let mut guard = self.conn.lock().await;
        if let Some(ref mut conn) = *guard {
            let is_read_only = is_read_only_sql(sql);

            // 事务内的 `USE` 同样只能走文本协议（1295），并同步记进会话状态
            if crate::utils::is_session_schema_statement(sql) {
                return run_session_statement(&self.session_sql, conn, sql).await;
            }

            // B5 / P0.6：事务内的写语句同样要真实影响行数；prepared 不接受的
            // DDL（`CREATE TRIGGER / PROCEDURE`，报 1295）改走文本协议。
            if !is_read_only && !returns_rows(sql) {
                if crate::utils::mysql_requires_text_protocol(sql) {
                    return execute_writing_text(conn, sql).await;
                }
                return execute_writing(conn, sql, mysql_async::Params::Empty).await;
            }

            let mut result = conn
                .query_iter(sql)
                .await
                .map_err(|e| mysql_native_query_error(sql, &e))?;

            let columns: Vec<String> = result
                .columns_ref()
                .iter()
                .map(|c| c.name_str().to_string())
                .collect();

            let rows: Vec<mysql_async::Row> = result
                .collect()
                .await
                .map_err(|e| mysql_native_query_error(sql, &e))?;

            build_query_result(&columns, &rows, is_read_only)
        } else {
            Err(CoreError::database(DatabaseError::Driver {
                db_type: "mysql_native".to_string(),
                operation: "query".to_string(),
                source: "Transaction already closed".to_string(),
            }))
        }
    }

    /// 带参数的语句（K8a）：写回事务里值走绑定通道，不进文本
    ///
    /// 与事务外 `Database::query_with_params` 同一套落法：写语句 `exec_drop` 拿真实
    /// 影响行数、查询 `exec_iter` 拿结果集；`USE` / `SET` 这类会话语句不可能带占位符，
    /// 按原路径（文本协议）处理，与 `query` 保持一致。
    async fn query_with_params(
        &mut self,
        sql: &str,
        params: Vec<Value>,
    ) -> Result<QueryResult, CoreError> {
        use mysql_async::prelude::Queryable;
        let mut guard = self.conn.lock().await;
        let Some(conn) = guard.as_mut() else {
            return Err(CoreError::database(DatabaseError::Driver {
                db_type: "mysql_native".to_string(),
                operation: "query_with_params".to_string(),
                source: "Transaction already closed".to_string(),
            }));
        };

        let is_read_only = is_read_only_sql(sql);

        if crate::utils::is_session_schema_statement(sql) {
            return run_session_statement(&self.session_sql, conn, sql).await;
        }

        let mysql_params = mysql_param_values(&params);

        if !is_read_only && !returns_rows(sql) {
            if crate::utils::mysql_requires_text_protocol(sql) {
                return execute_writing_text(conn, sql).await;
            }
            return execute_writing(conn, sql, mysql_async::Params::Positional(mysql_params)).await;
        }

        let params_ref: Vec<&mysql_async::Value> = mysql_params.iter().collect();
        let mut result = conn
            .exec_iter(sql, params_ref)
            .await
            .map_err(|e| mysql_native_query_error(sql, &e))?;

        let columns: Vec<String> = result
            .columns_ref()
            .iter()
            .map(|c| c.name_str().to_string())
            .collect();

        let rows: Vec<mysql_async::Row> = result
            .collect()
            .await
            .map_err(|e| mysql_native_query_error(sql, &e))?;

        build_query_result(&columns, &rows, is_read_only)
    }

    async fn commit(&mut self) -> Result<(), CoreError> {
        use mysql_async::prelude::Queryable;
        let mut guard = self.conn.lock().await;
        if let Some(ref mut conn) = *guard {
            conn.query_drop("COMMIT").await.map_err(|e| {
                CoreError::database(DatabaseError::Driver {
                    db_type: "mysql_native".to_string(),
                    operation: "commit".to_string(),
                    source: e.to_string(),
                })
            })?;
        }
        // Return conn to pool by dropping
        *guard = None;
        Ok(())
    }

    async fn rollback(&mut self) -> Result<(), CoreError> {
        use mysql_async::prelude::Queryable;
        let mut guard = self.conn.lock().await;
        if let Some(ref mut conn) = *guard
            && let Err(e) = conn.query_drop("ROLLBACK").await
        {
            tracing::warn!("MySQL native transaction rollback error: {}", e);
        }
        *guard = None;
        Ok(())
    }
}

// ============================================================================
// MetadataBrowser trait 实现
// ============================================================================

#[async_trait::async_trait]
impl MetadataBrowser for MySqlNativeDatabase {
    fn has_schema_level(&self) -> bool {
        false
    }

    // S5-A① 能力位：与 sqlx 版同（MySQL 无序列概念；存储过程 / 函数与触发器支持）。
    fn supports_sequences(&self) -> bool {
        false
    }

    async fn get_catalogs(&self) -> Result<Vec<NodeInfo>, CoreError> {
        let result = self
            .query("SELECT schema_name FROM information_schema.schemata ORDER BY schema_name")
            .await?;
        Ok(rows_to_node_info(&result, SchemaObjectKind::Catalog))
    }

    async fn get_schemas(&self, _catalog: &str) -> Result<Vec<NodeInfo>, CoreError> {
        // MySQL 的 database 即 schema，无独立 Schema 层（见 `has_schema_level`）。
        Ok(vec![])
    }

    async fn get_tables(&self, catalog: &str, _schema: &str) -> Result<Vec<NodeInfo>, CoreError> {
        use arrow::array::StringArray;
        let sql = "SELECT table_name, table_type FROM information_schema.tables WHERE table_schema = ? ORDER BY table_name";
        let result = self
            .query_with_params(sql, vec![Value::Text(catalog.to_string())])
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
                        nodes.push(NodeInfo::new(name_arr.value(row_idx).to_string(), kind));
                    }
                }
            }
        }
        Ok(nodes)
    }

    async fn get_table_detail(
        &self,
        catalog: &str,
        _schema: &str,
        table: &str,
    ) -> Result<NodeDetail, CoreError> {
        let sql = crate::utils::MY_TABLE_DETAIL_SQL;
        let result = self
            .query_with_params(
                sql,
                vec![
                    Value::Text(catalog.to_string()),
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
        // MySQL 没有 schema 层，`MetadataBrowser` 的 `schema` 参数在这里没有意义：
        // 唯一真相是 `catalog`（database）。此前传 `Some(schema)`，属性面板给的
        // `schema=""` → `TABLE_SCHEMA=''` → 「索引 (0)」（真机已复现，见
        // `crates/database/tests/mysql_property_panel.rs`）。
        // `schema` 同上：MySQL 只有 database 层，这里的 `schema` 参数不参与查询条件
        let _ = schema;
        self.list_indexes(catalog, None, table).await
    }

    async fn get_constraints(
        &self,
        catalog: &str,
        schema: &str,
        table: &str,
    ) -> Result<Vec<ConstraintDetail>, CoreError> {
        let _ = schema;
        self.list_constraints(catalog, None, table).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;

    const MYSQL_URL: &str = "mysql://root:root@localhost:3306/";

    /// 真机用例的唯一入口：`RDS_TEST_MYSQL_URL` 优先，缺省回落到 [`MYSQL_URL`]。
    ///
    /// 此前模块里两套口径并存（新用例读 env、旧用例直接吃常量），`--ignored` 一次跑
    /// 整个模块时旧用例必红在「localhost 没有 MySQL」——那不是驱动坏了，是入口不统一。
    fn mysql_test_url() -> String {
        std::env::var("RDS_TEST_MYSQL_URL").unwrap_or_else(|_| MYSQL_URL.to_string())
    }

    /// sqlx 词汇的 SSL 参数必须剥掉：`mysql_async` 遇到未知键直接报错（真机实证：
    /// 连接对话框按 `mysql` 拼了 `ssl-mode`，内核把 `mysql` 解析到本驱动后连不上）。
    #[test]
    fn sqlx_ssl_params_are_stripped_before_parsing() {
        let cleaned =
            strip_sqlx_ssl_params("mysql://h:3306/db?ssl-mode=REQUIRED&ssl-ca=/ca.pem&sslmode=x")
                .expect("应剥掉 sqlx 专属参数");
        assert_eq!(cleaned, "mysql://h:3306/db?sslmode=x");
        assert_eq!(
            strip_sqlx_ssl_params("mysql://h:3306/db?ssl-mode=DISABLED").as_deref(),
            Some("mysql://h:3306/db"),
            "只剥不认识的键，其余原样保留"
        );
        assert!(
            strip_sqlx_ssl_params("mysql://h:3306/db?require_ssl=true").is_none(),
            "本驱动自己的词汇不该被动"
        );
        assert!(strip_sqlx_ssl_params("mysql://h:3306/db").is_none());
    }

    /// TLS 请求 → `SslOpts`（纯函数，无需真机）：CA 落到 root_certs，
    /// PKCS#12 落到 client_identity，PEM 两件套（native-tls 后端不支持）**报错不静默丢弃**。
    #[test]
    fn tls_request_becomes_ssl_opts() {
        use connection::config::{SslConfig, TlsRequest};
        use connection::url_params::SslMode;

        let req = TlsRequest::new(
            SslMode::VerifyCa,
            SslConfig {
                verify_server_cert: true,
                ca_cert_path: Some("D:/certs/ca.pem".to_string()),
                client_cert_path: Some("D:/certs/client.p12".to_string()),
                client_key_path: None,
                ..Default::default()
            },
        );
        let opts = mysql_async_ssl_opts(&req, None).expect("CA + PKCS#12 应可构造");
        // `PathOrBuf` 未在 crate 根导出（不可命名），但方法可调用
        assert_eq!(opts.root_certs().len(), 1);
        assert!(opts.client_identity().is_some());

        // 不带任何 TLS 请求 → 只用 URL 上的三个布尔
        let plain = TlsRequest::new(SslMode::Disable, SslConfig::default());
        let opts = mysql_async_ssl_opts(&plain, None).expect("空请求也可构造");
        assert_eq!(opts.root_certs().len(), 0);
        assert!(opts.client_identity().is_none());

        // PEM 证书 + 私钥：native-tls 后端无法表达 → 可见错误（引导用 sqlx 驱动）
        let pem = TlsRequest::new(
            SslMode::Require,
            SslConfig {
                verify_server_cert: false,
                client_cert_path: Some("D:/certs/client.pem".to_string()),
                client_key_path: Some("D:/certs/client.key".to_string()),
                ..Default::default()
            },
        );
        let err = mysql_async_ssl_opts(&pem, None).expect_err("PEM 两件套应报错");
        assert!(err.to_string().contains("PKCS#12"), "{err}");

        // 只有私钥没有证书：同样报错
        let key_only = TlsRequest::new(
            SslMode::Require,
            SslConfig {
                verify_server_cert: false,
                client_key_path: Some("D:/certs/client.key".to_string()),
                ..Default::default()
            },
        );
        assert!(mysql_async_ssl_opts(&key_only, None).is_err());
    }

    #[tokio::test]
    #[ignore = "需要运行中的 MySQL 服务"]
    async fn test_connect() {
        let db = MySqlNativeDatabase::new(&mysql_test_url()).await;
        assert!(db.is_ok(), "Failed to connect to MySQL: {:?}", db.err());
    }

    #[tokio::test]
    #[ignore = "需要运行中的 MySQL 服务"]
    async fn test_query_select_one() -> Result<(), CoreError> {
        let db = MySqlNativeDatabase::new(&mysql_test_url()).await?;
        let result = db.query("SELECT 1 AS val").await?;
        assert_eq!(result.columns, vec!["val"]);
        Ok(())
    }

    #[tokio::test]
    #[ignore = "需要运行中的 MySQL 服务"]
    async fn test_meta() -> Result<(), CoreError> {
        let db = MySqlNativeDatabase::new(&mysql_test_url()).await?;
        let meta = db.meta();
        assert!(meta.supports_transaction);
        Ok(())
    }

    /// 导航（`list_indexes`）与属性面板（`get_indexes`）**同源**：一条 SQL 聚合出
    /// 主键与二级索引，列顺序按 `SEQ_IN_INDEX`。此前 `list_indexes` 落到默认空实现，
    /// 两处都恒为空白。
    #[tokio::test]
    #[ignore = "需要运行中的 MySQL 服务（RDS_TEST_MYSQL_URL，缺省 localhost:3306）"]
    async fn list_indexes_reads_the_real_catalog() -> Result<(), CoreError> {
        use crate::MetadataBrowser as _;

        let url = mysql_test_url();
        let db = MySqlNativeDatabase::new(&url).await?;

        db.query("DROP DATABASE IF EXISTS rds_meta_probe").await?;
        db.query("CREATE DATABASE rds_meta_probe").await?;
        db.query(
            "CREATE TABLE rds_meta_probe.t (\
                 a INT NOT NULL, b VARCHAR(8), c INT, \
                 PRIMARY KEY (a), INDEX idx_bc (b, c))",
        )
        .await?;

        let via_nav = db.list_indexes("rds_meta_probe", None, "t").await?;
        assert_eq!(via_nav.len(), 2, "主键 + 二级索引：{via_nav:?}");

        let primary = via_nav
            .iter()
            .find(|i| i.name == "PRIMARY")
            .expect("主键索引");
        assert!(primary.is_unique, "主键必须唯一");
        assert!(primary.is_primary, "PRIMARY 必须标成主键");
        assert_eq!(primary.column_names, vec!["a"]);

        let secondary = via_nav
            .iter()
            .find(|i| i.name == "idx_bc")
            .expect("二级索引");
        assert!(!secondary.is_unique, "普通 INDEX 不是唯一索引");
        assert_eq!(
            secondary.column_names,
            vec!["b", "c"],
            "按 SEQ_IN_INDEX 排序"
        );

        let via_panel = db
            .get_indexes("rds_meta_probe", "rds_meta_probe", "t")
            .await?;
        assert_eq!(
            via_nav.len(),
            via_panel.len(),
            "导航与属性面板必须同源（此前导航恒空）"
        );

        db.query("DROP DATABASE rds_meta_probe").await?;
        Ok(())
    }

    /// 触发器：能力位（`supports_triggers` 默认 true）+ 实现必须一致 —— 此前只有
    /// bit、没有 SQL，导航「触发器」分区显示了却恒空。
    #[tokio::test]
    #[ignore = "需要运行中的 MySQL 服务（RDS_TEST_MYSQL_URL，缺省 localhost:3306）"]
    async fn list_triggers_reads_information_schema() -> Result<(), CoreError> {
        let url = mysql_test_url();
        let db = MySqlNativeDatabase::new(&url).await?;

        db.query("DROP DATABASE IF EXISTS rds_trg_probe").await?;
        db.query("CREATE DATABASE rds_trg_probe").await?;
        db.query("CREATE TABLE rds_trg_probe.t (a INT)").await?;
        // `CREATE TRIGGER` 不能走 prepared 协议（MySQL 8 报 1295）。写路径现在
        // 已按语句类别切文本协议（`utils::mysql_requires_text_protocol`，见
        // `create_procedure_goes_through_text_protocol`）；本用例仍用旁路连接，
        // 目的是让「内省面」与「写路径」互不牵连。
        {
            use mysql_async::prelude::Queryable;
            let opts = mysql_async::Opts::from_url(&url).map_err(|e| {
                CoreError::database(DatabaseError::query("trg_opts", e.to_string()))
            })?;
            let mut conn = mysql_async::Conn::new(opts).await.map_err(|e| {
                CoreError::database(DatabaseError::query("trg_conn", e.to_string()))
            })?;
            conn.query_drop(
                "CREATE TRIGGER rds_trg_probe.tr_probe AFTER INSERT ON rds_trg_probe.t \
                 FOR EACH ROW SET @probe = 1",
            )
            .await
            .map_err(|e| CoreError::database(DatabaseError::query("trg_create", e.to_string())))?;
            conn.disconnect().await.ok();
        }

        let triggers = db.list_triggers("rds_trg_probe", None).await?;
        assert_eq!(triggers.len(), 1, "{triggers:?}");
        assert_eq!(triggers[0].name, "tr_probe");
        assert_eq!(triggers[0].kind, SchemaObjectKind::Trigger);
        assert_eq!(
            triggers[0].parent_name.as_deref(),
            Some("t"),
            "触发器的所属表要带出去（EVENT_OBJECT_TABLE）"
        );

        db.query("DROP DATABASE rds_trg_probe").await?;
        Ok(())
    }

    /// `CREATE PROCEDURE / TRIGGER` 这类 DDL 在 prepared 协议下报 `ERROR 1295`。
    /// 驱动的写路径必须按语句类别切到文本协议，否则用户建个存储过程就失败。
    ///
    /// 这里直接走**驱动**的 `query`（不是旁路连接）：能建成即证明 gate 生效；
    /// 若 gate 被拿掉，MySQL 会回 1295，用例变红。
    #[tokio::test]
    #[ignore = "需要运行中的 MySQL 服务（RDS_TEST_MYSQL_URL，缺省 localhost:3306）"]
    async fn create_procedure_goes_through_text_protocol() -> Result<(), CoreError> {
        let url = mysql_test_url();
        let db = MySqlNativeDatabase::new(&url).await?;

        db.query("DROP DATABASE IF EXISTS rds_ddl_probe").await?;
        db.query("CREATE DATABASE rds_ddl_probe").await?;
        db.query("CREATE PROCEDURE rds_ddl_probe.p_probe() SELECT 1")
            .await?;

        let routines = db.list_procedures("rds_ddl_probe", None).await?;
        assert!(
            routines.iter().any(|p| p.name == "p_probe"),
            "存储过程要能从真实目录读到：{routines:?}"
        );

        db.query("DROP PROCEDURE rds_ddl_probe.p_probe").await?;
        db.query("DROP DATABASE rds_ddl_probe").await?;
        Ok(())
    }

    /// 属性面板要的「行数 + 索引个数」此前恒空（`table_facts` 未覆写 → 默认 `None`）。
    /// 这里用 MyISAM 表验证：它的 `TABLE_ROWS` 是**精确**的（InnoDB 是估算，
    /// 不能用来断言具体数字）。同时钉住「查不到就 `None`」，别把未知当 0。
    #[tokio::test]
    #[ignore = "需要运行中的 MySQL 服务（RDS_TEST_MYSQL_URL，缺省 localhost:3306）"]
    async fn table_facts_reads_the_real_catalog() -> Result<(), CoreError> {
        let url = mysql_test_url();
        let db = MySqlNativeDatabase::new(&url).await?;

        db.query("DROP DATABASE IF EXISTS rds_facts_probe").await?;
        db.query("CREATE DATABASE rds_facts_probe").await?;
        db.query("CREATE TABLE rds_facts_probe.t (a INT, b INT, KEY i_a (a)) ENGINE=MyISAM")
            .await?;
        db.query("INSERT INTO rds_facts_probe.t VALUES (1,2),(3,4),(5,6)")
            .await?;

        let facts = db
            .table_facts("rds_facts_probe", None, "t")
            .await?
            .expect("存在的表必须给出事实");
        assert_eq!(facts.row_count, Some(3), "MyISAM 的 TABLE_ROWS 是精确值");
        assert_eq!(facts.index_count, Some(1), "一个二级索引，主键不单列");

        // 表不存在 → None（不是 0）
        assert!(
            db.table_facts("rds_facts_probe", None, "nope")
                .await?
                .is_none(),
            "查不到的表不能编一个 0 出来"
        );

        db.query("DROP DATABASE rds_facts_probe").await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "需要运行中的 MySQL 服务"]
    async fn test_is_read_only_flag() -> Result<(), CoreError> {
        let db = MySqlNativeDatabase::new(&mysql_test_url()).await?;
        let result = db.query("SELECT 1").await?;
        assert_eq!(result.is_read_only, Some(true));
        Ok(())
    }

    /// C4b：隧道改写拨号地址后，`mysql_async` 的域名校验必须认证书上的名字。
    ///
    /// 判据只看 `tls_hostname_override`：那是 `mysql_async` 唯一的覆盖点
    /// （`opts/mod.rs:303-313` 明说用于"隧道里 host 与证书不一致"的场景）。
    /// 不传覆盖时必须保持 None —— 直连行为不能被动到。
    #[test]
    fn ssl_opts_honour_the_server_name_override() {
        use connection::config::{SslConfig, TlsRequest};
        use connection::url_params::SslMode;

        let req = TlsRequest::new(
            SslMode::VerifyFull,
            SslConfig {
                verify_server_cert: true,
                ..Default::default()
            },
        );

        let opts = mysql_async_ssl_opts(&req, Some("db.prod.example.com")).expect("构造 SslOpts");
        assert_eq!(opts.tls_hostname_override(), Some("db.prod.example.com"));
        assert!(
            !opts.skip_domain_validation(),
            "verify-full 必须校域名（skip_domain_validation 应为 false）"
        );

        let opts = mysql_async_ssl_opts(&req, None).expect("构造 SslOpts");
        assert_eq!(
            opts.tls_hostname_override(),
            None,
            "没有覆盖时不能凭空改域名（旧行为）"
        );
    }
}
