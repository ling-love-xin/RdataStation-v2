//! catalog 的**事实面**：一个别名一条，不是一次挂载一条。
//!
//! 设计约束（见 `docs/architecture/federation/catalog-context-model.md`）：
//!
//! 1. ATTACH 的结果归 DuckDB 所有，我们**不维护第二份挂载状态**；这里只做
//!    「把分散在各处的挂载事实归一读出来」，供面板 / 预检 / 诊断共用。
//! 2. 唯一我们自己存的东西是「别名 → 库文件路径」（[`super::file_view::catalog_files_snapshot`]），
//!    因为 `duckdb_databases()` 只说别名、说不出源路径。它的写入口只有 `load_database_global`
//!    一族与 `detach_database_global` 两个方向。
//! 3. 一个别名被多条会话持有是正常情况：`holders` 记齐，谁都不覆盖谁。
//!
//! 这一层不做任何过滤（不排除加速会话、不判"算不算分析会话"）——过滤是视图的事，
//! 快照只回答"此刻实例上有什么、谁在用"。

use std::collections::BTreeMap;

/// 一条 catalog 从哪来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogOrigin {
    /// 网络源（mysql / postgres / …），`conn_id` 是宿主那边的连接身份
    Network { conn_id: String, driver: String },
    /// 本机数据库文件（`.duckdb` / `.sqlite`）ATTACH 成的 catalog
    File { path: String },
    /// 分析底座（项目分析库 / 全局分析库），跟着会话走，不是用户加的源
    Base { path: String },
}

impl CatalogOrigin {
    /// 驱动口径的短名（界面 / 诊断用，不参与判定）
    pub fn driver(&self) -> &str {
        match self {
            Self::Network { driver, .. } => driver,
            Self::File { .. } => "file",
            Self::Base { .. } => "base",
        }
    }
}

/// 谁在用它。会话按 owner 记（文档 id / `data_objects` 之类），加速档按连接 id 记。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum CatalogHolder {
    Session(String),
    Conn(String),
}

/// 一条 catalog 此刻的状态（与挂载时记下的原话一致，不翻译）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogState {
    Ready { tables: usize },
    Failed(String),
}

/// 归一后的一条 catalog
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogInfo {
    pub alias: String,
    pub origin: CatalogOrigin,
    pub state: CatalogState,
    /// 持有者清单（排序稳定：同一份输入必须给出同一份输出）
    pub holders: Vec<CatalogHolder>,
}

impl CatalogInfo {
    pub fn is_ready(&self) -> bool {
        matches!(self.state, CatalogState::Ready { .. })
    }

    /// 是不是用户加的源（底座不算）
    pub fn is_source(&self) -> bool {
        !matches!(self.origin, CatalogOrigin::Base { .. })
    }
}

/// 此刻实例上的全部 catalog（一个别名一条）。
///
/// 纯内存读、不拿连接锁、不做 I/O：渲染路径与预检都可以直接调。
/// 没有实例时只返回文件索引里的条目（那些是"意图已落地、实例还没起"的情形，
/// 属于诚实：不伪造可用）。
pub fn snapshot() -> Vec<CatalogInfo> {
    let mut by_alias: BTreeMap<String, CatalogInfo> = BTreeMap::new();

    if let Some(instance) = super::instance::current() {
        for info in instance.sessions() {
            let Some(session) = instance.session(&info.id) else {
                continue;
            };
            for mounted in session.mounted_sources() {
                let state = match &mounted.state {
                    super::federation::registry::MountState::Ready { tables, .. } => {
                        CatalogState::Ready { tables: *tables }
                    }
                    super::federation::registry::MountState::Failed(reason) => {
                        CatalogState::Failed(reason.clone())
                    }
                };
                let origin = CatalogOrigin::Network {
                    conn_id: mounted.source.conn_id.clone(),
                    driver: mounted.source.kind.label().to_string(),
                };
                merge(
                    &mut by_alias,
                    mounted.alias().to_string(),
                    origin,
                    state,
                    Some(CatalogHolder::Session(info.owner.clone())),
                );
            }
        }
        for (conn_id, alias, kind) in instance.mounted_conns() {
            let origin = CatalogOrigin::Network {
                conn_id: conn_id.clone(),
                driver: kind.label().to_string(),
            };
            merge(
                &mut by_alias,
                alias,
                origin,
                CatalogState::Ready { tables: 0 },
                Some(CatalogHolder::Conn(conn_id)),
            );
        }
    }

    for (alias, path) in super::file_view::catalog_files_snapshot() {
        merge(
            &mut by_alias,
            alias,
            CatalogOrigin::File { path },
            CatalogState::Ready { tables: 0 },
            None,
        );
    }

    for base in super::federation::session::bases() {
        merge(
            &mut by_alias,
            base.alias,
            CatalogOrigin::Base { path: base.path },
            CatalogState::Ready { tables: 0 },
            None,
        );
    }

    by_alias.into_values().collect()
}

