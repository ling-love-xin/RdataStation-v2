//! 「密钥」独立窗口：`analysis_credentials` 的增 / 删 / 概查（2026-12-20 用户口径）。
//!
//! 为什么不是 Dialog：凭据是**要反复看的一张表**（名称 / 类型 / scope / 被几个源引用），
//! 弹窗一关就没了；用户明确要求"弹窗时真实窗口"。所以它是系统窗口，可以拖、可以留在旁边
//! 对照着改登记表。
//!
//! 表**不另画一份**：直接复用登记页那张（`registry_view::creds_table`），
//! 两处看到的永远是同一套列与同一批动作。凭据增 / 改表单仍落在
//! `registry_host::open_cred_picker / open_cred_form`（与本窗口同一套落库逻辑）。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Root, Sizable as _, TitleBar};
use gpui_kit::{App, AppContext as _, Bounds, Context, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, WeakEntity, Window, WindowBounds, div, px, size};
use shared::i18n::tr;

use super::add_source::registry_host;
use super::add_source::registry_model::{RegTab, RegistryModel};
use super::add_source::registry_view::{RegistryActions, creds_table};
use crate::panels::Shared;

const DEFAULT_WIDTH: f32 = 860.0;
const DEFAULT_HEIGHT: f32 = 560.0;

type WindowSlot = Rc<RefCell<Option<(gpui_kit::AnyWindowHandle, WeakEntity<CredManagerWindow>)>>>;

thread_local! {
    /// 同一时刻只留一个密钥窗口：两份表各自刷新会互相看不见对方刚存的东西
    static OPEN: WindowSlot = Rc::new(RefCell::new(None));
}

/// 打开「密钥」窗口（唯一入口：数据对象面板工具栏）。
pub fn open_cred_manager(shared: Shared, _window: &mut Window, cx: &mut App) {    let existing = OPEN.with(|slot| slot.borrow().clone());
    if let Some((handle, view)) = existing {
        let alive = view.upgrade().is_some()
            && handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok();
        if alive {
            return;
        }
        OPEN.with(|slot| *slot.borrow_mut() = None);
    }

    let mut options = TitleBar::window_options();
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some(gpui_kit::SharedString::from(shared::i18n::tr("密钥")));
    }
    options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
        None,
        size(px(DEFAULT_WIDTH), px(DEFAULT_HEIGHT)),
        cx,
    )));

    let slot: Rc<RefCell<Option<gpui_kit::Entity<CredManagerWindow>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let origin = shared.clone();
    let open = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| CredManagerWindow::new(origin.clone(), window, cx));
        settings::SettingsService::apply_window_material(window, cx);
        *slot_in.borrow_mut() = Some(view.clone());
        cx.new(|cx| Root::new(view, window, cx))
    });

    cx.spawn(async move |_cx| match open.await {
        Ok(handle) => {
            if let Some(view) = slot.borrow_mut().take() {
                OPEN.with(|slot| *slot.borrow_mut() = Some((handle.into(), view.downgrade())));
            }
        }
        Err(err) => eprintln!("[cred-manager] 打开「密钥」窗口失败: {err}"),
    })
    .detach();
}

/// 凭据表单**独立小窗**（2026-12-20 用户口径「拆成独立小窗」）。
///
/// 为什么不是 Dialog：表单字段数随 `SecretProfile` 变（pg 六个键、s3 四个键……），
/// 而且用户经常要一边看登记行、一边填凭据——弹窗会把键盘焦点和视野全锁住。
///
/// 落库仍走 `registry_host::save_cred`（校验 / 加密 / 写入与登记页同一处实现），
/// 本窗口只负责把控件画出来、把值收齐。
pub fn open_cred_form_window(
    shared: Shared,
    model: Rc<RefCell<RegistryModel>>,
    kind: &str,
    existing: Option<engine::persistence::credentials::CredentialRow>,
    _window: &mut Window,
    cx: &mut App,
) {
    let mut options = TitleBar::window_options();
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some(gpui_kit::SharedString::from(format!(
            "{} · {}",
            shared::i18n::tr("凭据"),
            kind
        )));
    }
    options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
        None,
        size(px(560.0), px(560.0)),
        cx,
    )));

    let slot: Rc<RefCell<Option<gpui_kit::Entity<CredFormWindow>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let kind = kind.to_string();
    let open = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| {
            CredFormWindow::new(shared.clone(), model.clone(), &kind, existing.clone(), window, cx)
        });
        settings::SettingsService::apply_window_material(window, cx);
        *slot_in.borrow_mut() = Some(view.clone());
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |_cx| {
        if let Err(err) = open.await {
            eprintln!("[cred-form] 打开凭据表单窗口失败: {err}");
        }
    })
    .detach();
}

