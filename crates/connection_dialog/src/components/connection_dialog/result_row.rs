use super::*;

/// 结果行（右列末尾的固定高度块）：四级配色 + 级别图标 + 详情 / 复制。
///
/// 从 `render` 那个巨型闭包里抽出来的第一块。它只依赖四样东西：
/// - `result`：当前结果（`None` = 占位高度，保证右列底部不跳）；
/// - `expanded`：详情展开标记（跨帧保留）；
/// - `entity`：展开 / 切换时要 notify 的实体；
/// - `theme`：取色（success / warning / danger / muted）。
///
/// 抽出来的理由是可读性而非性能：改结果行时不必再穿 2.9k 行的闭包。
/// 行为与抽出前逐帧一致（`connection_dialog_ui::result_line_levels_and_detail_entry` 守）。
pub(crate) fn result_row_ui<H: 'static>(
    result: &Rc<RefCell<Option<ResultLine>>>,
    expanded: &Rc<Cell<bool>>,
    entity: &Entity<H>,
    theme: &Theme,
) -> AnyElement {
    let Some(line) = result.borrow().clone() else {
        return div()
            .h(rems(crate::ui::DIALOG_HINT_PLACEHOLDER_HEIGHT))
            .into_any_element();
    };
    // 级别图标：与配色双通道（色弱 / 高对比主题下颜色不一定分得出）。
    let (color, icon) = match line.level {
        ResultLevel::Success => (theme.colors.success, lucide("icons/circle-check.svg")),
        ResultLevel::Warning => (theme.colors.warning, lucide("icons/triangle-alert.svg")),
        ResultLevel::Error => (theme.colors.danger, lucide("icons/circle-x.svg")),
        ResultLevel::Info => (theme.colors.muted_foreground, lucide("icons/info.svg")),
    };
    let mut col = div().v_flex().gap_0p5().flex_1().min_w(rems(0.)).child(
        div()
            .h_flex()
            .items_center()
            .gap_1()
            .text_xs()
            // 语义色只给图标：12px 正文压在本页底色上时 danger / warning 在暗色只有 3.06 / 3.6，
            // 语义色留在「图标」这一层做提示，文字统一走 foreground（明暗两套 ≥ 6.8:1）。
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(color)
                    .child(icon.size(rems(crate::ui::ICON_SIZE_SM))),
            )
            .child(
                div()
                    .text_color(theme.colors.foreground)
                    .child(line.summary.clone()),
            ),
    );
    if result_needs_detail(&line.summary) || line.detail.is_some() {
        let is_expanded = expanded.get();
        if is_expanded {
            col = col.child(
                div()
                    .id("conn-result-detail")
                    // kit 观测：窗口用例断言「展开后正文才可见」。
                    .test_support()
                    .text_xs()
                    .text_color(theme.colors.foreground)
                    .max_h(rems(6.))
                    .overflow_y_scroll()
                    .child(line.detail_text().to_string()),
            );
        }
        let toggle_expanded = expanded.clone();
        let toggle_entity = entity.clone();
        let copy_text = line.detail_text().to_string();
        col = col.child(
            div()
                .h_flex()
                .gap_2()
                .child(
                    // 详情 / 收起：语义 `Button`（ghost + primary 文案）——
                    // 不再手搓可点 div（2026-10-28 审计）。
                    Button::new("conn-result-toggle")
                        .ghost()
                        .with_size(Size::XSmall)
                        .text_color(theme.colors.foreground)
                        .child(if is_expanded {
                            tr("收起")
                        } else {
                            tr("详情")
                        })
                        .on_click(move |_, _, app| {
                            toggle_expanded.set(!toggle_expanded.get());
                            toggle_entity.update(app, |_, cx| cx.notify());
                        }),
                )
                .child(
                    // 复制：语义 `Button`（ghost + primary 文案）。
                    Button::new("conn-result-copy")
                        .ghost()
                        .with_size(Size::XSmall)
                        .text_color(theme.colors.foreground)
                        .child(tr("复制"))
                        .on_click(move |_, _, app| {
                            app.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                copy_text.clone(),
                            ));
                        }),
                ),
        );
    }
    col.into_any_element()
}

