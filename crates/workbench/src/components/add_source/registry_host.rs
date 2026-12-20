//! 登记页的宿主动作：读库 / 落库 / 开表单 / 真挂载。
//!
//! 分工：`registry_model` 只判"这行能不能存、状态是什么"，`registry_view` 只画，
//! 真实世界的三件事都在这里：**项目库的读写**、**凭据的加解密**、**ATTACH / DETACH**。
//!
//! 会话 owner 固定 `data_objects`：登记表挂上去的 catalog 和数据面板看到的是同一份，
//! 不能各挂一份（见 `resource-session-model.md`）。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _};
use gpui_kit::{
    div, px, rems, App, AppContext as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, Window,
};
use shared::i18n::tr;

use super::registry_model::RegistryModel;
use crate::panels::Shared;

/// 登记表的 catalog 挂在面板这条会话上（与 `mount_network_source_as` 同一 owner）。
pub const OWNER: &str = "data_objects";
const LABEL: &str = "加源登记";

/// 一条登记行要动的库（项目库）。没有项目 = `None`。
fn project_db(shared: &Shared) -> Result<rusqlite::Connection, String> {
    let root = shared
        .project_root()
        .ok_or_else(|| "还没有打开项目：登记不落在任何项目里".to_string())?;
    engine::persistence::analysis_sources::open_in_project(&root)
        .map_err(|error| format!("打开项目库失败：{error}"))
}

/// 从项目库整体重读三个面（源 / 凭据 / 现状）。
pub fn load(shared: &Shared, model: &Rc<RefCell<RegistryModel>>) {
    let result = (|| -> Result<(), String> {
        let conn = project_db(shared)?;
        let rows = engine::persistence::attach_sources::list(&conn)
            .map_err(|error| format!("读登记失败：{error}"))?;
        let creds = engine::persistence::credentials::list(&conn)
            .map_err(|error| format!("读凭据失败：{error}"))?;
        let states = engine::persistence::mount_state::list(&conn)
            .map_err(|error| format!("读挂载现状失败：{error}"))?;
        model.borrow_mut().load(rows, creds, states);
        Ok(())
    })();
    if let Err(reason) = result {
        model.borrow_mut().note(reason);
    }
}

/// 行内「停用 / 启用」：只写 `enabled`，不删行、不动运行态。
pub fn set_enabled(shared: &Shared, model: &Rc<RefCell<RegistryModel>>, id: &str, enabled: bool) {
    let result = (|| -> Result<String, String> {
        let conn = project_db(shared)?;
        let hit = engine::persistence::attach_sources::set_enabled(&conn, id, enabled)
            .map_err(|error| format!("写停用位失败：{error}"))?;
        if !hit {
            return Err("这一行已经不在了（可能刚被删）".to_string());
        }
        Ok(format!(
            "「{}」已{}：停用只影响下次开会话时的重放",
            id,
            if enabled { "启用" } else { "停用" }
        ))
    })();
    match result {
        Ok(message) => {
            model.borrow_mut().set_enabled(id, enabled);
            model.borrow_mut().note(message);
        }
        Err(reason) => model.borrow_mut().note(reason),
    }
}

/// 行内「删除」：删登记 + 删现状；**先卸运行态**（卸不掉就留着行，别制造"看得见摸不着"）。
pub fn delete_source(shared: &Shared, model: &Rc<RefCell<RegistryModel>>, id: &str) {
    let result = (|| -> Result<String, String> {
        let conn = project_db(shared)?;
        let Some(row) = engine::persistence::attach_sources::find(&conn, id)
            .map_err(|error| format!("读登记失败：{error}"))?
        else {
            return Err("这一行已经不在了".to_string());
        };
        let cred = cred_with_keys(&conn, row.cred_id.as_deref())?.map(|(cred, _)| cred);
        engine::duckdb::federation::attach_mount::unmount_row(OWNER, &row.alias, cred.as_ref())?;
        engine::persistence::attach_sources::delete(&conn, id)
            .map_err(|error| format!("删登记失败：{error}"))?;
        let _ = engine::persistence::mount_state::forget(
            &conn,
            engine::persistence::mount_state::OwnerKind::Attach,
            id,
        );
        Ok(format!("已删除「{}」，运行态已卸下", row.alias))
    })();
    match result {
        Ok(message) => {
            model.borrow_mut().delete_source(id);
            model.borrow_mut().note(message);
        }
        Err(reason) => model.borrow_mut().note(reason),
    }
}

