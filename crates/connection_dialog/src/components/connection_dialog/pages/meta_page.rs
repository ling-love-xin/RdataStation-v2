//! 元数据页（刀 7）：对齐 DBeaver「元数据」页的位置，但**只发布有消费点的项**。
//!
//! DBeaver 那页有六项（`PrefPageMetaData`：独立元数据连接 / 大小写敏感标识符 / 附加 DDL
//! 信息 / 服务端对象过滤 / 禁用额外元数据读取 / 读取昂贵属性）。逐项查"本仓读这个值的地方在哪"
//! 之后，只有**一项**能落地：
//!
//! - **显示系统对象** → `advanced_options.navigator.show_system_objects`：消费点是
//!   `workbench/src/components/nav_host.rs::show_system_objects`——导航树列举 schema / catalog 时
//!   按它决定是否把 `pg_catalog` / `information_schema` / `mysql` 这类系统命名空间列出来。
//!   这条字段在对话框里早就有读写（`state.rs` 回读 + `advanced_options` 写回 + 草稿快照），
//!   唯独缺一个控件——补的就是这个缺口（刀 6 遗留项 ③）。
//!
//! 其余五项**一律不发布**，理由分三类（见开发计划 §6 刀 7 的核查矩阵）：
//!
//! | DBeaver 项 | 本仓实情 |
//! | --- | --- |
//! | 独立元数据连接 | 引擎是单通道，没有 metadata 专用连接池；做出来就是假开关 |
//! | 大小写敏感标识符 | 标识符引号 / 折叠由方言固定（`dialect.quote_ident`），没有连接级读取点 |
//! | 附加 DDL 信息 | DDL 由客户端 `sql_gen` 从已读元数据拼装，不额外查询，没有可省的往返 |
//! | 服务端对象过滤 | 列举后由客户端过滤，驱动层没有服务端过滤通道 |
//! | 禁用额外元数据读取 | 索引 / 约束是展开表时按需拉取，连接初始化不批量读，没有可关的总开关 |
//! | 读取昂贵属性 | **已有主**：全局 `navigator.row_estimate`；连接页再放一个就是同一开关两个位置 |
//!
//! 编辑态与新建态同源：本页只读实体，不判断 `editing`。

use super::super::*;

/// 元数据页。
///
/// `form_disabled` 与其余页同源（未选驱动 → 置灰）：没有驱动就没有"这条连接怎么读元数据"。
pub(crate) fn meta_page_ui<H: 'static>(
    state: &Rc<ConnectionDialogState<H>>,
    entity: &Entity<H>,
    form_disabled: bool,
    theme: &Theme,
    make_section: &dyn Fn(&'static str, Icon, Hsla, &str, AnyElement) -> Div,
) -> Div {
    let state_click = Rc::clone(state);
    let entity_click: Entity<H> = (*entity).clone();
    let show_system = state.show_system_objects.get();

    // ---- ① 系统对象 ----
    let system_body = dialog_form(theme)
        .child(form_field(
            theme,
            tr("系统对象"),
            div()
                .h_flex()
                .items_center()
                .gap(rems(GAP_SM))
                .child(
                    // 组件 `Switch`（决策 #84）：回调传的是"请求值"，不是取反。
                    Switch::new(ElementId::Name(SharedString::from(
                        "meta-show-system-objects",
                    )))
                    .checked(show_system)
                    .disabled(form_disabled)
                    .on_click({
                        let state_click = Rc::clone(&state_click);
                        let entity = entity_click.clone();
                        move |want, _window, app| {
                            state_click.show_system_objects.set(*want);
                            entity.update(app, |_, cx| cx.notify());
                        }
                    }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("在导航树中显示")),
                ),
        ))
        .child(form_hint(
            theme,
            tr(
                "系统对象指 pg_catalog、information_schema、mysql 这类库自带的 catalog / schema；默认隐藏，避免它们在树里压过业务 schema",
            ),
        ))
        .child(form_hint(
            theme,
            tr("只改导航树的列举结果，不改服务端权限，也不影响 SQL 能查到什么"),
        ));

    // ---- ② 未发布的五项：禁用行 + 一句原因（不做假开关）----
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
            tr("独立元数据连接"),
            tr("引擎每条连接只有一条物理通道，没有元数据专用连接池，选了不会另开一条"),
        ))
        .child(disabled_row(
            tr("大小写敏感标识符"),
            tr("标识符的引号与折叠由方言固定，没有连接级的读取点，开关不会改变任何行为"),
        ))
        .child(disabled_row(
            tr("附加 DDL 信息"),
            tr("DDL 由客户端按已读元数据拼装，不额外查询数据库，没有可省的往返"),
        ))
        .child(disabled_row(
            tr("服务端对象过滤"),
            tr("对象过滤在列举之后由客户端执行，驱动层没有服务端过滤通道"),
        ))
        .child(disabled_row(
            tr("禁用额外元数据读取"),
            tr("索引与约束是展开某张表时才按需拉取，连接初始化不批量读，没有可关的总开关"),
        ))
        .child(disabled_row(
            tr("读取昂贵属性"),
            tr("已有全局开关：设置 › 数据源导航 › 行内信息 › 行估计徽标"),
        ))
        .child(
            div()
                .w_full()
                .pt_1()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr(
                    "以上六项没有连接级消费点，暂不发布；接上后在此逐个解锁（不做假开关）",
                )),
        );

    div()
        .v_flex()
        .gap(rems(GAP_MD))
        .w_full()
        .child(make_section(
            "meta-system-objects",
            lucide("icons/database.svg"),
            theme.colors.primary,
            tr("系统对象"),
            system_body.into_any_element(),
        ))
        .child(make_section(
            "meta-unsupported",
            lucide("icons/info.svg"),
            theme.colors.muted_foreground,
            tr("其他元数据项"),
            unsupported_body.into_any_element(),
        ))
}
