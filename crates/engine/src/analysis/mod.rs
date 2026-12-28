//! 分析内核：联邦 / 洞察 / 结果集二次分析共用的一层装配。
//!
//! 设计见 `docs/architecture/federation/federation-kernel-design.md`。
//! 通道（`channel`）→ 挂载计划（`mount`）→ 开会话（`kernel`），
//! 物化（形态 I / II）在 `materialize` 收口，结果集取数面在 `result_set`。
//! 会话本身仍由 `duckdb::accel` / `duckdb::federation::session` 提供（不重造）。
//!
//! **执行面四条**（用户能选的是三档，第 2 条是内部底座）：
//! `Source`（驱动）/ `ProcessDuckDb`（进程内存单例：结果集、导出、洞察取样）/
//! `Accelerated`（单源加速会话）/ `Federated`（多源联邦会话）。

pub mod channel;
pub mod kernel;
pub mod materialize;
pub mod mount;
/// 项目分析库的路径口径（库在哪；清单/删表不在这里）
pub mod persistent;
/// 分析源登记的幂等写入（「连接开关有值 → 必须有一行」的唯一落点，面板与对话框共用）
pub mod registration;
pub mod result_set;
/// 源库分段续取（保留预算暂停问答的旧路径）
pub mod source_fetch;
/// 用户主动触发的源库全量续取，并按段写入 DuckDB sink
pub mod source_materialize;
