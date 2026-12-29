//! 元数据缓存身份指纹（已接线：缓存路径按指纹分文件）
//!
//! 解决的问题：L2 元数据缓存若按**连接 ID** 分文件（`conn_{id}.sqlite`），则
//! 指向同一个物理库的多条连接（改名、改密码、换驱动实现、加 SSL 参数）会各自重建缓存。
//! 本模块定义「目标身份」并给出规范化串与指纹，让这些连接可以共享同一份缓存。
//!
//! 身份 = 数据库**族** + 规范化地址 + 访问主体（principal）+ 缓存格式版本。边界：
//!
//! - **不含**连接 ID、显示名：否则改名即失配，失去复用意义；
//! - **不含**驱动实现 id（`mysql_native` 等）：同库多驱动内省的是同一台库，驱动差异属于
//!   “对象覆盖面”问题，由能力掩码在命中时校验，不进身份；
//! - **不含**密码 / 密钥 / SSL / 代理 / 超时等连接参数：既不安全（会进文件名与日志），
//!   也会让轮换密码、加参数就整份缓存失效；
//! - **含** principal（用户名）：权限决定可见对象集合（`information_schema` 过滤、schema
//!   可见性、行级安全），不同主体共享缓存会让窄权限用户的缓存污染宽权限用户的树。
//!
//! 指纹只作**缓存键**，不作连接主键与唯一性约束（连接 ID 规则见 `id_prefix`）。
//!
//! 落地状态：`identity_fingerprint()` 已接入 `metadata_cache`——登记身份后
//! 缓存路径切到 `<fp>.sqlite`（同一物理库的多条连接在作用域域内共享一份，
//! 回归见 `metadata_cache` 测试 `fingerprint_registration_switches_to_meta_path`）。
//! 索引表（占用 / 孤儿 / 可读描述）另见
//! `docs/architecture/connection/connection-dialog-architecture.md` §3.6。

use sha2::{Digest, Sha256};
use std::sync::OnceLock;

/// 缓存格式版本：缓存结构变更时 +1，指纹随之变化 → 旧缓存自然分池（按约定不删除）。
pub const CACHE_FORMAT_VERSION: u32 = 1;

/// 指纹长度（十六进制字符数）。64 bit，对本机量级的连接数碰撞概率可忽略；
/// 索引表同时保存规范化串，命中时可校验（不一致按“不可复用”处理）。
pub const FINGERPRINT_LEN: usize = 16;

/// 空段占位：principal / database / schema 为空时统一使用，保证规范串定长且可读。
pub const EMPTY_PLACEHOLDER: &str = "-";

/// 规范化后的目标地址。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheAuthority {
    /// 网络型数据库（MySQL / PostgreSQL / …）。
    Network(NetworkAuthority),
    /// 文件型库（SQLite / DuckDB）。
    File {
        /// 原始路径（规范化在指纹计算时进行）。
        path: String,
    },
    /// 内存库 / 临时库：**永不共享**缓存。
    Ephemeral,
}

/// 网络型地址（与目标实例的规范化输入，不含任何连接参数）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetworkAuthority {
    /// 主机（大小写不敏感；IPv6 可带或不带方括号）。
    pub host: String,
    /// 实际端口；为空时回落 `default_port`。
    pub port: Option<u16>,
    /// 驱动声明的默认端口：仅参与归一，让 `h/db` 与 `h:3306/db` 视为同一身份。
    pub default_port: Option<u16>,
    /// 数据库 / catalog（大小写敏感，不折叠）。
    pub database: Option<String>,
    /// schema / 命名空间（大小写敏感，不折叠；影响可见对象集合）。
    pub schema: Option<String>,
}

/// 连接的目标身份（用于派生元数据缓存键）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionIdentity {
    /// 数据库**族** id（如 `mysql`），**不是**驱动实现 id（`mysql_native`）。
    pub type_id: String,
    /// 规范化目标地址。
    pub authority: CacheAuthority,
    /// 访问主体：用户名（优先）/ 认证档案 id / 认证类型；缺省为匿名。
    pub principal: Option<String>,
    /// 缓存格式版本（默认取 [`CACHE_FORMAT_VERSION`]）。
    pub format_version: u32,
}

