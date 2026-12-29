// 责任: 编辑器对 workbench 的唯一外部面——打开 / 全跑 / 聚焦 / 出示 / 另存为五条动作，不含渲染。
//
// 边界（设计 §10.6）：
//   - 这是外部唯一能触达编辑器的入口；`workbench` 不 import 任何 `editor_*`（门禁 ② 第四条）；
//   - 文档内容仍归渲染侧（内核 `EditorState`），本层**不存文本**：读写一律经调用方传入的
//     `DocumentText`（UI 侧的文本视图），所以不会出现"两份文本真相"；
//   - 文档身份与元数据归唯一的 `DocumentStore`（model），本层只为"这份文档是什么规格 /
//     绑了谁"补一份视图（`Doc` 只有路径 / 编码 / rev）；
//   - 执行只走 `ExecService`（runtime 的编排门面），派发规则、排队、取消都不在这里重写。

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use editor_model::cell_scan;
use editor_model::channel::ExecChannel;
use editor_model::contract::ContractError;
use editor_model::contract::exec::{
    BoundStatement, ExecHandle, ExecPlan, ExecRequest, ExecService, FetchDirective,
};
use editor_model::doc::{Doc, Encoding, FileFormat};
use editor_model::ids::{ConnRef, DocumentId, LangId};
use editor_model::lang::registry::{LangRegistry, SQL};
use editor_model::limits::FileTier;
use editor_model::readonly::ReadOnly;
use editor_model::result::Placement;
use editor_model::session::{BindError, ExecTarget, Presentation, SessionBind};
use editor_model::spec::mode::Mode;
use editor_model::spec::preset::{Preset, SQL as SQL_PRESET};
use editor_model::spec::{DocSpec, Shape};
use editor_model::store::{DocumentStore, StoreError};

use crate::editor_run::cell_lang;
use crate::editor_wiring::Ports;

/// 渲染侧的文本视图：编辑器不持有文本，只按 `DocumentId` 读写
///
/// 实现方是面板（一份文档一个内核 `EditorState`）。`text = None` 表示"面板还没挂上"，
/// 打开流程按空处理（此时追加 = 整篇写入）。
pub trait DocumentText {
    fn text(&self, id: &DocumentId) -> Option<String>;

    /// 整篇写入（新建 / 打开文件 / 追加后的结果都从这里落地）
    fn set_text(&mut self, id: &DocumentId, text: &str);
}

/// 追加一段代码：空文档直接放，否则去尾部空白后换行接上（沿用现状 `append_sql` 口径）
pub fn append_sql(current: &str, snippet: &str) -> String {
    if current.trim().is_empty() {
        snippet.to_string()
    } else {
        format!("{}\n{}", current.trim_end(), snippet)
    }
}

/// 路径 → tab 标题：只取文件名（Windows / POSIX 两种分隔符都认）
fn file_title(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .map(|name| name.to_string())
        .unwrap_or_else(|| path.to_string())
}

/// 是不是分析笔记文件（`.rdsnote`，大小写不敏感——Windows 上用户常写成 `.RDSNote`）
fn is_notebook(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rdsnote"))
}

// 打开一份文件时的默认模式 = `Mode::infer`（**唯一实现**，在 `editor/model/src/spec/mode.rs`）。
//
// 时序上它先于便携层语言覆盖：`.sql` 即使上次被切成 python，模式仍是 SQL（模式与语言互不决定）；
// 笔记一律分析；其余单文档按"是否 SQL 语言"分通用 / SQL。别在宿主再写一份判据——两份一旦
// 漂移，就会出现"状态栏说 SQL、正文按通用摆"这种自相矛盾。

/// 打开请求：三种来源（导航查询 / 文件 / 新建预设）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    kind: OpenKind,
    conn: Option<ConnRef>,
    read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OpenKind {
    /// 导航「在 SQL 编辑器中打开 / 查看数据 / 生成 SQL」与拖拽
    Query { sql: String, run: bool },
    /// 草稿箱 / 最近打开的文件
    File { path: String },
    /// 新建（三预设）
    Untitled { preset: Preset },
}

impl OpenRequest {
    pub fn query(sql: impl Into<String>, run: bool) -> Self {
        Self {
            kind: OpenKind::Query {
                sql: sql.into(),
                run,
            },
            conn: None,
            read_only: false,
        }
    }

    pub fn file(path: impl Into<String>) -> Self {
        Self {
            kind: OpenKind::File { path: path.into() },
            conn: None,
            read_only: false,
        }
    }

    pub fn untitled(preset: Preset) -> Self {
        Self {
            kind: OpenKind::Untitled { preset },
            conn: None,
            read_only: false,
        }
    }

    /// 绑定连接（只对查询与 SQL 文件有意义；没有连接就是"不执行"）
    pub fn with_connection(mut self, conn: Option<ConnRef>) -> Self {
        self.conn = conn;
        self
    }

    /// 只读打开（项目只读这类外部约束；只对文件来源有意义）
    pub fn read_only(mut self, yes: bool) -> Self {
        self.read_only = yes;
        self
    }

    pub fn conn(&self) -> Option<&ConnRef> {
        self.conn.as_ref()
    }

    pub fn wants_read_only(&self) -> bool {
        self.read_only
    }
}

/// 打开来源（回执里区分"复用了一个空草稿"与"真新建了"）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// 新建（含打开文件）
    New,
    /// 复用了既有的空未命名文档（连续点几次"打开"不刷标签）
    Reused,
    /// 同一路径已经打开：只激活，不重读
    AlreadyOpen,
}

/// 一次打开的回执
#[derive(Debug, Clone, PartialEq)]
pub struct Opened {
    pub id: DocumentId,
    pub how: How,
    /// 「查看数据」这类带 `run` 的请求：打开后立即全跑的计划（没跑就是 `None`）
    pub run: Option<RunOutcome>,
}

/// 一次全跑的回执（状态栏"排队中 #N"直接读 `plan`）
#[derive(Debug, Clone, PartialEq)]
pub struct RunOutcome {
    pub plan: ExecPlan,
    pub handle: ExecHandle,
}

/// 出示：宿主把这份文档带到前台需要的全部信息
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reveal {
    pub id: DocumentId,
    pub title: String,
    pub path: Option<String>,
}

