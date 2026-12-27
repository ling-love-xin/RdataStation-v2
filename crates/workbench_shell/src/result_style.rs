//! 结果集「类型样式」偏好模型（2026-10-28 拍板：按类型族 / 全局统一 / 预设色板）。
//!
//! 放本 crate 的原因：`settings`（持久化 + 设置页）与 `result_panel`（渲染消费）
//! 都要用这套枚举与聚合类型，放进外壳层打破双向依赖（与 [`product_tokens`] 同例）。
//! 本模块是**纯数据 + parse**，不含渲染决策（对齐/颜色的"继承默认"怎么落到渲染，
//! 由 result_panel 的 `cell_style` / `format_cell_text` 消费时解析）。

use serde::{Deserialize, Serialize};

/// 结果集列的类型族（用户口径六族：数字 / 文本 / 时间 / 布尔 / NULL / BLOB）。
///
/// `ColumnKind`（result_panel）→ 本族的映射在 result_panel 侧做；这里只定义族本身
/// 与设置项（NULL 是**值级**不是列级，不在本族内——NULL 的显示偏好单独成项）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TypeFamily {
    /// 数字族：Integer / Float / Decimal
    Numeric,
    /// 文本族：Text / Json / Uuid / Unknown（未知类型按文本渲染）
    Text,
    /// 时间族：Timestamp / Date / Time
    Temporal,
    /// 布尔族：Boolean
    Boolean,
    /// BLOB 族：Binary
    Blob,
}

impl TypeFamily {
    /// 设置页与日志用的显示名（不带族字样的短名）。
    pub const ALL: [TypeFamily; 5] = [
        TypeFamily::Numeric,
        TypeFamily::Text,
        TypeFamily::Temporal,
        TypeFamily::Boolean,
        TypeFamily::Blob,
    ];

    /// 落盘 / 设置页键后缀（`align_numeric` / `color_blob` …）。
    pub fn key_suffix(self) -> &'static str {
        match self {
            TypeFamily::Numeric => "numeric",
            TypeFamily::Text => "text",
            TypeFamily::Temporal => "temporal",
            TypeFamily::Boolean => "bool",
            TypeFamily::Blob => "blob",
        }
    }

    /// 设置页显示名（分组行标签）。
    pub fn label(self) -> &'static str {
        match self {
            TypeFamily::Numeric => "数字",
            TypeFamily::Text => "文本",
            TypeFamily::Temporal => "时间",
            TypeFamily::Boolean => "布尔",
            TypeFamily::Blob => "BLOB",
        }
    }
}

/// 数字显示格式（DBeaver「数值格式」同向；只影响渲染显示，复制 / 导出仍用原始值）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NumberFormatPref {
    /// 原始值：驱动 / 引擎给的字符串原样显示（默认）。
    #[default]
    Raw,
    /// 千分位：`1234567.89` → `1,234,567.89`（整数部分三位一组）。
    Grouped,
    /// 两位小数：数值统一显示两位小数（`1234.5` → `1234.50`）。
    Fixed2,
    /// 科学计数：`123456.789` → `1.234568e5`（与 Rust `{:e}` 一致）。
    Scientific,
}

impl NumberFormatPref {
    /// 落盘 / 设置页值（`raw` / `grouped` / `fixed2` / `scientific`）。
    pub fn as_str(self) -> &'static str {
        match self {
            NumberFormatPref::Raw => "raw",
            NumberFormatPref::Grouped => "grouped",
            NumberFormatPref::Fixed2 => "fixed2",
            NumberFormatPref::Scientific => "scientific",
        }
    }

    /// 未知落盘值回退默认（设置文件手改坏时不拒绝整个文件）。
    pub fn parse(text: &str) -> Self {
        match text {
            "grouped" => NumberFormatPref::Grouped,
            "fixed2" => NumberFormatPref::Fixed2,
            "scientific" => NumberFormatPref::Scientific,
            _ => NumberFormatPref::Raw,
        }
    }
}

