//! 示例项目的演示资产种子（刀 D2）
//!
//! 目的：示例项目「一打开就有货」，而且是**走真实归档链路**落的货，不是手工往
//! `resources/` 里抄两个文件：
//!
//! 1. 文件档：草稿箱写一份 `scratchpad/示例-区域销售汇总.md`，再经
//!    [`ArchiveService::archive`] 归档 → `resources/示例/示例-区域销售汇总.md`
//!    + `analytics_resources` 登记行（演示「文件 ← 草稿箱」这条来源）；
//!    **草稿会随归档被消费**（`service/archive.rs`：来源是 scratchpad 才删、本地文件不动），
//!    这正是产品口径——归档 = 草稿从草稿箱毕业，不是"再存一份副本"。
//! 2. 表档：项目分析库建 `main.demo_region_sales`，再经
//!    [`archive_table_at`] 冻结快照 → 表资产（演示「表 ← 分析库」这条来源）。
//!
//! 口径（用户 2026-12-07 裁决）：
//! - **只有示例项目**有这批资产；自建项目默认什么都没有（`is_sample_project` 守门）；
//! - 幂等：按资源显示名查 `analytics_resources` 存活行，已存在就跳过；
//! - 失败只 `warn!`，不阻断项目打开——演示资产缺了不该让用户进不去项目。
//!
//! 时机：`project_host::build_host` 的 `on_opened`（打开 / 切换项目都会走到），
//! 在 `refresh_after_open` 与资产面板刷新**之前**，否则面板会先取到空清单。
//! 此刻本进程还没为这个项目开联邦会话（`analysis_bases::sync` 只发布路径），
//! 项目分析库可以安全地按次开关（`ProjectDatabaseManager::open`）。

use std::path::{Path, PathBuf};

use analytics_resource::{
    AnalyticsResourceStore, ArchiveBinding, ArchiveKind, ArchiveRequest, ArchiveService,
    PayloadMode,
    table_asset::{ArchiveTableRequest, archive_table_at},
};
use engine::persistence::project_db::ProjectDatabaseManager;

/// 草稿箱里的演示文件（`pw_`/`pr_` 之外的普通草稿，走 `scratchpad/` 根本）。
const SEED_DRAFT_REL: &str = "scratchpad/示例-区域销售汇总.md";
/// 归档后的相对路径（`resources/` 下）。
const SEED_RESOURCE_REL: &str = "示例/示例-区域销售汇总.md";
/// 文件资产的显示名（幂等判据）。
const SEED_FILE_NAME: &str = "示例·区域销售汇总";
/// 表资产的显示名（幂等判据）。
const SEED_TABLE_NAME: &str = "示例·区域销售汇总表";
/// 演示表名（项目分析库 `main`）。
const SEED_TABLE: &str = "demo_region_sales";

/// 演示表：把 `data/sales.sqlite` 的 12 行订单按区域汇总（与业务库口径一致）。
///
/// 内联 `VALUES` 而不是 ATTACH 那个 SQLite：示例项目要能在**没有 sqlite 扩展**的
/// 离线环境里也建出这张表。`ORDINALITY` 不参与，行序由 `region` 固定。
const SEED_TABLE_SQL: &str = r"
CREATE OR REPLACE TABLE demo_region_sales AS
SELECT region, orders::BIGINT AS orders, amount::DECIMAL(12,2) AS amount
FROM (
    VALUES
        ('华东', 2, 1619.00),
        ('华北', 2, 1078.50),
        ('华南', 2,  770.00),
        ('西南', 2, 1030.00),
        ('北美', 2, 5550.00),
        ('欧洲', 2, 8320.00)
) AS t(region, orders, amount);
";

/// 演示文件正文：一页说明 + 同一张汇总表（Markdown，草稿箱双击就能看）。
const SEED_DRAFT_MD: &str = r#"# 区域销售汇总（示例）

这份草稿演示"**文件档**"的来源链路：**草稿箱 → 归档 → `resources/` 只读存档**。

- 原始数据：示例项目自带业务库 `data/sales.sqlite` 的 `orders` 表（12 行，2026-08）
- 汇总口径：按 `region` 分组，订单数 = `count(*)`，金额 = `sum(amount)`

