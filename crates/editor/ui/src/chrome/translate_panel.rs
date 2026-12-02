// 责任: 方言转译预览的**纯渲染**——把一份 `TranslatePanelState` 摆成统计行 + 分段只读正文。
//
// 边界：
//   - 不算数据（`editor-services` 的 `sql::translate` 算）；
//   - 不开窗口/对话框（宿主 `app` 调 `window.open_dialog`，内容闭包里调本函数）；
//   - 只吃 `&TranslatePanelState + &App`（主题取色），不需要实体、不碰窗口——可直接单测。
//
// 「未转译标红」落在段上：`converted == false` 的段用主题 danger Token 着色。每段一个文本块，
// 段内换行由文本本身保留；段落之间本来就是语句边界，分开渲染不会把语义粘在一起。

use editor_model::translate_panel::TranslatePanelState;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

/// 预览主体（对话框 `child(...)` 直接用）
pub fn preview(state: &TranslatePanelState, cx: &App) -> AnyElement {
    let muted = cx.theme().colors.muted_foreground;
    let danger = cx.theme().colors.danger;
    let mono = cx.theme().mono_font_family.clone();

    let mut content = div()
        .v_flex()
        .w_full()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(state.summary())),
        );

    if let Some(problem) = &state.problem {
        content = content.child(
            div()
                .text_xs()
                .text_color(danger)
                .child(SharedString::from(problem.clone())),
        );
    }

    if !state.blocks.is_empty() {
        let mut body = div().v_flex().w_full().gap_1();
        for block in &state.blocks {
            let row = div()
                .text_xs()
                .font_family(mono.clone())
                .child(SharedString::from(block.text.clone()));
            let row = if block.converted {
                row.text_color(muted)
            } else {
                row.text_color(danger)
            };
            body = body.child(row);
        }
        content = content.child(body);
    }

    content.into_any_element()
}

#[cfg(test)]
mod tests {
    use editor_model::translate_panel::TranslatePanelState;

    /// 两种输入（部分失败 / 整篇拒绝）都能构成快照（渲染本体依赖主题全局，不在单测里跑）
    #[test]
    fn partial_and_refused_states_are_renderable_inputs() {
        let mut partial = TranslatePanelState::new("MySQL", "Postgres");
        partial.transpiled = 1;
        partial.kept_verbatim = 1;
        partial = partial.block("select `a` from t", true).block("select (", false);
        assert_eq!(partial.blocks.iter().filter(|b| !b.converted).count(), 1);

        let refused = TranslatePanelState::new("MySQL", "MySQL").with_problem("源与目标是同一个方言");
        assert!(refused.problem.is_some());
        assert!(!refused.can_apply());
    }
}