/// NULL 的显示占位（渲染时替换 `NULL` 原文；判定仍按原文 `== "NULL"`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NullPlaceholderPref {
    /// 显示 `NULL`（默认，与 SQL 语义一致）。
    #[default]
    Null,
    /// 显示 `∅`（紧凑）。
    EmptySet,
    /// 显示 `—`（表格里最安静的占位）。
    Dash,
}

impl NullPlaceholderPref {
    pub fn as_str(self) -> &'static str {
        match self {
            NullPlaceholderPref::Null => "null",
            NullPlaceholderPref::EmptySet => "emptyset",
            NullPlaceholderPref::Dash => "dash",
        }
    }

    /// 渲染用的实际占位文本。
    pub fn rendered(self) -> &'static str {
        match self {
            NullPlaceholderPref::Null => "NULL",
            NullPlaceholderPref::EmptySet => "∅",
            NullPlaceholderPref::Dash => "—",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text {
            "emptyset" => NullPlaceholderPref::EmptySet,
            "dash" => NullPlaceholderPref::Dash,
            _ => NullPlaceholderPref::Null,
        }
    }
}

/// 布尔值的显示映射（驱动给的 `true` / `false` 原文怎么呈现）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BoolDisplayPref {
    /// `true` / `false`（默认，与 SQL 语义一致）。
    #[default]
    TrueFalse,
    /// `是` / `否`（中文界面口径）。
    Cn,
    /// `1` / `0`（数字口径，与某些驱动返回一致）。
    Digits,
}

impl BoolDisplayPref {
    pub fn as_str(self) -> &'static str {
        match self {
            BoolDisplayPref::TrueFalse => "true_false",
            BoolDisplayPref::Cn => "cn",
            BoolDisplayPref::Digits => "digits",
        }
    }

    /// 渲染用映射（`true` → 元组第一位）。
    pub fn rendered(self) -> (&'static str, &'static str) {
        match self {
            BoolDisplayPref::TrueFalse => ("true", "false"),
            BoolDisplayPref::Cn => ("是", "否"),
            BoolDisplayPref::Digits => ("1", "0"),
        }
    }

    pub fn parse(text: &str) -> Self {
        match text {
            "cn" => BoolDisplayPref::Cn,
            "digits" => BoolDisplayPref::Digits,
            _ => BoolDisplayPref::TrueFalse,
        }
    }
}

/// 按族对齐覆盖（`inherit` = 跟随类型默认：数字右对齐、其余左对齐）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AlignPref {
    /// 跟随类型默认（数字右对齐 / 其余左对齐）。
    #[default]
    Inherit,
    Left,
    Center,
    Right,
}

impl AlignPref {
    pub fn as_str(self) -> &'static str {
        match self {
            AlignPref::Inherit => "inherit",
            AlignPref::Left => "left",
            AlignPref::Center => "center",
            AlignPref::Right => "right",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text {
            "left" => AlignPref::Left,
            "center" => AlignPref::Center,
            "right" => AlignPref::Right,
            _ => AlignPref::Inherit,
        }
    }
}

/// 按族前景色角色（预设色板：从主题语义 token 派生，零裸色值约束不变；
/// `inherit` = 不染色，跟随普通前景）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ColorRolePref {
    /// 不染色（默认）。
    #[default]
    Inherit,
    /// 信息蓝（`theme.colors.info`；数字族的推荐角色）。
    Info,
    /// 成功绿（`theme.colors.success`；布尔族的推荐角色）。
    Success,
    /// 警告橙（`theme.colors.warning`；BLOB 的推荐角色）。
    Warning,
    /// 危险红（`theme.colors.danger`）。
    Danger,
    /// 主品牌（`theme.colors.primary`）。
    Primary,
    /// 弱化灰（`theme.colors.muted_foreground`）。
    Muted,
}

impl ColorRolePref {
    pub fn as_str(self) -> &'static str {
        match self {
            ColorRolePref::Inherit => "inherit",
            ColorRolePref::Info => "info",
            ColorRolePref::Success => "success",
            ColorRolePref::Warning => "warning",
            ColorRolePref::Danger => "danger",
            ColorRolePref::Primary => "primary",
            ColorRolePref::Muted => "muted",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text {
            "info" => ColorRolePref::Info,
            "success" => ColorRolePref::Success,
            "warning" => ColorRolePref::Warning,
            "danger" => ColorRolePref::Danger,
            "primary" => ColorRolePref::Primary,
            "muted" => ColorRolePref::Muted,
            _ => ColorRolePref::Inherit,
        }
    }
}

