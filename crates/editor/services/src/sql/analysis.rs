// 责任: 分析通道（本地加速 / 联邦）的执行接缝——「这条语句该发到 DuckDB 的哪条会话」由宿主实现，
//        services 只决定"什么时候走它""没接上时怎么说"，并给出两档计划拼装的纯函数。
//
// 边界（与 `docs/architecture/federation/federation-kernel-design.md` §4.6 同一口径）：
//   - **不碰连接库、不解密凭据**：连接 id → 运行时连接串、登记别名、会话开关都由宿主做
//     （引擎 `federation::registry` 的既有约定：引擎不读连接库）。本文件只吃「已带凭据的记录」。
//   - **不持会话、不做生命周期**：`ATTACH` / `USE` / TEMP 都在引擎 `analysis::kernel::open`
//     返回的句柄上，本层只把计划拼好交出去。
//   - 三档里 `Source` **不走这条接缝**：那条仍由 `SqlGateway` 直接发给驱动。走错档要明确报错，
//     不能悄悄换一档执行（否则「源库档实际跑在 DuckDB 上」这种事故无人发现）。
//
// 门控与拒绝文案仍只在一处（`channel::statement_allowed` / `ExecChannel::write_refusal_reason`），
// 这里不另写一套。

use editor_model::channel::ExecChannel;
use editor_model::contract::exec::FetchDirective;
use editor_model::contract::ContractError;
use engine::analysis::mount::{plan_for, MountSpec, SessionPlan};
use engine::duckdb::accel::AccelSource;

use super::executor::QueryOutcome;

/// 一次分析通道执行（宿主据此开会话 / 取会话 / 跑语句）
#[derive(Debug, Clone, Copy)]
pub struct AnalysisRequest<'a> {
    /// 只会是 `Accelerated` / `Federated`（`Source` 不走这条接缝）
    pub channel: ExecChannel,
    /// 本文档绑定的连接：加速档是唯一源，联邦档是清单里的一员
    pub connection: &'a str,
    /// 会话 owner（D17：编辑器 = 文档 id，两条文档绑同一连接也不共用临时表）
    pub owner: &'a str,
    pub sql: &'a str,
    /// 取数指令：分析会话一次给全部结果（没有按行窗口），续取请求由实现方**如实拒绝**
    pub fetch: FetchDirective,
}

/// 分析通道执行端口（宿主实现：app 侧接 `engine::analysis::kernel`）
///
/// 实现方负责三件事，缺一件都会让"切了通道但还在源库上跑"这种事故无人发现：
/// 1. 取源记录（登记过的 ∪ 本文档绑定，`url` 已带凭据）；
/// 2. `kernel::open` 拿会话并执行（失败原因原样回报，不回落源库档）；
/// 3. 结果翻成 `QueryOutcome`（与源库档同一形状：表 + 影响行数 + 审计徽标）。
pub trait AnalysisGateway: Send + Sync {
    fn run(&self, request: AnalysisRequest<'_>) -> Result<QueryOutcome, ContractError>;
}

/// 加速档的计划拼装结果（纯计算：不开会话、不连库）
#[derive(Debug, Clone)]
pub struct AccelPlan {
    pub plan: SessionPlan,
    pub mount: MountSpec,
    pub source: AccelSource,
}

/// 把「一条连接」拼成本地加速档的计划（**纯函数**，便于逐条断言）
///
/// 别名固定 `rds_src`（`accel::SOURCE_ALIAS`）：加速档的 ATTACH 名不是用户可改的东西，
/// 登记表里的别名对它只是展示名——与 `AnalysisMountKind::alias_is_free` 同一口径。
///
/// `label` 只进计划的可读名（日志 / 结果区小字），不参与挂载。
pub fn accel_plan(
    conn_id: &str,
    label: &str,
    db_type: &str,
    url: &str,
) -> Result<AccelPlan, String> {
    let id = conn_id.trim();
    if id.is_empty() {
        return Err("本地加速缺连接 id：不知道该挂哪条连接".to_string());
    }
    let source = AccelSource::new(id, db_type, url)?;
    let mount = MountSpec::sql_connection_as(id, engine::duckdb::accel::SOURCE_ALIAS);
    let plan = plan_for(
        &engine::analysis::channel::AnalysisChannel::Accelerated,
        std::slice::from_ref(&mount),
        None,
        label,
    )
    .map_err(|error| error.to_string())?;
    Ok(AccelPlan {
        plan,
        mount,
        source,
    })
}

/// 没登记过别名时的兜底别名（连接名 sanitize；空名回退到 conn_id）
///
/// 与 `sql::federation::plan_from_records` 的回退同一条规则，不另立一套。
#[cfg(test)]
mod tests {
    use super::accel_plan;
    use engine::analysis::channel::AnalysisChannel;
    use engine::duckdb::accel::SOURCE_ALIAS;

    #[test]
    fn accel_plan_mounts_the_bound_connection_under_fixed_alias() {
        let plan = accel_plan(
            "conn-1",
            "订单库",
            "mysql_native",
            "mysql://root:pass@127.0.0.1:3306/shop",
        )
        .expect("计划拼得出来");
        assert_eq!(plan.mount.alias(), Some(SOURCE_ALIAS));
        assert_eq!(plan.mount, engine::analysis::mount::MountSpec::sql_connection_as("conn-1", SOURCE_ALIAS));
        assert_eq!(plan.plan.channel, AnalysisChannel::Accelerated);
        assert_eq!(plan.plan.mounts.len(), 1);
        assert_eq!(plan.source.conn_id, "conn-1");
    }

    #[test]
    fn accel_plan_refuses_empty_connection() {
        let error = accel_plan("  ", "x", "mysql_native", "mysql://h/db").expect_err("空 id 要被拒");
        assert!(error.contains("连接 id"), "{error}");
    }

    #[test]
    fn accel_plan_refuses_driver_without_scanner() {
        // 认不出的驱动不猜（猜错会把语句发到不相干的库上）
        let error = accel_plan("conn-1", "x", "weird_db", "weird://h/db").expect_err("要拒");
        assert!(error.contains("weird_db"), "{error}");
    }
}
