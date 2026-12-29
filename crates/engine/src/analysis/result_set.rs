//! 分析内核 · 结果集取数面。
//!
//! 结果集二次分析的入口是「表已经在库里了，我拿它再分析一次」。所以它**不需要挂载**
//! 任何源——结果集就是进程单例 `rds_tmp` 里的一张表（`DuckDbService::create_duckdb_temp_table`
//! 建表即登记）。把这条也收进内核的意义不在于开会话，而在于**把「结果集在哪」说死一处**：
//! 它不在导航树连的源上，不在加速会话里，就在那个进程级内存单例里。
//!
//! **表名口径**：结果集（`TempTableSource::Query`）与「载入内存」（`Load`）两档**去前缀**，
//! 名字是「描述名 + 时间戳 + 8 位随机」，身份靠登记表 owner（`process`）识别；只有洞察
//! `tmp_i_` / Mock `tmp_m_`（含 v1 `temp_mock_`）/ 插件 `tmp_p_` 还带前缀。下文出现的
//! `tmp_q_` 一律指**遗留口径**（历史版本的表名），不是今天的表名。
//!
//! 由此得出两条口径，也解释了两个历史疑问：
//!
//! 1. **通道 = `ProcessDuckDb`**：不是 `Accelerated`——加速会话是另一条连接，看不到
//!    单例里的结果集表（表不存在），把它当加速档处理是反的；
//! 2. **列表来源 = 库本身**：走 `TempTableManager::list_by_source(conn, Query)`，
//!    以库里实际表为准（注册表只在「新建时」写，直接读注册表会漏掉旧版本建的、
//!    上一次清理漏掉的表）。去前缀档没有前缀可扫，按登记表 owner 取名单再与库里实际表求交。

use shared::error::{CommonError, CoreError};

use crate::duckdb::temp_table::{TempTableManager, TempTableSource};
use crate::services::duckdb_service::DuckDbService;

use super::channel::AnalysisChannel;
use super::kernel::{self, PreparedMounts, SessionHandle};
use super::mount::plan_for;

/// 列出当前可做二次分析的结果集表（`Query` 档，按名排序）。
///
/// 返回空列表是**正常态**（还没跑过查询），不是错误；真正的错误只有「连不上内存库」。
pub fn list_result_sets() -> Result<Vec<String>, CoreError> {
    let conn = DuckDbService::get_or_create_duckdb()?;
    let guard = conn
        .lock()
        .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
    TempTableManager::list_by_source(&guard, TempTableSource::Query)
}

/// 列出洞察产出的临时表（`tmp_i_` 前缀，按名排序）：样本分析的**再分析入口**。
///
/// 与 [`list_result_sets`] 同一个取数面（进程单例 + `information_schema` + 登记表），
/// 区别只在来源档：`Query` 是查询结果（去前缀）、`Insight` 是洞察样本（`tmp_i_`，
/// 联邦取样搬回来的也在这一档）。把这条列出来的意义：**二次产物还能再分析**——样本表不是终点。
///
/// Mock（`tmp_m_`）与插件（`tmp_p_`）产物**不在这里列**（2026-11-18 口径）：mock 的
/// 下游是草稿箱 / 外部目录 / 资产归档，插件产物归插件——它们不是分析链路的输入对象。
/// 需要列时用 `DuckDBManager::in_memory_temp_tables(Mock | Plugin)`（原语已在）。
pub fn list_insight_samples() -> Result<Vec<String>, CoreError> {
    let conn = DuckDbService::get_or_create_duckdb()?;
    let guard = conn
        .lock()
        .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
    TempTableManager::list_by_source(&guard, TempTableSource::Insight)
}

/// 列出「载入内存」的源表副本（`Load` 档，去前缀，按名排序）。
///
/// 与 [`list_result_sets`] 同一个取数面（进程单例 + `information_schema` + 登记表），
/// 只差来源档：`Load` 是数据对象面板「载入内存…」落下的**源表副本**（铁律第 35 条）。
pub fn list_loaded_tables() -> Result<Vec<String>, CoreError> {
    let conn = DuckDbService::get_or_create_duckdb()?;
    let guard = conn
        .lock()
        .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
    TempTableManager::list_by_source(&guard, TempTableSource::Load)
}

/// 结果集二次分析的会话：进程单例句柄（在它上面直接读结果集表）。
///
/// `label` 只用于计划的展示名（历史面板 / 日志），不参与执行。
pub fn open_for_result_set(label: &str) -> Result<SessionHandle, CoreError> {
    let plan = plan_for(&AnalysisChannel::ProcessDuckDb, &[], None, label)?;
    kernel::open(&plan, &PreparedMounts::none())
}

/// **默认物化口径**：结果集的行 → 进程单例 `rds_tmp` 里的一张表（建表即登记）。
///
/// 为什么默认是临时表（用户口径「默认临时、可直接物化成持久表、后续可能进归档」）：
/// - 结果集是**过程产物**，多数看过就丢；临时表带 TTL / 上限 / 按来源清理，
///   不占项目库、不产生「项目里冒出几十张分析表」的债务；
/// - 持久化是**显式升级**：用户选择「存到项目分析库」才落盘，落盘后才会进入
///   资产库归档的视野（归档针对的是持久物，不是会话内存）。
///
/// 这一层只做临时档；持久档（`{项目}/.RSmeta/analytics.duckdb` 建表 + 追加）需要
/// 一条引擎侧的「临时表 → 文件库」写入原语，`mock` crate 里现有一份
/// （`MockEngine::write_temp_table_to_database`），但方向不能反（engine 不依赖 mock），
/// 所以那份逻辑要下沉成引擎原语后才能接，见 `federation-kernel-design.md` §9。
pub fn materialize_rows(
    columns: &[String],
    rows: &[Vec<serde_json::Value>],
    owner: &str,
) -> Result<String, CoreError> {
    DuckDbService::create_duckdb_temp_table(columns, rows, owner)
}

fn invalid(message: String) -> CoreError {
    CoreError::common(CommonError::General(message))
}

