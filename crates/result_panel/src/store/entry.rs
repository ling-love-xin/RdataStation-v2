//! 结果条目 + 列类型 + 落位语义——自 store.rs 拆分（2026-10-29）
//!
//! 模块文档（结果集权威 / 每文档结果集列表 / 列类型口径）见父模块 `crate::store`。

use std::sync::Arc;

use crate::export::RowKey;
use ::cell::CellValue;
use ::exec_channel::FetchFacts;
use ::shared::nulls::NullBits;
use ::shared::string::tsv_row;
use workbench_shell::model::{ColumnAnnotation, DocumentId, ExecChannel};

use super::rows::Rows;
use super::source::{RowSource, WINDOW_ROWS};

/// 结果落到哪里（B2）：执行族里「批量执行」与「在新结果标签中执行」的差别只在这一维
///
/// 2026-10-23 自 rds-editor 的 `execution.rs` 下移：它是「结果集放哪」的执行语义，
/// 与结果存储强绑定，editor 侧经 `crate::store` 重导出保持路径不变。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultPlacement {
    /// 替换当前选中的结果集（1a 口径：一次执行一份结果）
    Replace,
    /// 追加一个新结果集，**原结果集仍保持选中**（原型 §4.4：V1 常驻 `＋` 按钮的语义——
    /// “别动我正在看的东西，新的那份放旁边”）
    NewSet,
    /// 【B5b】把这一段**接在选中那份后面**（取下一段：不新开、不替换）
    ///
    /// 接的前提是列形状一致（同一份结果的下一段）；形状变了就当一份新结果落下。
    Append,
    /// 【D14】分组页的 `GROUP BY` 重查结果：落**分组页的内嵌结果集**，不进结果标签条。
    ///
    /// 对齐 DBeaver `GroupingResultsContainer`：那一页里嵌着一整个 `ResultSetViewer`
    /// （`GroupingResultsContainer.java:61-73`，`:64-70` 覆写 `refreshWithFilter` 记
    /// currentFilter），分组查询的结果只喂这个内嵌 viewer；主 viewer 与结果标签条
    /// 一概不动（`clearGrouping:198-209` 也只清内嵌那份的 data / filter）。
    /// 所以这一档在 [`crate::store::ResultStore::push`] 里**不入槽位**——由回执泵
    /// 直接写进面板的分组网格。
    Grouping,
}

/// 【A2】一份结果的「形成方式」原料（刷新 ⟳ 时按它重查，保持用户看到的形态）
///
/// 下发筛选 / 排序下发的结果集，其 `sql` 仍是**原 SQL**（改写发生在执行器里，
/// 回填不拿改写后的语句）——原料不随结论回去的话，刷新会退回全量原始查询。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pushdown {
    /// 下发筛选：当初的筛选词 + 结果集的列（执行器拼 `WHERE` 用）
    Filtered {
        filter: String,
        columns: Vec<String>,
    },
    /// 排序下发：当初点的列与方向
    SortedDown { column: String, descending: bool },
}

impl Pushdown {
    /// 从执行作业的下发载荷还原（`ExecJob` 的两个下发字段互斥：一次只有其一）
    pub fn from_job(
        filtered: &Option<(String, Vec<String>)>,
        sorted_down: &Option<(String, bool)>,
    ) -> Option<Self> {
        filtered
            .as_ref()
            .map(|(filter, columns)| Pushdown::Filtered {
                filter: filter.clone(),
                columns: columns.clone(),
            })
            .or_else(|| {
                sorted_down
                    .as_ref()
                    .map(|(column, descending)| Pushdown::SortedDown {
                        column: column.clone(),
                        descending: *descending,
                    })
            })
    }
}

/// 每份文档能同时挂多少份结果集：**提醒阈值**，不是淘汰阈值。
///
/// 对齐 DBeaver（`SQLQueryJob` 的 20 份口径）：到 20 份只提醒一次，旧结果集**一份都不删**。
/// 理由：一份编辑器就是一个会话（K11），结果集是这次会话里跑过的语句留下的成果；用户没关
/// 就是在看，替他 FIFO 删掉等于丢他的数据。内存压力由用户自己解（关结果集 / 关文档），
/// 界面不代劳，也不做全局字节预算。
pub const RESULT_SET_SOFT_LIMIT: usize = 20;

/// 一列的**语义类型**
///
/// 为什么不直接把驱动的类型名摆给渲染用：驱动报的是**方言名**（`bigint` / `Int64` /
/// `NUMBER(38,0)` / `numeric(38,10)` / `timestamp with time zone`），而渲染要回答的只有
/// 三类问题——“数字吗”（右对齐）、“要不要等宽”（布尔 / 时间 / UUID）、“按什么比大小”（将来）。
/// 两件事分开：名字照原样显示（用户看的是库里的类型），类别只用来做渲染决策。
///
/// **认不出就是 [`ColumnKind::Unknown`]**：宁可少着色，也不能猜错——`Unknown` 的渲染
/// 与“没有类型”完全一样。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ColumnKind {
    /// 整数（`bigint` / `int4` / `Int64` / `serial` …）
    Integer,
    /// 浮点（`float8` / `double precision` / `Float64` / `real` …）
    Float,
    /// 定点小数（`numeric(38,10)` / `decimal` / `NUMBER` / `money` …）
    Decimal,
    Boolean,
    Text,
    /// 带时刻的时间戳（`timestamp` / `timestamptz` / `datetime` …）
    Timestamp,
    Date,
    Time,
    Uuid,
    Json,
    /// 数组（`text[]` / `int4[3]` / `_int4` / `array<string>`）
    ///
    /// 只表示"这一列是数组"，**元素类型不在这里判**：值文本交给
    /// [`crate::store::parse_pg_array_literal`] 拆元素（刀1），展开 UI 在刀2 / 刀3。
    Array,
    Binary,
    /// 驱动没报 / 类型名认不出（渲染与没有类型完全一致）
    #[default]
    Unknown,
}

impl ColumnKind {
    /// 从驱动 / 引擎报的类型名解析
    ///
    /// 认的是名字里的**词**而不是整串：四类库加 Arrow 的写法各不相同，而带参数
    /// （`varchar(255)`）、带后缀（`int unsigned`）、复合名（`timestamp with time zone`）
    /// 都得落进同一档。词级匹配而不是子串匹配也是**防误判**：`point` / `interval` 里
    /// 没有独立的 `int` 词，不会因为“看着像”被当成整数列。
    pub fn parse(name: &str) -> Self {
        // 数组类型名要**先于**词级解析：`text[]` 按词拆出来是 `text`，会被当成文本列；
        // `_int4` 拆出来是 `int4`，还会被判整数列（右对齐、数字格式化全错）。
        // 真值侧对应 `hasParentArrayRow` / `getDataKind() == DBPDataKind.ARRAY`
        // （`SpreadsheetPresentation.java:3191-3203`），类型档是 `DBPDataKind.ARRAY`。
        if Self::looks_like_array(name) {
            return Self::Array;
        }
        for word in name
            .trim()
            .to_ascii_lowercase()
            .split(|ch: char| !ch.is_ascii_alphanumeric())
        {
            if word.is_empty() {
                continue;
            }
            // 容器 / 结构型的**内层**类型不是这一列的语义：`Dictionary(Int32, Utf8)` 的
            // `int32` 只是编码参数，整列判 `Unknown`（否则词典编码的文本列会被右对齐）。
            if matches!(
                word,
                "dictionary"
                    | "list"
                    | "struct"
                    | "map"
                    | "union"
                    | "extension"
                    | "interval"
                    | "duration"
            ) {
                return Self::Unknown;
            }
            if let Some(kind) = Self::from_word(word) {
                return kind;
            }
        }
        Self::Unknown
    }

    /// 类型名是不是数组（只判形状，不判元素类型）
    ///
    /// 认三种写法：
    /// - 方括号后缀：`text[]` / `int4[3]` / `numeric(10,2)[]`（PG、MySQL、达梦…）；
    /// - PG 内部名：`_text` / `_int4`（前导下划线 + 内层能认出标量类型才算，`_node` 这类
    ///   自定义类型保持 `Unknown`，不硬判数组）；
    /// - 关键字写法：`array<string>` / `Array(String)` —— 走词级匹配里的 `array` 词。
    fn looks_like_array(name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        if name.ends_with(']') {
            // `类型[...]`：必须有开括号且在末尾之前（`numeric(10,2)[]` 也满足）
            let open = name.find('[').unwrap_or(name.len());
            return open + 1 < name.len();
        }
        if let Some(inner) = name.strip_prefix('_') {
            // `_int4` → 递归判内层；每层少一个下划线，天然终止
            return !inner.is_empty() && Self::parse(inner) != Self::Unknown;
        }
        false
    }

