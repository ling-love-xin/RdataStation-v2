//! 会话初始化页（刀 6）：默认 schema + 保活。
//!
//! 定位：`连接设置 › 会话初始化`。对齐 DBeaver「初始化」页的位置，但只发布**有消费点**的项：
//!
//! - **默认 schema** → `advanced_options.session.default_schema`：建连成功、以及每次重连成功后
//!   各在会话里下发一次方言对应的切换语句（`driver::utils::session_default_schema_sql`：
//!   PG `SET search_path` / MySQL `USE` / DuckDB `USE`；SQLite 没有 schema 概念 → 输入框禁用）。
//!   为什么不是"每句 SQL 前注入"：`sql_service` 的 `applied_schema` 是实例内内存表，重连后残留，
//!   去重不可靠；会话级的 `SET` 本来就随物理连接重建失效，重连补发一次是对的做法。
//! - **保活空闲（秒）** → `driver_properties.keepalives_idle`：与「驱动属性」页共用同一份键值表，
//!   不是另存一份。键名只能是下划线形态——`tokio-postgres` 认 `keepalives_idle`，
//!   驼峰 `keepalivesIdle` 会命中"未知键"分支让连接直接失败。
//! - **查询前 SQL**（刀 13）→ `advanced_options.session.pre_query_sql`：**每条用户语句前**
//!   在同一连接上执行一次；消费点在 `engine::services::sql_service::execute` 的非事务分支，
//!   存在本项时该连接的结果缓存读写都关闭。失败不静默（本次查询失败、错误里点明来源）。
//! - **Bootstrap SQL**（刀 14）→ `advanced_options.session.bootstrap_sql`：**每次建连成功后**
//!   执行一次（首连 + 每次重连），消费点在 `engine::services::session_init`；
//!   只放行会话设置类语句（SET / USE / RESET / ALTER SESSION / PRAGMA），未勾「忽略 SQL 错误」时
//!   失败即建连失败。**连接池型驱动（SQLite / MySQL）的边界**：它只落在建连时拿到的那条物理
//!   连接上，后续 `db.query` 可能换连接；要在每条语句上都生效用「查询前 SQL」。页面文案已写明。
//!
//! 这两项名字像、生命周期不同，页面里分成两张卡片并各自写明时机——
//! 合成一张卡（或塞进同一个输入框）用户就没法表达"只配其中一个"。
//!
//! 不发布的两项（隔离级别 / 空闲回收）在本实现里没有任何消费通道，
//! 做成开关就是假开关（用户口径：零容忍假东西）。这里用禁用行 + 一行原因如实说明，
//! 后续接上消费点再逐个解锁，理由与升级路径见开发计划 §6 刀 6。
//!
//! 编辑态与新建态同源：本页只读实体，不判断 `editing`。

use super::super::*;

