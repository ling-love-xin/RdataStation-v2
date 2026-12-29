//! 将 DuckDB 行转换为 Arrow 批处理
//!
//! 自 v1 `core/driver/native/duckdb.rs` 抽取；driver（native duckdb 实现）与
//! engine duckdb（executor/accel）两侧共用。
//!
//! **【B4d】两遍转换：先判列形状，再统一填值。**
//!
//! 旧实现单遍 push：每个值只往「自己那一类」的 `Vec` 里塞一项，NULL 塞五类各一项。
//! 于是混合列（DuckDB 的 `UNION`/`CASE` 能产出 int 与 text 共存的一列）里，
//! 被选中的那个 `Vec` 长度 ≠ 行数——`RecordBatch::try_new` 直接报错，或者错位。
//!
//! 同一次取证还确认了两处**改值**：
//! - `UBigInt`/`HugeInt`/`UHugeInt` 一律 `as i64`：`u64::MAX` 变成 `-1`，i128 高位数被切掉。
//!   现在越界即整列转十进制文本（`Value` 没有 u64/u128 变体，文本是唯一能保精度的位置）。
//! - 时间戳/时间一律经 `display_text` → 文本，而那条路径按**微秒**截断，
//!   `TIMESTAMP_NS` 的纳秒 3 位直接没了。现在纯时间列落 Arrow 原生时间数组
//!   （`format_timestamp` 按 unit 给 3/6/9 位），混合才退文本。
//!
//! 已知降级（不是失真，逐格标在类型保真矩阵里）：`DECIMAL` 落文本（
//! `duckdb::types::Decimal` 的 width/scale 字段私有、无访问器，构造
//! `Decimal128Array` 只能靠反解字符串，得不偿失）；区间 / 容器 / Enum 同属文本档。
use std::sync::Arc;

use arrow::array::{
    ArrayRef, BinaryArray, BooleanArray, Date32Array, Float64Array, Int64Array, StringArray,
    Time32MillisecondArray, Time32SecondArray, Time64MicrosecondArray, Time64NanosecondArray,
    TimestampMicrosecondArray, TimestampMillisecondArray, TimestampNanosecondArray,
    TimestampSecondArray,
};
use arrow::datatypes::{Field, Schema, TimeUnit as ArrowUnit};
use arrow::record_batch::RecordBatch;

use crate::error::{CoreError, DatabaseError};
use crate::models::ArrowBatch;

/// 列形状（判定期产物；决定用哪个 Arrow 数组装配）。
#[derive(Debug, Clone, Copy, PartialEq)]
enum ColumnKind {
    /// 多态文本：Decimal / Interval / Enum / 容器 / 文本与别的族混合。
    Text,
    /// 整数越界（>i64 的 UBigInt / HugeInt / UHugeInt）：整列十进制文本保精度。
    WideInt,
    Timestamp(ArrowUnit),
    Date32,
    Time64(ArrowUnit),
    Binary,
    Float64,
    Int64,
    Boolean,
}

fn duck_unit_to_arrow(unit: duckdb::types::TimeUnit) -> ArrowUnit {
    match unit {
        duckdb::types::TimeUnit::Second => ArrowUnit::Second,
        duckdb::types::TimeUnit::Millisecond => ArrowUnit::Millisecond,
        duckdb::types::TimeUnit::Microsecond => ArrowUnit::Microsecond,
        duckdb::types::TimeUnit::Nanosecond => ArrowUnit::Nanosecond,
    }
}

#[derive(Default)]
struct ColumnFlags {
    text: bool,
    wide_int: bool,
    has_int: bool,
    has_float: bool,
    has_bool: bool,
    has_blob: bool,
    has_date: bool,
    timestamp: Option<ArrowUnit>,
    timestamp_mixed: bool,
    time: Option<ArrowUnit>,
    time_mixed: bool,
}

impl ColumnFlags {
    /// 记一次时间单位：同列出现两种 unit = 混合，只能退文本。
    fn note_timestamp(&mut self, unit: ArrowUnit) {
        match self.timestamp {
            Some(existing) if existing != unit => self.timestamp_mixed = true,
            Some(_) => {}
            None => self.timestamp = Some(unit),
        }
    }

    fn note_time(&mut self, unit: ArrowUnit) {
        match self.time {
            Some(existing) if existing != unit => self.time_mixed = true,
            Some(_) => {}
            None => self.time = Some(unit),
        }
    }

