// 责任: 刀 5b-3（A2 方言）的窗口级断言——方言段落在**左段**、可点、点开有候选；
// `set_dialect` 换值并发出 `DialectChanged`（宿主据此落盘），`clear_dialect` 只收起显示、
// 不冒充"用户选了一个方言"。
//
// 与 `tests/chrome.rs` 分工：那边钉纯模型（文案与色调），这边钉"落到视图之后"的效果——
// 一个只改了 `Input.dialect` 却没人画控件、或换了值状态栏还写着旧方言的实现，都会被这里钉住。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::command::SpecView;
use editor_model::ids::DocumentId;
use editor_model::lang::HighlightPlan;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::body::{SqlDialect, TokenClass, plan_spans};
use rds_editor_ui::chrome::DialectChoice;
use rds_editor_ui::chrome::status_bar::{SegmentAction, Slot, Tone};
use rds_editor_ui::panel::{
    DocView, EditorPanel, EditorView, EditorViewEvent, HostCommand, HostCommandArgs, SessionView,
};

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

fn panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-dialect"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Process, "进程"),
    )
}

/// 只读文档（项目锁 / 连接策略把整份文档锁住的形态）
fn read_only_panel() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-dialect"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1).with_read_only(true),
        SessionView::new(BackendKind::Process, "进程"),
    )
}

/// 带连接方言的面板（宿主把连接方言折成展示名再注入）
fn panel_with_connection_dialect(label: &str) -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-dialect"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::Process, "进程")
            .with_connection_dialect(Some(label.to_string())),
    )
}

fn dialect(slug: &str, label: &str, selectable: bool) -> DialectChoice {
    DialectChoice {
        slug: slug.to_string(),
        label: label.to_string(),
        selectable,
    }
}

/// 三档候选：两项可点 + 一项社区置灰（顺序就是宿主折好的顺序）
fn choices() -> Vec<DialectChoice> {
    vec![
        dialect("postgres", "PostgreSQL", true),
        dialect("athena", "Athena", true),
        dialect("ansi", "标准 SQL", true),
        dialect("doris", "Doris", false),
    ]
}

#[gpui_kit::test]
fn the_dialect_segment_sits_in_the_left_slot_and_is_clickable(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx)
            .with_dialects(choices())
            .with_dialect(Some(dialect("postgres", "PostgreSQL", true)), cx)
    });
    draw(cx);

    cx.update(|_window, cx| {
        let model = view.read(cx).status(cx);
        let segment = model
            .segments()
            .iter()
            .find(|segment| segment.slot == Slot::Left && segment.text == "PostgreSQL")
            .expect("左段必须有点名方言的那一段");
        assert_eq!(
            segment.action,
            Some(SegmentAction::PickDialect),
            "方言段必须标成可点（否则选择器没有入口）"
        );
        let left = model.text_for(Slot::Left).unwrap_or_default();
        assert!(
            left.contains("单文档") && left.contains("PostgreSQL"),
            "方言跟在文档形状之后（同属\"这份文档是什么\"）：{left}"
        );
        let right = model.text_for(Slot::Right).unwrap_or_default();
        assert!(
            right.contains("SQL") && !right.contains("PostgreSQL"),
            "语言在右段、方言不得跑到右段：{right}"
        );
    });

    assert!(
        cx.debug_bounds("editor-dialect").is_some(),
        "方言段的触发器必须真画进状态栏（模型有文案不等于有人画控件）"
    );
}

