//! 常规页（刀 4 起：先承载「环境与策略」「能力（只读）」两组；刀 5 再补归属与过滤器四档）。
//!
//! 为什么是「常规」而不是继续留在「高级」：这两组回答的是"这条连接是谁、按什么策略连"，
//! 属于连接的日常属性；而手填的驱动键值是少数派操作（还在后端未接状态），
//! 把它塞在页首会让常规配置排在"实验性开关"后面。
//!
//! 内容整段搬自 `advanced_tab.rs`（刀 4 拆页），**只搬不改**：环境选择 + 策略覆盖两列收敛行、
//! 「已覆盖」标记、能力矩阵的只读说明都保持原样。

use super::super::*;

/// 常规页所需输入（刀 4 版：环境与策略 + 能力）。
///
/// 与环境相关的四件套（下拉 / 目录 / 策略清单 / 覆盖键）必须一起给：
/// 策略行的开关数量由清单决定，摘要由目录算出来。
pub(crate) struct GeneralPage<'a, H: 'static> {
    /// 环境下拉。
    pub(crate) env: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    /// 环境目录（算「X · 策略生效中」摘要）。
    pub(crate) env_list: &'a Rc<RefCell<Vec<Environment>>>,
    /// 当前环境的策略清单（覆盖开关按它生成）。
    pub(crate) env_policies: &'a Rc<RefCell<Vec<(String, String, String)>>>,
    /// 已勾选的覆盖键（存策略类型）。
    pub(crate) overrides: &'a Rc<RefCell<Vec<String>>>,
    /// 对话框状态（`set_policy_override`）。
    pub(crate) state: &'a Rc<ConnectionDialogState<H>>,
    /// 要 notify 的实体。
    pub(crate) entity: &'a Entity<H>,
    /// 宿主（打开环境管理器后要重绘）。
    pub(crate) shared: &'a Rc<dyn ConnectionDialogHost>,
    /// 未选驱动：整页控件置灰。
    pub(crate) form_disabled: bool,
    /// 能力矩阵（只读，已由调用方建好）。
    pub(crate) capability_panel: Div,
    /// 取色。
    pub(crate) theme: &'a Theme,
    /// 共用的分组大纲构造器（折叠状态由它读写 `collapsed_sections`）。
    pub(crate) make_section: &'a dyn Fn(&'static str, Icon, Hsla, &str, AnyElement) -> Div,
}

/// 常规页：环境与策略 → 能力（只读，默认折叠）。
///
/// `cx` 只用于读环境下拉的当前值，不做任何写回。
pub(crate) fn general_page_ui<H: 'static>(p: GeneralPage<'_, H>, cx: &App) -> Div {
    // 顺序即页序：环境与策略（要 `cx` 读下拉）→ 能力（吃走 `capability_panel`，故最后调用）。
    let env = env_section_ui(&p, cx);
    let capability = capability_section_ui(p);
    div()
        .w_full()
        .v_flex()
        .gap(rems(GAP_MD))
        .child(env)
        .child(capability)
}

