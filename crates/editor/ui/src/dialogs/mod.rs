// 责任: 四类对话框（函数手册 / 书签说明 / 书签管理器 / 导出结果）的内容模型装配点——只声明模块与重导出。
//
// 边界：对话框本体（`window.open_dialog`、`Dialog` 组件、按钮禁用态、Esc/遮罩取消）归 M5
// `app/editor_adapter`；本层只回答"列表/文案是什么、能不能保存、保存后交什么"。

pub mod bookmark_manager;
pub mod bookmark_note;
pub mod exec_target;
pub mod export_result;
pub mod file_info;
pub mod function_manual;
pub mod position;
pub mod selection;

pub use bookmark_note::{Note as BookmarkNote, Problem as NoteProblem};
pub use export_result::{default_file_name, Export, Format, Invalid as ExportInvalid};
pub use file_info::Info as FileInfo;
pub use function_manual::{build as build_manual, Entry as FunctionEntry, Manual};
pub use position::{Goto, Problem as GotoProblem};
pub use selection::rows as selection_rows;
