// 责任: Connection 后端的数据面——把 `ExecRequest` 变成一次真实查询并装成 `Envelope`。
//
// 边界：
//   - 本文件**不碰驱动**：SQL 真正怎么发、结果怎么翻译成 `TableData` 由宿主注入的
//     `SqlGateway` 实现（app 侧接线 engine / database），services 只负责门控、计时与装信封。
//   - 通道闸在这里**只调一次** `channel::statement_allowed`：写源库的拒绝原因与菜单共用同一份文案，
//     执行器不另写一套拒绝话术。
//   - 结果形态只有表格：连接后端的产品形态就是结果集；流 / 富输出属于进程与内核。
//   - 表之外的两项执行事实（写语句影响行数 / 审计徽标，C6e）由端口随表带回（`query_with_meta`），
//     落在 `ExecMeta` 上而不是 `TableData` 里；端口不给就是 `None`，执行器不编。
//   - 取消是能力不是承诺：`SqlGateway::cancel` 不受理时 `ExecBackend::cancel` 照实返回 false。

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use editor_model::channel::ExecChannel;
use editor_model::contract::exec::{
    ChunkSink, ExecBackend, ExecHandle, ExecRequest, FetchDirective,
};
use editor_model::contract::{BoxFuture, ContractError};
use editor_model::result::{Envelope, ExecMeta, Outcome, TableData};
use editor_model::session::{BackendKind, ExecTarget};

use crate::sql::channel::statement_allowed;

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
}

impl From<TableData> for QueryOutcome {
    fn from(table: TableData) -> Self {
        Self {
            table,
            affected_rows: None,
            audit: None,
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
    fn query_directed(
        &self,
        conn_id: &str,
        sql: &str,
        fetch: FetchDirective,
    ) -> Result<QueryOutcome, ContractError> {
        let _ = fetch;
        self.query_with_meta(conn_id, sql)
    }

    /// 尽力中断该连接上正在跑的语句（不受理返回 false，调用方照实显示"无法中断"）
    fn cancel(&self, conn_id: &str) -> bool {
        let _ = conn_id;
        false
    }

    /// 在 `conn_id` 上开一个事务（`ExecRequest::atomic` 的请求用，M7-2）
    ///
    /// 默认是**不提供**：没有事务能力的端口宁可拒绝、也不假装"一批语句原子执行"。
    /// 拒绝原因会原样回到用户眼前（"写回无法保证失败回滚"），不会悄悄降级成逐条提交。
    fn begin(&self, conn_id: &str) -> Result<(), ContractError> {
        let _ = conn_id;
        Err(ContractError::new(
            "这个执行端口不提供事务，写回无法保证失败回滚",
        ))
    }

    /// 提交事务（默认空实现：只会在 `begin` 成功过之后被调用，不提供事务的端口走不到）
    fn commit(&self, conn_id: &str) -> Result<(), ContractError> {
        let _ = conn_id;
        Ok(())
    }

    /// 回滚事务（默认空实现，理由同上；尽力而为，失败原因由调用方拼进错误里）
    fn rollback(&self, conn_id: &str) -> Result<(), ContractError> {
        let _ = conn_id;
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
    channel: ChannelSwitch,
    /// 在跑的请求：`handle` → `conn_id`（取消时要靠它找回到哪条连接上）
    in_flight: Mutex<BTreeMap<String, String>>,
}

impl ConnectionExecutor {
    pub fn new(gateway: Arc<dyn SqlGateway>, channel: ExecChannel) -> Self {
        Self {
            gateway,
            channel: ChannelSwitch::new(channel),
            in_flight: Mutex::new(BTreeMap::new()),
        }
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

    /// 执行前的门控（纯函数部分：空代码 / 目标不符 / 写源库）
    ///
    /// 单独暴露是为了让 UI 在按下运行前就能给出同一个原因，而不是等一次失败。
    /// **连接就绪不在这一层**：端口是 UI 线程对象（`Rc`），异步后端不再持它，
    /// 提交侧（`app::editor_adapter::run_all`）先判 `is_connected` 再入队。
    pub fn check(&self, request: &ExecRequest) -> Result<(), ContractError> {
        let _conn = Self::connection_of(request).ok_or_else(|| {
            ContractError::new("连接后端收到的不是连接目标")
        })?;
        if request.is_empty() {
            return Err(ContractError::new("没有可执行内容"));
        }
        statement_allowed(self.channel(), request.code())
            .map_err(ContractError::new)
    }

    fn conn_of(&self, handle: &ExecHandle) -> Option<String> {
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
    fn run_atomic(&self, conn: &str, code: &str) -> Result<QueryOutcome, ContractError> {
        self.gateway.begin(conn)?;
        match self.gateway.query_with_meta(conn, code) {
            Ok(executed) => match self.gateway.commit(conn) {
                Ok(()) => Ok(executed),
                Err(error) => {
                    // 引擎的提交失败会把句柄摘掉，回滚是尽力而为
                    let _ = self.gateway.rollback(conn);
                    Err(ContractError::new(format!("提交失败，未写入：{error}")))
                }
            },
            Err(error) => {
                let rollback_failed = self
                    .gateway
                    .rollback(conn)
                    .err()
                    .map(|reason| reason.to_string());
                let detail = match rollback_failed {
                    Some(reason) => format!("{error}（回滚也失败：{reason}）"),
                    None => format!("{error}（已回滚，没有写入）"),
                };
                Err(ContractError::new(detail))
            }
        }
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
            if let Ok(mut map) = self.in_flight.lock() {
                map.insert(handle.key().to_string(), conn.clone());
            }

            let started = Instant::now();
            let result = if request.atomic() {
                self.run_atomic(&conn, request.code())
            } else {
                // 取数指令随请求走（刀 1b）：普通一页的请求指令是缺省值，行为不变
                self.gateway
                    .query_directed(&conn, request.code(), request.fetch())
            };
            let elapsed_ms = u64::try_from(started.elapsed().as_millis()).ok();
            self.forget(&handle);

            let (outcome, affected_rows, audit) = match result {
                Ok(executed) => {
                    let QueryOutcome { table, affected_rows, audit } = executed;
                    (Outcome::Table(table), affected_rows, audit)
                }
                Err(error) => (Outcome::Error(error.message().to_string()), None, None),
            };
            // 伴随信息随信封一起回去：结果区标签的 SQL / 连接 / 通道 / 落位都从这里读；
            // 影响行数与审计徽标由端口随表带回（C6e），失败回执两项都是 `None`——
            // 失败的语句没写审计，也不该顶着上一份的「已记入审计」。
            let has_more = matches!(&outcome, Outcome::Table(table) if table.truncated());
            let meta = ExecMeta {
                sql: request.code().to_string(),
                connection: Some(conn.clone()),
                channel: self.channel(),
                placement: request.placement(),
                affected_rows,
                audit,
                has_more,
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
        match self.conn_of(handle) {
            Some(conn) => self.gateway.cancel(&conn),
            // 不在跑（已结束 / 还没派发）：没有可取消的东西
            None => false,
        }
    }
}