/// 行内「挂载」：临时 secret → `ATTACH` → 记现状。
pub fn mount(shared: &Shared, model: &Rc<RefCell<RegistryModel>>, id: &str) -> Result<String, String> {
    let conn = project_db(shared)?;
    let Some(row) = engine::persistence::attach_sources::find(&conn, id)
        .map_err(|error| format!("读登记失败：{error}"))?
    else {
        return Err("这一行已经不在了".to_string());
    };
    let pair = cred_with_keys(&conn, row.cred_id.as_deref())?;
    let alias = engine::duckdb::federation::attach_mount::mount_row(
        OWNER,
        LABEL,
        &row,
        pair.as_ref().map(|(cred, keys)| (cred, keys)),
    )?;
    let fingerprint =
        engine::duckdb::federation::replay::fingerprint(&row, pair.as_ref().map(|(cred, _)| cred));
    engine::persistence::mount_state::mark_mounted(
        &conn,
        engine::persistence::mount_state::OwnerKind::Attach,
        &row.id,
        &fingerprint,
    )
    .map_err(|error| format!("刷新挂载现状失败：{error}"))?;
    model.borrow_mut().note(format!("「{alias}」已挂上（{OWNER} 会话）"));
    Ok(alias)
}

/// 行内「卸载」：`DETACH` + 归还 secret + 现状标未挂。
pub fn unmount(shared: &Shared, model: &Rc<RefCell<RegistryModel>>, id: &str) {
    let result = (|| -> Result<String, String> {
        let conn = project_db(shared)?;
        let Some(row) = engine::persistence::attach_sources::find(&conn, id)
            .map_err(|error| format!("读登记失败：{error}"))?
        else {
            return Err("这一行已经不在了".to_string());
        };
        let cred = cred_with_keys(&conn, row.cred_id.as_deref())?.map(|(cred, _)| cred);
        engine::duckdb::federation::attach_mount::unmount_row(OWNER, &row.alias, cred.as_ref())?;
        engine::persistence::mount_state::mark_unmounted(
            &conn,
            engine::persistence::mount_state::OwnerKind::Attach,
            id,
        )
        .map_err(|error| format!("刷新挂载现状失败：{error}"))?;
        Ok(format!("「{}」已卸下", row.alias))
    })();
    model.borrow_mut().note(match result {
        Ok(message) | Err(message) => message,
    });
}

/// 删除凭据：被引用则拒（给引用数），云凭据直接删并留一句提示。
pub fn delete_cred(shared: &Shared, model: &Rc<RefCell<RegistryModel>>, id: &str) {
    let result = (|| -> Result<(), String> {
        if model.borrow().cred_refs(id) > 0 {
            return Err("被源引用，先改那些源或换凭据".to_string());
        }
        let conn = project_db(shared)?;
        engine::persistence::credentials::delete(&conn, id)
            .map_err(|error| format!("删凭据失败：{error}"))?;
        Ok(())
    })();
    let outcome = {
        let mut model = model.borrow_mut();
        match result {
            Ok(()) => model.delete_cred(id).map(|()| ()),
            Err(reason) => Err(reason),
        }
    };
    if let Err(reason) = outcome {
        model.borrow_mut().note(reason);
    }
}

