//! DuckDB 扩展的**准入入口**（第 1 步：把散在三处的装扩展收敛到这里）
//!
//! ## 为什么要有这个模块
//!
//! 扩展装在三个地方、各拼一份 SQL、各写一份几乎逐字重复的错误文案：
//!
//! - `duckdb/accel.rs::install_and_load`（本地加速会话）
//! - `duckdb/federation/session.rs`（联邦会话，复用上面那个函数）
//! - `services/execution_service.rs::ensure_excel_extension`（XLSX 导出，且它已经是
//!   「先 LOAD、不得已才 INSTALL」的正确顺序，而 `accel` 是每次都 INSTALL）
//!
//! 三者都**不登记**：装完之后「这台机器上装了什么」只能靠扫扩展目录猜。
//!
//! ## 两条硬约定
//!
//! 1. **对外按「能力」说话，对内按「扩展名」记账**。调用点关心的是「我要不要能读
//!    xlsx」，不是「装 excel 还是 excel_scanner」；而登记的主键必须是
//!    `(扩展名, 内核版本, 平台)`——磁盘上那三个才算一个文件。
//! 2. **内核版本与平台不自己猜**，一律从 `duckdb_extensions()` 给出的 `install_path`
//!    里解析（形如 `<extensions>/v1.1.5/windows_amd64/excel.duckdb_extension`）。
//!    自己按 `cfg!(windows)` 拼平台串是猜的，DuckDB 的平台命名（`windows_amd64`）
//!    与 rustc 的 `x86_64-pc-windows-msvc` 不是一套东西。
//!
//! ## 与插件的关系
//!
//! 没有任何关系。扩展是进程内 dlopen 的单个文件，不进进程池、没有清单、没有贡献点、
//! 不走 checksums.json（宿主自己算 sha256）。两者只共享「全局装、项目引用」的心智。

use std::io::Read;
use std::path::{Path, PathBuf};

use duckdb::Connection;
use sha2::{Digest, Sha256};

mod activity;
mod connection;
mod inventory;
#[macro_use]
mod reconcile;
mod verify;

pub use activity::{ExtensionActivity, recent_activity, record_policy_change};
pub use connection::{
    ConnectionExtensionFile, ConnectionLoadPlan, ConnectionPolicyView, allow_connection_extension,
    connection_extension_files, install_connection_extension, load_connection_policy,
    plan_connection_extensions, revoke_connection_extension, set_connection_auto_load,
};
pub use inventory::{
    ExtensionDrift, ExtensionEntry, ExtensionInventory, ExtensionState, inventory,
};
pub use reconcile::{ReconcileAction, ReconcileOutcome, apply as reconcile_extension};
pub use verify::{VerifyOutcome, VerifyVerdict, verify};

/// 这台机器上某个能力**现在能不能直接用**（内核认已装，或本来就内置）。
///
/// 只读清单：不联网、不 `INSTALL`。加源向导用它决定 excel 组能不能选形态
/// （原型第 2B 节：没扩展时形态置灰，给「启用 excel 扩展」）。
pub fn ability_available(ability: ExtensionAbility) -> bool {
    inventory()
        .map(|inventory| {
            inventory
                .entries
                .iter()
                .any(|entry| entry.name == ability.extension() && entry.is_installed())
        })
        .unwrap_or(false)
}
/// 「我需要某个能力」——调用点只需要说这个，不用记扩展叫什么
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExtensionAbility {
    /// XLSX 导出 / 文件探测
    Excel,
    /// CSV / 文本的 `encoding` 参数（GBK、Big5 等非 UTF-8 码表）
    Encodings,
    /// MySQL 联邦扫描
    FederationMysql,
    /// PostgreSQL 联邦扫描
    FederationPostgres,
    /// SQLite 联邦扫描
    FederationSqlite,
    /// Oracle 联邦扫描（**社区扩展**）
    FederationOracle,
}

impl ExtensionAbility {
    /// 全部能力（界面列「本项目允许哪些能力」时按这一份走，不另抄一张表）
    pub const ALL: [ExtensionAbility; 6] = [
        Self::Excel,
        Self::Encodings,
        Self::FederationMysql,
        Self::FederationPostgres,
        Self::FederationSqlite,
        Self::FederationOracle,
    ];

    /// 该能力对应的 DuckDB 扩展**真名**（`INSTALL` / `LOAD` / 清单一律用它）
    ///
    /// 为什么是真名而不是 `mysql` 这类别名：`duckdb_extensions()` 的 `extension_name`、
    /// 磁盘文件名（`INSTALL` 时内核自己就把别名换掉了）、`.info` 文件名，三处都是真名。
    /// 用别名写登记表，就会出现「登记 `mysql`、磁盘 `mysql_scanner`」→ 被判成
    /// 「登记有、磁盘上没有文件」的假报警（2026-12-19 修）。真名在 SQL 里同样可用，
    /// 所以一条路走到黑即可，见 `rds_store::duckdb_names`。
    pub fn extension(self) -> &'static str {
        match self {
            Self::Excel => "excel",
            Self::Encodings => "encodings",
            Self::FederationMysql => "mysql_scanner",
            Self::FederationPostgres => "postgres_scanner",
            Self::FederationSqlite => "sqlite_scanner",
            Self::FederationOracle => "oracle_scanner",
        }
    }

    /// 从哪个仓库装：`None` = 官方仓库；`Some("community")` = `INSTALL … FROM community`
    pub fn repository(self) -> Option<&'static str> {
        match self {
            Self::FederationOracle => Some("community"),
            _ => None,
        }
    }

    /// 面向用户的来源口径（登记表 `source` 列）
    pub fn source(self) -> &'static str {
        if self.repository().is_some() {
            "community"
        } else {
            "official"
        }
    }

    /// 界面文案
    pub fn label(self) -> &'static str {
        match self {
            Self::Excel => "Excel 读写",
            Self::Encodings => "CSV 文本编码（encodings）",
            Self::FederationMysql => "MySQL 联邦扫描",
            Self::FederationPostgres => "PostgreSQL 联邦扫描",
            Self::FederationSqlite => "SQLite 联邦扫描",
            Self::FederationOracle => "Oracle 联邦扫描",
        }
    }
}

