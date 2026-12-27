//! 数据库类型 × 驱动实现的两层选择测试（M3 C10）。
//!
//! 覆盖「左侧选类型 / 右侧选驱动实现（短名去噪）」链路：
//! - 侧栏选类型 → 驱动下拉选项切到该类型启用驱动并默认选中第一个，值为「实现短名 · 归属」
//!   （如 `sqlx · 内置`：标签带归属是为了同族多实现时分得清插件版与内核自带版，见
//!   `connection_dialog/helpers/mod.rs::driver_menu_label`）；
//! - 编辑回读 / 草稿恢复：按驱动 id 在当前类型下定位，选中短名（跨类型同名短名不歧义）；
//! - 表单快照携带 `type_id` / `driver_id`（条目类型徽标与恢复精确定位）。
//!
//! 注意：不使用 `use gpui_kit::*` / `use super::*` 通配导入（会把 gpui 的 `test`
//! 宏带入作用域，与 `#[gpui_kit::test]` 冲突）。

use std::cell::RefCell;
use std::rc::Rc;

use engine::persistence::driver_store::{DataSourceType, Driver};
use gpui_kit::component::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    App, AppContext as _, Context, ElementId, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled as _, TestAppContext, VisualTestContext, Window, div,
};

use rds_workbench::components::connection_dialog::ConnectionDialogState;
use rds_workbench::panels::{EditorPanel, Shared};

/// 元素是否**真可见**（在 kit 观测里 + 没被裁掉 / 隐藏 / 透明）。
///
/// 比 `debug_bounds(..).is_some()` 强：后者只回答“进了元素树”，隐藏元素也会被登记。
/// 把分组「揭示」动效推进到稳定帧（首帧 ≠ 稳定帧）。
///
/// 大纲分组正文带组件内 spring 揭示（`outline_section`）：只 `draw` 一帧时正文高度仍被
/// 夹在起始值，里面的行虽然挂载了却「不可见」，`visible()` 会全部判 false。
/// 与 `connection_render_matrix.rs::settle_reveal` 同款：推时钟 + `refresh` + 出帧。
fn settle_reveal(cx: &mut VisualTestContext) {
    for _ in 0..60 {
        cx.update(|window, cx| {
            cx.background_executor()
                .advance_clock(std::time::Duration::from_millis(16));
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }
}

fn visible(cx: &mut VisualTestContext, id: &str) -> bool {
    cx.update(|window, _| {
        window
            .try_find(ElementId::Name(SharedString::from(id.to_string())))
            .is_some_and(|s| s.visible())
    })
}

/// 简化宿主：与 `WorkbenchView` 同构（挂对话框层 + 注入宿主重绘桥）。
struct Harness {
    _shared: Shared,
    editor: Entity<EditorPanel>,
}

impl Harness {
    fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shared = Shared::new();
        // 面板构造会读设置 global（`SettingsService::*`）：注入默认值，不读用户磁盘配置。
        if !cx.has_global::<settings::model::Settings>() {
            cx.set_global(settings::model::Settings::default());
        }
        let editor = cx.new(|cx| EditorPanel::new(shared.clone(), cx));
        let weak = cx.entity().downgrade();
        let bridge: Rc<dyn Fn(&mut App)> = Rc::new(move |cx: &mut App| {
            let _ = weak.update(cx, |_, cx| cx.notify());
        });
        *shared.host_redraw.borrow_mut() = Some(bridge);
        Self {
            _shared: shared,
            editor,
        }
    }
}

impl Render for Harness {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.editor.clone())
    }
}

fn open_harness(cx: &mut TestAppContext) -> (Entity<Harness>, &mut VisualTestContext) {
    let slot: Rc<RefCell<Option<Entity<Harness>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let harness = cx.new(|cx| Harness::new(window, cx));
        *slot_in.borrow_mut() = Some(harness.clone());
        Root::new(harness, window, cx)
    });
    let harness = slot.borrow().clone().expect("harness 已创建");
    (harness, cx)
}

fn driver(id: &str, type_id: &str, name: &str, enabled: bool) -> Driver {
    Driver {
        id: id.into(),
        type_id: type_id.into(),
        name: name.into(),
        driver_kind: "native".into(),
        is_file: matches!(type_id, "sqlite" | "duckdb"),
        default_port: None,
        url_template: None,
        download_url: None,
        download_checksum: None,
        version: None,
        config_schema: String::new(),
        supported_auth_types: None,
        capabilities: None,
        driver_properties: None,
        enabled,
        plugin_code: None,
    }
}

