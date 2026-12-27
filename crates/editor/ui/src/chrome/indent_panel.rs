// 责任: 状态栏「缩进」浮层的内容——形式（空格 / 制表符）、宽度（任意 1–16）、从内容检测、
// 转成空格 / 制表符。宽度是**可输入的数字**，不是 2/4/6/8 四档固定表。
//
// 边界: 只收数字、给候选、转发动作；规则本身与检测/转换算法在 `editor_model::indent`，
// 落点是 `EditorView::{set_indent, detect_indent, convert_indent}`（与设置页同一条口）。
//
// 为什么从"菜单"改成"面板": `PopupMenu` 只能摆条目，摆不下输入框；而「宽度可自定义」必须有输入。
// 形态仍是状态栏唯一那一种（`chrome::status_popup::panel_trigger_button`，锚在原按钮上、向上开）。
//
// 为什么宽度上限 16: 与 `IndentRules::new(0)` 的下限 1 一起，把"明显是手滑"的输入挡在入口，
// 而不是让内核按 200 列缩进去排——真正需要更宽的人改设置页，那里不设这条面板的窄口径。

use editor_model::indent::IndentRules;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::separator::Separator;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use crate::chrome::STATUS_POPUP_WIDTH;
use crate::panel::EditorView;

/// 缩进宽度的合法区间（含两端）
pub const INDENT_MIN: usize = 1;
pub const INDENT_MAX: usize = 16;

/// 快捷档（面板上的小按钮；任意值走输入框）
const INDENT_QUICK: &[usize] = &[2, 4, 6, 8];

/// 解析宽度输入（`Err` 是可以直接显示给用户的一句话）
///
/// 面板与测试都走这一条：越界 / 非数字的判据只写一份。
pub fn parse_width(text: &str) -> Result<usize, String> {
    let text = text.trim();
    let Some(size) = text.parse::<usize>().ok() else {
        return Err(format!("「{text}」不是数字"));
    };
    if !(INDENT_MIN..=INDENT_MAX).contains(&size) {
        return Err(format!("宽度要在 {INDENT_MIN}–{INDENT_MAX} 之间"));
    }
    Ok(size)
}

impl EditorView {
    /// 按输入文本改缩进宽度（沿用当前形式）；`Err` 是给用户看的原因，被拒时不动规则
    pub fn apply_indent_width(
        &mut self,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let size = parse_width(text)?;
        let hard_tabs = self.indent(cx).hard_tabs();
        self.set_indent(IndentRules::new(size, hard_tabs), cx);
        Ok(size)
    }
}

/// 「缩进」浮层的跨帧状态：宽度输入框 + 最近一次被拒的原因
pub(crate) struct IndentForm {
    width: Entity<InputState>,
    error: Option<String>,
    target: Entity<EditorView>,
    /// 回车提交的订阅（仅持有，随表单实体释放）
    _enter: Subscription,
}

impl IndentForm {
    /// 建表单：输入框预填当前宽度，并把焦点交给它
    ///
    /// `current` 由调用方在**打开那一刻**取好传进来：本函数跑在 `Context<EditorView>` 里、
    /// 同一实体正被 `&mut` 持有，自己 `target.read(cx)` 是重入读（GPUI 直接 panic）。
    /// 「对齐」面板踩过同一个坑（`panel/view/status_panels.rs::rebuild_align_form` 的注记）。
    pub(crate) fn build(
        target: Entity<EditorView>,
        current: IndentRules,
        window: &mut Window,
        cx: &mut Context<EditorView>,
    ) -> Entity<Self> {
        let tab_size = current.tab_size().to_string();
        let width = cx.new(|cx| {
            let mut state = InputState::new(window, cx)
                .placeholder(format!("缩进宽度（{INDENT_MIN}–{INDENT_MAX}）"))
                .submit_on_enter(true);
            state.set_value(tab_size, window, cx);
            state
        });
        let focus = width.read(cx).focus_handle(cx).clone();
        let form = cx.new(|cx| {
            let enter = cx.subscribe_in(
                &width,
                window,
                |form: &mut IndentForm, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        form.apply_width(window, cx);
                    }
                },
            );
            IndentForm {
                width: width.clone(),
                error: None,
                target: target.clone(),
                _enter: enter,
            }
        });
        window.focus(&focus, cx);
        form
    }

    /// 应用输入框里的宽度（只换宽度、沿用当前形式；越界或非数字给一行原因）
    fn apply_width(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let text = self.width.read(cx).value().to_string();
        let target = self.target.clone();
        self.error = target
            .update(cx, |view, view_cx| view.apply_indent_width(&text, view_cx))
            .err();
        cx.notify();
    }

    /// 换形式（空格 / 制表符），沿用当前宽度
    fn set_hard_tabs(&mut self, hard_tabs: bool, cx: &mut Context<Self>) {
        let target = self.target.clone();
        target.update(cx, |view, view_cx| {
            let next = IndentRules::new(view.indent(view_cx).tab_size(), hard_tabs);
            view.set_indent(next, view_cx);
        });
        self.error = None;
        cx.notify();
    }
}

