// 责任: M5-3a 的窗口级断言——面板真能挂进窗口并出帧；正文读写走内核、工具栏/状态栏按内容模型出、
// 命令经注入出口发出、只读位真的落到内核。这是新 ui 第一个 `Render` 类型的回归。
//!
//! 纪律：`#[gpui_kit::test]` 下**不通配导入**（`use gpui_kit::*` 会把 `test` 宏带进来，
//! 与属性宏自相残杀）；实体访问一律包在 `cx.update(|window, cx| …)` 里。
//!
//! 不拆理由: 全套共用 `sql_panel` / `draw` 两个夹具与同一个"建窗口 → 出帧 → 断言"生命周期，
//! 拆成多个文件就得把它们提升成公共测试模块（测试专用 crate 或 `#[path]` 模块），换来的只是
//! 每套多一个 `mod` 声明；按命令族拆反而会切断"同一视图上先改后验"的连续性。
//!
//! 例外（刀 2）: 工具栏右簇与状态栏语言段那几条搬到了 `tests/panel_toolbar_chrome.rs`——
//! 本文件已顶到门禁 ⑦ 的 1200 行硬拦，那是唯一一次"为了让文件留在规模线内"的拆分；
//! 那边自带同样的小夹具，理由见该文件头。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use editor_model::channel::ExecChannel;
use editor_model::command::{Place, SpecView};
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::readonly::ReadOnly;
use editor_model::recovery::SavedDoc;
use editor_model::session::BackendKind;
use editor_model::spec::{DocSpec, Shape};
use editor_model::toolbar::{ToolbarItemId, ToolbarLayout};
use gpui_kit::{App, TestAppContext, Window};
use rds_editor_ui::body::Refusal;
use rds_editor_ui::chrome::status_bar::Slot;
use rds_editor_ui::panel::{
    DocView, EditorPanel, EditorView, HostCommand, Landing, SessionView, handled_action,
};

fn sql_panel(read_only: bool, dirty: bool) -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-1"),
        SpecView::new(Shape::Single, editor_model::lang::registry::SQL),
        DocView::new("query.sql", 1)
            .with_dirty(dirty)
            .with_read_only(read_only),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

/// 宿主推锁（项目锁 / 连接策略）：**面板快照与内核只读位一起翻**，原因落在工具栏锁的 tooltip。
///
/// 这条要的是"不重开文档也能变"：只翻快照不翻内核，状态栏写着"只读"、正文照样能敲，
/// 是最糟的一种不一致。用户裁决「锁只放工具栏右侧、状态栏不重复只读事实」，
/// 所以原因的断言点在右簇（不可点时的 tooltip），不在状态栏文案。
#[gpui_kit::test]
fn a_pushed_lock_reaches_the_kernel_and_the_badge(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(false, false),
            &SQL_PROFILE,
            "select 1;",
            window,
            cx,
        )
    });
    draw(cx);

    cx.update(|_window, cx| {
        assert!(!view.read(cx).body().read(cx).read_only(), "初始可编辑");
        let right = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Right)
            .expect("右段");
        assert!(!right.contains("只读"), "可编辑时不摆只读徽标：{right}");
    });

    // 上锁（项目维度）→ 内核立刻不可编辑，工具栏锁按下且不可点（tooltip 给原因）
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.set_lock(ReadOnly::NONE.with_project(true), cx)
        });
    });
    draw(cx);
    cx.update(|_window, cx| {
        assert!(
            view.read(cx).body().read(cx).read_only(),
            "只读位必须落到内核，否则正文还能敲字"
        );
        let right = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Right)
            .expect("右段");
        assert!(!right.contains("只读"), "状态栏不重复只读事实：{right}");
        let cluster = view.read(cx).right_cluster();
        assert!(cluster.locked(), "项目锁 → 锁按钮按下");
        assert!(
            !cluster.lock_clickable(),
            "项目锁不是用户能解的，按钮必须置灰"
        );
        assert!(
            cluster.lock_tooltip().contains("项目只读模式"),
            "tooltip 要说清是哪一维锁着：{}",
            cluster.lock_tooltip()
        );
    });

    // 解锁 → 同一份视图立刻恢复（"关了项目还打不了字"由这一条挡住）
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.set_lock(ReadOnly::NONE, cx));
    });
    draw(cx);
    cx.update(|_window, cx| {
        assert!(
            !view.read(cx).body().read(cx).read_only(),
            "解锁后正文恢复可编辑"
        );
        let right = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Right)
            .expect("右段");
        assert!(!right.contains("只读"), "徽标随解锁撤掉：{right}");
        assert!(!view.read(cx).right_cluster().locked(), "锁按钮随解锁抬起");
    });
}

/// 会话恢复（N5-4a）：文本 / 光标 / 选区三项按快照落回，次序是「光标先、选区后」。
#[gpui_kit::test]
fn a_snapshot_restores_text_caret_and_selection(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(false, false), &SQL_PROFILE, "", window, cx)
    });

    let snapshot = SavedDoc {
        key: "d:/proj/a.sql".into(),
        path: Some(PathBuf::from("d:/proj/a.sql")),
        spec: DocSpec::single(SQL),
        channel: ExecChannel::Source,
        connection: None,
        // 光标 9 = 第二行行首（"\n" 在索引 8）；选区 0..7 选第一行的词
        content: "select 1\nselect 2".into(),
        cursor: 9,
        selection: Some((0, 7)),
        schema: None,
        tab_size: None,
        hard_tabs: None,
        toolbar: None,
    };
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.restore(&snapshot, window, cx));
    });
    draw(cx);

    cx.update(|_window, cx| {
        let view = view.read(cx);
        assert_eq!(view.text(cx), "select 1\nselect 2", "正文必须是会话内容");
        let selection = view.body().read(cx).state().read(cx).selected_range();
        assert_eq!(selection, 0..7, "选区必须是快照里的字节区间");
        // 内核是**单光标**语义：有选区时光标落在选区末端（`set_selected_range` 的 end），
        // 快照里那个独立 cursor 只在"无选区"时才决定落点——与旧 `restore_session` 同一次序。
        assert_eq!(view.cursor_position(cx), (0, 7), "有选区时光标跟选区末端走");
    });
}

