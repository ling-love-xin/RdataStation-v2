// 责任: 文档结果工作区的内层 Dock 容器（刀2，W2 落点）——持有一个真实 gpui-kit
//       `DockArea` 与 `SlotId → PanelId` 映射，封装页面挂载 / 选中 / 摘除 / 嵌入；
//       不认识 ResultPanel、不碰执行与存储，具体页面实体由 app 适配器（刀3/刀4）注入。
//
// 边界：
//   - 每个编辑器 Tab（一个 DocumentId）持有一份 [`WorkspaceDock`]，关 Tab 随宿主一起销毁；
//   - 纯内存：构造只让 `DockArea::new` 初始化进程内空的 `PanelRegistry`，不调用
//     `register_panel`、不 `dump/load` 布局，因此没有跨重启持久化（列偏好走既有通道，不在此）；
//   - 槽位的业务状态（顺序 / 活动 / 钉住 / 替换决策）唯一事实源是 [`WorkspaceSlots`]，
//     本结构只维护 Dock 身份映射与视图操作，不另存一份活动槽；
//   - Dock 标签 ✕ 由 Dock 内部摘除面板时，容器映射不会自动清理；刀3 接线面板
//     `on_removed` / Dock 事件后调用 [`WorkspaceDock::forget_slot`] 回收映射。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::component::dock::{
    DockArea, DockPlacement, DockSkin, Panel as DockPanel, PanelId, panel_handle,
};
use gpui_kit::{App, Entity, Window};
use settings::SettingsService;
use workbench_shell::dock_chrome::{apply_dock_chrome, tab_variant_from_setting};

use super::slot::SlotId;

/// 内层 DockArea 的实例序号：仅用于生成可调试的唯一 area id（不参与持久化）。
static NEXT_DOCK_SEQ: AtomicU64 = AtomicU64::new(1);

/// 一个文档结果工作区的内层 Dock 容器。
///
/// 它是普通 Rust 结构（不是 GPUI Entity）：真正的 Dock 容器是其持有的
/// [`Entity<DockArea>`]，由文档宿主在渲染时嵌入下半区；容器自身只保存映射与操作句柄。
pub struct WorkspaceDock {
    area: Entity<DockArea>,
    slot_to_panel: HashMap<SlotId, PanelId>,
    panel_to_slot: HashMap<PanelId, SlotId>,
}

