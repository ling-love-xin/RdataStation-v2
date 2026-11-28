// 责任: 结果面板「执行类」请求的翻译（M6a-3-4b-2b）——把面板压进队列、宿主分派表原样交回的请求，
//       翻成一条可提交的重查（SQL + 落位 + 连接 + 附带的界面回写），或给出可读的拒绝理由。
//
// 为什么放在 app 而不是 result_panel：面板不认识执行通道（依赖只向下），也不该知道
// 「重查按哪条连接」；翻译只吃「结果条目 + 面板事实」，是纯函数，便于逐条断言。
//
// 边界（矩阵 §0 / §3）：
//   - 只翻**查数据**的请求（刷新 / 按条件重查 / 筛选设置应用 / 历史导航 / 分析 / 引用行）；
//   - 分段取数（取下一段 / 取全部 / 取全部确认）不在这里：新执行契约没有 `Segment` 形态，
//     属执行通道扩展（矩阵 §3-1），这里不假装能翻；
//   - 行编辑与变更集提交（`CommitPending` / 行增删 / 重置格）不在这里：写库路径归 M7-6，
//     且用户口径对非结果集表格只要读 / 排序 / 筛选；
//   - 洞察（缺口 2）与结果持久化（缺口 3）同样交回上层，各自有归属。
//
// 落位口径照旧宿主 `host/results/*`：
//   - 刷新 / 按条件重查 / 筛选设置 / 历史导航 → `Replace`（原位换掉当前结果集）；
//   - 分析 / 引用行 → `NewSet`（原结果保留，另起一份）；
//   - 分组重查要 `Grouping` 落位（分组页内嵌），新 `Placement` 只有三档，故暂不翻（交回）。

use editor_model::ids::DocumentId;
use editor_model::result::Placement;
use gpui_kit::{App, Window};
use result_panel::ports::ResultRequest;
use result_panel::store::ResultEntry;
use std::rc::Rc;

use crate::editor_result_store::EditorResultStore;

use editor_services::sql::rewrite::{rewrite_with_where, rewrite_with_where_order};

/// 面板侧的事实（翻译要用、但不在结果条目里的那几项）。
///
/// 由调用方从 `ResultPanel` 读好再传进来（`history_target` 这类读口要 `&App`，纯函数不该拿上下文）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PanelFacts {
    /// 筛选框当前文本（「按条件重查」的条件来源）
    pub filter: String,
    /// 历史后退 / 前进的目标（下标 + 该状态的 SQL）
    pub history: Option<(usize, String)>,
    /// 历史里指定下标的 SQL（箭头下拉选中某一条）
    pub history_at: Option<String>,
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
}

/// 翻译结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// 可提交
    Run(SqlRun),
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
            })
        }
        // ---------- 筛选框「运行」：select * from (原SQL) where 条件 ----------
        ResultRequest::RunFilterAsQuery => {
            let condition = facts.filter.trim();
            if condition.is_empty() {
                return Plan::Refused("先填一个筛选词再运行".to_string());
            }
            let Some(entry) = entry.filter(|item| item.has_grid()) else {
                return Plan::Refused("没有可执行的结果集".to_string());
            };
            match rewrite_with_where(&entry.sql, condition) {
                Ok(rewritten) => Plan::Run(SqlRun {
                    sql: rewritten.sql,
                    placement: Placement::Replace,
                    connection: entry.connection.clone(),
                    history_pos: None,
                    show_sql: true,
                    notice: rewritten.dropped_limit.map(dropped_notice),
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
            match rewrite_with_where_order(&entry.sql, condition, order) {
                Ok(rewritten) => Plan::Run(SqlRun {
                    sql: rewritten.sql,
                    placement: Placement::Replace,
                    connection: entry.connection.clone(),
                    history_pos: None,
                    show_sql: true,
                    notice: rewritten.dropped_limit.map(dropped_notice),
                }),
                Err(reason) => Plan::Refused(rewrite_refusal(&reason)),
            }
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
            }),
            None => Plan::Refused("这条历史已经不在状态里了".to_string()),
        },
        // ---------- 分析 / 引用行：另起一份结果 ----------
        ResultRequest::Analysis { sql } => {
            if sql.trim().is_empty() {
                return Plan::Refused("这条分析没有可执行的 SQL".to_string());
            }
            Plan::Run(SqlRun {
                sql: sql.clone(),
                placement: Placement::NewSet,
                connection: entry.and_then(|item| item.connection.clone()),
                history_pos: None,
                show_sql: false,
                notice: None,
            })
        }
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
            })
        }
        // 分段取数 / 导出 / 行编辑 / 本地视图 / 缺口项：不属于本模块
        _ => Plan::Unrouted,
    }
}

/// 去掉 LIMIT 时的提示（与旧宿主同一句话：不说用户会以为行凭空变多）
fn dropped_notice(limit: String) -> String {
    format!("已去掉原查询的 {limit}（按条件重查要能查到全部行）")
}

/// 改写失败的原因：原话放在前面，后面补一句可操作的建议
fn rewrite_refusal(reason: &str) -> String {
    format!("这条查询改写不了（{reason}）：先手动改 SQL 再重查")
}
