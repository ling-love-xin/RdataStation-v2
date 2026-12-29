// 责任: 工作台与编辑器实现之间的唯一接缝（插座 + 契约），本模块不 import 任何编辑器 crate。
//
// 背景与约束（对应 `docs/architecture/editor/editor-design-optimal-2026-11.md` §10.1 与
// `tools/editor-gates.ps1` ② 之三）：
// - 工作台只允许经 `rds-app` 的 adapter 触达编辑器；`use editor_model / editor_ui /
//   editor_runtime / editor_services::` 不得出现在 `crates/app` 之外。
// - 因此工作台**不能**拿编辑器类型当参数或返回值。这里只用两种东西：
//   1. 不透明字符串钥匙 [`DocKey`]（工作台只当它是一个 key，不解释其内容）；
//   2. `gpui_kit` 自己的类型（`AnyElement` / `Window` / `App`）。
// - 具体实现由 `rds-app` 提供（M5-3b 下一步），工作台只负责保存插座、摆位、转发点击。
//
// 契约口径：
// - `open_*` 由工作台的事件路径（导航 / 拖拽 / Quick Open / 文件树）调用，**必须**带 `Window`；
//   返回值只用于让工作台把新面板挂进 dock，失败时给出可直接展示的中文原因。
// - `panel(key)` 每帧调用一次，返回的闭包捕获的是**实体句柄**（不是每帧重建视图）：
//   调用方只能 `update` + `into_any_element`，不得在闭包里 new 一个视图。
// - `documents()` 只读快照（标题 / 脏标 / 只读标），供 tab 条与状态栏；不得在里面做 I/O。

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use gpui_kit::component::dock::DockArea;
use gpui_kit::{AnyElement, App, Context, Entity, EventEmitter, Window};

/// 文档钥匙：工作台侧的不透明标识。
///
/// 只做「同一个 / 不同一个」的比较与展示，不解析内容。编辑器侧用自己的文档号填充，
/// 工作台**不得**把它当路径或数据库 id 使用。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocKey(String);

impl DocKey {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 新建文档的三种语义（工作台自己的枚举，值对齐持久化键）。
///
/// 为什么不用字符串：新建菜单只有这三档（新建查询 / 新建笔记 / 新建文件），
/// 拼错的键在旧实现里会被静默当成 SQL；枚举把"只有这三种"写进类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DocPreset {
    /// SQL 脚本（带连接 + 结果）
    Sql,
    /// 分析笔记（单元序列）
    Analysis,
    /// 通用文本（按扩展名 / 内容判语言）
    Text,
}

impl DocPreset {
    /// 菜单顺序（= 模式指示器顺序）
    pub const ALL: [Self; 3] = [Self::Sql, Self::Analysis, Self::Text];

    /// 持久化键（与编辑器内部的 `Preset::key` 同值，便于排障对齐）
    pub fn key(self) -> &'static str {
        match self {
            Self::Sql => "sql",
            Self::Analysis => "analysis",
            Self::Text => "text",
        }
    }

    /// 按持久化键查；认不出来给 `None`（不静默充当 SQL）
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.key() == key)
    }

    /// 另存为对话框的默认文件名（未命名文档没有路径，只能给一个）。
    ///
    /// 值与编辑器 `Preset::default_file_name` 同（`未命名.sql` / `未命名.rdsnote` /
    /// `未命名.txt`）：宿主侧要弹系统对话框，而对话框在弹之前就需要这个名字。
    pub fn default_file_name(self) -> &'static str {
        match self {
            Self::Sql => "未命名.sql",
            Self::Analysis => "未命名.rdsnote",
            Self::Text => "未命名.txt",
        }
    }
}

/// 文件档位（按打开时的字节数判定一次，之后不再变）。
///
/// 工作台不依赖 `editor_model`（门禁 ②），所以两侧各一份枚举；`crates/app` 的适配层
/// 做唯一翻译（`face_tier`）。语义与 `editor_model::limits::FileTier` 逐档一致：
/// `Large` = 关重能力，`Huge` = 只读且**内容没加载**。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DocTier {
    /// 常规：全功能
    #[default]
    Normal,
    /// 大文件：关掉每次按键都要重算的能力
    Large,
    /// 超大文件：只读打开，内容不进编辑会话
    Huge,
}

impl DocTier {
    /// 状态栏 / 提示卡用的档位名
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "常规",
            Self::Large => "大文件",
            Self::Huge => "超大文件",
        }
    }

    /// 只读打开（超大文件：内容没加载，也存不回去）
    pub fn read_only(self) -> bool {
        matches!(self, Self::Huge)
    }

    /// 这一档还能不能算打字期诊断（`Large` 起就不算——全文重扫，每键必算）
    pub fn accepts_diagnostics(self) -> bool {
        matches!(self, Self::Normal)
    }
}

/// 保存失败的原因（接缝值，不是裸字符串）。
///
/// 为什么分类而不只给一句文案：**写盘失败**值得"重试 / 另存为"，只读与无落点问一遍也
/// 不会有不同结果，调用方要据此决定弹不弹二次确认；文案由实现方给完整句，调用方**不得**
/// 再加"保存失败："之类前缀（两处都在说同一件事）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveProblem {
    /// 文档是只读的（含超大文件未加载内容）：不是磁盘问题
    ReadOnly(String),
    /// 没有落点（未命名 / 新建查询）：调用方本该先走另存为
    NoPath(String),
    /// 写盘失败（占用 / 权限 / 磁盘满）：值得重试，也值得换个落点
    Write(String),
    /// 其余（钥匙不认识 / 面板不在 / 写后登记失败）：如实给原因，重试不解决
    Other(String),
}

impl SaveProblem {
    /// 是否值得给"重试 / 另存为"（只有写盘失败）
    pub fn is_write_failure(&self) -> bool {
        matches!(self, Self::Write(_))
    }

    /// 完整展示句（实现方给的原文，调用方直接上屏）
    pub fn reason(&self) -> &str {
        match self {
            Self::ReadOnly(text) | Self::NoPath(text) | Self::Write(text) | Self::Other(text) => {
                text
            }
        }
    }
}

impl std::fmt::Display for SaveProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason())
    }
}

