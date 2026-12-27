//! B4e：**类型保真矩阵·真机两档**（PG / MySQL）。
//!
//! 与 `type_fidelity_matrix.rs`（内存 SQLite / DuckDB）同一套判据：每格只问
//! **取回来的值和库里存的是不是同一个值**，外加一条「列类型不许无谓降级」。
//!
//! 门控：`RDS_TEST_PG_URL` / `RDS_TEST_MYSQL_URL`，未设置则整档跳过（不制造假红）。
//! 本机临时实例：
//!   PG    55432  `postgres://postgres@127.0.0.1:55432/postgres`
//!   MySQL 33306  `mysql://root@127.0.0.1:33306/mysql`
//!
//! B4e 修掉的三处 MySQL 真失真（改前实测值都在注释里）：
//! 1. `DECIMAL(38,10)` 落 `Float64` → `Float(1e28)`（38 位有效数字全丢）；
//! 2. `BIGINT UNSIGNED` 上限 → 文本协议静默 `Null`、二进制协议 `-1`；
//! 3. `BLOB`/`VARBINARY`/`BIT` 落 `Utf8` → 二进制被洗成 `"\0\ufffd"`（不可逆）。
//!
//! PG 侧仍有三格丢值（`timetz` / `money` / `bit`）—— 见文件末 `#[ignore]` 清单。
//!
//! ## 2026-12-04（K5b）：`column_types` 的口径变了
//!
//! 改前 `column_types` 只能从 Arrow schema 反推，所以这里断言的"类型"其实是
//! **Arrow 档名**（`INT64` / `VARCHAR` / `BINARY` / `BOOLEAN`）。K5b 起驱动在
//! `Page.column_types` 直报原话、`QueryResult.column_types` 优先用它，故本文断言
//! 全部改成驱动原话（`int8` / `numeric` / `decimal` / `bigint unsigned` / `bytea` …）。
//!
//! 这不是"改断言迁就实现"：`VARCHAR` 那种档名是**有损中间态**的产物——`numeric(38,10)`
//! 与 `text` 在 Arrow 侧都叫 `Utf8`，下游拿不到"这是金额"这个事实，落表就成 `VARCHAR`。
//! **值的断言一格没动。**

use rds_driver::native::mysql_native::MySqlNativeDatabase;
use rds_driver::native::postgres_native::PostgresNativeDatabase;
use rds_driver::traits::Database;
use shared::models::Value;

fn pg_url() -> Option<String> {
    std::env::var("RDS_TEST_PG_URL")
        .ok()
        .filter(|u| !u.trim().is_empty())
}
fn mysql_url() -> Option<String> {
    std::env::var("RDS_TEST_MYSQL_URL")
        .ok()
        .filter(|u| !u.trim().is_empty())
}

/// 取一行一列：返回（列声明类型, 值）。
async fn probe(db: &impl Database, sql: &str) -> (String, Value) {
    let result = db.query(sql).await.expect("查询");
    let column_type = result.column_types.first().cloned().unwrap_or_default();
    let value = result
        .to_rows()
        .into_iter()
        .next()
        .and_then(|row| row.into_iter().next())
        .expect("应有一行一列");
    (column_type, value)
}

fn text(s: &str) -> Value {
    Value::Text(s.to_string())
}

// ======================== MySQL 档 ========================

