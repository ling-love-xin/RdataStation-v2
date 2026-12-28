//! 任务状态与取消令牌（跨 crate 公用的最小任务层）。
//!
//! # 为什么在 shared
//!
//! 三处后台动作（结果集落表 / 洞察取数 / EDA 评估）的执行机制各不相同，
//! 但「这个任务在干什么、到哪一步了、能不能取消」是同一件事。只有三处都要的能力
//! 才进本 crate（见 `lib.rs` 头部的准入口径）。
//!
//! # 不做什么
//!
//! - **不做全局任务注册表**：本 crate 只提供任务句柄和状态机；工作台状态栏的
//!   任务集合由 `rds_workbench::services::task_center` 按 UI 生命周期持有。
//! - **不管执行**：没有线程、没有运行时、没有通道。谁跑任务谁决定怎么跑，
//!   本模块只管「状态长什么样、怎么原子地改」。
//!
//! # 形态
//!
//! ```text
//! Queued → Running → Done
//!                  ↘ AwaitingInput → Running（回答后继续）
//!                  ↘ Cancelled
//!                  ↘ Failed
//! ```
//!
//! 「停下来等人回答」是**任务态**而不是阻塞调用：取数超预算时要先问用户
//! （继续拉 / 就到这里 / 取消），任务本身不关心谁回答。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// 进程内任务 ID（单调递增；只用于展示与关联日志，不跨进程稳定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TaskId(u64);

impl TaskId {
    /// 取下一个 ID。
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl std::fmt::Display for TaskId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// 一个阶段的进度。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskProgress {
    /// 阶段名（"取数" / "落表" / "评估"）——面向用户的词，不做成枚举
    pub phase: String,
    /// 已完成量（行 / 项）
    pub done: u64,
    /// 总量；`None` = 无从预判（单条 CTAS 这类）
    pub total: Option<u64>,
    /// 已搬运字节数（流式取数用；未知留 `None`）
    pub bytes: Option<u64>,
    /// 一句话说明（"大表可能需要一些时间"之类）
    pub note: Option<String>,
}

impl TaskProgress {
    pub fn new(phase: impl Into<String>) -> Self {
        Self {
            phase: phase.into(),
            ..Self::default()
        }
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// 完成比例；`total` 未知（或为 0）时返回 `None`——界面据此显示不定量进度。
    pub fn ratio(&self) -> Option<f64> {
        match self.total {
            Some(total) if total > 0 => Some((self.done as f64 / total as f64).clamp(0.0, 1.0)),
            _ => None,
        }
    }
}

/// 任务要问用户什么（阈值确认等）。
///
/// 任务侧只描述问题，不关心谁回答：取数页、确认对话框、以后的任务窗口都可以是回答入口。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwaitInput {
    /// 给用户的问句
    pub question: String,
    /// 补充说明（已拉多少 / 阈值多少）
    pub note: Option<String>,
}

impl AwaitInput {
    pub fn new(question: impl Into<String>) -> Self {
        Self {
            question: question.into(),
            note: None,
        }
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }
}

/// 对「要不要继续」的回答（阈值暂停的三出口）。
///
/// 取数累计超过传输预算时，任务停在 [`TaskState::AwaitingInput`]，界面用
/// [`TaskHandle::answer`] 投递答案；执行方用 [`TaskHandle::take_answer`] 轮询取走。
/// `Cancel` 只是**回答**，真正的停止仍走 [`CancelToken`]——回答和执行各管一段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContinueDecision {
    /// 继续拉完：不再按传输预算停，只受绝对硬上限约束
    Continue,
    /// 就到这里：用已取到的部分继续（采样 / 落表）
    StopHere,
    /// 取消：执行方清理半成品，任务按取消结束
    Cancel,
}

/// 任务状态机。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskState {
    Queued,
    Running(TaskProgress),
    AwaitingInput(AwaitInput),
    Done(Option<String>),
    Cancelled,
    Failed(String),
}

impl TaskState {
    /// 是否终态：终态之后不再接受任何状态改动。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Done(_) | Self::Cancelled | Self::Failed(_))
    }

    /// 状态短名（任务窗口 / 状态栏徽标用）。
    pub fn label(&self) -> &'static str {
        match self {
            Self::Queued => "排队中",
            Self::Running(_) => "进行中",
            Self::AwaitingInput(_) => "等待确认",
            Self::Done(_) => "完成",
            Self::Cancelled => "已取消",
            Self::Failed(_) => "失败",
        }
    }
}

