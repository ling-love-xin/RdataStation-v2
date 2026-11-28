// 责任: app 侧结果存储宿主——把新栈回执（`Envelope`）落进按文档分槽的 `ResultStore`，
//       并如实报告"落了什么、落在第几槽"；不碰 UI、不碰执行。
//
// 边界：
//   - 只收表格与失败（与 `editor_result::entry_of` 同一形态口径）；流 / 富输出 / 提示 /
//     取消不收——它们走面板的卡片与提示，不占结果标签条；
//   - 事实档本切片统一落 `None`：`editor_model` 是零依赖层、信封里没有 arrow 帧，
//     回执事实帧随执行通道的 `QueryData` 迁移后再接（M6a-3-5 起）；
//   - **取段失败（`Append` + 失败）不入槽**：`ResultStore` 同口径跳过，这里如实报 `Skipped`，
//     旧结果原样保留——不能因为"再抓失败"清掉用户已经拿到的行；
//   - 落位不重判：`Replace` / `NewSet` / `Append` 直接读 `ExecMeta::placement`，
//     宿主不替执行端猜"这条该替换还是新开"；
//   - 投影到面板（`ResultSyncInput` / `ResultPanel::sync`）在 `editor_result_view::sync_input`，
//     由 `EditorResultHost` 在事件路径调用；本文件只管"落库"，不碰 UI。

use editor_model::result::Envelope;
use result_panel::store::{ResultEntry, ResultStore};

use crate::editor_result::{entry_of, placement_of};

/// 一次回执的落库结果（调用方据此决定刷新哪块界面，不靠"没报错就算成功"）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    /// 表格入槽（含写语句：影响行数走 `affected_rows`，网格为空）
    Table { sets: usize, active: usize },
    /// 失败入槽（失败也占一份结果，标签条标红、正文是错误卡）
    Failure { sets: usize, active: usize },
    /// 不入槽（流 / 富输出 / 提示 / 取消，或取段失败被保留分支拦下）
    Skipped,
}

/// 结果存储宿主：一份 `ResultStore` + 回执写入口径
#[derive(Debug, Default)]
pub struct EditorResultStore {
    store: ResultStore,
}

impl EditorResultStore {
    pub fn new() -> Self {
        Self {
            store: ResultStore::new(),
        }
    }

    /// 收下一次执行的回执
    pub fn record(&mut self, envelope: &Envelope) -> Recorded {
        let Some(entry) = entry_of(envelope) else {
            return Recorded::Skipped;
        };
        let document = entry.document.clone();
        let placement = placement_of(envelope.meta().placement);
        // 取段失败不进槽（`ResultStore` 也会 skip，但这里要先报对，不能落进 Failure 分支）
        if entry.failed() && placement == result_panel::store::ResultPlacement::Append {
            return Recorded::Skipped;
        }
        let failed = entry.failed();
        self.store.push(entry, placement, None);
        let Some(active) = self.store.active_index(&document) else {
            return Recorded::Skipped;
        };
        let sets = self.store.set_count(&document);
        if failed {
            Recorded::Failure { sets, active }
        } else {
            Recorded::Table { sets, active }
        }
    }

    /// 文档关闭时丢弃它的全部结果（结果不跟着已关闭的文档留着）
    pub fn clear(&mut self, document: &editor_model::ids::DocumentId) {
        self.store.clear(document);
    }

    /// 只读视图（面板投影 / 导出读它）
    pub fn store(&self) -> &ResultStore {
        &self.store
    }

    /// 可变视图（格级编辑、标签切换、对比等在 M6a-3-4 起走这里）
    pub fn store_mut(&mut self) -> &mut ResultStore {
        &mut self.store
    }

    /// 某文档当前选中的结果（没有则 `None`）
    pub fn active(&self, document: &editor_model::ids::DocumentId) -> Option<&ResultEntry> {
        self.store.active(document)
    }

    /// 某文档的结果集条数
    pub fn set_count(&self, document: &editor_model::ids::DocumentId) -> usize {
        self.store.set_count(document)
    }
}
