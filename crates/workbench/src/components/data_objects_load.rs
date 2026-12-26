//! 数据对象面板的**挂载 / 卸载 / 改名**动作（不含「加源」）。
//!
//! 「加源」的新入口是向导：`components/add_source`（两种源、四步、SQL 预检 + 执行，
//! 口径见 `docs/architecture/layout/add-source-spec.md`）。旧的「加源对话框」
//! （`LoadScope` / `open_load_*` / `confirm` / `mark_connections`）2026-12-19 已退役，
//! 本文件只剩面板行上的动作：
//!
//! - **网络连接**挂载 / 卸载（`mount_network_source` / `unmount_network_source`），
//!   挂载前过项目策略闸，拒绝时给「启用并继续」；挂载**一律按登记行**走
//!   `attach_mount::mount_connection`（与登记页、编辑器加速档同一条路：行 + 凭据 = 唯一参数来源），
//!   卸载走 `unmount_conn`（内部 `USE memory; DETACH`），不另造链路；
//! - **catalog 改名**（`open_rename_catalog_dialog`，已挂载要 DETACH + 新名重挂）。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{App, Window};

use super::data_objects;
use crate::panels::Shared;

/// 用资产某一历史版本的内容做一次分析（版本对话框「用 vN 分析…」）。
///
/// 铁律 D17：历史版本**不平铺进数据对象清单**，要看旧数就走这个二级入口。
/// 三件事必须守住：
/// 1. **只读**：从该版本 manifest 物化到 `.RSmeta/cas/materialized/versions/<id>/v<N>/`，本体与版本行都不动；
/// 2. **不覆盖当前版本**：副本与原文件同名，`alias_for` 会算出同一个 `f_*`，所以这里
///    用 `f_<stem>_v<N>` 的显式别名（`load_file_as_global` / `load_database_as_global`），
///    当前版本那行原样留着；
/// 3. 挂进进程单例（会话级），面板的「已加载」行据此多一行，切项目随 `f_*` 一起清掉。
pub fn analyze_asset_version(
    shared: &Shared,
    resource_id: &str,
    name: &str,
    version: i32,
    cx: &mut App,
) {
    let Some(root) = shared.project_root() else {
        shared.say_error("还没有打开项目".to_string(), cx);
        return;
    };
    let rt = match crate::services::nav_runtime::bridge_runtime() {
        Ok(rt) => rt,
        Err(error) => {
            shared.say_error(format!("异步运行时不可用：{error}"), cx);
            return;
        }
    };
    let copy = match rt.block_on(analytics_resource::version_file(root, resource_id, version)) {
        Ok(copy) => copy,
        Err(error) => {
            shared.say_error(format!("读历史副本失败：{error}"), cx);
            return;
        }
    };
    let Some(path) = copy else {
        shared.say_error(
            format!("「{name}」v{version} 没有内容副本（可能已被保留策略裁剪）"),
            cx,
        );
        return;
    };
    let Some(path_text) = path.to_str() else {
        shared.say_error("历史副本路径里有非 UTF-8 字符，无法分析".to_string(), cx);
        return;
    };

    // 数据库文件（`.duckdb` / `.sqlite`）走 ATTACH（与挂载同一口径）；其余走文件视图。
    let alias = format!(
        "{}_v{version}",
        engine::duckdb::file_view::alias_for(path_text)
    );
    let outcome = if engine::duckdb::file_view::is_database_file(path_text) {
        engine::duckdb::file_view::load_database_as_global(path_text, &alias)
    } else {
        engine::duckdb::file_view::load_file_as_global(path_text, &alias)
    };
    match outcome {
        Ok(()) => {
            let collected = data_objects::collect(shared);
            *shared.data_objects.borrow_mut() = data_objects::objects(&collected);
            shared.mark_data_objects_dirty(cx);
            shared.say(
                format!("已用「{name}」v{version} 分析：{alias}（本体与版本都没动）"),
                cx,
            );
        }
        Err(error) => shared.say_error(format!("用 v{version} 分析失败：{error}"), cx),
    }
}

/// 把一条**网络连接**在分析实例上挂起来（源段右键「挂载」、加源向导「执行」共用）。
///
/// 参数**只来自登记行 + 凭据**：连接记录里的 host / port / 口令不参与——同一别名只能有一套
/// 参数，两套就是两个真相。所以这里只做三件事：读到这一行（`data_type` 给策略闸用）→
/// 过项目策略闸 → `attach_mount::mount_connection`（内部：找行 / 补启用 / 解凭据 /
/// `ATTACH` / 写挂载现状），不自己拼 ATTACH，也不从连接记录取地址。
///
/// 登记行不存在时明确报错而不是顺手造一行：造行是加源 / 连接保存那条路的职责，
/// 在这里造会让「用户以为自己在挂载，其实同时改了登记表」。
pub fn mount_network_source(shared: &Shared, conn_id: &str, cx: &mut App, window: &mut Window) {
    match mount_registered_source(shared, conn_id, window, cx) {
        Ok(alias) => shared.say(
            format!("已挂载 {conn_id}（本地加速档，catalog 名 {alias}）"),
            cx,
        ),
        Err(reason) => shared.say_error(reason, cx),
    }
}

/// 同 [`mount_network_source`]，但把结果交回去（加源向导要写在自己的第 4 步里）。
pub fn mount_registered_source(
    shared: &Shared,
    conn_id: &str,
    window: &mut Window,
    cx: &mut App,
) -> Result<String, String> {
    use engine::persistence::attach_sources;

    let root = shared
        .project_root()
        .ok_or_else(|| "还没有打开项目：源登记表在项目库里".to_string())?;
    let db = engine::persistence::analysis_sources::open_in_project(&root)
        .map_err(|error| format!("打开项目库失败：{error}"))?;
    let row = attach_sources::find_by_conn(&db, conn_id)
        .map_err(|error| format!("读源登记失败：{error}"))?
        .ok_or_else(|| {
            format!("连接 {conn_id} 还没有源登记行：先在源段加一行（别名默认用连接 id）")
        })?;

    // **策略层**：这个项目启用这类能力了吗？（字节有没有是另一件事，见引擎 `extensions`）
    //
    // 拦下不直接失败：给一个「启用并继续」——写的是项目的 `engine_extensions.policy`，
    // 写成功后立刻重走一遍挂载（能力层那时才会去 LOAD / 缺文件才 INSTALL）。
    if let Some((extension, label)) =
        engine::duckdb::accel::AccelKind::federable_ability_of(&row.data_type)
        && let Err(denied) = engine::duckdb::extensions::project_gate_by_extension(
            Some(root.as_path()),
            extension,
            label,
        )
    {
        offer_enable_ability(shared, conn_id, denied, window, cx);
        return Err("本项目还没启用这个能力：已弹出「启用并继续」，启用后再点一次执行".to_string());
    }

    let outcome = engine::duckdb::federation::attach_mount::mount_connection(
        engine::duckdb::federation::attach_mount::DATA_OBJECTS_OWNER,
        "数据面板",
        conn_id,
    );
    // 失败也要刷：源层图标第三态（红）读的就是刚写进去的那句失败原话
    refresh(shared, cx);
    outcome
}

