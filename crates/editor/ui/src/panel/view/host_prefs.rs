// 责任: 把宿主按设置推来的**投影参数**转给正文——两条口，同一套纪律（先转给正文，由正文的
// 渲染同步点落内核；面板层只是转发，不存第二份真相）：
//   1. 编辑行为三开关（自动换行 / 自动闭合括号 / 智能缩进）；
//   2. 折叠开关（总开关 + 缩进开关 + 自定义开/闭关键字对）。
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
}
