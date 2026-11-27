// 责任: 后端实现的出口——把"某个 `BackendKind` 怎么跑"的实现集中在一处，供宿主注册进
//       `ExecRuntime`。连着 `sql/executor.rs`（Connection）一起看：三类后端在这里会齐。
//
// 边界：
//   - 这里只做 `ExecBackend` 适配（形状转换 + 结果装信封），不做队列 / 取消令牌 / 事件归一
//     ——那些在 runtime；
//   - 内核后端不在这里：它要先有句柄 ↔ 会话映射（同一内核不能并发跑两条），随 notebook
//     编排在 M3-6 一并落地，免得先造一个"能被注册但不能正确并发"的半成品。

pub mod process;

pub use process::ProcessBackend;