/// **分析档零搬运**：一条 SQL 在会话里落成 `Query` 档临时表，回「表名 + 列 + 行数」。
///
/// **只给「用户确认落表」用**（K10d）：查询产物默认不落表，编辑器跑完只回普通结果集；
/// 用户在表层主动确认表名后才走这里，把刚才那条 SQL 在会话里重跑一次建表——行从头到尾
/// 不出库，回执只需表名 + 列 + 行数（调用方按 `SpillRef` 认领，与 K5 落表档同一个消费路径）。
///
/// 与 [`materialize_cells`] 的分工：那条是**结果集侧**的数据（行已经在 Rust 里，要进库），
/// 这条是**分析侧**的数据（行已经在库里，不必出来）。
pub fn create_from_sql(
    handle: &SessionHandle,
    sql: &str,
    description: &str,
) -> Result<crate::duckdb::instance::CreatedTempTable, CoreError> {
    match handle {
        SessionHandle::None => Err(invalid(
            "分析档没有 DuckDB 会话：结果无处落表（句柄拿错了）".to_string(),
        )),
        SessionHandle::Instance { session, .. } => session.run_into_temp_table(sql, description),
    }
}

/// 同 [`create_from_sql`]，但**表名由用户确认**（数据对象面板表层：结果集 / 载入副本）。
///
/// 表层是记录驱动的：`analysis_table_sources.table_name` 是配方里唯一允许多次改动的那一列，
/// 库里的表名必须与它逐字一致，否则「改名联动」「删记录 = DROP 表」都会对不上。
/// 撞名按覆盖语义（见 [`Instance::run_into_temp_table_named`]）。
///
/// [`Instance::run_into_temp_table_named`]: crate::duckdb::instance::DuckDbInstance::run_into_temp_table_named
pub fn create_from_sql_named(
    handle: &SessionHandle,
    sql: &str,
    name: &str,
) -> Result<crate::duckdb::instance::CreatedTempTable, CoreError> {
    match handle {
        SessionHandle::None => Err(invalid(
            "分析档没有 DuckDB 会话：结果无处落表（句柄拿错了）".to_string(),
        )),
        SessionHandle::Instance { session, .. } => session.run_into_temp_table_named(sql, name),
    }
}

///
/// 与 [`materialize_rows`] 的分工：那条把每格转成文本（列类型由 `infer_type` 猜，数值列常落
/// `VARCHAR`，二次分析里的 `sum()` / 比较直接失效）；这条按 `CellValue` 的族推 **Arrow 列类型**
/// 再走 [`DuckDbService::create_temp_table_from_batches_typed`]：
///
/// - 整列 `Int` → `BIGINT`；`Int` + `Float` 混 → `DOUBLE`；整列 `Bool` → `BOOLEAN`；
/// - 其余（`Text` / `Bytes` / 数值与文本混排）→ `VARCHAR`，值取 `CellValue::as_text`；
/// - 全空列 → `VARCHAR`（没有信息可推，不猜数值）。
///
/// ## 声明类型（K10b）
///
/// `declared` 是**驱动原话的列类型**（`ResultEntry::column_types` 里的 `name`：
/// `numeric(38,10)` / `date` / `timestamptz`）。Arrow 侧只按 `CellValue` 族推得出
/// `Int/Float/Bool/Text` 这一层，`numeric` 与 `text` 在 Arrow 里都是 `Utf8`——
/// 所以落表 DDL 的列类型必须由 `declared` 说了算，否则二次分析里
/// `sum(numeric)` / 日期比较的语义就跟源库不一致（值没错，类型事实丢了）。
///
/// 但不是照抄：`Utf8` 批写进 `DECIMAL(p,s)` / `DATE` 列，DuckDB 会逐值重新解析，
/// **一个值不合法整条 append 失败**——分析入口就整份不可用。所以只对
/// 「值预检通过」的列给声明（判据单点在
/// [`types::text_column_decl`](crate::duckdb::temp_table::types::text_column_decl)：
/// 十进制位数放得下、日期时间每个非空值都能按 ISO 解析）；不通过的列留空串，
/// 建表退回 Arrow 的 `VARCHAR`——**值原文照存，只是不 pretend 成那个类型**。
///
/// 数值 / 布尔列（Arrow 已是真类型）**不给**声明：声明与实际写入的 Arrow 类型必须对齐，
/// 否则错位发生在 Appender 那一步（见 `create_temp_table_from_batches_typed` 的口径）。
///
/// 生命周期与逐行那条**完全一致**：`Query` 档无 TTL / 无上限，表层（数据对象面板）可删，
/// 切项目由 `project_host::clear_result_temp_tables` 清场。名字按 `Query` 档的"去前缀"口径。
pub fn materialize_cells(
    columns: &[String],
    declared: &[Option<String>],
    rows: &[Vec<cell::CellValue>],
    owner: &str,
) -> Result<String, CoreError> {
    use std::sync::Arc;

    use arrow::array::{ArrayRef, BooleanArray, Float64Array, Int64Array, StringArray};
    use arrow::datatypes::{DataType, Field, Schema};
    use cell::CellValue;
    use shared::models::ArrowBatch;

    /// 一次建批的行数：够大省协调开销，够小让峰值停在「批 + 表」两份
    const ROWS_PER_BATCH: usize = 8192;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Family {
        Int,
        Float,
        Bool,
        Text,
    }

    fn family_of(rows: &[Vec<CellValue>], column: usize) -> Family {
        let (mut int, mut float, mut boolean, mut other) = (false, false, false, false);
        for cell in rows.iter().filter_map(|row| row.get(column)) {
            match cell {
                CellValue::Null => {}
                CellValue::Int(_) => int = true,
                CellValue::Float(_) => float = true,
                CellValue::Bool(_) => boolean = true,
                CellValue::Text(_) | CellValue::Bytes(_) => other = true,
            }
        }
        // 数值与文本混排、或整型与布尔混排都退回文本：宁可宽一点，也不让一次 cast 失败
        // 把整份结果集挡在分析引擎外面。
        if other || (int && boolean) || (float && boolean) {
            Family::Text
        } else if float {
            Family::Float
        } else if int {
            Family::Int
        } else if boolean {
            Family::Bool
        } else {
            Family::Text
        }
    }

    fn array_of(rows: &[Vec<CellValue>], column: usize, family: Family) -> ArrayRef {
        match family {
            Family::Int => Arc::new(Int64Array::from(
                rows.iter()
                    .map(|row| match row.get(column) {
                        Some(CellValue::Int(value)) => Some(*value),
                        _ => None,
                    })
                    .collect::<Vec<Option<i64>>>(),
            )) as ArrayRef,
            Family::Float => Arc::new(Float64Array::from(
                rows.iter()
                    .map(|row| match row.get(column) {
                        Some(CellValue::Int(value)) => Some(*value as f64),
                        Some(CellValue::Float(value)) => Some(*value),
                        _ => None,
                    })
                    .collect::<Vec<Option<f64>>>(),
            )) as ArrayRef,
            Family::Bool => Arc::new(BooleanArray::from(
                rows.iter()
                    .map(|row| match row.get(column) {
                        Some(CellValue::Bool(value)) => Some(*value),
                        _ => None,
                    })
                    .collect::<Vec<Option<bool>>>(),
            )) as ArrayRef,
            Family::Text => Arc::new(StringArray::from(
                rows.iter()
                    .map(|row| match row.get(column) {
                        Some(CellValue::Null) | None => None,
                        Some(value) => Some(value.as_text()),
                    })
                    .collect::<Vec<Option<String>>>(),
            )) as ArrayRef,
        }
    }

    // 列宽以列名清单为准；行比列宽时（模型层已校验，这里只防切片 panic）按最宽那行补齐
    let width = columns
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    let families: Vec<Family> = (0..width).map(|column| family_of(rows, column)).collect();
    let fields: Vec<Field> = (0..width)
        .map(|column| {
            let name = columns
                .get(column)
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("c{}", column + 1));
            let data_type = match families[column] {
                Family::Int => DataType::Int64,
                Family::Float => DataType::Float64,
                Family::Bool => DataType::Boolean,
                Family::Text => DataType::Utf8,
            };
            Field::new(name, data_type, true)
        })
        .collect();
    let schema = Arc::new(Schema::new(fields));
    // 落表列类型：只有 Arrow 侧是文本、且值预检通过的列才带驱动声明（见函数文档）
    let declared_types: Vec<String> = (0..width)
        .map(|column| {
            if families[column] != Family::Text {
                return String::new();
            }
            declared
                .get(column)
                .and_then(|ty| ty.as_deref())
                .and_then(|ty| {
                    let values = rows.iter().filter_map(|row| match row.get(column) {
                        Some(CellValue::Text(text)) => Some(text.as_str()),
                        _ => None,
                    });
                    crate::duckdb::temp_table::types::text_column_decl(ty, values)
                })
                .unwrap_or_default()
        })
        .collect();
    let build = |chunk: &[Vec<CellValue>]| -> Result<ArrowBatch, CoreError> {
        let arrays: Vec<ArrayRef> = families
            .iter()
            .enumerate()
            .map(|(column, family)| array_of(chunk, column, *family))
            .collect();
        ArrowBatch::try_new(schema.clone(), arrays)
            .map_err(|error| invalid(format!("结果集转 Arrow 失败：{error}")))
    };

    // 空结果也要建表（列定义就是全部信息）：一批 0 行的批让声明类型落地
    let batches: Vec<ArrowBatch> = if rows.is_empty() {
        vec![build(&[])?]
    } else {
        rows.chunks(ROWS_PER_BATCH)
            .map(build)
            .collect::<Result<Vec<_>, CoreError>>()?
    };

    let duckdb = DuckDbService::get_or_create_duckdb()?;
    let mut conn = duckdb
        .lock()
        .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
    // 列名从**批的 schema** 取（与 Arrow 侧逐列同一份，`cN` 兜底也已生效）；
    // 列类型逐列给 `declared_types`，空串 = 用 Arrow 类型（K10b）
    let batch_columns: Vec<String> = schema
        .fields()
        .iter()
        .map(|field| field.name().to_string())
        .collect();
    DuckDbService::create_temp_table_from_batches_typed(
        &mut conn,
        &batches,
        &batch_columns,
        &declared_types,
        owner,
    )
}