/// 凭据表单窗口本体：名称 / scope（云类）/ 各类型字段 / 保存。
pub struct CredFormWindow {
    view: WeakEntity<Self>,
    shared: Shared,
    model: Rc<RefCell<RegistryModel>>,
    kind: String,
    cloud: bool,
    name_input: gpui_kit::Entity<InputState>,
    scope_input: gpui_kit::Entity<InputState>,
    /// (键名, 是否密文, 输入框)
    fields: Vec<(String, bool, gpui_kit::Entity<InputState>)>,
    edit_id: Option<String>,
    edit_keys_enc: Option<String>,
}

impl CredFormWindow {
    fn new(
        shared: Shared,
        model: Rc<RefCell<RegistryModel>>,
        kind: &str,
        existing: Option<engine::persistence::credentials::CredentialRow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let profile = engine::persistence::secret_profile::profile(kind);
        let keys: Vec<String> = profile
            .map(|profile| {
                profile
                    .required
                    .iter()
                    .chain(profile.optional.iter())
                    .map(|key| (*key).to_string())
                    .collect()
            })
            .unwrap_or_default();
        let cloud = engine::persistence::secret_profile::is_cloud(kind);

        let name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("凭据名（可中文）")));
        let scope_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(SharedString::from(
                profile
                    .map(|profile| profile.scope_hint.to_string())
                    .unwrap_or_else(|| "s3://bucket/".to_string()),
            ))
        });

        let prefilled = existing
            .as_ref()
            .and_then(|cred| engine::persistence::credentials::decode_keys(&cred.keys_enc).ok());
        let mut fields: Vec<(String, bool, gpui_kit::Entity<InputState>)> = Vec::new();
        for key in keys {
            let mask = engine::persistence::secret_profile::mask_key(&key);
            let placeholder = SharedString::from(if mask {
                format!("{key}（密文保存）")
            } else {
                key.clone()
            });
            let seed = if mask {
                String::new()
            } else {
                prefilled
                    .as_ref()
                    .and_then(|keys| keys.fields.get(&key).cloned())
                    .unwrap_or_default()
            };
            let state = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(placeholder);
                if !seed.is_empty() {
                    state = state.default_value(seed.clone());
                }
                state
            });
            fields.push((key, mask, state));
        }

        if let Some(cred) = existing.as_ref() {
            let name = cred.display_name.clone();
            name_input.update(cx, |state, cx| state.set_value(name, window, cx));
            if let Some(scope) = cred.scope.clone() {
                scope_input.update(cx, |state, cx| state.set_value(scope, window, cx));
            }
        }

        Self {
            view: cx.entity().downgrade(),
            shared,
            model,
            kind: kind.to_string(),
            cloud,
            name_input,
            scope_input,
            fields,
            edit_id: existing.as_ref().map(|cred| cred.id.clone()),
            edit_keys_enc: existing.as_ref().map(|cred| cred.keys_enc.clone()),
        }
    }
}

