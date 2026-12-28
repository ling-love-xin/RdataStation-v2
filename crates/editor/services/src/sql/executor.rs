// 责任: Connection 后端的数据面——把 `ExecRequest` 变成一次真实查询并装成 `Envelope`。
//
// 边界：
//   - 本文件**不碰驱动**：SQL 真正怎么发、结果怎么翻译成 `TableData` 由宿主注入的
//     `SqlGateway` 实现（app 侧接线 engine / database），services 只负责本地校验、计时与装信封。
//   - 不做语句类型 / 通道写闸：分析档的本地写合法，外部源只读由引擎与驱动在执行时报错。
//   - 有列的结果装成表格；零列的写 / DDL 成功不造假网格，装成 `Outcome::Message`
//     （影响行数随消息给出，驱动没报就只说成功）；失败仍是 `Outcome::Error`，由宿主决定落点。
//   - 表之外的两项执行事实（写语句影响行数 / 审计徽标，C6e）由端口随表带回（`query_with_meta`），
//     落在 `ExecMeta` 上而不是 `TableData` 里；端口不给就是 `None`，执行器不编。
//   - 取消是能力不是承诺：`SqlGateway::cancel` 不受理时 `ExecBackend::cancel` 照实返回 false。

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use cell::CellValue;
use editor_model::channel::ExecChannel;
use editor_model::contract::exec::{
    BoundStatement, ChunkSink, ExecBackend, ExecHandle, ExecRequest, FetchDirective,
};
use editor_model::contract::{BoxFuture, ContractError};
use editor_model::result::{Envelope, ExecMeta, Outcome, SpillRef, TableData};
use editor_model::session::{BackendKind, ExecTarget};

use crate::sql::analysis::{AnalysisGateway, AnalysisRequest};

/// 一次查询的完整产出：表本体 + 表之外的两项伴随事实（C6e 审计徽标 / 写语句影响行数）
///
/// 为什么不塞进 `TableData`：`TableData` 是"结果内容"（列 / 行 / 截断），而审计留痕与影响行数
/// 是"这次执行"的属性（失败回执也可能有审计、没有表）；混在一起会让 `Outcome::Error` 路径
/// 无处携带它们。它们最终落在 `ExecMeta` 上，与 `sql` / `connection` / `channel` 同级。
#[derive(Debug, Clone, PartialEq)]
pub struct QueryOutcome {
    pub table: TableData,
    /// 写语句的真实影响行数（驱动没报就是 `None`，界面不编 0）
    pub affected_rows: Option<u32>,
    /// 审计徽标成品文案（引擎 `AuditMark::badge()`；`None` = 这次没写审计）
    pub audit: Option<String>,
    /// 这份结果**已经在本地表里**（`Some` = 端口按阈值落表了，`table.rows` 是空的）
    ///
    /// 由端口决定（它拿得到 Arrow 载荷、也算得出字节），编辑器只负责认领成
    /// `RowSource::Spill`；`None` = 老形态。
    pub spill: Option<SpillRef>,
}

impl From<TableData> for QueryOutcome {
    fn from(table: TableData) -> Self {
        Self {
            table,
            affected_rows: None,
            audit: None,
            spill: None,
        }
    }
}

/// 真正跑 SQL 的端口（宿主实现：app 适配 engine / 连接管理器）
///
/// 实现方负责：拿连接、发语句、把驱动结果翻成 `TableData`（含 `truncated` 标记）。
/// **不做门控**：写源库拦截在 `ConnectionExecutor` 里，端口只管执行。
pub trait SqlGateway: Send + Sync {
    /// 在 `conn_id` 上执行一段 SQL
    ///
    /// 失败原因（连接断开 / 驱动报错 / 语法错）一律包成 `ContractError`；
    /// `retryable = true` 只用于"重连一次可能就好"的瞬时错误。
    fn query(&self, conn_id: &str, sql: &str) -> Result<TableData, ContractError>;

