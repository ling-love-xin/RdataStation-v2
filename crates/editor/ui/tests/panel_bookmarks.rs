// 责任: 书签的"能活下来"这条链的窗口级断言（刀 1）——快照带行锚、打开时按锚找回、
// 编辑后行号跟着文本走。前两件断言在视图读口上，第三件要真的改一次文本再过一个
// 延迟帧（`defer_in`），所以必须有窗口。
// 不拆理由: 三条断言共用同一个"建窗口 → 打书签 → 改文本 → 出帧"生命周期与同一份夹具，
// 拆开只会复制窗口搭建；规模也远低于门禁 ⑦ 的 500 行门槛。

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::meta::resolve::anchor_of;
use editor_model::meta::types::Bookmark;
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, Landing, PanelState, SessionView};

fn sql_panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-bookmarks"),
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

/// 打开时灌入（`replace_bookmarks`）的口径：行号 0 起升序、空说明不占位、整批替换
#[test]
fn replace_bookmarks_takes_the_batch_verbatim() {
    let mut state = PanelState::new();
    state.replace_bookmarks(vec![
        (7, None),
        (2, Some("  为什么记这里  ".into())),
        (5, Some("   ".into())),
    ]);
    assert_eq!(
        state.bookmark_entries(),
        vec![(2, Some("为什么记这里".to_string())), (5, None), (7, None),],
        "升序、说明去尾空白、空白说明不占位"
    );

    // 再灌一批：整批替换，不是合并（打开一份新文档时不许残留上一份的书签）
    state.replace_bookmarks(vec![(0, None)]);
    assert_eq!(state.bookmark_entries(), vec![(0, None)]);
}

/// 快照：1 基行号 + 说明 + 行锚；摘掉书签后快照清空
#[gpui_kit::test]
fn snapshot_carries_line_label_and_anchor(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let text = "SELECT a;\nSELECT b;\nSELECT c;\n";
    let (view, cx) = cx
        .add_window_view(|window, cx| EditorView::new(sql_panel(), &SQL_PROFILE, text, window, cx));
    draw(cx);

    let goto = |cx: &mut gpui_kit::VisualTestContext, line: usize| {
        cx.update(|window, cx| {
            view.update(cx, |view, view_cx| view.reveal(line, 0, window, view_cx));
        });
        draw(cx);
        draw(cx);
    };
    let toggle = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|window, cx| {
            let landing = view.update(cx, |view, view_cx| {
                view.handle("nav.toggle-bookmark", window, view_cx)
            });
            assert_eq!(landing, Landing::Done);
        });
    };

    goto(cx, 1);
    toggle(cx);
    cx.update(|_window, cx| {
        let snapshot = view.read(cx).bookmark_snapshot(cx);
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].line, 2, "落盘用 1 基行号");
        assert_eq!(snapshot[0].label, "", "没写说明就是空串，不编默认文案");
        assert_eq!(
            snapshot[0].anchor,
            anchor_of("SELECT b;"),
            "锚必须是这一行文本的指纹（下次靠它找回）"
        );
        assert!(!snapshot[0].anchor.is_empty(), "非空行的锚不许为空");
    });

    toggle(cx);
    cx.update(|_window, cx| {
        assert!(
            view.read(cx).bookmark_snapshot(cx).is_empty(),
            "摘掉最后一个书签后快照必须空（宿主据此清便携层）"
        );
    });
}

/// 打开时按行锚找回：行号被挤动 → 落到原句；锚也找不到 → 丢弃
#[gpui_kit::test]
fn adopt_follows_the_anchor_and_drops_the_lost(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // 存的快照来自 "a\nb\nc\n"：第 2 行原文是 `b`，打开时前面多了一行 `x`
    let text = "x\na\nb\nc\n";
    let (view, cx) = cx
        .add_window_view(|window, cx| EditorView::new(sql_panel(), &SQL_PROFILE, text, window, cx));

    let stored = vec![
        Bookmark {
            line: 2,
            label: "为什么要看这一行".into(),
            anchor: anchor_of("b"),
        },
        Bookmark {
            line: 4,
            label: String::new(),
            anchor: anchor_of("这段原文已经不在了"),
        },
    ];
    cx.update(|_window, cx| {
        let kept = view.update(cx, |view, view_cx| view.adopt_bookmarks(&stored, view_cx));
        assert_eq!(kept, 1, "锚在的那条留下，锚不在的那条丢弃");
        let snapshot = view.read(cx).bookmark_snapshot(cx);
        assert_eq!(snapshot.len(), 1);
        assert_eq!(
            snapshot[0].line, 3,
            "`b` 现在在第 3 行（1 基），不是原行号 2"
        );
        assert_eq!(snapshot[0].label, "为什么要看这一行", "说明跟着书签一起搬");
        assert_eq!(snapshot[0].anchor, anchor_of("b"), "锚按新行重算");
    });
}