/// 无选区时光标必须真落到快照那一处（这一条才验证 `reveal` 的字节→行列换算）
#[gpui_kit::test]
fn a_snapshot_without_a_selection_puts_the_caret_where_it_was(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(false, false), &SQL_PROFILE, "", window, cx)
    });

    let snapshot = SavedDoc {
        key: "d:/proj/a.sql".into(),
        path: Some(PathBuf::from("d:/proj/a.sql")),
        spec: DocSpec::single(SQL),
        channel: ExecChannel::Source,
        connection: None,
        content: "select 1\nselect 2".into(),
        cursor: 9,
        selection: None,
        schema: None,
        tab_size: None,
        hard_tabs: None,
        toolbar: None,
    };
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.restore(&snapshot, window, cx));
    });
    draw(cx);
    // 首帧前没有布局，`reveal` 把落点排到下一帧；再出一帧才算落定
    draw(cx);

    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).cursor_position(cx),
            (1, 0),
            "光标 9 必须落成第 2 行行首（0 起）"
        );
        let selection = view
            .read(cx)
            .body()
            .read(cx)
            .state()
            .read(cx)
            .selected_range();
        assert!(selection.is_empty(), "没选区的快照不该恢复出选区");
    });
}

#[gpui_kit::test]
fn panel_mounts_in_a_window_and_draws(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(false, false),
            &SQL_PROFILE,
            "SELECT 1;",
            window,
            cx,
        )
    });
    draw(cx);

    // 挂进窗口后真出帧、且状态栏/工具栏都有内容（空工具栏说明命令表没接上）
    cx.update(|_window, cx| {
        let view = view.read(cx);
        assert_eq!(view.document_id().as_str(), "doc-1");
        assert!(!view.toolbar(cx).is_empty(), "工具栏不得为空");
    });
}

#[gpui_kit::test]
fn toolbar_offers_every_toolbar_command_exactly_once(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(false, true), &SQL_PROFILE, "", window, cx)
    });
    draw(cx);

    cx.update(|_window, cx| {
        let model = view.read(cx).toolbar(cx);
        let ids: Vec<&str> = model.entries().map(|e| e.id.as_str()).collect();
        // 工具栏 = 布局的可见段（唯一按钮来源；模式控件是控件不算格子）
        let toolbar_commands: Vec<&str> = editor_model::command::placed(Place::Toolbar)
            .map(|command| command.id.as_str())
            .collect();
        for id in &ids {
            assert!(toolbar_commands.contains(id), "{id} 不在工具栏命令集合里");
        }
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len(), "同一命令不得出现两次");
        assert!(
            !ids.contains(&"editor.execute-current"),
            "默认布局里「执行当前语句」是隐藏项，不得摆出来"
        );
        for entry in model.entries() {
            assert!(
                handled_action(entry.action),
                "工具栏动作 {} 没有处理器",
                entry.action
            );
        }
        // 脏文档：保存命令必须可点；有连接：执行命令必须可点
        let save = model
            .entries()
            .find(|e| e.id.as_str() == "editor.save")
            .expect("保存命令在工具栏的文件段");
        assert!(save.enabled, "脏文档的保存必须可点");
    });
}

#[gpui_kit::test]
fn toolbar_click_and_fire_share_the_same_sink(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let fired: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = {
        let fired = Rc::clone(&fired);
        move |command: HostCommand, _: &mut Window, _: &mut App| {
            fired.borrow_mut().push(command.tag)
        }
    };
    let (view, cx) = cx.add_window_view(move |window, cx| {
        EditorView::new(
            sql_panel(false, true),
            &SQL_PROFILE,
            "SELECT 1;",
            window,
            cx,
        )
        .with_command_sink(sink)
    });
    draw(cx);

    // 宿主取出的出口就是工具栏那一枚（同一 `Rc`），按下与 `fire` 走同一个函数
    let sink = cx.update(|_window, cx| view.read(cx).command_sink());
    let sink = sink.expect("已注入的出口必须取得到");
    let command = |tag: &'static str| HostCommand {
        tag,
        args: None,
        text: "SELECT 1;".to_string(),
        offsets: vec![0],
        selection: None,
    };
    cx.update(|window, cx| sink(command("run.execute"), window, cx));
    cx.update(|window, cx| sink(command("doc.save"), window, cx));
    assert_eq!(fired.borrow().as_slice(), ["run.execute", "doc.save"]);
}

