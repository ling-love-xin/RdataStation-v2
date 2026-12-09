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

pub mod align_panel;
pub mod dialect_picker;
pub mod executor_picker;
pub mod indent_panel;
pub mod invisibles_panel;
pub mod language_panel;
pub mod language_picker;
pub mod lsp_indicator;
pub mod menu;
pub mod mode_picker;
pub mod sql_lineage_cards;
pub mod sql_lineage_graph;
pub mod sql_panel;
pub mod sql_plan_tree;
pub mod status_bar;
pub mod status_pickers;
pub mod status_popup;
pub mod template_picker;
pub mod toolbar;
pub mod toolbar_customize;
pub mod toolbar_right;
pub mod translate_panel;

pub use dialect_picker::DialectChoice;
pub use executor_picker::{Candidate as ExecCandidate, PickerModel, Row as ExecRow};
pub use lsp_indicator::{CapsSummary, Indicator as LspIndicator};
pub use menu::{MenuModel, Section};
pub use status_bar::{
    Badges as StatusBadges, CursorSpot, Input as StatusInput, Segment as StatusSegment,
    SegmentAction, Slot, StatusBarModel, Tone,
};
pub use template_picker::TemplateRow;
pub use toolbar::{Entry, Group, ToolbarModel};
pub use toolbar_customize::{CustomizeModel, ToolbarOp};
pub use toolbar_right::{RightCluster, Slot as RightSlot};

/// 工具栏容器高（2.25rem = 36px @16px 基准；与面板头同档）
///
/// 数值与旧库 `editor::support::ui::EDITOR_TOOLBAR_HEIGHT`（2.25）相同，是产品口径的
/// 「标题栏统一高」。注意 `gpui-kit` 的 `Toolbar` 组件自身只有档位下限——`Size::Small`
/// 是 `min_h_8` + `p_1`（`vendor/gpui-component/src/toolbar.rs:252-256`），36px 是容器
/// 口径、不是组件默认值；两者不冲突，容器给高不改变组件档位。
pub const TOOLBAR_HEIGHT: f32 = 2.25;

/// 状态栏容器高（1.5rem = 24px @16px 基准；与旧库 `editor::support::ui::EDITOR_STATUS_BAR_HEIGHT` 同值）
///
/// `gpui-kit` 的 `StatusBar` 组件没有固定高度（`py_1` + `text_xs` + `border_t_1`，
/// `vendor/gpui-component/src/status_bar.rs:94-113`），高由内容自然撑开；这里的 24px
/// 是「小控件档」的容器口径，视图用 `rems(STATUS_BAR_HEIGHT)` 显式覆盖时才生效。
pub const STATUS_BAR_HEIGHT: f32 = 1.5;

/// 工具栏与正文之间的分隔线粗细（物理 1px，不随字号缩放；与 `workbench_shell::ui::HAIRLINE` 同值）
pub const CHROME_BORDER: Pixels = px(1.);

/// 状态栏「详情型」浮层（锚在原按钮上向上开的面板）的统一宽度（22rem = 352px @16px 基准）
///
/// 状态栏的详情浮层只有一类（文件信息 / 转到行列 / 选区详情 / 缩进 / 对齐，见
/// `panel/view/status_panels.rs`），宽度必须由同一常量给。走 `rems()` 与全仓尺寸口径一致（`Sheet` 组件默认是物理 350px，
/// 那是固定像素、不随界面字号缩放——本仓不用它，理由见 `chrome/status_popup.rs` 文件头）。
/// 数值取 22rem：事实表最长的值（`尚未落盘（未命名草稿）` / `Ln 3, Col 8`）在 16px 基准下
/// 一行放得下，再窄会把标签列（本仓取 6rem = 96px）挤成折行。
///
/// 口径文档：`docs/architecture/ui/status-bar-popups.md`（状态栏弹层的唯一形态与自检清单）。
pub const STATUS_POPUP_WIDTH: f32 = 22.0;

/// 列血缘图折线 / 箭头的描边粗细（物理 1.5px，不随字号缩放）
///
/// 与 `workbench_shell::ui::ER_EDGE_WIDTH`（ER 图描边，`crates/database/src/er/view.rs:61`
/// 取用）同值同口径：1px 在高分屏随缩放抖动，发丝描边取 1.5px。`workbench_shell` 在依赖方向上
/// 位于 `editor-ui` 之上，不能反向引用，故在此各留一份常量（两份取值写在同一处注释里，改时一起改）。
pub const LINEAGE_EDGE_WIDTH: Pixels = px(1.5);

/// 工具栏外层左右内距（0.5rem = 8px @16px 基准；与 `workbench_shell::ui::PANEL_TOOLBAR_PADDING` 同值）
///
/// 文字左缘 = 本值 + `Toolbar` 自带 `p_1`(4px) = 12px，与面板列表行 / 状态栏同一条线
/// （`workbench_shell::ui::PANEL_TOOLBAR_TEXT_INSET`）。
pub const TOOLBAR_PADDING: f32 = 0.5;

/// 自定义工具栏面板宽（20rem = 320px @16px 基准，与旧库 `editor::support::ui::TOOLBAR_CUSTOMIZE_WIDTH` 同值）
///
/// 面板里要同时摆下「组名 + 折叠开关 + 两个移动按钮」与「最长的目录名（在新结果标签中执行）+
/// 可见开关 + 两个移动按钮」，20rem 是旧库实测够用的宽度；再窄会让长标签折行、行高不齐。
pub const TOOLBAR_CUSTOMIZE_WIDTH: f32 = 20.0;

/// 自定义工具栏面板的最大高（26rem = 416px @16px 基准）
///
/// 面板锚在工具栏 ⋯ 按钮**下方**（`Anchor::TopLeft` 的 `Popover`，不是窗口边缘的抽屉），
/// 九组全展开约 700px；超过这条线就由面板内的列表自己滚，不让弹层长到窗口底之外被裁。
pub const TOOLBAR_CUSTOMIZE_MAX_HEIGHT: f32 = 26.0;

/// 模板选择器面板宽（18rem = 288px @16px 基准）
///
/// 只摆「模板名」一行一个（内置模板名最长「查询所有记录」6 字，另加自定义模板可能更长），
/// 18rem 够放下且比工具栏自定义面板窄——两者不在同一列出现，宽度各按内容定。
pub const TEMPLATE_PICKER_WIDTH: f32 = 18.0;

/// 模板选择器面板的最大高（24rem = 384px @16px 基准）
///
/// 内置 6 条 + 用户自建若干：超过就滚动，不让弹层顶到窗口底（与自定义面板同口径）。
pub const TEMPLATE_PICKER_MAX_HEIGHT: f32 = 24.0;

// 状态栏"选项型"入口（语言 / 方言 / 行尾 / 缩进 / 编码）自刀 13 起统一改走组件库原生
// `DropdownMenu`（`Button::dropdown_menu_with_anchor(Anchor::BottomLeft, …)`），菜单宽度由
// `PopupMenu` 按内容自适应，不再逐段手写下限——原先的 `LANGUAGE_PICKER_MIN_WIDTH` /
// `NEWLINE_PICKER_MIN_WIDTH` / `INDENT_PICKER_MIN_WIDTH` / `ENCODING_PICKER_MIN_WIDTH` 已随之删除。

// 模式入口自刀 10-补 起改用组件库原生 `DropdownMenu`（旧栈同范式），菜单宽度由组件库
// 按内容自适应，不再需要自定义下限——原先的 `MODE_PICKER_MIN_WIDTH` 已随之删除。