/// 打开失败（每种都带人话，`Display` 直接进状态栏 / 通知）
#[derive(Debug)]
pub enum OpenError {
    /// 文件端口读失败（不存在 / 权限 / 编码）
    File(ContractError),
    /// 执行器组合非法（构造期拒绝，不静默降级）
    Bind(BindError),
    /// 打开后立即执行失败（空文本 / 只读项目 / 无执行器）
    Run(RunError),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::File(error) => write!(f, "读取文件失败：{error}"),
            OpenError::Bind(error) => write!(f, "{error}"),
            OpenError::Run(error) => write!(f, "{error}"),
        }
    }
}

/// 另存为失败的原因（三种都带人话，`Display` 直接进状态栏 / 通知）
#[derive(Debug)]
pub enum SaveError {
    /// 文档没打开
    Unknown(DocumentId),
    /// 只读文档（存档本体 / 项目只读）不做落盘：要留副本请先取得写权
    ReadOnly,
    /// 这份文档还没有路径（新建查询 / 未命名草稿）：要先"另存为"给它一个落点
    NoPath,
    /// 落盘失败（权限 / 目录不存在 / 编码）
    Write(ContractError),
    /// 落盘成功但元数据登记失败（`DocumentStore` 不认识这份文档）
    Store(StoreError),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Unknown(id) => write!(f, "文档未打开: {id}"),
            SaveError::ReadOnly => write!(f, "这份文档是只读的，不能直接保存；先取得写权再存"),
            SaveError::NoPath => write!(f, "这份文档还没有落点，先「另存为」给它一个文件"),
            SaveError::Write(error) => write!(f, "保存失败：{error}"),
            SaveError::Store(error) => write!(f, "保存后登记失败：{error}"),
        }
    }
}

/// 「照磁盘重载」被拒的原因
///
/// 与 `SaveError` 分开：重载**不写盘**，失败面是"读不到"而不是"写不进"，
/// 两套原因混在一个枚举里会让调用方分不清该提示什么。
#[derive(Debug)]
pub enum ReloadError {
    /// 文档没打开（接缝手里没有这份文档）
    Unknown(DocumentId),
    /// 超大文件没加载内容（重载会把全文读进内存，与打开口径冲突）
    Unloaded,
    /// 没有磁盘路径（未命名草稿：缓冲区里的东西还没落成文件）
    NoPath,
    /// 读盘失败（权限 / 文件已删 / 编码认不出）
    Read(ContractError),
    /// 内容换回后登记失败（`DocumentStore` 不认识这份文档）
    Store(StoreError),
}

impl fmt::Display for ReloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReloadError::Unknown(id) => write!(f, "文档未打开: {id}"),
            ReloadError::Unloaded => write!(f, "超大文件未加载内容，不做重载；请截取片段后再打开"),
            ReloadError::NoPath => write!(f, "这份文档还没有落点，缓冲区里的内容读不到磁盘版本"),
            ReloadError::Read(error) => write!(f, "读盘失败：{error}"),
            ReloadError::Store(error) => write!(f, "重载后登记失败：{error}"),
        }
    }
}

/// 全跑被拒的原因
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// 文档没打开
    Unknown(DocumentId),
    /// 单元文档要走笔记本排程（M5-2 只接单篇）
    NotSingle,
    /// 没有执行器（只读 / 编辑中的文档）
    NotRunnable,
    /// 内容空白：不派发，也不进队列
    Empty,
    /// 项目只读：写入型执行一律拒（与结果面板 / 连接闸同一判据）
    ReadOnly,
    /// 连接尚未建立：提交侧先判，不进队列（原在 `ConnectionExecutor::check`）
    NotConnected(String),
    /// 编排层拒绝（同一条重复提交 / 后端缺失）
    Submit(String),
    /// 单文档走「运行本格」：这份文档没有格可跑（`NotSingle` 的镜像，各说各的形态）
    NotCells,
    /// 这一格是空的（与 `Empty` 同一条拒因，多带格号——用户看得到是哪一格）
    CellEmpty(usize),
    /// 格号越界：文本已改动，扫出来的格数与光标对不上
    CellMissing(usize),
    /// 这一格不是可执行语言（说明格 / 认不出的语言提示）
    CellLanguage { index: usize, hint: String },
    /// SQL 格，但会话没绑连接
    CellSqlWithoutConnection(usize),
    /// 内核解析失败（`resolve_kernel` 原文上屏：未就绪 / 不在注册表 / 本机没有）
    CellKernel { index: usize, reason: String },
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::Unknown(id) => write!(f, "文档未打开: {id}"),
            RunError::NotSingle => write!(f, "单元文档请用「全部运行」的笔记本路径"),
            RunError::NotRunnable => write!(f, "这份文档没有执行器"),
            RunError::Empty => write!(f, "没有可执行内容"),
            RunError::ReadOnly => write!(f, "项目处于只读模式，执行已被拒绝"),
            RunError::NotConnected(conn) => write!(f, "连接「{conn}」尚未建立，先连接再执行"),
            RunError::Submit(reason) => write!(f, "{reason}"),
            RunError::NotCells => write!(f, "这份文档没有格：按语句执行请用「执行」"),
            RunError::CellEmpty(index) => write!(f, "第 {} 格没有可执行内容", index + 1),
            RunError::CellMissing(index) => {
                write!(f, "第 {} 格不存在（文本已改动，请重扫）", index + 1)
            }
            RunError::CellLanguage { index, hint } => {
                if hint.is_empty() {
                    write!(f, "第 {} 格不是可执行语言", index + 1)
                } else {
                    write!(f, "第 {} 格不是可执行语言（{hint} 说明格）", index + 1)
                }
            }
            RunError::CellSqlWithoutConnection(index) => {
                write!(f, "第 {} 格是 SQL，但会话没绑连接", index + 1)
            }
            RunError::CellKernel { index, reason } => {
                write!(f, "第 {} 格的内核不可用：{reason}", index + 1)
            }
        }
    }
}

