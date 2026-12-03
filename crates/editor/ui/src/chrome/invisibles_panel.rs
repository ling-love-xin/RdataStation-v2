// 责任: 状态栏「不可见字符」浮层的内容——一行「空格 / 制表符」+ 八行隐藏字符档，
// 每行右侧一个独立开关；顶部一个定位输入框，底部「全部开启 / 全部关闭」。
//
// 边界: 只摆行、读计数、转发开关与定位；判据在 `editor_model::hidden`，开关落点在
// `EditorBody`（`panel/view/invisibles.rs`），本文件不扫文本、不判码点。
//
// 形态: 与状态栏其它浮层同一个外壳（`chrome::status_popup::panel_trigger_button`，
// 锚在原按钮上、向上开），不另起一种。入口是右段那枚**图标**（`IconName::Eye` / `EyeOff`），
// 不再用「不可见 · 空白」这类文字状态——用户裁决 2026-12-03：图标放状态栏，点开是逐字符开关。
//
// 为什么行粒度是「八档 + 空白一行」:
//   - 空格与制表符在内核里共用一个 `show_whitespaces` 布尔（`vendor/gpui-base` 0.10.0 实测），
//     拆两行要打 vendor patch，不做；
//   - 其余八档走我们自己的 `RangeDecorationCollection`，可以真正逐行独立。
//
// 为什么内容实体（`InvisiblesForm`）在开合回调里建: `Popover` 的内容闭包每帧重跑，
// 在里面 `cx.new` 会每帧造一个输入框（焦点与已输入内容都会丢）。与「转到行列」同一条路
// （`panel/view/status_panels.rs::rebuild_goto_form`）。

use editor_model::hidden::HiddenKind;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::separator::Separator;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use crate::chrome::STATUS_POPUP_WIDTH;
use crate::panel::EditorView;

/// 定位结果的一行提示：成功（正常色）/ 失败（危险色）
enum Note {
    Ok(String),
    Err(String),
}

/// 「不可见字符」浮层的跨帧状态：输入框 + 最近一次定位结果
pub(crate) struct InvisiblesForm {
    input: Entity<InputState>,
    target: Entity<EditorView>,
    note: Option<Note>,
    /// 回车提交的订阅（仅持有，随表单实体释放）
    _enter: Subscription,
}

impl InvisiblesForm {
    /// 建表单：输入框 + 回车订阅，并把焦点交给输入框
    ///
    /// 焦点顺序同「转到行列」：`Popover` 打开时先把焦点交给浮层自身（在 `on_open_change`
    /// 之前），所以这里再 `window.focus(输入框)` 才抢得回来。
    pub(crate) fn build(
        target: Entity<EditorView>,
        window: &mut Window,
        cx: &mut Context<EditorView>,
    ) -> Entity<Self> {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("粘贴一个不可见字符，或输入类名 / 码位，回车定位")
                .submit_on_enter(true)
        });
        let focus = input.read(cx).focus_handle(cx).clone();
        let form = cx.new(|cx| {
            let enter = cx.subscribe_in(
                &input,
                window,
                |form: &mut InvisiblesForm, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        form.submit(window, cx);
                    }
                },
            );
            InvisiblesForm {
                input: input.clone(),
                target: target.clone(),
                note: None,
                _enter: enter,
            }
        });
        window.focus(&focus, cx);
        form
    }

    /// 定位：按「单字符 / 类名 / 码位」认出档，先开这一档再选中第一处
    ///
    /// 先开再定位是有意的：档位关着时定位过去也看不见任何标注，用户会以为「没找到」。
    fn submit(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).value().to_string();
        let text = raw.trim().to_string();
        if text.is_empty() {
            self.note = Some(Note::Err("先粘贴一个字符，或输入类名 / 码位".to_string()));
            cx.notify();
            return;
        }
        let Some(kind) = resolve(&text) else {
            self.note = Some(Note::Err("认不出这个字符（它不在八档隐藏字符里）".to_string()));
            cx.notify();
            return;
        };
        let target = self.target.clone();
        let found = target.update(cx, |view, view_cx| {
            view.set_hidden_kind(kind, true, view_cx);
            view.locate_hidden(kind, view_cx)
        });
        self.note = Some(if found {
            Note::Ok(format!("已定位：{}（{}）", kind.name(), kind.code()))
        } else {
            Note::Err(format!("{}（{}）：本文没有", kind.name(), kind.code()))
        });
        cx.notify();
    }
}

