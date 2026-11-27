//! 编辑器执行编排（tokio，无 GPUI、无数据库驱动）。
// 责任: 模块出口——只声明模块，不做任何兼容 re-export。

// 允许依赖（门禁 ②）：editor_model + tokio（+ tokio-util）。
// 三后端只负责"计划 → 后端 → 句柄"，不解释结果内容；SQL 数据面在 editor-services 的 SqlExecutor。
// 计划中的模块（M3 逐个落地，见设计文档 §10.4）：
//   exec（mod / queue / dispatch / cancel / event / policy）
//   backend（connection / kernel / process + process/job）
//   notebook（runner / session）、output/normalize、history

// M0 骨架：暂无模块；首个模块在 M3-1（ExecService + FakeBackend）落地。
