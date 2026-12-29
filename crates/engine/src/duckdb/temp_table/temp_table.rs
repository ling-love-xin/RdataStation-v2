use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use duckdb::Connection;
use shared::error::{CommonError, CoreError};

use crate::sql::SqlEngine;

/// 内存库（`Connection::open_in_memory`）的 catalog 名（DuckDB 固定叫 `memory`）。
///
/// [`TempTableManager::list_by_source`] 用它把「属于本库的表」与 `ATTACH` 进来的文件库表分开，
/// 避免清理时误删文件库里的同名表。
const IN_MEMORY_CATALOG: &str = "memory";

/// DuckDB 错误 → `CoreError`（本模块只做临时表维度的错误包装）。
fn db_error(e: duckdb::Error) -> CoreError {
    CoreError::common(CommonError::General(format!("DuckDB error: {e}")))
}

/// 临时表来源枚举
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TempTableSource {
    /// 查询结果转入分析 (q)
    Query,
    /// 洞察中间计算 (i)
    Insight,
    /// Mock 数据生成 (m)
    Mock,
    /// 插件临时数据 (p)
    Plugin,
    /// 源库表载入内存 (l)：数据对象面板「载入内存…」的落点。
    ///
    /// 与 `Query` 的区别只在语义：`q` 是**查询的产物**，`l` 是**源表的副本**
    /// （铁律第 34/35 条：复制轴的「复制」、寿命轴的「载入」）。
    Load,
}

impl TempTableSource {
    /// 获取来源缩写字母
    ///
    /// # 返回
    /// 单个字母缩写: q/i/m/p/l
    pub fn abbreviation(&self) -> &str {
        match self {
            TempTableSource::Query => "q",
            TempTableSource::Insight => "i",
            TempTableSource::Mock => "m",
            TempTableSource::Plugin => "p",
            TempTableSource::Load => "l",
        }
    }

    /// 获取用户可见性
    ///
    /// # 返回
    /// true 表示用户可见，false 表示不可见
    pub fn is_user_visible(&self) -> bool {
        !matches!(self, TempTableSource::Insight)
    }

    /// 该来源的临时表默认挂在谁名下（`TempTableManager` 的 `owner` 维度）。
    ///
    /// 只对**模块自建**的表有意义：编辑器结果集不走这里，它按文档 id 传 owner。
    /// 模块表（洞察 / mock / 插件 / 载入）归模块，关文档不收它们——它们的寿命由
    /// 模块自己的对象管理（洞察集合、mock 落地完即关、插件卸载）决定。
    pub fn default_owner(&self) -> &'static str {
        match self {
            TempTableSource::Query => "process",
            TempTableSource::Insight => "insight",
            TempTableSource::Mock => "mock",
            TempTableSource::Plugin => "plugin",
            TempTableSource::Load => "data_objects",
        }
    }

    /// 该来源的临时表**命名前缀**（清理时按这些前缀识别）。
    ///
    /// 仅洞察 / Mock / 插件三档保留前缀：它们不进面板，按前缀在登记表与库里识别。
    /// Query（结果集）/ Load（载入副本）去前缀——表名直接用描述名，表层展示与 SQL 引用一致；
    /// 这两档身份改由登记表 owner（[`Self::default_owner`]）与面板行 `key` 段识别，不再靠前缀。
    ///
    /// Mock 两套命名共存：v2 规范名 `tmp_m_…` 与 v1 沿用的 `temp_mock_…`（mock 保持 v1 表名是明确决策，见 mock 架构 D2），
    /// 所以清理必须按**多前缀**匹配，只认一套会漏掉另一套。
    pub fn prefixes(&self) -> &'static [&'static str] {
        match self {
            TempTableSource::Query => &[],
            TempTableSource::Insight => &["tmp_i_"],
            TempTableSource::Mock => &["tmp_m_", "temp_mock_"],
            TempTableSource::Plugin => &["tmp_p_"],
            TempTableSource::Load => &[],
        }
    }
}

/// 临时表配置
///
/// 不同类型临时表的清理策略
pub struct TempTableConfig {
    /// TTL 时间（秒），None 表示无限制
    pub ttl_secs: Option<u64>,
    /// 数量上限，None 表示无限制
    pub max_count: Option<usize>,
}

impl TempTableConfig {
    /// 洞察中间表配置：TTL 30 分钟、上限 100。
    ///
    /// 其余档位（Query / Load / Mock / Plugin）不设 TTL、不设上限，清场由项目切换 / 进程退出 /
    /// 模块自有回收节奏决定，故不再保留空配置构造器。
    pub fn insight() -> Self {
        TempTableConfig {
            ttl_secs: Some(1800), // 30分钟
            max_count: Some(100),
        }
    }
}

/// 临时表登记的数量概览（按来源分档）。
///
/// 用途是**可观测**：登记表只增不减时（K16 的病症），除了这张概览没有别的可见信号。
/// 权威来源仍是库本身（[`TempTableManager::list_by_source`]），这里只是计数。
pub struct TempTableStats {
    pub query: usize,
    pub insight: usize,
    pub mock: usize,
    pub plugin: usize,
    pub load: usize,
}

impl TempTableStats {
    /// 已认得的表合计（不含名字不带任何来源前缀的表）。
    pub fn total(&self) -> usize {
        self.query + self.insight + self.mock + self.plugin + self.load
    }
}

/// 生成一个**唯一**的临时表名：`[前缀]_{描述}_{紧凑时间戳}_{8 位随机}`。
///
/// 为什么需要随机尾巴：表名要内联进 SQL，而[`TempTableManager::generate_name`] 只到**秒**——
/// 同一秒建两张同描述的表会撞名（`CREATE TABLE` 直接失败）。
///
/// 前缀只给洞察 / Mock / 插件（[`TempTableSource::prefixes`]）；Query / Load 去前缀，
/// 表名直接用清洗后的描述名，表层展示与 SQL 引用一致。
pub fn generate_unique_name(source: TempTableSource, description: &str) -> String {
    let desc = sanitize_description(description);
    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S");
    let uniq = uuid::Uuid::new_v4().simple().to_string();
    match source.prefixes().first() {
        Some(prefix) => format!("{prefix}{desc}_{stamp}_{}", &uniq[..8]),
        None => format!("{desc}_{stamp}_{}", &uniq[..8]),
    }
}

/// 描述里只留 **ASCII** 字母 / 数字 / 下划线：这是**临时表名**的尺子。
///
/// 临时表名会以**裸名**内联进 SQL（`SELECT * FROM "<表名>"` 这类写法在引擎里不止一处），
/// 所以宁可窄：非 ASCII 一律换成下划线。持久表名不走这把尺子，见
/// [`sanitize_persistent_description`]。
pub(crate) fn sanitize_description(description: &str) -> String {
    let cleaned: String = description
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "tmp".to_string()
    } else {
        trimmed
    }
}

