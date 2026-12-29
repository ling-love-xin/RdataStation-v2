//! K8b-4：真机写回端到端（生成侧 → 绑定执行 → 真库读回）。
//!
//! 前面几刀的分工：K8b-1 只验「生成出来的模板与参数对不对」（纯单测），K8b-2 只验
//! 「绑定语句经执行器逐条跑、失败整批回滚」（FakeGateway）。两段之间在真库上一直是空的——
//! 而这一刀要证明的正是**旧路径的三处真实失真在真机上消失**：
//!
//! 1. 字符串 `"true"` 被 `cell_literal` 猜成布尔 → 旧路径写 `SET v = TRUE`；
//! 2. 字符串 `"0123"` 与数字无法区分 → 旧路径写 `SET v = 0123`（前导零丢）；
//! 3. MySQL 把字面量里的 `\` 当转义符 → 旧路径 `'a\b'` 往回读少一个字符。
//!
//! 链路走的是生产实现，一处不假：`result_panel::changes::commit_updates_cells`（含
//! `BindColumns` / `CastStyle`）→ `WorkbenchSqlGateway::begin / execute_bound / commit`
//! → 引擎 `execute_in_transaction_with_params` → 驱动 `query_with_params` → 源库。
//!
//! 门控与 `editor_real_sql.rs` 同一条：只认 `RDS_TEST_MYSQL_URL` / `RDS_TEST_PG_URL`，
//! 未设就跳过（通过），设了连不上就是失败。

use std::collections::BTreeMap;

use editor_model::contract::exec::FetchDirective;
use editor_model::result::CellValue;
use editor_services::sql::executor::{QueryOutcome, SqlGateway};
use rds_app::editor_ports::sql::WorkbenchSqlGateway;
use result_panel::changes::{
    BindColumns, CastStyle, CellChange, CellChangeStatus, commit_updates_cells,
};
use result_panel::export::RowKey;
use result_panel::store::{ColumnType, Rows};

/// 驱动 id ↔ 环境变量（口径同 `editor_real_sql.rs` / `official_driver_real.rs`）
const TARGETS: [(&str, &str); 2] = [
    ("mysql_native", "RDS_TEST_MYSQL_URL"),
    ("postgres_native", "RDS_TEST_PG_URL"),
];

const TABLE: &str = "k8b_wb";
const COLUMNS: [&str; 4] = ["id", "v_true", "v_num", "v_bs"];

/// 真库建表 → 改三格 → 读回：三类失真一个都不许出现。
#[test]
fn writeback_binds_values_so_text_stays_text_on_real_servers() {
    engine::driver::AutoDriverRegistrar::auto_register();

    let mut checked = 0;
    for (driver, env) in TARGETS {
        let Ok(url) = std::env::var(env) else {
            eprintln!("⏭️  {driver}：未设 {env}，跳过（不算失败）");
            continue;
        };
        checked += 1;
        check_one(driver, &url);
    }

    if checked == 0 {
        eprintln!("⚠️  未设 RDS_TEST_MYSQL_URL / RDS_TEST_PG_URL，K8b 写回链未覆盖（不算失败）");
    }
}

