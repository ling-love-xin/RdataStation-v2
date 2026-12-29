// 责任: chrome 三层的 L1 断言——工具栏分组与置灰、菜单节划分与覆盖、状态栏三段文案与色调。
//       不含窗口：渲染归 M5（`Toolbar` / `PopupMenu` / `StatusBar` 组件拼装 + 点击回跳）。
// 不拆理由: 三层断言共用同一套夹具（`SpecView` / `UiState` / `ToolbarLayout` / `command_specs`），
//           命令表增一条时三处都要跟着改；拆成三个测试目标会让夹具复制三份、且无法在同一次运行里
//           断言"工具栏与菜单摆的是同一批命令"这条跨层一致性——那正是本文件存在的主要理由。

use editor_model::channel::ExecChannel;
use editor_model::command::{SpecView, UiState};
use editor_model::ids::CommandId;
use editor_model::lang::registry::SQL_PROFILE;
use editor_model::limits::FileTier;
use editor_model::readonly::ReadOnly;
use editor_model::session::BackendKind;
use editor_model::spec::Shape;
use editor_model::toolbar::{Step, ToolbarItem as _, ToolbarItemId, ToolbarLayout};

use rds_editor_ui::body::diagnostics::{Diag, Summary};
use rds_editor_ui::chrome::menu;
use rds_editor_ui::chrome::status_bar::{self, CursorSpot, Input, Slot, Tone};
use rds_editor_ui::chrome::toolbar;

fn sql_spec(shape: Shape) -> SpecView {
    SpecView::new(shape, SQL_PROFILE.id).with_profile(Some(&SQL_PROFILE))
}

fn state() -> UiState {
    UiState {
        read_only: false,
        dirty: false,
        has_selection: false,
        has_result: false,
        exec: None,
        lsp_ready: false,
        // 语言服务可开关（外部服务那档）；内置引擎 / 无服务置 false
        lsp_switchable: true,
        in_transaction: false,
        stop_on_error: false,
    }
}

#[test]
fn toolbar_follows_the_layout_order_and_visibility() {
    let spec = sql_spec(Shape::Single);
    let layout = ToolbarLayout::default_layout();
    let model = toolbar::build(&spec, &state(), false, false, &layout, 3);

    // 第一段 = 书签 / 函数手册（原「最左固定前置」的两颗，已并入自定义目录）
    let first = &model.sections()[0];
    assert_eq!(first.title, "切换书签");
    assert_eq!(
        first
            .entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        ["editor.toggle-bookmark", "editor.function-manual"]
    );
    assert_eq!(
        first.group, 0,
        "段号 = 布局里的组 id，渲染侧拿它出稳定的 ElementId"
    );

    // 第二段 = 布局的执行组：执行 / 全部运行 / 新结果集
    // （执行当前语句、执行选区、批量执行目录里有、默认隐藏 → 不摆）
    let exec = &model.sections()[1];
    assert_eq!(exec.title, "执行");
    assert_eq!(
        exec.entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        [
            "editor.execute",
            "editor.execute-all",
            "editor.execute-new-set"
        ]
    );

    // 第三段 = 布局的分析组：执行计划（第九刀）、模板（第十一刀）、血缘与资源（刀 7）、
    // 方言转译（刀 6）都已有命令 → 五格
    assert_eq!(model.sections()[2].title, "执行计划");
    assert_eq!(
        model.sections()[2]
            .entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        [
            "editor.explain",
            "editor.translate",
            "editor.insert-template",
            "editor.lineage",
            "editor.resources"
        ],
        "分析组里执行计划 / 模板 / 血缘 / 资源 / 方言转译都接了命令"
    );

    assert_eq!(
        model.sections()[3].title,
        "事务",
        "第四段的组首是事务开关（刀 9 接上命令）"
    );
    assert_eq!(
        model.sections()[3]
            .entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        ["editor.tx-auto-commit", "editor.format", "editor.history"],
        "事务开关已接上命令，与格式化 / 历史同段"
    );

    // 原「固定段」的五组现在同样是布局段：顺序就是默认布局的段序
    let tail: Vec<Vec<&str>> = model
        .sections()
        .iter()
        .skip(4)
        .map(|section| {
            section
                .entries
                .iter()
                .map(|entry| entry.id.as_str())
                .collect()
        })
        .collect();
    assert_eq!(
        tail,
        vec![
            vec!["editor.save", "editor.save-as", "editor.open"],
            vec!["editor.toggle-comment"],
            vec!["editor.run-script", "editor.plan"],
            vec!["editor.export-result"],
            vec!["editor.toggle-lsp"],
        ],
        "原固定段（文件 / 注释 / 脚本 / 导出 / 语言服务）已进入自定义布局，段序取默认布局"
    );
    assert_eq!(
        model.entries().count(),
        21,
        "默认可见 21 格 = 书签组 2 + 执行组 3 + 分析组 5 + 事务组 3 + 原固定段 8"
    );
}

