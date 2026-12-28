// 责任: 结果面板「执行类」请求的翻译（M6a-3-4b-2b）——把面板压进队列、宿主分派表原样交回的请求，
//       翻成一条可提交的重查（SQL + 落位 + 连接 + 附带的界面回写），或给出可读的拒绝理由。
//
// 为什么放在 app 而不是 result_panel：面板不认识执行通道（依赖只向下），也不该知道
// 「重查按哪条连接」；翻译只吃「结果条目 + 面板事实」，是纯函数，便于逐条断言。
//
// 边界（矩阵 §0 / §3）：
//   - 只翻**查数据**的请求（刷新 / 按条件重查 / 筛选设置应用 / 历史导航 / 引用行）；
//   - 分段取数（取下一段 / 取全部）自刀 1b 起也在这里：引擎已给 `after_row` / `fetch_all`
//     两档入口（`SqlExecuteOptions`），翻成 `Run(Append + after_row)` 与 `Run(Replace + all)`；
//     「取全部确认」（AskFetchAll）仍是宿主的事（弹确认浮层），不进翻译层；
//   - 写回提交（`CommitPending`）的语句生成在 [`build_commit`]：3-6-4 起是 `UPDATE`，
//     M7-2 起含新增行的 `INSERT` 与删行的 `DELETE`；重置格 / 撤销 / 重做仍在
//     `editor_result_edit`（那是纯内存，不写库）；
//   - 洞察（缺口 2）与结果持久化（缺口 3）同样交回上层，各自有归属。
//
// 落位口径照旧宿主 `host/results/*`：
//   - 刷新 / 按条件重查 / 筛选设置 / 历史导航 / 取全部 → `Replace`（原位换掉当前结果集）；
//   - 引用行 → `NewSet`（原结果保留，另起一份）；
//   - 取下一段 → `Append`（新段 move 并入当前那份，形状不一致由存储侧如实换掉）；
//   - 分组重查 → `Grouping`（分组页内嵌，不占结果槽）；
//   - 分析**不翻**：刀 10 起由宿主拦下，走进程内 DuckDB 桥接表（见 `editor_result_analysis`），
//     本层遇到它只给拒绝理由。

use editor_model::channel::ExecChannel;
use editor_model::contract::exec::{BoundStatement, FetchDirective};
use editor_model::ids::DocumentId;
use editor_model::result::Placement;
use gpui_kit::{App, Window};
use result_panel::changes::{
    commit_deletes_cells, commit_inserts_rows, commit_updates_cells, BindColumns, CastStyle,
    ChangeSet, QuoteStyle,
};
use result_panel::export::table_from_sql;
use result_panel::ports::ResultRequest;
use result_panel::rowset::{LocalRow, LocalRowSet};
use result_panel::store::ResultEntry;
use std::rc::Rc;

use crate::editor_result_store::{CommitInFlight, EditorResultStore};

use editor_services::sql::rewrite::{
    rewrite_as_count, rewrite_with_column_filter, rewrite_with_filter, rewrite_with_grouping,
    rewrite_with_order, rewrite_with_where, rewrite_with_where_order,
};

/// 面板侧的事实（翻译要用、但不在结果条目里的那几项）。
///
/// 由调用方从 `ResultPanel` 读好再传进来（`history_target` 这类读口要 `&App`，纯函数不该拿上下文）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PanelFacts {
    /// 筛选框当前文本（「按条件重查」的条件来源）
    pub filter: String,
    /// 历史后退 / 前进的目标（下标 + 该状态的 SQL）
    pub history: Option<(usize, String)>,
    /// 历史里指定下标的 SQL（箭头下拉选中某一条）
    pub history_at: Option<String>,
    /// 写回提交的草稿（`CommitPending` 时由宿主算好：语句文本 + 逐条映射 + 槽位）
    ///
    /// 为什么是 `Option<Result<…, String>>`：
    /// - 外层 `None` = 宿主没算（这条请求不是提交，或没有活动结果集）；
    /// - 内层 `Err` = 算了但**因为真实原因算不出来**（没有待提交变更 / 抽不出来源表 /
    ///   没有定位键 / 键列不在结果列里），原因原样带到拒绝文案里，不在这里重新猜一遍。
    pub commit: Option<Result<CommitDraft, String>>,
    /// 这份结果的连接方言（`mysql` / `postgres` / …；`None` = 宿主没解析出来）
    ///
    /// 只有「下发筛选」要看它：那条要按**每列 `CAST(col AS <方言的文本类型>) LIKE '%词%'`**
    /// 拼条件（`rewrite_with_filter`），而文本类型的名字各方言不同（MySQL `CHAR`、
    /// Oracle `VARCHAR2`、SQL Server `NVARCHAR(MAX)`、其余 `TEXT`）。方言在宿主侧从
    /// 连接记录同步读（`nav_runtime::load_entry`），翻译层只拿结果、不碰 I/O。
    pub dialect: Option<String>,
    /// 【K6b-3】分组页当前那条分组语句（`panel.group_query()`）
    ///
    /// 分组结果不进槽位（`Placement::Grouping` 被面板截走），所以「分组页列头排序」不能
    /// 用槽位条目的 `sql`——要用这条自己那一句去拼 ORDER BY 重跑。
    pub group_sql: Option<String>,
}