/// 取某条凭据 + 解开的身份键（`None` = 这行不挂凭据）。
fn cred_with_keys(
    conn: &rusqlite::Connection,
    cred_id: Option<&str>,
) -> Result<Option<(engine::persistence::credentials::CredentialRow, engine::persistence::credentials::SecretKeys)>, String> {
    let Some(id) = cred_id else {
        return Ok(None);
    };
    let cred = engine::persistence::credentials::find(conn, id)
        .map_err(|error| format!("读凭据失败：{error}"))?
        .ok_or_else(|| "这一行挂的凭据已经不在了（先修好凭据再挂）".to_string())?;
    let keys = engine::persistence::credentials::decode_keys(&cred.keys_enc)
        .map_err(|_| "凭据解不开（换过机器 / 换过数据目录的密钥），需要重填".to_string())?;
    Ok(Some((cred, keys)))
}

// ───────────────────────── 表单：先选类型，再填字段 ─────────────────────────

/// 「增加秘密」第一步：选类型（每种类型对应哪几个键，全部来自 `SecretProfile`）。
pub fn open_cred_picker(
    window: &mut Window,
    cx: &mut App,
    shared: Shared,
    model: Rc<RefCell<RegistryModel>>,
) {
    let kinds = engine::persistence::secret_profile::known_kinds();
    window.open_dialog(cx, move |dialog, _window, cx| {
        let theme = cx.theme().clone();
        let mut list = div().v_flex().w_full().gap_1();
        for kind in &kinds {
            let kind = *kind;
            let shared = shared.clone();
            let model = model.clone();
            let cloud = engine::persistence::secret_profile::is_cloud(kind);
            list = list.child(
                Button::new(SharedString::from(format!("cred-kind-{kind}")))
                    .small()
                    .ghost()
                    .label(SharedString::from(if cloud {
                        format!("{kind}（云 / 按 scope 自动生效）")
                    } else {
                        format!("{kind}（数据库 / 给 ATTACH 用）")
                    }))
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        open_cred_form(window, cx, shared.clone(), model.clone(), kind, None);
                    }),
            );
        }
        dialog
            .title(tr("增加秘密 · 选类型"))
            .w(px(520.0))
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr(
                                "数据库类凭据给 ATTACH 用（显式引用）；云类凭据按 scope 自动命中，不挂任何源。",
                            )),
                    )
                    .child(list),
            )
            .footer(
                DialogFooter::new().child(
                    Button::new("cred-kind-cancel")
                        .ghost()
                        .small()
                        .label(tr("取消"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

/// 「增加秘密」第二步：按选中类型的必填 / 可选键渲染表单。
///
/// `existing` 有值 = 改一条已有的（名称 / scope / 非空字段预填；口令留空 = 不动旧的）。
pub fn open_cred_form(
    window: &mut Window,
    cx: &mut App,
    shared: Shared,
    model: Rc<RefCell<RegistryModel>>,
    kind: &str,
    existing: Option<engine::persistence::credentials::CredentialRow>,
) {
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

    let name_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("凭据名（可中文）")));
    let scope_input = cx.new(|cx| {
        InputState::new(window, cx).placeholder(SharedString::from(
            profile
                .map(|profile| profile.scope_hint.to_string())
                .unwrap_or_else(|| "s3://bucket/".to_string()),
        ))
    });
    let mut fields: Vec<(String, bool, gpui_kit::Entity<InputState>)> = Vec::new();
    // 改一条已有的：名称 / scope / 非掩码字段预填（口令类一律不回显，留空 = 不动）
    let prefilled = existing.as_ref().and_then(|cred| {
        engine::persistence::credentials::decode_keys(&cred.keys_enc).ok()
    });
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
    let kind = kind.to_string();
    if let Some(cred) = existing.as_ref() {
        let name = cred.display_name.clone();
        name_input.update(cx, |state, cx| state.set_value(name, window, cx));
        if let Some(scope) = cred.scope.clone() {
            scope_input.update(cx, |state, cx| state.set_value(scope, window, cx));
        }
    }
    let edit_id = existing.as_ref().map(|cred| cred.id.clone());
    let edit_keys_enc = existing.as_ref().map(|cred| cred.keys_enc.clone());

    window.open_dialog(cx, move |dialog, _window, cx| {
        let theme = cx.theme().clone();
        let name_for_save = name_input.clone();
        let scope_for_save = scope_input.clone();
        let fields_for_save = fields.clone();
        let kind_save = kind.clone();
        let shared_save = shared.clone();
        let model_save = model.clone();
        let id_save = edit_id.clone();
        let keys_save = edit_keys_enc.clone();

        let mut body = div().v_flex().w_full().gap_2().child(
            div()
                .v_flex()
                .w_full()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(SharedString::from(format!("{kind} · 名称"))),
                )
                .child(Input::new(&name_input)),
        );
        if cloud {
            body = body.child(
                div()
                    .v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("生效范围（scope，必填）")),
                    )
                    .child(Input::new(&scope_input))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("这个前缀下的路径会自动用这条凭据")),
                    ),
            );
        }
        for (key, mask, state) in &fields {
            body = body.child(
                div()
                    .v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(SharedString::from(if *mask {
                                format!("{key}（密文保存）")
                            } else {
                                key.clone()
                            })),
                    )
                    .child(Input::new(state)),
            );
        }

        let footer = DialogFooter::new()
            .child(
                Button::new("cred-form-cancel")
                    .ghost()
                    .small()
                    .label(tr("取消"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("cred-form-save")
                    .primary()
                    .small()
                    .label(tr("保存"))
                    .on_click(move |_, window, cx| {
                        let name = name_for_save.read(cx).value().to_string();
                        let scope = scope_for_save.read(cx).value().to_string();
                        let mut values: BTreeMap<String, String> = BTreeMap::new();
                        for (key, _mask, state) in &fields_for_save {
                            let value = state.read(cx).value().to_string();
                            if !value.trim().is_empty() {
                                values.insert(key.clone(), value);
                            }
                        }
                        match save_cred(
                            &shared_save,
                            &model_save,
                            &kind_save,
                            &name,
                            &scope,
                            values,
                            id_save.as_deref(),
                            keys_save.as_deref(),
                        ) {
                            Ok(message) => {
                                model_save.borrow_mut().note(message);
                                window.close_dialog(cx);
                            }
                            Err(reason) => model_save.borrow_mut().note(reason),
                        }
                        shared_save.notify_host(cx);
                    }),
            );

        dialog
            .title(SharedString::from(format!("增加秘密 · {kind}")))
            .w(px(560.0))
            .child(body)
            .footer(footer)
            .overlay_closable(false)
    });
}

