//! 导航面板单测（自 `nav_view.rs` 整体搬出，**逐字未改**）。
//!
//! 搬出的理由：测试占原文 1426 行（约 19%），与生产代码混在一屏里，
//! 改实现要跨过一千多行测试才能看到下一个函数。

#[cfg(test)]
// 注意：不通配导入（`use gpui_kit::*` 会把 gpui 的 `test` 宏带入作用域）。
use super::nav_type_badge;
use super::{
    EnqueueOutcome, NavBadgeStatus, NavViewState, RevealTarget, StagedOp, insight_schema_target,
    key_in_subtree, nav_badge_pulses, nav_data_target, nav_forget_attempt, nav_kind_icon,
    nav_load_is_retry, nav_merge_page, nav_object_type_label, nav_order_members, nav_relative_time,
    nav_reorder, nav_scope_tooltip, nav_search_hit_property, nav_search_hit_ref,
    nav_search_query_ready, nav_selection_is_persistable, nav_step, nav_type_label,
    nav_type_short_label, nav_view_data_sql, parse_nav_search, search_hit_row_id,
    search_hit_row_key,
};
use crate::commands::NavClearSearch;
use crate::model::{NavFolder, NavNode, NavNodeKind, NavPath, NavSource, ObjectKind, ObjectRef};
use crate::nav::capability::NavOp;
use crate::nav_rows::{NavRow, PlaceholderKind};
use property::PropertyKind;
use std::collections::HashSet;
use std::time::{Duration, SystemTime};
// 窗口级验收要用的两个 trait（显式导入，不通配：`use gpui_kit::*` 会把 `test` 宏带进来）。
use gpui_kit::{AppContext as _, Focusable as _, ParentElement as _, Pixels, Styled as _, point, px};

/// 定位验收用的最小宿主：只回答定位路径真会问到的两件事（是否已连 / 项目根）。
///
/// 单独放一层子模块：31 个方法全是样板，不污染本模块的可读性。
mod stub_host {
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::path::PathBuf;
    use std::rc::Rc;

    use gpui_kit::{App, Window};

    use crate::model::{ObjectRef, PropertyRequest};
    use crate::nav_host::{ConnectionProbe, NavFilters, NavHost, SavedViewMeta};
    use workbench_shell::model::{ConnectionItem, GroupFormSeed, QueryRequest, RightPanel};

    pub(super) struct StubNavHost {
        connected: RefCell<HashSet<String>>,
        connections: Vec<ConnectionItem>,
        /// 最近使用顺序（新→旧）：`note_connection_used` 维护，供排序用例断言。
        recent: RefCell<Vec<String>>,
        /// 项目根：默认 `None`（面板级状态就没有落点）；恢复类用例用它注入临时目录。
        root: Option<PathBuf>,
    }

    impl StubNavHost {
        pub(super) fn new(conn_id: &str) -> Self {
            let mut set = HashSet::new();
            set.insert(conn_id.to_string());
            Self {
                connected: RefCell::new(set),
                connections: vec![ConnectionItem {
                    id: conn_id.to_string(),
                    name: conn_id.to_string(),
                    driver: "sqlite".to_string(),
                    connected: true,
                    host: None,
                    port: None,
                    database: None,
                    schema: None,
                    description: None,
                    environment: None,
                    created_at: String::new(),
                    updated_at: String::new(),
                }],
                recent: RefCell::new(Vec::new()),
                root: None,
            }
        }

        /// 带项目根的宿主：面板级状态（选中 / 搜索词）从这里指定的目录读写。
        pub(super) fn with_project_root(mut self, root: PathBuf) -> Self {
            self.root = Some(root);
            self
        }
    }

    impl NavHost for StubNavHost {
        fn connections(&self) -> Vec<ConnectionItem> {
            self.connections.clone()
        }
        fn selected_index(&self) -> Option<usize> {
            None
        }
        fn project_root(&self) -> Option<PathBuf> {
            self.root.clone()
        }
        fn select_connection(&self, _index: Option<usize>, _cx: &mut App) {}
        fn notice(&self, _message: String, _cx: &mut App) {}
        fn notify_host(&self, _cx: &mut App) {}
        fn show_tags(&self, _cx: &App) -> bool {
            false
        }
        fn set_show_tags(&self, _value: bool, _cx: &mut App) {}
        fn show_scope(&self, _cx: &App) -> bool {
            false
        }
        fn set_show_scope(&self, _value: bool, _cx: &mut App) {}
        fn show_chips(&self, _cx: &App) -> bool {
            true
        }
        fn set_show_chips(&self, _value: bool, _cx: &mut App) {}
        fn show_search(&self, _cx: &App) -> bool {
            true
        }
        fn set_show_search(&self, _value: bool, _cx: &mut App) {}
        fn auto_connect_on_startup(&self, _cx: &App) -> bool {
            false
        }
        fn show_inline_stats(&self, _cx: &App) -> bool {
            false
        }
        fn set_show_inline_stats(&self, _value: bool, _cx: &mut App) {}
        fn show_inline_comment(&self, _cx: &App) -> bool {
            false
        }
        fn set_show_inline_comment(&self, _value: bool, _cx: &mut App) {}
        fn show_inline_size(&self, _cx: &App) -> bool {
            false
        }
        fn set_show_inline_size(&self, _value: bool, _cx: &mut App) {}
        fn set_row_estimate(&self, _value: bool, _cx: &mut App) {}
        fn source_short_code(&self, _cx: &App) -> bool {
            false
        }
        fn set_source_short_code(&self, _value: bool, _cx: &mut App) {}
        fn show_name_type_short(&self, _cx: &App) -> bool {
            false
        }
        fn type_short(&self, type_id: &str, _cx: &App) -> String {
            type_id.to_uppercase().chars().take(2).collect()
        }
        fn nav_filters(&self, _cx: &App) -> NavFilters {
            NavFilters::default()
        }
        fn set_nav_filters(&self, _filters: NavFilters, _cx: &mut App) {}
        fn is_connected(&self, conn_id: &str) -> bool {
            self.connected.borrow().contains(conn_id)
        }
        fn connect(&self, _conn_id: &str) -> Result<(), String> {
            Ok(())
        }
        fn disconnect(&self, _conn_id: &str) -> Result<(), String> {
            Ok(())
        }
        fn connection_probe(&self) -> ConnectionProbe {
            |_, _| Err("stub 不做真探测".to_string())
        }
        fn recent_connection_ids(&self) -> Vec<String> {
            self.recent.borrow().clone()
        }
        fn note_connection_used(&self, conn_id: &str) {
            let mut recent = self.recent.borrow_mut();
            recent.retain(|id| id != conn_id);
            recent.insert(0, conn_id.to_string());
        }
        fn reload_connections(&self, _cx: &mut App) {}
        fn copy_connection(&self, _from_id: &str, _new_name: &str) -> Result<(), String> {
            Ok(())
        }
        fn delete_connection(&self, _conn_id: &str) -> Result<String, String> {
            Ok(String::new())
        }
        fn show_properties(&self, _request: PropertyRequest, _window: &mut Window, _cx: &mut App) {}
        fn open_query(&self, _request: QueryRequest, _cx: &mut App) {}
        fn open_console(&self, _conn_id: &str, _cx: &mut App) {}
        fn edit_connection(&self, _conn_id: &str, _window: &mut Window, _cx: &mut App) {}
        fn new_connection(&self, _window: &mut Window, _cx: &mut App) {}
        fn open_group_form(
            &self,
            _seed: GroupFormSeed,
            _window: &mut Window,
            _cx: &mut App,
            _on_submit: Rc<dyn Fn(Option<String>, String, Option<String>, &mut App)>,
        ) {
        }
        fn open_cache_dialog(&self, _window: &mut Window, _cx: &mut App) {}
        fn open_group_manager(&self, _window: &mut Window, _cx: &mut App) {}
        fn open_tag_manager(&self, _window: &mut Window, _cx: &mut App) {}
        fn open_tag_assign_dialog(&self, _conn_id: &str, _window: &mut Window, _cx: &mut App) {}
        fn list_tags_for(&self, _conn_id: &str) -> Vec<String> {
            Vec::new()
        }
        fn assign_tags(&self, _conn_id: &str, _tags: &[String], _cx: &mut App) {}
        fn all_tag_names(&self) -> Vec<String> {
            Vec::new()
        }
        fn open_visible_databases_dialog(
            &self,
            _conn_id: &str,
            _window: &mut Window,
            _cx: &mut App,
        ) {
        }
        fn saved_views(&self, _cx: &App) -> Vec<SavedViewMeta> {
            Vec::new()
        }
        fn save_saved_view(
            &self,
            _name: String,
            _filters: NavFilters,
            _cx: &mut App,
        ) -> Result<(), String> {
            Ok(())
        }
        fn delete_saved_view(&self, _name: &str, _cx: &mut App) -> Result<(), String> {
            Ok(())
        }
        fn open_saved_view_dialog(
            &self,
            _filters: NavFilters,
            _window: &mut Window,
            _cx: &mut App,
        ) {
        }
        fn open_manage_views_dialog(&self, _window: &mut Window, _cx: &mut App) {}
        fn visible_databases(
            &self,
            _conn_id: &str,
            _cx: &App,
        ) -> Option<std::collections::BTreeSet<String>> {
            // 测试替身：默认模式（None）——不干扰现有用例的树加载。
            None
        }
        fn set_visible_databases(
            &self,
            _conn_id: &str,
            _visible: Option<Vec<String>>,
            _cx: &mut App,
        ) {
        }
        fn row_estimate(&self, _cx: &App) -> bool {
            // 测试替身：默认开（行估计用例按此断言）。
            true
        }
        fn show_system_objects(&self, _conn_id: &str, _cx: &App) -> bool {
            // 测试替身：默认关（隐藏系统对象，不干扰现有用例的树加载）。
            false
        }
        fn object_mask(&self, _conn_id: &str, _cx: &App) -> crate::nav_host::ObjectMaskRule {
            // 测试替身：空规则 = 不过滤（mask 用例自行覆盖）。
            crate::nav_host::ObjectMaskRule::default()
        }
        fn set_object_mask(
            &self,
            _conn_id: &str,
            _rule: Option<crate::nav_host::ObjectMaskRule>,
            _cx: &mut App,
        ) {
        }
        fn global_mask(&self, _cx: &App) -> crate::nav_host::ObjectMaskRule {
            crate::nav_host::ObjectMaskRule::default()
        }
        fn set_global_mask(&self, _rule: crate::nav_host::ObjectMaskRule, _cx: &mut App) {}
        fn open_object_mask_dialog(
            &self,
            _conn_id: Option<&str>,
            _window: &mut Window,
            _cx: &mut App,
        ) {
        }
        fn open_right_panel(&self, _panel: RightPanel, _cx: &mut App) {}
        fn open_mock_panel(&self, _source: Option<ObjectRef>, _cx: &mut App) {}
        fn open_insight_table(&self, _source: ObjectRef, _cx: &mut App) {}
        fn open_insight_schema(&self, _schema: ObjectRef, _cx: &mut App) {}
    }
}

/// 播种定位要用的四层（连接 → catalog → schema → 表文件夹）已加载状态。
///
/// 为什么不用真连接：真链路要驱动 + 冷启动内省；定位的**决策**只依赖这四层的存在与否，
/// 所以把状态直接摆好，测的就是决策本身（真正的取数已由 engine / database 的分页测试钉住）。
fn seed_reveal_state(
    view: &super::NavView,
    conn: &str,
    catalog: &str,
    schema: &str,
    folder_children: Vec<NavNode>,
    folder_total: Option<usize>,
) {
    let catalog_key = NavNode::child_key(conn, &[catalog]);
    let schema_key = NavNode::child_key(conn, &[catalog, schema]);
    let folder_key = NavNode::child_key(conn, &[catalog, schema, NavFolder::Tables.key()]);
    let mut s = view.nav.borrow_mut();
    // 测试自己播行集合与展开态，**不从库恢复**：
    // 同进程的用例共用一个测试数据根（`paths::test_root` 按进程隔离），
    // 任何一个用例写了展开键，后来的用例就会把别人的展开态读进来（断言全乱）。
    // 想验证「恢复」的用例请另起（见 `panel_state_is_restored_on_the_next_open`：
    // 它们用独立的连接 id 与项目根）。
    s.state_loaded.insert(conn.to_string());
    s.panel_state_loaded = true;
    s.children.insert(
        conn.to_string(),
        vec![NavNode::new(
            catalog_key.clone(),
            catalog,
            conn,
            NavNodeKind::Catalog,
            true,
        )],
    );
    s.children.insert(
        catalog_key,
        vec![NavNode::new(
            schema_key.clone(),
            schema,
            conn,
            NavNodeKind::Schema,
            true,
        )],
    );
    s.children.insert(
        schema_key,
        vec![NavNode::new(
            folder_key.clone(),
            "表",
            conn,
            NavNodeKind::Folder(NavFolder::Tables),
            true,
        )],
    );
    s.children.insert(folder_key.clone(), folder_children);
    if let Some(total) = folder_total {
        s.child_total.insert(folder_key, total);
    }
}

fn table_node(conn: &str, catalog: &str, schema: &str, name: &str) -> NavNode {
    NavNode::new(
        NavNode::child_key(conn, &[catalog, schema, name]),
        name,
        conn,
        NavNodeKind::Table { row_estimate: None },
        true,
    )
}

/// 极小 root view：只为把 `NavView` 挂进窗口（断言都在状态上，不靠它渲染）。
struct RevealHarness {
    view: gpui_kit::Entity<super::NavView>,
    /// 面板宽度上限；`None` = 铺满窗口。
    ///
    /// 0.10.0 起，滚动容器里的 `w_full()` 内容不再"按未受约束宽度铺开"，
    /// 铺满窗口的 harness 里内容宽 == 视口宽，`ScrollHandle::max_offset()` 恒为 0
    /// —— 想测"横向滚轮真的推动视口"就必须自己把面板做窄（画布下界 30rem = 480px）。
    width: Option<gpui_kit::Pixels>,
}

impl gpui_kit::Render for RevealHarness {
    fn render(
        &mut self,
        _window: &mut gpui_kit::Window,
        _cx: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        let root = gpui_kit::div().size_full();
        match self.width {
            Some(w) => root.w(w).child(self.view.clone()),
            None => root.child(self.view.clone()),
        }
    }
}

/// 造一个挂着 `NavView` 的窗口（带 stub 宿主）。
fn open_nav_view<'a>(
    cx: &'a mut gpui_kit::TestAppContext,
    conn: &str,
) -> (
    gpui_kit::Entity<super::NavView>,
    &'a mut gpui_kit::VisualTestContext,
) {
    open_nav_view_with(cx, stub_host::StubNavHost::new(conn))
}

/// 同 [`open_nav_view`]，但宿主由调用方给（恢复类用例要带项目根）。
fn open_nav_view_with(
    cx: &mut gpui_kit::TestAppContext,
    host: stub_host::StubNavHost,
) -> (
    gpui_kit::Entity<super::NavView>,
    &mut gpui_kit::VisualTestContext,
) {
    open_nav_view_sized(cx, host, None)
}

/// 同 [`open_nav_view_with`]，但可把面板宽度夹窄（制造横向溢出的用例用）。
fn open_nav_view_sized(
    cx: &mut gpui_kit::TestAppContext,
    host: stub_host::StubNavHost,
    width: Option<gpui_kit::Pixels>,
) -> (
    gpui_kit::Entity<super::NavView>,
    &mut gpui_kit::VisualTestContext,
) {
    cx.update(gpui_kit::init);
    let host: std::rc::Rc<dyn crate::nav_host::NavHost> = std::rc::Rc::new(host);
    let (harness, cx) = cx.add_window_view(|_window, cx| {
        let view = cx.new(|cx| super::NavView::new(host, cx));
        RevealHarness { view, width }
    });
    cx.update(|_window, cx| window_draw(cx));
    let view = cx.update(|_window, cx| harness.read(cx).view.clone());
    (view, cx)
}

/// 一个**临时项目根**（同一用例内唯一；`.cargo/config.toml` 把 TEMP 钉在 `.rds/tmp`）。
fn temp_project_root(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rds_nav_panel_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir temp project root");
    dir
}

/// 空实现：窗口级用例不靠渲染断言，只需要窗口存在（焦点与实体生命周期）。
fn window_draw(_cx: &mut gpui_kit::App) {}

