// 责任: 把宿主推来的编辑行为三开关（自动换行 / 自动闭合括号 / 智能缩进）转给正文，
// 并保证"没变不打扰"——面板层只是转发口，判据与落值次序都在 `body::edit_prefs`。
//
// 为什么单独一支：`panel/view/mod.rs` 已贴门禁 ⑦ 的 1200 行硬线（现 1196 行），
// 这三行转发放进去就得先拆别的段；与书签两档（`view/bookmarks.rs`）同一条口径：
// 「宿主按设置推的投影参数」各占一个小组，不并进渲染主线。
//
// 不拆理由：一个函数，拆无可拆。

use gpui_kit::*;

use crate::body::EditPrefs;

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
}
