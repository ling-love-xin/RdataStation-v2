//! 连接配置模型
//!
//! 一个结构支持所有数据库类型，前端根据 driver 字段动态渲染表单。

use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::HashMap;

use connection::config::ConnectionMethod;
use shared::error::{CommonError, CoreError};

/// 连接配置（统一模型）
///
/// 一个结构支持所有数据库类型，前端根据 driver 字段动态渲染表单
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DriverConnectionConfig {
    /// 驱动类型: "mysql" | "postgres" | "sqlite" | "duckdb"
    pub driver: String,
    /// 连接名称（显示用）
    pub name: Option<String>,
    /// 主机地址（网络数据库）
    pub host: Option<String>,
    /// 端口（网络数据库）
    pub port: Option<u16>,
    /// 数据库名
    pub database: Option<String>,
    /// 用户名
    pub username: Option<String>,
    /// 密码
    pub password: Option<String>,
    /// 文件路径（SQLite/DuckDB 等文件型数据库）
    pub file_path: Option<String>,
    /// 连接方式覆盖（避免重新构建 URL）
    pub url_override: Option<String>,
    /// URL 模板（从 DriverDescriptor.url_template 传入，用于模板化构建 URL）
    pub url_template: Option<String>,
    /// 连接方式（SSL/SSH/Proxy）
    #[serde(default)]
    pub connection_method: ConnectionMethod,
    /// 额外连接选项（URL query params）
    pub options: HashMap<String, String>,
    /// 连接超时（秒，来自 AdvancedTab 性能策略 / 高级选项）
    pub connect_timeout: Option<u32>,
    /// 查询超时（秒，来自 AdvancedTab 性能策略）
    pub query_timeout: Option<u32>,
    /// 心跳间隔（秒，来自 AdvancedTab 性能策略）
    pub heartbeat_interval: Option<u32>,
    /// 最大重连次数（来自 AdvancedTab 性能策略）
    pub max_reconnect: Option<u32>,
    /// 字符编码（来自 AdvancedTab Schema + 编码选择器，如 "UTF-8"/"GBK"）
    pub encoding: Option<String>,
    /// 驱动属性（来自 DriverPropsTab，key=value）
    pub driver_properties: HashMap<String, String>,
    /// 结构化 TLS 请求（证书路径 / 校验意图）。
    ///
    /// 连接串只能表达「要不要加密」，证书文件写不进去（`mysql_async` / `tokio-postgres` 均无参数），
    /// 故由连接入口随配置传入，native 驱动据此构造 TLS 连接器；
    /// sqlx 驱动仍然读 URL 参数（那份由 `connection::url_params::append_ssl_params` 写入）。
    /// 不进 serde / specta：这是**进程内派生的连接参数**，不是可持久化的配置项。
    #[serde(skip)]
    #[specta(skip)]
    pub tls: Option<connection::config::TlsRequest>,
    /// 证书该认谁（`Endpoint.server_name`）：隧道把拨号地址改写成 `127.0.0.1` 之后，
    /// 证书上的名字仍是用户填的那个 host。不带着它，`verify-full` 在隧道下必然失败。
    ///
    /// 与 `tls` 不同，这项**进 serde**：插件驱动同样需要它（`link-contract.md` §3 的
    /// `server_name`），由连接入口随 `session.open` 的 params 交出去。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    /// 凭据的**引用**形式（`kss://auth/<auth_config_id>/password`，见
    /// [`connection::secret_ref`]）。
    ///
    /// 与 `password` / `url_override` 里的内联凭据**并存**（C2b 第一步，双轨一个版本）：
    /// 连接入口在档案有 `auth_config_id` 时填它，插件可用 `host.secret.resolve` 换
    /// 一次性值；不认识该字段的驱动忽略它，行为与此前完全一致。
    /// 宿主只有在驱动**运行期**声明了引用能力（`driver.describe`，沿用 C3a 的口径：
    /// 清单可以撒谎，进程不会）之后，才敢抽掉明文——那是 C2b 的第二步。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_ref: Option<String>,
}

impl DriverConnectionConfig {
    /// 创建新的连接配置
    pub fn new(driver: impl Into<String>) -> Self {
        Self {
            driver: driver.into(),
            name: None,
            host: None,
            port: None,
            database: None,
            username: None,
            password: None,
            file_path: None,
            url_override: None,
            url_template: None,
            connection_method: ConnectionMethod::Direct,
            options: HashMap::new(),
            connect_timeout: None,
            query_timeout: None,
            heartbeat_interval: None,
            max_reconnect: None,
            encoding: None,
            driver_properties: HashMap::new(),
            tls: None,
            server_name: None,
            auth_ref: None,
        }
    }