/// 重画一帧（窗口测试里推进 render）。
fn redraw(cx: &mut gpui_kit::VisualTestContext) {
    // gpui-fast 0.1.17 起，未被失效的保留子树在 `window.draw` 时被原样重放，
    // 不再重跑 render/paint/布局（见 vendor/gpui-component/src/lib.rs::test_redraw）。
    // 测试要观察"这次变更之后的帧"，必须 refresh 强制一帧。
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

/// 当前渲染出的**可见行顺序**（渲染期累积的键盘导航序列，与视口无关）。
fn visible_keys(view: &super::NavView) -> Vec<String> {
    view.nav_order
        .borrow()
        .iter()
        .map(|item| item.key.clone())
        .collect()
}

/// 建连成功自动重载**已展开**的连接根（修复「连接成功后树永不显示」）。
///
/// 建连是后台调度式（`nav_runtime::connect_entry`，修 UI 卡死时引入）：展开动作
/// 发生在连接注册进 `ConnectionManager` 之前，会先吃一次 `CONN_NOT_FOUND` 失败；
/// `apply_connect_results` 成功回填后，该连接**已展开的根**必须重新入队加载——
/// 否则树一直空着，用户得收起再展开一次（真机 app_run16 复现链路的回归测试）。
#[gpui_kit::test]
fn connect_success_reloads_expanded_root(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    // 前置：连接根已展开（用户点过），但尚未尝试加载（attempted 空）
    cx.update(|_window, cx| {
        view.read(cx)
            .nav
            .borrow_mut()
            .expanded
            .insert(conn.to_string());
    });
    cx.update(|_window, cx| {
        view.update(cx, |v, cx| {
            v.apply_connect_results(
                vec![crate::nav_jobs::ConnectResult {
                    conn_id: conn.to_string(),
                    ok: true,
                    message: String::new(),
                }],
                cx,
            );
        });
    });
    let (connected, attempted) = cx.update(|_window, cx| {
        let st = view.read(cx);
        let s = st.nav.borrow();
        (s.connected.contains(conn), s.attempted.contains(conn))
    });
    assert!(connected, "连接应标记为已连接");
    assert!(
        attempted,
        "已展开的连接根应自动重载入队（ensure_nav_loaded 的 attempted 痕迹）"
    );
}

/// 未展开的连接根：建连成功**不**自动重载（没有可重载的展开态，避免无谓扫描）。
#[gpui_kit::test]
fn connect_success_skips_collapsed_root(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_2";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        view.update(cx, |v, cx| {
            v.apply_connect_results(
                vec![crate::nav_jobs::ConnectResult {
                    conn_id: conn.to_string(),
                    ok: true,
                    message: String::new(),
                }],
                cx,
            );
        });
    });
    let (connected, attempted) = cx.update(|_window, cx| {
        let st = view.read(cx);
        let s = st.nav.borrow();
        (s.connected.contains(conn), s.attempted.contains(conn))
    });
    assert!(connected, "连接应标记为已连接");
    assert!(!attempted, "未展开的连接根不自动重载");
}

/// D9（#64）：`refresh_node` 刷新 catalog 子树——expanded 逐层保留（diff-merge 口径），
/// 子树内的定位窗 / 在途标记 / 选中锚点一并清空；子树外簿记不动。
#[gpui_kit::test]
fn refresh_node_keeps_expanded_and_clears_subtree_bookkeeping(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    let catalog_key = NavNode::child_key(conn, &["shop"]);
    let schema_key = NavNode::child_key(conn, &["shop", "public"]);
    let folder_key = NavNode::child_key(conn, &["shop", "public", NavFolder::Tables.key()]);
    let selected = NavNode::child_key(conn, &["shop", "public", "orders"]);
    let prefix = format!("{catalog_key}/");
    cx.update(|_window, cx| {
        let mut s = view.read(cx).nav.borrow_mut();
        for key in [conn, &catalog_key, &schema_key, &folder_key] {
            s.expanded.insert(key.to_string());
        }
        s.jumped.insert(folder_key.clone(), 3);
        s.loading.insert(schema_key.clone());
        s.selected_key = Some(selected.clone());
    });
    cx.update(|_window, cx| {
        view.update(cx, |v, cx| {
            // path = None：不重新入队后台加载，只验证清场口径。
            v.refresh_node(conn, &catalog_key, None, cx);
        });
    });
    let snapshot = cx.update(|_window, cx| {
        let s = view.read(cx).nav.borrow();
        (
            s.expanded.iter().cloned().collect::<Vec<_>>(),
            s.jumped.keys().cloned().collect::<Vec<_>>(),
            s.loading.iter().cloned().collect::<Vec<_>>(),
            s.selected_key.clone(),
        )
    });
    let (expanded, jumped, loading, selected_key) = snapshot;
    for key in [conn, &catalog_key, &schema_key, &folder_key] {
        assert!(
            expanded.contains(&key.to_string()),
            "expanded 应保留子树展开态：{key}"
        );
    }
    assert!(jumped.is_empty(), "子树内定位窗应随刷新清空");
    // 子树内在途标记应清空；子树外（连接根）由 render 恢复机制重新入队，属正常在途。
    let subtree_loading: Vec<_> = loading
        .iter()
        .filter(|k| key_in_subtree(k, &catalog_key, &prefix))
        .cloned()
        .collect();
    assert!(
        subtree_loading.is_empty(),
        "子树内在途标记应随刷新清空，残留 {subtree_loading:?}"
    );
    assert_eq!(selected_key, None, "落子树内的选中锚点应清空");
}

/// D9（#64）：`refresh_node` 不清子树外的选中锚点（刷新局部子树，不打断别处选中）。
#[gpui_kit::test]
fn refresh_node_keeps_selection_outside_subtree(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    let catalog_key = NavNode::child_key(conn, &["shop"]);
    cx.update(|_window, cx| {
        view.read(cx).nav.borrow_mut().selected_key = Some(conn.to_string());
    });
    cx.update(|_window, cx| {
        view.update(cx, |v, cx| {
            v.refresh_node(conn, &catalog_key, None, cx);
        });
    });
    let selected = cx.update(|_window, cx| view.read(cx).nav.borrow().selected_key.clone());
    assert_eq!(
        selected,
        Some(conn.to_string()),
        "子树外的选中锚点应保持不动"
    );
}

/// D9（#64）：`refresh_all` 整盘清场——定位窗 / 选中锚点清空，子层在途标记回收；
/// 仍展开的连接根 expanded 保留（下面按 roots 重载）。
#[gpui_kit::test]
fn refresh_all_clears_bookkeeping_keeps_root_expanded(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    let orphan_loading = NavNode::child_key(conn, &["shop", "public"]);
    cx.update(|_window, cx| {
        let mut s = view.read(cx).nav.borrow_mut();
        s.expanded.insert(conn.to_string());
        s.jumped.insert(conn.to_string(), 0);
        s.loading.insert(orphan_loading.clone());
        s.selected_key = Some(conn.to_string());
    });
    cx.update(|_window, cx| {
        view.update(cx, |v, cx| v.refresh_all(cx));
    });
    let snapshot = cx.update(|_window, cx| {
        let s = view.read(cx).nav.borrow();
        (
            s.expanded.contains(conn),
            s.jumped.is_empty(),
            !s.loading.contains(&orphan_loading),
            s.selected_key.is_none(),
        )
    });
    let (root_expanded, jumped_cleared, orphan_loading_cleared, selection_cleared) = snapshot;
    assert!(root_expanded, "仍展开的连接根 expanded 应保留");
    assert!(jumped_cleared, "定位窗应整盘清空");
    assert!(orphan_loading_cleared, "子层在途标记应随刷新清空");
    assert!(selection_cleared, "选中锚点应整盘清空");
}

/// D9（#64）：首屏整体替换后回收 expanded 残留——旧回填树里已不存在的节点 key 剔除，
/// 父链容器与新回填节点保留（R2：白名单不足误伤父链的反证）。
#[gpui_kit::test]
fn first_page_replace_prunes_orphan_expanded_keys(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    let catalog_key = NavNode::child_key(conn, &["shop"]);
    let schema_key = NavNode::child_key(conn, &["shop", "public"]);
    let folder_key = NavNode::child_key(conn, &["shop", "public", NavFolder::Tables.key()]);
    let old_tab = NavNode::child_key(conn, &["shop", "public", "deleted"]);
    cx.update(|_window, cx| {
        seed_reveal_state(
            view.read(cx),
            conn,
            "shop",
            "public",
            vec![table_node(conn, "shop", "public", "deleted")],
            Some(1),
        );
        let mut s = view.read(cx).nav.borrow_mut();
        for key in [conn, &catalog_key, &schema_key, &folder_key, &old_tab] {
            s.expanded.insert(key.to_string());
        }
    });
    cx.update(|_window, cx| {
        view.update(cx, |v, cx| {
            v.apply_load_results(
                vec![crate::nav_jobs::LoadResult {
                    key: folder_key.clone(),
                    conn_id: conn.to_string(),
                    project_root: None,
                    path: NavPath::Folder {
                        catalog: "shop".to_string(),
                        schema: "public".to_string(),
                        folder: NavFolder::Tables,
                    },
                    offset: 0,
                    jumped_to: None,
                    conn_fingerprint: None,
                    result: Ok(crate::navigator_service::NavPage {
                        nodes: vec![table_node(conn, "shop", "public", "orders")],
                        total: 1,
                        offset: 0,
                        has_more: false,
                    }),
                }],
                cx,
            );
        });
    });
    let expanded = cx.update(|_window, cx| {
        view.read(cx)
            .nav
            .borrow()
            .expanded
            .iter()
            .cloned()
            .collect::<Vec<_>>()
    });
    // 父链容器 key 在现存集合 / 连接根白名单内，必须保留；旧节点 key 已不在新回填树内，
    // 必须剔除。新回填的叶子节点默认收起、本就不在 expanded（回收只剔除残留，不新增）。
    for key in [conn, &catalog_key, &schema_key, &folder_key] {
        assert!(expanded.contains(&key.to_string()), "父链容器应保留：{key}");
    }
    assert!(
        !expanded.contains(&old_tab),
        "已不在新回填树内的旧节点 key 应被回收"
    );
}

/// 契约（虚拟列表重构的安全网）：展开态决定**哪些行可见**，顺序 = 父在前、子随后。
///
/// 虚拟列表只能渲染「一个扁平的可见行序列」；这条用例把今天的序列钉住——
/// 重构后 List 的 item 源必须是同一个顺序（否则展开语义与键盘导航一起变）。
#[gpui_kit::test]
fn visible_rows_follow_expansion_parent_before_child(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        seed_reveal_state(
            view.read(cx),
            conn,
            "shop",
            "public",
            vec![
                table_node(conn, "shop", "public", "customers"),
                table_node(conn, "shop", "public", "orders"),
            ],
            None,
        );
        // 连接未展开：只有连接行本身可见（我们播种的 catalog/schema 都还没展开）
        view.read(cx).nav.borrow_mut().expanded.clear();
    });
    redraw(cx);
    assert_eq!(
        cx.update(|_window, cx| visible_keys(view.read(cx))),
        vec![conn.to_string()],
        "未展开时只有连接行"
    );

    // 展开连接 → catalog 行；再依次展开 catalog / schema / 表文件夹 → 对象行
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            for key in [
                conn,
                "G_1/shop",
                "G_1/shop/public",
                "G_1/shop/public/tables",
            ] {
                view.nav.borrow_mut().expanded.insert(key.to_string());
            }
            cx.notify();
        });
    });
    redraw(cx);
    assert_eq!(
        cx.update(|_window, cx| visible_keys(view.read(cx))),
        ids(&[
            "G_1",
            "G_1/shop",
            "G_1/shop/public",
            "G_1/shop/public/tables",
            "G_1/shop/public/customers",
            "G_1/shop/public/orders",
        ]),
        "父在前、子随后，且叶子按已加载顺序"
    );
}

/// 收集（S1 的 flatten）得到的全部可见行（含分组头 / 「更多」/「已定位」）。
fn collected_rows(view: &gpui_kit::Entity<super::NavView>, cx: &mut gpui_kit::App) -> Vec<NavRow> {
    view.update(cx, |view, cx| view.collect_nav_rows(None, cx))
}

/// 行序里**可漫游**的那些（键盘 ↑↓ 走得到的序列）。
///
/// 契约：它必须与 `nav_order`（[`super::NavView::sync_nav_order`] 的投影）逐步相等。
/// 分组头是容器标题（`selectable()` 为假）；引用行 / 「更多」/「已定位」行
/// 可点可选中，所以**进**序列（旧口径漏列会让 ↓ 跳过一行看得见的行）。
fn roam_keys(rows: &[NavRow]) -> Vec<String> {
    rows.iter()
        .filter(|row| row.selectable())
        .map(|row| row.key())
        .collect()
}

/// 一行行的键（包括分组头等不可漫游的行）。
fn all_keys(rows: &[NavRow]) -> Vec<String> {
    rows.iter().map(|row| row.key()).collect()
}

/// 往搜索框里打字。
///
/// `filter` 的唯一入口就是输入框——`render_nav` 每帧从它重算，直接改状态会被下一帧冲掉。
fn set_search_text(
    view: &gpui_kit::Entity<super::NavView>,
    text: &str,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) {
    view.update(cx, |view, cx| {
        let input = view.nav_search.clone().expect("搜索框在首帧创建");
        let text = text.to_string();
        input.update(cx, |state, cx| state.set_value(text, window, cx));
        cx.notify();
    });
}

/// 重画一帧 + 收集一次，断言「行序的可漫游部分 = 漫游投影（`nav_order`）」。
fn assert_collect_matches_render(
    view: &gpui_kit::Entity<super::NavView>,
    cx: &mut gpui_kit::VisualTestContext,
    phase: &str,
) -> Vec<NavRow> {
    redraw(cx);
    let projected = cx.update(|_window, cx| visible_keys(view.read(cx)));
    let rows = cx.update(|_window, cx| collected_rows(view, cx));
    assert_eq!(
        roam_keys(&rows),
        projected,
        "阶段「{phase}」：漫游投影与可见行序不一致"
    );
    rows
}

/// 虚拟列表真的把行**画到页面上**了（有元素、有非零尺寸、上下顺序对）。
///
/// 为何单独一条：状态类断言看不见这一层——行集合算对了、漫游序列也对，但列表
/// 完全可能因为高度算成 0 / 容器没高度而什么都不画（而两者都会让其它用例保持绿色）。
#[gpui_kit::test]
fn nav_tree_rows_are_laid_out_by_the_virtual_list(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        seed_reveal_state(
            view.read(cx),
            conn,
            "shop",
            "public",
            vec![table_node(conn, "shop", "public", "customers")],
            None,
        );
        let mut state = view.read(cx).nav.borrow_mut();
        state.expanded.clear();
        for key in [conn, "G_1/shop"] {
            state.expanded.insert(key.to_string());
        }
    });
    // 播种是直接改 `nav` 里的 `RefCell`（不经事件路径），视图不会被标脏；
    // `draw` 只重绘脏元素，所以必须显式 `notify` 一次，否则量到的是**首帧缓存**
    // （那时 `children` / `expanded` 还是空的，只有分组头 + 连接行两行）。
    redraw(cx);
    view.update(cx, |_, cx| cx.notify());
    redraw(cx);
    let header = cx.debug_bounds("nav-row-group").expect("分组头应被画出");
    let conn_row = cx.debug_bounds("nav-row-conn").expect("连接行应被画出");
    let tree_row = cx.debug_bounds("nav-row-tree").expect("对象行应被画出");
    assert!(
        header.size.height > Pixels::ZERO
            && conn_row.size.height > Pixels::ZERO
            && tree_row.size.height > Pixels::ZERO,
        "行高由列表按估算高度定（0 = 估出来了也没生效）"
    );
    assert!(
        conn_row.origin.y > header.origin.y && tree_row.origin.y > conn_row.origin.y,
        "自上而下：分组头 → 连接行 → 对象行"
    );
    assert!(
        conn_row.size.height > tree_row.size.height,
        "行高分级：连接行（{}rem）＞ 对象行（{}rem）",
        super::ui::NAV_ROW_CONNECTION,
        super::ui::NAV_ROW_TREE
    );
    // 左缘口径（2026-11-25 反馈①）：分组头是分区条、底色带必须**贴列表左缘**，
    // 行级左内距（4px）下沉在每行自己的根上。若把内距加回 body（历史写法），
    // 分组头也会被推离左缘 —— 这条断言正是那个回归的判据。
    assert!(
        header.origin.x < conn_row.origin.x,
        "分组头底色带要通栏（左缘 {} 不应与行内容左缘 {} 齐平）",
        header.origin.x,
        conn_row.origin.x
    );
    assert_eq!(
        conn_row.origin.x, tree_row.origin.x,
        "树行与连接行同一档行级左内距"
    );
}