/// 折叠（`collapsed`）只收面板里的成员行，**不动工具栏本体**：组在工具栏上永远是
/// `DropdownButton`（左半首项 + 右半其余），折起来会让下拉消失，那是负体验。
#[test]
fn collapsing_a_group_only_folds_the_panel_not_the_toolbar() {
    let spec = sql_spec(Shape::Single);
    let mut layout = ToolbarLayout::default_layout();
    let (group, _) = layout
        .group_of_item(ToolbarItemId::ExecRun)
        .expect("执行项在默认布局的执行组里");
    assert_eq!(
        layout.toggle_collapsed(group),
        Some(true),
        "默认展开，切一次应变成折叠"
    );
    let model = toolbar::build(&spec, &state(), false, false, &layout, 3);

    let exec = &model.sections()[1];
    assert_eq!(exec.title, "执行");
    assert_eq!(
        exec.entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        [
            "editor.execute",
            "editor.execute-all",
            "editor.execute-new-set"
        ],
        "折叠不改工具栏段：三格仍在（渲染层摆成 DropdownButton）"
    );
    assert_eq!(model.entries().count(), 21, "在场格数一格不少");
}

/// 组里只剩一件时可折但没意义（面板仍给开关），工具栏退化成普通按钮——
/// 这条由 `entries.len()` 决定，与 `collapsed` 无关。
#[test]
fn a_single_entry_group_has_nothing_to_fold() {
    let spec = sql_spec(Shape::Single);
    let mut layout = ToolbarLayout::default_layout();
    assert!(layout.set_visible(ToolbarItemId::ExecAll, false));
    assert!(layout.set_visible(ToolbarItemId::ExecNewSet, false));
    let model = toolbar::build(&spec, &state(), false, false, &layout, 3);

    let exec = &model.sections()[1];
    assert_eq!(
        exec.entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        ["editor.execute"]
    );
}

#[test]
fn toolbar_hidden_items_disappear_and_order_comes_from_the_layout() {
    let spec = sql_spec(Shape::Single);
    let mut layout = ToolbarLayout::default_layout();
    assert!(layout.set_visible(ToolbarItemId::ExecAll, false));
    let (group, _) = layout
        .group_of_item(ToolbarItemId::History)
        .expect("历史在事务组里");
    assert!(layout.move_item(group, ToolbarItemId::History, Step::Prev));
    let model = toolbar::build(&spec, &state(), false, false, &layout, 3);

    let ids: Vec<&str> = model.entries().map(|entry| entry.id.as_str()).collect();
    assert!(!ids.contains(&"editor.execute-all"), "藏掉的项不摆");
    // `move_item` 把历史挪到格式化前面：工具栏顺序跟着布局走，不是跟命令表走
    assert_eq!(
        model.sections()[3]
            .entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        ["editor.tx-auto-commit", "editor.history", "editor.format"],
        "段内顺序 = 布局顺序（事务开关仍在本段组首）"
    );
}

#[test]
fn toolbar_covers_every_layout_command() {
    let spec = sql_spec(Shape::Single);
    let layout = ToolbarLayout::default_layout();
    let model = toolbar::build(&spec, &state(), false, false, &layout, 3);
    let ids: Vec<&str> = model.entries().map(|entry| entry.id.as_str()).collect();
    // 目录 24 项全部有命令：凡默认可见 / 固定的项都必须在场
    for item in ToolbarItemId::ALL.iter().copied() {
        match toolbar::command_of(item) {
            Some(id) if item.fixed_visible() || item.visible_by_default() => {
                assert!(
                    ids.contains(&id.as_str()),
                    "{item:?} 有命令且默认可见，工具栏必须摆它"
                )
            }
            _ => {}
        }
    }
    // 反过来的铁律：凡声明要在工具栏上出现的命令，都必须有目录项 —— 否则它排不进自定义面板，
    // 又会退回"固定段"那套例外（本刀之前的病根）
    for command in editor_model::command::placed(editor_model::command::Place::Toolbar) {
        assert!(
            toolbar::item_of(command.id).is_some(),
            "{} 声明了 Place::Toolbar，却没有目录项",
            command.id
        );
    }
}

#[test]
fn toolbar_disables_what_predicates_forbid() {
    let mut ui = state();
    ui.read_only = true;
    let spec = sql_spec(Shape::Single);
    let layout = ToolbarLayout::default_layout();
    let model = toolbar::build(&spec, &ui, false, false, &layout, 3);
    let enabled = |id: &str| {
        model
            .entries()
            .find(|entry| entry.id.as_str() == id)
            .map(|entry| entry.enabled)
    };
    assert_eq!(enabled("editor.open"), Some(true), "打开不依赖文档状态");
    for id in [
        "editor.save",
        "editor.format",
        "editor.execute",
        "editor.explain",
        "editor.insert-template",
        "editor.toggle-comment",
        "editor.toggle-bookmark",
    ] {
        assert_eq!(enabled(id), Some(false), "只读态 {id} 必须置灰");
    }
    // 「语言服务」开关不跟只读走：它关的是悬停 / 签名这些**读**能力，
    // 只读文档同样用得上（C5 把谓词从 `editable` 换成 `lsp_switchable`）
    assert_eq!(
        enabled("editor.toggle-lsp"),
        Some(true),
        "只读不挡语言服务开关"
    );
}

