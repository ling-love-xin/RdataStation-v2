//! 装配级回归：Mock 面板真的挂进了工作台右 Dock、并且渲染得出来。
//!
//! 只留这一条：它验的是**装配**（`Shared::open_right_panel(Mock)` → 右 Dock 挂上
//! `RightSidebarPanel` → Mock 分支渲染 `MockPanel`）。面板内部的分支（工作集 / 场景集 /
//! 历史 / 中央四段 / 出口）由 `rds-mock` 自己的视图测试覆盖；点行开 tab、`＋表` 也都在
//! `crates/mock/src/mock_view/tests.rs` 里（`open_table_detail_by_id` /
//! `new_table_opens_its_own_tab_and_keeps_the_previous_one`）。
//!
//! 历史：本文件原是 2026-10-16 的临时排查测试（「点 Mock 面板后无新增表入口」），
//! 其余三条依赖旧右栏 id（`mock-draft-open` / `config:` 前缀）与旧中央空态 id，
//! M3 右栏重写后已失效，故只保留这一条装配断言。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, ElementId, Entity, SharedString, TestAppContext};

use rds_workbench::view::{RightPanel, WorkbenchView};
use settings::model::Settings;

fn snap(cx: &mut gpui_kit::VisualTestContext, id: &str) -> gpui_kit::test::ElementSnapshot {
    cx.update(|window, _| window.find(ElementId::Name(SharedString::from(id.to_string()))))
}

/// 无项目时点 Mock：右 Dock 照常渲染面板（Mock 纯生成，不依赖打开项目）。
///
/// 原状（本轮修的 bug）：无项目时 `render` 用项目选择器覆盖中央、DockArea 不挂树，
/// 点 Mock 只点亮图标、看不到任何面板。项目选择器迁入中央 tab 组后 DockArea 恒挂树。
#[gpui_kit::test]
fn no_project_mock_panel_still_renders(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let slot: Rc<RefCell<Option<Entity<WorkbenchView>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let wb = cx.new(|cx| {
            if !cx.has_global::<Settings>() {
                cx.set_global(Settings::default());
            }
            // 无项目：与真机启动默认一致
            WorkbenchView::new_for_test(None, cx)
        });
        *slot_in.borrow_mut() = Some(wb.clone());
        Root::new(wb, window, cx)
    });
    let wb = slot.borrow().clone().expect("WorkbenchView 已创建");
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 无项目：中央应是「项目」选择器 tab（打开项目入口，面板化后仍可见）
    let picker = snap(cx, "project-picker-panel");
    assert!(
        picker.visible(),
        "无项目时中央应有项目选择器面板（project-picker-panel）"
    );

    let shared = cx.update(|_, app| wb.read(app).shared_for_test());
    cx.update(|_, app| shared.open_right_panel(RightPanel::Mock, app));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // DockArea 恒挂树 + 面板工具栏在（「＋表」是面板渲染出来的标志）
    let dock = snap(cx, "dock-area");
    assert!(dock.visible(), "无项目时 DockArea 也应在树里（dock-area）");
    let plus = snap(cx, "mock-toolbar-new-table");
    assert!(
        plus.visible(),
        "无项目时 Mock 面板照常渲染：工具栏应有「＋表」（mock-toolbar-new-table）"
    );
}