/// 此刻每个 catalog 的表 / 视图名（一次读全，供预检回答「命中几个源」）。
///
/// 没有实例 → 空表：预检只校验别名，不猜表存在性（宁可漏报，不误报）。
/// 不缓存：这一层是 DuckDB 的派生读，任何缓存都得自己维护失效，反而成了第二份事实。
pub fn table_names() -> BTreeMap<String, Vec<String>> {
    let Some(instance) = super::instance::current() else {
        return BTreeMap::new();
    };
    let Ok(rows) = instance.catalog_table_names() else {
        return BTreeMap::new();
    };
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (alias, name) in rows {
        map.entry(alias).or_default().push(name);
    }
    for names in map.values_mut() {
        names.sort();
        names.dedup();
    }
    map
}

/// 同一个别名被多处描述时并成一行：持有者取并集，状态**先到的说了算**。
///
/// 先到优先是因为两类事实的可靠性不同：会话里记的是挂载那一刻的真实结果
/// （含失败原话），加速档与文件索引只记"挂上了"；若后两者覆盖前者，
/// 一条挂失败的源会被静默说成可用。来源（origin）同理，先到者保留。
fn merge(
    map: &mut BTreeMap<String, CatalogInfo>,
    alias: String,
    origin: CatalogOrigin,
    state: CatalogState,
    holder: Option<CatalogHolder>,
) {
    match map.get_mut(&alias) {
        Some(existing) => {
            if let Some(holder) = holder
                && !existing.holders.contains(&holder)
            {
                existing.holders.push(holder);
                existing.holders.sort();
            }
        }
        None => {
            map.insert(
                alias.clone(),
                CatalogInfo {
                    alias,
                    origin,
                    state,
                    holders: holder.into_iter().collect(),
                },
            );
        }
    }
}

/// 此刻实例上**真挂着**的 catalog 别名（`duckdb_databases()` 事实，登记表不做第二份）。
///
/// 面板据此把源层的图标点亮：亮 = 这个别名此刻在 DuckDB 里能查，不亮 = 登记了但没挂。
/// 判据必须取 DuckDB 自己——`analysis_mount_state` 记的是"上次尝试的结果"，实例重启、
/// 手工 `DETACH`、别的会话挂/卸都会让它与事实脱节。
///
/// 没有实例 / 没有会话 = 空表（不伪造可用）；读失败也返回空——调用方拿到空只表示
/// "一个都没挂上"，不会因此把登记行当作已挂载。
pub fn attached_aliases() -> Vec<String> {
    with_instance_connection(|conn| {
        let mut statement = conn
            .prepare("SELECT database_name FROM duckdb_databases() ORDER BY database_name")
            .map_err(|error| format!("列不出实例上的 catalog：{error}"))?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| format!("列不出实例上的 catalog：{error}"))?;
        Ok(rows.filter_map(Result::ok).collect())
    })
    .unwrap_or_default()
}

