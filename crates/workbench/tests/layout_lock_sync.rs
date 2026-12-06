//! 布局锁定：设置 `layout.locked` → `Shared::layout_locked` → `DockArea::set_locked`
//! 这条链在 2026-10 被整块注释掉过（注释说"看看是否能解决分割线不能拖动的问题"），
//! 结果是状态栏锁按钮与设置页开关都只改图标 / 存档，Dock 从没被锁过。
//!
//! 本用例钉住可见的那一半（渲染同步点把设置值落到 `Shared`）；另一半
//! `DockArea::set_locked` 的调用由 `ui_contract.rs` 的源码契约守住（不允许再被注释掉），
//! 内核语义（同值早退、Resizing stays available）由 vendor 自带用例覆盖，这里不重复。
//!
//! 不用通配导入（会把 gpui 的 `test` 宏带进来，与 `#[gpui_kit::test]` 冲突）。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::Root;
use gpui_kit::{AppContext as _, Entity, TestAppContext};

use rds_workbench::view::WorkbenchView;

#[gpui_kit::test]
fn layout_lock_setting_reaches_shared_on_the_next_frame(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // 首帧装配会读设置 global：先摆一份"锁定 = 开"，不读用户磁盘配置
    cx.update(|cx| {
        let mut settings = settings::model::Settings::default();
        settings.layout.locked = true;
        cx.set_global(settings);
    });

    let slot: Rc<RefCell<Option<Entity<WorkbenchView>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| WorkbenchView::new_for_test(None, cx));
        *slot_in.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });

    // 首帧：`init_workspace` 读设置种 `Shared`；render 里的同步点再兜一次
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    let view = slot.borrow().clone().expect("工作台已创建");
    let locked = cx.update(|_, cx| view.read(cx).shared().layout_locked.get());
    assert!(
        locked,
        "设置里锁了布局，首帧之后 Shared 必须也是锁的（否则状态栏图标与应用状态对不上）"
    );

    // 关掉设置，再走一帧：同步点必须把新值落下来（状态栏按钮读的就是这一格）
    cx.update(|_, cx| {
        let mut settings = cx.global::<settings::model::Settings>().clone();
        settings.layout.locked = false;
        cx.set_global(settings);
    });
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    let unlocked = cx.update(|_, cx| view.read(cx).shared().layout_locked.get());
    assert!(
        !unlocked,
        "设置改成不锁之后，下一帧必须同步回 Shared"
    );
}
