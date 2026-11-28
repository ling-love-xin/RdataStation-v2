// 责任: 文档级元数据模块出口——只声明四个子模块（数据形状 / 解析 / 编解码 / 文件内声明）
// 与共同边界，不做 re-export 聚合（与 `contract` 同风格：契约在定义处一次说清，聚合层不制造第二出口）。
//
// 三层分工（对应"文档级要存什么"的设计）：
// - [`types`]：便携层 `DocMeta`（随文件走）与本机层 `LocalDocState`（不随文件走）的形状；
// - [`resolve`]：绑定解析（意图 + 记忆 + 候选连接 → 可解释结论）与书签漂移（锚点找回）；
// - [`codec`]：两层 ↔ JSON，含结构版本判断；
// - [`declaration`]：文件头 `@rds:` 声明的从严解析（比 sidecar 优先级更高）。
//
// 不在这里做的事：
// - 不读写文件（存储层在 `editor-services`，端口实现在 `app`）；
// - 不取系统时间、不算摘要（时间戳与 `endpoint_digest` 由宿主填）；
// - 不依赖 `file_meta`：sidecar 的外壳由 services 组合（model 只认得 `extra` 里的 `editor.*` 值）。

pub mod codec;
pub mod declaration;
pub mod resolve;
pub mod types;

#[cfg(test)]
mod tests;
