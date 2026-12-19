//! 「加源」向导的对话框外壳、第 1 步（选类型）与文件源第 2 步（来源 + 扫描 + 每组形态 + 建在哪）。
//!
//! 结构：标题 + 步骤条 + 当前步内容 + 底部（取消 / 返回 / 下一步）。
//! 状态活在 `Rc<RefCell<Wizard>>`（dialog 的 builder 是每帧重建的 `Fn`，不能往闭包里
//! 存 `&mut`）；每次改动后 `Shared::notify_host` 让窗口重画，与 `visible_databases_dialog`
//! 同一做法。扫描走后台线程（目录里几万个文件时不能把窗口卡住），回执回到 foreground
//! 再写进同一份状态。
//!
//! 口径：`docs/architecture/layout/add-source-spec.md` §1–§4。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use engine::duckdb::file_source::{
    DataForm, GroupDraft, GroupKind, Issue, IssueLevel, PoolMode, ScanReport, Shape,
};
use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Theme;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::Sizable as _;
use gpui_kit::{App, AppContext as _, Entity, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div, px, rems};
use shared::i18n::tr;

use super::state::{Compose, ComposeTab, SourceKind, Step, Wizard, root_tail};
use crate::panels::Shared;

/// 打开「加源」向导（唯一入口：数据对象面板工具栏）。
pub fn open_add_source(shared: Shared, window: &mut Window, cx: &mut App) {
    let taken = taken_schemas(&shared);
    let state = Rc::new(RefCell::new(Wizard::new(taken)));
    let name_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("源名（可中文）")));
    let alias_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("catalog 名（ascii）")));
    let schemas_input =
        cx.new(|cx| InputState::new(window, cx).placeholder(tr("默认全部（逗号分隔）")));
    // 第 3 步的 SQL 编辑器（多行）。值以编辑器为准，动作发生时再收进 `Wizard.sql`
    let sql_editor = cx.new(|cx| TextareaState::new(window, cx).rows(14));
    // 排除规则的追加框（原型第 2B 节的 chips）
    let exclude_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("排除名")));

    window.open_dialog(cx, move |dialog, _window, cx| {
        let theme = cx.theme();
        let wizard = state.borrow();
        let name = name_of(&name_input, cx);
        let alias = name_of(&alias_input, cx);
        let shared_frame = shared.clone();
        let state_pick = state.clone();
        let state_next = state.clone();
        let state_back = state.clone();

        let mut body = div().v_flex().w_full().gap_3().child(step_bar(&wizard, theme));
        body = match (wizard.step, wizard.kind) {
            (Step::Kind, _) => body.child(kind_step(&wizard, theme, shared_frame, state_pick)),
            (Step::Configure, Some(SourceKind::File)) => body.child(file_step(
                &wizard,
                theme,
                shared.clone(),
                state.clone(),
                name_input.clone(),
                exclude_input.clone(),
                &name,
            )),
            (Step::Configure, Some(SourceKind::Database)) => body.child(db_step(
                &wizard,
                theme,
                shared.clone(),
                state.clone(),
                alias_input.clone(),
                schemas_input.clone(),
            )),
            (Step::Scan, _) => body.child(check_step(
                &wizard,
                theme,
                &sql_editor,
                shared.clone(),
                state.clone(),
                cx,
            )),
            (Step::Run, _) => body.child(run_step(
                &wizard,
                theme,
                &sql_editor,
                shared.clone(),
                state.clone(),
            )),
            // 类型还没选时不该走到后面几步；真到了也只说清"还没选类型"
            (step, _) => body.child(placeholder_step(step, theme)),
        };

        let sql_now = sql_editor.read(cx).value().to_string();

        let mut footer = DialogFooter::new();
        // 配置步底栏最左的「自定义 SQL」：它就是第 3 步那段映射 SQL，
        // 点它等于「下一步」，只是明说"可以去手写 / 改这段 SQL"（原型 2A / 2B 底栏）。
        if wizard.step == Step::Configure {
            let can = wizard.can_advance_with_sql(&name, &alias, &sql_now);
            let shared_sql = shared.clone();
            let state_sql = state.clone();
            let input_sql = name_input.clone();
            let alias_sql = alias_input.clone();
            let schemas_sql = schemas_input.clone();
            let editor_sql = sql_editor.clone();
            footer = footer.child(
                div().flex_1().h_flex().child(
                    Button::new("add-source-custom-sql")
                        .ghost()
                        .small()
                        .label(tr("自定义 SQL"))
                        .disabled(!can)
                        .on_click(move |_, window, cx| {
                            advance_wizard(
                                &state_sql,
                                &shared_sql,
                                &input_sql,
                                &alias_sql,
                                &schemas_sql,
                                &editor_sql,
                                window,
                                cx,
                            );
                        }),
                ),
            );
        }
        if wizard.step.prev().is_some() {
            let shared_back = shared.clone();
            footer = footer.child(
                Button::new("add-source-back")
                    .secondary()
                    .label(tr("返回"))
                    .on_click(move |_, _window, cx| {
                        if state_back.borrow_mut().back() {
                            shared_back.notify_host(cx);
                        }
                    }),
            );
        }
        footer = footer.child(
            Button::new("add-source-cancel")
                .secondary()
                .label(tr("取消"))
                .on_click(|_, window, cx| window.close_dialog(cx)),
        );
        if wizard.step != Step::Run {
            let can = wizard.can_advance_with_sql(&name, &alias, &sql_now);
            let shared_next = shared.clone();
            let input_next = name_input.clone();
            let alias_next = alias_input.clone();
            let schemas_next = schemas_input.clone();
            let editor_next = sql_editor.clone();
            footer = footer.child(
                Button::new("add-source-next")
                    .primary()
                    .label(tr("下一步"))
                    .disabled(!can)
                    .on_click(move |_, window, cx| {
                        advance_wizard(
                            &state_next,
                            &shared_next,
                            &input_next,
                            &alias_next,
                            &schemas_next,
                            &editor_next,
                            window,
                            cx,
                        );
                    }),
            );
        } else if wizard.run.as_ref().is_some_and(|run| run.ok) {
            footer = footer.child(
                Button::new("add-source-finish")
                    .primary()
                    .label(tr("完成"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            );
        }

        dialog
            .title(tr("加源"))
            .w(px(900.0))
            .child(body)
            .footer(footer)
            .on_cancel(|_, _, _| true)
    });
}

/// 步骤条：`1 类型 · 2 配置 · 3 预检 · 4 执行`（当前步高亮）。
fn step_bar(wizard: &Wizard, theme: &Theme) -> impl IntoElement {
    let mut row = div().h_flex().items_center().w_full().gap_2().text_xs();
    for (index, step) in Step::ALL.iter().enumerate() {
        if index > 0 {
            row = row.child(
                div()
                    .text_color(theme.colors.muted_foreground)
                    .child("·"),
            );
        }
        let current = *step == wizard.step;
        row = row.child(
            div()
                .px_1()
                .text_color(if current {
                    theme.colors.primary
                } else {
                    theme.colors.muted_foreground
                })
                .child(SharedString::from(format!(
                    "{} {}",
                    step.index(),
                    tr(step.title())
                ))),
        );
    }
    row
}

/// 第 1 步：两种源二选一（Radio 承载键盘与命中，卡片只画选中描边）。
fn kind_step(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    let mut column = div().v_flex().w_full().gap_2();
    for kind in [SourceKind::Database, SourceKind::File] {
        let picked = wizard.kind == Some(kind);
        let radio_id = SharedString::from(format!("add-source-kind-{}", kind.label()));
        let shared_pick = shared.clone();
        let state_pick = state.clone();
        column = column.child(
            div()
                .v_flex()
                .w_full()
                .gap_1()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(if picked {
                    theme.colors.primary
                } else {
                    theme.colors.border
                })
                .bg(if picked {
                    theme.colors.list_active
                } else {
                    theme.colors.background
                })
                .child(
                    Radio::new(radio_id)
                        .checked(picked)
                        .label(tr(kind.label()))
                        .on_click(move |_checked, _window, cx| {
                            state_pick.borrow_mut().pick(kind);
                            shared_pick.notify_host(cx);
                        }),
                )
                .child(
                    div()
                        .pl(rems(1.5))
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr(kind.hint())),
                ),
        );
    }
    column
}

