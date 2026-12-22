//! DuckDB Secret 集成（M3 本地加速闭环）
//!
//! 连接生命周期 → Secret 注册：连接建立成功后，将源库凭据注册为 DuckDB Secret。
//!
//! ## 实测结论（别把 Secret 当成挂载凭据的唯一来源）
//!
//! **DuckDB 1.5.5 的 mysql / postgres 扫描器都不认 Secret**（会话级、持久化、带 scope、
//! `ATTACH ''` 各种写法都试过，见 `crates/engine/tests/federation_credentials_probe.rs`）：
//! 加速 / 联邦真正靠的是**运行时连接串里的凭据**，引擎侧再把离开它的文本脱敏
//! （`accel::scrub_credentials`）。保留这里的注册是为了凭据集中管理（以及将来可能支持的场景），
//! **不是**挂载路径的前提。
//!
//! 依赖方向：workbench → connection（SecretManager）/ engine / shared。

use connection::secret::{DatabaseCredential, SecretError, SecretManager, SecretResult};
use percent_encoding::percent_decode_str;
use tracing::warn;

/// URL 解析结果（`scheme://user:pass@host:port/database`）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlParts {
    pub scheme: String,
    pub user: String,
    pub password: String,
    pub host: String,
    pub port: u16,
    pub database: String,
}

/// URL 组件百分号解码（`%40` → `@`），避免把编码形式当字面量注册进 Secret。
fn decode_component(s: &str) -> String {
    percent_decode_str(s).decode_utf8_lossy().to_string()
}

/// 解析数据源连接 URL 为 Secret 注册所需字段
///
/// 支持形式：
/// - `postgres://user:pass@host:5432/db`
/// - `postgresql://user:pass@host:5432/db`
/// - `mysql://user:pass@host:3306/db`
/// - `sqlite:///path/to.db`
/// - `duckdb:///path/to.duckdb`
pub fn parse_connection_url(url: &str) -> Option<UrlParts> {
    let rest = url.split("://").nth(1)?;
    let (authority, database) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i + 1..].trim_end_matches('/').to_string()),
        None => (rest, String::new()),
    };

    let (userinfo, hostport) = match authority.rfind('@') {
        Some(i) => (&authority[..i], &authority[i + 1..]),
        None => ("", authority),
    };

    let (user, password) = match userinfo.find(':') {
        Some(i) => (
            decode_component(&userinfo[..i]),
            decode_component(&userinfo[i + 1..]),
        ),
        None => (decode_component(userinfo), String::new()),
    };

    let (host, port) = match hostport.rfind(':') {
        Some(i) => (
            decode_component(&hostport[..i]),
            hostport[i + 1..].parse::<u16>().unwrap_or(0),
        ),
        None => (decode_component(hostport), 0),
    };

    let scheme = url.split("://").next()?.to_lowercase();
    let scheme = scheme.split('+').next().unwrap_or(&scheme).to_string();

    Some(UrlParts {
        scheme,
        user,
        password,
        host,
        port,
        database: decode_component(&database),
    })
}

/// 数据库族 → DuckDB Secret 类型
///
/// Secret 只服务**远程扫描源**（bundled DuckDB 实测内置：POSTGRES / MYSQL / S3 /
/// GCS / R2 / AZURE）。`sqlite` / `duckdb` 是本地文件：靠 scanner 直接 ATTACH 文件，
/// 没有凭据、也没有 Secret 概念（DuckDB 不存在 SQLITE / DUCKDB secret type，强行注册
/// 会被引擎拒绝），因此映射 `None`，调用方不注册。
///
/// 只认**数据库族**（`data_source_types.id`）与同义写法（`pg` / `mariadb`）；
/// 驱动实现 id（`mysql_native`）请走 [`secret_type_of`]。
pub fn db_type_to_secret_type(db_type: &str) -> Option<&'static str> {
    match db_type.to_lowercase().as_str() {
        "postgres" | "postgresql" | "pg" => Some("POSTGRES"),
        "mysql" | "mariadb" => Some("MYSQL"),
        "s3" => Some("S3"),
        _ => None,
    }
}

