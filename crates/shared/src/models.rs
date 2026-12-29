//! Core 内部模型定义
//!
//! 定义 Core 层内部使用的数据模型，包括：
//! - 查询结果结构
//! - 数据值类型
//! - 其他内部数据结构
//!
//! 注意：这些模型会被 api 层重新导出，供前端使用

use arrow::array::*;
use arrow::datatypes::{DataType, TimeUnit};
use arrow::record_batch::RecordBatch;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::fmt;

/// Arrow 批处理类型
pub type ArrowBatch = RecordBatch;

/// 结果载荷：**同一时刻只持一份权威形态**（编译期杜绝双存回潮）。
///
/// - [`QueryPayload::Rows`]：行式权威——DML/DDL 回执、跨进程 JSON 反序列化、插件文本源；
/// - [`QueryPayload::Batches`]：列式权威——驱动 Arrow 交付（列类型的唯一来源）。
///
/// 需要另一形态时按需转换（[`QueryResult::to_rows`]），转换产生的是**消费副本**，
/// 不是第二份权威。S0a-2 之前的形态是 `rows` + `batches` 双字段并存，
/// `with_batches` 无条件把每个批反展开成行值——一份结果物化两遍（台账 #3）。
#[derive(Debug, Clone)]
pub enum QueryPayload {
    /// 行式权威（`Vec<Vec<Value>>`）
    Rows(Vec<Vec<Value>>),
    /// 列式权威（Arrow `RecordBatch` 序列）
    Batches(Vec<ArrowBatch>),
}

impl Default for QueryPayload {
    fn default() -> Self {
        Self::Rows(Vec::new())
    }
}

/// 统一的查询结果
#[derive(Debug, Clone, Type, Default)]
pub struct QueryResult {
    pub columns: Vec<String>,
    /// 列类型名称（从 Arrow Schema 提取）
    pub column_types: Vec<String>,
    #[specta(skip)]
    pub payload: QueryPayload,
    /// 影响的行数（对于 INSERT/UPDATE/DELETE）
    pub affected_rows: Option<u32>,
    /// 是否是只读查询（SELECT）
    pub is_read_only: Option<bool>,
}

impl QueryResult {
    /// 创建空的查询结果
    pub fn empty() -> Self {
        Self {
            columns: vec![],
            column_types: vec![],
            payload: QueryPayload::Rows(vec![]),
            affected_rows: None,
            is_read_only: None,
        }
    }

    /// 创建不含行数据的简单查询结果（用于 DML/DDL 等场景）
    pub fn simple(
        columns: Vec<String>,
        affected_rows: Option<u32>,
        is_read_only: Option<bool>,
    ) -> Self {
        Self {
            columns,
            column_types: vec![],
            payload: QueryPayload::Rows(vec![]),
            affected_rows,
            is_read_only,
        }
    }

    /// 从 Arrow 批处理创建查询结果
    pub fn from_batches(columns: Vec<String>, batches: Vec<ArrowBatch>) -> Self {
        Self::with_batches(columns, batches, Some(true))
    }

    /// 从 Arrow 批创建查询结果（`is_read_only` 由调用方给）
    ///
    /// **列类型从 batch schema 提取**（`arrow_type_to_column_type`），是各驱动
    /// 结果集类型的**唯一来源**——驱动别处再手写 `QueryResult { .. }` 构造时
    /// 不补 `column_types`，列类型就静默丢在无类型档（历史教训见 P0 记录）。
    /// 空 `batches`（0 行结果）没有 schema → 列类型为空 vec（界面按无类型档渲染）。
    ///
    /// S0a-2 起**不再预展开行值**：载荷保持列式单一权威，行式形态由消费方
    /// 经 [`Self::to_rows`] 按需物化（消费副本，非第二份权威）。
    pub fn with_batches(
        columns: Vec<String>,
        batches: Vec<ArrowBatch>,
        is_read_only: Option<bool>,
    ) -> Self {
        Self::with_batches_and_types(columns, Vec::new(), batches, is_read_only)
    }

    /// 同 [`Self::with_batches`]，但**优先用驱动直报的类型名**（`driver_types`）。
    ///
    /// 为什么要这条：`with_batches` 只能从 Arrow schema 反推类型，而 Arrow 是驱动自己
    /// 转出来的**有损中间态**——PG 侧只认 7 种 Arrow 类型，`numeric` / `date` /
    /// `timestamptz` / `jsonb` 全塌成 `Utf8`，下游就永远只能把它们当文本。
    /// 驱动在 `Page.column_types` 里报的原话（`numeric` / `timestamptz` …）才是事实。
    ///
    /// `driver_types` 为空（插件文本协议 / 拿不到元数据的通道）时**退回** Arrow 反推，
    /// 与旧行为一致；给了但与列数不齐（防御）时也退回，不做半信半疑的拼接。
    pub fn with_batches_and_types(
        columns: Vec<String>,
        driver_types: Vec<String>,
        batches: Vec<ArrowBatch>,
        is_read_only: Option<bool>,
    ) -> Self {
        let column_types = if driver_types.len() == columns.len() && !driver_types.is_empty() {
            driver_types
        } else if let Some(batch) = batches.first() {
            batch
                .schema()
                .fields()
                .iter()
                .map(|f| arrow_type_to_column_type(f.data_type()))
                .collect()
        } else {
            vec![]
        };
        Self {
            columns,
            column_types,
            payload: QueryPayload::Batches(batches),
            // 行结果集不声明「影响行数」：v1 曾把 `total_rows` 当作 `affected_rows`，
            // 使 SELECT 也带影响行数、DML 的真实影响行数反而不可信。
            // 写语句的真实影响行数需由驱动层提供（待办见 docs/architecture/editor/editor-dev-plan.md）。
            affected_rows: None,
            is_read_only,
        }
    }

