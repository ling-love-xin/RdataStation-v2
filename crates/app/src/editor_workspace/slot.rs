// 责任: 文档结果工作区的槽位纯模型——槽身份、类型、顺序、活动状态，以及显式新增、激活、
//       关闭等结构操作；不持有 GPUI 实体、不碰执行与存储，所有副作用（建/销页面、刷新网格、
//       取消查询）由 app 适配器执行。
//
// 边界：
//   - [`SlotId`] 是进程内单调不透明身份，不用 Vec 下标当身份（关闭/重排后下标会漂移）；
//   - 每个编辑器 Tab（一个 DocumentId）持有一份 [`WorkspaceSlots`]；输出槽全局唯一（方案甲的
//     累积输出页），结果槽可多开，受 [`MAX_RESULT_SLOTS`] 软上限保护（只提示、不自动淘汰）；
//   - 重跑替换 / 钉住新开的口径 A 由 app 宿主结合 `ResultStore` 决策（钉住权威在存储条目），
//     本模型只维护槽位结构与活动页，不做替换决策、不保存钉住标记；也不创建 Dock 面板。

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
    pub active: bool,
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
            active: true,
        };
        self.slots.insert(id, state);
        self.order.push(id);
        self.active = Some(id);
        Ok(id)
    }

    /// 激活指定槽位。
    pub fn activate(&mut self, id: SlotId) -> Result<(), SlotError> {
        if !self.slots.contains_key(&id) {
            return Err(SlotError::NotFound);
        }
        self.set_active_flag(self.active, false);
        if let Some(state) = self.slots.get_mut(&id) {
            state.active = true;
        }
        self.active = Some(id);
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
        assert_eq!(ws.result_count(), 2);
        let order: Vec<SlotId> = ws.slots().map(|s| s.id).collect();
        assert_eq!(order, vec![out, a, b]);
        assert!(!ws.get(a).unwrap().active);
        assert!(ws.get(b).unwrap().active);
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

        // 输出页不可关
        assert!(matches!(ws.close(out), Err(SlotError::OutputNotClosable)));
        assert!(ws.get(out).is_some());

        // 关闭最后一个结果页后落到输出页
        ws.close(a).unwrap();
        assert_eq!(ws.active_id(), Some(out));
    }

    #[test]
    fn closing_all_results_without_output_leaves_no_active_slot() {
        let mut ws = WorkspaceSlots::default();
        let a = ws.open_result("A").unwrap();
        let b = ws.open_result("B").unwrap();
        ws.close(b).unwrap();
        assert_eq!(ws.active_id(), Some(a));

        // 没有输出槽时关光全部结果：活动槽为空（宿主据此渲染 0 页空态）。
        ws.close(a).unwrap();
        assert_eq!(ws.result_count(), 0);
        assert_eq!(ws.active_id(), None);
    }

    #[test]
    fn close_missing_id_is_rejected() {
        let mut ws = WorkspaceSlots::default();
        let a = ws.open_result("A").unwrap();
        ws.close(a).unwrap(); // 先关闭，得到一个确定不存在的 id

        assert!(matches!(ws.close(a), Err(SlotError::NotFound)));
    }
}
