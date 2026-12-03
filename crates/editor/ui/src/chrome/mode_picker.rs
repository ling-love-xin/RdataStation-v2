// 责任: 工具栏最左固定前置的模式入口——一颗「图标 + 模式名 + ▾」按钮，点开是 gpui-kit 原生
// 下拉菜单（`DropdownMenu` + `PopupMenuItem`），列表顺序取 `Mode::ALL`，当前项打勾；
// 点击回 `EditorView::set_mode`（换外壳：正文单元卡 / 结果区形态）。
//
// 边界: 本层不碰执行绑定、不写 `DocMeta`、不查连接池——"切模式要不要重连"是宿主的动作
// （宿主订阅 `EditorViewEvent::ModeChanged` 后按便携层 `binding` 指纹匹配）。
// 形态与旧栈（`9afa711a^:crates/editor/src/view/host/toolbar/render.rs`）同一个范式：
// `Button::ghost().small().icon(mode_icon).label(模式名).dropdown_menu(...)`——
// 用原生菜单而不再在 `Popover` 里手搓一组 `Button`，勾选态、键盘导航、点外关闭都归组件库。

use editor_model::spec::mode::Mode;
use gpui_kit::component::button::{
    Button, ButtonCustomVariant, ButtonVariant, ButtonVariants as _,
};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use crate::chrome::toolbar::mode_icon;
use crate::panel::EditorView;

/// 模式入口的底色：品牌主色（`colors.primary`）常驻淡底。
///
/// 工具栏其余格子都是 `ghost`（静止透明），模式这颗若也走 ghost，看上去就是"又一颗
/// 普通图标按钮"，认不出它是"当前形态选择器"。自定义变体的静止态按 `color` 的 20%
/// 不透明度铺底（vendor `button.rs`：`ButtonCustomVariant::color` 的文档口径），正好是
/// 一层淡主题色；前景仍取正文色，只让"底"带色——明暗两套主题下文字对比度都不依赖
/// 主色深浅。悬停 / 按下由组件按给定色直画，不再叠那 20%。
fn tinted(cx: &App) -> ButtonVariant {
    let theme = cx.theme();
    let accent = theme.colors.primary;
    ButtonVariant::Custom(
        ButtonCustomVariant::new(cx)
            .color(accent)
            .foreground(theme.colors.foreground)
            .hover(accent.opacity(0.28))
            .active(accent.opacity(0.40)),
    )
}

/// 模式段入口：`[图标] 当前模式名 ▾` → 三种模式（当前项打勾）
///
/// 不列"自定义模式"之类占位项：模式是三条固定的外壳（通用 / SQL / 分析），能力差异
/// 全部由规格派生，界面上多一条假选项只会让人以为还有第四种。
pub fn render(current: Mode, entity: Entity<EditorView>, cx: &App) -> AnyElement {
    Button::new("editor-mode-indicator")
        .with_variant(tinted(cx))
        .small()
        .icon(mode_icon(current))
        .label(current.label())
        // ▾ 由组件库出（`dropdown_caret`），不再手拼进文案里
        .dropdown_caret(true)
        .tooltip("切换模式")
        .debug_selector(|| "editor-mode-indicator".to_string())
        .dropdown_menu(move |menu, _window, _cx| {
            let mut menu = menu;
            for mode in Mode::ALL {
                let target = entity.clone();
                menu = menu.item(
                    PopupMenuItem::new(mode.label())
                        .checked(mode == current)
                        .on_click(move |_, _window, cx| {
                            target.update(cx, |view, view_cx| {
                                view.set_mode(mode, view_cx);
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}
