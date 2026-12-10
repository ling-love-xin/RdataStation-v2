//! 工具栏：⋯ 更多设置、左右分组分离、动作条自然宽、最窄侧栏容量天花板、按钮目录。
//!

use gpui_kit::{Pixels, TestAppContext};
use gpui_kit::{
    AppContext as _, px,
};

use super::super::ToolbarButtonKey;
use super::support::*;
use crate::ScratchpadView;
use crate::scratchpad_view::scratchpad_jobs;
use crate::scratchpad_view::scratchpad_toolbar;

/// 工具栏 ⋯ 更多设置（2026-10-11 原型 644-658 对齐）：按钮可显示/隐藏、可重置默认布局。
/// 元素级断言（用户裁定的对齐验证方式）：左右分组挂 `debug_selector` 锚点，用几何宽度
/// 区分「按钮还在渲染」（宽 > 0）与「被 ⋯ 菜单隐藏后不再渲染」（空组宽归 0）。
#[gpui_kit::test]
fn toolbar_more_toggles_visibility_and_reset(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let root = panel_root("k38_more");
    let host = host_with(Some(root.clone()), false);
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    // 注入模块根加载成功（普通视图渲染前置；与 align 测试同一回填路径）。
    let seq = scratchpad_jobs::enqueue_root_load(&root, vec![]);
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.apply_scratchpad_loads(vec![panel_load(seq, vec![])], cx);
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let default_w = cx
        .debug_bounds("sp-toolbar-left")
        .expect("左分组必须渲染（⋯ 菜单锚点）")
        .size
        .width;
    assert!(
        default_w > Pixels::ZERO,
        "默认左侧 6 个入口应全部渲染（宽 > 0），实测 {default_w:?}"
    );

    // 模拟面板上逐项关掉左侧 6 个入口（与面板行 `SetVisible{on:false}` 同一落点：
    // 布局是唯一真相，`set_visible` 改的就是它；行上的开关由 `apply_toolbar_op` 转进来）。
    cx.update(|_w, cx| {
        panel.update(cx, |view, cx| {
            for key in [
                ToolbarButtonKey::Search,
                ToolbarButtonKey::NewFile,
                ToolbarButtonKey::NewFolder,
                ToolbarButtonKey::Import,
                ToolbarButtonKey::Open,
                ToolbarButtonKey::Reference,
            ] {
                view.scratchpad
                    .borrow_mut()
                    .toolbar
                    .set_visible(key, false);
            }
            cx.notify();
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let hidden_w = cx
        .debug_bounds("sp-toolbar-left")
        .expect("左分组必须渲染（⋯ 菜单锚点）")
        .size
        .width;
    assert_eq!(
        hidden_w,
        Pixels::ZERO,
        "隐藏左侧全部入口后左分组应为空（宽归 0），实测 {hidden_w:?}"
    );

    // 重置为出厂布局（面板「重置」= `ToolbarOp::Reset`）：全部恢复显示 + 回默认分槽。
    cx.update(|_w, cx| {
        panel.update(cx, |view, cx| {
            view.scratchpad.borrow_mut().toolbar = scratchpad_toolbar::factory_layout();
            cx.notify();
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let reset_w = cx
        .debug_bounds("sp-toolbar-left")
        .expect("左分组必须渲染（⋯ 菜单锚点）")
        .size
        .width;
    assert_eq!(
        reset_w, default_w,
        "重置后左分组宽度应回到默认（{default_w:?}），实测 {reset_w:?}"
    );

    // 位置左/右切换（2026-10-11 接线）：把「排序」（默认右组）挪到左组 →
    // 右组宽度收窄、左组宽度增宽（排序按钮从右迁到左）。
    let right_default_w = cx
        .debug_bounds("sp-toolbar-right")
        .expect("右分组必须渲染（⋯ 锚点）")
        .size
        .width;
    cx.update(|_w, cx| {
        panel.update(cx, |view, cx| {
            let mut layout = view.scratchpad.borrow().toolbar.clone();
            // 组是换区单位：搬「排序 / 刷新」所在的那一组回主区
            let group = layout
                .group_of_item(ToolbarButtonKey::Sort)
                .map(|(group, _)| group)
                .expect("排序项属于副区那一组");
            assert!(layout.flip_side(toolbar_layout::NodeRef::Group(group)));
            view.scratchpad.borrow_mut().toolbar = layout;
            cx.notify();
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let moved_left_w = cx
        .debug_bounds("sp-toolbar-left")
        .expect("左分组必须渲染（⋯ 菜单锚点）")
        .size
        .width;
    let moved_right_w = cx
        .debug_bounds("sp-toolbar-right")
        .expect("右分组必须渲染（⋯ 锚点）")
        .size
        .width;
    assert!(
        moved_left_w > default_w,
        "排序挪到左组后左分组应变宽（{default_w:?} → {moved_left_w:?}）"
    );
    assert!(
        moved_right_w < right_default_w,
        "排序离开右组后右分组应变窄（{right_default_w:?} → {moved_right_w:?}）"
    );

    // 副区搬空后右槽宽度自然为 0（组是换区单位，整组搬走后那一槽没有按钮）；
    // 但 ⋯ 入口挂在工具栏自己的右槽上，必须仍然渲染 —— 否则藏光/搬空后再也调不回来。
    let more_w = cx
        .debug_bounds("sp-more-trigger")
        .expect("⋯ 入口必须渲染")
        .size
        .width;
    assert!(
        more_w > Pixels::ZERO,
        "副区搬空后 ⋯ 入口仍须可点，实测 {more_w:?}"
    );
}

/// 工具栏左右分组分离回归（2026-11-24 用户目视反馈①）：`Toolbar` 曾被包进
/// `h_flex` 行——flex 子元素按内容收缩不铺满，中间弹簧恒 0 宽，左右两组贴在
/// 一起（⋯ 菜单的「放在左/右」因此看不出效果，面板拉伸也不重排）。修复 = 外层
/// div 改 block 布局 + `Toolbar::h_full()`（与数据导航面板头同一写法），弹簧
/// 生效后两组分居两端。断言：右组左缘与左组右缘的间距远大于组内 gap（4px）。
#[gpui_kit::test]
fn toolbar_left_and_right_groups_split_at_panel_edges(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let root = panel_root("k39_split");
    let host = host_with(Some(root.clone()), false);
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    // 注入模块根加载成功（普通视图渲染前置；与 more 测试同一回填路径）。
    let seq = scratchpad_jobs::enqueue_root_load(&root, vec![]);
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.apply_scratchpad_loads(vec![panel_load(seq, vec![])], cx);
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let left = cx
        .debug_bounds("sp-toolbar-left")
        .expect("左分组必须渲染（⋯ 菜单锚点）");
    let right = cx
        .debug_bounds("sp-toolbar-right")
        .expect("右分组必须渲染（⋯ 锚点）");
    let gap = (right.origin.x - (left.origin.x + left.size.width)).as_f32();
    assert!(
        gap > 16.0,
        "左右两组应被中间弹簧分居两端（间距 > 16px，实测 {gap}px）；\
         若只剩组内 gap 量级（≤ 4px），说明 Toolbar 没铺满面板宽——弹簧没拿到空间，\
         「放在左/右」切换在视觉上也不会生效"
    );
}

/// 动作条在侧栏各档宽度下都必须按**自然宽**排开（不被压缩、不叠压、不出界）。
///
/// 为什么要这个测试：草稿箱动作条现在 6 左 + 2 右 + ⋯（9 枚）。布局**不压缩按钮**——
/// 空间不够时左右两组直接叠在一起（按钮还在、bounds 还有值，只是互相压住），肉眼才发现。
/// 实测边界：9 枚在 240px 会叠 4px（左组右缘 156 > 右组左缘 152），16rem = 256px 才有余量，
/// 所以 `LEFT_DOCK_MIN` 定在 16rem；再加按钮必须先抬这个下限。
#[gpui_kit::test]
fn toolbar_action_row_keeps_natural_width(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // 256 = workbench_shell::ui::LEFT_DOCK_MIN（16rem）× 16px；320 = LEFT_DOCK_WIDTH（20rem）；
    // 600 = 对照容器（远宽于自然内容）。
    const NARROWEST: f32 = 256.0;
    const DEFAULT: f32 = 320.0;
    const WIDE: f32 = 600.0;

    let measure = |cx: &mut TestAppContext, width: f32, tag: &str| {
        let root = panel_root(tag);
        let host = host_with(Some(root.clone()), false);
        let (holder, cx2) = {
            let host = host.clone();
            cx.add_window_view(move |_window, cx| {
                let panel = cx.new(|cx| ScratchpadView::new(host.clone(), cx));
                WidthHarness { panel, width }
            })
        };
        let seq = scratchpad_jobs::enqueue_root_load(&root, vec![]);
        cx2.update(|_window, cx| {
            holder.update(cx, |h, cx| {
                h.panel.update(cx, |view, cx| {
                    view.apply_scratchpad_loads(vec![panel_load(seq, vec![])], cx);
                });
            });
        });
        cx2.update(|window, cx| window.draw(cx).clear(cx));
        let left = cx2.debug_bounds("sp-toolbar-left").expect("左分组必须渲染");
        let right = cx2.debug_bounds("sp-toolbar-right").expect("右分组必须渲染");
        (
            left.size.width,
            left.origin.x + left.size.width,
            right.size.width,
            right.origin.x,
            right.origin.x + right.size.width,
        )
    };

    let (w_wide, _, rw_wide, _, _) = measure(cx, WIDE, "k39_wide");
    let (w_default, left_end_default, rw_default, right_start_default, right_end_default) =
        measure(cx, DEFAULT, "k39_default");
    let (w_narrow, left_end_narrow, rw_narrow, right_start_narrow, right_end_narrow) =
        measure(cx, NARROWEST, "k39_narrow");

    // ① 默认侧栏宽（320）下与"空间绝对充足"的 600 宽同宽 → 动作条没被压缩。
    assert_eq!(
        (w_default, rw_default),
        (w_wide, rw_wide),
        "默认宽下动作条不得被压缩（左 {w_default:?}/{w_wide:?}、右 {rw_default:?}/{rw_wide:?}）"
    );
    // ② 最窄档（240）下仍然同宽 → 9 枚按钮在最窄侧栏里仍按自然宽排开。
    assert_eq!(
        (w_narrow, rw_narrow),
        (w_wide, rw_wide),
        "最窄侧栏（{NARROWEST}px）下动作条不得被压缩（左 {w_narrow:?}/{w_wide:?}、\
         右 {rw_narrow:?}/{rw_wide:?}）"
    );
    // ③ 左右两组不得相交：这是"再加一枚按钮就挤"的唯一可测信号——布局不会压缩按钮，
    //    空间不够时两组直接叠在一起（按钮还在、bounds 还有值，只是互相压住）。
    assert!(
        left_end_default <= right_start_default,
        "默认宽下左右两组叠压：左组右缘 {left_end_default:?} > 右组左缘 {right_start_default:?}"
    );
    assert!(
        left_end_narrow <= right_start_narrow,
        "最窄侧栏（{NARROWEST}px）下左右两组叠压：左组右缘 {left_end_narrow:?} > \
         右组左缘 {right_start_narrow:?}（动作条已经没有余量，加按钮前先抬 LEFT_DOCK_MIN）"
    );
    // ④ 右组必须整块落在面板内（丢出可视区的按钮"还在"但点不到）。
    assert!(
        right_end_default <= px(DEFAULT) && right_end_narrow <= px(NARROWEST),
        "右组越界：默认宽右缘 {right_end_default:?}（限 {DEFAULT}）、最窄右缘 \
         {right_end_narrow:?}（限 {NARROWEST}）"
    );
}

/// W4 的复现口径（2026-12-10 实测）：受支持的**最窄**侧栏宽（`LEFT_DOCK_MIN` = 16rem = 256px）下，
/// 出厂 6+2 与「8 个按钮全塞左槽」两种布局**都恰好放得下**，且都贴到 `⋯` 之前、余量 0px；
/// 只有在 200px（低于下限、侧栏拖不到）时才出现左右叠压。
///
/// 结论：这不是「有 bug 待折叠」，而是**零余量的容量上限**——再加第 9 枚按钮、或往左槽塞
/// 文字/下拉，必须先抬 `LEFT_DOCK_MIN`，否则立刻叠压。此用例把这个天花板钉住：
/// 谁动了按钮尺寸/间距/数量，先在这里红。
#[gpui_kit::test]
fn toolbar_fits_the_narrowest_dock_width_even_with_all_buttons_on_one_side(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // 256 = workbench_shell::ui::LEFT_DOCK_MIN（16rem）× 16px；12 = PANEL_TOOLBAR_PADDING；4 = gap_1。
    const NARROWEST: f32 = 256.0;
    const PADDING: f32 = 12.0;
    const GAP: f32 = 4.0;

    let measure = |cx: &mut TestAppContext, code: &str, tag: &str| {
        let root = panel_root(tag);
        let host = host_with(Some(root.clone()), false);
        let (holder, cx2) = {
            let host = host.clone();
            cx.add_window_view(move |_window, cx| {
                let panel = cx.new(|cx| ScratchpadView::new(host.clone(), cx));
                WidthHarness {
                    panel,
                    width: NARROWEST,
                }
            })
        };
        let seq = scratchpad_jobs::enqueue_root_load(&root, vec![]);
        let layout = scratchpad_toolbar::layout_from_code(code);
        cx2.update(|_window, cx| {
            holder.update(cx, |h, cx| {
                h.panel.update(cx, |view, cx| {
                    view.apply_scratchpad_loads(vec![panel_load(seq, vec![])], cx);
                    view.scratchpad.borrow_mut().toolbar = layout.clone();
                    cx.notify();
                });
            });
        });
        cx2.update(|window, cx| window.draw(cx).clear(cx));
        let span = |b: gpui_kit::Bounds<gpui_kit::Pixels>| {
            (
                f32::from(b.origin.x),
                f32::from(b.origin.x + b.size.width),
            )
        };
        let left = cx2.debug_bounds("sp-toolbar-left").map(span);
        let right = cx2.debug_bounds("sp-toolbar-right").map(span);
        let more = cx2.debug_bounds("sp-more-trigger").map(span);
        (left, right, more)
    };

    let cases = [
        (
            scratchpad_toolbar::code_of_layout(&scratchpad_toolbar::factory_layout()),
            "w4_factory",
        ),
        (
            "v2:{search,new_file,new_folder,reference,import,open,sort,refresh};{}".to_string(),
            "w4_all_left",
        ),
    ];
    for (code, tag) in cases {
        let (left, right, more) = measure(cx, &code, tag);
        let (left_start, left_end) = left.unwrap_or_else(|| panic!("{tag}: 左槽必须渲染"));
        let (_, more_end) = more.unwrap_or_else(|| panic!("{tag}: ⋯ 入口必须渲染"));
        assert!(
            left_start >= PADDING,
            "{tag}: 左槽起始不得越过内距（实测 {left_start}）"
        );
        assert!(
            left_end + GAP <= more_end,
            "{tag}: 左槽右缘 {left_end} 必须给 ⋯ 留出空档（最窄档余量为 0，超一点就叠）"
        );
        assert!(
            more_end <= NARROWEST - PADDING,
            "{tag}: ⋯ 右缘 {more_end} 必须落在面板内（上限 {}）",
            NARROWEST - PADDING
        );
        if let Some((right_start, right_end)) = right
            && right_end > right_start
        {
            assert!(
                left_end <= right_start,
                "{tag}: 左右两组叠压（左组右缘 {left_end} > 右组左缘 {right_start}）——\
                 加按钮前先抬 LEFT_DOCK_MIN"
            );
        }
    }
}

///
/// 背景：`doc.open` / `doc.save` / `doc.save-as` 此前只有快捷键入口；打开侧补的是
/// **草稿箱容器入口**（原地打开，不复制），因此落盘键、默认侧、默认顺序都要稳：
/// 落盘键改一次 = 用户已存的工具栏布局全部错位。
#[test]
fn toolbar_button_catalog_covers_open_file() {
    use crate::scratchpad_view::ToolbarButtonKey;

    assert_eq!(ToolbarButtonKey::ALL.len(), 8, "目录必须含 8 个按钮");
    assert_eq!(
        ToolbarButtonKey::Open.as_str(),
        "open",
        "落盘键：改它等于让用户已存的工具栏配置错位"
    );
    assert_eq!(
        ToolbarButtonKey::from_str("open"),
        Some(ToolbarButtonKey::Open),
        "落盘值必须能读回来（否则重启后按钮消失）"
    );
    for key in ToolbarButtonKey::ALL {
        assert_eq!(
            ToolbarButtonKey::from_str(key.as_str()),
            Some(key),
            "as_str / from_str 必须互逆：{key:?}"
        );
    }
    assert_eq!(
        ToolbarButtonKey::Open.default_side(),
        toolbar_layout::Side::Primary,
        "打开文件属容器入口，默认与「导入」同侧（左槽）"
    );
    assert_eq!(
        ToolbarButtonKey::Sort.default_side(),
        toolbar_layout::Side::Secondary,
        "排序/刷新是右槽（出厂布局由 factory_layout 挪过去）"
    );
    // 顺序：导入之后、排序之前（排序/刷新是右侧组，插在中间会打乱左右分组语义）。
    let order: Vec<&str> = ToolbarButtonKey::ALL.iter().map(|k| k.as_str()).collect();
    assert_eq!(
        order,
        vec![
            "search", "new_file", "new_folder", "reference", "import", "open", "sort", "refresh"
        ]
    );
}