    /// 总行数：从载荷现算（行式数长度、列式累加批行数）。
    ///
    /// **两条来源合一**：此前 `rows` / `batches` 并存时只认 `batches`，
    /// JSON 往返过的结果「明明有行、报 0 行」。
    pub fn total_rows(&self) -> usize {
        match &self.payload {
            QueryPayload::Rows(rows) => rows.len(),
            QueryPayload::Batches(batches) => batches.iter().map(|b| b.num_rows()).sum(),
        }
    }

    /// 检查是否为空。
    pub fn is_empty(&self) -> bool {
        self.total_rows() == 0
    }

    /// 把另一段同构结果拼到本段末尾（洞察取数的分段累计，D4）。
    ///
    /// 两段都列式就**原地追加**（省一次行式往返，类型也不丢）；任一段是行式就
    /// 统一按行式拼接。列名 / 列类型以本段为准——同一条 SQL 各段 schema 相同，
    /// 驱动也按同一列序返回，这里不做半信半疑的列对齐。
    pub fn absorb(&mut self, other: QueryResult) {
        if matches!(
            (&self.payload, &other.payload),
            (QueryPayload::Batches(_), QueryPayload::Batches(_))
        ) {
            if let (QueryPayload::Batches(mine), QueryPayload::Batches(mut theirs)) =
                (&mut self.payload, other.payload)
            {
                mine.append(&mut theirs);
            }
            return;
        }
        let mut rows = self.to_rows();
        rows.extend(other.to_rows());
        self.payload = QueryPayload::Rows(rows);
    }

    /// 截断结果到指定行数（原地操作）
    /// 返回实际截断的行数（0 表示未截断）
    pub fn truncate(&mut self, max_rows: usize) -> usize {
        let total = self.total_rows();
        if total <= max_rows {
            return 0;
        }
        match &mut self.payload {
            QueryPayload::Rows(rows) => {
                rows.truncate(max_rows);
            }
            QueryPayload::Batches(batches) => {
                let mut remaining = max_rows;
                batches.retain_mut(|batch| {
                    if remaining == 0 {
                        return false;
                    }
                    let batch_rows = batch.num_rows();
                    if batch_rows <= remaining {
                        remaining -= batch_rows;
                        true
                    } else {
                        let truncated_batch = batch.slice(0, remaining);
                        *batch = truncated_batch;
                        remaining = 0;
                        true
                    }
                });
            }
        }
        total - max_rows
    }

    /// 按行范围切片（offset, limit）
    /// 保留指定范围的行，丢弃其余
    pub fn slice(&mut self, offset: usize, limit: usize) {
        match &mut self.payload {
            QueryPayload::Rows(rows) => {
                if !rows.is_empty() {
                    let start = offset.min(rows.len());
                    rows.drain(..start);
                    rows.truncate(limit);
                }
            }
            QueryPayload::Batches(batches) => {
                let mut new_batches = Vec::new();
                let mut row_offset = 0usize;
                for batch in batches.drain(..) {
                    let batch_rows = batch.num_rows();
                    let batch_end = row_offset + batch_rows;
                    if batch_end <= offset {
                        row_offset = batch_end;
                        continue;
                    }
                    if row_offset >= offset + limit {
                        break;
                    }
                    let local_start = offset.saturating_sub(row_offset);
                    let local_end = ((offset + limit).saturating_sub(row_offset)).min(batch_rows);
                    if local_start < local_end {
                        let sliced = batch.slice(local_start, local_end - local_start);
                        new_batches.push(sliced);
                    }
                    row_offset = batch_end;
                    if row_offset >= offset + limit {
                        break;
                    }
                }
                *batches = new_batches;
            }
        }
    }

    /// 结果的行数据（`Vec<Vec<Value>>`）——**消费副本**，不是权威的替身。
    ///
    /// 载荷是 [`QueryPayload::Rows`] 就直接克隆；是列式就按需物化（`arrow_value_at`
    /// 逐格取值）。**这一层是行数据的统一口径**——读结果请走它，别直接读载荷。
    pub fn to_rows(&self) -> Vec<Vec<Value>> {
        match &self.payload {
            QueryPayload::Rows(rows) => rows.clone(),
            QueryPayload::Batches(batches) => batches_to_rows(batches, self.columns.len()),
        }
    }

    /// 消费式取行：载荷为行式时零克隆直接移交所有权，列式时按需物化。
    pub fn into_rows(self) -> Vec<Vec<Value>> {
        match self.payload {
            QueryPayload::Rows(rows) => rows,
            QueryPayload::Batches(batches) => batches_to_rows(&batches, self.columns.len()),
        }
    }

    /// 消费式拆解：列名 / 列类型 / 行值（列式载荷在此按需物化成行值）。
    ///
    /// 供跨 crate 的消费边界一次拿全（如 `editor_ports` 的 `table()`），
    /// 不让上层为拿到行值而直接触碰 Arrow。
    pub fn into_parts(self) -> (Vec<String>, Vec<String>, Vec<Vec<Value>>) {
        let Self {
            columns,
            column_types,
            payload,
            ..
        } = self;
        let rows = match payload {
            QueryPayload::Rows(rows) => rows,
            QueryPayload::Batches(batches) => batches_to_rows(&batches, columns.len()),
        };
        (columns, column_types, rows)
    }

    /// 载荷是否为空的行式（无数据也无 schema——DML/DDL 回执的形态）。
    pub fn payload_is_empty_rows(&self) -> bool {
        matches!(&self.payload, QueryPayload::Rows(rows) if rows.is_empty())
    }