/// 文件源第 2 步：来源 → 扫描结果 → 每组形态 → 建在哪。
fn file_step(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    name_input: Entity<InputState>,
    exclude_input: Entity<InputState>,
    name: &str,
) -> impl IntoElement {
    let mut column = div().v_flex().w_full().gap_3();

    // ---------- 来源 ----------
    column = column.child(section_title(theme, "来源", "一个目录、一批文件，或单个文件"));
    let mut roots = div().v_flex().w_full().gap_1();
    if wizard.draft.roots.is_empty() {
        roots = roots.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("还没选来源：先选目录或文件，扫描结果会出现在下面。")),
        );
    }
    for (index, root) in wizard.draft.roots.iter().enumerate() {
        roots = roots.child(root_row(index, root, theme, shared.clone(), state.clone()));
    }
    let pick_dir = {
        let shared_pick = shared.clone();
        let state_pick = state.clone();
        let input_pick = name_input.clone();
        Button::new("add-source-pick-dir")
            .outline()
            .small()
            .icon(gpui_kit::assets::IconName::FolderOpen)
            .label(tr("选目录…"))
            .on_click(move |_, _window, cx| {
                let picked = rfd::FileDialog::new()
                    .set_title("选择要读的目录")
                    .pick_folder()
                    .map(|path| path.to_string_lossy().to_string());
                if let Some(path) = picked {
                    state_pick.borrow_mut().add_roots(vec![path]);
                    start_scan(
                        state_pick.clone(),
                        shared_pick.clone(),
                        name_of(&input_pick, cx),
                        cx,
                    );
                }
            })
    };
    let pick_files = {
        let shared_pick = shared.clone();
        let state_pick = state.clone();
        let input_pick = name_input.clone();
        Button::new("add-source-pick-files")
            .outline()
            .small()
            .icon(gpui_kit::assets::IconName::File)
            .label(tr("选文件…"))
            .on_click(move |_, _window, cx| {
                let picked: Vec<String> = rfd::FileDialog::new()
                    .set_title("选择要读的文件（可多选）")
                    .pick_files()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|path| path.to_string_lossy().to_string())
                    .collect();
                if !picked.is_empty() {
                    state_pick.borrow_mut().add_roots(picked);
                    start_scan(
                        state_pick.clone(),
                        shared_pick.clone(),
                        name_of(&input_pick, cx),
                        cx,
                    );
                }
            })
    };
    let recurse = {
        let state_flag = state.clone();
        let shared_flag = shared.clone();
        Checkbox::new("add-source-recurse")
            .small()
            .checked(wizard.draft.recurse)
            .label(tr("递归子目录"))
            .on_click(move |checked, _window, cx| {
                state_flag.borrow_mut().set_recurse(*checked);
                shared_flag.notify_host(cx);
            })
    };
    column = column.child(
        roots.child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .mt_1()
                .child(pick_dir)
                .child(pick_files)
                .child(recurse),
        ),
    );
    // 排除规则 chips（原型第 2B 节）：点「×」删一条，右边输入框追加。规则写进源登记，
    // 重建沿用；改动后必须重扫——清单是扫描那一刻定下的。
    let mut excludes = div().h_flex().w_full().items_center().gap_2().flex_wrap();
    for pattern in wizard.draft.excludes.clone() {
        let state_remove = state.clone();
        let shared_remove = shared.clone();
        let input_rescan = name_input.clone();
        let pattern_remove = pattern.clone();
        excludes = excludes.child(
            Tag::secondary()
                .small()
                .rounded_full()
                .child(tr("排除"))
                .child(SharedString::from(pattern.clone()))
                .child(
                    Button::new(SharedString::from(format!(
                        "add-source-exclude-remove-{pattern}"
                    )))
                    .ghost()
                    .small()
                    .label("×")
                    .on_click(move |_, _window, cx| {
                        state_remove.borrow_mut().remove_exclude(&pattern_remove);
                        start_scan(
                            state_remove.clone(),
                            shared_remove.clone(),
                            name_of(&input_rescan, cx),
                            cx,
                        );
                        shared_remove.notify_host(cx);
                    }),
                ),
        );
    }
    let add_exclude = {
        let state_add = state.clone();
        let shared_add = shared.clone();
        let input_add = exclude_input.clone();
        let input_rescan = name_input.clone();
        Button::new("add-source-exclude-add")
            .outline()
            .small()
            .label(tr("添加"))
            .on_click(move |_, window, cx| {
                let pattern = name_of(&input_add, cx);
                if !state_add.borrow_mut().add_exclude(&pattern) {
                    return;
                }
                input_add.update(cx, |input, cx| input.set_value("", window, cx));
                start_scan(
                    state_add.clone(),
                    shared_add.clone(),
                    name_of(&input_rescan, cx),
                    cx,
                );
                shared_add.notify_host(cx);
            })
    };
    column = column.child(
        excludes
            .child(div().w(px(180.0)).child(Input::new(&exclude_input).small()))
            .child(add_exclude),
    );

    // ---------- 扫描结果 ----------
    column = column.child(scan_section(wizard, theme, shared.clone(), state.clone(), name));

    // ---------- 建在哪 ----------
    column = column.child(section_title(theme, "建在哪", "一个源一个 schema，整建整删"));
    let schema = wizard.schema_for(name);
    column = column.child(
        div()
            .h_flex()
            .w_full()
            .gap_3()
            .items_end()
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .gap_1()
                    .child(field_label(theme, "源名"))
                    .child(Input::new(&name_input)),
            )
            .child(
                div()
                    .v_flex()
                    .w(px(240.0))
                    .gap_1()
                    .child(field_label(theme, "schema"))
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .h(px(30.0))
                            .px_2()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.colors.border)
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .child(SharedString::from(if name.trim().is_empty() {
                                        "按源名生成".to_string()
                                    } else {
                                        schema
                                    })),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.colors.muted_foreground)
                                    .child(tr("落项目分析库")),
                            ),
                    ),
            ),
    );
    column = column.child(
        div()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child(tr("引用名形如 \"src_x\".\"表\"：视图每次查询读源文件，物化表是建源那一刻的快照。")),
    );

    column
}