/// 表单落库：校验 → 加密 → 写 `analysis_credentials` → 回灌模型。
///
/// `edit_id` 有值 = 改一条：**从旧字段起底再叠新值**，口令留空不会把旧口令抹掉。
#[allow(clippy::too_many_arguments)]
fn save_cred(
    shared: &Shared,
    model: &Rc<RefCell<RegistryModel>>,
    kind: &str,
    name: &str,
    scope: &str,
    values: BTreeMap<String, String>,
    edit_id: Option<&str>,
    edit_keys_enc: Option<&str>,
) -> Result<String, String> {
    let conn = project_db(shared)?;
    let mut merged = edit_keys_enc
        .and_then(|enc| engine::persistence::credentials::decode_keys(enc).ok())
        .map(|keys| keys.fields)
        .unwrap_or_default();
    for (key, value) in values {
        merged.insert(key, value);
    }
    let id = edit_id
        .map(str::to_string)
        .unwrap_or_else(|| engine::persistence::id_prefix::generate_pid("cred"));
    let keys = engine::persistence::credentials::SecretKeys::new(kind, merged.clone());
    let cred = engine::persistence::credentials::CredentialRow {
        id: id.clone(),
        display_name: name.trim().to_string(),
        secret_type: kind.to_string(),
        scope: Some(scope.trim().to_string()).filter(|scope| !scope.is_empty()),
        keys_enc: engine::persistence::credentials::encode_keys(&keys)
            .map_err(|error| format!("加密凭据失败：{error}"))?,
        note: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        last_used_at: None,
    };
    // 先过界面模型那套校验（名称 / scope / 必填），过了才落库——两处口径同一套
    let message = model.borrow_mut().put_cred(cred.clone(), &merged)?;
    if edit_id.is_some() {
        engine::persistence::credentials::update(&conn, &cred)
            .map_err(|error| format!("改凭据失败：{error}"))?;
    } else {
        engine::persistence::credentials::insert(&conn, &cred)
            .map_err(|error| format!("写凭据失败：{error}"))?;
    }
    Ok(format!("{message}：{}", cred.display_name))
}