impl ConnectionIdentity {
    /// 构造身份（格式版本取当前 [`CACHE_FORMAT_VERSION`]）。
    pub fn new(
        type_id: impl Into<String>,
        authority: CacheAuthority,
        principal: Option<&str>,
    ) -> Self {
        Self {
            type_id: type_id.into(),
            authority,
            principal: principal.map(|p| p.to_string()),
            format_version: CACHE_FORMAT_VERSION,
        }
    }

    /// 覆盖格式版本（测试 / 迁移校验用）。
    pub fn with_format_version(mut self, version: u32) -> Self {
        self.format_version = version;
        self
    }

    /// 规范化身份串（可读，供索引表展示与排障；不含密码 / 密钥）。
    ///
    /// 形如 `v1|mysql|net:db.internal:3306/orders/-|user:app_ro`；
    /// 地址不可用（主机为空 / 文件路径为空 / 内存库）时返回 `None`。
    pub fn canonical_string(&self) -> Option<String> {
        let authority = match &self.authority {
            CacheAuthority::Network(net) => {
                let host = normalize_host(&net.host);
                if host.is_empty() {
                    // 地址未知（驱动属性未回填等）→ 不做共享，宁可各建各的缓存。
                    return None;
                }
                let port = net
                    .port
                    .or(net.default_port)
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| EMPTY_PLACEHOLDER.to_string());
                format!(
                    "net:{host}:{port}/{}/{}",
                    normalize_segment(net.database.as_deref()),
                    normalize_segment(net.schema.as_deref())
                )
            }
            CacheAuthority::File { path } => {
                if is_ephemeral_path(path) {
                    return None;
                }
                let normalized = normalize_file_path(path);
                if normalized.is_empty() {
                    return None;
                }
                format!("file:{normalized}")
            }
            CacheAuthority::Ephemeral => return None,
        };
        Some(format!(
            "v{}|{}|{}|user:{}",
            self.format_version,
            driver_family(&self.type_id),
            authority,
            normalize_segment(self.principal.as_deref())
        ))
    }

    /// 身份指纹（`sha256` 前 16 位十六进制）；不可共享时返回 `None`。
    pub fn fingerprint(&self) -> Option<String> {
        let canonical = self.canonical_string()?;
        let mut hasher = Sha256::new();
        hasher.update(canonical.as_bytes());
        let hex = format!("{:x}", hasher.finalize());
        Some(hex[..FINGERPRINT_LEN].to_string())
    }

    /// 缓存文件名 `<fp>.sqlite`（已接线：`metadata_cache` 的落盘路径按它分文件）。
    pub fn cache_file_name(&self) -> Option<String> {
        self.fingerprint().as_deref().map(cache_file_name)
    }
}

/// 驱动**族**归一口径：缓存身份只回答「是不是同一个物理库」，同一族的多种实现
/// （内置官方实现 / sidecar 插件 / 已退役的旧实现）必须落在同一指纹上。
///
/// 背景（2026-11-15 真机回归）：D3 / D4 把 sqlx 实现剥离成 sidecar 插件，内置驱动 id
/// 由 `mysql` / `postgres` 改名 `mysql_native` / `postgres_native`。旧口径把**驱动实现
/// id** 原样写进 canonical（`v1|mysql|net:…`），改名即换指纹 → 换缓存文件 → 用户已有的
/// 完整 L2 缓存全部读不到，展开退回 L3 实时内省。真机指纹变化：
///
/// | 连接 | 旧 id | 旧指纹 | 新 id | 新指纹 |
/// | --- | --- | --- | --- | --- |
/// | MySQL | `mysql` | `439cdbba942f1c99` | `mysql_native` | `8712861e2c2f5b96` |
/// | PostgreSQL | `postgres` | `a4ba0a563d0233d4` | `postgres_native` | `a4329bc00db1e446` |
///
/// 两个旧文件（500 KB / 600 KB）当时仍留在磁盘上，只是没人再打开它们。
///
/// **不升 `format_version`**：归一口径对齐「族」以后，`mysql` / `postgres` 两条老记录的
/// 指纹回到旧值，历史缓存当场复用；升版本会让所有族（含 `sqlite` / `duckdb`）一起换代，
/// 反而把本来完好的缓存全部作废。
fn driver_family(type_id: &str) -> String {
    resolve_family_with(type_id, FAMILY_RESOLVER.get().copied())
}

