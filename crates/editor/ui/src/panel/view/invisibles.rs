// 责任: 不可见字符（空白字符 / 逐档隐藏字符）在**视图这一层**的开关、计数与定位——把面板上的
// 九行开关落到正文（`EditorBody`），再把「现在开着什么」交给状态栏那一格。
//
// 边界: 不画字符、不扫文本、不判哪些码点算隐藏字符——三件事分别在
// 内核（空格与制表符的 `•` / `→`，`vendor/gpui-base/src/input/base/element.rs`）、
// 正文装配（`body::EditorBody` 的标注集合）、纯判据（`editor_model::hidden`）。
//
// 为什么拆出本文件：`panel/view/mod.rs` 已顶到门禁 ⑦ 的 1200 行硬拦；这一组方法
// 自成一体（同一件事的开关 + 读口 + 定位），与 `status.rs`（状态栏摆放）、`status_panels.rs`
// （详情浮层）同一类"按屏切分"的拆法，不是在 1200 行处随手截断。
//
// 为什么这些开关都**不发** `StatusChanged`：它们是显示偏好，不是文档事实——旧栈 2c
// 的裁决是"不随会话持久化"，宿主既不用落盘也不用重建会话；重绘由视图 `notify` 触发。

use editor_model::hidden::HiddenKind;
use gpui_kit::*;

use super::EditorView;

impl EditorView {
    /// 显示空白字符（空格 `•` / 制表符 `→`）：落内核 `set_show_whitespaces`，渲染全在内核
    ///
    /// 内核把这两者放在**同一个布尔**里（`state.show_whitespaces`，0.10.0 实测），
    /// 因而面板上它们是**一行**「空格 / 制表符」——拆成两行要打 vendor patch，不做。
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

    /// 单档隐藏字符的开关（面板每行右侧那个 `Switch` 的唯一落点）
    ///
    /// 内核 `RangeDecorationStyle` 只有 `Fill` / `Frame`（没有 replacement 字形），所以这是
    /// **填充标注**而不是把字符替换成 `·`——能力边界在内核，不在本层取舍。
    pub fn set_hidden_kind(&mut self, kind: HiddenKind, on: bool, cx: &mut Context<Self>) {
        let mut set = self.body.read(cx).hidden_set();
        if set.contains(kind) == on {
            return;
        }
        set.set(kind, on);
        self.body.update(cx, |body, body_cx| body.set_hidden_set(set, body_cx));
        cx.notify();
    }

    /// 八档一次全开 / 全关（面板底部两枚按钮）
    ///
    /// 只作用于隐藏字符八档；「空格 / 制表符」那行是内核开关，由调用方一并处理
    /// （面板的「全部开启」把两处都开，语义就是"全都标出来"）。
    pub fn set_all_hidden(&mut self, on: bool, cx: &mut Context<Self>) {
        let mut set = self.body.read(cx).hidden_set();
        if on {
            set.set_all();
        } else {
            set.clear();
        }
        self.body.update(cx, |body, body_cx| body.set_hidden_set(set, body_cx));
        cx.notify();
    }

    /// 当前不可见字符的开关状态（状态栏那一格与测试的读口）
    pub fn invisibles(&self, cx: &App) -> crate::chrome::status_bar::Invisibles {
        let body = self.body.read(cx);
        crate::chrome::status_bar::Invisibles {
            whitespace: body.show_whitespaces(),
            hidden: body.hidden_set(),
        }
    }

    /// 各档命中数（面板每行的「本文 N 处」）
    pub fn hidden_counts(&self, cx: &App) -> [usize; HiddenKind::COUNT] {
        self.body.read(cx).hidden_counts(cx)
    }

    /// 定位：把选区落到某档的第一处（返回是否找到）
    ///
    /// 只做「选中第一处」，不做"下一处循环"——那需要再记一个游标，属另一件事；
    /// 找不到时不动选区，交由面板显示"本文没有"。
    pub fn locate_hidden(&mut self, kind: HiddenKind, cx: &mut Context<Self>) -> bool {
        let Some(range) = self.body.read(cx).first_hidden(kind, cx) else {
            return false;
        };
        self.body
            .update(cx, |body, body_cx| body.select_range(range.start, range.end, body_cx));
        cx.notify();
        true
    }

    /// 已落到内核的隐藏字符标注区间（字节，升序；一档都没标 = 空）
    ///
    /// 测试用它区分"本地算过"与"真交给内核了"：`RangeDecorationCollection::get_ranges`
    /// 读的是内核那份集合，不是本层缓存。
    pub fn invisible_ranges(&self, cx: &App) -> Vec<std::ops::Range<usize>> {
        self.body.read(cx).invisible_ranges(cx)
    }
}
