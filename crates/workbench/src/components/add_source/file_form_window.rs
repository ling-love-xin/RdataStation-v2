//! 「文件登记行」表单窗口：字段就是 `analysis_file_sources` 的一行（显示名 / schema /
//! 根路径 / 选项），下方预览这一行建出来的 SQL（已有行直接显示库里的 `sql_text`）。
//!
//! 分工（与源登记同规则）：**这里只管这一行的元信息**。表是怎么扫出来的、SQL 是怎么生成的
//! 归文件源流水线（`services::file_source_jobs`）；改完根路径要重建，重建在文件层点「重建」。
//! 所以预览块把这一点写在明面上：别让人以为改完路径立刻就多出几张表。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Root, Sizable as _, TitleBar};
use gpui_kit::*;
use shared::i18n::tr;

use super::registry_model::RegistryModel;
use crate::panels::Shared;

const DEFAULT_WIDTH: f32 = 940.0;
const DEFAULT_HEIGHT: f32 = 680.0;

/// 打开「文件登记行」表单。`edit_id` 有值 = 改这一行。
pub fn open_file_form(
    shared: Shared,
    model: Rc<RefCell<RegistryModel>>,
    edit_id: Option<String>,
    _window: &mut Window,
    cx: &mut App,
) {
    let mut options = TitleBar::window_options();
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some(SharedString::from(match &edit_id {
            Some(_) => tr("编辑文件源").to_string(),
            None => tr("新增文件源").to_string(),
        }));
    }
    options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
        None,
        size(px(DEFAULT_WIDTH), px(DEFAULT_HEIGHT)),
        cx,
    )));

    let open = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| {
            FileFormWindow::new(shared.clone(), model.clone(), edit_id.clone(), window, cx)
        });
        settings::SettingsService::apply_window_material(window, cx);
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |_cx| {
        if let Err(err) = open.await {
            eprintln!("[file-form] 打开文件源表单失败: {err}");
        }
    })
    .detach();
}

/// 表单自己带一份登记模型（面板段头的 `+` 用：面板手上没有登记页的模型，
/// 而表单落库是自己直写 `analysis_file_sources`，不需要和谁共用模型）。
pub fn open_file_form_detached(
    shared: Shared,
    edit_id: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let model = Rc::new(RefCell::new(RegistryModel::new()));
    super::registry_host::load(&shared, &model);
    open_file_form(shared, model, edit_id, window, cx);
}

pub struct FileFormWindow {
    view: WeakEntity<Self>,
    shared: Shared,
    model: Rc<RefCell<RegistryModel>>,
    base: Option<engine::persistence::analysis_file_sources::FileSourceRow>,
    name: Entity<InputState>,
    schema: Entity<InputState>,
    roots: Entity<TextareaState>,
    options: Entity<TextareaState>,
    note: Rc<RefCell<Option<String>>>,
    _subscriptions: Vec<Subscription>,
}

impl FileFormWindow {
    fn new(
        shared: Shared,
        model: Rc<RefCell<RegistryModel>>,
        edit_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let base = edit_id
            .clone()
            .and_then(|id| model.borrow().file(&id).cloned())
            .or_else(|| edit_id.clone().and_then(|id| load_row(&shared, &id)));

        let name = cx.new(|cx| InputState::new(window, cx).placeholder(tr("显示名（文件层节点名）")));
        let schema = cx.new(|cx| InputState::new(window, cx).placeholder(tr("schema（ASCII，如 src_sales）")));
        let roots = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(tr("根路径，一行一条（目录或文件）"))
        });
        let options = cx.new(|cx| TextareaState::new(window, cx).placeholder(tr("选项 JSON，如 {\"recursive\":true}")));

        let (name_seed, schema_seed, roots_seed, options_seed) = match &base {
            Some(row) => (
                row.display_name.clone(),
                row.schema_name.clone(),
                row.roots.join("\n"),
                row.options_json.clone(),
            ),
            None => (String::new(), String::new(), String::new(), "{}".to_string()),
        };
        name.update(cx, |state, cx| state.set_value(name_seed, window, cx));
        schema.update(cx, |state, cx| state.set_value(schema_seed, window, cx));
        roots.update(cx, |state, cx| state.set_value(roots_seed, window, cx));
        options.update(cx, |state, cx| state.set_value(options_seed, window, cx));

        // `update` 不改 schema：编辑时锁住，避免"改了但不生效"这种假象

        let mut subscriptions = Vec::new();
        for input in [&name, &schema] {
            subscriptions.push(cx.subscribe(input, |_: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }));
        }
        Self {
            view: cx.entity().downgrade(),
            shared,
            model,
            base,
            name,
            schema,
            roots,
            options,
            note: Rc::new(RefCell::new(None)),
            _subscriptions: subscriptions,
        }
    }

    fn draft_row(&self, cx: &App) -> engine::persistence::analysis_file_sources::FileSourceRow {
        use engine::persistence::analysis_file_sources::FileSourceRow;

        let name = self.name.read(cx).value().trim().to_string();
        let schema = self.schema.read(cx).value().trim().to_ascii_lowercase();
        let roots: Vec<String> = self
            .roots
            .read(cx)
            .value()
            .lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect();
        let options = {
            let options = self.options.read(cx).value().trim().to_string();
            if options.is_empty() { "{}".to_string() } else { options }
        };

        match &self.base {
            Some(base) => {
                let mut row = base.clone();
                row.display_name = name;
                // 库里 `update` 不动 schema：这里也照抄原值
                row.schema_name = base.schema_name.clone();
                row.roots = roots;
                row.options_json = options;
                row
            }
            None => {
                let mut row = FileSourceRow::new(&name, &schema, roots, &options);
                row.id = engine::persistence::id_prefix::generate_pid("fsrc");
                row
            }
        }
    }

    fn save(&self, window: &mut Window, cx: &mut App) {
        let row = self.draft_row(cx);
        let mut model = self.model.borrow_mut();
        match model.put_file(row.clone()) {
            Ok(message) => {
                // 界面上过了，再直写库（两处同一批规则）；失败就把提示留在窗口里
                let written = (|| -> Result<(), String> {
                    let root = self
                        .shared
                        .project_root()
                        .ok_or_else(|| "还没有打开项目：登记不落在任何项目里".to_string())?;
                    let conn = engine::persistence::analysis_sources::open_in_project(&root)
                        .map_err(|error| format!("打开项目库失败：{error}"))?;
                    if self.base.is_some() {
                        // 三处各管一列：显示名/选项走 `update`，根路径走 `set_roots`，
                        // schema 建好后不改（要换 = 删了重登）
                        let hit = engine::persistence::analysis_file_sources::update(
                            &conn,
                            &row.id,
                            Some(row.display_name.as_str()),
                            Some(row.options_json.as_str()),
                            None,
                        )
                        .map_err(|error| format!("写文件源失败：{error}"))?;
                        let roots_hit = engine::persistence::analysis_file_sources::set_roots(
                            &conn,
                            &row.id,
                            &row.roots,
                        )
                        .map_err(|error| format!("写根路径失败：{error}"))?;
                        if !hit || !roots_hit {
                            return Err("这一行已经不在了（可能刚被删）".to_string());
                        }
                    } else {
                        engine::persistence::analysis_file_sources::insert(&conn, &row)
                            .map_err(|error| format!("写文件源失败：{error}"))?;
                    }
                    Ok(())
                })();
                match written {
                    Ok(()) => {
                        let message = format!("{message}：{}", row.display_name);
                        drop(model);
                        self.shared.say(message, cx);
                        self.shared.notify_host(cx);
                        window.remove_window();
                    }
                    Err(reason) => {
                        *self.note.borrow_mut() = Some(reason);
                        drop(model);
                        self.refresh(cx);
                    }
                }
            }
            Err(reason) => {
                *self.note.borrow_mut() = Some(reason);
                drop(model);
                self.refresh(cx);
            }
        }
    }

    /// 视图自己重画一次（`cx` 这里是 `App`，没有 `notify`）。
    fn refresh(&self, cx: &mut App) {
        if let Some(view) = self.view.upgrade() {
            view.update(cx, |_, cx| cx.notify());
        }
    }
}