/// 每份文档的编辑器侧视图（`Doc` 之外的"规格 + 绑定 + 标题 + 只读位 + 档位"）
#[derive(Debug, Clone)]
struct DocView {
    spec: DocSpec,
    /// 运行期模式（打开时按扩展名 / 预设定型；用户切模式只改它，不改标题与路径）
    ///
    /// 与 `spec` 的关系：模式派生形态（分析 = `Cells`），语言仍归 `spec.lang`。
    /// 存两份而不是每次按 `spec` 反推，是为了让"切过语言的 `.sql`"仍算 SQL 模式
    /// （按 `spec.lang` 反推会读成通用，与"模式与语言互不决定"冲突）。
    mode: Mode,
    title: String,
    bind: SessionBind,
    read_only: bool,
    /// 文件档位（打开时按字节数判定一次；新建 / 查询文档恒 `Normal`）
    ///
    /// 为什么要存下来而不是每次现算：判档的唯一时机是**打开那一刻**（文件大小在编辑
    /// 期间不会变，除非别的进程改写）；存下来才能让诊断泵、面板提示与接缝读到同一份结论。
    tier: FileTier,
    /// 文档绑定的 schema（工具栏那一格选的；`None` = 连接默认）
    ///
    /// 存在适配器而不是只存在视图里：提交执行时要把它塞进 `ExecRequest`（否则文档选了
    /// schema、跑起来仍落连接默认——这条链之前就是断的）；打开时也由它回填进视图。
    schema: Option<String>,
}

/// 对外适配器
pub struct EditorAdapter {
    ports: Ports,
    exec: Arc<dyn ExecService>,
    store: DocumentStore,
    views: HashMap<DocumentId, DocView>,
    seq: u64,
}

impl EditorAdapter {
    pub fn new(ports: Ports, exec: Arc<dyn ExecService>) -> Self {
        Self {
            ports,
            exec,
            store: DocumentStore::new(),
            views: HashMap::new(),
            seq: 0,
        }
    }

    pub fn store(&self) -> &DocumentStore {
        &self.store
    }

    /// 换文档绑定的 schema（工具栏 schema 格唯一落点；`None` = 连接默认）
    ///
    /// 只改文档事实，**不在这里发语句**：会话上下文由执行路径随 `ExecRequest` 交引擎
    /// 应用（只读环境不会被环境策略拦，也不留"显示切了、会话没切"的空窗）。
    /// 返回 `false` = 文档不在（调用方按拒绝处理，不假装成功）。
    pub fn set_schema(&mut self, id: &DocumentId, schema: Option<String>) -> bool {
        let Some(view) = self.views.get_mut(id) else {
            return false;
        };
        view.schema = schema.filter(|name| !name.trim().is_empty());
        true
    }

    /// 文档绑定的 schema（`None` = 连接默认 / 未知文档）
    pub fn schema_of(&self, id: &DocumentId) -> Option<String> {
        self.views.get(id).and_then(|view| view.schema.clone())
    }

    /// 换文档的行尾序列（状态栏行尾段唯一落点）
    ///
    /// 只改磁盘格式元数据，不改内存正文：保存时 `FilePort::write` 按 `FileFormat.newline`
    /// 归一（VSCode 同口径：EOL 是写盘属性）。改了格式算一次元数据变更 → `touch` 标脏，
    /// 否则"只切了 EOL"的文件关掉再开会被当成没改过、用户的选择丢失。
    /// 返回 `false` = 文档不在 store（调用方按拒绝处理，不假装成功）。
    pub fn set_newline(&mut self, id: &DocumentId, newline: editor_model::doc::Newline) -> bool {
        let Some(doc) = self.store.get_mut(id) else {
            return false;
        };
        if doc.newline() == newline {
            return true;
        }
        doc.set_newline(newline);
        doc.touch();
        true
    }

    /// 换文档的磁盘编码（`Save with Encoding` 成功后回写；不重启、不重解码）
    pub fn set_encoding(&mut self, id: &DocumentId, encoding: Encoding) -> bool {
        let Some(doc) = self.store.get_mut(id) else {
            return false;
        };
        if doc.encoding() == encoding {
            return true;
        }
        doc.set_encoding(encoding);
        doc.touch();
        true
    }

    /// 端口集合的只读借用（宿主需要现成的元数据 / 项目端口时读它）。
    ///
    /// 只在装配 / 事件路径用：渲染路径读端口是允许的（端口实现都返回内存快照），
    /// 但**不要**在这里假装能做 I/O 判定——超时 / 连接这些仍是执行侧的事。
    pub(crate) fn ports(&self) -> &Ports {
        &self.ports
    }

    /// 视图报告「这份文档被用户改动了」：脏标与 `rev` 的唯一权威在 store。
    ///
    /// 只由 `EditorView` 的变更出口调用；本层不做任何 I/O（落盘是保存动作的事）。
    /// 返回新 `rev`（文档不在 store 里时为 `None`，调用方据此放弃）。
    pub fn mark_changed(&mut self, id: &DocumentId) -> Option<u64> {
        self.store.touch(id).ok()
    }

    /// 会话绑定（状态栏与执行器选择器读它；渲染侧不缓存副本）
    pub fn binding(&self, id: &DocumentId) -> Option<&SessionBind> {
        self.views.get(id).map(|view| &view.bind)
    }

    /// 换这份文档的执行绑定（模式切换的宿主动作：解绑 → `readonly()`，重连 → 指定连接）
    ///
    /// 绑定只决定"往哪跑"（后端 / 通道 / 是否可执行），不碰语言与形态：
    /// 面板的 `SessionView` 快照由网关随后推进视图，本层只存事实。
    pub fn set_binding(&mut self, id: &DocumentId, bind: SessionBind) -> bool {
        let Some(view) = self.views.get_mut(id) else {
            return false;
        };
        if view.bind == bind {
            return false;
        }
        view.bind = bind;
        true
    }

    /// 文档规格（高亮 / 折叠 / 执行语言都从它派生）
    pub fn spec(&self, id: &DocumentId) -> Option<DocSpec> {
        self.views.get(id).map(|view| view.spec)
    }

    /// 换这份文档的解读语言（**只改规格里的语言**：形态 / 执行绑定 / 只读位 / 档位都不动）
    ///
    /// 语言只决定渲染（着色 / 折叠 / 缩进 / 能力位），不决定执行语义：绑的是哪个连接、
    /// 走哪条通道与"按什么语言读"是两件事（用户已定：语言与模式互不决定）。
    /// 落盘不在本层：宿主订阅视图的 `LanguageChanged` 后写便携层 `DocMeta.language`，
    /// 本层只改内存规格，未打开的文档 / 同语言都返回 `false`。
    pub fn set_language(&mut self, id: &DocumentId, lang: LangId) -> bool {
        let Some(view) = self.views.get_mut(id) else {
            return false;
        };
        if view.spec.lang() == lang {
            return false;
        }
        view.spec = view.spec.with_lang(lang);
        true
    }