    /// 单个词 → 类别（顺序即优先级：`timestamp` / `datetime` 要先于 `date` / `time`）
    fn from_word(word: &str) -> Option<Self> {
        // 整数族：列全（`int unsigned` 这种由前一个词命中；`uint64` 是 Arrow 的无符号族）
        const INTEGER_WORDS: [&str; 25] = [
            "int",
            "int2",
            "int4",
            "int8",
            "int16",
            "int32",
            "int64",
            "int128",
            "uint",
            "uint8",
            "uint16",
            "uint32",
            "uint64",
            "integer",
            "smallint",
            "bigint",
            "tinyint",
            "mediumint",
            "serial",
            "bigserial",
            "smallserial",
            "serial2",
            "serial4",
            "serial8",
            "year",
        ];
        const TEXT_WORDS: [&str; 12] = [
            "text",
            "varchar",
            "nvarchar",
            "char",
            "nchar",
            "character",
            "string",
            "str",
            "utf8",
            "largeutf8",
            "clob",
            "citext",
        ];

        match word {
            "timestamp" | "timestamptz" | "datetime" | "datetime2" | "smalldatetime" => {
                Some(Self::Timestamp)
            }
            // `date` / `date32` / `date64`：`datetime` 已在上面拦下，不会走到这里
            w if w.starts_with("date") => Some(Self::Date),
            // `time` / `time64`（Arrow 带精度后缀）
            w if w.starts_with("time") => Some(Self::Time),
            "bool" | "boolean" => Some(Self::Boolean),
            "uuid" => Some(Self::Uuid),
            // 数组关键字写法：`array<string>` / `Array(String)`（`arena` 之类不误伤）
            "array" | "arrayof" => Some(Self::Array),
            w if w.starts_with("json") => Some(Self::Json),
            w if w.contains("binary") || w.contains("blob") || w == "bytea" || w == "bytes" => {
                Some(Self::Binary)
            }
            w if w.starts_with("decimal") || w.starts_with("numeric") => Some(Self::Decimal),
            "number" | "money" | "dec" => Some(Self::Decimal),
            w if w.starts_with("float") || w.contains("double") => Some(Self::Float),
            "real" => Some(Self::Float),
            w if INTEGER_WORDS.contains(&w) => Some(Self::Integer),
            w if TEXT_WORDS.contains(&w) || w.starts_with("varchar") || w.starts_with("char") => {
                Some(Self::Text)
            }
            _ => None,
        }
    }

    /// 是数字吗（**右对齐的判据**：个位对齐才看得出一列的数量级差）
    pub fn is_numeric(self) -> bool {
        matches!(self, Self::Integer | Self::Float | Self::Decimal)
    }

    /// 要不要用等宽字体渲染
    ///
    /// 这几类的**字形**靠等宽才对得整齐：`true` / `false`（同列落在同一个位置）、时间戳的
    /// 日期部分、UUID 的分段。不引新依赖：字体取主题的 `mono_font_family`
    /// （主题已经按平台挑了一个装得上的等宽字体）。
    pub fn is_monospace(self) -> bool {
        matches!(
            self,
            Self::Boolean | Self::Timestamp | Self::Date | Self::Time | Self::Uuid
        )
    }
}

/// 一列的类型：驱动报的**原始名字** + 解析出的**语义类别**
///
/// 两个都留：名字进表头（用户看的是库里的类型，不是我们的枚举），类别给渲染做决策。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnType {
    /// 驱动 / 引擎报的原始类型名（表头照原样显示：`bigint` / `numeric(38,10)`）
    pub name: String,
    /// 语义类别（[`ColumnKind::parse`] 的结果；认不出 = `Unknown`）
    pub kind: ColumnKind,
}

impl ColumnType {
    /// 从驱动的类型名造一条（解析**一次**就够：列数远小于格数）
    pub fn parse(name: impl Into<String>) -> Self {
        let name = name.into();
        let kind = ColumnKind::parse(&name);
        Self { name, kind }
    }
}

/// 一次执行在结果区的完整记录（= 一个结果集）
///
/// `Eq` 不再派生：行数据是 [`Rows`]（`CellValue::Float(f64)`），浮点没有全序。
#[derive(Debug, Clone, PartialEq)]
pub struct ResultEntry {
    pub document: DocumentId,
    /// 【K6】用户原来写的那一句（首次执行时的 SQL）
    ///
    /// `sql` 会被下发改写覆盖（排序 / 筛选 / 分组都是「包一层子查询再重跑」），但「取消
    /// 排序 / 清空筛选」要能回到原句；`Replace` 换 entry 时由 `reset_with` 从旧条目继承，
    /// 所以这份只在**这条结果链**第一次执行时写一次。
    pub origin_sql: Option<String>,
    /// 实际执行的 SQL（结果区标题与历史用；结果集标签的悬停摘要也用它）
    pub sql: String,
    /// 执行耗时（毫秒，驱动给的真实值）
    pub elapsed_ms: u64,
    /// 结果是否被截断（超出驱动行数上限）
    pub truncated: bool,
    /// 写语句的真实影响行数（B5；驱动没报就是 `None`，界面不编造）
    pub affected_rows: Option<u32>,
    /// 这份结果是**在哪个连接上**跑出来的（B5 结果工具栏要显示它；`None` = 没绑定）
    pub connection: Option<String>,
    /// 【B13】这份结果是**在哪个通道上**跑出来的（标签徽标 + 切通道后标灰都读它）
    pub channel: ExecChannel,
    /// 【B5b】这一段拿满了没有（拿满 = 可能还有下一段；界面据此摆「取下一段」）
    pub has_more: bool,
    /// 【B3】本次取数**实际**生效的事实（哪一层停 / 跨页稳不稳；`Unknown` = 没走取数通道）
    ///
    /// 与 `truncated` 的分工：`truncated` 只说"结果不完整"，这里说"为什么、在哪停的"。
    pub fetch: FetchFacts,
    /// 【B10】结果集标签的自定义标题（`None` = 界面按序号给“结果 N”）
    ///
    /// 用在“这份结果横竖不是普通查询输出”的场合（执行计划 / **分析**）——
    /// 用户看到标签就知道自己在看什么，而不用去悬停摘要里找。
    pub title: Option<String>,
    /// 【B15】这份结果是**本地 DuckDB 分析**的产物
    ///
    /// 为什么要有这个标记：分析结果基于**当时那份已抓到的行**，重跑它的 SQL 没有意义
    /// （临时表早就不在了）——界面据此**不摆「⟳ 刷新」**，而不是摆一个点了就错的按钮。
    pub analysis: bool,
    /// 【B15】血缘摘要：这份数据是**怎么来的**（原查询 / 下发筛选 / 排序下发 / 取下一段 / 本地分析）
    ///
    /// 原型 §2.4 要求结果集携带来源摘要：进到第三份结果后，用户得能看出哪份是重查、
    /// 哪份是本地分析（只靠标签序号是看不出来的）。界面在有自定义标题时用标题（执行计划 / 分析）。
    pub lineage: Option<String>,
    /// 【A2】这份结果的「形成方式」原料：刷新（⟳）时按它重查，**保持形态**
    ///
    /// 下发筛选 / 排序下发的结果集，其 `sql` 仍是**原 SQL**（改写发生在执行器里，
    /// 回填不拿改写后的语句）——不记原料的话，「⟳ 刷新」会退回全量原始查询，
    /// 用户看着筛选结果点刷新却丢了筛选。`None` = 普通执行（刷新 = 原 SQL 重跑）。
    pub pushdown: Option<Pushdown>,
    /// 【T2a-2】行标识：这份结果来源表的主键列（探测结果；`None` = 未探测 / 探测不到）
    ///
    /// 两条不变式：
    /// - `None` = 没探测到 → 判据层（`result_editable` 的 `NoRowKey`）把整份结果**置为只读**，
    ///   不编造行标识（写回靠主键 WHERE 定位行，猜一个键就是改错行的风险）；
    /// - `Some(vec![])` 不会出现：探测不到主键直接 `None`（有主键才有 `Some`）。
    ///   探测经宿主导航缓存（`CompletionPort::primary_key`，内存读），失败结果 / 写语句
    ///   （没有可编辑的行）不探测。
    pub key_columns: Option<Vec<String>>,
    /// 列名（失败时为空）
    pub columns: Vec<String>,
    /// 行数据（typed、分页、可共享，见 [`Rows`]；失败时为空）
    ///
    /// 为什么不是 `Vec<Vec<String>>`：值语义容器每层都要克隆（每次同步整集复制）；
    /// [`Rows`] 用不可变页 + `Arc` 快照，克隆是 O(1)，追加只推入新页。NULL 在类型上
    /// 就是 `CellValue::Null`（与字面 `"NULL"` 的文本不同形）；历史回执仍可能只给文本
    /// 矩阵，那种入口（[`ResultEntry::success`]）按 `CellValue::Text` 收，真值照旧读位图。
    /// 行数据来源（D1a-2c：内存分页档 / 落表窗口档，二选一，不留第二份）
    ///
    /// 为什么不是 `Rows`：超过 96 MiB 的 typed 结果留在 Rust 堆里会到 GB 级；落表档把行
    /// 放进本地 DuckDB 的结果集表（`rds_tmp`，无前缀），Rust 侧只保留可见窗口（[`super::WindowCache`]）。
    /// 两档共用 [`RowSource`] 的读口（`window` / `rows_at` / `cell_value`），调用方不必分支。
    pub source: RowSource,
    /// 落表失败 / 未落盘的降级原因（`None` = 正常；状态栏显示一次，不重复弹）
    ///
    /// 落表是优化手段而不是正确性前提：磁盘满 / 扩展缺失都回退内存，结果集仍然可用。
    pub spill_degraded: Option<String>,
    /// 逐格 NULL 真值（来自驱动回执的 Arrow validity 位；`Unknown` = 没真值来源）
    ///
    /// `rows` 现在已是 typed（`CellValue::Null` 本身即 NULL），位图为**文本矩阵回执**保留：
    /// 那种入口只能给出字面 `"NULL"`，分不出「SQL NULL」与「内容就是 NULL 的字符串」。
    /// 两条来源都走 [`ResultEntry::is_null`]，调用方不必区分。
    pub nulls: NullBits,
    /// **每列的类型**（与 `columns` 同序；失败时为空）
    ///
    /// 两条不变式：
    /// - **空 vec = 驱动没报类型**（今天所有真实结果都是这一档）→ 界面按“无类型”渲染，
    ///   行为与没有这个字段时**完全一致**；
    /// - 非空时**与 `columns` 等长**，这一列没报就是 `None`（[`ResultEntry::with_column_types`] 保证）。
    pub column_types: Vec<Option<ColumnType>>,
    /// 【P1】**每列的元数据注释**（血缘 + 表列元数据；与 `columns` 同序；失败时为空）
    ///
    /// 两条不变式：
    /// - **空 vec = 宿主没报注释**（未接注释端口 / 表达式列）→ 表头只画列名，与今天一致；
    /// - 非空时**与 `columns` 等长**，这一列没注释就是 `None`（[`ResultEntry::with_column_annotations`] 保证）。
    pub column_annotations: Vec<Option<ColumnAnnotation>>,
    /// 失败原因；`None` = 成功
    pub error: Option<String>,
}

