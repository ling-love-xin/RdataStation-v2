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
    self, DataForm, GroupDraft, GroupKind, Issue, IssueLevel, PoolMode, ScanReport, Shape,
    TRY_LIMIT,
};
use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::component::Theme;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{Sizable as _, Size};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, rems,
};
use shared::i18n::{tr, tr_dyn};

use super::state::{Compose, ComposeTab, SourceKind, Step, Wizard, root_tail};
use crate::panels::Shared;

// 入口已迁到 add_source::window（独立窗口，2026-12-20）：本文件只保留各步的渲染与动作。

/// 面板里的卡片壳：描边 + 圆角 + 一档更暗的底（配置页与映射页共用同一套观感）。
///
/// 写成宏是因为返回的是具体的 `Div` 构建器（还要继续 `.child(...)`），
/// 函数签名的 `impl IntoElement` 链不上 `child`。
macro_rules! panel_card {
    ($theme:expr) => {
        div()
            .v_flex()
            .w_full()
            .rounded_md()
            .border_1()
            .border_color($theme.colors.border)
            .bg($theme.colors.list)
            .overflow_hidden()
    };
}

/// 步骤条：`1 类型 · 2 配置 · 3 预检 · 4 执行`（当前步高亮）。
pub(super) fn step_bar(wizard: &Wizard, theme: &Theme) -> impl IntoElement {
    // 原型 `.steps`：编号圆圈 + 文字 + 一条弹性分隔线；当前步是珊瑚色、已走过的步是绿色
    let mut row = div().h_flex().items_center().w_full().gap_0().mt_2().mb_2();
    let current_index = Step::ALL
        .iter()
        .position(|step| *step == wizard.step)
        .unwrap_or(0);
    for (index, step) in Step::ALL.iter().enumerate() {
        let current = index == current_index;
        let done = index < current_index;
        let (label_color, circle_border, circle_bg, circle_text) = if current {
            (
                theme.colors.primary,
                theme.colors.primary,
                theme.colors.list_active,
                theme.colors.primary,
            )
        } else if done {
            (
                theme.colors.muted_foreground,
                theme.colors.success,
                theme.colors.list_active,
                theme.colors.success,
            )
        } else {
            (
                theme.colors.muted_foreground,
                theme.colors.border,
                theme.colors.background,
                theme.colors.muted_foreground,
            )
        };
        row = row.child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .flex_none()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(18.0))
                        .flex_none()
                        .rounded_full()
                        .border_1()
                        .border_color(circle_border)
                        .bg(circle_bg)
                        .text_size(px(9.5))
                        .font_family(theme.mono_font_family.clone())
                        .text_color(circle_text)
                        .child(SharedString::from(step.index().to_string())),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(label_color)
                        .child(tr(step.title())),
                ),
        );
        if index + 1 < Step::ALL.len() {
            row = row.child(
                div()
                    .flex_1()
                    .min_w(px(14.0))
                    .h(px(1.0))
                    .mx_3()
                    .bg(theme.colors.border),
            );
        }
    }
    row
}

/// 第 1 步：两种源二选一（原型 `.types` 双栏卡：图标 + 标题 + 一段说明 + 脚注）。
///
/// 命中区挂在 `Radio` 的标题上（未选中的圆点本身也是点击目标），整卡只画选中描边与角标。
pub(super) fn kind_step(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    let mut column = div().v_flex().w_full().gap_2();
    column = column.child(section_title(
        theme,
        "这次要加什么",
        "两种产物：catalog / 视图；两种都不够用时，用底部的「自定义 SQL」",
    ));
    let mut cards = div().h_flex().w_full().items_stretch().gap_2();
    for kind in [SourceKind::Database, SourceKind::File] {
        let picked = wizard.kind == Some(kind);
        let radio_id = SharedString::from(format!("add-source-kind-{}", kind.label()));
        let shared_pick = shared.clone();
        let state_pick = state.clone();
        let (icon, body, foot) = match kind {
            SourceKind::Database => (
                gpui_kit::assets::IconName::Database,
                tr("把连接里的一个库挂成 catalog，\"别名\".schema.表 直接可查。"),
                tr(
                    "能不能挂看引擎扩展：pg / mysql_scanner / sqlite / duckdb 可直接挂；oracle 只能查、不能挂。",
                ),
            ),
            SourceKind::File => (
                gpui_kit::assets::IconName::Folder,
                tr("单个文件、一批文件或整个目录，建成视图读原文件，不动数据。"),
                tr("一个源一个 schema，整建整删；目录里混多种类型也能进同一个源。"),
            ),
        };
        cards = cards.child(
            div()
                .v_flex()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(150.0))
                .gap_2()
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
                    div()
                        .h_flex()
                        .w_full()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(icon).small().text_color(if picked {
                            theme.colors.primary
                        } else {
                            theme.colors.muted_foreground
                        }))
                        .child(
                            Radio::new(radio_id)
                                .checked(picked)
                                .label(tr(kind.label()))
                                .on_click(move |_checked, _window, cx| {
                                    state_pick.borrow_mut().pick(kind);
                                    shared_pick.notify_host(cx);
                                }),
                        )
                        .child(div().flex_1())
                        .when(picked, |row| {
                            row.child(
                                Icon::new(gpui_kit::assets::IconName::Check)
                                    .xsmall()
                                    .text_color(theme.colors.primary),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .line_height(rems(1.7))
                        .text_color(theme.colors.muted_foreground)
                        .child(body),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .w_full()
                        .pt_2()
                        .border_t_1()
                        .border_color(theme.colors.border)
                        .text_size(px(10.0))
                        .line_height(rems(1.6))
                        .text_color(theme.colors.muted_foreground)
                        .child(foot),
                ),
        );
    }
    column.child(cards)
}

/// 文件源第 2 步：来源 → 扫描结果 → 每组形态 → 建在哪。
pub(super) fn file_step(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    name_input: Entity<InputState>,
    schemas_input: Entity<InputState>,
    exclude_input: Entity<InputState>,
    name: &str,
) -> impl IntoElement {
    let mut column = div().v_flex().w_full().gap_3();

    // ---------- 来源 ----------
    column = column.child(section_title(theme, "来源", "文件、多个文件，或一个目录"));

    // 动作先建：路径行（原型 `.pathrow`）是「输入样式的行 + 右侧动作 + 递归开关」，
    // 多根时余下的根各自一行（可删）。目录与文件都算根，语义与扫描一致。
    let pick_dir = {
        let shared_pick = shared.clone();
        let state_pick = state.clone();
        let input_pick = name_input.clone();
        Button::new("add-source-pick-dir")
            .ghost()
            .small()
            .icon(gpui_kit::assets::IconName::FolderOpen)
            .label(tr("选目录…"))
            .on_click(move |_, _window, cx| {
                // 目录可多选：挑几个目录一起进同一个源（扫描时按组汇总）
                let picked: Vec<String> = rfd::FileDialog::new()
                    .set_title("选择要读的目录（可多选）")
                    .pick_folders()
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
    let pick_files = {
        let shared_pick = shared.clone();
        let state_pick = state.clone();
        let input_pick = name_input.clone();
        Button::new("add-source-pick-files")
            .ghost()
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
    // 递归开关：用原生 Switch（原型 `.switch`），中号偏小一档
    let recurse = {
        let state_flag = state.clone();
        let shared_flag = shared.clone();
        Switch::new("add-source-recurse")
            .checked(wizard.draft.recurse)
            .with_size(Size::XSmall)
            .label(tr("递归子目录"))
            .on_click(move |on, _window, cx| {
                let next = *on;
                state_flag.borrow_mut().set_recurse(next);
                shared_flag.notify_host(cx);
            })
    };
    let primary = wizard.draft.roots.first().cloned();
    let mut roots = div().v_flex().w_full().gap_1();
    // 原型 `.pathrow`：左边一个「输入样式」的整行（图标 + 等宽路径 + 行内按钮），
    // 右边是独立成块的递归开关。多根时余下的根各自一行（见 `root_row`）。
    roots = roots.child(
        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .child(
                div()
                    .h_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(32.0))
                    .rounded_md()
                    .border_1()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.background)
                    .child(
                        Icon::new(gpui_kit::assets::IconName::FolderOpen)
                            .xsmall()
                            .text_color(theme.colors.muted_foreground),
                    )
                    .child(match &primary {
                        Some(path) => div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .font_family(theme.mono_font_family.clone())
                            .text_size(px(12.0))
                            .child(SharedString::from(path.clone())),
                        None => div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.0))
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("还没选来源：选一个目录，或点「选文件…」挑几个")),
                    })
                    .child(pick_dir)
                    .child(pick_files),
            )
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(32.0))
                    .rounded_md()
                    .border_1()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.background)
                    .child(recurse),
            ),
    );
    for (index, root) in wizard.draft.roots.iter().enumerate().skip(1) {
        roots = roots.child(root_row(index, root, theme, shared.clone(), state.clone()));
    }
    // 排除规则 chips（原型第 2B 节）：点「×」删一条，右边输入框追加。规则写进源登记，
    // 重建沿用；改动后必须重扫——清单是扫描那一刻定下的。
    let mut excludes = div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .mt_1()
        .flex_wrap()
        .text_size(px(10.5));
    for pattern in wizard.draft.excludes.clone() {
        let state_remove = state.clone();
        let shared_remove = shared.clone();
        let input_rescan = name_input.clone();
        let pattern_remove = pattern.clone();
        // 一枚 chip 里同时写「排除」「规则名」「×」（原型 `.chip`），× 是 chip 内的可点文字
        excludes = excludes.child(
            div()
                .h_flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_full()
                .border_1()
                .border_color(theme.colors.border)
                .text_color(theme.colors.muted_foreground)
                .child(tr("排除"))
                .child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .child(SharedString::from(pattern.clone())),
                )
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
    // 「非数据文件默认不读」是状态灯（原型 `.chip.on`），不是开关：真开关在表里的非数据行
    excludes = excludes.child(
        div()
            .px_2()
            .py_1()
            .rounded_full()
            .border_1()
            .border_color(theme.colors.primary)
            .text_color(theme.colors.primary)
            .child(tr("非数据文件默认不读")),
    );
    let add_exclude = {
        let state_add = state.clone();
        let shared_add = shared.clone();
        let input_add = exclude_input.clone();
        let input_rescan = name_input.clone();
        Button::new("add-source-exclude-add")
            .ghost()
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
    let exclude_row = excludes
        .child(div().w(px(180.0)).child(Input::new(&exclude_input).small()))
        .child(add_exclude);
    // 来源整块一张卡（路径行 + 多根行 + 排除规则）：与下面「扫描结果」「建在哪」同级，
    // 页面上就是三张卡从上往下排，不再是一串散落在背景上的行。
    column = column.child(
        panel_card!(theme)
            .gap_2()
            .px_3()
            .py_2()
            .child(roots)
            .child(exclude_row),
    );

    // ---------- 扫描结果 ----------
    column = column.child(scan_section(
        wizard,
        theme,
        shared.clone(),
        state.clone(),
        name,
    ));

    // ---------- 建在哪 ----------
    // 源名 = 面板上那个源节点的显示名；schema = 这个源的对象落点。
    // 两块装进同一张卡（左名字 / 右落点，竖线分隔），各留一行极短注脚——说明不占版面。
    column = column.child(section_title(
        theme,
        "建在哪",
        "一个源一个 schema，整建整删",
    ));
    let schema_pick = {
        let input_pick = schemas_input.clone();
        let shared_pick = shared.clone();
        let state_pick = state.clone();
        let taken = wizard.taken_schemas.clone();
        Button::new("add-source-schema-pick")
            .ghost()
            .small()
            .dropdown_caret(true)
            .label(tr("选已有"))
            .dropdown_menu(move |menu, _, _| {
                let input_new = input_pick.clone();
                let shared_new = shared_pick.clone();
                let state_new = state_pick.clone();
                // 第一项永远是「新建」：清空输入框 = 回到按源名派生
                let mut menu = menu.item(PopupMenuItem::new(tr("新建（按源名）")).on_click(
                    move |_, window, cx| {
                        input_new.update(cx, |input, cx| input.set_value("", window, cx));
                        state_new.borrow_mut().pin_schema("");
                        shared_new.notify_host(cx);
                    },
                ));
                for schema in &taken {
                    let input_use = input_pick.clone();
                    let shared_use = shared_pick.clone();
                    let state_use = state_pick.clone();
                    let value = schema.clone();
                    let label = schema.clone();
                    menu = menu.item(PopupMenuItem::new(SharedString::from(label)).on_click(
                        move |_, window, cx| {
                            let value_in = value.clone();
                            input_use.update(cx, |input, cx| {
                                input.set_value(value_in.clone(), window, cx)
                            });
                            state_use.borrow_mut().pin_schema(&value);
                            shared_use.notify_host(cx);
                        },
                    ));
                }
                menu
            })
    };
    column = column.child(
        div()
            .v_flex()
            .w_full()
            .rounded_md()
            .border_1()
            .border_color(theme.colors.border)
            .bg(theme.colors.list)
            .child(
                div()
                    .h_flex()
                    .w_full()
                    .items_start()
                    .gap_4()
                    .px_3()
                    .py_2()
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap_1()
                            .child(field_label_hint(
                                theme,
                                "源名",
                                "数据面板上这个源节点的显示名（可以中文）",
                            ))
                            .child(Input::new(&name_input))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme.colors.muted_foreground)
                                    .child(tr("面板上的源节点名，可中文")),
                            ),
                    )
                    .child(
                        div()
                            .v_flex()
                            .w(px(380.0))
                            .flex_none()
                            .gap_1()
                            .border_l_1()
                            .border_color(theme.colors.border)
                            .pl_4()
                            .child(field_label_hint(
                                theme,
                                "schema",
                                "这个源的对象落在这个 schema；挑一个已有的 = 追加到那个源（同名表默认跳过）",
                            ))
                            .child(
                                div()
                                    .h_flex()
                                    .w_full()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .child(Input::new(&schemas_input)),
                                    )
                                    .child(schema_pick),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme.colors.muted_foreground)
                                    .child(tr("对象的落点；选已有 = 追加，同名表会替换")),
                            ),
                    ),
            ),
    );

    column
}