impl WorkspaceDock {
    /// 构造内层 DockArea 并安装统一皮肤。
    ///
    /// 第一版只承诺中央区多页签的切换 / 关闭 / 重排，因此：
    /// - 显示每个页签的关闭按钮；结果页与两类辅助页均可关，关闭语义由宿主区分（结果页删内核
    ///   `SetId`，辅助页只隐藏页签、保留文档级累积数据，可经工具条再开重挂）；
    /// - 隐藏 Dock 折叠按钮（不提供左右下 Dock 与折叠入口，避免覆盖编辑器状态栏）。
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let seq = NEXT_DOCK_SEQ.fetch_add(1, Ordering::Relaxed);
        let area_id = format!("doc-result-workspace-{seq}");
        let (area, skin) = DockSkin::dock_area(area_id, Some(1), window, cx);
        // 与中央工作台 DockArea 同一套标签栏 chrome（#39）：关闭钮可见、折叠钮隐藏，
        // 变体 / 最大宽度跟随外观设置。设置先在块内取出（`SettingsService::get` 借 cx），
        // 块结束后再可变借用 cx 应用皮肤，避免与下方 `area.update(cx, ..)` 借用冲突。
        let (variant, tab_bar_max_width) = {
            let appearance = &SettingsService::get(cx).appearance;
            (
                tab_variant_from_setting(&appearance.tab_bar_variant),
                appearance.tab_bar_max_width,
            )
        };
        apply_dock_chrome(skin.as_ref(), variant, tab_bar_max_width, cx);
        // 允许中央区关闭最后一个页签。gpui-kit 默认 `center_emptiable=false`，
        // `TabGroup::is_removable` 对「组内最后一个面板」直接返回 false，`close_panel`
        // 静默 return，真机表现为最后一个页签的 ✕ 点了没反应。本宿主在结果页与日志页都为空时
        // 自绘纯编辑区空态（见 `EditorResultHost::render` 的双空分支），正是该开关注释所说的
        // “host draws its own empty state” 场景；Dock 停靠区（左右下）仍受默认保护，不受影响。
        area.update(cx, |area, area_cx| {
            area.set_center_emptiable(true, window, area_cx);
        });
        Self {
            area,
            slot_to_panel: HashMap::new(),
            panel_to_slot: HashMap::new(),
        }
    }

    /// 内层 DockArea 实体，供宿主下半区嵌入（`Entity<DockArea>` 自身实现 `Render`）。
    pub fn area(&self) -> Entity<DockArea> {
        self.area.clone()
    }

    /// 已挂载页面数（等于槽位映射数；Dock 内面板数与之保持一致）。
    pub fn len(&self) -> usize {
        self.slot_to_panel.len()
    }

    /// 是否没有任何页面。
    pub fn is_empty(&self) -> bool {
        self.slot_to_panel.is_empty()
    }

    /// 槽位是否已绑定页面。
    pub fn contains_slot(&self, slot: SlotId) -> bool {
        self.slot_to_panel.contains_key(&slot)
    }

    /// 槽位对应的 Dock 面板身份。
    pub fn panel_id(&self, slot: SlotId) -> Option<PanelId> {
        self.slot_to_panel.get(&slot).copied()
    }

    /// Dock 面板身份反查槽位。
    pub fn slot_of_panel(&self, panel: PanelId) -> Option<SlotId> {
        self.panel_to_slot.get(&panel).copied()
    }

    /// 当前全部槽位（顺序不保证，调用方需要页签顺序时读 `WorkspaceSlots`）。
    pub fn slots(&self) -> Vec<SlotId> {
        self.slot_to_panel.keys().copied().collect()
    }

    /// 把一个页面实体挂到中央标签组并绑定槽位。
    ///
    /// 幂等：同一 `PanelId` 已在 Dock 中时不重复注册（`add_panel_view` 本身不查重，
    /// 见外层 gateway 的同名教训），只切到该页。一个 `SlotId` 同一时刻只绑定一个活页面；
    /// 重挂同一槽位前应先 [`Self::remove_page`] 或传入同一实体。
    pub fn attach_page<P: DockPanel>(
        &mut self,
        slot: SlotId,
        page: Entity<P>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let handle = panel_handle(page);
        let panel_id = handle.panel_id(cx);
        let already_docked = self.area.read(cx).panel(panel_id).is_some();

        self.area.update(cx, |area, area_cx| {
            if !already_docked {
                area.add_panel_view(handle, DockPlacement::Center, None, window, area_cx);
            }
            area.select_panel(panel_id, window, area_cx);
        });

        self.map(slot, panel_id);
    }

    /// 选中槽位对应的页签；槽位未挂载时静默跳过（调用方通常先保证页面存在）。
    pub fn select_slot(&mut self, slot: SlotId, window: &mut Window, cx: &mut App) {
        if let Some(panel_id) = self.panel_id(slot) {
            self.area.update(cx, |area, area_cx| {
                area.select_panel(panel_id, window, area_cx);
            });
        }
    }

    /// 从 Dock 摘除具体页面实体并清除槽位映射。
    ///
    /// 必须传与挂载时相同的 `Entity<P>`：Dock 公开的按 id 移除入口是泛型
    /// `remove_panel::<P>`，按 `PanelId` 的移除方法为 crate 私有。
    pub fn remove_page<P: DockPanel>(
        &mut self,
        slot: SlotId,
        page: Entity<P>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.area.update(cx, |area, area_cx| {
            area.remove_panel(page, window, area_cx);
        });
        self.unmap_slot(slot);
    }

    /// 仅清除槽位映射，不操作 Dock。
    ///
    /// 用于 Dock 标签 ✕ 或面板 `on_removed` 已把页面摘除后的映射回收；
    /// 程序化关闭请走 [`Self::remove_page`]，避免 Dock 与映射不一致。
    pub fn forget_slot(&mut self, slot: SlotId) {
        self.unmap_slot(slot);
    }

    /// 建立槽位 ↔ 面板双向映射；若槽位此前绑定过另一个面板，先清旧反向映射。
    fn map(&mut self, slot: SlotId, panel_id: PanelId) {
        if let Some(old_panel) = self.slot_to_panel.insert(slot, panel_id)
            && old_panel != panel_id
        {
            self.panel_to_slot.remove(&old_panel);
        }
        self.panel_to_slot.insert(panel_id, slot);
    }

    /// 移除槽位的双向映射。
    fn unmap_slot(&mut self, slot: SlotId) {
        if let Some(panel_id) = self.slot_to_panel.remove(&slot) {
            self.panel_to_slot.remove(&panel_id);
        }
    }
}
