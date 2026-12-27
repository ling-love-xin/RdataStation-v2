//! B4 收尾：**类型保真矩阵**（本地可跑的两档：SQLite / DuckDB）。
//!
//! 计划 `db-tool-remediation-plan.md` 的 B4 DoD 要求「每驱动一张类型保真矩阵逐格跑」。
//! PG / MySQL 两档在 `type_fidelity_remote.rs`（门控真机 env，尚未建，见 B4e）。
//!
//! 每格只问一件事：**取回来的值，和库里存的是不是同一个值**。显示格式（空格 vs T、
//! 小数位数）主断言在 `shared/tests/value_fidelity.rs`，这里只锁「不许丢位 / 不许改值」。
//!
//! ## 已实测的档位（B4a–B4d）
//!
//! | 类型 | 落点 | 档位 |
//! |---|---|---|
//! | SQLite INTEGER / REAL / BLOB / TEXT | 原生 Arrow 数组 | 保真 |
//! | SQLite 混合列（INTEGER+TEXT 同列） | Utf8（按值自身类型渲染） | 保真（可逆） |
//! | DuckDB 整数 ≤ i64 | Int64 | 保真 |
//! | DuckDB UBIGINT/HUGEINT 越过 i64 | 整列十进制文本（`Value` 无 u64/u128 变体） | 保真 |
//! | DuckDB TIMESTAMP/DATE/TIME | 原生 Arrow 时间类型（unit 原样，纳秒 9 位） | 保真 |
//! | DuckDB TIMESTAMPTZ | Utf8（UTC 绝对时刻） | 保真（时区信息不单独表达） |
//! | DuckDB DECIMAL | Utf8（`Decimal` 的 width/scale 私有、无访问器） | **值保真 / 类型降级** |
//! | DuckDB JSON / UUID / ENUM | Utf8 | 值保真 |
//! | DuckDB LIST / STRUCT / MAP / UNION / INTERVAL | Utf8 容器文本 | 值保真、不可逆解析 |
//! | DuckDB BLOB / GEOMETRY | Binary（WKB 字节） | 保真 |

use rds_driver::native::duckdb::DuckDbDatabase;
use rds_driver::native::sqlite::SqliteDatabase;
use rds_driver::traits::Database;
use shared::models::Value;

fn sqlite_db() -> SqliteDatabase {
    SqliteDatabase::from_connection(rusqlite::Connection::open_in_memory().expect("内存 SQLite"))
}

fn duckdb_db() -> DuckDbDatabase {
    DuckDbDatabase::from_connection(duckdb::Connection::open_in_memory().expect("内存 DuckDB"))
}

/// 取第一行第一列（矩阵每格一行一列）。
async fn single(db: &impl Database, sql: &str) -> Value {
    let result = db.query(sql).await.expect("查询");
    result
        .to_rows()
        .into_iter()
        .next()
        .and_then(|row| row.into_iter().next())
        .expect("应有一行一列")
}

/// 逐格打印（`cargo test -- --nocapture` 时进 `probe` 场景；默认不刷屏）。
fn cell(label: &str, value: &Value) {
    println!("[{label}] {}", value);
}

// ============================ SQLite 档 ============================
// SQLite 只有 5 个存储类（NULL / INTEGER / REAL / TEXT / BLOB），"类型"靠亲和性——
// 矩阵的意义在于：**亲和性导致的隐式转换**不许吃掉值。

