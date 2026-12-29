// 责任: editor-model 的 L1 单测（命令表：唯一性、位置、谓词真值表）。

use rds_editor_model::command::{
    ActionRef, COMMANDS, CommandSpec, Place, SpecView, UiState, by_id, placed,
};
use rds_editor_model::ids::CommandId;
use rds_editor_model::lang::registry::{self, LangRegistry};
use rds_editor_model::session::BackendKind;
use rds_editor_model::spec::Shape;

fn view(shape: Shape, lang: rds_editor_model::ids::LangId) -> SpecView {
    SpecView::new(shape, lang).with_profile(LangRegistry::new().get(lang))
}

fn sql_view() -> SpecView {
    view(Shape::Single, registry::SQL)
}

fn editable() -> UiState {
    UiState {
        exec: Some(BackendKind::Connection),
        ..UiState::default()
    }
}

fn command(id: &'static str) -> &'static CommandSpec {
    by_id(CommandId::new(id)).expect("命令必须在表里")
}

#[test]
fn every_id_title_tag_and_place_is_well_formed() {
    let mut ids: Vec<&str> = Vec::new();
    let mut tags: Vec<&str> = Vec::new();
    for spec in COMMANDS {
        assert!(!spec.id.as_str().is_empty());
        assert!(!spec.title.is_empty(), "{} 没有标题", spec.id.as_str());
        assert!(
            !spec.action.tag().is_empty(),
            "{} 没有动作标签",
            spec.id.as_str()
        );
        assert!(
            !spec.places.is_empty(),
            "{} 没有任何展示位置",
            spec.id.as_str()
        );
        assert!(
            !ids.contains(&spec.id.as_str()),
            "命令 id 重复：{}",
            spec.id.as_str()
        );
        // 同一动作标签出现两次 = ui dispatch 无法无歧义分发
        assert!(
            !tags.contains(&spec.action.tag()),
            "动作标签重复：{}",
            spec.action.tag()
        );
        ids.push(spec.id.as_str());
        tags.push(spec.action.tag());
    }
}

#[test]
fn by_id_exposes_typos_instead_of_silently_returning_a_default() {
    assert!(by_id(CommandId::new("editor.save")).is_some());
    assert!(
        by_id(CommandId::new("editor.sav")).is_none(),
        "拼错的 id 必须是 None"
    );
}

#[test]
fn placed_keeps_table_order_and_only_lists_its_own_place() {
    let toolbar: Vec<&str> = placed(Place::Toolbar)
        .map(|spec| spec.id.as_str())
        .collect();
    assert!(!toolbar.is_empty());
    assert!(toolbar.contains(&"editor.execute"), "工具栏要有执行");
    assert!(
        !toolbar.contains(&"editor.close"),
        "关闭面板不上工具栏（只在菜单/命令面板）"
    );

    // 顺序与表顺序一致：取并集后按表索引单调
    let table_order: Vec<&str> = COMMANDS.iter().map(|spec| spec.id.as_str()).collect();
    let mut last = 0usize;
    for id in toolbar {
        let index = table_order.iter().position(|p| *p == id).expect("来自表内");
        assert!(index >= last, "工具栏顺序必须跟随表顺序");
        last = index;
    }
}

#[test]
fn save_needs_dirty_and_writable() {
    let save = command("editor.save");
    let clean = UiState::default();
    assert!(!save.enabled(&sql_view(), &clean), "干净文档不必保存");
    let dirty = UiState {
        dirty: true,
        ..UiState::default()
    };
    assert!(save.enabled(&sql_view(), &dirty));
    let read_only_dirty = UiState {
        dirty: true,
        read_only: true,
        ..UiState::default()
    };
    assert!(
        !save.enabled(&sql_view(), &read_only_dirty),
        "只读时不能保存"
    );
}

#[test]
fn toggle_comment_needs_no_selection_but_does_need_a_line_comment_language() {
    let toggle = command("editor.toggle-comment");
    // 光标停在一行上就按 `Ctrl+/` 是最常见的用法：没有选区也必须可点（作用当前行）
    assert!(toggle.enabled(&sql_view(), &editable()));

    let with_selection = UiState {
        has_selection: true,
        ..editable()
    };
    assert!(
        toggle.enabled(&sql_view(), &with_selection),
        "SQL 有 -- 前缀"
    );

    // Markdown 只有块注释，没有行前缀 → 置灰（不是"点了没反应"）
    assert!(
        !toggle.enabled(&view(Shape::Single, registry::MARKDOWN), &with_selection),
        "Markdown 不支持行注释"
    );
    // 语言没注册过：能力位全假 → 置灰
    let unregistered =
        SpecView::new(Shape::Single, rds_editor_model::ids::LangId::new("nope")).with_profile(None);
    assert!(!toggle.enabled(&unregistered, &with_selection));

    // 只读：任何语言都不给注释
    let read_only = UiState {
        read_only: true,
        ..editable()
    };
    assert!(!toggle.enabled(&sql_view(), &read_only));
}

#[test]
fn execute_needs_an_executor_and_run_script_needs_a_process_capable_language() {
    let execute = command("editor.execute");
    let run_script = command("editor.run-script");

    let readonly = UiState::default();
    assert!(
        !execute.enabled(&sql_view(), &readonly),
        "没有执行器不能执行"
    );

    let connected = UiState {
        exec: Some(BackendKind::Connection),
        ..UiState::default()
    };
    assert!(execute.enabled(&sql_view(), &connected));

    // SQL 没有进程运行候选 → "运行脚本"置灰
    assert!(!run_script.enabled(&sql_view(), &connected));
    // Python 有 → 可点（但仍要求非只读）
    let python = view(Shape::Single, registry::PYTHON);
    assert!(run_script.enabled(&python, &connected));
    let python_readonly = UiState {
        exec: Some(BackendKind::Process),
        read_only: true,
        ..UiState::default()
    };
    assert!(!run_script.enabled(&python, &python_readonly));
}

#[test]
fn lsp_toggle_only_exists_for_an_external_language_server() {
    let toggle = command("editor.toggle-lsp");

    // 内置引擎（SQL）：语言服务恒在，没有"关掉"这回事 → 不摆开关
    assert!(
        !toggle.enabled(&sql_view(), &editable()),
        "内置引擎不需要开关（用户口径 LSP = 内置引擎）"
    );

    // 外部服务（Python 那档）：可以开关
    let with_external = UiState {
        lsp_switchable: true,
        ..editable()
    };
    assert!(toggle.enabled(&view(Shape::Single, registry::PYTHON), &with_external));

    // 开关是视图态、不是编辑动作：只读文档照样能开关（悬停 / 定义对只读文档同样有意义）
    let read_only = UiState {
        read_only: true,
        ..with_external
    };
    assert!(toggle.enabled(&view(Shape::Single, registry::PYTHON), &read_only));
}

#[test]
fn signature_help_and_export_result_follow_their_state_bits() {
    let signature = command("editor.signature-help");
    assert!(!signature.enabled(&sql_view(), &editable()), "SQL 不拉 LSP");
    let lsp_up = UiState {
        lsp_ready: true,
        ..editable()
    };
    assert!(signature.enabled(&sql_view(), &lsp_up));

    let export = command("editor.export-result");
    assert!(!export.enabled(&sql_view(), &editable()));
    let with_result = UiState {
        has_result: true,
        ..editable()
    };
    assert!(export.enabled(&sql_view(), &with_result));
}

#[test]
fn unconditional_commands_stay_enabled_in_a_read_only_empty_panel() {
    let open = command("editor.open");
    let close = command("editor.close");
    let nothing = UiState {
        read_only: true,
        ..UiState::default()
    };
    assert!(open.enabled(&sql_view(), &nothing));
    assert!(close.enabled(&sql_view(), &nothing));
}

#[test]
fn stop_needs_an_executor_but_not_a_writable_document() {
    // 刀 D-6：「停止执行」的前提是"有执行器"，不是"能改文档"——
    // 只读文档里跑着的查询同样要能停，所以只读位不参与判据。
    let stop = command("editor.stop");
    assert!(
        !stop.enabled(&sql_view(), &UiState::default()),
        "没有执行器就没有可停的执行"
    );

    let with_exec = UiState {
        exec: Some(BackendKind::Connection),
        ..UiState::default()
    };
    assert!(stop.enabled(&sql_view(), &with_exec));

    let read_only_with_exec = UiState {
        read_only: true,
        ..with_exec
    };
    assert!(
        stop.enabled(&sql_view(), &read_only_with_exec),
        "只读文档也要能停"
    );
}

#[test]
fn stop_on_error_needs_an_executor_and_lands_in_the_menu_and_palette() {
    // 刀 D-8：「遇错即停」是批量执行的失败策略开关，没有执行器就无可谈的批量
    let toggle = command("editor.stop-on-error");
    assert!(!toggle.enabled(&sql_view(), &UiState::default()));

    let with_exec = UiState {
        exec: Some(BackendKind::Connection),
        ..UiState::default()
    };
    assert!(toggle.enabled(&sql_view(), &with_exec));
    // 只读文档里的批量执行同样适用（策略不是改文本）
    let read_only = UiState {
        read_only: true,
        ..with_exec
    };
    assert!(toggle.enabled(&sql_view(), &read_only));

    // 落点：菜单 + 命令面板（不占工具栏目录位；改目录会动用户布局）
    assert!(toggle.in_place(Place::Menu));
    assert!(toggle.in_place(Place::Palette));
    assert!(!toggle.in_place(Place::Toolbar));
}

#[test]
fn fold_commands_follow_the_language_fold_plan_not_the_text() {
    // 刀 D-10：折叠四条按"语言有没有 FoldPlan"判可点，不看这一份文本里到底有没有块
    for id in [
        "editor.fold-toggle",
        "editor.fold-unfold",
        "editor.fold-all",
        "editor.unfold-all",
    ] {
        let fold = command(id);
        assert!(
            fold.enabled(&sql_view(), &editable()),
            "{id} 在 SQL 上应可点"
        );
        // 只读文档同样能折（折叠是视图形态，不是改文本）
        let read_only = UiState {
            read_only: true,
            ..UiState::default()
        };
        assert!(fold.enabled(&sql_view(), &read_only), "{id} 只读也要能折");
        // 语言没注册过 → 没有 FoldPlan → 置灰
        let unregistered = SpecView::new(Shape::Single, rds_editor_model::ids::LangId::new("nope"))
            .with_profile(None);
        assert!(
            !fold.enabled(&unregistered, &editable()),
            "{id} 无折叠方案应置灰"
        );
        // 落点：菜单 + 命令面板，不上工具栏（工具栏目录是持久化布局，加条目会动用户布局）
        assert!(fold.in_place(Place::Menu) && fold.in_place(Place::Palette));
        assert!(!fold.in_place(Place::Toolbar));
    }
}

#[test]
fn action_tags_are_stable_labels_not_gui_types() {
    // 标签是 ui dispatch 的键：只断言形状（不含空白、不含命名空间冒号）
    for spec in COMMANDS {
        let tag: ActionRef = spec.action;
        assert!(!tag.tag().contains(char::is_whitespace));
        assert!(
            !tag.tag().contains("::"),
            "标签不是 Rust 路径: {}",
            tag.tag()
        );
    }
}