impl Render for IndentForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.colors.muted_foreground;
        let target = self.target.clone();
        let current = target.read(cx).indent(cx);

        let form_button = |id: &'static str, label: &'static str, active: bool| {
            let button = Button::new(id).small().label(label);
            if active {
                button.with_variant(ButtonVariant::Primary)
            } else {
                button.with_variant(ButtonVariant::Ghost)
            }
        };

        let mut panel = div()
            .id("indent-panel")
            .v_flex()
            .gap_2()
            .w(rems(STATUS_POPUP_WIDTH))
            .child(div().text_sm().child("缩进"))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        form_button("indent-spaces", "空格", !current.hard_tabs()).on_click(
                            cx.listener(|form, _, _window, cx| form.set_hard_tabs(false, cx)),
                        ),
                    )
                    .child(
                        form_button("indent-tabs", "制表符", current.hard_tabs()).on_click(
                            cx.listener(|form, _, _window, cx| form.set_hard_tabs(true, cx)),
                        ),
                    ),
            )
            .child(div().text_xs().text_color(muted).child(format!(
                "当前：{}",
                crate::chrome::status_pickers::indent_label(current)
            )))
            .child(Separator::horizontal())
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.width)))
                    .child(
                        Button::new("indent-apply")
                            .with_variant(ButtonVariant::Ghost)
                            .small()
                            .label("应用")
                            .on_click(
                                cx.listener(|form, _, window, cx| form.apply_width(window, cx)),
                            ),
                    ),
            );

        panel = panel.child(div().h_flex().items_center().gap_2().children(
            INDENT_QUICK.iter().map(|size| {
                let size = *size;
                let target = target.clone();
                Button::new(format!("indent-quick-{size}"))
                    .with_variant(ButtonVariant::Ghost)
                    .small()
                    .label(size.to_string())
                    .on_click(cx.listener(move |form, _, _window, cx| {
                        target.update(cx, |view, view_cx| {
                            let hard_tabs = view.indent(view_cx).hard_tabs();
                            view.set_indent(IndentRules::new(size, hard_tabs), view_cx);
                        });
                        form.error = None;
                        cx.notify();
                    }))
            }),
        ));

        if let Some(error) = &self.error {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.danger)
                    .child(error.clone()),
            );
        }

        panel
            .child(Separator::horizontal())
            .child(
                Button::new("indent-detect")
                    .with_variant(ButtonVariant::Ghost)
                    .small()
                    .label("从内容检测缩进")
                    .on_click(cx.listener(|form, _, _window, cx| {
                        let target = form.target.clone();
                        target.update(cx, |view, view_cx| {
                            view.detect_indent(view_cx);
                        });
                        form.error = None;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("indent-to-spaces")
                            .with_variant(ButtonVariant::Ghost)
                            .small()
                            .label("转换为空格")
                            .on_click(cx.listener(|form, _, window, cx| {
                                let target = form.target.clone();
                                target.update(cx, |view, view_cx| {
                                    view.convert_indent(false, window, view_cx);
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("indent-to-tabs")
                            .with_variant(ButtonVariant::Ghost)
                            .small()
                            .label("转换为制表符")
                            .on_click(cx.listener(|form, _, window, cx| {
                                let target = form.target.clone();
                                target.update(cx, |view, view_cx| {
                                    view.convert_indent(true, window, view_cx);
                                });
                                cx.notify();
                            })),
                    ),
            )
    }
}