/// 分组重命名必须**在原组名那一格**就地编辑（2026-11-25 反馈②）。
///
/// 历史写法把输入框另起一行挂在分组头下面：既不是「原地改」，看起来还像一块悬着的
/// 透明条；而且从来没把焦点交出去（按不进字），于是就成了用户说的「透明弹窗还不可选中」。
/// 这条钉三件事：① 输入框画在分组头那一行里（不另起一行）；② 高度走 `XSmall`（20），
/// 不撑破 22 的组头行；③ 焦点真的落在它上面、原名被全选（直接键入即覆盖）。
#[gpui_kit::test]
fn nav_group_rename_edits_in_place(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    // 先播一个真分组 + 一棵能画出连接行的树（stub 宿主不产分组，`groups` 由加载回填）。
    let name = "生产";
    let gid = "g1";
    cx.update(|_window, cx| {
        seed_reveal_state(
            view.read(cx),
            conn,
            "shop",
            "public",
            vec![table_node(conn, "shop", "public", "customers")],
            None,
        );
        view.update(cx, |view, cx| {
            let mut state = view.nav.borrow_mut();
            state.groups_loaded = true;
            state.loading.clear();
            state.attempted.clear();
            state.expanded.clear();
            state.expanded.insert(conn.to_string());
            state.groups = vec![engine::persistence::ConnectionGroup {
                id: gid.to_string(),
                name: name.to_string(),
                description: None,
                sort_order: 0,
                created_at: String::new(),
                updated_at: String::new(),
            }];
            state
                .membership
                .insert(conn.to_string(), vec![gid.to_string()]);
            state
                .group_order
                .insert(gid.to_string(), vec![conn.to_string()]);
            // 等价右键菜单里的「重命名分组」：只置位，输入框由 `render_nav` 懒建。
            state.group_rename_for = Some(gid.to_string());
            view.nav_group_focus_pending = true;
            cx.notify();
        });
    });
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).nav.borrow().group_rename_for.clone()),
        Some(gid.to_string()),
        "置位要落到 `nav` 状态上"
    );
    redraw(cx);
    redraw(cx);
    // 注意 `debug_bounds` 按选择器存最后画到的那个元素：`nav-row-group` 会同时命中
    // 「未分组」头。所以这里**不**拿它的 y 当基准，只用它的**行高**（同一档 22），
    // 再借紧跟其后的连接行定位「组头那一行到哪儿结束」。
    let header_h = cx.debug_bounds("nav-row-group").expect("分组头应被画出").size.height;
    let conn_row = cx.debug_bounds("nav-row-conn").expect("连接行应被画出");
    let edit = cx
        .debug_bounds("nav-group-rename")
        .expect("重命名输入框应画在组名那一格");
    assert!(
        edit.size.height > Pixels::ZERO,
        "输入框要有实际高度（0 = 被压扁 / 根本没画）"
    );
    assert!(
        conn_row.origin.y > edit.origin.y,
        "重命名中的分组头应在连接行之上：input y={:?}，conn y={:?}",
        edit.origin.y,
        conn_row.origin.y
    );
    assert!(
        edit.size.height <= header_h,
        "XSmall 输入 {:?} 不应撑破组头行 {:?}",
        edit.size.height,
        header_h
    );
    // 组头那一行的上缘 = 下一行（连接行）上缘 − 行高；输入框在其中垂直居中（20 高
    // 落在 22 的行里 → 上下各 1px），所以上缘最多差 2px。
    let row_top = conn_row.origin.y - header_h;
    assert!(
        edit.origin.y >= row_top && edit.origin.y <= row_top + px(2.),
        "输入框要在组头行内：行上缘={:?}，input y={:?}",
        row_top,
        edit.origin.y
    );
    assert!(
        edit.origin.y + edit.size.height <= conn_row.origin.y,
        "输入框不得压到下一行（连接行 y={:?}）",
        conn_row.origin.y
    );
    let input = cx.update(|_window, cx| view.read(cx).nav_group_input.clone());
    let input = input.expect("重命名态下输入框应被建出来");
    cx.update(|window, cx| {
        let state = input.read(cx);
        assert!(
            state.focus_handle(cx).is_focused(window),
            "打开重命名后焦点要落在输入框上（否则按不进字 = 不可选中）"
        );
        assert_eq!(
            state.value().to_string(),
            name,
            "输入框要预填当前组名"
        );
        assert_eq!(
            state.selected_range(),
            0..name.len(),
            "原名应被全选（直接键入即覆盖；范围是 UTF-8 字节偏移）"
        );
    });
}

/// 签证：横向画布落地后，滚树的竖向滚轮**不得**把整片树横向推走。
///
/// 树区现在是两层（`chrome.rs`：视口 `overflow_x_scroll` + 画布 `min_w(NAV_TREE_CANVAS_W)`）。
/// 视口上若不挂 `restrict_scroll_to_axis`，gpui 会把竖向滚轮的 y 重映射成 x
/// （`gpui-pre-0.3.11/src/style.rs:207-216`），滚一次树整片树就横移一次。
/// 库层行为由 `mod scroll_axis_contract` 钉，这条钉的是**真实装配**（走 `open_nav_view`）。
///
/// 0.10.0 变更：铺满窗口的 harness 里，滚动容器内的 `w_full()` 内容不再超出视口
/// （实测 `ScrollHandle::max_offset()` 两轴都是 0），横向滚轮"无处可滚"，
/// 这条契约会退化成永远通过。所以这里把面板夹到 320px（< 画布下界 30rem = 480px），
/// 想人为造出横向溢出。
///
/// **但实测仍然 `max_offset.x = 0`**（面板 320px、画布要求 ≥ 480px、行宽只有 312px）——
/// 说明 0.10.0 起 `min_w(..)` 在 `overflow_x_scroll` 容器里不再把内容撑宽，
/// 内容被夹到视口宽，横向画布（`NAV_TREE_CANVAS_W` + H_SCROLL）事实上失效。
/// 这是**行为差异**而非测试写法问题，需要真机目视确认（面板拖窄后还能不能横滚看全右对齐列），
/// 确认前先 `#[ignore]` 挂着，不偷偷改断言。
#[ignore = "gpui 0.10.0：min_w 在横向滚动容器内不再撑出溢出（max_offset.x=0），待真机目视确认后改断言"]
#[gpui_kit::test]
fn tree_vertical_wheel_does_not_drift_the_horizontal_shell(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view_sized(cx, stub_host::StubNavHost::new(conn), Some(px(320.)));
    cx.update(|_window, cx| {
        seed_reveal_state(
            view.read(cx),
            conn,
            "shop",
            "public",
            vec![table_node(conn, "shop", "public", "customers")],
            None,
        );
        let mut state = view.read(cx).nav.borrow_mut();
        state.expanded.clear();
        state.expanded.insert(conn.to_string());
    });
    redraw(cx);
    let row = cx.debug_bounds("nav-row-conn").expect("连接行应被画出");
    cx.simulate_event(gpui_kit::ScrollEvent {
        position: row.center(),
        delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-60.))),
        ..Default::default()
    });
    redraw(cx);
    let offset_x = cx.update(|_window, cx| view.read(cx).tree_scroll_x.offset().x);
    assert_eq!(
        offset_x,
        px(0.),
        "竖向滚轮不得把树横向推走（视口的 restrict_scroll_to_axis 掉了？）"
    );

    // 反向：横向手势要真能推动视口（画布 30rem 比面板宽，必产生横向溢出）。
    cx.simulate_event(gpui_kit::ScrollEvent {
        position: row.center(),
        delta: gpui_kit::ScrollDelta::Pixels(point(px(-60.), px(0.))),
        ..Default::default()
    });
    redraw(cx);
    let offset_x = cx.update(|_window, cx| view.read(cx).tree_scroll_x.offset().x);
    assert!(
        offset_x < px(0.),
        "横向手势应把树推到画布右侧（实际 x={:?}）",
        offset_x
    );
}

/// 窗口级：外部（审计面板）按连接 id 跳进来——展开 + 选中 + 滚动意图三件都落地；
/// 没有主体时给一句可读理由，而不是"点了没反应"。
#[gpui_kit::test]
fn reveal_connection_expands_selects_and_explains_a_blank_subject(
    cx: &mut gpui_kit::TestAppContext,
) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.reveal_connection(conn, cx));
    });
    // 滚动意图可能在这次 `update` 里就被某一帧兑现掉了（测试上下文会立刻渲染），
    // 所以不在这里断言它"挂着"，而是断言收尾"不残留"。
    redraw(cx);
    cx.update(|_window, cx| {
        let nav = view.read(cx).nav.borrow();
        assert!(nav.expanded.contains(conn), "跳进来必须展开连接根");
        assert_eq!(
            nav.selected_key.as_deref(),
            Some(conn),
            "选中的那一行就是目标连接"
        );
        assert_eq!(nav.reveal_note, None, "成功定位不该留错误痕");
    });
    assert!(
        cx.update(|_window, cx| view.read(cx).nav_pending_scroll.clone())
            .is_none(),
        "滚动意图要兑现掉（否则每帧重滚，用户永远滚不动）"
    );

    // 空白主体：不伪装成"定位过去了"
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.reveal_connection("   ", cx));
    });
    cx.update(|_window, cx| {
        let note = view
            .read(cx)
            .nav
            .borrow()
            .reveal_note
            .clone()
            .unwrap_or_default();
        assert!(note.contains("没有记到连接"), "理由要具体：{note}");
    });
}

/// 窗口级：定位到**屏外**的行时，列表真的滚过去了（虚拟列表换来的能力）。
///
/// 为何单独一条：以前树是自绘递归，定位只能保证「选中 + 渲染窗口罩住目标」，
/// 目标仍在屏外时看上去像没动作。现在多了可编程滚动入口，这条把它钉住。
#[gpui_kit::test]
fn reveal_scrolls_a_row_that_is_out_of_view(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    let last = "t59";
    cx.update(|_window, cx| {
        let tables: Vec<NavNode> = (0..60)
            .map(|i| table_node(conn, "shop", "public", &format!("t{i}")))
            .collect();
        seed_reveal_state(view.read(cx), conn, "shop", "public", tables, None);
    });
    redraw(cx);
    let before = cx.update(|_window, cx| view.read(cx).list_scroll.base_handle().offset().y);
    assert_eq!(before, Pixels::ZERO, "还没定位时不该自己滚");

    let object = ObjectRef::new(conn, ObjectKind::Table, "shop", "public", "", last);
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.reveal_ref(&object, cx));
    });
    redraw(cx);

    let (selected, after) = cx.update(|_window, cx| {
        (
            view.read(cx).nav.borrow().selected_key.clone(),
            view.read(cx).list_scroll.base_handle().offset().y,
        )
    });
    assert_eq!(
        selected.as_deref(),
        Some(NavNode::child_key(conn, &["shop", "public", last]).as_str()),
        "定位应选中目标行"
    );
    assert!(
        after < Pixels::ZERO,
        "目标在屏外时要把列表滚下去（gpui 的滚动偏移向下为负，实际 {after:?}）"
    );
}

/// S1 验收：`NavView::collect_nav_rows` 与渲染期累积的 `nav_order` **逐步相等**。
///
/// 两套遍历同时存在时这条用例才有意义：渲染走旧的递归（`render_*` 边画边 push），
/// 收集走新的 flatten。只测「展开」那一种不够——分组 / 引用行 / 分页 / 定位窗口 /
/// 过滤跳支 都是各自一段独立分支，漏一条就会在切到虚拟列表后才猸出来。
#[gpui_kit::test]
fn collected_rows_match_render_order(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let catalog_key = "G_1/shop";
    let schema_key = "G_1/shop/public";
    let folder_key = "G_1/shop/public/tables";
    let group_header = format!("group:{}", engine::persistence::UNGROUPED_SCOPE);
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        seed_reveal_state(
            view.read(cx),
            conn,
            "shop",
            "public",
            vec![
                table_node(conn, "shop", "public", "customers"),
                table_node(conn, "shop", "public", "orders"),
            ],
            None,
        );
        view.read(cx).nav.borrow_mut().expanded.clear();
    });
    // 第一帧：未展开——未分组头 + 连接行
    let rows = assert_collect_matches_render(&view, cx, "未展开");
    assert_eq!(all_keys(&rows), ids(&[&group_header, conn]));

    // 逐层展开：父在前、子随后
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            for key in [conn, catalog_key, schema_key, folder_key] {
                view.nav.borrow_mut().expanded.insert(key.to_string());
            }
            cx.notify();
        });
    });
    let rows = assert_collect_matches_render(&view, cx, "逐层展开");
    assert_eq!(
        all_keys(&rows),
        ids(&[
            &group_header,
            conn,
            catalog_key,
            schema_key,
            folder_key,
            "G_1/shop/public/customers",
            "G_1/shop/public/orders",
        ])
    );

    // 分页未拉完：数据侧 5 条、只加载了 2 条 → 末行是「加载更多」
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.nav
                .borrow_mut()
                .child_total
                .insert(folder_key.to_string(), 5);
            cx.notify();
        });
    });
    let rows = assert_collect_matches_render(&view, cx, "分页未拉完");
    assert!(
        matches!(rows.last(), Some(NavRow::More { .. })),
        "末行应该是「加载更多」，实际：{:?}",
        all_keys(&rows)
    );

    // 定位窗口：「已定位」行在子节点前，且这一窗里不摆「加载更多」
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.nav
                .borrow_mut()
                .jumped
                .insert(folder_key.to_string(), 3);
            cx.notify();
        });
    });
    let rows = assert_collect_matches_render(&view, cx, "定位窗口");
    let jump_at = rows
        .iter()
        .position(|row| matches!(row, NavRow::Jump { .. }))
        .expect("定位窗口应有「已定位」行");
    let folder_at = rows
        .iter()
        .position(|row| row.key() == folder_key)
        .expect("文件夹行应该在");
    assert_eq!(
        jump_at,
        folder_at + 1,
        "「已定位」行紧跟在文件夹行之后、子节点之前"
    );
    assert!(
        !rows.iter().any(|row| matches!(row, NavRow::More { .. })),
        "定位窗口里不摆「加载更多」（按条数往后翻会跳错地方）"
    );

    // 过滤：连接名不命中时整棵树会空，所以让标签命中连接；
    // 文件夹名命中但两张表不命中（分页未拉完 → 本地过滤不得把整支隐藏）。
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let mut state = view.nav.borrow_mut();
            state.jumped.clear();
            state.tags.insert(
                conn.to_string(),
                vec![tag::Tag {
                    id: "t1".to_string(),
                    name: "表".to_string(),
                    color: None,
                    icon: None,
                    scope: tag::SCOPE_GLOBAL.to_string(),
                    created_at: String::new(),
                    deleted_at: None,
                }],
            );
            cx.notify();
        });
        set_search_text(&view, "表", window, cx);
    });
    let rows = assert_collect_matches_render(&view, cx, "过滤跳支");
    assert_eq!(
        all_keys(&rows),
        ids(&[
            &group_header,
            conn,
            catalog_key,
            schema_key,
            folder_key,
            "G_1/shop/public/tables#more",
        ]),
        "两张表不命中被跳过；分页未拉完的文件夹仍可见（否则连「加载更多」都点不到）"
    );

    // 同一连接在两个分组：主组是全亮行（带子树），另一个组只指路（引用行）。
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let mut state = view.nav.borrow_mut();
            state.tags.clear();
            state.child_total.clear();
            state.groups = vec![
                engine::persistence::ConnectionGroup {
                    id: "g1".to_string(),
                    name: "生产".to_string(),
                    description: None,
                    sort_order: 0,
                    created_at: String::new(),
                    updated_at: String::new(),
                },
                engine::persistence::ConnectionGroup {
                    id: "g2".to_string(),
                    name: "备份".to_string(),
                    description: None,
                    sort_order: 1,
                    created_at: String::new(),
                    updated_at: String::new(),
                },
            ];
            state
                .membership
                .insert(conn.to_string(), vec!["g1".to_string(), "g2".to_string()]);
            state
                .group_order
                .insert("g1".to_string(), vec![conn.to_string()]);
            state
                .group_order
                .insert("g2".to_string(), vec![conn.to_string()]);
            cx.notify();
        });
        set_search_text(&view, "", window, cx);
    });
    let rows = assert_collect_matches_render(&view, cx, "双分组");
    assert_eq!(
        all_keys(&rows),
        ids(&[
            "group:g1",
            conn,
            catalog_key,
            schema_key,
            folder_key,
            "G_1/shop/public/customers",
            "G_1/shop/public/orders",
            "group:g2",
            "ref:g2:G_1",
            &group_header,
        ]),
        "全亮行只在主组出现一次；另一个组是引用行（无子树）；未分组头即使为空也在"
    );

    // 折叠主组：只剩另一个组的引用行
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.nav
                .borrow_mut()
                .collapsed_groups
                .insert("g1".to_string());
            cx.notify();
        });
    });
    let rows = assert_collect_matches_render(&view, cx, "折叠主组");
    assert_eq!(
        all_keys(&rows),
        ids(&["group:g1", "group:g2", "ref:g2:G_1", &group_header])
    );

    // 无匹配：所有行都不见了（空态由调用方另行呈现）。
    // 注意搜索词只有 1 个字：`nav_search_query_ready` 门槛是 2，否则会排一次索引搜索（要读库）。
    cx.update(|window, cx| set_search_text(&view, "z", window, cx));
    let rows = assert_collect_matches_render(&view, cx, "无匹配");
    assert!(rows.is_empty(), "无匹配时收集不到任何行");
}

