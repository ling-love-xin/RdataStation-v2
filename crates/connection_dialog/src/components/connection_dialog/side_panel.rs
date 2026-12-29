use super::*;

use gpui_kit::component::toolbar::Toolbar;

/// 侧栏渲染所需的十样输入。
///
/// 抽自 `render` 巨型闭包的第二块。写成参数结构体而非十个位置参数：侧栏依赖的东西多且
/// 语义各异（目录快照 / 两个列表句柄 / 过滤框 / 状态 / 宿主 / 结果行 / 实体 / 主题），
/// 位置参数读起来分不清谁是谁，也过不了 clippy 的 `too_many_arguments`。
pub(crate) struct SidePanel<'a, H: 'static> {
    /// 类型目录快照（当前帧的 `types` 克隆；「有几个类型没驱动」由它算）。
    pub(crate) types: &'a [DataSourceType],
    /// 驱动目录快照（判断某类型有没有可用驱动）。
    pub(crate) drivers: &'a [Driver],
    /// 类型列表句柄（尚未建好时为 `None`，此时侧栏只出标题）。
    pub(crate) type_list: Option<&'a Entity<ListState<TypeTreeDelegate<H>>>>,
    /// 暂存列表句柄（同款可空）。
    pub(crate) draft_list: Option<&'a Entity<ListState<DraftListDelegate<H>>>>,
    /// 类型搜索框（`Input` 组件自己持有焦点与光标，渲染只借用句柄）。
    pub(crate) filter: &'a Entity<InputState>,
    /// 对话框状态（导出 / 导入 / 添加草稿这些动作都在它身上）。
    pub(crate) state: &'a Rc<ConnectionDialogState<H>>,
    /// 宿主回调（「安装驱动」要跳插件管理页）。
    pub(crate) shared: &'a Rc<dyn ConnectionDialogHost>,
    /// 结果行（安装 / 导出 / 导入的反馈落在这里）。
    pub(crate) result: &'a Rc<RefCell<Option<ResultLine>>>,
    /// 要 notify 的实体（结果行换文案后重绘）。
    pub(crate) entity: &'a Entity<H>,
    /// 取色。
    pub(crate) theme: &'a Theme,
}