/// 驱动 id / 数据库族 → DuckDB Secret 类型（**唯一入口**）。
///
/// 为什么要这一步：连接记录里的 `db_type` 存的是驱动 id（`mysql_native` /
/// `postgres_native`），而 Secret 类型按数据库**族**给。不归一就会出现
/// 「选了 Official 驱动 → `db_type_to_secret_type` 返回 None → Secret 静默不注册」。
/// 先按原名试一次（族 id 与旧数据占多数，免一次库读），未命中再查驱动目录
/// （[`engine::persistence::driver_catalog::type_id_of`]）；目录不在位时按原名结论返回。
pub fn secret_type_of(db_type: &str) -> Option<&'static str> {
    secret_type_of_with(db_type, engine::persistence::driver_catalog::type_id_of)
}

/// [`secret_type_of`] 的本体：驱动目录查找做成注入点。
///
/// 拆出来是为了让单测能**不依赖本机全局库**地钉住回退分支——目录可用与否由环境决定
/// （`<data>/system/global.db` 是否存在、里面有没有驱动行），把一个环境状态写进断言
/// 就会变成「本机跑绿、换台机器就红」的假契约。
fn secret_type_of_with<F>(db_type: &str, lookup: F) -> Option<&'static str>
where
    F: FnOnce(&str) -> Option<String>,
{
    if let Some(t) = db_type_to_secret_type(db_type) {
        return Some(t);
    }
    let family = lookup(db_type)?;
    db_type_to_secret_type(&family)
}

/// 将连接凭据注册为 DuckDB Secret（加速通道核心调用）
pub fn register_connection_secret(
    mgr: &SecretManager,
    conn_id: &str,
    db_type: &str,
    url: &str,
) -> SecretResult<()> {
    let Some(parts) = parse_connection_url(url) else {
        return Err(connection::secret::SecretError::Invalid(format!(
            "无法解析连接 URL: {url}"
        )));
    };
    let Some(secret_type) = secret_type_of(db_type) else {
        return Err(connection::secret::SecretError::Invalid(format!(
            "不支持的 Secret 类型: {db_type}"
        )));
    };
    let cred = DatabaseCredential {
        name: sanitize_secret_name(conn_id),
        secret_type: secret_type.to_string(),
        host: parts.host,
        port: parts.port,
        username: parts.user,
        password: parts.password,
        database: parts.database,
    };
    mgr.register(&cred)
}

/// Secret 名称净化：按 DuckDB 标识符规则（字母/数字/下划线）转换，
/// 并统一转小写（未加引号的标识符会被 DuckDB 折叠为小写，避免注册名与回读名不一致）。
fn sanitize_secret_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "conn".to_string()
    } else {
        cleaned.to_ascii_lowercase()
    }
}

/// 旧全局分析库路径：仅当**没有打开项目**时给 `G_` 连接当一个「归属库」标签。
///
/// 全局 DuckDB 库已退役（不建文件、不挂载），这里返回的路径不再被打开；secret 落盘目录
/// 由 [`resolve_target`] 按项目 / 系统目录决定，与本函数无关。
fn analysis_db_path() -> Option<std::path::PathBuf> {
    match engine::migration::get_global_duckdb_path() {
        Ok(path) => Some(path),
        Err(e) => {
            warn!("[secret] 无法定位旧全局库路径，跳过 Secret 联动: {e}");
            None
        }
    }
}