/// 同 [`materialize_cells`]，但表名由**用户确认**（「进入分析引擎」窗口：临时表档）。
///
/// 为什么不重搬一次数据：Arrow 直灌那条路的名字是系统生成的（`create_temp_table_from_batches_typed`
/// 自己拼），确认名字只需要把建好的表 `ALTER TABLE … RENAME`——峰值仍是「批 + 表」两份。
/// 撞名按覆盖语义（见 [`temp_table::rename_temp_table`]）。
///
/// [`temp_table::rename_temp_table`]: crate::duckdb::temp_table::rename_temp_table
pub fn materialize_cells_named(
    columns: &[String],
    declared: &[Option<String>],
    rows: &[Vec<cell::CellValue>],
    name: &str,
    owner: &str,
) -> Result<String, CoreError> {
    let auto = materialize_cells(columns, declared, rows, owner)?;
    let duckdb = DuckDbService::get_or_create_duckdb()?;
    let conn = duckdb
        .lock()
        .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
    crate::duckdb::temp_table::rename_temp_table(&conn, &auto, name)?;
    Ok(name.to_string())
}

/// 单条 `rowid IN (…)` 的批量上限：500 个 id 已覆盖一页可见窗口，SQL 文本也短
const ROWS_AT_BATCH: usize = 500;
/// 结果集落表阈值（96 MiB）：取数收尾时按 **Arrow 载荷** 估算字节，超过就落本地表（K5）
///
/// 与面板侧 `RowSource::SPILL_THRESHOLD_BYTES` 是**同一个数**（那边按 typed 行估算，
/// 这边按 Arrow 载荷估算；两处都只判定"要不要落表"，落表本身收敛到一条原语）。
/// 定义在引擎是为了让执行端口（app）不必依赖面板 crate。
pub const RESULT_SPILL_THRESHOLD_BYTES: usize = 96 * 1024 * 1024;

