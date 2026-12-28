// 责任: EditorPanel——一个文档在 UI 侧的唯一入口对象。只持 `DocumentId` + `PanelState`
// + 三份只读快照（文档元数据 / 会话绑定 / 谓词输入位）。
//
// 硬约束（设计 §4 两条规则 + 门禁）：
//   - **公开字段 0**：字段全私有，外部只能经方法读写；结构体字面量在 crate 外无法构造。
//   - 面板不持文档内容、撤销栈、选择文本、执行状态、结果数据：这些分别归内核 `EditorState`、
//     `SessionStore`、`result_panel`。面板拿 `DocumentId` 去取，不存副本。
//   - 不依赖 runtime / services：本 crate 只有 `editor_model` + `gpui-kit`（门禁 ②）。
//     本文件只落结构与判据（连 gpui 都不用）；渲染与组件拼装在 `view.rs`（M5-3a）。
//
// 不拆理由: 换语言（`set_language`）与换模式（`set_mode`）要同时改 `SpecView` 的语言位 / 形态位、
// 保住彼此与能力位，而 shape / 绑定 / 只读位 / 工具栏快照都压在同一份 `PanelState` + `SpecView` 上——
// 拆开就得让两半共享同一份"原始规格"，等于把不变量复制成两份判据。

mod dispatch;
mod dock;
mod lifecycle;
mod state;
mod view;

pub use dispatch::{action_of, entries, handled_action, Entry, HANDLED};
pub use lifecycle::{Lifecycle, Phase, RevTrace};
pub use state::{PanelState, DEFAULT_RESULT_HEIGHT, MIN_RESULT_HEIGHT};
pub use view::{
    CellsRun, CloseRequestSink, CommandSink, EditorView, EditorViewEvent, HostCommand,
    HostCommandArgs, Landing,
};

use editor_model::command::{self, Place, SpecView};
use editor_model::ids::{DocumentId, LangId};
use editor_model::channel::ExecChannel;
use editor_model::doc::FileFormat;
use editor_model::lang::{LangProfile, LspPolicy};
use editor_model::limits::FileTier;
use editor_model::readonly::ReadOnly;
use editor_model::session::{BackendKind, ExecTarget};
use editor_model::spec::mode::Mode;
use editor_model::toolbar::{
    Edge, GroupId, GroupRender, NodeRef, Step, ToolbarItemId, ToolbarLayout,
};

use crate::chrome::executor_picker::Candidate as ExecCandidate;
use crate::chrome::toolbar_right::ChannelOption;

/// 文档元数据的只读快照（权威在 `DocumentStore`，面板只用来显示标题与脏点）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocView {
    title: String,
    rev: u64,
    dirty: bool,
    /// 只读锁的四维快照（`model::readonly`，唯一判据；状态栏按它说原因）
    lock: ReadOnly,
    /// 文件档位（状态栏档位段与"未加载内容"横幅的判据；新建文档恒 `Normal`）
    tier: FileTier,
    /// 磁盘格式（编码 + 换行）；`None` = 未命名草稿
    format: Option<FileFormat>,
    /// 磁盘字节数（外层状态栏只显示这个；详情弹窗另算行数）
    disk_bytes: Option<u64>,
}

impl DocView {
    pub fn new(title: impl Into<String>, rev: u64) -> Self {
        Self {
            title: title.into(),
            rev,
            dirty: false,
            lock: ReadOnly::NONE,
            tier: FileTier::Normal,
            format: None,
            disk_bytes: None,
        }
    }

    pub fn with_dirty(mut self, dirty: bool) -> Self {
        self.dirty = dirty;
        self
    }

