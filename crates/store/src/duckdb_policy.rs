//! DuckDB 扩展策略（policy）文件的读写。
//!
//! 两个文件、两套语义，都放在项目的 `.RSmeta/duckdb/` 下（路径由
//! `paths::ProjectPaths` 给出，本模块不拼路径）：
//!
//! - `engine_extensions.policy`：**分析引擎**的能力白名单（字节在系统目录，
//!   全项目共用一份，policy 随项目走）；
//! - `connection_extensions.policy`：**用户连接库**的白名单 + 指纹 + 是否自动加载
//!   （字节也在项目目录）。
//!
//! 为什么放 `store`：engine 与 driver 都要读，而 driver 不能依赖 engine
//! （与 `duckdb_config` 同一理由）。
//!
//! **本模块只负责"读出来是什么"，不负责"因此加载什么"**：加载时机、指纹校验与
//! `LOAD` 语句的改造在后续刀里接线。没有文件 = 未表态（`None`），不在此处落盘；
//! 需要"缺则写默认"的地方显式调用 `ensure_*`。
//!
//! 设计出处：`docs/architecture/database/engine-project-root-and-parquet-assets.md` §5。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use shared::error::{CoreError, common_err};

use crate::duckdb_names;

/// 引擎侧默认白名单：与本仓随包分发的三个官方扩展一致
/// （`<RDS_HOME>/third_party/duckdb` 里只有 `mysql_scanner` / `postgres_scanner` / `sqlite_scanner`）。
///
/// **写的是真名**（`*_scanner`），不是 `mysql` 这类别名：真名才是 `duckdb_extensions()`、
/// 磁盘文件名与登记表共用的那一个名字（见 `duckdb_names`）。旧的 policy 文件里写别名也能读，
/// [`load_engine`] 会归一。
///
/// 社区扩展（`oracle_scanner` / `mssql`）不默认放开——它们要显式写进 policy，
/// 因为社区扩展的信任级别低于随包分发的字节。
pub const DEFAULT_ENGINE_ALLOW: &[&str] = &["mysql_scanner", "postgres_scanner", "sqlite_scanner"];

/// 引擎扩展策略：**允许哪些扩展**（能力），不涉及字节在哪。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineExtensionsPolicy {
    /// 允许在此项目的分析引擎里 `LOAD` 的扩展名（不带 `.duckdb_extension` 后缀）。
    pub allow: Vec<String>,
    /// 可选：把项目锁在某个扩展版本（形如 `v2.0.1`）；`None` = 跟随系统。
    ///
    /// 与系统实际版本不一致时不拒绝启动（用系统版本 + 警告），见方案 §10.2。
    pub pin: Option<String>,
}

impl Default for EngineExtensionsPolicy {
    fn default() -> Self {
        Self {
            allow: DEFAULT_ENGINE_ALLOW.iter().map(|s| s.to_string()).collect(),
            pin: None,
        }
    }
}

impl EngineExtensionsPolicy {
    /// 该扩展是否被本项目的引擎允许。
    ///
    /// 两边都归一到真名再比：老 policy 文件里写的 `mysql` 与新的 `mysql_scanner` 指同一个扩展。
    pub fn allows(&self, extension: &str) -> bool {
        let wanted = duckdb_names::canonical(extension);
        self.allow
            .iter()
            .any(|item| duckdb_names::canonical(item) == wanted)
    }
}

/// 用户连接扩展策略：白名单 + 指纹 + 自动加载开关。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConnectionExtensionsPolicy {
    /// 建立连接时是否自动加载 `allow` 里的扩展。
    ///
    /// 我们的实现是"显式校验指纹后再 `LOAD`"，不是 DuckDB 自己的 `autoload`：
    /// 用户感知是自动，机制可校验。默认关——项目目录里的字节可能是他人带进来的。
    pub auto_load: bool,
    /// 允许加载的扩展名。
    pub allow: Vec<String>,
    /// 磁盘文件必须与 `files` 里的登记指纹一致才加载（默认开）。
    pub require_sha256: bool,
    /// 扩展名 → sha256（安装时写入）。空 = 尚未登记任何字节。
    pub files: BTreeMap<String, String>,
}

