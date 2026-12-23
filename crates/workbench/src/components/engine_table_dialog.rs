//! 「进入分析引擎」窗口：把一份**结果**或一张**源表**送进分析引擎。
//!
//! 两档去处，别的都不在这里选（用户口径 2026-12-23）：
//! - **临时表** → `memory.rds_tmp`，会话级产物，进数据对象面板「表」段（带配方，可重载）；
//! - **持久表** → 项目分析库 `analytics.main`，跟着项目走，面板从 `duckdb_tables()` 直读。
//!
//! 资产**不进这个窗口**：没经过分析的数据不该被叫资产；归档入口只有草稿箱与
//! 面板对 `analytics.main` 已有表的那一处。
//!
//! 两条口径（同一次口径变更）：
//! - 名字 = 用户输入，**一律无前缀**（`tmp_q_` / `tmp_l_` / `res_` 都不再生成）；
//! - 注释进 `analysis_table_sources.comment`（临时档）/ `COMMENT ON TABLE`（持久档），
//!   面板的表行副标题就是它。
//!
//! 执行是同步的：与 [`super::data_objects_load::reload_table_source`] 同一条口径——
//! 拖进来的表本来就得整表搬一遍，CTAS 期间界面短暂无响应是可接受的代价；真正的大表
//! 搬运改后台通道是后续的事（见 `docs/architecture/layout/data-objects-panel-columns-and-table-sources-plan.md`）。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{App, Window};

use crate::panels::Shared;
use engine::persistence::analysis_table_sources::{self, TableSourceKind, TableSourceRow};

/// 送进来的料：一张已经在 `rds_tmp` 里的表，或一句在分析实例里可执行的 `SELECT`。
pub enum EngineTableSeed {
    /// 已在 `memory.rds_tmp` 的表。`consume` = 这张表是调用方为本次落表临时建的，
    /// 落地后收掉；结果区自己的窗口表 / 落表（`consume = false`）不许动。
    Table { table: String, consume: bool },
    /// 分析实例里可执行的 `SELECT`（源表副本：`SELECT * FROM <限定名>`）。
    Select(String),
}

/// 一次「进入分析引擎」的来料。
pub struct EngineTableAsk {
    /// 默认表名（用户可改）：结果集给描述，载入给源表名。
    pub label: String,
    /// 记录类型（面板按它出 pill）。
    pub kind: TableSourceKind,
    /// 配方：重建这张表要跑的 SQL，原样进 `analysis_table_sources.sql_text`。
    pub formula: String,
    pub seed: EngineTableSeed,
}

/// 打开窗口。名字 / 注释都在框里确认，点哪个按钮就是去哪一档（按钮即提交）。
pub fn open_engine_table_dialog(
    shared: &Shared,
    ask: EngineTableAsk,
    window: &mut Window,
    cx: &mut App,
) {
    use gpui_kit::base::StyledExt as _;
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    use gpui_kit::component::dialog::DialogFooter;
    use gpui_kit::component::input::{Input, InputState};
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::{AppContext as _, ParentElement as _, Styled as _, div};

    let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("表名"));
    name_input.update(cx, |state, cx| state.set_value(ask.label.clone(), window, cx));
    let comment_input = cx.new(|cx| InputState::new(window, cx).placeholder("注释（可空）"));

    let ask = Rc::new(ask);
    let error_slot: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    let submit = {
        let shared = shared.clone();
        let name_input = name_input.clone();
        let comment_input = comment_input.clone();
        let ask = ask.clone();
        let error_slot = error_slot.clone();
        Rc::new(move |persistent: bool, cx: &mut App| -> bool {
            let name = name_input.read(cx).value().trim().to_string();
            let comment = comment_input.read(cx).value().trim().to_string();
            if name.is_empty() {
                *error_slot.borrow_mut() = Some("表名不能为空".to_string());
                return false;
            }
            let outcome = if persistent {
                land_persistent(&shared, &name, &comment, &ask)
            } else {
                land_temporary(&shared, &name, &comment, &ask)
            };
            match outcome {
                Ok(()) => {
                    *error_slot.borrow_mut() = None;
                    shared.say(
                        if persistent {
                            format!("已进入分析引擎：项目分析库 {name}")
                        } else {
                            format!("已进入分析引擎：临时表 {name}")
                        },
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
        })
    };

    let temp_click = submit.clone();
    let persist_click = submit.clone();
    let enter = submit.clone();

    window.open_dialog(cx, move |dialog, _window, cx| {
        let muted = cx.theme().colors.muted_foreground;
        let error = error_slot.borrow().clone();
        let temp = temp_click.clone();
        let persist = persist_click.clone();
        let enter = enter.clone();
        dialog
            .title("进入分析引擎")
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        div().text_xs().text_color(muted).child(
                            "临时表落在会话里（进程退出即消失，面板「表」段可重载）；\
                             持久表落进项目分析库，跟着项目走。名字就是之后 SQL 里写的那个标识符。",
                        ),
                    )
                    .child(Input::new(&name_input))
                    .child(Input::new(&comment_input))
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
                        Button::new("engine-table-cancel")
                            .label("取消")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("engine-table-persist")
                            .label("持久表")
                            .on_click(move |_, window, cx| {
                                if persist(true, cx) {
                                    window.close_dialog(cx);
                                }
                            }),
                    )
                    .child(
                        Button::new("engine-table-temp")
                            .label("临时表")
                            .primary()
                            .on_click(move |_, window, cx| {
                                if temp(false, cx) {
                                    window.close_dialog(cx);
                                }
                            }),
                    ),
            )
            .on_ok(move |_, _window, cx| enter(false, cx))
            .on_cancel(|_, _, _| true)
    });
}

