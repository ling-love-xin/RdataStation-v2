// 责任: 把 M4 的四个内容模型（panel 状态判据 / chrome 文案 / body 正文实体）装成**一个可渲染的面板**——
// 工具栏 + 正文 + 状态栏三段，动作只经注入的命令出口（不在此层发明动作、不碰执行与文件 IO）。
//
// 边界（M5-3a 最小闭环）：
//   - 只做"能看、能编辑、能把命令交出去"；结果区 / 对话框 / 笔记本 / 快速打开仍留后续项；
//   - `EditorPanel` 本身保持 M4-1 的性质（可 `Clone`、无窗口），渲染态一律挂在本对象上，
//     所以换执行器 / 同步标题这些判据不受渲染影响；
//   - 文本权威仍是内核 `EditorState`（`EditorBody` 持有），本层不缓存一份字符串；
//   - 颜色全部取主题（门禁 ④），控件全部用 `gpui_kit::component`（禁手搓按钮行）。
//
// 不拆理由: 四类落点（文本 / 内核 / 面板态 / 宿主）必须在同一处按 `body::edit_commands::route`
// 分派——拆成子模块就会出现两份路由表；说明弹窗、gutter 同步、工具栏与状态栏渲染又都直接改写
// 同一个 `self.body` / `self.panel`，跨模块拆就得把 `&mut self` 的两半来回传，借用的复杂度
// 比这一个 500 行的文件更高。

use std::rc::Rc;

use editor_model::ids::DocumentId;
use editor_model::lang::LangProfile;
use editor_model::readonly::ReadOnly;
use editor_model::recovery::SavedDoc;
use editor_model::toolbar::ToolbarLayout;
use gpui_kit::base::Disableable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::toolbar::{Toolbar, ToolbarGroup};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, Theme};
use gpui_kit::*;

use super::{dispatch, EditorPanel};
use crate::body::{edit_commands, EditorBody, Refusal, Route, TextAction, ViewAction, BodyEvent};
use crate::chrome::status_bar::{self, CursorSpot, Slot, Tone};
use crate::chrome::{template_picker, toolbar, toolbar_customize, toolbar_right, TemplateRow};
use crate::commands;
use crate::dialogs::bookmark_note;

/// 交给宿主的命令：标签 + 面板此刻的执行素材
///
/// 为什么素材随命令一起递，而不是让出口自己回来取：`handle` 拿的是 `&mut self` +
/// `Context<Self>`，面板正被可变借用；出口若再 `read` 同一个实体就是借用冲突
/// （真跑起来会 panic，测试里则根本拿不到视图）。素材在面板手里，取一次带走。
#[derive(Debug, Clone)]
pub struct HostCommand {
    pub tag: &'static str,
    /// 面板当前文本
    pub text: String,
    /// 内核光标偏移表（**每个 selection 一个游标**，活动在前，至少一项）
    ///
    /// 注意：这是游标位置，**不含锚点**——多光标时能区分出"几个游标"，但判不出
    /// "选中了哪一段"。选区要看 [`HostCommand::selection`]。
    pub offsets: Vec<usize>,
    /// 面板当前的选区（字节 `[start, end)`；`None` = 只有光标）
    ///
    /// 由 `EditorBody::selection_offsets` 直接取内核的 `selected_range`：`offsets` 那套
    /// 只给游标，靠它拼不出选区（M7-F-4a 实测：单光标时偏移表只有一项，`[cursor, anchor]`
    /// 的旧注释与实现不符）。执行入口的「选区优先」「执行选区」都读这一项。
    pub selection: Option<(usize, usize)>,
}

/// 命令出口：工具栏每格按下后把动作交给宿主（M5-4 的键位层复用同一个出口）
pub type CommandSink = Rc<dyn Fn(HostCommand, &mut Window, &mut App)>;

/// 一条动作的落点（[`EditorView::handle`] 的结果；测试据此断言"就地做 / 交宿主 / 未接线"）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Landing {
    /// 面板内已就地完成（文本改写 / 内核动作）
    Done,
    /// 交宿主出口
    Host,
    /// 宿主出口未注入（动作没被吞掉，调用方看得见）
    NoHost,
    /// 面板状态类里本层还没接线的那条
    Unwired,
    /// 动作标签不在命令落点表（拼写错误 / 表外新增）
    Unrouted,
    /// 动作被拦（只读 / 该语言没有行注释语法）
    Refused(Refusal),
}


/// 变更出口：用户改动文档后把 `DocumentId` 交给宿主（脏标唯一权威在宿主的文档存储，
/// 视图只翻自己的面板快照，不同步落盘、不进 I/O）
pub type ChangeSink = Rc<dyn Fn(&DocumentId, &mut Window, &mut App)>;

