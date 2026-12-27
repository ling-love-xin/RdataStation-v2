//! 数据对象面板四段的高度分配：**布局事实**用矩形量，不靠肉眼。
//!
//! 口径（2026-12-20/21 拍板）：段头常驻；展开的段吃满剩余高度并自己滚动；
//! 收起的段塌成段头、沉到面板底部。
//!
//! 这里量三件事：
//! 1. 唯一展开的段，其容器高度 = 面板高 - 工具栏 - 状态栏 - 另外三个段头；
//! 2. 收起的段，高度只剩段头（不超过行高）；
//! 3. 最后一段的底边贴住面板底（= 真的沉底，不是"看着像"）。
//!
//! 为什么会写这条：上一版号称改成了草稿箱式分组，实机上四段还是各占一小截、
//! 段头不沉底——只看代码看不出来，只有量矩形能钉住。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::Root;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, TestAppContext, VisualTestContext, Window, div,
};

use rds_workbench::components::data_objects::Group;
use rds_workbench::panels::{DataObjectsTab, Shared};

struct Harness {
    tab: Entity<DataObjectsTab>,
}

impl Harness {
    fn new(cx: &mut Context<Self>) -> Self {
        let shared = Shared::new();
        let tab = cx.new(|cx| DataObjectsTab::new(shared, cx));
        Self { tab }
    }
}

impl Render for Harness {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // 与真实宿主同形：面板外面包一层有确定高度的容器
        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .debug_selector(|| "sections-harness".to_string())
            .child(self.tab.clone())
    }
}

fn open(cx: &mut TestAppContext) -> (&mut VisualTestContext, Entity<Harness>) {
    open_view(cx, Harness::new)
}

/// 把一个 view 挂到挂到 `Root` 上、画两帧（`window.refresh()`：gpui-fast 0.1.17 起
/// 保留子树未被失效时 `draw` 只重放不重算，不刷新会读到上一帧的矩形）。
fn open_view<V: Render + 'static>(
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Context<V>) -> V + 'static,
) -> (&mut VisualTestContext, Entity<V>) {
    cx.update(gpui_kit::init);
    let slot: std::rc::Rc<std::cell::RefCell<Option<Entity<V>>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot_in = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(build);
        *slot_in.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("view 已创建");
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.refresh();
        window.draw(cx).clear(cx);
    });
    (cx, view)
}

fn bounds(cx: &mut VisualTestContext, id: &str) -> Option<(f32, f32)> {
    let id: &'static str = Box::leak(id.to_string().into_boxed_str());
    cx.debug_bounds(id).map(|b| {
        (
            f32::from(b.origin.y),
            f32::from(b.origin.y) + f32::from(b.size.height),
        )
    })
}

fn section(cx: &mut VisualTestContext, group: Group) -> (f32, f32) {
    let id = format!("data-objects-section-box-{}", group.title());
    bounds(cx, &id).unwrap_or_else(|| panic!("{id} 没渲染"))
}

#[gpui_kit::test]
fn expanded_section_takes_the_rest_and_collapsed_ones_sink_to_bottom(_cx: &mut TestAppContext) {
    let (cx, _harness) = open(_cx);

    let (host_top, _host_bottom) = bounds(cx, "sections-harness").expect("harness 有高度");

    let (source_top, source_bottom) = section(cx, Group::Source);
    let (table_top, table_bottom) = section(cx, Group::Table);
    let (file_top, _file_bottom) = section(cx, Group::File);
    let (cloud_top, cloud_bottom) = section(cx, Group::Cloud);

    // 四段竖排、不重叠：源的底 == 表的顶，依次往下
    assert!(source_top >= host_top, "源段不能高过宿主顶");
    assert!(
        (source_bottom - table_top).abs() <= 1.0,
        "源段底({source_bottom})应接上表段顶({table_top})"
    );
    assert!(
        (table_bottom - file_top).abs() <= 1.0,
        "表段底({table_bottom})应接上文件段顶({file_top})"
    );

    // 源段吃满：分配区 = 工具条与状态栏之间的列表区，减去另外三段段头
    let (frame_top, frame_bottom) = bounds(cx, "data-objects-list-frame").expect("列表区有高度");
    let collapsed_total =
        (table_bottom - table_top) + (cloud_top - file_top) + (cloud_bottom - cloud_top);
    let expected = frame_bottom - frame_top - collapsed_total;
    assert!(
        (source_bottom - source_top - expected).abs() <= 2.0,
        "源段应吃满剩余高度：实得 {:.1}，应约 {:.1}（列表区 {:.1}，三段段头合计 {:.1}）",
        source_bottom - source_top,
        expected,
        frame_bottom - frame_top,
        collapsed_total
    );

    // 沉底：最后一段底边贴住列表区底（留 1px 容差给 hairline）
    assert!(
        (frame_bottom - cloud_bottom).abs() <= 2.0,
        "云段底({cloud_bottom})应贴住列表区底({frame_bottom})——收起的三段要沉底"
    );

    // 收起的段只剩段头：高度不该超过一条行高太多（行高 22~32）
    assert!(
        table_bottom - table_top <= 34.0,
        "收起的表段应只剩段头，实得 {:.1}",
        table_bottom - table_top
    );
}

