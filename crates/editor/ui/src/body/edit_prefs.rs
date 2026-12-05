// 责任: 编辑行为三开关（自动换行 / 自动闭合括号 / 智能缩进）从宿主设置落到内核的**唯一**通道——
// `set_edit_prefs` 只记期望值，真正的 `state.set_*` 在 `render` 的统一同步点做（那里才有 `Window`）。
//
// 为什么单独一支：`body/mod.rs` 已贴门禁 ⑦ 的 1200 行线；这三个开关共用「先记期望、渲染时落值、
// 落过就不重复落」同一套口径，与着色 / 折叠 / 装饰三条主线无耦合。
//
// 不拆理由：三档是同一件事的三个位（同一个设置组 `editor.*`、同一条同步点、同一份 `EditPrefs`），
// 再拆一层只会把"哪一档落在内核哪个方法"复制三遍。

use gpui_kit::*;

use super::EditorBody;

/// 编辑行为三开关（宿主按设置推）
///
/// 默认值与两处出厂值一致：内核 `LayoutMode::code_editor` 的 `auto_close` / `smart_indent`
/// 都是 `true`（`vendor/gpui-base/src/input/base/mode.rs:92`），`soft_wrap` 也是 `true`
/// （`vendor/gpui-base/src/input/base/state.rs:1079`）；设置侧出厂值见
/// `crates/settings/src/model/editor.rs`。默认值撒谎会让"没推过设置"的正文一开场就与设置不一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditPrefs {
    /// 自动换行（设置 `editor.soft_wrap`）
    pub soft_wrap: bool,
    /// 自动闭合括号 / 引号（设置 `editor.auto_close`）
    pub auto_close: bool,
    /// 智能缩进（设置 `editor.smart_indent`）
    pub smart_indent: bool,
}

impl Default for EditPrefs {
    fn default() -> Self {
        Self {
            soft_wrap: true,
            auto_close: true,
            smart_indent: true,
        }
    }
}

impl EditorBody {
    /// 注入编辑行为三开关（宿主在面板建立时推一次、设置变更时再推）
    ///
    /// 只记期望值并请求重绘：内核的 `set_soft_wrap` / `set_auto_close` / `set_smart_indent`
    /// 都要 `&mut Window`，而设置变更的回调口没有窗口——统一挪到 `render` 的同步点，
    /// 与旧栈「render 是权威同步点」同一条纪律。值没变不打扰（不重绘、不落值）。
    pub fn set_edit_prefs(&mut self, prefs: EditPrefs, cx: &mut Context<Self>) {
        if self.edit_prefs == prefs {
            return;
        }
        self.edit_prefs = prefs;
        cx.notify();
    }

    /// 期望值（宿主推的那一份；测试与诊断读它，读不到内核也没关系——那是 `edit_prefs_wall`）
    pub fn prefs(&self) -> EditPrefs {
        self.edit_prefs
    }

    /// render 同步点：期望值与已落值不一致时才写内核
    ///
    /// 内核三个 setter 都是"写状态 + 通知"，不判重；这里先比一遍，避免每帧重复通知
    /// （通知会让内核 `cx.notify()`，那就是每帧重绘）。
    pub(super) fn flush_edit_prefs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit_prefs_wall == self.edit_prefs {
            return;
        }
        let prefs = self.edit_prefs;
        let state = self.state().clone();
        state.update(cx, |state, state_cx| {
            state.set_soft_wrap(prefs.soft_wrap, window, state_cx);
            state.set_auto_close(prefs.auto_close, window, state_cx);
            state.set_smart_indent(prefs.smart_indent, window, state_cx);
        });
        self.edit_prefs_wall = prefs;
    }
}
