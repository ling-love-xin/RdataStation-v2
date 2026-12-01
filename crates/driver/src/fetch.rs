//! 取数能力声明与取数策略（B1：**只声明，不实现**）。
//!
//! 契约：[`docs/architecture/editor/fetch-contract.md`]（§3 类型定义 / §3.4 四正交事实）。
//!
//! ## 为什么不是一组 bool
//!
//! 过去的 `DataSourceMeta.supports_streaming` 是个 bool，同一位上压了两种不同的问题：
//! 「这个客户端库**具备**流式接口」和「我们**实现**了流式交付」。前者四个驱动里三个为真，
//! 后者四个全为假——于是能力矩阵把「没做」显示成「支持」。本模块把取数能力拆成
//! **三个正交组**（上限 / 传输 / 控制），每组各自回答一个问题，且**同名不同义就此消失**：
//!
//! | 组 | 回答的问题 | 关键取值 |
//! | --- | --- | --- |
//! | [`LimitImpl`] | 上限在**哪一层**生效 | 服务端真上限 / 客户端停 / 没有 / 未探测 |
//! | [`Transport`] | 数据**怎么**回到我们手里 | 真流式 / 批量参数 |
//! | [`Control`] | 能否**中途干预** | 协议取消 / 连接级 kill / 不能 |
//!
//! ## 落地进度（写清楚，避免下一刀误读）
//!
//! - 本模块 = **声明与类型**（三组正交能力 + 计划/交付/事实）。
//! - 驱动侧通道已落：`Database::execute_paged` 默认实现 + 四库覆写，各有 `*_paged_fetch` 集成套件。
//! - 消费侧已接线：`engine/services/fetch_exec.rs` 逐页消费（首屏 500 / 页 500，
//!   `cap = None` 表示「直接取全部」），`SqlExecuteResult.applied` 把事实带回产品路径；
//!   `fetch` 能力键因此已是 `Ready`（见 `capability.rs`）。
//! - `streaming` 四库全 `false`（实测）；`server_cursor` 只有 `postgres_native` 为
//!   `true`（`WITH HOLD` 游标 + 单连接，见 [`CursorSession`]），另三个没有游标概念。
//! - 值必须绑**驱动所用客户端库版本**：换库/升版会变行为（DBeaver 世界同样如此），
//!   不绑版本的能力声明一年后就是谣言。

use std::num::NonZeroU32;

use arrow::record_batch::RecordBatch;
use shared::error::CoreError;
use shared::models::Value;

use crate::capability::Acceptance;

/// 上限在**哪一层**生效。不是 bool：`ServerSide` 与 `ClientSideStop` 的服务端代价差一个数量级。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitImpl {
    /// 真服务端上限：驱动把它变成方言子句或协议参数（服务端只算/只扫这么多）。
    ServerSide,
    /// 只在客户端读到 n 行就停：服务端可能已算完、已扫全表（首屏体验够，代价不省）。
    ClientSideStop,
    /// 没有上限参数（只能全取，或由上层改写 SQL —— 改写不算驱动能力）。
    None,
    /// 未探测（第三方 / 新插件）：界面必须显示「无法判定」，不得当成 `None` 或 `ServerSide`。
    Unknown,
}

/// 能怎么中断一条正在跑的语句。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelMode {
    /// 协议级取消（PG `CancelRequest`）：服务端收到并停止，连接本身不受影响。
    Protocol,
    /// 连接级干预：另开连接 `KILL QUERY`（MySQL）或连接句柄中断（SQLite/DuckDB `interrupt`）。
    /// 语义比 `Protocol` 弱——`interrupt` 不会让服务端事务回滚，只是让当前语句提前失败。
    ConnKill,
    /// 不能中断。
    None,
}