/// 窗口级：`reveal_ref` 把链路**逐层展开**并选中目标，且收尾干净。
#[gpui_kit::test]
fn reveal_ref_expands_the_chain_and_selects_the_target(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    let target = NavNode::child_key(conn, &["shop", "public", "orders"]);
    cx.update(|_window, cx| {
        seed_reveal_state(
            view.read(cx),
            conn,
            "shop",
            "public",
            vec![
                table_node(conn, "shop", "public", "customers"),
                table_node(conn, "shop", "public", "orders"),
            ],
            None,
        );
    });

    let object = ObjectRef::new(conn, ObjectKind::Table, "shop", "public", "", "orders");
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.reveal_ref(&object, cx));
    });

    cx.update(|_window, cx| {
        let nav = view.read(cx).nav.borrow();
        assert_eq!(
            nav.selected_key.as_deref(),
            Some(target.as_str()),
            "定位应选中目标行"
        );
        for key in [
            conn,
            "G_1/shop",
            "G_1/shop/public",
            "G_1/shop/public/tables",
        ] {
            assert!(
                nav.expanded.contains(key),
                "{key} 应被展开（否则选中了也看不到）"
            );
        }
        // 可选：目标已是**已加载**的行，于是会进可见行（以前靠抬渲染窗口，
        // 现在已加载的行全进列表，虚拟滚动只画视口内那几行）
        assert!(nav.reveal.is_none(), "成功后意图要收尾，不能挂着");
        assert!(nav.reveal_note.is_none(), "成功不该留提示");
    });
    let rows = cx.update(|_window, cx| collected_rows(&view, cx));
    assert!(
        rows.iter().any(|row| row.key() == target),
        "目标行应在可见行里，否则选中了也在屏外"
    );
}

/// 窗口级：目标在**已全部加载**的文件夹里也找不到时，如实说一句并不留悬念。
#[gpui_kit::test]
fn reveal_ref_reports_when_the_object_is_missing(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        seed_reveal_state(
            view.read(cx),
            conn,
            "shop",
            "public",
            vec![table_node(conn, "shop", "public", "customers")],
            // 全量已加载（total == loaded）→ 不可能再翻页，只能如实说没有
            Some(1),
        );
    });

    let object = ObjectRef::new(conn, ObjectKind::Table, "shop", "public", "", "orders");
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.reveal_ref(&object, cx));
    });

    cx.update(|_window, cx| {
        let nav = view.read(cx).nav.borrow();
        assert!(nav.reveal.is_none(), "找不到必须收尾（不能永远转圈）");
        let note = nav.reveal_note.clone().expect("要给一句可读说明");
        assert!(note.contains("未在索引里找到"), "说明要具体：{note}");
    });
}

/// 窗口级：大 schema（分页）下目标不在已加载窗口里 → 应发出「跳页」请求并等回执。
#[gpui_kit::test]
fn reveal_ref_asks_for_the_target_page_in_a_paged_folder(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        seed_reveal_state(
            view.read(cx),
            conn,
            "shop",
            "public",
            vec![table_node(conn, "shop", "public", "customers")],
            // 数据侧还有一大截：目标可能在没取回来的那部分里
            Some(600),
        );
    });

    let object = ObjectRef::new(conn, ObjectKind::Table, "shop", "public", "", "orders");
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.reveal_ref(&object, cx));
    });

    cx.update(|_window, cx| {
        let nav = view.read(cx).nav.borrow();
        let target = nav.reveal.as_ref().expect("分页时要挂着待完成的定位");
        assert!(target.jumping, "应已发出跳页请求（位次 → 那一页）并等回执");
        assert!(nav.reveal_note.is_none(), "还没到放弃的时候，不该先写提示");
    });
}

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// 造一条搜索命中（字段就是 `nav_jobs::SearchHit` 的形状）。
fn hit(
    object_type: &str,
    name: &str,
    parent: Option<&str>,
    schema: Option<&str>,
    catalog: Option<&str>,
) -> crate::nav_jobs::SearchHit {
    crate::nav_jobs::SearchHit {
        conn_id: "G_1".into(),
        conn_label: "shop".into(),
        driver: "mysql".into(),
        object_type: object_type.into(),
        object_name: name.into(),
        parent_name: parent.map(str::to_string),
        catalog: catalog.map(str::to_string),
        schema: schema.map(str::to_string),
        snippet: None,
        hit_source: crate::nav_jobs::HitSource::Name,
    }
}

/// 定位目标 → 树节点 key / 层级路径必须与 `object_nodes` 造 key 的口径**逐字一致**
/// （`conn/catalog/schema/名字`）——差一段就会「点定位没反应」或选到别的节点。
#[test]
fn reveal_target_maps_search_hits_onto_tree_keys() {
    // 表：key = conn/catalog/schema/表名；层级 = 连接 → catalog → schema → 表文件夹
    let t = RevealTarget::from_hit(&hit("table", "orders", None, Some("public"), Some("shop")))
        .expect("表可定位");
    assert_eq!(t.node_key("shop"), "G_1/shop/public/orders");
    assert_eq!(
        t.levels("shop")
            .into_iter()
            .map(|(k, _)| k)
            .collect::<Vec<_>>(),
        ids(&[
            "G_1",
            "G_1/shop",
            "G_1/shop/public",
            "G_1/shop/public/tables"
        ])
    );

    // 列：key 多一层所属表（列节点挂在表节点下，所以还要展开那张表）
    let c = RevealTarget::from_hit(&hit(
        "column",
        "amount",
        Some("orders"),
        Some("public"),
        Some("shop"),
    ))
    .expect("列可定位");
    assert_eq!(c.node_key("shop"), "G_1/shop/public/orders/amount");

    // 视图与表同 schema 但分属不同文件夹：末层必须落在 /views
    let v = RevealTarget::from_hit(&hit("view", "v_orders", None, Some("public"), Some("shop")))
        .expect("视图可定位");
    assert_eq!(
        v.levels("shop").last().map(|(k, _)| k.clone()),
        Some("G_1/shop/public/views".to_string())
    );

    // schema：目标就是 schema 节点，不再往文件夹里走（层级只到 catalog）
    let s = RevealTarget::from_hit(&hit("schema", "public", None, Some("public"), Some("shop")))
        .expect("schema 可定位");
    assert_eq!(s.node_key("shop"), "G_1/shop/public");
    assert_eq!(
        s.levels("shop").len(),
        2,
        "schema 目标只需连接与 catalog 两层"
    );

    // 例程 / 序列 / 触发器各有自己的文件夹（它们不分页，但也得能选中）
    for (kind, folder) in [
        ("routine", "routines"),
        ("sequence", "sequences"),
        ("trigger", "triggers"),
    ] {
        let t = RevealTarget::from_hit(&hit(kind, "obj", None, Some("public"), Some("shop")))
            .unwrap_or_else(|| panic!("{kind} 应可定位"));
        assert_eq!(
            t.levels("shop").last().map(|(k, _)| k.clone()),
            Some(format!("G_1/shop/public/{folder}")),
            "{kind} 应落在 {folder} 文件夹"
        );
    }
}

/// 两个入口（导航搜索结果行 / Quick Open 的 `⌥↵`）必须落到**同一个**定位目标。
///
/// 它们是两条不同的路径：一条拿字符串类别（落库口径），一条拿 `ObjectKind`（枚举口径）。
/// 映射真只写了一处的话，两条路算出的东西应当逐字段相等——不等就说明有人加了第二套判定。
#[test]
fn reveal_ref_and_hit_resolve_to_the_same_target() {
    let cases = [
        ("table", "orders", None, ObjectKind::Table),
        ("view", "v_orders", None, ObjectKind::View),
        ("column", "amount", Some("orders"), ObjectKind::Column),
        ("routine", "fn_x", None, ObjectKind::Routine),
        ("sequence", "seq_a", None, ObjectKind::Sequence),
        ("trigger", "trg_a", None, ObjectKind::Trigger),
        ("schema", "public", None, ObjectKind::Schema),
    ];
    for (type_str, name, parent, kind) in cases {
        let via_hit =
            RevealTarget::from_hit(&hit(type_str, name, parent, Some("public"), Some("shop")))
                .unwrap_or_else(|| panic!("{type_str} 从命中应可定位"));
        let via_ref = RevealTarget::from_ref(&ObjectRef::new(
            "G_1",
            kind,
            "shop",
            "public",
            parent.unwrap_or(""),
            name,
        ))
        .unwrap_or_else(|| panic!("{type_str} 从引用应可定位"));
        assert_eq!(via_hit, via_ref, "{type_str}：两条入口必须落到同一个目标");
    }
}

/// 不可定位的命中必须**当场判否**：结果行上那个入口就不摆出来，而不是点了没反应。
#[test]
fn reveal_target_refuses_unlocatable_hits() {
    assert!(
        RevealTarget::from_hit(&hit("weird_type", "x", None, Some("public"), Some("shop")))
            .is_none(),
        "类别不认识 → 拒绝"
    );
    assert!(
        RevealTarget::from_hit(&hit("table", "x", None, None, Some("shop"))).is_none(),
        "无 schema 归属 → 拒绝"
    );
    assert!(
        RevealTarget::from_hit(&hit("table", "x", None, Some(""), Some("shop"))).is_none(),
        "空 schema 等同没有（FTS 的空串不是 NULL）→ 拒绝"
    );

    // 内容档命中没有 catalog（FTS 表里没这一列）——不是拒绝理由：定位时从连接下已加载的
    // catalog 取；这条差异必须写死在测试里，否则将来会有人把它当「不可定位」过滤掉。
    let fts = RevealTarget::from_hit(&hit("table", "orders", None, Some("public"), None))
        .expect("内容档命中同样可定位");
    assert!(fts.catalog.is_empty(), "catalog 留空，由定位时解析");

    // 引用入口的拒绝面（与命中入口一致）
    assert!(
        RevealTarget::from_ref(&ObjectRef::new(
            "G_1",
            ObjectKind::Catalog,
            "shop",
            "",
            "",
            "shop"
        ))
        .is_none(),
        "catalog 层没有可定位的“那一行” → 拒绝"
    );
    assert!(
        RevealTarget::from_ref(&ObjectRef::new(
            "G_1",
            ObjectKind::Table,
            "shop",
            "",
            "",
            "t"
        ))
        .is_none(),
        "无 schema 归属 → 拒绝"
    );
}

/// 命中行的身份与树节点同构（差前缀与位次），且**同一对象两条命中也不撞车**。
///
/// 为何要单独铉这两条：行 key 既是漫游锚点（`nav_move` 按 `position` 找当前位置）
/// 又是 GPUI 的元素 id——重复的 key 会让键盘在几行之间来回弹，重复的 id 会串元素状态。
#[test]
fn search_hit_row_identity_matches_the_tree_and_stays_unique() {
    let h = hit("table", "orders", None, Some("public"), Some("shop"));
    let tree_key = NavNode::child_key("G_1", &["shop", "public", "orders"]);
    let row = NavRow::SearchHit {
        hit: Box::new(h.clone()),
        ix: 0,
    };
    assert_eq!(row.key(), search_hit_row_key(0, &h));
    assert!(
        row.key().ends_with(&tree_key),
        "命中行身份沿用统一引用（与树上那一行说的是同一个对象）：{}",
        row.key()
    );
    assert!(row.selectable(), "命中行进漫游序列（↑↓ 走得到）");
    assert_eq!(row.conn_id(), Some("G_1"), "属性面板要靠它找连接标签");
    assert!(
        row.element_id().contains(&tree_key),
        "元素 id 同样认得这个对象：{}",
        row.element_id()
    );
    assert_ne!(
        search_hit_row_key(0, &h),
        search_hit_row_key(1, &h),
        "同一条命中的两个位次必须不同 key（否则漫游锚点撞车）"
    );
    assert_ne!(search_hit_row_id(0, &h), search_hit_row_id(1, &h));
    // 索引里可能出现不可寻址的类别串（渲染得出来、定位不了）：身份仍要唯一，不能是空串。
    let weird = hit("weird_type", "x", None, None, None);
    assert!(!weird.key().is_empty());
}

// ===== B6 staged 待提交状态机（纯函数，无窗口） =====

/// 构造一条最小可行的待提交动作；`object_kind` 与身份字段按表对象填，归并规则只看 key 与 op。
fn mk_staged(key: &str, op: NavOp) -> StagedOp {
    StagedOp {
        key: key.to_string(),
        conn_id: "G_1".to_string(),
        driver: "postgresql".to_string(),
        catalog: Some("shop".to_string()),
        schema: Some("public".to_string()),
        parent: None,
        object_name: key.rsplit('/').next().unwrap_or(key).to_string(),
        object_kind: ObjectKind::Table,
        op,
        error: None,
    }
}

#[test]
fn staged_enqueue_adds_new_object_and_lookup_hits() {
    let mut state = NavViewState::default();
    let outcome = state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Drop));
    assert_eq!(outcome, EnqueueOutcome::Added);
    assert_eq!(state.staged_count(), 1);
    let found = state
        .staged_lookup("G_1/shop/public/orders")
        .expect("入队后应可查回");
    assert_eq!(found.op, NavOp::Drop);
    assert!(found.error.is_none());
}

#[test]
fn staged_enqueue_is_idempotent_for_same_op() {
    let mut state = NavViewState::default();
    let first = state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Drop));
    let second = state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Drop));
    assert_eq!(first, EnqueueOutcome::Added);
    assert_eq!(second, EnqueueOutcome::Ignored);
    assert_eq!(state.staged_count(), 1, "幂等重复入队不得追加第二条");
}

#[test]
fn staged_drop_blocks_later_truncate() {
    let mut state = NavViewState::default();
    state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Drop));
    let outcome = state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Truncate));
    assert_eq!(
        outcome,
        EnqueueOutcome::Ignored,
        "drop 已含清空，再入 truncate 忽略"
    );
    assert_eq!(state.staged_count(), 1);
    assert_eq!(
        state.staged_lookup("G_1/shop/public/orders").unwrap().op,
        NavOp::Drop
    );
}

#[test]
fn staged_truncate_then_drop_replaces_entry() {
    let mut state = NavViewState::default();
    let first = state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Truncate));
    let second = state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Drop));
    assert_eq!(first, EnqueueOutcome::Added);
    assert_eq!(
        second,
        EnqueueOutcome::Replaced,
        "同对象最终状态以 Drop 为准"
    );
    assert_eq!(state.staged_count(), 1, "原位替换不得追加");
    assert_eq!(
        state.staged_lookup("G_1/shop/public/orders").unwrap().op,
        NavOp::Drop
    );
}

#[test]
fn staged_entries_are_independent_across_objects_and_connections() {
    let mut state = NavViewState::default();
    state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Drop));
    let mut other = mk_staged("G_2/warehouse/public/items", NavOp::Truncate);
    other.conn_id = "G_2".to_string();
    state.enqueue_staged(other);
    assert_eq!(state.staged_count(), 2, "跨对象 / 跨连接互不归并");
}

#[test]
fn staged_dismiss_removes_single_entry_only() {
    let mut state = NavViewState::default();
    state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Drop));
    state.enqueue_staged(mk_staged("G_1/shop/public/items", NavOp::Truncate));
    state.dismiss_staged("G_1/shop/public/orders");
    assert_eq!(state.staged_count(), 1);
    assert!(state.staged_lookup("G_1/shop/public/orders").is_none());
    assert!(state.staged_lookup("G_1/shop/public/items").is_some());
}

#[test]
fn staged_clear_removes_all_entries() {
    let mut state = NavViewState::default();
    state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Drop));
    state.enqueue_staged(mk_staged("G_1/shop/public/items", NavOp::Truncate));
    state.clear_staged();
    assert_eq!(state.staged_count(), 0);
    assert!(state.staged_lookup("G_1/shop/public/orders").is_none());
}

#[test]
fn staged_lookup_misses_unknown_key() {
    let mut state = NavViewState::default();
    state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Drop));
    assert!(state.staged_lookup("G_1/shop/public/missing").is_none());
}

#[test]
fn staged_commit_plan_is_independent_snapshot() {
    let mut state = NavViewState::default();
    state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Drop));
    let mut plan = state.commit_plan();
    // 快照克隆：改动快照（追加一条）不回写内部集合。
    plan.push(mk_staged("G_1/shop/public/ghost", NavOp::Drop));
    assert_eq!(state.staged_count(), 1, "快照与内部集合不共享可变引用");
    // 清空内部集合后，已取出的快照仍保留原条目。
    state.clear_staged();
    assert_eq!(plan.len(), 2, "提交计划快照不随内部集合清空");
    assert_eq!(state.staged_count(), 0);
}

