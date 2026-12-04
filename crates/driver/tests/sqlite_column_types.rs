//! K5b 回归：**类型由驱动直报，不从 Arrow 反推**（SQLite 侧）。
//!
//! 病因：`Page` 里原来只有 `columns`，`QueryResult.column_types` 只能靠 Arrow schema 反推。
//! 而 Arrow 是驱动自转的有损中间态——SQLite 的 `DATE` 列存文本，Arrow 侧看就是 `Utf8`，
//! 下游据此建列得到 `VARCHAR`，`ORDER BY` 就按字典序、`SUM` 直接报错。
//!
//! 本刀后 `Page.column_types` / `QueryResult.column_types` 报**声明的原话**
//! （`DATE` / `DECIMAL(10,2)` / `INTEGER`），表达式列如实给空串（不编 `TEXT`）。
//!
//! 无需外部服务：in-memory SQLite，确定性可跑。

use rds_driver::fetch::{FetchLimits, FetchMode, FetchOp, FetchPlan, Flow, Page, PageSink};
use rds_driver::native::sqlite::SqliteDatabase;
use rds_driver::traits::Database;
use rusqlite::Connection;

/// 只记第一页的列名与列类型。
#[derive(Default)]
struct TypeSink {
    columns: Vec<String>,
    column_types: Vec<String>,
}

impl PageSink for TypeSink {
    fn push(&mut self, page: Page) -> Flow {
        if self.columns.is_empty() {
            self.columns = page.columns;
            self.column_types = page.column_types;
        }
        Flow::Stop
    }

    fn should_stop(&self) -> bool {
        false
    }
}

fn open_db() -> SqliteDatabase {
    SqliteDatabase::from_connection(Connection::open_in_memory().expect("打开内存 SQLite"))
}

fn plan(op: FetchOp) -> FetchPlan {
    FetchPlan {
        limits: FetchLimits::DEFAULT,
        mode: FetchMode::Auto,
        op,
    }
}

async fn first_page_types(db: &SqliteDatabase, sql: &str) -> (Vec<String>, Vec<String>) {
    let mut sink = TypeSink::default();
    db.execute_paged(sql, &plan(FetchOp::First), &mut sink)
        .await
        .expect("分页取数");
    (sink.columns, sink.column_types)
}

/// 分页通道（编辑器取数走这条）：声明类型必须原话带出，不能被 Arrow 猜成 `TEXT`/`INTEGER`。
#[tokio::test]
async fn paged_fetch_reports_declared_types_not_arrow_guesses() {
    let db = open_db();
    db.query(
        "CREATE TABLE t (id INTEGER, amount DECIMAL(10,2), d DATE, ts TIMESTAMP, note VARCHAR(40))",
    )
    .await
    .expect("建表");
    db.query("INSERT INTO t VALUES (1, 12.34, '2026-12-04', '2026-12-04 10:00:00', 'x')")
        .await
        .expect("灌数据");

    let (columns, types) = first_page_types(&db, "SELECT id, amount, d, ts, note FROM t").await;

    assert_eq!(columns.len(), types.len(), "列名与列类型必须平行同长");
    assert_eq!(
        types,
        vec![
            "INTEGER".to_string(),
            "DECIMAL(10,2)".to_string(),
            "DATE".to_string(),
            "TIMESTAMP".to_string(),
            "VARCHAR(40)".to_string(),
        ],
        "必须报声明原话：`DECIMAL(10,2)` 的精度和 `DATE` 的身份都在里面，反推拿不回来"
    );
}

/// 0 行也要给类型：空表取样建临时表靠的就是列结构，没有类型就只能建成 `VARCHAR`。
#[tokio::test]
async fn empty_result_still_carries_types() {
    let db = open_db();
    db.query("CREATE TABLE t (amount DECIMAL(18,4), d DATE)")
        .await
        .expect("建表");

    let (columns, types) = first_page_types(&db, "SELECT amount, d FROM t").await;
    assert_eq!(columns, vec!["amount".to_string(), "d".to_string()]);
    assert_eq!(types, vec!["DECIMAL(18,4)".to_string(), "DATE".to_string()]);
}

/// 表达式列没有声明类型：如实给空串（让下游退回 Arrow），**不许**编一个 `TEXT` 出来。
#[tokio::test]
async fn expression_columns_say_nothing_instead_of_lying() {
    let db = open_db();
    db.query("CREATE TABLE t (n INTEGER)")
        .await
        .expect("建表");
    db.query("INSERT INTO t VALUES (7)").await.expect("灌数据");

    let (columns, types) = first_page_types(&db, "SELECT n * 2, n FROM t").await;
    assert_eq!(columns, vec!["n * 2".to_string(), "n".to_string()]);
    assert_eq!(types[0], "", "表达式列没有声明类型：留空，不猜");
    assert_eq!(types[1], "INTEGER", "真列照旧直报");
}

/// `query()`（事务内取数走这条）必须与分页通道同一口径，否则同一条 SQL
/// 在事务里外拿到两套类型——这正是"分析引擎里 `SUM` 有时能算有时不能"的来源。
#[tokio::test]
async fn plain_query_matches_paged_fetch() {
    let db = open_db();
    db.query("CREATE TABLE t (amount DECIMAL(12,3), d DATE)")
        .await
        .expect("建表");
    db.query("INSERT INTO t VALUES (1.5, '2026-12-04')")
        .await
        .expect("灌数据");

    let result = db
        .query("SELECT amount, d FROM t")
        .await
        .expect("普通查询");
    assert_eq!(
        result.column_types,
        vec!["DECIMAL(12,3)".to_string(), "DATE".to_string()]
    );
}
