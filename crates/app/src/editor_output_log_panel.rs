//! 责任: 刀 4b 内层 Dock「日志」辅助页适配器——把文档级 [`OutputLog`] 只读投影成可关闭的
//!       Dock 页签；不持有日志真相（在 [`EditorResultStore`]），也不做是否抢切页的决策
//!       （Host 按 [`crate::editor_workspace::FailureRoute`] 执行）。
//!
//! 边界:
//! - 与 [`crate::editor_result_page::ResultPagePanel`] 同构：只做 dock 契约（名称 / 页签 /
//!   关闭 / 焦点 / 渲染 / 切页与移除信号转发），日志内核与未读序号归 store / Host；
//! - 关闭页签只释放本实体与订阅，文档级 `OutputLog` 内核保留，工具条再开时分配新 `SlotId`
//!   重挂同一内核（见 [`crate::editor_workspace::WorkspaceSlots::ensure_aux`]）；
//! - 渲染纯读 `Rc<RefCell<EditorResultStore>>`；「清空」是按钮事件，改 store 后 `cx.notify()`。

use std::cell::RefCell;
use std::rc::Rc;

use editor_model::ids::DocumentId;
use gpui_kit::base::Disableable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dock::{BasePanel, Panel as DockPanel, PanelEvent};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::editor_result_store::EditorResultStore;
use crate::editor_result_view::EditorResultHost;
use crate::editor_workspace::{OutputLevel, SlotId};

/// 日志页签未读红点与每行级别圆点的直径（物理像素，高密度 chrome，不随字号缩放）。
const LOG_DOT_SIZE: Pixels = px(6.);
/// 行级别圆点相对首行文字顶部的对齐偏移（与正文行高居中对齐的视觉修正）。
const LOG_DOT_TOP_OFFSET: Pixels = px(3.);

/// 未读错误判定（纯函数）：最新错误序号大于已读序号才算未读；从未读过时只要存在错误即未读。
///
/// 日志清空后序号继续递增（见 `OutputLog::clear`），因此 `read_seq` 可能大于当前最新序号，
/// 此时按「无未读」处理，不会因序号回绕误亮。
pub(crate) fn is_unread_error(last_error_seq: Option<u64>, read_seq: Option<u64>) -> bool {
    match (last_error_seq, read_seq) {
        (Some(last), Some(read)) => last > read,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// 内层 Dock 中的「日志」页：投影当前文档的累积执行日志。
pub struct OutputLogPanel {
    /// 文档级结果 / 日志存储（与 Host 共享同一 `Rc`，面板不拥有真相）。
    store: Rc<RefCell<EditorResultStore>>,
    /// 本页投影的文档（一个 Host 只服务一个活动文档，字段保留以便多文档与测试）。
    document: DocumentId,
    /// 工作区槽位身份（切页 / 移除时让 Host 对齐 `WorkspaceSlots` 与 Dock 映射）。
    slot: SlotId,
    /// 所属结果区宿主（切页回调转发用）；弱引用避免页面反向延长宿主生命周期。
    host: WeakEntity<EditorResultHost>,
    /// Dock 摘除信号队列（与 Host 共享，避免在面板更新栈内重入 Host）。
    removed_slots: Rc<RefCell<Vec<SlotId>>>,
    /// 已读错误序号：切到本页 / 打开本页时推进到最新错误；`None` 表示从未打开过。
    read_error_seq: Option<u64>,
    /// 只读面板的焦点句柄（Dock 焦点契约需要；日志正文不承载键盘编辑）。
    focus_handle: FocusHandle,
}

impl OutputLogPanel {
    pub(crate) fn new(
        store: Rc<RefCell<EditorResultStore>>,
        document: DocumentId,
        slot: SlotId,
        host: WeakEntity<EditorResultHost>,
        removed_slots: Rc<RefCell<Vec<SlotId>>>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            store,
            document,
            slot,
            host,
            removed_slots,
            read_error_seq: None,
            focus_handle: cx.focus_handle(),
        }
    }

    /// 当前是否有未读错误（Host 工具条「日志」按钮据此亮红点；打开页时调 [`Self::mark_read`] 清除）。
    pub(crate) fn has_unread_error(&self) -> bool {
        let last = self
            .store
            .borrow()
            .output_log(&self.document)
            .and_then(|log| log.last_error_seq());
        is_unread_error(last, self.read_error_seq)
    }

    /// 把已读位置推进到当前最新错误（打开 / 切到日志页时调用）。
    pub(crate) fn mark_read(&mut self) {
        self.read_error_seq = self
            .store
            .borrow()
            .output_log(&self.document)
            .and_then(|log| log.last_error_seq());
    }

    /// 清空当前文档日志（仅内存态，不影响结果集与历史持久化）。
    fn clear_log(&mut self, cx: &mut Context<Self>) {
        if let Some(log) = self
            .store
            .borrow_mut()
            .output_log_mut(&self.document)
        {
            log.clear();
        }
        // 清空后没有错误；已读位置复位，后续新错误按新序号重新提示。
        self.read_error_seq = None;
        cx.notify();
    }
}

impl BasePanel for OutputLogPanel {
    fn panel_name(&self) -> &'static str {
        // 内层 Dock 不持久化，该名只作 registry / 调试稳定标识。
        "editor-output-log"
    }

    fn closable(&self, _cx: &App) -> bool {
        true
    }

    /// 成为前台标签时：推进已读并转发 Host 做槽位 / 投影对齐。只处理 `active == true`。
    ///
    /// 重入约束同 `ResultPagePanel`：当前持本面板更新上下文，只能 `update` 另一个实体 Host，
    /// Host 内部不得再 `update` 本面板。
    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !active {
            return;
        }
        self.mark_read();
        let slot = self.slot;
        if let Some(host) = self.host.upgrade() {
            host.update(cx, |host, host_cx| {
                host.on_dock_page_activated(slot, window, host_cx);
            });
        }
    }

    /// Dock 彻底摘除本页（✕ / 关闭其他 / 关闭全部）后只写共享队列；Host 下一帧统一回收。
    fn on_removed(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        let mut queue = self.removed_slots.borrow_mut();
        if !queue.contains(&self.slot) {
            queue.push(self.slot);
        }
    }
}