#[gpui_kit::test]
fn panel_landing_splits_local_commands_from_host_commands(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let fired: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = {
        let fired = Rc::clone(&fired);
        move |command: HostCommand, _: &mut Window, _: &mut App| {
            fired.borrow_mut().push(command.tag)
        }
    };
    let (view, cx) = cx.add_window_view(move |window, cx| {
        EditorView::new(
            sql_panel(false, false),
            &SQL_PROFILE,
            "select 1;\n",
            window,
            cx,
        )
        .with_command_sink(sink)
    });
    draw(cx);

    // 行注释是面板内能力：就地改内核文本，不绕道宿主
    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            let state = view.body().read(view_cx).state().clone();
            state.update(view_cx, |state, inner| {
                state.set_selected_range(0..9, inner)
            });
        });
        let landing = view.update(cx, |view, view_cx| {
            view.handle("edit.toggle-comment", window, view_cx)
        });
        assert_eq!(landing, Landing::Done, "注释必须由面板就地完成");
    });
    cx.update(|_window, cx| {
        assert!(
            view.read(cx).text(cx).contains("--"),
            "注释改动必须落到内核文本：{}",
            view.read(cx).text(cx)
        );
    });
    assert!(
        fired.borrow().is_empty(),
        "面板内能力不得绕道宿主出口：{:?}",
        fired.borrow()
    );

    // 宿主类（保存 / 执行）交注入出口，落点如实回报
    cx.update(|window, cx| {
        let landing = view.update(cx, |view, view_cx| {
            view.handle("run.execute", window, view_cx)
        });
        assert_eq!(landing, Landing::Host);
    });
    assert_eq!(fired.borrow().as_slice(), ["run.execute"]);

    // 面板状态类（书签）本层就地落地：切换真改面板状态，且不绕宿主
    cx.update(|window, cx| {
        let landing = view.update(cx, |view, view_cx| {
            view.handle("nav.toggle-bookmark", window, view_cx)
        });
        assert_eq!(landing, Landing::Done, "书签切换由面板自己完成");
        assert!(
            view.read(cx).panel().state().has_bookmark(0),
            "切换必须落到面板书签集合（光标在 0 行）"
        );
    });
    assert_eq!(
        fired.borrow().as_slice(),
        ["run.execute"],
        "书签不得绕道宿主"
    );
    // 表外标签：未路由
    cx.update(|window, cx| {
        let landing = view.update(cx, |view, view_cx| {
            view.handle("no.such-action", window, view_cx)
        });
        assert_eq!(landing, Landing::Unrouted);
    });
}

#[gpui_kit::test]
fn read_only_refuses_comment_edits_and_leaves_text_untouched(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(true, false),
            &SQL_PROFILE,
            "select 1;\n",
            window,
            cx,
        )
    });
    draw(cx);

    cx.update(|window, cx| {
        let landing = view.update(cx, |view, view_cx| {
            view.handle("edit.toggle-comment", window, view_cx)
        });
        assert_eq!(landing, Landing::Refused(Refusal::ReadOnly));
    });
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).text(cx),
            "select 1;\n",
            "被拦的动作不得改动只读文档"
        );
    });
}

#[gpui_kit::test]
fn host_action_without_sink_reports_no_host_instead_of_silence(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(false, false),
            &SQL_PROFILE,
            "select 1;\n",
            window,
            cx,
        )
    });
    draw(cx);

    cx.update(|window, cx| {
        let landing = view.update(cx, |view, view_cx| view.handle("doc.save", window, view_cx));
        assert_eq!(landing, Landing::NoHost, "未注入宿主出口必须可见，不得静默");
    });
}

#[gpui_kit::test]
fn edits_land_in_the_kernel_and_read_back(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(false, false), &SQL_PROFILE, "", window, cx)
    });
    draw(cx);

    cx.update(|_window, cx| assert_eq!(view.read(cx).text(cx), ""));
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.set_text("SELECT 42;", window, cx));
    });
    draw(cx);
    cx.update(|_window, cx| assert_eq!(view.read(cx).text(cx), "SELECT 42;"));
}

#[gpui_kit::test]
fn read_only_document_reaches_the_kernel(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(true, false),
            &SQL_PROFILE,
            "SELECT 1;",
            window,
            cx,
        )
    });
    draw(cx);

    cx.update(|_window, cx| {
        let v = view.read(cx);
        let body = v.body().read(cx);
        assert!(body.read_only(), "只读位必须先落在正文模型上");
        // 内核的值由 `Render` 每帧写入（0.10.0 的 `Input::render` 会覆盖内核只读位），
        // 所以断言点必须在出帧之后——正是本用例的价值：只在内核上设值是不够的。
        assert!(!body.state().read(cx).is_editable(), "只读位必须落到内核");
        // 用户裁决：只读事实只在工具栏锁上表达，状态栏不重复（两处都写会模糊"谁说了算"）
        let status = v.status(cx);
        assert!(
            !status
                .text_for(Slot::Right)
                .unwrap_or_default()
                .contains("只读"),
            "只读文档的状态栏不得再摆只读徽标"
        );
        assert!(
            v.right_cluster().locked(),
            "只读文档的工具栏锁必须按下（唯一的只读事实来源）"
        );
    });
}

#[gpui_kit::test]
fn status_bar_reports_executor_and_shape(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(false, false),
            &SQL_PROFILE,
            "SELECT 1;",
            window,
            cx,
        )
    });
    draw(cx);

    cx.update(|_window, cx| {
        let status = view.read(cx).status(cx);
        let left = status.text_for(Slot::Left).unwrap_or_default();
        let center = status.text_for(Slot::Center).unwrap_or_default();
        assert!(left.contains("query.sql"), "左段必须是文档标题：{left}");
        assert!(left.contains("单文档"), "左段要带文档形态：{left}");
        assert!(center.contains("SQL 连接"), "中段必须是执行器：{center}");
    });
}

#[gpui_kit::test]
fn reveal_lands_the_caret_on_the_line_and_scrolls_it_into_view(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // 300 行、窗口放不下：能看见第 200 行只能是内核滚过去的，不是"恰好都在视口里"
    let text: String = (0..300).map(|i| format!("select {i};\n")).collect();
    let (view, cx) = cx.add_window_view(move |window, cx| {
        EditorView::new(sql_panel(false, false), &SQL_PROFILE, text, window, cx)
    });

    // 首帧**之前**定位：内核还没有布局，滚动会落空——面板层负责排到本帧之后再跑一次
    cx.update(|window, cx| view.update(cx, |view, cx| view.reveal(200, 0, window, cx)));
    draw(cx); // 帧 1：出布局，帧末回调再定位一次
    draw(cx); // 帧 2：应用滚动

    cx.update(|_window, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.cursor_position(cx),
            (200, 0),
            "光标必须落在第 200 行行首（0 起）"
        );
        let body = view.body().read(cx);
        assert!(body.has_layout(cx), "出帧后内核必须有布局");
        let visible = body
            .state()
            .read(cx)
            .visible_row_range()
            .expect("有布局就必须给得出可见行区间");
        assert!(
            visible.contains(&200),
            "目标行必须滚进视口，可见区间是 {visible:?}"
        );
        // 状态栏读的是内核同一份行列（界面按 1 基显示）
        let right = view.status(cx).text_for(Slot::Right).unwrap_or_default();
        assert!(
            right.contains("Ln 201, Col 1"),
            "状态栏要显示内核行列：{right}"
        );
    });
}

