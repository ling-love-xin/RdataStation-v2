// 责任: SQL 历史的**类型与筛选条件**——`HistoryFilter`（七维筛选的描述）、`SqlHistoryRecord`
//       （引擎 → 宿主的历史形状）、`SqlHistoryEntry`（执行路径 → 历史的写入参数）。
//
// 本文件不落盘：历史真正存在 SQLite（`persistence::sql_history_store`，全局库 / 项目库两档，
// 按连接归属选库）。这里只放"一条历史长什么样"和"要筛什么"，供 store / engine / app 三层共用。
//
// 被删掉的旧载体（2026-12）：`HistoryRecord` / `HistoryStore` 与手写 JSON 读写
// （`parse_history_json` / `serialize_history` / `escape_json` / `unescape_json`）、
// `GLOBAL_HISTORY_STORE` 惰性单例、`get_default_history_path()`（就是 `sql_history.json`
// 的来源），以及 `save_sql_history*` / `get_sql_history` / `query_sql_history` /
// `search_sql_history` / `clear_sql_history` / `remove_sql_history` 六个自由函数——
// 全仓零调用，调用方早已改走 `sql_history_store::ScopedHistory`。用户已拍板旧数据不留。

/// 历史记录筛选条件
#[derive(Debug, Default, Clone)]
pub struct HistoryFilter {
    /// 数据库类型筛选
    pub db_type: Option<String>,
    /// 驱动实现筛选（`mysql_native` / 插件提供的 `mysql` …；`None` = 全部）
    ///
    /// 【D8d / A-7】同一族可能有「官方原生」与「插件」两条实现：只看库类型
    /// 分不出语句到底是哪条驱动跑的，而用户排查「插件停用后行为变了」正需要这一维。
    pub driver_id: Option<String>,
    /// 连接 ID 筛选
    pub connection_id: Option<String>,
    /// 只显示成功的记录
    pub success_only: bool,
    /// 只显示失败的记录
    pub failed_only: bool,
    /// 时间范围开始（Unix 时间戳，毫秒）
    pub start_time: Option<u64>,
    /// 时间范围结束（Unix 时间戳，毫秒）
    pub end_time: Option<u64>,
    /// 搜索关键词（匹配 SQL 内容）
    pub keyword: Option<String>,
    /// 只看收藏（收藏的记录同时豁免容量裁剪，见 `sql_history_store::trim_to`）
    pub favorites_only: bool,
}

impl HistoryFilter {
    /// 创建空的筛选条件
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置数据库类型筛选
    pub fn with_db_type(mut self, db_type: String) -> Self {
        self.db_type = Some(db_type);
        self
    }

    /// 设置连接 ID 筛选
    pub fn with_connection_id(mut self, connection_id: String) -> Self {
        self.connection_id = Some(connection_id);
        self
    }

    /// 设置驱动实现筛选（D8d / A-7）
    pub fn with_driver_id(mut self, driver_id: String) -> Self {
        self.driver_id = Some(driver_id);
        self
    }

    /// 只显示成功的记录
    pub fn success_only(mut self) -> Self {
        self.success_only = true;
        self.failed_only = false;
        self
    }

    /// 只显示失败的记录
    pub fn failed_only(mut self) -> Self {
        self.failed_only = true;
        self.success_only = false;
        self
    }

    /// 设置时间范围
    pub fn with_time_range(mut self, start: u64, end: u64) -> Self {
        self.start_time = Some(start);
        self.end_time = Some(end);
        self
    }

    /// 设置搜索关键词
    pub fn with_keyword(mut self, keyword: String) -> Self {
        self.keyword = Some(keyword);
        self
    }

    /// 只看收藏
    pub fn favorites_only(mut self) -> Self {
        self.favorites_only = true;
        self
    }
}

/// SQL 历史记录（用于服务层）
#[derive(Debug, Clone)]
pub struct SqlHistoryRecord {
    pub id: String,
    pub sql: String,
    pub conn_id: Option<String>,
    pub db_type: Option<String>,
    /// 【B13】执行通道（`source` / `accelerated` / `federated`；老记录为 `None`）
    pub channel: Option<String>,
    /// 【联邦】参与本次执行的源别名（逗号分隔；非联邦档为 `None`；老记录为 `None`）
    pub sources: Option<String>,
    /// 【B5 余项】血缘（结果怎么来的；老记录为 `None`）
    pub lineage: Option<String>,
    /// 【D8】执行它的驱动 id（`drivers.id`；老记录为 `None`）
    pub driver_id: Option<String>,
    pub executed_at: chrono::DateTime<chrono::Utc>,
    pub duration_ms: Option<u64>,
    pub success: Option<bool>,
    pub error_message: Option<String>,
    pub rows_affected: Option<u64>,
    pub rows_returned: Option<u64>,
    /// 收藏（`is_favorite` 列；收藏的行不参与容量裁剪，面板据此画星标）
    pub is_favorite: bool,
}

/// SQL 历史写入参数
///
/// 成功与失败共用一条写入路径：**耗时 / 成功标志 / 失败原因 / 行数都必须来自真实执行**。
/// v1 的写法是 `mark_success(0)` + `db_type = "unknown"`，且失败查询根本不写历史，
/// 导致历史列表里耗时恒 0、成功恒真、失败不可见（无法用于排障）。
#[derive(Debug, Clone, Default)]
pub struct SqlHistoryEntry {
    /// 连接 ID（无显式连接时为空 → 落库为 `unknown`）
    pub conn_id: Option<String>,
    /// 数据库类型（取运行时连接信息；未知时为空 → 落库为 `unknown`）
    pub db_type: Option<String>,
    /// 执行耗时（毫秒）
    pub elapsed_ms: u64,
    /// 是否成功
    pub success: bool,
    /// 失败原因（成功时为空）
    pub error_message: Option<String>,
    /// 返回行数（行结果集）
    pub rows_returned: Option<u64>,
    /// 影响行数（作用于源库的写语句）
    pub rows_affected: Option<u64>,
    /// 【B13】执行通道（`source` / `accelerated` / `federated`；执行器知道它在哪一档上跑）
    pub channel: Option<String>,
    /// 【联邦】参与本次执行的源别名（逗号分隔；非联邦档为空）
    ///
    /// 写侧在**执行路径**上拼（它才知道这次到底挂了哪些源）；历史面板读它拼出
    /// “`MYSQL·联邦 · 源 mysql_src, pg_warehouse`”。
    pub sources: Option<String>,
    /// 【B5 余项】血缘（`原查询` / `下发筛选` / `排序下发` / `本地分析`…；提交方在
    /// `ExecTarget::lineage()` 统一取）——历史列表要能回答“这行结果怎么来的”
    pub lineage: Option<String>,
    /// 【D8】跑这条语句的**驱动 id**（执行路径从连接信息拿；不知道就空着，不编）
    pub driver_id: Option<String>,
}