/// **结果集落表**（D 档原语）：一份结果写进本地表（`rds_tmp`，去前缀命名），之后按 `rowid` 窗口读。
///
/// 与 [`materialize_rows`] 的差别是**增量**：建表、逐批追加、按窗口取，不必先把
/// 全量行攒在内存里交给引擎。Rust 侧因此可以只留可见窗口，而不是整份结果。
///
/// 为什么窗口读钉 `rowid` 而不是 `LIMIT/OFFSET`：`OFFSET` 在无 `ORDER BY` 时会从表头
/// 扫到偏移处，50 万 × 20 的表尾部一页已到 13.9 ms（容量探针），贴死一帧预算；
/// `rowid` 区间只取目标块（同探针 5–7 ms）。`rowid` 不保证业务行序，但结果集是
/// **只追加、不删除**的，插入序就是 `rowid` 序。
///
/// 回收责任在建表方：结果集被替换 / 丢弃时 [`Self::drop_table`]，项目切换 / 关闭时
/// 走管理器清场（`Query` 档已登记 owner = `process`，档位策略照旧生效）。
#[derive(Debug, Clone)]
pub struct ResultSpill {
    /// 裸表名（`Query` 档，**无前缀**；面板展示 / 登记用）
    table: String,
    /// 限定名（`rds_tmp."…"`，插入 / 查询用）
    target: String,
    /// 列名（排序 / 筛选 / 去重要按名引号引用，不靠下标猜）
    columns: Vec<String>,
}

impl ResultSpill {
    /// 建一张空表；列类型由调用方给（空 / 缺省落 `VARCHAR`，不猜）。
    pub fn create(
        columns: &[String],
        types: &[String],
        description: &str,
        owner: &str,
    ) -> Result<Self, CoreError> {
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        let table =
            DuckDbService::create_temp_table_shell(&mut conn, columns, types, description, owner)?;
        let target = crate::duckdb::temp_table::qualified(&table);
        Ok(Self {
            table,
            target,
            columns: columns.to_vec(),
        })
    }

    /// **认领一张已经存在的落表**（宿主拿到回执里的表名后用它接上，K5）
    ///
    /// 与 [`Self::create`] 的差别是"不建表、不灌数"：表是执行端口在取数收尾时建的，
    /// 结果面板只负责按 `rowid` 窗口读它、并在丢弃时 `drop_table`。回收责任仍在最后持有者。
    pub fn adopt(table: impl Into<String>, columns: Vec<String>) -> Self {
        let table = table.into();
        let target = crate::duckdb::temp_table::qualified(&table);
        Self {
            table,
            target,
            columns,
        }
    }

    /// 裸表名（`Query` 档，无前缀）
    pub fn table(&self) -> &str {
        &self.table
    }

    /// **从驱动交付的 Arrow 批直接建表灌数**（K5a：取数即落表，不经过 `Vec<Vec<CellValue>>`）。
    ///
    /// 与 [`Self::create`] + 逐批 `append_row_cells` 的差别是**中间态**：那条路要求调用方先把
    /// 整份结果物化成行（`Vec<Vec<CellValue>>` → JSON → 表），峰值 = 批 + 行 + 表 三份；
    /// 这条把 Arrow 批原样交给 DuckDB 的 Appender，峰值 = 批 + 表 两份，且类型由驱动直报
    /// （`types` 走 [`create_temp_table_from_batches_typed`]，不照 Arrow 猜）。
    ///
    /// 回收责任同 [`Self::create`]：结果集被替换 / 丢弃时 [`Self::drop_table`]。
    ///
    /// [`create_temp_table_from_batches_typed`]: DuckDbService::create_temp_table_from_batches_typed
    pub fn create_from_batches(
        columns: &[String],
        types: &[String],
        batches: &[shared::models::ArrowBatch],
        owner: &str,
    ) -> Result<Self, CoreError> {
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        let table = DuckDbService::create_temp_table_from_batches_typed(
            &mut conn, batches, columns, types, owner,
        )?;
        let target = crate::duckdb::temp_table::qualified(&table);
        Ok(Self {
            table,
            target,
            columns: columns.to_vec(),
        })
    }

    /// 追加一批行（空批直接返回，不打断流）
    pub fn append(&self, rows: &[Vec<serde_json::Value>]) -> Result<(), CoreError> {
        if rows.is_empty() {
            return Ok(());
        }
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        DuckDbService::insert_json_rows(&mut conn, &self.target, self.columns.len(), rows)
    }

    /// 追加一个源库续取段。
    ///
    /// Arrow 载荷走 Appender 直灌；行式载荷（插件 / JSON 往返通道）先转成 JSON 再批量插入。
    /// 调用方按段调用并及时释放 [`shared::models::QueryResult`]，不要先把所有段
    /// `absorb` 到内存。
    pub fn append_query_result(
        &self,
        result: &shared::models::QueryResult,
    ) -> Result<u64, CoreError> {
        let rows = result.total_rows() as u64;
        match &result.payload {
            shared::models::QueryPayload::Batches(batches) => {
                if !batches.is_empty() {
                    let duckdb = DuckDbService::get_or_create_duckdb()?;
                    let mut conn = duckdb
                        .lock()
                        .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
                    DuckDbService::append_arrow_batches(&mut conn, &self.table, batches)?;
                }
            }
            shared::models::QueryPayload::Rows(rows_payload) => {
                let json_rows: Vec<Vec<serde_json::Value>> = rows_payload
                    .iter()
                    .map(|row| {
                        row.iter()
                            .cloned()
                            .map(shared::models::Value::to_json)
                            .collect()
                    })
                    .collect();
                self.append(&json_rows)?;
            }
        }
        Ok(rows)
    }

    /// 追加一批 **typed** 行（面板侧生产接线用：`Rows::window` 出来的 `CellValue` 直接灌表）
    ///
    /// 类型口径与 `duckdb_value_to_cell` 互为反方向：`Int/Float/Bool/Text/Null` 原样，
    /// 非有限浮点与 `Bytes` 落成文本（JSON 载不了 `NaN` / 二进制），列声明类型仍按
    /// `create` 时给的 `types`——需要真二进制的列请走导出侧的 Parquet 路径，不走这里。
    pub fn append_row_cells(&self, rows: &[Vec<cell::CellValue>]) -> Result<(), CoreError> {
        if rows.is_empty() {
            return Ok(());
        }
        let json: Vec<Vec<serde_json::Value>> = rows
            .iter()
            .map(|row| row.iter().map(cell_to_json).collect())
            .collect();
        self.append(&json)
    }