    /// 从 Arrow Schema 提取列类型名称（载荷为行式时回退字段值）
    pub fn column_types(&self) -> Vec<String> {
        match &self.payload {
            QueryPayload::Rows(_) => self.column_types.clone(),
            QueryPayload::Batches(batches) => batches
                .first()
                .map(|batch| {
                    batch
                        .schema()
                        .fields()
                        .iter()
                        .map(|f| {
                            match f.data_type() {
                                DataType::Int8
                                | DataType::Int16
                                | DataType::Int32
                                | DataType::Int64
                                | DataType::UInt8
                                | DataType::UInt16
                                | DataType::UInt32
                                | DataType::UInt64 => "INTEGER",
                                DataType::Float16 | DataType::Float32 | DataType::Float64 => {
                                    "FLOAT"
                                }
                                DataType::Utf8 | DataType::LargeUtf8 => "TEXT",
                                DataType::Boolean => "BOOLEAN",
                                DataType::Null => "NULL",
                                DataType::Binary
                                | DataType::LargeBinary
                                | DataType::FixedSizeBinary(_) => "BYTES",
                                // 时间族（2026-11-06 类型面扩展：MySQL DATETIME/DATE/TIME
                                // 直取 Arrow 时间类型后，粗粒度徽标不能再兜底成 TEXT）
                                DataType::Timestamp(_, _) => "DATETIME",
                                DataType::Date32 | DataType::Date64 => "DATE",
                                DataType::Time32(_) | DataType::Time64(_) => "TIME",
                                DataType::Decimal128(_, _) | DataType::Decimal256(_, _) => {
                                    "DECIMAL"
                                }
                                _ => "TEXT",
                            }
                            .to_string()
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

/// 将 Arrow 数据类型映射为细粒度列类型字符串
///
/// 保留更多类型精度，便于前端做类型适配（如格式化、排序、图表渲染）
fn arrow_type_to_column_type(data_type: &DataType) -> String {
    match data_type {
        // 整数
        DataType::Int8 => "INT8",
        DataType::Int16 => "INT16",
        DataType::Int32 => "INT32",
        DataType::Int64 => "INT64",
        DataType::UInt8 => "UINT8",
        DataType::UInt16 => "UINT16",
        DataType::UInt32 => "UINT32",
        DataType::UInt64 => "UINT64",
        // 浮点
        DataType::Float16 => "FLOAT16",
        DataType::Float32 => "FLOAT32",
        DataType::Float64 => "FLOAT64",
        // 文本
        DataType::Utf8 => "VARCHAR",
        DataType::LargeUtf8 => "TEXT",
        // 布尔
        DataType::Boolean => "BOOLEAN",
        // 二进制
        DataType::Binary => "BINARY",
        DataType::LargeBinary => "BLOB",
        DataType::FixedSizeBinary(n) => return format!("FIXED_BINARY({})", n),
        // 日期时间
        DataType::Date32 => "DATE",
        DataType::Date64 => "DATETIME",
        DataType::Time32(_) => "TIME",
        DataType::Time64(_) => "TIME",
        DataType::Timestamp(_, _) => "TIMESTAMP",
        DataType::Duration(_) => "DURATION",
        DataType::Interval(_) => "INTERVAL",
        // 精确数值
        DataType::Decimal128(p, s) => return format!("DECIMAL({},{})", p, s),
        DataType::Decimal256(p, s) => return format!("DECIMAL({},{})", p, s),
        // 结构类型
        DataType::Null => "NULL",
        DataType::List(_) => "LIST",
        DataType::Struct(_) => "STRUCT",
        DataType::Map(_, _) => "MAP",
        DataType::Dictionary(_, _) => "DICTIONARY",
        _ => "TEXT",
    }
    .to_string()
}

/// 列式载荷 → 行值（消费副本）。`to_rows` / `into_parts` 共用的物化实现。
fn batches_to_rows(batches: &[ArrowBatch], columns_len: usize) -> Vec<Vec<Value>> {
    let mut rows = Vec::with_capacity(batches.iter().map(|b| b.num_rows()).sum());
    for batch in batches {
        let num_rows = batch.num_rows();
        for row_idx in 0..num_rows {
            let mut row = Vec::with_capacity(columns_len);
            for col_idx in 0..batch.num_columns() {
                row.push(arrow_value_at(batch.column(col_idx), row_idx));
            }
            rows.push(row);
        }
    }
    rows
}

/// 从 Arrow 数组中提取值（crate 内事实档访问器复用同一取值口径）
pub(crate) fn arrow_value_at(array: &dyn Array, index: usize) -> Value {
    if array.is_null(index) {
        return Value::Null;
    }
    if let Some(arr) = array.as_any().downcast_ref::<StringArray>() {
        return Value::Text(arr.value(index).to_string());
    }
    // 整数位宽不止 Int64：PG 的 `int4` → Int32、`smallint` → Int16、MySQL 无符号 → UInt64…。
    // 漏掉就会被兜底当成文本（旧实现甚至打印整列 Debug），网格里直接看到垃圾值。
    if let Some(arr) = array.as_any().downcast_ref::<Int64Array>() {
        return Value::Int(arr.value(index));
    }
    if let Some(arr) = array.as_any().downcast_ref::<Int32Array>() {
        return Value::Int(i64::from(arr.value(index)));
    }
    if let Some(arr) = array.as_any().downcast_ref::<Int16Array>() {
        return Value::Int(i64::from(arr.value(index)));
    }
    if let Some(arr) = array.as_any().downcast_ref::<Int8Array>() {
        return Value::Int(i64::from(arr.value(index)));
    }
    if let Some(arr) = array.as_any().downcast_ref::<UInt64Array>() {
        let value = arr.value(index);
        // 超出 i64 的值以文本保留精度（不静默截断为负数）
        return match i64::try_from(value) {
            Ok(n) => Value::Int(n),
            Err(_) => Value::Text(value.to_string()),
        };
    }
    if let Some(arr) = array.as_any().downcast_ref::<UInt32Array>() {
        return Value::Int(i64::from(arr.value(index)));
    }
    if let Some(arr) = array.as_any().downcast_ref::<UInt16Array>() {
        return Value::Int(i64::from(arr.value(index)));
    }
    if let Some(arr) = array.as_any().downcast_ref::<UInt8Array>() {
        return Value::Int(i64::from(arr.value(index)));
    }
    if let Some(arr) = array.as_any().downcast_ref::<Float64Array>() {
        return Value::Float(arr.value(index));
    }
    if let Some(arr) = array.as_any().downcast_ref::<Float32Array>() {
        return Value::Float(f64::from(arr.value(index)));
    }
    if let Some(arr) = array.as_any().downcast_ref::<BooleanArray>() {
        return Value::Bool(arr.value(index));
    }
    // 时间族 → **格式化文本**（Value 无 DateTime 变体；网格显示按「YYYY-MM-DD HH:MM:SS」
    // 口径，与 MySQL 原文一致）。无时区语义（MySQL DATETIME 本就无时区），按 UTC 解释。
    //
    // 【B4b】四个 unit 走同一个 `format_timestamp`：旧实现把亚秒部分一律按毫秒截三位，
    // 于是 123 微秒渲染成 `.000`（看着有精度、其实丢了值）。现在亚秒**有值才输出**，
    // 位数按 unit 给（ms=3 / us=6 / ns=9），整数秒列一个字都不多。
    // 时区名不进显示：我们的驱动要么本来无 tz（MySQL DATETIME），要么是绝对时刻
    // （PG timestamptz），按 UTC 渲染即原值；标注留给类型保真矩阵，不在文本里编事实。
    if let Some(arr) = array.as_any().downcast_ref::<TimestampSecondArray>() {
        return Value::Text(format_timestamp(arr.value(index), TimeUnit::Second));
    }
    if let Some(arr) = array.as_any().downcast_ref::<TimestampMillisecondArray>() {
        return Value::Text(format_timestamp(arr.value(index), TimeUnit::Millisecond));
    }
    if let Some(arr) = array.as_any().downcast_ref::<TimestampMicrosecondArray>() {
        return Value::Text(format_timestamp(arr.value(index), TimeUnit::Microsecond));
    }
    if let Some(arr) = array.as_any().downcast_ref::<TimestampNanosecondArray>() {
        return Value::Text(format_timestamp(arr.value(index), TimeUnit::Nanosecond));
    }
    if let Some(arr) = array.as_any().downcast_ref::<Date32Array>() {
        let date = chrono::NaiveDate::from_num_days_from_ce_opt(arr.value(index) + 719_163);
        return match date {
            Some(d) => Value::Text(d.format("%Y-%m-%d").to_string()),
            None => Value::Text("<date out of range>".into()),
        };
    }
    // 【B4b】Date64 是「毫秒 since epoch」的日期类型，语义与 Date32 同一个逻辑类型。
    // 兜底会渲染成 `2024-01-01T00:00:00`（带 T 的 datetime），和 Date32 的 `2024-01-01`
    // 在同一列里口径分裂——显式按日期输出。
    if let Some(arr) = array.as_any().downcast_ref::<Date64Array>() {
        let ms = arr.value(index);
        return match chrono::DateTime::from_timestamp_millis(ms) {
            Some(dt) => Value::Text(dt.format("%Y-%m-%d").to_string()),
            None => Value::Text("<date out of range>".into()),
        };
    }
    if let Some(arr) = array.as_any().downcast_ref::<Time32SecondArray>() {
        return Value::Text(format_time(arr.value(index).into(), TimeUnit::Second));
    }
    if let Some(arr) = array.as_any().downcast_ref::<Time32MillisecondArray>() {
        return Value::Text(format_time(arr.value(index).into(), TimeUnit::Millisecond));
    }
    if let Some(arr) = array.as_any().downcast_ref::<Time64MicrosecondArray>() {
        return Value::Text(format_time(arr.value(index), TimeUnit::Microsecond));
    }
    if let Some(arr) = array.as_any().downcast_ref::<Time64NanosecondArray>() {
        return Value::Text(format_time(arr.value(index), TimeUnit::Nanosecond));
    }
    // DECIMAL → **保精度文本**（i128 + scale 手写还原，不走 display 兜底——
    // 其对 Decimal 的分组/负数处理不透明）
    if let Some(arr) = array.as_any().downcast_ref::<Decimal128Array>() {
        let (v, scale) = (arr.value(index), arr.scale());
        return Value::Text(format_decimal_i128(v, scale));
    }
    if let Some(arr) = array.as_any().downcast_ref::<BinaryArray>() {
        return Value::Bytes(arr.value(index).to_vec());
    }
    // 【B4b】LargeUtf8 / Utf8View / LargeBinary / FixedSizeBinary 显式取值。
    // 此前它们落兜底：内容对，但 BLOB 变成「无 0x 前缀的十六进制文本」（`00ff`），
    // 与纯 Binary 列的 `Bytes`（Display 是 `0x00ff`）又是两套口径。
    if let Some(arr) = array.as_any().downcast_ref::<LargeStringArray>() {
        return Value::Text(arr.value(index).to_string());
    }
    if let Some(arr) = array.as_any().downcast_ref::<StringViewArray>() {
        return Value::Text(arr.value(index).to_string());
    }
    if let Some(arr) = array.as_any().downcast_ref::<LargeBinaryArray>() {
        return Value::Bytes(arr.value(index).to_vec());
    }
    if let Some(arr) = array.as_any().downcast_ref::<FixedSizeBinaryArray>() {
        return Value::Bytes(arr.value(index).to_vec());
    }
    // 兜底：交给 Arrow 的单值格式化（Decimal256 / Float16 / Interval / Struct 等能正常显示成文本）。
    // 旧实现是 `format!("{:?}", array)`——把**整列**打印进每个格子（既显示垃圾，又是 O(n²)）。
    // Decimal256 实测走兜底即保精度（`1234567890.12345678901234567890`，scale 尾零也在），
    // 所以不另写分支；`value_fidelity` 测试把它锁住。
    Value::Text(
        arrow::util::display::array_value_to_string(array, index)
            .unwrap_or_else(|_| format!("<{}>", array.data_type())),
    )
}

/// Decimal128 → 保精度文本（i128 mantissa + scale）。
/// 负 scale（Arrow 允许）按整数补零还原；算法与 SQL DECIMAL 字符串语义一致。
fn format_decimal_i128(v: i128, scale: i8) -> String {
    if scale <= 0 {
        return format!("{v}{}", "0".repeat((-scale as i32).max(0) as usize));
    }
    // SQL DECIMAL 语义：**保留 scale 位小数**（不截尾零——DECIMAL(10,2) 的 90 分位
    // 显示 ".90" 而非 ".9"，与 MySQL/PG 原文一致）
    let scale = scale as usize;
    let neg = v < 0;
    let digits = v.unsigned_abs().to_string();
    let sign = if neg { "-" } else { "" };
    if digits.len() <= scale {
        let frac = format!("{}{}", "0".repeat(scale - digits.len()), digits);
        format!("{sign}0.{frac}")
    } else {
        let (int_part, frac_part) = digits.split_at(digits.len() - scale);
        format!("{sign}{int_part}.{frac_part}")
    }
}

/// 整数秒 + unit → "YYYY-MM-DD HH:MM:SS[.亚秒]"。
///
/// 【B4b】亚秒**有值才输出**，位数按 unit 给（ms=3 / us=6 / ns=9）：
/// 旧实现把任何亚秒一律按毫秒截三位，`…00.000123` 会渲染成 `…00.000`——
/// 看着有精度、其实把值丢了。整秒值输出与旧口径逐字一致（不无故变宽）。
fn format_timestamp(v: i64, unit: TimeUnit) -> String {
    let (secs, sub, digits) = split_unit(v, unit);
    match chrono::DateTime::from_timestamp(secs, 0) {
        Some(dt) => {
            let base = dt.format("%Y-%m-%d %H:%M:%S").to_string();
            if sub == 0 {
                base
            } else {
                format!("{base}.{sub:0width$}", width = digits)
            }
        }
        None => format!("<timestamp {v}>"),
    }
}

/// 当日时间 + unit → "HH:MM:SS[.亚秒]"，位数规则同 [`format_timestamp`]。
fn format_time(v: i64, unit: TimeUnit) -> String {
    let (secs_of_day, sub, digits) = split_unit(v, unit);
    let (h, rem) = (secs_of_day / 3600, secs_of_day % 3600);
    let (m, sec) = (rem / 60, rem % 60);
    if sub == 0 {
        format!("{h:02}:{m:02}:{sec:02}")
    } else {
        format!("{h:02}:{m:02}:{sec:02}.{sub:0width$}", width = digits)
    }
}

/// 把某 unit 下的计数值拆成（整秒, 亚秒余数, 亚秒位数）。
fn split_unit(v: i64, unit: TimeUnit) -> (i64, i64, usize) {
    match unit {
        TimeUnit::Second => (v, 0, 0),
        TimeUnit::Millisecond => (v.div_euclid(1_000), v.rem_euclid(1_000), 3),
        TimeUnit::Microsecond => (v.div_euclid(1_000_000), v.rem_euclid(1_000_000), 6),
        TimeUnit::Nanosecond => (v.div_euclid(1_000_000_000), v.rem_euclid(1_000_000_000), 9),
    }
}

/// 序列化支持
///
/// `rows` / `total_rows` 是**跨进程契约字段**（前端 / 插件的 JSON），而驱动交付的
/// 是 Arrow `Batches` 载荷。所以这两个字段在这里**按载荷现算**：直接发载荷的话，
/// JSON 里 `rows` 恒为 `[]`、`total_rows` 恒为 0，读它的消费者拿到的是「有列名、
/// 零行」——洞察侧为此踩过一次空表（见 `insight::service::result_columns_and_rows`
/// 的注释与回归）。
///
/// 进程内消费者**不必**经过这里：直接 [`QueryResult::to_rows`] 更省一次物化。
impl Serialize for QueryResult {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;
        // 载荷为行式（JSON 往返 / DML 回执）直接发；列式才按需物化，别白算一遍。
        let (rows, total_rows) = match &self.payload {
            QueryPayload::Rows(rows) => (rows.clone(), rows.len() as u32),
            QueryPayload::Batches(_) => (self.to_rows(), self.total_rows() as u32),
        };
        let mut state = serializer.serialize_struct("QueryResult", 6)?;
        state.serialize_field("columns", &self.columns)?;
        state.serialize_field("column_types", &self.column_types)?;
        state.serialize_field("rows", &rows)?;
        state.serialize_field("affected_rows", &self.affected_rows)?;
        state.serialize_field("is_read_only", &self.is_read_only)?;
        state.serialize_field("total_rows", &total_rows)?;
        state.end()
    }
}

impl<'de> Deserialize<'de> for QueryResult {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct QueryResultHelper {
            columns: Vec<String>,
            column_types: Option<Vec<String>>,
            rows: Option<Vec<Vec<Value>>>,
            // 兼容旧 JSON（载荷行数现算，不落字段）
            #[allow(dead_code)]
            total_rows: Option<u32>,
            affected_rows: Option<u32>,
            is_read_only: Option<bool>,
        }
        let helper = QueryResultHelper::deserialize(deserializer)?;
        Ok(Self {
            columns: helper.columns,
            column_types: helper.column_types.unwrap_or_default(),
            payload: QueryPayload::Rows(helper.rows.unwrap_or_default()),
            affected_rows: helper.affected_rows,
            is_read_only: helper.is_read_only,
        })
    }
}

/// 一行数据（列值数组）
pub type Row = Vec<Value>;

/// 与 SQL 类型兼容的值
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Type)]
#[serde(untagged)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => write!(f, "NULL"),
            Value::Bool(v) => write!(f, "{}", v),
            Value::Int(v) => write!(f, "{}", v),
            Value::Float(v) => write!(f, "{}", v),
            Value::Text(v) => write!(f, "{}", v),
            // 【B4b】二进制统一成可逆的 `0x<小写hex>`。旧实现是 `{:?}`（`[0, 255]`），
            // 而兜底出来的 BLOB 是 `00ff`、SQLite 混合列是 `0x00ff`——同一格数据三套口径，
            // 且 `[0, 255]` 无法从文本还原回字节。
            Value::Bytes(v) => write!(f, "{}", format_bytes_hex(v)),
        }
    }
}