/// 方言 → `CAST` 的目标类型（`None` = 这个方言拼不出来，如实回绝而不是猜一个）。
///
/// 为什么必须分方言写：`CAST(x AS TEXT)` 在 MySQL 上直接语法错（那边要 `CHAR`），
/// `VARCHAR2` 只有 Oracle 认，`NVARCHAR(MAX)` 只有 SQL Server 认——猜错不是少个过滤，
/// 是下发一条跑不起来的语句。
pub fn filter_cast_type(dialect: &str) -> Option<&'static str> {
    match dialect {
        // MySQL / MariaDB：`CAST(... AS CHAR)` 是那边把任意值转文本的标准写法
        "mysql" => Some("CHAR"),
        // Oracle 没有 `TEXT` 类型，字符类型叫 `VARCHAR2`（`4000` 是它的通用上限）
        "oracle" => Some("VARCHAR2(4000)"),
        // SQL Server 的 `TEXT` 已废弃且不可用于 `LIKE`，用 `NVARCHAR(MAX)`
        "mssql" => Some("NVARCHAR(MAX)"),
        // PG / DuckDB / SQLite / 通用 ANSI 都认 `TEXT`
        "postgres" | "duckdb" | "sqlite" | "ansi" => Some("TEXT"),
        _ => None,
    }
}

/// 写回提交的草稿（宿主算好、出口原样发出去的一批语句）
#[derive(Debug, Clone, PartialEq)]
pub struct CommitDraft {
    /// 语句拼接（M7-2 起是三类：新增行的 `INSERT`、改格的 `UPDATE`、删行的 `DELETE`；
    /// 每类内部空行分隔，类与类之间也空行分隔）——**人读文本**：历史 / 回显用
    pub sql: String,
    /// 执行真值（K8b）：与 `sql` 同序的绑定模板 + 值，一类接一类（`INSERT` → `UPDATE` →
    /// `DELETE`）。发送侧要用它走绑定通道（K8b-2），不得把值拼回 `sql` 再发
    pub statements: Vec<BoundStatement>,
    /// 发出去之后登记在途的凭据（回执回来时按 `per_line` / `inserts` / `deletes` 回投）
    pub in_flight: CommitInFlight,
}

/// 一次重查的完整参数
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlRun {
    /// 要下发的语句
    pub sql: String,
    /// 落在哪
    pub placement: Placement,
    /// 用哪条连接（`None` = 跟会话绑定走；结果区重查一律按条目记的那条）
    pub connection: Option<String>,
    /// 历史导航要把面板的位置同步到这一格
    pub history_pos: Option<usize>,
    /// 要把改写后的语句写进面板「执行SQL」页签（按条件重查 / 筛选设置要展示）
    pub show_sql: bool,
    /// 交付前要说的一句话（去掉过 LIMIT 这类）；`None` = 不必说
    pub notice: Option<String>,
    /// 取数指令（刀 1b）：普通重查是缺省值；「取下一段」带 `after_row`、「取全部」带 `all`
    pub fetch: FetchDirective,
}

/// 翻译结果
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// 可提交
    Run(SqlRun),
    /// 写回提交（`CommitPending`）：在条目记的连接上发这批语句（`INSERT` / `UPDATE` /
    /// `DELETE`），**不落结果槽**
    ///
    /// 为什么单独一档而不是塞进 `Run`：提交与重查的结局处理不同——重查要把回执落进
    /// 结果槽（`Replace`/`NewSet`），提交只能登记在途、等回执回投变更集标记；
    /// 用同一档会让出口必须反查 `placement` 才知道"这条要不要 push 结果"。
    ///
    /// 第三项是**绑定语句**（K8b-2）：`SqlRun.sql` 只作历史 / 回显，执行走这一批模板 + 值。
    Commit(SqlRun, CommitInFlight, Vec<BoundStatement>),
    /// 这份结果做不了这件事：原因可读，界面照旧摆在状态栏
    Refused(String),
    /// 不属于本模块（分段 / 导出 / 本地视图 / 缺口项），原样交回上层
    Unrouted,
}

/// 提交之后要对面板做的回写（**由宿主执行**，网关不碰面板实体）
///
/// 为什么不给网关直接下发面板：宿主在 `flush_actions` 里正持着 `&mut self` 调出口，
/// 出口若回手 `host.read()` 就是「实体正在更新又被读」的硬 panic（gpui 的 `entity_map`
/// 直接中止）。所以出口只收「要干什么」，回写由宿主自己落地。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelWrite {
    /// 状态栏一句话（拒绝原因 / 去掉过 LIMIT 这类提示）
    Notice(String),
    /// 把改写后的语句摊到「执行SQL」页签
    ExecSql(String),
    /// 历史位置同步到某一格
    HistoryPos(usize),
}