/// 「增加源」：一张表单直接落一行登记（用户口径：这块就是表单，不做长向导）。
///
/// 五个格子：别名 / 类型 / 接入形态 / ATTACH 前原文 / AS 后选项，外加"挂哪条凭据"。
/// 保存 = `analysis_attach_sources` 一行；要真挂上，再用行内「挂载」。
pub fn open_source_form(
    window: &mut Window,
    cx: &mut App,
    shared: Shared,
    model: Rc<RefCell<RegistryModel>>,
) {
    use engine::persistence::attach_sources::{CONN_KINDS, DATA_TYPES};

    let creds: Vec<(String, String)> = model
        .borrow()
        .creds()
        .iter()
        .map(|cred| (cred.id.clone(), cred.display_name.clone()))
        .collect();

    let alias_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("别名（ASCII，ATTACH 后的名字）")));
    let type_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("类型")));
    type_input.update(cx, |state, cx| state.set_value("duckdb", window, cx));
    let kind_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("接入形态")));
    kind_input.update(cx, |state, cx| state.set_value("dbfile", window, cx));
    let before_input = cx.new(|cx| {
        InputState::new(window, cx).placeholder(tr("ATTACH 前的原文：路径 / DSN / ''（空则用 secret）"))
    });
    let after_input = cx.new(|cx| {
        InputState::new(window, cx).placeholder(tr(r#"AS 后选项 JSON，如 {"read_only":true}"#))
    });
    after_input.update(cx, |state, cx| state.set_value("{}", window, cx));
    let cred_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("凭据")));
    cred_input.update(cx, |state, cx| state.set_value(tr("不挂凭据").to_string(), window, cx));

    let selection: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    window.open_dialog(cx, move |dialog, _window, cx| {
        let theme = cx.theme().clone();

        let type_pick = {
            let input_pick = type_input.clone();
            Button::new("src-new-type-pick")
                .ghost()
                .small()
                .dropdown_caret(true)
                .label(tr("选类型"))
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu;
                    for data_type in DATA_TYPES {
                        let input_use = input_pick.clone();
                        menu = menu.item(PopupMenuItem::new(data_type).on_click(
                            move |_, window, cx| {
                                input_use.update(cx, |input, cx| {
                                    input.set_value(data_type, window, cx)
                                });
                            },
                        ));
                    }
                    menu
                })
        };
        let kind_pick = {
            let input_pick = kind_input.clone();
            Button::new("src-new-kind-pick")
                .ghost()
                .small()
                .dropdown_caret(true)
                .label(tr("选接入形态"))
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu;
                    for conn_kind in CONN_KINDS {
                        let input_use = input_pick.clone();
                        let label = if conn_kind == "dbfile" {
                            "库文件（sqlite / duckdb 文件）"
                        } else {
                            "连接（postgres / mysql / oracle …）"
                        };
                        menu = menu.item(PopupMenuItem::new(label).on_click(
                            move |_, window, cx| {
                                input_use.update(cx, |input, cx| {
                                    input.set_value(conn_kind, window, cx)
                                });
                            },
                        ));
                    }
                    menu
                })
        };
        let cred_pick = {
            let input_pick = cred_input.clone();
            let selection_pick = selection.clone();
            let creds_pick = creds.clone();
            Button::new("src-new-cred-pick")
                .ghost()
                .small()
                .dropdown_caret(true)
                .label(tr("选择凭据"))
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = {
                        let input_new = input_pick.clone();
                        let selection_new = selection_pick.clone();
                        menu.item(
                            PopupMenuItem::new(tr("不挂凭据")).on_click(move |_, window, cx| {
                                *selection_new.borrow_mut() = None;
                                input_new.update(cx, |input, cx| {
                                    input.set_value(tr("不挂凭据").to_string(), window, cx)
                                });
                            }),
                        )
                    };
                    for (cred_id, label) in &creds_pick {
                        let input_use = input_pick.clone();
                        let selection_use = selection_pick.clone();
                        let cred_id = cred_id.clone();
                        let label = label.clone();
                        menu = menu.item(
                            PopupMenuItem::new(SharedString::from(label.clone())).on_click(
                                move |_, window, cx| {
                                    *selection_use.borrow_mut() = Some(cred_id.clone());
                                    let label = label.clone();
                                    input_use.update(cx, |input, cx| {
                                        input.set_value(label.clone(), window, cx)
                                    });
                                },
                            ),
                        );
                    }
                    menu
                })
        };

        let row_of = |label: &'static str| {
            div()
                .v_flex()
                .w_full()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr(label)),
                )
        };

        let body = div()
            .v_flex()
            .w_full()
            .gap_2()
            .child(
                row_of("别名")
                    .child(Input::new(&alias_input))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("ATTACH … AS <别名>；面板节点名；不能用保留字")),
                    ),
            )
            .child(
                row_of("类型")
                    .child(
                        div()
                            .h_flex()
                            .w_full()
                            .gap_1()
                            .child(div().flex_1().min_w(px(0.0)).child(Input::new(&type_input)))
                            .child(type_pick),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("duckdb / sqlite / postgres / mysql / oracle")),
                    ),
            )
            .child(
                row_of("接入形态")
                    .child(
                        div()
                            .h_flex()
                            .w_full()
                            .gap_1()
                            .child(div().flex_1().min_w(px(0.0)).child(Input::new(&kind_input)))
                            .child(kind_pick),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("库文件必填路径、禁凭据；连接可挂凭据")),
                    ),
            )
            .child(row_of("ATTACH 前（原文）").child(Input::new(&before_input)))
            .child(row_of("AS 后（选项 JSON）").child(Input::new(&after_input)))
            .child(
                row_of("凭据")
                    .child(
                        div()
                            .h_flex()
                            .w_full()
                            .items_center()
                            .gap_1()
                            .child(div().flex_1().min_w(px(0.0)).child(Input::new(&cred_input)))
                            .child(cred_pick),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("凭据里的口令只以 pwd 存在 keys_enc；不挂凭据 = 原文自带参数")),
                    ),
            );

        let alias_save = alias_input.clone();
        let type_save = type_input.clone();
        let kind_save = kind_input.clone();
        let before_save = before_input.clone();
        let after_save = after_input.clone();
        let selection_save = selection.clone();
        let model_save = model.clone();
        let shared_save = shared.clone();
        let footer = DialogFooter::new()
            .child(
                Button::new("src-new-cancel")
                    .ghost()
                    .small()
                    .label(tr("取消"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("src-new-save")
                    .primary()
                    .small()
                    .label(tr("登记"))
                    .on_click(move |_, window, cx| {
                        let alias = alias_save.read(cx).value().to_string();
                        let mut row = engine::persistence::attach_sources::AttachSourceRow::draft(
                            engine::persistence::id_prefix::generate_pid("src"),
                            alias,
                        );
                        row.data_type = type_save.read(cx).value().trim().to_string();
                        row.conn_kind = kind_save.read(cx).value().trim().to_string();
                        row.attach_before = before_save.read(cx).value().trim().to_string();
                        let after = after_save.read(cx).value().trim().to_string();
                        row.attach_after = if after.is_empty() {
                            "{}".to_string()
                        } else {
                            after
                        };
                        row.cred_id = selection_save.borrow().clone();
                        match save_source(&shared_save, &model_save, row) {
                            Ok(message) => {
                                model_save.borrow_mut().note(message);
                                window.close_dialog(cx);
                            }
                            Err(reason) => model_save.borrow_mut().note(reason),
                        }
                        shared_save.notify_host(cx);
                    }),
            );

        dialog
            .title(tr("增加源 · 一条登记"))
            .w(px(640.0))
            .child(body)
            .footer(footer)
            .overlay_closable(false)
    });
}