fn driver_with_auth(
    id: &str,
    type_id: &str,
    name: &str,
    supported_auth_types: Option<&str>,
) -> Driver {
    Driver {
        supported_auth_types: supported_auth_types.map(|s| s.to_string()),
        ..driver(id, type_id, name, true)
    }
}

fn ds_type(id: &str, name: &str, icon: &str) -> DataSourceType {
    DataSourceType {
        id: id.into(),
        name: name.into(),
        category: "relational".into(),
        icon: Some(icon.into()),
        enabled: true,
        created_at: String::new(),
    }
}

/// 预置类型 + 驱动目录（不依赖全局库）。
fn seed_catalog(dialog: &ConnectionDialogState<Harness>) {
    *dialog.types.borrow_mut() = vec![
        ds_type("mysql", "MySQL", "🐬"),
        ds_type("postgresql", "PostgreSQL", "🐘"),
    ];
    *dialog.drivers.borrow_mut() = vec![
        driver("mysql", "mysql", "MySQL (sqlx)", true),
        driver("mysql_native", "mysql", "MySQL (Official)", true),
        driver("mysql_legacy", "mysql", "MySQL (Legacy)", false),
        driver("postgres", "postgresql", "PostgreSQL (sqlx)", true),
    ];
}

#[gpui_kit::test]
fn selecting_type_scopes_driver_options_to_short_names(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    let dialog = cx.update(|window, cx| {
        let dialog = Rc::new(ConnectionDialogState::<Harness>::new(window, cx));
        seed_catalog(&dialog);
        dialog
    });

    // 初始：未选类型 → 驱动下拉无选中值。
    assert!(cx.update(|_, cx| dialog.driver.read(cx).selected_value().is_none()));

    // 侧栏选 MySQL：默认选中该类型第一个启用驱动，值为「短名 · 归属」标签（去噪）。
    cx.update(|window, cx| dialog.select_type("mysql", window, cx));
    let sel = cx.update(|_, cx| {
        dialog
            .driver
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default()
            .to_string()
    });
    assert_eq!(
        sel, "sqlx · 内置",
        "驱动下拉显示「实现短名 · 归属」，而不是 MySQL (sqlx)"
    );
    assert_eq!(
        cx.update(|_, _cx| dialog.selected_type.borrow().clone()),
        "mysql"
    );

    // 实体状态未变更时，下拉选中值可被 set_driver_by_value 覆盖（编辑回读路径）。
    cx.update(|window, cx| {
        let hit = dialog.set_driver_by_value("mysql", "mysql_native", window, cx);
        assert_eq!(hit.map(|d| d.id), Some("mysql_native".to_string()));
    });
    let sel = cx.update(|_, cx| {
        dialog
            .driver
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default()
            .to_string()
    });
    assert_eq!(
        sel, "Official · 内置",
        "按驱动 id 定位后应显示对应实现的标签"
    );

    // 跨类型同名短名（sqlx）不歧义：类型作用域优先。
    cx.update(|window, cx| {
        let hit = dialog.set_driver_by_value("postgresql", "postgres", window, cx);
        assert_eq!(hit.map(|d| d.id), Some("postgres".to_string()));
    });
    assert_eq!(
        cx.update(|_, _cx| dialog.selected_type.borrow().clone()),
        "postgresql"
    );
    let sel = cx.update(|_, cx| {
        dialog
            .driver
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default()
            .to_string()
    });
    assert_eq!(sel, "sqlx · 内置");

    cx.update(|_, cx| harness.update(cx, |_, cx| cx.notify()));
}

