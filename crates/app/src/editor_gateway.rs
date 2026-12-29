// 责任: 把 M5-2 的 `EditorAdapter`（文档 / 执行 / 打开语义）与 M5-3a 的 `EditorView`（渲染）
// 装成工作台接缝 `workbench::editor_seam::EditorGateway` 的实现——这是"插座被插上"的那一侧。
//
// 边界：
//   - 工作台只认接缝类型（不透明 `DocKey` + `AnyElement`），本模块是唯一解释 `DocKey` 的地方；
//   - 文档身份 / 规格 / 只读位归 `EditorAdapter`，文本归 `EditorView` 的编辑内核；
//     本层只持有"文档 → 视图实体"的对照表，不缓存第二份文本；
//   - 命令出口两个：变更出口只记脏标；命令出口里 `run.*` 三条走执行入口（取段 → 提交 → 登记 → 排泵），
//     其余 Host 命令仍按 M6a-2 的落地档处理（未接行为仍是已知缺口，不是"按钮坏了"）；
//
// 已知缺口（写在这里而不是悄悄兜底）：
//   - 未保存拦截依赖 `documents().dirty`，而「当前有未保存改动」的判定只覆盖
//     "打开后被用户改动"（视图变更出口 → `EditorAdapter::mark_changed`）；
//     保存成功后翻回 false 要走 `mark_saved`，该路径（保存链）尚未接到新栈。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use editor_model::channel::ExecChannel;
use editor_model::command::SpecView;
use editor_model::contract::svc::{ConnectionPort, MetaPort, MetadataPort, TableInfo};
use editor_model::ids::{ConnRef, DocumentId, LangId};
use editor_model::limits::FileTier;
use editor_model::meta::types::{
    BindingIntent, ConnFingerprint, CursorSpot, FoldSpan, Pinned, Selection,
};
use editor_model::recovery::SavedDoc;
use editor_model::result::{Placement, ResultKind};

use crate::editor_ports::WorkbenchSessions;
use crate::sql_supply::install_sql_supply;
use editor_model::lang::LangProfile;
use editor_model::lang::registry::{LangRegistry, PLAIN_PROFILE};
use editor_model::session::{ExecTarget, Presentation, SessionBind};
use editor_model::spec::DocSpec;
use editor_model::spec::mode::Mode;
use editor_services::sql::channel::menu_items;
use editor_services::sql::completion::{CatalogCache, Lookup};
use editor_services::sql::diagnostics::{DiagLevel as SqlDiagLevel, diagnose_catalog};
use editor_services::sql::executor::ChannelSwitch;
use editor_services::sql::metadata::{Catalog, catalog_from_port};
use editor_services::sql::scope::{self, RunScope, RunTarget};
use editor_ui::body::decorations::DiagnosticLevel;
use editor_ui::body::diagnostics::Diag;
use editor_ui::chrome::DialectChoice;
use editor_ui::chrome::status_bar::backend_label;
use editor_ui::chrome::toolbar_right::ChannelOption;
use editor_ui::panel::{
    DocView, EditorPanel, EditorView, EditorViewEvent, HostCommand, HostCommandArgs, SessionView,
};
use gpui_kit::component::dock::{DockArea, DockPlacement, panel_handle};
use gpui_kit::{App, AppContext as _, Entity, IntoElement as _, Subscription, WeakEntity, Window};
use workbench::editor_seam::{
    DocCommandSlot, DocKey, DocPreset, DocTier, DocumentFace, EditorGateway, EditorSignal,
    EditorSignalSeat, ExportPathSlot, OpenedDoc, PanelFactory, RevealObjectSlot, SaveProblem,
};

use crate::editor_adapter::{
    DocumentText, EditorAdapter, How, OpenRequest, RunError, SaveError, append_sql,
};
use crate::editor_cell_outputs::CellOutputs;
use crate::editor_exec_pump::ExecPump;
use crate::editor_result_edit::EditInputs;
use crate::editor_result_exec::{PanelFacts, PanelWrite, Plan, Reply, active_entry, plan};
use crate::editor_result_store::EditorResultStore;
use crate::editor_result_view::{EditorResultHost, OpenResultSqlPort};
use crate::editor_run::{
    Ran, RunCommand, cell_at, cell_run_id, cell_run_index, executable_cells, explain_code,
    target_for,
};
use editor_runtime::exec::policy::{BatchAction, BatchPolicy};
use editor_runtime::notebook::{NotebookRunner, RunCell};
use result_panel::ports::ResultRequest;

/// 新建查询兜底规格（适配器没给规格时用；正常路径必有规格）
const SQL_SPEC: DocSpec = DocSpec::single(editor_model::lang::registry::SQL);

/// 一份文档「全部运行」的在途状态
///
/// 只有三样东西：判据（`runner`）、这一批跑的文本快照（`text`）、在等谁（`current`）。
/// 代码不在这里另外存一份——提交时按格号从快照里切（`EditorAdapter::run_cell` 就是按格号切的），
/// 排程器（`NotebookRunner`）只回答"下一格是谁 / 还要不要跑"。
struct NotebookRun {
    runner: NotebookRunner,
    /// 按下「全部运行」那一刻的整篇文本：这一批跑的就是这份快照。运行中继续编辑不改这一批
    /// （改正文只会让已出的卡标陈旧，见 `CellOutputs::rescan`），否则"第 3 格"会在跑到一半时变味
    text: String,
    /// 已提交、等终态的那一格（0 基；`None` = 此刻没在等）
    current: Option<usize>,
}

/// 命令出口与执行入口共享的那一份状态
///
/// 为什么单独包一层：`EditorView` 的命令出口是个 `'static` 闭包，它要按 `DocumentId`
/// 找回同一批视图 / 宿主 / 泵；把这些 `Rc` 再套一层 `Rc<Entry>`，闭包只借一份弱引用，
/// 不复制也不造第二真相（两份 `views` 一旦分叉，"打了字却找不到面板"就会变成静默 bug）。
struct Entry {
    adapter: Rc<RefCell<EditorAdapter>>,
    views: Rc<RefCell<HashMap<DocumentId, Entity<EditorView>>>>,
    panels: Rc<RefCell<HashMap<DocumentId, Entity<EditorResultHost>>>>,
    /// 执行回执泵：装配点后到（`editor_install` 装完适配器才有通道），未装 = `None`
    pump: RefCell<Option<Rc<RefCell<ExecPump>>>>,
    /// 格账（与泵**同一份** `Rc`，不是第二本账）
    ///
    /// 为什么要多存一个句柄：逐格「全部运行」的续跑是在 `ExecPump::pump` 的调用栈里发生的
    /// （终态 → `advance_sink` → 本网关 → 提交下一格），那一刻泵自己正被 `borrow_mut` 持有，
    /// 再去 `pump.borrow()` 就是 `RefCell already mutably borrowed`。格账是独立的一层
    /// `RefCell`，直接拿这份 `Rc` 才不碰泵的借用。
    cells: RefCell<Option<Rc<RefCell<CellOutputs>>>>,
    /// 结果存储（弱引用）：结果区重查要看「当前结果集的原 SQL 与连接」，而这份存储归网关持有；
    /// 弱引用避免 `Entry ← 网关 ← store` 成环。
    store: Weak<RefCell<EditorResultStore>>,
    /// 文档命令口（宿主类命令 → 工作台）：装配点后到，未装 = `None`（按"未接线"丢弃）
    doc_slot: RefCell<DocCommandSlot>,
    /// 诊断端口的同一份引用（`Rc` 共享而不是复制）：执行计划要按**绑定连接的方言**拼前缀，
    /// 而命令出口是 `Entry`、端口装在网关上——两边必须看同一份，才不会被换成两套口径。
    diag_ports: Rc<RefCell<Option<DiagPorts>>>,
    /// 目录缓存（与网关同一份）：静态分析面板（列血缘）要穿透基表列，
    /// 必须读**诊断 / 补全看的那一代目录**，不能另建一套 TTL 与代际。
    catalogs: Rc<RefCell<CatalogCache>>,
    /// 便携层读口（与网关同一份）：方言初值要读 `DocMeta.dialect`，而语言切回 `sql` 的重算
    /// 发生在视图订阅的回调里（那里只拿得到 `Entry`，拿不到网关）
    meta: Option<Rc<dyn MetaPort>>,
    /// 批量执行待发队列（每份文档一条 FIFO）：一条提交出去，回执泵收到终态后再发下一条。
    ///
    /// 为什么不一次并发提交：同一连接的会话内并发语句会串话（事务 / `SET` / 临时表这类
    /// 会话级状态互相污染），批量执行的口径是**逐条独立、顺序提交、失败不中断**（P4）。
    batch: RefCell<HashMap<DocumentId, VecDeque<RunTarget>>>,
    /// 「全部运行」的逐格排程（每份文档一份；表里没有 = 这份文档没在跑"全部"）
    ///
    /// 与 `batch` 分开存：批量是"整篇按语句切"，逐格是"按 `# %%` 切"，两套切分不共用队列
    /// ——共用的话一条通路的清队会把另一条的在途批次一起清掉。
    notebook: RefCell<HashMap<DocumentId, NotebookRun>>,
    /// 执行通道开关（与网关同一份 `Rc`）：`sql.channel` 的命令出口在 `Entry`，
    /// 而开关是装配点注入到网关的——两边必须看同一个槽，否则切了通道命令侧仍是旧档。
    channel_switch: Rc<RefCell<Option<ChannelSwitch>>>,
    /// 在飞句柄（每份文档最近一次提交的那条）：`editor.stop` 要拿到它才能请求中断。
    ///
    /// 为什么不在提交点就地取消、非要记下来：中断是**另一拍**的用户动作（用户看着
    /// "执行中"再按停止），提交点早已退栈。终态信封到达时按句柄清掉（见
    /// `advance_batch_queue`），所以表里留着的就是"还在跑"的那条。
    inflight: RefCell<HashMap<DocumentId, String>>,
    /// 「遇错即停」开关（每份文档一条；表里没有 = 关，与 `BatchPolicy::default()` 同档）
    ///
    /// 真相在这一份：菜单勾选态是面板快照（`EditorPanel::stop_on_error`），由本表回写；
    /// 读它的是「全部运行」建排程器那一步（`BatchPolicy::from_stop_on_failure`）。
    /// 不落盘：这是会话内的执行策略，先给出口，持久化另属设置项（未做）。
    stop_on_error: RefCell<HashMap<DocumentId, bool>>,
    /// 结果区两条 I/O 口（与网关同一份）：换绑要重装跳转落点，而落点插座在网关字段上
    result_io: Rc<RefCell<Option<ResultIoSlots>>>,
    /// 自身的弱引用（构造后由网关回填；`session.bind` 重装 SQL 供给层要造
    /// `completion_source` / `jump_sink` 这两个以 `Weak<Entry>` 为根的闭包）
    weak_self: RefCell<Weak<Entry>>,
}

/// 接缝的实现：适配器 + 文档 → 面板实体对照表。
pub struct AppEditorGateway {
    adapter: Rc<RefCell<EditorAdapter>>,
    views: Rc<RefCell<HashMap<DocumentId, Entity<EditorView>>>>,
    /// SQL 文档的上下组合（编辑器 + 结果区）：只有它进 Dock，通用文本仍挂裸编辑器。
    /// 与 `views` 分开存：文本读口 / 光标读口按 `DocumentId` 找 `EditorView`，
    /// 不该为了"这份有没有结果区"去读宿主再往里钻一层。
    panels: Rc<RefCell<HashMap<DocumentId, Entity<EditorResultHost>>>>,
    /// 命令出口用的同一批 Rc（不另存一份状态，只借引用）
    entry: Rc<Entry>,
    /// 结果存储：按 `DocumentId` 分槽，一份进程内共用（回执泵写入、宿主投影）
    store: Rc<RefCell<EditorResultStore>>,
    /// 文档元数据口（本机记忆写回用；`None` = 未装，则保存 / 关闭时不记位置）
    meta: Option<Rc<dyn MetaPort>>,
    /// 每份文档的信号座（工作台订阅这一份；惰性建立 → 没订阅过的文档不占一个实体）
    seats: Rc<RefCell<HashMap<DocumentId, Entity<EditorSignalSeat>>>>,
    /// 座背后的上游订阅（必须与座同生共死：订阅一被丢，工作台就再也收不到信号）
    seat_subs: Rc<RefCell<HashMap<DocumentId, Subscription>>>,
    /// 语言落盘订阅（每份挂过面板的文档一份：视图 `LanguageChanged` → 适配器规格 +
    /// 便携层 `DocMeta.language`）。与 `seat_subs` 分开：座是惰性建立的工作台通道，
    /// 语言落盘必须从面板建好那一刻就接上，不等有人来订阅状态。
    lang_subs: Rc<RefCell<HashMap<DocumentId, Subscription>>>,
    /// 模式订阅（每份挂过面板的文档一份：视图 `ModeChanged` → 解绑 / 按便携层
    /// `DocMeta.binding` 指纹重连）。与 `lang_subs` 分开的理由相同：从面板建好那刻就接上。
    mode_subs: Rc<RefCell<HashMap<DocumentId, Subscription>>>,
    /// 方言落盘订阅（每份挂过面板的文档一份：视图 `DialectChanged` → 便携层
    /// `DocMeta.dialect`）。与上面两份分开的同一理由：从面板建好那刻就接上。
    dialect_subs: Rc<RefCell<HashMap<DocumentId, Subscription>>>,
    /// 书签落盘订阅（每份挂过面板的文档一份：视图 `BookmarksChanged` → 便携层
    /// `DocMeta.bookmarks`）。与上面三份分开的同一理由：从面板建好那刻就接上，
    /// 否则关掉面板前打的最后一个书签不会落盘。
    bookmark_subs: Rc<RefCell<HashMap<DocumentId, Subscription>>>,
    /// 工具栏「设为默认」订阅（每份挂过面板的文档一份：视图 `ToolbarDefaultRequested`
    /// → 设置库 `editor.toolbar_default`）。存的是**全局默认**，不是这份文档的偏好——
    /// 但订阅本身仍随文档挂/摘，理由同上面几份：从面板建好那刻就接上。
    toolbar_default_subs: Rc<RefCell<HashMap<DocumentId, Subscription>>>,
    /// 中央 Dock 的弱句柄（`mount` 时记下；`close` / `discard` 要靠它摘面板）
    area: Rc<RefCell<Option<WeakEntity<DockArea>>>>,
    /// 执行成功回执（接缝 `take_exec_receipts` 的源）：回执泵每帧把"跑成功的文档"
    /// 推进来，工作台每秒取一次（草稿元数据回写）。只存 `DocKey`，不存结果。
    exec_receipts: Rc<RefCell<Vec<DocKey>>>,
    /// 诊断要的两个端口（元数据 + 连接方言）：装配点后到；未装 = 不算诊断（词法层也不做，
    /// 与旧实现"语言服务没起就不出波浪线"同一退化）
    diag_ports: Rc<RefCell<Option<DiagPorts>>>,
    /// 目录缓存：诊断与补全共用一份口径（TTL / 代际 / 失效走 `CatalogCache`）
    catalogs: Rc<RefCell<CatalogCache>>,
    /// 上一次诊断的指纹：文本与目录代际都没变就不重复解析（1s 一拍不能变成每秒全量解析）
    diag_fingerprint: RefCell<Option<DiagFingerprint>>,
    /// 结果区两条 I/O 口（M7-3-4b-2b-2）：导出选路径 + 引用页导航定位。
    ///
    /// 存的是**插座**而不是回调：工作台在首帧装配（`init_workspace`）里才注入，
    /// 而本口在 `editor_install` 之后就建好了——共用 `Rc<RefCell<Option<..>>>` 才能后装先见
    /// （与 `attach_doc_commands` 同一条理由）。
    ///
    /// 外面再包一层 `Rc`：编辑器的跳转定义（`sql_supply` 里的 `show_document` 钩子）要在
    /// **订阅闭包里**读这份插座，闭包活得比装配点还久，`RefCell` 的借用出不去。
    result_io: Rc<RefCell<Option<ResultIoSlots>>>,
    /// 结果集“在 SQL 编辑器打开来源 SQL”出口；装配点用弱网关回填。
    open_result_sql: Rc<RefCell<Option<OpenResultSqlPort>>>,
    /// Dock 文档标签 ✕ 的带 key 关闭口插座（工作台首帧注入；见 `attach_document_close`）。
    doc_close_slot: RefCell<Option<workbench::editor_seam::DocumentCloseSlot>>,
    /// 执行通道开关（宿主侧唯一可改通道的入口；`editor_install` 装配后注入）
    ///
    /// 为什么用插座：`assemble_exec` 在 `editor_install` 里跑，网关紧接着建，
    /// 但 `EXEC` 是 `OnceLock`（只能 set 一次），句柄得先取出来再交出去。
    channel_switch: Rc<RefCell<Option<ChannelSwitch>>>,
    /// 会话作用域：装配那一刻的项目身份（`""` = 未打开项目）。
    ///
    /// 与 `WorkbenchMeta::with_root` 同一口径——快照而不是每次现读，切项目由上层重装
    /// 网关。`RefCell` 是因为网关以 `Rc<Self>` 共享，装配点在构造之后才注入。
    project_id: RefCell<String>,
    /// 控制台档的文档（`open_console` 开出，`save_as` 成功后退役）。
    ///
    /// 为什么用旁表而不是改编辑器文档模型：编辑器不认"控制台"这个概念，它的文档
    /// 只有"有没有路径"；而控制台真正特殊的是**寿命**（关即丢 / 不进会话 / 不收成草稿），
    /// 那是宿主与工作台的事。旁表随 `close_inner` 一起清，不会漏键。
    transient: Rc<RefCell<HashSet<DocumentId>>>,
}

/// 结果区 I/O 的两支插座（由工作台经端口注入，能力本身只在工作台那层）
#[derive(Clone)]
pub struct ResultIoSlots {
    /// 导出选路径（`rfd` 保存对话框在工作台）
    pub export_path: workbench::editor_seam::ExportPathSlot,
    /// 导出选目录（分区 / 多文件导出的文件夹对话框，同样在工作台）
    pub export_dir: workbench::editor_seam::ExportDirSlot,
    /// 引用页「打开目标对象」→ 导航树定位（`Shared::request_reveal`）
    pub reveal_object: workbench::editor_seam::RevealObjectSlot,
    /// 「进入分析引擎」→ 工作台开窗（表名 + 注释 + 临时 / 持久两档）
    pub engine_table: workbench::editor_seam::EngineTableSlot,
    /// 结果集整表洞察 → 工作台打开洞察取样面板。
    pub insight_result_set: workbench::editor_seam::InsightResultSetSlot,
}

/// 诊断链路要的两个端口
///
/// 为什么与 `meta` 分开存：`meta` 是本机记忆口（保存 / 关窗时写光标位置），
/// 诊断口是"读目录 + 读方言"，两者生命周期独立（无元数据也能保存文档）。
#[derive(Clone)]
struct DiagPorts {
    connection: Arc<dyn ConnectionPort>,
    metadata: Arc<dyn MetadataPort>,
}

/// 上次诊断输入的指纹：同文本 + 同代目录 = 结果必然一样，跳过解析
#[derive(Clone, Debug, PartialEq, Eq)]
struct DiagFingerprint {
    key: DocKey,
    text_len: usize,
    text_hash: u64,
    /// 目录代际（`None` = 未绑连接 / 目录未载）；代际一变，旧诊断就可能过期
    catalog_generation: Option<u64>,
}

impl AppEditorGateway {
    /// 回执泵异步失败回流（补 N5-3 断链）。
    ///
    /// 命令出口的同步拒绝（`Ran::Failed` 等）经 `window.defer` → `EditorView::report_failure`
    /// → `EditorViewEvent::ExecutionFailed` → 信号座 → 工作台唯一红条；但**已提交后**的终态
    /// 失败（如 `CONN_NO_ACTIVE`、执行期错误）由回执泵收集进 `Failure`，此前装配点只写
    /// `tracing::warn!`，用户完全看不到。这里复用同一条视图事件链上屏：同一请求要么同步
    /// 拒绝、要么提交后出泵失败，两条路互斥，不会同一次失败弹两条红条。
    pub(crate) fn report_pump_failure(
        &self,
        failures: &[crate::editor_exec_pump::Failure],
        cx: &mut App,
    ) {
        for failure in failures {
            let Some(view) = self.views.borrow().get(&failure.document).cloned() else {
                tracing::warn!(
                    document = %failure.document,
                    reason = %failure.reason,
                    "泵失败回执到达但没有编辑器视图，仅保留日志"
                );
                continue;
            };
            view.update(cx, |view, cx| {
                view.report_failure(failure.reason.clone(), cx)
            });
        }
    }

    pub fn new(adapter: EditorAdapter) -> Rc<Self> {
        Self::new_with_meta(adapter, None)
    }

    /// 构造时一并装上文档元数据口：保存 / 关闭时把"用到这里"（光标 + 选区）写进本机层。
    ///
    /// 为什么由网关持、而不是塞进 `Ports`：`Ports` 的七槽数被门禁断言钉住，
    /// 而元数据口不属于"打开 / 执行"必需的那七个。
    pub fn new_with_meta(adapter: EditorAdapter, meta: Option<Rc<dyn MetaPort>>) -> Rc<Self> {
        let adapter = Rc::new(RefCell::new(adapter));
        let views = Rc::new(RefCell::new(HashMap::new()));
        let panels = Rc::new(RefCell::new(HashMap::new()));
        let store = Rc::new(RefCell::new(EditorResultStore::new()));
        let diag_ports: Rc<RefCell<Option<DiagPorts>>> = Rc::new(RefCell::new(None));
        let channel_switch: Rc<RefCell<Option<ChannelSwitch>>> = Rc::new(RefCell::new(None));
        let catalogs: Rc<RefCell<CatalogCache>> = Rc::new(RefCell::new(CatalogCache::new()));
        let result_io: Rc<RefCell<Option<ResultIoSlots>>> = Rc::new(RefCell::new(None));
        let open_result_sql: Rc<RefCell<Option<OpenResultSqlPort>>> = Rc::new(RefCell::new(None));
        let entry = Rc::new(Entry {
            adapter: Rc::clone(&adapter),
            views: Rc::clone(&views),
            panels: Rc::clone(&panels),
            pump: RefCell::new(None),
            cells: RefCell::new(None),
            store: Rc::downgrade(&store),
            doc_slot: RefCell::new(workbench::editor_seam::doc_slot()),
            diag_ports: Rc::clone(&diag_ports),
            catalogs: Rc::clone(&catalogs),
            meta: meta.clone(),
            batch: RefCell::new(HashMap::new()),
            notebook: RefCell::new(HashMap::new()),
            channel_switch: Rc::clone(&channel_switch),
            inflight: RefCell::new(HashMap::new()),
            stop_on_error: RefCell::new(HashMap::new()),
            result_io: Rc::clone(&result_io),
            weak_self: RefCell::new(Weak::new()),
        });
        // 回填自引用：命令出口跑在 `Entry` 自己的方法里，拿不到外层的 `Rc`，
        // 只有弱引用够用（供给层闭包要它才能回读目录）
        *entry.weak_self.borrow_mut() = Rc::downgrade(&entry);
        Rc::new(Self {
            adapter,
            views,
            panels,
            store,
            entry,
            meta,
            seats: Rc::new(RefCell::new(HashMap::new())),
            seat_subs: Rc::new(RefCell::new(HashMap::new())),
            lang_subs: Rc::new(RefCell::new(HashMap::new())),
            mode_subs: Rc::new(RefCell::new(HashMap::new())),
            dialect_subs: Rc::new(RefCell::new(HashMap::new())),
            bookmark_subs: Rc::new(RefCell::new(HashMap::new())),
            toolbar_default_subs: Rc::new(RefCell::new(HashMap::new())),
            area: Rc::new(RefCell::new(None)),
            exec_receipts: Rc::new(RefCell::new(Vec::new())),
            diag_ports,
            catalogs,
            diag_fingerprint: RefCell::new(None),
            result_io,
            open_result_sql,
            channel_switch,
            project_id: RefCell::new(String::new()),
            transient: Rc::new(RefCell::new(HashSet::new())),
            doc_close_slot: RefCell::new(None),
        })
    }

    /// 注入会话作用域（装配点调一次；`""` = 未打开项目）。
    ///
    /// 为什么不从 `MetaPort` 反查：会话读写发生在 GPUI 主线程，不能在这里读
    /// `project.json`；而 `meta` 测试假体没有项目根。
    pub fn set_project_id(&self, project_id: impl Into<String>) {
        *self.project_id.borrow_mut() = project_id.into();
    }

    /// 接上诊断要的两个端口（`editor_install` 装配点调用一次）
    ///
    /// 为什么不塞进 `Ports` 七槽：七槽被门禁断言钉住，而诊断不是"打开 / 执行"的必需端口
    /// （缺了只是没有波浪线，不影响任何文档动作）。
    pub fn attach_diagnostics(
        &self,
        connection: Arc<dyn ConnectionPort>,
        metadata: Arc<dyn MetadataPort>,
    ) {
        *self.diag_ports.borrow_mut() = Some(DiagPorts {
            connection,
            metadata,
        });
    }

    /// 接上执行通道开关（`editor_install` 装配后调用一次）
    ///
    /// 有了它工具栏通道格才是真下拉：点一项 → `sql.channel` → 这里改执行器的档 →
    /// 回写视图快照。没有它（老装配 / 测试）通道格退回"只显示"。
    pub fn attach_channel(&self, switch: ChannelSwitch) {
        *self.channel_switch.borrow_mut() = Some(switch);
    }

    /// 接上执行回执泵（`editor_install` 在装配点调用一次；之后执行入口才知道往哪登记）
    pub fn attach_pump(&self, pump: Rc<RefCell<ExecPump>>) {
        // 格账顺手取一份句柄：续跑路径在泵的调用栈里跑，不能再借泵（见 `Entry::cells` 注释）
        let cells = Rc::clone(pump.borrow().cells());
        self.entry.cells.borrow_mut().replace(cells);
        self.entry.pump.borrow_mut().replace(pump);
    }

    /// 批量执行的续跑口（泵的 `advance_sink` 走这里）
    ///
    /// 一条终态信封到账后发下一条；失败只记日志、不抛给泵：泵的回流口不该因为
    /// "下一条发不出去"而中断本帧的其余回执。
    ///
    /// 两条排程共用这一个口，先问逐格（「全部运行」）：它要按句柄里的格号认领，认领到了
    /// 就不再落到 SQL 批队列——同一份文档不可能同时是两种形态，但"谁消化这条终态"必须是
    /// 一个确定的答案，不能两条都试。
    pub fn advance_batch_queue(
        &self,
        id: &DocumentId,
        handle: &str,
        kind: ResultKind,
        reason: &str,
    ) {
        // 终态到了就摘掉在飞句柄：下一拍按「停止执行」不该再指向一条已经结束的执行
        self.entry.clear_inflight(id, handle);
        if self.entry.resume_notebook(id, handle, kind, reason) {
            return;
        }
        if let Err(error) = self.entry.advance_batch(id) {
            tracing::warn!(
                document = id.as_str(),
                error = %error,
                "editor: 批量执行中止（下一条发不出去）"
            );
        }
    }

