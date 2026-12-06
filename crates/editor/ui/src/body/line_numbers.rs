// 责任: 「显示行号」开关（设置 `editor.show_line_numbers`）的落值同步点——一条口两半：
// 宿主把**期望值**推给正文（`set_line_numbers`），正文在渲染时与"已落值"比对后写内核
// （`flush_line_numbers`）。写法与 `body/fold.rs` 的 `flush_fold_options` 一致：
// 内核 setter 要 `&mut Window`，而设置变更的回调口没有窗口，所以统一在渲染时落；
// 值相同不写（内核 `set_line_number` 自己会早退，这里再拦一层）。
//
// 与折叠那半的唯一差别：`set_fold_options` 换高亮工厂时自己会 notify，这里只改一个字段，
// 不 notify 的话无人在下一帧重跑 `render`，同步点永不执行（实测：用例里推 false 后
// 内核仍为 true）。所以**值真变了才 notify**，连推两次同一个值只重绘一次。
//
// 为什么单独一支：`body/mod.rs` 已贴门禁 ⑦ 的 1200 行硬线（现 1182 行），这三五行并进主线
// 就得先拆别的段。

use gpui_kit::*;

use super::EditorBody;

impl EditorBody {
    /// 注入「显示行号」（宿主建面板时推一次，设置改动经工作台插座再推）
    ///
    /// 只记期望值 + 变更时重绘：内核落值在 `render` 的同步点做，宿主连续推两次
    /// （建面板 + 设置变更）不会各触发一次重绘。
    pub fn set_line_numbers(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.line_numbers() == on {
            return;
        }
        self.line_numbers = on;
        cx.notify();
    }

    /// 期望值（状态栏与测试回读用）
    pub fn line_numbers(&self) -> bool {
        self.line_numbers
    }

    /// render 同步点：期望值与已落值不一致时才写内核（`is_folding` 那条纪律）
    pub(super) fn flush_line_numbers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on = self.line_numbers;
        if self.line_numbers_wall == on {
            return;
        }
        let state = self.state.clone();
        state.update(cx, |state, state_cx| {
            state.set_line_number(on, window, state_cx);
        });
        self.line_numbers_wall = on;
    }
}