/// 策略层拒绝后的「拦一下 + 一键启用」对话框。
///
/// 为什么不硬拒：项目没启用 ≠ 本机没装。硬拒只会把用户推到扩展管理页去手动找文件、
/// 手写 policy；而这里已经知道**要启用哪一个**，一次点击就能写对。
///
/// 两个按钮的分工：主按钮写 policy 然后**立刻重走挂载**（用户点的是"继续"，不是"改配置"）；
/// 次按钮什么都不写，面板保持原样（那条源还是挂不上，但项目配置没被悄悄改）。
fn offer_enable_ability(
    shared: &Shared,
    conn_id: &str,
    denied: engine::duckdb::extensions::ProjectGateDenied,
    window: &mut Window,
    cx: &mut App,
) {
    use gpui_kit::base::StyledExt as _;
    use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
    use gpui_kit::component::dialog::DialogFooter;
    use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
    use gpui_kit::{ParentElement as _, Styled as _, div};

    let shared = shared.clone();
    let conn_id = conn_id.to_string();
    let title = format!("项目未启用「{}」", denied.label);
    let body = denied.message();
    // 与拦截用的是同一个「当前项目」（`duckdb_root::current_project`）：用户在弹窗停留期间
    // 切了项目也不会写到别的项目里——写的是开窗那一刻的项目策略。
    let project_root = shared::duckdb_root::current_project();
    let extension = denied.extension.clone();

    window.open_dialog(cx, move |dialog, _window, cx| {
        let muted = cx.theme().colors.muted_foreground;
        let shared = shared.clone();
        let conn_id = conn_id.clone();
        let project_root = project_root.clone();
        let extension = extension.clone();

        let content = div().v_flex().w_full().gap_2().child(body.clone()).child(
            div()
                .text_xs()
                .text_color(muted)
                .child("启用只写当前项目的开关，不动扩展文件本身；下载仍由扩展管理面负责。"),
        );

        let cancel = Button::new("ability-gate-cancel")
            .label("先不启用")
            .on_click(|_, window, cx| window.close_dialog(cx));

        let confirm = Button::new("ability-gate-enable")
            .label("启用并继续")
            .with_variant(ButtonVariant::Primary)
            .on_click(move |_, window, cx| {
                match engine::duckdb::extensions::enable_project_ability(
                    project_root.as_deref(),
                    &extension,
                ) {
                    Ok(()) => {
                        window.close_dialog(cx);
                        // 策略已放行 → 重走挂载（能力层这时才会 LOAD，缺文件才 INSTALL）
                        mount_network_source(&shared, &conn_id, cx, window);
                    }
                    Err(error) => {
                        window.close_dialog(cx);
                        shared.say_error(format!("启用失败：{error}"), cx);
                    }
                }
            });

        dialog
            .title(title.clone())
            .child(super::dialog_helpers::standard_dialog_body(content))
            .footer(DialogFooter::new().child(cancel).child(confirm))
    });
}

/// 卸下一条网络连接在**分析实例**上的挂载（源段右键「卸载」）：只断挂载，不动连接本身。
///
/// 面板不代表任何文档会话（`acting = None`）：只要还有文档在用它，`unmount_conn` 会拒绝
/// 并把「谁在用」写进错误原话，这里原样弹给用户（别吞成"卸载失败"）。
pub fn unmount_network_source(shared: &Shared, conn_id: &str, cx: &mut App) {
    let outcome = engine::duckdb::instance::current()
        .map(|instance| instance.unmount_conn(conn_id, None))
        .unwrap_or(Ok(false));
    match outcome {
        Ok(true) => {
            refresh(shared, cx);
            shared.say(format!("已卸载 {conn_id}（连接本身没断）"), cx);
        }
        Ok(false) => shared.say_error(format!("{conn_id} 没有挂载可卸"), cx),
        Err(reason) => shared.say_error(format!("卸载失败：{reason}"), cx),
    }
}

/// 源根「删除」：卸载并摘除登记行（拍板 B）。连接记录本身保留，凭据不动。
pub fn deregister_source(shared: &Shared, conn_id: &str, cx: &mut App) {
    let Some(root) = shared.project_root() else {
        shared.say_error("还没有打开项目，撤登记不落在任何项目里", cx);
        return;
    };
    match engine::analysis::registration::deregister_conn(&root, conn_id) {
        Ok(()) => {
            refresh(shared, cx);
            shared.say(format!("已删除源 {conn_id}（连接记录保留）"), cx);
        }
        Err(reason) => shared.say_error(format!("删除失败：{reason}"), cx),
    }
}

/// 源层右键「挂载」：按**登记行别名**挂一条。
///
/// 一条登记行就是一次 `ATTACH` 的完整参数（`AS 前` 的键值对 + `AS 后` 的 type/选项 +
/// 可选凭据），挂载就是把它拼出来执行——与加源窗口登记页里那个「挂载」按钮走
/// **同一条** `attach_mount::mount_row`，不另立一套。
pub fn mount_attach_source(shared: &Shared, alias: &str, cx: &mut App) {
    match mount_attach_row(shared, alias) {
        Ok(message) => {
            refresh(shared, cx);
            shared.say(message, cx);
        }
        Err(reason) => {
            // 失败也要刷新：图标要立刻变红（`analysis_mount_state` 刚写进失败原话）
            refresh(shared, cx);
            shared.say_error(reason, cx);
        }
    }
}