/// 解析 Secret 目标：`(数据库文件, Secret 落盘目录)`。
///
/// **目录随分析引擎的根走**（2026-12-10 刀 5）：引擎的 `secret_directory` 由
/// `DuckDbScope::Engine { project }` 设成 `<项目>/.RSmeta/secrets/engine`，所以引擎侧
/// 注册的凭据也必须写这里，否则就是 2026-11 那次"注册成功、挂载说找不到凭据"的翻版。
///
/// 项目根从 `target`（`<root>/.RSmeta/analytics.duckdb`）反推；推不出来（无项目 /
/// 全局侧老路径）才退回 `{system}/secrets`——那是**过渡退路**，无项目时引擎自己也是
/// 系统目录（`DuckDbScope::System`），两边仍然对齐。
///
/// `target` 仍决定**归属库**（语义 / 日志用）：`None` = 过渡期的全局路径。
/// 项目级 `.RSmeta/secrets/connections/<id>` 归**用户连接库**，不是这里。
fn resolve_target(
    target: Option<&std::path::Path>,
) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let db = match target {
        Some(db) => db.to_path_buf(),
        None => analysis_db_path()?,
    };
    // 项目根反推得出来 → 用该项目的引擎凭据目录（与引擎 `SET secret_directory` 同一处）。
    if let Some(root) = shared::duckdb_root::project_root_of(&db) {
        let dir = paths::ProjectPaths::new(&root).secrets_engine_dir();
        return Some((db, dir));
    }
    let dir = engine::migration::get_secrets_dir().ok()?;
    Some((db, dir))
}

/// 该驱动类型是否有对应的 DuckDB 扩展（本地加速 / 联邦扫描可用）。
///
/// 门控依据（用户规则 2026-10-03）：Secret 注册**只按是否有对应扩展**放行——
/// 实现与唯一来源在 `engine::duckdb::accel::AccelKind::has_federable_extension`
/// （mysql / postgres / sqlite 有官方 scanner 扩展，oracle 走社区扩展；
/// **duckdb 文件源无扩展 → 默认不注册**；未知类型同样不注册）。
pub fn has_federable_extension(db_type: &str) -> bool {
    engine::duckdb::accel::AccelKind::has_federable_extension(db_type)
}

/// 连接作用域 → 本地加速实例（目标分析库）。
///
/// 用户规则（2026-10-03）：本地加速使用的实例是**项目的分析库**——
/// 有项目时 `G_` 与 `P_` 一视同仁落到 `{项目}/.RSmeta/analytics.duckdb`；
/// 无项目时 `P_` 明确 `None`（不静默写错位置），`G_` 返回旧全局路径仅作归属标签
/// （全局 DuckDB 库已退役，文件不存在也不打开）。
/// 与身份指纹的域隔离同源（项目侧归项目域）。
pub fn analysis_db_for_scope(
    conn_id: &str,
    project_path: Option<&str>,
) -> Option<std::path::PathBuf> {
    // 2026-12-10（刀 5）：引擎侧凭据目录是**项目级**的，所以有项目时 `G_` 与 `P_` 都落到
    // 当前项目的分析库（用户已接受"`G_` 凭据在 N 个项目里各存一份、轮换不同步时给提示"）。
    // 无项目时：`P_` 明确 `None`（不静默写错位置）；`G_` 退回旧全局路径——那条路上引擎
    // 自己也是系统目录（`DuckDbScope::System`），两边一致。
    if let Some(path) = project_path {
        return Some(
            engine::persistence::project_db::ProjectDatabaseManager::analysis_db_path(
                std::path::Path::new(path),
            ),
        );
    }
    if engine::persistence::id_prefix::uses_project_storage(conn_id) {
        return None;
    }
    analysis_db_path()
}