/// 记录一次实测数字：失败信息里能直接看到四段矩形（排查用，不做断言）
#[gpui_kit::test]
fn collapsed_source_stays_on_top_while_the_rest_sink(_cx: &mut TestAppContext) {
    let (cx, harness) = open(_cx);

    // 源段收起，其余三段也收起：源段钉在列表区顶部，表 / 文件 / 云沉到底
    harness.update(cx, |harness, cx| {
        harness.tab.update(cx, |tab, cx| {
            tab.set_collapsed(
                vec![Group::Source, Group::Table, Group::File, Group::Cloud],
                cx,
            )
        });
    });
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.refresh();
        window.draw(cx).clear(cx);
    });

    let (frame_top, frame_bottom) = bounds(cx, "data-objects-list-frame").expect("列表区有高度");
    let (source_top, source_bottom) = section(cx, Group::Source);
    let (table_top, _table_bottom) = section(cx, Group::Table);
    let (cloud_top, cloud_bottom) = section(cx, Group::Cloud);

    assert!(
        (source_top - frame_top).abs() <= 2.0,
        "源段收起时应钉在列表区顶({frame_top})，实得 {source_top}"
    );
    assert!(
        table_top > source_bottom,
        "表段应在源段之后（源底 {source_bottom}，表顶 {table_top}）"
    );
    assert!(
        (frame_bottom - cloud_bottom).abs() <= 2.0,
        "其余段应沉底：云底 {cloud_bottom}，列表区底 {frame_bottom}"
    );
    assert!(
        cloud_top > source_bottom + 40.0,
        "沉底后云段不该紧贴源段（源底 {source_bottom}，云顶 {cloud_top}）"
    );
}

/// 记录一次实测数字：失败信息里能直接看到四段矩形（排查用，不做断言）
#[gpui_kit::test]
fn dump_section_rects(_cx: &mut TestAppContext) {
    let (cx, _harness) = open(_cx);
    for id in [
        "sections-harness",
        "data-objects-list-frame",
        "data-objects-list",
    ] {
        eprintln!("{id} => {:?}", bounds(cx, id));
    }
    for group in Group::ALL {
        let (top, bottom) = section(cx, group);
        eprintln!(
            "[{group:?}] top={top:.1} bottom={bottom:.1} h={:.1}",
            bottom - top
        );
        for (label, id) in [
            (
                "collapsible",
                format!("data-objects-section-collapsible-{}", group.title()),
            ),
            (
                "scroll",
                format!("data-objects-section-scroll-{}", group.title()),
            ),
        ] {
            eprintln!("   {label} => {:?}", bounds(cx, &id));
        }
    }
}

// ---------------------------------------------------------------------------
// 根因锚点（2026-12-21 实机两次打回后，用这两个最小骨架钉死）
//
// 结论：`flex_1()` 只沿父容器的**主轴**分配空间。`div()` 与 `Collapsible` 的 base
// 默认都是**行**方向容器，此时子级 `flex_1` 只长横向，纵向退化成内容高——
// 面板里 `list_frame` 与 `Collapsible` 正是这两个位置，于是段容器全都塌成 22px、
// 四段贴顶、收起段不沉底。
// ---------------------------------------------------------------------------

/// 反例：父容器是裸 `div()`（行方向），子级 `flex_1` 拿不到纵向空间。
struct RowParent;