/// 字节 → `0x<小写hex>`（可逆，跨「显示 / JSON / 洞察」统一的唯一口径）。
pub fn format_bytes_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(2 + bytes.len() * 2);
    out.push_str("0x");
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

impl Value {
    /// `Value` → JSON 值（建 DuckDB 临时表 / 跨进程契约用）。
    ///
    /// `Bytes` 与显示口径一致走 `0x<hex>`：旧实现是有损 UTF-8（`[0, 255]` →
    /// `"\0\u{FFFD}"`），非 UTF-8 字节变成替换符、不可逆；洞察里也只会被当文本看，
    /// hex 至少能原样还原。
    pub fn to_json(self) -> serde_json::Value {
        match self {
            Value::Null => serde_json::Value::Null,
            Value::Bool(v) => serde_json::Value::Bool(v),
            Value::Int(v) => serde_json::Value::Number(v.into()),
            Value::Float(v) => serde_json::Number::from_f64(v)
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null),
            Value::Text(v) => serde_json::Value::String(v),
            Value::Bytes(v) => serde_json::Value::String(format_bytes_hex(&v)),
        }
    }

    /// 获取值的类型名称
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "NULL",
            Value::Bool(_) => "BOOLEAN",
            Value::Int(_) => "INTEGER",
            Value::Float(_) => "FLOAT",
            Value::Text(_) => "TEXT",
            Value::Bytes(_) => "BYTES",
        }
    }

    /// 检查是否为 NULL
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// 尝试转换为 i64
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(v) => Some(*v),
            Value::Float(v) => Some(*v as i64),
            Value::Text(v) => v.parse().ok(),
            _ => None,
        }
    }

    /// 尝试转换为 f64
    pub fn as_float(&self) -> Option<f64> {
        match self {
            Value::Float(v) => Some(*v),
            Value::Int(v) => Some(*v as f64),
            Value::Text(v) => v.parse().ok(),
            _ => None,
        }
    }

    /// 尝试转换为字符串（文本化口径与 `Display` 一致：二进制走 `0x<hex>`）。
    pub fn as_text(&self) -> Option<String> {
        match self {
            Value::Text(v) => Some(v.clone()),
            Value::Int(v) => Some(v.to_string()),
            Value::Float(v) => Some(v.to_string()),
            Value::Bool(v) => Some(v.to_string()),
            Value::Bytes(v) => Some(format_bytes_hex(v)),
            Value::Null => None,
        }
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Text(s.to_string())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::Text(s)
    }
}

impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Value::Int(v)
    }
}

impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Value::Int(v as i64)
    }
}

impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Float(v)
    }
}

impl From<f32> for Value {
    fn from(v: f32) -> Self {
        Value::Float(v as f64)
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}

impl From<Vec<u8>> for Value {
    fn from(v: Vec<u8>) -> Self {
        Value::Bytes(v)
    }
}

impl<T> From<Option<T>> for Value
where
    T: Into<Value>,
{
    fn from(v: Option<T>) -> Self {
        match v {
            Some(val) => val.into(),
            None => Value::Null,
        }
    }
}

/// Arrow → Value 的映射回归
///
/// 背景（实测）：各驱动只填 `batches`，上层取值一律经 `arrow_value_at`。
/// 这里固定两件事——**驱动实际产出的位宽都要认**（PG 的 `int4` 是 Int32、MySQL 无符号是 UInt64）、
/// 以及**兜底不得是整列 Debug 文本**（旧实现把整列打印进每个单元格，既显示垃圾又是 O(n²)）。
#[cfg(test)]
mod value_mapping_tests {
    use super::*;
    use arrow::datatypes::{Field, Schema};
    use std::sync::Arc;

    fn from_arrays(names: &[&str], arrays: Vec<ArrayRef>) -> QueryResult {
        let fields: Vec<Field> = names
            .iter()
            .zip(arrays.iter())
            .map(|(name, array)| Field::new(*name, array.data_type().clone(), true))
            .collect();
        let schema = Arc::new(Schema::new(fields));
        let batch = RecordBatch::try_new(schema, arrays).expect("构造 RecordBatch");

        QueryResult::from_batches(
            names.iter().map(|name| (*name).to_string()).collect(),
            vec![batch],
        )
    }

