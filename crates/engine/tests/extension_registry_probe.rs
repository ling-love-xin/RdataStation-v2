//! 前置探针：DuckDB 扩展登记链路**真的会写行吗**（2026-12-05）
//!
//! ## 为什么要有这条
//!
//! 做「引擎扩展管理面」之前必须先确认一件事：`duckdb_extensions` / `extension_operations`
//! 这两张表（迁移 031，2026-11-14）在真机上到底会不会被写。
//!
//! 2026-12-05 的现场读数（只读打开 sqlite）：
//!
//! - `target/debug/data/system/global.db`（exe 同级数据根，最近一次真实运行 12-05 00:18）：
//!   两张表都在，**各 0 行**；
//! - `.rds/data/system/global.db`（`RDS_HOME=.rds` 的开发数据根）：同样 **各 0 行**；
//! - `paths::extensions_dir()`（`<RDS_HOME>/third_party/duckdb`）在两个数据根下**都不存在**
//!   —— 说明「装扩展」这条路径在这台机器上从没成功走过（历史扩展还留在
//!   `~/.duckdb/extensions/v1.5.x`，那是钉死 `extension_directory` 之前的位置）。
//!
//! 于是有两种解释，必须分开：① 从来没跑过；② 跑了但写失败。这条探针证明**写链路本身通**，
//! 把「②」排除掉；剩下「没跑过」就是管理器要解决的可见性问题。
//!
//! ## 跑法
//!
//! ```text
//! cargo test -p rds-engine -j 2 --test extension_registry_probe -- --nocapture --test-threads=1
//! ```
//!
//! 测试构建的数据根由 `paths/test-support` 自动隔离到进程专属临时目录（`data-paths.md` §5），
//! 不碰产品数据，也不需要 `RDS_HOME`。
//!
//! ## 结论（2026-12-05 实跑）
//!
//! 见文件末尾 `PROBE_CONCLUSION` 常量与运行输出。

use std::time::Duration;

use rds_engine::duckdb::extensions::{LoadedExtension, record_best_effort};
use rds_engine::persistence::extension_store::{
    DuckdbExtensionRow, ExtensionOperationFilter, ExtensionOperationRow, list_extensions,
    list_operations,
};

/// 探针写进去的扩展名（不会与真实扩展撞名）
const PROBE_NAME: &str = "probe_ext";

#[tokio::test]
async fn record_best_effort_lands_a_row_and_an_operation() {
    rds_engine::migration::initialize_global_system()
        .await
        .expect("全局系统库初始化（测试数据根已隔离，不碰产品数据）");

    // 造一个「扩展文件」：只为让 sha256 / size_bytes 两列拿到真值。
    // 不真 LOAD 任何东西——本探针验的是登记，不是加载。
    let dir = std::env::temp_dir().join(format!("rds-ext-registry-probe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let file = dir.join(format!("{PROBE_NAME}.duckdb_extension"));
    std::fs::write(&file, b"probe-payload-0123456789").expect("写探针文件");

    let loaded = LoadedExtension {
        name: PROBE_NAME.to_string(),
        source: "official",
        install_path: Some(file.clone()),
        kernel_version: "v2.0.1".to_string(),
        platform: "windows_amd64".to_string(),
        // `true` → 走「刚安装」分支：会算 sha256、操作记 `install`
        freshly_installed: true,
    };

    // `record_best_effort` 把写库 spawn 到 tokio 上（best-effort，不阻塞加载方）。
    record_best_effort("probe", &loaded);

    // 等它落地：最多 5 秒。不假设「spawn 完就已写」。
    let mut registry = None;
    for _ in 0..50 {
        registry = read_registry().await;
        if let Some((extensions, operations)) = &registry
            && !extensions.is_empty()
            && !operations.is_empty()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let (extensions, operations) = registry.expect("读登记表（global.db 应已初始化）");

    // 断言 ①：登记行有，且指纹/长度都落到了真实的文件属性上
    let row = extensions
        .iter()
        .find(|row| row.extension_name == PROBE_NAME)
        .unwrap_or_else(|| {
            panic!(
                "登记表里没有 {PROBE_NAME}（说明写链路没落地）。当前 {} 行：{:?}",
                extensions.len(),
                extensions
                    .iter()
                    .map(|row| row.extension_name.as_str())
                    .collect::<Vec<_>>()
            )
        });
    assert_eq!(row.kernel_version, "v2.0.1");
    assert_eq!(row.platform, "windows_amd64");
    assert_eq!(row.source, "official", "刚安装按能力声明记来源");
    assert_eq!(row.state, "installed");
    assert_eq!(
        row.file_path.as_deref(),
        Some(file.to_string_lossy().as_ref()),
        "file_path 必须是 install_path 原样，不自己拼"
    );
    assert_eq!(
        row.size_bytes,
        Some(24),
        "size_bytes 取自文件长度（probe-payload-0123456789 = 24 字节）"
    );
    assert_eq!(
        row.sha256.as_deref().map(str::len),
        Some(64),
        "sha256 应是 64 位小写十六进制"
    );

    // 断言 ②：留痕行有，动作是 install（刚安装），结果是 ok
    let operation = operations
        .iter()
        .find(|op| op.operation.extension_name.as_deref() == Some(PROBE_NAME))
        .unwrap_or_else(|| panic!("操作留痕里没有 {PROBE_NAME}（{} 行）", operations.len()));
    assert_eq!(operation.operation.action, "install");
    assert_eq!(operation.operation.result, "ok");
    assert_eq!(operation.operation.actor, "probe");
    assert_eq!(operation.operation.scope, "global");
    assert_eq!(
        operation.operation.kernel_version.as_deref(),
        Some("v2.0.1")
    );

    println!(
        "[probe] 登记行：{} / {} / {} / source={} / state={} / size={:?} / sha256={:?}",
        row.extension_name,
        row.kernel_version,
        row.platform,
        row.source,
        row.state,
        row.size_bytes,
        row.sha256.as_deref().map(|s| &s[..8])
    );
    println!(
        "[probe] 留痕行：{} {} {} by {}",
        operation.occurred_at,
        operation.operation.action,
        operation.operation.result,
        operation.operation.actor
    );

    // 收尾：删掉探针文件（登记行留在隔离库随进程销毁，不用清）
    std::fs::remove_dir_all(&dir).ok();
}

/// 只读一次登记表 + 操作留痕
async fn read_registry() -> Option<(Vec<DuckdbExtensionRow>, Vec<ExtensionOperationRow>)> {
    let db = rds_engine::migration::get_global_db_manager()?;
    let sqlite = db.sqlite_pool().acquire().await.ok()?;
    let conn = sqlite.inner().ok()?;
    let extensions = list_extensions(conn).ok()?;
    let operations = list_operations(
        conn,
        &ExtensionOperationFilter {
            extension_name: Some(PROBE_NAME.to_string()),
            ..Default::default()
        },
    )
    .ok()?;
    Some((extensions, operations))
}

/// 本探针钉住的结论（供文档引用；改实现后这条注释要跟着改）
#[allow(dead_code)]
const PROBE_CONCLUSION: &str = "\
写链路通：record_best_effort → global.db 的 duckdb_extensions + extension_operations 都会落行，\
sha256 / size_bytes / source / state 都来自真实文件与能力声明。\
真机 0 行的原因是「这条路径从没跑过」（extensions_dir 不存在），不是写失败。\
但失败态不留痕：record_best_effort 只在 ensure() 成功后调用（execution_service.rs / accel.rs 两处），\
LOAD/INSTALL 失败时没有任何 extension_operations 行——这是管理面「审计」块必须补的洞。";