/// 门控注册（**统一入口**）：有对应 DuckDB 扩展才注册，项目 / 全局同规则。
///
/// 规则（2026-11-27 解耦 `use_duckdb_fed` 后）：
/// 1. **能力判据**：驱动有没有对应 DuckDB 扩展（[`has_federable_extension`]）——
///    它代替了原来「开关是否打开」这一条；
/// 2. **要不要用它当源**是另一件事，看项目意图清单（`analysis_sources`），与 Secret 无关
///    （Secret 只是内存凭据，注册了不挂也无副作用）；
/// 3. `target` 由调用方按作用域传入（[`analysis_db_for_scope`]），失败仅告警不影响连接。
pub fn ensure_secret_registered_gated(
    target: Option<&std::path::Path>,
    conn_id: &str,
    db_type: &str,
    url: &str,
) {
    if !has_federable_extension(db_type) {
        tracing::info!(
            "[secret] 连接 {}（{db_type}）无对应 DuckDB 扩展，跳过 Secret 注册",
            conn_id
        );
        return;
    }
    ensure_secret_registered_at(target, conn_id, db_type, url);
}

/// 门控 + 指定目录（测试 / 多环境隔离用）。
pub fn ensure_secret_registered_gated_in_dir(
    dir: &std::path::Path,
    conn_id: &str,
    db_type: &str,
    url: &str,
) {
    if !has_federable_extension(db_type) {
        tracing::info!(
            "[secret] 连接 {}（{db_type}）无对应 DuckDB 扩展，跳过 Secret 注册",
            conn_id
        );
        return;
    }
    ensure_secret_registered_in_dir(dir, conn_id, db_type, url);
}

/// 会话级 Secret 注册（可指定归属库；`None` = 走旧全局路径的归属标签，目录仍按项目/系统定）。
///
/// Secret 以 `PERSISTENT` 方式落盘到 `{system}/secrets`（跨会话可用，会话读的也是这一处）；
/// `target` 只决定归属库，**不再决定目录**——需要隔离目录的测试请直接用
/// [`SecretManager::open_with_dir`]。
pub fn ensure_secret_registered_at(
    target: Option<&std::path::Path>,
    conn_id: &str,
    db_type: &str,
    url: &str,
) {
    let Some((_db, dir)) = resolve_target(target) else {
        return;
    };
    ensure_secret_registered_in_dir(&dir, conn_id, db_type, url);
}

/// 指定落盘目录的注册（测试 / 多环境隔离用；产品路径请走
/// [`ensure_secret_registered_gated`]）。
pub fn ensure_secret_registered_in_dir(
    dir: &std::path::Path,
    conn_id: &str,
    db_type: &str,
    url: &str,
) {
    if secret_type_of(db_type).is_none() {
        return; // 非联邦目标类型不注册
    }
    match SecretManager::open_with_dir(dir, Some(dir))
        .and_then(|mgr| register_connection_secret(&mgr, conn_id, db_type, url))
    {
        Ok(()) => tracing::info!(
            "[secret] 已为连接 {} 注册 DuckDB Secret（联邦加速可用）",
            conn_id
        ),
        Err(e) => warn!(
            "[secret] 连接 {} 的 Secret 注册跳过（不影响连接）: {}",
            conn_id, e
        ),
    }
}

/// 删除连接时注销 Secret（可指定目标库；`None` = 走旧全局路径的归属标签）。
///
/// 未注册过（未开启联邦加速）返回 false，不视为失败。
///
/// 收尾（2026-12-08）：早期还有一个不带 `target` 的同义包装 `remove_connection_secret`，
/// 全仓无调用方（删除路径一律走本函数并显式传作用域目标），已删——两个入口只会在
/// "该删哪个库的 Secret"上产生分歧。
pub fn remove_connection_secret_at(target: Option<&std::path::Path>, conn_id: &str) -> bool {
    let Some((_db, dir)) = resolve_target(target) else {
        return false;
    };
    remove_connection_secret_in_dir(&dir, conn_id)
}