/// 行内「修改」一条源：别名 / ATTACH 前原文 / AS 后选项 / 挂哪条凭据。
///
/// **类型不在这里改**：换类型等于换一条源（原类型决定 secret 的键与扩展），
/// 要换就删了重登——这里只改"同一类型下的参数"。
pub fn open_source_edit(
    window: &mut Window,
    cx: &mut App,
    shared: Shared,
    model: Rc<RefCell<RegistryModel>>,
    id: &str,
) {
    let Some(row) = model
        .borrow()
        .rows()
        .iter()
        .find(|row| row.id == id)
        .cloned()
    else {
        model.borrow_mut().note("这一行已经不在了");
        return;
    };
    let creds: Vec<(String, String)> = model
        .borrow()
        .creds()
        .iter()
        .map(|cred| (cred.id.clone(), cred.display_name.clone()))
        .collect();

    let alias_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("别名（ASCII）")));
    alias_input.update(cx, |state, cx| {
        state.set_value(row.alias.clone(), window, cx)
    });
    let before_input =
        cx.new(|cx| InputState::new(window, cx).placeholder(tr("ATTACH 前的原文（可空）")));
    before_input.update(cx, |state, cx| {
        state.set_value(row.attach_before.clone(), window, cx)
    });
    let after_input = cx.new(|cx| {
        InputState::new(window, cx).placeholder(tr(r#"AS 后选项 JSON，如 {"read_only":true}"#))
    });
    after_input.update(cx, |state, cx| {
        state.set_value(row.attach_after.clone(), window, cx)
    });
    // 挂哪条凭据：一个只读输入框显示当前值 + 一枚下拉挑选。
    // 不用"一排高亮按钮"：Dialog 是独立实体，选中的高亮没法从那边的 App 里刷出来。
    let initial_label = row
        .cred_id
        .as_deref()
        .and_then(|id| creds.iter().find(|(cid, _)| cid == id))
        .map(|(_, label)| label.clone())
        .unwrap_or_else(|| tr("不挂凭据").to_string());
    let cred_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("凭据")));
    cred_input.update(cx, |state, cx| state.set_value(initial_label, window, cx));
    let selection: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(row.cred_id.clone()));
    let base = row.clone();
    let cred_input_pick = cred_input.clone();
    let selection_pick = selection.clone();
    let creds_pick = creds.clone();

    window.open_dialog(cx, move |dialog, _window, cx| {
        let theme = cx.theme().clone();
        // Dialog 的渲染闭包是 `Fn`：弹层控件每次现建（它内部只存句柄，不贵）
        let cred_pick = {
            let input_pick = cred_input_pick.clone();
            let selection_pick = selection_pick.clone();
            let creds_pick = creds_pick.clone();
            Button::new("src-edit-cred-pick")
                .ghost()
                .small()
                .dropdown_caret(true)
                .label(tr("选择凭据"))
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = {
                        let input_new = input_pick.clone();
                        let selection_new = selection_pick.clone();
                        menu.item(
                            PopupMenuItem::new(tr("不挂凭据")).on_click(move |_, window, cx| {
                                *selection_new.borrow_mut() = None;
                                input_new.update(cx, |input, cx| {
                                    input.set_value(tr("不挂凭据").to_string(), window, cx)
                                });
                            }),
                        )
                    };
                    for (cred_id, label) in &creds_pick {
                        let input_use = input_pick.clone();
                        let selection_use = selection_pick.clone();
                        let cred_id = cred_id.clone();
                        let label = label.clone();
                        menu = menu.item(
                            PopupMenuItem::new(SharedString::from(label.clone())).on_click(
                                move |_, window, cx| {
                                    *selection_use.borrow_mut() = Some(cred_id.clone());
                                    let label = label.clone();
                                    input_use.update(cx, |input, cx| {
                                        input.set_value(label.clone(), window, cx)
                                    });
                                },
                            ),
                        );
                    }
                    menu
                })
        };
        let body = div()
            .v_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(SharedString::from(format!(
                        "{} · {}（换类型请删了重登）",
                        base.data_type,
                        if base.conn_kind == "dbfile" { "库文件" } else { "连接" }
                    ))),
            )
            .child(Input::new(&alias_input))
            .child(Input::new(&before_input))
            .child(Input::new(&after_input))
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr("凭据")),
                    )
                    .child(
                        div()
                            .h_flex()
                            .w_full()
                            .items_center()
                            .gap_1()
                            .child(div().flex_1().min_w(px(0.0)).child(Input::new(&cred_input)))
                            .child(cred_pick),
                    ),
            );

        let alias_for_save = alias_input.clone();
        let before_for_save = before_input.clone();
        let after_for_save = after_input.clone();
        let base_save = base.clone();
        let selection_save = selection.clone();
        let model_save = model.clone();
        let shared_save = shared.clone();
        let footer = DialogFooter::new()
            .child(
                Button::new("src-edit-cancel")
                    .ghost()
                    .small()
                    .label(tr("取消"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("src-edit-save")
                    .primary()
                    .small()
                    .label(tr("保存"))
                    .on_click(move |_, window, cx| {
                        let mut row = base_save.clone();
                        row.alias = alias_for_save.read(cx).value().to_string();
                        row.attach_before = before_for_save.read(cx).value().to_string();
                        row.attach_after = after_for_save.read(cx).value().to_string();
                        row.cred_id = selection_save.borrow().clone();
                        match save_source(&shared_save, &model_save, row) {
                            Ok(message) => {
                                model_save.borrow_mut().note(message);
                                window.close_dialog(cx);
                            }
                            Err(reason) => model_save.borrow_mut().note(reason),
                        }
                        shared_save.notify_host(cx);
                    }),
            );

        dialog
            .title(SharedString::from(format!("修改源 · {}", base.alias)))
            .w(px(620.0))
            .child(body)
            .footer(footer)
            .overlay_closable(false)
    });
}

