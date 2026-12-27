//! 加源窗口「登记」页的渲染（两个 tab：源登记 / 凭据）
//!
//! 版式口径（用户 2026-12-20 的两条硬要求）：
//!
//! 1. **表 / 列 / 参数三栏等高**，装不下就滚动 —— 所以整页是
//!    `列头（固定高）+ 行区（flex_1 + min_h_0 + overflow_y_scrollbar）`，
//!    列宽一律用 `COL_*` 常量，表头与行共用同一组宽度，不会各长各的；
//! 2. **下面是消息显示区，不是一条小横条** —— `MSG_H` 高的独立区块，
//!    倒序显示最近的消息，自己滚动。
//!
//! 渲染是纯读：只读 [`RegistryModel`]，动作全部通过 [`RegistryActions`] 交回宿主
//! （宿主负责落库 / 开表单弹窗 / 触发重挂）。

use std::rc::Rc;

use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::toolbar::{Toolbar, ToolbarGroup};
use gpui_kit::component::{Sizable as _, Theme};
use gpui_kit::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Styled as _,
    Window, div, px, rems,
};
use shared::i18n::tr;

use super::registry_model::{RegTab, RegistryModel};
use engine::duckdb::federation::replay::RowState;

// 列宽（表头与行共用；单位 rem，基准是主题字号）。改一处两边一起变，不允许各写各的。
const COL_ALIAS: f32 = 11.0;
const COL_TYPE: f32 = 6.5;
const COL_KIND: f32 = 5.5;
const COL_CRED: f32 = 9.5;
const COL_STATE: f32 = 7.0;
const COL_ACTIONS: f32 = 11.0;

/// 消息区高度：用户口径"不要一条小横条"，固定给到能看四五行。
const MSG_H: f32 = 112.0;

/// 宿主回调集合（渲染层不做事，只把动作转出去）。
#[derive(Clone)]
pub struct RegistryActions {
    pub on_tab: Rc<dyn Fn(RegTab, &mut Window, &mut App)>,
    /// 「增加源」：宿主开登记行表单窗口（一行 = 一条 ATTACH）
    pub on_add_source: Rc<dyn Fn(&mut Window, &mut App)>,
    /// 「增加文件源」：宿主开文件登记行表单窗口
    pub on_add_file: Rc<dyn Fn(&mut Window, &mut App)>,
    /// 「增加秘密」：宿主开凭据表单窗口
    pub on_add_cred: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_edit_source: Rc<dyn Fn(&str, &mut Window, &mut App)>,
    pub on_toggle_source: Rc<dyn Fn(&str, bool, &mut Window, &mut App)>,
    pub on_delete_source: Rc<dyn Fn(&str, &mut Window, &mut App)>,
    /// 手挂 / 手卸：登记表不用等重新进项目，当场 ATTACH / DETACH
    pub on_mount_source: Rc<dyn Fn(&str, &mut Window, &mut App)>,
    pub on_unmount_source: Rc<dyn Fn(&str, &mut Window, &mut App)>,
    pub on_edit_file: Rc<dyn Fn(&str, &mut Window, &mut App)>,
    pub on_delete_file: Rc<dyn Fn(&str, &mut Window, &mut App)>,
    pub on_edit_cred: Rc<dyn Fn(&str, &mut Window, &mut App)>,
    pub on_delete_cred: Rc<dyn Fn(&str, &mut Window, &mut App)>,
    /// 表源：按配方重跑（表不在时的唯一出路）
    pub on_reload_table: Rc<dyn Fn(&str, &mut Window, &mut App)>,
    /// 表源：改名（库里 `ALTER … RENAME` + 记录同步换名）
    pub on_rename_table: Rc<dyn Fn(&str, &mut Window, &mut App)>,
    /// 表源：删除（DROP + 销记录，同一条动作）
    pub on_delete_table: Rc<dyn Fn(&str, &mut Window, &mut App)>,
}

fn cell_text(text: impl Into<SharedString>, theme: &Theme, width: Option<f32>) -> impl IntoElement {
    let mut el = div()
        .text_xs()
        .text_color(theme.colors.foreground)
        .overflow_hidden()
        .text_ellipsis()
        .child(text.into());
    if let Some(width) = width {
        el = el.w(rems(width)).flex_none();
    }
    el
}