/// **持久表名**（`res_<描述>_<时间戳>`）的尺子：保留 Unicode 字母与数字。
///
/// 为什么与 [`sanitize_description`] 分开：
/// - 临时表名要内联进 SQL（裸名），只能留 ASCII；
/// - 持久表名的读 / 写 / 分发全路径都过 `quote_ident`（双引号包裹），中文合法；
/// - 而且持久表名是**给人认的**：`persistent_table_label` 按 `res_<描述>_<时间戳>`
///   反向解析成「订单明细 · 2026-11-15 10:30:00」。描述若被抹成 `tmp`，每张落库的表
///   都叫 `res_tmp_…`，用户认不出哪张是哪份结果（实现与那份注释的规格不符，2026-11-16 修）。
///
/// 规则：字母数字下划线保留，连续的其它字符折叠成一个 `_`，首尾不留 `_`；全空兜底 `tmp`。
pub(crate) fn sanitize_persistent_description(description: &str) -> String {
    let mut cleaned = String::with_capacity(description.len());
    let mut pending_sep = false;
    for c in description.chars() {
        if c.is_alphanumeric() || c == '_' {
            if pending_sep && !cleaned.is_empty() {
                cleaned.push('_');
            }
            pending_sep = false;
            cleaned.push(c);
        } else {
            pending_sep = true;
        }
    }
    let trimmed = cleaned.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "tmp".to_string()
    } else {
        trimmed
    }
}

/// 表名的 SQL 引用（`"name"`；内部双引号双写）。
pub(crate) fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// 删除一张**属于指定来源**的临时表，并同步登记表。
///
/// 与 [`TempTableManager::drop_by_source`] 的分工：本函数删**一张**（结果集被丢弃 /
/// 替换时只丢它自己那一张），那个删**一批**（项目切换 / 关闭时的清场）。
///
/// 幂等：表不存在也算成功。守卫分两种：
/// - 带前缀的档位（洞察 / Mock / 插件）：名字必须落在该来源前缀下；
/// - 去前缀的档位（Query / Load）：名字必须登记在该来源的 owner 名下（[`TempTableSource::default_owner`]），
///   未登记的表不允许走这条定向删除——放开就等于给了一把「传什么名字就删什么表」的刀。
pub fn drop_temp_table(
    conn: &Connection,
    source: TempTableSource,
    name: &str,
) -> Result<(), CoreError> {
    let guarded = if source.prefixes().is_empty() {
        crate::duckdb::DuckDBManager::temp_table_manager()
            .owner_of(name)
            .as_deref()
            == Some(source.default_owner())
    } else {
        source.prefixes().iter().any(|p| name.starts_with(p))
    };
    if !guarded {
        return Err(CoreError::common(CommonError::General(format!(
            "拒绝删除非本来源的临时表：{name}（{:?} 不在其名下）",
            source
        ))));
    }

    // 落点钉死：新表在 `rds_tmp`，历史表可能在 `memory.main`——两处都试一次（幂等）
    let mut sql = format!(
        "DROP TABLE IF EXISTS {}",
        super::temp_schema::qualified(name)
    );
    sql.push_str(&format!(
        "; DROP TABLE IF EXISTS memory.main.{}",
        quote_ident(name)
    ));
    conn.execute_batch(&sql).map_err(|e| {
        CoreError::common(CommonError::General(format!("删除临时表 {name} 失败: {e}")))
    })?;
    // 登记表同步摘掉：留着会让「登记数」与库里的实际张数对不上
    // （目录化后本文件位于 `duckdb/temp_table/` 下，`super` 指向 temp_table 目录；manager 用绝对路径）
    crate::duckdb::manager::DuckDBManager::temp_table_manager().unregister(name);
    Ok(())
}

/// 把一张已登记的临时表改名成**用户给定的裸名**（表层口径：表名就是 SQL 里的标识符）。
///
/// 用途：结果集进分析引擎时数据先按系统名建表（Arrow 直灌那条路不接名字），确认名字后
/// 再换成用户那个——不重搬一次数据，峰值仍是「批 + 表」两份。
///
/// 撞名按**覆盖**语义（表层不做"收养"：同名 = 同一张表）；登记册同步换名并保留原 owner，
/// 关文档 / 按档收批的凭据不变。旧名没登记时按 `Query` 档补登记，别让表变成无人认领。
pub fn rename_temp_table(
    conn: &Connection,
    old_name: &str,
    new_name: &str,
) -> Result<(), CoreError> {
    if old_name == new_name {
        return Ok(());
    }
    let manager = crate::duckdb::manager::DuckDBManager::temp_table_manager();
    let target = super::temp_schema::qualified(new_name);
    conn.execute_batch(&format!("DROP TABLE IF EXISTS {target}"))
        .map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "清同名旧表 {new_name} 失败: {e}"
            )))
        })?;
    manager.unregister(new_name);

    let source = super::temp_schema::qualified(old_name);
    conn.execute_batch(&format!(
        "ALTER TABLE {source} RENAME TO {}",
        quote_ident(new_name)
    ))
    .map_err(|e| {
        CoreError::common(CommonError::General(format!(
            "临时表改名 {old_name} → {new_name} 失败: {e}"
        )))
    })?;
    if !manager.rename(old_name, new_name) {
        manager.register(new_name, TempTableSource::Query.default_owner());
    }
    Ok(())
}

/// 临时表管理器
///
/// 负责临时表命名、TTL 清理、数量上限管理。
///
/// # 命名规则
/// 格式：`{描述}_{紧凑时间戳}_{8 位随机}`；只有洞察 / Mock / 插件三档前面带
/// `tmp_i_` / `tmp_m_`（含 v1 `temp_mock_`）/ `tmp_p_`。**Query（结果集）与 Load
/// （载入副本）去前缀**，身份靠登记表 owner 识别（见 [`TempTableSource::prefixes`]）。
///
/// # 清理规则
/// - 洞察中间表 (tmp_i_): TTL 30分钟，上限100，惰性清理
/// - 查询结果表 (Query，去前缀): 无 TTL/上限，项目关闭清理
/// - Mock 临时表 (tmp_m_): 无 TTL/上限，项目关闭清理
/// - 插件临时表 (tmp_p_): 无 TTL/上限，插件卸载清理
pub struct TempTableManager {
    /// 临时表注册表: 表名 -> 登记行（创建时间 + 谁生的）
    registry: Arc<RwLock<HashMap<String, TempEntry>>>,
    /// 全局 DuckDB 临时表上限
    global_max_tables: usize,
    /// 保护名单：被保护的表不参与 TTL / 上限清理。
    ///
    /// 用途：洞察表集合 = **会话工作集**（用户正在探索、可能随时对比/归档），
    /// 与纯中间计算表（多列子查询的临时结果，用完即弃）必须区别对待——
    /// 集合内的表若被 30 分钟 TTL 悄悄清掉，右栏集合条目就指向不存在的表。
    protected: Arc<RwLock<HashSet<String>>>,
}