/// 按族背景色偏好（语义角色浅色变体 + 自定义 hex；`inherit` = 无背景色）。
///
/// 渲染时语义角色 → `theme.colors.<role>.opacity(0.16)`（浅底，与脏格底色同透明度口径）；
/// 自定义 hex → `Colorize::parse_hex` 解析（gpui-component 现成 API），非法值回退无背景。
/// 落盘经 serde（unit 变体 = 字符串；`Custom` = `{"custom":"#rrggbb"}`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BgColorPref {
    /// 无背景色（默认）。
    #[default]
    Inherit,
    /// 信息蓝浅底。
    Info,
    /// 成功绿浅底。
    Success,
    /// 警告橙浅底。
    Warning,
    /// 危险红浅底。
    Danger,
    /// 主品牌浅底。
    Primary,
    /// 弱化灰浅底。
    Muted,
    /// 自定义 hex（`#rrggbb`；渲染用 `Colorize::parse_hex`，非法值回退无背景）。
    Custom(String),
}

impl BgColorPref {
    /// 设置页 / 日志用的落盘值文本（`Custom` 无固定落盘文本，归入 `custom` 档；
    /// 具体色值由 serde 序列化承载，设置页自定义色交互走后续 ColorSelect）。
    pub fn as_str(&self) -> &'static str {
        match self {
            BgColorPref::Inherit => "inherit",
            BgColorPref::Info => "info",
            BgColorPref::Success => "success",
            BgColorPref::Warning => "warning",
            BgColorPref::Danger => "danger",
            BgColorPref::Primary => "primary",
            BgColorPref::Muted => "muted",
            BgColorPref::Custom(_) => "custom",
        }
    }

    /// 文本值 → 偏好；`custom` 文本无法还原 hex，保守回退无背景
    /// （自定义色主路径是 serde 反序列化，不经过本函数）。
    pub fn parse(text: &str) -> Self {
        match text {
            "info" => BgColorPref::Info,
            "success" => BgColorPref::Success,
            "warning" => BgColorPref::Warning,
            "danger" => BgColorPref::Danger,
            "primary" => BgColorPref::Primary,
            "muted" => BgColorPref::Muted,
            _ => BgColorPref::Inherit,
        }
    }
}

/// 按族字体样式覆盖（`inherit` = 跟随类型默认——NULL 灰斜体等硬编码语义保持）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FontStylePref {
    /// 跟随类型默认（NULL 斜体 / 等宽等既有语义不变）。
    #[default]
    Inherit,
    Bold,
    Italic,
    Underline,
    LineThrough,
}

impl FontStylePref {
    pub fn as_str(self) -> &'static str {
        match self {
            FontStylePref::Inherit => "inherit",
            FontStylePref::Bold => "bold",
            FontStylePref::Italic => "italic",
            FontStylePref::Underline => "underline",
            FontStylePref::LineThrough => "line_through",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text {
            "bold" => FontStylePref::Bold,
            "italic" => FontStylePref::Italic,
            "underline" => FontStylePref::Underline,
            "line_through" => FontStylePref::LineThrough,
            _ => FontStylePref::Inherit,
        }
    }
}

