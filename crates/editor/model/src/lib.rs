//! rds-editor-model：编辑器的契约与纯逻辑（无 GPUI、无 tokio、无数据库、无文件系统）。
// 责任: 模块出口——只声明模块，不做任何兼容 re-export（不变量 2：契约只在这里定义一次）。

// 边界（门禁 ② 校验）：谁可以依赖本 crate — editor-ui / editor-runtime / editor-services / app。
// 本 crate 自己不得依赖任何 UI、运行时或外部能力 crate。
// 文件结构见 docs/architecture/editor/editor-design-optimal-2026-11.md §10.2。

pub mod align;
pub mod cell;
pub mod cell_scan;
pub mod channel;
pub mod command;
pub mod contract;
pub mod diff;
pub mod doc;
pub mod edit;
pub mod fold;
pub mod hidden;
pub mod history;
pub mod ids;
pub mod indent;
pub mod lang;
pub mod limits;
pub mod meta;
pub mod readonly;
pub mod recovery;
pub mod result;
pub mod session;
pub mod spec;
pub mod sql_panel;
pub mod store;
pub mod text;
pub mod toolbar;
pub mod translate_panel;