/// 取消令牌（克隆共享同一面旗）。
///
/// 只表达「已被要求取消」：**不**负责停下任何东西，执行方需在自己的循环里
/// 周期性查 [`is_cancelled`](Self::is_cancelled) 并自行清理半成品。
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// 任务句柄：ID + 共享状态 + 取消令牌。
///
/// 克隆便宜且同源（`Arc`）：生产方与展示方各持一份即可。
#[derive(Debug, Clone)]
pub struct TaskHandle {
    id: TaskId,
    state: Arc<Mutex<TaskState>>,
    cancel: CancelToken,
    /// 最近一次「要不要继续」的回答（执行方轮询取走；`None` = 还没答）
    answer: Arc<Mutex<Option<ContinueDecision>>>,
}

impl TaskHandle {
    /// 新建一个「排队中」的任务。
    pub fn new() -> Self {
        Self {
            id: TaskId::next(),
            state: Arc::new(Mutex::new(TaskState::Queued)),
            cancel: CancelToken::new(),
            answer: Arc::new(Mutex::new(None)),
        }
    }

    pub fn id(&self) -> TaskId {
        self.id
    }

    /// 状态快照（克隆后出锁，调用方不会卡住生产方）。
    pub fn state(&self) -> TaskState {
        self.state
            .lock()
            .map(|state| state.clone())
            // 锁中毒说明生产方 panic 了：按「失败」读，不把 UI 拖进 panic
            .unwrap_or_else(|_| TaskState::Failed("任务状态锁已失效".to_string()))
    }

    /// 写状态；**终态之后不再接受改动**（完事的任务不能被复活或改判）。
    pub fn set_state(&self, next: TaskState) {
        if let Ok(mut slot) = self.state.lock()
            && !slot.is_terminal()
        {
            *slot = next;
        }
    }

    pub fn set_running(&self, progress: TaskProgress) {
        self.set_state(TaskState::Running(progress));
    }

    /// 就地推进 `Running` 的进度；当前不在 `Running` 时忽略（不把终态改回进行中）。
    pub fn advance(&self, update: impl FnOnce(&mut TaskProgress)) {
        if let Ok(mut slot) = self.state.lock()
            && let TaskState::Running(progress) = &mut *slot
        {
            update(progress);
        }
    }

    pub fn set_awaiting(&self, ask: AwaitInput) {
        self.set_state(TaskState::AwaitingInput(ask));
    }

    /// 挂到「等回答」并投出一个问题；回答由 [`answer`](Self::answer) 投递、
    /// 执行方用 [`take_answer`](Self::take_answer) 轮询取走。
    ///
    /// 会清掉上一轮残留答案：同一个任务可能连问两次（继续后又撞到硬上限）。
    pub fn ask(&self, question: AwaitInput) {
        if let Ok(mut slot) = self.answer.lock() {
            *slot = None;
        }
        self.set_awaiting(question);
    }

    /// 回答当前问题；任务不在「等待确认」时拒绝（返回 `false`，不硬塞答案）。
    pub fn answer(&self, decision: ContinueDecision) -> bool {
        if !matches!(self.state(), TaskState::AwaitingInput(_)) {
            return false;
        }
        match self.answer.lock() {
            Ok(mut slot) => {
                *slot = Some(decision);
                true
            }
            Err(_) => false,
        }
    }

    /// 取走已投递的回答（执行方轮询；取走后为空，不会重复消费）。
    pub fn take_answer(&self) -> Option<ContinueDecision> {
        self.answer.lock().ok().and_then(|mut slot| slot.take())
    }

    pub fn finish(&self, note: Option<String>) {
        self.set_state(TaskState::Done(note));
    }

    pub fn fail(&self, reason: impl Into<String>) {
        self.set_state(TaskState::Failed(reason.into()));
    }

    /// 请求取消：先置旗（执行方下一拍能看到），再写终态。
    pub fn cancel(&self) {
        self.cancel_token().cancel();
        self.set_state(TaskState::Cancelled);
    }

