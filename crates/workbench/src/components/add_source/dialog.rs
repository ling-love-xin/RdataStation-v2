//! 「加源」向导的对话框外壳与第 1 步（选类型）。
//!
//! 结构：标题 + 步骤条 + 当前步内容 + 底部（取消 / 返回 / 下一步）。
//! 状态活在 `Rc<RefCell<Wizard>>`（dialog 的 builder 是每帧重建的 `Fn`，不能往闭包里
//! 存 `&mut`）；每次改动后 `Shared::notify_host` 让窗口重画，与 `visible_databases_dialog`
//! 同一做法。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::base::Disableable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Theme;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::radio::Radio;
use gpui_kit::{App, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div, px, rems};
use shared::i18n::tr;

use super::state::{SourceKind, Step, Wizard};
use crate::panels::Shared;

/// 打开「加源」向导（唯一入口：数据对象面板工具栏）。
pub fn open_add_source(shared: Shared, window: &mut Window, cx: &mut App) {
    let state = Rc::new(RefCell::new(Wizard::new()));
    window.open_dialog(cx, move |dialog, _window, cx| {
        let theme = cx.theme();
        let wizard = state.borrow();
        let shared_frame = shared.clone();
        let state_pick = state.clone();
        let state_next = state.clone();
        let state_back = state.clone();

        let mut body = div().v_flex().w_full().gap_3().child(step_bar(&wizard, theme));
        body = match wizard.step {
            Step::Kind => body.child(kind_step(&wizard, theme, shared_frame, state_pick)),
            // 第 2 步起的正文由后续刀接入；现在只把"走到哪了"说清楚，不假装能配
            step => body.child(placeholder_step(step, theme)),
        };

        let mut footer = DialogFooter::new();
        if wizard.step.prev().is_some() {
            let shared_back = shared.clone();
            footer = footer.child(
                Button::new("add-source-back")
                    .secondary()
                    .label(tr("返回"))
                    .on_click(move |_, _window, cx| {
                        if state_back.borrow_mut().back() {
                            shared_back.notify_host(cx);
                        }
                    }),
            );
        }
        footer = footer.child(
            Button::new("add-source-cancel")
                .secondary()
                .label(tr("取消"))
                .on_click(|_, window, cx| window.close_dialog(cx)),
        );
        if wizard.step != Step::Run {
            let can = wizard.can_advance();
            let shared_next = shared.clone();
            footer = footer.child(
                Button::new("add-source-next")
                    .primary()
                    .label(tr("下一步"))
                    .disabled(!can)
                    .on_click(move |_, _window, cx| {
                        if state_next.borrow_mut().advance() {
                            shared_next.notify_host(cx);
                        }
                    }),
            );
        }

        dialog
            .title(tr("加源"))
            .w(px(720.0))
            .child(body)
            .footer(footer)
            .on_cancel(|_, _, _| true)
    });
}

/// 步骤条：`1 类型 · 2 配置 · 3 预检 · 4 执行`（当前步高亮）。
fn step_bar(wizard: &Wizard, theme: &Theme) -> impl IntoElement {
    let mut row = div().h_flex().items_center().w_full().gap_2().text_xs();
    for (index, step) in Step::ALL.iter().enumerate() {
        if index > 0 {
            row = row.child(
                div()
                    .text_color(theme.colors.muted_foreground)
                    .child("·"),
            );
        }
        let current = *step == wizard.step;
        row = row.child(
            div()
                .px_1()
                .text_color(if current {
                    theme.colors.primary
                } else {
                    theme.colors.muted_foreground
                })
                .child(SharedString::from(format!(
                    "{} {}",
                    step.index(),
                    tr(step.title())
                ))),
        );
    }
    row
}

/// 第 1 步：两种源二选一（Radio 承载键盘与命中，卡片只画选中描边）。
fn kind_step(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    let mut column = div().v_flex().w_full().gap_2();
    for kind in [SourceKind::Database, SourceKind::File] {
        let picked = wizard.kind == Some(kind);
        let radio_id = SharedString::from(format!("add-source-kind-{}", kind.label()));
        let shared_pick = shared.clone();
        let state_pick = state.clone();
        column = column.child(
            div()
                .v_flex()
                .w_full()
                .gap_1()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(if picked {
                    theme.colors.primary
                } else {
                    theme.colors.border
                })
                .bg(if picked {
                    theme.colors.list_active
                } else {
                    theme.colors.background
                })
                .child(
                    Radio::new(radio_id)
                        .checked(picked)
                        .label(tr(kind.label()))
                        .on_click(move |_checked, _window, cx| {
                            state_pick.borrow_mut().pick(kind);
                            shared_pick.notify_host(cx);
                        }),
                )
                .child(
                    div()
                        .pl(rems(1.5))
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr(kind.hint())),
                ),
        );
    }
    column
}

/// 第 2 步起的占位（这一刀只交付外壳 + 第 1 步）。
fn placeholder_step(step: Step, theme: &Theme) -> impl IntoElement {
    div()
        .v_flex()
        .w_full()
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(theme.colors.border)
        .child(
            div()
                .text_sm()
                .child(SharedString::from(format!(
                    "第 {} 步 · {}",
                    step.index(),
                    tr(step.title())
                ))),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("这一步的正文还没接入（下一步实现里落地）：现在可以返回上一步改类型。")),
        )
}