/// 一次成功准入的结果（够调用方与登记表用，不含连接）
#[derive(Debug, Clone)]
pub struct LoadedExtension {
    pub name: String,
    /// 来源口径（`official` / `community`），来自能力声明
    pub source: &'static str,
    /// `duckdb_extensions().install_path` 给出的权威路径（拿不到时为 `None`）
    pub install_path: Option<PathBuf>,
    /// 从 `install_path` 解析出来；解析失败时为 `"unknown"`（不阻断加载，但要在面板上看得见）
    pub kernel_version: String,
    pub platform: String,
    /// 这次是不是刚 `INSTALL` 装下来的（`false` = 本来就在，走的离线 `LOAD`）
    pub freshly_installed: bool,
}

/// 装 / 加载一个扩展（幂等：已装的走 `LOAD`，缺文件才 `INSTALL`）
/// 顺序刻意是「先 `LOAD`、不行再 `INSTALL`」：`INSTALL` 会联网（企业内网里是「莫名卡住」），
/// 而已经装好的机器上 `LOAD` 必定成功——日常路径不该付出一次网络往返。
///
/// # 返回
/// - `Ok(LoadedExtension)`：能用（`freshly_installed` 区分「本来就有」与「刚装的」）
/// - `Err(String)`：带扩展目录的可读原因（离线时该把文件放哪，直接写进文案）
pub fn ensure(conn: &Connection, ability: ExtensionAbility) -> Result<LoadedExtension, String> {
    let name = ability.extension();

    // 1) 离线路径：已装就直接加载（无网络副作用）
    if conn.execute_batch(&format!("LOAD {name}")).is_ok() {
        return Ok(describe(conn, ability, false));
    }

    // 2) 缺文件：显式装一次（社区扩展要带 FROM community）
    let install_sql = match ability.repository() {
        Some(repository) => format!("INSTALL {name} FROM {repository}; LOAD {name}"),
        None => format!("INSTALL {name}; LOAD {name}"),
    };
    conn.execute_batch(&install_sql).map_err(|error| {
        format!(
            "需要 DuckDB 扩展 {name}，加载失败：{error}（首次需要能访问 DuckDB 扩展源；\
             离线时请先把 {name}.duckdb_extension 放进 {}）",
            paths::extensions_dir().display()
        )
    })?;
    Ok(describe(conn, ability, true))
}

/// 界面上「安装」的唯一入口：临时内存连接 + 系统作用域 + `ensure`
///
/// 只在用户点的时候跑（会联网）。`ensure` 是幂等的「先 LOAD 后 INSTALL」，
/// 已经装好的机器上不会重复下载。
///
/// 作用域取 [`DuckDbScope::System`]：引擎扩展字节是全项目共用的一份
/// （`<RDS_HOME>/third_party/duckdb`），装进项目目录就成了 N 个项目 N 份。
pub fn install_to_extensions_dir(ability: ExtensionAbility) -> Result<String, String> {
    let result = install_impl(ability);
    if let Err(error) = result.as_ref() {
        // 「装不上」也要留痕：否则一次失败在这里是零痕迹，只剩一条会被下一次操作盖掉的 notice，
        // 而用户回头查的正是「上次为什么没装上」。此时没有可信的内核/平台，如实写 unknown。
        activity::record_action_best_effort(
            "ui",
            "install",
            ability.extension(),
            "unknown",
            "unknown",
            Some(error),
        );
    }
    result
}

/// [`install_to_extensions_dir`] 的本体（留痕由外层记，成功路径由 `record_best_effort` 记）
fn install_impl(ability: ExtensionAbility) -> Result<String, String> {
    let conn =
        Connection::open_in_memory().map_err(|error| format!("开临时内存连接失败：{error}"))?;
    rds_store::duckdb_config::configure(&conn, rds_store::duckdb_config::DuckDbScope::System)
        .map_err(|error| format!("按系统作用域配置扩展目录失败：{error}"))?;
    let loaded = ensure(&conn, ability)?;
    record_best_effort("ui", &loaded);
    Ok(if loaded.freshly_installed {
        format!(
            "已安装 {}（{}），当前进程已加载；项目引擎要等下一次 `ensure` 才会用上它",
            loaded.name, loaded.kernel_version
        )
    } else {
        format!(
            "{} 本来就在扩展目录里，这次只做了加载；要换一份请点「重装」",
            loaded.name
        )
    })
}

/// 界面上「重装」的唯一入口：显式 `INSTALL` 覆盖同名文件，再 `LOAD`
///
/// 与 [`ensure`] 的区别是**不先试 LOAD**：重装的意思就是要一份新字节，
/// 旧文件在盘上也要覆盖掉。社区扩展（oracle）照样带 `FROM community`。
pub fn reinstall_to_extensions_dir(ability: ExtensionAbility) -> Result<String, String> {
    let result = reinstall_impl(ability);
    if let Err(error) = result.as_ref() {
        // 重装失败与安装失败是同一个问题（「点了没装成」），只是动作文案不同
        activity::record_action_best_effort(
            "ui",
            "install",
            ability.extension(),
            "unknown",
            "unknown",
            Some(error),
        );
    }
    result
}