/// 一份文档在 tab 条 / 状态栏上需要的全部信息（只读快照）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentFace {
    pub key: DocKey,
    /// 展示标题（已由编辑器侧定好：文件名或「未命名 N」）。
    pub title: String,
    /// 这份文档的形态（新建 / 复用判据：只有同形态的空未命名文档才允许复用）
    pub preset: DocPreset,
    /// 这份文档还没有落点（新建查询 / 新建笔记）。
    ///
    /// 为什么要在面上带一位：项目切换的「未保存草稿拦截」只认未命名文档（有路径的是
    /// 真实文件，不该被碰）；工作台不读编辑器文档字段，只能由这一位区分。
    pub untitled: bool,
    /// 控制台档（`open_console` 开出、`另存为` 之后退役）：**不可保存**的临时文档。
    ///
    /// 语义四条，全部由工作台按这一位分支（接缝不替它判）：
    /// ① 关闭即丢弃——不问三态确认；② `Ctrl+S` 只能走另存为（与未命名同一条路）；
    /// ③ 不进会话库（下次启动不恢复）；④ 项目切换不收进项目根，也不列进草稿清单。
    ///
    /// 为什么是文档面上的位而不是新预设：控制台的文本形态与「新建查询」完全一样，
    /// 差别只在保存与关闭两处的寿命，写成预设会把它复制成第二套编辑器。
    pub transient: bool,
    /// 绑定连接（状态栏 / 「打开」复用判据）；`None` = 跟随当前活动连接
    pub connection: Option<String>,
    /// 落点绝对路径（未命名文档为 `None`）。
    ///
    /// 为什么面上要有：另存为要拿"当前路径"定默认目录 / 文件名；工作台不读编辑器文档字段。
    pub path: Option<String>,
    pub dirty: bool,
    /// 这份文档当前是否还有在飞执行或已排程的批量 / 逐格任务（关闭前要先确认取消）。
    ///
    /// 权威判据在 app 网关（在飞句柄表 + 批量 / 逐格排程队列），工作台只读本快照、
    /// 不自行推断；`false` = 关 Tab 时没有需要先处理的执行。
    pub executing: bool,
    pub read_only: bool,
    /// 文件档位（打开那一刻判定的结论；新建 / 查询文档恒 `Normal`）
    pub tier: DocTier,
    /// 档位原因（`None` = 不必说）。文案由适配层从模型翻好，工作台只负责摆出来。
    pub notice: Option<String>,
}

/// 一次**文件**打开的回执：钥匙 + 这次是不是只做了"激活已开文档"。
///
/// 为什么要这一位：打开路径上有一次性副作用（草稿的预选连接只对**新建**文档生效，
/// 否则会覆盖用户在同路径文档里手改过的绑定），工作台必须知道这次到底是新建还是复用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenedDoc {
    pub key: DocKey,
    /// `true` = 同路径文档已经在编辑器里，本次只激活、没重读文件（内容不会被冲掉）。
    pub activated: bool,
}

/// 单个文档面板的挂载闭包：捕获实体句柄，调用时只做 update + into_any_element。
pub type PanelFactory = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// 工作台对编辑器的全部需求（闭合后 workbench 不再需要旧 `editor` crate）。
///
/// 只列工作台**自己发起**的动作；编辑器内部行为（执行、补全、结果集、历史）不经过这里——
/// 那是编辑器 crate 内部的事，工作台不参与。
pub trait EditorGateway {
    /// 当前打开的全部文档（tab 条顺序即返回顺序）。
    fn documents(&self) -> Vec<DocumentFace>;

    /// 当前活动文档（没有文档时为 `None`）。
    fn active(&self) -> Option<DocKey>;

    /// 某份文档的当前文本（未打开 / 钥匙不认识 → `None`）。
    ///
    /// 用途只有"宿主要用这份文字做别的事"（项目切换时把未落盘的草稿收进项目根）。
    /// 编辑器自己的渲染、执行、保存都在实现方内部读，不经过这里；所以这里给的是
    /// **一份拷贝**而不是借用——工作台拿到之后就不再回写（回写走 [`Self::append_sql`] 等）。
    fn content(&self, key: &DocKey, cx: &App) -> Option<String>;

    /// 取某个文档的面板挂载闭包；钥匙不认识时返回 `None`（工作台据此不建 tab）。
    ///
    /// 只给"内容元素"，**不注册进 Dock**：Dock 要的是 `PanelHandle`（标签名 / 脏点 / zoom
    /// 入口都在那一层），而面板类型只有 `rds-app` 认识。要真正挂上，用 [`Self::mount`]。
    fn panel(&self, key: &DocKey) -> Option<PanelFactory>;

    /// 把某个文档的面板挂进中央 Dock（`DockPlacement::Center`，多 tab 合并到同一组）。
    ///
    /// **幂等 + 置前**：已经把这份挂上了，就只切到它（`DockArea::select_panel`），不再建第二个
    /// tab。这样工作台不需要"有没有挂过"的账本——直接每次都叫 `mount`，语义是"让它在前台"。
    ///
    /// 为什么是工作台传 `area` 而不是实现方自己记：`DockArea` 是宿主状态，工作台本来就是
    /// 它的属主；实现方只负责"把实体包成 `PanelHandle` 并注册"这一步（那一步需要面板的具体
    /// 类型，工作台不认得——门禁 ② 之四）。`Err(原因)` = 面板还没建好／钥匙不认识。
    fn mount(
        &self,
        key: &DocKey,
        area: &Entity<DockArea>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), String>;

