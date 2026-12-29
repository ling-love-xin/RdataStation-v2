use super::*;

/// Header：**单行只读身份条**（用户 2026-12-08 裁定，走 DBeaver 口径）。
///
/// 原先这里是两行**可编辑**控件（名称 / 作用域 / 驱动 / 项目 / 分组 / 标签）。按 DBeaver
/// 「连接设置」页的组织方式，身份字段全部下沉到 `pages/identity.rs` 的「身份」分组，
/// 两态（新建 / 编辑）共用那一份，避免同一字段出现两个编辑面（原型 §10.9）。
///
/// 这一条只剩**当前身份是什么**：类型徽标 · 名称（悬停看备注）· 作用域 · 驱动。
/// 它的价值是「在页面里滚到任何一页，顶部都知道自己在配哪条连接」，不承担任何写入。
pub(crate) struct Header<'a> {
    /// 类型徽标（图标文字 + 类型名）；`None` = 未选类型。
    pub(crate) type_badge: Option<(String, String)>,
    /// 名称当前值（空 = 显示「未命名连接」）。
    pub(crate) name: String,
    /// 作用域当前值（`scope_label_or_default` 的输出，落库口径的全称）。
    pub(crate) scope_value: &'a str,
    /// 驱动当前值（空 = 未选）。
    pub(crate) driver_value: &'a str,
    /// 备注（有内容时悬停名称浮出只读卡片）。
    pub(crate) remark: &'a Entity<InputState>,
    /// 取色。
    pub(crate) theme: &'a Theme,
}

/// 作用是域全称 → 界面短名（`scope_seg_labels()` 的第二列 → 第一列）。
///
/// 身份条要短：全称「仅项目」在窄条上占位太多，短名「项目」就够表达了。
fn scope_short(scope_value: &str) -> SharedString {
    scope_seg_labels()
        .into_iter()
        .find(|(_, full)| *full == scope_value)
        .map(|(short, _)| SharedString::from(short))
        .unwrap_or_else(|| SharedString::from(scope_value.to_string()))
}

/// 一个只读「注脚」：小号、muted、带固定底色，用来把身份条上的几个事实分开。
fn identity_chip(theme: &Theme, children: impl IntoElement) -> Div {
    div()
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .gap_1()
        .h(rems(1.75))
        .px_2()
        .rounded(theme.radius_tokens().sm)
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.popover)
        .text_xs()
        .text_color(theme.colors.muted_foreground)
        .child(children)
}

pub(crate) fn header_ui(p: Header<'_>) -> Div {
    let Header {
        type_badge,
        name,
        scope_value,
        driver_value,
        remark,
        theme,
    } = p;

    // 名称：空值时给一句「未命名连接」，免得只读条上一片空白看不出这里本该是什么。
    let name_is_empty = name.trim().is_empty();
    let name_text: SharedString = if name_is_empty {
        SharedString::from(tr("未命名连接"))
    } else {
        SharedString::from(name)
    };

    // 悬停出备注（沿用原来的 HoverCard 语义：只有真填了备注才浮卡片）。
    let remark_hint = remark.clone();
    let name_ui = HoverCard::new("header-name-remark-hint")
        .appearance(false)
        .open_delay(std::time::Duration::from_millis(350))
        .trigger(
            div()
                .flex_1()
                .min_w(rems(0.))
                .overflow_hidden()
                .text_ellipsis()
                .text_sm()
                .when(name_is_empty, |d| {
                    d.text_color(theme.colors.muted_foreground)
                })
                .child(name_text),
        )
        .content(move |_, _, cx| {
            let text = remark_hint.read(cx).value().to_string();
            let trimmed = text.trim().to_string();
            if trimmed.is_empty() {
                return div().into_any_element();
            }
            let theme = cx.theme();
            div()
                .max_w(rems(26.))
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.colors.border)
                .bg(theme.colors.popover)
                .px_3()
                .py_2()
                .text_xs()
                .text_color(theme.colors.foreground)
                .child(trimmed)
                .into_any_element()
        });

    // 类型徽标：与页面里「身份」分组同一形态（定宽，未辨识显示 `?`）。
    let type_badge_ui = {
        let mut badge = div()
            .flex_shrink_0()
            .h_flex()
            .items_center()
            .justify_center()
            .w(rems(BADGE_W))
            .h(rems(BADGE_H))
            .rounded(theme.radius_tokens().sm)
            .border_1()
            .text_xs();
        match &type_badge {
            Some((icon, _name)) => {
                badge = badge
                    .border_color(theme.colors.border)
                    .text_color(theme.colors.muted_foreground)
                    .child(icon.clone());
            }
            None => {
                badge = badge
                    .border_color(theme.colors.warning)
                    .text_color(theme.colors.warning)
                    .child("?");
            }
        }
        badge
    };

    // 驱动：只读文本（选择权在页面「身份」分组里）。空值显示「未选驱动」。
    let driver_text: SharedString = if driver_value.trim().is_empty() {
        SharedString::from(tr("未选驱动"))
    } else {
        SharedString::from(driver_value.to_string())
    };

    div()
        .h_flex()
        .items_center()
        .gap(rems(GAP_MD))
        .min_w(rems(0.))
        // 底色与下边框保留：它仍是「块头」，下面接的是可滚动的页面内容。
        .bg(theme.colors.muted)
        .px(rems(GAP_LG))
        .py(rems(GAP_SM))
        .border_b_1()
        .border_color(theme.colors.border)
        .child(type_badge_ui)
        .child(name_ui)
        .child(identity_chip(
            theme,
            div()
                .text_color(theme.colors.foreground)
                .child(scope_short(scope_value)),
        ))
        .child(identity_chip(theme, div().child(driver_text)))
}
