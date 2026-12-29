// 责任: 定义结果的三种形态（表格 / 流 / 富输出）与回执信封 Envelope；只描述"跑完得到了什么"，
//       不含网格交互（复制、编辑、列宽归 result_panel）。
// 不拆理由: 三种形态与 `Envelope` 是同一份 serde 契约（同一个 tag 家族），按形态拆文件会让"形态变体"
//           与信封的标签对应关系跨文件维护；而 `CellValue` / `Column` / `ExecMeta` / `Placement` 又被
//           三种形态共用，拆一次就要再切一份共享类型，多的只是跨文件往返。按契约边界留在一个文件里。
//
// 口径：
// - 本层**不认识**任何引擎类型（`QueryData` / `FactFrame` / arrow 都不出现）：services 负责把驱动
//   结果翻译成本模块的 `TableData`，runtime 负责把它们装进 `Envelope` 交给 ui。
// - 单元格只保留"显示值 + 类型名"：数值右对齐、NULL 置灰这类判断由网格按 `CellValue` 的变体做，
//   不在这里格式化（否则同一份结果在导出与网格里会长得不一样）。
// - 一种结果只属于一种形态：表格没有 stdout，流没有列。

use serde::{Deserialize, Serialize};

use crate::channel::ExecChannel;
use crate::ids::DocumentId;

/// 结果形态（面板按它选布局：网格 / 文本卡 / 富输出卡）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultKind {
    /// 表格（SQL 结果集）
    Table,
    /// 文本流（stdout / stderr，进程与内核的输出）
    Stream,
    /// 富输出（图像 / HTML / Markdown 等 MIME 载荷）
    Rich,
    /// 单条提示（"已复制 12 行"这类回执）
    Message,
    /// 失败
    Error,
    /// 用户取消（不是失败，不弹红条）
    Cancelled,
}

impl ResultKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Table => "表格",
            Self::Stream => "输出",
            Self::Rich => "富输出",
            Self::Message => "提示",
            Self::Error => "错误",
            Self::Cancelled => "已取消",
        }
    }

    /// 失败与否：取消不算失败（状态栏用中性色，不弹错误卡）
    pub const fn is_failure(self) -> bool {
        matches!(self, Self::Error)
    }

    /// 能否导出（提示与错误没有可导出的内容）
    pub const fn is_exportable(self) -> bool {
        matches!(self, Self::Table | Self::Stream | Self::Rich)
    }
}

/// 一个单元格的显示值
///
/// **定义已搬到 `rds-cell`**（只依赖 serde 的小 crate）：结果面板不得反向依赖编辑器，
/// 两边要共用同一套格式化规则就只能把类型放在更低处。这里 `pub use` 保持公开面不变
/// （`editor_model::result::CellValue` 照旧可用），显示口径也仍然只有一份。
pub use cell::{BLOB_INLINE_LIMIT, BlobRef, CellValue};

/// 列定义：只带显示所需的两项（类型名来自驱动，不做类型归一）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    name: String,
    type_name: String,
}