#[test]
fn toolbar_disables_the_template_button_when_the_host_injected_nothing() {
    // 模板表是宿主注入的运行期数据，谓词看不见它：没有模板时这一格必须置灰
    let spec = sql_spec(Shape::Single);
    let layout = ToolbarLayout::default_layout();
    let empty = toolbar::build(&spec, &state(), false, false, &layout, 0);
    let filled = toolbar::build(&spec, &state(), false, false, &layout, 3);
    let enabled = |model: &rds_editor_ui::chrome::ToolbarModel| {
        model
            .entries()
            .find(|entry| entry.id.as_str() == "editor.insert-template")
            .map(|entry| entry.enabled)
    };
    assert_eq!(enabled(&empty), Some(false), "没有模板时置灰");
    assert_eq!(enabled(&filled), Some(true), "有模板时可点");
}

#[test]
fn toolbar_reports_toggle_states() {
    let spec = sql_spec(Shape::Single);
    let mut ui = state();
    ui.dirty = true;
    ui.exec = Some(BackendKind::Connection);
    let layout = ToolbarLayout::default_layout();
    let model = toolbar::build(&spec, &ui, true, true, &layout, 3);
    let toggled = |id: &str| {
        model
            .entries()
            .find(|entry| entry.id.as_str() == id)
            .map(|entry| entry.toggled)
    };
    assert_eq!(toggled("editor.toggle-bookmark"), Some(true));
    assert_eq!(toggled("editor.toggle-lsp"), Some(true));
    assert_eq!(
        toggled("editor.execute"),
        Some(false),
        "非开关命令不得带 toggled"
    );
}

#[test]
fn the_stop_on_error_switch_shows_its_checked_state_in_the_run_section() {
    // 刀 D-8：勾选态取 `UiState::stop_on_error`（真相在宿主，面板只是快照）；
    // 它落在「执行」段，且不进工具栏目录——改目录会动用户已排好的布局。
    let spec = sql_spec(Shape::Single);
    let mut ui = state();
    ui.exec = Some(BackendKind::Connection);

    let off = menu::build(&spec, &ui, false, false);
    let item = off
        .find(editor_model::ids::CommandId::new("editor.stop-on-error"))
        .expect("遇错即停在菜单里");
    assert!(!item.toggled, "默认不中断");
    assert!(item.enabled, "有执行器就能拨");
    assert_eq!(item.action, "run.toggle-stop-on-error");

    ui.stop_on_error = true;
    let on = menu::build(&spec, &ui, false, false);
    let item = on
        .find(editor_model::ids::CommandId::new("editor.stop-on-error"))
        .expect("遇错即停在菜单里");
    assert!(item.toggled, "打开后要打勾");

    // 没有执行器：置灰（不摆一个按了没反应的开关）
    ui.exec = None;
    let none = menu::build(&spec, &ui, false, false);
    if let Some(item) = none.find(editor_model::ids::CommandId::new("editor.stop-on-error")) {
        assert!(!item.enabled);
    }
}

#[test]
fn menu_covers_every_menu_command_exactly_once() {
    let spec = sql_spec(Shape::Single);
    let mut ui = state();
    ui.exec = Some(BackendKind::Connection);
    ui.has_result = true;
    ui.lsp_ready = true;
    ui.dirty = true;
    let model = menu::build(&spec, &ui, false, false);
    let ids: Vec<&str> = model.items().map(|item| item.id.as_str()).collect();
    // 34 = 原有 18 条 + F-4a 补的四条（执行当前语句 / 执行选区 / 新结果集 / 历史）
    //      + 执行计划（第九刀）+ 插入模板（第十一刀）+ 血缘 / 资源（刀 7）+ 方言转译（刀 6）
    //      + 分批执行（刀 8 `ExecBatch`）+ 事务开关（刀 9 `TxAutoCommit`）
    //      + 解释计划（本地逻辑算子图，与「执行计划」并存）
    //      + 跳格（C4：下一个 / 上一个单元，导航段）
    //      + 书签管理器（书签回归刀 2，导航段）
    //      + 停止执行（刀 D-6，执行段）
    //      + 遇错即停（刀 D-8，执行段：批量失败策略开关）
    //      + 折叠四条（刀 D-10，编辑段：折叠 / 展开 / 全部折叠 / 全部展开）
    assert_eq!(ids.len(), 39, "菜单必须覆盖全部 39 条命令");
    let unique: Vec<&str> = {
        let mut set: Vec<&str> = ids.clone();
        set.sort_unstable();
        set.dedup();
        set
    };
    assert_eq!(unique.len(), ids.len(), "菜单不得重复同一命令");
    // 与命令表的一致性（顺序可以不同，集合必须相同）
    let mut expected: Vec<&str> = editor_model::command::placed(editor_model::command::Place::Menu)
        .map(|command| command.id.as_str())
        .collect();
    expected.sort_unstable();
    assert_eq!(unique, expected);
}

#[test]
fn menu_sections_have_stable_titles() {
    let spec = sql_spec(Shape::Single);
    let model = menu::build(&spec, &state(), false, false);
    let titles: Vec<&str> = model
        .sections()
        .iter()
        .map(|section| section.group.title())
        .collect();
    assert_eq!(
        titles,
        vec!["文件", "编辑", "运行", "导航", "结果", "语言服务"]
    );
    assert_eq!(
        model
            .find(CommandId::new("editor.execute-all"))
            .map(|i| i.enabled),
        Some(false)
    );
}

