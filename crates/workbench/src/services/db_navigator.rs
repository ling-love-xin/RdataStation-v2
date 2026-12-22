//! Round 25：M4 数据库导航——DuckDB 库元数据树（表 → 列）。
//!
//! 用 engine 原生 DuckDB 驱动（`DuckDbDatabase`）按**文件路径**读取一个 DuckDB 库，
//! 返回 表 → 列 两级导航结构。
//!
//! 2026-12-22 起**编辑器面板不再消费它**：面板的「数据库导航（分析库）」改读当前
//! **项目**分析库的 `main` + `rds_archive` 表清单（`ProjectDatabaseManager::list_analysis_tables`，
//! 走运行实例会话，不开第二条连接）。本模块保留为**参数化探针**（驱动能力 `tree` 的
//! 验收凭据，见 `driver/src/capability.rs`），也供任何需要"读某个 DuckDB 文件表→列"的
//! 调用方复用；不再绑定任何固定库路径。
//!
//! 只读目标文件的 `main` schema：`rds_archive` / `mock` / 场景 schema 不在这份树里
//! （项目库已有多个 schema，真正要按 schema 分层请走数据对象面板的 `analytics` 节点）。
//! 注意：目标文件正被进程内实例打开时，这里再开第二条连接会被 Windows 拒（单写者），
//! 调用方不要拿运行中的项目分析库路径来喂它。

use std::path::Path;

use engine::Database;
use engine::driver::native::duckdb::DuckDbDatabase;

/// 导航列（列名 + 类型 + 键/空标记）
#[derive(Debug, Clone)]
pub struct NavColumn {
    pub name: String,
    pub data_type: String,
    pub is_primary_key: bool,
    pub is_nullable: bool,
}

/// 导航表（表名 + 列清单）
#[derive(Debug, Clone)]
pub struct NavTable {
    pub name: String,
    pub columns: Vec<NavColumn>,
}

/// 打开 DuckDB 分析库，返回表 → 列导航树。
///
/// 打开失败 / 读取失败均返回中文错误提示；空库返回空 Vec（调用方显示空态）。
pub fn load_navigator_tree(duckdb_path: &Path) -> Result<Vec<NavTable>, String> {
    let path_str = duckdb_path.to_string_lossy();
    let db = DuckDbDatabase::new(&path_str).map_err(|e| format!("打开分析库失败: {e}"))?;

    let runtime = tokio::runtime::Runtime::new().map_err(|e| format!("无法启动异步运行时: {e}"))?;
    runtime.block_on(async {
        // catalog 传空串：驱动的 catalog 谓词是
        // `table_catalog = COALESCE(NULLIF(?, ''), current_database())`，
        // 空串落回 `current_database()`。文件库的 catalog 名是**文件主干**
        // （`analytics.duckdb` → `analytics`），写死 `main` 会把条件钉在一个
        // 不存在的 catalog 上 → 表清单恒为空（0.2.19 一文件一库改造后实测）。
        let tables = db
            .list_tables("", Some("main"))
            .await
            .map_err(|e| format!("读取表清单失败: {e}"))?;

        let mut out = Vec::new();
        for t in tables {
            let cols = db
                .list_columns("", Some("main"), &t.name)
                .await
                .map_err(|e| format!("读取表「{}」列失败: {e}", t.name))?;
            out.push(NavTable {
                name: t.name,
                columns: cols
                    .into_iter()
                    .map(|c| NavColumn {
                        name: c.name,
                        data_type: c.data_type,
                        is_primary_key: c.is_primary_key,
                        is_nullable: c.nullable,
                    })
                    .collect(),
            });
        }
        Ok(out)
    })
}