    /// 接上文档命令口（`editor_install` 装配时把 `Shared` 的那个插座递进来）。
    ///
    /// 递插座而不是递回调：工作台在首帧装配（`init_workspace`）里才注入，而本口在
    /// `editor_install` 之后就建好了——共用一个 `Rc<RefCell<Option<..>>>` 才能后装先见。
    pub fn attach_doc_commands(&self, slot: DocCommandSlot) {
        *self.entry.doc_slot.borrow_mut() = slot;
    }

    /// 接上 Dock 标签 ✕ 的带 key 关闭口插座（`editor_install` 装配时递入 `Shared` 的同一个槽）。
    pub fn attach_document_close(&self, slot: workbench::editor_seam::DocumentCloseSlot) {
        *self.doc_close_slot.borrow_mut() = Some(slot);
    }

    /// 为某个文档的结果区宿主组装 ✕ 关闭回调：绑定文档 id，点击时现取工作台端口
    /// （端口在宿主首帧才注入，故每次调用从插座读，后装先见）。
    fn close_request_for(&self, id: &str) -> Option<crate::editor_result_view::HostCloseRequest> {
        let slot = self.doc_close_slot.borrow().clone()?;
        let id = id.to_string();
        Some(Rc::new(move |window: &mut Window, cx: &mut App| {
            let Some(port) = workbench::editor_seam::document_close(&slot) else {
                return;
            };
            port(DocKey::new(id.as_str()), window, cx);
        }))
    }

    /// 接上结果区 I/O 插座（`editor_install` 装配时递进来；工作台首帧再往里注入端口）。
    ///
    /// 递插座不递回调：与本结构里 `attach_doc_commands` 同一条时序理由（见该函数注释）。
    pub fn attach_result_io(
        &self,
        export_path: ExportPathSlot,
        export_dir: workbench::editor_seam::ExportDirSlot,
        reveal_object: RevealObjectSlot,
        engine_table: workbench::editor_seam::EngineTableSlot,
        insight_result_set: workbench::editor_seam::InsightResultSetSlot,
    ) {
        *self.result_io.borrow_mut() = Some(ResultIoSlots {
            export_path,
            export_dir,
            reveal_object,
            engine_table,
            insight_result_set,
        });
    }

    /// 注入“结果集 SQL 在编辑器打开”出口。
    pub(crate) fn attach_open_result_sql(&self, port: OpenResultSqlPort) {
        *self.open_result_sql.borrow_mut() = Some(port);
    }

    /// 当前三条端口（插座里还没注入时给 `None`：宿主会如实报「未接入」）
    fn result_io_ports(
        &self,
    ) -> (
        Option<workbench::editor_seam::ExportPathPort>,
        Option<workbench::editor_seam::ExportDirPort>,
        Option<workbench::editor_seam::RevealObjectPort>,
        Option<workbench::editor_seam::EngineTablePort>,
        Option<workbench::editor_seam::InsightResultSetPort>,
    ) {
        match self.result_io.borrow().as_ref() {
            Some(slots) => (
                slots.export_path.borrow().clone(),
                slots.export_dir.borrow().clone(),
                slots.reveal_object.borrow().clone(),
                slots.engine_table.borrow().clone(),
                slots.insight_result_set.borrow().clone(),
            ),
            None => (None, None, None, None, None),
        }
    }

    /// 结果存储（与回执泵共用同一份：泵写入、宿主投影，不各建一份）
    pub fn result_store(&self) -> Rc<RefCell<EditorResultStore>> {
        Rc::clone(&self.store)
    }

    /// 把书签 gutter 两档（悬停说明 / 常显列）重灌到所有**已打开**的编辑视图（刀 3）。
    ///
    /// 由工作台经 `Shared::bookmark_options` 插座在设置变更时调入（`editor_install` 装配）。
    /// 与 [`Self::reapply_result_style`] 同一条纪律：先克隆句柄再 `update`（视图回调可能
    /// 反过来读 `views` 表）。两档都是投影参数，不碰书签集合，所以不需要回写便携层。
    pub fn reapply_bookmark_options(&self, cx: &mut App) {
        let hover_note = settings::SettingsService::bookmark_hover_note(cx);
        let always_column = settings::SettingsService::bookmark_column(cx);
        let views: Vec<Entity<EditorView>> = self.views.borrow().values().cloned().collect();
        for view in views {
            view.update(cx, |view, view_cx| {
                view.set_bookmark_options(hover_note, always_column, view_cx);
            });
        }
    }

    /// 把「显示行号」重灌到所有**已打开**的编辑视图（设置 `editor.show_line_numbers`）
    ///
    /// 旧栈在 `EditorHostPanel::render` 里读设置直接落内核 `set_line_number`（元素建构器
    /// `Input::line_number` 每帧写回），新栈此前**零消费点**：开关看着能用，行号槽照旧。
    /// 与 `reapply_edit_prefs` 同一条纪律：先克隆句柄再 `update`；视图只记期望值，
    /// 内核落值在正文渲染时做（`set_line_number` 要 `Window`）。
    pub fn reapply_line_numbers(&self, cx: &mut App) {
        let on = settings::SettingsService::show_line_numbers(cx);
        let views: Vec<Entity<EditorView>> = self.views.borrow().values().cloned().collect();
        for view in views {
            view.update(cx, |view, view_cx| view.set_line_numbers(on, view_cx));
        }
    }

    /// 把编辑行为三开关（自动换行 / 自动闭合括号 / 智能缩进）重灌到所有**已打开**的编辑视图
    /// （刀 D-14）。
    ///
    /// 由工作台经 `Shared::bookmark_options` 插座在设置变更时一并调入（该插座本来就随任何
    /// 设置改动触发，不为这两档单开一条插座——多一条插座就多一处要记得调）。
    /// 与 [`Self::reapply_bookmark_options`] 同一条纪律：先克隆句柄再 `update`。
    /// 视图只记期望值，真正的内核落值在正文渲染时做（三个 setter 都要 `Window`）。
    pub fn reapply_edit_prefs(&self, cx: &mut App) {
        let prefs = editor_ui::body::EditPrefs {
            soft_wrap: settings::SettingsService::soft_wrap(cx),
            auto_close: settings::SettingsService::auto_close(cx),
            smart_indent: settings::SettingsService::smart_indent(cx),
        };
        let views: Vec<Entity<EditorView>> = self.views.borrow().values().cloned().collect();
        for view in views {
            view.update(cx, |view, view_cx| {
                view.set_edit_prefs(prefs, view_cx);
            });
        }
    }

    /// 把折叠开关（`editor.show_folds` / `show_folding_controls` / `indent_folding` /
    /// `fold_open_keywords` / `fold_close_keywords`）重灌到所有**已打开**的编辑视图（折叠接线刀）。
    ///
    /// 与 [`Self::reapply_bookmark_options`] / [`Self::reapply_edit_prefs`] 共用工作台那条
    /// 设置变更插座（不为这几项单开一条）。覆盖层（缩进 / 自定义关键字）决定**候选**，
    /// 正文收到就重装高亮工厂；总开关与箭头显示时机由正文渲染时落内核
    /// （`set_folding` / `set_fold_controls`）。
    pub fn reapply_fold_options(&self, cx: &mut App) {
        let options = fold_options_from_settings(cx);
        let views: Vec<Entity<EditorView>> = self.views.borrow().values().cloned().collect();
        for view in views {
            view.update(cx, |view, view_cx| {
                view.set_fold_options(options.clone(), view_cx);
            });
        }
    }

    /// 把结果集样式偏好的改动重灌到所有**已打开**的结果区宿主（M7 F-1）。
    ///
    /// 由工作台经 `Shared::result_style` 插座在设置变更时调入（`editor_install` 装配）。
    /// 没有打开的 SQL 文档 = 无事可做：下次打开时 `EditorResultHost::new` 会按最新设置建面板。
    ///
    /// 先克隆一遍句柄再 `update`：`panels` 的 `RefCell` 不能跨越实体更新持有——宿主在
    /// 重灌期间的回调可能反过来读这张表（`BorrowMutError`）。
    pub fn reapply_result_style(&self, cx: &mut App) {
        let hosts: Vec<Entity<EditorResultHost>> = self.panels.borrow().values().cloned().collect();
        for host in hosts {
            host.update(cx, |host, cx| host.reapply_result_style(cx));
        }
    }

    /// 记一条"这份文档执行成功了"（回执泵的成功回流口调用；同一拍内去重）。
    ///
    /// 传 `DocumentId` 而不是 `DocKey`：泵手里只有文档 id，`DocKey` 的解释权在本模块
    /// （与 `id_of` 互逆）。没开视图的文档也照收——工作台取回执后会用 `documents()`
    /// 对齐，查不到的文档自然被跳过。
    pub fn push_execution_succeeded(&self, document: &DocumentId) {
        let key = DocKey::new(document.as_str());
        let mut receipts = self.exec_receipts.borrow_mut();
        if !receipts.contains(&key) {
            receipts.push(key);
        }
    }

    /// 把一条终态回执的审计徽标写进该文档的面板状态栏（C6e；回执泵的审计回流口调用）
    ///
    /// 文案原样交 `EditorView::set_audit`（它自己判"变没变"，没变不发事件）；文档没挂面板时
    /// 什么都不做——徽标是"当下这一次"的展示快照，不为它留副本。
    pub fn push_audit(&self, document: &DocumentId, audit: Option<&str>, cx: &mut App) {
        let view = self.views.borrow().get(document).cloned();
        let Some(view) = view else {
            return;
        };
        view.update(cx, |view, view_cx| {
            view.set_audit(audit.map(str::to_string), view_cx)
        });
    }

    /// 关一份文档的两档（`discard = true` 是用户已确认「不保存」，不看脏标）。
    ///
    /// 顺序有意：**先摘 Dock 面板**。Dock 移除会回调面板自己的 `on_removed`，
    /// 那时面板实体还必须在各表里（否则后续对尸体的更新会 panic）；摘完再清数据。
    fn close_inner(
        &self,
        key: &DocKey,
        window: &mut Window,
        cx: &mut App,
        discard: bool,
    ) -> Result<(), String> {
        let id = id_of(key);
        if !discard {
            let dirty = self
                .adapter
                .borrow()
                .store()
                .get(&id)
                .map(|doc| doc.is_dirty())
                .unwrap_or(false);
            if dirty {
                return Err(format!("文档有未保存改动，先保存再关闭：{}", key.as_str()));
            }
        }
        // 关闭是这份文档在本机"用到这里"的最后机会（只读文档拿不到 path 就不写）
        self.remember_view(&id, cx);
        self.unmount(&id, window, cx);
        self.adapter
            .borrow_mut()
            .close_document(&id)
            .map_err(|error| error.to_string())?;
        self.views.borrow_mut().remove(&id);
        self.panels.borrow_mut().remove(&id);
        self.store.borrow_mut().clear(&id);
        // 执行态回收（刀5-3）：清本地排程 / 在飞句柄，泵立墓碑丢弃迟到终态并注销宿主。
        // 必须在本函数返回前同步完成——泵事件在下一帧才 drain，届时文档已关。
        self.entry.detach_execution(&id);
        // 座与订阅一起摘：留着一个指向已关文档的座，等于给死实体留信使
        self.seats.borrow_mut().remove(&id);
        self.seat_subs.borrow_mut().remove(&id);
        // 语言落盘订阅同理：文档关了，视图事件源也没了，留着订阅只是白占
        self.lang_subs.borrow_mut().remove(&id);
        // 模式订阅同一条寿命线
        self.mode_subs.borrow_mut().remove(&id);
        // 工具栏默认订阅同理（它写的是全局设置，但事件源仍绑在这份视图上）
        self.toolbar_default_subs.borrow_mut().remove(&id);
        // 控制台旁表同步清键：文档没了还留着 id，复用同一个 id 时会凭空变成控制台
        self.transient.borrow_mut().remove(&id);
        Ok(())
    }

    /// 把这份文档的面板从中央 Dock 摘掉（没挂过 / Dock 已重建 → 静默跳过）。
    ///
    /// 两分支与 `mount` 同源：可执行文档挂统一结果区宿主（SQL 结果页 / 单元输出页都在其内），
    /// 通用文本挂裸编辑器视图。
    fn unmount(&self, id: &DocumentId, window: &mut Window, cx: &mut App) {
        let Some(area) = self.area.borrow().clone().and_then(|weak| weak.upgrade()) else {
            return;
        };
        if let Some(host) = self.panels.borrow().get(id).cloned() {
            area.update(cx, |area, cx| area.remove_panel(host, window, cx));
        } else if let Some(view) = self.views.borrow().get(id).cloned() {
            area.update(cx, |area, cx| area.remove_panel(view, window, cx));
        }
    }

    /// 这份文档的结果区宿主（通用文本没有结果区 → `None`；测试与诊断读口）
    pub fn host_of(&self, key: &DocKey) -> Option<Entity<EditorResultHost>> {
        self.panels.borrow().get(&id_of(key)).cloned()
    }

    /// 便携层语言覆盖（打开路径的读侧）：`DocMeta.language` 在场时优先于扩展名判定。
    ///
    /// 语义以 `model::meta::DocMeta::language` 的注释为准：它是"认扩展名之外时用"的显式覆盖。
    /// 读不到 / 没写 / 名字认不出三种情形都**保持**适配器按路径判出来的语言，不做任何兜底
    /// （认不出就按路径，不悄悄换成纯文本——那会让"写错的名字"看起来像是生效了）。
    fn apply_language_override(&self, id: &DocumentId, cx: &mut App) {
        let Some(meta) = self.meta.clone() else {
            return;
        };
        let path = self
            .adapter
            .borrow()
            .store()
            .get(id)
            .and_then(|doc| doc.path().cloned());
        let Some(path) = path else {
            return;
        };
        let target = path.display().to_string();
        let Ok(snapshot) = meta.snapshot(&target) else {
            tracing::debug!(
                document = id.as_str(),
                "editor: 语言覆盖跳过（便携层读失败）"
            );
            return;
        };
        let Some(name) = snapshot.portable.language.as_deref() else {
            return;
        };
        let Some(profile) = LangRegistry::new().resolve(name) else {
            tracing::debug!(
                document = id.as_str(),
                language = name,
                "editor: 便携层语言认不出，按扩展名判定"
            );
            return;
        };
        if !self.adapter.borrow_mut().set_language(id, profile.id) {
            return;
        }
        // 视图已在（复用 / 仅激活）：规格换了还得让渲染跟上，否则状态栏与着色仍是旧语言
        if let Some(entity) = self.views.borrow().get(id).cloned() {
            entity.update(cx, |view, view_cx| {
                view.set_language(profile.id, view_cx);
            });
        }
    }

    /// 便携层模式覆盖（打开路径的读侧，B 口径）：`DocMeta.mode` 在场时优先于扩展名推断的形态。
    ///
    /// 与语言覆盖同一时序（`materialize` 之前）：模式决定结果区档位与正文外壳，晚一步首帧就按
    /// 错的分叉摆。`mode` 存的是 `Mode::key()`（`text` / `sql` / `analysis`）；认不出的值按扩展名，
    /// 不悄悄换成通用（写坏的值应该看得见地失效，而不是看起来生效）。
    fn apply_mode_override(&self, id: &DocumentId, cx: &mut App) {
        let Some(meta) = self.meta.clone() else {
            return;
        };
        let path = self
            .adapter
            .borrow()
            .store()
            .get(id)
            .and_then(|doc| doc.path().cloned());
        let Some(path) = path else {
            return;
        };
        let target = path.display().to_string();
        let Ok(snapshot) = meta.snapshot(&target) else {
            tracing::debug!(
                document = id.as_str(),
                "editor: 模式覆盖跳过（便携层读失败）"
            );
            return;
        };
        let Some(key) = snapshot.portable.mode.as_deref() else {
            return;
        };
        let Some(mode) = Mode::of_key(key) else {
            tracing::debug!(
                document = id.as_str(),
                mode = key,
                "editor: 便携层模式认不出，按扩展名推断"
            );
            return;
        };
        if !self.adapter.borrow_mut().set_mode(id, mode) {
            return;
        }
        // 视图已在（复用 / 仅激活）：外壳也要跟上，否则状态栏写着分析而正文还是裸编辑器
        if let Some(entity) = self.views.borrow().get(id).cloned() {
            entity.update(cx, |view, view_cx| {
                view.set_mode(mode, view_cx);
            });
        }
    }

    /// 适配器规格 → 视图档案（`save_as` 换扩展名后的对齐）。
    ///
    /// 只走公开入口 `EditorView::set_language`：它一次换掉面板快照、正文档案与状态栏文案，
    /// 并发出 `LanguageChanged`（语言的订阅会顺带写一次便携层——写前比对已存值，等同就跳过）。
    /// 规格里的语言与视图一致时 `set_language` 自己返回 false，这里不做二次判断。
    fn sync_view_language(&self, id: &DocumentId, cx: &mut App) {
        let lang = match self.adapter.borrow().spec(id).map(|spec| spec.lang()) {
            Some(lang) => lang,
            None => return,
        };
        let Some(entity) = self.views.borrow().get(id).cloned() else {
            return;
        };
        entity.update(cx, |view, view_cx| {
            view.set_language(lang, view_cx);
        });
    }

    /// 语言落盘订阅（写侧）：视图 `LanguageChanged` → 适配器规格 + 便携层 `DocMeta.language`。
    ///
    /// 为什么在这里而不在 `signals()`：座是惰性建立的**工作台通道**，没被订阅就没有实体可转；
    /// 语言落盘从面板建好那一刻就必须接上，与有没有人来读状态无关。
    ///
    /// 写盘失败只记日志、不回滚：本会话的渲染已经按新语言摆好（语言只决定"怎么读"），
    /// 回滚会把"点了没反应"变成"点了又跳回去"。无路径文档（查询面板 / 未命名）不写——
    /// 语言只在本会话有效，便携层只跟文件走。
    fn subscribe_language(&self, id: &DocumentId, view: &Entity<EditorView>, cx: &mut App) {
        let adapter = Rc::clone(&self.adapter);
        let meta = self.meta.clone();
        let document = id.clone();
        let weak = view.downgrade();
        let weak_entry = Rc::downgrade(&self.entry);
        // 跳转定义要导航定位口：递插座句柄，跳的那一刻再读（工作台首帧才注入端口）
        let jump_ports = Rc::clone(&self.result_io);
        let sub = cx.subscribe(view, move |_view, event: &EditorViewEvent, cx| {
            let EditorViewEvent::LanguageChanged {
                document: changed,
                lang,
            } = event
            else {
                return;
            };
            if changed != &document {
                return;
            }
            // 方言段随语言切换：`sql` 才有方言；切走收起、切回按便携层 / 连接方言重算。
            // 便携层里存的值不删——那是"这份文档的 sql 写法"，切回来要恢复
            let Some(view) = weak.upgrade() else {
                return;
            };
            if *lang == LangId::new("sql") {
                if let Some(entry) = weak_entry.upgrade()
                    && let Some(choice) = entry.open_dialect(&document)
                {
                    // 供给层跟语言一起换：切回 sql 要按新方言重建 provider
                    let supply = rds_sql::SqlDialect::from_name(&choice.slug);
                    install_sql_supply(
                        &view,
                        supply.as_ref(),
                        Some(completion_source(weak_entry.clone(), &document)),
                        Some(jump_sink(
                            weak_entry.clone(),
                            &document,
                            Rc::clone(&jump_ports),
                        )),
                        cx,
                    );
                    view.update(cx, |view, view_cx| {
                        view.set_dialect(choice, view_cx);
                    });
                }
            } else {
                // 切走 sql：provider 卸掉，内核不再对任何标识符弹「来源」
                install_sql_supply(&view, None, None, None, cx);
                view.update(cx, |view, view_cx| view.clear_dialect(view_cx));
            }
            // 规格是同一份权威：视图已经切了渲染，适配器这边的规格必须同步，
            // 否则下次 materialize / 执行取规格会退回旧语言
            adapter.borrow_mut().set_language(&document, *lang);
            let Some(meta) = meta.clone() else {
                return;
            };
            let path = adapter
                .borrow()
                .store()
                .get(&document)
                .and_then(|doc| doc.path().cloned());
            let Some(path) = path else {
                return;
            };
            let target = path.display().to_string();
            let Ok(snapshot) = meta.snapshot(&target) else {
                tracing::debug!(
                    document = document.as_str(),
                    "editor: 语言落盘跳过（便携层读失败）"
                );
                return;
            };
            let mut portable = snapshot.portable;
            // 与已存值相同就跳过（打开时的覆盖会触发一次 `LanguageChanged` 重入，写一遍没意义）
            if portable.language.as_deref() == Some(lang.as_str()) {
                return;
            }
            // 写档案 id（`python` / `sql` / `plain` / `markdown`）：打开侧用 `resolve` 认回来
            portable.language = Some(lang.as_str().to_string());
            if let Err(error) = meta.save_doc(&target, &portable) {
                tracing::warn!(
                    document = document.as_str(),
                    language = lang.as_str(),
                    %error,
                    "editor: 语言落盘失败"
                );
            }
        });
        self.lang_subs.borrow_mut().insert(id.clone(), sub);
    }

    /// 方言落盘订阅（写侧）：视图 `DialectChanged` → 便携层 `DocMeta.dialect`。
    ///
    /// 只有用户**显式**换方言才走这里（打开时的默认值不 emit，见 `EditorView::with_dialect`）：
    /// 便携层记的是"用户选的写法"，不是"当前连接碰巧是什么"。写盘失败只记日志、不回滚
    /// （本会话的解析口径已经切好，回滚会把"点了没反应"变成"点了又跳回去"）。
    fn subscribe_dialect(&self, id: &DocumentId, view: &Entity<EditorView>, cx: &mut App) {
        let adapter = Rc::clone(&self.adapter);
        let meta = self.meta.clone();
        let document = id.clone();
        // 补全目录来源要拿 `Entry`（绑定连接 + 目录缓存），弱引用避免与网关成环
        let weak_entry = Rc::downgrade(&self.entry);
        // 跳转定义的落点同样递插座句柄（理由见 `subscribe_language`）
        let jump_ports = Rc::clone(&self.result_io);
        let sub = cx.subscribe(view, move |view, event: &EditorViewEvent, cx| {
            let EditorViewEvent::DialectChanged {
                document: changed,
                dialect,
            } = event
            else {
                return;
            };
            if changed != &document {
                return;
            }
            // 供给层随方言换一份（方言存在 provider 自己身上，正文变了不用重建）
            let supply = rds_sql::SqlDialect::from_name(dialect);
            install_sql_supply(
                &view,
                supply.as_ref(),
                Some(completion_source(weak_entry.clone(), &document)),
                Some(jump_sink(
                    weak_entry.clone(),
                    &document,
                    Rc::clone(&jump_ports),
                )),
                cx,
            );
            let Some(meta) = meta.clone() else {
                return;
            };
            let path = adapter
                .borrow()
                .store()
                .get(&document)
                .and_then(|doc| doc.path().cloned());
            let Some(path) = path else {
                return;
            };
            let target = path.display().to_string();
            let Ok(snapshot) = meta.snapshot(&target) else {
                tracing::debug!(
                    document = document.as_str(),
                    "editor: 方言落盘跳过（便携层读失败）"
                );
                return;
            };
            let mut portable = snapshot.portable;
            // 与已存值相同就跳过（打开时的覆盖不 emit，但用户点回同一项仍可能到）
            if portable.dialect.as_deref() == Some(dialect.as_str()) {
                return;
            }
            portable.dialect = Some(dialect.clone());
            if let Err(error) = meta.save_doc(&target, &portable) {
                tracing::warn!(
                    document = document.as_str(),
                    dialect = dialect.as_str(),
                    %error,
                    "editor: 方言落盘失败"
                );
            }
        });
        self.dialect_subs.borrow_mut().insert(id.clone(), sub);
    }

    /// 书签落盘订阅（写侧，刀 1）：视图 `BookmarksChanged` → 便携层 `DocMeta.bookmarks`。
    ///
    /// 写的是**整份快照**（1 基行号 + 说明 + 行锚）：书签是文档属性，跟文件走，与语言 / 方言
    /// 同一层。快照由视图侧按当前文本现算，宿主不解释锚、只整份替换。与已存值相同就跳过
    /// （打开时的灌入会触发一次同值重入）。写盘失败只记日志、不回滚：本会话书签已经摆好，
    /// 回滚会把"点了没反应"变成"点了又跳回去"。
    fn subscribe_bookmarks(&self, id: &DocumentId, view: &Entity<EditorView>, cx: &mut App) {
        let adapter = Rc::clone(&self.adapter);
        let meta = self.meta.clone();
        let document = id.clone();
        let sub = cx.subscribe(view, move |_view, event: &EditorViewEvent, cx| {
            let EditorViewEvent::BookmarksChanged {
                document: changed,
                bookmarks,
            } = event
            else {
                return;
            };
            if changed != &document {
                return;
            }
            let Some(meta) = meta.clone() else {
                return;
            };
            let path = adapter
                .borrow()
                .store()
                .get(&document)
                .and_then(|doc| doc.path().cloned());
            let Some(path) = path else {
                return;
            };
            let target = path.display().to_string();
            let Ok(snapshot) = meta.snapshot(&target) else {
                tracing::debug!(
                    document = document.as_str(),
                    "editor: 书签落盘跳过（便携层读失败）"
                );
                return;
            };
            let mut portable = snapshot.portable;
            if &portable.bookmarks == bookmarks {
                return;
            }
            portable.bookmarks = bookmarks.clone();
            if let Err(error) = meta.save_doc(&target, &portable) {
                tracing::warn!(
                    document = document.as_str(),
                    count = bookmarks.len(),
                    %error,
                    "editor: 书签落盘失败"
                );
            } else if meta.bookmarks_are_listed(&target) {
                // 两处都要通知（2026-12-05）：草稿箱文件的 sidecar 在 `.RSmeta/`（watcher 不监听），
                // 项目内普通文件的「书签」行也从项目库 `file_bookmarks` 来——分组两处都列，
                // 改哪一处都得让它重扫。项目外文件没有跨文件管理面，不通知。
                scratchpad::jobs::mark_bookmarks_dirty();
            }
            let _ = cx;
        });
        self.bookmark_subs.borrow_mut().insert(id.clone(), sub);
    }

