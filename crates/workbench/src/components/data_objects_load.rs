//! 数据对象面板的**挂载 / 卸载 / 改名 / 登记**动作（不含「加源」）。
//!
//! 「加源」的新入口是向导：`components/add_source`（两种源、四步、SQL 预检 + 执行，
//! 口径见 `docs/architecture/layout/add-source-spec.md`）。旧的「加源对话框」
//! （`LoadScope` / `open_load_*` / `confirm` / `mark_connections`）2026-12-19 已退役，
//! 本文件只剩面板行上的动作：
//!
//! - **文件库**挂载 / 卸载（`mount_file_database` / `unmount_file_database`）；
//! - **网络连接**挂载 / 卸载（`mount_network_source_as` / `unmount_network_source`），
//!   挂载前过项目策略闸，拒绝时给「启用并继续」；
//! - **catalog 改名**（`open_rename_catalog_dialog`，已挂载要 DETACH + 新名重挂）；
//! - **登记 / 注销**（`register_connection_source` / `unregister_source`）。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{App, Window};

use super::data_objects;
use crate::panels::Shared;

/// 把**一个**文件库（`.duckdb` / `.sqlite`）挂进分析实例（源段右键「挂载」）。
///
/// 与「加源」的文件线同一条路径（`load_database_global` → ATTACH 成 catalog → 记进
/// 文件索引 → 重取清单），区别只在入口：加源要开对话框选文件，挂载是源行上
/// 已经知道路径（注册成分析源的那条连接登记的本体文件）。
///
/// 挂上之后源段会多出一行「文件库」，原 conn 行不再是失效态——两边都指向**同一个**
/// 分析实例里的 catalog，不另存副本。
pub fn mount_file_database(shared: &Shared, path_text: &str, cx: &mut App) {
    match engine::duckdb::file_view::load_database_global(path_text) {
        Ok(alias) => {
            let collected = data_objects::collect(shared);
            *shared.data_objects.borrow_mut() = data_objects::objects(&collected);
            // 与加源同一步：递增清单版本号，面板/工作集据此重取（不各自猜）
            shared.mark_data_objects_dirty(cx);
            shared.say(format!("已挂载 {alias} ← {path_text}"), cx);
        }
        Err(error) => shared.say_error(format!("挂载失败：{error}"), cx),
    }
}

/// 把一个**已挂载**的文件库卸下来（源段右键「卸载」）。
///
/// 与 [`mount_file_database`] 对称：只动挂载关系，不碰磁盘上的库文件；卸完把路径
/// 从已加载清单里去掉，重取清单后 conn 行回到「未挂载」（不可展开、只给挂载）。
pub fn unmount_file_database(shared: &Shared, path_text: &str, cx: &mut App) {
    let alias = engine::duckdb::file_view::alias_for(path_text);
    match engine::duckdb::file_view::detach_database_global(&alias) {
        Ok(()) => {
            let collected = data_objects::collect(shared);
            *shared.data_objects.borrow_mut() = data_objects::objects(&collected);
            shared.mark_data_objects_dirty(cx);
            shared.say(format!("已卸载 {alias}（磁盘上的文件没动）"), cx);
        }
        Err(error) => shared.say_error(format!("卸载失败：{error}"), cx),
    }
}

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

/// 把一条**网络连接**挂进分析实例的本地加速档（源段右键「挂载」）。
///
/// 这是规格 §8 补上的缺口（铁律第 37 条记着的「workbench 里零挂载入口」）。
/// 挂载走 `accel::ensure_on_instance`（2026-11-26 起加速档落分析实例，不再自建会话）。
/// 凭据取法与编辑器侧同一口径：**活连接优先、冷启动回落已保存记录**（见
/// [`crate::services::nav_runtime::resolve_source_target`]）——持久化地址是脱敏的，
/// 拿它 ATTACH 必失败，这是 2026-12-11 之前"冷启动挂不上"的根因。
/// DuckDB 2.x 的 mysql/pg 扫描器不认 Secret，凭据只能随连接串进 ATTACH。
pub fn mount_network_source(shared: &Shared, conn_id: &str, cx: &mut App, window: &mut Window) {
    match mount_network_source_as(shared, conn_id, None, cx, window) {
        Ok(alias) => shared.say(
            format!("已挂载 {conn_id}（本地加速档，catalog 名 {alias}）"),
            cx,
        ),
        Err(reason) => shared.say_error(reason, cx),
    }
}

