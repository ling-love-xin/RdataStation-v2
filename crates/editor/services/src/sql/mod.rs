// 责任: SQL 数据面的模块出口——通道门控（channel）、连接后端（executor）、联邦源（federation）、
// 元数据（metadata）与补全缓存（completion）。
//
// 分工（设计 §10.3）：`channel` 回答"能不能发"；`executor` 回答"怎么跑、跑完装成信封"；
// `federation` 回答"哪些连接可以一起查、别名怎么叫"；`metadata` 回答"这条连接上有什么表和列"；
// `completion` 回答"按键那一刻，内存里有没有一份可交付的目录"（以及之后怎么重载）。
// `format` 属 M2-5。
// 依赖方向：本目录只依赖 `editor_model` 与引擎 / 外部能力 crate，不碰 GPUI、不碰 runtime。

pub mod channel;
pub mod completion;
pub mod executor;
pub mod federation;
pub mod metadata;
