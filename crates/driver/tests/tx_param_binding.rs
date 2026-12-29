//! K8a 回归：**事务内的参数绑定**（四个内置驱动）
//!
//! ## 背景
//!
//! 写回是「引擎替用户生成的语句」——用户只在网格里改了一格，值来自结果集数据。
//! 旧路径把值拼成 SQL 文本（`result_panel::export::encode::sql_literal`），失真三处：
//!
//! 1. 字符串 `"true"` 被写成布尔字面量（PG 的 varchar 列会直接报类型错）；
//! 2. MySQL 默认 `\` 是转义符，值里的 `a\b` 会被吞成 `a` + 退格；
//! 3. 字符串 `"123"` 分不清是数字还是文本。
//!
//! DBeaver 在同一场景用的是绑定而不是替换（`ExecuteBatchImpl.java:161/167`：
//! `prepareStatement` + `bindStatement(handlers, statement, rowValues)`）。本用例验
//! 我们对齐之后的行为：**同一组会失真的值，绑定写入后读回必须逐字符等于原文**。
//!
//! ## 覆盖
//!
//! - SQLite / DuckDB：进程内，必跑；
//! - PostgreSQL / MySQL：真机，未设 `RDS_TEST_PG_URL` / `RDS_TEST_MYSQL_URL` 时跳过
//!   （不制造假红），设了必须通过。

use rds_driver::native::duckdb::DuckDbDatabase;
use rds_driver::native::mysql_native::MySqlNativeDatabase;
use rds_driver::native::postgres_native::PostgresNativeDatabase;
use rds_driver::native::sqlite::SqliteDatabase;
use rds_driver::placeholder::bind_positional;
use rds_driver::traits::{Database, Transaction};
use shared::models::Value;

/// 拼文本时会失真的样本（每一项都能在旧路径上出错）
fn probes() -> Vec<(&'static str, Value)> {
    vec![
        ("普通文本", Value::Text("plain".to_string())),
        ("布尔字面量样子的文本", Value::Text("true".to_string())),
        ("数字样子的文本", Value::Text("123".to_string())),
        ("含反斜杠（MySQL 转义符）", Value::Text("a\\b".to_string())),
        ("含单引号", Value::Text("it's".to_string())),
    ]
}

/// 唯一表名（避免与并行用例 / 残留表撞名）
fn probe_table(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("rds_k8a_{prefix}_{nanos}")
}

/// 走完整链路：建表 → 事务内绑定写入 → 提交 → 事务外读回逐值比对
async fn assert_roundtrip(db: &dyn Database, table: &str) {
    db.query(&format!("CREATE TABLE {table} (id INTEGER, v VARCHAR(64))"))
        .await
        .expect("建表");

    let samples = probes();
    let mut tx = db.begin_transaction().await.expect("begin_transaction");

    // 模板统一写 `?`，按驱动报的占位符风格翻译——这正是上层（K8b 的写回）要走的写法
    let template = format!("INSERT INTO {table} (id, v) VALUES (?, ?)");
    let insert_sql = bind_positional(&template, db.placeholder_style()).into_owned();

    for (index, (label, value)) in samples.iter().enumerate() {
        tx.query_with_params(&insert_sql, vec![Value::Int(index as i64), value.clone()])
            .await
            .unwrap_or_else(|error| panic!("第 {index} 个样本（{label}）绑定写入失败：{error}"));
    }
    let null_index = samples.len() as i64;
    tx.query_with_params(&insert_sql, vec![Value::Int(null_index), Value::Null])
        .await
        .expect("NULL 绑定写入失败");
    tx.commit().await.expect("commit");

    let result = db
        .query(&format!("SELECT id, v FROM {table} ORDER BY id"))
        .await
        .expect("读回失败");
    let rows = result.to_rows();
    assert_eq!(rows.len(), samples.len() + 1, "行数不对：有样本没写进去");

    for (index, (label, value)) in samples.iter().enumerate() {
        let actual = rows[index][1].to_string();
        assert_eq!(
            actual,
            value.to_string(),
            "第 {index} 个样本（{label}）读回失真：写的是 {:?}，读回的是 {actual:?}",
            value.to_string()
        );
    }
    assert_eq!(
        rows[samples.len()][1],
        Value::Null,
        "绑定 Value::Null 必须读回真 NULL，而不是字符串 \"NULL\""
    );

    let _ = db.query(&format!("DROP TABLE {table}")).await;
}