#[tokio::test]
async fn mysql_matrix_integers_keep_full_range() {
    let Some(url) = mysql_url() else {
        eprintln!("跳过：未设置 RDS_TEST_MYSQL_URL");
        return;
    };
    let db = MySqlNativeDatabase::new(&url).await.expect("连接 MySQL");

    // BIGINT UNSIGNED 上限：装不进 i64，落文本保精度（改前：Null / -1）
    let (ty, v) = probe(&db, "SELECT CAST(18446744073709551615 AS UNSIGNED) AS v").await;
    assert_eq!(
        ty, "bigint unsigned",
        "K5b 后类型报驱动原话：无符号要带出来（`bigint` 会诱使下游按 i64 装）"
    );
    assert_eq!(v, text("18446744073709551615"), "u64 上限一位不能丢");

    // SIGNED 下限：仍在 i64 内，保持整数档
    let (ty, v) = probe(&db, "SELECT CAST(-9223372036854775808 AS SIGNED) AS v").await;
    assert_eq!(ty, "bigint");
    assert_eq!(v, Value::Int(i64::MIN));

    // 普通无符号整数（不越界）仍是整数档
    let (ty, v) = probe(&db, "SELECT CAST(42 AS UNSIGNED) AS v").await;
    assert_eq!(ty, "bigint unsigned", "元数据层面它确实是无符号 `LONGLONG`");
    assert_eq!(v, Value::Int(42), "值不该被降级成文本");
}

#[tokio::test]
async fn mysql_matrix_decimal_keeps_exact_digits() {
    let Some(url) = mysql_url() else {
        eprintln!("跳过：未设置 RDS_TEST_MYSQL_URL");
        return;
    };
    let db = MySqlNativeDatabase::new(&url).await.expect("连接 MySQL");

    // DECIMAL(38,10) 的合法上限是整数部分 28 位（超出会被 MySQL 钳成 9999…，不是我们的失真）
    let (ty, v) = probe(
        &db,
        "SELECT CAST('1234567890123456789012345678.0123456789' AS DECIMAL(38,10)) AS v",
    )
    .await;
    assert_eq!(ty, "decimal", "K5b 后类型报驱动原话，值仍是精确十进制文本");
    assert_eq!(
        v,
        text("1234567890123456789012345678.0123456789"),
        "改前是 Float(1e28)，38 位有效数字全丢"
    );

    let (_, v) = probe(&db, "SELECT CAST('1' AS DECIMAL(18,4)) AS v").await;
    assert_eq!(
        v,
        text("1.0000"),
        "scale 尾零必须保留（改前给的是 Float(1)）"
    );
}

#[tokio::test]
async fn mysql_matrix_binary_stays_binary() {
    let Some(url) = mysql_url() else {
        eprintln!("跳过：未设置 RDS_TEST_MYSQL_URL");
        return;
    };
    let db = MySqlNativeDatabase::new(&url).await.expect("连接 MySQL");

    let (ty, v) = probe(&db, "SELECT UNHEX('00FF') AS v").await;
    assert_eq!(
        ty, "varbinary",
        "K5b：二进制族靠字符集（63）判，不许报成 varchar"
    );
    assert_eq!(
        v,
        Value::Bytes(vec![0x00, 0xff]),
        "改前被洗成 \"\\0\\ufffd\""
    );

    // `CAST(… AS BINARY(4))` 在协议里报的仍是 `VAR_STRING` + 二进制字符集（定长信息在
    // `column_length`，类型常量里没有），所以这里如实报 `varbinary`——**真假**不由我们编造。
    // 真表里 `BINARY(4)` 列是 `MYSQL_TYPE_STRING`，那时才报 `binary`。
    let (ty, v) = probe(&db, "SELECT CAST(UNHEX('00FF') AS BINARY(4)) AS v").await;
    assert_eq!(
        ty, "varbinary",
        "二进制身份不能丢（`varbinary` 与 `binary` 都算二进制）"
    );
    assert_eq!(
        v,
        Value::Bytes(vec![0x00, 0xff, 0x00, 0x00]),
        "定长 BINARY 的补零要留"
    );

    // `b'1010'` 字面量在协议里也是 `VAR_STRING` + 二进制字符集（真 `BIT(n)` 列才是 `bit`）。
    // 断言点仍是"位串不许被当文本"：只要落进二进制族就对了。
    let (ty, v) = probe(&db, "SELECT b'1010' AS v").await;
    assert_eq!(ty, "varbinary", "位串身份不能丢成 `varchar`");
    assert_eq!(v, Value::Bytes(vec![0x0a]));
}