/// 扫描块：状态行 + 分组表 + 估算 + 跳过 / 问题清单。
fn scan_section(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    name: &str,
) -> impl IntoElement {
    let mut block = div().v_flex().w_full().gap_2();
    let header = {
        let rescan = {
            let shared_rescan = shared.clone();
            let state_rescan = state.clone();
            let name_rescan = name.to_string();
            Button::new("add-source-rescan")
                .ghost()
                .small()
                .icon(gpui_kit::assets::IconName::RefreshCw)
                .label(tr("重新扫描"))
                .disabled(wizard.draft.roots.is_empty() || wizard.scanning)
                .on_click(move |_, _window, cx| {
                    start_scan(
                        state_rescan.clone(),
                        shared_rescan.clone(),
                        name_rescan.clone(),
                        cx,
                    );
                })
        };
        let status = if wizard.scanning {
            "扫描中…"
        } else {
            match wizard.scan.as_ref() {
                Some(report) => {
                    if report.groups.iter().all(|group| group.files.is_empty()) {
                        "没扫到可读的文件"
                    } else {
                        "扫描结果"
                    }
                }
                None => "还没扫描",
            }
        };
        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .child(SharedString::from(status.to_string())),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("每组可单独定数据形态与建表方式；跨组不合并（reader 不同）")),
            )
            .child(div().flex_1())
            .child(rescan)
    };
    block = block.child(header);

    match (wizard.scanning, wizard.scan.as_ref()) {
        (true, _) => {
            block = block.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("正在列出目录并读表头（跳过 .git / node_modules / target）；文件多时要几秒。")),
            );
        }
        (false, Some(report)) => {
            block = block.child(group_table(report, theme, shared.clone(), state.clone()));
            block = block.child(estimate_line(wizard, report, theme));
            // 原型第 2B 节表尾的两条说明：把「视图=实时 / 物化=快照」讲透，
            // 否则用户只知道两个词，不知道代价（一个占空间、一个会断）。
            block = block.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr(
                        "视图 · 实时：每次查询都读源文件，源改了结果跟着变；不占空间，源删了 / 挪了就断。物化表 · 快照：建的那一刻定格成表，源再变不影响；占空间（≈源体积）。",
                    )),
            );
            if !report.skipped.is_empty() {
                let mut line = format!(
                    "跳过 {} 个：",
                    report.skipped.len()
                );
                for skipped in report.skipped.iter().take(3) {
                    line.push_str(&format!(
                        "{}（{}） ",
                        root_tail(&skipped.path),
                        skipped.reason
                    ));
                }
                if report.skipped.len() > 3 {
                    line.push_str(&format!("… 还有 {} 个", report.skipped.len() - 3));
                }
                block = block.child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(SharedString::from(line)),
                );
            }
            for issue in &report.issues {
                block = block.child(issue_line(issue, theme));
            }
        }
        (false, None) => {}
    }
    block
}

/// 分组表：类型组 / 文件 / 读取方式 / 数据形态 / 形态 / 结果。
fn group_table(
    report: &ScanReport,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    let mut table = div().v_flex().w_full().gap_1();
    table = table.child(
        div()
            .h_flex()
            .w_full()
            .gap_2()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child(cell("类型组", 168.0))
            .child(cell("文件", 44.0))
            .child(cell("读取方式", 96.0))
            .child(cell("数据形态", 150.0))
            .child(cell("形态", 300.0))
            .child(cell("结果", 96.0)),
    );
    for group in report.groups.iter().filter(|group| !group.files.is_empty()) {
        table = table.child(group_row(group, report.excel_ready, theme, shared.clone(), state.clone()));
    }
    table
}

fn group_row(
    group: &GroupDraft,
    excel_ready: bool,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    let kind = group.kind;
    let non_data = kind == GroupKind::NonData;
    let mut row = div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .py_1()
        .border_b_1()
        .border_color(theme.colors.border)
        .text_xs();

    // 类型组
    let mut name_cell = div()
        .w(px(168.0))
        .flex_none()
        .v_flex()
        .gap_1()
        .child(
            div().h_flex().items_center().gap_1().child(
                div()
                    .text_color(if non_data {
                        theme.colors.muted_foreground
                    } else {
                        theme.colors.foreground
                    })
                    .child(tr(kind.label())),
            ),
        );
    if non_data {
        name_cell = name_cell.child(
            div()
                .text_color(theme.colors.muted_foreground)
                .child(tr("默认不读，勾选后整文件一行")),
        );
    }
    row = row.child(name_cell);
    row = row.child(cell(&group.files.len().to_string(), 44.0));
    row = row.child(cell(kind.reader(), 96.0));

    // 数据形态：视图 / 物化（非数据固定视图）
    if non_data {
        row = row.child(
            div()
                .w(px(150.0))
                .flex_none()
                .text_color(theme.colors.muted_foreground)
                .child(tr("视图 · 实时")),
        );
    } else {
        let mut forms = div().h_flex().w(px(210.0)).flex_none().items_center().gap_2();
        for (form, label) in [
            (DataForm::View, "视图 · 实时"),
            (DataForm::Materialized, "物化表 · 快照"),
        ] {
            let picked = group.form == form;
            let shared_pick = shared.clone();
            let state_pick = state.clone();
            forms = forms.child(
                Radio::new(SharedString::from(format!(
                    "add-source-form-{}-{}",
                    kind.key(),
                    form.key()
                )))
                .small()
                .checked(picked)
                .label(tr(label))
                .on_click(move |_checked, _window, cx| {
                    state_pick.borrow_mut().set_group_form(kind, form);
                    shared_pick.notify_host(cx);
                }),
            );
        }
        row = row.child(forms);
    }

    // 形态
    let mut shapes = div().h_flex().w(px(300.0)).flex_none().items_center().gap_2();
    if non_data {
        let shared_flag = shared.clone();
        let state_flag = state.clone();
        shapes = shapes.child(
            Checkbox::new("add-source-read-non-data")
                .small()
                .checked(state.borrow().draft.read_non_data)
                .label(tr("按原文读"))
                .on_click(move |checked, _window, cx| {
                    state_flag.borrow_mut().set_read_non_data(*checked);
                    shared_flag.notify_host(cx);
                }),
        );
    } else {
        for (shape, label, enabled) in shape_options(kind) {
            let picked = group.shape == shape;
            let shared_pick = shared.clone();
            let state_pick = state.clone();
            shapes = shapes.child(
                Radio::new(SharedString::from(format!(
                    "add-source-shape-{}-{}",
                    kind.key(),
                    shape.key()
                )))
                .small()
                .checked(picked)
                .disabled(!enabled)
                .label(tr(label))
                .on_click(move |_checked, _window, cx| {
                    if !enabled {
                        return;
                    }
                    state_pick.borrow_mut().set_group_shape(kind, shape);
                    shared_pick.notify_host(cx);
                }),
            );
        }
        // excel 组没扩展就置灰形态，旁边留一个装的口子（原型第 2B 节）。
        // 装完不自动改形态：清单要等下一次扫描才刷新，提示用户点「重新扫描」。
        if kind == GroupKind::Excel && !excel_ready {
            let shared_enable = shared.clone();
            shapes = shapes.child(
                Button::new("add-source-enable-excel")
                    .ghost()
                    .small()
                    .label(tr("启用 excel 扩展"))
                    .on_click(move |_, _window, cx| {
                        enable_excel_extension(shared_enable.clone(), cx);
                    }),
            );
        }
        // 自定义编排不是"选中"而是"开门"：点它直接开二级弹窗（已成编排时是"编辑"）
        // 原型第 2B 节：只有 csv 这一组给「自定义编排…」（parquet 只有两档）。
        if kind == GroupKind::Csv {
            let arranged = group.shape == Shape::Units;
            let shared_open = shared.clone();
            let state_open = state.clone();
            shapes = shapes.child(
                Button::new(SharedString::from(format!(
                    "add-source-compose-{}",
                    kind.key()
                )))
                .ghost()
                .small()
                .label(tr(if arranged { "编辑编排…" } else { "自定义编排…" }))
                .on_click(move |_, window, cx| {
                    if state_open.borrow_mut().begin_compose(kind) {
                        shared_open.notify_host(cx);
                        open_compose_dialog(shared_open.clone(), state_open.clone(), window, cx);
                    }
                }),
            );
            if arranged {
                shapes = shapes.child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(SharedString::from(format!(
                            "{} 单元 · 其他 {}",
                            group.units_with_files().count(),
                            group.pool().len()
                        ))),
                );
            }
        }
    }
    row = row.child(shapes);

    // 结果
    let produced = group.object_count();
    let form_short = match group.form {
        DataForm::View => "视图",
        DataForm::Materialized => "物化",
    };
    row = row.child(
        div()
            .w(px(96.0))
            .flex_none()
            .text_color(theme.colors.muted_foreground)
            .child(SharedString::from(if produced == 0 {
                "—".to_string()
            } else {
                format!("{produced} 张 · {form_short}")
            })),
    );
    row
}

