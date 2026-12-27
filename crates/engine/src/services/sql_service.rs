use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::cache::get_query_cache;
use crate::connection_manager::ConnectionManager;
use crate::driver::fetch::{Applied, Consistency, Exhausted, LimitImpl, StopReason};
use crate::driver::traits::{CANCELLED_BY_CLIENT_REASON, DynDatabase};
use crate::persistence::history_store::{self, SqlHistoryEntry};
use crate::sql::SqlEngine;
use crate::sql::{SqlDialect, SqlStatementType};
use shared::error::{CoreError, DatabaseError};
use shared::models::{QueryResult, Value};
/// 事务状态结果
#[derive(Debug)]
pub struct TransactionStatusResult {
    pub conn_id: String,
    pub is_in_transaction: bool,
    pub transaction_start_time_ms: Option<u64>,
    pub transaction_duration_ms: Option<u64>,
}

/// SQL 执行服务
///
/// 负责 SQL 查询的执行和管理，包括：
/// - 执行查询
/// - 执行事务
/// - 取消查询
/// - SQL 历史记录
pub struct SqlService {
    manager: Arc<ConnectionManager>,
    /// 【T2c-1】每条连接**已应用**的会话 schema（`None` = 连接默认）
    ///
    /// `SET search_path` / `USE` 都是会话级状态：绑定后不解绑就残留。这里记住「上一个
    /// 是什么」，解绑（`schema = None`）时才发得出一条恢复语句——否则用户点了「默认」，
    /// 未限定名仍解析到上一个 schema（真机实测：本该报「表不存在」却查到了旧 schema 的表）。
    session_schemas: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

/// SQL 执行结果
#[derive(Debug)]
pub struct SqlExecuteResult {
    /// 查询结果
    pub result: QueryResult,
    /// 执行耗时（毫秒）
    pub elapsed_ms: u64,
    /// 结果是否被截断（超出最大行数限制）
    pub truncated: bool,
    /// 本次执行的审计留痕（C6d：结果面板徽标的数据源）
    pub audit: AuditMark,
    /// 取数通道的**实际生效事实**（B3）：`Some` = 走了 `execute_paged`（逐页取、到上限停）；
    /// `None` = 老路径（事务 / 写语句 / 命中缓存），此时 `truncated` 仍是事后截断的结论。
    pub applied: Option<Applied>,
}

impl SqlExecuteResult {
    /// 本次取数**实际**生效的事实 → 界面投影（`shared::fetch_facts`）
    pub fn fetch_facts(&self) -> exec_channel::FetchFacts {
        fetch_facts(self.applied)
    }
}

/// 取数事实 → 界面投影（纯函数，`applied = None` 时两项都 `Unknown`）
///
/// "没走取数通道"（事务 / 写语句 / 命中缓存）不是 `ClientSideStop`，也不是 `None`：
/// 那是"不知道"，界面必须显示"无法判定"。`scanned_hint` 不往外带（诊断数字留在引擎日志）。
pub fn fetch_facts(applied: Option<Applied>) -> exec_channel::FetchFacts {
    use crate::driver::fetch::{Consistency, LimitImpl, StopReason};
    use exec_channel::{FetchConsistency, FetchFacts, FetchLimit, FetchStop};

    let Some(applied) = applied else {
        return FetchFacts::default();
    };
    FetchFacts {
        limit: match applied.limit {
            LimitImpl::ServerSide => FetchLimit::ServerSide,
            LimitImpl::ClientSideStop => FetchLimit::ClientSideStop,
            LimitImpl::None => FetchLimit::None,
            LimitImpl::Unknown => FetchLimit::Unknown,
        },
        consistency: match applied.consistency {
            Consistency::Moving => FetchConsistency::Moving,
            Consistency::Stable => FetchConsistency::Stable,
        },
        stop: match applied.stop {
            StopReason::Exhausted => FetchStop::Exhausted,
            StopReason::ServerLimit => FetchStop::ServerLimit,
            StopReason::Cap => FetchStop::PageCap,
            StopReason::RowBudget => FetchStop::RowBudget,
            StopReason::ByteBudget => FetchStop::ByteBudget,
            // 驱动的「说不清」到界面同样是「说不清」：不把它抬成任何一个具体原因。
            StopReason::Unstated => FetchStop::Unknown,
        },
    }
}

/// 本次执行是否进了审计、以及当时绑定的是哪个环境。
///
/// 这是**执行时的事实**，不是回查日志：面板拿它在结果头显示"本条已记入审计"，
/// 不额外查库、不引入"日志还没 flush 完"的竞态。
///
/// `written == false` 有两种含义，界面不该区分，但实现上必须如实：
/// ① 审计档位没开（`sql_log` 关）；② 这条语句没走到审计写点（缓存命中 / 批处理路径 /
/// 被策略拦截——后两种各自另有事件口径）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuditMark {
    /// 是否真的写了一条 `audit.sql` 记录（放行档 `sql_log` 为真时才是 true）
    pub written: bool,
    /// 执行时的环境名（`None` = 连接未绑定环境）
    pub environment: Option<String>,
}

impl AuditMark {
    /// 面板徽标文案；`None` = 不显示徽标（不写审计就没有可说的）。
    pub fn badge(&self) -> Option<String> {
        if !self.written {
            return None;
        }
        Some(match self.environment.as_deref() {
            Some(env) if !env.trim().is_empty() => format!("已记入审计 · {env}"),
            _ => "已记入审计".to_string(),
        })
    }
}

/// 单次查询默认返回行数（2026-12-01 口径：首屏 500，滚动一次也取 500）。
///
/// 「直接取全部」由 [`SqlExecuteOptions::fetch_all`] 表达（`cap = None`），
/// **不是**把这个数调大——达到上限是「还有更多、要你决定」，取全部是「一直取到底」。
pub const DEFAULT_FETCH_ROWS: usize = 500;

/// 深翻闸门：分页续取到这个行数就停（20 页 × 500 行）。
///
/// 依据是成本模型而不是感觉：窗口续取是 `SELECT … LIMIT n OFFSET <已取>`，服务端要先把
/// 前 `<已取>` 行算出来再丢掉——第 20 页的代价是第 1 页的 20 倍，且随页数线性上涨。
/// 超过一万行仍要看，用户真正要的是分析（排序/聚合/全量扫描），那就该走分析引擎。
///
/// `fetch_all`（首屏设「全部获取」/-1）不受此闸门约束：那是一次取到底，不是分页。
pub const DEEP_FETCH_GATE_ROWS: usize = 10_000;

/// 默认连接键名（无显式连接 ID 时的回退值）
const DEFAULT_CONN_KEY: &str = "active";

/// SQL 执行选项
#[derive(Debug, Default)]
pub struct SqlExecuteOptions {
    /// 是否记录到历史
    pub record_history: bool,
    /// 是否使用事务
    pub use_transaction: bool,
    /// 查询超时时间（毫秒）
    pub timeout_ms: Option<u64>,
    /// 是否使用查询缓存
    pub use_cache: bool,
    /// 【B13】执行通道（`source` / `accelerated` / `federated`）：历史要记“这句在哪儿跑的”
    ///
    /// 由**执行器**填（它是唯一知道通道的一方）；不填 = 没接通道信息（老调用方）。
    pub channel: Option<String>,
    /// 【B5 余项】血缘（这份数据怎么来的：原查询 / 下发筛选 / 排序下发…）
    ///
    /// 由**执行器**填（编辑器队列从 `ExecTarget::lineage()` 取来）；引擎不解释它，
    /// 只随历史落库。不填 = 老调用方没给（历史里不出现，不编一个）。
    pub lineage: Option<String>,
    /// 【T2c-1】本次执行的 schema 上下文（`None` = 未选 → 用连接默认 schema）    ///
    /// 由**执行器**填（它从文档绑定取；编辑器侧 `EditorShared` 在提交时从服务层拷出）。
    /// 引擎在执行用户语句**前**、在同一连接上应用方言对应的会话上下文（PG `SET search_path`
    /// / MySQL `USE` / DuckDB `USE`；SQLite 无此概念）——这样未限定表名才真的落到所选
    /// schema。上下文语句是**管道**不是用户意图：不进历史、不记缓存。
    pub schema: Option<String>,
    /// 【环境策略】用户已对本次写操作明确点过确认（原型 ⑨：DML 需确认）
    ///
    /// 由 UI 在确认弹窗点「执行」后置真；不置真时引擎只**兜底拒绝**（`ENV_POLICY_DML_CONFIRM`），
    /// 不让“绕过 UI 的调用方”静默写生产库。
    pub dml_confirmed: bool,
    /// 【取数口径】直接取全部结果集（用户在设置里勾了「取全部」）
    ///
    /// `false`（默认）= 首屏 [`DEFAULT_FETCH_ROWS`] 行、环境策略还可再压低；
    /// `true` = `cap = None`，一直翻页到驱动报到底，但受「取全部」双闸门约束
    /// （`FetchAllBudget`：100 万行 ∧ 256 MiB 估算占用，任一触发即停并如实报
    /// `ClientSideStop` + `truncated`）。且**不进查询缓存**——缓存里存的是某一档行数，
    /// 拿它冒充「全部」就是失真。
    pub fetch_all: bool,
    /// 【续取】从已加载行之后继续：`None` = 首屏 / 整取；`Some(n)` = 跳过前 n 行再取一页
    ///
    /// 由结果区「取下一段」填（`n` = 当前已加载行数）。引擎把它落成窗口包装
    /// （[`window_sql`]：先跳 `offset` 再 `LIMIT`），所以**续取是重跑**：`ORDER BY`
    /// 不稳时两页之间可能重复 / 跳过行 —— 事实经 `Applied.consistency = Moving`
    /// 如实上报，界面不许说成稳定游标。
    ///
    /// 边界两条：
    /// - `Some(0)` 与 `None` 等价（首屏没有「跳过 0 行」这回事）；
    /// - 与 `fetch_all` 同置时 `after_row` 被忽略：取全部是「从头一直到底」，
    ///   续取一页是「从第 n 行再拿 500」，两者不是同一件事，引擎不替调用方猜。
    pub after_row: Option<usize>,
    /// 【会话归属】这次执行属于哪个编辑器会话（`None` = 没有编辑器归属）
    ///
    /// 填了 = 走**会话独占连接**（K11b-1：`ensure_session_connection`，一条物理连接只服务
    /// 这个 tab，会话级状态才可信）；不填 = 后台 / 元数据 / 导出重取这类无归属执行，
    /// 走数据源那条共享连接。
    ///
    /// 键是**编辑器文档 id**（K11a 起），由执行器填（它知道这次是谁发起的）；引擎不解释它。
    /// 事务路径暂不看这个字段（K11b-2 才把事务键换成会话）。
    pub session_id: Option<String>,
    /// 【取数预算】「取全部」通道的客户端闸门（`None` = 出厂 100 万行 ∧ 256 MiB）。
    ///
    /// 消费者是洞察取数：它按设置里的传输预算（默认 50 MB）分段拉，超了就停下
    /// 问用户——所以要把预算交进来，而不是让引擎替它决定。非「取全部」通道不看它。
    pub fetch_budget: Option<crate::services::fetch_exec::FetchAllBudget>,
    /// 【续段】「取全部」通道从第 n 行之后继续取一段（`None` / `Some(0)` = 从头）。
    ///
    /// 与 `after_row` 不是同一件事：`after_row` 是「取下一屏 500 行」的滚动续取
    /// （与 `fetch_all` 互斥），这里是把「取全部」切成**可暂停的若干段**——每段仍按
    /// `fetch_budget` 收尾，返回的 `result` 只含这一段新取的行（前 n 行留在调用方手里）。
    pub fetch_resume_at: Option<u64>,
    /// 【参数绑定】这条语句的参数值（K8a：写回的绑定通道）
    ///
    /// `None` / 空 = 没有参数（与 K8a 之前完全同一条路径：拼好的文本、原样下发）。
    /// 有值 = 语句里的占位符按驱动方言翻译（PG `$1`，其余 `?`）后走驱动的
    /// `query_with_params`，**值不进文本**——这是 DBeaver 写回的同一条口径
    /// （`ExecuteBatchImpl` 的 `prepareStatement` + `bindStatement`）。
    ///
    /// 为什么参数化语句不走取数通道（`execute_paged`）：`Database::execute_paged`
    /// 没有参数口，硬塞只能把值拼回文本——那正是 K8a 要消掉的失真。写回语句都是
    /// DML（影响行数，不是结果集），本来也不需要分页。
    pub params: Option<Vec<Value>>,
}

/// 续取一页的落法（方言决定，不靠猜）
///
/// - [`Continuation::Windowed`]：方言认 `LIMIT/OFFSET`，套窗口，服务端只算一页；
/// - [`Continuation::ClientSideSkip`]：方言不认（SQL Server / 插件未知方言），
///   发**原句**并取 `offset + page` 行，再由引擎切掉前 `offset` 行；
/// - [`Continuation::Whole`]：包不了（非查询 / 元信息语句），按原句整取。
#[derive(Debug)]
pub enum Continuation {
    /// 窗口版：带着「原句落在哪、我们加了什么」的元信息，报错时才有得还原
    /// （见 [`unwrap_segment_error`]）。只带字符串就还原不了位置。
    Windowed(WindowedSegment),
    ClientSideSkip,
    Whole,
}

/// 续取的落法判定（纯函数：`supports_window` 来自驱动能力位，不读全局状态）
fn continuation_plan(supports_window: bool, sql: &str, offset: usize, page: usize) -> Continuation {
    match window_segment(sql, page, offset) {
        Some(window) if supports_window => Continuation::Windowed(window),
        // 包得出来但方言不认：**不**发那条必然语法错误的 SQL，退回客户端跳行。
        Some(_) => Continuation::ClientSideSkip,
        None => Continuation::Whole,
    }
}

/// 把一条查询套成**窗口**（`LIMIT n OFFSET m`）——分段抓取的取数方式
///
/// 为什么套子查询而不是让驱动持游标：四个内置驱动的取数路径都是“一次拿全”，持游标要改四份
/// 实现，而且 sqlite / duckdb 的语句借连接的生命周期（自引用）。套一层窗口是**四个方言都认**
/// 的写法（别名 `rds_segment` 是 MySQL 这类要别名的方言要求的），内存被窗口界住。
/// 代价是每段会**重跑一次查询**：`ORDER BY` 不稳的查询可能在两段之间重复或跳过行——
/// 这条取舍要写在界面上，不能假装它和游标等价。
///
/// 不返回行的语句（DML / DDL / 事务控制）没有“分段”可言 → `None`。
///
/// 包装**不对外可见**：续取路径与 [`unwrap_segment_error`] 配对使用，报错里的位置与回显的
/// SQL 会还原成用户的原句，界面上不会冒出 `rds_segment`。
///
/// **方言前提**：本函数只负责拼，**不判断**对方认不认。认不认由驱动能力位
/// `Database::supports_offset_fetch()` 回答，续取落法见 [`continuation_plan`]：
/// 认 → 用本函数的窗口；不认（SQL Server / 插件未知方言）→ 客户端跳行。
pub fn window_sql(sql: &str, limit: usize, offset: usize) -> Option<String> {
    window_segment(sql, limit, offset).map(|window| window.sql)
}

