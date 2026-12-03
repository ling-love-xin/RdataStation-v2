// 责任: 不可见字符（空白字符 / 隐藏字符）在**视图这一层**的开关与读口——把面板上的两个
// 布尔落到正文（`EditorBody`），再把"现在开着什么"交给状态栏那一格。
//
// 边界: 不画字符、不扫文本、不判哪些码点算隐藏字符——三件事分别在
// 内核（空白字符的 `•` / `→`，`vendor/gpui-base/src/input/base/element.rs`）、
// 正文装配（`body::EditorBody` 的标注集合）、纯判据（`editor_model::hidden`）。
//
// 为什么拆出本文件：`panel/view/mod.rs` 已顶到门禁 ⑦ 的 1200 行硬拦；这一组四个方法
// 自成一体（同一件事的开关 + 读口），与 `status.rs`（状态栏摆放）、`status_panels.rs`
// （详情浮层）同一类"按屏切分"的拆法，不是在 1200 行处随手截断。
//
// 为什么两个开关都**不发** `StatusChanged`：它们是显示偏好，不是文档事实——旧栈 2c
// 的裁决是"不随会话持久化"，宿主既不用落盘也不用重建会话；重绘由视图 `notify` 触发。

use gpui_kit::*;

use super::EditorView;

impl EditorView {
    /// 显示空白字符（空格 `•` / 制表符 `→`）：落内核 `set_show_whitespaces`，渲染全在内核
    pub fn set_show_whitespaces(
        &mut self,
        show: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.body
            .update(cx, |body, body_cx| body.set_show_whitespaces(show, window, body_cx));
        cx.notify();
    }

    /// 显示隐藏字符（零宽 / 特殊空格 / C0·C1 控制字符）：落正文的 `RangeDecorationCollection`
    ///
    /// 内核 `RangeDecorationStyle` 只有 `Fill` / `Frame`（没有 replacement 字形），所以这是
    /// **填充标注**而不是把字符替换成 `·`——能力边界在内核，不在本层取舍。
    pub fn set_show_invisible(&mut self, show: bool, cx: &mut Context<Self>) {
        self.body.update(cx, |body, body_cx| body.set_show_invisible(show, body_cx));
        cx.notify();
    }

    /// 当前不可见字符的两个开关（状态栏那一格与测试的读口）
    pub fn invisibles(&self, cx: &App) -> crate::chrome::status_bar::Invisibles {
        let body = self.body.read(cx);
        crate::chrome::status_bar::Invisibles {
            spaces: body.show_whitespaces(),
            hidden: body.show_invisible(),
        }
    }

    /// 已落到内核的隐藏字符标注区间（字节，升序；关着 = 空）
    ///
    /// 测试用它区分"本地算过"与"真交给内核了"：`RangeDecorationCollection::get_ranges`
    /// 读的是内核那份集合，不是本层缓存。
    pub fn invisible_ranges(&self, cx: &App) -> Vec<std::ops::Range<usize>> {
        self.body.read(cx).invisible_ranges(cx)
    }
}
