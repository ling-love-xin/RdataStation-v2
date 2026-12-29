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

use editor_model::command::SpecView;
use editor_model::ids::{DocumentId, LangId};
use editor_model::lang::LangProfile;
use editor_model::lang::registry::LangRegistry;
use editor_model::readonly::ReadOnly;
use editor_model::spec::mode::Mode;
use gpui_kit::base::Disableable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::EditorState;
use gpui_kit::*;

use crate::body::{BodyEvent, EditorBody, Refusal, Route, TextAction, ViewAction, edit_commands};
use crate::chrome::{DialectChoice, TemplateRow, template_picker, toolbar, toolbar_customize};
use crate::commands;
use crate::panel::{EditorPanel, dispatch};

/// 状态栏这一屏的 View 侧装配（`status()` / 三段摆放）——拆出去只为过规模上限
mod status;

/// 书签说明与 gutter 投影——同理由拆出（刀 4 加模式外壳后主文件触到 1200 行硬拦）
mod bookmarks;

/// 函数手册确认后的片段插入（`名字()` + 光标停在括号间）——同理由拆出
mod snippet;

/// 工具栏整条装配（前置固定区 / 可滚段区 / 右簇 / 定制入口）——同理由拆出（刀 4 修正再加
/// 三颗固定前置后主文件再次触到 1200 行硬拦）
mod toolbar_chrome;

/// 方言这一轴（注入表 / 换方言 / 请求预览 / 收起 / 转译确认）——刀 6/6b 长出五步后主文件到
/// 1197 行，同理由拆出
mod dialect;

/// 状态栏三张详情浮层（文件信息 / 转到行列 / 选区详情）的内容与开合——刀 10 的数据面接上交互后拆出
mod status_panels;

/// 缩进的两条"转换"动作（从内容检测 / 换成空格 / 换成制表符）——刀 13 接 VSCode 口径后拆出
mod indent;

/// 不可见字符的两个开关与读口（空白字符 → 内核原生渲染；隐藏字符 → 正文标注集合）
mod invisibles;

/// 按分隔符对齐（一条转发口 + 两条右键菜单动作的注册）——刀 16 加出来后拆出，主文件正在硬线上
mod align;

/// 宿主推来的投影参数（编辑行为三开关 + 折叠开关）转发口——主文件 1199 行，加不进第二份
mod host_prefs;

/// 分析模式的分格（`# %%` 切分缓存 / 光标在第几格 / 跳格）——刀 17 加出来后拆出，
/// 主文件正在 1200 行硬线上
mod cells;

/// 一批「全部运行」的进度（宿主每拍推一次；`Cells` 私有，类型要给出 crate 外）
pub use cells::CellsRun;

/// 会话快照回填（文本 / 光标 / 选区 / 缩进 / schema / 工具栏布局六项）——刀 17 之后
/// 主文件越过 1200 行硬拦，整块迁出；API 名字与参数一律不变
mod restore;

/// 文件属性（换行 / 编码 / 磁盘格式 / 磁盘大小）的请求与回写——C 组补完状态栏数据面后
/// 主文件再次触到 1200 行硬拦，同一条责任线整块迁出
mod doc_format;

/// 工具栏「换连接」出口（`session.bind`）——主文件贴 1200 行硬线后整块迁出
mod executor;

/// 工具栏布局四条口（读 / 回写 / 灌默认 / 面板一次点击落地）——刀 3 加「设为默认」后
/// 主文件重新越过 1200 行硬拦，同一条责任线整块迁出；API 与签名一字未变
///
/// 模块名带 `_layout`：`chrome::toolbar` 已被本文件的渲染路径引入（`toolbar::ToolbarModel`
/// 那份），同叫 `toolbar` 会让 `use crate::chrome::{toolbar, ..}` 与新模块撞名。
mod toolbar_layout;

