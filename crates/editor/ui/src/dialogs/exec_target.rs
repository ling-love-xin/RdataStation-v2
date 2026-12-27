// 责任: 执行落点的「弹窗」形态——工具栏连接格 / 数据库格的**左半**点开的就是这个。
//
// 口径（用户裁决 2026-12-08，对齐 DBeaver 的 split button）：
// - 左半 = 动作 = 弹窗：把候选摊成一张带副行的表（当前项打勾，选中即绑定并关窗）；
// - 右半 ▾ = 下拉框：同一个候选集的轻量菜单（在 `toolbar_chrome` 里挂 `dropdown_menu`）。
// 两处候选同源（`RightCluster::executor()` / `schema_options()`），差别只在"摊多开"。
//
// 边界：本层不发现候选、不查连接池、不派发命令——行的内容由调用方（工具栏）快照进来，
// 选中结果经 `on_choose` 交回视图（`request_bind` / `request_schema`）。
//
// 实体式状态一律在**开窗前**建好：`window.open_dialog` 的 builder 每帧重绘都会重跑。

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// 一行候选要哪样
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// 点了就绑定（`id` 是选中结果）
    Pick,
    /// 「用连接默认」——选中结果给 `None`（schema 格专用）
    Reset,
    /// 只是摆着（候选缺稳定键，点了也绑不上）
    Disabled,
}

/// 弹窗里的一行
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// 选中后交给调用方的键（连接 id / schema 名；`Reset` 行忽略）
    pub id: String,
    /// 主文案（连接名 / `schema@库`）
    pub label: String,
    /// 副行（`已连线` / `未连线` / `连接默认` 说明）；`None` 不占行
    pub detail: Option<String>,
    /// 当前绑定（打勾）
    pub bound: bool,
    pub kind: RowKind,
}

impl Row {
    /// 可选的候选项
    pub fn pick(
        id: impl Into<String>,
        label: impl Into<String>,
        detail: Option<String>,
        bound: bool,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            detail,
            bound,
            kind: RowKind::Pick,
        }
    }

    /// 不可选的候选项（缺稳定键，或宿主明确标了不可用）
    pub fn disabled(
        id: impl Into<String>,
        label: impl Into<String>,
        detail: Option<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            detail,
            bound: false,
            kind: RowKind::Disabled,
        }
    }

    /// 「用连接默认」行
    pub fn reset(label: impl Into<String>, detail: Option<String>, bound: bool) -> Self {
        Self {
            id: String::new(),
            label: label.into(),
            detail,
            bound,
            kind: RowKind::Reset,
        }
    }
}

/// 打开弹窗
///
/// `on_choose`：`Some(key)` = 选中了一条候选；`None` = 选了「用连接默认」。
pub fn open(
    window: &mut Window,
    cx: &mut App,
    title: &'static str,
    empty_hint: &'static str,
    rows: Vec<Row>,
    on_choose: impl Fn(Option<String>, &mut Window, &mut App) + 'static,
) {
    let on_choose = Rc::new(on_choose);

    window.open_dialog(cx, move |dialog, _window, cx| {
        let theme = cx.theme();
        let muted = theme.colors.muted_foreground;
        let border = theme.colors.border;
        let primary = theme.colors.primary;
        let hover = theme.colors.list_hover;

        let body = if rows.is_empty() {
            div()
                .w_full()
                .text_xs()
                .text_color(muted)
                .py_4()
                .flex()
                .justify_center()
                .debug_selector(|| "editor-dialog-exec-picker-empty".to_string())
                .child(empty_hint)
                .into_any_element()
        } else {
            let children = rows.iter().enumerate().map(|(index, row)| {
                let chosen = match row.kind {
                    RowKind::Pick => Some(Some(row.id.clone())),
                    RowKind::Reset => Some(None),
                    RowKind::Disabled => None,
                };
                let on_choose = Rc::clone(&on_choose);
                let bound = row.bound;
                div()
                    .id(("editor-exec-picker-row", index))
                    .debug_selector(|| "editor-exec-picker-row".to_string())
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(border)
                    .when(!row.bound, move |this| {
                        this.hover(move |this| this.bg(hover))
                    })
                    .when(bound, move |this| this.bg(primary.opacity(0.12)))
                    .child(
                        // 勾选列：当前绑定的那一行才有勾，其余留同宽空位（对齐不跳）
                        div()
                            .w_4()
                            .flex_none()
                            .text_xs()
                            .text_color(primary)
                            .child(if row.bound { "✓" } else { "" }),
                    )
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(if matches!(row.kind, RowKind::Disabled) {
                                        muted
                                    } else {
                                        theme.colors.foreground
                                    })
                                    .child(row.label.clone()),
                            )
                            .when_some(row.detail.clone(), |this, detail| {
                                this.child(div().text_xs().text_color(muted).child(detail))
                            }),
                    )
                    .when_some(chosen, move |this, chosen| {
                        let on_choose = Rc::clone(&on_choose);
                        this.cursor_pointer().on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            let chosen = chosen.clone();
                            on_choose(chosen, window, cx);
                        })
                    })
                    .into_any_element()
            });
            div()
                .v_flex()
                .w_full()
                .children(children)
                .into_any_element()
        };

        let close = Button::new("editor-exec-picker-close")
            .with_variant(ButtonVariant::Ghost)
            .small()
            .icon(IconName::X)
            .label("关闭")
            .on_click(|_, window, cx| window.close_dialog(cx));

        dialog
            .title(title)
            .child(body)
            .footer(DialogFooter::new().child(close))
    });
}