/// 扫描块：一张卡（头 = 标题 + 计数 + 重新扫描；身 = 6 组表；脚 = 估算 / 跳过 / 问题）。
fn scan_section(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    name: &str,
) -> impl IntoElement {
    let mut card = panel_card!(theme);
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
        // 标题的组数对齐原型「扫描到 6 组」：类型组恒定 6 个（空组也列），不是"扫到了几组"
        let groups = GroupKind::ALL.len();
        let title = if wizard.scanning {
            tr("扫描中…").to_string()
        } else {
            match wizard.scan.as_ref() {
                Some(report) if report.groups.iter().all(|group| group.files.is_empty()) => {
                    tr("没扫到可读的文件").to_string()
                }
                Some(_) => format!("扫描到 {groups} 组"),
                None => tr("还没扫描").to_string(),
            }
        };
        // 卡片头条：左标题（半粗）+ 右动作；说明不占版面（组/文件的解释在表头「?」上）
        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.colors.border)
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.colors.foreground)
                    .child(SharedString::from(title)),
            )
            .child(div().flex_1())
            .child(rescan)
    };
    card = card.child(header);

    if wizard.scanning {
        // 扫描中只加一条状态行：6 组表**原地留着**（上次结果或 6 个 0），扫完直接刷新
        card = card.child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(theme.colors.border)
                .text_size(px(10.0))
                .child(
                    div()
                        .text_color(theme.colors.primary)
                        .child(tr("正在列出目录并读表头…")),
                )
                .child(
                    div()
                        .w(px(120.0))
                        .h(px(3.0))
                        .rounded_full()
                        .bg(theme.colors.primary),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("跳过 .git / node_modules / target")),
                ),
        );
    }

    // 分组表常显：没扫过就摆 6 个空组，扫到哪几组都按 `GroupKind::ALL` 的顺序全列
    let placeholder;
    let table_report = match wizard.scan.as_ref() {
        Some(report) => report,
        None => {
            placeholder = ScanReport {
                groups: GroupKind::ALL
                    .into_iter()
                    .map(|kind| GroupDraft::new(kind, Vec::new()))
                    .collect(),
                ..Default::default()
            };
            &placeholder
        }
    };
    card = card.child(group_table(
        table_report,
        theme,
        shared.clone(),
        state.clone(),
    ));

    if let Some(report) = wizard.scan.as_ref() {
        // 卡脚：估算与跳过清单收在同一块，和表身之间一条分隔线
        let mut foot = div().v_flex().w_full().gap_1().px_3().py_2();
        foot = foot.child(estimate_line(wizard, report, theme));
        // 「视图 / 物化」的区别不再单独占一行：表头「形态」旁的「?」悬停说明
        if !report.skipped.is_empty() {
            let mut line = format!("跳过 {} 个：", report.skipped.len());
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
            foot = foot.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme.colors.muted_foreground)
                    .child(SharedString::from(line)),
            );
        }
        for issue in &report.issues {
            foot = foot.child(issue_line(issue, theme));
        }
        card = card.child(
            div()
                .w_full()
                .border_t_1()
                .border_color(theme.colors.border)
                .child(foot),
        );
    }
    card
}

/// 分组表：类型组 / 文件 / 读取方式 / 数据形态 / 形态 / 结果。
///
/// 只出表头 + 行（外层卡由 `scan_section` 给）：表头 10px 暗色贴底、行 8px 内边距，
/// 行间一条分隔线，6 组恒显。
fn group_table(
    report: &ScanReport,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    let mut table = div().v_flex().w_full();
    table = table.child(
        div()
            .h_flex()
            .w_full()
            .gap_2()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(theme.colors.border)
            .bg(theme.colors.background)
            .text_size(px(10.0))
            .text_color(theme.colors.muted_foreground)
            .child(cell_flex("类型组"))
            .child(cell("文件", 52.0))
            .child(cell("读取方式", 96.0))
            .child(cell("数据形态", 104.0))
            .child(
                div()
                    .h_flex()
                    .w(px(168.0))
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(tr("形态"))
                    .child(
                        Button::new("add-source-form-hint")
                            .ghost()
                            .xsmall()
                            .label("?")
                            .tooltip(tr(
                                "视图 = 实时：每次查询都读源文件；物化表 = 快照：建源那一刻定格，占空间",
                            )),
                    ),
            )
            .child(cell("结果", 112.0)),
    );
    // 6 个类型组固定显示（没有文件就是 0），仍是 `GroupKind::ALL` 的顺序。
    // 扫描结果里缺哪个组就摆一个空组——"空组写 0"不许退化成"整行消失"。
    for kind in GroupKind::ALL {
        let group = report
            .groups
            .iter()
            .find(|group| group.kind == kind)
            .cloned()
            .unwrap_or_else(|| GroupDraft::new(kind, Vec::new()));
        table = table.child(group_row(
            &group,
            report.excel_ready,
            theme,
            shared.clone(),
            state.clone(),
        ));
        // 自定义编排的组在下面展开一块摘要（原型 `#csvGroups`）：单元清单 + 其他池怎么落地
        if group.shape == Shape::Units && !group.files.is_empty() {
            table = table.child(units_summary(&group, theme, shared.clone(), state.clone()));
        }
    }
    // 行与表头直接交给 `scan_section` 的整卡（表身不再自己描边，避免卡里套卡）
    table
}