fn head_text(text: &'static str, theme: &Theme, width: Option<f32>) -> impl IntoElement {
    let mut el = div()
        .text_xs()
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_color(theme.colors.muted_foreground)
        .child(tr(text));
    if let Some(width) = width {
        el = el.w(rems(width)).flex_none();
    }
    el
}

/// 状态标签：就绪不画（空串），其余按语义取色。
fn state_tag(state: &RowState) -> Option<Tag> {
    let label = state.label();
    if label.is_empty() {
        return None;
    }
    let tag = match state {
        RowState::Ready => return None,
        RowState::Disabled => Tag::secondary(),
        RowState::NeedRemark | RowState::NoParams => Tag::warning(),
        RowState::MissingAlias
        | RowState::MissingType
        | RowState::MissingFile
        | RowState::MissingCred => Tag::danger(),
        RowState::BadAlias(_) | RowState::DuplicateAlias => Tag::danger(),
    };
    Some(
        tag.small()
            .rounded_full()
            .child(SharedString::from(label.to_string())),
    )
}

/// 一页：工具条（增加源 / 增加秘密）+ 两个 tab + 表 + 消息区。
pub fn registry_page(
    model: &RegistryModel,
    theme: &Theme,
    actions: RegistryActions,
) -> impl IntoElement {
    let tab = model.tab;
    let add_source = actions.clone();
    let add_file = actions.clone();
    let add_cred = actions.clone();
    let tab_click = actions.clone();

    // 工具条：当前 tab 的主按钮（`ToolbarGroup` 要求 `Sizable`，所以每个 tab 各建一条）
    let tools = match tab {
        RegTab::Sources => Toolbar::new("add-source-registry-tools").child(
            ToolbarGroup::new("add-source-registry-tools-group").child(
                Button::new("reg-add-source")
                    .small()
                    .label(tr("增加源"))
                    .on_click(move |_event, window, cx| (add_source.on_add_source)(window, cx)),
            ),
        ),
        RegTab::Files => Toolbar::new("add-source-registry-tools").child(
            ToolbarGroup::new("add-source-registry-tools-group").child(
                Button::new("reg-add-file")
                    .small()
                    .label(tr("增加文件源"))
                    .on_click(move |_event, window, cx| (add_file.on_add_file)(window, cx)),
            ),
        ),
        // 表 tab 没有「增加」：表源只能由「用户确认落表」产生（配方 = 那句 SQL），
        // 不让人在设置里凭空补一条没有数据的记录。
        RegTab::Tables => Toolbar::new("add-source-registry-tools"),
        RegTab::Creds => Toolbar::new("add-source-registry-tools").child(
            ToolbarGroup::new("add-source-registry-tools-group").child(
                Button::new("reg-add-cred")
                    .small()
                    .label(tr("增加秘密"))
                    .on_click(move |_event, window, cx| (add_cred.on_add_cred)(window, cx)),
            ),
        ),
        RegTab::Cloud => Toolbar::new("add-source-registry-tools"),
    };

    let tabs = TabBar::new("add-source-registry-tabs")
        .underline()
        .selected_index(tab.index())
        .on_click(move |&index, window, cx| {
            (tab_click.on_tab)(RegTab::from_index(index), window, cx);
        })
        .child(Tab::new().label(format!("源（{}）", model.rows().len())))
        .child(Tab::new().label(format!("表（{}）", model.tables().len())))
        .child(Tab::new().label(format!("文件（{}）", model.files().len())))
        .child(Tab::new().label(tr("云")))
        .child(Tab::new().label(format!("秘密（{}）", model.creds().len())));

    let body = match tab {
        RegTab::Sources => sources_table(model, theme, actions).into_any_element(),
        RegTab::Tables => tables_table(model, theme, actions).into_any_element(),
        RegTab::Files => files_table(model, theme, actions).into_any_element(),
        RegTab::Cloud => cloud_placeholder(theme).into_any_element(),
        RegTab::Creds => creds_table(model, theme, actions).into_any_element(),
    };

    div()
        .v_flex()
        .w_full()
        .h_full()
        .min_h_0()
        .gap_2()
        .child(tools)
        .child(tabs)
        // 行区自己拥有滚动（表头固定在它上面，跟着一起横向走）
        .child(body)
        .child(message_area(model, theme))
}