/// [`reinstall_to_extensions_dir`] 的本体
fn reinstall_impl(ability: ExtensionAbility) -> Result<String, String> {
    let conn =
        Connection::open_in_memory().map_err(|error| format!("开临时内存连接失败：{error}"))?;
    rds_store::duckdb_config::configure(&conn, rds_store::duckdb_config::DuckDbScope::System)
        .map_err(|error| format!("按系统作用域配置扩展目录失败：{error}"))?;
    let name = ability.extension();
    let install_sql = match ability.repository() {
        Some(repository) => format!("INSTALL {name} FROM {repository}; LOAD {name}"),
        None => format!("INSTALL {name}; LOAD {name}"),
    };
    conn.execute_batch(&install_sql).map_err(|error| {
        format!("重装 {name} 失败（需要能访问 DuckDB 扩展源）：{error}；磁盘上的旧文件可能没被替换")
    })?;
    let loaded = describe(&conn, ability, true);
    record_best_effort("ui", &loaded);
    Ok(format!(
        "已重装 {}（{}）；指纹变了，点「校验」确认一下",
        loaded.name, loaded.kernel_version
    ))
}

/// 查权威 install_path 并从路径解析内核版本 / 平台，组装结果
fn describe(
    conn: &Connection,
    ability: ExtensionAbility,
    freshly_installed: bool,
) -> LoadedExtension {
    let name = ability.extension();
    let install_path = install_path_of(conn, name);
    let (kernel_version, platform) = install_path
        .as_deref()
        .and_then(parse_layout)
        .unwrap_or_else(|| ("unknown".to_string(), "unknown".to_string()));
    LoadedExtension {
        name: name.to_string(),
        source: ability.source(),
        install_path,
        kernel_version,
        platform,
        freshly_installed,
    }
}

/// 从 `duckdb_extensions()` 读 `install_path`（拿不到就 `None`，不猜路径）
fn install_path_of(conn: &Connection, name: &str) -> Option<PathBuf> {
    let mut stmt = conn
        .prepare("SELECT install_path FROM duckdb_extensions() WHERE extension_name = ?1")
        .ok()?;
    let mut rows = stmt.query([name]).ok()?;
    let row = rows.next().ok()??;
    let path: Option<String> = row.get(0).ok()?;
    path.map(PathBuf::from)
}

/// 从扩展路径解析 `(内核版本, 平台)`
///
/// 形如 `<extensions>/v1.1.5/windows_amd64/excel.duckdb_extension`
/// → `("v1.1.5", "windows_amd64")`。
///
/// 格局不对时返回 `None`（由调用方填 `unknown`）。平台的判据是**带下划线**：
/// DuckDB 的平台串都是 `windows_amd64` / `linux_arm64_blob` / `osx_arm64` 这种形态，
/// 而随手给两层目录（如 `<extensions>` 本身被当成文件路径）解析出来的第二层
/// 一定是 `extensions` 之类的普通目录名，不带下划线——这条能把它挡掉。
fn parse_layout(path: &Path) -> Option<(String, String)> {
    let platform = path.parent()?.file_name()?.to_str()?.to_string();
    let kernel = path.parent()?.parent()?.file_name()?.to_str()?.to_string();
    if !platform.contains('_') {
        return None;
    }
    Some((kernel, platform))
}

/// 慢指纹：文件内容 sha256（小写十六进制）+ 字节数
///
/// 只在「刚安装」「登记里没这行」「文件长度变了」「用户点校验」时调。
/// 不在每次建连环上算——几十 MB 的文件每建一个连接读一遍，代价是白付的。
///
/// **长度比对不是完整性判定**：等长替换查不出来，能查出来的只有「和上次登记的不一样」。
/// 进程内扩展的安全边界本就落在「谁把文件放进了扩展目录」，这里只负责让「不一样」可见。
pub fn sha256_of(path: &Path) -> std::io::Result<(String, u64)> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        total += read as u64;
        hasher.update(&buf[..read]);
    }
    Ok((hex::encode(hasher.finalize()), total))
}

/// 按项目的 `engine_extensions.policy` 把**已安装**的扩展显式 `LOAD` 进来。
///
/// 为什么只 `LOAD` 不 `INSTALL`：`INSTALL` 会联网（企业内网里表现为"莫名卡住"），
/// 打开项目不该有网络副作用。缺字节只降级那一个能力，并把可读原因交回调用方
/// （方案 §10.1：不阻塞打开）。实例的 `autoload_known_extensions` 已由作用域设成 `false`
/// （`DuckDbScope::Engine`），所以这是引擎唯一的能力入口——用户 SQL 里的 `LOAD`
/// 由 `sql::guard` 挡（见该模块 `load_install`）。
///
/// 策略文件不存在 = 未表态 → 用随包默认白名单
/// （`mysql_scanner` / `postgres_scanner` / `sqlite_scanner`，都是真名）。
///
/// # 返回
/// 逐扩展的结果；`Err` 只代表"这一格没加载上"，不影响其它扩展与实例本身。
pub fn load_by_engine_policy(
    conn: &Connection,
    project_root: &Path,
) -> Vec<(String, Result<(), String>)> {
    let path = paths::ProjectPaths::new(project_root).engine_extensions_policy();
    let policy = match rds_store::duckdb_policy::load_engine(&path) {
        Ok(Some(policy)) => policy,
        Ok(None) => rds_store::duckdb_policy::EngineExtensionsPolicy::default(),
        Err(error) => return vec![(String::from("<policy>"), Err(format!("{error}")))],
    };
    policy
        .allow
        .iter()
        .map(|name| {
            let outcome = conn
                .execute_batch(&format!("LOAD {name}"))
                .map_err(|error| {
                    format!(
                        "引擎扩展 {name} 没能加载：{error}（字节应在 {}；离线时把 \
                     {name}.duckdb_extension 放进该目录的 <版本>/<平台>/ 下）",
                        paths::extensions_dir().display()
                    )
                });
            (name.clone(), outcome)
        })
        .collect()
}

// ---------- 策略层：项目准不准 ----------

