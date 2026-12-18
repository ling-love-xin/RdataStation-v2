//! 「引擎扩展」浮层：贴触发按钮向上开，与分析引擎浮层同一套尺寸与外框。
//!
//! 落点裁决见 `docs/architecture/plugin/engine-extensions.md` §4 / §13：**不**塞进分析引擎
//! 浮层（那层只放「扩展 N/M + 跳转」），但也不再是右侧整高 `Sheet` —— 2026-12-11 用户明确
//! 「从按钮处弹出、不要为了铺满而铺满」，改为贴状态栏 chip 的 `Popover`。
//!
//! 主体渲染直接复用插件管理页里那一份 [`crate::panels::extensions::render_extensions_body`] ——
//! 同一份数据、两种容器，不复制第二套，避免两处口径各自漂移。
//!
//! 为什么内容挂成 Entity 而不是在 `Popover::content` 里直接建 `Div`：`content` 是 `Fn`
//! （每帧重跑），而扩展清单来自 `PluginManagerPanel`、由后台异步刷新 —— 只有挂成 View 才能
//! `observe` 面板实体，数据到了自动重绘，否则会停在「读取中…」。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::separator::Separator;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use shared::i18n::{tr, tr_fmt};

use crate::components::engine_health::ui;
use crate::panels::extensions;
use crate::panels::EngineExtensionSummary;
use crate::panels::PluginManagerPanel;

/// 状态栏 chip 的四态文案（纯函数：只有它进单测，render 只负责摆放）。
///
/// 四态见 `docs/architecture/plugin/engine-extensions.md` §14：
/// 没取到 → `能力 ?`；有偏差 → `能力 · N 处偏差`（偏差优先，先看会坏的那几个）；
/// 否则 → `能力 {ready}/{abilities}`。
///
/// 为什么叫「能力」不是「扩展」：`duckdb_extensions()` 会把官方目录 32 项全列出来，
/// 「扩展 5/5」会被误读成「32 个里只装了 5 个」；RDS 真正在乎的是 5 项能力能不能用。
pub fn chip_text(summary: EngineExtensionSummary) -> String {
    if !summary.probed {
        tr("能力 ?").to_string()
    } else if summary.drift > 0 {
        // 带插值的句子必须走 `tr_fmt`（模板进词表），`format!` 之后再翻译永远查不到表。
        tr_fmt("能力 · {} 处偏差", &[&summary.drift])
    } else {
        tr_fmt("能力 {}/{}", &[&summary.ready, &summary.abilities])
    }
}

/// 引擎扩展浮层的内容视图（订阅插件管理页实体，数据到了自动重绘）。
pub struct EngineExtensionsView {
    /// 数据与动作都在插件管理页实体上：本视图只做订阅 + 排版。
    manager: Entity<PluginManagerPanel>,
    /// 面板 `cx.notify()` → 本视图重绘（持有即生效，drop 即退订）。
    _observe: Subscription,
}

impl EngineExtensionsView {
    fn new(manager: Entity<PluginManagerPanel>, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&manager, |_, _, cx| cx.notify());
        Self { manager, _observe }
    }
}

impl Render for EngineExtensionsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 先算主题（要 `cx`），再借面板（也要 `cx`）：顺序反了会 E0502。
        let theme = cx.theme().clone();
        let body = {
            let panel = self.manager.read(cx);
            extensions::render_extensions_body(panel, &theme, self.manager.clone())
        };
        div()
            .id("engine-extensions-body")
            .v_flex()
            .w_full()
            .text_sm()
            .child(body)
    }
}