    /// 新建一份未命名文档（新建查询 / 新建笔记 / 新建文件三条菜单共用）。
    ///
    /// `conn` = 要绑定的连接 id（新建查询会带上当前选中的连接；其它形态忽略）。
    /// 失败原因必须是可直接展示的中文。
    fn open_untitled(
        &self,
        preset: DocPreset,
        conn: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<DocKey, String>;

    /// 新建一份**控制台**：与 [`Self::open_untitled`] 同一个文本形态，但寿命不同——
    /// 没有落点、`Ctrl+S` 只能另存为、关闭即丢弃（不问「保存 / 不保存 / 取消」）、
    /// 不进会话库、项目切换不收成草稿。面里以 [`DocumentFace::transient`] 标识。
    ///
    /// 为什么不复用 `open_untitled` 加参数：那一口的三个调用方（新建查询 / 新建笔记 /
    /// 新建文件）都要长期保存，默认必须是「可保存」；控制台是唯一例外，单开一口更不容易误用。
    fn open_console(
        &self,
        preset: DocPreset,
        conn: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<DocKey, String>;

    /// 打开一条查询：`sql` 为空 = 新建空文档；`run` = 打开后立即执行；
    /// `conn` = 要绑定的连接 id（`None` = 未绑定，文档只读）。
    ///
    /// 失败原因必须是可直接展示的中文（不返回错误类型：工作台不解释错误码）。
    fn open_query(
        &self,
        sql: &str,
        run: bool,
        conn: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<DocKey, String>;

    /// 打开一个文件（同路径已在编辑器里时由实现方负责只激活、不重读）。
    ///
    /// `read_only` 是「项目只读」这类外部约束；文件自身能否编辑不在这里判断。
    /// `conn` 是打开时就该预选的连接（草稿带绑定 / 发起方判定）；`None` = 不绑定，文档只读。
    /// 已打开的同路径文档**不**改绑：连接归已开的这份文档说了算。
    fn open_file(
        &self,
        path: &Path,
        read_only: bool,
        conn: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<OpenedDoc, String>;

    /// 往*指定*文档尾部追加一段 SQL（导航拖拽 / 「生成 SQL」共用）。
    ///
    /// 为什么要带 key：工作台可能往**非活动**文档追加（拖拽目标是导航侧选中的连接对应的
    /// 那份查询），只按"当前活动"写会落到用户正在看的那份上。需要窗口是因为实现方要写
    /// 编辑内核（文本变更走窗口回调）。
    fn append_sql(&self, key: &DocKey, snippet: &str, window: &mut Window, cx: &mut App);

    /// 切到某个文档（tab 点击 / Quick Open 命中）：只切"活动文档"指针，不动 Dock。
    ///
    /// Dock 的前台位置由 [`Self::mount`] 保证（它幂等且置前）；单独 `focus` 用于
    /// "已经挂好、只想让执行 / 状态栏认它"的场合。
    fn focus(&self, key: &DocKey, cx: &mut App);

    /// 把某个文档的光标落到第 `line` 行第 `column` 列（**0 起**），并把该行滚进视口。
    ///
    /// 用途：搜索结果「打开并跳到第 N 行」、草稿书签、跳行命令。行列换算与滚动都是编辑器
    /// 内核的事（工作台不自己算行高），所以这里只传目标行列。
    /// `Err(原因)` = 面板还没建好／钥匙不认识。
    fn reveal(
        &self,
        key: &DocKey,
        line: usize,
        column: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), String>;

    /// 另存为：把这份文档的当前文本写到 `path`。
    ///
    /// 路径由调用方用**宿主自己的文件对话框**选好（`App::prompt_for_new_path`），接缝不负责发问；
    /// 成功后文档路径 / 标题跟着换，`DocumentId` 不变（结果集 / 书签继续有效）。
    /// `Err` 的分类见 [`SaveProblem`]：`Write` 才值得二次确认（重试 / 换个落点）。
    fn save_as(&self, key: &DocKey, path: &Path, cx: &mut App) -> Result<(), SaveProblem>;

    /// 普通保存（`ctrl-s`）：写回文档当前路径，不换路径也不换标题。
    ///
    /// 成功返回落盘路径（供状态栏提示与"已保存"回声）；`Err(NoPath)` 那一类说的是"这份文档
    /// 还没有落点"，调用方应改走 [`Self::save_as`]，而不是把它当失败丢掉。
    fn save(&self, key: &DocKey, cx: &mut App) -> Result<std::path::PathBuf, SaveProblem>;

    /// 用磁盘当前内容替换缓冲区并清脏（草稿箱冲突消解里的「照磁盘重载」）。
    ///
    /// 为什么需要窗口：实现方要把整篇文本写进编辑内核，内核的写口要窗口上下文。
    /// `Err(原因)` = 文档没打开 / 未命名草稿没有磁盘落点 / 读盘失败（文件已删 / 编码认不出）。
    fn reload(&self, key: &DocKey, window: &mut Window, cx: &mut App) -> Result<(), String>;

    /// 关闭某个文档（宿主三态确认后的「保存并关闭 / 直接关闭」到这里）。
    ///
    /// 实现方负责两件事：**把面板从 Dock 摘掉**（只有它认得面板的 `PanelId`），再清掉文档。
    /// `Err(原因)` = 有未保存改动（此时宿主应当先问；**不静默丢**），工作台据此不关 tab、
    /// 把原因显示出来。
    fn close(&self, key: &DocKey, window: &mut Window, cx: &mut App) -> Result<(), String>;

    /// 丢弃改动并关闭（三态确认里用户选了「不保存」）。
    ///
    /// 与 [`Self::close`] 只差一条：**不看脏标**。两个口分开而不是给 `close` 加布尔，
    /// 是为了让"丢数据"这个动作在调用点显式可见。
    fn discard(&self, key: &DocKey, window: &mut Window, cx: &mut App) -> Result<(), String>;

    /// 请求取消某份文档当前在飞 / 已排程的执行（关闭确认里「取消并关闭」时调用）。
    ///
    /// 返回 `true` = 取消请求已被受理（含排程队列已停）；`false` = 没有在跑的执行或后端不受理。
    /// 取消是异步请求，不保证源库查询立即停止；后端不受理时由实现方给出如实提示，调用方不阻断关闭。
    fn cancel_execution(&self, key: &DocKey, cx: &mut App) -> bool;

    /// 取某份文档的信号座（工作台订阅这一份，而不是订阅编辑器自己的事件）。
    ///
    /// 为什么不让工作台直接订阅编辑器：`EditorView` 的类型只在上游 crate 里可见
    /// （门禁 ② 之三不许工作台 import）。实现方在内部把 `EditorViewEvent` 翻成
    /// [`EditorSignal`] 推进这个座里，工作台只认座位类型。
    ///
    /// 惰性建立：第一次调用时创建并接上上游订阅；文档不存在（没有面板）时返回 `None`。
    /// 同一个 key 反复调用返回同一个实体（工作台可能在多处订阅，不得造第二个座）。
    fn signals(&self, key: &DocKey, cx: &mut App) -> Option<Entity<EditorSignalSeat>>;

    /// 把这次打开的全部文档的会话落库（窗口退出 / 切项目前的兜底）。
    ///
    /// 为什么由实现方读写库、工作台只喊一声：会话的"值不值得存"（空文档 / 未命名 / 默认布局）
    /// 是编辑器语义，库表形状也是编辑器侧定的；工作台一旦自己筛，就会与编辑器出现两套判据。
    /// 返回**真正写进去的条数**；`Err(原因)` = 会话库不可用（全局库未就绪 / 读表失败），
    /// 调用方只记日志、不拦用户关窗。
    fn save_sessions(&self, cx: &App) -> Result<usize, String>;

    /// 恢复上次的会话：读库 → 逐份打开 → 还原内容 / 光标 / 选区 / 缩进 / schema / 工具栏。
    ///
    /// 返回**本次真正打开的顺序**：最早编辑的先开、最近编辑的最后。调用方据此按序挂 tab，
    /// 并聚焦最后一份——顺序是宿主的呈现决定，所以实现方只按库的倒序取反，不自己定 tab 焦点。
    ///
    /// 单份失败（文件已被删 / 写不进去）只跳过并记日志，不让整批失败；只有"库里什么都读不到"
    /// 才返回 `Err`。恢复期间**不许**触发侧栏副作用（联邦通道的首切展开是"用户手动切"才有的，
    /// 恢复只把状态摆回去）。
    ///
    /// `project_root`：只恢复**属于当前项目**的会话。会话库是全局表（`editor_contexts`
    /// 不分项目），不过滤会把别的项目上次留下的标签开进来；传 `None` 表示不做项目过滤。
    fn restore_sessions(
        &self,
        project_root: Option<&Path>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Vec<DocKey>, String>;

    /// 取走「自上次以来执行成功」的文档（一次取清空；未装配 = 空）。
    ///
    /// 为什么是"拉"而不是"推"：消费方是工作台的每秒泵（`services::scratchpad_meta`，
    /// 写草稿元数据），它不在信号座的订阅者里——订阅是按文档建的，而这个消费方关心的是
    /// "这一秒里哪些文档跑成功了"这一批。只交出 `DocKey`：路径与连接由消费方从
    /// `documents()` 取，工作台仍然不认识执行细节（结果 / 行数 / 耗时一概不经过这里）。
    ///
    /// 语义口径与旧 `EditorShared::drain_exec_receipts` 的「成功」一致：错误与取消不算，
    /// 落表 / 写回 / 流 / 富输出 / 提示算。重复执行同一份文档只出现一次（同一拍里）。
    fn take_exec_receipts(&self) -> Vec<DocKey>;

    /// 重新算一次**当前活动文档**的诊断（波浪线 + 状态栏摘要）。
    ///
    /// 为什么是一条"算一次"的触发口，而不是"取一批诊断"的读口：诊断的判据在内核
    /// `rds_sql` + `editor_services`，呈现落在编辑器面板上，两者都只在 app 侧可见
    /// （门禁 ② 不许工作台 import 编辑器 crate）；工作台只提供"每秒一拍"的时钟。
    /// 类型与数据一概不经过接缝，工作台也就永远不需要认识"诊断"长什么样。
    ///
    /// 口径（对齐旧 `editor_catalog::pump`）：
    /// - 只算活动文档（非活动文档保留上一次的结果，最多旧 1s）；
    /// - 目录没载好 / 未绑连接时不报语义诊断（词法层照算，那一层不需要目录）；
    /// - 实现方必须按"文本指纹 + 目录代际"跳过重复计算：1s 一拍不能变成每秒全量解析。
    fn refresh_diagnostics(&self, cx: &mut App);

    /// 回到宿主，把**项目锁 / 连接策略的变化**推给已打开的文档（正文只读位与状态栏徽标一起走）。
    ///
    /// 为什么要有这一条：文档的只读锁是四维合一的判据（`model::readonly::ReadOnly`），
    /// 而其中"项目只读模式"这一维**不由文档决定**——项目可能在文档打开之后被锁上
    /// （另一实例占用、切到只读项目），也可能在文档还开着时被解锁（关闭项目）。
    /// 打开那一刻的快照不足以兑现"只读文档键盘输入无效"：解锁后正文仍打不了字，
    /// 或者加锁后正文还能敲（保存时才被拒）。
    ///
    /// 调用时机由宿主定（它才知道项目开了 / 关了），语义是"重读一遍全部已打开文档的锁"；
    /// 实现方必须**逐次现读**、没有变化就不重绘。工作台不认识锁的维度，只喊这一声。
    fn refresh_locks(&self, cx: &mut App);
}

/// 编辑器发给宿主的信号：旧 `EditorHostEvent` 的三条语义，换成不依赖编辑器类型的形态。
///
/// 每条都带 `DocKey`（工作台不解释内容，只用来判断"是哪份文档"）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorSignal {
    /// 文档状态变了（内容 / 连接 / schema / 通道 / 事务 / 执行态 / 消息任一）
    StatusChanged(DocKey),
    /// 首次切到联邦通道（宿主据此把数据对象面板展开一次）
    FederatedChannelActivated(DocKey),
    /// 执行失败（宿主据此弹全局错误通知）
    ExecutionFailed { document: DocKey, reason: String },
}

/// 信号座：一份文档的事件中转站。
///
/// 工作台建订阅、实现方往里推（[`EditorSignalSeat::push`]）。为什么要有这一层：
/// 上游只能 `emit` 自己的事件类型，而工作台不认得那个类型；座是**两边都认**的第三处，
/// 只搬语义、不做判断（要不要开右栏 / 要不要弹通知都由订阅方决定）。
pub struct EditorSignalSeat {
    /// 已推过但还没被订阅方取走的信号（测试与诊断用；正常路径靠 `emit` 通知）
    pending: Vec<EditorSignal>,
}

impl Default for EditorSignalSeat {
    fn default() -> Self {
        Self::new()
    }
}

impl EditorSignalSeat {
    pub fn new() -> Self {
        Self {
            pending: Vec::new(),
        }
    }

    /// 还没取走的信号（只读）
    pub fn pending(&self) -> &[EditorSignal] {
        &self.pending
    }

    /// 取走全部信号（订阅方若要按批处理，可取一次再分配；单条也保留在 [`Self::pending`]）
    pub fn take(&mut self) -> Vec<EditorSignal> {
        std::mem::take(&mut self.pending)
    }

    /// 实现方专用：记一条信号并通知订阅方。
    ///
    /// 记 `pending` 是为了可测（订阅回调由 gpui 派发，测试里可以不等帧直接读）；
    /// 只 `emit` 不 `notify` 是因为座本身不渲染——"我变了"由订阅方在自己的实体上刷新。
    pub fn push(&mut self, signal: EditorSignal, cx: &mut Context<Self>) {
        self.pending.push(signal.clone());
        cx.emit(signal);
    }
}

impl EventEmitter<EditorSignal> for EditorSignalSeat {}

/// 插座：`Shared` 里的一个槽位，装配期由 `rds-app` 放入实现。
///
/// 与 `Shared::editor_bridge`（连接对话框的两个闭包）同一手法：工作台不持有实现类型，
/// 只持有 `Rc<dyn EditorGateway>`；未装时全部动作静默为空（面板显示空态）。
pub type GatewaySlot = Rc<RefCell<Option<Rc<dyn EditorGateway>>>>;

/// 空插座。
pub fn slot() -> GatewaySlot {
    Rc::new(RefCell::new(None))
}

/// 从插座取实现（克隆 `Rc`，调用期间不长期借用 `RefCell`）。
pub fn gateway(slot: &GatewaySlot) -> Option<Rc<dyn EditorGateway>> {
    slot.borrow().clone()
}

/// 文档命令口：面板把「宿主类」文档命令（`doc.open` / `doc.save-as` / `doc.save` /
/// `panel.close`）交上来时，**由工作台落地**——它们要弹系统文件对话框、要判「当前是哪份
/// 文档」、要走未保存三态确认，这些判断都只属于工作台。
///
/// 为什么用"命令标签字符串"而不是动作类型：动作类型（`editor_ui::commands::*`）只在上游
/// 声明，工作台不许 import 编辑器 crate（门禁 ② 之三）。标签是 `HostCommand` 里本来就有的
/// 那一份字符串，两边都认，传字符串既不破门禁也不用再造一套映射。
pub type DocCommandPort = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;

/// 文档命令口的插座（工作台在装配期放实现，`rds-app` 的命令出口按需取用）。
pub type DocCommandSlot = Rc<RefCell<Option<DocCommandPort>>>;

/// 空插座。
pub fn doc_slot() -> DocCommandSlot {
    Rc::new(RefCell::new(None))
}

/// 从插座取文档命令口（克隆 `Rc`，调用期间不长期借用 `RefCell`）。
pub fn doc_commands(slot: &DocCommandSlot) -> Option<DocCommandPort> {
    slot.borrow().clone()
}

/// Dock 文档标签 ✕ 的关闭请求口：**带明确文档 key**。
///
/// 与只关「当前活动文档」的 `panel.close` 命令不同：点标签 ✕ 时按钮会 `stop_propagation`，
/// 该标签未必被激活，因此必须把被关文档的 key 显式带上来。工作台落地完整关闭闸门
/// （执行中 → 事务 → 脏文档三态，见 `WorkbenchView::close_editor_document`）。
pub type DocumentClosePort = Rc<dyn Fn(DocKey, &mut Window, &mut App)>;

/// 文档关闭口的插座（工作台首帧注入实现，`rds-app` 的面板按需读取，后装先见）。
pub type DocumentCloseSlot = Rc<RefCell<Option<DocumentClosePort>>>;

/// 空的文档关闭口插座。
pub fn document_close_slot() -> DocumentCloseSlot {
    Rc::new(RefCell::new(None))
}

/// 从插座取文档关闭口（克隆 `Rc`，调用期间不长期借用 `RefCell`）。
pub fn document_close(slot: &DocumentCloseSlot) -> Option<DocumentClosePort> {
    slot.borrow().clone()
}

/// 结果区「导出选路径」口：建议文件名（不含扩展名）+ 扩展名 → 用户选定的绝对路径。
///
/// 为什么在工作台：导出要弹系统文件对话框（`rfd`），而 `rds-app` 的结果区不认识
/// 对话框；两者的分叉点与 `doc.save-as` 同一条——凡是"系统层面问用户"的都留在工作台。
/// `None` = 用户取消（不是错误，不弹提示，与另存为同口径）。
pub type ExportPathPort =
    Rc<dyn Fn(&str, &str, &mut Window, &mut App) -> Option<std::path::PathBuf>>;

/// 导出选路径口的插座。
pub type ExportPathSlot = Rc<RefCell<Option<ExportPathPort>>>;

/// 空插座。
pub fn export_path_slot() -> ExportPathSlot {
    Rc::new(RefCell::new(None))
}

/// 从插座取导出选路径口（克隆 `Rc`，调用期间不长期借用 `RefCell`）。
pub fn export_path(slot: &ExportPathSlot) -> Option<ExportPathPort> {
    slot.borrow().clone()
}

/// 结果区「导出到目录」口：建议子目录名 → 用户选定的绝对目录。
///
/// 与 [`ExportPathPort`] 分开：文件与目录是两种系统对话框（`save_file` / `pick_folder`），
/// 合成一个口得靠额外参数区分、调用方还得记得传；分开后缺哪个就报哪个。
/// 什么时候用目录：`COPY` 带 `PARTITION_BY` / `PER_THREAD_OUTPUT` / `FILENAME_PATTERN`
/// 这类选项时（多文件写进一个目录），单文件导出仍走 [`ExportPathPort`]。
/// `None` = 用户取消（不是错误，不弹提示）。
pub type ExportDirPort = Rc<dyn Fn(&str, &mut Window, &mut App) -> Option<std::path::PathBuf>>;

/// 导出选目录口的插座。
pub type ExportDirSlot = Rc<RefCell<Option<ExportDirPort>>>;

/// 空插座。
pub fn export_dir_slot() -> ExportDirSlot {
    Rc::new(RefCell::new(None))
}

/// 从插座取导出选目录口（克隆 `Rc`，调用期间不长期借用 `RefCell`）。
pub fn export_dir(slot: &ExportDirSlot) -> Option<ExportDirPort> {
    slot.borrow().clone()
}

/// 结果区「进入分析引擎」口：把结果配方和同步表种子，或命名确认后执行的后台物化作业，
/// 交给工作台开窗。
///
/// 为什么窗口在工作台：两档去处里「临时表」要写 `analysis_table_sources` 记录、
/// 落地后还要刷数据对象面板——这些事实都长在面板那一侧；结果区只剩「把料递上去」。
/// 传的 `EngineTableAsk` 只有数据（表名 / 配方 / seed），没有 UI 类型，不破门禁 ②。
pub type EngineTablePort =
    Rc<dyn Fn(crate::components::engine_table_dialog::EngineTableAsk, &mut Window, &mut App)>;

/// 进入分析引擎口的插座。
pub type EngineTableSlot = Rc<RefCell<Option<EngineTablePort>>>;

/// 空插座。
pub fn engine_table_slot() -> EngineTableSlot {
    Rc::new(RefCell::new(None))
}

/// 从插座取进入分析引擎口（克隆 `Rc`，调用期间不长期借用 `RefCell`）。
pub fn engine_table(slot: &EngineTableSlot) -> Option<EngineTablePort> {
    slot.borrow().clone()
}

/// 结果集洞察交给工作台的来源种子。
///
/// - [`InsightResultSetSeed::ReadyTable`]：结果已经在本地 DuckDB 表中（内存 / spill 完整结果）；
/// - [`InsightResultSetSeed::SourceQuery`]：源库结果尚未抓完，携带文档会话回到源库续取，
///   不在打开洞察探查窗前同步拉全量数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InsightResultSetSeed {
    /// 已存在的本地 DuckDB 表（裸表名）与展示名。
    ReadyTable {
        table: String,
        label: String,
    },
    /// 需要复用编辑器会话执行的源查询。
    SourceQuery {
        conn_id: String,
        sql: String,
        label: String,
        session_id: String,
        schema: Option<String>,
    },
}

/// 结果区「整表洞察」口：把本地表或可续取源查询交给工作台打开洞察探查链。
///
/// 与 [`EngineTablePort`] 分开：洞察不弹用户表命名 / 持久化对话框，也不应在数据对象面板中
/// 注册成普通用户表；工作台只负责构造洞察取样来源并打开洞察面板。
pub type InsightResultSetPort =
    Rc<dyn Fn(InsightResultSetSeed, &mut Window, &mut App)>;

/// 整表洞察口插座。
pub type InsightResultSetSlot = Rc<RefCell<Option<InsightResultSetPort>>>;

/// 空插座。
pub fn insight_result_set_slot() -> InsightResultSetSlot {
    Rc::new(RefCell::new(None))
}

/// 从插座取整表洞察口。
pub fn insight_result_set(slot: &InsightResultSetSlot) -> Option<InsightResultSetPort> {
    slot.borrow().clone()
}

/// 结果区「导航定位」口：把引擎对象在导航树里定位出来（DBeaver `refs_open_target` 的等价物）。
///
/// 为什么不在编辑器端口七槽里：它只服务结果集引用页的一个按钮，读者不在
/// 编辑器契约上；`engine::ObjectRef` 是两边都认的类型，不破门禁 ②。
pub type RevealObjectPort = Rc<dyn Fn(engine::ObjectRef)>;

/// 导航定位口的插座。
pub type RevealObjectSlot = Rc<RefCell<Option<RevealObjectPort>>>;

/// 空插座。
pub fn reveal_object_slot() -> RevealObjectSlot {
    Rc::new(RefCell::new(None))
}

/// 从插座取导航定位口（克隆 `Rc`，调用期间不长期借用 `RefCell`）。
pub fn reveal_object(slot: &RevealObjectSlot) -> Option<RevealObjectPort> {
    slot.borrow().clone()
}

/// 结果集样式偏好的重应用口：设置页改了结果集偏好之后，让**已经上屏**的结果面板
/// 立刻重读并重绘（M7 F-1「结果集即时换样式」）。
///
/// 为什么两端都要这个口：改值的是设置窗口，它只认 `on_settings_changed`
/// （`settings::SettingsHost`）；而持有结果面板实体的在 `rds-app`（门禁 ② 之三：
/// 工作台不依赖任何 editor crate）。两边唯一都认的形状就是这个 `Rc<dyn Fn(&mut App)>`
/// ——工作台在设置变更回调里调它，实现方（`rds-app`）在里面遍历已开的结果区宿主。
///
/// 为什么不带 `&mut Window`：重灌的是面板字段 + `cx.notify()`，下一帧自己重绘。
/// 借设置窗口的 `Window` 去刷别的窗口里的面板是错的（拿错窗口的渲染上下文）。
///
/// `None` = 未装配：设置改动照旧落盘，只是要重开文档才看到新样式（如实退化，不假装生效）。
pub type ResultStylePort = Rc<dyn Fn(&mut App)>;

/// 结果集样式重应用口的插座。
pub type ResultStyleSlot = Rc<RefCell<Option<ResultStylePort>>>;

/// 空插座。
pub fn result_style_slot() -> ResultStyleSlot {
    Rc::new(RefCell::new(None))
}

/// 从插座取重应用口（克隆 `Rc`，调用期间不长期借用 `RefCell`）。
pub fn result_style(slot: &ResultStyleSlot) -> Option<ResultStylePort> {
    slot.borrow().clone()
}

/// 编辑器书签 gutter 两档（悬停说明 / 常显书签列）的重应用口。
///
/// 与 [`ResultStylePort`] 同形同因：改值的是设置窗口（只认 `on_settings_changed`），
/// 持有编辑器视图实体的是 `rds-app`，工作台不依赖 editor crate——两边唯一都认的形状
/// 就是 `Rc<dyn Fn(&mut App)>`。`None` = 未装配：改动照旧落盘，重开文档才看到新档位。
pub type BookmarkOptionsPort = Rc<dyn Fn(&mut App)>;

/// 书签两档重应用口的插座。
pub type BookmarkOptionsSlot = Rc<RefCell<Option<BookmarkOptionsPort>>>;

/// 空插座。
pub fn bookmark_options_slot() -> BookmarkOptionsSlot {
    Rc::new(RefCell::new(None))
}

/// 从插座取重应用口（克隆 `Rc`，调用期间不长期借用 `RefCell`）。
pub fn bookmark_options(slot: &BookmarkOptionsSlot) -> Option<BookmarkOptionsPort> {
    slot.borrow().clone()
}

/// 文档元数据检查器：绝对路径 + 当前项目根（`None` = 项目外）→ 属性面板要画的分组
/// （空 vec = 这份文件没有文档级元数据）。
///
/// 为什么是独立插座、不作为 `EditorGateway` 的方法：属性面板在**编辑区之外**（草稿箱右键），
/// 而且文档可能还没打开（编辑区里没有这个 `DocKey`），拿不到 `documents()` 里的对应项；
/// 元数据按**路径**定位才是对的语义。实现方是 `rds-app`（只有它认识 `editor_model` 的两层元数据
/// 与 `WorkbenchMeta` 的读写口径），工作台只当"一段可调用的读取器"，不 import 编辑器 crate。
///
/// 项目根为什么**当参数传**而不是让实现方持有 `Shared`：插座挂在 `Shared` 上，
/// 检查器再持一个 `Shared` 克隆就成了 `Shared → 槽 → 检查器 → Shared` 的 Rc 环（永不释放）。
pub type MetaInspector =
    Rc<dyn Fn(&std::path::Path, Option<&std::path::Path>) -> Vec<shared::doc_meta_view::MetaGroup>>;

/// 检查器插座（与 [`GatewaySlot`] 同手法：未装配时读方拿到空 vec）。
pub type MetaInspectorSlot = Rc<RefCell<Option<MetaInspector>>>;

/// 空检查器插座。
pub fn meta_slot() -> MetaInspectorSlot {
    Rc::new(RefCell::new(None))
}

/// 历史重放口：把一条历史记录开进编辑器（`(sql, 当时的连接 id)`；`None` = 跟随当前连接）。
///
/// 为什么只传两个字符串：`HistoryItem` 是编辑器侧的形状（`editor_model::history`），
/// 工作台不许 import 编辑器 crate（门禁 ② 之三）。重放需要的只有「SQL 原文 + 当时绑定的
/// 连接」两样，都是纯字符串——形状留在编辑器侧，工作台只递最少的原料。
pub type HistoryReplay = Rc<dyn Fn(&str, Option<&str>, &mut App)>;

/// 历史面板的挂载闭包：工作台只摆位，面板实体归 `rds-app`（只有它认识 `editor_ui`）。
///
/// 与 [`PanelFactory`] 同一手法（闭包内 `cx.new` 一次、之后复用句柄），多一个入参：
/// 重放口是**每次渲染才有的**（它要调 `Shared` 上的动作，而 `Shared` 是工作台状态），
/// 所以由工作台按帧递给工厂,工厂只在首次建面板时收下。
pub type HistoryPanelFactory = Rc<dyn Fn(HistoryReplay, &mut Window, &mut App) -> AnyElement>;

/// 历史面板工厂插座（未装配时右栏给空态，不 panic）。
pub type HistoryPanelSlot = Rc<RefCell<Option<HistoryPanelFactory>>>;

/// 空插座。
pub fn history_slot() -> HistoryPanelSlot {
    Rc::new(RefCell::new(None))
}

/// 从插座取工厂（克隆 `Rc`，调用期间不长期借用 `RefCell`）。
pub fn history_panel(slot: &HistoryPanelSlot) -> Option<HistoryPanelFactory> {
    slot.borrow().clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::Shared;
    use gpui_kit::AppContext as _;
    use std::collections::HashMap;

    /// 记录调用的假实现：工作台侧只验证「插座能装能取、动作原样转发」。
    struct FakeGateway {
        calls: RefCell<Vec<String>>,
        documents: Vec<DocumentFace>,
        seats: RefCell<HashMap<DocKey, Entity<EditorSignalSeat>>>,
        /// 待取走的执行成功回执（测试直接塞，验"取一次清空"）
        receipts: RefCell<Vec<DocKey>>,
    }

    impl FakeGateway {
        fn new(documents: Vec<DocumentFace>) -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                documents,
                seats: RefCell::new(HashMap::new()),
                receipts: RefCell::new(Vec::new()),
            }
        }

        fn log(&self, what: &str) {
            self.calls.borrow_mut().push(what.to_string());
        }
    }

    impl EditorGateway for FakeGateway {
        fn documents(&self) -> Vec<DocumentFace> {
            self.documents.clone()
        }

        fn active(&self) -> Option<DocKey> {
            self.documents.first().map(|face| face.key.clone())
        }

        /// 假实现不揣内容：只证明"这条口存在且按钥匙取"（真内容在 app 侧从视图读）
        fn content(&self, key: &DocKey, _cx: &App) -> Option<String> {
            self.documents
                .iter()
                .any(|face| &face.key == key)
                .then(|| format!("-- {}", key.as_str()))
        }

        fn panel(&self, key: &DocKey) -> Option<PanelFactory> {
            if !self.documents.iter().any(|face| &face.key == key) {
                return None;
            }
            self.log("panel");
            // 闭包内容由 app 侧的真实现填；这里只证明「拿得到闭包」，不构造元素
            Some(Rc::new(|_window, _cx| {
                unreachable!("socket 测试不调用面板闭包")
            }))
        }

        /// 假实现只记一次调用：真注册要面板具体类型，socket 层不该拿得到实体
        fn mount(
            &self,
            key: &DocKey,
            _area: &Entity<DockArea>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<(), String> {
            if !self.documents.iter().any(|face| &face.key == key) {
                return Err(format!("没有这份文档：{}", key.as_str()));
            }
            self.log(&format!("mount:{}", key.as_str()));
            Ok(())
        }

        fn open_untitled(
            &self,
            preset: DocPreset,
            conn: Option<&str>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<DocKey, String> {
            self.log(&format!(
                "open_untitled:{}:{}",
                preset.key(),
                conn.unwrap_or("<none>")
            ));
            Ok(DocKey::new("untitled-1"))
        }

        fn open_query(
            &self,
            sql: &str,
            run: bool,
            conn: Option<&str>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<DocKey, String> {
            self.log(&format!(
                "open_query:{sql}:{run}:{}",
                conn.unwrap_or("<none>")
            ));
            Ok(DocKey::new("doc-1"))
        }

        fn open_console(
            &self,
            preset: DocPreset,
            conn: Option<&str>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<DocKey, String> {
            self.log(&format!(
                "open_console:{}:{}",
                preset.key(),
                conn.unwrap_or("<none>")
            ));
            Ok(DocKey::new("console-1"))
        }

        fn open_file(
            &self,
            path: &Path,
            read_only: bool,
            conn: Option<&str>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<OpenedDoc, String> {
            self.log(&format!(
                "open_file:{}:{read_only}:{}",
                path.display(),
                conn.unwrap_or("<none>")
            ));
            Ok(OpenedDoc {
                key: DocKey::new("doc-2"),
                activated: false,
            })
        }

        fn append_sql(&self, key: &DocKey, snippet: &str, _window: &mut Window, _cx: &mut App) {
            self.log(&format!("append_sql:{}:{snippet}", key.as_str()));
        }

        fn focus(&self, key: &DocKey, _cx: &mut App) {
            self.log(&format!("focus:{}", key.as_str()));
        }

        fn reveal(
            &self,
            key: &DocKey,
            line: usize,
            column: usize,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<(), String> {
            if !self.documents.iter().any(|face| &face.key == key) {
                return Err(format!("没有这份文档：{}", key.as_str()));
            }
            self.log(&format!("reveal:{}:{line}:{column}", key.as_str()));
            Ok(())
        }

        fn save_as(&self, key: &DocKey, path: &Path, _cx: &mut App) -> Result<(), SaveProblem> {
            if !self.documents.iter().any(|face| &face.key == key) {
                return Err(SaveProblem::Other(format!(
                    "没有这份文档：{}",
                    key.as_str()
                )));
            }
            self.log(&format!("save_as:{}:{}", key.as_str(), path.display()));
            Ok(())
        }

        fn save(&self, key: &DocKey, _cx: &mut App) -> Result<std::path::PathBuf, SaveProblem> {
            if !self.documents.iter().any(|face| &face.key == key) {
                return Err(SaveProblem::Other(format!(
                    "没有这份文档：{}",
                    key.as_str()
                )));
            }
            self.log(&format!("save:{}", key.as_str()));
            Ok(std::path::PathBuf::from(format!("{}.sql", key.as_str())))
        }

        fn reload(&self, key: &DocKey, _window: &mut Window, _cx: &mut App) -> Result<(), String> {
            if !self.documents.iter().any(|face| &face.key == key) {
                return Err(format!("没有这份文档：{}", key.as_str()));
            }
            self.log(&format!("reload:{}", key.as_str()));
            Ok(())
        }

        fn close(&self, key: &DocKey, _window: &mut Window, _cx: &mut App) -> Result<(), String> {
            self.log(&format!("close:{}", key.as_str()));
            Ok(())
        }

        fn discard(&self, key: &DocKey, _window: &mut Window, _cx: &mut App) -> Result<(), String> {
            self.log(&format!("discard:{}", key.as_str()));
            Ok(())
        }

        fn cancel_execution(&self, key: &DocKey, _cx: &mut App) -> bool {
            self.log(&format!("cancel_execution:{}", key.as_str()));
            true
        }

        /// 惰性建座、同一个 key 只建一个：工作台可能在多处订阅，不能造出两个座
        fn signals(&self, key: &DocKey, cx: &mut App) -> Option<Entity<EditorSignalSeat>> {
            if !self.documents.iter().any(|face| &face.key == key) {
                return None;
            }
            if let Some(seat) = self.seats.borrow().get(key).cloned() {
                self.log(&format!("signals:again:{}", key.as_str()));
                return Some(seat);
            }
            let seat = cx.new(|_| EditorSignalSeat::new());
            self.seats.borrow_mut().insert(key.clone(), seat.clone());
            self.log(&format!("signals:{}", key.as_str()));
            Some(seat)
        }

        fn save_sessions(&self, _cx: &App) -> Result<usize, String> {
            self.log("save_sessions");
            Ok(self.documents.len())
        }

        fn restore_sessions(
            &self,
            _project_root: Option<&Path>,
            _window: &mut Window,
            _cx: &mut App,
        ) -> Result<Vec<DocKey>, String> {
            self.log("restore_sessions");
            Ok(Vec::new())
        }

        /// 假实现的回执也是"取一次清空"：工作台侧只验"能取、取完就空"。
        fn take_exec_receipts(&self) -> Vec<DocKey> {
            self.log("take_exec_receipts");
            std::mem::take(&mut *self.receipts.borrow_mut())
        }

        /// 假实现只记一笔：工作台侧要验的是"每秒泵真的喊了一声"，不是诊断内容。
        fn refresh_diagnostics(&self, _cx: &mut App) {
            self.log("refresh_diagnostics");
        }

        /// 假实现只记一笔：工作台侧要验的是"项目开关之后真的喊了一声"。
        fn refresh_locks(&self, _cx: &mut App) {
            self.log("refresh_locks");
        }
    }

    fn face(key: &str) -> DocumentFace {
        DocumentFace {
            key: DocKey::new(key),
            title: format!("{key}.sql"),
            preset: DocPreset::Sql,
            untitled: false,
            transient: false,
            connection: None,
            path: None,
            dirty: false,
            executing: false,
            read_only: false,
            tier: DocTier::Normal,
            notice: None,
        }
    }

    /// 座是惰性的、且同一份文档只有一个：工作台可能在多处订阅，造第二个座就会漏信号
    #[gpui_kit::test]
    fn signals_is_lazy_and_one_seat_per_document(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            let fake = FakeGateway::new(vec![face("a")]);
            let key = DocKey::new("a");
            let first = fake.signals(&key, cx).expect("已开文档必须给座");
            let second = fake.signals(&key, cx).expect("第二次也要给");
            assert_eq!(
                first.entity_id(),
                second.entity_id(),
                "同一个 key 不许造第二个座"
            );
            assert!(
                fake.signals(&DocKey::new("nope"), cx).is_none(),
                "未知 key 不给座（对应「没有这份文档面板」）"
            );
        });
    }

    /// 座里推一条就能到订阅方：这是"工作台只认座位类型"的前提。
    ///
    /// 注意 `Context::emit` 只入队（`Effect::Emit` 进 pending），派发要等 flush ——
    /// 所以断言前必须 `run_until_parked`，不能当场读。
    #[gpui_kit::test]
    fn a_pushed_signal_reaches_the_subscriber(cx: &mut gpui_kit::TestAppContext) {
        let seen: Rc<RefCell<Vec<EditorSignal>>> = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&seen);
        let (seat, key, _sub) = cx.update(|cx| {
            let fake = FakeGateway::new(vec![face("a")]);
            let key = DocKey::new("a");
            let seat = fake.signals(&key, cx).expect("已开文档必须有座");
            let sub = cx.subscribe(
                &seat,
                move |_seat: Entity<EditorSignalSeat>, event: &EditorSignal, _cx: &mut App| {
                    log.borrow_mut().push(event.clone());
                },
            );
            seat.update(cx, |seat, cx| {
                seat.push(EditorSignal::FederatedChannelActivated(key.clone()), cx)
            });
            (seat, key, sub)
        });
        cx.run_until_parked();
        assert_eq!(
            seen.borrow().as_slice(),
            &[EditorSignal::FederatedChannelActivated(key.clone())],
            "订阅方必须原样收到这一条"
        );
        cx.update(|cx| {
            assert_eq!(seat.read(cx).pending().len(), 1, "座里同时留一份供诊断");
        });
    }

    /// 编译期事实：接缝必须对象安全（`Rc<dyn EditorGateway>` 是三处装配点的落地形态）。
    #[test]
    fn gateway_is_object_safe() {
        fn assert_object_safe(_: &dyn EditorGateway) {}
        let fake = FakeGateway::new(vec![face("a")]);
        assert_object_safe(&fake);
    }

    /// 会话存/恢复只走实现方：工作台不自己筛"哪些值得存"（判据在 `SavedDoc::worth_saving`）
    #[gpui_kit::test]
    fn session_calls_reach_the_implementation_unjudged(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            let fake = FakeGateway::new(vec![face("a"), face("b")]);
            assert_eq!(
                fake.save_sessions(cx),
                Ok(2),
                "实现方自己决定条数（这具假实现按已开文档数回报）"
            );
            assert!(
                fake.calls
                    .borrow()
                    .iter()
                    .any(|line| line == "save_sessions"),
                "必须真的走到实现方，而不是接缝里就地返回"
            );
        });
    }

    #[test]
    fn slot_is_empty_until_assembled() {
        let shared = Shared::with_connections(Vec::new(), None);
        assert!(shared.editor_gateway().is_none());
    }

    #[test]
    fn installed_gateway_is_visible_through_clones() {
        let shared = Shared::with_connections(Vec::new(), None);
        let fake = Rc::new(FakeGateway::new(vec![face("a")]));
        shared.install_editor_gateway(fake.clone());
        let clone = shared.clone();
        let got = clone.editor_gateway().expect("插座应跨克隆共享");
        assert_eq!(got.documents(), vec![face("a")]);
        drop(got);
        assert_eq!(Rc::strong_count(&fake), 2);
    }

    #[test]
    fn second_install_replaces_the_first() {
        let shared = Shared::with_connections(Vec::new(), None);
        shared.install_editor_gateway(Rc::new(FakeGateway::new(vec![face("a")])));
        let second = Rc::new(FakeGateway::new(vec![face("b")]));
        shared.install_editor_gateway(second.clone());
        let got = shared.editor_gateway().expect("插座非空");
        assert_eq!(got.documents(), vec![face("b")]);
        drop(got);
        assert_eq!(Rc::strong_count(&second), 2);
    }

    /// 历史面板工厂：未装配 = 空态（右栏不 panic），装配后跨克隆共享同一份
    #[test]
    fn history_slot_is_empty_until_assembled_and_shared_across_clones() {
        let shared = Shared::with_connections(Vec::new(), None);
        assert!(shared.history_panel().is_none(), "未装配 = 空态");

        let factory: crate::editor_seam::HistoryPanelFactory =
            Rc::new(|_, _, _| unreachable!("测试只验插座，不真的建面板"));
        shared.install_history_panel(factory.clone());
        let clone = shared.clone();
        let got = clone.history_panel().expect("插座应跨克隆共享");
        drop(got);
        assert_eq!(Rc::strong_count(&factory), 2, "Shared 一份 + 取出来的这份");
    }

    /// 执行回执是"取一次清空"：同一批只交一次，第二拍必须空（否则草稿元数据会被每秒重写）
    #[test]
    fn exec_receipts_are_taken_once() {
        let fake = FakeGateway::new(vec![face("a"), face("b")]);
        fake.receipts
            .borrow_mut()
            .extend([DocKey::new("a"), DocKey::new("b")]);
        assert_eq!(
            fake.take_exec_receipts(),
            vec![DocKey::new("a"), DocKey::new("b")],
            "这一拍的成功回执要原样交出去"
        );
        assert!(
            fake.take_exec_receipts().is_empty(),
            "取过就清空：第二拍不能再交同一批"
        );
    }

    #[test]
    fn panel_factory_only_exists_for_known_documents() {
        let fake = FakeGateway::new(vec![face("known")]);
        assert!(fake.panel(&DocKey::new("known")).is_some());
        assert!(fake.panel(&DocKey::new("unknown")).is_none());
    }

    #[test]
    fn doc_keys_compare_and_expose_their_raw_form() {
        assert_eq!(DocKey::new("x"), DocKey::new("x"));
        assert_ne!(DocKey::new("x"), DocKey::new("y"));
        assert_eq!(DocKey::new("doc-1").as_str(), "doc-1");
    }

    #[test]
    fn meta_inspector_is_empty_until_assembled_and_sees_the_real_path() {
        let shared = Shared::with_connections(Vec::new(), None);
        assert!(
            shared
                .doc_meta_groups(std::path::Path::new("C:/a.sql"))
                .is_empty()
        );

        shared.install_doc_meta_inspector(Rc::new(
            |path: &std::path::Path, root: Option<&std::path::Path>| {
                let mut group = shared::doc_meta_view::MetaGroup::new("文档（随文件）");
                group.push("语言", "sql", shared::doc_meta_view::MetaOrigin::Portable);
                group.push(
                    "路径",
                    path.to_string_lossy().to_string(),
                    shared::doc_meta_view::MetaOrigin::Derived,
                );
                group.push(
                    "项目根",
                    root.map(|root| root.display().to_string())
                        .unwrap_or_else(|| "（项目外）".to_string()),
                    shared::doc_meta_view::MetaOrigin::Derived,
                );
                vec![group]
            },
        ));
        let groups = shared
            .clone()
            .doc_meta_groups(std::path::Path::new("C:/a.sql"));
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].rows.len(), 3);
        assert_eq!(groups[0].rows[1].value, "C:/a.sql");
    }
}
