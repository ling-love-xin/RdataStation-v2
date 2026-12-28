//! 文档作用域结果工作区（app 内独立模块，W2 落点）。
//!
//! 一个编辑器 Tab（一个 `DocumentId` = 一个会话/工作区聚合根）持有一份 [`WorkspaceSlots`]
//! 与按文档累积的 [`OutputLog`]，并由 [`WorkspaceDock`]（内层真 gpui-kit `DockArea`）承载多个
//! 结果页与「单元输出」「日志」两类可关辅助页（关页保留文档级内核，工具条再开重挂）。
//! 本模块只含工作区自身的纯模型与 Dock 容器；具体 `ResultPanel` / 输出页实体适配器与执行
//! 接线在 app 宿主与后续刀次加入。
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
    StructuredReceipt,
};
pub use slot::{
    AuxKind, FailureRoute, MAX_RESULT_SLOTS, SlotError, SlotId, SlotKind, SlotState,
    WorkspaceSlots,
};