fn load_row(
    shared: &Shared,
    id: &str,
) -> Option<engine::persistence::analysis_file_sources::FileSourceRow> {
    let root = shared.project_root()?;
    let conn = engine::persistence::analysis_sources::open_in_project(&root).ok()?;
    engine::persistence::analysis_file_sources::find(&conn, id)
        .ok()
        .flatten()
}

impl Render for FileFormWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted = theme.colors.muted_foreground;
        let editing = self.base.is_some();
        let row = self.draft_row(cx);

        let sql = if self.base.as_ref().map(|base| !base.sql_text.trim().is_empty()) == Some(true) {
            self.base
                .as_ref()
                .map(|base| base.sql_text.clone())
                .unwrap_or_default()
        } else {
            tr("（这一行还没有生成 SQL：保存后在文件层点「重建」才会扫描根路径并建表）").to_string()
        };

        let label = |text: &'static str| div().text_xs().text_color(muted).child(tr(text));

        let form = div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(label("显示名").child(Input::new(&self.name).small()))
            .child(
                label("schema").child(
                    div()
                        .v_flex()
                        .gap_1()
                        .child(Input::new(&self.schema).small().disabled(editing))
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(tr("一个文件源 = 一个 src_<slug> schema；建好后不改（要换就重建）")),
                        ),
                ),
            )
            .child(
                label("根路径").child(
                    div()
                        .v_flex()
                        .gap_1()
                        .child(Textarea::new(&self.roots).h(px(96.0)))
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(tr("一行一条：目录会按类型分组，文件直接成一个视图")),
                        ),
                ),
            )
            .child(label("选项 JSON").child(Textarea::new(&self.options).h(px(72.0))));

        let preview = div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("预览（这一行建出来的 SQL）")),
            )
            .child(
                div()
                    .id("file-form-preview")
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.list)
                    .overflow_y_scrollbar()
                    .text_xs()
                    .child(SharedString::from(sql)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(format!(
                        "根路径 {} 条 · 产物 {} 张表",
                        row.roots.len(),
                        row.table_count
                    ))),
            );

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
                Button::new("file-form-cancel")
                    .small()
                    .ghost()
                    .label(tr("取消"))
                    .on_click(|_, window, _cx| window.remove_window()),
            )
            .child({
                let view = self.view.clone();
                Button::new("file-form-save")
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
            .child(TitleBar::new().child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .child(SharedString::from(if editing {
                        tr("文件源 · 编辑").to_string()
                    } else {
                        tr("文件源 · 新增").to_string()
                    }))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(muted)
                            .child(tr("一行 = 一个 src_<slug> schema：文件层的节点就是这一行")),
                    ),
            ))
            .child(
                div()
                    .h_flex()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.0))
                    .gap_4()
                    .px_4()
                    .py_3()
                    .child(
                        div()
                            .id("file-form-fields")
                            .v_flex()
                            .w(rems(26.0))
                            .flex_none()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .child(form),
                    )
                    .child(preview),
            )
            .child(footer)
    }
}