/// 数据**怎么**回到我们手里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transport {
    /// 真流式（边取边交付，不是整包缓冲后一次返回）。
    pub streaming: bool,
    /// 客户端库有的批量参数（如 `fetch_size`）；`None` = 没有该参数。
    pub batch_rows: Option<NonZeroU32>,
    /// 该批量参数是否影响**服务端**行为（true = 服务端按批取；false = 只是客户端缓冲粒度）。
    pub batch_param: bool,
}

impl Transport {
    /// 一次取完（当前四个内置驱动的真实形态）。
    pub const fn buffered() -> Self {
        Self {
            streaming: false,
            batch_rows: None,
            batch_param: false,
        }
    }
}

/// 能否在取数过程中干预。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Control {
    pub cancel: CancelMode,
    /// 能否持服务端游标 / portal（续取与「offset 无状态续取」不是一回事：
    /// 有游标才能保证续取看到同一快照）。
    pub server_cursor: bool,
}

/// 一个驱动的取数能力（三组正交）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchCaps {
    pub limit: LimitImpl,
    pub transport: Transport,
    pub control: Control,
}

/// 能力声明条目：能力值**必须**绑驱动版本（升级会变行为）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilityEntry {
    /// 驱动 id（与 `DriverDescriptor::id` 同一字符串）。
    pub driver_id: &'static str,
    /// 驱动所用客户端库 + 版本（`"mysql_async 0.37.1"`）。
    /// 写库版本而不是驱动 id 的版本号：行为的分叉来自客户端库。
    pub driver_version: &'static str,
    pub caps: FetchCaps,
    /// 真机验收状态（D10：未真机验收不算可用）。
    pub acceptance: Acceptance,
}

/// 内核四个驱动（C7：内置不再增加，其余驱动一律从插件进入）的取数能力表。
///
/// 每个值都能回到代码：
/// - `limit`：
///   - `postgres_native` = `ServerSide` —— B5b 用 `bind` + `query_portal(max_rows)`，
///     服务端在 `max_rows` 处挂起（`PortalSuspended`），真省扫描；
///   - `sqlite` = `ClientSideStop` —— B5a 读到 n+1 行就 drop `Rows`。SQLite 的引擎
///     与本进程同体，停 `step` 事实上也就停了计算；但触发点在客户端，所以按
///     「谁决定停」报 `ClientSideStop`，不夸成 `ServerSide`；
///   - `mysql_native` = `ClientSideStop` —— B5c 用 `query_iter` 逐行读到 n+1 行就停。
///     **只省解码与内存**：`QueryResult` 没有 `Drop` impl，连接归还池时
///     `Conn::drop_result()` 会把剩余 socket 数据读完丢弃，服务端该发多少还发多少。
///     所以它的 `scanned_hint` 永远是 `None`（拿不到就不编）。
///   - `duckdb` = `ClientSideStop` —— B5d 用 `stmt.query` 的 `Rows` 逐行读到 n+1 行
///     就 drop。与 SQLite 同构（进程内引擎），`scanned_hint` 报实读行数。
/// - `transport: buffered()` —— 四个实现仍是「取回一批再转 `RecordBatch`」：
///   `query_portal` 返回 `Vec<Row>`、`query_iter` 的逐行是驱动内部的，都不是
///   「边取边交付」的流式接口。
/// - `cancel` —— A3 实测：PG `handle.cancel_query`（协议）；其余三个是连接级
///   （MySQL `KILL QUERY` 另开连接、SQLite `InterruptHandle::interrupt`、
///   DuckDB `InterruptHandle::interrupt`）。
/// - `server_cursor: false` —— PG 的 `Portal` 只在创建它的事务内有效
///   （`tokio-postgres` `portal.rs:29`），跨 `execute_paged` 调用无法复用；
///   其余三个没有游标概念。
pub static FETCH_CAPABILITY_TABLE: [CapabilityEntry; 4] = [
    CapabilityEntry {
        driver_id: "mysql_native",
        driver_version: "mysql_async 0.37.1",
        caps: FetchCaps {
            limit: LimitImpl::ClientSideStop,
            transport: Transport::buffered(),
            control: Control {
                cancel: CancelMode::ConnKill,
                server_cursor: false,
            },
        },
        acceptance: Acceptance::verified("mysql_paged_fetch 6 条（33306 真机；scanned 无值）"),
    },
    CapabilityEntry {
        driver_id: "postgres_native",
        driver_version: "tokio-postgres 0.7.18",
        caps: FetchCaps {
            limit: LimitImpl::ServerSide,
            transport: Transport::buffered(),
            control: Control {
                cancel: CancelMode::Protocol,
                // `DECLARE … CURSOR WITH HOLD FOR` + 单连接：游标跨事务存活。
                server_cursor: true,
            },
        },
        acceptance: Acceptance::verified(
            "pg_paged_fetch 7 条（真机，scanned=501）+ pg_cursor_session 3 条（真机）",
        ),
    },
    CapabilityEntry {
        driver_id: "sqlite",
        driver_version: "rusqlite 0.40",
        caps: FetchCaps {
            limit: LimitImpl::ClientSideStop,
            transport: Transport::buffered(),
            control: Control {
                cancel: CancelMode::ConnKill,
                server_cursor: false,
            },
        },
        acceptance: Acceptance::verified("sqlite_paged_fetch 5 条（内存库）"),
    },
    CapabilityEntry {
        driver_id: "duckdb",
        driver_version: "duckdb-rs 1.2.0",
        caps: FetchCaps {
            limit: LimitImpl::ClientSideStop,
            transport: Transport::buffered(),
            control: Control {
                cancel: CancelMode::ConnKill,
                server_cursor: false,
            },
        },
        acceptance: Acceptance::verified("duckdb_paged_fetch 6 条（内存库；scanned=501）"),
    },
];

