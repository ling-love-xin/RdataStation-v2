// 责任: 工具栏右簇与状态栏语言段的**窗口级**断言——三格真画出来、roLock 真翻内核、
// 宿主推快照不清用户开关、语言段跟着 profile 走。
//
// 与 `tests/toolbar_right.rs` 分工：那边只钉纯函数（文案何时出现、取自哪个事实），
// 这边钉"画进窗口之后"的效果——一个只停留在内容模型的右簇等于没做。
//
// 纪律同 `panel_view.rs`：`#[gpui_kit::test]` 下不通配导入，实体访问包在 `cx.update` 里。

use editor_model::channel::ExecChannel;
use editor_model::command::SpecView;
use editor_model::ids::{ConnRef, DocumentId};
use editor_model::lang::registry::{PYTHON, PYTHON_PROFILE, SQL, SQL_PROFILE};
use editor_model::readonly::ReadOnly;
use editor_model::session::{BackendKind, ExecTarget};
use editor_model::spec::Shape;
use gpui_kit::TestAppContext;
use rds_editor_ui::chrome::ExecCandidate;
use rds_editor_ui::chrome::status_bar::Slot;
use rds_editor_ui::chrome::toolbar_right::ChannelOption;
use rds_editor_ui::panel::{DocView, EditorPanel, EditorView, SessionView};

fn draw(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

/// 带真实绑定的面板：工具栏连接槽要的 `ExecTarget` 只有这里能造。
/// （未绑定的那档另见 `unbound_panel`——连接格在那种会话里照样要摆，只是文案不同。）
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

/// 未绑定执行器的面板：`BackendKind::None` + 没有 `exec`——启动那份空白 SQL、
/// 没选连接的新建查询、直接打开的 .sql 都是这一档
fn unbound_panel(candidates: Vec<ExecCandidate>) -> EditorPanel {
    EditorPanel::new(
        DocumentId::new("doc-u"),
        SpecView::new(Shape::Single, SQL),
        DocView::new("query.sql", 1),
        SessionView::new(BackendKind::None, "未绑定")
            .with_executor_candidates(candidates)
            .with_channel(ExecChannel::Source)
            .with_channel_options(vec![ChannelOption {
                label: "源库".to_string(),
                channel: ExecChannel::Source,
                available: true,
                reason: None,
            }]),
    )
}

/// 语言段（刀 2）：状态栏右段点名当前语言，语言来自 profile 而不是文件后缀。
///
/// 反证方向：把 `status()` 里的 `language` 恒传 `None`，这条就红；把它写死成 "SQL"，
/// Python 文档这条也红——所以夹具特意用 Python。
#[gpui_kit::test]
fn status_bar_names_the_document_language(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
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
    draw(cx);

    cx.update(|_window, cx| {
        let right = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Right)
            .unwrap_or_default();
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
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(bound_panel(None), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(cx);

    for id in [
        "editor-toolbar-channel",
        "editor-toolbar-connection",
        "editor-ro-lock",
    ] {
        assert!(
            cx.debug_bounds(id).is_some(),
            "工具栏右簇缺 `{id}`（三格必须真画出来，不能只停留在内容模型）"
        );
    }
    // 执行落点三格（通道 / 连接 / database）共用一个框：框必须真画出来，且三格都落在框里
    // （只改模型不改布局的写法会在这里翻车——框是布局层的产物，不是内容模型的字段）
    let group = cx
        .debug_bounds("editor-toolbar-exec-group")
        .expect("三格必须套在同一个框里");
    for id in [
        "editor-toolbar-channel",
        "editor-toolbar-connection",
        "editor-toolbar-schema",
    ] {
        let cell = cx.debug_bounds(id).expect("执行落点三格必须都在");
        assert!(
            cell.left() >= group.left() && cell.right() <= group.right(),
            "`{id}` 越出分组框左右缘：{cell:?} vs {group:?}"
        );
        assert!(
            cell.top() >= group.top() && cell.bottom() <= group.bottom(),
            "`{id}` 越出分组框上下缘：{cell:?} vs {group:?}"
        );
    }
    // 只读开关不进这个框：它管的是"能不能写"，不是"在哪跑"
    let lock = cx.debug_bounds("editor-ro-lock").expect("只读开关照旧");
    assert!(
        lock.left() >= group.right(),
        "只读开关应留在分组框外（框只圈执行落点三格）：{lock:?} vs {group:?}"
    );
    // 定制入口仍在最右：右簇是加在滚区与它之间的，不是替代
    assert!(
        cx.debug_bounds("editor-toolbar-customize").is_some(),
        "定制入口必须仍在最右"
    );

    cx.update(|_window, cx| {
        assert!(!view.read(cx).user_locked(), "默认可编辑");
        assert!(!view.read(cx).body().read(cx).read_only(), "内核默认可写");
    });

    // 点一下 → 内核只读、工具栏锁按下（状态栏不再出只读徽标）
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.toggle_user_lock(cx));
    });
    draw(cx);
    cx.update(|_window, cx| {
        assert!(view.read(cx).user_locked());
        assert!(
            view.read(cx).body().read(cx).read_only(),
            "手动只读必须落到内核，否则锁写着只读、正文照样能敲"
        );
        // 锁的开关状态就是编辑状态：按下态由右簇模型给，状态栏一个字都不写
        let cluster = view.read(cx).right_cluster();
        assert!(cluster.locked(), "用户手动只读 → 锁按钮按下");
        assert!(cluster.user_lock(), "按下原因是 user 这一维");
        assert_eq!(cluster.lock_tooltip(), "只读（点击切回编辑）");
        let right = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Right)
            .unwrap_or_default();
        assert!(!right.contains("只读"), "状态栏不得重复只读事实：{right}");
    });

    // 再点一下 → 回到可编辑
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.toggle_user_lock(cx));
    });
    draw(cx);
    cx.update(|_window, cx| {
        assert!(!view.read(cx).user_locked());
        assert!(!view.read(cx).body().read(cx).read_only());
        assert!(!view.read(cx).right_cluster().locked(), "解锁后锁按钮抬起");
        let left = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Left)
            .unwrap_or_default();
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
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(bound_panel(None), &SQL_PROFILE, "select 1;", window, cx)
    });

    // 用户先自己切成只读
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.toggle_user_lock(cx));
    });
    // 宿主再推一份「只有项目锁」的快照（快照里不带 user 维）
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.set_lock(ReadOnly::NONE.with_project(true), cx)
        });
    });
    draw(cx);
    cx.update(|_window, cx| {
        assert!(
            view.read(cx).user_locked(),
            "宿主快照不得清掉用户自己的开关"
        );
        let cluster = view.read(cx).right_cluster();
        assert!(cluster.user_lock(), "用户那一维还在（按下态里带着它）");
        assert!(cluster.locked(), "两维同时锁着 → 锁按钮仍然按下");
        assert!(
            !cluster.lock_clickable(),
            "项目锁在，用户点它解不了锁，必须置灰"
        );
        assert!(
            cluster.lock_tooltip().contains("项目只读模式"),
            "更强的成因先说项目：{}",
            cluster.lock_tooltip()
        );
    });

    // 项目锁解除后，用户那一维必须还在（不是被一起放掉）
    cx.update(|_window, cx| {
        view.update(cx, |view, cx| view.set_lock(ReadOnly::NONE, cx));
    });
    draw(cx);
    cx.update(|_window, cx| {
        assert!(view.read(cx).user_locked());
        assert!(view.read(cx).body().read(cx).read_only(), "仍然只读");
        let cluster = view.read(cx).right_cluster();
        assert!(cluster.user_lock(), "回到用户自己那一维");
        assert!(
            cluster.lock_clickable(),
            "只剩 user 一维时用户可以解，按钮可点"
        );
        assert_eq!(cluster.lock_tooltip(), "只读（点击切回编辑）");
        let right = view
            .read(cx)
            .status(cx)
            .text_for(Slot::Right)
            .unwrap_or_default();
        assert!(!right.contains("只读"), "状态栏仍然不重复只读事实：{right}");
    });
}