/// 结果集「类型样式」偏好的聚合（落盘在 `settings.json` 的 `result_panel` 节下）。
///
/// 全局统一生效（用户拍板：先做全局，不做 per-结果集覆盖）；每个族两项
/// （对齐覆盖 + 前景色角色），加三项全局（数字格式 / NULL 占位 / 布尔映射）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TypeStylePrefs {
    /// 数字显示格式（默认原始值）。
    #[serde(default)]
    pub number_format: NumberFormatPref,
    /// NULL 显示占位（默认 `NULL` 原文）。
    #[serde(default)]
    pub null_placeholder: NullPlaceholderPref,
    /// 布尔显示映射（默认 `true` / `false`）。
    #[serde(default)]
    pub bool_display: BoolDisplayPref,
    /// 按族对齐覆盖（默认全部继承类型默认）。
    #[serde(default)]
    pub align_numeric: AlignPref,
    #[serde(default)]
    pub align_text: AlignPref,
    #[serde(default)]
    pub align_temporal: AlignPref,
    #[serde(default)]
    pub align_bool: AlignPref,
    #[serde(default)]
    pub align_blob: AlignPref,
    /// 按族前景色角色（默认全部不染色）。
    #[serde(default)]
    pub color_numeric: ColorRolePref,
    #[serde(default)]
    pub color_text: ColorRolePref,
    #[serde(default)]
    pub color_temporal: ColorRolePref,
    #[serde(default)]
    pub color_bool: ColorRolePref,
    #[serde(default)]
    pub color_blob: ColorRolePref,
    /// 按族背景色（默认全部无背景）。
    #[serde(default)]
    pub bg_numeric: BgColorPref,
    #[serde(default)]
    pub bg_text: BgColorPref,
    #[serde(default)]
    pub bg_temporal: BgColorPref,
    #[serde(default)]
    pub bg_bool: BgColorPref,
    #[serde(default)]
    pub bg_blob: BgColorPref,
    /// 按族字体样式（默认全部跟随类型默认）。
    #[serde(default)]
    pub font_numeric: FontStylePref,
    #[serde(default)]
    pub font_text: FontStylePref,
    #[serde(default)]
    pub font_temporal: FontStylePref,
    #[serde(default)]
    pub font_bool: FontStylePref,
    #[serde(default)]
    pub font_blob: FontStylePref,
}

impl TypeStylePrefs {
    /// 某族的对齐覆盖。
    pub fn align_for(&self, family: TypeFamily) -> AlignPref {
        match family {
            TypeFamily::Numeric => self.align_numeric,
            TypeFamily::Text => self.align_text,
            TypeFamily::Temporal => self.align_temporal,
            TypeFamily::Boolean => self.align_bool,
            TypeFamily::Blob => self.align_blob,
        }
    }

    /// 某族的前景色角色。
    pub fn color_for(&self, family: TypeFamily) -> ColorRolePref {
        match family {
            TypeFamily::Numeric => self.color_numeric,
            TypeFamily::Text => self.color_text,
            TypeFamily::Temporal => self.color_temporal,
            TypeFamily::Boolean => self.color_bool,
            TypeFamily::Blob => self.color_blob,
        }
    }

    /// 某族的背景色。
    pub fn bg_for(&self, family: TypeFamily) -> &BgColorPref {
        match family {
            TypeFamily::Numeric => &self.bg_numeric,
            TypeFamily::Text => &self.bg_text,
            TypeFamily::Temporal => &self.bg_temporal,
            TypeFamily::Boolean => &self.bg_bool,
            TypeFamily::Blob => &self.bg_blob,
        }
    }

    /// 某族的字体样式。
    pub fn font_for(&self, family: TypeFamily) -> FontStylePref {
        match family {
            TypeFamily::Numeric => self.font_numeric,
            TypeFamily::Text => self.font_text,
            TypeFamily::Temporal => self.font_temporal,
            TypeFamily::Boolean => self.font_bool,
            TypeFamily::Blob => self.font_blob,
        }
    }
}

/// 列名下方附加信息的显示档位。
///
/// 前三档对齐 DBeaver `ResultSetPreferences.ColumnHeaderExtraContent`；[`Self::Both`]
/// 是 RdataStation 自研扩展：类型与注释各占一行，空值仍保留灰色占位，避免不同列的
/// 第二行有无造成表头视觉错位。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnHeaderExtra {
    /// 不画附加行。DBeaver 侧 `getDescription` 直接返回 `null`
    /// （`SpreadsheetPresentation.java:3425-3427`）。
    Nothing,
    /// 画字段注释：`DBDAttributeBinding.getDescription()`（`:3432`）。
    Description,
    /// 画完整类型名：`DBUtils.getFullTypeName(...)`（`:3430`）。
    DataType,
    /// 同时画类型行与注释行；缺失值显示灰色占位符。
    ///
    /// 也是 `Default`：它是唯一「两行都给」的档，缺省不选最窄档是为了让新列
    /// 一眼能看出类型，空值有灰色占位（与 DBeaver 默认 `NOTHING` 有意不同）。
    #[default]
    #[serde(rename = "type_and_comment")]
    Both,
}