/// 临时档：先把表弄成用户那个名字，再写记录（顺序与重载一致：建表、后登记）。
fn land_temporary(
    shared: &Shared,
    name: &str,
    comment: &str,
    ask: &EngineTableAsk,
) -> Result<(), String> {
    let project = shared
        .project_root()
        .ok_or_else(|| "还没有打开项目：表源登记在项目库里".to_string())?;
    match &ask.seed {
        EngineTableSeed::Table { table, .. } => rename_into(table, name)?,
        EngineTableSeed::Select(select) => land_select(name, select)?,
    }
    let conn = analysis_table_sources::open_in_project(&project)
        .map_err(|error| format!("打开项目库失败：{error}"))?;
    let mut row = TableSourceRow::new(name, comment, ask.kind, &ask.formula);
    // 词汇表 = 已登记的表源（不含刚落的这张自己：它还不算配方里的一环）
    let temps: Vec<String> = analysis_table_sources::list(&conn)
        .unwrap_or_default()
        .into_iter()
        .map(|row| row.table_name)
        .filter(|table| !table.eq_ignore_ascii_case(name))
        .collect();
    // 文件源同样是词汇表的一部分：`src_x.表` 这种写法只有靠登记表才认得出来
    // （内置 `project` / `global` 由启动重放保证，不算某条配方的私有依赖）
    let files: Vec<String> = engine::persistence::analysis_file_sources::list(&conn)
        .unwrap_or_default()
        .into_iter()
        .map(|row| row.schema_name)
        .filter(|schema| !engine::persistence::analysis_file_sources::is_builtin_schema(schema))
        .collect();
    row.requires_json = requires_for_sql(&ask.formula, &temps, &files);
    analysis_table_sources::upsert(&conn, &row).map_err(|error| format!("写表源记录失败：{error}"))
}

/// 配方依赖清单（`requires_json`）：这句话用到哪个**挂着的源**、哪个**文件源**、哪张**别的表源**。
///
/// 词汇表三样，都按定义来，不按"库里此刻有什么"：
/// - catalog = 此刻挂上的别名（常驻库 `memory` / `system` / `temp` / `analytics` 由
///   `requires::extract` 自己剔掉）；
/// - 文件源 = 调用方给的**已登记文件源 schema**（`src_<slug>`；内置的不记）；
/// - 临时表 = 调用方给的**已登记表源名**（表源就是 `analysis_table_sources` 这张表本身；
///   `rds_tmp` 里的 staging / mock 产物 / 洞察取样都不是表源，不进词汇表）。
///
/// 不做 SQL 解析，规则见 `engine::duckdb::temp_table::requires`。落表这一刻算一次就冻住。
fn requires_for_sql(sql: &str, temps: &[String], files: &[String]) -> String {
    use engine::duckdb::temp_table::requires;
    let aliases = engine::duckdb::catalog::attached_aliases();
    requires::render(&requires::extract(sql, &aliases, temps, files))
}