/// 落库一条源（新增 / 改共用）：先过模型校验，再整行写回。
pub fn save_source(
    shared: &Shared,
    model: &Rc<RefCell<RegistryModel>>,
    row: engine::persistence::attach_sources::AttachSourceRow,
) -> Result<String, String> {
    let conn = project_db(shared)?;
    let existing = model.borrow().rows().iter().any(|other| other.id == row.id);
    let message = model.borrow_mut().put_source(row.clone())?;
    // 库里那套（`attach_sources::validate`）和界面上那套（`put_source`）是同一批规则，
    // 过不了界面就说明库里也过不了，这里直接报，不来回打两次。
    let written = if existing {
        engine::persistence::attach_sources::update(&conn, &row)
            .map_err(|error| format!("写登记失败：{error}"))?
    } else {
        engine::persistence::attach_sources::insert(&conn, &row)
            .map_err(|error| format!("写登记失败：{error}"))?;
        true // insert 不带"打到了没"：新行不存在"已经被删"的情况
    };
    if !written {
        return Err("这一行已经不在了（可能刚被删）".to_string());
    }
    Ok(format!("{message}：{}", row.alias))
}

/// 一段带标题的分组（表单与行编辑共用的小排版）。
pub fn labeled(theme: &gpui_kit::component::Theme, label: &'static str) -> impl IntoElement {
    div()
        .text_xs()
        .text_color(theme.colors.muted_foreground)
        .h(rems(1.1))
        .child(tr(label))
}
