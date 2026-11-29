//! PG 视图源版 DDL（`get_table_ddl`）：`pg_get_viewdef` 拼回 `CREATE [MATERIALIZED] VIEW`。
//!
//! 这条通道的动机是「视图没有合成器」：`create_table_ddl` 生不出 `CREATE VIEW`，所以视图的
//! 定义只能从 catalog 拿原文。普通表仍返回 `None`（交给上层的合成器），本用例两边都钉住，
//! 免得哪天有人给表也拼一份"源版"，让「合成」标签变成谎话。
//!
//! 需要真机 PG：设置 `RDS_TEST_PG_URL`（例：`postgres://postgres:…@192.168.3.138:5432/postgres`）。
//! 未设置时跳过（不制造假红）。

use rds_driver::native::postgres_native::PostgresNativeDatabase;
use rds_driver::traits::Database;

const SCHEMA: &str = "rds_view_ddl_pg";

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
async fn pg_view_ddl_is_the_real_definition() {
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
    db.query(&format!("CREATE TABLE {SCHEMA}.t (a INT, b TEXT)"))
        .await
        .expect("建表");
    db.query(&format!(
        "CREATE VIEW {SCHEMA}.v AS SELECT a, b FROM {SCHEMA}.t WHERE a > 0"
    ))
    .await
    .expect("建视图");
    // 带空格 + 大写的名字：只有加了引号才拼得回可执行语句（`My View` 不加引号会被折叠成
    // `my_view`，粘回 psql 就指向另一张不存在的视图）。
    db.query(&format!(
        "CREATE VIEW {SCHEMA}.\"My View\" AS SELECT a FROM {SCHEMA}.t"
    ))
    .await
    .expect("建带引号的视图");
    db.query(&format!(
        "CREATE MATERIALIZED VIEW {SCHEMA}.mv AS SELECT count(*) AS n FROM {SCHEMA}.t"
    ))
    .await
    .expect("建物化视图");

    // ① 普通视图：`CREATE VIEW "<schema>"."<name>" AS` + 原文 SELECT
    let view = <PostgresNativeDatabase as Database>::get_table_ddl(
        &db,
        &SCHEMA,
        Some(SCHEMA),
        "v",
    )
    .await
    .expect("内省成功")
    .expect("视图必须有源版");
    assert!(
        view.starts_with(&format!("CREATE VIEW \"{SCHEMA}\".\"v\" AS\n")),
        "头部要能直接粘回 psql：{view}"
    );
    assert!(
        view.contains("FROM") && view.contains("WHERE"),
        "`pg_get_viewdef` 的原文 SELECT 要完整带过来：{view}"
    );

    // ② 引号：名字原样出现（空格 / 大小写不丢）
    let quoted = <PostgresNativeDatabase as Database>::get_table_ddl(
        &db,
        &SCHEMA,
        Some(SCHEMA),
        "My View",
    )
    .await
    .expect("内省成功")
    .expect("带引号的视图同样要给出源版");
    assert!(
        quoted.starts_with(&format!("CREATE VIEW \"{SCHEMA}\".\"My View\" AS\n")),
        "名字必须带引号，否则粘回 psql 指向另一张视图：{quoted}"
    );

    // ③ 物化视图：拼 `CREATE MATERIALIZED VIEW`
    let mv = <PostgresNativeDatabase as Database>::get_table_ddl(
        &db,
        &SCHEMA,
        Some(SCHEMA),
        "mv",
    )
    .await
    .expect("内省成功")
    .expect("物化视图必须有源版");
    assert!(
        mv.starts_with(&format!("CREATE MATERIALIZED VIEW \"{SCHEMA}\".\"mv\" AS\n")),
        "{mv}"
    );

    // ④ 普通表 → None（表走上层的「合成」，这里不能冒充源版）
    assert!(
        <PostgresNativeDatabase as Database>::get_table_ddl(&db, &SCHEMA, Some(SCHEMA), "t")
            .await
            .expect("内省成功")
            .is_none(),
        "表没有 SHOW CREATE 等价物，必须返回 None 交给合成器"
    );

    db.query(&format!("DROP SCHEMA {SCHEMA} CASCADE"))
        .await
        .expect("清理 schema");
}