/// 窗口包装的子查询别名（MySQL 这类要求子查询必须有别名的方言用得上）
const WRAP_ALIAS: &str = rds_sql::WINDOW_ALIAS;

/// 窗口包装的产物：套好的 SQL + **原句在它里面占哪一段** + 我们加的前后缀原文
///
/// 包装是内部实现（用户从没写过 `rds_segment`）：驱动报的位置、错误消息里回显的 SQL 都是
/// 相对**发出去的这段文本**的，要还原回用户的原句就得知道原句落在哪、我们加了哪两段（见
/// [`unwrap_segment_error`]）。
#[derive(Debug)]
pub struct WindowedSegment {
    /// 真正发给驱动的文本
    sql: String,
    /// 原句裁掉首尾空白与尾分号后，在 `sql` 里的字节区间
    body: std::ops::Range<usize>,
    /// 原句里被裁掉的头部长（`body` 内的偏移加上它就得到原句内的偏移）
    indent: usize,
    /// 我们加在**前面**的那段（清理驱动回显的文本时按原样摘掉）
    prefix: &'static str,
    /// 我们加在**后面**的那段（含前导换行；同上）
    tail: String,
    /// 被**提到外层**的 `ORDER BY`（`None` = 原句没有顶层排序）
    ///
    /// 有值才需要一条降级路：外提后引用的是**输出列**，而用户可能按"不在选择列表里的列"
    /// 排序（`SELECT a FROM t ORDER BY b`）——外层会报"列不存在"。那不是用户的错，
    /// 见续取路径上的回落（改走客户端跳行，原句不动）。
    hoisted_order: Option<String>,
}

/// 构造函数——[`window_sql`] 与错误还原共用同一套算法（前缀长度必须对上）
///
/// 拼装本身在 `rds_sql::filter::rewrite_as_window`（与筛选/排序下发共用同一套顶层子句解析），
/// 这里只保留**驱动相关**的两道闸门：这条语句有没有结果集、能不能被包进子查询。
fn window_segment(sql: &str, limit: usize, offset: usize) -> Option<WindowedSegment> {
    let trimmed = sql.trim().trim_end_matches(';').trim_end();
    if trimmed.is_empty()
        || limit == 0
        || !crate::driver::utils::returns_rows(trimmed)
        // 元信息 / 会话控制语句**不能包**（`SELECT * FROM (EXPLAIN …)` 是语法错误，真机踩到）：
        // 它们在 `execute_first_segment` 里走“原路执行”分支，分段自然也就无从谈起
        || !crate::driver::utils::wrappable_in_subquery(trimmed)
        // 行锁子句不能包：`SELECT … FOR UPDATE` 包进子查询后，各库对"锁的是哪层"处理不一
        // （PG 允许但语义变了，MySQL 5.7 直接报错）。要锁行的查询原句执行，不套窗口。
        || has_row_lock_clause(trimmed)
    {
        return None;
    }
    // 原句自带顶层 `LIMIT` 时 `rewrite_as_window` 返回 `None`（整取更忠实，见那边的注释）：
    // 这条语句不套窗口，续取落法是 `Whole`。
    let window = rds_sql::rewrite_as_window(sql, limit, offset)?;
    Some(WindowedSegment {
        sql: window.sql,
        body: window.body,
        indent: sql.len() - sql.trim_start().len(),
        prefix: window.prefix,
        tail: window.tail,
        hoisted_order: window.order,
    })
}

/// 语句里是否有行锁子句（`FOR UPDATE` / `FOR SHARE` / `FOR NO KEY UPDATE` …）
///
/// 只看"归一化空白后的大写字面是否包含"：字符串字面量里的 `for update` 会误判，
/// 但误判的方向是**不套窗口**（原句执行，结果正确、只是不省扫描），不会造成错误结果。
fn has_row_lock_clause(sql: &str) -> bool {
    let normalized = sql
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_uppercase();
    [
        "FOR UPDATE",
        "FOR SHARE",
        "FOR NO KEY UPDATE",
        "FOR KEY SHARE",
    ]
    .iter()
    .any(|clause| normalized.contains(clause))
}

/// 把「相对窗口 SQL」的错误结论还原成「相对用户原句」的
///
/// 包装不该泄漏到界面上：错误消息里回显的 SQL 换成用户写的那句，位置平移到原句坐标。
/// 位置落在包装部分（`SELECT * FROM (` 或 `) AS rds_segment LIMIT …`）上时**不给位置**——
/// 给个错的位置比不给更糟（用户会照着找，还以为自己的 SQL 没问题）。
///
/// 泛型是刻意的：续取路径拿到的是 `(QueryResult, Applied)` 而不是 `SqlExecuteResult`，
/// 错误还原只关心 `Err` 那一半，不该为它把成功值重新包一遍。
fn unwrap_segment_error<T>(
    result: Result<T, CoreError>,
    original: &str,
    window: &WindowedSegment,
) -> Result<T, CoreError> {
    match result {
        Err(CoreError::Database(err)) => match *err {
            DatabaseError::Query {
                reason,
                position,
                location,
                ..
            } => {
                let position = position.and_then(|pos| {
                    let offset_in_body = pos.checked_sub(window.body.start)?;
                    (offset_in_body < window.body.len()).then(|| window.indent + offset_in_body)
                });
                Err(CoreError::Database(Box::new(DatabaseError::Query {
                    sql: original.to_string(),
                    reason: scrub_wrapper_text(&reason, window),
                    position,
                    // 对象位置（表 / 列 / 约束）与「套没套窗口」无关，原样带过去
                    location,
                })))
            }
            // 不是 Query 变体：装箱原样塞回
            other => Err(CoreError::Database(Box::new(other))),
        },
        other => other,
    }
}

/// 把包装痕迹从**驱动给的原因文本**里摘掉
///
/// 结构化字段（`sql` / `position`）上面已经还原了，这里管的是自由文本：不是所有驱动都把
/// 「出错点」放在结构化字段里——MySQL 会把出错点附近的**原文**贴进消息
/// （`near 'order\n) AS rds_segment LIMIT 1000 OFFSET 0' at line 2`），而那段原文正是我们发出去的
/// 包装文本。用户没写过 `rds_segment`，让他照着自己看不见的东西找错，只会以为是我们发错了
/// （真机反馈：`select * from order` 的报错里冒出 `rds_segment`）。
///
/// 两条清理：
/// 1. **摘掉我们加的前后缀**（收尾段的两种形态见 [`strip_wrapper_tail`]；没有就不动）；
/// 2. **行号回退一行**：`at line N`（MySQL）/ `LINE N:`（DuckDB）里的 N 是按**发出去的文本**数的，
///    而前缀正好多占了一行——不回退的话用户会去自己 SQL 的下一行找（那是包装的收尾行）。
///    这条不看文本里有没有包装痕迹：能走到本函数的报错都是包装后的语句报的。
fn scrub_wrapper_text(reason: &str, window: &WindowedSegment) -> String {
    let mut text = strip_wrapper_tail(reason, window);
    if let Some(at) = text.find(window.prefix) {
        text.replace_range(at..at + window.prefix.len(), "");
    }
    back_one_line(&text)
}

/// 摘掉我们加在**后面**的那段（含前导换行）
///
/// 优先按原样匹配（驱动回显的通常就是它）；消息被驱动**截断**时只会出现前半截
/// （MySQL 只贴出错点附近约 80 字符）——这时从 `) AS rds_segment` 起摘到**片段结束**
/// （下一个引号 / 换行 / 串尾）：那一段里剩下的 `LIMIT` / `OFFSET` 全是我们拼的，原句到此为止。
fn strip_wrapper_tail(reason: &str, window: &WindowedSegment) -> String {
    if let Some(at) = reason.find(window.tail.as_str()) {
        let mut text = reason.to_string();
        text.replace_range(at..at + window.tail.len(), "");
        return text;
    }
    let mark = format!(") AS {WRAP_ALIAS}");
    let Some(at) = reason.find(mark.as_str()) else {
        return reason.to_string();
    };
    // 收尾段是 `\n) AS …`（前导换行也是我们加的：原句发出去前已裁掉首尾空白），
    // 截断时那个换行会留在标记前面，一并摘掉。
    let start = match at.checked_sub(1) {
        Some(index) if reason.as_bytes().get(index) == Some(&b'\n') => index,
        _ => at,
    };
    let end = reason[at..]
        .find(['\'', '"', '\n'])
        .map(|offset| at + offset)
        .unwrap_or(reason.len());
    let mut text = reason.to_string();
    text.replace_range(start..end, "");
    text
}

/// 把 `at line N` / `LINE N:` 里大于 1 的行号减一（N = 1 时前缀没占行，原样保留）
///
/// 两种写法各是一个驱动家族的原文：MySQL 用 `at line 2`，DuckDB 用 `LINE 2:`（后面还跟着原文与
/// 光标行，我们只改数字，引文与光标仍对齐用户自己写的那一行）。
fn back_one_line(text: &str) -> String {
    const MARKERS: [&str; 2] = ["at line ", "LINE "];
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    while cursor < text.len() {
        let Some((start, marker)) = MARKERS
            .iter()
            .filter_map(|marker| {
                text[cursor..]
                    .find(marker)
                    .map(|offset| (cursor + offset, *marker))
            })
            // 只在**词首**认标记：`BASELINE 3` 里的 `LINE ` 不是行号标记
            .filter(|(start, _)| !is_word_byte(text, *start))
            .min_by_key(|(start, _)| *start)
        else {
            break;
        };
        let digits_start = start + marker.len();
        let digits_end = text[digits_start..]
            .find(|c: char| !c.is_ascii_digit())
            .map(|offset| digits_start + offset)
            .unwrap_or(text.len());
        out.push_str(&text[cursor..start]);
        out.push_str(marker);
        let digits = &text[digits_start..digits_end];
        match digits.parse::<u64>() {
            Ok(line) if line > 1 => out.push_str(&(line - 1).to_string()),
            _ => out.push_str(digits),
        }
        cursor = digits_end;
    }
    out.push_str(&text[cursor..]);
    out
}

/// `index` 前一个字节是不是词字符（ASCII 字母 / 数字 / 下划线 / 非 ASCII）
///
/// 用来判定标记是否落在**词首**：不认 `BASELINE` 尾巴上那个 `LINE `。
fn is_word_byte(text: &str, index: usize) -> bool {
    if index == 0 {
        return false;
    }
    match text.as_bytes().get(index - 1) {
        Some(byte) => byte.is_ascii_alphanumeric() || *byte == b'_' || *byte >= 0x80,
        None => false,
    }
}