| 区域 | 订单数 | 金额合计 |
| ---- | -----: | -------: |
| 华东 | 2 | 1619.00 |
| 华北 | 2 | 1078.50 |
| 华南 | 2 |  770.00 |
| 西南 | 2 | 1030.00 |
| 北美 | 2 | 5550.00 |
| 欧洲 | 2 | 8320.00 |

> 归档后的副本在 `resources/示例/示例-区域销售汇总.md`（只读、有版本）。
> **草稿箱里的这一份会被归档动作消费掉**——归档 = 毕业，不是"再存一份"；
>
> 同目录的另一条演示是"**表档**"：分析库里的 `main.demo_region_sales` 已冻结成
> 表资产「示例·区域销售汇总表」（来源 = 分析库，不是这里）。
"#;

/// 若当前项目是内置示例项目，把演示资产补齐。**幂等**，失败只告警。
///
/// 调用点唯一：`project_host::build_host` 的 `on_opened`。
pub fn seed_if_sample(project_root: Option<&Path>) {
    let Some(root) = project_root else {
        return;
    };
    if !is_sample_project(root) {
        return;
    }
    match seed(root) {
        Ok(()) => tracing::debug!("[示例种子] 演示资产已就绪（文件档 + 表档）"),
        Err(error) => tracing::warn!("[示例种子] 演示资产准备失败：{error}"),
    }
}

/// 是否内置示例项目（`<RDS_HOME>/data/示例项目`）。
///
/// 比路径而不是比显示名：用户完全可能自己建一个叫"示例项目"的项目，
/// 那种项目不该被塞演示资产。两侧都 `canonicalize` 过，避免 `D:\a\..\a` 这类写法绕过。
fn is_sample_project(root: &Path) -> bool {
    let sample: PathBuf = project::service::sample_project_dir();
    match (root.canonicalize(), sample.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        // 示例项目目录还没建（首次点「从示例项目开始」）：退化成字面比较
        _ => root == sample,
    }
}

fn seed(root: &Path) -> Result<(), String> {
    let runtime = tokio::runtime::Runtime::new().map_err(|e| format!("无法启动异步运行时: {e}"))?;
    runtime.block_on(seed_async(root))
}

async fn seed_async(root: &Path) -> Result<(), String> {
    let mut problems = Vec::new();
    // 第一段：文件档 + 建演示表，全在同一个 `ProjectDatabaseManager` 上做完，出了作用域
    // 就释放——第二段 `archive_table_at` 会**自己再开**一个（它不带外部连接入参），
    // 手上一旦留着写连接，那次打开就会报"文件已被占用"。
    let mut need_table_archive = false;
    {
        let manager = ProjectDatabaseManager::open(root, 4)
            .await
            .map_err(|e| format!("打开项目库失败: {e}"))?;
        let store = AnalyticsResourceStore::new(manager.sqlite_pool());
        if let Err(error) = seed_file_asset(root, &store).await {
            problems.push(error);
        }
        match alive_by_name(&store, SEED_TABLE_NAME).await {
            Ok(rows) => {
                if rows.is_empty() {
                    // 建表失败就不去归档（归档一个不存在的表只会再报一次）
                    if let Err(error) = create_demo_table(&manager).await {
                        problems.push(error);
                    } else {
                        need_table_archive = true;
                    }
                }
            }
            Err(error) => problems.push(error),
        }
    }
    if need_table_archive
        && let Err(error) = archive_table_at(
            root,
            &ArchiveTableRequest {
                name: SEED_TABLE_NAME.to_string(),
                source_schema: "main".to_string(),
                source_table: SEED_TABLE.to_string(),
                asset_id: None,
                consume_source: false,
            },
        )
        .await
        .map_err(|e| format!("归档示例表失败: {e}"))
    {
        problems.push(error);
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("；"))
    }
}