impl Default for ConnectionExtensionsPolicy {
    fn default() -> Self {
        Self {
            auto_load: false,
            allow: Vec::new(),
            require_sha256: true,
            files: BTreeMap::new(),
        }
    }
}

impl ConnectionExtensionsPolicy {
    /// 该扩展是否被本项目允许。
    ///
    /// 与引擎侧同一套归一：policy 里可能留着用户手写的别名（`postgres`），
    /// 而挂载时拿到的名字来自 `duckdb_extensions()`（真名 `postgres_scanner`），
    /// 直接比字符串会让「用户明明写了」变成「没允许」。
    pub fn allows(&self, extension: &str) -> bool {
        let wanted = duckdb_names::canonical(extension);
        self.allow
            .iter()
            .any(|item| duckdb_names::canonical(item) == wanted)
    }

    /// 该扩展是否**可以加载**：在白名单内，且（若要求指纹）已登记。
    ///
    /// 只回答"策略是否放行"，指纹是否与磁盘一致由调用方在加载前比对。
    pub fn permits(&self, extension: &str) -> bool {
        if !self.allows(extension) {
            return false;
        }
        if !self.require_sha256 {
            return true;
        }
        let wanted = duckdb_names::canonical(extension);
        self.files
            .keys()
            .any(|name| duckdb_names::canonical(name) == wanted)
    }
}

// ---------- 引擎侧 ----------

/// 读引擎策略。文件不存在返回 `Ok(None)`（未表态），解析失败返回错误。
pub fn load_engine(path: &Path) -> Result<Option<EngineExtensionsPolicy>, CoreError> {
    let Some(text) = read_if_exists(path)? else {
        return Ok(None);
    };
    let mut policy: EngineExtensionsPolicy = toml::from_str(&text).map_err(|error| {
        common_err(format!("解析引擎扩展策略 {} 失败：{error}", path.display()))
    })?;
    policy.allow = normalize_names(policy.allow, path)?;
    Ok(Some(policy))
}

/// 写引擎策略（原子替换：同目录临时文件 + rename）。
///
/// 落盘前把 `allow` 归一到真名再校验：这样 policy 文件里永远只有一种写法，
/// 用户手写的别名也会被改成真名，不必等下次读的时候才解释。
pub fn save_engine(path: &Path, policy: &EngineExtensionsPolicy) -> Result<(), CoreError> {
    let mut normalized = policy.clone();
    normalized.allow = normalize_names(policy.allow.clone(), path)?;
    let text = toml::to_string_pretty(&normalized)
        .map_err(|error| common_err(format!("序列化引擎扩展策略失败：{error}")))?;
    write_atomic(path, &text)
}

/// 读引擎策略；文件不存在时**写入默认值**并返回它。
///
/// 默认白名单见 [`DEFAULT_ENGINE_ALLOW`]。已存在的文件不覆盖——用户改过的 policy
/// 不能被一次"确保存在"冲掉。
pub fn ensure_engine(path: &Path) -> Result<EngineExtensionsPolicy, CoreError> {
    if let Some(existing) = load_engine(path)? {
        return Ok(existing);
    }
    let policy = EngineExtensionsPolicy::default();
    save_engine(path, &policy)?;
    Ok(policy)
}

/// 把一个扩展**启用进**项目引擎策略（缺文件时先取默认值，再追加）。
///
/// 用途：挂源被策略层拦下时，界面上的「启用并继续」写的就是这里——它是
/// **项目级开关**的唯一写入口，写的是 allow 列表，不碰任何字节。
///
/// 三条约定：
/// - 幂等：已允许的扩展名不会重复追加（也不重排已有顺序）；
/// - 非法名字直接报错（`allow` 会进 `LOAD`，是不可信输入），且**不落盘**；
/// - 保留 `pin`：启用一个能力不改用户锁定的版本。
pub fn enable_engine(path: &Path, extension: &str) -> Result<EngineExtensionsPolicy, CoreError> {
    let mut policy = load_engine(path)?.unwrap_or_default();
    let validated = normalize_names(vec![extension.to_string()], path)?;
    let Some(name) = validated.into_iter().next() else {
        return Err(common_err(format!(
            "启用扩展失败：没给扩展名（策略文件 {}）",
            path.display()
        )));
    };
    if !policy.allows(&name) {
        policy.allow.push(name);
    }
    save_engine(path, &policy)?;
    Ok(policy)
}

