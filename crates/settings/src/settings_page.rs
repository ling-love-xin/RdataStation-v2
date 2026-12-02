//! rds-settings — 设置页（gpui-kit `setting` 骨架）。
//!
//! 自研两栏布局（List 导航 / 顶部搜索 / 行卡片 / 命中高亮）已退役：分节导航、
//! 搜索过滤、分组卡片、页面级 reset-all 全部由 `gpui_kit::component::setting`
//! 组件接管（见 `skeleton.rs`）。本文件只保留**壳层**：实体、宿主桥、顶栏、
//! 底栏、落盘失败横幅、焦点 / 键上下文。
//!
//! ## 三条硬约束（改这个文件前先读）
//!
//! 1. **行只能来自登记表**：分节用 `registry::nav_groups::ordered_sections()`（组顺序）、
//!    行用 `registry::page_rows()`，页面不自己排顺序、不自己加设置行（见
//!    `docs/architecture/settings/settings-architecture.md` §7.1）。
//! 2. **写只走 `SettingsService::apply_by_key`**（唯一写入者）：页面 / `bridge` 不直接改 model、不落盘。
//! 3. **render 是纯读路径**：不读盘、不写盘、不改状态；副作用只在事件路径。
//!
//! 「缓存管理…」「查看日志…」等是**动作行**（不是设置项：没有 key / 默认值 / 生效方式），
//! 由 `skeleton.rs` 按节硬编码，副作用经宿主桥 `SettingsHost` 回调。

use shared::i18n::tr;
use std::rc::Rc;