#[gpui_kit::test]
fn set_dialect_switches_the_segment_and_repeating_it_is_a_noop(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx)
            .with_dialects(choices())
            .with_dialect(Some(dialect("postgres", "PostgreSQL", true)), cx)
    });
    draw(cx);

    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).dialect().map(|choice| choice.slug.as_str()),
            Some("postgres")
        );
        assert!(
            view.update(cx, |view, cx| {
                view.set_dialect(dialect("athena", "Athena", true), cx)
            }),
            "换到另一项必须报告已换"
        );
        assert_eq!(
            view.read(cx).dialect().map(|choice| choice.slug.as_str()),
            Some("athena"),
            "视图上的方言跟着换"
        );
        let left = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Left)
            .unwrap_or_default();
        assert!(
            left.contains("Athena") && !left.contains("PostgreSQL"),
            "状态栏跟着换、旧方言不得残留：{left}"
        );
        // 重复点当前项：不重绘（也不该再触发一次落盘）
        assert!(
            !view.update(cx, |view, cx| {
                view.set_dialect(dialect("athena", "Athena", true), cx)
            }),
            "重复点当前方言不该重绘"
        );
    });
}

#[gpui_kit::test]
fn the_document_dialect_reaches_the_highlighter(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select 1; # note\n", window, cx)
            .with_dialects(choices())
            .with_dialect(Some(dialect("postgres", "PostgreSQL", true)), cx)
    });
    draw(cx);

    cx.update(|_window, cx| {
        // 打开时按**文档**方言定档：PostgreSQL 不是"档案默认"，也要落成标准 SQL 而非 unset
        assert_eq!(
            view.read(cx).body().read(cx).sql_dialect(),
            SqlDialect::Generic,
            "打开时文档方言必须交给正文（档案里的 generic 只是默认值）"
        );

        assert!(
            view.update(cx, |view, cx| {
                view.set_dialect(dialect("mysql", "MySQL", true), cx)
            }),
            "换到 MySQL 必须报告已换"
        );

        let plan = view.read(cx).body().read(cx).plan();
        assert_eq!(
            plan,
            HighlightPlan::Sql {
                dialect: SqlDialect::MySql
            },
            "换方言必须换词法档，不能只改状态栏文案"
        );

        // 词法真按这一档走：`#` 在 MySQL 下是注释，在标准 SQL 下不是
        let text = view.read(cx).body().read(cx).text(cx);
        let hash_is_comment = |plan: HighlightPlan| {
            plan_spans(&text, plan).into_iter().any(|span| {
                span.class == TokenClass::Comment && text[span.start..span.end].starts_with('#')
            })
        };
        assert!(hash_is_comment(plan), "MySQL 档必须把 # 着成注释");
        assert!(
            !hash_is_comment(HighlightPlan::Sql {
                dialect: SqlDialect::Generic
            }),
            "标准 SQL 档不得把 # 当注释（否则这条断言证明不了方言生效）"
        );
    });
}

#[gpui_kit::test]
fn only_a_real_choice_announces_dialect_changed(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx)
            .with_dialects(choices())
            .with_dialect(Some(dialect("postgres", "PostgreSQL", true)), cx)
    });
    draw(cx);

    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&seen);
    let _sub = cx.update(|_window, cx| {
        cx.subscribe(&view, move |_view, event: &EditorViewEvent, _cx| {
            if let EditorViewEvent::DialectChanged { dialect, .. } = event {
                sink.borrow_mut().push(dialect.clone());
            }
        })
    });

    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.set_dialect(dialect("athena", "Athena", true), cx)
        });
        view.update(cx, |view, cx| view.clear_dialect(cx));
        assert!(
            view.read(cx).dialect().is_none(),
            "收起后方言值清空（切回 sql 由宿主按便携层重算）"
        );
        let left = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Left)
            .unwrap_or_default();
        assert!(
            !left.contains("Athena") && !left.contains("PostgreSQL"),
            "收起后左段不得再摆方言：{left}"
        );
    });

    assert_eq!(
        seen.borrow().as_slice(),
        ["athena"],
        "只有用户真选了方言才发事件；收起只是一次显示变化，不得冒充选择（否则宿主会把方言写成空的）"
    );
}

