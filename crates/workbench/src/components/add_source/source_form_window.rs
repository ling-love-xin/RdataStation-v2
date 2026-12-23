//! 「源登记行」表单窗口：字段就是 `analysis_attach_sources` 的一行，下方实时预览 ATTACH。
//!
//! 口径（2026-12-21 用户拍板）：
//!
//! - **一个表单 = 登记表一行**：别名 / 显示名 / 类型 / 接入形态 / AS 前 / AS 后 /
//!   凭据 / 来源连接 / 启用位；不再是"长向导"，也不在行内改格子；
//! - 表单**下方是预览**：实时拼出这行真要执行的 `ATTACH …`，并把「别名被占 / 缺参数 /
//!   库文件挂凭据 / AS 后 JSON 不合法」这类问题当场列出来（保存前就能看见）；
//! - 新增与编辑是**同一张表单**（编辑多一个只读的「来源连接」，别名默认值 = 连接 id）；
//! - 真实窗口（不是 Dialog）：要一边对着登记行一边改参数，弹窗会锁住视野与焦点。
//!
//! 落库只走 `engine::persistence::attach_sources`（insert / update / validate），
//! 保存后由 `Shared::notify_host` 让主窗口与登记页各刷一次。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Root, Sizable as _};
use gpui_kit::*;
use shared::i18n::tr;
use workbench_shell::window_title::WindowTitleBar;

use crate::panels::Shared;

use engine::persistence::attach_sources::{AttachSourceRow, CONN_KINDS, DATA_TYPES};

const DEFAULT_WIDTH: f32 = 940.0;
const DEFAULT_HEIGHT: f32 = 680.0;

/// 打开「源登记行」表单。`edit_id` 有值 = 改这一行，`None` = 新增。
pub fn open_source_form(
    shared: Shared,
    edit_id: Option<String>,
    _window: &mut Window,
    cx: &mut App,
) {
    // 窗口名与窗口内标题同源：都是「源登记 · 编辑 / 新增」（render 里的 header 同一套判定）。
    let title = if edit_id.is_some() {
        tr("源登记 · 编辑")
    } else {
        tr("源登记 · 新增")
    };
    let mut options = workbench_shell::window_title::window_options(title);
    options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
        None,
        size(px(DEFAULT_WIDTH), px(DEFAULT_HEIGHT)),
        cx,
    )));

    let origin = shared.clone();
    let open = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| SourceFormWindow::new(origin.clone(), edit_id.clone(), window, cx));
        settings::SettingsService::apply_window_material(window, cx);
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |_cx| {
        if let Err(err) = open.await {
            eprintln!("[source-form] 打开源登记表单失败: {err}");
        }
    })
    .detach();
}

pub struct SourceFormWindow {
    view: WeakEntity<Self>,
    shared: Shared,
    /// 编辑时的原行（新增 = `None`）；`id` / `conn_id` / `created_at` 从它取
    base: Option<AttachSourceRow>,
    alias: Entity<InputState>,
    display: Entity<InputState>,
    data_type: Entity<InputState>,
    conn_kind: Entity<InputState>,
    before: Entity<InputState>,
    after: Entity<InputState>,
    /// 选中的凭据 id（`None` = 不挂）
    cred_id: Rc<RefCell<Option<String>>>,
    /// 凭据下拉的可选项（id, 显示名）
    creds: Vec<(String, String)>,
    /// 表单内的一句提示（保存失败的原文）
    note: Rc<RefCell<Option<String>>>,
    _subscriptions: Vec<Subscription>,
}

