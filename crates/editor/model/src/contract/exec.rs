// 责任: 执行契约——一次"把代码跑成结果"的请求、计划、句柄、事件、后端与编排门面（不实现任何驱动）。
//
// 分层：
// - `ExecBackend`：**一条路径怎么跑**。三种实现（连接 / 内核 / 进程）各一个，互不认识；
// - `ExecService`：**谁来排队、谁交事件**（runtime 实现；ui 只问它要 `ExecEvent`）；
// - `ExecRequest` / `ExecPlan` / `ExecHandle` / `ExecEvent`：跨层唯一的数据形状。
//
// 硬口径：
// - 请求里带 `document` + `handle`：同一文档可以并发多条（笔记本连跑），结果靠 handle 认领，
//   **不靠"最后一条结果"**这种隐式约定。
// - 后端只产出 `Envelope`；途中的增量输出走 `run` 的 `sink` 参数（编排层再翻成事件）；
//   **不写盘、不改 UI 状态**。
// - 取消是能力而不是承诺：`cancel` 返回"是否真的受理"，没受理时调用方照实显示"无法中断"。
// - "没有执行器"由 `ExecTarget` 的缺席表达，不是第五种 backend。

use crate::channel::ExecChannel;
use crate::contract::{BoxFuture, ContractError};
use crate::ids::{DocumentId, LangId};
use crate::result::{Envelope, Placement, StreamChunk};
use crate::session::{BackendKind, ExecTarget};

/// 一条**已绑定**的语句（K8b：写回的值走参数，不拼进文本）
///
/// 定义在 `cell`（值模型的唯一定义处）：生成方（结果面板）与执行方（本契约）分属两个
/// crate 且不能互相依赖，`cell` 是两侧唯一共同的依赖。这里 re-export，执行方只见一个名字。
///
/// 语义见 [`cell::BoundStatement`]：`sql` 是 `?` 占位符模板，`params` 与它同序；
/// 方言翻译（PG `$n`）与 PG 的 `?::text::<type>` cast 都在生成 / 驱动两侧处理。
pub use cell::BoundStatement;

/// 取数指令（刀 1b）：一次执行「取多少」的口径，从结果区请求一路带到 SQL 端口
///
/// 两档语义与引擎 `SqlExecuteOptions` 的两字段一一对应（那边是注释权威，这里只装意图）：
/// - `after_row = Some(n)`：**续取**——跳过前 n 行再取一页（n = 已加载行数）；
/// - `all = true`：**取全部**——从头一直取到驱动报到底（`after_row` 随之作废，见引擎口径）。
///
/// 为什么是两个独立字段而不是一个枚举：`all` 的决定权在**用户**（确认浮层点了「继续」），
/// `after_row` 的决定权在**已加载行数**（面板事实）；两者来源不同、恰好互斥，引擎侧
/// 同置时按「取全部」优先，不替调用方猜。缺省（`None` + `false`）= 普通首屏一页。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FetchDirective {
    /// 从已加载行之后继续（`Some(0)` 与 `None` 等价：首屏没有「跳过 0 行」这回事）
    pub after_row: Option<usize>,
    /// 直接取全部（没有内存上界，代价如实说，见引擎 `SqlExecuteOptions::fetch_all`）
    pub all: bool,
}

impl FetchDirective {
    /// 续取：从已加载 `loaded` 行之后取下一页
    pub fn page_after(loaded: usize) -> Self {
        Self {
            after_row: Some(loaded),
            all: false,
        }
    }

    /// 取全部：从头一直到底
    pub fn everything() -> Self {
        Self {
            after_row: None,
            all: true,
        }
    }
}

/// 一次执行请求
#[derive(Debug, Clone, PartialEq)]
pub struct ExecRequest {
    document: DocumentId,
    handle: String,
    target: ExecTarget,
    lang: LangId,
    code: String,
    /// 这份结论要落进结果区的哪一档（随请求走：执行器不得自己猜"替换还是新开"）
    placement: Placement,
    /// 整段代码要当一个事务跑（M7-2 写回提交：批内任一语句失败就整体回滚）
    ///
    /// 缺省 `false`：普通查询与脚本照旧逐条执行、不额外开事务。只有写回这类
    /// "一批要么全成、要么全不成"的请求才置真。
    atomic: bool,
    /// 取数指令（刀 1b：取下一段 / 取全部随请求走；缺省 = 普通一页）
    fetch: FetchDirective,
    /// 这次执行要落在哪个 schema（`None` = 用连接默认）
    ///
    /// 随请求走到端口、由引擎在同一连接上、执行用户语句前应用方言映射
    /// （PG `SET search_path` / MySQL `USE` / DuckDB `USE`；SQLite 无此概念）。
    /// 为什么不放在端口外先发一条 `SET`：会话语句在**只读环境**会被环境策略拦下，
    /// 而选 schema 本身与读写无关；引擎这条管道不进历史、不记缓存、不受策略影响。
    schema: Option<String>,
    /// 写回提交的**绑定语句**（K8b-2）：非空 = 逐条按模板执行 + 值走参数，`code` 只作
    /// 历史 / 回显；空 = 老路径（整段文本进 `query_in_schema`，一字不差）
    bound: Vec<BoundStatement>,
    /// 这次执行落在哪一档（`None` = 跟编辑器当前通道走）
    ///
    /// 结果区重查必须按**条目记的通道**跑：用户在加速档跑出的结果，切回源库档后点排序，
    /// 那条 SQL 仍是加速档口径（带 catalog 别名 / `memory.rds_tmp`），回源库直连必错。
    channel: Option<ExecChannel>,
}

