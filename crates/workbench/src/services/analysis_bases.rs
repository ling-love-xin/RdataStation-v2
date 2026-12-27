//! 分析底座接线：把「项目分析库」发布给联邦会话。
//!
//! 项目底座（`analytics`）在**根连接**上就是项目库文件本身（刀 4 之后不再 `ATTACH`），
//! 所以「源库 SQL 切联邦」时 `analytics` 里的 `res_*` 本来就可见——用户不用先手动
//! 载入，SQL 也不用改写。铁律第 4 条：底座**不允许卸载**（不是会话级加源）。
//!
//! 2026-12-10：全局分析库（`rds_global`）底座退役。全局表资产改由 CAS 里的 parquet
//! 承载，不再有第二个文件底座可挂。
//!
//! 分工：路径解析是宿主的事（项目 `.RSmeta`），引擎只管挂。
//! 调用时机：打开 / 关闭项目、切项目（会话指纹含底座，变化即重建会话）。

use std::path::Path;

use engine::duckdb::federation::session::{BaseMount, PROJECT_BASE_ALIAS};

/// 按项目根发布底座清单（`None` = 没有打开的项目，清单为空）。
///
/// 这一步**只发布路径**，不碰文件：打开项目时不会平白多出一个空的
/// `.RSmeta/analytics.duckdb`。刀 4（2026-12-10）之后根连接本身就是这份项目库文件，
/// 所以"建文件"发生在**第一次真正要用分析引擎**的时候（`duckdb_root::ensure` 按需
/// `Connection::open` 建库），关项目时由宿主的 `rebuild_analysis_engine()` 放掉句柄。
pub fn sync(project_root: Option<&Path>) {
    let mut bases = Vec::new();
    if let Some(root) = project_root {
        bases.push(BaseMount {
            alias: PROJECT_BASE_ALIAS.to_string(),
            path: engine::analysis::persistent::project_analysis_db_path(root)
                .to_string_lossy()
                .into_owned(),
        });
    }
    engine::duckdb::federation::session::set_bases(bases);
}