/// 谓词输入位（§19.2）：`has_selection` 由正文选区**每帧现算**，必须跟着内核走。
///
/// 这条以前没有生产者（`EditorPanel::set_has_selection` 在 crates 里没有任何调用点）：
/// `run.execute-selection` / `editor.execute-selection` 的置灰恒读初值 `false`，谓词等于没写。
/// 现在由 `render` 每帧把内核 `selected_range` 的结论同步进面板——断言点放在"出帧之后"。
#[gpui_kit::test]
fn has_selection_predicate_follows_the_kernel_selection(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(bound_panel(None), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(cx);
    cx.update(|_window, cx| {
        assert!(
            !view.read(cx).panel().has_selection(),
            "只有光标（空选区）时谓词为假"
        );
    });

    cx.update(|_window, cx| {
        let body = view.read(cx).body().clone();
        body.update(cx, |body, body_cx| body.select_range(0, 6, body_cx));
    });
    draw(cx);
    cx.update(|_window, cx| {
        assert!(
            view.read(cx).panel().has_selection(),
            "选了 `select` 之后谓词要为真（否则两条 execute-selection 永远置灰）"
        );
    });
}

/// 未绑定执行器（回归）：工具栏连接格**不许消失**——它写「选择连接」，点开就是执行器候选，
/// 选中即走 `session.bind` 就地绑定。
///
/// 反证方向：把 `toolbar_right::build` 里连接槽改回 `exec.map(...)`，这条立刻红；
/// 那正是"空白 SQL 打开后工具栏上没有选连接的入口"的成因。
#[gpui_kit::test]
fn an_unbound_document_keeps_the_connection_slot_on_the_toolbar(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let panel = unbound_panel(vec![ExecCandidate::for_connection(
        "conn-1",
        "销售库",
        true,
    )]);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(panel, &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(cx);

    assert!(
        cx.debug_bounds("editor-toolbar-connection").is_some(),
        "未绑定时连接格必须还在（这类文档唯一的选择入口）"
    );
    assert!(cx.debug_bounds("editor-ro-lock").is_some(), "只读开关照旧");
    assert!(
        cx.debug_bounds("editor-toolbar-channel").is_some(),
        "未绑定连接时 SQL 通道格仍常驻"
    );

    cx.update(|_window, cx| {
        let cluster = view.read(cx).right_cluster();
        assert_eq!(cluster.channel().expect("通道格存在").text(), "源库");
        assert!(cluster.channel_switchable(), "源库菜单项可用，允许切回源库");
        assert!(!cluster.connection_bound(), "这一格如实说自己未绑定");
        assert_eq!(cluster.connection().text(), "选择连接");
        assert!(
            cluster.connection_switchable(),
            "推来一条可用候选 → 这一格能点开（选中即绑定）"
        );
    });
}

/// 连接格是 **split** 形态（用户裁决 2026-12-08，对齐 DBeaver 的 split button）：
/// 左半是动作——点开「选择连接」弹窗（候选摊成带副行的表，选中即 `session.bind`）；
/// 右半 `▾` 才是候选菜单。此前一整颗 `Button + dropdown_menu` 把两个语义压进一个热区。
///
/// 反证方向：把左半改回只有菜单（去掉 `on_click` 里的 `exec_target::open`），这条立刻红——
/// 那正是"点名字与点 ▾ 没有任何区别"的成因。
#[gpui_kit::test]
fn the_connection_cell_left_half_opens_the_picker_dialog(cx: &mut TestAppContext) {
    use gpui_kit::AppContext as _;
    use gpui_kit::component::Root;
    use gpui_kit::component::WindowExt as _;
    use rds_editor_ui::panel::{HostCommand, HostCommandArgs};
    use std::cell::RefCell;
    use std::rc::Rc;

    cx.update(gpui_kit::init);
    // 对话框归窗口 Root 的插件层：不装这一层，`open_dialog` 会当场报
    // "component window state is missing"（生产由 `main.rs` 装）
    cx.update(gpui_kit::component::init);

    let fired: Rc<RefCell<Vec<(&'static str, Option<HostCommandArgs>)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let sink = {
        let fired = Rc::clone(&fired);
        move |command: HostCommand, _: &mut gpui_kit::Window, _: &mut gpui_kit::App| {
            fired.borrow_mut().push((command.tag, command.args.clone()));
        }
    };
    let panel = unbound_panel(vec![ExecCandidate::for_connection(
        "conn-1",
        "销售库",
        true,
    )]);
    let (_root, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            EditorView::new(panel, &SQL_PROFILE, "select 1;", window, cx).with_command_sink(sink)
        });
        Root::new(view, window, cx)
    });
    draw(cx);

    let cell = cx
        .debug_bounds("editor-toolbar-connection")
        .expect("连接格必须真画进工具栏");
    cx.simulate_click(cell.center(), gpui_kit::Modifiers::default());
    draw(cx);
    draw(cx);

    assert!(
        cx.update(|window, cx| window.has_active_dialog(cx)),
        "点左半必须开「选择连接」弹窗，而不是弹菜单"
    );
    assert!(
        cx.debug_bounds("editor-exec-picker-row").is_some(),
        "弹窗里必须真摆出候选行"
    );

    // 行点击在 headless 下拿不到对话框层的命中（同 `panel_view.rs` 记录的限制），
    // 因此这里只断言弹窗内容；选中后的转发由 `toolbar_right.rs` 的纯函数用例与
    // `session.bind` 通路（`request_bind`）共同覆盖。
    cx.update(|window, cx| window.close_all_dialogs(cx));
}

