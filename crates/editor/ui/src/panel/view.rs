// 责任: 把 M4 的四个内容模型（panel 状态判据 / chrome 文案 / body 正文实体）装成**一个可渲染的面板**——
// 工具栏 + 正文 + 状态栏三段，动作只经注入的命令出口（不在此层发明动作、不碰执行与文件 IO）。
//
// 边界（M5-3a 最小闭环）：
//   - 只做"能看、能编辑、能把命令交出去"；结果区 / 对话框 / 笔记本 / 快速打开仍留后续项；
//   - `EditorPanel` 本身保持 M4-1 的性质（可 `Clone`、无窗口），渲染态一律挂在本对象上，
//     所以换执行器 / 同步标题这些判据不受渲染影响；
//   - 文本权威仍是内核 `EditorState`（`EditorBody` 持有），本层不缓存一份字符串；
//   - 颜色全部取主题（门禁 ④），控件全部用 `gpui_kit::component`（禁手搓按钮行）。

use std::rc::Rc;

use editor_model::ids::DocumentId;
use editor_model::lang::LangProfile;
use gpui_kit::base::Disableable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::toolbar::{Toolbar, ToolbarGroup};
use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::*;

use super::{dispatch, EditorPanel};
use crate::body::{BodyEvent, EditorBody};
use crate::chrome::status_bar::{self, CursorSpot, Slot, Tone};
use crate::chrome::toolbar;

/// 命令出口：工具栏每格按下后把动作标签交给宿主（M5-4 的键位层复用同一个出口）
pub type CommandSink = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;

/// 变更出口：用户改动文档后把 `DocumentId` 交给宿主（脏标唯一权威在宿主的文档存储，
/// 视图只翻自己的面板快照，不同步落盘、不进 I/O）
pub type ChangeSink = Rc<dyn Fn(&DocumentId, &mut Window, &mut App)>;

/// 文档面板的渲染态
pub struct EditorView {
    panel: EditorPanel,
    body: Entity<EditorBody>,
    focus: FocusHandle,
    sink: Option<CommandSink>,
    on_change: Option<ChangeSink>,
    /// 正文事件订阅（仅持有）
    _body_sub: Subscription,
}

impl EditorView {
    /// 建面板：正文内核按 `profile` 上色与折叠，只读位取面板快照
    pub fn new(
        panel: EditorPanel,
        profile: &'static LangProfile,
        text: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let read_only = panel.read_only();
        let body = cx.new(|cx| EditorBody::new(text, profile, read_only, window, cx));
        // 脏标回流：内核「用户改了」→ 面板快照翻脏 + 通知宿主（宿主写文档存储）
        let _body_sub = cx.subscribe_in(&body, window, |this, _body, event, window, cx| {
            if !matches!(event, BodyEvent::Changed) {
                return;
            }
            this.panel.set_dirty(true);
            if this.on_change.is_some() {
                let id = this.panel.document_id().clone();
                if let Some(sink) = this.on_change.clone() {
                    sink(&id, window, cx);
                }
            }
            cx.notify();
        });
        Self {
            panel,
            body,
            focus: cx.focus_handle(),
            sink: None,
            on_change: None,
            _body_sub,
        }
    }

    /// 注入变更出口（重复注入以后一次为准）
    pub fn with_change_sink(
        mut self,
        sink: impl Fn(&DocumentId, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(sink));
        self
    }

    /// 翻转面板脏标（落盘成功后由宿主翻回 false；`panel_mut` 后调用方负责 `notify`）
    pub fn set_dirty(&mut self, dirty: bool) {
        self.panel.set_dirty(dirty);
    }

