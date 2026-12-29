// 责任: 折叠态落盘的两半（C7）的窗口级断言：
//   - 写半：正文 `folded_spans` 报的必须是**内核**此刻的账（前端栏状态栏看的就是它）；
//   - 读半：`restore_folds` 排进队列后，候选齐了就按 start 行折回去，行号漂移的静默跳过。
// 只断"内核里折不折"，行号槽 / 折叠标记画成什么样不归本文件。
// 不拆理由: 两个用例共用一份建窗夹具，规模远低于门禁 ⑦ 的 500 行门槛。

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

/// 一条 `IN (...)` 候选：`WHERE id IN (` 在第 3 行（0 基 2），收尾 `)` 在第 5 行（0 基 4）。
/// 内核记的末行是 `end_line_for_kernel` 之后的 5（"首行与末行都可见、只藏中间"）。
const TEXT: &str = "SELECT *\nFROM t\nWHERE id IN (\n  1\n);\n";

fn panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-fold-persist"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

#[gpui_kit::test]
fn folded_spans_reports_the_kernel_book(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) =
        cx.add_window_view(|window, cx| EditorView::new(panel(), &SQL_PROFILE, TEXT, window, cx));
    draw(cx);
    assert!(
        view.read_with(cx, |view, cx| view.folded_spans(cx))
            .is_empty(),
        "刚打开时什么都没折"
    );

    // 走内核命令折第 2 行那一条（与工具栏/键位同一条路，不绕过 set_folded）
    cx.update(|window, cx| {
        let state = view.read(cx).body().read(cx).state().clone();
        state.update(cx, |state, state_cx| {
            assert!(state.set_folded(2, true, state_cx), "第 2 行必须是候选起点");
            let _ = window;
        });
    });
    draw(cx);
    let spans = view.read_with(cx, |view, cx| view.folded_spans(cx));
    assert_eq!(spans, vec![(2, 5)], "写半报的就是内核账里的那一段");
}

#[gpui_kit::test]
fn restore_folds_folds_the_saved_lines_and_skips_drifted_ones(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) =
        cx.add_window_view(|window, cx| EditorView::new(panel(), &SQL_PROFILE, TEXT, window, cx));

    cx.update(|_window, cx| {
        view.update(cx, |view, view_cx| {
            // 一条真候选（第 2 行）+ 一条文本里已经没有的（第 40 行）
            view.restore_folds(vec![(2, 5), (40, 42)], view_cx);
        });
    });
    // 待恢复在渲染同步点落：候选齐了才折
    draw(cx);
    draw(cx);

    let spans = view.read_with(cx, |view, cx| view.folded_spans(cx));
    assert_eq!(
        spans,
        vec![(2, 5)],
        "记着的行折回来了，漂移到不存在行的那条被跳过（不能因此整份恢复失败）"
    );
}