/// 组形态候选：`(形态, 文案, 可选)`。`自定义编排` 不在这个表里——它开二级弹窗。
fn shape_options(kind: GroupKind) -> Vec<(Shape, &'static str, bool)> {
    match kind {
        GroupKind::Csv | GroupKind::Parquet => vec![
            (Shape::Union, "合并成一表", true),
            (Shape::PerFile, "每文件一表", true),
        ],
        // 原型：json 只有「一表」，不给选（多个 json 按 union_by_name 并成一张）。
        GroupKind::Json => vec![(Shape::Union, "一表", true)],
        GroupKind::Excel | GroupKind::NonData => vec![(Shape::PerFile, "每文件一表", true)],
        GroupKind::Text => vec![
            (Shape::Lines, "按行展开", true),
            (Shape::Whole, "整文件一行", true),
        ],
    }
}

/// 估算：`合计 N 个文件 · 预计 M 张 · 物化 K 张 · 非数据 X 个不读`。
fn estimate_line(wizard: &Wizard, report: &ScanReport, theme: &Theme) -> impl IntoElement {
    div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .text_xs()
        .text_color(theme.colors.muted_foreground)
        .child(SharedString::from(format!(
            "合计 {} 个文件",
            report.file_count()
        )))
        .child("·")
        .child(SharedString::from(format!(
            "预计 {} 张",
            wizard.planned_objects()
        )))
        .child("·")
        .child(SharedString::from(format!(
            "物化 {} 张",
            wizard.materialized_objects()
        )))
        .child("·")
        .child(SharedString::from(format!(
            "非数据 {} 个不读",
            wizard.unread_non_data()
        )))
}

fn issue_line(issue: &Issue, theme: &Theme) -> impl IntoElement {
    let color = match issue.level {
        IssueLevel::Error => theme.colors.danger,
        IssueLevel::Warn => theme.colors.warning,
        IssueLevel::Info => theme.colors.muted_foreground,
    };
    div()
        .text_xs()
        .text_color(color)
        .child(SharedString::from(issue.message.clone()))
}

fn root_row(
    index: usize,
    root: &str,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    let shared_remove = shared.clone();
    let state_remove = state.clone();
    let path = root.to_string();
    div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(theme.colors.border)
        .child(
            // 完整路径不截断：换行也比看不见后半段强（目录名往往在末尾才有信息）
            div()
                .flex_1()
                .text_xs()
                .child(SharedString::from(path.clone())),
        )
        .child(
            Button::new(SharedString::from(format!("add-source-root-{index}")))
                .ghost()
                .small()
                .icon(gpui_kit::assets::IconName::X)
                .on_click(move |_, _window, cx| {
                    state_remove.borrow_mut().remove_root(index);
                    shared_remove.notify_host(cx);
                }),
        )
}

fn section_title(theme: &Theme, title: &'static str, hint: &'static str) -> impl IntoElement {
    div()
        .h_flex()
        .w_full()
        .items_baseline()
        .gap_2()
        .child(div().text_sm().child(tr(title)))
        .child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr(hint)),
        )
}

fn field_label(theme: &Theme, label: &'static str) -> impl IntoElement {
    div()
        .text_xs()
        .text_color(theme.colors.muted_foreground)
        .child(tr(label))
}

fn cell(text: &str, width: f32) -> impl IntoElement {
    div()
        .w(px(width))
        .flex_none()
        .truncate()
        .child(SharedString::from(text.to_string()))
}

/// 数据库源第 2 步：连接（带能力闸）→ catalog 别名 → schema 白名单。
///
/// 能力闸问两件事，分开说：**本机/扩展有没有**（`federable_ability_of`）与
/// **本项目启不启用**（`project_gate_by_extension`，写在项目的 `extensions.policy`）。
/// 没扩展的连接只能"查"（走原生驱动），不能挂成 catalog。
fn db_step(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    alias_input: Entity<InputState>,
    schemas_input: Entity<InputState>,
) -> impl IntoElement {
    let mut column = div().v_flex().w_full().gap_3();
    column = column.child(section_title(
        theme,
        "连接",
        "一条连接挂成一个 catalog；数据留在源库，查询下推，不复制",
    ));

    let project_root = shared::duckdb_root::current_project();
    let connections = shared.connections.borrow().clone();
    if connections.is_empty() {
        column = column.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("还没有连接：先在左侧连接对话框里建一条（或连一次让它被记住）。")),
        );
    }

    let mut list = div().v_flex().w_full().gap_1();
    for item in &connections {
        let ability = engine::duckdb::accel::AccelKind::federable_ability_of(&item.driver);
        let gate = ability.as_ref().map(|(extension, label)| {
            engine::duckdb::extensions::project_gate_by_extension(
                project_root.as_deref(),
                extension,
                label,
            )
            .is_ok()
        });
        let selectable = ability.is_some();
        let picked = wizard.db().is_some_and(|db| db.conn_id == item.id);

        let status = match (ability.as_ref(), gate) {
            (None, _) => ("只能查 · 不能挂（这类源没有对应的 DuckDB 扩展）", theme.colors.muted_foreground),
            (Some((_, _)), Some(true)) => ("可挂 · 本项目已启用", theme.colors.success),
            (Some((_, _)), Some(false)) | (Some(_), None) => (
                "可挂，但本项目未启用该能力：挂载时会拦一下，可一键启用",
                theme.colors.warning,
            ),
        };
        let endpoint = {
            let host = item.host.clone().unwrap_or_default();
            let port = item.port.map(|port| format!(":{port}")).unwrap_or_default();
            let database = item.database.clone().unwrap_or_default();
            match (host.is_empty(), database.is_empty()) {
                (true, true) => String::new(),
                (true, false) => database,
                (false, true) => format!("{host}{port}"),
                (false, false) => format!("{host}{port}/{database}"),
            }
        };

        let shared_pick = shared.clone();
        let state_pick = state.clone();
        let alias_pick = alias_input.clone();
        let schemas_pick = schemas_input.clone();
        let conn_id = item.id.clone();
        let conn_label = format!("{} · {}", item.name, item.driver);
        let driver = item.driver.clone();
        let endpoint_pick = endpoint.clone();
        let default_alias = {
            let slug = engine::duckdb::file_source::slug(&item.name);
            if slug.is_empty() { "src_db".to_string() } else { slug }
        };
        let mut row = div()
            .v_flex()
            .w_full()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(if picked {
                theme.colors.primary
            } else {
                theme.colors.border
            })
            .bg(if picked {
                theme.colors.list_active
            } else {
                theme.colors.background
            })
            .child(
                Radio::new(SharedString::from(format!("add-source-db-{conn_id}")))
                    .checked(picked)
                    .disabled(!selectable)
                    .label(SharedString::from(conn_label.clone()))
                    .on_click(move |_checked, window, cx| {
                        let changed = state_pick.borrow_mut().pick_db(
                            &conn_id,
                            conn_label.clone(),
                            driver.clone(),
                            endpoint_pick.clone(),
                            default_alias.clone(),
                        );
                        if changed {
                            alias_pick.update(cx, |input, cx| {
                                input.set_value(default_alias.clone(), window, cx);
                            });
                            schemas_pick.update(cx, |input, cx| {
                                input.set_value("", window, cx);
                            });
                        }
                        shared_pick.notify_host(cx);
                    }),
            );
        let mut meta = div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .pl(rems(1.5))
            .text_xs()
            .child(
                div()
                    .text_color(theme.colors.muted_foreground)
                    .child(SharedString::from(endpoint)),
            )
            .child(
                div()
                    .text_color(if item.connected {
                        theme.colors.success
                    } else {
                        theme.colors.muted_foreground
                    })
                    .child(tr(if item.connected { "已连接" } else { "未连接（挂载时用已保存凭据）" })),
            )
            .child(
                div()
                    .text_color(status.1)
                    .child(tr(status.0)),
            );
        meta = meta.child(div().flex_1());
        row = row.child(meta);
        list = list.child(row);
    }
    column = column.child(list);

    column = column.child(section_title(
        theme,
        "挂成什么",
        "别名是 SQL 里写的 catalog 名；白名单只管面板显示",
    ));
    column = column.child(
        div()
            .h_flex()
            .w_full()
            .items_end()
            .gap_3()
            .child(
                div()
                    .v_flex()
                    .w(px(220.0))
                    .gap_1()
                    .child(field_label(theme, "catalog 别名"))
                    .child(Input::new(&alias_input)),
            )
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .gap_1()
                    .child(field_label(theme, "schema 白名单"))
                    .child(Input::new(&schemas_input)),
            ),
    );
    column = column.child(
        div()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child(tr("白名单只影响面板可见性：DuckDB 的 ATTACH 按整库挂载，不能按 schema 裁剪；留空 = 全看。")),
    );

    // 凭据勾选（用户口径 2026-12）：口令不在 DuckDB 里寄存，而是加密进**本项目的**登记行。
    // 风险从 DuckDB 转到我们自己身上，换来「重开项目即用」——连接记录里没保存口令时也能挂。
    let remember = wizard.remember_secret;
    let shared_toggle = shared.clone();
    let state_toggle = state.clone();
    column = column.child(
        div()
            .v_flex()
            .w_full()
            .gap_1()
            .child(
                Checkbox::new("add-source-remember-secret")
                    .small()
                    .checked(remember)
                    .label(tr("记住凭据（用项目库的加密存储，重开项目不用再连一次）"))
                    .on_click(move |checked, _window, cx| {
                        state_toggle.borrow_mut().remember_secret = *checked;
                        shared_toggle.notify_host(cx);
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("勾了就把这条连接当前可用的地址（含口令）加密写进本项目的源登记；不勾 = 只靠连接记录，重开时缺口令就会提示重新填写。")),
            ),
    );
    column
}

