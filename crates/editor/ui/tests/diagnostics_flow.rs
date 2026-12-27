// 责任: M7 F-6b 的诊断落地断言——宿主 `set_diagnostics` 之后（1）波浪线数据进了内核
// `DiagnosticSet`（渲染真正读的那份）；（2）视图副本 / 状态栏摘要 / 装饰层是同一批数据；
// （3）装饰集合出现 Diagnostics 层；（4）文本整篇替换后旧诊断一律作废；
// （5）越界区间被夹到文本内、不 panic。
//
// 纪律：`#[gpui_kit::test]` 下不通配导入；实体访问一律包在 `cx.update(|window, cx| …)` 里。

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::SQL_PROFILE;
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::body::Diag;
use rds_editor_ui::body::decorations::{DiagnosticLevel, Layer};
use rds_editor_ui::chrome::status_bar::Slot;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

fn sql_panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-1"),
        SpecView::new(Shape::Single, editor_model::lang::registry::SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

#[gpui_kit::test]
fn diagnostics_reach_the_kernel_and_the_status_bar(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // `select (1;\n`：`(` 在字节 7，`1` 在字节 9
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "select (1;\n", window, cx)
    });

    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.set_diagnostics(
                vec![
                    Diag::new(7, 8, DiagnosticLevel::Error, "这个「(」没有闭合"),
                    Diag::new(9, 10, DiagnosticLevel::Warning, "未知表").with_source("sql"),
                ],
                cx,
            );
        });
    });

    // ① 视图副本 + 状态栏摘要（同一批数据）
    cx.update(|_window, cx| {
        let view = view.read(cx);
        let summary = view.diagnostic_summary(cx);
        assert_eq!(
            (summary.errors, summary.warnings, summary.others),
            (1, 1, 0)
        );
        let right = view
            .status(cx)
            .text_for(Slot::Right)
            .expect("右段有诊断文案");
        assert!(
            right.contains("1 个错误") && right.contains("1 个警告"),
            "状态栏右段漏了诊断数：{right}"
        );
    });

    // ② 内核集合（波浪线真正读的那份）条数与区间都和视图一致
    cx.update(|_window, cx| {
        let state = view.read(cx).body().read(cx).state().clone();
        let state = state.read(cx);
        let set = state.diagnostics().expect("代码编辑器模式有诊断集合");
        assert_eq!(set.len(), 2, "内核与视图必须是同一批数据");
        let entry = set.for_offset(7).expect("偏移 7 上是括号诊断");
        assert_eq!(entry.message.as_str(), "这个「(」没有闭合");
        assert_eq!(entry.range, 7..8);
        assert_eq!(
            entry.diagnostic.severity,
            gpui_kit::base::input::DiagnosticSeverity::Error
        );
    });

    // ③ 装饰集合出现 Diagnostics 层（Inlay 空，所以只有这一层）
    cx.update(|_window, cx| {
        let decorations = view.read(cx).body().read(cx).decorations();
        assert_eq!(decorations.layers_present(), vec![Layer::Diagnostics]);
        assert_eq!(decorations.compose().len(), 2, "两条诊断各一段装饰");
    });
}

#[gpui_kit::test]
fn replacing_the_text_drops_the_stale_diagnostics(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "select (1;\n", window, cx)
    });

    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.set_diagnostics(
                vec![Diag::new(7, 8, DiagnosticLevel::Error, "这个「(」没有闭合")],
                cx,
            );
        });
    });

    // 换一篇文本（另一份文档 / 另存回填同一条通路）：旧诊断按旧行列算，必须作废
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.set_text("select 1;\n", window, cx));
    });

    cx.update(|_window, cx| {
        let view = view.read(cx);
        assert!(
            view.body().read(cx).diagnostics().is_empty(),
            "视图副本没清"
        );
        assert!(
            view.diagnostic_summary(cx).is_empty(),
            "状态栏还挂着旧诊断数"
        );
        let state = view.body().read(cx).state().clone();
        let state = state.read(cx);
        assert_eq!(
            state.diagnostics().expect("集合还在").len(),
            0,
            "内核集合没清，波浪线会指向新文本的错误位置"
        );
    });
}

#[gpui_kit::test]
fn out_of_range_diagnostics_are_clamped_not_panicking(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "select 1;\n", window, cx)
    });

    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            // 区间整段越过文末：normalize 夹到文本长度（零宽诊断也合法）
            view.set_diagnostics(
                vec![Diag::new(100, 120, DiagnosticLevel::Error, "越界")],
                cx,
            );
        });
    });

    cx.update(|_window, cx| {
        let view = view.read(cx);
        let kept = view.body().read(cx).diagnostics();
        assert_eq!(kept.len(), 1, "越界不等于丢弃");
        assert_eq!((kept[0].start, kept[0].end), (10, 10), "夹到 10 字节的文末");
        let state = view.body().read(cx).state().clone();
        let state = state.read(cx);
        assert_eq!(
            state.diagnostics().expect("集合还在").len(),
            1,
            "内核也收下了这条"
        );
    });
}