impl ExecRequest {
    pub fn new(
        document: DocumentId,
        handle: impl Into<String>,
        target: ExecTarget,
        lang: LangId,
        code: impl Into<String>,
    ) -> Self {
        Self {
            document,
            handle: handle.into(),
            target,
            lang,
            code: code.into(),
            // 缺省仍是 Replace：直接调 `new` 的调用方（测试 / 取段的单次重查）口径不变
            placement: Placement::Replace,
            atomic: false,
            fetch: FetchDirective::default(),
            schema: None,
            bound: Vec::new(),
            channel: None,
        }
    }

    /// 带上 schema 绑定（文档工具栏选的那一格；`None` = 连接默认）
    pub fn with_schema(mut self, schema: Option<String>) -> Self {
        self.schema = schema.filter(|name| !name.trim().is_empty());
        self
    }

    /// 这次执行要落在哪个 schema（`None` = 连接默认）
    pub fn schema(&self) -> Option<&str> {
        self.schema.as_deref()
    }

    /// 落位（`Replace` = 复用当前活动份，普通运行默认；`NewSet` = 新开一份；
    /// `Append` = 接在选中那份后面；详见 [`crate::result::Placement`]）
    pub fn with_placement(mut self, placement: Placement) -> Self {
        self.placement = placement;
        self
    }

    pub fn placement(&self) -> Placement {
        self.placement
    }

    /// 整段代码当一个事务跑（见字段注释；只有写回提交这么要求）
    pub fn with_atomic(mut self, atomic: bool) -> Self {
        self.atomic = atomic;
        self
    }

    pub fn atomic(&self) -> bool {
        self.atomic
    }

    /// 取数指令（刀 1b）：取下一段 / 取全部的意图随请求走，执行器不猜
    pub fn with_fetch(mut self, fetch: FetchDirective) -> Self {
        self.fetch = fetch;
        self
    }

    pub fn fetch(&self) -> FetchDirective {
        self.fetch
    }

    /// 指定这次执行的通道（`None` = 跟编辑器当前通道走）
    ///
    /// 只给**结果区重查**这类"跑的是旧结果那条 SQL"的请求用：通道是那条 SQL 的口径，
    /// 不该被用户事后拨动的下拉改口。
    pub fn with_channel(mut self, channel: Option<ExecChannel>) -> Self {
        self.channel = channel;
        self
    }

    /// 请求自己指定的通道（`None` = 由执行器按当前通道决定）
    pub fn channel(&self) -> Option<ExecChannel> {
        self.channel
    }

    /// 带上**绑定语句**（K8b-2：写回提交的模板 + 值）
    ///
    /// 为什么值不能进 `code`：文本路径上 `"true"` 会被当布尔、`"123"` 与数字无法区分、
    /// MySQL 把 `\` 当转义符吃掉字符。绑定语句与 `code` 是两条并行通道：`code` 给人看，
    /// `bound` 给驱动执行。
    pub fn with_bound(mut self, statements: Vec<BoundStatement>) -> Self {
        self.bound = statements;
        self
    }

    /// 这批执行要逐条走的绑定语句（空 = 走 `code` 的老路径）
    pub fn bound(&self) -> &[BoundStatement] {
        &self.bound
    }

    pub fn document(&self) -> &DocumentId {
        &self.document
    }

    /// 认领键：ui 收到 `ExecEvent` 时按它找回到自己那一格 / 那条状态
    pub fn handle(&self) -> &str {
        &self.handle
    }

    pub fn target(&self) -> &ExecTarget {
        &self.target
    }

    /// 代码语言：决定方言与"这是不是一段脚本"，**不看面板模式标签**
    pub fn lang(&self) -> LangId {
        self.lang
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn backend(&self) -> BackendKind {
        self.target.backend()
    }

    /// 只有空白：不派发（调用方据此直接提示"没有可执行内容"，不必进队列）
    pub fn is_empty(&self) -> bool {
        self.code.trim().is_empty()
    }
}

/// 提交后的派发计划（ui 用它在状态栏说"排队中 #2"）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecPlan {
    backend: BackendKind,
    queued_ahead: usize,
}

