//! 用户连接侧的扩展策略（`connection_extensions.policy`）
//!
//! 与分析引擎那份 policy 是两个问题，只是住在同一个页面：
//!
//! | | 分析引擎（`engine_extensions.policy`） | 用户连接（本文件） |
//! | --- | --- | --- |
//! | 管谁 | 项目的分析库能不能把某个源挂上来 | 用户自己的 DuckDB 连接建连时自动 `LOAD` 什么 |
//! | 语义 | 能力是否被**本项目启用** | 允许 + **指纹已登记**才加载 |
//!
//! 默认全关（`auto_load = false`）是有意的：项目目录里的扩展字节可能是他人带进来的，
//! 「默认不装」是唯一站得住的默认值。界面上的开关就是这一份的唯一写入口——
//! 没有它，用户只能手改 TOML。

use std::path::Path;

use paths::ProjectPaths;
use rds_store::duckdb_policy::ConnectionExtensionsPolicy;

/// 一次读取的结果（`declared = false` 表示该策略文件还不存在，值是随包默认）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionPolicyView {
    /// 策略文件是否存在（不存在 = 未表态，展示默认值但不落盘）
    pub declared: bool,
    /// 建连时是否自动加载白名单内的扩展
    pub auto_load: bool,
    /// 白名单（扩展名）
    pub allow: Vec<String>,
    /// 加载前是否必须与已登记指纹一致
    pub require_sha256: bool,
    /// 已登记指纹的扩展数量（`files` 的条数）
    pub registered: usize,
}

impl ConnectionPolicyView {
    fn from_policy(policy: &ConnectionExtensionsPolicy, declared: bool) -> Self {
        let mut allow = policy.allow.clone();
        allow.sort();
        Self {
            declared,
            auto_load: policy.auto_load,
            allow,
            require_sha256: policy.require_sha256,
            registered: policy.files.len(),
        }
    }
}

/// 读本项目的用户连接扩展策略（只读，不落盘）
pub fn load_connection_policy(project: &Path) -> Result<ConnectionPolicyView, String> {
    let path = ProjectPaths::new(project).connection_extensions_policy();
    match rds_store::duckdb_policy::load_connection(&path) {
        Ok(Some(policy)) => Ok(ConnectionPolicyView::from_policy(&policy, true)),
        Ok(None) => Ok(ConnectionPolicyView::from_policy(
            &ConnectionExtensionsPolicy::default(),
            false,
        )),
        Err(error) => Err(format!(
            "读用户连接扩展策略失败（{}）：{error}（修好之前按「全关」处理）",
            path.display()
        )),
    }
}

/// 开关「建连时自动加载本项目白名单里的扩展」
///
/// 只动 `auto_load`：白名单与指纹登记不在这个开关里，避免「打开开关」被理解成
/// 「放行任意扩展」。返回写完之后重新读到的状态（界面据此刷新，不信自己的乐观值）。
pub fn set_connection_auto_load(
    project: &Path,
    auto_load: bool,
) -> Result<ConnectionPolicyView, String> {
    let path = ProjectPaths::new(project).connection_extensions_policy();
    ensure_policy_dir(&path)?;
    // 没有文件时从默认值起步再改开关：这样写出来的永远是完整策略，不是半个文件
    let mut policy = match rds_store::duckdb_policy::load_connection(&path) {
        Ok(Some(policy)) => policy,
        Ok(None) => ConnectionExtensionsPolicy::default(),
        Err(error) => {
            return Err(format!(
                "读用户连接扩展策略失败（{}）：{error}（不覆盖读不懂的文件）",
                path.display()
            ));
        }
    };
    policy.auto_load = auto_load;
    rds_store::duckdb_policy::save_connection(&path, &policy).map_err(|error| {
        format!(
            "写用户连接扩展策略失败（{}）：{error}",
            path.display()
        )
    })?;
    Ok(ConnectionPolicyView::from_policy(&policy, true))
}

