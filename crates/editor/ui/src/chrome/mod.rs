// 责任: 面板 chrome（工具栏 / 右键菜单 / 状态栏）的装配点——只声明三层的调用顺序、
// 结构尺寸常量与重导出，不含任何绘制代码。
//
// 边界（设计 §10.3）：三个子模块各自回答一类问题——
//   - [`toolbar`]：这一格按钮在哪一组、亮不亮、开关是什么态；
//   - [`menu`]：菜单切几节、每节几条、哪些置灰；
//   - [`status_bar`]：三段文案是什么、各段什么色调。
// 渲染（`Toolbar` / `PopupMenu` / `StatusBar` 组件拼装与点击回跳）留给 M5 `app/editor_adapter`：
// 那里才同时看得见 `window.dispatch_action` 与宿主实体，本层拿不到窗口也不该拿。
//
// 尺寸约定（与全仓同一套，见 `workbench_shell::ui` / `result_panel::ui` 文件头）：
// 下面的高度一律是 **rem 倍率**（基准 = 窗口 `rem_size`，默认 16px，随设置里的界面字号变化），
// 视图侧必须写成 `rems(常量)`；写成 `px(常量)` 会把高度锁成固定像素、不随字号缩放。
// 唯一例外是描边 [`CHROME_BORDER`]：物理 1px，按设计就不缩放。

use gpui_kit::{px, Pixels};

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

/// 工具栏容器高（2.25rem = 36px @16px 基准；与面板头同档）
///
/// 数值与旧库 `editor::support::ui::EDITOR_TOOLBAR_HEIGHT`（2.25）相同，是产品口径的
/// 「标题栏统一高」。注意 `gpui-kit` 的 `Toolbar` 组件自身只有档位下限——`Size::Small`
/// 是 `min_h_8` + `p_1`（`vendor/gpui-component/src/toolbar.rs:252-256`），36px 是容器
/// 口径、不是组件默认值；两者不冲突，容器给高不改变组件档位。
pub const TOOLBAR_HEIGHT: f32 = 2.25;

/// 状态栏容器高（1.625rem = 26px @16px 基准，与 `workbench_shell::ui::CONTROL_HEIGHT_SM` 同值）
///
/// `gpui-kit` 的 `StatusBar` 组件没有固定高度（`py_1` + `text_xs` + `border_t_1`，
/// `vendor/gpui-component/src/status_bar.rs:94-105`），高由内容自然撑开；这里的 26px
/// 是「小控件档」的容器口径，视图用 `rems(STATUS_BAR_HEIGHT)` 显式覆盖时才生效。
pub const STATUS_BAR_HEIGHT: f32 = 1.625;

/// 工具栏与正文之间的分隔线粗细（物理 1px，不随字号缩放；与 `workbench_shell::ui::HAIRLINE` 同值）
pub const CHROME_BORDER: Pixels = px(1.);