#[test]
fn staged_group_by_conn_preserves_first_seen_order_and_within_order() {
    let a = mk_staged("G_1/shop/public/orders", NavOp::Drop);
    let mut b = mk_staged("G_2/warehouse/public/items", NavOp::Truncate);
    let c = mk_staged("G_1/shop/public/logs", NavOp::Drop);
    b.conn_id = "G_2".to_string();
    let plan = vec![a, b, c];
    let groups = NavViewState::group_by_conn(plan);
    // 组序 = 连接首次出现顺序；组内保持入队顺序。
    let group_ids: Vec<&str> = groups.iter().map(|(cid, _)| cid.as_str()).collect();
    assert_eq!(group_ids, vec!["G_1", "G_2"]);
    let g1: Vec<&str> = groups[0].1.iter().map(|e| e.key.as_str()).collect();
    let g2: Vec<&str> = groups[1].1.iter().map(|e| e.key.as_str()).collect();
    assert_eq!(g1, vec!["G_1/shop/public/orders", "G_1/shop/public/logs"]);
    assert_eq!(g2, vec!["G_2/warehouse/public/items"]);
}

#[test]
fn staged_mark_failed_attaches_error_and_unknown_key_is_noop() {
    let mut state = NavViewState::default();
    state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Drop));
    state.mark_staged_failed("G_1/shop/public/orders", "连接已断开".to_string());
    let entry = state
        .staged_lookup("G_1/shop/public/orders")
        .expect("条目应保留");
    assert_eq!(entry.error.as_deref(), Some("连接已断开"));
    // 未命中 key（执行间隙被单项移除 / 撤销）静默不动，不 panic。
    state.mark_staged_failed("G_1/shop/public/missing", "x".to_string());
    assert_eq!(state.staged_count(), 1);
}

#[test]
fn staged_success_dismiss_and_failure_mark_coexist_in_commit_writeback() {
    let mut state = NavViewState::default();
    state.enqueue_staged(mk_staged("G_1/shop/public/orders", NavOp::Drop));
    state.enqueue_staged(mk_staged("G_1/shop/public/items", NavOp::Truncate));
    // 模拟提交回写编排：成功条目移除，失败条目保留并附错，两条互不干扰。
    state.dismiss_staged("G_1/shop/public/orders");
    state.mark_staged_failed("G_1/shop/public/items", "关系不存在".to_string());
    assert!(
        state.staged_lookup("G_1/shop/public/orders").is_none(),
        "成功应移除"
    );
    let kept = state
        .staged_lookup("G_1/shop/public/items")
        .expect("失败应保留");
    assert_eq!(kept.error.as_deref(), Some("关系不存在"));
    assert_eq!(state.staged_count(), 1);
}

// ---------- B6-4 视图方法接线（薄包装委托状态机；stub 宿主 notice 走空实现，不记录文案）----------

/// 窗口级：确认回调经 `apply_staged_enqueue` 入队后，视图状态集合可查回。
///
/// 菜单与 `Delete` 键两条入口的确认 OK 都收口到这个方法；幂等 / 归并规则由 B6-3
/// 状态机纯函数测试钉死，本用例只钉视图方法正确委托、不丢条目。
#[gpui_kit::test]
fn staged_apply_enqueue_adds_entry_to_view_state(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    let staged = mk_staged("G_1/shop/public/orders", NavOp::Drop);
    cx.update(|_window, cx| {
        view.update(cx, |v, cx| v.apply_staged_enqueue(staged, cx));
    });
    let count = cx.update(|_window, cx| view.read(cx).nav.borrow().staged_count());
    assert_eq!(count, 1);
    let hit = cx.update(|_window, cx| {
        view.read(cx)
            .nav
            .borrow()
            .staged_lookup("G_1/shop/public/orders")
            .is_some()
    });
    assert!(hit, "入队后按 key 应可查回");
}

/// 窗口级：`dismiss_staged_entry` 只移除目标条目，同集合其他条目保留（菜单「从待提交移除」）。
#[gpui_kit::test]
fn staged_dismiss_entry_via_view_method_removes_only_target(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        view.update(cx, |v, cx| {
            v.apply_staged_enqueue(mk_staged("G_1/shop/public/orders", NavOp::Drop), cx);
            v.apply_staged_enqueue(mk_staged("G_1/shop/public/items", NavOp::Truncate), cx);
        });
    });
    cx.update(|_window, cx| {
        view.update(cx, |v, cx| {
            v.dismiss_staged_entry("G_1/shop/public/orders", cx)
        });
    });
    let (count, gone, kept) = cx.update(|_window, cx| {
        let s = view.read(cx).nav.borrow();
        (
            s.staged_count(),
            s.staged_lookup("G_1/shop/public/orders").is_none(),
            s.staged_lookup("G_1/shop/public/items").is_some(),
        )
    });
    assert_eq!(count, 1);
    assert!(gone, "目标条目应已移除");
    assert!(kept, "其余条目保留");
}

/// 窗口级：`revert_staged` 清空全部待提交条目（`Ctrl+Z` 撤销全部，单层回退到未入队状态）。
#[gpui_kit::test]
fn staged_revert_clears_all_entries(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        view.update(cx, |v, cx| {
            v.apply_staged_enqueue(mk_staged("G_1/shop/public/orders", NavOp::Drop), cx);
            v.apply_staged_enqueue(mk_staged("G_1/shop/public/items", NavOp::Truncate), cx);
        });
    });
    cx.update(|_window, cx| {
        view.update(cx, |v, cx| v.revert_staged(cx));
    });
    let count = cx.update(|_window, cx| view.read(cx).nav.borrow().staged_count());
    assert_eq!(count, 0);
}

/// 窗口级：空集合 `revert_staged` 不产生移除、不 panic（只记中性提示，stub notice 丢弃）。
#[gpui_kit::test]
fn staged_revert_empty_set_is_noop(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        view.update(cx, |v, cx| v.revert_staged(cx));
    });
    let count = cx.update(|_window, cx| view.read(cx).nav.borrow().staged_count());
    assert_eq!(count, 0);
}

/// 窗口级：空集合 `commit_staged` 在守卫内直接返回，不触达后台执行、不 panic（stub 宿主不接真实库）。
#[gpui_kit::test]
fn staged_commit_empty_set_is_noop(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        view.update(cx, |v, cx| v.commit_staged(cx));
    });
    let count = cx.update(|_window, cx| view.read(cx).nav.borrow().staged_count());
    assert_eq!(count, 0);
}

/// 窗口级：`prepare_commit_staged` 空集记提示返回 `None`；非空返回汇总候选（标题 / OK 文案带计数、
/// 清单快照条数一致、描述为固定不可恢复警告）。后台执行编排不在 headless 断言（D10 口径）。
#[gpui_kit::test]
fn staged_prepare_commit_candidate_copy_matches_count(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    // 空集：不开窗。
    let empty = cx.update(|_window, cx| view.update(cx, |v, cx| v.prepare_commit_staged(cx)));
    assert!(empty.is_none(), "空集不得产出汇总候选");

    cx.update(|_window, cx| {
        view.update(cx, |v, cx| {
            v.apply_staged_enqueue(mk_staged("G_1/shop/public/orders", NavOp::Drop), cx);
        });
    });
    let prepared = cx
        .update(|_window, cx| view.update(cx, |v, cx| v.prepare_commit_staged(cx)))
        .expect("非空应产出汇总候选");
    assert_eq!(prepared.title, "提交 1 项变更");
    assert_eq!(prepared.ok_text, "提交 1 项变更");
    assert_eq!(
        prepared.description,
        "以下操作提交后不可恢复，请逐项核对清单。"
    );
    assert_eq!(prepared.plan.len(), 1);
}

/// 窗口级：`Esc`（`NavClearSearch`）只清搜索框，facet 与选中不动。
///
/// 为何要铉：与资产库的 `ClearSearch` 同一条口径——facet 在 chips 与「筛选 ▾」里看得见，
/// 顺手把它们也清了，用户会以为筛选坏了（原型设计 §6.3）。
#[gpui_kit::test]
fn clear_search_action_clears_only_the_search_box(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        seed_reveal_state(
            view.read(cx),
            conn,
            "shop",
            "public",
            vec![table_node(conn, "shop", "public", "orders")],
            None,
        );
    });
    redraw(cx);

    cx.update(|window, cx| {
        set_search_text(&view, "or", window, cx);
        view.update(cx, |view, cx| {
            let mut nav = view.nav.borrow_mut();
            nav.search_query = Some("or".to_string());
            nav.search_hits = vec![hit("table", "orders", None, Some("public"), Some("shop"))];
            nav.search_searched = 1;
            nav.type_filter = Some("postgresql".to_string());
            cx.notify();
        });
    });
    redraw(cx);
    cx.update(|window, cx| {
        let handle = view.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
    cx.update(|window, cx| {
        window.dispatch_action(Box::new(NavClearSearch), cx);
    });

    let (text, query, hits, type_filter) = cx.update(|_window, cx| {
        let view = view.read(cx);
        let text = view
            .nav_search
            .as_ref()
            .map(|s| s.read(cx).value().to_string());
        let nav = view.nav.borrow();
        (
            text,
            nav.search_query.clone(),
            nav.search_hits.len(),
            nav.type_filter.clone(),
        )
    });
    assert_eq!(text.as_deref(), Some(""), "搜索框要清空");
    assert_eq!(
        query, None,
        "索引搜索的查询词一起清（标题行不能永远停在旧词上）"
    );
    assert_eq!(hits, 0, "命中行随搜索词一起退场");
    assert_eq!(
        type_filter.as_deref(),
        Some("postgresql"),
        "facet 筛选不动（它在「筛选 ▾」里看得见，误清会让人以为筛选坏了）"
    );
}

/// 窗口级：面板级状态（选中 / 搜索词）**落库并能恢复**；滚动由选中锚点恢复。
///
/// 为何要铉：这三件（选中 / 搜索词 / 滚动）是 §6.4 / #25 ① 点名的遗留，
/// 而且它们**不是按连接**存的（面板级唯一）——落错行或按连接各存一份，症状是
/// 「重启后选中跑到别的连接上」或「搜索框被另一个连接的词覆盖」。
#[gpui_kit::test]
fn panel_state_is_restored_on_the_next_open(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_panel_restore";
    let root = temp_project_root("restore");
    let selected = NavNode::child_key(conn, &["shop", "public", "orders"]);

    // 上一次会话：定位到 orders，并把搜索框留在了 "ord"
    {
        let (view, cx) = open_nav_view_with(
            cx,
            stub_host::StubNavHost::new(conn).with_project_root(root.clone()),
        );
        cx.update(|_window, cx| {
            seed_reveal_state(
                view.read(cx),
                conn,
                "shop",
                "public",
                vec![table_node(conn, "shop", "public", "orders")],
                None,
            );
            // 本次会话真的从库里恢复（去掉 `seed_reveal_state` 的“已加载”标记）
            view.update(cx, |view, cx| {
                {
                    let mut nav = view.nav.borrow_mut();
                    nav.state_loaded.clear();
                    nav.panel_state_loaded = false;
                }
                view.set_nav_selected(Some(selected.clone()), cx);
                view.flush_nav_state(cx);
            });
        });
        // 搜索词：走输入框真实路径（订阅里会标脏）
        // 搜索词走**真实输入路径**（只有真敲键才发 `InputEvent::Change`：
        // `InputState::set_value` 内部会临时 `emit_events = false`）。
        cx.update(|window, cx| {
            let input = view.read(cx).nav_search.clone().expect("搜索框已建");
            let handle = input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        });
        cx.simulate_keystrokes("o r d");
        cx.update(|_window, cx| view.update(cx, |view, cx| view.flush_nav_state(cx)));
        // 落库的内容先铉一下：不对称时能直接看出是哪一半坏了（写还是读）。
        let stored = crate::nav_store::load_panel_state(Some(&root)).expect("面板级状态应已落库");
        assert_eq!(stored.selected_key.as_deref(), Some(selected.as_str()));
        assert_eq!(stored.filter_text, "ord", "搜索词要真的写进去");
    }

    // 下一次开面板：选中与搜索词回来了，且**请了**滚动（行还没到，由 pending_scroll 兑现）
    let (view, cx) = open_nav_view_with(
        cx,
        stub_host::StubNavHost::new(conn).with_project_root(root.clone()),
    );
    redraw(cx);
    let (selected_key, pending, text) = cx.update(|_window, cx| {
        let view = view.read(cx);
        (
            view.nav.borrow().selected_key.clone(),
            view.nav_pending_scroll.clone(),
            view.nav_search
                .as_ref()
                .map(|s| s.read(cx).value().to_string()),
        )
    });
    assert_eq!(
        selected_key.as_deref(),
        Some(selected.as_str()),
        "选中要跨重启回来（面板级一行）"
    );
    assert_eq!(
        pending.as_deref(),
        Some(selected.as_str()),
        "滚动用选中锚点恢复：登记待兑现的行 key"
    );
    assert_eq!(text.as_deref(), Some("ord"), "搜索词要回到搜索框");
    let _ = std::fs::remove_dir_all(&root);
}

/// 视图临时行（搜索命中 / 分组头 / 引用 / 「更多」/「已定位」）**不进落库**。
///
/// 为何要铉：这些 key 带位次或本身就是容器，「记住」它们只会让下次启动的选中
/// 跑到一行看上去无关的行上（甚至指向不存在的行）。
#[test]
fn only_tree_rows_are_worth_remembering_as_selection() {
    assert!(nav_selection_is_persistable("G_1"));
    assert!(nav_selection_is_persistable("G_1/shop/public/orders"));
    for transient in [
        "search:0:G_1/shop/public/orders",
        "group:g1",
        "ref:g2:G_1",
        "G_1/shop/public/tables#more",
        "G_1/shop/public/tables#jump",
    ] {
        assert!(
            !nav_selection_is_persistable(transient),
            "{transient} 是视图临时行，不该跨重启记"
        );
    }
}

/// 只有「连接中」徽标挂循环动画。
///
/// 为何要铉：循环动画每帧申请重绘，挂到稳态（已连 / 未连 / 失败）上 = 窗口永远在重绘，
/// 而截图与肉眼都看不出来。新增状态时不要顺手把它也挂上。
#[test]
fn only_the_connecting_badge_pulses() {
    assert!(nav_badge_pulses(NavBadgeStatus::Connecting));
    for quiet in [
        NavBadgeStatus::Connected,
        NavBadgeStatus::Failed,
        NavBadgeStatus::Idle,
    ] {
        assert!(
            !nav_badge_pulses(quiet),
            "稳定态不带动效（动效解释变化，不做常驻装饰）"
        );
    }
}

/// 窗口级：搜索结果行**在列表里**——进漫游序列（↑↓ 可达）、被虚拟列表真画出来、
/// 与树行共用同一片滚动区。
///
/// 为何要铉：以前结果区是虚拟列表**之外**一个自带 128px 上限的滚动块——键盘走不到、
/// 无选中反馈，`NAV_SEARCH_MAX_ROWS` = 100 条还要在那个小窗里二段滚动。
#[gpui_kit::test]
fn search_hit_rows_join_the_list_and_the_roaming_order(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        seed_reveal_state(
            view.read(cx),
            conn,
            "shop",
            "public",
            vec![table_node(conn, "shop", "public", "orders")],
            None,
        );
    });
    redraw(cx);

    // 结果回填（真实路径是后台搜索结果；这里把状态摆成“刚回来”）。
    // 搜索框文字必须与 `search_query` 一致：不一致时下一帧会当成“要新搜一次”而清空结果（还要读库）。
    let hits = vec![
        hit("table", "orders", None, Some("public"), Some("shop")),
        hit(
            "column",
            "order_id",
            Some("orders"),
            Some("public"),
            Some("shop"),
        ),
    ];
    cx.update(|window, cx| {
        set_search_text(&view, "or", window, cx);
        view.update(cx, |view, cx| {
            let mut nav = view.nav.borrow_mut();
            nav.search_query = Some("or".to_string());
            nav.search_hits = hits.clone();
            nav.search_searched = 1;
            cx.notify();
        });
    });

    let rows = assert_collect_matches_render(&view, cx, "结果回填");
    let hit_keys = ids(&[
        "search:0:G_1/shop/public/orders",
        "search:1:G_1/shop/public/orders/order_id",
    ]);
    assert_eq!(
        &all_keys(&rows)[..2],
        hit_keys.as_slice(),
        "命中行排在列表最前（与旧的「结果区在树顶」同观感），且每行一个位次"
    );
    // 漫游序列真的把它们收了进去：↑↓ 从零开始往下走，第一站就是第一条命中。
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.nav_move(1, cx));
    });
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).nav.borrow().selected_key.clone()),
        Some(hit_keys[0].clone()),
        "↑↓ 要能走到命中行（结果区不再是键盘死区）"
    );

    // 行真的被画在页面上（有元素、有非零尺寸）：状态对了但列表不画是另一回事。
    let drawn = cx
        .debug_bounds("nav-row-search-hit")
        .expect("命中行应被虚拟列表画出");
    assert!(
        drawn.size.height > Pixels::ZERO,
        "命中行高度由列表按估算高度定（0 = 估出来了也没生效）"
    );
}