use gpui_kit::base::StyledExt;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{ActiveTheme, Icon, IconName, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::skeleton;
// 尺寸常量在**壳层**（单一来源）：workbench 侧经 `crate::ui` 重导，直接依赖 shell 的 crate 走此路径。
use workbench_shell::ui;

/// 宿主注入的整块内容渲染（窗口 + App → 任意元素）；见 `SettingsHost::projects_panel`。
pub type PanelRender = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// 带「重绘宿主」回调的整块内容渲染（资源域面板用）。
///
/// 与 [`PanelRender`] 只差一个 `notify`：`manager_panel_ui` 的写路径（保存 / 删除 /
/// 切密钥档）完成后要宿主重绘，否则面板停在上一次读到的列表上。设置页自身的外层
/// notify 在 `skeleton::build` 里拿到，装配时就绑进去（见 `fields::panel_item_with_notify`）。
pub type PanelRenderWithNotify =
    Rc<dyn Fn(&mut Window, &mut App, &Rc<dyn Fn(&mut App)>) -> AnyElement>;

/// 宿主桥：页面的副作用由宿主提供。
///
/// 页面**不**依赖 engine / 具体对话框（依赖只向下）：缓存对话框要 engine（rusqlite +
/// 元数据缓存清理），引入它会把数据库依赖拖进视图 crate。
pub struct SettingsHost {
    /// 打开「缓存管理」对话框（宿主实现）。
    pub on_open_cache: Rc<dyn Fn(&mut Window, &mut App)>,
    /// 打开日志目录（宿主实现；设置层不依赖 engine / opener，只负责回调）。
    pub on_open_log_dir: Rc<dyn Fn(&mut Window, &mut App)>,
    /// 打开日志查看对话框（宿主实现）。
    pub on_open_log_view: Rc<dyn Fn(&mut Window, &mut App)>,
    /// 打开「类型简称映射」对话框（宿主实现；维护数据库类型 → 简称表）。
    pub on_open_type_short_map: Rc<dyn Fn(&mut Window, &mut App)>,
    /// 打开 `config/settings.json`（宿主实现；Q3：设置页头部「配置文件」入口，
    /// 鼓励直接手改 JSON 的场景，设置层不依赖文件系统）。
    pub on_open_settings_json: Rc<dyn Fn(&mut Window, &mut App)>,
    /// 任一设置项落盘后通知宿主（workbench 用它把新值装配到 DockSkin 等消费方；
    /// 设置项自身有副作用时走 setter，此回调只负责「外部消费方重应用」）。
    pub on_settings_changed: Rc<dyn Fn(&mut App)>,
    /// 「项目」节顶部的项目列表块（宿主注入；`None` = 该节只有设置行）。
    ///
    /// 为什么是注入而不是 import：项目列表要读 `ProjectUiHost` / `ProjectInputs`
    /// （属 `rds-project`），而本 crate「不得反向依赖特性 crate」（见 crate 根注释），
    /// 故沿用 `on_open_cache` 等回调的既有先例，由宿主提供整块 Element。
    pub projects_panel: Option<PanelRender>,
    /// 「项目」节里的「当前项目设置」块（宿主注入；`None` = 该块不出现）。
    ///
    /// 与 `projects_panel` 分开放：两者数据来源不同（列表是名册，设置块是当前
    /// 项目快照），宿主也要各自决定高度 / 占位（无项目时只画列表）。
    pub project_settings_panel: Option<PanelRender>,
    /// 资源域的四个面板（`auth` / `network` / `env` / `vault` 四节）。
    ///
    /// 为什么不 import：这四块是 `global.db` 的 CRUD 界面（属 `rds-connection-dialog`），
    /// 本 crate「不得反向依赖特性 crate」，故与 `projects_panel` 同法由宿主注入。
    /// 用 `PanelRenderWithNotify` 而不是 `PanelRender`：域内写操作完成后要宿主重绘。
    /// `None` = 该节仍出现在侧栏（页恒在），组内给一句占位说明。
    ///
    /// 第四叶 `vault_panel` 与前三叶不同：它不绑 `ManagerKind`，宿主注入的是加密档正文
    /// （`ConfigCenterPage::open_vault()` + `render_body`）。它**不是**第四类可复用资源，
    /// 只是把全局的加密档设置摆进侧栏（见 `scope-and-reuse-rules.md` §9 U2 的 2026-12-03 备注）。
    pub auth_panel: Option<PanelRenderWithNotify>,
    pub network_panel: Option<PanelRenderWithNotify>,
    pub env_panel: Option<PanelRenderWithNotify>,
    pub vault_panel: Option<PanelRenderWithNotify>,
}

/// 设置页实体（宿主把本实体放在 overlay 层渲染）。
pub struct SettingsPage {
    host: SettingsHost,
    /// 打开时定位到哪一节（`None` = 首页）。对齐 DBeaver 的 `ConfigAction`：
    /// 从结果集齿轮进来直接落在「结果集」页（`PrefPageResultSetMain.PAGE_ID`），
    /// 不让用户再在侧栏里翻一遍（`ResultSetViewer.java:5402-5418`）。
    initial_section: Option<&'static str>,
    /// 切节计数：`select_section` 每调用一次 +1，`skeleton::build` 用它拼骨架的
    /// keyed-state id（见 `select_section` 的注释——跑着改 `initial_section`
    /// 不生效，组件内部选中页只在 keyed state 新建时读默认值）。
    section_seq: usize,
    /// 页面焦点句柄：`Esc` 关闭靠它路由（`key_context("settings")`）。
    focus_handle: FocusHandle,
    /// 首次渲染时把焦点接到页面上（一次性；否则刚打开时按 `Esc` 没反应）。
    focus_pending: bool,
    /// 写后通知本实体重读（重渲染）的闭包；由 `skeleton` 的字段写路径调用。
    notify: Rc<dyn Fn(&mut App)>,
}

impl SettingsPage {
    pub fn new(window: &mut Window, host: SettingsHost, cx: &mut Context<Self>) -> Self {
        Self::new_at(window, host, None, cx)
    }

    /// 打开设置页并定位到 `section`（`None` = 首页）。节 id 来自 `registry::sections()`。
    pub fn new_at(
        _window: &mut Window,
        host: SettingsHost,
        initial_section: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> Self {
        // 通知闭包：任一设置项写入成功后通知页面实体重渲染。
        // 页面不再维护第二份快照——骨架字段在 render 时直接读 global，重渲染即重读。
        let page = cx.entity().downgrade();
        let notify: Rc<dyn Fn(&mut App)> = Rc::new(move |app| {
            if let Some(p) = page.upgrade() {
                p.update(app, |_, cx| cx.notify());
            }
        });
        Self {
            host,
            initial_section,
            section_seq: 0,
            focus_handle: cx.focus_handle(),
            focus_pending: true,
            notify,
        }
    }

    /// 运行期切节（窗口已打开时由宿主调用，例如标题栏菜单「项目中心…」）。
    ///
    /// 为什么不是只改 `initial_section`：gpui-kit `Setting` 的选中页存在窗口的
    /// keyed state 里（`vendor/gpui-component/src/setting/settings.rs` 的
    /// `SettingsState.selected_index`），`default_selected_index` 只在 state 新建时
    /// 生效。故每次切节把 `section_seq` +1，让 `skeleton::build` 换一个新 id，
    /// state 随之新建并落在请求的节。代价：搜索框内容与滚动位置重置（从入口
    /// 跳进来本来就是在找这一节，可接受）。
    pub fn select_section(&mut self, section: Option<&'static str>, cx: &mut Context<Self>) {
        self.initial_section = section;
        self.section_seq = self.section_seq.wrapping_add(1);
        cx.notify();
    }

    /// 当前请求的节 id（测试 / 宿主诊断用；纯读）。
    pub fn requested_section(&self) -> Option<&'static str> {
        self.initial_section
    }

    /// 切节计数（每次 `select_section` +1；骨架 id 由它拼，纯读）。
    pub fn section_seq(&self) -> usize {
        self.section_seq
    }

    // ===== 顶栏 / 底栏 =====

    /// 窗口标题栏：`TitleBar` 自带窗口拖拽与右侧窗口控制按钮
    /// （最小化 / 最大化 / 关闭，Windows 上由系统触发，无需自绘）。
    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        TitleBar::new()
            .h(rems(ui::TITLE_BAR_HEIGHT))
            .pl_2p5()
            .bg(theme.colors.title_bar)
            .child(
                div()
                    .flex_1()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.colors.foreground)
                    .child(Icon::new(IconName::Settings).size_4())
                    .child(tr("设置")),
            )
    }

    fn render_footer(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        StatusBar::new().left(
            div()
                .pl_3()
                .text_xs()
                .text_color(theme.colors.primary_foreground)
                .child("修改即时生效并持久化到 settings.json"),
        )
    }
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        // 打开后接管焦点：否则 `Esc` 要等用户先点一下页面才生效（一次性）。
        if self.focus_pending {
            self.focus_pending = false;
            self.focus_handle.focus(window, cx);
        }
        // 落盘失败：底栏上方给一条危险色提示（否则"改了没存住"是静默的，K2）。
        // 从全局 `last_save_error()` 纯读（成功落盘会清空该槽，见 lib.rs）。
        let notice: Option<Div> = crate::last_save_error().map(|err| {
            div()
                .w_full()
                .flex_none()
                .px_3()
                .py_1()
                .bg(theme.colors.danger)
                .text_xs()
                .text_color(theme.colors.danger_foreground)
                .child(format!(
                    "未能写入 settings.json：{err}（本次改动只在本进程生效）"
                ))
        });
        // 骨架构造（纯函数）：节 → 页，行 → 分组项；值读写经闭包接 global。
        let skeleton = skeleton::build(
            &self.host,
            &self.notify,
            self.initial_section,
            self.section_seq,
        );
        // 独立窗口根视图：尺寸由窗口决定（`TitleBar::window_options()`），
        // 背景铺满窗口；`Esc` 关闭窗口（等价 TitleBar 的 ✕）。
        div()
            .v_flex()
            .size_full()
            .bg(theme.colors.popover)
            .child(self.render_header(cx))
            .child(
                div()
                    .w_full()
                    .h(ui::HAIRLINE)
                    .flex_none()
                    .bg(theme.colors.border),
            )
            .child(div().flex_1().min_h_0().w_full().child(skeleton))
            .when_some(notice, |d, notice| d.child(notice))
            .child(self.render_footer(cx))
            .key_context("settings")
            .track_focus(&self.focus_handle)
            .on_key_down(|event, window, _cx| {
                if event.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .id(ElementId::Name("settings-page".into()))
            .role(gpui::Role::Group)
            .debug_selector(|| "settings-page".to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui_kit::TestAppContext;

    // 父模块的 `tr` 是私有 `use` 绑定，子模块不自动继承（i18n 合流遗留：测试模块漏了这条）。
    use shared::i18n::tr;

    use super::{SettingsHost, SettingsPage};

    /// 测试用宿主桥：全部回调为空操作（只记录调用，不接真实宿主）。
    fn dummy_host() -> SettingsHost {
        SettingsHost {
            on_open_cache: Rc::new(|_, _| {}),
            on_open_log_dir: Rc::new(|_, _| {}),
            on_open_log_view: Rc::new(|_, _| {}),
            on_open_type_short_map: Rc::new(|_, _| {}),
            on_open_settings_json: Rc::new(|_, _| {}),
            on_settings_changed: Rc::new(|_| {}),
            projects_panel: None,
            project_settings_panel: None,
            auth_panel: None,
            network_panel: None,
            env_panel: None,
            vault_panel: None,
        }
    }

    /// 窗口冒烟：设置页整体（含 gpui-kit `setting` 骨架）渲染不 panic。
    ///
    /// 骨架构造与字段闭包在 render 期展开；任何 id 冲突 / 元素嵌套错误
    /// 会在 draw 时暴露，这里连画两帧（让骨架内部状态落定）。
    #[gpui_kit::test]
    fn settings_page_renders_with_skeleton(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        // 字段渲染经 `SettingsService::get` 读全局；先注册默认 Settings。
        cx.update(|cx| crate::SettingsService::init(cx));
        let (_, cx) = cx.add_window_view(|window, cx| SettingsPage::new(window, dummy_host(), cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    /// 运行期切节：`select_section` 递增计数（骨架据此换 keyed-state id），
    /// 且换 key 后重画不 panic——含宿主注入的项目列表块（`projects_panel`）。
    #[gpui_kit::test]
    fn select_section_rekeys_skeleton_and_renders(cx: &mut TestAppContext) {
        use gpui_kit::component::ActiveTheme as _;
        use gpui_kit::{IntoElement as _, ParentElement as _, Styled as _};

        cx.update(gpui_kit::init);
        cx.update(crate::SettingsService::init);
        let mut host = dummy_host();
        host.projects_panel = Some(Rc::new(|_window, cx: &mut gpui_kit::App| {
            gpui_kit::div()
                .w_full()
                .child(tr("项目列表占位"))
                .text_color(cx.theme().colors.foreground)
                .into_any_element()
        }));
        host.project_settings_panel = Some(Rc::new(|_window, cx: &mut gpui_kit::App| {
            gpui_kit::div()
                .w_full()
                .child("当前项目设置占位")
                .text_color(cx.theme().colors.foreground)
                .into_any_element()
        }));
        let (page, cx) = cx.add_window_view(|window, cx| SettingsPage::new(window, host, cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));

        // 首页 → 项目页：换 key 后组件按新默认值落在该节。
        cx.update(|_, cx| page.update(cx, |page, cx| page.select_section(Some("projects"), cx)));
        assert_eq!(
            cx.update(|_, cx| page.read(cx).requested_section()),
            Some("projects")
        );
        assert_eq!(cx.update(|_, cx| page.read(cx).section_seq()), 1);
        cx.update(|window, cx| window.draw(cx).clear(cx));

        // 再跳同一节也必须重建（否则组件内部仍停在上次手选的那页）。
        cx.update(|_, cx| page.update(cx, |page, cx| page.select_section(Some("projects"), cx)));
        assert_eq!(cx.update(|_, cx| page.read(cx).section_seq()), 2);
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
}
