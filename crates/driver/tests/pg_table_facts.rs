//! PG 表汇总事实（`table_facts`）：`pg_class.reltuples` + `pg_index` 计数。
//!
//! 关键口径：**没 ANALYZE 过的表 `reltuples = -1`**，驱动必须把它当「不知道」（`None`），
//! 不能编成 0 行。本用例在同一个表上先取未 ANALYZE 的结果、再 ANALYZE 后复取，
//! 把这条口径与「ANALYZE 后确实有数」两边都钉住。
//!
//! 需要真机 PG：设置 `RDS_TEST_PG_URL`（例：`postgres://postgres:…@192.168.3.138:5432/postgres`）。
//! 未设置时跳过（不制造假红）。

use rds_driver::native::postgres_native::PostgresNativeDatabase;
use rds_driver::traits::Database;

const SCHEMA: &str = "rds_facts_pg";

fn url() -> Option<String> {
    std::env::var("RDS_TEST_PG_URL").ok()
}

async fn connect(url: &str) -> Option<PostgresNativeDatabase> {
    match PostgresNativeDatabase::new(url).await {
        Ok(db) => Some(db),
        Err(e) => {
            eprintln!("跳过：RDS_TEST_PG_URL 连接失败：{e}");
            None
        }
    }
}

#[tokio::test]
async fn pg_table_facts_reads_reltuples_and_index_count() {
    let Some(url) = url() else {
        eprintln!("⏭️  未设 RDS_TEST_PG_URL，跳过");
        return;
    };
    let Some(db) = connect(&url).await else {
        return;
    };

    db.query(&format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"))
        .await
        .expect("清残留 schema");
    db.query(&format!("CREATE SCHEMA {SCHEMA}"))
        .await
        .expect("建 schema");
    db.query(&format!(
        "CREATE TABLE {SCHEMA}.t (a INT PRIMARY KEY, b TEXT NOT NULL)"
    ))
    .await
    .expect("建表");
    db.query(&format!("CREATE INDEX i_b ON {SCHEMA}.t (b)"))
        .await
        .expect("建索引");
    db.query(&format!(
        "INSERT INTO {SCHEMA}.t VALUES (1,'x'),(2,'y'),(3,'z')"
    ))
    .await
    .expect("插 3 行");

    // ① 刚建好、未 ANALYZE：reltuples = -1 → 行数必须是 None（不是 0）
    let fresh = <PostgresNativeDatabase as Database>::table_facts(
        &db,
        &SCHEMA,
        Some(SCHEMA),
        "t",
    )
    .await
    .expect("内省成功")
    .expect("存在的表必须给出事实");
    assert_eq!(
        fresh.row_count, None,
        "未 ANALYZE 的表 reltuples = -1，不能当成 0 行"
    );
    assert_eq!(fresh.index_count, Some(2), "主键索引 + i_b");

    // ② ANALYZE 之后：小表全采样，估计就是真实行数
    db.query(&format!("ANALYZE {SCHEMA}.t"))
        .await
        .expect("analyze");
    let analyzed = <PostgresNativeDatabase as Database>::table_facts(
        &db,
        &SCHEMA,
        Some(SCHEMA),
        "t",
    )
    .await
    .expect("内省成功")
    .expect("存在的表必须给出事实");
    assert_eq!(analyzed.row_count, Some(3), "ANALYZE 后 3 行：{analyzed:?}");
    assert_eq!(analyzed.index_count, Some(2));

    // ③ 不存在的表 → None（不编 0）
    assert!(
        <PostgresNativeDatabase as Database>::table_facts(
            &db,
            &SCHEMA,
            Some(SCHEMA),
            "nope"
        )
        .await
        .expect("内省成功")
        .is_none(),
        "查不到的表不能编一个 0 出来"
    );

    db.query(&format!("DROP SCHEMA {SCHEMA} CASCADE"))
        .await
        .expect("清理 schema");
}