#[test]
fn menu_enabled_matches_predicates() {
    let spec = sql_spec(Shape::Single);
    let mut ui = state();
    ui.dirty = true;
    ui.exec = Some(BackendKind::Connection);
    let model = menu::build(&spec, &ui, false, false);
    let enabled = |id: &'static str| model.find(CommandId::new(id)).map(|item| item.enabled);
    assert_eq!(enabled("editor.save"), Some(true), "有改动时保存可点");
    assert_eq!(enabled("editor.execute"), Some(true));
    assert_eq!(
        enabled("editor.run-script"),
        Some(false),
        "SQL 档案没有进程候选"
    );
    assert_eq!(
        enabled("editor.signature-help"),
        Some(false),
        "语言服务未就绪"
    );
    assert_eq!(enabled("editor.export-result"), Some(false), "没有结果");
    assert_eq!(
        enabled("editor.function-manual"),
        Some(true),
        "编辑态即可看函数手册"
    );
}

#[test]
fn status_left_reports_document_identity() {
    let summary = Summary::default();
    let model = status_bar::build(&Input {
        title: "  ",
        dirty: true,
        lock: ReadOnly::NONE.with_view_only(true),
        tier: FileTier::Normal,
        shape: Shape::Single,
        cells: None,
        exec: None,
        channel: None,
        schema: None,
        lsp: None,
        lsp_ready: false,
        audit: None,
        cursor: None,
        selections: 0,
        language: None,
        dialect: None,
        connection_dialect: None,
        in_transaction: false,
        format: None,
        selection: None,
        badges: Default::default(),
        invisibles: Default::default(),
        diagnostics: Some(&summary),
    });
    assert_eq!(
        model.text_for(Slot::Left).as_deref(),
        Some("未命名 · 未保存 · 单文档"),
        "左段只摆文档身份；只读不在状态栏出徽标（用户裁决：锁由工具栏开关表达）"
    );
    assert_eq!(model.tone_for(Slot::Left), Tone::Warning, "脏点比只读更重");
    assert_eq!(
        model.text_for(Slot::Right).as_deref(),
        Some("不可见"),
        "状态栏不重复只读事实（锁由工具栏开关表达）；右段只剩常驻的不可见字符格"
    );
}

#[test]
fn status_left_reports_how_far_the_batch_has_run() {
    // 「全部运行」的进度与"光标在第几格 / 全篇共几格"是两套数：前面的 `2/7` 是格位置，
    // 后面的 `已跑 3/6` 只数排进去的可执行格——两段并存，谁也不冒充谁
    let summary = Summary::default();
    let build = |run: Option<status_bar::CellRun>| {
        status_bar::build(&Input {
            title: "notes.md",
            dirty: false,
            lock: ReadOnly::NONE,
            tier: FileTier::Normal,
            shape: Shape::Cells,
            cells: Some(status_bar::CellCount {
                index: 2,
                total: 7,
                running: None,
                run,
            }),
            exec: None,
            channel: None,
            schema: None,
            lsp: None,
            lsp_ready: false,
            audit: None,
            cursor: None,
            selections: 0,
            language: None,
            dialect: None,
            connection_dialect: None,
            in_transaction: false,
            format: None,
            selection: None,
            badges: Default::default(),
            invisibles: Default::default(),
            diagnostics: Some(&summary),
        })
    };

    let running = build(Some(status_bar::CellRun {
        done: 3,
        total: 6,
        stopped: false,
    }));
    assert_eq!(
        running.text_for(Slot::Left).as_deref(),
        Some("notes.md · 单元格 · 2/7 · 已跑 3/6"),
        "在跑：只报数字，不加「执行中」（那是 per-cell 的事）"
    );
    assert_eq!(running.tone_for(Slot::Left), Tone::Info);

    let stopped = build(Some(status_bar::CellRun {
        done: 3,
        total: 6,
        stopped: true,
    }));
    assert_eq!(
        stopped.text_for(Slot::Left).as_deref(),
        Some("notes.md · 单元格 · 2/7 · 已跑 3/6 · 已停止"),
        "停下：同一段里补「已停止」，原因（第几格为什么失败）留在卡片与日志上"
    );
    assert_eq!(stopped.tone_for(Slot::Left), Tone::Warning);

    let idle = build(None);
    assert_eq!(
        idle.text_for(Slot::Left).as_deref(),
        Some("notes.md · 单元格 · 2/7"),
        "没在跑也不留残留：段自然消失"
    );
}

#[test]
fn status_bar_does_not_repeat_the_lock() {
    // 项目锁与查看态都成立时：状态栏一个字都不说，锁的按下态由工具栏按钮表达
    let summary = Summary::default();
    let model = status_bar::build(&Input {
        title: "orders.sql",
        dirty: false,
        lock: ReadOnly::NONE.with_project(true).with_view_only(true),
        tier: FileTier::Normal,
        shape: Shape::Single,
        cells: None,
        exec: None,
        channel: None,
        schema: None,
        lsp: None,
        audit: None,
        lsp_ready: false,
        cursor: None,
        selections: 0,
        language: None,
        dialect: None,
        connection_dialect: None,
        in_transaction: false,
        format: None,
        selection: None,
        badges: Default::default(),
        invisibles: Default::default(),
        diagnostics: Some(&summary),
    });
    assert_eq!(
        model.text_for(Slot::Left).as_deref(),
        Some("orders.sql · 单文档")
    );
    assert_eq!(
        model.text_for(Slot::Right).as_deref(),
        Some("不可见"),
        "只读原因不在状态栏重复（原因放工具栏锁的 tooltip）；右段只剩不可见字符格"
    );
}

