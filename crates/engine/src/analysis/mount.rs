//! 分析内核 · 「源 → 挂载计划」的唯一翻译点。
//!
//! 目的：编辑器、洞察、结果集二次分析过去各自把「用户选的源」翻译成引擎能挂的东西
//! （编辑器拼 `FederatedPlan` / 加速档拼 `AccelSource`、洞察翻 `SampleSource`），三份
//! 翻译迟早会走样。这里把它收成一处，**只做映射与校验，不做 I/O**——真正 `ATTACH`
//! 仍由 `duckdb::accel`（单源）与 `duckdb::federation::session`（多源）完成。
//!
//! 三档口径（`channel.rs` 模块文档有源码对照）：
//! - `Source` 源库直连：**不挂任何源**，SQL 交给驱动；带了挂载说明入口拿错档。
//! - `Accelerated` 本地加速：**恰好一个源**（`accel::ensure_session` 按源 id 缓存），
//!   且只能是「可挂的连接」或「DuckDB 文件」——已经躺在某个实例里的表（`DuckDbTable`）
//!   本身就是本地实例的东西，不需要再挂一次。
//! - `Federated` 联邦：≥1 个源，同连接/同文件/同表去重，`primary` 必须指向已挂源。

use std::path::PathBuf;

use shared::error::{CommonError, CoreError};

use super::channel::AnalysisChannel;

/// 一个源「怎么挂」——内核只认这一层，不认 UI 里的五个叶子。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MountSpec {
    /// 驱动连接（L1）：只读挂载。`conn_id` 必须是**当前可连**的 id（`ConnRef::Live`）。
    ///
    /// `alias` 是 SQL 里写 `<别名>.<schema>.<表>` 用的名字：编辑器侧由连接名生成并做重名
    /// 消解（`federation.rs` 的 `sanitize_alias` + 排序），这里把它带进计划，
    /// 免得「计划的源」和「实际 ATTACH 的别名」两处各算一套。
    SqlConnection {
        conn_id: String,
        /// `None` = 交给 `FederatedSource` 自己定（它要求显式别名，所以实际总会填）
        alias: Option<String>,
    },
    /// 本机数据库文件（`.duckdb` / `.sqlite` / `.sqlite3` / `.db`）。
    ///
    /// `db_type` 决定 `ATTACH` 怎么写：`duckdb` 是内核自带的裸挂载；`sqlite` 要
    /// `TYPE sqlite`（先过 sqlite 扩展的策略门与能力层）。同一个文件不会被当成两种库挂，
    /// 所以去重键里不放 `db_type`（放了会让"同一路径两个 db_type"挂两遍，而那本来就是错的）。
    ///
    /// `alias` 是挂载后会话里真实可见的 catalog 名。`None` = 由路径主干决定（DuckDB 的默认），
    /// 显式给的时候必须与 `FederatedSource.alias` 一致：项目登记的文件源别名常常不等于文件名
    /// （`订单库_v1` → `orders_v1`），主源校验与 `check_alias` 都是按会话里那个名字对账的。
    FileSource {
        db_type: String,
        path: PathBuf,
        alias: Option<String>,
    },
    /// 已经在某个 DuckDB 实例里的表（结果集 / 先前物化的会话表）。
    DuckDbTable { catalog: String, schema: String },
}

impl MountSpec {
    pub fn sql_connection(conn_id: impl Into<String>) -> Self {
        Self::SqlConnection {
            conn_id: conn_id.into(),
            alias: None,
        }
    }

    /// 带别名的连接源（编辑器侧生成别名后走这条）。
    pub fn sql_connection_as(conn_id: impl Into<String>, alias: impl Into<String>) -> Self {
        Self::SqlConnection {
            conn_id: conn_id.into(),
            alias: Some(alias.into()),
        }
    }

    pub fn duckdb_file(path: impl Into<PathBuf>) -> Self {
        Self::FileSource {
            db_type: "duckdb".to_string(),
            path: path.into(),
            alias: None,
        }
    }

    /// 带显式别名的 DuckDB 文件源（项目登记的 `.duckdb` 文件走这条：别名是登记里那个）。
    pub fn duckdb_file_as(path: impl Into<PathBuf>, alias: impl Into<String>) -> Self {
        Self::FileSource {
            db_type: "duckdb".to_string(),
            path: path.into(),
            alias: Some(alias.into()),
        }
    }

