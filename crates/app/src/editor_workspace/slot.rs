// 责任: 文档结果工作区的槽位纯模型——槽身份、类型、顺序、活动状态，以及显式新增、激活、
//       关闭等结构操作；不持有 GPUI 实体、不碰执行与存储，所有副作用（建/销页面、刷新网格、
//       取消查询、保留/删除内核数据）由 app 适配器执行。
//
// 边界：
//   - [`SlotId`] 是进程内单调不透明身份，不用 Vec 下标当身份（关闭/重排后下标会漂移）；
//   - 每个编辑器 Tab（一个 DocumentId）持有一份 [`WorkspaceSlots`]：结果槽可多开，受
//     [`MAX_RESULT_SLOTS`] 软上限保护（只提示、不自动淘汰）；另有两类**辅助页**
//     （[`AuxKind::Cells`] 单元输出、[`AuxKind::Log`] 日志），每类同时最多一个页签；
//   - 辅助页**可关闭**：关闭只移除槽位与 Dock 页签（释放视图实体/订阅），文档级累积内核
//     （`OutputLog` / `CellOutputs`）保留在 app store，工具条再开时经 [`WorkspaceSlots::ensure_aux`]
//     拿到**新的 [`SlotId`]** 并重挂同一内核；结果页则是“页即数据”，关闭由宿主删对应 `SetId`；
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

/// 槽位种类：多开的结果页，以及两类可关的文档级辅助页。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    Result,
    /// 分析 / 可运行文本的单元格输出（cells）页。
    Cells,
    /// 累积执行日志页（一份 `OutputLog` + `source` 区分来源）。
    Log,
}

impl SlotKind {
    /// 是否为可关闭且“关页保留内核数据”的辅助页。
    pub fn is_aux(self) -> bool {
        matches!(self, SlotKind::Cells | SlotKind::Log)
    }

    /// 辅助页对应的分类；结果页返回 `None`。
    pub fn aux_kind(self) -> Option<AuxKind> {
        match self {
            SlotKind::Cells => Some(AuxKind::Cells),
            SlotKind::Log => Some(AuxKind::Log),
            SlotKind::Result => None,
        }
    }
}

/// 辅助页分类（每类同时最多一个打开的页签），作为 [`WorkspaceSlots::aux`] 的键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuxKind {
    /// 单元输出（cells）。
    Cells,
    /// 执行日志。
    Log,
}

impl AuxKind {
    /// 页签标题（渲染出口直接使用；如需 i18n 由视图层包 `tr`）。
    pub fn title(self) -> &'static str {
        match self {
            AuxKind::Cells => "单元输出",
            AuxKind::Log => "日志",
        }
    }

    pub fn slot_kind(self) -> SlotKind {
        match self {
            AuxKind::Cells => SlotKind::Cells,
            AuxKind::Log => SlotKind::Log,
        }
    }
}

/// 失败回执到达时，日志页的打开 / 切换策略（刀 4 折中口径，纯决策，不碰 GPUI 与存储）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureRoute {
    /// 正在看结果网格：不抢切页，仅让日志页签亮未读错误徽标（日志仍追加，由用户点开）。
    AlertLogOnly,
    /// 没有可见结果网格（空态，或活动页是日志 / 单元输出等辅助页）：自动打开日志页并切过去。
    OpenLog,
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
    /// 结果页数量达到软上限。
    ResultLimitReached,
}

/// 一个文档工作区的槽位集合与活动状态（纯内存，关 Tab 即丢弃，不做布局持久化）。
#[derive(Debug, Default)]
pub struct WorkspaceSlots {
    /// 页签顺序（含打开的辅助页），与 `slots` 保持一致。
    order: Vec<SlotId>,
    slots: HashMap<SlotId, SlotState>,
    active: Option<SlotId>,
    /// 当前打开的辅助页：分类 → 槽 id；辅助页关闭后移除，再开分配新 id。
    aux: HashMap<AuxKind, SlotId>,
}