impl ResultEntry {
    /// 这份结果能不能做「洞察此列」（列头右键的入口只在这时为真）
    ///
    /// 三条要满足：
    /// - 成功（失败的结果没有可分析的列）
    /// - 有列（写语句 / DDL 的结论是影响行数，没有列）
    /// - SQL 是**只读查询**：口径与引擎一致（用 `SqlEngine` 的语句分类，不自写判断），
    ///   避免把 INSERT / DDL 重放一遍
    ///
    /// **连接不在这里管**：文档可以未绑定（执行时跟随当前活动连接），而“活动连接是谁”
    /// 只有执行器知道（`QueryRunner::active_connection`）——那一半由面板合起来判定。
    pub fn can_insight_column(&self) -> bool {
        self.error.is_none() && !self.columns.is_empty() && Self::is_read_only_query(&self.sql)
    }

    /// SQL 是不是只读查询（走引擎的语句分类：口径只此一处）
    /// 这条结果是不是只读查询（导出全量时可安全重执行；写语句不行）。
    pub fn is_read_only(&self) -> bool {
        Self::is_read_only_query(&self.sql)
    }

    fn is_read_only_query(sql: &str) -> bool {
        let (statement_type, _normalized) =
            engine::SqlEngine::parse_and_route(sql, engine::SqlDialect::Ansi);
        matches!(statement_type, engine::SqlStatementType::Select)
    }

    /// 成功的执行结果（行数据是文本矩阵：历史回执 / 测试夹具入口）
    ///
    /// 只给文本的回执分不出「SQL NULL」与「内容就是 `NULL` 的字符串」，真值仍由 `with_nulls`
    /// 的位图补；typed 回执请直接走 [`ResultEntry::success_cells`]，省去这一层转换。
    pub fn success(
        document: DocumentId,
        sql: String,
        elapsed_ms: u64,
        truncated: bool,
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    ) -> Self {
        Self::success_cells(document, sql, elapsed_ms, truncated, columns, rows.into())
    }

    /// 成功的执行结果（行数据已是 typed 的 [`Rows`]）
    pub fn success_cells(
        document: DocumentId,
        sql: String,
        elapsed_ms: u64,
        truncated: bool,
        columns: Vec<String>,
        rows: Rows,
    ) -> Self {
        Self {
            document,
            // 【K6】原句留底：下发排序/筛选会把 `sql` 改写成包了子查询的形态，取消时得回到
            // 用户最初写的那一句（`Replace` 重跑会造新 entry，继承逻辑在 `reset_with`）
            origin_sql: Some(sql.clone()),
            sql,
            elapsed_ms,
            truncated,
            affected_rows: None,
            connection: None,
            // 认不出通道时按源库算（默认档；真实通道由 `entry_from` 从结论里带上）
            channel: ExecChannel::default(),
            // 一次拿完的路径（非分段）没有“下一段”可言；分段抓取由 `has_more` 另行标
            has_more: truncated,
            // 【B3】构造时如实未知：真值由回执路径 `with_fetch` 补（不得拿声明值冒充）
            fetch: FetchFacts::default(),
            title: None,
            analysis: false,
            lineage: None,
            // 【T2a-2】主键探测在回执路径回填（`host` 的 `probe_primary_key`）：构造时如实未知
            key_columns: None,
            columns,
            source: RowSource::memory(rows),
            // 落表由收尾口替换（`try_spill`：要等列类型补齐后有真实类型才建表）
            spill_degraded: None,
            // 真值由回执路径补（`with_nulls`）：构造时如实"不知道"，退回文本判据
            nulls: NullBits::Unknown,
            // 类型由上游补（`with_column_types`）：默认空 = “没报”，渲染与今天一致
            column_types: Vec::new(),
            // 【P1】注释由回执路径补（`with_column_annotations`）：默认空 = “没报”
            column_annotations: Vec::new(),
            // 【A2】形成原料由回执路径补（`entry_from` 的 `with_pushdown`）：默认 None = 普通执行
            pushdown: None,
            error: None,
        }
    }

    /// 带上每列的类型（驱动的 `column_types` 原样给；与 `columns` 同序）
    ///
    /// - 空切片 = 驱动没报 → 保持空（不是“一列一个空类型”：界面据此区分“没报”与“报了但认不出”）；
    /// - 名字比列数少 → 缺的填 `None`；比列数多 → 多的丢掉（形状以 `columns` 为准）。
    pub fn with_column_types(mut self, names: &[String]) -> Self {
        if !names.is_empty() && !self.columns.is_empty() {
            self.column_types = (0..self.columns.len())
                .map(|index| {
                    names
                        .get(index)
                        .map(|name| name.trim())
                        .filter(|name| !name.is_empty())
                        .map(ColumnType::parse)
                })
                .collect();
        }
        self
    }