/// 第 3 步：SQL 映射（文件源可改；库源只读预览）+ 校验结论。
///
/// 编辑器是每帧现读的：打字不写状态，只有「下一步 / 执行」才把这段收进 `Wizard.sql`
/// （见 `Wizard::can_advance_with_sql` 的注释）。
fn check_step(
    wizard: &Wizard,
    theme: &Theme,
    editor: &Entity<TextareaState>,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    cx: &App,
) -> impl IntoElement {
    let sql = editor.read(cx).value().to_string();
    let db_mode = wizard.kind == Some(SourceKind::Database);
    let issues = if db_mode {
        Vec::new()
    } else {
        engine::duckdb::file_source::check(&sql, &wizard.draft.schema)
    };
    let errors = issues
        .iter()
        .filter(|issue| issue.level == IssueLevel::Error)
        .count();

    let mut column = div().v_flex().w_full().gap_3();
    column = column.child(section_title(
        theme,
        "SQL 映射",
        if db_mode {
            "库源按连接挂载：这段只读，改了不生效"
        } else {
            "语句由上面的配置生成；手改之后执行的就是你改的这段"
        },
    ));

    let summary = if db_mode {
        wizard
            .db()
            .map(|db| format!("catalog `{}` · {}", db.alias, db.conn_label))
            .unwrap_or_default()
    } else {
        format!(
            "{} 张对象 · {} 个文件 · schema `{}`",
            wizard.planned_objects(),
            wizard
                .draft
                .effective_groups()
                .map(|group| group.files.len())
                .sum::<usize>(),
            wizard.draft.schema
        )
    };
    let mut toolbar = div().h_flex().w_full().items_center().gap_2().child(
        div()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child(SharedString::from(summary)),
    );
    toolbar = toolbar.child(div().flex_1());
    if errors > 0 {
        toolbar = toolbar.child(
            div()
                .text_xs()
                .text_color(theme.colors.danger)
                .child(SharedString::from(format!("{errors} 处错误，先改掉再走"))),
        );
    }
    if !db_mode {
        let shared_regen = shared.clone();
        let state_regen = state.clone();
        let editor_regen = editor.clone();
        toolbar = toolbar.child(
            Button::new("add-source-regen")
                .secondary()
                .small()
                .label(tr("从配置重新生成"))
                .disabled(!wizard.sql_edited)
                .on_click(move |_, window, cx| {
                    let sql = {
                        let mut wizard = state_regen.borrow_mut();
                        wizard.regenerate_sql();
                        wizard.sql_text().to_string()
                    };
                    editor_regen.update(cx, |editor, cx| editor.set_value(sql, window, cx));
                    shared_regen.notify_host(cx);
                }),
        );
    }
    column = column.child(toolbar);

    let mut area = Textarea::new(editor).h(rems(14.0));
    if db_mode {
        area = area.readonly(true);
    }
    column = column.child(area);

    let mut list = div().v_flex().w_full().gap_1();
    for issue in &issues {
        list = list.child(issue_line(issue, theme));
    }
    column = column.child(list);
    column
}

/// 第 4 步：执行（文件源走后台装、库源走挂载）+ 按库里的真实对象给结果。
fn run_step(
    wizard: &Wizard,
    theme: &Theme,
    editor: &Entity<TextareaState>,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    let db_mode = wizard.kind == Some(SourceKind::Database);
    let mut column = div().v_flex().w_full().gap_3();
    column = column.child(section_title(
        theme,
        "执行",
        if db_mode {
            "把这条连接挂成 catalog；数据留在源库，查询下推"
        } else {
            "在项目分析库里整建这个 schema；任一条失败整源回滚"
        },
    ));

    let plan_line = if db_mode {
        wizard
            .db()
            .map(|db| {
                format!(
                    "挂载 {} → catalog `{}`；面板只看 {}",
                    db.conn_label,
                    db.alias,
                    if db.schema_list().is_empty() {
                        "全部 schema".to_string()
                    } else {
                        db.schema_list().join(" / ")
                    }
                )
            })
            .unwrap_or_default()
    } else {
        format!(
            "建 `{}`：{} 张对象（其中物化快照 {} 张）",
            wizard.draft.schema,
            wizard.planned_objects(),
            wizard.materialized_objects()
        )
    };
    column = column.child(div().text_sm().child(SharedString::from(plan_line)));

    if wizard.running {
        column = column.child(
            div()
                .text_sm()
                .text_color(theme.colors.info)
                .child(tr("正在执行…（物化档的大文件会久一点）")),
        );
    }
    if let Some(run) = wizard.run.clone() {
        let color = if run.ok {
            theme.colors.success
        } else {
            theme.colors.danger
        };
        column = column.child(
            div()
                .text_sm()
                .text_color(color)
                .child(SharedString::from(run.note.clone())),
        );
        if !run.objects.is_empty() {
            let mut objects = div()
                .v_flex()
                .w_full()
                .gap_1()
                .max_h(px(180.0))
                .overflow_y_scrollbar();
            for object in &run.objects {
                objects = objects.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .child(
                            div()
                                .text_color(theme.colors.muted_foreground)
                                .child(tr(if object.is_view() { "视图" } else { "表" })),
                        )
                        .child(div().child(SharedString::from(format!(
                            "{}.{}",
                            object.schema, object.name
                        )))),
                );
            }
            column = column.child(objects);
        }
    } else if !wizard.running {
        column = column.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("执行完按库里真实存在的对象收口；数据对象面板会立刻刷出这一行。")),
        );
    }

    let mut buttons = div().h_flex().gap_2();
    if wizard.run.as_ref().map_or(true, |run| !run.ok) {
        let shared_run = shared.clone();
        let state_run = state.clone();
        let editor_run = editor.clone();
        buttons = buttons.child(
            Button::new("add-source-run")
                .primary()
                .label(tr(if wizard.run.is_some() { "重试" } else { "执行" }))
                .disabled(!wizard.can_run())
                .on_click(move |_, window, cx| {
                    run_now(&shared_run, &state_run, &editor_run, window, cx);
                }),
        );
    } else {
        let shared_again = shared.clone();
        let state_again = state.clone();
        buttons = buttons.child(
            Button::new("add-source-again")
                .secondary()
                .label(tr("再建一个"))
                .on_click(move |_, _window, cx| {
                    state_again.borrow_mut().restart();
                    shared_again.notify_host(cx);
                }),
        );
    }
    column = column.child(buttons);
    column
}