/// 策略层拒绝：**这个项目没有启用该能力**（与「本机没装」是两回事）
///
/// 两个门的分工（2026-12-11 口径）：
/// - **能力层**（[`ensure`]）回答「这台机器上有没有」，缺了它才去 `INSTALL`；
/// - **策略层**（本类型 + [`project_gate`]）回答「这个项目准不准用」，只看
///   `<项目>/.RSmeta/duckdb/engine_extensions.policy`，不碰字节也不碰连接。
///
/// 分开的理由：扩展字节全局一份（141 MB），但「哪些项目能用」是项目自己的事。
/// 混成一个错误的话，用户既不知道是该去装扩展还是该去开开关。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectGateDenied {
    /// 扩展名（`postgres` / `oracle_scanner` …）
    pub extension: String,
    /// 能力的中文说法（错误文案用）
    pub label: String,
    /// 该项目的策略文件（界面「启用」写的就是它）
    pub policy_path: PathBuf,
    /// `Some` = 策略文件读不出来 / 解析失败（此时不能当成"允许"）
    pub detail: Option<String>,
}

impl ProjectGateDenied {
    /// 面向用户的一句话：**明确区分**「没装」与「没启用」，并给出下一步
    pub fn message(&self) -> String {
        match &self.detail {
            Some(detail) => format!(
                "项目未启用能力「{}」（扩展 {}）：项目的引擎扩展策略读不出来——{detail}。\
                 修好 {} 后重试",
                self.label,
                self.extension,
                self.policy_path.display()
            ),
            None => format!(
                "项目未启用能力「{}」（扩展 {}）：这是**项目级开关**，不是本机没装。\
                 启用后会写进 {}；一处启用，这个项目里所有同能力的数据源都跟着可用",
                self.label,
                self.extension,
                self.policy_path.display()
            ),
        }
    }
}

/// **策略层**门：这个项目是否启用了该能力（按能力说话）
///
/// `project_root` 为 `None`（解析不出项目根）时不拦截——没有项目就没有策略可问，
/// 但会在日志里留一条，便于排查"为什么这次没被拦"。
pub fn project_gate(
    project_root: Option<&Path>,
    ability: ExtensionAbility,
) -> Result<(), ProjectGateDenied> {
    project_gate_by_extension(project_root, ability.extension(), ability.label())
}

/// [`project_gate`] 的扩展名版本（界面按驱动查能力时不必绕建 `ExtensionAbility`）
///
/// 文件缺失 = 未表态 → 跟随 [`rds_store::duckdb_policy::DEFAULT_ENGINE_ALLOW`]；
/// 文件解析失败 → **拒绝**（宁可拦住，也不拿一份读不懂的策略放行）。
pub fn project_gate_by_extension(
    project_root: Option<&Path>,
    extension: &str,
    label: &str,
) -> Result<(), ProjectGateDenied> {
    let Some(project) = project_root else {
        tracing::debug!(
            extension,
            "[extensions] 解析不到项目根，跳过项目扩展策略检查（能力层仍会校验）"
        );
        return Ok(());
    };
    let policy_path = paths::ProjectPaths::new(project).engine_extensions_policy();
    let denied = |detail: Option<String>| ProjectGateDenied {
        extension: extension.to_string(),
        label: label.to_string(),
        policy_path: policy_path.clone(),
        detail,
    };
    match rds_store::duckdb_policy::load_engine(&policy_path) {
        Ok(Some(policy)) if policy.allows(extension) => Ok(()),
        Ok(Some(_)) => Err(denied(None)),
        // 未表态：默认白名单里有的直接放行（mysql_scanner / postgres_scanner / sqlite_scanner 随包分发）
        Ok(None) => {
            if rds_store::duckdb_policy::EngineExtensionsPolicy::default().allows(extension) {
                Ok(())
            } else {
                Err(denied(None))
            }
        }
        Err(error) => Err(denied(Some(error.to_string()))),
    }
}

/// 项目级「启用能力」：把扩展名写进项目 `engine_extensions.policy`。
///
/// 唯一写入口是 [`rds_store::duckdb_policy::enable_engine`]；这里只承担**路径推导**——
/// 与 [`project_gate`] 用同一份 `ProjectPaths`，界面因此不必知道 policy 文件放在哪
/// （它只知道"这个能力被拦了，要不要启用"）。
///
/// 没有项目根就报错：能力开关属于项目，不存在"落到全局"的退路。
pub fn enable_project_ability(project_root: Option<&Path>, extension: &str) -> Result<(), String> {
    let Some(project) = project_root else {
        return Err("还没有打开项目：能力的启用开关属于项目，不落在全局".to_string());
    };
    let policy_path = paths::ProjectPaths::new(project).engine_extensions_policy();
    if let Some(parent) = policy_path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        return Err(format!("建策略目录失败（{}）：{error}", parent.display()));
    }
    rds_store::duckdb_policy::enable_engine(&policy_path, extension)
        .map(|_| ())
        .map_err(|error| format!("写项目策略失败（{}）：{error}", policy_path.display()))?;
    // 策略真的写进去了才留痕：写失败由上面的 `?` 提前返回，不会产生一条假的「已启用」
    activity::record_policy_change(project, extension, true);
    Ok(())
}

/// 项目级「停用能力」：与 [`enable_project_ability`] 对称
///
/// 写的是同一份 `engine_extensions.policy`（`allow` 是**完整白名单**）：停用 = 从名单里
/// 摘掉那一项。没有这一半，界面上的开关就只能是单向的（打开容易、关回去要手改文件）。
pub fn disable_project_ability(project_root: Option<&Path>, extension: &str) -> Result<(), String> {
    let Some(project) = project_root else {
        return Err("还没有打开项目：能力的启用开关属于项目，不落在全局".to_string());
    };
    let policy_path = paths::ProjectPaths::new(project).engine_extensions_policy();
    // 已经没启用 + 也没策略文件：什么都不用写（写空文件反而把「未表态」变成「全禁」）
    let mut policy = match rds_store::duckdb_policy::load_engine(&policy_path) {
        Ok(Some(policy)) => policy,
        Ok(None) => rds_store::duckdb_policy::EngineExtensionsPolicy::default(),
        Err(error) => {
            return Err(format!(
                "读项目策略失败（{}）：{error}",
                policy_path.display()
            ));
        }
    };
    if !policy.allows(extension) {
        return Ok(());
    }
    policy.allow.retain(|item| item != extension);
    if let Some(parent) = policy_path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        return Err(format!("建策略目录失败（{}）：{error}", parent.display()));
    }
    rds_store::duckdb_policy::save_engine(&policy_path, &policy)
        .map_err(|error| format!("写项目策略失败（{}）：{error}", policy_path.display()))?;
    activity::record_policy_change(project, extension, false);
    Ok(())
}