/// 文件档：草稿箱工作副本 → `resources/` 只读存档（`Copy` 粒度）。
async fn seed_file_asset(root: &Path, store: &AnalyticsResourceStore) -> Result<(), String> {
    if !alive_by_name(store, SEED_FILE_NAME).await?.is_empty() {
        return Ok(());
    }
    let draft = root.join(SEED_DRAFT_REL);
    if !draft.is_file() {
        if let Some(parent) = draft.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建草稿箱目录失败: {e}"))?;
        }
        std::fs::write(&draft, SEED_DRAFT_MD).map_err(|e| format!("写入示例草稿失败: {e}"))?;
    }
    let service = ArchiveService::new(root.to_path_buf(), store.clone());
    service
        .archive(ArchiveRequest {
            source_path: draft,
            rel_path: SEED_RESOURCE_REL.to_string(),
            name: SEED_FILE_NAME.to_string(),
            alias: None,
            kind: ArchiveKind::File,
            payload_mode: PayloadMode::Copy,
            analysis: None,
            binding: ArchiveBinding {
                promoted_from: Some(SEED_DRAFT_REL.to_string()),
                source_connection_id: None,
                source_table: None,
            },
            tags: vec!["示例".to_string()],
            group_id: None,
            existing_resource_id: None,
        })
        .await
        .map_err(|e| format!("归档示例文件失败: {e}"))?;
    Ok(())
}

/// 表档第一步：在项目分析库建演示表。
///
/// `consume_source = false`（下一步归档时给）：示例**保留源表**——用户切到 SQL 还能
/// `select * from analytics.main.demo_region_sales`，资产里同时有一份冻结快照。
/// 正常归档默认消费源表，那是给"一次性结果表"的口径，跟"演示数据常驻"不是一回事。
async fn create_demo_table(manager: &ProjectDatabaseManager) -> Result<(), String> {
    let duckdb = manager
        .duckdb_conn()
        .ok_or_else(|| "项目库读模式打开（无写连接），跳过示例表档".to_string())?;
    let handle = duckdb
        .acquire()
        .await
        .map_err(|e| format!("取项目写连接失败: {e}"))?;
    let mut slot = handle.lock().await;
    let conn = slot
        .as_mut()
        .ok_or_else(|| "项目写连接已关闭".to_string())?;
    conn.execute_batch(SEED_TABLE_SQL)
        .map_err(|e| format!("创建示例分析表失败: {e}"))
}

