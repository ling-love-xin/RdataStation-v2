// 责任: LSP 客户端实现的模块出口——位置换算 / 帧编解码 / 能力位 / JSON-RPC 语义。
//
// 依赖方向（门禁 ②）：`services` 只依赖 `editor_model` 与外部能力 crate；
// 本目录不出现 `editor_ui` / `editor_runtime` 的类型，也不碰 GPUI。
//
// M2-1 落地：`positions`（UTF-16 ↔ 字节的唯一换算点）、`framing`（Content-Length 帧）、
// `caps`（initialize → 五个能力位）、`client`（JSON-RPC 构造与识别 + 参数构造）。
// M2-2 落地：`launch`（探测/拉起/重启 + `Off` 语义）与 `lsp/mod.rs`（池化、按 uri 分发）。

pub mod caps;
pub mod client;
pub mod framing;
pub mod positions;