/// 一个引擎能力在**当前项目**的启用状态（界面读这一份，不自己解析 policy 文件）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbilityPolicyRow {
    pub ability: ExtensionAbility,
    /// 扩展名（写 policy 用的就是它）
    pub extension: &'static str,
    /// 界面文案（「MySQL 联邦扫描」这类，不是扩展名）
    pub label: &'static str,
    /// 本项目是否允许（没有策略文件 = 未表态 = 跟随随包默认白名单）
    pub allowed: bool,
}

/// 项目引擎策略的一次完整快照（标签区与能力开关共用同一次读盘）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPolicySnapshot {
    /// 6 个内置能力在本项目的启用状态（能力卡片 / 状态栏摘要用）。
    pub rows: Vec<AbilityPolicyRow>,
    /// 当前**生效**的完整 allow 真名列表：含不在 6 个能力枚举里的名字（用户可把任意
    /// 官方扩展名加进白名单），也含手改 policy 后目录中已不存在的名字（标签区要能删）。
    /// 文件缺失（未表态）时为随包默认白名单，与 [`project_gate_by_extension`] 的放行口径一致。
    pub allow: Vec<String>,
    /// policy 文件是否已落盘。`false` = 未表态，`allow` 来自代码内默认值；
    /// 界面应提示「默认策略，尚未写入文件」，不能显示成用户显式配置。
    pub persisted: bool,
}

/// 读项目引擎策略快照（读盘；属事件路径，别在 render 里调）。
///
/// 没有项目根时返回空快照：能力开关属于项目，不存在「全局状态」可展示。
pub fn project_policy_snapshot(
    project_root: Option<&Path>,
) -> Result<ProjectPolicySnapshot, String> {
    let Some(project) = project_root else {
        return Ok(ProjectPolicySnapshot {
            rows: Vec::new(),
            allow: Vec::new(),
            persisted: false,
        });
    };
    let policy_path = paths::ProjectPaths::new(project).engine_extensions_policy();
    let (policy, persisted) = match rds_store::duckdb_policy::load_engine(&policy_path) {
        Ok(Some(policy)) => (policy, true),
        // 未表态：跟随随包默认白名单（mysql/postgres/sqlite 三个 scanner），但不落盘
        Ok(None) => (
            rds_store::duckdb_policy::EngineExtensionsPolicy::default(),
            false,
        ),
        Err(error) => {
            return Err(format!(
                "读项目策略失败（{}）：{error}（修好之前按「全禁」显示）",
                policy_path.display()
            ));
        }
    };
    let rows = ExtensionAbility::ALL
        .iter()
        .map(|ability| AbilityPolicyRow {
            ability: *ability,
            extension: ability.extension(),
            label: ability.label(),
            allowed: policy.allows(ability.extension()),
        })
        .collect();
    Ok(ProjectPolicySnapshot {
        rows,
        allow: policy.allow,
        persisted,
    })
}

/// 列出全部引擎能力在本项目的启用状态（兼容旧调用；新界面用 [`project_policy_snapshot`]）。
pub fn project_ability_rows(project_root: Option<&Path>) -> Result<Vec<AbilityPolicyRow>, String> {
    project_policy_snapshot(project_root).map(|snapshot| snapshot.rows)
}

/// 把一次准入结果 best-effort 落到 `duckdb_extensions` + `extension_operations`
///
/// 留痕失败不能把已经成功的加载变成失败（用户要的是「能跑」），但必须告警——
/// 静默是这个项目明确不接受的做法。
pub fn record_best_effort(actor: &str, loaded: &LoadedExtension) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        // 没有 tokio（gpui 后台线程点「安装」就是这条）不能静默跳过：动作行同步落库，
        // 终态 + 指纹留给下一次 LOAD / 校验（见 `activity::record_action_best_effort`）。
        let (action, reason) = if loaded.install_path.is_none() {
            (
                "load",
                Some("拿不到 install_path，登记不完整（duckdb_extensions 未报该扩展）"),
            )
        } else if loaded.freshly_installed {
            ("install", None)
        } else {
            ("load", None)
        };
        activity::record_action_best_effort(
            actor,
            action,
            &loaded.name,
            &loaded.kernel_version,
            &loaded.platform,
            reason,
        );
        return;
    };
    let loaded = loaded.clone();
    let actor = actor.to_string();
    handle.spawn(async move {
        if let Err(error) = write_records(&actor, &loaded).await {
            tracing::warn!(
                extension = %loaded.name,
                %error,
                "扩展登记写入失败（本次加载不受影响）"
            );
        }
    });
}