impl Render for CredFormWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted = theme.colors.muted_foreground;

        let header = TitleBar::new().child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .px_3()
                .child(if self.edit_id.is_some() {
                    SharedString::from(format!("修改秘密 · {}", self.kind))
                } else {
                    SharedString::from(format!("增加秘密 · {}", self.kind))
                })
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(muted)
                        .child(tr("密文列不回显：留空 = 不改已存的值")),
                ),
        );

        let mut body = div()
            .v_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(SharedString::from(format!("{} · 名称", self.kind))),
                    )
                    .child(Input::new(&self.name_input)),
            );
        if self.cloud {
            body = body.child(
                div()
                    .v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("生效范围（scope，必填）")),
                    )
                    .child(Input::new(&self.scope_input))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("这个前缀下的路径会自动用这条凭据")),
                    ),
            );
        }
        for (key, mask, state) in &self.fields {
            body = body.child(
                div()
                    .v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(SharedString::from(if *mask {
                                format!("{key}（密文保存）")
                            } else {
                                key.clone()
                            })),
                    )
                    .child(Input::new(state)),
            );
        }

        let view = self.view.clone();
        let shared = self.shared.clone();
        let model = self.model.clone();
        let kind = self.kind.clone();
        let name_input = self.name_input.clone();
        let scope_input = self.scope_input.clone();
        let fields = self.fields.clone();
        let edit_id = self.edit_id.clone();
        let keys_enc = self.edit_keys_enc.clone();

        let footer = div()
            .h_flex()
            .w_full()
            .justify_end()
            .gap_2()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(theme.colors.border)
            .child(
                Button::new("cred-form-cancel")
                    .small()
                    .ghost()
                    .label(tr("取消"))
                    .on_click(|_, window, _cx| window.remove_window()),
            )
            .child(
                Button::new("cred-form-save")
                    .small()
                    .primary()
                    .label(tr("保存"))
                    .on_click(move |_, window, cx| {
                        let name = name_input.read(cx).value().to_string();
                        let scope = scope_input.read(cx).value().to_string();
                        let mut values: std::collections::BTreeMap<String, String> =
                            std::collections::BTreeMap::new();
                        for (key, _mask, state) in &fields {
                            let value = state.read(cx).value().to_string();
                            if !value.trim().is_empty() {
                                values.insert(key.clone(), value);
                            }
                        }
                        match registry_host::save_cred(
                            &shared,
                            &model,
                            &kind,
                            &name,
                            &scope,
                            values,
                            edit_id.as_deref(),
                            keys_enc.as_deref(),
                        ) {
                            Ok(message) => {
                                model.borrow_mut().note(message);
                                // 关窗 + 让主窗口 / 密钥窗口各刷一次（"被 N 个源引用"会变）
                                let _ = view.update(cx, |_, _| {});
                                shared.notify_host(cx);
                                window.remove_window();
                            }
                            Err(reason) => model.borrow_mut().note(reason),
                        }
                    }),
            );

        div()
            .size_full()
            .v_flex()
            .bg(theme.colors.background)
            .text_color(theme.colors.foreground)
            .child(header)
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .px_4()
                    .py_2()
                    .overflow_y_scrollbar()
                    .child(body),
            )
            .child(footer)
    }
}

/// 窗口本体：只有一张凭据表 + 两个动作。
pub struct CredManagerWindow {
    view: WeakEntity<Self>,
    origin: Shared,
    /// 与主窗口之间同步刷新用（本窗口不吃它的 `host_redraw`，自己通知自己）
    shared: Shared,
    registry: Rc<RefCell<RegistryModel>>,
}

impl CredManagerWindow {
    fn new(origin: Shared, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let registry = Rc::new(RefCell::new(RegistryModel::new()));
        // 本窗口只画凭据那一页
        registry.borrow_mut().set_tab(RegTab::Creds);
        registry_host::load(&origin, &registry);
        let mut shared = origin.clone();
        let view = cx.entity().downgrade();
        let weak = view.clone();
        // 关闭窗口时把主窗口刷一次：登记表那边的"被 N 个源引用"跟着变
        shared.host_redraw = Rc::new(RefCell::new(Some(Rc::new(move |cx: &mut App| {
            let _ = weak.update(cx, |_, cx| cx.notify());
        }))));
        Self {
            view,
            origin,
            shared,
            registry,
        }
    }

