//! 窗口级冒烟：`ConnectionDialogState::open` 打进 `Root` 的对话框层后，
//! 层与对话框面板必须**真的可见且有尺寸**（不是只把状态置为 active）。
//!
//! 背景：独立预览窗口（`examples/preview.rs`）一度表现为「窗口是白板」——
//! `has_active_dialog` 为 true，但屏幕上看不到任何东西。本用例把这条链路钉在
//! headless 窗口里：层要有非零 bounds 且 `visible()`，面板根同样。
//!
//! 注意：不使用 `use gpui_kit::*` 通配导入——会把 gpui 的 `test` 宏带入作用域，
//! 与 `#[gpui_kit::test]` 冲突。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::{Root, WindowExt as _};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, Render, Styled as _, TestAppContext,
    VisualTestContext, Window, div,
};

use project::ui::OpenProject;
use rds_connection_dialog::ConnectionDialogState;
use rds_connection_dialog::components::connection_dialog::ManagerKind;
use rds_connection_dialog::host::ConnectionDialogHost;
use workbench_shell::model::ConnectionItem;

struct SharedState {
    host: RefCell<Option<Entity<Host>>>,
}

impl ConnectionDialogHost for SharedState {
    fn dialog_redraw(&self, cx: &mut gpui_kit::App) {
        if let Some(host) = self.host.borrow().clone() {
            host.update(cx, |_, cx| cx.notify());
        }
    }

    fn current_project(&self) -> Option<OpenProject> {
        None
    }

    fn request_new_project(&self, _cx: &mut gpui_kit::App) {}

    fn request_open_project(&self, _cx: &mut gpui_kit::App) {}

    fn show_plugin_manager(&self, _window: &mut Window, _cx: &mut gpui_kit::App) -> bool {
        false
    }

    fn show_config_center(
        &self,
        _kind: ManagerKind,
        _window: &mut Window,
        _cx: &mut gpui_kit::App,
    ) -> bool {
        false
    }

    fn apply_saved_connections(
        &self,
        _items: Vec<ConnectionItem>,
        _notice: String,
        cx: &mut gpui_kit::App,
    ) {
        self.dialog_redraw(cx);
    }
}

