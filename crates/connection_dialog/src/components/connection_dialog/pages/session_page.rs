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
//!
//! 不发布的三项（隔离级别 / 空闲回收 / Bootstrap SQL）在本实现里没有任何消费通道，
//! 做成开关就是假开关（用户口径：零容忍假东西）。这里用禁用行 + 一行原因如实说明，
//! 后续接上消费点再逐个解锁，理由与升级路径见开发计划 §6 刀 6。
//!
//! 编辑态与新建态同源：本页只读实体，不判断 `editing`。

use super::super::*;

/// 会话初始化页。
///
/// `schema_available` 由调用方按驱动判（文件型库无 schema 概念）；`false` 时输入框禁用并换说明，
/// 而不是把整张卡片藏起来——藏起来会让"为什么 SQLite 没有这一项"变成无处可查的空白。
pub(crate) fn session_page_ui(
    session_schema: &Entity<InputState>,
    session_keepalive: &Entity<InputState>,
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

    // ---- ③ 未发布的三项：禁用行 + 原因 ----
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
        .child(disabled_row(
            tr("Bootstrap SQL"),
            tr("建连后多语句执行的错误分级与事务边界尚未设计，接入后在此开放"),
        ))
        .child(
            div()
                .w_full()
                .pt_1()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("以上三项没有消费点，暂不发布；接上后在此逐个解锁（不做假开关）")),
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
            "session-unsupported",
            lucide("icons/clock.svg"),
            theme.colors.muted_foreground,
            tr("会话级设置"),
            unsupported_body.into_any_element(),
        ))
}