/// 保护名单上限（D8）：工作集最多 20 张表不受 TTL / 上限清理。
///
/// 不加这条，"集合里的表都受保护"就等于把 TTL 关掉了——集合上限
/// （`max_count = 100`）与 TTL（30 分钟）都管不到它们，分析引擎内存只增不减。
/// 超出的部分**不报错、不撬掉已有保护**：按集合顺序（新在前）只留前 20 张，
/// 其余交回 TTL 管理，界面如实说明（不是悄悄降级）。
pub const PROTECTED_LIMIT: usize = 20;

/// 一条临时表登记：什么时候建的、谁生的。
///
/// `owner` 的用途**只有一个**：关文档 / 关模块时按它收掉那一批
/// （`AnalysisInstance::drop_temps_of`）。别名、TTL、数量上限都不看它——
/// 那些仍按表名前缀判，两套判据互不替代。
#[derive(Debug, Clone)]
struct TempEntry {
    created: Instant,
    owner: String,
}

impl TempTableManager {
    /// 创建新的临时表管理器。
    ///
    /// # 参数
    /// - `global_max_tables`: 全局 DuckDB 临时表上限（默认50）
    pub fn new(global_max_tables: usize) -> Self {
        TempTableManager {
            registry: Arc::new(RwLock::new(HashMap::new())),
            global_max_tables,
            protected: Arc::new(RwLock::new(HashSet::new())),
        }
    }

    /// 把一张表加入保护名单（TTL / 上限清理跳过它）。
    ///
    /// 幂等：已保护的表重复保护不报错，并返回 `true`（不占新名额）。
    ///
    /// 返回 `false` 表示**名额已满**（[`PROTECTED_LIMIT`]）：这张表保持
    /// 「不受保护」状态，照旧受 TTL / 上限清理管辖。调用方要把这件事
    /// 告诉用户，而不是当成功吞掉。
    pub fn protect(&self, name: &str) -> bool {
        let Ok(mut set) = self.protected.write() else {
            return false;
        };
        if set.contains(name) {
            return true;
        }
        if set.len() >= PROTECTED_LIMIT {
            return false;
        }
        set.insert(name.to_string());
        true
    }

    /// 保护名单上限（界面说明用，与 [`PROTECTED_LIMIT`] 同源）。
    pub fn protected_limit(&self) -> usize {
        PROTECTED_LIMIT
    }

    /// 把一张表移出保护名单（清理恢复对它的管理）。
    ///
    /// 幂等：不在名单里的表重复解除不报错。
    pub fn unprotect(&self, name: &str) {
        if let Ok(mut set) = self.protected.write() {
            set.remove(name);
        }
    }

    /// 查询是否受保护（清理决策用）。
    pub fn is_protected(&self, name: &str) -> bool {
        self.protected
            .read()
            .map(|set| set.contains(name))
            .unwrap_or(false)
    }

    /// 保护名单数量（日志 / 测试）。
    pub fn protected_count(&self) -> usize {
        self.protected.read().map(|set| set.len()).unwrap_or(0)
    }

    /// 执行惰性清理：移除过期的临时表。
    ///
    /// # 参数
    /// - `conn`: DuckDB 连接（用于实际执行 DROP TABLE）
    ///
    /// # 返回
    /// 清理的表名列表
    ///
    /// # 注意
    /// 此方法应在调用方主动调用时执行清理，而不是使用后台线程
    pub fn perform_lazy_cleanup(&self, conn: &Connection) -> Vec<String> {
        let tables_to_drop = {
            let mut reg = self.registry.write().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let mut to_drop = Vec::new();

            // 检查洞察中间表 TTL
            let ttl = Duration::from_secs(1800); // 30分钟
            for (name, entry) in reg.iter() {
                if name.starts_with("tmp_i_")
                    && !self.is_protected(name)
                    && now.duration_since(entry.created) >= ttl
                {
                    to_drop.push(name.clone());
                }
            }

            // 从注册表中移除
            for name in &to_drop {
                reg.remove(name);
            }

            to_drop
        };

        // 实际执行 DROP TABLE
        if !tables_to_drop.is_empty() {
            tracing::info!(
                "[TempTableManager] 清理 {} 个过期临时表",
                tables_to_drop.len()
            );

            for table_name in &tables_to_drop {
                let sql = format!("DROP TABLE IF EXISTS {}", table_name);
                if let Err(e) = conn.execute(&sql, []) {
                    tracing::warn!("[TempTableManager] 清理临时表 {} 失败: {}", table_name, e);
                }
            }
        }

        tables_to_drop
    }

    /// 生成临时表名称。
    ///
    /// # 参数
    /// - `source`: 表来源类型
    /// - `description`: 描述标识
    ///
    /// # 返回
    /// 符合命名规则的临时表名。
    ///
    /// 前缀档（洞察 / Mock / 插件）拼 `tmp_<abbr>_…`；去前缀档（Query / Load）直接用描述名。
    /// 与 [`generate_unique_name`] 同口径，只是这里只到秒、不带随机尾巴（测试 / 诊断用）。
    pub fn generate_name(&self, source: TempTableSource, description: &str) -> String {
        let now = chrono::Local::now();
        let timestamp = now.format("%Y%m%d%H%M%S");
        let desc = sanitize_description(description);
        match source.prefixes().first() {
            Some(prefix) => format!("{prefix}{desc}_{timestamp}"),
            None => format!("{desc}_{timestamp}"),
        }
    }

    /// 注册临时表。
    ///
    /// # 参数
    /// - `table_name`: 临时表名
    /// - `owner`: 谁生的（文档 id / `process` / `insight` / `mock` / `plugin:<id>`）。
    ///   只用于「关文档收掉这一批」，不影响前缀 / TTL 判据。
    ///
    /// # 注意
    /// 注册时触发洞察中间表的惰性清理
    pub fn register(&self, table_name: &str, owner: &str) {
        let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());
        registry.insert(
            table_name.to_string(),
            TempEntry {
                created: Instant::now(),
                owner: owner.to_string(),
            },
        );
        drop(registry);

