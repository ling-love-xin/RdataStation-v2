// 责任: SQL 数据面的模块出口——通道门控（channel）与连接后端（executor）。
//
// 分工（设计 §10.3）：`channel` 回答"能不能发"；`executor` 回答"怎么跑、跑完装成信封"；
// `metadata` / `completion` / `format` / `federation` 属后续任务（M2-4 / M2-5 / M2-3 余项）。
// 依赖方向：本目录只依赖 `editor_model` 与引擎 / 外部能力 crate，不碰 GPUI、不碰 runtime。

pub mod channel;
pub mod executor;
pub mod federation;