#[gpui_kit::test]
fn type_without_enabled_driver_is_refused(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    let dialog = cx.update(|window, cx| {
        let dialog = Rc::new(ConnectionDialogState::<Harness>::new(window, cx));
        // 目录里有 Oracle 类型，但无对应驱动（与种子目录一致：只内置 4 个驱动）。
        *dialog.types.borrow_mut() = vec![
            ds_type("mysql", "MySQL", "🐬"),
            ds_type("oracle", "Oracle", "🔴"),
        ];
        *dialog.drivers.borrow_mut() = vec![
            driver("mysql", "mysql", "MySQL (sqlx)", true),
            // 同类型下仅有的驱动被禁用 → 同样视为“无可用驱动”。
            driver("oracle_legacy", "oracle", "Oracle (Legacy)", false),
        ];
        dialog
    });

    // 选无可用驱动的类型：拒绝切换（选中仍为空）+ 结果行给出原因。
    cx.update(|window, cx| dialog.select_type("oracle", window, cx));
    assert_eq!(
        cx.update(|_, _cx| dialog.selected_type.borrow().clone()),
        "",
        "无可用驱动的类型不应被选中"
    );
    assert!(
        cx.update(|_, cx| dialog.driver.read(cx).selected_value().is_none()),
        "拒绝选中后驱动下拉仍为空"
    );
    let msg = cx
        .update(|_, _cx| dialog.result_summary())
        .unwrap_or_default();
    assert!(msg.contains("暂无可用驱动"), "应给出原因：{msg}");
    assert_eq!(
        cx.update(|_, _cx| dialog.result_level()),
        Some(rds_workbench::components::connection_dialog::ResultLevel::Error),
        "提示应为失败级（#28 分级）"
    );

    // 有可用驱动的类型仍可正常选中。
    cx.update(|window, cx| dialog.select_type("mysql", window, cx));
    assert_eq!(
        cx.update(|_, _cx| dialog.selected_type.borrow().clone()),
        "mysql"
    );

    cx.update(|_, cx| harness.update(cx, |_, cx| cx.notify()));
}

