// 责任: 刀 17（分析模式按 `# %%` 分格）的窗口级断言——分格缓存跟着正文与形态走，
// 状态栏出 `当前/总数`，跳格把光标落到格首。
//
// 与 `model::cell_scan` 的分工：那边钉切分判据（什么算一格、边界怎么归），这边钉
// "切完落到视图之后"的效果——缓存有没有建起来、编辑后会不会重扫、状态栏报几比几、
// 跳格跳到哪里。一个只写了 `cell_scan` 却没接进 `EditorView` 的实现，会让状态栏
// 永远停在 1/1。
//
// 纪律同 `panel_language.rs`：`#[gpui_kit::test]` 下不通配导入，实体访问包在 `cx.update` 里。

use editor_model::ids::DocumentId;
use editor_model::spec::Shape;
use editor_model::spec::mode::Mode;
use gpui_kit::TestAppContext;
use rds_editor_ui::chrome::status_bar::{SegmentAction, Slot};
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

use editor_model::command::SpecView;
use editor_model::lang::registry::AUTO_PROFILE;
use editor_model::session::BackendKind;

/// 三格：第 1 格有标题、第 2 格标了语言、第 3 格是裸分隔行之后
const THREE_CELLS: &str =
    "# %% 装载\nimport pandas as pd\nprint(1)\n# %% [sql]\nSELECT 1;\n# %%\nprint(2)\n";

fn panel(shape: Shape, title: &str) -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-cells"),
        SpecView::new(shape, editor_model::lang::registry::AUTO),
        DocView::new(title, 1),
        SessionView::new(BackendKind::Process, "进程"),
    )
}

#[gpui_kit::test]
fn cells_shape_splits_the_text_and_reports_the_position(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(Shape::Cells, "a.rdsnote"),
            &AUTO_PROFILE,
            THREE_CELLS,
            window,
            cx,
        )
    });

    cx.update(|_window, cx| {
        let cells = view.read(cx).cells();
        assert_eq!(cells.len(), 3, "三处 `# %%` 切出三格");
        assert_eq!(cells.spans()[0].title.as_deref(), Some("装载"));
        assert_eq!(cells.spans()[1].lang.as_deref(), Some("sql"));

        // 状态栏：形状段之后紧跟 `1/3`，且可点（跳下一格）
        let model = view.read(cx).status(cx);
        let segments: Vec<_> = model
            .segments()
            .iter()
            .filter(|segment| segment.slot == Slot::Left)
            .collect();
        let shape_at = segments
            .iter()
            .position(|segment| segment.text == "单元格")
            .expect("形状段必须说「单元格」");
        let count = segments.get(shape_at + 1).expect("格计数紧跟形状段");
        assert_eq!(count.text, "1/3", "开局光标在第 1 格");
        assert_eq!(count.action, Some(SegmentAction::NextCell));
    });
}

#[gpui_kit::test]
fn single_shape_never_reports_a_cell_count(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(Shape::Single, "a.txt"),
            &AUTO_PROFILE,
            THREE_CELLS,
            window,
            cx,
        )
    });

    cx.update(|_window, cx| {
        assert!(
            view.read(cx).cells().is_empty(),
            "单文档形态不该建分格缓存（否则状态栏会报跟外壳对不上的格数）"
        );
        let model = view.read(cx).status(cx);
        assert!(
            !model
                .segments()
                .iter()
                .any(|segment| segment.action == Some(SegmentAction::NextCell)),
            "单文档形态不得出现跳格入口"
        );
    });
}

#[gpui_kit::test]
fn next_cell_lands_on_the_head_of_each_cell_and_wraps(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(Shape::Cells, "a.rdsnote"),
            &AUTO_PROFILE,
            THREE_CELLS,
            window,
            cx,
        )
    });

    let heads: Vec<usize> = cx.update(|_window, cx| {
        view.read(cx)
            .cells()
            .spans()
            .iter()
            .map(|span| span.body.start)
            .collect()
    });
    assert_eq!(heads.len(), 3);

    // 第 1 格 → 第 2 格：光标落在第 2 格正文行首（不是 `# %%` 那行行首——那行属于本格的头）
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.next_cell(cx));
            let _ = window;
            let offset = view.body().read(cx).cursor_offsets(cx)[0];
            assert_eq!(offset, heads[1], "下一格要停在正文行首");
            assert_eq!(view.cell_position(cx), Some((2, 3)));
        });
    });

    // 第 2 格 → 第 3 格 → 绕回第 1 格
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.next_cell(cx));
            assert_eq!(view.body().read(cx).cursor_offsets(cx)[0], heads[2]);
            assert!(view.next_cell(cx));
            assert_eq!(
                view.body().read(cx).cursor_offsets(cx)[0],
                heads[0],
                "末格绕回首格"
            );
            assert_eq!(view.cell_position(cx), Some((1, 3)));
            // 上一格同样绕：首格往回是末格
            assert!(view.prev_cell(cx));
            assert_eq!(view.cell_position(cx), Some((3, 3)));
        });
    });
}

