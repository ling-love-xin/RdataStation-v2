// 本文件在 `pages/` 下，比其它页深一层：共用件从祖父模块（`connection_dialog`）取。
use super::super::*;

/// 「身份」分组的输入（名称 / 备注 / 作用域 / 驱动 / 项目 / 分组 / 标签）。
///
/// 这些控件原先横铺在 Header 的两行里（用户 2026-11-30 口径）。2026-12-08 用户裁定走
/// DBeaver 口径：身份属于「连接设置」页的第一组，Header 只留只读身份条——两态（新建 / 编辑）
/// 都下沉，避免同一字段出现两个编辑面。
pub(crate) struct IdentityFields<'a, H: 'static> {
    /// 类型徽标（图标 + 名称）；`None` = 未选类型（徽标显示 `?`）。
    pub(crate) type_badge: Option<(String, String)>,
    /// 名称（现在这里是唯一编辑位；Header 只显示文本）。
    pub(crate) name: &'a Entity<InputState>,
    /// 驱动下拉（类型已选时才可选实现）。
    pub(crate) driver: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    /// 作用域下拉（三态分段的 selected_index 按它的当前值算）。
    pub(crate) scope: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    /// 作用域当前值（已过 `scope_label_or_default`，显示与落库共用）。
    pub(crate) scope_value: &'a str,
    /// 备注（名称输入框右侧的「备注」弹层；有内容时悬停名称可见）。
    pub(crate) remark: &'a Entity<InputState>,
    /// 项目下拉（项目名 + 路径；末项「＋ 新增项目」）。
    pub(crate) project_sel: &'a Entity<SelectState<SearchableVec<ProjectItem>>>,
    /// 分组勾选态（`(id, name, checked)`；Header 只做单选，保存仍按勾选态）。
    pub(crate) group_checks: &'a Rc<RefCell<Vec<(String, String, bool)>>>,
    /// 分组下拉（单分组；与导航栏同一份项目分组）。
    pub(crate) group_sel: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    /// 已选标签（调用方从 `tags_input` 解析后传入；芯片按它渲染）。
    pub(crate) tags: Vec<String>,
    /// 标签加号弹层里的「新标签」输入。
    pub(crate) tag_entry: &'a Entity<InputState>,
    /// 标签加号弹层里的「已有标签」候选（与导航检索同一批 `connection_tags`）。
    pub(crate) tag_suggestions: &'a Rc<RefCell<Vec<String>>>,
    /// 驱动目录快照（判该类型有没有可用驱动）。
    pub(crate) drivers: &'a [Driver],
    /// 当前类型 id（按它查驱动）。
    pub(crate) selected_type_id: &'a str,
    /// 作用域是否含项目（「仅全局」时项目栏禁用占位）。
    pub(crate) includes_project: bool,
    /// 作用域为「仅项目」但项目根为空（保存会被拦，标签先染 danger）。
    pub(crate) needs_project: bool,
    /// 项目根是否已填（由调用方用 `project_path` 判，Header 只用于染色）。
    pub(crate) has_project: bool,
    /// 被拦过一次的标记（决定缺口标签是否染 danger 色）。
    pub(crate) blocked_hint: &'a Rc<Cell<bool>>,
    /// 名称缺口的标签染色。
    pub(crate) missing_name: bool,
    /// 驱动缺口的标签染色。
    pub(crate) missing_driver: bool,
    /// 要 notify 的实体（作用域分段 / 分组选择后刷新）。
    pub(crate) entity: &'a Entity<H>,
    /// 对话框状态（作用域切到「全局」时清空项目下拉选中值，切回「项目」时拨回）。
    pub(crate) state: &'a Rc<ConnectionDialogState<H>>,
    /// 取色。
    pub(crate) theme: &'a Theme,
}

