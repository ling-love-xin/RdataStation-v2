// 责任: 折叠命令（刀 D-10）的窗口级断言——键位 / 菜单 / 命令面板三条入口最终都走
// `handle(tag)`，折起来的块数必须真的落在内核（`folded_count` 读口），而不是面板自记的账。
// 不拆理由: 四条命令共用同一份建窗、夹具与"放光标 → 断言"循环，拆开只复制窗口搭建；
// 规模远低于门禁 ⑦ 的 500 行门槛。

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, Landing, SessionView};

/// 第 2 行（0 基）开括号、第 6 行闭合：折叠候选恰一条，起始行 = 2
const SQL_WITH_BLOCK: &str = "SELECT *\nFROM t\nWHERE id IN (\n  1,\n  2,\n  3\n);\n";

fn sql_panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-fold"),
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

/// 放光标到某行（0 基）并出一帧，让内核把候选算完
fn goto(view: &gpui_kit::Entity<EditorView>, cx: &mut gpui_kit::VisualTestContext, row: usize) {
    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| view.reveal(row, 0, window, view_cx));
    });
    draw(cx);
    draw(cx);
}

fn run(
    view: &gpui_kit::Entity<EditorView>,
    cx: &mut gpui_kit::VisualTestContext,
    tag: &'static str,
) {
    cx.update(|window, cx| {
        let landing = view.update(cx, |view, view_cx| view.handle(tag, window, view_cx));
        assert_eq!(
            landing,
            Landing::Done,
            "{tag} 必须已接线（Unwired 就是漏接）"
        );
    });
    draw(cx);
}

fn folded(view: &gpui_kit::Entity<EditorView>, cx: &mut gpui_kit::VisualTestContext) -> usize {
    cx.update(|_window, cx| view.read(cx).body().read(cx).folded_count(cx))
}

fn candidates(view: &gpui_kit::Entity<EditorView>, cx: &mut gpui_kit::VisualTestContext) -> usize {
    cx.update(|_window, cx| view.read(cx).body().read(cx).fold_candidate_count(cx))
}

#[gpui_kit::test]
fn fold_toggle_and_unfold_act_on_the_cursor_row(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, SQL_WITH_BLOCK, window, cx)
    });
    draw(cx);

    assert!(candidates(&view, cx) >= 1, "开括号跨行就是一条候选");
    assert_eq!(folded(&view, cx), 0, "打开时全展开");

    goto(&view, cx, 2);
    run(&view, cx, "view.fold-toggle");
    assert_eq!(folded(&view, cx), 1, "折起光标所在块");

    // 同一条命令再按一次 = 展开（VSCode 的双向语义）
    run(&view, cx, "view.fold-toggle");
    assert_eq!(folded(&view, cx), 0);

    // 折起来之后 `view.fold-unfold` 也能收场：先折、再展开
    run(&view, cx, "view.fold-toggle");
    assert_eq!(folded(&view, cx), 1);
    run(&view, cx, "view.fold-unfold");
    assert_eq!(folded(&view, cx), 0, "展开后内核里不留折叠态");
}

#[gpui_kit::test]
fn folding_a_row_without_a_candidate_is_a_no_op_not_a_fake_state(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, SQL_WITH_BLOCK, window, cx)
    });
    draw(cx);

    // 第 0 行 `SELECT *` 没有块：命令照跑（Done），但内核里不会多出折叠态
    goto(&view, cx, 0);
    run(&view, cx, "view.fold-toggle");
    assert_eq!(folded(&view, cx), 0, "没有候选的行不许凭空折出块来");
    run(&view, cx, "view.fold-unfold");
    assert_eq!(folded(&view, cx), 0);
}

#[gpui_kit::test]
fn fold_all_and_unfold_all_walk_the_registered_candidates(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, SQL_WITH_BLOCK, window, cx)
    });
    draw(cx);

    let total = candidates(&view, cx);
    assert!(total >= 1);

    run(&view, cx, "view.fold-all");
    assert_eq!(folded(&view, cx), total, "全部折叠 = 每个候选都收起");

    run(&view, cx, "view.unfold-all");
    assert_eq!(folded(&view, cx), 0, "全部展开必须收干净，不留半折叠");
}

/// 折叠不许动文本：折/展几轮后正文与"已改"标记都不能变（只读文档可用同一条链）
#[gpui_kit::test]
fn folding_never_touches_the_text(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, SQL_WITH_BLOCK, window, cx)
    });
    draw(cx);

    goto(&view, cx, 2);
    for tag in ["view.fold-toggle", "view.fold-all", "view.unfold-all"] {
        run(&view, cx, tag);
    }
    let text = cx.update(|_window, cx| view.read(cx).body().read(cx).text(cx));
    assert_eq!(text, SQL_WITH_BLOCK, "折叠是视图形态，正文一个字都不许动");
}

/// 手动标记（刀 D-11）在**面板层**也真的成候选：语言档案 → `fold::spans` → 内核这条链
/// 不能只在纯函数里成立（正文里没有任何括号，唯一的结构来源就是 `-- region`）
#[gpui_kit::test]
fn a_region_marker_becomes_a_fold_candidate_in_the_real_panel(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    const MARKED: &str = "-- region 取数\nSELECT 1;\nSELECT 2;\n-- endregion\n";
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, MARKED, window, cx)
    });
    draw(cx);

    assert_eq!(candidates(&view, cx), 1, "只有标记一对，候选就该恰一条");

    goto(&view, cx, 0);
    run(&view, cx, "view.fold-toggle");
    assert_eq!(folded(&view, cx), 1, "标记行也要能折");
    run(&view, cx, "view.unfold-all");
    assert_eq!(folded(&view, cx), 0);

    let text = cx.update(|_window, cx| view.read(cx).body().read(cx).text(cx));
    assert_eq!(text, MARKED, "标记折叠同样不许动正文");
}