/// `rds_tmp` 里此刻存在的临时表名（裸名，排序）。
///
/// 用途只有一个：给配方依赖提取（[`crate::duckdb::temp_table::requires::extract`]）当「已知表名表」。
/// 判据取 `memory.rds_tmp`：表源（结果集 / 载入副本）只落在这里；`memory.main` 里的
/// staging、`tmp_*` 产物都不是表源，列进来只会让配方依赖记下一张无法重放的"表"。
///
/// 没有实例 = 空（不伪造）；读失败也返回空，调用方只把它当"认不出来的名字不算依赖"。
pub fn temp_table_names() -> Vec<String> {
    with_instance_connection(|conn| {
        let mut statement = conn
            .prepare(
                "SELECT table_name FROM duckdb_tables()
                 WHERE database_name = 'memory'
                   AND schema_name = 'rds_tmp'
                   AND internal = false
                 ORDER BY table_name",
            )
            .map_err(|error| format!("列不出临时表：{error}"))?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| format!("列不出临时表：{error}"))?;
        Ok(rows.filter_map(Result::ok).collect())
    })
    .unwrap_or_default()
}

/// `database.schema` 此刻在不在（`duckdb_schemas()`）。
///
/// 只用于「配方依赖的文件源 schema 要不要重装」这类判断：没有实例 / 读失败 = 不在
/// （让调用方去重装，比假设它在更安全——重装是幂等 DDL）。
pub fn schema_present(database: &str, schema: &str) -> bool {
    with_instance_connection(|conn| {
        let mut statement = conn
            .prepare(
                "SELECT 1 FROM duckdb_schemas()
                 WHERE database_name = ? AND schema_name = ?
                 LIMIT 1",
            )
            .map_err(|error| format!("查 schema 失败：{error}"))?;
        let mut rows = statement
            .query_map([database, schema], |_row| Ok(()))
            .map_err(|error| format!("查 schema 失败：{error}"))?;
        Ok(rows.next().is_some())
    })
    .unwrap_or(false)
}

/// 对象种类：表 / 视图（面板图标与 small 标据此分）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogObjectKind {
    Table,
    View,
}

impl CatalogObjectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::View => "view",
        }
    }

    pub fn from_str(text: &str) -> Self {
        match text {
            "view" => Self::View,
            _ => Self::Table,
        }
    }
}

/// 一列（`duckdb_columns()` 一行，**按声明序**装进 [`CatalogObject::columns`]）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogColumn {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub comment: Option<String>,
}

/// 一个表 / 视图（含它的列）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogObject {
    pub schema: String,
    pub name: String,
    pub kind: CatalogObjectKind,
    pub comment: Option<String>,
    /// 视图没有这一项（DuckDB 给 NULL）
    pub estimated_size: Option<i64>,
    pub column_count: i64,
    /// 视图定义 / 建表 DDL（DuckDB 的原话）
    pub sql: Option<String>,
    pub temporary: bool,
    pub columns: Vec<CatalogColumn>,
}