    /// 与 [`Self::query`] 同一次执行，但把表之外的两项伴随事实一起带回（影响行数 / 审计徽标）。
    ///
    /// 默认退化为 `query`（两项都是 `None`）：只实现 `query` 的端口（测试替身、无审计后端）
    /// 照旧能用，不强迫每个实现方都关心审计。有这两项事实的端口覆写它即可。
    fn query_with_meta(&self, conn_id: &str, sql: &str) -> Result<QueryOutcome, ContractError> {
        self.query(conn_id, sql).map(QueryOutcome::from)
    }

    /// 带**取数指令**的一次执行（刀 1b：取下一段 / 取全部随请求走到端口）。
    ///
    /// 默认退化为 [`Self::query_with_meta`]（指令被忽略）：不支持分段取数的端口
    /// （测试替身 / 老实现）照旧能跑，但调用方要知道——退化端口不会真的跳行。
    /// 真端口覆写它：指令直通引擎（`SqlExecuteOptions::after_row` / `fetch_all`）。
    ///
    /// `owner` 是**这份结果的主人**（文档 id）：端口按字节阈值落表时要用它登记临时表，
    /// 关 tab / 换结果时按它清场。退化端口用不到（`let _ = owner`）。
    fn query_directed(
        &self,
        conn_id: &str,
        sql: &str,
        fetch: FetchDirective,
        owner: &str,
    ) -> Result<QueryOutcome, ContractError> {
        let _ = (fetch, owner);
        self.query_with_meta(conn_id, sql)
    }

    /// 带**schema 绑定**的一次执行（文档工具栏选的那一格随请求走到引擎）。
    ///
    /// 引擎在**同一连接**上、执行用户语句前应用方言映射（PG `SET search_path` /
    /// MySQL `USE` / DuckDB `USE`；SQLite 无此概念），`None` = 连接默认（从前绑过才恢复）。
    /// 为什么不是端口先自己发一条 `SET`：那条语句在只读环境会被环境策略拦下，
    /// 而"选 schema"与读写无关；引擎这条管道不进历史、不记缓存、也不受策略门控。
    ///
    /// 默认退化为 [`Self::query_directed`]（schema 被忽略）：端口没接这条通道时
    /// 未限定名仍落连接默认——调用方要知道，别把它当成"切了 schema"的证据。
    fn query_in_schema(
        &self,
        conn_id: &str,
        sql: &str,
        fetch: FetchDirective,
        owner: &str,
        schema: Option<&str>,
    ) -> Result<QueryOutcome, ContractError> {
        let _ = schema;
        self.query_directed(conn_id, sql, fetch, owner)
    }

    /// 在**已开的事务**（`begin` 成功之后）里执行一条**带参数**的语句（K8a：写回绑定）
    ///
    /// 为什么必须单独一条：写回的值不能拼进 SQL 文本。文本路径上有三处真实失真——
    /// 字符串 `"true"` 被写成布尔、字符串 `"123"` 与数字无法区分、MySQL 把 `\` 当转义符
    /// 吃掉字符。绑定的语义就是「值走值、语句走语句」，这也是 DBeaver 写回的口径
    /// （`ExecuteBatchImpl`: `prepareStatement` + `bindStatement`，值数组另走）。
    ///
    /// 落点收敛：`owner` 与 [`Self::begin`] 同一个会话键，语句必须在**同一个事务对象**上执行，
    /// 否则提交/回滚作用不到它——所以实现方不得在这里另开连接或复用共享连接。
    ///
    /// 默认是**不提供**：没有绑定通道的端口宁可拒绝，也不悄悄把值拼回文本（那等于假装成功）。
    fn execute_bound(
        &self,
        conn_id: &str,
        sql: &str,
        params: Vec<CellValue>,
        owner: &str,
    ) -> Result<QueryOutcome, ContractError> {
        let _ = (conn_id, sql, params, owner);
        Err(ContractError::new(
            "这个执行端口不支持参数绑定（值会丢），拒绝执行写回",
        ))
    }

    /// 尽力中断该连接上正在跑的语句（不受理返回 false，调用方照实显示"无法中断"）
    fn cancel(&self, conn_id: &str) -> bool {
        let _ = conn_id;
        false
    }

