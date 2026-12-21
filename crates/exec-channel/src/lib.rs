// 责任: 执行通道（源库直连 / 本地加速 / 联邦）的语义定义——能力边界只有这一份（全仓唯一）。
//
// 为什么是独立 crate 而不是放进 model：通道是**会话/文档的属性**（与连接绑定同类），
// UI（菜单、状态栏、结果集徽标）与 services（写源库拦截）都要判它；
// 若 services 自带一份，就会出现"菜单说可写、执行器说不可写"的双口径；
// 而 `editor_model` 不能被编辑器外的 crate 直接依赖（门禁 ② 对外单一入口，`crates/workbench_shell`
// 与 `result_panel` 都要读它），所以放在这个零依赖中立 crate 里，两侧各自引一次。
//
// 口径（原型 §5.7）：
// - 三档**互斥**，默认源库；通道是"执行发往哪一档"的声明，不是执行本身。
// - 能力边界：源库档可写源库对象 / 有事务；加速与联邦是只读挂载（写被拒、无事务）。
// - 数据新鲜度**不属于**通道语义：加速档读的也是源库实时数据（`ATTACH` 不是复制）；
//   会变的只有表清单（`ATTACH` 时定型），所以状态栏不写"快照"。

/// 执行通道（三者互斥，默认源库直连）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ExecChannel {
    /// 源库直连（实时数据；写语句与事务都在这档）
    #[default]
    Source,
    /// DuckDB 本地加速（`ATTACH` 源库；只读挂载，读的是源库实时数据）
    Accelerated,
    /// 联邦查询（DuckDB + 多个外部源）
    Federated,
}

impl ExecChannel {
    pub const ALL: [ExecChannel; 3] = [Self::Source, Self::Accelerated, Self::Federated];

    /// 界面文案（菜单项 / 状态栏共用同一套词）
    pub const fn label(self) -> &'static str {
        match self {
            Self::Source => "源库",
            Self::Accelerated => "本地加速",
            Self::Federated => "联邦",
        }
    }

    /// 结果集标签上的徽标短码（挤在标签里，用两字）
    ///
    /// 【S10】**不要再拿它当标签徽标**：标签只显示来源二值投影（[`Self::origin`]）。
    /// 三档的名字仍属于通道本身（菜单 / 状态栏要说清「加速」还是「联邦」），这条留着给那些地方。
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Source => "源库",
            Self::Accelerated => "加速",
            Self::Federated => "联邦",
        }
    }

    /// 结果集标签的**来源二值投影**：「源库」/「分析」
    ///
    /// 用户要回答的只有一个问题——「这份数据是源库给的，还是分析引擎给的」。加速与联邦
    /// 都跑在本机 DuckDB 上（[`Self::runs_locally`]），在用户的判断里是同一件事：分析。
    /// 把三档名字印在标签上等于逼用户先学我们的架构分层，那是状态栏该说的话。
    pub const fn origin(self) -> &'static str {
        if self.runs_locally() { "分析" } else { "源库" }
    }

    /// 作用源库对象的写语句 / DDL 允许吗（本地副本只读）
    pub const fn allows_source_writes(self) -> bool {
        matches!(self, Self::Source)
    }

    /// 事务允许吗（加速 / 联邦没有源库事务语义）
    pub const fn allows_transactions(self) -> bool {
        matches!(self, Self::Source)
    }

    /// 语句是不是在本机引擎（DuckDB）上跑（决定能力边界，不决定数据新鲜度）
    pub const fn runs_locally(self) -> bool {
        !matches!(self, Self::Source)
    }

    /// 拒绝写语句时的完整理由
    ///
    /// 特意不写"源库是只读挂载的"：那对 Oracle 这类扫描器不支持 `READ_ONLY` 的连接不成立——
    /// 对用户的结论一样（写不进去），但机制不同（会话层拒），文案不能说比实现更具体。
    pub fn write_refusal_reason(self) -> String {
        format!("{}通道不能写源库（外部源只读），请切回源库再试", self.label())
    }

    /// 从持久化短码还原（认不出回源库——不假装记住了别的）
    pub fn from_code(code: &str) -> Self {
        match code {
            "accelerated" => Self::Accelerated,
            "federated" => Self::Federated,
            _ => Self::Source,
        }
    }

    /// 持久化用的短码
    pub const fn code(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Accelerated => "accelerated",
            Self::Federated => "federated",
        }
    }
}

// ============================================================================
// 取数事实（B3 的界面投影）
// ============================================================================

/// 一次取数**实际**生效的事实
///
/// 为什么不直接搬驱动的 `Applied`：那份住驱动层、还带 `scanned_hint`（诊断数字不进状态栏）；
/// 而这份要同时被 `editor-model`（`TableData`）与 `result_panel`（状态栏）读。
/// 为什么放在本 crate：它是「执行通道语义」的一部分（一次取数停在哪层、跨页稳不稳），
/// 且两侧都已在读本 crate 的零依赖词汇表，不必为此新增一条依赖边。
///
/// `Unknown` 是**如实**值：没走取数通道（事务 / 写语句 / 命中缓存）或驱动 / 插件没声明时用它，
/// 不得拿能力表声明值冒充本次生效值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FetchFacts {
    /// 上限在哪一层生效
    pub limit: FetchLimit,
    /// 跨页是否共享同一服务端快照
    pub consistency: FetchConsistency,
    /// 本次**为什么停**（`limit` 只说层次；同是 `ClientSideStop`，「到 100 万行」与
    /// 「到 256 MiB」的处置建议完全不同）
    pub stop: FetchStop,
}

/// 本次取数停下的原因（界面据此给可操作的建议，不给一句笼统的「已截断」）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FetchStop {
    /// 没走取数通道 / 插件对端没报原因 / 一页都没取（界面只说「已截断」，不猜原因）
    #[default]
    Unknown,
    /// 自然到底（本来就没有下一段）
    Exhausted,
    /// 驱动 / 服务端自己的上限
    ServerLimit,
    /// 本次调用的页上限（首屏 500 / 滚动续取 500）：还有下一段
    PageCap,
    /// 「取全部」的行数闸门（默认 1,000,000 行）：该加筛选条件 / 少选列
    RowBudget,
    /// 「取全部」的估算内存闸门（默认 256 MiB）：该落盘 / 用表档，而不是加行数
    ByteBudget,
}

/// 上限在哪一层生效（不是 bool：两种实现的服务端代价差一个数量级）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FetchLimit {
    /// 没走取数通道，或驱动 / 插件没声明（界面必须显示「无法判定」）
    #[default]
    Unknown,
    /// 服务端真上限（只算 / 只扫这么多）
    ServerSide,
    /// 客户端读到上限就停（服务端可能已算完、已扫全表）
    ClientSideStop,
    /// 没有上限参数（只能全取，或由上层改写 SQL —— 改写不算驱动能力）
    None,
}

/// 续取的一致性
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FetchConsistency {
    /// 没走取数通道 / 本页一次取完，谈不上一致性
    #[default]
    Unknown,
    /// 续取是新语句（跨页可能重复或跳过）
    Moving,
    /// 续取共享同一服务端持有点（服务端游标）
    Stable,
}