/// 「结构洞察」的靶：表 / 视图用它所在的 schema，schema 节点用自己；列 / 例行与
/// catalog 节点不给（后者要跨方言的“全部 schema”语义，未定）。
#[test]
fn schema_insight_target_covers_tables_views_and_schemas() {
    let table_path = NavPath::Table {
        catalog: "shop".into(),
        schema: "public".into(),
        table: "orders".into(),
    };
    let expect = |target: Option<ObjectRef>| {
        let t = target.expect("应当给靶");
        assert_eq!(t.conn_id, "G_1");
        assert_eq!(t.catalog, "shop");
        assert_eq!(t.schema, "public");
        assert_eq!(t.kind, ObjectKind::Schema, "结构洞察的靶一律是 Schema 引用");
    };

    expect(insight_schema_target(
        &NavNodeKind::Table { row_estimate: None },
        Some(&table_path),
        "G_1",
    ));
    expect(insight_schema_target(
        &NavNodeKind::View,
        Some(&table_path),
        "G_1",
    ));
    expect(insight_schema_target(
        &NavNodeKind::Schema,
        Some(&NavPath::Schema {
            catalog: "shop".into(),
            schema: "public".into(),
        }),
        "G_1",
    ));

    // 列 / 例行（没有 schema 归属）/ catalog（跨方言语义未定）都不给
    assert!(
        insight_schema_target(
            &NavNodeKind::Column {
                data_type: "int".into(),
                nullable: false,
                primary: false,
                foreign: false,
            },
            None,
            "G_1",
        )
        .is_none()
    );
    assert!(
        insight_schema_target(
            &NavNodeKind::Catalog,
            Some(&NavPath::Catalog {
                catalog: "shop".into(),
            }),
            "G_1",
        )
        .is_none()
    );
}

/// 索引命中 → 属性定位：表带 catalog/schema，列带所属表（parent），未知类别不接。
#[test]
fn search_hit_maps_to_property_ref() {
    let hit = |object_type: &str, name: &str, parent: Option<&str>| crate::nav_jobs::SearchHit {
        conn_id: "P_conn_hit".to_string(),
        conn_label: "本地库".to_string(),
        driver: "duckdb".to_string(),
        object_type: object_type.to_string(),
        object_name: name.to_string(),
        parent_name: parent.map(str::to_string),
        catalog: Some("main".to_string()),
        schema: Some("public".to_string()),
        snippet: None,
        hit_source: crate::nav_jobs::HitSource::Name,
    };

    let table = nav_search_hit_property(&hit("table", "orders", None)).expect("表命中应可定位");
    assert_eq!(table.kind, PropertyKind::Table);
    assert_eq!(table.name, "orders");
    assert_eq!(table.catalog.as_deref(), Some("main"));
    assert_eq!(table.schema.as_deref(), Some("public"));
    assert_eq!(table.parent, None);
    assert_eq!(table.source, NavSource::from_conn_id("P_conn_hit"));

    let col = nav_search_hit_property(&hit("column", "order_id", Some("orders")))
        .expect("列命中应可定位");
    assert_eq!(col.kind, PropertyKind::Column);
    assert_eq!(
        col.parent.as_deref(),
        Some("orders"),
        "列必须带所属表（属性面板靠它区分是哪张表的列）"
    );

    // 未知类别（如索引里可能出现的 index / routine）不提供属性定位
    assert!(nav_search_hit_property(&hit("index", "idx_a", None)).is_none());
}

/// 搜索词门槛：≥ 2 个字符（含空白裁剪）；单字符不打搜索（命中面过大且几乎必然还要改）。
#[test]
fn search_query_requires_two_chars() {
    assert!(!nav_search_query_ready(""));
    assert!(!nav_search_query_ready("o"));
    assert!(!nav_search_query_ready("  o  "));
    assert!(nav_search_query_ready("or"));
    assert!(nav_search_query_ready(" 订单 "));
}

/// 命中行的类别短标签（给用户看的中文；未知类别兜到「对象」）。
#[test]
fn object_type_labels_are_localized() {
    assert_eq!(nav_object_type_label("table"), "表");
    assert_eq!(nav_object_type_label("view"), "视图");
    assert_eq!(nav_object_type_label("schema"), "模式");
    assert_eq!(nav_object_type_label("column"), "列");
    assert_eq!(
        nav_object_type_label("whatever"),
        "对象",
        "未知类别不得显示成空白"
    );
}

/// Mock / 洞察表入口的引用靶：视图必须标成 `View`（曾经一律标成 `Table`）。
#[test]
fn data_target_kind_follows_the_node() {
    let target = |kind: NavNodeKind| {
        nav_data_target(
            &kind,
            "P_1",
            "shop".into(),
            "public".into(),
            "orders".into(),
        )
    };
    assert_eq!(
        target(NavNodeKind::Table { row_estimate: None })
            .expect("表应给靶")
            .kind,
        ObjectKind::Table
    );
    assert_eq!(
        target(NavNodeKind::View).expect("视图应给靶").kind,
        ObjectKind::View,
        "视图不能标成表（跨屏身份靠 kind 区分）"
    );
    assert!(target(NavNodeKind::Schema).is_none(), "非数据类节点不给靶");
}

/// `ObjectRef` 的 key 与导航树节点 key **同构**——这是搜索命中与树节点
/// 判定“是不是同一个对象”的契约（将来「在树中定位」直接靠它，不再各拼一套）。
#[test]
fn object_ref_key_matches_nav_node_key() {
    // 表：树上的 key = child_key(conn, [catalog, schema, name])
    let table = ObjectRef::table("P_1", "shop", "public", "orders");
    assert_eq!(
        table.key(),
        NavNode::child_key("P_1", &["shop", "public", "orders"])
    );

    // 列：树上的 key = child_key(conn, [catalog, schema, 表, 列])
    let column = ObjectRef::column("P_1", "shop", "public", "orders", "order_id");
    assert_eq!(
        column.key(),
        NavNode::child_key("P_1", &["shop", "public", "orders", "order_id"])
    );

    // schema：树上的 key = child_key(conn, [catalog, schema])
    let schema = ObjectRef::schema("G_1", "shop", "public");
    assert_eq!(schema.key(), NavNode::child_key("G_1", &["shop", "public"]));

    // 无 Catalog 层的驱动：导航侧把 catalog 同时当 schema（`load_folders(conn, c, c)`），
    // 因此两边都拿到重复段——关键是一致，不是好看。
    let no_schema = ObjectRef::table("G_1", "mall", "mall", "order");
    assert_eq!(
        no_schema.key(),
        NavNode::child_key("G_1", &["mall", "mall", "order"])
    );
}

/// 索引命中 → 统一引用 → 属性定位：走完这条通路后，字段与树节点那条路完全一致。
#[test]
fn search_hit_ref_agrees_with_tree_side_ref() {
    let hit = crate::nav_jobs::SearchHit {
        conn_id: "P_1".to_string(),
        conn_label: "本地库".to_string(),
        driver: "postgres".to_string(),
        object_type: "column".to_string(),
        object_name: "order_id".to_string(),
        parent_name: Some("orders".to_string()),
        catalog: Some("shop".to_string()),
        schema: Some("public".to_string()),
        snippet: None,
        hit_source: crate::nav_jobs::HitSource::Name,
    };
    let from_hit = nav_search_hit_ref(&hit).expect("列命中应可寻址");
    let from_tree = ObjectRef::column("P_1", "shop", "public", "orders", "order_id");
    assert_eq!(
        from_hit.key(),
        from_tree.key(),
        "搜索与树必须给出同一个 key"
    );
    assert_eq!(from_hit, from_tree);
}

/// 分页追加：按 key 去重，并返回新增条数（追加方靠它判断“是否翻到底”）。
#[test]
fn merge_page_dedupes_by_key_and_reports_appended() {
    let node = |key: &str| {
        NavNode::new(
            key.to_string(),
            key.to_string(),
            "P_conn_merge",
            NavNodeKind::Table { row_estimate: None },
            false,
        )
    };

    let mut loaded = vec![node("a"), node("b")];
    // 与已有重叠一条（b）+ 新的一条（c）
    let appended = nav_merge_page(&mut loaded, vec![node("b"), node("c")]);
    assert_eq!(appended, 1, "只有 c 是新增");
    assert_eq!(
        loaded.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(),
        vec!["a", "b", "c"],
        "顺序保持：已加载在前、新页在后"
    );

    // 整页重复（刷新后二次读交叠）：新增 0，长度不变
    assert_eq!(nav_merge_page(&mut loaded, vec![node("a")]), 0);
    assert_eq!(loaded.len(), 3, "重复节点不得再入列（元素 id 会冲突）");
}

#[test]
fn nav_reorder_moves_and_appends() {
    let base = ids(&["a", "b", "c"]);
    // 已在列表里：摘除后插到目标之前。
    assert_eq!(
        nav_reorder(&base, "c", Some("a")),
        Some(ids(&["c", "a", "b"]))
    );
    assert_eq!(
        nav_reorder(&base, "a", Some("c")),
        Some(ids(&["b", "a", "c"]))
    );
    // 不在列表里（新归组）：插到目标之前；无目标则追加。
    assert_eq!(
        nav_reorder(&base, "z", Some("b")),
        Some(ids(&["a", "z", "b", "c"]))
    );
    assert_eq!(
        nav_reorder(&base, "z", None),
        Some(ids(&["a", "b", "c", "z"]))
    );
    // 空容器：首个成员落在末尾。
    assert_eq!(nav_reorder(&[], "z", None), Some(ids(&["z"])));
}

#[test]
fn nav_step_swaps_neighbours_and_stops_at_bounds() {
    let base = ids(&["a", "b", "c"]);
    // 中间项上下各一步。
    assert_eq!(nav_step(&base, "b", -1), Some(ids(&["b", "a", "c"])));
    assert_eq!(nav_step(&base, "b", 1), Some(ids(&["a", "c", "b"])));
    // 末项上移 / 首项下移。
    assert_eq!(nav_step(&base, "c", -1), Some(ids(&["a", "c", "b"])));
    assert_eq!(nav_step(&base, "a", 1), Some(ids(&["b", "a", "c"])));
    // 边界：首项上移 / 末项下移 → 无变化。
    assert_eq!(nav_step(&base, "a", -1), None);
    assert_eq!(nav_step(&base, "c", 1), None);
    // 不在容器里（例如对象节点被过滤掉）→ 无变化。
    assert_eq!(nav_step(&base, "z", 1), None);
    assert_eq!(nav_step(&[], "z", 1), None);
}

#[test]
fn nav_order_members_puts_manual_first_then_names() {
    let name = |id: &str| match id {
        "P_b" => "zeta".to_string(),
        "P_c" => "Alpha".to_string(),
        "P_d" => "beta".to_string(),
        other => other.to_string(),
    };
    // 手动排序的两个按序号在前；未排的三个按名称（大小写不敏感）升序在后。
    let stored = vec![
        ("P_a".to_string(), Some(1)),
        ("P_b".to_string(), None),
        ("P_d".to_string(), Some(0)),
        ("P_c".to_string(), None),
        ("P_e".to_string(), None),
    ];
    assert_eq!(
        nav_order_members(&stored, name, &[]),
        ids(&["P_d", "P_a", "P_c", "P_e", "P_b"])
    );
    // 全未排：纯名称序。
    let stored = vec![("P_b".to_string(), None), ("P_c".to_string(), None)];
    assert_eq!(nav_order_members(&stored, name, &[]), ids(&["P_c", "P_b"]));
    // 全已排：按序号（与本传入顺序无关）。
    let stored = vec![("P_b".to_string(), Some(1)), ("P_a".to_string(), Some(0))];
    assert_eq!(nav_order_members(&stored, name, &[]), ids(&["P_a", "P_b"]));
    assert!(nav_order_members(&[], name, &[]).is_empty());
}

#[test]
fn nav_order_members_puts_recent_before_names_but_after_manual() {
    let name = |id: &str| id.to_string();
    // 未排段里：最近使用过的（新→旧）在最前，其余按名称；手动排序仍优先。
    let stored = vec![
        ("P_a".to_string(), None),
        ("P_b".to_string(), None),
        ("P_c".to_string(), None),
        ("P_d".to_string(), Some(0)),
    ];
    // 最近顺序 P_b → P_c：未排段 = P_b, P_c, P_a（P_a 按名称殿后）。
    assert_eq!(
        nav_order_members(&stored, name, &["P_b".into(), "P_c".into()]),
        ids(&["P_d", "P_b", "P_c", "P_a"])
    );
    // 最近列表里含已手动排序的连接：不影响手动段，也不重复出现。
    assert_eq!(
        nav_order_members(&stored, name, &["P_d".into(), "P_b".into()]),
        ids(&["P_d", "P_b", "P_a", "P_c"])
    );
    // 最近列表里的连接不在成员中：忽略。
    assert_eq!(
        nav_order_members(&stored, name, &["P_x".into()]),
        ids(&["P_d", "P_a", "P_b", "P_c"])
    );
}

#[test]
fn nav_reorder_skips_no_op_moves() {
    let base = ids(&["a", "b", "c"]);
    // 落到自己身上。
    assert_eq!(nav_reorder(&base, "b", Some("b")), None);
    // 已经正好在目标之前。
    assert_eq!(nav_reorder(&base, "a", Some("b")), None);
    // 已在末尾且要追加到末尾。
    assert_eq!(nav_reorder(&base, "c", None), None);
    // 目标不在列表里（被并发删除）：退化为追加；已在末尾则不写库。
    assert_eq!(
        nav_reorder(&base, "a", Some("gone")),
        Some(ids(&["b", "c", "a"]))
    );
    assert_eq!(nav_reorder(&base, "c", Some("gone")), None);
}

#[test]
fn type_labels_prefer_the_catalog_over_the_builtin_table() {
    // 目录就绪：新增类型不必改代码就有正确名称与分类
    assert_eq!(
        nav_type_label("snowflake", Some(("Snowflake", "analytics"))),
        "Snowflake（分析型）"
    );
    // 目录里分类未知 / 为空：只给名称，不编造分类
    assert_eq!(nav_type_label("weird", Some(("WeirdDB", ""))), "WeirdDB");
    assert_eq!(
        nav_type_label("snowflake", Some(("Snowflake", "whatever"))),
        "Snowflake"
    );
    // 目录里的名称是空白 → 当没给（回退内置表）
    assert_eq!(
        nav_type_label("mysql", Some(("   ", "relational"))),
        "MySQL（关系型）"
    );

    // 目录未就绪 / 类型不在目录：内置表兜底，认不出就原样显示 id
    assert_eq!(nav_type_label("mysql", None), "MySQL（关系型）");
    assert_eq!(nav_type_label("postgresql", None), "PostgreSQL（关系型）");
    assert_eq!(nav_type_label("snowflake", None), "snowflake");

    // 短名（facet 菜单 / 筛选药丸）：目录名优先，无分类后缀
    assert_eq!(nav_type_short_label("mysql", None), "MySQL");
    assert_eq!(
        nav_type_short_label("snowflake", Some(("Snowflake", "analytics"))),
        "Snowflake"
    );
    assert_eq!(nav_type_short_label("snowflake", None), "snowflake");
}

#[test]
fn scope_tooltip_explains_each_domain() {
    // 归属域短码是系统事实但不是自解释的（原型设计 §2.3）：每档都要给一句人话。
    for (source, needle) in [(NavSource::Project, "项目"), (NavSource::Global, "全局")] {
        let text = nav_scope_tooltip(source);
        assert!(text.starts_with("归属域："), "{text}");
        assert!(text.contains(needle), "{text}");
    }
}

#[test]
fn relative_time_reads_naturally_and_survives_clock_skew() {
    // 面板底状态行的「元数据更新于 X」文案（口径对齐 `analytics_resource::present`）。
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000_000);
    assert_eq!(nav_relative_time(now, now), "刚刚");
    assert_eq!(
        nav_relative_time(now, now - Duration::from_secs(59)),
        "刚刚"
    );
    assert_eq!(
        nav_relative_time(now, now - Duration::from_secs(60)),
        "1 分钟前"
    );
    assert_eq!(
        nav_relative_time(now, now - Duration::from_secs(5 * 60)),
        "5 分钟前"
    );
    assert_eq!(
        nav_relative_time(now, now - Duration::from_secs(3 * 3600)),
        "3 小时前"
    );
    assert_eq!(
        nav_relative_time(now, now - Duration::from_secs(2 * 86400)),
        "2 天前"
    );
    // 时钟回拨：不显示负数（给「刚刚」）。
    assert_eq!(
        nav_relative_time(now, now + Duration::from_secs(600)),
        "刚刚"
    );
}

