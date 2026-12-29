//! 驱动属性页（刀 4：从「高级」页首卡拆出成独立节点）。
//!
//! 为什么单独成页：这组键值是**用户手填、随连接保存**的唯一一组（其余都是引用或策略），
//! 而它原先是"高级"页最上面一张卡——标题写着"高级"，内容却是具体配置，扫读时对不上。
//!
//! 卡片语言基本沿用原样（`make_section` + 一句说明），逻辑一字未改：
//! 面板本体仍由 `panels::driver_props_panel_ui` 构建，本文件只负责"放进哪一页、加哪句说明"。
//!
//! 收尾（2026-12-08）：原说明写的是「引擎尚未把驱动属性注入连接串（后端未接）」，这句话已经
//! **不成立**——`connection_service::runtime` 会把 `driver_properties` 解析进
//! `DriverConnectionConfig`，再由各工厂真的消费（SQLite / DuckDB `new_with_properties`、
//! MySQL 的 `prefer_socket` 写进连接串、PG 的键落 `tokio_postgres::Config`）。留着会误导用户
//! 不敢填，也会让后来的人以为这里没有消费点。改成「已生效 + 只填真认的键」。

use super::super::*;

/// 驱动属性页：一张卡片（键值覆盖表）。
///
/// `panel` 由调用方建好（它要绑定 `props` / 输入框实体 / 结果行，那些都在 `render.rs` 里）。
pub(crate) fn driver_props_page_ui(
    panel: Div,
    theme: &Theme,
    make_section: &dyn Fn(&'static str, Icon, Hsla, &str, AnyElement) -> Div,
) -> Div {
    div().w_full().v_flex().gap(rems(GAP_MD)).child(make_section(
        "driver-props",
        lucide("icons/sliders-horizontal.svg"),
        theme.colors.primary,
        tr("驱动属性"),
        div()
            .w_full()
            .v_flex()
            .gap(rems(GAP_SM))
            .child(hint_line(
                theme,
                tr("键值随连接保存并注入驱动配置；只填目标驱动真正认的参数名——写错的键会让连接直接失败，而不是被忽略"),
            ))
            .child(panel)
            .into_any_element(),
    ))
}
