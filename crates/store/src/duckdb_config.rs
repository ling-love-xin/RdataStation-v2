//! DuckDB 连接默认参数配置
//!
//! 自 engine `duckdb::manager::DuckDBManager::configure_connection` 下沉
//! （2026-10-29，engine 瘦身第三刀前置）：全局 / 项目 / 读取池 / 加速会话 /
//! duckdb 驱动所有长期存活的 DuckDB 连接都要过这里，而 rds-driver（native
//! duckdb 实现）不能依赖 engine——放 store（engine 与 driver 两侧共用）。
//!
//! engine `DuckDBManager` 保留同名 `pub(crate)` 委托，engine 内部调用零改动。

use std::path::{Path, PathBuf};

use duckdb::Connection;

use paths::ProjectPaths;
use shared::error::{CommonError, CoreError};

/// 内存库的内存上限默认值（可用 [`ENV_MEMORY_LIMIT`] 覆盖）。
///
/// 为什么要有这道闸：内存库是**进程级单例**，查询结果表与洞察中间表都记在它头上，
/// 而 DuckDB 自己的默认值是「物理内存的 80%」——桌面应用把机器吃光不是可接受的失败方式。
/// 上限一到，DuckDB 会**溢写到 `temp_directory`**（而不是直接报错），所以换来的是「慢一点」。
const DEFAULT_MEMORY_LIMIT: &str = "2GB";

/// 覆盖内存上限的环境变量（例：`RDS_DUCKDB_MEMORY_LIMIT=4GB`）。非法值被忽略并告警。
const ENV_MEMORY_LIMIT: &str = "RDS_DUCKDB_MEMORY_LIMIT";

/// 溢写目录的总量上限默认值（可用 [`ENV_TEMP_SIZE_LIMIT`] 覆盖）。
///
/// DuckDB 默认 100GB；数据根的 `tmp/` 是我们自己会清理的目录，不该让它长到那种量级。
const DEFAULT_TEMP_SIZE_LIMIT: &str = "10GB";

/// 覆盖溢写目录上限的环境变量。
const ENV_TEMP_SIZE_LIMIT: &str = "RDS_DUCKDB_MAX_TEMP_SIZE";

/// 一条 DuckDB 连接属于谁——决定扩展 / 凭据的落点与自动加载行为。
///
/// 项目为根之后，"系统级默认 + 用户属性反向覆盖"这个隐含假设不成立（见
/// `docs/architecture/database/engine-project-root-and-parquet-assets.md` §5.4），
/// 所以把作用域显式化。三个变体的差异：
///
/// | 项 | `System` | `Engine` | `UserConnection` |
/// | --- | --- | --- | --- |
/// | 扩展目录 | 系统 | 系统（字节共用一份） | 项目 |
/// | 凭据目录 | 系统 | 项目（`secrets/engine`） | 项目（`secrets/connections/<id>`） |
/// | 自动加载 | 开 | 关（按 policy 显式 `LOAD`） | 关（由 policy 决定，本刀未接线） |
///
/// [`DuckDbScope::System`] 是**过渡变体**：它保持改造前的系统级语义，让所有现有
/// 调用点零改动。刀 5 / 刀 6 收口后删除，届时每个调用点都必须显式说明自己是谁。
#[derive(Debug, Clone, Copy)]
pub enum DuckDbScope<'a> {
    /// 系统级默认（改造前的行为）。
    System,
    /// 分析引擎实例（一个项目一个实例）。
    Engine { project: &'a Path },
    /// 用户连接自己的 DuckDB 库（一个连接一个目录）。
    UserConnection { project: &'a Path, conn_id: &'a str },
}

