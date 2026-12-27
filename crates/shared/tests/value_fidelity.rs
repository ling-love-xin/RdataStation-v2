//! B4b：Arrow 值 → `Value` 的类型保真回归。
//!
//! 三条缺陷（都是实测出来的，不是推测）：
//! 1. **亚秒被伪精度抹掉**：`format_naive_datetime` 把任何亚秒一律按毫秒截三位，
//!    `…00.000123`（123 微秒）渲染成 `…00.000` —— 看着有精度，值已经丢了。
//! 2. **同一逻辑类型两套格式**：Timestamp(ns) / Date64 落兜底，输出带 ISO 的 `T`
//!    （`2025-01-01T00:00:12.345678901`），而 us/ms/s 分支是空格口径。
//! 3. **BLOB 四套口径**：`Value::Bytes` 的 Display 是 `[0, 255]`（不可逆）、
//!    LargeBinary 兜底是 `00ff`、FixedSizeBinary 是 `010203`、SQLite 混合列是
//!    `0x00ff`；`to_json` 还是 lossy UTF-8（`[0,255]` → `"\0\u{FFFD}"`）。

use arrow::array::*;
use arrow::datatypes::*;
use rds_shared::models::{QueryResult, Value};
use std::sync::Arc;

fn one(name: &str, array: ArrayRef) -> QueryResult {
    let field = Field::new(name, array.data_type().clone(), true);
    let schema = Arc::new(Schema::new(vec![field]));
    let batch = RecordBatch::try_new(schema, vec![array]).expect("构造 RecordBatch");
    QueryResult::from_batches(vec![name.to_string()], vec![batch])
}

fn rows_of(name: &str, array: ArrayRef) -> Vec<Vec<Value>> {
    one(name, array).to_rows()
}

fn text_row(first: Value) -> Value {
    first
}

/// 亚秒有值就必须出现在文本里，位数按 unit 给。
#[test]
fn timestamp_sub_second_digits_are_kept() {
    // 1_735_689_600 = 2025-01-01 00:00:00 UTC
    let us = TimestampMicrosecondArray::from(vec![Some(1_735_689_600_000_123i64)]);
    assert_eq!(
        rows_of("us", Arc::new(us))[0][0],
        Value::Text("2025-01-01 00:00:00.000123".into()),
        "123 微秒必须显示成 .000123，不能塌成 .000"
    );

    let ms = TimestampMillisecondArray::from(vec![Some(1_735_689_600_123i64)]);
    assert_eq!(
        rows_of("ms", Arc::new(ms))[0][0],
        Value::Text("2025-01-01 00:00:00.123".into())
    );

    let ns = TimestampNanosecondArray::from(vec![Some(1_735_689_600_123_456_789i64)]);
    assert_eq!(
        rows_of("ns", Arc::new(ns))[0][0],
        Value::Text("2025-01-01 00:00:00.123456789".into()),
        "纳秒列必须给到 9 位"
    );

    // 整秒值不多带小数位（不给已有显示无故变宽）
    let whole = TimestampMicrosecondArray::from(vec![Some(1_735_689_600_000_000i64)]);
    assert_eq!(
        rows_of("whole", Arc::new(whole))[0][0],
        Value::Text("2025-01-01 00:00:00".into())
    );
}

/// 同一时刻的四种 unit：同一个前缀，都不带 ISO 的 `T` 分隔符。
#[test]
fn timestamp_units_share_one_format() {
    let us = rows_of(
        "us",
        Arc::new(TimestampMicrosecondArray::from(vec![Some(
            1_735_689_612_345_678i64,
        )])),
    );
    let ns = rows_of(
        "ns",
        Arc::new(TimestampNanosecondArray::from(vec![Some(
            1_735_689_612_345_678_901i64,
        )])),
    );
    let Value::Text(us_text) = &us[0][0] else {
        panic!("应为文本")
    };
    let Value::Text(ns_text) = &ns[0][0] else {
        panic!("应为文本")
    };
    assert!(!us_text.contains('T'), "不得出现 ISO 的 T：{us_text}");
    assert!(!ns_text.contains('T'), "不得出现 ISO 的 T：{ns_text}");
    assert!(
        us_text.starts_with("2025-01-01 00:00:12"),
        "两种 unit 的前缀必须一致：{us_text}"
    );
    assert!(
        ns_text.starts_with("2025-01-01 00:00:12"),
        "两种 unit 的前缀必须一致：{ns_text}"
    );
}

/// Date64 是日期类型：显示成日期，而不是 `2024-01-01T00:00:00`。
#[test]
fn date64_renders_like_date32() {
    let d64 = rows_of(
        "d64",
        Arc::new(Date64Array::from(vec![Some(1_704_067_200_000i64)])),
    );
    assert_eq!(d64[0][0], Value::Text("2024-01-01".into()));
    let d32 = rows_of("d32", Arc::new(Date32Array::from(vec![Some(19_723i32)])));
    assert_eq!(
        d32[0][0],
        Value::Text("2024-01-01".into()),
        "同一天的两个日期类型必须同形"
    );
}

