// 责任: 状态栏「不可见字符」浮层的内容——一行「空格 / 制表符」+ 九行字符类（换行符 + 八档），
// 每行右侧一个独立开关；顶部一个**按类名筛选**的输入框，底部「全部开启 / 全部关闭」。
//
// 边界: 只摆行、按类名筛行、读计数、转发开关；判据在 `editor_model::hidden`，开关落点在
// `EditorBody`（`panel/view/invisibles.rs`），本文件不扫文本、不判码点、不动文档里的一处区间。
//
// 形态: 与状态栏其它浮层同一个外壳（`chrome::status_popup::panel_trigger_button`，
// 锚在原按钮上、向上开），不另起一种。入口是右段那枚 **¶ 图标**（`IconName::Pilcrow`，
// 有任一项开着时按"选中"样式上底色）——用户裁决 2026-12-04：图标换成语义对的 ¶，
// 不再用 Eye / EyeOff 表达"显示 / 隐藏"。
//
// 为什么行粒度是「空白一行 + 九档」:
//   - 空格与制表符在内核里共用一个 `show_whitespaces` 布尔（`vendor/gpui-base` 0.10.0 实测），
//     拆两行要打 vendor patch，不做；
//   - 换行符内核不画（`layout_whitespace_indicators` 只 shape `•` 与 `→`），但区间装饰对行尾
//     `\n` 给一格宽（`layout_range_corners` 的 `if newline` 分支），所以它自成一档；
//   - 其余八档走同一个 `RangeDecorationCollection`，可真正逐行独立。
//
// 为什么筛选是"筛类"而不是"在文档里定位": 用户 2026-12-04 口径「定位指的是类名，不涉及到文档，
// 现在也可以不用往下做了」——输入串只过滤这十行，不改选区、不滚正文。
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

/// 「不可见字符」浮层的跨帧状态：筛选输入框
pub(crate) struct InvisiblesForm {
    input: Entity<InputState>,
    target: Entity<EditorView>,
    /// 输入变更的订阅（每次打字都要重画面板，否则筛完行还在原地；仅持有，随实体释放）
    _change: Subscription,
}

impl InvisiblesForm {
    /// 建表单：输入框 + 变更订阅，并把焦点交给输入框
    ///
    /// 焦点顺序同「转到行列」：`Popover` 打开时先把焦点交给浮层自身（在 `on_open_change`
    /// 之前），所以这里再 `window.focus(输入框)` 才抢得回来。
    pub(crate) fn build(
        target: Entity<EditorView>,
        window: &mut Window,
        cx: &mut Context<EditorView>,
    ) -> Entity<Self> {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("按类名筛选：换行 / 零宽 / 空格 / U+200B")
        });
        let focus = input.read(cx).focus_handle(cx).clone();
        let form = cx.new(|cx| {
            let change = cx.subscribe_in(
                &input,
                window,
                |_form: &mut InvisiblesForm, _, event: &InputEvent, _window, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                },
            );
            InvisiblesForm {
                input: input.clone(),
                target: target.clone(),
                _change: change,
            }
        });
        window.focus(&focus, cx);
        form
    }
}

/// 筛选命中：空串全中，否则任一字面包含即命中（忽略大小写）
fn hit(query: &str, fields: &[&str]) -> bool {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return true;
    }
    fields
        .iter()
        .any(|field| field.to_ascii_lowercase().contains(&needle))
}

impl Render for InvisiblesForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.colors.muted_foreground;
        let target = self.target.clone();
        let query = self.input.read(cx).value().to_string();
        let state = target.read(cx).invisibles(cx);
        let counts = target.read(cx).hidden_counts(cx);

        // 空格 / 制表符那行不是 `HiddenKind`（它归内核），单独参与筛选
        let whitespace_hit = hit(
            &query,
            &["空格 / 制表符", "空格", "制表符", "space", "tab", "u+0020", "u+0009"],
        );
        let kind_hits: Vec<HiddenKind> = HiddenKind::ALL
            .into_iter()
            .filter(|kind| kind.matches_query(&query))
            .collect();
        let matched = kind_hits.len() + usize::from(whitespace_hit);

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
                    .child("每行一个字符类，右侧开关即时生效；上面的框按类名筛行"),
            )
            .child(Input::new(&self.input).w_full());

        if matched == 0 {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.danger)
                    .child(format!("没有匹配的字符类：{query}")),
            );
        }

        panel = panel.child(Separator::horizontal());

        if whitespace_hit {
            panel = panel.child(kind_row(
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
            ));
        }

        if !kind_hits.is_empty() {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(format!(
                        "换行与隐藏字符（已开 {}/{} 档）",
                        state.hidden_count(),
                        HiddenKind::COUNT
                    )),
            );
            for kind in kind_hits {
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
                            target
                                .update(cx, |view, view_cx| view.set_hidden_kind(kind, on, view_cx));
                        }
                    },
                ));
            }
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