#[tokio::test]
async fn sqlite_transaction_binds_values_without_distortion() {
    let db = SqliteDatabase::from_connection(
        rusqlite::Connection::open_in_memory().expect("打开内存 SQLite"),
    );
    assert_roundtrip(&db, &probe_table("sqlite")).await;
}

#[tokio::test]
async fn duckdb_transaction_binds_values_without_distortion() {
    let db = DuckDbDatabase::from_connection(
        duckdb::Connection::open_in_memory().expect("打开内存 DuckDB"),
    );
    assert_roundtrip(&db, &probe_table("duckdb")).await;
}

#[tokio::test]
async fn postgres_transaction_binds_values_without_distortion() {
    let Some(url) = std::env::var("RDS_TEST_PG_URL").ok() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = match PostgresNativeDatabase::new(&url).await {
        Ok(db) => db,
        Err(error) => {
            eprintln!("跳过：RDS_TEST_PG_URL 连接失败：{error}");
            return;
        }
    };
    // PG 是 `Numbered`：模板里的 `?` 必须先翻译成 `$1/$2`，这里同时验了能力位
    assert_eq!(
        db.placeholder_style(),
        rds_driver::traits::PlaceholderStyle::Numbered,
        "PG 原生协议只认 $n，能力位必须是 Numbered"
    );
    assert_roundtrip(&db, &probe_table("pg")).await;
}

#[tokio::test]
async fn mysql_transaction_binds_values_without_distortion() {
    let Some(url) = std::env::var("RDS_TEST_MYSQL_URL").ok() else {
        eprintln!("跳过：未设置 RDS_TEST_MYSQL_URL");
        return;
    };
    let db = match MySqlNativeDatabase::new(&url).await {
        Ok(db) => db,
        Err(error) => {
            eprintln!("跳过：RDS_TEST_MYSQL_URL 连接失败：{error}");
            return;
        }
    };
    assert_roundtrip(&db, &probe_table("mysql")).await;
}

/// 没覆写 `query_with_params` 的事务对象必须**拒绝**非空参数，不许忽略参数跑原句
///
/// 忽略参数 = 每个占位符的位置没有值，写进库的会是 NULL 或语法错。默认实现宁可
/// 报「这个端口不支持」，也不产生一次"看起来成功"的错写。
struct NoBindingTransaction;

#[async_trait::async_trait]
impl Transaction for NoBindingTransaction {
    async fn query(
        &mut self,
        _sql: &str,
    ) -> Result<shared::models::QueryResult, shared::error::CoreError> {
        Ok(shared::models::QueryResult::simple(
            vec!["ok".to_string()],
            None,
            Some(true),
        ))
    }

    async fn commit(&mut self) -> Result<(), shared::error::CoreError> {
        Ok(())
    }

    async fn rollback(&mut self) -> Result<(), shared::error::CoreError> {
        Ok(())
    }
}

#[tokio::test]
async fn transaction_without_binding_rejects_params_instead_of_dropping_them() {
    let mut tx = NoBindingTransaction;
    let error = tx
        .query_with_params("update t set v = ?", vec![Value::Text("x".to_string())])
        .await
        .expect_err("不支持绑定的事务对象必须报错，不能忽略参数");
    assert!(
        error.to_string().contains("参数绑定"),
        "错误里要点明是参数绑定不支持：{error}"
    );

    // 空参数仍等价于普通 query（老调用方不受影响）
    tx.query_with_params("select 1", vec![])
        .await
        .expect("空参数应退化成普通 query");
}