        // 注册后触发惰性清理（针对洞察中间表）
        self.lazy_cleanup_insight_tables();
    }

    /// 某个 owner 名下登记着的临时表（**纯内存读**，不查库）。
    ///
    /// 关文档 / 关模块时先拿这份名单，再逐张 `drop_temp`——删除本身归分析实例
    /// （表落在 `memory.rds_tmp`，只有实例的连接能钉死落点）。
    pub fn list_by_owner(&self, owner: &str) -> Vec<String> {
        self.registry
            .read()
            .map(|registry| {
                registry
                    .iter()
                    .filter(|(_, entry)| entry.owner == owner)
                    .map(|(name, _)| name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 这张表登记在谁名下（诊断 / 测试用）。
    pub fn owner_of(&self, table_name: &str) -> Option<String> {
        self.registry
            .read()
            .ok()?
            .get(table_name)
            .map(|entry| entry.owner.clone())
    }

    /// 注销临时表。
    ///
    /// # 参数
    /// - `table_name`: 临时表名
    pub fn unregister(&self, table_name: &str) {
        if let Ok(mut registry) = self.registry.write() {
            registry.remove(table_name);
        }
    }

    /// 把一张已登记临时表改名为新名，**保留原 owner**（关文档 / 按档收批的凭据不变）。
    ///
    /// 旧名不在登记表时返回 `false`（调用方据此判定"这张表没走本登记册"）；新名已被
    /// 占用时不覆盖，返回 `false`。
    pub fn rename(&self, old_name: &str, new_name: &str) -> bool {
        let Ok(mut registry) = self.registry.write() else {
            return false;
        };
        if old_name == new_name {
            return true;
        }
        let Some(entry) = registry.remove(old_name) else {
            return false;
        };
        if registry.contains_key(new_name) {
            // 新名被占：把旧名放回去，不把表挪走
            registry.insert(old_name.to_string(), entry);
            return false;
        }
        registry.insert(new_name.to_string(), entry);
        true
    }

    /// 获取临时表数量。
    ///
    /// # 返回
    /// 当前注册的临时表总数
    pub fn count(&self) -> usize {
        self.registry.read().map(|r| r.len()).unwrap_or(0)
    }

    /// 获取指定前缀的临时表数量。
    ///
    /// # 参数
    /// - `prefix`: 表名前缀（如 "tmp_i_"）
    ///
    /// # 返回
    /// 匹配前缀的临时表数量
    pub fn count_by_prefix(&self, prefix: &str) -> usize {
        self.registry
            .read()
            .map(|r| r.keys().filter(|name| name.starts_with(prefix)).count())
            .unwrap_or(0)
    }

    /// 按来源统计登记表数量（日志 / 诊断；见 [`TempTableStats`]）。
    ///
    /// 带前缀档位按前缀匹配；去前缀档位（Query / Load）按登记表 owner 匹配。多前缀的来源（mock
    /// 同时有 `tmp_m_` 与 `temp_mock_`）按前缀**去重**计数，不会命中两套前缀算两次。
    pub fn stats(&self) -> TempTableStats {
        let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());
        let count = |source: TempTableSource| {
            registry
                .iter()
                .filter(|(name, entry)| {
                    if source.prefixes().is_empty() {
                        entry.owner == source.default_owner()
                    } else {
                        source.prefixes().iter().any(|p| name.starts_with(p))
                    }
                })
                .count()
        };
        TempTableStats {
            query: count(TempTableSource::Query),
            insight: count(TempTableSource::Insight),
            mock: count(TempTableSource::Mock),
            plugin: count(TempTableSource::Plugin),
            load: count(TempTableSource::Load),
        }
    }

    /// 惰性清理洞察中间表。
    ///
    /// 新建表时触发，扫描过期表自动 DROP，超上限则淘汰最旧表。
    ///
    /// # 返回
    /// 被清理的表名列表
    pub fn lazy_cleanup_insight_tables(&self) -> Vec<String> {
        let config = TempTableConfig::insight();
        let prefix = "tmp_i_";

        let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());

        let now = Instant::now();
        let mut cleaned = Vec::new();

        // 收集所有洞察中间表
        let mut insight_tables: Vec<_> = registry
            .iter()
            .filter(|(name, _)| name.starts_with(prefix))
            .map(|(name, entry)| (name.clone(), entry.created))
            .collect();

        // 按时间排序
        insight_tables.sort_by_key(|(_, time)| *time);

        // 清理过期表
        if let Some(ttl_secs) = config.ttl_secs {
            let ttl = Duration::from_secs(ttl_secs);
            let expired: Vec<_> = insight_tables
                .iter()
                // 保护名单（洞察表集合 = 会话工作集）不参与 TTL：用户可能正在探索它
                .filter(|(name, time)| !self.is_protected(name) && now.duration_since(*time) >= ttl)
                .map(|(name, _)| name.clone())
                .collect();

            for name in &expired {
                registry.remove(name);
                cleaned.push(name.clone());
            }

            // 更新 insight_tables 列表
            insight_tables.retain(|(name, _)| !expired.contains(name));
        }

        // 检查数量上限，淘汰最旧表（保护名单内的表不淘汰）
        if let Some(max_count) = config.max_count {
            let mut queue: Vec<_> = insight_tables
                .iter()
                .filter(|(name, _)| !self.is_protected(name))
                .map(|(name, time)| (name.clone(), *time))
                .collect();
            let mut drop_count = queue.len().saturating_sub(max_count);
            while drop_count > 0 {
                if let Some((oldest_name, _)) = queue.first() {
                    let oldest_name = oldest_name.clone();
                    registry.remove(&oldest_name);
                    cleaned.push(oldest_name);
                    queue.remove(0);
                    drop_count -= 1;
                } else {
                    break;
                }
            }
        }

        cleaned
    }

    /// 清理指定前缀的所有临时表。
    ///
    /// # 参数
    /// - `prefix`: 表名前缀
    ///
    /// # 返回
    /// 被清理的表名列表
    pub fn cleanup_by_prefix(&self, prefix: &str) -> Vec<String> {
        let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());

        let tables_to_remove: Vec<_> = registry
            .keys()
            .filter(|name| name.starts_with(prefix))
            .cloned()
            .collect();

        for name in &tables_to_remove {
            registry.remove(name);
        }

        tables_to_remove
    }

    /// 清理所有临时表。
    ///
    /// # 返回
    /// 被清理的表名列表
    pub fn cleanup_all(&self) -> Vec<String> {
        let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());

        let tables: Vec<_> = registry.keys().cloned().collect();
        registry.clear();
        tables
    }

    /// 清理指定插件的所有临时表。
    ///
    /// # 参数
    /// - `plugin_id`: 插件 ID
    ///
    /// # 返回
    /// 被清理的表名列表
    pub fn cleanup_plugin_tables(&self, plugin_id: &str) -> Vec<String> {
        let prefix = format!("tmp_p_{}_", plugin_id);
        self.cleanup_by_prefix(&prefix)
    }

    /// 列出属于某来源的临时表（**以库里的实际表为准**，不只看注册表）。
    ///
    /// 为什么不能只看注册表：注册表只在「新建时」写，进程里可能有没登记的表
    /// （旧版本建的、或上一次清理漏掉的），按前缀查库才是权威。
    /// 限定 `catalog = memory` 且 schema 只认 `main` / `rds_tmp`（第 3b 项之后新表都在
    /// `rds_tmp`，历史表留在 `main`）：`ATTACH` 进来的文件库表不是临时表，绝不能当成待清理对象。
    ///
    /// 去前缀档位（Query / Load）库里已无前缀可扫：按登记表 owner 取该档名单，再与库里实际表
    /// 求交（库里不存在的登记表死名不列）；未登记的历史表不在本档名单内，随整层清场兜底。
    pub fn list_by_source(
        conn: &Connection,
        source: TempTableSource,
    ) -> Result<Vec<String>, CoreError> {
        let prefixes = source.prefixes();
        let sql = SqlEngine::build_select(
            "information_schema.tables",
            &["table_name", "table_schema", "table_catalog"],
            None,
        );
        let registry = crate::duckdb::manager::DuckDBManager::temp_table_manager();
        let mut stmt = conn.prepare(&sql).map_err(db_error)?;
        let mut names = Vec::new();
        let mut rows = stmt.query([]).map_err(db_error)?;
        while let Some(row) = rows.next().map_err(db_error)? {
            let name: String = row.get(0).unwrap_or_default();
            let schema: String = row.get(1).unwrap_or_default();
            let catalog: String = row.get(2).unwrap_or_default();
            if catalog != IN_MEMORY_CATALOG
                || (schema != "main" && schema != super::temp_schema::SHARED_TEMP_SCHEMA)
            {
                continue;
            }
            let matches = if prefixes.is_empty() {
                registry.owner_of(&name).as_deref() == Some(source.default_owner())
            } else {
                prefixes.iter().any(|prefix| name.starts_with(prefix))
            };
            if matches {
                names.push(name);
            }
        }
        names.sort();
        names.dedup();
        Ok(names)
    }

    /// 删除连接上属于某来源的全部临时表（返回被删表名），并同步注册表。
    ///
    /// 表名取自库（见 [`Self::list_by_source`]）；注册表里同档的名字一并摘掉，
    /// 否则会留下指向已删表的死名（计数会一直报高）。带前缀档位按前缀匹配，去前缀档位按 owner 匹配。
    pub fn drop_by_source(
        &self,
        conn: &Connection,
        source: TempTableSource,
    ) -> Result<Vec<String>, CoreError> {
        let prefixes = source.prefixes();
        let mut targets = Self::list_by_source(conn, source)?;
        {
            let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());
            for (name, entry) in registry.iter() {
                let matches = if prefixes.is_empty() {
                    entry.owner == source.default_owner()
                } else {
                    prefixes.iter().any(|prefix| name.starts_with(prefix))
                };
                if matches && !targets.contains(name) {
                    targets.push(name.clone());
                }
            }
        }
        targets.sort();

        let mut dropped = Vec::new();
        for name in &targets {
            let sql = SqlEngine::build_drop_table(name, true);
            match conn.execute(&sql, []) {
                Ok(_) => {
                    self.unregister(name);
                    dropped.push(name.clone());
                }
                Err(e) => {
                    tracing::warn!("[TempTableManager] 清理临时表 {} 失败: {}", name, e)
                }
            }
        }
        Ok(dropped)
    }

    /// 整层兜底：清掉**登记表之外**、仍带旧 Query/Load 前缀（`tmp_q_` / `tmp_l_`）的孤儿旧表。
    ///
    /// 去前缀档（Query/Load）的按档列举只认在册名单；旧版本建的、没登记进册的历史表，
    /// 以及上一次清理漏掉的表，单档清场看不见它们。这条按库扫全层：前缀命中旧 Query/Load、
    /// 且不在登记表（任何 owner）内，才 DROP；在册表（哪怕带旧前缀）一律不动。
    ///
    /// 落点限定 `memory` 的 `main` / `rds_tmp`：ATTACH 进来的文件库表不是临时表，绝不误伤。
    pub fn drop_legacy_prefix_orphans(&self, conn: &Connection) -> Result<Vec<String>, CoreError> {
        const LEGACY_PREFIXES: &[&str] = &["tmp_q_", "tmp_l_"];
        let sql = SqlEngine::build_select(
            "information_schema.tables",
            &["table_name", "table_schema", "table_catalog"],
            None,
        );
        let mut stmt = conn.prepare(&sql).map_err(db_error)?;
        let mut rows = stmt.query([]).map_err(db_error)?;
        let mut candidates: Vec<String> = Vec::new();
        while let Some(row) = rows.next().map_err(db_error)? {
            let name: String = row.get(0).unwrap_or_default();
            let schema: String = row.get(1).unwrap_or_default();
            let catalog: String = row.get(2).unwrap_or_default();
            if catalog != IN_MEMORY_CATALOG
                || (schema != "main" && schema != super::temp_schema::SHARED_TEMP_SCHEMA)
            {
                continue;
            }
            if !LEGACY_PREFIXES.iter().any(|p| name.starts_with(p)) {
                continue;
            }
            // 在册（任何 owner）的表保留：只兜底没登记的孤儿
            if self.owner_of(&name).is_some() {
                continue;
            }
            candidates.push(name);
        }

        let mut dropped = Vec::new();
        for name in &candidates {
            let sql = SqlEngine::build_drop_table(name, true);
            match conn.execute(&sql, []) {
                Ok(_) => dropped.push(name.clone()),
                Err(e) => tracing::warn!("[TempTableManager] 兜底清理孤儿旧表 {name} 失败: {e}"),
            }
        }
        dropped.sort();
        Ok(dropped)
    }

    /// 全局临时表上限数量
    #[allow(dead_code)]
    pub fn global_max_tables(&self) -> usize {
        self.global_max_tables
    }
}

