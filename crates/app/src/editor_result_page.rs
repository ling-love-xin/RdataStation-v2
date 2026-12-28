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

use gpui_kit::component::button::Button;
use gpui_kit::component::dock::{BasePanel, Panel as DockPanel, PanelEvent};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName};
use gpui_kit::Styled as _;
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString,
    WeakEntity, Window,
};
use result_panel::panel::ResultPanel;

use crate::editor_result_view::EditorResultHost;
use crate::editor_workspace::SlotId;

/// 结果页签右键菜单的只读展示快照（Host 从槽位 / 存储 / 该页网格投影，菜单构建不写状态）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PageMenuState {
    /// 该页是否已绑定结果集稳定身份；正常活页在插入 `pages` 前回填为 `Some`，仅装配瞬间为 `None`。
    pub has_set: bool,
    /// 该份结果是否被用户钉住（决定菜单文案与页签图钉）。
    pub pinned: bool,
    /// 该页网格的「分析这份结果集…」入口可用（钩子在 + 视图有行）。
    pub can_analyze: bool,
    /// 该页网格的「进入分析引擎…」入口可用（宿主装口 + 视图有行）。
    pub engine_ready: bool,
}

/// 页签右键菜单动作；点击后交 Host 按被右键的 [`SlotId`] 派发，复用既有 `ResultRequest` 链路。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PageMenuAction {
    Analyze,
    EnterEngine,
    Rename,
    TogglePin,
}

/// 一条菜单项的纯展示规格（渲染层只按规格挂事件，菜单结构可单测）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PageMenuEntry {
    pub action: PageMenuAction,
    pub label: String,
    pub enabled: bool,
    /// 在该项之前插入分隔线（把「分析 / 引擎」组与「重命名 / 钉住」组分开）。
    pub separator_before: bool,
}