#[tokio::test]
async fn sqlite_matrix_storage_classes_and_affinity() {
    let db = sqlite_db();

    // 整数：64 位上限与下限
    let max = single(&db, "SELECT 9223372036854775807").await;
    assert_eq!(max, Value::Int(i64::MAX), "INTEGER 上限必须精确");
    let min = single(&db, "SELECT -9223372036854775808").await;
    assert_eq!(min, Value::Int(i64::MIN));
    cell("sqlite.int_max", &max);

    // 超出 i64 的整数字面量：SQLite 会当 REAL（这是库的规则，不是我们失真）
    let beyond = single(&db, "SELECT 9223372036854775808").await;
    assert!(
        matches!(beyond, Value::Float(_)),
        "超出 i64 的整数字面量由 SQLite 规则落 REAL，驱动如实转 Float：{beyond:?}"
    );

    // REAL：小数不被截断（f64 最短往返）
    let real = single(&db, "SELECT 0.1 + 0.2").await;
    assert_eq!(
        real,
        Value::Float(0.1f64 + 0.2f64),
        "浮点按 f64 原样，不做十进制粉饰"
    );

    // TEXT 与 BLOB 靠前缀区分：x'..' 是 BLOB
    let blob = single(&db, "SELECT x'00ff'").await;
    assert_eq!(blob, Value::Bytes(vec![0x00, 0xff]), "单值 BLOB 保持字节");
    let text = single(&db, "SELECT '00ff'").await;
    assert_eq!(text, Value::Text("00ff".into()), "文本不许被当成 BLOB");

    // 亲和性：TEXT 列里存数字 → 取回来是文本（值是同一个）
    db.query("CREATE TABLE t (s TEXT)").await.expect("建表");
    db.query("INSERT INTO t VALUES (1)").await.expect("插入");
    let from_text = single(&db, "SELECT s FROM t").await;
    assert_eq!(
        from_text,
        Value::Text("1".into()),
        "TEXT 亲和性把 1 收成文本 '1'，值不变"
    );
}

// ============================ DuckDB 档 ============================
// DuckDB 是强类型分析库：类型面宽，失真风险集中在 DECIMAL / 时间 / UBIGINT / JSON / LIST。

#[tokio::test]
async fn duckdb_matrix_decimal_and_wide_integers() {
    let db = duckdb_db();

    // DECIMAL(38,10)：38 位精度、10 位小数——接近 Arrow Decimal128 的上限
    let dec = single(
        &db,
        "SELECT CAST('1234567890123456789012345678.0123456789' AS DECIMAL(38,10))",
    )
    .await;
    assert_eq!(
        dec,
        Value::Text("1234567890123456789012345678.0123456789".into()),
        "DECIMAL(38,10) 必须一位不差（含 scale 尾数）"
    );
    cell("duckdb.decimal_38_10", &dec);

    // UBIGINT：越过 i64 的无符号值
    let ubig = single(&db, "SELECT CAST(18446744073709551615 AS UBIGINT)").await;
    assert_eq!(
        ubig,
        Value::Text("18446744073709551615".into()),
        "UBIGINT 上限以文本保精度（Value 没有 u64 变体）"
    );

    // HUGEINT（i128）
    let huge = single(
        &db,
        "SELECT CAST(170141183460469231731687303715884105727 AS HUGEINT)",
    )
    .await;
    assert_eq!(
        huge,
        Value::Text("170141183460469231731687303715884105727".into()),
        "HUGEINT 上限必须精确"
    );

    // 超出 DECIMAL(38) 的 DECIMAL256 场景：DuckDB 只到 HUGEINT，这里锁兜底不崩
    let fits = single(&db, "SELECT CAST(1 AS DECIMAL(18,4))").await;
    assert_eq!(fits, Value::Text("1.0000".into()), "scale 尾零保留");
}