fn mount_attach_row(shared: &Shared, alias: &str) -> Result<String, String> {
    use engine::persistence::{attach_sources, credentials, mount_state};
    let root = shared
        .project_root()
        .ok_or_else(|| "还没有打开项目：登记不落在任何项目里".to_string())?;
    let conn = engine::persistence::analysis_sources::open_in_project(&root)
        .map_err(|error| format!("打开项目库失败：{error}"))?;
    let row = attach_sources::list(&conn)
        .map_err(|error| format!("读登记失败：{error}"))?
        .into_iter()
        .find(|row| row.alias == alias)
        .ok_or_else(|| format!("登记表里没有别名「{alias}」（可能刚被删）"))?;
    if !row.enabled {
        return Err(format!("「{alias}」是停用状态：先右键「启用登记」再挂"));
    }
    let pair = match row.cred_id.as_deref() {
        Some(id) => {
            let cred = credentials::find(&conn, id)
                .map_err(|error| format!("读凭据失败：{error}"))?
                .ok_or_else(|| "这一行挂的凭据已经不在了（先修好凭据再挂）".to_string())?;
            let keys = credentials::decode_keys_for_conn(&cred.keys_enc, &conn)
                .map_err(|_| "凭据解不开（换过机器 / 换过数据目录的密钥），需要重填".to_string())?;
            Some((cred, keys))
        }
        None => None,
    };
    let mounted = engine::duckdb::federation::attach_mount::mount_row(
        engine::duckdb::federation::attach_mount::DATA_OBJECTS_OWNER,
        "数据面板",
        &row,
        pair.as_ref().map(|(cred, keys)| (cred, keys)),
    )
    .inspect_err(|reason| {
        // 失败原话落库：源层图标第三态（红）读的就是它，面板重启后也还看得见
        let _ = mount_state::mark_failed(&conn, mount_state::OwnerKind::Attach, &row.id, reason);
    })?;
    let fingerprint =
        engine::duckdb::federation::replay::fingerprint(&row, pair.as_ref().map(|(cred, _)| cred));
    mount_state::mark_mounted(&conn, mount_state::OwnerKind::Attach, &row.id, &fingerprint)
        .map_err(|error| format!("刷新挂载现状失败：{error}"))?;
    Ok(format!("「{mounted}」已挂上"))
}

/// 源行右键「编辑登记」：按别名找到稳定登记 id，再打开单源表单。
///
/// 顶部工具栏的大入口保留完整向导；面板行内编辑不是新增向导，必须直接落到这一行的表单。
pub fn open_source_editor_by_alias(
    shared: &Shared,
    alias: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let id = (|| -> Result<Option<String>, String> {
        let root = shared
            .project_root()
            .ok_or_else(|| "还没有打开项目：源登记在项目库里".to_string())?;
        let conn = engine::persistence::analysis_sources::open_in_project(&root)
            .map_err(|error| format!("打开项目库失败：{error}"))?;
        Ok(engine::persistence::attach_sources::list(&conn)
            .map_err(|error| format!("读登记失败：{error}"))?
            .into_iter()
            .find(|row| row.alias == alias)
            .map(|row| row.id))
    })();

    match id {
        Ok(Some(id)) => {
            crate::components::add_source::source_form_window::open_source_form(
                shared.clone(),
                Some(id),
                window,
                cx,
            );
        }
        Ok(None) => shared.say_error(format!("登记表里没有别名「{alias}」（可能刚被删）"), cx),
        Err(reason) => shared.say_error(reason, cx),
    }
}

/// 文件源行右键「编辑源配置」：按 schema 反查文件源登记 id，再打开单文件源表单。
pub fn open_file_editor_by_schema(
    shared: &Shared,
    schema: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let id = (|| -> Result<Option<String>, String> {
        let root = shared
            .project_root()
            .ok_or_else(|| "还没有打开项目：文件源登记在项目库里".to_string())?;
        let rows = engine::persistence::analysis_file_sources::list_in_project(&root)
            .map_err(|error| format!("读文件源登记失败：{error}"))?;
        Ok(rows
            .into_iter()
            .find(|row| row.schema_name == schema)
            .map(|row| row.id))
    })();

    match id {
        Ok(Some(id)) => {
            crate::components::add_source::file_form_window::open_file_form_detached(
                shared.clone(),
                Some(id),
                window,
                cx,
            );
        }
        Ok(None) => shared.say_error(
            format!("文件源「{schema}」还没有可编辑的登记行；内置源可先使用重命名。"),
            cx,
        ),
        Err(reason) => shared.say_error(reason, cx),
    }
}

/// 源层右键「卸载」：`DETACH` + 归还临时 secret，登记行不动。
pub fn unmount_attach_source(shared: &Shared, alias: &str, cx: &mut App) {
    use engine::persistence::{attach_sources, credentials, mount_state};
    let result = (|| -> Result<String, String> {
        let root = shared
            .project_root()
            .ok_or_else(|| "还没有打开项目：登记不落在任何项目里".to_string())?;
        let conn = engine::persistence::analysis_sources::open_in_project(&root)
            .map_err(|error| format!("打开项目库失败：{error}"))?;
        let row = attach_sources::list(&conn)
            .map_err(|error| format!("读登记失败：{error}"))?
            .into_iter()
            .find(|row| row.alias == alias)
            .ok_or_else(|| format!("登记表里没有别名「{alias}」"))?;
        let cred = match row.cred_id.as_deref() {
            Some(id) => {
                credentials::find(&conn, id).map_err(|error| format!("读凭据失败：{error}"))?
            }
            None => None,
        };
        engine::duckdb::federation::attach_mount::unmount_row(
            engine::duckdb::federation::attach_mount::DATA_OBJECTS_OWNER,
            &row.alias,
            cred.as_ref(),
        )?;
        mount_state::mark_unmounted(&conn, mount_state::OwnerKind::Attach, &row.id)
            .map_err(|error| format!("刷新挂载现状失败：{error}"))?;
        Ok(format!("「{alias}」已卸下（登记还在）"))
    })();
    refresh(shared, cx);
    match result {
        Ok(message) => shared.say(message, cx),
        Err(reason) => shared.say_error(reason, cx),
    }
}