/// 编排摘要：单元名（可点「编辑…」开弹窗）+ 其他池的两种落地方式。
fn units_summary(
    group: &GroupDraft,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    let kind = group.kind;
    // 编排结果按「一个单元 = 一张表」逐行列出（Tab1 · 多文件一表 · N 个文件），
    // 空单元不留行；弹窗里怎么分，面板上就怎么显示，不给第二种口径。
    let mut rows = div().v_flex().w_full().gap_1();
    for (index, unit) in group.units_with_files().enumerate() {
        rows = rows.child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .text_size(px(10.5))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .child(SharedString::from(unit.name.clone())),
                )
                .child(
                    div()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("多文件一表")),
                )
                .child(
                    div()
                        .text_color(theme.colors.muted_foreground)
                        .child(SharedString::from(format!("{} 个文件", unit.files.len()))),
                )
                .child(
                    div()
                        .text_color(theme.colors.muted_foreground)
                        .child(SharedString::from(format!("Tab{}", index + 1))),
                ),
        );
    }
    if group.units_with_files().next().is_none() {
        rows = rows.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("还没有单元")),
        );
    }

    let shared_open = shared.clone();
    let state_open = state.clone();
    let edit = Button::new(SharedString::from(format!(
        "add-source-units-edit-{}",
        kind.key()
    )))
    .secondary()
    .small()
    .label(tr("编辑…"))
    .on_click(move |_, window, cx| {
        if state_open.borrow_mut().begin_compose(kind) {
            shared_open.notify_host(cx);
            open_compose_dialog(shared_open.clone(), state_open.clone(), window, cx);
        }
    });

    let mut pool = div().h_flex().w_full().items_center().gap_2().text_xs();
    pool = pool
        .child(SharedString::from(format!(
            "其他 {} 个",
            group.pool().len()
        )))
        .child(div().flex_1());
    for (mode, label) in [
        (PoolMode::PerFile, "每文件一表"),
        (PoolMode::Union, "全部合成一表"),
    ] {
        let shared_pick = shared.clone();
        let state_pick = state.clone();
        pool = pool.child(
            Radio::new(SharedString::from(format!(
                "add-source-pool-{}-{}",
                kind.key(),
                mode.key()
            )))
            .small()
            .checked(group.pool_mode == mode)
            .label(tr(label))
            .on_click(move |_checked, _window, cx| {
                state_pick.borrow_mut().set_pool_mode(kind, mode);
                shared_pick.notify_host(cx);
            }),
        );
    }

    // 原型 `.gsum`：夹在类型组行下面的一条通栏（不是再一张卡片）——
    // 上边一条分隔线、左右与表同缩进，底色比表身暗一档。
    div()
        .v_flex()
        .w_full()
        .gap_2()
        .px_3()
        .py_2()
        .border_t_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.list)
        .child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .text_size(px(10.5))
                .text_color(theme.colors.muted_foreground)
                .child(tr("编排结果"))
                .child(
                    div()
                        .text_size(px(10.0))
                        .child(tr("一个单元 = 一张表；点「编辑…」开弹窗挑文件")),
                )
                .child(div().flex_1())
                .child(edit),
        )
        .child(rows)
        .child(pool)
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
    // 一组一个文件都没有：行照留（6 组固定显示），控件全灰，结果记「—」；
    // 有文件但被用户全排除，也算"这次不读"（控件同样灰，行同样压暗）
    let empty = group.selected_count() == 0;
    let scanned = group.files.len();
    let picked = group.selected_count();
    let mut row = div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(theme.colors.border);

    // 类型组：`[图标] 组名 扩展名`（原型 `.grpname`：三者同一行，扩展名是 10px 小字）
    let name_color = if non_data || empty {
        theme.colors.muted_foreground
    } else {
        theme.colors.foreground
    };
    let name_cell = div()
        .flex_1()
        .min_w(px(150.0))
        .h_flex()
        .items_center()
        .gap_2()
        .child(
            Icon::new(gpui_kit::assets::IconName::File)
                .xsmall()
                .text_color(theme.colors.muted_foreground),
        )
        .child(
            // 原型 `.grpname b`：组名粗体，扩展名跟在后面是 10px 暗色
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(name_color)
                .child(tr(kind.label())),
        )
        .child(
            div()
                .text_size(px(10.0))
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(group_extensions(kind))),
        );
    row = row.child(name_cell);
    // 文件：`已选 / 扫到`（原型 `.fcount`：已选那个数字加粗、扫到数暗一档）——
    // 点开「挑文件」（组只是分类，导入粒度在文件）
    let shared_files = shared.clone();
    let state_files = state.clone();
    let picked_color = if picked == 0 {
        theme.colors.muted_foreground
    } else {
        theme.colors.foreground
    };
    let fcount = div()
        .id(SharedString::from(format!(
            "add-source-files-{}",
            kind.key()
        )))
        .w(px(52.0))
        .flex_none()
        .h_flex()
        .items_center()
        .gap_1()
        .font_family(theme.mono_font_family.clone())
        .text_size(px(10.5))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(picked_color)
                .child(SharedString::from(format!("{picked}"))),
        )
        .child(
            div()
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(format!("/ {scanned}"))),
        )
        // 一个文件都没扫到：这枚计数压暗且不可点（没有可挑的东西）
        .when(scanned == 0, |this| this.opacity(0.55))
        .when(scanned > 0, |this| {
            this.cursor_pointer().on_click(move |_, window, cx| {
                open_pick_files_dialog(shared_files.clone(), state_files.clone(), kind, window, cx);
            })
        });
    row = row.child(fcount);
    row = row.child(cell_mono(kind.reader(), 96.0, theme));

    // 数据形态：一个下拉（原型 `select.sel`），两个候选，当前值写在按钮上。
    // 非数据组恒视图，不给下拉。
    if non_data {
        row = row.child(
            div()
                .w(px(104.0))
                .flex_none()
                .text_size(px(10.0))
                .text_color(theme.colors.muted_foreground)
                .child(tr("视图 · 实时")),
        );
    } else {
        let current = group.form;
        let shared_form = shared.clone();
        let state_form = state.clone();
        let trigger = Button::new(SharedString::from(format!(
            "add-source-form-{}",
            kind.key()
        )))
        .outline()
        .small()
        .dropdown_caret(true)
        .label(SharedString::from(form_label(current)))
        .disabled(empty)
        .dropdown_menu(move |menu, _, _| {
            let mut menu = menu;
            for form in [DataForm::View, DataForm::Materialized] {
                let shared_pick = shared_form.clone();
                let state_pick = state_form.clone();
                menu = menu.item(
                    PopupMenuItem::new(SharedString::from(form_label(form)))
                        .checked(current == form)
                        .on_click(move |_, _, cx| {
                            state_pick.borrow_mut().set_group_form(kind, form);
                            shared_pick.notify_host(cx);
                        }),
                );
            }
            menu
        });
        row = row.child(div().w(px(104.0)).flex_none().child(trigger));
    }

    // 形态：同样是下拉；csv 多一项「自定义编排…」——选它不是切形态，是开门进二级弹窗。
    let mut shapes = div()
        .h_flex()
        .w(px(168.0))
        .flex_none()
        .items_center()
        .gap_2();
    if non_data {
        let shared_flag = shared.clone();
        let state_flag = state.clone();
        shapes = shapes.child(
            Checkbox::new("add-source-read-non-data")
                .small()
                .checked(state.borrow().draft.read_non_data)
                .disabled(empty)
                .label(tr("读取非数据文件"))
                .on_click(move |checked, _window, cx| {
                    state_flag.borrow_mut().set_read_non_data(*checked);
                    shared_flag.notify_host(cx);
                }),
        );
        shapes = shapes.child(
            div()
                .text_size(px(10.0))
                .text_color(theme.colors.muted_foreground)
                .child(tr("默认不读")),
        );
    } else {
        let current = group.shape;
        let options = shape_options(kind);
        // 只有一项且不给选（json 的「一表」）：做成禁用下拉，形态是既定的
        if options.len() == 1 && !options[0].2 {
            shapes = shapes.child(
                Button::new(SharedString::from(format!(
                    "add-source-shape-{}",
                    kind.key()
                )))
                .outline()
                .small()
                .dropdown_caret(true)
                .label(tr(options[0].1))
                .disabled(true),
            );
        } else {
            let shared_shape = shared.clone();
            let state_shape = state.clone();
            let shared_open = shared.clone();
            let state_open = state.clone();
            let trigger = Button::new(SharedString::from(format!(
                "add-source-shape-{}",
                kind.key()
            )))
            .outline()
            .small()
            .dropdown_caret(true)
            .label(tr_dyn(group_shape_label(kind, current)))
            .disabled(empty || (kind == GroupKind::Excel && !excel_ready))
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu;
                for (shape, label, enabled) in options.iter().copied() {
                    let shared_pick = shared_shape.clone();
                    let state_pick = state_shape.clone();
                    menu = menu.item(
                        PopupMenuItem::new(tr(label))
                            .checked(current == shape)
                            .disabled(!enabled)
                            .on_click(move |_, _, cx| {
                                if !enabled {
                                    return;
                                }
                                state_pick.borrow_mut().set_group_shape(kind, shape);
                                shared_pick.notify_host(cx);
                            }),
                    );
                }
                // 「自定义编排…」只给 csv；点了直接开弹窗（原型第 2B 节第三项）
                if kind == GroupKind::Csv {
                    let shared_pick = shared_open.clone();
                    let state_pick = state_open.clone();
                    menu = menu.item(
                        PopupMenuItem::new(tr("自定义编排…"))
                            .checked(current == Shape::Units)
                            .on_click(move |_, window, cx| {
                                if state_pick.borrow_mut().begin_compose(kind) {
                                    shared_pick.notify_host(cx);
                                    open_compose_dialog(
                                        shared_pick.clone(),
                                        state_pick.clone(),
                                        window,
                                        cx,
                                    );
                                }
                            }),
                    );
                }
                menu
            });
            shapes = shapes.child(trigger);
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
                    .text_color(theme.colors.warning)
                    .disabled(empty)
                    .on_click(move |_, _window, cx| {
                        enable_excel_extension(shared_enable.clone(), cx);
                    }),
            );
        }
        // 已成编排时，形态列后挂一句摘要（原型表下 `#csvGroups` 的入口提示）
        if kind == GroupKind::Csv && group.shape == Shape::Units {
            shapes = shapes.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme.colors.muted_foreground)
                    .child(SharedString::from(format!(
                        "{} 单元 · 其他 {}",
                        group.units_with_files().count(),
                        group.pool().len()
                    ))),
            );
        }
    }
    row = row.child(shapes);

    // 结果：原型 `.gt .out`——mono、珊瑚色；空组/非数据未读记「—」「忽略」
    let produced = group.object_count();
    let form_short = match group.form {
        DataForm::View => "视图",
        DataForm::Materialized => "物化",
    };
    let (result_text, result_color) = if non_data && !state.borrow().draft.read_non_data {
        ("忽略".to_string(), theme.colors.muted_foreground)
    } else if produced == 0 {
        ("—".to_string(), theme.colors.muted_foreground)
    } else {
        (
            format!("{produced} 张 · {form_short}"),
            theme.colors.primary,
        )
    };
    row = row.child(
        div()
            .w(px(112.0))
            .flex_none()
            .font_family(theme.mono_font_family.clone())
            .text_size(px(10.5))
            .text_color(result_color)
            .child(SharedString::from(result_text)),
    );
    // 原型 `tr.off`：这一组这次不读（非数据未勾 / 一个文件都没勾）→ 整行压到 .55
    if picked == 0 {
        row = row.opacity(0.55);
    }
    row
}

/// 数据形态的按钮文案由 `form_label` 给（与映射步同一套文字）。
///
/// 形态的按钮文案：把当前形态写成下拉的"已选项"。
fn group_shape_label(kind: GroupKind, shape: Shape) -> &'static str {
    match (kind, shape) {
        (GroupKind::Csv, Shape::Units) => "自定义编排…",
        (GroupKind::Json, Shape::Union) => "一表",
        (GroupKind::Text, Shape::Whole) => "整文件一行",
        (GroupKind::Text, _) => "按行展开",
        (_, Shape::Union) => "合并成一表",
        (_, Shape::PerFile) => "每文件一表",
        (_, Shape::Units) => "自定义编排…",
        (_, Shape::Lines) => "按行展开",
        (_, Shape::Whole) => "整文件一行",
    }
}

/// 各类型组认的扩展名（原型类型组列的小字）。
fn group_extensions(kind: GroupKind) -> &'static str {
    match kind {
        GroupKind::Csv => ".csv .tsv",
        GroupKind::Parquet => ".parquet",
        GroupKind::Excel => ".xlsx",
        GroupKind::Json => ".json",
        GroupKind::Text => ".log .txt",
        GroupKind::NonData => ".md .py .sql",
    }
}

/// 组形态候选：`(形态, 文案, 可选)`。`自定义编排` 不在这个表里——它开二级弹窗。
fn shape_options(kind: GroupKind) -> Vec<(Shape, &'static str, bool)> {
    match kind {
        GroupKind::Csv | GroupKind::Parquet => vec![
            (Shape::Union, "合并成一表", true),
            (Shape::PerFile, "每文件一表", true),
        ],
        // 原型：json 只有「一表」，置灰不给选（多个 json 按 union_by_name 并成一张）。
        GroupKind::Json => vec![(Shape::Union, "一表", false)],
        GroupKind::Excel | GroupKind::NonData => vec![(Shape::PerFile, "每文件一表", true)],
        GroupKind::Text => vec![
            (Shape::Lines, "按行展开", true),
            (Shape::Whole, "整文件一行", true),
        ],
    }
}