/// 由快照推导菜单条目（纯函数）：不可用的分析 / 引擎入口直接不出现，对齐旧 sets 条口径。
pub(crate) fn page_menu_entries(state: PageMenuState) -> Vec<PageMenuEntry> {
    if !state.has_set {
        return Vec::new();
    }
    let mut entries = Vec::new();
    if state.can_analyze {
        entries.push(PageMenuEntry {
            action: PageMenuAction::Analyze,
            label: "分析这份结果集…".to_string(),
            enabled: true,
            separator_before: false,
        });
    }
    if state.engine_ready {
        entries.push(PageMenuEntry {
            action: PageMenuAction::EnterEngine,
            label: "进入分析引擎…".to_string(),
            enabled: true,
            separator_before: false,
        });
    }
    // 重命名 / 钉住对任何已落库结果页可用；若上方有分析组，先插一条分隔。
    entries.push(PageMenuEntry {
        action: PageMenuAction::Rename,
        label: "重命名…".to_string(),
        enabled: true,
        separator_before: !entries.is_empty(),
    });
    entries.push(PageMenuEntry {
        action: PageMenuAction::TogglePin,
        label: if state.pinned {
            "取消钉住".to_string()
        } else {
            "钉住".to_string()
        },
        enabled: true,
        separator_before: false,
    });
    entries
}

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

    /// 结果面板自带工具条 / 状态栏，不要 Dock 再补顶部 8px，避免页签行与工具条之间出现缝隙。
    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }

    /// 页签行右端的日志入口（kit 只渲染当前活动面板的按钮）：结果页活动时可点开日志页；
    /// 有未读错误时按钮前挂主题色警示图标，替代旧独立工具条上的红点。
    fn toolbar_buttons(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<Button>> {
        let host = self.host.upgrade()?;
        let unread = host.read(cx).log_has_unread(cx);
        let host_for_click = self.host.clone();

        let mut button = Button::new("editor-aux-open-log")
            .label("日志")
            .tooltip(if unread {
                "有未读错误，点击查看执行日志"
            } else {
                "打开执行日志（单元输出 / 错误）"
            })
            .on_click(move |_, window, cx| {
                let _ = host_for_click.update(cx, |host, host_cx| {
                    host.ensure_log_page(window, host_cx);
                });
            });
        if unread {
            button = button.icon(
                Icon::new(IconName::TriangleAlert).text_color(cx.theme().colors.danger),
            );
        }
        Some(vec![button])
    }

    /// 页签右键的对象级动作（分析 / 进入分析引擎 / 重命名 / 钉住）。
    ///
    /// Dock 原生菜单会在本钩子返回后自动补分隔线与「缩放 / 关闭 / 关闭其他 / 关闭全部」，
    /// 因此这里不重复提供关闭项。菜单构建只只读 Host 快照；点击时才 `host.update` 派发，
    /// 避免在面板更新栈内同步改 Host。无宿主（裸面板 / 测试）时不追加业务项。
    fn tab_context_menu(
        &mut self,
        menu: PopupMenu,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PopupMenu {
        let Some(host) = self.host.upgrade() else {
            return menu;
        };
        let slot = self.slot;
        let state = {
            let host_ref = host.read(cx);
            host_ref.page_menu_state(slot, cx)
        };
        let entries = page_menu_entries(state);
        if entries.is_empty() {
            return menu;
        }

        let mut menu = menu;
        for entry in entries {
            if entry.separator_before {
                menu = menu.separator();
            }
            let host = host.clone();
            let action = entry.action;
            let label = entry.label;
            menu = menu.item(
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    let _ = host.update(cx, |host, cx| {
                        host.run_page_menu_action(slot, action, window, cx);
                    });
                }),
            );
        }
        menu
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

#[cfg(test)]
mod tests {
    use super::*;

    fn state(has_set: bool) -> PageMenuState {
        PageMenuState {
            has_set,
            pinned: false,
            can_analyze: false,
            engine_ready: false,
        }
    }

    #[test]
    fn empty_when_page_has_no_set() {
        assert!(page_menu_entries(state(false)).is_empty());
    }

    #[test]
    fn rename_and_pin_only_without_analysis_entries() {
        let entries = page_menu_entries(state(true));
        assert_eq!(
            entries.iter().map(|e| e.action).collect::<Vec<_>>(),
            vec![PageMenuAction::Rename, PageMenuAction::TogglePin]
        );
        // 分析 / 引擎组缺失时，重命名是第一项，不应在菜单顶部插分隔。
        assert!(!entries[0].separator_before);
        assert_eq!(entries[1].label, "钉住");
    }

    #[test]
    fn full_menu_order_separator_and_pin_label() {
        let mut s = state(true);
        s.can_analyze = true;
        s.engine_ready = true;
        let entries = page_menu_entries(s);
        assert_eq!(
            entries.iter().map(|e| e.action).collect::<Vec<_>>(),
            vec![
                PageMenuAction::Analyze,
                PageMenuAction::EnterEngine,
                PageMenuAction::Rename,
                PageMenuAction::TogglePin,
            ]
        );
        assert!(!entries[0].separator_before);
        assert!(!entries[1].separator_before);
        assert!(entries[2].separator_before, "重命名前分隔分析组");
        assert!(!entries[3].separator_before);
    }

    #[test]
    fn pinned_flips_toggle_label() {
        let mut s = state(true);
        s.pinned = true;
        let entries = page_menu_entries(s);
        assert_eq!(entries.last().unwrap().label, "取消钉住");
    }

    #[test]
    fn engine_only_still_separates_before_rename() {
        let mut s = state(true);
        s.engine_ready = true;
        let entries = page_menu_entries(s);
        assert_eq!(
            entries.iter().map(|e| e.action).collect::<Vec<_>>(),
            vec![
                PageMenuAction::EnterEngine,
                PageMenuAction::Rename,
                PageMenuAction::TogglePin,
            ]
        );
        assert!(entries[1].separator_before);
    }
}