impl DuckDbScope<'_> {
    /// `SET extension_directory` 的取值。
    ///
    /// 引擎与系统共用 `<RDS_HOME>/third_party/duckdb`：扩展字节是全项目共用的一份
    /// （约 141 MB），按项目复制没有收益；项目侧只有 policy。
    pub fn extension_directory(self) -> PathBuf {
        match self {
            Self::System | Self::Engine { .. } => paths::extensions_dir(),
            Self::UserConnection { project, .. } => {
                ProjectPaths::new(project).duckdb_extensions_dir()
            }
        }
    }

    /// `SET secret_directory` 的取值；`None` = 取不到，跳过设置（保持旧行为）。
    pub fn secret_directory(self) -> Option<PathBuf> {
        match self {
            Self::System => crate::persistence::get_secrets_dir().ok(),
            Self::Engine { project } => Some(ProjectPaths::new(project).secrets_engine_dir()),
            Self::UserConnection { project, conn_id } => {
                Some(ProjectPaths::new(project).secrets_connection_dir(conn_id))
            }
        }
    }

    /// `SET autoload_known_extensions` 的取值。
    ///
    /// 引擎侧恒为关：能力由 `engine_extensions.policy` 白名单逐个显式 `LOAD`，
    /// 否则用户一条 `LOAD` 就能绕过 policy（见方案 §5.2）。
    pub fn autoload_known_extensions(self) -> bool {
        match self {
            Self::System => true,
            Self::Engine { .. } | Self::UserConnection { .. } => false,
        }
    }
}

/// 配置 DuckDB 连接的默认参数。
///
/// **所有长期存活的 DuckDB 连接都要过这里**（全局 / 项目 / 读取池 / 加速会话 / duckdb 驱动）。
/// 绕过它就等于绕过资源闸与扩展策略——审计时抓到过两次：`accel` 自己拼扩展目录
/// （漏了内存闸与溢写口），duckdb 驱动干脆什么都不设（用户 SQL 里出现 `read_parquet`
/// 这类函数时，扩展会被**静默下到 `~/.duckdb`**，写用户 C 盘）。
///
/// 五件事（外加一条兜底）：
/// 0. **数据根**：`home_directory` 钉到 `<RDS_HOME>`——DuckDB 的默认派生路径（默认扩展目录、
///    默认密钥目录、文件缓存）都以 `~/.duckdb` 为根；钉住它之后，**即便某处漏设了下面两条
///    显式目录**，产物也只会落在数据根内，不会写用户家目录；
/// 1. **扩展目录**：由作用域决定（见 [`DuckDbScope::extension_directory`]）——引擎与
///    系统级共用 `<RDS_HOME>/third_party/duckdb`（可整体删除/预置，版本层由 DuckDB
///    自己在下面追加 `<版本>/<平台>/`），用户连接用项目目录；
/// 2. **不静默联网**：`autoinstall_known_extensions = false`——SQL 里出现未安装的扩展
///    函数时**报错**而不是偷偷下载（企业内网里那是“莫名卡住”）；`INSTALL` 一律由我们
///    显式做（见 engine `duckdb/extensions.rs` 与联邦的扩展门控）；
/// 3. **自动加载**：系统级作用域沿用 `true`（加载**本地已装**，无网络副作用，保住日常
///    体验）；项目作用域恒为 `false`，能力由 policy 白名单逐个显式 `LOAD`；
/// 4. **内存闸**：`memory_limit`（DuckDB 默认是物理内存的 80%——桌面应用不该把机器吃光）；
/// 5. **溢写口**：`temp_directory` 钉到数据根的 `tmp/`（到顶时溢写到这里，而不是系统
///    临时目录；那是用户清理不到的角落），并给溢写总量上也一把限。
///
/// 两个大小值都可用环境变量覆盖（见 [`ENV_MEMORY_LIMIT`] / [`ENV_TEMP_SIZE_LIMIT`]）；
/// **拼进 SQL 前一律过 [`parse_size_setting`] 白名单**，非法值回退默认并告警——
/// 配错一个环境变量不该让程序起不来。
///
/// # 参数
/// - `conn`: 需要配置的 DuckDB 连接
///
/// # 返回
/// - `Ok(())`: 配置成功
/// - `Err(CoreError)`: 配置失败
pub fn configure_connection(conn: &Connection) -> Result<(), CoreError> {
    configure(conn, DuckDbScope::System)
}