#[gpui_kit::test]
fn cell_jump_actions_move_the_cursor(cx: &mut TestAppContext) {
    // 【C4】跳格不只有方法：动作类型 → `on_action` → `handle("nav.next-cell")` 这条链要真通，
    // 否则键位（`crates/app/src/editor_keys.rs` 的 `ctrl-alt-pagedown/up`）按下去没人接。
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(Shape::Cells, "a.rdsnote"),
            &AUTO_PROFILE,
            THREE_CELLS,
            window,
            cx,
        )
    });

    // `on_action` 挂在面板根元素上，动作只沿焦点链冒泡——先把焦点落到根（真实路径：光标在正文里）
    cx.update(|window, cx| {
        let handle = view.read(cx).focus();
        window.focus(&handle, cx);
    });

    cx.update(|window, cx| {
        window.dispatch_action(Box::new(rds_editor_ui::commands::NextCell), cx);
    });
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).cell_position(cx),
            Some((2, 3)),
            "「下一格」动作必须把光标送到第 2 格"
        );
    });

    cx.update(|window, cx| {
        window.dispatch_action(Box::new(rds_editor_ui::commands::PrevCell), cx);
    });
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).cell_position(cx),
            Some((1, 3)),
            "「上一格」动作必须把光标送回第 1 格"
        );
    });
}

#[gpui_kit::test]
fn cell_jump_action_is_a_no_op_outside_analysis_mode(cx: &mut TestAppContext) {
    // 单文档形态没有格：动作到了也只当没发生（不 panic、不改光标位置）
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(Shape::Single, "a.txt"),
            &AUTO_PROFILE,
            THREE_CELLS,
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        let handle = view.read(cx).focus();
        window.focus(&handle, cx);
    });
    cx.update(|window, cx| {
        window.dispatch_action(Box::new(rds_editor_ui::commands::NextCell), cx);
    });
    cx.update(|_window, cx| {
        assert!(view.read(cx).cells().is_empty());
        assert_eq!(view.read(cx).cell_position(cx), None);
        assert_eq!(view.read(cx).body().read(cx).cursor_offsets(cx)[0], 0);
    });
}

#[gpui_kit::test]
fn switching_into_analysis_mode_builds_the_cells(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(Shape::Single, "a.py"),
            &AUTO_PROFILE,
            THREE_CELLS,
            window,
            cx,
        )
    });

    cx.update(|_window, cx| {
        assert!(view.read(cx).cells().is_empty());
        view.update(cx, |view, cx| {
            assert!(view.set_mode(Mode::Analysis, cx));
            assert_eq!(view.cells().len(), 3, "切进分析要就地按 `# %%` 分格");
        });
        // 切回去：缓存清空，状态栏不再报格数
        view.update(cx, |view, cx| {
            assert!(view.set_mode(Mode::General, cx));
            assert!(view.cells().is_empty());
        });
    });
}

#[gpui_kit::test]
fn replacing_the_text_rescans_the_cells(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(Shape::Cells, "a.rdsnote"),
            &AUTO_PROFILE,
            "print(1)\n",
            window,
            cx,
        )
    });

    cx.update(|_window, cx| {
        assert_eq!(view.read(cx).cells().len(), 1, "没有分隔行就是整篇一格");
    });

    // 程序化写入（不发 `BodyEvent::Changed`）：格边界必须跟着换
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.replace_text_keeping_undo(THREE_CELLS, window, cx);
            assert_eq!(view.cells().len(), 3);
            assert_eq!(view.cell_position(cx), Some((1, 3)));
        });
    });
}