/// 左侧栏：**搜索框（顶） → 暂存列表 → 数据源类型**（2026-11-30 用户口径）。
///
/// 暂存区是列表（固定高度 + 内部滚动），块头动作 = 导入 / 导出 / 添加；
/// 类型区是树（吃剩余高度，分类可折叠），块头动作 = 新增驱动（有缺口时改为安装驱动）。
/// 两块**不画描边**，靠块头 `theme.colors.group_box` / 正文 `theme.colors.list_head` 的底色差
/// 与间距区分边界，内容一直铺到右侧分隔线。
/// 折叠走 `Collapsible`，不手写 `when(!collapsed)`。
/// 几何由 `connection_render_matrix` 与 `staging_list_sits_above_type_tree` 钉住。
///
/// 注意列表的**状态同步不在这里**：它在 `render` 闭包更早的「侧栏类型列表同步」块，
/// 那里能在 `cx.theme()` 之前拿可变借用。本函数只负责摆布局与接动作。
pub(crate) fn side_panel_ui<H: 'static>(p: SidePanel<'_, H>) -> impl IntoElement {
    let SidePanel {
        types,
        drivers,
        type_list,
        draft_list,
        filter,
        state,
        shared,
        result,
        entity,
        theme,
    } = p;
    // 闭包要 move 走这些 Rc / 实体，先在各分支里 clone（`&Rc` 直接 clone 只会得到引用）。
    let state = Rc::clone(state);
    let shared = Rc::clone(shared);
    let result = Rc::clone(result);
    let entity = entity.clone();

    // 两块各自收在自己的区域里、可独立折叠（状态复用对话框现有的分组折叠位）。
    let staging_collapsed = state.section_collapsed("side-staging");
    let types_collapsed = state.section_collapsed("side-types");

    // 无驱动类型的出口只在类型区块头（用户 2026-11-30 口径：区内的「N 个类型暂无驱动」
    // 提示行不要显示，避免侧栏被说明性文字占位；缺口信息放按钮 tooltip）。
    let driverless_count = types
        .iter()
        .filter(|t| t.enabled && !type_has_driver(drivers, &t.id))
        .count();
    let add_driver_label: &'static str = if driverless_count > 0 {
        tr("安装驱动")
    } else {
        tr("新增驱动")
    };
    let add_driver_tooltip = if driverless_count > 0 {
        format!("{driverless_count} 个类型暂无驱动；打开插件管理页安装并启用")
    } else {
        tr("打开插件管理页：新增 / 安装驱动插件").to_string()
    };

    // ---- 区域一：暂存列表的正文（固定高度 + 内部滚动）----
    // 三向显式约束（height / min / max）而不是只给 `h()`：flex 子项的
    // 自动最小尺寸（`min-height:auto`）会按内容撑开，只有显式 min/max 能夹住。
    let staging_body = div()
        .id("conn-staging-scroll")
        // 测试快照：矩阵测试断言「条目再多高度也不增长」（固定高度 + 内部滚动）。
        .test_support()
        .w_full()
        .h(rems(STAGING_H))
        .min_h(rems(STAGING_H))
        .max_h(rems(STAGING_H))
        // 内容区用「列表底色」：块头（group_box）比正文暗一档，
        // 边界全靠底色区分，不描边（用户 2026-11-30 口径）。
        // 块头不用 `muted`：暗色下 muted 比正文亮一大截（会成一条亮头带，且 12px 辅助文字
        // 在 muted 上只有 3.16:1）；`group_box` 明暗两套都比正文暗、辅助文字 4.68 / 5.19 达标。
        .bg(theme.colors.list_head)
        .overflow_hidden()
        .when_some(draft_list, |d, list| d.child(List::new(list)));

    // 块头动作行走 kit 的 `Toolbar`（工具条语义 + 焦点在条内左右巡回），
    // 不再手搓 `h_flex + justify_between`；块头底色/内距仍由块头自己拥有。
    let staging_header = div()
        .w_full()
        // 块头整条独占底色并铺满侧栏宽（不留左右外距），和正文的次底色拉开一档。
        .px_2()
        .py_1()
        .bg(theme.colors.group_box)
        .child(
            Toolbar::new("staging-toolbar")
                .with_size(Size::XSmall)
                .child(
                    Button::new("staging-collapse")
                        .ghost()
                        .with_size(Size::XSmall)
                        .px_0()
                        .icon(if staging_collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .label(tr("暂存列表"))
                        .tooltip(if staging_collapsed {
                            tr("展开暂存列表")
                        } else {
                            tr("收起暂存列表")
                        })
                        .on_click({
                            let state = Rc::clone(&state);
                            let entity = entity.clone();
                            let shared = shared.clone();
                            move |_, _, app| {
                                state.toggle_section("side-staging");
                                entity.update(app, |_, cx| cx.notify());
                                shared.dialog_redraw(app);
                            }
                        }),
                )
                // 弹簧 spacer：折叠按钮 + 标题在左，动作按钮在右（`content` 槽放纯布局元素）。
                .content(div().flex_1())
                .content(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            // 「导入模板」（#5）：读剪贴板 JSON → 校验 → 追加为草稿并选中；
                            // 密码留空（模板不含凭据），导入后提示补填。
                            Button::new("staging-import")
                                .ghost()
                                .label(tr("导入"))
                                .with_size(Size::XSmall)
                                .tooltip(tr("从剪贴板导入模板 JSON（追加为草稿，密码请补填）"))
                                .on_click({
                                    let state = Rc::clone(&state);
                                    let entity = entity.clone();
                                    move |_, window, app| {
                                        let text = app
                                            .read_from_clipboard()
                                            .and_then(|item| item.text().map(|s| s.to_string()))
                                            .unwrap_or_default();
                                        match state.templates_import(&text, window, app) {
                                            Ok(count) => set_result(
                                                &state.result,
                                                ResultLevel::Success,
                                                format!("已导入 {count} 条草稿（密码请补填）"),
                                            ),
                                            Err(e) => set_result(
                                                &state.result,
                                                ResultLevel::Error,
                                                format!("导入失败：{e}"),
                                            ),
                                        }
                                        entity.update(app, |_, cx| cx.notify());
                                    }
                                }),
                        )
                        .child(
                            // 「导出模板」（#5）：未保存且非空的草稿 → 模板 JSON → 剪贴板；
                            // 结果行提示条数。密码不入模板（见 `templates_export` 的过滤规则）。
                            Button::new("staging-export")
                                .ghost()
                                .label(tr("导出"))
                                .with_size(Size::XSmall)
                                .tooltip(tr("导出未保存草稿为模板 JSON（写入剪贴板）"))
                                .on_click({
                                    let state = Rc::clone(&state);
                                    let entity = entity.clone();
                                    move |_, _, app| {
                                        let count = state.templates_export_count();
                                        let json = state.templates_export();
                                        app.write_to_clipboard(
                                            gpui_kit::ClipboardItem::new_string(json),
                                        );
                                        let level = if count > 0 {
                                            ResultLevel::Success
                                        } else {
                                            ResultLevel::Info
                                        };
                                        set_result(
                                            &state.result,
                                            level,
                                            if count > 0 {
                                                format!("已导出 {count} 条草稿为模板（剪贴板）")
                                            } else {
                                                "暂存区没有未保存的草稿可导出".to_string()
                                            },
                                        );
                                        entity.update(app, |_, cx| cx.notify());
                                    }
                                }),
                        )
                        .child(
                            // 「添加草稿」：真按钮（hover / 焦点 / 键盘激活 / tooltip），
                            // 不再是一个可点的文本 div。
                            Button::new("staging-add")
                                .ghost()
                                .icon(IconName::Plus)
                                .label(tr("添加"))
                                .with_size(Size::XSmall)
                                .tooltip(tr("新增一条空草稿（连续配置多个连接）"))
                                .on_click({
                                    let state = Rc::clone(&state);
                                    let shared = shared.clone();
                                    let entity = entity.clone();
                                    move |_, window, app| {
                                        state.staging_add(window, app);
                                        shared.dialog_redraw(app);
                                        entity.update(app, |_, cx| cx.notify());
                                    }
                                }),
                        ),
                ),
        );

    // ---- 区域二：数据源类型树的正文（吃剩余高度；`List` 自带虚拟滚动与空态）----
    let types_body = div()
        .flex_1()
        .min_h_0()
        .w_full()
        .v_flex()
        .bg(theme.colors.list_head)
        .child(
            div()
                .id("conn-type-list")
                // kit 观测：类型列表容器（与列表行同一批 id，供窗口用例/调试定位）。
                .test_support()
                .flex_1()
                .min_h_0()
                .w_full()
                .when_some(type_list, |d, list| {
                    d.child(List::new(list).flex_1().min_h_0())
                }),
        );

    let types_header = div()
        .w_full()
        .px_2()
        .py_1()
        .bg(theme.colors.group_box)
        .child(
            Toolbar::new("types-toolbar")
                .with_size(Size::XSmall)
                .child(
                    Button::new("types-collapse")
                        .ghost()
                        .with_size(Size::XSmall)
                        .px_0()
                        .icon(if types_collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .label(tr("数据源类型"))
                        .tooltip(if types_collapsed {
                            tr("展开数据源类型")
                        } else {
                            tr("收起数据源类型")
                        })
                        .on_click({
                            let state = Rc::clone(&state);
                            let entity = entity.clone();
                            let shared = shared.clone();
                            move |_, _, app| {
                                state.toggle_section("side-types");
                                entity.update(app, |_, cx| cx.notify());
                                shared.dialog_redraw(app);
                            }
                        }),
                )
                .content(div().flex_1())
                .content(
                    // 块头动作的观测锚点随状态换 id：无缺口 = 新增驱动，有缺口 = 安装驱动。
                    // （`Button` 是 RenderOnce，kit 观测不到，只能包一层带 id 的 div。）
                    div()
                        .id(if driverless_count > 0 {
                            "install-driver-entry"
                        } else {
                            "add-driver-entry"
                        })
                        .test_support()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new("add-driver")
                                .ghost()
                                .with_size(Size::XSmall)
                                .icon(IconName::Plus)
                                .label(add_driver_label)
                                .tooltip(add_driver_tooltip)
                                .on_click({
                                    let shared = shared.clone();
                                    let result = result.clone();
                                    let entity = entity.clone();
                                    move |_, window, app| {
                                        if shared.show_plugin_manager(window, app) {
                                            return;
                                        }
                                        // 宿主没挂上回调时别让按钮“点了没反应”。
                                        set_result(
                                            &result,
                                            ResultLevel::Warning,
                                            tr("插件管理页没挂上，暂时无法从这里安装驱动"),
                                        );
                                        entity.update(app, |_, cx| cx.notify());
                                    }
                                }),
                        ),
                ),
        );

    // 区域容器：块头自己一条底色、正文一条次底色，两段上下紧贴——边界只靠底色，
    // 不画描边、不留外距、也不加圆角（圆角会把通栏底色的直边切掉）。
    let region = |id: &'static str,
                  collapsed: bool,
                  header: AnyElement,
                  body: AnyElement,
                  grow: bool|
     -> AnyElement {
        let mut wrapper = div().id(id).test_support().w_full().v_flex();
        if grow {
            wrapper = wrapper.flex_1().min_h_0();
        }
        // 折叠走组件（`Collapsible`）而不是 `when(!collapsed)`：头与内容的分合由组件统一处理，
        // 收起时内容不参与布局，省掉手写的条件分支。
        let mut collapsible = Collapsible::new().open(!collapsed).child(header);
        collapsible = collapsible.content(body);
        if grow {
            collapsible = collapsible.flex_1().min_h_0();
        }
        wrapper.child(collapsible).into_any_element()
    };

    div()
        .id("conn-side-panel")
        // 测试快照：矩阵测试断言侧栏与内容区「同底」（两列等高才谈得上“布局恒定”）。
        .test_support()
        // 宽度不在这里定：左列是可拖动的 `ResizablePanel`（宽由 `conn-body-split` 的
        // `ResizableState` 持有，用户拖动 / 双击复位都改它）。这里只填满自己的面板槽，
        // 拖宽时内部列表与搜索框跟着长——写死宽度会让面板槽与内容对不上。
        .w_full()
        // 与右列同高：行高由外层两列行给定（`helpers::dialog_row_height`），两列各自填满。
        // 侧栏不自己定高——否则类型树条目数会反过来决定对话框高度；
        // `min_h_0` 让内容超出时走内部滚动，而不是把侧栏撞得比行高还高。
        .h_full()
        .min_h_0()
        .v_flex()
        // 搜索框 → 暂存区 → 数据源类型 三段紧贴（0 间隔），只用底色区分层级。
        .gap_0()
        .border_r_1()
        .border_color(theme.colors.border)
        // ---- 搜索框（置顶、通栏；只筛下方的类型树）----
        .child(
            div()
                .id("side-search")
                .test_support()
                .w_full()
                .px_2()
                .pt_2()
                .pb_2()
                .child(
                    Input::new(filter).prefix(
                        lucide("icons/search.svg")
                            .size(rems(crate::ui::ICON_SIZE_SM))
                            .text_color(theme.colors.muted_foreground),
                    ),
                ),
        )
        .child(region(
            "staging-region",
            staging_collapsed,
            staging_header.into_any_element(),
            staging_body.into_any_element(),
            false,
        ))
        .child(region(
            "types-region",
            types_collapsed,
            types_header.into_any_element(),
            types_body.into_any_element(),
            true,
        ))
}