/// 按驱动 id 取声明；未收录（插件驱动 / 拼错的 id）返回 `None`，调用方必须走
/// `LimitImpl::Unknown` 与「无法判定」文案，不得猜成 `None`。
pub fn caps_for(driver_id: &str) -> Option<&'static CapabilityEntry> {
    FETCH_CAPABILITY_TABLE
        .iter()
        .find(|entry| entry.driver_id == driver_id)
}

/// 驱动**声明**的上限层（`Applied.limit` 的唯一来源）。
///
/// 为什么要有这个函数、而不是让各驱动在自己 `execute_paged` 里写字面量：
/// `Applied.limit` 是「本次实际在哪一层停」，它必须与能力表里的声明是**同一个值**——
/// 否则改表忘改驱动（或反之），能力页显示「服务端真上限」而实际在客户端停，两张皮。
/// 未收录的驱动（插件 / 第三方）返回 [`LimitImpl::Unknown`]：不猜成 `None` 或
/// `ClientSideStop`，界面按「无法判定」显示。
pub fn declared_limit(driver_id: &str) -> LimitImpl {
    caps_for(driver_id)
        .map(|entry| entry.caps.limit)
        .unwrap_or(LimitImpl::Unknown)
}

// ───────────────────────── 调用方意图（契约 §3.2）─────────────────────────

/// 三档上限。`NonZeroU32` 不是洁癖：`window_sql` 曾把 `limit 0` 当作「不是一段」
/// （`QueryRequest.max_rows` 默认 1000），「0 = 不限」这类约定必然被误用，用类型禁掉。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchLimits {
    /// 首屏（出厂 500：先让人看见前 500 行，`SELECT *` 一张百万行的表不再全量物化）。
    pub first_page: NonZeroU32,
    /// 单次续取（出厂 500，与首屏同档：滚动一次取 500，口径统一在 `result_panel.segment_rows`）。
    pub page: NonZeroU32,
    /// 单结果集总量（出厂 1,000,000）；"直接取全部"由调用方传 `cap = None`（见
    /// `engine::services::fetch_exec`），不是把这个数调大——两者语义不同：
    /// 达到 cap=1e6 是「还有更多、要你决定」，取全部是「一直取到底」。
    pub cap: u64,
}