#[test]
fn status_center_reports_executor_and_language_service() {
    let mut model_input = Input {
        title: "query.sql",
        dirty: false,
        lock: ReadOnly::NONE,
        tier: FileTier::Normal,
        shape: Shape::Single,
        cells: None,
        exec: None,
        channel: None,
        schema: None,
        lsp: None,
        audit: None,
        lsp_ready: false,
        cursor: None,
        selections: 0,
        language: None,
        dialect: None,
        connection_dialect: None,
        in_transaction: false,
        format: None,
        selection: None,
        badges: Default::default(),
        invisibles: Default::default(),
        diagnostics: None,
    };
    let model = status_bar::build(&model_input);
    assert_eq!(
        model.text_for(Slot::Center).as_deref(),
        Some("未绑定执行器")
    );
    assert_eq!(model.tone_for(Slot::Center), Tone::Muted);

    model_input.exec = Some(BackendKind::Kernel);
    model_input.lsp = Some("语言服务：降级");
    let model = status_bar::build(&model_input);
    assert_eq!(
        model.text_for(Slot::Center).as_deref(),
        Some("内核 · 语言服务：降级")
    );
    assert_eq!(
        model.tone_for(Slot::Center),
        Tone::Normal,
        "执行器正常即正常"
    );

    model_input.lsp = Some("语言服务：就绪");
    model_input.lsp_ready = true;
    let model = status_bar::build(&model_input);
    assert_eq!(model.tone_for(Slot::Center), Tone::Normal);
}

#[test]
fn status_right_reports_cursor_selection_and_diagnostics() {
    let diags = vec![
        Diag::new(
            0,
            1,
            rds_editor_ui::body::decorations::DiagnosticLevel::Warning,
            "w",
        ),
        Diag::new(
            3,
            5,
            rds_editor_ui::body::decorations::DiagnosticLevel::Error,
            "e",
        ),
    ];
    let summary = rds_editor_ui::body::diagnostics::summary(&diags);
    let model = status_bar::build(&Input {
        title: "a.sql",
        dirty: false,
        lock: ReadOnly::NONE,
        tier: FileTier::Normal,
        shape: Shape::Single,
        cells: None,
        exec: Some(BackendKind::Connection),
        channel: None,
        schema: None,
        lsp: None,
        audit: None,
        lsp_ready: false,
        cursor: Some(CursorSpot {
            line: 12,
            column: 5,
        }),
        selections: 3,
        language: None,
        dialect: None,
        connection_dialect: None,
        in_transaction: false,
        format: None,
        selection: None,
        badges: Default::default(),
        invisibles: Default::default(),
        diagnostics: Some(&summary),
    });
    assert_eq!(
        model.text_for(Slot::Right).as_deref(),
        Some("Ln 12, Col 5 · 3 光标 · 1 个错误 · 1 个警告 · 不可见")
    );
    assert_eq!(model.tone_for(Slot::Right), Tone::Danger, "有错误取错误色");
}

#[test]
fn status_right_is_empty_when_no_diagnostics() {
    let model = status_bar::build(&Input {
        title: "a.sql",
        dirty: false,
        lock: ReadOnly::NONE,
        tier: FileTier::Normal,
        shape: Shape::Single,
        cells: None,
        exec: Some(BackendKind::Connection),
        channel: None,
        schema: None,
        lsp: None,
        audit: None,
        lsp_ready: false,
        cursor: None,
        selections: 1,
        language: None,
        dialect: None,
        connection_dialect: None,
        in_transaction: false,
        format: None,
        selection: None,
        badges: Default::default(),
        invisibles: Default::default(),
        diagnostics: Some(&Summary::default()),
    });
    assert_eq!(
        model.text_for(Slot::Right).as_deref(),
        Some("不可见"),
        "无光标无问题时不显示光标 / 诊断段；只剩常驻的不可见字符格"
    );
}

#[test]
fn status_tone_only_upgrades_to_heaviest() {
    let diags = vec![Diag::new(
        0,
        1,
        rds_editor_ui::body::decorations::DiagnosticLevel::Info,
        "i",
    )];
    let summary = rds_editor_ui::body::diagnostics::summary(&diags);
    let model = status_bar::build(&Input {
        title: "a.sql",
        dirty: false,
        lock: ReadOnly::NONE,
        tier: FileTier::Normal,
        shape: Shape::Single,
        cells: None,
        exec: Some(BackendKind::Process),
        channel: None,
        schema: None,
        lsp: None,
        audit: None,
        lsp_ready: false,
        cursor: Some(CursorSpot { line: 1, column: 1 }),
        selections: 1,
        language: None,
        dialect: None,
        connection_dialect: None,
        in_transaction: false,
        format: None,
        selection: None,
        badges: Default::default(),
        invisibles: Default::default(),
        diagnostics: Some(&summary),
    });
    assert_eq!(model.tone_for(Slot::Right), Tone::Muted, "只有提示仍算中性");
}