/// 时间列按 unit 保留精度（ms=3 / us=6 / ns=9），亚秒为 0 时不多写。
#[test]
fn time_keeps_its_unit_precision() {
    let ms = rows_of(
        "t32ms",
        Arc::new(Time32MillisecondArray::from(vec![Some(3_723_456i32)])),
    );
    assert_eq!(ms[0][0], Value::Text("01:02:03.456".into()));

    let us = rows_of(
        "t64us",
        Arc::new(Time64MicrosecondArray::from(vec![Some(3_723_456_789i64)])),
    );
    assert_eq!(us[0][0], Value::Text("01:02:03.456789".into()));

    let ns = rows_of(
        "t64ns",
        Arc::new(Time64NanosecondArray::from(vec![Some(3_723_456_789i64)])),
    );
    assert_eq!(ns[0][0], Value::Text("00:00:03.723456789".into()));

    let whole = rows_of(
        "t32s",
        Arc::new(Time32SecondArray::from(vec![Some(3_723i32)])),
    );
    assert_eq!(whole[0][0], Value::Text("01:02:03".into()));
}

/// 三种二进制数组一张脸：Display / to_json / as_text 全是可逆的 `0x<hex>`。
#[test]
fn binary_has_one_reversible_hex_form() {
    let bytes: &[u8] = &[0x00, 0xff];
    let bin = rows_of("bin", Arc::new(BinaryArray::from(vec![Some(bytes)])))[0][0].clone();
    let large = rows_of("large", Arc::new(LargeBinaryArray::from(vec![Some(bytes)])))[0][0].clone();
    let fixed = rows_of(
        "fixed",
        Arc::new(
            FixedSizeBinaryArray::try_from_iter(vec![vec![0x00u8, 0xff]].into_iter())
                .expect("固定长二进制"),
        ),
    )[0][0]
        .clone();

    for (label, value) in [
        ("Binary", bin),
        ("LargeBinary", large),
        ("FixedSize", fixed),
    ] {
        assert!(
            matches!(value, Value::Bytes(_)),
            "{label} 应收成 Bytes（而不是兜底文本）"
        );
        assert_eq!(value.to_string(), "0x00ff", "{label} 的 Display 口径");
        assert_eq!(
            value.as_text().as_deref(),
            Some("0x00ff"),
            "{label} 的文本化"
        );
        assert_eq!(
            value.clone().to_json(),
            serde_json::Value::String("0x00ff".into()),
            "{label} 的 JSON 必须可逆（旧实现是 lossy UTF-8，非 UTF-8 字节会变 U+FFFD 替换符）"
        );
    }
}

/// Decimal256 走兜底但必须保精度（scale 尾零也在）——锁住这条，别被后来的"优化"改坏。
#[test]
fn decimal256_stays_exact_via_the_fallback() {
    let mantissa = arrow::datatypes::i256::from_i128(123_456_789_012_345_678_901_234_567_890);
    let arr = Decimal256Array::from(vec![Some(mantissa)])
        .with_precision_and_scale(60, 20)
        .expect("合法 p/s");
    assert_eq!(
        rows_of("d256", Arc::new(arr))[0][0],
        Value::Text("1234567890.12345678901234567890".into())
    );
}

/// Float16 / Dictionary / LargeUtf8 不得显示成垃圾（兜底与显式分支都认）。
#[test]
fn exotic_types_are_readable() {
    let f16a = arrow::compute::cast(
        &Float32Array::from(vec![Some(1.5f32)]) as &dyn Array,
        &DataType::Float16,
    )
    .expect("cast 到 Float16");
    assert_eq!(rows_of("f16", f16a)[0][0], Value::Text("1.5".into()));

    let mut builder = StringDictionaryBuilder::<Int32Type>::new();
    builder.append_value("alpha");
    let dict = builder.finish();
    assert_eq!(
        rows_of("dict", Arc::new(dict))[0][0],
        Value::Text("alpha".into())
    );

    let large = LargeStringArray::from(vec![Some("large-check")]);
    assert_eq!(
        rows_of("large", Arc::new(large))[0][0],
        Value::Text("large-check".into())
    );
}

/// 显式文本分支不该把值改成别的东西（顺带守住 `text_row` 帮助函数可用）。
#[test]
fn plain_text_round_trips() {
    let arr = StringArray::from(vec![Some("x"), None]);
    let rows = rows_of("s", Arc::new(arr));
    assert_eq!(text_row(rows[0][0].clone()), Value::Text("x".into()));
    assert_eq!(rows[1][0], Value::Null);
}