/// 一条请求的结局（留痕 + 宿主据此回写）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// 已提交，附带要回写的那几项
    Submitted(Vec<PanelWrite>),
    /// 翻译层拒绝（原因要进状态栏）
    Refused(String),
    /// 不属于本模块
    Unrouted,
    /// 没有结果区
    NoResult,
    /// 执行通道拒绝（只读 / 未连接 / 提交失败）
    Failed(String),
}

/// 执行类出口：宿主把「请求 + 面板事实」递出去，网关翻成重查并提交，回执带面板回写。
///
/// 参数是 `Vec<(请求, 事实)>` 而不是 `Vec<请求>`：事实要在宿主侧读（`ResultPanel` 的
/// 历史指针是面板态，且只有宿主手里有面板实体）。
pub type ExecSink =
    Rc<dyn Fn(Vec<(ResultRequest, PanelFacts)>, &mut Window, &mut App) -> Vec<Reply>>;

/// 从存储里取当前活动结果条目（没有结果集时 `None`）
pub fn active_entry<'a>(
    store: &'a EditorResultStore,
    document: &DocumentId,
) -> Option<&'a ResultEntry> {
    store.active(document)
}

/// 把一条面板请求翻成重查参数。
///
/// 只做翻译，不落任何状态：`history_pos` / `show_sql` 由调用方拿到 `Plan::Run` 后再兑现。
pub fn plan(request: &ResultRequest, entry: Option<&ResultEntry>, facts: &PanelFacts) -> Plan {
    match request {
        // ---------- 刷新：原查询原位重跑 ----------
        ResultRequest::Refresh => {
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("这份结果没有可重跑的 SQL".to_string());
            };
            if entry.analysis {
                // 分析结果是当时那份已抓行算出来的，它的 SQL 跑不回原表
                return Plan::Refused(
                    "分析结果是当时那份已抓行算出来的，没有可重跑的源查询".to_string(),
                );
            }
            Plan::Run(SqlRun {
                sql: entry.sql.clone(),
                placement: Placement::Replace,
                connection: entry.connection.clone(),
                history_pos: None,
                show_sql: false,
                notice: entry.pushdown.as_ref().map(|_| {
                    "已按原查询重跑（筛选下发形态的重查随执行通道扩展）".to_string()
                }),
                fetch: FetchDirective::default(),
            })
        }
        // ---------- 统计行数：只数不落槽（`Count` 落位），原结果保持不动 ----------
        //
        // 为什么不读「已抓行数」：那受结果上限与 `LIMIT` 截断，用户问「一共多少行」要的是
        // 源库里的真值。`rewrite_as_count` 负责去掉顶层 `LIMIT` / `ORDER BY`，被去掉的
        // `LIMIT` 原文在这里如实提示——不说的话，数字变大了无从解释。
        ResultRequest::CountRows => {
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("这份结果没有可计数的查询".to_string());
            };
            if entry.analysis {
                return Plan::Refused(
                    "分析结果是当时那份已抓行算出来的，它的 SQL 数不到源表总行数".to_string(),
                );
            }
            match rewrite_as_count(&entry.sql) {
                Ok(rewritten) => Plan::Run(SqlRun {
                    sql: rewritten.sql,
                    placement: Placement::Count,
                    connection: entry.connection.clone(),
                    history_pos: None,
                    // 计数语句不摊进「执行SQL」页签：用户没写过这句，摆上去会让人以为自己执行了它
                    show_sql: false,
                    notice: rewritten.dropped_limit.map(|limit| {
                        format!("已去掉原查询的 {limit}（数总行数不能被上限截断）")
                    }),
                    fetch: FetchDirective::default(),
                }),
                Err(reason) => Plan::Refused(format!("这条查询数不了行数（{reason}）")),
            }
        }
        // ---------- 分组：`GROUP BY` 重查，结论只进「分组」页的内嵌网格（`Grouping` 落位） ----------
        //
        // 口径对齐 DBeaver：分组是「换视角看当前结果」，不是又跑出一份结果——所以落位给
        // `Grouping`（不建槽），回执由执行泵交给面板的 `set_group_projection`。分组键取面板
        // 给的列名（那是**当前结果**的列清单，不是原始表的列），因此分组作用在结果集的
        // 派生表上而不动原表。
        ResultRequest::RunGroupingQuery {
            columns,
            duplicates_only,
        } => {
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("这份结果没有可分组的数据".to_string());
            };
            if columns.is_empty() {
                return Plan::Refused("先选至少一个分组列".to_string());
            }
            match rewrite_with_grouping(&entry.sql, columns, *duplicates_only) {
                Ok(rewritten) => Plan::Run(SqlRun {
                    sql: rewritten.sql,
                    placement: Placement::Grouping,
                    connection: entry.connection.clone(),
                    history_pos: None,
                    // 分组语句是替用户拼的，不摊进「执行SQL」页签（那一页只该有用户写过的语句）；
                    // 「查的是哪句分组」由面板分组页自己的说明位（`group_query`）展示。
                    show_sql: false,
                    notice: rewritten.dropped_limit.map(dropped_notice),
                    fetch: FetchDirective::default(),
                }),
                Err(reason) => Plan::Refused(rewrite_refusal(&reason)),
            }
        }
        // ---------- 清除全部筛选 / 排序：回到结果链原始 SQL 重查 ----------
        ResultRequest::ClearFilterAndOrdering => {
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("没有可刷新的结果集".to_string());
            };
            let Some(origin) = entry
                .origin_sql
                .clone()
                .filter(|sql| !sql.trim().is_empty())
            else {
                return Plan::Refused("这份结果没留下原句，无法清除源库筛选".to_string());
            };
            Plan::Run(SqlRun {
                sql: origin,
                placement: Placement::Replace,
                connection: entry.connection.clone(),
                history_pos: None,
                show_sql: true,
                notice: Some("已清除筛选和排序，重新查询原始结果".to_string()),
                fetch: FetchDirective::default(),
            })
        }
        // ---------- 筛选框「运行」：select * from (原始SQL) where 条件 ----------
        ResultRequest::RunFilterAsQuery => {
            let condition = facts.filter.trim();
            if condition.is_empty() {
                return Plan::Refused("先填一个筛选条件再运行".to_string());
            }
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("没有可执行的结果集".to_string());
            };
            let base_sql = entry
                .origin_sql
                .as_deref()
                .map(str::trim)
                .filter(|sql| !sql.is_empty())
                .unwrap_or(entry.sql.as_str());
            match rewrite_with_where(base_sql, condition) {
                Ok(rewritten) => Plan::Run(SqlRun {
                    sql: rewritten.sql,
                    placement: Placement::Replace,
                    connection: entry.connection.clone(),
                    history_pos: None,
                    show_sql: true,
                    notice: rewritten.dropped_limit.map(dropped_notice),
                    fetch: FetchDirective::default(),
                }),
                Err(reason) => Plan::Refused(rewrite_refusal(&reason)),
            }
        }
        // ---------- 筛选设置「应用」：WHERE + 自定义 ORDER BY ----------
        ResultRequest::ApplyFilterSettings {
            where_text,
            order_text,
        } => {
            let condition = where_text.trim();
            if condition.is_empty() {
                return Plan::Refused("筛选条件为空，没什么可重查的".to_string());
            }
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("没有可执行的结果集".to_string());
            };
            let order = (!order_text.trim().is_empty()).then(|| order_text.trim());
            let base_sql = entry
                .origin_sql
                .as_deref()
                .map(str::trim)
                .filter(|sql| !sql.is_empty())
                .unwrap_or(entry.sql.as_str());
            match rewrite_with_where_order(base_sql, condition, order) {
                Ok(rewritten) => Plan::Run(SqlRun {
                    sql: rewritten.sql,
                    placement: Placement::Replace,
                    connection: entry.connection.clone(),
                    history_pos: None,
                    show_sql: true,
                    notice: rewritten.dropped_limit.map(dropped_notice),
                    fetch: FetchDirective::default(),
                }),
                Err(reason) => Plan::Refused(rewrite_refusal(&reason)),
            }
        }
        // ---------- 下发筛选：每列 CAST 后 LIKE，产生**新结果集**（原结果保留）----------
        //
        // 与「按条件重查」的区别（旧宿主 `host/results/{filter,sort}.rs` 同一套口径）：
        // - 按条件重查：用户给的是**一条 WHERE 条件**，原样拼进去，`Replace` 换掉当前结果；
        // - 下发筛选：用户给的是**关键词**，展开成「每列 `CAST(col AS <文本类型>) LIKE '%词%'`」，
        //   `NewSet` 在旁边开一份（原型 §5.5：下发产生新结果集，原结果保留）。
        //
        // 结果集的 `sql` 记**改写后的语句**：`Pushdown` 原料字段（`ResultEntry::pushdown`）
        // 在回执里没有通道可带（`ExecRequest` 目前只有 code / placement），所以刷新会重跑这条
        // 已包一层的语句——功能对、形状会多一层 `rds_filtered`。等执行契约扩了下发载荷再收口。
        ResultRequest::PushdownFilter { value } => {
            let needle = value.trim();
            if needle.is_empty() {
                return Plan::Refused("先填一个筛选词再下发".to_string());
            }
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("没有可下发的结果集".to_string());
            };
            let Some(dialect) = facts.dialect.as_deref() else {
                return Plan::Refused(
                    "读不到这份结果所在连接的方言，拼不出发下条件（连接记录缺失 / 未注册）"
                        .to_string(),
                );
            };
            let Some(cast) = filter_cast_type(dialect) else {
                return Plan::Refused(format!(
                    "这个方言（{dialect}）的文本类型本仓还没接，拼不出下发条件；改用筛选条「运行」"
                ));
            };
            match rewrite_with_filter(&entry.sql, &entry.columns, needle, cast) {
                Ok(rewritten) => Plan::Run(SqlRun {
                    sql: rewritten.sql,
                    placement: Placement::NewSet,
                    connection: entry.connection.clone(),
                    history_pos: None,
                    show_sql: true,
                    notice: rewritten.dropped_limit.map(dropped_notice),
                    fetch: FetchDirective::default(),
                }),
                Err(reason) => Plan::Refused(rewrite_refusal(&reason)),
            }
        }
        // ---------- 【K6b-2】列级按值筛选下发（对齐 DBeaver「Filter by value」） ----------
        //
        // 条件收敛到一列（不是关键词那套"每列 LIKE"），`value` 空 = 清掉这条筛选、回原句。
        ResultRequest::FilterColumn { column, value } => {
            let name = column.trim();
            if name.is_empty() {
                return Plan::Refused("这一列没有名字，筛不了".to_string());
            }
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("没有可筛选的结果集".to_string());
            };
            // 清除这条列筛选：回原句重跑（与「取消排序」同一落点）
            if value.trim().is_empty() {
                let Some(origin) = entry
                    .origin_sql
                    .clone()
                    .filter(|sql| !sql.trim().is_empty())
                else {
                    return Plan::Refused("这份结果没留下原句，清不掉这条筛选".to_string());
                };
                return Plan::Run(SqlRun {
                    sql: origin,
                    placement: Placement::Replace,
                    connection: entry.connection.clone(),
                    history_pos: None,
                    show_sql: true,
                    notice: None,
                    fetch: FetchDirective::default(),
                });
            }
            let Some(dialect) = facts.dialect.as_deref() else {
                return Plan::Refused(
                    "读不到这份结果所在连接的方言，拼不出发下条件（连接记录缺失 / 未注册）"
                        .to_string(),
                );
            };
            let Some(cast) = filter_cast_type(dialect) else {
                return Plan::Refused(format!(
                    "这个方言（{dialect}）的文本类型本仓还没接，拼不出下发条件；改用筛选条「运行」"
                ));
            };
            match rewrite_with_column_filter(&entry.sql, name, value, cast) {
                Ok(rewritten) => Plan::Run(SqlRun {
                    sql: rewritten.sql,
                    placement: Placement::Replace,
                    connection: entry.connection.clone(),
                    history_pos: None,
                    show_sql: true,
                    notice: rewritten.dropped_limit.map(dropped_notice),
                    fetch: FetchDirective::default(),
                }),
                Err(reason) => Plan::Refused(rewrite_refusal(&reason)),
            }
        }
        // ---------- 【K6】按列排序下发：select * from (原句去掉 LIMIT/ORDER BY) rds_sorted order by 列 ----------
        //
        // 为什么不本地重排：本地只能对"已抓到的这几百行"排，排序结果与源库的真顺序无关；
        // 下发之后顺序由源库给（数字列按数值、NULL 位置按方言），且作用在**全量**结果上。
        // `FetchDirective::default()` = 首屏一页：offset 归零，排序后从头看。
        ResultRequest::SortColumn { column, descending } => {
            let name = column.trim();
            if name.is_empty() {
                return Plan::Refused("这一列没有名字，排不了序".to_string());
            }
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("没有可排序的结果集".to_string());
            };
            match rewrite_with_order(&entry.sql, name, *descending) {
                Ok(rewritten) => Plan::Run(SqlRun {
                    sql: rewritten.sql,
                    placement: Placement::Replace,
                    connection: entry.connection.clone(),
                    history_pos: None,
                    show_sql: true,
                    notice: rewritten.dropped_limit.map(dropped_notice),
                    fetch: FetchDirective::default(),
                }),
                Err(reason) => Plan::Refused(rewrite_refusal(&reason)),
            }
        }
        // ---------- 【K6b-3】分组页排序下发：对分组语句拼 ORDER BY ----------
        //
        // 分组结果不进槽位，只能拿 `panel.group_query()` 那一句改；`show_sql` 与分组本身同口径
        // （分组语句是替用户拼的，不摊进「执行SQL」）。
        ResultRequest::SortGrouping { column, descending } => {
            let name = column.trim();
            if name.is_empty() {
                return Plan::Refused("这一列没有名字，排不了序".to_string());
            }
            let Some(group_sql) = facts
                .group_sql
                .clone()
                .filter(|sql| !sql.trim().is_empty())
            else {
                return Plan::Refused("分组页没有可重跑的分组语句".to_string());
            };
            match rewrite_with_order(&group_sql, name, *descending) {
                Ok(rewritten) => Plan::Run(SqlRun {
                    sql: rewritten.sql,
                    placement: Placement::Grouping,
                    connection: entry.and_then(|item| item.connection.clone()),
                    history_pos: None,
                    show_sql: false,
                    notice: rewritten.dropped_limit.map(dropped_notice),
                    fetch: FetchDirective::default(),
                }),
                Err(reason) => Plan::Refused(rewrite_refusal(&reason)),
            }
        }
        // ---------- 【K6】取消排序：回原句重跑 ----------
        //
        // 用 `origin_sql`（这条结果链第一次执行时留下的一句），不是 `entry.sql`——
        // 后者可能已经是「包了 rds_sorted 的排序句」，拿它重跑会越包越深。
        ResultRequest::SortReset => {
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("没有可取消排序的结果集".to_string());
            };
            let Some(origin) = entry
                .origin_sql
                .clone()
                .filter(|sql| !sql.trim().is_empty())
            else {
                return Plan::Refused("这份结果没留下原句，回不到未排序的状态".to_string());
            };
            Plan::Run(SqlRun {
                sql: origin,
                placement: Placement::Replace,
                connection: entry.connection.clone(),
                history_pos: None,
                show_sql: true,
                notice: None,
                fetch: FetchDirective::default(),
            })
        }
        // ---------- 【K9】写回成功后的回读刷新 ----------
        //
        // 与取消排序同一条路（都用 `origin_sql` 重跑替换），理由不同：这条是"库里的值
        // 可能被触发器 / 默认值 / 类型转换改过"，必须让格子显示库内真值。用 `origin_sql`
        // 而不是 `entry.sql`：后者可能已包了排序 / 筛选层，拿来重跑会越包越深。
        ResultRequest::RefreshAfterCommit => {
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("没有可刷新的结果集".to_string());
            };
            let Some(origin) = entry
                .origin_sql
                .clone()
                .filter(|sql| !sql.trim().is_empty())
            else {
                return Plan::Refused("这份结果没留下原句，刷新不了；请手动重跑".to_string());
            };
            Plan::Run(SqlRun {
                sql: origin,
                placement: Placement::Replace,
                connection: entry.connection.clone(),
                history_pos: None,
                show_sql: false,
                notice: Some("写回成功，已重新读取结果".to_string()),
                fetch: FetchDirective::default(),
            })
        }
        // ---------- 历史导航：按该状态的 SQL 原位重跑 ----------
        ResultRequest::NavigateHistory(_) => match facts.history.clone() {
            Some((position, sql)) => Plan::Run(SqlRun {
                sql,
                placement: Placement::Replace,
                connection: entry.and_then(|item| item.connection.clone()),
                history_pos: Some(position),
                show_sql: false,
                notice: None,
                fetch: FetchDirective::default(),
            }),
            None => Plan::Refused("没有可回退 / 前进的历史".to_string()),
        },
        ResultRequest::NavigateHistoryTo(position) => match facts.history_at.clone() {
            Some(sql) => Plan::Run(SqlRun {
                sql,
                placement: Placement::Replace,
                connection: entry.and_then(|item| item.connection.clone()),
                history_pos: Some(*position),
                show_sql: false,
                notice: None,
                fetch: FetchDirective::default(),
            }),
            None => Plan::Refused("这条历史已经不在状态里了".to_string()),
        },
        // ---------- 分析：**不**由执行通道承担（刀 10）----------
        //
        // 宿主已在 `dispatch_requests` 里就地拦下 `AnalysisCustom` / `Analysis`
        // （进程内 DuckDB 的桥接表执行，见 `editor_result_analysis`）。走到这里说明有
        // 人绕过了宿主——如实拒绝，比拿源库连接去跑一条引用本地结果集表的语句（源库
        // 上必然「表不存在」）安全。
        ResultRequest::Analysis { .. } => Plan::Refused(
            "分析走本地 DuckDB 桥接（见 editor_result_analysis），不经执行通道".to_string(),
        ),
        // ---------- 引用行：另起一份结果 ----------
        ResultRequest::OpenReferenceRows { sql } => {
            if sql.trim().is_empty() {
                return Plan::Refused("这条引用行查询没有可执行的 SQL".to_string());
            }
            Plan::Run(SqlRun {
                sql: sql.clone(),
                placement: Placement::NewSet,
                connection: entry.and_then(|item| item.connection.clone()),
                history_pos: None,
                show_sql: false,
                notice: None,
                fetch: FetchDirective::default(),
            })
        }
        // ---------- 取下一段（刀 1b）：原 SQL 窗口续取一页，新段 move 并入当前那份 ----------
        //
        // `after_row` = 已加载行数（不是源库行数）：跳行与取页都由引擎落成
        // `LIMIT/OFFSET` 窗口（`window_sql`），所以**续取是重跑**。顶层 `ORDER BY` 已由
        // 引擎提到窗口**外层**（K3），有排序的查询跨页有序；只有**原本就没有排序**的查询
        // 两段之间可能重复 / 跳行，这条取舍如实写进交付提示（引擎事实里也带 Moving）。
        // 判据用 `can_fetch_more`：这份结果报到底了就拒绝，不再白跑一遍窗口。
        ResultRequest::FetchMore => {
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("这份结果没有可续取的网格".to_string());
            };
            if entry.analysis {
                return Plan::Refused(
                    "分析结果是当时那份已抓行算出来的，续取拿不回它的源数据".to_string(),
                );
            }
            if !entry.can_fetch_more() {
                return Plan::Refused("已经取完了：这份结果没有更多行".to_string());
            }
            // 续取窗口的起点 = 已加载行数（不是源库行数）：落表档 `row_count()` 就是 `len`
            let loaded = entry.row_count();
            // 分析档执行面会给没有顶层 `ORDER BY` 的查询补一个全列稳定序（同一条 SQL
            // 重跑两次顺序一致），源库档做不到——两档的提示必须分开说，否则一句含糊的
            // "可能重复"会把分析档本来就稳的续取说得像不可靠。
            let notice = if entry.channel == ExecChannel::Source {
                "续取按窗口重跑：原查询 ORDER BY 不稳时，两段之间可能重复或跳过行".to_string()
            } else {
                "续取按窗口重跑：查询没有顶层 ORDER BY 时由分析引擎补全列排序，跨页不重不漏"
                    .to_string()
            };
            Plan::Run(SqlRun {
                sql: entry.sql.clone(),
                placement: Placement::Append,
                connection: entry.connection.clone(),
                history_pos: None,
                show_sql: false,
                notice: Some(notice),
                fetch: FetchDirective::page_after(loaded),
            })
        }
        // ---------- 取全部（刀 1b）：原查询从头一直取到底，原位换掉当前结果 ----------
        //
        // 落位必须是 `Replace` 而不是 `Append`：引擎的「取全部」是从**第 0 行**取到底
        // （`after_row` 与 `fetch_all` 同置时前者作废），接在已加载段后面会整段重行。
        // 没有 `can_fetch_more` 也照跑：用户刚在确认浮层点过「继续」，这里再拦一次
        // 反而把「我确定要重抓全量」拦掉了；到底之后回执的 `has_more` 自然归零。
        ResultRequest::FetchAll => {
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("这份结果没有可重抓的网格".to_string());
            };
            if entry.analysis {
                return Plan::Refused(
                    "分析结果是当时那份已抓行算出来的，重抓全部取不回它的源数据".to_string(),
                );
            }
            Plan::Run(SqlRun {
                sql: entry.sql.clone(),
                placement: Placement::Replace,
                connection: entry.connection.clone(),
                history_pos: None,
                show_sql: false,
                notice: None,
                fetch: FetchDirective::everything(),
            })
        }
        // ---------- 提交变更（3-6-4）：条目记的连接上发一批 UPDATE，不落槽 ----------
        ResultRequest::CommitPending => {
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("这份结果没有可提交的网格".to_string());
            };
            match facts.commit.clone() {
                Some(Ok(draft)) => {
                    // 解构而不是逐字段搬：`statements` 与 `sql` / `in_flight` 必须**同一批**，
                    // 分开取容易在后续改动里漂掉（回执对不上语句比执行失败更难查）
                    let CommitDraft {
                        sql,
                        statements,
                        in_flight,
                    } = draft;
                    let notice = (in_flight.skipped > 0).then(|| {
                        format!(
                            "{} 行被跳过（键值为 NULL、或新增行一格没填）：宁可少写一行，也不生成定位不到行的语句",
                            in_flight.skipped
                        )
                    });
                    Plan::Commit(
                        SqlRun {
                            sql,
                            placement: Placement::NoSet,
                            connection: entry.connection.clone(),
                            history_pos: None,
                            show_sql: false,
                            notice,
                            fetch: FetchDirective::default(),
                        },
                        in_flight,
                        statements,
                    )
                }
                Some(Err(reason)) => Plan::Refused(reason),
                None => Plan::Refused("没有待提交的变更".to_string()),
            }
        }
        // 取全部确认（宿主弹浮层）/ 导出 / 行编辑 / 本地视图 / 缺口项：不属于本模块
        _ => Plan::Unrouted,
    }
}