    fn reload(&self) {
        registry_host::load(&self.origin, &self.registry);
    }

    fn actions(&self, _cx: &App) -> RegistryActions {
        let view = self.view.clone();
        let rebind = Rc::new(move |cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                this.reload();
                cx.notify();
            });
        });
        let shared = self.shared.clone();
        let model = self.registry.clone();

        let on_add_cred = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                registry_host::open_cred_picker(window, cx, shared.clone(), model.clone());
                rebind(cx);
            })
        };
        let on_edit_cred = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |id: &str, window: &mut Window, cx: &mut App| {
                let hit = model.borrow().cred(id).cloned();
                match hit {
                    Some(cred) => {
                        let kind = cred.secret_type.clone();
                        open_cred_form_window(
                            shared.clone(),
                            model.clone(),
                            &kind,
                            Some(cred),
                            window,
                            cx,
                        );
                    }
                    None => model.borrow_mut().note("这条凭据已经不在了"),
                }
                rebind(cx);
            })
        };
        let on_delete_cred = {
            let shared = shared.clone();
            let model = model.clone();
            let rebind = rebind.clone();
            Rc::new(move |id: &str, _window: &mut Window, cx: &mut App| {
                registry_host::delete_cred(&shared, &model, id);
                rebind(cx);
            })
        };

        // 本窗口不画源登记，源侧那几个动作给空实现（`RegistryActions` 是一整个集合）
        let noop_id: Rc<dyn Fn(&str, &mut Window, &mut App)> = Rc::new(|_, _, _| {});
        let noop_toggle: Rc<dyn Fn(&str, bool, &mut Window, &mut App)> = Rc::new(|_, _, _, _| {});
        let noop_add: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(|_, _| {});
        let noop_tab: Rc<dyn Fn(RegTab, &mut Window, &mut App)> = Rc::new(|_, _, _| {});

        RegistryActions {
            on_tab: noop_tab,
            on_add_source: noop_add.clone(),
            on_add_file: noop_add,
            on_add_cred,
            on_edit_source: noop_id.clone(),
            on_toggle_source: noop_toggle,
            on_delete_source: noop_id.clone(),
            on_mount_source: noop_id.clone(),
            on_unmount_source: noop_id.clone(),
            on_edit_file: noop_id.clone(),
            on_delete_file: noop_id.clone(),
            on_edit_cred,
            on_delete_cred,
        }
    }
}

impl Render for CredManagerWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let actions = self.actions(cx);
        let model = self.registry.borrow().clone();

        let header = TitleBar::new().child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .px_3()
                .child(tr("密钥"))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.colors.muted_foreground)
                        .child(tr(
                            "数据库凭据给 ATTACH 用；口令只存密文，登记表里只记引用",
                        )),
                ),
        );

        let view = self.view.clone();
        let footer = div()
            .h_flex()
            .w_full()
            .justify_end()
            .gap_2()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(theme.colors.border)
            .child({
                let shared = self.shared.clone();
                let model = self.registry.clone();
                Button::new("cred-manager-add")
                    .small()
                    .label(tr("增加秘密"))
                    .on_click(move |_, window, cx| {
                        registry_host::open_cred_picker(window, cx, shared.clone(), model.clone());
                        let _ = view.update(cx, |this, cx| {
                            this.reload();
                            cx.notify();
                        });
                    })
            })
            .child(Button::new("cred-manager-close").small().ghost().label(tr("关闭")).on_click(
                |_, window, _cx| window.remove_window(),
            ));

        div()
            .size_full()
            .v_flex()
            .bg(theme.colors.background)
            .text_color(theme.colors.foreground)
            .child(header)
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .px_4()
                    .py_2()
                    .child(creds_table(&model, &theme, actions)),
            )
            .child(footer)
    }
}
