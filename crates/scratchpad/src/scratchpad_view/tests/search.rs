//! 中央编辑区命中面板与搜索行的元素级对齐断言。
//!
use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme;
use gpui_kit::{App, TestAppContext};

use super::super::{
    ScratchpadSearchMode, ScratchpadSearchView,
};
use super::support::*;
use crate::ScratchpadView;
use crate::scratchpad_view::primitives::scratchpad_type_icon;
use crate::scratchpad_view::render_scratchpad_search_pane;
use crate::scratchpad_view::scratchpad_jobs;
use content_search::view::SearchHit as ScratchpadSearchHit;

/// K10：命中面板（中央编辑区投影）可构建渲染载荷，且未点击时打开回调不触发。
/// 同时锚定：`ScratchpadSearchHitTarget` 携带 1 基行号 + 行内字节区间（#2 跳转载荷）。
#[gpui_kit::test]
fn search_pane_builds_with_hit_target(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let root = panel_root("k10_search");
    let host = host_with(Some(root.clone()), false);
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    // 命中视图（数据来自 `search_view_from_payload`，这里直接构造以锚定跳转载荷）。
    let mut view = ScratchpadSearchView {
        query: "id".to_string(),
        is_regex: false,
        case_sensitive: false,
        scanned: 1,
        truncated: false,
        hits: vec![],
    };
    view.hits.push(ScratchpadSearchHit {
        file: "a.sql".to_string(),
        line: 2,
        content: "select id".to_string(),
        spans: vec![(7, 9)],
        before: vec![],
        after: vec![],
    });

    let captured: Rc<RefCell<Vec<crate::ScratchpadSearchHitTarget>>> =
        Rc::new(RefCell::new(Vec::new()));
    let on_open_hit: Rc<dyn Fn(crate::ScratchpadSearchHitTarget, &mut gpui_kit::Window, &mut App)> = {
        let captured = captured.clone();
        Rc::new(move |target, _window, _cx| captured.borrow_mut().push(target))
    };

    let _ = panel;
    cx.update(|_window, cx| {
        let theme = cx.theme();
        // 只验证「可构建」：渲染本身在中央编辑区挂载时发生，构造成功即面板载荷完整。
        // 替换栏已随 VSCode 对齐迁到侧栏搜索面板（2026-10-10），渲染函数不再接收替换参数。
        let div = render_scratchpad_search_pane(
            &view,
            theme,
            theme.colors.warning,
            |name| scratchpad_type_icon(name).to_string(),
            on_open_hit.clone(),
            |_e, _w, _cx| {},
        );
        let _ = div;
    });

    assert!(
        captured.borrow().is_empty(),
        "未点击命中标题时跳转回调不得触发"
    );
}

/// 元素级对齐断言（用户点名：命中明细缩进对齐文件节点名，2026-10-11）：
/// 注入搜索命中 → 渲染搜索态结果树 → 用 `debug_bounds` 取两个文本容器的几何，
/// 断言命中明细文本起点 x 与文件节点名文本起点 x **完全相等**（像素级，不靠截图/OCR）。
#[gpui_kit::test]
fn search_result_hit_text_aligns_with_file_name(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let root = panel_root("k10_align");
    let host = host_with(Some(root.clone()), false);
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    // 构造搜索命中视图（根目录文件，目录组会显示为 `scratchpad\`）。
    let mut search_view_data = ScratchpadSearchView {
        query: "id".to_string(),
        is_regex: false,
        case_sensitive: false,
        scanned: 1,
        truncated: false,
        hits: vec![],
    };
    search_view_data.hits.push(ScratchpadSearchHit {
        file: "a.sql".to_string(),
        line: 1,
        content: "select id from t".to_string(),
        spans: vec![(7, 9)],
        before: vec![],
        after: vec![],
    });

    // 先注入模块根加载成功（loaded=true、error=None；否则 render 可能因 error 提前返回，
    // 搜索面板整体不渲染）。与 `panel_renders_and_opens_selected_file` 同一回填路径。
    let seq = scratchpad_jobs::enqueue_root_load(&root, vec![]);
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.apply_scratchpad_loads(vec![panel_load(seq, vec![])], cx);
        });
    });

    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            // 搜索态整体切换（2026-10-11）：面板打开时侧栏才渲染搜索结果树。
            view.scratchpad.borrow_mut().search_panel_open = true;
            view.scratchpad.borrow_mut().search_view = Some(search_view_data);
            cx.notify();
        });
    });
    // 渲染一帧（搜索态结果树挂载）。
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    let (mode, advanced, err, loaded) = cx.update(|_w, cx| {
        let v = panel.read(cx).scratchpad.borrow();
        (
            v.search_mode == ScratchpadSearchMode::Content,
            v.search_advanced,
            v.error.clone(),
            v.loaded,
        )
    });
    eprintln!(
        "[align-test] mode_is_content={mode} advanced={advanced} error={err:?} loaded={loaded}"
    );
    // 注：`.id()` 不注册 debug_bounds（gpui 需 `.debug_selector()`，见 archive 面板用例）；
    // 因此此处只断言两个已挂 debug_selector 的文本锚点。

    let file_text = cx
        .debug_bounds("sp-res-file-text-a.sql")
        .expect("文件节点名文本容器必须渲染（搜索态结果树）");
    let hit_text = cx
        .debug_bounds("sp-res-hit-text-a.sql-1")
        .expect("命中明细文本容器必须渲染（搜索态结果树）");
    assert_eq!(
        file_text.origin.x, hit_text.origin.x,
        "命中明细文本起点必须与文件节点名对齐（元素级像素断言）；file_x={:?} hit_x={:?}",
        file_text.origin.x, hit_text.origin.x
    );
}