// ========== 测试 ==========
#[cfg(test)]
mod tests {
    use super::*;
    use crate::duckdb::manager::DuckDBManager;
    use crate::sql::ColumnDefInfo;

    #[test]
    fn test_temp_table_source_abbreviation() {
        assert_eq!(TempTableSource::Query.abbreviation(), "q");
        assert_eq!(TempTableSource::Insight.abbreviation(), "i");
        assert_eq!(TempTableSource::Mock.abbreviation(), "m");
        assert_eq!(TempTableSource::Plugin.abbreviation(), "p");
    }

    #[test]
    fn test_temp_table_source_visibility() {
        assert!(!TempTableSource::Insight.is_user_visible());
        assert!(TempTableSource::Query.is_user_visible());
        assert!(TempTableSource::Mock.is_user_visible());
        assert!(TempTableSource::Plugin.is_user_visible());
    }

    #[test]
    fn test_generate_table_name_format() {
        let manager = TempTableManager::new(50);
        // Query 去前缀：表名直接以描述开头（身份靠登记表 owner，不靠前缀）
        let name = manager.generate_name(TempTableSource::Query, "orders");

        assert!(name.starts_with("orders_"));
        assert!(!name.starts_with("tmp_"));
        assert_eq!(name.len(), "orders_".len() + 14); // description + timestamp (YYYYMMDDHHMMSS)
        // 对照：Insight 仍带前缀
        let insight = manager.generate_name(TempTableSource::Insight, "orders");
        assert!(insight.starts_with("tmp_i_orders_"));
    }

