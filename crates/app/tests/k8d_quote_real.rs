//! K8d：写回语句的**标识符引用**按方言（真机）。
//!
//! 旧实现只有一套「简单名裸写、其余双引号」，在源库上有两类真实失败：
//!
//! 1. **保留字列名**（PG / MySQL 的 `order`、MySQL 的 `select`）被当简单名裸写 →
//!    `SET order = ?` 语法错，整笔写回跑不起来；
//! 2. **含特殊字符的列名**走双引号 → MySQL 默认不把双引号当标识符引号（除非
//!    `ANSI_QUOTES`），那里它是字符串字面量，同样语法错。
//!
//! 这一刀让执行模板一律按方言加引号（MySQL 反引号 / 其余双引号），顺带修掉
//! 第三类：PG 里 `"MyCol"` 这种大小写混合的列，裸写会被折叠成 `mycol` → 列找不到。
//!
//! 门控与 `k8b_writeback_real.rs` 同一条：只认 `RDS_TEST_MYSQL_URL` / `RDS_TEST_PG_URL`，
//! 未设就跳过（通过），设了连不上就是失败。

use std::collections::BTreeMap;

use editor_model::contract::exec::FetchDirective;
use editor_services::sql::executor::{QueryOutcome, SqlGateway};
use rds_app::editor_ports::sql::WorkbenchSqlGateway;
use result_panel::changes::{
    BindColumns, CastStyle, CellChange, CellChangeStatus, QuoteStyle, commit_updates_cells,
};
use result_panel::export::RowKey;
use result_panel::store::{ColumnType, Rows};

/// 驱动 id ↔ 环境变量（口径同 `k8b_writeback_real.rs`）
const TARGETS: [(&str, &str); 2] = [
    ("mysql_native", "RDS_TEST_MYSQL_URL"),
    ("postgres_native", "RDS_TEST_PG_URL"),
];

const TABLE: &str = "k8d_quote";

#[test]
fn writeback_quotes_reserved_and_mixed_case_identifiers_on_real_servers() {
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
        eprintln!("⚠️  未设 RDS_TEST_MYSQL_URL / RDS_TEST_PG_URL，K8d 引用口径未覆盖（不算失败）");
    }
}