    /// 设置连接名称
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// 设置主机
    pub fn with_host(mut self, host: impl Into<String>) -> Self {
        self.host = Some(host.into());
        self
    }

    /// 设置端口
    pub fn with_port(mut self, port: u16) -> Self {
        self.port = Some(port);
        self
    }

    /// 设置数据库
    pub fn with_database(mut self, database: impl Into<String>) -> Self {
        self.database = Some(database.into());
        self
    }

    /// 设置用户名
    pub fn with_username(mut self, username: impl Into<String>) -> Self {
        self.username = Some(username.into());
        self
    }

    /// 设置密码
    pub fn with_password(mut self, password: impl Into<String>) -> Self {
        self.password = Some(password.into());
        self
    }

    /// 设置文件路径
    pub fn with_file_path(mut self, path: impl Into<String>) -> Self {
        self.file_path = Some(path.into());
        self
    }

    /// 添加额外选项
    pub fn with_option(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.options.insert(key.into(), value.into());
        self
    }

    /// 设置连接超时
    pub fn with_connect_timeout(mut self, secs: u32) -> Self {
        self.connect_timeout = Some(secs);
        self
    }

    /// 设置查询超时
    pub fn with_query_timeout(mut self, secs: u32) -> Self {
        self.query_timeout = Some(secs);
        self
    }

    /// 设置心跳间隔
    pub fn with_heartbeat_interval(mut self, secs: u32) -> Self {
        self.heartbeat_interval = Some(secs);
        self
    }

    /// 设置最大重连
    pub fn with_max_reconnect(mut self, retries: u32) -> Self {
        self.max_reconnect = Some(retries);
        self
    }

    /// 设置字符编码
    pub fn with_encoding(mut self, encoding: impl Into<String>) -> Self {
        self.encoding = Some(encoding.into());
        self
    }

    /// 添加驱动属性
    pub fn with_driver_property(
        mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        self.driver_properties.insert(key.into(), value.into());
        self
    }

    /// 设置连接方式（SSL/SSH/Proxy）
    pub fn with_connection_method(mut self, method: ConnectionMethod) -> Self {
        self.connection_method = method;
        self
    }

    /// 设置结构化 TLS 请求（证书路径与校验意图；见字段文档）
    pub fn with_tls(mut self, tls: Option<connection::config::TlsRequest>) -> Self {
        self.tls = tls;
        self
    }

    /// 设置预构建的 URL（绕过 to_url 自动构建）
    pub fn with_url_override(mut self, url: impl Into<String>) -> Self {
        self.url_override = Some(url.into());
        self
    }

    /// 设置凭据引用（`kss://auth/<id>/password`；见 `auth_ref` 字段文档）。
    ///
    /// 空串 / 空白视为「没有引用」，不会写进一个指向不存在档案的指针。
    pub fn with_auth_ref(mut self, auth_ref: Option<impl Into<String>>) -> Self {
        self.auth_ref = auth_ref.map(Into::into).filter(|r| !r.trim().is_empty());
        self
    }

    /// 设置 URL 模板（从 DriverDescriptor.url_template 传入）
    pub fn with_url_template(mut self, template: impl Into<String>) -> Self {
        self.url_template = Some(template.into());
        self
    }

    /// 转换为数据库连接 URL
    ///
    /// 优先级: url_override > url_template > hardcoded match (legacy fallback)
    /// 无论哪个路径，始终追加 driver_properties / options / encoding 等查询参数
    pub fn to_url(&self) -> Result<String, CoreError> {
        if let Some(ref url) = self.url_override {
            let mut url = url.clone();
            self.append_query_params(&mut url);
            return Ok(url);
        }
        // Preferred: use url_template from driver descriptor
        if let Some(ref template) = self.url_template {
            return self.build_from_template(template);
        }
        // Legacy fallback
        match self.driver.as_str() {
            "mysql" | "mysql_native" => self.build_mysql_url(),
            "postgres" | "postgres_native" => self.build_postgres_url(),
            "sqlite" => self.build_sqlite_url(),
            "duckdb" => self.build_duckdb_url(),
            _ => Err(CoreError::common(CommonError::Internal(format!(
                "Unsupported driver: {}",
                self.driver
            )))),
        }
    }

