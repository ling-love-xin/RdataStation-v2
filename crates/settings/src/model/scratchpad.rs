//! 草稿箱设置 model（struct + 默认值 + 默认函数）。
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 草稿箱设置：工具栏的旧表 + 新布局串（前者只读，后者才是真相）。
///
/// 默认值口径见 `toolbar_layout` 的注释——空串 = 出厂布局，因此「默认」不靠某个
/// `default_*` 函数，而是靠草稿箱面板解不出布局时回 `factory_layout()`。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[derive(Default)]
pub struct Scratchpad {
    /// 工具栏按钮配置：键 = 按钮稳定标识（`search`/`new_file`/`new_folder`/
    /// `reference`/`import`/`sort`/`refresh`）；值 = 显示/隐藏 + 左/右位置。
    ///
    /// **旧口径，只读不写**（2026-12-08 起由 `toolbar_layout` 接管）：保留是为了降级安全——
    /// 回退到旧版本时这份配置还在。新键非空则整套忽略本字段。
    #[serde(default)]
    pub toolbar: BTreeMap<String, ToolbarButtonCfg>,
    /// 工具栏布局编码串（`rds-toolbar` 的 `Layout::encode`：`主槽;折叠组头;副槽`）。
    ///
    /// 空串 = 用户没定制过（渲染出厂布局：左 6 右 2）；解不开也按未定制处理。
    /// 写入口只有草稿箱 ⋯ 自定义面板，所以不上设置页（`SettingEntry::Module`）。
    #[serde(default)]
    pub toolbar_layout: String,
}


/// 单个工具栏按钮的配置（旧 ⋯ 菜单的值形态；**只读**，仅用于一次性迁移到 `toolbar_layout`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolbarButtonCfg {
    /// 是否在工具栏显示（默认显示）。
    #[serde(default = "default_toolbar_visible")]
    pub visible: bool,
    /// 所在侧（`left` / `right`；迁移时 `right` 进副槽，其余进主槽）。
    #[serde(default = "default_toolbar_side")]
    pub side: String,
    /// 旧口径的全局顺序（-1 = 未调整，按目录序；≥0 参与迁移排序）。
    #[serde(default = "default_toolbar_order")]
    pub order: i32,
}

impl Default for ToolbarButtonCfg {
    fn default() -> Self {
        Self {
            visible: default_toolbar_visible(),
            side: default_toolbar_side(),
            order: default_toolbar_order(),
        }
    }
}

fn default_toolbar_order() -> i32 {
    -1
}

fn default_toolbar_visible() -> bool {
    true
}

fn default_toolbar_side() -> String {
    "left".to_string()
}