    /// 查看态（只置 `view_only` 一维：档位与项目锁各有自己的入口，不在这里混写）
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.lock = self.lock.with_view_only(read_only);
        self
    }

    /// 整套锁快照（宿主从适配器拿到 `ReadOnly` 后整份交过来）
    pub fn with_lock(mut self, lock: ReadOnly) -> Self {
        self.lock = lock;
        self
    }

    pub fn with_tier(mut self, tier: FileTier) -> Self {
        self.tier = tier;
        self
    }

    /// 磁盘格式（打开 / 重开 / Save with Encoding 之后由宿主回写）
    pub fn with_format(mut self, format: FileFormat) -> Self {
        self.format = Some(format);
        self
    }

    /// 磁盘字节数（打开与存盘之后由宿主回写；`None` = 没取过，状态栏不摆大小）
    pub fn with_disk_bytes(mut self, bytes: Option<u64>) -> Self {
        self.disk_bytes = bytes;
        self
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// 能不能改（四维全放行）
    pub fn read_only(&self) -> bool {
        !self.lock.can_edit()
    }

    /// 锁快照本体（状态栏据此说"为什么只读"）
    pub fn lock(&self) -> ReadOnly {
        self.lock
    }

    pub fn tier(&self) -> FileTier {
        self.tier
    }

    /// 磁盘格式（编码 + 换行）；`None` = 未命名草稿（状态栏不摆编码/EOL 两格）
    pub fn format(&self) -> Option<FileFormat> {
        self.format
    }

    /// 磁盘字节数（详情弹窗与状态栏外层都用它；`None` = 没取过）
    pub fn disk_bytes(&self) -> Option<u64> {
        self.disk_bytes
    }

    /// 换磁盘格式（宿主在打开 / 重开 / 切行尾 / Save with Encoding 之后回写）
    pub fn set_format(&mut self, format: FileFormat) {
        self.format = Some(format);
    }

    /// 换磁盘字节数（打开 / 存盘 / 重载之后由宿主回写；`None` = 没取过）
    pub fn set_disk_bytes(&mut self, bytes: Option<u64>) {
        self.disk_bytes = bytes;
    }
}

/// 会话绑定的只读快照：用哪个执行器、它的显示名、走哪条执行通道、绑哪个 schema
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionView {
    backend: Option<BackendKind>,
    label: String,
    /// 执行目标本体（`ExecTarget::label()` 只有执行侧的短标签：`连接 conn-1` / `内核 …` /
    /// `python -u …`；工具栏连接格在**有连接名可查**时改写成连接名，见
    /// `chrome::toolbar_right::RightCluster::with_executor`）；`None` = 只读会话，工具栏不摆连接格
    exec: Option<ExecTarget>,
    /// 执行通道：决定语句在哪跑、能不能写源库（`Source` 以外只读）
    channel: ExecChannel,
    /// 通道下拉的可选项（宿主推来；空 = 工具栏那一格只显示、不可切）
    ///
    /// 与 `channel` 分两份而不是让 ui 自己拼：可用性是**执行后端的事实**（
    /// `editor_services::sql::channel::menu_items` 判断，后端没注册就是不可用），
    /// ui 无权也不知道"哪一档能跑"。
    channel_options: Vec<ChannelOption>,
    /// 文档绑定的 schema（`None` = 用连接默认；空串也按 `None` 归一）
    schema: Option<String>,
    /// 连接自己的方言（展示名，如 `MySQL` / `PostgreSQL`；`None` = 没绑连接 / 认不出）
    ///
    /// 与文档方言（`EditorView::dialect`）分开存、由状态栏比对：文档写法与它实际跑在
    /// 哪个库上不是一回事，两边不一致时状态栏要各说各的一份（共识 §12.3 第 3 项）。
    /// 只存展示名——ui 不认方言枚举，比对的是宿主折好的同一份 label。
    connection_dialect: Option<String>,
    /// 绑定连接当前在不在事务里（刀 9：工具栏「事务」格开关态 + 状态栏 TX 段）
    ///
    /// 真相在宿主（`ConnectionPort::in_transaction`），本层只存最近一次回读的结果；
    /// 事务开 / 提交由宿主在动作成功后回写（`EditorView::set_in_transaction`）。
    in_transaction: bool,
    /// 连接下拉的候选（宿主按可见连接推来；空 = 工具栏连接格只显示、不可切）
    ///
    /// 与 `channel_options` 同一条口径：**可用性与清单都是宿主的事实**（连接池 / 运行时状态），
    /// ui 不查连接、不猜哪条在线，只把宿主给的表摆出来。
    executor_candidates: Vec<ExecCandidate>,
    /// 绑定连接的**库名**（`public@postgres` 里 `@` 后面那段；`None` = 连接没配库）
    ///
    /// 与 `schema` 分开：schema 是会话变量（可切），库是连接配置的一部分（切它等于换连接）。
    database: Option<String>,
    /// schema 下拉的候选（宿主按导航缓存推来；空 = 那一格只显示、不可切）
    schema_candidates: Vec<String>,
    /// 联邦档的主源别名（宿主从分析引擎的 `primary_alias_cached()` 推来；`None` = 没设主源）
    ///
    /// 只在**联邦**档被工具栏读：联邦只受数据对象面板控制，这一份只是"现在主源是谁"的展示事实。
    federated_primary: Option<String>,
}