/// 左列可拖范围：下限 `DIALOG_SIDEBAR_MIN_WIDTH`，上限 = **两列行宽的 2/5**。
///
/// `container` 取自 `ResizablePanelGroup` 的实测宽（`ResizableState::container_size()`，
/// 由组每帧 `on_prepaint` 写入）；首帧还没有测量值时按默认宽的 2 倍兜底——默认宽
/// （12.5rem）恰好落在这个范围里，所以第一帧不会被夹变形。
///
/// 上限随行宽变化而不是写死像素：对话框窄到 700px 时 2/5 = 280px，宽到 980px 时 = 392px，
/// 用户拖到的位置由 `ResizableState` 记住，窗口变化后仍受新上限夹住（`size_range` 会
/// 在拖动与布局两侧同时生效）。
pub(crate) fn side_panel_width_range(
    font_size: gpui_kit::Pixels,
    container: gpui_kit::Pixels,
) -> std::ops::Range<gpui_kit::Pixels> {
    let floor = font_size * crate::ui::DIALOG_SIDEBAR_MIN_WIDTH;
    let nominal = font_size * crate::ui::DIALOG_SIDEBAR_WIDTH;
    let measured = container > gpui_kit::Pixels::default();
    let ceiling = if measured {
        container * crate::ui::DIALOG_SIDEBAR_MAX_RATIO
    } else {
        nominal * 2.
    };
    // `Range` 反了会让整个拖动失效（`resize_panel_at_handle` 的 `clamp` 会 panic 在
    // `assert!(start <= end)` 上），所以极窄行时把上限抬到下限。
    // 不用 `.max()`：`Pixels` 是 f32 包装，拿不到 `Ord`。
    let ceiling = if ceiling < floor { floor } else { ceiling };
    floor..ceiling
}

