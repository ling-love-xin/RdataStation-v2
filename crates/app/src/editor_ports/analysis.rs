// 责任: 分析通道执行面（本地加速 / 联邦）——取项目分析库会话、按登记行挂载（加速档）、
//        跑语句，把引擎结果翻成编辑器要的 `QueryOutcome`。
//
// **不落表（K10d，取代 K10c 的"每次 CREATE TABLE AS"）**：查询产物默认只渲染，行回 Rust
// 走普通结果集；要不要落成 `rds_tmp` 里的表是用户在表层主动确认的动作，执行器不代劳。
// 续取与源库档同一形状：套 `LIMIT/OFFSET` 窗口重跑（`window_sql`），多取的一行只用来判
// "还有没有下一段"，不进化网格。
//
// 边界（2026-12-21 收口，取代「连接记录 → MountSpec → kernel::open」那条自拼链）：
//   - **参数只有一处真相**：`analysis_attach_sources` 一行（`attach_before` / `attach_after`）
//     加它 `cred_id` 指向的凭据。编辑器不读连接库的 host / port / 口令，也不自己拼 ATTACH——
//     否则同一个别名会有两套参数，谁先挂谁定，面板是否启用都拦不住。
//   - **加速档 = 找到登记行 → 启用它 → `attach_mount::mount_row` → `use_catalog`**：与数据面板、
//     项目打开重放走**同一条**挂载实现（`ATTACH` 是实例级事实，别名只允许一套参数）。
//   - **联邦档 = 直接用实例会话**：源已由面板 / 重放挂在实例上，catalog 实例级共享，这里只取
//     会话、把默认目录切到登记主源，**不 ATTACH**（也不再自己维护一份"源清单"）。
//   - **失败就是失败**：取行 / 启用 / 挂载 / 开会话 / 执行任一步都回明确原因，
//     **不回落源库档**——回落会让"切了通道还在源库上跑"变成没人发现的事实。
//   - 线程口径：`AnalysisGateway::run` 是同步契约，内部开专用 runtime 并阻塞等结果
//     （与 `WorkbenchSqlGateway` 同一种范式）；这条 runtime 只服务分析通道，不与执行 runtime 抢 worker。

use std::sync::mpsc;
use std::sync::Arc;

use editor_model::channel::ExecChannel;
use editor_model::contract::exec::FetchDirective;
use editor_model::contract::ContractError;
use editor_services::sql::analysis::{AnalysisGateway, AnalysisRequest};
use editor_services::sql::executor::QueryOutcome;
use editor_services::sql::federation::explain_federation_error;
use engine::analysis::kernel::SessionHandle;
use engine::driver::utils::returns_rows;
use engine::duckdb::federation::attach_mount::{self, DATA_OBJECTS_OWNER};
use engine::persistence::analysis_sources;
use engine::services::sql_service::{window_sql, DEFAULT_FETCH_ROWS};

/// 分析通道执行面（进程内一份；宿主装配期建一次）
pub struct WorkbenchAnalysis {
    /// 保活：`spawn` 拿的是这条 runtime 的 `Handle`，drop 之后任务会静默丢
    _runtime: Arc<tokio::runtime::Runtime>,
}

impl WorkbenchAnalysis {
    pub fn new() -> Result<Self, ContractError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            // 2 个 worker：一条在等引擎、另一条还能接下一格（`ExecRuntime` 的并行额是 4，
            // 但分析会话本身在引擎侧串行排队，多开线程只是让等的人不互相堵）
            .worker_threads(2)
            .enable_all()
            .thread_name("rds-editor-analysis-rt")
            .build()
            .map_err(|error| {
                ContractError::new(format!("分析通道 runtime 建不起来：{error}"))
            })?;
        Ok(Self {
            _runtime: Arc::new(runtime),
        })
    }
}