    /// 当前总行数（落表后是真值来源，调用方不必自己计数）
    pub fn row_count(&self) -> Result<usize, CoreError> {
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        let (_, rows) = DuckDbService::query_duckdb(
            &mut conn,
            &format!("SELECT count(*) FROM {}", self.target),
        )?;
        rows.first()
            .and_then(|row| row.first())
            .and_then(serde_json::Value::as_u64)
            .map(|count| count as usize)
            .ok_or_else(|| invalid(format!("count(*) 不是整数: {rows:?}")))
    }

    /// 按行号窗口取 `len` 行（`start` 越过末尾就返回空，不报错）
    pub fn window(
        &self,
        start: usize,
        len: usize,
    ) -> Result<Vec<Vec<serde_json::Value>>, CoreError> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let end = start.saturating_add(len);
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        let (_, rows) = DuckDbService::query_duckdb(
            &mut conn,
            &format!(
                "SELECT * FROM {} WHERE rowid >= {start} AND rowid < {end} ORDER BY rowid",
                self.target
            ),
        )?;
        Ok(rows)
    }

    /// 同 [`Self::window`]，但每格是 typed `CellValue`（回填结果集必须走这条）。
    ///
    /// JSON 窗口只能"内容不丢"：BLOB 会变 `0x…` 文本、`NaN` 会变 `NULL`。这条走
    /// [`DuckDbService::query_duckdb_typed`]，保住类型语义，供面板的窗口读使用。
    pub fn window_typed(
        &self,
        start: usize,
        len: usize,
    ) -> Result<Vec<Vec<cell::CellValue>>, CoreError> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let end = start.saturating_add(len);
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        let (_, rows) = DuckDbService::query_duckdb_typed(
            &mut conn,
            &format!(
                "SELECT * FROM {} WHERE rowid >= {start} AND rowid < {end} ORDER BY rowid",
                self.target
            ),
        )?;
        Ok(rows)
    }

    /// **按任意 rowid 列表批量取行**（sorted / filtered 视图的渲染窗口走这条）。
    ///
    /// 排序 / 筛选只回 rowid 列表后，可见窗口是**离散行号**，连续区间查询覆盖不了：
    /// 一条 `WHERE rowid IN (…)` 批量取，按入参顺序回填，缺失位给 `None`（不报错，
    /// 让调用方自己决定是补空行还是收缩视图）。
    ///
    /// 分批上限 [`ROWS_AT_BATCH`]，避免 SQL 文本过长；`ids` 为空直接返回空。
    pub fn rows_at_typed(
        &self,
        ids: &[usize],
    ) -> Result<Vec<Option<Vec<cell::CellValue>>>, CoreError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut out: Vec<Option<Vec<cell::CellValue>>> = Vec::with_capacity(ids.len());
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;

        for chunk in ids.chunks(ROWS_AT_BATCH) {
            let list = chunk
                .iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT rowid, * FROM {} WHERE rowid IN ({list})",
                self.target
            );
            let (_, rows) = DuckDbService::query_duckdb_typed(&mut conn, &sql)?;
            let mut by_id: std::collections::HashMap<usize, Vec<cell::CellValue>> =
                std::collections::HashMap::with_capacity(rows.len());
            for mut row in rows {
                let id = match row.first() {
                    Some(cell::CellValue::Int(id)) if *id >= 0 => *id as usize,
                    _ => continue,
                };
                row.remove(0);
                by_id.insert(id, row);
            }
            for id in chunk {
                out.push(by_id.remove(id));
            }
        }
        Ok(out)
    }

    /// 定向回收（幂等；前缀守卫在 `drop_temp_table` 里）
    pub fn drop_table(self) -> Result<(), CoreError> {
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        crate::duckdb::temp_table::drop_temp_table(&conn, TempTableSource::Query, &self.table)
    }

    /// **落表模式的排序**：只回 `rowid` 列表，不搬行。
    ///
    /// 面板拿它构造 `view_to_data` 映射即可，不必为排序把全量行读进内存。
    /// NULL 统一排最后（ASC / DESC 都是），再以 `rowid` 升序做稳定兜底——
    /// 同值行的相对次序与插入序一致，翻页不会跳。
    ///
    /// 注意口径：这是 **DuckDB 的排序语义**（文本 collation、混合族比较与内存模式的
    /// T/U 刀比较器不同）。只在"结果已落表"这一档启用，内存模式仍走原比较器。
    pub fn row_ids_ordered(
        &self,
        column: usize,
        descending: bool,
    ) -> Result<Vec<usize>, CoreError> {
        let name = self.column_name(column)?;
        let direction = if descending { "DESC" } else { "ASC" };
        let sql = format!(
            "SELECT rowid FROM {} ORDER BY {} {} NULLS LAST, rowid ASC",
            self.target,
            crate::duckdb::temp_table::quote_ident(name),
            direction
        );
        self.row_ids_of(&sql)
    }

    /// **全列一起的"包含"匹配**（网格全局筛选词：一个词卡所有列）。
    ///
    /// `WHERE lower(c1) LIKE ? ESCAPE '\' OR lower(c2) …` —— 与内存 `row_matches`
    /// 同口径（小写后子串、通配符按字面），返回 rowid 升序。
    pub fn row_ids_matching_any(&self, needle: &str) -> Result<Vec<usize>, CoreError> {
        if self.columns.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = format!("%{}%", escape_like(&needle.to_lowercase()));
        let conditions: Vec<String> = self
            .columns
            .iter()
            .map(|name| {
                format!(
                    "lower(CAST({} AS VARCHAR)) LIKE ? ESCAPE '\\'",
                    crate::duckdb::temp_table::quote_ident(name)
                )
            })
            .collect();
        let sql = format!(
            "SELECT rowid FROM {} WHERE {} ORDER BY rowid",
            self.target,
            conditions.join(" OR ")
        );

        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| invalid(format!("筛选准备失败: {e}")))?;
        let owned: Vec<String> = (0..self.columns.len()).map(|_| pattern.clone()).collect();
        let params: Vec<&dyn duckdb::types::ToSql> = owned
            .iter()
            .map(|p| p as &dyn duckdb::types::ToSql)
            .collect();
        let mut rows = stmt
            .query(&params[..])
            .map_err(|e| invalid(format!("筛选执行失败: {e}")))?;
        let mut ids = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| invalid(format!("筛选取行失败: {e}")))?
        {
            ids.push(
                row.get::<_, i64>(0)
                    .map_err(|e| invalid(format!("rowid 读取失败: {e}")))? as usize,
            );
        }
        Ok(ids)
    }

    /// 列数（面板防线：排序 / 筛选列号越界时不下推）
    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    /// **落表模式的列筛选**：按"包含"匹配，只回 `rowid` 列表。
    ///
    /// 与内存筛选同口径：两边 `lower` 后做子串包含（非 ASCII 走 Unicode 小写），
    /// `%` / `_` / `\` 按字面匹配（不当通配符）。
    pub fn row_ids_matching(&self, column: usize, needle: &str) -> Result<Vec<usize>, CoreError> {
        let name = self.column_name(column)?;
        let sql = format!(
            "SELECT rowid FROM {} WHERE lower(CAST({} AS VARCHAR)) LIKE ? ESCAPE '\\' ORDER BY rowid",
            self.target,
            crate::duckdb::temp_table::quote_ident(name)
        );
        let pattern = format!("%{}%", escape_like(&needle.to_lowercase()));

        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| invalid(format!("筛选准备失败: {e}")))?;
        let params: [&dyn duckdb::types::ToSql; 1] = [&pattern];
        let mut rows = stmt
            .query(&params[..])
            .map_err(|e| invalid(format!("筛选执行失败: {e}")))?;
        let mut ids = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| invalid(format!("筛选取行失败: {e}")))?
        {
            ids.push(
                row.get::<_, i64>(0)
                    .map_err(|e| invalid(format!("rowid 读取失败: {e}")))? as usize,
            );
        }
        Ok(ids)
    }

    /// **落表模式的列去重取值**：按首次出现顺序（`min(rowid)`），最多 `limit` 个。
    ///
    /// 与内存口径一致：值按复制口径文本（`CellValue::as_text`，NULL 落空串）去重。
    pub fn distinct_values(&self, column: usize, limit: usize) -> Result<Vec<String>, CoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let name = self.column_name(column)?;
        let sql = format!(
            "SELECT min(rowid) AS first_rowid, CAST({} AS VARCHAR) AS value FROM {} \
             GROUP BY value ORDER BY first_rowid ASC LIMIT {limit}",
            crate::duckdb::temp_table::quote_ident(name),
            self.target
        );
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        let (_, rows) = DuckDbService::query_duckdb_typed(&mut conn, &sql)?;
        Ok(rows
            .into_iter()
            .filter_map(|row| row.into_iter().nth(1))
            .map(|value| value.as_text())
            .collect())
    }

    fn column_name(&self, column: usize) -> Result<&str, CoreError> {
        self.columns.get(column).map(String::as_str).ok_or_else(|| {
            invalid(format!(
                "列号 {column} 越界（共 {} 列）",
                self.columns.len()
            ))
        })
    }

    fn row_ids_of(&self, sql: &str) -> Result<Vec<usize>, CoreError> {
        let duckdb = DuckDbService::get_or_create_duckdb()?;
        let mut conn = duckdb
            .lock()
            .map_err(|e| invalid(format!("DuckDB 单例锁中毒: {e}")))?;
        let (_, rows) = DuckDbService::query_duckdb_typed(&mut conn, sql)?;
        Ok(rows
            .into_iter()
            .filter_map(|row| row.into_iter().next())
            .filter_map(|value| match value {
                cell::CellValue::Int(id) if id >= 0 => Some(id as usize),
                _ => None,
            })
            .collect())
    }
}

