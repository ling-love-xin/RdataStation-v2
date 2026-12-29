//! DockArea 标签栏 chrome 的统一装配（#39 标题栏 / 标签栏统一）。
//!
//! 工作台中央 `DockArea`（编辑器 / 洞察 / Mock + 左右侧边栏）与每个编辑器 Tab 内嵌的
//! 文档结果工作区 `DockArea` 是两个独立实例。若各自设置皮肤，就会出现「两套标签栏、
//! 改一处漏一处」。本模块把**与设置无关的统一口径**收在一处，两个装配点都调
//! [`apply_dock_chrome`]：
//!
//! - 每个页签显示关闭钮（`close_button_visible`）；能否真关仍由各面板 `closable` 与
//!   `request_close` 决定（脏文档先弹确认，见 vendor `tab_panel.rs` 的关闭前询问 patch）；
//! - 不显示 Dock 折叠（toggle）钮——收起入口在活动栏 / 状态栏 / 视图菜单，避免 chrome 重复；
//! - 标签变体与最大宽度来自外观设置，由调用方读取后以参数传入。
//!
//! 为什么不直接在这里读 `settings::SettingsService`：`settings` 依赖本 crate（产品 token
//! 重导出），反向依赖会成环；因此设置读取留在 workbench / app 装配层，本模块只做纯映射
//! 与应用。
//!
//! 标签条底色、整宽弱分隔线与 hover ✕ 浮出由 gpui-kit `DockSkin` / `TabBar` 原生提供
//! （默认 `TabVariant::Tab` 自带整条 1px 底边；✕ 常驻占位、hover 才显，宽度不抖），
//! 这里不手搓任何标签 / 分隔元素。

use gpui_kit::App;
use gpui_kit::component::dock::DockSkin;
use gpui_kit::component::tab::TabVariant;

/// 把外观设置里的 `appearance.tab_bar_variant` 字符串映射为 kit 变体。
///
/// 未知值（含空串 / 旧配置）一律回退默认 [`TabVariant::Tab`]，与设置页五档预设对齐。
pub fn tab_variant_from_setting(raw: &str) -> TabVariant {
    match raw {
        "outline" => TabVariant::Outline,
        "pill" => TabVariant::Pill,
        "segmented" => TabVariant::Segmented,
        "underline" => TabVariant::Underline,
        "folder" => TabVariant::Folder,
        // 真机验收暂定方案甲（原生 Folder：标签项之间带竖向弱分隔）。当前默认 / 未知值
        // 统一走 Folder；设置页显式选项、默认值与文档回写在 #39 收尾时补齐，若视觉再调整
        // 可回到「仅加项间竖分隔」的定制开关方案（见 #39 讨论）。
        _ => TabVariant::Folder,
    }
}

/// 统一应用一个 `DockArea` 的标签栏 chrome（中央工作台与文档结果区共用同一套口径）。
///
/// `tab_bar_max_width` 单位为 px，来自 `appearance.tab_bar_max_width`。
pub fn apply_dock_chrome(
    skin: &DockSkin,
    variant: TabVariant,
    tab_bar_max_width: f32,
    cx: &mut App,
) {
    skin.set_close_button_visible(true, cx);
    skin.set_toggle_button_visible(false, cx);
    skin.set_tab_bar_max_width(tab_bar_max_width, cx);
    skin.set_tab_variant(variant, cx);
}
