//! 服务端游标 vs `OFFSET` 续取的**代价量化**（台账 #8 的遗留项）。
//!
//! 这不是断言套件，是**测量报告**：默认 `#[ignore]`，跑法
//! `$env:RDS_TEST_PG_URL=... ; cargo test -p rds-driver --test pg_cursor_vs_offset_cost -- --ignored --nocapture`
//!
//! 测两个现实场景（都在真机 PG 上，1,000,000 行 × 3 列）：
//! 1. **逐页下翻**（首屏 500 + 连续 19 页）：游标位置在服务端前进；`OFFSET` 每页都要
//!    从头重算，代价随页号线性涨。
//! 2. **深跳一页**（`offset = 900_000`）：只有 `OFFSET` 能做（游标没有随机访问）；
//!    这一项用来说明「游标不是万能替代」。
//!
//! 客户端内存这一项这里**测不了也不需要测**：两个出口都用 `PageSink` 丢弃页（不留整集），
//! 差别只在服务端要重算多少行。真要测「整集常驻」的内存，那是结果集档位的事，不在这里。

use std::time::{Duration, Instant};

use rds_driver::fetch::{
    CursorSession, FetchLimits, FetchMode, FetchOp, FetchPlan, Flow, Page, PageRows, PageSink,
};
use rds_driver::native::postgres_native::PostgresNativeDatabase;
use rds_driver::traits::Database;

const ROWS: i64 = 1_000_000;
const PAGE: usize = 500;
const PAGES: usize = 20;
const DEEP_SKIP: u64 = 900_000;

struct Count {
    rows: usize,
}

impl PageSink for Count {
    fn push(&mut self, page: Page) -> Flow {
        self.rows = match &page.rows {
            PageRows::Arrow(batches) => batches.iter().map(|b| b.num_rows()).sum(),
            PageRows::Values(values) => values.len(),
        };
        Flow::Continue
    }
    fn should_stop(&self) -> bool {
        false
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[tokio::test]
#[ignore = "测量报告：需要真机 PG（RDS_TEST_PG_URL）且会建 100 万行临时表"]
async fn cursor_versus_offset_costs() {
    let Some(url) = std::env::var("RDS_TEST_PG_URL").ok() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL");
        return;
    };
    let db = PostgresNativeDatabase::new(&url).await.expect("连接 PG");

    let t0 = Instant::now();
    let _ = db.query("DROP TABLE IF EXISTS pg_cursor_cost_bench").await;
    db.query(&format!(
        "CREATE TABLE pg_cursor_cost_bench AS SELECT g::bigint AS n, \
         repeat('x', 80) AS pad, (g * 1.5)::double precision AS f \
         FROM generate_series(1, {ROWS}) g"
    ))
    .await
    .expect("建 100 万行测表");
    println!(
        "[准备] 建表 + 100 万行：{:.0} ms（一次性，不计入对比）",
        ms(t0.elapsed())
    );

    let limits = FetchLimits {
        first_page: std::num::NonZeroU32::new(PAGE as u32).expect("非零"),
        page: std::num::NonZeroU32::new(PAGE as u32).expect("非零"),
        cap: ROWS as u64,
    };
    let sql = "SELECT n, pad, f FROM pg_cursor_cost_bench ORDER BY n";

    // ---- 场景 1a：游标逐页 ----
    db.open_cursor(sql).await.expect("open_cursor");
    let mut cursor_pages = Vec::with_capacity(PAGES);
    for _ in 0..PAGES {
        let mut sink = Count { rows: 0 };
        let started = Instant::now();
        db.fetch_cursor(PAGE as u32, &mut sink).await.expect("fetch_cursor");
        cursor_pages.push(ms(started.elapsed()));
        assert_eq!(sink.rows, PAGE, "每页 500 行");
    }
    db.close_cursor().await.expect("close_cursor");

    // ---- 场景 1b：OFFSET 逐页（首屏 First，其后 Next）----
    let mut offset_pages = Vec::with_capacity(PAGES);
    for page_no in 0..PAGES {
        let op = if page_no == 0 {
            FetchOp::First
        } else {
            FetchOp::Next {
                offset: (page_no * PAGE) as u64,
            }
        };
        let plan = FetchPlan {
            limits,
            mode: FetchMode::Auto,
            op,
        };
        let mut sink = Count { rows: 0 };
        let started = Instant::now();
        db.execute_paged(sql, &plan, &mut sink)
            .await
            .expect("execute_paged");
        offset_pages.push(ms(started.elapsed()));
        assert_eq!(sink.rows, PAGE, "每页 500 行");
    }

    // ---- 场景 2：深跳一页（游标做不了）----
    let plan = FetchPlan {
        limits,
        mode: FetchMode::Auto,
        op: FetchOp::Next { offset: DEEP_SKIP },
    };
    let mut sink = Count { rows: 0 };
    let started = Instant::now();
    db.execute_paged(sql, &plan, &mut sink)
        .await
        .expect("深跳页");
    let deep = ms(started.elapsed());

    // ---- 报告 ----
    println!("\n[逐页下翻] 1,000,000 行表，每页 500，共 {PAGES} 页（首屏含在内）");
    println!("  页号  cursor ms  offset ms");
    for (i, (c, o)) in cursor_pages.iter().zip(&offset_pages).enumerate() {
        println!("  {:>3}   {:>9.1}  {:>9.1}", i + 1, c, o);
    }
    let c_first = cursor_pages[0];
    let o_first = offset_pages[0];
    let c_rest: f64 = cursor_pages[1..].iter().sum::<f64>() / (PAGES - 1) as f64;
    let o_rest: f64 = offset_pages[1..].iter().sum::<f64>() / (PAGES - 1) as f64;
    let c_total: f64 = cursor_pages.iter().sum();
    let o_total: f64 = offset_pages.iter().sum();
    println!("  首屏：cursor {c_first:.1} / offset {o_first:.1}");
    println!("  第 2 页起均值：cursor {c_rest:.1} / offset {o_rest:.1}（OFFSET 每页重算）");
    println!("  {PAGES} 页合计：cursor {c_total:.1} / offset {o_total:.1}");
    println!("\n[深跳] offset = {DEEP_SKIP} 的一页：{deep:.1} ms —— 游标没有随机访问，做不了这一页");
    println!(
        "\n[结论口径] 客户端都不留整集（`PageSink` 丢弃），差别在服务端重算量；\
         游标 = 单连接 + 事务 + `WITH HOLD`，随机访问/排序下推受限。\n"
    );

    let _ = db.query("DROP TABLE IF EXISTS pg_cursor_cost_bench").await;
}