/// 宿主注入的族解析器（实现 id → 族）。
///
/// 只在**硬编码表未覆盖**的新实现上生效——表内命中的映射已经写进过磁盘上的指纹，
/// 改一个字节就是一次全量缓存作废（见上文实测表）。
static FAMILY_RESOLVER: OnceLock<fn(&str) -> Option<String>> = OnceLock::new();

/// 由宿主在启动时注入族解析器（实现 id → 族，内存查驱动注册表，不读盘）。
///
/// 为什么需要它：同族的第二个驱动实现（如同一族的 SQLx 版）不在硬编码表里。
/// 若让实现 id 原样进指纹，同一个物理库换一套实现就换一个缓存文件——
/// 那正是「换驱动就退回实时内省」的成因。有了它，新实现自动与同族旧实现共享 L2 缓存。
///
/// **幂等**：重复注入只保留第一次。
pub fn install_family_resolver(resolver: fn(&str) -> Option<String>) {
    let _ = FAMILY_RESOLVER.set(resolver);
}

/// 三级族解析（纯函数，便于单测）。
///
/// 1. **历史契约优先**：表内命中的结果已固化在磁盘指纹里，永不改动；
/// 2. **新实现走注入解析器**：与同族旧实现共享缓存；
/// 3. **兜底**：实现 id 与族名一致（`sqlite` / `duckdb` / `mssql` / `oracle` 属于此类）。
fn resolve_family_with(type_id: &str, resolver: Option<fn(&str) -> Option<String>>) -> String {
    let id = type_id.trim().to_ascii_lowercase();
    match id.as_str() {
        "mysql" | "mysql_native" => return "mysql".to_string(),
        // `postgresql` 是 sidecar 插件（`rds.driver.postgres-py`）声明的 id，与
        // `postgres` / `postgres_native` 是同一族。
        "postgres" | "postgres_native" | "postgresql" => return "postgres".to_string(),
        _ => {}
    }
    if let Some(family) = resolver.and_then(|resolve| resolve(id.as_str())) {
        let family = family.trim().to_ascii_lowercase();
        if !family.is_empty() {
            return family;
        }
    }
    id
}

/// 缓存文件名约定（与 [`ConnectionIdentity::fingerprint`] 配对使用）。
pub fn cache_file_name(fingerprint: &str) -> String {
    format!("{fingerprint}.sqlite")
}

/// 从连接记录构造缓存身份（**接线桥**，供保存 / 连接建立 / 删除路径统一注册）。
///
/// 输入对齐现有连接记录的最小集：驱动族 id + 连接 URL + principal + schema + 驱动默认端口。
///
/// - 文件型（sqlite / duckdb）：`File { path: url }`——归一在指纹计算时进行
///   （去 `sqlite:` / `duckdb:` / `file:` scheme、去查询串与片段、`\`→`/`、Windows 折叠大小写）；
/// - 网络型（mysql / postgres）：解析 `host[:port]/database`（`default_port` 参与归一，
///   让 `h/db` 与 `h:3306/db` 视为同一身份）；schema 与 principal 只参与指纹，不进地址；
/// - 不可共享（内存库 / 地址空 / 解析失败）→ `None`（调用方保持 conn_id 回退路径）。
pub fn identity_from_url(
    type_id: &str,
    url: &str,
    principal: Option<&str>,
    schema: Option<&str>,
    default_port: Option<u16>,
) -> Option<ConnectionIdentity> {
    let authority = match type_id.trim().to_ascii_lowercase().as_str() {
        "sqlite" | "duckdb" => CacheAuthority::File {
            path: url.to_string(),
        },
        _ => {
            let (host, port, database) = parse_net_url(url);
            let host = host?;
            if host.is_empty() {
                return None;
            }
            CacheAuthority::Network(NetworkAuthority {
                host,
                port,
                default_port,
                database,
                schema: schema.map(|s| s.to_string()),
            })
        }
    };
    Some(ConnectionIdentity::new(type_id, authority, principal))
}

