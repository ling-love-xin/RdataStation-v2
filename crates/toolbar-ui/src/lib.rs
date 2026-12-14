// 责任: 工具栏自定义面板的通用渲染层 —— 把布局模型投影成「组 / 项」两级行，画成**锚在入口按钮
// 下方的浮层**，并把每次点击折成一次 [`ToolbarOp`] 交回调用方。本 crate 不认识任何具体工具栏或业务视图。
//
// 边界：只依赖 `rds-toolbar-layout`（纯模型）与 gpui-kit。行从哪来、每项画什么图标、操作落到
// 哪个视图，全由调用方注入（[`customize_button`] 的 `rows` / `icon` / `on_op` 三个参数）。
// 本层不校验移动合法性——禁用位一律照模型投影出来的位置摆（灰不灰由投影说）。
//
// 形态（用户 2026-12-09 裁决）：面板是**贴着 ⋯ 按钮往下开的小浮层**，不是从窗口边缘滑出的抽屉。
// 曾经走过两条路，都不再采用：
//   - 右侧 `Sheet`：`Sheet` 只能贴窗口四边、没有 anchor（`vendor/gpui-component/src/sheet.rs`
//     的四条 placement 全是 `*_0()` 贴边），视觉上离按钮很远、还强制撑满一列的整高；
//   - `DropdownMenu`：菜单实体是缓存的，改完可见性后内容会陈旧（旧实现踩过）。
// `Popover` 是唯一能同时满足「锚在按钮上」与「内容每帧按当前布局重算」的容器
// （`content` 回调每帧重跑，`vendor/gpui-component/src/popover.rs:260-273`）。
//
// 尺寸：宽 `width_rems`、高封顶 `max_height_rems`（都按 rem，随界面字号缩放），超出由列表自己滚。
// 封顶是必须的——`Popover` 不像 `Sheet` 那样自带滚动区，不封顶就直接长到视口外被裁。
//
// 竖线不再是一个对象：工具栏渲染在相邻节点之间自动画分隔，面板里没有「分隔符行」，
// 也就不存在「加一条 / 删一条 / 挪一条」——切组用「自此另起一组」「与下一组合并」。

use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton, Toggle};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use toolbar_layout::{
    Edge, Group, GroupId, GroupRender, Item, Layout, Node, NodeRef, Side, Step, ToolbarItem,
};

/// 面板里的一项（组内成员，或不属于任何组的独立项）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowItem<I> {
    /// 目录项
    pub id: I,
    /// 当前可见性
    pub visible: bool,
    /// 不可隐藏（如执行主按钮）：眼睛置灰
    pub fixed: bool,
    /// 该项所在区；`None` = 不摆换区控件（单槽面板，或组内项——组内项不能换区）
    pub side: Option<Side>,
    /// 在同一序列里的下标（组内项数的是组内位置，独立项数的是节点位置）
    pub index: usize,
    /// 同一序列的总长（判「移到最前 / 最后」是否已到位）
    pub count: usize,
}

/// 面板里的一级行
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row<I> {
    /// 组：一级行 + 缩进的成员行
    Group {
        /// 组 id（折叠 / 整组移动 / 切组的键）
        group: GroupId,
        /// 组内第一项（组名与图标取它；组内项被移走也还是它打头）
        head: I,
        /// 当前是否折叠（只管面板里的成员行，不影响工具栏形态）
        collapsed: bool,
        /// 工具栏上这一组怎么画（`render` 才是形态的唯一来源）
        render: GroupRender,
        /// 能不能折叠（可见项 ≥2 才有意义，由调用方判）
        foldable: bool,
        /// 组所在区；`None` = 不摆换区控件
        side: Option<Side>,
        /// 在一级序列里的下标
        index: usize,
        /// 一级序列总长
        count: usize,
        /// 成员（含隐藏项：面板要能把它重新点亮）
        items: Vec<RowItem<I>>,
    },
    /// 独立项：不属于任何组，自己就是一级行
    Item {
        /// 项本身
        item: RowItem<I>,
        /// 在一级序列里的下标
        index: usize,
        /// 一级序列总长
        count: usize,
    },
}

/// 面板发出的一次布局改动
///
/// 语义集中在模型里：加一项操作 = 加一个变体，不改布局自身的规则。渲染侧只按行挂这个枚举，
/// 事件回调统一交回调用方的单一入口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarOp<I> {
    /// 切换某项可见性
    SetVisible {
        /// 目录项
        id: I,
        /// 目标状态
        on: bool,
    },
    /// 切换某组折叠（组 id 是键，组的首项挪走也不漂）
    ToggleCollapsed {
        /// 组 id
        group: GroupId,
    },
    /// 组内项在组内挪一格
    MoveItem {
        /// 项所在组
        group: GroupId,
        /// 目录项
        id: I,
        /// 往前 / 往后
        step: Step,
    },
    /// 组内项跳到组首 / 组尾
    MoveItemTo {
        /// 项所在组
        group: GroupId,
        /// 目录项
        id: I,
        /// 最前 / 最后
        edge: Edge,
    },
    /// 一级节点（组或独立项）挪一格，整组带成员一起走
    MoveNode {
        /// 移动对象
        node: NodeRef<I>,
        /// 往前 / 往后
        step: Step,
    },
    /// 一级节点跳到序列首 / 尾
    MoveNodeTo {
        /// 移动对象
        node: NodeRef<I>,
        /// 最前 / 最后
        edge: Edge,
    },
    /// 换区（左对齐区 ⇄ 右对齐区）：组带着成员一起换，组内项不能单独换
    Flip {
        /// 换区对象
        node: NodeRef<I>,
    },
    /// 在某项之后切一刀，把后面的成员另起一组
    SplitAfter {
        /// 原组
        group: GroupId,
        /// 切点项（它留在原组末尾）
        item: I,
    },
    /// 与下一个节点合并（下一个是组就并进来，是独立项就变成它的成员）
    MergeWithNext {
        /// 发起合并的组
        group: GroupId,
    },
    /// 改某组在工具栏上的画法（下拉组 / 平铺 / 只显首项）
    SetGroupRender {
        /// 组 id
        group: GroupId,
        /// 目标形态
        render: GroupRender,
    },
    /// 回到默认布局
    Reset,
    /// 把当前布局存成"默认"（之后「重置」回到这一份；调用方决定存到哪、失败怎么报）
    SaveAsDefault,
}