    #[test]
    fn numeric_widths_are_mapped_to_values() {
        let result = from_arrays(
            &["i32", "u64", "f32"],
            vec![
                Arc::new(Int32Array::from(vec![Some(7), None])),
                Arc::new(UInt64Array::from(vec![Some(9), Some(11)])),
                Arc::new(Float32Array::from(vec![Some(1.5), None])),
            ],
        );
        let rows = result.to_rows();

        assert_eq!(rows[0][0], Value::Int(7));
        assert_eq!(rows[1][0], Value::Null);
        assert_eq!(rows[0][1], Value::Int(9), "UInt64 必须映射为整数");
        assert_eq!(rows[1][1], Value::Int(11));
        assert_eq!(rows[0][2], Value::Float(1.5));
        assert_eq!(rows[1][2], Value::Null);
    }

    #[test]
    fn unmapped_types_fall_back_to_single_value_text() {
        let result = from_arrays(
            &["d"],
            vec![Arc::new(Date32Array::from(vec![Some(19_000)]))],
        );

        match &result.to_rows()[0][0] {
            Value::Text(text) => {
                assert!(!text.contains("Array"), "兜底不应是数组 Debug 文本：{text}");
                assert!(!text.is_empty(), "兜底应有可读内容");
            }
            other => panic!("Date32 应退化为文本，实际：{other:?}"),
        }
    }