impl Column {
    pub fn new(name: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            type_name: type_name.into(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn type_name(&self) -> &str {
        &self.type_name
    }

    /// 拆出名字与类型（消费式）：两串都 move，调用方不再各 clone 一份
    pub fn into_name_type(self) -> (String, String) {
        (self.name, self.type_name)
    }
}

/// 表格结果
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TableData {
    columns: Vec<Column>,
    rows: Vec<Vec<CellValue>>,
    /// 结果被截断（达到上限只取前 N 行）：状态栏必须说出来，不能假装这就是全部
    truncated: bool,
    /// 本次取数**实际**生效的事实（`Default` = 没走取数通道 / 驱动没声明）
    ///
    /// 与 `truncated` 的分工：`truncated` 只说"结果不完整"，这里说"为什么、在哪一层停的"。
    /// 由回执路径 `with_fetch` 补；`new` 恒为 `Unknown`，不得拿能力表声明值冒充。
    /// 不参与序列化：它是**本次执行**的运行态事实，`TableData` 落盘/回放时不该带旧值。
    #[serde(skip)]
    fetch: FetchFacts,
    /// 这份结果**实际有多少行**（行数据不在回执里时用它照报，K5 落表档）
    ///
    /// 只有"数据已经在本地表里、`rows` 是空向量"这一档才填：此时
    /// `row_count()` 必须报真值（142 万行不能显示成 0 行）。`None` = 行数由 `rows`
    /// 自己说——今天所有非落表结果都是这一档。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reported_rows: Option<usize>,
}

impl TableData {
    /// 构造时校验行宽：任何一行比列多/少都是翻译层 bug，不留给网格去对齐
    pub fn new(
        columns: Vec<Column>,
        rows: Vec<Vec<CellValue>>,
        truncated: bool,
    ) -> Result<Self, TableShapeError> {
        for (index, row) in rows.iter().enumerate() {
            if row.len() != columns.len() {
                return Err(TableShapeError {
                    row: index,
                    expected: columns.len(),
                    got: row.len(),
                });
            }
        }
        Ok(Self {
            columns,
            rows,
            truncated,
            fetch: FetchFacts::default(),
            reported_rows: None,
        })
    }

    /// 行数据不在回执里（已落本地表）时，把**真实行数**交给它照报
    ///
    /// 与 [`Self::with_fetch`] 同性质：构造只给"能看见的东西"，运行期事实由回执路径补。
    /// 调用方只在该结果确实躺在表里时填（否则状态栏会报一个没有数据支撑的行数）。
    pub fn with_reported_rows(mut self, rows: usize) -> Self {
        self.reported_rows = Some(rows);
        self
    }

    /// 回执里明说的行数（`None` = 由 `rows` 自己说）
    pub fn reported_rows(&self) -> Option<usize> {
        self.reported_rows
    }

    /// 带上取数事实（回执路径在翻成表格后补；构造时恒为 `Unknown`）
    pub fn with_fetch(mut self, fetch: FetchFacts) -> Self {
        self.fetch = fetch;
        self
    }

    /// 本次取数实际生效的事实（`Unknown` = 没走取数通道 / 驱动没声明）
    pub fn fetch(&self) -> FetchFacts {
        self.fetch
    }

    /// 拆解（消费式）：列 / 行 / 截断 / 取数事实全 move
    ///
    /// 行值里的 `Text` 堆缓冲随拆解转移到消费方，不再整集克隆；
    /// 要留第二份时才用借用访问器（`columns` / `rows`）。
    pub fn into_parts(self) -> (Vec<Column>, Vec<Vec<CellValue>>, bool, FetchFacts) {
        (self.columns, self.rows, self.truncated, self.fetch)
    }

    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    pub fn rows(&self) -> &[Vec<CellValue>] {
        &self.rows
    }

    /// 结果行数：行数据不在回执里时取 `reported_rows`（K5 落表档），否则数行
    pub fn row_count(&self) -> usize {
        self.reported_rows.unwrap_or(self.rows.len())
    }

    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// 空结果（零列零行）：`SELECT` 没命中任何行、或 DDL 无输出
    pub fn is_empty(&self) -> bool {
        self.row_count() == 0
    }

    /// 取一个单元格（越界返回 `None`，不 panic：网格滚动会先问再画）
    pub fn cell(&self, row: usize, column: usize) -> Option<&CellValue> {
        self.rows.get(row)?.get(column)
    }
}

/// 行列不一致
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableShapeError {
    pub row: usize,
    pub expected: usize,
    pub got: usize,
}

impl std::fmt::Display for TableShapeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "第 {} 行有 {} 个单元格，列定义却是 {} 个",
            self.row + 1,
            self.got,
            self.expected
        )
    }
}

impl std::error::Error for TableShapeError {}

/// 输出流向
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Stdout,
    Stderr,
}

impl Stream {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }
}

/// 一段流输出（按到达顺序追加；不合并、不丢 stderr）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamChunk {
    stream: Stream,
    text: String,
}