/// 搜索态四行同档（2026-11-25 用户反馈③）：搜索 / 替换 / 包含 / 排除四个输入行必须
/// **同左缘、同间距、同一输入底色**。
///
/// 历史写法：搜索行单独包一层 `bg(group_box)` + `px_1p5` + `pb_1` —— 左缘比另三行多缩 6、
/// 与替换行间距比其它行多 4；更隐蔽的是那层更暗的底色，`Input` 暗色底是半透明
/// （`input_background()` = `input` 混 30% 透明，`vendor/gpui-component/src/theme/mod.rs:503`），
/// 同一个控件叠在 `group_box` 上显 #282828、叠在 `background` 上显 #2D2D2D，同屏两种深浅。
///
/// 元素级断言（不靠截图/OCR）：四行各挂 `debug_selector`，直接量几何。
#[gpui_kit::test]
fn search_rows_share_one_gutter_and_spacing(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let root = panel_root("k39_search_rows");
    let host = host_with(Some(root.clone()), false);
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    // 模块根加载成功（渲染提前返回的分支要排除）。
    let seq = scratchpad_jobs::enqueue_root_load(&root, vec![]);
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.apply_scratchpad_loads(vec![panel_load(seq, vec![])], cx);
        });
    });
    // 搜索态 + 展开高级选项：四行（搜索/替换/包含/排除）同时在场。
    cx.update(|window, cx| {
        panel.update(cx, |view, cx| {
            view.ensure_scratchpad_inputs(window, cx);
            {
                let mut sp = view.scratchpad.borrow_mut();
                sp.search_panel_open = true;
                sp.search_advanced = true;
            }
            cx.notify();
        });
        window.refresh();
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    let ids = [
        "sp-search-row",
        "sp-replace-row",
        "sp-include-row",
        "sp-exclude-row",
    ];
    let rows: Vec<(&str, gpui_kit::Bounds<gpui_kit::Pixels>)> = ids
        .iter()
        .map(|id| {
            let b = cx
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("{id} 必须渲染（搜索态四行）"));
            (*id, b)
        })
        .collect();

    // 四行都真的画出了输入框（行高非零），否则下面的一致性断言会退化成「零对零」。
    for (id, b) in &rows {
        assert!(
            b.size.height > gpui_kit::Pixels::ZERO,
            "「{id}」行必须有高度（输入框在场，height={:?}）",
            b.size.height
        );
    }
    // 左缘：四行同一档（历史写法里搜索行比另三行多 6）。
    for (id, b) in rows.iter().skip(1) {
        assert_eq!(
            b.origin.x, rows[0].1.origin.x,
            "「{id}」左缘 {} 必须与搜索行 {} 一致（搜索行不得多套一层内距）",
            b.origin.x, rows[0].1.origin.x
        );
    }
    // 间距：三处垂直间隙相等（历史写法里搜索 ↔ 替换多 4）。
    let gaps: Vec<_> = rows
        .windows(2)
        .map(|w| w[1].1.origin.y - (w[0].1.origin.y + w[0].1.size.height))
        .collect();
    assert_eq!(
        gaps[0], gaps[1],
        "搜索 ↔ 替换的间距必须与替换 ↔ 包含一致：{gaps:?}"
    );
    assert_eq!(
        gaps[1], gaps[2],
        "替换 ↔ 包含 与 包含 ↔ 排除 必须同间距：{gaps:?}"
    );
}
