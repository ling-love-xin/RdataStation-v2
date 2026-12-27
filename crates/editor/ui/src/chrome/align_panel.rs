// 责任: 状态栏「对齐」浮层的内容——一个可输入的分隔符（任意字符 / 字符串）、三个预设
// （`=` / `AS` / `,`）、一个「对齐」按钮与最近一次被拒的原因。
//
// 边界: 只收分隔符、给预设、转发动作；规则本身（取第一个分隔符、显示宽度算列、
// 整词匹配）在 `editor_model::align`，落点是 `EditorView::apply_align`（与右键菜单同一条口）。
//
// 为什么入口要浮层而不是菜单: 用户口径是「分隔符可以指定某个字符、字符串」——`PopupMenu`
// 只能摆条目，摆不下输入框。形态仍是状态栏唯一那一种（`chrome::status_popup::panel_trigger`，
// 锚在原按钮上、向上开），与「缩进」同一条路。
//
// 为什么错误落在本表单: 状态栏只报事实、不弹全局通知（通知是宿主的全局设施），
// 「选中的行里没有这个分隔符」这类原因是这一次点击的结果，写在这一格最合适
// （与 `IndentForm::error` / `GotoForm::error` 同口径）。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::separator::Separator;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use crate::chrome::STATUS_POPUP_WIDTH;
use crate::chrome::status_popup::StatusPopup;
use crate::panel::EditorView;

/// 面板预填的分隔符（最常见的一档：`KEY = VALUE` / `别名 AS 列` / CSV 的 `,`）
pub const DEFAULT_SEPARATOR: &str = "=";

/// 「对齐」浮层的跨帧状态：分隔符输入框 + 最近一次被拒的原因
pub(crate) struct AlignForm {
    separator: Entity<InputState>,
    error: Option<String>,
    target: Entity<EditorView>,
    /// 打开浮层那一刻的选区（字节 `[start, end)`）
    ///
    /// 为什么必须记：浮层一开就把焦点交给输入框，内核的选区随之收起——再读"当前选区"
    /// 只会拿到一个光标，对齐就永远做不成（用户实测：一点「对齐」选区就没了）。
    selection: Option<(usize, usize)>,
    /// 回车提交的订阅（仅持有，随表单实体释放）
    _enter: Subscription,
}

impl AlignForm {
    /// 建表单：输入框预填 `=`，并把焦点交给它（打开就能直接回车对齐）
    ///
    /// `selection` 必须由调用方在**建表单之前**抓好：这里不读 `target`（浮层是在
    /// `EditorView::update` 里重建的，再 `target.read(cx)` 会撞上"实体正在被更新"的 panic）。
    pub(crate) fn build(
        target: Entity<EditorView>,
        selection: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<EditorView>,
    ) -> Entity<Self> {
        let separator = cx.new(|cx| {
            let mut state = InputState::new(window, cx)
                .placeholder("分隔符（= / AS / , 或任意字符串）")
                .submit_on_enter(true);
            state.set_value(DEFAULT_SEPARATOR, window, cx);
            state
        });
        let focus = separator.read(cx).focus_handle(cx).clone();
        let form = cx.new(|cx| {
            let enter = cx.subscribe_in(
                &separator,
                window,
                |form: &mut AlignForm, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        form.apply(window, cx);
                    }
                },
            );
            AlignForm {
                separator: separator.clone(),
                error: None,
                target: target.clone(),
                selection,
                _enter: enter,
            }
        });
        window.focus(&focus, cx);
        form
    }

    /// 打开那一刻选中的区间（状态栏据此在失焦后仍然摆「N 行」与「对齐」入口）
    pub(crate) fn selection(&self) -> Option<(usize, usize)> {
        self.selection
    }

    /// 最近一次被拒的原因（右键菜单那条路失败时由 `EditorView::open_align_panel` 写进来）
    pub(crate) fn set_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = Some(message);
        cx.notify();
    }

    /// 用输入框里的分隔符对齐；成功就收起浮层（改一下就走），失败把原因留在本格
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let separator = self.separator.read(cx).value().to_string();
        let target = self.target.clone();
        let selection = self.selection;
        let result = target.update(cx, |view, view_cx| {
            view.apply_align_in(&separator, selection, window, view_cx)
        });
        match result {
            Ok(_) => {
                self.error = None;
                target.update(cx, |view, view_cx| {
                    view.set_status_popup(StatusPopup::Align, false, window, view_cx);
                });
            }
            Err(message) => {
                self.error = Some(message);
                cx.notify();
            }
        }
    }

    /// 预设：把输入框改成这个分隔符再对齐（输入框里看得见"这次用的是哪一个"）
    fn apply_preset(&mut self, separator: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.separator.clone();
        input.update(cx, |state, inner| {
            state.set_value(separator, window, inner);
        });
        self.apply(window, cx);
    }
}

impl Render for AlignForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.colors.muted_foreground;
        let danger = theme.colors.danger;

        // 事实：这一次要对齐几行（用打开浮层那一刻的选区算——输入框已经抢走焦点，
        // 内核的当前选区在打开时就收起了）
        let lines = self
            .selection
            .and_then(|range| self.target.read(cx).body().read(cx).summary_of(cx, range))
            .map_or(0, |summary| summary.lines);
        let hint = if lines >= 2 {
            format!("已选中 {lines} 行；按每行第一个分隔符把右侧推到同一列")
        } else {
            "先在正文里选中至少两行（每行至少有一处这个分隔符）".to_string()
        };

        let mut panel =
            div()
                .id("align-panel")
                .v_flex()
                .gap_2()
                .w(rems(STATUS_POPUP_WIDTH))
                .child(div().text_sm().child("按分隔符对齐"))
                .child(div().text_xs().text_color(muted).child(hint))
                .child(Separator::horizontal())
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&self.separator)))
                        .child(
                            Button::new("align-apply")
                                .with_variant(ButtonVariant::Primary)
                                .small()
                                .label("对齐")
                                .on_click(
                                    cx.listener(|form, _, window, cx| form.apply(window, cx)),
                                ),
                        ),
                )
                .child(div().h_flex().items_center().gap_2().children(
                    PRESETS.iter().enumerate().map(|(index, separator)| {
                        let separator = *separator;
                        Button::new(format!("align-preset-{index}"))
                            .with_variant(ButtonVariant::Ghost)
                            .small()
                            .label(format!("「{separator}」"))
                            .on_click(cx.listener(move |form, _, window, cx| {
                                form.apply_preset(separator, window, cx);
                            }))
                    }),
                ));

        if let Some(error) = &self.error {
            panel = panel.child(div().text_xs().text_color(danger).child(error.clone()));
        }

        panel
    }
}

/// 预设分隔符（用户口径 `= / AS / ,`）：面板的三个小按钮与右键菜单的三条「按「X」对齐」
/// 共用这一份清单——两处各写一份，改口径时一定会漏一处
pub const PRESETS: &[&str] = &["=", "AS", ","];