// ---------- 用户连接侧 ----------

/// 读用户连接策略。文件不存在返回 `Ok(None)`。
pub fn load_connection(path: &Path) -> Result<Option<ConnectionExtensionsPolicy>, CoreError> {
    let Some(text) = read_if_exists(path)? else {
        return Ok(None);
    };
    let mut policy: ConnectionExtensionsPolicy = toml::from_str(&text).map_err(|error| {
        common_err(format!(
            "解析用户连接扩展策略 {} 失败：{error}",
            path.display()
        ))
    })?;
    policy.allow = normalize_names(policy.allow, path)?;
    Ok(Some(policy))
}

/// 写用户连接策略（原子替换：同目录临时文件 + rename）。
///
/// 与 [`save_engine`] 同样的约定：落盘前把 `allow` 与 `files` 的键都归一到真名，
/// 于是 policy 文件里只有一种写法，读的时候也不必再猜。
pub fn save_connection(path: &Path, policy: &ConnectionExtensionsPolicy) -> Result<(), CoreError> {
    let mut normalized = policy.clone();
    normalized.allow = normalize_names(policy.allow.clone(), path)?;
    normalized.files = policy
        .files
        .iter()
        .fold(BTreeMap::new(), |mut out, (name, sha)| {
            // 后写的覆盖先写的：同一扩展的两个写法只留最后一枚指纹
            out.insert(duckdb_names::canonical(name), sha.clone());
            out
        });
    let text = toml::to_string_pretty(&normalized)
        .map_err(|error| common_err(format!("序列化用户连接扩展策略失败：{error}")))?;
    write_atomic(path, &text)
}

/// 读用户连接策略；文件不存在时写入默认值（`auto_load = false`、空白名单、
/// `require_sha256 = true`）并返回。
pub fn ensure_connection(path: &Path) -> Result<ConnectionExtensionsPolicy, CoreError> {
    if let Some(existing) = load_connection(path)? {
        return Ok(existing);
    }
    let policy = ConnectionExtensionsPolicy::default();
    save_connection(path, &policy)?;
    Ok(policy)
}

// ---------- 公共 ----------

fn read_if_exists(path: &Path) -> Result<Option<String>, CoreError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(common_err(format!(
            "读取扩展策略 {} 失败：{error}",
            path.display()
        ))),
    }
}

/// 同目录临时文件 + rename：中途崩溃不会留下半截 policy。
fn write_atomic(path: &Path, text: &str) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            common_err(format!("建扩展策略目录 {} 失败：{error}", parent.display()))
        })?;
    }
    let tmp = tmp_path(path);
    std::fs::write(&tmp, text)
        .map_err(|error| common_err(format!("写扩展策略 {} 失败：{error}", tmp.display())))?;
    std::fs::rename(&tmp, path).map_err(|error| {
        let _ = std::fs::remove_file(&tmp);
        common_err(format!("替换扩展策略 {} 失败：{error}", path.display()))
    })
}

/// `engine_extensions.policy` → `engine_extensions.policy.tmp`（同目录，保证 rename 同卷）。
fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}

