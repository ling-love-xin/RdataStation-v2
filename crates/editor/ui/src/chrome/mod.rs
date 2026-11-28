// 责任: 面板 chrome（工具栏 / 右键菜单 / 状态栏）的装配点——只声明三层的调用顺序、
// 结构尺寸常量与重导出，不含任何绘制代码。
//
// 边界（设计 §10.3）：三个子模块各自回答一类问题——
//   - [`toolbar`]：这一格按钮在哪一组、亮不亮、开关是什么态；
//   - [`menu`]：菜单切几节、每节几条、哪些置灰；
//   - [`status_bar`]：三段文案是什么、各段什么色调。
// 渲染（`Toolbar` / `PopupMenu` / `StatusBar` 组件拼装与点击回跳）留给 M5 `app/editor_adapter`：
// 那里才同时看得见 `window.dispatch_action` 与宿主实体，本层拿不到窗口也不该拿。

pub mod executor_picker;
pub mod lsp_indicator;
pub mod menu;
pub mod status_bar;
pub mod toolbar;

pub use executor_picker::{Candidate as ExecCandidate, PickerModel, Row as ExecRow};
pub use lsp_indicator::{CapsSummary, Indicator as LspIndicator};
pub use menu::{MenuModel, Section};
pub use status_bar::{CursorSpot, Input as StatusInput, Slot, StatusBarModel, Tone};
pub use toolbar::{Entry, Group, ToolbarModel};

/// 工具栏高度（`px`）：与 gpui-kit `Toolbar` 的默认按钮高度 + 上下内距对齐
pub const TOOLBAR_HEIGHT: f32 = 36.0;

/// 状态栏高度（`px`）：单行小字，与 `StatusBar` 默认内距对齐
pub const STATUS_BAR_HEIGHT: f32 = 26.0;

/// 工具栏与正文之间的分隔线粗细（`px`）
pub const CHROME_BORDER: f32 = 1.0;