/// 估算：`合计 N 个文件 · 已选 K · 预计 M 张 · 物化 P 张 · 不读 X 个`。
///
/// 原型把数字单独标出来（`.mono` + 珊瑚色），一行扫过去先看到 69 / 61 / 53 / 0 / 8。
fn estimate_line(wizard: &Wizard, report: &ScanReport, theme: &Theme) -> impl IntoElement {
    let mono = |text: String| {
        div()
            .font_family(theme.mono_font_family.clone())
            .text_size(px(10.5))
            .child(SharedString::from(text))
    };
    div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .text_size(px(10.5))
        .text_color(theme.colors.muted_foreground)
        .child(tr("合计"))
        .child(mono(report.file_count().to_string()).text_color(theme.colors.foreground))
        .child(tr("个文件 · 已选"))
        .child(mono(wizard.selected_files().to_string()).text_color(theme.colors.foreground))
        .child(tr("· 预计"))
        .child(mono(wizard.planned_objects().to_string()).text_color(theme.colors.primary))
        .child(tr("张 · 物化"))
        .child(mono(wizard.materialized_objects().to_string()).text_color(theme.colors.info))
        .child(tr("张 · 不读"))
        .child(mono(wizard.unselected_files().to_string()).text_color(theme.colors.foreground))
        .child(tr("个"))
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

/// 一段的标题：左侧一条 2px 主色竖标 + 11.5px 半粗标题，右侧 10px 暗色提示。
///
/// 竖标只是"这一段从这儿开始"的视觉锚点（不是控件），让三步的块首有一致的节奏。
fn section_title(theme: &Theme, title: &'static str, hint: &'static str) -> impl IntoElement {
    div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(2.5))
                .h(px(11.0))
                .flex_none()
                .rounded_full()
                .bg(theme.colors.primary),
        )
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.colors.foreground)
                .child(tr(title)),
        )
        .child(div().flex_1())
        .child(
            div()
                .text_size(px(10.0))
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

/// 带「?」的字段名：说明只在悬停时出现，不占版面（说明性文案不上界面的规则）。
fn field_label_hint(theme: &Theme, label: &'static str, hint: &'static str) -> impl IntoElement {
    div()
        .h_flex()
        .items_center()
        .gap_1()
        .text_xs()
        .text_color(theme.colors.muted_foreground)
        .child(tr(label))
        .child(
            Button::new(SharedString::from(format!("hint-{label}")))
                .ghost()
                .xsmall()
                .label("?")
                .tooltip(SharedString::from(hint)),
        )
}

fn cell(text: &str, width: f32) -> impl IntoElement {
    div()
        .w(px(width))
        .flex_none()
        .truncate()
        .child(SharedString::from(text.to_string()))
}

/// 第一列（类型组）吃剩余宽度（原型 `col width:21%`），窄到 150px 就截断。
fn cell_flex(text: &str) -> impl IntoElement {
    div()
        .flex_1()
        .min_w(px(150.0))
        .truncate()
        .child(SharedString::from(text.to_string()))
}

/// 表内数字 / 读取方式（原型 `.gt .mono`）：等宽 10.5px，比正文暗一档。
fn cell_mono(text: &str, width: f32, theme: &Theme) -> impl IntoElement {
    div()
        .w(px(width))
        .flex_none()
        .truncate()
        .font_family(theme.mono_font_family.clone())
        .text_size(px(10.5))
        .text_color(theme.colors.muted_foreground)
        .child(SharedString::from(text.to_string()))
}

/// 数据库源第 2 步：连接（带能力闸）→ catalog 别名 → schema 白名单。
///
/// 能力闸问两件事，分开说：**本机/扩展有没有**（`federable_ability_of`）与
/// **本项目启不启用**（`project_gate_by_extension`，写在项目的 `extensions.policy`）。
/// 没扩展的连接只能"查"（走原生驱动），不能挂成 catalog。
pub(super) fn db_step(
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
        "选连接",
        "一条连接挂一个库，别名就是 SQL 里的 catalog",
    ));

    let project_root = shared::duckdb_root::current_project();
    let connections = shared.connections.borrow().clone();
    if connections.is_empty() {
        column = column.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr(
                    "还没有连接：先在左侧连接对话框里建一条（或连一次让它被记住）。",
                )),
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
            (None, _) => (
                "只能查 · 不能挂（这类源没有对应的 DuckDB 扩展）",
                theme.colors.muted_foreground,
            ),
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
            if slug.is_empty() {
                "src_db".to_string()
            } else {
                slug
            }
        };
        // 右侧结论 pill（原型 `.pill.ok / .pill.warn`）：能不能挂一眼可见
        let pill = match (ability.as_ref(), gate) {
            (None, _) => Tag::warning()
                .small()
                .rounded_full()
                .child(tr("只能查 · 不能挂")),
            (Some(_), Some(true)) => Tag::success().small().rounded_full().child(tr("可直接挂")),
            _ => Tag::warning()
                .small()
                .rounded_full()
                .child(tr("可挂 · 未启用")),
        };
        let top = div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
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
            )
            .child(div().flex_1())
            .child(pill);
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
            .child(top);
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
                    .child(tr(if item.connected {
                        "已连接"
                    } else {
                        "未连接（挂载时用已保存凭据）"
                    })),
            )
            .child(div().text_color(status.1).child(tr(status.0)));
        meta = meta.child(div().flex_1());
        row = row.child(meta);
        list = list.child(row);
    }
    column = column.child(list);

    // 原型 2A 的顺序：先 schema，再 catalog 别名。
    column = column.child(section_title(
        theme,
        "挂哪些 schema",
        "默认整库；只填部分时仍建一个 catalog",
    ));
    column = column.child(Input::new(&schemas_input));
    column = column.child(
        div()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child(tr(
                "这个清单只影响面板可见性：DuckDB 的 ATTACH 按整库挂载，不能按 schema 裁剪。",
            )),
    );

    column = column.child(section_title(theme, "catalog 别名", "唯一 · 可改"));
    column = column.child(
        div()
            .v_flex()
            .w(px(260.0))
            .gap_1()
            .child(Input::new(&alias_input)),
    );
    column = column.child(
        div()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child(tr(
                "SQL 里写 \"别名\".\"schema\".\"表\"。改别名会 DETACH 旧名、以新名重挂，当场生效。",
            )),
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

// 第 3 步：SQL 映射（文件源可改；库源只读预览）+ 校验结论。
//
// 编辑器是每帧现读的：打字不写状态，只有「下一步 / 执行」才把这段收进 `Wizard.sql`
// （见 `Wizard::can_advance_with_sql` 的注释）。
// ---------- 第 3 步：映射（探测 → 列映射 / 读入参数 / SQL 预览） ----------------
//
// 对应原型 `#stepMap`。设计取舍写在这段注释里，面板上只放数据：
//
// 1. 进屏先在后台探测一次（`file_source::probe` → `DESCRIBE <reader(...)>`）：拿列名、
//    内核推出来的类型、合并档的覆盖度（抽样几份文件里有几份带这列）。探测失败（扩展没
//    装、文件读不了）挂在目标行上原地报，不拦「返回」。
// 2. 映射按**类型组**做、不按表：同组多个文件共用一套投影。组内列差异靠覆盖度 + warn
//    提示；真要一张表一套写法，只能到下一步的编辑器手改 SQL。
// 3. 这一屏只负责收用户改的值。拼装与安全边界都在引擎侧（`params_sql` 只放行白名单
//    参数、`is_safe_type` 只放行类型字面量），面板不做字符串层面的判断。
// 4. 类型列是下拉（原型 `select.mtype`）：常用类型 + 探测出来的源类型 + 当前值，
//    另给一项「原样（不 CAST）」。引擎仍收自由字符串（`is_safe_type` 只放行类型字面量），
//    要写 `DECIMAL(18,4)` 这类自定义类型走「在编辑器里改」，面板不铺无限长清单。

/// 映射步的输入框缓存（列改名 / 自由参数）。
pub(super) type MapInputs = Rc<RefCell<HashMap<String, Entity<InputState>>>>;

/// 输入框缓存键：`col:` 目标列名、`par:` 读入参数（类型走下拉，不再用输入框）。
fn map_key_col(kind: GroupKind, src: &str) -> String {
    format!("col:{}:{src}", kind.key())
}

fn map_key_param(kind: GroupKind, key: &str) -> String {
    format!("par:{}:{key}", kind.key())
}

fn cached_input(inputs: &MapInputs, key: &str) -> Option<Entity<InputState>> {
    inputs.borrow().get(key).cloned()
}

/// 把当前目标要用的输入框都备好（缺的才建；建过的保留用户输入）。
///
/// 为什么放在 `body` 之前：`cx.new` 要 `&mut App`，而 `body` 里已经借了 `state`。
pub(super) fn ensure_map_inputs(
    state: &Rc<RefCell<Wizard>>,
    inputs: &MapInputs,
    window: &mut Window,
    cx: &mut App,
) {
    let wanted: Vec<(String, String, Option<&'static str>)> = {
        let wizard = state.borrow();
        let mut wanted = Vec::new();
        for target in wizard.targets() {
            let Some(group) = wizard.group(target.kind) else {
                continue;
            };
            for column in &target.columns {
                let row = group.mapping.iter().find(|map| map.src == column.name);
                let to = row
                    .map(|map| map.to.clone())
                    .unwrap_or_else(|| column.name.clone());
                wanted.push((map_key_col(target.kind, &column.name), to, None));
            }
            for spec in target.kind.param_specs() {
                if spec.is_select() {
                    continue;
                }
                wanted.push((
                    map_key_param(target.kind, spec.key),
                    group.param(spec),
                    // 默认值就是空串时（"不限 / 自动"）输入框里也空着，得让人看得出这是默认而不是没填
                    Some(if spec.default.is_empty() {
                        "空 = 内核默认"
                    } else {
                        spec.default
                    }),
                ));
            }
        }
        wanted
    };
    for (key, value, placeholder) in wanted {
        if inputs.borrow().contains_key(&key) {
            continue;
        }
        let input = match placeholder {
            Some(placeholder) => cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            }),
            None => cx.new(|cx| InputState::new(window, cx).default_value(value)),
        };
        inputs.borrow_mut().insert(key, input);
    }
}

/// 把输入框里的值写回草稿（改名 / 类型 / 自由参数）。
fn commit_map_inputs(state: &Rc<RefCell<Wizard>>, inputs: &MapInputs, cx: &App) {
    let snapshot: Vec<(String, String)> = inputs
        .borrow()
        .iter()
        .map(|(key, input)| (key.clone(), input.read(cx).value().to_string()))
        .collect();
    let mut wizard = state.borrow_mut();
    for (key, value) in snapshot {
        let Some((head, rest)) = key.split_once(':') else {
            continue;
        };
        let Some((kind_key, field)) = rest.split_once(':') else {
            continue;
        };
        let Some(kind) = GroupKind::from_key(kind_key) else {
            continue;
        };
        match head {
            "col" => wizard.set_map_to(kind, field, &value),
            "par" => wizard.set_group_param(kind, field, &value),
            _ => {}
        }
    }
}

pub(super) fn mapping_step(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    inputs: &MapInputs,
) -> impl IntoElement {
    // 版式照原型 `#stepMap`：两条阶段进度 → 三栏（表 / 列映射 / 参数，可左右拖）→ 探针汇总行。
    // 高度由窗口给（本视图填满剩余空间）：内容再多也不撑高窗口，三栏各自内部滚动，底栏常驻。
    div()
        .v_flex()
        .w_full()
        .h_full()
        .gap_3()
        .overflow_hidden()
        .child(map_stages(wizard, theme, shared.clone(), state.clone()))
        .child(
            div().v_flex().w_full().flex_1().min_h(px(0.0)).child(
                h_resizable("add-source-map-split")
                    .child(
                        resizable_panel()
                            .size(px(200.0))
                            .size_range(px(150.0)..px(380.0))
                            .child(map_target_rail(
                                wizard,
                                theme,
                                shared.clone(),
                                state.clone(),
                            )),
                    )
                    .child(
                        resizable_panel().child(
                            div()
                                .v_flex()
                                .size_full()
                                .min_w(px(0.0))
                                .min_h(px(0.0))
                                .gap_2()
                                .px_2()
                                .child(map_bar(wizard, theme))
                                .child(map_issues(wizard, theme))
                                .child(map_columns(
                                    wizard,
                                    theme,
                                    shared.clone(),
                                    state.clone(),
                                    inputs,
                                )),
                        ),
                    )
                    .child(
                        resizable_panel()
                            .size(px(260.0))
                            .size_range(px(200.0)..px(460.0))
                            .child(map_params(
                                wizard,
                                theme,
                                shared.clone(),
                                state.clone(),
                                inputs,
                            )),
                    ),
            ),
        )
        .child(map_probe_msg(wizard, theme, shared, state, inputs))
}

/// 映射页顶部**一行**阶段进度：`L0 文件系统 ▬▬ 已扫 N 个文件 · L1 DuckDB 试读 ▬▬ 已探 a/b 组`。
///
/// 说明性文案挂在两个阶段名上（`Button::tooltip`），不另起行：这一行是进度，不是教程。
/// L1 的条同时承载「全量探完才许离开映射页」——没满格时底栏「确认映射」是灰的。
fn map_stages(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    let files: usize = wizard
        .draft
        .groups
        .iter()
        .map(|group| group.files.len())
        .sum();
    let (l0_detail, l0_frac) = if wizard.scanning {
        (tr("扫描中…").to_string(), 0.35)
    } else if wizard.scan.is_some() {
        (format!("已扫 {files} 个文件"), 1.0)
    } else {
        (tr("未开始").to_string(), 0.0)
    };
    let (done, plan) = wizard.probe_progress();
    let (l1_detail, l1_frac) = match plan {
        0 => (tr("未开始").to_string(), 0.0),
        _ if wizard.probing => (format!("已探 {done}/{plan} 组"), done as f32 / plan as f32),
        _ => (format!("已探 {done}/{plan} 组"), 1.0),
    };

    let shared_rescan = shared.clone();
    let state_rescan = state.clone();
    panel_card!(theme)
        .h_flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .child(stage_bit(
            theme,
            "add-source-stage-l0",
            "L0",
            tr("文件系统"),
            tr("扫描只碰文件系统：扩展名 / 体积 / 编码，先挑出根本读不了的文件。"),
            l0_detail,
            l0_frac,
        ))
        .child(
            div()
                .w(px(1.0))
                .h(px(14.0))
                .flex_none()
                .bg(theme.colors.border),
        )
        .child(stage_bit(
            theme,
            "add-source-stage-l1",
            "L1",
            tr("DuckDB 试读"),
            tr("交给 DuckDB DESCRIBE 取列名与可读性；一律全量探完，缺列 / 类型冲突在这里露头。"),
            l1_detail,
            l1_frac,
        ))
        .child(div().flex_1())
        .child(
            Button::new("add-source-rescan")
                .ghost()
                .xsmall()
                .icon(gpui_kit::assets::IconName::RefreshCw)
                .label(tr("重新扫描"))
                .disabled(wizard.probing)
                .on_click(move |_, _window, cx| {
                    start_probe(state_rescan.clone(), shared_rescan.clone(), cx);
                }),
        )
}