impl ColumnHeaderExtra {
    /// 全部档位（设置页下拉与测试用）。
    pub const ALL: [ColumnHeaderExtra; 4] = [
        ColumnHeaderExtra::Nothing,
        ColumnHeaderExtra::Description,
        ColumnHeaderExtra::DataType,
        ColumnHeaderExtra::Both,
    ];

    /// 落盘 / 设置项取值（与 `SettingKind::Enum` 的键一致）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nothing => "nothing",
            Self::Description => "description",
            Self::DataType => "data_type",
            Self::Both => "type_and_comment",
        }
    }

    /// 解析落盘值；未知值返回 `None`（设置文件被手改坏时由调用方拒绝写入）。
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "nothing" => Some(Self::Nothing),
            "description" => Some(Self::Description),
            "data_type" => Some(Self::DataType),
            "type_and_comment" => Some(Self::Both),
            _ => None,
        }
    }

    /// 附加信息行数（表头高度据此从一行抬到两行或三行）。
    pub fn extra_line_count(self) -> usize {
        match self {
            Self::Nothing => 0,
            Self::Description | Self::DataType => 1,
            Self::Both => 2,
        }
    }

    /// 是否至少有一行附加信息。
    pub fn shows_extra_line(self) -> bool {
        self.extra_line_count() > 0
    }
}

/// 结果集网格密度档（**视觉自研项**，不来源于 DBeaver）。
///
/// 只决定表体行高；列宽、表头高、单元格内距仍由结果集自己的常量管。
/// 出厂 [`GridDensity::Normal`] 取 20 像素，与引入档位之前的固定行高
/// （`result_panel::ui::RESULT_TABLE_SIZE` 的自定义档）逐像素一致——
/// 引入三档不改变默认观感，用户想换才换。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GridDensity {
    /// 紧凑 18px：小屏笔电一屏多看几行。
    Compact,
    /// 标准 20px（出厂）。
    #[default]
    Normal,
    /// 宽松 24px：高分屏 / 外接屏，行间更松。
    Roomy,
}

impl GridDensity {
    /// 三档全量（设置页下拉与测试用）。
    pub const ALL: [GridDensity; 3] = [
        GridDensity::Compact,
        GridDensity::Normal,
        GridDensity::Roomy,
    ];