impl FetchLimits {
    /// 出厂三档（2026-12-01 口径：默认取值 500、滚动每次 500）。
    pub const DEFAULT: Self = Self {
        first_page: nz(500),
        page: nz(500),
        cap: 1_000_000,
    };
}

impl Default for FetchLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// `NonZeroU32` 的 const 构造（`Option::expect` 不是 const，`match` 是）。
const fn nz(value: u32) -> NonZeroU32 {
    match NonZeroU32::new(value) {
        Some(v) => v,
        None => panic!("FetchLimits 的档位不允许为 0"),
    }
}

/// 取数模式。**只有两值**：`SqlRewrite` 不作为可配置模式——改写默认永不启用
/// （`SELECT * FROM (Q) LIMIT n` 会把 `WITH`、窗口函数、`FOR UPDATE` 等语义改坏）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchMode {
    /// 优先用驱动原生上限；没有就走「一次取完 + 客户端停」并如实标注。
    Auto,
    /// 只用原生通道：驱动无上限参数时直接全取，不试图省服务端扫描。
    NativeOnly,
}

/// 一次取数动作。[`FetchOp::Range`] 是**半开区间** `[lo, hi)`：
/// 续取语义里「上一页最后一行 + 1」比「含首含尾」少一类差一错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchOp {
    First,
    /// 无游标通道的无状态续取（可能因上层写入而看到不同的行，需在 `Applied` 里如实记录）。
    Next { offset: u64 },
    /// 已有游标时按窗口取（`server_cursor = true` 才可用）。
    Range { lo: u64, hi: u64 },
}

/// 一次取数的完整意图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchPlan {
    pub limits: FetchLimits,
    pub mode: FetchMode,
    pub op: FetchOp,
}

// ───────────────────────── 交付协议（契约 §3.3）─────────────────────────

/// 消费方对每一页的回应。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// 继续取下一页。
    Continue,
    /// 够了：驱动应停止读取并释放游标/连接（不是「丢弃后续」——那仍会把服务端跑完）。
    Stop,
}

/// 一页的行。
#[derive(Debug)]
pub enum PageRows {
    /// 有类型时首选：直喂 `FactFrame`，不过 `Value` 六变体。
    Arrow(Vec<RecordBatch>),
    /// 仅降级源（无 batches 的通道：JSON 往返、插件文本协议）。
    Values(Vec<Vec<Value>>),
}

/// 一页 + 这一页实际生效的事实。
#[derive(Debug)]
pub struct Page {
    /// 列名。**必须**由驱动给出：`PageRows::Arrow` 的 schema 只能证明「有哪几个类型」，
    /// 0 行时连 schema 都没有（`Values(空)`），此时列名是唯一能画出表头的东西。
    /// 空 vec 的语义只有一种：本页真的没有列（写语句 / 无 schema 通道），不是「没填」。
    pub columns: Vec<String>,
    pub rows: PageRows,
    pub applied: Applied,
}

/// 交付协议：驱动**推送**页，消费方按需叫停。
///
/// 为什么是 push 而不是 pull：pull 需要消费方先知道「要多少」，而「够不够」的判断
/// （内存水位、首屏已画完、用户滚到底）只有消费方知道；push + [`Flow::Stop`] 让驱动
/// 能在**第一页之后**就停，而不是取完全部再截。
///
/// `Send` 是必需的：它经 `&mut dyn PageSink` 进入 `Database::execute_paged` 的 future，
/// 而 `Database: Send + Sync` 要求该 future 可跨线程。
pub trait PageSink: Send {
    fn push(&mut self, page: Page) -> Flow;
    /// 每页前检查：取消 / 截止 / 关 tab。驱动在**开始下一页之前**调它。
    fn should_stop(&self) -> bool;
}