    /// 工具栏「设为默认」订阅（刀 3）：视图点了 → 设置库落一份全局默认 → 回灌所有已开视图
    ///
    /// 为什么要广播：`toolbar_default` 是**每份面板各存一份**的读数（`Reset` 读它），
    /// 只写设置库的话，同一次会话里其它文档的「重置默认」还指向旧目标，点了像没反应。
    /// 写盘失败不回滚（本会话的目标已经切过去了；下次启动才回旧值——与书签同一口径）。
    fn subscribe_toolbar_default(&self, id: &DocumentId, view: &Entity<EditorView>, cx: &mut App) {
        let subs = Rc::clone(&self.toolbar_default_subs);
        let views = Rc::clone(&self.views);
        let document = id.clone();
        let sub = cx.subscribe(view, move |_view, event: &EditorViewEvent, cx| {
            let EditorViewEvent::ToolbarDefaultRequested { code } = event else {
                return;
            };
            settings::SettingsService::set_editor_toolbar_default(Some(code.clone()), cx);
            let Some(layout) = editor_model::toolbar::ToolbarLayout::decode(code) else {
                tracing::warn!(
                    document = document.as_str(),
                    "editor: 默认工具栏布局解不开，只落库不回灌"
                );
                return;
            };
            // 先把实体拷出来再逐个 update：持着 `views` 的 borrow 去改视图，
            // 万一某次 update 里又动了 `views` 就是 RefCell 双借用 panic
            let all: Vec<Entity<EditorView>> = views.borrow().values().cloned().collect();
            for view in all {
                view.update(cx, |view, view_cx| {
                    view.set_toolbar_default(Some(layout.clone()), view_cx);
                });
            }
        });
        subs.borrow_mut().insert(id.clone(), sub);
    }

    /// 打开文档后把便携层书签灌回面板（按行锚找回，`Lost` 丢弃）
    ///
    /// 只在建面板这一条路上调用（`materialize`）：重开同一份文档走的是"视图还在"分支，
    /// 内存里的书签本来就是最新的，不需要从磁盘再灌一次（那会把用户刚打的覆盖掉）。
    fn restore_bookmarks(&self, id: &DocumentId, view: &Entity<EditorView>, cx: &mut App) {
        let Some(meta) = self.meta.clone() else {
            return;
        };
        let path = self
            .adapter
            .borrow()
            .store()
            .get(id)
            .and_then(|doc| doc.path().cloned());
        let Some(path) = path else {
            return;
        };
        let Ok(snapshot) = meta.snapshot(&path.display().to_string()) else {
            tracing::debug!(
                document = id.as_str(),
                "editor: 书签恢复跳过（便携层读失败）"
            );
            return;
        };
        if snapshot.portable.bookmarks.is_empty() {
            return;
        }
        let stored = snapshot.portable.bookmarks;
        view.update(cx, |view, view_cx| {
            let kept = view.adopt_bookmarks(&stored, view_cx);
            if kept < stored.len() {
                tracing::debug!(
                    document = id.as_str(),
                    stored = stored.len(),
                    kept,
                    "editor: 书签恢复有丢失（行锚找不到原文）"
                );
            }
        });
    }

    /// 折叠态恢复（读侧）：本机层 `LocalDocState.view.folds` → 正文待恢复队列（C7 的读半刀）
    ///
    /// 与 `restore_bookmarks` 同一条口径：读失败就跳过（不开面板的错由别处报），
    /// 只吃本机层——折叠是"这台机器上看到的样子"，不随文件提交。
    fn restore_folds(&self, id: &DocumentId, view: &Entity<EditorView>, cx: &mut App) {
        let Some(meta) = self.meta.clone() else {
            return;
        };
        let path = self
            .adapter
            .borrow()
            .store()
            .get(id)
            .and_then(|doc| doc.path().cloned());
        let Some(path) = path else {
            return;
        };
        let Ok(snapshot) = meta.snapshot(&path.display().to_string()) else {
            tracing::debug!(
                document = id.as_str(),
                "editor: 折叠态恢复跳过（本机层读失败）"
            );
            return;
        };
        let spans: Vec<(usize, usize)> = snapshot
            .local
            .view
            .folds
            .into_iter()
            .map(|span| (span.start_line, span.end_line))
            .collect();
        if spans.is_empty() {
            return;
        }
        view.update(cx, |view, view_cx| view.restore_folds(spans, view_cx));
    }

    /// schema 绑定恢复（读侧）：本机层 `LocalDocState.schema` → 适配器 + 视图面板。
    ///
    /// 与 `restore_folds` 同一条口径（只吃本机层、读失败就跳过）：schema 是"这份文件在这台
    /// 机器上习惯落在哪个命名空间"，不是文件内容的一部分，不随文件提交；换台机器该回连接默认。
    ///
    /// 两处都要写：适配器那份决定**下一次执行**随请求走的 schema，面板那份决定工具栏
    /// 那一格显示什么——只写一处就会出现"格子里写着 sales、跑在 public"。
    fn restore_schema(&self, id: &DocumentId, view: &Entity<EditorView>, cx: &mut App) {
        let Some(meta) = self.meta.clone() else {
            return;
        };
        let path = self
            .adapter
            .borrow()
            .store()
            .get(id)
            .and_then(|doc| doc.path().cloned());
        let Some(path) = path else {
            return;
        };
        let Ok(snapshot) = meta.snapshot(&path.display().to_string()) else {
            tracing::debug!(
                document = id.as_str(),
                "editor: schema 恢复跳过（本机层读失败）"
            );
            return;
        };
        let Some(schema) = snapshot.local.schema else {
            return;
        };
        self.adapter
            .borrow_mut()
            .set_schema(id, Some(schema.clone()));
        view.update(cx, |view, view_cx| view.set_schema(Some(schema), view_cx));
    }

    /// 模式订阅（写侧）：视图 `ModeChanged` → 适配器规格 + 执行绑定 + 视图会话快照 + 便携层落盘。
    ///
    /// 四条落点（共识 §5「模式 → 绑定」+ B 口径持久化）：
    /// - 切到 SQL：按便携层 `DocMeta.binding` **先钉住后指纹**匹配连接池，匹配到就重连；
    ///   匹配不到就保持只读，并在面板上说清"上次是哪条"（不静默绑到别的库）；
    /// - 切到通用 / 分析：解绑（session 变只读，执行按钮随谓词自然熄灭）；
    /// - 模式落 `DocMeta.mode`（`Mode::key()`）：切过的外壳跟着文件走，重开由
    ///   `apply_mode_override` 在建面板前恢复（与语言覆盖同口径，显式值优先于扩展名）；
    /// - 写盘失败只记日志、不回滚：本会话的外壳已经摆好，回滚会把"点了没反应"变成"点了又跳回去"。
    fn subscribe_mode(&self, id: &DocumentId, view: &Entity<EditorView>, cx: &mut App) {
        let weak = view.downgrade();
        let adapter = Rc::clone(&self.adapter);
        let meta = self.meta.clone();
        let diag_ports = Rc::clone(&self.diag_ports);
        // 通道开关也要跟着进闭包：切模式重建会话快照时下拉不能消失（否则切回来就只剩死文字）
        let channels = Rc::clone(&self.channel_switch);
        let document = id.clone();
        let sub = cx.subscribe(view, move |_view, event: &EditorViewEvent, cx| {
            let EditorViewEvent::ModeChanged {
                document: changed,
                mode,
            } = event
            else {
                return;
            };
            if changed != &document {
                return;
            }
            adapter.borrow_mut().set_mode(&document, *mode);
            // 便携层落盘（B 口径）：显式记下这一份文档的运行时外壳
            let path = adapter
                .borrow()
                .store()
                .get(&document)
                .and_then(|doc| doc.path().cloned());
            if let (Some(meta), Some(path)) = (meta.as_ref(), path) {
                let target = path.display().to_string();
                if let Ok(snapshot) = meta.snapshot(&target) {
                    let mut portable = snapshot.portable;
                    // 与已存值相同就跳过（打开时的覆盖会触发一次 `ModeChanged` 重入）
                    if portable.mode.as_deref() != Some(mode.key()) {
                        portable.mode = Some(mode.key().to_string());
                        if let Err(error) = meta.save_doc(&target, &portable) {
                            tracing::warn!(
                                document = document.as_str(),
                                mode = mode.key(),
                                %error,
                                "editor: 模式落盘失败"
                            );
                        }
                    }
                }
            }
            let (bind, missing) = match *mode {
                Mode::Sql => match resolve_rebind(&adapter, &meta, &document) {
                    Rebind::Bound(bind, _) => (bind, None),
                    Rebind::Missing(label) => (SessionBind::readonly(), Some(label)),
                    Rebind::Unknown => (SessionBind::readonly(), None),
                },
                Mode::General | Mode::Analysis => (SessionBind::readonly(), None),
            };
            adapter.borrow_mut().set_binding(&document, bind.clone());
            let Some(view) = weak.upgrade() else {
                return;
            };
            let (connection_dialect, in_transaction) = {
                let ports = diag_ports.borrow();
                let conn = bound_connection(&bind);
                let in_tx = match (conn, ports.as_ref()) {
                    // 事务按**会话**记账（K11c）：问的是这个文档自己的事务
                    (Some(_), Some(ports)) => ports.connection.in_transaction(document.as_str()),
                    _ => false,
                };
                (connection_dialect_label(ports.as_ref(), &bind), in_tx)
            };
            let session = session_view(&bind, connection_dialect, in_transaction)
                // 通道：当前档取执行器的开关（不是视图快照，避免切过之后再切模式读到旧值），
                // 可选项在这里现算一遍——下拉在切模式后必须还在，否则只剩一格死文字
                .with_channel(current_channel(channels.borrow().as_ref()))
                .with_channel_options(channel_options_for(
                    &bind,
                    diag_ports.borrow().as_ref(),
                    channels.borrow().as_ref(),
                ))
                // 连接下拉候选：切模式不换连接，但下拉不能因此消失
                .with_executor_candidates(executor_candidates_for(diag_ports.borrow().as_ref()));
            view.update(cx, |view, view_cx| {
                view.bind_session(session, view_cx);
                if let Some(label) = missing {
                    // 文案按共识给的样例：说清"上次是哪条"，让人知道该重选而不是以为坏了
                    view.report_failure(format!("上次是 {label}，当前不可用，请重选连接"), view_cx);
                }
            });
        });
        self.mode_subs.borrow_mut().insert(id.clone(), sub);
    }

    /// 把当前视图的位置记进本机层（光标 + 选区）。
    ///
    /// 时机只挑"保存 / 关闭"两个接缝动词：频率低（不是每次按键都要写盘），
    /// 而且此刻文本已落盘或即将落盘，记下的位置与文件内容一致。
    /// 记忆是旁路：读旧记忆失败就不写（宁可少记一次，也不拿空的 `local`
    /// 覆盖掉 v1 导入进来的其它字段），写失败也不影响保存 / 关闭的结果。
    fn remember_view(&self, id: &DocumentId, cx: &App) {
        let Some(meta) = self.meta.clone() else {
            return;
        };
        let Some(entity) = self.views.borrow().get(id).cloned() else {
            return;
        };
        let Some(path) = self
            .adapter
            .borrow()
            .store()
            .get(id)
            .and_then(|doc| doc.path().cloned())
        else {
            return;
        };
        let (line, column) = entity.read(cx).cursor_position(cx);
        let offsets = entity.read(cx).body().read(cx).cursor_offsets(cx);
        let selection = match offsets.as_slice() {
            [cursor, anchor, ..] if cursor != anchor => Some(Selection {
                start: (*cursor).min(*anchor),
                end: (*cursor).max(*anchor),
            }),
            _ => None,
        };
        let target = path.display().to_string();
        let Ok(snapshot) = meta.snapshot(&target) else {
            return;
        };
        let mut local = snapshot.local;
        local.cursor = Some(CursorSpot { line, column });
        local.selection = selection;
        // 折叠态（C7）：内核的账 → 本机层 `view.folds`，重开时按 start 行找回候选。
        // 与光标同一时机、同一理由：只在保存 / 关闭写一次，不随每次折叠写盘。
        // 账是空的但队列里还有待恢复的区间 = 面板建好还没渲染过（内核候选要等布局才有）：
        // 这时保留原记忆，别把"还没来得及折"当成"用户全展开了"。
        let folded = entity.read(cx).folded_spans(cx);
        local.view.folds = if folded.is_empty() {
            entity
                .read(cx)
                .body()
                .read(cx)
                .pending_fold_spans()
                .iter()
                .map(|(start_line, end_line)| FoldSpan {
                    start_line: *start_line,
                    end_line: *end_line,
                })
                .collect()
        } else {
            folded
                .into_iter()
                .map(|(start_line, end_line)| FoldSpan {
                    start_line,
                    end_line,
                })
                .collect()
        };
        // schema 绑定（本机层）：与光标 / 折叠同一时机写一次。它是"这台机器上这份文件习惯
        // 落在哪个命名空间"，不写便携层（不随文件提交，换台机器回连接默认）。
        // 从适配器读而不是从视图读：适配器那份才是执行请求用的那一份（两份必须同源）。
        local.schema = self.adapter.borrow().schema_of(id);
        let _ = meta.save_local(&target, &local);
    }
    /// 文档当前文本（面板 / 测试读口；未打开或视图未挂时为 `None`）
    pub fn text_of(&self, key: &DocKey, cx: &App) -> Option<String> {
        let id = id_of(key);
        self.views
            .borrow()
            .get(&id)
            .map(|view| view.read(cx).text(cx))
    }

    /// 诊断一拍：只算**活动 SQL 文档**，文本指纹与目录代际都没变就跳过。
    ///
    /// 口径（对齐旧 `editor_catalog::pump` + 旧语言服务的分工）：
    /// - 只算活动文档：非活动文档保留上一次的结果（最多旧 1s，与旧实现同容量）；
    /// - 未绑连接 → 目录为空 → 只跑词法层（旧实现这一档也不做语义层）；
    /// - 面板没挂（文档在仓里但没有视图）→ 什么都不推进（没有上屏处）；
    /// - 端口没装 → 整条链路不跑：不写"空诊断"，免得把上一次的波浪线抹掉。
    ///
    /// 跳过的判据是**内容**，不是时间：同一份文本 + 同一代目录，重算结果必然一样；
    /// 1s 一拍的泵如果每拍都全量解析，1MB 文档会白白吃掉每秒一次的 CPU。
    pub fn pump_diagnostics(&self, cx: &mut App) {
        if self.diag_ports.borrow().is_none() {
            return;
        }
        let Some(active) = self.active_face() else {
            self.diag_fingerprint.borrow_mut().take();
            return;
        };
        // 只有 SQL 预设产出 SQL 诊断（分析笔记的单元文本不在这里算）
        if active.preset != DocPreset::Sql {
            self.diag_fingerprint.borrow_mut().take();
            return;
        }
        // 档位：大文件起就不算诊断（每拍全文重扫，1MB+ 文档会白白吃掉 CPU；
        // 这是 `FileTier::Large` 的能力表在本栈的**唯一真实消费点**——补全 / 折叠
        // 还没有消费点，等面板接上再谈）
        if !active.tier.accepts_diagnostics() {
            self.diag_fingerprint.borrow_mut().take();
            return;
        }
        let id = id_of(&active.key);
        if !self.views.borrow().contains_key(&id) {
            return;
        }
        let Some(text) = self.text_of(&active.key, cx) else {
            return;
        };
        let now = now_ms();
        let (catalog, generation, driver) =
            self.catalog_snapshot(active.connection.as_deref(), now);
        let fingerprint = DiagFingerprint {
            key: active.key.clone(),
            text_len: text.len(),
            text_hash: text_hash(&text),
            catalog_generation: generation,
        };
        if self.diag_fingerprint.borrow().as_ref() == Some(&fingerprint) {
            return;
        }

        let semantic = engine::sql::prefs().semantic_diagnostics;
        let found = diagnose_catalog(&text, driver.as_deref(), catalog.as_ref(), semantic);
        let count = found.len();
        let diags: Vec<Diag> = found
            .into_iter()
            .map(|diag| {
                let level = match diag.level_hint() {
                    SqlDiagLevel::Error => DiagnosticLevel::Error,
                    SqlDiagLevel::Warning => DiagnosticLevel::Warning,
                    SqlDiagLevel::Info => DiagnosticLevel::Info,
                    SqlDiagLevel::Hint => DiagnosticLevel::Hint,
                };
                Diag::new(diag.start, diag.end, level, diag.message).with_source("sql")
            })
            .collect();

        let Some(view) = self.views.borrow().get(&id).cloned() else {
            return;
        };
        view.update(cx, |view, view_cx| view.set_diagnostics(diags, view_cx));
        *self.diag_fingerprint.borrow_mut() = Some(fingerprint);
        tracing::debug!(
            doc = active.key.as_str(),
            count,
            driver = driver.as_deref().unwrap_or("-"),
            "诊断推进"
        );
    }

    /// 活动文档的面（`documents()` 的同一口径；只挑一份）
    fn active_face(&self) -> Option<DocumentFace> {
        let key = self.active()?;
        self.documents().into_iter().find(|face| face.key == key)
    }

    /// 目录快照 + 代际 + 驱动名（未绑连接三样全 `None`）
    ///
    /// 目录走 `CatalogCache`：TTL / 代际 / "同一连接同时只载一次"都是 M2-4 定好的口径，
    /// 诊断不该另立一套缓存（两套缓存就会出现"补全能看到新表、诊断还报未知表"）。
    fn catalog_snapshot(
        &self,
        conn: Option<&str>,
        now_ms: i64,
    ) -> (Option<Catalog>, Option<u64>, Option<String>) {
        // 目录与代际口径只有一份（在 `Entry` 上）：静态分析面板与诊断必须看同一代目录
        self.entry.catalog_snapshot(conn, now_ms)
    }

    /// 这份文档的面板是否已挂上
    pub fn has_panel(&self, key: &DocKey) -> bool {
        self.views.borrow().contains_key(&id_of(key))
    }

    /// 面板实体（宿主读口：焦点、脏标翻回、测试驱动编辑都经它；未挂时为 `None`）
    pub fn view_of(&self, key: &DocKey) -> Option<Entity<EditorView>> {
        self.views.borrow().get(&id_of(key)).cloned()
    }

    /// 这份文档的光标行列（**0 起**；状态栏 / 测试读口；面板未挂时为 `None`）
    pub fn cursor_of(&self, key: &DocKey, cx: &App) -> Option<(usize, usize)> {
        let id = id_of(key);
        self.views
            .borrow()
            .get(&id)
            .map(|view| view.read(cx).cursor_position(cx))
    }

    /// 一份文档的会话快照（宿主保存 / 恢复的唯一组装点）
    ///
    /// 只组**文档事实**：规格 / 路径 / 正文 / 光标 / 选区 / schema / 缩进 / 通道 / 连接 / 工具栏布局。
    /// 结果集六列一律不进来（用户口径：结果集模块冻结）。
    ///
    /// 未命名文档照样给快照（`path: None`），"值不值得落库"由 `SavedDoc::worth_saving` 一处判定——
    /// 不在调用点再抄一遍判据，也不在这里悄悄丢掉。
    pub fn snapshot_of(&self, key: &DocKey, cx: &App) -> Option<SavedDoc> {
        let id = id_of(key);
        let view = self.views.borrow().get(&id).cloned()?;
        // 适配器只借一瞬：先把三样文档事实取成值，再放锁进入视图读取
        let (spec, path, connection) = {
            let adapter = self.adapter.borrow();
            let spec = adapter.spec(&id).unwrap_or(SQL_SPEC);
            let path = adapter.store().get(&id).and_then(|doc| doc.path().cloned());
            let connection = adapter.binding(&id).and_then(|bind| match bind.exec() {
                Some(ExecTarget::Connection(conn)) => Some(conn.as_str().to_string()),
                _ => None,
            });
            (spec, path, connection)
        };
        let view = view.read(cx);
        let panel = view.panel();
        // 内核光标是字节偏移；`cursor_offsets` 按 selection 依次给（活动在前），单光标就是第一个
        let cursor = view
            .body()
            .read(cx)
            .cursor_offsets(cx)
            .first()
            .copied()
            .unwrap_or(0);
        let selection = view.body().read(cx).selection_offsets(cx);
        let indent = view.indent(cx);
        Some(SavedDoc {
            // 键由路径算出（`SavedDoc::key_of` 是唯一口径，`key_matches_path` 靠它自洽）；
            // 未命名就退回文档号——那一份本来 `worth_saving` 也恒为假
            key: path
                .as_deref()
                .map(SavedDoc::key_of)
                .unwrap_or_else(|| panel.document_id().as_str().to_string()),
            path,
            spec,
            channel: panel.session().channel(),
            connection,
            content: view.text(cx),
            cursor,
            selection,
            schema: panel.session().schema().map(str::to_string),
            tab_size: Some(indent.tab_size()),
            hard_tabs: Some(indent.hard_tabs()),
            toolbar: Some(panel.toolbar_layout().encode()),
        })
    }

    /// 全部已挂面板的会话快照（退出前落库用；顺序 = 视图表的迭代顺序，调用方不依赖次序）
    pub fn snapshots(&self, cx: &App) -> Vec<SavedDoc> {
        let keys: Vec<DocKey> = self
            .views
            .borrow()
            .keys()
            .map(|id| DocKey::new(id.as_str()))
            .collect();
        keys.iter()
            .filter_map(|key| self.snapshot_of(key, cx))
            .collect()
    }

