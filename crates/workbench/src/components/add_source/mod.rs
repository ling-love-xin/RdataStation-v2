//! 加源（数据对象面板工具栏入口）。
//!
//! 口径：`docs/architecture/layout/add-source-spec.md`。两种源（数据库源 / 文件源），
//! 四步向导；本模块只放 UI，扫描 / 安装 / 登记都在引擎与 store 侧。
//!
//! 向导住在一个**独立系统窗口**里（`window.rs`，2026-12-20 从 Dialog 迁出）：
//! 加源是设计器（三栏 + 列映射 + SQL 预览），要能拖边框改大小；`dialog.rs` 只剩各步内容。

pub mod dialog;
pub mod file_form_window;
pub mod registry_host;
pub mod registry_model;
pub mod registry_view;
pub mod source_form_window;
pub mod state;
pub mod window;

pub use registry_model::{RegTab, RegistryModel};
pub use state::{SourceKind, Step, Wizard};
pub use window::open_add_source;