#[test]
fn status_left_reports_file_tier_only_when_not_normal() {
    let base = |tier: FileTier| Input {
        title: "big.sql",
        dirty: false,
        lock: ReadOnly::from_tier(tier),
        tier,
        shape: Shape::Single,
        cells: None,
        exec: None,
        channel: None,
        schema: None,
        lsp: None,
        audit: None,
        lsp_ready: false,
        cursor: None,
        selections: 0,
        language: None,
        dialect: None,
        connection_dialect: None,
        in_transaction: false,
        format: None,
        selection: None,
        badges: Default::default(),
        invisibles: Default::default(),
        diagnostics: None,
    };

    // 常规档不摆档位段（"常规"是一个没有信息量的词）
    let model = status_bar::build(&base(FileTier::Normal));
    assert_eq!(
        model.text_for(Slot::Left).as_deref(),
        Some("big.sql · 单文档")
    );
    assert_eq!(
        model.tone_for(Slot::Left),
        Tone::Normal,
        "常规档不把左段压成灰"
    );

    // 大文件：说出来，但不把整段压成警告色——文档仍可编辑，
    // `tone_for` 取最重色调，标题段是 Normal，所以整段仍是 Normal
    let model = status_bar::build(&base(FileTier::Large));
    assert_eq!(
        model.text_for(Slot::Left).as_deref(),
        Some("big.sql · 大文件 · 单文档")
    );
    assert_eq!(model.tone_for(Slot::Left), Tone::Normal);
    assert!(
        model
            .segments()
            .iter()
            .any(|segment| segment.slot == Slot::Left
                && segment.text == "大文件"
                && segment.tone == Tone::Muted),
        "档位段本身是灰字补充说明：{:?}",
        model.segments()
    );

    // 超大文件：档位在左段（内容没加载），只读不再在右段重复（锁在工具栏）
    let model = status_bar::build(&base(FileTier::Huge));
    assert_eq!(
        model.text_for(Slot::Left).as_deref(),
        Some("big.sql · 超大文件 · 单文档")
    );
    assert_eq!(
        model.text_for(Slot::Right).as_deref(),
        Some("不可见"),
        "只读事实由工具栏锁表达、状态栏只说档位；右段只剩不可见字符格"
    );
    assert_eq!(model.tone_for(Slot::Left), Tone::Warning);
}

#[test]
fn status_left_contrasts_the_connection_dialect_when_it_differs() {
    // 文档写 MySQL、连接是 PostgreSQL：执行仍按连接方言，状态栏必须把这件事说出来
    let summary = Summary::default();
    let model = status_bar::build(&Input {
        title: "query.sql",
        dirty: false,
        lock: ReadOnly::NONE,
        tier: FileTier::Normal,
        shape: Shape::Single,
        cells: None,
        exec: Some(BackendKind::Connection),
        channel: Some(ExecChannel::Source),
        schema: None,
        lsp: None,
        lsp_ready: false,
        audit: None,
        cursor: None,
        selections: 0,
        language: Some("SQL"),
        dialect: Some("MySQL"),
        connection_dialect: Some("PostgreSQL"),
        in_transaction: false,
        format: None,
        selection: None,
        badges: Default::default(),
        invisibles: Default::default(),
        diagnostics: Some(&summary),
    });
    assert_eq!(
        model.text_for(Slot::Left).as_deref(),
        Some("query.sql · 单文档 · MySQL · 连接 PostgreSQL"),
        "不一致时两份方言都要摆出来，且对照段带前缀"
    );
    assert!(
        model
            .segments()
            .iter()
            .any(|segment| segment.text == "连接 PostgreSQL"
                && segment.slot == Slot::Left
                && segment.tone == Tone::Warning),
        "对照段是警告色：{:?}",
        model.segments()
    );
    assert_eq!(
        model.tone_for(Slot::Left),
        Tone::Warning,
        "对照段把左段整体压到警告色"
    );
}

#[test]
fn status_left_omits_the_contrast_when_dialects_agree_or_one_side_is_absent() {
    let base = |document: Option<&'static str>, connection: Option<&'static str>| Input {
        title: "query.sql",
        dirty: false,
        lock: ReadOnly::NONE,
        tier: FileTier::Normal,
        shape: Shape::Single,
        cells: None,
        exec: Some(BackendKind::Connection),
        channel: Some(ExecChannel::Source),
        schema: None,
        lsp: None,
        lsp_ready: false,
        audit: None,
        cursor: None,
        selections: 0,
        language: Some("SQL"),
        dialect: document,
        connection_dialect: connection,
        in_transaction: false,
        format: None,
        selection: None,
        badges: Default::default(),
        invisibles: Default::default(),
        diagnostics: None,
    };

    // 两边一致：常态不占位（一致时再报一遍只是噪音）
    let model = status_bar::build(&base(Some("MySQL"), Some("MySQL")));
    assert_eq!(
        model.text_for(Slot::Left).as_deref(),
        Some("query.sql · 单文档 · MySQL")
    );
    assert_eq!(
        model.tone_for(Slot::Left),
        Tone::Normal,
        "没有对照段时左段保持常规色"
    );

    // 只读文档（没有连接方言）：没有可比的一份
    let model = status_bar::build(&base(Some("MySQL"), None));
    assert_eq!(
        model.text_for(Slot::Left).as_deref(),
        Some("query.sql · 单文档 · MySQL")
    );

    // 非 SQL 文档（没有文档方言）：连接方言无处对照
    let model = status_bar::build(&base(None, Some("MySQL")));
    assert_eq!(
        model.text_for(Slot::Left).as_deref(),
        Some("query.sql · 单文档")
    );
}

