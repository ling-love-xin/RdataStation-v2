//! 分析引擎健康度面板（底栏入口 → 底部 `Sheet` 向上弹出）。
//!
//! 设计：`docs/architecture/ui/status-bar-analysis-engine.md`（v3 定稿）。
//! 分工：`format` 纯函数（可单测）、`view` 实体 + 轮询 + 处置动作、`sections` 版式。
//!
//! 只导出三样：开关面板 + 底栏文案 + tooltip（状态栏只需要这三个）。

mod format;
mod sections;
mod view;

pub use view::{engine_chip_text, open_engine_sheet};
