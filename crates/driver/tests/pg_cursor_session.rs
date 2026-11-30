//! 服务端游标会话（[`CursorSession`]）真机套件。
//!
//! 三件事必须成立，否则「服务端游标」就只是换了个名字的无状态续取：
//! 1. **位置保持在服务端**：第 2 页从第 501 行开始，不是重跑再跳；
//! 2. **续取同一快照**：`Applied.consistency = Stable`（这是它相对 `execute_paged` 的唯一价值）；
//! 3. **关闭幂等**：重复 `close_cursor` 不报错，`has_cursor` 如实翻转。
//!
//! 需要真机：`RDS_TEST_PG_URL`。未设置时整靶跳过。

use rds_driver::fetch::{
    Applied, Consistency, CursorSession, Exhausted, LimitImpl, Page, PageRows, PageSink,
};
use rds_driver::native::postgres_native::PostgresNativeDatabase;
use rds_driver::traits::Database;

fn url() -> Option<String> {
    std::env::var("RDS_TEST_PG_URL").ok()
}

#[derive(Default)]
struct Collect {
    rows: Vec<usize>,
    first: Vec<Option<i64>>,
    applied: Vec<Applied>,
}

impl PageSink for Collect {
    fn push(&mut self, page: Page) -> rds_driver::fetch::Flow {
        let (n, first) = match &page.rows {
            PageRows::Arrow(batches) => {
                let n = batches.iter().map(|b| b.num_rows()).sum();
                let first = batches
                    .first()
                    .filter(|b| b.num_rows() > 0)
                    .and_then(|b| {
                        b.column(0)
                            .as_any()
                            .downcast_ref::<arrow::array::Int64Array>()
                            .map(|a| a.value(0))
                    });
                (n, first)
            }
            PageRows::Values(values) => (
                values.len(),
                values
                    .first()
                    .and_then(|r| r.first())
                    .and_then(|v| v.to_string().parse::<i64>().ok()),
            ),
        };
        self.rows.push(n);
        self.first.push(first);
        self.applied.push(page.applied);
        rds_driver::fetch::Flow::Continue
    }

    fn should_stop(&self) -> bool {
        false
    }
}

/// 1200 行、每页 500：位置递增、三页都是 Stable、第 4 次到底。
#[tokio::test]
async fn cursor_keeps_position_and_reports_stable() {
    let Some(url) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = PostgresNativeDatabase::new(&url).await.expect("连接 PG");
    let _ = db.query("DROP TABLE IF EXISTS pg_cursor_seed").await;
    db.query(
        "CREATE TABLE pg_cursor_seed AS \
         SELECT g::bigint AS n FROM generate_series(1, 1200) g",
    )
    .await
    .expect("建表");

    db.open_cursor("SELECT n FROM pg_cursor_seed ORDER BY n")
        .await
        .expect("open_cursor");
    assert!(db.has_cursor(), "开完之后 has_cursor 必须是 true");

    // 第 1、2、3 页：各 500 / 500 / 200，首行 1 / 501 / 1001（位置真的在服务端前进）
    for (page_no, (expect_rows, expect_first)) in [(500usize, 1i64), (500, 501), (200, 1001)]
        .into_iter()
        .enumerate()
    {
        let mut sink = Collect::default();
        let applied = db.fetch_cursor(500, &mut sink).await.expect("fetch_cursor");

        assert_eq!(sink.rows, vec![expect_rows], "第 {} 页行数", page_no + 1);
        assert_eq!(
            sink.first,
            vec![Some(expect_first)],
            "第 {} 页首行：游标位置必须保持（不是重跑再跳）",
            page_no + 1
        );
        assert_eq!(
            applied.consistency,
            Consistency::Stable,
            "游标会话只有一条连接、一个快照：必须报 Stable"
        );
        assert_eq!(
            applied.limit,
            LimitImpl::ServerSide,
            "位置在服务端，停在这里就是服务端停"
        );
    }

    // 第 4 次：游标已空 → 0 行 + 到底
    let mut sink = Collect::default();
    let applied = db.fetch_cursor(500, &mut sink).await.expect("空的 fetch");
    assert_eq!(sink.rows, vec![0], "取完再取是空页");
    assert_eq!(applied.exhausted, Exhausted::Yes, "游标空了就是到底");
    assert!(!applied.truncated);

    db.close_cursor().await.expect("close_cursor");
    assert!(!db.has_cursor(), "关完之后 has_cursor 必须是 false");
    let _ = db.query("DROP TABLE IF EXISTS pg_cursor_seed").await;
}

/// 关闭幂等；重复 `open_cursor` 会先关掉旧游标（不报 `cursor already exists`）。
#[tokio::test]
async fn close_is_idempotent_and_open_replaces_the_old_cursor() {
    let Some(url) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = PostgresNativeDatabase::new(&url).await.expect("连接 PG");

    // 没开就关：允许
    db.close_cursor().await.expect("没游标时 close 也成功");
    assert!(!db.has_cursor());

    db.open_cursor("SELECT 1::bigint AS n").await.expect("第 1 次 open");
    db.open_cursor("SELECT 2::bigint AS n")
        .await
        .expect("第 2 次 open 应先关旧的，不报 cursor already exists");
    let mut sink = Collect::default();
    let applied = db.fetch_cursor(10, &mut sink).await.expect("fetch");
    assert_eq!(sink.first, vec![Some(2)], "取到的必须是新游标的行");
    assert_eq!(applied.exhausted, Exhausted::Yes);

    db.close_cursor().await.expect("第 1 次 close");
    db.close_cursor().await.expect("第 2 次 close 幂等");
    assert!(!db.has_cursor());
}

/// `should_stop` 在取之前就为真：什么都不取，报 `limit = None`（没取数就没有「在哪层停」）。
#[tokio::test]
async fn stop_before_fetch_reports_none_limit() {
    let Some(url) = url() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = PostgresNativeDatabase::new(&url).await.expect("连接 PG");
    db.open_cursor("SELECT 1::bigint AS n").await.expect("open");

    struct StopNow;
    impl PageSink for StopNow {
        fn push(&mut self, _page: Page) -> rds_driver::fetch::Flow {
            rds_driver::fetch::Flow::Stop
        }
        fn should_stop(&self) -> bool {
            true
        }
    }

    let mut sink = StopNow;
    let applied = db.fetch_cursor(10, &mut sink).await.expect("fetch");
    assert_eq!(applied.limit, LimitImpl::None, "没取就不许声称服务端停");
    assert_eq!(applied.exhausted, Exhausted::Unknown);
    db.close_cursor().await.ok();
}