impl StreamChunk {
    pub fn new(stream: Stream, text: impl Into<String>) -> Self {
        Self {
            stream,
            text: text.into(),
        }
    }

    /// 空行也算到达（`print()` 的输出就是空行），但**空串不产生块**
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    pub fn stream(&self) -> Stream {
        self.stream
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

/// 富输出载荷
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RichData {
    /// 内联文本（HTML / Markdown / SVG / json）
    Text(String),
    /// 二进制（图片等）；编辑器不解释它，交给 ui 的 loader
    Bytes(Vec<u8>),
    /// 指向临时文件（`matplotlib` 落盘的图片）
    File(String),
}

/// 一条富输出（MIME 由内核给出，例如 `text/html` / `image/png`）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichOutput {
    mime: String,
    data: RichData,
}

impl RichOutput {
    pub fn new(mime: impl Into<String>, data: RichData) -> Self {
        Self {
            mime: mime.into(),
            data,
        }
    }

    pub fn mime(&self) -> &str {
        &self.mime
    }

    pub fn data(&self) -> &RichData {
        &self.data
    }

    /// 是不是图片：ui 只对图片挑渲染器（其它 MIME 一律当文本卡）
    pub fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }
}

/// 一次执行真正产出的东西（形态互斥）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Table(TableData),
    /// 流输出：可能只有 stdout，也可能只有 stderr，空向量 = 跑完了但没说话
    Stream(Vec<StreamChunk>),
    /// 富输出：一条结果可以有多个 MIME（也是空向量）
    Rich(Vec<RichOutput>),
    Message(String),
    Error(String),
    Cancelled,
}

impl Outcome {
    pub fn kind(&self) -> ResultKind {
        match self {
            Self::Table(_) => ResultKind::Table,
            Self::Stream(_) => ResultKind::Stream,
            Self::Rich(_) => ResultKind::Rich,
            Self::Message(_) => ResultKind::Message,
            Self::Error(_) => ResultKind::Error,
            Self::Cancelled => ResultKind::Cancelled,
        }
    }

    /// 状态栏摘要："12 行 × 3 列 · 45 ms" / "3 段输出" / "已取消"
    pub fn summary(&self) -> String {
        match self {
            Self::Table(table) => {
                let mut text = format!("{} 行 × {} 列", table.row_count(), table.column_count());
                if table.truncated() {
                    text.push_str("（已截断）");
                }
                text
            }
            Self::Stream(chunks) => format!("{} 段输出", chunks.len()),
            Self::Rich(outputs) => format!("{} 条富输出", outputs.len()),
            Self::Message(text) => text.clone(),
            Self::Error(text) => text.clone(),
            Self::Cancelled => ResultKind::Cancelled.label().to_string(),
        }
    }
}

