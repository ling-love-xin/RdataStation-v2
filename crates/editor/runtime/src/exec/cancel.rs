// 责任: 中断令牌——一次执行的可取消位，以及"为什么停下来"的归因文案。
//
// 为什么不是契约层类型：`contract::exec` 只约定"cancel 返回是否受理"，不约定怎么记这个位；
// 令牌是编排侧的实现细节（`Arc<AtomicBool>`），跨线程共享、无锁、可重复读。
//
// 与后端的关系：后端拿到的是自己的取消机制（连接中断 / 内核 interrupt / 杀进程树），
// 令牌只保证"编排侧知道用户按了取消"，两者不由令牌互相代替。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// 一次执行的取消位
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    requested: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// 标记取消；返回"这次调用是不是第一次取消"（重复取消不重复报，界面按一次算）
    pub fn request(&self) -> bool {
        !self.requested.swap(true, Ordering::SeqCst)
    }

    pub fn is_requested(&self) -> bool {
        self.requested.load(Ordering::SeqCst)
    }
}

/// 一条执行为什么结束（`None` = 自然结束，不看这条）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopCause {
    /// 用户按了取消
    User,
    /// 超时（M3-4 接秒表后才会产生）
    Timeout,
}

impl StopCause {
    /// 状态栏 / 结果面板的一句话（不写"某处出错"，只说发生过什么）
    pub fn label(&self) -> &'static str {
        match self {
            Self::User => "已按用户要求中断",
            Self::Timeout => "超时已终止",
        }
    }
}

/// 由令牌推出原因：取消位为真即 `User`（超时由编排层单独记账，见 `CancelState`）
pub fn cause_of(token: &CancelToken) -> Option<StopCause> {
    token.is_requested().then_some(StopCause::User)
}

/// 取消的三态（状态栏 / 工具栏按钮据此说话，不靠猜）
///
/// 为什么是"三态"而不是布尔：`cancel()` 返回的 `bool` 只说明"后端接不接这条请求"，
/// 接下去还有两件事要区分——请求已发出但后端还没停（`Requested`），以及这条执行真的收尾了
/// （`Settled`）。只报布尔会让界面在"已请求"期间又把按钮点亮，用户会重复点。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CancelState {
    /// 没人按过取消（自然跑完也归这里：没有中断这件事）
    #[default]
    Idle,
    /// 已请求，等后端真正停下（按钮应显示"正在中断…"，不可重复点）
    Requested(StopCause),
    /// 这条执行已收尾（后端交出终态）；原因保留，供结果面板写"为什么停了"
    Settled(StopCause),
}

impl CancelState {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Idle => "",
            Self::Requested(StopCause::User) => "正在中断…",
            Self::Requested(StopCause::Timeout) => "超时，正在终止…",
            Self::Settled(cause) => cause.label(),
        }
    }

    pub fn is_requested(&self) -> bool {
        matches!(self, Self::Requested(_))
    }
}

/// 一次"超时"的调度方式：`after` 到点后调 `fire`
///
/// 为什么注入而不是直接 `tokio::time::sleep`：`submit` 从 UI 线程调、测试也没有 tokio 运行时，
/// 在 future 里直接用 tokio 定时器会 panic（"there is no reactor running"）。注入后 app 传
/// `tokio::spawn + sleep`，测试传手动触发器，语义一致且可断言。
pub type Alarm = dyn Fn(std::time::Duration, Box<dyn FnOnce() + Send + Sync>) + Send + Sync;

/// 超时设置：多久之后、用哪个闹钟
#[derive(Clone)]
pub struct Timeout {
    pub after: std::time::Duration,
    pub alarm: Arc<Alarm>,
}