impl Render for RowParent {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .w_full()
            .h(gpui_kit::px(600.0))
            .child(div().h(gpui_kit::px(100.0)))
            .child(
                // 这里故意不写 `.v_flex()`：就是行容器
                div()
                    .flex_1()
                    .min_h_0()
                    .debug_selector(|| "row-wrap".to_string())
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_h_0()
                            .debug_selector(|| "row-child".to_string())
                            .child(div().h(gpui_kit::px(22.0))),
                    ),
            )
    }
}

#[gpui_kit::test]
fn row_parent_does_not_grow_child(_cx: &mut TestAppContext) {
    let (cx, _v) = open_view(_cx, |_| RowParent);
    let (wrap_top, wrap_bottom) = bounds(cx, "row-wrap").expect("外层吃到 flex_1");
    assert!(
        wrap_bottom - wrap_top > 400.0,
        "前提：行容器自己确实被拉高了，实得 {:.1}",
        wrap_bottom - wrap_top
    );
    let (child_top, child_bottom) = bounds(cx, "row-child").expect("子级渲染");
    assert!(
        (child_bottom - child_top - 22.0).abs() <= 1.0,
        "行容器里的 `flex_1` 子级不会纵向成长（这就是段容器塌成 22px 的原因）：实得 {:.1}",
        child_bottom - child_top
    );
    let _ = child_top;
}

/// 正例：垂直链每环都显式 `.v_flex()`，`flex_1` 才吃满剩余高度。
struct ColumnParent;

impl Render for ColumnParent {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .w_full()
            .h(gpui_kit::px(600.0))
            .child(div().h(gpui_kit::px(100.0)))
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .debug_selector(|| "col-wrap".to_string())
                    .child(
                        div()
                            .v_flex()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .debug_selector(|| "col-child".to_string())
                            .child(div().h(gpui_kit::px(22.0))),
                    ),
            )
    }
}

#[gpui_kit::test]
fn column_chain_grows_child(_cx: &mut TestAppContext) {
    let (cx, _v) = open_view(_cx, |_| ColumnParent);
    let (top, bottom) = bounds(cx, "col-child").expect("子级渲染");
    assert!(
        (bottom - top - 500.0).abs() <= 2.0,
        "列容器里的 `flex_1` 子级应吃满 600-100，实得 {:.1}",
        bottom - top
    );
    let _ = top;
}

/// 干扰项排查：把 `Collapsible` 放进链里，还分不分高？
struct CollapsibleChain;

impl Render for CollapsibleChain {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .w_full()
            .h(gpui_kit::px(600.0))
            .child(div().h(gpui_kit::px(36.0)))
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .debug_selector(|| "cc-list".to_string())
                    .child(
                        div()
                            .v_flex()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .debug_selector(|| "cc-section".to_string())
                            .child(div().flex_none().h(gpui_kit::px(22.0)))
                            .child(
                                gpui_kit::component::collapsible::Collapsible::new()
                                    .open(true)
                                    .v_flex()
                                    .w_full()
                                    .flex_1()
                                    .min_h_0()
                                    .content(
                                        div()
                                            .w_full()
                                            .flex_1()
                                            .min_h_0()
                                            .debug_selector(|| "cc-scroll".to_string())
                                            .overflow_y_scrollbar()
                                            .child(
                                                div()
                                                    .h(gpui_kit::px(22.0))
                                                    .debug_selector(|| "cc-inner".to_string()),
                                            ),
                                    ),
                            ),
                    ),
            )
            .child(div().flex_none().h(gpui_kit::px(24.0)))
    }
}

#[gpui_kit::test]
fn collapsible_chain_grows(_cx: &mut TestAppContext) {
    let (cx, _v) = open_view(_cx, |_| CollapsibleChain);
    let (sec_top, sec_bottom) = bounds(cx, "cc-section").expect("段容器");
    let (scroll_top, scroll_bottom) = bounds(cx, "cc-scroll").expect("滚动内容");
    // 600 - 36(头) - 24(底) = 540 给列表；段内 = 540 - 22(段头) = 518
    assert!(
        (sec_bottom - sec_top - 540.0).abs() <= 2.0,
        "段容器应吃满 540，实得 {:.1}",
        sec_bottom - sec_top
    );
    assert!(
        (scroll_bottom - scroll_top - 518.0).abs() <= 2.0,
        "Collapsible 内容应吃满 518，实得 {:.1}",
        scroll_bottom - scroll_top
    );
}