    #[test]
    fn huge_unsigned_values_keep_precision() {
        let result = from_arrays(
            &["u64"],
            vec![Arc::new(UInt64Array::from(vec![Some(u64::MAX)]))],
        );

        assert_eq!(
            result.to_rows()[0][0],
            Value::Text(u64::MAX.to_string()),
            "超出 i64 的无符号值必须保留精度，不得静默截断"
        );
    }

    /// **纯列式载荷**（native 驱动的形态）序列化时，`rows` / `total_rows`
    /// 必须按 Arrow 现算出来。
    ///
    /// 回归：此前直接发字段 → JSON 里 `rows: []` / `total_rows: 0`，读 JSON 的消费者
    /// 拿到的是「有列名、零行」——结果筛选建临时表、洞察取样本都因此拿过空表。
    #[test]
    fn serializing_batches_only_result_fills_the_json_contract() {
        let batch = RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new(
                "id",
                arrow::datatypes::DataType::Int64,
                false,
            )])),
            vec![Arc::new(Int64Array::from(vec![7, 9]))],
        )
        .expect("构造 RecordBatch");
        let result = QueryResult::from_batches(vec!["id".to_string()], vec![batch]);
        assert!(
            matches!(&result.payload, QueryPayload::Batches(batches) if batches.len() == 1),
            "前提：驱动交付纯列式载荷，不存在行式权威"
        );
        assert_eq!(result.total_rows(), 2);

        let json = serde_json::to_value(&result).expect("序列化");
        assert_eq!(json["columns"][0], "id");
        assert_eq!(json["total_rows"], 2, "契约里的 total_rows 要现算");
        assert_eq!(json["rows"].as_array().map(Vec::len), Some(2), "行也要现算");
        assert_eq!(
            json["rows"][1][0], 9,
            "`Value` 是 untagged：整数就是 JSON 数字"
        );

        // 往返一趟：反序列化出来的载荷是行式 —— 三个口径（载荷 / 方法 / to_rows）
        // 必须给出同一个答案。
        let back: QueryResult = serde_json::from_value(json).expect("反序列化");
        assert_eq!(back.total_rows(), 2);
        assert_eq!(back.to_rows().len(), 2, "`to_rows()` 同理");
        assert!(!back.is_empty());
    }

    /// P0：`with_batches` 必须从 Arrow schema 提取 `column_types`（驱动直连路径的
    /// 列类型唯一来源），`is_read_only` 按调用方给；空 batches 给空类型。
    /// S0a-2 回归：载荷必须是纯 `Batches` 形态，不再预展开行值。
    #[test]
    fn with_batches_extracts_column_types_and_read_only() {
        let result = from_arrays(
            &["id", "name"],
            vec![
                Arc::new(Int64Array::from(vec![Some(1)])),
                Arc::new(StringArray::from(vec![Some("x")])),
            ],
        );
        assert_eq!(
            result.column_types,
            vec!["INT64".to_string(), "VARCHAR".to_string()],
            "列类型要从 batch schema 提取（Int64→INT64、Utf8→VARCHAR）"
        );
        // from_batches 固定 is_read_only = Some(true)
        assert_eq!(result.is_read_only, Some(true));
        // S0a-2：不预展开行值——载荷是列式单一权威，行数从载荷现算
        assert!(matches!(&result.payload, QueryPayload::Batches(_)));
        assert_eq!(result.total_rows(), 1);
        assert_eq!(result.to_rows()[0][0], Value::Int(1));

        let empty = QueryResult::with_batches(vec!["id".to_string()], vec![], Some(false));
        assert!(
            empty.column_types.is_empty(),
            "空 batches 无 schema → 无类型档"
        );
        assert_eq!(empty.is_read_only, Some(false), "is_read_only 由调用方透传");
        assert!(
            empty.is_empty()
                && matches!(empty.payload, QueryPayload::Batches(batches) if batches.is_empty())
        );
    }

    /// K5b：驱动直报的类型名**优先于** Arrow 反推，且长度不合法的 `driver_types` 一律退回。
    ///
    /// 这是"不失真"的唯一开关：`driver_types` 能说 `numeric` / `timestamptz` / `decimal(10,2)`，
    /// Arrow 只能说 `INT64` / `VARCHAR` ——后者落到建表就是精度丢失与字典序排序。
    #[test]
    fn driver_types_win_over_arrow_guesses() {
        let batch = |arrays: Vec<ArrayRef>| {
            let fields: Vec<Field> = ["amount", "d"]
                .iter()
                .zip(arrays.iter())
                .map(|(name, array)| Field::new(*name, array.data_type().clone(), true))
                .collect();
            RecordBatch::try_new(Arc::new(Schema::new(fields)), arrays).expect("批")
        };
        let batches = vec![batch(vec![
            Arc::new(StringArray::from(vec![Some("12.34")])),
            Arc::new(StringArray::from(vec![Some("2026-12-04")])),
        ])];

        // 1. 驱动给了原话 → 用原话，不看 Arrow（Arrow 这边两列都是 Utf8）。
        let reported = QueryResult::with_batches_and_types(
            vec!["amount".to_string(), "d".to_string()],
            vec!["numeric".to_string(), "date".to_string()],
            batches.clone(),
            Some(true),
        );
        assert_eq!(
            reported.column_types,
            vec!["numeric".to_string(), "date".to_string()]
        );

        // 2. 驱动没说话（空 vec）→ 退回 Arrow 反推，保持旧行为。
        let silent = QueryResult::with_batches_and_types(
            vec!["amount".to_string(), "d".to_string()],
            vec![],
            batches.clone(),
            Some(true),
        );
        assert_eq!(
            silent.column_types,
            vec!["VARCHAR".to_string(), "VARCHAR".to_string()]
        );

        // 3. 长度对不上（比列少 / 比列多）→ 视为不可信，同样退回。
        //    宁可退回已知的粗糙，也不要错位的类型贴到别的列上。
        let short = QueryResult::with_batches_and_types(
            vec!["amount".to_string(), "d".to_string()],
            vec!["numeric".to_string()],
            batches.clone(),
            Some(true),
        );
        assert_eq!(short.column_types.len(), 2, "错位的类型宁可不要");

        let long = QueryResult::with_batches_and_types(
            vec!["amount".to_string()],
            vec!["numeric".to_string(), "date".to_string()],
            batches,
            Some(true),
        );
        assert_eq!(
            long.column_types,
            vec!["VARCHAR".to_string(), "VARCHAR".to_string()],
            "多出来的类型不许贴到列上：退回 Arrow 反推（这里的 Arrow 口径就是 VARCHAR）"
        );
    }
}

