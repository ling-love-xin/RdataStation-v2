//! 连接对话框（新增数据源面板）的**独立预览窗口**。
//!
//! 为什么要有它：这块面板是按原型实现出来的（左侧类型树 / 暂存列表、两列行、分段作用域、
//! 引用选择、测试与保存），但要看它必须启动整台工作台（解锁 → 设置 → 工作区 → 打开面板），
//! 改一行要过四道门才能看见。这个 example 只做三件事：初始化全局库 → 造一个宿主 → 把面板
//! 作为**真实可拉伸窗口**打开。
//!
//! 形态：窗口根视图**就是面板本体**（`ConnectionDialogState::render_panel`），不再在某个
//! 主视图上叠一层 dialog 遮罩。工作台里仍然走 `open()` 的 dialog 路径——两者共用
//! `panel_ui()` 那份实现，所以布局 / 交互 / 测试 id 完全一致。
//!
//! 运行：
//! ```powershell
//! cargo run -p rds-connection-dialog --example preview
//! ```

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use rds_connection_dialog::components::connection_dialog::ManagerKind;
use rds_connection_dialog::host::ConnectionDialogHost;
use rds_connection_dialog::ConnectionDialogState;
use gpui_kit::base::StyledExt;
use gpui_kit::component::{ActiveTheme as _, Root, TitleBar};
use gpui_kit::*;
use project::ui::OpenProject;
use workbench_shell::model::ConnectionItem;

/// 宿主能力的最小实现：面板要的是「重绘 + 当前项目 + 两个项目入口 + 保存后副作用」。
///
/// 预览里模拟一个已打开的项目（真机新增连接只在已打开项目里发起，项目栏默认就是它），
/// 用来核对「项目下拉默认有值 + 显示项目名」这一行为。
struct PreviewShared {
    /// 宿主实体（建完之后回填；`dialog_redraw` 要靠它触发重绘）。
    host: RefCell<Option<Entity<PreviewHost>>>,
    /// 面板保存成功后交回来的连接条目（预览里只记账 + 打日志）。
    saved: RefCell<Vec<ConnectionItem>>,
}

impl PreviewShared {
    fn new() -> Self {
        Self {
            host: RefCell::new(None),
            saved: RefCell::new(Vec::new()),
        }
    }
}

impl ConnectionDialogHost for PreviewShared {
    fn dialog_redraw(&self, cx: &mut App) {
        if let Some(host) = self.host.borrow().clone() {
            let _ = host.update(cx, |_, cx| cx.notify());
        }
    }

    fn current_project(&self) -> Option<OpenProject> {
        Some(OpenProject::new(
            PathBuf::from(r"D:\RdataStation\RDS\RdataStation-v2"),
            "RdataStation-v2",
        ))
    }

    fn request_new_project(&self, _cx: &mut App) {
        eprintln!("[preview] 宿主未接「新增项目」入口");
    }

    fn request_open_project(&self, _cx: &mut App) {
        eprintln!("[preview] 宿主未接「打开现有目录」入口");
    }

    fn show_plugin_manager(&self, _window: &mut Window, _cx: &mut App) -> bool {
        eprintln!("[preview] 宿主未接「插件管理」页");
        false
    }

    fn show_config_center(&self, kind: ManagerKind, _window: &mut Window, _cx: &mut App) -> bool {
        // 配置中心页由工作台宿主提供；预览里回落旧的内层对话框（面板自己的行为）。
        eprintln!("[preview] 宿主未接「配置中心」页（{kind:?}）");
        false
    }

    fn apply_saved_connections(&self, items: Vec<ConnectionItem>, notice: String, cx: &mut App) {
        eprintln!("[preview] 保存成功 {} 条：{notice}", items.len());
        for item in &items {
            eprintln!("[preview]   · {} ({})", item.name, item.id);
        }
        self.saved.borrow_mut().extend(items);
        self.dialog_redraw(cx);
    }
}

/// 窗口宿主视图：**根视图就是面板本体**（可拉伸、无遮罩、关窗即退出）。
struct PreviewHost {
    state: Rc<ConnectionDialogState<PreviewHost>>,
    shared: Rc<PreviewShared>,
    /// 认证档案「凭据引用器」确认订阅（宿主只持有句柄，释放即取消）。
    _auth_ref_sub: Option<Subscription>,
    /// 网络档案「引用器」确认订阅（同上，另一路数据源）。
    _network_ref_sub: Option<Subscription>,
}