    /// 在 `conn_id` 上开一个事务（`ExecRequest::atomic` 的请求用，M7-2）
    ///
    /// `owner` 是**会话键**（写回时传文档 id；空串 = 无归属）。实现要按它决定事务开在
    /// 哪条连接上、记在谁名下：带归属 → 会话独占连接 + `s:<文档>`，否则 → 共享连接 + `c:<conn>`
    /// （K11c）。两边口径必须一致，否则"开了事务的语句"与"查事务的语句"会落在不同连接上。
    ///
    /// 默认是**不提供**：没有事务能力的端口宁可拒绝、也不假装"一批语句原子执行"。
    /// 拒绝原因会原样回到用户眼前（"写回无法保证失败回滚"），不会悄悄降级成逐条提交。
    fn begin(&self, conn_id: &str, owner: &str) -> Result<(), ContractError> {
        let _ = (conn_id, owner);
        Err(ContractError::new(
            "这个执行端口不提供事务，写回无法保证失败回滚",
        ))
    }

    /// 提交事务（默认空实现：只会在 `begin` 成功过之后被调用，不提供事务的端口走不到）
    fn commit(&self, conn_id: &str, owner: &str) -> Result<(), ContractError> {
        let _ = (conn_id, owner);
        Ok(())
    }

    /// 回滚事务（默认空实现，理由同上；尽力而为，失败原因由调用方拼进错误里）
    fn rollback(&self, conn_id: &str, owner: &str) -> Result<(), ContractError> {
        let _ = (conn_id, owner);
        Ok(())
    }
}

/// 通道切换句柄（宿主侧唯一可改通道的入口）
///
/// 为什么是 `Arc<Mutex<_>>` 而不是让宿主重建执行器：`ExecRuntime` 已经在跑，
/// 重建会把在飞的请求连同队列一起丢掉（`in_flight` / 队列 / 并行额都是 runtime 的状态）。
/// 通道是**执行语义**（写源库门控 / 结果徽标 / 历史短码），换它不该打断执行器，
/// 所以做成一个能被多处持有、运行期可写的开关；读取只取一次副本再判，锁窗口内不做 I/O。
#[derive(Debug, Clone)]
pub struct ChannelSwitch(Arc<Mutex<ExecChannel>>);

impl ChannelSwitch {
    pub fn new(channel: ExecChannel) -> Self {
        Self(Arc::new(Mutex::new(channel)))
    }

    pub fn get(&self) -> ExecChannel {
        // 中毒不致命：通道是个枚举副本，前一个持锁者 panic 也不该让执行器永久不可读
        self.0
            .lock()
            .map(|guard| *guard)
            .unwrap_or(ExecChannel::Source)
    }

    pub fn set(&self, channel: ExecChannel) {
        if let Ok(mut guard) = self.0.lock() {
            *guard = channel;
        }
    }
}

/// 连接后端（`BackendKind::Connection`）
pub struct ConnectionExecutor {
    gateway: Arc<dyn SqlGateway>,
    /// 分析通道的执行面（加速 / 联邦）：**没接上就是 `None`**，此时选那两档直接报错，
    /// 不回落源库档——回落会让"切了通道还在源库上跑"变成静默事实。
    analysis: Option<Arc<dyn AnalysisGateway>>,
    channel: ChannelSwitch,
    /// 在跑的请求：`handle` → 派发那一刻的连接与通道（取消时要靠它判"该不该打到源库"）
    in_flight: Mutex<BTreeMap<String, Flight>>,
}

/// 一条在飞请求的派发事实（取消时只认这份快照，不看当前通道）
#[derive(Debug, Clone)]
struct Flight {
    conn: String,
    channel: ExecChannel,
}

impl ConnectionExecutor {
    pub fn new(gateway: Arc<dyn SqlGateway>, channel: ExecChannel) -> Self {
        Self {
            gateway,
            analysis: None,
            channel: ChannelSwitch::new(channel),
            in_flight: Mutex::new(BTreeMap::new()),
        }
    }

