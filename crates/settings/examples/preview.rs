//! 设置页（gpui-kit `setting` 骨架）的**独立预览窗口**。
//!
//! 为什么要有它：验证设置页的布局改动（自由文本项竖排、行内控件读屏名、分组卡片
//! 边界……）必须启动整台工作台（解锁 → 工作区 → 打开设置），改一行要过几道门。
//! 这个 example 只做三件事：初始化设置服务 → 造一个不接副作用的最小宿主 → 把
//! `SettingsPage` 作为**真实可拉伸窗口**打开。
//!
//! 与工作台的差异只有宿主桥：缓存管理 / 日志 / 类型简称 / 项目列表 / 资源域三面板
//! 全部留空（点了打日志），因此「项目」「认证档案」「网络链路」「连接环境」四页
//! 显示宿主占位。**行本身完全一致**——同一份登记表、同一个 `skeleton::build`。
//!
//! 数据根隔离：example 属 dev 构建，`paths` 的 test-support 特性把根指向临时目录，
//! 预览里改的值只落在隔离的 settings.json，不碰产品配置。
//!
//! 运行（默认落在「SQL 格式化」页，该页 2 个自由文本项）。target 名带 crate 前缀
//! （`settings-preview`），因为三个 crate 的预览文件同名，cargo 只按 target 名出文件：
//! ```powershell
//! cargo run -p rds-settings --example settings-preview
//! cargo run -p rds-settings --example settings-preview -- editor         # 编辑器页（2 个文本项）
//! cargo run -p rds-settings --example settings-preview -- result_panel   # 结果集页（4 个文本项）
//! cargo run -p rds-settings --example settings-preview -- appearance     # 外观页（看分组卡片）
//! ```

use std::rc::Rc;

use gpui_kit::base::Root;
use gpui_kit::component::TitleBar;
use gpui_kit::*;
use rds_settings::SettingsService;
use rds_settings::settings_page::{SettingsHost, SettingsPage};

fn main() {
    // 与 app 同因：debug 构建下这条渲染链递归较深，Windows 主线程 1 MiB 栈会溢出。
    let stack_mb = std::env::var("RDS_UI_STACK_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|mb| *mb >= 16)
        .unwrap_or(64);
    let handle = std::thread::Builder::new()
        .name("rds-settings-preview".to_string())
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
    // 不会读写产品数据根（预览里改的值只落在隔离的 settings.json）。
    let _ = paths::install_process_temp_dir();
    if let Err(e) = paths::ensure_dirs() {
        eprintln!("[preview] 数据目录创建失败（继续）: {e}");
    }

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            // 设置服务必须初始化：骨架的字段值全部经 `SettingsService` 读 global，
            // 写入唯一入口也是它（`apply_by_key`）。
            SettingsService::init(cx);
            shared::i18n::set_locale(shared::i18n::Locale::Zh);
            gpui_kit::component::set_locale(shared::i18n::Locale::Zh.component_code());

            let section = section_from_args();
            let mut options = TitleBar::window_options();
            if let Some(titlebar) = options.titlebar.as_mut() {
                titlebar.title = Some("RdataStation · 设置（预览）".into());
            }
            // 0.13：`open_window` 返回 `Task<Result<WindowHandle>>`，预览窗不持句柄，
            // detach 即可；失败记日志（原先 `expect` 会 panic）。
            let opened = cx.open_window(options, move |window, cx| {
                // 页面实体：`initial_section` 决定落哪一节（未知 id 落回首页）。
                let view = cx.new(|cx| SettingsPage::new_at(window, preview_host(), section, cx));
                // 材质跟着用户当前的窗口设置走（设置窗同样是应用窗口，不给它单独开后门）。
                SettingsService::apply_window_material(window, cx);
                // 窗口第一层必须是 Root：Input / Dropdown 等组件依赖它的插件层。
                let root = cx.new(|cx| Root::new(view.clone(), window, cx));
                window.defer(cx, move |window, _cx| {
                    eprintln!(
                        "[preview] 设置页已就绪（section={section:?}, viewport={:?}）",
                        window.viewport_size()
                    );
                });
                root
            });
            cx.spawn(async move |_cx| {
                if let Err(err) = opened.await {
                    eprintln!("[preview] 预览窗口创建失败: {err}");
                }
            })
            .detach();
        });
}

/// 命令行第一参数 → 节 id。默认落在「SQL 格式化」（4 个文本项之外，还有两张预览卡）。
fn section_from_args() -> Option<&'static str> {
    match std::env::args().nth(1).as_deref() {
        Some("editor") => Some("editor"),
        Some("result_panel") => Some("result_panel"),
        Some("appearance") => Some("appearance"),
        Some("layout") => Some("layout"),
        Some("sql_analysis") => Some("sql_analysis"),
        Some("projects") => Some("projects"),
        Some("auth") => Some("auth"),
        Some("network") => Some("network"),
        Some("env") => Some("env"),
        _ => Some("sql_format"),
    }
}

/// 宿主桥的最小实现：所有入口只打日志，资源域 / 项目面板留空。
///
/// 设置页的副作用都在 `SettingsHost` 回调里（依赖只向下，设置层不直接依赖
/// engine / 对话框），所以「空实现 + 打日志」就足以把整页画出来。
fn preview_host() -> SettingsHost {
    fn log_open(what: &'static str) -> Rc<dyn Fn(&mut Window, &mut App)> {
        Rc::new(move |_window, _cx| eprintln!("[preview] 宿主未接「{what}」入口"))
    }

    SettingsHost {
        on_open_cache: log_open("缓存管理"),
        on_open_log_dir: log_open("日志目录"),
        on_open_log_view: log_open("日志查看"),
        on_open_type_short_map: log_open("类型简称映射"),
        on_open_settings_json: log_open("settings.json"),
        // 外部消费方重应用（DockSkin 等）：预览没有消费方，只记账。
        on_settings_changed: Rc::new(|_cx| {
            eprintln!("[preview] 设置已变更（预览未装配外部消费方）")
        }),
        // 项目列表 / 当前项目设置块由 `rds-project` 注入；资源域四面板由
        // `rds-connection-dialog` 注入。预览都不接线 → 四页显示宿主占位说明。
        projects_panel: None,
        project_settings_panel: None,
        auth_panel: None,
        network_panel: None,
        env_panel: None,
        vault_panel: None,
    }
}
