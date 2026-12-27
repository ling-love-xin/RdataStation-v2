// 责任: 文档结果工作区的槽位纯模型——槽身份、类型、顺序、活动/钉住状态，以及重跑替换、
//       钉住新开、显式新增、激活、关闭等决策；不持有 GPUI 实体、不碰执行与存储，
//       所有副作用（建/销页面、刷新网格、取消查询）由 app 适配器按决策执行。
//
// 边界：
//   - [`SlotId`] 是进程内单调不透明身份，不用 Vec 下标当身份（关闭/重排后下标会漂移）；
//   - 每个编辑器 Tab（一个 DocumentId）持有一份 [`WorkspaceSlots`]；输出槽全局唯一（方案甲的
//     累积输出页），结果槽可多开，受 [`MAX_RESULT_SLOTS`] 软上限保护（只提示、不自动淘汰）；
//   - 本文件只回答“应当发生什么”（[`RunDecision`] / 状态迁移），不创建 `ResultPanel` 或 Dock 面板。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

/// 每文档结果页软上限：超出后拒绝新开并提示用户先关闭或钉住整理，不做自动 LRU 淘汰。
pub const MAX_RESULT_SLOTS: usize = 20;

static NEXT_SLOT_ID: AtomicU64 = AtomicU64::new(1);

/// 工作区槽位身份（进程内唯一，跨文档也不重复，便于日志与 Dock PanelId 映射）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SlotId(u64);

impl SlotId {
    fn next() -> Self {
        Self(NEXT_SLOT_ID.fetch_add(1, Ordering::Relaxed))
    }

    /// 仅供调试 / 日志展示，不参与业务判定。
    pub fn raw(self) -> u64 {
        self.0
    }

    /// 从外部原始值重建身份（仅用于测试与 Dock `PanelId` 等外部映射）；
    /// 工作区内部的新槽位一律走 [`SlotId::next`] 单调分配，避免身份碰撞。
    pub fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

/// 槽位种类：结果页（可多开）与唯一的累积输出页。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    Result,
    Output,
}

/// 一个页签的纯状态；`active` 与 [`WorkspaceSlots::active`] 保持同步，供渲染直接读取。
#[derive(Debug, Clone)]
pub struct SlotState {
    pub id: SlotId,
    pub kind: SlotKind,
    pub title: String,
    /// 钉住的结果页在重跑时不被替换，而是新开一页。
    pub pinned: bool,
    pub active: bool,
}

/// 一次新执行回执到来时，对结果槽的处置决策（重跑语义对齐 DBeaver）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunDecision {
    /// 复用目标结果槽，刷新其页面内容（默认替换，不新建页签）。
    Replace(SlotId),
    /// 新开一个结果槽并激活（目标槽被钉住，或当前没有可替换的结果槽）。
    Open(SlotId),
}

/// 槽位操作的可预期错误（调用方转成提示，不 panic）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotError {
    /// 槽位不存在或已关闭。
    NotFound,
    /// 输出页是累积页，不允许关闭（只能清空日志）。
    OutputNotClosable,
    /// 结果页数量达到软上限。
    ResultLimitReached,
    /// 对该种类槽位执行了不支持的操作（如钉住/重命名输出页）。
    InvalidState,
}

/// 一个文档工作区的槽位集合与活动状态（纯内存，关 Tab 即丢弃，不做布局持久化）。
#[derive(Debug, Default)]
pub struct WorkspaceSlots {
    /// 页签顺序（含唯一输出槽），与 `slots` 保持一致。
    order: Vec<SlotId>,
    slots: HashMap<SlotId, SlotState>,
    active: Option<SlotId>,
    /// 唯一输出槽（懒创建）。
    output: Option<SlotId>,
    /// 最近被激活或替换的结果槽；失败自动切到输出页后，重跑仍能替换它。
    last_result: Option<SlotId>,
}

impl WorkspaceSlots {
    /// 确保唯一输出槽存在；首次创建时若工作区还没有活动页则激活它。
    pub fn ensure_output(&mut self) -> SlotId {
        if let Some(id) = self.output {
            return id;
        }
        let id = SlotId::next();
        let state = SlotState {
            id,
            kind: SlotKind::Output,
            title: "输出".to_string(),
            pinned: false,
            active: self.active.is_none(),
        };
        if state.active {
            self.active = Some(id);
        }
        self.slots.insert(id, state);
        self.order.push(id);
        self.output = Some(id);
        id
    }

    /// 新开一个结果槽并激活；达到软上限时返回 [`SlotError::ResultLimitReached`]，不改动现状。
    pub fn open_result(&mut self, title: impl Into<String>) -> Result<SlotId, SlotError> {
        if self.result_count() >= MAX_RESULT_SLOTS {
            return Err(SlotError::ResultLimitReached);
        }
        let id = SlotId::next();
        self.set_active_flag(self.active, false);
        let state = SlotState {
            id,
            kind: SlotKind::Result,
            title: title.into(),
            pinned: false,
            active: true,
        };
        self.slots.insert(id, state);
        self.order.push(id);
        self.active = Some(id);
        self.last_result = Some(id);
        Ok(id)
    }