fn message_area(model: &RegistryModel, theme: &Theme) -> impl IntoElement {
    let mut list = div().v_flex().w_full().gap_0p5();
    if model.messages.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("挂载、保存、拒绝的原因都会写在这里。")),
        );
    } else {
        // 最新在上：消息区不是小横条，能翻历史
        for message in model.messages.iter().rev().take(60) {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.foreground)
                    .child(SharedString::from(message.clone())),
            );
        }
    }
    div()
        .v_flex()
        .w_full()
        .h(px(MSG_H))
        .flex_none()
        .gap_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.list)
        .child(
            div()
                .text_xs()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(theme.colors.muted_foreground)
                .child(tr("消息")),
        )
        .child(
            div()
                .id("add-source-registry-messages")
                .v_flex()
                .w_full()
                .flex_1()
                .min_h_0()
                .gap_0p5()
                .overflow_y_scrollbar()
                .child(list),
        )
}

fn empty_block(title: &'static str, hint: &'static str) -> impl IntoElement {
    Empty::new().header(
        EmptyHeader::new()
            .media(EmptyMedia::new())
            .title(EmptyTitle::new().child(tr(title)))
            .description(EmptyDescription::new().child(tr(hint))),
    )
}

fn sources_table(
    model: &RegistryModel,
    theme: &Theme,
    actions: RegistryActions,
) -> impl IntoElement {
    let views = model.source_views();
    let head = div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(theme.colors.border)
        .child(head_text("别名", theme, Some(COL_ALIAS)))
        .child(head_text("类型", theme, Some(COL_TYPE)))
        .child(head_text("接入", theme, Some(COL_KIND)))
        .child(head_text("ATTACH 前（原文）", theme, None))
        .child(head_text("凭据", theme, Some(COL_CRED)))
        .child(head_text("状态", theme, Some(COL_STATE)))
        .child(head_text("操作", theme, Some(COL_ACTIONS)));

    let mut rows = div().v_flex().w_full().gap_1().p_1();
    if views.is_empty() {
        rows = rows.child(empty_block(
            "还没有登记任何源",
            "点上面的「增加源」登记一行：一行 = 一条 ATTACH 原文",
        ));
    }
    for view in views {
        let id = view.row.id.clone();
        let alias = view.row.alias.clone();
        let enabled = view.row.enabled;

        let actions_edit = actions.clone();
        let actions_delete = actions.clone();
        let actions_toggle = actions.clone();
        let (id_e, id_d, id_t) = (id.clone(), id.clone(), id.clone());
        let mounted = view.mounted;
        let can_mount = view.state == RowState::Ready || view.state == RowState::NeedRemark;

        let mount_button = if mounted {
            let actions = actions.clone();
            let id = id.clone();
            Button::new(SharedString::from(format!("reg-unmount-{id}")))
                .xsmall()
                .label(tr("卸载"))
                .on_click(move |_event, window, cx| (actions.on_unmount_source)(&id, window, cx))
        } else {
            let actions = actions.clone();
            let id = id.clone();
            Button::new(SharedString::from(format!("reg-mount-{id}")))
                .xsmall()
                .label(tr("挂载"))
                .disabled(!can_mount)
                .on_click(move |_event, window, cx| (actions.on_mount_source)(&id, window, cx))
        };

        let mut ops = div()
            .h_flex()
            .w(rems(COL_ACTIONS))
            .flex_none()
            .gap_1()
            .items_center()
            .child(mount_button)
            .child(
                Button::new(SharedString::from(format!("reg-edit-{id}")))
                    .xsmall()
                    .ghost()
                    .label(tr("修改"))
                    .on_click(move |_event, window, cx| {
                        (actions_edit.on_edit_source)(&id_e, window, cx)
                    }),
            );
        ops = ops.child(
            Button::new(SharedString::from(format!("reg-toggle-{id}")))
                .xsmall()
                .ghost()
                .label(if enabled { tr("停用") } else { tr("启用") })
                .on_click(move |_event, window, cx| {
                    (actions_toggle.on_toggle_source)(&id_t, !enabled, window, cx)
                }),
        );
        ops = ops.child(
            Button::new(SharedString::from(format!("reg-del-{id}")))
                .xsmall()
                .ghost()
                .label(tr("删除"))
                .on_click(move |_event, window, cx| {
                    (actions_delete.on_delete_source)(&id_d, window, cx)
                }),
        );

        let mut row = div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(if enabled {
                theme.colors.background
            } else {
                theme.colors.list
            })
            .child(cell_text(alias, theme, Some(COL_ALIAS)))
            .child(cell_text(view.row.data_type.clone(), theme, Some(COL_TYPE)))
            .child(cell_text(
                if view.row.conn_kind == "dbfile" {
                    tr("库文件")
                } else {
                    tr("连接")
                },
                theme,
                Some(COL_KIND),
            ))
            .child(div().flex_1().min_w_0().child(cell_text(
                view.row.attach_before.clone(),
                theme,
                None,
            )));
        row = row.child(cell_text(
            view.cred_label
                .clone()
                .unwrap_or_else(|| tr("不挂凭据").to_string()),
            theme,
            Some(COL_CRED),
        ));
        row = row.child(match state_tag(&view.state) {
            Some(tag) => div()
                .w(rems(COL_STATE))
                .flex_none()
                .child(tag)
                .into_any_element(),
            None => div()
                .w(rems(COL_STATE))
                .flex_none()
                .text_xs()
                .text_color(theme.colors.success)
                .child(tr("就绪"))
                .into_any_element(),
        });
        row = row.child(ops);
        rows = rows.child(row);
    }

    div()
        .v_flex()
        .w_full()
        .flex_1()
        .min_h_0()
        .rounded_md()
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.list)
        .child(head)
        .child(
            div()
                .id("add-source-registry-sources")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(rows),
        )
}