/// 刀 6b：非空文档点另一个方言 → 只发"请转译"的宿主请求，**不**先换方言
///
/// 为什么钉这条：用户裁决「方言切换 = 方言转换（预览窗确认）」。若 `request_dialect` 先
/// `set_dialect` 再发命令，用户点取消就会留下"状态栏已写 Athena、正文还是 MySQL 写法"的
/// 中间态——这条用例把两件事的顺序钉死。
#[gpui_kit::test]
fn picking_another_dialect_asks_the_host_to_translate_instead_of_switching(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let seen: Rc<RefCell<Vec<(String, Option<String>, String)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let sink_seen = Rc::clone(&seen);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx)
            .with_dialects(choices())
            .with_dialect(Some(dialect("postgres", "PostgreSQL", true)), cx)
            .with_command_sink(move |command: HostCommand, _window, _cx| {
                let (from, to) = match command.args {
                    Some(HostCommandArgs::TranslateTo { from, to }) => (from, to),
                    // 其余宿主命令（换行 / 编码 / 执行通道）不是方言请求：这里只记 tag
                    Some(_) | None => (None, String::new()),
                };
                sink_seen
                    .borrow_mut()
                    .push((command.tag.to_string(), from, to));
            })
    });
    draw(cx);

    let changed = Rc::new(RefCell::new(Vec::new()));
    let sub_seen = Rc::clone(&changed);
    let _sub = cx.update(|_window, cx| {
        cx.subscribe(&view, move |_view, event: &EditorViewEvent, _cx| {
            if let EditorViewEvent::DialectChanged { dialect, .. } = event {
                sub_seen.borrow_mut().push(dialect.clone());
            }
        })
    });

    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.request_dialect(dialect("athena", "Athena", true), window, view_cx);
        });
    });

    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).dialect().map(|choice| choice.slug.as_str()),
            Some("postgres"),
            "确认之前方言不得先跳过去"
        );
    });
    assert!(
        changed.borrow().is_empty(),
        "确认之前不发 DialectChanged（宿主不会把没确认的方言写成文件里的值）"
    );
    let got = seen.borrow();
    assert_eq!(
        got.len(),
        1,
        "宿主必须收到且只收到一条「请转译」的请求，实际：{got:?}"
    );
    assert_eq!(got[0].0, "sql.translate.to", "标签就是状态栏换方言那一条");
    assert_eq!(
        got[0].1.as_deref(),
        Some("postgres"),
        "源方言要带出来（宿主不回读视图）"
    );
    assert_eq!(got[0].2, "athena", "目标方言就是用户点的那一项");
}

/// 空文档没有可转的内容：直接落方言，不必弹窗绕一圈
#[gpui_kit::test]
fn picking_a_dialect_on_an_empty_document_switches_directly(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let fired = Rc::new(RefCell::new(Vec::new()));
    let sink_fired = Rc::clone(&fired);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "  \n", window, cx)
            .with_dialects(choices())
            .with_dialect(Some(dialect("postgres", "PostgreSQL", true)), cx)
            .with_command_sink(move |command: HostCommand, _window, _cx| {
                sink_fired.borrow_mut().push(command.tag.to_string());
            })
    });
    draw(cx);

    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.request_dialect(dialect("athena", "Athena", true), window, view_cx);
        });
    });

    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).dialect().map(|choice| choice.slug.as_str()),
            Some("athena"),
            "空文档直接换方言"
        );
    });
    assert!(
        fired.borrow().is_empty(),
        "空文档不该开转译窗（没有语句可转）"
    );
}

/// 确认一次转译：正文与方言**一起**换（状态栏入口「替换并切换方言」的落点）
#[gpui_kit::test]
fn confirming_a_translation_swaps_the_text_and_the_dialect_together(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select 1;", window, cx)
            .with_dialects(choices())
            .with_dialect(Some(dialect("postgres", "PostgreSQL", true)), cx)
    });
    draw(cx);

    let applied = cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.apply_translation(
                "select 2;\n",
                Some(dialect("athena", "Athena", true)),
                window,
                view_cx,
            )
        })
    });
    assert!(applied, "可写文档应当落地");

    cx.update(|_window, cx| {
        assert_eq!(view.read(cx).text(cx), "select 2;\n", "正文换成转译结果");
        assert_eq!(
            view.read(cx).dialect().map(|choice| choice.slug.as_str()),
            Some("athena"),
            "方言必须跟着换成转译目标（否则文件里记的写法与正文不符）"
        );
    });
}