/// 命令附带的参数：多数命令只靠 `tag` 就够，少数需要"这次针对谁"
///
/// 为什么不塞进 `tag`：`tag` 是 `&'static str`（工具栏格与键位表共用同一份字面串），
/// 拼接动态值会让"哪些命令存在"变成运行期字符串，测试与谓词表都失去可枚举性。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostCommandArgs {
    /// 状态栏点了另一个方言（刀 6b）：宿主据此开预览窗，确认后才换方言
    ///
    /// `from` 是点击前的方言（`None` = 尚未定过，由宿主按便携层 / 连接方言补）；
    /// `to` 是用户点的那一项。两个值都带出来，宿主不必回读视图（那里正在可变借用）。
    TranslateTo { from: Option<String>, to: String },
    /// 状态栏行尾段选了另一项：宿主据此改 `Doc.newline`（磁盘格式是宿主的存储）
    Newline(editor_model::doc::Newline),
    /// 状态栏编码段选了一项：`doc.reopen-encoding` 按它重读磁盘，`doc.save-encoding` 按它写盘
    ///
    /// 两个 tag 共用这一个参数：语义由 tag 决定，编码只是"这次用哪一档"（`Encoding::ALL` 唯一来源）。
    Encoding(editor_model::doc::Encoding),
    /// 工具栏通道下拉点了一项（`sql.channel`）：宿主据此改执行器的通道开关并回写会话快照
    ///
    /// 只带目标档，不带"从哪来"：执行器当前档在宿主手里（`ChannelSwitch`），ui 的
    /// `SessionView.channel` 只是回写过的快照，拿它做前置条件会读到过期值。
    Channel(editor_model::channel::ExecChannel),
    /// 工具栏连接下拉点了一条（`session.bind`）：宿主把这份文档改绑到该连接
    ///
    /// 只带连接 id：绑定是宿主的事实（执行目标 / 便携层 `DocMeta.binding` / 补全目录 /
    /// 事务态都要跟着换），ui 改自己的 `SessionView` 只会让工具栏显示新连接、执行器还在旧库上跑。
    Connection(String),
    /// 工具栏 schema 格选了一项（`session.schema`）：宿主按方言下发会话切换并回写绑定
    ///
    /// `None` = 「用连接默认」（回到连接自己的 `search_path` / 当前库）；`Some` = 选中的 schema 名。
    /// 真正能不能切、切完会话有没有变，是宿主的事实（要连库下发 `SET search_path` / `USE`），
    /// ui 直接改 `SessionView.schema` 只会让工具栏显示新 schema、会话还在旧 schema 上解析。
    Schema(Option<String>),
}