/// 服务端游标会话：**只**给声明了 `Control::server_cursor = true` 的驱动实现。
///
/// 与 [`execute_paged`](crate::traits::Database::execute_paged) 的差别是「位置的归属」：
/// 后者每次调用都是全新一次取数（PG 里 = 新事务 + 新 portal），跨页是新快照
/// （`consistency = Moving`）；游标会话把位置留在服务端，续取看同一快照
/// （`consistency = Stable`）。
///
/// 代价必须一起看清：游标占住连接直到 `close_cursor`（或会话结束）。所以它是
/// **可选执行会话**，不是「四驱统一能力位」——`execute_paged` 仍是默认路径。
///
/// PG 的实现用 `DECLARE … CURSOR WITH HOLD FOR`：声明它的事务提交后游标仍存在，
/// 因此不需要把 `Transaction<'a>` 跨请求持有（那在 `tokio-postgres` 里做不到）。
/// 前提是**同一条物理连接**——`PostgresNativeDatabase` 本身就是单连接，天然成立。
#[async_trait::async_trait]
pub trait CursorSession: Send + Sync {
    /// 声明游标（实现方必须先关掉同名/旧的游标，保证只有一个）。
    async fn open_cursor(&self, sql: &str) -> Result<(), CoreError>;

    /// 从游标当前位置取至多 `want` 行，推一页给 `sink`。
    async fn fetch_cursor(&self, want: u32, sink: &mut dyn PageSink)
    -> Result<Applied, CoreError>;

    /// 关游标。幂等：没开游标时也成功。
    async fn close_cursor(&self) -> Result<(), CoreError>;

    /// 是否已有打开的游标（界面/诊断用，避免在没开的时候调 `fetch_cursor`）。
    fn has_cursor(&self) -> bool;
}

// ───────────────────────── 实际生效方式（契约 §3.4）─────────────────────────

/// 是否自然到底。唯一可靠来源是「读到 n+1 行」——`rows.len() == limit` 无法区分
/// 「正好 n 行」和「被上限截断」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exhausted {
    Yes,
    No,
    /// 驱动无法判定（`ClientSideStop` 且没读 n+1 行）。
    Unknown,
}

/// 续取的**快照一致性**（事实，不是建议）。
///
/// 为什么必须有这个字段：`FetchOp::Next{offset}` 是**无状态续取**——每个驱动都会
/// 重新执行语句并跳到 offset（见各自 `execute_paged`）。期间若有并发写入，第 2 页
/// 可能是"新快照里的第 500-1000 行"，出现重复或漏行。这件事此前只写在
/// `FetchOp::Next` 的注释里，界面与审计都看不见。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Consistency {
    /// 续取是新语句 / 新事务（四个内核驱动的当前形态）：跨页**可能**漂移。
    #[default]
    Moving,
    /// 续取共享同一服务端持有点（PG 会话游标），或本次已一次取完、不存在续取。
    Stable,
}

/// 一次取数**为什么停在这里**（`truncated = true` 时用户一定会问「为什么」）
///
/// `limit` 只回答「在哪一层停」（服务端 / 客户端）；同是 `ClientSideStop`，
/// 「取全部到 100 万行」与「取全部到 256 MiB」对用户的处置建议完全不同
/// （前者改筛选条件，后者该落盘 / 换表档），所以必须分开报，不能合并成一句「已截断」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StopReason {
    /// 自然到底（驱动报 `exhausted = Yes`）
    #[default]
    Exhausted,
    /// 驱动 / 服务端自己的上限（`LimitImpl::ServerSide` 或驱动 `extra` 判据）
    ServerLimit,
    /// 本次调用的页上限 `cap`（首屏 500 / 滚动续取 500 / 调用方给的任意上限）
    Cap,
    /// 「取全部」的**行数**闸门（引擎 `FetchAllBudget::rows`，默认 1,000,000）
    RowBudget,
    /// 「取全部」的**估算内存**闸门（引擎 `FetchAllBudget::bytes`，默认 256 MiB）
    ByteBudget,
    /// 说不清（一页都没取 / 插件对端没报原因）：如实留白，不猜
    Unstated,
}