    /// SQLite 文件源（项目登记的 `.sqlite` / `.sqlite3` / `.db`）：挂载要 `TYPE sqlite`。
    pub fn sqlite_file_as(path: impl Into<PathBuf>, alias: impl Into<String>) -> Self {
        Self::FileSource {
            db_type: "sqlite".to_string(),
            path: path.into(),
            alias: Some(alias.into()),
        }
    }

    pub fn duckdb_table(catalog: impl Into<String>, schema: impl Into<String>) -> Self {
        Self::DuckDbTable {
            catalog: catalog.into(),
            schema: schema.into(),
        }
    }

    /// 显式别名（连接源与文件源都可能有；表源用 catalog）。
    pub fn alias(&self) -> Option<&str> {
        match self {
            Self::SqlConnection { alias, .. } => alias.as_deref(),
            Self::FileSource { alias, .. } => alias.as_deref(),
            _ => None,
        }
    }

    /// 挂载点的身份键：用于去重（同一条连接 / 同一个文件 / 同一张表只挂一次）。
    fn dedup_key(&self) -> String {
        match self {
            Self::SqlConnection { conn_id, .. } => format!("conn:{conn_id}"),
            Self::FileSource { path, .. } => format!("file:{}", path.display()),
            Self::DuckDbTable { catalog, schema } => format!("table:{catalog}.{schema}"),
        }
    }

    /// 该源在会话里的名字（`primary` 校验用）。
    ///
    /// 连接 = 显式别名优先、否则连接 id；文件 = 显式别名优先、否则文件主干名（`ATTACH` 后
    /// catalog 默认取 stem）；表 = 它所在的 catalog。
    fn owner_name(&self) -> &str {
        match self {
            Self::SqlConnection { conn_id, alias } => alias
                .as_deref()
                .filter(|a| !a.is_empty())
                .unwrap_or(conn_id),
            Self::DuckDbTable { catalog, .. } => catalog,
            Self::FileSource { path, alias, .. } => alias
                .as_deref()
                .filter(|a| !a.is_empty())
                .or_else(|| path.file_stem().and_then(|s| s.to_str()))
                .unwrap_or_default(),
        }
    }

    /// 加速档能不能挂它（见模块文档第 2 条）。
    fn is_accel_mountable(&self) -> bool {
        matches!(self, Self::SqlConnection { .. } | Self::FileSource { .. })
    }
}

/// 一次分析的完整装配结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPlan {
    pub channel: AnalysisChannel,
    /// 要挂进会话的源；`Source` 一律为空（见模块文档）。
    pub mounts: Vec<MountSpec>,
    /// 会话默认 catalog（`federation::ensure_session` 的 `requested_primary`）。
    pub primary: Option<String>,
    /// 面板标题 / 快照来源用的可读名。
    pub label: String,
    /// 组装过程中「哪些源没进来、为什么」——宿主拼出来的说明，内核原样带走，
    /// 供结果区小字 / 日志使用（例如「连接 X 拿不到运行时连接串，未参与」）。
    pub notes: Vec<String>,
}

impl SessionPlan {
    /// 附上宿主给的说明（不改变源清单，只带文案）。
    pub fn with_notes(mut self, notes: Vec<String>) -> Self {
        self.notes = notes;
        self
    }
}