impl Render for PreviewHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let shared: Rc<dyn ConnectionDialogHost> = self.shared.clone();
        // `TitleBar::window_options()` 把系统标题栏换成透明的（客户区自绘），
        // 所以这里必须真的画一个 `TitleBar`：窗口拖拽 / 双击最大化 / 右侧最小化·关闭
        // 全由它负责。不画的话窗口就"没有标题栏"、也没法用系统按钮关。
        div()
            .size_full()
            .v_flex()
            .bg(theme.colors.background)
            .child(
                TitleBar::new().child(
                    div()
                        .flex_1()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.colors.foreground)
                        .child("新增数据源（预览）"),
                ),
            )
            .child(self.state.render_panel(cx.entity(), shared, window, cx))
    }
}

fn main() {
    // 与 app 同因：debug 构建下这条渲染链递归较深，Windows 主线程 1 MiB 栈会溢出。
    let stack_mb = std::env::var("RDS_UI_STACK_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|mb| *mb >= 16)
        .unwrap_or(64);
    let handle = std::thread::Builder::new()
        .name("rds-conn-preview".to_string())
        .stack_size(stack_mb * 1024 * 1024)
        .spawn(run_preview)
        .expect("failed to spawn preview main thread");
    if let Err(e) = handle.join() {
        eprintln!("[preview] 主线程异常退出: {e:?}");
        std::process::exit(1);
    }
}

fn run_preview() {
    // 数据根：example 属 dev 构建，`paths` 的 test-support 特性把根隔离到临时目录，
    // 不会读写产品数据根（预览里新建的连接只落在隔离库里）。
    let _ = paths::install_process_temp_dir();
    if let Err(e) = paths::ensure_dirs() {
        eprintln!("[preview] 数据目录创建失败（继续）: {e}");
    }

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            // 全局系统库（global.db）：面板的类型树 / 驱动目录 / 认证·网络·环境引用都读它。
            init_global_system();

            gpui_kit::init(cx);
            shared::i18n::set_locale(shared::i18n::Locale::Zh);
            gpui_kit::component::set_locale(shared::i18n::Locale::Zh.component_code());

            let mut options = TitleBar::window_options();
            if let Some(titlebar) = options.titlebar.as_mut() {
                titlebar.title = Some("RdataStation · 新增数据源（预览）".into());
            }
            cx.open_window(options, |window, cx| {
                // 面板状态：泛型宿主用 `PreviewHost`（只有类型约束，不需要宿主已存在）。
                let state = Rc::new(ConnectionDialogState::<PreviewHost>::new(window, cx));
                let shared = Rc::new(PreviewShared::new());
                let host = cx.new(|_cx| PreviewHost {
                    state: Rc::clone(&state),
                    shared: Rc::clone(&shared),
                    _auth_ref_sub: None,
                    _network_ref_sub: None,
                });
                *shared.host.borrow_mut() = Some(host.clone());

                // 引用器确认订阅：工作台由面板入口建立，预览没有面板入口，改在宿主上下文里建
                // （句柄必须由宿主持有，掉出作用域即取消）。
                let shared_dyn: Rc<dyn ConnectionDialogHost> = shared.clone();
                let sub = host.update(cx, |_host, cx| {
                    state.subscribe_auth_ref_confirm(&shared_dyn, window, cx)
                });
                host.update(cx, |host, _cx| host._auth_ref_sub = Some(sub));
                // 网络档案引用器同理（同一套宿主持有约定）。
                let sub = host.update(cx, |_host, cx| {
                    state.subscribe_network_ref_confirm(&shared_dyn, window, cx)
                });
                host.update(cx, |host, _cx| host._network_ref_sub = Some(sub));

                // 窗口第一层必须是 Root：Input / Dropdown 等组件依赖它的插件层。
                let root = cx.new(|cx| Root::new(host.clone(), window, cx));

                // 面板本体在宿主 `render` 里画出来（`render_panel`），所以窗口一出来就是面板，
                // 没有 dialog 叠层、也没有「关掉面板剩一块白板」的空隙。
                window.defer(cx, move |window, _cx| {
                    eprintln!(
                        "[preview] 面板已就绪（viewport={:?}）",
                        window.viewport_size()
                    );
                });
                root
            })
            .expect("预览窗口创建失败");
        });
}

/// 全局系统库初始化（与 app 的 `init_global_system` 同一入口，去掉日志接线）。
fn init_global_system() {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    let runtime = RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("rds-global-db")
            .build()
            .expect("failed to build global-db runtime")
    });
    match runtime.block_on(engine::migration::initialize_global_system()) {
        Ok(()) => eprintln!("[preview] 全局系统库就绪：{}", paths::home().display()),
        Err(e) => eprintln!("[preview] 全局系统库初始化失败: {e}"),
    }
}
