// 责任: 解释计划树——把 `PlanView` 摆成一列缩进行（算子类型 + 标签），纯渲染。
//
// 边界：
//   - 不算深度、不排序（services 已经按「根在前、父在子前」排好，`depth` 就是缩进）；
//   - 不画连线：计划是 DAG，而对话框宽度里连线的可读性远不如缩进；要图就复制 mermaid 源码
//     （页脚那颗按钮与这里的树同源）。
//   - 只读行，不带点击：算子不可跳转（逻辑算子没有对应的文本位置），给可点样式是骗人。

use editor_model::sql_panel::PlanView;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

/// 每深一层缩进多少 rem（基准是主题字号，不是 4px）
const INDENT_REM: f32 = 0.75;
/// 算子类型列的固定宽（`SetOperation` 这类长名要放得下，短名也不缩）
const KIND_WIDTH_REM: f32 = 5.5;

/// 计划树（对话框 `child(...)` 直接用）
pub fn render(plan: &PlanView, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let foreground = theme.colors.foreground;
    let muted = theme.colors.muted_foreground;
    let accent = theme.colors.primary;
    let mono = theme.mono_font_family.clone();

    let mut list = div().v_flex().w_full().gap_1();
    for (index, step) in plan.steps.iter().enumerate() {
        // 根算子给主题色：一眼能认出"结果是从这里出来的"
        let label_color = if step.depth == 0 { accent } else { foreground };
        list = list.child(
            div()
                .id(SharedString::from(format!("plan-step-{index}")))
                .h_flex()
                .items_start()
                .gap_2()
                .pl(rems(INDENT_REM * step.depth as f32))
                .child(
                    div()
                        .flex_none()
                        .w(rems(KIND_WIDTH_REM))
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(muted)
                        .text_ellipsis()
                        .child(SharedString::from(step.kind.clone())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(label_color)
                        .text_ellipsis()
                        .child(SharedString::from(step.label.clone())),
                ),
        );
    }
    list.into_any_element()
}