#[gpui_kit::test]
fn bookmark_toggle_writes_panel_state_and_leaves_the_document_alone(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(false, false),
            &SQL_PROFILE,
            "SELECT 1;\n",
            window,
            cx,
        )
    });
    draw(cx);

    cx.update(|window, cx| {
        let first = view.update(cx, |view, view_cx| {
            view.handle("nav.toggle-bookmark", window, view_cx)
        });
        assert_eq!(first, Landing::Done, "书签切换是面板内能力");
    });
    // 中间态必须断言：只看"切两次回到无书签"会被"从不落状态"的实现在单点上骗过
    cx.update(|_window, cx| {
        assert!(
            view.read(cx).panel().state().has_bookmark(0),
            "第一次切换必须把书签打上（光标在 0 行）"
        );
    });
    cx.update(|window, cx| {
        let second = view.update(cx, |view, view_cx| {
            view.handle("nav.toggle-bookmark", window, view_cx)
        });
        assert_eq!(second, Landing::Done, "再切一次同样就地完成");
    });
    cx.update(|_window, cx| {
        let view = view.read(cx);
        assert!(
            !view.panel().state().has_bookmark(0),
            "同一行切两次必须回到无书签"
        );
        assert_eq!(view.text(cx), "SELECT 1;\n", "书签不得改动文档文本");
        assert!(!view.panel().doc().dirty(), "书签不得把文档推脏");
    });
}

#[gpui_kit::test]
fn bookmark_navigation_cycles_and_reveals_the_target_line(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let text = "SELECT 1;\nSELECT 2;\nSELECT 3;\nSELECT 4;\nSELECT 5;\nSELECT 6;\n";
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(false, false), &SQL_PROFILE, text, window, cx)
    });
    draw(cx);

    // 无书签：不报错、光标不动（命令谓词管可点性，落点如实说"做完"）
    cx.update(|window, cx| {
        let landing = view.update(cx, |view, view_cx| {
            view.handle("nav.next-bookmark", window, view_cx)
        });
        assert_eq!(landing, Landing::Done, "无书签也不该报未接线");
    });
    cx.update(|_window, cx| {
        assert_eq!(view.read(cx).cursor_position(cx).0, 0, "无书签时不动光标");
    });

    // 预置行 2 / 4 的书签，光标回行 0
    cx.update(|_window, cx| {
        view.update(cx, |view, _cx| {
            view.panel_mut().state_mut().toggle_bookmark(2);
            view.panel_mut().state_mut().toggle_bookmark(4);
        });
    });
    cx.update(|_window, cx| {
        view.update(cx, |view, view_cx| {
            let state = view.body().read(view_cx).state().clone();
            state.update(view_cx, |state, inner| {
                state.set_selected_range(0..1, inner)
            });
        });
    });

    // 下一个：2 → 4 → 绕回 2
    let next = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|window, cx| {
            let landing = view.update(cx, |view, view_cx| {
                view.handle("nav.next-bookmark", window, view_cx)
            });
            assert_eq!(landing, Landing::Done);
        });
        cx.update(|_window, cx| view.read(cx).cursor_position(cx).0)
    };
    let hop = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|window, cx| {
            let landing = view.update(cx, |view, view_cx| {
                view.handle("nav.prev-bookmark", window, view_cx)
            });
            assert_eq!(landing, Landing::Done);
        });
        cx.update(|_window, cx| view.read(cx).cursor_position(cx).0)
    };

    assert_eq!(next(cx), 2, "第一个严格大于光标行的书签");
    assert_eq!(next(cx), 4, "继续向后");
    assert_eq!(next(cx), 2, "到末尾回绕到第一个");
    assert_eq!(hop(cx), 4, "上一个：从 2 回绕到最后一个 4");
    assert_eq!(hop(cx), 2, "继续向前");
}

/// 跳转落地后把**有说明**的那一行的说明钉在 gutter 上（内核 `set_gutter_note_pin`）
///
/// 为什么钉这条：这条能力 2026-11-08 在旧栈交付过（backlog §15.10），迁到 `rds-editor-ui`
/// 后调用方丢了——vendor 的 `set_gutter_note_pin` 与「指针一动即让位」都还在，只有应用层
/// 不再调用。没有这层断言，下次重构还会悄悄丢一次。
#[gpui_kit::test]
fn bookmark_navigation_pins_the_note_of_the_target_line(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let text = "SELECT 1;\nSELECT 2;\nSELECT 3;\nSELECT 4;\nSELECT 5;\n";
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(false, false), &SQL_PROFILE, text, window, cx)
    });
    draw(cx);

    // 行 2 带说明、行 4 只有书签；光标回行 0
    cx.update(|_window, cx| {
        view.update(cx, |view, _cx| {
            view.panel_mut().state_mut().toggle_bookmark(2);
            view.panel_mut()
                .state_mut()
                .set_bookmark_note(2, Some("结算口径".to_string()));
            view.panel_mut().state_mut().toggle_bookmark(4);
        });
    });
    cx.update(|_window, cx| {
        view.update(cx, |view, view_cx| {
            let state = view.body().read(view_cx).state().clone();
            state.update(view_cx, |state, inner| {
                state.set_selected_range(0..1, inner)
            });
        });
    });

    let pin_after_next = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|window, cx| {
            let landing = view.update(cx, |view, view_cx| {
                view.handle("nav.next-bookmark", window, view_cx)
            });
            assert_eq!(landing, Landing::Done);
        });
        cx.update(|_window, cx| {
            let body = view.read(cx).body().read(cx);
            let pin = body.state().read(cx).gutter_note_pin();
            (view.read(cx).cursor_position(cx).0, pin)
        })
    };

    assert_eq!(
        pin_after_next(cx),
        (2, Some(2)),
        "跳到带说明的书签行：说明要被钉住（指针不动也看得见）"
    );
    assert_eq!(
        pin_after_next(cx),
        (4, None),
        "跳到没有说明的书签行：不 pin，避免留一个空气泡"
    );
}

