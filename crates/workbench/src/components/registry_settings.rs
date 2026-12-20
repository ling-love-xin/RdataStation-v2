//! 「数据源设置」窗口：两张登记表 + 一张秘密表的增删改查，四个 tab —— 源 / 文件 / 云 / 秘密。
//!
//! 口径（2026-12-21 用户拍板）：
//!
//! - 面板工具栏的 `⚙` 就开这个**真实窗口**（不是 Dialog）：设置要能一边看登记表一边改，
//!   而且窗口有 OS 标题、能进任务栏 / Alt+Tab（每个真实窗口都必须有名字）；
//! - 内容就是 `registry_page` 那一页四 tab：**源** = `analysis_attach_sources` 逐行，
//!   **文件** = `analysis_file_sources` 逐行，**秘密** = `analysis_credentials` 逐行；
//! - **云** 没有表（云凭据按 scope 在会话里自动命中、不被任何源引用），只放一句"等待后期实现"；
//! - 源层 / 文件层段头的「管理」图标都跳到这里，带上是哪个 tab。
//!
//! 与「加源」窗口（向导 + 登记页）的区别：这里只做登记行 CRUD，没有向导入口。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Root, TitleBar};
use gpui_kit::*;
use shared::i18n::tr;

use super::add_source::{registry_host, registry_view, RegTab, RegistryModel};
use crate::panels::Shared;

const WINDOW_WIDTH: f32 = 1080.0;
const WINDOW_HEIGHT: f32 = 720.0;

/// 打开「数据源设置」。`tab` = 落到哪一页（源层跳源、文件层跳文件）。
pub fn open_registry_settings(shared: Shared, tab: RegTab, _window: &mut Window, cx: &mut App) {
    let mut options = TitleBar::window_options();
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some(SharedString::from(tr("数据源设置").to_string()));
    }
    options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
        None,
        size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
        cx,
    )));

    let origin = shared.clone();
    let open = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| RegistrySettingsWindow::new(origin.clone(), tab, window, cx));
        settings::SettingsService::apply_window_material(window, cx);
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |_cx| {
        if let Err(err) = open.await {
            eprintln!("[registry-settings] 打开数据源设置失败: {err}");
        }
    })
    .detach();
}

pub struct RegistrySettingsWindow {
    origin: Shared,
    shared: Shared,
    registry: Rc<RefCell<RegistryModel>>,
}

impl RegistrySettingsWindow {
    fn new(
        origin: Shared,
        tab: RegTab,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let registry = Rc::new(RefCell::new(RegistryModel::new()));
        registry.borrow_mut().set_tab(tab);
        registry_host::load(&origin, &registry);

        let mut shared = origin.clone();
        let weak = cx.entity().downgrade();
        let host = origin.clone();
        // 本窗口的「宿主重绘」= 自己刷 + 主窗口也刷一次：
        // 源表单 / 凭据表单写库后只叫一次 `notify_host`，两边都得变
        shared.host_redraw = Rc::new(RefCell::new(Some(Rc::new(move |cx: &mut App| {
            let _ = weak.update(cx, |_, cx| cx.notify());
            host.notify_host(cx);
        }))));

        Self {
            origin,
            shared,
            registry,
        }
    }

    fn reload(&self) {
        registry_host::load(&self.origin, &self.registry);
    }
}

impl Render for RegistrySettingsWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        // 每次画之前重读一次库：别的窗口（源表单 / 凭据表单）可能刚写过
        self.reload();
        let model = self.registry.borrow().clone();
        let actions = registry_host::actions(self.shared.clone(), self.registry.clone());

        div()
            .size_full()
            .v_flex()
            .bg(theme.colors.background)
            .text_color(theme.colors.foreground)
            .child(TitleBar::new().child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .child(tr("数据源设置"))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("源 / 文件 / 云 / 秘密：登记行的增删改查")),
                    ),
            ))
            .child(
                div()
                    .id("registry-settings-body")
                    .v_flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .px_4()
                    .py_3()
                    .overflow_y_scrollbar()
                    .child(registry_view::registry_page(&model, &theme, actions)),
            )
    }
}