impl SqlService {
    /// 创建新的 SQL 服务
    pub fn new(manager: Arc<ConnectionManager>) -> Self {
        Self {
            manager,
            session_schemas: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// 【T2c-1】该连接上一次应用过的会话 schema（`None` = 从未绑定 / 已恢复默认）
    fn applied_schema(&self, conn_key: &str) -> Option<String> {
        self.session_schemas.lock().ok()?.get(conn_key).cloned()
    }

    /// 【T2c-1】记下/清除「该连接已应用的会话 schema」
    fn remember_schema(&self, conn_key: &str, schema: Option<&str>) {
        if let Ok(mut map) = self.session_schemas.lock() {
            match schema {
                Some(schema) => {
                    map.insert(conn_key.to_string(), schema.to_string());
                }
                None => {
                    map.remove(conn_key);
                }
            }
        }
    }

    /// 写一条执行历史（与 [`Self::execute`] 里那两处同一张表）
    #[allow(clippy::too_many_arguments)]
    async fn record_history(
        &self,
        conn_id: Option<&str>,
        conn_key: &str,
        sql: &str,
        elapsed_ms: u64,
        error_message: Option<String>,
        rows_returned: Option<u64>,
        rows_affected: Option<u64>,
        channel: Option<&str>,
        lineage: Option<&str>,
    ) {
        // 【D8】驱动 id：同族两条实现（内置 / 插件）在历史里必须分得清 —— 取运行时连接
        // 登记的 `driver_id`，取不到就留空（不知道就不编）。
        let driver_id = self
            .manager
            .get_connection_info(&conn_key.to_string())
            .await
            .and_then(|info| info.driver_id);
        let entry = SqlHistoryEntry {
            conn_id: conn_id.map(str::to_string),
            db_type: self.db_type_of(conn_key).await,
            elapsed_ms,
            success: error_message.is_none(),
            error_message,
            rows_returned,
            rows_affected,
            channel: channel.map(str::to_string),
            lineage: lineage.map(str::to_string),
            // 源库档没有“参与源清单”（那是联邦档的事；联邦不走这条路径）
            sources: None,
            driver_id,
        };
        // 落库是同步 rusqlite（历史模块明确"不在 tokio 运行时上调用"），挪到阻塞线程池；
        // 归属（项目库 / 全局库）由连接 ID 前缀决定，由 `ScopedHistory` 内部路由。
        let sql = sql.to_string();
        let entry = entry.clone();
        let saved = tokio::task::spawn_blocking(move || {
            crate::persistence::sql_history_store::ScopedHistory::open_current()
                .and_then(|history| history.record(&sql, &entry))
        })
        .await;
        match saved {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::error!(error = %e, "Failed to save SQL history"),
            Err(join) => tracing::error!(error = %join, "SQL history writer panicked"),
        }
    }

    /// 这条语句在这条连接上是否需要「写确认」；`None` = 不需要。
    ///
    /// 编辑器在**提交前**问这一句（提交动作在 UI 线程，策略解算有 5 秒进程缓存，
    /// 只有第一次读库）：需要确认就弹窗，用户点头后再带 `dml_confirmed` 提交。
    /// 这里不执行任何语句，也不改策略缓存。
    pub async fn dml_confirm_for(
        &self,
        conn_id: Option<&str>,
        sql: &str,
    ) -> Option<crate::services::policy_guard::DmlConfirm> {
        let conn_key = match conn_id {
            Some(id) => id.to_string(),
            None => DEFAULT_CONN_KEY.to_string(),
        };
        let info = self.manager.get_connection_info(&conn_key).await;
        let policies = crate::services::policy_guard::resolve_for_connection(
            info.as_ref().and_then(|i| i.environment_id.as_deref()),
            info.as_ref().and_then(|i| i.advanced_options.as_deref()),
        )
        .await;
        let (stmt_type, _) = SqlEngine::parse_and_route(sql, SqlDialect::Ansi);
        crate::services::policy_guard::DmlConfirm::for_statement(&policies, &stmt_type, sql)
    }

    /// 执行 SQL 查询
    ///
    /// # Arguments
    ///
    /// * `conn_id` - 连接 ID（使用活动连接如果为 None）
    /// * `sql` - SQL 语句
    /// * `options` - 执行选项
    ///
    /// # Returns
    ///
    /// 返回执行结果
    pub async fn execute(
        &self,
        conn_id: Option<String>,
        sql: &str,
        options: SqlExecuteOptions,
    ) -> Result<SqlExecuteResult, CoreError> {
        let start_time = std::time::Instant::now();

        // 参数校验
        if sql.trim().is_empty() {
            return Err(CoreError::database(DatabaseError::query(
                sql,
                "SQL statement cannot be empty".to_string(),
            )));
        }

        // SQL 语句分类（智能路由）
        let (stmt_type, _normalized) = SqlEngine::parse_and_route(sql, SqlDialect::Ansi);
        let (is_ddl, _is_dml, is_dql) = {
            let is_ddl = matches!(stmt_type, SqlStatementType::Ddl);
            let is_dml = matches!(
                stmt_type,
                SqlStatementType::Insert | SqlStatementType::Update | SqlStatementType::Delete
            );
            let is_dql = matches!(stmt_type, SqlStatementType::Select);
            (is_ddl, is_dml, is_dql)
        };

        // ---- 环境策略：执行前拦截（原型 ⑨ 执行语义矩阵 · 只读 / DDL 阻断）----
        // 策略按**每次执行**解析（连接未绑定环境 = 显式无策略，不放行也不误伤）。
        // 拦截发生在语句分类之后、缓存与下发之前：被拦的写语句不会命中缓存，也不会动库。
        let conn_key = match conn_id.clone() {
            Some(id) => id,
            None => DEFAULT_CONN_KEY.to_string(),
        };
        let info = self.manager.get_connection_info(&conn_key).await;
        // ---- 刀 13：查询前 SQL（`advanced_options.session.pre_query_sql`）----
        // 语义边界（本实现定死，页面文案与之逐条对应）：
        // - **每条用户语句前**跑一次，只走**非事务**路径（显式事务内不跑，避免污染事务）；
        // - 跑在 schema 上下文**之后**（同一物理连接），这样 `USE` / `set search_path`
        //   先落地，前置语句里的未限定名与用户语句看到同一个 schema；
        // - 存在本项时，该连接的结果缓存**读写都关**：命中缓存等于这段 SQL 没跑，
        //   而用户的意图是"每条查询都带上这个前置"，缓存会让意图间歇性失效；
        // - 失败**不静默**：本次查询直接失败，错误里点明是「查询前 SQL」，并照常留痕。
        let pre_query = crate::driver::utils::session_pre_query_sql(
            info.as_ref().and_then(|i| i.advanced_options.as_deref()),
        );
        let policies = crate::services::policy_guard::resolve_for_connection(
            info.as_ref().and_then(|i| i.environment_id.as_deref()),
            info.as_ref().and_then(|i| i.advanced_options.as_deref()),
        )
        .await;
        // C6：审计三档。`advanced_options.audit` 可细分（`{"operation":..,"sql":..,"sensitive":..}`）；
        // 没配就整体继承旧 `audit` 布尔（现网行为不变）。放行语句看 `sql_log`，
        // 拦截 / 待确认看 `operation_record` —— 关掉 SQL 日志不能让"被拦语句"消失。
        let audit = crate::services::policy_guard::AuditToggles::from_advanced_options(
            info.as_ref().and_then(|i| i.advanced_options.as_deref()),
            policies.audit,
        );
        if let Err(err) = policies.check_statement(&stmt_type, sql) {
            // 审计：被策略拦下的语句也要留痕（原型 ⑨「审计」不是只记成功的）
            if audit.writes_event() {
                crate::services::policy_guard::audit_sql(
                    &conn_key,
                    policies.environment.as_deref(),
                    sql,
                    "denied",
                    None,
                );
            }
            if options.record_history {
                self.record_history(
                    conn_id.as_deref(),
                    &conn_key,
                    sql,
                    start_time.elapsed().as_millis() as u64,
                    Some(err.to_string()),
                    None,
                    None,
                    options.channel.as_deref(),
                    options.lineage.as_deref(),
                )
                .await;
            }
            return Err(err);
        }
        // ---- 环境策略：写确认兜底（原型 ⑨ 执行语义矩阵 · DML 需确认）----
        // 正常路径由编辑器在提交前弹窗并把 `dml_confirmed = true` 带下来；这里拦的是
        // **绕过 UI 的调用方**（脚本 / 内部入口）——不能让它们静默写生产库。
        if policies.dml_needs_confirm(&stmt_type) && !options.dml_confirmed {
            if audit.writes_event() {
                crate::services::policy_guard::audit_sql(
                    &conn_key,
                    policies.environment.as_deref(),
                    sql,
                    "confirm_required",
                    None,
                );
            }
            if options.record_history {
                self.record_history(
                    conn_id.as_deref(),
                    &conn_key,
                    sql,
                    start_time.elapsed().as_millis() as u64,
                    Some("写操作待确认".to_string()),
                    None,
                    None,
                    options.channel.as_deref(),
                    options.lineage.as_deref(),
                )
                .await;
            }
            let env = policies.environment.as_deref().unwrap_or("?");
            return Err(crate::services::policy_guard::dml_confirm_error(env, sql));
        }
        // 环境超时：调用方显式给的优先，没给才用环境值（原型 Tab2「环境值 > 全局」）。
        let effective_timeout = policies.timeout_or(options.timeout_ms);
        // 审计：放行的语句同样留痕（关闭审计时零开销）
        if audit.writes_allow() {
            crate::services::policy_guard::audit_sql(
                &conn_key,
                policies.environment.as_deref(),
                sql,
                "allowed",
                None,
            );
        }

        // 事务键用**真实连接 id**：拿 “active” 这种虚拟键去查 `db_type` 会查不到，方言
        // 判不出来 → 上下文被静默跳过（这条路径曾经就是这么坏掉的，两种官方驱动都中）。
        let tx_key = self.conn_key_for(&conn_id).await?;
        // 【K11c】事务的**归属键**：有会话 → `s:<文档 id>`（事务开在会话那条独占连接上），
        // 无会话 → `c:<连接 id>`。只有事务相关的读写用它；按连接查的那几样
        // （`db_type` / 连接信息 / 缓存键 / 已应用 schema）仍旧用 `tx_key`——它们问的是
        // "哪条连接"，不是"谁的事务"。
        let owner_key =
            crate::connection_manager::tx_owner_key(&tx_key, options.session_id.as_deref());
        let in_transaction = self.manager.has_transaction(&owner_key).await;

        // ---- 取连接：事务态**不许 ping** ----
        // `get_or_reconnect` 每次都会先 `db.ping()`。A1 让事务独占物理连接之后，
        // ping 会在事务对象持有的那把锁后面排队 —— 事务里执行第二条语句直接**永久卡死**
        // （SQLite / DuckDB 的 gate 是排他锁，实测卡在 `begin_transaction` 之后的第一句）。
        // 事务对象存在本身就是「连接是活的」的证据；它若真断了，语句会如实报错。
        let db = if in_transaction {
            // 事务态**绝不**走 `ensure_session_connection`：它在嵌入式库上会 `get_or_reconnect`
            // → `db.ping()`，而事务对象已经占着那把排他 gate，ping 会永久卡死（实测：
            // 会话事务里第一句 `SELECT 1` 就挂住）。这里只读会话上**已缓存**的句柄，
            // 没有再回落共享连接——事务对象自己持有物理连接，`db` 只用于兜底路径。
            let cached = options
                .session_id
                .as_deref()
                .and_then(|session_id| self.manager.session_of(session_id))
                .and_then(|session| session.conn().cloned());
            match cached {
                Some(db) => db,
                None => self.manager.get_connection(&tx_key).await.ok_or_else(|| {
                    CoreError::connection(shared::error::ConnectionError::NoActiveConnection)
                })?,
            }
        } else if let Some(session_id) = options.session_id.as_deref() {
            // 【K11b-1】编辑器会话走**它自己那条**物理连接（惰性建，第一次执行才开）。
            // 收益是会话级状态可信：`SET` / `USE` / 临时表 / 未提交的变更只属于这个 tab，
            // 也不再和同库的另一个 tab 在一把连接锁后面互相排队（PG native 是单连接 +
            // `Arc<Mutex<Client>>`，那里排的是整条语句）。口径对齐 DBeaver
            // `isOpenSeparateConnection` 的 DEFAULT 分支；嵌入式驱动在
            // `ensure_session_connection` 里回落共享连接。
            match self
                .manager
                // 用解析后的真实连接 id（`tx_key`）比对会话归属：`conn_id` 到这里还可能
                // 是 `None` / 虚拟键 "active"，会话表里认的是真实 id
                .ensure_session_connection(&tx_key, session_id)
                .await?
            {
                Some(db) => db,
                // 会话挂的不是这条连接（分析通道拿的是 DuckDB 连接）：按传入的 conn_id 走，
                // 不在源库上跑分析语句
                None => self.get_database(conn_id.clone()).await?,
            }
        } else {
            // 无编辑器归属（后台任务 / 元数据 / 导出重取）：仍走数据源那条共享连接
            self.get_database(conn_id.clone()).await?
        };

        // ---- T2c-1：schema 会话上下文 ----
        // 切 schema 真影响执行：执行用户语句**前**、在**同一连接**上应用所选 schema 的
        // 方言映射（PG `SET search_path` / MySQL `USE` / DuckDB `USE`；SQLite 无此概念）。
        // 与用户语句同连接（非事务 = 主连接 `db`；事务 = 事务连接，见下），且**不进历史**
        // （是管道不是用户意图）。方言识别用运行时连接的 `db_type`；不认识的驱动不注入。
        let desired_schema = options
            .schema
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let applied_schema = self.applied_schema(&tx_key);
        let schema_context: Option<String> = match desired_schema {
            Some(schema) => match self.db_type_of(&tx_key).await {
                Some(db_type) => match crate::driver::utils::flavor_from_db_type(&db_type) {
                    Some(flavor) => crate::driver::utils::schema_context_sql(schema, flavor),
                    None => {
                        tracing::warn!(
                            conn = %tx_key,
                            db_type = %db_type,
                            schema,
                            "方言判不出来，跳过 schema 上下文（未限定名会落到连接默认）"
                        );
                        None
                    }
                },
                None => {
                    tracing::warn!(
                        conn = %tx_key,
                        schema,
                        "查不到该连接的 db_type，跳过 schema 上下文"
                    );
                    None
                }
            },
            // 解绑：会话状态会残留，只有**曾经绑过**才需要发一句恢复默认
            None if applied_schema.is_some() => {
                match self.manager.get_connection_info(&tx_key).await {
                    Some(info) => {
                        crate::driver::utils::default_schema_reset_sql(&info.db_type, &info.url)
                    }
                    None => {
                        tracing::warn!(
                            conn = %tx_key,
                            "查不到连接信息，解绑时无法恢复默认 schema"
                        );
                        None
                    }
                }
            }
            None => None,
        };

        // ---- A6：查询缓存（键 = 连接 + 生效 schema + SQL）----
        // 原键只有 `hash(conn_id + sql)`：同一连接 `USE db` / `SET search_path` 之后，
        // 未限定表名的同一条 SQL 会命中切库前的结果 —— 跨库串数据，且界面上看不出来。
        // 生效 schema：本次显式选的优先；没给则用该连接上次真正应用过的（T2c-1 的会话残留）。
        // 事务态（会话里已有事务）**读也不写**：事务内读到的是未提交快照，
        // 写进缓存会被事务外的查询命中，等于把脏数据当真相。
        let cache_schema = desired_schema
            .map(str::to_string)
            .or_else(|| applied_schema.clone());
        let query_cache = get_query_cache();
        // 刀 13：有「查询前 SQL」时不读缓存——前置语句可能改会话状态（超时 / 时区 /
        // 变量），命中缓存会让它没机会跑，用户看到的是"有时生效、有时不生效"。
        if options.use_cache
            && !options.fetch_all
            && !options.use_transaction
            && is_dql
            && !in_transaction
            && pre_query.is_none()
        {
            let connection_id = conn_id.as_deref().unwrap_or(DEFAULT_CONN_KEY);
            if let Some(cached_result) = query_cache
                .get_scoped(connection_id, cache_schema.as_deref(), sql)
                .await
            {
                let elapsed_ms = start_time.elapsed().as_millis() as u64;
                return Ok(SqlExecuteResult {
                    result: cached_result,
                    elapsed_ms,
                    truncated: false,
                    // 缓存命中不回源、也不写审计（否则同一条 SQL 会按命中次数刷审计）
                    audit: AuditMark::default(),
                    // 命中缓存 = 没有走取数通道（快照是上一次执行留下的）
                    applied: None,
                });
            }
        }

        // ---- K7：深翻闸门 ----
        // 分页续取到 10,000 行（20 页 × 500）就停：再往下每翻一页，服务端都要从头算一遍
        // `OFFSET n`，耗时随页数线性上涨；而"要看一万行之后的明细"本质上已经是要**分析**
        // 而不是**浏览**了。这里不替用户硬撑，如实告诉他能怎么继续。
        // 例外：用户明说"取全部"（`fetch_all`，首屏 -1）时这不是分页，不拦。
        if !options.fetch_all
            && let Some(_offset) = options
                .after_row
                .filter(|offset| *offset >= DEEP_FETCH_GATE_ROWS)
        {
            return Err(CoreError::database(DatabaseError::Query {
                sql: sql.to_string(),
                reason: format!(
                    "已取满 {DEEP_FETCH_GATE_ROWS} 行，分页续取到此为止：\
                     要看更后面的数据，请改用「转分析引擎」或把首屏设为「全部获取」"
                ),
                position: None,
                location: None,
            }));
        }

        // ---- B4：事务路由 ----
        // ① 会话里**已经有事务** → 这条语句必须走事务对象（同一物理连接，架构 §12 #2 的会话亲和）；
        // ② 自动提交关闭（`use_transaction`）且还没事务 → 本次执行先自动开一个。
        // DDL 不自动开事务：MySQL 会隐式提交，那样界面上的“事务已开启”就骗人了。
        //
        // 事务用**真实连接 id**（未绑定时解析成当前活动连接）：拿 “active” 这种虚拟键去开事务，
        // 引擎会报 `Connection 'active' not found`（真机上踩过——缓存/取消令牌可以按虚拟键归档，
        // 事务不行，它要拿 id 去找连接）。
        //
        // 【K11c】自动开事务落在**这次执行真正用的那条连接**（`db`，会话独占时就是会话那条）上，
        // 记在归属键名下：会话 tab 自动提交关闭后，事务只属于这个 tab。
        let auto_begin = options.use_transaction && !is_ddl && !in_transaction;
        if auto_begin {
            self.manager
                .begin_transaction_on(&owner_key, db.clone())
                .await?;
        }

        // 执行查询（支持取消和超时）
        //
        // 这里不用 `?` 提前返回：失败也要写历史（v1 只在成功时记，失败查询在历史里不可见）。
        // 【B3】取数通道：只读、非事务的语句走 `execute_paged`（逐页取、到上限就停）；
        // 事务内与写语句保持原路径（事务对象没有分页通道，写的价值是影响行数）。
        //
        // 上限（2026-12-01 口径）：
        // - 默认首屏 `DEFAULT_FETCH_ROWS = 500`，环境策略只能再压低（`row_cap` 取小）；
        // - `fetch_all` → `cap = None`（一直取到底），此时只受环境策略约束
        //   （环境设了行数上限就问它，没设就是真的不设上限）。
        let fetch_all = options.fetch_all;
        // 【K8a】参数绑定：非空时不走取数通道（那条通道没有参数口），按绑定通道下发
        let params: Vec<Value> = options.params.clone().unwrap_or_default();
        let cap: Option<u64> = if fetch_all {
            policies.env_row_limit().map(|limit| limit as u64)
        } else {
            Some(policies.row_cap(DEFAULT_FETCH_ROWS) as u64)
        };
        let query_result: Result<(QueryResult, Option<Applied>), CoreError> = if in_transaction
            || auto_begin
        {
            // 【K4】事务内取数：事务对象只有 `query`，**没有** `execute_paged`（`Transaction`
            // trait 上就没有这个方法），所以事务里无法按页取。若不处理，`SELECT * FROM 大表`
            // 在事务里就是整体物化——首屏等全量。
            //
            // 落法：用与非事务路径**同一套**窗口 SQL（`window_segment`）把服务端卡在一页上。
            // 首屏取 `[0, page)`，续取按 `after_row` 跳。包的语义与外面完全一致（ORDER BY 外提 /
            // 自带 LIMIT 不套窗口 / 会锁行的语句不套窗口），所以事务内外看到的是同一段行。
            let tx_page = cap.unwrap_or(DEFAULT_FETCH_ROWS as u64) as usize;
            let tx_offset = options.after_row.filter(|offset| *offset > 0).unwrap_or(0);
            let tx_window = if is_dql && !fetch_all {
                window_segment(sql, tx_page, tx_offset)
            } else {
                None
            };
            let tx_sql = tx_window
                .as_ref()
                .map(|window| window.sql.as_str())
                .unwrap_or(sql);

            // T2c-1：schema 上下文作为**事务内首条语句**（与用户语句同一事务连接）。
            // PG 的 `SET search_path` 走 prepared 正常；MySQL 的 `USE` 走 prepared 会被拒
            // （1295）——由 `MySqlTransaction::query` 的文本协议路由兜底。应用失败如实报错
            // （不假装 schema 已生效）。
            if let Some(context) = schema_context.as_deref()
                && let Some(result) = self.manager.query_in_transaction(&owner_key, context).await
            {
                result?;
                // 上下文真落上了才记：失败时不记，下次还会再发
                self.remember_schema(&tx_key, desired_schema);
            }
            // 【B4 余项】事务内语句的超时：驱动 `Transaction` trait 只有 query/commit/rollback
            // 没有取消口（run_plain 的 CancellationToken 进不了事务对象），所以超时用
            // `tokio::time::timeout` 兜——到点放弃等待并**断开重连**该物理连接（连接一断，
            // 服务端会中止还在跑的语句），事务随之整个回滚。半途的事务无法续用（丢了这条
            // 语句的上下文），如实报「事务已回滚」比假装能继续诚实。
            // 【K8c】事务内也登记取消令牌：此前事务分支完全没有取消口，界面上按「停止」
            // 对正在跑的写回语句毫无作用（只有超时能兜）。令牌按请求登记（与 `run_plain`
            // 同一套 `{conn}#{seq}` 键），结束即摘，不误伤同连接上别的请求。
            let tx_request_id = self.manager.new_request_id(&conn_key);
            let tx_cancel = self
                .manager
                .create_cancel_token(&tx_request_id, &conn_key)
                .await;
            let tx_result = query_in_transaction_bounded(
                &self.manager,
                &owner_key,
                tx_sql,
                params.clone(),
                effective_timeout,
                Some(tx_cancel),
            )
            .await;
            self.manager.remove_cancel_token(&tx_request_id).await;
            // 窗口包装不该泄漏到界面：报错位置 / 回显 SQL / 原因文本按**用户原句**还原。
            let tx_result = match (&tx_window, tx_result) {
                (Some(window), TransactionBounded::Done(result)) => {
                    TransactionBounded::Done(unwrap_segment_error(result, sql, window))
                }
                (_, other) => other,
            };
            match tx_result {
                TransactionBounded::Done(result) => result.map(|r| {
                    // 事务里没有驱动级的取数事实，但"这一页之后还有没有"必须如实说——
                    // 否则界面不知道还能不能往下翻（`applied = None` 会被当成已经取完）。
                    let fact = tx_window.as_ref().map(|_| {
                        let rows = r.total_rows() as u64;
                        let more = rows >= tx_page as u64;
                        Applied {
                            // 上限不是驱动给的，是我们改写的 SQL —— 按 `None` 报，不夸成服务端能力
                            limit: LimitImpl::None,
                            truncated: more,
                            exhausted: if more {
                                Exhausted::Unknown
                            } else {
                                Exhausted::Yes
                            },
                            scanned_hint: None,
                            // 事务内续取是重跑窗口：快照是否漂移取决于隔离级别，保守报可能漂移
                            consistency: Consistency::Moving,
                            stop: if more {
                                StopReason::Cap
                            } else {
                                StopReason::Exhausted
                            },
                        }
                    });
                    (r, fact)
                }),
                // 竞态兜底：刚判过还有、这会儿被别处提交/回滚了 → 回落普通路径
                TransactionBounded::NoTransaction => run_plain(
                    &self.manager,
                    &db,
                    tx_sql,
                    params.clone(),
                    effective_timeout,
                    &conn_key,
                )
                .await
                .map(|r| (r, None)),
                TransactionBounded::TimedOut(timeout_ms) => {
                    tracing::warn!(
                        conn_id = %tx_key,
                        timeout_ms,
                        sql = %sql,
                        "事务内语句超时：弃事务并断开重连该连接"
                    );
                    // 次序：先弃事务对象（界面 TX 状态随之消失），再关物理连接
                    //（服务端中止语句），最后按原配置重连回填池（best-effort——
                    // 重连失败不掩盖超时主因，下次执行 get_or_reconnect 还会再试）。
                    self.manager.drop_transaction(&tx_key).await;
                    self.manager.close_connection(&tx_key).await;
                    if let Err(error) = self.manager.reconnect_connection(&tx_key).await {
                        tracing::warn!(
                            conn_id = %tx_key,
                            error = %error,
                            "事务超时后的重连失败（下次执行会再试）"
                        );
                    }
                    Err(CoreError::database(DatabaseError::Query {
                        sql: sql.to_string(),
                        reason: format!(
                            "Query timed out after {}ms (transaction rolled back)",
                            timeout_ms
                        ),
                        position: None,
                        location: None,
                    }))
                }
                // 【K8c】用户按了停止：事务内语句此前对此毫无反应。止损与超时同一条
                // （弃事务 + 断连重连，服务端随连接断开中止语句），文案如实说明
                // 「已放弃等待、服务端可能仍在执行」——与 `CANCELLED_BY_CLIENT_REASON` 同口径。
                TransactionBounded::Cancelled => {
                    tracing::info!(
                        conn_id = %tx_key,
                        sql = %sql,
                        "事务内语句被用户取消：弃事务并断开重连该连接"
                    );
                    self.manager.drop_transaction(&tx_key).await;
                    self.manager.close_connection(&tx_key).await;
                    if let Err(error) = self.manager.reconnect_connection(&tx_key).await {
                        tracing::warn!(
                            conn_id = %tx_key,
                            error = %error,
                            "事务取消后的重连失败（下次执行会再试）"
                        );
                    }
                    Err(CoreError::database(DatabaseError::Query {
                        sql: sql.to_string(),
                        reason: format!("{CANCELLED_BY_CLIENT_REASON}（事务已回滚，未写入）"),
                        position: None,
                        location: None,
                    }))
                }
            }
        } else {
            // T2c-1：非事务路径——schema 上下文落在主连接 `db` 上（与用户语句同连接）。
            if let Some(context) = schema_context.as_deref() {
                db.query(context).await?;
                // 上下文真落上了才记（解绑发的恢复语句同样记：记为「默认」）
                self.remember_schema(&tx_key, desired_schema);
            }
            // ---- 刀 13：查询前 SQL（只在这条非事务路径上跑）----
            //
            // 事务内（含"自动提交关闭"自动开的事务）**不跑**：那一支的语句由事务对象执行，
            // 把用户配置的前置语句塞进用户事务里等于替用户往事务里写东西（可能直接导致
            // 事务回滚语义变化），不做。页面文案已写明这条边界。
            //
            // 环境策略同样适用：只读环境里，前置语句若有写操作在这里就被挡下，
            // 而不是让它"绕着策略在每条查询前跑一遍"。
            if let Some(pre) = pre_query.as_deref() {
                let (pre_type, _) = SqlEngine::parse_and_route(pre, SqlDialect::Ansi);
                if let Err(err) = policies.check_statement(&pre_type, pre) {
                    let wrapped = CoreError::database(DatabaseError::Query {
                        sql: pre.to_string(),
                        reason: format!("查询前 SQL 被环境策略拦截（本次查询未下发）：{err}"),
                        position: None,
                        location: None,
                    });
                    if options.record_history {
                        self.record_history(
                            conn_id.as_deref(),
                            &conn_key,
                            sql,
                            start_time.elapsed().as_millis() as u64,
                            Some(wrapped.to_string()),
                            None,
                            None,
                            options.channel.as_deref(),
                            options.lineage.as_deref(),
                        )
                        .await;
                    }
                    return Err(wrapped);
                }
                if let Err(err) = db.query(pre).await {
                    let wrapped = CoreError::database(DatabaseError::Query {
                        sql: pre.to_string(),
                        reason: format!("查询前 SQL 执行失败（本次查询未下发）：{err}"),
                        position: None,
                        location: None,
                    });
                    // 留痕记的是**用户那条 SQL**（他没得到结果），原因里点明是前置语句失败
                    if options.record_history {
                        self.record_history(
                            conn_id.as_deref(),
                            &conn_key,
                            sql,
                            start_time.elapsed().as_millis() as u64,
                            Some(wrapped.to_string()),
                            None,
                            None,
                            options.channel.as_deref(),
                            options.lineage.as_deref(),
                        )
                        .await;
                    }
                    return Err(wrapped);
                }
            }
            // 【K8a】带参数的语句不走取数通道：`Database::execute_paged` 没有参数口，
            // 硬走只能把值拼回文本（正是本刀要消掉的失真）。写回语句都是 DML，
            // 本来也不需要分页；带参数的只读查询按普通路径整取一页后按 cap 截断。
            if is_dql && params.is_empty() {
                // 【续取】`after_row > 0` 且不是「取全部」：先跳行、再取一页。
                //
                // 跳行有两条落法（**按驱动方言选，不靠猜**）：
                // ① 方言认 `LIMIT/OFFSET`（四个内置驱动）→ 套窗口，服务端只算一页；
                // ② 不认（SQL Server 走 JDBC/ODBC、插件方言未知）→ **客户端跳行**：
                //    取 `offset + page` 行，再由引擎切掉前 `offset` 行
                //    （同 DBeaver 的 `setMaxRows(offset+limit)` + 跳行）。
                //    代价如实说：跳过的行客户端要收、服务端要算，但不会拼出语法错误。
                let after_row_page = options
                    .after_row
                    .filter(|offset| *offset > 0)
                    .filter(|_| !fetch_all)
                    .map(|_| cap.unwrap_or(DEFAULT_FETCH_ROWS as u64) as usize);
                let mut windowed: Option<WindowedSegment> = None;
                let (fetch_sql, fetch_cap, mut client_skip) = match options.after_row {
                    Some(offset) if after_row_page.is_some() => {
                        let page = after_row_page.expect("filter 已保证有值");
                        match continuation_plan(db.supports_offset_fetch(), sql, offset, page) {
                            Continuation::Windowed(window) => {
                                let text = window.sql.clone();
                                windowed = Some(window);
                                (text, Some(page as u64), None)
                            }
                            Continuation::ClientSideSkip => (
                                sql.to_string(),
                                Some(offset.saturating_add(page) as u64),
                                Some((offset, page)),
                            ),
                            // 包不了窗口的两种情况都要**正确取到这一段**：
                            // ① 元信息/非查询语句——它们没有"第几行"，`Whole` 只是兜底；
                            // ② **原句自带顶层 LIMIT**（`rewrite_as_window` 拒绝套窗口）——
                            //    这时按原句整取只会重复第 1 页，必须照样"取 offset+page 再切"。
                            Continuation::Whole => (
                                sql.to_string(),
                                Some(offset.saturating_add(page) as u64),
                                Some((offset, page)),
                            ),
                        }
                    }
                    _ => (sql.to_string(), cap, None),
                };
                let mut plain = run_plain_paged(
                    &self.manager,
                    &db,
                    &fetch_sql,
                    effective_timeout,
                    &conn_key,
                    fetch_cap,
                    options.fetch_budget,
                    options.fetch_resume_at.unwrap_or(0),
                )
                .await;
                // 包装不该泄漏到界面：续取报错按**用户原句**还原（位置 / 回显 SQL / 原因文本）
                plain = match windowed.as_ref() {
                    Some(window) => unwrap_segment_error(plain, sql, window),
                    None => plain,
                };
                // 【降级】只有"把 ORDER BY 提到外层"这一件事可能让本来能跑的语句跑不动：
                // 外层的排序键必须是**输出列**，而用户可能按不在选择列表里的列排序
                // （`SELECT a FROM t ORDER BY b` → 外层 `ORDER BY b` 报"列不存在"）。
                // 这不是用户的错，回落到客户端跳行：原句一字不动（顺序天然是用户那句），
                // 代价是跳过的行要收回来再切——与方言不认 `LIMIT/OFFSET` 时同一条路。
                if let (Some(window), Err(_)) = (windowed.as_ref(), &plain)
                    && let Some(page) = after_row_page
                    && let Some(offset) = options.after_row
                    && window.hoisted_order.is_some()
                {
                    tracing::debug!(
                        sql = %sql,
                        offset,
                        page,
                        order = ?window.hoisted_order,
                        "窗口续取失败，回落客户端跳行"
                    );
                    plain = run_plain_paged(
                        &self.manager,
                        &db,
                        sql,
                        effective_timeout,
                        &conn_key,
                        Some(offset.saturating_add(page) as u64),
                        options.fetch_budget,
                        options.fetch_resume_at.unwrap_or(0),
                    )
                    .await;
                    // 回落之后必须真的切行：窗口路径原本不需要这步，现在需要。
                    client_skip = Some((offset, page));
                }
                plain.map(|(mut r, a)| {
                    // 客户端跳行：把已取到的 `offset + page` 行切出这一段。
                    // `Applied` 原样保留——它报的是**这次取数**的事实（取了多少、被
                    // cap 截断与否），切行不改这些事实。
                    if let Some((offset, page)) = client_skip {
                        r.slice(offset, page);
                    }
                    (r, Some(a))
                })
            } else {
                run_plain(
                    &self.manager,
                    &db,
                    sql,
                    params.clone(),
                    effective_timeout,
                    &conn_key,
                )
                .await
                .map(|r| (r, None))
            }
        };

        // 失败留痕：v1 只在成功时写历史，失败查询在历史里不可见（排障时无法回溯）
        let (mut result, applied_fact) = match query_result {
            Ok(pair) => pair,
            Err(err) => {
                if options.record_history {
                    self.record_history(
                        conn_id.as_deref(),
                        &conn_key,
                        sql,
                        start_time.elapsed().as_millis() as u64,
                        Some(err.to_string()),
                        None,
                        None,
                        options.channel.as_deref(),
                        options.lineage.as_deref(),
                    )
                    .await;
                }
                return Err(err);
            }
        };

        // A6：写语句（含写失败）→ 该连接的缓存一律失效。
        // 不做「按表精确失效」：SQL 解析 + 视图/函数/触发器/存储过程的连带影响都可能漏，
        // 漏一次就是把旧数据当新数据给用户看。写操作本来就少，整连接清空更便宜也更安全。
        // 已知边界：`WITH … INSERT` / `SELECT … INTO` / 存储过程调用会被分类成 Select，
        // 它们改了数据却不会触发失效 —— 这类语句当前不在产品主路径，等 B 线做语句分类时补。
        if !is_dql {
            let _ = query_cache.clear_by_connection(&conn_key).await;
        }

        // 应用行数限制：paged 通道内部已按 `cap` 停止，`Applied.truncated` 就是
        // 「还有更多没取」；老路径（事务 / 写 / 命中缓存）仍是「全取完再截」，语义同旧。
        // `cap = None`（取全部）在这条路径上不截——它要的就是全部。
        let truncated = match applied_fact {
            Some(fact) => fact.truncated,
            None => match cap {
                Some(limit) => result.truncate(limit as usize) > 0,
                None => false,
            },
        };

        // 将结果存入缓存（仅当启用缓存、非事务操作、会话不在事务中、且为 SELECT 查询时）
        // 刀 13：有查询前 SQL 时也不写缓存（读写同一判据，避免"写进去下次又不该命中"）。
        if options.use_cache
            && !options.fetch_all
            && !options.use_transaction
            && is_dql
            && !in_transaction
            && pre_query.is_none()
        {
            let connection_id = match conn_id.as_deref() {
                Some(id) => id,
                None => DEFAULT_CONN_KEY,
            };
            let _ = query_cache
                .set_scoped(
                    connection_id,
                    cache_schema.as_deref(),
                    sql,
                    result.clone(),
                    None,
                )
                .await;
        }

        let elapsed_ms = start_time.elapsed().as_millis() as u64;

        // 记录到历史：耗时 / 成功 / 行数均为真实值
        // （行结果集只记 `rows_returned`，作用于源库的写语句只记 `rows_affected`）
        if options.record_history {
            tracing::info!(
                sql = %sql,
                elapsed_ms,
                stmt_type = ?stmt_type,
                "SQL executed"
            );
            self.record_history(
                conn_id.as_deref(),
                &conn_key,
                sql,
                elapsed_ms,
                None,
                if is_dql {
                    // 行数从载荷现算（S0a-2 起载荷唯一权威：行式数长度 / 列式累加批行数）
                    Some(result.total_rows() as u64)
                } else {
                    None
                },
                // 作用于源库的写语句只记 `rows_affected`
                match result.is_read_only {
                    Some(false) => result.affected_rows.map(u64::from),
                    _ => None,
                },
                options.channel.as_deref(),
                options.lineage.as_deref(),
            )
            .await;
        }

        Ok(SqlExecuteResult {
            result,
            elapsed_ms,
            truncated,
            // 与上面 :629 的写点同一个判断（`writes_allow()`）：写了才敢在结果上说写了
            audit: AuditMark {
                written: audit.writes_allow(),
                environment: policies.environment.clone(),
            },
            applied: applied_fact,
        })
    }

    /// 在事务中执行多个 SQL
    ///
    /// # Arguments
    ///
    /// * `conn_id` - 连接 ID
    /// * `sqls` - SQL 语句列表
    ///
    /// # Returns
    ///
    /// 返回每个 SQL 的执行结果
    pub async fn execute_in_transaction(
        &self,
        conn_id: Option<String>,
        sqls: Vec<String>,
    ) -> Result<Vec<SqlExecuteResult>, CoreError> {
        if sqls.is_empty() {
            return Ok(Vec::new());
        }

        // 获取数据库连接
        let db = self.get_database(conn_id).await?;

        // 开始事务
        let mut tx = db.begin_transaction().await?;

        let mut results = Vec::with_capacity(sqls.len());
        let mut failed = false;
        let mut error = None;

        for sql in sqls {
            let start_time = std::time::Instant::now();

            match tx.query(&sql).await {
                Ok(result) => {
                    let elapsed_ms = start_time.elapsed().as_millis() as u64;
                    results.push(SqlExecuteResult {
                        result,
                        elapsed_ms,
                        truncated: false,
                        // 批处理路径不过策略、不写审计：如实标 false，不伪装成"已审计"
                        audit: AuditMark::default(),
                        // 事务对象只有 `query`，没有分页通道
                        applied: None,
                    });
                }
                Err(e) => {
                    failed = true;
                    error = Some(e);
                    break;
                }
            }
        }

        if failed {
            let _ = tx.rollback().await;
            return Err(match error {
                Some(e) => e,
                None => CoreError::database(DatabaseError::Query {
                    sql: "unknown".to_string(),
                    reason: "Transaction failed with unknown error".to_string(),
                    position: None,
                    location: None,
                }),
            });
        }

        // 提交事务
        tx.commit().await?;

        Ok(results)
    }

    /// 执行查询（简化版，不带选项）
    pub async fn query(
        &self,
        conn_id: Option<String>,
        sql: &str,
    ) -> Result<QueryResult, CoreError> {
        let result = self
            .execute(
                conn_id,
                sql,
                SqlExecuteOptions {
                    record_history: true,
                    use_cache: true, // 默认启用缓存
                    ..Default::default()
                },
            )
            .await?;
        Ok(result.result)
    }

    /// 获取数据库连接（含自动重连）
    ///
    /// 先从连接管理器获取连接，若连接不存在或 ping 失败则尝试重连。
    async fn get_database(&self, conn_id: Option<String>) -> Result<DynDatabase, CoreError> {
        match conn_id {
            Some(ref id) => self.manager.get_or_reconnect(id).await,
            None => {
                let conn_id = self
                    .manager
                    .get_active_connection_id()
                    .await
                    .ok_or_else(|| {
                        CoreError::connection(shared::error::ConnectionError::NoActiveConnection)
                    })?;
                self.manager.get_or_reconnect(&conn_id).await
            }
        }
    }

    /// 运行时连接的数据库类型（历史记录用；连接信息缺失时返回 `None`）
    async fn db_type_of(&self, conn_key: &str) -> Option<String> {
        self.manager
            .get_connection_info(&conn_key.to_string())
            .await
            .map(|info| info.db_type)
    }

    /// 获取 SQL 执行历史（当前项目视野：项目库 + 全局库里本项目跑过的行）
    pub fn get_sql_history(
        &self,
        limit: usize,
    ) -> Result<Vec<history_store::SqlHistoryRecord>, CoreError> {
        crate::persistence::sql_history_store::ScopedHistory::open_current()
            .and_then(|history| history.recent(limit))
    }

    /// 搜索 SQL 历史（关键词口径见 `HistoryFilter::keyword`）
    pub fn search_sql_history(
        &self,
        keyword: &str,
        limit: usize,
    ) -> Result<Vec<history_store::SqlHistoryRecord>, CoreError> {
        let filter = history_store::HistoryFilter::new().with_keyword(keyword.to_string());
        crate::persistence::sql_history_store::ScopedHistory::open_current()
            .and_then(|history| history.query(&filter, limit, 0))
    }

    /// 清空 SQL 历史（只清本项目视野，别的项目的历史不动）
    pub fn clear_sql_history(&self) -> Result<(), CoreError> {
        crate::persistence::sql_history_store::ScopedHistory::open_current()
            .and_then(|history| history.clear())
    }

    /// 删除单条 SQL 历史
    pub fn remove_sql_history(&self, id: &str) -> Result<(), CoreError> {
        crate::persistence::sql_history_store::ScopedHistory::open_current()
            .and_then(|history| history.remove(id).map(|_| ()))
    }

    /// 注册外部数据库连接
    pub async fn register_external_database(
        &self,
        conn_id: Option<String>,
        name: &str,
        driver: &str,
        connection_string: &str,
    ) -> Result<(), CoreError> {
        // 获取数据库连接
        let db = self.get_database(conn_id).await?;

        // 检查是否支持联邦查询
        if !db.meta().supports_federated {
            return Err(CoreError::database(DatabaseError::Driver {
                db_type: "generic".to_string(),
                operation: "register_external_database".to_string(),
                source: "Federated queries not supported".to_string(),
            }));
        }

        // 注册外部数据库
        db.register_external_database(name, driver, connection_string)
            .await
    }

    /// 创建外部表
    pub async fn create_external_table(
        &self,
        conn_id: Option<String>,
        external_db_name: &str,
        schema_name: &str,
        table_name: &str,
        external_table_name: &str,
    ) -> Result<(), CoreError> {
        // 获取数据库连接
        let db = self.get_database(conn_id).await?;

        // 检查是否支持联邦查询
        if !db.meta().supports_federated {
            return Err(CoreError::database(DatabaseError::Driver {
                db_type: "generic".to_string(),
                operation: "create_external_table".to_string(),
                source: "Federated queries not supported".to_string(),
            }));
        }

        // 创建外部表
        db.create_external_table(
            external_db_name,
            schema_name,
            table_name,
            external_table_name,
        )
        .await
    }

    /// 开始事务（B4）：走**驱动**的事务接口，事务对象挂到连接管理器上
    ///
    /// 不再是 `db.query("BEGIN TRANSACTION")`：MySQL 的显式 `BEGIN` 会被 prepared 协议拒绍（1295），
    /// 且池里每次取到的未必是同一条物理连接（P0.2c 实测）。
    ///
    /// **按连接记**（`c:<连接 id>`）：给没有编辑器会话归属的调用方用。
    pub async fn begin_transaction(
        &self,
        conn_id: Option<String>,
    ) -> Result<TransactionStatusResult, CoreError> {
        let conn_key = self.conn_key_for(&conn_id).await?;
        self.manager.begin_transaction(&conn_key).await?;
        Ok(self.transaction_status(&conn_key).await)
    }

    /// 在**已有的会话事务**里执行一条**带参数**的语句（K8a：写回绑定）
    ///
    /// 与 [`Self::execute`] 的分工：写回是一句 DML，要的不是取数/分页/历史/缓存，而是
    /// 「跑在同一个事务对象上、值走绑定」。所以这里不做任何执行编排，直落事务通道。
    ///
    /// 事务不存在时**直接报错**，不回落到非事务连接：写回承诺的是「失败能整批回滚」，
    /// 悄悄跑在自动提交上会让这个承诺变成假的。
    pub async fn execute_in_transaction_with_params(
        &self,
        conn_id: Option<String>,
        session_id: &str,
        sql: &str,
        params: Vec<Value>,
    ) -> Result<QueryResult, CoreError> {
        let conn_key = self.conn_key_for(&conn_id).await?;
        let owner_key = crate::connection_manager::tx_owner_key(&conn_key, Some(session_id));
        match self
            .manager
            .query_in_transaction_with_params(&owner_key, sql, params)
            .await
        {
            Some(result) => result,
            None => Err(CoreError::database(DatabaseError::Query {
                sql: sql.to_string(),
                reason: "这条语句要在会话事务里执行，但该会话当前没有已开启的事务\
                         （写回无法保证失败整批回滚，已拒绝执行）"
                    .to_string(),
                position: None,
                location: None,
            })),
        }
    }

    /// 开始**会话事务**（K11c）：开在会话独占的那条连接上，记在 `s:<会话>` 名下
    ///
    /// 编辑器工具栏的「事务」按钮走这里。语义对齐 DBeaver：事务域属于这个 tab，
    /// 同库的另一个 tab 既看不到也拦不住（它们各自有自己的连接与事务记账）。
    pub async fn begin_session_transaction(
        &self,
        conn_id: Option<String>,
        session_id: &str,
    ) -> Result<TransactionStatusResult, CoreError> {
        let conn_key = self.conn_key_for(&conn_id).await?;
        let owner_key = crate::connection_manager::tx_owner_key(&conn_key, Some(session_id));
        // 先查注册表（重复开在这里拒），再去取会话连接：取连接会 ping，事务正占着 gate
        self.manager.precheck_begin(&owner_key).await?;
        let db = match self
            .manager
            .ensure_session_connection(&conn_key, session_id)
            .await?
        {
            Some(db) => db,
            // 会话挂的不是这条连接（键传错 / tab 已关到别的库）：走共享连接，
            // 事务仍记在 `s:<会话>` 名下——不自作主张改归属。
            None => self.get_database(Some(conn_key.clone())).await?,
        };
        self.manager.begin_transaction_on(&owner_key, db).await?;
        Ok(self.transaction_status_on(&conn_key, &owner_key).await)
    }

    /// 提交事务（返回提交后的状态：已不在事务里）
    ///
    /// 归属键同样要过 [`tx_owner_key`]：`begin_transaction` 把它记在 `c:<连接 id>` 下，
    /// 拿裸连接 id 去提就会报「这个会话上没有活动事务」。
    pub async fn commit_transaction(
        &self,
        conn_id: Option<String>,
    ) -> Result<TransactionStatusResult, CoreError> {
        let conn_key = self.conn_key_for(&conn_id).await?;
        let owner_key = crate::connection_manager::tx_owner_key(&conn_key, None);
        self.manager.commit_transaction(&owner_key).await?;
        Ok(self.transaction_status_on(&conn_key, &owner_key).await)
    }

    /// 提交**会话事务**（K11c，`s:<会话>`）
    pub async fn commit_session_transaction(
        &self,
        conn_id: Option<String>,
        session_id: &str,
    ) -> Result<TransactionStatusResult, CoreError> {
        let conn_key = self.conn_key_for(&conn_id).await?;
        let owner_key = crate::connection_manager::tx_owner_key(&conn_key, Some(session_id));
        self.manager.commit_transaction(&owner_key).await?;
        Ok(self.transaction_status_on(&conn_key, &owner_key).await)
    }

    /// 回滚事务（返回回滚后的状态：已不在事务里）
    ///
    /// 归属键同 [`Self::commit_transaction`]：裸连接 id 找不到 `c:<连接 id>` 名下的事务。
    pub async fn rollback_transaction(
        &self,
        conn_id: Option<String>,
    ) -> Result<TransactionStatusResult, CoreError> {
        let conn_key = self.conn_key_for(&conn_id).await?;
        let owner_key = crate::connection_manager::tx_owner_key(&conn_key, None);
        self.manager.rollback_transaction(&owner_key).await?;
        Ok(self.transaction_status_on(&conn_key, &owner_key).await)
    }

    /// 回滚**会话事务**（K11c，`s:<会话>`）
    pub async fn rollback_session_transaction(
        &self,
        conn_id: Option<String>,
        session_id: &str,
    ) -> Result<TransactionStatusResult, CoreError> {
        let conn_key = self.conn_key_for(&conn_id).await?;
        let owner_key = crate::connection_manager::tx_owner_key(&conn_key, Some(session_id));
        self.manager.rollback_transaction(&owner_key).await?;
        Ok(self.transaction_status_on(&conn_key, &owner_key).await)
    }

    /// 获取事务状态：**读真值**（连接管理器上的活动事务），不再是固定返回“未开启”
    pub async fn get_transaction_status(
        &self,
        conn_id: Option<String>,
    ) -> Result<TransactionStatusResult, CoreError> {
        // 状态查询不该因为「没有连接」而报错：没有连接 = **没有事务**，这就是完整答案。
        // 开事务 / 回滚不一样——它们非要一条连接不可，所以照旧报 NoActiveConnection。
        let key = match self.conn_key_for(&conn_id).await {
            Ok(key) => key,
            Err(_) if conn_id.is_none() => {
                return Ok(TransactionStatusResult {
                    conn_id: DEFAULT_CONN_KEY.to_string(),
                    is_in_transaction: false,
                    transaction_start_time_ms: None,
                    transaction_duration_ms: None,
                });
            }
            Err(error) => return Err(error),
        };
        Ok(self.transaction_status(&key).await)
    }

    /// 事务等接口要的**真实连接 id**：`None` → 当前活动连接
    ///
    /// 不能拿 `DEFAULT_CONN_KEY`（"active"）去开事务：那是个给缓存/取消令牌归档用的虚拟键，
    /// 拿去查连接会得到 `Connection 'active' not found`。
    async fn conn_key_for(&self, conn_id: &Option<String>) -> Result<String, CoreError> {
        match conn_id {
            Some(id) => Ok(id.clone()),
            None => self
                .manager
                .get_active_connection_id()
                .await
                .ok_or_else(|| {
                    CoreError::connection(shared::error::ConnectionError::NoActiveConnection)
                }),
        }
    }

    /// 把一个连接的事务状态拼成结果（时间戳由“已开多久”倒推，界面要的是真实值）
    ///
    /// 归属键必须过 [`tx_owner_key`]：`transactions` 是按归属键记账的（K11c 起连接事务记在
    /// `c:<连接 id>` 下）。直接拿裸连接 id 去查永远是「没有事务」——`begin_transaction`
    /// 明明开成了，返回的状态却报未开启。
    async fn transaction_status(&self, conn_key: &str) -> TransactionStatusResult {
        let owner_key = crate::connection_manager::tx_owner_key(conn_key, None);
        self.transaction_status_on(conn_key, &owner_key).await
    }

    /// 同上，但把「报出去的连接 id」与「查哪把归属键」分开（K11c）
    ///
    /// 会话事务的键是 `s:<文档 id>`，那不是连接 id——`TransactionStatusResult.conn_id`
    /// 要报**真实连接**，否则状态栏会显示一个查不到的连接。
    async fn transaction_status_on(
        &self,
        conn_key: &str,
        owner_key: &str,
    ) -> TransactionStatusResult {
        let elapsed = self.manager.transaction_elapsed(owner_key).await;
        TransactionStatusResult {
            conn_id: conn_key.to_string(),
            is_in_transaction: elapsed.is_some(),
            transaction_start_time_ms: elapsed
                .map(|elapsed| unix_ms_now().saturating_sub(elapsed.as_millis() as u64)),
            transaction_duration_ms: elapsed.map(|elapsed| elapsed.as_millis() as u64),
        }
    }

    /// 取消指定连接正在执行的查询
    pub async fn cancel_query(&self, conn_id: Option<String>) -> Result<bool, CoreError> {
        let conn_id_str = match conn_id {
            Some(ref id) => id.clone(),
            None => DEFAULT_CONN_KEY.to_string(),
        };
        if conn_id_str.is_empty() {
            return Err(CoreError::connection(
                shared::error::ConnectionError::NoActiveConnection,
            ));
        }
        Ok(self.manager.cancel_query(&conn_id_str).await > 0)
    }
}

/// 查询超时错误（统一构造，执行与历史记录共用）
fn query_timeout_error(sql: &str, timeout_ms: u64) -> CoreError {
    CoreError::database(DatabaseError::Query {
        sql: sql.to_string(),
        reason: format!("Query timed out after {}ms", timeout_ms),
        position: None,
        location: None,
    })
}

/// 事务内语句的**限时执行**结果
enum TransactionBounded {
    /// 语句跑完了（成功或驱动报错，交调用方分派）
    Done(Result<QueryResult, CoreError>),
    /// 连接上已经没有活动事务（竞态兜底：回落普通路径）
    NoTransaction,
    /// 超时（附带配置的毫秒数，供报错文案）
    TimedOut(u64),
    /// 用户按了停止（K8c）：事务内语句此前完全没有取消口，`cancel_query` 打不到它
    Cancelled,
}

/// 事务内语句包一层墙钟超时 + 取消（【B4 余项】/ K8c）
///
/// 驱动 `Transaction` trait 没有 cancel 令牌入口（`run_plain` 的取消手段进不来），
/// 所以这里的取消是**放弃等待**而不是驱动级真取消：到点/被取消后调用方负责弃事务 +
/// 断连止损（见 `execute` 的事务分支），服务端会随连接断开中止语句。
/// `timeout_ms = None` 不包超时（与 `run_plain` 同口径）；`cancel = None` 不监听取消。
async fn query_in_transaction_bounded(
    manager: &Arc<ConnectionManager>,
    tx_key: &str,
    sql: &str,
    params: Vec<Value>,
    timeout_ms: Option<u64>,
    cancel: Option<CancellationToken>,
) -> TransactionBounded {
    // 有参数走绑定通道、没参数走原路径：两条在驱动里是同一次 `Transaction` 调用，
    // 这里不合并成一条是为了让空参数的调用方**一字不差**地走老路径（含多语句支持）。
    let run = |manager: &Arc<ConnectionManager>, sql: String, params: Vec<Value>| {
        let manager = Arc::clone(manager);
        let tx_key = tx_key.to_string();
        async move {
            if params.is_empty() {
                manager.query_in_transaction(&tx_key, &sql).await
            } else {
                manager
                    .query_in_transaction_with_params(&tx_key, &sql, params)
                    .await
            }
        }
    };

    // 三路竞争：语句跑完 / 超时到点 / 用户按停止。谁先来谁胜出，其余分支随 future
    // 一起 drop（语句 future 被 drop 只是放弃等待，服务端的语句由调用方的断连兜底）。
    let execution = run(manager, sql.to_string(), params);
    tokio::pin!(execution);
    let deadline = async move {
        match timeout_ms {
            Some(ms) => tokio::time::sleep(tokio::time::Duration::from_millis(ms)).await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(deadline);
    let stopped = async move {
        match cancel {
            Some(token) => token.cancelled().await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(stopped);

    tokio::select! {
        outcome = &mut execution => match outcome {
            Some(result) => TransactionBounded::Done(result),
            None => TransactionBounded::NoTransaction,
        },
        _ = &mut deadline => TransactionBounded::TimedOut(timeout_ms.unwrap_or(0)),
        _ = &mut stopped => TransactionBounded::Cancelled,
    }
}

/// 普通执行路径（**带取消令牌与超时**）
///
/// 事务内的语句走另一条路（驱动的事务对象只有 `query/commit/rollback`，没有取消入口），
/// 所以只有这里能取消与超时。
async fn run_plain(
    manager: &Arc<ConnectionManager>,
    db: &DynDatabase,
    sql: &str,
    params: Vec<Value>,
    timeout_ms: Option<u64>,
    conn_key: &String,
) -> Result<QueryResult, CoreError> {
    // 取消令牌按**请求**登记（`{conn_id}#{seq}`）：同一连接上后发起的请求不会覆盖
    // 前一个的令牌，前一个仍可被停止；结束/取消时也只删自己那一条。
    let request_id = manager.new_request_id(conn_key);
    let cancel_token = manager.create_cancel_token(&request_id, conn_key).await;
    // 【K8a】有参数走绑定通道。`Database` 上没有"可取消的带参数查询"（`query_with_cancel`
    // 只收 SQL 文本），所以这条分支的**超时**能用、**取消**退化为"到点放弃等待"——
    // 与本文件里事务路径的超时语义一致，如实写在注释里而不是假装支持。
    let result = if !params.is_empty() {
        let bound = db.query_with_params(sql, params);
        match timeout_ms {
            Some(timeout_ms) => {
                match tokio::time::timeout(tokio::time::Duration::from_millis(timeout_ms), bound)
                    .await
                {
                    Ok(inner) => inner,
                    Err(_elapsed) => Err(query_timeout_error(sql, timeout_ms)),
                }
            }
            None => bound.await,
        }
    } else if let Some(timeout_ms) = timeout_ms {
        match tokio::time::timeout(
            tokio::time::Duration::from_millis(timeout_ms),
            db.query_with_cancel(sql, cancel_token.clone()),
        )
        .await
        {
            Ok(inner_result) => inner_result,
            Err(_elapsed) => {
                cancel_token.cancel();
                Err(query_timeout_error(sql, timeout_ms))
            }
        }
    } else {
        db.query_with_cancel(sql, cancel_token).await
    };
    manager.remove_cancel_token(&request_id).await;
    result
}

/// 取数通道的普通路径（**带取消令牌与超时**）：逐页取到 `cap`，不再全量物化。
///
/// 与 [`run_plain`] 的区别只有取数方式：取消 / 超时 / 令牌登记完全同形。
/// 取消粒度是「一页」——在途的一页不可中断（四个客户端库都没有中途取消口），
/// 页与页之间检查令牌（`fetch_exec::fetch` 内）。
async fn run_plain_paged(
    manager: &Arc<ConnectionManager>,
    db: &DynDatabase,
    sql: &str,
    timeout_ms: Option<u64>,
    conn_key: &String,
    cap: Option<u64>,
    budget: Option<crate::services::fetch_exec::FetchAllBudget>,
    resume_at: u64,
) -> Result<(QueryResult, Applied), CoreError> {
    let request_id = manager.new_request_id(conn_key);
    let cancel_token = manager.create_cancel_token(&request_id, conn_key).await;
    // 三条入口共用同一份循环（`fetch_exec::run`）：
    // - `resume_at > 0`：把「取全部」切成可暂停的段（洞察取数「继续拉完」）；
    // - 给了预算：取全部但按消费方给的闸门收尾；
    // - 都没给：出厂口径，与改造前完全一致。
    let fetch_token = cancel_token.clone();
    let fetch_future = async move {
        if resume_at > 0 {
            crate::services::fetch_exec::fetch_all_from(
                db,
                sql,
                resume_at,
                fetch_token.clone(),
                budget.unwrap_or(crate::services::fetch_exec::FetchAllBudget::DEFAULT),
            )
            .await
        } else if let Some(budget) = budget {
            crate::services::fetch_exec::fetch_with_budget(
                db,
                sql,
                cap,
                fetch_token.clone(),
                budget,
            )
            .await
        } else {
            crate::services::fetch_exec::fetch(db, sql, cap, fetch_token.clone()).await
        }
    };
    let outcome = if let Some(timeout_ms) = timeout_ms {
        match tokio::time::timeout(tokio::time::Duration::from_millis(timeout_ms), fetch_future)
            .await
        {
            Ok(inner_result) => inner_result,
            Err(_elapsed) => {
                cancel_token.cancel();
                Err(query_timeout_error(sql, timeout_ms))
            }
        }
    } else {
        fetch_future.await
    };
    manager.remove_cancel_token(&request_id).await;
    outcome.map(|out| (out.result, out.applied))
}

/// 当前 unix 毫秒时间戳（失败时给 0：界面只拿它减一下算时长，不做绝对时间展示）
fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

pub fn value_to_sql(val: &serde_json::Value) -> String {
    match val {
        serde_json::Value::Null => "NULL".to_string(),
        serde_json::Value::Bool(b) => {
            if *b {
                "TRUE".to_string()
            } else {
                "FALSE".to_string()
            }
        }
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        serde_json::Value::Array(arr) => {
            format!("'{}'", serde_json::to_string(arr).unwrap_or_default())
        }
        serde_json::Value::Object(obj) => {
            format!("'{}'", serde_json::to_string(obj).unwrap_or_default())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_service() -> SqlService {
        SqlService::new(Arc::new(ConnectionManager::new()))
    }

    #[tokio::test]
    async fn test_execute_empty_sql() {
        let service = new_service();
        let result = service.execute(None, "", Default::default()).await;
        assert!(result.is_err());
    }

    /// 【B4 余项】事务内语句超时：到点报「事务已回滚」、活动事务被弃、连接重建
    ///
    /// 离线可跑：sqlite 文件库 + 有界递归 CTE 烧 CPU（线性递归的队列深度恒 1，
    /// 不会堆积内存）；`use_transaction: true` 让语句走事务分支，150ms 必超时。
    ///
    /// 上界取「数秒能自然跑完」的量而不是无穷：超时只是**放弃等待**（外层 future
    /// drop），阻塞线程里的语句会继续跑到自然结束——tokio 阻塞线程是非 daemon 的，
    /// 测试进程要等它退出；上界无穷 = 测试进程永远退不出去（实测踩到）。
    #[tokio::test]
    async fn transaction_statement_times_out_and_rolls_back() {
        use crate::{AutoDriverRegistrar, DriverConnectionConfig};

        AutoDriverRegistrar::register_builtin_drivers();
        let manager = Arc::new(ConnectionManager::new());
        let mut config = DriverConnectionConfig::new("sqlite");
        config.name = Some("事务超时单测".to_string());
        config.file_path = Some(
            paths::temp_dir()
                .join("engine-tx-timeout-test.db")
                .to_string_lossy()
                .into_owned(),
        );
        let (conn_id, _db) = manager
            .create_connection_with_registry(config)
            .await
            .expect("sqlite 建连");
        let service = SqlService::new(manager.clone());

        let options = SqlExecuteOptions {
            record_history: false,
            // 自动提交关 → 引擎自动开事务 → 语句进事务分支（被限时包裹）
            use_transaction: true,
            timeout_ms: Some(150),
            ..Default::default()
        };
        // 150ms 跑不完、但十几秒内能自然结束的量：超时先到，测试进程能退出
        //（上界别调大——debug 下 rusqlite 每次迭代 ~0.3µs，1e8 ≈ 30s，是本测试的主要耗时）
        let slow = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c \
                    WHERE x < 100000000) SELECT COUNT(*) FROM c";
        let started = std::time::Instant::now();
        let error = service
            .execute(Some(conn_id.clone()), slow, options)
            .await
            .expect_err("慢查询必须超时");
        let message = error.to_string();
        assert!(message.contains("timed out"), "{message}");
        assert!(
            message.contains("transaction rolled back"),
            "文案要说清事务已回滚：{message}"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "超时要按配置的 150ms 生效，而不是跑完或无限等"
        );
        assert!(
            !manager
                .has_transaction(&crate::connection_manager::tx_owner_key(&conn_id, None))
                .await,
            "超时后活动事务必须已被弃（界面 TX 状态随之消失）"
        );
        manager.remove_connection(&conn_id).await;
        let _ = std::fs::remove_file(paths::temp_dir().join("engine-tx-timeout-test.db"));
    }

    /// 【B3】只读非事务语句必须走取数通道（`execute_paged`），并带回 `Applied`；
    /// 默认档位是 **500**（首屏 500），600 行的表因此报「还有更多」，而不是全取 600。
    #[tokio::test]
    async fn select_goes_through_paged_channel() {
        use crate::driver::fetch::{Exhausted, LimitImpl};
        use crate::{AutoDriverRegistrar, DriverConnectionConfig};

        AutoDriverRegistrar::register_builtin_drivers();
        let manager = Arc::new(ConnectionManager::new());
        let path = paths::temp_dir().join("engine-paged-channel-test.db");
        let _ = std::fs::remove_file(&path);
        let mut config = DriverConnectionConfig::new("sqlite");
        config.name = Some("分页通道单测".to_string());
        config.file_path = Some(path.to_string_lossy().into_owned());
        let (conn_id, db) = manager
            .create_connection_with_registry(config)
            .await
            .expect("sqlite 建连");
        db.query("CREATE TABLE t (n INTEGER)").await.expect("建表");
        db.query(
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 600) \
             INSERT INTO t SELECT x FROM c",
        )
        .await
        .expect("灌数据");

        let service = SqlService::new(manager.clone());
        let out = service
            .execute(
                Some(conn_id.clone()),
                "SELECT n FROM t",
                SqlExecuteOptions {
                    record_history: false,
                    ..Default::default()
                },
            )
            .await
            .expect("查询");

        assert_eq!(out.result.total_rows(), 500, "默认首屏 500 行");
        assert_eq!(out.result.columns, vec!["n".to_string()], "表头来自第一页");
        let applied = out.applied.expect("只读非事务语句必须走取数通道");
        assert_eq!(applied.exhausted, Exhausted::No, "600 行表没取完");
        assert_eq!(
            applied.limit,
            LimitImpl::ClientSideStop,
            "SQLite 是客户端读到 500 行就停，不是服务端上限"
        );
        assert!(out.truncated, "还有 100 行没取，必须如实说「还有更多」");
        assert_eq!(
            applied.consistency,
            crate::driver::fetch::Consistency::Moving,
            "续取是重新执行 + 跳行：跨页可能因并发写入漂移，必须如实报"
        );

        manager.remove_connection(&conn_id).await;
        let _ = std::fs::remove_file(&path);
    }

    /// 【K4】事务内取数同样按页：事务对象只有 `query`、没有 `execute_paged`，
    /// 不套窗口就等于把整个结果集在事务里物化——首屏要等全量。
    ///
    /// 钉四件事：首屏只取一页（1200 行的表不返回 1200 行）、`after_row` 能续到正确的行、
    /// 到底那页如实报「取完了」、以及**不把 SQL 改写夸成驱动能力**（`LimitImpl::None`）。
    #[tokio::test]
    async fn transaction_select_is_windowed_to_one_page() {
        use crate::driver::fetch::{Consistency, Exhausted, LimitImpl};
        use crate::{AutoDriverRegistrar, DriverConnectionConfig};

        AutoDriverRegistrar::register_builtin_drivers();
        let manager = Arc::new(ConnectionManager::new());
        let path = paths::temp_dir().join("engine-tx-window-test.db");
        let _ = std::fs::remove_file(&path);
        let mut config = DriverConnectionConfig::new("sqlite");
        config.name = Some("事务取数单测".to_string());
        config.file_path = Some(path.to_string_lossy().into_owned());
        let (conn_id, db) = manager
            .create_connection_with_registry(config)
            .await
            .expect("sqlite 建连");
        db.query("CREATE TABLE t (n INTEGER)").await.expect("建表");
        db.query(
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 1200) \
             INSERT INTO t SELECT x FROM c",
        )
        .await
        .expect("灌数据");

        let service = SqlService::new(manager.clone());
        let options = |after_row: Option<usize>| SqlExecuteOptions {
            record_history: false,
            // 自动提交关 → 语句进事务分支（K4 之前这条分支整体物化）
            use_transaction: true,
            after_row,
            ..Default::default()
        };

        let first = service
            .execute(
                Some(conn_id.clone()),
                "SELECT n FROM t ORDER BY n",
                options(None),
            )
            .await
            .expect("事务内首屏");
        assert_eq!(
            first.result.total_rows(),
            500,
            "事务内首屏也只取一页，不再把 1200 行整体物化"
        );
        let applied = first.applied.expect("事务内也要知道「还有没有下一页」");
        assert!(applied.truncated, "1200 行的表首屏之后还有，必须如实说");
        assert_eq!(
            applied.exhausted,
            Exhausted::Unknown,
            "没取到底，不能说取完了"
        );
        assert_eq!(
            applied.limit,
            LimitImpl::None,
            "上限来自我们改写的 SQL，不是驱动有 LIMIT 参数——不能夸成驱动能力"
        );
        assert_eq!(
            applied.consistency,
            Consistency::Moving,
            "事务内续取同样是重跑窗口，隔离级别不足以保证同一快照时必须如实报"
        );

        let second = service
            .execute(
                Some(conn_id.clone()),
                "SELECT n FROM t ORDER BY n",
                options(Some(500)),
            )
            .await
            .expect("事务内续第二页");
        assert_eq!(second.result.total_rows(), 500, "第二页也是一页");
        // 载荷可能是行式也可能是列式（驱动自己决定），`to_rows` 是统一出口
        let rows = second.result.to_rows();
        assert_eq!(
            rows.first().map(|row| row[0].to_string()),
            Some("501".to_string()),
            "第二页首行必须是第 501 行：跨页顺序由外提的 ORDER BY 保证"
        );

        let last = service
            .execute(
                Some(conn_id.clone()),
                "SELECT n FROM t ORDER BY n",
                options(Some(1000)),
            )
            .await
            .expect("事务内第三页");
        assert_eq!(last.result.total_rows(), 200, "1200 - 1000 = 200 行");
        let applied = last.applied.expect("事务内也带事实");
        assert!(!applied.truncated, "取到底了不能再报「还有更多」");
        assert_eq!(applied.exhausted, Exhausted::Yes);

        manager.remove_connection(&conn_id).await;
        let _ = std::fs::remove_file(&path);
    }

    /// 【K7】深翻闸门：分页续取到 10,000 行就停，并告诉用户怎么继续；
    /// 「取全部」不是分页，不受闸门约束。
    ///
    /// 闸门判据是**已取行数**（`after_row`），所以不用真造一万行数据。
    #[tokio::test]
    async fn deep_fetch_stops_at_gate_and_says_how_to_continue() {
        use crate::{AutoDriverRegistrar, DriverConnectionConfig};

        AutoDriverRegistrar::register_builtin_drivers();
        let manager = Arc::new(ConnectionManager::new());
        let path = paths::temp_dir().join("engine-deep-gate-test.db");
        let _ = std::fs::remove_file(&path);
        let mut config = DriverConnectionConfig::new("sqlite");
        config.name = Some("深翻闸门单测".to_string());
        config.file_path = Some(path.to_string_lossy().into_owned());
        let (conn_id, _db) = manager
            .create_connection_with_registry(config)
            .await
            .expect("sqlite 建连");
        let service = SqlService::new(manager.clone());

        let error = service
            .execute(
                Some(conn_id.clone()),
                "SELECT 1",
                SqlExecuteOptions {
                    record_history: false,
                    after_row: Some(DEEP_FETCH_GATE_ROWS),
                    ..Default::default()
                },
            )
            .await
            .expect_err("到闸门必须停，而不是继续深翻");
        let message = error.to_string();
        assert!(message.contains("10000"), "文案要说清闸门行数：{message}");
        assert!(
            message.contains("分析引擎") || message.contains("全部获取"),
            "只拦不教等于把用户堵死，必须给出继续的路：{message}"
        );

        // 差一行不拦：闸门是 >=，不是「差不多」
        let just_before = service
            .execute(
                Some(conn_id.clone()),
                "SELECT 1",
                SqlExecuteOptions {
                    record_history: false,
                    after_row: Some(DEEP_FETCH_GATE_ROWS - 1),
                    ..Default::default()
                },
            )
            .await
            .expect("闸门前一页必须放行");
        assert_eq!(just_before.result.total_rows(), 0, "`SELECT 1` 只有一行");

        // 取全部走的是另一条路（`cap = None`），不该被分页闸门拦
        let all = service
            .execute(
                Some(conn_id.clone()),
                "SELECT 1",
                SqlExecuteOptions {
                    record_history: false,
                    fetch_all: true,
                    after_row: Some(DEEP_FETCH_GATE_ROWS * 2),
                    ..Default::default()
                },
            )
            .await
            .expect("取全部不受深翻闸门约束");
        assert_eq!(all.result.total_rows(), 1);

        manager.remove_connection(&conn_id).await;
        let _ = std::fs::remove_file(&path);
    }

    /// 「直接取全部」：同一个 600 行表，开了 `fetch_all` 就要 600 行、报到底。
    ///
    /// 这一条同时钉住「取全部不进查询缓存」的必要性：缓存命中会拿到 500 行那档，
    /// 若还读缓存，用户选了取全部却只得到 500 行 —— 这就是失真。
    #[tokio::test]
    async fn fetch_all_takes_whole_result() {
        use crate::driver::fetch::Exhausted;
        use crate::{AutoDriverRegistrar, DriverConnectionConfig};

        AutoDriverRegistrar::register_builtin_drivers();
        let manager = Arc::new(ConnectionManager::new());
        let path = paths::temp_dir().join("engine-fetch-all-test.db");
        let _ = std::fs::remove_file(&path);
        let mut config = DriverConnectionConfig::new("sqlite");
        config.name = Some("取全部单测".to_string());
        config.file_path = Some(path.to_string_lossy().into_owned());
        let (conn_id, db) = manager
            .create_connection_with_registry(config)
            .await
            .expect("sqlite 建连");
        db.query("CREATE TABLE t (n INTEGER)").await.expect("建表");
        db.query(
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 600) \
             INSERT INTO t SELECT x FROM c",
        )
        .await
        .expect("灌数据");

        let service = SqlService::new(manager.clone());
        let out = service
            .execute(
                Some(conn_id.clone()),
                "SELECT n FROM t",
                SqlExecuteOptions {
                    record_history: false,
                    fetch_all: true,
                    ..Default::default()
                },
            )
            .await
            .expect("查询");

        assert_eq!(out.result.total_rows(), 600, "取全部必须一行不少");
        let applied = out.applied.expect("取全部也走取数通道");
        assert_eq!(applied.exhausted, Exhausted::Yes);
        assert!(!out.truncated, "取到底不算截断");
        assert_eq!(
            applied.consistency,
            crate::driver::fetch::Consistency::Moving,
            "两页以上必是多次 execute_paged：不能标 Stable"
        );

        manager.remove_connection(&conn_id).await;
        let _ = std::fs::remove_file(&path);
    }

    /// 【#7】方言能力位决定续取落法：认 `LIMIT/OFFSET` → 套窗口；不认 → 客户端跳行。
    ///
    /// 这条钉的是「**不靠猜**」：SQL Server 走 JDBC/ODBC 时不认 `LIMIT`，
    /// 引擎不能再把 `SELECT * FROM (Q) … LIMIT n OFFSET m` 发过去。
    #[test]
    fn continuation_plan_respects_dialect_capability() {
        let sql = "SELECT n FROM t";
        match continuation_plan(true, sql, 500, 100) {
            Continuation::Windowed(window) => {
                let wrapped = &window.sql;
                assert!(
                    wrapped.contains("LIMIT 100"),
                    "窗口必须带 LIMIT 100：{wrapped}"
                );
                assert!(
                    wrapped.contains("OFFSET 500"),
                    "窗口必须带 OFFSET 500：{wrapped}"
                );
                assert!(
                    !window.body.is_empty(),
                    "窗口要带原句坐标，续取报错才能还原到用户那句"
                );
            }
            other => panic!("认方言时必须套窗口，实际 {other:?}"),
        }
        assert!(
            matches!(
                continuation_plan(false, sql, 500, 100),
                Continuation::ClientSideSkip
            ),
            "方言不认窗口：退回客户端跳行，不发必然语法错误的 SQL"
        );
    }

    /// 【#7】包不了的语句（元信息 / 非查询）不套窗口，也不落成客户端跳行。
    #[test]
    fn continuation_plan_keeps_whole_for_unwrappable_sql() {
        assert!(matches!(
            continuation_plan(true, "EXPLAIN SELECT 1", 10, 5),
            Continuation::Whole
        ));
        assert!(matches!(
            continuation_plan(false, "EXPLAIN SELECT 1", 10, 5),
            Continuation::Whole
        ));
    }

    /// 【续取】`after_row` = 已加载行数：跳过前 n 行再拿一页，末尾如实报到底。
    ///
    /// 钉住三件事：① 真的跳行了（600 行表首屏 500，续取只剩 100，而不是又给 500）；
    /// ② 续取是重跑（`Moving`），不许标 Stable；③ `Some(0)` 与 `None` 等价。
    #[tokio::test]
    async fn after_row_continues_from_the_next_page() {
        use crate::driver::fetch::{Consistency, Exhausted};
        use crate::{AutoDriverRegistrar, DriverConnectionConfig};

        AutoDriverRegistrar::register_builtin_drivers();
        let manager = Arc::new(ConnectionManager::new());
        let path = paths::temp_dir().join("engine-after-row-test.db");
        let _ = std::fs::remove_file(&path);
        let mut config = DriverConnectionConfig::new("sqlite");
        config.name = Some("续取单测".to_string());
        config.file_path = Some(path.to_string_lossy().into_owned());
        let (conn_id, db) = manager
            .create_connection_with_registry(config)
            .await
            .expect("sqlite 建连");
        db.query("CREATE TABLE t (n INTEGER)").await.expect("建表");
        db.query(
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 600) \
             INSERT INTO t SELECT x FROM c",
        )
        .await
        .expect("灌数据");

        let service = SqlService::new(manager.clone());

        // 首屏：500 行，还有 100 行没取
        let first = service
            .execute(
                Some(conn_id.clone()),
                "SELECT n FROM t ORDER BY n",
                SqlExecuteOptions {
                    record_history: false,
                    ..Default::default()
                },
            )
            .await
            .expect("首屏");
        let first_applied = first.applied.expect("走取数通道");
        assert_eq!(first.result.total_rows(), 500, "首屏 500");
        assert_ne!(
            first_applied.exhausted,
            Exhausted::Yes,
            "600 行只拿了 500，不许报到底"
        );

        // 续取：跳过前 500 行再拿一页 → 只剩最后 100 行
        let next = service
            .execute(
                Some(conn_id.clone()),
                "SELECT n FROM t ORDER BY n",
                SqlExecuteOptions {
                    record_history: false,
                    after_row: Some(500),
                    ..Default::default()
                },
            )
            .await
            .expect("续取");
        let next_applied = next.applied.expect("续取也走取数通道");
        assert_eq!(
            next.result.total_rows(),
            100,
            "跳行没生效就会又给 500 行——这一行就是证据"
        );
        assert_eq!(next_applied.exhausted, Exhausted::Yes, "这一页就是到底");
        assert!(!next.truncated, "取到底不算截断");
        assert_eq!(
            next_applied.consistency,
            Consistency::Moving,
            "续取是重跑 + 跳行：跨页可能漂移，不许标 Stable"
        );

        // 边界：`Some(0)` 与 `None` 等价（首屏），不是「续取 0 行」
        let zero = service
            .execute(
                Some(conn_id.clone()),
                "SELECT n FROM t ORDER BY n",
                SqlExecuteOptions {
                    record_history: false,
                    after_row: Some(0),
                    ..Default::default()
                },
            )
            .await
            .expect("after_row=0");
        assert_eq!(zero.result.total_rows(), 500, "跳过 0 行 != 续取");

        manager.remove_connection(&conn_id).await;
        let _ = std::fs::remove_file(&path);
    }

    /// 窗口包装：查询套上 `LIMIT/OFFSET`，尾分号与空白先去掉
    #[test]
    fn window_sql_wraps_queries_with_limit_and_offset() {
        use super::window_sql;

        let wrapped = window_sql("SELECT n FROM t", 1000, 2000).expect("查询能分段");
        assert!(wrapped.contains("SELECT n FROM t"), "{wrapped}");
        assert!(wrapped.ends_with("LIMIT 1000 OFFSET 2000"), "{wrapped}");
        // 别名是 MySQL 这类要别名的方言要求的
        assert!(wrapped.contains("AS rds_segment"), "{wrapped}");

        // 尾分号 / 空白不该带进子查询（带进就是语法错）
        let cleaned = window_sql("  SELECT 1;  ", 10, 0).expect("能分段");
        assert!(!cleaned.contains(";"), "{cleaned}");

        // `WITH …` 也是查询：照样能分段（`SELECT * FROM (WITH …)` 四个方言都认）
        let cte = window_sql("WITH x AS (SELECT 1 AS n) SELECT n FROM x", 10, 0);
        assert!(cte.is_some(), "CTE 应当能分段：{cte:?}");
    }

    /// 【K3】顶层 `ORDER BY` 必须被**提到外层**：内层子查询的顺序不被标准保证，
    /// 留在里面等于"第 3 页是哪 500 行"不成立。
    #[test]
    fn window_sql_hoists_top_level_order_by() {
        use super::window_sql;

        let wrapped = window_sql("SELECT n FROM t ORDER BY n DESC", 500, 1000).expect("能分段");
        assert!(
            wrapped.contains(") AS rds_segment ORDER BY n DESC LIMIT 500 OFFSET 1000"),
            "ORDER BY 必须落在**外层**、与 LIMIT 同一行：{wrapped}"
        );
        let inner = wrapped
            .split(") AS rds_segment")
            .next()
            .expect("总有前半段");
        assert!(
            !inner.to_uppercase().contains("ORDER BY"),
            "内层不该再留一份排序（白排一遍全表）：{inner}"
        );

        // 内层（括号里）的 ORDER BY 不是顶层子句，不该被搬出去
        let nested =
            window_sql("SELECT * FROM (SELECT n FROM t ORDER BY n) x", 500, 0).expect("能分段");
        assert!(
            nested.contains("(SELECT n FROM t ORDER BY n) x\n) AS rds_segment LIMIT 500 OFFSET 0"),
            "括号内的 ORDER BY 不属于顶层，必须原样留在里面：{nested}"
        );

        // 字符串字面量里的 `order by` 不是子句（词法层就该认出来）
        let literal = window_sql("SELECT 'order by x' AS s FROM t", 500, 0).expect("能分段");
        assert!(
            literal.contains("'order by x' AS s FROM t\n) AS rds_segment LIMIT 500 OFFSET 0"),
            "字面量里的 order by 不许当子句：{literal}"
        );
    }

    /// 【K3】原句自带顶层 `LIMIT` 时**不套窗口**：套了就得削掉用户的上限，
    /// 等于把"最多 10 行"放大成 500 行——那是改结果集，不是分页。
    #[test]
    fn window_sql_refuses_queries_with_their_own_limit() {
        use super::window_sql;

        for sql in [
            "SELECT n FROM t LIMIT 10",
            "SELECT n FROM t ORDER BY n LIMIT 10 OFFSET 20",
        ] {
            assert!(
                window_sql(sql, 500, 0).is_none(),
                "自带 LIMIT 不该套窗口：{sql}"
            );
        }
        // 续取落法随之变成"整取 + 客户端切"（不是重复第 1 页）
        assert!(matches!(
            super::continuation_plan(true, "SELECT n FROM t LIMIT 10", 500, 100),
            super::Continuation::Whole
        ));
    }

    /// 没有结果集的语句不能分段（DML / DDL / 空 / limit 0）
    #[test]
    fn window_sql_refuses_statements_without_a_result_set() {
        use super::window_sql;

        for sql in [
            "INSERT INTO t VALUES (1)",
            "UPDATE t SET n = 1",
            "DELETE FROM t",
            "CREATE TABLE t (n INT)",
            "",
            "   ;  ",
        ] {
            assert!(window_sql(sql, 1000, 0).is_none(), "不该能分段：{sql}");
        }
        assert!(window_sql("SELECT 1", 0, 0).is_none(), "limit 0 不是一段");
    }

    /// 【B10】元信息语句**不能**被窗口包装（真机踩到）：
    /// `SELECT * FROM (EXPLAIN SELECT …) AS rds_segment LIMIT 1000 OFFSET 0` 在 MySQL 上报 1064。
    /// 拿不到窗口就该走“原路执行”，而不是发一条包坏的语句出去。
    #[test]
    fn window_sql_leaves_meta_statements_alone() {
        use super::window_sql;

        for sql in [
            "EXPLAIN SELECT n FROM t",
            "EXPLAIN QUERY PLAN SELECT n FROM t",
            "SHOW TABLES",
            "PRAGMA table_info(t)",
        ] {
            assert!(
                window_sql(sql, 1000, 0).is_none(),
                "元信息语句不该被包：{sql}"
            );
        }
        // 正常查询照旧能包（分段抓取靠它）
        assert!(window_sql("SELECT n FROM t", 1000, 0).is_some());
    }

    /// 分段执行的报错要还原成**用户写的那句**：位置平移、回显的 SQL 换掉、落在包装上就不给位置
    #[test]
    fn segment_errors_are_rewritten_for_the_original_sql() {
        use super::{unwrap_segment_error, window_segment};

        fn query_error_at(sql: &str, position: usize) -> CoreError {
            CoreError::database(DatabaseError::Query {
                sql: sql.to_string(),
                reason: "boom".to_string(),
                position: Some(position),
                location: None,
            })
        }

        // PG 报的位置是相对**发出去的文本**（= 包装后）的：模拟“写错的列名”在包装里的偏移
        let original = "SELECT no_such_column_xyz FROM t";
        let window = window_segment(original, 1000, 0).expect("查询能分段");
        let typo_at = window.sql.find("no_such_column_xyz").expect("包装里有原句");
        // 先确认场景成立：包装确实把原句推后了（不然这条测试什么都没盯住）
        assert!(typo_at > 0, "原句不在包装的开头");

        let mapped: Result<(), CoreError> =
            unwrap_segment_error(Err(query_error_at(&window.sql, typo_at)), original, &window);
        let Err(CoreError::Database(err)) = mapped else {
            panic!("应当仍是查询错误");
        };
        let DatabaseError::Query { sql, position, .. } = *err else {
            panic!("应当仍是查询错误");
        };
        assert_eq!(sql, original, "回显的 SQL 应当是用户写的那句（不带包装）");
        let position = position.expect("位置该还原出来");
        assert_eq!(
            &original[position..position + "no_such_column_xyz".len()],
            "no_such_column_xyz",
            "还原后的位置要正好落在写错的词上（实得 {position}）"
        );

        // 位置落在包装上（`AS rds_segment` 那一带）→ 不给位置（给错位置比不给更糟）
        let tail = window.sql.find("AS rds_segment").expect("有别名");
        let tailed: Result<(), CoreError> =
            unwrap_segment_error(Err(query_error_at(&window.sql, tail)), original, &window);
        assert!(
            matches!(
                tailed,
                Err(CoreError::Database(err))
                    if matches!(&*err, DatabaseError::Query { position: None, .. })
            ),
            "落在包装上的位置不该给出去"
        );

        // 原句带前导空白：偏移要按**原句**（含空白）算，否则光标会差几个字
        let indented = "   SELECT no_such_column_xyz FROM t";
        let window = window_segment(indented, 10, 0).expect("能分段");
        let typo_at = window.sql.find("no_such_column_xyz").expect("有");
        let mapped: Result<(), CoreError> =
            unwrap_segment_error(Err(query_error_at(&window.sql, typo_at)), indented, &window);
        let Err(CoreError::Database(err)) = mapped else {
            panic!("应当仍是查询错误");
        };
        let DatabaseError::Query { position, .. } = *err else {
            panic!("应当仍是查询错误");
        };
        let position = position.expect("位置该还原出来");
        assert_eq!(
            &indented[position..position + "no_such_column_xyz".len()],
            "no_such_column_xyz",
            "带前导空白的原句也要对得上（实得 {position}）"
        );

        // 不是查询错误就原样放行（位置平移到别的错误域上就是胡乱改）
        let untouched: Result<(), CoreError> = unwrap_segment_error(
            Err(CoreError::database(DatabaseError::TableNotFound {
                table: "t".to_string(),
            })),
            original,
            &window,
        );
        assert!(
            matches!(
                untouched,
                Err(CoreError::Database(err))
                    if matches!(&*err, DatabaseError::TableNotFound { .. })
            ),
            "其它错误域不该被改写"
        );
    }

    /// **包装不许漏给用户看**（真机反馈 2026-09-21）：MySQL 会把出错点附近的原文贴进消息，
    /// 而那段原文正是我们发出去的包装文本；DuckDB 只贴用户那一行，但行号按包装后的文本数。
    #[test]
    fn segment_errors_do_not_leak_the_wrapper_text() {
        use super::{back_one_line, scrub_wrapper_text, window_segment};

        let original = "select * from order";
        let window = window_segment(original, 1000, 0).expect("查询能分段");

        // ① 真机样本（MySQL 1064）：出错点附近被整段回显——里面就带着我们的收尾段
        let mysql = format!(
            "error returned from database: 1064 (42000): You have an error in your SQL syntax; \
             check the manual that corresponds to your MySQL server version for the right syntax \
             to use near 'order{}' at line 2",
            window.tail
        );
        let scrubbed = scrub_wrapper_text(&mysql, &window);
        assert!(
            !scrubbed.contains("rds_segment"),
            "包装别名一个字符都不该漏：{scrubbed}"
        );
        assert!(
            scrubbed.contains("near 'order' at line 1"),
            "剩下的应当是用户那句的原文与行号：{scrubbed}"
        );

        // ② DuckDB 形态：只贴用户那一行 + 行号（我们的文本不在消息里，但行号是按包装后数的）
        let duckdb = format!(
            "Parser Error: syntax error at or near \"order\"\n\nLINE 2: {original}\n        ^"
        );
        let scrubbed = scrub_wrapper_text(&duckdb, &window);
        assert!(
            scrubbed.contains("LINE 1: select * from order"),
            "行号要回退成用户那句的：{scrubbed}"
        );

        // ③ 发出去的整段被原样回显 → 前缀与收尾都摘掉，只剩用户那句
        let echoed = format!("(SQL: {})", window.sql);
        let scrubbed = scrub_wrapper_text(&echoed, &window);
        assert!(!scrubbed.contains("rds_segment"), "{scrubbed}");
        assert!(!scrubbed.contains("SELECT * FROM ("), "{scrubbed}");
        assert!(scrubbed.contains(original), "用户那句仍在：{scrubbed}");

        // ④ 消息被**截断**（片段只到收尾段的前半截）→ 剩下那一截也要摘掉，引号要留住
        let cut = format!(
            "error returned from database: 1064 (42000): ... near 'order{}' at line 2",
            &window.tail[..22]
        );
        let scrubbed = scrub_wrapper_text(&cut, &window);
        assert!(!scrubbed.contains("rds_segment"), "{scrubbed}");
        assert!(
            scrubbed.contains("near 'order' at line 1"),
            "截断的片段也要还原成用户那句：{scrubbed}"
        );

        // ④ 与包装无关的报错一个字符都不改（超时这类文本里根本没有 SQL）
        let timeout = "Query timed out after 5000ms";
        assert_eq!(scrub_wrapper_text(timeout, &window), timeout);

        // ⑤ 行号边界：`LINE 1:` 不该被减成 0；词中间的 `LINE ` 不是标记
        assert_eq!(back_one_line("LINE 1: boom"), "LINE 1: boom");
        assert_eq!(back_one_line("BASELINE 3 done"), "BASELINE 3 done");
    }

    #[tokio::test]
    async fn test_execute_whitespace_sql() {
        let service = new_service();
        let result = service.execute(None, "   \n\t  ", Default::default()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_execute_no_active_connection() {
        let service = new_service();
        let result = service.execute(None, "SELECT 1", Default::default()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_execute_specific_connection_not_found() {
        let service = new_service();
        let result = service
            .execute(Some("nonexistent".into()), "SELECT 1", Default::default())
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_execute_with_record_history_option() {
        let service = new_service();
        let options = SqlExecuteOptions {
            record_history: true,
            ..Default::default()
        };
        let result = service.execute(None, "SELECT 1", options).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_execute_in_transaction_empty() {
        let service = new_service();
        let result = service.execute_in_transaction(None, vec![]).await;
        assert!(result.is_ok());
        let results = match result {
            Ok(r) => r,
            Err(_) => {
                panic!("expected Ok");
            }
        };
        assert!(results.is_empty());
    }

    #[tokio::test]
    async fn test_execute_in_transaction_no_connection() {
        let service = new_service();
        let result = service
            .execute_in_transaction(None, vec!["SELECT 1".into()])
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_query_no_connection() {
        let service = new_service();
        let result = service.query(None, "SELECT 1").await;
        assert!(result.is_err());
    }

    // SQL 历史的读写已下沉到 `rds-store::persistence::sql_history_store`
    // （作用域/路由/合并视图都在那儿测）。这里原有一组"调用返回 Ok"的冒烟测试会读写
    // 真实的 global.db，已随 JSON 载体一起删除。

    #[tokio::test]
    async fn test_begin_transaction_no_connection() {
        let service = new_service();
        let result = service.begin_transaction(None).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_commit_transaction_no_connection() {
        let service = new_service();
        let result = service.commit_transaction(None).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_rollback_transaction_no_connection() {
        let service = new_service();
        let result = service.rollback_transaction(None).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_get_transaction_status_no_connection() {
        let service = new_service();
        let result = service.get_transaction_status(None).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_cancel_query_no_connection() {
        let service = new_service();
        let result = service.cancel_query(None).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_cancel_query_specific_not_found() {
        let service = new_service();
        let result = service.cancel_query(Some("nonexistent".into())).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_register_external_database_no_connection() {
        let service = new_service();
        let result = service
            .register_external_database(None, "ext", "mysql", "mysql://localhost")
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_create_external_table_no_connection() {
        let service = new_service();
        let result = service
            .create_external_table(None, "ext", "public", "users", "ext_users")
            .await;
        assert!(result.is_err());
    }

    #[test]
    fn test_sql_execute_options_default() {
        let options = SqlExecuteOptions::default();
        assert!(!options.record_history);
        assert!(!options.use_transaction);
        assert!(options.timeout_ms.is_none());
        assert!(!options.use_cache);
    }

    #[test]
    fn test_sql_execute_result_construction() {
        let result = SqlExecuteResult {
            result: QueryResult::empty(),
            elapsed_ms: 42,
            truncated: false,
            audit: AuditMark::default(),
            applied: None,
        };
        assert_eq!(result.elapsed_ms, 42);
        assert!(!result.truncated);
        assert!(result.result.is_empty());
        assert!(result.audit.badge().is_none(), "没写审计就不出徽标");
    }

    // ---- C6d：结果侧审计留痕 ----

    #[test]
    fn audit_mark_badge_is_none_until_something_was_written() {
        assert!(AuditMark::default().badge().is_none());
        assert!(
            AuditMark {
                written: false,
                environment: Some("prod".into()),
            }
            .badge()
            .is_none()
        );
    }

    #[test]
    fn audit_mark_badge_names_the_environment() {
        let m = AuditMark {
            written: true,
            environment: Some("prod".into()),
        };
        assert_eq!(m.badge().as_deref(), Some("已记入审计 · prod"));
    }

    #[test]
    fn audit_mark_badge_omits_blank_environment() {
        for env in [None, Some(String::new()), Some("   ".into())] {
            let m = AuditMark {
                written: true,
                environment: env,
            };
            assert_eq!(m.badge().as_deref(), Some("已记入审计"));
        }
    }
}
