//! 独立窗口标题栏（`WindowTitleBar`）：弹出来的窗口顶部那一条的**统一形态**。
//!
//! ## 为什么要有这一层
//!
//! Windows 上 `TitleBar::window_options()` 会把系统标题栏藏掉（`titlebar.appears_transparent
//! = true`；引擎侧落到 `gpui-pre-windows` 的 `hide_title_bar`，`gpui-pre` 的字段注释原文是
//! "Should the default system titlebar be hidden to allow for a custom-drawn titlebar?"），
//! 所以标题**只能靠视图自绘**。此前 11 个独立窗口分成两套写法：
//!
//! - 主窗 / 方言转换 / 血缘 / 解释查询：`.h(rems(TITLE_BAR_HEIGHT))` + `.bg(title_bar)` +
//!   左内距 + `SEMIBOLD`，是「标题栏」的样子；
//! - 能力扩展 / 数据源设置 / 密钥 / 加源 / 源表单 / 文件源表单：`TitleBar::new().child(一行字)`，
//!   高度靠组件内部 34px、底色靠组件内部渐变、字重是常规——**停在「一行小字」的层次**，
//!   用户的原话是「弹出的真实窗口好像都没有标题」。
//!
//! 本层把这一条收到一处，顺带修掉两个不同源：
//!
//! 1. **高度**：组件内部 `TITLE_BAR_HEIGHT` 是 34px，项目常量 `ui::TITLE_BAR_HEIGHT` 是 2.75rem
//!    （44px，主窗在用）。这里统一走项目常量。
//! 2. **名字**：`window_options()` 写进 HWND 的标题（任务栏 / Alt-Tab 显示）与
//!    `WindowTitleBar::new()` 画在窗口里的标题，**必须吃同一个文案 key**。此前能力扩展窗口
//!    任务栏叫「引擎能力」、窗口里叫「能力扩展」，一个窗口两个名字。
//!
//! 内层仍然是官方的 `TitleBar`（自带拖拽、双击最大化、右侧 ─ □ ✕ 与底部 hairline），
//! 本层只负责它内部的图标 / 标题 / 副标题排版与高度、底色（规范：背景与边框由宿主画）。

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::{ActiveTheme as _, Icon, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::ui::TITLE_BAR_HEIGHT;

/// 独立窗口的统一标题栏。
#[derive(IntoElement)]
pub struct WindowTitleBar {
    title: SharedString,
    icon: Option<IconName>,
    subtitle: Option<SharedString>,
    right: Option<AnyElement>,
}

impl WindowTitleBar {
    /// 标题走 `tr`：key 就是中文原文（与 `window_options` 传同一个 key 才同源）。
    /// 需要拼参数的场景（「凭据 · pg」）传 `format!` 的结果，两处仍必须传同一份。
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            icon: None,
            subtitle: None,
            right: None,
        }
    }

    /// 标题左侧的图标（16px）。没有合适图标时不传。
    /// 收 `impl Into<IconName>`：`component` 保留子集与 `assets` 完整目录两种都能直接传。
    pub fn icon(mut self, icon: impl Into<IconName>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// 标题右侧的浅色副标题（同一行，超宽省略）：用途说明或当前对象，例如「X → Y」。
    pub fn subtitle(mut self, subtitle: impl Into<SharedString>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// 右侧槽（窗口控制按钮左侧）：标题栏上唯一允许放动作的位置，如加源窗的「加源向导」。
    /// 窗口控制按钮由 `TitleBar` 自己画，不要在这里再画一份 ─ □ ✕。
    pub fn right(mut self, el: impl IntoElement) -> Self {
        self.right = Some(el.into_any_element());
        self
    }
}

impl RenderOnce for WindowTitleBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let mut bar = TitleBar::new()
            .h(rems(TITLE_BAR_HEIGHT))
            .pl_2p5()
            .bg(theme.colors.title_bar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.colors.foreground)
                    .when_some(self.icon, |this, icon| this.child(Icon::new(icon).size_4()))
                    .child(self.title)
                    .when_some(self.subtitle, |this, subtitle| {
                        this.child(
                            div()
                                .min_w_0()
                                .text_xs()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(theme.colors.muted_foreground)
                                .text_ellipsis()
                                .child(subtitle),
                        )
                    }),
            );
        if let Some(right) = self.right {
            // 固定宽、不参与标题伸缩：`TitleBar` 内部 `justify_between`，两块分居两端。
            bar = bar.child(
                div()
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .pr_2()
                    .child(right),
            );
        }
        bar
    }
}

/// 独立窗口的开窗选项：`TitleBar` 自绘 + 任务栏名同源。
///
/// 调用方在此之上补 `window_bounds` / `window_min_size` / `icon` 等，不要自己再碰
/// `titlebar.title`——两处写名字就会出现「任务栏一个、窗口里一个」。
pub fn window_options(title: impl Into<SharedString>) -> WindowOptions {
    let mut options = TitleBar::window_options();
    options.titlebar = Some(TitlebarOptions {
        title: Some(title.into()),
        ..TitleBar::title_bar_options()
    });
    options
}

#[cfg(test)]
mod tests {
    // 不用 `use super::*`：父模块的 `use gpui_kit::*` 会带进 `gpui::test` 属性宏，
    // 与标准 `#[test]` 撞名（实测「recursion limit reached while expanding `#[test]`」）。
    use super::{WindowTitleBar, window_options};

    /// 同源守卫：开窗选项里的 HWND 标题必须等于标题栏画的标题。
    /// 这是「一个窗口两个名字」那类回归唯一能静态拦住的地方。
    #[test]
    fn window_options_title_matches_title_bar_title() {
        let key = "能力扩展";
        let options = window_options(key);
        let hwnd_title = options
            .titlebar
            .as_ref()
            .and_then(|titlebar| titlebar.title.clone())
            .expect("window_options 必须写标题");
        let bar = WindowTitleBar::new(key);
        assert_eq!(hwnd_title.to_string(), bar.title.to_string());
        // 顺手挡住「系统标题栏又冒回来」：自绘标题栏的前提是被引擎隐藏。
        assert!(
            options
                .titlebar
                .as_ref()
                .map(|titlebar| titlebar.appears_transparent)
                .unwrap_or(false)
        );
    }
}