/// 一个阶段：`[L0] 名字（悬停给说明） ▬▬ 结论`。
///
/// 阶段号做成小徽标（等宽 9px、描边），名字半粗，进度条 96px、结论暗色——
/// 三样东西各占一个视觉层级，一行里能一眼分出"哪一步 / 做到哪 / 结果如何"。
fn stage_bit(
    theme: &Theme,
    id: &'static str,
    tag: &'static str,
    label: &'static str,
    hint: &'static str,
    detail: String,
    frac: f32,
) -> AnyElement {
    // 进度条固定 96px：窗口窄时先挤结论文字，不挤条（条一缩就看不出一格一格了）
    const TRACK: f32 = 96.0;
    let filled = TRACK * frac.clamp(0.0, 1.0);
    div()
        .h_flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .px_1()
                .py_0p5()
                .rounded_sm()
                .border_1()
                .border_color(theme.colors.border)
                .font_family(theme.mono_font_family.clone())
                .text_size(px(9.0))
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(tag)),
        )
        .child(
            Button::new(id)
                .ghost()
                .xsmall()
                .label(SharedString::from(label))
                .tooltip(hint),
        )
        .child(
            div()
                .w(px(TRACK))
                .flex_none()
                .h(px(4.0))
                .rounded_full()
                .bg(theme.colors.border)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(px(filled))
                        .rounded_full()
                        .bg(if frac >= 0.999 {
                            theme.colors.success
                        } else {
                            theme.colors.primary
                        }),
                ),
        )
        .child(
            div()
                .text_size(px(10.0))
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(detail)),
        )
        .into_any_element()
}

/// 一组的「来源」说明（原型 `#mapSrc`）：几个文件 + 哪种形态。
fn shape_label(group: &GroupDraft) -> String {
    let files = group.selected_count();
    match group.shape {
        Shape::PerFile => format!("{files} 个文件 · 每文件一表"),
        Shape::Union => format!("{files} 个文件 · 合并成一表"),
        Shape::Units => format!("{files} 个文件 · 手动编组"),
        Shape::Lines => format!("{files} 个文件 · 按行展开"),
        Shape::Whole => format!("{files} 个文件 · 整文件一行"),
    }
}

fn form_label(form: DataForm) -> String {
    match form {
        DataForm::View => tr("视图 · 实时").to_string(),
        DataForm::Materialized => tr("物化表 · 快照").to_string(),
    }
}

/// 主栏顶条：产物名 / reader / 来源 / 数据形态（原型 `.mapbar` 第一行）。
fn map_bar(wizard: &Wizard, theme: &Theme) -> impl IntoElement {
    let (name, reader, src, form) = match wizard.target() {
        Some(target) => {
            let (src, form) = wizard
                .group(target.kind)
                .map(|group| (shape_label(group), form_label(group.form)))
                .unwrap_or_default();
            (
                target.label.clone(),
                target.kind.reader().to_string(),
                src,
                form,
            )
        }
        None => (
            "—".to_string(),
            "—".to_string(),
            "—".to_string(),
            "—".to_string(),
        ),
    };
    // 主栏头条：第一行「产物名 + 形态」，第二行「reader · 来源」。
    // 名字是这一栏唯一的主角（等宽 12.5 半粗），其余全压到 10px 暗色副行里。
    panel_card!(theme)
        .gap_1()
        .px_3()
        .py_2()
        .child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(theme.mono_font_family.clone())
                        .text_color(theme.colors.foreground)
                        .truncate()
                        .child(SharedString::from(name)),
                )
                .child(div().flex_1())
                .child(
                    Tag::secondary()
                        .small()
                        .rounded_full()
                        .child(SharedString::from(form)),
                ),
        )
        .child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .text_size(px(10.0))
                .text_color(theme.colors.muted_foreground)
                .child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .child(SharedString::from(reader)),
                )
                .child(tr("·"))
                .child(div().truncate().child(SharedString::from(src))),
        )
}

/// 冲突清单：探测阶段攒出来的两类事实（缺列 / 类型不一致），逐条列在表上方。
fn map_issues(wizard: &Wizard, theme: &Theme) -> impl IntoElement {
    let mut pane = div().v_flex().w_full().gap_1();
    let Some(target) = wizard.target() else {
        return pane;
    };
    for issue in &target.issues {
        // 原型 `.mi`：一条描边告警卡（warning 边 + 暗底），不是裸文字
        let text = issue.replace('`', "");
        pane = pane.child(
            div()
                .h_flex()
                .w_full()
                .items_start()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(theme.colors.warning)
                .text_size(px(10.5))
                .text_color(theme.colors.warning)
                .child(div().flex_none().child(tr("!")))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(SharedString::from(text)),
                ),
        );
    }
    pane
}

/// 左栏：一张要设计的表一条（标题 = 产物名，副行 = reader · 来源，右侧 = 冲突徽标）。
fn map_target_rail(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    // 原型 `.mapnav`：整块描边卡片 + `.maph` 表头条（标题 / 计数），行与行之间一条分隔线
    // 宽度由外层分栏面板给（可左右拖），这里只负责吃满高度
    let mut rail = div()
        .v_flex()
        .size_full()
        .rounded_md()
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.list)
        .overflow_hidden();
    rail = rail.child(
        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.colors.border)
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.colors.foreground)
                    .child(tr("要设计的表")),
            )
            .child(div().flex_1())
            .child(
                div()
                    .px_1p5()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.colors.border)
                    .font_family(theme.mono_font_family.clone())
                    .text_size(px(9.5))
                    .text_color(theme.colors.muted_foreground)
                    .child(SharedString::from(format!("{}", wizard.targets().len()))),
            ),
    );
    if wizard.targets().is_empty() {
        return rail.child(
            div()
                .px_2()
                .py_2()
                .text_size(px(10.0))
                .text_color(theme.colors.muted_foreground)
                .child(tr("没有可映射的目标")),
        );
    }
    // 行列表自己滚：表头固定，目标再多也不把三栏撑高（整屏高度是钉死的）
    let mut list = div()
        .v_flex()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .overflow_y_scrollbar();
    for (index, target) in wizard.targets().iter().enumerate() {
        let shared_pick = shared.clone();
        let state_pick = state.clone();
        let (src, _form) = wizard
            .group(target.kind)
            .map(|group| (shape_label(group), form_label(group.form)))
            .unwrap_or_default();
        // 徽标照原型 `.tgt .tags`：不走 ListItem 的 `suffix`（那是右对齐一列），
        // 而是落在副行下面自成一行——表名很长时右侧会先被挤掉，徽标留在自己那行。
        let badge_text = if target.error.is_some() {
            SharedString::from(tr("读不了"))
        } else if target.issues.is_empty() {
            SharedString::from(tr("无冲突"))
        } else {
            SharedString::from(format!("{} 处冲突", target.issues.len()))
        };
        let badge = if target.error.is_some() {
            Tag::danger()
        } else if target.issues.is_empty() {
            Tag::success()
        } else {
            Tag::warning()
        };
        let item = ListItem::new(SharedString::from(format!("add-source-target-{index}")))
            .selected(index == wizard.map_sel)
            .on_click(move |_, _window, cx| {
                state_pick.borrow_mut().select_target(index);
                shared_pick.notify_host(cx);
            })
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_family(theme.mono_font_family.clone())
                            .truncate()
                            .child(SharedString::from(target.label.clone())),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme.colors.muted_foreground)
                            .truncate()
                            .child(SharedString::from(format!(
                                "{} · {src}",
                                target.kind.reader()
                            ))),
                    )
                    .child(
                        // 徽标按内容宽度摆：包一层 `h_flex`，别让 `v_flex` 把它拉成整行色条
                        div()
                            .h_flex()
                            .mt_0p5()
                            .child(badge.small().rounded_full().child(badge_text.clone())),
                    ),
            );
        let selected = index == wizard.map_sel;
        let last = index + 1 == wizard.targets().len();
        list = list.child(
            // 行间分隔线（最后一行不画，别贴着卡片底边）；选中行在左缘挂一条主色竖标，
            // 与 ListItem 自带的选中底色一起，让"当前在看哪张表"一眼落位。
            div()
                .w_full()
                .when(!last, |this| {
                    this.border_b_1().border_color(theme.colors.border)
                })
                .child(
                    div()
                        .w_full()
                        .when(selected, |this| {
                            this.border_l_2().border_color(theme.colors.primary)
                        })
                        .child(item),
                ),
        );
    }
    rail.child(list)
}

/// 中栏：列映射表（留 / 来源列 / 目标列名 / 类型 / 覆盖）+ 「只看冲突」。
fn map_columns(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    inputs: &MapInputs,
) -> impl IntoElement {
    // 原型 `.tbl-wrap + table.gt.mapcols`：整块描边容器，表头 10px 暗色贴底
    let mut table = div().v_flex().w_full().flex_1().min_h(px(0.0));
    table = table.child(
        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(theme.colors.border)
            .bg(theme.colors.background)
            .text_size(px(10.0))
            .text_color(theme.colors.muted_foreground)
            .child(div().w(px(46.0)).flex_none().text_center().child(tr("留")))
            .child(div().flex_1().min_w(px(0.0)).child(tr("来源列")))
            .child(div().w(px(178.0)).flex_none().child(tr("目标列名")))
            .child(div().w(px(144.0)).flex_none().child(tr("类型")))
            .child(div().w(px(120.0)).flex_none().child(tr("覆盖"))),
    );
    // 行区自己滚、表头固定：列多的时候只滚行，页脚「只看冲突」始终在视线里
    let mut body = div()
        .v_flex()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .overflow_y_scrollbar();

    // 单一出口：容器与页脚始终同一套（没目标 / 读不了时表体换成一句说明）
    let Some(target) = wizard.target() else {
        return map_columns_frame(
            table.child(body),
            map_columns_footer(theme, &shared, &state),
            theme,
        );
    };
    if let Some(error) = &target.error {
        body = body.child(
            div()
                .px_2()
                .py_2()
                .text_xs()
                .text_color(theme.colors.danger)
                .child(SharedString::from(error.clone())),
        );
        return map_columns_frame(
            table.child(body),
            map_columns_footer(theme, &shared, &state),
            theme,
        );
    }
    let Some(group) = wizard.group(target.kind) else {
        return map_columns_frame(
            table.child(body),
            map_columns_footer(theme, &shared, &state),
            theme,
        );
    };
    let kind = target.kind;
    let only = wizard.only_conflict();
    let mut shown = 0usize;

    for column in &target.columns {
        if only && !column.warn {
            continue;
        }
        shown += 1;
        let row = group.mapping.iter().find(|map| map.src == column.name);
        let keep = row.is_none_or(|map| map.keep);
        let mut line = div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(theme.colors.border)
            // 原型 `tr.drop`：丢掉的列整行压到 0.42——只是不投影，源数据不动
            .when(!keep, |this| this.opacity(0.42));

        let shared_keep = shared.clone();
        let state_keep = state.clone();
        let src = column.name.clone();
        line = line.child(
            div()
                .w(px(46.0))
                .flex_none()
                .h_flex()
                .justify_center()
                .child(
                    Checkbox::new(SharedString::from(format!("map-keep:{}:{src}", kind.key())))
                        .small()
                        .checked(keep)
                        .on_click(move |checked, _window, cx| {
                            state_keep.borrow_mut().set_map_keep(kind, &src, *checked);
                            shared_keep.notify_host(cx);
                        }),
                ),
        );

        line = line.child(
            // 原型 `td .src`：列名等宽 10.5，下面一行 9px 原类型
            div()
                .flex_1()
                .min_w(px(0.0))
                .v_flex()
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_family(theme.mono_font_family.clone())
                        .text_color(theme.colors.foreground)
                        .truncate()
                        .child(SharedString::from(column.name.clone())),
                )
                .child(
                    div()
                        .text_size(px(9.0))
                        .text_color(theme.colors.muted_foreground)
                        .truncate()
                        .child(SharedString::from(column.ty.clone())),
                ),
        );

        if let Some(input) = cached_input(inputs, &map_key_col(kind, &column.name)) {
            line = line.child(
                div()
                    .w(px(178.0))
                    .flex_none()
                    .child(Input::new(&input).small()),
            );
        } else {
            line = line.child(div().w(px(178.0)).flex_none());
        }
        line = line.child(div().w(px(144.0)).flex_none().child(map_type_pick(
            kind,
            &column.name,
            column.ty.clone(),
            row.and_then(|map| map.ty.clone()),
            &shared,
            &state,
        )));

        let coverage_color = if column.warn {
            theme.colors.warning
        } else {
            theme.colors.muted_foreground
        };
        line = line.child(
            div()
                .w(px(120.0))
                .flex_none()
                .text_size(px(9.5))
                .text_color(coverage_color)
                .truncate()
                .child(SharedString::from(column.coverage.clone())),
        );
        body = body.child(line);
    }

    if target.columns.is_empty() {
        body = body.child(
            div()
                .px_3()
                .py_2()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("这组没有列（整文件一行，或者非数据）")),
        );
    } else if shown == 0 {
        body = body.child(
            div()
                .px_3()
                .py_2()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("没有冲突行")),
        );
    }

    map_columns_frame(
        table.child(body),
        map_columns_footer_with(only, theme, &shared, &state),
        theme,
    )
}

