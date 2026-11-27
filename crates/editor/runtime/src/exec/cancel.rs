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

/// 由令牌推出原因：取消位为真即 `User`（超时由 M3-4 单独记账）
pub fn cause_of(token: &CancelToken) -> Option<StopCause> {
    token.is_requested().then_some(StopCause::User)
}