#[tokio::test]
async fn mysql_matrix_time_and_text() {
    let Some(url) = mysql_url() else {
        eprintln!("跳过：未设置 RDS_TEST_MYSQL_URL");
        return;
    };
    let db = MySqlNativeDatabase::new(&url).await.expect("连接 MySQL");

    let (_, v) = probe(
        &db,
        "SELECT CAST('2024-01-01 12:34:56.123456' AS DATETIME(6)) AS v",
    )
    .await;
    assert_eq!(
        v,
        text("2024-01-01 12:34:56.123456"),
        "DATETIME(6) 微秒不许截断"
    );

    let (_, v) = probe(&db, "SELECT CAST('12:34:56.123456' AS TIME(6)) AS v").await;
    assert_eq!(v, text("12:34:56.123456"));

    let (_, v) = probe(&db, "SELECT CAST('2024-01-01' AS DATE) AS v").await;
    assert_eq!(v, text("2024-01-01"));

    // VARCHAR / CHAR / JSON 仍是文本（BLOB 判定的 charset 分支不许误伤文本列）
    // 注：`CAST(… AS CHAR(10))` 协议里报 `VAR_STRING`（同 `BINARY(4)` 那格的对称情形），
    // 所以这里得到 `varchar`；真表里的 `CHAR(10)` 列是 `MYSQL_TYPE_STRING` → `char`。
    let (ty, v) = probe(&db, "SELECT CAST('abc' AS CHAR(10)) AS v").await;
    assert_eq!(ty, "varchar", "文本列不许被当成二进制列");
    assert_eq!(v, text("abc"));

    let (_, v) = probe(&db, "SELECT CAST('[1,2]' AS JSON) AS v").await;
    assert_eq!(v, text("[1, 2]"));

    let (ty, v) = probe(&db, "SELECT CAST(1.5 AS FLOAT) AS v").await;
    assert_eq!(ty, "float");
    assert_eq!(v, Value::Float(1.5));

    let (ty, v) = probe(&db, "SELECT CAST(2024 AS YEAR) AS v").await;
    assert_eq!(ty, "year");
    assert_eq!(v, Value::Int(2024));
}

// ======================== PostgreSQL 档 ========================

#[tokio::test]
async fn pg_matrix_numbers_keep_precision() {
    let Some(url) = pg_url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = PostgresNativeDatabase::new(&url).await.expect("连接 PG");

    let (ty, v) = probe(&db, "SELECT 9223372036854775807::bigint AS v").await;
    assert_eq!(
        ty, "int8",
        "K5b 后报 PG 原话（`pg_type.typname`），不是 Arrow 的 INT64"
    );
    assert_eq!(v, Value::Int(i64::MAX));

    // 60 位 NUMERIC：远超 i64 / f64，只有文本能保
    let (ty, v) = probe(
        &db,
        "SELECT 123456789012345678901234567890123456789012345678901234567890::numeric AS v",
    )
    .await;
    assert_eq!(
        ty, "numeric",
        "60 位 `numeric` 报原话：下游才知道这是精确小数不是文本"
    );
    assert_eq!(
        v,
        text("123456789012345678901234567890123456789012345678901234567890")
    );

    // DECIMAL(38,10) 的合法上界（10^28 内）
    let (_, v) = probe(
        &db,
        "SELECT 1234567890123456789012345678.0123456789::numeric(38,10) AS v",
    )
    .await;
    assert_eq!(
        v,
        text("1234567890123456789012345678.0123456789"),
        "scale 与 38 位整数全保"
    );

    let (ty, v) = probe(&db, "SELECT 1.5::float4 AS v").await;
    assert_eq!(ty, "float4", "PG 原话：单精度是 `float4`");
    assert_eq!(v, Value::Float(1.5));

    let (ty, v) = probe(&db, "SELECT 0.1::float8 AS v").await;
    assert_eq!(ty, "float8", "PG 原话：双精度是 `float8`");
    assert_eq!(v, Value::Float(0.1));
}

