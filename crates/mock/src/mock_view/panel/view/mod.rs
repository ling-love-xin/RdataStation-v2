//! 右栏四区渲染：工具栏 / 工作集 / 场景集 / 历史。
//!
//! 排版沿 PanelToolbar（区头那一档）+ 面板内滚动体，四区自上而下：
//!
//! ```text
//! ┌ 工具栏：＋表  ＋场景  [搜索]                    12 张表 ┐
//! ├ 工作集：表清单（状态点 / 表名 / 列行数 / 删）           │  ← 勾了场景只显示该场景的表
//! │   ↳ orders.user_id → users.id                        │
//! ├ 场景集：默认 · 零售电商 …（勾选 / 改名 / 删 / 出口）    │
//! └ 历史：最近运行（重放 / 删除，可折叠）                   │
//! ```
//!
//! 为什么要四区而不是三区：**工作集**回答「我设计了哪些表」，**场景集**回答「这些表怎么分组落库」，
//! 两者是不同的问题，混在一个「工具集」里会让"这张表属于谁"变得说不清。

use super::*;
// 主题类型只在这里用到（`cx.theme().clone()` 的显式标注）；其余色值都经 `style::*` 原语取
use gpui_kit::component::Theme;

mod central;
mod form;
mod history;
mod scenes;
mod toolbar;
mod workset;

pub(crate) use form::{complex_form_line, form_line};

impl Render for MockPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 右 Dock 内容区自身可滚动（Dock 的 `#tab-content` 不产生滚动，见布局规格）。
        // 工具栏**移出滚动体与 `p_2`**：它属于面板头那一档，必须紧贴 dock 标签条、
        // 与正文同左缘（`PanelToolbar` 自带 8 内距，正文也是 8）。
        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .bg(cx.theme().colors.background)
            .child(self.render_toolbar(window, cx))
            .child(
                div()
                    .id("mock-panel-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        div()
                            .v_flex()
                            .gap_3()
                            .w_full()
                            .px_2()
                            .pt_2()
                            .pb_2()
                            .child(self.render_workset(window, cx))
                            .child(self.render_scene_set(window, cx))
                            .child(self.render_history(window, cx)),
                    ),
            )
    }
}
