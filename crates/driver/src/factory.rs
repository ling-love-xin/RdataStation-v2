use std::sync::Arc;

use super::registry::DriverConnectionConfig;
use crate::native::{
    duckdb::DuckDbDatabase, mysql_native::MySqlNativeDatabase,
    postgres_native::PostgresNativeDatabase, sqlite::SqliteDatabase,
};
use crate::{DriverDescriptor, DriverFactory, DynDatabase};
use shared::error::{ConnectionError, CoreError};

/// SQLite 驱动工厂
///
/// 实现 DriverFactory trait，用于创建 SQLite 数据库连接
pub struct SqliteDriverFactory;

impl DriverFactory for SqliteDriverFactory {
    fn descriptor(&self) -> DriverDescriptor {
        crate::registry::sqlite_driver()
    }

    fn create(
        &self,
        config: DriverConnectionConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<DynDatabase, CoreError>> + Send>>
    {
        Box::pin(async move {
            // 地址来源与网络型驱动保持一致：优先 `url_override`（服务层 / 对话框传入的完整地址，
            // 如 `C:/data/app.db` 或 `sqlite://C:/data/app.db`），否则回退 `database` / `file_path`。
            // 旧版只读 `config.database`，于是“传了 url_override 也会报 Database path is required”。
            let path = sqlite_path_from_config(&config);
            if path.trim().is_empty() {
                return Err(CoreError::connection(ConnectionError::InvalidConfig {
                    conn_id: config.name.clone().unwrap_or_else(|| "sqlite".to_string()),
                    reason: "Database path is required for SQLite".to_string(),
                }));
            }

            // 创建 SQLite 数据库连接（连接属性由驱动侧落实：PRAGMA / 打开标志）
            let db = SqliteDatabase::new_with_properties(&path, &config.driver_properties)
                .map_err(|e| {
                    CoreError::connection(ConnectionError::InvalidConfig {
                        conn_id: config.name.clone().unwrap_or_else(|| "sqlite".to_string()),
                        reason: e.to_string(),
                    })
                })?;

            let db: DynDatabase = Arc::new(db);
            Ok(db)
        })
    }
}

/// 从驱动配置取 SQLite 文件路径（去 `sqlite://` 前缀与查询串）。
///
/// 查询串来自 `to_url()` 追加的 driver_properties / options（如 `?journalMode=WAL`）；
/// 本驱动当前不解析这些参数，去掉而不是拼进文件名（否则会造出怪文件名）。
fn sqlite_path_from_config(config: &DriverConnectionConfig) -> String {
    let raw = config
        .to_url()
        .ok()
        .or_else(|| config.database.clone())
        .or_else(|| config.file_path.clone())
        .unwrap_or_default();
    let path = raw.trim();
    let path = path.strip_prefix("sqlite://").unwrap_or(path);
    path.split('?').next().unwrap_or(path).to_string()
}

/// DuckDB 驱动工厂
///
/// 实现 DriverFactory trait，用于创建 DuckDB 数据库连接
pub struct DuckDbDriverFactory;

impl DriverFactory for DuckDbDriverFactory {
    fn descriptor(&self) -> DriverDescriptor {
        crate::registry::duckdb_driver()
    }