/// 源层右键「删除登记」：**先卸运行态再删行**（卸不掉就留着行，别制造"看得见摸不着"）。
pub fn deregister_attach_source(shared: &Shared, alias: &str, cx: &mut App) {
    use engine::persistence::{attach_sources, credentials, mount_state};
    let result = (|| -> Result<String, String> {
        let root = shared
            .project_root()
            .ok_or_else(|| "还没有打开项目：登记不落在任何项目里".to_string())?;
        let conn = engine::persistence::analysis_sources::open_in_project(&root)
            .map_err(|error| format!("打开项目库失败：{error}"))?;
        let row = attach_sources::list(&conn)
            .map_err(|error| format!("读登记失败：{error}"))?
            .into_iter()
            .find(|row| row.alias == alias)
            .ok_or_else(|| format!("登记表里没有别名「{alias}」"))?;
        let cred = match row.cred_id.as_deref() {
            Some(id) => {
                credentials::find(&conn, id).map_err(|error| format!("读凭据失败：{error}"))?
            }
            None => None,
        };
        engine::duckdb::federation::attach_mount::unmount_row(
            engine::duckdb::federation::attach_mount::DATA_OBJECTS_OWNER,
            &row.alias,
            cred.as_ref(),
        )?;
        attach_sources::delete(&conn, &row.id).map_err(|error| format!("删登记失败：{error}"))?;
        let _ = mount_state::forget(&conn, mount_state::OwnerKind::Attach, &row.id);
        Ok(format!("已删除登记「{alias}」"))
    })();
    refresh(shared, cx);
    match result {
        Ok(message) => shared.say(message, cx),
        Err(reason) => shared.say_error(reason, cx),
    }
}

/// 删掉一张表层临时表（结果集 `result:` / 载入副本 `load:`）：DROP `rds_tmp` + 销登记。
///
/// 记录驱动之后**两边都要清**：只 DROP 不销登记，面板会留一行"未加载"（用户以为没删掉）；
/// 只销登记不 DROP，表会变成没人认识的孤儿。表本来就不在（重启后）也照样销登记——
/// 这条动作的语义是"这张表我不要了"，不是"删这个库对象"。
///
/// 只覆盖进程级临时表；项目分析库里的表（`project:` / `asset:`）不在这条路径上，
/// 后端包装未接前不开放删除。
pub fn drop_temp_source(shared: &Shared, name: &str, cx: &mut App) {
    let outcome = engine::duckdb::instance::current()
        .map(|instance| instance.drop_temp(name))
        .unwrap_or(Ok(false));
    // 记录只在项目库里有；没项目就没有记录要销
    let dropped_record = shared
        .project_root()
        .and_then(|project| {
            engine::persistence::analysis_table_sources::open_in_project(&project).ok()
        })
        .map(|conn| {
            engine::persistence::analysis_table_sources::delete(&conn, name).unwrap_or(false)
        })
        .unwrap_or(false);
    let dropped = matches!(outcome, Ok(true));
    match outcome {
        Err(reason) if !dropped_record => shared.say_error(format!("删除失败：{reason}"), cx),
        _ if dropped || dropped_record => {
            refresh(shared, cx);
            shared.say(format!("已删除临时表 {name}"), cx);
        }
        _ => shared.say_error(format!("{name} 已不存在"), cx),
    }
}

/// 哪些表源的配方依赖这张临时表（改名 / 删除前的**通知**，不阻断）。
///
/// 只看 `kind = temp` 的依赖：别名与表名可能撞字面，catalog 依赖跟这张表的改名无关。
/// 读项目库失败 = 没有影响面可报（不拦用户的操作，只是少一句提示）。
pub fn temp_dependents(shared: &Shared, name: &str) -> Vec<String> {
    let Some(project) = shared.project_root() else {
        return Vec::new();
    };
    let rows: Vec<(String, String)> =
        engine::persistence::analysis_table_sources::list_in_project(&project)
            .unwrap_or_default()
            .into_iter()
            .map(|row| (row.table_name, row.requires_json))
            .collect();
    engine::duckdb::temp_table::requires::temp_dependents(&rows, name)
}

/// 哪些表源的配方依赖这个**源（catalog 别名）**（删源 / 改别名前的通知，不阻断）。
pub fn catalog_dependents(shared: &Shared, alias: &str) -> Vec<String> {
    dependents_of(shared, |rows| {
        engine::duckdb::temp_table::requires::catalog_dependents(rows, alias)
    })
}

/// 哪些表源的配方依赖这个**文件源 schema**（删文件源 / 改 schema 前的通知，不阻断）。
pub fn file_source_dependents(shared: &Shared, schema: &str) -> Vec<String> {
    dependents_of(shared, |rows| {
        engine::duckdb::temp_table::requires::file_source_dependents(rows, schema)
    })
}

/// 反查的公共读法：读一次记录表，交给引擎侧按依赖种类挑。
fn dependents_of(
    shared: &Shared,
    pick: impl Fn(&[(String, String)]) -> Vec<String>,
) -> Vec<String> {
    let Some(project) = shared.project_root() else {
        return Vec::new();
    };
    let rows: Vec<(String, String)> =
        engine::persistence::analysis_table_sources::list_in_project(&project)
            .unwrap_or_default()
            .into_iter()
            .map(|row| (row.table_name, row.requires_json))
            .collect();
    pick(&rows)
}

/// 「影响 N 处」的一句话：先说后果，再点名依赖者（用户据此决定要不要继续）。
pub fn impact_line(consequence: &str, dependents: &[String]) -> String {
    format!(
        "{consequence}。有 {} 张表把它当原料：{}",
        dependents.len(),
        dependents.join("、")
    )
}

/// 清空一张表层临时表：只删行、保留表与登记（不清空持久表）。
pub fn truncate_temp_source(shared: &Shared, name: &str, cx: &mut App) {
    let outcome = engine::duckdb::instance::current()
        .map(|instance| instance.truncate_temp(name))
        .unwrap_or(Err("分析实例还没建立".to_string()));
    match outcome {
        Ok(()) => {
            refresh(shared, cx);
            shared.say(format!("已清空临时表 {name}"), cx);
        }
        Err(reason) => shared.say_error(format!("清空失败：{reason}"), cx),
    }
}