    /// 适配器执行期间的文本端口：读现有视图，写先记账（窗口在适配器返回之后才拿得到）
    fn open(
        &self,
        request: OpenRequest,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<DocKey, String> {
        Ok(self.open_and_report(request, window, cx)?.0)
    }

    /// 与 [`Self::open`] 同一条流程，但把"新建 / 复用 / 只激活"一并交回调用方
    /// （文件打开路径要用它决定一次性副作用做不做）。
    fn open_and_report(
        &self,
        request: OpenRequest,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(DocKey, How), String> {
        let app: &App = cx;
        let mut writes = HashMap::new();
        let opened = {
            let mut port = TextPort {
                views: &self.views,
                cx: app,
                writes: &mut writes,
            };
            let mut adapter = self.adapter.borrow_mut();
            adapter
                .open_document(request, &mut port)
                .map_err(|error| error.to_string())?
        };
        let text = writes.remove(&opened.id);
        // 便携层语言覆盖要在建面板之前生效：`materialize` 按适配器规格选档案，
        // 先换规格，首帧才是用户上次选的那门语言（现按扩展名判出来的只是默认）
        self.apply_language_override(&opened.id, cx);
        // 模式同理（B 口径）：先换适配器模式，`materialize` 才知道结果区按哪一档分叉
        self.apply_mode_override(&opened.id, cx);
        // 同一 DocKey 重开时 DocumentId 会复用：先清上一轮关闭墓碑，新会话事件才不会被误丢（刀5-3）。
        self.entry.reopen_document(&opened.id);
        // 打开就是"新开始"：通道闸放回源库（用户口径：导航里打开编辑器默认「执行通道：源库」）。
        // 放在 `materialize` 之前，新面板首帧就按源库摆；闸是全局一处，见下面的理由。
        if matches!(opened.how, How::New | How::Reused) {
            self.reset_channel_on_open(cx);
        }
        self.materialize(&opened.id, text, window, cx);
        Ok((DocKey::new(opened.id.as_str()), opened.how))
    }

    /// 把执行通道放回源库，并把所有已挂视图的快照一起改过来
    ///
    /// 执行通道在执行器里是**全局一个槽**（`ChannelSwitch`，执行面派发与结果徽标都读它），
    /// 没有"每份文档一个通道"。所以打开新文档时只改本文档的快照是不成立的：别的文档还摆着
    /// 「本地加速」，它显示的和真跑的就不是一回事。这里改槽之后把在册视图的快照一并改掉，
    /// 工具栏、状态栏与执行口径才是同一句话。
    ///
    /// 没有开关（老装配 / 测试）时什么都不做：`current_channel` 本来就按源库兜底。
    fn reset_channel_on_open(&self, cx: &mut App) {
        let Some(switch) = self.channel_switch.borrow().clone() else {
            return;
        };
        if switch.get() == ExecChannel::Source {
            return;
        }
        switch.set(ExecChannel::Source);
        // 先收集再 update：`view.update` 会跑渲染逻辑，借用期内再碰 `views` 会撞 RefCell
        let views: Vec<Entity<EditorView>> = self.views.borrow().values().cloned().collect();
        for view in views {
            view.update(cx, |view, view_cx| {
                view.set_channel(ExecChannel::Source, view_cx);
            });
        }
    }

    /// 把一次性写回的文本落地：视图在 → 改内核；视图不在 → 建面板（文本即初值）
    fn materialize(
        &self,
        id: &DocumentId,
        text: Option<String>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(existing) = self.views.borrow().get(id).cloned() {
            if let Some(text) = text {
                existing.update(cx, |view, view_cx| view.set_text(text, window, view_cx));
                existing.update(cx, |_, view_cx| view_cx.notify());
            }
            return;
        }

        let (spec, profile, doc, bind, lock, title, tier, mode) = {
            let adapter = self.adapter.borrow();
            let spec = adapter.spec(id).unwrap_or(SQL_SPEC);
            let registry = LangRegistry::new();
            let profile: &'static LangProfile = registry.get(spec.lang()).unwrap_or(&PLAIN_PROFILE);
            let doc = adapter.store().get(id).cloned();
            let bind = adapter
                .binding(id)
                .cloned()
                .unwrap_or_else(SessionBind::readonly);
            // 整套锁快照过面板：状态栏要按 `LockCause` 说"为什么打不了字"，
            // 只交一个布尔就只剩灰字（`ReadOnly::status_text` 的唯一消费点在这条链上）
            let lock = adapter.lock(id);
            let title = adapter.title(id).unwrap_or_else(|| id.as_str().to_string());
            let tier = adapter.tier(id);
            // 模式在适配器里随打开那一刻定型（按 `DocPreset` / 扩展名），这里只搬过来：
            // 面板拿它决定外壳（分析 = 单元容器），不回头按 `spec.lang` 反推
            let mode = adapter.mode(id).unwrap_or(Mode::General);
            (spec, profile, doc, bind, lock, title, tier, mode)
        };
        // 两档分叉（矩阵 §0）：SQL 模式 → 结果区完整档（标签条 / 重查 / 分析 / 导出）；
        // 分析模式 / 有运行候选的非 SQL 文档 → 输出区基础档；其余通用文本永远跑不出东西、不占分栏。
        // 判据取**模式**（已含便携层覆盖）而不是只看打开时的 spec：上次存成分析的 Markdown，
        // 重开就应该带输出区，否则「外壳是分析、结果区按通用摆」两边各说一套。
        let is_sql = mode == Mode::Sql;
        let has_output = !is_sql && (mode == Mode::Analysis || !profile.runnables.is_empty());

        // 方言（A2）只跟**语言**走，不跟模式走：通用模式下也能读 SQL 文本、也能选写法。
        // 值序 = 便携层 `DocMeta.dialect` → 绑定连接方言 → 标准 SQL（`open_dialect` 里定）
        let dialect = if profile.id == LangId::new("sql") {
            self.entry.open_dialect(id)
        } else {
            None
        };
        // 连接方言（状态栏对照段）：只有 SQL 文档才摆——别的文档没有方言可比；
        // 取的是绑定连接自己的方言，与便携层覆盖无关（覆盖只改文档方言那一面）。
        // 事务态同路一起取（刀 9）：两者都是"绑定连接此刻的事实"，渲染路径只读内存快照
        let (connection_dialect, in_transaction) = if is_sql {
            let ports = self.diag_ports.borrow();
            let conn = bound_connection(&bind);
            let in_tx = match (conn, ports.as_ref()) {
                // 事务按**会话**记账（K11c）：问的是这个文档自己的事务
                (Some(_), Some(ports)) => ports.connection.in_transaction(id.as_str()),
                _ => false,
            };
            (connection_dialect_label(ports.as_ref(), &bind), in_tx)
        } else {
            (None, false)
        };
        // 语义供给层（A 组 P1）跟着语言走：只有 SQL 文档有方言，别的文档卸掉 provider。
        // `supply` 在闭包外算好，`provider` 建完再由 `install_sql_supply` 装机（幂等）
        let supply = if profile.id == LangId::new("sql") {
            dialect
                .as_ref()
                .and_then(|choice| rds_sql::SqlDialect::from_name(&choice.slug))
        } else {
            None
        };
        let rev = doc.as_ref().map(|doc| doc.rev()).unwrap_or(0);
        let dirty = doc.as_ref().map(|doc| doc.is_dirty()).unwrap_or(false);
        // 通道两件事：当前档从执行器开关取（真相在那里），可选项由宿主按后端可用性现算
        let channel = current_channel(self.channel_switch.borrow().as_ref());
        let channel_options = channel_options_for(
            &bind,
            self.diag_ports.borrow().as_ref(),
            self.channel_switch.borrow().as_ref(),
        );
        // 连接下拉候选：清单与在线态都来自连接端口（渲染路径只读内存快照）
        let executor_candidates = executor_candidates_for(self.diag_ports.borrow().as_ref());
        // 连接格 / schema 格的两份事实：库名（`public@库` 的后半段）与 schema 候选。
        // 都只在**有绑定连接**时才问端口：未绑定文档的 schema 格写「选择数据库」，无从谈起。
        let bound_conn = bound_connection(&bind);
        let database = match (bound_conn, self.diag_ports.borrow().as_ref()) {
            (Some(conn), Some(ports)) => ports
                .connection
                .identity(conn)
                .and_then(|identity| identity.database),
            _ => None,
        };
        let schema_candidates = match (bound_conn, self.diag_ports.borrow().as_ref()) {
            (Some(conn), Some(ports)) => ports.connection.schemas(conn, database.as_deref()),
            _ => Vec::new(),
        };
        // 文档绑定的 schema：打开 / 重开时从适配器回填（持久化那条路见 `remember_view`），
        // 没有就走连接默认——面板与执行请求读同一份，不会出现"工具栏写着 A、跑在 B"
        let doc_schema = self.adapter.borrow().schema_of(id);
        let panel = EditorPanel::new(
            id.clone(),
            SpecView::new(spec.shape(), spec.lang()).with_profile(Some(profile)),
            DocView::new(title, rev)
                .with_dirty(dirty)
                .with_lock(lock)
                // 档位带给面板：状态栏的档位段与"未加载内容"横幅都读这一份
                .with_tier(tier)
                // 编码 / 换行 / 磁盘大小同属"这份文件在磁盘上的事实"（状态栏两格 + 大小格）
                .with_format(doc.as_ref().map(|doc| doc.format()).unwrap_or_default())
                .with_disk_bytes(doc.as_ref().and_then(|doc| doc.disk_bytes())),
            SessionView::new(bind.backend(), backend_label(bind.backend()))
                // 工具栏连接槽要「连接 conn-1」这句原文：`backend` 只说哪一类后端，
                // 具体绑的是哪个连接只有 `ExecTarget` 自己知道（只传事实，不改行为）
                .with_exec(bind.exec().cloned())
                // 连接方言给状态栏做对照段（与文档方言不一致时才出现）
                .with_connection_dialect(connection_dialect)
                .with_in_transaction(in_transaction)
                // 工具栏通道格的当前档 + 下拉可选项（宿主判定，ui 只摆）
                .with_channel(channel)
                .with_channel_options(channel_options)
                // 联邦档第三格要摆「<主源> + 内存」：主源是分析引擎的实例级事实
                // （`primary_alias_cached`；面板改主源后宿主会重建这份会话快照）
                .with_federated_primary(
                    engine::persistence::analysis_sources::primary_alias_cached(),
                )
                // 工具栏连接格的下拉候选（同样由宿主推：ui 不查连接池）
                .with_executor_candidates(executor_candidates)
                // 工具栏 schema 格：库名 + 候选 + 文档当前绑定（三格齐了才画得出 `public@库`）
                .with_database(database)
                .with_schema_candidates(schema_candidates)
                .with_schema(doc_schema),
        )
        .with_mode(mode);
        let body = text.unwrap_or_default();
        // 变更出口：视图只翻自己的面板快照；这里的 store 才是 `documents().dirty` 的读数源
        let adapter = Rc::clone(&self.adapter);
        let sink_id = id.clone();
        // 命令出口：`run.*` 三条走执行入口，其余 Host 命令仍按 M6a-2 的落地档处理
        let entry = Rc::downgrade(&self.entry);
        let command_id = id.clone();
        // 失败回执要按文档找回视图（命令出口只拿得到 `Entry`，视图表在网关这边）
        let notice_views = Rc::clone(&self.views);
        let entity = cx.new(|view_cx| {
            let mut view = EditorView::new(panel, profile, body, window, view_cx)
                .with_change_sink(move |id: &DocumentId, _window, _cx| {
                    if id != &sink_id {
                        return;
                    }
                    adapter.borrow_mut().mark_changed(id);
                })
                .with_command_sink(
                    move |command: HostCommand, window: &mut Window, cx: &mut App| {
                        let Some(entry) = entry.upgrade() else {
                            tracing::debug!(tag = command.tag, "editor: 命令出口已失去归属，丢弃");
                            return;
                        };
                        let tag = command.tag;
                        let ran = entry.run_command(command, &command_id, window, cx);
                        // 执行类命令一旦提交成功，立即在文档状态栏下沿亮不确定进度条，覆盖
                        // “点下到终态回执”的整段库往返（此前这段时间界面零反馈，用户会连点）。
                        // 命令 sink 同步栈内不能重入 update 同一视图（同失败出口），排到本帧之后。
                        if matches!(&ran, Ran::Submitted { .. })
                            && crate::editor_run::RunCommand::parse(tag.as_ref()).is_some()
                        {
                            let views = Rc::clone(&notice_views);
                            let id = command_id.clone();
                            window.defer(cx, move |_window, cx| {
                                let Some(view) = views.borrow().get(&id).cloned() else {
                                    return;
                                };
                                view.update(cx, |view, cx| view.set_executing(true, cx));
                            });
                        }
                        tracing::debug!(
                            tag,
                            document = command_id.as_str(),
                            ?ran,
                            "editor: 命令出口落地"
                        );
                        // 执行链的**唯一 info 级锚点**：以前这条链只到 debug，出事时日志里什么都查不到，
                        // 只能靠猜是"没提交"还是"提交了没人收"。
                        match &ran {
                            Ran::Submitted { scope, notified } => tracing::info!(
                                tag,
                                document = command_id.as_str(),
                                ?scope,
                                notified,
                                "editor: 执行已提交到通道"
                            ),
                            Ran::Refused | Ran::NoDocument | Ran::Unrouted => tracing::info!(
                                tag,
                                document = command_id.as_str(),
                                ?ran,
                                "editor: 执行没有落地"
                            ),
                            _ => {}
                        }
                        // 每一档非"已提交且有结果区"的结局都必须让人看见：以前只有 `Ran::Failed` 有出口，
                        // 其余几档只落一条 debug trace，用户点下去毫无反应，只能判断成"功能坏了"。
                        // 这个 sink 由视图自己的 `update` 同步进来，不能再同步 update 视图（会撞
                        // "already being updated"）——排到本帧之后，再交给视图转成 `ExecutionFailed`。
                        let Some(reason) = outcome_notice(tag, &ran) else {
                            return;
                        };
                        let views = Rc::clone(&notice_views);
                        let id = command_id.clone();
                        window.defer(cx, move |_window, cx| {
                            let Some(view) = views.borrow().get(&id).cloned() else {
                                return;
                            };
                            view.update(cx, |view, view_cx| view.report_failure(reason, view_cx));
                        });
                    },
                );
            // 模板表由宿主注入（编辑器 UI 不依赖 store）：读不到库就给空表，
            // 工具栏那一格置灰，编辑本身不受影响
            view.set_templates(template_rows(), view_cx);
            view = view
                .with_dialects(dialect_choices())
                .with_dialect(dialect.clone(), view_cx);
            view
        });
        self.views.borrow_mut().insert(id.clone(), entity.clone());
        // 语义供给层装到内核上：悬停来源 / 谓词下推动作从此有真消费点（A 组 P1），
        // 补全（刀 A）与跳转定义（刀 C）共用同一份目录快照
        install_sql_supply(
            &entity,
            supply.as_ref(),
            Some(completion_source(Rc::downgrade(&self.entry), id)),
            Some(jump_sink(
                Rc::downgrade(&self.entry),
                id,
                Rc::clone(&self.result_io),
            )),
            cx,
        );
        // 语言落盘订阅随面板一起建：视图换语言 → 适配器规格 + 便携层 `DocMeta.language`
        self.subscribe_language(id, &entity, cx);
        // 模式订阅同一时机：视图切模式 → 适配器规格 + 执行绑定（解绑 / 指纹重连）
        self.subscribe_mode(id, &entity, cx);
        // 方言落盘同一时机：视图换方言 → 便携层 `DocMeta.dialect`
        self.subscribe_dialect(id, &entity, cx);
        // 书签（刀 1）：落盘订阅先接上，再把便携层里存的按行锚灌回面板——
        // 顺序反了的话"灌入"这一步的 emit 会落在订阅之前，等于白写一次
        self.subscribe_bookmarks(id, &entity, cx);
        self.restore_bookmarks(id, &entity, cx);
        // 「设为默认」（刀 3）：把当前布局写成全局默认，并回灌所有已开视图
        self.subscribe_toolbar_default(id, &entity, cx);
        // 书签 gutter 两档（刀 3）：悬停说明 / 常显书签列是**投影参数**，权威在设置层。
        // 视图按设置默认（开/开）建，这里把用户改过的那份灌进去——否则关掉悬停说明
        // 要等下一次开文档才生效（设置页改动的即时重推见 `reapply_bookmark_options`）。
        {
            let hover_note = settings::SettingsService::bookmark_hover_note(cx);
            let always_column = settings::SettingsService::bookmark_column(cx);
            entity.update(cx, |view, view_cx| {
                view.set_bookmark_options(hover_note, always_column, view_cx);
            });
        }
        // 编辑行为三开关（刀 D-14）：自动换行 / 自动闭合括号 / 智能缩进在旧栈由
        // `EditorHostPanel::render` 同步内核，新栈**没有任何消费点**（`rg smart_indent` 的
        // 9 处命中全在 `crates/settings`）——开关看着能用，回车缩进照旧。
        // 与书签两档同一条口径：建面板时灌一次，设置页改动由 `reapply_edit_prefs` 重推。
        {
            let prefs = editor_ui::body::EditPrefs {
                soft_wrap: settings::SettingsService::soft_wrap(cx),
                auto_close: settings::SettingsService::auto_close(cx),
                smart_indent: settings::SettingsService::smart_indent(cx),
            };
            entity.update(cx, |view, view_cx| {
                view.set_edit_prefs(prefs, view_cx);
            });
        }
        // 折叠四项（`editor.show_folds` / `indent_folding` / 自定义开闭关键字）：语言档案只给
        // "这门语言能折什么"，用户设置是运行期覆盖——建面板时按设置建一次折叠口径，
        // 不推的话纯文本 + 自定义关键字这类组合永远折不起来（设置页改动由 `reapply_fold_options` 重推）。
        {
            let options = fold_options_from_settings(cx);
            entity.update(cx, |view, view_cx| {
                view.set_fold_options(options, view_cx);
            });
        }
        // 折叠态恢复（C7）：本机层记的区间排进正文队列，候选齐了由渲染同步点折起来
        self.restore_folds(id, &entity, cx);
        // schema 绑定恢复：本机层记的那一格回填适配器与面板（执行与显示读同一份）
        self.restore_schema(id, &entity, cx);
        // 显示行号（`editor.show_line_numbers`）：建面板时按设置灌一次，设置页改动由
        // `reapply_line_numbers` 重推；内核落值在正文渲染同步点（见 `body/line_numbers.rs`）。
        {
            let on = settings::SettingsService::show_line_numbers(cx);
            entity.update(cx, |view, view_cx| view.set_line_numbers(on, view_cx));
        }
        // 工具栏默认布局（刀 3「设为默认」）：用户存过默认就按它出生，「重置」也回它。
        // 解码失败静默回出厂（同 `panel/view/restore.rs` 的口径：解不开不等于"用默认序"，
        // 但这里是建面板，没有"现状"可保留）。会话恢复路径随后会用 `SavedDoc.toolbar`
        // 覆盖这一份（`restore_sessions` → `view.restore`），所以排过布局的旧文档不受影响。
        if let Some(code) = settings::SettingsService::editor_toolbar_default(cx)
            && let Some(layout) = editor_model::toolbar::ToolbarLayout::decode(&code)
        {
            entity.update(cx, |view, view_cx| {
                view.set_toolbar_layout(layout.clone(), view_cx);
                view.set_toolbar_default(Some(layout), view_cx);
            });
        }
        if is_sql {
            let store = Rc::clone(&self.store);
            // 结果区请求出口：宿主分派完面板态动作后，把执行类请求递到这里，由网关翻译成重查。
            let entry = Rc::downgrade(&self.entry);
            let host_id = id.clone();
            // 行定位探测（M6a-3-6-3）：结果落库后按「来源表」问元数据端口要主键列。
            // 端口读导航 L2 缓存快照（未命中先返回空、加载在后台），所以探测不做 I/O。
            let metadata = self.adapter.borrow().ports().metadata.clone();
            let key_probe: Rc<dyn Fn(&str, &str) -> Option<Vec<String>>> =
                Rc::new(move |conn: &str, table: &str| {
                    let columns = metadata.columns(conn, &TableInfo::new(None, table.to_string()));
                    let keys: Vec<String> = columns
                        .into_iter()
                        .filter(|column| column.primary_key)
                        .map(|column| column.name)
                        .collect();
                    (!keys.is_empty()).then_some(keys)
                });
            let project_read_only = self.adapter.borrow().ports().project.read_only();
            let editor_read_only = self.adapter.borrow().read_only(id);
            // 结果区三条 I/O 口（导出选路径 / 导出选目录 / 导航定位）：建宿主时从插座取一次。
            // 装配时序：install 先挂插座、工作台首帧再注入端口，文档通常在这之后才打开；
            // 这份来早了（端口还没注入）就是 `None`，宿主如实报「未接入」而不是猜默认。
            let (export_path, export_dir, reveal_object, engine_table, insight_result_set) =
                self.result_io_ports();
            let open_result_sql = self.open_result_sql.borrow().clone();
            // Dock 标签 ✕ 关闭口：绑定本文档 key，点击时经共享槽转到工作台关闭闸门。
            let close_request = self.close_request_for(id.as_str());
            let host = cx.new(|host_cx| {
                EditorResultHost::new(entity.clone(), store, window, host_cx)
                    .with_exec_sink(Rc::new(
                        move |pairs: Vec<(ResultRequest, PanelFacts)>,
                              window: &mut Window,
                              cx: &mut App| {
                            let Some(entry) = entry.upgrade() else {
                                tracing::debug!("editor: 结果区出口已失去归属，丢弃");
                                return Vec::new();
                            };
                            pairs
                                .into_iter()
                                .map(|(request, facts)| {
                                    let reply = entry
                                        .run_result_request(&request, &facts, &host_id, window, cx);
                                    tracing::debug!(
                                        document = host_id.as_str(),
                                        ?reply,
                                        "editor: 结果区请求落地"
                                    );
                                    reply
                                })
                                .collect()
                        },
                    ))
                    .with_key_probe(key_probe)
                    .with_result_io(export_path, reveal_object)
                    .with_export_dir(export_dir)
                    .with_engine_table(engine_table)
                    .with_insight_result_set(insight_result_set)
                    .with_open_result_sql(open_result_sql)
                    // 编辑判据（M6a-3-6-4）：项目锁 / 文档只读从端口与视图取；
                    // 连接只读按旧 `read_only_flags`（`editor_body.rs:187-196`）口径折成项目锁——
                    // 旧 `ReadOnly{editor,connection}` 的 connection 维在生产代码里没有独立写入点
                    //（`ReadOnly::both` / `connection: true` 只出现在定义、测试与状态栏示例），
                    // 故旧行为等价于「连接只读 = 项目只读」。语义位仍独立保留，将来有连接策略位只改装配。
                    .with_edit_inputs(
                        EditInputs::new(ExecChannel::Source)
                            .project_read_only(project_read_only)
                            .editor_read_only(editor_read_only)
                            .connection_read_only(project_read_only),
                    )
                    .with_close_request(close_request)
            });
            self.panels.borrow_mut().insert(id.clone(), host);
        } else if has_output {
            // 非 SQL 可执行文档（通用脚本 / 分析 cells）：与 SQL 共用同一个 `EditorResultHost`，
            // 仅以 `sql_mode=false` 分流到内层「单元输出」页（只读网格 / 卡片 / cells 栈），
            // 不再有独立的 `EditorOutputHost` 与 `outputs` 登记表。
            let store = Rc::clone(&self.store);
            // 分析模式（`Shape::Cells`）：单元输出页切到逐格卡片栈档，格账与回执泵共用一份。
            // 泵还没装（老装配 / 测试）时如实退回单卡档——不在这里新建一份会与泵脱钩的账。
            let cells = if spec.is_cells() {
                self.entry
                    .pump
                    .borrow()
                    .as_ref()
                    .map(|pump| pump.borrow().cells().clone())
            } else {
                None
            };
            // Dock 标签 ✕ 关闭口：绑定本文档 key，点击时经共享槽转到工作台关闭闸门。
            let close_request = self.close_request_for(id.as_str());
            self.panels.borrow_mut().remove(id);
            let host = cx.new(|host_cx| {
                EditorResultHost::new(entity.clone(), store, window, host_cx)
                    .with_document_mode(false, cells)
                    .with_close_request(close_request)
            });
            self.panels.borrow_mut().insert(id.clone(), host);
        } else {
            // 纯文本（无输出能力）：不挂结果区宿主，中央 Dock 直接挂裸编辑器视图。
            self.panels.borrow_mut().remove(id);
            // 裸视图的 Dock ✕ 同样要进工作台关闭闸门（执行中 / 事务 / 脏文档三态）：
            // 与上面两个 Host 分支共用 `close_request_for` 同一条带 key 关闭口，
            // 否则 vendor 默认 `group.close` 会绕过确认直接摘面板（#59）。
            let close_request = self.close_request_for(id.as_str());
            if let Some(entity) = self.views.borrow().get(id).cloned() {
                entity.update(cx, |view, _view_cx| {
                    view.set_close_request(close_request);
                });
            }
        }
    }
}

/// `DocKey` → `DocumentId`：解释权只在本模块
fn id_of(key: &DocKey) -> DocumentId {
    DocumentId::new(key.as_str())
}

/// 绑定 → 视图会话快照（状态栏中段 / 右簇 / 执行按钮谓词同一份口径）
///
/// `connection_dialect` 由宿主折成展示名再传：ui 不认方言枚举，只拿它跟文档方言比对。
/// `in_transaction` 是绑定连接此刻的开关位（刀 9）：真相在 `ConnectionPort`，这里只是搬运。
fn session_view(
    bind: &SessionBind,
    connection_dialect: Option<String>,
    in_transaction: bool,
) -> SessionView {
    SessionView::new(bind.backend(), backend_label(bind.backend()))
        .with_exec(bind.exec().cloned())
        .with_connection_dialect(connection_dialect)
        .with_in_transaction(in_transaction)
}

/// 执行器当前的档（没有开关 = 老装配，按源库报）
fn current_channel(switch: Option<&ChannelSwitch>) -> ExecChannel {
    switch
        .map(ChannelSwitch::get)
        .unwrap_or(ExecChannel::Source)
}

/// 工具栏连接下拉的候选（宿主判定：清单来自 `ConnectionPort::list`，可用性 = 当前已连接）
///
/// `connected` 只是**快照事实**（显示顺序 / 勾选态要靠它），不再是"能不能选"：
/// 离线连接照样可点，选中即走 `session.bind` → `ConnectionPort::ensure_connected` 现场建连。
///
/// 行的身份是连接 id（`Candidate::for_connection` 的稳定键），显示名取用户给的名字
/// （空名退回 id）——勾选按 id 比，所以改名不会丢勾选，也不要求文案与 `ExecTarget::label()`
/// 逐字一致（那是执行侧的短标签，这里是给人挑的一份清单）。
/// 没有端口（老装配 / 测试）时返回空表：连接格退回"只显示"，不假装有可选项。
fn executor_candidates_for(ports: Option<&DiagPorts>) -> Vec<editor_ui::chrome::ExecCandidate> {
    let Some(ports) = ports else {
        return Vec::new();
    };
    ports
        .connection
        .list()
        .into_iter()
        .map(|info| {
            let label = if info.name.trim().is_empty() {
                info.id.clone()
            } else {
                info.name.clone()
            };
            editor_ui::chrome::ExecCandidate::for_connection(info.id, label, info.connected)
        })
        .collect()
}

/// 工具栏通道下拉的可选项（宿主判定，ui 只摆）
///
/// 可用性只有一处口径：`editor_services::sql::channel::menu_items`；**两档分析通道能不能选**
/// 由 `editor_ports::channels::channel_availability` 从既有事实（登记档 / 驱动能力 / 本文档绑定）
/// 现算——不再是 `ChannelAvailabilitySet::default()` 那个「尚未接入」占位。
/// 判成不可用的项照旧置灰：点了假装切过去、执行时才发现没实现，比置灰更糟。
/// 不可用原因不进菜单行（`PopupMenuItem` 没有悬停位，用户裁决也不要在行尾缀括注），
/// 但会随选项传给工具栏；当前档不可用时显示在通道格 tooltip。
///
/// `connected` 只是把"绑定连接此刻是否已建立"带进来——源库档永远可切（连接没起来执行时
/// 才提示）；没有诊断端口（老装配）时不谎报"未连接"，按已连接算。未绑定连接时也照常生成
/// 三档：源库可切，加速 / 联邦按宿主事实置灰。
fn channel_options_for(
    bind: &SessionBind,
    diag: Option<&DiagPorts>,
    switch: Option<&ChannelSwitch>,
) -> Vec<ChannelOption> {
    let bound = bound_connection(bind);
    let connected = match (bound, diag) {
        (Some(conn), Some(ports)) => ports.connection.is_connected(conn),
        _ => true,
    };
    // `dialect` 同步读快照（无 I/O），契约与 `connection_dialect_label` 同一条
    let driver = match (bound, diag) {
        (Some(conn), Some(ports)) => ports.connection.dialect(conn),
        _ => None,
    };
    let availability = crate::editor_ports::channel_availability(bound, driver.as_deref());
    menu_items(current_channel(switch), connected, &availability)
        .into_iter()
        .map(|item| ChannelOption {
            label: item.label,
            channel: item.channel,
            available: item.available,
            reason: item.reason,
        })
        .collect()
}

/// 会话绑定的连接 id（只对 `ExecTarget::Connection` 有值；内核 / 进程没有"连接方言"）
fn bound_connection(bind: &SessionBind) -> Option<&str> {
    match bind.exec()? {
        ExecTarget::Connection(conn) => Some(conn.as_str()),
        _ => None,
    }
}

/// 连接方言的展示名（状态栏对照段用；`None` = 没绑连接 / 端口没给 / slug 认不出）
fn connection_dialect_label(ports: Option<&DiagPorts>, bind: &SessionBind) -> Option<String> {
    let conn = bound_connection(bind)?;
    let slug = ports?.connection.dialect(conn)?;
    rds_sql::SqlDialect::from_name(&slug).map(|dialect| dialect.label().to_string())
}

/// 切回 SQL 的重连解析结果
enum Rebind {
    /// 匹配到：连接 id 与可直接挂上的绑定
    Bound(SessionBind, String),
    /// 上次有绑定、池里找不到 —— 带上的 label 是给人看的线索
    Missing(String),
    /// 没有可解析的绑定意图（未命名 / 从未用过连接）：留只读，不提示
    Unknown,
}

/// 从便携层 `DocMeta.binding` 还原"该连哪条"：**钉住优先，其次指纹**。
///
/// 钉住（`pinned.id`）命中就直接用，不做指纹校验（用户明说过"就这条"）；
/// 指纹只比方言 + 端点摘要 + 库名三项，**不比 label**——label 可改名，是线索不是身份。
/// 读失败 / 无路径 / 无绑定意图一律 `Unknown`：不猜，宁可留在只读。
fn resolve_rebind(
    adapter: &Rc<RefCell<EditorAdapter>>,
    meta: &Option<Rc<dyn MetaPort>>,
    id: &DocumentId,
) -> Rebind {
    let Some(meta) = meta.clone() else {
        return Rebind::Unknown;
    };
    let path = adapter
        .borrow()
        .store()
        .get(id)
        .and_then(|doc| doc.path().cloned());
    let Some(path) = path else {
        return Rebind::Unknown;
    };
    let target = path.display().to_string();
    let Ok(snapshot) = meta.snapshot(&target) else {
        return Rebind::Unknown;
    };
    let Some(binding) = snapshot.portable.binding.as_ref() else {
        return Rebind::Unknown;
    };
    let connection = adapter.borrow().ports().connection.clone();
    if let Some(conn) = match_connection(binding, &*connection) {
        let bind = SessionBind::new(
            Some(ExecTarget::Connection(ConnRef::new(conn.clone()))),
            Presentation::Dock,
        );
        if let Ok(bind) = bind {
            return Rebind::Bound(bind, conn);
        }
    }
    let label = binding
        .pinned
        .as_ref()
        .and_then(|pinned| pinned.fingerprint.as_ref())
        .map(|fingerprint| fingerprint.label.clone())
        .or_else(|| {
            binding
                .declared
                .as_ref()
                .map(|declared| declared.label.clone())
        });
    match label {
        Some(label) => Rebind::Missing(label),
        None => Rebind::Unknown,
    }
}

/// 绑定意图 → 连接池里的 id（钉住命中优先，其次按指纹找）
fn match_connection(
    binding: &editor_model::meta::types::BindingIntent,
    connection: &dyn ConnectionPort,
) -> Option<String> {
    let pool = connection.list();
    if let Some(pinned) = binding.pinned.as_ref()
        && pool.iter().any(|row| row.id == pinned.id)
    {
        return Some(pinned.id.clone());
    }
    let wanted = binding
        .pinned
        .as_ref()
        .and_then(|pinned| pinned.fingerprint.as_ref())
        .or(binding.declared.as_ref())?;
    pool.iter().find_map(|row| {
        let identity = connection.identity(&row.id)?;
        (identity.dialect == wanted.dialect
            && identity.endpoint_digest == wanted.endpoint_digest
            && identity.database == wanted.database)
            .then(|| row.id.clone())
    })
}

/// 工作台的形态 ← 编辑器规格（`Cells` = 分析笔记；SQL 语言 = SQL；其余算通用文本）
fn face_preset(spec: Option<DocSpec>) -> DocPreset {
    let Some(spec) = spec else {
        // 与 `materialize` 的兜底同口径：没有规格按 SQL 处理（正常路径必有规格）
        return DocPreset::Sql;
    };
    if spec.is_cells() {
        DocPreset::Analysis
    } else if spec.lang() == editor_model::lang::registry::SQL {
        DocPreset::Sql
    } else {
        DocPreset::Text
    }
}

/// 工作台的形态 → 编辑器的新建预设（三档一一对应，不多不少）
fn open_preset(preset: DocPreset) -> editor_model::spec::preset::Preset {
    use editor_model::spec::preset as builtin;
    match preset {
        DocPreset::Sql => builtin::SQL,
        DocPreset::Analysis => builtin::ANALYSIS,
        DocPreset::Text => builtin::GENERAL,
    }
}

/// 编辑器档位 → 接缝档位（工作台不依赖 `editor_model`，两侧各一份枚举，这里唯一翻译）
fn face_tier(tier: FileTier) -> DocTier {
    match tier {
        FileTier::Normal => DocTier::Normal,
        FileTier::Large => DocTier::Large,
        FileTier::Huge => DocTier::Huge,
    }
}

/// 适配器的保存错误 → 接缝的保存分类（唯一翻译点，工作台据此决定弹不弹二次确认）。
///
/// 文案原样来自 `SaveError` 的 `Display`（已含"保存失败："之类完整句），工作台直接上屏、
/// 不再加前缀。分类只用于"值不值得重试"。
fn save_problem(error: SaveError) -> SaveProblem {
    let text = error.to_string();
    if matches!(&error, SaveError::ReadOnly) {
        return SaveProblem::ReadOnly(text);
    }
    if matches!(&error, SaveError::NoPath) {
        return SaveProblem::NoPath(text);
    }
    if matches!(&error, SaveError::Write(_)) {
        return SaveProblem::Write(text);
    }
    SaveProblem::Other(text)
}

/// 打开文档前按需建连（DBeaver 同语义：开 SQL 编辑器顺手连上）。
///
/// 为什么需要：导航的「SQL 编辑器 / SQL 控制台」入口只把连接 id 带进请求，
/// `open_document` 只记 `SessionBind`、不建连；于是文档开出来是「连接未建立」态，
/// 点执行第一步就被 `RunError::NotConnected` 拒（用户看到的就是“编辑器无法执行 SQL”）。
///
/// 建连走端口同一条通道（`ensure_connected` → 导航运行时异步 spawn + 导航泵回填快照），
/// 所以这里**不阻塞** UI 线程；失败也不拦开文档——文档本身可编辑，失败原因由导航面板报。
fn connect_before_open(adapter: &Rc<RefCell<EditorAdapter>>, conn: Option<&str>) {
    let Some(conn) = conn else { return };
    let port = adapter.borrow().ports().connection.clone();
    if port.is_connected(conn) {
        return;
    }
    if let Err(error) = port.ensure_connected(conn) {
        tracing::warn!(connection = conn, error = %error, "editor: 打开文档前的建连没有发起");
    }
}

/// 命令落地后**用户必须看见**的那句话（`None` = 这一档不必提示）
///
/// 为什么要有它：以前只有 `Ran::Failed` 有出口，`Refused` / `NoDocument` / `Unrouted` /
/// `Submitted { notified: false }` 全落一条 debug trace——用户按了执行，界面毫无反应，
/// 只能判断成"功能坏了"。这四档各自意味着完全不同的事，逐档给人话：
///
/// - `Refused`：没有可跑的东西（空文档 / 只有注释 / 光标不在语句上 / 没选中内容）；
/// - `NoDocument`：这份文档还没建模，命令根本没落到任何面板上；
/// - `Unrouted`：文档命令口没装（装配没走到 `init_workspace`），命令没有去处；
/// - `Submitted { notified: false }`：**提交成功但没人收结果**——跑是跑了，回执没有结果区
///   可落，用户永远看不到那份数据，这正是"执行了但什么都没发生"的最常见成因。
fn outcome_notice(tag: &str, ran: &Ran) -> Option<String> {
    match ran {
        Ran::Failed(error) => Some(error.to_string()),
        Ran::Refused => Some(match tag {
            "run.execute-selection" => "没有选中内容，本次没有提交执行".to_string(),
            "run.execute-all" => "这份文档里没有可执行的格".to_string(),
            _ => "这里没有可执行的内容（空文档 / 只有注释 / 光标处没有语句）".to_string(),
        }),
        Ran::NoDocument => Some("这份文档还没建好面板，命令没有落地——关掉重开一次".to_string()),
        Ran::Unrouted => Some("文档命令通道还没接上（工作台未装配），这一步没有执行".to_string()),
        Ran::Submitted {
            notified: false, ..
        } => Some("已提交执行，但这份文档没有结果区，结果不会显示".to_string()),
        _ => None,
    }
}

/// 执行计划被拒的对外理由（`None` = 连方言都取不到）
///
/// 两句话分开说，是因为"没绑连接"和"绑了但不支持"对用户是两件事：前者去选执行器就解决，
/// 后者这一版就是不行。文案同时点名本版覆盖哪几家，免得用户猜。
fn explain_refusal(dialect: Option<&str>) -> String {
    match dialect {
        None => "执行计划：这份文档没有绑定可识别方言的 SQL 连接".to_string(),
        Some(name) => format!(
            "执行计划：方言 {name} 暂不支持（本版只覆盖 PostgreSQL / MySQL / SQLite / DuckDB）"
        ),
    }
}

/// 适配器执行期间的文本端口
struct TextPort<'a> {
    views: &'a RefCell<HashMap<DocumentId, Entity<EditorView>>>,
    cx: &'a App,
    writes: &'a mut HashMap<DocumentId, String>,
}

impl DocumentText for TextPort<'_> {
    fn text(&self, id: &DocumentId) -> Option<String> {
        if let Some(text) = self.writes.get(id) {
            return Some(text.clone());
        }
        self.views
            .borrow()
            .get(id)
            .map(|view| view.read(self.cx).text(self.cx))
    }

