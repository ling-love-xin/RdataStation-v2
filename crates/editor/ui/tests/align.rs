// 责任: 「按分隔符对齐」的窗口级接线断言——状态栏那一格什么时候出现、点开是哪张浮层、
// 面板那条口真把选中多行改成同一列、拒绝对齐时原因落在哪儿。
//!
//! 规则本身（宽度 / 整词匹配 / CRLF / 幂等）在 `editor_model::align` 的单测里，
//! 右键菜单的内容模型在 `body::context_menu` 的内联测试里，本文件只钉"接上了没有"。
//!
//! 纪律同 `panel_view.rs` / `status_panels.rs`：`#[gpui_kit::test]` 下**不通配导入**，
//! 实体访问包在 `cx.update` 里；锚定层（浮层）的位置与内容在无头下看不见，
//! 只断言视图自己那个 `status_popup`（同 `status_menu.rs` 记录的限制）。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::chrome::status_popup::StatusPopup;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        // 锚定层的定位在 `refresh` 那一拍才算出来（同 `status_panels.rs`）
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

fn panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-align"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("align.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

/// 建一个窗口级视图并画出两帧（`Root` 包住，锚定层才有宿主）
fn build<'a>(
    cx: &'a mut TestAppContext,
    text: &'static str,
) -> (
    gpui_kit::Entity<EditorView>,
    &'a mut gpui_kit::VisualTestContext,
) {
    use gpui_kit::AppContext as _;
    use gpui_kit::component::Root;

    cx.update(gpui_kit::init);
    cx.update(gpui_kit::component::init);
    let slot: Rc<RefCell<Option<gpui_kit::Entity<EditorView>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_root, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| EditorView::new(panel(), &SQL_PROFILE, text, window, cx));
        *slot_in.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("视图已建");
    draw(cx);
    draw(cx);
    (view, cx)
}

/// 把焦点落到面板根（`render` 里 `.track_focus(&self.focus)` 的那个句柄）
fn focus_view(view: &gpui_kit::Entity<EditorView>, cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        let handle = view.read(cx).focus();
        window.focus(&handle, cx);
    });
}

/// 面板那条口：选中两行 → `=` 对齐 → 值真的推到同一列，返回参与行数
#[gpui_kit::test]
fn apply_align_rewrites_the_selected_lines(cx: &mut TestAppContext) {
    let (view, cx) = build(cx, "id = 1\nname = 2\n");
    let body = cx.update(|_window, cx| view.read(cx).body().clone());
    cx.update(|_window, cx| body.update(cx, |body, cx| body.select_range(0, 16, cx)));

    let aligned = cx.update(|window, cx| {
        view.update(cx, |view, view_cx| view.apply_align("=", window, view_cx))
    });
    assert_eq!(aligned, Ok(2), "两行都含 `=`，两行都参与");
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).text(cx)),
        "id   = 1\nname = 2\n",
        "左侧按显示宽度补齐到最长一行 +1 空格，分隔符之后原文不动"
    );
    // 成功不弹浮层：改一下就走（遮住正文没有意义）
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).status_popup()),
        None,
        "对齐成功不该留下浮层"
    );
}

/// 幂等：已经对齐的选区再来一次，文本不变（不会每点一次多一列空格）
#[gpui_kit::test]
fn apply_align_is_idempotent(cx: &mut TestAppContext) {
    let (view, cx) = build(cx, "id   = 1\nname = 2\n");
    let body = cx.update(|_window, cx| view.read(cx).body().clone());
    cx.update(|_window, cx| body.update(cx, |body, cx| body.select_range(0, 18, cx)));
    let before = cx.update(|_window, cx| view.read(cx).text(cx));
    let aligned = cx.update(|window, cx| {
        view.update(cx, |view, view_cx| view.apply_align("=", window, view_cx))
    });
    assert_eq!(aligned, Ok(2));
    assert_eq!(cx.update(|_window, cx| view.read(cx).text(cx)), before);
}

/// 拒绝对齐时把原因交回来，且不留下浮层（浮层由调用方决定要不要摊开）
#[gpui_kit::test]
fn apply_align_reports_why_and_leaves_no_popup(cx: &mut TestAppContext) {
    let (view, cx) = build(cx, "SELECT 1;\nSELECT 2;\n");
    let body = cx.update(|_window, cx| view.read(cx).body().clone());
    cx.update(|_window, cx| body.update(cx, |body, cx| body.select_range(0, 20, cx)));

    let refused = cx.update(|window, cx| {
        view.update(cx, |view, view_cx| view.apply_align("=", window, view_cx))
    });
    assert_eq!(
        refused,
        Err("选中的行里至少要有两行含这个分隔符".to_string()),
        "两行都不含 `=`：说清为什么没动"
    );
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).text(cx)),
        "SELECT 1;\nSELECT 2;\n",
        "被拒时一个字都不能改"
    );
    assert_eq!(cx.update(|_window, cx| view.read(cx).status_popup()), None);
}