/// 「身份」分组内容：**两行固定布局**（沿用原 Header 版面，用户 2026-11-30 口径）。
///
/// ① 名称（含右缀「备注」弹层）· 类型徽标 · 作用域分段（+ `?` 语义提示）；
/// ② 驱动类型 · 项目 · 分组（单个下拉，与导航栏同一份分组）· 标签。
///
/// 与原先的 Header 版差别只有外层：不再自带 `muted` 底色与下边框（它现在是页面里的一节，
/// 外框由 `make_section` 给）。备注不再占行，收进名称输入框右缀，有内容时把鼠标放在名称上
/// 会浮出备注卡片。这里只负责版面与控件形态：作用域点击只写 `scope` 的选择值，
/// 分组点击只写勾选态。
pub(crate) fn identity_group_ui<H: 'static>(p: IdentityFields<'_, H>) -> Div {
    let IdentityFields {
        type_badge,
        name,
        driver,
        scope,
        scope_value,
        remark,
        project_sel,
        group_checks,
        group_sel,
        tags,
        tag_entry,
        tag_suggestions,
        drivers,
        selected_type_id,
        includes_project,
        needs_project,
        has_project,
        blocked_hint,
        missing_name,
        missing_driver,
        entity,
        state,
        theme,
    } = p;
    let entity = entity.clone();
    let scope = scope.clone();

    // 项目：第二行的一个控件位（图标由调用行给出）。作用域 =「全局」时不参与落库 →
    // 同一个位置显示「全局」（禁用态），既说明这一项此刻不是项目，也不让布局跳动。
    let project_control = if includes_project {
        Select::new(project_sel)
            .placeholder(tr("选择项目…"))
            .into_any_element()
    } else {
        Select::new(project_sel)
            .placeholder(tr("全局"))
            .disabled(true)
            .into_any_element()
    };

    // 分组：单分组下拉（与驱动 / 项目同一个控件族：一个输入框 + 尾部箭头，不是分体按钮）。
    // 选项 = 项目分组 + 末尾「未分组」；未打开项目（或作用域为全局）时置灰——分组是项目级能力。
    let group_picker = {
        // 分组是连接元数据（挂到项目分组树上）：作用域为「全局」时同样可选手头项目的分组
        // （用户 2026-11-30：全局也能归到某个分组）。只要有项目根与分组目录就可用。
        let enabled = has_project && !group_checks.borrow().is_empty();
        div()
            .w(rems(GROUP_W))
            .flex_shrink_0()
            .child(
                // `Select` 不支持 tooltip（分体按钮才带）：语义放在占位文案上——
                // 全局连接置灰后显示「未分组」，项目和组名由值本身表达。
                Select::new(group_sel)
                    .placeholder(tr("未分组"))
                    .disabled(!enabled),
            )
    };

    // 作用域：三态分段（`TabBar::segmented`，决策 #84）——短标签只用于显示（可 i18n），
    // 写库仍用全称标签（`scope_seg_labels()` 的第二列，`parse` 认的值，不能跟语言变）。
    // 默认值已由 `scope_value`（`scope_label_or_default`）统一给出，不再单独回退。
    let scope_seg = {
        let seg_labels = scope_seg_labels();
        let selected = seg_labels
            .iter()
            .position(|(_, full)| *full == scope_value)
            .unwrap_or(0);
        TabBar::new("scope-seg")
            .segmented()
            // Small（24px 高）与原型 HTML 的分段控件等高；XSmall 在 28px 的 Header 行里显得偏小。
            .with_size(Size::Small)
            .flex_shrink_0()
            .selected_index(selected)
            .children(
                seg_labels
                    .into_iter()
                    .map(|(short, _)| Tab::new().label(short)),
            )
            .on_click({
                let scope = scope.clone();
                let entity = entity.clone();
                let state = Rc::clone(state);
                let project_path = state.project_path.clone();
                move |ix, window, app| {
                    if let Some((_, full)) = scope_seg_labels().get(*ix) {
                        set_select_value(&scope, full, window, app);
                        // 全局：项目不参与落库 → 清掉项目下拉的选中值，控件显示「全局」；
                        // 项目：把项目根重新拨回下拉（切回来不该看到空框）。
                        if scope_from_label(full).includes_project() {
                            let path = project_path.read(app).value().to_string();
                            state.sync_project_selection(&path, window, app);
                        } else {
                            state
                                .project_sel
                                .update(app, |s, cx| s.set_selected_index(None, window, cx));
                        }
                        entity.update(app, |_, cx| cx.notify());
                    }
                }
            })
    };

    // 类型徽标（仅图标，定宽 `BADGE_W`：类型名长短不移动后续元素；未辨识时显示 `?`）。
    let type_badge_ui = {
        let mut badge = div()
            .flex_shrink_0()
            .h_flex()
            .items_center()
            .justify_center()
            .w(rems(BADGE_W))
            .h(rems(BADGE_H))
            .rounded(rems(GAP_SM))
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

    // 驱动下拉：三种形态——可选实现 / 类型无可用驱动（只读占位）/ 未选类型（禁用占位）。
    // 三态都保持控件形态与行高一致；「去插件管理装驱动」的入口在侧栏，不重复放这里。
    let driver_ui = {
        let has_type = type_badge.is_some();
        let select = if has_type {
            if type_has_driver(drivers, selected_type_id) {
                Select::new(driver).placeholder(tr("选择驱动实现…"))
            } else {
                // 类型已选但无可用驱动（旧草稿 / 目录缺驱动）：只读占位。
                Select::new(driver)
                    .placeholder(tr("该类型暂无可用驱动"))
                    .disabled(true)
            }
        } else {
            // 未选类型：仍以禁用下拉占位（保持控件形态与行高一致）。
            Select::new(driver)
                .placeholder(tr("先选类型"))
                .disabled(true)
        };
        div()
            .w(rems(DRIVER_W))
            .flex_shrink_0()
            .child(select)
    };

    // 名称控件：右缀是「备注」弹层（点开写，不占 Header 行）；有备注时悬停名称浮出只读卡片。
    let name_input_ui = {
        let remark_edit = remark.clone();
        let remark_hint = remark.clone();
        let trigger_style = {
            let mut probe = div().flex_1().min_w(rems(0.));
            probe.style().clone()
        };
        HoverCard::new("name-remark-hint")
            .appearance(false)
            .open_delay(std::time::Duration::from_millis(350))
            .trigger_style(trigger_style)
            .trigger(
                Input::new(name).suffix(
                    Popover::new("name-remark-pop")
                        .trigger(
                            Button::new("name-remark")
                                // 次级按钮（带底 + 描边）：ghost 裸文字贴着输入框太突兀、没边界。
                                .secondary()
                                .label(tr("备注"))
                                .with_size(Size::XSmall)
                                .tooltip(tr("备注（可选）：填写后把鼠标放在名称上可见")),
                        )
                        .content(move |_, _, cx| {
                            div()
                                .w(rems(18.))
                                .v_flex()
                                .gap(rems(GAP_SM))
                                .child(Label::new(tr("备注")).text_xs().text_color(
                                    cx.theme().colors.muted_foreground,
                                ))
                                .child(Input::new(&remark_edit))
                        }),
                ),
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
            })
    };

    // 第二行的字段标识：**驱动用文字标签**（与上一行「名称」同一 `LABEL_W` 标签列，左边缘对齐），
    // 其余三项（项目 / 分组 / 标签）仍用 16px 定宽图标——同样的宽度下，项目名与标签能多拿 60+px。
    let field_icon = |path: &'static str, color: Hsla| {
        div()
            .w(rems(1.))
            .flex_shrink_0()
            .h_flex()
            .items_center()
            .justify_center()
            .child(lucide(path).size(rems(1.)).text_color(color))
    };
    let icon_color = theme.colors.muted_foreground;
    let project_icon_color = if blocked_hint.get() && needs_project && !has_project {
        theme.colors.danger
    } else {
        icon_color
    };

    // 标签芯片编辑器（用户 2026-11-30 口径）：**不再露输入框**——
    // 只显示已选标签（每个带 × 可删）+ 一个「＋」按钮；点 ＋ 弹层里可输入新标签、也可点选已有标签。
    let tags_ui = {
        let mut row = div()
            .flex_1()
            .min_w(rems(0.))
            .h_flex()
            .items_center()
            .gap_1()
            .overflow_hidden();

        for (ix, tag) in tags.iter().enumerate() {
            let name = tag.clone();
            let name_for_del = name.clone();
            let state_for_del = Rc::clone(state);
            let entity_for_del = entity.clone();
            row = row.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .max_w(rems(10.))
                    .h(rems(1.75))
                    .pl_2()
                    .pr_1()
                    .rounded(rems(GAP_SM))
                    .border_1()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.popover)
                    .text_xs()
                    .text_color(theme.colors.foreground)
                    .child(
                        div()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(name),
                    )
                    .child(
                        Button::new(format!("tag-del-{ix}"))
                            .ghost()
                            .icon(lucide("icons/x.svg").size(rems(0.75)))
                            .with_size(Size::XSmall)
                            .tooltip(tr("移除标签"))
                            .on_click(move |_, window, app| {
                                state_for_del.remove_tag(&name_for_del, window, app);
                                entity_for_del.update(app, |_, cx| cx.notify());
                            }),
                    ),
            );
        }

        // 「＋」：弹层 = 新标签输入（回车添加）+ 已有标签列表（点一下即选中）。
        let entry = tag_entry.clone();
        let suggestions = Rc::clone(tag_suggestions);
        let chosen = tags.clone();
        let state_for_add = Rc::clone(state);
        let entity_for_add = entity.clone();
        row = row.child(
            Popover::new("tag-add-pop")
                .trigger(
                    Button::new("tag-add")
                        .ghost()
                        .icon(lucide("icons/plus.svg").size(rems(0.875)))
                        .with_size(Size::XSmall)
                        .tooltip(tr("添加标签")),
                )
                .content(move |_, _window, cx| {
                    let available: Vec<String> = suggestions
                        .borrow()
                        .iter()
                        .filter(|t| !chosen.iter().any(|c| c.as_str() == t.as_str()))
                        .cloned()
                        .collect();

                    // 输入框的回车 = 添加（`Input` 只 emit `Enter` 并冒泡，由这一层接管）。
                    let state_enter = Rc::clone(&state_for_add);
                    let entity_enter = entity_for_add.clone();
                    let entry_ui = div()
                        .on_action(move |action: &InputEnter, window, app| {
                            if action.secondary {
                                return;
                            }
                            state_enter.submit_tag_entry(window, app);
                            entity_enter.update(app, |_, cx| cx.notify());
                        })
                        .child(Input::new(&entry));

                    let mut body = div()
                        .w(rems(14.))
                        .v_flex()
                        .gap(rems(GAP_SM))
                        .child(
                            Label::new(tr("标签"))
                                .text_xs()
                                .text_color(cx.theme().colors.muted_foreground),
                        )
                        .child(entry_ui);

                    if !available.is_empty() {
                        body = body.child(
                            Label::new(tr("已有标签"))
                                .text_xs()
                                .text_color(cx.theme().colors.muted_foreground),
                        );
                        for (ix, name) in available.into_iter().enumerate() {
                            let name_for_pick = name.clone();
                            let state_pick = Rc::clone(&state_for_add);
                            let entity_pick = entity_for_add.clone();
                            body = body.child(
                                Button::new(format!("tag-pick-{ix}"))
                                    .ghost()
                                    .label(name)
                                    .with_size(Size::XSmall)
                                    .on_click(move |_, window, app| {
                                        state_pick.add_tag(&name_for_pick, window, app);
                                        entity_pick.update(app, |_, cx| cx.notify());
                                    }),
                            );
                        }
                    }
                    body
                }),
        );

        row
    };

    div()
        .v_flex()
        .w_full()
        // 两行之间 8px：行内是 8px（标签→控件）与 12px（控件→控件），行距不能比行内还紧。
        // 底色 / 内边距 / 下边框都去掉了：这一节现在长在页面里，外框由 `make_section` 给。
        .gap(rems(GAP_MD))
        .child(
            div()
                .h_flex()
                .items_center()
                .gap(rems(GAP_MD))
                .min_w(rems(0.))
                .child(header_label_state(theme, tr("名称"), missing_name))
                .child(name_input_ui)
                // 数据库微标跟在连接名称后面（它是名称的类型注脚，不是行首图标）。
                .child(type_badge_ui)
                .child(
                    // 分段 + 帮助按钮是一个控件簇：两者之间只留 4px，簇前留 12px。
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .ml(rems(GAP_SM))
                        .child(scope_seg)
                        // 规则 1（决策 #110）：作用域旁 `?` 徽标，悬停提示两态落库语义。
                        .child(
                            Button::new("scope-help")
                                .ghost()
                                .icon(gpui_kit::assets::IconName::BadgeQuestionMark)
                                .tooltip(
                                    "全局：写入 global.db，所有项目可见（ID G_…）；\
                                     项目：写入当前项目 .RSmeta/project.db（ID P_…）",
                                ),
                        ),
                ),
        )
        .child(
            // 第二行 = 驱动 + 项目归属（项目 / 分组 / 标签）。
            div()
                .h_flex()
                .items_center()
                .gap(rems(GAP_MD))
                .min_w(rems(0.))
                // 驱动用文字标签，占同一标签列（与上一行「名称」左边缘对齐）。
                .child(header_label_state(theme, tr("驱动"), missing_driver))
                .child(driver_ui)
                .child(field_icon("icons/folder.svg", project_icon_color))
                .child(
                    div()
                        .flex_1()
                        .min_w(rems(0.))
                        .child(project_control),
                )
                // 分组图标不用 layers（用户 2026-11-30）：folders 更贴「分组」语义（一叠目录）。
                .child(field_icon("icons/folders.svg", icon_color))
                .child(group_picker)
                .child(field_icon("icons/tag.svg", icon_color))
                .child(tags_ui),
        )
}