#[gpui_kit::test]
fn a_keystroke_reaches_the_new_stack_through_the_action_type(cx: &mut TestAppContext) {
    use gpui_kit::KeyBinding;

    cx.update(gpui_kit::init);
    // 键位表的唯一注册点仍是 `crates/app`；这里只把同一条绑定装进测试 App，
    // 验的是"动作类型 → `on_action` → `handle`"这条链（不是验 app 的键位表）
    cx.update(|cx| {
        cx.bind_keys([KeyBinding::new(
            "ctrl-shift-b",
            rds_editor_ui::commands::ToggleBookmark,
            Some("editor"),
        )]);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(false, false),
            &SQL_PROFILE,
            "SELECT 1;\n",
            window,
            cx,
        )
    });
    draw(cx);

    // 焦点落在面板根：`key_context("editor")` 挂在它上面，动作才沿焦点路径命中
    cx.update(|window, cx| {
        let handle = view.read(cx).focus().clone();
        window.focus(&handle, cx);
    });
    cx.simulate_keystrokes("ctrl-shift-b");
    draw(cx);

    cx.update(|_window, cx| {
        let view = view.read(cx);
        assert!(
            view.panel().state().has_bookmark(0),
            "键位必须经动作类型落到新栈（否则动作类型与 on_action 有一处没接上）"
        );
        assert_eq!(view.text(cx), "SELECT 1;\n", "书签键不得改动文本");
    });
}

/// 整篇替换（方言转译确认）走内核 `replace_all`：用户一次 `Ctrl+Z` 就回原文。
///
/// 为什么钉这条：`set_text` 那条路清撤销栈（装载新文本的口径）；转译确认若误用 `set_text`，
/// 用户改完就再也撤不回去——这正是本刀最容易写错的一处。
#[gpui_kit::test]
fn replacing_the_whole_text_is_one_undo_step(cx: &mut TestAppContext) {
    use gpui_kit::Focusable as _;

    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(false, false),
            &SQL_PROFILE,
            "SELECT 1;\n",
            window,
            cx,
        )
    });
    draw(cx);

    let applied = cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.replace_text_keeping_undo("SELECT 2;\n", window, view_cx)
        })
    });
    assert!(applied, "可写文档必须写进去");
    draw(cx);
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).text(cx)),
        "SELECT 2;\n"
    );

    // 焦点落进内核，`ctrl-z` 才走到 `InputState` 的撤销动作
    cx.update(|window, cx| {
        let state = view.read(cx).editor_state(cx);
        let handle = state.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
    cx.simulate_keystrokes("ctrl-z");
    draw(cx);
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).text(cx)),
        "SELECT 1;\n",
        "一次撤销就该回原文（不是退到半截）"
    );
}

/// 只读文档：替换入口自己再挡一次（谓词置灰是第一道，真值以这里为准）。
#[gpui_kit::test]
fn a_read_only_view_refuses_the_whole_text_replacement(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(true, false),
            &SQL_PROFILE,
            "SELECT 1;\n",
            window,
            cx,
        )
    });
    draw(cx);

    let applied = cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.replace_text_keeping_undo("SELECT 2;\n", window, view_cx)
        })
    });
    assert!(!applied, "只读文档必须拒绝");
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).text(cx)),
        "SELECT 1;\n",
        "拒绝之后文本不得变"
    );
}

#[gpui_kit::test]
fn bookmark_note_dialog_opens_on_the_cursor_line_and_saves_the_label(cx: &mut TestAppContext) {
    use gpui_kit::component::Root;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::{AppContext as _, Entity};

    cx.update(gpui_kit::init);
    // 对话框归窗口 Root 的插件层（`WindowState`）：不装这一层，`open_dialog` 会当场报
    // "component window state is missing"。生产里 `main.rs` 装，测试里本套自己装
    cx.update(gpui_kit::component::init);
    // 每行 10 字节：第 2 行行首 = 20
    let text = "SELECT a;\nSELECT b;\nSELECT c;\n";
    // 窗口必须由 `Root` 包一层，插件层才挂得上；被包的视图经 slot 取出（`add_window_view`
    // 返回的是包装后的实体）
    let slot: Rc<RefCell<Option<Entity<EditorView>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_root, cx) = cx.add_window_view(move |window, cx| {
        let view =
            cx.new(|cx| EditorView::new(sql_panel(false, false), &SQL_PROFILE, text, window, cx));
        *slot_in.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("视图已建");
    draw(cx);

    // 光标落到第 2 行，再开说明框：命令必须在窗口对话框栈里真开一个窗
    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| view.reveal(2, 0, window, view_cx));
    });
    draw(cx);
    draw(cx);
    cx.update(|window, cx| {
        let landing = view.update(cx, |view, view_cx| {
            view.handle("nav.bookmark-note", window, view_cx)
        });
        assert_eq!(landing, Landing::Done, "说明弹窗是面板内能力");
        assert!(window.has_active_dialog(cx), "说明框必须真开在窗口对话框层");
        window.close_all_dialogs(cx);
    });

    // headless 点不到对话框层：直接走「保存」同一个入口（不是另写一段落状态逻辑）
    cx.update(|_window, cx| {
        let applied = view.update(cx, |view, view_cx| {
            view.apply_bookmark_note(2, "为什么收起", view_cx)
        });
        assert!(applied, "有改动就必须写进去");
        let view = view.read(cx);
        assert_eq!(
            view.panel().state().bookmark_note(2),
            Some("为什么收起"),
            "说明必须落在光标那一行（0 起第 2 行）"
        );
        assert!(
            view.panel().state().has_bookmark(2),
            "写说明即落书签：说明不能挂在不存在的书签上"
        );
    });
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).body().read(cx).gutter_marks(cx)),
        vec![20..29],
        "落说明后该行必须出现在 gutter（整行区间，画成竖条）"
    );

    // 清空说明 = 书签退化成纯行号标记（书签留着，说明没了）
    cx.update(|_window, cx| {
        let applied = view.update(cx, |view, view_cx| {
            view.apply_bookmark_note(2, "   ", view_cx)
        });
        assert!(applied, "把已有的说明清空是真实改动");
        let view = view.read(cx);
        assert_eq!(view.panel().state().bookmark_note(2), None, "说明必须清掉");
        assert!(view.panel().state().has_bookmark(2), "清说明不得顺手摘书签");
    });

    // 本来就没说明又清空一遍：什么都没变，不写（否则会话里会凭空多出一个空说明）
    cx.update(|_window, cx| {
        let applied = view.update(cx, |view, view_cx| view.apply_bookmark_note(2, "", view_cx));
        assert!(!applied, "无改动不得回报已写");
    });

    cx.update(|_window, cx| {
        let view = view.read(cx);
        assert_eq!(view.text(cx), text, "写说明不得改动文档文本");
        assert!(!view.panel().doc().dirty(), "写说明不得把文档推脏");
    });
}

