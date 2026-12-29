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
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _};
use gpui_kit::{
    App, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div, px, rems,
};
use shared::i18n::tr;

use super::registry_model::RegistryModel;
use crate::panels::Shared;

/// 登记表的 catalog 挂在面板这条会话上（与 `mount_registered_source` 同一 owner）。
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

/// 从项目库整体重读五个面（源 / 表源 / 文件源 / 凭据 / 现状）。
pub fn load(shared: &Shared, model: &Rc<RefCell<RegistryModel>>) {
    let result = (|| -> Result<(), String> {
        let conn = project_db(shared)?;
        let rows = engine::persistence::attach_sources::list(&conn)
            .map_err(|error| format!("读登记失败：{error}"))?;
        let tables = engine::persistence::analysis_table_sources::list(&conn)
            .map_err(|error| format!("读表源失败：{error}"))?;
        let files = engine::persistence::analysis_file_sources::list(&conn)
            .map_err(|error| format!("读文件源失败：{error}"))?;
        let creds = engine::persistence::credentials::list(&conn)
            .map_err(|error| format!("读凭据失败：{error}"))?;
        let states = engine::persistence::mount_state::list(&conn)
            .map_err(|error| format!("读挂载现状失败：{error}"))?;
        let present = temp_table_names();
        model.borrow_mut().load(rows, files, creds, states);
        model.borrow_mut().set_tables(tables, present);
        Ok(())
    })();
    if let Err(reason) = result {
        model.borrow_mut().note(reason);
    }
}