    /// 由窄到宽取列形状：出现多态文本就整列文本（保内容优先）。
    fn kind(&self) -> ColumnKind {
        if self.text {
            return ColumnKind::Text;
        }
        if self.wide_int {
            return ColumnKind::WideInt;
        }
        if let Some(unit) = self.timestamp {
            return if self.timestamp_mixed {
                ColumnKind::Text
            } else {
                ColumnKind::Timestamp(unit)
            };
        }
        if self.has_date {
            return ColumnKind::Date32;
        }
        if let Some(unit) = self.time {
            return if self.time_mixed {
                ColumnKind::Text
            } else {
                ColumnKind::Time64(unit)
            };
        }
        if self.has_blob {
            return ColumnKind::Binary;
        }
        if self.has_float {
            return ColumnKind::Float64;
        }
        if self.has_int {
            return ColumnKind::Int64;
        }
        if self.has_bool {
            return ColumnKind::Boolean;
        }
        // 全 NULL 列：没有类型可推断，文本是安全默认（与旧实现一致）。
        ColumnKind::Text
    }
}

/// 整数变体 → （是否越界 i64, i64 值）。
fn int_parts(value: &duckdb::types::Value) -> Option<(bool, i64)> {
    use duckdb::types::Value;
    match value {
        Value::TinyInt(i) => Some((false, i64::from(*i))),
        Value::SmallInt(i) => Some((false, i64::from(*i))),
        Value::Int(i) => Some((false, i64::from(*i))),
        Value::BigInt(i) => Some((false, *i)),
        Value::UTinyInt(i) => Some((false, i64::from(*i))),
        Value::USmallInt(i) => Some((false, i64::from(*i))),
        Value::UInt(i) => Some((false, i64::from(*i))),
        Value::UBigInt(i) => Some(match i64::try_from(*i) {
            Ok(n) => (false, n),
            Err(_) => (true, 0),
        }),
        Value::HugeInt(i) => Some(match i64::try_from(*i) {
            Ok(n) => (false, n),
            Err(_) => (true, 0),
        }),
        Value::UHugeInt(i) => Some(match i64::try_from(*i) {
            Ok(n) => (false, n),
            Err(_) => (true, 0),
        }),
        _ => None,
    }
}

/// 整数变体 → 十进制文本（越界也不丢位）。
fn int_decimal_text(value: &duckdb::types::Value) -> Option<String> {
    use duckdb::types::Value;
    match value {
        Value::TinyInt(i) => Some(i.to_string()),
        Value::SmallInt(i) => Some(i.to_string()),
        Value::Int(i) => Some(i.to_string()),
        Value::BigInt(i) => Some(i.to_string()),
        Value::UTinyInt(i) => Some(i.to_string()),
        Value::USmallInt(i) => Some(i.to_string()),
        Value::UInt(i) => Some(i.to_string()),
        Value::UBigInt(i) => Some(i.to_string()),
        Value::HugeInt(i) => Some(i.to_string()),
        Value::UHugeInt(i) => Some(i.to_string()),
        _ => None,
    }
}

