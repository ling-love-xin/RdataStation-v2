//! `ui` 模块的窗口级测试（GPUI headless 窗口）。
//!
//! 用真实窗口验证视图行为：选择器 / 设置 / 菜单内容渲染不 panic、语义对话框开得起来、
//! 未保存拦截与校验走对分支、宿主回调（重绘 / 排序持久化）被调用。
//! 宿主依赖全部用测试桥，不接 workbench 与真实设置服务；全局库未初始化，
//! 因此列表查询走 `Err` 分支（视图需降级显示而不是崩溃）。
//!
//! 注意：这里**不使用** `use gpui_kit::*` / `use super::*` 通配导入——它们会把 gpui 的
//! `test` 属性宏带入作用域，而 `#[gpui_kit::test]` 展开出的裸 `#[test]` 会因此解析到
//! 它自己，造成无限递归（recursion limit reached）。所有依赖显式列举。

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu};
use gpui_kit::component::{ActiveTheme as _, Root, Sizable as _, WindowExt as _};
use gpui_kit::{
    App, AppContext as _, Context, IntoElement, Modifiers, ParentElement, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, div, point, px,
};

use super::{
    ConnectionOption, HomeAction, OpenProject, PendingAction, PickerTab, ProjectEditorBridge,
    ProjectInputs, ProjectMenuEntry, ProjectSort, ProjectUiHost, ProjectUiNotifier, ProjectUiState,
    SettingsSnapshot, StatusFilter, act_open_hub, act_switch, advance_pending, build_project_menu,
    cancel_version_delete, card_description, card_menu_entries, confirm_delete,
    confirm_version_delete, create_version_action, default_connection_label, do_close, folder_hint,
    is_current_project, item_write_locked, load_settings_snapshot, load_settings_snapshot_async,
    location_hint, memo_hint, meta_line, meta_tree_rows, more_menu, open_create_dialog,
    open_delete_dialog, open_folder_dialog, open_lock_busy_dialog, parse_search, pick_directory,
    prepare_unsaved, project_card, project_menu_entries, refresh_picker_async,
    render_current_settings, render_picker, request_close, request_create_project, request_open,
    request_open_folder, request_switch, request_version_delete, save_project_info,
    set_default_connection, set_sort, set_status_filter, set_tab, settings_status_text,
    snapshot_description, sort_menu_entries, status_filter_menu_entries, status_label,
    submit_create, submit_open_folder, switch_now, toggle_archive, toggle_pin, visible_items,
};
use crate::service::ProjectSummary;

/// 记录宿主桥被调用的次数与参数。
#[derive(Default)]
struct Recorder {
    notifies: Cell<usize>,
    saved_sort: RefCell<Option<ProjectSort>>,
    dirty: Cell<bool>,
    cleared: Cell<usize>,
    marked_clean: Cell<usize>,
    closed: Cell<usize>,
    /// 「项目中心」入口被调用的次数（宿主注入的 opener）。
    hub_opened: Cell<usize>,
    /// 投回主窗口的动作记录（`HomeDispatch` 收到的 `HomeAction`）。
    home_actions: RefCell<Vec<HomeAction>>,
}

struct TestNotifier(Rc<Recorder>);

impl ProjectUiNotifier for TestNotifier {
    fn notify(&self, _cx: &mut App) {
        self.0.notifies.set(self.0.notifies.get() + 1);
    }
}

struct TestEditor(Rc<Recorder>);

impl ProjectEditorBridge for TestEditor {
    fn is_dirty(&self, _cx: &App) -> bool {
        self.0.dirty.get()
    }

    fn sql(&self, _cx: &App) -> String {
        String::new()
    }

    fn clear(&self, _window: &mut Window, _cx: &mut App) {
        self.0.cleared.set(self.0.cleared.get() + 1);
    }

    fn mark_clean(&self) {
        self.0.dirty.set(false);
        self.0.marked_clean.set(self.0.marked_clean.get() + 1);
    }
}

/// 组装测试宿主；state / session 与视图共享同一份 `Rc`。
fn test_host(rec: &Rc<Recorder>) -> ProjectUiHost {
    let state = Rc::new(RefCell::new(ProjectUiState::default()));
    let session = Rc::new(RefCell::new(None));
    let sort_rec = rec.clone();
    let closed_rec = rec.clone();
    ProjectUiHost::new(state, session, Rc::new(TestNotifier(rec.clone())))
        .with_editor(Rc::new(TestEditor(rec.clone())))
        .with_sort_saver(Rc::new(move |sort, _cx| {
            *sort_rec.saved_sort.borrow_mut() = Some(sort);
        }))
        .with_on_closed(Rc::new(move |_cx| {
            closed_rec.closed.set(closed_rec.closed.get() + 1);
        }))
}

/// 视图宿主：选择器 / 设置面板 / 菜单内容按状态渲染，并挂上对话框层。
struct Harness {
    host: ProjectUiHost,
    inputs: ProjectInputs,
}

impl Render for Harness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().v_flex().gap_2();
        if self.host.current().is_none() {
            body = body.child(render_picker(&self.host, &self.inputs, cx));
        }
        // 项目列表的两处落点改由宿主接：项目中心 = 全局设置的「项目」页。
        // 当前项目设置块（有会话才出现）也一并画。
        if let Some(settings) = render_current_settings(&self.host, &self.inputs, cx) {
            body = body.child(settings);
        }
        // 标题栏项目菜单现在由 `Button::dropdown_menu` 承载（`build_project_menu` 只产出
        // `PopupMenu`），这里照样挂一个：菜单构造路径在窗口里跑一遍。
        let menu_host = self.host.clone();
        let menu_inputs = self.inputs.clone();
        body = body.child(
            Button::new("harness-project-menu")
                .ghost()
                .small()
                .label("项目 ▾")
                .dropdown_menu(move |menu, _, _| {
                    build_project_menu(menu, &menu_host, &menu_inputs)
                }),
        );
        div().size_full().child(body)
    }
}

/// 打开测试窗口（窗口根是 `Root`，`open_dialog` 依赖它）。
fn open_harness(
    cx: &mut TestAppContext,
    host: ProjectUiHost,
) -> (ProjectUiHost, ProjectInputs, &mut VisualTestContext) {
    let inputs_slot: Rc<RefCell<Option<ProjectInputs>>> = Rc::new(RefCell::new(None));
    let view_host = host.clone();
    let slot = inputs_slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let harness = cx.new(|cx| {
            let inputs = ProjectInputs::new(window, cx);
            *slot.borrow_mut() = Some(inputs.clone());
            Harness {
                host: view_host,
                inputs,
            }
        });
        Root::new(harness, window, cx)
    });
    let inputs = inputs_slot.borrow().clone().expect("inputs 已创建");
    (host, inputs, cx)
}