/// 云 tab：暂无表（会话里存在的云凭据按 scope 自动命中，不挂任何源）。
fn cloud_placeholder(theme: &Theme) -> impl IntoElement {
    div()
        .v_flex()
        .w_full()
        .flex_1()
        .min_h_0()
        .rounded_md()
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.list)
        .child(div().flex_1().min_h_0().p_4().child(empty_block(
            "云：等待后期实现",
            "云凭据按 scope 在会话里自动命中，本面板暂不登记云源；云凭据本身在「秘密」tab 维护。",
        )))
}

/// 文件源表：一行 = `analysis_file_sources` 一行（一个 `src_<slug>` schema 的来源）。
fn files_table(model: &RegistryModel, theme: &Theme, actions: RegistryActions) -> impl IntoElement {
    let files = model.files();
    let head = div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(theme.colors.border)
        .child(head_text("显示名", theme, Some(COL_ALIAS)))
        .child(head_text("schema", theme, Some(COL_ALIAS)))
        .child(head_text("根路径", theme, None))
        .child(head_text("产物数", theme, Some(COL_TYPE)))
        .child(head_text("操作", theme, Some(COL_ACTIONS)));

    let mut rows = div().v_flex().w_full().gap_1().p_1();
    if files.is_empty() {
        rows = rows.child(empty_block(
            "还没有文件源",
            "点上面的「增加文件源」登记一行：选根路径 → 一个 src_<slug> schema",
        ));
    }
    for file in files {
        let id = file.id.clone();
        let (id_e, id_d) = (id.clone(), id.clone());
        let actions_edit = actions.clone();
        let actions_delete = actions.clone();
        let roots = if file.roots.is_empty() {
            tr("（空：没有根路径）").to_string()
        } else {
            file.roots.join(" · ")
        };
        let ops = div()
            .h_flex()
            .w(rems(COL_ACTIONS))
            .flex_none()
            .gap_1()
            .items_center()
            .child(
                Button::new(SharedString::from(format!("reg-file-edit-{id}")))
                    .xsmall()
                    .ghost()
                    .label(tr("修改"))
                    .on_click(move |_event, window, cx| {
                        (actions_edit.on_edit_file)(&id_e, window, cx)
                    }),
            )
            .child(
                Button::new(SharedString::from(format!("reg-file-del-{id}")))
                    .xsmall()
                    .ghost()
                    .label(tr("删除"))
                    .on_click(move |_event, window, cx| {
                        (actions_delete.on_delete_file)(&id_d, window, cx)
                    }),
            );

        rows = rows.child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(theme.colors.background)
                .child(cell_text(file.display_name.clone(), theme, Some(COL_ALIAS)))
                .child(cell_text(file.schema_name.clone(), theme, Some(COL_ALIAS)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(cell_text(roots, theme, None)),
                )
                .child(cell_text(
                    file.table_count.to_string(),
                    theme,
                    Some(COL_TYPE),
                ))
                .child(ops),
        );
    }

    div()
        .v_flex()
        .w_full()
        .flex_1()
        .min_h_0()
        .rounded_md()
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.list)
        .child(head)
        .child(
            div()
                .id("add-source-registry-files")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(rows),
        )
}