#[test]
fn chrome_heights_are_rem_multiples_not_pixels() {
    // 口径：这两个高度必须存 **rem 倍率**，视图侧 `rems(...)` 才会随 `rem_size` 缩放。
    // 若谁把 36.0 / 26.0 这类像素值写回来，`rems(36.0)` 在 16px 基准下就是 576px，断言必红。
    use gpui_kit::{px, rems};

    let rem16 = px(16.);
    assert_eq!(
        rems(rds_editor_ui::chrome::TOOLBAR_HEIGHT).to_pixels(rem16),
        px(36.),
        "工具栏容器高在 16px 基准下应等值 36px"
    );
    assert_eq!(
        rems(rds_editor_ui::chrome::STATUS_BAR_HEIGHT).to_pixels(rem16),
        px(24.),
        "状态栏容器高在 16px 基准下应等值 24px（与旧栈 EDITOR_STATUS_BAR_HEIGHT 同值）"
    );
    // 真正的诉求：界面字号变了，高度要跟着变，不能是固定像素
    assert_eq!(
        rems(rds_editor_ui::chrome::TOOLBAR_HEIGHT).to_pixels(px(32.)),
        px(72.),
        "字号翻倍时工具栏高必须翻倍"
    );
    assert_eq!(
        rems(rds_editor_ui::chrome::STATUS_BAR_HEIGHT).to_pixels(px(20.)),
        px(30.),
        "字号 20px 时状态栏高应按比例变化"
    );
    // 描边是物理 1px，按设计不参与缩放
    assert_eq!(rds_editor_ui::chrome::CHROME_BORDER, px(1.));
}

/// 【C6e】审计徽标：给了就摆在中段（跟在执行器 / 通道之后），没给就不摆——
/// 不能把「已记入审计」凭空说出口；文案原样，本层不改写。
#[test]
fn status_center_shows_the_audit_badge_only_when_given() {
    let summary = Summary::default();
    let base = |audit: Option<&'static str>| Input {
        title: "query.sql",
        dirty: false,
        lock: ReadOnly::NONE,
        tier: FileTier::Normal,
        shape: Shape::Single,
        cells: None,
        exec: Some(BackendKind::Connection),
        channel: Some(ExecChannel::Source),
        schema: None,
        lsp: None,
        lsp_ready: false,
        audit,
        cursor: None,
        selections: 0,
        language: None,
        dialect: None,
        connection_dialect: None,
        in_transaction: false,
        format: None,
        selection: None,
        badges: Default::default(),
        invisibles: Default::default(),
        diagnostics: Some(&summary),
    };
    let without = status_bar::build(&base(None));
    assert_eq!(
        without.text_for(Slot::Center).as_deref(),
        Some("SQL 连接 · 源库"),
        "没写审计：中段只有执行器与通道"
    );

    let with = status_bar::build(&base(Some("已记入审计 · prod")));
    assert_eq!(
        with.text_for(Slot::Center).as_deref(),
        Some("SQL 连接 · 源库 · 已记入审计 · prod"),
        "审计徽标跟在通道之后"
    );
    let badge = with
        .segments()
        .iter()
        .find(|segment| segment.text == "已记入审计 · prod")
        .expect("审计徽标要作为独立的一段出现");
    assert_eq!(
        badge.tone,
        Tone::Success,
        "记入审计是一件成事了的事：成功色调"
    );
}