/// 面板对外事件：宿主**唯一**的订阅源，三个变体与旧宿主 `EditorHostEvent` 一一对应。
///
/// 为什么要事件而不是让宿主自己轮询：宿主（workbench）按门禁不许 import 编辑器 crate，
/// 拿不到 `Entity<EditorView>` 的类型，只有 app 侧的 adapter 认识它。adapter 在这里订阅、
/// 转成工作台侧的普通回调；面板只管把事实说出来，不自己弹通知、不自己开右侧面板。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorViewEvent {
    /// 面板可观察状态变了（脏标 / 只读 / 光标 / 书签 / 缩进 / 通道 / schema）。
    ///
    /// 全局状态栏的活动文档段按它刷新；面板不理解"状态栏"，只说明"我这边有变化"。
    StatusChanged,
    /// 执行失败（原因由 runtime 给出，可直接展示）。
    ///
    /// 本层不弹通知：通知是宿主的全局设施（`notification::notify_error`），面板只转发事实。
    ExecutionFailed {
        document: DocumentId,
        reason: String,
    },
    /// 首次切到**联邦**通道：宿主据此把右侧「数据对象」面板展开一次，让"有哪些源可用"当场可见。
    ///
    /// 只在**进入联邦**那一下发；重复切换不重发（"用户关掉之后不再抢回来"由宿主判定，
    /// 面板只报告"这次切的是联邦"）。
    FederatedChannelActivated,
}

/// 文档面板的渲染态
pub struct EditorView {
    panel: EditorPanel,
    body: Entity<EditorBody>,
    focus: FocusHandle,
    /// 这份文档的语言档案（状态栏语言段直接读它的展示名，
    /// 不再回注册表查一次：同一份档案在 `new` 时已经确定了）
    profile: &'static LangProfile,
    sink: Option<CommandSink>,
    on_change: Option<ChangeSink>,
    /// 宿主注入的模板表（空 = 工具栏「插入模板」置灰；本层不查存储）
    templates: Vec<TemplateRow>,
    /// 模板选择器是否展开（受控 `Popover`：菜单 / 键位那条路径也要能开它）
    template_picker_open: bool,
    /// 正文事件订阅（仅持有）
    _body_sub: Subscription,
}