#[test]
fn nav_kind_icons_encode_kind_by_shape_not_color() {
    // v8 修订点 1：类别靠**形状**辨认（颜色留给状态），所以每一类必须有自己的资产路径；
    // 且形状不随主题 / 状态变（展开态只换文件夹的开 / 合）。
    let table = NavNodeKind::Table { row_estimate: None };
    let view = NavNodeKind::View;
    let column = NavNodeKind::Column {
        data_type: "int".into(),
        nullable: true,
        primary: false,
        foreign: false,
    };
    let routine = NavNodeKind::Routine {
        routine_type: "FUNCTION".into(),
    };
    let shapes: Vec<(&str, &'static str)> = vec![
        ("catalog", nav_kind_icon(&NavNodeKind::Catalog, false)),
        ("schema", nav_kind_icon(&NavNodeKind::Schema, false)),
        (
            "folder-tables",
            nav_kind_icon(&NavNodeKind::Folder(NavFolder::Tables), false),
        ),
        ("table", nav_kind_icon(&table, false)),
        ("view", nav_kind_icon(&view, false)),
        ("column", nav_kind_icon(&column, false)),
        ("routine", nav_kind_icon(&routine, false)),
        ("sequence", nav_kind_icon(&NavNodeKind::Sequence, false)),
        ("trigger", nav_kind_icon(&NavNodeKind::Trigger, false)),
    ];
    let unique: HashSet<&str> = shapes.iter().map(|(_, path)| *path).collect();
    assert_eq!(
        unique.len(),
        shapes.len(),
        "每类一个形状，不允许两类共用同一资产：{shapes:?}"
    );
    // 同屏高频共现的三类不允许同形（表 / 视图 / 列）。
    assert_ne!(nav_kind_icon(&table, false), nav_kind_icon(&view, false));
    assert_ne!(nav_kind_icon(&table, false), nav_kind_icon(&column, false));
    // 连接根与 Catalog 都是「库」形状（连接行本身画徽标，不用这个图标）。
    let connection = NavNodeKind::Connection {
        source: NavSource::Project,
        driver: "postgres_native".into(),
        connected: true,
    };
    assert_eq!(
        nav_kind_icon(&connection, false),
        nav_kind_icon(&NavNodeKind::Catalog, false)
    );
    // 文件夹：展开 / 收起是两个形状（其余类别与展开态无关）。
    let folder = NavNodeKind::Folder(NavFolder::Tables);
    assert_ne!(nav_kind_icon(&folder, false), nav_kind_icon(&folder, true));
}

#[test]
fn type_badge_maps_known_types_and_falls_back() {
    // 已知类型：形状与 2 字母按映射表（原型设计 §2.3）。
    assert_eq!(
        nav_type_badge("postgresql"),
        ("icons/database.svg", "PG".into())
    );
    assert_eq!(nav_type_badge("sqlite"), ("icons/file.svg", "SQ".into()));
    assert_eq!(nav_type_badge("redis"), ("icons/braces.svg", "RD".into()));
    // 目录外类型：回退通用形状 + 类型名首 2 字母（大写）。
    let (path, letters) = nav_type_badge("snowflake");
    assert_eq!(path, "icons/database.svg");
    assert_eq!(letters, "SN");
    // 空类型 id：不做空字母，回退 `DB`。
    assert_eq!(nav_type_badge("").1, "DB");
}

#[test]
fn search_facets_parse_tokens_and_free_text() {
    let p = parse_nav_search("prod scope:global type:mysql tag:核心");
    assert_eq!(p.free, "prod");
    assert_eq!(p.source, Some(NavSource::Global));
    assert_eq!(p.db_type.as_deref(), Some("mysql"));
    assert_eq!(p.tag.as_deref(), Some("核心"));
    assert_eq!(p.active, 3);
    // `source:` 为 `scope:` 历史别名，短码亦可。
    let p = parse_nav_search("source:P driver:postgres_native");
    assert_eq!(p.source, Some(NavSource::Project));
    assert_eq!(p.driver.as_deref(), Some("postgres_native"));
    assert!(p.free.is_empty());
    // 空值 / 未识别前缀不吞字（保留在自由文本）。
    let p = parse_nav_search("tag: foo:bar");
    assert!(p.tag.is_none());
    assert_eq!(p.free, "tag: foo:bar");
    assert_eq!(p.active, 0);
}

#[test]
fn type_short_label_strips_category_suffix() {
    assert_eq!(nav_type_short_label("postgresql", None), "PostgreSQL");
    // 未知类型回退原 id。
    assert_eq!(nav_type_short_label("snowflake", None), "snowflake");
}

/// 失败的节点必须能**重试**：收起再展开 / 点那行红字都算重试。
///
/// 为何这条判据要单独钉住：`attempted`（已请求过就跳过）是懒加载的拦截标记，
/// 缺了「失败且手里没东西」这一支，红字会像焊在树上——用户只剩右键「刷新元数据」。
/// 反过来，已经有子节点的失败是**翻页**失败，不该被这条判据顺手把前缀换掉。
#[test]
fn a_failed_node_without_children_is_a_retry() {
    let key = "G_1/shop";
    let mut s = NavViewState::default();

    // 还没请求过：没什么可重试的（正常首屏加载）。
    assert!(!nav_load_is_retry(&s, key));

    // 请求过、成功了：`attempted` 拦着，不再重查。
    s.attempted.insert(key.to_string());
    assert!(!nav_load_is_retry(&s, key));

    // 请求过、失败了、手里没有子节点：这次展开就是重试。
    s.errors.insert(key.to_string(), "连接不可用".to_string());
    assert!(nav_load_is_retry(&s, key));

    // 手里已经有子节点（翻页失败）：交给「加载更多」那一行自己重试。
    s.children.insert(key.to_string(), Vec::new());
    assert!(!nav_load_is_retry(&s, key));
}

/// 重试前的清理：失败 / 已请求 / 加载中三样痕迹都要抹掉。
///
/// 漏掉 `attempted` 的话，紧接着的 `ensure_nav_loaded` 会当场把它拦回去——
/// 用户点了「重试」，界面纹丝不动。
#[test]
fn retry_clears_the_failure_bookkeeping() {
    let key = "G_1/shop";
    let mut s = NavViewState::default();
    s.attempted.insert(key.to_string());
    s.errors.insert(key.to_string(), "连接不可用".to_string());
    s.loading.insert(key.to_string());

    nav_forget_attempt(&mut s, key);

    assert!(!s.errors.contains_key(key), "红字要先撤掉");
    assert!(!s.attempted.contains(key), "不然下一次请求会被拦回去");
    assert!(!s.loading.contains(key));
}

// ---------- S4-N3 前缀跳转纯函数矩阵 ----------

/// 组装最小行序（key + 可选显示名；无名称行 = 「更多 / 已定位 / 搜索命中」类）。
/// 只填前缀跳转用到的字段，其余字段给缺省值（`conn_id` 空、无路径、无子节点）。
fn order_with_names(pairs: &[(&str, Option<&str>)]) -> Vec<super::NavOrderItem> {
    pairs
        .iter()
        .map(|(k, n)| super::NavOrderItem {
            key: (*k).to_string(),
            conn_id: String::new(),
            path: None,
            property: None,
            has_children: false,
            expanded: false,
            name: n.map(|s| s.to_string()),
        })
        .collect()
}

#[test]
fn prefix_match_finds_accumulated_prefix_case_insensitive() {
    let order = order_with_names(&[
        ("a", Some("Alpha")),
        ("b", Some("beta")),
        ("c", Some("AlphaPrime")),
    ]);
    // 「al」前缀应命中 Alpha 而非 AlphaPrime；大小写不敏感。
    assert_eq!(super::nav_match_prefix(&order, "AL", 0), Some(0));
    // 「alpha」前缀从 0 起也只会命中 Alpha（AlphaPrime 前缀更长但第一个匹配即停）。
    assert_eq!(super::nav_match_prefix(&order, "alpha", 0), Some(0));
}

#[test]
fn prefix_match_wraps_around_and_skips_nameless_rows() {
    let order = order_with_names(&[
        ("x", Some("Xray")),
        ("skip", None), // 无名称行不参与
        ("y", Some("Yankee")),
        ("z", Some("Xylophone")),
    ]);
    // 从 1 起循环：1 是无名称行跳过 → 2 Yankee 不匹配 → 3 Xylophone 命中（环绕语义）。
    assert_eq!(super::nav_match_prefix(&order, "x", 1), Some(3));
    // 从 0 起首行即命中。
    assert_eq!(super::nav_match_prefix(&order, "x", 0), Some(0));
}

#[test]
fn prefix_match_respects_start_after_selected_row() {
    let order = order_with_names(&[
        ("a", Some("Apple")),
        ("b", Some("Apricot")),
        ("c", Some("Acer")),
    ]);
    // 选中 a（start=1）：下一个「ap」前缀是 Apricot；不会回跳到 Apple（start 已越过它）。
    assert_eq!(super::nav_match_prefix(&order, "ap", 1), Some(1));
    // 选中 b（start=2）：ap 无后续匹配 → 环绕到 a（Apple）。
    assert_eq!(super::nav_match_prefix(&order, "ap", 2), Some(0));
}

#[test]
fn prefix_match_handles_empty_and_unmatched() {
    let order = order_with_names(&[("a", Some("Apple")), ("b", Some("Banana"))]);
    assert_eq!(super::nav_match_prefix(&order, "", 0), None);
    assert_eq!(super::nav_match_prefix(&order, "zz", 0), None);
    assert_eq!(super::nav_match_prefix(&[], "a", 0), None);
}

#[test]
fn prefix_match_matches_full_prefix_not_first_char() {
    let order = order_with_names(&[
        ("a", Some("Alpha")),
        ("b", Some("Beta")),
        ("c", Some("Bravo")),
    ]);
    // 「br」前缀只命中 Bravo（Beta 不匹配 br）。
    assert_eq!(super::nav_match_prefix(&order, "br", 0), Some(2));
    // 单字符与旧首字母行为视觉等价：命中第一个以 b 开头的行。
    assert_eq!(super::nav_match_prefix(&order, "b", 0), Some(1));
}

// ---------- B4 连接菜单连接态门控 ----------
//
// 对象菜单的类型白名单 / 门控 / 分组顺序已并入 L4 动作注册表（`crate::nav::actions`），
// 纯函数矩阵断言见 `nav/actions/registry.rs` 的 `#[cfg(test)]`；此处仅保留连接根菜单门控。

#[test]
fn conn_menu_gates_only_refresh_on_disconnect() {
    use super::nav_conn_menu_enabled;
    use crate::nav::actions::NavActionId;
    // 连接菜单只有「刷新元数据」断连置灰，其余无条件项保持可用。
    assert!(!nav_conn_menu_enabled(NavActionId::RefreshProps, false));
    assert!(nav_conn_menu_enabled(NavActionId::RefreshProps, true));
    assert!(nav_conn_menu_enabled(NavActionId::OpenSql, false));
    assert!(nav_conn_menu_enabled(NavActionId::CopyName, false));
    assert!(nav_conn_menu_enabled(NavActionId::InsightPanel, false));
    assert!(nav_conn_menu_enabled(NavActionId::ShowProperties, false));
}

// ---------- B5-2 D7 空态占位行 ----------

/// 顶层本地筛选无匹配：摆一条 FilterEmpty 占位；占位行不可选、不进键盘漫游。
#[gpui_kit::test]
fn placeholder_filter_empty_at_root_is_not_selectable_and_skipped_by_roaming(
    cx: &mut gpui_kit::TestAppContext,
) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        view.update(cx, |view, _cx| {
            let mut nav = view.nav.borrow_mut();
            nav.groups_loaded = true;
            nav.loading.clear();
            nav.attempted.clear();
            nav.expanded.clear();
        });
    });
    // 走输入框写筛选词：render 每帧从输入框重算 `filter`，直接改状态会被冲掉（1 字不达
    // 索引搜索 2 字门槛，`search_query` 保持 None）。
    cx.update(|window, cx| set_search_text(&view, "z", window, cx));
    let rows = assert_collect_matches_render(&view, cx, "顶层筛选空态");
    assert_eq!(
        rows.len(),
        1,
        "连接壳被滤掉后只剩一条占位行，实际：{:?}",
        all_keys(&rows)
    );
    let NavRow::Placeholder {
        kind,
        depth,
        scope_key,
        message,
    } = &rows[0]
    else {
        panic!("首行应为占位行，实际：{:?}", all_keys(&rows));
    };
    assert_eq!(*kind, PlaceholderKind::FilterEmpty);
    assert_eq!(*depth, 0);
    assert_eq!(scope_key, "root");
    assert_eq!(message, "当前筛选无匹配对象");
    assert!(!rows[0].selectable(), "占位行不可选中");
    assert!(rows[0].node().is_none());
    assert!(rows[0].conn_id().is_none());
    assert!(roam_keys(&rows).is_empty(), "占位行不进键盘漫游序列");
}

/// 顶层索引搜索完成且无命中：连接壳仍可见，但对象行无 → SearchEmpty 占位排在连接行之后；
/// 占位行不进漫游，消息带上原词。
#[gpui_kit::test]
fn placeholder_search_empty_lands_after_connection_shell_and_carries_query(
    cx: &mut gpui_kit::TestAppContext,
) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        view.update(cx, |view, _cx| {
            let mut nav = view.nav.borrow_mut();
            nav.groups_loaded = true;
            nav.loading.clear();
            nav.attempted.clear();
            nav.expanded.clear();
            nav.filter = String::new();
            nav.search_query = Some("abc".to_string());
            nav.search_searched = 1;
            nav.search_hits.clear();
        });
    });
    let rows = assert_collect_matches_render(&view, cx, "顶层搜索空态");
    let placeholder = rows
        .iter()
        .find(|row| matches!(row, NavRow::Placeholder { .. }))
        .expect("应有一条搜索空态占位");
    let NavRow::Placeholder {
        kind,
        depth,
        scope_key,
        message,
    } = placeholder
    else {
        unreachable!()
    };
    assert_eq!(*kind, PlaceholderKind::SearchEmpty);
    assert_eq!(*depth, 0);
    assert_eq!(scope_key, "root");
    assert_eq!(message, "索引中未找到「abc」");
    // 未分组头 + 连接壳在前、占位在后；漫游序列只含连接壳，占位不进序列。
    let group_header = format!("group:{}", engine::persistence::UNGROUPED_SCOPE);
    assert_eq!(
        all_keys(&rows),
        ids(&[&group_header, conn, &placeholder.key()])
    );
    assert_eq!(roam_keys(&rows), ids(&[conn]));
}

/// 容器内本地筛选：连接壳靠标签通过、schema 自身名命中、子层对象全不匹配 →
/// schema 下摆容器级 FilterEmpty；分页未拉完或在途加载时不摆（由 `collect_node_rows`
/// 门控，此处钉住摆出来的那一条）。
#[gpui_kit::test]
fn placeholder_filter_empty_lands_inside_the_matching_container(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let catalog_key = "G_1/shop";
    let schema_key = "G_1/shop/public";
    let (view, cx) = open_nav_view(cx, conn);
    cx.update(|_window, cx| {
        seed_reveal_state(
            view.read(cx),
            conn,
            "shop",
            "public",
            vec![table_node(conn, "shop", "public", "customers")],
            None,
        );
        view.update(cx, |view, _cx| {
            let mut nav = view.nav.borrow_mut();
            nav.groups_loaded = true;
            nav.loading.clear();
            nav.attempted.clear();
            nav.expanded.clear();
            // 标签名与筛选词一致：连接壳靠标签通过；schema 名 "public" 命中、表名不命中。
            nav.tags.insert(
                conn.to_string(),
                vec![tag::Tag {
                    id: "t1".to_string(),
                    name: "public".to_string(),
                    color: None,
                    icon: None,
                    scope: tag::SCOPE_GLOBAL.to_string(),
                    created_at: String::new(),
                    deleted_at: None,
                }],
            );
            for key in [conn, catalog_key, schema_key] {
                nav.expanded.insert(key.to_string());
            }
        });
    });
    // 1 字 "p"：命中标签与 schema 名 "public"，不命中表 customers；不达索引 2 字门槛。
    cx.update(|window, cx| set_search_text(&view, "p", window, cx));
    let rows = assert_collect_matches_render(&view, cx, "容器内筛选空态");
    let placeholder = rows
        .iter()
        .find(|row| matches!(row, NavRow::Placeholder { .. }))
        .expect("schema 下应有一条容器级占位");
    let NavRow::Placeholder {
        kind,
        depth,
        scope_key,
        ..
    } = placeholder
    else {
        unreachable!()
    };
    assert_eq!(*kind, PlaceholderKind::FilterEmpty);
    assert_eq!(*depth, 3, "占位缩进与 schema 子节点同档");
    assert_eq!(scope_key, schema_key, "占位挂在命中的 schema 容器名下");
    // 连接壳 / catalog / schema 三行可漫游，占位不进序列。
    assert_eq!(
        roam_keys(&rows),
        ids(&[conn, catalog_key, schema_key]),
        "占位行不可漫游，序列只剩树行"
    );
}