/// 交给宿主的命令：标签 + 面板此刻的执行素材
///
/// 为什么素材随命令一起递，而不是让出口自己回来取：`handle` 拿的是 `&mut self` +
/// `Context<Self>`，面板正被可变借用；出口若再 `read` 同一个实体就是借用冲突
/// （真跑起来会 panic，测试里则根本拿不到视图）。素材在面板手里，取一次带走。
#[derive(Debug, Clone)]
pub struct HostCommand {
    pub tag: &'static str,
    /// 少数命令需要的定向参数（目前只有 `sql.translate.to` 带方言）
    pub args: Option<HostCommandArgs>,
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

/// Dock 标签 ✕ 关闭回调：由宿主（app）按文档 key 注入，点击时转发工作台关闭闸门
/// （执行中 / 事务 / 脏文档三态）。`None` = 未装配（测试 / 裸面板），Dock 走 vendor 默认关闭。
///
/// 类型定义在底层 `editor-ui`：本 crate 不依赖 workbench，只约定回调形状，具体闸门由宿主接。
pub type CloseRequestSink = Rc<dyn Fn(&mut Window, &mut App)>;

/// 面板对外事件：宿主**唯一**的订阅源。前三者与旧宿主 `EditorHostEvent` 一一对应；
/// `LanguageChanged` 是刀 3 新增的落盘信号（旧栈把语言当视图态，没有对应事件）。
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
    /// 用户换了文档的解读语言（刀 3）。
    ///
    /// 语言是宿主要落盘的事实（便携层 `DocMeta.language`）：事件把语言一并带出，
    /// 宿主不必回来再问一次；落盘失败不影响本会话已经切好的渲染（语言只决定"怎么读"）。
    LanguageChanged { document: DocumentId, lang: LangId },
    /// 用户换了运行期模式（刀 4：通用 / SQL / 分析）。
    ///
    /// 模式只说明"外壳该长什么样"；**执行绑定怎么动**是宿主的事：切到 SQL 要按便携层
    /// `DocMeta.binding` 指纹重连，切到通用 / 分析要解绑（共识 §5「模式 → 绑定」）。
    /// 所以事件只带模式，不带连接 id——宿主自己去连接池匹配，面板不查池。
    ///
    /// 按 A 口径（共识 §7 待定项默认）模式**不落盘**：本会话切过的形态，重开按扩展名回原样。
    ModeChanged { document: DocumentId, mode: Mode },
    /// 用户换了文档方言（A2：语言 `sql` 下的写法，如 `postgres` → `athena`）。
    ///
    /// 方言是宿主要落盘的事实（便携层 `DocMeta.dialect`）；本会话的解析口径与状态栏
    /// 文案同步完成，落盘失败不回滚（只影响下次打开）。事件带 slug，宿主不必回来再问。
    DialectChanged {
        document: DocumentId,
        dialect: String,
    },
    /// 书签集合变了（打 / 摘 / 写说明 / 编辑后行号漂移）：宿主据此写便携层 `DocMeta.bookmarks`。
    ///
    /// 事件带**整份快照**（1 基行号 + 说明 + 行锚）而不是增量：书签是个小集合，整份替换不需要
    /// 宿主做合并；行锚由本层按当前文本现算，宿主不必懂"锚是什么"。
    BookmarksChanged {
        document: DocumentId,
        bookmarks: Vec<editor_model::meta::types::Bookmark>,
    },
    /// 用户点了工具栏自定义面板的「设为默认」（刀 3）：把这份布局存成全局默认。
    ///
    /// 默认值是**跨文档的**事实（新开文档按它出生、「重置」回到它），只有宿主知道存到哪
    /// （设置库）；所以面板只把编码串抛出去，写不写得进设置库由宿主负责、写失败用通知说明。
    /// 事件不带 `document`：存的是全局默认，不是这一份文档的偏好。
    ToolbarDefaultRequested { code: String },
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
    /// 文档方言（A2：宿主注入；`None` = 非 SQL 文档或尚未确定，此时状态栏不摆方言段）
    dialect: Option<DialectChoice>,
    /// 选择器可列的全部方言（宿主把 `SqlDialect::ALL` + `community()` 折好注入：
    /// 前 18 项可点、后 12 项置灰；本层不生成、不排序）
    dialects: Vec<DialectChoice>,
    /// 状态栏当前打开的详情浮层（三格互斥；`None` = 都关）。
    ///
    /// 这是三张面板开合状态的**唯一权威**：组件侧的 `open` 由它算出来，
    /// 回调只回写这一格（`panel/view/status_panels.rs::set_status_popup`）。
    status_popup: Option<crate::chrome::status_popup::StatusPopup>,
    /// 三个输入型浮层的内容实体（转到行列 / 不可见字符 / 缩进；每次打开重建，不残留上次输入）
    forms: status_panels::PopupForms,
    /// 分析模式的 `# %%` 分格缓存（非 `Cells` 形态时恒为空；判据与刷新点见 `view/cells.rs`）
    cells: cells::Cells,
    /// 书签 gutter 的两档开关（宿主按设置注入；判据与默认值见 `view/bookmarks.rs`）
    bookmark_options: bookmarks::BookmarkOptions,
    /// 正文事件订阅（仅持有）
    _body_sub: Subscription,
    /// 是否有在途 SQL（宿主按网关 inflight 推送）：只驱动状态栏下沿的不确定进度条，
    /// 不在这里做防重入 / 取消（语义在网关命令出口）。
    executing: bool,
    /// Dock 标签 ✕ 关闭回调（宿主注入，转发执行中 / 脏态关闭闸门）；`None` 时走 vendor 默认关闭。
    close_request: Option<CloseRequestSink>,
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
        let text: String = text.into();
        // 分格只对 `Cells` 形态有意义：打开那一刻就用同一份文本扫一次
        // （正文之后是用户编辑，走 `BodyEvent::Changed` 的延迟重扫）
        let mut cells = cells::Cells::default();
        if panel.spec().shape == editor_model::spec::Shape::Cells {
            cells.refresh(&text);
        }
        let body =
            cx.new(|cx| EditorBody::new(text, profile, panel.title(), read_only, window, cx));
        // 脏标回流：内核「用户改了」→ 面板快照翻脏 + 通知宿主（宿主写文档存储）
        let _body_sub = cx.subscribe_in(&body, window, |this, _body, event, window, cx| {
            // 书签列点击（glyph margin）：旧栈口径——单击翻转、Shift+单击写说明。
            // 行号由内核给（0 基），本层直接用；这两个动作都不改文本，只读文档也放行。
            if let BodyEvent::GutterMarkerClick { line, shift } = event {
                if *shift {
                    this.open_bookmark_note_dialog(*line, window, cx);
                } else {
                    this.toggle_bookmark_at(*line, cx);
                }
                return;
            }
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
            // 分析模式：格边界随 `# %%` 行移动，必须重扫。放到下一拍做——此刻正文正被
            // 编辑内核可变借用着，就地 `read` 同一实体会 panic
            // 书签同理（同一借用约束）：装饰已由内核随编辑调好，状态里的行号要按它回填
            let rescan_cells = this.panel.spec().shape == editor_model::spec::Shape::Cells;
            let reanchor = !this.panel.state().bookmarks().is_empty();
            if rescan_cells || reanchor {
                cx.defer_in(window, |this, window, cx| {
                    let mut repaint = false;
                    if this.panel.spec().shape == editor_model::spec::Shape::Cells {
                        repaint |= this.refresh_cells(cx);
                    }
                    if this.reanchor_bookmarks(cx) {
                        // 行号动了 = 书签的事实变了：先重绘，再让宿主把新行号落盘
                        repaint = true;
                        this.emit_bookmarks_changed(cx);
                    }
                    if repaint {
                        cx.emit(EditorViewEvent::StatusChanged);
                        cx.notify();
                    }
                    let _ = window;
                });
            }
            // 脏标是状态栏看得见的事实：编辑内核说"用户改了"，就同时告诉宿主（宿主订阅）
            cx.emit(EditorViewEvent::StatusChanged);
            cx.notify();
        });
        let mut view = Self {
            // 语言服务策略跟着语言档案走：面板自己不知道语言，必须在这里装上（C5）
            panel: panel.with_lsp_policy(profile.lsp),
            body,
            focus: cx.focus_handle(),
            profile,
            sink: None,
            on_change: None,
            templates: Vec::new(),
            template_picker_open: false,
            dialect: None,
            dialects: Vec::new(),
            status_popup: None,
            forms: status_panels::PopupForms::default(),
            cells,
            bookmark_options: bookmarks::BookmarkOptions::default(),
            _body_sub,
            executing: false,
            close_request: None,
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

    /// 注入 Dock 标签 ✕ 关闭回调（实体创建后由宿主按文档 key 装配；重复注入以后一次为准）。
    pub fn set_close_request(&mut self, sink: Option<CloseRequestSink>) {
        self.close_request = sink;
    }

    /// Dock 关闭钩子读口（`panel::dock` 的 `request_close` 用；`Rc` 廉价克隆，不能 take——
    /// 用户在确认框选「取消」后标签还在，再次点 ✕ 仍要能转发）。
    pub(crate) fn close_request_sink(&self) -> Option<CloseRequestSink> {
        self.close_request.clone()
    }

    /// 翻转面板脏标（落盘成功后由宿主翻回 false；`panel_mut` 后调用方负责 `notify`）
    pub fn set_dirty(&mut self, dirty: bool) {
        self.panel.set_dirty(dirty);
    }

    /// 当前会话快照（执行目标 / 通道 / schema；宿主与测试读口——解绑后这里立刻变 `None`）
    pub fn session(&self) -> &crate::panel::SessionView {
        self.panel.session()
    }

    /// 当前面板快照（形状 / 语言 / 能力位；宿主断言外壳形态与测试读口用）
    pub fn spec(&self) -> SpecView {
        self.panel.spec()
    }

    /// 当前语言档案（状态栏语言段与测试读口；切语言后由本对象自己更新的那一份）
    pub fn profile(&self) -> &'static LangProfile {
        self.profile
    }

