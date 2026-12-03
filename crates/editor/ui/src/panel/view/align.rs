// 责任: 「按分隔符对齐」在面板层的接线——`apply_align`（唯一一条"取选区 → 交正文 → 回报原因"）、
// 「对齐」浮层的打开（失败原因一并带进去）、以及右键菜单两条动作的注册。
//
// 边界: 规则在 `editor_model::align`，文本改写与只读判据在 `body::EditorBody::align_selection`，
// 浮层内容在 `chrome::align_panel`；本文件只做转发，不改文本、不算宽度、不新增第二种浮层形态。
//
// 为什么失败不弹全局通知: 通知是宿主的全局设施（见 `panel/view/mod.rs` 的边界），
// 面板只把原因留给"对齐"那一格自己显示（与「缩进」「转到」同口径）。

use gpui_kit::*;

use super::EditorView;
use crate::chrome::status_popup::StatusPopup;
use crate::commands;

impl EditorView {
    /// 选中行按分隔符对齐（右键菜单的预设 / 自定义、状态栏浮层的「对齐」按钮共用这一条）
    ///
    /// 成功返回参与对齐的行数；`Err` 是可以直接显示给用户的一句话（只读 / 分隔符为空 /
    /// 选中的行里不够两行含这个分隔符）。**不碰浮层开合**：从浮层里点的那次由表单自己收起，
    /// 从右键点的那次由调用方决定要不要把原因摊开（见 [`Self::open_align_panel`]）。
    pub fn apply_align(
        &mut self,
        separator: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        self.apply_align_in(separator, None, window, cx)
    }

    /// 同上，但可以指定"要对齐哪一段"
    ///
    /// 状态栏浮层里点「对齐」时焦点在分隔符输入框上，内核选区已经收起，
    /// 只能把打开那一刻的区间带进来（`Some`）；右键菜单 / 动作那条路焦点还在正文，传 `None`。
    pub fn apply_align_in(
        &mut self,
        separator: &str,
        selection: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let separator = separator.trim().to_string();
        let body = self.body.clone();
        let result = {
            // 借用只在这一次 `update` 里活着：成功 / 失败之后还要用 `window` 开浮层
            let window = &mut *window;
            body.update(cx, |body, cx| match selection {
                // 浮层那条路：焦点在分隔符输入框上，内核选区已收起，用打开那一刻的区间
                Some(range) => body.align_selection_range(range, &separator, window, cx),
                // 右键菜单那条路：焦点还在正文，取内核当拍选区
                None => body.align_selection(&separator, window, cx),
            })
        };
        if result.is_ok() {
            cx.notify();
        }
        result
    }

    /// 打开「对齐」浮层（`error` = 这一次失败的原因，摊在浮层里）
    ///
    /// 右键菜单点「自定义分隔符…」时 `error` 为 `None`；点预设却对不齐时带着原因开，
    /// 用户能看见"为什么没动"并且当拍就能改分隔符重试——这是失败原因的唯一落点。
    pub(crate) fn open_align_panel(
        &mut self,
        error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_status_popup(StatusPopup::Align, true, window, cx);
        if let Some(message) = error {
            if let Some(form) = self.align_form() {
                form.update(cx, |form, cx| form.set_error(message, cx));
            }
        }
    }
}

/// 右键菜单两条动作的注册（`render` 里一行接上；两条都**没有键位**，只从菜单进来）
///
/// 入参 / 返回值就是 `render` 里那条 `div()` 链的类型（`on_action` 原地返回 `Self`），
/// 写成 `Stateful<Div>` 会在这里断链——`root` 还没有 `.id()`。
/// `Context` 取共享借用：`Context::listener` 是 `&self`（`gpui-pre/src/app/context.rs:241-251`），
/// 取 `&mut` 会和 `render` 里活着的 `cx.theme()` 借用打架。
pub(super) fn with_align_actions(root: Div, cx: &Context<EditorView>) -> Div {
    root.on_action(
        cx.listener(|this, action: &commands::AlignSelection, window, cx| {
            // 失败原因摊进「对齐」浮层（不弹全局通知）；成功时正文已经改好
            if let Err(message) = this.apply_align(&action.separator, window, cx) {
                this.open_align_panel(Some(message), window, cx);
            }
        }),
    )
    .on_action(
        cx.listener(|this, _: &commands::AlignCustom, window, cx| {
            this.open_align_panel(None, window, cx);
        }),
    )
}