    /// 接上分析通道执行面（宿主装配期一次；运行期不换——换执行面会把在飞的请求丢掉）
    pub fn with_analysis(mut self, analysis: Arc<dyn AnalysisGateway>) -> Self {
        self.analysis = Some(analysis);
        self
    }

    /// 分析通道是否接了（宿主自检 / 测试断言用）
    pub fn has_analysis(&self) -> bool {
        self.analysis.is_some()
    }

    /// 当前通道（切档由会话层决定，执行器只读）
    pub fn channel(&self) -> ExecChannel {
        self.channel.get()
    }

    /// 通道切换句柄（交给宿主；执行器内部不自己改）
    pub fn switch_handle(&self) -> ChannelSwitch {
        self.channel.clone()
    }

    /// 请求里的连接引用（非连接后端返回 `None`）
    pub fn connection_of(request: &ExecRequest) -> Option<&str> {
        match request.target() {
            ExecTarget::Connection(conn) => Some(conn.as_str()),
            _ => None,
        }
    }

    /// 执行前的本地校验（纯函数部分：目标不符 / 空代码）
    ///
    /// 单独暴露是为了让 UI 在按下运行前就能给出同一个原因，而不是等一次失败。
    /// **不做语句类型 / 通道写限制**：分析档里的本地 DDL/DML 合法，外部源只读由引擎
    /// 与驱动在执行时回答，编辑器不提前替引擎拒绝。
    /// **连接就绪不在这一层**：端口是 UI 线程对象（`Rc`），异步后端不再持它，
    /// 提交侧（`app::editor_adapter::run_all`）先判 `is_connected` 再入队。
    pub fn check(&self, request: &ExecRequest) -> Result<(), ContractError> {
        let _conn = Self::connection_of(request).ok_or_else(|| {
            ContractError::new("连接后端收到的不是连接目标")
        })?;
        if request.is_empty() {
            return Err(ContractError::new("没有可执行内容"));
        }
        Ok(())
    }

    fn flight_of(&self, handle: &ExecHandle) -> Option<Flight> {
        self.in_flight
            .lock()
            .ok()
            .and_then(|map| map.get(handle.key()).cloned())
    }

    /// `atomic` 请求的执行：`begin` → 整段执行 → 成功 `commit` / 失败 `rollback`
    ///
    /// 为什么要整段而不是逐条：写回提交是一批"要么全成、要么全不成"的语句
    /// （新增行 + 改格 + 删行），逐条隐式提交会让前半批留在库里、后半批报错。
    /// 回滚失败不吞原错——两个原因都写给用户，比只剩一句"出错了"有用。
    fn run_atomic(
        &self,
        conn: &str,
        code: &str,
        owner: &str,
        schema: Option<&str>,
        bound: &[BoundStatement],
    ) -> Result<QueryOutcome, ContractError> {
        self.gateway.begin(conn, owner)?;
        let executed = if bound.is_empty() {
            // 老路径（非写回 / 端口没给绑定语句）：整段文本走 `query_in_schema`，一字不差
            self.gateway
                .query_in_schema(conn, code, FetchDirective::default(), owner, schema)
        } else {
            self.run_bound(conn, owner, bound)
        };
        match executed {
            Ok(executed) => match self.gateway.commit(conn, owner) {
                Ok(()) => Ok(executed),
                Err(error) => {
                    // 引擎的提交失败会把句柄摘掉，回滚是尽力而为
                    let _ = self.gateway.rollback(conn, owner);
                    Err(ContractError::new(format!("提交失败，未写入：{error}")))
                }
            },
            Err(error) => {
                // 事务内语句超时 / 被用户取消时，引擎侧已经把事务随连接一起丢弃
                // （`TransactionBounded::TimedOut/Cancelled` 的止损）。这时再 rollback
                // 只会得到 `NotStarted`——那是"事务已经不在了"，不是"回滚失败"，
                // 拼进给用户的错误里只会自相矛盾（前一句刚说"事务已回滚"）。
                let rollback_failed = match self.gateway.rollback(conn, owner) {
                    Ok(()) => None,
                    Err(reason) => {
                        let text = reason.to_string();
                        (!text.contains("NotStarted")).then_some(text)
                    }
                };
                let detail = match rollback_failed {
                    Some(reason) => format!("{error}（回滚也失败：{reason}）"),
                    None => format!("{error}（已回滚，没有写入）"),
                };
                Err(ContractError::new(detail))
            }
        }
    }

