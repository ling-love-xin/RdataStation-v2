//! C4a 回归：**隧道把拨号地址改写成 127.0.0.1 之后，`verify-full` 仍须认证书上的名字**。
//!
//! 本仓 PG 走 `postgres-native-tls`，而该 crate 的 `MakeTlsConnector::make_tls_connect`
//! 直接把 tokio-postgres 传进来的 domain 当 SNI / 校验域名 —— 那个 domain 来自**连接串 host**。
//! 隧道起来后连接串 host 变成 `127.0.0.1`，证书却是 `db.prod.example.com` 的，
//! 于是"隧道 + verify-full"在 C4a 之前必然失败。
//!
//! 这里用真机 PG 验两件事（不依赖 SSH：把 host 直接用 127.0.0.1 就是隧道改写后的形态）：
//! 1. 带 `server_name` 覆盖 → 握手成功、能查询；
//! 2. 不带覆盖（旧行为）→ 主机名校验失败。
//!
//! 需要三件环境：`RDS_TEST_PG_TLS_URL`（`…?sslmode=require`）、
//! `RDS_TEST_PG_TLS_CA`（签发服务端证书的 CA，PEM）、`RDS_TEST_PG_TLS_NAME`（证书 SAN）。
//! 任一缺失则跳过（不制造假红）。

use rds_driver::native::postgres_native::PostgresNativeDatabase;
use rds_driver::traits::Database;

struct Env {
    url: String,
    ca_path: String,
    server_name: String,
}

fn env() -> Option<Env> {
    let url = std::env::var("RDS_TEST_PG_TLS_URL").ok()?;
    let ca_path = std::env::var("RDS_TEST_PG_TLS_CA").ok()?;
    let server_name = std::env::var("RDS_TEST_PG_TLS_NAME").ok()?;
    Some(Env {
        url,
        ca_path,
        server_name,
    })
}

fn verify_full_request(ca_path: &str) -> connection::config::TlsRequest {
    use connection::config::{SslConfig, TlsRequest};
    use connection::url_params::SslMode;

    TlsRequest::new(
        SslMode::VerifyFull,
        SslConfig {
            verify_server_cert: true,
            ca_cert_path: Some(ca_path.to_string()),
            ..Default::default()
        },
    )
}

#[tokio::test]
async fn server_name_override_makes_verify_full_succeed_behind_a_rewritten_dial_host() {
    let Some(env) = env() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_TLS_URL / _CA / _NAME");
        return;
    };
    let req = verify_full_request(&env.ca_path);

    let db = PostgresNativeDatabase::new_with_tls_server_name(
        &env.url,
        Some(&req),
        Some(&env.server_name),
    )
    .await
    .unwrap_or_else(|e| {
        panic!(
            "带 server_name 覆盖时 verify-full 必须成功（拨号 host={}，证书名={}）：{e}",
            env.url, env.server_name
        )
    });

    // 不只是"连上了"：确认连接真的可用（协议状态正常）
    let rows = db
        .query("SELECT 1")
        .await
        .expect("TLS 连接建立后查询必须可用")
        .to_rows();
    assert_eq!(rows.len(), 1, "SELECT 1 应有一行");
}

#[tokio::test]
async fn without_override_verify_full_rejects_the_rewritten_dial_host() {
    let Some(env) = env() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_TLS_URL / _CA / _NAME");
        return;
    };
    let req = verify_full_request(&env.ca_path);

    // 旧行为：证书名 = 连接串 host（127.0.0.1），而证书是 db.prod.example.com 的 → 必须被拒。
    // 这条失败是**证据**：证明上面那条测试的成功确实来自 server_name 覆盖，而不是校验没生效。
    let result =
        PostgresNativeDatabase::new_with_tls_server_name(&env.url, Some(&req), None).await;
    match result {
        Ok(_) => panic!(
            "不带 server_name 时 verify-full 竟连上了 —— 说明主机名校验没生效，\
             C4a 的覆盖也就无法证明（URL={}）",
            env.url
        ),
        Err(e) => eprintln!("预期内的拒绝：{e}"),
    }
}

/// C4b 回归：**入口注入的 SSL 词汇必须与最终实现一致**。
///
/// 入口拿到的是族 id（`postgres`），真正建连的是内置 `postgres_native`
/// （tokio-postgres，只认 `sslmode=disable|prefer|require`）。若把族 id 直接交给
/// `append_ssl_params`，它会按 sqlx 口径写 `verify-ca` —— 真机报 `invalid connection string`，
/// 连 TLS 握手都到不了。本测试把"解析 → 注入 → 建连"三步串起来，同时固化两种口径的差异。
#[tokio::test]
async fn injected_ssl_vocabulary_matches_the_implementation_that_actually_connects() {
    let Some(env) = env() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_TLS_URL / _CA / _NAME");
        return;
    };
    let req = verify_full_request(&env.ca_path);
    // 用干净的 URL（不带既有 query），模拟入口注入前的形态
    let bare_url = env
        .url
        .split('?')
        .next()
        .expect("URL 至少有个 scheme")
        .to_string();

    rds_driver::AutoDriverRegistrar::register_builtin_drivers();
    let (report, _) = rds_driver::DriverRegistry::resolve_with_report("postgres")
        .expect("内置 PG 实现应当接得住族 id");
    assert_eq!(report.resolved, "postgres_native", "族回退结论变了要先改这条测试");

    // 1) 用**族 id**注入：sqlx 词汇（verify-full）—— tokio-postgres 读到即拒绝。
    let with_family_vocabulary = connection::url_params::append_ssl_params(
        &bare_url,
        "postgres",
        req.mode,
        &req.ssl,
    )
    .expect("族 id 注入");
    assert!(
        with_family_vocabulary.contains("sslmode=verify-full"),
        "族 id 应当（错误地）落到 sqlx 词汇上：{with_family_vocabulary}"
    );
    let rejected = PostgresNativeDatabase::new_with_tls_server_name(
        &with_family_vocabulary,
        Some(&req),
        Some(&env.server_name),
    )
    .await;
    assert!(
        rejected.is_err(),
        "族 id 词汇必须连不上（这正是 C4b 要修的缺陷，若连上了说明口径已统一）：\
         {with_family_vocabulary}"
    );

    // 2) 用**实际实现 id**注入：tokio-postgres 词汇（require）—— 能连上。
    let with_impl_vocabulary = connection::url_params::append_ssl_params(
        &bare_url,
        &report.resolved,
        req.mode,
        &req.ssl,
    )
    .expect("实现 id 注入");
    assert!(
        with_impl_vocabulary.contains("sslmode=require"),
        "verify 档在 native 口径上只能退到 require：{with_impl_vocabulary}"
    );

    let db = PostgresNativeDatabase::new_with_tls_server_name(
        &with_impl_vocabulary,
        Some(&req),
        Some(&env.server_name),
    )
    .await
    .unwrap_or_else(|e| {
        panic!("实现 id 词汇注入后必须能连上（{with_impl_vocabulary}）：{e}")
    });
    let rows = db.query("SELECT 1").await.expect("查询可用").to_rows();
    assert_eq!(rows.len(), 1);
}