/// 「环境与策略」一组（合并旧「环境」「安全策略」两卡）。
///
/// 语义本是一体：策略清单属于环境，覆盖只是本连接相对环境的偏差——
/// 拆两卡时还得靠一条提示句把关系串起来，读的人先要自己拼。
pub(crate) fn env_section_ui<H: 'static>(p: &GeneralPage<'_, H>, cx: &App) -> Div {
    let GeneralPage {
        env,
        env_list,
        env_policies,
        overrides,
        state,
        entity,
        shared,
        form_disabled,
        theme,
        make_section,
        ..
    } = p;
    let overrides_click = Rc::clone(overrides);
    let state_click = Rc::clone(state);
    let shared_click = Rc::clone(shared);
    let entity_click: Entity<H> = (*entity).clone();

    let env_summary = {
        let sel = env.read(cx).selected_value().cloned();
        if let Some(n) = sel {
            let list = env_list.borrow();
            list.iter()
                .find(|e| e.name == n.as_str())
                .map(|e| format!("{} · 策略生效中", e.name))
                .unwrap_or_else(|| format!("{n} · 策略生效中"))
        } else {
            "未选择环境（使用连接默认策略）".to_string()
        }
    };

    // 安全策略覆盖行（清单来自 `environment_policies`，键存策略类型）。
    //
    // 两列收敛（用户 2026-11-30，方案 A）：左「开关 + 名称」，右「摘要 + 状态」——
    // 旧版一行塞四段文字、默认态逐行写「默认」，扫读时找不到自己在改哪条。
    let sec_rows = {
        let keys_outer = overrides_click.clone();
        let policies = env_policies.borrow().clone();
        let keys = keys_outer.borrow().clone();
        let mut rows = div().w_full().v_flex().gap_1();
        for (p_type, label, summary) in policies.iter() {
            let on = keys.iter().any(|k| k == p_type);
            let p_type_click = p_type.clone();
            let state_click = state_click.clone();
            let entity = entity_click.clone();
            // 默认态不再写字，只留一个灰点——状态靠颜色区分，读起来是「开关 + 右侧标记」。
            let status = if on {
                div()
                    .px_1()
                    .rounded_md()
                    .bg(theme.colors.info.opacity(0.12))
                    .text_xs()
                    .text_color(theme.colors.info)
                    .child(tr("已覆盖"))
            } else {
                div()
                    .w(rems(0.375))
                    .h(rems(0.375))
                    .rounded_full()
                    .bg(theme.colors.muted_foreground.opacity(0.45))
            };
            rows = rows.child(
                div()
                    .w_full()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        // 策略覆盖开关：组件 `Switch`（决策 #84），尺寸与其余开关一致。
                        Switch::new(ElementId::Name(SharedString::from(format!(
                            "policy-{p_type}"
                        ))))
                        .checked(on)
                        .disabled(*form_disabled)
                        .on_click({
                            let state_click = state_click.clone();
                            let p_type_click = p_type_click.clone();
                            let entity = entity.clone();
                            move |want, _window, app| {
                                state_click.set_policy_override(&p_type_click, *want);
                                entity.update(app, |_, cx| cx.notify());
                            }
                        }),
                    )
                    .child(div().text_xs().child(label.clone()))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(summary.clone()),
                    )
                    .child(status),
            );
        }
        if policies.is_empty() {
            rows = rows.child(hint_line(
                theme,
                "无可覆盖策略：先在上方选择环境（策略清单来自 environment_policies）",
            ));
        }
        rows
    };

    make_section(
        "env",
        lucide("icons/sliders-horizontal.svg"),
        theme.colors.primary,
        tr("环境与策略"),
        div()
            .w_full()
            .v_flex()
            .gap(rems(GAP_SM))
            .child(form_row(
                theme,
                tr("环境"),
                div()
                    .h_flex()
                    .items_center()
                    .gap(rems(GAP_SM))
                    .child(
                        div()
                            .flex_1()
                            .min_w(rems(0.))
                            .child(Select::new(env).placeholder(tr("选择环境…"))),
                    )
                    .child(
                        Button::new("mgr-env")
                            .secondary()
                            .label(tr("管理环境"))
                            .on_click(move |_, window, app| {
                                shared_click.show_config_center(ManagerKind::Env, window, app);
                            }),
                    ),
            ))
            .child(hint_line(theme, &env_summary))
            .child(
                div()
                    .pt(rems(GAP_SM))
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("本连接策略覆盖（只作用于这条连接，不写回环境）")),
            )
            .child(sec_rows)
            .into_any_element(),
    )
}

/// 「能力（只读）」一组（默认折叠）：驱动未声明能力时也给一句明确说明，
/// 不是让读者对着一张空矩阵猜「是没能力还是没加载」。
pub(crate) fn capability_section_ui<H: 'static>(p: GeneralPage<'_, H>) -> Div {
    let GeneralPage {
        capability_panel,
        theme,
        make_section,
        ..
    } = p;
    let body = div()
        .w_full()
        .v_flex()
        .gap(rems(GAP_SM))
        .child(hint_line(theme, "只读：来自驱动声明的 capabilities，不是可配置项"))
        .child(capability_panel);
    make_section(
        "capability",
        lucide("icons/info.svg"),
        theme.colors.muted_foreground,
        tr("能力（只读）"),
        body.into_any_element(),
    )
}