    /// 注入命令出口（重复注入以后一次为准）
    pub fn with_command_sink(
        mut self,
        sink: impl Fn(&'static str, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.sink = Some(Rc::new(sink));
        self
    }

    pub fn panel(&self) -> &EditorPanel {
        &self.panel
    }

    /// 面板状态可改（改完由调用方 `cx.notify()`：本层不猜哪些字段需要重画）
    pub fn panel_mut(&mut self) -> &mut EditorPanel {
        &mut self.panel
    }

    pub fn body(&self) -> &Entity<EditorBody> {
        &self.body
    }

    /// 面板自己的焦点句柄（Dock 激活时先落到这里；正文内核另有句柄）
    pub fn focus(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub fn document_id(&self) -> &DocumentId {
        self.panel.document_id()
    }

    /// 当前文本（执行取代码、脏点比较的唯一读口）
    pub fn text(&self, cx: &App) -> String {
        self.body.read(cx).text(cx)
    }

    /// 程序化写入（打开文件 / 追加 SQL 落地的入口）
    pub fn set_text(&mut self, text: impl Into<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.body.update(cx, |body, cx| body.set_text(text, window, cx));
        cx.notify();
    }

    /// 把活动文档跳到第 `line` 行第 `column` 列（**0 起**）——搜索命中 / 草稿书签 / 跳行命令共用。
    ///
    /// 定位与滚动全在内核（`EditorBody::reveal`）。首帧之前内核还没有布局，滚动会落空：
    /// 那时光标先落对，同一次定位再排到"本帧渲染之后"跑一遍，把目标行真正滚进视口。
    pub fn reveal(&mut self, line: usize, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let had_layout = self.body.read(cx).has_layout(cx);
        self.body
            .update(cx, |body, body_cx| body.reveal(line, column, window, body_cx));
        cx.notify();
        if had_layout {
            return;
        }
        let body = self.body.clone();
        window.on_next_frame(move |window, cx| {
            body.update(cx, |body, body_cx| body.reveal(line, column, window, body_cx));
        });
    }

    /// 当前光标行列（**0 起**，内核换算）
    pub fn cursor_position(&self, cx: &App) -> (usize, usize) {
        let position = self.body.read(cx).cursor_position(cx);
        (position.line as usize, position.character as usize)
    }

    /// 已注入的命令出口（宿主可取出复用；未注入为 `None`）
    pub fn command_sink(&self) -> Option<CommandSink> {
        self.sink.clone()
    }

    /// 走一遍命令出口（与工具栏回调同一个函数：测试可断言"按下会发命令"）
    pub fn fire(&self, tag: &'static str, window: &mut Window, cx: &mut App) {
        if let Some(sink) = &self.sink {
            sink(tag, window, cx);
        }
    }

    /// 本帧工具栏（判据与文案全来自 `chrome::toolbar`，本层只摆位）
    pub fn toolbar(&self) -> toolbar::ToolbarModel {
        let ui = dispatch::ui_state(&self.panel);
        toolbar::build(&self.panel.spec(), &ui, false, self.panel.lsp_enabled())
    }

    /// 本帧状态栏（光标行列取内核 `cursor_position`，换算是内核的事）
    pub fn status(&self, cx: &App) -> status_bar::StatusBarModel {
        let spec = self.panel.spec();
        let selections = self.body.read(cx).cursor_offsets(cx).len();
        let (line, column) = self.cursor_position(cx);
        status_bar::build(&status_bar::Input {
            title: self.panel.title(),
            dirty: self.panel.dirty(),
            read_only: self.panel.read_only(),
            shape: spec.shape,
            exec: self.panel.session().backend(),
            lsp: self.panel.lsp_enabled().then_some("语言服务"),
            lsp_ready: self.panel.lsp_active(),
            cursor: Some(CursorSpot {
                line: (line as u32).saturating_add(1),
                column: (column as u32).saturating_add(1),
            }),
            selections,
            diagnostics: None,
        })
    }
}

/// 色调 → 主题色（不造色：`Tone` 五档一一对应主题字段）
fn tone_color(tone: Tone, theme: &Theme) -> Hsla {    let colors = &theme.colors;
    match tone {
        Tone::Normal => colors.foreground,
        Tone::Muted => colors.muted_foreground,
        Tone::Success => colors.success,
        Tone::Warning => colors.warning,
        Tone::Danger => colors.danger,
    }
}

impl Render for EditorView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.toolbar();
        let status = self.status(cx);
        let theme = cx.theme();

        let mut toolbar = Toolbar::new("editor-toolbar");
        for group in model.groups() {
            let mut row = ToolbarGroup::new(format!("editor-toolbar-{}", group.title()));
            for entry in model.by_group(group) {
                let sink = self.sink.clone();
                let action = entry.action;
                let button = Button::new(format!("editor-command-{}", entry.id.as_str()))
                    .label(entry.title)
                    .ghost()
                    .toggled(entry.toggled)
                    .disabled(!entry.enabled)
                    .on_click(move |_, window, cx| {
                        if let Some(sink) = &sink {
                            sink(action, window, cx);
                        }
                    });
                row = row.child(button);
            }
            toolbar = toolbar.child(row);
        }

        let mut bar = StatusBar::new();
        for slot in [Slot::Left, Slot::Center, Slot::Right] {
            let Some(text) = status.text_for(slot) else {
                continue;
            };
            let label = div()
                .text_color(tone_color(status.tone_for(slot), &theme))
                .child(text);
            bar = match slot {
                Slot::Left => bar.left(label),
                Slot::Center => bar.child(label),
                Slot::Right => bar.right(label),
            };
        }

        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .track_focus(&self.focus)
            .key_context("editor")
            .child(
                div()
                    .id("editor-toolbar-frame")
                    .test_support()
                    .h_flex()
                    .px_2()
                    .border_b_1()
                    .border_color(theme.colors.border)
                    .child(toolbar),
            )
            .child(div().flex_1().min_h_0().child(self.body.clone()))
            .child(
                div()
                    .id("editor-status-frame")
                    .test_support()
                    .border_t_1()
                    .border_color(theme.colors.border)
                    .child(bar),
            )
    }
}