/// 面板的 id 与尺寸口径
///
/// `id_prefix` 必须与调用方既有 selector 逐字一致（面板、行与行内控件都由它拼出来），
/// 面板一旦换前缀，按 selector 定位的测试与自动化会静默失效。
#[derive(Debug, Clone, Copy)]
pub struct CustomizeConfig {
    /// 面板与各行的 ElementId 前缀
    pub id_prefix: &'static str,
    /// 入口按钮自己的 ElementId 与 selector（默认等于 `id_prefix`）
    ///
    /// 与 `id_prefix` 分开是因为面板前缀描述"面板长什么样"，入口 selector 却常年在面板之外、
    /// 早已被测试与自动化按名字定位（草稿箱的 `sp-more-trigger`）。两者必须能各自锁定。
    pub entry_selector: &'static str,
    /// 入口按钮的悬停提示
    pub entry_tooltip: &'static str,
    /// 入口按钮的图标（资源路径，如 `icons/ellipsis-vertical.svg`）；`None` = 组件库的 `Ellipsis`
    pub entry_icon: Option<&'static str>,
    /// 面板宽度（rem 倍率，随界面字号缩放；不写像素）
    pub width_rems: f32,
    /// 面板高度上限（rem 倍率）：超过就由列表自己滚
    ///
    /// `Popover` 没有 `Sheet` 那种「占满窗口高度 + 自带滚动区」的托管
    /// （`vendor/gpui-component/src/sheet.rs:236-244`），高度只能自己封顶。
    pub max_height_rems: f32,
    /// 底部「设为默认」按钮的文案；`None` = 该工具栏不提供"存默认"（只回出厂重置）
    pub save_default_label: Option<&'static str>,
    /// 面板是否提供「画法」菜单（下拉组 / 平铺 / 只显首项）
    ///
    /// 只有工具栏**真的按 `render` 分支渲染**时才置 `true`。草稿箱的工具栏把所有按钮平铺在
    /// 左右两个 `ToolbarGroup` 里、不看 `render`，对它就别摆这组开关——摆了点了没反应，
    /// 比不给更糟。
    pub group_render: bool,
}

impl CustomizeConfig {
    /// 拼一个带前缀的 ElementId（面板与外层控件的 id 全走这里，避免各处手写 format）
    fn id(&self, suffix: &str) -> SharedString {
        SharedString::from(format!("{}-{suffix}", self.id_prefix))
    }
}

/// 「组里至少两件可见」才值得折叠
///
/// 折了只剩一件可见、菜单里空无一物，比不给开关更糟。模型不管这层业务判断，
/// 调用方要别的口径（如「只折叠特定族」）就自己传闭包。
pub fn foldable_when_multiple<I: ToolbarItem>(group: &Group<I>, _layout: &Layout<I>) -> bool {
    group.visible_count() >= 2
}

/// 从布局投影出面板的全部行
///
/// 行序与组界一律来自 [`Layout::nodes`]：工具栏渲染与面板共用同一份投影，面板上看到的顺序
/// 就是工具栏上的顺序。
///
/// - `split_sides`：`true` = 两个区都投影、一级行标出所在区（分槽工具栏，如草稿箱）；
///   `false` = 只投影主区、行上不带区（单槽工具栏，如编辑器）。
///
/// 组内成员的 `side` 恒为 `None`：组内项不能单独换区（换区是整组的行为），
/// 面板上也不给它们摆换区控件。
pub fn project_rows<I: ToolbarItem>(
    layout: &Layout<I>,
    split_sides: bool,
    foldable: impl Fn(&Group<I>, &Layout<I>) -> bool,
) -> Vec<Row<I>> {
    let sides: &[Side] = if split_sides {
        &[Side::Primary, Side::Secondary]
    } else {
        &[Side::Primary]
    };
    let mut rows: Vec<Row<I>> = Vec::new();
    for &side in sides {
        let nodes = layout.nodes(side);
        let count = nodes.len();
        let mark = split_sides.then_some(side);
        for (index, node) in nodes.iter().enumerate() {
            match node {
                Node::Item(item) => rows.push(Row::Item {
                    item: row_item(item, mark, index, count),
                    index,
                    count,
                }),
                Node::Group(group) => {
                    // 组恒非空（切组不会产生空组），空组只是坏数据：跳过比画一行空白强。
                    // 组名取**可见首项**：它就是工具栏左半画的那一格；取 `items.first()`
                    // （含隐藏项）会让组首被藏时面板写着 A、工具栏上却是 B。
                    let Some(head) = group
                        .first_visible()
                        .or_else(|| group.items.first().map(|item| item.id))
                    else {
                        continue;
                    };
                    let items: Vec<RowItem<I>> = group
                        .items
                        .iter()
                        .enumerate()
                        .map(|(i, item)| row_item(item, None, i, group.items.len()))
                        .collect();
                    rows.push(Row::Group {
                        group: group.id,
                        head,
                        collapsed: group.collapsed,
                        render: group.render,
                        foldable: foldable(group, layout),
                        side: mark,
                        index,
                        count,
                        items,
                    });
                }
            }
        }
    }
    rows
}