    /// 逐条执行绑定语句（K8b-2），影响行数求和、表取最后一条
    ///
    /// 为什么逐条而不是拼成一段：绑定语句的 `?` 是按条计数的，拼起来参数会串位；驱动也
    /// 只保证单条 `query_with_params` 的语义。批的原子性由外面那层 `begin`/`commit` 保证。
    ///
    /// 事实记录：**没有「可取消的带参数查询」**——中断在这条分支退化为到点放弃等待
    /// （与 `run_plain` 的参数分支同一口径），失败一律返回给外层去回滚。
    fn run_bound(
        &self,
        conn: &str,
        owner: &str,
        bound: &[BoundStatement],
    ) -> Result<QueryOutcome, ContractError> {
        let mut affected_total: Option<u32> = None;
        let mut last: Option<QueryOutcome> = None;
        for statement in bound {
            let outcome = self.gateway.execute_bound(
                conn,
                &statement.sql,
                statement.params.clone(),
                owner,
            )?;
            if let Some(rows) = outcome.affected_rows {
                affected_total = Some(affected_total.unwrap_or(0).saturating_add(rows));
            }
            last = Some(outcome);
        }
        let mut outcome = last.ok_or_else(|| {
            // 走不到（调用方已判空），但别在空批上编一个"成功"
            ContractError::new("没有可执行的绑定语句")
        })?;
        // 逐条的影响行数按批报：单条回执的 `affected_rows` 是第一句的，要以累计为准
        outcome.affected_rows = affected_total;
        outcome.audit = None;
        outcome.spill = None;
        Ok(outcome)
    }

    fn forget(&self, handle: &ExecHandle) {
        if let Ok(mut map) = self.in_flight.lock() {
            map.remove(handle.key());
        }
    }
}

impl ExecBackend for ConnectionExecutor {
    fn kind(&self) -> BackendKind {
        BackendKind::Connection
    }

    fn available(&self) -> bool {
        // 没有目标就谈不上可用；目标由一个具体请求给出，UI 用 `check` 拿确切原因
        true
    }