/// 按配方重新加载一张表层临时表（重启后表没了，记录还在时唯一的路）。
///
/// 顺序与落表一致：先建表、再写记录。失败**不删记录**——配方是用户资产，
/// 只把失败原话写进 `last_error`（面板行的副标题会显示"加载失败 · 原因"）。
///
/// 表名用记录里的裸名（`create_from_sql_named`）：配方里能被改的只有表名，
/// 库里的表必须跟着它走；撞名按覆盖，残留旧表由引擎侧先 `DROP TABLE IF EXISTS`。
pub fn reload_table_source(shared: &Shared, name: &str, cx: &mut App) {
    let Some(project) = shared.project_root() else {
        shared.say_error("还没有打开项目：表源登记在项目库里".to_string(), cx);
        return;
    };
    let record = engine::persistence::analysis_table_sources::list_in_project(&project)
        .unwrap_or_default()
        .into_iter()
        .find(|row| row.table_name == name);
    let Some(record) = record else {
        shared.say_error(format!("{name} 没有登记过，无法重建"), cx);
        return;
    };
    let outcome = (|| {
        let instance = engine::duckdb::instance::instance()
            .map_err(|reason| format!("分析实例起不来：{reason}"))?;
        // 配方依赖先就位：点到的源此刻没挂就按登记行挂回去（复现的前提是"源在"）。
        // 挂不回来的（没登记 / 凭据没了 / ATTACH 失败）只记下来，不在这里编原因。
        let deps = engine::duckdb::temp_table::requires::parse(&record.requires_json);
        let attached = engine::duckdb::catalog::attached_aliases();
        let registry_rows = engine::persistence::analysis_sources::open_in_project(&project)
            .ok()
            .and_then(|db| engine::persistence::attach_sources::list(&db).ok())
            .unwrap_or_default();
        let file_rows = engine::persistence::analysis_file_sources::list_in_project(&project)
            .unwrap_or_default();
        let mut missing: Vec<String> = Vec::new();
        for dep in &deps {
            let engine::duckdb::temp_table::requires::RecipeDep::Catalog { catalog } = dep else {
                continue;
            };
            if attached
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(catalog))
            {
                continue;
            }
            let conn_id = registry_rows
                .iter()
                .find(|row| row.alias.eq_ignore_ascii_case(catalog))
                .and_then(|row| row.conn_id.clone());
            match conn_id {
                Some(conn_id) => {
                    if let Err(reason) = engine::duckdb::federation::attach_mount::mount_connection(
                        engine::duckdb::federation::attach_mount::DATA_OBJECTS_OWNER,
                        "表源重载",
                        &conn_id,
                    ) {
                        missing.push(format!("{catalog}（挂载失败：{reason}）"));
                    }
                }
                // 手写行（没有连接记录）/ 会话级源：这里没有可重放的身份
                None => missing.push(format!("{catalog}（没有可重放的连接，先手工挂上）")),
            }
        }
        // 链式依赖的另一半：配方点到的**表源**若没加载，重跑必然报 does not exist——
        // 判据与词汇表同源：有 `analysis_table_sources` 记录 **且** 此刻真在 `rds_tmp` 里。
        // 不递归重载（会成环 / 雪崩），只在失败原话里点名。
        let in_rds_tmp = engine::duckdb::catalog::temp_table_names();
        let present: Vec<String> =
            engine::persistence::analysis_table_sources::list_in_project(&project)
                .unwrap_or_default()
                .into_iter()
                .map(|row| row.table_name)
                .filter(|table| {
                    in_rds_tmp
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(table))
                })
                .collect();
        let missing_temps: Vec<String> = deps
            .iter()
            .filter_map(|dep| match dep {
                engine::duckdb::temp_table::requires::RecipeDep::Temp { table } => Some(table),
                _ => None,
            })
            .filter(|table| !present.iter().any(|name| name.eq_ignore_ascii_case(table)))
            .cloned()
            .collect();
        // 重载会话：与面板其余动作同一 owner，会话级状态（已挂的源、search_path）保持一致
        let session = instance
            .ensure_session(
                engine::duckdb::federation::attach_mount::DATA_OBJECTS_OWNER,
                "表源重载",
            )
            .map_err(|reason| format!("重载会话开不起来：{reason}"))?;
        // 文件源依赖：`src_x` 是 `memory` 里的 schema，进程重启就没了（内置 `project` /
        // `global` 由启动重放兜着，用户的 `src_*` 没有重放）。按登记行的 DDL 原样重装一次；
        // DDL 是源定义原文，重放不改配方、不猜结构。
        for dep in &deps {
            let engine::duckdb::temp_table::requires::RecipeDep::FileSource { schema } = dep else {
                continue;
            };
            if engine::duckdb::catalog::schema_present(
                engine::analysis::materialize::MATERIALIZE_CATALOG,
                schema,
            ) {
                continue;
            }
            let row = file_rows
                .iter()
                .find(|row| row.schema_name.eq_ignore_ascii_case(schema));
            match row {
                Some(row) if !row.sql_text.trim().is_empty() => {
                    let sql = row.sql_text.clone();
                    if let Err(reason) = session
                        .with_connection(|conn| conn.execute_batch(&sql).map_err(|e| e.to_string()))
                    {
                        missing.push(format!("文件源 {schema}（重装失败：{reason}）"));
                    }
                }
                _ => missing.push(format!("文件源 {schema}（没有登记的 DDL，先重装文件源）")),
            }
        }
        let handle = engine::analysis::kernel::SessionHandle::Instance {
            session,
            label: "表源重载",
        };
        engine::analysis::result_set::create_from_sql_named(
            &handle,
            &record.sql_text,
            &record.table_name,
        )
        .map_err(|reason| {
            let mut message = format!("重新加载失败：{reason}");
            if !missing.is_empty() {
                message.push_str(&format!("｜缺源：{}", missing.join("、")));
            }
            if !missing_temps.is_empty() {
                message.push_str(&format!(
                    "｜配方还依赖未加载的临时表：{}（先重载它们）",
                    missing_temps.join("、")
                ));
            }
            message
        })?;
        Ok::<(), String>(())
    })();
    if let Ok(conn) = engine::persistence::analysis_table_sources::open_in_project(&project) {
        let _ = match &outcome {
            Ok(()) => engine::persistence::analysis_table_sources::set_error(&conn, name, None),
            Err(reason) => {
                engine::persistence::analysis_table_sources::set_error(&conn, name, Some(reason))
            }
        };
    }
    match outcome {
        Ok(()) => {
            refresh(shared, cx);
            shared.say(format!("已按配方重新加载 {name}"), cx);
        }
        Err(reason) => shared.say_error(reason, cx),
    }
}

