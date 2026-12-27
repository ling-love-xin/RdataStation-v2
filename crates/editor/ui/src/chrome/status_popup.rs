// 责任: 状态栏**所有**弹出层的唯一形态——锚在原按钮上、向上开的面板；外加面板 / 选项条目的排版原语。
// 边界: 只给容器、锚与排版；内容由各入口自己给（选项型给候选，详情型给事实行或表单），不动文档元数据。
//
// 为什么只有这一种（用户裁决 2026-12-03：「统一使用 sheet 在原按钮上向上弹出 不要做两种」）:
//   状态栏贴窗口底边，弹层必须从按钮处向上开。`Popover` 默认锚 `Anchor::TopLeft`（向下开），
//   会先画到状态栏下方、被窗口裁掉再由定位器硬夹回可见区——用户看到的就是「位置很随意」。
//   `Anchor::BottomLeft` 才是「弹层左下角贴触发按钮左上角、与按钮左沿对齐」
//   （`vendor/gpui-base/src/popup.rs:128`；锚点语义见 `vendor/gpui-component/src/popover.rs:157-172`）。
//
//   组件库的 `Sheet` 做不到这件事：它只有 `Placement::{Top,Right,Bottom,Left}` 四边贴窗口的抽屉
//   （`vendor/gpui-component/src/sheet.rs`，渲染时按 placement 分别贴 `top_0()` / `right_0()` /
//   `bottom_0()` / `left_0()`），**没有 anchor / offset**，也没有「贴某个元素出现」的入口。
//   所以「统一使用 sheet」与「锚在原按钮上向上弹」在组件能力上不可能同时成立；
//   按用户对**位置与形态唯一**的硬要求，详情型不再走右侧抽屉，与选项型共用这一条锚定浮层：
//   同一外壳、同一锚（从按钮向上）、同一开合（选一项 / 点外部 / Esc）。
//
// 组件口径: 选项一律由 `PopupMenu` 承载（gpui-kit-dev 明令禁止在 `Popover` 里手搓 `menu_item`）；
//   `Button` 已 `impl DropdownMenu`，所以单按钮入口不需要 `DropdownButton`
//   （那是左右两半的 split button，右半才是 caret，不适合「整个按钮点开」）。
//   详情型的表面样式与菜单同源：`Popover` 的 `appearance` 走 `popover_style(cx).p_3()`
//   （`vendor/gpui-component/src/popover.rs:356`），`PopupMenu` 的容器同样取 `popover_style`
//   （`vendor/gpui-component/src/menu/popup_menu.rs:1619`）——两种内容同底色 / 同边框 / 同圆角 / 同阴影。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::description_list::DescriptionList;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

/// 状态栏浮层的锚：弹层左下角贴触发按钮左上角（向上开、与按钮左沿对齐）。
///
/// 工具栏 / 结果区等「贴顶」的入口才用向下开的 `TopLeft`；两侧别抄错。
pub const STATUS_POPUP_ANCHOR: Anchor = Anchor::BottomLeft;

/// 状态栏当前打开的是哪一格（`Option<StatusPopup>` = 一个都没开）。
///
/// 三张详情面板共用这一个枚举：同一时刻只允许开一个浮层（同时开两个会互相压住，
/// 也会让「Esc 关哪个」变得说不清）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusPopup {
    /// 文件信息（磁盘 / 内存字节数 / 总行数）
    FileInfo,
    /// 转到行列（输入 `行:列`）
    Goto,
    /// 选区详情（起止行列 / 行数 / 字符数 / 最长一行）
    Selection,
    /// 不可见字符（一行一个字符类 + 右侧独立开关 + 定位）
    Invisibles,
    /// 缩进（形式 / 任意宽度 / 检测 / 转换）
    Indent,
    /// 对齐（输入任意分隔符，把选中多行的值推到同一列）
    Align,
    /// 语言（搜索框 + 过滤后的语言清单；C3：38 档平铺改成可打字过滤）
    Language,
}

/// 选项型入口的唯一装配口径：`Button::ghost().xsmall()` + 锚在该按钮上的菜单。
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
        .dropdown_menu_with_anchor(STATUS_POPUP_ANCHOR, build)
        .into_any_element()
}