/// 源 → 计划。`label` 由调用方给（只有入口知道该叫什么：表名 / 文件名 / 用户点的那一行）。
pub fn plan_for(
    channel: &AnalysisChannel,
    mounts: &[MountSpec],
    primary: Option<&str>,
    label: impl Into<String>,
) -> Result<SessionPlan, CoreError> {
    let label = label.into();
    match channel {
        AnalysisChannel::Source => {
            // 源库档不进 DuckDB：有源说明调用方拿错了通道
            if !mounts.is_empty() {
                return Err(invalid(format!(
                    "源库直连不挂载任何源：给了 {} 个（要挂载请选本地加速或联邦）",
                    mounts.len()
                )));
            }
            Ok(SessionPlan {
                channel: AnalysisChannel::Source,
                mounts: Vec::new(),
                primary: None,
                label,
                notes: Vec::new(),
            })
        }
        AnalysisChannel::ProcessDuckDb => {
            // 进程单例不挂外部源：结果集 / 取样表本来就在它里面，再挂一遍就是重复
            if !mounts.is_empty() {
                return Err(invalid(format!(
                    "进程内 DuckDB 不挂载外部源：给了 {} 个（要挂源请选本地加速或联邦）",
                    mounts.len()
                )));
            }
            Ok(SessionPlan {
                channel: AnalysisChannel::ProcessDuckDb,
                mounts: Vec::new(),
                primary: None,
                label,
                notes: Vec::new(),
            })
        }
        AnalysisChannel::Accelerated => {
            match mounts.len() {
                0 => {
                    return Err(invalid(
                        "本地加速需要一个源：没有源就没有可挂的对象，请改用源库直连".to_string(),
                    ));
                }
                1 => {}
                n => {
                    return Err(invalid(format!(
                        "本地加速是单源会话：给了 {n} 个源，多源请用联邦"
                    )));
                }
            }
            let mount = &mounts[0];
            if !mount.is_accel_mountable() {
                return Err(invalid(format!(
                    "本地加速不能挂 {}：它已经在某个 DuckDB 实例里，无需再挂",
                    mount.owner_name()
                )));
            }
            Ok(SessionPlan {
                channel: AnalysisChannel::Accelerated,
                mounts: vec![mount.clone()],
                // 单源会话只有一个 catalog，不需要 primary（给了也不认）
                primary: None,
                label,
                notes: Vec::new(),
            })
        }
        AnalysisChannel::Federated { owner } => {
            if owner.is_empty() {
                return Err(invalid("联邦通道的 owner 不能为空".to_string()));
            }
            // 去重：同一条连接被两个入口各挂一次是最常见的浪费（多一条只读副本 + 一次内省）
            let mut deduped: Vec<MountSpec> = Vec::with_capacity(mounts.len());
            for m in mounts {
                if !deduped.iter().any(|x| x.dedup_key() == m.dedup_key()) {
                    deduped.push(m.clone());
                }
            }
            if deduped.is_empty() {
                return Err(invalid(
                    "联邦查询至少需要一个源：先把源加进会话，或改用本地通道".to_string(),
                ));
            }
            if let Some(p) = primary {
                if p.is_empty() {
                    return Err(invalid("primary 给了空串".to_string()));
                }
                if !deduped.iter().any(|m| m.owner_name() == p) {
                    return Err(invalid(format!(
                        "primary={p} 不在挂载清单里：默认 catalog 指向一个没挂的源，查询会报 catalog 不存在"
                    )));
                }
            }
            Ok(SessionPlan {
                channel: AnalysisChannel::Federated {
                    owner: owner.clone(),
                },
                mounts: deduped,
                primary: primary.map(str::to_string),
                label,
                notes: Vec::new(),
            })
        }
    }
}

fn invalid(message: String) -> CoreError {
    CoreError::common(CommonError::General(message))
}

#[cfg(test)]
mod tests {
    use super::{MountSpec, plan_for};
    use crate::analysis::channel::AnalysisChannel;

    fn federated() -> AnalysisChannel {
        AnalysisChannel::Federated {
            owner: "conn-1".into(),
        }
    }

    fn single_conn() -> Vec<MountSpec> {
        vec![MountSpec::sql_connection("conn-1")]
    }

    // ---- 源库直连档 ----

    #[test]
    fn source_rejects_any_mount() {
        let err = plan_for(&AnalysisChannel::Source, &single_conn(), None, "t").unwrap_err();
        assert!(format!("{err}").contains("源库直连不挂载任何源"));
    }

    #[test]
    fn source_plan_has_no_mounts_and_no_primary() {
        let plan = plan_for(&AnalysisChannel::Source, &[], None, "orders").unwrap();
        assert!(plan.mounts.is_empty());
        assert!(plan.primary.is_none());
        assert_eq!(plan.label, "orders");
        assert_eq!(plan.channel, AnalysisChannel::Source);
    }

    // ---- 本地加速档 ----

    #[test]
    fn accelerated_rejects_zero_mounts() {
        let err = plan_for(&AnalysisChannel::Accelerated, &[], None, "t").unwrap_err();
        assert!(format!("{err}").contains("本地加速需要一个源"));
    }