/// 表源（`analysis_table_sources`）逐行：名字 / 注释 / 类型 / 状态 / 上次错误 / 操作。
///
/// 与表层同一个口径：一条记录一行，表在不在只由 DuckDB 判；表不在时改名无从下手
/// （库里没有这个名字可 `ALTER`），所以只留「重新加载」与「删除」。
fn tables_table(
    model: &RegistryModel,
    theme: &Theme,
    actions: RegistryActions,
) -> impl IntoElement {
    let views = model.table_views();
    let head = div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(theme.colors.border)
        .child(head_text("表名", theme, Some(COL_ALIAS)))
        .child(head_text("注释", theme, None))
        .child(head_text("类型", theme, Some(COL_TYPE)))
        .child(head_text("状态", theme, Some(COL_STATE)))
        .child(head_text("上次错误", theme, Some(COL_ALIAS)))
        .child(head_text("操作", theme, Some(COL_ACTIONS)));

    let mut rows = div().v_flex().w_full().gap_1().p_1();
    if views.is_empty() {
        rows = rows.child(empty_block(
            "还没有表源",
            "表源只能由「用户确认落表」产生：查询结果落进 memory.rds_tmp 时才登记一行配方",
        ));
    }
    for view in views {
        let name = view.row.table_name.clone();
        let (name_reload, name_rename, name_delete) = (name.clone(), name.clone(), name.clone());
        let actions_reload = actions.clone();
        let actions_rename = actions.clone();
        let actions_delete = actions.clone();
        let mounted = view.mounted;
        let note = if view.row.comment.trim().is_empty() {
            "（无）".to_string()
        } else {
            view.row.comment.clone()
        };
        let last_error = view
            .row
            .last_error
            .clone()
            .unwrap_or_else(|| "—".to_string());
        let state_tag = if mounted {
            Tag::secondary()
                .small()
                .rounded_full()
                .child(SharedString::from(tr("已加载")))
        } else if view.row.last_error.is_some() {
            Tag::danger()
                .small()
                .rounded_full()
                .child(SharedString::from(tr("加载失败")))
        } else {
            Tag::warning()
                .small()
                .rounded_full()
                .child(SharedString::from(tr("未加载")))
        };

        let ops = div()
            .h_flex()
            .w(rems(COL_ACTIONS))
            .flex_none()
            .gap_1()
            .items_center()
            .child(
                Button::new(SharedString::from(format!("reg-table-reload-{name}")))
                    .xsmall()
                    .ghost()
                    .label(tr("重新加载"))
                    .on_click(move |_event, window, cx| {
                        (actions_reload.on_reload_table)(&name_reload, window, cx)
                    }),
            )
            .child(
                Button::new(SharedString::from(format!("reg-table-rename-{name}")))
                    .xsmall()
                    .ghost()
                    .label(tr("改名"))
                    .disabled(!mounted)
                    .on_click(move |_event, window, cx| {
                        (actions_rename.on_rename_table)(&name_rename, window, cx)
                    }),
            )
            .child(
                Button::new(SharedString::from(format!("reg-table-del-{name}")))
                    .xsmall()
                    .ghost()
                    .label(tr("删除"))
                    .on_click(move |_event, window, cx| {
                        (actions_delete.on_delete_table)(&name_delete, window, cx)
                    }),
            );

        rows = rows.child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(theme.colors.background)
                .child(cell_text(name, theme, Some(COL_ALIAS)))
                .child(div().flex_1().min_w_0().child(cell_text(note, theme, None)))
                .child(cell_text(view.row.kind.label(), theme, Some(COL_TYPE)))
                .child(div().w(rems(COL_STATE)).flex_none().child(state_tag))
                .child(cell_text(last_error, theme, Some(COL_ALIAS)))
                .child(ops),
        );
    }

    div()
        .v_flex()
        .w_full()
        .flex_1()
        .min_h_0()
        .rounded_md()
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.list)
        .child(head)
        .child(
            div()
                .id("add-source-registry-tables")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(rows),
        )
}