/// 同上，但**别名由调用方给**（加源向导第 2 步里用户起的 catalog 名）。
///
/// 返回实际挂上的别名——`wanted` 被占用时实例会加序号（`shop` → `shop_2`），
/// 所以调用方不能拿自己传的那个当结论。失败一律把原因交回去（不在这里 `say`），
/// 让向导把失败写在自己的第 4 步里。
pub fn mount_network_source_as(
    shared: &Shared,
    conn_id: &str,
    wanted: Option<&str>,
    cx: &mut App,
    window: &mut Window,
) -> Result<String, String> {
    let project_root = shared::duckdb_root::current_project();
    let project_text = project_root
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned());
    let (db_type, url) = match crate::services::nav_runtime::resolve_source_target(
        conn_id,
        project_text.as_deref(),
    ) {
        Ok(found) => found,
        // 连接记录里已经没有可用口令（用户建连时没勾「保存凭据」/ 记录被改过）：
        // 回落到加源时勾了「记住凭据」写进登记行的那一份。
        Err(reason) => match stored_target(conn_id) {
            Some(found) => found,
            None => return Err(reason.to_string()),
        },
    };
    // **策略层**：这个项目启用这类能力了吗？（字节有没有是另一件事，见引擎 `extensions`）
    //
    // 拦下不直接失败：给一个「启用并继续」——写的是项目的 `engine_extensions.policy`，
    // 写成功后立刻重走一遍挂载（能力层那时才会去 LOAD / 缺文件才 INSTALL）。
    if let Some((extension, label)) =
        engine::duckdb::accel::AccelKind::federable_ability_of(&db_type)
        && let Err(denied) = engine::duckdb::extensions::project_gate_by_extension(
            project_root.as_deref(),
            extension,
            label,
        )
    {
        offer_enable_ability(shared, conn_id, denied, window, cx);
        return Err("本项目还没启用这个能力：已弹出「启用并继续」，启用后再点一次执行".to_string());
    }
    let source = engine::duckdb::accel::AccelSource::new(conn_id, &db_type, &url)
        .map_err(|reason| reason.to_string())?;
    // 会话 owner：面板**自己的一条会话**（口径 11 第②条"每个 SQL 编辑器 + 数据面板 = 一条会话"），
    // 固定 `data_objects`。它不去追当前聚焦文档的 id——编辑器与面板之间的临时表共享靠
    // 实例资源（`memory.rds_tmp`），不靠共用一条会话（见 `resource-session-model.md` §5.2）。
    let mounted = match wanted {
        Some(name) => {
            engine::duckdb::accel::ensure_on_instance_as(&source, "data_objects", name)
        }
        None => engine::duckdb::accel::ensure_on_instance(&source, "data_objects"),
    };
    match mounted {
        Ok((_session, alias)) => {
            refresh(shared, cx);
            Ok(alias)
        }
        Err(reason) => Err(crate::services::source_errors::explain("挂载失败", &reason)),
    }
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

        let content = div()
            .v_flex()
            .w_full()
            .gap_2()
            .child(body.clone())
            .child(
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

/// 把一条连接登记进项目库 `analysis_sources`（**幂等**：已登记就不再插第二行）。
///
/// 「有值即登记」的落点（用户口径 2026-11-26）：连接开关有值 = 它能被 DuckDB 直连，
/// 项目登记表里就必须有它；调用方（面板「加源」/ 右键「登记为项目源」）共用这一处，
/// 免得两个入口各写一套、别名分配各挤一次。
///
/// 只登记**意图**，不顺手挂载：挂载是会话事实（见 [`mount_network_source`]）。
pub(crate) fn ensure_registration(shared: &Shared, conn_id: &str, name: &str) -> Result<Option<String>, String> {
    let root = shared
        .project_root()
        .ok_or_else(|| "还没有打开项目，登记不落在任何项目里".to_string())?;
    // 幂等 + 别名分配都在 engine 那一处（连接对话框保存也走它，两个入口不许各写一套）
    engine::analysis::registration::ensure_conn_registered(&root, conn_id, name)
}

/// 加源第 2 步勾了「记住凭据」：把这条连接**当前可用的整条地址**加密写进登记行。
///
/// 为什么存整条 URL 而不是只存口令：登记行里没有 host / user / 端口，重开项目时也只靠它
/// 重建 ATTACH；整条地址才自足。明文只到这一层，落库的是 `shared::crypto` 的密文。
///
/// 没勾 = 不写（保留行里已有的那份，不因为这次没勾就把它删掉——那等于替用户撤销上一条决定）。
pub(crate) fn remember_source_secret(
    shared: &Shared,
    conn_id: &str,
    remember: bool,
) -> Result<(), String> {
    if !remember {
        return Ok(());
    }
    let root = shared
        .project_root()
        .ok_or_else(|| "还没有打开项目，凭据不落在任何项目里".to_string())?;
    let project_text = root.to_string_lossy().into_owned();
    let (driver, url) =
        crate::services::nav_runtime::resolve_source_target(conn_id, Some(&project_text))?;
    let payload = serde_json::json!({ "driver": driver, "url": url }).to_string();
    let cipher = shared::crypto::encrypt_password(&payload)
        .map_err(|error| format!("加密凭据失败：{error}"))?;
    engine::analysis::registration::set_conn_secret(&root, conn_id, Some(&cipher))?;
    Ok(())
}

/// 登记行里那份加密地址（没存 / 解不开 → `None`）。
///
/// 解不开不报错：密钥换了（换机器 / 换了数据目录）本来就只能回到「重新填凭据」，
/// 让调用方拿着 `resolve_source_target` 的原错误去提示，比抛一句解密失败更有用。
fn stored_target(conn_id: &str) -> Option<(String, String)> {
    let cipher = engine::persistence::analysis_sources::secret_for_connection(conn_id)?;
    let plain = shared::crypto::decrypt_password(&cipher).ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&plain).ok()?;
    let driver = parsed.get("driver")?.as_str()?.to_string();
    let url = parsed.get("url")?.as_str()?.to_string();
    Some((driver, url))
}