/// 语言段（刀 2）：夹在选区之后、诊断之前——与 VSCode 同位置，诊断永远压轴。
#[test]
fn status_right_puts_the_language_between_selection_and_diagnostics() {
    let diags = vec![Diag::new(
        0,
        1,
        rds_editor_ui::body::decorations::DiagnosticLevel::Error,
        "e",
    )];
    let summary = rds_editor_ui::body::diagnostics::summary(&diags);
    let model = status_bar::build(&Input {
        title: "a.py",
        dirty: false,
        lock: ReadOnly::NONE,
        tier: FileTier::Normal,
        shape: Shape::Single,
        cells: None,
        exec: None,
        channel: None,
        schema: None,
        lsp: None,
        audit: None,
        lsp_ready: false,
        cursor: Some(CursorSpot { line: 2, column: 3 }),
        selections: 2,
        language: Some("Python"),
        dialect: None,
        connection_dialect: None,
        in_transaction: false,
        format: None,
        selection: None,
        badges: Default::default(),
        invisibles: Default::default(),
        diagnostics: Some(&summary),
    });
    assert_eq!(
        model.text_for(Slot::Right).as_deref(),
        Some("Ln 2, Col 3 · 2 光标 · Python · 1 个错误 · 不可见"),
        "语言在选区之后、诊断之前；不可见字符那一格常驻最右（否则没有入口）"
    );

    // 没有光标也没有问题时，语言自己也要摆出来（否则"这是什么语言"只能靠猜后缀）
    let bare = status_bar::build(&Input {
        title: "a.py",
        dirty: false,
        lock: ReadOnly::NONE,
        tier: FileTier::Normal,
        shape: Shape::Single,
        cells: None,
        exec: None,
        channel: None,
        schema: None,
        lsp: None,
        audit: None,
        lsp_ready: false,
        cursor: None,
        selections: 1,
        language: Some("Python"),
        dialect: None,
        connection_dialect: None,
        in_transaction: false,
        format: None,
        selection: None,
        badges: Default::default(),
        invisibles: Default::default(),
        diagnostics: None,
    });
    assert_eq!(
        bare.text_for(Slot::Right).as_deref(),
        Some("Python · 不可见")
    );
    assert_eq!(
        bare.tone_for(Slot::Right),
        Tone::Muted,
        "语言是中性补充说明"
    );

    // 状态栏右段的入口点 = 行列（转到行列）、选中（选区详情）、缩进 / 编码 / 行尾 / 磁盘大小
    // （各自弹层）、语言（换语言）、光标数（多光标三条动作）、不可见字符；「诊断」仍是纯文案。
    // 模式入口在工具栏最左固定前置，状态栏不承载任何模式段（刀 4 修正）
    let language = model
        .segments()
        .iter()
        .find(|segment| segment.slot == Slot::Right && segment.text == "Python")
        .expect("语言段要作为独立一段出现");
    assert_eq!(
        language.action,
        Some(rds_editor_ui::chrome::status_bar::SegmentAction::PickLanguage),
        "语言段必须标成可点：点开 = 换语言"
    );
    // 本用例的输入只有光标 / 多光标 / 语言 / 诊断四项
    let actions: Vec<(
        String,
        Option<rds_editor_ui::chrome::status_bar::SegmentAction>,
    )> = model
        .segments()
        .iter()
        .filter(|segment| segment.slot == Slot::Right && segment.text != "Python")
        .map(|segment| (segment.text.clone(), segment.action))
        .collect();
    assert_eq!(
        actions,
        vec![
            (
                "Ln 2, Col 3".to_string(),
                Some(rds_editor_ui::chrome::status_bar::SegmentAction::GotoPosition)
            ),
            (
                "2 光标".to_string(),
                Some(rds_editor_ui::chrome::status_bar::SegmentAction::CursorStat)
            ),
            ("1 个错误".to_string(), None),
            (
                "不可见".to_string(),
                Some(rds_editor_ui::chrome::status_bar::SegmentAction::PickWhitespace)
            ),
        ],
        "右槽里行列 / 光标数 / 不可见格可点，诊断不得被顺带标成可点"
    );
}

#[test]
fn tx_switch_reflects_the_session_and_carries_its_tag() {
    // 刀 9：「事务」格两态——不在事务里（未按下）/ 在事务里（按下，再点即 COMMIT）。
    // 开关态只读会话快照（`UiState::in_transaction`），按钮不自存状态。
    let spec = sql_spec(Shape::Single);
    let layout = ToolbarLayout::default_layout();
    let mut ui = state();
    ui.exec = Some(BackendKind::Connection);

    let closed = toolbar::build(&spec, &ui, false, false, &layout, 3);
    let entry = closed
        .all_entries()
        .find(|entry| entry.id.as_str() == "editor.tx-auto-commit")
        .expect("事务格默认可见，必须在布局里摆出来");
    assert!(entry.enabled, "有执行器时可点");
    assert!(!entry.toggled, "不在事务里 = 未按下");
    assert_eq!(entry.action, "sql.tx", "点下去发事务标签");

    ui.in_transaction = true;
    let opened = toolbar::build(&spec, &ui, false, false, &layout, 3);
    let entry = opened
        .all_entries()
        .find(|entry| entry.id.as_str() == "editor.tx-auto-commit")
        .expect("事务格默认可见，必须在布局里摆出来");
    assert!(entry.toggled, "在事务里 = 按下（再点即 COMMIT）");

    // 事务挂在连接上：没有执行器就没有事务，这一格必须置灰
    ui.exec = None;
    ui.in_transaction = false;
    let none = toolbar::build(&spec, &ui, false, false, &layout, 3);
    if let Some(entry) = none
        .all_entries()
        .find(|entry| entry.id.as_str() == "editor.tx-auto-commit")
    {
        assert!(!entry.enabled, "无执行器时事务格不得可点");
    }
}

#[test]
fn status_bar_shows_the_tx_segment_only_inside_a_transaction() {
    // 刀 9：TX 段只在事务里出现（旧栈「TX 未开启」不占位），紧跟左段的文档 / 连接事实，警告色。
    let input = |in_transaction: bool| Input {
        title: "query.sql",
        dirty: false,
        lock: ReadOnly::NONE,
        tier: FileTier::Normal,
        shape: Shape::Single,
        cells: None,
        exec: Some(BackendKind::Connection),
        channel: None,
        schema: None,
        lsp: None,
        lsp_ready: false,
        audit: None,
        cursor: None,
        selections: 1,
        language: Some("SQL"),
        dialect: Some("PostgreSQL"),
        connection_dialect: None,
        in_transaction,
        format: None,
        selection: None,
        badges: Default::default(),
        invisibles: Default::default(),
        diagnostics: None,
    };

    let closed = status_bar::build(&input(false));
    assert!(
        closed
            .segments()
            .iter()
            .all(|segment| segment.text != "TX 已开启"),
        "不在事务里时 TX 段不占位"
    );

    let opened = status_bar::build(&input(true));
    let segment = opened
        .segments()
        .iter()
        .find(|segment| segment.text == "TX 已开启")
        .expect("在事务里时必须出 TX 段");
    assert_eq!(segment.slot, Slot::Left, "TX 段跟随连接 / 文档事实，放左段");
    assert_eq!(segment.tone, Tone::Warning, "未提交是风险态，用警告色");
}
