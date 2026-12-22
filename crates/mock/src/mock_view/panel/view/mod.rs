//! 右栏：面板头 / 工具栏 / **三段分组容器**（工作集 · 场景集 · 历史）/ 状态栏。
//!
//! ```text
//! ┌ Mock 数据                                    4 张 · 3 场景 ┐  ← 面板头
//! ├ ＋表  ＋场景  [搜索…]                                      │  ← 工具栏（面板级：创建 + 查找）
//! ├ ▾ 工作集 4              ⟨生成⟩⟨落库⟩⟨草稿⟩⟨导出⟩          │  ← 段头常驻（收起也看得见）
//! │   表清单（状态点 / 表名 / 列行数 / 删）…                    │  ← 段体自滚
//! ├ ▾ 场景集 3  …                                             │
//! └ ▸ 历史 12                                                 │
//! ├ 4 张表 · 3 个场景 · 已选 2 张                               │  ← 状态栏
//! ```
//!
//! # 为什么是「分组容器」而不是「顺序堆叠 + 整页滚动」
//!
//! 旧版把三段依次画进**一个**滚动条里：历史一长，工作集的表就被顶出视野，三段的头
//! 也跟着内容一起滚走——用户既回不到「上面还有两段」，也点不到批量动作。改成三段
//! 各自折叠的**分组容器**后：展开段吃满剩余高度、段体自己滚；收起段塌成一行头沉到底；
//! 外层不滚（两层滚动会让滚轮卡在错误的那一层）。
//!
//! 形态与「数据对象」「草稿箱」一致（`tree::GroupHeader` + `Collapsible`，共用原语，
//! 不在本模块手搓折叠头）。
//!
//! # 三段各自回答什么
//!
//! - **工作集**：「我设计了哪些表」——有且只有一套，最小单元是表；
//! - **场景集**：「这些表按什么分组落库」——场景是容器（类比 schema），删它不动表；
//! - **历史**：「跑过什么」——运行日志，可把种子与语言填回去。

use super::*;
use gpui_kit::component::Theme;
use gpui_kit::component::collapsible::Collapsible;

mod central;
mod form;
mod history;
mod scenes;
mod toolbar;
mod workset;

pub(crate) use form::{complex_form_line, form_line};

impl Render for MockPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 三段各自先落成 `AnyElement`：三处都要 `&mut self/window/cx`，不立即收尾
        // 会同时持有三次可变借用（E0499）。
        let workset = self.render_workset(window, cx).into_any_element();
        let scenes = self.render_scene_set(window, cx).into_any_element();
        let history = self.render_history(window, cx).into_any_element();
        let any_expanded =
            !self.workset_collapsed || !self.scenes_collapsed || !self.history_collapsed;
        let body = div()
            .v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .debug_selector(|| "mock-sections".to_string())
            .child(workset)
            .child(scenes)
            .child(history);
        // 三段全收起：撑一枚弹性空隙让三行头**整体沉底**（否则它们贴在面板顶部，
        // 看起来像还没加载完）。任一段展开时它自己 `flex_1` 吃满，不需要这枚空隙。
        let body = body.when(!any_expanded, |s| {
            s.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .debug_selector(|| "mock-sink-spacer".to_string()),
            )
        });

        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .bg(cx.theme().colors.background)
            .child(self.render_panel_head(cx))
            .child(self.render_toolbar(window, cx))
            .child(body)
            .child(self.render_status_bar(cx))
    }
}

impl MockPanel {
    /// 面板头：面板叫什么 + 规模（规模是**状态**，不是工具栏内容）。
    fn render_panel_head(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let scale = format!(
            "{} {} · {} {}",
            self.tables.len(),
            tr("张"),
            self.scenes.len(),
            tr("场景")
        );
        PanelToolbar::new("mock-panel-head")
            .left(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.colors.foreground)
                            .child(tr("Mock 数据")),
                    ),
            )
            .right(card_note(&theme, scale))
            .into_any_element()
    }

    /// 底部状态栏（24px）：左边是「你眼前有什么、选了什么」，右边是只读标记。
    ///
    /// 这一行是**状态**不是动作：挤进面板头会占掉动作按钮的位置，也让每块面板的头
    /// 长得不一样（与数据对象 / 资产库同一档口径）。
    fn render_status_bar(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let visible = self.visible_tables().len();
        let mut text = if let Some(id) = self.focused_scene {
            let name = self
                .scene(id)
                .map(|scene| scene.name.clone())
                .unwrap_or_default();
            format!("{visible} {} · {name}", tr("张表"))
        } else {
            format!("{} {}", visible, tr("张表"))
        };
        if !self.picked_tables.is_empty() {
            text.push_str(&format!(
                " · {} {}",
                tr("已选"),
                self.picked_tables.len()
            ));
        }
        if !self.picked_scenes.is_empty() {
            text.push_str(&format!(
                " · {} {} {}",
                tr("已选"),
                self.picked_scenes.len(),
                tr("个场景")
            ));
        }
        div()
            .flex_none()
            .h(rems(1.5))
            .h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .border_t_1()
            .border_color(theme.colors.border)
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .debug_selector(|| "mock-status-bar".to_string())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(text),
            )
            .when(self.host.read_only(), |s| {
                s.child(card_note(&theme, tr("只读项目")))
            })
    }
}

/// 一段分组容器：段头常驻（`header`）+ 可折叠段体（`body`）。
///
/// 高度链照抄「数据对象 / 草稿箱」分区：容器 `flex_1`（收起 `flex_none`）→
/// `Collapsible` → content `flex_1 min_h_0 overflow_y_scrollbar`。
///
/// **垂直链每一环都必须显式 `.v_flex()`**：`div()` / `Collapsible` 的 base 默认是**行**
/// 容器，里面的 `flex_1` 只长横向，纵向退化为内容高——段容器就「贴顶堆叠、收起不沉底」。
fn section_frame(
    key: &'static str,
    theme: &Theme,
    header: impl IntoElement,
    collapsed: bool,
    body: impl IntoElement,
) -> Div {
    div()
        .v_flex()
        .w_full()
        .min_h_0()
        .when(!collapsed, |s| s.flex_1())
        .when(collapsed, |s| s.flex_none())
        .debug_selector(move || format!("mock-section-{key}"))
        .child(
            div()
                .flex_none()
                .w_full()
                .pl_1p5()
                .bg(theme.colors.group_box)
                .child(header),
        )
        .child(
            div()
                .v_flex()
                .w_full()
                .min_h_0()
                .when(!collapsed, |s| s.flex_1())
                .when(collapsed, |s| s.flex_none())
                .child(
                    Collapsible::new()
                        .open(!collapsed)
                        .v_flex()
                        .w_full()
                        .min_h_0()
                        .when(!collapsed, |s| s.flex_1())
                        .when(collapsed, |s| s.flex_none())
                        .content(
                            div()
                                .w_full()
                                .flex_1()
                                .min_h_0()
                                .debug_selector(move || format!("mock-section-scroll-{key}"))
                                .overflow_y_scrollbar()
                                .child(
                                    div()
                                        .v_flex()
                                        .w_full()
                                        .gap_2()
                                        .px_2()
                                        .py_2()
                                        .child(body),
                                ),
                        ),
                ),
        )
}
