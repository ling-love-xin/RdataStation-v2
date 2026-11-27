//! 编辑器执行编排（tokio，无 GPUI、无数据库驱动）。
// 责任: 模块出口——只声明模块，不做任何兼容 re-export。

// 允许依赖（门禁 ②）：editor_model + tokio（+ tokio-util）。
// 三后端只负责"计划 → 后端 → 句柄"，不解释结果内容；SQL 数据面在 editor-services 的 SqlExecutor。
// 计划中的模块（M3 逐个落地，见设计文档 §10.4）：
//   backend（connection / kernel / process）
//   notebook（runner / session）、output/normalize、history
// 已落地：exec（mod / dispatch / cancel，M3-1）、testing（假后端，L2 矩阵的驱动件）。
// M3-6 落地：notebook/runner（全部运行的排程判据；session 由 M4 ui 承接，不在这里造第二份）。
// M3-7 落地：output/normalize（MIME 择优）、history（历史的内容判据，持久化归宿主）。

pub mod exec;
pub mod history;
pub mod notebook;
pub mod output;
pub mod testing;