/// 把输入解析成一档：单个字符按码点认；否则按类名 / 码位文本做包含匹配
fn resolve(text: &str) -> Option<HiddenKind> {
    let mut chars = text.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        if let Some(kind) = editor_model::hidden::kind_of(ch) {
            return Some(kind);
        }
        return None;
    }
    let needle = text.to_ascii_lowercase();
    HiddenKind::ALL.into_iter().find(|kind| {
        kind.name().contains(text)
            || kind.code().to_ascii_lowercase().contains(&needle)
            || kind.id().contains(&needle)
    })
}

impl Render for InvisiblesForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.colors.muted_foreground;
        let target = self.target.clone();
        let state = target.read(cx).invisibles(cx);
        let counts = target.read(cx).hidden_counts(cx);

        let mut panel = div()
            .id("invisibles-panel")
            .v_flex()
            .gap_2()
            .w(rems(STATUS_POPUP_WIDTH))
            .child(div().text_sm().child("不可见字符"))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("每行一个字符类，右侧开关即时生效；输入字符或类名回车可定位"),
            )
            .child(Input::new(&self.input).w_full());

        if let Some(note) = &self.note {
            let (text, color) = match note {
                Note::Ok(text) => (text.clone(), theme.colors.info),
                Note::Err(text) => (text.clone(), theme.colors.danger),
            };
            panel = panel.child(div().text_xs().text_color(color).child(text));
        }

        panel = panel
            .child(Separator::horizontal())
            .child(kind_row(
                "invis-space",
                "空格 / 制表符",
                "内核空白指示符 • / →",
                None,
                state.whitespace,
                muted,
                {
                    let target = target.clone();
                    move |on, window, cx| {
                        target.update(cx, |view, view_cx| {
                            view.set_show_whitespaces(on, window, view_cx);
                        });
                    }
                },
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(format!(
                        "隐藏字符（已开 {}/{}）",
                        state.hidden_count(),
                        HiddenKind::COUNT
                    )),
            );

        for kind in HiddenKind::ALL {
            panel = panel.child(kind_row(
                &format!("invis-{}", kind.id()),
                kind.name(),
                kind.code(),
                Some(counts[kind.index()]),
                state.hidden.contains(kind),
                muted,
                {
                    let target = target.clone();
                    move |on, _window, cx| {
                        target.update(cx, |view, view_cx| view.set_hidden_kind(kind, on, view_cx));
                    }
                },
            ));
        }

        panel
            .child(Separator::horizontal())
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("invis-all-on")
                            .with_variant(ButtonVariant::Ghost)
                            .small()
                            .label("全部开启")
                            .on_click(cx.listener(|form, _, window, cx| {
                                let target = form.target.clone();
                                target.update(cx, |view, view_cx| {
                                    view.set_show_whitespaces(true, window, view_cx);
                                    view.set_all_hidden(true, view_cx);
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("invis-all-off")
                            .with_variant(ButtonVariant::Ghost)
                            .small()
                            .label("全部关闭")
                            .on_click(cx.listener(|form, _, window, cx| {
                                let target = form.target.clone();
                                target.update(cx, |view, view_cx| {
                                    view.set_show_whitespaces(false, window, view_cx);
                                    view.set_all_hidden(false, view_cx);
                                });
                                cx.notify();
                            })),
                    ),
            )
    }
}

/// 一行：左侧「名字 + 码位 + 本文命中数」，右侧一个独立开关
///
/// `count` 为 `None` 的行是内核空白指示符（不参与隐藏字符计数）。
fn kind_row(
    id: &str,
    name: &str,
    code: &str,
    count: Option<usize>,
    checked: bool,
    muted: Hsla,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let detail = match count {
        Some(count) => format!("{code} · 本文 {count} 处"),
        None => code.to_string(),
    };
    div()
        .id(id.to_string())
        .h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .py_1()
        .child(
            div()
                .v_flex()
                .gap_0p5()
                .child(div().text_sm().child(name.to_string()))
                .child(div().text_xs().text_color(muted).child(detail)),
        )
        .child(
            Switch::new(id.to_string())
                .checked(checked)
                .accessibility_label(name.to_string())
                .on_change(move |on, window, cx| on_change(*on, window, cx)),
        )
        .into_any_element()
}