/// 写回提交的草稿：把「结果条目 + 变更集 + 行叠加层」拼成一批语句（纯函数，单测直接喂数据）
///
/// 判定顺序照旧实现 `submit_pending_changes`（`editor_body.rs:218-319`）的后几道，M7-2 起
/// 多了行叠加层的两类：
/// ① 有来源表名（旧 `default_table_name`）——三类语句都要它，先判；
/// ② 新增行（`locals.local_rows()`）：只带填过的列，整行全空的行跳过；
/// ③ 改格（`changes.pending_by_row()`）：被标删的行上的格编辑不进 `UPDATE`（那行马上要删）；
/// ④ 删行（`locals.deleted_rows()`）：按定位键 `WHERE`，键值 NULL 的行跳过；
/// ⑤ 三类都空 → 拒绝（"没有待提交的变更"）。
/// **在途提交**那道不在这里：它由宿主在发之前看 `commit_in_flight()`，出口在这里再判一次
/// 会因为"刚登记过"而误拒。
pub fn build_commit(
    document: &DocumentId,
    set_index: usize,
    entry: &ResultEntry,
    changes: Option<&ChangeSet>,
    locals: Option<&LocalRowSet>,
    cast: CastStyle,
    quote: QuoteStyle,
) -> Result<CommitDraft, String> {
    let table = table_from_sql(&entry.sql).ok_or_else(|| {
        "这份结果的 SQL 抽不出来源表名，无法生成写回语句（先按表查询取结果）".to_string()
    })?;
    let deleted = locals.map(|set| set.deleted_rows().clone()).unwrap_or_default();
    let pending = changes
        .map(|changes| changes.pending_by_row())
        .unwrap_or_default()
        .into_iter()
        .filter(|(row, _)| !deleted.contains(row))
        .collect::<std::collections::BTreeMap<_, _>>();
    let local_rows: Vec<LocalRow> = locals
        .map(|set| set.local_rows().to_vec())
        .unwrap_or_default();
    // 整行一格没填的"新增空行"不进语句：`INSERT INTO t () VALUES ()` 不是能跑的语法，
    // 而且用户常常先插一行、还没填就要提交别的东西
    let filled: Vec<LocalRow> = local_rows
        .into_iter()
        .filter(|row| row.cells.iter().any(|cell| !cell.trim().is_empty()))
        .collect();

    // 【D1a-2c】改格 / 删行要按键值回读原行：提交是边界动作，落表档在这里整表读回一次
    // （内存档只是一次引用计数 clone）。读不回来就整单回绝，不生成缺值的语句。
    let rows = entry
        .materialized_rows()
        .map_err(|error| format!("读取结果集失败：{error}"))?;

    let mut statements: Vec<String> = Vec::new();
    let mut bound: Vec<BoundStatement> = Vec::new();
    let mut inserts: Vec<u64> = Vec::new();
    let mut per_line: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut deletes: Vec<usize> = Vec::new();
    let mut skipped = 0usize;
    // 【K8b】绑定口径：值一律文本，只有 PG 要在占位符上带 `::text::<声明类型>`；
    // 声明类型从结果条目带（`with_column_types` 与 `columns` 同序，缺的填 `None`）
    // 【K8d】标识符引用按方言：MySQL 反引号，其余双引号
    let bind = BindColumns::with_types(&entry.column_types, cast).with_quote(quote);

    // ① 新增行
    if !filled.is_empty() {
        let generated = commit_inserts_rows(&table, &entry.columns, &filled, &bind)?;
        statements.push(generated.sql.trim_end().to_string());
        bound.extend(generated.statements);
        skipped += generated.skipped;
        inserts = generated.per_line;
    }
    // ② 改格
    if !pending.is_empty() {
        let Some(key) = entry.row_key() else {
            return Err("这份结果没有主键/唯一键，无法定位要更新的行".to_string());
        };
        let updates = commit_updates_cells(
            &table,
            &key,
            &entry.columns,
            &rows,
            // 真 NULL 位图随条目给到生成器（main 侧 C8c）：键值与 SET 值判 NULL 都以它为准
            Some(&entry.nulls),
            &pending,
            &bind,
        )?;
        statements.push(updates.sql.trim_end().to_string());
        bound.extend(updates.statements);
        skipped += updates.skipped;
        per_line = updates.per_line;
    }
    // ③ 删行
    if !deleted.is_empty() {
        let Some(key) = entry.row_key() else {
            return Err("这份结果没有主键/唯一键，无法定位要删除的行".to_string());
        };
        // 键列必须都在结果列里（`indices` 是私有读口，这里按同一判据判：每个键列都能在
        // 结果列里按原名找到）——不在就整份回绝，不让它掉进下面"键值全 NULL"的跳过分支
        if !key
            .columns()
            .iter()
            .all(|name| entry.columns.iter().any(|column| column == name))
        {
            return Err(format!(
                "键列 {} 不在结果列里（列名要按结果集里的原样给）",
                key.columns().join(", ")
            ));
        }
        // 键列已在列里，生成器此时只可能因为"键值全 NULL"报错——那些行一条也定位不到，
        // 如实计进跳过，其余类别照常提交
        match commit_deletes_cells(
            &table,
            &key,
            &entry.columns,
            &rows,
            Some(&entry.nulls),
            &deleted,
            &bind,
        ) {
            Ok(generated) => {
                statements.push(generated.sql.trim_end().to_string());
                bound.extend(generated.statements);
                skipped += generated.skipped;
                deletes = generated.per_line;
            }
            Err(_) => skipped += deleted.len(),
        }
    }
    if statements.is_empty() {
        return Err("没有待提交的变更".to_string());
    }
    Ok(CommitDraft {
        sql: format!("{}\n", statements.join("\n\n")),
        statements: bound,
        in_flight: CommitInFlight {
            document: document.clone(),
            set_index,
            per_line,
            inserts,
            deletes,
            skipped,
        },
    })
}

/// 去掉 LIMIT 时的提示（与旧宿主同一句话：不说用户会以为行凭空变多）
fn dropped_notice(limit: String) -> String {
    format!("已去掉原查询的 {limit}（按条件重查要能查到全部行）")
}

/// 改写失败的原因：原话放在前面，后面补一句可操作的建议
fn rewrite_refusal(reason: &str) -> String {
    format!("这条查询改写不了（{reason}）：先手动改 SQL 再重查")
}
