//! 留痕**读取端**的端到端探针（2026-12-19）
//!
//! 单测只能验纯函数（动作文案、时间压缩、行形状）；这条探针验的是另外三件只有真库能答的事：
//!
//! 1. `recent_activity` 连的是**全局库**（`global.db` 的 `extension_operations`），不是内存表；
//! 2. 按名字筛时**别名要归一**（老登记行写过 `mysql`，查 `mysql_scanner` 也得看得见）；
//! 3. `record_policy_change` 走 `acquire_sync`，在没有 tokio 上下文的后台线程里也能落库。
//!
//! ## 为什么是 `#[test]` 而不是 `#[tokio::test]`
//!
//! 库层有一条明确的守卫：「同步存储调用不许出现在 tokio 运行时上下文里」
//! （`sync storage call inside a tokio runtime`）。`recent_activity` / `record_policy_change`
//! 与 `inventory()` 同一形状，调用方是 gpui 的 background executor（不是 tokio）。
//! 所以这里用普通 `#[test]`：`block_on` 只用来跑初始化，落库读库都在运行时上下文之外。
//!
//! 跑法：
//!
//! ```text
//! cargo test -p rds-engine --test extension_activity_read -- --nocapture
//! ```
//!
//! 测试构建的数据根由 `paths/test-support` 隔离到进程专属临时目录，不碰产品数据。

use rds_engine::duckdb::extensions::{recent_activity, record_policy_change};
use rds_engine::persistence::extension_store::{
    DuckdbExtensionRow, ExtensionOperation, list_extensions, record_operation, upsert_extension,
};

/// 在全局库上跑一段同步闭包
///
/// 用宏而不是函数：engine 不直接依赖 rusqlite（连接类型只经 `rds-store` 流转），
/// 函数签名写不出那个参数类型。短命 runtime 已在测试开头初始化，这里是上下文之外。
macro_rules! with_global {
    (|$conn:ident| $body:block) => {{
        let manager = rds_engine::migration::get_global_db_manager().expect("全局库管理器");
        let pool = manager.sqlite_pool();
        let conn = pool.acquire_sync().expect("同步连接");
        let $conn = conn.inner().expect("rusqlite 连接");
        $body
    }};
}