    fn create(
        &self,
        config: DriverConnectionConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<DynDatabase, CoreError>> + Send>>
    {
        Box::pin(async move {
            // 同 SQLite：优先 `url_override`（完整地址），未给路径时才用 `:memory:`。
            let raw = config
                .to_url()
                .ok()
                .or_else(|| config.database.clone())
                .or_else(|| config.file_path.clone())
                .unwrap_or_default();
            let trimmed = raw.trim();
            let without_scheme = trimmed.strip_prefix("duckdb://").unwrap_or(trimmed);
            let path = without_scheme.split('?').next().unwrap_or(without_scheme);
            let path = if path.trim().is_empty() {
                ":memory:"
            } else {
                path
            };

            // 创建 DuckDB 数据库连接（连接属性由驱动侧落实：开库配置 + SET）
            let db = DuckDbDatabase::new_with_properties(path, &config.driver_properties).map_err(
                |e| {
                    CoreError::connection(ConnectionError::InvalidConfig {
                        conn_id: config.name.clone().unwrap_or_else(|| "duckdb".to_string()),
                        reason: e.to_string(),
                    })
                },
            )?;

            let db: DynDatabase = Arc::new(db);
            Ok(db)
        })
    }
}

/// MySQL 官方原生驱动工厂（mysql_async）
///
/// 实现 DriverFactory trait，用于创建 MySQL 数据库连接
/// 使用 MySQL 官方维护的纯 Rust 异步驱动
pub struct MySqlNativeDriverFactory;

/// 构造 mysql_async 认的连接串（纯函数，可测）。
///
/// 两件事：
/// 1. **scheme 归一**——连接记录里的 `db_type` 是驱动 id（`mysql_native`），
///    而 `mysql_async` 只认 `mysql://`（其余 scheme 报 `UnsupportedScheme`）；
/// 2. 补 `prefer_socket`（mysql_async 认的参数名，未给时显式关掉，避免走 localhost 的 unix socket）。
pub(crate) fn mysql_native_url(config: &DriverConnectionConfig) -> Result<String, CoreError> {
    let raw = config
        .to_url()
        .map_err(|e| invalid_config(config, "mysql_native", e.to_string()))?;
    let mut url = connection::url_params::normalize_url_scheme(&raw, "mysql");

    if !url.contains("prefer_socket") {
        let prefer_socket = config
            .driver_properties
            .get("prefer_socket")
            .map(|v| v == "true")
            .unwrap_or(false);
        let sep = if url.contains('?') { '&' } else { '?' };
        url.push(sep);
        url.push_str(&format!("prefer_socket={}", prefer_socket));
    }
    Ok(url)
}

impl DriverFactory for MySqlNativeDriverFactory {
    fn descriptor(&self) -> DriverDescriptor {
        crate::registry::mysql_native_driver()
    }