    /// 【P1】带上每列的元数据注释（宿主端口回填；与 `columns` 同序）
    ///
    /// - 空切片 = 宿主没报 → 保持空（不是“一列一个 None”：界面据此区分“没报”与“报了但没注释”）；
    /// - 注释比列数少 → 缺的填 `None`；比列数多 → 多的丢掉（形状以 `columns` 为准）。
    pub fn with_column_annotations(mut self, annotations: &[Option<ColumnAnnotation>]) -> Self {
        if !annotations.is_empty() && !self.columns.is_empty() {
            self.column_annotations = (0..self.columns.len())
                .map(|index| annotations.get(index).cloned().flatten())
                .collect();
        }
        self
    }

    /// 【T2a-2】这份结果的行定位依据：主键列里**结果集真选中的那几列**（过滤后非空才给）
    ///
    /// 为什么过滤：写回生成的 `UPDATE … WHERE key=…` 要拿**本行结果里的值**绑到键上，
    /// 结果没 SELECT 主键列（比如 `SELECT name FROM orders`）就没有可绑的值——
    /// 返回 `None`，判据层（`NoRowKey`）如实置只读，而不是生成一条定位不到行的 SQL。
    pub fn row_key(&self) -> Option<RowKey> {
        let key_columns = self.key_columns.as_deref()?;
        let present = key_columns
            .iter()
            .filter(|name| self.columns.iter().any(|column| column == *name))
            .cloned();
        RowKey::new(present)
    }

    /// 第 `col` 列（**数据列**下标）的类型；没报 / 越界 = `None`
    pub fn column_type(&self, col: usize) -> Option<&ColumnType> {
        self.column_types.get(col).and_then(Option::as_ref)
    }

    /// 第 `col` 列的语义类别（没报 = `Unknown`：渲染口径与“没有类型”一致）
    pub fn column_kind(&self, col: usize) -> ColumnKind {
        self.column_type(col)
            .map_or(ColumnKind::Unknown, |column| column.kind)
    }

    /// 带上逐格 NULL 真值（驱动回执路径从 `FactFrame::null_bits()` 拿）
    ///
    /// 空位图 / `Unknown` 都保持"不知道"，**不**把"没有 NULL 位图"理解成"都不是 NULL"。
    pub fn with_nulls(mut self, nulls: NullBits) -> Self {
        self.nulls = nulls;
        self
    }

    /// 第 `row` 行第 `col` 列这一格**是不是 SQL NULL**（不是"文本像不像 NULL"）
    ///
    /// 有真值位图就只读位图；没有（`Unknown`）才退回「文本 == [`shared::nulls::NULL_TEXT`]」
    /// 的历史判据。渲染 / 导出 / 桥接三条路径都必须走这里，别再各写 `text == "NULL"`。
    pub fn is_null(&self, row: usize, col: usize) -> bool {
        // typed 载体：`CellValue::Null` 本身就是 NULL，不必再看位图或文本
        if let Some(rows) = self.source.memory_rows() {
            if matches!(rows.cell(row, col), Some(CellValue::Null)) {
                return true;
            }
            // 文本回执的旧路径：位图知道就只读位图，不知道才退回「文本像不像 NULL」
            let text = rows.grid_text_at(row, col).unwrap_or_default();
            return self.nulls.is_null(row, col, text.as_str());
        }
        // 落表档：单行窗口取一格（不整表读回）；判据与内存档同一套
        match self.cell_value(row, col) {
            Some(CellValue::Null) => true,
            Some(value) => {
                self.nulls
                    .is_null(row, col, value.as_grid_text().as_str())
            }
            None => false,
        }
    }

    /// 带上写语句的影响行数（结果区显示「影响 N 行」；没有就不要填）
    pub fn with_affected_rows(mut self, affected_rows: Option<u32>) -> Self {
        self.affected_rows = affected_rows;
        self
    }

    /// 带上这份结果的来源连接（结果工具栏显示它；`None` = 当时没绑定连接）
    pub fn with_connection(mut self, connection: Option<String>) -> Self {
        self.connection = connection;
        self
    }

    /// 【B13】带上这份结果的来源通道（标签徽标与“切通道即失效”的标灰读它）
    pub fn with_channel(mut self, channel: ExecChannel) -> Self {
        self.channel = channel;
        self
    }

    /// 【B5b】标上“这一段拿满了没有”（「取下一段」能不能按就靠它）
    pub fn with_has_more(mut self, has_more: bool) -> Self {
        self.has_more = has_more;
        self
    }

    /// 【B3】标上本次取数实际生效的事实（状态栏据此说清"在哪停的 / 跨页稳不稳"）
    pub fn with_fetch(mut self, fetch: FetchFacts) -> Self {
        self.fetch = fetch;
        self
    }

    /// 【B15】标记为分析结果（本地 DuckDB 产物；界面据此不摆“刷新”）
    pub fn with_analysis(mut self, analysis: bool) -> Self {
        self.analysis = analysis;
        self
    }

    /// 【B15】贴血缘摘要（“原查询” / “下发筛选” / …；工具栏的来源段读它）
    pub fn with_lineage(mut self, lineage: impl Into<String>) -> Self {
        self.lineage = Some(lineage.into());
        self
    }

    /// 【A2】带上「形成方式」原料（下发筛选 / 排序下发的结果集在刷新时按它重查，
    /// 保持用户看到的形态；普通执行不填 = 刷新跑原 SQL）
    pub fn with_pushdown(mut self, pushdown: Option<Pushdown>) -> Self {
        self.pushdown = pushdown;
        self
    }

    /// 【B10】给结果集贴一个标题（如「执行计划」；不贴就是“结果 N”）
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// 失败的执行
    pub fn failure(document: DocumentId, sql: String, error: String, elapsed_ms: u64) -> Self {
        Self {
            document,
            // 失败也留原句：用户可能就着这条 SQL 改一改再跑
            origin_sql: Some(sql.clone()),
            sql,
            elapsed_ms,
            truncated: false,
            affected_rows: None,
            connection: None,
            channel: ExecChannel::default(),
            has_more: false,
            // 【B3】失败回执没有取数事实可言（`Unknown` 是如实值）
            fetch: FetchFacts::default(),
            title: None,
            analysis: false,
            lineage: None,
            key_columns: None,
            columns: Vec::new(),
            source: RowSource::memory(Rows::empty()),
            // 失败结果没有落表这回事
            spill_degraded: None,
            // 失败结果没有格可判：如实"不知道"（也不会有人去读它）
            nulls: NullBits::Unknown,
            column_types: Vec::new(),
            // 【P1】失败结果没有列可注释，如实空着
            column_annotations: Vec::new(),
            // 【A2】失败结果没有可保持的形态（不能重查），同样如实 None
            pushdown: None,
            error: Some(error),
        }
    }

    /// 这份结果还能不能取下一段（原型 §2.4 的 ⑦：分页 / 取下一段）
    pub fn can_fetch_more(&self) -> bool {
        self.error.is_none() && self.has_more
    }

    /// 【B5b】这一段还能不能接在这份结果后面（列形状一致 / 这一份本身是成功的）
    ///
    /// 判据单独拿出来是为了**先判后搬**：形状对不上就不该先把整段行拷一遍再发现接不上，
    /// 对得上则可以直接把行**移**过来（10 万行 × N 列的深拷贝省在“取下一段”这条路上）。
    pub fn accepts_columns(&self, columns: &[String]) -> bool {
        self.error.is_none() && self.columns == columns
    }

    /// 【B5b】把新抓到的这一段接在后面（取下一段；文本矩阵入口）
    ///
    /// 调用方必须先过 [`ResultEntry::accepts_columns`]（形状不一致时这句会写进错的行形状里）。
    /// 行按**移动**接收（不拷贝）；耗时取**累加**（抓取这份结果总共花了多久）；`has_more`
    /// 以最后一段为准。typed 回执直接用 [`ResultEntry::append_row_matrix`]。
    pub fn append_rows(
        &mut self,
        rows: Vec<Vec<String>>,
        elapsed_ms: u64,
        has_more: bool,
        owner: &str,
    ) {
        self.append_row_matrix(rows.into(), elapsed_ms, has_more, owner);
    }