/// 列映射表的容器（原型 `.tbl-wrap`）：描边圆角，表头/行都装在里面。
///
/// 返回 `AnyElement`：`impl IntoElement` 会把入参类型一起捕获，不同表体调用会变成不同
/// 的 opaque type（同一函数里多处 return 时编译器不认）。
fn map_columns_frame(
    table: impl IntoElement,
    footer: impl IntoElement,
    theme: &Theme,
) -> AnyElement {
    div()
        .v_flex()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .gap_2()
        .child(
            div()
                .v_flex()
                .w_full()
                .flex_1()
                .min_h(px(0.0))
                .rounded_md()
                .border_1()
                .border_color(theme.colors.border)
                .overflow_hidden()
                .child(table),
        )
        .child(footer)
        .into_any_element()
}

/// 列映射页脚（原型 `.mapbar` 第二行）：只看冲突 + 一句"这里只做什么"。
fn map_columns_footer(
    theme: &Theme,
    shared: &Shared,
    state: &Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    let only = state.borrow().only_conflict();
    map_columns_footer_with(only, theme, shared, state)
}

fn map_columns_footer_with(
    only: bool,
    theme: &Theme,
    shared: &Shared,
    state: &Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    let shared_only = shared.clone();
    let state_only = state.clone();
    div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .px_1()
        .text_size(px(10.0))
        .text_color(theme.colors.muted_foreground)
        .child(
            Checkbox::new("map-only-conflict")
                .small()
                .checked(only)
                .label(tr("只看冲突"))
                .on_click(move |checked, _window, cx| {
                    state_only.borrow_mut().set_only_conflict(*checked);
                    shared_only.notify_host(cx);
                }),
        )
        .child(div().flex_1())
        .child(tr("投影 / 改名 / 类型；表达式走底栏「映射 SQL」"))
}

/// 列映射的「类型」下拉（原型 `select.mtype`）：常用类型 + 源类型 + 当前值。
///
/// 引擎里 `ty` 是自由字符串（SQL 屏可以手写任意 CAST 目标），这里只给最常用的一批；
/// 选它 = 生成 `CAST(... AS ...)`，不改源文件。选「原样」= 不 CAST。
fn map_type_pick(
    kind: GroupKind,
    src: &str,
    source_ty: String,
    picked: Option<String>,
    shared: &Shared,
    state: &Rc<RefCell<Wizard>>,
) -> impl IntoElement {
    const COMMON: [&str; 6] = [
        "BIGINT",
        "VARCHAR",
        "DECIMAL(12,2)",
        "DOUBLE",
        "DATE",
        "TIMESTAMP",
    ];
    let mut types: Vec<String> = COMMON.iter().map(|ty| ty.to_string()).collect();
    if !types.contains(&source_ty) {
        types.insert(0, source_ty);
    }
    if let Some(current) = &picked
        && !types.contains(current)
    {
        types.insert(0, current.clone());
    }

    let label = picked.clone().unwrap_or_else(|| tr("原样").to_string());
    let current = picked.clone();
    let shared_pick = shared.clone();
    let state_pick = state.clone();
    let src_owned = src.to_string();
    Button::new(SharedString::from(format!("map-ty:{}:{src}", kind.key())))
        .outline()
        .small()
        .dropdown_caret(true)
        .label(SharedString::from(label))
        .dropdown_menu(move |menu, _, _| {
            let mut menu = menu;
            // 「原样」= 不 CAST，按 reader 推断出来的类型原样出
            let shared_none = shared_pick.clone();
            let state_none = state_pick.clone();
            let src_none = src_owned.clone();
            let none_picked = current.is_none();
            menu = menu.item(
                PopupMenuItem::new(tr("原样（不 CAST）"))
                    .checked(none_picked)
                    .on_click(move |_, _, cx| {
                        state_none.borrow_mut().set_map_type(kind, &src_none, None);
                        shared_none.notify_host(cx);
                    }),
            );
            for ty in types.iter() {
                let shared_ty = shared_pick.clone();
                let state_ty = state_pick.clone();
                let src_ty = src_owned.clone();
                let ty_owned = ty.clone();
                let checked = current.as_deref() == Some(ty.as_str());
                menu = menu.item(
                    PopupMenuItem::new(SharedString::from(ty.clone()))
                        .checked(checked)
                        .on_click(move |_, _, cx| {
                            state_ty
                                .borrow_mut()
                                .set_map_type(kind, &src_ty, Some(&ty_owned));
                            shared_ty.notify_host(cx);
                        }),
                );
            }
            menu
        })
}

/// 映射步底部的「消息」区：一张卡，头是状态标题 + 试查动作，身是可滚动的消息流。
///
/// 原型里这里是常驻的一条消息带；实现上给它固定高度（约 4 行）并允许内部滚动，
/// 这样三栏在窗口缩小时不会把消息区压没，冲突/TryReport 也不会把映射表挤走。
/// SQL 的预览与编辑不在这里，走底栏那枚按钮（弹窗编辑器）。
pub(super) fn map_probe_msg(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    inputs: &MapInputs,
) -> impl IntoElement {
    let targets = wizard.targets();
    let tables = targets.len();
    let columns: usize = targets.iter().map(|target| target.columns.len()).sum();
    let conflicts = wizard.conflict_count();
    let (done, plan) = wizard.probe_progress();
    let complete = wizard.probe_complete();

    let message = if wizard.probing {
        format!("正在试读 {done}/{plan} 组…（全量探完才能去预检）")
    } else if plan == 0 {
        tr("还没有探测结果").to_string()
    } else if conflicts == 0 {
        format!("已探 {tables} 表 · {columns} 列 · 冲突 0 处")
    } else {
        format!("已探 {tables} 表 · {columns} 列")
    };

    let dot_color = if wizard.probing {
        theme.colors.primary
    } else if complete {
        theme.colors.success
    } else {
        theme.colors.warning
    };

    let mut header = div()
        .h_flex()
        .items_center()
        .w_full()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(theme.colors.border)
        .child(
            div()
                .w(px(7.0))
                .h(px(7.0))
                .flex_none()
                .rounded_full()
                .bg(dot_color),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme.colors.foreground)
                .child(tr("消息")),
        )
        .child(div().flex_1());

    // 右端只有「试查」：SQL 的预览 / 编辑 / 重算全在底栏那枚「映射 SQL 预览与编辑」里，
    // 面板上不再放语义相近的第二颗按钮（重算收进弹窗，避免和「重新扫描」混淆）。
    if let Some(target) = wizard.target() {
        let kind = target.kind;
        let shared_try = shared.clone();
        let state_try = state.clone();
        let inputs_try = inputs.clone();
        header = header.child(
            Button::new("add-source-try")
                .secondary()
                .small()
                .label(tr("试查 100 行"))
                .disabled(wizard.probing)
                .on_click(move |_, _window, cx| {
                    commit_map_inputs(&state_try, &inputs_try, cx);
                    try_read_now(state_try.clone(), shared_try.clone(), kind, cx);
                }),
        );
    }

    let mut body = div()
        .v_flex()
        .w_full()
        .gap_1()
        .h(px(92.0))
        .px_3()
        .py_2()
        .overflow_y_scrollbar()
        .text_size(px(10.5));

    let mut line = div().h_flex().items_center().w_full().gap_1().child(
        div()
            .text_size(px(11.0))
            .text_color(theme.colors.foreground)
            .child(SharedString::from(message)),
    );

    // 冲突数可点：弹窗按表分组列明细（`only_conflict` 只管列表过滤，这里给的是全量）
    if conflicts > 0 {
        let rows: Vec<(String, String)> = wizard
            .targets()
            .iter()
            .flat_map(|target| {
                target
                    .issues
                    .iter()
                    .map(move |issue| (target.label.clone(), issue.replace('`', "")))
            })
            .collect();
        let theme_dialog = theme.clone();
        line = line.child(
            div()
                .id("add-source-map-conflicts")
                .cursor_pointer()
                .px_1()
                .rounded_sm()
                .text_color(theme.colors.warning)
                .child(SharedString::from(format!("冲突 {conflicts} 处 ›")))
                .on_click(move |_, window, cx| {
                    open_conflict_dialog(window, cx, theme_dialog.clone(), rows.clone());
                }),
        );
    }
    body = body.child(line);

    if wizard.try_report().is_some() || wizard.try_note().is_some() {
        body = body.child(map_try_output(wizard, theme));
    }

    panel_card!(theme).child(header).child(body)
}

/// 冲突明细弹窗：一行一条（`表 · 原话`），只读。
fn open_conflict_dialog(
    window: &mut Window,
    cx: &mut App,
    theme: Theme,
    rows: Vec<(String, String)>,
) {
    window.open_dialog(cx, move |dialog, _window, _cx| {
        let mut list = div()
            .v_flex()
            .w_full()
            .gap_1()
            .max_h(rems(20.0))
            .overflow_y_scrollbar();
        for (label, issue) in rows.clone() {
            list = list.child(
                div()
                    .h_flex()
                    .w_full()
                    .items_start()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.colors.warning)
                    .text_size(px(11.0))
                    .child(
                        div()
                            .w(px(150.0))
                            .flex_none()
                            .truncate()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.colors.foreground)
                            .child(SharedString::from(label)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_color(theme.colors.warning)
                            .child(SharedString::from(issue)),
                    ),
            );
        }
        let footer = DialogFooter::new().child(
            Button::new("add-source-conflict-close")
                .secondary()
                .small()
                .label(tr("关闭"))
                .on_click(|_, window, cx| window.close_dialog(cx)),
        );
        dialog
            .title(tr("冲突明细"))
            .w(px(640.0))
            .child(list)
            .footer(footer)
    });
}

/// 试查结果：表头 + 前若干行 + 一行结论（原型 `#tryOut`）。
fn map_try_output(wizard: &Wizard, theme: &Theme) -> impl IntoElement {
    let mut pane = div().v_flex().w_full().gap_1();
    if let Some(report) = wizard.try_report() {
        let mut head = div()
            .h_flex()
            .w_full()
            .gap_2()
            .px_2()
            .py_1()
            .text_xs()
            .text_color(theme.colors.muted_foreground);
        let mut body = div().v_flex().w_full();
        for name in &report.columns {
            head = head.child(
                div()
                    .flex_1()
                    .min_w(px(48.0))
                    .truncate()
                    .child(SharedString::from(name.clone())),
            );
        }
        // 面板只摆前 20 行：再多也不是这里的用途（要看全量去结果集）
        for row in report.rows.iter().take(20) {
            let mut line = div().h_flex().w_full().gap_2().px_2().py_0p5().text_xs();
            for cell in row {
                line = line.child(
                    div()
                        .flex_1()
                        .min_w(px(48.0))
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .child(SharedString::from(cell.clone())),
                );
            }
            body = body.child(line);
        }
        pane = pane.child(
            div()
                .v_flex()
                .w_full()
                .rounded_md()
                .border_1()
                .border_color(theme.colors.border)
                .bg(theme.colors.background)
                .child(head)
                .child(body),
        );
    }
    if let Some((ok, note)) = wizard.try_note() {
        pane = pane.child(
            div()
                .text_xs()
                .text_color(if ok {
                    theme.colors.success
                } else {
                    theme.colors.danger
                })
                .child(SharedString::from(note)),
        );
    }
    pane
}

