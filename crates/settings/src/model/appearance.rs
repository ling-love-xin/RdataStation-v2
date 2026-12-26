//! 外观设置 model（struct + 默认值 + 默认函数）。
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Appearance {
    #[serde(default)]
    pub theme_mode: AppearanceMode,
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    /// 界面语言（`"system"` / `"zh"` / `"en"`，默认 `"system"` = 跟随系统 UI 语言）。
    ///
    /// 变更时同步到 `shared::i18n`（全 UI 文案即时切换），见 `SettingsService::set_locale`。
    /// `"system"` 在**每次启动**时重新探测（`Locale::detect_system`），不是启动一次就固化；
    /// 只有显式选过 `zh` / `en` 的用户才是固定档。已有的 `settings.json` 里都写着
    /// `zh` / `en`（旧默认值随全量序列化落过盘），所以这次改默认值**不会**让老用户变语言。
    #[serde(default = "default_locale")]
    pub locale: String,
    /// 标签栏单标签最大宽度（px，默认 200）。窗口多 / 长连接名时给上限 + 省略，
    /// 关闭按钮（✕）保持完整。装配期应用到 DockSkin（vendor `tab_panel.rs` 读取）。
    #[serde(default = "default_tab_bar_max_width")]
    pub tab_bar_max_width: f32,
    /// 标签栏样式（`"tab"` / `"outline"` / `"pill"` / `"segmented"` / `"underline"`，
    /// 默认 `"tab"`），对应 `TabVariant` 五态；装配期映射后应用到 DockSkin。
    #[serde(default = "default_tab_bar_variant")]
    pub tab_bar_variant: String,
    /// 主题包 id（默认 `"rds"` = 现役 `RDS Light` / `RDS Dark`）。
    ///
    /// 值域见 `crate::theme_pack::BUILTIN`；包 = 一个 Light + 一个 Dark + 一套产品 token，
    /// 落在 `assets/themes/packs/<id>/`。变更由装配层经 `install_theme_pack_sink` 即时重装
    /// （换包必须“主题 + 产品 token”一起换，只换一半会留下上一包的语义色）。
    #[serde(default = "default_theme_pack")]
    pub theme_pack: String,
    /// 窗口材质（`"off"` / `"mica"` / `"mica_alt"`，默认 `"off"` = 现状）。
    ///
    /// 值域见 `crate::window_material::BUILTIN_MATERIALS`；只调外壳面少数 token 的 alpha 让系统
    /// 背景（Windows 11 的 Mica）从窗口透出来，**不是**主题体系的一部分。
    /// 非 Windows 平台写入照存，应用时降级为不透明（见 `WindowMaterial::background_appearance`）。
    #[serde(default = "default_window_material")]
    pub window_material: String,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme_mode: AppearanceMode::Light,
            font_size: default_font_size(),
            locale: default_locale(),
            tab_bar_max_width: default_tab_bar_max_width(),
            tab_bar_variant: default_tab_bar_variant(),
            theme_pack: default_theme_pack(),
            window_material: default_window_material(),
        }
    }
}

fn default_font_size() -> f32 {
    16.0
}

/// 新装默认：跟随系统界面语言（中文系统 → 中文，其余 → 英文）。
///
/// 唯一目标是「首次启动别逼人手动切语言」；老用户 `settings.json` 里已存 `zh` / `en`，
/// 不受本默认值影响（见字段注释）。与登记表 `appearance.locale` 的 `default_json` 同步。
fn default_locale() -> String {
    shared::i18n::SETTING_SYSTEM.to_string()
}

fn default_tab_bar_max_width() -> f32 {
    200.0
}

fn default_tab_bar_variant() -> String {
    "tab".to_string()
}

fn default_theme_pack() -> String {
    crate::theme_pack::DEFAULT_PACK.to_string()
}

fn default_window_material() -> String {
    crate::window_material::DEFAULT_CODE.to_string()
}

/// 编辑器常规设置。
///
/// 消费方在 app 装配层（`AppEditorGateway`）：行号开关即时生效（网关 `reapply_line_numbers`
/// → 正文渲染同步点落内核 `set_line_number`）；缩进 / 换行 / 编码这三项**尚未接线**
/// （`SettingsService::editor_defaults` 零调用）。已开文档的缩进走 `chrome/indent_panel.rs`
/// 的重设菜单、编码 / 换行走 `panel/view/doc_format.rs` 的 `doc.reopen-encoding` /
/// `doc.save-encoding` 命令（文档级优先）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppearanceMode {
    #[default]
    Light,
    Dark,
    System,
}