/// 此刻 `memory.rds_tmp` 里真有的表名（DuckDB 事实，登记表不做第二份）。
///
/// 与面板同一个判据出处（`catalog::objects_by_schema`）：没有实例 = 空集，
/// 只表示"一张都没加载"，不会把未加载的记录当成已加载。
fn temp_table_names() -> std::collections::HashSet<String> {
    use engine::duckdb::temp_table::temp_schema::SHARED_TEMP_SCHEMA;
    engine::duckdb::catalog::objects_by_schema()
        .get(engine::analysis::materialize::MATERIALIZE_CATALOG)
        .map(|objects| {
            objects
                .iter()
                .filter(|object| object.schema == SHARED_TEMP_SCHEMA)
                .map(|object| object.name.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// 登记页 / 设置页 / 密钥窗共用的动作表：这里只接线，规则都在下面各个 `fn`。
pub fn actions(
    shared: Shared,
    model: Rc<RefCell<RegistryModel>>,
) -> super::registry_view::RegistryActions {
    use super::registry_view::RegistryActions;

    RegistryActions {
        on_tab: {
            let model = model.clone();
            let shared = shared.clone();
            Rc::new(move |tab, _window, cx| {
                model.borrow_mut().set_tab(tab);
                shared.notify_host(cx);
            })
        },
        on_add_source: {
            let shared = shared.clone();
            let model = model.clone();
            Rc::new(move |window, cx| open_source_form(window, cx, shared.clone(), model.clone()))
        },
        on_add_file: {
            let shared = shared.clone();
            let model = model.clone();
            Rc::new(move |window, cx| {
                super::file_form_window::open_file_form(
                    shared.clone(),
                    model.clone(),
                    None,
                    window,
                    cx,
                )
            })
        },
        on_add_cred: {
            let shared = shared.clone();
            let model = model.clone();
            Rc::new(move |window, cx| open_cred_picker(window, cx, shared.clone(), model.clone()))
        },
        on_edit_source: {
            let shared = shared.clone();
            let model = model.clone();
            Rc::new(move |id, window, cx| {
                open_source_edit(window, cx, shared.clone(), model.clone(), id)
            })
        },
        on_toggle_source: {
            let shared = shared.clone();
            let model = model.clone();
            Rc::new(move |id, enabled, _window, cx| {
                set_enabled(&shared, &model, id, enabled);
                shared.notify_host(cx);
            })
        },
        on_delete_source: {
            let shared = shared.clone();
            let model = model.clone();
            Rc::new(move |id, _window, cx| {
                delete_source(&shared, &model, id);
                shared.notify_host(cx);
            })
        },
        on_mount_source: {
            let shared = shared.clone();
            let model = model.clone();
            Rc::new(move |id, _window, cx| {
                match mount(&shared, &model, id) {
                    Ok(message) => model.borrow_mut().note(message),
                    Err(reason) => model.borrow_mut().note(reason),
                }
                shared.notify_host(cx);
            })
        },
        on_unmount_source: {
            let shared = shared.clone();
            let model = model.clone();
            Rc::new(move |id, _window, cx| {
                unmount(&shared, &model, id);
                shared.notify_host(cx);
            })
        },
        on_edit_file: {
            let shared = shared.clone();
            let model = model.clone();
            Rc::new(move |id, window, cx| {
                super::file_form_window::open_file_form(
                    shared.clone(),
                    model.clone(),
                    Some(id.to_string()),
                    window,
                    cx,
                )
            })
        },
        on_delete_file: {
            let shared = shared.clone();
            let model = model.clone();
            Rc::new(move |id, _window, cx| {
                if let Err(reason) = delete_file(&shared, &model, id) {
                    model.borrow_mut().note(reason);
                }
                shared.notify_host(cx);
            })
        },
        on_edit_cred: {
            let shared = shared.clone();
            let model = model.clone();
            Rc::new(move |id, window, cx| {
                // 类型的键集不一样：先在库里认出行，再把整行交给凭据表单（留空 = 不改密文）
                let Some(cred) = project_db(&shared).ok().and_then(|conn| {
                    engine::persistence::credentials::find(&conn, id)
                        .ok()
                        .flatten()
                }) else {
                    model.borrow_mut().note("这条凭据已经不在了");
                    return;
                };
                let kind = cred.secret_type.clone();
                crate::components::cred_manager::open_cred_form_window(
                    shared.clone(),
                    model.clone(),
                    &kind,
                    Some(cred),
                    window,
                    cx,
                );
            })
        },
        on_delete_cred: {
            let shared = shared.clone();
            let model = model.clone();
            Rc::new(move |id, _window, cx| {
                delete_cred(&shared, &model, id);
                shared.notify_host(cx);
            })
        },
        // 表源三个动作都复用表层那一套实现（同名 = 同一张表，两处不能各写一份）
        on_reload_table: {
            let shared = shared.clone();
            Rc::new(move |name, _window, cx| {
                crate::components::data_objects_load::reload_table_source(&shared, name, cx);
            })
        },
        on_rename_table: {
            let shared = shared.clone();
            Rc::new(move |name, window, cx| {
                crate::components::data_objects_load::open_rename_temp_dialog(
                    &shared, name, window, cx,
                );
            })
        },
        on_delete_table: {
            let shared = shared.clone();
            Rc::new(move |name, _window, cx| {
                crate::components::data_objects_load::drop_temp_source(&shared, name, cx);
            })
        },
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
        // 依赖这个别名的表源：删了就重放不出来，先说清楚再删（不阻断）
        let dependents =
            crate::components::data_objects_load::catalog_dependents(shared, &row.alias);
        let cred = cred_with_keys(&conn, row.cred_id.as_deref())?.map(|(cred, _)| cred);
        engine::duckdb::federation::attach_mount::unmount_row(OWNER, &row.alias, cred.as_ref())?;
        engine::persistence::attach_sources::delete(&conn, id)
            .map_err(|error| format!("删登记失败：{error}"))?;
        let _ = engine::persistence::mount_state::forget(
            &conn,
            engine::persistence::mount_state::OwnerKind::Attach,
            id,
        );
        let message = format!("已删除「{}」，运行态已卸下", row.alias);
        Ok(if dependents.is_empty() {
            message
        } else {
            crate::components::data_objects_load::impact_line(&message, &dependents)
        })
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
pub fn mount(
    shared: &Shared,
    model: &Rc<RefCell<RegistryModel>>,
    id: &str,
) -> Result<String, String> {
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
    model
        .borrow_mut()
        .note(format!("「{alias}」已挂上（{OWNER} 会话）"));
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

/// 删一条文件源登记：只删这一行；会话里已经建出来的 `src_<slug>` schema 要等重建/重进项目才消失。
pub fn delete_file(
    shared: &Shared,
    model: &Rc<RefCell<RegistryModel>>,
    id: &str,
) -> Result<String, String> {
    let name = model
        .borrow()
        .file(id)
        .map(|row| row.display_name.clone())
        .unwrap_or_else(|| id.to_string());
    let conn = project_db(shared)?;
    // 依赖这个 schema 的表源：登记删了，重载时也没法靠登记把 schema 装回来，先说清楚（不阻断）
    let schema = model
        .borrow()
        .file(id)
        .map(|row| row.schema_name.clone())
        .unwrap_or_default();
    let dependents = if schema.is_empty() {
        Vec::new()
    } else {
        crate::components::data_objects_load::file_source_dependents(shared, &schema)
    };
    let hit = engine::persistence::analysis_file_sources::delete(&conn, id)
        .map_err(|error| format!("删文件源失败：{error}"))?;
    if !hit {
        return Err("这一行已经不在了".to_string());
    }
    model.borrow_mut().delete_file(id);
    let message = if dependents.is_empty() {
        format!("已删除文件源「{name}」：会话里已建出的 schema 要重建才消失")
    } else {
        crate::components::data_objects_load::impact_line(
            &format!("已删除文件源「{name}」：会话里已建出的 schema 要重建才消失"),
            &dependents,
        )
    };
    model.borrow_mut().note(message.clone());
    Ok(message)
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
            Ok(()) => model.delete_cred(id),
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
) -> Result<
    Option<(
        engine::persistence::credentials::CredentialRow,
        engine::persistence::credentials::SecretKeys,
    )>,
    String,
> {
    let Some(id) = cred_id else {
        return Ok(None);
    };
    let cred = engine::persistence::credentials::find(conn, id)
        .map_err(|error| format!("读凭据失败：{error}"))?
        .ok_or_else(|| "这一行挂的凭据已经不在了（先修好凭据再挂）".to_string())?;
    let keys = engine::persistence::credentials::decode_keys_for_conn(&cred.keys_enc, conn)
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
                        // 表单是**独立小窗**（字段数随类型变，且要能对着登记行填）
                        crate::components::cred_manager::open_cred_form_window(
                            shared.clone(),
                            model.clone(),
                            kind,
                            None,
                            window,
                            cx,
                        );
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

/// 表单落库：校验 → 加密 → 写 `analysis_credentials` → 回灌模型。
///
/// `edit_id` 有值 = 改一条：**从旧字段起底再叠新值**，口令留空不会把旧口令抹掉。
#[allow(clippy::too_many_arguments)]
pub(crate) fn save_cred(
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
        .and_then(|enc| engine::persistence::credentials::decode_keys_for_conn(enc, &conn).ok())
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
        keys_enc: engine::persistence::credentials::encode_keys_for_conn(&keys, &conn)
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

/// 「增加源」：开一张**真实小窗**表单（一行 = 一条登记，下方带 ATTACH 预览）。
///
/// 表单与落库都在 `source_form_window`（insert / update 直写 `analysis_attach_sources`）；
/// 这里保留旧签名好让登记页 / 面板两处调用点先不动，`model` 不再需要——
/// 保存后靠 `Shared::notify_host` 让登记页重新读库。
pub fn open_source_form(
    window: &mut Window,
    cx: &mut App,
    shared: Shared,
    _model: Rc<RefCell<RegistryModel>>,
) {
    crate::components::add_source::source_form_window::open_source_form(shared, None, window, cx);
}

/// 行内「修改」一条源：还是同一张表单，只是带上这一行的 id（别名 / 参数 / 凭据 / 启用位）。
pub fn open_source_edit(
    window: &mut Window,
    cx: &mut App,
    shared: Shared,
    _model: Rc<RefCell<RegistryModel>>,
    id: &str,
) {
    crate::components::add_source::source_form_window::open_source_form(
        shared,
        Some(id.to_string()),
        window,
        cx,
    );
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
