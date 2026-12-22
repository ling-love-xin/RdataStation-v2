//! 项目分析库（`{项目}/.RSmeta/analytics.duckdb`）的路径口径。
//!
//! 只回答「库在哪」，不碰里面的表：清单读 `duckdb_tables()`（数据对象面板 / 设置·表
//! 都由记录驱动），删表走表层登记（删记录 = `DROP`），写表走
//! [`crate::duckdb::temp_table::promote::write_shared_temp_to_project`]。
//!
//! 这里**不再**提供「按前缀列/删持久表」的入口（2026-12-23 退役）：表层给的表名就是
//! 用户输入的名字，没有前缀可依，前缀守卫会从「保护别人的表」变成「漏掉自己刚建的表」。

use std::path::{Path, PathBuf};

/// 项目分析库路径：`<项目>/.RSmeta/analytics.duckdb`（与资产库侧同一口径）。
pub fn project_analysis_db_path(project_root: &Path) -> PathBuf {
    paths::ProjectPaths::new(project_root).analytics_db()
}

#[cfg(test)]
mod tests {
    use super::project_analysis_db_path;

    #[test]
    fn analysis_db_lives_under_the_project_meta_dir() {
        let root = std::path::Path::new("proj");
        let path = project_analysis_db_path(root);
        assert!(path.ends_with("analytics.duckdb"), "{path:?}");
        assert!(path.to_string_lossy().contains(".RSmeta"), "{path:?}");
    }
}