/// 宿主事件的派发通道（app 侧 adapter 订阅后转成工作台侧的回调）
impl EventEmitter<EditorViewEvent> for EditorView {}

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
            // 脏标是状态栏看得见的事实：编辑内核说"用户改了"，就同时告诉宿主（宿主订阅）
            cx.emit(EditorViewEvent::StatusChanged);
            cx.notify();
        });
        let mut view = Self {
            panel,
            body,
            focus: cx.focus_handle(),
            profile,
            sink: None,
            on_change: None,
            templates: Vec::new(),
            template_picker_open: false,
            _body_sub,
        };
        // 面板可能带着既有书签进来（会话恢复 / 重新打开）：有才同步。
        // 没书签时连颜色都不取——headless 环境（没装主题全局）不该因为"没有东西要画"而崩
        if !view.panel.state().bookmarks().is_empty() {
            view.sync_bookmarks(cx);
        }
        view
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

    /// 宿主回写锁快照（项目开关 / 连接策略变化时推过来）
    ///
    /// 面板快照与**内核只读位**必须一起走：只翻快照不翻内核，正文照样能敲字，
    /// 状态栏又已经写着"只读"——那是最糟的一种不一致。变化才发事件与重绘（每帧调也不会抖动）。
    ///
    /// `user` 一维**按位合并**：它是用户自己在工具栏上切的那一下（[`Self::toggle_user_lock`]），
    /// 宿主推快照时并不认识这一维，整份覆盖会把刚点下的 roLock 悄悄抹掉。
    pub fn set_lock(&mut self, lock: ReadOnly, cx: &mut Context<Self>) {
        // 宿主快照不带 `user` 维（它不认识工具栏那个开关）：按位合并，保住用户自己的那一下
        let merged = lock.with_user(self.panel.lock().user);
        self.apply_lock(merged, cx);
    }

    /// 把一份**完整**锁快照落到面板与内核（内部唯一落点，不做 `user` 合并）
    fn apply_lock(&mut self, lock: ReadOnly, cx: &mut Context<Self>) {
        if !self.panel.set_lock(lock) {
            return;
        }
        let read_only = !lock.can_edit();
        self.body
            .update(cx, |body, cx| body.set_read_only(read_only, cx));
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }

    /// 用户只读开关（工具栏 roLock）：只翻 `user` 一维，其余锁原样保留
    ///
    /// 语义是"我现在只想看"：不改文档身份、不改项目锁；再点一下回到可编辑。
    /// 走 `apply_lock` 而不是 `set_lock`——后者的合并会把这个刚翻的值当"宿主不认识的那一维"
    /// 用旧值盖回去，点一下就成了空转。
    pub fn toggle_user_lock(&mut self, cx: &mut Context<Self>) {
        let lock = self.panel.lock();
        self.apply_lock(lock.with_user(!lock.user), cx);
    }

    /// 用户是否手动切成了只读（工具栏 roLock 的按下态）
    pub fn user_locked(&self) -> bool {
        self.panel.lock().user
    }

    /// 注入命令出口（重复注入以后一次为准）
    pub fn with_command_sink(
        mut self,
        sink: impl Fn(HostCommand, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.sink = Some(Rc::new(sink));
        self
    }

    /// 宿主注入模板表（`EditorPanel::new` 之后、首帧之前调一次；重复注入以后一次为准）
    ///
    /// 模板来自全局库（`store::persistence::sql_template_store`），由 app 侧宿主读出后交进来：
    /// 编辑器 UI crate 不依赖 store（门禁 ②），也不该自己开库连接。
    pub fn set_templates(&mut self, rows: Vec<TemplateRow>, cx: &mut Context<Self>) {
        if self.templates == rows {
            return;
        }
        self.templates = rows;
        cx.notify();
    }

    /// 宿主注入的模板表（渲染侧只读）
    pub fn templates(&self) -> &[TemplateRow] {
        &self.templates
    }

    /// 模板选择器是否展开
    pub fn template_picker_open(&self) -> bool {
        self.template_picker_open
    }

    /// 记下选择器的开关态（受控 `Popover` 的 `on_open_change` 回写到这）
    pub fn set_template_picker_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.template_picker_open == open {
            return;
        }
        self.template_picker_open = open;
        cx.notify();
    }

    /// 把一条模板正文插到光标处，并选中 `{table}` 占位符（旧库 `insert_template` 同语义）
    ///
    /// 只读拦截放在这一层：谓词置灰只是第一道（`editable` 是装配时算的），菜单 / 键位 /
    /// 并发改锁都可能让"按下时"与"装配谓词时"不是同一个状态，最终写不写以这里为准。
    pub fn insert_template(&mut self, content: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.set_template_picker_open(false, cx);
        if self.panel.read_only() {
            return;
        }
        let state = self.body.read(cx).state().clone();
        let start = state.read(cx).cursor();
        state.update(cx, |state, cx| {
            state.insert(content.to_string(), window, cx);
            // 内核 `insert` 把光标移到插入末尾；占位符按「插入起点 + 字符偏移」重算后选中，
            // 用户接着打字就顶掉 `{table}`
            if let Some((from, to)) = template_picker::placeholder_range(content) {
                state.set_selected_range(start + from..start + to, cx);
            }
        });
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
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

    /// 换一批诊断（宿主泵算好之后**唯一**落地口：波浪线与状态栏摘要同时换）
    pub fn set_diagnostics(&mut self, diags: Vec<crate::body::Diag>, cx: &mut Context<Self>) {
        self.body.update(cx, |body, body_cx| body.set_diagnostics(diags, body_cx));
        // 状态栏右段显示诊断数：状态变了要通知宿主（与 `set_channel` / `set_indent` 同一信号）
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }

    /// 当前诊断摘要（宿主与测试的读口；空 = 没有诊断）
    pub fn diagnostic_summary(&self, cx: &App) -> crate::body::DiagSummary {
        self.body.read(cx).diagnostic_summary()
    }

    /// 改缩进宽度 / 制表符（设置页与会话恢复共用的唯一入口，正文是落点）
    pub fn set_indent(&mut self, indent: editor_model::indent::IndentRules, cx: &mut Context<Self>) {
        self.body.update(cx, |body, body_cx| body.set_indent(indent, body_cx));
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }

    /// 当前缩进设置（落盘与状态栏读这一份）
    pub fn indent(&self, cx: &App) -> editor_model::indent::IndentRules {
        self.body.read(cx).indent()
    }

    /// 执行通道回写（宿主切换成功后调：切换要重装配执行目标与连接，是宿主的事）
    ///
    /// 面板只负责把当前通道说清楚——状态栏显示、会话落盘都从这一份读。
    /// 切到**联邦**时额外发 `FederatedChannelActivated`（宿主据此展开右侧数据对象）；
    /// 其余切换只发 `StatusChanged`。
    pub fn set_channel(&mut self, channel: editor_model::channel::ExecChannel, cx: &mut Context<Self>) {
        self.panel.set_channel(channel);
        if channel == editor_model::channel::ExecChannel::Federated {
            cx.emit(EditorViewEvent::FederatedChannelActivated);
        }
        cx.emit(EditorViewEvent::StatusChanged);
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

    /// 把一份会话快照落回视图（"关掉进程再打开，这份文档该以什么样子回来"的落地口）
    ///
    /// 次序照旧 `restore_session`：**先文本、再光标、最后选区**——内核
    /// `set_cursor_position` 会清掉选区，先设选区等于白设。
    ///
    /// 只应用视图**有承载位**的六项（文本 / 光标 / 选区 / 缩进 / schema / 工具栏布局）。快照里还剩
    /// 一项**故意不落**：通道（源库 / 加速 / 联邦）——切换要重装配执行目标与连接，属宿主，
    /// `restore` 静默改成 `Federated` 会让"能在源库写的语句"先被允许再被拒；宿主切换成功后由
    /// [`Self::set_channel`] 回写。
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
            self.body.update(cx, |body, body_cx| body.set_indent(indent, body_cx));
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
            self.panel.set_schema(snapshot.schema.clone());
        }
        // 工具栏布局存的是编码串（与旧库同形）：解不出来就保留现状，不把"解不开"当成"用默认序"
        if let Some(code) = snapshot.toolbar.as_deref() {
            if let Some(layout) = editor_model::toolbar::ToolbarLayout::decode(code) {
                self.panel.set_toolbar_layout(layout);
            }
        }
        // 恢复是一串静默写入（`set_value` 不发事件），宿主看到的状态栏要在这里刷新一次
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }

    /// 文档绑定 schema 回写（`None` = 用连接默认）——与通道同理，切换要重算补全目录与
    /// 未限定名解析，属宿主；面板只负责说清楚绑的是哪一个。
    pub fn set_schema(&mut self, schema: Option<String>, cx: &mut Context<Self>) {
        self.panel.set_schema(schema);
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }

    /// 当前文档绑定的 schema（`None` = 用连接默认）
    pub fn schema(&self) -> Option<&str> {
        self.panel.session().schema()
    }

    /// 回写工具栏布局（会话恢复 / 自定义面板排过顺序后由宿主或面板自身调）
    pub fn set_toolbar_layout(
        &mut self,
        layout: editor_model::toolbar::ToolbarLayout,
        cx: &mut Context<Self>,
    ) {
        self.panel.set_toolbar_layout(layout);
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }

    /// 当前工具栏布局（落盘与会话恢复读这一份）
    pub fn toolbar_layout(&self) -> &ToolbarLayout {
        self.panel.toolbar_layout()
    }

    /// 自定义面板发出的一次布局改动：改面板状态 → 通知宿主 → 出帧
    ///
    /// 回调只经这一个入口（渲染侧按行挂 [`toolbar_customize::ToolbarOp`]）：布局是视图偏好，
    /// 改完要落进 `SavedDoc.toolbar`（宿主在快照里 `toolbar_layout().encode()` 现取），所以
    /// 真变了才发 `StatusChanged`；没变化（边缘移动 / 隐藏固定项）也 `notify`，让控件回弹到实际态。
    pub fn apply_toolbar_op(
        &mut self,
        op: toolbar_customize::ToolbarOp,
        cx: &mut Context<Self>,
    ) -> bool {
        use toolbar_customize::ToolbarOp;
        let changed = match op {
            ToolbarOp::SetVisible { id, on } => self.panel.set_toolbar_visible(id, on),
            ToolbarOp::MoveItem { id, dir } => self.panel.move_toolbar_item(id, dir),
            ToolbarOp::MoveGroup { head, dir } => self.panel.move_toolbar_group(head, dir),
            ToolbarOp::ToggleCollapsed { head } => {
                self.panel.toggle_toolbar_collapsed(head);
                true
            }
            ToolbarOp::InsertSeparator => {
                self.panel.insert_toolbar_separator();
                true
            }
            ToolbarOp::MoveSeparator { slot, dir } => self.panel.move_toolbar_separator(slot, dir),
            ToolbarOp::RemoveSeparator { slot } => self.panel.remove_toolbar_separator(slot),
            ToolbarOp::Reset => {
                self.panel.reset_toolbar();
                true
            }
        };
        if changed {
            cx.emit(EditorViewEvent::StatusChanged);
        }
        cx.notify();
        changed
    }

    /// 已注入的命令出口（宿主可取出复用；未注入为 `None`）
    pub fn command_sink(&self) -> Option<CommandSink> {
        self.sink.clone()
    }

    /// 落地一条动作：按命令落点表分四类——文本改写与内核动作就地做，宿主类交出口，
    /// 面板状态类（书签切换 / 上一个 / 下一个 / 说明弹窗）就地落地，表外标签报"未路由"。
    ///
    /// 为什么不在这里把一切都交给宿主：`edit.toggle-comment` / `edit.complete` 是**面板内**
    /// 的能力（撤销栈与焦点都在内核，经宿主绕一圈要回来拿实体），落点表（
    /// `body::edit_commands::route`）已经把这层判完了，这里只执行它的结论。
    pub fn handle(
        &mut self,
        tag: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Landing {
        let Some(route) = edit_commands::route(tag) else {
            return Landing::Unrouted;
        };
        match route {
            Route::Text(TextAction::ToggleComment) => {
                let outcome = self
                    .body
                    .update(cx, |body, body_cx| body.toggle_comment(window, body_cx));
                match outcome {
                    Ok(()) => {
                        cx.notify();
                        Landing::Done
                    }
                    Err(refusal) => Landing::Refused(refusal),
                }
            }
            Route::Kernel(action) => {
                let outcome =
                    self.body
                        .update(cx, |body, body_cx| body.perform(action, window, body_cx));
                match outcome {
                    Ok(()) => Landing::Done,
                    Err(refusal) => Landing::Refused(refusal),
                }
            }
            // 面板状态类在**本层**落地：书签集合归 `PanelState`（视图态，不碰文本、不查存储），
            // 所以切换与跳转都不该绕宿主。行号口径与光标 / `reveal` 一致：**0 起**。
            Route::Panel => match tag {
                "nav.toggle-bookmark" => {
                    let (line, _) = self.cursor_position(cx);
                    self.panel.state_mut().toggle_bookmark(line);
                    self.sync_bookmarks(cx);
                    cx.emit(EditorViewEvent::StatusChanged);
                    cx.notify();
                    Landing::Done
                }
                "nav.next-bookmark" | "nav.prev-bookmark" => {
                    let (line, _) = self.cursor_position(cx);
                    let target = if tag == "nav.next-bookmark" {
                        self.panel.state().next_bookmark(line)
                    } else {
                        self.panel.state().prev_bookmark(line)
                    };
                    // 无书签 = 本次无可跳目标：不报错（命令谓词已管可点性），如实报"做完"
                    if let Some(target) = target {
                        self.reveal(target, 0, window, cx);
                    }
                    Landing::Done
                }
                // 说明弹窗：模型（`dialogs::bookmark_note`）管校验与定稿，本层管挂窗与提交
                "nav.bookmark-note" => {
                    let (line, _) = self.cursor_position(cx);
                    self.open_bookmark_note_dialog(line, window, cx);
                    Landing::Done
                }
                _ => Landing::Unwired,
            },
            // 视图就地能力在**本层**落地：模板选择器要 `&mut Window` 与弹层，
            // 宿主既拿不到锚点也不该管"哪一条模板插在哪"
            Route::View(ViewAction::InsertTemplate) => {
                self.set_template_picker_open(true, cx);
                Landing::Done
            }
            Route::Host => match self.sink.clone() {
                Some(sink) => {
                    // 【C6e】发起执行先摘掉上一份审计徽标：上一条语句的「已记入审计」不能留在
                    // 状态栏冒充这一次（失败回执同样没有徽标，等回执到达再按事实摆）
                    if tag.starts_with("run.") && self.panel.set_audit(None) {
                        cx.emit(EditorViewEvent::StatusChanged);
                    }
                    let command = HostCommand {
                        tag,
                        text: self.text(cx),
                        offsets: self.body.read(cx).cursor_offsets(cx),
                        selection: self.body.read(cx).selection_offsets(cx),
                    };
                    sink(command, window, cx);
                    Landing::Host
                }
                None => Landing::NoHost,
            },
        }
    }

    /// 回写最近一次执行的审计徽标（宿主在回执到达时调；`None` = 这次没写审计）
    ///
    /// 文案是回执信封给的**成品**（判据在引擎侧），本层只摆进状态栏；真的变了才发事件与重绘。
    pub fn set_audit(&mut self, audit: Option<String>, cx: &mut Context<Self>) {
        if !self.panel.set_audit(audit) {
            return;
        }
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }

    /// 最近一次执行的审计徽标（`None` = 没写审计）
    pub fn audit(&self) -> Option<&str> {
        self.panel.audit()
    }

    /// 落一条书签说明：对话框「保存」与测试共用**同一个**入口（行号 **0 起**）。
    ///
    /// 返回是否真的写了。无改动 / 超长（`MAX_CHARS`）/ "本来就没有说明又清空一遍"，都算没写，
    /// 面板状态一动不动——点保存不该凭空造出一个空说明。校验与定稿全在
    /// [`bookmark_note::Note`]，本层不重复判长度、不自己截断。
    ///
    /// 落状态后自己同步 gutter（与 `nav.toggle-bookmark` 分支同一条纪律：状态是权威、
    /// 记号是它的投影，投影只在落状态这一处更新，别让调用方记得再画一次）。
    pub fn apply_bookmark_note(
        &mut self,
        line: usize,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let initial = self
            .panel
            .state()
            .bookmark_note(line)
            .unwrap_or_default()
            .to_string();
        // `Note` 的行号口径是「界面上看得见的行号」（1 起，`title()` 直接印出来），这里换算一次
        let mut note = bookmark_note::Note::new(line.saturating_add(1), initial);
        note.set_draft(text);
        let Some(label) = note.apply() else {
            return false;
        };
        self.panel.state_mut().set_bookmark_note(line, Some(label));
        self.sync_bookmarks(cx);
        cx.emit(EditorViewEvent::StatusChanged);
        true
    }

    /// 报告一次执行失败（宿主订阅后弹全局错误通知；本层不弹、不吞）。
    ///
    /// 调用方：app 侧的执行泵（`editor_exec_pump` 已把失败收进 `Pumped.failures`），
    /// 它持有本实体，失败落地时喊这一声即可——面板不自己判断"什么算失败"。
    pub fn report_failure(&mut self, reason: impl Into<String>, cx: &mut Context<Self>) {
        let document = self.panel.document_id().clone();
        cx.emit(EditorViewEvent::ExecutionFailed {
            document,
            reason: reason.into(),
        });
    }

    /// 报告"首次切到联邦通道"（宿主据此展开右侧数据对象面板）。
    pub fn report_federated_channel(&mut self, cx: &mut Context<Self>) {
        cx.emit(EditorViewEvent::FederatedChannelActivated);
    }

    /// 给某行（**0 起**）弹书签说明输入框。
    ///
    /// 输入实体必须在**开窗前**建好：`window.open_dialog` 的 builder 每次重绘都会重跑，
    /// 在 builder 里 `cx.new` 会一帧造一个实体。预填 = 该行现有说明；没有说明就是空框
    /// （旧实现填「行号文本」是为了 sidecar 的 label 字段非空，新栈用 `Option` 表达同一件事）。
    fn open_bookmark_note_dialog(&self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::component::button::ButtonVariant;
        use gpui_kit::component::dialog::DialogFooter;
        use gpui_kit::component::input::{Input, InputState};
        use gpui_kit::component::{Sizable as _, WindowExt as _};

        let initial = self
            .panel
            .state()
            .bookmark_note(line)
            .unwrap_or_default()
            .to_string();
        let line_1 = line.saturating_add(1);
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial, window, cx);
            state
        });
        let entity = cx.entity();

        window.open_dialog(cx, move |dialog, _window, cx| {
            let muted = cx.theme().colors.muted_foreground;
            let body = div()
                .v_flex()
                .w_full()
                .gap_2()
                .child(div().text_xs().text_color(muted).child(format!(
                    "第 {line_1} 行 · 写一句为什么记在这里（最多 {} 字）",
                    bookmark_note::MAX_CHARS
                )))
                .child(Input::new(&input));

            let cancel = Button::new("editor-bookmark-note-cancel")
                .with_variant(ButtonVariant::Ghost)
                .small()
                .label("取消")
                .on_click(|_, window, cx| window.close_dialog(cx));
            let save = Button::new("editor-bookmark-note-save")
                .with_variant(ButtonVariant::Primary)
                .small()
                .label("保存")
                .on_click({
                    let entity = entity.clone();
                    let input = input.clone();
                    move |_, window, cx| {
                        // `read` 只要 `&App`：显式重借用，别让同一个 `cx` 被推断成不可变的
                        let text = input.read(&*cx).value().to_string();
                        window.close_dialog(cx);
                        entity.update(cx, |this, this_cx| {
                            // 无改动时 `apply` 只返回 false，不必刷新；有改动它会自己同步 gutter
                            this.apply_bookmark_note(line, &text, this_cx);
                            this_cx.notify();
                        });
                    }
                });

            dialog
                .title(format!("书签说明 · 第 {line_1} 行"))
                .child(body)
                .footer(DialogFooter::new().child(cancel).child(save))
        });
    }

    /// 把面板的书签集合画到 gutter（颜色取主题 accent Token，本层不造色）
    fn sync_bookmarks(&mut self, cx: &mut Context<Self>) {
        let lines: Vec<usize> = self.panel.state().bookmarks().iter().copied().collect();
        // 没装主题全局（headless 测试）时取不到 Token：这一帧就不画，而不是崩——
        // 书签本身在面板状态里，装到有主题的界面时下一次同步自然补上
        let Some(color) = cx.try_global::<Theme>().map(|theme| theme.colors.accent) else {
            return;
        };
        self.body
            .update(cx, |body, body_cx| body.set_bookmarks(&lines, color, body_cx));
    }

    /// 走一遍命令出口（与工具栏回调同一个函数：测试可断言"按下会发命令"）
    pub fn fire(&self, tag: &'static str, window: &mut Window, cx: &mut App) {
        if let Some(sink) = &self.sink {
            let command = HostCommand {
                tag,
                text: self.text(cx),
                offsets: self.body.read(cx).cursor_offsets(cx),
                selection: self.body.read(cx).selection_offsets(cx),
            };
            sink(command, window, cx);
        }
    }

    /// 本帧工具栏（顺序 / 可见性 / 分组来自面板的布局，文案与判据来自命令表；本层只摆位）
    ///
    /// 书签态按**光标所在行**取（与 gutter 打点同一份 `PanelState::bookmarks`）：
    /// 传死值会让「切换书签」永远是抬起态，按下与否跟光标脱钩。
    pub fn toolbar(&self, cx: &App) -> toolbar::ToolbarModel {
        let ui = dispatch::ui_state(&self.panel);
        let bookmarked = self.panel.state().has_bookmark(self.cursor_position(cx).0);
        toolbar::build(
            &self.panel.spec(),
            &ui,
            bookmarked,
            self.panel.lsp_enabled(),
            self.panel.toolbar_layout(),
            self.templates.len(),
        )
    }

    /// 自定义工具栏：`···` 按钮 + 设置面板（行投影与挂事件见 `chrome::toolbar_customize`）
    fn render_toolbar_customize(&self, cx: &mut Context<Self>) -> AnyElement {
        toolbar_customize::render(cx.entity())
    }

    /// 本帧右对齐簇（通道 / 连接 / 只读开关的文案与按下态）
    ///
    /// 三格的事实来源全是会话绑定与锁快照：本层不查连接池、不问存储。
    /// `···` 不在这里——它是视图偏好入口，渲染上固定在最右、不随簇移动。
    pub fn right_cluster(&self) -> toolbar_right::RightCluster {
        let session = self.panel.session();
        toolbar_right::build(
            session.exec(),
            // 没有执行器时不提通道（"在哪跑"要有执行器才有意义）
            session.backend().map(|_| session.channel()),
            session.schema(),
            self.user_locked(),
        )
    }

    /// 一格工具栏按钮（点击与键位层走同一条 `handle`：就地能力不被宿主挡在前面）
    ///
    /// 展开段与折叠段的组首都用它：折叠只改变"摆在哪"，不另立一条点击路径。
    fn command_button(entry: &toolbar::Entry, entity: Entity<Self>) -> Button {
        let action = entry.action;
        Button::new(format!("editor-command-{}", entry.id.as_str()))
            .label(entry.title)
            .ghost()
            .toggled(entry.toggled)
            .disabled(!entry.enabled)
            .on_click(move |_, window, cx| {
                entity.update(cx, |this, this_cx| {
                    this.handle(action, window, this_cx);
                });
            })
    }

    /// 本帧状态栏（光标行列取内核 `cursor_position`，换算是内核的事）
    pub fn status(&self, cx: &App) -> status_bar::StatusBarModel {
        let spec = self.panel.spec();
        let selections = self.body.read(cx).cursor_offsets(cx).len();
        let (line, column) = self.cursor_position(cx);
        // 诊断摘要与波浪线同一份数据（`EditorBody::set_diagnostics` 的视图副本），不另算
        let diagnostics = self.body.read(cx).diagnostic_summary();
        status_bar::build(&status_bar::Input {
            title: self.panel.title(),
            dirty: self.panel.dirty(),
            lock: self.panel.lock(),
            tier: self.panel.doc().tier(),
            shape: spec.shape,
            exec: self.panel.session().backend(),
            channel: self
                .panel
                .session()
                .backend()
                .map(|_| self.panel.session().channel()),
            // schema 是文档绑定的事实，与是否绑定执行器无关（只读文档也能显示它）
            schema: self.panel.session().schema(),
            lsp: self.panel.lsp_enabled().then_some("语言服务"),
            lsp_ready: self.panel.lsp_active(),
            audit: self.panel.audit(),
            cursor: Some(CursorSpot {
                line: (line as u32).saturating_add(1),
                column: (column as u32).saturating_add(1),
            }),
            selections,
            // 语言名取档案的展示名（`SQL` / `Python` / `纯文本` / `Markdown`）：
            // 它就是注册表里那份档案的 label，不另做一套界面别名
            language: Some(self.profile.label),
            diagnostics: Some(&diagnostics),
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.toolbar(cx);
        let cluster = self.right_cluster();
        let status = self.status(cx);
        // 自定义入口要 `&mut Context`（trigger 里挂实体），先于 `cx.theme()` 的不可变借用算好
        let customize = self.render_toolbar_customize(cx);
        // 工具栏横向滚动句柄：与旧栈同用窗口级 keyed state，重绘之间不重置偏移
        let scroll_handle: ScrollHandle = window
            .use_keyed_state("editor-toolbar-scroll", cx, |_, _| ScrollHandle::default())
            .read(cx)
            .clone();
        let theme = cx.theme();
        let entity = cx.entity();

        let mut toolbar = Toolbar::new("editor-toolbar");
        for (index, section) in model.sections().iter().enumerate() {
            // 段边界就是视觉分隔（布局的分隔符与固定分组都已折算成段）
            let mut row = ToolbarGroup::new(format!("editor-toolbar-section-{index}"));
            match &section.folded {
                Some(members) => {
                    // 折叠组 = 组首按钮 + ▾（旧库 `DropdownButton` 同形）：段只剩组首一件，
                    // 其余执行族成员在 ▾ 菜单里，点击仍回到同一个 `handle`
                    let head = Self::command_button(&section.entries[0], entity.clone());
                    let members = members.clone();
                    let menu_entity = entity.clone();
                    row = row.child(
                        DropdownButton::new(format!("editor-toolbar-folded-{index}"))
                            .small()
                            .button(head)
                            .dropdown_menu(move |menu, _window, _cx| {
                                let mut menu = menu;
                                for entry in members.iter() {
                                    let action = entry.action;
                                    let entry_entity = menu_entity.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(entry.title)
                                            .disabled(!entry.enabled)
                                            .on_click(move |_, window, cx| {
                                                entry_entity.update(cx, |this, this_cx| {
                                                    this.handle(action, window, this_cx);
                                                });
                                            }),
                                    );
                                }
                                menu
                            }),
                    );
                }
                None => {
                    for entry in &section.entries {
                        // 「插入模板」这一格是弹层入口：模板表会随宿主注入变化，按钮本身
                        // 带不了下拉（`Entry` 是单命令格），所以这一格换成选择器
                        if entry.id.as_str() == "editor.insert-template" {
                            // `child` 要 `Sizable`（用来把尺寸传给控件），弹层入口不是控件，
                            // 走 `content` 这条"非尺寸内容"通道摆同一格里
                            row = row.content(template_picker::render(self, entity.clone()));
                            continue;
                        }
                        row = row.child(Self::command_button(entry, entity.clone()));
                    }
                }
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

        // 档位提示：超大文件的内容根本没加载，空编辑器不说一句就成了"文件坏了"。
        // 用组件库的 `Alert` banner（描边 / 图标 / 配色都是它的现成能力），只在
        // `needs_notice()`（Huge）出现；大文件的降级只放状态栏，不占顶部空间。
        let tier = self.panel.doc().tier();
        let tier_banner = tier.notice().filter(|_| tier.needs_notice()).map(|text| {
            Alert::warning("editor-file-tier-notice", text.to_string())
                .banner()
                .into_any_element()
        });

        let root = div()
            .v_flex()
            .size_full()
            .min_h_0()
            .track_focus(&self.focus)
            .key_context("editor");

        // 键位层：动作类型（`crate::commands`）只把"按下"翻译成命令标签，行为仍只有
        // `handle` 一条路（工具栏点击与键位共用同一个入口，不在此处复制任何分支）。
        //
        // 为什么逐条手写而不循环：`on_action` 要具体动作类型，清单循环做不到；
        // 与 `commands::ALL` 的闭合由 `tests/panel_view.rs` 断言管住。
        let root = root.on_action(cx.listener(|this, _: &commands::SaveDocument, window, cx| {
            this.handle(commands::SaveDocument::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::SaveDocumentAs, window, cx| {
            this.handle(commands::SaveDocumentAs::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::OpenDocument, window, cx| {
            this.handle(commands::OpenDocument::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::CloseDocument, window, cx| {
            this.handle(commands::CloseDocument::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::ToggleComment, window, cx| {
            this.handle(commands::ToggleComment::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::FormatDocument, window, cx| {
            this.handle(commands::FormatDocument::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::ExecuteSql, window, cx| {
            this.handle(commands::ExecuteSql::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::ExecuteAll, window, cx| {
            this.handle(commands::ExecuteAll::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::RunScript, window, cx| {
            this.handle(commands::RunScript::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::TriggerCompletion, window, cx| {
            this.handle(commands::TriggerCompletion::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::SignatureHelp, window, cx| {
            this.handle(commands::SignatureHelp::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::FunctionManual, window, cx| {
            this.handle(commands::FunctionManual::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::ToggleBookmark, window, cx| {
            this.handle(commands::ToggleBookmark::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::NextBookmark, window, cx| {
            this.handle(commands::NextBookmark::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::PrevBookmark, window, cx| {
            this.handle(commands::PrevBookmark::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::BookmarkNote, window, cx| {
            this.handle(commands::BookmarkNote::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::ToggleLsp, window, cx| {
            this.handle(commands::ToggleLsp::TAG, window, cx);
        }));

        // 工具栏：左边是可横向滚动的按钮区（溢出时两端浮出箭头），右边是固定右对齐簇，
        // 最右是 `···` 定制入口。滚区独占弹性宽度：窄窗口先挤按钮区，不动右簇。
        let offset_x = scroll_handle.offset().x;
        let max_off = scroll_handle.max_offset().x;
        // 内容宽于视口时 `max_offset` 为负（与 offset 同向，与旧栈同一判据）
        let has_overflow = max_off < Pixels::from(0.);
        let show_left = has_overflow && offset_x < Pixels::from(0.);
        let show_right = has_overflow && offset_x > max_off;
        // 单步约五个小图标按钮宽（工具栏 small 档按钮 ≈32px）
        let arrow_step = Pixels::from(160.);
        let mut viewport_box = div()
            .id("editor-toolbar-viewport-box")
            .relative()
            .h_full()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .id("editor-toolbar-viewport")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    // 原生横向滚动而不是 kit `Scrollable`：后者把内层元素 id 换成 `(id,"content")`，
                    // `editor-toolbar-customize` 等会脱离测试观测（旧栈实测结论，行为与 TabBar 同构）
                    .overflow_x_scroll()
                    .track_scroll(&scroll_handle)
                    .child(toolbar),
            );
        if show_left {
            let handle = scroll_handle.clone();
            viewport_box = viewport_box.child(
                div()
                    .absolute()
                    .left(Pixels::from(0.))
                    .top(Pixels::from(2.))
                    .bottom(Pixels::from(2.))
                    .v_flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Button::new("editor-toolbar-scroll-left")
                            .ghost()
                            .small()
                            .icon(IconName::ChevronLeft)
                            .tooltip("向左滚动工具栏")
                            .bg(theme.colors.background.opacity(0.9))
                            .on_click(move |_, _, _| {
                                // 回看左侧：offset 趋近 0，最左即 0
                                let cur = handle.offset().x;
                                let next = (cur + arrow_step).min(Pixels::from(0.));
                                handle.set_offset(point(next, Pixels::from(0.)));
                            }),
                    ),
            );
        }
        if show_right {
            let handle = scroll_handle.clone();
            viewport_box = viewport_box.child(
                div()
                    .absolute()
                    .right(Pixels::from(0.))
                    .top(Pixels::from(2.))
                    .bottom(Pixels::from(2.))
                    .v_flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Button::new("editor-toolbar-scroll-right")
                            .ghost()
                            .small()
                            .icon(IconName::ChevronRight)
                            .tooltip("向右滚动工具栏")
                            .bg(theme.colors.background.opacity(0.9))
                            .on_click(move |_, _, _| {
                                // 看右侧：offset 减小（更负），最右 clamp 到 max_offset
                                let cur = handle.offset().x;
                                let next = (cur - arrow_step).max(max_off);
                                handle.set_offset(point(next, Pixels::from(0.)));
                            }),
                    ),
            );
        }

        // 右对齐簇：通道 / 连接 / 只读开关。前两格只显示（切换要重装配执行目标，属会话层），
        // 置灰态配合 tooltip 说明"这是当前事实而不是可点入口"——不摆点了没反应的按钮。
        let mut right = div()
            .id("editor-toolbar-right")
            .test_support()
            .h_flex()
            .flex_shrink_0()
            .items_center()
            .gap_1();
        if let Some(slot) = cluster.channel() {
            right = right.child(
                Button::new("editor-toolbar-channel")
                    .ghost()
                    .small()
                    .label(slot.text().to_string())
                    .tooltip(slot.tooltip().to_string())
                    .debug_selector(|| "editor-toolbar-channel".to_string())
                    .disabled(true),
            );
        }
        if let Some(slot) = cluster.connection() {
            right = right.child(
                Button::new("editor-toolbar-connection")
                    .ghost()
                    .small()
                    .label(slot.text().to_string())
                    .tooltip(slot.tooltip().to_string())
                    .debug_selector(|| "editor-toolbar-connection".to_string())
                    .disabled(true),
            );
        }
        let lock_entity = entity.clone();
        let lock_tooltip = cluster.lock_tooltip();
        right = right.child(
            Button::new("editor-ro-lock")
                .ghost()
                .small()
                .icon(IconName::Lock)
                .toggled(cluster.user_lock())
                .tooltip(lock_tooltip)
                .debug_selector(|| "editor-ro-lock".to_string())
                .on_click(move |_, _window, cx| {
                    lock_entity.update(cx, |this, cx| this.toggle_user_lock(cx));
                }),
        );

        root.child(
                div()
                    .id("editor-toolbar-frame")
                    .test_support()
                    .h_flex()
                    .px_2()
                    .border_b_1()
                    .border_color(theme.colors.border)
                    .child(viewport_box)
                    .child(right)
                    .child(customize),
            )
            .children(tier_banner)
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