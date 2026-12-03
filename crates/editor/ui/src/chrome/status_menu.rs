// 责任: 状态栏"选项型"入口的统一弹层外壳——触发按钮 + 锚定菜单，以及菜单条目的三件小事。
// 边界: 只给装配口径与排版原语；候选、当前值与回跳由各 picker 自己给（本层不认识文档语义）。
//
// 为什么统一（而不是各 picker 各自摆弹层）:
//   状态栏贴窗口底边。`Popover` 默认锚 `Anchor::TopLeft`（向下开、左对齐），弹层会先画到
//   状态栏下方、被窗口裁掉，再由定位器硬夹回可见区——用户看到的就是"位置很随意"。
//   状态栏弹层的唯一正确锚是 `Anchor::BottomLeft`：弹层左下角贴触发按钮左上角，
//   即从按钮处**向上**开、与按钮左沿对齐（`vendor/gpui-base/src/popup.rs:128`）。
//
// 组件口径: 菜单一律由 `PopupMenu` 承载（gpui-kit-dev skill 明令禁止在 `Popover` 里手搓
// `menu_item`）；`Button` 已 `impl DropdownMenu`，所以单按钮入口不需要 `DropdownButton`
// （那是左右两半的 split button，右半才是 caret，不适合"整个按钮点开"）。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::Sizable as _;
use gpui_kit::*;

/// 状态栏弹层的锚：弹层左下角贴触发按钮左上角（向上开、与按钮左沿对齐）。
///
/// 工具栏/结果区等"贴顶"的入口才用向下开的 `TopLeft`；两侧别抄错。
pub const STATUS_MENU_ANCHOR: Anchor = Anchor::BottomLeft;

/// 状态栏选项型入口的唯一装配口径：`Button::ghost().xsmall()` + 锚在该按钮上的菜单。
///
/// `id` 同时是按钮 id 与调试选择器（测试按 id 找得到触发器、也点得到）。
/// 菜单宽度由内容自适应（`PopupMenu` 自带最小行宽），这里不再逐段手写像素下限。
pub fn trigger(
    id: &'static str,
    label: impl Into<SharedString>,
    tooltip: &'static str,
    build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> AnyElement {
    Button::new(id)
        .ghost()
        .xsmall()
        .label(label)
        .tooltip(tooltip)
        .debug_selector(move || id.to_string())
        .dropdown_menu_with_anchor(STATUS_MENU_ANCHOR, build)
        .into_any_element()
}

/// 菜单条目：文案 + 是否当前项（打勾在左，`PopupMenu` 默认 `check_side = Left`）+ 点击回跳。
pub fn item(
    label: impl Into<SharedString>,
    checked: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    PopupMenuItem::new(label).checked(checked).on_click(on_click)
}