#[gpui_kit::test]
fn bookmark_note_rejects_overlong_text_and_ignores_noops(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(false, false),
            &SQL_PROFILE,
            "SELECT 1;\n",
            window,
            cx,
        )
    });
    draw(cx);

    // 超长（上限 120 字）：不写、不截断、不落书签
    let overlong = "字".repeat(rds_editor_ui::dialogs::bookmark_note::MAX_CHARS + 1);
    cx.update(|_window, cx| {
        let applied = view.update(cx, |view, view_cx| {
            view.apply_bookmark_note(0, &overlong, view_cx)
        });
        assert!(!applied, "超长说明必须拒绝，而不是静默截断");
        let view = view.read(cx);
        assert_eq!(
            view.panel().state().bookmark_note(0),
            None,
            "拒绝时状态一动不动"
        );
        assert!(
            !view.panel().state().has_bookmark(0),
            "拒绝时不得顺手打书签"
        );
    });

    // 同值重复保存（含首尾空白差异）都是无改动
    cx.update(|_window, cx| {
        assert!(view.update(cx, |view, view_cx| {
            view.apply_bookmark_note(0, "abc", view_cx)
        }));
        assert!(
            !view.update(cx, |view, view_cx| view
                .apply_bookmark_note(0, "abc", view_cx)),
            "同值不算改动"
        );
        assert!(
            !view.update(cx, |view, view_cx| view
                .apply_bookmark_note(0, "  abc  ", view_cx)),
            "只差首尾空白也不算改动"
        );
    });
}

#[gpui_kit::test]
fn bookmark_gutter_marks_follow_the_toggle_command(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // 每行 10 字节（`SELECT a;` 9 字节 + 换行）：第 2 行行首 = 20，记号位置算得出来
    let text = "SELECT a;\nSELECT b;\nSELECT c;\n";
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(false, false), &SQL_PROFILE, text, window, cx)
    });
    draw(cx);

    // 0) 初建只有条带、没有记号（空集合 ≠ 没建集合）
    cx.update(|_window, cx| {
        let marks = view.read(cx).body().read(cx).gutter_marks(cx);
        assert!(marks.is_empty(), "初建不得有任何 gutter 记号：{marks:?}");
    });

    let goto = |cx: &mut gpui_kit::VisualTestContext, line: usize| {
        cx.update(|window, cx| {
            view.update(cx, |view, view_cx| view.reveal(line, 0, window, view_cx));
        });
        draw(cx); // 帧 1：出布局，帧末回调再定位一次
        draw(cx); // 帧 2：应用滚动
        cx.update(|_window, cx| {
            let at = view.read(cx).cursor_position(cx);
            assert_eq!(at.0, line, "定位必须真落到第 {line} 行，否则书签打错地方");
        });
    };
    let toggle = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|window, cx| {
            let landing = view.update(cx, |view, view_cx| {
                view.handle("nav.toggle-bookmark", window, view_cx)
            });
            assert_eq!(landing, Landing::Done, "书签切换就地完成");
        });
    };
    let marks = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|_window, cx| view.read(cx).body().read(cx).gutter_marks(cx))
    };

    // 1) 第 2 行打书签 → 记号覆盖该行**整段**（行首到行尾），才会被内核画成竖条
    goto(cx, 2);
    toggle(cx);
    cx.update(|_window, cx| {
        assert!(
            view.read(cx).panel().state().has_bookmark(2),
            "状态里必须有第 2 行"
        );
    });
    assert_eq!(
        marks(cx),
        vec![20..29],
        "第 2 行整行区间（20..29 = `SELECT b;`，9 字节；空区间只会画成 3×8px 的点）"
    );

    // 2) 再加第 0 行 → 两条记号按行号升序（`BTreeSet` 的序）
    goto(cx, 0);
    toggle(cx);
    assert_eq!(
        marks(cx),
        vec![0..9, 20..29],
        "多书签必须都画上，且按行号升序"
    );

    // 3) 摘掉第 2 行 → 只剩第 0 行（不是"只加不减"）
    goto(cx, 2);
    toggle(cx);
    cx.update(|_window, cx| {
        assert!(
            !view.read(cx).panel().state().has_bookmark(2),
            "第 2 行必须撤掉"
        );
        assert!(
            view.read(cx).panel().state().has_bookmark(0),
            "第 0 行必须留着"
        );
    });
    assert_eq!(marks(cx), vec![0..9], "撤掉的记号不得留残迹");

    // 4) 记号只画不写：文档文本与脏标全程不动
    cx.update(|_window, cx| {
        let view = view.read(cx);
        assert_eq!(view.text(cx), text, "书签 gutter 不得改动文本");
        assert!(!view.panel().doc().dirty(), "书签 gutter 不得把文档推脏");
    });
}