impl SessionView {
    pub fn new(backend: BackendKind, label: impl Into<String>) -> Self {
        Self {
            backend: Some(backend),
            label: label.into(),
            exec: None,
            channel: ExecChannel::Source,
            channel_options: Vec::new(),
            schema: None,
            connection_dialect: None,
            in_transaction: false,
            executor_candidates: Vec::new(),
            database: None,
            schema_candidates: Vec::new(),
            federated_primary: None,
        }
    }

    /// 只读会话：没有任何执行器
    pub fn read_only() -> Self {
        Self {
            backend: None,
            label: "只读".to_string(),
            exec: None,
            channel: ExecChannel::Source,
            channel_options: Vec::new(),
            schema: None,
            connection_dialect: None,
            in_transaction: false,
            executor_candidates: Vec::new(),
            database: None,
            schema_candidates: Vec::new(),
            federated_primary: None,
        }
    }

    /// 带上执行目标本体（工具栏连接槽要它的原文标签，状态栏只读它不出文案）
    ///
    /// 与 `backend` 并列而不是从 `backend` 反推：`backend` 只说是哪一类后端，
    /// 而"绑的是哪个连接 / 哪个内核 / 哪条命令"只有 `ExecTarget` 自己知道。
    pub fn with_exec(mut self, exec: Option<ExecTarget>) -> Self {
        self.exec = exec;
        self
    }

    /// 换执行通道（源库 / 本地加速 / 联邦）
    ///
    /// 通道是执行语义而不是显示偏好：`Source` 以外不允许写源库对象，
    /// 所以它跟着会话绑定走、由宿主在切换成功后回写，ui 不自己改。
    pub fn with_channel(mut self, channel: ExecChannel) -> Self {
        self.channel = channel;
        self
    }

    /// 带上通道下拉的可选项（宿主推来；空 = 工具栏通道格只显示）
    pub fn with_channel_options(mut self, options: Vec<ChannelOption>) -> Self {
        self.channel_options = options;
        self
    }

    /// 带上连接下拉的候选（宿主推来；空 = 工具栏连接格只显示）
    pub fn with_executor_candidates(mut self, candidates: Vec<ExecCandidate>) -> Self {
        self.executor_candidates = candidates;
        self
    }

    /// 带上绑定连接的库名（工具栏 schema 格 `public@库` 的后半段）
    pub fn with_database(mut self, database: Option<String>) -> Self {
        self.database = database.filter(|name| !name.trim().is_empty());
        self
    }

    /// 带上 schema 下拉的候选（宿主推来；空 = 那一格只显示、不可切）
    pub fn with_schema_candidates(mut self, candidates: Vec<String>) -> Self {
        self.schema_candidates = candidates;
        self
    }

    /// 带上联邦档的主源别名（宿主推来；`None` = 没设主源，联邦只显示「内存」）
    ///
    /// 只在联邦档被工具栏读；源库 / 加速档不摆这一格（那两档的连接格就是文档绑定本身）。
    pub fn with_federated_primary(mut self, alias: Option<String>) -> Self {
        self.federated_primary = alias.filter(|name| !name.trim().is_empty());
        self
    }

    /// 联邦档的主源别名（`None` = 没设主源）
    pub fn federated_primary(&self) -> Option<&str> {
        self.federated_primary.as_deref()
    }

    /// 换文档绑定的 schema（`None` = 用连接默认）
    ///
    /// 与通道同理：schema 决定未限定名解析到哪、补全看哪份目录，是执行语义。
    pub fn with_schema(mut self, schema: Option<String>) -> Self {
        self.schema = normalize_schema(schema);
        self
    }

    /// 带上连接方言的展示名（`None` / 空串 = 没有可比的一份，状态栏不出对照段）
    ///
    /// 与 schema 同口径：空串按"没有"归一，不把空白当成一个方言。
    pub fn with_connection_dialect(mut self, dialect: Option<String>) -> Self {
        self.connection_dialect = normalize_schema(dialect);
        self
    }

    pub fn backend(&self) -> Option<BackendKind> {
        self.backend
    }