/// D11：搜索签名纳入匹配模式 / 搜注释 / 搜定义——词相同但任一标志翻转都判变更并重搜；
/// 词与全部标志都相同时不判变更（旧三字段签名漏掉后三者，toggle 会被误判为“没变”）。
/// 定义开关本批虽置灰不产生候选，签名仍纳入，采集链路接通后无需再改签名口径。
#[gpui_kit::test]
fn search_signature_flips_on_mode_and_corpus_flags(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view(cx, conn);
    use crate::nav_jobs::NameMatchMode;

    // 首轮排程：默认前缀、不搜注释 / 定义。
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.nav_schedule_index_search("ord", cx));
    });
    let first = cx
        .update(|_window, cx| view.read(cx).nav.borrow().search_sig.clone())
        .expect("首轮排程应写入签名");
    assert_eq!(first.0, "ord");
    assert!(matches!(first.4, NameMatchMode::StartsWith));
    assert!(!first.5 && !first.6);

    // 预置一条已有命中；词与标志都不变 → 不判变更，命中保留、签名不换。
    cx.update(|_window, cx| {
        view.update(cx, |view, _cx| {
            view.nav.borrow_mut().search_hits =
                vec![hit("table", "orders", None, Some("public"), Some("shop"))];
        });
        view.update(cx, |view, cx| view.nav_schedule_index_search("ord", cx));
    });
    let unchanged = cx.update(|_window, cx| {
        let nav = view.read(cx).nav.borrow();
        (nav.search_hits.len(), nav.search_sig.clone())
    });
    assert_eq!(unchanged.0, 1, "签名未变时不清空已有命中");
    assert_eq!(unchanged.1, Some(first.clone()), "签名未变时不更换签名");

    // 翻到包含模式 → 判变更，命中清空、签名模式换成 Contains。
    cx.update(|_window, cx| {
        view.update(cx, |view, _cx| {
            view.nav.borrow_mut().search_name_mode = NameMatchMode::Contains;
        });
        view.update(cx, |view, cx| view.nav_schedule_index_search("ord", cx));
    });
    let contains = cx.update(|_window, cx| {
        let nav = view.read(cx).nav.borrow();
        (nav.search_hits.len(), nav.search_sig.clone())
    });
    assert_eq!(contains.0, 0, "模式变更应清空旧命中重搜");
    assert!(matches!(
        contains.1.as_ref().unwrap().4,
        NameMatchMode::Contains
    ));

    // 翻回前缀 + 开搜注释 → 判变更，签名 comments=true。
    cx.update(|_window, cx| {
        view.update(cx, |view, _cx| {
            let mut nav = view.nav.borrow_mut();
            nav.search_name_mode = NameMatchMode::StartsWith;
            nav.search_comments = true;
        });
        view.update(cx, |view, cx| view.nav_schedule_index_search("ord", cx));
    });
    let comments = cx
        .update(|_window, cx| view.read(cx).nav.borrow().search_sig.clone())
        .unwrap();
    assert!(comments.5, "签名应纳入搜注释标志");
    assert!(!comments.6);

    // 关注释 + 开搜定义 → 判变更，签名 definitions=true（本批无定义候选，仅签名占位）。
    cx.update(|_window, cx| {
        view.update(cx, |view, _cx| {
            let mut nav = view.nav.borrow_mut();
            nav.search_comments = false;
            nav.search_definitions = true;
        });
        view.update(cx, |view, cx| view.nav_schedule_index_search("ord", cx));
    });
    let definitions = cx
        .update(|_window, cx| view.read(cx).nav.borrow().search_sig.clone())
        .unwrap();
    assert!(!definitions.5);
    assert!(definitions.6, "签名应纳入搜定义标志");
}

/// 契约：**外层只开横向溢出时，竖轮不得把树横向推走**（横向画布装配的硬前提）。
///
/// `chrome.rs` 的树区是「视口 `overflow_x_scroll` + 画布 `min_w(NAV_TREE_CANVAS_W)`」两层，
/// 纵向滚动仍归虚拟列表自己（内层 `overflow_scroll` + `lock_scroll_axis`，见
/// `vendor/gpui-base/src/virtual_list.rs:196-212`）。要钉死的是 gpui 的滚轮路由：
/// - 不挂 `restrict_scroll_to_axis` 时，竖向滚轮的 y 被**重映射**成 x
///   （`gpui-pre-0.3.11/src/style.rs:207-216`），滚树的同时整片树会横向漂移；
/// - 挂上之后：竖轮只动内层 y，横向手势只动外层 x。内层锁不锁轴都同此结论。
///
/// 用两层普通 div 复刻基座形状（不引虚拟列表）：
/// - outer：180×200，`overflow_x_scroll` + `track_scroll`（可横滚）
/// - canvas：`w_full().min_w(360.)`（比视口宽，制造横向溢出）
/// - inner：`size_full().overflow_scroll()` + 可选 `lock_scroll_axis()`，内含 900px 高的内容
///   （纵向可滚、横向不可滚——与 `v_virtual_list` 的 `item_bounds` 钉宽同效）
mod scroll_axis_contract {
    use gpui_kit::base::InteractiveElementExt as _;
    use gpui_kit::{
        Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollDelta,
        ScrollEvent, ScrollHandle, StatefulInteractiveElement as _, Styled as _, VisualTestContext,
        Window, point, px,
    };

    struct Shell {
        lock_inner: bool,
        restrict_outer: bool,
        outer: ScrollHandle,
        inner: ScrollHandle,
    }

    impl Render for Shell {
        fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let inner = gpui_kit::div()
                .id("axis-inner")
                .size_full()
                .overflow_scroll()
                .track_scroll(&self.inner)
                .child(gpui_kit::div().h(px(900.)).w_full());
            let inner = if self.lock_inner {
                inner.lock_scroll_axis()
            } else {
                inner
            };
            let outer = gpui_kit::div()
                .id("axis-outer")
                .w(px(180.))
                .h(px(200.))
                .overflow_x_scroll()
                .track_scroll(&self.outer);
            let outer = if self.restrict_outer {
                outer.restrict_scroll_to_axis()
            } else {
                outer
            };
            outer.child(
                gpui_kit::div()
                    .id("axis-canvas")
                    .w_full()
                    .min_w(px(360.))
                    .h_full()
                    .child(inner),
            )
        }
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });
    }

    fn wheel(cx: &mut VisualTestContext, dx: f32, dy: f32) {
        cx.simulate_event(ScrollEvent {
            position: point(px(90.), px(60.)),
            delta: ScrollDelta::Pixels(point(px(dx), px(dy))),
            ..Default::default()
        });
        draw(cx);
    }

    #[gpui_kit::test]
    fn vertical_wheel_stays_on_the_tree_in_both_inner_modes(cx: &mut gpui_kit::TestAppContext) {
        for lock_inner in [true, false] {
            cx.update(gpui_kit::init);
            let outer = ScrollHandle::new();
            let inner = ScrollHandle::new();
            let (_shell, cx) = cx.add_window_view(|_, _| Shell {
                lock_inner,
                restrict_outer: true,
                outer: outer.clone(),
                inner: inner.clone(),
            });
            draw(cx);
            wheel(cx, 0., -60.);
            assert_eq!(
                outer.offset().x.as_f32(),
                0.0,
                "挂 restrict 后竖轮不得推动外层 x（lock_inner={lock_inner}）"
            );
            assert_eq!(
                inner.offset().y.as_f32(),
                -60.0,
                "竖轮应完整作用在树本身上（lock_inner={lock_inner}）"
            );

            inner.set_offset(point(px(0.), px(0.)));
            outer.set_offset(point(px(0.), px(0.)));
            draw(cx);
            wheel(cx, -60., 0.);
            assert_eq!(
                outer.offset().x.as_f32(),
                -60.0,
                "横向手势应驱动外层横滚（lock_inner={lock_inner}）"
            );
            assert_eq!(
                inner.offset().y.as_f32(),
                0.0,
                "横向手势不得带动树纵向滚动（lock_inner={lock_inner}）"
            );
        }
    }

    #[gpui_kit::test]
    fn without_restriction_vertical_wheel_drifts_the_shell(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let outer = ScrollHandle::new();
        let inner = ScrollHandle::new();
        let (_shell, cx) = cx.add_window_view(|_, _| Shell {
            lock_inner: true,
            restrict_outer: false,
            outer: outer.clone(),
            inner: inner.clone(),
        });
        draw(cx);
        wheel(cx, 0., -60.);
        // 这条钉的是「为什么必须挂 restrict」：不挂时同一个竖轮把外层 x 推到 -60。
        assert_eq!(
            outer.offset().x.as_f32(),
            -60.0,
            "未挂 restrict 时 gpui 会把竖轮的 y 重映射到外层 x（这是必须挂 restrict 的原因）"
        );
    }
}

/// 行双击的时间窗口语义：同 key 500ms 内 = 第二击；换行 / 超时 / 三击都不算。
///
/// 这条钉住的是平台缺陷的绕法：`gpui-fast-windows` 不派客户区 `WM_LBUTTONDBLCLK`，
/// `ClickEvent::click_count` 恒为 1，双击只能靠这个时间窗口判。若窗口条件写错，
/// 表现是「单击被吃掉」或「双击永远不触发」——都比编译错误难发现。
#[test]
fn row_double_click_uses_same_key_within_window() {
    use std::time::{Duration, Instant};

    let mut slot: Option<(String, Instant)> = None;
    let key = "P_conn/shop/public/orders";

    // 第一击：记录，不是双击。
    assert!(!super::rows::row_double_click(&mut slot, key));
    assert!(slot.is_some(), "第一击必须留下记录");

    // 立刻再点同一行：第二击。
    assert!(super::rows::row_double_click(&mut slot, key));
    assert!(slot.is_none(), "双击后清空：三击不该再算一次双击");

    // 第三击（紧接着）：重新从第一击开始。
    assert!(!super::rows::row_double_click(&mut slot, key));

    // 换一行再点：不算双击。
    assert!(!super::rows::row_double_click(&mut slot, "P_conn/other"));

    // 超过窗口：同 key 也不算双击。
    slot = Some((key.to_string(), Instant::now() - Duration::from_millis(800)));
    assert!(
        !super::rows::row_double_click(&mut slot, key),
        "超过 500ms 的同一行点击仍是单击"
    );
}

/// 「收起本组」只动本组成员：其它分组的展开项必须原样保留。
///
/// 对应旧实现的反面：旧版取 `nav.groups` 里**全部**分组 id 做全局折叠，
/// 任何一个分组头的按钮都能把全部组一起折叠/展开（语义越界）。
#[test]
fn toggle_fold_members_only_touches_its_own_group() {
    let mut expanded: HashSet<String> = ["A", "A/shop", "A/shop/public", "B", "B/shop"]
        .into_iter()
        .map(str::to_string)
        .collect();

    let folded = super::rows::toggle_fold_members(&mut expanded, &["A".to_string()]);
    assert!(folded, "组内已有展开项时应执行收起");
    assert_eq!(
        expanded,
        ["B", "B/shop"].into_iter().map(str::to_string).collect(),
        "只收 A 组（含 `A/...` 子树键），B 组一行不动"
    );

    let folded = super::rows::toggle_fold_members(&mut expanded, &["A".to_string()]);
    assert!(!folded, "组内无展开项时应执行展开");
    assert_eq!(
        expanded,
        ["A", "B", "B/shop"]
            .into_iter()
            .map(str::to_string)
            .collect(),
        "展开只补成员第一层（A 自身），不连带其子树"
    );
}

/// 面板头折叠按钮的作用目标 = 认领过的分组：未认领 / 分组已被删除时无目标（按钮禁用）。
///
/// 对应「折叠入口搬到工具栏」后的唯一上下文来源；没有它，全局按钮会重新变成
/// 「一键收全部分组」。
#[test]
fn fold_target_follows_the_claimed_group() {
    let mut view = super::NavViewState::default();
    assert!(view.fold_target().is_none(), "从未点过分组头 → 无目标");

    view.active_group = Some("A".to_string());
    assert!(
        view.fold_target().is_none(),
        "认领的分组在 `group_order` 里不存在（如刚被删除）→ 无目标"
    );

    view.group_order
        .insert("A".to_string(), vec!["conn-a".to_string()]);
    assert_eq!(view.fold_target(), Some("A"), "分组存在 → 目标为它");

    // 「未分组」是伪分组：不走 `group_order`，被认领后直接有效。
    view.active_group = Some(super::GROUP_UNGROUPED.to_string());
    assert_eq!(
        view.fold_target(),
        Some(super::GROUP_UNGROUPED),
        "未分组容器被认领后即为有效目标"
    );
}

/// 2026-12-04 用户口径：表 / 视图右键「查看数据」= `select * from <表>`，**不带 LIMIT**。
/// 原 `LIMIT 200` 条目删除后，这条断言钉住"没有第二个入口、也没有行数上限"。
#[test]
fn view_data_sql_has_no_row_limit() {
    for kind in [
        NavNodeKind::Table { row_estimate: None },
        NavNodeKind::Table {
            row_estimate: Some(1_234_567),
        },
        NavNodeKind::View,
    ] {
        let sql = nav_view_data_sql(&kind, Some("public.orders")).expect("表 / 视图应给 SQL");
        assert_eq!(sql, "SELECT * FROM public.orders;", "SQL 口径：{kind:?}");
        assert!(
            !sql.to_uppercase().contains("LIMIT"),
            "不许带 LIMIT（用户要求无限制）：{sql}"
        );
    }
    // 非表 / 视图：不给 SQL（调用方回退空查询壳）。
    for kind in [
        NavNodeKind::Catalog,
        NavNodeKind::Schema,
        NavNodeKind::Sequence,
        NavNodeKind::Column {
            data_type: "int4".into(),
            nullable: true,
            primary: false,
            foreign: false,
        },
    ] {
        assert!(
            nav_view_data_sql(&kind, Some("public.orders")).is_none(),
            "{kind:?} 不应有「查看数据」"
        );
    }
    // 表 / 视图但拿不到限定名：宁可空壳，也不注入指向不明对象的语句。
    assert!(nav_view_data_sql(&NavNodeKind::View, None).is_none());
}

/// 窗口级：**箭头与行名各管一件事**（对齐 DBeaver 的拆热区）。
///
/// - 点名字：只选中，不改展开态（此前单击兼做展开，点箭头和点名字是同一个结果）；
/// - 点箭头：只切展开，不改选中。
///
/// 箭头靠 `stop_propagation` 断掉冒泡（先例 `vendor/gpui-component/src/dock/tab_panel.rs:666`
/// 的标签页 ✕ 关闭按钮），所以既要断言「箭头生效」，也要断言「行本体的选中没跟着变」。
#[gpui_kit::test]
fn the_arrow_toggles_expansion_and_the_row_only_moves_the_selection(
    cx: &mut gpui_kit::TestAppContext,
) {
    let conn = "G_1";
    let (view, cx) = open_nav_view_sized(cx, stub_host::StubNavHost::new(conn), None);
    redraw(cx);

    let row = cx.debug_bounds("nav-row-conn").expect("连接行应被画出");
    cx.simulate_click(row.center(), gpui_kit::Modifiers::default());
    redraw(cx);
    cx.update(|_window, cx| {
        let state = view.read(cx);
        assert_eq!(
            state.nav.borrow().selected_key.as_deref(),
            Some(conn),
            "单击行名要选中它"
        );
        assert!(
            !state.nav.borrow().expanded.contains(conn),
            "单击行名不再兼做展开（展开归左边箭头）"
        );
    });

    // 选中先挪到别处，再点箭头：展开要切过去，而选中不许被顺走。
    let expander = cx.debug_bounds("nav-expander").expect("连接行应有展开箭头");
    cx.update(|_window, cx| {
        view.update(cx, |this, cx| {
            this.set_nav_selected(Some("elsewhere".to_string()), cx);
        });
    });
    cx.simulate_click(expander.center(), gpui_kit::Modifiers::default());
    redraw(cx);
    cx.update(|_window, cx| {
        let state = view.read(cx);
        assert!(
            state.nav.borrow().expanded.contains(conn),
            "点箭头要切展开（否则树还是打不开）"
        );
        assert_eq!(
            state.nav.borrow().selected_key.as_deref(),
            Some("elsewhere"),
            "点箭头不得改选中（否则又退回整行一个热区）"
        );
    });
}

/// 窗口级：行名双击仍然切展开（连接节点的既有约定「双击固定展开 / 折叠」）。
///
/// 单击不再展开之后，双击必须在**第二击**上把展开切一次（且只切一次，不能折回）。
#[gpui_kit::test]
fn double_clicking_a_row_toggles_expansion(cx: &mut gpui_kit::TestAppContext) {
    let conn = "G_1";
    let (view, cx) = open_nav_view_sized(cx, stub_host::StubNavHost::new(conn), None);
    redraw(cx);

    let row = cx.debug_bounds("nav-row-conn").expect("连接行应被画出");
    cx.simulate_click(row.center(), gpui_kit::Modifiers::default());
    cx.simulate_click(row.center(), gpui_kit::Modifiers::default());
    redraw(cx);
    cx.update(|_window, cx| {
        assert!(
            view.read(cx).nav.borrow().expanded.contains(conn),
            "双击行名要切展开（第二击）"
        );
    });
}