/// 会话初始化页。
///
/// `schema_available` 由调用方按驱动判（文件型库无 schema 概念）；`false` 时输入框禁用并换说明，
/// 而不是把整张卡片藏起来——藏起来会让"为什么 SQLite 没有这一项"变成无处可查的空白。
pub(crate) fn session_page_ui<H: 'static>(
    state: &Rc<ConnectionDialogState<H>>,
    entity: &Entity<H>,
    session_schema: &Entity<InputState>,
    session_keepalive: &Entity<InputState>,
    session_pre_query: &Entity<TextareaState>,
    session_bootstrap: &Entity<TextareaState>,
    schema_available: bool,
    theme: &Theme,
    make_section: &dyn Fn(&'static str, Icon, Hsla, &str, AnyElement) -> Div,
) -> Div {
    // ---- ① 默认 schema ----
    let schema_body = dialog_form(theme)
        .child(form_field(
            theme,
            tr("默认 Schema"),
            Input::new(session_schema).disabled(!schema_available),
        ))
        .child(form_hint(
            theme,
            if schema_available {
                tr(
                    "建连后与每次重连后各执行一次（PG：SET search_path · MySQL：USE · DuckDB：USE）；留空 = 不干预，用服务端默认",
                )
            } else {
                tr("当前驱动没有 schema 概念（文件即库），该项不生效")
            },
        ))
        .child(form_hint(
            theme,
            tr("设了不存在的 schema 只会让这次切换失败并记一条告警，连接本身仍然可用"),
        ));

    // ---- ② 保活 ----
    let keepalive_body = dialog_form(theme)
        .child(form_field(
            theme,
            tr("保活空闲"),
            Input::new(session_keepalive)
                .suffix(
                    div()
                        .flex_shrink_0()
                        .px_2()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("秒")),
                ),
        ))
        .child(form_hint(
            theme,
            tr(
                "落驱动属性 keepalives_idle（TCP 空闲多少秒后开始探活）；留空 = 继承驱动默认，只在 TCP 类驱动上生效",
            ),
        ));

    // ---- ③ 查询前 SQL（刀 13：真发布，不是开关占位）----
    //
    // 与「Bootstrap SQL」的区别写在两处：这里跑的是**每条语句前**的准备语句，
    // 后者（建连后一次性）仍不发布（多语句错误分级 / 事务边界没设计）。
    let pre_query_body = dialog_form(theme)
        .child(form_field(
            theme,
            tr("查询前 SQL"),
            Textarea::new(session_pre_query).h(rems(4.5)),
        ))
        .child(form_hint(
            theme,
            tr("每条查询下发前在同一连接上执行一次（显式事务内不执行）；留空 = 不注入"),
        ))
        .child(form_hint(
            theme,
            tr("执行失败 = 本次查询失败并报明原因；设了本项后该连接不读也不写结果缓存"),
        ));

    // ---- ④ Bootstrap SQL（刀 14：建连后一次）----
    //
    // 「忽略 SQL 错误」用 `Switch` 而不是 `Checkbox`：本对话框的表单行统一是
    // 「标签 + 控件」的横排（会话页保活、元数据页系统对象都是 Switch），
    // 这里插一个方框会让同一页出现两种开关语言。
    let ignore_now = state.session_bootstrap_ignore_errors.get();
    let bootstrap_body = dialog_form(theme)
        .child(form_field(
            theme,
            tr("Bootstrap SQL"),
            Textarea::new(session_bootstrap).h(rems(4.5)),
        ))
        .child(form_hint(
            theme,
            // 第二个分句是实测结论，不是免责声明：SQLite / MySQL 用连接池，
            // 建连时那条物理连接上的会话参数不会跟着后续 `db.query` 走
            // （`sqlite_pool.rs` pop/replenish；MySQL 靠 driver 的 replay 补 `USE`，
            // 但补不了任意 Bootstrap 语句）。所以给用户指出「要每条都生效用哪一项」。
            tr("每次建连成功后执行一次（首连与每次重连各一次），多句用分号分隔；连接池型驱动（SQLite / MySQL）上只作用于建连时那条物理连接，要每条语句都生效请用「查询前 SQL」"),
        ))
        .child(form_hint(
            theme,
            tr("只允许会话设置类语句（SET / USE / RESET / ALTER SESSION / PRAGMA）；SET GLOBAL、SET PERSIST 与其他语句会被拒绝"),
        ))
        .child(form_note(
            // `Form::child` 只收 `Field`，任意块要走 `form_note`（通栏、不缩进控件列）：
            // 这一行是「开关 + 说明」的自定义排布，不是"一个控件"。
            div()
                .h_flex()
                .items_center()
                .gap(rems(GAP_SM))
                .w_full()
                .py_1()
                .child(
                    Switch::new(ElementId::Name(SharedString::from(
                        "session-bootstrap-ignore-errors",
                    )))
                    .checked(ignore_now)
                    .on_click({
                        let state_click = Rc::clone(state);
                        let entity_click: Entity<H> = (*entity).clone();
                        move |want, _window, app| {
                            state_click.session_bootstrap_ignore_errors.set(*want);
                            entity_click.update(app, |_, cx| cx.notify());
                        }
                    }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("忽略 SQL 错误（单条失败只记告警，继续建连）")),
                ),
        ))
        .child(form_hint(
            theme,
            tr("不勾时任何一条失败都会让建连失败并报出是第几条；白名单违规不受此开关影响"),
        ));

    // ---- ⑤ 未发布的两项：禁用行 + 原因 ----
    let disabled_row = |title: &str, why: &str| -> Div {
        div()
            .h_flex()
            .items_start()
            .gap(rems(GAP_MD))
            .w_full()
            .py_1()
            .child(
                div()
                    .flex_shrink_0()
                    .w(rems(9.))
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(title.to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(rems(0.))
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(why.to_string()),
            )
    };
    let unsupported_body = div()
        .v_flex()
        .gap_0p5()
        .w_full()
        .child(disabled_row(
            tr("隔离级别"),
            tr("引擎没有把事务隔离级别下发给驱动的通道，选了也不会生效"),
        ))
        .child(disabled_row(
            tr("空闲回收"),
            tr("连接池是每连接一条物理连接，回收参数没有落点，由驱动自身超时决定"),
        ))
        .child(
            div()
                .w_full()
                .pt_1()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr(
                    "以上两项没有消费点，暂不发布；接上后在此逐个解锁（不做假开关）",
                )),
        );

    div()
        .v_flex()
        .gap(rems(GAP_MD))
        .w_full()
        .child(make_section(
            "session-schema",
            lucide("icons/database.svg"),
            theme.colors.primary,
            tr("默认 Schema"),
            schema_body.into_any_element(),
        ))
        .child(make_section(
            "session-keepalive",
            lucide("icons/timer.svg"),
            theme.colors.muted_foreground,
            tr("连接保活"),
            keepalive_body.into_any_element(),
        ))
        .child(make_section(
            "session-pre-query",
            lucide("icons/code.svg"),
            theme.colors.muted_foreground,
            tr("查询前 SQL"),
            pre_query_body.into_any_element(),
        ))
        .child(make_section(
            "session-bootstrap",
            lucide("icons/terminal.svg"),
            theme.colors.muted_foreground,
            tr("Bootstrap SQL"),
            bootstrap_body.into_any_element(),
        ))
        .child(make_section(
            "session-unsupported",
            lucide("icons/clock.svg"),
            theme.colors.muted_foreground,
            tr("会话级设置"),
            unsupported_body.into_any_element(),
        ))
}