impl AnalysisGateway for WorkbenchAnalysis {
    fn run(&self, request: AnalysisRequest<'_>) -> Result<QueryOutcome, ContractError> {
        let channel = request.channel;
        let conn = request.connection.to_string();
        let owner = request.owner.to_string();
        let sql = request.sql.to_string();
        let fetch = request.fetch;

        let (sender, receiver) = mpsc::channel();
        self._runtime.spawn(async move {
            // 接收端可能已经走了（窗口关了 / 请求被丢弃）：发不出去就算了，panic 没有意义
            let _ = sender.send(execute(channel, &conn, &owner, &sql, fetch).await);
        });
        receiver
            .recv()
            .map_err(|_| ContractError::new("分析通道的执行线程没有回来（宿主已退出？）"))?
    }
}

/// 一次分析通道执行：按档取会话 → 跑一页 → 翻结果
///
/// 取数口径与源库档对齐（刀 1b / K10d）：
/// - 默认只取一页（[`DEFAULT_FETCH_ROWS`] + 1 行探测），`after_row` 即续取起点；
/// - 「取全部」按原句整取，不套窗口；
/// - 产物**不建表**（见文件头）。
async fn execute(
    channel: ExecChannel,
    conn: &str,
    owner: &str,
    sql: &str,
    fetch: FetchDirective,
) -> Result<QueryOutcome, ContractError> {
    let handle = match channel {
        ExecChannel::Accelerated => open_accelerated(conn, owner).await?,
        ExecChannel::Federated => open_federated(owner).await?,
        ExecChannel::Source => {
            // 不该到：源库档在执行器里已分流给驱动端口
            return Err(ContractError::new(
                "源库档不走分析通道（执行器分流失效了，请报缺陷）",
            ));
        }
    };
    // 多取一行只用来判「还有没有下一段」：进网格的永远是完整一页。
    // 只给会回行的语句套窗口：DDL/DML 包成子查询会被 DuckDB 直接拒（它们原样执行，
    // 零列结果由执行器转成「影响 N 行」消息）。
    let window = (!fetch.all)
        .then(|| stable_window(sql, DEFAULT_FETCH_ROWS + 1, fetch.after_row.unwrap_or(0)))
        .flatten();
    let text = window.as_deref().unwrap_or(sql);
    let mut result = handle.run(text).map_err(|error| {
        let text = error.to_string();
        // 联邦档的最后一公里：DuckDB 只会说 `Catalog "shop" does not exist`（它不知道
        // 那是我们没挂上的源）。挂载失败的原因在会话快照里，缀上去——否则用户会去查表名，
        // 而真因在挂载（缺库名 / 参数被拒 / 源库连不上）。
        //
        // 只在联邦档做：加速档单源、挂载失败在取会话时就已报错，走不到这里。
        let text = match handle.snapshot() {
            Some(snapshot) if channel == ExecChannel::Federated => {
                explain_federation_error(&snapshot, text)
            }
            _ => text,
        };
        ContractError::new(format!("{}通道执行失败：{text}", channel.label()))
    })?;
    let truncated = window.is_some() && result.total_rows() > DEFAULT_FETCH_ROWS;
    if truncated {
        // 探测行丢掉，不留在结果集里（否则每页都会多出一行）
        result.truncate(DEFAULT_FETCH_ROWS);
    }
    // 影响行数在 `into_parts` 消费 result 之前取出（DML/DDL 由引擎执行路径如实报）
    let affected_rows = result.affected_rows;
    // `truncated` 同时就是 `has_more` 的来源（执行器按 `table.truncated()` 汇总）
    let table = super::sql::table(result, truncated)?;
    Ok(QueryOutcome {
        table,
        affected_rows,
        audit: None,
        // 不落表：产物只在回执里，`rds_tmp` 里不留任何匿名表
        spill: None,
    })
}

