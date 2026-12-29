// 责任: 状态栏三张详情浮层（文件信息 / 转到行列 / 选区详情）的内容模型与窗口级接线断言。
//!
//! 内容模型三类各自可单测（解析 / 排版），窗口级只钉"点了真的开面板"与"转到真的落光标"——
//! 前者挡住"按钮画出来但没接事件"，后者挡住"解析对、换算错"。
//!
//! 纪律同 `panel_view.rs`：`#[gpui_kit::test]` 下**不通配导入**，实体访问包在 `cx.update` 里。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::command::SpecView;
use editor_model::doc::{Encoding, FileFormat, Newline};
use editor_model::ids::DocumentId;
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::chrome::status_bar::{CursorSpot, SelectionStat};
use rds_editor_ui::chrome::status_popup::StatusPopup;
use rds_editor_ui::dialogs::file_info;
use rds_editor_ui::dialogs::position::{Goto, Problem};
use rds_editor_ui::dialogs::selection;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        // 锚定层（菜单 / 浮层）的定位在 `refresh` 那一拍才算出来；只 `draw` 会让内容层不挂
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

/// 带磁盘事实的面板：编码 / 行尾 / 磁盘大小都在，状态栏右段才会摆对应三格
fn panel_with_file_facts() -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-facts"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1)
            .with_format(FileFormat::new(Encoding::Utf8, Newline::Crlf))
            .with_disk_bytes(Some(1536)),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

#[test]
fn goto_accepts_line_column_and_bare_line() {
    assert_eq!(
        Goto::parse("12", 0),
        Ok(Goto {
            line: 12,
            column: 1
        })
    );
    assert_eq!(
        Goto::parse("12:5", 0),
        Ok(Goto {
            line: 12,
            column: 5
        })
    );
    // VSCode 命令面板写法（前导冒号）与"多打一个冒号"都不算错
    assert_eq!(
        Goto::parse(":12:5", 0),
        Ok(Goto {
            line: 12,
            column: 5
        })
    );
    assert_eq!(
        Goto::parse(" 12: ", 0),
        Ok(Goto {
            line: 12,
            column: 1
        })
    );
    // 列号的 0 退回 1（列从 1 数）；行号的 0 是错
    assert_eq!(
        Goto::parse("12:0", 0),
        Ok(Goto {
            line: 12,
            column: 1
        })
    );
    assert_eq!(Goto::parse("0:5", 0), Err(Problem::ZeroLine));
}

#[test]
fn goto_rejects_empty_text_and_non_numbers() {
    assert_eq!(Goto::parse("   ", 10), Err(Problem::Empty));
    assert_eq!(Goto::parse(":", 10), Err(Problem::Empty));
    assert_eq!(Goto::parse("abc", 10), Err(Problem::NotNumber));
    assert_eq!(Goto::parse("12:a", 10), Err(Problem::NotNumber));
    // 多了第二段冒号：整体不成立，不做部分解析
    assert_eq!(Goto::parse("12:5:7", 10), Err(Problem::NotNumber));
}

#[test]
fn goto_checks_the_line_against_the_document() {
    assert_eq!(
        Goto::parse("10", 10),
        Ok(Goto {
            line: 10,
            column: 1
        }),
        "第 10 行是合法的"
    );
    assert_eq!(
        Goto::parse("11", 10),
        Err(Problem::OffDocument { total: 10 })
    );
    assert_eq!(
        Problem::OffDocument { total: 1 }.message(),
        "这份文档只有 1 行",
        "单行文档不说'只有 1 行'以外的话"
    );
}

#[test]
fn file_info_rows_report_disk_memory_and_lines() {
    let rows = file_info::Info {
        disk_bytes: Some(1536),
        memory_bytes: 12,
        total_lines: 3,
    }
    .rows();
    assert_eq!(rows[0], ("磁盘大小", "1.5K（1536 字节）".to_string()));
    assert_eq!(rows[1], ("内存字节数", "12 字节".to_string()));
    assert_eq!(rows[2], ("总行数", "3 行".to_string()));
    // 未命名草稿：磁盘那一格说清"没落过盘"，不摆 0 B 冒充有文件
    let draft = file_info::Info {
        disk_bytes: None,
        memory_bytes: 7,
        total_lines: 1,
    }
    .rows();
    assert_eq!(draft[0].1, "尚未落盘（未命名草稿）");
}

