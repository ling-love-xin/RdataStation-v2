// 责任: 笔记本编排的出口——"全部运行"的排程判据在 `runner`。
//
// `session`（文档级运行状态：当前绑定、最近一次结果）在 M4 由 ui 的 panel 状态承接，
// 不在 runtime 造第二份：运行状态只有一份权威来源，重复持有必然漂。

pub mod runner;

pub use runner::{NotebookRunner, RunCell, Stop};