/// 模型里的一项 → 面板行的一项
fn row_item<I: ToolbarItem>(
    item: &Item<I>,
    side: Option<Side>,
    index: usize,
    count: usize,
) -> RowItem<I> {
    RowItem {
        id: item.id,
        visible: item.visible,
        fixed: item.id.fixed_visible(),
        side,
        index,
        count,
    }
}

/// 自定义工具栏的入口按钮：点一下在按钮下方展开面板
///
/// 三个注入点：
/// - `rows`：面板每帧现算行（Popover 的内容回调每帧重跑，布局改了立刻反映）；
/// - `icon`：每项在面板里的图标（模型不依赖图标与主题，那是 ui 的事）；
/// - `on_op`：一次点击的落地（调用方通常转调自己的单一入口方法）。
pub fn customize_button<I, R, C, O>(
    config: CustomizeConfig,
    rows: R,
    icon: C,
    on_op: O,
) -> AnyElement
where
    I: ToolbarItem,
    R: Fn(&App) -> Vec<Row<I>> + Clone + 'static,
    C: Fn(I) -> Option<IconName> + Clone + 'static,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + Clone + 'static,
{
    let trigger = Button::new(SharedString::from(config.entry_selector))
        .ghost()
        .small()
        .icon(match config.entry_icon {
            Some(path) => Icon::empty().path(path),
            None => Icon::new(IconName::Ellipsis),
        })
        .tooltip(config.entry_tooltip)
        .debug_selector(move || config.entry_selector.to_string());
    customize_popover(config, trigger, rows, icon, on_op)
}

/// 把面板挂在**调用方给的按钮**上（入口想换样式就用这个，不必套默认的 ⋯ 图标按钮）
///
/// 锚点是 `Anchor::TopLeft`：弹层从按钮下方展开、与按钮左沿对齐——工具栏贴窗口顶部，
/// 下方才有地方（状态栏那套 `Anchor::BottomLeft` 是向上开，两侧别抄错）。
/// 开合交给组件自己记账：工具栏面板没有互斥对象，不需要像状态栏那样由视图持有
/// `Option<Open>` 这一格。
pub fn customize_popover<I, R, C, O>(
    config: CustomizeConfig,
    trigger: Button,
    rows: R,
    icon: C,
    on_op: O,
) -> AnyElement
where
    I: ToolbarItem,
    R: Fn(&App) -> Vec<Row<I>> + Clone + 'static,
    C: Fn(I) -> Option<IconName> + Clone + 'static,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + Clone + 'static,
{
    Popover::new(config.id("popover"))
        // 触发容器不参与压缩：工具栏右端条目多，flex 收缩会把「⋯」挤到看不见
        .flex_none()
        .anchor(Anchor::TopLeft)
        .overlay_closable(true)
        .trigger(trigger)
        .content(move |_state, _window, cx| panel_body(config, &rows, &icon, &on_op, cx))
        .into_any_element()
}

/// 面板本体：动作栏（计数 + 恢复默认 / 设为默认）+ 两级行列表
///
/// 由 `Popover::content` **每帧**调用（`vendor/gpui-component/src/popover.rs:260-273`），
/// 所以这里只读、不建实体：`rows(cx)` 现算，点击回调拿到的也是调用方的实体句柄。
fn panel_body<I, R, C, O>(
    config: CustomizeConfig,
    rows: &R,
    icon: &C,
    on_op: &O,
    cx: &App,
) -> AnyElement
where
    I: ToolbarItem,
    R: Fn(&App) -> Vec<Row<I>>,
    C: Fn(I) -> Option<IconName>,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + Clone + 'static,
{
    let muted = cx.theme().colors.muted_foreground;
    let model = rows(cx);
    let group_count = model
        .iter()
        .filter(|row| matches!(row, Row::Group { .. }))
        .count();
    let item_count = model
        .iter()
        .map(|row| match row {
            Row::Group { items, .. } => items.len(),
            Row::Item { .. } => 1,
        })
        .sum::<usize>();

    // 动作栏在面板顶部：整份布局的存 / 恢复，与逐行的排布动作分开
    let mut actions = div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_1()
        .child(
            div()
                .flex_1()
                .text_xs()
                .text_color(muted)
                .child(format!("{group_count} 组 · {item_count} 项")),
        )
        .child(reset_button(config, on_op.clone()));
    if let Some(label) = config.save_default_label {
        actions = actions.child(save_default_button(config, on_op.clone(), label));
    }

    let mut list = div()
        .id(config.id("list"))
        .test_support()
        .v_flex()
        .w_full()
        .gap_1();
    for row in model {
        list = list.child(row_view(config, row, icon, on_op, muted));
    }

    div()
        .id(config.id("panel"))
        .test_support()
        .v_flex()
        .w(rems(config.width_rems))
        // 高度封顶 + 列表自己滚：Popover 没有 Sheet 那种「整高 + 托管滚动」
        .max_h(rems(config.max_height_rems))
        .gap_2()
        .child(actions)
        .child(Separator::horizontal())
        .child(
            div()
                // 高度 auto + 封顶（扣掉动作栏、分隔线与两处 gap_2）：根节点是高 auto，
                // 这里用 `flex_1`（flex_basis: 0）会让列表塌成 0 高 —— 面板只剩动作栏。
                .max_h(rems((config.max_height_rems - 4.0).max(8.0)))
                .overflow_y_scrollbar()
                .child(list),
        )
        .into_any_element()
}

