// 责任: 刀2 `WorkspaceDock` 内层 Dock 容器的集成测试——页面挂载 / 选中 / 摘除、
//       同一 PanelId 重复挂载幂等、SlotId↔PanelId 双向映射与空态；
//       不涉及具体结果表格（刀3），也不验证布局持久化（工作区本就不接持久化）。

use gpui_kit::component::Root;
use gpui_kit::component::dock::{BasePanel, DockPlacement, Panel as DockPanel, PanelEvent};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement as _, Render, SharedString, TestAppContext, Window, div,
};
use rds_app::editor_workspace::{SlotId, WorkspaceDock};

/// 窗口宿主占位视图：只为 `add_window_view` 提供一个真实 `Window` 与 `VisualTestContext`。
struct Blank;

impl Render for Blank {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// 最小 Dock 面板：只实现 dock 契约与绘制，用于验证容器装配，不承载业务。
struct ProbePage {
    focus_handle: FocusHandle,
    tab_name: SharedString,
    closable: bool,
}

impl ProbePage {
    fn new(tab_name: &str, closable: bool, cx: &mut App) -> Entity<Self> {
        let tab_name = SharedString::from(tab_name.to_string());
        cx.new(|cx| Self {
            focus_handle: cx.focus_handle(),
            tab_name,
            closable,
        })
    }
}

impl BasePanel for ProbePage {
    fn panel_name(&self) -> &'static str {
        "editor-workspace-probe"
    }

    fn closable(&self, _cx: &App) -> bool {
        self.closable
    }
}

impl DockPanel for ProbePage {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(self.tab_name.clone())
    }
}

impl EventEmitter<PanelEvent> for ProbePage {}

impl Focusable for ProbePage {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ProbePage {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child(self.tab_name.clone())
    }
}

#[gpui_kit::test]
fn dock_attaches_selects_and_removes_pages(cx: &mut TestAppContext) {
    // #39-a 起 `WorkspaceDock::new` 经 `SettingsService::get` 读标签栏外观；容器测试先摆一份
    // 默认全局 Settings（与 editor_gateway / editor_exec_pump 夹具同口径），否则 `cx.global` panic。
    cx.update(|cx| {
        if !cx.has_global::<settings::model::Settings>() {
            cx.set_global(settings::model::Settings::default());
        }
    });
    // `TestAppContext::update` 只给 `&mut App`；带 `Window` 的两参 `update(|window, cx| ..)`
    // 由 `add_window_view` 返回的 `VisualTestContext` 提供（与 editor_gateway 测试同模式）。
    let (_, cx) = cx.add_window_view(|window, cx| Root::new(cx.new(|_| Blank), window, cx));

    let mut dock = cx.update(|window, cx| WorkspaceDock::new(window, cx));
    assert!(dock.is_empty());
    assert_eq!(dock.len(), 0);

    // 第一页（结果页，可关闭）。
    let slot1 = SlotId::from_raw(9001);
    let page1 = cx.update(|_, cx| ProbePage::new("结果一", true, cx));
    cx.update(|window, cx| dock.attach_page(slot1, page1.clone(), window, cx));

    assert_eq!(dock.len(), 1);
    assert!(dock.contains_slot(slot1));
    let id1 = dock.panel_id(slot1).expect("挂载后应有 PanelId");
    assert_eq!(dock.slot_of_panel(id1), Some(slot1));
    let area = dock.area();
    assert!(cx.update(|_, cx| area.read(cx).panel(id1).is_some()));
    assert!(!cx.update(|_, cx| area.read(cx).is_empty(DockPlacement::Center, cx)));

    // 同一槽位 + 同一实体重复挂载：Dock 不重复注册，映射仍只有一条。
    cx.update(|window, cx| dock.attach_page(slot1, page1.clone(), window, cx));
    assert_eq!(dock.len(), 1);
    assert!(cx.update(|_, cx| area.read(cx).panel(id1).is_some()));

    // 第二页（不可关闭，模拟唯一累积输出页）。
    let slot2 = SlotId::from_raw(9002);
    let page2 = cx.update(|_, cx| ProbePage::new("输出", false, cx));
    cx.update(|window, cx| dock.attach_page(slot2, page2.clone(), window, cx));
    assert_eq!(dock.len(), 2);
    let id2 = dock.panel_id(slot2).expect("第二页应有 PanelId");
    assert_ne!(id1, id2);
    assert_eq!(dock.slot_of_panel(id2), Some(slot2));

    // 选中已挂载页不 panic；选中不存在的槽位静默跳过。
    cx.update(|window, cx| dock.select_slot(slot2, window, cx));
    cx.update(|window, cx| dock.select_slot(SlotId::from_raw(9999), window, cx));

    // 摘除第一页：Dock 与双向映射都清除，第二页保留。
    cx.update(|window, cx| dock.remove_page(slot1, page1, window, cx));
    assert_eq!(dock.len(), 1);
    assert!(!dock.contains_slot(slot1));
    assert!(dock.panel_id(slot1).is_none());
    assert_eq!(dock.slot_of_panel(id1), None);
    assert!(cx.update(|_, cx| area.read(cx).panel(id1).is_none()));
    assert!(cx.update(|_, cx| area.read(cx).panel(id2).is_some()));

    // 摘除最后一页后中央区回到空态。
    cx.update(|window, cx| dock.remove_page(slot2, page2, window, cx));
    assert!(dock.is_empty());
    assert!(cx.update(|_, cx| area.read(cx).is_empty(DockPlacement::Center, cx)));
}