/// 解析网络型连接 URL → `(host, port, database)`（`host` 为空返回 `None`）。
///
/// 规则：去 `scheme://` → 数据库为首个 `/` 之后（去尾 `/`）→ authority 其余部分
/// 去凭据（`@` 之后）→ `host[:port]`（末位 `:` 分隔；IPv6 `[::1]:5432` 天然正确）。
/// 不识别查询串 / 片段（那些只影响“怎么连”，不改变“是哪个库”）。
fn parse_net_url(url: &str) -> (Option<String>, Option<u16>, Option<String>) {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let (authority, database) = match rest.find('/') {
        Some(i) => (
            &rest[..i],
            // 查询串 / 片段只影响“怎么连”（`?sslmode=require` 等），不改变“是哪个库”
            Some(
                rest[i + 1..]
                    .split(['?', '#'])
                    .next()
                    .unwrap_or("")
                    .trim_end_matches('/')
                    .to_string(),
            ),
        ),
        None => (rest, None),
    };
    let hostport = authority.rsplit('@').next().unwrap_or(authority);
    let (host, port) = match hostport.rfind(':') {
        Some(i) => (
            Some(hostport[..i].to_string()),
            hostport[i + 1..].parse::<u16>().ok(),
        ),
        None => (Some(hostport.to_string()), None),
    };
    let host = host.filter(|h| !h.trim().is_empty());
    (host, port, database)
}

/// 文件型地址规范化（生产入口：Windows 折叠大小写）。
pub fn normalize_file_path(path: &str) -> String {
    normalize_file_path_with(path, cfg!(windows))
}

/// 文件型地址规范化（可显式指定是否折叠大小写，便于单测覆盖两种平台行为）。
///
/// 规则：去 URI scheme（`file:` / `sqlite:` / `duckdb:`）→ 去查询串与片段 →
/// 反斜杠统一为 `/` → 折叠重复分隔符（保留 UNC 前导 `//`）→ 去尾部 `/` →
/// 去 Windows 三斜杠残留的前导 `/`（`/C:/x.db` → `c:/x.db`）→ 可选大小写折叠。
pub fn normalize_file_path_with(path: &str, fold_case: bool) -> String {
    let mut p = path.trim();
    for scheme in ["sqlite:", "duckdb:", "file:"] {
        if let Some(rest) = strip_scheme_ci(p, scheme) {
            p = rest;
            break;
        }
    }
    // 查询串 / 片段只影响打开方式（如 `?mode=ro`），不改变库文件身份。
    p = p.split(['?', '#']).next().unwrap_or("");

    let mut s = collapse_slashes(&p.replace('\\', "/"));
    if s.len() > 1 {
        s = s.trim_end_matches('/').to_string();
    }
    s = strip_drive_leading_slash(&s);
    if fold_case {
        s = s.to_ascii_lowercase();
    }
    s
}

/// 内存库 / 临时库判定：`:memory:`、`file::memory:[?...]`、`sqlite::memory:` 等一律不共享。
pub fn is_ephemeral_path(path: &str) -> bool {
    let mut p = path.trim();
    for scheme in ["sqlite:", "duckdb:", "file:"] {
        if let Some(rest) = strip_scheme_ci(p, scheme) {
            p = rest;
            break;
        }
    }
    let p = p.split(['?', '#']).next().unwrap_or("").trim();
    let p = p.trim_start_matches("//");
    p.is_empty() || p.eq_ignore_ascii_case(":memory:")
}

/// 主机归一：去首尾空白 → 去 IPv6 方括号（统一由本函数补回）→ 小写。
fn normalize_host(host: &str) -> String {
    let h = host.trim();
    let h = h
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(h);
    let h = h.to_ascii_lowercase();
    if h.is_empty() {
        h
    } else if h.contains(':') {
        format!("[{h}]")
    } else {
        h
    }
}

/// 段归一：空 / 全空白 → 占位符；否则保留原样（数据库名与用户名均大小写敏感）。
fn normalize_segment(segment: Option<&str>) -> String {
    match segment.map(str::trim).filter(|s| !s.is_empty()) {
        Some(value) => value.to_string(),
        None => EMPTY_PLACEHOLDER.to_string(),
    }
}

/// 大小写不敏感地剥离 URI scheme（返回 scheme 之后的部分）。
fn strip_scheme_ci<'a>(input: &'a str, scheme: &str) -> Option<&'a str> {
    if input.len() >= scheme.len() && input[..scheme.len()].eq_ignore_ascii_case(scheme) {
        Some(&input[scheme.len()..])
    } else {
        None
    }
}