async fn write_records(actor: &str, loaded: &LoadedExtension) -> Result<(), String> {
    use crate::persistence::extension_store::{
        DuckdbExtensionRow, ExtensionOperation, record_operation, upsert_extension,
    };

    let Some(db) = crate::migration::get_global_db_manager() else {
        return Err("global.db 未初始化".to_string());
    };
    let sqlite = db
        .sqlite_pool()
        .acquire()
        .await
        .map_err(|e| format!("acquire global sqlite: {e}"))?;
    let conn = sqlite
        .inner()
        .map_err(|e| format!("global sqlite conn: {e}"))?;
    if !crate::persistence::extension_store::table_exists(conn).map_err(|e| e.to_string())? {
        return Err("duckdb_extensions 表不存在（迁移 031 未跑）".to_string());
    }

    // 慢指纹只在「首次登记」「刚安装」「文件长度变了」时算：日常 LOAD 只刷新
    // verified_at，不读几十 MB 的文件内容（否则每建一个连接都要付一次全文件读取）
    let existing = crate::persistence::extension_store::find_extension(conn, &loaded.name)
        .ok()
        .flatten();
    let path_text = loaded
        .install_path
        .as_deref()
        .map(|p| p.to_string_lossy().to_string());
    // 与上次登记比：路径同一个、长度一样 → 视为没动过（等长替换查不出来，见 `sha256_of` 注释）
    let looks_unchanged = match (&path_text, existing.as_ref()) {
        (Some(now), Some(old)) => {
            old.file_path.as_deref() == Some(now.as_str())
                && old
                    .size_bytes
                    .zip(
                        loaded
                            .install_path
                            .as_deref()
                            .and_then(|p| std::fs::metadata(p).ok()),
                    )
                    .is_some_and(|(old_size, meta)| meta.len() as i64 == old_size)
        }
        _ => false,
    };
    let need_hash = loaded.freshly_installed || existing.is_none() || !looks_unchanged;

    let mut row = DuckdbExtensionRow::installed(
        &loaded.name,
        &loaded.kernel_version,
        &loaded.platform,
        // 刚装的按能力声明记来源；已有文件走 LOAD 时沿用旧行（来源是历史事实，不该被覆盖成 current 猜测）
        if loaded.freshly_installed {
            loaded.source
        } else {
            existing
                .as_ref()
                .map(|e| e.source.as_str())
                .unwrap_or(loaded.source)
        },
    );
    if let Some(path) = loaded.install_path.as_deref() {
        row = row.with_path(path.to_string_lossy().to_string());
        if need_hash {
            if let Ok((sha, size)) = sha256_of(path) {
                row = row.with_sha256(sha, size as i64);
            }
        } else if let Some(old) = &existing {
            // 沿用旧指纹：upsert 把所有列都写成 excluded，不带上的话校验值会被抹成 NULL
            row.sha256 = old.sha256.clone();
            row.size_bytes = old.size_bytes;
        }
    } else {
        row.last_error = Some("拿不到 install_path（duckdb_extensions 未报该扩展）".to_string());
        row.state = "mismatch".to_string();
    }

    let incomplete = loaded.install_path.is_none();
    upsert_extension(conn, &row).map_err(|e| e.to_string())?;

    // leave 一条可回溯的痕迹：装下来的记 `install`，本来就在的记 `load`
    let op = if incomplete {
        ExtensionOperation::fail(
            actor,
            "load",
            "拿不到 install_path，登记不完整（duckdb_extensions 未报该扩展）",
        )
    } else if loaded.freshly_installed {
        ExtensionOperation::ok(actor, "install")
    } else {
        ExtensionOperation::ok(actor, "load")
    };
    let op = op
        .extension(&loaded.name)
        .build(&loaded.kernel_version, &loaded.platform);
    record_operation(conn, &op).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    // 安全模式：不通配导入
    use super::{
        ExtensionAbility, disable_project_ability, enable_project_ability, load_by_engine_policy,
        parse_layout, project_ability_rows, project_gate_by_extension, project_policy_snapshot,
        sha256_of,
    };
    use duckdb::Connection;
    use std::path::PathBuf;

    #[test]
    fn abilities_map_to_the_expected_extensions() {
        assert_eq!(ExtensionAbility::Excel.extension(), "excel");
        assert_eq!(
            ExtensionAbility::FederationMysql.extension(),
            "mysql_scanner",
            "必须给真名：别名 mysql 在 duckdb_extensions()/磁盘上都查不到"
        );
        assert_eq!(
            ExtensionAbility::FederationPostgres.extension(),
            "postgres_scanner"
        );
        assert_eq!(
            ExtensionAbility::FederationSqlite.extension(),
            "sqlite_scanner"
        );
        assert_eq!(
            ExtensionAbility::FederationOracle.extension(),
            "oracle_scanner",
            "Oracle 走社区扩展，名字与库类型不同"
        );
    }

    /// 能力名与内核真名必须一一对上（防回归：改回别名会在这里红）
    #[test]
    fn ability_names_are_canonical() {
        for ability in ExtensionAbility::ALL {
            let name = ability.extension();
            assert_eq!(
                rds_store::duckdb_names::canonical(name),
                name,
                "{} 的扩展名必须是真名（不是别名）",
                ability.label()
            );
        }
    }

    #[test]
    fn only_oracle_comes_from_the_community_repository() {
        assert_eq!(
            ExtensionAbility::FederationOracle.repository(),
            Some("community")
        );
        assert_eq!(ExtensionAbility::FederationOracle.source(), "community");
        for ability in [
            ExtensionAbility::Excel,
            ExtensionAbility::FederationMysql,
            ExtensionAbility::FederationPostgres,
            ExtensionAbility::FederationSqlite,
        ] {
            assert_eq!(ability.repository(), None, "{ability:?} 应走官方仓库");
            assert_eq!(ability.source(), "official");
        }
    }

    #[test]
    fn engine_policy_drives_what_gets_loaded() {
        let dir = std::env::temp_dir().join(format!(
            "rds-ext-policy-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let rsmeta = dir.join(".RSmeta").join("duckdb");
        std::fs::create_dir_all(&rsmeta).expect("建 .RSmeta/duckdb");
        let conn = Connection::open_in_memory().expect("内存库");

        // 没有 policy 文件 = 未表态 → 跟随包默认白名单（三个官方扩展各一次尝试）
        let default_attempts = load_by_engine_policy(&conn, &dir);
        assert_eq!(
            default_attempts.len(),
            rds_store::duckdb_policy::DEFAULT_ENGINE_ALLOW.len(),
            "无 policy 时应按默认白名单逐个尝试：{default_attempts:?}"
        );

        // 空白名单 = 明确"什么都不给" → 一条都不 LOAD
        std::fs::write(rsmeta.join("engine_extensions.policy"), "allow = []\n").expect("写 policy");
        assert!(
            load_by_engine_policy(&conn, &dir).is_empty(),
            "空 allow 不该加载任何扩展"
        );

        // 白名单里写了不存在的能力 → 只留一条 Err，不影响别的（也不 panic）
        std::fs::write(
            rsmeta.join("engine_extensions.policy"),
            "allow = [\"no_such_extension\"]\n",
        )
        .expect("写 policy");
        let outcome = load_by_engine_policy(&conn, &dir);
        assert_eq!(outcome.len(), 1);
        assert_eq!(outcome[0].0, "no_such_extension");
        assert!(outcome[0].1.is_err(), "不存在的扩展必须报错而不是静默跳过");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_gate_separates_disabled_from_missing() {
        let dir = std::env::temp_dir().join(format!(
            "rds-ext-gate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let rsmeta = dir.join(".RSmeta").join("duckdb");
        std::fs::create_dir_all(&rsmeta).expect("建 .RSmeta/duckdb");
        let policy = rsmeta.join("engine_extensions.policy");

        // 没有项目根 → 不拦（没有策略可问）
        assert!(
            project_gate_by_extension(None, "oracle_scanner", "Oracle 联邦扫描").is_ok(),
            "解析不出项目根时不该拦"
        );

        // 没有 policy 文件 = 未表态 → 跟随默认白名单
        assert!(
            project_gate_by_extension(Some(&dir), "postgres", "PostgreSQL 联邦扫描").is_ok(),
            "默认白名单里的能力应放行"
        );
        let denied = project_gate_by_extension(Some(&dir), "oracle_scanner", "Oracle 联邦扫描")
            .expect_err("社区扩展默认不放开");
        assert_eq!(denied.extension, "oracle_scanner");
        assert_eq!(
            denied.policy_path,
            paths::ProjectPaths::new(&dir).engine_extensions_policy(),
            "拒绝要带出该项目的策略文件路径（界面「启用」写的就是它）"
        );
        let text = denied.message();
        assert!(
            text.contains("项目级开关") && text.contains("不是本机没装"),
            "文案必须把「没启用」与「没装」分开：{text}"
        );

        // 显式 allow：放行写进去的那个，同时**不**顺带放开别的
        std::fs::write(&policy, "allow = [\"oracle_scanner\"]\n").expect("写 policy");
        assert!(project_gate_by_extension(Some(&dir), "oracle_scanner", "Oracle 联邦扫描").is_ok());
        assert!(
            project_gate_by_extension(Some(&dir), "postgres", "PostgreSQL 联邦扫描").is_err(),
            "policy 是完整白名单，不是黑名单"
        );

        // 坏文件 → 拒绝（不拿读不懂的策略放行），且原因里带路径
        std::fs::write(&policy, "allow = [\"postgres\"").expect("写坏 policy");
        let broken = project_gate_by_extension(Some(&dir), "postgres", "PostgreSQL 联邦扫描")
            .expect_err("解析失败必须拦");
        assert!(
            broken.detail.is_some() && broken.message().contains("engine_extensions.policy"),
            "解析失败的原因要带文件路径：{}",
            broken.message()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 「启用并继续」写的就是这一处：写完之后门必须立刻放行（界面依赖这个闭环）。
    #[test]
    fn enable_project_ability_opens_the_gate_it_denies() {
        let dir = std::env::temp_dir().join(format!(
            "rds-ext-enable-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("建临时项目");
        let policy_path = paths::ProjectPaths::new(&dir).engine_extensions_policy();

        // 没有项目根：能力开关属于项目，不存在落全局的退路
        assert!(
            enable_project_ability(None, "oracle_scanner").is_err(),
            "没有项目时必须报错，而不是写进全局"
        );
        // 未表态 → 默认白名单里没有 → 先被拦
        assert!(project_gate_by_extension(Some(&dir), "oracle_scanner", "Oracle").is_err());

        // 启用（连策略目录一起创建）
        enable_project_ability(Some(&dir), "oracle_scanner").expect("启用");
        let policy = rds_store::duckdb_policy::load_engine(&policy_path)
            .expect("读")
            .expect("启用后应有 policy 文件");
        assert!(policy.allows("oracle_scanner"));
        assert!(
            policy.allows("postgres"),
            "启用单个能力不该把默认白名单冲掉"
        );
        assert!(
            project_gate_by_extension(Some(&dir), "oracle_scanner", "Oracle").is_ok(),
            "启用之后同一个门必须放行"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 界面开关的两半必须咬合：读出来的状态、写回去之后的状态、门放不放行，三者一致。
    #[test]
    fn project_ability_rows_and_toggle_agree_with_the_gate() {
        let dir = std::env::temp_dir().join(format!(
            "rds-ext-rows-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("建临时项目");

        // 没有项目根：没有可展示的「项目状态」，不是报错
        assert!(project_ability_rows(None).expect("空清单").is_empty());

        // 未表态 → 跟随随包默认白名单：三个官方扫描器开、excel 与社区 oracle 关
        let rows = project_ability_rows(Some(&dir)).expect("读默认");
        assert_eq!(rows.len(), ExtensionAbility::ALL.len());
        let allowed_of = |name: &str| {
            rows.iter()
                .find(|row| row.extension == name)
                .map(|row| row.allowed)
                .unwrap_or_else(|| panic!("清单里该有 {name}"))
        };
        assert!(
            allowed_of("postgres_scanner")
                && allowed_of("mysql_scanner")
                && allowed_of("sqlite_scanner"),
            "清单里用的是真名（内核的叫法），不是别名"
        );
        assert!(!allowed_of("excel") && !allowed_of("oracle_scanner"));
        assert!(
            !paths::ProjectPaths::new(&dir)
                .engine_extensions_policy()
                .exists(),
            "只读不该顺手落盘：未表态就是未表态"
        );

        // 打开 → 门立刻放行；关回去 → 门重新拦
        enable_project_ability(Some(&dir), "excel").expect("启用 excel");
        assert!(project_gate_by_extension(Some(&dir), "excel", "Excel").is_ok());
        assert!(
            project_ability_rows(Some(&dir))
                .expect("读")
                .iter()
                .any(|row| row.extension == "excel" && row.allowed)
        );

        disable_project_ability(Some(&dir), "excel").expect("停用 excel");
        assert!(
            project_gate_by_extension(Some(&dir), "excel", "Excel").is_err(),
            "停用之后门必须重新拦"
        );
        // 停用只摘那一项，别的照旧
        assert!(
            project_gate_by_extension(Some(&dir), "postgres_scanner", "PostgreSQL").is_ok(),
            "停用一个能力不该连带关掉别的"
        );

        // 停用一个本来就没开的能力：幂等，且不因为「没写过文件」而报错
        disable_project_ability(Some(&dir), "oracle_scanner").expect("幂等停用");

        // 没有项目根时启用/停用都要报错，不留「落全局」的退路
        assert!(disable_project_ability(None, "excel").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 标签区读的是完整 allow（含非能力枚举名），且区分「默认未落盘」与「显式配置」。
    #[test]
    fn policy_snapshot_exposes_full_allow_and_persisted_flag() {
        let dir = std::env::temp_dir().join(format!(
            "rds-ext-snap-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("建临时项目");

        // 无项目根：空快照，不报错
        let none = project_policy_snapshot(None).expect("无项目");
        assert!(none.rows.is_empty() && none.allow.is_empty() && !none.persisted);

        // 文件缺失：allow = 随包默认三项，persisted = false，且只读不落盘
        let missing = project_policy_snapshot(Some(&dir)).expect("读默认");
        assert!(!missing.persisted);
        assert_eq!(
            missing.allow,
            vec!["mysql_scanner", "postgres_scanner", "sqlite_scanner"]
        );
        assert_eq!(missing.rows.len(), ExtensionAbility::ALL.len());
        assert!(
            !paths::ProjectPaths::new(&dir)
                .engine_extensions_policy()
                .exists(),
            "快照读取不得顺手落盘"
        );

        // 显式启用一个非能力枚举的官方扩展（avro）：完整 allow 必须原样带出
        enable_project_ability(Some(&dir), "avro").expect("启用 avro");
        let written = project_policy_snapshot(Some(&dir)).expect("读已写");
        assert!(written.persisted);
        assert!(written.allow.contains(&"avro".to_string()));
        // 默认三项仍在（启用是追加，不冲掉默认）
        assert!(written.allow.contains(&"postgres_scanner".to_string()));
        // rows 仍只投影 6 个能力：avro 不在其中，不能混进能力开关
        assert!(written.rows.iter().all(|row| row.extension != "avro"));

        // 停用 avro：从完整 allow 摘掉，文件仍在（persisted 保持 true）
        disable_project_ability(Some(&dir), "avro").expect("停用 avro");
        let removed = project_policy_snapshot(Some(&dir)).expect("再读");
        assert!(removed.persisted);
        assert!(!removed.allow.contains(&"avro".to_string()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn layout_is_parsed_from_the_install_path() {
        let path = PathBuf::from("/rds/extensions/v1.1.5/windows_amd64/excel.duckdb_extension");
        assert_eq!(
            parse_layout(&path),
            Some(("v1.1.5".to_string(), "windows_amd64".to_string()))
        );

        // 格局不对（少一层目录）→ 不猜，返回 None
        let flat = PathBuf::from("/rds/extensions/excel.duckdb_extension");
        assert_eq!(parse_layout(&flat), None);
    }

    #[test]
    fn sha256_notices_a_changed_file() {
        let dir = std::env::temp_dir().join(format!("rds-ext-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let file = dir.join("fake.duckdb_extension");

        std::fs::write(&file, b"v1-payload").expect("写");
        let (sha_before, len_before) = sha256_of(&file).expect("sha");

        std::fs::write(&file, b"v2-payload-longer").expect("改写");
        let (sha_after, len_after) = sha256_of(&file).expect("sha");

        assert_ne!(sha_before, sha_after, "sha256 必须能反映内容变化");
        assert_eq!(len_before, 10);
        assert_eq!(len_after, 17);
        assert_eq!(sha_before.len(), 64, "sha256 应是 64 位小写十六进制");

        std::fs::remove_dir_all(&dir).ok();
    }

    /// 契约：`duckdb_extensions()` 必须暴露 `install_path`
    ///
    /// 这条是「不自己拼 `v<x>/<platform>`」的前提——列名一变，登记就会全部退化成
    /// `unknown`，而那时现象是「面板上一片 unknown」，很难反查到根因。内存库跑，
    /// 不联网。
    #[test]
    fn duckdb_extensions_exposes_install_path() {
        let conn = duckdb::Connection::open_in_memory().expect("内存库");
        let mut stmt = conn
            .prepare("SELECT * FROM duckdb_extensions()")
            .expect("prepare");
        // 列名只能从**已执行**的语句上取（`Statement::column_names` 在未执行时 panic）
        let rows = stmt.query([]).expect("query");
        let columns: Vec<String> = rows
            .as_ref()
            .map(|statement| statement.column_names())
            .unwrap_or_default();
        assert!(
            columns.iter().any(|c| c == "install_path"),
            "duckdb_extensions() 少了 install_path，实际列：{columns:?}"
        );
    }
}
