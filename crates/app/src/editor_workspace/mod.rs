//! 文档作用域结果工作区（app 内独立模块，W2 落点）。
//!
//! 一个编辑器 Tab（一个 `DocumentId` = 一个会话/工作区聚合根）持有一份 [`WorkspaceSlots`]
//! 与一份 [`OutputLog`]；后续刀次由 `WorkspaceDock`（内层真 gpui-kit `DockArea`）承载多个
//! 结果页与唯一累积输出页。当前刀 1 只含**不依赖 GPUI 的纯模型与决策**，可在无窗口环境单测；
//! GPUI 实体、Dock 装配与 `ResultPanel` 适配器在后续刀次加入本模块。
//!
//! 设计口径见 `docs/architecture/editor/doc-result-workspace-plan-2026-12-27.md` 与
//! 讨论纪要第 13 节；工作区是 Tab 存活期内存态，不接 `PanelRegistry` 持久化，关 Tab 即销毁，
//! 列偏好等既有设置通道不在此模块范围内。

pub mod output_log;
pub mod slot;

pub use output_log::{OutputEntry, OutputLevel, OutputLog, DEFAULT_OUTPUT_CAPACITY};
pub use slot::{
    RunDecision, SlotError, SlotId, SlotKind, SlotState, WorkspaceSlots, MAX_RESULT_SLOTS,
};