fn check_one(driver: &str, url: &str) {
    let postgres = driver.starts_with("postgres");
    let gateway = WorkbenchSqlGateway::new().expect("SQL 网关");
    // MySQL 的 DSN 指系统库 `mysql`，不往里建表：先建专用库，再把库名换掉
    let url = if postgres {
        url.to_string()
    } else {
        let bootstrap = connect(driver, url);
        let _ = gateway.query_in_schema(
            &bootstrap,
            "CREATE DATABASE IF NOT EXISTS rds_test",
            FetchDirective::default(),
            "",
            None,
        );
        url.replace("/mysql", "/rds_test")
    };
    let conn = connect(driver, &url);
    let doc = format!("doc-k8d-{driver}");
    engine::connection_manager::get_connection_manager().open_session(&conn, &doc);

    // ① 建表：两个列名都是"旧实现在源库上跑不通"的形状
    //    - PG：`order` 是保留字、`MyCol` 是大小写混合（裸写会被折叠成 mycol）
    //    - MySQL：`order` / `select` 都是保留字
    let (columns, types, ddl): (Vec<String>, Vec<Option<ColumnType>>, [String; 3]) = if postgres {
        (
            vec!["id".to_string(), "order".to_string(), "MyCol".to_string()],
            vec![
                Some(ColumnType::parse("int4")),
                Some(ColumnType::parse("varchar")),
                Some(ColumnType::parse("varchar")),
            ],
            [
                format!("DROP TABLE IF EXISTS {TABLE}"),
                format!(
                    "CREATE TABLE {TABLE} (id INT PRIMARY KEY, \"order\" VARCHAR(32), \"MyCol\" VARCHAR(32))"
                ),
                format!(
                    "INSERT INTO {TABLE} (id, \"order\", \"MyCol\") VALUES (1, 'seed', 'seed')"
                ),
            ],
        )
    } else {
        (
            vec!["id".to_string(), "order".to_string(), "select".to_string()],
            vec![
                Some(ColumnType::parse("int")),
                Some(ColumnType::parse("varchar")),
                Some(ColumnType::parse("varchar")),
            ],
            [
                format!("DROP TABLE IF EXISTS {TABLE}"),
                format!(
                    "CREATE TABLE {TABLE} (id INT PRIMARY KEY, `order` VARCHAR(32), `select` VARCHAR(32))"
                ),
                format!("INSERT INTO {TABLE} (id, `order`, `select`) VALUES (1, 'seed', 'seed')"),
            ],
        )
    };
    for sql in &ddl {
        query(&gateway, &conn, sql, driver);
    }

    // ② 生成侧：两列一起改（同一行一条 UPDATE）
    let cells: Vec<CellChange> = [("order", "new-order"), ("MyCol/select", "new-second")]
        .iter()
        .enumerate()
        .map(|(offset, (_, edited))| CellChange {
            row: 0,
            column: offset + 1,
            original: "seed".to_string(),
            edited: (*edited).to_string(),
            edited_null: false,
            status: CellChangeStatus::Pending,
        })
        .collect();
    let mut pending: BTreeMap<usize, Vec<&CellChange>> = BTreeMap::new();
    pending.insert(0, cells.iter().collect());
    let rows = Rows::from_text(vec![vec![
        "1".to_string(),
        "seed".to_string(),
        "seed".to_string(),
    ]]);

    let style = if postgres {
        CastStyle::PgText
    } else {
        CastStyle::None
    };
    let quote = if postgres {
        QuoteStyle::Double
    } else {
        QuoteStyle::Backtick
    };
    let bind = BindColumns::with_types(&types, style).with_quote(quote);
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
    // 硬判据：模板里保留字列必须被引号包住（旧实现这里是裸写 `order` / `select`）
    let quoted_first = if postgres { "\"order\"" } else { "`order`" };
    let quoted_second = if postgres { "\"MyCol\"" } else { "`select`" };
    assert!(
        statement.sql.contains(quoted_first),
        "{driver} 保留字列必须被引用：{}",
        statement.sql
    );
    assert!(
        statement.sql.contains(quoted_second),
        "{driver} 第二列必须被引用：{}",
        statement.sql
    );
    // 表名同样引用
    let quoted_table = if postgres {
        format!("\"{TABLE}\"")
    } else {
        format!("`{TABLE}`")
    };
    assert!(
        statement.sql.contains(&quoted_table),
        "{driver} 表名必须被引用：{}",
        statement.sql
    );
    eprintln!("{driver} 执行模板：{}", statement.sql);

    // ③ 执行侧：一笔事务，逐条绑定执行
    gateway.begin(&conn, &doc).expect("开会话事务");
    if let Err(error) = gateway.execute_bound(&conn, &statement.sql, statement.params.clone(), &doc)
    {
        let _ = gateway.rollback(&conn, &doc);
        panic!("{driver} 绑定执行失败：{error}\n模板：{}", statement.sql);
    }
    gateway.commit(&conn, &doc).expect("提交写回事务");

    // ④ 读回：两列都必须是新值（旧实现到不了这一步——语句本身就是语法错）
    let check = if postgres {
        format!("SELECT \"order\", \"MyCol\" FROM {TABLE} WHERE id = 1")
    } else {
        format!("SELECT `order`, `select` FROM {TABLE} WHERE id = 1")
    };
    let outcome = query(&gateway, &conn, &check, driver);
    let values: Vec<String> = (0..2)
        .filter_map(|column| outcome.table.cell(0, column).map(cell_text))
        .collect();
    assert_eq!(
        values,
        vec!["new-order".to_string(), "new-second".to_string()],
        "{driver} 写回后读回不匹配"
    );
    eprintln!("✅ {driver}：保留字 / 大小写列写回读回 = {values:?}");

    // 收尾：表不留在真机上
    let _ = gateway.query_in_schema(
        &conn,
        &format!("DROP TABLE IF EXISTS {TABLE}"),
        FetchDirective::default(),
        "",
        None,
    );
}

/// 建真连接（同 `k8b_writeback_real.rs`）
fn connect(driver: &str, url: &str) -> String {
    let runtime = tokio::runtime::Runtime::new().expect("测试 runtime");
    let id = runtime.block_on(async {
        let mut config = engine::driver::DriverConnectionConfig::new(driver);
        config.name = Some(format!("K8d 真库 {driver}"));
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

/// 共享连接上跑一条语句（owner 空 = 无归属）
fn query(gateway: &WorkbenchSqlGateway, conn: &str, sql: &str, driver: &str) -> QueryOutcome {
    gateway
        .query_in_schema(conn, sql, FetchDirective::default(), "", None)
        .unwrap_or_else(|error| panic!("{driver} 执行失败：{error}\nSQL：{sql}"))
}

/// 断言用的宽松取文本
fn cell_text(value: &editor_model::result::CellValue) -> String {
    use editor_model::result::CellValue;
    match value {
        CellValue::Null => String::new(),
        CellValue::Int(number) => number.to_string(),
        CellValue::Float(number) => number.to_string(),
        CellValue::Bool(flag) => flag.to_string(),
        CellValue::Text(text) => text.clone(),
        CellValue::Bytes(_) => "<bytes>".to_string(),
    }
}