    /// 运行期模式（未打开为 `None`；面板装配与状态栏徽标读它）
    pub fn mode(&self, id: &DocumentId) -> Option<Mode> {
        self.views.get(id).map(|view| view.mode)
    }

    /// 换运行期模式（**外壳**：形态位跟着模式走，语言 / 绑定 / 只读位 / 档位都不动）
    ///
    /// 执行绑定的解绑 / 重连不在这里做：那是网关按 `DocMeta.binding` 指纹匹配连接池的事
    /// （本层不认识连接池，只认识规格）。未打开 / 同模式返回 `false`。
    pub fn set_mode(&mut self, id: &DocumentId, mode: Mode) -> bool {
        let Some(view) = self.views.get_mut(id) else {
            return false;
        };
        if view.mode == mode {
            return false;
        }
        view.mode = mode;
        let lang = view.spec.lang();
        // 形态由模式派生（共识 §5）：分析 = 单元序列，通用 / SQL = 单文档；语言原样保留
        view.spec = match mode.shape() {
            Shape::Cells => DocSpec::cells(lang),
            Shape::Single => DocSpec::single(lang),
        };
        true
    }

    /// 展示标题（tab 条 / 状态栏左段用；未打开为 `None`）
    pub fn title(&self, id: &DocumentId) -> Option<String> {
        self.views.get(id).map(|view| view.title.clone())
    }

    /// 文档只读锁（四维合成，**唯一**判据）
    ///
    /// - `view_only`：文档自身（打开时明确要求只读 / 查看态）
    /// - `too_large`：超大文件档位（打开那一刻判定，存进 `view.tier`）
    /// - `project`：项目锁，**每次现读端口**——项目解锁要立刻反映到已打开的文档上，
    ///   不能在打开时折进 `view.read_only`（折进去就分不清"是项目锁"还是"这份只能看"）
    /// - `connection`：连接策略只读（本版无来源，恒 false，见 `model::readonly` 注释）
    pub fn lock(&self, id: &DocumentId) -> ReadOnly {
        let Some(view) = self.views.get(id) else {
            // 未打开按只读处理（与原口径一致：没有文档就没有可编辑的东西）
            return ReadOnly::NONE.with_view_only(true);
        };
        ReadOnly::from_tier(view.tier)
            .with_view_only(view.read_only)
            .with_project(self.ports.project.read_only())
    }

    /// 只读位（布尔口径，给"只看一个布尔"的老调用方；判据本身在 [`Self::lock`]）
    pub fn read_only(&self, id: &DocumentId) -> bool {
        !self.lock(id).can_edit()
    }

    /// 文件档位（判定的唯一时机是打开那一刻；未打开按 `Normal`——没有文档就没有降级）
    pub fn tier(&self, id: &DocumentId) -> FileTier {
        self.views
            .get(id)
            .map(|view| view.tier)
            .unwrap_or(FileTier::Normal)
    }

    /// 打开一份文档；`text` 是渲染侧的文本视图（本层不存文本）
    pub fn open_document(
        &mut self,
        request: OpenRequest,
        text: &mut dyn DocumentText,
    ) -> Result<Opened, OpenError> {
        match request.kind.clone() {
            OpenKind::File { path } => self.open_file(
                path,
                text,
                request.wants_read_only(),
                request.conn().cloned(),
            ),
            OpenKind::Untitled { preset } => {
                let id = self.store.new_untitled();
                // 新建也认连接：新建查询（菜单）带的是当前连接的 id；不带 = 只读空文档。
                // 不认就会"接收后静默忽略"——面上一律 `connection: None`，状态栏丢连接。
                let bind = match request.conn.as_ref() {
                    Some(conn) => SessionBind::new(
                        Some(ExecTarget::Connection(conn.clone())),
                        Presentation::Dock,
                    )
                    .map_err(OpenError::Bind)?,
                    None => SessionBind::readonly(),
                };
                self.views.insert(
                    id.clone(),
                    DocView {
                        spec: preset.spec,
                        mode: preset.mode(),
                        title: preset.default_file_name.to_string(),
                        bind,
                        read_only: false,
                        tier: FileTier::Normal,
                        schema: None,
                    },
                );
                Ok(Opened {
                    id,
                    how: How::New,
                    run: None,
                })
            }
            OpenKind::Query { sql, run } => self.open_query(request, sql, run, text),
        }
    }

    /// 全跑一份文档：目标取会话绑定，代码取渲染侧当前文本
    pub fn run_all(
        &mut self,
        id: &DocumentId,
        text: &dyn DocumentText,
    ) -> Result<RunOutcome, RunError> {
        let body = text.text(id).unwrap_or_default();
        self.run(id, &body)
    }

    /// 跑**指定文本**（执行入口用：选区 / 光标所在语句 / 整篇都已在上游定好）。
    ///
    /// 与 [`Self::run_all`] 的差别只在"代码从哪来"：闸序与提交完全同一条（不能因为
    /// 入口换了就少判一道连接 / 只读 / 空文本）。
    ///
    /// 无钉住上下文的便捷口，落位默认 `Replace`（刀 3b-2b-4 口径 A：普通运行复用当前页；
    /// 首跑时空槽由 store 自建第一份）。需要按活动页钉住态决定、或显式新开 / 追加的发起
    /// 边界走 [`Self::run_with`] 并显式给 [`Placement`]（网关 `RunCommand::resolve_placement`）。
    pub fn run(&mut self, id: &DocumentId, code: &str) -> Result<RunOutcome, RunError> {
        self.run_with(id, code, Placement::Replace)
    }

    /// 同上，落位由调用方给（`Append` = 接在选中结果后面；`Replace` = 原槽重查）
    pub fn run_with(
        &mut self,
        id: &DocumentId,
        code: &str,
        placement: Placement,
    ) -> Result<RunOutcome, RunError> {
        let (is_cells, target) = match self.views.get(id) {
            Some(view) => (view.spec.is_cells(), view.bind.exec().cloned()),
            None => return Err(RunError::Unknown(id.clone())),
        };
        // 形态先判：单元文档没有执行器，先取 target 会把 `NotSingle` 变成 `NotRunnable`，
        // 用户看到的理由就换了（这是既有断言钉住的口径）。
        if is_cells {
            return Err(RunError::NotSingle);
        }
        let Some(target) = target else {
            return Err(RunError::NotRunnable);
        };
        self.run_on(id, target, code, placement, FetchDirective::default())
    }

