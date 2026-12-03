//! 启动设置 model（struct + 默认值 + 默认函数）。
use serde::{Deserialize, Serialize};

/// 与 `Shared::new` 的构造默认保持一致（设置未写入时行为不变）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Startup {
    /// 启动时左侧栏默认显示的模块（`database` / `draft` / `resources` / `plugin`）。
    #[serde(default = "default_startup_left_panel")]
    pub default_left_panel: String,
    /// 启动时自动恢复上次打开的项目（`workbench::services::project_session::resolve`）。
    ///
    /// **默认开**（2026-12-03 改回）：旧 `general.restore_last_workspace` 的历史默认就是
    /// 「接着上次」；11-27 把它裁成默认关后，打开软件只看到欢迎页，被当成丢配置的回归。
    /// 现在默认开 = 回到旧行为；不要的人在「设置 → 启动」关掉即可。
    #[serde(default = "default_restore_last_workspace")]
    pub restore_last_workspace: bool,
}

impl Default for Startup {
    fn default() -> Self {
        Self {
            default_left_panel: default_startup_left_panel(),
            restore_last_workspace: default_restore_last_workspace(),
        }
    }
}

fn default_startup_left_panel() -> String {
    "database".to_string()
}

/// 启动恢复上次项目：默认开（2026-12-03 回到旧 `general.restore_last_workspace` 的行为）。
fn default_restore_last_workspace() -> bool {
    true
}