    #[test]
    fn accelerated_rejects_two_mounts() {
        let mounts = vec![
            MountSpec::sql_connection("conn-1"),
            MountSpec::sql_connection("conn-2"),
        ];
        let err = plan_for(&AnalysisChannel::Accelerated, &mounts, None, "t").unwrap_err();
        assert!(format!("{err}").contains("单源会话"));
    }

    #[test]
    fn accelerated_accepts_one_connection() {
        let plan = plan_for(&AnalysisChannel::Accelerated, &single_conn(), None, "t").unwrap();
        assert_eq!(plan.mounts.len(), 1);
        assert!(plan.primary.is_none());
        assert_eq!(plan.channel, AnalysisChannel::Accelerated);
    }

    #[test]
    fn accelerated_accepts_one_duckdb_file() {
        let mounts = vec![MountSpec::duckdb_file(r"D:\a\analytics.duckdb")];
        let plan = plan_for(&AnalysisChannel::Accelerated, &mounts, None, "t").unwrap();
        assert_eq!(plan.mounts.len(), 1);
    }

    #[test]
    fn accelerated_rejects_duckdb_table() {
        let mounts = vec![MountSpec::duckdb_table("memory", "main")];
        let err = plan_for(&AnalysisChannel::Accelerated, &mounts, None, "t").unwrap_err();
        assert!(format!("{err}").contains("不能挂 memory"));
    }

    // ---- 联邦档 ----

    #[test]
    fn federated_rejects_empty_mounts() {
        let err = plan_for(&federated(), &[], None, "t").unwrap_err();
        assert!(format!("{err}").contains("至少需要一个源"));
    }

    #[test]
    fn federated_rejects_empty_owner() {
        let ownerless = AnalysisChannel::Federated {
            owner: String::new(),
        };
        let err = plan_for(&ownerless, &single_conn(), None, "t").unwrap_err();
        assert!(format!("{err}").contains("owner 不能为空"));
    }

    #[test]
    fn federated_dedupes_same_connection() {
        let mounts = vec![
            MountSpec::sql_connection("conn-1"),
            MountSpec::sql_connection("conn-1"),
            MountSpec::duckdb_table("memory", "main"),
        ];
        let plan = plan_for(&federated(), &mounts, None, "t").unwrap();
        assert_eq!(plan.mounts.len(), 2);
    }

    #[test]
    fn federated_keeps_distinct_kinds_apart() {
        let mounts = vec![
            MountSpec::sql_connection("conn-1"),
            MountSpec::duckdb_file(r"D:\a\analytics.duckdb"),
            MountSpec::duckdb_table("memory", "main"),
        ];
        let plan = plan_for(&federated(), &mounts, None, "t").unwrap();
        assert_eq!(plan.mounts.len(), 3);
    }

    #[test]
    fn federated_accepts_duckdb_table() {
        // 结果集二次分析（形态 II）要把结果集表挂进联邦会话，这是被允许的
        let mounts = vec![MountSpec::duckdb_table("memory", "main")];
        let plan = plan_for(&federated(), &mounts, None, "t").unwrap();
        assert_eq!(plan.mounts.len(), 1);
    }

    #[test]
    fn primary_must_point_at_a_mounted_source() {
        let err = plan_for(&federated(), &single_conn(), Some("conn-2"), "t").unwrap_err();
        assert!(format!("{err}").contains("primary=conn-2"));
    }

    #[test]
    fn primary_naming_a_mounted_connection_passes() {
        let plan = plan_for(&federated(), &single_conn(), Some("conn-1"), "t").unwrap();
        assert_eq!(plan.primary.as_deref(), Some("conn-1"));
    }

    #[test]
    fn empty_primary_is_rejected() {
        let err = plan_for(&federated(), &single_conn(), Some(""), "t").unwrap_err();
        assert!(format!("{err}").contains("primary 给了空串"));
    }

    #[test]
    fn federated_accepts_file_source_with_registered_alias_as_primary() {
        // 项目登记的 `.duckdb` 文件源：别名来自登记（常常不等于文件名），
        // 主源要按**会话里那个 catalog 名**校验，否则文件源永远当不了主源
        let path = format!("data{0}orders_2024.duckdb", std::path::MAIN_SEPARATOR);
        let mounts = vec![
            MountSpec::duckdb_file_as(path, "orders_v1"),
            MountSpec::sql_connection_as("G_1", "pg_main"),
        ];
        let plan = plan_for(&federated(), &mounts, Some("orders_v1"), "t").unwrap();
        assert_eq!(plan.mounts.len(), 2);
        assert_eq!(plan.primary.as_deref(), Some("orders_v1"));
    }

