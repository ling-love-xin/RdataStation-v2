// 责任: 折叠设置的窗口级断言——推的是期望值，真正的效果必须落在**内核**：
//   - 总开关 → `is_folding`（vendor patch 加的回读口）；
//   - 箭头显示时机 → `fold_controls`（同上，只改绘制判据）；
//   - 缩进开关 / 自定义词对 → 重装高亮工厂后内核重算的**候选数**（`fold_candidate_count`）。
// 不拆理由: 三条断言共用同一份建窗与推值夹具，规模远低于门禁 ⑦ 的 500 行门槛。

use editor_model::command::SpecView;
use editor_model::fold::{FoldOverrides, parse_pairs};
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{PLAIN_PROFILE, PYTHON_PROFILE, SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use gpui_kit::base::input::FoldControls;
use rds_editor_ui::body::FoldOptions;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

fn panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-fold-options"),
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

/// 内核此刻的折叠总开关（读 vendor patch 加的回读口，不是正文的期望值）
fn folding(view: &gpui_kit::Entity<EditorView>, cx: &mut gpui_kit::VisualTestContext) -> bool {
    cx.update(|_window, cx| {
        let state = view.read(cx).body().read(cx).state().clone();
        state.read(cx).is_folding()
    })
}

/// 内核此刻的折叠候选数（由高亮器 `fold_ranges` 喂进去，随工厂重装/重解析变化）
fn candidates(view: &gpui_kit::Entity<EditorView>, cx: &mut gpui_kit::VisualTestContext) -> usize {
    cx.update(|_window, cx| view.read(cx).body().read(cx).fold_candidate_count(cx))
}

/// 内核此刻的折叠箭头显示策略（读 vendor patch 加的回读口）
fn controls(
    view: &gpui_kit::Entity<EditorView>,
    cx: &mut gpui_kit::VisualTestContext,
) -> FoldControls {
    cx.update(|_window, cx| {
        let state = view.read(cx).body().read(cx).state().clone();
        state.read(cx).fold_controls()
    })
}

fn push(
    view: &gpui_kit::Entity<EditorView>,
    cx: &mut gpui_kit::VisualTestContext,
    options: FoldOptions,
) {
    cx.update(|_window, cx| {
        view.update(cx, |view, view_cx| view.set_fold_options(options, view_cx));
    });
    // 总开关在正文 render 的同步点落内核：出一帧才写
    draw(cx);
    draw(cx);
}

#[gpui_kit::test]
fn show_folds_reaches_the_kernel(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(),
            &SQL_PROFILE,
            "SELECT *\nFROM t\nWHERE id IN (\n  1\n);\n",
            window,
            cx,
        )
    });
    draw(cx);

    // 出厂与内核默认一致（设置 `default_show_folds = true`、内核 `folding: true`）
    assert!(folding(&view, cx));

    push(
        &view,
        cx,
        FoldOptions {
            show: false,
            ..FoldOptions::default()
        },
    );
    assert!(
        !folding(&view, cx),
        "关折叠必须真的落到内核（只记期望值 = 开关照样不管用）"
    );

    push(&view, cx, FoldOptions::default());
    assert!(folding(&view, cx), "再打开要能回来");
}

#[gpui_kit::test]
fn folding_arrow_visibility_reaches_the_kernel(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel(),
            &SQL_PROFILE,
            "SELECT *\nFROM t\nWHERE id IN (\n  1\n);\n",
            window,
            cx,
        )
    });
    draw(cx);

    // 出厂与内核构造值一致（内核 `MouseOver`、设置 `mouseover`）
    assert_eq!(controls(&view, cx), FoldControls::MouseOver);

    push(
        &view,
        cx,
        FoldOptions {
            controls: FoldControls::Always,
            ..FoldOptions::default()
        },
    );
    assert_eq!(
        controls(&view, cx),
        FoldControls::Always,
        "「始终显示」必须真的落到内核（只记期望值 = 设置照样不管用）"
    );

    push(
        &view,
        cx,
        FoldOptions {
            controls: FoldControls::Never,
            ..FoldOptions::default()
        },
    );
    assert_eq!(
        controls(&view, cx),
        FoldControls::Never,
        "「从不显示」同样要落地"
    );

    push(&view, cx, FoldOptions::default());
    assert_eq!(
        controls(&view, cx),
        FoldControls::MouseOver,
        "恢复默认档要能回来"
    );
}

#[gpui_kit::test]
fn turning_indent_folding_off_removes_indent_candidates(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // 纯缩进块，没有括号：候选只能来自缩进这一层
    let text = "def f():\n    a = 1\n    b = 2\n";
    let (view, cx) = cx
        .add_window_view(|window, cx| EditorView::new(panel(), &PYTHON_PROFILE, text, window, cx));
    draw(cx);
    assert_eq!(candidates(&view, cx), 1, "档案按缩进折：函数体一条候选");

    push(
        &view,
        cx,
        FoldOptions {
            overrides: FoldOverrides {
                indent: Some(false),
                blocks: Vec::new(),
            },
            ..FoldOptions::default()
        },
    );
    assert_eq!(
        candidates(&view, cx),
        0,
        "关掉缩进折叠后候选必须被清空（覆盖层没进口径）"
    );

    push(&view, cx, FoldOptions::default());
    assert_eq!(candidates(&view, cx), 1, "恢复听档案后候选要回来");
}

#[gpui_kit::test]
fn custom_keywords_fold_a_plain_text_document(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let text = "START 章节\n正文\nSTOP\n";
    let (view, cx) =
        cx.add_window_view(|window, cx| EditorView::new(panel(), &PLAIN_PROFILE, text, window, cx));
    draw(cx);
    assert_eq!(candidates(&view, cx), 0, "纯文本档案本身不折");

    push(
        &view,
        cx,
        FoldOptions {
            overrides: FoldOverrides {
                indent: None,
                blocks: parse_pairs("START", "STOP"),
            },
            ..FoldOptions::default()
        },
    );
    assert_eq!(
        candidates(&view, cx),
        1,
        "纯文本 + 自定义词对必须能折（工厂判空用了 is_none 就会把这条设置吞掉）"
    );
}