/// `CellValue` → JSON（落表灌数用）。
///
/// `Int / Float / Bool / Text / Null` 原样；`NaN / ±Inf` 与 `Bytes` 落文本——JSON 载不了
/// 非有限浮点与二进制，列声明类型仍按建表时给的 `types`，读回时走
/// [`duckdb_value_to_cell`](crate::services::duckdb_service::duckdb_value_to_cell) 的规范文本。
pub fn cell_to_json(value: &cell::CellValue) -> serde_json::Value {
    use cell::CellValue;
    use serde_json::Value as Json;
    match value {
        CellValue::Null => Json::Null,
        CellValue::Int(int) => Json::from(*int),
        CellValue::Float(float) if float.is_finite() => Json::from(*float),
        CellValue::Float(float) => Json::String(float.to_string()),
        CellValue::Bool(flag) => Json::from(*flag),
        CellValue::Text(text) => Json::String(text.clone()),
        CellValue::Bytes(_) => Json::String(value.as_text()),
    }
}

/// LIKE 通配符转义：`\` / `%` / `_` 按字面匹配（配合 SQL 里的 `ESCAPE '\'`）
fn escape_like(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' | '%' | '_' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            other => escaped.push(other),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::services::duckdb_service::DuckDbService;

    use super::{
        ResultSpill, list_insight_samples, list_result_sets, materialize_rows, open_for_result_set,
    };
    use crate::duckdb::DuckDBManager;
    use crate::duckdb::temp_table::TempTableSource;

    /// 落表原语：增量追加、`rowid` 窗口读、NULL 保真、定向回收。
    #[test]
    fn spill_appends_incrementally_and_windows_by_rowid() {
        let columns: Vec<String> = ["id", "name", "score", "active"]
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let types: Vec<String> = ["BIGINT", "VARCHAR", "DOUBLE", "BOOLEAN"]
            .iter()
            .map(|ty| (*ty).to_string())
            .collect();
        let spill = ResultSpill::create(&columns, &types, "spill", "test").expect("建落表");
        assert!(
            !spill.table().starts_with("tmp_"),
            "结果集去前缀: {}",
            spill.table()
        );
        assert_eq!(spill.row_count().expect("空表计数"), 0);

        spill
            .append(&[
                vec![json!(1), json!("a"), json!(1.5), json!(true)],
                vec![json!(2), json!(null), json!(2.5), json!(false)],
            ])
            .expect("第一批");
        spill
            .append(&[vec![json!(3), json!("c"), json!(3.5), json!(true)]])
            .expect("第二批");
        assert_eq!(spill.row_count().expect("追加后计数"), 3);

        // 窗口跨批边界：插入序 = rowid 序
        let first = spill.window(0, 2).expect("首页");
        assert_eq!(first.len(), 2);
        assert_eq!(first[1][0], json!(2));
        assert_eq!(first[1][1], json!(null), "NULL 落表后仍是 NULL");
        let tail = spill.window(2, 2).expect("末页");
        assert_eq!(tail.len(), 1);
        assert_eq!(tail[0][0], json!(3));
        assert!(
            spill.window(10, 5).expect("越界窗口").is_empty(),
            "越过末尾 = 空"
        );

        spill.drop_table().expect("回收");
        assert!(
            !list_result_sets()
                .expect("列表")
                .iter()
                .any(|name| name.contains("spill")),
            "回收后不该还在结果集列表里"
        );
    }

    /// 源库续取段是 Arrow 批时，逐段直灌同一张表，不先 `to_rows()` 回退成 JSON。
    #[test]
    fn append_query_result_arrow_segments() {
        use arrow::array::{Int64Array, StringArray};
        use arrow::datatypes::{DataType, Field, Schema};
        use arrow::record_batch::RecordBatch;
        use shared::models::QueryResult;
        use std::sync::Arc;

        let columns: Vec<String> = ["id", "name"].iter().map(|s| s.to_string()).collect();
        let types: Vec<String> = ["BIGINT", "VARCHAR"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let spill = ResultSpill::create(&columns, &types, "source-arrow", "test").expect("建落表");

        let schema = Arc::new(Schema::new(vec![
            Field::new("id", DataType::Int64, false),
            Field::new("name", DataType::Utf8, true),
        ]));
        let first = RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(Int64Array::from(vec![1_i64, 2])) as _,
                Arc::new(StringArray::from(vec!["a", "b"])) as _,
            ],
        )
        .expect("第一批");
        let second = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Int64Array::from(vec![3_i64])) as _,
                Arc::new(StringArray::from(vec!["c"])) as _,
            ],
        )
        .expect("第二批");

        spill
            .append_query_result(&QueryResult::with_batches_and_types(
                columns.clone(),
                types.clone(),
                vec![first],
                Some(true),
            ))
            .expect("追加第一段");
        spill
            .append_query_result(&QueryResult::with_batches_and_types(
                columns,
                types,
                vec![second],
                Some(true),
            ))
            .expect("追加第二段");

        assert_eq!(spill.row_count().expect("行数"), 3);
        let rows = spill.window(0, 10).expect("回读");
        assert_eq!(rows[0][1], json!("a"));
        assert_eq!(rows[2][0], json!(3));
        spill.drop_table().expect("回收");
    }

    /// 按任意 rowid 列表取行：按入参顺序回填，缺失位 `None`（sorted 视图的渲染窗口）
    #[test]
    fn spill_rows_at_keeps_requested_order() {
        let columns: Vec<String> = ["id", "name"]
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let types: Vec<String> = ["BIGINT", "VARCHAR"]
            .iter()
            .map(|ty| (*ty).to_string())
            .collect();
        let spill = ResultSpill::create(&columns, &types, "spill-rows-at", "test").expect("建落表");
        spill
            .append(&[
                vec![json!(1), json!("Alpha")],
                vec![json!(2), json!("beta")],
                vec![json!(3), json!("50%")],
            ])
            .expect("追加");

        let rows = spill.rows_at_typed(&[2, 0, 9]).expect("按 id 取行");
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0].as_ref().map(|r| r[1].as_text()),
            Some("50%".to_string())
        );
        assert_eq!(
            rows[1].as_ref().map(|r| r[1].as_text()),
            Some("Alpha".to_string())
        );
        assert!(rows[2].is_none(), "越界 id 必须是 None，不能补错行");

        // 升序 rowid 列表原样访问：与 window_typed 的内容一致
        let ids = spill.row_ids_ordered(1, false).expect("升序");
        let rows = spill.rows_at_typed(&ids).expect("按排序 id 取行");
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(Option::is_some));

        spill.drop_table().expect("回收");
    }

    /// 落表模式的排序 / 筛选 / 去重：只回 rowid，不搬行；NULL 固定排最后。
    #[test]
    fn spill_orders_filters_and_distincts_by_rowid() {
        let columns: Vec<String> = ["id", "name", "score"]
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let types: Vec<String> = ["BIGINT", "VARCHAR", "DOUBLE"]
            .iter()
            .map(|ty| (*ty).to_string())
            .collect();
        let spill = ResultSpill::create(&columns, &types, "spill-order", "test").expect("建落表");
        spill
            .append(&[
                vec![json!(1), json!("Alpha"), json!(2.0)],
                vec![json!(2), json!("beta"), json!(1.0)],
                vec![json!(3), json!("50%"), json!(3.0)],
                vec![json!(4), json!(null), json!(null)],
                vec![json!(5), json!("alpha"), json!(2.0)],
            ])
            .expect("追加");

        // 升序：1.0(2) → 2.0(1,5，同值按 rowid) → 3.0(3) → NULL(4)
        assert_eq!(
            spill.row_ids_ordered(2, false).expect("升序"),
            vec![1, 0, 4, 2, 3]
        );
        // 降序：NULL 仍最后
        assert_eq!(
            spill.row_ids_ordered(2, true).expect("降序"),
            vec![2, 0, 4, 1, 3]
        );

        // 筛选大小写不敏感；`%` 是字面，不当通配符
        assert_eq!(
            spill.row_ids_matching(1, "alpha").expect("筛 alpha"),
            vec![0, 4]
        );
        assert_eq!(spill.row_ids_matching(1, "50%").expect("筛 50%"), vec![2]);
        assert!(spill.row_ids_matching(1, "zzz").expect("无命中").is_empty());

        // 去重按首次出现顺序；NULL 落空串
        assert_eq!(
            spill.distinct_values(1, 3).expect("去重"),
            vec!["Alpha".to_string(), "beta".to_string(), "50%".to_string()]
        );

        spill.drop_table().expect("回收");
    }

    /// typed 窗口：BLOB 回读必须还是真字节，`NaN` 不能落成 NULL。
    #[test]
    fn typed_window_keeps_blob_bytes_and_non_finite_floats() {
        let columns: Vec<String> = ["id", "score", "payload"]
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let types: Vec<String> = ["BIGINT", "DOUBLE", "BLOB"]
            .iter()
            .map(|ty| (*ty).to_string())
            .collect();
        let spill = ResultSpill::create(&columns, &types, "spill-typed", "test").expect("建落表");
        spill
            .append(&[vec![
                json!(1),
                json!(1.5),
                json!({"$rds_blob_hex": "0x616263"}),
            ]])
            .expect("追加带 BLOB 的行");

        let typed = spill.window_typed(0, 1).expect("typed 窗口");
        assert_eq!(typed.len(), 1);
        assert_eq!(typed[0][0], cell::CellValue::Int(1));
        assert_eq!(typed[0][1], cell::CellValue::Float(1.5));
        let cell::CellValue::Bytes(blob) = &typed[0][2] else {
            panic!("BLOB 必须回读成 Bytes，实际 {:?}", typed[0][2]);
        };
        assert_eq!(blob.inline(), Some(&b"abc"[..]), "真字节要保住");
        spill.drop_table().expect("回收");

        // NaN 不能走 JSON 回读（会变 NULL），必须用 typed 通道
        let duckdb = DuckDbService::get_or_create_duckdb().expect("内存库");
        let mut conn = duckdb.lock().expect("锁");
        let (_, rows) = DuckDbService::query_duckdb_typed(
            &mut conn,
            "SELECT 'NaN'::DOUBLE AS f, 'abc'::BLOB AS b, NULL::VARCHAR AS n",
        )
        .expect("typed 查询");
        let cell::CellValue::Float(value) = rows[0][0] else {
            panic!("NaN 必须是 Float，实际 {:?}", rows[0][0]);
        };
        assert!(value.is_nan(), "NaN 要保留，不能落 NULL");
        assert_eq!(rows[0][2], cell::CellValue::Null, "SQL NULL 才是 Null");
    }

    #[test]
    fn materialized_result_set_is_a_registered_process_table() {
        let columns = vec!["a".to_string(), "b".to_string()];
        let rows = vec![
            vec![serde_json::json!(1), serde_json::json!("x")],
            vec![serde_json::json!(2), serde_json::json!("y")],
        ];
        let table = materialize_rows(&columns, &rows, "test").expect("默认物化为临时表");
        assert!(!table.starts_with("tmp_"), "结果集去前缀: {table}");
        assert_eq!(
            DuckDBManager::temp_table_manager().owner_of(&table),
            Some(TempTableSource::Query.default_owner().to_string()),
            "登记到进程面 owner"
        );
        // 物化完就在列表里可见（选择器的数据来源就是这张表清单）
        assert!(list_result_sets().expect("列表").contains(&table));
        // 真读：行数对得上
        let handle = open_for_result_set("结果集").expect("句柄");
        let result = handle
            .run(&format!("SELECT count(*) FROM {table}"))
            .expect("查询");
        assert_eq!(result.total_rows(), 1);
        // 收尾（单例是进程级的，别留给别的用例）
        handle
            .run(&format!("DROP TABLE IF EXISTS {table}"))
            .expect("删表");
    }

    #[test]
    fn result_set_channel_is_the_process_singleton() {
        let handle = open_for_result_set("结果集").expect("拿句柄");
        // 这条断言是口径本身：结果集不在加速/联邦会话里，就在进程单例上
        assert_eq!(handle.channel_label(), "process");
        assert!(handle.has_session());
    }

    #[test]
    fn listing_never_panics_without_any_result_set() {
        // 空列表是正常态（还没跑过查询）；这里只钉「不报错、不 panic」
        assert!(list_result_sets().is_ok());
    }

    #[test]
    fn a_query_temp_table_shows_up_in_the_list() {
        let handle = open_for_result_set("结果集").expect("拿句柄");
        let table =
            crate::duckdb::generate_unique_name(crate::duckdb::TempTableSource::Query, "rs");
        handle
            .run(&format!("CREATE TABLE {table} AS SELECT 1 AS a"))
            .expect("建结果集表");
        // 去前缀档按登记表 owner 归并：测试直建的表要先登记到进程面
        DuckDBManager::register_temp_table(&table, TempTableSource::Query.default_owner());
        let listed = list_result_sets().expect("列表");
        assert!(listed.contains(&table), "列表应含 {table}，实际 {listed:?}");
        // 收尾：别把表留给别的用例（单例是进程级的）
        handle
            .run(&format!("DROP TABLE IF EXISTS {table}"))
            .expect("删表");
    }

    /// 洞察产物（`tmp_i_`）要能在「再分析」入口列出来；而且两个列表**互不串**：
    /// 结果集列表里不该出现样本表，样本列表里也不该出现结果集。
    #[test]
    fn insight_samples_and_result_sets_are_two_separate_lists() {
        let handle = open_for_result_set("洞察产物").expect("拿句柄");
        let sample =
            crate::duckdb::generate_unique_name(crate::duckdb::TempTableSource::Insight, "样本");
        let query =
            crate::duckdb::generate_unique_name(crate::duckdb::TempTableSource::Query, "rs");
        handle
            .run(&format!("CREATE TABLE {sample} AS SELECT 1 AS a"))
            .expect("建样本表");
        handle
            .run(&format!("CREATE TABLE {query} AS SELECT 2 AS b"))
            .expect("建结果集表");
        DuckDBManager::register_temp_table(&query, TempTableSource::Query.default_owner());

        let samples = list_insight_samples().expect("样本列表");
        assert!(samples.contains(&sample), "样本列表应含 {sample}");
        assert!(!samples.contains(&query), "结果集不该混进样本列表");
        assert!(samples.iter().all(|t| t.starts_with("tmp_i_")));

        let result_sets = list_result_sets().expect("结果集列表");
        assert!(result_sets.contains(&query));
        assert!(!result_sets.contains(&sample), "样本不该混进结果集列表");

        handle
            .run(&format!("DROP TABLE IF EXISTS {sample}"))
            .expect("删样本表");
        handle
            .run(&format!("DROP TABLE IF EXISTS {query}"))
            .expect("删结果集表");
    }
}
