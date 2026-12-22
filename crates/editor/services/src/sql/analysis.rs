// 责任: 分析通道（本地加速 / 联邦）的执行接缝——「这条语句该发到 DuckDB 的哪条会话」由宿主实现，
//        services 只决定"什么时候走它""没接上时怎么说"。
//
// 边界（2026-12-21 收口：计划拼装已整体搬进引擎，本层不再有 `accel_plan` / `MountSpec`）：
//   - **不碰连接库、不解密凭据、不拼 ATTACH**：挂载参数只有一处真相——`analysis_attach_sources`
//     一行 + 凭据表；挂载实现是 `engine::duckdb::federation::attach_mount::mount_row`。
//   - **不持会话、不做生命周期**：`ATTACH` / `USE` / TEMP 都在引擎 `AnalysisSession` 上。
//   - 三档里 `Source` **不走这条接缝**：那条仍由 `SqlGateway` 直接发给驱动。走错档要明确报错，
//     不能悄悄换一档执行（否则「源库档实际跑在 DuckDB 上」这种事故无人发现）。
//
// 门控与拒绝文案仍只在一处（`channel::statement_allowed` / `ExecChannel::write_refusal_reason`），
// 这里不另写一套。

use editor_model::channel::ExecChannel;
use editor_model::contract::exec::FetchDirective;
use editor_model::contract::ContractError;

use super::executor::QueryOutcome;

/// 一次分析通道执行（宿主据此取会话 / 挂载 / 跑语句）
#[derive(Debug, Clone, Copy)]
pub struct AnalysisRequest<'a> {
    /// 只会是 `Accelerated` / `Federated`（`Source` 不走这条接缝）
    pub channel: ExecChannel,
    /// 本文档绑定的连接：加速档用它找**登记行**（不再读连接记录）
    pub connection: &'a str,
    /// 会话 owner（D17：编辑器 = 文档 id，两条文档绑同一连接也不共用临时表）
    pub owner: &'a str,
    pub sql: &'a str,
    /// 取数指令：分析档与源库档同一口径（`after_row` 续取 / `all` 取全部），
    /// 由实现方落成 `LIMIT/OFFSET` 窗口重跑
    pub fetch: FetchDirective,
}

/// 分析通道执行端口（宿主实现：app 侧接分析实例会话）
///
/// 实现方负责三件事，缺一件都会让"切了通道但还在源库上跑"这种事故无人发现：
/// 1. 取（必要时挂载）登记行，拿该档会话；
/// 2. 会话上执行（失败原因原样回报，不回落源库档）；
/// 3. 结果翻成 `QueryOutcome`（与源库档同一形状：表 + 影响行数 + 审计徽标）。
pub trait AnalysisGateway: Send + Sync {
    fn run(&self, request: AnalysisRequest<'_>) -> Result<QueryOutcome, ContractError>;
}