/// 重命名一张表层临时表（结果集 / 载入副本）。
///
/// 表名是表层展示与 SQL 引用一致的裸名：改名后登记表与实例册同步换名，面板按新名列出。
/// 保留名 / 占用名由引擎拒绝并回原话；`current` 缺实例时给错误回执。
pub fn open_rename_temp_dialog(shared: &Shared, current: &str, window: &mut Window, cx: &mut App) {
    use gpui_kit::base::StyledExt as _;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::component::button::Button;
    use gpui_kit::component::dialog::DialogFooter;
    use gpui_kit::component::input::{Input, InputState};
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::{AppContext as _, ParentElement as _, Styled as _, div};

    let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("新表名"));
    name_input.update(cx, |state, cx| {
        state.set_value(current.to_string(), window, cx)
    });
    // 影响面在**开窗这一刻**算好（事件路径允许读库）：改名不改写别人的配方，
    // 只把「谁依赖它」说清楚，让用户自己决定改不改那些配方。
    let dependents = temp_dependents(shared, current);

    let shared_owned = shared.clone();
    let current_owned = current.to_string();
    let error_slot: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let submit = {
        let input = name_input.clone();
        let shared = shared_owned.clone();
        let current = current_owned.clone();
        let error_slot = error_slot.clone();
        move |cx: &mut App| -> bool {
            let wanted = input.read(cx).value().trim().to_string();
            let outcome = engine::duckdb::instance::current()
                .map(|instance| instance.rename_temp(&current, &wanted))
                .unwrap_or(Err("分析实例还没建立".to_string()));
            match outcome {
                Ok(new_name) => {
                    *error_slot.borrow_mut() = None;
                    // 记录驱动的表名同步换（配方不动）：只 DROP/ALTER 不换登记，
                    // 面板会按旧名列出"未加载"，而库里已经是新名了
                    if let Some(project) = shared.project_root()
                        && let Ok(conn) =
                            engine::persistence::analysis_table_sources::open_in_project(&project)
                    {
                        let _ = engine::persistence::analysis_table_sources::rename(
                            &conn, &current, &new_name,
                        );
                    }
                    shared.say(format!("已把临时表改成 {new_name}"), cx);
                    refresh(&shared, cx);
                    true
                }
                Err(reason) => {
                    *error_slot.borrow_mut() = Some(reason);
                    false
                }
            }
        }
    };
    let submit_for_frame = submit.clone();
    let submit_key = submit.clone();

    window.open_dialog(cx, move |dialog, _window, cx| {
        let muted = cx.theme().colors.muted_foreground;
        let error = error_slot.borrow().clone();
        let ok = submit_for_frame.clone();
        let enter = submit_key.clone();
        dialog
            .title("重命名临时表")
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("只改表名；表结构、数据与归属不变。名字会折成 ASCII 标识符，底座 / 系统 catalog 名不可用。"),
                    )
                    .child(Input::new(&name_input))
                    .when(!dependents.is_empty(), |el| {
                        el.child(div().text_xs().text_color(muted).child(impact_line(
                            "改名不改写依赖它的配方；重载前请改好那些配方里的表名",
                            &dependents,
                        )))
                    })
                    .when_some(error, |el, reason| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().colors.danger)
                                .child(reason),
                        )
                    }),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("rename-temp-cancel")
                            .label("取消")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(Button::new("rename-temp-ok").label("保存").on_click(
                        move |_, window, cx| {
                            if ok(cx) {
                                window.close_dialog(cx);
                            }
                        },
                    )),
            )
            .on_ok(move |_, _window, cx| enter(cx))
            .on_cancel(|_, _, _| true)
    });
}

/// 「有值即登记」的落点（用户口径 2026-11-26）：连接开关有值 = 它能被 DuckDB 直连，
/// 项目登记表里就必须有它（同期把别名写回 `connections.analysis_alias`，两侧同一笔事务）；
/// 调用方（加源向导 / 右键「登记为项目源」）共用这一处，免得两个入口各写一套、别名分配各挤一次。
///
/// `alias` 只在「这一行还不存在」时生效（加源向导第 2 步起的 catalog 名）：行已经在就原样
/// 返回 `None`，不悄悄改写用户手工改过的那一行——改别名走登记页。
///
/// 只登记**意图**，不顺手挂载：挂载是运行态事实（见 [`mount_network_source`]）。
pub(crate) fn ensure_registration(
    shared: &Shared,
    conn_id: &str,
    name: &str,
    alias: Option<&str>,
) -> Result<Option<String>, String> {
    let root = shared
        .project_root()
        .ok_or_else(|| "还没有打开项目，登记不落在任何项目里".to_string())?;
    // 幂等 + 别名分配都在 engine 那一处（连接对话框保存也走它，两个入口不许各写一套）
    engine::analysis::registration::ensure_conn_registered_as(&root, conn_id, name, alias)
}

/// 加源第 2 步勾了「记住凭据」：把这条连接的凭据写进 `analysis_credentials`（051 之后唯一落点）。
///
/// 与「增加秘密」同一套规则，只是键值默认从连接记录拆出来：host / port / user / password /
/// 库名（oracle 用 service_name）。口令只进 `keys_enc`，登记行的 `attach_before` 里只放
/// 不含口令的连接串；挂载时 `AS 前 > SECRET`，谁有值谁生效。
///
/// 没勾 = 不写（保留行里已有的那份，不因为这次没勾就把它删掉——那等于替用户撤销上一条决定）。
pub(crate) fn remember_source_secret(
    shared: &Shared,
    conn_id: &str,
    remember: bool,
) -> Result<(), String> {
    use engine::persistence::{attach_sources, credentials, id_prefix};

    if !remember {
        return Ok(());
    }
    let root = shared
        .project_root()
        .ok_or_else(|| "还没有打开项目，凭据不落在任何项目里".to_string())?;
    let project_text = root.to_string_lossy().into_owned();
    let (_driver, url) =
        crate::services::nav_runtime::resolve_source_target(conn_id, Some(&project_text))?;

    let db = engine::persistence::analysis_sources::open_in_project(&root)
        .map_err(|error| format!("打开项目库失败：{error}"))?;
    let alias = engine::persistence::analysis_sources::analysis_alias_of(&db, conn_id)
        .ok_or_else(|| "这条连接还没写入分析源：先登记再记住凭据".to_string())?;
    let mut row = attach_sources::list(&db)
        .map_err(|error| format!("读登记表失败：{error}"))?
        .into_iter()
        .find(|row| row.alias == alias)
        .ok_or_else(|| format!("登记表里找不到 {alias} 这行"))?;
    // 库文件源不持有凭据：连接表里的 sqlite / duckdb「连接」登记出来就是 dbfile 行
    // （路径在 AS 前），勾了「记住凭据」也什么都不该写——写了会被校验拒掉。
    if row.conn_kind == "dbfile" {
        return Ok(());
    }

    let fields = keys_from_url(&url)
        .ok_or_else(|| format!("这条连接的地址拆不出主机/账号，不能存凭据：{url}"))?;
    let keys = credentials::SecretKeys::new(row.data_type.clone(), fields);
    let keys_enc = credentials::encode_keys_for_conn(&keys, &db)
        .map_err(|error| format!("加密凭据失败：{error}"))?;

    match row.cred_id.clone() {
        Some(id) => {
            let mut cred = credentials::find(&db, &id)
                .map_err(|error| format!("读凭据失败：{error}"))?
                .ok_or_else(|| format!("登记行指向的凭据 {id} 不见了：重新选一次凭据"))?;
            cred.keys_enc = keys_enc;
            cred.updated_at = chrono::Utc::now().to_rfc3339();
            credentials::update(&db, &cred).map_err(|error| format!("改凭据失败：{error}"))?;
        }
        None => {
            let id = id_prefix::generate_pid("cred");
            let now = chrono::Utc::now().to_rfc3339();
            let cred = credentials::CredentialRow {
                id: id.clone(),
                display_name: format!("{alias}（连接凭据）"),
                secret_type: row.data_type.clone(),
                scope: None,
                keys_enc,
                note: "来自连接信息，勾了「记住凭据」".to_string(),
                created_at: now.clone(),
                updated_at: now,
                last_used_at: None,
            };
            credentials::insert(&db, &cred).map_err(|error| format!("写凭据失败：{error}"))?;
            row.cred_id = Some(id);
            attach_sources::update(&db, &row)
                .map_err(|error| format!("回填登记行凭据失败：{error}"))?;
        }
    }
    Ok(())
}