/// 右栏：读入参数（勾选 / 分段 / 自由输入，白名单来自 `GroupKind::param_specs`）。
fn map_params(
    wizard: &Wizard,
    theme: &Theme,
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    inputs: &MapInputs,
) -> impl IntoElement {
    // 原型 `.mapopts`：整块描边卡片 + `.maph` 表头条；每个参数一条 `.opt`（行间一条分隔线）
    // 宽度由外层分栏面板给（可左右拖），这里只负责吃满高度
    let mut pane = div()
        .v_flex()
        .size_full()
        .rounded_md()
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.list)
        .overflow_hidden();
    let Some(target) = wizard.target() else {
        return pane;
    };
    let Some(group) = wizard.group(target.kind) else {
        return pane;
    };
    let kind = target.kind;
    // 头条不再挂「内核实测」那种夸自己的标签：参数名后面跟着 `· key` 已经说明是内核真名，
    // 右端只留参数条数，让头条回到"这一段有什么"。
    let param_count = kind.param_specs().len();
    pane = pane.child(
        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.colors.border)
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.colors.foreground)
                    .child(tr("读入参数")),
            )
            .child(div().flex_1())
            .child(
                div()
                    .font_family(theme.mono_font_family.clone())
                    .text_size(px(9.5))
                    .text_color(theme.colors.muted_foreground)
                    .child(SharedString::from(format!("{param_count} 项"))),
            ),
    );

    // 参数区自己滚：表头固定，参数再多也不撑高三栏
    let mut body = div()
        .v_flex()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .overflow_y_scrollbar();

    for spec in kind.param_specs() {
        let value = group.param(spec);
        let mut line = div()
            .v_flex()
            .w_full()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(theme.colors.border);
        if spec.is_toggle() {
            let shared_toggle = shared.clone();
            let state_toggle = state.clone();
            let key = spec.key.to_string();
            line = line.child(
                Checkbox::new(SharedString::from(format!("map-par:{}:{key}", kind.key())))
                    .small()
                    .checked(value == "true")
                    .label(tr(spec.label))
                    .on_click(move |checked, _window, cx| {
                        let value = if *checked { "true" } else { "false" };
                        state_toggle.borrow_mut().set_group_param(kind, &key, value);
                        shared_toggle.notify_host(cx);
                    }),
            );
        } else {
            // 标签带内核参数名（原型 `label · key`）：面板上只放这一行，能力面说明在注解里
            line = line.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(SharedString::from(format!("{} · {}", spec.label, spec.key))),
            );
            if spec.is_select() {
                // 原型 `.mapopts .opt select.sel{width:100%}`：整行一条下拉，不是一排按钮
                let shared_pick = shared.clone();
                let state_pick = state.clone();
                let key = spec.key.to_string();
                let current = value.clone();
                let options = spec.options.to_vec();
                line = line.child(
                    Button::new(SharedString::from(format!("map-par:{}:{key}", kind.key())))
                        .outline()
                        .small()
                        .w_full()
                        .dropdown_caret(true)
                        .label(SharedString::from(current.clone()))
                        .dropdown_menu(move |menu, _, _| {
                            let mut menu = menu;
                            for option in options.iter() {
                                let shared_item = shared_pick.clone();
                                let state_item = state_pick.clone();
                                let key_item = key.clone();
                                let value_item = (*option).to_string();
                                let label = SharedString::from(*option);
                                let checked = current == value_item;
                                menu =
                                    menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                                        move |_, _, cx| {
                                            state_item.borrow_mut().set_group_param(
                                                kind,
                                                &key_item,
                                                &value_item,
                                            );
                                            shared_item.notify_host(cx);
                                        },
                                    ));
                            }
                            menu
                        }),
                );
            } else if let Some(input) = cached_input(inputs, &map_key_param(kind, spec.key)) {
                line = line.child(Input::new(&input).small());
            }
        }
        body = body.child(line);
    }
    pane.child(body)
}

pub(super) fn check_step(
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
        "预检",
        if db_mode {
            "看清楚这条 ATTACH 会做什么，再决定挂不挂"
        } else {
            "看清楚将要执行什么：语句、校验、代价、回滚"
        },
    ));

    let objects = wizard.planned_objects();
    let materialized = wizard.materialized_objects();
    let files: usize = wizard
        .draft
        .effective_groups()
        .map(|group| group.selected_count())
        .sum();
    let summary = if db_mode {
        wizard
            .db()
            .map(|db| format!("catalog `{}` · {}", db.alias, db.conn_label))
            .unwrap_or_default()
    } else {
        format!(
            "{objects} 张对象 · {files} 个文件 · schema `{}`",
            wizard.draft.schema
        )
    };
    let mut toolbar = div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(summary)),
        )
        .child(div().flex_1());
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

    // ---------- 1. 将要执行的语句 ----------
    let statements: Vec<String> = sql
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| part.to_string())
        .collect();
    let mut stmt_rows = div().v_flex().w_full();
    if statements.is_empty() {
        stmt_rows = stmt_rows.child(
            div()
                .px_2()
                .py_2()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("还没有要执行的语句")),
        );
    }
    for (index, statement) in statements.iter().enumerate() {
        let keyword = statement_kind(statement);
        let first = statement.lines().next().unwrap_or("").trim().to_string();
        stmt_rows = stmt_rows.child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .border_t_1()
                .border_color(theme.colors.border)
                .text_size(px(10.5))
                .child(
                    div()
                        .w(px(22.0))
                        .flex_none()
                        .text_color(theme.colors.muted_foreground)
                        .child(SharedString::from(format!("{}", index + 1))),
                )
                .child(Tag::secondary().small().child(SharedString::from(keyword)))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .child(SharedString::from(first)),
                ),
        );
    }
    column = column.child(
        div()
            .v_flex()
            .w_full()
            .child(section_title(theme, "将要执行", "按顺序执行；整源一个事务"))
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .max_h(px(220.0))
                    .overflow_y_scrollbar()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.colors.border)
                    .child(stmt_rows),
            ),
    );

    // ---------- 2. 校验结果 ----------
    let mut check =
        div()
            .v_flex()
            .w_full()
            .gap_1()
            .child(section_title(theme, "校验", "引用、列、可读性"));
    if issues.is_empty() {
        check = check.child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .text_xs()
                .child(Tag::success().small().child(tr("通过")))
                .child(
                    div()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("表引用与列都能对上")),
                ),
        );
    } else {
        for issue in &issues {
            check = check.child(issue_line(issue, theme));
        }
    }
    column = column.child(check);

    // ---------- 3. 代价（视图 / 物化 的差别就落在这里，不再单开一行说明） ----------
    let mut cost =
        div()
            .v_flex()
            .w_full()
            .gap_1()
            .child(section_title(theme, "代价", "实时 vs 快照"));
    if db_mode {
        cost = cost.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("挂载不复制数据：查询下推到源库，本机只留连接定义")),
        );
    } else {
        cost = cost
            .child(
                div()
                    .h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .child(Tag::secondary().small().child(tr("视图")))
                    .child(div().child(SharedString::from(format!(
                        "{} 张 · 只存定义，每次查询读原文件（0 行落库）",
                        objects.saturating_sub(materialized)
                    )))),
            )
            .child(
                div()
                    .h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .child(Tag::secondary().small().child(tr("物化")))
                    .child(div().child(SharedString::from(format!(
                        "{materialized} 张 · 建时快照，数据复制进分析库（占空间）"
                    )))),
            );
    }
    column = column.child(cost);

    // ---------- 4. 回滚 ----------
    column = column.child(
        div()
            .v_flex()
            .w_full()
            .gap_1()
            .child(section_title(theme, "回滚", "失败不留半成品"))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr(if db_mode {
                        "挂载失败即没挂上；挂上后要撤就是 DETACH，不碰数据。"
                    } else {
                        "整源一个事务：任一条失败，本次建的 schema / 视图 / 物化表全部撤销。"
                    })),
            ),
    );

    // ---------- 5. 语句本身（这里才是改 SQL 的地方） ----------
    let mut area = Textarea::new(editor).h(rems(14.0));
    if db_mode {
        area = area.readonly(true);
    }
    column = column.child(
        div()
            .v_flex()
            .w_full()
            .gap_1()
            .child(section_title(
                theme,
                "SQL",
                if db_mode {
                    "库源按连接挂载：这段只读，改了不生效"
                } else {
                    "手改之后执行的就是你改的这段"
                },
            ))
            .child(area),
    );

    column
}

/// 语句的第一个关键字短语（清单里的类型标签用）。
fn statement_kind(statement: &str) -> &'static str {
    let lower = statement.trim_start().to_ascii_lowercase();
    if lower.starts_with("create schema") {
        "SCHEMA"
    } else if lower.starts_with("create or replace view") || lower.starts_with("create view") {
        "VIEW"
    } else if lower.starts_with("create or replace table") || lower.starts_with("create table") {
        "TABLE"
    } else if lower.starts_with("attach") {
        "ATTACH"
    } else if lower.starts_with("detach") {
        "DETACH"
    } else if lower.starts_with("create") && lower.contains("secret") {
        "SECRET"
    } else {
        "SQL"
    }
}