    fn run<'a>(
        &'a self,
        request: ExecRequest,
        _sink: ChunkSink,
    ) -> BoxFuture<'a, Result<Envelope, ContractError>> {
        Box::pin(async move {
            // 门控与执行用同一个请求，保证"报的原因"和"拦的语句"是同一份判断
            let conn = Self::connection_of(&request)
                .ok_or_else(|| ContractError::new("连接后端收到的不是连接目标"))?
                .to_string();
            self.check(&request)?;

            let handle = ExecHandle::from(&request);
            // 通道决定**执行面**（刀 4）：源库档走驱动端口；加速 / 联邦走分析会话端口。
            // `atomic`（事务 / 网格写回）只由源库网格写回发起；手写 SQL 不做类型拦截，
            // 分析档的 DDL/DML 同样进分析端口，由引擎回答能不能写。
            // 派发前取一次副本：登记与执行用同一个值，用户中途改下拉也不影响这一条。
            // 请求自带通道（结果区按条目重查）时以请求为准：那条 SQL 的口径不随下拉改口。
            let channel = request.channel().unwrap_or_else(|| self.channel());
            if let Ok(mut map) = self.in_flight.lock() {
                map.insert(
                    handle.key().to_string(),
                    Flight {
                        conn: conn.clone(),
                        channel,
                    },
                );
            }

            let started = Instant::now();
            let result = if channel != ExecChannel::Source {
                match self.analysis.as_ref() {
                    Some(analysis) => analysis.run(AnalysisRequest {
                        channel,
                        connection: &conn,
                        owner: request.document().as_str(),
                        sql: request.code(),
                        fetch: request.fetch(),
                    }),
                    None => Err(ContractError::new(format!(
                        "{}通道还没接上（宿主没有装配分析通道执行面）：请先回到源库档",
                        channel.label()
                    ))),
                }
            } else if request.atomic() {
                self.run_atomic(
                    &conn,
                    request.code(),
                    request.document().as_str(),
                    request.schema(),
                    request.bound(),
                )
            } else {
                // 取数指令随请求走（刀 1b）：普通一页的请求指令是缺省值，行为不变。
                // `owner` 也随请求走：端口要按结果主人登记落表（K5），关 tab 才能按它清场。
                // schema 同理（T2c-1）：文档选的那一格随请求交端口，由引擎在同一连接上应用。
                self.gateway.query_in_schema(
                    &conn,
                    request.code(),
                    request.fetch(),
                    request.document().as_str(),
                    request.schema(),
                )
            };
            let elapsed_ms = u64::try_from(started.elapsed().as_millis()).ok();
            self.forget(&handle);

            let (outcome, affected_rows, audit, spill) = match result {
                Ok(executed) => {
                    let QueryOutcome {
                        table,
                        affected_rows,
                        audit,
                        spill,
                    } = executed;
                    if table.column_count() == 0 {
                        // 写 / DDL 没有结果列：不造一张空网格（对齐 DBeaver 的统计口径），
                        // 只回一条消息；影响行数驱动没报就是 None，不编 0。
                        let text = match affected_rows {
                            Some(rows) => format!("执行成功，影响 {rows} 行"),
                            None => "执行成功".to_string(),
                        };
                        (Outcome::Message(text), affected_rows, audit, spill)
                    } else {
                        (Outcome::Table(table), affected_rows, audit, spill)
                    }
                }
                Err(error) => {
                    let message = error.message().to_string();
                    // 用户主动取消（PG 57014 服务端取消文案 / 客户端“放弃等待”常量等）
                    // 归为 `Outcome::Cancelled`，复用既有“取消不是失败”链路：不进泵的
                    // failures、不弹全局红条，单元输出 / 格账只画中性“已取消”卡。
                    // 判定集中在 shared，覆盖各库取消文案；其余错误照旧是 `Error`。
                    let outcome = if shared::error::is_user_cancellation_reason(&message) {
                        Outcome::Cancelled
                    } else {
                        Outcome::Error(message)
                    };
                    (outcome, None, None, None)
                }
            };
            // 伴随信息随信封一起回去：结果区标签的 SQL / 连接 / 通道 / 落位都从这里读；
            // 影响行数与审计徽标由端口随表带回（C6e），失败回执两项都是 `None`——
            // 失败的语句没写审计，也不该顶着上一份的「已记入审计」。
            let has_more = matches!(&outcome, Outcome::Table(table) if table.truncated());
            let meta = ExecMeta {
                sql: request.code().to_string(),
                connection: Some(conn.clone()),
                // 用派发那一刻的通道副本：跑的中途用户改了下拉，信封也不该改口
                channel,
                placement: request.placement(),
                affected_rows,
                audit,
                has_more,
                spill,
            };
            Ok(Envelope::new(
                request.document().as_str(),
                request.handle(),
                elapsed_ms,
                outcome,
            )
            .with_meta(meta))
        })
    }

    fn cancel(&self, handle: &ExecHandle) -> bool {
        // 分析档（加速 / 联邦）的语句跑在 DuckDB 的临时会话里，不在源库连接上：
        // 拿 `gateway.cancel(conn)` 去打，会误伤同一条连接上别的窗口正在跑的查询。
        // 引擎侧的 `SessionHandle` 没有取消入口（`interrupt` 在实例上，不在句柄上），
        // 所以这里如实说"中断不受理"，由用户在 DuckDB 那边等它跑完或重启会话。
        // 判的是**派发那一刻**的通道：跑的中途用户改了下拉，也不该把取消打到源库上。
        match self.flight_of(handle) {
            Some(flight) if flight.channel != ExecChannel::Source => false,
            Some(flight) => self.gateway.cancel(&flight.conn),
            // 不在跑（已结束 / 还没派发）：没有可取消的东西
            None => false,
        }
    }
}