    #[test]
    fn test_register_and_unregister() {
        let manager = TempTableManager::new(50);
        assert_eq!(manager.count(), 0);

        manager.register("test_20260512143025", "test");
        assert_eq!(manager.count(), 1);

        manager.unregister("test_20260512143025");
        assert_eq!(manager.count(), 0);
    }

    #[test]
    fn test_temp_table_source_prefixes() {
        // mock 两套命名都要认（v2 规范名 + v1 沿用的 temp_mock_）
        assert!(TempTableSource::Mock.prefixes().contains(&"tmp_m_"));
        assert!(TempTableSource::Mock.prefixes().contains(&"temp_mock_"));
        assert_eq!(TempTableSource::Insight.prefixes().len(), 1);
        assert!(TempTableSource::Insight.prefixes().contains(&"tmp_i_"));
    }

    /// 按来源列 / 删临时表：以库为准（两套命名都要认），且不碰别的来源的表。
    #[test]
    fn test_list_and_drop_by_source_reads_the_database() {
        let conn = Connection::open_in_memory().expect("内存库");
        let cols = vec![ColumnDefInfo {
            name: "id".to_string(),
            data_type: "INTEGER".to_string(),
            unique: false,
            nullable: true,
        }];
        for name in ["tmp_m_a", "temp_mock_b", "tmp_i_c", "unrelated"] {
            conn.execute_batch(&SqlEngine::build_create_table(name, &cols, false))
                .expect("建表");
        }

        assert_eq!(
            TempTableManager::list_by_source(&conn, TempTableSource::Mock).expect("列出"),
            ["temp_mock_b".to_string(), "tmp_m_a".to_string()],
            "两套 mock 命名都要列出，别的来源与无关表不列"
        );

        let manager = TempTableManager::new(50);
        manager.register("tmp_m_a", "test");
        manager.register("temp_mock_b", "test");
        manager.register("tmp_i_c", "test");

        let dropped = manager
            .drop_by_source(&conn, TempTableSource::Mock)
            .expect("删除");
        assert_eq!(dropped, ["temp_mock_b".to_string(), "tmp_m_a".to_string()]);
        assert!(
            TempTableManager::list_by_source(&conn, TempTableSource::Mock)
                .expect("列出")
                .is_empty(),
            "删完应当为空"
        );
        assert_eq!(
            TempTableManager::list_by_source(&conn, TempTableSource::Insight).expect("列出"),
            ["tmp_i_c".to_string()],
            "别的来源不受影响"
        );
        assert_eq!(manager.count(), 1, "注册表只摘被删的那两个");
    }

