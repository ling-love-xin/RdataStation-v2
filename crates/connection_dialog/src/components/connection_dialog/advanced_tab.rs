use super::*;

/// 高级页所需输入。
///
/// 这页依赖最多：环境下拉与目录（算策略摘要）、策略清单与覆盖键、管理器、
/// 「显示系统对象」开关、缓存路径输入、状态与实体、宿主，
/// 加上**两块预先建好的面板**与共用的分组构造器 `make_section`。
pub(crate) struct AdvancedTab<'a, H: 'static> {
    /// 环境下拉。
    pub(crate) env: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    /// 环境目录（算「X · 策略生效中」摘要）。
    pub(crate) env_list: &'a Rc<RefCell<Vec<Environment>>>,
    /// 当前环境的策略清单（覆盖开关按它生成）。
    pub(crate) env_policies: &'a Rc<RefCell<Vec<(String, String, String)>>>,
    /// 已勾选的覆盖键（存策略类型）。
    pub(crate) overrides: &'a Rc<RefCell<Vec<String>>>,
    /// 导航「显示系统对象」开关。
    pub(crate) show_system_objects: &'a Rc<Cell<bool>>,
    /// 元数据/缓存路径覆盖（留空 = 走引擎默认）。
    pub(crate) cache_path: &'a Entity<InputState>,
    /// 对话框状态（`set_policy_override`）。
    pub(crate) state: &'a Rc<ConnectionDialogState<H>>,
    /// 要 notify 的实体。
    pub(crate) entity: &'a Entity<H>,
    /// 宿主（打开管理器页后要重绘）。
    pub(crate) shared: &'a Rc<dyn ConnectionDialogHost>,
    /// 未选驱动：整页控件置灰。
    pub(crate) form_disabled: bool,
    /// 驱动属性面板（页首，已由调用方建好）。
    pub(crate) driver_props_panel: Div,
    /// 能力矩阵（页尾，只读）。
    pub(crate) capability_panel: Div,
    /// 取色。
    pub(crate) theme: &'a Theme,
    /// 共用的分组大纲构造器（折叠状态由它读写 `collapsed_sections`）。
    pub(crate) make_section: &'a dyn Fn(&'static str, Icon, Hsla, &str, AnyElement) -> Div,
}

/// 高级页：驱动属性（页首）→ 环境 → 安全策略覆盖 → 元数据/缓存 → 导航 → 能力（页尾）。
///
/// 驱动属性刻意放页首：它直接决定连接能不能通，不该埋在页尾让人翻滚动条；
/// 能力清单是只读展示，放页尾——普通用户不必先读懂能力矩阵才敢保存。
///
/// `cx` 只用于读环境下拉的当前值，不做任何写回。
pub(crate) fn advanced_tab_ui<H: 'static>(p: AdvancedTab<'_, H>, cx: &App) -> Div {
    let AdvancedTab {
        env,
        env_list,
        env_policies,
        overrides,
        show_system_objects,
        cache_path,
        state,
        entity,
        shared,
        form_disabled,
        driver_props_panel,
        capability_panel,
        theme,
        make_section,
    } = p;
    let show_system_objects = Rc::clone(show_system_objects);
    let overrides_click = Rc::clone(overrides);
    let state_click = Rc::clone(state);
    let shared_click = Rc::clone(shared);

    // ===== 高级：环境 + 策略覆盖 + 导航 =====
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
            let entity = entity.clone();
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
                        .disabled(form_disabled)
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

    let mut content = div().w_full().v_flex().gap(rems(GAP_MD));

    // 卡片① 驱动属性（页首）：按驱动声明注入的参数**直接决定连接能不能通**，
    // 不该埋在页尾；标题与其它卡同一套卡片语言（不再裸加粗标题）。
    content = content.child(make_section(
        "driver-props",
        lucide("icons/sliders-horizontal.svg"),
        theme.colors.primary,
        tr("驱动属性"),
        div()
            .w_full()
            .v_flex()
            .gap(rems(GAP_SM))
            .child(hint_line(
                theme,
                "驱动声明里的键会原样注入连接串 / 驱动配置，拼错的键可能直接连不上",
            ))
            .child(driver_props_panel)
            .into_any_element(),
    ));

    // 卡片② 环境与策略（合并旧「环境」「安全策略」两卡）。
    // 语义本是一体：策略清单属于环境，覆盖只是本连接相对环境的偏差——
    // 拆两卡时还得靠一条提示句把关系串起来，读的人先要自己拼。
    content = content.child(make_section(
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
    ));

    // 卡片③ 元数据与偏好（合并旧「元数据 / 缓存」「导航」两卡）：都是次要偏好，
    // 一次给两条行，底部一条合并提示，不再每卡各顶一句长说明。
    {
        let nav_toggle = Switch::new("nav-show-system")
            .checked(show_system_objects.get())
            .disabled(form_disabled)
            .on_click({
                let show_system_objects = show_system_objects.clone();
                let entity = entity.clone();
                move |want, _window, app| {
                    show_system_objects.set(*want);
                    entity.update(app, |_, cx| cx.notify());
                }
            });
        let cache_reset = {
            let cache_path = cache_path.clone();
            let entity = entity.clone();
            Button::new("cache-reset")
                .ghost()
                .with_size(Size::XSmall)
                .label(tr("恢复默认"))
                .tooltip(tr("清空路径：交回分析引擎按默认策略分配"))
                .on_click(move |_, window, app| {
                    set_input_value(&cache_path, String::new(), window, app);
                    entity.update(app, |_, cx| cx.notify());
                })
        };
        let prefs_body = div()
            .w_full()
            .v_flex()
            .gap(rems(GAP_SM))
            .child(form_row(
                theme,
                tr("缓存路径"),
                div()
                    .w_full()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(rems(0.))
                            .child(Input::new(cache_path)),
                    )
                    .child(cache_reset),
            ))
            .child(form_row(theme, tr("显示系统对象"), nav_toggle))
            .child(hint_line(
                theme,
                "缓存留空 = 引擎默认目录；显示系统对象默认关（导航树隐藏 information_schema / pg_catalog）",
            ));
        content = content.child(make_section(
            "prefs",
            lucide("icons/database.svg"),
            theme.colors.muted_foreground,
            tr("元数据与偏好"),
            prefs_body.into_any_element(),
        ));
    }

    // 卡片④ 能力（只读，默认折叠）：驱动未声明能力时也给一句明确说明，
    // 不是让读者对着一张空矩阵猜「是没能力还是没加载」。
    let capability_body = div()
        .w_full()
        .v_flex()
        .gap(rems(GAP_SM))
        .child(hint_line(
            theme,
            "只读：来自驱动声明的 capabilities，不是可配置项",
        ))
        .child(capability_panel);
    content = content.child(make_section(
        "capability",
        lucide("icons/info.svg"),
        theme.colors.muted_foreground,
        tr("能力（只读）"),
        capability_body.into_any_element(),
    ));
    content
}