    fn create(
        &self,
        config: DriverConnectionConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<DynDatabase, CoreError>> + Send>>
    {
        Box::pin(async move {
            let url = mysql_native_url(&config)?;
            // 结构化 TLS 请求（证书路径 / 校验意图）：URL 表达不了的部分走这里
            // `server_name`：隧道改写拨号地址后，域名校验要认的仍是原 host（C4b）
            let db = MySqlNativeDatabase::new_with_tls_server_name(
                &url,
                config.tls.as_ref(),
                config.server_name.as_deref(),
            )
            .await?;
            let db: DynDatabase = Arc::new(db);
            Ok(db)
        })
    }

    /// 会话独占实例（K11b-1）：池钉成 1 条物理连接、归还时不 reset 会话状态。
    ///
    /// 为什么 MySQL 需要单独一条入口：默认池会在语句之间换连接，临时表 / 用户变量 /
    /// `SET` 下一句就失效——真机实测（`--test session_connection`）会话自己建的临时表
    /// 在下一句里报 `Table ... doesn't exist`。口径与驱动侧构造器同名方法一致。
    fn create_dedicated(
        &self,
        config: DriverConnectionConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<DynDatabase, CoreError>> + Send>>
    {
        Box::pin(async move {
            let url = mysql_native_url(&config)?;
            let db = MySqlNativeDatabase::new_with_tls_server_name_dedicated(
                &url,
                config.tls.as_ref(),
                config.server_name.as_deref(),
            )
            .await?;
            let db: DynDatabase = Arc::new(db);
            Ok(db)
        })
    }
}

/// PostgreSQL 官方原生驱动工厂（tokio-postgres）
///
/// 实现 DriverFactory trait，用于创建 PostgreSQL 数据库连接
/// 使用 PostgreSQL 官方维护的异步驱动
pub struct PostgresNativeDriverFactory;

/// 构造 tokio-postgres 认的连接串（纯函数，可测）。
///
/// tokio-postgres 只剥离 `postgres://` / `postgresql://` 两个前缀；
/// 驱动 id `postgres_native` 直接当 scheme 时两个前缀都不命中，整串会被当成
/// `key=value` 连接串去解析而报错（真机形态见 `data-layer-wiring-matrix.md` §7 第 10 条）。
pub(crate) fn postgres_native_url(config: &DriverConnectionConfig) -> Result<String, CoreError> {
    let raw = config
        .to_url()
        .map_err(|e| invalid_config(config, "postgres_native", e.to_string()))?;
    Ok(connection::url_params::normalize_url_scheme(
        &raw, "postgres",
    ))
}

/// 统一的「驱动配置不合法」错误（`conn_id` 取显示名，无名字时回退驱动 id）。
fn invalid_config(config: &DriverConnectionConfig, fallback_id: &str, reason: String) -> CoreError {
    CoreError::connection(ConnectionError::InvalidConfig {
        conn_id: config
            .name
            .clone()
            .unwrap_or_else(|| fallback_id.to_string()),
        reason,
    })
}

impl DriverFactory for PostgresNativeDriverFactory {
    fn descriptor(&self) -> DriverDescriptor {
        crate::registry::postgres_native_driver()
    }

    fn create(
        &self,
        config: DriverConnectionConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<DynDatabase, CoreError>> + Send>>
    {
        Box::pin(async move {
            let url = postgres_native_url(&config)?;
            // 结构化 TLS 请求：tokio-postgres 的连接串里没有证书参数与 verify 档，
            // 校验与证书都在驱动侧连接器上落实（见 `pg_tls_connector`）
            //
            // `server_name`：隧道把 URL 的 host 改成 127.0.0.1 之后，证书要认的还是原来那个
            // host（见 `connection::config::Endpoint`）。不传它，"隧道 + verify-full"必失败。
            let db = PostgresNativeDatabase::new_with_tls_server_name(
                &url,
                config.tls.as_ref(),
                config.server_name.as_deref(),
            )
            .await?;
            let db: DynDatabase = Arc::new(db);
            Ok(db)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 接线回归：**工厂**必须把连接属性交给驱动（文件型属性靠驱动侧落实，不走 URL）。
    ///
    /// 单测只盖到 `SqliteDatabase::new_with_properties` 的话，“工厂忘了传”这类接线缺陷
    /// 会一路漏到真机（历史同类：启动漏调驱动注册、内联 SSL 只落库不生效）。
    #[tokio::test]
    async fn file_driver_properties_reach_the_driver_through_the_factory() {
        let dir = std::env::temp_dir().join(format!("rds_factory_props_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("wired.db");
        let _ = std::fs::remove_file(&path);

        let config = DriverConnectionConfig::new("sqlite")
            .with_url_override(format!("sqlite://{}", path.display()))
            .with_driver_property("journal_mode", "wal");

        crate::AutoDriverRegistrar::register_builtin_drivers();
        let _routed = crate::DataSourceRouter::route(config)
            .await
            .expect("路由建连");

        // WAL 是**写在库文件里**的（非会话级）：另开一个独立连接读一次，
        // 证明“工厂 → 驱动 → PRAGMA”这条链路真的通了（不依赖 QueryResult 的形状）。
        let check = rusqlite::Connection::open(&path).expect("open");
        let mode: String = check
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .expect("read journal_mode");
        assert_eq!(mode.to_lowercase(), "wal", "工厂应把属性交给驱动");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 真机踩到的形态：连接记录里存的是驱动 id，`build_connection_url` 把它当 scheme，
    /// 而 mysql_async / tokio-postgres 都不认——两个工厂必须在建连前归一。
    #[test]
    fn native_urls_carry_the_client_scheme_not_the_driver_id() {
        let mysql = DriverConnectionConfig::new("mysql_native")
            .with_url_override("mysql_native://root:pw@h:3306/db");
        assert_eq!(
            mysql_native_url(&mysql).unwrap(),
            "mysql://root:pw@h:3306/db?prefer_socket=false"
        );

        // 已是 mysql:// 时幂等；driver_properties 声明 prefer_socket 时按其值写
        let mut mysql = DriverConnectionConfig::new("mysql_native")
            .with_url_override("mysql://root:pw@h:3306/db");
        mysql
            .driver_properties
            .insert("prefer_socket".to_string(), "true".to_string());
        assert_eq!(
            mysql_native_url(&mysql).unwrap(),
            "mysql://root:pw@h:3306/db?prefer_socket=true"
        );

        let pg = DriverConnectionConfig::new("postgres_native")
            .with_url_override("postgres_native://u:p@h:5432/db?sslmode=require");
        assert_eq!(
            postgres_native_url(&pg).unwrap(),
            "postgres://u:p@h:5432/db?sslmode=require"
        );
    }
}