    /// 【B5b】把新抓到的这一段接在后面（行数据已是 typed）
    ///
    /// 追加**只推入新页**：已抓到的页一个字节不动（快照仍然看得见旧值），
    /// 外层指针表在最坏情况下复制一次（页级，几 KB）。
    ///
    /// 【K10a】`owner` 只在「累计估算越过预算、需要就地切档」时用到（建表的归属）；
    /// 正常追加不碰它。切档失败不改 `has_more`：行已经在内存里，用户还能继续取。
    pub fn append_row_matrix(&mut self, rows: Rows, elapsed_ms: u64, has_more: bool, owner: &str) {
        // 先取新段的 NULL 真值，再整体搬页（`append_rows` 零复制，不物化回 Vec）
        let added_nulls = rows.null_bits();
        // 切档要按驱动声明的类型建表；类型还没补齐时传空（= 这一轮不切档）
        let types = if self.has_all_column_types() {
            self.spill_types()
        } else {
            Vec::new()
        };
        match self
            .source
            .append(rows, &self.columns, &types, owner)
        {
            Ok(None) => {}
            // 想切档但没切成：**行已经在内存档里了**，照常合并 NULL / 推进 `has_more`，
            // 只把原因记到状态栏可读的位置（不能 return，否则新段的 NULL 位图会丢）
            Ok(Some(reason)) => {
                self.spill_degraded = Some(reason);
            }
            Err(error) => {
                // 落表档追加失败：已灌入的行已计入 `len`（见 `RowSource::append`），
                // 这里只把原因记到状态栏可读的位置，`has_more` 不改——用户还能再点一次取段
                self.spill_degraded = Some(format!("取下一段未落盘：{error}"));
                return;
            }
        }
        self.merge_nulls(added_nulls);
        self.elapsed_ms = self.elapsed_ms.saturating_add(elapsed_ms);
        self.has_more = has_more;
    }

    /// 追加后合并逐格 NULL 真值：两段都是同形状 `Exact` 才直接拼位；否则重扫整份。
    ///
    /// 为什么必须合并：typed 行里的 NULL 是 `CellValue::Null`，文本口径是空串；位图一旦
    /// 只覆盖第一段，后段的 NULL 在导出 / 分析桥接（它们只拿文本 + 位图）就会被当成空串。
    fn merge_nulls(&mut self, added: NullBits) {
        if let (
            NullBits::Exact {
                cols: left_cols,
                bits: left,
            },
            NullBits::Exact {
                cols: added_cols,
                bits: added,
            },
        ) = (&self.nulls, &added)
            && left_cols == added_cols {
                let mut bits = Vec::with_capacity(left.len() + added.len());
                bits.extend_from_slice(left);
                bits.extend_from_slice(added);
                self.nulls = NullBits::Exact {
                    cols: *left_cols,
                    bits: Arc::from(bits),
                };
                return;
            }
        // 旧位图 Unknown（历史文本回执）或列形状对不上：以当前整份为准重扫一次
        // （落表档要整表读回，只在这次追加的形状对不上时发生——正常路径走上面的位拼接）
        self.nulls = match self.source.materialize() {
            Ok(rows) => rows.null_bits(),
            Err(_) => NullBits::Unknown,
        };
    }

    /// 这一份原本没带类型、而新的一段带来了就补上（**只在真缺时补**，不覆盖已有的）
    ///
    /// 为什么是“补”而不是“换”：类型是**列**的属性，分段抓取的每一段列形状都相同
    /// （[`ResultEntry::accepts_columns`]），后一段的类型不会比前一段更权威。
    pub(crate) fn adopt_column_types(&mut self, types: Vec<Option<ColumnType>>) {
        if self.column_types.is_empty() && !types.is_empty() {
            self.column_types = types;
        }
    }

    /// 行数据来源（两档共用读口；调用方按 `is_spilled()` 决定要不要走窗口）
    pub fn source(&self) -> &RowSource {
        &self.source
    }

    /// 内存档的整份行；落表档返回 `None`。
    ///
    /// **只在"确定是内存档"的路径上用它**（网格整份灌数、测试夹具）。落表档要行数据，
    /// 走 [`Self::window`] / [`Self::rows_at`] / [`Self::cell_value`]；整份要就用
    /// [`Self::materialized_rows`] 并明确那是边界物化。
    pub fn memory_rows(&self) -> Option<&Rows> {
        self.source.memory_rows()
    }

    /// 测试夹具专用：整份行（内存档拿引用计数 clone；落表档整表读回，读不出来直接 panic）。
    ///
    /// 生产代码不要用它——落表档的整份读回是 O(n) IO，见 [`Self::materialized_rows`] 的说明。
    #[cfg(test)]
    pub fn rows_for_test(&self) -> Rows {
        self.materialized_rows().expect("测试夹具读不出行")
    }

    /// 取 `[start, start+len)` 的拥有副本（两档一致；越界截断）
    pub fn window(&self, start: usize, len: usize) -> Result<Vec<super::rows::Row>, ::shared::error::CoreError> {
        self.source.window(start, len)
    }

    /// 按任意数据行号列表取行（sorted / filtered 视图）
    pub fn rows_at(
        &self,
        ids: &[usize],
    ) -> Result<Vec<Option<super::rows::Row>>, ::shared::error::CoreError> {
        self.source.rows_at(ids)
    }

    /// 一格（**拥有值**）：内存档直接克隆，落表档取单行窗口。值查看 / 复制 / 写回读原值用它
    pub fn cell_value(&self, row: usize, column: usize) -> Option<CellValue> {
        match self.source.memory_rows() {
            Some(rows) => rows.cell_value(row, column),
            None => self
                .source
                .window(row, 1)
                .ok()
                .and_then(|mut window| window.pop())
                .and_then(|cells| cells.get(column).cloned()),
        }
    }

    /// 一格的**网格文本**（NULL 落字面 `NULL`）：两档一致
    pub fn grid_text_at(&self, row: usize, column: usize) -> Option<String> {
        match self.source.memory_rows() {
            Some(rows) => rows.grid_text_at(row, column),
            None => self.cell_value(row, column).map(|value| value.as_grid_text()),
        }
    }

    /// 一行按**复制 / 导出口径**物化（NULL 是空串；边界动作）
    pub fn row_text(&self, row: usize) -> Option<Vec<String>> {
        match self.source.memory_rows() {
            Some(rows) => rows.row_text(row),
            None => self
                .source
                .window(row, 1)
                .ok()
                .and_then(|mut window| window.pop())
                .map(|cells| cells.iter().map(CellValue::as_text).collect()),
        }
    }

    /// 整份行按边界口径物化（导出 / 剪贴板 / 洞察这类一次性动作）
    ///
    /// 落表档会把整表读回 Rust——**这是一次边界物化**，不要在渲染 / 分页路径上调。
    pub fn materialized_rows(&self) -> Result<Rows, ::shared::error::CoreError> {
        self.source.materialize()
    }

    /// **落表收尾口**：估算超过阈值就把内存行搬进本地 DuckDB 表，Rust 侧只留窗口。
    ///
    /// 调用时机：列类型 / NULL 位图都补齐之后（建表要用真实类型；先建表会退化成全 VARCHAR，
    /// 回读就把 DECIMAL / 时间 / BLOB 全丢了）。失败回退内存并把原因记进
    /// [`Self::spill_degraded`]，结果集保持可用。
    pub fn try_spill(&mut self, owner: &str) {
        self.try_spill_with_limit(owner, RowSource::SPILL_THRESHOLD_BYTES);
    }

    /// **认领一份已经落好的表**（K5：执行端口取数收尾时按阈值落的，不在面板里搬）
    ///
    /// 与 [`Self::try_spill`] 的分工：那条是"内存里已经有了，超阈值才搬"；这条是"数据
    /// 从来没进过内存"，面板只把 `RowSource` 指过去。调用方须保证表真的存在且列序一致。
    pub fn adopt_spill(&mut self, table: impl Into<String>, rows: usize) {
        let spill = engine::analysis::result_set::ResultSpill::adopt(table, self.columns.clone());
        self.source = RowSource::spilled(spill, rows, 0);
        // 认领成功没有降级原因：`spill_degraded` 只在"想落表但失败"时才有话说
        self.spill_degraded = None;
    }

