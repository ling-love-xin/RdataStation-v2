//! 分析引擎健康度面板（底栏入口 → 底部 `Sheet` 向上弹出）。
//!
//! 设计：`docs/architecture/ui/status-bar-analysis-engine.md`（v3 定稿）。
//! 分工：`format` 纯函数（可单测）、`view` 实体 + 轮询 + 处置动作、`sections` 版式、
//! `ui` 尺寸常量（rem）。
//!
//! 只导出两样：`open_engine_sheet`（开面板）+ `engine_chip_text`（底栏文案）。
//! 底栏没有 tooltip：0.10 里 `Div::tooltip` 要 `Fn` 闭包，不值得为一句提示多建实体
//! （原因记在设计文档 §10）。

mod format;
mod sections;
mod ui;
mod view;

pub use view::{engine_chip_text, open_engine_sheet};
