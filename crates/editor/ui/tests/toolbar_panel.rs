// 责任: 工具栏交互回路的窗口级断言——自定义面板走 `apply_toolbar_op`（与面板按钮回调同一
// 函数），「插入模板」走 `insert_template`（同一条入口，只读文档的第二道拦截也在这一层）。
//!
//! 从 `tests/panel_view.rs` 拆出：该文件触到 1200 行硬拦，而这两组断言同属"先动工具栏、
//! 再在同一个视图上验模型与正文"，放在一起不切断连续性。自备 `sql_panel` / `draw` 两个夹具。
//!
//! 纪律同 `panel_view.rs`：`#[gpui_kit::test]` 下**不通配导入**；实体访问一律包在
//! `cx.update(|window, cx| …)` 里。

use editor_model::command::SpecView;
use editor_model::ids::{CommandId, DocumentId};
use editor_model::lang::registry::{SQL, SQL_PROFILE};
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use editor_model::toolbar::ToolbarItemId;
use gpui_kit::TestAppContext;
use rds_editor_ui::chrome::TemplateRow;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, Landing, SessionView};

fn sql_panel(read_only: bool) -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-1"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1).with_read_only(read_only),
        SessionView::new(BackendKind::Connection, "本地 DuckDB"),
    )
}

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

/// 自定义工具栏：入口真渲染，改动经 `apply_toolbar_op`（与面板按钮回调同一函数）落到模型
///
/// M7-F-4 的第二半：布局"能存能读"之外还要"用户排得动"。断言一律走生产出口，
/// 不直接改面板字段——否则面板上的点击回路（弹出层 → 事件 → 布局 → 渲染）不会被覆盖。
#[gpui_kit::test]
fn toolbar_customize_ops_reshape_the_toolbar(cx: &mut TestAppContext) {
    use rds_editor_ui::chrome::toolbar_customize::ToolbarOp;

    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(false), &SQL_PROFILE, "SELECT 1;", window, cx)
    });
    draw(cx);

    assert!(
        cx.debug_bounds("editor-toolbar-customize").is_some(),
        "工具栏右端必须有自定义入口（否则布局只能读不能排）"
    );

    // 打开默认隐藏项 → 工具栏多一格
    let changed = cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.apply_toolbar_op(
                ToolbarOp::SetVisible {
                    id: ToolbarItemId::ExecCurrent,
                    on: true,
                },
                window,
                cx,
            )
        })
    });
    assert!(changed, "打开一项必须报变化");
    draw(cx);
    cx.update(|_window, cx| {
        let ids: Vec<&str> = view
            .read(cx)
            .toolbar(cx)
            .entries()
            .map(|entry| entry.id.as_str())
            .collect();
        assert!(
            ids.contains(&"editor.execute-current"),
            "打开后这一格必须出现在工具栏上：{ids:?}"
        );
    });

    // 折叠执行组 → 只收面板里的成员行，工具栏本体仍是三格（摆成 DropdownButton）
    cx.update(|window, cx| {
        let group = view
            .read(cx)
            .toolbar_layout()
            .group_of_item(ToolbarItemId::ExecRun)
            .map(|(group, _)| group)
            .expect("执行项在默认布局的执行组里");
        let changed = view.update(cx, |view, cx| {
            view.apply_toolbar_op(ToolbarOp::ToggleCollapsed { group }, window, cx)
        });
        assert!(changed, "切换折叠必须报变化");
    });
    draw(cx);
    cx.update(|_window, cx| {
        let model = view.read(cx).toolbar(cx);
        let section = model
            .section_of(CommandId::new("editor.execute"))
            .expect("执行按钮所在段");
        assert_eq!(
            section.entries.len(),
            4,
            "折叠不动工具栏段（执行 / 全部 / 当前 / 新结果集）"
        );
    });

    // 重置 → 默认：隐藏项重新消失、折叠清空
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.apply_toolbar_op(ToolbarOp::Reset, window, cx);
        });
    });
    draw(cx);
    cx.update(|_window, cx| {
        let model = view.read(cx).toolbar(cx);
        assert!(
            !model
                .entries()
                .any(|entry| entry.id.as_str() == "editor.execute-current"),
            "重置后默认隐藏项必须重新消失"
        );
        let group = view
            .read(cx)
            .toolbar_layout()
            .group_of_item(ToolbarItemId::ExecRun)
            .map(|(group, _)| group);
        assert_eq!(
            group.and_then(|group| view
                .read(cx)
                .toolbar_layout()
                .group_by_id(group)
                .map(|g| g.collapsed)),
            Some(false),
            "重置后折叠必须清空"
        );
    });
}

/// 插入模板（第十一刀）：宿主注入模板表 → 命令打开选择器 → 选中一条写进文档、把 `{table}`
/// 选中（旧库 `insert_template` 同语义）；没有模板时这一格置灰。
#[gpui_kit::test]
fn inserting_a_template_writes_it_and_selects_the_placeholder(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(false), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(cx);

    // 没有模板 → 这一格置灰（谓词看不见宿主数据，置灰由工具栏模型判）
    cx.update(|_window, cx| {
        let model = view.read(cx).toolbar(cx);
        let entry = model
            .entries()
            .find(|entry| entry.id.as_str() == "editor.insert-template")
            .expect("布局里这一格在场");
        assert!(!entry.enabled, "宿主没注入模板时必须置灰");
    });

    // 注入一条内置模板
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.set_templates(
                vec![TemplateRow::new(
                    "查询所有记录",
                    "SELECT * FROM {table};",
                    "查询",
                )],
                cx,
            );
        });
    });
    draw(cx);
    cx.update(|_window, cx| {
        let model = view.read(cx).toolbar(cx);
        let entry = model
            .entries()
            .find(|entry| entry.id.as_str() == "editor.insert-template")
            .expect("布局里这一格在场");
        assert!(entry.enabled, "有模板时可点");
        assert!(!view.read(cx).template_picker_open(), "初始收起");
    });

    // 菜单 / 键位那条路径：`handle` 打开选择器（受控 Popover 由视图字段驱动）
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(
                view.handle("edit.insert-template", window, cx),
                Landing::Done
            );
        });
    });
    draw(cx);
    cx.update(|_window, cx| assert!(view.read(cx).template_picker_open(), "命令要能打开选择器"));

    // 选中一条（弹层里点按钮走同一条入口）
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.insert_template("SELECT * FROM {table};", window, cx);
        });
    });
    draw(cx);
    cx.update(|_window, cx| {
        let view = view.read(cx);
        assert!(!view.template_picker_open(), "插入后收起");
        let text = view.text(cx);
        assert!(
            text.contains("SELECT * FROM {table};"),
            "正文里要有模板：{text}"
        );
        let (from, to) = view
            .body()
            .read(cx)
            .selection_offsets(cx)
            .expect("占位符要被选中");
        assert_eq!(&text[from..to], "{table}", "选区正好是占位符（含花括号）")
    });
}

/// 只读文档点「插入模板」不动文本（谓词已置灰，这里验第二道拦截）
#[gpui_kit::test]
fn inserting_a_template_into_a_readonly_document_is_refused(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(sql_panel(true), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(cx);
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.set_templates(
                vec![TemplateRow::new(
                    "查询所有记录",
                    "SELECT * FROM {table};",
                    "查询",
                )],
                cx,
            );
        });
    });
    draw(cx);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.insert_template("SELECT * FROM {table};", window, cx);
        });
    });
    draw(cx);
    cx.update(|_window, cx| {
        assert_eq!(
            view.read(cx).text(cx),
            "select 1;",
            "只读文档一个字都不能变"
        )
    });
}