impl SourceFormWindow {
    fn new(
        shared: Shared,
        edit_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let base = edit_id.as_deref().and_then(|id| {
            shared
                .project_root()
                .and_then(|root| engine::persistence::analysis_sources::open_in_project(&root).ok())
                .and_then(|conn| engine::persistence::attach_sources::find(&conn, id).ok().flatten())
        });

        // 下拉里的凭据：读项目库（读不到就给空表，表单仍可用）
        let creds: Vec<(String, String)> = shared
            .project_root()
            .and_then(|root| engine::persistence::analysis_sources::open_in_project(&root).ok())
            .and_then(|conn| engine::persistence::credentials::list(&conn).ok())
            .map(|rows| {
                rows.into_iter()
                    .map(|cred| (cred.id, cred.display_name))
                    .collect()
            })
            .unwrap_or_default();

        let alias = cx.new(|cx| InputState::new(window, cx).placeholder(tr("别名（ASCII，ATTACH 后的名字）")));
        let display = cx.new(|cx| InputState::new(window, cx).placeholder(tr("显示名（面板上看到的；空 = 用别名）")));
        let data_type = cx.new(|cx| InputState::new(window, cx).placeholder(tr("类型")));
        let conn_kind = cx.new(|cx| InputState::new(window, cx).placeholder(tr("接入形态")));
        let before = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("AS 之前原文：路径 / DSN / 键值（如 host=… port=… user=…）"))
        });
        let after = cx.new(|cx| InputState::new(window, cx).placeholder(tr(r#"AS 之后选项 JSON，如 {"read_only":true}"#)));

        let (alias_seed, display_seed, type_seed, kind_seed, before_seed, after_seed) = match &base {
            Some(row) => (
                row.alias.clone(),
                row.display_name.clone(),
                row.data_type.clone(),
                row.conn_kind.clone(),
                row.attach_before.clone(),
                row.attach_after.clone(),
            ),
            None => (
                String::new(),
                String::new(),
                "duckdb".to_string(),
                "dbfile".to_string(),
                String::new(),
                "{}".to_string(),
            ),
        };
        for (input, value) in [
            (&alias, alias_seed),
            (&display, display_seed),
            (&data_type, type_seed),
            (&conn_kind, kind_seed),
            (&before, before_seed),
            (&after, after_seed),
        ] {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }

        // 预览要跟着输入走：每个输入框的 `Change` 都让本视图重画一次
        let mut subscriptions = Vec::new();
        for input in [&alias, &display, &data_type, &conn_kind, &before, &after] {
            subscriptions.push(cx.subscribe(input, |this: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
                let _ = this;
            }));
        }

        Self {
            view: cx.entity().downgrade(),
            shared,
            cred_id: Rc::new(RefCell::new(base.as_ref().and_then(|row| row.cred_id.clone()))),
            base,
            alias,
            display,
            data_type,
            conn_kind,
            before,
            after,
            creds,
            note: Rc::new(RefCell::new(None)),
            _subscriptions: subscriptions,
        }
    }

    /// 当前表单值 → 一行登记（不落库）
    fn draft_row(&self, cx: &App) -> AttachSourceRow {
        let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        match &self.base {
            Some(base) => {
                let mut row = base.clone();
                row.alias = read(&self.alias);
                row.display_name = read(&self.display);
                row.data_type = read(&self.data_type);
                row.conn_kind = read(&self.conn_kind);
                row.attach_before = read(&self.before);
                row.attach_after = {
                    let after = read(&self.after);
                    if after.is_empty() { "{}".to_string() } else { after }
                };
                row.cred_id = self.cred_id.borrow().clone();
                row
            }
            None => {
                let mut row = AttachSourceRow::draft(
                    engine::persistence::id_prefix::generate_pid("src"),
                    read(&self.alias),
                );
                row.display_name = read(&self.display);
                row.data_type = read(&self.data_type);
                row.conn_kind = read(&self.conn_kind);
                row.attach_before = read(&self.before);
                row.attach_after = {
                    let after = read(&self.after);
                    if after.is_empty() { "{}".to_string() } else { after }
                };
                row.cred_id = self.cred_id.borrow().clone();
                row
            }
        }
    }

    fn cred_label(&self) -> String {
        self.cred_id
            .borrow()
            .as_deref()
            .and_then(|id| self.creds.iter().find(|(cid, _)| cid == id))
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| tr("不挂凭据").to_string())
    }

    /// 预览：这行真要执行的 `ATTACH …` + 一组问题（保存前就能看见）
    fn preview(&self, row: &AttachSourceRow) -> (String, Vec<String>) {
        let mut problems = Vec::new();

        if row.alias.trim().is_empty() {
            problems.push(tr("别名不能为空").to_string());
        } else if !row
            .alias
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            problems.push(tr("别名只能用字母、数字、下划线").to_string());
        }
        if !DATA_TYPES.contains(&row.data_type.as_str()) {
            problems.push(format!("类型只能是 {}", DATA_TYPES.join(" / ")));
        }
        if !CONN_KINDS.contains(&row.conn_kind.as_str()) {
            problems.push(format!("接入形态只能是 {}", CONN_KINDS.join(" / ")));
        }
        if row.conn_kind == "dbfile" && row.cred_id.is_some() {
            problems.push(tr("库文件源不能挂凭据（路径本身就够）").to_string());
        }
        if row.conn_kind == "conn" && row.attach_before.trim().is_empty() && row.cred_id.is_none() {
            problems.push(tr("连接既没写参数、也没挂凭据——挂上去会是空连接").to_string());
        }

        // 别名占用：库里别处已有的（排除自己这行）
        if let Some(root) = self.shared.project_root() {
            if let Ok(conn) = engine::persistence::analysis_sources::open_in_project(&root) {
                if let Ok(taken) =
                    engine::persistence::attach_sources::taken_aliases(&conn, Some(&row.id))
                {
                    if taken
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(row.alias.trim()))
                    {
                        problems.push(format!("别名 {} 已被占", row.alias.trim()));
                    }
                }
            }
        }

        let sql = match engine::duckdb::federation::attachment::AttachSpec::new(
            row.alias.trim(),
            row.data_type.trim(),
            row.conn_kind.trim(),
            row.attach_before.trim(),
            &row.attach_after,
        ) {
            Ok(spec) => match engine::duckdb::federation::attachment::build(&spec) {
                Ok(sql) => sql,
                Err(reason) => {
                    problems.push(reason.clone());
                    format!("-- 拼不出 ATTACH：{reason}")
                }
            },
            Err(reason) => {
                problems.push(reason.clone());
                format!("-- 拼不出 ATTACH：{reason}")
            }
        };
        (sql, problems)
    }

    fn save(&self, window: &mut Window, cx: &mut App) {
        let row = self.draft_row(cx);
        let result = (|| -> Result<String, String> {
            let root = self
                .shared
                .project_root()
                .ok_or_else(|| "还没有打开项目：登记不落在任何项目里".to_string())?;
            let conn = engine::persistence::analysis_sources::open_in_project(&root)
                .map_err(|error| format!("打开项目库失败：{error}"))?;
            let taken = engine::persistence::attach_sources::taken_aliases(&conn, Some(&row.id))
                .map_err(|error| format!("读别名失败：{error}"))?;
            engine::persistence::attach_sources::validate(&row, &taken)?;
            let editing = self.base.is_some();
            // 改名（别名变了）＝ 依赖旧别名的配方重放不出：先取影响面，下面拼进回执
            let renamed_from = self
                .base
                .as_ref()
                .map(|base| base.alias.clone())
                .filter(|old| !old.eq_ignore_ascii_case(&row.alias));
            if editing {
                let hit = engine::persistence::attach_sources::update(&conn, &row)
                    .map_err(|error| format!("写登记失败：{error}"))?;
                if !hit {
                    return Err("这一行已经不在了（可能刚被删）".to_string());
                }
            } else {
                engine::persistence::attach_sources::insert(&conn, &row)
                    .map_err(|error| format!("写登记失败：{error}"))?;
            }
            let dependents = renamed_from
                .as_deref()
                .map(|old| {
                    crate::components::data_objects_load::catalog_dependents(&self.shared, old)
                })
                .unwrap_or_default();
            Ok(if editing {
                let message = format!("已更新登记：{}", row.alias);
                if dependents.is_empty() {
                    message
                } else {
                    crate::components::data_objects_load::impact_line(
                        &format!("{message}（配方里的旧别名不会自动改）"),
                        &dependents,
                    )
                }
            } else {
                format!("已登记：{}（要真挂上，在源层点挂载）", row.alias)
            })
        })();

        match result {
            Ok(message) => {
                self.shared.say(message, cx);
                self.shared.notify_host(cx);
                window.remove_window();
            }
            Err(reason) => {
                *self.note.borrow_mut() = Some(reason);
                if let Some(view) = self.view.upgrade() {
                    view.update(cx, |_, cx| cx.notify());
                }
            }
        }
    }
}