/// 结果落位：同一次执行的多条结论怎么进结果槽（对齐 `result_panel::store::ResultPlacement`）
///
/// 为什么在 model 里也留一份：回执是模型层的产物，结果区是消费方；落位语义要随回执一起
/// 过去，消费方不能自己猜"这条是替换还是新开"。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Placement {
    /// 替换当前活动的那一份；无活动份（首跑 / 关光后重跑）时在空槽列表自建第一份。
    /// 普通运行的默认落位（口径 A，刀 3b-2b-4）。
    #[default]
    Replace,
    /// 新开一份并切到它：显式追加结果页、钉住页重跑、批处理每条、EXPLAIN 与分析派生。
    NewSet,
    /// 新开一份并标记「本地二次分析」：跑在进程内 DuckDB 的那张结果集表上，不是源库重跑
    ///
    /// 与 [`Self::NewSet`] 的唯一差别是结果条目带 `analysis` 标记：这份结果的 SQL 里
    /// `{table}` 指的是分析执行器当场建的那张本地表，刷新 / 取下一段 / 统计行数
    /// 都跑不回来（`editor_result_exec::plan` 见到 `entry.analysis` 直接拒）。落位本身
    /// 仍是「新开一份」——分析是从当前结果派生出来的第二份，不替换原结果。
    Analysis,
    /// 接在选中那份后面（取下一段）
    Append,
    /// **不占结果槽**：只取回执里的一个数（`COUNT(*)` 的首格），登记为「这份结果实际多少行」
    ///
    /// 用于结果区的「统计行数」：它要的是源库里的总行数，不是一份可看的结果；落进槽位
    /// 会把用户正在看的那份结果挤掉，而用户要的恰恰是**保留原结果、只多知道一个数**。
    /// 宿主收到这一档时不 push 结果槽、不改「最近一次回执是网格还是卡片」，
    /// 只把首格数字（或失败原因）写进面板状态行。
    Count,
    /// **不占结果槽**：`GROUP BY` 重查的结论写进结果面板「分组」页的**内嵌网格**
    ///
    /// 对齐 DBeaver `GroupingResultsContainer.rebuildGrouping:249-265`：分组结果只喂那一页
    /// 里嵌着的 `ResultSetViewer`，主结果集与结果标签条都不动——分组是对当前结果的
    /// 一种「换视角看」，不是又跑出一份结果。
    ///
    /// 宿主收到这一档时不 push 结果槽，直接把表格交给面板的 `set_group_projection`
    /// （失败则 `clear_group_projection` 在原处分摆原因，主网格不被清掉）。
    Grouping,
    /// **不占结果槽**：要一条回执，但这次执行的结论不是"一份可看的结果"
    ///
    /// 用于写回类语句（结果格编辑提交的 `UPDATE …`）：旧实现 `exec/queue.rs:550`
    /// 的口径是"不占执行位、不产结果集"，回执只用来把逐条影响行数回投成
    /// committed / conflict 标记。宿主收到这一档时**不 push 结果槽**，
    /// 也不改"最近一次回执是网格还是卡片"的判定。
    NoSet,
}

/// 本次取数实际生效的事实（定义在零依赖的 `exec-channel`，编辑器与结果集两侧共读）
pub use exec_channel::{FetchConsistency, FetchFacts, FetchLimit, FetchStop};

/// 这份结果已经落进本地表（K5 落表档）：回执只带"表在哪、有多少行"，行数据在表里
///
/// 为什么不像 `RowSource` 那样直接挂引擎句柄：回执是模型层产物，模型层不依赖引擎。
/// 这里只带落表所需的最小事实（表名 + 行数），宿主拿到后用
/// `engine::analysis::result_set::ResultSpill::adopt` 认领那张表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpillRef {
    /// 裸表名（`Query` 档，无前缀；带 `rds_tmp` schema 的限定名由宿主自己拼）
    pub table: String,
    /// 表里的真实行数（回执的 `rows` 此时是空的，行数只能由它说）
    pub rows: usize,
}

/// 回执的伴随信息：结果本体之外，结果区 / 历史 / 状态栏要的那些
///
/// 为什么与 `Outcome` 并列而不是塞进 `Outcome`：同一次执行可能产出表格、也可能失败或取消，
/// 而"在哪个连接、走哪个通道、执行的是哪句 SQL"对三种形态一样有用——它是**这次执行**的
/// 属性，不是**结果内容**的属性。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExecMeta {
    /// 实际执行的 SQL（结果集标题、历史、刷新重跑都读它；空串 = 调用方没给）
    pub sql: String,
    /// 走哪个连接（`None` = 未绑定，跟随当前活动连接）
    pub connection: Option<String>,
    /// 走到哪个通道（结果标签徽标 / 切通道后标灰）
    pub channel: ExecChannel,
    /// 这份结论怎么落位
    pub placement: Placement,
    /// 写语句的真实影响行数（驱动没报就是 `None`，界面不编 0）
    pub affected_rows: Option<u32>,
    /// 这一段拿满了（可能还有下一段；界面据此摆「取下一段」）
    pub has_more: bool,
    /// 本次执行是否进了审计（引擎 `AuditMark::badge()` 的成品文案，如 `已记入审计 · prod`）；
    /// `None` = 没写审计（审计档位没开 / 缓存命中 / 被策略拦截 / 失败回执）
    ///
    /// 为什么是成品文案而不是结构化标记：判据（`written` + 环境名）在引擎侧，编辑器不另写一套
    /// 「算不算记入审计」的规则；ui 只负责把它摆进状态栏（C6e 口径，旧宿主 `last_audit` 同形）。
    pub audit: Option<String>,
    /// 这份结果**已经落进本地表**（`Some` = 行在表里，回执内存里没有行）
    ///
    /// `None` = 老形态（行随回执一起回来）。谁来落表由执行端口决定（按字节阈值），
    /// 编辑器只负责认领：拿到就建 `RowSource::Spill`，不再自己搬一遍数据。
    pub spill: Option<SpillRef>,
}

