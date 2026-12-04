//! 编辑器唯一 UI crate（GPUI 视图）。
// 责任: 模块出口——只声明模块，不做任何兼容 re-export。

// 允许依赖（门禁 ②）：editor_model + gpui-kit，别的一律不允许。
// 不得依赖 editor_runtime / editor_services / 数据库驱动；不得出现 block_on（门禁 ③）。
// 计划中的模块（M4 逐个落地，见设计文档 §10.3）：
//   panel（mod / state / lifecycle / dispatch）
//   chrome（mod / toolbar / menu / status_bar / executor_picker / lsp_indicator）
//   body（mod / decorations / highlight / fold / inlay / colsel / edit_commands
//         / signature / completion / diagnostics；hover 由 vendor `TextView::markdown` 画，不建）
//   dialogs、notebook（mod / cell_card / output）、results/adapter、diff、quick_open、widgets

pub mod body;
pub mod chrome;
pub mod commands;
pub mod dialogs;
pub mod history;
pub mod notebook;
pub mod panel;
pub mod quick_open;
pub mod results;
pub mod widgets;