    #[test]
    fn federated_accepts_sqlite_file_alias_as_primary() {
        // SQLite 文件源与 duckdb 文件源同一套规则：catalog 名来自登记别名，同样能当主源。
        // 差别只在挂载语句（`TYPE sqlite`），那一步在 `FederatedSource` / `ensure_extension`。
        let path = format!("data{0}legacy.db", std::path::MAIN_SEPARATOR);
        let mounts = vec![MountSpec::sqlite_file_as(path, "legacy_src")];
        let plan = plan_for(&federated(), &mounts, Some("legacy_src"), "t").unwrap();
        assert_eq!(plan.mounts.len(), 1);
        assert_eq!(plan.primary.as_deref(), Some("legacy_src"));
    }

    #[test]
    fn federated_dedupes_same_file_even_with_different_alias() {
        // 去重键是路径：同一份文件不会因为登记过两个别名就被挂两遍
        let path = format!("data{0}orders.duckdb", std::path::MAIN_SEPARATOR);
        let mounts = vec![
            MountSpec::duckdb_file_as(path.clone(), "orders_a"),
            MountSpec::duckdb_file_as(path, "orders_b"),
        ];
        let plan = plan_for(&federated(), &mounts, None, "t").unwrap();
        assert_eq!(plan.mounts.len(), 1);
    }

    #[test]
    fn duckdb_file_owner_name_is_file_stem() {
        // primary 用文件主干名比较（ATTACH 后 catalog 默认取 stem）
        // 分隔符必须跟随平台：`\` 在 Linux 上不是分隔符，Path::file_stem 会把整串当主干，
        // 这条用例曾在 Linux CI 上得到 "D:\data\an"
        let path = format!("data{0}an.duckdb", std::path::MAIN_SEPARATOR);
        let mounts = [MountSpec::duckdb_file(path)];
        assert_eq!(mounts[0].owner_name_for_test(), "an");
    }

    #[test]
    fn alias_wins_over_conn_id_for_primary() {
        // 编辑器按连接名生成别名；primary 校验认别名（SQL 里写的是别名）
        let plan = plan_for(
            &federated(),
            &[MountSpec::sql_connection_as("conn-1", "sales")],
            Some("sales"),
            "t",
        )
        .unwrap();
        assert_eq!(plan.primary.as_deref(), Some("sales"));
    }

    #[test]
    fn primary_by_conn_id_is_rejected_when_alias_is_explicit() {
        // 有别名时连接 id 不再是 catalog 名：按 id 给 primary 会指向不存在的 catalog
        let err = plan_for(
            &federated(),
            &[MountSpec::sql_connection_as("conn-1", "sales")],
            Some("conn-1"),
            "t",
        )
        .unwrap_err();
        assert!(format!("{err}").contains("primary=conn-1"));
    }

    #[test]
    fn same_connection_with_two_aliases_counts_once() {
        // 一条连接只能挂一次（第二次 ATTACH 会撞同一个 catalog），别名不同也算重复
        let mounts = vec![
            MountSpec::sql_connection_as("conn-1", "a1"),
            MountSpec::sql_connection_as("conn-1", "a2"),
        ];
        let plan = plan_for(&federated(), &mounts, None, "t").unwrap();
        assert_eq!(plan.mounts.len(), 1);
    }

    #[test]
    fn notes_pass_through_untouched() {
        let notes = vec!["连接 X 拿不到运行时连接串，未参与".to_string()];
        let plan = plan_for(&federated(), &single_conn(), None, "t")
            .unwrap()
            .with_notes(notes.clone());
        assert_eq!(plan.notes, notes);
    }

    #[test]
    fn accelerated_plan_has_empty_notes_by_default() {
        let plan = plan_for(&AnalysisChannel::Accelerated, &single_conn(), None, "t").unwrap();
        assert!(plan.notes.is_empty());
    }

    impl MountSpec {
        #[cfg(test)]
        fn owner_name_for_test(&self) -> &str {
            self.owner_name()
        }
    }
}