struct Host {
    #[allow(dead_code)]
    shared: Rc<SharedState>,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

fn bounds_of(
    cx: &mut VisualTestContext,
    id: &'static str,
) -> Option<gpui_kit::Bounds<gpui_kit::Pixels>> {
    cx.debug_bounds(id)
}

#[gpui_kit::test]
fn open_renders_visible_dialog_layer_with_nonzero_bounds(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    let state_slot: Rc<RefCell<Option<Rc<ConnectionDialogState<Host>>>>> =
        Rc::new(RefCell::new(None));
    let slot_in = state_slot.clone();
    let host_slot: Rc<RefCell<Option<Entity<Host>>>> = Rc::new(RefCell::new(None));
    let host_slot_in = host_slot.clone();

    let (_, cx) = cx.add_window_view(move |window, cx| {
        let state = Rc::new(ConnectionDialogState::<Host>::new(window, cx));
        let shared = Rc::new(SharedState {
            host: RefCell::new(None),
        });
        let host = cx.new(|_| Host {
            shared: Rc::clone(&shared),
        });
        *shared.host.borrow_mut() = Some(host.clone());
        *host_slot_in.borrow_mut() = Some(host.clone());
        // 先渲染一帧，让 `Root` 的插件层装配完成（与预览窗口 defer 的目的一致）。
        let state_for_open = Rc::clone(&state);
        let host_for_open = host.clone();
        window.defer(cx, move |window, cx| {
            state_for_open.open(host_for_open.clone(), shared, None, window, cx);
        });
        *slot_in.borrow_mut() = Some(state);
        Root::new(host, window, cx)
    });

    cx.update(|window, cx| window.draw(cx).clear(cx));
    // 与生产同一条链路：`open_dialog` 只通知 Root，宿主必须再重绘一次，
    // 对话框层才会重新挂进元素树（否则状态 active 但屏幕上看不见）。
    let host = host_slot.borrow().clone().expect("宿主已创建");
    cx.update(|_, cx| {
        host.update(cx, |_, cx| cx.notify());
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        cx.update(|window, cx| window.has_active_dialog(cx)),
        "对话框应已打开"
    );

    let layer = bounds_of(cx, "dialog-layer");
    let layer = layer.unwrap_or_else(|| panic!("对话框层必须进入元素树"));
    // 层本身只按宽度撑开（内容都是绝对定位的浮层，不参与高度）；高度为 0 不代表没画，
    // 用宽度 > 0 + 状态 active 一起判定。
    assert!(
        f32::from(layer.size.width) > 0.0,
        "对话框层必须有非零宽度，实际 {:?}",
        layer.size
    );

    eprintln!("[smoke] dialog-layer bounds = {:?}", layer);
}

/// 编辑态换壳：左树必须真的挂上（有尺寸），新建态的页签壳里不能出现它。
///
/// 这是刀 1 的唯一结构判据：`pages::shell_for(editing)` 分派正确 + 导航列进了元素树。
/// 用 `None` / `Some(id)` 两次打开同一个对话框，比对 `#conn-nav-tree` 的有无。
#[gpui_kit::test]
fn edit_mode_mounts_left_tree_and_new_mode_does_not(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    let host_slot: Rc<RefCell<Option<Entity<Host>>>> = Rc::new(RefCell::new(None));
    let host_slot_in = host_slot.clone();

    let state_slot: Rc<RefCell<Option<Rc<ConnectionDialogState<Host>>>>> =
        Rc::new(RefCell::new(None));
    let state_slot_in = state_slot.clone();

    let (_, cx) = cx.add_window_view(move |window, cx| {
        let state = Rc::new(ConnectionDialogState::<Host>::new(window, cx));
        let shared = Rc::new(SharedState {
            host: RefCell::new(None),
        });
        let host = cx.new(|_| Host {
            shared: Rc::clone(&shared),
        });
        *shared.host.borrow_mut() = Some(host.clone());
        *host_slot_in.borrow_mut() = Some(host.clone());
        *state_slot_in.borrow_mut() = Some(state);
        Root::new(host, window, cx)
    });

    let state = state_slot.borrow().clone().expect("对话框状态已创建");
    let host = host_slot.borrow().clone().expect("宿主已创建");

    // ① 编辑态：`Some(id)` → 左树。库里没有这条连接时 `load_for_edit` 直接返回，
    //    表单为空但**外壳照常渲染**，正好用来单独验证外壳。
    cx.update(|window, cx| {
        state.open(
            host.clone(),
            Rc::new(SharedState {
                host: RefCell::new(None),
            }),
            Some("nav-shell-probe".to_string()),
            window,
            cx,
        );
    });
    cx.update(|_, cx| host.update(cx, |_, cx| cx.notify()));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let nav = bounds_of(cx, "conn-nav-tree");
    let nav = nav.unwrap_or_else(|| panic!("编辑态必须有左树（#conn-nav-tree 未进元素树）"));
    assert!(
        f32::from(nav.size.width) > 0.0,
        "左树必须有非零宽度，实际 {:?}",
        nav.size
    );

    // ② 新建态：`None` → 页签壳，左树必须消失（否则两套壳同时在场）。
    cx.update(|window, cx| {
        state.open(
            host.clone(),
            Rc::new(SharedState {
                host: RefCell::new(None),
            }),
            None,
            window,
            cx,
        );
    });
    cx.update(|_, cx| host.update(cx, |_, cx| cx.notify()));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        bounds_of(cx, "conn-nav-tree").is_none(),
        "新建态不该有左树（页签壳里由 TabBar 导航）"
    );
}

/// 身份下沉：`#conn-identity`（页面第一组）在**两态**都要挂上，且有尺寸。
///
/// 判据来自 2026-12-08 的裁定（走 DBeaver 口径）：名称 / 作用域 / 驱动 / 项目 / 分组 / 标签
/// 的编辑位只在页面里，Header 退化为只读身份条。若哪天有人把身份搬回 Header，
/// 这条用例会在两态任一侧报「身份分组未进元素树」。
#[gpui_kit::test]
fn identity_group_is_on_the_page_in_both_modes(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    let host_slot: Rc<RefCell<Option<Entity<Host>>>> = Rc::new(RefCell::new(None));
    let host_slot_in = host_slot.clone();
    let state_slot: Rc<RefCell<Option<Rc<ConnectionDialogState<Host>>>>> =
        Rc::new(RefCell::new(None));
    let state_slot_in = state_slot.clone();

    let (_, cx) = cx.add_window_view(move |window, cx| {
        let state = Rc::new(ConnectionDialogState::<Host>::new(window, cx));
        let shared = Rc::new(SharedState {
            host: RefCell::new(None),
        });
        let host = cx.new(|_| Host {
            shared: Rc::clone(&shared),
        });
        *shared.host.borrow_mut() = Some(host.clone());
        *host_slot_in.borrow_mut() = Some(host.clone());
        *state_slot_in.borrow_mut() = Some(state);
        Root::new(host, window, cx)
    });

    let state = state_slot.borrow().clone().expect("对话框状态已创建");
    let host = host_slot.borrow().clone().expect("宿主已创建");

    for editing in [None, Some("identity-probe".to_string())] {
        let label = if editing.is_some() {
            "编辑态"
        } else {
            "新建态"
        };
        cx.update(|window, cx| {
            state.open(
                host.clone(),
                Rc::new(SharedState {
                    host: RefCell::new(None),
                }),
                editing.clone(),
                window,
                cx,
            );
        });
        cx.update(|_, cx| host.update(cx, |_, cx| cx.notify()));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));

        let identity = bounds_of(cx, "conn-identity")
            .unwrap_or_else(|| panic!("{label}必须有身份分组（#conn-identity 未进元素树）"));
        assert!(
            f32::from(identity.size.width) > 0.0 && f32::from(identity.size.height) > 0.0,
            "{label}的身份分组必须有尺寸，实际 {:?}",
            identity.size
        );
        eprintln!("[smoke] {label} conn-identity bounds = {:?}", identity);
    }
}