/// 一页查询的窗口包装；**没有顶层 `ORDER BY` 时先补一个稳定序**
///
/// 为什么必须补：`LIMIT/OFFSET` 重跑本身不保证行序，两页之间会重复 / 跳行。
/// `ORDER BY ALL` 是 DuckDB 的全列排序，跨页不重不漏（完全相同的行互换位置看不出来，
/// 那本来也不可区分）。用户自己写了顶层 `ORDER BY` 就尊重他的序，不再套。
///
/// 包不出来（元信息语句 / 行锁子句 / 原句自带 `LIMIT`）时返回 `None`：按原句整取，
/// 不假装分页——与源库档 `Continuation::Whole` 同一条取舍。
fn stable_window(sql: &str, limit: usize, offset: usize) -> Option<String> {
    let body = sql.trim().trim_end_matches(';').trim_end();
    if body.is_empty() {
        return None;
    }
    // 写 / DDL / SET 这类不回行的语句不能套 `SELECT * FROM (...)` 窗口：
    // 原样执行，影响行数由执行器转成消息回执。
    if !returns_rows(body) {
        return None;
    }
    let ordered = if rds_sql::has_top_level_order(body) {
        body.to_string()
    } else {
        format!("SELECT * FROM (\n{body}\n) AS rds_stable\nORDER BY ALL")
    };
    window_sql(&ordered, limit, offset)
}

/// 本地加速档：连接 id → **登记行** → 启用 → 挂载 → 本档会话切到该别名
///
/// 为什么不再用连接记录拼串：连接记录的 host / port / 口令只是"连接表单里的值"，
/// 挂进分析实例的参数是登记行（用户可在源表单里改 `attach_before`）加凭据表。两套并存时，
/// 面板和编辑器会对同一别名给出两套参数，`ATTACH` 幂等 ⇒ 谁先挂谁定。
async fn open_accelerated(conn: &str, owner: &str) -> Result<SessionHandle, ContractError> {
    let conn_id = conn.trim();
    if conn_id.is_empty() {
        return Err(ContractError::new(
            "加速档没有连接身份，找不对应哪条源登记行",
        ));
    }
    // 找行 / 启用 / 取凭据 / 挂载 / 记状态全在引擎那一个入口里：面板、重放、编辑器同一套
    let alias = attach_mount::mount_connection(DATA_OBJECTS_OWNER, "编辑器 · 加速", conn_id)
        .map_err(|reason| ContractError::new(format!("加速档挂载失败：{reason}")))?;

    let handle = session_of(owner, "编辑器 · 加速", "accelerated")?;
    if let SessionHandle::Instance { session, .. } = &handle {
        session.use_catalog(&alias).map_err(|error| {
            ContractError::new(format!("加速档开会话成功、切主源失败：{error}"))
        })?;
    }
    Ok(handle)
}

/// 联邦档：**直接用实例会话**，把默认目录切到登记主源
///
/// 源由数据面板 / 项目打开重放挂好（同一条 `mount_row`），`ATTACH` 是实例级事实、catalog
/// 实例级共享，所以这里既不挂源、也不维护清单；切换只影响本会话的 `search_path`。
async fn open_federated(owner: &str) -> Result<SessionHandle, ContractError> {
    let handle = session_of(owner, "编辑器 · 联邦", "federated")?;
    let SessionHandle::Instance { session, .. } = &handle else {
        return Err(ContractError::new(
            "联邦档没拿到分析实例会话（内核没给 Instance 档，请报缺陷）",
        ));
    };
    match analysis_sources::primary_alias_cached() {
        Some(alias) => {
            if let Err(reason) = session.use_catalog(&alias) {
                // 主源没挂上：回退到 memory，再把原因说清——不说的话用户只会看到
                // 一堆"表不存在"，而真因是那条源没启用 / 挂载失败。
                let _ = session.reset_search_path();
                return Err(ContractError::new(format!(
                    "联邦档的主源 {alias} 没挂上：{reason}。到数据对象面板确认这条源是亮的"
                )));
            }
        }
        // 项目没登记主源：默认目录保持 memory（临时表照常可用），不当错误
        None => {
            let _ = session.reset_search_path();
        }
    }
    Ok(handle)
}

/// 分析实例上按 **owner（文档 id）** 取会话；`label` 是面板 / 日志里显示的档位词
fn session_of(
    owner: &str,
    tag: &str,
    label: &'static str,
) -> Result<SessionHandle, ContractError> {
    let instance = engine::duckdb::instance::instance()
        .map_err(|error| ContractError::new(format!("分析实例起不来：{error}")))?;
    let session = instance
        .ensure_session(owner, tag)
        .map_err(|error| ContractError::new(format!("{tag}会话开不起来：{error}")))?;
    Ok(SessionHandle::Instance { session, label })
}