    fn set_text(&mut self, id: &DocumentId, text: &str) {
        self.writes.insert(id.clone(), text.to_string());
    }
}

impl EditorGateway for AppEditorGateway {
    fn documents(&self) -> Vec<DocumentFace> {
        let adapter = self.adapter.borrow();
        adapter
            .store()
            .docs()
            .iter()
            .map(|doc| DocumentFace {
                key: DocKey::new(doc.id().as_str()),
                title: adapter
                    .title(doc.id())
                    .unwrap_or_else(|| doc.id().as_str().to_string()),
                preset: face_preset(adapter.spec(doc.id())),
                // 没有路径 = 新建查询 / 新建笔记：项目切换的草稿拦截只认这一类
                untitled: doc.path().is_none(),
                // 控制台档由旁表回答（开文档时记入、另存为成功后退役、关闭时清键）
                transient: self.transient.borrow().contains(doc.id()),
                // 另存为要拿"当前路径"定默认目录 / 文件名（未命名给 `None`）
                path: doc.path().map(|path| path.display().to_string()),
                connection: adapter
                    .binding(doc.id())
                    .and_then(|bind| bind.exec())
                    .and_then(|target| match target {
                        ExecTarget::Connection(conn) => Some(conn.as_str().to_string()),
                        _ => None,
                    }),
                dirty: doc.is_dirty(),
                // 关闭闸门只读这一位：在飞句柄 / 批量队列 / 逐格排程任一有这份文档即忙
                executing: self.entry.is_executing(doc.id()),
                read_only: adapter.read_only(doc.id()),
                tier: face_tier(adapter.tier(doc.id())),
                // 档位原因随面走：工作台不认编辑器模型类型，文案在适配层翻成一句人话
                notice: adapter.tier(doc.id()).notice().map(str::to_string),
            })
            .collect()
    }

    fn content(&self, key: &DocKey, cx: &App) -> Option<String> {
        self.text_of(key, cx)
    }

