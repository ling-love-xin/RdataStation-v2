//! A7：族回退必须是**可见事实**，不能只躺在日志里。
//!
//! 用的是**历史 id** `postgres`（连接记录与 SQL 历史里 PG 记的就是它，
//! 见 `store::persistence::global_db` / `history_store` 的 `db_type`），而官方实现注册
//! 的族是 `postgresql`。内核只注册 `postgres_native`，所以这条连接一定走回退：
//! 请求 id 与实际实现不是同一个。
//!
//! 旧实现有两个问题，本用例一起钉住：
//! 1. 回退只写 `tracing::warn!` —— 日志里有、界面上没有，用户看到的是 `postgres`，
//!    以为跑的就是那套实现；
//! 2. `postgres` 与 `postgresql` 不同名，且当时没有归一 —— PG 的回退**从不生效**，
//!    明明内置实现可用，用户却被要求去装插件。
//!
//! 断言三件事：
//! 1. 历史 id 能回退并建连成功（`DriverNotFound` 不再出现）；
//! 2. `driver_id` 保留请求值（用户意图，表单回显要用）；
//! 3. `actual_driver_id` 点名真正命中的实现（运行时事实，诊断要看）。

// 集成测试是**独立 crate**：本包库目标名是 `rds_engine`（包名 `rds-engine`）。
// 其它 crate 里的 `engine::` 是它们 Cargo.toml 的依赖别名，在本测试里不成立。
use rds_engine::connection_manager::ConnectionManager;
use rds_engine::{AutoDriverRegistrar, DriverConnectionConfig};

#[test]
fn family_fallback_is_visible_in_connection_info() {
    let Some(url) = std::env::var("RDS_TEST_PG_URL").ok() else {
        eprintln!("跳过：未设置 RDS_TEST_PG_URL（真机 PG 门控）");
        return;
    };

    // 驱动注册必须在 runtime 外完成（与 transaction_affinity.rs 探针同构）
    AutoDriverRegistrar::register_builtin_drivers();

    let rt = tokio::runtime::Runtime::new().expect("runtime");
    rt.block_on(async {
        let manager = ConnectionManager::new();
        let config = DriverConnectionConfig::new("postgres")
            .with_url_override(url)
            .with_name("a7-fallback-probe");

        let (conn_id, _db) = manager
            .create_connection_with_registry(config)
            .await
            .expect("历史 id 'postgres' 应回退到内置实现并建连成功");

        let info = manager
            .get_connection_info(&conn_id)
            .await
            .expect("连接信息应当存在");

        assert_eq!(
            info.driver_id.as_deref(),
            Some("postgres"),
            "意图字段必须保留请求值（连接记录里写的是什么）"
        );
        assert_eq!(
            info.actual_driver_id.as_deref(),
            Some("postgres_native"),
            "事实字段必须点名真正在跑的实现"
        );
        assert_ne!(
            info.driver_id, info.actual_driver_id,
            "本用例的前提就是发生了回退：两个 id 不同才对"
        );

        manager.remove_connection(&conn_id).await;
    });
}