/// 详情型入口的唯一装配口径：同一个 `Button::ghost().xsmall()` + 同一个锚的**受控**浮层。
///
/// 受控（`open` + `on_open_change`）而不是让组件自己记账：三张面板互斥，
/// 「打开 B 就关掉 A」只能由视图那一份 `Option<StatusPopup>` 说了算
/// （与 `chrome::template_picker` 的受控写法同一条路，只是锚点不同）。
///
/// 内容闭包每帧都会重跑（`Popover::content` 的约定），所以**不要**在里面 `cx.new` 造实体；
/// 需要跨帧状态的输入框由调用方在 `on_open_change` 里建好再交进来。
pub fn panel_trigger(
    id: &'static str,
    label: impl Into<SharedString>,
    tooltip: &'static str,
    open: bool,
    on_open_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    content: impl Fn(&mut Window, &mut Context<PopoverState>) -> AnyElement + 'static,
) -> AnyElement {
    panel_trigger_button(
        id,
        Button::new(id)
            .ghost()
            .xsmall()
            .label(label)
            .tooltip(tooltip)
            .debug_selector(move || id.to_string()),
        open,
        on_open_change,
        content,
    )
}

/// 同上，但触发按钮由调用方给（图标入口用这个：状态栏那格只摆一个图标）
///
/// 内容闭包与开合语义完全同 [`panel_trigger`]——同一外壳、同一锚、同一互斥，
/// 只有按钮表面不同（图标 vs 文字）。
pub fn panel_trigger_button(
    id: &'static str,
    trigger: Button,
    open: bool,
    on_open_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    content: impl Fn(&mut Window, &mut Context<PopoverState>) -> AnyElement + 'static,
) -> AnyElement {
    Popover::new(format!("status-popup:{id}"))
        .anchor(STATUS_POPUP_ANCHOR)
        .open(open)
        .on_open_change(on_open_change)
        // 覆盖层默认就开着；这里显式写出来，是因为「点外部收起」要靠它，
        // 而状态位只在 `on_open_change(false)` 里回落——两者缺一，浮层会关了但视图还以为开着。
        .overlay_closable(true)
        .trigger(trigger)
        .content(move |_state, window, cx| content(window, cx))
        .into_any_element()
}

/// 菜单条目：文案 + 是否当前项（打勾在左，`PopupMenu` 默认 `check_side = Left`）+ 点击回跳。
pub fn item(
    label: impl Into<SharedString>,
    checked: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    PopupMenuItem::new(label)
        .checked(checked)
        .on_click(on_click)
}

/// 只读事实面板：标题 + 一句说明 + `DescriptionList`（两张只读详情共用这一壳）。
///
/// 宽度取 [`crate::chrome::STATUS_POPUP_WIDTH`]，不写物理像素（`Sheet` 默认那种固定 350px
/// 不随界面字号缩放，本仓尺寸一律 rem）。
/// 事实表用组件而不是自绘：手搓会另起一套行高 / 边框 / 标签列宽，与 SQL 分析面板、
/// 「关于」弹窗这些同类只读列表分叉（项目第一铁律：能用原生就用原生）。
/// 一列 + 带边框：状态栏详情的行数只有 3–5 条，横排两列会让长值（`尚未落盘（未命名草稿）`）折行。
pub fn facts_panel(
    title: &'static str,
    subtitle: &'static str,
    rows: &[(&'static str, String)],
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().colors.muted_foreground;
    let mut list = DescriptionList::new()
        .columns(1)
        .bordered(true)
        .label_width(rems(6.));
    for (label, value) in rows {
        list = list.item(
            SharedString::from(*label),
            SharedString::from(value.clone()),
            1,
        );
    }
    div()
        .id(format!("status-popup-panel:{title}"))
        .v_flex()
        .gap_2()
        .w(rems(crate::chrome::STATUS_POPUP_WIDTH))
        .child(div().text_sm().child(title))
        .child(div().text_xs().text_color(muted).child(subtitle))
        .child(list)
        .into_any_element()
}