#[tokio::test]
async fn pg_matrix_time_family_and_binary() {
    let Some(url) = pg_url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = PostgresNativeDatabase::new(&url).await.expect("连接 PG");

    let (_, v) = probe(&db, "SELECT '2024-01-01 12:34:56.123456'::timestamp AS v").await;
    assert_eq!(v, text("2024-01-01 12:34:56.123456"), "PG 时间戳微秒 6 位");

    let (_, v) = probe(
        &db,
        "SELECT '2024-01-01 12:34:56.123456+00'::timestamptz AS v",
    )
    .await;
    assert_eq!(
        v,
        text("2024-01-01 12:34:56.123456+00"),
        "带时区必须保留偏移"
    );

    let (_, v) = probe(&db, "SELECT '2024-01-01'::date AS v").await;
    assert_eq!(v, text("2024-01-01"));

    let (_, v) = probe(&db, "SELECT '12:34:56.123456'::time AS v").await;
    assert_eq!(v, text("12:34:56.123456"));

    let (ty, v) = probe(&db, "SELECT '\\x00ff'::bytea AS v").await;
    assert_eq!(ty, "bytea", "PG 原话：二进制列是 `bytea`");
    assert_eq!(v, Value::Bytes(vec![0x00, 0xff]));
}

#[tokio::test]
async fn pg_matrix_text_family_values() {
    let Some(url) = pg_url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = PostgresNativeDatabase::new(&url).await.expect("连接 PG");

    let (_, v) = probe(
        &db,
        "SELECT '12345678-1234-1234-1234-123456789012'::uuid AS v",
    )
    .await;
    assert_eq!(v, text("12345678-1234-1234-1234-123456789012"));

    let (_, v) = probe(&db, "SELECT '{\"a\":1}'::jsonb AS v").await;
    assert_eq!(v, text("{\"a\":1}"));

    let (_, v) = probe(&db, "SELECT ARRAY[1,2,3]::int[] AS v").await;
    assert_eq!(v, text("{1,2,3}"));

    let (_, v) = probe(&db, "SELECT interval '1 day 2 hours' AS v").await;
    assert_eq!(v, text("1 day 02:00:00"));

    let (_, v) = probe(&db, "SELECT '192.168.1.1'::inet AS v").await;
    assert_eq!(v, text("192.168.1.1"));

    let (ty, v) = probe(&db, "SELECT true AS v").await;
    assert_eq!(ty, "bool", "PG 原话：布尔是 `bool`");
    assert_eq!(v, Value::Bool(true));
}

// ======================== B4e-2：原「丢值」三格 ========================
// 这三格改前真机实测取回 `Null`：`postgres-types` 没有对应解码器，文本链也没试。
// B4e-2 照 `pg_wire` 既有做法补了 wire 解码（`timetz` / `money` / `bit`·`varbit`）。
#[tokio::test]
async fn pg_matrix_timetz_money_bit_no_longer_null() {
    let Some(url) = pg_url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = PostgresNativeDatabase::new(&url).await.expect("连接 PG");

    // timetz：微秒 + 时区秒（西为正）→ 时间 + 偏移
    let (_, v) = probe(&db, "SELECT '12:34:56+08'::timetz AS v").await;
    assert_eq!(v, text("12:34:56+08"), "改前是 Null");

    let (_, v) = probe(&db, "SELECT '12:34:56.123456+05:30'::timetz AS v").await;
    assert_eq!(v, text("12:34:56.123456+05:30"), "半小时时区");

    // money：int64 百分数 → 两位小数（不带 locale 货币符号）
    let (_, v) = probe(&db, "SELECT 12.34::money AS v").await;
    assert_eq!(v, text("12.34"), "改前是 Null");

    let (_, v) = probe(&db, "SELECT (-1)::money AS v").await;
    assert_eq!(v, text("-1.00"));

    // bit / varbit：位串
    let (_, v) = probe(&db, "SELECT B'1010' AS v").await;
    assert_eq!(v, text("1010"), "改前是 Null");

    let (_, v) = probe(&db, "SELECT '111111111'::varbit AS v").await;
    assert_eq!(v, text("111111111"), "跨字节的位串");
}