/// 装配「引擎扩展」浮层：把触发按钮当锚点，**向上**开（它在状态栏 / 底栏）。
///
/// `Popover` 的 `content` 每帧重跑，所以实体只在 `on_open_change(true)` 建一次、存进
/// `window.use_keyed_state` 的槽位；关掉就清空，避免拿着已卸载的面板。
/// 把「引擎扩展」浮层挂到 `trigger` 上，返回可直接塞进状态栏的 `AnyElement`。
///
/// `on_open` 是打开时的回调（宿主用它让状态栏 chip 下一帧重取摘要）。它必须由
/// `on_open_change` 触发，不能在装配函数里直接调用：装配函数跑在 `render` 路径上，
/// 若在那里改 Summary 的 `requested` 标志，会变成
/// 「重绘 → 置位 → 后台取数 → notify → 重绘」的死循环。
///
/// `Popover::content` 是 `Fn`、每帧重跑，所以实体本身不放闭包里，存在
/// `window.use_keyed_state` 的槽位上（与 `engine_health::view::engine_popover` 同一写法）。
pub fn engine_extensions_popover(
    manager: Entity<PluginManagerPanel>,
    trigger: Button,
    on_open: Rc<dyn Fn(&mut App)>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let slot = window.use_keyed_state("engine-extensions-slot", cx, |_, _| {
        Rc::new(RefCell::new(None::<Entity<EngineExtensionsView>>))
    });
    let slot_open = slot.clone();
    let slot_content = slot.clone();
    Popover::new("engine-extensions-popover")
        // 触发容器不参与压缩：状态栏右区条目多，flex 收缩会把 chip 挤到看不见。
        .flex_none()
        // 与 `engine_popover` 同一个锚：向上开、与按钮左沿对齐。
        .anchor(Anchor::BottomLeft)
        .overlay_closable(true)
        .on_open_change(move |open, _window, cx| {
            if *open {
                // 先让 chip 的摘要下次重绘时重取，再展开插件页区块。
                // 两者都是"打开"这个事件的一部分，绝不能挪进 `render` 路径。
                on_open(cx);
                manager.update(cx, |panel, cx| panel.expand_extensions(cx));
                let view = cx.new(|cx| EngineExtensionsView::new(manager.clone(), cx));
                *slot_open.read(cx).borrow_mut() = Some(view);
            } else {
                *slot_open.read(cx).borrow_mut() = None;
            }
        })
        .trigger(trigger)
        .content(move |_state, _window, cx| {
            // 内容闭包每帧重跑：只读槽位，不在这里建实体。
            let entity = slot_content.read(cx).borrow().clone();
            let Some(entity) = entity else {
                return div().into_any_element();
            };
            panel(&entity, cx)
        })
        .into_any_element()
}

/// 浮层本体：标题行（面板名 + 扩展目录口径）→ 分隔线 → 可滚动的主体。
///
/// 外壳与 [`super::engine_health::view`] 的 `panel` 逐项对齐（同宽、同高上限、同 `gap`、
/// 标题行同一字号与 muted 副标题），差异只在没有页脚 —— 这里没有跨页跳转的动作。
fn panel(
    entity: &Entity<EngineExtensionsView>,
    cx: &mut Context<PopoverState>,
) -> AnyElement {
    let muted = cx.theme().colors.muted_foreground;
    div()
        .id("engine-extensions-panel")
        .v_flex()
        .w(rems(ui::PANEL_WIDTH))
        .max_h(rems(ui::PANEL_MAX_HEIGHT))
        .gap_2()
        .child(
            div()
                .h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .child(tr("能力扩展"))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(tr("分析引擎的 DuckDB 能力扩展")),
                ),
        )
        .child(Separator::horizontal())
        .child(
            div()
                .id("engine-extensions-scroll")
                // 高度 auto + 封顶：auto 高度容器里用 `flex_1` 会塌成 0 高
                // （同 `ui::PANEL_BODY_MAX_HEIGHT` 的注释）。
                .max_h(rems(ui::PANEL_BODY_MAX_HEIGHT))
                .overflow_y_scrollbar()
                .child(entity.clone()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    // 不用 `use super::*`：外层把 `gpui_kit::*` 引进来了，其中也有一个 `test`
    // 属性宏，glob 过来会把标准 `#[test]` 遮住（报「recursion limit reached」）。
    use super::chip_text;
    use crate::panels::EngineExtensionSummary;
    use shared::i18n::{tr, tr_fmt};

    fn summary(abilities: usize, ready: usize, drift: usize, probed: bool) -> EngineExtensionSummary {
        EngineExtensionSummary {
            abilities,
            ready,
            drift,
            probed,
        }
    }

    #[test]
    fn not_probed_shows_question_mark() {
        // 取数失败 / 还没跑：不能显示 0/5，那是在假装「一个都没装」。
        // 期望值同样走 `tr`：`LOCALE` 是进程级全局，别的测试切到英文时字面量断言会偶发红。
        assert_eq!(chip_text(summary(5, 0, 0, false)), tr("能力 ?"));
    }

    #[test]
    fn drift_wins_over_ready_count() {
        // 有偏差时先看会坏的那几个：即使 5 个都装着，也不能只显示 5/5
        assert_eq!(
            chip_text(summary(5, 5, 2, true)),
            tr_fmt("能力 · {} 处偏差", &[&2])
        );
    }

    #[test]
    fn full_ready_shows_counts() {
        assert_eq!(
            chip_text(summary(5, 5, 0, true)),
            tr_fmt("能力 {}/{}", &[&5, &5])
        );
    }

    #[test]
    fn partially_installed_shows_counts() {
        assert_eq!(
            chip_text(summary(5, 4, 0, true)),
            tr_fmt("能力 {}/{}", &[&4, &5])
        );
    }
}