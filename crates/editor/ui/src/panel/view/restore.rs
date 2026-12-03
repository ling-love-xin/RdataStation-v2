// 责任: 会话快照回填——关掉进程再打开，这份文档该以什么样子回来（文本 / 光标 / 选区 /
// 缩进 / schema / 工具栏布局六项），落地口只有这一个。
//
// 边界: 只写**视图有承载位**的项；通道（源库 / 加速 / 联邦）故意不落，属宿主重装配。
// 不碰文档存储（正文落库在 `< Self::set_text` 的 change sink 之后由宿主做）。
//
// 为什么单独拆出来: `view/mod.rs` 已到 1200 行硬拦，这一块是自成一事的"恢复"职责，
// 与视图的日常读写口无关，拆出来不影响任何调用方（API 名字与参数都没变）。

use editor_model::recovery::SavedDoc;
use gpui_kit::*;

use super::{EditorView, EditorViewEvent};

impl EditorView {
    /// 把一份会话快照落回视图（"关掉进程再打开，这份文档该以什么样子回来"的落地口）
    ///
    /// 次序照旧 `restore_session`：**先文本、再光标、最后选区**——内核
    /// `set_cursor_position` 会清掉选区，先设选区等于白设。
    ///
    /// 只应用视图**有承载位**的六项（文本 / 光标 / 选区 / 缩进 / schema / 工具栏布局）。快照里还剩
    /// 一项**故意不落**：通道（源库 / 加速 / 联邦）——切换要重装配执行目标与连接，属宿主，
    /// `restore` 静默改成 `Federated` 会让"能在源库写的语句"先被允许再被拒；宿主切换成功后由
    /// [`EditorView::set_channel`] 回写。
    ///
    /// 工具栏布局落的是**视图偏好**（谁改都不影响语句在哪跑），因此可以按快照直接落；
    /// 渲染消费点已接（`chrome/toolbar.rs::build` 读它出段），落下来画面就跟着变。
    ///
    /// 偏移一律经 [`SavedDoc::fitted`] 钩到**本次写入的文本**长度上：会话内容可能被外部改短，
    /// 不钳会让内核收到越界位置。
    pub fn restore(
        &mut self,
        snapshot: &SavedDoc,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_text(snapshot.content.clone(), window, cx);
        // 缩进两项都是 `Option`：`None` = 旧会话没存过这一列，此时保留正文现状、不覆盖内核默认
        // （"没存过"与"存的就是默认值"必须区分，否则默认值会被反复当成落库理由）
        if snapshot.tab_size.is_some() || snapshot.hard_tabs.is_some() {
            let current = self.body.read(cx).indent();
            let indent = editor_model::indent::IndentRules::new(
                snapshot.tab_size.unwrap_or_else(|| current.tab_size()),
                snapshot.hard_tabs.unwrap_or_else(|| current.hard_tabs()),
            );
            self.body
                .update(cx, |body, body_cx| body.set_indent(indent, body_cx));
        }
        let text = snapshot.content.as_str();
        let fitted = snapshot.fitted(text.len());

        let caret = editor_model::text::LineIndex::new(text).offset_to_line_col(text, fitted.cursor);
        self.reveal(caret.line as usize, caret.col as usize, window, cx);

        if let Some((start, end)) = fitted.selection {
            self.body
                .update(cx, |body, body_cx| body.select_range(start, end, body_cx));
        }
        // schema 同样是 `Option`：`None` = 旧会话没存过（用连接默认），保留面板现状
        if snapshot.schema.is_some() {
            self.panel_mut().set_schema(snapshot.schema.clone());
        }
        // 工具栏布局存的是编码串（与旧库同形）：解不出来就保留现状，不把"解不开"当成"用默认序"
        if let Some(code) = snapshot.toolbar.as_deref() {
            if let Some(layout) = editor_model::toolbar::ToolbarLayout::decode(code) {
                self.panel_mut().set_toolbar_layout(layout);
            }
        }
        // 恢复是一串静默写入（`set_value` 不发事件），宿主看到的状态栏要在这里刷新一次
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }
}