    /// 追加所有查询参数（options + encoding + driver_properties + connect_timeout）到 URL
    fn append_query_params(&self, url: &mut String) {
        let mut params: Vec<String> = self
            .options
            .iter()
            .map(|(k, v)| format!("{}={}", k, v))
            .collect();

        if let Some(ref enc) = self.encoding {
            if !self.options.contains_key("charset") {
                let charset = match enc.as_str() {
                    "GBK" => "gbk",
                    "Latin-1" => "latin1",
                    _ => "utf8mb4",
                };
                params.push(format!("charset={}", charset));
            }
        }

        if let Some(ct) = self.connect_timeout {
            if !self.options.contains_key("connect_timeout")
                && !self.options.contains_key("connectTimeout")
            {
                params.push(format!("connect_timeout={}", ct));
            }
        }

        for (k, v) in &self.driver_properties {
            if !self.options.contains_key(k) {
                params.push(format!("{}={}", k, v));
            }
        }

        if !params.is_empty() {
            // 分隔符要看 URL 里**已经有没有**查询串：硬拼 `?` 会把已有参数变成前一个键的值，
            // 例：`…/?ssl-mode=DISABLED` + `?ssl_mode=prefer` → sqlx 读到
            // `ssl-mode = "DISABLED?ssl_mode=prefer"` → `unknown value` 连接失败（真机踩到）。
            // 已有查询串的 URL 有三条来源：连接行自己带的参数、`apply_lan_tls_default`
            // 追加的 LAN 关 TLS、`append_ssl_params` 追加的 TLS 参数。
            if url.contains('?') {
                url.push('&');
            } else {
                url.push('?');
            }
            url.push_str(&params.join("&"));
        }
    }
    fn build_from_template(&self, template: &str) -> Result<String, CoreError> {
        let username = self.username.as_deref().unwrap_or("");
        let password = self.password.as_deref().unwrap_or("");
        let host = self.host.as_deref().unwrap_or("localhost");
        let port = self.port.map(|p| p.to_string()).unwrap_or_default();
        let database = self.database.as_deref().unwrap_or("");
        let file_path = self.file_path.as_deref().unwrap_or("");

        let mut url = template
            .replace("{username}", username)
            .replace("{password}", password)
            .replace("{host}", host)
            .replace("{port}", &port)
            .replace("{database}", database)
            .replace("{file_path}", file_path);

        self.append_query_params(&mut url);

        Ok(url)
    }

    fn build_mysql_url(&self) -> Result<String, CoreError> {
        let host = self.host.as_ref().ok_or("Host is required for MySQL")?;
        let port = self.port.unwrap_or(3306);
        let username = self.username.as_deref().unwrap_or("root");
        let password = self.password.as_deref().unwrap_or("");

        let mut url = format!("mysql://{}:{}@{}:{}", username, password, host, port);

        if let Some(db) = &self.database {
            url.push('/');
            url.push_str(db);
        }

        self.append_query_params(&mut url);

        Ok(url)
    }

    /// 构建 PostgreSQL URL
    fn build_postgres_url(&self) -> Result<String, CoreError> {
        let host = self
            .host
            .as_ref()
            .ok_or("Host is required for PostgreSQL")?;
        let port = self.port.unwrap_or(5432);
        let username = self.username.as_deref().unwrap_or("postgres");
        let password = self.password.as_deref().unwrap_or("");
        let database = self.database.as_deref().unwrap_or("postgres");

        let mut url = format!(
            "postgres://{}:{}@{}:{}/{}",
            username, password, host, port, database
        );

        self.append_query_params(&mut url);

        Ok(url)
    }

    /// 构建 SQLite URL
    fn build_sqlite_url(&self) -> Result<String, CoreError> {
        let path = self
            .file_path
            .as_ref()
            .ok_or("File path is required for SQLite")?;
        Ok(format!("sqlite://{}", path))
    }