async fn alive_by_name(
    store: &AnalyticsResourceStore,
    name: &str,
) -> Result<Vec<analytics_resource::AnalyticsResource>, String> {
    store
        .alive_by_name(name)
        .await
        .map_err(|e| format!("查询既有资产「{name}」失败: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 自建项目（不在 `<RDS_HOME>/data/示例项目`）不该被塞演示资产。
    #[test]
    fn a_self_made_project_is_not_seeded() {
        let dir = std::env::temp_dir().join(format!("rds_seed_probe_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        assert!(!is_sample_project(&dir));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 演示表 SQL 是建表语句，不是查询；名字与常量对得上，六个区域齐全。
    #[test]
    fn seed_table_sql_creates_the_declared_table() {
        assert!(SEED_TABLE_SQL.contains("CREATE OR REPLACE TABLE demo_region_sales"));
        for region in ["华东", "华北", "华南", "西南", "北美", "欧洲"] {
            assert!(
                SEED_TABLE_SQL.contains(&format!("'{region}'")),
                "演示表缺区域 {region}"
            );
        }
    }

    /// 草稿箱与 `resources/` 两条路径都在项目根下，且不在同一个目录里
    /// （同目录会被草稿箱扫成"未归档的 draft 副本"，看着像重了一份）。
    #[test]
    fn draft_and_archive_paths_are_distinct() {
        assert!(SEED_DRAFT_REL.starts_with("scratchpad/"));
        assert!(SEED_RESOURCE_REL.starts_with("示例/"));
        assert_ne!(SEED_DRAFT_REL, SEED_RESOURCE_REL);
    }

    /// 端到端：示例项目跑一次种子 → 文件档与表档都真实落地；第二次跑不重复。
    ///
    /// 这里走的是**真项目**（`project::service::create` + 真 DuckDB + 真 SQLite 登记），
    /// 不是 mock：D2 的价值就在于"面板里真能看到货"，只测函数返回 `Ok` 说明不了什么。
    #[test]
    fn the_sample_project_gets_both_assets_and_stays_idempotent() {
        // 先把数据根钉到进程专属临时目录：开发机上常带 `RDS_HOME`（指真实数据根），
        // 不钉就会往真实 `<RDS_HOME>/data/示例项目` 上写——那是用户的项目，测试不能碰。
        let temp = std::env::temp_dir().join(format!("rds_seed_e2e_{}", std::process::id()));
        std::fs::remove_dir_all(&temp).ok();
        let _ = paths::pin_root(&temp);
        // `project::service::create` 走全局系统库（项目名册），测试进程里要先初始化一次。
        if engine::migration::get_global_db_manager().is_none() {
            let runtime = tokio::runtime::Runtime::new().expect("建运行时");
            runtime
                .block_on(engine::migration::initialize_global_system())
                .expect("初始化全局系统库");
        }
        let root = paths::data_dir().join("示例项目");
        std::fs::remove_dir_all(&root).ok();
        project::service::create(project::service::CreateProjectInput::new(
            "示例项目",
            root.clone(),
        ))
        .expect("创建示例项目");
        assert!(is_sample_project(&root), "判定不出内置示例项目");

        seed(&root).expect("首次种子应成功");

        // 文件档：`resources/` 里是归档副本；草稿箱那份**已被归档消费**（产品口径）
        assert!(
            !root.join(SEED_DRAFT_REL).is_file(),
            "草稿箱里的示例草稿归档后应被消费"
        );
        assert!(
            root.join("resources").join(SEED_RESOURCE_REL).is_file(),
            "resources/ 没落归档副本"
        );

        // 表档：登记行里带归档时采集的规模（6 行 × 3 列 = 区域 / 订单数 / 金额）。
        // 不另开 DuckDB 去 `select count(*)`：项目分析库在本进程里被 manager 句柄占着，
        // 第二次打开必然 `另一个程序正在使用此文件`；登记行记的规模就是归档那一刻的事实。
        assert_eq!(
            asset_shape(&root, SEED_TABLE_NAME),
            (6, 3),
            "表档的规模登记不对（应为 6 行 × 3 列）"
        );

        // 两档都在 `analytics_resources` 里登记成资产
        assert_eq!(alive_asset_count(&root, SEED_FILE_NAME), 1, "文件档未登记");
        assert_eq!(alive_asset_count(&root, SEED_TABLE_NAME), 1, "表档未登记");

        // 幂等：再跑一遍不新增资产、不报错
        seed(&root).expect("重复种子应成功");
        assert_eq!(
            alive_asset_count(&root, SEED_FILE_NAME),
            1,
            "文件档被重复登记"
        );
        assert_eq!(
            alive_asset_count(&root, SEED_TABLE_NAME),
            1,
            "表档被重复登记"
        );
    }

    /// 直接读 `project.db` 数资产存活行（不走 store，避免用被测代码给被测代码作证）。
    fn alive_asset_count(root: &Path, name: &str) -> i64 {
        let db = root
            .join(paths::project::META_DIR_NAME)
            .join(paths::project::PROJECT_DB_FILE);
        let conn = rusqlite::Connection::open(&db).expect("打开项目库");
        conn.query_row(
            "SELECT count(*) FROM analytics_resources WHERE name = ?1 AND deleted_at IS NULL",
            [name],
            |row| row.get(0),
        )
        .expect("查询资产登记行")
    }

    /// 登记行上记的（行数，列数）。
    fn asset_shape(root: &Path, name: &str) -> (i64, i64) {
        let db = root
            .join(paths::project::META_DIR_NAME)
            .join(paths::project::PROJECT_DB_FILE);
        let conn = rusqlite::Connection::open(&db).expect("打开项目库");
        conn.query_row(
            "SELECT coalesce(row_count, -1), coalesce(column_count, -1) \
             FROM analytics_resources WHERE name = ?1 AND deleted_at IS NULL",
            [name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("查询资产规模")
    }
}