    /// 跑分析模式的**一格**（光标所在格整格；分析模式「运行本格 / 运行全部格」的提交口）
    ///
    /// 判定次序与 [`Self::run_on_flagged`] 逐条对齐（形态 → 格 → 语言 → 只读 → 空 → 连接），
    /// 只把"取哪一段"换成"取哪一格"：
    /// - `text` 是**命令快照**里那份正文（与游标偏移表同一时刻），不向 `DocumentText` 再要一次
    ///   —— 分两次读会在用户刚好敲字时错位；
    /// - 语言 → 目标只有一处翻译（[`crate::editor_run::cell_lang`] + 本函数的 `cell_target`），
    ///   内核解析走端口（`KernelPort::resolve`），本层不认识 `KernelSpec`；
    /// - 句柄键 `cell-{index}-{seq}`：`index` 会随上方插入分隔行而移动，`seq` 只用于取消反查
    ///   与日志（卡片归属靠指纹，见 `notebook-exec-wiring.md` §4.3/§4.4）。
    pub fn run_cell(
        &mut self,
        id: &DocumentId,
        text: &str,
        index: usize,
    ) -> Result<RunOutcome, RunError> {
        let (is_cells, doc_lang, bind) = match self.views.get(id) {
            Some(view) => (
                view.spec.is_cells(),
                view.spec.lang(),
                view.bind.exec().cloned(),
            ),
            None => return Err(RunError::Unknown(id.clone())),
        };
        // 形态先判：单文档没有"格"（`NotSingle` 的反向用法：两边各自说自己的形态）
        if !is_cells {
            return Err(RunError::NotCells);
        }
        let spans = cell_scan::scan(text);
        let Some(span) = spans.get(index) else {
            return Err(RunError::CellMissing(index));
        };
        let Some(lang) = cell_lang(span.lang.as_deref(), doc_lang) else {
            return Err(RunError::CellLanguage {
                index,
                hint: span.lang.clone().unwrap_or_default(),
            });
        };
        let target = self.cell_target(index, lang, bind)?;
        if self.ports.project.read_only() {
            return Err(RunError::ReadOnly);
        }
        let code = &text[span.body.clone()];
        if code.trim().is_empty() {
            return Err(RunError::CellEmpty(index));
        }
        // 连接就绪：端口是 UI 线程对象，在提交侧判（与 `run_on_flagged` 同一处、同一句）
        if let ExecTarget::Connection(conn) = &target
            && !self.ports.connection.is_connected(conn.as_str())
        {
            return Err(RunError::NotConnected(self.connection_label(conn.as_str())));
        }
        self.seq += 1;
        let handle = ExecHandle::new(id.clone(), format!("cell-{index}-{}", self.seq));
        // 格也是这份文档的正文：SQL 格同样按文档绑定的 schema 解析未限定名。
        // 只有连接目标才带（内核格与 schema 无关），所以要在 `target` 被移进请求前先算出来。
        let schema = match &target {
            ExecTarget::Connection(_) => self.views.get(id).and_then(|view| view.schema.clone()),
            _ => None,
        };
        let request = ExecRequest::new(
            id.clone(),
            handle.key().to_string(),
            target,
            lang,
            code.to_string(),
        )
        .with_placement(Placement::NewSet)
        .with_schema(schema);
        let plan = self
            .exec
            .submit(request)
            .map_err(|error| RunError::Submit(error.to_string()))?;
        Ok(RunOutcome { plan, handle })
    }

    /// 一格的语言 → 执行目标（"唯一翻译点"的另一半；语言档的翻译在 `editor_run::cell_lang`）
    ///
    /// - `sql`：与单文档 SQL 同口径，取会话绑定的连接；没绑连接就明说，不退回内核；
    /// - `python` / `r` / `julia`：`KernelPort::resolve`（实现方复用 `resolve_kernel`，
    ///   "显式 id → 会话默认 → 注册表第一个可用"与内核菜单同一次序）；
    /// - 其余（`markdown` / 纯文本 …）：拒。说明格不该有"跑一下"的语义。
    fn cell_target(
        &self,
        index: usize,
        lang: LangId,
        bind: Option<ExecTarget>,
    ) -> Result<ExecTarget, RunError> {
        if lang == SQL {
            return match bind {
                Some(ExecTarget::Connection(conn)) => Ok(ExecTarget::Connection(conn)),
                _ => Err(RunError::CellSqlWithoutConnection(index)),
            };
        }
        if editor_services::kernel::kernel_language_of(lang).is_none() {
            return Err(RunError::CellLanguage {
                index,
                hint: lang.to_string(),
            });
        }
        let kernel = self
            .ports
            .kernel
            .resolve(bind.as_ref(), lang)
            .map_err(|error| RunError::CellKernel {
                index,
                reason: error.message().to_string(),
            })?;
        Ok(ExecTarget::Kernel(kernel))
    }

    /// 跑**指定目标**的文本（结果区重查用：连接取条目里记的那条，不跟会话绑定走）。
    ///
    /// 与 [`Self::run_with`] 同一条闸序，差别只在"目标从哪来"：重跑一份结果时，
    /// 用户可能已经把编辑器切到别的连接，必须按结果当初的连接重查，否则会跑在错的库上。
    ///
    /// `fetch`（刀 1b）：取数指令随请求走——取下一段给 `after_row`、取全部给 `all`；
    /// 普通重查给缺省值，行为与改动前一致。
    pub fn run_on(
        &mut self,
        id: &DocumentId,
        target: ExecTarget,
        code: &str,
        placement: Placement,
        fetch: FetchDirective,
    ) -> Result<RunOutcome, RunError> {
        self.run_on_flagged(id, target, None, code, placement, fetch, false, Vec::new())
    }

    /// 同 [`Self::run_on`]，额外指定通道（结果区按**条目记的通道**重查）
    ///
    /// 为什么必须显式带：`ExecTarget` 只说"哪条连接"，不说"哪一档"。用户在加速档跑出
    /// 结果后切回源库档，若重查跟着当前通道走，那条带 catalog 别名的 SQL 会回源库直连。
    pub fn run_on_channel(
        &mut self,
        id: &DocumentId,
        target: ExecTarget,
        channel: Option<ExecChannel>,
        code: &str,
        placement: Placement,
        fetch: FetchDirective,
    ) -> Result<RunOutcome, RunError> {
        self.run_on_flagged(
            id,
            target,
            channel,
            code,
            placement,
            fetch,
            false,
            Vec::new(),
        )
    }