/// 把一条连接**登记成项目源**（写 `analysis_sources`，别名按规格 §6 取第一个）。
///
/// 只登记意图，不顺手挂载：挂载是会话事实（见 [`mount_network_source`]），
/// 两件事分开，用户才能看懂「未挂载 · 项目级」这一格。
pub fn register_connection_source(shared: &Shared, conn_id: &str, name: &str, cx: &mut App) {
    match ensure_registration(shared, conn_id, name) {
        Ok(Some(alias)) => {
            refresh(shared, cx);
            shared.say(format!("已登记为项目源：{name} → 别名 {alias}"), cx);
        }
        Ok(None) => {
            refresh(shared, cx);
            shared.say(format!("这条连接已经登记过（幂等，未重复写）：{name}"), cx);
        }
        Err(error) => shared.say_error(error, cx),
    }
}

/// 删掉一条登记（源段右键「移除登记」）：只删意图，实例里挂着的会话不动。
pub fn unregister_source(shared: &Shared, id: &str, cx: &mut App) {
    let Some(root) = shared.project_root() else {
        shared.say_error("还没有打开项目，登记不在任何项目里".to_string(), cx);
        return;
    };
    let conn = match engine::persistence::analysis_sources::open_in_project(&root) {
        Ok(conn) => conn,
        Err(error) => {
            shared.say_error(format!("打开项目库失败：{error}"), cx);
            return;
        }
    };
    match engine::persistence::analysis_sources::delete(&conn, id) {
        Ok(true) => {
            refresh(shared, cx);
            shared.say("已移除登记（挂着的会话没动）".to_string(), cx);
        }
        Ok(false) => shared.say_error("这条登记已经不在了".to_string(), cx),
        Err(error) => shared.say_error(format!("移除登记失败：{error}"), cx),
    }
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
    use gpui_kit::component::button::Button;
    use gpui_kit::component::dialog::DialogFooter;
    use gpui_kit::component::input::{Input, InputState};
    use gpui_kit::component::ActiveTheme as _;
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
    let name_input =
        cx.new(|cx| InputState::new(window, cx).placeholder("新的 catalog 名（字母 / 数字 / 下划线）"));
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
                    shared.say(format!("已改名为 {alias}（登记已更新，实例上当场生效）"), cx);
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
    use gpui_kit::component::button::Button;
    use gpui_kit::component::dialog::DialogFooter;
    use gpui_kit::component::input::{Input, InputState};
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::{AppContext as _, ParentElement as _, Styled as _, div};

    let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("新的显示名"));
    name_input.update(cx, |state, cx| state.set_value(current.to_string(), window, cx));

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
                *error_slot.borrow_mut() = Some("还没有打开项目：内置源的名字存在项目里".to_string());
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
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("只改面板上叫它什么：schema（`project` / `global`）与 \
                                   已经挂出来的视图都不变，SQL 里写的限定名照旧。"),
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
    let rows = analysis_sources::list(&db).map_err(|e| e.to_string())?;
    let row = rows
        .iter()
        .find(|row| row.connection_id.as_deref() == Some(conn_id))
        .ok_or_else(|| "这条连接没有登记行，先「登记为项目源」再改名".to_string())?;
    let old = row.alias.clone();
    let wanted = new_alias.trim();
    if wanted.is_empty() {
        return Err("别名不能为空".to_string());
    }
    if wanted == old {
        return Ok(old);
    }
    analysis_sources::update_alias(&db, &row.id, wanted).map_err(|e| e.to_string())?;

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
        // 登记回滚（唯一索引刚才是写成功的，改回旧名不会再撞）
        let _ = analysis_sources::update_alias(&db, &row.id, &old);
        return Err(format!("改名失败，登记已回滚为 {old}：{reason}"));
    }
    // 执行侧（工作线程）只认快照：不重发布就会出现「面板新名、联邦计划旧名」
    let _ = analysis_sources::publish_project(&root);
    Ok(wanted.to_string())
}