/// 去空白、去空项、去重（保序）、校验合法性，最后**归一到真名**。
///
/// 扩展名会进 `LOAD` 与会话设置，是**不可信输入**：只放行 `[a-z0-9_]`，
/// 其余整份文件报错而不是静默丢弃——用户改错一个字符应当看得见。
///
/// 归一在**校验之后**：先按用户写的原文验字符集（大小写混写、带分号的注入都要能报出来），
/// 再把别名换成真名（`mysql` → `mysql_scanner`），去重也按真名算。
fn normalize_names(raw: Vec<String>, path: &Path) -> Result<Vec<String>, CoreError> {
    let mut out: Vec<String> = Vec::with_capacity(raw.len());
    for item in raw {
        let name = item.trim();
        if name.is_empty() {
            continue;
        }
        let ok = name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !ok {
            return Err(common_err(format!(
                "扩展策略 {} 里的扩展名 \"{name}\" 非法：只允许小写字母、数字与下划线",
                path.display()
            )));
        }
        let canonical = duckdb_names::canonical(name);
        if !out.iter().any(|existing| existing == &canonical) {
            out.push(canonical);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rds-duckdb-policy-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建测试目录");
        dir
    }

    #[test]
    fn engine_policy_missing_is_none_and_ensure_writes_defaults() {
        let dir = temp_dir("engine-default");
        let path = dir.join("engine_extensions.policy");

        assert_eq!(load_engine(&path).expect("读缺失文件"), None);

        let policy = ensure_engine(&path).expect("写默认值");
        assert_eq!(
            policy.allow,
            vec!["mysql_scanner", "postgres_scanner", "sqlite_scanner"],
            "默认白名单落盘的是真名，不是 mysql/postgres/sqlite 别名"
        );
        assert_eq!(policy.pin, None);
        assert!(path.is_file(), "ensure 必须把默认 policy 落盘");
        assert!(
            !dir.join("engine_extensions.policy.tmp").exists(),
            "临时文件必须被 rename 掉"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn engine_policy_round_trips_and_ensure_does_not_overwrite() {
        let dir = temp_dir("engine-roundtrip");
        let path = dir.join("engine_extensions.policy");

        let written = EngineExtensionsPolicy {
            allow: vec!["httpfs".into(), "postgres_scanner".into()],
            pin: Some("v2.0.1".into()),
        };
        save_engine(&path, &written).expect("写");
        assert_eq!(load_engine(&path).expect("读"), Some(written.clone()));

        // 已存在时 ensure 不得覆盖用户改动
        assert_eq!(ensure_engine(&path).expect("ensure"), written);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn engine_policy_rejects_malformed_toml_with_path() {
        let dir = temp_dir("engine-bad");
        let path = dir.join("engine_extensions.policy");
        std::fs::write(&path, "allow = [\"mysql\"").expect("写坏文件");

        let error = load_engine(&path).expect_err("坏 TOML 必须报错");
        let text = error.to_string();
        assert!(
            text.contains("engine_extensions.policy"),
            "错误要带文件路径：{text}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 老 policy 文件写的是别名（`mysql` / `postgres` / `sqlite`）：读进来必须是真名，
    /// 且「允许 mysql」必须对 `mysql_scanner` 也成立（否则老项目升级后突然被拦）。
    #[test]
    fn legacy_alias_policy_reads_as_canonical() {
        let dir = temp_dir("legacy-alias");
        let path = dir.join("engine_extensions.policy");
        std::fs::write(
            &path,
            "allow = [\"mysql\", \"postgres\", \"sqlite\", \"excel\"]\n",
        )
        .expect("写老格式");

        let policy = load_engine(&path).expect("读").expect("有内容");
        assert_eq!(
            policy.allow,
            vec![
                "mysql_scanner",
                "postgres_scanner",
                "sqlite_scanner",
                "excel"
            ]
        );
        assert!(policy.allows("mysql_scanner"), "真名必须被允许");
        assert!(policy.allows("mysql"), "别名也必须被允许（同一扩展）");
        assert!(!policy.allows("oracle_scanner"), "没写的不能被放行");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn connection_policy_defaults_are_conservative() {
        let dir = temp_dir("conn-default");
        let path = dir.join("connection_extensions.policy");

        let policy = ensure_connection(&path).expect("写默认值");
        assert!(!policy.auto_load, "项目目录里的字节默认不自动加载");
        assert!(policy.allow.is_empty());
        assert!(policy.require_sha256, "默认要求指纹");
        assert!(policy.files.is_empty());
        assert_eq!(load_connection(&path).expect("读"), Some(policy));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn connection_policy_round_trips_files_map() {
        let dir = temp_dir("conn-roundtrip");
        let path = dir.join("connection_extensions.policy");

        let mut policy = ConnectionExtensionsPolicy {
            auto_load: true,
            allow: vec!["httpfs".into()],
            require_sha256: true,
            files: BTreeMap::new(),
        };
        policy.files.insert("httpfs".into(), "9f2c".repeat(16));

        save_connection(&path, &policy).expect("写");
        assert_eq!(load_connection(&path).expect("读"), Some(policy));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn connection_policy_matches_aliases_and_writes_real_names() {
        let dir = temp_dir("conn-alias");
        let path = dir.join("connection_extensions.policy");
        // 用户手写别名；指纹键也写成别名
        std::fs::write(
            &path,
            "allow = [\"postgres\"]\nfiles = { postgres = \"aa\" }\n",
        )
        .expect("写");

        let policy = load_connection(&path).expect("读").expect("有内容");
        assert!(policy.allows("postgres_scanner"), "真名必须命中别名白名单");
        assert!(policy.permits("postgres_scanner"), "指纹键同样按真名命中");
        assert!(!policy.permits("mysql"), "没登记的不能放行");

        // 写回后文件里只剩真名
        save_connection(&path, &policy).expect("写");
        let text = std::fs::read_to_string(&path).expect("再读");
        assert!(text.contains("postgres_scanner"), "落盘要归一：{text}");
        assert!(!text.contains("\"postgres\""), "别名不该再出现：{text}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn policy_rejects_illegal_extension_names() {
        let dir = temp_dir("bad-name");
        let path = dir.join("engine_extensions.policy");
        std::fs::write(&path, "allow = [\"mysql; DROP TABLE t\", \"Postgres\"]\n")
            .expect("写坏名字");

        let error = load_engine(&path).expect_err("非法扩展名必须报错");
        assert!(
            error.to_string().contains("mysql; DROP TABLE t"),
            "错误要点名非法项：{error}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enable_engine_appends_idempotently_and_keeps_pin() {
        let dir = temp_dir("enable");
        let path = dir.join("engine_extensions.policy");

        // 文件不存在：先取默认白名单，再追加
        let policy = enable_engine(&path, "oracle_scanner").expect("启用");
        assert!(policy.allows("oracle_scanner"));
        assert!(policy.allows("postgres"), "启用新能力不该把默认白名单冲掉");

        // 幂等：重复启用不产生第二行，也不重排
        let before = policy.allow.clone();
        let again = enable_engine(&path, "oracle_scanner").expect("重复启用");
        assert_eq!(again.allow, before, "重复启用必须幂等");

        // 保留 pin
        save_engine(
            &path,
            &EngineExtensionsPolicy {
                allow: vec!["postgres".into()],
                pin: Some("v2.0.1".into()),
            },
        )
        .expect("写");
        let pinned = enable_engine(&path, "oracle_scanner").expect("启用");
        assert_eq!(pinned.pin.as_deref(), Some("v2.0.1"), "启用能力不动版本锁");

        // 非法名字：报错且**不改文件**
        let snapshot = std::fs::read_to_string(&path).expect("读");
        assert!(
            enable_engine(&path, "pg; DROP TABLE t").is_err(),
            "非法扩展名必须报错"
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("再读"),
            snapshot,
            "校验失败时文件不能被改写"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn policy_dedupes_trims_and_canonicalizes_allow_list() {
        let dir = temp_dir("dedupe");
        let path = dir.join("engine_extensions.policy");
        std::fs::write(
            &path,
            "allow = [\"  mysql  \", \"mysql\", \"mysql_scanner\", \"\", \"sqlite\"]\n",
        )
        .expect("写");

        let policy = load_engine(&path).expect("读").expect("有内容");
        // 别名与真名归一到同一个真名后再去重：mysql / mysql_scanner 只能留一行
        assert_eq!(policy.allow, vec!["mysql_scanner", "sqlite_scanner"]);
        assert!(policy.allows("mysql"), "用户写别名也要命中");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
