//! 责任: 刀3a 内层 Dock「结果页」适配器——把既有 `Entity<ResultPanel>`（表格内核 +
//!       数据槽 + 右栏 + 结果状态栏）包装成 gpui-kit 可挂载的 dock 面板实体。
//!
//! 边界:
//! - 不重写结果表格：渲染原样转发 `ResultPanel::render(&App) -> AnyElement`。`ResultPanel`
//!   未实现标准 [`Render`]（自定义 `render(&self, cx)` 由宿主手动调用，见
//!   `result_panel/src/panel/mod.rs` 头注），因此必须经本适配器进入 Dock；
//! - 不持有执行 / 存储 / 动作队列状态：这些仍归 `EditorResultHost` 与 `EditorResultStore`，
//!   本类型只做 dock 契约（名称 / 页签标题 / 可关闭 / 焦点 / 渲染 / 切页与移除信号转发）；
//! - 一个适配器实体对应一个结果槽（刀3b 起每页保留一个活的 `ResultPanel`）。内层 Dock 纯内存、
//!   不接布局持久化，[`ResultPagePanel::panel_name`] 仅用于调试与 registry 标识，不参与外层
//!   `editor` 面板的布局存档；
//! - 切页事件经 [`ResultPagePanel::set_active`] 转发给宿主；移除事件经共享队列
//!   [`ResultPagePanel::removed_slots`] 回传，避免在 Dock / 面板事件栈内重入宿主实体。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::dock::{BasePanel, Panel as DockPanel, PanelEvent};
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString,
    WeakEntity, Window,
};
use result_panel::panel::ResultPanel;

use crate::editor_result_view::EditorResultHost;
use crate::editor_workspace::SlotId;

/// 内层 Dock 中的一个结果页：持有表格内核实体并转发 dock 面板契约。
pub struct ResultPagePanel {
    /// 被包装的结果面板（表格 / 右栏 / 状态栏内核，生命周期与 Host 一致）。
    panel: Entity<ResultPanel>,
    /// Dock 页签短名（结果集名 / 槽位标题；随活动结果集与重命名刷新）。
    tab_name: SharedString,
    /// 是否允许从 Dock 页签 ✕ 关闭。结果页恒为 `true`；未来累积输出页可传 `false`。
    closable: bool,
    /// 所属结果区宿主（切页回调转发用）；弱引用避免页面反向延长宿主生命周期。
    host: WeakEntity<EditorResultHost>,
    /// 本页对应的工作区槽位身份（切页 / 移除时让宿主对齐 `WorkspaceSlots` 与 `ResultStore`）。
    slot: SlotId,
    /// Dock 摘除信号队列（与 Host 共享同一个 `Rc<RefCell<..>>`）。
    ///
    /// 为什么不直接 `host.update`：Dock ✕ 与程序化 `remove_panel` 都可能在 Host 实体更新
    /// 闭包内**同步**触发 `on_removed`，此时再 `host.update` 同一实体会重入 panic；只写共享
    /// 队列，由 Host 在下一帧 `render` / `refresh` 开头统一回收，任何调用栈都安全。
    removed_slots: Rc<RefCell<Vec<SlotId>>>,
}

impl ResultPagePanel {
    /// 包装一个已构造的结果面板；`tab_name` 为初始页签标题，`closable` 控制页签 ✕，
    /// `host` / `slot` 用于把 Dock 切页事件转发回宿主，`removed_slots` 承接摘除信号。
    pub fn new(
        panel: Entity<ResultPanel>,
        tab_name: impl Into<SharedString>,
        closable: bool,
        host: WeakEntity<EditorResultHost>,
        slot: SlotId,
        removed_slots: Rc<RefCell<Vec<SlotId>>>,
    ) -> Self {
        Self {
            panel,
            tab_name: tab_name.into(),
            closable,
            host,
            slot,
            removed_slots,
        }
    }

    /// 内部结果面板实体（Host 装配 / 动作排空 / 测试断言使用）。
    pub fn result_panel(&self) -> &Entity<ResultPanel> {
        &self.panel
    }

    /// 更新页签标题并请求重绘（结果集重命名 / 切换活动槽时调用）。
    pub fn set_tab_name(&mut self, name: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.tab_name = name.into();
        cx.notify();
    }
}

impl BasePanel for ResultPagePanel {
    fn panel_name(&self) -> &'static str {
        // 内层 Dock 不持久化，该名只作 registry / 调试稳定标识；勿与外层 "editor" 混用。
        "editor-result-page"
    }

    fn closable(&self, _cx: &App) -> bool {
        self.closable
    }

    /// Dock 把本页切为前台标签时（边沿通知，仅一次）转发宿主做槽位 / 存储 / 投影对齐。
    ///
    /// 只处理 `active == true`：切走时无需同步，宿主以新活动页为准；面板被移除时
    /// Dock 不发 `false`，而是发 [`Self::on_removed`]。
    ///
    /// 重入约束：当前正持有本面板的更新上下文，因此只能 `update` **另一个实体**
    /// （`EditorResultHost`），宿主内部不得再 `update` 本面板，否则触发同实体重入 panic。
    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !active {
            return;
        }
        let slot = self.slot;
        if let Some(host) = self.host.upgrade() {
            host.update(cx, |host, host_cx| {
                host.on_dock_page_activated(slot, window, host_cx);
            });
        }
    }

    /// Dock 把本页彻底摘除（点 ✕ / 右键关闭 / 关闭其他 / 关闭全部 / 程序化 `remove_panel`
    /// / 布局重置）后回调。
    ///
    /// 这里**只**把槽位写入共享队列：当前仍在本面板实体的更新上下文内，不能在此 drop
    /// Host 的 `pages`（其中持有本实体句柄）或回调 Host 实体；真正的模型 / 存储 / 实体回收
    /// 由 Host 在 `render` / `refresh` 开头的 `flush_removed_pages` 统一完成。
    fn on_removed(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        let mut queue = self.removed_slots.borrow_mut();
        if !queue.contains(&self.slot) {
            queue.push(self.slot);
        }
    }
}

impl DockPanel for ResultPagePanel {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(self.tab_name.clone())
    }
}

impl EventEmitter<PanelEvent> for ResultPagePanel {}

impl Focusable for ResultPagePanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        // 焦点落到 ResultPanel 自身的根句柄，保证网格键盘导航与面板级键位不中断。
        self.panel.read(cx).focus_handle()
    }
}

impl Render for ResultPagePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 转发到 ResultPanel 的自定义纯读渲染（返回 AnyElement，本身即 IntoElement）。
        self.panel.read(cx).render(cx)
    }
}