impl WorkspaceSlots {
    /// 确保某类辅助页存在并返回其槽 id；同类页签已打开时幂等返回原 id。
    ///
    /// 首次创建且工作区还没有活动页时激活它；已有活动页（如正在看结果网格）时不抢活动，
    /// 是否自动切页由宿主的失败路由策略显式调用 [`Self::activate`] 决定。
    pub fn ensure_aux(&mut self, aux: AuxKind) -> SlotId {
        if let Some(id) = self.aux.get(&aux) {
            if self.slots.contains_key(id) {
                return *id;
            }
        }
        let id = SlotId::next();
        let state = SlotState {
            id,
            kind: aux.slot_kind(),
            title: aux.title().to_string(),
            active: self.active.is_none(),
        };
        if state.active {
            self.active = Some(id);
        }
        self.slots.insert(id, state);
        self.order.push(id);
        self.aux.insert(aux, id);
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

    /// 关闭一个槽位（结果页与辅助页都可关）。关闭活动槽时自动激活相邻页签。
    ///
    /// 返回被移除的槽状态，供适配器释放对应页面实体与订阅；辅助页关闭时同步清掉
    /// [`Self::aux`] 映射（内核数据不在此删除，由文档 store 保留）。
    pub fn close(&mut self, id: SlotId) -> Result<SlotState, SlotError> {
        let state = self.slots.get(&id).cloned().ok_or(SlotError::NotFound)?;

        self.slots.remove(&id);
        if let Some(aux) = state.kind.aux_kind() {
            if self.aux.get(&aux) == Some(&id) {
                self.aux.remove(&aux);
            }
        }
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

    /// 当前活动页的种类（无页签时 `None`）；宿主据此做失败是否抢切日志的纯策略判定。
    pub fn active_kind(&self) -> Option<SlotKind> {
        self.active
            .and_then(|id| self.slots.get(&id).map(|s| s.kind))
    }

    /// 失败回执的切页策略：活动页是**有内容的**结果网格时只告警、不抢切；其余情况
    /// （无活动页 / 辅助页 / 活动结果页没有可见网格，如 0 行结果）自动打开并切换到日志页。
    /// 是否真的建页、亮徽标由 app 宿主执行，本方法只给决策。
    ///
    /// `active_result_has_content` 由宿主按活动结果页 `ResultPanel::has_content` 传入：
    /// 结果槽虽在 [`SlotKind::Result`] 种类上，但没有可见网格时按「无可见结果网格」处理。
    pub fn failure_route(&self, active_result_has_content: bool) -> FailureRoute {
        match (self.active_kind(), active_result_has_content) {
            (Some(SlotKind::Result), true) => FailureRoute::AlertLogOnly,
            _ => FailureRoute::OpenLog,
        }
    }

    /// 某类辅助页当前打开的槽 id；已关闭（或从未打开）时为 `None`。
    pub fn aux_id(&self, aux: AuxKind) -> Option<SlotId> {
        self.aux
            .get(&aux)
            .copied()
            .filter(|id| self.slots.contains_key(id))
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
        assert_eq!(ws.active_kind(), None);
        assert_eq!(ws.aux_id(AuxKind::Log), None);
        assert_eq!(ws.aux_id(AuxKind::Cells), None);
        assert_eq!(ws.result_count(), 0);
    }

    #[test]
    fn aux_slot_is_unique_per_kind_and_activates_when_empty() {
        let mut ws = WorkspaceSlots::default();
        let log = ws.ensure_aux(AuxKind::Log);
        assert_eq!(ws.aux_id(AuxKind::Log), Some(log));
        assert_eq!(ws.active_id(), Some(log), "空工作区首个辅助页激活");
        assert_eq!(ws.ensure_aux(AuxKind::Log), log, "同类辅助槽幂等唯一");

        // 已有活动日志页时再开 cells：不抢活动，两类槽并存。
        let cells = ws.ensure_aux(AuxKind::Cells);
        assert_ne!(cells, log);
        assert_eq!(ws.aux_id(AuxKind::Cells), Some(cells));
        assert_eq!(ws.active_id(), Some(log), "非空时新建辅助页不抢活动");
        assert_eq!(ws.slots().count(), 2);
    }

    #[test]
    fn open_result_activates_and_orders() {
        let mut ws = WorkspaceSlots::default();
        let log = ws.ensure_aux(AuxKind::Log);
        let a = ws.open_result("结果 1").unwrap();
        let b = ws.open_result("结果 2").unwrap();
        assert_eq!(ws.active_id(), Some(b));
        assert_eq!(ws.result_count(), 2);
        let order: Vec<SlotId> = ws.slots().map(|s| s.id).collect();
        assert_eq!(order, vec![log, a, b]);
        assert!(!ws.get(a).unwrap().active);
        assert!(ws.get(b).unwrap().active);
        assert_eq!(ws.active_kind(), Some(SlotKind::Result));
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
    fn close_active_activates_neighbor_and_falls_back_to_aux() {
        let mut ws = WorkspaceSlots::default();
        let log = ws.ensure_aux(AuxKind::Log);
        let a = ws.open_result("A").unwrap();
        let b = ws.open_result("B").unwrap();
        assert_eq!(ws.active_id(), Some(b));

        ws.close(b).unwrap();
        assert_eq!(ws.active_id(), Some(a), "关活动页激活前一个结果页");

        // 关闭最后一个结果页：相邻的日志辅助页接管活动。
        ws.close(a).unwrap();
        assert_eq!(ws.result_count(), 0);
        assert_eq!(ws.active_id(), Some(log));
        assert_eq!(ws.active_kind(), Some(SlotKind::Log));
    }

    #[test]
    fn aux_slots_are_closable_and_reopen_with_new_id() {
        let mut ws = WorkspaceSlots::default();
        let log = ws.ensure_aux(AuxKind::Log);
        let cells = ws.ensure_aux(AuxKind::Cells);

        // 辅助页可关（旧模型拒绝关闭唯一输出槽，新口径允许隐藏）。
        let removed = ws.close(log).unwrap();
        assert_eq!(removed.kind, SlotKind::Log);
        assert_eq!(ws.aux_id(AuxKind::Log), None, "关闭即清除当前槽映射");
        assert!(ws.get(log).is_none());
        assert_eq!(ws.aux_id(AuxKind::Cells), Some(cells), "cells 不受影响");

        // 再开得到新 SlotId（旧 id 已销毁）；内核数据保留由文档 store 负责，模型不持有。
        let log2 = ws.ensure_aux(AuxKind::Log);
        assert_ne!(log2, log);
        assert_eq!(ws.aux_id(AuxKind::Log), Some(log2));
        assert_eq!(ws.slots().count(), 2, "cells + 新日志槽");

        ws.close(cells).unwrap();
        assert_eq!(ws.aux_id(AuxKind::Cells), None);
        let cells2 = ws.ensure_aux(AuxKind::Cells);
        assert_ne!(cells2, cells);
    }

    #[test]
    fn closing_all_results_without_aux_leaves_no_active_slot() {
        let mut ws = WorkspaceSlots::default();
        let a = ws.open_result("A").unwrap();
        let b = ws.open_result("B").unwrap();
        ws.close(b).unwrap();
        assert_eq!(ws.active_id(), Some(a));

        // 没有辅助槽时关光全部结果：活动槽为空（宿主据此渲染 0 页空态）。
        ws.close(a).unwrap();
        assert_eq!(ws.result_count(), 0);
        assert_eq!(ws.active_id(), None);
        assert_eq!(ws.active_kind(), None);
    }

    #[test]
    fn active_kind_distinguishes_result_and_aux() {
        let mut ws = WorkspaceSlots::default();
        assert_eq!(ws.active_kind(), None);

        let log = ws.ensure_aux(AuxKind::Log); // 空时激活日志
        assert_eq!(ws.active_kind(), Some(SlotKind::Log));

        ws.open_result("R").unwrap();
        assert_eq!(ws.active_kind(), Some(SlotKind::Result));

        ws.activate(log).unwrap();
        assert_eq!(ws.active_kind(), Some(SlotKind::Log));
    }

    #[test]
    fn failure_route_depends_on_active_page_and_content() {
        let mut ws = WorkspaceSlots::default();
        // 空态：自动开日志。
        assert_eq!(ws.failure_route(false), FailureRoute::OpenLog);

        let log = ws.ensure_aux(AuxKind::Log); // 空时激活日志
        assert_eq!(
            ws.failure_route(false),
            FailureRoute::OpenLog,
            "停在日志页也走打开（幂等激活同一页）"
        );

        ws.open_result("R").unwrap();
        // 活动结果槽但没有可见网格（如 0 行结果 / 装配瞬间）：按空态自动开日志。
        assert_eq!(
            ws.failure_route(false),
            FailureRoute::OpenLog,
            "无内容结果页不算正在看网格"
        );
        // 活动结果页已有网格内容：不抢切，仅亮错误徽标。
        assert_eq!(
            ws.failure_route(true),
            FailureRoute::AlertLogOnly,
            "正在看结果网格时不抢切，仅亮错误徽标"
        );

        ws.activate(log).unwrap();
        assert_eq!(
            ws.failure_route(false),
            FailureRoute::OpenLog,
            "切回辅助页后恢复自动打开"
        );
    }

    #[test]
    fn close_missing_id_is_rejected() {
        let mut ws = WorkspaceSlots::default();
        let a = ws.open_result("A").unwrap();
        ws.close(a).unwrap(); // 先关闭，得到一个确定不存在的 id

        assert!(matches!(ws.close(a), Err(SlotError::NotFound)));
    }
}
