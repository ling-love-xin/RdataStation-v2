//! 分析引擎健康度面板（底栏 chip → 贴 chip 向上开的浮层）。
//!
//! 设计：`docs/architecture/ui/status-bar-analysis-engine.md`（v3 定稿；2026-12-09 起
//! 承载容器由底部满宽 `Sheet` 改为 `Popover`，见 `view::engine_popover` 的注释）。
//! 分工：`format` 纯函数（可单测）、`view` 实体 + 轮询 + 处置动作、`sections` 版式、
//! `ui` 尺寸常量（rem）。
//!
//! 只导出两样：`engine_popover`（装配浮层与触发按钮）+ `engine_chip_text`（底栏文案）。

mod format;
mod sections;
// `pub(crate)`：分析引擎浮层与「能力扩展」窗口（`components/engine_capabilities.rs`）
// 共用同一套宽度 / 高度上限。
pub(crate) mod ui;
mod view;

pub use view::{engine_chip_text, engine_popover};