/// 面板里的「图标功能」列（定宽 4 / 居中 / muted；没有图标也占位，保证各行文字左缘对齐）
fn icon_cell(icon: Option<IconName>, muted: Hsla) -> AnyElement {
    match icon {
        Some(icon) => div()
            .w_4()
            .h_flex()
            .items_center()
            .justify_center()
            .text_color(muted)
            .child(icon)
            .into_any_element(),
        None => div().w_4().into_any_element(),
    }
}

/// 一行：组行（带成员）或独立项行；点击一律折成一次 [`ToolbarOp`] 交回调用方
fn row_view<I, C, O>(config: CustomizeConfig, row: Row<I>, icon: &C, on_op: &O, muted: Hsla) -> AnyElement
where
    I: ToolbarItem,
    C: Fn(I) -> Option<IconName>,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + Clone + 'static,
{
    match row {
        Row::Group {
            group,
            head,
            collapsed,
            render,
            foldable,
            side,
            index,
            count,
            items,
        } => {
            let visible = items.iter().filter(|item| item.visible).count();
            // 含弹层入口的组不能选下拉：菜单里那三项按这个开关置灰
            let can_split = !items.iter().any(|item| item.id.needs_own_slot());
            let mut header = div()
                .id(config.id(&format!("group-{group}")))
                .test_support()
                .h_flex()
                .items_center()
                .gap_1()
                .child(icon_cell(icon(head), muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_xs()
                        // 组名 + 形态 + 可见成员数：「执行 ·平铺 2/6」一眼看出这组怎么画、有几件在显示
                        .child(format!(
                            "{}  {}{visible}/{}",
                            head.label(),
                            render_hint(render),
                            items.len()
                        )),
                );
            // 折叠只给"真能折出成员"的组：折了只剩一件、菜单空空的组不摆开关
            if foldable {
                header = header.child(
                    Toggle::new(config.id(&format!("fold-{group}")))
                        .icon(if collapsed {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronUp
                        })
                        .checked(collapsed)
                        .tooltip(if collapsed { "展开组" } else { "折叠组" })
                        .on_click({
                            let on_op = on_op.clone();
                            move |_on, window, cx| {
                                on_op(ToolbarOp::ToggleCollapsed { group }, window, cx)
                            }
                        }),
                );
            }
            if let Some(current) = side {
                header = header.child(side_toggle(
                    config,
                    format!("side-group-{group}"),
                    current,
                    NodeRef::Group(group),
                    on_op.clone(),
                ));
            }
            header = header.child(more_button(
                config,
                format!("more-group-{group}"),
                group_menu(
                    config,
                    group,
                    render,
                    can_split,
                    side,
                    index,
                    count,
                    on_op.clone(),
                ),
            ));

            let mut body = div().v_flex().w_full().gap_1().child(header);
            // `collapsed` 只是面板里的收拢；工具栏怎么画由 `render` 决定，两者正交
            if !collapsed {
                // 「只显首项」组里除首项外的行，工具栏上不画：行还在（能改可见性 / 排序），
                // 但文字弱化并注明原因，别让那只"可见"的眼睛看起来像坏了
                let head_only = render == GroupRender::HeadOnly;
                for (index, item) in items.into_iter().enumerate() {
                    body = body.child(item_row(
                        config,
                        group,
                        item,
                        head_only && index > 0,
                        icon,
                        on_op.clone(),
                        muted,
                    ));
                }
            }
            body.into_any_element()
        }
        Row::Item { item, index, count } => {
            // 独立项自己就是一级节点：移动走 MoveNode，换区也归它
            item_row_standalone(config, item, index, count, icon, on_op, muted)
        }
    }
}

/// 组内的一行（缩进一级；只能组内移动，不能换区）
///
/// `dimmed` = 这一行所在组是「只显首项」且它不是首项：工具栏上不画它，行仍可操作。
fn item_row<I, C, O>(
    config: CustomizeConfig,
    group: GroupId,
    item: RowItem<I>,
    dimmed: bool,
    icon: &C,
    on_op: O,
    muted: Hsla,
) -> AnyElement
where
    I: ToolbarItem,
    C: Fn(I) -> Option<IconName>,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + Clone + 'static,
{
    // 单行 + ellipsis：提示拼进同一句，横排子元素会撑破行高
    let label = if dimmed {
        format!("{}（本组只显示首项）", item.id.label())
    } else {
        item.id.label().to_string()
    };
    let text = div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .text_ellipsis()
        .text_xs()
        .child(label);
    let text = if dimmed { text.text_color(muted) } else { text };
    let el = div()
        .id(config.id(&format!("item-{:?}", item.id)))
        .test_support()
        .h_flex()
        .items_center()
        .gap_1()
        .pl_3()
        .child(icon_cell(icon(item.id), muted))
        .child(text)
        .child(eye_toggle(config, item.id, item.visible, item.fixed, on_op.clone()));
    el.child(more_button(
        config,
        format!("more-item-{:?}", item.id),
        item_menu(Some(group), item, on_op),
    ))
    .into_any_element()
}

/// 独立项的一行（不缩进；带换区控件）
fn item_row_standalone<I, C, O>(
    config: CustomizeConfig,
    item: RowItem<I>,
    index: usize,
    count: usize,
    icon: &C,
    on_op: &O,
    muted: Hsla,
) -> AnyElement
where
    I: ToolbarItem,
    C: Fn(I) -> Option<IconName>,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + Clone + 'static,
{
    let item = RowItem {
        index,
        count,
        ..item
    };
    let mut el = div()
        .id(config.id(&format!("node-{:?}", item.id)))
        .test_support()
        .h_flex()
        .items_center()
        .gap_1()
        .child(icon_cell(icon(item.id), muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .text_xs()
                .child(item.id.label()),
        )
        .child(eye_toggle(
            config,
            item.id,
            item.visible,
            item.fixed,
            on_op.clone(),
        ));
    if let Some(current) = item.side {
        el = el.child(side_toggle(
            config,
            format!("side-{:?}", item.id),
            current,
            NodeRef::Item(item.id),
            on_op.clone(),
        ));
    }
    el.child(more_button(
        config,
        format!("more-node-{:?}", item.id),
        item_menu(None, item, on_op.clone()),
    ))
    .into_any_element()
}

/// 眼睛：开 = 显示、闭 = 隐藏（不可隐藏项置灰，模型也会拒）
fn eye_toggle<I, O>(config: CustomizeConfig, id: I, visible: bool, fixed: bool, on_op: O) -> Toggle
where
    I: ToolbarItem,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + 'static,
{
    Toggle::new(config.id(&format!("vis-{id:?}")))
        .icon(if visible {
            IconName::Eye
        } else {
            IconName::EyeOff
        })
        .checked(visible)
        .disabled(fixed)
        .tooltip(if fixed {
            "这一项始终显示"
        } else if visible {
            "隐藏"
        } else {
            "显示"
        })
        .on_click(move |on, window, cx| on_op(ToolbarOp::SetVisible { id, on: *on }, window, cx))
}

/// 换区：一格循环（在左 → 换到右侧区；在右 → 换到左侧区）
///
/// 图标画「当前所在区」而不是「点一下会去哪」——和眼睛同构：控件显示的是状态，不是动作。
fn side_toggle<I, O>(
    config: CustomizeConfig,
    suffix: String,
    current: Side,
    node: NodeRef<I>,
    on_op: O,
) -> Toggle
where
    I: ToolbarItem,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + 'static,
{
    let (icon, tip) = match current {
        Side::Primary => (IconName::PanelLeft, "换到右侧区"),
        Side::Secondary => (IconName::PanelRight, "换到左侧区"),
    };
    Toggle::new(config.id(&suffix))
        .icon(icon)
        .checked(false)
        .tooltip(tip)
        .on_click(move |_on, window, cx| on_op(ToolbarOp::Flip { node }, window, cx))
}

/// 行尾「⋯」：左半是图标按钮，右半只画 caret（组件自带的两半共享尺寸与 hover）
fn more_button(
    config: CustomizeConfig,
    suffix: String,
    menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> DropdownButton {
    DropdownButton::new(config.id(&format!("menu-{suffix}")))
        .button(
            Button::new(config.id(&suffix))
                .ghost()
                .xsmall()
                .icon(IconName::Ellipsis),
        )
        .menu_accessibility_label("更多排布动作")
        .dropdown_menu(menu)
}

/// 独立项 / 组内项的排布菜单
///
/// 组内项：往前 / 往后 / 移到最前 / 移到最后 + 自此另起一组（不跨区）。
/// 独立项：往前 / 往后 / 移到最前 / 移到最后 + 换区。
fn item_menu<I, O>(
    group: Option<GroupId>,
    item: RowItem<I>,
    on_op: O,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static
where
    I: ToolbarItem,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + Clone + 'static,
{
    let first = item.index == 0;
    let last = item.index + 1 >= item.count;
    move |menu, _window, _cx| {
        let mut menu = menu;
        match group {
            Some(group) => {
                menu = menu
                    .item(
                        PopupMenuItem::new("往前")
                            .disabled(first)
                            .on_click(dispatch(
                                &on_op,
                                ToolbarOp::MoveItem {
                                    group,
                                    id: item.id,
                                    step: Step::Prev,
                                },
                            )),
                    )
                    .item(
                        PopupMenuItem::new("往后")
                            .disabled(last)
                            .on_click(dispatch(
                                &on_op,
                                ToolbarOp::MoveItem {
                                    group,
                                    id: item.id,
                                    step: Step::Next,
                                },
                            )),
                    )
                    .item(
                        PopupMenuItem::new("移到最前")
                            .disabled(first)
                            .on_click(dispatch(
                                &on_op,
                                ToolbarOp::MoveItemTo {
                                    group,
                                    id: item.id,
                                    edge: Edge::First,
                                },
                            )),
                    )
                    .item(
                        PopupMenuItem::new("移到最后")
                            .disabled(last)
                            .on_click(dispatch(
                                &on_op,
                                ToolbarOp::MoveItemTo {
                                    group,
                                    id: item.id,
                                    edge: Edge::Last,
                                },
                            )),
                    )
                    .item(PopupMenuItem::Separator)
                    .item(
                        PopupMenuItem::new("自此另起一组")
                            .disabled(last)
                            .on_click(dispatch(
                                &on_op,
                                ToolbarOp::SplitAfter {
                                    group,
                                    item: item.id,
                                },
                            )),
                    );
            }
            None => {
                let node = NodeRef::Item(item.id);
                menu = menu
                    .item(
                        PopupMenuItem::new("往前")
                            .disabled(first)
                            .on_click(dispatch(
                                &on_op,
                                ToolbarOp::MoveNode {
                                    node,
                                    step: Step::Prev,
                                },
                            )),
                    )
                    .item(
                        PopupMenuItem::new("往后")
                            .disabled(last)
                            .on_click(dispatch(
                                &on_op,
                                ToolbarOp::MoveNode {
                                    node,
                                    step: Step::Next,
                                },
                            )),
                    )
                    .item(
                        PopupMenuItem::new("移到最前")
                            .disabled(first)
                            .on_click(dispatch(
                                &on_op,
                                ToolbarOp::MoveNodeTo {
                                    node,
                                    edge: Edge::First,
                                },
                            )),
                    )
                    .item(
                        PopupMenuItem::new("移到最后")
                            .disabled(last)
                            .on_click(dispatch(
                                &on_op,
                                ToolbarOp::MoveNodeTo {
                                    node,
                                    edge: Edge::Last,
                                },
                            )),
                    );
                if let Some(current) = item.side {
                    menu = menu.item(PopupMenuItem::Separator).item(
                        PopupMenuItem::new(flip_label(current)).on_click(dispatch(
                            &on_op,
                            ToolbarOp::Flip { node },
                        )),
                    );
                }
            }
        }
        menu
    }
}

/// 组的排布菜单：整组移动 / 画法 / 与下一组合并 / 换区
#[allow(clippy::too_many_arguments)]
fn group_menu<I, O>(
    config: CustomizeConfig,
    group: GroupId,
    render: GroupRender,
    can_split: bool,
    side: Option<Side>,
    index: usize,
    count: usize,
    on_op: O,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static
where
    I: ToolbarItem,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + Clone + 'static,
{
    let first = index == 0;
    let last = index + 1 >= count;
    let node = NodeRef::Group(group);
    move |menu, _window, _cx| {
        let mut menu = menu
            .item(
                PopupMenuItem::new("往前")
                    .disabled(first)
                    .on_click(dispatch(
                        &on_op,
                        ToolbarOp::MoveNode {
                            node,
                            step: Step::Prev,
                        },
                    )),
            )
            .item(
                PopupMenuItem::new("往后")
                    .disabled(last)
                    .on_click(dispatch(
                        &on_op,
                        ToolbarOp::MoveNode {
                            node,
                            step: Step::Next,
                        },
                    )),
            )
            .item(
                PopupMenuItem::new("移到最前")
                    .disabled(first)
                    .on_click(dispatch(
                        &on_op,
                        ToolbarOp::MoveNodeTo {
                            node,
                            edge: Edge::First,
                        },
                    )),
            )
            .item(
                PopupMenuItem::new("移到最后")
                    .disabled(last)
                    .on_click(dispatch(
                        &on_op,
                        ToolbarOp::MoveNodeTo {
                            node,
                            edge: Edge::Last,
                        },
                    )),
            )
            .item(PopupMenuItem::Separator);
        // 画法三项只在"工具栏真的读 render"时摆：当前形态打勾并禁用（再点一次没有意义）；
        // 组里含弹层入口时"下拉组"不可选（▾ 装不下控件，切过去就是死项）
        if config.group_render {
            menu = menu
                .item(render_menu_item(
                    render,
                    GroupRender::Split,
                    group,
                    &on_op,
                    !can_split,
                ))
                .item(render_menu_item(
                    render,
                    GroupRender::Flat,
                    group,
                    &on_op,
                    false,
                ))
                .item(render_menu_item(
                    render,
                    GroupRender::HeadOnly,
                    group,
                    &on_op,
                    false,
                ))
                .item(PopupMenuItem::Separator);
        }
        menu = menu.item(
            PopupMenuItem::new("与下一组合并")
                .disabled(last)
                .on_click(dispatch(&on_op, ToolbarOp::MergeWithNext { group })),
        );
        if let Some(current) = side {
            menu = menu.item(PopupMenuItem::Separator).item(
                PopupMenuItem::new(flip_label(current))
                    .on_click(dispatch(&on_op, ToolbarOp::Flip { node })),
            );
        }
        menu
    }
}

/// 画法菜单的一项：当前形态打勾并禁用（再点一次没有意义）；`blocked` = 这一组选不了该形态
///
/// `PopupMenuItem` 没有 tooltip 槽位，所以"为什么点不了"只能写进文案。
fn render_menu_item<I, O>(
    current: GroupRender,
    value: GroupRender,
    group: GroupId,
    on_op: &O,
    blocked: bool,
) -> PopupMenuItem
where
    I: ToolbarItem,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + Clone + 'static,
{
    let checked = current == value;
    let label = if blocked {
        format!("{}（含弹层入口，只能平铺）", value.label())
    } else {
        value.label().to_string()
    };
    PopupMenuItem::new(label)
        .checked(checked)
        .disabled(checked || blocked)
        .on_click(dispatch(
            on_op,
            ToolbarOp::SetGroupRender { group, render: value },
        ))
}

/// 组头上标出非默认画法（下拉组是默认，不加噪声）
fn render_hint(render: GroupRender) -> &'static str {
    match render {
        GroupRender::Split => "",
        GroupRender::Flat => "·平铺 ",
        GroupRender::HeadOnly => "·首项 ",
    }
}

/// 换区菜单项文案：说"去哪"，不重复控件那一侧的状态
fn flip_label(current: Side) -> &'static str {
    match current {
        Side::Primary => "换到右侧区",
        Side::Secondary => "换到左侧区",
    }
}

/// 把一次操作折成菜单项的回调（`PopupMenu` 的 handler 要 `Fn(&ClickEvent, &mut Window, &mut App)`）
fn dispatch<I, O>(
    on_op: &O,
    op: ToolbarOp<I>,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static
where
    I: ToolbarItem,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + Clone + 'static,
{
    let on_op = on_op.clone();
    move |_, window, cx| on_op(op, window, cx)
}

/// 动作栏的「恢复默认」
fn reset_button<I, O>(config: CustomizeConfig, on_op: O) -> Button
where
    I: ToolbarItem,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + 'static,
{
    Button::new(config.id("reset"))
        .ghost()
        .small()
        .icon(IconName::RotateCcw)
        .label("恢复默认")
        .on_click(move |_, window, cx| on_op(ToolbarOp::Reset, window, cx))
}

/// 动作栏的「设为默认」（把当前布局存成重置目标；存不存得下由调用方负责）
fn save_default_button<I, O>(config: CustomizeConfig, on_op: O, label: &'static str) -> Button
where
    I: ToolbarItem,
    O: Fn(ToolbarOp<I>, &mut Window, &mut App) + 'static,
{
    Button::new(config.id("save-default"))
        .ghost()
        .small()
        .icon(IconName::Check)
        .label(label)
        .on_click(move |_, window, cx| on_op(ToolbarOp::SaveAsDefault, window, cx))
}

#[cfg(test)]
mod tests {
    // 安全模式：不通配导入（`use gpui_kit::*` 会把 gpui 的 `test` 宏带进作用域）。
    use super::{CustomizeConfig, Row, foldable_when_multiple, project_rows};
    use toolbar_layout::{GroupRender, Layout, NodeRef, Side, Step, ToolbarItem};

    /// 投影用的小目录：两组成员 + 一项独立，够覆盖「单槽 / 分槽 / 组内项不换区」三件事。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Demo {
        A,
        B,
        C,
        D,
    }

    impl ToolbarItem for Demo {
        fn all() -> &'static [Self] {
            &[Self::A, Self::B, Self::C, Self::D]
        }

        fn code(self) -> &'static str {
            match self {
                Self::A => "a",
                Self::B => "b",
                Self::C => "c",
                Self::D => "d",
            }
        }

        fn from_code(name: &str) -> Option<Self> {
            Some(match name {
                "a" => Self::A,
                "b" => Self::B,
                "c" => Self::C,
                "d" => Self::D,
                _ => return None,
            })
        }

        fn label(self) -> &'static str {
            self.code()
        }

        fn visible_by_default(self) -> bool {
            true
        }

        fn fixed_visible(self) -> bool {
            false
        }

        fn default_groups() -> &'static [&'static [Self]] {
            &[&[Self::A, Self::B], &[Self::C, Self::D]]
        }
    }

    fn config(prefix: &'static str, save_default_label: Option<&'static str>) -> CustomizeConfig {
        CustomizeConfig {
            id_prefix: prefix,
            entry_selector: prefix,
            entry_tooltip: "自定义工具栏",
            entry_icon: None,
            width_rems: 22.0,
            max_height_rems: 24.0,
            save_default_label,
            group_render: true,
        }
    }

    #[test]
    fn ids_are_prefixed_from_one_place() {
        // 面板 / 行 / 行内控件的 id 全由前缀拼出：一旦某处手写 format，selector 就会漂移。
        let config = config("demo-toolbar-customize", None);
        assert_eq!(config.id("panel").as_ref(), "demo-toolbar-customize-panel");
        assert_eq!(
            config.id("list").as_ref(),
            "demo-toolbar-customize-list"
        );
        assert_eq!(
            config.id("menu-more-item-Demo").as_ref(),
            "demo-toolbar-customize-menu-more-item-Demo"
        );
    }

    #[test]
    fn distinct_panels_never_share_control_ids() {
        // 编辑器与草稿箱各有一个面板：前缀不同 → 行内开关/菜单的 id 也不会撞。
        let a = config("editor-toolbar-customize", Some("设为默认"));
        let b = config("scratchpad-toolbar-customize", None);
        assert_ne!(a.id("vis-Save"), b.id("vis-Save"));
        assert_eq!(
            a.id("save-default").as_ref(),
            "editor-toolbar-customize-save-default"
        );
    }

    #[test]
    fn a_single_slot_layout_projects_two_level_rows() {
        // 单槽（编辑器）：两组 + 四名成员，一级行只有组，成员挂在组里。
        let layout = Layout::<Demo>::default_layout();
        let rows = project_rows(&layout, false, foldable_when_multiple);
        assert_eq!(rows.len(), 2, "一级行只有两个组（成员不单独成行）");
        let heads: Vec<Demo> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Group { head, .. } => Some(*head),
                Row::Item { .. } => None,
            })
            .collect();
        assert_eq!(heads, vec![Demo::A, Demo::C]);
        let members: Vec<usize> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Group { items, .. } => Some(items.len()),
                Row::Item { .. } => None,
            })
            .collect();
        assert_eq!(members, vec![2, 2], "每组两名成员");
        assert!(
            rows.iter().all(|row| match row {
                Row::Item { item, .. } => item.side.is_none(),
                Row::Group { side, items, .. } => {
                    side.is_none() && items.iter().all(|item| item.side.is_none())
                }
            }),
            "单槽面板不标区（否则行上会多出换区控件）"
        );
    }

    #[test]
    fn members_never_get_a_side_even_on_a_split_panel() {
        // 分槽（草稿箱）：组能换区，组内成员不能——换区是整组的行为。
        let mut layout = Layout::<Demo>::default_layout();
        let second_group = match layout.nodes(Side::Primary)[1].node_ref() {
            NodeRef::Group(id) => id,
            NodeRef::Item(_) => panic!("默认布局第二节点是组"),
        };
        assert!(layout.flip_side(NodeRef::Group(second_group)));
        let rows = project_rows(&layout, true, foldable_when_multiple);

        let mut placed: Vec<(Option<Side>, Demo)> = Vec::new();
        for row in rows {
            match row {
                Row::Group {
                    side,
                    head,
                    items,
                    ..
                } => {
                    assert!(
                        items.iter().all(|item| item.side.is_none()),
                        "组内成员永不带区"
                    );
                    placed.push((side, head));
                }
                Row::Item { .. } => panic!("本例没有独立项"),
            }
        }
        // 主区在前、副区在后：换区的组排在后面
        assert_eq!(
            placed,
            vec![
                (Some(Side::Primary), Demo::A),
                (Some(Side::Secondary), Demo::C)
            ]
        );
        assert_eq!(layout.nodes(Side::Secondary).len(), 1, "一组已换到右区");
    }

    #[test]
    fn a_group_reports_its_visible_count_and_position() {
        let mut layout = Layout::<Demo>::default_layout();
        assert!(layout.set_visible(Demo::B, false));
        let rows = project_rows(&layout, false, foldable_when_multiple);
        let Row::Group {
            items,
            index,
            count,
            foldable,
            collapsed,
            ..
        } = &rows[0]
        else {
            panic!("第一行必是组")
        };
        assert_eq!((*index, *count), (0, 2), "首组 / 共两组");
        assert_eq!(
            items.iter().filter(|item| item.visible).count(),
            1,
            "隐藏项仍在成员列表里，只是不计入可见数"
        );
        assert!(!foldable, "只剩一件可见，折了没内容：不给折叠开关");
        assert!(!collapsed);
    }

    #[test]
    fn moving_an_item_is_visible_in_the_projection() {
        let mut layout = Layout::<Demo>::default_layout();
        let group = match layout.nodes(Side::Primary)[0].node_ref() {
            NodeRef::Group(id) => id,
            NodeRef::Item(_) => panic!("首节点是组"),
        };
        assert!(layout.move_item(group, Demo::B, Step::Prev));
        let rows = project_rows(&layout, false, foldable_when_multiple);
        let Row::Group { items, head, .. } = &rows[0] else {
            panic!("第一行必是组")
        };
        assert_eq!(*head, Demo::B, "组首项换了，组名跟着变");
        let order: Vec<Demo> = items.iter().map(|item| item.id).collect();
        assert_eq!(order, vec![Demo::B, Demo::A]);
        assert_eq!(items[0].index, 0, "组内下标是移动后的位置");
    }

    #[test]
    fn a_group_exposes_how_it_is_drawn_on_the_toolbar() {
        // 面板上排的"画法"必须就是工具栏上的画法：同一个 `render` 从布局投影到行
        let mut layout = Layout::<Demo>::default_layout();
        let rows = project_rows(&layout, false, foldable_when_multiple);
        let Row::Group { render, .. } = &rows[0] else {
            panic!("第一行必是组")
        };
        assert_eq!(*render, GroupRender::Split, "出厂是下拉组");

        let group = match layout.nodes(Side::Primary)[0].node_ref() {
            NodeRef::Group(id) => id,
            NodeRef::Item(_) => panic!("首节点是组"),
        };
        assert!(layout.set_group_render(group, GroupRender::Flat));
        let rows = project_rows(&layout, false, foldable_when_multiple);
        let Row::Group { render, .. } = &rows[0] else {
            panic!("第一行必是组")
        };
        assert_eq!(*render, GroupRender::Flat, "改完立刻反映到面板行");
    }
}