    /// 构建 DuckDB URL
    fn build_duckdb_url(&self) -> Result<String, CoreError> {
        let path = self
            .file_path
            .as_ref()
            .ok_or("File path is required for DuckDB")?;
        Ok(format!("duckdb://{}", path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 已有查询串的 URL 追加属性时要用 `&`，不能硬拼 `?`。
    ///
    /// 硬拼会把已有参数并进前一个键的值里：真机形态是 `…?ssl-mode=DISABLED` 再接
    /// `?ssl_mode=prefer` → sqlx 读成 `ssl-mode = "DISABLED?ssl_mode=prefer"` →
    /// `unknown value` 连接失败（属性页里只要有一条属性就会踩到，因为
    /// `apply_lan_tls_default` 已经先给 LAN 目标关过 TLS）。
    #[test]
    fn appending_params_keeps_existing_query_string_intact() {
        let cfg = DriverConnectionConfig::new("mysql")
            .with_url_override("mysql://root:pw@h:3306/db?ssl-mode=DISABLED")
            .with_driver_property("charset", "utf8mb4");
        let url = cfg.to_url().expect("url");
        assert_eq!(
            url,
            "mysql://root:pw@h:3306/db?ssl-mode=DISABLED&charset=utf8mb4"
        );
        assert_eq!(url.matches('?').count(), 1, "查询串起点只能有一个：{url}");

        // 没有查询串时仍是 `?`
        let cfg = DriverConnectionConfig::new("mysql")
            .with_url_override("mysql://root:pw@h:3306/db")
            .with_driver_property("charset", "utf8mb4");
        assert_eq!(
            cfg.to_url().expect("url"),
            "mysql://root:pw@h:3306/db?charset=utf8mb4"
        );
    }

    /// `pool_size` 已从配置模型里删掉（内核没有消费点，留着就是「配了无效」）。
    ///
    /// 这条测试守住两件事：
    /// 1. 历史 JSON 里带 `pool_size` 也必须能反序列化（旧数据不能被读挂）；
    /// 2. 序列化输出里不能再出现它（不要把死字段以新名字接回来）。
    #[test]
    fn legacy_pool_size_is_ignored_and_never_serialized() {
        let legacy = r#"{
            "driver": "mysql",
            "name": "old",
            "options": {},
            "pool_size": 10,
            "driver_properties": {}
        }"#;
        let cfg: DriverConnectionConfig =
            serde_json::from_str(legacy).expect("旧配置必须仍能反序列化");
        assert_eq!(cfg.driver, "mysql");

        let json = serde_json::to_string(&cfg).expect("序列化");
        assert!(
            !json.contains("pool_size"),
            "pool_size 已退役，序列化不能再出现：{json}"
        );
    }

    /// `server_name`（C4）：隧道把拨号 host 改写成 `127.0.0.1` 之后，证书要认的名字。
    ///
    /// 它必须能被序列化出去 —— 插件驱动的 `session.open params` 就是这张 struct 的 JSON，
    /// 插件端要按它去校验证书；同时**默认不出现**在输出里（直连不该多一个键），
    /// 且旧配置（没有该字段）照样能读。
    #[test]
    fn server_name_serializes_only_when_present() {
        let direct = DriverConnectionConfig::new("postgres");
        let json = serde_json::to_string(&direct).expect("序列化");
        assert!(
            !json.contains("server_name"),
            "直连不该凭空带出 server_name：{json}"
        );

        let mut tunnelled = DriverConnectionConfig::new("postgres");
        tunnelled.server_name = Some("db.prod.example.com".to_string());
        let json = serde_json::to_string(&tunnelled).expect("序列化");
        assert!(
            json.contains("\"server_name\":\"db.prod.example.com\""),
            "隧道场景必须把证书名交给插件：{json}"
        );

        // 旧配置（字段还没诞生）反序列化 → None，不报错
        let legacy = r#"{"driver":"postgres","name":"old","options":{},"driver_properties":{}}"#;
        let cfg: DriverConnectionConfig = serde_json::from_str(legacy).expect("旧配置可读");
        assert_eq!(cfg.server_name, None);
    }

    /// `auth_ref`（C2b 第一步）：引用必须能交到插件侧，且**默认不出现**；
    /// 空白 id 不产生指向不存在档案的指针。
    #[test]
    fn auth_ref_serializes_only_when_present_and_rejects_blank() {
        let plain = DriverConnectionConfig::new("postgres").with_password("hunter2");
        let json = serde_json::to_string(&plain).expect("序列化");
        assert!(
            !json.contains("auth_ref"),
            "没有认证档案的连接不该凭空带出引用：{json}"
        );

        let referenced = DriverConnectionConfig::new("postgres")
            .with_password("hunter2")
            .with_auth_ref(Some("kss://auth/a1/password"));
        let json = serde_json::to_string(&referenced).expect("序列化");
        assert!(
            json.contains("\"auth_ref\":\"kss://auth/a1/password\""),
            "引用要随 session.open 交给插件：{json}"
        );
        // 双轨：明文仍在（这一步不改变线上行为）
        assert!(json.contains("\"password\":\"hunter2\""));

        // 空白引用 = 没有引用
        let blank = DriverConnectionConfig::new("postgres").with_auth_ref(Some("   "));
        assert_eq!(blank.auth_ref, None);

        // 旧配置（字段还没诞生）反序列化 → None，不报错
        let legacy = r#"{"driver":"postgres","name":"old","options":{},"driver_properties":{}}"#;
        let cfg: DriverConnectionConfig = serde_json::from_str(legacy).expect("旧配置可读");
        assert_eq!(cfg.auth_ref, None);
    }
}