/// 一次取数**实际**生效的事实（与声明分离：声明是能力，这里是本次发生了什么）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    /// 实际在哪一层停的（不是声明值：本次可能因环境策略降级）。
    pub limit: LimitImpl,
    /// 被上限拦住（true 时 `exhausted` 必为 `No` 或 `Unknown`）。
    pub truncated: bool,
    pub exhausted: Exhausted,
    /// 服务端可能已扫多少（诊断用，能拿才拿；不拿就 `None`，不编）。
    pub scanned_hint: Option<u64>,
    /// 本次的快照是否可能因续取而漂移（`Moving` 时审计/界面应如实提示）。
    pub consistency: Consistency,
    /// 停下的**具体原因**（`limit` 只说层次；行数闸门与内存闸门的处置建议不同）
    pub stop: StopReason,
}

impl Applied {
    /// 「一次取完」：默认实现（无 push 通道的驱动）用它如实报告。
    ///
    /// 一次取完不存在续取，所以快照标 `Stable`——不是夸口有游标，而是"没有下一页
    /// 可能来自另一个快照"这件事本身成立。
    pub const fn complete(rows: u64) -> Self {
        Self {
            limit: LimitImpl::None,
            truncated: false,
            exhausted: Exhausted::Yes,
            scanned_hint: Some(rows),
            consistency: Consistency::Stable,
            stop: StopReason::Exhausted,
        }
    }
}

/// 一处失真记录：哪个列、从什么降到什么、为什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Degradation {
    pub col: usize,
    /// 原始类型（`"DECIMAL(38,10)"`）。
    pub from: &'static str,
    /// 降级后（`"f64"`）。
    pub to: &'static str,
    pub reason: &'static str,
}

