//! 驱动属性页（刀 4：从「高级」页首卡拆出成独立节点）。
//!
//! 为什么单独成页：这组键值是**用户手填、随连接保存**的唯一一组（其余都是引用或策略），
//! 而它原先是"高级"页最上面一张卡——标题写着"高级"，内容却是具体配置，扫读时对不上。
//!
//! 卡片语言保持原样（`make_section` + 同一句"后端未接"说明），逻辑一字未改：
//! 面板本体仍由 `panels::driver_props_panel_ui` 构建，本文件只负责"放进哪一页、加哪句说明"。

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
                "键值随连接保存；引擎尚未把驱动属性注入连接串（后端未接），当前不改变连接行为",
            ))
            .child(panel)
            .into_any_element(),
    ))
}