#[gpui_kit::test]
fn auth_method_follows_driver_declaration(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    let dialog = cx.update(|window, cx| {
        let dialog = Rc::new(ConnectionDialogState::<Harness>::new(window, cx));
        *dialog.types.borrow_mut() = vec![ds_type("mysql", "MySQL", "🐬")];
        // 两个驱动声明不同的认证方法：sqlx 只有 password；Official 额外声明 ssl。
        *dialog.drivers.borrow_mut() = vec![
            driver_with_auth("mysql", "mysql", "MySQL (sqlx)", Some(r#"["password"]"#)),
            driver_with_auth(
                "mysql_native",
                "mysql",
                "MySQL (Official)",
                Some(r#"["password","ssl"]"#),
            ),
        ];
        dialog
    });

    // 选类型 → 默认驱动 sqlx → 认证方法默认选中声明的第一个。
    cx.update(|window, cx| dialog.select_type("mysql", window, cx));
    let method = cx.update(|_, cx| {
        dialog
            .auth_method
            .read(cx)
            .selected_value()
            .cloned()
            .map(|v| v.to_string())
            .unwrap_or_default()
    });
    assert_eq!(method, "password", "应默认选中驱动声明的第一个方法");

    // 换驱动 → 选项与方法随驱动声明重建（Official 声明含 ssl，保持已选的 password）。
    cx.update(|window, cx| {
        dialog.set_driver_by_value("mysql", "mysql_native", window, cx);
    });
    let method = cx.update(|_, cx| {
        dialog
            .auth_method
            .read(cx)
            .selected_value()
            .cloned()
            .map(|v| v.to_string())
            .unwrap_or_default()
    });
    assert_eq!(method, "password", "已选方法仍在选项内时应保留");

    // 草稿快照应携带认证方法（切条目 / 重启后不丢）。
    cx.update(|window, cx| {
        dialog
            .name
            .update(cx, |s, cx| s.set_value("认证方法", window, cx));
        dialog
            .url
            .update(cx, |s, cx| s.set_value("mysql://h:3306/d", window, cx));
    });
    cx.update(|window, cx| dialog.staging_add(window, cx));
    let draft = cx.update(|_, _cx| dialog.drafts.borrow()[0].clone());
    assert_eq!(draft.auth_method, "password", "快照应带认证方法");

    cx.update(|_, cx| harness.update(cx, |_, cx| cx.notify()));
}

#[gpui_kit::test]
fn driver_property_defaults_follow_the_declaration_and_keep_user_edits(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    // 走生产入口打开对话框：属性默认值同步写在 render builder 里，不打开就不会执行。
    let editor = cx.update(|_, cx| harness.read(cx).editor.clone());
    cx.update(|window, cx| {
        editor.update(cx, |e, cx| e.request_new_connection(window, cx));
    });
    let dialog = cx.update(|_, cx| editor.read(cx).dialog_state().expect("对话框状态已创建"));
    cx.update(|_, _cx| {
        *dialog.types.borrow_mut() = vec![ds_type("mysql", "MySQL", "🐬")];
        // sqlx 实现不声明属性（默认已是 utf8mb4 / statement cache 100）；
        // Official 声明了 `max_allowed_packet`（mysql_async 真认的键）。
        let sqlx = driver("mysql", "mysql", "MySQL (sqlx)", true);
        let mut official = driver("mysql_native", "mysql", "MySQL (Official)", true);
        official.driver_properties = Some(r#"{"max_allowed_packet":"67108864"}"#.to_string());
        *dialog.drivers.borrow_mut() = vec![sqlx, official];
    });

    // 默认驱动（sqlx）：属性页为空——**不能**是 UI 自己编的键（§15）。
    // 曾经的初值是 `ssl_mode=prefer` + `connect_timeout=10`，两个键对 mysql_async 都是
    // 未知参数（连接直接报错），对 sqlx 则静默无效。
    cx.update(|window, cx| dialog.select_type("mysql", window, cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let props = cx.update(|_, _cx| dialog.props.borrow().clone());
    assert!(props.is_empty(), "未声明属性的驱动应留空：{props:?}");

    // 换到 Official：按驱动声明重填。
    cx.update(|window, cx| {
        dialog.set_driver_by_value("mysql", "mysql_native", window, cx);
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let props = cx.update(|_, _cx| dialog.props.borrow().clone());
    assert_eq!(
        props,
        vec![("max_allowed_packet".to_string(), "67108864".to_string())],
        "属性页默认值应取驱动声明"
    );

    // 用户手改过 → 换驱动也**不覆盖**（不静默丢用户的输入）。
    cx.update(|_, _cx| {
        dialog
            .props
            .borrow_mut()
            .push(("custom_key".to_string(), "1".to_string()));
    });
    cx.update(|window, cx| {
        dialog.set_driver_by_value("mysql", "mysql", window, cx);
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let props = cx.update(|_, _cx| dialog.props.borrow().clone());
    assert!(
        props.iter().any(|(k, _)| k == "custom_key"),
        "手改过的属性不得被重置掉：{props:?}"
    );

    cx.update(|_, cx| harness.update(cx, |_, cx| cx.notify()));
}

#[gpui_kit::test]
fn property_rows_show_whether_the_key_will_be_delivered(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    let editor = cx.update(|_, cx| harness.read(cx).editor.clone());
    cx.update(|window, cx| {
        editor.update(cx, |e, cx| e.request_new_connection(window, cx));
    });
    let dialog = cx.update(|_, cx| editor.read(cx).dialog_state().expect("对话框状态已创建"));
    cx.update(|_, _cx| {
        *dialog.types.borrow_mut() = vec![ds_type("mysql", "MySQL", "🐬")];
        *dialog.drivers.borrow_mut() =
            vec![driver("mysql_native", "mysql", "MySQL (Official)", true)];
        // 三个典型命运：会报错（对话框旧初值同形）/ 直通 / 会报错（旧初值同形）
        *dialog.props.borrow_mut() = vec![
            ("ssl_mode".to_string(), "prefer".to_string()),
            ("max_allowed_packet".to_string(), "67108864".to_string()),
            ("connect_timeout".to_string(), "10".to_string()),
        ];
    });
    cx.update(|window, cx| dialog.select_type("mysql", window, cx));
    // 切到「驱动属性」所在页（0 常规 / 1 网络 / 2 能力 / 3 属性 / 4 高级；2、3 已并入 4）。
    dialog.active_tab.set(3);
    // 只出一帧会停在揭示动效的起始高度：属性行虽已挂载但被夹成不可见。
    settle_reveal(cx);

    // 未知参数会报错的键：必须有可见提示（否则只能等连接失败）。
    // 快照按 `.id()` + `.test_support()` 取（kit 观测）；比 `debug_bounds` 多看一层“真可见”。
    assert!(
        visible(cx, "conn-prop-note-ssl_mode"),
        "会报错的键应有去向提示"
    );
    assert!(visible(cx, "conn-prop-note-connect_timeout"));
    // 直通的键不给提示（不啰嗝）
    assert!(
        !visible(cx, "conn-prop-note-max_allowed_packet"),
        "会下发的键不必提示"
    );

    cx.update(|_, cx| harness.update(cx, |_, cx| cx.notify()));
}

#[gpui_kit::test]
fn connection_fields_and_uri_stay_in_sync(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    // 走生产入口打开对话框：双向同步写在 render builder 里，不打开就不会执行。
    let editor = cx.update(|_, cx| harness.read(cx).editor.clone());
    cx.update(|window, cx| {
        editor.update(cx, |e, cx| e.request_new_connection(window, cx));
    });
    let dialog = cx.update(|_, cx| editor.read(cx).dialog_state().expect("对话框状态已创建"));
    cx.update(|_, _cx| {
        *dialog.types.borrow_mut() = vec![ds_type("mysql", "MySQL", "🐬")];
        let mut mysql = driver("mysql", "mysql", "MySQL (sqlx)", true);
        mysql.default_port = Some(3306);
        *dialog.drivers.borrow_mut() = vec![mysql];
    });
    cx.update(|window, cx| dialog.select_type("mysql", window, cx));

    // 方向 A（URI → 字段）：从 URI 解析出主机 / 端口 / 数据库。
    cx.update(|window, cx| {
        dialog.url.update(cx, |s, cx| {
            s.set_value("mysql://root:pw@h:3306/old", window, cx)
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let (host, port, db) = cx.update(|_, cx| {
        (
            dialog.host_input.read(cx).value().to_string(),
            dialog.port_input.read(cx).value().to_string(),
            dialog.db_input.read(cx).value().to_string(),
        )
    });
    assert_eq!(host, "h");
    assert_eq!(port, "3306");
    assert_eq!(db, "old");

    // 方向 B（字段 → URI）：改字段回写 URI（凭据保留），因此“连接设置”可直接输入。
    cx.update(|window, cx| {
        dialog
            .host_input
            .update(cx, |s, cx| s.set_value("127.0.0.1", window, cx));
        dialog
            .db_input
            .update(cx, |s, cx| s.set_value("newdb", window, cx));
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let url = cx.update(|_, cx| dialog.url.read(cx).value().to_string());
    assert_eq!(url, "mysql://root:pw@127.0.0.1:3306/newdb");

    // 幂等：再画一帧不得反复改动（两个方向已一致）。
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let url_again = cx.update(|_, cx| dialog.url.read(cx).value().to_string());
    assert_eq!(url_again, url);

    cx.update(|_, cx| harness.update(cx, |_, cx| cx.notify()));
}

#[gpui_kit::test]
fn file_type_general_tab_renders_and_switches_back(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    let dialog = cx.update(|window, cx| {
        let dialog = Rc::new(ConnectionDialogState::<Harness>::new(window, cx));
        *dialog.types.borrow_mut() = vec![
            ds_type("sqlite", "SQLite", "🪶"),
            ds_type("mysql", "MySQL", "🐬"),
        ];
        *dialog.drivers.borrow_mut() = vec![
            driver("sqlite", "sqlite", "SQLite (rusqlite)", true),
            driver("mysql", "mysql", "MySQL (sqlx)", true),
        ];
        dialog
    });

    // 选文件型：默认驱动 rusqlite；常规 Tab 走文件型分支（地址 + 打开/新建，无认证/SSL 卡片）。
    cx.update(|window, cx| dialog.select_type("sqlite", window, cx));
    let sel = cx.update(|_, cx| {
        dialog
            .driver
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default()
            .to_string()
    });
    assert_eq!(sel, "rusqlite · 内置");
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 切回网络型：占位、卡片与 Tab 条随之重建（渲染不得 panic，且回归到 URI 行）。
    cx.update(|window, cx| dialog.select_type("mysql", window, cx));
    let sel = cx.update(|_, cx| {
        dialog
            .driver
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default()
            .to_string()
    });
    assert_eq!(sel, "sqlx · 内置");
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 单列分组大纲：折叠态默认展开；切换折叠后重渲染（含文件型 / 网络型两种分组集合）。
    assert!(!cx.update(|_, _cx| dialog.section_collapsed("conn")));
    cx.update(|_, _cx| dialog.toggle_section("conn"));
    assert!(cx.update(|_, _cx| dialog.section_collapsed("conn")));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|_, _cx| dialog.toggle_section("conn"));
    assert!(!cx.update(|_, _cx| dialog.section_collapsed("conn")));

    cx.update(|_, cx| harness.update(cx, |_, cx| cx.notify()));
}

#[gpui_kit::test]
fn draft_snapshot_carries_type_and_driver_id(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    let dialog = cx.update(|window, cx| {
        let dialog = Rc::new(ConnectionDialogState::<Harness>::new(window, cx));
        seed_catalog(&dialog);
        dialog
    });

    // 选类型（自动选中 sqlx）→ 表单快照应带 type_id + driver_id。
    cx.update(|window, cx| dialog.select_type("mysql", window, cx));
    cx.update(|window, cx| {
        dialog
            .name
            .update(cx, |s, cx| s.set_value("快照连接", window, cx));
    });
    cx.update(|window, cx| dialog.staging_add(window, cx));

    let first = cx.update(|_, _cx| dialog.drafts.borrow()[0].clone());
    assert_eq!(first.name, "快照连接");
    assert_eq!(first.type_id, "mysql");
    assert_eq!(first.driver_id, "mysql");
    assert_eq!(first.driver_name, "sqlx · 内置");

    // 切到另一类型 + 驱动：新条目快照独立记录。
    cx.update(|window, cx| dialog.select_type("postgresql", window, cx));
    cx.update(|window, cx| dialog.staging_add(window, cx));
    let second = cx.update(|_, _cx| dialog.drafts.borrow()[1].clone());
    assert_eq!(second.type_id, "postgresql");
    assert_eq!(second.driver_id, "postgres");

    cx.update(|_, cx| harness.update(cx, |_, cx| cx.notify()));
}

/// 地址占位：随驱动推导，且只在真正变化时写入（避免每帧 `set_placeholder` 触发多余重绘）。
///
/// 回归点：`InputState::set_placeholder` 是无条件赋值 + `notify`（gpui-base
/// `input/base/state.rs`），所以 render 侧必须有 `url_placeholder_for` 守卫。
#[gpui_kit::test]
fn address_placeholder_is_cached_and_follows_driver(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    // 走生产入口：占位写入在 render builder 里，不打开对话框不会执行。
    let editor = cx.update(|_, cx| harness.read(cx).editor.clone());
    cx.update(|window, cx| {
        editor.update(cx, |e, cx| e.request_new_connection(window, cx));
    });
    let dialog = cx.update(|_, cx| editor.read(cx).dialog_state().expect("对话框状态已创建"));
    cx.update(|_, _cx| {
        *dialog.types.borrow_mut() = vec![
            ds_type("mysql", "MySQL", "🐬"),
            ds_type("sqlite", "SQLite", "🪶"),
        ];
        *dialog.drivers.borrow_mut() = vec![
            driver("mysql", "mysql", "MySQL (sqlx)", true),
            driver("sqlite", "sqlite", "SQLite (rusqlite)", true),
        ];
    });

    // 网络型：占位按驱动推导，缓存值与输入框实际占位一致。
    cx.update(|window, cx| dialog.select_type("mysql", window, cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let ph_network = cx.update(|_, _cx| dialog.url_placeholder_for.borrow().clone());
    assert!(
        ph_network.contains("主机"),
        "网络型占位应含示例地址：{ph_network}"
    );
    let input_ph = cx.update(|_, cx| dialog.url.read(cx).presentation().placeholder().to_string());
    assert_eq!(input_ph, ph_network, "缓存值应与输入框占位一致");

    // 再画一帧：占位未变 → 缓存不变（守卫拦下重复写入）。
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let ph_again = cx.update(|_, _cx| dialog.url_placeholder_for.borrow().clone());
    assert_eq!(ph_again, ph_network, "占位未变化时不应重写");

    // 切文件型：占位随驱动变化（缓存同步更新，输入框跟进）。
    cx.update(|window, cx| dialog.select_type("sqlite", window, cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let ph_file = cx.update(|_, _cx| dialog.url_placeholder_for.borrow().clone());
    assert_ne!(ph_file, ph_network, "文件型占位应与网络型不同");
    let input_ph = cx.update(|_, cx| dialog.url.read(cx).presentation().placeholder().to_string());
    assert_eq!(input_ph, ph_file, "切驱动后输入框占位应同步");
}