/// 段的 `ElementId` 由**组 id**派生，不跟段序号：序号在"某段被藏 / 被移走"后会整体前移，
/// 而菜单与 Popover 的开关态都按 ElementId 记账——id 一漂，状态就串到别的段上
/// （§布局与滚动陷阱：重复元素的 id 用业务键，不用下标）。
///
/// 钉的是模型侧那句"段带着自己的组 id"：段数从 9 缩到 8 时，末段仍是组 8，而不是被重编成 7。
/// 渲染层只做 `format!("editor-toolbar-section-{group}")`，所以这条一红就说明 ElementId 又要漂。
/// （段元素在 headless 下取不到 `debug_bounds`：`ToolbarGroup` 只挂 ElementId，不登记调试选择器。）
#[gpui_kit::test]
fn toolbar_sections_keep_the_group_id_when_a_segment_disappears(cx: &mut TestAppContext) {
    use editor_model::toolbar::ToolbarItemId;
    use rds_editor_ui::chrome::toolbar_customize::ToolbarOp;

    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(bound_panel(None), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(cx);

    let groups = |cx: &mut gpui_kit::VisualTestContext| -> Vec<u32> {
        cx.update(|_window, cx| {
            view.read(cx)
                .toolbar(cx)
                .sections()
                .iter()
                .map(|section| section.group)
                .collect()
        })
    };

    assert_eq!(
        groups(cx),
        (0..9).collect::<Vec<u32>>(),
        "默认布局 9 段，段带组 id 0..8"
    );

    // 藏掉第 0 组（切换书签 + 函数手册）：组内无可见项 → 整段跳过
    for id in [ToolbarItemId::ToggleBookmark, ToolbarItemId::FunctionManual] {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.apply_toolbar_op(ToolbarOp::SetVisible { id, on: false }, window, cx);
            });
        });
    }
    draw(cx);

    let after = groups(cx);
    assert_eq!(
        after,
        (1..9).collect::<Vec<u32>>(),
        "组 0 空段跳过，其余段仍带自己的组 id（不跟着序号重编）"
    );
    assert_eq!(
        after.last().copied(),
        Some(8),
        "末段仍是组 8：ElementId 跟着它走，不跟段序号走"
    );
}