pub fn duckdb_rows_to_arrow(
    columns: &[String],
    rows: &[Vec<duckdb::types::Value>],
) -> Result<ArrowBatch, CoreError> {
    let mut arrays: Vec<ArrayRef> = Vec::with_capacity(columns.len());

    for (col_idx, name) in columns.iter().enumerate() {
        // 第一遍：判列形状。缺列是驱动内部错误，报出来（不补 NULL 混进行里）。
        let mut flags = ColumnFlags::default();
        for (row_idx, row) in rows.iter().enumerate() {
            let Some(value) = row.get(col_idx) else {
                return Err(CoreError::database(DatabaseError::Driver {
                    db_type: "duckdb".to_string(),
                    operation: "row_decode".to_string(),
                    source: format!(
                        "第 {row_idx} 行缺第 {col_idx} 列（{name}）：结果行数与列名不一致"
                    ),
                }));
            };
            use duckdb::types::Value;
            match value {
                Value::Null => {}
                Value::Boolean(_) => flags.has_bool = true,
                Value::Float(_) | Value::Double(_) => flags.has_float = true,
                Value::Timestamp(unit, _) => flags.note_timestamp(duck_unit_to_arrow(*unit)),
                Value::Date32(_) => flags.has_date = true,
                Value::Time64(unit, _) => flags.note_time(duck_unit_to_arrow(*unit)),
                Value::Blob(_) | Value::Geometry(_) => flags.has_blob = true,
                Value::Text(_) | Value::Enum(_) => flags.text = true,
                // DECIMAL 的 width/scale 不可读，构造 Decimal128Array 只能反解字符串；
                // 区间 / 容器 / Union 本就无 Arrow 对位类型。统一落文本，值不丢。
                Value::Decimal(_)
                | Value::Interval { .. }
                | Value::List(_)
                | Value::Struct(_)
                | Value::Array(_)
                | Value::Map(_)
                | Value::Union(_) => flags.text = true,
                other => {
                    if let Some((overflow, _)) = int_parts(other) {
                        flags.has_int = true;
                        if overflow {
                            flags.wide_int = true;
                        }
                    }
                }
            }
        }

        let kind = flags.kind();
        // 第二遍：按形状填值。每个分支都对**每一行**产出恰好一项，长度恒等于行数。
        let array: ArrayRef = match kind {
            ColumnKind::Text => {
                let values: Vec<Option<String>> = rows
                    .iter()
                    .map(|row| match row.get(col_idx) {
                        Some(duckdb::types::Value::Null) | None => None,
                        Some(other) => crate::duckdb_value_text::display_text(other),
                    })
                    .collect();
                Arc::new(StringArray::from(values))
            }
            ColumnKind::WideInt => {
                let values: Vec<Option<String>> = rows
                    .iter()
                    .map(|row| match row.get(col_idx) {
                        Some(duckdb::types::Value::Null) | None => None,
                        Some(other) => int_decimal_text(other),
                    })
                    .collect();
                Arc::new(StringArray::from(values))
            }
            ColumnKind::Timestamp(unit) => {
                let values: Vec<Option<i64>> = rows
                    .iter()
                    .map(|row| match row.get(col_idx) {
                        Some(duckdb::types::Value::Timestamp(_, raw)) => Some(*raw),
                        _ => None,
                    })
                    .collect();
                match unit {
                    ArrowUnit::Second => Arc::new(TimestampSecondArray::from(values)),
                    ArrowUnit::Millisecond => Arc::new(TimestampMillisecondArray::from(values)),
                    ArrowUnit::Microsecond => Arc::new(TimestampMicrosecondArray::from(values)),
                    ArrowUnit::Nanosecond => Arc::new(TimestampNanosecondArray::from(values)),
                }
            }
            ColumnKind::Date32 => {
                let values: Vec<Option<i32>> = rows
                    .iter()
                    .map(|row| match row.get(col_idx) {
                        Some(duckdb::types::Value::Date32(days)) => Some(*days),
                        _ => None,
                    })
                    .collect();
                Arc::new(Date32Array::from(values))
            }
            ColumnKind::Time64(unit) => {
                let values: Vec<Option<i64>> = rows
                    .iter()
                    .map(|row| match row.get(col_idx) {
                        Some(duckdb::types::Value::Time64(_, raw)) => Some(*raw),
                        _ => None,
                    })
                    .collect();
                match unit {
                    // Arrow 的 TIME 只有 32 位秒/毫秒与 64 位微秒/纳秒四种。
                    ArrowUnit::Second => Arc::new(Time32SecondArray::from(
                        values
                            .iter()
                            .map(|opt| opt.and_then(|v| i32::try_from(v).ok()))
                            .collect::<Vec<_>>(),
                    )),
                    ArrowUnit::Millisecond => Arc::new(Time32MillisecondArray::from(
                        values
                            .iter()
                            .map(|opt| opt.and_then(|v| i32::try_from(v).ok()))
                            .collect::<Vec<_>>(),
                    )),
                    ArrowUnit::Microsecond => Arc::new(Time64MicrosecondArray::from(values)),
                    ArrowUnit::Nanosecond => Arc::new(Time64NanosecondArray::from(values)),
                }
            }
            ColumnKind::Binary => {
                let owned: Vec<Option<Vec<u8>>> = rows
                    .iter()
                    .map(|row| match row.get(col_idx) {
                        Some(duckdb::types::Value::Blob(b) | duckdb::types::Value::Geometry(b)) => {
                            Some(b.clone())
                        }
                        _ => None,
                    })
                    .collect();
                let refs: Vec<Option<&[u8]>> = owned.iter().map(|opt| opt.as_deref()).collect();
                Arc::new(BinaryArray::from(refs))
            }
            ColumnKind::Float64 => {
                let values: Vec<Option<f64>> = rows
                    .iter()
                    .map(|row| match row.get(col_idx) {
                        Some(duckdb::types::Value::Float(f)) => Some(f64::from(*f)),
                        Some(duckdb::types::Value::Double(f)) => Some(*f),
                        // 纯浮点列不该有整数；若混入则按数值处理（形状判定已排除 Text）。
                        Some(other) => int_parts(other).map(|(_, n)| n as f64),
                        None => None,
                    })
                    .collect();
                Arc::new(Float64Array::from(values))
            }
            ColumnKind::Int64 => {
                let values: Vec<Option<i64>> = rows
                    .iter()
                    .map(|row| match row.get(col_idx) {
                        Some(duckdb::types::Value::Null) | None => None,
                        Some(other) => int_parts(other).map(|(_, n)| n),
                    })
                    .collect();
                Arc::new(Int64Array::from(values))
            }
            ColumnKind::Boolean => {
                let values: Vec<Option<bool>> = rows
                    .iter()
                    .map(|row| match row.get(col_idx) {
                        Some(duckdb::types::Value::Boolean(b)) => Some(*b),
                        _ => None,
                    })
                    .collect();
                Arc::new(BooleanArray::from(values))
            }
        };
        arrays.push(array);
    }

    let fields: Vec<Field> = columns
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let data_type = arrays[i].data_type().clone();
            Field::new(name, data_type, true)
        })
        .collect();

    let schema = Arc::new(Schema::new(fields));

    RecordBatch::try_new(schema, arrays).map_err(|e| {
        CoreError::database(DatabaseError::Driver {
            db_type: "duckdb".to_string(),
            operation: "arrow_conversion".to_string(),
            source: e.to_string(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::datatypes::DataType;
    use duckdb::types::{TimeUnit, Value};

    /// 单元格取文本（测试助手）：把一批行转成「行列字符串」。
    fn cells(columns: &[&str], rows: Vec<Vec<Value>>) -> Vec<Vec<Option<String>>> {
        let columns: Vec<String> = columns.iter().map(|c| c.to_string()).collect();
        let batch = duckdb_rows_to_arrow(&columns, &rows).expect("转换");
        let materialized = crate::models::QueryResult::from_batches(columns, vec![batch]);
        materialized
            .to_rows()
            .iter()
            .map(|row| {
                row.iter()
                    .map(|value| match value {
                        crate::models::Value::Null => None,
                        other => Some(other.to_string()),
                    })
                    .collect()
            })
            .collect()
    }

    fn batch_of(columns: &[&str], rows: Vec<Vec<Value>>) -> RecordBatch {
        let columns: Vec<String> = columns.iter().map(|c| c.to_string()).collect();
        duckdb_rows_to_arrow(&columns, &rows).expect("转换")
    }

    /// 时间戳 / 日期 / 十进制不能变 NULL（它们曾经全落进 `_ =>` 分支）。
    #[test]
    fn temporal_and_decimal_values_survive() {
        let rows = vec![
            vec![
                Value::Timestamp(TimeUnit::Second, 1_704_164_645),
                Value::Date32(19724),
                Value::Text("12.34".to_string()),
            ],
            vec![
                Value::Timestamp(TimeUnit::Second, 1_704_164_646),
                Value::Date32(19725),
                Value::Text("13.00".to_string()),
            ],
        ];
        let got = cells(&["ts", "d", "amount"], rows);
        assert_eq!(got[0][0].as_deref(), Some("2024-01-02 03:04:05"));
        assert_eq!(got[0][1].as_deref(), Some("2024-01-02"));
        assert_eq!(got[1][0].as_deref(), Some("2024-01-02 03:04:06"));
        assert_eq!(got[1][1].as_deref(), Some("2024-01-03"));
    }

    /// 【B4d】纯时间列走 Arrow 原生时间类型，而不是降级成文本列。
    #[test]
    fn pure_time_columns_keep_arrow_native_types() {
        let batch = batch_of(
            &["ts", "d"],
            vec![vec![
                Value::Timestamp(TimeUnit::Microsecond, 1_704_164_645_123_456),
                Value::Date32(19724),
            ]],
        );
        assert_eq!(
            batch.schema().field(0).data_type(),
            &DataType::Timestamp(ArrowUnit::Microsecond, None),
            "纯时间戳列必须是 Arrow Timestamp，而不是 Utf8"
        );
        assert_eq!(batch.schema().field(1).data_type(), &DataType::Date32);
    }

    /// 【B4d】纳秒不许被截成微秒：旧路径 `to_micros` 直接 `/1000`。
    #[test]
    fn timestamp_nanoseconds_keep_all_nine_digits() {
        let batch = batch_of(
            &["ts"],
            vec![vec![Value::Timestamp(
                TimeUnit::Nanosecond,
                1_704_164_645_123_456_789,
            )]],
        );
        assert_eq!(
            batch.schema().field(0).data_type(),
            &DataType::Timestamp(ArrowUnit::Nanosecond, None)
        );
        let got = cells(
            &["ts"],
            vec![vec![Value::Timestamp(
                TimeUnit::Nanosecond,
                1_704_164_645_123_456_789,
            )]],
        );
        assert_eq!(
            got[0][0].as_deref(),
            Some("2024-01-02 03:04:05.123456789"),
            "纳秒 9 位一位都不能丢"
        );
    }

    /// 【B4d】TIME 纳秒同理。
    #[test]
    fn time64_nanoseconds_keep_all_nine_digits() {
        let got = cells(
            &["t"],
            vec![vec![Value::Time64(
                TimeUnit::Nanosecond,
                45_296_789_123_456,
            )]],
        );
        assert_eq!(got[0][0].as_deref(), Some("12:34:56.789123456"));
    }

    /// 【B4d】`UBigInt` 越界不许变成负数：旧实现 `as i64` 把 `u64::MAX` 变成 -1。
    #[test]
    fn ubigint_beyond_i64_keeps_exact_decimal() {
        let got = cells(&["u"], vec![vec![Value::UBigInt(u64::MAX)]]);
        assert_eq!(
            got[0][0].as_deref(),
            Some("18446744073709551615"),
            "u64 上限必须原样（旧实现给的是 -1）"
        );
    }

    /// 【B4d】`HugeInt` / `UHugeInt` 越过 i64 也不许截断。
    #[test]
    fn hugeint_beyond_i64_keeps_exact_decimal() {
        let got = cells(
            &["h", "uh"],
            vec![vec![Value::HugeInt(i128::MAX), Value::UHugeInt(u128::MAX)]],
        );
        assert_eq!(
            got[0][0].as_deref(),
            Some("170141183460469231731687303715884105727")
        );
        assert_eq!(
            got[0][1].as_deref(),
            Some("340282366920938463463374607431768211455")
        );
    }

    /// 【B4d】混合列（int 与 text 共存）不许错位 / 报错：整列文本，行数不变。
    #[test]
    fn mixed_column_keeps_every_row() {
        let got = cells(
            &["v"],
            vec![
                vec![Value::BigInt(7)],
                vec![Value::Text("abc".to_string())],
                vec![Value::Null],
                vec![Value::BigInt(9)],
            ],
        );
        assert_eq!(got.len(), 4, "行数必须等于输入行数");
        assert_eq!(got[0][0].as_deref(), Some("7"));
        assert_eq!(got[1][0].as_deref(), Some("abc"));
        assert_eq!(got[2][0], None);
        assert_eq!(got[3][0].as_deref(), Some("9"));
    }

    /// 【B4d】混合时间列会退到 `display_text` 文本路径；那条路径同样不许把纳秒截成微秒。
    #[test]
    fn fallback_text_path_keeps_nanoseconds() {
        use crate::duckdb_value_text::{time_text, timestamp_text};
        assert_eq!(
            timestamp_text(TimeUnit::Nanosecond, 1_704_164_645_123_456_789),
            "2024-01-02 03:04:05.123456789"
        );
        assert_eq!(
            timestamp_text(TimeUnit::Microsecond, 1_704_164_645_123_456),
            "2024-01-02 03:04:05.123456"
        );
        assert_eq!(
            timestamp_text(TimeUnit::Millisecond, 1_704_164_645_123),
            "2024-01-02 03:04:05.123"
        );
        assert_eq!(
            timestamp_text(TimeUnit::Second, 1_704_164_645),
            "2024-01-02 03:04:05"
        );
        assert_eq!(
            time_text(TimeUnit::Nanosecond, 45_296_789_123_456),
            "12:34:56.789123456"
        );
        assert_eq!(
            time_text(TimeUnit::Microsecond, 45_296_789_123),
            "12:34:56.789123"
        );
    }

    /// 容器类型也给文本，而不是空白列。
    #[test]
    fn nested_values_render_as_text() {
        let rows = vec![vec![Value::List(vec![Value::Int(1), Value::Int(2)])]];
        let got = cells(&["nums"], rows);
        assert_eq!(got[0][0].as_deref(), Some("[1, 2]"));
    }

    /// 真正的 NULL 仍然是 NULL（与「不认识这个类型」区分开）。
    #[test]
    fn null_stays_null() {
        let rows = vec![vec![Value::Null], vec![Value::Int(7)]];
        let got = cells(&["n"], rows);
        assert_eq!(got[0][0], None);
        assert_eq!(got[1][0].as_deref(), Some("7"));
    }
}