#[tokio::test]
async fn duckdb_matrix_time_family() {
    let db = duckdb_db();

    let date = single(&db, "SELECT DATE '2024-01-01'").await;
    assert_eq!(date, Value::Text("2024-01-01".into()));

    let ts = single(&db, "SELECT TIMESTAMP '2024-01-01 12:34:56.123456'").await;
    assert_eq!(
        ts,
        Value::Text("2024-01-01 12:34:56.123456".into()),
        "微秒 6 位不许截成 3 位"
    );

    let tz = single(&db, "SELECT TIMESTAMPTZ '2024-01-01 12:34:56+00'").await;
    assert!(
        matches!(tz, Value::Text(ref t) if t.starts_with("2024-01-01 12:34:56")),
        "TIMESTAMPTZ 按绝对时刻渲染（UTC）：{tz:?}"
    );

    let time = single(&db, "SELECT TIME '12:34:56.123456'").await;
    assert_eq!(
        time,
        Value::Text("12:34:56.123456".into()),
        "TIME 微秒 6 位"
    );

    let ns = single(&db, "SELECT TIMESTAMP_NS '2024-01-01 00:00:00.123456789'").await;
    assert_eq!(
        ns,
        Value::Text("2024-01-01 00:00:00.123456789".into()),
        "TIMESTAMP_NS 9 位"
    );
}

#[tokio::test]
async fn duckdb_matrix_json_uuid_and_list() {
    let db = duckdb_db();

    let json = single(&db, "SELECT CAST('{\"a\":1}' AS JSON)").await;
    assert_eq!(json, Value::Text("{\"a\":1}".into()), "JSON 原样");

    let uuid = single(
        &db,
        "SELECT CAST('12345678-1234-1234-1234-123456789012' AS UUID)",
    )
    .await;
    assert_eq!(
        uuid,
        Value::Text("12345678-1234-1234-1234-123456789012".into())
    );

    let list = single(&db, "SELECT [1, 2, 3]").await;
    assert_eq!(
        list,
        Value::Text("[1, 2, 3]".into()),
        "LIST 兜底成文本（不静默变 NULL）"
    );

    let blob = single(&db, "SELECT CAST('\\x00\\xFF' AS BLOB)").await;
    assert_eq!(blob, Value::Bytes(vec![0x00, 0xff]), "BLOB 保持字节");
}

/// 【B4d】列类型档位：纯时间列必须落时间族，而不是退成文本。
///
/// 这条防的是「值对了、类型丢了」——只断言值的话，整列 Utf8 也能过，
/// 于是排序 / 洞察统计会按文本口径跑（`10:00` 与 `9:00` 顺序错、日期比字符串大小）。
#[tokio::test]
async fn duckdb_matrix_column_types_do_not_degrade() {
    let db = duckdb_db();

    let ts = db
        .query("SELECT TIMESTAMP '2024-01-01 12:34:56'")
        .await
        .expect("ts");
    assert_eq!(
        ts.column_types,
        vec!["TIMESTAMP".to_string()],
        "TIMESTAMP 不许退 VARCHAR"
    );

    let ns = db
        .query("SELECT TIMESTAMP_NS '2024-01-01 00:00:00.123456789'")
        .await
        .expect("ts_ns");
    assert_eq!(ns.column_types, vec!["TIMESTAMP".to_string()]);

    let date = db.query("SELECT DATE '2024-01-01'").await.expect("date");
    assert_eq!(date.column_types, vec!["DATE".to_string()]);

    let time = db.query("SELECT TIME '12:34:56.5'").await.expect("time");
    assert_eq!(time.column_types, vec!["TIME".to_string()]);

    // 不越界的无符号整数仍是整数档。
    let small = db
        .query("SELECT CAST(42 AS UBIGINT)")
        .await
        .expect("ubigint small");
    assert_eq!(small.column_types, vec!["INT64".to_string()]);

    // 越界才转文本；DECIMAL 已知降级成文本（值保真），这里如实锁住现状。
    let wide = db
        .query("SELECT CAST(18446744073709551615 AS UBIGINT)")
        .await
        .expect("ubigint max");
    assert_eq!(wide.column_types, vec!["VARCHAR".to_string()]);
    let dec = db
        .query("SELECT CAST('1.23' AS DECIMAL(10,2))")
        .await
        .expect("decimal");
    assert_eq!(
        dec.column_types,
        vec!["VARCHAR".to_string()],
        "DECIMAL 落文本是已知降级（`duckdb::types::Decimal` 无访问器），改动这里要同步改文档"
    );
}