#[test]
fn recent_activity_reads_back_policy_change_and_alias_rows() {
    // 运行时只为初始化活着；落库/读库都在它之外（见文件头「为什么是 #[test]」）
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    runtime
        .block_on(async { rds_engine::migration::initialize_global_system().await })
        .expect("全局系统库初始化（测试数据根已隔离，不碰产品数据）");

    let project = std::env::temp_dir().join(format!("rds-ext-activity-{}", std::process::id()));

    // ① 策略改写：必须留下一条 `policy_on`，且 reason 指向策略文件
    record_policy_change(&project, "mysql_scanner", true);

    // ② 一条**用的是别名**的历史行（2026-12-19 之前的登记行就是这个形状）
    let alias = ExtensionOperation::ok("ui", "remove").extension("mysql");
    {
        let manager = rds_engine::migration::get_global_db_manager().expect("全局库管理器");
        let pool = manager.sqlite_pool();
        let conn = pool.acquire_sync().expect("同步连接");
        let conn_ref = conn.inner().expect("rusqlite 连接");
        record_operation(conn_ref, &alias).expect("写一条别名形态的留痕");
    }

    let rows = recent_activity("mysql_scanner", 10).expect("读留痕");

    assert!(
        rows.iter()
            .any(|row| row.action == "policy_on" && row.result == "ok"),
        "策略改写必须能被读回：{rows:?}"
    );
    assert!(
        rows.iter().any(|row| row.action == "remove"),
        "别名行（mysql）在查真名（mysql_scanner）时必须一并读回：{rows:?}"
    );
    let policy = rows
        .iter()
        .find(|row| row.action == "policy_on")
        .expect("policy_on 行");
    assert!(
        policy
            .reason
            .as_deref()
            .unwrap_or_default()
            .ends_with("engine_extensions.policy"),
        "policy 行要指出改的是哪份策略文件：{:?}",
        policy.reason
    );

    // ③ 不存在的扩展：空列表，而不是报错（"没有留痕"与"读失败"必须能区分）
    let none = recent_activity("definitely_not_an_extension", 10).expect("读不存在的扩展不该报错");
    assert!(none.is_empty(), "不该串到别的扩展的留痕上：{none:?}");

    // ④ 「窗口里点安装」的真实形状：没有 tokio 上下文 → `record_best_effort` 走同步降级，
    //    动作行照样必须落库（否则用户点了安装，留痕里一片空白）
    let file = std::env::temp_dir().join(format!(
        "rds-ext-sync-{}.duckdb_extension",
        std::process::id()
    ));
    std::fs::write(&file, b"probe").expect("写探针文件");
    let loaded = rds_engine::duckdb::extensions::LoadedExtension {
        name: "probe_sync_ext".to_string(),
        source: "official",
        install_path: Some(file),
        kernel_version: "v2.0.1".to_string(),
        platform: "windows_amd64".to_string(),
        freshly_installed: true,
    };
    rds_engine::duckdb::extensions::record_best_effort("ui", &loaded);
    let installed = recent_activity("probe_sync_ext", 5).expect("读安装留痕");
    assert!(
        installed
            .iter()
            .any(|row| row.action == "install" && row.result == "ok"),
        "无 tokio 上下文的安装必须留下 install 行：{installed:?}"
    );

    // ⑤ 处置**失败**也要留一行：拒绝（「拒绝删除非扩展文件」）与做不成（清单里没有了）
    //    都是用户回头会问的事；只记成功会让留痕看起来永远顺利
    let refused = rds_engine::duckdb::extensions::reconcile_extension(
        rds_engine::duckdb::extensions::ReconcileAction::Discard,
        "definitely_not_installed_ext",
    );
    assert!(refused.is_err(), "处置一个不存在的东西必须失败");
    let failed = recent_activity("definitely_not_installed_ext", 5).expect("读失败留痕");
    assert!(
        failed
            .iter()
            .any(|row| row.action == "remove" && row.result == "fail"),
        "失败的处置必须留下 fail 行：{failed:?}"
    );

    // ⑥ 校验失败同样要留一行（窗口的「校验」按钮就走这条：清单里没有 → 直接拒）
    assert!(
        rds_engine::duckdb::extensions::verify("definitely_not_installed_ext").is_err(),
        "校验一个不存在的东西必须失败"
    );
    let verify_rows = recent_activity("definitely_not_installed_ext", 10).expect("读校验留痕");
    assert!(
        verify_rows
            .iter()
            .any(|row| row.action == "verify" && row.result == "fail"),
        "失败的校验必须留下 verify+fail 行：{verify_rows:?}"
    );

    // ⑦ 注销登记：登记在册、文件已不在磁盘的条目必须能删掉那一行，并留下 forget 行——
    //    这是「非能力项 + 文件被删」那一行的唯一出口（不能装 / 不能校验 / 不能移出 / 不能认领）
    with_global!(|conn| {
        upsert_extension(
            conn,
            &DuckdbExtensionRow::installed("ghost_probe", "v2.0.1", "windows_amd64", "official")
                .with_path("C:/definitely/not/here/ghost_probe.duckdb_extension"),
        )
        .expect("造一条指向已删文件的登记");
        // 陪跑行：注销 ghost 不能把它带走
        upsert_extension(
            conn,
            &DuckdbExtensionRow::installed(
                "bystander_probe",
                "v2.0.1",
                "windows_amd64",
                "official",
            ),
        )
        .expect("造一条陪跑登记");
    });
    let outcome = rds_engine::duckdb::extensions::reconcile_extension(
        rds_engine::duckdb::extensions::ReconcileAction::Forget,
        "ghost_probe",
    )
    .expect("注销一条「文件已经不在」的登记");
    assert!(
        outcome.message.contains("已注销"),
        "结果文案要说明注销了什么：{}",
        outcome.message
    );

    let names: Vec<String> = with_global!(|conn| {
        list_extensions(conn)
            .expect("列登记")
            .into_iter()
            .map(|row| row.extension_name)
            .collect()
    });
    assert!(
        !names.iter().any(|name| name == "ghost_probe"),
        "注销后不应再有登记行：{names:?}"
    );
    assert!(
        names.iter().any(|name| name == "bystander_probe"),
        "注销一个名字不能带走别的登记：{names:?}"
    );

    let forget_rows = recent_activity("ghost_probe", 5).expect("读注销留痕");
    assert!(
        forget_rows
            .iter()
            .any(|row| row.action == "forget" && row.result == "ok"),
        "注销登记本身必须留一行 forget：{forget_rows:?}"
    );
    assert!(
        forget_rows.iter().any(|row| row
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("磁盘未改动")),
        "reason 要写清「只删登记、没碰磁盘」：{forget_rows:?}"
    );
}