/// 工具栏「切换书签」的按下态跟光标走（本轮修的是 `build(.., bookmarked: false)` 的传死值）
#[gpui_kit::test]
fn toolbar_bookmark_toggle_follows_the_cursor(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(false, false),
            &SQL_PROFILE,
            "SELECT a;\nSELECT b;",
            window,
            cx,
        )
    });
    draw(cx);

    let at = |cx: &mut gpui_kit::VisualTestContext, line: usize| {
        cx.update(|window, cx| {
            view.update(cx, |view, view_cx| view.reveal(line, 0, window, view_cx));
        });
        draw(cx); // 帧 1：出布局，帧末回调再定位
        draw(cx); // 帧 2：应用滚动
    };
    let toggle_state = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|_window, cx| {
            let toolbar = view.read(cx).toolbar(cx);
            toolbar
                .all_entries()
                .find(|entry| entry.id.as_str() == "editor.toggle-bookmark")
                .expect("工具栏必须有「切换书签」")
                .toggled
        })
    };

    // 1) 光标在第 0 行、该行没有书签 → 抬起
    at(cx, 0);
    assert!(!toggle_state(cx), "光标所在行没有书签时按钮应抬起");

    // 2) 在同一行打出书签 → 按下
    cx.update(|window, cx| {
        let landing = view.update(cx, |view, view_cx| {
            view.handle("nav.toggle-bookmark", window, view_cx)
        });
        assert_eq!(landing, Landing::Done, "书签切换就地完成");
        assert!(
            view.read(cx).panel().state().has_bookmark(0),
            "书签先落在状态里，按钮态才有可读的事实"
        );
    });
    assert!(toggle_state(cx), "光标所在行已有书签时按钮必须按下");

    // 3) 光标挪到没有书签的第 1 行 → 又抬起（不是一旦按下就钉住）
    at(cx, 1);
    assert!(!toggle_state(cx), "换到没有书签的行后按钮必须抬起");
}

/// 缩进承载（N5-4b-1）：新文档落在内核默认那档，显式改动要连 `hard_tabs` 一起到位。
#[gpui_kit::test]
fn indent_starts_at_two_spaces_and_follows_an_explicit_change(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(false, false),
            &SQL_PROFILE,
            "SELECT 1;\n",
            window,
            cx,
        )
    });

    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).indent(cx),
            editor_model::indent::IndentRules::spaces_2(),
            "新正文的缩进必须是 2 空格那档（不依赖内核两处不同的默认值）"
        );
    });

    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.set_indent(editor_model::indent::IndentRules::new(4, true), cx);
        });
    });
    cx.update(|_window, cx| {
        let indent = view.read(cx).indent(cx);
        assert_eq!(
            (indent.tab_size(), indent.hard_tabs()),
            (4, true),
            "宽度与制表符都要改到位"
        );
    });
}

/// 会话恢复里的缩进（N5-4b-1）：`Option` 的两种语义必须分开——`Some` 落值，`None` 保留现状。
///
/// 反证方向：把 `restore` 改成"恒覆盖"（`None` 也按默认值写），第二次恢复就会把 4 重置成 2，
/// 最后一条断言必红——"没存过"和"存的就是默认值"不是一个意思。
#[gpui_kit::test]
fn a_snapshot_restores_indent_but_a_missing_column_keeps_the_current_one(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(false, false), &SQL_PROFILE, "", window, cx)
    });

    let snapshot = SavedDoc {
        key: "d:/proj/i.sql".into(),
        path: Some(PathBuf::from("d:/proj/i.sql")),
        spec: DocSpec::single(SQL),
        channel: ExecChannel::Source,
        connection: None,
        content: "select 1".into(),
        cursor: 0,
        selection: None,
        schema: None,
        tab_size: Some(4),
        hard_tabs: None,
        toolbar: None,
    };
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.restore(&snapshot, window, cx));
    });
    cx.update(|_window, cx| {
        let indent = view.read(cx).indent(cx);
        assert_eq!(indent.tab_size(), 4, "快照里的宽度必须落回视图");
        assert!(
            !indent.hard_tabs(),
            "快照没写这一列 → 保留现状（空格缩进），不被默认值顶掉"
        );
    });

    let blank = SavedDoc {
        tab_size: None,
        hard_tabs: None,
        ..snapshot.clone()
    };
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.restore(&blank, window, cx));
    });
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).indent(cx).tab_size(),
            4,
            "「没存过」不等于「存过默认值」：不得被重置"
        );
    });
}

/// 通道承载（N5-4b-2）：状态栏必须点名当前通道，宿主切换后立刻跟着变。
#[gpui_kit::test]
fn status_bar_names_the_execution_channel_and_follows_a_switch(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(false, false),
            &SQL_PROFILE,
            "SELECT 1;",
            window,
            cx,
        )
    });

    let center = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|_window, cx| {
            view.read(cx)
                .status(cx)
                .text_for(Slot::Center)
                .unwrap_or_default()
        })
    };

    let text = center(cx);
    assert!(text.contains("源库"), "状态栏必须点名当前通道：{text}");
    assert!(!text.contains("联邦"), "没切之前不得显示联邦：{text}");

    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.set_channel(ExecChannel::Federated, cx));
    });
    let text = center(cx);
    assert!(text.contains("联邦"), "切换后必须立刻显示联邦：{text}");
    assert!(!text.contains("源库"), "旧通道不得留在状态栏：{text}");
}