// ---------- 白名单与指纹：项目扩展目录里躺着哪些字节 ----------

/// 项目扩展目录里的一个 `.duckdb_extension` 文件，以及它在策略里的地位
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionExtensionFile {
    /// 扩展名（文件名去掉 `.duckdb_extension` 后缀）
    pub name: String,
    /// 绝对路径
    pub file: std::path::PathBuf,
    /// 当前字节的指纹
    pub sha256: String,
    /// 字节数
    pub size: u64,
    /// 是否在本项目白名单里
    pub allowed: bool,
    /// 策略里登记的指纹（没登记为 `None`）
    pub registered_sha256: Option<String>,
}

impl ConnectionExtensionFile {
    /// 指纹是否与登记一致（没登记、或字节变了都不一致）
    pub fn fingerprint_ok(&self) -> bool {
        self.registered_sha256.as_deref() == Some(self.sha256.as_str())
    }
}

/// 列本项目扩展目录里的扩展文件，与策略逐条对上
///
/// 目录不存在返回空表（还没连过任何 DuckDB 连接是常态，不是错误）。
/// 这里不碰 `duckdb_extensions()`：连接侧扩展目录归用户连接自己管，
/// 引擎那边报的是系统级清单，两者不是一回事。
pub fn connection_extension_files(
    project: &Path,
) -> Result<Vec<ConnectionExtensionFile>, String> {
    let policy_path = ProjectPaths::new(project).connection_extensions_policy();
    let policy = match rds_store::duckdb_policy::load_connection(&policy_path) {
        Ok(policy) => policy.unwrap_or_default(),
        Err(error) => {
            return Err(format!(
                "读用户连接扩展策略失败（{}）：{error}",
                policy_path.display()
            ));
        }
    };
    let dir = ProjectPaths::new(project).duckdb_extensions_dir();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("读扩展目录失败（{}）：{error}", dir.display())),
    };

    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = extension_name_of(&path) else {
            continue;
        };
        // 允许与否只看名字：指纹算不出来不影响「这个扩展名在白名单里」这件事
        let allowed = policy.allows(&name);
        match super::sha256_of(&path) {
            Ok((sha256, size)) => files.push(ConnectionExtensionFile {
                allowed,
                registered_sha256: policy.files.get(&name).cloned(),
                name,
                file: path,
                sha256,
                size,
            }),
            // 单个文件读不动不该让整张表消失，但静默丢掉又会让用户以为文件不在：
            // 按名字保留一行，指纹位置写清原因，动作按钮照样可用（允许会失败并报原话）
            Err(error) => files.push(ConnectionExtensionFile {
                name,
                allowed,
                registered_sha256: None,
                sha256: format!("读取失败：{error}"),
                file: path,
                size: 0,
            }),
        }
    }
    files.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(files)
}

/// 允许一个扩展：写进白名单，并把**当前字节的指纹**登记进去
///
/// 指纹由这里自己算，不收调用方传进来的值：否则界面上的指纹与真正被登记的
/// 可以不是同一次读取的结果（TOCTOU），而这份策略的意义正是「字节没变过」。
pub fn allow_connection_extension(
    project: &Path,
    name: &str,
) -> Result<ConnectionPolicyView, String> {
    let dir = ProjectPaths::new(project).duckdb_extensions_dir();
    let file = dir.join(format!("{name}.duckdb_extension"));
    let (sha256, _) = super::sha256_of(&file).map_err(|error| {
        format!(
            "算扩展指纹失败（{}）：{error}（文件可能已被移走，重新读一次清单）",
            file.display()
        )
    })?;
    let policy_path = ProjectPaths::new(project).connection_extensions_policy();
    let mut policy = rds_store::duckdb_policy::load_connection(&policy_path)
        .map_err(|error| format!("读用户连接扩展策略失败（{}）：{error}", policy_path.display()))?
        .unwrap_or_default();
    policy.files.insert(name.to_string(), sha256);
    if !policy.allows(name) {
        policy.allow.push(name.to_string());
        policy.allow.sort();
    }
    ensure_policy_dir(&policy_path)?;
    rds_store::duckdb_policy::save_connection(&policy_path, &policy)
        .map_err(|error| format!("写用户连接扩展策略失败（{}）：{error}", policy_path.display()))?;
    Ok(ConnectionPolicyView::from_policy(&policy, true))
}