/// 点「执行」：文件源把编辑器这段 SQL 交给后台通道（先装库、后登记）；
/// 库源把连接按用户起的 catalog 名挂进分析实例。
fn run_now(
    shared: &Shared,
    state: &Rc<RefCell<Wizard>>,
    editor: &Entity<TextareaState>,
    window: &mut Window,
    cx: &mut App,
) {
    if !state.borrow().can_run() {
        return;
    }
    let sql = editor.read(cx).value().to_string();
    let (kind, draft, db, remember_secret) = {
        let mut wizard = state.borrow_mut();
        if wizard.kind == Some(SourceKind::File) {
            // 以编辑器为准：手改过的 SQL 就是这次要执行的
            wizard.set_sql(sql.clone());
        }
        wizard.mark_running();
        (
            wizard.kind,
            wizard.draft.clone(),
            wizard.db().cloned(),
            wizard.remember_secret,
        )
    };
    shared.notify_host(cx);

    match (kind, db) {
        (Some(SourceKind::Database), Some(db)) => {
            match crate::components::data_objects_load::mount_network_source_as(
                shared,
                &db.conn_id,
                Some(&db.alias),
                cx,
                window,
            ) {
                Ok(alias) => {
                    // 铁律 #2（v4）：库源**源定义恒持久**——挂上了就一定有登记行，
                    // 「会话级」只指凭据不落盘，不表示这条源只活到退出。
                    // 幂等写；写失败不推翻挂载（挂载已是既成事实，登记下次能补）。
                    if let Err(reason) = crate::components::data_objects_load::ensure_registration(
                        shared,
                        &db.conn_id,
                        &db.conn_label,
                    ) {
                        shared.say_error(format!("已挂载，但登记没写成：{reason}"), cx);
                    }
                    // 凭据勾选：登记行在上一句才保证存在，所以写在这里、且失败不推翻挂载。
                    if let Err(reason) = crate::components::data_objects_load::remember_source_secret(
                        shared,
                        &db.conn_id,
                        remember_secret,
                    ) {
                        shared.say_error(format!("已挂载，但凭据没记住：{reason}"), cx);
                    }
                    shared.mark_data_objects_dirty(cx);
                    shared.say(format!("已挂载 {}（catalog `{alias}`）", db.conn_label), cx);
                    state.borrow_mut().finish_run(
                        true,
                        format!("已挂载 {}（catalog `{alias}`）", db.conn_label),
                        Vec::new(),
                        Some(alias),
                    );
                }
                Err(reason) => {
                    state.borrow_mut().finish_run(false, reason, Vec::new(), None);
                }
            }
            shared.notify_host(cx);
        }
        (Some(SourceKind::File), _) => {
            let Some(project) = shared.project.borrow().clone() else {
                state.borrow_mut().finish_run(
                    false,
                    tr("没有打开项目：文件源只在项目里").to_string(),
                    Vec::new(),
                    None,
                );
                shared.notify_host(cx);
                return;
            };
            let job = crate::services::file_source_jobs::submit_install_sql(
                project.root.clone(),
                draft,
                sql,
                false,
                None,
            );
            watch_run(job, state.clone(), shared.clone(), cx);
        }
        _ => {
            state
                .borrow_mut()
                .finish_run(false, tr("还没选完：回到第 1 步").to_string(), Vec::new(), None);
            shared.notify_host(cx);
        }
    }
}

/// 文件源安装回执的一次性小泵：取到回执 → 后台清点真实对象 → 写回第 4 步。
fn watch_run(job: u64, state: Rc<RefCell<Wizard>>, shared: Shared, cx: &mut App) {
    let executor = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        loop {
            executor.timer(std::time::Duration::from_millis(200)).await;
            let Some((note, ok)) = crate::services::file_source_jobs::take_for(job) else {
                continue;
            };
            // 清单按会话实例的真实枚举（后台做，不在 UI 线程开库）
            let objects = if ok {
                let schema = state.borrow().draft.schema.clone();
                if schema.is_empty() {
                    Vec::new()
                } else {
                    cx.background_executor()
                        .spawn(async move {
                            engine::duckdb::file_source::list_objects(&schema).unwrap_or_default()
                        })
                        .await
                }
            } else {
                Vec::new()
            };
            cx.update(move |cx| {
                let mut wizard = state.borrow_mut();
                if ok {
                    // 新 schema 记进占用名单：紧接着「再建一个」不会再撞名
                    let schema = wizard.draft.schema.clone();
                    if !schema.is_empty() && !wizard.taken_schemas.contains(&schema) {
                        wizard.taken_schemas.push(schema);
                    }
                }
                wizard.finish_run(ok, note.clone(), objects, None);
                drop(wizard);
                if ok {
                    shared.invalidate_nav_cache();
                    shared.mark_data_objects_dirty(cx);
                    shared.say(note, cx);
                } else {
                    shared.say_error(note, cx);
                }
                shared.notify_host(cx);
            });
            return;
        }
    })
    .detach();
}

/// 第 3 / 4 步的占位（这两步随后续刀接入）。
fn placeholder_step(step: Step, theme: &Theme) -> impl IntoElement {
    div()
        .v_flex()
        .w_full()
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(theme.colors.border)
        .child(
            div()
                .text_sm()
                .child(SharedString::from(format!(
                    "第 {} 步 · {}",
                    step.index(),
                    tr(step.title())
                ))),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("这一步的正文还没接入（下一步实现里落地）：现在可以返回上一步改配置。")),
        )
}

/// 项目里已经占用的 `src_*` schema（派生名字时避让）。没有项目 / 读不到 → 空表。
fn taken_schemas(shared: &Shared) -> Vec<String> {
    shared
        .project
        .borrow()
        .as_ref()
        .map(|project| {
            engine::persistence::analysis_file_sources::list_in_project(&project.root)
                .unwrap_or_default()
                .into_iter()
                .map(|row| row.schema_name)
                .collect()
        })
        .unwrap_or_default()
}

/// 源名输入框的当前值（去空白）。
fn name_of(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().trim().to_string()
}

/// 前进一步，并在这之前把输入框里的值收进状态（「下一步」与「自定义 SQL」共用）。
///
/// 编辑器是每帧现读的：只有真要点走时才把这段 SQL 收进 `Wizard.sql`。
fn advance_wizard(
    state: &Rc<RefCell<Wizard>>,
    shared: &Shared,
    name_input: &Entity<InputState>,
    alias_input: &Entity<InputState>,
    schemas_input: &Entity<InputState>,
    editor: &Entity<TextareaState>,
    window: &mut Window,
    cx: &mut App,
) {
    let name = name_of(name_input, cx);
    let alias = name_of(alias_input, cx);
    let schemas = name_of(schemas_input, cx);
    let sql = editor.read(cx).value().to_string();
    let moved = {
        let mut wizard = state.borrow_mut();
        wizard.set_db_schemas(&schemas);
        // 预检步：把编辑器里这段收进状态，执行时用的就是它
        if wizard.step == Step::Scan {
            wizard.set_sql(sql);
        }
        wizard.advance(&name, &alias)
    };
    if !moved {
        return;
    }
    // 进预检步时把 SQL 灌进编辑器（刚才那一步还没生成过）
    let seeded = {
        let wizard = state.borrow();
        (wizard.step == Step::Scan).then(|| wizard.sql_text().to_string())
    };
    if let Some(sql) = seeded {
        editor.update(cx, |editor, cx| editor.set_value(sql, window, cx));
    }
    shared.notify_host(cx);
}

