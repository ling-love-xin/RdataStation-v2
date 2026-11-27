//! 编辑器外部能力实现（SQL 数据面 / LSP / 内核 / 子进程 / 文件）。
// 责任: 模块出口——只声明模块，不做任何兼容 re-export。

// 允许依赖（门禁 ②）：editor_model + 外部能力 crate（engine / database / shared / rds-sql /
// rds-kernel / jupyter-* / rfd）。不得依赖 editor-ui / editor-runtime（否则成环）。
// 计划中的模块（M2 逐个落地，见设计文档 §10.5）：
//   sql（channel / executor / federation / metadata / completion / format）
//   lsp（mod / client / launch / caps / positions）
//   kernel（mod / protocol）、process（mod / env）、fs（mod / encoding）、dto

// M2-1 落地：lsp（positions / framing / caps / client）
// M2-2 落地：lsp（launch + 池化）
// M2-3 落地：sql（channel / executor）
// M2-6 落地：kernel（protocol + 客户端封装）
// M2-7 落地：process（启动 / 收流 / 退出码 / 终止进程树）
// M2-8 落地：process/env（环境目录）、fs（落盘与编码）
// M3-5 落地：backend（Process 后端的 `ExecBackend` 适配；Connection 在 sql/executor.rs）

pub mod backend;
pub mod fs;
pub mod kernel;
pub mod lsp;
pub mod process;
pub mod sql;
