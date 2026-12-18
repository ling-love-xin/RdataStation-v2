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
use std::rc::Rc;

use engine::duckdb::file_source::{
    DataForm, GroupDraft, GroupKind, Issue, IssueLevel, ScanReport, Shape,
};
use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Theme;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::Sizable as _;
use gpui_kit::{App, AppContext as _, Entity, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div, px, rems};
use shared::i18n::tr;

use super::state::{SourceKind, Step, Wizard, root_tail};
use crate::panels::Shared;

/// 打开「加源」向导（唯一入口：数据对象面板工具栏）。
pub fn open_add_source(shared: Shared, window: &mut Window, cx: &mut App) {
    let taken = taken_schemas(&shared);
    let state = Rc::new(RefCell::new(Wizard::new(taken)));
    let name_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("源名（可中文）")));

    window.open_dialog(cx, move |dialog, _window, cx| {
        let theme = cx.theme();
        let wizard = state.borrow();
        let name = name_of(&name_input, cx);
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
                &name,
            )),
            // 第 3 步（SQL 映射 + 解析）、执行步与数据库源第 2 步随后续刀接入；
            // 现在只把"走到哪了"说清楚，不假装能配
            (step, _) => body.child(placeholder_step(step, theme)),
        };

        let mut footer = DialogFooter::new();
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
            let can = wizard.can_advance(&name);
            let shared_next = shared.clone();
            let input_next = name_input.clone();
            footer = footer.child(
                Button::new("add-source-next")
                    .primary()
                    .label(tr("下一步"))
                    .disabled(!can)
                    .on_click(move |_, _window, cx| {
                        let name = name_of(&input_next, cx);
                        if state_next.borrow_mut().advance(&name) {
                            shared_next.notify_host(cx);
                        }
                    }),
            );
        }

        dialog
            .title(tr("加源"))
            .w(px(820.0))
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
    column = column.child(
        div()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child(tr("默认排除 .git / node_modules / target（写进源登记，重建沿用）")),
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
            .child(cell("读取方式", 104.0))
            .child(cell("数据形态", 150.0))
            .child(cell("形态", 240.0))
            .child(cell("结果", 96.0)),
    );
    for group in report.groups.iter().filter(|group| !group.files.is_empty()) {
        table = table.child(group_row(group, theme, shared.clone(), state.clone()));
    }
    table
}

fn group_row(
    group: &GroupDraft,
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
    row = row.child(cell(kind.reader(), 104.0));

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
        let mut forms = div().h_flex().w(px(150.0)).flex_none().items_center().gap_2();
        for (form, label) in [
            (DataForm::View, "视图"),
            (DataForm::Materialized, "物化"),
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
    let mut shapes = div().h_flex().w(px(240.0)).flex_none().items_center().gap_2();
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

/// 组形态候选：`(形态, 文案, 可选)`。`自定义编排` 要开二级弹窗（下一刀），先置灰。
fn shape_options(kind: GroupKind) -> Vec<(Shape, &'static str, bool)> {
    match kind {
        GroupKind::Csv => vec![
            (Shape::Union, "合并成一表", true),
            (Shape::PerFile, "每文件一表", true),
            (Shape::Units, "自定义编排…", false),
        ],
        GroupKind::Parquet | GroupKind::Json => vec![
            (Shape::Union, "合并成一表", true),
            (Shape::PerFile, "每文件一表", true),
        ],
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

/// 第 3 / 4 步的占位（这两步与数据库源第 2 步随后续刀接入）。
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