#[test]
fn selection_rows_cover_start_end_lines_chars_and_longest() {
    let stat = SelectionStat {
        start: CursorSpot { line: 2, column: 1 },
        end: CursorSpot { line: 3, column: 8 },
        lines: 2,
        longest_line_chars: 20,
        chars: 27,
    };
    let rows = selection::rows(&stat);
    assert_eq!(rows[0].1, "Ln 2, Col 1");
    assert_eq!(rows[1].1, "Ln 3, Col 8");
    assert_eq!(rows[2].1, "2 行");
    assert_eq!(rows[3].1, "27 字符");
    assert_eq!(rows[4].1, "20 字符", "最长一行正是状态栏'列'那一格的来源");
}

/// 三段入口真接线：点状态栏那三格，视图必须真把对应浮层记为打开（不是只画了个按钮）。
///
/// 口径变更（刀 14，用户 2026-12-03 裁决「统一使用 sheet 在原按钮上向上弹出 不要做两种」）：
/// 三格从右侧 `Sheet` 抽屉改成**锚在原按钮上、向上开**的受控浮层
/// （`chrome::status_popup::panel_trigger`，与五个选项菜单同一个锚 `Anchor::BottomLeft`）——
/// 状态栏详情是「一眼就走」的轻交互，从窗口右缘滑出、离触发器很远就是用户说的「两种」。
/// 断言也随之从 `has_active_sheet` 换成视图自己的 `status_popup()`：浮层内容挂在锚定层上，
/// 无头下拿不到内容元素的 `debug_bounds`（同 `status_menu.rs` 记录的限制），
/// 而「点一下真的把开合状态翻过去」正是这一层能钉住的接线事实。
#[gpui_kit::test]
fn each_status_segment_opens_its_popup(cx: &mut TestAppContext) {
    use gpui_kit::component::Root;
    use gpui_kit::{AppContext as _, Entity, Modifiers};

    cx.update(gpui_kit::init);
    cx.update(gpui_kit::component::init);
    let slot: Rc<RefCell<Option<Entity<EditorView>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_root, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            EditorView::new(
                panel_with_file_facts(),
                &SQL_PROFILE,
                "SELECT a;\nSELECT b;\nSELECT c;\n",
                window,
                cx,
            )
        });
        *slot_in.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("视图已建");
    draw(cx);
    draw(cx);

    for (id, kind) in [
        ("editor-file-info", StatusPopup::FileInfo),
        ("editor-goto", StatusPopup::Goto),
        ("editor-invisibles", StatusPopup::Invisibles),
        // 缩进是输入型：打开时要在**本轮 update 内**建表单实体。实体自己再读视图即重入
        // （GPUI `Entity::read` 在实体正被更新时 panic），用户看到的是「点缩进就卡死」。
        ("editor-indent", StatusPopup::Indent),
    ] {
        let bounds = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} 必须真画进状态栏"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        draw(cx);
        let opened = cx.update(|_window, cx| view.read(cx).status_popup());
        assert_eq!(
            opened,
            Some(kind),
            "点 {id} 必须从按钮处向上开一张面板，而不是只画个按钮"
        );

        // 再点同一格：自己收起，不叠第二层（同一时刻只允许一个浮层）
        cx.simulate_click(bounds.center(), Modifiers::default());
        draw(cx);
        let closed = cx.update(|_window, cx| view.read(cx).status_popup());
        assert_eq!(closed, None, "再点 {id} 必须收起，不留第二层");
    }

    // 选区段：先造一段选区，它才出现在状态栏；点它开的是「选区详情」
    let body = cx.update(|_window, cx| view.read(cx).body().clone());
    cx.update(|_window, cx| body.update(cx, |body, cx| body.select_range(0, 9, cx)));
    draw(cx);
    let bounds = cx
        .debug_bounds("editor-selection")
        .expect("有选区时状态栏必须摆选区统计段");
    cx.simulate_click(bounds.center(), Modifiers::default());
    draw(cx);
    let opened = cx.update(|_window, cx| view.read(cx).status_popup());
    assert_eq!(
        opened,
        Some(StatusPopup::Selection),
        "点选区统计必须开选区详情浮层"
    );
}