    /// 整层兜底：清掉在册之外、带旧 `tmp_q_` / `tmp_l_` 前缀的孤儿表；在册表与其它前缀表不动。
    #[test]
    fn drop_legacy_prefix_orphans_keeps_registered_and_other_prefixes() {
        let conn = Connection::open_in_memory().expect("内存库");
        let cols = vec![ColumnDefInfo {
            name: "id".to_string(),
            data_type: "INTEGER".to_string(),
            unique: false,
            nullable: true,
        }];
        // 孤儿旧前缀（未登记）→ 应被兜底清掉；在册旧前缀 → 保留；其它前缀 / 无关表 → 保留
        for name in [
            "tmp_q_orphan",
            "tmp_l_orphan",
            "tmp_q_kept",
            "tmp_i_keep",
            "plain",
        ] {
            conn.execute_batch(&SqlEngine::build_create_table(name, &cols, false))
                .expect("建表");
        }
        let manager = TempTableManager::new(50);
        manager.register("tmp_q_kept", "process");

        let dropped = manager.drop_legacy_prefix_orphans(&conn).expect("兜底清理");
        assert_eq!(
            dropped,
            ["tmp_l_orphan".to_string(), "tmp_q_orphan".to_string()],
            "只兜底未登记的旧 Query/Load 孤儿表: {dropped:?}"
        );

        // 在册表保留，其它前缀与无关表保留
        for kept in ["tmp_q_kept", "tmp_i_keep", "plain"] {
            let exists = conn
                .query_row(
                    "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = ?",
                    duckdb::params![kept],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap_or(0);
            assert_eq!(exists, 1, "{kept} 不应被兜底清掉");
        }
        assert_eq!(manager.count(), 1, "在册表登记不被摘掉");
    }

    /// `ATTACH` 进来的文件库表**不是**临时表：即使名字带 `temp_mock_` 也不能被当清理对象。
    ///
    /// 两个 Windows 上的坑要在这里挡掉（2026-12-11 抓到一次并发跑全量时的红）：
    /// 1. 目录名带 nanos —— 只带 pid 时，同机并发的另一次 `cargo test` 会落到同一个目录，
    ///    前一个进程的文件句柄还没放干净，后一个就 `ATTACH` 失败；
    /// 2. `ATTACH` 短暂重试 —— 建完文件立刻挂，Windows 上句柄释放与杀软扫描都可能让
    ///    这一瞬返回「另一个程序正在使用此文件」。重试只吸收这几毫秒，不掩盖真错误
    ///    （真错误重试完仍然是错，原话照样抛出来）。
    #[test]
    fn test_list_by_source_ignores_attached_databases() {
        let conn = Connection::open_in_memory().expect("内存库");
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("rds_tt_attached_{}_{unique}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("临时目录");
        let file_db = dir.join("other.duckdb");

        // 文件库里放一张叫 temp_mock_x 的表（正是 mock 临时表的命名风格）
        {
            let file_conn = Connection::open(&file_db).expect("文件库");
            file_conn
                .execute_batch("CREATE TABLE temp_mock_x (id INTEGER);")
                .expect("建表");
        }
        let attach = SqlEngine::build_attach_database(&file_db.to_string_lossy(), "other_db");
        let mut last_error = None;
        let mut attached = false;
        for attempt in 0..5 {
            match conn.execute_batch(&attach) {
                Ok(()) => {
                    attached = true;
                    break;
                }
                Err(error) => {
                    last_error = Some(error);
                    std::thread::sleep(std::time::Duration::from_millis(20 * (attempt + 1)));
                }
            }
        }
        assert!(
            attached,
            "挂载失败（已重试 5 次）：{}",
            last_error
                .map(|error| error.to_string())
                .unwrap_or_else(|| "未知原因".to_string())
        );

        let listed = TempTableManager::list_by_source(&conn, TempTableSource::Mock).expect("列出");
        assert!(
            listed.is_empty(),
            "挂载进来的文件库表不应算作临时表: {listed:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_count_by_prefix() {
        let manager = TempTableManager::new(50);

        manager.register("tmp_i_col_amount_20260512143030", "test");
        manager.register("tmp_i_col_price_20260512143031", "test");
        // Query 去前缀，不再有 tmp_q_ 名；这里只验证前缀原语对带前缀档的匹配
        manager.register(
            "orders_20260512143025",
            TempTableSource::Query.default_owner(),
        );

        assert_eq!(manager.count_by_prefix("tmp_i_"), 2);
        assert_eq!(manager.count_by_prefix("tmp_q_"), 0);
        assert_eq!(manager.count_by_prefix("tmp_m_"), 0);
    }

    /// K16 ④：登记概览要按来源分档，且 mock 的两套前缀（`tmp_m_` / `temp_mock_`）不能算两次。
    #[test]
    fn test_stats_counts_by_source() {
        let manager = TempTableManager::new(50);

        // Query 去前缀：身份按登记表 owner（`process`），不靠前缀
        manager.register(
            "orders_20260512143025",
            TempTableSource::Query.default_owner(),
        );
        manager.register("tmp_i_col_amount_20260512143030", "test");
        manager.register("tmp_i_col_price_20260512143031", "test");
        manager.register("tmp_m_users_20260512143030", "test");
        manager.register("temp_mock_users", "test");
        manager.register("tmp_p_plugin_20260512143035", "test");
        // 既不靠前缀、owner 也不属于任何一档的表：不该被硬塞进某一档
        manager.register("unrelated_table", "test");

        let stats = manager.stats();
        assert_eq!(stats.query, 1);
        assert_eq!(stats.insight, 2);
        assert_eq!(stats.mock, 2, "两套 mock 前缀都要算上");
        assert_eq!(stats.plugin, 1);
        assert_eq!(stats.total(), 6, "合计不含名字不带前缀的表");
    }

    #[test]
    fn test_cleanup_by_prefix() {
        let manager = TempTableManager::new(50);

        manager.register("tmp_i_table1_20260512143030", "test");
        manager.register("tmp_i_table2_20260512143031", "test");
        manager.register(
            "table3_20260512143025",
            TempTableSource::Query.default_owner(),
        );

        let cleaned = manager.cleanup_by_prefix("tmp_i_");
        assert_eq!(cleaned.len(), 2);
        assert_eq!(manager.count(), 1);
    }

    #[test]
    fn test_cleanup_all() {
        let manager = TempTableManager::new(50);

        manager.register(
            "test1_20260512143025",
            TempTableSource::Query.default_owner(),
        );
        manager.register("tmp_m_test2_20260512143030", "test");
        manager.register("tmp_p_test3_20260512143035", "test");

        let cleaned = manager.cleanup_all();
        assert_eq!(cleaned.len(), 3);
        assert_eq!(manager.count(), 0);
    }

    #[test]
    fn test_cleanup_plugin_tables() {
        let manager = TempTableManager::new(50);

        manager.register("tmp_p_plugin1_sql_20260512143040", "test");
        manager.register("tmp_p_plugin1_data_20260512143041", "test");
        manager.register("tmp_p_plugin2_sql_20260512143042", "test");

        let cleaned = manager.cleanup_plugin_tables("plugin1");
        assert_eq!(cleaned.len(), 2);
        assert_eq!(manager.count(), 1);
    }

    #[test]
    fn test_lazy_cleanup_insight_tables_ttl() {
        let manager = TempTableManager::new(50);

        // 插入过期表
        let mut registry = manager.registry.write().unwrap();
        let expired_time = Instant::now()
            .checked_sub(Duration::from_secs(1801))
            .unwrap();
        registry.insert(
            "tmp_i_expired_20260512140000".to_string(),
            TempEntry {
                created: expired_time,
                owner: "test".to_string(),
            },
        );
        registry.insert(
            "tmp_i_fresh_20260512143000".to_string(),
            TempEntry {
                created: Instant::now(),
                owner: "test".to_string(),
            },
        );
        drop(registry);

        let cleaned = manager.lazy_cleanup_insight_tables();
        assert_eq!(cleaned.len(), 1);
        assert!(cleaned.contains(&"tmp_i_expired_20260512140000".to_string()));
        assert_eq!(manager.count(), 1);
    }

    #[test]
    fn test_lazy_cleanup_insight_tables_max_count() {
        let manager = TempTableManager::new(50);

        // 插入超过上限的表（上限100）
        let mut registry = manager.registry.write().unwrap();
        for i in 0..105 {
            let name = format!("tmp_i_test_{:04}_20260512140000", i);
            let time = Instant::now() + Duration::from_secs(i as u64);
            registry.insert(
                name,
                TempEntry {
                    created: time,
                    owner: "test".to_string(),
                },
            );
        }
        drop(registry);

        let cleaned = manager.lazy_cleanup_insight_tables();
        assert_eq!(cleaned.len(), 5);
        assert_eq!(manager.count_by_prefix("tmp_i_"), 100);
    }

    /// T21：保护名单 = 会话工作集。TTL 过期与超上限淘汰都跳过受保护的表。
    #[test]
    fn test_lazy_cleanup_skips_protected_tables() {
        let manager = TempTableManager::new(50);

        // 两张过期表，其中一张受保护
        {
            let mut registry = manager.registry.write().unwrap();
            let expired = Instant::now()
                .checked_sub(Duration::from_secs(3600))
                .unwrap();
            registry.insert(
                "tmp_i_protected_20260512140000".to_string(),
                TempEntry {
                    created: expired,
                    owner: "test".to_string(),
                },
            );
            registry.insert(
                "tmp_i_expired_20260512140001".to_string(),
                TempEntry {
                    created: expired,
                    owner: "test".to_string(),
                },
            );
        }
        manager.protect("tmp_i_protected_20260512140000");

        let cleaned = manager.lazy_cleanup_insight_tables();
        assert_eq!(
            cleaned,
            vec!["tmp_i_expired_20260512140001".to_string()],
            "受保护的表即使过期也不清理"
        );
        assert_eq!(manager.count(), 1, "受保护的表仍登记在册");

        // 解除保护后再清理：恢复管理
        manager.unprotect("tmp_i_protected_20260512140000");
        let cleaned = manager.lazy_cleanup_insight_tables();
        assert_eq!(cleaned.len(), 1);
        assert_eq!(manager.count(), 0);
    }

    /// D8：保护名额有上限，超出的不报错、也不撬掉已有保护。
    #[test]
    fn test_protect_stops_at_limit() {
        let manager = TempTableManager::new(50);
        for i in 0..PROTECTED_LIMIT {
            assert!(
                manager.protect(&format!("tmp_i_fill_{i:02}")),
                "名额内必须保护成功"
            );
        }
        assert_eq!(manager.protected_count(), PROTECTED_LIMIT);

        assert!(
            !manager.protect("tmp_i_over_01"),
            "第 21 张必须被拒绝（否则 TTL 形同关闭）"
        );
        assert_eq!(manager.protected_count(), PROTECTED_LIMIT);
        assert!(!manager.is_protected("tmp_i_over_01"));

        // 幂等重复保护不占名额、也返回成功
        assert!(manager.protect("tmp_i_fill_00"));
        assert_eq!(manager.protected_count(), PROTECTED_LIMIT);

        // 让出一个名额后，超出的那张可以再进来（不是永久拉黑）
        manager.unprotect("tmp_i_fill_00");
        assert!(manager.protect("tmp_i_over_01"));
        assert_eq!(manager.protected_count(), PROTECTED_LIMIT);
    }

    /// T21：数量上限淘汰同样跳过受保护的表（集合内表不被挤出上限）。
    #[test]
    fn test_lazy_cleanup_max_count_skips_protected() {
        let manager = TempTableManager::new(50);

        // 102 张表超上限（上限 100），最旧一张受保护
        let mut registry = manager.registry.write().unwrap();
        for i in 0..102 {
            let name = format!("tmp_i_test_{i:04}_20260512140000");
            let time = Instant::now() + Duration::from_secs(i as u64);
            registry.insert(
                name,
                TempEntry {
                    created: time,
                    owner: "test".to_string(),
                },
            );
        }
        drop(registry);
        manager.protect("tmp_i_test_0000_20260512140000");

        let cleaned = manager.lazy_cleanup_insight_tables();
        // 102 - 1(受保护) = 101 张要减到 100 → 只淘汰 1 张
        assert_eq!(cleaned.len(), 1, "受保护的最旧表不该被挤出上限");
        assert!(
            manager.is_protected("tmp_i_test_0000_20260512140000"),
            "保护标记与表都还在"
        );
        assert_eq!(manager.count_by_prefix("tmp_i_"), 101);
    }

    /// T21：`perform_lazy_cleanup`（旧 TTL 入口）同样尊重保护名单。
    #[test]
    fn test_perform_lazy_cleanup_skips_protected() {
        let manager = TempTableManager::new(50);
        let conn = Connection::open_in_memory().expect("内存库");
        conn.execute_batch(
            "CREATE TABLE tmp_i_p1 (id INTEGER); CREATE TABLE tmp_i_p2 (id INTEGER);",
        )
        .expect("建表");
        {
            let mut registry = manager.registry.write().unwrap();
            let expired = Instant::now()
                .checked_sub(Duration::from_secs(3600))
                .unwrap();
            registry.insert(
                "tmp_i_p1".to_string(),
                TempEntry {
                    created: expired,
                    owner: "test".to_string(),
                },
            );
            registry.insert(
                "tmp_i_p2".to_string(),
                TempEntry {
                    created: expired,
                    owner: "test".to_string(),
                },
            );
        }
        manager.protect("tmp_i_p1");

        let dropped = manager.perform_lazy_cleanup(&conn);
        assert_eq!(dropped, vec!["tmp_i_p2".to_string()]);
        // 被保护的表仍可查（库里还在）
        let remaining =
            TempTableManager::list_by_source(&conn, TempTableSource::Insight).expect("列出");
        assert_eq!(remaining, vec!["tmp_i_p1".to_string()]);
    }

    /// K16：统一的命名口——带前缀档（洞察 / Mock / 插件）前缀跟来源走；Query / Load 去前缀。
    /// 同秒同描述不撞名（随机尾巴兜底）。
    #[test]
    fn test_generate_unique_name_prefixes_and_stays_unique() {
        for (source, prefix) in [
            (TempTableSource::Insight, "tmp_i_"),
            (TempTableSource::Mock, "tmp_m_"),
            (TempTableSource::Plugin, "tmp_p_"),
        ] {
            let name = generate_unique_name(source, "result");
            assert!(
                name.starts_with(prefix),
                "{source:?} 的表名应落 {prefix} 前缀下（回收机制以此识别）: {name}"
            );
        }
        // Query / Load 去前缀：名字直接以描述开头，不带 tmp_ 前缀
        for source in [TempTableSource::Query, TempTableSource::Load] {
            let name = generate_unique_name(source, "result");
            assert!(name.starts_with("result_"), "{source:?} 去前缀: {name}");
            assert!(!name.starts_with("tmp_"), "{source:?} 不应带前缀: {name}");
        }

        let a = generate_unique_name(TempTableSource::Query, "result");
        let b = generate_unique_name(TempTableSource::Query, "result");
        assert_ne!(a, b, "同一秒建两张同描述的表不得撞名");
    }

    /// 定向删除：名字必须属于该来源，否则拒——否则这就是一把「传什么名字就删什么表」的刀。
    #[test]
    fn test_drop_temp_table_refuses_other_sources() {
        let conn = Connection::open_in_memory().expect("内存连接");
        // 洞察表（tmp_i_ 前缀）不属于 Query 档；Query 去前缀后按 owner 守卫，跨档一律拒
        let err = drop_temp_table(&conn, TempTableSource::Query, "tmp_i_someone_else")
            .expect_err("跨来源的表名应被拒");
        assert!(err.to_string().contains("拒绝删除"), "错误口径: {err}");
    }

    /// 定向删除的正路：表真的没、登记也同步摘掉（否则「登记数」与库里张数会对不上）。
    #[test]
    fn test_drop_temp_table_drops_and_unregisters() {
        let conn = Connection::open_in_memory().expect("内存连接");
        let name = generate_unique_name(TempTableSource::Query, "drop_check");
        conn.execute_batch(&format!("CREATE TABLE {} (id INTEGER)", quote_ident(&name)))
            .expect("建表");
        // Query 档守卫按 owner（`process`）匹配，登记 owner 必须一致
        DuckDBManager::register_temp_table(&name, TempTableSource::Query.default_owner());
        // 用**全名**当前缀断言：并行跑的用例可能也登记了同名表，不能用前缀计数
        assert_eq!(
            DuckDBManager::temp_table_manager().count_by_prefix(&name),
            1,
            "建完应当被登记"
        );

        drop_temp_table(&conn, TempTableSource::Query, &name).expect("删表");
        let still_there = conn
            .query_row(
                "SELECT COUNT(*) FROM information_schema.tables
                 WHERE table_catalog = 'memory' AND table_schema = 'rds_tmp' AND table_name = ?",
                duckdb::params![name],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0);
        assert_eq!(still_there, 0, "表应已删除");
        assert_eq!(
            DuckDBManager::temp_table_manager().count_by_prefix(&name),
            0,
            "登记表也要同步摘掉"
        );
    }
}
