// 责任: 状态栏模式段的交互入口——一个按钮 + 弹出列表，列表顺序取 `Mode::ALL`，
// 点击回 `EditorView::set_mode`（换外壳：工具栏槽 / 结果区 / 单元容器）。
//
// 边界: 本层不碰执行绑定、不写 `DocMeta`、不查连接池——"切模式要不要重连"是宿主的动作
// （宿主订阅 `EditorViewEvent::ModeChanged` 后按便携层 `binding` 指纹匹配）。
// 与语言选择器同一个 `Popover` 范式（内容每帧重建，不缓存菜单实体）。

use editor_model::spec::mode::Mode;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use crate::panel::EditorView;

/// 模式段入口：`当前模式名` 按钮 → 三种模式（当前项打勾）
///
/// 不列"自定义模式"之类占位项：模式是三条固定的外壳（通用 / SQL / 分析），能力差异
/// 全部由规格派生，界面上多一条假选项只会让人以为还有第四种。
pub fn render(current: Mode, entity: Entity<EditorView>) -> AnyElement {
    let min_width = rems(crate::chrome::MODE_PICKER_MIN_WIDTH);
    Popover::new("editor-mode-popover")
        .trigger(
            Button::new("editor-mode")
                .ghost()
                .xsmall()
                .label(current.label())
                .tooltip("切换模式")
                .debug_selector(|| "editor-mode".to_string()),
        )
        .content(move |_state, _window, cx| {
            let muted = cx.theme().colors.muted_foreground;
            let current = current;
            let mut body = div()
                .id("editor-mode-menu")
                .test_support()
                .v_flex()
                .p_1()
                .min_w(min_width)
                .child(div().px_1().text_xs().text_color(muted).child("模式"));
            for mode in Mode::ALL {
                let target = entity.clone();
                // 行控件用 `Button`（`PopupMenuItem` 不是 element，塞不进 Popover 的内容树）：
                // `toggled` 表达"当前项"，点击一律回 `set_mode`
                body = body.child(
                    Button::new(SharedString::from(format!("editor-mode-{}", mode.key())))
                        .ghost()
                        .small()
                        .label(mode.label())
                        .toggled(mode == current)
                        .on_click(move |_, _window, cx| {
                            target.update(cx, |view, view_cx| {
                                view.set_mode(mode, view_cx);
                            });
                        }),
                );
            }
            // 尾注说清"切模式会动什么"：外壳 + 执行绑定，不动文件内容（用户已定：不换后缀、不另存为）
            body.child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(muted)
                    .child("只换外壳；切回 SQL 会按上次连接重连"),
            )
        })
        .into_any_element()
}