/// 按显式作用域配置一条 DuckDB 连接。
///
/// 落点与自动加载由 `scope` 决定（见 [`DuckDbScope`]），其余设置（内存闸、溢写口、
/// 临时目录、`home_directory` 兜底）对所有作用域一致。
pub fn configure(conn: &Connection, scope: DuckDbScope<'_>) -> Result<(), CoreError> {
    // 扩展目录：尽量先建出来（`INSTALL` 与离线预置都需要它）
    let extensions_dir = scope.extension_directory();
    if let Err(e) = std::fs::create_dir_all(&extensions_dir) {
        tracing::warn!(
            "[duckdb] 扩展目录 {} 建不出来（{e}）：安装扩展时可能失败",
            extensions_dir.display()
        );
    }

    // 逐条收集再拼成一条 batch（`execute_batch` 仍按分号拆语句，换行不算分隔符）
    //
    // 注意 **不设 `allow_community_extensions`**：实测它在库跑起来之后不能改
    // （`Cannot change allow_community_extensions setting while database is running`），
    // 而它的默认值就是 `true`（联邦要用的 `mssql` / `oracle_scanner` 都是社区扩展）——
    // 要改它必须在建库前用 `DBConfig`，我们没这个需求，就不把它写进这里。
    let mut settings = vec![
        // 兜底：DuckDB 的默认派生路径全部以 home_directory 为根（未设时是 `~/.duckdb`）。
        // 实测（2026-12-05）：`current_setting('home_directory')` 默认返回空串即未设，
        // 而 `SET home_directory` 立即生效；钉住它之后，任何"漏设显式目录"的连接也不会
        // 把扩展 / 密钥写到用户家目录里。
        format!("SET home_directory = '{}'", paths::home().display()),
        format!("SET extension_directory = '{}'", extensions_dir.display()),
        // 不静默联网（未装的扩展直接报错；装上是我们的事）
        "SET autoinstall_known_extensions = false".to_string(),
        // 自动加载：系统级作用域沿用旧行为（加载本地已装）；项目作用域恒关，
        // 由 policy 白名单显式 `LOAD`——否则一条 SQL 就能绕过 policy。
        format!(
            "SET autoload_known_extensions = {}",
            scope.autoload_known_extensions()
        ),
    ];

    // Secret 目录：由作用域决定（系统 / 项目引擎 / 某个用户连接）。
    // **不设的后果**：挂网络源时连接串里的口令是脱敏的（`user:******@`），
    // DuckDB 拿 `******` 去认证 → 真机上表现为“加速 / 联邦挂不上源库”，
    // 而错误信息只说认证失败，看不出是目录没对上。
    //
    // 这一条**单独执行**且容错，原因见下面 `execute_batch` 处的注释。
    let secret_setting = match scope.secret_directory() {
        Some(dir) => {
            // 项目作用域下目录可能还不存在（首次打开）；建不出来只告警，
            // 设置照发——目录真的不可写时会在认证阶段暴露成“找不到凭据”。
            if let Err(e) = std::fs::create_dir_all(&dir) {
                tracing::warn!(
                    "[duckdb] 凭据目录 {} 建不出来（{e}）：本地加速 / 联邦的网络源可能认证失败",
                    dir.display()
                );
            }
            Some(format!("SET secret_directory = '{}'", dir.display()))
        }
        None => {
            tracing::warn!("[duckdb] Secret 目录不可用：本地加速 / 联邦的网络源可能认证失败");
            None
        }
    };

    // 临时目录：建不出来就跳过溢写设置（退回 DuckDB 默认），不挡启动
    let temp_dir = paths::temp_dir();
    match std::fs::create_dir_all(&temp_dir) {
        Ok(()) => {
            settings.push(format!("SET temp_directory = '{}'", temp_dir.display()));
            settings.push(format!(
                "SET max_temp_directory_size = '{}'",
                size_setting(
                    std::env::var_os(ENV_TEMP_SIZE_LIMIT),
                    DEFAULT_TEMP_SIZE_LIMIT,
                    ENV_TEMP_SIZE_LIMIT,
                )
            ));
        }
        Err(e) => tracing::warn!(
            "[duckdb] 溢写目录 {} 不可用（{e}）：将使用 DuckDB 默认临时目录",
            temp_dir.display()
        ),
    }

    settings.push(format!(
        "SET memory_limit = '{}'",
        size_setting(
            std::env::var_os(ENV_MEMORY_LIMIT),
            DEFAULT_MEMORY_LIMIT,
            ENV_MEMORY_LIMIT,
        )
    ));

    let sql = format!("{};", settings.join(";\n"));
    conn.execute_batch(&sql).map_err(|e| {
        CoreError::common(CommonError::General(format!(
            "配置 DuckDB 连接失败: {}（尝试的设置：{}）",
            e,
            settings.join("; ")
        )))
    })?;

    // `secret_directory` 必须在其余设置之外单跑，并且只对**一种错误**降级：
    //
    // DuckDB 2.0 有一条硬规矩——`Changing Secret Manager settings after the secret
    // manager is used is not allowed!`。而本函数对**每个**分析实例都会跑一遍，实例又共用
    // 进程内的根库（`shared::duckdb_root::ensure` 返回同一个 `DuckDbRoot`）：前一个实例
    // 挂过网络源（`CREATE SECRET`）之后，secret manager 已被使用，后一个实例再 `SET
    // secret_directory` 就必然报错。此时目录早已在上一次配置里设成**同一个值**，语义没有
    // 变化，报错会把「打开第二个文档」变成「配置分析实例失败」。
    //
    // 所以这里只吞这一句话对应的错误（留 warn），其余错误照旧致命：
    // 目录真的写错 / 权限不对时，仍会在挂源认证阶段以「找不到凭据」暴露出来。
    if let Some(setting) = &secret_setting
        && let Err(error) = conn.execute_batch(&format!("{setting};"))
    {
        let text = error.to_string();
        if text.contains("secret manager is used") {
            tracing::warn!(
                "[duckdb] {setting} 本次未生效（{error}）：secret manager 已被本进程用过的实例占用，\
                     DuckDB 不允许再改目录；上一次配置已指向同一处，保持原值即可"
            );
        } else {
            return Err(CoreError::common(CommonError::General(format!(
                "配置 DuckDB 连接失败: {error}（设置：{setting}）"
            ))));
        }
    }

    // 只在 debug 级：本函数对每个连接都会跑（非 Windows 还有读取连接池）
    tracing::debug!("[duckdb] 连接配置已应用：{}", settings.join("; "));
    Ok(())
}

