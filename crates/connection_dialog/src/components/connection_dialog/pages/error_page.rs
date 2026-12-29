//! 错误和超时页（刀 8）：只发布一项真开关——建连超时。
//!
//! 定位：左树第四顶层页 `错误和超时`。对齐 DBeaver `PrefPageErrorHandle` 的位置，
//! 但按本仓消费点逐项核对后，七项里只有一项能落地：
//!
//! - **打开连接超时** → `advanced_options.timeouts.connect_ms`：消费点是
//!   `connection_service::runtime::add_connection`——那里原本直接用全局
//!   `settings::connection_defaults().connect_timeout_ms`，本刀改成「连接级覆盖优先，缺省回落全局」，
//!   连不上时的 `ConnectionError::Timeout { duration_ms }` 也报实际用的那个值（不再报全局值骗人）。
//!   存储口径与 `SessionSettings` 一致：`None` 移除键，不写 `null`；`Some(0)` 归一成 `None`。
//!
//! 不发布的六项在本实现里没有任何消费通道，做成控件就是假开关（用户口径：零容忍假东西），
//! 因此用禁用行 + 一行原因如实说明，理由与升级路径见开发计划 §6 刀 8：
//!
//! - 关闭超时：关闭连接是同步 drop，没有"等对端回应"的阶段，超时值无处生效。
//! - 校验超时：测试连接复用建连超时（同一个 `add_connection` 路径），不另设一道。
//! - 出错回滚：引擎没有按连接配置事务策略的通道（`TX_AUTO_COMMIT` 亦未下发）。
//! - 断连自动恢复：重连由用户动作或 `reconnect_connection` 触发，没有守护协程可配。
//! - 重试次数：`add_connection` 是一次性尝试，重试在 UI 层由用户再点一次。
//! - 取消检查间隔：查询取消走异步取消句柄，不是轮询式检查。
//!
//! 编辑态与新建态同源：本页只读实体，不判断 `editing`。

use super::super::*;

/// 错误和超时页。
///
/// `global_connect_ms` 是全局默认值（`settings::connection_defaults().connect_timeout_ms`），
/// 只用于把「留空 = 继承」写成具体数字——不给数字的话，用户无法判断留空到底是几秒。
pub(crate) fn error_page_ui(
    error_connect_ms: &Entity<InputState>,
    global_connect_ms: u64,
    theme: &Theme,
    make_section: &dyn Fn(&'static str, Icon, Hsla, &str, AnyElement) -> Div,
) -> Div {
    // ---- ① 建连超时（唯一发布项）----
    let timeout_body = dialog_form(theme)
        .child(form_field(
            theme,
            tr("打开连接超时"),
            Input::new(error_connect_ms).suffix(
                div()
                    .flex_shrink_0()
                    .px_2()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("毫秒")),
            ),
        ))
        .child(form_hint(
            theme,
            // 带数字的句子走 `tr_fmt`：模板进词表，数字按位置填（英文侧能重排语序）。
            tr_fmt(
                "{}（{} ms）；{}",
                &[
                    &tr("留空 = 继承全局默认"),
                    &global_connect_ms,
                    &tr("填 0 或非数字同样按继承处理"),
                ],
            ),
        ))
        .child(form_hint(
            theme,
            tr("只作用于「打开连接」这一步；低于 1000 会按 1000 毫秒执行，避免把局域网抖动当失败"),
        ));

    // ---- ②③ 未发布的六项：禁用行 + 原因 ----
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

    let client_body = div()
        .v_flex()
        .gap_0p5()
        .w_full()
        .child(disabled_row(
            tr("关闭超时"),
            tr("关闭连接是同步释放，没有等待对端回应的阶段，超时值无处生效"),
        ))
        .child(disabled_row(
            tr("校验超时"),
            tr("测试连接与正式建连走同一条路径，已由上面的建连超时统一约束，不另设一道"),
        ))
        .child(
            div()
                .w_full()
                .pt_1()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("这两项没有独立消费点，暂不发布")),
        );

    let retry_body = div()
        .v_flex()
        .gap_0p5()
        .w_full()
        .child(disabled_row(
            tr("出错回滚"),
            tr("引擎没有按连接配置事务策略的通道，选了也不会下发给驱动"),
        ))
        .child(disabled_row(
            tr("断连自动恢复"),
            tr("重连只由用户动作或重连命令触发，没有可配的守护协程"),
        ))
        .child(disabled_row(
            tr("重试次数"),
            tr("建连是一次性尝试，失败后由用户再点一次；自动重试要先定错误分级"),
        ))
        .child(disabled_row(
            tr("取消检查间隔"),
            tr("查询取消走异步取消句柄，不是轮询式检查，没有间隔可配"),
        ))
        .child(
            div()
                .w_full()
                .pt_1()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr(
                    "以上四项没有消费点，暂不发布；接上后在此逐个解锁（不做假开关）",
                )),
        );

    div()
        .v_flex()
        .gap(rems(GAP_MD))
        .w_full()
        .child(make_section(
            "error-timeout",
            lucide("icons/timer.svg"),
            theme.colors.primary,
            tr("超时"),
            timeout_body.into_any_element(),
        ))
        .child(make_section(
            "error-client",
            lucide("icons/clock.svg"),
            theme.colors.muted_foreground,
            tr("连接生命周期"),
            client_body.into_any_element(),
        ))
        .child(make_section(
            "error-recovery",
            lucide("icons/info.svg"),
            theme.colors.muted_foreground,
            tr("出错与恢复"),
            retry_body.into_any_element(),
        ))
}
