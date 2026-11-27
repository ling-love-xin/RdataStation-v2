// 责任: 跨 crate 契约的总出口——三组 trait（执行 / 语言服务 / 宿主能力）+ 统一错误类型 + 边界说明。
//
// 边界（为什么契约只在 model 定义一次）：
// - **model 只定义形状**，不实现、不 import 任何具体驱动 / LSP 客户端 / tokio；
// - `services` 实现 exec / lsp / svc 的**数据面**（跑语句、拉起语言服务、读写文件）；
// - `runtime` 实现编排面（队列、取消、事件归一，见 `contract::exec` 的 `ExecService`）；
// - `ui` 只消费：拿 trait 对象问状态、发请求，绝不自己造实现（单测用伪装实现）。
//
// 三组的判据（一条请求该进哪一组）：
// - 会**产出结果**（表格 / 流 / 富输出）→ `exec`；
// - 会**返回代码语义信息**（补全 / hover / 签名 / 定义）→ `lsp`；
// - 只是**问宿主什么情况**（连接、元数据、文件、环境、内核、历史、项目）→ `svc`。
//
// 全部 trait 都是 `dyn` 可用的：异步方法返回 [`BoxFuture`]（std 自带，不引 futures crate），
// 需要阻塞的实现自己 `block_on`——契约层不规定线程模型，由实现方按自己那层的既有约定决定。

pub mod exec;
pub mod lsp;
pub mod svc;

use std::future::Future;
use std::pin::Pin;

/// 契约层异步返回（`dyn` 安全的 future）
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 契约层错误：**可读的失败原因**，不带栈、不带错误码枚举
///
/// 口径：这里只回答"为什么没成"，供状态栏 / 错误卡直接展示；
/// 结构化诊断（SQL 错误位置）由各实现放进自己的 DTO，不塞进这个类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractError {
    message: String,
    /// 重试可能有用（连接闪断 vs 语法错误）：调用方据此决定要不要给"重试"按钮
    retryable: bool,
}

impl ContractError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }

    /// 可重试的失败（超时、连接断开）
    pub fn retryable(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: true,
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn is_retryable(&self) -> bool {
        self.retryable
    }
}

impl std::fmt::Display for ContractError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ContractError {}

impl From<String> for ContractError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for ContractError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}