    /// 阈值可注入口（测试用：不真的造 96 MiB 数据）
    fn try_spill_with_limit(&mut self, owner: &str, limit: usize) {
        if self.source.is_spilled() || self.columns.is_empty() {
            return;
        }
        let Some(rows) = self.source.memory_rows().cloned() else {
            return;
        };
        let types = self.spill_types();
        let (source, reason) = RowSource::for_entry_with_limit(rows, &self.columns, &types, owner, limit);
        self.source = source;
        self.spill_degraded = reason;
    }

    /// 建表用的列类型（驱动原话名，按列序；某列没有类型信息时按 `VARCHAR` 兜底）
    ///
    /// 与 `try_spill_with_limit` / `append_row_matrix` 共用同一口径：落表建表要的是
    /// 「驱动声明的名字」，不是 UI 的列种类（K10b 口径）。
    fn spill_types(&self) -> Vec<String> {
        (0..self.columns.len())
            .map(|index| {
                self.column_type(index)
                    .map(|column| column.name.clone())
                    .unwrap_or_else(|| "VARCHAR".to_string())
            })
            .collect()
    }

    /// 列类型是否**全都已知**（驱动报过类型）
    ///
    /// 只要有一列不知道就不该惰性切档：按 `VARCHAR` 兜底建表会把那列的真实类型
    /// （DECIMAL / 时间 / BLOB）永久写成文本，回读即失真。类型通常在执行回执里就补齐，
    /// 缺的情况是历史上「只有文本行」的回执——那种结果等下一段再判，不抢着建表。
    fn has_all_column_types(&self) -> bool {
        !self.columns.is_empty()
            && (0..self.columns.len()).all(|index| self.column_type(index).is_some())
    }

    /// 结果行数（真实值：来自行数据，不读驱动的 `total_rows` 字段，见架构 §12 #21）
    pub fn row_count(&self) -> usize {
        self.source.len()
    }

    /// 【T2a】提交成功后把这一格的新值写进行数据（**本地面应用**）
    ///
    /// 与"重查刷新"的区别：本地应用不丢排序 / 筛选 / 选中，且回执已确认落库成功。
    /// 行 / 列越界返回 `false`（调用方应已校验过；宁可不改也不改错行）。
    /// 只复制**那一页**：同一份数据在其他视图里的旧快照不受影响。
    pub fn apply_cell(&mut self, row: usize, column: usize, value: impl Into<String>) -> bool {
        match &mut self.source {
            RowSource::Memory(rows) => rows.set_cell(row, column, CellValue::Text(value.into())),
            // 落表档的本地写回走编辑 overlay（delegate.edits），不改安全基线；
            // 这里如实回绝，免得"改了但显示没变"的假成功
            RowSource::Spill { .. } => false,
        }
    }

    /// 是否可渲染成网格（成功且有列）
    pub fn has_grid(&self) -> bool {
        self.error.is_none() && !self.columns.is_empty()
    }

    /// 是不是失败的结果集（结果集标签的 `danger` 点用它）
    pub fn failed(&self) -> bool {
        self.error.is_some()
    }

    /// 是不是「只有影响行数、没有结果集」的写语句（结果区要换成一句文案）
    pub fn affects_rows_only(&self) -> bool {
        self.error.is_none() && self.columns.is_empty() && self.affected_rows.is_some()
    }

    /// 结果集文本（TSV：表头一行 + 每行一条；复制到剪贴板用）
    ///
    /// 逐格转义走 `shared::string::tsv_cell`（制表符 / 换行 / 双引号才包裹并双写内部引号）
    /// ——不转义的话带制表符的值会把列错开（Excel / DBeaver 都按这个写法读）。
    /// 这份规则**只有 shared 一份实现**：结果网格的右键复制与 mock 预览取样都调它。
    ///
    /// 导出的是**已抓到的行**（被截断的那份就只有前若干行）；没有网格时返回空串
    /// （调用方应先看 [`ResultEntry::has_grid`]）。其余导出格式属 B7（`persist.rs`）。
    pub fn to_tsv(&self) -> String {
        if self.columns.is_empty() {
            return String::new();
        }
        let mut text = tsv_row(&self.columns);
        // 两档同一读口：内存档一次给整段（页共享），落表档按窗口顺序读回（边界物化）
        let total = self.row_count();
        let mut start = 0usize;
        while start < total {
            let take = WINDOW_ROWS.min(total - start);
            let Ok(window) = self.window(start, take) else {
                break;
            };
            for cells in &window {
                let row: Vec<String> = cells.iter().map(CellValue::as_text).collect();
                text.push('\n');
                text.push_str(&tsv_row(&row));
            }
            start += take;
        }
        text
    }

    /// 结果区状态行（真实值，无占位文案）
    pub fn summary(&self) -> String {
        if let Some(error) = &self.error {
            return format!("执行失败：{error}");
        }
        // 写语句没有结果集，只能报影响行数（B5）
        if let Some(affected) = self.affected_rows {
            let mut text = format!("影响 {affected} 行 · {} ms", self.elapsed_ms);
            if self.truncated {
                text.push_str(" · 已截断");
            }
            return text;
        }
        let mut text = format!(
            "{} 行 × {} 列 · {} ms",
            self.row_count(),
            self.columns.len(),
            self.elapsed_ms
        );
        if self.truncated {
            text.push_str(" · 已截断");
        }
        text
    }
}

#[cfg(test)]
mod tests {
    // 安全模式：显式列举（避免与 gpui-kit 测试宏冲突）
    use super::{ColumnKind, ResultEntry, RowSource, Rows};
    use ::cell::CellValue;
    use workbench_shell::model::DocumentId;

    /// 【D1a-2c】落表档与内存档的读口必须一致：行数 / 网格文本 / TSV 导出
    ///
    /// 阈值压到 1 B 强制走落表（生产阈值 96 MiB，测试不真造那么大）；落表失败时
    /// `spill_degraded` 会带原因、档位仍是内存——两种情况都从同一个读口读。
    #[test]
    fn spilled_entry_reads_the_same_values_as_memory() {
        let mut entry = ResultEntry::success(
            DocumentId::new("doc"),
            "select a, b from t".to_string(),
            1,
            false,
            vec!["a".to_string(), "b".to_string()],
            vec![
                vec!["1".to_string(), "甲".to_string()],
                vec!["NULL".to_string(), "".to_string()],
                vec!["3".to_string(), "丙".to_string()],
            ],
        );
        let read = |entry: &ResultEntry| -> Vec<Option<String>> {
            (0..entry.row_count())
                .flat_map(|row| (0..2).map(move |col| (row, col)))
                .map(|(row, col)| entry.grid_text_at(row, col))
                .collect()
        };
        let before = read(&entry);
        let tsv_before = entry.to_tsv();
        assert!(!entry.source().is_spilled(), "阈值内不搬表（行为零变化）");

        entry.try_spill_with_limit("doc", 1);
        assert!(
            entry.source().is_spilled() || entry.spill_degraded.is_some(),
            "超过阈值必须落表，失败要留降级原因"
        );
        assert_eq!(entry.row_count(), 3);
        if entry.source().is_spilled() {
            assert_eq!(read(&entry), before, "两档读出来的网格文本必须一致");
            assert_eq!(entry.to_tsv(), tsv_before, "文本档导出口径也要一致");
            assert_eq!(entry.window(1, 1).expect("窗口读取").len(), 1);
        }
    }
    fn entry(document: &str, sql: &str, rows: usize) -> ResultEntry {        ResultEntry::success(
            DocumentId::new(document),
            sql.to_string(),
            12,
            false,
            vec!["n".to_string()],
            (0..rows).map(|i| vec![i.to_string()]).collect(),
        )
    }

    /// 【C8a】`is_null` 读真值位图，不信文本：
    /// 一格文本是 `"NULL"` 但驱动说它是**字符串**（位图中的 false）→ 不是 NULL；
    /// 一位图说这一格是 NULL、文本却因为被改写成了别的（如 `""`）→ 仍是 NULL。
    #[test]
    fn is_null_reads_the_bitmap_instead_of_the_text() {
        use ::shared::NullBits;

        // 两格：第 0 格是字符串 "NULL"（不是 NULL），第 1 格是真 NULL
        let entry = ResultEntry::success(
            DocumentId::new("doc"),
            "select a, b from t".to_string(),
            1,
            false,
            vec!["a".to_string(), "b".to_string()],
            vec![vec!["NULL".to_string(), "NULL".to_string()]],
        );
        // 只有文本：判据退化成"看起来像 NULL"，两格都算（历史行为）
        assert!(entry.is_null(0, 0));
        assert!(entry.is_null(0, 1));

        let exact = NullBits::Exact {
            cols: 2,
            bits: ::std::sync::Arc::from(vec![false, true]),
        };
        let entry = entry.with_nulls(exact);
        assert!(!entry.is_null(0, 0), "驱动说第 0 格是字符串 \"NULL\"");
        assert!(entry.is_null(0, 1), "驱动说第 1 格是真 NULL");

        // 越界（行/列都在结果外）：退回文本判据，不 panic、不借位
        assert!(!entry.is_null(9, 9), "越界格没有文本，也就不算 NULL");
    }