/// 每个 catalog 当前可见的 schema 名（含暂时没有表 / 视图的空 schema）。
///
/// 树不能只从表 / 视图反推 schema：新建但还没建表的 `main`、`mock_*` 或源库空 schema
/// 会因为没有子节点而丢失展开箭头。系统 schema 的过滤由面板按产品口径处理，引擎只回原始事实。
pub fn schema_names_by_database() -> BTreeMap<String, Vec<String>> {
    with_instance_connection(|conn| {
        let mut statement = conn
            .prepare(
                "SELECT database_name, schema_name \
                 FROM duckdb_schemas() \
                 ORDER BY database_name, schema_name",
            )
            .map_err(|error| format!("列不出实例上的 schema：{error}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| format!("列不出实例上的 schema：{error}"))?;

        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for row in rows.filter_map(Result::ok) {
            let (database, schema) = row;
            let schemas = out.entry(database).or_default();
            if !schemas.contains(&schema) {
                schemas.push(schema);
            }
        }
        Ok(out)
    })
    .unwrap_or_default()
}

/// 每个 catalog 的 `schema → 表 / 视图（含列）`（一次全量读）。
///
/// 源层的子树直接用它内联：一条登记行 = 一个 catalog，对象与列本来就在实例里，
/// 不需要再为每一行走一次后台列举（那是给"源库直连"留的路，ATTACH 之后的表全在 DuckDB 这边）。
///
/// ## 为什么列也一起读（2026-12-23）
///
/// 面板三段（源 / 表 / 文件）都要求"加载过的对象展示到字段"。三条元数据查询都是纯
/// 目录读、不扫任何数据文件：本机实测 1000 张 × 8 列 = 对象 47 ms / 列 85 ms。
/// 按表懒加载会在展开时再打一次库，反而更慢，也让树形装配分成两条路径。
///
/// ## 口径
///
/// - 只取 `internal = false`：`information_schema` / `pg_catalog` 这些系统对象不进面板，
///   不再靠硬编码名单；
/// - `*_oid` 与 `tags` 不取：oid 重载即变（不能当身份），`tags` 实测恒为空 map；
/// - 列序按 `column_index`（**声明序**）——列序是信息，不能按名字排；
/// - 列找不到宿主对象时丢弃（表刚被删的竞态），不让悬空列冒出来；
/// - 读不到实例 / 读失败都返回空（调用方拿到空只表示"一个都没挂上"）。
pub fn objects_by_schema() -> BTreeMap<String, Vec<CatalogObject>> {
    with_instance_connection(|conn| {
        let mut objects = conn
            .prepare(
                "SELECT database_name, schema_name, table_name, 'table' AS kind, \
                        comment, estimated_size, column_count, sql, temporary \
                 FROM duckdb_tables() WHERE internal = false \
                 UNION ALL \
                 SELECT database_name, schema_name, view_name, 'view' AS kind, \
                        comment, CAST(NULL AS BIGINT), column_count, sql, temporary \
                 FROM duckdb_views() WHERE internal = false \
                 ORDER BY 1, 2, 3",
            )
            .map_err(|error| format!("列不出实例上的表：{error}"))?;
        let mut out: BTreeMap<String, BTreeMap<(String, String), CatalogObject>> = BTreeMap::new();
        let rows = objects
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<bool>>(8)?,
                ))
            })
            .map_err(|error| format!("列不出实例上的表：{error}"))?;
        for row in rows.filter_map(Result::ok) {
            let (alias, schema, name, kind, comment, estimated_size, column_count, sql, temporary) =
                row;
            out.entry(alias).or_default().insert(
                (schema.clone(), name.clone()),
                CatalogObject {
                    schema,
                    name,
                    kind: CatalogObjectKind::from_str(&kind),
                    comment,
                    estimated_size,
                    column_count: column_count.unwrap_or(0),
                    sql,
                    temporary: temporary.unwrap_or(false),
                    columns: Vec::new(),
                },
            );
        }

        let mut columns = conn
            .prepare(
                "SELECT database_name, schema_name, table_name, column_name, \
                        data_type, is_nullable, column_default, comment \
                 FROM duckdb_columns() WHERE internal = false \
                 ORDER BY database_name, schema_name, table_name, column_index",
            )
            .map_err(|error| format!("列不出实例上的列：{error}"))?;
        let rows = columns
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    CatalogColumn {
                        name: row.get::<_, String>(3)?,
                        data_type: row.get::<_, String>(4)?,
                        nullable: row.get::<_, Option<bool>>(5)?.unwrap_or(true),
                        default: row.get::<_, Option<String>>(6)?,
                        comment: row.get::<_, Option<String>>(7)?,
                    },
                ))
            })
            .map_err(|error| format!("列不出实例上的列：{error}"))?;
        for row in rows.filter_map(Result::ok) {
            let (alias, schema, table, column) = row;
            if let Some(object) = out
                .get_mut(&alias)
                .and_then(|schemas| schemas.get_mut(&(schema, table)))
            {
                object.columns.push(column);
            }
        }

        Ok(out
            .into_iter()
            .map(|(alias, objects)| (alias, objects.into_values().collect()))
            .collect())
    })
    .unwrap_or_default()
}