    /// 重跑决策：优先替换最近的未钉住结果槽；它被钉住或不存在时新开一页。
    ///
    /// 替换分支会把活动页切回目标结果槽（例如上次失败自动停在输出页，重跑成功后回到网格）。
    pub fn on_run(&mut self, new_title: impl Into<String>) -> Result<RunDecision, SlotError> {
        if let Some(id) = self.last_result {
            let replaceable = self
                .slots
                .get(&id)
                .is_some_and(|s| s.kind == SlotKind::Result && !s.pinned);
            if replaceable {
                self.activate(id)?;
                return Ok(RunDecision::Replace(id));
            }
        }
        let id = self.open_result(new_title)?;
        Ok(RunDecision::Open(id))
    }

    /// 激活指定槽位；结果槽会同时记为 `last_result`。
    pub fn activate(&mut self, id: SlotId) -> Result<(), SlotError> {
        let kind = self
            .slots
            .get(&id)
            .map(|s| s.kind)
            .ok_or(SlotError::NotFound)?;
        self.set_active_flag(self.active, false);
        if let Some(state) = self.slots.get_mut(&id) {
            state.active = true;
        }
        self.active = Some(id);
        if kind == SlotKind::Result {
            self.last_result = Some(id);
        }
        Ok(())
    }

    /// 关闭一个结果槽；输出槽不可关闭。关闭活动槽时自动激活相邻页签。
    ///
    /// 返回被移除的槽状态，供适配器释放对应页面实体与订阅。
    pub fn close(&mut self, id: SlotId) -> Result<SlotState, SlotError> {
        let state = self.slots.get(&id).cloned().ok_or(SlotError::NotFound)?;
        if state.kind == SlotKind::Output {
            return Err(SlotError::OutputNotClosable);
        }

        self.slots.remove(&id);
        let pos = self.order.iter().position(|x| *x == id);
        if let Some(pos) = pos {
            self.order.remove(pos);
        }
        if self.last_result == Some(id) {
            self.last_result = self.order.iter().rev().find_map(|x| {
                self.slots
                    .get(x)
                    .filter(|s| s.kind == SlotKind::Result)
                    .map(|s| s.id)
            });
        }
        if self.active == Some(id) {
            self.active = None;
            let next = pos
                .and_then(|p| self.order.get(p).copied())
                .or_else(|| self.order.last().copied());
            if let Some(next) = next {
                self.activate(next)?;
            }
        }
        Ok(state)
    }

    /// 设置结果槽钉住状态；输出槽不支持钉住。
    pub fn set_pinned(&mut self, id: SlotId, pinned: bool) -> Result<(), SlotError> {
        let state = self.slots.get_mut(&id).ok_or(SlotError::NotFound)?;
        if state.kind != SlotKind::Result {
            return Err(SlotError::InvalidState);
        }
        state.pinned = pinned;
        Ok(())
    }

    /// 重命名结果槽（页签标题）；输出槽标题固定，不允许改名。
    pub fn rename(&mut self, id: SlotId, title: impl Into<String>) -> Result<(), SlotError> {
        let state = self.slots.get_mut(&id).ok_or(SlotError::NotFound)?;
        if state.kind != SlotKind::Result {
            return Err(SlotError::InvalidState);
        }
        state.title = title.into();
        Ok(())
    }

    /// 按页签顺序返回全部槽状态（渲染层直接遍历）。
    pub fn slots(&self) -> impl Iterator<Item = &SlotState> {
        self.order.iter().filter_map(|id| self.slots.get(id))
    }

    pub fn get(&self, id: SlotId) -> Option<&SlotState> {
        self.slots.get(&id)
    }

    pub fn active_id(&self) -> Option<SlotId> {
        self.active
    }

    pub fn output_id(&self) -> Option<SlotId> {
        self.output
    }

    pub fn last_result_id(&self) -> Option<SlotId> {
        self.last_result
    }