/// 回执信封：runtime 交给 ui 的最小单元
///
/// 带 `document` / `handle`：同一次执行可能并发多条（笔记本连跑多个 cell），
/// ui 靠 `handle` 认领自己那一格，不靠"最后一条结果"这种隐式约定。
///
/// **不参与序列化**：信封是运行期中转对象；要落盘的只有 `Outcome`（结果会话恢复挂在它上面）。
#[derive(Debug, Clone, PartialEq)]
pub struct Envelope {
    document: DocumentId,
    handle: String,
    /// 跑完花了多久（驱动给不出就 `None`，不编 0）
    elapsed_ms: Option<u64>,
    outcome: Outcome,
    /// 这次执行的伴随信息（SQL / 连接 / 通道 / 落位 / 影响行数 / 还有下一段）
    meta: ExecMeta,
}

impl Envelope {
    pub fn new(
        document: impl Into<String>,
        handle: impl Into<String>,
        elapsed_ms: Option<u64>,
        outcome: Outcome,
    ) -> Self {
        Self {
            document: DocumentId::new(document),
            handle: handle.into(),
            elapsed_ms,
            outcome,
            // 未给伴随信息时按"默认档"（源库 / 替换 / 无连接 / 无影响行数 / 无下一段）
            meta: ExecMeta::default(),
        }
    }

    /// 带上伴随信息（结果区 / 历史 / 状态栏要的那些）
    pub fn with_meta(mut self, meta: ExecMeta) -> Self {
        self.meta = meta;
        self
    }

    /// 伴随信息（SQL / 连接 / 通道 / 落位 / 影响行数 / 还有下一段）
    pub fn meta(&self) -> &ExecMeta {
        &self.meta
    }

    pub fn document(&self) -> &DocumentId {
        &self.document
    }

    pub fn handle(&self) -> &str {
        &self.handle
    }

    pub fn elapsed_ms(&self) -> Option<u64> {
        self.elapsed_ms
    }

    pub fn outcome(&self) -> &Outcome {
        &self.outcome
    }

    pub fn kind(&self) -> ResultKind {
        self.outcome.kind()
    }

    /// 拆出结果本体（ui 要在 `match` 里拿 `&TableData` 时用；保留信封里的归属信息）
    pub fn into_outcome(self) -> Outcome {
        self.outcome
    }

    /// 拆解（消费式）：文档 / 耗时 / 结果本体 / 伴随信息，全 move 不 clone
    ///
    /// `handle` 是运行期路由凭据，落结果条目用不到，随拆解丢弃。
    /// 调用方要拿走数据（不再需要信封）时用这个；只要归属信息时用借用访问器。
    pub fn into_parts(self) -> (DocumentId, Option<u64>, Outcome, ExecMeta) {
        (self.document, self.elapsed_ms, self.outcome, self.meta)
    }

    /// 状态栏一行：摘要 + 耗时（缺耗时就不写，不显示 "0 ms"）
    pub fn status_line(&self) -> String {
        let summary = self.outcome.summary();
        match self.elapsed_ms {
            Some(ms) => format!("{summary} · {ms} ms"),
            None => summary,
        }
    }

    /// 失败（取消与提示都不算）
    pub fn is_failure(&self) -> bool {
        self.kind().is_failure()
    }
}