/// 借一条会话连接读元数据（**只读**：不建会话、不拿写车道）。
///
/// 优先 `data_objects` 会话——登记表挂出来的 catalog 就在它上面；这条会话还没建过时
/// 退到任意一条分析会话（`ATTACH` 是实例级事实，哪条连接查都是一样的结果）。
fn with_instance_connection<T>(
    f: impl FnOnce(&duckdb::Connection) -> Result<T, String>,
) -> Option<T> {
    let instance = super::instance::current()?;
    let session = instance
        .session_for_owner(super::federation::attach_mount::DATA_OBJECTS_OWNER)
        .or_else(|| {
            instance
                .sessions()
                .into_iter()
                .find_map(|info| instance.session(&info.id))
        })?;
    session.with_connection(f).ok()
}

#[cfg(test)]
mod tests {
    // 安全模式：精确导入，不通配
    use super::{CatalogHolder, CatalogInfo, CatalogOrigin, CatalogState, merge};
    use std::collections::BTreeMap;

    fn network(conn_id: &str) -> CatalogOrigin {
        CatalogOrigin::Network {
            conn_id: conn_id.to_string(),
            driver: "mysql".to_string(),
        }
    }

    /// 同一个别名被两条会话持有 → 只出一行，持有者记齐（这就是"一个源一条记录"的雏形）
    #[test]
    fn one_alias_stays_one_row_even_with_several_holders() {
        let mut map: BTreeMap<String, CatalogInfo> = BTreeMap::new();
        merge(
            &mut map,
            "shop".to_string(),
            network("C1"),
            CatalogState::Ready { tables: 3 },
            Some(CatalogHolder::Session("doc-a".to_string())),
        );
        merge(
            &mut map,
            "shop".to_string(),
            network("C1"),
            CatalogState::Ready { tables: 3 },
            Some(CatalogHolder::Session("doc-b".to_string())),
        );
        merge(
            &mut map,
            "shop".to_string(),
            network("C1"),
            CatalogState::Ready { tables: 3 },
            Some(CatalogHolder::Conn("C1".to_string())),
        );

        assert_eq!(map.len(), 1, "同一别名不得出两行");
        let row = map.get("shop").expect("应有这一行");
        assert_eq!(
            row.holders,
            vec![
                CatalogHolder::Session("doc-a".to_string()),
                CatalogHolder::Session("doc-b".to_string()),
                CatalogHolder::Conn("C1".to_string())
            ],
            "持有者要按稳定序排好（枚举声明序在前，字符串序在后）"
        );
    }

    /// 失败原话不能被后来的"挂上了"盖掉：先到者优先
    #[test]
    fn a_failure_is_not_silenced_by_a_later_success() {
        let mut map: BTreeMap<String, CatalogInfo> = BTreeMap::new();
        merge(
            &mut map,
            "orders".to_string(),
            network("C9"),
            CatalogState::Failed("扩展 mysql_scanner 未安装".to_string()),
            Some(CatalogHolder::Session("doc-a".to_string())),
        );
        merge(
            &mut map,
            "orders".to_string(),
            network("C9"),
            CatalogState::Ready { tables: 0 },
            Some(CatalogHolder::Conn("C9".to_string())),
        );

        let row = map.get("orders").expect("应有这一行");
        assert!(
            matches!(row.state, CatalogState::Failed(_)),
            "失败态被后来的 Ready 覆盖了，等于把挂载失败悄悄说成可用"
        );
        assert!(!row.is_ready());
    }

    /// 底座不算"用户加的源"
    #[test]
    fn a_base_catalog_is_not_a_source() {
        let mut map: BTreeMap<String, CatalogInfo> = BTreeMap::new();
        merge(
            &mut map,
            "analytics".to_string(),
            CatalogOrigin::Base {
                path: "D:/proj/.RSmeta/analytics.duckdb".to_string(),
            },
            CatalogState::Ready { tables: 0 },
            None,
        );
        let row = map.get("analytics").expect("应有这一行");
        assert!(!row.is_source());
    }
}