/// 从环境变量解析大小设置，非法时回退默认并告警。
///
/// - `raw`: 环境变量原值（未设置时为 `None`）
/// - `default`: 回退值
/// - `env_name`: 环境变量名（仅用于告警文案）
fn size_setting(raw: Option<std::ffi::OsString>, default: &str, env_name: &str) -> String {
    let Some(raw) = raw else {
        return default.to_string();
    };
    let raw = raw.to_string_lossy();
    match parse_size_setting(&raw) {
        Some(ok) => ok,
        None => {
            tracing::warn!(
                "[duckdb] 环境变量 {env_name}=\"{}\" 不是合法大小，按默认值 {default} 处理",
                raw.trim()
            );
            default.to_string()
        }
    }
}

/// 校验并规整大小字符串（`2GB` / `512 mb` / `1073741824`）。
///
/// 白名单故意窄：这些值会被**拼进 SQL**（DuckDB 的 `SET` 不接受绑定参数），
/// 且窄白名单同时挡住了单位写错（`2 GBB`）与手滑。不合法返回 `None`。
fn parse_size_setting(raw: &str) -> Option<String> {
    let s = raw.trim();
    // 数字部分：数字与至多一个小数点；其余算单位（允许中间有空格）
    let split = s
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let unit = unit.trim();

    let digits_ok = !num.is_empty()
        && num.chars().any(|c| c.is_ascii_digit())
        && num.chars().filter(|c| *c == '.').count() <= 1;
    let unit_ok = matches!(
        unit.to_ascii_uppercase().as_str(),
        "" | "B" | "KB" | "MB" | "GB" | "TB"
    );

    (digits_ok && unit_ok).then(|| format!("{num}{}", unit.to_ascii_uppercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_size_setting_whitelist() {
        // 合法：数字 + 可选单位（大小写 / 空格不敏感）
        assert_eq!(parse_size_setting("2GB").as_deref(), Some("2GB"));
        assert_eq!(parse_size_setting(" 512 mb ").as_deref(), Some("512MB"));
        assert_eq!(
            parse_size_setting("1073741824").as_deref(),
            Some("1073741824")
        );
        assert_eq!(parse_size_setting("1.5gb").as_deref(), Some("1.5GB"));

        // 不合法：空 / 纯单位 / 负号 / 未知单位 / 带 SQL 尾巴——后者是白名单真正要挡的
        assert_eq!(parse_size_setting(""), None);
        assert_eq!(parse_size_setting("GB"), None);
        assert_eq!(parse_size_setting("-1"), None);
        assert_eq!(parse_size_setting("2PB"), None);
        assert_eq!(parse_size_setting("2GB'; DROP TABLE t; --"), None);
        assert_eq!(parse_size_setting("."), None);
    }

    /// 同一个库上配第二遍（没碰过 secret manager）必须仍然成功。
    #[test]
    fn configure_twice_without_secret_use_is_ok() {
        let conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).expect("首次配置");
        configure_connection(&conn).expect("第二次配置");
    }

    /// 三个落点必须都在数据根内：`home_directory`（兜底）、扩展目录、溢写目录。
    ///
    /// 回归的是"静默下到 `~/.duckdb`"那类事故：DuckDB 的默认派生路径以
    /// `home_directory` 为根，未设时就是用户家目录。这里从连接**回读**设置值，
    /// 而不是只断言我们拼进去的 SQL 字符串——拼对了但没生效同样算失败。
    #[test]
    fn configure_pins_every_duckdb_path_under_the_data_root() {
        let conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).expect("配置连接");

        let read = |key: &str| -> String {
            conn.query_row(&format!("SELECT current_setting('{key}')"), [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap_or_else(|_| format!("<读不到 {key}>"))
        };
        // 分隔符按正斜杠比：DuckDB 原样回显我们写进去的形式，不做归一化
        let expected = |path: std::path::PathBuf| path.display().to_string().replace('\\', "/");
        let actual = |key: &str| read(key).replace('\\', "/");

        assert_eq!(
            actual("home_directory"),
            expected(paths::home()),
            "home_directory 必须钉在数据根（默认是 ~/.duckdb，不钉住就会写用户家目录）"
        );
        assert_eq!(
            actual("extension_directory"),
            expected(paths::extensions_dir()),
            "扩展目录必须是 third_party/duckdb"
        );
        assert_eq!(
            actual("temp_directory"),
            expected(paths::temp_dir()),
            "溢写目录必须钉在数据根的 tmp/"
        );
    }

    /// secret manager 被用过之后，再配置不得失败（真机 `duckdb_accel_probe` 的
    /// `probe_postgres_source_attach` 就是死在这里：同进程前一个用例先挂了 MySQL）。
    ///
    /// 让 secret manager「已被使用」的办法：任何一次 secret 操作都算——包括
    /// `CREATE SECRET` 失败（本机没装 httpfs 时它照样把 manager 标记成 used）。
    #[test]
    fn configure_after_secret_manager_use_is_tolerated() {
        let conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).expect("首次配置");
        let _ = conn.execute_batch("CREATE SECRET probe (TYPE S3, KEY_ID 'k', SECRET 's')");
        configure_connection(&conn).expect("secret manager 用过的库再配置不应失败");
    }

    #[test]
    fn test_size_setting_env_override_and_fallback() {
        use std::ffi::OsString;

        let default = "2GB";
        // 未设置 → 默认值
        assert_eq!(size_setting(None, default, "RDS_TEST"), default);
        // 合法覆盖 → 规整后的值
        assert_eq!(
            size_setting(Some(OsString::from("4 gb")), default, "RDS_TEST"),
            "4GB"
        );
        // 非法覆盖 → 回退默认（而不是拼进 SQL）
        assert_eq!(
            size_setting(Some(OsString::from("huge")), default, "RDS_TEST"),
            default
        );
        assert_eq!(
            size_setting(Some(OsString::from("   ")), default, "RDS_TEST"),
            default
        );
    }

    /// 读一条会话设置的字符串值（DuckDB 原样回显，不做路径归一化）。
    fn setting(conn: &Connection, key: &str) -> String {
        conn.query_row(&format!("SELECT current_setting('{key}')"), [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap_or_else(|_| format!("<读不到 {key}>"))
        .replace('\\', "/")
    }

    fn bool_setting(conn: &Connection, key: &str) -> bool {
        conn.query_row(&format!("SELECT current_setting('{key}')"), [], |row| {
            row.get::<_, bool>(0)
        })
        .unwrap_or_else(|_| panic!("读不到 {key}"))
    }

    fn temp_project(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rds-scope-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// 引擎作用域：扩展仍在系统目录（字节共用一份），凭据落项目 `secrets/engine`，
    /// 自动加载恒关（能力要按 policy 显式 `LOAD`）。
    #[test]
    fn configure_engine_scope_uses_project_secret_dir() {
        let project = temp_project("engine");
        let conn = Connection::open_in_memory().unwrap();
        configure(&conn, DuckDbScope::Engine { project: &project }).expect("配置引擎连接");

        let expected = |p: std::path::PathBuf| p.display().to_string().replace('\\', "/");

        assert_eq!(
            setting(&conn, "extension_directory"),
            expected(paths::extensions_dir()),
            "引擎扩展字节在系统目录，不按项目复制"
        );
        assert_eq!(
            setting(&conn, "secret_directory"),
            expected(project.join(".RSmeta").join("secrets").join("engine")),
            "引擎凭据落项目级"
        );
        assert!(
            project
                .join(".RSmeta")
                .join("secrets")
                .join("engine")
                .is_dir(),
            "配置时就该把凭据目录建出来"
        );
        assert!(
            !bool_setting(&conn, "autoload_known_extensions"),
            "引擎侧不许自动加载：policy 之外的东西不能进来"
        );

        let _ = std::fs::remove_dir_all(&project);
    }

    /// 用户连接作用域：扩展在项目目录，凭据按 `conn_id` 一连接一目录。
    #[test]
    fn configure_user_connection_scope_is_per_connection() {
        let project = temp_project("conn");
        let conn = Connection::open_in_memory().unwrap();
        configure(
            &conn,
            DuckDbScope::UserConnection {
                project: &project,
                conn_id: "conn-001",
            },
        )
        .expect("配置用户连接");

        let expected = |p: std::path::PathBuf| p.display().to_string().replace('\\', "/");

        assert_eq!(
            setting(&conn, "extension_directory"),
            expected(project.join(".RSmeta").join("duckdb").join("extensions")),
            "用户连接的扩展落项目目录，不写 C 盘也不串别的项目"
        );
        assert_eq!(
            setting(&conn, "secret_directory"),
            expected(
                project
                    .join(".RSmeta")
                    .join("secrets")
                    .join("connections")
                    .join("conn-001")
            )
        );
        assert!(
            !bool_setting(&conn, "autoload_known_extensions"),
            "自动加载由 connection policy 决定，本刀未接线前先关"
        );

        let _ = std::fs::remove_dir_all(&project);
    }
}