/// gutter 字形跟着"有没有说明"变（刀 3）：无说明 = 书签轮廓，有说明 = 带横线变体
#[gpui_kit::test]
fn marker_shape_follows_whether_a_note_exists(cx: &mut TestAppContext) {
    use gpui_kit::base::input::GutterMarkerKind;

    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "aaa\nbbb\nccc\n", window, cx)
    });
    draw(cx);

    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.handle("nav.toggle-bookmark", window, view_cx);
            // 先确认只有一枚、且是无说明那一档
            let body = view.body().clone();
            let markers = body
                .read(view_cx)
                .state()
                .read(view_cx)
                .gutter_markers()
                .to_vec();
            assert_eq!(markers.len(), 1);
            assert_eq!(markers[0].line, 0, "光标在首行（0 基）");
            assert_eq!(markers[0].kind, GutterMarkerKind::Bookmark);
            assert!(markers[0].note.is_empty(), "没有说明就不下发说明文本");

            view.apply_bookmark_note(0, "为什么看这一行", view_cx);
            let markers = body
                .read(view_cx)
                .state()
                .read(view_cx)
                .gutter_markers()
                .to_vec();
            assert_eq!(markers.len(), 1, "写说明不额外多一条标记");
            assert_eq!(
                markers[0].kind,
                GutterMarkerKind::BookmarkNote,
                "有说明换带横线的字形（形状区分，不靠颜色）"
            );
            assert_eq!(markers[0].note.as_ref(), "为什么看这一行");
        });
    });
}

/// 悬停说明开关（刀 3）：关掉只是不下发说明文本，字形与标记本身照旧
#[gpui_kit::test]
fn hover_note_switch_empties_the_note_but_keeps_the_marker(cx: &mut TestAppContext) {
    use gpui_kit::base::input::GutterMarkerKind;

    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "aaa\nbbb\n", window, cx)
    });
    draw(cx);

    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.handle("nav.toggle-bookmark", window, view_cx);
            view.apply_bookmark_note(0, "说明", view_cx);
            let body = view.body().clone();

            view.set_bookmark_options(false, true, view_cx);
            let markers = body
                .read(view_cx)
                .state()
                .read(view_cx)
                .gutter_markers()
                .to_vec();
            assert_eq!(markers.len(), 1, "关掉悬停 ≠ 看不见书签");
            assert_eq!(markers[0].kind, GutterMarkerKind::BookmarkNote);
            assert!(markers[0].note.is_empty(), "关掉后不下发说明文本");

            view.set_bookmark_options(true, true, view_cx);
            let markers = body
                .read(view_cx)
                .state()
                .read(view_cx)
                .gutter_markers()
                .to_vec();
            assert_eq!(markers[0].note.as_ref(), "说明", "再打开要能把说明还回来");
        });
    });
}

#[gpui_kit::test]
fn editing_above_a_bookmark_moves_it_with_the_text(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(), &SQL_PROFILE, "aaa\nbbb\nccc\n", window, cx)
    });
    draw(cx);

    // 第 1 行（0 基）打书签
    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| view.reveal(1, 0, window, view_cx));
    });
    draw(cx);
    draw(cx);
    cx.update(|window, cx| {
        let landing = view.update(cx, |view, view_cx| {
            view.handle("nav.toggle-bookmark", window, view_cx)
        });
        assert_eq!(landing, Landing::Done);
        assert!(view.read(cx).panel().state().has_bookmark(1));
    });

    // 在书签行**之前**（第 0 行中间）插一个换行：整篇多一行
    let body = cx.update(|_window, cx| view.read(cx).body().clone());
    cx.update(|window, cx| {
        body.update(cx, |body, cx| {
            body.replace_range(1, 1, "\n", window, cx);
        });
    });
    // 一帧跑 `defer_in`（校正就在那一拍里做）
    draw(cx);
    draw(cx);

    cx.update(|_window, cx| {
        let state = view.read(cx).panel().state();
        assert!(
            !state.has_bookmark(1),
            "旧行号必须被校正掉，否则下一次 sync 会把书签拽回原位"
        );
        assert!(state.has_bookmark(2), "`bbb` 现在在第 2 行（0 基）");
        let snapshot = view.read(cx).bookmark_snapshot(cx);
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].line, 3);
        assert_eq!(snapshot[0].anchor, anchor_of("bbb"), "搬完的锚仍是原句");
    });
}