    /// 追加一段后，NULL 位图必须覆盖**两段**：后段的真 NULL 不能被当成空串
    #[test]
    fn appending_rows_extends_null_bits_to_the_new_segment() {
        let mut entry = entry("doc-1", "select id, note from t", 1);
        entry.columns = vec!["id".to_string(), "note".to_string()];
        entry.source = RowSource::memory(Rows::from_matrix(vec![vec![
            CellValue::Int(1),
            CellValue::Null,
        ]]));
        entry.nulls = entry.memory_rows().expect("内存档").null_bits();

        let more = Rows::from_matrix(vec![
            vec![CellValue::Int(2), CellValue::Text("x".to_string())],
            vec![CellValue::Int(3), CellValue::Null],
        ]);
        entry.append_row_matrix(more, 5, false, "doc-1");

        assert!(entry.is_null(0, 1), "首段的真 NULL 仍算 NULL");
        assert!(!entry.is_null(1, 1), "文本 x 不是 NULL");
        assert!(entry.is_null(2, 1), "追加段的真 NULL 必须被位图覆盖");
    }

    /// 【T2a-2】`row_key`：主键列里只留**结果真选中的列**；没探测 / 键列不在结果里 = `None`
    #[test]
    fn row_key_keeps_only_present_key_columns() {        let mut entry = entry("doc-1", "select id, name from orders", 1);
        entry.columns = vec!["id".to_string(), "name".to_string()];

        // 未探测（构造默认）：没有行定位依据 → None（判据 NoRowKey 置只读）
        assert_eq!(entry.row_key(), None, "没探测 = None，不猜键");

        // 探测出主键：结果里有该列 → Some
        entry.key_columns = Some(vec!["id".to_string()]);
        assert_eq!(
            entry.row_key(),
            Some(crate::export::RowKey::single("id")),
            "主键列在结果里 → 行标识成立"
        );

        // 复合键：都选中才算（AND 顺序 = 探测顺序）
        entry.key_columns = Some(vec!["a".to_string(), "id".to_string()]);
        assert_eq!(
            entry.row_key().map(|key| key.columns().to_vec()),
            Some(vec!["id".to_string()]),
            "结果里没有的键列（a）被过滤掉；只剩 id 仍可定位行"
        );

        // 结果没 SELECT 主键（select name）→ None（写回没有可绑定的值）
        entry.columns = vec!["name".to_string()];
        assert_eq!(
            entry.row_key(),
            None,
            "键列不在结果里 = 无法生成 WHERE 绑定"
        );

        // 探测到“空主键”不出现（约定 Some(vec![]) 不产生）——防御断言
        entry.columns = vec!["id".to_string()];
        entry.key_columns = Some(vec![]);
        assert_eq!(entry.row_key(), None);
    }

    /// 【M8】「洞察此列」的入场条件：四条全满足才给入口。
    ///
    /// 为什么写死到谓词级：这个入口会**重跑用户的 SQL**（带 LIMIT 取样），所以
    /// “能不能重放”的判据不能各写一份——门店、菜单、面板三处读的都是它。
    #[test]
    fn can_insight_column_requires_success_columns_connection_and_a_select() {
        let bound = |sql: &str| {
            let mut entry = entry("doc-1", sql, 3);
            entry.connection = Some("G_1".to_string());
            entry
        };

        assert!(
            bound("select id, amount from orders").can_insight_column(),
            "成功 + 有列 + 绑连接 + 只读查询：给入口"
        );
        assert!(
            bound("WITH t AS (SELECT 1 AS n) SELECT n FROM t").can_insight_column(),
            "CTE 也是只读查询"
        );

        assert!(
            !bound("insert into orders values (1)").can_insight_column(),
            "写语句不给入口：不能把用户的写语句重放一遍"
        );
        assert!(
            !bound("drop table orders").can_insight_column(),
            "DDL 更不给"
        );

        let mut unbound = entry("doc-1", "select 1", 3);
        unbound.connection = None;
        assert!(
            unbound.can_insight_column(),
            "未绑定连接也可以（执行时跟随当前活动连接）——连接由面板/执行器合起来判定"
        );
        assert!(
            !ResultEntry::is_read_only_query("update t set n = 1"),
            "写语句依旧不给"
        );

        let mut failed = bound("select 1");
        failed.error = Some("boom".to_string());
        assert!(!failed.can_insight_column(), "失败的结果没有可分析的列");

        let mut no_columns = bound("select 1");
        no_columns.columns.clear();
        assert!(!no_columns.can_insight_column(), "没有列就没有“此列”");
    }

    #[test]
    fn summary_reports_real_numbers_only() {
        let mut entry = entry("doc-1", "select 1", 4);
        entry.elapsed_ms = 9;
        assert_eq!(entry.summary(), "4 行 × 1 列 · 9 ms");

        entry.truncated = true;
        assert!(entry.summary().contains("已截断"), "{}", entry.summary());
    }

    /// 写语句：状态行报影响行数，不当成「0 行 0 列」的结果集
    #[test]
    fn writes_report_affected_rows_instead_of_a_grid() {
        let entry = ResultEntry::success(
            DocumentId::new("doc-1"),
            "insert into t values (1)".to_string(),
            7,
            false,
            Vec::new(),
            Vec::new(),
        )
        .with_affected_rows(Some(3));

        assert!(entry.affects_rows_only(), "只有影响行数");
        assert!(!entry.has_grid(), "写语句没结果集");
        assert_eq!(entry.summary(), "影响 3 行 · 7 ms");
    }

    /// 复制成 TSV：表头 + 行；制表符 / 换行 / 引号要转义（不转义会把列错开）
    #[test]
    fn tsv_quotes_cells_that_would_break_the_shape() {
        let mut entry = entry("doc-1", "select 1", 0);
        entry.columns = vec!["id".to_string(), "note".to_string()];
        entry.source = RowSource::memory(
            vec![
                vec!["1".to_string(), "plain".to_string()],
                vec!["2".to_string(), "two\tcells".to_string()],
                vec!["3".to_string(), "line\nbreak".to_string()],
                vec!["4".to_string(), "say \"hi\"".to_string()],
            ]
            .into(),
        );
        assert_eq!(
            entry.to_tsv(),
            "id\tnote\n1\tplain\n2\t\"two\tcells\"\n3\t\"line\nbreak\"\n4\t\"say \"\"hi\"\"\""
        );
    }

    /// 没有网格就没有可复制的文本（空串，不是一行空表头）
    #[test]
    fn tsv_is_empty_without_a_grid() {
        let failed = ResultEntry::failure(
            DocumentId::new("doc-1"),
            "select boom".to_string(),
            "驱动报错：boom".to_string(),
            3,
        );
        assert_eq!(failed.to_tsv(), "");

        let write = ResultEntry::success(
            DocumentId::new("doc-1"),
            "delete from t".to_string(),
            1,
            false,
            Vec::new(),
            Vec::new(),
        )
        .with_affected_rows(Some(0));
        assert_eq!(write.to_tsv(), "");
    }

    /// 影响行数与来源连接都是"有就给、没就不填"的真值
    #[test]
    fn affected_rows_and_connection_are_optional_truth() {
        let plain = entry("doc-1", "select 1", 1);
        assert_eq!(plain.affected_rows, None);
        assert_eq!(plain.connection, None);

        let tagged = entry("doc-1", "select 1", 1)
            .with_affected_rows(Some(0))
            .with_connection(Some("conn-1".to_string()));
        assert_eq!(tagged.affected_rows, Some(0), "零行也是真值，不等于没有");
        assert_eq!(tagged.connection.as_deref(), Some("conn-1"));
    }

