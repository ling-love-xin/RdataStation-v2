//! 「引擎扩展」独立管理面（右侧 Sheet）。
//!
//! 落点裁决见 `docs/architecture/plugin/engine-extensions.md` §4：**不**塞进分析引擎浮层，
//! 那层只放「扩展 N/M + 跳转」。本文件只做承载（Sheet + 订阅），主体渲染直接复用
//! 插件管理页里那一份 [`crate::panels::extensions::render_extensions_body`] —— 同一份数据、
//! 两种容器，不复制第二套，避免两处口径各自漂移。
//!
//! 为什么内容挂成 Entity 而不是在宿主里直接建 `Div`：`open_sheet` 的 builder 是 `Fn`
//! （window 层重建时会再跑），而扩展清单来自 `PluginManagerPanel`、由后台异步刷新 ——
//! 只有挂成 View 才能 `observe` 面板实体，数据到了自动重绘，否则会停在「读取中…」。

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::*;
use shared::i18n::{tr, tr_fmt};

use crate::panels::extensions;
use crate::panels::EngineExtensionSummary;
use crate::panels::PluginManagerPanel;

/// Sheet 宽度（rem）：够放下「扩展名 / 能力 / 大小 / 来源 / 动作」五列，又不至于盖掉半个窗口。
const SHEET_WIDTH_REMS: f32 = 42.0;

/// 状态栏 chip 的四态文案（纯函数：只有它进单测，render 只负责摆放）。
///
/// 四态见 `docs/architecture/plugin/engine-extensions.md` §4.1：
/// 没取到 → `扩展 ?`；有偏差 → `扩展 · N 处偏差`（偏差优先，先看会坏的那几个）；
/// 否则 → `扩展 {ready}/{abilities}`。
pub fn chip_text(summary: EngineExtensionSummary) -> String {
    if !summary.probed {
        tr("扩展 ?").to_string()
    } else if summary.drift > 0 {
        // 带插值的句子必须走 `tr_fmt`（模板进词表），`format!` 之后再翻译永远查不到表。
        tr_fmt("扩展 · {} 处偏差", &[&summary.drift])
    } else {
        tr_fmt("扩展 {}/{}", &[&summary.ready, &summary.abilities])
    }
}

/// 引擎扩展管理面内容。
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

/// 打开「引擎扩展」Sheet（分析引擎浮层页脚入口调用）。
///
/// 顺手把插件管理页里的同区块展开：从两个入口进来看到的状态应当一致，
/// 不能出现「Sheet 里说装了 5 个、插件页区块还是收起的」。
pub fn open_engine_extensions_sheet(
    window: &mut Window,
    cx: &mut App,
    manager: Entity<PluginManagerPanel>,
) {
    manager.update(cx, |panel, cx| panel.expand_extensions(cx));
    let view = cx.new(|cx| EngineExtensionsView::new(manager, cx));
    window.open_sheet(cx, move |sheet, _window, _cx| {
        let view = view.clone();
        sheet
            .title(tr("引擎扩展"))
            .size(rems(SHEET_WIDTH_REMS))
            .child(view)
    });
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
        assert_eq!(chip_text(summary(5, 0, 0, false)), tr("扩展 ?"));
    }

    #[test]
    fn drift_wins_over_ready_count() {
        // 有偏差时先看会坏的那几个：即使 5 个都装着，也不能只显示 5/5
        assert_eq!(
            chip_text(summary(5, 5, 2, true)),
            tr_fmt("扩展 · {} 处偏差", &[&2])
        );
    }

    #[test]
    fn full_ready_shows_counts() {
        assert_eq!(
            chip_text(summary(5, 5, 0, true)),
            tr_fmt("扩展 {}/{}", &[&5, &5])
        );
    }

    #[test]
    fn partially_installed_shows_counts() {
        assert_eq!(
            chip_text(summary(5, 4, 0, true)),
            tr_fmt("扩展 {}/{}", &[&4, &5])
        );
    }
}