/// 连接地址 → 凭据键值（与 `SecretProfile` 的必填项对齐；空值不写）。
///
/// 输入形如 `postgres://user:pwd@host:5432/shop`；只拆结构，不做百分号解码——
/// 连接记录里存的是编码后的 userinfo，DuckDB 收 SECRET 时按字面收。
fn keys_from_url(url: &str) -> Option<std::collections::BTreeMap<String, String>> {
    let (scheme, rest) = url.split_once("://")?;
    let (authority, tail) = match rest.split_once('/') {
        Some((head, tail)) => (head, tail),
        None => (rest, ""),
    };
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => (Some(userinfo), hostport),
        None => (None, authority),
    };
    let (user, password) = match userinfo.and_then(|info| info.split_once(':')) {
        Some((user, password)) => (user.to_string(), password.to_string()),
        None => (userinfo.unwrap_or("").to_string(), String::new()),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((host, port)) => (host.to_string(), port.to_string()),
        None => (hostport.to_string(), String::new()),
    };
    let database = tail.split(['?', ';']).next().unwrap_or("").to_string();

    let database_key = if scheme.to_ascii_lowercase().starts_with("oracle") {
        "service_name"
    } else {
        "database"
    };
    let mut fields = std::collections::BTreeMap::new();
    for (key, value) in [
        ("host", host),
        ("port", port),
        ("user", user),
        ("password", password),
        (database_key, database),
    ] {
        if !value.is_empty() {
            fields.insert(key.to_string(), value);
        }
    }
    (!fields.is_empty()).then_some(fields)
}

/// 挂载 / 卸载 / 登记之后统一重取清单：面板与本视图都跟着新事实重排。
fn refresh(shared: &Shared, cx: &mut App) {
    let collected = data_objects::collect(shared);
    *shared.data_objects.borrow_mut() = data_objects::objects(&collected);
    shared.mark_data_objects_dirty(cx);
}

/// 「数据库」层行右键「重命名」：打开改名对话框（预填当前别名）。
///
/// 改的是 `analysis_sources.alias`——**它就是用户今后 SQL 里写的那一段**，所以：
/// - 已登记才让改（没有登记行就没有可写的名字，先「登记为项目源」）；
/// - 已挂载时当场 `DETACH` + 以新名 `ATTACH`（DuckDB 没有 `RENAME CATALOG`），
///   失败的登记回滚、实例挂回旧名（两处都在 [`rename_catalog`] 里闭环）；
/// - 会话级源（没进登记表）不在这条路上——它的名字随会话来去，改名没有意义。
pub fn open_rename_catalog_dialog(
    shared: &Shared,
    conn_id: &str,
    window: &mut Window,
    cx: &mut App,
) {
    use gpui_kit::base::StyledExt as _;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::component::button::Button;
    use gpui_kit::component::dialog::DialogFooter;
    use gpui_kit::component::input::{Input, InputState};
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::{AppContext as _, ParentElement as _, Styled as _, div};

    let current = engine::persistence::analysis_sources::alias_for_connection(conn_id);
    let Some(current) = current else {
        shared.say_error(
            "这条连接还没登记成项目源，没有可改的别名：先右键「登记为项目源」".to_string(),
            cx,
        );
        return;
    };
    let name_input = cx.new(|cx| {
        InputState::new(window, cx).placeholder("新的 catalog 名（字母 / 数字 / 下划线）")
    });
    name_input.update(cx, |state, cx| state.set_value(current.clone(), window, cx));

    let shared_owned = shared.clone();
    let conn = conn_id.to_string();
    let error_slot: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let submit = {
        let input = name_input.clone();
        let shared = shared_owned.clone();
        let conn = conn.clone();
        let error_slot = error_slot.clone();
        move |cx: &mut App| -> bool {
            let wanted = input.read(cx).value().trim().to_string();
            match rename_catalog(&shared, &conn, &wanted) {
                Ok(alias) => {
                    *error_slot.borrow_mut() = None;
                    shared.say(
                        format!("已改名为 {alias}（登记已更新，实例上当场生效）"),
                        cx,
                    );
                    refresh(&shared, cx);
                    true
                }
                Err(reason) => {
                    *error_slot.borrow_mut() = Some(reason);
                    false
                }
            }
        }
    };
    let submit_for_frame = submit.clone();
    let submit_key = submit.clone();

    window.open_dialog(cx, move |dialog, _window, cx| {
        let muted = cx.theme().colors.muted_foreground;
        let error = error_slot.borrow().clone();
        let ok = submit_for_frame.clone();
        let enter = submit_key.clone();
        dialog
            .title("重命名数据库（catalog）")
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("这个名字就是 SQL 里写的 catalog 段（`<别名>.schema.表`）。\
                                   已挂载的源会当场换名重挂，正在使用它的文档会话会被拒——先把它们卸掉。"),
                    )
                    .child(Input::new(&name_input))
                    .when_some(error, |el, reason| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().colors.danger)
                                .child(reason),
                        )
                    }),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("rename-catalog-cancel")
                            .label("取消")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(Button::new("rename-catalog-ok").label("保存").on_click(
                        move |_, window, cx| {
                            if ok(cx) {
                                window.close_dialog(cx);
                            }
                        },
                    )),
            )
            .on_ok(move |_, _window, cx| enter(cx))
            .on_cancel(|_, _, _| true)
    });
}