fn check_one(driver: &str, url: &str) {
    // PG 的文本参数绑 int/numeric/date 会被服务端拒，生成侧按声明类型加 `?::text::<类型>`；
    // MySQL 实测可直接绑文本，不加 cast（K8b-1 的真机类型矩阵结论）。
    let style = if driver.starts_with("postgres") {
        CastStyle::PgText
    } else {
        CastStyle::None
    };

    let gateway = WorkbenchSqlGateway::new().expect("SQL 网关");
    // MySQL 的测试 DSN 指到系统库 `mysql`，不往里建表：先建一个专用库，再把 DSN 的库名换掉。
    // 表名保持裸写——`commit_updates_cells` 里的 `quote_ident` 会把带点的名字整体加引号。
    let url = if driver.starts_with("mysql") {
        let bootstrap = connect(driver, url);
        let _ = gateway.query_in_schema(
            &bootstrap,
            "CREATE DATABASE IF NOT EXISTS rds_test",
            FetchDirective::default(),
            "",
            None,
        );
        url.replace("/mysql", "/rds_test")
    } else {
        url.to_string()
    };
    let conn = connect(driver, &url);
    let doc = format!("doc-k8b4-{driver}");

    // 真机的会话连接：写回事务挂在 `s:<文档>` 上（K11c），没登记就没法开会话事务。
    // 生产由工作台开 tab 时做同一步（`workbench/src/view/lifecycle.rs`）。
    engine::connection_manager::get_connection_manager().open_session(&conn, &doc);

    // 1. 建表 + 一行种子值（共享连接、无归属，不进会话事务）
    let ddl = [
        format!("DROP TABLE IF EXISTS {TABLE}"),
        format!(
            "CREATE TABLE {TABLE} (id INT PRIMARY KEY, v_true VARCHAR(32), v_num VARCHAR(32), v_bs VARCHAR(32))"
        ),
        format!("INSERT INTO {TABLE} (id, v_true, v_num, v_bs) VALUES (1, 'seed', 'seed', 'seed')"),
    ];
    for sql in &ddl {
        query(&gateway, &conn, sql, driver);
    }

    // 2. 生成侧：三格一起改（同一行 → 一条 UPDATE，SET 3 参 + 键 1 参 + 守卫旧值 3 参）
    let changes = [
        (1usize, "true".to_string()),
        (2usize, "0123".to_string()),
        (3usize, "a\\b".to_string()), // 真值 a\b（一个反斜杠）
    ];
    let cells: Vec<CellChange> = changes
        .iter()
        .map(|(column, edited)| CellChange {
            row: 0,
            column: *column,
            original: "seed".to_string(),
            edited: edited.clone(),
            edited_null: false,
            status: CellChangeStatus::Pending,
        })
        .collect();
    let mut pending: BTreeMap<usize, Vec<&CellChange>> = BTreeMap::new();
    pending.insert(0, cells.iter().collect());

    let columns: Vec<String> = COLUMNS.iter().map(|name| name.to_string()).collect();
    let rows = Rows::from_text(vec![vec![
        "1".to_string(),
        "seed".to_string(),
        "seed".to_string(),
        "seed".to_string(),
    ]]);
    // 驱动直报的类型名（PG 报 int4/varchar，MySQL 报 int/varchar）；MySQL 不加 cast 时用不到，
    // 但仍按真实形态给，保证两条链走的是同一份代码。
    let types: Vec<Option<ColumnType>> = ["int4", "varchar", "varchar", "varchar"]
        .iter()
        .map(|name| Some(ColumnType::parse(*name)))
        .collect();
    let bind = BindColumns::with_types(&types, style);

    let commit = commit_updates_cells(
        TABLE,
        &RowKey::single("id"),
        &columns,
        &rows,
        None,
        &pending,
        &bind,
    )
    .unwrap_or_else(|error| panic!("{driver} 生成写回语句失败：{error}"));

    assert_eq!(
        commit.statements.len(),
        1,
        "{driver} 同一行多列应合成一条 UPDATE"
    );
    let statement = &commit.statements[0];
    assert_eq!(
        statement.params.len(),
        7,
        "{driver} 参数应为 SET 3 + 键 1 + 守卫旧值 3，实际 {:?}",
        statement.params
    );
    // 模板里不许出现任何字面量——值只在 params 里（这是「不拼文本」的硬判据）。
    // 注意别用 `contains("true")` 判：列名就叫 `v_true`，会误伤。
    assert!(
        !statement.sql.contains('\''),
        "{driver} 模板里出现了引号字面量：{}",
        statement.sql
    );
    assert_eq!(
        statement.sql.matches('?').count(),
        statement.params.len(),
        "{driver} 占位符个数与绑定值不等：{}",
        statement.sql
    );
    let bound: Vec<&str> = statement
        .params
        .iter()
        .map(|value| match value {
            CellValue::Text(text) => text.as_str(),
            CellValue::Null => "<null>",
            _ => "<非文本>",
        })
        .collect();
    assert_eq!(
        bound,
        vec!["true", "0123", "a\\b", "1", "seed", "seed", "seed"],
        "{driver} 绑定值必须与模板占位同序，且一律走文本"
    );
    if style == CastStyle::PgText {
        assert!(
            statement.sql.contains("?::text::varchar"),
            "PG 的文本占位符必须带声明类型 cast：{}",
            statement.sql
        );
    }

    // 3. 执行侧：一笔事务，逐条绑定执行
    gateway.begin(&conn, &doc).expect("开会话事务");
    for item in &commit.statements {
        if let Err(error) = gateway.execute_bound(&conn, &item.sql, item.params.clone(), &doc) {
            let _ = gateway.rollback(&conn, &doc);
            panic!("{driver} 绑定执行失败：{error}\n模板：{}", item.sql);
        }
    }
    gateway.commit(&conn, &doc).expect("提交写回事务");

    // 4. 读回断言（两库通用 SQL：char_length / substr 都在）
    let check = format!(
        "SELECT count(*) FROM {TABLE} WHERE id = 1 \
         AND v_true = 'true' \
         AND v_num = '0123' \
         AND char_length(v_bs) = 3 \
         AND substr(v_bs, 1, 1) = 'a' \
         AND substr(v_bs, 3, 1) = 'b'"
    );
    let outcome = query(&gateway, &conn, &check, driver);
    let hit = outcome
        .table
        .cell(0, 0)
        .map(cell_text)
        .unwrap_or_else(|| panic!("{driver} count(*) 没有回值"));
    assert_eq!(
        hit, "1",
        "{driver} 写回后读回不匹配：'true' 文本 / '0123' 前导零 / a\\b 三格至少一格失真"
    );

    // 再直接把三格原文读回来打一行日志，出问题时一眼看得见实际存了什么
    let dump = query(
        &gateway,
        &conn,
        &format!("SELECT v_true, v_num, v_bs FROM {TABLE} WHERE id = 1"),
        driver,
    );
    let values: Vec<String> = (0..3)
        .filter_map(|column| dump.table.cell(0, column).map(cell_text))
        .collect();
    eprintln!("✅ {driver}：写回读回 = {values:?}");
    assert_eq!(values[1], "0123", "{driver} 前导零必须保留");
    assert_eq!(values[2], "a\\b", "{driver} 反斜杠必须原样保留");

    // 收尾：表不留在真机上（跑挂了也会在这里留不下，下轮 DROP IF EXISTS 兜底）
    let _ = gateway.query_in_schema(
        &conn,
        &format!("DROP TABLE IF EXISTS {TABLE}"),
        FetchDirective::default(),
        "",
        None,
    );
}