    /// 列类型：驱动报的类型名 → 语义类别（表驱动）
    ///
    /// 名字是**方言**的：四类库加 Arrow 的写法各不相同（`bigint` / `Int64` /
    /// `numeric(38,10)` / `timestamp with time zone`），而认不出来时必须回到 `Unknown`
    /// ——宁可少着色，不能猜错（猜错就是错位与错字体）。
    #[test]
    fn column_kinds_follow_the_driver_type_names() {
        let cases: &[(&str, ColumnKind)] = &[
            ("bigint", ColumnKind::Integer),
            ("int4", ColumnKind::Integer),
            ("Int64", ColumnKind::Integer),
            ("int unsigned", ColumnKind::Integer),
            ("serial", ColumnKind::Integer),
            ("UInt32", ColumnKind::Integer),
            ("numeric(38,10)", ColumnKind::Decimal),
            ("DECIMAL(18,2)", ColumnKind::Decimal),
            ("NUMBER(38,0)", ColumnKind::Decimal),
            ("money", ColumnKind::Decimal),
            ("float8", ColumnKind::Float),
            ("double precision", ColumnKind::Float),
            ("Float64", ColumnKind::Float),
            ("real", ColumnKind::Float),
            ("bool", ColumnKind::Boolean),
            ("BOOLEAN", ColumnKind::Boolean),
            ("varchar(255)", ColumnKind::Text),
            ("character varying", ColumnKind::Text),
            ("Utf8", ColumnKind::Text),
            ("LargeUtf8", ColumnKind::Text),
            ("timestamp with time zone", ColumnKind::Timestamp),
            ("timestamp without time zone", ColumnKind::Timestamp),
            ("TIMESTAMP(6)", ColumnKind::Timestamp),
            ("timestamptz", ColumnKind::Timestamp),
            ("datetime", ColumnKind::Timestamp),
            ("date", ColumnKind::Date),
            ("Date32", ColumnKind::Date),
            ("time", ColumnKind::Time),
            ("Time64(Nanosecond)", ColumnKind::Time),
            ("uuid", ColumnKind::Uuid),
            ("jsonb", ColumnKind::Json),
            // 数组（刀1）：方括号后缀 / PG 内部名 / 关键字写法三种命名都要落进 Array
            ("text[]", ColumnKind::Array),
            ("int4[]", ColumnKind::Array),
            ("int4[3]", ColumnKind::Array),
            ("numeric(10,2)[]", ColumnKind::Array),
            ("varchar(255)[]", ColumnKind::Array),
            ("jsonb[]", ColumnKind::Array),
            ("_int4", ColumnKind::Array),
            ("_text", ColumnKind::Array),
            ("array<string>", ColumnKind::Array),
            ("Array(String)", ColumnKind::Array),
            // 前导下划线但内层认不出：不是数组（PG 的自定义类型也这样命名）
            ("_node", ColumnKind::Unknown),
            ("bytea", ColumnKind::Binary),
            ("LargeBinary", ColumnKind::Binary),
            ("VARBINARY(16)", ColumnKind::Binary),
            // 认不出就是 Unknown：`point` / `interval` 里没有独立的 int 词，不能“看着像”就当成整数
            ("point", ColumnKind::Unknown),
            ("interval", ColumnKind::Unknown),
            ("oid", ColumnKind::Unknown),
            ("", ColumnKind::Unknown),
            ("   ", ColumnKind::Unknown),
            // 容器型的内层类型不是这一列的语义（词典编码的文本列不该被右对齐）
            ("Dictionary(Int32, Utf8)", ColumnKind::Unknown),
            ("List(Int64)", ColumnKind::Unknown),
        ];
        for (name, expected) in cases {
            assert_eq!(ColumnKind::parse(name), *expected, "类型名 {name:?}");
        }
    }

    /// 渲染决策只有两条，且**未知档两条都是“不做”**——那就是“类型缺失时与今天完全一致”
    #[test]
    fn only_numbers_right_align_and_only_the_time_family_is_monospace() {
        let cases: &[(ColumnKind, bool, bool)] = &[
            (ColumnKind::Integer, true, false),
            (ColumnKind::Float, true, false),
            (ColumnKind::Decimal, true, false),
            (ColumnKind::Boolean, false, true),
            (ColumnKind::Timestamp, false, true),
            (ColumnKind::Date, false, true),
            (ColumnKind::Time, false, true),
            (ColumnKind::Uuid, false, true),
            (ColumnKind::Text, false, false),
            (ColumnKind::Json, false, false),
            // 数组：展示是 `{a,b}` 文本，不右对齐、不等宽
            (ColumnKind::Array, false, false),
            (ColumnKind::Binary, false, false),
            (ColumnKind::Unknown, false, false),
        ];
        for (kind, numeric, monospace) in cases {
            assert_eq!(kind.is_numeric(), *numeric, "{kind:?} 该不该右对齐");
            assert_eq!(kind.is_monospace(), *monospace, "{kind:?} 该不该等宽");
        }
    }

    /// 类型与列**同序对齐**：名字少了填 `None`、多了丢掉；空切片 = 驱动没报（保持空）
    #[test]
    fn column_types_align_with_the_columns() {
        let mut three = ResultEntry::success(
            DocumentId::new("doc-1"),
            "select 1".to_string(),
            5,
            false,
            vec!["id".to_string(), "amount".to_string(), "note".to_string()],
            vec![vec!["1".to_string(); 3]],
        );
        three = three.with_column_types(&[" bigint ".to_string(), "numeric(38,10)".to_string()]);

        assert_eq!(three.column_types.len(), 3, "与列等长（缺的填 None）");
        assert_eq!(three.column_kind(0), ColumnKind::Integer);
        assert_eq!(three.column_kind(1), ColumnKind::Decimal);
        assert_eq!(
            three.column_kind(2),
            ColumnKind::Unknown,
            "少报的那列 = 没类型"
        );
        assert!(three.column_type(2).is_none());
        assert!(three.column_type(9).is_none(), "越界不 panic");
        assert_eq!(
            three.column_type(0).map(|kind| kind.name.as_str()),
            Some("bigint"),
            "表头显示的是驱动报的**原始名字**（首尾空白修掉）"
        );

        // 名字比列多：多的丢掉（形状以 columns 为准）
        let mut one = entry("doc-1", "select n from t", 1);
        one = one.with_column_types(&["bigint".to_string(), "text".to_string()]);
        assert_eq!(one.column_types.len(), 1);
        assert_eq!(one.column_kind(0), ColumnKind::Integer);

        // 空名字当成没报（不产生一个“名字是空串的类型”）
        let mut blank = entry("doc-1", "select n from t", 1);
        blank = blank.with_column_types(&["  ".to_string()]);
        assert_eq!(blank.column_types, vec![None]);
        assert_eq!(blank.column_kind(0), ColumnKind::Unknown);
    }

    /// 没带类型的那一档就是今天：`column_types` 为空、类别一律 `Unknown`、名字取不到
    #[test]
    fn a_result_without_types_stays_typeless() {
        let plain = entry("doc-1", "select n from t", 2);
        assert!(
            plain.column_types.is_empty(),
            "驱动没报就是空 vec，不是一列一个空类型"
        );
        assert!(plain.column_type(0).is_none());
        assert_eq!(plain.column_kind(0), ColumnKind::Unknown);

        // 显式传空切片也不能“造”出类型来（真实路径今天就是这样）
        let still_plain = entry("doc-1", "select n from t", 2).with_column_types(&[]);
        assert!(still_plain.column_types.is_empty());
        assert_eq!(still_plain.column_kind(0), ColumnKind::Unknown);

        // 失败的结果没有列，也没有类型（分析 / 写语句同理：columns 为空时不产生类型）
        let failed = ResultEntry::failure(
            DocumentId::new("doc-1"),
            "select boom".to_string(),
            "驱动报错：boom".to_string(),
            3,
        );
        assert!(failed.column_types.is_empty());
        assert_eq!(failed.column_kind(0), ColumnKind::Unknown);

        let mut write = entry("doc-1", "insert into t values (1)", 0);
        write.columns.clear();
        write.source = RowSource::memory(Rows::empty());
        let write = write.with_column_types(&["bigint".to_string()]);
        assert!(write.column_types.is_empty(), "没有列就没有列类型");
    }
}