    /// 落盘 / 设置项取值（与 `SettingKind::Enum` 的键一致）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Normal => "normal",
            Self::Roomy => "roomy",
        }
    }

    /// 解析落盘值；未知值返回 `None`（设置文件被手改坏时由调用方拒绝写入）。
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "compact" => Some(Self::Compact),
            "normal" => Some(Self::Normal),
            "roomy" => Some(Self::Roomy),
            _ => None,
        }
    }

    /// 表体行高（px）。
    pub fn row_height(self) -> f32 {
        match self {
            Self::Compact => 18.,
            Self::Normal => 20.,
            Self::Roomy => 24.,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_unknown_values_fall_back_to_defaults() {
        assert_eq!(
            NumberFormatPref::parse("grouped"),
            NumberFormatPref::Grouped
        );
        assert_eq!(NumberFormatPref::parse("???"), NumberFormatPref::Raw);
        assert_eq!(
            NullPlaceholderPref::parse("dash"),
            NullPlaceholderPref::Dash
        );
        assert_eq!(NullPlaceholderPref::parse(""), NullPlaceholderPref::Null);
        assert_eq!(BoolDisplayPref::parse("cn"), BoolDisplayPref::Cn);
        assert_eq!(BoolDisplayPref::parse("x"), BoolDisplayPref::TrueFalse);
        assert_eq!(AlignPref::parse("right"), AlignPref::Right);
        assert_eq!(AlignPref::parse("0"), AlignPref::Inherit);
        assert_eq!(ColorRolePref::parse("info"), ColorRolePref::Info);
        assert_eq!(ColorRolePref::parse("red"), ColorRolePref::Inherit);
        assert_eq!(BgColorPref::parse("warning"), BgColorPref::Warning);
        // custom 文本无法还原 hex，保守回退无背景（自定义色主路径是 serde）
        assert_eq!(BgColorPref::parse("custom"), BgColorPref::Inherit);
        assert_eq!(BgColorPref::parse("???"), BgColorPref::Inherit);
        assert_eq!(FontStylePref::parse("bold"), FontStylePref::Bold);
        assert_eq!(
            FontStylePref::parse("line_through"),
            FontStylePref::LineThrough
        );
        assert_eq!(FontStylePref::parse("x"), FontStylePref::Inherit);
    }

    #[test]
    fn grid_density_parses_three_tiers_and_rejects_unknown() {
        assert_eq!(GridDensity::parse("compact"), Some(GridDensity::Compact));
        assert_eq!(GridDensity::parse("normal"), Some(GridDensity::Normal));
        assert_eq!(GridDensity::parse("roomy"), Some(GridDensity::Roomy));
        // 未知值 / 空串 / 大小写不符一律拒绝，由调用方（settings）决定是否落盘
        assert_eq!(GridDensity::parse(""), None);
        assert_eq!(GridDensity::parse("Normal"), None);
        assert_eq!(GridDensity::parse("dense"), None);
        // 落盘值往返
        for tier in GridDensity::ALL {
            assert_eq!(GridDensity::parse(tier.as_str()), Some(tier));
        }
    }

    #[test]
    fn grid_density_default_is_the_legacy_row_height() {
        // 出厂档 = 引入档位之前的固定行高（20px）：引入三档不改变默认观感
        assert_eq!(GridDensity::default(), GridDensity::Normal);
        assert_eq!(GridDensity::Normal.row_height(), 20.);
        // 三档单调递增，且都落在可用区间（不挤字、不再像组件默认 32 那么松）
        assert!(
            GridDensity::Compact.row_height() < GridDensity::Normal.row_height()
                && GridDensity::Normal.row_height() < GridDensity::Roomy.row_height()
        );
        assert_eq!(GridDensity::Compact.row_height(), 18.);
        assert_eq!(GridDensity::Roomy.row_height(), 24.);
    }

    #[test]
    fn default_prefs_are_all_inherit_and_raw() {
        let prefs = TypeStylePrefs::default();
        assert_eq!(prefs.number_format, NumberFormatPref::Raw);
        assert_eq!(prefs.null_placeholder, NullPlaceholderPref::Null);
        assert_eq!(prefs.bool_display, BoolDisplayPref::TrueFalse);
        for family in TypeFamily::ALL {
            assert_eq!(prefs.align_for(family), AlignPref::Inherit);
            assert_eq!(prefs.color_for(family), ColorRolePref::Inherit);
            assert_eq!(prefs.bg_for(family), &BgColorPref::Inherit);
            assert_eq!(prefs.font_for(family), FontStylePref::Inherit);
        }
    }

    #[test]
    fn serde_roundtrip_keeps_explicit_values() {
        let prefs = TypeStylePrefs {
            number_format: NumberFormatPref::Grouped,
            align_numeric: AlignPref::Right,
            color_temporal: ColorRolePref::Info,
            bg_blob: BgColorPref::Custom("#ff0000".into()),
            font_bool: FontStylePref::Bold,
            ..Default::default()
        };
        let json = serde_json::to_string(&prefs).unwrap();
        let back: TypeStylePrefs = serde_json::from_str(&json).unwrap();
        assert_eq!(back, prefs);
        // 自定义背景色走 newtype 变体序列化（{"custom":"#ff0000"}），可往返
        assert!(json.contains("\"bg_blob\":{\"custom\":\"#ff0000\"}"));
    }
}