/// 状态栏：选中 ≥2 行才摆「对齐」这一格，点开是「对齐」浮层，再点收起
#[gpui_kit::test]
fn status_bar_offers_align_only_for_two_selected_lines(cx: &mut TestAppContext) {
    use gpui_kit::Modifiers;

    let (view, cx) = build(cx, "id = 1\nname = 2\n");
    assert!(
        cx.debug_bounds("editor-align").is_none(),
        "没有选区时不摆对齐（没有可对齐的多行）"
    );

    // 单行选区也不摆：对齐的对象是多行
    let body = cx.update(|_window, cx| view.read(cx).body().clone());
    cx.update(|_window, cx| body.update(cx, |body, cx| body.select_range(0, 6, cx)));
    draw(cx);
    assert!(
        cx.debug_bounds("editor-align").is_none(),
        "单行选区不摆对齐"
    );

    // 两行 → 出现；点开是受控浮层（锚在原按钮上，与其余状态栏面板同一个壳）
    cx.update(|_window, cx| body.update(cx, |body, cx| body.select_range(0, 16, cx)));
    draw(cx);
    let bounds = cx
        .debug_bounds("editor-align")
        .expect("选中两行时状态栏必须摆对齐格");
    cx.simulate_click(bounds.center(), Modifiers::default());
    draw(cx);
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).status_popup()),
        Some(StatusPopup::Align),
        "点对齐格必须开对齐浮层"
    );
    cx.simulate_click(bounds.center(), Modifiers::default());
    draw(cx);
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).status_popup()),
        None,
        "再点同一格必须收起"
    );
}

/// 右键菜单那条路：「自定义分隔符…」开的是同一张浮层（不开第二种形态）
///
/// 动作必须先落到焦点链上：两个 `on_action` 挂在面板根元素上，`dispatch_action` 只会沿
/// 焦点向上冒泡，没有焦点就没人接（这也是菜单点出来的真实路径——右键时焦点在正文里）。
#[gpui_kit::test]
fn custom_separator_action_opens_the_same_popup(cx: &mut TestAppContext) {
    let (view, cx) = build(cx, "id = 1\nname = 2\n");
    focus_view(&view, cx);
    cx.update(|window, cx| {
        window.dispatch_action(Box::new(rds_editor_ui::commands::AlignCustom), cx);
    });
    draw(cx);
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).status_popup()),
        Some(StatusPopup::Align),
        "菜单「自定义分隔符…」必须落到状态栏那张对齐浮层"
    );
}

/// 右键菜单点预设：带载荷的分隔符直接改正文（失败时把原因摊开在浮层里）
#[gpui_kit::test]
fn preset_action_aligns_or_opens_popup_with_reason(cx: &mut TestAppContext) {
    use rds_editor_ui::commands::AlignSelection;

    let (view, cx) = build(cx, "id = 1\nname = 2\n");
    focus_view(&view, cx);
    let body = cx.update(|_window, cx| view.read(cx).body().clone());
    cx.update(|_window, cx| body.update(cx, |body, cx| body.select_range(0, 16, cx)));

    // 成功：正文改好，不开浮层
    cx.update(|window, cx| {
        window.dispatch_action(
            Box::new(AlignSelection {
                separator: "=".to_string(),
            }),
            cx,
        );
    });
    draw(cx);
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).text(cx)),
        "id   = 1\nname = 2\n",
        "点「按「=」对齐」必须真的改正文"
    );
    assert_eq!(cx.update(|_window, cx| view.read(cx).status_popup()), None);

    // 失败（分隔符不在选中行里）：不改文本，把原因摊在浮层里让用户当拍换一个
    cx.update(|window, cx| {
        window.dispatch_action(
            Box::new(AlignSelection {
                separator: "$$$".to_string(),
            }),
            cx,
        );
    });
    draw(cx);
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).text(cx)),
        "id   = 1\nname = 2\n",
        "对不齐时一个字都不能改"
    );
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).status_popup()),
        Some(StatusPopup::Align),
        "菜单点预设失败时开浮层，用户能看见原因并改分隔符重试"
    );
}