/// 编码段落地：有磁盘格式时，这一段是**可点的选择器触发器**，不是一段死文字。
///
/// 菜单里的候选不做无头断言：`DropdownMenu` 的菜单实体挂在窗口锚定层上，本项目的测试壳
/// （`Root` + `add_window_view`）在 headless 下点不开它——`window.refresh()` 后连画
/// 两帧，`debug_bounds("editor-save-GBK")` 仍为 `None`；vendor 自测
/// （`vendor/gpui-component/src/popover.rs:892`）用的是自家 `test_redraw` 且 harness 不包
/// `Root`。候选的可达性改由真机点验，见 `docs/architecture/editor/editor-m7-backlog.md` §12.12。
#[gpui_kit::test]
fn encoding_segment_renders_a_picker_trigger(cx: &mut TestAppContext) {
    use gpui_kit::component::Root;
    use gpui_kit::{AppContext as _, Entity};

    cx.update(gpui_kit::init);
    cx.update(gpui_kit::component::init);
    let slot: Rc<RefCell<Option<Entity<EditorView>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_root, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            EditorView::new(
                panel_with_file_facts(),
                &SQL_PROFILE,
                "SELECT a;\n",
                window,
                cx,
            )
        });
        *slot_in.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    draw(cx);
    draw(cx);

    let trigger = cx
        .debug_bounds("editor-encoding")
        .expect("有磁盘格式时编码段必须真摆出来（不是纯文字）");
    assert!(
        trigger.size.width > gpui_kit::px(0.),
        "编码段触发器要有宽，不能是零宽占位"
    );

    // 草稿（无磁盘格式）时这一段退回纯文字：没有触发器就不该有可点区域
    let (_draft_root, draft_cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            let panel = EditorPanel::new(
                DocumentId::new("doc-draft"),
                SpecView::new(Shape::Single, SQL),
                DocView::new("未命名.sql", 1),
                SessionView::new(BackendKind::Connection, "本地 DuckDB"),
            );
            EditorView::new(panel, &SQL_PROFILE, "SELECT a;\n", window, cx)
        });
        Root::new(view, window, cx)
    });
    draw(draft_cx);
    assert!(
        draft_cx.debug_bounds("editor-encoding").is_none(),
        "没落过盘的草稿不该出现编码选择器"
    );
}

/// 两个入口各发什么命令：编码是动态值，必须随 `args` 带出去（不能塞进 `tag`）。
#[gpui_kit::test]
fn encoding_requests_carry_the_chosen_encoding(cx: &mut TestAppContext) {
    use rds_editor_ui::panel::{HostCommand, HostCommandArgs};

    cx.update(gpui_kit::init);
    let fired: Rc<RefCell<Vec<(&'static str, Option<HostCommandArgs>)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let sink = {
        let fired = Rc::clone(&fired);
        move |command: HostCommand, _: &mut gpui_kit::Window, _: &mut gpui_kit::App| {
            fired.borrow_mut().push((command.tag, command.args.clone()));
        }
    };
    let (view, cx) = cx.add_window_view(move |window, cx| {
        EditorView::new(
            panel_with_file_facts(),
            &SQL_PROFILE,
            "SELECT a;\n",
            window,
            cx,
        )
        .with_command_sink(sink)
    });
    draw(cx);

    cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.request_reopen_encoding(Encoding::Gbk, window, view_cx);
            view.request_save_encoding(Encoding::Utf16Le, window, view_cx);
        });
    });

    assert_eq!(
        *fired.borrow(),
        vec![
            (
                "doc.reopen-encoding",
                Some(HostCommandArgs::Encoding(Encoding::Gbk))
            ),
            (
                "doc.save-encoding",
                Some(HostCommandArgs::Encoding(Encoding::Utf16Le))
            ),
        ],
        "两个入口各发一条带编码参数的宿主命令"
    );
}