/// 建真连接（引擎声明的测试/工具入口，不落库、不走对话框）
fn connect(driver: &str, url: &str) -> String {
    let runtime = tokio::runtime::Runtime::new().expect("测试 runtime");
    let id = runtime.block_on(async {
        let mut config = engine::driver::DriverConnectionConfig::new(driver);
        config.name = Some(format!("K8b-4 真库 {driver}"));
        config.url_override = Some(url.to_string());
        engine::connection_manager::get_connection_manager()
            .create_connection_with_registry(config)
            .await
            .unwrap_or_else(|error| panic!("{driver} 真机建连失败：{error}"))
            .0
    });
    drop(runtime);
    id
}

/// 共享连接上跑一条语句（owner 空 = 无归属），失败就把驱动原话打出来
fn query(gateway: &WorkbenchSqlGateway, conn: &str, sql: &str, driver: &str) -> QueryOutcome {
    gateway
        .query_in_schema(conn, sql, FetchDirective::default(), "", None)
        .unwrap_or_else(|error| panic!("{driver} 执行失败：{error}\nSQL：{sql}"))
}

/// 断言用的宽松取文本（count 回来可能是 Int 也可能是 Text，两库不一致）
fn cell_text(value: &CellValue) -> String {
    match value {
        CellValue::Null => String::new(),
        CellValue::Int(number) => number.to_string(),
        CellValue::Float(number) => number.to_string(),
        CellValue::Bool(flag) => flag.to_string(),
        CellValue::Text(text) => text.clone(),
        CellValue::Bytes(_) => "<bytes>".to_string(),
    }
}