    /// 执行目标本体（`None` = 只读会话；工具栏连接槽读它的 `label()`）
    pub fn exec(&self) -> Option<&ExecTarget> {
        self.exec.as_ref()
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn channel(&self) -> ExecChannel {
        self.channel
    }

    /// 通道下拉的可选项（宿主推来；空 = 只显示）
    pub fn channel_options(&self) -> &[ChannelOption] {
        &self.channel_options
    }

    /// 连接下拉的候选（宿主推来；空 = 连接格只显示）
    pub fn executor_candidates(&self) -> &[ExecCandidate] {
        &self.executor_candidates
    }

    /// 绑定连接的库名（`public@postgres` 的后半段；`None` = 连接没配库）
    pub fn database(&self) -> Option<&str> {
        self.database.as_deref()
    }

    /// schema 下拉的候选（宿主按导航缓存推来；空 = 那一格只显示）
    pub fn schema_candidates(&self) -> &[String] {
        &self.schema_candidates
    }

    pub fn schema(&self) -> Option<&str> {
        self.schema.as_deref()
    }

    /// 连接方言的展示名（`None` = 没绑连接 / 端口没给 / slug 认不出）
    pub fn connection_dialect(&self) -> Option<&str> {
        self.connection_dialect.as_deref()
    }

    /// 带上"绑定连接现在在不在事务里"（`true` = 已 `BEGIN` 未 `COMMIT`）
    ///
    /// 由宿主在事务动作成功后回写，ui 不自己推导；与 `connection_dialect` 同一层
    /// （都是宿主折好的会话事实）。
    pub fn with_in_transaction(mut self, in_transaction: bool) -> Self {
        self.in_transaction = in_transaction;
        self
    }

    /// 当前会话是否在事务里（工具栏开关态 / 状态栏 TX 段的唯一读口）
    pub fn in_transaction(&self) -> bool {
        self.in_transaction
    }
}

/// schema 名归一：空串与纯空白都算「用连接默认」，不做大小写变换（名字是数据库给的）
fn normalize_schema(schema: Option<String>) -> Option<String> {
    schema.and_then(|name| {
        let trimmed = name.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
}

/// 打开那一刻的默认模式由 [`Mode::infer`] 一处决定（形态 + 语言，两个轴都在模型里）。
///
/// 这条推断**有意**不覆盖"切过语言的 `.sql`"（那会读成通用）——所以宿主打开文件后
/// 一律用 [`EditorPanel::with_mode`] 按 `DocPreset` 定型，推断只服务测试与直连构造。
/// 编辑器面板
#[derive(Debug, Clone)]
pub struct EditorPanel {
    id: DocumentId,
    /// 运行期模式（决定外壳：工具栏槽 / 结果区 / 单元容器；不决定能力）
    ///
    /// 与 `spec.lang` 是**两轴**：切模式不动语言、切语言不动模式（用户已定 VSCode 式）。
    /// `spec.shape` 由它派生（`Mode::shape`），改模式必须同时改形态位，见 [`Self::set_mode`]。
    mode: Mode,
    spec: SpecView,
    doc: DocView,
    session: SessionView,
    state: PanelState,
    life: Lifecycle,
    has_selection: bool,
    has_result: bool,
    /// 语言档案给的语言服务策略（`Off` / `Builtin` / `On`）：由 `EditorView::new` 按档案装进来。
    ///
    /// 只有它才能回答"这门语言有没有语言服务"——`lsp_enabled` 只是**用户开关**（且只对 `On` 有意义）。
    /// 曾经这里只有一个恒真的 bool，于是 SQL（内置引擎）与纯文本（什么都没有）都被状态栏说成
    /// "语言服务"、都摆着同一个开关（C5）。
    lsp: LspPolicy,
    lsp_enabled: bool,
    lsp_ready: bool,
    /// 用户排过的工具栏布局（视图偏好，与会话执行语义无关）
    ///
    /// 渲染消费点已接（M7-F-4 主体）：`chrome/toolbar.rs::build` **只**按它的顺序 / 可见性 / 分组
    /// 出段——目录 24 项经 `command_of` 映射成命令，没有第二处按钮来源（原「固定段」与「最左固定
    /// 前置」于 2026-12-08 并入目录，模式控件除外：它是控件不是命令）。
    toolbar: ToolbarLayout,
    /// 全局默认工具栏布局（刀 3）：`None` = 没人存过默认，`reset` 回出厂
    ///
    /// 由宿主在建设视图时从设置库灌进来（`EditorView::set_toolbar_default`）；用户点「设为默认」
    /// 后宿主写完设置再广播一份给所有已开视图，所以同一次会话里各文档的「重置」目标是一致的。
    toolbar_default: Option<ToolbarLayout>,
    /// 「遇错即停」（刀 D-8）：批量执行 / 「全部运行」中途失败后不再交下一格
    ///
    /// 为什么放在面板而不是宿主私有：菜单勾选态（`MenuModel::Item::toggled`）每帧从
    /// `UiState` 现算，而 `UiState` 的唯一装配口是 `dispatch::ui_state(panel)`；
    /// 真相仍由宿主持有，本字段只是**宿主回写的快照**（同 `SessionView::in_transaction`）。
    stop_on_error: bool,
}

impl EditorPanel {
    /// 建一个已打开、已激活的面板
    pub fn new(id: DocumentId, spec: SpecView, doc: DocView, session: SessionView) -> Self {
        let mut life = Lifecycle::new();
        life.open(doc.rev());
        life.activate();
        Self {
            id,
            mode: Mode::infer(spec.shape, spec.lang),
            spec,
            doc,
            session,
            state: PanelState::new(),
            life,
            has_selection: false,
            has_result: false,
            // 策略默认 `Off`：`EditorPanel::new` 不知道语言，`EditorView::new` 会按档案装上
            lsp: LspPolicy::Off,
            lsp_enabled: true,
            lsp_ready: false,
            toolbar: ToolbarLayout::default_layout(),
            // 出厂态没有"用户默认"：宿主要么在建设视图时灌一份，要么就让「重置」回出厂
            toolbar_default: None,
            // 默认不中断：与 `BatchPolicy::default()` 同档，打开开关才切「遇错即停」
            stop_on_error: false,
        }
    }

    // ---------------------------------------------------------------- 身份

    pub fn document_id(&self) -> &DocumentId {
        &self.id
    }

    pub fn spec(&self) -> SpecView {
        self.spec
    }

    /// 当前运行期模式（状态栏模式段与模式选择器读它）
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// 新建面板时按宿主给的模式定型（打开文件路径的权威在宿主：`DocPreset` 比"按 lang 反推"准）
    ///
    /// 只改形态位，不动语言与能力位：`SpecView::shape` 是 `Mode::shape` 的派生，而
    /// `can_line_comment` / `has_runnable` 由语言档案决定，换形态不该把它们清零。
    pub fn with_mode(mut self, mode: Mode) -> Self {
        self.mode = mode;
        self.spec.shape = mode.shape();
        self
    }

    /// 换运行期模式（**外壳**：形态位跟着变，语言与能力位不动）
    ///
    /// 与 [`Self::set_language`] 是两条独立的轴：切模式不换语言（`.py` 切到 SQL 模式仍按
    /// python 着色），切语言不换模式（`.sql` 切成 python 仍是 SQL 模式）。
    /// 执行绑定不在这里改：解绑 / 按元数据指纹重连是宿主的动作（模式只说明"外壳该长什么样"）。
    /// 同一模式重复点返回 `false`，调用方据此不重排。
    pub fn set_mode(&mut self, mode: Mode) -> bool {
        if self.mode == mode {
            return false;
        }
        self.mode = mode;
        self.spec.shape = mode.shape();
        true
    }

    /// 当前语言
    pub fn language(&self) -> LangId {
        self.spec.lang
    }

    /// 「遇错即停」当前是否打开（菜单勾选态读它；宿主批量策略读自己那份真相）
    pub fn stop_on_error(&self) -> bool {
        self.stop_on_error
    }

    /// 宿主回写开关（同值返回 `false`，调用方据此不重绘）
    pub fn set_stop_on_error(&mut self, on: bool) -> bool {
        if self.stop_on_error == on {
            return false;
        }
        self.stop_on_error = on;
        true
    }

    /// 换语言档案（**渲染层**：形状不变，只换 `lang` 与两个谓词能力位）
    ///
    /// 形状（单文档 / 单元格）与语言互不决定：非 SQL 文件切到 SQL 仍是单文档，只是按 SQL 解读。
    /// 变了才返回 `true`——同语言重复点不该重排（正文重排由视图层按同一个返回值决定）。
    pub fn set_language(&mut self, profile: &LangProfile) -> bool {
        if self.spec.lang == profile.id {
            return false;
        }
        let shape = self.spec.shape;
        // 能力位从档案重算（`can_line_comment` / `has_runnable`）：换语言后行注释与运行入口
        // 跟着变，这是 `SpecView::with_profile` 唯一职责，不需要另存整份档案
        self.spec = SpecView::new(shape, profile.id).with_profile(Some(profile));
        true
    }

    pub fn title(&self) -> &str {
        self.doc.title()
    }

    pub fn rev(&self) -> u64 {
        self.doc.rev()
    }

    pub fn dirty(&self) -> bool {
        self.doc.dirty()
    }

    /// 只翻脏标：**不推进 `rev`**，也不走 `sync_doc` 的 `reset_view`。
    ///
    /// `rev` 是"这份文档换了一版内容"的代次（打开 / 重载 / 另存这类整份替换才抬），
    /// 用户敲键只是"这一版被改过"；用 `sync_doc(rev+1)` 标脏会把折叠与滚动状态清掉。
    /// 落盘成功（`mark_saved`）后同样经这里翻回 false。
    pub fn set_dirty(&mut self, dirty: bool) {
        if self.doc.dirty() == dirty {
            return;
        }
        self.doc = self.doc.clone().with_dirty(dirty);
    }

    pub fn read_only(&self) -> bool {
        self.doc.read_only()
    }

    /// 锁快照本体（状态栏据此说"为什么只读"）
    pub fn lock(&self) -> ReadOnly {
        self.doc.lock()
    }

    /// 宿主回写锁快照（项目开关 / 连接策略变化时推过来）；返回是否真的变了
    pub fn set_lock(&mut self, lock: ReadOnly) -> bool {
        if self.doc.lock() == lock {
            return false;
        }
        self.doc = self.doc.clone().with_lock(lock);
        true
    }

    // ---------------------------------------------------------------- 只读快照

    pub fn doc(&self) -> &DocView {
        &self.doc
    }

    /// 宿主改完磁盘格式 / 字节数之后回写快照（状态栏编码 / 行尾 / 大小三格读这一份）
    pub fn set_doc_format(&mut self, format: FileFormat) {
        self.doc.set_format(format);
    }

    pub fn set_doc_disk_bytes(&mut self, bytes: Option<u64>) {
        self.doc.set_disk_bytes(bytes);
    }

    pub fn session(&self) -> &SessionView {
        &self.session
    }

    /// 宿主切换执行通道成功后回写（ui 不自己决定通道：切换要重装配执行目标与连接，
    /// 那是宿主的事；面板只负责把当前通道说清楚）
    pub fn set_channel(&mut self, channel: ExecChannel) {
        self.session.channel = channel;
    }

    /// 宿主切换 schema 后回写（`None` = 用连接默认；空串同样归一成 `None`）
    pub fn set_schema(&mut self, schema: Option<String>) {
        self.session.schema = normalize_schema(schema);
    }

    /// 最近一次执行的审计徽标（`None` = 没写审计 / 失败回执；状态栏据此决定摆不摆）
    pub fn audit(&self) -> Option<&str> {
        self.state.audit()
    }

    /// 宿主在回执到达时回写审计徽标（成品文案来自回执信封，面板不改写）；返回是否真的变了
    pub fn set_audit(&mut self, audit: Option<String>) -> bool {
        self.state.set_audit(audit)
    }

    /// 当前工具栏布局（会话落盘与会话恢复读这一份）
    pub fn toolbar_layout(&self) -> &ToolbarLayout {
        &self.toolbar
    }

    /// 回写工具栏布局（会话恢复 / 用户在自定义面板里排过顺序）
    ///
    /// 与通道、schema 不同，这一位**是视图偏好而不是执行语义**：谁改都不影响语句在哪跑，
    /// 所以不要求宿主先"切换成功"，只要求改完调方自行 `notify`。
    pub fn set_toolbar_layout(&mut self, layout: ToolbarLayout) {
        self.toolbar = layout;
    }

    // ---------------------------------------------------------------- 工具栏自定义

    /// 切换某一项的可见性；返回是否真的变了（`false` = 该项不可隐藏 / 本就不在该状态）
    pub fn set_toolbar_visible(&mut self, id: ToolbarItemId, on: bool) -> bool {
        self.toolbar.set_visible(id, on)
    }

    /// 分组内单项前后挪一格；返回是否真的移动了（组内边缘回 `false`）
    pub fn move_toolbar_item(&mut self, group: GroupId, id: ToolbarItemId, step: Step) -> bool {
        self.toolbar.move_item(group, id, step)
    }

    /// 组内单项跳到组首 / 组尾；返回是否真的移动了
    pub fn move_toolbar_item_to(&mut self, group: GroupId, id: ToolbarItemId, edge: Edge) -> bool {
        self.toolbar.move_item_to(group, id, edge)
    }

    /// 一级节点（整组或独立项）前后挪一格；返回是否真的移动了（边缘回 `false`）
    pub fn move_toolbar_node(&mut self, node: NodeRef<ToolbarItemId>, step: Step) -> bool {
        self.toolbar.move_node(node, step)
    }

    /// 一级节点跳到序列首 / 尾；返回是否真的移动了
    pub fn move_toolbar_node_to(&mut self, node: NodeRef<ToolbarItemId>, edge: Edge) -> bool {
        self.toolbar.move_node_to(node, edge)
    }

    /// 换区（左区 ⇄ 右区）；返回是否真的换了
    pub fn flip_toolbar_node(&mut self, node: NodeRef<ToolbarItemId>) -> bool {
        self.toolbar.flip_side(node)
    }

    /// 切换某组折叠（面板里收拢成员行）；返回切换后的状态（组不在 → `None`）
    pub fn toggle_toolbar_collapsed(&mut self, group: GroupId) -> Option<bool> {
        self.toolbar.toggle_collapsed(group)
    }

    /// 在某项之后切一刀，把后面的成员另起一组；返回新组 id（切不出来 → `None`）
    pub fn split_toolbar_group(
        &mut self,
        group: GroupId,
        item: ToolbarItemId,
    ) -> Option<GroupId> {
        self.toolbar.split_group_after(group, item)
    }

    /// 与下一个节点合并；返回是否真的合并了（没有下一个节点 → `false`）
    pub fn merge_toolbar_group_with_next(&mut self, group: GroupId) -> bool {
        self.toolbar.merge_with_next(group)
    }

    /// 改某组的工具栏画法（下拉 / 平铺 / 只显首项）；返回是否真的变了
    ///
    /// 与 [`Self::toggle_toolbar_collapsed`] 正交：收拢只管面板里的成员行。
    pub fn set_toolbar_group_render(&mut self, group: GroupId, render: GroupRender) -> bool {
        self.toolbar.set_group_render(group, render)
    }

    /// 回到默认布局（有用户默认回默认、没默认回出厂；清折叠 / 可见性 / 新增分隔符）
    ///
    /// 「默认」是宿主从设置库灌进来的全局默认（`toolbar_default`），不是本文件自己的偏好：
    /// 没有它时行为与统一前完全一致（回出厂九组序）。
    pub fn reset_toolbar(&mut self) {
        match self.toolbar_default.clone() {
            Some(default) => self.toolbar = default,
            None => self.toolbar.reset(),
        }
    }

    /// 当前工具栏的"重置目标"（`None` = 回出厂）；仅用于显示与测试读数
    pub fn toolbar_default_layout(&self) -> Option<&ToolbarLayout> {
        self.toolbar_default.as_ref()
    }

    /// 灌入全局默认布局（宿主在建设视图 / 用户「设为默认」后调用）
    ///
    /// 传 `None` 表示"没有默认"：已排好的工具栏**不跟着变**（那是回滚用户当次的排布，
    /// 与"清除默认"不是一回事），只影响之后点「重置」的落点。
    pub fn set_toolbar_default(&mut self, layout: Option<ToolbarLayout>) {
        self.toolbar_default = layout;
    }

    pub fn state(&self) -> &PanelState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut PanelState {
        &mut self.state
    }

    pub fn lifecycle(&self) -> &Lifecycle {
        &self.life
    }

    pub fn phase(&self) -> Phase {
        self.life.phase()
    }

    /// 切执行器：只换绑定。文档、面板视图状态、脏点一概不动（M4-8 的判据）
    pub fn bind_session(&mut self, session: SessionView) {
        self.session = session;
    }

    /// 同步文档元数据：标题 / 脏点 / 只读随时更新，`rev` 前进时按 `RevTrace` 决定重建
    pub fn sync_doc(&mut self, view: DocView) -> RevTrace {
        let trace = self.life.sync_rev(view.rev());
        if matches!(trace, RevTrace::Stale) {
            // 乱序事件：名字可能旧、rev 更旧，整份快照都不采信
            return trace;
        }
        if matches!(trace, RevTrace::Reload { .. }) {
            self.state.reset_view();
        }
        self.doc = view;
        trace
    }

    // ---------------------------------------------------------------- 谓词输入位

    pub fn has_selection(&self) -> bool {
        self.has_selection
    }

    pub fn set_has_selection(&mut self, has_selection: bool) {
        self.has_selection = has_selection;
    }

    pub fn has_result(&self) -> bool {
        self.has_result
    }

    pub fn set_has_result(&mut self, has_result: bool) {
        self.has_result = has_result;
    }

    /// 装上语言档案给的语言服务策略（`EditorView::new` 唯一入口；换语言时跟着重装）
    pub fn set_lsp_policy(&mut self, policy: LspPolicy) {
        self.lsp = policy;
        // 换到没有外部服务的语言时，把运行期就绪位复位——否则上一门语言的 Ready 会留在状态栏
        if !policy.is_on() {
            self.lsp_ready = false;
        }
    }

    pub fn with_lsp_policy(mut self, policy: LspPolicy) -> Self {
        self.set_lsp_policy(policy);
        self
    }

    /// 语言档案给的语言服务策略（`Off` / `Builtin` / `On`）
    pub fn lsp_policy(&self) -> LspPolicy {
        self.lsp
    }

    /// 用户是否开着语言服务（`lsp.toggle` 的产物；关掉时相关命令全部置灰）
    ///
    /// 只有存在语言服务时才谈得上"开着"：`Off` 恒为假（纯文本不会被说成开着语言服务）
    pub fn lsp_enabled(&self) -> bool {
        self.lsp_enabled && self.lsp.has_service()
    }

    /// 这一档能不能被用户开关（只有外部服务 `On` 可切；内置引擎恒在，关不掉也不用关）
    pub fn lsp_switchable(&self) -> bool {
        self.lsp.is_on()
    }

    /// 语言服务此刻是否可用（`Off` / 内置引擎 / 启动中 / 降级都算不可用——这些语义能力没有）
    pub fn lsp_ready(&self) -> bool {
        self.lsp_ready
    }

    /// 谓词口径：开着且就绪才算可用（外部服务专有语义；内置引擎没有"就绪"这一说）
    pub fn lsp_active(&self) -> bool {
        self.lsp.is_on() && self.lsp_enabled() && self.lsp_ready
    }

    /// 状态栏那一格该说什么（`None` = 不摆这一格）
    ///
    /// - `Off`：什么都不说（没有语言服务，不是"关着"）
    /// - `Builtin`：说"内置引擎"——用户口径「LSP = 内置引擎」，不能被读成缺失
    /// - `On`：用户关掉时也不摆（关着就是关着）
    pub fn lsp_label(&self) -> Option<&'static str> {
        match self.lsp {
            LspPolicy::Off => None,
            LspPolicy::Builtin => Some("内置引擎"),
            LspPolicy::On { .. } => self.lsp_enabled.then_some("语言服务"),
        }
    }

    pub fn set_lsp_ready(&mut self, ready: bool) {
        self.lsp_ready = ready;
    }

    /// 开关语言服务：只有外部服务可切；其余档原样返回（命令侧已按 `lsp_switchable` 置灰）
    pub fn toggle_lsp(&mut self) -> bool {
        if self.lsp_switchable() {
            self.lsp_enabled = !self.lsp_enabled;
        }
        self.lsp_enabled()
    }

    // ---------------------------------------------------------------- 生命周期

    pub fn activate(&mut self) {
        self.life.activate();
    }

    pub fn deactivate(&mut self) {
        self.life.deactivate();
    }

    pub fn close(&mut self) {
        self.life.close();
    }

    pub fn reopen(&mut self) {
        self.life.open(self.doc.rev());
        self.life.activate();
    }

    // ---------------------------------------------------------------- 命令

    /// 某个位置上的命令项（工具栏 / 菜单 / 命令面板共用同一张表）
    pub fn entries(&self, place: Place) -> Vec<Entry> {
        dispatch::entries(self, place)
    }

    /// 某个位置上的命令条数（chrome 布局先要个数，再要内容）
    pub fn entry_count(&self, place: Place) -> usize {
        command::placed(place).count()
    }
}