/// 缩进宽度可自定义：输入 1–16 任意整数即生效，越界 / 非数字被拒且不动规则。
///
/// 这条挡的是"四档固定表（2/4/6/8）"那版：用户点 7 列也得能设成 7 列。
#[gpui_kit::test]
fn indent_width_takes_any_number_in_range(cx: &mut TestAppContext) {
    use editor_model::lang::registry::PLAIN_PROFILE;
    use rds_editor_ui::chrome::indent_panel::{INDENT_MAX, INDENT_MIN, parse_width};

    // 纯解析：边界含两端、越界与非数字给原因
    assert_eq!(parse_width("7"), Ok(7));
    assert_eq!(parse_width(" 3 "), Ok(3), "两端空白不算错");
    assert_eq!(parse_width(&INDENT_MIN.to_string()), Ok(INDENT_MIN));
    assert_eq!(parse_width(&INDENT_MAX.to_string()), Ok(INDENT_MAX));
    assert!(parse_width("0").is_err(), "0 列缩进不成立");
    assert!(parse_width("17").is_err(), "超上限要拒");
    assert!(parse_width("x").is_err(), "非数字要拒");

    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let panel = EditorPanel::new(
            DocumentId::new("doc-indent-width"),
            SpecView::new(Shape::Single, editor_model::lang::registry::PLAIN),
            DocView::new("notes.txt", 1),
            SessionView::new(BackendKind::Connection, "本地 DuckDB"),
        );
        EditorView::new(panel, &PLAIN_PROFILE, "a\n", window, cx)
    });
    draw(cx);

    let applied = cx.update(|_window, cx| {
        view.update(cx, |view, view_cx| view.apply_indent_width("7", view_cx))
    });
    assert_eq!(applied, Ok(7));
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).indent(cx).tab_size()),
        7
    );
    assert!(
        !cx.update(|_window, cx| view.read(cx).indent(cx).hard_tabs()),
        "改宽度不动形式"
    );

    let refused = cx.update(|_window, cx| {
        view.update(cx, |view, view_cx| view.apply_indent_width("99", view_cx))
    });
    assert!(refused.is_err(), "超上限必须拒绝");
    assert_eq!(
        cx.update(|_window, cx| view.read(cx).indent(cx).tab_size()),
        7,
        "被拒的输入不得改规则"
    );
}

/// 转到行列端到端：解析 → `reveal`（对话框按钮与这条断言走同一个入口）。
#[gpui_kit::test]
fn goto_moves_the_caret_and_refuses_off_document_lines(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            panel_with_file_facts(),
            &SQL_PROFILE,
            "SELECT a;\nSELECT b;\nSELECT c;\n",
            window,
            cx,
        )
    });
    draw(cx);

    cx.update(|window, cx| {
        let goto = view.update(cx, |view, view_cx| view.apply_goto("3:2", window, view_cx));
        assert_eq!(goto, Ok(Goto { line: 3, column: 2 }));
    });
    draw(cx);
    let (line, column) = cx.update(|_window, cx| view.read(cx).cursor_position(cx));
    assert_eq!((line, column), (2, 1), "界面 3:2 → 内核 0 起 (2,1)");

    let refused = cx.update(|window, cx| {
        view.update(cx, |view, view_cx| {
            view.apply_goto("999:1", window, view_cx)
        })
    });
    assert!(
        refused
            .as_ref()
            .is_err_and(|message| message.contains("只有")),
        "超出行数必须回一句人话：{refused:?}"
    );
    let after = cx.update(|_window, cx| view.read(cx).cursor_position(cx));
    assert_eq!(after, (2, 1), "被拒的输入不得动光标");
}