#[cfg(test)]
mod tests {
    // 只引被测函数与常量：`use super::*` 会把整块对话框组件的 glob 展开进测试模块，
    // 命中 rustc 的 `#[test]` 展开递归上限（error: recursion limit reached）。
    use super::side_panel_width_range;
    use crate::ui;
    use gpui_kit::Pixels;

    fn font() -> Pixels {
        Pixels::from(16.)
    }

    /// 2/5 是**行宽的比例**，不是固定像素：行宽变化时上限跟着走。
    #[test]
    fn width_range_caps_at_two_fifths_of_the_row() {
        let wide = side_panel_width_range(font(), Pixels::from(1000.));
        assert_eq!(wide.start, Pixels::from(ui::DIALOG_SIDEBAR_MIN_WIDTH * 16.));
        assert_eq!(wide.end, Pixels::from(400.));

        let narrow = side_panel_width_range(font(), Pixels::from(700.));
        assert_eq!(narrow.end, Pixels::from(280.));

        // 默认宽（12.5rem = 200px）在两种行宽下都落在范围内。
        let nominal = Pixels::from(ui::DIALOG_SIDEBAR_WIDTH * 16.);
        for range in [wide, narrow] {
            assert!(range.start <= nominal && nominal <= range.end, "{range:?}");
        }
    }

    /// 首帧（尚未测量）与极窄行两种边界：范围必须非空，且容得下默认宽。
    #[test]
    fn width_range_survives_unmeasured_and_tiny_containers() {
        let nominal = Pixels::from(ui::DIALOG_SIDEBAR_WIDTH * 16.);

        let unmeasured = side_panel_width_range(font(), Pixels::default());
        assert!(unmeasured.start <= nominal && nominal <= unmeasured.end);

        let tiny = side_panel_width_range(font(), Pixels::from(100.));
        assert_eq!(tiny.start, tiny.end, "上限不得低于下限：{tiny:?}");
        assert_eq!(tiny.start, Pixels::from(ui::DIALOG_SIDEBAR_MIN_WIDTH * 16.));
    }
}
