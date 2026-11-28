// 责任: `HistoryPort` 的工作台实现——读写引擎的 SQL 历史（`engine::persistence::history_store`）。
//
// 口径（与旧 `editor::support::history` 同源）：
//   - 数据只有一份：`sql_history.json`（`paths::data_dir()` 下，与连接/项目无关）；
//   - `recent()` 把引擎记录**投影**成编辑器要的三件事（标题 / 原文 / 毫秒时间戳），
//     标题用 `editor_runtime::history::title_of`——与"记一条"时的标题是同一份规则，不另写一套；
//   - 只在历史面板打开时调用（事件路径）；渲染路径不该每帧读盘，面板侧可自行缓存。
//
// 已知缺口（写进模块头，不假装）：
//   - `record()` 只带标题 / 原文 / 时间，**没有耗时与成败**；落库按 `0ms + 成功`，
//     历史面板会显示"耗时 0 ms"。这是编辑器主动"记一条"的口径（旧实现同类调用也来自编辑动作）；
//     执行路径要真实指标时必须由执行侧写 `save_sql_history`（那本来就是执行的写口），不走本方法；
//   - 去重只在写入前按原文扫一遍最近的记录，**不删**旧记录（旧库没有按文本删除的公开接口）；
//     同一段代码重复记录不会在列表里堆两条，但数据库里仍留着最早那条的统计。
//
// 测试：`with_hooks` 注入假读写；投影 `project()` 是纯函数，单独断言。

use std::sync::Arc;

use editor_model::contract::svc::{HistoryEntry, HistoryPort};
use editor_model::contract::ContractError;
use engine::persistence::history_store::{self, SqlHistoryEntry, SqlHistoryRecord};

/// 读最近 N 条（返回空 = 读失败/没有历史，面板如实显示空）
pub type RecentFn = Arc<dyn Fn(usize) -> Vec<HistoryEntry> + 'static>;
/// 记一条
pub type RecordFn = Arc<dyn Fn(&HistoryEntry) -> Result<(), ContractError> + 'static>;

pub struct WorkbenchHistory {
    recent: RecentFn,
    record: RecordFn,
}

impl WorkbenchHistory {
    /// 生产装配：直接读写引擎历史
    pub fn engine() -> Self {
        Self {
            recent: Arc::new(|limit| {
                history_store::get_sql_history(limit)
                    .map(|records| records.iter().map(project).collect())
                    .unwrap_or_default()
            }),
            record: Arc::new(record_engine),
        }
    }

    /// 测试装配：读写换成给定闭包（不碰用户真实历史文件）
    pub fn with_hooks(recent: RecentFn, record: RecordFn) -> Self {
        Self { recent, record }
    }
}

impl HistoryPort for WorkbenchHistory {
    fn recent(&self, limit: usize) -> Vec<HistoryEntry> {
        (self.recent)(limit)
    }

    fn record(&self, entry: HistoryEntry) {
        let _ = (self.record)(&entry);
    }
}

/// 一条引擎记录 → 编辑器历史项（纯函数）
pub fn project(record: &SqlHistoryRecord) -> HistoryEntry {
    HistoryEntry {
        title: editor_runtime::history::title_of(&record.sql),
        code: record.sql.clone(),
        at_ms: record.executed_at.timestamp_millis(),
    }
}

/// 真写入：同原文已存在就不重复记（扫最近的记录，不删旧条）
fn record_engine(entry: &HistoryEntry) -> Result<(), ContractError> {
    let existing = history_store::get_sql_history(200)
        .map_err(|error| ContractError::new(format!("读历史失败：{error}")))?;
    if existing.iter().any(|record| record.sql == entry.code) {
        return Ok(());
    }
    history_store::save_sql_history(
        &entry.code,
        &SqlHistoryEntry {
            success: true,
            elapsed_ms: 0,
            ..SqlHistoryEntry::default()
        },
    )
    .map_err(|error| ContractError::new(format!("写历史失败：{error}")))
}
