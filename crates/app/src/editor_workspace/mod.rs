//! 文档作用域结果工作区（app 内独立模块，W2 落点）。
//!
//! 一个编辑器 Tab（一个 `DocumentId` = 一个会话/工作区聚合根）持有一份 [`WorkspaceSlots`]
//! 与一份 [`OutputLog`]，并由 [`WorkspaceDock`]（内层真 gpui-kit `DockArea`）承载多个结果页
//! 与唯一累积输出页。本模块只含工作区自身的纯模型与 Dock 容器；具体 `ResultPanel` / 输出页
//! 实体适配器与执行接线在 app 宿主与后续刀次加入。
//!
//! 设计口径见 `docs/architecture/editor/doc-result-workspace-plan-2026-12-27.md` 与
//! 讨论纪要第 13 节；工作区是 Tab 存活期内存态，不接 `PanelRegistry` 持久化，关 Tab 即销毁，
//! 列偏好等既有设置通道不在此模块范围内。

pub mod dock;
pub mod output_log;
pub mod slot;

pub use dock::WorkspaceDock;
pub use output_log::{
    DEFAULT_OUTPUT_CAPACITY, LogSource, OutputEntry, OutputLevel, OutputLog,
};
pub use slot::{
    MAX_RESULT_SLOTS, SlotError, SlotId, SlotKind, SlotState, WorkspaceSlots,
};