impl Render for SourceFormWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted = theme.colors.muted_foreground;
        let row = self.draft_row(cx);
        let (sql, problems) = self.preview(&row);

        let label = |text: &'static str| {
            div()
                .text_xs()
                .text_color(muted)
                .child(tr(text))
        };

        let type_pick = {
            let input = self.data_type.clone();
            Button::new("src-form-type")
                .ghost()
                .small()
                .dropdown_caret(true)
                .label(tr("选类型"))
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu;
                    for data_type in DATA_TYPES {
                        let input = input.clone();
                        menu = menu.item(PopupMenuItem::new(data_type).on_click(
                            move |_, window, cx| {
                                input.update(cx, |state, cx| state.set_value(data_type, window, cx));
                            },
                        ));
                    }
                    menu
                })
        };
        let kind_pick = {
            let input = self.conn_kind.clone();
            Button::new("src-form-kind")
                .ghost()
                .small()
                .dropdown_caret(true)
                .label(tr("选接入形态"))
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu;
                    for kind in CONN_KINDS {
                        let input = input.clone();
                        let text = if kind == "dbfile" {
                            "库文件（sqlite / duckdb 文件）"
                        } else {
                            "连接（postgres / mysql / oracle …）"
                        };
                        menu = menu.item(PopupMenuItem::new(text).on_click(
                            move |_, window, cx| {
                                input.update(cx, |state, cx| state.set_value(kind, window, cx));
                            },
                        ));
                    }
                    menu
                })
        };
        let cred_pick = {
            let selection = self.cred_id.clone();
            let creds = self.creds.clone();
            let icon = self.view.clone();
            Button::new("src-form-cred")
                .ghost()
                .small()
                .dropdown_caret(true)
                .label(tr("选择凭据"))
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu;
                    {
                        let selection = selection.clone();
                        let icon = icon.clone();
                        menu = menu.item(
                            PopupMenuItem::new(tr("不挂凭据")).on_click(move |_, _, cx| {
                                *selection.borrow_mut() = None;
                                let _ = icon.update(cx, |_, cx| cx.notify());
                            }),
                        );
                    }
                    for (id, name) in &creds {
                        let selection = selection.clone();
                        let icon = icon.clone();
                        let id = id.clone();
                        let name = name.clone();
                        menu = menu.item(
                            PopupMenuItem::new(SharedString::from(name)).on_click(
                                move |_, _, cx| {
                                    *selection.borrow_mut() = Some(id.clone());
                                    let _ = icon.update(cx, |_, cx| cx.notify());
                                },
                            ),
                        );
                    }
                    menu
                })
        };

        let form = div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(label("别名").child(Input::new(&self.alias).small()))
            .child(label("显示名").child(Input::new(&self.display).small()))
            .child(
                label("类型")
                    .child(
                        div()
                            .h_flex()
                            .w_full()
                            .gap_1()
                            .child(div().flex_1().min_w(px(0.0)).child(Input::new(&self.data_type).small()))
                            .child(type_pick),
                    ),
            )
            .child(
                label("接入形态")
                    .child(
                        div()
                            .h_flex()
                            .w_full()
                            .gap_1()
                            .child(div().flex_1().min_w(px(0.0)).child(Input::new(&self.conn_kind).small()))
                            .child(kind_pick),
                    ),
            )
            .child(label("AS 之前（原文）").child(Input::new(&self.before).small()))
            .child(label("AS 之后（选项 JSON）").child(Input::new(&self.after).small()))
            .child(
                label("凭据")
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
                                    .text_xs()
                                    .child(SharedString::from(self.cred_label())),
                            )
                            .child(cred_pick),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("口令只以 pwd 存在 keys_enc；挂载时现拼临时 secret，不落库")),
                    ),
            )
            .child(
                label("来源连接（只读）").child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(SharedString::from(
                            row.conn_id
                                .clone()
                                .unwrap_or_else(|| tr("（手写行：没有连接记录）").to_string()),
                        )),
                ),
            )
            .child(
                label("启用").child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(SharedString::from(if row.enabled {
                            tr("启用：进项目时自动挂载").to_string()
                        } else {
                            tr("停用：登记保留，不自动挂").to_string()
                        })),
                ),
            );

        let mut problems_el = div().v_flex().w_full().gap_1();
        if problems.is_empty() {
            problems_el = problems_el.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.success)
                    .child(tr("没有明显问题：保存即可")),
            );
        }
        for problem in &problems {
            problems_el = problems_el.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.danger)
                    .child(SharedString::from(problem.clone())),
            );
        }

        let preview_panel = div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("预览（这行真要执行的 SQL）")),
            )
            .child(
                div()
                    .id("src-form-preview")
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.list)
                    .overflow_y_scrollbar()
                    .text_xs()
                    .text_color(theme.colors.foreground)
                    .child(SharedString::from(sql)),
            )
            .child(problems_el);

        let footer = div()
            .h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(theme.colors.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.colors.danger)
                    .child(SharedString::from(
                        self.note.borrow().clone().unwrap_or_default(),
                    )),
            )
            .child(
                Button::new("src-form-cancel")
                    .small()
                    .ghost()
                    .label(tr("取消"))
                    .on_click(|_, window, _cx| window.remove_window()),
            )
            .child({
                // 保存回调是 `Fn`：视图句柄与输入都先克隆出去，进回调再借
                let view = self.view.clone();
                Button::new("src-form-save")
                    .small()
                    .primary()
                    .label(tr("保存"))
                    .on_click(move |_, window, cx| {
                        if let Some(view) = view.upgrade() {
                            view.update(cx, |this, cx| this.save(window, cx));
                        }
                    })
            });

        div()
            .size_full()
            .v_flex()
            .bg(theme.colors.background)
            .text_color(theme.colors.foreground)
            .child(
                WindowTitleBar::new(if self.base.is_some() {
                    tr("源登记 · 编辑")
                } else {
                    tr("源登记 · 新增")
                })
                .icon(IconName::Database)
                .subtitle(tr("一行 = 一条 ATTACH：面板源层的每个节点就是这一行")),
            )
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .px_4()
                    .py_3()
                    .child(
                        div()
                            .h_flex()
                            .w_full()
                            .flex_1()
                            .min_h(px(0.0))
                            .gap_4()
                            .child(
                                div()
                                    .id("src-form-fields")
                                    .v_flex()
                                    .w(rems(26.0))
                                    .flex_none()
                                    .min_h_0()
                                    .overflow_y_scrollbar()
                                    .child(form),
                            )
                            .child(preview_panel),
                    ),
            )
            .child(footer)
    }
}
