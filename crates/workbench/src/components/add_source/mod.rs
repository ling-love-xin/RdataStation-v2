//! 加源（数据对象面板工具栏入口）。
//!
//! 口径：`docs/architecture/layout/add-source-spec.md`。两种源（数据库源 / 文件源），
//! 四步向导；本模块只放 UI，扫描 / 安装 / 登记都在引擎与 store 侧。

pub mod dialog;
pub mod state;

pub use dialog::open_add_source;
pub use state::{SourceKind, Step, Wizard};