    /// 当前语言 id（宿主落盘 / 测试断言用；与 `profile().id` 同值）
    pub fn language(&self) -> LangId {
        self.panel.language()
    }

    /// 换语言：面板快照 + 正文档案一起换，然后发事件。
    ///
    /// 这是视图层换语言的**唯一落点**（语言选择器、键位、宿主回写都走它）：
    /// - 档案查不到 → 不动（不兜底成纯文本，免得把"名字写错"悄悄变成"换成纯文本"）；
    /// - 同档案 → 不动（重复点当前语言不该整篇重排、丢折叠状态）；
    /// - 换档只碰渲染（着色 / 折叠 / 缩进 / 命令谓词），文本与撤销栈全在内核里，不重开文档。
    ///
    /// 事件里的语言是**宿主落盘要用的那一份**（`DocMeta.language`），不是让宿主回来再读视图。
    pub fn set_language(&mut self, lang: LangId, cx: &mut Context<Self>) -> bool {
        let Some(profile) = LangRegistry::new().get(lang) else {
            return false;
        };
        if self.profile.id == profile.id {
            return false;
        }
        self.panel.set_language(profile);
        // 语言服务策略跟着档案换（SQL ↔ 纯文本 ↔ Python 三档策略各不相同）
        self.panel.set_lsp_policy(profile.lsp);
        self.body.update(cx, |body, body_cx| {
            body.set_profile(profile, body_cx);
        });
        self.profile = profile;
        cx.emit(EditorViewEvent::LanguageChanged {
            document: self.panel.document_id().clone(),
            lang,
        });
        // 状态栏语言段 / 命令谓词都按新档案出文案：沿用"面板可观察状态变了"这条通道
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
        true
    }

    /// 回写"绑定连接在不在事务里"（刀 9）：换会话快照里那一位，状态栏 TX 段与
    /// 工具栏「事务」格开关态一起重算。
    ///
    /// 事务动作的**唯一落点**在宿主（`ConnectionPort::begin/commit_transaction` 成功后调本方法）：
    /// ui 不自己推状态、也不在渲染路径连库。同值 → `false`（不重绘，避免无意义刷新）。
    pub fn set_in_transaction(&mut self, in_transaction: bool, cx: &mut Context<Self>) -> bool {
        if self.panel.session().in_transaction() == in_transaction {
            return false;
        }
        let session = self
            .panel
            .session()
            .clone()
            .with_in_transaction(in_transaction);
        self.panel.bind_session(session);
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
        true
    }

    /// 回写「遇错即停」开关（刀 D-8）：真相在宿主 `Entry::stop_on_error`，这里只换快照那一位；
    /// 同值 → `false`（不重绘）。
    pub fn set_stop_on_error(&mut self, on: bool, cx: &mut Context<Self>) -> bool {
        if !self.panel.set_stop_on_error(on) {
            return false;
        }
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
        true
    }