/// 装 excel 扩展（后台线程：`INSTALL` 写扩展目录，不能占渲染线程）。
///
/// 只负责"装上"：形态仍置灰，等用户点「重新扫描」——清单刷新后 `excel_ready`
/// 才会变 true（原型第 2B 节那张表也是"装完重扫"才出结果列）。
fn enable_excel_extension(shared: Shared, cx: &mut App) {
    shared.say("正在安装 excel 扩展（首次要联网下载）…", cx);
    let task = cx.background_executor().spawn(async {
        engine::duckdb::extensions::install_to_extensions_dir(
            engine::duckdb::extensions::ExtensionAbility::Excel,
        )
    });
    cx.spawn(async move |cx| {
        let outcome = task.await;
        cx.update(move |cx| match outcome {
            Ok(note) => {
                shared.say(format!("{note}；点「重新扫描」让 excel 组可用"), cx);
                shared.notify_host(cx);
            }
            Err(reason) => {
                shared.say_error(
                    crate::services::source_errors::explain("装 excel 扩展失败", &reason),
                    cx,
                );
                shared.notify_host(cx);
            }
        });
    })
    .detach();
}

/// 起一次后台扫描：先把草稿收口（名字 + schema + 根），再交给后台线程。
///
/// 名字空 / 没选来源时不扫，并把旧结果清掉——否则"下一步"会拿上一次的结论放行。
fn start_scan(state: Rc<RefCell<Wizard>>, shared: Shared, name: String, cx: &mut App) {
    let prepared = state.borrow_mut().scan_request(&name);
    let Some(draft) = prepared else {
        state.borrow_mut().fail_scan();
        shared.notify_host(cx);
        return;
    };
    state.borrow_mut().mark_scanning();
    shared.notify_host(cx);

    let task = cx
        .background_executor()
        .spawn(async move { engine::duckdb::file_source::scan(&draft) });
    cx.spawn(async move |cx| {
        let report = task.await;
        cx.update(move |cx| {
            state.borrow_mut().apply_scan(report);
            shared.notify_host(cx);
        });
    })
    .detach();
}

// ---------------- 自定义编排（二级弹窗） ----------------
//
// 数据全在 `GroupDraft.units` / `pool_mode`；本弹窗只决定"看到哪一页"。
// 单元名是输入框：值在动作发生时统一回收（切页 / 移文件 / 删单元 / 合成 / 完成），
// 不做逐键回写——输入框实体是每帧复用的，程序化 set_value 不会引发重绘抖动。

/// 每个单元一个名字输入框（按单元下标缓存；结构变化时清空重建）。
type UnitInputs = Rc<RefCell<HashMap<usize, Entity<InputState>>>>;

/// 打开「自定义编排」（入口：第 2 步组形态那一列的「自定义编排…」/「编辑编排…」）。
pub fn open_compose_dialog(
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    window: &mut Window,
    cx: &mut App,
) {
    let unit_inputs: UnitInputs = Rc::new(RefCell::new(HashMap::new()));
    let new_name_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("如 sales_q2")));

    window.open_dialog(cx, move |dialog, window, cx| {
        // 先备当前单元页的输入框（建实体要 `&mut App`），再取主题（`theme()` 借用 cx）
        let current_unit = {
            let wizard = state.borrow();
            wizard.compose().and_then(|compose| match compose.tab {
                ComposeTab::Unit(index) => wizard
                    .compose_group()
                    .and_then(|group| group.units.get(index))
                    .map(|unit| (index, unit.name.clone())),
                ComposeTab::Pool => None,
            })
        };
        let unit_input = current_unit.map(|(index, name)| {
            unit_input(&unit_inputs, index, &name, window, cx)
        });

        let theme = cx.theme();
        let wizard = state.borrow();
        let (Some(compose), Some(group)) = (wizard.compose(), wizard.compose_group()) else {
            return dialog.title(tr("自定义编排")).child(div());
        };

        let mut body = div().v_flex().w_full().gap_3();
        body = body.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(format!(
                    "{} · {} 个文件",
                    group.kind.label(),
                    group.files.len()
                ))),
        );
        body = body.child(compose_tab_bar(
            group,
            compose,
            theme,
            shared.clone(),
            state.clone(),
            unit_inputs.clone(),
        ));
        body = body.child(match (compose.tab, unit_input) {
            (ComposeTab::Unit(index), Some(input)) => compose_unit_page(
                group,
                index,
                theme,
                shared.clone(),
                state.clone(),
                unit_inputs.clone(),
                input,
            )
            .into_any_element(),
            _ => compose_pool_page(
                group,
                compose,
                theme,
                shared.clone(),
                state.clone(),
                new_name_input.clone(),
            )
            .into_any_element(),
        });
        body = body.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(compose_summary(group))),
        );

        let shared_cancel = shared.clone();
        let state_cancel = state.clone();
        let footer = DialogFooter::new()
            .child(
                Button::new("compose-cancel")
                    .secondary()
                    .label(tr("取消"))
                    .on_click(move |_, window, cx| {
                        state_cancel.borrow_mut().compose_cancel();
                        shared_cancel.notify_host(cx);
                        window.close_dialog(cx);
                    }),
            )
            .child({
                let shared_ok = shared.clone();
                let state_ok = state.clone();
                let inputs_ok = unit_inputs.clone();
                Button::new("compose-done")
                    .primary()
                    .label(tr("完成"))
                    .on_click(move |_, window, cx| {
                        commit_unit_names(&state_ok, &inputs_ok, cx);
                        state_ok.borrow_mut().compose_finish();
                        shared_ok.notify_host(cx);
                        window.close_dialog(cx);
                    })
            });

        dialog
            .title(tr("自定义编排"))
            .w(px(760.0))
            .child(body)
            .footer(footer)
            .on_cancel({
                let shared_esc = shared.clone();
                let state_esc = state.clone();
                move |_, _window, cx| {
                    state_esc.borrow_mut().compose_cancel();
                    shared_esc.notify_host(cx);
                    true
                }
            })
    });
}

/// 页签条：每个单元一个（名字 + 文件数），最后一个「其他」（池大小）。
fn compose_tab_bar(
    group: &GroupDraft,
    compose: &Compose,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    inputs: UnitInputs,
) -> impl IntoElement {
    let mut row = div().h_flex().w_full().items_center().gap_2().flex_wrap();
    for (index, unit) in group.units.iter().enumerate() {
        if unit.files.is_empty() {
            continue;
        }
        let picked = compose.tab == ComposeTab::Unit(index);
        let shared_click = shared.clone();
        let state_click = state.clone();
        let inputs_click = inputs.clone();
        let button = Button::new(SharedString::from(format!("compose-tab-{index}"))).small();
        let button = if picked { button.secondary() } else { button.ghost() };
        row = row.child(
            button
                .label(SharedString::from(format!(
                    "{} · {}",
                    unit.name,
                    unit.files.len()
                )))
                .on_click(move |_, _window, cx| {
                    commit_unit_names(&state_click, &inputs_click, cx);
                    state_click.borrow_mut().compose_set_tab(ComposeTab::Unit(index));
                    shared_click.notify_host(cx);
                }),
        );
    }
    let pool_picked = compose.tab == ComposeTab::Pool;
    let pool_button = Button::new("compose-tab-pool").small();
    let pool_button = if pool_picked {
        pool_button.secondary()
    } else {
        pool_button.ghost()
    };
    row = row.child(
        pool_button
            .label(SharedString::from(format!("其他 · {}", group.pool().len())))
            .on_click({
                let shared_click = shared.clone();
                let state_click = state.clone();
                let inputs_click = inputs.clone();
                move |_, _window, cx| {
                    commit_unit_names(&state_click, &inputs_click, cx);
                    state_click.borrow_mut().compose_set_tab(ComposeTab::Pool);
                    shared_click.notify_host(cx);
                }
            }),
    );
    row = row.child(
        div()
            .flex_1()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child(tr("一个单元 = 一张表；没编进来的文件进「其他」")),
    );
    row
}