impl DockPanel for OutputLogPanel {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(SharedString::from("日志"))
    }

    /// 日志正文自带内边距与清空工具行，不要 Dock 再补顶部 8px，避免页签行与内容间出现缝隙。
    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }

    /// 已在日志页：页签行右端的日志入口置灰（可点的入口由活动结果页面板提供）。
    fn toolbar_buttons(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Vec<Button>> {
        Some(vec![
            Button::new("editor-aux-open-log")
                .label("日志")
                .tooltip("当前已在日志页")
                .disabled(true),
        ])
    }

    /// 日志页签左端的未读错误红点（切走后又有新失败时，由 Host 通知重绘）。
    fn tab_prefix(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.has_unread_error() {
            return None;
        }
        Some(
            div()
                .flex_none()
                .size(LOG_DOT_SIZE)
                .rounded_full()
                .bg(cx.theme().colors.danger)
                .into_any_element(),
        )
    }
}

impl EventEmitter<PanelEvent> for OutputLogPanel {}

impl Focusable for OutputLogPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for OutputLogPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let colors = theme.colors;
        let mono = theme.mono_font_family.clone();
        let mono_size = theme.mono_font_size;

        // 只读投影：在 Ref 借用作用域内把条目拷贝成 owned 元组，避免借用跨元素构造。
        let entries: Vec<(OutputLevel, String)> = {
            let store = self.store.borrow();
            match store.output_log(&self.document) {
                Some(log) => log
                    .iter()
                    .map(|entry| (entry.level, entry.text.clone()))
                    .collect(),
                None => Vec::new(),
            }
        };

        let this = cx.entity();
        let clear_button = Button::new("output-log-clear")
            .secondary()
            .label("清空")
            .on_click(move |_, _window, cx| {
                let _ = this.update(cx, |panel, cx| panel.clear_log(cx));
            });

        let body = if entries.is_empty() {
            div()
                .size_full()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .px_3()
                .child(
                    div()
                        .text_xs()
                        .text_color(colors.muted_foreground)
                        .child("暂无日志——执行语句后，回执与错误会累积在这里"),
                )
                .into_any_element()
        } else {
            let rows = entries.into_iter().map(|(level, text)| {
                // 语义色只给级别圆点；正文统一 foreground，满足主题对比度口径（见 rds-theme）。
                let dot = match level {
                    OutputLevel::Error => colors.danger,
                    OutputLevel::Success => colors.success,
                    OutputLevel::Warn => colors.warning,
                    OutputLevel::Info => colors.info,
                };
                div()
                    .h_flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .mt(LOG_DOT_TOP_OFFSET)
                            .size(LOG_DOT_SIZE)
                            .rounded_full()
                            .bg(dot),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(colors.foreground)
                            .child(text),
                    )
            });
            div()
                .v_flex()
                .gap_1()
                .p_2()
                .children(rows)
                .into_any_element()
        };

        div()
            .size_full()
            .min_h_0()
            .v_flex()
            .debug_selector(|| "editor-output-log-panel".to_string())
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_end()
                    .flex_none()
                    .px_2()
                    .pt_1()
                    .pb_1()
                    .border_b_1()
                    .border_color(colors.border_variant)
                    .child(clear_button),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .font_family(mono)
                    .text_size(mono_size)
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    // 禁 `use super::*`：super 经 `gpui_kit::*` 带入的 test 宏会让 `#[test]` 递归展开超限。
    use super::is_unread_error;

    #[test]
    fn unread_requires_newer_error_than_read_position() {
        assert!(!is_unread_error(None, None), "从无错误");
        assert!(!is_unread_error(None, Some(3)), "清空后无错误");
        assert!(is_unread_error(Some(1), None), "从未读过且有错误");
        assert!(is_unread_error(Some(3), Some(1)), "新错误序号大于已读");
        assert!(!is_unread_error(Some(3), Some(3)), "已读到最新");
        assert!(!is_unread_error(Some(2), Some(5)), "清空后序号回绕不亮");
    }
}