    pub fn result_count(&self) -> usize {
        self.slots
            .values()
            .filter(|s| s.kind == SlotKind::Result)
            .count()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    fn set_active_flag(&mut self, id: Option<SlotId>, active: bool) {
        if let Some(id) = id {
            if let Some(state) = self.slots.get_mut(&id) {
                state.active = active;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result_titles(slots: &WorkspaceSlots) -> Vec<String> {
        slots
            .slots()
            .filter(|s| s.kind == SlotKind::Result)
            .map(|s| s.title.clone())
            .collect()
    }

    #[test]
    fn fresh_workspace_has_no_slots() {
        let ws = WorkspaceSlots::default();
        assert!(ws.is_empty());
        assert_eq!(ws.active_id(), None);
        assert_eq!(ws.output_id(), None);
        assert_eq!(ws.result_count(), 0);
    }

    #[test]
    fn output_slot_is_unique_and_becomes_active_when_empty() {
        let mut ws = WorkspaceSlots::default();
        let out = ws.ensure_output();
        assert_eq!(ws.output_id(), Some(out));
        assert_eq!(ws.active_id(), Some(out));
        assert_eq!(ws.ensure_output(), out);
        assert_eq!(ws.slots().count(), 1);
    }

    #[test]
    fn open_result_activates_and_orders() {
        let mut ws = WorkspaceSlots::default();
        let out = ws.ensure_output();
        let a = ws.open_result("结果 1").unwrap();
        let b = ws.open_result("结果 2").unwrap();
        assert_eq!(ws.active_id(), Some(b));
        assert_eq!(ws.last_result_id(), Some(b));
        assert_eq!(ws.result_count(), 2);
        let order: Vec<SlotId> = ws.slots().map(|s| s.id).collect();
        assert_eq!(order, vec![out, a, b]);
        assert!(!ws.get(a).unwrap().active);
        assert!(ws.get(b).unwrap().active);
    }

    #[test]
    fn run_replaces_unpinned_last_result_without_new_tab() {
        let mut ws = WorkspaceSlots::default();
        let a = ws.open_result("结果 1").unwrap();
        let out = ws.ensure_output();
        ws.activate(out).unwrap(); // 模拟失败后停在输出页
        let decision = ws.on_run("结果 1").unwrap();
        assert_eq!(decision, RunDecision::Replace(a));
        assert_eq!(ws.result_count(), 1);
        assert_eq!(ws.active_id(), Some(a)); // 重跑成功切回结果页
    }

    #[test]
    fn run_opens_new_tab_when_last_result_pinned() {
        let mut ws = WorkspaceSlots::default();
        let a = ws.open_result("结果 1").unwrap();
        ws.set_pinned(a, true).unwrap();
        let decision = ws.on_run("结果 2").unwrap();
        let b = match decision {
            RunDecision::Open(id) => id,
            other => panic!("期望新开页，实际 {other:?}"),
        };
        assert_ne!(a, b);
        assert_eq!(ws.result_count(), 2);
        assert_eq!(ws.active_id(), Some(b));
        assert!(ws.get(a).unwrap().pinned);
        assert_eq!(result_titles(&ws), vec!["结果 1", "结果 2"]);
    }

    #[test]
    fn explicit_open_respects_soft_limit() {
        let mut ws = WorkspaceSlots::default();
        for i in 1..=MAX_RESULT_SLOTS {
            assert!(ws.open_result(format!("结果 {i}")).is_ok());
        }
        assert_eq!(ws.result_count(), MAX_RESULT_SLOTS);
        assert_eq!(
            ws.open_result("超限".to_string()),
            Err(SlotError::ResultLimitReached)
        );
        assert_eq!(ws.result_count(), MAX_RESULT_SLOTS);
    }

    #[test]
    fn close_active_activates_neighbor_and_close_output_rejected() {
        let mut ws = WorkspaceSlots::default();
        let out = ws.ensure_output();
        let a = ws.open_result("A").unwrap();
        let b = ws.open_result("B").unwrap();
        assert_eq!(ws.active_id(), Some(b));

        ws.close(b).unwrap();
        assert_eq!(ws.active_id(), Some(a)); // 关活动页激活前一个
        assert_eq!(ws.last_result_id(), Some(a));

        // 输出页不可关
        assert!(matches!(ws.close(out), Err(SlotError::OutputNotClosable)));
        assert!(ws.get(out).is_some());

        // 关闭最后一个结果页后落到输出页
        ws.close(a).unwrap();
        assert_eq!(ws.active_id(), Some(out));
        assert_eq!(ws.last_result_id(), None);
    }

    #[test]
    fn closing_all_results_without_output_leaves_no_active_slot() {
        let mut ws = WorkspaceSlots::default();
        let a = ws.open_result("A").unwrap();
        let b = ws.open_result("B").unwrap();
        ws.close(b).unwrap();
        assert_eq!(ws.active_id(), Some(a));

        // 没有输出槽时关光全部结果：活动槽与最近结果都为空（宿主据此渲染 0 页空态）。
        ws.close(a).unwrap();
        assert_eq!(ws.result_count(), 0);
        assert_eq!(ws.active_id(), None);
        assert_eq!(ws.last_result_id(), None);
    }

    #[test]
    fn close_missing_and_pin_rename_validation() {
        let mut ws = WorkspaceSlots::default();
        let out = ws.ensure_output();
        let a = ws.open_result("A").unwrap();
        ws.close(a).unwrap(); // 先关闭，得到一个确定不存在的 id

        assert!(matches!(ws.close(a), Err(SlotError::NotFound)));
        assert_eq!(ws.set_pinned(a, true), Err(SlotError::NotFound));
        assert_eq!(ws.rename(a, "x"), Err(SlotError::NotFound));

        assert_eq!(ws.set_pinned(out, true), Err(SlotError::InvalidState));
        assert_eq!(ws.rename(out, "输出2"), Err(SlotError::InvalidState));
    }

    #[test]
    fn pin_and_rename_result() {
        let mut ws = WorkspaceSlots::default();
        let a = ws.open_result("旧标题").unwrap();
        ws.set_pinned(a, true).unwrap();
        ws.rename(a, "新标题").unwrap();
        assert!(ws.get(a).unwrap().pinned);
        assert_eq!(ws.get(a).unwrap().title, "新标题");
    }
}