/// 单元页：表名 + 文件清单（每个 `×` 把文件放回「其他」）+ 删除单元。
fn compose_unit_page(
    group: &GroupDraft,
    index: usize,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    inputs: UnitInputs,
    name_input: Entity<InputState>,
) -> impl IntoElement {
    let Some(unit) = group.units.get(index) else {
        return div().v_flex().w_full();
    };
    let mut column = div().v_flex().w_full().gap_2();

    column = column.child(
        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .child(field_label(theme, "表名"))
            .child(div().w(px(180.0)).child(Input::new(&name_input)))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(SharedString::from(format!(
                        "{} 个文件 → 1 张表",
                        unit.files.len()
                    ))),
            )
            .child(div().flex_1())
            .child(
                Button::new("compose-unit-delete")
                    .danger()
                    .small()
                    .label(tr("删除单元"))
                    .on_click({
                        let shared_del = shared.clone();
                        let state_del = state.clone();
                        let inputs_del = inputs.clone();
                        move |_, _window, cx| {
                            commit_unit_names(&state_del, &inputs_del, cx);
                            state_del.borrow_mut().compose_delete_unit(index);
                            // 下标会顺移：输入框整批重建，免得把名字串到别的单元上
                            inputs_del.borrow_mut().clear();
                            shared_del.notify_host(cx);
                        }
                    }),
            ),
    );

    let mut files = div().v_flex().w_full().gap_1();
    for path in &unit.files {
        let shared_move = shared.clone();
        let state_move = state.clone();
        let inputs_move = inputs.clone();
        let moved = path.clone();
        files = files.child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(theme.colors.border)
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .child(SharedString::from(moved.clone())),
                )
                .child(
                    Button::new(SharedString::from(format!("compose-move-out-{moved}")))
                        .ghost()
                        .small()
                        .icon(gpui_kit::assets::IconName::X)
                        .on_click(move |_, _window, cx| {
                            commit_unit_names(&state_move, &inputs_move, cx);
                            state_move
                                .borrow_mut()
                                .compose_move_to_pool(index, &moved);
                            shared_move.notify_host(cx);
                        }),
                ),
        );
    }
    column = column.child(files);
    column = column.child(
        div()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child(tr("点 × 把文件移回「其他」；一个单元至少留 1 个文件，全移走等于删掉这个单元。")),
    );
    column
}

/// 「其他」页：每文件一表 / 全部合成一表；勾选若干文件合成新单元。
fn compose_pool_page(
    group: &GroupDraft,
    compose: &Compose,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    new_name_input: Entity<InputState>,
) -> impl IntoElement {
    let pool = group.pool();
    let mut column = div().v_flex().w_full().gap_2();

    let union_label = {
        let preview = engine::duckdb::file_source::pool_union_name(
            group.kind,
            pool.first().map(|file| file.path.as_str()),
            &[],
        );
        format!("全部合成一表 {preview}")
    };
    let mut modes = div().h_flex().w_full().items_center().gap_3();
    for (mode, label) in [
        (PoolMode::PerFile, "每文件一表".to_string()),
        (PoolMode::Union, union_label),
    ] {
        let picked = group.pool_mode == mode;
        let shared_pick = shared.clone();
        let state_pick = state.clone();
        modes = modes.child(
            Radio::new(SharedString::from(format!(
                "compose-pool-mode-{}",
                mode.key()
            )))
            .small()
            .checked(picked)
            .disabled(pool.is_empty())
            .label(SharedString::from(label))
            .on_click(move |_checked, _window, cx| {
                state_pick.borrow_mut().compose_set_pool_mode(mode);
                shared_pick.notify_host(cx);
            }),
        );
    }
    modes = modes.child(
        div()
            .flex_1()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child(SharedString::from(format!("其他 {} 个", pool.len()))),
    );
    column = column.child(modes);

    let shared_add = shared.clone();
    let state_add = state.clone();
    let input_add = new_name_input.clone();
    column = column.child(
        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .child(field_label(theme, "新表名"))
            .child(div().w(px(180.0)).child(Input::new(&new_name_input)))
            .child(
                Button::new("compose-pool-add")
                    .outline()
                    .small()
                    .icon(gpui_kit::assets::IconName::Plus)
                    .label(tr("合成一张"))
                    .disabled(pool.is_empty())
                    .on_click(move |_, window, cx| {
                        let value = input_add.read(cx).value().to_string();
                        let result = {
                            let mut wizard = state_add.borrow_mut();
                            wizard.compose_set_new_name(&value);
                            wizard.compose_add_unit()
                        };
                        match result {
                            Ok(()) => {
                                state_add.borrow_mut().compose_set_note("");
                                input_add.update(cx, |state, cx| {
                                    state.set_value("", window, cx);
                                });
                            }
                            Err(message) => {
                                state_add.borrow_mut().compose_set_note(message);
                            }
                        }
                        shared_add.notify_host(cx);
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("勾选的合成一张，它们从「其他」里拿走")),
            ),
    );

    if !compose.note.is_empty() {
        column = column.child(
            div()
                .text_xs()
                .text_color(theme.colors.danger)
                .child(SharedString::from(compose.note.clone())),
        );
    }

    if pool.is_empty() {
        column = column.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("所有文件都已编排；在单元里点 × 会把文件放回这里")),
        );
        return column;
    }

    let mut list = div()
        .v_flex()
        .w_full()
        .gap_1()
        .max_h(px(240.0))
        .overflow_y_scrollbar();
    for file in &pool {
        let picked = compose.picked.iter().any(|known| known == &file.path);
        let shared_toggle = shared.clone();
        let state_toggle = state.clone();
        let path = file.path.clone();
        let path_click = path.clone();
        list = list.child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(theme.colors.border)
                .child(
                    Checkbox::new(SharedString::from(format!("compose-pick-{path}")))
                        .small()
                        .checked(picked)
                        .label(SharedString::from(root_tail(&path)))
                        .on_click(move |checked, _window, cx| {
                            state_toggle
                                .borrow_mut()
                                .compose_toggle_pick(&path_click, *checked);
                            shared_toggle.notify_host(cx);
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(SharedString::from(path.clone())),
                ),
        );
    }
    column = column.child(list);
    column
}

/// 底部汇总：`N 个文件 → M 张（K 个单元 + 其他 X）`。
fn compose_summary(group: &GroupDraft) -> String {
    let units = group.units_with_files().count();
    let pool = group.pool().len();
    let pool_text = match (pool, group.pool_mode) {
        (0, _) => "0 张".to_string(),
        (count, PoolMode::PerFile) => format!("{count} 张"),
        (_, PoolMode::Union) => "1 张合并".to_string(),
    };
    format!(
        "{} 个文件 → {} 张（{} 个单元 + 其他 {}）",
        group.files.len(),
        group.object_count(),
        units,
        pool_text
    )
}

/// 取/建某个单元的名字输入框（已存在就复用，别每帧新建——那会丢焦点与输入）。
fn unit_input(
    cache: &UnitInputs,
    index: usize,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    if let Some(input) = cache.borrow().get(&index).cloned() {
        return input;
    }
    let input = cx.new(|cx| {
        InputState::new(window, cx).default_value(name.to_string())
    });
    cache.borrow_mut().insert(index, input.clone());
    input
}

/// 把输入框里的单元名统一回收进状态（空名 / 重名由 state 拒绝，界面保持原值）。
fn commit_unit_names(state: &Rc<RefCell<Wizard>>, inputs: &UnitInputs, cx: &App) {
    let names: Vec<(usize, String)> = inputs
        .borrow()
        .iter()
        .map(|(index, input)| (*index, input.read(cx).value().trim().to_string()))
        .collect();
    let mut wizard = state.borrow_mut();
    for (index, name) in names {
        let _ = wizard.compose_rename(index, &name);
    }
}