impl ExecPlan {
    pub fn new(backend: BackendKind, queued_ahead: usize) -> Self {
        Self {
            backend,
            queued_ahead,
        }
    }

    pub fn backend(&self) -> BackendKind {
        self.backend
    }

    pub fn queued_ahead(&self) -> usize {
        self.queued_ahead
    }

    /// 立刻会跑（前面没人）
    pub fn is_immediate(&self) -> bool {
        self.queued_ahead == 0
    }
}

/// 一次执行的句柄（取消与认领都用它）
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExecHandle {
    document: DocumentId,
    handle: String,
}

impl ExecHandle {
    pub fn new(document: DocumentId, handle: impl Into<String>) -> Self {
        Self {
            document,
            handle: handle.into(),
        }
    }

    pub fn document(&self) -> &DocumentId {
        &self.document
    }

    pub fn key(&self) -> &str {
        &self.handle
    }
}

impl From<&ExecRequest> for ExecHandle {
    fn from(request: &ExecRequest) -> Self {
        Self::new(request.document().clone(), request.handle())
    }
}

/// 执行过程中的事件（按时间顺序，由 `drain` 交出）
#[derive(Debug, Clone, PartialEq)]
pub enum ExecEvent {
    /// 受理并开始跑（排队结束时发一次）
    Started {
        document: DocumentId,
        handle: String,
    },
    /// 边跑边出的一段输出（进程 / 内核）；表格类后端可以完全不发
    Chunk {
        document: DocumentId,
        handle: String,
        chunk: StreamChunk,
    },
    /// 结束：成功 / 失败 / 取消**都走这一条**（形态已由 `Envelope` 区分）
    Finished { envelope: Envelope },
}

impl ExecEvent {
    pub fn document(&self) -> &DocumentId {
        match self {
            Self::Started { document, .. } | Self::Chunk { document, .. } => document,
            Self::Finished { envelope } => envelope.document(),
        }
    }

    pub fn handle(&self) -> &str {
        match self {
            Self::Started { handle, .. } | Self::Chunk { handle, .. } => handle,
            Self::Finished { envelope } => envelope.handle(),
        }
    }

    /// 终态：只有它带结果
    pub fn envelope(&self) -> Option<&Envelope> {
        match self {
            Self::Finished { envelope } => Some(envelope),
            _ => None,
        }
    }
}

/// 途中输出的出口：后端每产出一段就调一次；由编排层提供，翻译成 `ExecEvent::Chunk`
///
/// 为什么是 `Arc` 而不是借用：真实后端（进程读管道 / 内核收 ZMQ）的收流工作会跑在自己起的
/// 线程或 task 里，比 `run` 的 future 活得久；借用会让它们无法 spawn，只能读完再一次性交。
/// 后端也可以不调——表格类后端一次性交 `Envelope`，完全不产生块。
pub type ChunkSink = std::sync::Arc<dyn Fn(StreamChunk) + Send + Sync>;

/// 一条执行路径（连接 / 内核 / 进程）
///
/// 实现方：`services`（连接与进程）与 `runtime`（内核转发）。
/// `run` 交出 `Envelope`——"跑了多久 + 得到什么"一次带走，调用方不必自己掐表。
pub trait ExecBackend: Send + Sync {
    fn kind(&self) -> BackendKind;

    /// 现在能不能跑（连接断了 / 解释器没装 → false；工具栏据此置灰并给出原因）
    fn available(&self) -> bool;

    fn run<'a>(
        &'a self,
        request: ExecRequest,
        sink: ChunkSink,
    ) -> BoxFuture<'a, Result<Envelope, ContractError>>;

    /// 请求中断：返回"是否受理"（不受理就是真的停不下来，调用方照实说）
    fn cancel(&self, handle: &ExecHandle) -> bool {
        let _ = handle;
        false
    }
}

/// 编排门面（runtime 实现）：ui 只跟它打交道
pub trait ExecService: Send + Sync {
    /// 提交；空代码不派发（返回 `Err`，由调用方提示）
    fn submit(&self, request: ExecRequest) -> Result<ExecPlan, ContractError>;

    /// 取消一条（未受理返回 false）
    fn cancel(&self, handle: &ExecHandle) -> bool;

    /// 取出自上次调用以来累积的事件（只交出新事件，不清历史）
    fn drain(&self) -> Vec<ExecEvent>;

    /// 有活没干完（状态栏"执行中"的唯一判据）
    fn is_busy(&self) -> bool;
}
