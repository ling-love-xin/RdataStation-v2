//! 工作台最小后台任务中心。
//!
//! 这里只做三件事：登记任务标题、生成状态栏浮层需要的快照、承接取消/清理动作。
//! 任务状态机和取消令牌仍复用 [`shared::task`]，本模块不实现执行器，也不做完整调度平台。

use std::cell::Cell;
use std::rc::Rc;

use shared::task::{ContinueDecision, TaskHandle, TaskState};

/// 任务中心展示快照。
#[derive(Debug, Clone, PartialEq)]
pub struct TaskSnapshot {
    /// 进程内任务 ID。
    pub id: u64,
    /// 用户发起时给定的任务标题。
    pub title: String,
    /// shared 任务状态。
    pub state: TaskState,
    /// 0..=100 的确定进度；总量未知时为 `None`。
    pub progress: Option<f32>,
    /// 是否展示不确定进度动画。
    pub indeterminate: bool,
    /// 阶段说明、已处理行数或等待回答内容。
    pub detail: Option<String>,
}

impl TaskSnapshot {
    /// 是否仍可请求取消。
    pub fn cancellable(&self) -> bool {
        !self.state.is_terminal()
    }

    /// 失败原因；非失败状态返回 `None`。
    pub fn error(&self) -> Option<&str> {
        match &self.state {
            TaskState::Failed(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone, Default)]
struct TaskRecord {
    title: String,
    handle: TaskHandle,
}

/// 工作台级任务集合。
///
/// `Shared` 只持有一个 `Rc` 句柄，因此各面板、app 装配层和状态栏读到的是同一份集合。
/// 后台线程只持有 [`TaskHandle`]；集合本身留在 UI 线程，不跨线程共享。
#[derive(Clone, Default)]
pub struct TaskCenter {
    tasks: Rc<std::cell::RefCell<Vec<TaskRecord>>>,
    /// 状态栏轮询泵是否已在运行。
    ///
    /// 任务状态由后台线程写入共享锁，不会自动触发 GPUI 重绘；用一个轻量定时泵把
    /// 进度刷到状态栏。泵退出时复位，后续新任务可以再次启动。
    pump_running: Rc<Cell<bool>>,
}

impl TaskCenter {
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一个任务。同一 handle 重复登记时不重复入列。
    pub fn register(&self, title: impl Into<String>, handle: TaskHandle) {
        let mut tasks = self.tasks.borrow_mut();
        if tasks.iter().any(|item| item.handle.id() == handle.id()) {
            return;
        }
        tasks.push(TaskRecord {
            title: title.into(),
            handle,
        });
    }

    /// 当前未结束任务数。
    pub fn active_count(&self) -> usize {
        self.tasks
            .borrow()
            .iter()
            .filter(|item| !item.handle.state().is_terminal())
            .count()
    }

    /// 是否存在未结束任务。
    pub fn has_active(&self) -> bool {
        self.active_count() > 0
    }

    /// 取出按“进行中在前、同组新任务在前”排序的展示快照。
    pub fn snapshots(&self) -> Vec<TaskSnapshot> {
        let records = self.tasks.borrow().clone();
        let mut active = Vec::new();
        let mut finished = Vec::new();

        for record in records {
            let snapshot = snapshot_from_record(record);
            if snapshot.state.is_terminal() {
                finished.push(snapshot);
            } else {
                active.push(snapshot);
            }
        }

        active.sort_by_key(|item| std::cmp::Reverse(item.id));
        finished.sort_by_key(|item| std::cmp::Reverse(item.id));
        active.into_iter().chain(finished).collect()
    }

    /// 请求取消任务；若任务正等待用户回答，同时投递取消答案，避免执行线程停在问答槽。
    pub fn request_cancel(&self, id: u64) {
        let Some(record) = self.find(id) else {
            return;
        };
        if matches!(record.handle.state(), TaskState::AwaitingInput(_)) {
            record.handle.answer(ContinueDecision::Cancel);
        }
        record.handle.cancel();
    }

    /// 移除一条已结束任务；运行中的任务不能从列表直接丢弃。
    pub fn dismiss(&self, id: u64) {
        let mut tasks = self.tasks.borrow_mut();
        tasks.retain(|item| {
            item.handle.id().get() != id || !item.handle.state().is_terminal()
        });
    }

    /// 清理全部终态任务，保留仍在运行或等待回答的任务。
    pub fn clear_finished(&self) {
        let mut tasks = self.tasks.borrow_mut();
        tasks.retain(|item| !item.handle.state().is_terminal());
    }

    /// 尝试启动状态栏轮询泵；已有泵运行或没有活动任务时返回 `false`。
    pub fn claim_pump(&self) -> bool {
        if !self.has_active() {
            self.pump_running.set(false);
            return false;
        }
        if self.pump_running.get() {
            return false;
        }
        self.pump_running.set(true);
        true
    }

    /// 轮询泵退出时复位运行标记。
    pub fn finish_pump(&self) {
        self.pump_running.set(false);
    }

    fn find(&self, id: u64) -> Option<TaskRecord> {
        self.tasks
            .borrow()
            .iter()
            .find(|item| item.handle.id().get() == id)
            .cloned()
    }
}

fn snapshot_from_record(record: TaskRecord) -> TaskSnapshot {
    let state = record.handle.state();
    let (progress, indeterminate, detail) = match &state {
        TaskState::Queued => (None, true, Some("排队中".to_string())),
        TaskState::Running(progress) => {
            let ratio = progress.ratio().map(|value| (value * 100.0) as f32);
            let indeterminate = ratio.is_none();
            (ratio, indeterminate, Some(progress_detail(progress)))
        }
        TaskState::AwaitingInput(ask) => {
            (None, false, Some(ask.question.clone()))
        }
        TaskState::Done(note) => (
            Some(100.0),
            false,
            note.clone().or_else(|| Some("已完成".to_string())),
        ),
        TaskState::Cancelled => (None, false, Some("任务已取消".to_string())),
        TaskState::Failed(error) => (None, false, Some(error.clone())),
    };

    TaskSnapshot {
        id: record.handle.id().get(),
        title: record.title,
        state,
        progress,
        indeterminate,
        detail,
    }
}

fn progress_detail(progress: &shared::task::TaskProgress) -> String {
    let mut parts = Vec::new();

    if !progress.phase.is_empty() {
        parts.push(progress.phase.clone());
    }

    match (progress.done, progress.total) {
        (done, Some(total)) if total > 0 => {
            parts.push(format!("{done}/{total} 行"));
        }
        (done, _) if done > 0 => parts.push(format!("已处理 {done} 行")),
        _ => {}
    }

    if let Some(bytes) = progress.bytes {
        parts.push(human_bytes(bytes));
    }

    if let Some(note) = &progress.note {
        if !note.is_empty() {
            parts.push(note.clone());
        }
    }

    if parts.is_empty() {
        "进行中".to_string()
    } else {
        parts.join(" · ")
    }
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::task::TaskProgress;

    #[test]
    fn active_tasks_sort_before_finished_and_newest_first() {
        let center = TaskCenter::new();

        let old_active = TaskHandle::new();
        old_active.set_running(TaskProgress::new("取数"));
        center.register("旧活动", old_active.clone());

        let finished = TaskHandle::new();
        finished.finish(None);
        center.register("已完成", finished);

        let new_active = TaskHandle::new();
        new_active.set_running(TaskProgress::new("写入"));
        center.register("新活动", new_active.clone());

        let snapshots = center.snapshots();
        let titles: Vec<_> = snapshots.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, vec!["新活动", "旧活动", "已完成"]);
        assert_eq!(center.active_count(), 2);
    }

    #[test]
    fn cancel_answers_waiting_task_and_sets_cancel_token() {
        let center = TaskCenter::new();
        let task = TaskHandle::new();
        task.ask(shared::task::AwaitInput::new("继续吗？"));
        let token = task.cancel_token().clone();
        center.register("等待任务", task.clone());

        center.request_cancel(task.id().get());

        assert_eq!(task.take_answer(), Some(ContinueDecision::Cancel));
        assert!(token.is_cancelled());
        assert_eq!(task.state(), TaskState::Cancelled);
    }

    #[test]
    fn clear_finished_keeps_active_records() {
        let center = TaskCenter::new();
        let active = TaskHandle::new();
        active.set_running(TaskProgress::new("取数"));
        let done = TaskHandle::new();
        done.finish(Some("ok".into()));
        let failed = TaskHandle::new();
        failed.fail("bad");

        center.register("活动", active);
        center.register("完成", done);
        center.register("失败", failed);

        center.clear_finished();

        let snapshots = center.snapshots();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].title, "活动");
    }

    #[test]
    fn dismiss_only_removes_terminal_record() {
        let center = TaskCenter::new();
        let active = TaskHandle::new();
        active.set_running(TaskProgress::new("取数"));
        let done = TaskHandle::new();
        done.finish(None);

        center.register("活动", active.clone());
        center.register("完成", done.clone());

        center.dismiss(active.id().get());
        assert_eq!(center.snapshots().len(), 2, "运行中任务不能被直接移除");

        center.dismiss(done.id().get());
        let snapshots = center.snapshots();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].title, "活动");
    }

    #[test]
    fn progress_maps_known_and_unknown_totals() {
        let known = TaskHandle::new();
        known.set_running(TaskProgress::new("写入").with_note("批次 2"));
        known.advance(|progress| {
            progress.done = 25;
            progress.total = Some(100);
            progress.bytes = Some(2048);
        });

        let snapshot = snapshot_from_record(TaskRecord {
            title: "已知进度".into(),
            handle: known,
        });
        assert_eq!(snapshot.progress, Some(25.0));
        assert!(!snapshot.indeterminate);
        assert!(snapshot.detail.as_deref().is_some_and(|text| {
            text.contains("写入") && text.contains("25/100") && text.contains("2.0 KiB")
        }));

        let unknown = TaskHandle::new();
        unknown.set_running(TaskProgress::new("续取"));
        let snapshot = snapshot_from_record(TaskRecord {
            title: "未知总量".into(),
            handle: unknown,
        });
        assert_eq!(snapshot.progress, None);
        assert!(snapshot.indeterminate);
    }

    #[test]
    fn duplicate_registration_keeps_one_row() {
        let center = TaskCenter::new();
        let task = TaskHandle::new();
        center.register("任务", task.clone());
        center.register("重复标题", task);
        assert_eq!(center.snapshots().len(), 1);
    }

    #[test]
    fn pump_claim_is_exclusive_until_reset() {
        let center = TaskCenter::new();
        assert!(!center.claim_pump(), "没有活动任务时不应占用泵");

        let task = TaskHandle::new();
        task.set_running(TaskProgress::new("取数"));
        center.register("任务", task);

        assert!(center.claim_pump());
        assert!(!center.claim_pump());
        center.finish_pump();
        assert!(center.claim_pump());
    }
}