#[cfg(test)]
mod time_format_tests {
    use super::*;
    use arrow::array::{Date32Array, TimestampMicrosecondArray};
    use arrow::datatypes::DataType;
    use std::sync::Arc;

    /// 2026-11-06 类型面扩展：时间 Arrow 数组 → 网格文本（"YYYY-MM-DD HH:MM:SS"）。
    #[test]
    fn arrow_time_values_format_as_readable_text() {
        let arr = TimestampMicrosecondArray::from(vec![
            Some(1_735_689_600_000_000), // 2025-01-01 00:00:00 UTC
            None,
        ]);
        assert_eq!(
            arrow_value_at(&arr, 0),
            Value::Text("2025-01-01 00:00:00".into())
        );
        assert_eq!(arrow_value_at(&arr, 1), Value::Null);
        assert_eq!(
            arr.data_type(),
            &DataType::Timestamp(arrow::datatypes::TimeUnit::Microsecond, None)
        );

        let days = Date32Array::from(vec![Some(19_723)]); // 2024-01-01
        assert_eq!(arrow_value_at(&days, 0), Value::Text("2024-01-01".into()));
    }

    /// 2026-11-06 第二步：DECIMAL 保精度显示（i128 + scale 手写还原）。
    #[test]
    fn decimal128_formats_with_exact_scale() {
        use arrow::array::Decimal128Array;
        use arrow::datatypes::DataType;

        // DECIMAL(10,2)：12345678.90（mantissa = 1234567890）
        let arr = Decimal128Array::from(vec![Some(1_234_567_890)])
            .with_precision_and_scale(10, 2)
            .expect("合法 p/s");
        assert_eq!(arrow_value_at(&arr, 0), Value::Text("12345678.90".into()));
        // 负数（保留 scale 位小数：-12.300，DECIMAL(10,3) 原文语义）
        let neg = Decimal128Array::from(vec![Some(-12_300)])
            .with_precision_and_scale(10, 3)
            .expect("合法 p/s");
        assert_eq!(arrow_value_at(&neg, 0), Value::Text("-12.300".into()));
        // 纯小数（整数部分为 0）
        let frac = Decimal128Array::from(vec![Some(45)])
            .with_precision_and_scale(5, 4)
            .expect("合法 p/s");
        assert_eq!(arrow_value_at(&frac, 0), Value::Text("0.0045".into()));
        assert_eq!(arr.data_type(), &DataType::Decimal128(10, 2));
    }

    /// column_types 粗粒度：时间 Arrow 类型不再兜底成 TEXT。
    #[test]
    fn column_types_keep_time_family() {
        use arrow::datatypes::{Field, Schema, TimeUnit};
        let schema = Arc::new(Schema::new(vec![
            Field::new("t", DataType::Timestamp(TimeUnit::Microsecond, None), true),
            Field::new("d", DataType::Date32, true),
        ]));
        let batch = RecordBatch::new_empty(schema);
        let result = QueryResult::from_batches(vec!["t".into(), "d".into()], vec![batch]);
        assert_eq!(result.column_types(), vec!["DATETIME", "DATE"]);
    }

    fn int_batch(values: Vec<i64>) -> ArrowBatch {
        use arrow::datatypes::{Field, Schema};
        let schema = Arc::new(Schema::new(vec![Field::new("n", DataType::Int64, false)]));
        RecordBatch::try_new(schema, vec![Arc::new(Int64Array::from(values))]).expect("构造 batch")
    }

    /// D4：两段列式结果拼接只做 Arrow 原地追加（行数相加、列名以本段为准）。
    #[test]
    fn absorb_concatenates_columnar_batches() {
        let mut first = QueryResult::from_batches(vec!["n".into()], vec![int_batch(vec![1, 2, 3])]);
        let second = QueryResult::from_batches(vec!["n".into()], vec![int_batch(vec![4, 5])]);

        first.absorb(second);

        assert_eq!(first.total_rows(), 5);
        assert_eq!(first.columns, vec!["n".to_string()]);
        assert!(
            matches!(first.payload, QueryPayload::Batches(_)),
            "保持列式"
        );
    }

    /// D4：行式 + 列式混合拼接统一落行式，不丢任何一段。
    #[test]
    fn absorb_mixed_payloads_fall_back_to_rows() {
        let mut first = QueryResult {
            columns: vec!["n".into()],
            payload: QueryPayload::Rows(vec![vec![Value::Int(1)]]),
            ..QueryResult::empty()
        };
        let second = QueryResult::from_batches(vec!["n".into()], vec![int_batch(vec![2])]);

        first.absorb(second);

        assert_eq!(first.total_rows(), 2);
        assert!(matches!(first.payload, QueryPayload::Rows(_)), "混合落行式");
    }
}