/// 折叠重复 `/`：保留 UNC 的前导 `//` 与绝对路径的前导 `/`。
///
/// 三个及以上前导 `/` 按「空 authority 的 file URI」处理（`file:///tmp/a.db` ≡ `/tmp/a.db`），
/// 否则 UNC 会被误当成 POSIX 绝对路径。
fn collapse_slashes(input: &str) -> String {
    let (mut lead, mut rest) = if let Some(rest) = input.strip_prefix("//") {
        ("//", rest)
    } else if let Some(rest) = input.strip_prefix('/') {
        ("/", rest)
    } else {
        ("", input)
    };
    if lead == "//" && rest.starts_with('/') {
        lead = "/";
        rest = rest.trim_start_matches('/');
    }
    let mut out = String::with_capacity(input.len());
    out.push_str(lead);
    let mut prev_slash = false;
    for ch in rest.chars() {
        if ch == '/' {
            if !prev_slash {
                out.push('/');
            }
            prev_slash = true;
        } else {
            out.push(ch);
            prev_slash = false;
        }
    }
    out
}

/// 去 Windows 三斜杠残留的前导 `/`（`///C:/x.db` → `C:/x.db`；UNC 与绝对路径不受影响）。
fn strip_drive_leading_slash(path: &str) -> String {
    let trimmed = path.trim_start_matches('/');
    let bytes = trimmed.as_bytes();
    let looks_like_drive = trimmed.len() < path.len()
        && bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':';
    if looks_like_drive {
        trimmed.to_string()
    } else {
        path.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(
        type_id: &str,
        host: &str,
        port: Option<u16>,
        default_port: Option<u16>,
        database: &str,
        schema: &str,
        principal: &str,
    ) -> ConnectionIdentity {
        ConnectionIdentity::new(
            type_id,
            CacheAuthority::Network(NetworkAuthority {
                host: host.to_string(),
                port,
                default_port,
                database: Some(database.to_string()),
                schema: Some(schema.to_string()),
            }),
            Some(principal),
        )
    }

    #[test]
    fn default_port_filled_yields_same_identity() {
        let with_port = network(
            "mysql",
            "db.internal",
            Some(3306),
            None,
            "orders",
            "-",
            "app",
        );
        let implicit = network(
            "mysql",
            "db.internal",
            None,
            Some(3306),
            "orders",
            "-",
            "app",
        );
        assert_eq!(with_port.canonical_string(), implicit.canonical_string());
        assert_eq!(with_port.fingerprint(), implicit.fingerprint());
    }

    #[test]
    fn host_is_case_folded_but_database_is_not() {
        let upper = network(
            "mysql",
            "DB.Internal",
            Some(3306),
            None,
            "Orders",
            "PUBLIC",
            "app",
        );
        let lower = network(
            "mysql",
            "db.internal",
            Some(3306),
            None,
            "Orders",
            "PUBLIC",
            "app",
        );
        assert_eq!(upper.fingerprint(), lower.fingerprint());

        let other_case_db = network(
            "mysql",
            "db.internal",
            Some(3306),
            None,
            "orders",
            "PUBLIC",
            "app",
        );
        assert_ne!(upper.fingerprint(), other_case_db.fingerprint());
    }

    #[test]
    fn ipv6_brackets_are_normalized() {
        let bracketed = network(
            "postgres",
            "[2001:DB8::1]",
            Some(5432),
            None,
            "app",
            "-",
            "svc",
        );
        let bare = network(
            "postgres",
            "2001:db8::1",
            Some(5432),
            None,
            "app",
            "-",
            "svc",
        );
        assert_eq!(bracketed.fingerprint(), bare.fingerprint());
        assert!(
            bracketed
                .canonical_string()
                .unwrap()
                .contains("[2001:db8::1]")
        );
    }

    #[test]
    fn principal_is_part_of_identity_and_case_preserved() {
        let read_only = network("postgres", "db", Some(5432), None, "app", "-", "app_ro");
        let read_write = network("postgres", "db", Some(5432), None, "app", "-", "app_rw");
        assert_ne!(read_only.fingerprint(), read_write.fingerprint());

        let upper = network("postgres", "db", Some(5432), None, "app", "-", "App");
        let lower = network("postgres", "db", Some(5432), None, "app", "-", "app");
        assert_ne!(upper.fingerprint(), lower.fingerprint());
    }

    #[test]
    fn anonymous_principal_uses_placeholder() {
        let identity = ConnectionIdentity::new(
            "mysql",
            CacheAuthority::Network(NetworkAuthority {
                host: "db".to_string(),
                port: None,
                default_port: Some(3306),
                database: None,
                schema: None,
            }),
            None,
        );
        let canonical = identity.canonical_string().unwrap();
        assert_eq!(canonical, "v1|mysql|net:db:3306/-/-|user:-");
    }

    #[test]
    fn type_family_and_format_version_break_reuse() {
        let mysql = network("mysql", "db", Some(3306), None, "app", "-", "svc");
        let mariadb = network("mariadb", "db", Some(3306), None, "app", "-", "svc");
        assert_ne!(mysql.fingerprint(), mariadb.fingerprint());

        let bumped = mysql.clone().with_format_version(CACHE_FORMAT_VERSION + 1);
        assert_ne!(mysql.fingerprint(), bumped.fingerprint());
    }

    #[test]
    fn empty_host_or_path_is_never_shared() {
        let no_host = ConnectionIdentity::new(
            "mysql",
            CacheAuthority::Network(NetworkAuthority {
                host: "  ".to_string(),
                port: Some(3306),
                default_port: None,
                database: Some("app".to_string()),
                schema: None,
            }),
            Some("svc"),
        );
        assert_eq!(no_host.fingerprint(), None);

        let empty_path = ConnectionIdentity::new(
            "sqlite",
            CacheAuthority::File {
                path: "   ".to_string(),
            },
            None,
        );
        assert_eq!(empty_path.fingerprint(), None);
    }

    #[test]
    fn ephemeral_databases_are_never_shared() {
        for path in [
            ":memory:",
            "file::memory:",
            "sqlite::memory:?cache=shared",
            " file::memory: ",
        ] {
            let identity = ConnectionIdentity::new(
                "sqlite",
                CacheAuthority::File {
                    path: path.to_string(),
                },
                None,
            );
            assert!(is_ephemeral_path(path), "应判定为内存库：{path}");
            assert_eq!(identity.fingerprint(), None, "内存库不应共享缓存：{path}");
        }

        let explicit = ConnectionIdentity::new("duckdb", CacheAuthority::Ephemeral, None);
        assert_eq!(explicit.fingerprint(), None);
    }

    #[test]
    fn file_path_is_normalized_across_schemes_and_separators() {
        let from_uri = normalize_file_path_with("file:///C:/Data/Orders.DB", true);
        let from_plain = normalize_file_path_with(r"C:\Data\orders.db", true);
        let from_triple = normalize_file_path_with("sqlite:///C:/Data/orders.db", true);
        assert_eq!(from_uri, "c:/data/orders.db");
        assert_eq!(from_uri, from_plain);
        assert_eq!(from_uri, from_triple);

        let identity_uri = ConnectionIdentity::new(
            "sqlite",
            CacheAuthority::File {
                path: "file:///C:/Data/Orders.DB".to_string(),
            },
            None,
        );
        let identity_plain = ConnectionIdentity::new(
            "sqlite",
            CacheAuthority::File {
                path: r"C:\Data\orders.db".to_string(),
            },
            None,
        );
        if cfg!(windows) {
            assert_eq!(identity_uri.fingerprint(), identity_plain.fingerprint());
        }
    }

    #[test]
    fn case_folding_is_platform_specific() {
        assert_eq!(
            normalize_file_path_with("C:/Data/Orders.db", true),
            "c:/data/orders.db"
        );
        assert_eq!(
            normalize_file_path_with("C:/Data/Orders.db", false),
            "C:/Data/Orders.db"
        );
    }

    #[test]
    fn file_query_string_and_fragment_are_dropped() {
        let with_query = ConnectionIdentity::new(
            "sqlite",
            CacheAuthority::File {
                path: "file:///tmp/app.db?mode=ro&immutable=1".to_string(),
            },
            Some("svc"),
        );
        let plain = ConnectionIdentity::new(
            "sqlite",
            CacheAuthority::File {
                path: "/tmp/app.db".to_string(),
            },
            Some("svc"),
        );
        assert_eq!(with_query.fingerprint(), plain.fingerprint());
        assert_eq!(
            normalize_file_path_with("file:///tmp/app.db?mode=ro", false),
            "/tmp/app.db"
        );
        assert_eq!(
            normalize_file_path_with("/tmp/app.db#frag", false),
            "/tmp/app.db"
        );
    }

    #[test]
    fn unc_path_keeps_leading_double_slash() {
        assert_eq!(
            normalize_file_path_with(r"\\server\share\app.db", false),
            "//server/share/app.db"
        );
    }

    /// 2026-11-15 真机回归：驱动**实现 id** 不得参与缓存身份。
    ///
    /// D3 / D4 之后内置驱动 id 由 `mysql` / `postgres` 改名 `mysql_native` /
    /// `postgres_native`。旧口径把实现 id 原样写进 canonical，于是**同一物理库只是
    /// 换了实现就换了 `<fp>.sqlite`**，用户已经扫好的 L2 缓存当场读不到
    /// （真机：MySQL `439cdbba…`→`8712861e…`、PG `a4ba0a56…`→`a4329bc0…`）。
    #[test]
    fn family_resolution_prefers_historical_table_over_resolver() {
        // 硬编码表命中时，注入的解析器不得改写结果——改写就等于作废磁盘上已有的指纹
        fn claims_postgresql(_impl_id: &str) -> Option<String> {
            Some("postgresql".to_string())
        }
        assert_eq!(
            resolve_family_with("postgres_native", Some(claims_postgresql)),
            "postgres",
            "历史契约优先：postgres_native 必须仍是 postgres，不能被解析器改成 postgresql"
        );
        assert_eq!(
            resolve_family_with("mysql_native", Some(claims_postgresql)),
            "mysql"
        );
    }

    #[test]
    fn family_resolution_lets_new_implementations_join_their_family() {
        // 同族的第二套驱动（表里没有）交给解析器 → 与旧实现共享 L2 缓存
        fn resolve(impl_id: &str) -> Option<String> {
            (impl_id == "mysql-sqlx").then(|| "mysql".to_string())
        }
        assert_eq!(resolve_family_with("mysql-sqlx", Some(resolve)), "mysql");
        // 解析器不认识 → 兜底为规范化后的实现 id（与今天行为一致）
        assert_eq!(resolve_family_with("mystery", Some(resolve)), "mystery");
        // 没有注入（单测进程 / 早期启动）→ 行为与今天完全相同
        assert_eq!(resolve_family_with("mysql-sqlx", None), "mysql-sqlx");
    }

    #[test]
    fn driver_implementations_share_fingerprint_within_family() {
        let mysql_legacy = network(
            "mysql",
            "db.internal",
            Some(3306),
            None,
            "orders",
            "-",
            "app_ro",
        );
        let mysql_native = network(
            "mysql_native",
            "db.internal",
            Some(3306),
            None,
            "orders",
            "-",
            "app_ro",
        );
        assert_eq!(
            mysql_legacy.fingerprint(),
            mysql_native.fingerprint(),
            "mysql 与 mysql_native 必须同指纹（同一物理库、同一族）"
        );

        let pg_legacy = network(
            "postgres",
            "db.internal",
            Some(5432),
            None,
            "orders",
            "-",
            "app_ro",
        );
        let pg_native = network(
            "postgres_native",
            "db.internal",
            Some(5432),
            None,
            "orders",
            "-",
            "app_ro",
        );
        let pg_plugin = network(
            "postgresql",
            "db.internal",
            Some(5432),
            None,
            "orders",
            "-",
            "app_ro",
        );
        assert_eq!(pg_legacy.fingerprint(), pg_native.fingerprint());
        assert_eq!(
            pg_legacy.fingerprint(),
            pg_plugin.fingerprint(),
            "sidecar 插件声明的 postgresql 也属于 postgres 族"
        );

        // 族归一不得把库类型抹平：跨族仍必须是不同身份。
        assert_ne!(mysql_legacy.fingerprint(), pg_legacy.fingerprint());
        // 老记录的 canonical 必须回到归一后的形状（否则历史缓存无法复用）。
        assert_eq!(
            mysql_legacy.canonical_string().unwrap(),
            "v1|mysql|net:db.internal:3306/orders/-|user:app_ro"
        );
        assert_eq!(
            mysql_native.canonical_string().unwrap(),
            "v1|mysql|net:db.internal:3306/orders/-|user:app_ro"
        );
    }

    #[test]
    fn fingerprint_shape_and_cache_file_name() {
        let identity = network(
            "mysql",
            "db.internal",
            Some(3306),
            None,
            "orders",
            "-",
            "app_ro",
        );
        let fingerprint = identity.fingerprint().unwrap();
        assert_eq!(fingerprint.len(), FINGERPRINT_LEN);
        assert!(fingerprint.chars().all(|c| c.is_ascii_hexdigit()));

        let canonical = identity.canonical_string().unwrap();
        assert_eq!(
            canonical,
            "v1|mysql|net:db.internal:3306/orders/-|user:app_ro"
        );
        assert_eq!(
            identity.cache_file_name(),
            Some(cache_file_name(&fingerprint))
        );
        assert_eq!(
            cache_file_name("0123456789abcdef"),
            "0123456789abcdef.sqlite"
        );
    }

    // ==================== 接线桥：identity_from_url ====================

    #[test]
    fn url_bridge_network_parses_host_port_database() {
        let identity = identity_from_url(
            "mysql",
            "mysql://root:pw@db.internal:3306/orders",
            Some("root"),
            None,
            Some(3306),
        )
        .expect("可共享身份");
        assert_eq!(
            identity.canonical_string().unwrap(),
            "v1|mysql|net:db.internal:3306/orders/-|user:root"
        );

        // 无端口（回落 default_port）与显式默认端口必须同身份
        let implicit = identity_from_url(
            "mysql",
            "mysql://root:pw@db.internal/orders",
            Some("root"),
            None,
            Some(3306),
        )
        .unwrap();
        assert_eq!(implicit.fingerprint(), identity.fingerprint());

        // 查询串 / 凭据不影响身份
        let with_query = identity_from_url(
            "mysql",
            "mysql://root:pw@db.internal:3306/orders?ssl-mode=DISABLED",
            Some("root"),
            None,
            Some(3306),
        )
        .unwrap();
        assert_eq!(with_query.fingerprint(), identity.fingerprint());
    }

    #[test]
    fn url_bridge_file_uses_raw_path_and_normalizes() {
        let via_uri =
            identity_from_url("sqlite", "file:///C:/Data/Orders.DB", None, None, None).unwrap();
        let via_plain =
            identity_from_url("sqlite", r"C:\Data\orders.db", None, None, None).unwrap();
        if cfg!(windows) {
            assert_eq!(via_uri.fingerprint(), via_plain.fingerprint());
        }
        assert!(
            via_plain
                .canonical_string()
                .unwrap()
                .starts_with("v1|sqlite|file:")
        );
    }

    #[test]
    fn url_bridge_ephemeral_and_empty_are_never_shared() {
        // 文件型：身份可构造（Some），但指纹为 None → 缓存不共享
        assert_eq!(
            identity_from_url("sqlite", ":memory:", None, None, None)
                .expect("身份可构造")
                .fingerprint(),
            None
        );
        assert_eq!(
            identity_from_url("duckdb", "file::memory:", None, None, None)
                .expect("身份可构造")
                .fingerprint(),
            None
        );
        // 网络型地址空 → 无法构造身份
        assert!(identity_from_url("mysql", "   ", None, None, None).is_none());
    }

    #[test]
    fn url_bridge_principal_and_schema_join_identity() {
        let base = identity_from_url(
            "postgres",
            "postgres://u:p@db:5432/app",
            Some("app_ro"),
            None,
            Some(5432),
        )
        .unwrap();
        let other_user = identity_from_url(
            "postgres",
            "postgres://u:p@db:5432/app",
            Some("app_rw"),
            None,
            Some(5432),
        )
        .unwrap();
        assert_ne!(base.fingerprint(), other_user.fingerprint());

        let with_schema = identity_from_url(
            "postgres",
            "postgres://u:p@db:5432/app",
            Some("app_ro"),
            Some("sales"),
            Some(5432),
        )
        .unwrap();
        assert_ne!(base.fingerprint(), with_schema.fingerprint());
        assert!(
            with_schema
                .canonical_string()
                .unwrap()
                .ends_with("/sales|user:app_ro")
        );
    }
}