/// 只读文档：正文没换成时**也不换方言**（不能出现"方言跳了、正文没换"）
#[gpui_kit::test]
fn a_read_only_document_refuses_the_translation_and_keeps_the_dialect(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(read_only_panel(), &SQL_PROFILE, "select 1;", window, cx)
            .with_dialects(choices())
            .with_dialect(Some(dialect("postgres", "PostgreSQL", true)), cx)
    });
    draw(cx);

    let applied = cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.apply_translation(
                "select 2;\n",
                Some(dialect("athena", "Athena", true)),
                window,
                view_cx,
            )
        })
    });
    assert!(!applied, "只读文档必须拒绝");

    cx.update(|_window, cx| {
        assert_eq!(view.read(cx).text(cx), "select 1;", "拒绝之后正文不得变");
        assert_eq!(
            view.read(cx).dialect().map(|choice| choice.slug.as_str()),
            Some("postgres"),
            "拒绝之后方言也不得动"
        );
    });
}

/// 选区转译只动那一段：区间外的正文与文档方言都不变
#[gpui_kit::test]
fn a_range_translation_only_touches_the_selected_bytes(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let text = "select 1;\nselect 2;";
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, text, window, cx)
            .with_dialects(choices())
            .with_dialect(Some(dialect("postgres", "PostgreSQL", true)), cx)
    });
    draw(cx);

    let start = text.find("select 2").expect("第二条");
    let end = text.len();
    let applied = cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.apply_translation_in_range((start, end), "select 2;", "select 3;", window, view_cx)
        })
    });
    assert!(applied, "区间对得上就应当落地");

    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).text(cx),
            "select 1;\nselect 3;",
            "只替换选区，前一行的正文不许动"
        );
        assert_eq!(
            view.read(cx).dialect().map(|choice| choice.slug.as_str()),
            Some("postgres"),
            "选区转译不换文档方言（方言是整篇的属性）"
        );
    });
}

/// 文档在开窗后被改过：区间里的文本已经不是当初那段，必须拒写
#[gpui_kit::test]
fn a_range_translation_is_refused_once_the_range_moved(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel(), &SQL_PROFILE, "select 1;\nselect 2;", window, cx)
    });
    draw(cx);

    let applied = cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.apply_translation_in_range((0, 9), "select 9;", "select 3;", window, view_cx)
        })
    });
    assert!(!applied, "区间内容对不上就拒写");

    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).text(cx),
            "select 1;\nselect 2;",
            "拒写之后正文保持原样"
        );
    });
}

/// 会话快照里的连接方言必须真的流到状态栏：不一致时左段出警告色的对照段
#[gpui_kit::test]
fn the_connection_dialect_reaches_the_status_bar_as_a_warning_contrast(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel_with_connection_dialect("PostgreSQL"),
            &SQL_PROFILE,
            "select 1;",
            window,
            cx,
        )
        .with_dialects(choices())
        .with_dialect(Some(dialect("mysql", "MySQL", true)), cx)
    });
    draw(cx);

    cx.update(|_window, cx| {
        let model = view.read(cx).status(cx);
        let left = model.text_for(Slot::Left).unwrap_or_default();
        assert!(left.contains("MySQL"), "文档方言仍要摆：{left}");
        assert!(
            left.contains("连接 PostgreSQL"),
            "连接方言必须从会话快照流到左段：{left}"
        );
        assert_eq!(
            model.tone_for(Slot::Left),
            Tone::Warning,
            "不一致时左段整体压到警告色"
        );
    });
}