/// 持久档：先保证临时表在（同一个名字），一次 CTAS 写进项目分析库，再收掉临时表。
///
/// 持久表不写配方：它跟着项目走、名字由用户定，重载没有意义（面板从 catalog 直读）。
fn land_persistent(
    shared: &Shared,
    name: &str,
    comment: &str,
    ask: &EngineTableAsk,
) -> Result<(), String> {
    let project = shared
        .project_root()
        .ok_or_else(|| "还没有打开项目：持久表落在项目分析库里".to_string())?;
    // 源就位：已经在 rds_tmp 的那张直接借，否则按 SELECT 现建一张同名的
    let consumed = match &ask.seed {
        EngineTableSeed::Table { table, consume } => {
            if table != name {
                rename_into(table, name)?;
            }
            *consume
        }
        EngineTableSeed::Select(select) => {
            land_select(name, select)?;
            true
        }
    };
    crate::services::persist_jobs::with_project_write_connection(&project, |dest| {
        engine::duckdb::temp_table::promote::write_shared_temp_to_project(
            dest,
            name,
            name,
            engine::duckdb::temp_table::promote::PromoteMode::Create,
        )
        .map_err(|error| {
            let text = error.to_string();
            if text.contains("already exists") || text.contains("已存在") {
                format!("项目分析库已存在表 {name}：换个表名，或先删掉旧表")
            } else {
                format!("写入项目分析库失败：{text}")
            }
        })?;
        if !comment.trim().is_empty() {
            // 注释只是元数据，写不进去不该把表判成失败（面板会把该行标「项目分析库 · 未登记」）
            let quoted = name.replace('"', "\"\"");
            let literal = comment.replace('\'', "''");
            let _ = dest.execute_batch(&format!(
                "COMMENT ON TABLE analytics.\"{quoted}\" IS '{literal}'"
            ));
        }
        Ok(())
    })?;
    if consumed {
        let _ = engine::duckdb::instance::current().map(|instance| instance.drop_temp(name));
    }
    Ok(())
}

/// 把 `rds_tmp` 里的旧名改成用户给的名字（撞名覆盖由引擎负责）。
fn rename_into(from: &str, to: &str) -> Result<(), String> {
    if from == to {
        return Ok(());
    }
    engine::duckdb::instance::current()
        .ok_or_else(|| "分析实例还没建立".to_string())?
        .rename_temp(from, to)
        .map(|_| ())
}

/// 按 `SELECT` 在实例里建一张**用户命名**的临时表（撞名覆盖）。
///
/// 走面板其余动作同一条路：`data_objects` owner 的会话 + `create_from_sql_named`
/// （与 [`super::data_objects_load::reload_table_source`] 同一个句柄形态）。
fn land_select(name: &str, select: &str) -> Result<(), String> {
    let instance =
        engine::duckdb::instance::instance().map_err(|reason| format!("分析实例起不来：{reason}"))?;
    let session = instance
        .ensure_session(
            engine::duckdb::federation::attach_mount::DATA_OBJECTS_OWNER,
            "进入分析引擎",
        )
        .map_err(|reason| format!("会话开不起来：{reason}"))?;
    let handle = engine::analysis::kernel::SessionHandle::Instance {
        session,
        label: "进入分析引擎",
    };
    engine::analysis::result_set::create_from_sql_named(&handle, select, name)
        .map(|_| ())
        .map_err(|reason| format!("建表失败：{reason}"))
}

/// 面板与本视图跟着新事实重排（与 [`super::data_objects_load`] 同一处口径）。
fn refresh(shared: &Shared, cx: &mut App) {
    let collected = super::data_objects::collect(shared);
    *shared.data_objects.borrow_mut() = super::data_objects::objects(&collected);
    shared.mark_data_objects_dirty(cx);
}
