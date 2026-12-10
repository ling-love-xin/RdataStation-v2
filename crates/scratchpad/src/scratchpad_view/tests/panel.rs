//! 面板层窗口级测试：渲染 / 选中 / 打开端口 / 只读拒绝 / 资产库回收站入口。
//!

use gpui_kit::TestAppContext;

use super::support::*;
use crate::ScratchpadView;
use crate::scratchpad_view::primitives::ScratchpadEdit;
use crate::scratchpad_view::scratchpad_jobs;

/// 回收站分区是项目回收站的唯一入口：接过资产库的宿主在这里摆「资产库归档…」，
/// 没接过的宿主不摆（点了没反应的入口比没有更糟）。
#[gpui_kit::test]
fn trash_section_exposes_the_asset_trash_entry_only_when_host_accepts_it(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let root = panel_root("asset_trash_entry");

    let (with_asset, cx) = {
        let host = host_with_asset_trash(root.clone());
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };
    let seq = crate::jobs::enqueue_root_load(&root, vec![]);
    cx.update(|_window, cx| {
        with_asset.update(cx, |view, cx| {
            view.apply_scratchpad_loads(vec![panel_load(seq, vec![])], cx);
            view.scratchpad.borrow_mut().trash_expanded = true;
            cx.notify();
        });
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    assert!(
        cx.debug_bounds("sp-trash-assets-entry").is_some(),
        "接过资产库的宿主要在回收站分区摆出资产库入口"
    );

    let (without_asset, cx) = {
        let host = host_with(Some(root.clone()), false);
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };
    let seq = crate::jobs::enqueue_root_load(&root, vec![]);
    cx.update(|_window, cx| {
        without_asset.update(cx, |view, cx| {
            view.apply_scratchpad_loads(vec![panel_load(seq, vec![])], cx);
            view.scratchpad.borrow_mut().trash_expanded = true;
            cx.notify();
        });
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    assert!(
        cx.debug_bounds("sp-trash-assets-entry").is_none(),
        "没接资产库的宿主不得摆出点了没反应的入口"
    );
}

/// K10：面板在窗口里渲染不 panic；注入条目后「↓ 选中首项 → Enter 打开」，
/// 宿主端口必须收到**绝对路径**（与生产同一动作路径 `scratchpad_open_selection`）。
#[gpui_kit::test]
fn panel_renders_and_opens_selected_file(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let root = panel_root("k10_open");
    let host = host_with(Some(root.clone()), false);

    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    // 回填模块根加载结果（等价于后台任务完成 → `apply_scratchpad_loads`）。
    // 序号不能硬编码：`add_window_view` 若渲染首帧会经 `render_scratchpad` 发起
    // 一次真实加载，`load_seq` 取的是 `enqueue_root_load` 的全局递增序号；
    // 实时调用一次取当前序号（单调递增，必然 ≥ 面板的 `load_seq`），注入才不会被
    // `newest < view.load_seq` 的防过期回填丢弃。
    let seq = scratchpad_jobs::enqueue_root_load(&root, vec![]);
    let mut entry = file("a.sql", 12, "2026-10-09");
    entry.path = root.join("a.sql");
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.apply_scratchpad_loads(vec![panel_load(seq, vec![entry.clone()])], cx);
        });
    });

    // 键盘导航选中首项 → 打开 → 宿主端口收到路径（渲染不 panic 由测试本身保证）。
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| view.scratchpad_move(0, cx));
    });
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| view.scratchpad_open_selection(cx));
    });

    let opened = host.opened.borrow().clone();
    assert_eq!(
        opened,
        vec![root.join("a.sql")],
        "打开请求必须落到宿主端口，且路径为绝对路径"
    );
    assert!(
        host.searches.borrow().is_empty(),
        "未发起搜索时不得投递搜索结果"
    );
}

/// K10：只读项目里发起「新建」被拒绝，状态栏提示经宿主端口下发。
#[gpui_kit::test]
fn readonly_rejects_new_file(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let root = panel_root("k10_ro");
    let host = host_with(Some(root.clone()), true);

    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    cx.update(|window, cx| {
        panel.update(cx, |view, cx| {
            view.start_scratchpad_edit(ScratchpadEdit::NewFile, window, cx);
        });
    });

    let notices = host.notices.borrow().clone();
    assert!(
        notices.iter().any(|n| n.contains("只读模式")),
        "只读拒绝必须给出可见提示（经宿主端口），实际：{notices:?}"
    );
    assert!(
        host.opened.borrow().is_empty(),
        "只读模式不得产生任何打开请求"
    );
}