/// 一组取数的来源与失真记录（按**结果集**聚合，不按页）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provenance {
    pub sql_hash: String,
    pub conn_id: String,
    pub applied: Applied,
    pub degraded: Vec<Degradation>,
    /// F 档落盘快照时间；内存档为 `None`。
    pub snapshot_at: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::DriverKind;

    fn registered_native_ids() -> Vec<String> {
        crate::AutoDriverRegistrar::register_builtin_drivers();
        crate::DriverRegistry::all_descriptors()
            .iter()
            .filter(|d| d.driver_kind == DriverKind::Native)
            .map(|d| d.id.clone())
            .collect()
    }

    /// 快照一致性：一次取完 = 不存在续取 → `Stable`；分页通道的页由各驱动自报
    /// `Moving`（`native/{postgres,mysql,sqlite,duckdb}.rs` 的 `execute_paged`）。
    #[test]
    fn complete_is_stable_while_paged_defaults_to_moving() {
        assert_eq!(
            Applied::complete(3).consistency,
            Consistency::Stable,
            "一次取完没有下一页，不该被判成可能漂移"
        );
        assert_eq!(
            Consistency::default(),
            Consistency::Moving,
            "默认必须是保守值：没声明持有点就只能算可能漂移"
        );
    }

    /// 声明值只能有一个来源：`declared_limit` 必须是能力表的投影。
    ///
    /// 各驱动 `execute_paged` 里的 `Applied.limit` 一律走这个函数——改表忘改驱动、
    /// 或驱动里另写一个字面量，都会在集成测试（`sqlite_paged_fetch` /
    /// `duckdb_paged_fetch` 直接用 `FETCH_CAPABILITY_TABLE` 断言）里露出来。
    #[test]
    fn declared_limit_reads_the_table_and_defaults_to_unknown() {
        assert_eq!(declared_limit("postgres_native"), LimitImpl::ServerSide);
        assert_eq!(declared_limit("sqlite"), LimitImpl::ClientSideStop);
        for entry in FETCH_CAPABILITY_TABLE.iter() {
            assert_eq!(declared_limit(entry.driver_id), entry.caps.limit);
        }
        // 插件 / 第三方驱动未收录：只能报「未探测」，不得被当成 `None` 或
        // `ClientSideStop`（那等于替对端宣称一个我们看不见的事实）。
        for id in ["rds.driver.oracle", "jdbc.sqlserver", "brand_new"] {
            assert_eq!(
                declared_limit(id),
                LimitImpl::Unknown,
                "{id} 不在内核能力表里，上限层必须是 Unknown"
            );
        }
    }

    /// 每个内核驱动都必须表态：表里漏一个就是「界面显示无法判定」的沉默缺陷。
    #[test]
    fn fetch_capability_table_covers_every_builtin_driver() {
        let registered = registered_native_ids();
        for id in &registered {
            assert!(
                caps_for(id).is_some(),
                "{id} 没有取数能力声明（新驱动必须同时登记 FetchCaps）"
            );
        }
        for entry in FETCH_CAPABILITY_TABLE.iter() {
            assert!(
                registered.iter().any(|id| id == entry.driver_id),
                "{} 声明了取数能力但驱动没注册（拼错 id？）",
                entry.driver_id
            );
        }
    }

    /// 能力必须绑客户端库版本：空版本等于「一年后没人知道当时是什么行为」。
    #[test]
    fn every_entry_names_the_client_library_version() {        for entry in FETCH_CAPABILITY_TABLE.iter() {
            assert!(
                !entry.driver_version.trim().is_empty(),
                "{} 缺客户端库版本",
                entry.driver_id
            );
            assert!(
                entry.driver_version.contains(char::is_numeric),
                "{} 的版本串里没有版本号：{}",
                entry.driver_id,
                entry.driver_version
            );
        }
    }

    /// 上限声明必须与**代码里真有的通道**一致。B5 之后这条不再是「一律 None」：
    /// - 声称了 `ServerSide` / `ClientSideStop` 的驱动，必须能指到 `execute_paged` 的覆写；
    /// - 没接上的（MySQL / DuckDB）仍必须是 `None`，不许拿「以后会做」当声明。
    ///
    /// 反向验证记录在 `.rds/tmp/reverse-check-b5b.txt`（把 PG 改回 `None`）
    /// 与 `.rds/tmp/reverse-check-b5a.txt`。
    #[test]
    fn limit_matches_the_implemented_channel() {
        let cases = [
            ("postgres_native", LimitImpl::ServerSide), // execute_paged: bind + query_portal
            ("sqlite", LimitImpl::ClientSideStop),       // execute_paged: Rows 读到 n+1
            ("mysql_native", LimitImpl::ClientSideStop), // execute_paged: query_iter 读到 n+1
            ("duckdb", LimitImpl::ClientSideStop),       // execute_paged: Rows 读到 n+1
        ];
        for (id, expected) in cases {
            let entry = caps_for(id).unwrap_or_else(|| panic!("{id} 未声明"));
            assert_eq!(
                entry.caps.limit, expected,
                "{id} 的上限声明与代码不符（声称 {:?}）",
                entry.caps.limit
            );
        }
        // 声称了「真上限」的必须已验收：否则就是「声明跑在证据前面」。
        for entry in FETCH_CAPABILITY_TABLE.iter() {
            if entry.caps.limit != LimitImpl::None {
                assert!(
                    entry.acceptance.verified,
                    "{} 声称了 {:?} 却没有真机证据",
                    entry.driver_id,
                    entry.caps.limit
                );
            }
        }
    }

    /// 取消方式必须与 A3 实测一致：把 MySQL/SQLite/DuckDB 写成 `Protocol` 会是安全的谎
    /// （界面读成「协议级取消，服务端已停」），实际只是让当前语句提前失败。
    #[test]
    fn cancel_mode_matches_the_implemented_mechanism() {
        let cases = [
            ("postgres_native", CancelMode::Protocol),
            ("mysql_native", CancelMode::ConnKill),
            ("sqlite", CancelMode::ConnKill),
            ("duckdb", CancelMode::ConnKill),
        ];
        for (id, expected) in cases {
            let entry = caps_for(id).unwrap_or_else(|| panic!("{id} 未声明"));
            assert_eq!(entry.caps.control.cancel, expected, "{id} 的取消方式");
        }
    }

    /// 没有实现流式交付前，`streaming` 必须为 false——这正是过去 `supports_streaming`
    /// 把「库有流式接口」错读成「我们支持流式」的纠偏。
    #[test]
    fn streaming_is_false_until_the_push_channel_exists() {
        for entry in FETCH_CAPABILITY_TABLE.iter() {
            assert!(
                !entry.caps.transport.streaming,
                "{} 声称流式，但 `Database` 上没有 push 通道",
                entry.driver_id
            );
            assert!(
                entry.caps.transport.batch_rows.is_none(),
                "{} 声称有批量参数，但驱动没有该参数",
                entry.driver_id
            );
        }
    }

    /// 服务端游标：**实现了才许声明**。当前只有 `postgres_native` 有
    /// [`CursorSession`]（`WITH HOLD` 游标 + 单连接，见 `postgres_native.rs`）。
    /// 新增实现时必须同时把 id 加进这个白名单，否则这里红。
    #[test]
    fn no_driver_claims_a_server_cursor_it_has_not_built() {
        let built: [&str; 1] = ["postgres_native"];
        for entry in FETCH_CAPABILITY_TABLE.iter() {
            let expected = built.contains(&entry.driver_id);
            assert_eq!(
                entry.caps.control.server_cursor, expected,
                "{} 的 server_cursor 与实现不符：实现了 `CursorSession` 才许声明",
                entry.driver_id
            );
        }
    }

    /// 出厂三档必须与口径一致（默认取值 500、滚动每次 500），且页 ≤ 总量。
    #[test]
    fn default_limits_match_the_contract_and_are_ordered() {
        let limits = FetchLimits::default();
        assert_eq!(limits.first_page.get(), 500, "首屏 500");
        assert_eq!(limits.page.get(), 500, "滚动一次 500（与首屏同档）");
        assert_eq!(limits.cap, 1_000_000);
        assert!(u64::from(limits.first_page.get()) <= limits.cap);
        assert!(u64::from(limits.page.get()) <= limits.cap);
    }

    /// `fetch` 键进入 Ready 后：能力表里的内核驱动必须**都声明**它，
    /// 且 Native descriptor 不许表里没有却声明（声明了没通道 = 把「没做」显示成「支持」）。
    #[test]
    fn fetch_key_is_declared_by_every_driver_that_has_a_channel() {
        let spec = crate::capability::spec("fetch").expect("字典缺 fetch 键");
        assert!(
            matches!(spec.stage, crate::capability::Stage::Ready),
            "取数通道已接线（驱动覆写 + engine 消费侧），键必须是 Ready"
        );
        assert!(spec.acceptance.verified, "有端到端用例，必须标已验收");

        crate::AutoDriverRegistrar::register_builtin_drivers();
        let table_ids: Vec<&str> = FETCH_CAPABILITY_TABLE
            .iter()
            .map(|entry| entry.driver_id)
            .collect();
        let native = crate::DriverRegistry::all_descriptors()
            .into_iter()
            .filter(|d| d.driver_kind == DriverKind::Native)
            .collect::<Vec<_>>();
        assert!(!native.is_empty(), "内核驱动一个都没注册上");

        for descriptor in native {
            assert!(
                table_ids.contains(&descriptor.id.as_str()),
                "{} 没有取数能力表条目（能力表与驱动注册漂移了）",
                descriptor.id
            );
            assert!(
                descriptor
                    .capability_keys()
                    .iter()
                    .any(|key| key == "fetch"),
                "{} 有分页通道，必须声明 fetch",
                descriptor.id
            );
        }
    }
}