/// 凭据表：**单独给「密钥」窗口复用**（数据对象面板工具栏那颗按钮）。
///
/// 表格形态只有这一份：登记页的「凭据」tab 与独立窗口画的是同一张表，
/// 改了一处两处都变（别在窗口里再手搓一张"长得差不多"的表）。
pub fn creds_table(
    model: &RegistryModel,
    theme: &Theme,
    actions: RegistryActions,
) -> impl IntoElement {
    let views = model.cred_views();
    let head = div()
        .h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(theme.colors.border)
        .child(head_text("名称", theme, Some(COL_ALIAS)))
        .child(head_text("类型", theme, Some(COL_TYPE)))
        .child(head_text("生效范围（scope）", theme, None))
        .child(head_text("被引用", theme, Some(COL_KIND)))
        .child(head_text("操作", theme, Some(COL_ACTIONS)));

    let mut rows = div().v_flex().w_full().gap_1().p_1();
    if views.is_empty() {
        rows = rows.child(empty_block(
            "还没有凭据",
            "数据库凭据给 ATTACH 用；云凭据按 scope 自动命中，不挂在任何源上",
        ));
    }
    for view in views {
        let id = view.cred.id.clone();
        let is_cloud = view.cred.is_cloud();
        let actions_edit = actions.clone();
        let actions_delete = actions.clone();
        let (id_e, id_d) = (id.clone(), id.clone());

        let ops = div()
            .h_flex()
            .w(rems(COL_ACTIONS))
            .flex_none()
            .gap_1()
            .items_center()
            .child(
                Button::new(SharedString::from(format!("reg-cred-edit-{id}")))
                    .xsmall()
                    .ghost()
                    .label(tr("修改"))
                    .on_click(move |_event, window, cx| {
                        (actions_edit.on_edit_cred)(&id_e, window, cx)
                    }),
            )
            .child(
                Button::new(SharedString::from(format!("reg-cred-del-{id}")))
                    .xsmall()
                    .ghost()
                    .label(tr("删除"))
                    .on_click(move |_event, window, cx| {
                        (actions_delete.on_delete_cred)(&id_d, window, cx)
                    }),
            );

        let refs = if is_cloud {
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("自动生效"))
        } else {
            div()
                .text_xs()
                .text_color(if view.refs > 0 {
                    theme.colors.foreground
                } else {
                    theme.colors.muted_foreground
                })
                .child(SharedString::from(format!("{} 个源", view.refs)))
        };

        let scope = view
            .cred
            .scope
            .clone()
            .filter(|scope| !scope.trim().is_empty())
            .unwrap_or_else(|| {
                if is_cloud {
                    tr("（必填）").to_string()
                } else {
                    tr("（按凭据名命中）").to_string()
                }
            });

        let row = div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(theme.colors.background)
            .child(cell_text(
                view.cred.display_name.clone(),
                theme,
                Some(COL_ALIAS),
            ))
            .child(cell_text(
                view.cred.secret_type.clone(),
                theme,
                Some(COL_TYPE),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(cell_text(scope, theme, None)),
            )
            .child(div().w(rems(COL_KIND)).flex_none().child(refs))
            .child(ops);
        rows = rows.child(row);
    }

    div()
        .v_flex()
        .w_full()
        .flex_1()
        .min_h_0()
        .rounded_md()
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.list)
        .child(head)
        .child(
            div()
                .id("add-source-registry-creds")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(rows),
        )
}