/// 第 4 步：执行（文件源走后台装、库源走挂载）+ 按库里的真实对象给结果。
pub(super) fn run_step(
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
                .child(tr(
                    "执行完按库里真实存在的对象收口；数据对象面板会立刻刷出这一行。",
                )),
        );
    }

    let mut buttons = div().h_flex().gap_2();
    if wizard.run.as_ref().is_none_or(|run| !run.ok) {
        let shared_run = shared.clone();
        let state_run = state.clone();
        let editor_run = editor.clone();
        buttons = buttons.child(
            Button::new("add-source-run")
                .primary()
                .label(tr(if wizard.run.is_some() {
                    "重试"
                } else {
                    "执行"
                }))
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
            // 顺序是「先落登记行，再按登记行挂」：别名（向导第 2 步起的 catalog 名）是登记行
            // 的一格，挂载只读登记行 + 凭据——同一别名不能有第二套参数。
            if let Err(reason) = crate::components::data_objects_load::ensure_registration(
                shared,
                &db.conn_id,
                &db.conn_label,
                Some(&db.alias),
            ) {
                state
                    .borrow_mut()
                    .finish_run(false, reason, Vec::new(), None);
                shared.notify_host(cx);
                return;
            }
            match crate::components::data_objects_load::mount_registered_source(
                shared,
                &db.conn_id,
                window,
                cx,
            ) {
                Ok(alias) => {
                    // 凭据勾选：登记行在上一步才保证存在，所以写在这里、且失败不推翻挂载。
                    if let Err(reason) =
                        crate::components::data_objects_load::remember_source_secret(
                            shared,
                            &db.conn_id,
                            remember_secret,
                        )
                    {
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
                    state
                        .borrow_mut()
                        .finish_run(false, reason, Vec::new(), None);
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
            state.borrow_mut().finish_run(
                false,
                tr("还没选完：回到第 1 步").to_string(),
                Vec::new(),
                None,
            );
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
pub(super) fn placeholder_step(step: Step, theme: &Theme) -> impl IntoElement {
    div()
        .v_flex()
        .w_full()
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(theme.colors.border)
        .child(div().text_sm().child(SharedString::from(format!(
            "第 {} 步 · {}",
            step.index(),
            tr(step.title())
        ))))
        .child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr(
                    "这一步的正文还没接入（下一步实现里落地）：现在可以返回上一步改配置。",
                )),
        )
}

/// 项目里已经占用的 `src_*` schema（派生名字时避让）。没有项目 / 读不到 → 空表。
pub(super) fn taken_schemas(shared: &Shared) -> Vec<String> {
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
pub(super) fn name_of(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().trim().to_string()
}

/// 前进一步，并在这之前把输入框里的值收进状态（「下一步」与「自定义 SQL」共用）。
///
/// 编辑器是每帧现读的：只有真要点走时才把这段 SQL 收进 `Wizard.sql`。
pub(super) fn advance_wizard(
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
        // 文件源：schema 有值就钉住（= 追加到那个已有源），空则仍按源名派生
        if wizard.kind == Some(SourceKind::File) {
            wizard.pin_schema(&schemas);
        }
        // 预检步：把编辑器里这段收进状态，执行时用的就是它
        if wizard.step == Step::Scan {
            wizard.set_sql(sql);
        }
        wizard.advance(&name, &alias)
    };
    if !moved {
        return;
    }
    // 进映射步：先探一次列（后台）。探测没回来之前「确认映射」是灰的。
    if state.borrow().step == Step::Mapping {
        start_probe(state.clone(), shared.clone(), cx);
    }
    // 进预检步（或库源直奔的完成步）时把 SQL 灌进编辑器（刚才那一步还没生成过）
    let seeded = {
        let wizard = state.borrow();
        let needs_seed = wizard.step == Step::Scan
            || (wizard.step == Step::Run && wizard.kind == Some(SourceKind::Database));
        needs_seed.then(|| wizard.sql_text().to_string())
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

/// 起一次后台探测（`DESCRIBE` 要读文件头，不能占渲染线程）。
///
/// 失败不挡返回：错误写进 `try_note` 并清掉 probe，映射步会显示原因，
/// 「确认映射」因为 `probe` 为空保持灰（`can_advance` 的口径）。
fn start_probe(state: Rc<RefCell<Wizard>>, shared: Shared, cx: &mut App) {
    let (draft, kinds) = {
        let wizard = state.borrow();
        let kinds: Vec<GroupKind> = wizard
            .draft
            .effective_groups()
            .map(|group| group.kind)
            .collect();
        if kinds.is_empty() {
            drop(wizard);
            state.borrow_mut().fail_probe(tr("没有可探测的文件"));
            shared.notify_host(cx);
            return;
        }
        (wizard.draft.clone(), kinds)
    };
    // 全量探（没有"抽查"了）：一组一组探，每回来一组就推进一格 L1 进度条，
    // 也顺带给这一组摆出列映射——「全量探完才许离开映射页」就是等这些格子填满。
    let plan = kinds.len();
    state.borrow_mut().mark_probing(plan);
    shared.notify_host(cx);

    cx.spawn(async move |cx| {
        for (index, kind) in kinds.into_iter().enumerate() {
            let mut sub = draft.clone();
            sub.groups.retain(|group| group.kind == kind);
            let outcome = cx
                .background_executor()
                .spawn(async move { file_source::probe_all(&sub) })
                .await;
            let last = index + 1 == plan;
            let failed = cx.update(|cx| match outcome {
                Ok(targets) => {
                    let mut wizard = state.borrow_mut();
                    wizard.push_probe(targets);
                    if last {
                        wizard.finish_probe();
                    }
                    shared.notify_host(cx);
                    None
                }
                Err(reason) => {
                    shared.notify_host(cx);
                    Some(reason)
                }
            });
            if let Some(reason) = failed {
                state.borrow_mut().fail_probe(&reason);
                cx.update(|cx| shared.notify_host(cx));
                return;
            }
        }
    })
    .detach();
}

/// 试查：读前 100 行，验的是**最终那条语句**（列映射 + 参数都在里面）。
fn try_read_now(state: Rc<RefCell<Wizard>>, shared: Shared, kind: GroupKind, cx: &mut App) {
    let draft = state.borrow().draft.clone();
    state.borrow_mut().mark_trying(tr("正在试查…"));
    shared.notify_host(cx);

    let task = cx
        .background_executor()
        .spawn(async move { engine::duckdb::file_source::try_read(&draft, kind, TRY_LIMIT) });
    cx.spawn(async move |cx| {
        let outcome = task.await;
        cx.update(move |cx| {
            match outcome {
                Ok(report) => state.borrow_mut().set_try_report(report),
                Err(reason) => state.borrow_mut().set_try_note(false, reason),
            }
            shared.notify_host(cx);
        });
    })
    .detach();
}

// ---------------- 自定义编排（二级弹窗） ----------------
// 数据全在 `GroupDraft.units` / `pool_mode`；本弹窗只决定"看到哪一页"。
// 单元名是输入框：值在动作发生时统一回收（切页 / 移文件 / 删单元 / 合成 / 完成），
// 不做逐键回写——输入框实体是每帧复用的，程序化 set_value 不会引发重绘抖动。

/// 每个单元一个名字输入框（按单元下标缓存；结构变化时清空重建）。
type UnitInputs = Rc<RefCell<HashMap<usize, Entity<InputState>>>>;

/// 「挑文件」每行右侧那个体积：只做展示，不参与估算（估算在 `total_bytes`）。
fn file_size_label(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    let b = bytes as f64;
    if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// 「挑文件」弹窗（入口：第 2 步组行「文件」列 `已选 / 扫到`）。
///
/// 组只是分类，导入粒度在文件（原型第 2B 节 `9 / 12` 那个入口）。
/// 只动 `GroupDraft.excluded`：扫描清单不变，排除项在重扫时按路径保留（见 `replace_files`）。
///
/// 为什么抬成实体而不是一段闭包：`open_dialog` 的 builder 只给 `&mut App`，而搜索框要在
/// `InputEvent::Change` 时重画列表——订阅要 `Context<T>`（与 `source_picker` 同一做法）。
struct PickFilesShell {
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    kind: GroupKind,
    search: Entity<InputState>,
    /// 搜索框订阅句柄（仅持有；drop 即退订）
    _search_sub: Subscription,
}

impl PickFilesShell {
    fn new(
        shared: Shared,
        state: Rc<RefCell<Wizard>>,
        kind: GroupKind,
        search: Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state_for_sub = state.clone();
        // 敲字 → 写筛选词 → 重画列表。程序化改值不发事件，那条路径自己写状态。
        let search_sub = cx.subscribe_in(
            &search,
            window,
            move |_this, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = input.read(cx).value().to_string();
                    state_for_sub.borrow_mut().set_pick_query(Some(text));
                    cx.notify();
                }
            },
        );
        Self {
            shared,
            state,
            kind,
            search,
            _search_sub: search_sub,
        }
    }
}

impl Render for PickFilesShell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.colors.muted_foreground;
        let border = theme.colors.border;
        let state = self.state.clone();
        let kind = self.kind;
        let wizard = self.state.borrow();
        let Some(group) = wizard.group(kind) else {
            return div().child(tr("这一组已经不在了"));
        };

        let query = wizard
            .pick_query
            .as_deref()
            .unwrap_or_default()
            .to_lowercase();
        let selected = group.selected_count();
        let total = group.files.len();
        // 每行要看到的：相对路径（checkbox 文案）+ 大小 + 所在单元（没编进单元就空着）
        let matching: Vec<(String, u64, Option<String>)> = group
            .files
            .iter()
            .filter(|file| query.is_empty() || file.path.to_lowercase().contains(&query))
            .map(|file| {
                let unit = group
                    .units
                    .iter()
                    .find(|unit| unit.files.iter().any(|path| path == &file.path))
                    .map(|unit| unit.name.clone());
                (file.path.clone(), file.size, unit)
            })
            .collect();
        // 上千个文件全画出来会把对话框拖死：只画前 400 行，其余让用户用搜索缩
        const MAX_ROWS: usize = 400;
        let shown = matching.len().min(MAX_ROWS);

        let mut body = div().v_flex().w_full().gap_2();
        body = body.child(
            div()
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(format!(
                    "{} · {total} 个文件 · 已选 {selected}",
                    kind.label()
                ))),
        );

        let shared_all = self.shared.clone();
        let state_all = state.clone();
        let shared_none = self.shared.clone();
        let state_none = state.clone();
        let shared_only = self.shared.clone();
        let state_only = state.clone();
        let only_matching: Vec<String> = matching.iter().map(|(path, _, _)| path.clone()).collect();
        let has_query = !query.is_empty();
        body = body.child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .child(div().flex_1().child(Input::new(&self.search)))
                .child(
                    Button::new("pick-files-all")
                        .secondary()
                        .small()
                        .label(tr("全选"))
                        .on_click(move |_, window, cx| {
                            state_all.borrow_mut().select_all_files(kind, true);
                            shared_all.notify_host(cx);
                            window.refresh();
                        }),
                )
                .child(
                    Button::new("pick-files-none")
                        .secondary()
                        .small()
                        .label(tr("全不选"))
                        .on_click(move |_, window, cx| {
                            state_none.borrow_mut().select_all_files(kind, false);
                            shared_none.notify_host(cx);
                            window.refresh();
                        }),
                )
                .child(
                    Button::new("pick-files-only")
                        .secondary()
                        .small()
                        .label(tr("仅选匹配"))
                        .disabled(!has_query)
                        .on_click(move |_, window, cx| {
                            state_only
                                .borrow_mut()
                                .keep_only_files(kind, &only_matching);
                            shared_only.notify_host(cx);
                            window.refresh();
                        }),
                ),
        );

        let mut list = div()
            .v_flex()
            .w_full()
            .rounded_md()
            .border_1()
            .border_color(border)
            .max_h(px(304.0))
            .overflow_y_scrollbar();
        if shown == 0 {
            list = list.child(
                div()
                    .py_4()
                    .w_full()
                    .text_center()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("没有匹配的文件")),
            );
        }
        for (path, size, unit) in matching.iter().take(shown) {
            let on = group.is_selected(path);
            let shared_toggle = self.shared.clone();
            let state_toggle = state.clone();
            let path_toggle = path.clone();
            let size_label = file_size_label(*size);
            let mut row = div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(border)
                .child(
                    div().flex_1().child(
                        Checkbox::new(SharedString::from(format!(
                            "pick-files-{}-{path}",
                            kind.key()
                        )))
                        .small()
                        .checked(on)
                        .label(SharedString::from(root_tail(path)))
                        .on_click(move |checked, window, cx| {
                            state_toggle.borrow_mut().set_file_selected(
                                kind,
                                &path_toggle,
                                *checked,
                            );
                            shared_toggle.notify_host(cx);
                            window.refresh();
                        }),
                    ),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(px(10.0))
                        .text_color(muted)
                        .child(SharedString::from(size_label)),
                );
            // 已编进单元的标一下：同一个文件可能出现在「单元」里，「其他」池里没有
            if let Some(unit) = unit {
                row = row.child(
                    div()
                        .flex_none()
                        .px_1()
                        .rounded_sm()
                        .bg(theme.colors.muted)
                        .text_size(px(9.0))
                        .text_color(muted)
                        .child(SharedString::from(unit.clone())),
                );
            }
            list = list.child(row);
        }
        if matching.len() > shown {
            list = list.child(
                div()
                    .py_2()
                    .w_full()
                    .text_center()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(format!(
                        "还有 {} 个没列出来；用上面的搜索缩小范围",
                        matching.len() - shown
                    ))),
            );
        }
        body = body.child(list);
        body = body.child(
            div()
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(format!(
                    "已选 {selected} / {total} · 没勾的不读、不建表"
                ))),
        );
        body
    }
}

/// 打开「挑文件」：`kind` 那一组的逐文件勾选。
pub fn open_pick_files_dialog(
    shared: Shared,
    state: Rc<RefCell<Wizard>>,
    kind: GroupKind,
    window: &mut Window,
    cx: &mut App,
) {
    // 每次打开都从「不过滤」开始：上一次的词留到这一组只会让人以为文件少了
    state.borrow_mut().set_pick_query(None);
    let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜文件名或子目录…")));
    let shell = cx.new(|cx| {
        PickFilesShell::new(
            shared.clone(),
            state.clone(),
            kind,
            search.clone(),
            window,
            cx,
        )
    });
    // 打开即聚焦搜索框：文件多时不用先点一下
    let handle = search.read(cx).focus_handle(cx);
    window.open_dialog(cx, {
        let shell = shell.clone();
        let shared_footer = shared.clone();
        move |dialog, _window, _cx| {
            let shared_cancel = shared_footer.clone();
            let shared_done = shared_footer.clone();
            dialog
                .title(tr("挑文件"))
                .w(px(660.0))
                .child(shell.clone())
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("pick-files-cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(move |_, window, cx| {
                                    shared_cancel.notify_host(cx);
                                    window.close_dialog(cx);
                                }),
                        )
                        .child(
                            Button::new("pick-files-done")
                                .primary()
                                .label(tr("完成"))
                                .on_click(move |_, window, cx| {
                                    shared_done.notify_host(cx);
                                    window.close_dialog(cx);
                                }),
                        ),
                )
        }
    });
    window.focus(&handle, cx);
}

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
        let unit_input =
            current_unit.map(|(index, name)| unit_input(&unit_inputs, index, &name, window, cx));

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
                    group.selected_count()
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
        let button = if picked {
            button.secondary()
        } else {
            button.ghost()
        };
        row = row.child(
            button
                .label(SharedString::from(format!(
                    "{} · {}",
                    unit.name,
                    unit.files.len()
                )))
                .on_click(move |_, _window, cx| {
                    commit_unit_names(&state_click, &inputs_click, cx);
                    state_click
                        .borrow_mut()
                        .compose_set_tab(ComposeTab::Unit(index));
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
                            state_move.borrow_mut().compose_move_to_pool(index, &moved);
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
            .child(tr(
                "点 × 把文件移回「其他」；一个单元至少留 1 个文件，全移走等于删掉这个单元。",
            )),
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
        group.selected_count(),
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
    let input = cx.new(|cx| InputState::new(window, cx).default_value(name.to_string()));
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
