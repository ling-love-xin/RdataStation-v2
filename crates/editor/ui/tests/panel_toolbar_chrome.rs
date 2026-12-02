// 责任: 工具栏右簇与状态栏语言段的**窗口级**断言——三格真画出来、roLock 真翻内核、
// 宿主推快照不清用户开关、语言段跟着 profile 走。
//
// 与 `tests/toolbar_right.rs` 分工：那边只钉纯函数（文案何时出现、取自哪个事实），
// 这边钉"画进窗口之后"的效果——一个只停留在内容模型的右簇等于没做。
//
// 纪律同 `panel_view.rs`：`#[gpui_kit::test]` 下不通配导入，实体访问包在 `cx.update` 里。

use editor_model::command::SpecView;
use editor_model::ids::{ConnRef, DocumentId};
use editor_model::lang::registry::{PYTHON, PYTHON_PROFILE, SQL, SQL_PROFILE};
use editor_model::readonly::ReadOnly;
use editor_model::session::{BackendKind, ExecTarget};
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::chrome::status_bar::Slot;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

/// 带真实绑定的面板：工具栏连接槽要的 `ExecTarget` 只有这里能造，
/// "只有 backend 没有绑定"的会话按设计不摆连接格。
fn bound_panel(schema: Option<&str>) -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-2"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "SQL 连接")
            .with_exec(Some(ExecTarget::Connection(ConnRef::new("conn-1"))))
            .with_schema(schema.map(str::to_string)),
    )
}

/// 语言段（刀 2）：状态栏右段点名当前语言，语言来自 profile 而不是文件后缀。
///
/// 反证方向：把 `status()` 里的 `language` 恒传 `None`，这条就红；把它写死成 "SQL"，
/// Python 文档这条也红——所以夹具特意用 Python。
#[gpui_kit::test]
fn status_bar_names_the_document_language(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            EditorPanel::new(
                DocumentId::new("doc-py"),
                SpecView::new(Shape::Single, PYTHON),
                DocView::new("main.py", 1),
                SessionView::new(BackendKind::Connection, "SQL 连接"),
            ),
            &PYTHON_PROFILE,
            "print(1)",
            window,
            cx,
        )
    });
    draw(&mut cx);

    cx.update(|_window, cx| {
        let right = view.read(cx).status(cx).text_for(Slot::Right).unwrap_or_default();
        assert!(right.contains("Python"), "右段必须点名当前语言：{right}");
    });
}

/// 工具栏右簇（刀 2）：通道 / 连接 / roLock 三格按绑定事实出现，`···` 另有用例。
///
/// 这里钉两件事：一是三格**确实挂上了**（不是只算了个模型没人画）；二是 roLock 真的翻
/// 内核只读位并让状态栏说出"手动切换"——一个按钮点了不生效比没有按钮更糟。
#[gpui_kit::test]
fn the_toolbar_right_cluster_shows_the_binding_and_toggles_a_user_lock(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(bound_panel(None), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(&mut cx);

    for id in ["editor-toolbar-channel", "editor-toolbar-connection", "editor-ro-lock"] {
        assert!(
            cx.debug_bounds(id).is_some(),
            "工具栏右簇缺 `{id}`（三格必须真画出来，不能只停留在内容模型）"
        );
    }
    // 定制入口仍在最右：右簇是加在滚区与它之间的，不是替代
    assert!(cx.debug_bounds("editor-toolbar-customize").is_some(), "定制入口必须仍在最右");

    cx.update(|_window, cx| {
        assert!(!view.read(cx).user_locked(), "默认可编辑");
        assert!(!view.read(cx).body().read(cx).read_only(), "内核默认可写");
    });

    // 点一下 → 内核只读、状态栏说原因
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.toggle_user_lock(cx));
    });
    draw(&mut cx);
    cx.update(|_window, cx| {
        assert!(view.read(cx).user_locked());
        assert!(
            view.read(cx).body().read(cx).read_only(),
            "手动只读必须落到内核，否则状态栏写着只读、正文照样能敲"
        );
        let badge = view.read(cx).status(cx).text_for(Slot::Right).unwrap_or_default();
        assert!(badge.contains("只读 · 手动切换"), "徽标要说清是用户自己切的：{badge}");
    });

    // 再点一下 → 回到可编辑
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.toggle_user_lock(cx));
    });
    draw(&mut cx);
    cx.update(|_window, cx| {
        assert!(!view.read(cx).user_locked());
        assert!(!view.read(cx).body().read(cx).read_only());
        let left = view.read(cx).status(cx).text_for(Slot::Left).unwrap_or_default();
        assert!(!left.contains("只读"), "解锁后不得留残留：{left}");
    });
}

/// 宿主推快照**不得**把用户开关冲掉（`user` 维只由视图自己翻，回写按位合并）。
///
/// 反证方向：把 `set_lock` 改回整份覆盖、或让 `toggle_user_lock` 也走 `set_lock` 的合并，
/// 这条就红——那正是"点一下 roLock 没反应"与"关一次项目锁，刚切的只读就没了"两种老毛病。
#[gpui_kit::test]
fn a_pushed_lock_snapshot_keeps_the_user_lock_and_still_announces_the_stronger_cause(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let (view, mut cx) = cx.add_window_view(|window, cx| {
        EditorView::new(bound_panel(None), &SQL_PROFILE, "select 1;", window, cx)
    });

    // 用户先自己切成只读
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.toggle_user_lock(cx));
    });
    // 宿主再推一份「只有项目锁」的快照（快照里不带 user 维）
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.set_lock(ReadOnly::NONE.with_project(true), cx));
    });
    draw(&mut cx);
    cx.update(|_window, cx| {
        assert!(view.read(cx).user_locked(), "宿主快照不得清掉用户自己的开关");
        let badge = view.read(cx).status(cx).text_for(Slot::Right).unwrap_or_default();
        assert!(badge.contains("项目只读模式"), "更强的成因先说项目：{badge}");
    });

    // 项目锁解除后，用户那一维必须还在（不是被一起放掉）
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.set_lock(ReadOnly::NONE, cx));
    });
    draw(&mut cx);
    cx.update(|_window, cx| {
        assert!(view.read(cx).user_locked());
        assert!(view.read(cx).body().read(cx).read_only(), "仍然只读");
        let badge = view.read(cx).status(cx).text_for(Slot::Right).unwrap_or_default();
        assert!(badge.contains("只读 · 手动切换"), "回到了用户自己那一维：{badge}");
    });
}