/// 临时目录（视图只读访问，避免触碰真实项目）。
fn temp_root(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rds_ui_it_{name}_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 名册条目（crate 内可字面量构造：`#[non_exhaustive]` 只限制外部 crate）。
fn summary(id: &str, name: &str, status: &str) -> ProjectSummary {
    ProjectSummary {
        id: id.to_string(),
        name: name.to_string(),
        description: None,
        path: PathBuf::from("C:/tmp/rds-demo"),
        status: status.to_string(),
        is_pinned: false,
        created_at: "2026-09-11 10:00".to_string(),
        updated_at: "2026-09-11 10:00".to_string(),
        last_opened_at: None,
        path_exists: true,
        outside_projects_dir: false,
        lock: None,
        missing_drivers: Vec::new(),
    }
}

#[gpui_kit::test]
fn picker_renders_without_project(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let (host, _inputs, cx) = open_harness(cx, host);

    assert!(host.current().is_none());
    // 无项目 → 渲染选择器（空态 + 加载态），不 panic。
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let state = host.state.borrow();
    assert!(state.picker.items.is_empty());
}

#[gpui_kit::test]
fn settings_and_menu_render_for_open_project(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let root = temp_root("settings");
    host.set_current(Some(OpenProject::new(root.clone(), "测试项目")));
    host.state.borrow_mut().read_only = true;
    let (host, inputs, cx) = open_harness(cx, host);

    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 设置块在窗口外也可构造，且只读状态来自宿主注入的 state。
    let has_settings = cx.update(|_, cx| render_current_settings(&host, &inputs, cx).is_some());
    assert!(has_settings);
    assert!(host.state.borrow().read_only);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn create_dialog_opens_and_rejects_empty_name(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let (host, inputs, cx) = open_harness(cx, host);

    cx.update(|window, cx| open_create_dialog(&host, &inputs, window, cx));
    assert!(
        cx.update(|window, cx| window.has_active_dialog(cx)),
        "新建项目对话框应已打开"
    );

    // 名称为空 → 校验失败：对话框保持打开，错误写入 state。
    let ok = cx.update(|window, cx| submit_create(&host, &inputs, window, cx));
    assert!(!ok, "空名称不应通过校验");
    assert_eq!(
        host.state.borrow().dialog_error.as_deref(),
        Some("项目名称不能为空")
    );
    cx.update(|window, cx| {
        assert!(window.has_active_dialog(cx), "校验失败后对话框保持打开");
    });
}

#[gpui_kit::test]
fn delete_dialog_requires_exact_name(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let (host, inputs, cx) = open_harness(cx, host);
    let item = summary("p-del", "演示项目", "active");

    cx.update(|window, cx| open_delete_dialog(&host, &inputs, &item, window, cx));
    assert!(cx.update(|window, cx| window.has_active_dialog(cx)));

    // 未输入名称 → 不删除、保留对话框、错误可见。
    let ok =
        cx.update(|_, cx| confirm_delete(&host, &inputs, &item.id, &item.name, &item.path, cx));
    assert!(!ok);
    assert_eq!(
        host.state.borrow().dialog_error.as_deref(),
        Some("输入的项目名不匹配")
    );
}

#[gpui_kit::test]
fn request_close_intercepts_dirty_editor(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    rec.dirty.set(true);
    let host = test_host(&rec);
    host.set_current(Some(OpenProject::new(temp_root("close"), "有草稿的项目")));
    let (host, _inputs, cx) = open_harness(cx, host);

    cx.update(|window, cx| request_close(&host, window, cx));

    assert!(host.current().is_some(), "有未保存草稿时不应直接关闭项目");
    assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
}

#[gpui_kit::test]
fn do_close_clears_session_and_triggers_on_closed(cx: &mut TestAppContext) {
    // 回归点（#21）：关闭项目后连接列表必须按无项目作用域刷新（宿主 `on_closed`），
    // 否则残留上一项目的 P_ 连接（`project_root=None` 下点连接/编辑必失败）。
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    host.set_current(Some(OpenProject::new(temp_root("closed"), "待关闭的项目")));
    let (host, _inputs, cx) = open_harness(cx, host);

    assert!(host.current().is_some(), "关闭前应有会话");
    cx.update(|_, cx| do_close(&host, cx));

    assert!(host.current().is_none(), "关闭后会话应清空");
    assert_eq!(
        rec.closed.get(),
        1,
        "关闭应触发宿主 on_closed 回调（连接列表刷新）"
    );
}

#[gpui_kit::test]
fn project_action_continues_after_unsaved_confirm(cx: &mut TestAppContext) {
    // 回归点（#4）：脏草稿下从连接对话框项目栏选「＋ 新增项目 / 打开现有目录…」
    // 以前只弹未保存确认，确认后请求就没了（用户得回选择器再点一次）。
    // 现在确认后**直接推进**到目标对话框（`advance_pending` 的两个新分支）。
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    rec.dirty.set(true);
    let host = test_host(&rec);
    host.set_current(Some(OpenProject::new(temp_root("pa"), "有草稿的项目")));
    let (host, inputs, cx) = open_harness(cx, host);

    // 哨兵值：用来证明“新建项目对话框真的开了”（它会把表单重置）。
    cx.update(|window, cx| {
        inputs
            .create_name
            .update(cx, |s, cx| s.set_value("sentinel", window, cx));
    });

    // 1) 脏草稿：请求「＋ 新增项目」→ 先出未保存确认，不动编辑区、不提前开表单。
    cx.update(|window, cx| request_create_project(&host, &inputs, window, cx));
    assert!(
        cx.update(|window, cx| window.has_active_dialog(cx)),
        "脏草稿应先出未保存确认"
    );
    assert_eq!(rec.cleared.get(), 0, "确认前不应清空编辑区");
    assert_eq!(
        cx.update(|_, cx| inputs.create_name.read(cx).value().to_string()),
        "sentinel",
        "确认前不应开新建对话框"
    );

    // 2) 复现「放弃更改并继续」按钮的调用序列：准备 → 关确认 → 推进。
    cx.update(|window, cx| {
        assert!(
            prepare_unsaved(&host, false, window, cx),
            "放弃分支应可推进"
        );
        window.close_dialog(cx);
        advance_pending(
            &host,
            &PendingAction::CreateProject(inputs.clone()),
            window,
            cx,
        );
    });
    assert_eq!(rec.cleared.get(), 1, "确认后应清空编辑区");
    assert!(!rec.dirty.get(), "编辑区应标记为已保存");
    assert!(
        cx.update(|window, cx| window.has_active_dialog(cx)),
        "确认后应直接打开目标对话框"
    );
    assert_eq!(
        cx.update(|_, cx| inputs.create_name.read(cx).value().to_string()),
        "",
        "新建项目对话框已打开（表单被重置）"
    );

    // 3) 「打开现有目录…」：干净编辑器直接开目录对话框（不重置名称框）。
    cx.update(|window, cx| request_open_folder(&host, &inputs, window, cx));
    assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
}

#[gpui_kit::test]
fn request_open_intercepts_dirty_editor(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    rec.dirty.set(true);
    let host = test_host(&rec);
    let target = temp_root("open-target");
    let (host, _inputs, cx) = open_harness(cx, host);

    cx.update(|window, cx| request_open(&host, &target, window, cx));

    assert!(host.current().is_none(), "拦截期间不应切换项目");
    assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
}

// ==================== 项目中心：真正的「切换」 ====================

/// 切换 = 先释放当前项目（锁 / 宿主清理）再打开目标，不是把新锁盖到旧会话上。
/// 无全局库环境下 `open` 会失败，但「先关」这一步必须发生（否则旧锁 / 旧消息会残留）。
#[gpui_kit::test]
fn request_switch_releases_current_project_before_opening(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let root = temp_root("switch-from");
    host.set_current(Some(OpenProject::new(root.clone(), "当前项目")));
    let (host, _inputs, cx) = open_harness(cx, host);
    let target = root.join("另一个项目");

    cx.update(|window, cx| request_switch(&host, &target, window, cx));

    assert!(
        host.current().is_none(),
        "切换必须先释放当前项目会话（目标是否打开成功取决于全局名册）"
    );
    assert_eq!(rec.closed.get(), 1, "关闭回调应触发一次（连接作用域刷新）");
    assert!(
        host.state.borrow().picker.error.is_some(),
        "应确实尝试打开目标项目（此处全局库未就绪 → 报错落到选择器）"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// 未保存草稿：切换同样先拦截，不能先丢当前项目。
#[gpui_kit::test]
fn request_switch_intercepts_dirty_editor(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    rec.dirty.set(true);
    let host = test_host(&rec);
    let root = temp_root("switch-dirty");
    host.set_current(Some(OpenProject::new(root.clone(), "有草稿的项目")));
    let (host, _inputs, cx) = open_harness(cx, host);

    cx.update(|window, cx| request_switch(&host, &root.join("目标项目"), window, cx));

    assert!(host.current().is_some(), "拦截期间不应释放当前项目");
    assert_eq!(rec.closed.get(), 0, "拦截期间不应触发关闭");
    assert!(
        cx.update(|window, cx| window.has_active_dialog(cx)),
        "脏草稿应先出未保存确认"
    );
    // 确认「放弃更改并继续」后走 SwitchTo 分支：先关再开。
    cx.update(|window, cx| {
        assert!(prepare_unsaved(&host, false, window, cx));
        window.close_dialog(cx);
        advance_pending(
            &host,
            &PendingAction::SwitchTo(root.join("目标项目")),
            window,
            cx,
        );
    });
    assert!(host.current().is_none(), "确认后先释放当前项目");
    assert_eq!(rec.closed.get(), 1, "确认后关闭回调触发一次");
    let _ = std::fs::remove_dir_all(&root);
}

/// 目标是当前项目：不做任何事（不丢锁、不重开、不弹框）。
#[gpui_kit::test]
fn request_switch_to_current_project_is_noop(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let root = temp_root("switch-same");
    host.set_current(Some(OpenProject::new(root.clone(), "当前项目")));
    let (host, _inputs, cx) = open_harness(cx, host);

    cx.update(|window, cx| request_switch(&host, &root, window, cx));
    assert!(host.current().is_some(), "目标就是当前项目时不该关闭它");
    assert_eq!(rec.closed.get(), 0);
    assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));

    // `switch_now` 是「已处理完草稿」的入口，语义上总会先关（供 advance_pending 用）。
    cx.update(|window, cx| switch_now(&host, &root.join("别处"), window, cx));
    assert!(host.current().is_none());
    let _ = std::fs::remove_dir_all(&root);
}

// ==================== 项目中心：全局设置的「项目」页 ====================

/// 「项目中心…」不再盖覆盖层，而是交给宿主打开全局设置的「项目」页：
/// 不关当前项目、不触发关闭回调，只调一次注入的入口。
#[gpui_kit::test]
fn hub_entry_delegates_to_host_settings_page(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let mut host = test_host(&rec);
    let root = temp_root("hub-entry");
    host.set_current(Some(OpenProject::new(root.clone(), "在用的项目")));
    let opened = rec.clone();
    host = host.with_hub_opener(Rc::new(move |_window, _cx| {
        opened.hub_opened.set(opened.hub_opened.get() + 1);
    }));
    let (host, _inputs, cx) = open_harness(cx, host);

    cx.update(|window, cx| act_open_hub(&host, window, cx));
    assert_eq!(rec.hub_opened.get(), 1, "入口应被调用一次");
    assert!(host.current().is_some(), "跳设置页不该丢当前项目");
    assert_eq!(rec.closed.get(), 0, "跳设置页不该触发关闭回调");
    let _ = std::fs::remove_dir_all(&root);
}

/// 未注入入口时点了只记日志：菜单项仍在，但不能 panic 或误关项目。
#[gpui_kit::test]
fn hub_entry_without_host_is_a_no_op(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let (host, _inputs, cx) = open_harness(cx, host);

    cx.update(|window, cx| act_open_hub(&host, window, cx));
    assert_eq!(rec.hub_opened.get(), 0);
    assert_eq!(rec.closed.get(), 0);
}

/// 投递分流：宿主注入 `HomeDispatch` 后，切换动作交给宿主（**不在当前窗口执行**），
/// 这正是设置窗口里嵌列表时的语义（切换副作用属于主窗口）。
#[gpui_kit::test]
fn home_dispatch_takes_over_switch(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let mut host = test_host(&rec);
    let root = temp_root("dispatch-switch");
    host.set_current(Some(OpenProject::new(root.clone(), "在用的项目")));
    let actions = rec.clone();
    host = host.with_home(Rc::new(move |_host, action, _window, _cx| {
        actions.home_actions.borrow_mut().push(action);
    }));
    let (host, _inputs, cx) = open_harness(cx, host);

    let target = root.join("目标项目");
    cx.update(|window, cx| act_switch(&host, &target, window, cx));

    let recorded = rec.home_actions.borrow().clone();
    assert_eq!(recorded.len(), 1, "应当交给宿主投递");
    match &recorded[0] {
        HomeAction::Switch(path) => assert_eq!(path, &target),
        other => panic!("投递的动作应为 Switch，实际 {other:?}"),
    }
    assert!(
        host.current().is_some(),
        "投递后当前项目不动（由主窗口处理）"
    );
    assert_eq!(rec.closed.get(), 0, "投递路径不应就地关闭项目");
    let _ = std::fs::remove_dir_all(&root);
}

/// 投递口必须带上「发出动作的窗口」：宿主靠它判断"是不是已经站在主窗口里"。
///
/// 这条是主窗口入口能用的前提——发出窗口 == 主窗口时宿主只能就地执行，不能再往
/// 主窗口投递（gpui 在该窗口 update 期间会把自己的槽位置空，重入必然 `window not found`）。
/// 少了这个入参，宿主只能盲投，于是主窗口里点「创建 / 打开 / 切换」全部静默失效。
#[gpui_kit::test]
fn home_dispatch_reports_the_originating_window(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let mut host = test_host(&rec);
    let root = temp_root("dispatch-window");
    host.set_current(Some(OpenProject::new(root.clone(), "在用的项目")));
    let dispatched: Rc<Cell<Option<u64>>> = Rc::new(Cell::new(None));
    let sink = dispatched.clone();
    host = host.with_home(Rc::new(move |_host, _action, window, _cx| {
        sink.set(Some(window.window_handle().window_id().as_u64()));
    }));
    let (host, _inputs, cx) = open_harness(cx, host);

    let mut expected = 0u64;
    cx.update(|window, cx| {
        expected = window.window_handle().window_id().as_u64();
        act_switch(&host, &root.join("另一个项目"), window, cx);
    });

    assert_eq!(
        dispatched.get(),
        Some(expected),
        "投递口应收到发出动作的那个窗口"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// 「当前」标记判据：只有路径与当前根一致的那张卡片才带标记。
#[test]
fn current_marker_only_for_current_root() {
    let item = summary("p1", "项目一", "active");
    let root = item.path.clone();
    assert!(is_current_project(Some(root.as_path()), &item));
    assert!(!is_current_project(
        Some(std::path::Path::new("C:/tmp/别处")),
        &item
    ));
    assert!(!is_current_project(None, &item));
}

#[gpui_kit::test]
fn sort_persists_through_host_callback(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let (host, _inputs, cx) = open_harness(cx, host);

    // 下拉菜单单选直接设值：与生产入口（picker-sort → set_sort）同一条路。
    cx.update(|_, cx| set_sort(&host, ProjectSort::Name, cx));

    assert_eq!(host.state.borrow().picker.sort, ProjectSort::Name);
    assert_eq!(rec.saved_sort.borrow().as_ref(), Some(&ProjectSort::Name));
    // 刷新走异步（名册在后台取，回投后才 notify）：泵到结果落地再断言。
    for _ in 0..100 {
        cx.run_until_parked();
        if rec.notifies.get() > 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(rec.notifies.get() > 0, "刷新应请求宿主重绘");
}

/// 名册刷新走异步：点击回调返回时不查库，结果泵完才落进状态。
#[gpui_kit::test]
fn picker_refresh_applies_from_background(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let (host, _inputs, cx) = open_harness(cx, host);
    assert!(!host.state.borrow().picker.loaded, "初始不该已加载");

    cx.update(|_, cx| refresh_picker_async(&host, cx));
    // 事件回调里名册还没取（同步版在这里就把 list_recent 跑完了）。
    assert!(
        !host.state.borrow().picker.loaded,
        "异步版不该在点击回调里查名册"
    );

    for _ in 0..100 {
        cx.run_until_parked();
        if host.state.borrow().picker.loaded {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let state = host.state.borrow();
    assert!(state.picker.loaded, "后台名册结果应回投到状态");
    // 测试环境没有全局库：落地的应是 Err 分支（列表清空 + 错误行），不是「假装有数据」。
    assert!(
        state.picker.error.is_some(),
        "无全局库时应走错误分支，实际：{:?}",
        state.picker.items.len()
    );
}

/// 等待期间切了 Tab：回来的名册结果按「Tab 已变」作废，不覆盖新 Tab 的列表。
#[gpui_kit::test]
fn picker_write_drops_result_after_tab_change(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    host.state.borrow_mut().picker.tab = PickerTab::All;

    // 用「Recent 的结果」写入：当前 Tab 已是 All，应作废。
    let wrote =
        crate::ui::picker::write_picker(&host, PickerTab::Recent, Ok(Vec::<ProjectSummary>::new()));
    assert!(!wrote, "Tab 已切走，这份结果应作废");
    assert!(
        !host.state.borrow().picker.loaded,
        "作废的结果不该标成已加载"
    );

    // 同 Tab 的结果照写。
    let wrote =
        crate::ui::picker::write_picker(&host, PickerTab::All, Ok(Vec::<ProjectSummary>::new()));
    assert!(wrote, "Tab 一致时应写入");
    assert!(host.state.borrow().picker.loaded);
}

#[gpui_kit::test]
fn lock_busy_dialog_offers_escape_hatches(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let (host, _inputs, cx) = open_harness(cx, host);

    cx.update(|window, cx| {
        open_lock_busy_dialog(
            &host,
            "占用项目".to_string(),
            temp_root("lock"),
            4242,
            window,
            cx,
        )
    });

    assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
    // 逃生口对话框不改会话状态，只给出选择。
    assert!(host.current().is_none());
}

#[gpui_kit::test]
fn cards_and_menus_construct_for_all_states(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let (host, inputs, cx) = open_harness(cx, host);

    // 三种卡片分支：活跃 / 路径失效（重新定位）/ 已移除（恢复）+ 固定态。
    let mut invalid = summary("p-invalid", "失效项目", "offline");
    invalid.path_exists = false;
    let mut removed = summary("p-removed", "已移除项目", "archived");
    removed.is_pinned = true;
    let cases = [
        (PickerTab::Recent, summary("p-active", "活跃项目", "active")),
        (PickerTab::All, invalid),
        (PickerTab::Removed, removed),
    ];

    cx.update(|_, cx| {
        let theme = cx.theme().clone();
        for (tab, item) in cases {
            let card = project_card(&host, &inputs, &item, tab, &theme);
            let menu = more_menu(&host, &inputs, &item, tab);
            let _ = (card, menu);
        }
    });
}

#[test]
fn visible_items_filters_by_status_and_needle() {
    let mut offline = summary("b", "离线项目", "offline");
    offline.path_exists = false;
    let items = vec![
        summary("a", "风控看板", "active"),
        offline,
        summary("c", "归档项目", "archived"),
    ];

    // 状态筛选：All 命中全部，具体状态只命中对应项，无匹配返回空。
    assert_eq!(visible_items(&items, "", StatusFilter::All).len(), 3);
    assert_eq!(visible_items(&items, "", StatusFilter::Offline).len(), 1);
    assert_eq!(visible_items(&items, "", StatusFilter::Syncing).len(), 0);

    // 搜索：名称子串 + 路径子串（大小写不敏感）。
    assert_eq!(visible_items(&items, "风控", StatusFilter::All).len(), 1);
    assert_eq!(
        visible_items(&items, "RDS-DEMO", StatusFilter::All).len(),
        3
    );
    assert_eq!(
        visible_items(&items, "不存在的名字", StatusFilter::All).len(),
        0
    );

    // 组合：搜索与状态取交集。
    assert_eq!(
        visible_items(&items, "项目", StatusFilter::Offline).len(),
        1
    );
    assert_eq!(visible_items(&items, "项目", StatusFilter::Active).len(), 0);
}

#[gpui_kit::test]
fn empty_dir_prompts_create_in_place(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let (host, inputs, cx) = open_harness(cx, host);

    // 准备一个真正的空目录（原型 C2：空目录应询问「是否在此创建项目」）。
    let empty = temp_root("empty-dir");
    let _ = std::fs::remove_dir_all(&empty);
    std::fs::create_dir_all(&empty).expect("重建空目录");
    let value = empty.to_string_lossy().to_string();

    cx.update(|window, cx| open_folder_dialog(&host, &inputs, window, cx));
    cx.update(|window, cx| {
        inputs
            .create_location
            .update(cx, |s, cx| s.set_value(value.clone(), window, cx));
    });

    let ok = cx.update(|window, cx| submit_open_folder(&host, &inputs, window, cx));
    assert!(!ok, "空目录不应当作项目直接打开");
    assert!(host.current().is_none(), "确认前不应改动会话");
    assert!(
        cx.update(|window, cx| window.has_active_dialog(cx)),
        "应弹出「在空目录创建项目？」确认对话框"
    );
}

#[gpui_kit::test]
fn save_project_info_rejects_invalid_name(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    host.set_current(Some(OpenProject::new(
        temp_root("rename-guard"),
        "校验项目",
    )));
    let (host, inputs, cx) = open_harness(cx, host);

    // 名称非法（含分隔符）→ 写入提示、不触碰名册。
    cx.update(|window, cx| {
        inputs
            .rename
            .update(cx, |s, cx| s.set_value("非法/名称", window, cx));
    });
    cx.update(|window, cx| save_project_info(&host, &inputs, window, cx));
    let notice = host.state.borrow().notice.clone();
    assert!(
        notice.as_deref().is_some_and(|n| n.contains("不能包含")),
        "非法名称应给出校验提示，实际：{notice:?}"
    );

    // 空名同样被拦。
    cx.update(|window, cx| {
        inputs
            .rename
            .update(cx, |s, cx| s.set_value("", window, cx));
    });
    cx.update(|window, cx| save_project_info(&host, &inputs, window, cx));
    assert_eq!(
        host.state.borrow().notice.as_deref(),
        Some("项目名称不能为空")
    );
}

#[gpui_kit::test]
fn browse_fills_location_from_system_picker(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let picked = temp_root("browse-pick");
    let expected = picked.to_string_lossy().to_string();

    let (host, inputs, cx) = open_harness(cx, host);
    cx.update(|window, cx| open_create_dialog(&host, &inputs, window, cx));

    // 「浏览」先向平台发起目录选择请求，再模拟用户响应（只允许选目录、单选）。
    cx.update(|window, cx| pick_directory(inputs.create_location.clone(), window, cx));
    assert!(cx.did_prompt_for_paths(), "应已打开系统目录选择器");
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.directories && !options.files && !options.multiple);
        Some(vec![picked.clone()])
    });
    cx.run_until_parked();

    let value = cx.update(|_, cx| inputs.create_location.read(cx).value().to_string());
    assert_eq!(value, expected, "选中的目录应回填到位置输入框");
}

#[gpui_kit::test]
fn browse_cancel_keeps_location(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);

    let (host, inputs, cx) = open_harness(cx, host);
    cx.update(|window, cx| open_create_dialog(&host, &inputs, window, cx));
    let before = cx.update(|_, cx| inputs.create_location.read(cx).value().to_string());

    // 取消（返回 `None`）时不改输入框。
    cx.update(|window, cx| pick_directory(inputs.create_location.clone(), window, cx));
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    let after = cx.update(|_, cx| inputs.create_location.read(cx).value().to_string());

    assert_eq!(before, after);
}

// ==================== C1：只读禁用态 ====================

/// 写命令即便被触发也要被拦截：禁用态只是「点不动」，拦截是「点了也没用」，两道都要有。
#[gpui_kit::test]
fn read_only_blocks_project_info_save(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    host.set_current(Some(OpenProject::new(temp_root("read-only"), "只读项目")));
    host.state.borrow_mut().read_only = true;
    let (host, inputs, cx) = open_harness(cx, host);

    cx.update(|window, cx| {
        inputs
            .rename
            .update(cx, |s, cx| s.set_value("改名尝试", window, cx));
    });
    let notifies_before = rec.notifies.get();
    cx.update(|window, cx| save_project_info(&host, &inputs, window, cx));

    let notice = host.state.borrow().notice.clone();
    assert!(
        notice.as_deref().is_some_and(|n| n.contains("只读模式")),
        "只读应被拦截并给出提示，实际：{notice:?}"
    );
    assert_eq!(
        host.current().map(|p| p.name),
        Some("只读项目".to_string()),
        "拦截时不应改会话名"
    );
    assert!(rec.notifies.get() > notifies_before, "拦截也要给出可见反馈");

    // 只读是「不许写」，不是「不许看」：设置块照样画得出来（写控件已置灰）。
    assert!(cx.update(|_, cx| render_current_settings(&host, &inputs, cx).is_some()));
}

// ==================== B2/B3：描述展示与 `.RSmeta` 结构树 ====================

/// B3：描述展示的两个口（卡片行 / 概览文案）都只认「非空描述」。
#[test]
fn description_shows_only_when_present() {
    let mut item = summary("p-desc", "带描述的项目", "active");
    assert_eq!(card_description(&item), None, "没写描述 → 不占卡片行");
    item.description = Some("   ".to_string());
    assert_eq!(card_description(&item), None, "纯空白视作没写");
    item.description = Some("  风控看板  ".to_string());
    assert_eq!(
        card_description(&item),
        Some("风控看板".to_string()),
        "两端空白去掉"
    );

    let mut snapshot = SettingsSnapshot::default();
    assert_eq!(snapshot_description(&snapshot), "—", "未取快照不当成有描述");
    snapshot.description = Some("  ".to_string());
    assert_eq!(snapshot_description(&snapshot), "—");
    snapshot.description = Some("风控看板".to_string());
    assert_eq!(snapshot_description(&snapshot), "风控看板");
}

/// B2：结构树 = 目录在前 + 同级按名 + 深度优先；目录不给大小。
#[test]
fn meta_tree_rows_lists_dirs_first_then_files() {
    let root = temp_root("meta-tree");
    let meta = root.join(crate::service::RS_META_DIR_NAME);
    let _ = std::fs::remove_dir_all(&meta);
    std::fs::create_dir_all(meta.join("config")).expect("建 config");
    std::fs::create_dir_all(meta.join("queries")).expect("建 queries");
    std::fs::write(meta.join("project.db"), b"0123456789").expect("写 project.db");
    std::fs::write(meta.join("config").join("settings.json"), b"{}").expect("写 settings.json");

    let rows = meta_tree_rows(&meta);
    let shape: Vec<(usize, &str, bool)> = rows
        .iter()
        .map(|r| (r.depth, r.name.as_str(), r.is_dir))
        .collect();
    assert_eq!(
        shape,
        vec![
            (0, "config", true),
            (1, "settings.json", false),
            (0, "queries", true),
            (0, "project.db", false),
        ],
        "目录在前（同级按名）、子项紧跟父目录"
    );
    let project_db = rows
        .iter()
        .find(|r| r.name == "project.db")
        .expect("project.db");
    assert_eq!(project_db.size, Some(10), "文件给字节数");
    assert_eq!(
        project_db.path,
        meta.join("project.db"),
        "行带完整路径（复制路径用）"
    );
    assert!(
        rows.iter().filter(|r| r.is_dir).all(|r| r.size.is_none()),
        "目录不给大小（不递归求和，免得掩盖哪个文件大）"
    );

    // 目录不存在 / 为空：返回空表，不 panic（排障视图要能照常画）
    assert!(meta_tree_rows(&root.join("不存在的目录")).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

/// B2：设置面板的存储段读**快照**（事件路径填充），窗口里画得出来。
#[gpui_kit::test]
fn settings_meta_tree_comes_from_snapshot(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let root = temp_root("settings-meta");
    let meta = root.join(crate::service::RS_META_DIR_NAME);
    let _ = std::fs::remove_dir_all(&meta);
    std::fs::create_dir_all(meta.join("config")).expect("建 .RSmeta");
    std::fs::write(meta.join("project.db"), b"meta").expect("写 project.db");
    host.set_current(Some(OpenProject::new(root.clone(), "结构树项目")));
    let (host, inputs, cx) = open_harness(cx, host);

    // 与菜单「项目设置…」同一条路：事件路径取快照
    cx.update(|_, cx| load_settings_snapshot(&host, cx));
    {
        let state = host.state.borrow();
        assert!(state.settings.loaded, "快照应标为已取");
        let names: Vec<&str> = state
            .settings
            .meta_rows
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert!(
            names.contains(&"config") && names.contains(&"project.db"),
            "结构树应来自磁盘，实际：{names:?}"
        );
    }

    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.update(|_, cx| render_current_settings(&host, &inputs, cx).is_some()));
    let _ = std::fs::remove_dir_all(&root);
}

/// 异步取快照：**点击这一刻不等 I/O**，结果稍后回投到状态里（点「项目中心…」不再卡）。
#[gpui_kit::test]
fn settings_snapshot_applies_from_background(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let root = temp_root("settings-async");
    let meta = root.join(crate::service::RS_META_DIR_NAME);
    let _ = std::fs::remove_dir_all(&meta);
    std::fs::create_dir_all(&meta).expect("建 .RSmeta");
    std::fs::write(meta.join("project.db"), b"meta").expect("写 project.db");
    host.set_current(Some(OpenProject::new(root.clone(), "异步结构树项目")));
    let (host, _inputs, cx) = open_harness(cx, host);

    cx.update(|_, cx| load_settings_snapshot_async(&host, cx));
    // 事件回调返回时快照还是「未取」：同步版在这里就已经把四步 I/O 跑完了。
    assert!(
        !host.state.borrow().settings.loaded,
        "异步版不该在点击回调里把 I/O 跑完"
    );

    // 后台算完 → 回投主线程。给足 1 s（临时目录，正常是毫秒级）。
    for _ in 0..100 {
        cx.run_until_parked();
        if host.state.borrow().settings.loaded {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    {
        let state = host.state.borrow();
        assert!(state.settings.loaded, "后台结果应回投到状态");
        let names: Vec<&str> = state
            .settings
            .meta_rows
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert!(
            names.contains(&"project.db"),
            "回投的结构树应来自磁盘，实际：{names:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// 回投时根已换：这份结果必须丢弃，不能把上一个项目的磁盘结构画到新项目上。
#[gpui_kit::test]
fn settings_snapshot_drops_result_for_stale_root(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let root_a = temp_root("settings-stale-a");
    let root_b = temp_root("settings-stale-b");
    // A 有 `.RSmeta`，B 没有：靠结构树就能分辨结果属于谁。
    let meta_a = root_a.join(crate::service::RS_META_DIR_NAME);
    let _ = std::fs::remove_dir_all(&meta_a);
    std::fs::create_dir_all(&meta_a).expect("建 A 的 .RSmeta");
    std::fs::write(meta_a.join("from-a.db"), b"meta").expect("写 from-a.db");
    host.set_current(Some(OpenProject::new(root_a.clone(), "A")));
    let (host, _inputs, cx) = open_harness(cx, host);

    cx.update(|_, cx| load_settings_snapshot_async(&host, cx));
    // 等 I/O 跑完之前把会话换成 B（模拟用户在等待期间切了项目）。
    host.set_current(Some(OpenProject::new(root_b.clone(), "B")));
    for _ in 0..100 {
        cx.run_until_parked();
        if host.state.borrow().settings.loaded {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let state = host.state.borrow();
    assert!(
        !state
            .settings
            .meta_rows
            .iter()
            .any(|r| r.name == "from-a.db"),
        "根已换成 B，A 的结构树不该落进快照"
    );
    drop(state);
    let _ = std::fs::remove_dir_all(&root_a);
    let _ = std::fs::remove_dir_all(&root_b);
}

// ==================== A1：默认连接（U3） ====================

/// U3：按钮文案三种状态都如实显示（记录值指向已删除的连接时不能静默变「未设置」）。
#[test]
fn default_connection_label_reports_missing_option() {
    let mut snapshot = SettingsSnapshot::default();
    assert_eq!(default_connection_label(&snapshot), "默认连接：未设置");

    snapshot.connection_options = vec![
        ConnectionOption {
            id: "G_a".to_string(),
            name: "分析库".to_string(),
        },
        ConnectionOption {
            id: "G_b".to_string(),
            name: "业务库".to_string(),
        },
    ];
    snapshot.default_connection = Some("G_b".to_string());
    assert_eq!(default_connection_label(&snapshot), "默认连接：业务库");

    snapshot.default_connection = Some("G_gone".to_string());
    assert_eq!(
        default_connection_label(&snapshot),
        "默认连接：G_gone（已不可用）"
    );
}

/// U3：写默认连接走服务落盘，只读模式被拦（置灰是第一道，拦截是第二道）。
#[gpui_kit::test]
fn default_connection_write_respects_read_only(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    // 真项目目录：写默认连接要落到 `.RSmeta/config/settings.json`
    let root = temp_root("default-conn");
    let _ = std::fs::remove_dir_all(&root);
    crate::ProjectStore::create("默认连接项目", &root).expect("建项目");
    host.set_current(Some(OpenProject::new(root.clone(), "默认连接项目")));
    let (host, _inputs, cx) = open_harness(cx, host);

    // 快照：新项目 = 不设默认
    cx.update(|_, cx| load_settings_snapshot(&host, cx));
    {
        let state = host.state.borrow();
        assert!(state.settings.loaded);
        assert_eq!(state.settings.default_connection, None);
    }
    // 候选由宿主注入（测试里直接给）
    host.state.borrow_mut().settings.connection_options = vec![ConnectionOption {
        id: "G_a".to_string(),
        name: "分析库".to_string(),
    }];

    cx.update(|window, cx| set_default_connection(&host, Some("G_a".to_string()), window, cx));
    assert_eq!(
        crate::service::load_default_connection(&root).expect("读磁盘"),
        Some("G_a".to_string()),
        "默认连接应已落盘"
    );
    {
        let state = host.state.borrow();
        assert_eq!(state.settings.default_connection.as_deref(), Some("G_a"));
        assert_eq!(
            default_connection_label(&state.settings),
            "默认连接：分析库"
        );
        assert!(
            state
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("默认连接")),
            "实际：{:?}",
            state.notice
        );
    }

    // 「项目」页里设置块与列表同屏画得出来
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 只读：拦下、给提示、不动磁盘
    host.state.borrow_mut().read_only = true;
    cx.update(|window, cx| set_default_connection(&host, Some("G_b".to_string()), window, cx));
    assert!(
        host.state
            .borrow()
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("只读模式")),
        "只读应被拦截"
    );
    assert_eq!(
        crate::service::load_default_connection(&root).expect("读磁盘"),
        Some("G_a".to_string()),
        "只读不该改磁盘"
    );

    let _ = std::fs::remove_dir_all(&root);
}

// ==================== C5：搜索 facet 语法 ====================

/// C5：facet 解析——未知键 / 空值 / 半截值一律回落到自由文本（不失字、不清列表）。
#[test]
fn search_facets_parse_known_keys_only() {
    let query = parse_search("风控 状态:offline 固定:是 锁:否");
    assert_eq!(query.free, "风控");
    assert_eq!(query.status.as_deref(), Some("offline"));
    assert_eq!(query.pinned, Some(true));
    assert_eq!(query.locked, Some(false));
    assert!(query.has_facet());

    // 「全部」= 解除状态约束；其余键不认就当日志文本
    assert_eq!(parse_search("状态:全部").status, None);
    assert_eq!(
        parse_search("状态:离").free,
        "状态:离",
        "半截值不该清空列表"
    );
    assert_eq!(parse_search("状态:").free, "状态:", "只有键没有值也回落");
    assert_eq!(
        parse_search("描述:报表").free,
        "描述:报表",
        "未知键不装 facet"
    );

    // 盘符 / URL 里的冒号不会被误当 facet
    assert_eq!(parse_search("C:\\data").free, "C:\\data");
    assert!(!parse_search("C:\\data").has_facet());
    assert!(!parse_search("").has_facet());

    // 布尔值多写法
    assert_eq!(parse_search("固定:true").pinned, Some(true));
    assert_eq!(parse_search("固定:0").pinned, Some(false));
    assert_eq!(parse_search("固定:maybe").free, "固定:maybe");
}

/// C5：facet 与自由文本 / 状态筛选按钮**叠加（AND）**。
#[test]
fn search_facets_narrow_the_list_with_and_semantics() {
    let mut offline = summary("p-off", "风控离线库", "offline");
    offline.description = Some("月末对账用的".to_string());
    let mut pinned = summary("p-pin", "置顶的报表库", "active");
    pinned.is_pinned = true;
    let mut locked = summary("p-lock", "被占用的库", "active");
    locked.lock = Some(crate::LockInfo {
        pid: 4242,
        acquired_at: chrono::Utc::now(),
    });
    let items = vec![
        offline,
        pinned,
        locked,
        summary("p-plain", "普通库", "active"),
    ];

    // facet 单独生效
    assert_eq!(
        visible_items(&items, "状态:offline", StatusFilter::All).len(),
        1
    );
    assert_eq!(visible_items(&items, "固定:是", StatusFilter::All).len(), 1);
    assert_eq!(visible_items(&items, "锁:是", StatusFilter::All).len(), 1);
    assert_eq!(visible_items(&items, "锁:否", StatusFilter::All).len(), 3);

    // facet ∩ 自由文本（描述也参与匹配）
    assert_eq!(
        visible_items(&items, "状态:offline 对账", StatusFilter::All).len(),
        1
    );
    assert_eq!(
        visible_items(&items, "状态:offline 报表", StatusFilter::All).len(),
        0,
        "自由文本仍是约束"
    );

    // facet ∩ 状态筛选按钮（两边都要过）
    assert_eq!(
        visible_items(&items, "固定:是", StatusFilter::Active).len(),
        1
    );
    assert_eq!(
        visible_items(&items, "固定:是", StatusFilter::Offline).len(),
        0,
        "筛选按钮与 facet 取交集"
    );
}

// ==================== C3：卡片菜单（`⋯` 下拉与右键菜单同源） ====================

/// C3：卡片命令集按**视图 / 路径状态**分支，只读时写命令全置灰、读命令保留。
#[test]
fn card_menu_spec_branches_and_gates_read_only() {
    let shape = |entries: Vec<ProjectMenuEntry>| -> Vec<(&'static str, bool)> {
        entries.into_iter().map(|e| (e.label, e.enabled)).collect()
    };
    let active = summary("p-card", "活跃项目", "active");

    // 可写 · 路径正常：打开 / 固定 / 显示位置 / 移出（软删）/ 删数据
    assert_eq!(
        shape(card_menu_entries(&active, PickerTab::Recent, false)),
        vec![
            ("打开", true),
            ("固定", true),
            ("在资源管理器中显示", true),
            ("移出列表", true),
            ("删除数据…", true),
        ]
    );

    // 已固定：文案翻转（同一个 id，动作相反）
    let mut pinned = active.clone();
    pinned.is_pinned = true;
    assert_eq!(
        card_menu_entries(&pinned, PickerTab::Recent, false)[1].label,
        "取消固定"
    );

    // 只读：写命令全灰，读命令（打开 / 显示位置）保留
    assert_eq!(
        shape(card_menu_entries(&active, PickerTab::Recent, true)),
        vec![
            ("打开", true),
            ("固定", false),
            ("在资源管理器中显示", true),
            ("移出列表", false),
            ("删除数据…", false),
        ],
        "只读只挡写命令"
    );

    // 路径失效：重新定位 + 移出（无显示位置 / 删数据）；不能去资源管理器里显示一个不存在的目录
    let mut invalid = active.clone();
    invalid.path_exists = false;
    assert_eq!(
        shape(card_menu_entries(&invalid, PickerTab::Recent, false)),
        vec![
            ("打开", true),
            ("固定", true),
            ("重新定位…", true),
            ("移出列表", true),
        ]
    );

    // 已移除视图：只剩恢复
    assert_eq!(
        shape(card_menu_entries(&active, PickerTab::Removed, false)),
        vec![("打开", true), ("固定", true), ("恢复", true)]
    );
}

// ==================== E1：只读拦截的其他路径 ====================

/// E1/C3：卡片写命令的只读判据是**目标项目**，不是「一律只读」。
///
/// 只读锁保护的是当前项目自己的 `.RSmeta`；项目中心（覆盖层）里别的项目不在锁的范围，
/// 固定 / 归档 / 移出 / 删除都该照常可用，不能被当前项目的只读态连坐。
#[test]
fn card_write_lock_applies_only_to_current_project() {
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let current = summary("p-now", "当前项目", "active");

    // 没有当前项目：名册里没有条目在锁的范围内，只读态不该拦
    host.state.borrow_mut().read_only = true;
    assert!(!item_write_locked(&host, &current), "无当前项目时不该拦");

    // 当前项目自身：拦
    host.set_current(Some(OpenProject::new(current.path.clone(), "当前项目")));
    assert!(item_write_locked(&host, &current), "当前项目自身要拦");

    // 别的项目：同一只读态下放行
    let mut other = current.clone();
    other.id = "p-other".to_string();
    other.name = "别的项目".to_string();
    other.path = PathBuf::from("C:/tmp/rds-other");
    assert!(
        !item_write_locked(&host, &other),
        "别的项目不该被当前项目的只读态连坐"
    );

    // 非只读：一律不拦
    host.state.borrow_mut().read_only = false;
    assert!(!item_write_locked(&host, &current));
}

/// E1：卡片动作里的条底守卫与置灰同一判据——目标不是当前项目时照常执行。
#[gpui_kit::test]
fn card_action_read_guard_follows_target_project(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let current = summary("p-now", "当前项目", "active");
    host.set_current(Some(OpenProject::new(current.path.clone(), "当前项目")));
    host.state.borrow_mut().read_only = true;
    let (host, _inputs, cx) = open_harness(cx, host);

    // 别的项目：动作放行（全局名册未初始化 → 写盘失败进 picker.error，但**不该**出现只读提示）
    let mut other = current.clone();
    other.id = "p-other".to_string();
    other.path = PathBuf::from("C:/tmp/rds-other");
    cx.update(|_, cx| toggle_pin(&host, &other, cx));
    assert!(
        host.state.borrow().notice.is_none(),
        "别的项目不该被只读拦下，实际：{:?}",
        host.state.borrow().notice
    );

    // 当前项目：动作被拦，给只读提示
    cx.update(|_, cx| toggle_pin(&host, &current, cx));
    assert_eq!(
        host.state.borrow().notice.as_deref(),
        Some("只读模式：不允许固定")
    );
}

/// E1：只读不止挡「改项目信息」——归档与创建版本快照同样被拦（各自给提示）。
#[gpui_kit::test]
fn read_only_blocks_archive_and_version_snapshot(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let root = temp_root("read-only-more");
    let _ = std::fs::remove_dir_all(&root);
    crate::ProjectStore::create("只读项目", &root).expect("建项目");
    host.set_current(Some(OpenProject::new(root.clone(), "只读项目")));
    host.state.borrow_mut().read_only = true;
    let (host, inputs, cx) = open_harness(cx, host);

    // 归档
    cx.update(|window, cx| toggle_archive(&host, window, cx));
    assert!(
        host.state
            .borrow()
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("只读模式")),
        "归档应被只读拦下，实际：{:?}",
        host.state.borrow().notice
    );

    // 创建版本快照
    cx.update(|window, cx| {
        inputs
            .version_msg
            .update(cx, |s, cx| s.set_value("只读下的快照尝试", window, cx));
    });
    cx.update(|window, cx| create_version_action(&host, &inputs, window, cx));
    assert!(
        host.state
            .borrow()
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("只读模式")),
        "创建版本应被只读拦下"
    );

    // 磁盘上不该多出版本记录（名册/本体都没被碰）
    let versions = crate::service::list_versions(&root).expect("列版本");
    assert!(versions.is_empty(), "只读不该写版本台账");

    // 删除版本同属写操作：只读下连确认态都不该进
    cx.update(|_, cx| request_version_delete(&host, "any-id", cx));
    assert!(
        host.state.borrow().version_delete_confirm.is_none(),
        "只读不该进入删除确认态"
    );

    let _ = std::fs::remove_dir_all(&root);
}

// ==================== B1/C4：菜单规格与键盘可达 ====================

/// 菜单规格是「菜单长什么样」的唯一权威来源（渲染只按 id 挂事件）。
#[test]
fn menu_spec_greys_out_write_commands_in_read_only() {
    let writable: Vec<(&str, bool)> = project_menu_entries(false, false)
        .iter()
        .map(|e| (e.label, e.enabled))
        .collect();
    assert_eq!(
        writable,
        vec![
            ("新建项目…", true),
            ("打开现有目录…", true),
            ("项目中心…", true),
            // 「项目设置…」已删：与「项目中心…」同一目的地（设置 → 项目页）
            ("重命名…", true),
            ("在资源管理器中显示", true),
            ("归档", true),
            ("关闭项目", true),
        ],
        "可写模式：全部可用，且没有只读提示项"
    );

    let read_only: Vec<(&str, bool)> = project_menu_entries(true, false)
        .iter()
        .map(|e| (e.label, e.enabled))
        .collect();
    assert_eq!(
        read_only,
        vec![
            ("只读：写操作不可用", false),
            // 创建 / 打开作用于别的目录，不写当前项目：只读时仍可用
            ("新建项目…", true),
            ("打开现有目录…", true),
            ("项目中心…", true),
            ("重命名…", false),
            ("在资源管理器中显示", true),
            ("归档", false),
            ("关闭项目", true),
        ],
        "只读模式：写命令置灰，读命令与出口保持可用"
    );
}

/// 归档项按状态出文案 + 对勾（原「归档 / 取消归档」看不出当前状态）。
#[test]
fn menu_spec_archive_item_reflects_state() {
    let draft = project_menu_entries(false, false);
    let archive = draft.iter().find(|e| e.id == "archive").expect("归档项");
    assert_eq!(archive.label, "归档", "未归档时文案是「归档」");
    assert!(!archive.checked, "未归档时不带对勾");

    let archived = project_menu_entries(false, true);
    let archive = archived.iter().find(|e| e.id == "archive").expect("归档项");
    assert_eq!(archive.label, "取消归档", "已归档时文案是「取消归档」");
    assert!(archive.checked, "已归档时带对勾");
}

/// 分隔线位置：只读提示与「新建项目」之间、「项目中心」与创建入口之间、列表尾部两项之前。
#[test]
fn menu_spec_keeps_escape_hatches_without_leading_separator() {
    for read_only in [false, true] {
        let entries = project_menu_entries(read_only, false);
        assert!(
            !entries[0].separator_before,
            "首项上方不该有分隔线（read_only={read_only}）"
        );
        assert!(
            entries
                .iter()
                .any(|e| e.id == "close" && e.separator_before),
            "「关闭项目」应与上方命令分开"
        );
        // 只读提示与后续命令之间要有分隔线（提示项当时是首项，分隔线落在「新建项目」上）。
        let new_item = entries
            .iter()
            .position(|e| e.id == "new")
            .expect("新建项目项");
        assert_eq!(entries[new_item].separator_before, read_only);
        // 创建 / 打开入口与「项目中心」之间有分隔线（两类不同语义）。
        let switch = entries
            .iter()
            .position(|e| e.id == "switch")
            .expect("项目中心项");
        assert!(entries[switch].separator_before, "创建入口应与项目中心分开");
    }
}

/// 两种模式的菜单都构造得出来（禁用项 / 分隔线 / 事件闭包类型全部跑一遍）。
#[gpui_kit::test]
fn title_bar_menu_builds_in_both_modes(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    host.set_current(Some(OpenProject::new(temp_root("menu"), "菜单项目")));
    let (host, inputs, cx) = open_harness(cx, host);

    for read_only in [false, true] {
        host.state.borrow_mut().read_only = read_only;
        let menu = cx.update(|window, cx| {
            PopupMenu::build(window, cx, {
                let host = host.clone();
                let inputs = inputs.clone();
                move |menu, _, _| build_project_menu(menu, &host, &inputs)
            })
        });
        assert!(
            !cx.update(|_, cx| menu.read(cx).is_empty()),
            "菜单不应为空（read_only={read_only}）"
        );
    }
}

/// 菜单真渲染后的硬指标：宽度 / 文案不出界 / 分隔线不是菜单项 / 禁用态进无障碍树。
///
/// 背景（2026-11-26 实测）：`PopupMenuItem::Item` 的标签在 `w_full()` 容器里，不参与菜单
/// 宽计算；菜单默认只有 128 宽，长文案会画到菜单右缘之外（弹层不裁剪）。所以这里断的是
/// 「菜单宽 ≥ 200」+「每条菜单项都在菜单边界内」+「每行都有名字」+「禁用项 disabled=真」。
#[gpui_kit::test]
fn menu_render_is_wide_enough_and_separators_are_not_items(cx: &mut TestAppContext) {
    use gpui_kit::base::test_support::snapshots;
    use gpui_kit::test::TestWindowExt as _;

    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    host.set_current(Some(OpenProject::new(temp_root("menu-win"), "菜单项目")));
    let (host, _inputs, cx) = open_harness(cx, host);
    {
        // 只读 + 已归档：一次性覆盖到说明行、两条禁用写命令与归档文案/勾选。
        let mut state = host.state.borrow_mut();
        state.read_only = true;
        state.current_archived = true;
    }

    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    cx.update(|window, cx| window.click("harness-project-menu", cx));
    cx.update(|window, cx| {
        for _ in 0..4 {
            window.refresh();
            window.draw(cx).clear(cx);
        }
    });

    let menu = cx
        .update(|window, _| window.try_find("popup-menu"))
        .expect("点触发器后菜单应当打开");
    let menu_bounds = menu.bounds();
    assert!(
        menu_bounds.size.width >= px(200.),
        "菜单最小宽 200（实测 {:?}）",
        menu_bounds.size.width
    );

    // 只看菜单子树里的观测项。
    let rows: Vec<_> = cx
        .update(|window, _| snapshots(window))
        .into_iter()
        .filter(|s| {
            let path: Vec<String> = s.path().iter().map(|id| format!("{id:?}")).collect();
            path.join(" > ").contains("popup-menu")
        })
        .collect();

    let items: Vec<_> = rows
        .iter()
        .filter(|s| s.role() == Some(gpui_kit::Role::MenuItem))
        .collect();
    // 只读说明行走 `PopupMenuItem::label`——说明行不是命令，kit 1.1.0 起它不带 MenuItem
    // 角色，所以这里只剩 7 条真命令（两条分隔线同样不算菜单项）。
    assert_eq!(
        items.len(),
        7,
        "菜单行数应等于命令条数（说明行与两条分隔线都不算菜单项）"
    );
    assert!(
        rows.iter().any(|s| s.label() == Some("只读：写操作不可用")),
        "只读说明行仍要在无障碍树里（只是不占菜单项角色）"
    );
    assert!(
        items.iter().all(|s| s.label().is_some()),
        "每条菜单项都要有名字；无名字的 2px 项就是被暴露成菜单项的分隔线"
    );

    let labels: Vec<&str> = items.iter().filter_map(|s| s.label()).collect();
    for expected in [
        "新建项目…",
        "打开现有目录…",
        "项目中心…",
        "重命名…",
        "在资源管理器中显示",
        "取消归档",
        "关闭项目",
    ] {
        assert!(
            labels.contains(&expected),
            "菜单缺少「{expected}」：{labels:?}"
        );
    }
    assert!(
        !labels.contains(&"项目设置…"),
        "「项目设置…」与「项目中心…」同目的地，应已删除"
    );

    // 不能画到菜单外：每条菜单项的水平边界都在菜单边界里。
    for s in &items {
        let b = s.bounds();
        assert!(
            b.left() >= menu_bounds.left() - px(0.5) && b.right() <= menu_bounds.right() + px(0.5),
            "菜单项 {:?} 越出菜单边界：{b:?} vs {menu_bounds:?}",
            s.label()
        );
    }

    // 禁用态进无障碍树（重命名 + 取消归档；只读说明行不是菜单项，单独在上面断言存在）。
    for label in ["重命名…", "取消归档"] {
        let row = items
            .iter()
            .find(|s| s.label() == Some(label))
            .unwrap_or_else(|| panic!("找不到「{label}」"));
        assert_eq!(row.disabled(), Some(true), "「{label}」应报告 disabled");
    }
    // 读命令不报禁用。
    let reveal = items
        .iter()
        .find(|s| s.label() == Some("在资源管理器中显示"))
        .expect("显示位置项");
    assert_ne!(reveal.disabled(), Some(true), "读命令不该被标成禁用");

    // 已归档 → 「取消归档」带勾。
    let archive = items
        .iter()
        .find(|s| s.label() == Some("取消归档"))
        .expect("归档项");
    assert_eq!(archive.checked(), Some(true), "已归档项应报告 checked");
}

/// C4：选择器控件语义组件化后（TabBar / DropdownMenu / Button）键盘与回调同路——
/// 焦点能 Tab 序到达控件；Tab / 菜单项挂的 on_click 与 `set_tab` / `set_sort` /
/// `set_status_filter` 是同一函数，状态变更即操作生效。
/// 注：gpui-kit 0.7.1 的 TabBar 不把 Tab 纳入 Tab 焦点序（组件现状，连接对话框迁移后
/// 同口径），因此不再逐个模拟「停到 Tab 按 Enter」，改为焦点可达 + 回调同路双层断言。
#[gpui_kit::test]
fn picker_controls_receive_focus_and_actions_change_state(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let (host, _inputs, cx) = open_harness(cx, host);

    // 先画一帧（Tab 顺序来自上一帧布局），再点一下窗口把键盘事件交给它。
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_click(point(px(2.), px(2.)), Modifiers::default());

    // 焦点可达：Tab 键能停到选择器控件（Input / DropdownMenu 触发器 / 侧栏 Button）。
    let mut focused = 0usize;
    for _ in 0..12 {
        cx.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
        });
        if cx.update(|window, cx| window.focused(cx)).is_some() {
            focused += 1;
        }
    }
    assert!(focused > 0, "Tab 应当能停到选择器控件（焦点句柄非空）");

    // 回调同路：与 TabBar on_click / 菜单项 on_click 是同一函数。
    cx.update(|_, cx| set_tab(&host, PickerTab::All, cx));
    assert_eq!(host.state.borrow().picker.tab, PickerTab::All);
    cx.update(|_, cx| set_sort(&host, ProjectSort::Created, cx));
    assert_eq!(host.state.borrow().picker.sort, ProjectSort::Created);
    assert_eq!(
        rec.saved_sort.borrow().as_ref(),
        Some(&ProjectSort::Created)
    );
    cx.update(|_, cx| set_status_filter(&host, StatusFilter::Archived, cx));
    assert_eq!(
        host.state.borrow().picker.status_filter,
        StatusFilter::Archived
    );
}

/// C：状态筛选菜单 = 全部状态、顺序稳定、当前项勾选（渲染与回调共用同一判据）。
#[test]
fn status_filter_menu_specs_order_and_check() {
    let all = status_filter_menu_entries(StatusFilter::All);
    let keys: Vec<StatusFilter> = all.iter().map(|s| s.filter).collect();
    assert_eq!(
        keys,
        StatusFilter::ALL.to_vec(),
        "菜单项 = 全部状态、顺序稳定"
    );
    assert!(
        all.iter()
            .all(|s| s.checked == (s.filter == StatusFilter::All)),
        "仅当前项勾选"
    );
    let archived = status_filter_menu_entries(StatusFilter::Archived);
    assert!(
        archived
            .iter()
            .find(|s| s.filter == StatusFilter::Archived)
            .is_some_and(|s| s.checked),
        "切到 Archived 后该项勾选"
    );
}

/// C：排序菜单 = 全部排序、顺序稳定、当前项勾选（渲染与回调共用同一判据）。
#[test]
fn sort_menu_specs_order_and_check() {
    let all = sort_menu_entries(ProjectSort::LastOpened);
    let keys: Vec<ProjectSort> = all.iter().map(|s| s.sort).collect();
    assert_eq!(
        keys,
        ProjectSort::ALL.to_vec(),
        "菜单项 = 全部排序、顺序稳定"
    );
    assert!(
        all.iter()
            .all(|s| s.checked == (s.sort == ProjectSort::LastOpened)),
        "仅当前项勾选"
    );
}

/// 新建对话框的行内提示必须**随键入即时出现**，不能等下一次别的事件把对话框重绘。
#[gpui_kit::test]
fn create_dialog_inline_hint_updates_while_typing(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);

    let (host, inputs, cx) = open_harness(cx, host);
    cx.update(|window, cx| open_create_dialog(&host, &inputs, window, cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        cx.debug_bounds("create-name-hint").is_none(),
        "开框时名称还空，不该报红"
    );
    assert!(
        cx.debug_bounds("create-location-hint").is_none(),
        "开框时位置是默认值（数据根下 projects/），不该报红"
    );

    // 键入非法名（含路径分隔符）→ 名称提示应当立刻画出来。
    cx.update(|window, cx| {
        inputs
            .create_name
            .update(cx, |s, cx| s.insert("a/b", window, cx));
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("create-name-hint").is_some(),
        "键入非法名后提示要立刻出现"
    );

    // 键入一个不存在的位置 → 位置提示应当立刻画出来（这条会走目录探测）。
    cx.update(|window, cx| {
        inputs
            .create_location
            .update(cx, |s, cx| s.insert("C:\\rds_hint_不存在_", window, cx));
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("create-location-hint").is_some(),
        "位置不存在时提示要立刻出现"
    );
}

/// 新建对话框「位置」的行内提示：六个分支，判据与 `service::create` 同源。
#[test]
fn location_hint_matches_create_preconditions() {
    let root = temp_root("create-hint");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("建父目录");

    // 1) 位置为空 → 先报必填，不看名称
    assert_eq!(location_hint("   ", ""), Some("请选择项目位置".to_string()));

    // 2) 位置不存在 → 提示里带上具体路径
    let missing = root.join("不存在目录");
    let hint = location_hint(&missing.to_string_lossy(), "新项目").expect("应提示");
    assert!(hint.starts_with("位置不存在："), "实际提示：{hint}");

    // 3) 名称没填 → 不预判目录状态（否则一打开对话框就红一片）
    assert_eq!(location_hint(&root.to_string_lossy(), ""), None);

    // 4) 目标已是项目 → 引导改走「打开」
    let existing = root.join("已存在项目");
    std::fs::create_dir_all(existing.join(crate::service::RS_META_DIR_NAME)).expect("建 .RSmeta");
    assert_eq!(
        location_hint(&root.to_string_lossy(), "已存在项目"),
        Some("该目标目录已是项目，请直接打开".to_string())
    );

    // 5) 目标非空且非项目 → 换名字或换空目录
    let non_empty = root.join("非空目录");
    std::fs::create_dir_all(&non_empty).expect("建非空目录");
    std::fs::write(non_empty.join("keep.txt"), b"x").expect("写文件");
    assert_eq!(
        location_hint(&root.to_string_lossy(), "非空目录"),
        Some("目标目录非空，请换一个名称或选择空目录".to_string())
    );

    // 6) 名称不合法（空 / 含分隔符）→ 目标路径还不成立，不预判（名称行自己会报错）
    assert_eq!(location_hint(&root.to_string_lossy(), "a/b"), None);
    assert_eq!(location_hint(&root.to_string_lossy(), "a\\b"), None);
    assert_eq!(
        location_hint(&root.to_string_lossy(), "x".repeat(65).as_str()),
        None
    );

    // 7) 空目录 / 目标尚不存在 → 无提示，交给提交
    std::fs::create_dir_all(root.join("空目录")).expect("建空目录");
    assert_eq!(location_hint(&root.to_string_lossy(), "空目录"), None);
    assert_eq!(location_hint(&root.to_string_lossy(), "全新名字"), None);
}

/// 「打开现有项目」的行内提示：五分支，文案与 `submit_open_folder` 逐字一致。
#[test]
fn folder_hint_matches_open_preconditions() {
    let root = temp_root("open-hint");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("建父目录");

    // 1) 空 → 必填（与提交时同一句）
    assert_eq!(folder_hint("  "), Some("请输入项目目录".to_string()));

    // 2) 不存在 → 带上具体路径
    let missing = root.join("不存在目录");
    let hint = folder_hint(&missing.to_string_lossy()).expect("应提示");
    assert!(hint.starts_with("目录不存在："), "实际提示：{hint}");

    // 3) 非空且无 .RSmeta → 说清为什么打不开
    let non_empty = root.join("非空目录");
    std::fs::create_dir_all(&non_empty).expect("建非空目录");
    std::fs::write(non_empty.join("keep.txt"), b"x").expect("写文件");
    assert_eq!(
        folder_hint(&non_empty.to_string_lossy()),
        Some("目录不是项目（缺少 .RSmeta），且非空，无法作为项目打开".to_string())
    );

    // 4) 空目录 → 不提示（提交时会问「在空目录创建项目？」）
    let empty = root.join("空目录");
    std::fs::create_dir_all(&empty).expect("建空目录");
    assert_eq!(folder_hint(&empty.to_string_lossy()), None);

    // 5) 已是项目 → 不提示（直接可开）
    let existing = root.join("已存在项目");
    std::fs::create_dir_all(existing.join(crate::service::RS_META_DIR_NAME)).expect("建 .RSmeta");
    assert_eq!(folder_hint(&existing.to_string_lossy()), None);
}

/// 「打开现有项目」的提示要随路径变化重算：非空非项目报红，换成空目录立刻变干净。
#[gpui_kit::test]
fn open_folder_dialog_hint_flags_non_project_dir(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    let root = temp_root("open-hint-live");
    let non_empty = root.join("非空目录");
    std::fs::create_dir_all(&non_empty).expect("建非空目录");
    std::fs::write(non_empty.join("keep.txt"), b"x").expect("写文件");
    let empty = root.join("空目录");
    std::fs::create_dir_all(&empty).expect("建空目录");

    let (host, inputs, cx) = open_harness(cx, host);
    cx.update(|window, cx| open_folder_dialog(&host, &inputs, window, cx));

    let set_location = |cx: &mut VisualTestContext, path: &std::path::Path| {
        let value = path.to_string_lossy().to_string();
        cx.update(|window, cx| {
            inputs
                .create_location
                .update(cx, |s, cx| s.set_value(value, window, cx));
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
    };

    set_location(cx, &non_empty);
    assert!(
        cx.debug_bounds("open-folder-hint").is_some(),
        "非空非项目目录要立刻提示"
    );

    // 换成空目录：memo 必须跟着路径重算，提示要消失。
    set_location(cx, &empty);
    assert!(
        cx.debug_bounds("open-folder-hint").is_none(),
        "空目录不该报错（提交时会问是否在此创建）"
    );
}

/// `memo_hint` 只在 key 变化时重算：渲染闭包每帧读提示，不能每帧碰磁盘。
#[test]
fn memo_hint_recomputes_only_when_key_changes() {
    let cell: RefCell<Option<(String, Option<String>)>> = RefCell::new(None);
    let calls = std::cell::Cell::new(0usize);
    let get = |key: &str| {
        memo_hint(&cell, key.to_string(), || {
            calls.set(calls.get() + 1);
            Some(format!("提示 {key}"))
        })
    };

    assert_eq!(get("a").as_deref(), Some("提示 a"));
    assert_eq!(calls.get(), 1, "首次必然计算");

    assert_eq!(get("a").as_deref(), Some("提示 a"));
    assert_eq!(calls.get(), 1, "同 key 不重算（这是每帧路径）");

    assert_eq!(get("b").as_deref(), Some("提示 b"));
    assert_eq!(calls.get(), 2, "换 key 必须重算");

    // 无提示也是可缓存的结果：key 不变时不应反复探测。
    let cell2: RefCell<Option<(String, Option<String>)>> = RefCell::new(None);
    let calls2 = std::cell::Cell::new(0usize);
    let get2 = |key: &str| {
        memo_hint(&cell2, key.to_string(), || {
            calls2.set(calls2.get() + 1);
            None
        })
    };
    assert_eq!(get2("ok"), None);
    assert_eq!(get2("ok"), None);
    assert_eq!(calls2.get(), 1, "None 结果同样缓存");
}

/// 卡片状态文案：名册里的英文 key 一律翻成中文；认不出的**原样保留**（不悄悄吞成「活跃」）。
#[test]
fn status_labels_are_chinese_and_keep_unknown() {
    assert_eq!(status_label("active"), "活跃");
    assert_eq!(status_label("archived"), "已归档");
    assert_eq!(status_label("syncing"), "同步中");
    assert_eq!(status_label("offline"), "离线");
    assert_eq!(status_label("weird"), "weird", "未知状态不吞掉");
}

/// 卡片元信息行只补「最后打开」：状态已在首行带色显示，不再重复一遍。
#[test]
fn meta_line_shows_only_last_opened() {
    let mut item = summary("p-meta", "元信息项目", "archived");
    assert_eq!(meta_line(&item), "最后打开：从未打开");

    item.last_opened_at = Some("2026-11-23 01:00".to_string());
    let line = meta_line(&item);
    assert_eq!(line, "最后打开：2026-11-23 01:00");
    assert!(!line.contains("状态"), "状态不重复展示：{line}");
}

/// 概览「状态」= 归档状态 + 读写状态；快照没取到时用「—」，不编成「活跃」。
#[test]
fn settings_status_text_keeps_registry_state_and_access() {
    assert_eq!(
        settings_status_text(Some("archived"), false),
        "已归档 · 可写"
    );
    assert_eq!(settings_status_text(Some("active"), true), "活跃 · 只读");
    assert_eq!(settings_status_text(None, false), "— · 可写");
    assert_eq!(settings_status_text(Some("weird"), true), "weird · 只读");
}

/// 版本删除是两段式：第一步只进确认态（不删数据），第二步确认后才删台账行。
#[gpui_kit::test]
fn version_delete_is_two_step(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let root = temp_root("version-delete");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("建项目根");
    crate::ProjectStore::create("删除项目", &root).expect("建项目");

    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    host.set_current(Some(OpenProject::new(root.clone(), "删除项目")));
    let (host, _inputs, cx) = open_harness(cx, host);

    crate::service::create_version(&root, "第一条").expect("写第一条");
    crate::service::create_version(&root, "第二条").expect("写第二条");
    cx.update(|_, cx| load_settings_snapshot(&host, cx));

    let versions = host.state.borrow().settings.versions.clone();
    assert_eq!(versions.len(), 2, "快照该取到两条");
    let target = versions
        .iter()
        .find(|v| v.message == "第一条")
        .expect("有第一条")
        .id
        .clone();

    // 第一步：只进确认态
    cx.update(|_, cx| request_version_delete(&host, &target, cx));
    assert_eq!(
        host.state.borrow().version_delete_confirm.as_deref(),
        Some(target.as_str())
    );
    assert_eq!(
        crate::service::list_versions(&root).expect("列版本").len(),
        2,
        "第一步不该删数据"
    );

    // 取消
    cx.update(|_, cx| cancel_version_delete(&host, cx));
    assert!(host.state.borrow().version_delete_confirm.is_none());

    // 第二步：确认删除
    cx.update(|_, cx| request_version_delete(&host, &target, cx));
    cx.update(|window, cx| confirm_version_delete(&host, &target, window, cx));

    assert!(
        host.state.borrow().version_delete_confirm.is_none(),
        "删完清确认态"
    );
    assert!(
        host.state
            .borrow()
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("已删除版本记录")),
        "要有删除反馈，实际：{:?}",
        host.state.borrow().notice
    );
    let left = crate::service::list_versions(&root).expect("列版本");
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].message, "第二条");
    assert_eq!(
        host.state.borrow().settings.versions.len(),
        1,
        "删除后快照应同步"
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// 创建版本快照成功后要清空备注框：否则连点两次会写下两条一模一样的快照。
#[gpui_kit::test]
fn create_version_clears_note_after_success(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let root = temp_root("version-clear");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("建项目根");
    // 只有项目目录：`ProjectStore::create` 不碰全局名册（只写项目内 .RSmeta）。
    crate::ProjectStore::create("版本项目", &root).expect("建项目");

    let rec = Rc::new(Recorder::default());
    let host = test_host(&rec);
    host.set_current(Some(OpenProject::new(root.clone(), "版本项目")));
    let (host, inputs, cx) = open_harness(cx, host);

    cx.update(|window, cx| {
        inputs
            .version_msg
            .update(cx, |s, cx| s.set_value("第一次快照", window, cx));
    });
    cx.update(|window, cx| create_version_action(&host, &inputs, window, cx));

    assert!(
        host.state
            .borrow()
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("已创建版本快照")),
        "成功后要有反馈，实际：{:?}",
        host.state.borrow().notice
    );
    assert_eq!(
        cx.update(|_, cx| inputs.version_msg.read(cx).value().to_string()),
        "",
        "备注框应已清空"
    );
    assert_eq!(
        crate::service::list_versions(&root).expect("列版本").len(),
        1,
        "只该写下一条快照"
    );

    let _ = std::fs::remove_dir_all(&root);
}