    /// 写回提交（M7-2）：与 [`Self::run_on`] 同一条闸序，差别只在这个请求**整段当一个事务跑**
    /// ——批内任一语句失败，引擎侧回滚，库里不留半批。
    ///
    /// `statements`（K8b-2）：写回的绑定语句（模板 + 值）。非空时执行器逐条按占位符跑，
    /// `code` 只作历史 / 回显；空则退回整段文本的老路径。
    pub fn run_commit(
        &mut self,
        id: &DocumentId,
        target: ExecTarget,
        code: &str,
        placement: Placement,
        statements: Vec<BoundStatement>,
    ) -> Result<RunOutcome, RunError> {
        self.run_on_flagged(
            id,
            target,
            None,
            code,
            placement,
            FetchDirective::default(),
            true,
            statements,
        )
    }

    /// 连接在界面上的叫法：优先连接名，查不到才退回 id。
    ///
    /// 为什么不在 `RunError` 的 `Display` 里查：`Display` 没有端口，只有快照读取在
    /// `ConnectionPort::list()`（渲染路径也在用它）。拒因在提交侧成形，名字在这一刻取。
    fn connection_label(&self, id: &str) -> String {
        self.ports
            .connection
            .list()
            .into_iter()
            .find(|info| info.id == id)
            .map(|info| info.name)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| id.to_string())
    }

    /// [`Self::run_on`] / [`Self::run_commit`] 的共同实现（闸序只有一份）
    fn run_on_flagged(
        &mut self,
        id: &DocumentId,
        target: ExecTarget,
        channel: Option<ExecChannel>,
        code: &str,
        placement: Placement,
        fetch: FetchDirective,
        atomic: bool,
        bound: Vec<BoundStatement>,
    ) -> Result<RunOutcome, RunError> {
        let lang = match self.views.get(id) {
            Some(view) if !view.spec.is_cells() => view.spec.lang(),
            Some(_) => return Err(RunError::NotSingle),
            None => return Err(RunError::Unknown(id.clone())),
        };
        // schema 只在"跑的就是文档绑的那条连接"时随请求走（见下方 `.with_schema` 注释）
        let schema = match (self.views.get(id), &target) {
            (Some(view), target) if view.bind.exec() == Some(target) => view.schema.clone(),
            _ => None,
        };
        if self.ports.project.read_only() {
            return Err(RunError::ReadOnly);
        }
        if code.trim().is_empty() {
            return Err(RunError::Empty);
        }
        // 连接就绪：端口是 UI 线程对象，在提交侧判（异步后端不持端口）
        if let ExecTarget::Connection(conn) = &target
            && !self.ports.connection.is_connected(conn.as_str())
        {
            return Err(RunError::NotConnected(self.connection_label(conn.as_str())));
        }
        self.seq += 1;
        let handle = ExecHandle::new(id.clone(), format!("run-{}", self.seq));
        let request = ExecRequest::new(
            id.clone(),
            handle.key().to_string(),
            target,
            lang,
            code.to_string(),
        )
        .with_placement(placement)
        .with_fetch(fetch)
        .with_atomic(atomic)
        // schema 只跟文档自己的绑定走：重查别的连接（结果区按条目连接重跑）时不搬 schema——
        // 那是另一条库的命名空间，搬过去只会把未限定名指到不存在的 schema 上
        .with_schema(schema)
        // K8b-2：写回的值走绑定通道（空 = 老路径）
        .with_bound(bound)
        // 结果区重查按条目记的通道跑（`None` = 跟编辑器当前档）
        .with_channel(channel);
        let plan = self
            .exec
            .submit(request)
            .map_err(|error| RunError::Submit(error.to_string()))?;
        Ok(RunOutcome { plan, handle })
    }

    /// 聚焦：把激活位切到这份文档（面板由宿主按 `DocumentId` 找）
    pub fn focus(&mut self, id: &DocumentId) -> Result<(), StoreError> {
        self.store.activate(id)
    }

    /// 出示：激活并交出宿主建面板 / 定位 tab 需要的三件事
    pub fn reveal_document(&mut self, id: &DocumentId) -> Result<Reveal, StoreError> {
        self.store.activate(id)?;
        let doc = self
            .store
            .get(id)
            .ok_or_else(|| StoreError::UnknownDocument(id.clone()))?;
        let title = self
            .views
            .get(id)
            .map(|view| view.title.clone())
            .unwrap_or_else(|| id.to_string());
        Ok(Reveal {
            id: id.clone(),
            title,
            path: doc.path().map(|path| path.display().to_string()),
        })
    }

    /// 关闭：只从集合里移除；调用方负责先处理未保存拦截
    pub fn close_document(&mut self, id: &DocumentId) -> Result<Doc, StoreError> {
        let removed = self.store.close(id)?;
        self.views.remove(id);
        Ok(removed)
    }

    /// 另存为：把渲染侧当前文本写到 `path`，再把文档路径与标题换成新的，并清脏。
    ///
    /// 为什么落盘归这一层：`FilePort::write` 是本层已有的写口（读路径已经在用），
    /// 而 `DocumentStore` 只管"文档是哪一份"——路径与标题必须一起换，否则 tab 条与
    /// 下次"同路径只激活"的判定会指向旧路径。
    /// `DocumentId` 不变（`DocumentStore::save_as` 的既定口径：结果集 / 书签继续有效）。
    pub fn save_as(&mut self, id: &DocumentId, path: PathBuf, body: &str) -> Result<(), SaveError> {
        if !self.views.contains_key(id) {
            return Err(SaveError::Unknown(id.clone()));
        }
        if !self.lock(id).can_edit() {
            return Err(SaveError::ReadOnly);
        }
        let target = path.display().to_string();
        let format = self
            .store
            .get(id)
            .map(|doc| doc.format())
            .unwrap_or_default();
        self.ports
            .file
            .write(&target, body, format)
            .map_err(SaveError::Write)?;
        self.refresh_disk_bytes(id, &target);
        self.store
            .save_as(id, path.clone())
            .map_err(SaveError::Store)?;
        // 扩展名变了，高亮规格跟着换；认不出的扩展名保留原规格（不悄悄降级成纯文本）
        let spec = LangRegistry::new()
            .by_path(&target)
            .map(|profile| DocSpec::single(profile.id));
        let title = file_title(&target);
        if let Some(view) = self.views.get_mut(id) {
            view.title = title;
            if let Some(spec) = spec {
                view.spec = spec;
            }
        }
        self.store.mark_saved(id).map_err(SaveError::Store)
    }

    /// 普通保存（`ctrl-s`）：写回文档**当前**路径，不换路径、不换标题。
    ///
    /// 与 [`Self::save_as`] 的分工：`save_as` 负责"给它一个新落点"（换路径 + 换规格 + 换标题），
    /// 这里只管"覆盖原文件"。没有路径（新建查询 / 未命名草稿）→ [`SaveError::NoPath`]，
    /// 由调用方引导去另存为，而不是替它猜一个文件名。
    ///
    /// 返回落盘用的路径：上层拿它做提示（"已保存到 …"）与后续属性面板刷新。
    pub fn save(&mut self, id: &DocumentId, body: &str) -> Result<PathBuf, SaveError> {
        if !self.views.contains_key(id) {
            return Err(SaveError::Unknown(id.clone()));
        }
        if !self.lock(id).can_edit() {
            return Err(SaveError::ReadOnly);
        }
        let Some(path) = self.store.get(id).and_then(|doc| doc.path().cloned()) else {
            return Err(SaveError::NoPath);
        };
        let target = path.display().to_string();
        let format = self
            .store
            .get(id)
            .map(|doc| doc.format())
            .unwrap_or_default();
        self.ports
            .file
            .write(&target, body, format)
            .map_err(SaveError::Write)?;
        self.refresh_disk_bytes(id, &target);
        self.store.mark_saved(id).map_err(SaveError::Store)?;
        Ok(path)
    }

    /// `Save with Encoding`（VSCode 同名词）：按调用方指定的格式写回**当前路径**，
    /// 成功后再把文档的磁盘格式改成它 —— 否则下次普通保存又回到旧编码。
    pub fn save_with(
        &mut self,
        id: &DocumentId,
        body: &str,
        format: FileFormat,
    ) -> Result<PathBuf, SaveError> {
        if !self.views.contains_key(id) {
            return Err(SaveError::Unknown(id.clone()));
        }
        if !self.lock(id).can_edit() {
            return Err(SaveError::ReadOnly);
        }
        let Some(path) = self.store.get(id).and_then(|doc| doc.path().cloned()) else {
            return Err(SaveError::NoPath);
        };
        let target = path.display().to_string();
        self.ports
            .file
            .write(&target, body, format)
            .map_err(SaveError::Write)?;
        if let Some(doc) = self.store.get_mut(id) {
            doc.set_format(format);
        }
        self.refresh_disk_bytes(id, &target);
        self.store.mark_saved(id).map_err(SaveError::Store)?;
        Ok(path)
    }

    /// `Reopen with Encoding`：按指定编码重新解码磁盘内容，替换缓冲区并把格式改成「实际识别到的」。
    ///
    /// 与 [`Self::reload`] 的唯一差别是解码口径（这里强制用 `encoding`，不重新嗅探）；
    /// 调用方负责在脏文档上先确认（重开等于丢弃未保存改动）。
    pub fn reopen_with(
        &mut self,
        id: &DocumentId,
        encoding: Encoding,
        text: &mut dyn DocumentText,
    ) -> Result<(), ReloadError> {
        if self.store.get(id).is_none() {
            return Err(ReloadError::Unknown(id.clone()));
        }
        if self.tier(id).read_only() {
            return Err(ReloadError::Unloaded);
        }
        let Some(path) = self.store.get(id).and_then(|doc| doc.path().cloned()) else {
            return Err(ReloadError::NoPath);
        };
        let target = path.display().to_string();
        let loaded = self
            .ports
            .file
            .read_with(&target, encoding)
            .map_err(ReloadError::Read)?;
        text.set_text(id, &loaded.text);
        if let Some(doc) = self.store.get_mut(id) {
            doc.set_format(loaded.format);
        }
        self.refresh_disk_bytes(id, &target);
        self.store.mark_saved(id).map_err(ReloadError::Store)?;
        Ok(())
    }

    /// 用磁盘当前内容替换缓冲区并清脏（草稿箱「照磁盘重载」）。
    ///
    /// 顺序与旧实现同口径：**先读盘、再改缓冲区、最后清脏**——读失败的一步不能留下
    /// "已经同步"的假状态。文本落地走 `DocumentText` 端口（与打开文件同一条写口），
    /// 视图侧由调用方在写回之后翻脏标。
    pub fn reload(
        &mut self,
        id: &DocumentId,
        text: &mut dyn DocumentText,
    ) -> Result<(), ReloadError> {
        if self.store.get(id).is_none() {
            return Err(ReloadError::Unknown(id.clone()));
        }
        // 超大文件当初就没把内容读进来：重载会破功（200 MiB 全文进内存），与打开同一条口径
        if self.tier(id).read_only() {
            return Err(ReloadError::Unloaded);
        }
        let Some(path) = self.store.get(id).and_then(|doc| doc.path().cloned()) else {
            return Err(ReloadError::NoPath);
        };
        let target = path.display().to_string();
        let loaded = self.ports.file.read(&target).map_err(ReloadError::Read)?;
        text.set_text(id, &loaded.text);
        if let Some(doc) = self.store.get_mut(id) {
            doc.set_format(loaded.format);
        }
        self.refresh_disk_bytes(id, &target);
        self.store.mark_saved(id).map_err(ReloadError::Store)?;
        Ok(())
    }

    fn open_query(
        &mut self,
        request: OpenRequest,
        sql: String,
        run: bool,
        text: &mut dyn DocumentText,
    ) -> Result<Opened, OpenError> {
        let sql = sql.trim();
        if sql.is_empty()
            && let Some(id) = self.reusable_query(request.conn.as_ref(), text)
        {
            let run = if run {
                Some(self.run_all(&id, text).map_err(OpenError::Run)?)
            } else {
                None
            };
            return Ok(Opened {
                id,
                how: How::Reused,
                run,
            });
        }
        let bind = match request.conn.as_ref() {
            Some(conn) => SessionBind::new(
                Some(ExecTarget::Connection(conn.clone())),
                Presentation::Dock,
            )
            .map_err(OpenError::Bind)?,
            None => SessionBind::readonly(),
        };
        let id = self.store.new_untitled();
        self.views.insert(
            id.clone(),
            DocView {
                spec: SQL_PRESET.spec,
                mode: Mode::Sql,
                title: "未命名查询".to_string(),
                bind,
                read_only: false,
                tier: FileTier::Normal,
                schema: None,
            },
        );
        if !sql.is_empty() {
            text.set_text(&id, &append_sql("", sql));
        }
        let run = if run && !sql.is_empty() {
            Some(self.run_all(&id, text).map_err(OpenError::Run)?)
        } else {
            None
        };
        Ok(Opened {
            id,
            how: How::New,
            run,
        })
    }

    fn open_file(
        &mut self,
        path: String,
        text: &mut dyn DocumentText,
        read_only: bool,
        conn: Option<ConnRef>,
    ) -> Result<Opened, OpenError> {
        let existing = self
            .store
            .docs()
            .iter()
            .find(|doc| doc.path().map(|p| p.display().to_string()).as_deref() == Some(&path))
            .map(|doc| doc.id().clone());
        if let Some(id) = existing {
            self.store.activate(&id).map_err(|_| {
                OpenError::File(ContractError::new(format!("无法激活已打开的文档: {id}")))
            })?;
            return Ok(Opened {
                id,
                how: How::AlreadyOpen,
                run: None,
            });
        }
        // 档位判定在**读盘之前**：`Huge` 不读内容，是这一档唯一能兑现的承诺
        // （200 MiB 全文进内存 + 内核整篇扫描会把整个工作台拖死）。取不到大小
        // （文件不存在 / 无权限）按 `Normal` 走，让下面的 `read` 报真实错误。
        let size = self.ports.file.size(&path).ok();
        let tier = size.map(FileTier::for_size).unwrap_or(FileTier::Normal);
        let loaded = if tier.read_only() {
            None
        } else {
            Some(self.ports.file.read(&path).map_err(OpenError::File)?)
        };
        // 超大文件没读内容 → 格式未知，留默认（UTF-8 / LF）；不许拿它冒充「已识别」
        let format = loaded
            .as_ref()
            .map(|loaded| loaded.format)
            .unwrap_or_default();
        let content = loaded.map(|loaded| loaded.text).unwrap_or_default();
        // 分析笔记（`.rdsnote`）正文是「会话 + 单元序列」的 JSON：必须按单元序列打开
        // （与 `Preset::ANALYSIS` 同口径，`DocSpec::cells`）。按扩展名高亮表打开会退化成
        // "一份文本"，笔记模式（单元列表 / 每单元执行）整个不生效。
        // 认不出的扩展名 → `自动（按扩展名）`：正文层拿文档名去 syntect 的语法集里查，
        // 查得到就上色、查不到只剩渲染 + 缩进折叠。**不是**落进纯文本：纯文本是"用户主动关色"，
        // 自动是"我不知道这是什么，但语法集可能知道"（VSCode 的 auto-detect 同一模型）。
        let spec = if is_notebook(&path) {
            editor_model::spec::preset::ANALYSIS.spec
        } else {
            let registry = LangRegistry::new();
            registry
                .by_path(&path)
                .map(|profile| DocSpec::single(profile.id))
                .unwrap_or_else(|| DocSpec::single(editor_model::lang::registry::AUTO))
        };
        // 打开时就带连接的文档（草稿带绑定 / 发起方判定）：绑成「连这条库 + 结果进底部 dock」。
        // 不带连接 = 只读 / 编辑，不出现执行控件（`SessionBind::readonly()` 的既定语义）。
        let bind = match conn {
            Some(conn) => SessionBind::new(Some(ExecTarget::Connection(conn)), Presentation::Dock)
                .map_err(OpenError::Bind)?,
            None => SessionBind::readonly(),
        };
        let id = DocumentId::new(format!("file:{path}"));
        let title = file_title(&path);
        let mut doc = Doc::new(id.clone(), Some(PathBuf::from(&path)));
        doc.set_format(format);
        doc.set_disk_bytes(size);
        self.store.open(doc);
        self.views.insert(
            id.clone(),
            DocView {
                spec,
                mode: Mode::infer(spec.shape(), spec.lang()),
                title,
                bind,
                // 只存调用方的"只看不改"请求；超大档的只读由 `lock()` 从 `tier` 现算。
                // 折进来会把"档位"和"用户要求"混成同一个布尔，`LockCause` 就归不了因
                // （内容没读进来、写回去等于清空文件，这条保证由 `lock().can_edit()` 兑现）。
                read_only,
                tier,
                schema: None,
            },
        );
        // 超大文件不往视图写内容（空串会覆盖掉"没加载"这个事实，也让占用真的变小）
        if !tier.read_only() {
            text.set_text(&id, &content);
        }
        Ok(Opened {
            id,
            how: How::New,
            run: None,
        })
    }

    /// 存盘 / 重载之后刷新文档的磁盘字节数（取不到就保留旧值，不清空）
    fn refresh_disk_bytes(&mut self, id: &DocumentId, target: &str) {
        if let Ok(bytes) = self.ports.file.size(target)
            && let Some(doc) = self.store.get_mut(id)
        {
            doc.set_disk_bytes(Some(bytes));
        }
    }

    /// 可复用的查询文档：未命名 + SQL + 内容空 + 同一绑定（多一条都不复用）
    fn reusable_query(
        &self,
        conn: Option<&ConnRef>,
        text: &dyn DocumentText,
    ) -> Option<DocumentId> {
        let expected = conn.map(|c| ExecTarget::Connection(c.clone()));
        self.store
            .docs()
            .iter()
            .find(|doc| {
                doc.path().is_none()
                    && self
                        .views
                        .get(doc.id())
                        .map(|view| view.spec.lang() == SQL)
                        .unwrap_or(false)
                    && text
                        .text(doc.id())
                        .map(|body| body.trim().is_empty())
                        .unwrap_or(true)
                    && self
                        .views
                        .get(doc.id())
                        .map(|view| view.bind.exec() == expected.as_ref())
                        .unwrap_or(false)
            })
            .map(|doc| doc.id().clone())
    }
}