    fn open_untitled(
        &self,
        preset: DocPreset,
        conn: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<DocKey, String> {
        connect_before_open(&self.adapter, conn);
        let mut request = OpenRequest::untitled(open_preset(preset));
        if let Some(conn) = conn {
            request = request.with_connection(Some(ConnRef::new(conn)));
        }
        self.open(request, window, cx)
    }

    /// 控制台：与 `open_untitled` 同一份请求，只多记一个旁表键。
    ///
    /// 「打开」的复用规则仍生效（空未命名文档会被复用）：复用时同样升格为控制台——
    /// 那份文档本来就是空的，用户感知不到差别，反而省一个空 tab。
    fn open_console(
        &self,
        preset: DocPreset,
        conn: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<DocKey, String> {
        connect_before_open(&self.adapter, conn);
        let mut request = OpenRequest::untitled(open_preset(preset));
        if let Some(conn) = conn {
            request = request.with_connection(Some(ConnRef::new(conn)));
        }
        let key = self.open(request, window, cx)?;
        self.transient.borrow_mut().insert(id_of(&key));
        Ok(key)
    }

    fn active(&self) -> Option<DocKey> {
        self.adapter
            .borrow()
            .store()
            .active_id()
            .map(|id| DocKey::new(id.as_str()))
    }

    fn panel(&self, key: &DocKey) -> Option<PanelFactory> {
        let id = id_of(key);
        // 有结果区宿主就交宿主（SQL 结果页与非 SQL 单元输出页都在其内，上下分栏是同一个面板）；
        // 通用文本仍交裸视图。
        if let Some(host) = self.panels.borrow().get(&id).cloned() {
            return Some(Rc::new(move |_window: &mut Window, _cx: &mut App| {
                host.clone().into_any_element()
            }));
        }
        let entity = self.views.borrow().get(&id)?.clone();
        Some(Rc::new(move |_window: &mut Window, _cx: &mut App| {
            entity.clone().into_any_element()
        }))
    }

    /// 挂进中央 Dock：本层是唯一能把 `Entity<EditorView>` 包成皮肤认识的 `PanelHandle` 的地方
    /// （`EditorView` 的 Dock trait 实现在 `editor_ui::panel::dock`，工作台侧看不到这个类型）。
    fn mount(
        &self,
        key: &DocKey,
        area: &Entity<DockArea>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), String> {
        let id = id_of(key);
        // Dock 句柄随装配记下：关闭 / 丢弃时只有这里认得面板的 `PanelId`，摘面板要它
        *self.area.borrow_mut() = Some(area.downgrade());
        // 挂进 Dock 的必须与 `panel()` 交出去的是同一个实体：可执行文档挂统一宿主，通用文本挂视图
        let panel = if let Some(host) = self.panels.borrow().get(&id).cloned() {
            panel_handle(host)
        } else {
            let entity = self
                .views
                .borrow()
                .get(&id)
                .cloned()
                .ok_or_else(|| format!("这份文档还没有面板：{}", key.as_str()))?;
            panel_handle(entity)
        };
        let panel_id = panel.panel_id(cx);
        // `add_panel_view` 不查重（同一份文档挂两次会在标签组里长出两个节点），
        // 幂等必须先问 Dock 注册表：已在册就只切前台。
        let already_docked = area.read(cx).panel(panel_id).is_some();
        area.update(cx, |area, cx| {
            if !already_docked {
                area.add_panel_view(panel, DockPlacement::Center, None, window, cx);
            }
            area.select_panel(panel_id, window, cx);
        });
        Ok(())
    }

    fn open_query(
        &self,
        sql: &str,
        run: bool,
        conn: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<DocKey, String> {
        connect_before_open(&self.adapter, conn);
        let request = OpenRequest::query(sql, run)
            .with_connection(conn.map(|id| ConnRef::new(id.to_string())));
        self.open(request, window, cx)
    }

    fn open_file(
        &self,
        path: &Path,
        read_only: bool,
        conn: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<OpenedDoc, String> {
        let request = OpenRequest::file(path.display().to_string())
            .read_only(read_only)
            .with_connection(conn.map(|id| ConnRef::new(id.to_string())));
        let (key, how) = self.open_and_report(request, window, cx)?;
        Ok(OpenedDoc {
            key,
            activated: !matches!(how, How::New),
        })
    }

    fn append_sql(&self, key: &DocKey, snippet: &str, window: &mut Window, cx: &mut App) {
        let id = id_of(key);
        let Some(entity) = self.views.borrow().get(&id).cloned() else {
            return;
        };
        let current = entity.read(cx).text(cx);
        let next = append_sql(&current, snippet);
        entity.update(cx, |view, view_cx| view.set_text(next, window, view_cx));
        entity.update(cx, |_, view_cx| view_cx.notify());
        // 追加目标可能不是活动文档：执行 / 状态栏要跟着指过去（否则用户按 Ctrl+Enter 跑的是别人）
        let _ = self.adapter.borrow_mut().focus(&id);
    }

    fn focus(&self, key: &DocKey, _cx: &mut App) {
        let _ = self.adapter.borrow_mut().focus(&id_of(key));
    }

    /// 跳到行列：行列换算与滚动在内核（`EditorView::reveal`），本层只做钥匙 → 实体。
    fn reveal(
        &self,
        key: &DocKey,
        line: usize,
        column: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), String> {
        let entity = self
            .views
            .borrow()
            .get(&id_of(key))
            .cloned()
            .ok_or_else(|| format!("这份文档还没有面板：{}", key.as_str()))?;
        entity.update(cx, |view, view_cx| {
            view.reveal(line, column, window, view_cx)
        });
        Ok(())
    }

    fn save_as(
        &self,
        key: &DocKey,
        path: &std::path::Path,
        cx: &mut App,
    ) -> Result<(), SaveProblem> {
        let body = self
            .text_of(key, cx)
            .ok_or_else(|| SaveProblem::Other(format!("这份文档还没有面板：{}", key.as_str())))?;
        self.adapter
            .borrow_mut()
            .save_as(&id_of(key), path.to_path_buf(), &body)
            .map_err(save_problem)?;
        // 落盘成功 → 面板快照的脏标同帧翻回（store 已由适配器 `mark_saved`；
        // 视图的 `dirty` 只在编辑出口置 true，不在这里翻回就会永远显示"未保存"）
        if let Some(entity) = self.views.borrow().get(&id_of(key)).cloned() {
            entity.update(cx, |view, view_cx| {
                view.set_dirty(false);
                view_cx.notify();
            });
        }
        // 换扩展名 = 换了"按什么语言读"：适配器规格已按新路径重判，视图档案必须跟着换，
        // 否则状态栏与着色停在旧语言（`save_as` 历来只改规格、不通知视图一侧）
        self.sync_view_language(&id_of(key), cx);
        // 有了落点就退役控制台身份：这份文档从此按普通文档活（可保存、随会话恢复）
        self.transient.borrow_mut().remove(&id_of(key));
        // `documents()` 每帧现取，标题 / 规格下一帧自然就是新值，不需要额外通知
        Ok(())
    }

    /// 普通保存：文本取自面板（正在编辑的那份），落盘与清脏归适配器。
    ///
    /// 与 `save_as` 同一条脏标翻回路径：成功后视图的"未保存"必须在同帧消失，
    /// 否则用户看着脏标还在、下一次 `close` 又被拒。
    fn save(&self, key: &DocKey, cx: &mut App) -> Result<std::path::PathBuf, SaveProblem> {
        let body = self
            .text_of(key, cx)
            .ok_or_else(|| SaveProblem::Other(format!("这份文档还没有面板：{}", key.as_str())))?;
        let path = self
            .adapter
            .borrow_mut()
            .save(&id_of(key), &body)
            .map_err(save_problem)?;
        if let Some(entity) = self.views.borrow().get(&id_of(key)).cloned() {
            entity.update(cx, |view, view_cx| {
                view.set_dirty(false);
                view_cx.notify();
            });
        }
        // 落盘成功 = "这里"是这一版内容上的位置，顺手记进本机层
        self.remember_view(&id_of(key), cx);
        Ok(path)
    }

    /// 「照磁盘重载」：读盘 → 整篇替换视图 → 翻回脏标（草稿箱冲突消解的那条）。
    ///
    /// 复用打开文件的一次性写回通道（`TextPort` 收、`materialize` 落），
    /// 所以"视图在不在"的两种情形与打开路径完全一致，不另写一套落文本逻辑。
    fn reload(&self, key: &DocKey, window: &mut Window, cx: &mut App) -> Result<(), String> {
        let id = id_of(key);
        let app: &App = cx;
        let mut writes = HashMap::new();
        {
            let mut port = TextPort {
                views: &self.views,
                cx: app,
                writes: &mut writes,
            };
            self.adapter
                .borrow_mut()
                .reload(&id, &mut port)
                .map_err(|error| error.to_string())?;
        }
        let text = writes.remove(&id);
        self.materialize(&id, text, window, cx);
        // 内容换了一版但已与磁盘一致：视图脏标同帧翻回（store 已由适配器 `mark_saved`）
        if let Some(entity) = self.views.borrow().get(&id).cloned() {
            entity.update(cx, |view, view_cx| {
                view.set_dirty(false);
                view_cx.notify();
            });
        }
        Ok(())
    }

    fn close(&self, key: &DocKey, window: &mut Window, cx: &mut App) -> Result<(), String> {
        self.close_inner(key, window, cx, false)
    }

    fn discard(&self, key: &DocKey, window: &mut Window, cx: &mut App) -> Result<(), String> {
        self.close_inner(key, window, cx, true)
    }

    fn cancel_execution(&self, key: &DocKey, cx: &mut App) -> bool {
        let id = id_of(key);
        // 复用既有停止链路：先停批量 / 逐格排程，再请求中断在飞句柄；不受理时 cancel_run 自行弹警告
        matches!(
            self.entry.cancel_run("doc.close-cancel", &id, cx),
            Ran::Delegated
        )
    }

    fn signals(&self, key: &DocKey, cx: &mut App) -> Option<Entity<EditorSignalSeat>> {
        let id = id_of(key);
        if let Some(seat) = self.seats.borrow().get(&id).cloned() {
            return Some(seat);
        }
        // 没有视图实体 = 这份文档没有可转发的上游，工作台拿不到座（照 `documents()` 的空口处理）
        let view = self.views.borrow().get(&id).cloned()?;
        let seat = cx.new(|_| EditorSignalSeat::new());
        let doc_key = key.clone();
        let seat_in_cb = seat.clone();
        // 一次订阅把三条上游事件折成三条接缝信号：工作台此后只认 `EditorSignal`
        let sub = cx.subscribe(
            &view,
            move |_view: Entity<EditorView>, event: &EditorViewEvent, cx: &mut App| {
                let signal = match event {
                    EditorViewEvent::StatusChanged => EditorSignal::StatusChanged(doc_key.clone()),
                    EditorViewEvent::FederatedChannelActivated => {
                        EditorSignal::FederatedChannelActivated(doc_key.clone())
                    }
                    EditorViewEvent::ExecutionFailed { reason, .. } => {
                        EditorSignal::ExecutionFailed {
                            document: doc_key.clone(),
                            reason: reason.clone(),
                        }
                    }
                    // 语言落盘由面板建好时的 `subscribe_language` 直接接住（适配器 + 便携层），
                    // 不走工作台通道：工作台不认识语言，也不该为了元数据再绕一圈
                    EditorViewEvent::LanguageChanged { .. } => return,
                    // 模式切换同理：绑定由 `subscribe_mode` 直接收口，工作台不认识模式
                    // （它只在状态栏看到文案；外壳与执行谓词都在视图 / 适配器内部换）
                    EditorViewEvent::ModeChanged { .. } => return,
                    // 方言落盘同理：`subscribe_dialect` 直接写便携层，工作台不认识方言
                    EditorViewEvent::DialectChanged { .. } => return,
                    // 书签落盘同理：`subscribe_bookmarks` 直接写便携层
                    EditorViewEvent::BookmarksChanged { .. } => return,
                    // 「设为默认」同理：`subscribe_toolbar_default` 直接写设置库并广播，
                    // 工作台不认识"默认布局"，也不该为它绕一圈
                    EditorViewEvent::ToolbarDefaultRequested { .. } => return,
                };
                seat_in_cb.update(cx, |seat, cx| seat.push(signal, cx));
            },
        );
        self.seats.borrow_mut().insert(id.clone(), seat.clone());
        self.seat_subs.borrow_mut().insert(id, sub);
        Some(seat)
    }

    /// 会话落库：只写 `worth_saving` 判为真的那些（判据在 model，不在这里重写）
    ///
    /// 落库走同步 API（`WorkbenchSessions::open()` 内部 `acquire_sync`），只在 GPUI 主线程
    /// 的退出/切项目时机调用——与 `editor_install` 末尾的旧会话导入同一调用位置约定。
    fn save_sessions(&self, cx: &App) -> Result<usize, String> {
        let Some(sessions) = WorkbenchSessions::open() else {
            return Err("会话库未就绪（全局库还没打开），本次不落会话".to_string());
        };
        let project_id = self.project_id.borrow().clone();
        let mut saved = 0usize;
        for snap in self.snapshots(cx) {
            if !snap.worth_saving() {
                continue;
            }
            sessions.save(&project_id, &snap)?;
            saved += 1;
        }
        Ok(saved)
    }

    /// 会话恢复：读库 → 倒序（最早编辑的先开）→ 逐份打开并还原
    ///
    /// 单份失败只跳过：文件可能已被删（`open_file` 会读盘），不能让一份坏文件挡住其余会话。
    /// 通道用面板内部 setter 摆回去，**不发** `FederatedChannelActivated`——恢复不是用户手动切通道，
    /// 不该顺手把右栏展开（那是 `set_channel` 的副作用，见 N5-4b-5）。
    ///
    /// 会话按**作用域**隔离：`editor_contexts` 的主键是 `(project_id, id)`，这里只读
    /// 当前项目那一份。旧版的"按绝对路径前缀过滤"已删——它只能挡住路径前缀，挡不住
    /// 同一外部文件在两个项目各开一份的覆盖问题（2026-12-03 实测泄漏）。
    ///
    /// `project_root` 只作兜底：装配点没注入作用域时（测试 / 早期调用）从 `.RSmeta/project.json`
    /// 现读一次 `id`。
    fn restore_sessions(
        &self,
        project_root: Option<&std::path::Path>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Vec<DocKey>, String> {
        let Some(sessions) = WorkbenchSessions::open() else {
            return Err("会话库未就绪（全局库还没打开），本次不恢复".to_string());
        };
        let project_id = {
            let injected = self.project_id.borrow().clone();
            if injected.is_empty() {
                project_root
                    .and_then(crate::editor_ports::session::project_id_of)
                    .unwrap_or_default()
            } else {
                injected
            }
        };
        let docs = sessions.load_all(&project_id)?;
        let mut order: Vec<DocKey> = Vec::new();
        for doc in docs.into_iter().rev() {
            let Some(path) = doc.path.clone() else {
                continue;
            };
            let key = match self.open_file(&path, false, doc.connection.as_deref(), window, cx) {
                Ok(opened) => opened.key,
                Err(reason) => {
                    tracing::warn!("会话恢复跳过 {}：{reason}", path.display());
                    continue;
                }
            };
            if let Some(view) = self.view_of(&key) {
                let window = &mut *window;
                view.update(cx, |view, view_cx| {
                    view.restore(&doc, window, view_cx);
                    // 通道不带事件：恢复只摆状态，不触发"首切联邦展开右栏"
                    view.panel_mut().set_channel(doc.channel);
                });
            }
            order.push(key);
        }
        Ok(order)
    }

    /// 执行成功回执：取一次清空（泵的成功回流口往里推，见 `push_execution_succeeded`）
    fn take_exec_receipts(&self) -> Vec<DocKey> {
        std::mem::take(&mut *self.exec_receipts.borrow_mut())
    }

    /// 诊断一拍（工作台每秒泵调一次；口径全在 `pump_diagnostics` 上）
    fn refresh_diagnostics(&self, cx: &mut App) {
        self.pump_diagnostics(cx);
    }

    /// 项目锁 / 连接策略变化：逐份**现读**锁快照推回面板（正文只读位与徽标一起翻）
    ///
    /// 项目可能在文档打开之后被锁上（另一实例占用）或解锁（关闭项目），打开那一刻的快照
    /// 不足以兑现"只读文档打不了字"。这里不缓存、不比对上次——比对交给 `EditorView::set_lock`
    /// （它只在真的变了才 emit + notify，多喊几声也不会抖动）。
    fn refresh_locks(&self, cx: &mut App) {
        // 先取齐"文档 + 锁"，再逐个 update：借用 adapter 期间不能 update 实体（会再借 adapter）
        let docs: Vec<(DocumentId, editor_model::readonly::ReadOnly)> = {
            let adapter = self.adapter.borrow();
            adapter
                .store()
                .docs()
                .iter()
                .map(|doc| (doc.id().clone(), adapter.lock(doc.id())))
                .collect()
        };
        if docs.is_empty() {
            return;
        }
        let views: Vec<(DocumentId, Entity<EditorView>)> = self
            .views
            .borrow()
            .iter()
            .map(|(id, view)| (id.clone(), view.clone()))
            .collect();
        for (id, lock) in docs {
            let Some(view) = views.iter().find(|(key, _)| key == &id).map(|(_, v)| v) else {
                continue;
            };
            view.update(cx, |view, view_cx| view.set_lock(lock, view_cx));
        }
    }
}

/// 当前毫秒（诊断缓存 `CatalogCache` 的 TTL 口径与它一致）
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// 补全的候选目录来源（每次请求现取：绑定连接 → 目录快照）
///
/// 传弱引用而不是 `Rc<Entry>`：provider 挂在文档内核上，内核的寿命可以长过网关装配点，
/// 强引用会把 `Entry ← 网关 ← store` 那条环补回来（`Entry::store` 已为此用弱引用）。
fn completion_source(entry: Weak<Entry>, id: &DocumentId) -> crate::sql_completion::CatalogSource {
    let document = id.clone();
    Rc::new(move || entry.upgrade()?.completion_catalog(&document))
}

/// 跳转定义的宿主动作：目标 → 导航树定位（`Shared::request_reveal` 那条口）
///
/// 为什么在这里翻 `ObjectRef`：右侧（导航树）只认 `engine::ObjectRef`，而"定义"在编辑器侧
/// 是 `rds_sql::JumpTarget` —— 翻译只发生一次，落在装配层（ui 不许依赖 engine，services
/// 不许依赖 GPUI）。
///
/// 口径：
/// - 落点读**跳的那一刻**的插座（工作台首帧才注入端口，早读等于永远读不到）；
/// - 列引用定位到**所属表**：导航树的列节点可能在分页目录里没展开，跳过去落空不如定位表；
/// - 任一环缺（插座没注入 / 无绑定连接 / 目标不是本连接的）→ `false`，内核不接管，
///   光标留在原处——如实，不假装跳到了。
fn jump_sink(
    entry: Weak<Entry>,
    id: &DocumentId,
    ports: Rc<RefCell<Option<ResultIoSlots>>>,
) -> crate::sql_jump::JumpSink {
    let document = id.clone();
    Rc::new(move |object: crate::sql_jump::JumpObject| {
        let reveal = ports
            .borrow()
            .as_ref()
            .map(|slots| slots.reveal_object.clone());
        let Some(reveal) = reveal else {
            return false;
        };
        let Some(port) = workbench::editor_seam::reveal_object(&reveal) else {
            return false;
        };
        let Some(entry) = entry.upgrade() else {
            return false;
        };
        let Some(conn) = entry.bound_connection(&document) else {
            return false;
        };
        let (schema, table) = split_qualified(&object.table);
        // 目录层级（catalog）在导航树按空串处理：与结果区引用页「打开目标对象」同一口径
        port(engine::ObjectRef::table(conn, "", schema, table));
        true
    })
}

/// `schema.table` / `catalog.schema.table` / `table` → (schema, table)
///
/// 三段以上只取末两段：导航树没有 catalog 层，多出来的前缀只会让定位落空。
fn split_qualified(qualified: &str) -> (String, String) {
    match qualified.rsplit_once('.') {
        Some((prefix, table)) => {
            let schema = prefix
                .rsplit_once('.')
                .map(|(_, schema)| schema)
                .unwrap_or(prefix);
            (schema.to_string(), table.to_string())
        }
        None => (String::new(), qualified.to_string()),
    }
}

/// 会话归属比较用路径：统一 `/`、统一小写、去掉 Windows 扩展前缀。
///
/// 会话行里的 id 有 `d:/...` 也有 `//?/d:/...` 两种形态（同一文件），
/// 直接 `Path::starts_with` 会因前缀与大小写判成不同项目。
///
/// 会话已改按 `(project_id, id)` 作用域隔离，前缀过滤退场；这两个函数只留作
/// Windows 路径归一化的回归用例。
#[cfg(test)]
fn comparable_path(path: &std::path::Path) -> String {
    comparable_path_str(&path.to_string_lossy())
}

#[cfg(test)]
fn comparable_path_str(raw: &str) -> String {
    let lowered = raw.replace('\\', "/").to_lowercase();
    let stripped = lowered
        .strip_prefix("//?/")
        .or_else(|| lowered.strip_prefix("//./"))
        .unwrap_or(lowered.as_str());
    stripped.to_string()
}

/// 项目根比较串：补尾 `/`，避免 `a1/a1` 误吞 `a1/a1x/...`。
#[cfg(test)]
fn comparable_path_prefix(root: &std::path::Path) -> String {
    let mut prefix = comparable_path(root);
    if !prefix.ends_with('/') {
        prefix.push('/');
    }
    prefix
}

/// 文本指纹（诊断去重用）：只回答"这份文本变没变"，不参与任何语义判断
fn text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

impl Entry {
    /// 目录快照 + 代际 + 驱动名（未绑连接三样全 `None`）
    ///
    /// 目录走 `CatalogCache`：TTL / 代际 / "同一连接同时只载一次"都是 M2-4 定好的口径，
    /// 诊断、补全与静态分析面板（列血缘）共用这一份——两套缓存就会出现
    /// "补全能看到新表、血缘还按旧目录追"。
    fn catalog_snapshot(
        &self,
        conn: Option<&str>,
        now_ms: i64,
    ) -> (Option<Catalog>, Option<u64>, Option<String>) {
        let Some(conn) = conn else {
            return (None, None, None);
        };
        let driver = self
            .diag_ports
            .borrow()
            .as_ref()
            .and_then(|ports| ports.connection.dialect(conn));
        let mut cache = self.catalogs.borrow_mut();
        let hit = match cache.lookup(conn, now_ms) {
            Lookup::Fresh(catalog) => Some(catalog.clone()),
            _ => None,
        };
        if let Some(catalog) = hit {
            let generation = cache.generation_of(conn);
            return (Some(catalog), generation, driver);
        }
        let Some(ports) = self.diag_ports.borrow().clone() else {
            let generation = cache.generation_of(conn);
            return (None, generation, driver);
        };
        match cache.begin_load(conn, now_ms) {
            Some(generation) => {
                let catalog = catalog_from_port(ports.metadata.as_ref(), conn, None);
                cache.commit(conn, generation, catalog.clone(), now_ms);
                (Some(catalog), Some(generation), driver)
            }
            // 过期但另一拍正在载：这一拍不报语义诊断（下一拍就有），不阻塞也不空转
            None => {
                let generation = cache.generation_of(conn);
                (None, generation, driver)
            }
        }
    }

    /// 补全候选目录：绑定连接的目录快照（与诊断同一份 `CatalogCache`）
    ///
    /// 每次按键问一次，必须**同步 + 内存**：`catalog_snapshot` 只读缓存；缓存过期时它就
    /// 地从元数据端口装一份（端口本身是内存快照，不连库）。未绑定连接 → `None`
    /// （补全只给关键字与函数——如实，不假装有元数据）。
    fn completion_catalog(&self, id: &DocumentId) -> Option<Catalog> {
        let conn = {
            let adapter = self.adapter.borrow();
            bound_connection(adapter.binding(id)?)?.to_string()
        };
        self.catalog_snapshot(Some(&conn), now_ms()).0
    }

    /// 文档绑定的连接 id（跳转定义造 `ObjectRef` 要它；未绑定 → `None`）
    ///
    /// 与 `completion_catalog` 同一份来源（适配器的 `SessionBind`）：这里不读目录，
    /// 因为落点只需要"哪条连接下的对象"，对象名由跳转目标自己带。
    fn bound_connection(&self, id: &DocumentId) -> Option<String> {
        let adapter = self.adapter.borrow();
        bound_connection(adapter.binding(id)?).map(str::to_string)
    }

    /// 记下这份文档刚提交出去的句柄（终态到达时由 `clear_inflight` 摘掉）
    fn track_inflight(&self, id: &DocumentId, handle: &str) {
        self.inflight
            .borrow_mut()
            .insert(id.clone(), handle.to_string());
    }

    /// 摘掉在飞句柄（**只在句柄对得上时摘**）
    ///
    /// 为什么要比对：批量 / 逐格是"一条跑完再交下一条"，上一条的终态信封与下一条的提交
    /// 可能在同一拍里先后发生；若不看句柄就删，会把刚记下的新句柄一起抹掉。
    fn clear_inflight(&self, id: &DocumentId, handle: &str) {
        let mut table = self.inflight.borrow_mut();
        if table.get(id).map(String::as_str) == Some(handle) {
            table.remove(id);
        }
    }

    /// 单文档在途判定的纯口径：三张执行态表任一含该 id 即「还在跑 / 已排程」。
    ///
    /// 值类型用泛型放开，单测可直接塞 `()` 造假表，不必构造 `RunTarget` / `NotebookRun`。
    fn executing_in_tables<A, B, C>(
        inflight: &HashMap<DocumentId, A>,
        batch: &HashMap<DocumentId, B>,
        notebook: &HashMap<DocumentId, C>,
        id: &DocumentId,
    ) -> bool {
        inflight.contains_key(id) || batch.contains_key(id) || notebook.contains_key(id)
    }

    /// 这份文档是否还有"在飞或已排程"的执行（关 Tab 前确认闸门的只读判据）。
    ///
    /// 三类任一即算：① `inflight` 里已提交未终态的句柄；② `batch` 整篇批量 FIFO；
    /// ③ `notebook` 逐格「全部运行」排程。不能用 `pump.is_busy()`——那是全局口径，
    /// 会把别的文档的执行误算到这份头上。
    fn is_executing(&self, id: &DocumentId) -> bool {
        let inflight = self.inflight.borrow();
        let batch = self.batch.borrow();
        let notebook = self.notebook.borrow();
        Self::executing_in_tables(&inflight, &batch, &notebook, id)
    }

    /// 停止执行（刀 D-6）：先停排程，再请求中断在飞的那条
    ///
    /// 两件事**分开做、分别如实回报**，因为它们的可停性不同：
    /// ① 「全部运行」的排程器是本进程里的队列，停它一定成功（不交下一格）；
    /// ② 真正在跑的那条能不能中断取决于后端（源库 SQL / 进程可中断；内核在 Windows 上只能
    ///    重启、本地加速与联邦 DuckDB 没有取消入口），后端说 `false` 就照实说"停不下来"，
    ///    不假称已停——否则用户会盯着一个还在跑的结果当成卡死。
    ///
    /// 返回 `Ran::Delegated`=已请求（或排程已停）、`Ran::Refused`=这份文档没有在跑的执行。
    fn cancel_run(&self, tag: &str, id: &DocumentId, cx: &mut App) -> Ran {
        // ① 停排程：两个队列都摘掉就是停——续跑口靠"表里没有这份文档"不再交下一条
        //    （`advance_batch` 的批量队列 / `resume_notebook` 的逐格排程）
        let stopped_batch = self.batch.borrow_mut().remove(id).is_some();
        let stopped_schedule = {
            let mut runs = self.notebook.borrow_mut();
            runs.remove(id).map(|mut run| run.runner.cancel()).is_some()
        };
        if stopped_schedule && let Some(ledger) = self.ledger() {
            ledger.borrow_mut().finish_run(id, true);
        }
        // ② 在飞的那条：句柄表里没有 = 没有提交出去（或刚结束）
        let Some(handle) = self.inflight.borrow().get(id).cloned() else {
            if stopped_schedule || stopped_batch {
                tracing::info!(
                    tag,
                    document = id.as_str(),
                    "editor: 已停排程（当前那条已结束）"
                );
                return Ran::Delegated;
            }
            tracing::info!(
                tag,
                document = id.as_str(),
                "editor: 停止执行被拒（没有在跑的执行）"
            );
            return Ran::Refused;
        };
        let accepted = self
            .pump
            .borrow()
            .as_ref()
            .map(|pump| pump.borrow().cancel(id, &handle))
            .unwrap_or(false);
        if accepted {
            tracing::info!(
                tag,
                document = id.as_str(),
                handle = handle.as_str(),
                stopped_schedule = stopped_schedule || stopped_batch,
                "editor: 中断已受理"
            );
            return Ran::Delegated;
        }
        // 不受理：按后端说清是哪种"停不下来"，不要一句笼统的"失败"
        let backend = self.adapter.borrow().binding(id).map(|bind| bind.backend());
        let reason = match backend {
            Some(editor_model::session::BackendKind::Kernel) => {
                "内核上的执行停不下来（Windows 内核只能重启，不能中断）；它会跑完这一格"
            }
            Some(editor_model::session::BackendKind::Connection) => {
                "数据库没有受理这次中断（可能已经跑完，或驱动不支持取消）"
            }
            Some(editor_model::session::BackendKind::Process) => "进程没有受理这次中断",
            Some(editor_model::session::BackendKind::None) | None => "这份文档没有在跑的执行",
        };
        tracing::warn!(
            tag,
            document = id.as_str(),
            handle = handle.as_str(),
            "editor: 中断未受理"
        );
        notification::notify_warning("停止执行", Some(reason), cx);
        Ran::Refused
    }

    /// 关闭文档时的静默执行态清理（刀5-3）：停本地排程、清在飞句柄、立泵墓碑并注销宿主。
    ///
    /// 与 [`Self::cancel_run`] 的分工：
    /// - 「取消并关闭」闸门在用户确认时已经调过 `cancel_run`（发后端中断、不受理会弹警告）；
    /// - 本方法只做**关闭后的本地回收**，不重复请求中断、不弹通知：摘掉 `batch` / `notebook`
    ///   队列（续跑口据此不再交下一条）、直接清 `inflight`（终态会被泵墓碑丢弃，不再走
    ///   `clear_inflight` 按句柄比对）、让泵丢弃该文档迟到事件并移除宿主 Weak。
    ///
    /// 不保证后端任务停止：不支持取消的内核 / 连接仍可能在后台跑完，墓碑只丢弃其本进程副作用
    /// （结果复活、关闭后通知、续跑、审计回写），与确认对话框的如实告知一致。
    fn detach_execution(&self, id: &DocumentId) {
        // ① 本地排程：摘掉队列即停续跑（与 cancel_run 同一套本地动作，但不发中断、不提示）
        let stopped_batch = self.batch.borrow_mut().remove(id).is_some();
        let stopped_schedule = {
            let mut runs = self.notebook.borrow_mut();
            runs.remove(id).map(|mut run| run.runner.cancel()).is_some()
        };
        if stopped_schedule && let Some(ledger) = self.ledger() {
            ledger.borrow_mut().finish_run(id, true);
        }
        if stopped_batch || stopped_schedule {
            tracing::info!(document = id.as_str(), "editor: 关闭文档，已清本地执行排程");
        }
        // ② 在飞句柄：关闭即清，不等终态（终态到达时已被墓碑整体丢弃）
        self.inflight.borrow_mut().remove(id);
        // ③ 泵墓碑 + 宿主注销（泵未装 = 老装配 / 测试档，跳过）
        if let Some(pump) = self.pump.borrow().as_ref() {
            let mut pump = pump.borrow_mut();
            pump.mark_closed(id.clone());
            pump.unregister(id);
        }
    }

    /// 文档重新打开（同一 `DocKey` 的 `DocumentId` 会复用）：清除关闭墓碑，
    /// 避免上一轮关闭后的迟到事件过滤误伤重开后的新会话（刀5-3）。幂等。
    fn reopen_document(&self, id: &DocumentId) {
        if let Some(pump) = self.pump.borrow().as_ref() {
            pump.borrow_mut().unmark_closed(id);
        }
    }

    /// 「遇错即停」当前开没开（表里没有 = 关：与 `BatchPolicy::default()` 同档）
    fn stop_on_error(&self, id: &DocumentId) -> bool {
        self.stop_on_error
            .borrow()
            .get(id)
            .copied()
            .unwrap_or(false)
    }

    /// 切「遇错即停」（刀 D-8）：翻本表那一位，再回写面板快照（菜单勾选态读它）
    ///
    /// 回写走 `window.defer`：`run_command` 有时就在视图 update 栈里（与 `sql.tx` 同一个坑），
    /// 同步 `view.update` 会撞"already being updated"。
    fn toggle_stop_on_error(
        &self,
        tag: &str,
        id: &DocumentId,
        window: &mut Window,
        cx: &mut App,
    ) -> Ran {
        let Some(view) = self.views.borrow().get(id).cloned() else {
            return Ran::NoDocument;
        };
        let next = !self.stop_on_error(id);
        self.stop_on_error.borrow_mut().insert(id.clone(), next);
        window.defer(cx, move |_window, cx| {
            view.update(cx, |view, view_cx| {
                view.set_stop_on_error(next, view_cx);
            });
        });
        tracing::info!(
            tag,
            document = id.as_str(),
            stop_on_error = next,
            "editor: 遇错即停已切换"
        );
        Ran::Delegated
    }

    /// 命令出口：`run.*` 三条命令的唯一落点
    ///
    /// 顺序是有意的——**先提交、再登记**：提交失败（未绑定 / 只读 / 未连接）时不该把一个
    /// 永远等不到回执的宿主塞进泵；提交成功后才登记，泵下一帧就能把结果送到它手上。
    /// 登记用弱引用：宿主随 Dock 关闭被摘掉时，泵下一帧 `upgrade()` 拿不到就自然跳过。
    fn run_command(
        &self,
        command: HostCommand,
        id: &DocumentId,
        window: &mut Window,
        cx: &mut App,
    ) -> Ran {
        // 函数手册（`help.function-manual`）：目录在 `rds-sql`（editor/ui 不许依赖它），
        // 所以这扇窗由宿主开——与 `sql.resources` 同一条"宿主开窗"纪律。视图只提供
        // "插到光标处"的落点（`EditorView::insert_function_call`）。
        if command.tag == "help.function-manual" {
            let Some(view) = self.views.borrow().get(id).cloned() else {
                return Ran::NoDocument;
            };
            crate::function_manual::open(window, cx, view);
            return Ran::Delegated;
        }
        // 状态栏点方言（刀 6b）：与工具栏同一扇预览窗，但确认后**正文与方言一起换**
        // （用户裁决「方言切换 = 方言转换（预览窗确认）」；取消则两样都不变）。
        // 源方言优先用触发那一刻视图上的值（命令参数带出），缺失再按文档方言兜底。
        if command.tag == "sql.translate.to" {
            let Some(view) = self.views.borrow().get(id).cloned() else {
                return Ran::NoDocument;
            };
            let Some(HostCommandArgs::TranslateTo { from, to }) = command.args else {
                return Ran::Refused;
            };
            let source = from
                .as_deref()
                .and_then(rds_sql::SqlDialect::from_name)
                .or_else(|| {
                    self.open_dialect(id)
                        .and_then(|choice| rds_sql::SqlDialect::from_name(&choice.slug))
                })
                .unwrap_or(rds_sql::SqlDialect::Ansi);
            let Some(target) = rds_sql::SqlDialect::from_name(&to) else {
                return Ran::Refused;
            };
            // 确认时要写进视图的方言项：从宿主那张表里取原样的 `DialectChoice`
            // （label / selectable 与状态栏选择器同一份，避免自己拼一份不一致的）
            let commit = dialect_choices()
                .into_iter()
                .find(|choice| choice.slug == to);
            crate::sql_translate::open_translate(
                window,
                cx,
                view,
                command.text.clone(),
                command.selection,
                source,
                Some(target),
                commit,
            );
            return Ran::Delegated;
        }
        // 方言转译（刀 6）：源方言取**文档**的解析方言（`open_dialect`：便携层 → 连接 → Ansi），
        // 不是连接方言——转译改的是正文的写法，执行仍按连接方言（用户裁决「方言只改解析口径」）。
        // 预览窗由宿主直接开（不借实体），确认写回在窗内完成。
        if command.tag == "sql.translate" {
            let Some(view) = self.views.borrow().get(id).cloned() else {
                return Ran::NoDocument;
            };
            let source = self
                .open_dialect(id)
                .and_then(|choice| rds_sql::SqlDialect::from_name(&choice.slug))
                .unwrap_or(rds_sql::SqlDialect::Ansi);
            crate::sql_translate::open_translate(
                window,
                cx,
                view,
                command.text.clone(),
                command.selection,
                source,
                None,
                None,
            );
            return Ran::Delegated;
        }
        // SQL 静态分析（刀 7）：不进 `run.*` / 文档命令链路——services 算完，宿主直接开只读对话框。
        // 必须在 `RunCommand::parse` 之前拦：这两条 tag 既不是 `run.*`，也不是宿主文档命令
        // （落到 `doc_commands` 端口只会得到"未接线"）。
        if matches!(command.tag, "sql.resources" | "sql.lineage" | "sql.explain") {
            let dialect = self.dialect_of(id);
            match command.tag {
                "sql.resources" => {
                    crate::sql_panel::open_resources(window, cx, &command.text, dialect.as_deref())
                }
                "sql.explain" => {
                    // 计划窗口（用户裁决 2026-12-05）：DuckDB 给引擎真实三层计划，其余方言由
                    // services 给「静态计划（本地推导）」——来源不可选，窗口里写明是哪一侧。
                    let conn = self.connection_of(id);
                    let dialect = self
                        .dialect_of(id)
                        .and_then(|slug| rds_sql::SqlDialect::from_name(&slug))
                        .unwrap_or(rds_sql::SqlDialect::Ansi);
                    crate::sql_explain_window::open_explain_window(
                        window,
                        cx,
                        command.text.clone(),
                        dialect,
                        conn,
                    );
                }
                _ => {
                    // 目录：走与诊断 / 补全同一个 `CatalogCache`（同一代目录，不另立一套）。
                    // 未绑连接 / 目录还没载 → `None`，血缘退回纯静态（常量与表达式列照样能追）。
                    let catalog = self
                        .connection_of(id)
                        .and_then(|conn| self.catalog_snapshot(Some(&conn), now_ms()).0);
                    // 作用域只有选区 / 文档：有选区就是选区（必须是完整语句，否则面板会告知），
                    // 没有选区就是整篇文档——光标所在语句不参与血缘（那条口径归悬浮提示）。
                    crate::sql_panel::open_lineage(
                        window,
                        cx,
                        &command.text,
                        command.selection,
                        dialect.as_deref(),
                        catalog,
                    );
                }
            }
            return Ran::Delegated;
        }
        // 工具栏连接下拉（`session.bind`）：把这份文档改绑到另一条连接。
        //
        // 一次换五处，漏一处就会出现"工具栏说 A、执行器跑 B"：
        // ① 适配器 `SessionBind`（执行目标 / 可执行位）；② 便携层 `DocMeta.binding`（钉住，重开还原）；
        // ③ SQL 供给层（按新绑定的方言重装词法 / 语义 / 跳转）；④ 视图方言；⑤ 视图会话快照。
        // 事务态**不搬**：旧连接的事务归用户自己处理（不替人提交 / 回滚），
        // 新连接的开关位在回写快照时现取。
        //
        // 回写一律进 `window.defer`：这条命令由工具栏点击（`&self` 借用期内）同步转进来，
        // 同步 `view.update` 会撞"already being updated"（与 `sql.channel` 同一个坑）。
        if command.tag == "session.bind" {
            let Some(HostCommandArgs::Connection(conn_id)) = command.args else {
                return Ran::Refused;
            };
            let Some(view) = self.views.borrow().get(id).cloned() else {
                return Ran::NoDocument;
            };
            let Some(ports) = self.diag_ports.borrow().clone() else {
                return Ran::Failed(RunError::Submit(
                    "连接端口还没接上（宿主未装配诊断端口）".to_string(),
                ));
            };
            // 只在宿主可见清单里绑：拿一个不存在的 id 绑，等于造一份永远连不上的文档
            let Some(info) = ports
                .connection
                .list()
                .into_iter()
                .find(|info| info.id == conn_id)
            else {
                return Ran::Failed(RunError::Submit(
                    "这条连接已不在当前清单里，请刷新导航后重试".to_string(),
                ));
            };
            // 选连接即建连：工具栏的连接下拉里离线连接**不置灰**（元数据没连接信息的文档
            // 要靠它开连接），选中这一下就是"把它连上"的时机。已连的是空操作；
            // 失败（未打开项目 / 凭据解不开）如实拒绝，不写一份连不上的绑定。
            if let Err(error) = ports.connection.ensure_connected(&conn_id) {
                return Ran::Failed(RunError::Submit(format!("连接失败：{error}")));
            }
            let bind = match SessionBind::new(
                Some(ExecTarget::Connection(ConnRef::new(conn_id.clone()))),
                Presentation::Dock,
            ) {
                Ok(bind) => bind,
                Err(error) => return Ran::Failed(RunError::Submit(error.to_string())),
            };
            self.adapter.borrow_mut().set_binding(id, bind.clone());
            // 换连接 = 换命名空间：旧 schema 在这条库上可能根本不存在，解绑回连接默认
            // （不解就会让"绑定 conn-2 后在 sales 上跑"成为静默事实）
            self.adapter.borrow_mut().set_schema(id, None);
            // 便携层钉住：只写有路径的文档（查询面板 / 未命名没有跟随文件的元数据）
            if let Some(meta) = self.meta.clone()
                && let Some(path) = self
                    .adapter
                    .borrow()
                    .store()
                    .get(id)
                    .and_then(|doc| doc.path().cloned())
            {
                let target = path.display().to_string();
                if let Ok(snapshot) = meta.snapshot(&target) {
                    let fingerprint =
                        ports
                            .connection
                            .identity(&conn_id)
                            .map(|identity| ConnFingerprint {
                                dialect: identity.dialect,
                                endpoint_digest: identity.endpoint_digest,
                                database: identity.database,
                                label: info.name.clone(),
                            });
                    let next = Some(BindingIntent {
                        declared: fingerprint.clone(),
                        pinned: Some(Pinned {
                            id: conn_id.clone(),
                            fingerprint,
                        }),
                    });
                    let mut portable = snapshot.portable;
                    if portable.binding != next {
                        portable.binding = next;
                        if let Err(error) = meta.save_doc(&target, &portable) {
                            tracing::warn!(
                                document = id.as_str(),
                                connection = conn_id.as_str(),
                                %error,
                                "editor: 连接绑定落盘失败"
                            );
                        }
                    }
                }
            }
            // 新会话快照按新绑定现算：方言对照、事务位、通道可选项、连接候选全换一份
            let connection_dialect = connection_dialect_label(Some(&ports), &bind);
            // 事务按**会话**记账（K11c）：换绑定后问这个文档自己的事务位
            let in_tx = ports.connection.in_transaction(id.as_str());
            let channel = current_channel(self.channel_switch.borrow().as_ref());
            let channel_options =
                channel_options_for(&bind, Some(&ports), self.channel_switch.borrow().as_ref());
            let session = session_view(&bind, connection_dialect, in_tx)
                .with_channel(channel)
                .with_channel_options(channel_options)
                // 联邦档「<主源> + 内存」：换绑定时同样按当前实例事实重推
                .with_federated_primary(
                    engine::persistence::analysis_sources::primary_alias_cached(),
                )
                .with_executor_candidates(executor_candidates_for(Some(&ports)));
            // 方言跟绑定走（便携层有显式覆盖时优先，见 `open_dialect`）：
            // 供给层必须按新方言重建，否则 `#` / 反引号还按旧库规则上色（P0-a 同款）
            let choice = self.open_dialect(id);
            let supply = choice
                .as_ref()
                .and_then(|choice| rds_sql::SqlDialect::from_name(&choice.slug));
            let weak_view = view.downgrade();
            let entry_weak = self.weak_self.borrow().clone();
            let jump_ports = Rc::clone(&self.result_io);
            let doc = id.clone();
            window.defer(cx, move |_window, cx| {
                let Some(view) = weak_view.upgrade() else {
                    return;
                };
                if let Some(entry) = entry_weak.upgrade() {
                    install_sql_supply(
                        &view,
                        supply.as_ref(),
                        Some(completion_source(Rc::downgrade(&entry), &doc)),
                        Some(jump_sink(Rc::downgrade(&entry), &doc, jump_ports)),
                        cx,
                    );
                }
                view.update(cx, |view, view_cx| {
                    match choice {
                        Some(choice) => {
                            view.set_dialect(choice, view_cx);
                        }
                        None => view.clear_dialect(view_cx),
                    }
                    view.bind_session(session, view_cx);
                });
            });
            return Ran::Delegated;
        }
        // 工具栏通道下拉（`sql.channel`）：改执行器的通道开关，再把快照回写视图。
        //
        // 只改开关不重建执行器：`ExecRuntime` 里有在飞的请求 / 队列 / 并行额，重建会连带丢掉。
        // 回写走 `window.defer`——这条命令由工具栏点击（`&self` 借用期内）同步转进来，
        // 同步 `view.update` 会撞"already being updated"（与 `sql.tx` 同一个坑）。
        // 没有开关（老装配 / 测试）就明确拒绝，不假装切了。
        if command.tag == "sql.channel" {
            let Some(HostCommandArgs::Channel(channel)) = command.args else {
                return Ran::Refused;
            };
            let Some(switch) = self.channel_switch.borrow().clone() else {
                return Ran::Failed(RunError::Submit(
                    "执行通道还没接上（宿主未装配通道开关）".to_string(),
                ));
            };
            let Some(view) = self.views.borrow().get(id).cloned() else {
                return Ran::NoDocument;
            };
            switch.set(channel);
            window.defer(cx, move |_window, cx| {
                view.update(cx, |view, view_cx| view.set_channel(channel, view_cx));
            });
            return Ran::Delegated;
        }
        // 工具栏 schema 格（`session.schema`）：把选中的 schema 记到文档上，再把快照回写视图。
        //
        // 这里**不发现场 `SET search_path`**：会话上下文由执行路径随 `ExecRequest` 交引擎，
        // 在同一连接上、执行用户语句前应用（PG `SET search_path` / MySQL `USE` / DuckDB `USE`，
        // SQLite 无此概念）。现场发一条 `SET` 有两个真问题：只读环境的策略会把它拦掉
        // （选 schema 与读写无关，不该被拦），且解绑时要另造一条恢复语句——引擎那条管道
        // 两件事都办好了（不进历史、不记缓存、解绑按连接信息恢复默认）。
        //
        // 回写进 `window.defer`：这条命令由工具栏点击（`&self` 借用期内）同步转进来，
        // 与 `sql.channel` 同一个坑。
        if command.tag == "session.schema" {
            let Some(HostCommandArgs::Schema(schema)) = command.args else {
                return Ran::Refused;
            };
            let Some(view) = self.views.borrow().get(id).cloned() else {
                return Ran::NoDocument;
            };
            // 没有绑定连接就没有"哪个库的 schema"这回事：明确拒绝，不记一个悬空的 schema
            let Some(ports) = self.diag_ports.borrow().clone() else {
                return Ran::Failed(RunError::Submit(
                    "连接端口还没接上（宿主未装配诊断端口）".to_string(),
                ));
            };
            let bind = self.adapter.borrow().binding(id).cloned();
            let Some(conn) = bind.as_ref().and_then(bound_connection).map(str::to_string) else {
                return Ran::Failed(RunError::Submit(
                    "这份文档还没绑定连接：先选连接，再选 schema".to_string(),
                ));
            };
            // 只在宿主给的候选里选：手搓一个不存在的名字只会让下一次执行报"schema 不存在"。
            // 候选为空（导航还没展开过这条连接）= 无法校验，按用户的意图记下（库自己会裁决）
            if let Some(name) = schema.as_deref() {
                let database = ports
                    .connection
                    .identity(&conn)
                    .and_then(|identity| identity.database);
                let candidates = ports.connection.schemas(&conn, database.as_deref());
                if !candidates.is_empty() && !candidates.iter().any(|candidate| candidate == name) {
                    return Ran::Failed(RunError::Submit(format!(
                        "「{name}」不在这条连接的 schema 清单里，请先在导航里刷新后重试"
                    )));
                }
            }
            if !self.adapter.borrow_mut().set_schema(id, schema.clone()) {
                return Ran::NoDocument;
            }
            window.defer(cx, move |_window, cx| {
                view.update(cx, |view, view_cx| view.set_schema(schema, view_cx));
            });
            return Ran::Delegated;
        }
        // 状态栏行尾段（`doc.set-newline`）：只换"保存时怎么写"，不动内存正文。
        // 元数据改在宿主 store；视图快照用 `window.defer` 回写——这条命令由
        // `EditorView::fire_args`（`&self` 借用期内）同步转进来，同步 update 会撞
        // "cannot update … while it is already being updated"（与 `sql.tx` 同一个坑）。
        if command.tag == "doc.set-newline" {
            let Some(view) = self.views.borrow().get(id).cloned() else {
                return Ran::NoDocument;
            };
            let Some(HostCommandArgs::Newline(newline)) = command.args else {
                return Ran::Refused;
            };
            if !self.adapter.borrow_mut().set_newline(id, newline) {
                return Ran::NoDocument;
            }
            let format = self
                .adapter
                .borrow()
                .store()
                .get(id)
                .map(|doc| doc.format());
            if let Some(format) = format {
                window.defer(cx, move |_window, cx| {
                    view.update(cx, |view, view_cx| view.set_doc_format(format, view_cx));
                });
            }
            return Ran::Delegated;
        }
        // 状态栏编码段（刀 12）：`Reopen with Encoding` —— 按指定编码重读磁盘、整篇换缓冲区。
        //
        // 脏文档先拒绝：重开等于丢弃未保存改动，宿主这一层不替用户做决定（是否先弹确认窗
        // 待裁决，在此之前宁可明确说"先保存或撤销"）。拒绝原因走 `report_failure` 同一路径，
        // 由工作台弹错误通知——`Ran::Failed` 本身只进 trace，用户看不见。
        //
        // 与 `doc.set-newline` 同款：这条命令由 `EditorView::fire_args`（`&self` 借用期内）
        // 同步转进来，回写正文 / 格式必须进 `window.defer`，同步 `view.update` 会撞借用冲突。
        if command.tag == "doc.reopen-encoding" {
            let Some(view) = self.views.borrow().get(id).cloned() else {
                return Ran::NoDocument;
            };
            let Some(HostCommandArgs::Encoding(encoding)) = command.args else {
                return Ran::Refused;
            };
            let dirty = self
                .adapter
                .borrow()
                .store()
                .get(id)
                .map(|doc| doc.is_dirty())
                .unwrap_or(true);
            if dirty {
                let reason = "有未保存改动，先保存或撤销后再按其他编码重新打开".to_string();
                window.defer(cx, move |_window, cx| {
                    view.update(cx, |view, view_cx| view.report_failure(reason, view_cx));
                });
                return Ran::Failed(RunError::Submit(
                    "有未保存改动，未按其他编码重新打开".to_string(),
                ));
            }
            // 读盘 + 改 store 里的格式：这两步不碰视图实体，可以同步做
            let mut writes = HashMap::new();
            let app: &App = cx;
            let outcome = {
                let mut port = TextPort {
                    views: &self.views,
                    cx: app,
                    writes: &mut writes,
                };
                self.adapter
                    .borrow_mut()
                    .reopen_with(id, encoding, &mut port)
            };
            if let Err(error) = outcome {
                let reason = error.to_string();
                window.defer(cx, move |_window, cx| {
                    view.update(cx, |view, view_cx| view.report_failure(reason, view_cx));
                });
                return Ran::Failed(RunError::Submit(error.to_string()));
            }
            let text = writes.remove(id);
            let (format, disk_bytes) = self
                .adapter
                .borrow()
                .store()
                .get(id)
                .map(|doc| (doc.format(), doc.disk_bytes()))
                .unwrap_or((editor_model::doc::FileFormat::default(), None));
            window.defer(cx, move |window, cx| {
                view.update(cx, |view, view_cx| {
                    if let Some(text) = text {
                        view.set_text(text, window, view_cx);
                    }
                    view.set_doc_format(format, view_cx);
                    view.set_doc_disk_bytes(disk_bytes, view_cx);
                    view.set_dirty(false);
                    view_cx.notify();
                });
            });
            return Ran::Delegated;
        }
        // 状态栏编码段（刀 12）：`Save with Encoding` —— 按指定编码写回当前路径。
        //
        // 只动落盘编码与换行（换行沿用文档当前值，只有编码换一档）；正文取自视图此刻的文本
        // （`HostCommand::text` 在按下那一刻取好）。无路径的草稿由适配器拒绝（`NoPath`），
        // 由用户去「另存为」，这里不替它猜文件名。
        if command.tag == "doc.save-encoding" {
            let Some(view) = self.views.borrow().get(id).cloned() else {
                return Ran::NoDocument;
            };
            let Some(HostCommandArgs::Encoding(encoding)) = command.args else {
                return Ran::Refused;
            };
            let newline = self
                .adapter
                .borrow()
                .store()
                .get(id)
                .map(|doc| doc.format().newline)
                .unwrap_or_default();
            let format = editor_model::doc::FileFormat::new(encoding, newline);
            let outcome = self
                .adapter
                .borrow_mut()
                .save_with(id, &command.text, format);
            let path = match outcome {
                Ok(path) => path,
                Err(error) => {
                    let reason = error.to_string();
                    window.defer(cx, move |_window, cx| {
                        view.update(cx, |view, view_cx| view.report_failure(reason, view_cx));
                    });
                    return Ran::Failed(RunError::Submit(error.to_string()));
                }
            };
            let (format, disk_bytes) = self
                .adapter
                .borrow()
                .store()
                .get(id)
                .map(|doc| (doc.format(), doc.disk_bytes()))
                .unwrap_or((format, None));
            tracing::debug!(
                document = id.as_str(),
                path = %path.display(),
                encoding = format.encoding.label(),
                "editor: 已按指定编码保存"
            );
            window.defer(cx, move |_window, cx| {
                view.update(cx, |view, view_cx| {
                    view.set_doc_format(format, view_cx);
                    view.set_doc_disk_bytes(disk_bytes, view_cx);
                    view.set_dirty(false);
                    view_cx.notify();
                });
            });
            return Ran::Delegated;
        }
        // 事务开关（刀 9 `TxAutoCommit`）：不在事务里 → `BEGIN`，在事务里 → `COMMIT`——
        // 同一颗按钮的两种态，不发 `SET autocommit`（口径见 `model::command::TX_AUTO_COMMIT`）。
        // 事务挂在**连接**上：内核 / 进程文档没有事务概念，未绑连接直接拒绝。
        // 端口回报成功才回写开关态：失败不留下"假事务"，状态栏也不会误报 TX 已开启。
        //
        // 连接 id 走绑定向导（`EditorAdapter::binding`），**不读视图实体**：这条命令由
        // `EditorView::fire`（`&self` 借用期内）同步转进来，`view.read` / `view.update`
        // 会撞 "cannot read … while it is already being updated"（刀 6 / 刀 7 同一个坑）；
        // 回写也放进 `window.defer`，等这一拍的命令分发退栈后再改会话快照——下一帧状态栏
        // TX 段与工具栏「事务」格开关态一起更新。
        if command.tag == "sql.tx" {
            let Some(view) = self.views.borrow().get(id).cloned() else {
                return Ran::NoDocument;
            };
            let conn = {
                let adapter = self.adapter.borrow();
                let Some(bind) = adapter.binding(id) else {
                    return Ran::NoDocument;
                };
                match bound_connection(bind) {
                    Some(conn) => conn.to_string(),
                    None => return Ran::Refused,
                }
            };
            let connection = self.adapter.borrow().ports().connection.clone();
            // 会话键 = 文档 id（K11c）：开关态问的是这个 tab 自己的事务，不是整条连接的
            let was_open = connection.in_transaction(id.as_str());
            let outcome = if was_open {
                connection.commit_transaction(id.as_str(), &conn)
            } else {
                connection.begin_transaction(id.as_str(), &conn)
            };
            return match outcome {
                Ok(()) => {
                    let now_open = !was_open;
                    window.defer(cx, move |_window, cx| {
                        view.update(cx, |view, view_cx| {
                            view.set_in_transaction(now_open, view_cx);
                        });
                    });
                    Ran::Delegated
                }
                Err(error) => Ran::Failed(RunError::Submit(error.message().to_string())),
            };
        }
        // 格式化（§19.1 P0 · `edit.format` / Ctrl+Shift+F）：算法全在
        // `editor_services::sql::format::plan`（切分 → 选区吸附 → 逐条改写 → 原位回填），
        // 本处只做接线——这条命令以前落在 `doc_commands` 端口上被当成"文档命令"静默丢弃。
        //
        // 素材随命令带来（`command.text` / `command.selection` / `command.offsets`），
        // **不在 `fire` 借用期内回读视图**（同上一条 `sql.tx` 的借用约束）；
        // 写回放 `window.defer`：`replace_text_keeping_undo` 保留撤销历史，只读文档回 `false`，
        // 那时报"只读"而不是静默丢弃。
        //
        // 方言与「保存时格式化」同一口径（`open_dialect`：便携层 → 连接 → ANSI）；
        // 选项取 `sql_format` 设置组，与设置页预览共用 `options_from_settings`，旋钮永远一致。
        if command.tag == "edit.format" {
            if !self.views.borrow().contains_key(id) {
                return Ran::NoDocument;
            }
            let cursor = command.offsets.first().copied().unwrap_or(0);
            let selection = command
                .selection
                .map(|(start, end)| start.min(end)..start.max(end))
                .unwrap_or(cursor..cursor);
            let dialect = self
                .open_dialect(id)
                .and_then(|choice| rds_sql::SqlDialect::from_name(&choice.slug))
                .unwrap_or(rds_sql::SqlDialect::Ansi);
            let options = editor_services::sql::format::options_from_settings(
                &settings::SettingsService::sql_format(cx),
            );
            let plan =
                editor_services::sql::format::plan(&command.text, selection, dialect, options);
            let changed = plan.changes(&command.text);
            let kept = plan.kept_verbatim;
            let text = plan.text;
            let (start, end) = plan
                .selection
                .map(|range| (range.start, range.end))
                .unwrap_or((plan.cursor, plan.cursor));
            let Some(view) = self.views.borrow().get(id).cloned() else {
                return Ran::NoDocument;
            };
            window.defer(cx, move |window, cx| {
                view.update(cx, |view, view_cx| {
                    if changed && !view.replace_text_keeping_undo(text, window, view_cx) {
                        view.report_failure("这份文档是只读的，不能格式化".to_string(), view_cx);
                        return;
                    }
                    if changed {
                        // 整篇重排后光标 / 选区按语句内偏移映射回去，否则按一下就被扔回文首
                        let body = view.body().clone();
                        body.update(view_cx, |body, body_cx| {
                            body.select_range(start, end, body_cx);
                        });
                    }
                    // 解析不了的语句引擎是**逐字保留**的：一条没排成时正文看起来"按了没反应"，
                    // 必须说清有几条没排（与 `format_on_save` 同一条报账口径）
                    if kept > 0 {
                        view.report_failure(
                            format!("{kept} 条语句解析失败，已逐字保留（其余已排版）"),
                            view_cx,
                        );
                    }
                });
            });
            return Ran::Delegated;
        }
        // 导出结果（§19.1 P0 第二条）：不在这里自己写盘——结果宿主的导出链路
        // （保存对话框 → 取数 → 编码 → 一次写盘）早已在 `editor_result_io` 里，这条只把它接上：
        // 默认 CSV、导出全部行（DBeaver「导出结果集」的默认口径，也是 `ports.rs` 测试里
        // 往队列压的那一组参数）。走 `request` + `flush_actions`——宿主给外部驱动留的正式入口，
        // 不假装"用户点了结果区菜单"。
        if command.tag == "result.export" {
            let Some(host) = self.panels.borrow().get(id).cloned() else {
                return Ran::NoDocument;
            };
            // 命令是从视图的 `fire` 里出来的，此刻 `EditorView` 正被 update——结果宿主的
            // `request` 会反向 update 视图（谓词 / 提示），所以与 `edit.format` 同一条纪律：
            // 推到下一帧再做，不在借用期内反手回去。
            window.defer(cx, move |window, cx| {
                host.update(cx, |host, host_cx| {
                    host.request(
                        result_panel::ports::ResultRequest::Export {
                            format: result_panel::export::ExportFormat::Csv,
                            all: true,
                        },
                        host_cx,
                    );
                    // 动作队列不落 `run_cx` 的钩子（那是回执/执行路径）：这里当场分派一次
                    let _ = host.flush_actions(window, host_cx);
                });
            });
            return Ran::Delegated;
        }
        // 停止执行（刀 D-6）：不取段、不提交，先于 `run.*` 的分叉拦下
        if command.tag == "run.cancel" {
            return self.cancel_run(command.tag, id, cx);
        }
        // 遇错即停（刀 D-8）：开关位，不取段、不提交；先于 `run.*` 分叉拦下
        if command.tag == "run.toggle-stop-on-error" {
            return self.toggle_stop_on_error(command.tag, id, window, cx);
        }
        let Some(kind) = RunCommand::parse(command.tag) else {
            // 非 `run.*`：宿主类文档命令（`doc.save` / `doc.save-as` / `doc.open` / `panel.close`）。
            // 它们的落点在工作台（文件对话框、活动文档指针、未保存三态确认），本网关只转交；
            // 口未装 = 装配没走到 `init_workspace`，按"未接线"记，不假装做完。
            let slot = self.doc_slot.borrow().clone();
            let Some(port) = workbench::editor_seam::doc_commands(&slot) else {
                return Ran::Unrouted;
            };
            port(command.tag, window, cx);
            return Ran::Delegated;
        };
        // 视图是否建过：没建模就没有面板可挂，不提交（与"跑失败"区分开）
        if !self.views.borrow().contains_key(id) {
            return Ran::NoDocument;
        }
        // 分析模式（`Shape::Cells`）：语义换成"跑一格 / 跑全部格"，键位一条不加（§4.6）。
        // 必须在批量分叉**之前**拦：整篇按语句切是 SQL 文档的口径，在单元序列里会切出半格。
        let cells = self
            .adapter
            .borrow()
            .spec(id)
            .map(|spec| spec.is_cells())
            .unwrap_or(false);
        if cells {
            return self.run_cell_command(kind, &command, id, window);
        }
        // 批量执行（M7-F-4 `ExecBatch`）：整篇按词法切语句，**逐条提交**（每条一个结果集），
        // 失败不中断（P4 口径）。取段不是 `target_for` 的职责（它只回答"跑哪一段"），
        // 所以在取段之前分叉。
        if kind == RunCommand::ExecuteBatch {
            let targets = scope::statements(&command.text);
            if targets.is_empty() {
                return Ran::Refused;
            }
            return match self.start_batch(id, targets) {
                Ok(()) => {
                    let notified = self.pump_after_submit(id, window);
                    Ran::Submitted {
                        scope: RunScope::Batch,
                        notified,
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        tag = command.tag,
                        document = id.as_str(),
                        error = %error,
                        "editor: 批量执行第一条被拒"
                    );
                    Ran::Failed(error)
                }
            };
        }
        let Some(mut target) = target_for(kind, &command.text, &command.offsets, command.selection)
        else {
            return Ran::Refused;
        };
        // 执行计划不是"换一段文本再跑"：前缀是方言的函数（见 `editor_run::explain_prefix`）。
        // 方言取不到（未绑连接 / 认不出）或不在本刀覆盖范围内时**明确拒绝**，
        // 不硬拼一条必然报错的 SQL——用户看到原因，比看到一个语法错误更接近真相。
        if kind == RunCommand::Explain {
            let dialect = self.dialect_of(id);
            let Some(planned) = explain_code(dialect.as_deref(), &target.code) else {
                let reason = explain_refusal(dialect.as_deref());
                tracing::info!(
                    tag = command.tag,
                    document = id.as_str(),
                    dialect = dialect.as_deref().unwrap_or("-"),
                    "editor: 执行计划被拒（方言不在覆盖范围）"
                );
                return Ran::Failed(RunError::Submit(reason));
            };
            target.code = planned;
        }
        // 落位口径 A（刀 3b-2b-4）：普通运行默认 Replace 复用当前页，活动页钉住才自动新开；
        // 显式「追加结果页」/ EXPLAIN / 批处理 / 脚本由命令自身固定 NewSet（见
        // `RunCommand::resolve_placement`）。钉住态在提交边界经结果宿主读 store，避免回执后
        // 再跑一套槽位决策造成双轨。
        let active_pinned = self.active_result_pinned(id);
        let placement = kind.resolve_placement(active_pinned);
        let outcome = self
            .adapter
            .borrow_mut()
            .run_with(id, &target.code, placement);
        match outcome {
            Ok(outcome) => {
                self.track_inflight(id, outcome.handle.key());
                let notified = self.pump_after_submit(id, window);
                Ran::Submitted {
                    scope: target.scope,
                    notified,
                }
            }
            Err(error) => {
                tracing::warn!(
                    tag = command.tag,
                    document = id.as_str(),
                    error = %error,
                    "editor: 执行被拒"
                );
                Ran::Failed(error)
            }
        }
    }

    /// 活动结果份是否被钉住（供发起边界决定普通重跑是替换当前页还是新开一页）。
    ///
    /// 直接读网关与回执泵 / 结果宿主共享的同一份 [`EditorResultStore`]，不读 GPUI 实体：
    /// 命令从编辑器视图的 `fire` 回调进入时该视图正处于 update 借用中，经 Host 反读
    /// `EditorView` 会触发重入 panic；store 是纯数据，可在提交边界安全读取。无活动份
    /// （首跑 / 0 页空态）时返回 `false`，落位回退默认 `Replace`，store 会在空槽上自建第一份。
    fn active_result_pinned(&self, id: &DocumentId) -> bool {
        // `Entry.store` 是 Weak（避免与外壳 / 回执泵形成循环持有）；store 已释放时按未钉住处理。
        let Some(store) = self.store.upgrade() else {
            return false;
        };
        let store = store.borrow();
        let Some(index) = store.store().active_index(id) else {
            return false;
        };
        store.store().is_pinned(id, index)
    }

    /// 这份文档绑定的连接方言（未绑连接 / 非 SQL 通道 → `None`）
    ///
    /// 与 `catalog_snapshot` 里的 `driver` 取同一个口（`ConnectionPort::dialect`）：目录补全
    /// 认的方言和这里拼 EXPLAIN 前缀用的必须是同一个，否则会出现"补全按 mysql 解析、
    /// 执行计划按 postgres 拼前缀"这种自相矛盾。
    fn dialect_of(&self, id: &DocumentId) -> Option<String> {
        let conn = self.connection_of(id)?;
        self.diag_ports
            .borrow()
            .as_ref()
            .and_then(|ports| ports.connection.dialect(&conn))
    }

    /// 这份文档绑定的连接 id（未绑连接 / 非 SQL 通道 → `None`）
    ///
    /// 与 [`Self::dialect_of`] / [`Self::catalog_snapshot`] 同一个口：先问绑定拿连接，
    /// 再问端口要方言或目录——静态分析面板与诊断认的必须是同一条连接。
    fn connection_of(&self, id: &DocumentId) -> Option<String> {
        let adapter = self.adapter.borrow();
        let conn = bound_connection(adapter.binding(id)?)?;
        Some(conn.to_string())
    }

    /// 这份文档打开时的方言（A2）：便携层 `DocMeta.dialect` → 绑定连接方言 → 标准 SQL。
    ///
    /// 只由 `materialize`（判明语言是 `sql` 之后）与语言切回 `sql` 时调用。
    /// 认不出的 slug（写坏 / 上游改名）直接退回连接方言，不显示"未知"——方言是解析口径，
    /// 总得有一个；与语言覆盖"认不出就按路径"同一条纪律：坏值看得见地失效，而不是看起来生效。
    fn open_dialect(&self, id: &DocumentId) -> Option<DialectChoice> {
        let portable = self
            .adapter
            .borrow()
            .store()
            .get(id)
            .and_then(|doc| doc.path().cloned())
            .and_then(|path| self.portable_dialect(&path));
        let slug = portable.or_else(|| self.dialect_of(id));
        let dialect = slug
            .as_deref()
            .and_then(rds_sql::SqlDialect::from_name)
            .unwrap_or(rds_sql::SqlDialect::Ansi);
        dialect_choices()
            .into_iter()
            .find(|choice| choice.slug == dialect.name())
    }

    /// 便携层里的方言 slug（读不到 / 未写 → `None`，由调用方退回连接方言）
    fn portable_dialect(&self, path: &Path) -> Option<String> {
        let meta = self.meta.clone()?;
        let target = path.display().to_string();
        meta.snapshot(&target)
            .ok()
            .and_then(|snapshot| snapshot.portable.dialect)
    }

    /// 结果区请求出口（3-4b-2b）：面板请求 → 重查参数 → 提交 → 登记 → 排泵。
    ///
    /// 三种结局分开报：**没有结果区**（非 SQL 文档 / 面板已关）、**拒绝**（没有可重跑的
    /// SQL、条件为空、连接不在）、**不属于本模块**（分段 / 导出 / 行编辑，见
    /// `editor_result_exec` 的边界注释）。
    ///
    /// 面板事实由宿主递进来：出口**不读宿主实体**——宿主正持 `&mut EditorResultHost`
    /// 在 `flush_actions` 里调这里，回手 `read` 就是"实体正在更新又被读"的 panic。
    /// 需要改面板的几项随 `Reply::Submitted` 交回，由宿主落地。
    fn run_result_request(
        &self,
        request: &ResultRequest,
        facts: &PanelFacts,
        id: &DocumentId,
        window: &mut Window,
        _cx: &mut App,
    ) -> Reply {
        if !self.panels.borrow().contains_key(id) {
            return Reply::NoResult;
        }
        let Some(store) = self.store.upgrade() else {
            return Reply::NoResult;
        };
        let (translated, entry_channel) = {
            let guard = store.borrow();
            let entry = active_entry(&guard, id);
            (plan(request, entry, facts), entry.map(|item| item.channel))
        };

        match translated {
            Plan::Unrouted => Reply::Unrouted,
            Plan::Refused(reason) => Reply::Refused(reason),
            Plan::Run(run) => {
                let target = match run.connection.as_deref() {
                    // 结果区重查按**条目记的那条连接**：用户可能已把编辑器切到别的连接，
                    // 跑在原连接上才是他要看的那份数据。
                    Some(connection) => ExecTarget::Connection(ConnRef::new(connection)),
                    None => {
                        let bound = self
                            .adapter
                            .borrow()
                            .binding(id)
                            .and_then(|bind| bind.exec().cloned());
                        match bound {
                            Some(target) => target,
                            None => {
                                return Reply::Refused(
                                    "这份结果没记连接，会话也没绑定执行器".to_string(),
                                );
                            }
                        }
                    }
                };
                let outcome = self.adapter.borrow_mut().run_on_channel(
                    id,
                    target,
                    entry_channel,
                    &run.sql,
                    run.placement,
                    run.fetch,
                );
                match outcome {
                    Ok(_) => {
                        self.pump_after_submit(id, window);
                        let mut writes = Vec::new();
                        if run.show_sql {
                            writes.push(PanelWrite::ExecSql(run.sql.clone()));
                        }
                        if let Some(position) = run.history_pos {
                            writes.push(PanelWrite::HistoryPos(position));
                        }
                        if let Some(notice) = run.notice.clone() {
                            writes.push(PanelWrite::Notice(notice));
                        }
                        Reply::Submitted(writes)
                    }
                    Err(error) => {
                        tracing::warn!(
                            document = id.as_str(),
                            error = %error,
                            "editor: 结果区重查被拒"
                        );
                        Reply::Failed(error.to_string())
                    }
                }
            }
            // 写回提交（3-6-4）：同一段发送路径，差别只在「先登记在途、不落槽」
            Plan::Commit(run, in_flight, statements) => {
                let target = match run.connection.as_deref() {
                    Some(connection) => ExecTarget::Connection(ConnRef::new(connection)),
                    None => {
                        let bound = self
                            .adapter
                            .borrow()
                            .binding(id)
                            .and_then(|bind| bind.exec().cloned());
                        match bound {
                            Some(target) => target,
                            None => {
                                return Reply::Refused(
                                    "这份结果没记连接，会话也没绑定执行器".to_string(),
                                );
                            }
                        }
                    }
                };
                // 在途闸：同一份文档同时只允许一批提交在飞（旧实现 `commit_in_flight` 同口径）。
                // 放在发之前而不是登记之后：`begin_commit` 一登记，自己就会被这道闸拦住。
                if store
                    .borrow()
                    .commit_in_flight()
                    .is_some_and(|flying| &flying.document == id)
                {
                    return Reply::Refused("已有一批变更在提交中，等回执回来再提交".to_string());
                }
                let outcome = self.adapter.borrow_mut().run_commit(
                    id,
                    target,
                    &run.sql,
                    run.placement,
                    statements,
                );
                match outcome {
                    Ok(_) => {
                        // 先登记在途，再排泵：回执可能在下一帧就取到
                        store.borrow_mut().begin_commit(in_flight);
                        self.pump_after_submit(id, window);
                        let mut writes = Vec::new();
                        if let Some(notice) = run.notice.clone() {
                            writes.push(PanelWrite::Notice(notice));
                        }
                        Reply::Submitted(writes)
                    }
                    Err(error) => {
                        tracing::warn!(
                            document = id.as_str(),
                            error = %error,
                            "editor: 写回提交被拒"
                        );
                        Reply::Failed(error.to_string())
                    }
                }
            }
        }
    }

    /// 批量执行的第一条：切好的语句排队，提交第一条
    ///
    /// 提交失败（未连接 / 只读 / 单元文档 / 文档已关）时清空队列——后面的同样发不出去，
    /// 留着只会让下一次点执行莫名接着跑旧队列。
    fn start_batch(&self, id: &DocumentId, targets: Vec<RunTarget>) -> Result<(), RunError> {
        self.batch
            .borrow_mut()
            .insert(id.clone(), targets.into_iter().collect());
        self.advance_batch(id)
    }

    /// 发队列里的下一条（批执行的续跑口）
    ///
    /// 回执泵每收到一条终态信封就调一次（装配点接的 `advance_sink`）：一条跑完再发下一条，
    /// 不并发提交同一会话（事务 / 会话级状态会串话）。队列空了就是这批做完了。
    fn advance_batch(&self, id: &DocumentId) -> Result<(), RunError> {
        let next = {
            let mut queues = self.batch.borrow_mut();
            let Some(queue) = queues.get_mut(id) else {
                return Ok(());
            };
            let next = queue.pop_front();
            if queue.is_empty() {
                queues.remove(id);
            }
            next
        };
        let Some(target) = next else {
            return Ok(());
        };
        match self
            .adapter
            .borrow_mut()
            .run_with(id, &target.code, Placement::NewSet)
        {
            Ok(outcome) => {
                self.track_inflight(id, outcome.handle.key());
                Ok(())
            }
            Err(error) => {
                // 一条发不出去就停下：剩下的同样发不出去（例如连接掉了 / 文档已关）
                self.batch.borrow_mut().remove(id);
                Err(error)
            }
        }
    }

    /// 提交成功后的收尾：宿主登记进泵 + 排下一帧。没面板 / 没泵时返回 `false`（结果照样会到，
    /// 只是这一帧没有泵去取——启动早期的正常形态）。
    ///
    /// 两条宿主路径按文档唯一：SQL 文档登记结果区，非 SQL 可执行文档登记输出区。
    /// Cells 形态的命令出口（`notebook-exec-wiring.md` §4.6 的路由表）
    ///
    /// 键位零新增：`run.execute*` 在分析模式里就是"跑光标所在那格"；`run.execute-all` 交给
    /// 排程器（`NotebookRunner`）逐格交出去，本函数**不自己循环**——自己循环等于把"单飞"和
    /// "某格失败是否中断后面"两件事各造一套口径（刀 D-4 已接上）。SQL 专用命令（执行计划 /
    /// 脚本 / 批量）明确拒绝：静默换成别的意思比报错更坏。
    fn run_cell_command(
        &self,
        kind: RunCommand,
        command: &HostCommand,
        id: &DocumentId,
        window: &mut Window,
    ) -> Ran {
        match kind {
            RunCommand::Explain | RunCommand::Script | RunCommand::ExecuteBatch => {
                tracing::info!(
                    tag = command.tag,
                    document = id.as_str(),
                    "editor: 分析模式里拒绝 SQL 专用命令"
                );
                return Ran::Failed(RunError::Submit(
                    "该命令只对 SQL 文档有效（分析模式按格执行）".to_string(),
                ));
            }
            RunCommand::ExecuteAll => return self.run_cells_all(command, id, window),
            RunCommand::Execute
            | RunCommand::ExecuteCurrent
            | RunCommand::ExecuteSelection
            | RunCommand::ExecuteNewSet => {}
        }
        // 选区命令在格语义里落到"选区起点那一格"：格是执行单位，半格跑不了
        let cursor = match kind {
            RunCommand::ExecuteSelection => command
                .selection
                .map(|(start, end)| start.min(end))
                .unwrap_or_else(|| command.offsets.first().copied().unwrap_or(0)),
            _ => command.offsets.first().copied().unwrap_or(0),
        };
        let Some((index, _)) = cell_at(&command.text, cursor) else {
            return Ran::Refused;
        };
        match self.adapter.borrow_mut().run_cell(id, &command.text, index) {
            Ok(outcome) => {
                // 提交那一刻就把"跑的是哪段正文"记进格账：请求过通道要时间，这段时间的编辑
                // 不该算进这一跑（详见 `editor_cell_outputs::CellOutputs::intend`）
                self.track_inflight(id, outcome.handle.key());
                self.intend_cell_fingerprint(id, index, &command.text, outcome.handle.key());
                let notified = self.pump_after_submit(id, window);
                Ran::Submitted {
                    scope: scope::RunScope::Cell,
                    notified,
                }
            }
            Err(error) => {
                tracing::warn!(
                    tag = command.tag,
                    document = id.as_str(),
                    index,
                    error = %error,
                    "editor: 本格执行被拒"
                );
                Ran::Failed(error)
            }
        }
    }

    /// 「全部运行」：按 `# %%` 切格 → 只留跑得了的 → 建排程器 → 提交第一格（刀 D-4）
    ///
    /// 后面每一格由回执泵的终态驱动（`advance_sink` → [`Self::advance_batch_queue`] →
    /// [`Self::resume_notebook`]），本函数不在这里循环。整份没有可跑的格（说明格 / 空格 /
    /// 语言认不出）算"没东西可跑"，不是失败：如实拒绝，不提交任何东西。
    fn run_cells_all(&self, command: &HostCommand, id: &DocumentId, window: &mut Window) -> Ran {
        let Some(spec) = self.adapter.borrow().spec(id) else {
            return Ran::NoDocument;
        };
        // 快照：这一批跑的是按下那一刻的正文。运行中继续编辑只让已出的卡标陈旧，不改这一批
        let text = command.text.clone();
        let cells = executable_cells(&text, spec.lang());
        if cells.is_empty() {
            tracing::info!(
                tag = command.tag,
                document = id.as_str(),
                lang = spec.lang().as_str(),
                "editor: 全部运行没有可执行的格"
            );
            return Ran::Refused;
        }
        let runner = NotebookRunner::new(
            // 「遇错即停」（刀 D-8）：开关打开才切 `StopOnError`，默认仍是"一格失败照跑
            // 下一格"——先给出口，不悄悄改默认（改默认是产品裁决，不是接线）。
            BatchPolicy::from_stop_on_failure(self.stop_on_error(id)),
            cells
                .iter()
                .map(|(index, lang)| RunCell::new(cell_run_id(*index), *lang))
                .collect(),
        );
        self.notebook.borrow_mut().insert(
            id.clone(),
            NotebookRun {
                runner,
                text: text.clone(),
                current: None,
            },
        );
        // 进度账：`total` = 这一批排的格数（不是全篇格数，说明格不排）
        if let Some(ledger) = self.ledger() {
            ledger.borrow_mut().begin_run(id, cells.len());
        }
        match self.advance_notebook(id) {
            Ok(()) => {
                let notified = self.pump_after_submit(id, window);
                Ran::Submitted {
                    scope: scope::RunScope::Cells,
                    notified,
                }
            }
            Err(error) => {
                // 第一格就发不出去：清掉排程，别让下一次点执行莫名接着跑旧批次
                self.notebook.borrow_mut().remove(id);
                if let Some(ledger) = self.ledger() {
                    ledger.borrow_mut().finish_run(id, false);
                }
                tracing::warn!(
                    tag = command.tag,
                    document = id.as_str(),
                    error = %error,
                    "editor: 全部运行的第一格被拒"
                );
                Ran::Failed(error)
            }
        }
    }

    /// 交下一格（逐格排程的唯一出口）
    ///
    /// "没有下一格"（没排程 / 已跑完 / 已停）不是错误，返回 `Ok(())`。提交被拒时清掉排程：
    /// 后面的格同样发不出去（连接掉了 / 文档已关 / 内核没起来），留着只会让下一次执行接着跑。
    fn advance_notebook(&self, id: &DocumentId) -> Result<(), RunError> {
        // 取下一格并把"在等谁"记下（借用只在这个块里：下面要调适配器）
        let next = {
            let mut map = self.notebook.borrow_mut();
            let Some(run) = map.get_mut(id) else {
                return Ok(());
            };
            // `next()` 取到即登记"在跑"（runner 侧单飞），所以这里必须一次只取一格
            let index = run.runner.next().and_then(|cell| cell_run_index(cell.id()));
            match index {
                Some(index) => {
                    run.current = Some(index);
                    Some((index, run.text.clone()))
                }
                None => None,
            }
        };
        let Some((index, text)) = next else {
            // 跑完或已停：排程到此为止（停的原因在 `runner.stop()`，本刀只记日志不出汇总条）
            self.notebook.borrow_mut().remove(id);
            // 排程走到尽头 = 这一批没剩悬而未决的事，进度条摘掉
            if let Some(ledger) = self.ledger() {
                ledger.borrow_mut().finish_run(id, false);
            }
            return Ok(());
        };
        match self.adapter.borrow_mut().run_cell(id, &text, index) {
            Ok(outcome) => {
                // 与单格同一条纪律：提交那一刻就把"跑的是哪段正文"记进格账
                self.track_inflight(id, outcome.handle.key());
                self.intend_cell_fingerprint(id, index, &text, outcome.handle.key());
                Ok(())
            }
            Err(error) => {
                self.notebook.borrow_mut().remove(id);
                // 中途发不出去 = 这一批提前收尾：留"已停止"，别让状态栏停在半路
                if let Some(ledger) = self.ledger() {
                    ledger.borrow_mut().finish_run(id, true);
                }
                Err(error)
            }
        }
    }

    /// 逐格排程的续跑口：这一格终态到了，问排程器还跑不跑
    ///
    /// 返回 `true` = 这条终态由逐格排程消费（不再落到 SQL 批队列）。
    ///
    /// 认领判据是**句柄里的格号**（`cell-3-17` → 3）与 `current` 相等：同一份文档里用户可能
    /// 一边跑"全部"一边按单格执行，两条终态都会到，只有格号对上的那条才推进排程。
    fn resume_notebook(
        &self,
        id: &DocumentId,
        handle: &str,
        kind: ResultKind,
        reason: &str,
    ) -> bool {
        let current = {
            let map = self.notebook.borrow();
            match map.get(id).and_then(|run| run.current) {
                Some(current) => current,
                None => return false,
            }
        };
        // 不是我等的那一格：这条终态不属于本排程，交回下面的批队列
        if CellOutputs::index_of(handle) != Some(current) {
            return false;
        }
        let action = {
            let mut map = self.notebook.borrow_mut();
            let Some(run) = map.get_mut(id) else {
                return true;
            };
            run.current = None;
            run.runner.finished(kind, reason)
        };
        // 这一格跑完了才算"跑过"：失败也是跑过（用户要知道的是"排到哪了"）
        if let Some(ledger) = self.ledger() {
            ledger.borrow_mut().settle_run(id);
        }
        match action {
            BatchAction::RunNext => {
                if let Err(error) = self.advance_notebook(id) {
                    tracing::warn!(
                        document = id.as_str(),
                        error = %error,
                        "editor: 全部运行中止（下一格发不出去）"
                    );
                }
            }
            BatchAction::Stop => {
                // 说一句话给日志：本刀没有"6/7 已跑"的汇总条（那不是执行口径，是界面文案，
                // 另起一刀）；失败那格自己的卡片带着原文，用户不至于看不见
                let stop = {
                    let mut map = self.notebook.borrow_mut();
                    let stop = map
                        .get(id)
                        .and_then(|run| run.runner.stop().map(|stop| stop.label()));
                    map.remove(id);
                    stop
                };
                // 状态栏只报"已跑 3/6 · 已停止"：完整那句在日志里（这句话带着失败原因，
                // 塞进状态栏会挤掉真正要看的东西；失败那格自己的卡上有原文）
                if let Some(ledger) = self.ledger() {
                    ledger.borrow_mut().finish_run(id, true);
                }
                tracing::info!(
                    document = id.as_str(),
                    stop = stop.as_deref().unwrap_or("-"),
                    "editor: 全部运行收尾"
                );
            }
        }
        true
    }

    /// 格账句柄（同一本账：`attach_pump` 存的那份）
    ///
    /// 不能在泵的调用栈里 `pump.borrow()`——续跑正是在 `ExecPump::pump` 里发生的，
    /// 那一刻泵已被可变借用（刀 D-4 踩过 `RefCell already mutably borrowed`）。
    fn ledger(&self) -> Option<Rc<RefCell<CellOutputs>>> {
        self.cells.borrow().clone()
    }

    /// 把"这次跑的是哪段正文"记进格账（指纹在 `Started` 到账时挂到卡上）
    ///
    /// 取第 `index` 格的正文指纹：切格判据只有 `cell_scan` 一份，本层不重扫、不改文本。
    /// 泵没装（老装配 / 测试里的无泵档）就什么也不做——没有账可记。
    fn intend_cell_fingerprint(&self, id: &DocumentId, index: usize, text: &str, handle: &str) {
        let Some(fingerprint) = crate::editor_cell_outputs::fingerprints(text)
            .get(index)
            .copied()
        else {
            return;
        };
        // 直接拿格账的句柄：逐格续跑时本函数在 `ExecPump::pump` 的栈里被调，泵正被可变借用
        if let Some(cells) = self.ledger() {
            cells.borrow_mut().intend(id, handle, fingerprint);
        }
    }

    fn pump_after_submit(&self, id: &DocumentId, window: &mut Window) -> bool {
        // SQL 与非 SQL 文档统一登记到同一个 `EditorResultHost`（Host 内部按文档模式分流）。
        let host = self.panels.borrow().get(id).cloned();
        let pump = self.pump.borrow().clone();
        let (Some(host), Some(pump)) = (host, pump) else {
            return false;
        };
        pump.borrow_mut().register(id.clone(), host.downgrade());
        ExecPump::schedule(pump, window);
        true
    }
}

#[cfg(test)]
mod outcome_notice_tests {
    use super::{Ran, RunError, RunScope, outcome_notice};

    /// 四档"静默结局"必须各有各的说法：不能都塌成一句，也不能默默无闻
    #[test]
    fn every_silent_outcome_gets_its_own_sentence() {
        assert_eq!(
            outcome_notice("run.execute-selection", &Ran::Refused).as_deref(),
            Some("没有选中内容，本次没有提交执行")
        );
        assert_eq!(
            outcome_notice("run.execute", &Ran::Refused).as_deref(),
            Some("这里没有可执行的内容（空文档 / 只有注释 / 光标处没有语句）")
        );
        assert!(
            outcome_notice("run.execute-all", &Ran::Refused)
                .is_some_and(|reason| reason.contains("没有可执行的格"))
        );
        assert!(
            outcome_notice("run.execute", &Ran::NoDocument)
                .is_some_and(|reason| reason.contains("还没建好面板"))
        );
        assert!(
            outcome_notice("doc.save", &Ran::Unrouted)
                .is_some_and(|reason| reason.contains("还没接上"))
        );
        assert!(
            outcome_notice(
                "run.execute",
                &Ran::Submitted {
                    scope: RunScope::Statement,
                    notified: false,
                }
            )
            .is_some_and(|reason| reason.contains("结果不会显示"))
        );
        assert_eq!(
            outcome_notice(
                "run.execute",
                &Ran::Submitted {
                    scope: RunScope::Statement,
                    notified: true,
                }
            ),
            None,
            "正常提交不该弹任何提示"
        );
        assert_eq!(
            outcome_notice("run.execute", &Ran::Delegated),
            None,
            "转交出去的命令由工作台自己报"
        );
        let failed = outcome_notice("run.execute", &Ran::Failed(RunError::ReadOnly));
        assert_eq!(
            failed.as_deref(),
            Some(RunError::ReadOnly.to_string().as_str()),
            "适配器拒因原样上屏，不再另拼一句"
        );
    }
}

#[cfg(test)]
mod session_scope_tests {
    use super::{comparable_path, comparable_path_prefix};

    /// 同一文件在库里可能出现 `d:/...` 与 `//?/d:/...` 两种写法，必须判成同一路径。
    #[test]
    fn extended_prefix_and_case_do_not_split_the_same_file() {
        assert_eq!(
            comparable_path(std::path::Path::new("//?/D:/data/A1/A1/scratchpad/1.sql")),
            "d:/data/a1/a1/scratchpad/1.sql"
        );
        assert_eq!(
            comparable_path(std::path::Path::new(r"D:\data\A1\A1\scratchpad\1.sql")),
            "d:/data/a1/a1/scratchpad/1.sql"
        );
    }

    /// 归属判定：别的项目不匹配，同项目前缀相近的兄弟目录（`A1x`）也不许被吞。
    #[test]
    fn project_prefix_matches_only_its_own_tree() {
        let root = comparable_path_prefix(std::path::Path::new(r"D:\data\A1\A1"));
        assert!(
            comparable_path(std::path::Path::new(r"D:\data\A1\A1\scratchpad\a.sql"))
                .starts_with(&root)
        );
        assert!(
            !comparable_path(std::path::Path::new(r"D:\data\A2\A2\scratchpad\a.sql"))
                .starts_with(&root)
        );
        assert!(!comparable_path(std::path::Path::new(r"D:\data\A1\A1x\a.sql")).starts_with(&root));
    }
}

#[cfg(test)]
mod save_problem_tests {
    use super::{SaveError, save_problem};
    use editor_model::contract::ContractError;
    use editor_model::ids::DocumentId;
    use editor_model::store::StoreError;

    /// 只有真把字节写失败才算"值得重试"：适配器的 `Write` 是唯一这一档。
    ///
    /// 区分性：若把别的变体也算进来，用户会看到"重试"按钮，而重试注定给出同一结果。
    #[test]
    fn only_write_errors_are_retryable() {
        let write = save_problem(SaveError::Write(ContractError::new("磁盘已满")));
        assert!(write.is_write_failure(), "写盘失败必须进二次确认");
        assert!(
            write.to_string().starts_with("保存失败："),
            "接缝句自带前缀，宿主不再拼接：{}",
            write
        );
        assert!(write.reason().contains("磁盘已满"), "原因原文必须保留");

        for error in [
            SaveError::ReadOnly,
            SaveError::NoPath,
            SaveError::Unknown(DocumentId::new("doc-7")),
        ] {
            let problem = save_problem(error);
            assert!(
                !problem.is_write_failure(),
                "非写盘失败不该弹重试框：{problem}"
            );
            assert!(
                !problem.to_string().starts_with("保存失败：保存失败："),
                "双前缀缺陷不得回归：{problem}"
            );
        }
    }

    /// 登记失败（`Store`）也不该走"重试"：字节已经落盘，再写一遍只会覆盖同一内容。
    #[test]
    fn store_errors_are_not_retryable() {
        let problem = save_problem(SaveError::Store(StoreError::UnknownDocument(
            DocumentId::new("doc-8"),
        )));
        assert!(!problem.is_write_failure());
        assert!(
            problem.reason().starts_with("保存后登记失败："),
            "登记失败有自己的口吻，不能被当成写盘失败：{}",
            problem
        );
    }
}

/// 编辑器可用的模板（宿主是唯一读库的地方：模板存在全局库的 `sql_template_store`）
///
/// 读不到库（headless / 初始化失败）就给空表：工具栏那一格置灰，不拦任何编辑——
/// 模板是附加工具，缺它不该让编辑器起不来。
fn template_rows() -> Vec<editor_ui::chrome::TemplateRow> {
    let Some(manager) = engine::migration::get_global_db_manager() else {
        return Vec::new();
    };
    let Ok(store) = manager.get_sql_template_store() else {
        tracing::debug!("editor: 模板库不可用，工具栏模板格置灰");
        return Vec::new();
    };
    match store.get_all() {
        Ok(rows) => rows
            .into_iter()
            .map(|row| editor_ui::chrome::TemplateRow::new(row.name, row.content, row.category))
            .collect(),
        Err(error) => {
            tracing::warn!(%error, "editor: 模板列表读取失败");
            Vec::new()
        }
    }
}

/// 方言表折成 UI 能收的形状：18 官方在前（可点）+ 12 社区在后（置灰）。
///
/// 顺序由 `SqlDialect::ALL` / `community()` 钉死，UI 不再分类也不再排序：
/// 选择器只回答"点哪一项"，方言身份的权威只有 `rds_sql::SqlDialect` 一份。
fn dialect_choices() -> Vec<DialectChoice> {
    let mut choices: Vec<DialectChoice> = rds_sql::SqlDialect::all()
        .iter()
        .map(|dialect| DialectChoice {
            slug: dialect.name().to_string(),
            label: dialect.label().to_string(),
            selectable: true,
        })
        .collect();
    choices.extend(
        rds_sql::SqlDialect::community()
            .iter()
            .map(|(slug, label)| DialectChoice {
                slug: slug.to_string(),
                label: label.to_string(),
                selectable: false,
            }),
    );
    choices
}

/// 设置层的折叠四项 → 正文要的 [`editor_ui::body::FoldOptions`]（建面板与重灌共用一份口径）
///
/// 两个翻译点值得写下来：
///   - `indent_folding`：设置是"要不要按缩进折"，档案是"这门语言**能**不能按缩进折"。所以
///     设置开 → `None`（听档案，不硬给 Markdown 之外的纯文本开缩进折叠）；设置关 →
///     `Some(false)`（明确关掉，连 SQL / Python 也一起关）。
///   - 自定义关键字：两串按序号配对（`parse_pairs`），空项丢弃；纯文本档案 + 非空词对
///     也算"可折"，所以 `install_highlighter` 判空用的是 `FoldSpec::foldable`。
fn fold_options_from_settings(cx: &App) -> editor_ui::body::FoldOptions {
    let opens = settings::SettingsService::fold_open_keywords(cx);
    let closes = settings::SettingsService::fold_close_keywords(cx);
    let indent = settings::SettingsService::indent_folding(cx);
    editor_ui::body::FoldOptions {
        show: settings::SettingsService::show_folds(cx),
        controls: editor_ui::body::fold_controls_from_setting(
            settings::SettingsService::show_folding_controls(cx),
        ),
        overrides: editor_model::fold::FoldOverrides {
            indent: (!indent).then_some(false),
            blocks: editor_model::fold::parse_pairs(&opens, &closes),
        },
    }
}

#[cfg(test)]
mod channel_option_tests {
    use super::channel_options_for;
    use editor_model::channel::ExecChannel;
    use editor_model::session::SessionBind;

    #[test]
    fn unbound_sql_document_still_gets_a_switchable_source_channel() {
        let options = channel_options_for(&SessionBind::readonly(), None, None);

        assert_eq!(
            options.len(),
            3,
            "三档都要下发，由 UI 决定置灰而不是整块消失"
        );
        let source = options
            .iter()
            .find(|option| option.channel == ExecChannel::Source)
            .expect("源库档存在");
        assert!(source.available, "源库档永远可切，建连错误留到执行时回报");
        assert!(source.reason.is_none());

        let accelerated = options
            .iter()
            .find(|option| option.channel == ExecChannel::Accelerated)
            .expect("加速档存在");
        assert!(!accelerated.available);
        assert!(
            accelerated
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("绑定")),
            "无绑定时应给出加速不可用原因"
        );
    }
}

#[cfg(test)]
mod executing_gate_tests {
    use super::Entry;
    use editor_model::ids::DocumentId;
    use std::collections::HashMap;

    fn empty<T>() -> HashMap<DocumentId, T> {
        HashMap::new()
    }

    #[test]
    fn no_execution_when_all_three_tables_empty() {
        let id = DocumentId::new("d1");
        let inflight = empty::<()>();
        let batch = empty::<()>();
        let notebook = empty::<()>();
        assert!(!Entry::executing_in_tables(
            &inflight, &batch, &notebook, &id
        ));
    }

    #[test]
    fn any_of_the_three_tables_marks_the_document_executing() {
        let id = DocumentId::new("d1");
        let other = DocumentId::new("d2");
        let empty_b = empty::<()>();
        let empty_n = empty::<()>();

        // 仅在飞句柄表命中
        let mut inflight = HashMap::new();
        inflight.insert(id.clone(), "h1".to_string());
        assert!(Entry::executing_in_tables(
            &inflight, &empty_b, &empty_n, &id
        ));

        // 仅批量队列命中
        let mut batch = HashMap::new();
        batch.insert(id.clone(), ());
        assert!(Entry::executing_in_tables(&empty_b, &batch, &empty_n, &id));

        // 仅逐格排程命中
        let mut notebook = HashMap::new();
        notebook.insert(id.clone(), ());
        assert!(Entry::executing_in_tables(
            &empty_b, &empty_b, &notebook, &id
        ));

        // 别的文档在跑，不能算到这份头上（避免关 A 文档时被 B 的执行挡住）
        let mut other_inflight = HashMap::new();
        other_inflight.insert(other, "h2".to_string());
        assert!(!Entry::executing_in_tables(
            &other_inflight,
            &empty_b,
            &empty_n,
            &id
        ));
    }
}