/// 指定落盘目录的注销（测试 / 多环境隔离用）。
pub fn remove_connection_secret_in_dir(dir: &std::path::Path, conn_id: &str) -> bool {
    let name = sanitize_secret_name(conn_id);
    match SecretManager::open_with_dir(dir, Some(dir)).and_then(|mgr| mgr.remove(&name)) {
        Ok(()) => {
            tracing::info!("[secret] 已移除连接 {} 的 DuckDB Secret", conn_id);
            true
        }
        Err(SecretError::NotFound(_)) => false,
        Err(e) => {
            warn!("[secret] 连接 {} 的 Secret 移除失败: {}", conn_id, e);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_full_url() {
        let p = parse_connection_url("postgres://admin:p%40ss@db.example.com:5432/market")
            .expect("parse ok");
        assert_eq!(p.scheme, "postgres");
        assert_eq!(p.user, "admin");
        assert_eq!(p.password, "p@ss", "百分号编码应解码后再注册");
        assert_eq!(p.host, "db.example.com");
        assert_eq!(p.port, 5432);
        assert_eq!(p.database, "market");
    }

    #[test]
    fn test_parse_without_creds() {
        let p = parse_connection_url("mysql://10.0.0.1:3306/orders").expect("parse ok");
        assert_eq!(p.user, "");
        assert_eq!(p.password, "");
        assert_eq!(p.host, "10.0.0.1");
        assert_eq!(p.port, 3306);
        assert_eq!(p.database, "orders");
    }

    #[test]
    fn test_parse_file_db() {
        let p = parse_connection_url("duckdb:///data/analytics.duckdb").expect("parse ok");
        assert_eq!(p.scheme, "duckdb");
        assert_eq!(p.host, "");
        assert_eq!(p.database, "data/analytics.duckdb");
    }

    #[test]
    fn test_db_type_mapping() {
        assert_eq!(db_type_to_secret_type("postgres"), Some("POSTGRES"));
        assert_eq!(db_type_to_secret_type("PostgreSQL"), Some("POSTGRES"));
        assert_eq!(db_type_to_secret_type("mysql"), Some("MYSQL"));
        // MariaDB 走 MySQL 协议：同一个 Secret 类型
        assert_eq!(db_type_to_secret_type("mariadb"), Some("MYSQL"));
        assert_eq!(db_type_to_secret_type("oracle"), None);
        // 本地文件源无 Secret 概念：不映射、不尝试注册（避免引擎报 Secret type 不存在）
        assert_eq!(db_type_to_secret_type("sqlite"), None);
        assert_eq!(db_type_to_secret_type("duckdb"), None);
    }

    /// 驱动 id → Secret 类型的归一：族 id 走快路径，未命中（驱动 id / 未知值）查驱动目录。
    ///
    /// 回退分支用注入的查找函数钉死：真实目录查的是 `<data>/system/global.db`，
    /// 那份库在测试里是**进程间共享的遗留产物**（别的用例跑过就可能有驱动行），
    /// 拿它当断言前提会随跑序变红。
    #[test]
    fn test_secret_type_of_falls_back_to_driver_catalog() {
        // 快路径：不读库，与环境无关
        assert_eq!(secret_type_of("postgresql"), Some("POSTGRES"));
        assert_eq!(secret_type_of("MYSQL"), Some("MYSQL"));
        // 目录不可用：`mysql_native` 无法归一 → None（调用方不注册，且不会静默注册错类型）
        assert_eq!(secret_type_of_with("mysql_native", |_| None), None);
        assert_eq!(secret_type_of_with("oracle", |_| None), None);
        // 目录可用：按驱动所属族归一（这才是回退分支的正向契约）
        assert_eq!(
            secret_type_of_with("mysql_native", |_| Some("mysql".to_string())),
            Some("MYSQL")
        );
        assert_eq!(
            secret_type_of_with("postgres_native", |_| Some("postgres".to_string())),
            Some("POSTGRES")
        );
        // 目录给出的是本地文件族：仍不映射——sqlite / duckdb 没有 Secret 类型
        assert_eq!(
            secret_type_of_with("sqlite_native", |_| Some("sqlite".to_string())),
            None
        );
    }

    #[test]
    fn test_register_postgres_secret_roundtrip() {
        // 隔离存储目录：不触碰 DuckDB 默认 Secret 存储（用户主目录）。
        let dir = std::env::temp_dir().join(format!("rds_secret_rt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let mgr =
            SecretManager::open_with_dir(dir.join("store.duckdb"), Some(&dir.join("secrets")))
                .expect("open isolated store");
        register_connection_secret(
            &mgr,
            "conn-001",
            "postgres",
            "postgres://admin:secret@localhost:5432/market",
        )
        .unwrap();
        let list = mgr.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].secret_type.to_uppercase(), "POSTGRES");
        // 名称净化：conn-001 → conn_001
        assert_eq!(list[0].name, "conn_001");
        drop(mgr);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_secret_name_sanitize() {
        assert_eq!(sanitize_secret_name("conn-001"), "conn_001");
        assert_eq!(sanitize_secret_name("连接 01"), "___01");
        assert_eq!(sanitize_secret_name(""), "conn");
        // DuckDB 未加引号的标识符折叠为小写，净化统一小写避免回读不一致。
        assert_eq!(sanitize_secret_name("G_conn_Demo"), "g_conn_demo");
    }

    // ===== 2026-10-03 门控规则（用户拍板：按扩展门控 + 作用域分析库 + 默认不注册）=====

    #[test]
    fn test_has_federable_extension_by_scanner_extensions() {
        // 有对应 DuckDB 扩展 → 可注册（本地加速 / 联邦扫描可用）
        assert!(has_federable_extension("mysql"));
        assert!(has_federable_extension("postgres"));
        assert!(has_federable_extension("sqlite"));
        assert!(
            has_federable_extension("postgres_native"),
            "驱动 id 也应归一"
        );
        // duckdb 文件源：内核自带能力、无扩展 → 默认不注册
        assert!(!has_federable_extension("duckdb"));
        // 未知 / 无法联邦的类型 → 不注册
        assert!(!has_federable_extension("mongo"));
        assert!(!has_federable_extension(""));
    }

    #[test]
    fn test_analysis_db_for_scope_routes_by_domain() {
        // 无项目：G_ 退回旧全局路径，P_ 明确 None（不静默写错位置）
        assert!(analysis_db_for_scope("G_conn_prod", None).is_some());
        assert!(analysis_db_for_scope("P_conn_x", None).is_none());
        // 有项目：两侧都落该项目分析库 {项目}/.RSmeta/analytics.duckdb
        for id in ["P_conn_a1b2c3d4", "G_conn_prod"] {
            let p = analysis_db_for_scope(id, Some("C:/proj/rds-demo")).expect("项目路径存在");
            assert!(
                p.ends_with(".RSmeta\\analytics.duckdb") || p.ends_with(".RSmeta/analytics.duckdb"),
                "{id} 应落项目分析库：{}",
                p.display()
            );
        }
    }

    /// 引擎的 `secret_directory` 是项目级的（刀 5），所以凭据目录必须跟着项目根走；
    /// 只有推不出项目时（无项目 / 全局侧老路径）才退回系统目录。
    #[test]
    fn test_resolve_target_follows_project_engine_secret_dir() {
        let project = resolve_target(Some(std::path::Path::new(
            "C:/proj/rds-demo/.RSmeta/analytics.duckdb",
        )))
        .expect("项目侧目标应可解析");
        let expected =
            paths::ProjectPaths::new(std::path::Path::new("C:/proj/rds-demo")).secrets_engine_dir();
        assert_eq!(project.1, expected, "项目侧必须写项目引擎凭据目录");
        assert!(
            project.0.ends_with("analytics.duckdb"),
            "归属库不变：{}",
            project.0.display()
        );

        // 形状不对（不是 <root>/.RSmeta/analytics.duckdb）→ 退回系统目录
        let odd = resolve_target(Some(std::path::Path::new("C:/proj/shared.duckdb")))
            .expect("目标仍可解析");
        let system = engine::migration::get_secrets_dir().expect("系统 Secret 目录可定位");
        assert_eq!(odd.1, system, "推不出项目时应退回系统目录");
    }
}
