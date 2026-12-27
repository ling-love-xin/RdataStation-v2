//! 责任: 刀3a 内层 Dock「结果页」适配器——把既有 `Entity<ResultPanel>`（表格内核 +
//!       数据槽 + 右栏 + 结果状态栏）包装成 gpui-kit 可挂载的 dock 面板实体。
//!
//! 边界:
//! - 不重写结果表格：渲染原样转发 `ResultPanel::render(&App) -> AnyElement`。`ResultPanel`
//!   未实现标准 [`Render`]（自定义 `render(&self, cx)` 由宿主手动调用，见
//!   `result_panel/src/panel/mod.rs` 头注），因此必须经本适配器进入 Dock；
//! - 不持有执行 / 存储 / 动作队列状态：这些仍归 `EditorResultHost` 与 `EditorResultStore`，
//!   本类型只做 dock 契约（名称 / 页签标题 / 可关闭 / 焦点 / 渲染）转发；
//! - 一个适配器实体对应一个结果槽（刀3b 起每页保留一个活的 `ResultPanel`）。内层 Dock 纯内存、
//!   不接布局持久化，[`ResultPagePanel::panel_name`] 仅用于调试与 registry 标识，不参与外层
//!   `editor` 面板的布局存档。

use gpui_kit::component::dock::{BasePanel, Panel as DockPanel, PanelEvent};
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString,
    Window,
};
use result_panel::panel::ResultPanel;

/// 内层 Dock 中的一个结果页：持有表格内核实体并转发 dock 面板契约。
pub struct ResultPagePanel {
    /// 被包装的结果面板（表格 / 右栏 / 状态栏内核，生命周期与 Host 一致）。
    panel: Entity<ResultPanel>,
    /// Dock 页签短名（结果集名 / 槽位标题；刀3b 随活动结果集与重命名刷新）。
    tab_name: SharedString,
    /// 是否允许从 Dock 页签 ✕ 关闭。
    ///
    /// 刀3a 单页阶段传 `false`：Dock 摘除后的槽位 / 存储 / 下半显隐清理在刀3b/刀5 才接通，
    /// 先隐藏 ✕ 避免出现「页签关了但宿主状态没清」的不一致；刀3b 多结果页按槽位开放。
    closable: bool,
}

impl ResultPagePanel {
    /// 包装一个已构造的结果面板；`tab_name` 为初始页签标题，`closable` 控制页签 ✕。
    pub fn new(
        panel: Entity<ResultPanel>,
        tab_name: impl Into<SharedString>,
        closable: bool,
    ) -> Self {
        Self {
            panel,
            tab_name: tab_name.into(),
            closable,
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
