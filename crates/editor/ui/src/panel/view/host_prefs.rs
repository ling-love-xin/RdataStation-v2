// 责任: 把宿主推来的**投影参数**与**谓词输入**转给正文 / 面板——五条口，同一套纪律（自身不留
// 第二份真相：能转给正文的转给正文、由正文的渲染同步点落内核，谓词位直接写面板）：
//   1. 编辑行为三开关（自动换行 / 自动闭合括号 / 智能缩进）；
//   2. 折叠开关（总开关 + 缩进开关 + 自定义开/闭关键字对）；
//   3. 显示行号（内核 `set_line_number`，落值与折叠同处渲染同步点）；
//   4. 「有没有结果集」谓词位（`result.export` 的置灰依据）；
//   5. 折叠态存取（本机层 `LocalDocState.view.folds` ↔ 正文待恢复队列 / 内核账）。
//
// 为什么单独一支：`panel/view/mod.rs` 已贴门禁 ⑦ 的 1200 行硬线（现 1199 行），这三五行转发
// 放进去就得先拆别的段；与书签两档（`view/bookmarks.rs`）同一条口径：「宿主按设置推的投影参数」
// 各占一个小文件，不并进渲染主线。
//
// 不拆理由：两条口都是"一行转发"，再按设置组分文件只会多一层目录。

use gpui_kit::*;

use crate::body::{EditPrefs, FoldOptions};

use super::EditorView;

impl EditorView {
    /// 注入编辑行为三开关（宿主在面板建立后推一次，设置变更时经工作台插座再推）
    ///
    /// 与 [`EditorView::set_bookmark_options`] 同一条纪律：先转给正文、由正文的渲染同步点
    /// 落内核；`EditorView` 自己不留第二份真相（状态栏不展示这三档）。
    pub fn set_edit_prefs(&mut self, prefs: EditPrefs, cx: &mut Context<Self>) {
        self.body
            .update(cx, |body, body_cx| body.set_edit_prefs(prefs, body_cx));
    }

    /// 注入折叠开关（宿主建面板时推一次，设置变更时经工作台插座再推）
    ///
    /// 与 `set_edit_prefs` 的差别：覆盖层（缩进 / 自定义关键字）决定**候选**，正文收到就重装
    /// 高亮工厂；只有总开关等渲染同步点落内核。视图同样不留第二份真相。
    pub fn set_fold_options(&mut self, options: FoldOptions, cx: &mut Context<Self>) {
        self.body
            .update(cx, |body, body_cx| body.set_fold_options(options, body_cx));
    }

    /// 注入「显示行号」（宿主建面板时推一次，设置变更时经工作台插座再推）
    ///
    /// 与 `set_fold_options` 同一条纪律：视图只转给正文，内核落值在正文渲染时做
    /// （`Input::set_line_number` 要 `&mut Window`）。
    pub fn set_line_numbers(&mut self, on: bool, cx: &mut Context<Self>) {
        self.body
            .update(cx, |body, body_cx| body.set_line_numbers(on, body_cx));
    }

    /// 折叠态恢复（本机层 `LocalDocState.view.folds`）：归档到正文的待恢复队列
    pub fn restore_folds(&mut self, spans: Vec<(usize, usize)>, cx: &mut Context<Self>) {
        self.body
            .update(cx, |body, body_cx| body.restore_folds(spans, body_cx));
    }

    /// 当前折起来的区间（宿主「保存 / 关闭」记本机层用）
    pub fn folded_spans(&self, cx: &App) -> Vec<(usize, usize)> {
        self.body.read(cx).folded_spans(cx)
    }

    /// 注入「这份文档此刻有没有结果集」这一位（`result.export` / 结果区命令的置灰依据）
    ///
    /// 结果集只存在结果宿主的存储里（`editor_result_view.rs`），编辑器视图没有读口；宿主每次
    /// 重投影（`resync`）把结论推一次。与前两条不同：这条不改正文，只写面板的谓词输入位，
    /// 所以没有"渲染同步点"，改写后自己补一次重绘（工具栏与菜单按谓词重建命令表）。
    pub fn set_has_result(&mut self, has_result: bool, cx: &mut Context<Self>) {
        if self.panel.has_result() == has_result {
            return;
        }
        self.panel.set_has_result(has_result);
        cx.notify();
    }
}