/// 内置文件源（`project` / `global`）改显示名。
///
/// 只改面板上叫它什么：schema 不动（`project.P_x` 这类限定名照旧），绑定 / 卸载状态也不动。
/// 第一次改名会写一条登记行（见 `builtin_sources::rename`），所以重开项目名字还在。
pub fn open_rename_file_source_dialog(
    shared: &Shared,
    schema: &str,
    current: &str,
    window: &mut Window,
    cx: &mut App,
) {
    use gpui_kit::base::StyledExt as _;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::component::button::Button;
    use gpui_kit::component::dialog::DialogFooter;
    use gpui_kit::component::input::{Input, InputState};
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::{AppContext as _, ParentElement as _, Styled as _, div};

    let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("新的显示名"));
    name_input.update(cx, |state, cx| {
        state.set_value(current.to_string(), window, cx)
    });

    let shared_owned = shared.clone();
    let schema_owned = schema.to_string();
    let error_slot: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let submit = {
        let input = name_input.clone();
        let shared = shared_owned.clone();
        let schema = schema_owned.clone();
        let error_slot = error_slot.clone();
        move |cx: &mut App| -> bool {
            let wanted = input.read(cx).value().trim().to_string();
            let Some(root) = shared.project_root() else {
                *error_slot.borrow_mut() =
                    Some("还没有打开项目：内置源的名字存在项目里".to_string());
                return false;
            };
            match crate::services::builtin_sources::rename(&root, &schema, &wanted) {
                Ok(name) => {
                    *error_slot.borrow_mut() = None;
                    shared.say(format!("已把 `{schema}` 显示名改成 {name}"), cx);
                    refresh(&shared, cx);
                    true
                }
                Err(reason) => {
                    *error_slot.borrow_mut() = Some(reason);
                    false
                }
            }
        }
    };
    let submit_for_frame = submit.clone();
    let submit_key = submit.clone();

    window.open_dialog(cx, move |dialog, _window, cx| {
        let muted = cx.theme().colors.muted_foreground;
        let error = error_slot.borrow().clone();
        let ok = submit_for_frame.clone();
        let enter = submit_key.clone();
        dialog
            .title("重命名内置文件源")
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .gap_2()
                    .child(div().text_xs().text_color(muted).child(
                        "只改面板上叫它什么：schema（`project` / `global`）与 \
                                   已经挂出来的视图都不变，SQL 里写的限定名照旧。",
                    ))
                    .child(Input::new(&name_input))
                    .when_some(error, |el, reason| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().colors.danger)
                                .child(reason),
                        )
                    }),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("rename-file-source-cancel")
                            .label("取消")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(Button::new("rename-file-source-ok").label("保存").on_click(
                        move |_, window, cx| {
                            if ok(cx) {
                                window.close_dialog(cx);
                            }
                        },
                    )),
            )
            .on_ok(move |_, _window, cx| enter(cx))
            .on_cancel(|_, _, _| true)
    });
}
/// 改登记表里的别名，并把运行态跟上去（**一处闭环**：谁写库、谁重挂、失败怎么回滚）。
///
/// 顺序是刻意的：**先写登记**（唯一索引在库那一层挡住重名），再让实例换名；
/// 换名失败就把登记改回旧值——否则会出现「登记叫新名、实例叫旧名」这种
/// 下次执行才炸的半截状态。
fn rename_catalog(shared: &Shared, conn_id: &str, new_alias: &str) -> Result<String, String> {
    use engine::persistence::analysis_sources;

    let root = shared
        .project_root()
        .ok_or_else(|| "还没有打开项目，改名不在任何项目里".to_string())?;
    let db = analysis_sources::open_in_project(&root).map_err(|e| e.to_string())?;
    // 别名以连接表那列为准（052 起这是唯一来源）
    let old = analysis_sources::analysis_alias_of(&db, conn_id)
        .ok_or_else(|| "这条连接没有登记行，先「登记为项目源」再改名".to_string())?;
    let wanted = new_alias.trim();
    if wanted.is_empty() {
        return Err("别名不能为空".to_string());
    }
    if wanted == old {
        return Ok(old);
    }
    // 登记表里的那一行（别名唯一索引在库那层挡重名）；找不到就只改连接标识
    let attached = engine::persistence::attach_sources::list(&db).map_err(|e| e.to_string())?;
    let attached_row = attached
        .into_iter()
        .find(|row| row.alias == old)
        .map(|mut row| {
            row.alias = wanted.to_string();
            row
        });
    if let Some(row) = attached_row.as_ref() {
        let written =
            engine::persistence::attach_sources::update(&db, row).map_err(|e| e.to_string())?;
        if !written {
            return Err(format!("登记行不存在，改名失败：{old}"));
        }
    }
    analysis_sources::set_analysis_alias(&db, conn_id, Some(wanted))
        .map_err(|e| format!("写连接的分析源标识失败：{e}"))?;

    // 实例换名：没挂就只改登记（`Ok(None)`），挂了就当场 DETACH + 以新名 ATTACH
    let project_text = root.to_string_lossy().into_owned();
    let renamed = (|| -> Result<(), String> {
        let Some(instance) = engine::duckdb::instance::current() else {
            return Ok(()); // 实例没起 = 这条源不可能挂着
        };
        let (db_type, url) =
            crate::services::nav_runtime::resolve_source_target(conn_id, Some(&project_text))?;
        let source = engine::duckdb::federation::registry::FederatedSource::new(
            conn_id, wanted, &db_type, &url,
        )?;
        instance.rename_conn_alias(&source).map(|_| ())
    })();
    if let Err(reason) = renamed {
        // 登记回滚：登记表 + 连接标识 + 旧行一起改回旧名（唯一索引刚才是写成功的，改回不会再撞）
        if let Some(row) = attached_row.as_ref() {
            let mut back = row.clone();
            back.alias = old.clone();
            let _ = engine::persistence::attach_sources::update(&db, &back);
        }
        let _ = analysis_sources::set_analysis_alias(&db, conn_id, Some(&old));
        return Err(format!("改名失败，登记已回滚为 {old}：{reason}"));
    }
    // 执行侧（工作线程）只认快照：不重发布就会出现「面板新名、联邦计划旧名」
    let _ = analysis_sources::publish_project(&root);
    Ok(wanted.to_string())
}