/// 撤销允许：白名单与指纹一起摘掉（留着旧指纹只会在下次登记时误导）
pub fn revoke_connection_extension(
    project: &Path,
    name: &str,
) -> Result<ConnectionPolicyView, String> {
    let policy_path = ProjectPaths::new(project).connection_extensions_policy();
    let mut policy = rds_store::duckdb_policy::load_connection(&policy_path)
        .map_err(|error| format!("读用户连接扩展策略失败（{}）：{error}", policy_path.display()))?
        .unwrap_or_default();
    policy.allow.retain(|item| item != name);
    policy.files.remove(name);
    ensure_policy_dir(&policy_path)?;
    rds_store::duckdb_policy::save_connection(&policy_path, &policy)
        .map_err(|error| format!("写用户连接扩展策略失败（{}）：{error}", policy_path.display()))?;
    Ok(ConnectionPolicyView::from_policy(&policy, true))
}

fn ensure_policy_dir(policy_path: &Path) -> Result<(), String> {
    let Some(parent) = policy_path.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("建策略目录失败（{}）：{error}", parent.display()))
}

// ---------- 建连时的真门：指纹必须与磁盘对得上 ----------

/// 建连时该 `LOAD` 什么、以及每条没进名单的原因
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnectionLoadPlan {
    /// 真的要 `LOAD` 的扩展名（保持策略里的声明顺序）
    pub load: Vec<String>,
    /// 没进名单的：`(扩展名, 原因原话)`
    pub skipped: Vec<(String, String)>,
}

/// 把策略翻成「这一次建连到底加载什么」
///
/// `ConnectionExtensionsPolicy::permits` 只回答「允许 + 指纹**已登记**」，它看不到磁盘；
/// 而这份策略的意义是「字节没变过」。所以这里补上真正的那一步：按项目扩展目录里
/// 当下的字节算 sha256，与登记值逐条比。
///
/// 三种不进名单的情况都带原因（连不上不是错误，但用户得知道为什么没加载）：
/// - 没登记指纹（`require_sha256 = true` 时）；
/// - 文件不在扩展目录里（`LOAD` 一个不在目录里的名字只会失败）；
/// - 指纹与登记不符（文件被替换过）。
pub fn plan_connection_extensions(
    project: &Path,
    policy: &ConnectionExtensionsPolicy,
) -> ConnectionLoadPlan {
    let mut plan = ConnectionLoadPlan::default();
    if !policy.auto_load {
        return plan;
    }
    let dir = ProjectPaths::new(project).duckdb_extensions_dir();
    for name in policy.allow.iter() {
        if policy.require_sha256 && !policy.files.contains_key(name) {
            plan.skipped
                .push((name.clone(), "未登记指纹：先在插件管理页「允许」一次".into()));
            continue;
        }
        let file = dir.join(format!("{name}.duckdb_extension"));
        match super::sha256_of(&file) {
            Ok((sha256, _)) => {
                let expected = policy.files.get(name);
                let matches = match expected {
                    Some(expected) => &sha256 == expected,
                    None => true,
                };
                if policy.require_sha256 && !matches {
                    plan.skipped.push((
                        name.clone(),
                        "指纹与登记不符：文件被替换过，重新「允许」一次即可放行".into(),
                    ));
                } else {
                    plan.load.push(name.clone());
                }
            }
            Err(_) => plan.skipped.push((
                name.clone(),
                format!("文件不在扩展目录（{}）", file.display()),
            )),
        }
    }
    plan
}