    pub fn cancel_token(&self) -> &CancelToken {
        &self.cancel
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

impl Default for TaskHandle {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_ids_are_unique_and_increasing() {
        let a = TaskId::next();
        let b = TaskId::next();
        assert!(b.get() > a.get(), "{a} → {b}");
        assert_eq!(a.to_string(), format!("#{}", a.get()));
    }

    #[test]
    fn progress_ratio_handles_unknown_total() {
        let mut progress = TaskProgress::new("取数");
        assert_eq!(progress.ratio(), None, "total 未知时不给比例");
        progress.total = Some(0);
        assert_eq!(progress.ratio(), None, "total=0 不除零");
        progress.total = Some(200);
        progress.done = 50;
        assert_eq!(progress.ratio(), Some(0.25));
        progress.done = 400;
        assert_eq!(progress.ratio(), Some(1.0), "超量按 100% 收敛");
    }

    #[test]
    fn terminal_state_is_frozen() {
        let handle = TaskHandle::new();
        assert_eq!(handle.state(), TaskState::Queued);

        handle.set_running(TaskProgress::new("落表"));
        assert_eq!(handle.state().label(), "进行中");

        handle.finish(Some("已写入".into()));
        assert!(handle.state().is_terminal());

        // 终态之后：失败 / 取消 / 再跑都不生效
        handle.fail("晚了");
        handle.cancel();
        handle.set_running(TaskProgress::new("落表"));
        assert_eq!(handle.state(), TaskState::Done(Some("已写入".into())));
    }

    #[test]
    fn advance_only_touches_running() {
        let handle = TaskHandle::new();
        // 非 Running：advance 静默忽略，不把状态改出来
        handle.advance(|progress| progress.done += 1);
        assert_eq!(handle.state(), TaskState::Queued);

        handle.set_running(TaskProgress::new("取数"));
        handle.advance(|progress| {
            progress.done = 10;
            progress.bytes = Some(1024);
        });
        match handle.state() {
            TaskState::Running(progress) => {
                assert_eq!(progress.done, 10);
                assert_eq!(progress.bytes, Some(1024));
            }
            other => panic!("应为进行中，实际 {other:?}"),
        }
    }

    #[test]
    fn awaiting_input_then_resume() {
        let handle = TaskHandle::new();
        handle.set_running(TaskProgress::new("取数"));
        handle.set_awaiting(AwaitInput::new("已超过 50 MB，继续拉吗？").with_note("已拉 50 MB"));
        assert_eq!(handle.state().label(), "等待确认");
        assert!(!handle.state().is_terminal(), "等回答不是终态");

        // 回答「继续」= 回到 Running，进度保留语义由调用方决定
        handle.set_running(TaskProgress::new("取数").with_note("继续拉取"));
        assert_eq!(handle.state().label(), "进行中");
    }

    #[test]
    fn cancel_sets_token_and_state() {
        let handle = TaskHandle::new();
        let token = handle.cancel_token().clone();
        assert!(!token.is_cancelled());

        handle.cancel();
        assert!(token.is_cancelled(), "克隆的令牌共享同一面旗");
        assert_eq!(handle.state(), TaskState::Cancelled);
        assert!(handle.is_cancelled());
    }

    #[test]
    fn cloned_handles_share_state() {
        let producer = TaskHandle::new();
        let viewer = producer.clone();
        assert_eq!(producer.id(), viewer.id());

        producer.set_running(TaskProgress::new("评估"));
        assert_eq!(viewer.state().label(), "进行中");
    }

    #[test]
    fn answer_is_only_accepted_while_awaiting() {
        let producer = TaskHandle::new();
        let ui = producer.clone();

        // 不在等待态：答案被拒绝，不塞进槽位
        assert!(!ui.answer(ContinueDecision::Continue));
        assert_eq!(producer.take_answer(), None);

        producer.set_running(TaskProgress::new("取数"));
        producer.ask(AwaitInput::new("已超 50 MB，继续拉吗？"));
        assert_eq!(producer.state().label(), "等待确认");

        assert!(ui.answer(ContinueDecision::StopHere));
        assert_eq!(producer.take_answer(), Some(ContinueDecision::StopHere));
        assert_eq!(producer.take_answer(), None, "取走后不重复消费");
    }

    #[test]
    fn ask_clears_previous_answer() {
        let handle = TaskHandle::new();
        handle.ask(AwaitInput::new("第一次"));
        assert!(handle.answer(ContinueDecision::Continue));

        // 同任务连问：上一轮答案被清掉，不能顶替新一轮
        handle.ask(AwaitInput::new("第二次（撞到硬上限）"));
        assert_eq!(handle.take_answer(), None);
    }
}
