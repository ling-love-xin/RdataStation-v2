// 责任: 跨 crate trait 的总出口与边界说明（契约只在 model 定义一次，实现方在 services / runtime）。

// 状态: M0 骨架，仅占位；三个子模块在 M1-8 落地。
// 预算 80 行（设计文档 §10.2）。本文件不放任何 trait 定义，只声明子模块。
pub mod exec;
pub mod lsp;
pub mod svc;