/// `xxx.duckdb_extension` → `xxx`；别的文件一律不算扩展
fn extension_name_of(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let stem = name.strip_suffix(".duckdb_extension")?;
    (!stem.is_empty()).then(|| stem.to_string())
}

#[cfg(test)]
mod tests {
    use super::{load_connection_policy, set_connection_auto_load};
    use rds_store::duckdb_policy::ConnectionExtensionsPolicy;

    fn temp_project(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rds-conn-policy-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("建临时项目");
        dir
    }

    #[test]
    fn missing_file_reads_as_defaults_without_writing() {
        let dir = temp_project("default");
        let view = load_connection_policy(&dir).expect("读默认");
        assert!(!view.declared, "文件不存在时不该声称已表态");
        assert!(!view.auto_load, "默认不自动装：项目目录里的字节可能是他人带进来的");
        assert!(view.allow.is_empty() && view.registered == 0);

        let policy_path = paths::ProjectPaths::new(&dir).connection_extensions_policy();
        assert!(!policy_path.exists(), "只读不该顺手落盘");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn toggling_auto_load_keeps_allow_and_fingerprints() {
        let dir = temp_project("toggle");
        let policy_path = paths::ProjectPaths::new(&dir).connection_extensions_policy();
        std::fs::create_dir_all(policy_path.parent().expect("父目录")).expect("建目录");
        // 已经登记过一个扩展：开关切换不能把它冲掉
        let mut seeded = ConnectionExtensionsPolicy::default();
        seeded.allow = vec!["json".to_string()];
        seeded.files.insert("json".to_string(), "deadbeef".to_string());
        rds_store::duckdb_policy::save_connection(&policy_path, &seeded).expect("写种子");

        let view = set_connection_auto_load(&dir, true).expect("打开开关");
        assert!(view.auto_load && view.declared);
        assert_eq!(view.allow, vec!["json".to_string()], "白名单不该被开关冲掉");
        assert_eq!(view.registered, 1, "指纹登记不该被开关冲掉");
        assert!(view.require_sha256, "指纹校验的默认值要保留");

        // 关回去：仍然保留白名单与指纹
        let back = set_connection_auto_load(&dir, false).expect("关掉开关");
        assert!(!back.auto_load);
        assert_eq!(back.allow, vec!["json".to_string()]);
        assert_eq!(back.registered, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_file_is_not_overwritten() {
        let dir = temp_project("broken");
        let policy_path = paths::ProjectPaths::new(&dir).connection_extensions_policy();
        std::fs::create_dir_all(policy_path.parent().expect("父目录")).expect("建目录");
        std::fs::write(&policy_path, "auto_load = ").expect("写坏文件");

        assert!(
            load_connection_policy(&dir).is_err(),
            "读不懂的策略要报错，不能静默当成默认值"
        );
        assert!(
            set_connection_auto_load(&dir, true).is_err(),
            "读不懂的策略不许被覆盖"
        );
        assert_eq!(
            std::fs::read_to_string(&policy_path).expect("读回"),
            "auto_load = ",
            "失败路径不该改动原文件"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn seed_extension(project: &std::path::Path, name: &str, bytes: &[u8]) {
        let dir = paths::ProjectPaths::new(project).duckdb_extensions_dir();
        std::fs::create_dir_all(&dir).expect("建扩展目录");
        std::fs::write(dir.join(format!("{name}.duckdb_extension")), bytes).expect("写扩展");
    }

    #[test]
    fn listing_shows_files_and_their_policy_state() {
        let dir = temp_project("list");
        seed_extension(&dir, "json", b"json-bytes");
        seed_extension(&dir, "sqlite_scanner", b"sqlite-bytes");
        // 非扩展文件不该入表
        let ext_dir = paths::ProjectPaths::new(&dir).duckdb_extensions_dir();
        std::fs::write(ext_dir.join("README.txt"), b"x").expect("写杂项");

        let empty = load_connection_policy(&dir).expect("读默认");
        assert_eq!(empty.registered, 0);

        let files = super::connection_extension_files(&dir).expect("列文件");
        assert_eq!(
            files.iter().map(|file| file.name.as_str()).collect::<Vec<_>>(),
            vec!["json", "sqlite_scanner"],
            "按名字排序，杂项文件不入表"
        );
        assert!(files.iter().all(|file| !file.allowed && !file.fingerprint_ok()));
        assert!(files.iter().all(|file| file.size > 0 && !file.sha256.is_empty()));

        // 允许一个：白名单 + 指纹都写上，另一个不受影响
        let view = super::allow_connection_extension(&dir, "json").expect("允许");
        assert_eq!(view.allow, vec!["json".to_string()]);
        assert_eq!(view.registered, 1);

        let files = super::connection_extension_files(&dir).expect("再列");
        let json = files.iter().find(|file| file.name == "json").expect("json");
        assert!(json.allowed && json.fingerprint_ok(), "允许后指纹应已登记且一致");
        let sqlite = files
            .iter()
            .find(|file| file.name == "sqlite_scanner")
            .expect("sqlite");
        assert!(!sqlite.allowed && !sqlite.fingerprint_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn allow_records_the_bytes_it_actually_read() {
        let dir = temp_project("allow");
        seed_extension(&dir, "json", b"first");
        super::allow_connection_extension(&dir, "json").expect("允许");
        let registered = load_connection_policy(&dir).expect("读回").registered;
        assert_eq!(registered, 1);
        let stored = rds_store::duckdb_policy::load_connection(
            &paths::ProjectPaths::new(&dir).connection_extensions_policy(),
        )
        .expect("读策略")
        .expect("已写")
        .files;
        let expected = super::super::sha256_of(
            &paths::ProjectPaths::new(&dir)
                .duckdb_extensions_dir()
                .join("json.duckdb_extension"),
        )
        .expect("sha");
        assert_eq!(
            stored.get("json"),
            Some(&expected.0),
            "登记的指纹必须是这条文件当下的指纹"
        );

        // 字节被换掉后：仍在白名单，但指纹对不上，这是「会被拦下」的状态
        seed_extension(&dir, "json", b"second");
        let files = super::connection_extension_files(&dir).expect("列");
        let json = files.iter().find(|file| file.name == "json").expect("json");
        assert!(json.allowed, "换字节不该把白名单里的名字摘掉");
        assert!(!json.fingerprint_ok(), "但指纹必须对不上，加载前会被拦");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn revoke_drops_name_and_fingerprint() {
        let dir = temp_project("revoke");
        seed_extension(&dir, "json", b"bytes");
        super::allow_connection_extension(&dir, "json").expect("允许");
        let view = super::revoke_connection_extension(&dir, "json").expect("撤销");
        assert!(view.allow.is_empty(), "撤销要把名字摘掉");
        assert_eq!(view.registered, 0, "旧指纹也要清掉，否则下次登记会误导");
        assert!(view.declared, "撤销不删策略文件本身");

        let files = super::connection_extension_files(&dir).expect("列");
        let json = files.iter().find(|file| file.name == "json").expect("json");
        assert!(!json.allowed && json.registered_sha256.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn allow_on_missing_file_errors_and_writes_nothing() {
        let dir = temp_project("ghost");
        assert!(
            super::allow_connection_extension(&dir, "json").is_err(),
            "文件不在就不该登记一个不存在的指纹"
        );
        let policy_path = paths::ProjectPaths::new(&dir).connection_extensions_policy();
        assert!(!policy_path.exists(), "失败路径不落盘");

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn policy_with(names: &[&str]) -> ConnectionExtensionsPolicy {
        ConnectionExtensionsPolicy {
            auto_load: true,
            allow: names.iter().map(|name| name.to_string()).collect(),
            ..ConnectionExtensionsPolicy::default()
        }
    }

    /// 建连那份名单必须比对磁盘：`permits` 只看「登记过」，看不出字节变了
    #[test]
    fn load_plan_verifies_bytes_not_just_registration() {
        let dir = temp_project("plan");
        seed_extension(&dir, "postgres_scanner", b"pg-1");
        seed_extension(&dir, "sqlite_scanner", b"sqlite-1");
        super::allow_connection_extension(&dir, "postgres_scanner").expect("允许 pg");
        super::allow_connection_extension(&dir, "sqlite_scanner").expect("允许 sqlite");
        // 「允许」不管开关：这两个动作是分开的，这里显式打开
        super::set_connection_auto_load(&dir, true).expect("打开自动加载");
        let policy = rds_store::duckdb_policy::load_connection(
            &paths::ProjectPaths::new(&dir).connection_extensions_policy(),
        )
        .expect("读策略")
        .expect("已写");

        let plan = super::plan_connection_extensions(&dir, &policy);
        assert_eq!(
            plan.load,
            vec!["postgres_scanner".to_string(), "sqlite_scanner".to_string()],
            "指纹一致的两条都放行"
        );
        assert!(plan.skipped.is_empty());

        // 换掉其中一个的字节：仍在白名单、指纹也「登记过」，但必须被拦
        seed_extension(&dir, "sqlite_scanner", b"sqlite-2");
        let plan = super::plan_connection_extensions(&dir, &policy);
        assert_eq!(plan.load, vec!["postgres_scanner".to_string()]);
        assert_eq!(plan.skipped.len(), 1);
        assert_eq!(plan.skipped[0].0, "sqlite_scanner");
        assert!(
            plan.skipped[0].1.contains("指纹与登记不符"),
            "原因要写清是字节变了：{}",
            plan.skipped[0].1
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_plan_skips_unregistered_and_missing() {
        let dir = temp_project("plan-skip");
        seed_extension(&dir, "json", b"json-1");
        // 白名单里有两条：一条没登记指纹，一条文件根本不在
        let mut policy = policy_with(&["json", "iceberg"]);
        policy.files.insert("iceberg".into(), "deadbeef".into());

        let plan = super::plan_connection_extensions(&dir, &policy);
        assert!(plan.load.is_empty(), "没登记指纹 / 文件不在都不该加载");
        assert_eq!(plan.skipped.len(), 2);
        assert!(
            plan.skipped.iter().any(|(name, why)| name == "json" && why.contains("未登记指纹")),
            "{:?}",
            plan.skipped
        );
        assert!(
            plan.skipped
                .iter()
                .any(|(name, why)| name == "iceberg" && why.contains("文件不在")),
            "{:?}",
            plan.skipped
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_plan_respects_auto_load_and_loose_fingerprints() {
        let dir = temp_project("plan-loose");
        seed_extension(&dir, "json", b"json-1");

        // 开关关着：白名单里有也不加载，且不算「跳过」（用户没要求）
        let mut off = policy_with(&["json"]);
        off.auto_load = false;
        let plan = super::plan_connection_extensions(&dir, &off);
        assert!(plan.load.is_empty() && plan.skipped.is_empty());

        // 显式关掉指纹校验：只要文件在就加载（用户明确承担了这个风险）
        let loose = ConnectionExtensionsPolicy {
            auto_load: true,
            allow: vec!["json".into()],
            require_sha256: false,
            files: Default::default(),
        };
        let plan = super::plan_connection_extensions(&dir, &loose);
        assert_eq!(plan.load, vec!["json".to_string()]);

        // 但关掉指纹校验不等于关掉「文件必须在」：LOAD 一个不存在的名字只会失败
        let loose_missing = ConnectionExtensionsPolicy {
            auto_load: true,
            allow: vec!["iceberg".into()],
            require_sha256: false,
            files: Default::default(),
        };
        let plan = super::plan_connection_extensions(&dir, &loose_missing);
        assert!(plan.load.is_empty());
        assert_eq!(plan.skipped.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}