/// schema 承载（N5-4b-3）：`None` = 用连接默认（不显示），一旦绑定就点名，切回默认要消失。
///
/// 反证方向：把 `status()` 里的 `schema` 恒传 `None`，第一条绑定断言就红；
/// 把 `set_schema` 里的归一去掉（空串当名字落），"空串算没绑"那条会红。
#[gpui_kit::test]
fn status_bar_names_the_bound_schema_and_drops_it_when_unbound(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            sql_panel(false, false),
            &SQL_PROFILE,
            "SELECT 1;",
            window,
            cx,
        )
    });

    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).schema(),
            None,
            "新建文档不绑 schema（用连接默认）"
        );
        let text = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Center)
            .unwrap_or_default();
        assert!(!text.contains("schema"), "没绑 schema 时不得占中段：{text}");
    });

    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.set_schema(Some("  sales  ".into()), cx));
    });
    cx.update(|_window, cx| {
        assert_eq!(view.read(cx).schema(), Some("sales"), "名字要掐掉空白再落");
        let text = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Center)
            .unwrap_or_default();
        assert!(text.contains("schema sales"), "绑定了就必须点名：{text}");
    });

    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.set_schema(Some("   ".into()), cx));
    });
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).schema(),
            None,
            "空白串等于没绑（回到连接默认）"
        );
        let text = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Center)
            .unwrap_or_default();
        assert!(!text.contains("schema"), "解绑后不得再有残留：{text}");
    });
}

/// 会话恢复里的 schema（N5-4b-3）：`Some` 落值并出现在状态栏，`None` 保留面板现状。
#[gpui_kit::test]
fn a_snapshot_restores_the_schema_but_a_missing_column_keeps_the_current_binding(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(false, false), &SQL_PROFILE, "", window, cx)
    });

    let snapshot = SavedDoc {
        key: "d:/proj/i.sql".into(),
        path: Some(PathBuf::from("d:/proj/i.sql")),
        spec: DocSpec::single(SQL),
        channel: ExecChannel::Source,
        connection: None,
        content: "select 1".into(),
        cursor: 0,
        selection: None,
        schema: Some("reporting".into()),
        tab_size: None,
        hard_tabs: None,
        toolbar: None,
    };
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.restore(&snapshot, window, cx));
    });
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).schema(),
            Some("reporting"),
            "快照里的 schema 必须落回面板"
        );
        let text = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Center)
            .unwrap_or_default();
        assert!(
            text.contains("schema reporting"),
            "恢复后状态栏要看得见：{text}"
        );
    });

    let blank = SavedDoc {
        schema: None,
        ..snapshot.clone()
    };
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.restore(&blank, window, cx));
    });
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).schema(),
            Some("reporting"),
            "「没存过」不等于「存的就是默认」：不得把现有绑定覆盖掉"
        );
    });
}

/// 会话恢复里的工具栏布局（N5-4b-6）：编码串能解就落回面板，`None` 或解不开都保留现状。
///
/// 本用例只钉"存得住、恢复得回、读得出"——画面上怎么体现由 `chrome::toolbar::build` 的
/// 布局口径用例负责（`tests/chrome.rs`），这里不重复断言渲染。
#[gpui_kit::test]
fn a_snapshot_restores_the_toolbar_layout_but_a_missing_or_broken_code_keeps_the_current_one(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(false, false), &SQL_PROFILE, "", window, cx)
    });

    // 面板默认就是默认序（用户没排过）
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).toolbar_layout(),
            &ToolbarLayout::default_layout(),
            "没开过自定义面板的文档必须从默认序起步"
        );
    });

    // 用户排过的布局：把「全部运行」藏掉（与默认序的编码串必然不同）
    let mut arranged = ToolbarLayout::default_layout();
    assert!(
        arranged.set_visible(ToolbarItemId::ExecAll, false),
        "这一项必须可藏"
    );
    let code = arranged.encode();
    assert_ne!(
        code,
        ToolbarLayout::default_layout().encode(),
        "夹具前提：两份编码必须不同"
    );

    let snapshot = SavedDoc {
        key: "d:/proj/i.sql".into(),
        path: Some(PathBuf::from("d:/proj/i.sql")),
        spec: DocSpec::single(SQL),
        channel: ExecChannel::Source,
        connection: None,
        content: "select 1".into(),
        cursor: 0,
        selection: None,
        schema: None,
        tab_size: None,
        hard_tabs: None,
        toolbar: Some(code),
    };
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.restore(&snapshot, window, cx));
    });
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).toolbar_layout(),
            &arranged,
            "快照里的编码串必须解回面板"
        );
    });

    // 「没存过」与「解不开」都不得把现有布局重置成默认序
    let missing = SavedDoc {
        toolbar: None,
        ..snapshot.clone()
    };
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.restore(&missing, window, cx));
    });
    let broken = SavedDoc {
        toolbar: Some("zzz".into()),
        ..snapshot.clone()
    };
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.restore(&broken, window, cx));
    });
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).toolbar_layout(),
            &arranged,
            "缺列与坏码都只保留现状，不得静默退回默认序"
        );
    });

    // 回写口：宿主排过顺序后写进来，读得回同一份
    let mut moved = ToolbarLayout::default_layout();
    let group = moved
        .group_of_item(ToolbarItemId::ExecRun)
        .map(|(group, _)| group)
        .expect("执行项在默认布局的执行组里");
    assert!(moved.move_node(
        editor_model::toolbar::NodeRef::Group(group),
        editor_model::toolbar::Step::Next
    ));
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.set_toolbar_layout(moved.clone(), cx));
    });
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).toolbar_layout(),
            &moved,
            "回写口写进去的必须是读到的那一份"
        );
    });
}
