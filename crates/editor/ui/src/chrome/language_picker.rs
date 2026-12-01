// 责任: 状态栏语言段的交互入口——一个按钮 + 弹出列表，列表顺序取语言注册表，
// 点击回 `EditorView::set_language`（换档案、换着色、换缩进）。
//
// 边界: 本层不持久化、不写 `DocMeta`、不碰 store——"语言落盘"是宿主的事（宿主订阅视图事件
// 后写便携层元数据）。这里只回答"点哪一项 = 切到哪个语言"，与工具栏自定义面板同一个
// `Popover` 范式（内容每帧重建，不缓存菜单实体）。

use editor_model::ids::LangId;
use editor_model::lang::registry::LangRegistry;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use crate::panel::EditorView;

/// 语言段入口：`当前语言名` 按钮 → 内置档案列表（当前项打勾）
///
/// 列表只列注册表里有的档案（`LangRegistry::all()` 注册顺序即展示顺序，注册表注释已钉）。
/// 不在这里编"自动检测"之类哨兵项：语言是可选的显式覆盖，`None`（按扩展名判）在打开时
/// 已经折算成了具体档案，界面上再摆一个"自动"只会让人以为切换需要额外的第三种状态。
pub fn render(current: LangId, entity: Entity<EditorView>) -> AnyElement {
    let registry = LangRegistry::new();
    // 标签取当前档案的展示名；查不到（档案被摘）退回 id 原文——不编别名
    let label = registry
        .get(current)
        .map(|profile| profile.label.to_string())
        .unwrap_or_else(|| current.as_str().to_string());
    let min_width = rems(crate::chrome::LANGUAGE_PICKER_MIN_WIDTH);
    Popover::new("editor-language-popover")
        .trigger(
            Button::new("editor-language")
                .ghost()
                .xsmall()
                .label(label)
                .tooltip("切换语言")
                .debug_selector(|| "editor-language".to_string()),
        )
        .content(move |_state, _window, cx| {
            let muted = cx.theme().colors.muted_foreground;
            let current = current;
            let mut body = div()
                .id("editor-language-menu")
                .test_support()
                .v_flex()
                .p_1()
                .min_w(min_width)
                .child(div().px_1().text_xs().text_color(muted).child("语言"));
            for profile in LangRegistry::new().all() {
                let id = profile.id;
                let target = entity.clone();
                // 行控件用组件库的 `Button`（菜单项 `PopupMenuItem` 不是 element，塞不进
                // Popover 的内容树）：`toggled` 表达"当前项"，点击一律回 `set_language`
                body = body.child(
                    Button::new(SharedString::from(format!("editor-language-{}", id.as_str())))
                        .ghost()
                        .small()
                        .label(profile.label)
                        .toggled(id == current)
                        .on_click(move |_, _window, cx| {
                            target.update(cx, |view, view_cx| {
                                view.set_language(id, view_cx);
                            });
                        }),
                );
            }
            body.child(div().px_1().text_xs().text_color(muted).child("只影响着色与折叠"))
        })
        .into_any_element()
}