/// 模板入口要自己占一格：它所在组出厂就是**平铺组**（`ToolbarItemId::Template.needs_own_slot`）。
///
/// 反证方向：把 `needs_own_slot` 改回默认 `false`，这一组（执行计划 / 方言转换 / 模板 / 血缘 /
/// 资源）退回 `Split`，五件里四件挤进 ▾，模板选择器从工具栏上消失——这条转红。
#[gpui_kit::test]
fn the_template_slot_is_flat_so_the_picker_stays_on_the_toolbar(cx: &mut TestAppContext) {
    use editor_model::ids::CommandId;
    use editor_model::toolbar::GroupRender;

    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(bound_panel(None), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(cx);

    cx.update(|_window, cx| {
        let model = view.read(cx).toolbar(cx);
        let section = model
            .section_of(CommandId::new("editor.insert-template"))
            .expect("模板入口必须在场（目录 24 项全接上）");
        assert_eq!(
            section.render,
            GroupRender::Flat,
            "含模板的组必须是平铺组（弹层入口摆不进 DropdownButton 左半）"
        );
        assert!(
            section.entries.len() >= 2,
            "这一组还有执行计划 / 方言转换等命令，平铺后它们也各占一格"
        );
    });
}

/// 面板把含模板的组切成「下拉组」必须被拒（P1 的守卫）。
///
/// 下拉组的 ▾ 里只摆 `PopupMenuItem`，模板入口在里面点不开：`Route::View(InsertTemplate)`
/// 只把 `template_picker_open` 置 true，Popover 得**在树上**才看得见。所以这条不变量落在
/// 布局模型（`Group::holds_own_slot` + `set_group_render` 前门），本用例走面板真实的 op 通道，
/// 断言"回 false、形态仍是平铺"——光在模型层挡还不够，视图侧不许绕过去。
#[gpui_kit::test]
fn asking_for_a_split_group_with_the_template_entry_is_refused(cx: &mut TestAppContext) {
    use editor_model::ids::CommandId;
    use editor_model::toolbar::GroupRender;
    use rds_editor_ui::chrome::toolbar_customize;

    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(bound_panel(None), &SQL_PROFILE, "select 1;", window, cx)
    });
    draw(cx);

    let group = cx.update(|_window, cx| {
        view.read(cx)
            .toolbar(cx)
            .section_of(CommandId::new("editor.insert-template"))
            .expect("模板入口必须在场")
            .group
    });

    let changed = cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.apply_toolbar_op(
                toolbar_customize::ToolbarOp::SetGroupRender {
                    group,
                    render: GroupRender::Split,
                },
                window,
                cx,
            )
        })
    });
    assert!(!changed, "含模板的组切下拉要回 false（状态没变）");

    let render = cx.update(|_window, cx| {
        view.read(cx)
            .toolbar(cx)
            .section_of(CommandId::new("editor.insert-template"))
            .expect("模板入口还在")
            .render
    });
    assert_eq!(
        render,
        GroupRender::Flat,
        "形态必须留在平铺，模板选择器才在树上"
    );
}
