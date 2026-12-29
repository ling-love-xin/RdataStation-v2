// 责任: 「解释查询」的服务入口——按连接取**结构化**计划（DuckDB）或明说做不到（其余方言）。
//
// 为什么不用 `SqlService::query("EXPLAIN ...")`：
//   1. `EXPLAIN (FORMAT JSON)` / `SET explain_output='all'` / 剖析开关都是**连接级**语法：
//      取数通道会把语句包一层（限流 / 落表 / 分页），`SET` 与后面的 `EXPLAIN` 不保证同一条会话；
//   2. 结果集是 `QueryResult`（列 / 行 / 截断），计划需要两列原文原样取回，不能被取数策略改写；
//   3. 三层计划要一次 `EXPLAIN` 回三行、剖析要读文件——这些都不是"查询"的语义。
//
// 边界：本服务只对 DuckDB 生效（`Database::as_duckdb` 有实现）。其余方言由 UI 侧走
// sqlglot 的**静态计划（本地推导）**，不在这里假装能做。

use rds_sql::explain::{PlanSet, ProfileRun};
use shared::error::{CommonError, CoreError};

use crate::connection_manager::{ConnId, get_connection_manager};
use crate::driver::traits::DynDatabase;

/// 解释查询 / 执行计划的结构化入口
pub struct ExplainService;

impl ExplainService {
    /// 三层计划（物理 / 优化后 / 优化前 + 每层引擎原文）
    ///
    /// `conn_id = None` 时跟随活动连接（与编辑器「文档跟连接」同一口径）。
    pub async fn plan(conn_id: Option<String>, sql: &str) -> Result<PlanSet, CoreError> {
        let db = Self::database(conn_id).await?;
        Self::with_duckdb(&db, |conn| {
            crate::duckdb::ExplainAnalyzer::plan_set(conn, sql)
        })
    }

    /// 「实」档：剖析（全局指标 + 带运行期事实的树 + 文件原文）
    ///
    /// 会**真执行**这条语句：调用方必须自己确认它是只读语句（写语句的剖析会改动数据）。
    pub async fn profile(conn_id: Option<String>, sql: &str) -> Result<ProfileRun, CoreError> {
        let db = Self::database(conn_id).await?;
        Self::with_duckdb(&db, |conn| {
            crate::duckdb::ExplainAnalyzer::profile_query(conn, sql)
        })
    }

    /// `EXPLAIN (SQL)`：优化后的等价语句（内部名，不可执行）
    pub async fn optimized_sql(conn_id: Option<String>, sql: &str) -> Result<String, CoreError> {
        let db = Self::database(conn_id).await?;
        Self::with_duckdb(&db, |conn| {
            crate::duckdb::ExplainAnalyzer::optimized_sql(conn, sql)
        })
    }

    /// 这个连接能不能出真实计划（UI 用它决定「真实 / 静态」徽标，而不是靠方言猜）
    pub async fn supports_real_plan(conn_id: Option<String>) -> bool {
        match Self::database(conn_id).await {
            Ok(db) => db.as_duckdb().is_some(),
            Err(_) => false,
        }
    }

    async fn database(conn_id: Option<String>) -> Result<DynDatabase, CoreError> {
        let manager = get_connection_manager();
        let id: ConnId = match conn_id {
            Some(id) if !id.trim().is_empty() => id,
            _ => manager.get_active_conn_id().await.ok_or_else(|| {
                CoreError::common(CommonError::General("没有活动连接".to_string()))
            })?,
        };
        manager
            .get_connection(&id)
            .await
            .ok_or_else(|| CoreError::common(CommonError::General(format!("连接 {id} 不在线"))))
    }

    /// 锁住 DuckDB 原生连接跑一段计划解析；非 DuckDB 明确拒绝（不静默降级成空计划）
    fn with_duckdb<T>(
        db: &DynDatabase,
        run: impl FnOnce(&duckdb::Connection) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        let duck = db.as_duckdb().ok_or_else(|| {
            CoreError::common(CommonError::General(
                "该连接不是 DuckDB：只能给静态计划（本地推导）".to_string(),
            ))
        })?;
        let handle = duck.connection();
        let guard = handle.lock().map_err(|_| {
            CoreError::common(CommonError::General(
                "DuckDB 连接被占用（锁中毒）".to_string(),
            ))
        })?;
        run(&guard)
    }
}