    /// 当前运行期模式（状态栏模式段 / 模式选择器读口）
    ///
    /// 与 [`Self::language`] 是两条独立的轴：模式决定外壳（工具栏槽 / 结果区 / 单元容器），
    /// 语言决定怎么读（着色 / 折叠 / 注释 / 运行候选）。
    pub fn mode(&self) -> Mode {
        self.panel.mode()
    }

    /// 换运行期模式：只改**外壳**（形态位 + 渲染），语言、文本、撤销栈一律不动。
    ///
    /// 这是视图层切模式的唯一落点（模式指示器 / 键位 / 宿主回写都走它）：
    /// - 同模式 → `false`（重复点当前模式不该整篇重排）；
    /// - 切到分析 → 形态位变 `Cells`，正文按 `# %%` 分格（用户 2026-12-04 裁决；早前口径是
    ///   "全文就是一个单元"，已被取代——见 `view/cells.rs`）；
    /// - 执行绑定**不在本层动**：宿主订阅 [`EditorViewEvent::ModeChanged`] 后解绑或按
    ///   `DocMeta.binding` 指纹重连（面板不查连接池）。
    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) -> bool {
        if !self.panel.set_mode(mode) {
            return false;
        }
        // 形态位变了就重扫：切进 `Cells` 要建格，切出要清空（状态栏不再报"第几格"）
        self.refresh_cells(cx);
        cx.emit(EditorViewEvent::ModeChanged {
            document: self.panel.document_id().clone(),
            mode,
        });
        // 状态栏模式段 / 工具栏槽显隐 / 命令谓词都按新形态出结果：走"面板可观察状态变了"通道
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
        true
    }

    /// 宿主回写会话快照（模式切换后解绑 / 重连落到视图上：状态栏中段与右簇都要跟着变）
    ///
    /// 与 [`Self::set_lock`] 同一条纪律：事实由宿主给，本层只翻快照并重绘，不查连接池。
    pub fn bind_session(&mut self, session: crate::panel::SessionView, cx: &mut Context<Self>) {
        self.panel.bind_session(session);
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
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

    /// 内核编辑实体（宿主注册语言服务供给层时唯一需要的句柄）
    ///
    /// 本层自己不装 provider：返回类型与 provider trait 都是 `lsp_types` 口径，按门禁 ②
    /// （ui 只依赖 `editor_model + gpui-kit`）不在这里引。宿主拿到实体后经
    /// `EditorState::lsp_mut()` 装配，本层只负责把句柄交出去。
    pub fn editor_state(&self, cx: &App) -> Entity<EditorState> {
        self.body.read(cx).state().clone()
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
    ///
    /// 清撤销栈（"装载一份新文本"）；用户动作（格式化 / 方言转译确认）走
    /// [`Self::replace_text_keeping_undo`]。
    pub fn set_text(
        &mut self,
        text: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.body
            .update(cx, |body, cx| body.set_text(text, window, cx));
        // 程序化写入不发 `BodyEvent::Changed`（内核有意如此）：分格要在这里自己重扫
        self.refresh_cells(cx);
        // 这里**不发** `StatusChanged`：程序化整篇写入不是"用户改了状态栏要重读的事"
        // （`tests/host_events.rs` 钉的就是这条），会话恢复那条路由恢复层自己发一次。
        cx.notify();
    }

    /// 整篇替换但保留撤销历史（转译确认这类"用户动作"要能一次 `Ctrl+Z` 退回）
    ///
    /// 只读拦截放在这一层（与 `insert_template` 同口径）：谓词置灰是第一道，按下那一刻的
    /// 真值以这里为准——写不进就把 `false` 交回去，宿主据此报"只读"而不是静默丢弃。
    pub fn replace_text_keeping_undo(
        &mut self,
        text: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.panel.read_only() {
            return false;
        }
        self.body
            .update(cx, |body, cx| body.replace_text(text, window, cx));
        // 与 `set_text` 同理：整篇替换后格边界全变了
        self.refresh_cells(cx);
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
        true
    }

    /// 换一批诊断（宿主泵算好之后**唯一**落地口：波浪线与状态栏摘要同时换）
    pub fn set_diagnostics(&mut self, diags: Vec<crate::body::Diag>, cx: &mut Context<Self>) {
        self.body
            .update(cx, |body, body_cx| body.set_diagnostics(diags, body_cx));
        // 状态栏右段显示诊断数：状态变了要通知宿主（与 `set_channel` / `set_indent` 同一信号）
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }

    /// 当前诊断摘要（宿主与测试的读口；空 = 没有诊断）
    pub fn diagnostic_summary(&self, cx: &App) -> crate::body::DiagSummary {
        self.body.read(cx).diagnostic_summary()
    }

    /// 改缩进宽度 / 制表符（设置页与会话恢复共用的唯一入口，正文是落点）
    pub fn set_indent(
        &mut self,
        indent: editor_model::indent::IndentRules,
        cx: &mut Context<Self>,
    ) {
        self.body
            .update(cx, |body, body_cx| body.set_indent(indent, body_cx));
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
    pub fn set_channel(
        &mut self,
        channel: editor_model::channel::ExecChannel,
        cx: &mut Context<Self>,
    ) {
        self.panel.set_channel(channel);
        if channel == editor_model::channel::ExecChannel::Federated {
            cx.emit(EditorViewEvent::FederatedChannelActivated);
        }
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }

    /// 工具栏通道下拉点了一项：把目标档交给宿主（执行器的通道开关在宿主手里）
    ///
    /// 为什么不在 ui 里直接 `set_channel`：通道是执行语义（写源库门控 / 结果信封 / 历史短码），
    /// 真相在执行器；ui 自己改 `SessionView.channel` 只会让工具栏说"联邦"而执行器还在源库上跑。
    /// 宿主改完执行器再用 `set_channel` 回写这份快照——与 `sql.tx` / `doc.set-newline` 同一条口径
    /// （都是"ui 发命令、宿主落状态、宿主回写视图"）。
    pub fn request_channel(
        &mut self,
        channel: editor_model::channel::ExecChannel,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.fire_args(
            "sql.channel",
            Some(HostCommandArgs::Channel(channel)),
            window,
            cx,
        );
    }

    /// 把活动文档跳到第 `line` 行第 `column` 列（**0 起**）——搜索命中 / 草稿书签 / 跳行命令共用。
    ///
    /// 定位与滚动全在内核（`EditorBody::reveal`）。首帧之前内核还没有布局，滚动会落空：
    /// 那时光标先落对，同一次定位再排到"本帧渲染之后"跑一遍，把目标行真正滚进视口。
    pub fn reveal(
        &mut self,
        line: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_layout = self.body.read(cx).has_layout(cx);
        self.body.update(cx, |body, body_cx| {
            body.reveal(line, column, window, body_cx)
        });
        cx.notify();
        if had_layout {
            return;
        }
        let body = self.body.clone();
        window.on_next_frame(move |window, cx| {
            body.update(cx, |body, body_cx| {
                body.reveal(line, column, window, body_cx)
            });
        });
    }

    /// 当前光标行列（**0 起**，内核换算）
    pub fn cursor_position(&self, cx: &App) -> (usize, usize) {
        let position = self.body.read(cx).cursor_position(cx);
        (position.line as usize, position.character as usize)
    }

    /// 文档绑定 schema 回写（`None` = 用连接默认）——与通道同理，切换要重算补全目录与
    /// 未限定名解析，属宿主；面板只负责说清楚绑的是哪一个。
    pub fn set_schema(&mut self, schema: Option<String>, cx: &mut Context<Self>) {
        self.panel.set_schema(schema);
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }

    /// 工具栏 schema 格点了一项：把目标 schema 交给宿主（会话语句在宿主手里下）
    ///
    /// 为什么不在 ui 里直接 `set_schema`：切换 schema 是**会话事实**——PG 要
    /// `SET search_path`、MySQL 要 `USE`、SQLite / DuckDB 只改绑定；这条语句只能由宿主
    /// 沿连接端口下发。ui 自己改 `SessionView.schema` 只会让格子里写着 `sales`、会话仍在
    /// `public` 上解析未限定名（与 `request_channel` 同一条口径）。
    pub fn request_schema(&mut self, schema: Option<String>, window: &mut Window, cx: &mut App) {
        self.fire_args(
            "session.schema",
            Some(HostCommandArgs::Schema(schema)),
            window,
            cx,
        );
    }

    /// 当前文档绑定的 schema（`None` = 用连接默认）
    pub fn schema(&self) -> Option<&str> {
        self.panel.session().schema()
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
                let outcome = self
                    .body
                    .update(cx, |body, body_cx| body.perform(action, window, body_cx));
                match outcome {
                    Ok(()) => Landing::Done,
                    Err(refusal) => Landing::Refused(refusal),
                }
            }
            // 面板状态类在**本层**落地：书签集合归 `PanelState`（视图态），不该绕宿主；
            // 四条书签命令的实现在 `view/bookmarks.rs`（本文件受门禁 ⑦ 规模线约束）。
            Route::Panel => {
                if self.handle_bookmark_command(tag, window, cx) {
                    Landing::Done
                } else {
                    match tag {
                        // 跳格 / 折叠（刀 D-10）：都只动视图态，不碰文本、不进宿主；
                        // 没有可跳/可折的目标时内核如实返回 `false`，不报错也不假装做过。
                        "nav.next-cell" => {
                            self.next_cell(cx);
                            Landing::Done
                        }
                        "nav.prev-cell" => {
                            self.prev_cell(cx);
                            Landing::Done
                        }
                        "view.fold-toggle" | "view.fold-unfold" | "view.fold-all"
                        | "view.unfold-all" => {
                            self.body
                                .update(cx, |body, body_cx| body.fold_by_tag(tag, body_cx));
                            Landing::Done
                        }
                        _ => Landing::Unwired,
                    }
                }
            }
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
                        args: None,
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

    /// 宿主推送“该文档是否有在途 SQL”：状态栏下沿常驻进度条据此切换滑动动画（槽位不卸载，避免抖动）。
    /// 真相在网关 inflight（命令出口提交成功置 `true`、终态回执置 `false`）；相同值不重绘。
    pub fn set_executing(&mut self, executing: bool, cx: &mut Context<Self>) {
        if self.executing == executing {
            return;
        }
        self.executing = executing;
        cx.notify();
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

    /// 走一遍命令出口（与工具栏回调同一个函数：测试可断言"按下会发命令"）
    pub fn fire(&self, tag: &'static str, window: &mut Window, cx: &mut App) {
        self.fire_args(tag, None, window, cx);
    }

    /// 走一遍命令出口并带上定向参数（"点哪个候选"要随命令一起带出，不能塞进 tag）
    fn fire_args(
        &self,
        tag: &'static str,
        args: Option<HostCommandArgs>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(sink) = &self.sink {
            let command = HostCommand {
                tag,
                args,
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

    /// 一格工具栏按钮（点击与键位层走同一条 `handle`：就地能力不被宿主挡在前面）
    ///
    /// 形态对齐旧栈（删除前提交 `9afa711a^`）：**图标 + tooltip**，small 档；文字留 tooltip，
    /// 不占横向空间。唯一的例外是「执行」——旧栈 `editor-exec-run` 是 `primary()` 主按钮，
    /// 这里保持同形（工具栏上要有一眼可见的主操作）。
    ///
    /// 展开段与折叠段的组首都用它：折叠只改变"摆在哪"，不另立一条点击路径。
    pub(super) fn command_button(entry: &toolbar::Entry, entity: Entity<Self>) -> Button {
        let action = entry.action;
        let button = Button::new(format!("editor-command-{}", entry.id.as_str()))
            .small()
            .icon(entry.icon)
            .tooltip(entry.title)
            .toggled(entry.toggled)
            .disabled(!entry.enabled);
        let button = if entry.id.as_str() == "editor.execute" {
            button.primary()
        } else {
            button.ghost()
        };
        button.on_click(move |_, window, cx| {
            entity.update(cx, |this, this_cx| {
                this.handle(action, window, this_cx);
            });
        })
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // §19.2 谓词输入：`BodyEvent` 没有"选区变了"这一条，而工具栏每帧重建命令表，就在这一刻现算同步
        self.panel
            .set_has_selection(self.body.read(cx).selection_offsets(cx).is_some());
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

        // 状态栏三段（左 / 中 / 右）由 `status.rs` 装配成 `StatusBar`，这里只把它挂进布局
        let bar = self.status_bar_parts(&status, theme, entity.clone(), cx);

        // 正文外壳：分析模式下正文外面套一个单元卡（"单元 1" + 当前语言档名）。
        // 形态切换只改外壳，不动文本：全文就是**一个**单元（共识 §7.1：不另存为、不拆多单元、
        // 解析/序列化留给 #16，`.rdsnote` 此刻仍是文本）。通用 / SQL 仍是裸正文。
        let content = if self.mode() == Mode::Analysis {
            div()
                .id("editor-cell-container")
                .test_support()
                .debug_selector(|| "editor-cell-container".into())
                .v_flex()
                .flex_1()
                .min_h_0()
                .p_2()
                .child(
                    div()
                        .id("editor-cell-1")
                        .test_support()
                        .debug_selector(|| "editor-cell-1".into())
                        .v_flex()
                        .flex_1()
                        .min_h_0()
                        .border_1()
                        .rounded_md()
                        .border_color(theme.colors.border)
                        .child(
                            div()
                                .id("editor-cell-1-header")
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py_1()
                                .border_b_1()
                                .border_color(theme.colors.border)
                                .text_color(theme.colors.muted_foreground)
                                .child("单元 1")
                                // 语言档名与状态栏语言段同一个来源（`profile.label`），不另起别名
                                .child(self.profile.label),
                        )
                        .child(div().flex_1().min_h_0().child(self.body.clone())),
                )
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .child(self.body.clone())
                .into_any_element()
        };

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

        // 键位层：动作类型（`crate::commands`）只把"按下"翻译成命令标签，行为仍只有 `handle` 一条路
        // （工具栏点击与键位共用同一个入口）。逐条手写而不循环是因为 `on_action` 要具体动作类型；
        // 与 `commands::ALL` 的闭合由 `tests/panel_view.rs` 断言管住。
        let root = root.on_action(cx.listener(|this, _: &commands::SaveDocument, window, cx| {
            this.handle(commands::SaveDocument::TAG, window, cx);
        }));
        let root = root.on_action(
            cx.listener(|this, _: &commands::SaveDocumentAs, window, cx| {
                this.handle(commands::SaveDocumentAs::TAG, window, cx);
            }),
        );
        let root = root.on_action(cx.listener(|this, _: &commands::OpenDocument, window, cx| {
            this.handle(commands::OpenDocument::TAG, window, cx);
        }));
        let root = root.on_action(
            cx.listener(|this, _: &commands::CloseDocument, window, cx| {
                this.handle(commands::CloseDocument::TAG, window, cx);
            }),
        );
        let root = root.on_action(
            cx.listener(|this, _: &commands::ToggleComment, window, cx| {
                this.handle(commands::ToggleComment::TAG, window, cx);
            }),
        );
        let root = root.on_action(
            cx.listener(|this, _: &commands::FormatDocument, window, cx| {
                this.handle(commands::FormatDocument::TAG, window, cx);
            }),
        );
        let root = root.on_action(cx.listener(|this, _: &commands::ExecuteSql, window, cx| {
            this.handle(commands::ExecuteSql::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::ExecuteAll, window, cx| {
            this.handle(commands::ExecuteAll::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::RunScript, window, cx| {
            this.handle(commands::RunScript::TAG, window, cx);
        }));
        let root = root.on_action(
            cx.listener(|this, _: &commands::StopExecution, window, cx| {
                this.handle(commands::StopExecution::TAG, window, cx);
            }),
        );
        let root = root.on_action(cx.listener(|this, _: &commands::StopOnError, window, cx| {
            this.handle(commands::StopOnError::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(
            |this, _: &commands::TriggerCompletion, window, cx| {
                this.handle(commands::TriggerCompletion::TAG, window, cx);
            },
        ));
        let root = root.on_action(
            cx.listener(|this, _: &commands::SignatureHelp, window, cx| {
                this.handle(commands::SignatureHelp::TAG, window, cx);
            }),
        );
        let root = root.on_action(
            cx.listener(|this, _: &commands::FunctionManual, window, cx| {
                this.handle(commands::FunctionManual::TAG, window, cx);
            }),
        );
        let root = root.on_action(
            cx.listener(|this, _: &commands::ToggleBookmark, window, cx| {
                this.handle(commands::ToggleBookmark::TAG, window, cx);
            }),
        );
        let root = root.on_action(cx.listener(|this, _: &commands::NextBookmark, window, cx| {
            this.handle(commands::NextBookmark::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::PrevBookmark, window, cx| {
            this.handle(commands::PrevBookmark::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::BookmarkNote, window, cx| {
            this.handle(commands::BookmarkNote::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(
            |this, _: &commands::BookmarkManager, window, cx| {
                this.handle(commands::BookmarkManager::TAG, window, cx);
            },
        ));
        let root = root.on_action(cx.listener(|this, _: &commands::NextCell, window, cx| {
            this.handle(commands::NextCell::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::PrevCell, window, cx| {
            this.handle(commands::PrevCell::TAG, window, cx);
        }));
        let root = root.on_action(cx.listener(|this, _: &commands::ToggleLsp, window, cx| {
            this.handle(commands::ToggleLsp::TAG, window, cx);
        }));

        // 正文右键菜单的两条对齐动作（没有键位，只从菜单进来；见 `view::align`）
        let root = align::with_align_actions(root, cx);

        root.child(self.toolbar_frame(
            &model,
            &cluster,
            customize,
            cx,
            theme,
            entity.clone(),
            scroll_handle,
        ))
        .children(tier_banner)
        .child(content)
        .child(
            // 状态栏（文档标题 / 状态行）与其下沿的执行进度条包成一个固定高纵向组：
            // 进度条挂在状态栏下沿，结果区 Dock 收起时仍随编辑器状态栏可见。
            div()
                .v_flex()
                .flex_none()
                .child(
                    div()
                        .id("editor-status-frame")
                        .test_support()
                        .border_t_1()
                        .border_color(theme.colors.border)
                        .child(bar),
                )
                // 库往返没有可百分比的进度，用原生不确定态（loading 滑动条）。
                // 槽位常驻：空闲时是 0% 空轨道，只切换 loading，避免挂载/卸载改变
                // 状态栏高度导致编辑器抖动。
                .child(
                    gpui_kit::component::progress::Progress::new("editor-exec-progress")
                        .loading(self.executing)
                        .with_size(gpui_kit::component::Size::XSmall)
                        .accessibility_label("正在执行 SQL"),
                ),
        )
    }
}
