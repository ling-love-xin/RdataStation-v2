// 责任: SQL 模式的结果区宿主组合（M6a-3-4b-1）——把 `EditorView` 与 `ResultPanel` 上下分栏挂在一起，
//       把 `EditorResultStore` 里的条目投影成 `ResultSyncInput`，并把面板动作从队列 drain 后分派。
//
// 边界（矩阵 §0 对齐口径 + §3-8 组合成本）：
//   - 只服务**单篇 SQL 脚本**这一档（矩阵 §0「完整档」）：用户口径是「只有 SQL 模式对齐 DBeaver，
//     且必须一次到位」。通用文本 / 笔记本单元格走 3-4a 卡片，不进本视图，本视图也不为其降档；
//   - 组合而非内嵌：`result_panel` 依赖 `workbench_shell`，`editor_ui` 只准 `editor_model` + `gpui-kit`
//     （门禁 ②），结果区只能由宿主（`rds-app`）组装——矩阵 §3-8 的结论，不是省事；
//   - 12 项面板偏好只在构造时从全局 `Settings` 同步一次（对齐旧宿主 `construct.rs:186-249` 清单）；
//     设置页之后的变更走事件路径再调 setter，`render` 里不读全局设置；
//   - `render` 只做两件事：drain 面板动作队列（部分动作要 `&mut Window`）、组装分栏元素；
//     状态投影 `sync` 由事件路径调 `refresh`，不在 `render` 里写状态——在面板回调里直接 update
//     会重入正在渲染的实体（`result_panel/examples/preview.rs:47-50` 的实测结论）。

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use editor_model::channel::ExecChannel;
use editor_model::ids::DocumentId;
use editor_model::result::{Envelope, Outcome, ResultKind};
use editor_ui::panel::{EditorView, EditorViewEvent};
use gpui_kit::base::StyledExt as _;
use gpui_kit::base::dock::{Panel as BasePanel, PanelEvent as BasePanelEvent};
use gpui_kit::component::dock::{Panel as ComponentPanel, PanelControl};
use gpui_kit::component::resizable::{
    resizable_panel, v_resizable, ResizablePanelEvent, ResizableState,
};
use gpui_kit::component::table::TableState;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use result_panel::changes::CellChange;
use result_panel::error_card::ErrorCard;
use result_panel::grid::{
    new_table_state, ResultGridDelegate, ResultStatus, ResultToolbar, SelectionStatPrefs,
};
use result_panel::panel::{ExportCtx, GridPayload, ResultPanel, ResultSyncInput};
use result_panel::ports::{ResultActionQueue, ResultRequest, RightTab, StatusCommand};
use result_panel::store::{CountState, Pushdown, ResultStore, SetId};
use result_panel::ui::{RESULT_MAX_HEIGHT, RESULT_MIN_HEIGHT, RESULT_PANE_HEIGHT};

use crate::editor_cell_outputs::CellOutputs;
use crate::editor_cells_output_panel::CellsOutputPanel;
use crate::editor_output_log_panel::{is_unread_error, OutputLogPanel};
use crate::editor_result::entry_of;
use crate::editor_result_edit::{probe_key_columns, result_editable, EditInputs};
use crate::editor_result_exec::{
    build_commit, CommitDraft, ExecSink, PanelFacts, PanelWrite, Reply,
};
use crate::editor_result_page::ResultPagePanel;
use crate::editor_result_store::EditorResultStore;
use crate::editor_workspace::{AuxKind, FailureRoute, SlotId, WorkspaceDock, WorkspaceSlots};

/// 结果区高度出厂值（单位 rem，沿用旧宿主 `result_height` 口径：rem × `font_size`）。
///
/// **已经不是唯一来源了**：构造时先用全局设置 `result_panel.height_rem`（`SettingsService::
/// result_panel_height_rem`，缺失才用本常量），拖分栏松开时写回同一槽。
///
/// 与旧宿主仍有的差异：旧宿主把高度存在 `EditorHostPanel` 字段并**随会话落盘**
/// （每个文档各一份）；本仓落的是**全局一份**（与右栏宽度同口径）。按文档分别记忆
/// 仍属「会话持久化缺口 3」（矩阵 §3-3），这一刀没有顺带做。
const DEFAULT_RESULT_HEIGHT_REM: f32 = RESULT_PANE_HEIGHT;

/// 把结果来源 SQL 预填到新的 SQL 编辑器 Tab；不自动执行。
pub(crate) type OpenResultSqlPort =
    Rc<dyn Fn(&str, Option<&str>, &mut Window, &mut App) -> Result<(), String>>;

/// 无结果时的空态文案（沿用旧宿主措辞）。
const EMPTY_HINT: &str = "尚未执行——按 Ctrl+Enter 执行当前语句";

/// 标签条缺省标题：旧宿主同款 `结果 N`（1 基）。
pub(crate) fn tab_label(title: Option<&str>, index: usize) -> String {
    match title {
        Some(text) if !text.is_empty() => text.to_string(),
        _ => format!("结果 {}", index + 1),
    }
}

/// 把存储里**当前活动文档**的结果条目投影成面板的一次同步输入。
///
/// 纯函数（只读 `ResultStore`），不碰 `Window`/`Context`：便于单测逐字段断言，
/// 也让事件路径可以在任意时刻重算而不担心副作用。
///
/// 取舍：事实档（`fact`）统一给 `None`——信封里没有 arrow 帧，列式统计要等执行通道
/// 把 `QueryData` 迁进 `Envelope` 之后才接（3-5 的活，这里不伪造空帧）。
pub fn sync_input(
    document: &DocumentId,
    store: &ResultStore,
    inputs: &EditInputs,
) -> ResultSyncInput {
    let active = store.active_index(document).unwrap_or(0);
    let entry = store.active(document);
    // 【CountRows】这份结果的实际总行数（用户点过「统计行数」才有）：工具栏据此把
    // 「行数 500」写成「行数 500 / 共 12,345」，失败原因进状态提示——两处都只读槽位事实，
    // 不在投影层另存一份（否则「数没数过」会出现两个真相）。
    let count = store.count_state(document, active);
    let actual_rows = match count {
        Some(CountState::Known(rows)) => Some(usize::try_from(*rows).unwrap_or(usize::MAX)),
        _ => None,
    };
    let count_notice = match count {
        Some(CountState::Failed(text)) => Some(format!("统计行数失败：{text}")),
        _ => None,
    };
    // 编辑域（M6a-3-6-2）：判据由宿主给（通道 / 项目锁 / 文档只读 / 行定位），
    // 变更集 / 撤销栈读面板 `ResultStore` 的 per-slot 槽——两者都是现成快照，不做 I/O。
    let changes = store.change_set(document, active);
    let history = store.history(document, active);
    // 通道取**结果自身**跑的那一档，不取宿主构造时的默认：同一份文档可能既跑过源库
    // 也跑过加速副本，判据要跟着当前这份结果走（旧实现读 `entry` 的通道维度同口径）。
    let inputs = match entry {
        Some(item) => EditInputs {
            channel: item.channel,
            ..*inputs
        },
        None => *inputs,
    };
    let inputs = &inputs;
    let editable = entry
        .map(|item| result_editable(inputs, item.row_key().as_ref(), item.columns.len()))
        .unwrap_or(false);
    let dirty: Vec<(usize, usize)> = changes
        .map(|set| {
            set.pending()
                .into_iter()
                .map(|change| (change.row, change.column))
                .collect()
        })
        .unwrap_or_default();
    // 【所有权 C4】编辑 overlay：所有状态（待提交 / 已提交 / 冲突）的「改后值」，
    // 交给网格按 "overlay 优先、否则基座" 显示——基座不动，提交成功后也不会弹回旧值。
    let edits = changes.map(|set| set.overlay()).unwrap_or_default();
    let conflict: Vec<(usize, usize)> = changes.map(|set| set.conflicts()).unwrap_or_default();
    // 【K9b】写回成功、但重读失败：这些格「可能已过期」，用第三种底色标出来
    let stale: Vec<(usize, usize)> = changes.map(|set| set.stales()).unwrap_or_default();
    let pending_changes = changes.map(|set| set.pending_count()).unwrap_or(0);
    // 【#28-B3】组合撤销 / 重做栈状态：格级 `EditHistory` 与行级 `RowHistory` 任一非空即
    // 「可撤销 / 可重做」；分派时格级优先、空走行级（旧宿主 `results/grid.rs:286-301` 同口径）。
    let can_undo = history.map(|stack| stack.can_undo()).unwrap_or(false)
        || store
            .row_history(document, active)
            .is_some_and(|stack| stack.can_undo());
    let can_redo = history.map(|stack| stack.can_redo()).unwrap_or(false)
        || store
            .row_history(document, active)
            .is_some_and(|stack| stack.can_redo());

    let has_grid = entry.map(|item| item.has_grid()).unwrap_or(false);
    let row_count = entry.map(|item| item.row_count()).unwrap_or(0);
    let sql = entry.map(|item| item.sql.clone());
    let origin_sql = entry.and_then(|item| item.origin_sql.clone());

    let grid = entry.filter(|item| item.has_grid()).map(|item| GridPayload {
        columns: item.columns.clone(),
        source: item.source().clone(),
        // 单元格的「真 NULL」随网格走（main 侧 C8c 加的第 5 项）：网格画 NULL、导出/写回
        // 判 NULL 都读这一份位图，不再按文本猜
        nulls: item.nulls.clone(),
        column_types: item.column_types.clone(),
        table: None,
        annotations: if item.column_annotations.len() == item.columns.len() {
            item.column_annotations.clone()
        } else {
            vec![None; item.columns.len()]
        },
        server_sort: item.pushdown.as_ref().and_then(|pushdown| match pushdown {
            Pushdown::SortedDown { column, descending } => {
                Some((column.clone(), *descending))
            }
            Pushdown::Filtered { .. } => None,
        }),
        fact: None,
        local: None,
    });

    let toolbar = entry.map(|item| ResultToolbar {
        rows: Some(row_count),
        actual_rows,
        affected_rows: item.affected_rows,
        failed: item.failed(),
        elapsed_ms: Some(item.elapsed_ms),
        connection: item.connection.clone(),
        lineage: item.lineage.clone(),
        filtered: None,
        fact_tier: None,
        fact_bytes: 0,
        sql: Some(item.sql.clone()),
    });

    let status = entry.map(|item| ResultStatus {
        total_rows: row_count,
        selected_row: None,
        selected_cell: None,
        truncated_hint: fetch_note(item),
        // 【D1a-2c2】落表失败（磁盘满 / 扩展缺失）时数据仍在内存，界面要说一声，
        // 否则用户不知道"大结果没落盘"只在日志里
        spill_hint: item.spill_degraded.clone(),
        has_more: item.has_more,
        selected_rows: 0,
        selected_columns: 0,
        selected_cells: 0,
    });

    let error_card = entry.and_then(|item| {
        item.failed().then(|| ErrorCard {
            message: item.error.clone().unwrap_or_default(),
            location: None,
        })
    });

    let export_ctx = entry.filter(|item| item.has_grid()).map(|item| ExportCtx {
        connection: item.connection.clone(),
        entry_sql: Some((item.sql.clone(), 0)),
        rows_text: format!("已抓取 {row_count} 行"),
        has_more: item.has_more,
        key: None,
    });

    ResultSyncInput {
        active,
        notice: count_notice,
        toolbar,
        status,
        grid,
        empty: EMPTY_HINT.to_string(),
        error_card,
        // 脚本卡（DDL 预览 / 生成 SQL）属 3-4a 卡片档，SQL 结果区不摆。
        script_card: None,
        sql,
        origin_sql,
        can_copy: has_grid,
        is_analysis: entry.map(|item| item.analysis).unwrap_or(false),
        // 【#39-b】`#` 表头来源徽标的权威取值：执行通道二值（源库 / 分析），
        // 与上面的 is_analysis（是否用户显式分析落表）不是同一语义。
        channel: entry.map(|item| item.channel).unwrap_or_default(),
        // 结果格编辑（面板自带编辑域 + 本宿主给判据、记变更集；写库另算 M6a-3-6-4）。
        editable,
        dirty,
        edits,
        conflict,
        stale,
        has_more: entry.map(|item| item.has_more).unwrap_or(false),
        loading_more: false,
        insight_available: false,
        pending_changes,
        committing: false,
        can_undo,
        can_redo,
        analysis_items: Vec::new(),
        export_ctx,
    }
}

/// 一个结果页槽位的活状态：表格内核实体、Dock 页适配器、两张网格、动作队列、
/// 面板订阅与该页的编辑提交指针。
///
/// 刀 3b-2a 阶段宿主只持有一个固定槽；刀 3b-2b 起由 `HashMap<SlotId, ResultPageState>`
/// 承载多页，替换 / 新开 / 关闭都只增删本表。`SlotId` 是稳定 UI 身份，不随 store 下标漂移。
struct ResultPageState {
    /// 工作区槽位身份（与 `WorkspaceSlots` / `WorkspaceDock` 的映射一致）。
    slot: SlotId,
    /// 该页绑定的结果存储稳定身份；`build_page` 装配瞬间为 `None`，插入 `pages` 前由
    /// `materialize_pending_pages` 回填为 `Some`，故入表后的活页恒为 `Some`。
    set_id: Option<SetId>,
    /// 结果面板内核（表格 / 右栏 / 状态栏）。
    panel: Entity<ResultPanel>,
    /// 内层 Dock 页适配器（转发 [`ResultPanel`] 渲染与页签契约）。
    page: Entity<ResultPagePanel>,
    /// 主网格（`TableState` 只能由宿主建：面板拿不到 `Window` 来建表格状态）。
    main_grid: Entity<TableState<ResultGridDelegate>>,
    /// 分组网格。
    group_grid: Entity<TableState<ResultGridDelegate>>,
    /// 本页动作队列（`set_panel` 单绑定，随页存活）。
    queue: ResultActionQueue,
    /// 面板变更订阅：面板 notify 后宿主跟着重绘；drop 即退订，必须随页持有。
    _panel_sub: Subscription,
    /// 本页提交钩子读取的 `(文档, 活动 store 下标)` 指针；钩子在 delegate 内部被调，拿不到 `App`。
    edit_target: Rc<RefCell<Option<(DocumentId, usize)>>>,
}

/// Dock 标签 ✕ 关闭回调：由网关绑定文档 id 后注入；宿主只负责在 `request_close` 时推迟调用。
///
/// 形状权威在 `editor_ui::panel::CloseRequestSink`：结果区宿主与裸 `EditorView` 共用同一关闭口，
/// 避免两个同形 `dyn Fn` 别名日后漂移。
pub(crate) type HostCloseRequest = editor_ui::panel::CloseRequestSink;

/// SQL 结果区宿主：编辑器视图 + 结果面板 + 结果存储，三者在一个实体里组合。
///
/// 为什么合成一个实体而不是两个并列：分栏 `on_resize` 要回写高度、面板动作要回落到
/// 编辑器的命令出口；两个并列实体只能靠 `cx.observe` 互相找，反而多一层弱引用。
pub struct EditorResultHost {
    /// 编辑器视图（分栏上半）。
    pub(crate) editor: Entity<EditorView>,
    /// 结果存储（按 `DocumentId` 分槽；本实体只读投影，写入方是执行通道，见 3-3）。
    pub(crate) store: Rc<RefCell<EditorResultStore>>,
    /// 各结果页活状态，按槽位身份索引；多页的增 / 删 / 切换都只改本表。
    pages: HashMap<SlotId, ResultPageState>,
    /// 结果区高度（rem）：拖到哪记到哪，重开沿用（内存档 + 全局设置回写）。
    pub(crate) height: Rc<Cell<f32>>,
    /// 垂直分栏的状态实体（自行持有而非交给 `use_keyed_state`）：只有拿到 handle
    /// 才能订阅 `ResizablePanelEvent::Resized`——那个事件只在**松开鼠标**时发一次，
    /// 正是「拖完写回设置」需要的时机（`on_resize` 回调每帧都来，写盘太密）。
    pub(crate) split_state: Entity<ResizableState>,
    /// 分栏拖拽收尾订阅（`Resized` 事件）：`Subscription` 一 drop 订阅就没了，
    /// 必须随实体一起持有。
    pub(crate) _split_sub: Subscription,
    /// 内层结果工作区 Dock（刀3）：承载结果页与（刀4）累积输出页，纯内存、不接布局持久化。
    pub(crate) workspace: WorkspaceDock,
    /// 工作区槽位纯模型（顺序 / 活动 / 钉住 / 重跑决策），是活动槽的唯一权威；
    /// 与 `workspace` 的 Dock 映射、`pages` 的活状态按同一个 `SlotId` 对应。
    slots: WorkspaceSlots,
    /// 回执对账发现需要新建 Dock 页、但回执路径只有 `&mut App` 没有 `Window`、无法构造
    /// 表格 / 面板实体时，暂存待装配的 `SetId`；`render` 开头（有 `Window`）由
    /// [`Self::materialize_pending_pages`] 消费。去重追加，避免同一结果集重复建页。
    pending_new_set: Vec<SetId>,
    /// Dock 页 `on_removed` 信号队列（与每个 [`ResultPagePanel`] 共享同一 `Rc<RefCell<..>>`）。
    ///
    /// 面板在 Dock 摘除回调里只写这个队列（不回调 Host 实体，避免在 Host 更新闭包内重入），
    /// Host 在 `render` / `refresh` 开头由 [`Self::flush_removed_pages`] 统一回收。
    removed_slots: Rc<RefCell<Vec<SlotId>>>,
    /// 「日志」辅助页活实体，按槽位索引；关闭只回收 UI 实体与槽位，文档级 `OutputLog` 内核保留。
    log_pages: HashMap<SlotId, Entity<OutputLogPanel>>,
    /// 失败回执在无 `Window` 的对账路径请求打开日志页；`render` 开头（有 `Window`）由
    /// [`Self::ensure_log_page`] 消费，避免在数据回调里构造 GPUI 实体。
    pending_open_log: bool,
    /// Host 侧已读错误序号（工具条未读红点的权威）；打开 / 切到日志页时推进到最新错误。
    log_read_seq: Option<u64>,
    /// 已处理过的最新错误序号，避免同一条失败回执在每次 `reconcile` 重复触发路由。
    seen_error_seq: Option<u64>,
    /// 本 Host 服务的文档是否为 SQL 模式（完整结果页档）。
    ///
    /// `true`（默认，测试与 SQL 文档）：表格回执开完整 `ResultPagePanel`，失败走日志路由；
    /// `false`（通用脚本 / 非 SQL 文档，原 `EditorOutputHost` 档）：表格 / 卡片 / cells 都进
    /// 「单元输出」辅助页，不建完整结果页。由网关装配期经 [`Self::with_document_mode`] 指定。
    sql_mode: bool,
    /// 分析模式（`Shape::Cells`）的逐格账；`None` = 普通文档（单卡 / 只读网格档）。
    cells: Option<Rc<RefCell<CellOutputs>>>,
    /// 「单元输出」辅助页活实体，按槽位索引；关闭只回收 UI 实体，内核（store / CellOutputs）保留。
    cells_pages: HashMap<SlotId, Entity<CellsOutputPanel>>,
    /// 非 SQL 文档回执在无 `Window` 的对账路径请求打开单元输出页；`render` 开头消费。
    pending_open_cells: bool,
    /// 编辑器正文变更订阅（仅分析 cells 模式需要重扫陈旧）；随 Host 实体存活。
    _editor_sub: Subscription,
    /// 执行类请求的出口（3-4b-2b）：分派表原样交回的请求从这里出宿主，交给网关翻译 + 提交。
    ///
    /// 为什么让宿主持一个闭包而不直接持网关：宿主在栈里比网关「低」，结果区不该知道
    /// 网关长什么样；网关构造宿主时把「能提交重查」的那一段装进来，宿主只负责把请求递出去。
    /// 出口**只收要干什么、回执只回要写什么**：宿主调出口时正持 `&mut self`，
    /// 出口回手读宿主就是"实体正在更新又被读"的 panic（见 `editor_result_exec::PanelWrite`）。
    pub(crate) exec_sink: Option<ExecSink>,
    /// 编辑判据输入（通道 / 项目锁 / 文档只读）：由网关按当前文档快照填，`refresh` 前重算。
    pub(crate) edit_inputs: EditInputs,
    /// 行定位探测（M6a-3-6-3）：`(连接 id, 裸表名) → 主键列`。由网关用 `Ports::metadata`
    /// 装配（读导航缓存快照，不做 I/O）；`None` = 不探测（测试 / 未装配 → 条目恒无键 → 只读）。
    pub(crate) key_probe: Option<Rc<dyn Fn(&str, &str) -> Option<Vec<String>>>>,
    /// 导出选路径口（M7-3-4b-2b-2）：`(默认文件名 stem, 扩展名, window, cx) → 用户选的路径`。
    /// `None` = 未装配 → 导出如实报「未接入保存对话框」，不假装写完。
    pub(crate) export_path: Option<workbench::editor_seam::ExportPathPort>,
    /// 导出选目录口（K5d-3）：`(默认子目录名, window, cx) → 用户选的目录`。
    /// 只在 `ExportSettings::writes_multiple_files()` 为真时用；`None` = 未装配 → 如实报「未接入目录选择」。
    pub(crate) export_dir: Option<workbench::editor_seam::ExportDirPort>,
    /// 导航定位口（M7-3-4b-2b-2）：引用页「打开目标对象」把目标表交给工作台 `request_reveal`。
    /// `None` = 未装配 → 如实报「未接入导航定位」。
    pub(crate) reveal_object: Option<workbench::editor_seam::RevealObjectPort>,
    /// 「进入分析引擎」口（结果集右键）：工作台开窗收表名 / 注释，两档去处（临时 / 持久）。
    /// `None` = 未装配 → 菜单项不出现，宿主如实报「未接进入口」。
    pub(crate) engine_table: Option<workbench::editor_seam::EngineTablePort>,
    /// 结果集整表洞察口；`None` 时按钮给出未装配反馈。
    pub(crate) insight_result_set:
        Option<workbench::editor_seam::InsightResultSetPort>,
    /// 把来源 SQL 送到新 SQL 编辑器 Tab 的出口；`None` = 当前宿主未装配编辑器网关。
    pub(crate) open_result_sql: Option<OpenResultSqlPort>,
    /// Dock 标签 ✕ 的关闭回调（绑定本文档 key，转发工作台关闭闸门）；`None` = 未装配，走默认关闭。
    pub(crate) close_request: Option<HostCloseRequest>,
    /// 【取数在途】哪些文档正有一份取数（`FetchMore` / `FetchAll`）在跑——**取数的唯一在途真相**。
    ///
    /// 为什么是集合而不是一个 bool：宿主服务「当前活动文档」，但执行是异步的，
    /// 用户可以在 A 文档取数期间切到 B——单个 bool 会把 A 的在途算到 B 头上。
    /// 置位时机 = 出口回 `Submitted`（真提交出去了，`Refused`/`Failed` 不算）；
    /// 清位时机 = 泵把回执落槽后调 [`Self::on_envelope`]（成功失败都清，否则一次执行错误
    /// 会把两钮永久按住）。
    /// 读它的地方只有两处：`resync` 灌 `loading_more`（面板据此置灰两钮 + 摆转圈）、
    /// `flush_actions` 之后的即时置位（回执落地前界面上要立刻有反应）。
    pub(crate) fetching: Rc<RefCell<HashSet<DocumentId>>>,
    /// 【S9】正在跑的那条「分析」（`shared::task` 既有任务层的句柄）。
    ///
    /// 一个宿主同时只跑一条：分析回执按原槽位回挂，两条抢同一槽位没有意义；新发起会先取消旧的
    /// （见 `run_analysis`）。句柄只用于**观测与取消**，不参与执行——执行仍是
    /// `background_executor` + `cx.spawn`（D11「只换状态层，不动执行机制」）。
    pub(crate) analysis_task: Option<shared::task::TaskHandle>,
    /// 【S9c-2b】取数暂停卡的内容：任务停在 `AwaitingInput`（撞传输预算问「要不要继续」）
    /// 时非空，由 `render` 取走并弹卡；答完 / 任务终态后清空。
    pub(crate) analysis_pause: Option<shared::task::AwaitInput>,
    /// 已经为哪个任务弹过暂停卡：同一个问句不反复弹（任务可能被重绘很多帧）。
    pub(crate) pause_shown: Option<shared::task::TaskId>,
    /// 本帧是否已排过「弹暂停卡」的 defer：`render` 每帧都会跑，不能每帧都排。
    pub(crate) pause_defer_queued: bool,
}

impl EditorResultHost {
    /// 组装结果区宿主。
    ///
    /// 顺序照 `result_panel/examples/preview.rs` 的权威范式：建三张网格 → 建队列 → 建面板
    /// → `set_grids` → `queue.set_panel` → 偏好同步 → 订阅面板。`set_grids` 必须在
    /// `queue.set_panel` 之前：面板首帧就会读网格。
    pub fn new(
        editor: Entity<EditorView>,
        store: Rc<RefCell<EditorResultStore>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 槽位纯模型与内层 Dock 是 Host 级容器：初始为空，**不预建占位结果页**。
        // 首次回执由 `materialize_pending_pages` 开槽建页；所有页签关光后 `slots`/`pages`
        // 同时为空，render 收起整个 Dock，下次执行再从零创建（与真机「关光即销毁」口径一致）。
        let slots = WorkspaceSlots::default();
        let workspace = WorkspaceDock::new(window, cx);
        // 与每个结果页适配器共享的 Dock 移除信号队列（见字段注释）。
        let removed_slots = Rc::new(RefCell::new(Vec::new()));

        // 结果区高度与分栏拖拽状态是 Host 级（不随结果页增删），先于建页准备。
        let split_state = cx.new(|_| ResizableState::default());
        let height = Rc::new(Cell::new(
            settings::SettingsService::result_panel_height_rem(cx)
                .unwrap_or(DEFAULT_RESULT_HEIGHT_REM)
                .clamp(RESULT_MIN_HEIGHT, RESULT_MAX_HEIGHT),
        ));
        let height_for_resize = height.clone();
        let _split_sub = cx.subscribe(
            &split_state,
            move |_host, state, _event: &ResizablePanelEvent, cx| {
                let font_size = cx.theme().font_size;
                if font_size <= Pixels::ZERO {
                    return;
                }
                let Some(size) = state.read(cx).sizes().last().copied() else {
                    return;
                };
                let rem = size / font_size;
                height_for_resize.set(rem);
                settings::SettingsService::set_result_panel_height_rem(rem, cx);
            },
        );

        // 初始无结果页：页实体统一由 `materialize_pending_pages` 在首次回执后按需构建
        // （与「关光即销毁、下次执行重建」走同一条装配路径，见 `build_page` 文档）。
        let pages = HashMap::new();

        // 编辑器正文变更 → 分析 cells 档重扫陈旧（仅 cells 模式生效；与旧 EditorOutputHost 同口径）。
        // 必须 defer：此刻编辑器正在派发自己的事件、被可变借用，当场读它的正文会 panic。
        let _editor_sub = cx.subscribe_in(
            &editor,
            window,
            |host, _editor, event: &EditorViewEvent, window, cx| {
                if !matches!(event, EditorViewEvent::StatusChanged) || host.cells.is_none() {
                    return;
                }
                cx.defer_in(window, |host, _window, cx| host.rescan_cells_pages(cx));
            },
        );

        Self {
            editor,
            store,
            pages,
            height,
            split_state,
            _split_sub,
            workspace,
            slots,
            pending_new_set: Vec::new(),
            removed_slots,
            log_pages: HashMap::new(),
            pending_open_log: false,
            log_read_seq: None,
            seen_error_seq: None,
            sql_mode: true,
            cells: None,
            cells_pages: HashMap::new(),
            pending_open_cells: false,
            _editor_sub,
            exec_sink: None,
            edit_inputs: EditInputs::default(),
            key_probe: None,
            export_path: None,
            export_dir: None,
            reveal_object: None,
            engine_table: None,
            insight_result_set: None,
            open_result_sql: None,
            close_request: None,
            fetching: Rc::new(RefCell::new(HashSet::new())),
            analysis_task: None,
            analysis_pause: None,
            pause_shown: None,
            pause_defer_queued: false,
        }
    }

    /// 装配期指定文档模式与 cells 账（网关按 `spec.is_sql()` / `spec.is_cells()` 调用）。
    ///
    /// 默认 SQL 模式（[`Self::new`]）；非 SQL 文档置 `sql_mode=false`，表格 / 卡片 / cells
    /// 改走「单元输出」辅助页。`cells` 仅分析模式（`Shape::Cells`）传入。
    pub(crate) fn with_document_mode(
        mut self,
        sql_mode: bool,
        cells: Option<Rc<RefCell<CellOutputs>>>,
    ) -> Self {
        self.sql_mode = sql_mode;
        self.cells = cells;
        self
    }

    /// 注入 Dock 标签 ✕ 关闭回调（网关按文档 id 绑定后传入）。
    pub(crate) fn with_close_request(
        mut self,
        close_request: Option<HostCloseRequest>,
    ) -> Self {
        self.close_request = close_request;
        self
    }

    /// 构造一个结果页的完整活状态（见 [`ResultPageState`]）：两张网格、动作队列、
    /// 结果面板内核、Dock 页适配器、列头 / 编辑 / 右键钩子与面板订阅。
    ///
    /// 只造页、**不挂** [`WorkspaceDock`]、不插 `pages`：调用方拿到后自行 `attach_page`
    /// 与入表，使首屏单页与回执新开多页共用同一条装配路径（刀 3b-2b-2）。
    fn build_page(
        store: Rc<RefCell<EditorResultStore>>,
        slot: SlotId,
        title: &str,
        host: WeakEntity<Self>,
        removed_slots: Rc<RefCell<Vec<SlotId>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ResultPageState {
        let main_grid =
            new_table_state(ResultGridDelegate::empty("执行查询后在此显示结果"), window, cx);
        let group_grid = new_table_state(ResultGridDelegate::empty("分组视图"), window, cx);

        let queue = ResultActionQueue::new();
        let panel = cx.new(|cx| ResultPanel::new(window, cx, queue.clone()));
        panel.update(cx, |panel, cx| {
            panel.set_grids(main_grid.clone(), Some(group_grid.clone()), window, cx);
            Self::apply_settings(panel, window, cx);
        });
        queue.set_panel(panel.downgrade());

        // 关闭 ResultPanel 内嵌旧 sets 标签条，避免与 Dock 页签双层并存；旧条代码刀3c 再删。
        // 结果页 ✕ 开放：Dock 摘除信号经 removed_slots 队列回传 Host 统一回收（刀3b-2b-3）。
        // 闭包需 owned 的 host/slot/标题/队列，而 panel 在闭包后还要继续装配，故先备齐副本再 move。
        let page_panel = panel.clone();
        let page_host = host.clone();
        let page_removed_slots = removed_slots.clone();
        let page_title = title.to_string();
        let result_page = cx.new(move |_cx| {
            ResultPagePanel::new(
                page_panel,
                page_title,
                true,
                page_host,
                slot,
                page_removed_slots,
            )
        });

        // 【K6】列头菜单「按「X」升 / 降序」**下发源库**：拼 ORDER BY 重跑并替换当前结果
        // （offset 归零、作用于全量结果，不是已抓的这 500 行本地重排）
        {
            let queue_for_sort = queue.clone();
            main_grid.update(cx, |state, _cx| {
                state
                    .delegate_mut()
                    .set_sort_down_hook(Rc::new(move |column, descending, app| {
                        queue_for_sort.request(
                            ResultRequest::SortColumn {
                                column: column.to_string(),
                                descending,
                            },
                            app,
                        );
                    }));
            });
        }

        // 【K6】列头菜单「取消排序」也下发：回用户原句重跑（本地回原序是假象）
        {
            let queue_for_reset = queue.clone();
            main_grid.update(cx, |state, _cx| {
                state
                    .delegate_mut()
                    .set_sort_reset_hook(Rc::new(move |app| {
                        queue_for_reset.request(ResultRequest::SortReset, app);
                    }));
            });
        }

        // 【K6b-3】分组页列头排序也下发：对**分组语句**拼 ORDER BY 重跑
        // （分组结果不进槽位，`entry.sql` 是上一份主结果，不能拿来排）
        {
            let queue_for_group_sort = queue.clone();
            group_grid.update(cx, |state, _cx| {
                state
                    .delegate_mut()
                    .set_sort_down_hook(Rc::new(move |column, descending, app| {
                        queue_for_group_sort.request(
                            ResultRequest::SortGrouping {
                                column: column.to_string(),
                                descending,
                            },
                            app,
                        );
                    }));
            });
        }

        // 【K6b-2】列头菜单「按值筛选此列 / 清除」**下发源库**（对齐 DBeaver「Filter by value」：
        // 把单列条件加进 custom filter 再应用）。钩子只给下标，这里折成列名再发请求。
        {
            let grid_for_colfilter = main_grid.downgrade();
            let queue_for_colfilter = queue.clone();
            main_grid.update(cx, |state, _cx| {
                state
                    .delegate_mut()
                    .set_column_filter_hook(Rc::new(move |column, value, app| {
                        let Some(grid) = grid_for_colfilter.upgrade() else {
                            return;
                        };
                        let Some(name) = grid
                            .read(app)
                            .delegate()
                            .column_name(column)
                            .map(str::to_string)
                        else {
                            return;
                        };
                        queue_for_colfilter.request(
                            ResultRequest::FilterColumn {
                                column: name,
                                value: value.to_string(),
                            },
                            app,
                        );
                    }));
            });
        }

        // 编辑域（M6a-3-6-2）：编辑态与变更集本来就在面板里（`grid/edit.rs` / `changes.rs`），
        // 宿主只把「提交」接到存储槽。钩子体内**不碰任何实体**（只动 `Rc<RefCell<..>>`），
        // 所以不会和 delegate 内部的 `commit_edit` 形成重入。
        let edit_target: Rc<RefCell<Option<(DocumentId, usize)>>> = Rc::new(RefCell::new(None));
        {
            let store_for_edit = store.clone();
            let target_for_edit = edit_target.clone();
            main_grid.update(cx, |state, _cx| {
                state
                    .delegate_mut()
                    .set_commit_edit_hook(Rc::new(move |row, column, original, edited| {
                        let Some((document, active)) = target_for_edit.borrow().clone() else {
                            return;
                        };
                        let changed = edited != original;
                        let mut store = store_for_edit.borrow_mut();
                        store
                            .store_mut()
                            .mutate_change_set(&document, active, |changes| {
                                if changed {
                                    changes.upsert(CellChange::pending(
                                        row,
                                        column,
                                        original.clone(),
                                        edited.clone(),
                                    ));
                                } else {
                                    // 值改回原样：这条变更不再存在（旧 `construct.rs:499-511` 同口径）
                                    changes.remove(row, column);
                                }
                            });
                        // 值真的变了才记一步历史：改回原值不是新编辑，不入栈（标准撤销语义）
                        if changed {
                            store.store_mut().mutate_history(&document, active, |history| {
                                history.push(CellChange::pending(row, column, original, edited));
                            });
                        }
                    }));
            });
        }
        {
            let store_for_local = store.clone();
            let target_for_local = edit_target.clone();
            main_grid.update(cx, |state, _cx| {
                state.delegate_mut().set_commit_local_edit_hook(Rc::new(
                    move |local_id, column, edited| {
                        let Some((document, active)) = target_for_local.borrow().clone() else {
                            return;
                        };
                        // 本地行格编辑只落本地行快照：不进变更集、不进撤销栈（旧拍板口径）
                        store_for_local
                            .borrow_mut()
                            .store_mut()
                            .mutate_local_rows(&document, active, |set| {
                                if let Some(row) = set.local_row_mut(local_id)
                                    && let Some(cell) = row.cells.get_mut(column) {
                                        *cell = edited;
                                    }
                            });
                    },
                ));
            });
        }

        // 【结果集二次分析】右键「分析这份结果集…」（M7 台账 §2 `AnalysisCustom` 刀）：
        // 钩子只入队一条 `AnalysisCustom`，**不开对话框**——开的对话框要 `&mut Window`，
        // 而钩子签名只有 `&mut App`。真正的确认框在宿主 `dispatch_requests` 里
        // （那里有 window），确认后回队一条 `Analysis { sql }` 由同一条分派链执行。
        {
            let queue_for_analyze = queue.clone();
            main_grid.update(cx, |state, _cx| {
                state
                    .delegate_mut()
                    .set_analyze_result_set_hook(Rc::new(move |app| {
                        queue_for_analyze.request(ResultRequest::AnalysisCustom, app);
                    }));
            });
        }

        // ---------- 【P1 接线】右键菜单三个宿主钩子（此前全仓零注入 = 菜单项永不出现）----------
        // ①「查看完整值」：钩子没有 window → 只入队 `InspectCell`，由分派层带窗口落地
        //   （选中该格同步列浏览器高亮、重建值树都要 window）
        {
            let queue_for_preview = queue.clone();
            main_grid.update(cx, |state, _cx| {
                state
                    .delegate_mut()
                    .set_preview_value_hook(Rc::new(move |_value, _name, col, row, app| {
                        queue_for_preview.request(ResultRequest::InspectCell { row, col }, app);
                    }));
            });
        }

        // ②「按值筛选」：**列级**下发源库（对齐 DBeaver「Filter by value」→ 单列条件进
        //   custom filter 后重查），不是在已抓行上本地滤一遍。钩子给数据列下标 + 值，
        //   这里折成列名再发 `FilterColumn`
        {
            let grid_for_value_filter = main_grid.downgrade();
            let queue_for_value_filter = queue.clone();
            main_grid.update(cx, |state, _cx| {
                state
                    .delegate_mut()
                    .set_filter_value_hook(Rc::new(move |column, value, app| {
                        let Some(grid) = grid_for_value_filter.upgrade() else {
                            return;
                        };
                        let Some(name) = grid
                            .read(app)
                            .delegate()
                            .column_name(column)
                            .map(str::to_string)
                        else {
                            return;
                        };
                        queue_for_value_filter.request(
                            ResultRequest::FilterColumn {
                                column: name,
                                value: value.to_string(),
                            },
                            app,
                        );
                    }));
            });
        }

        // ③「列统计」：统计页就在本面板右栏（计算页），钩子的 `text` 是旧弹层口径、
        //   页面自己会按列重算，所以这里只取列名切页并钉住作用列
        {
            let panel_for_stats = panel.downgrade();
            main_grid.update(cx, |state, _cx| {
                state
                    .delegate_mut()
                    .set_column_stats_hook(Rc::new(move |name, _text, app| {
                        let Some(panel) = panel_for_stats.upgrade() else {
                            return;
                        };
                        panel.update(app, |panel, cx| {
                            panel.open_column_stats_by_name(&name, cx);
                        });
                    }));
            });
        }

        // 订阅只请求重绘：回调里不碰面板（会重入正在渲染的实体）。
        // 队列句柄随本页捕获，避免回调回读宿主活动页（多页后非活动页订阅也各查各的队列）。
        let queue_for_sub = queue.clone();
        let sub = cx.observe(&panel, move |_host, _panel, cx| {
            if !queue_for_sub.is_empty() {
                cx.notify();
            }
        });

        ResultPageState {
            slot,
            set_id: None,
            panel,
            page: result_page,
            main_grid,
            group_grid,
            queue,
            _panel_sub: sub,
            edit_target,
        }
    }

    /// 装配执行类出口（网关切完执行通道后接上；测试里可以给一个收集器）。
    ///
    /// 只允许装一次：两个出口会让一条请求被执行两遍（重查不是幂等操作，双发就是双跑）。
    pub fn with_exec_sink(mut self, sink: ExecSink) -> Self {
        debug_assert!(self.exec_sink.is_none(), "执行类出口只能装一次");
        self.exec_sink = Some(sink);
        self
    }

    /// 设编辑判据输入（构造时给一次；之后随文档态变化再调 [`Self::set_edit_inputs`]）。
    ///
    /// 默认 `EditInputs::default()`（源库档、无项目锁、非查看态）——判据里「有没有行定位依据」
    /// 仍是 `key_columns`，条目没主键时整表只读，**不会**因为默认值就误开编辑。
    pub fn with_edit_inputs(mut self, inputs: EditInputs) -> Self {
        self.edit_inputs = inputs;
        self
    }

    /// 更新编辑判据输入并立刻重投影（项目锁 / 文档只读 / 通道变化后调）。
    pub fn set_edit_inputs(&mut self, inputs: EditInputs, cx: &mut Context<Self>) {
        self.edit_inputs = inputs;
        self.resync(cx);
    }

    /// 装行定位探测（M6a-3-6-3）：网关用 `Ports::metadata` 装配，测试可给假端口。
    ///
    /// 探测结果是**只补缺**的：条目已有键就不再探（`ResultStore::set_key_columns` 同口径）。
    pub fn with_key_probe(
        mut self,
        probe: Rc<dyn Fn(&str, &str) -> Option<Vec<String>>>,
    ) -> Self {
        self.key_probe = Some(probe);
        self
    }

    /// 装结果区两条 I/O 口（M7-3-4b-2b-2）：导出选路径 + 引用页导航定位。
    ///
    /// 两支都可缺省（`None`）：缺了不是「差不多能跑」，是**如实报未装配**——
    /// 导出不会写出一个假文件，定位不会静默吞掉点击。
    pub fn with_result_io(
        mut self,
        export_path: Option<workbench::editor_seam::ExportPathPort>,
        reveal_object: Option<workbench::editor_seam::RevealObjectPort>,
    ) -> Self {
        self.export_path = export_path;
        self.reveal_object = reveal_object;
        self
    }

    /// 装导出选目录口（K5d-3）：分区 / 多文件导出的文件夹选择，与选路径口分开装。    ///
    /// 单独一个方法而不是塞进 `with_result_io`：两支对话框的使用频次差很多（单文件是常态），
    /// 目录口可以晚装配 / 不装配，缺了只影响目录形态，不该连累普通导出。
    pub fn with_export_dir(
        mut self,
        export_dir: Option<workbench::editor_seam::ExportDirPort>,
    ) -> Self {
        self.export_dir = export_dir;
        self
    }

    /// 装「进入分析引擎」口（结果集右键）：窗口归工作台（表源登记与面板刷新都在那一侧），
    /// 宿主只把「已建好的 `rds_tmp` 表 + 配方」递上去。缺装配 → 菜单项不摆。
    pub fn with_engine_table(
        mut self,
        engine_table: Option<workbench::editor_seam::EngineTablePort>,
    ) -> Self {
        self.engine_table = engine_table;
        self
    }

    /// 装结果集整表洞察口。
    pub fn with_insight_result_set(
        mut self,
        insight_result_set: Option<workbench::editor_seam::InsightResultSetPort>,
    ) -> Self {
        self.insight_result_set = insight_result_set;
        self
    }

    /// 装“在 SQL 编辑器打开来源 SQL”口。
    pub(crate) fn with_open_result_sql(mut self, port: Option<OpenResultSqlPort>) -> Self {
        self.open_result_sql = port;
        self
    }

    /// 运行时可变的那批结果集偏好（M7 F-1）：列头附加 / 类型样式 / 侧栏宽 / 状态栏显隐 /
    /// 选区统计 / 筛选栏开关。
    ///
    /// 为什么与 `apply_settings` 里的 `*_initial` 那批分开：那几项（分段行数 / 右侧标签 /
    /// 统计数据项 / 分组偏好）的语义是"下一份结果或下次重开才用新值"（它们要在拿到
    /// `Window` 时重建表格状态或标签条），设置页中途改它们不该打断用户正在看的结果。
    /// 本函数只动字段，不要 `Window`，因此设置变更事件里可以直接调。
    fn apply_runtime_settings(panel: &mut ResultPanel, cx: &mut Context<ResultPanel>) {
        let Some(settings) = cx.try_global::<settings::model::Settings>() else {
            return;
        };
        // 先把需要的值整体拷出再 set：直接 `settings.x` 传进 `panel.set_x` 会同时持有
        // `cx` 与 `cx.try_global` 的借用（旧宿主在这里撞过 E0502，照它的写法）。
        let column_header_extra = settings.result_panel.column_header_extra;
        let type_style = settings.result_panel.type_style();
        let sidebar_width = settings.result_panel.sidebar_width as f32;
        let hidden_commands =
            StatusCommand::parse_hidden_list(&settings.result_panel.hidden_status_commands);
        let stat_prefs = SelectionStatPrefs {
            rows: settings.result_panel.selection_stat_rows,
            columns: settings.result_panel.selection_stat_columns,
            cells: settings.result_panel.selection_stat_cells,
        };
        let show_filter_panel = settings.result_panel.show_filter_panel;
        let engine_features_enabled = settings.result_panel.allow_engine_features;
        // 【视觉自研】网格外观三项：斑马 / 竖线 / 密度（渲染处每帧读 delegate，改完重绘即生效）
        let grid_zebra = settings.result_panel.grid_zebra;
        let grid_rules = settings.result_panel.grid_rules;
        let grid_density = settings.result_panel.grid_density;

        panel.set_column_header_extra(column_header_extra, cx);
        panel.set_type_style(type_style, cx);
        panel.set_right_sidebar_width_px(sidebar_width, cx);
        panel.set_hidden_status_commands(hidden_commands, cx);
        panel.set_selection_stat_prefs(stat_prefs, cx);
        panel.set_show_filter_panel(show_filter_panel, cx);
        panel.set_engine_features_enabled(engine_features_enabled, cx);
        panel.set_grid_appearance(grid_zebra, grid_rules, grid_density, cx);
    }

    /// 把 12 项面板偏好从全局设置灌进面板（构造时一次；等价旧宿主 `construct.rs:186-249`）。
    ///
    /// 全局设置缺失（测试 / 早期启动）时静默跳过：面板自带默认值。
    fn apply_settings(panel: &mut ResultPanel, window: &mut Window, cx: &mut Context<ResultPanel>) {
        Self::apply_runtime_settings(panel, cx);
        let Some(settings) = cx.try_global::<settings::model::Settings>() else {
            return;
        };
        let segment_rows = settings.result_panel.segment_rows.max(0) as usize;
        let stats_items = settings.result_panel.stats_items.clone();
        let group_sort = settings.result_panel.group_sort.clone();
        let group_duplicates_only = settings.result_panel.group_duplicates_only;
        let open_tabs: Vec<RightTab> = settings
            .result_panel
            .open_tabs
            .split(',')
            .filter_map(|part| RightTab::parse(part.trim()))
            .collect();

        panel.set_segment_rows_initial(segment_rows, window, cx);
        panel.set_stats_items_initial(&stats_items, cx);
        panel.set_group_prefs_initial(&group_sort, group_duplicates_only, cx);
        panel.set_open_tabs_initial(&open_tabs, cx);
    }

    /// 设置页改了结果集样式偏好 → 立刻重灌到**已上屏**的这份面板（M7 F-1）。
    ///
    /// 调用方：网关的 `reapply_result_style`（经 `Shared::result_style` 插座由工作台
    /// 在设置变更回调里触发）。只重灌 [`Self::apply_runtime_settings`] 那一批；不重建
    /// 表格状态，所以不丢当前结果、不丢选区。
    pub fn reapply_result_style(&mut self, cx: &mut Context<Self>) {
        // 无活动结果页（首屏 / 关光，或正看日志辅助页）时没有可重灌的面板，直接跳过；
        // 新页在 `build_page` 时会按当前全局设置完成初始注入，不丢样式。
        if !self.active_result_page_exists() {
            return;
        }
        let panel = self.panel().clone();
        panel.update(cx, |panel, cx| {
            Self::apply_runtime_settings(panel, cx);
        });
        cx.notify();
    }

    /// 【D14 分组页】把一份 `Placement::Grouping` 回执写进面板「分组」页的内嵌网格
    ///
    /// 调用方：执行泵（[`ExecPump::pump`](crate::editor_exec_pump::ExecPump::pump) 认到
    /// `Recorded::Grouped` 后按文档找到本宿主逐次调）。
    /// 为什么**不**走 [`Self::refresh`]：`resync` 是「主结果集投影」，分组结果若走它
    /// 会被当成一次主网格替换——用户会看到正在看的结果被分组结果顶掉。这里只碰面板
    /// 分组页（`set_group_projection` / `clear_group_projection`），主网格与结果标签条不动。
    pub fn apply_group_reply(&mut self, envelope: Envelope, cx: &mut Context<Self>) {
        // 分组投影只写活动结果页的分组网格；无活动结果页（首屏 / 关光 / 正看日志）时丢弃，
        // 避免 `panel()` 的 expect 在空窗期 panic（边缘竞态：页已关，回执才到）。
        if !self.active_result_page_exists() {
            return;
        }
        let meta_sql = envelope.meta().sql.clone();
        // 先按终态分流再消费信封：Table 走 entry_of 整体 move，Error 取原文，其余不动
        match envelope.kind() {
            ResultKind::Table => {
                let Some(entry) = entry_of(envelope) else {
                    self.panel().update(cx, |panel, cx| {
                        panel.clear_group_projection(
                            "分组回执不是表格，读不出列与行",
                            Some(meta_sql),
                            cx,
                        );
                    });
                    return;
                };
                let sql = entry.sql.clone();
                // 分组页嵌的是另一份结果集（小结果为主）；落表档按边界物化一次
                let rows = entry.materialized_rows().unwrap_or_default();
                self.panel().update(cx, |panel, cx| {
                    panel.set_group_projection(
                        entry.columns,
                        rows,
                        entry.column_types,
                        entry.column_annotations,
                        entry.nulls,
                        sql,
                        cx,
                    );
                });
            }
            ResultKind::Error => {
                // 消费式：错误原文 move，不再 clone
                let (_, _, outcome, _) = envelope.into_parts();
                let Outcome::Error(reason) = outcome else {
                    unreachable!("kind 已判 Error，outcome 必为 Error");
                };
                self.panel().update(cx, |panel, cx| {
                    panel.clear_group_projection(&reason, Some(meta_sql), cx);
                });
            }
            // 取消 / 流 / 提示：分组页保持原样——不拿一条「没跑完」去清掉上一次的投影。
            _ => {}
        }
    }

    /// 事件路径的同步入口：重算投影并灌进面板。
    ///
    /// 何时被调：执行回执落进 `EditorResultStore` 之后、切文档之后、面板动作改变了结果集之后
    /// （3-5 接在 `EditorView` 的回执落点）。**不在** `render` 里调。
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 先回收 Dock 已摘除的页（真机 ✕ 队列；程序化关闭通常已同步回收，幂等）。
        self.flush_removed_pages(cx);
        // 显式刷新 / 测试入口同样完成「对账 → 装配新页 → 投影」，与真实回执路径同口径。
        self.reconcile_after_record(cx);
        self.materialize_pending_pages(window, cx);
        if self.pending_open_log {
            self.ensure_log_page(window, cx);
        }
        if self.pending_open_cells {
            self.ensure_cells_page(window, cx);
        }
        self.resync(cx);
        self.resync_cells_pages(cx);
        window.refresh();
    }

    /// 回执落库后，让内层 Dock 页集合与 `ResultStore` 当前活动 `SetId` 对齐（纯数据，
    /// 不构造 GPUI 实体、不需要 `Window`）。
    ///
    /// 1. 已有页绑定该 `SetId` → 激活对应槽位（普通 Replace 复用 / 切回旧结果）；
    /// 2. 全新 `SetId`（首次执行 / 显式 NewSet 等）→ 登记到 [`Self::pending_new_set`]，由
    ///    [`Self::materialize_pending_pages`] 在有 `Window` 的 render / refresh 路径建页。
    ///
    /// 宿主不再预建占位页，首次执行与后续新开走同一条 pending → materialize 路径。
    ///
    /// 数据真相唯一是 `ResultStore` 的 `SetId`；这里不另跑一套 `WorkspaceSlots::on_run`
    /// 落位决策（落位由发起边界的 placement 决定，见计划 §9.5 口径 A）。
    fn reconcile_after_record(&mut self, cx: &mut Context<Self>) {
        let document = self.document(cx);
        // 非 SQL 文档（原 `EditorOutputHost` 档）：不建完整结果页，表格 / 卡片 / cells 统一由
        // 「单元输出」辅助页承接；回执后请求在有 Window 的 refresh / render 建页并投影。
        if !self.sql_mode {
            self.pending_open_cells = true;
            return;
        }
        let Some(set_id) = self.store.borrow().store().active_set_id(&document) else {
            // 失败 / 输出类回执不占结果槽（见 `EditorResultStore::record`），保持现有结果页；
            // 但错误回执要按折中口径路由日志页（看网格只亮红点，否则自动打开日志）。
            self.route_output_log_after_record(cx);
            return;
        };

        // 1) 已绑定页：激活对应槽位。
        if let Some(slot) = self
            .pages
            .iter()
            .find(|(_, page)| page.set_id == Some(set_id))
            .map(|(slot, _)| *slot)
        {
            let _ = self.slots.activate(slot);
            return;
        }

        // 2) 全新结果集（首次执行 / 显式 NewSet）：排队等 render / refresh 装配
        //    （去重，避免同一 SetId 重复建页）。
        if !self.pending_new_set.contains(&set_id) {
            self.pending_new_set.push(set_id);
        }
    }

    /// 无结果集回执（失败 / 写回 / 消息）后的日志路由：只对**新增错误序号**反应一次。
    ///
    /// 折中口径（刀 4b，用户拍板）：活动页是有内容的结果网格时不抢切，仅让工具条「日志」
    /// 按钮亮未读点；其余情况（无结果页 / 结果页无可见网格 / 活动页为辅助页）请求 render
    /// 自动打开日志页。本方法在无 `Window` 的对账路径执行，建页推迟到 [`Self::ensure_log_page`]。
    fn route_output_log_after_record(&mut self, cx: &mut Context<Self>) {
        let document = self.document(cx);
        let last_error = self
            .store
            .borrow()
            .output_log(&document)
            .and_then(|log| log.last_error_seq());
        let Some(last_error) = last_error else {
            return;
        };
        if self.seen_error_seq == Some(last_error) {
            return;
        }
        self.seen_error_seq = Some(last_error);

        // 活动结果页是否真有可见网格：空占位槽不算（见 `WorkspaceSlots::failure_route`）。
        let viewing_grid = self.has_content(cx);
        let route = self.slots.failure_route(viewing_grid);
        match route {
            FailureRoute::OpenLog => self.pending_open_log = true,
            FailureRoute::AlertLogOnly => cx.notify(),
        }
    }

    /// 确保「日志」辅助页存在、挂载并激活；工具条按钮与失败自动路由共用同一入口。
    ///
    /// 辅助页关闭后 `WorkspaceSlots` 已清 aux 映射，但文档级 `OutputLog` 内核保留；
    /// 这里经 `ensure_aux` 拿新 `SlotId` 并重建面板重挂同一内核。
    pub(crate) fn ensure_log_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let document = self.document(cx);
        let slot = self.slots.ensure_aux(AuxKind::Log);

        let entity = if let Some(entity) = self.log_pages.get(&slot) {
            entity.clone()
        } else {
            let store = self.store.clone();
            let removed_slots = self.removed_slots.clone();
            let host_weak = cx.entity().downgrade();
            let panel_document = document.clone();
            let entity = cx.new(move |panel_cx| {
                OutputLogPanel::new(store, panel_document, slot, host_weak, removed_slots, panel_cx)
            });
            self.workspace
                .attach_page(slot, entity.clone(), window, cx);
            self.log_pages.insert(slot, entity.clone());
            entity
        };

        // 打开即已读：Host 与面板两处已读位置都推进到最新错误，熄灭工具条红点。
        let last_error = self
            .store
            .borrow()
            .output_log(&document)
            .and_then(|log| log.last_error_seq());
        self.log_read_seq = last_error;
        entity.update(cx, |panel, panel_cx| {
            panel.mark_read();
            panel_cx.notify();
        });

        self.pending_open_log = false;
        // 先让 Dock 视觉切到该页，再走统一激活对齐（其内部会 slots.activate + resync）。
        self.workspace.select_slot(slot, window, cx);
        self.on_dock_page_activated(slot, window, cx);
    }

    /// 确保「单元输出」辅助页存在、挂载并激活；非 SQL 文档回执 / 工具条入口共用。
    ///
    /// 辅助页关闭后 `WorkspaceSlots` 清 aux 映射，但文档级内核（`OutputLog` / `ResultStore` /
    /// `CellOutputs`）保留；经 `ensure_aux` 拿新 `SlotId` 重建面板重挂同一内核。
    pub(crate) fn ensure_cells_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let document = self.document(cx);
        let slot = self.slots.ensure_aux(AuxKind::Cells);

        let entity = if let Some(entity) = self.cells_pages.get(&slot) {
            entity.clone()
        } else {
            let store = self.store.clone();
            let removed_slots = self.removed_slots.clone();
            let host_weak = cx.entity().downgrade();
            let panel_document = document.clone();
            let editor = self.editor.clone();
            let cells = self.cells.clone();
            // 只读网格必须在有 Window 的 Host 上下文预建，再 move 进面板实体。
            let grid = CellsOutputPanel::new_readonly_grid(window, cx);
            let entity = cx.new(move |panel_cx| {
                CellsOutputPanel::new(
                    editor,
                    store,
                    panel_document,
                    slot,
                    host_weak,
                    removed_slots,
                    cells,
                    grid,
                    panel_cx,
                )
            });
            self.workspace
                .attach_page(slot, entity.clone(), window, cx);
            self.cells_pages.insert(slot, entity.clone());
            entity
        };

        self.pending_open_cells = false;
        // 先投影一次避免首帧空态，再切页并走统一激活对齐。
        entity.update(cx, |panel, panel_cx| panel.resync(panel_cx));
        self.workspace.select_slot(slot, window, cx);
        self.on_dock_page_activated(slot, window, cx);
    }

    /// 回执 / 刷新路径：让所有已挂载的单元输出页重读共享 store 并重投影。
    fn resync_cells_pages(&mut self, cx: &mut Context<Self>) {
        for entity in self.cells_pages.values() {
            entity.update(cx, |panel, panel_cx| panel.resync(panel_cx));
        }
    }

    /// 编辑器正文变更（分析 cells 模式）后转发各单元输出页重扫陈旧。
    fn rescan_cells_pages(&mut self, cx: &mut Context<Self>) {
        for entity in self.cells_pages.values() {
            entity.update(cx, |panel, panel_cx| panel.rescan_cells(panel_cx));
        }
    }

    /// 通知内层 Dock 里的子面板重读共享 store（store 是 `Rc<RefCell<..>>` 而非 Entity，
    /// Host 自身 `notify` 不会自动重绘 Dock 内的结果页 / 日志页）：日志页刷新正文，
    /// 结果页刷新页签行右端的日志入口未读态。
    fn notify_dock_panels(&self, cx: &mut Context<Self>) {
        for entity in self.log_pages.values() {
            entity.update(cx, |_panel, panel_cx| panel_cx.notify());
        }
        // 单元输出页直接读 `Rc<RefCell<..>>` store，通知时顺带重投影（resync 内部会 notify）。
        for entity in self.cells_pages.values() {
            entity.update(cx, |panel, panel_cx| panel.resync(panel_cx));
        }
        for page in self.pages.values() {
            page.page.update(cx, |_panel, panel_cx| panel_cx.notify());
        }
    }

    /// 下半区是否挂载：有日志辅助页，或任一结果页确实有内容（不依赖活动槽，避免活动页为
    /// 日志时误判 / 误调 `panel()` 的 expect）。
    fn result_area_visible(&self, cx: &App) -> bool {
        if !self.log_pages.is_empty() || !self.cells_pages.is_empty() {
            return true;
        }
        self.pages
            .values()
            .any(|page| page.panel.read(cx).has_content())
    }

    /// 日志入口是否有未读错误（供结果页签行右端按钮决定提示态）。
    ///
    /// 真相在文档级 OutputLog 与 Host 记录的已读序号；判定与日志页
    /// `OutputLogPanel::has_unread_error` 同源（`is_unread_error`）。
    pub(crate) fn log_has_unread(&self, cx: &App) -> bool {
        let document = self.document(cx);
        let last_error = self
            .store
            .borrow()
            .output_log(&document)
            .and_then(|log| log.last_error_seq());
        is_unread_error(last_error, self.log_read_seq)
    }

    /// 把回执阶段登记的新结果集装配成真实 Dock 页（仅在有 `Window` 的 render / refresh 调用）。
    ///
    /// 每个待建 `SetId`：分配槽位 → `build_page` 造完整活状态 → `WorkspaceDock.attach_page`
    /// 挂载 → 插入 `pages` 并绑定 `SetId` → 激活。`slots.open_result` 先切活动槽，故必须在
    /// 同一轮里立刻把页插入 `pages`，保证 `active_page()` 不会遇到「活动槽无页」的中间态。
    fn materialize_pending_pages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pending = std::mem::take(&mut self.pending_new_set);
        if pending.is_empty() {
            return;
        }
        let document = self.document(cx);
        for set_id in pending {
            // 双检：对账后可能已被其它路径绑定。
            if self.pages.values().any(|page| page.set_id == Some(set_id)) {
                continue;
            }

            let title = {
                let store = self.store.borrow();
                let result_store = store.store();
                match result_store.index_of_set_id(&document, set_id) {
                    Some(index) => {
                        let custom = result_store
                            .sets(&document)
                            .get(index)
                            .and_then(|entry| entry.title.clone());
                        tab_label(custom.as_deref(), index)
                    }
                    // 回执后存储里查不到（极端的关闭 / 清理竞态）：仍建页承接该 SetId，标题用缺省。
                    None => "结果".to_string(),
                }
            };

            let slot = match self.slots.open_result(title.clone()) {
                Ok(slot) => slot,
                Err(error) => {
                    tracing::warn!(?error, "结果页达到软上限，跳过新建 Dock 页");
                    continue;
                }
            };

            let host_weak = cx.entity().downgrade();
            let page_state = Self::build_page(
                self.store.clone(),
                slot,
                &title,
                host_weak,
                self.removed_slots.clone(),
                window,
                cx,
            );
            self.workspace
                .attach_page(slot, page_state.page.clone(), window, cx);
            self.pages.insert(slot, page_state);
            if let Some(page) = self.pages.get_mut(&slot) {
                page.set_id = Some(set_id);
            }
            let _ = self.slots.activate(slot);
        }
    }

    /// Dock 页签被切为活动页时由 [`ResultPagePanel::set_active`] 转发（只在成为活动页时）。
    ///
    /// 对齐三件事：槽位纯模型活动态、`ResultStore` 活动下标（按该页绑定的 `SetId` 翻译）、
    /// 面板投影。**不**反向调用 `WorkspaceDock::select_slot`——Dock 已把该页切到前台，
    /// 反向选页会在 Dock 事件分发中重入 `DockArea`。该页动作队列由下一帧 `render` 的
    /// `flush_actions` 按活动页统一 drain（Host 只 drain 活动页队列）。
    pub(crate) fn on_dock_page_activated(
        &mut self,
        slot: SlotId,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self.slots.activate(slot);

        // 切到「单元输出」辅助页时重投影一次（其数据来自 `Rc<RefCell<..>>` store，非 Entity 订阅）。
        if let Some(panel) = self.cells_pages.get(&slot) {
            panel.update(cx, |panel, panel_cx| panel.resync(panel_cx));
        }

        let document = self.document(cx);
        if let Some(set_id) = self.pages.get(&slot).and_then(|page| page.set_id) {
            let index = self
                .store
                .borrow()
                .store()
                .index_of_set_id(&document, set_id);
            if let Some(index) = index {
                self.store_mut().store_mut().select(&document, index);
            }
        }

        // 切页是视图导航：只重投影，不跑主键探测等落库副作用（探测归回执 / 动作事件路径）。
        self.resync_view(cx);
        cx.notify();
    }

    /// 消费 Dock 面板 `on_removed` 入队的槽位（真机点 ✕ / 关闭全部 / 布局重置），统一回收。
    ///
    /// 只在 `render` / `refresh` 开头调用：此时 Dock 事件栈已结束，可以安全 drop 页实体。
    /// 队列来自与 [`ResultPagePanel`] 共享的 `Rc<RefCell<..>>`，所以即便在 Host 更新闭包内
    /// 程序化 `remove_panel` 同步触发 `on_removed`，也只是写队列、不会重入 Host 实体。
    fn flush_removed_pages(&mut self, cx: &mut Context<Self>) {
        let removed = std::mem::take(&mut *self.removed_slots.borrow_mut());
        for slot in removed {
            self.destroy_page(slot, cx);
        }
    }

    /// 销毁一个结果页的 Host 侧全部状态（幂等）。
    ///
    /// 两种来源汇合于此：
    /// - Dock ✕：Dock 已自行摘除面板，这里只清 Dock 映射 / 槽位模型 / store / `pages`；
    /// - 程序化关闭（[`Self::close_page_programmatic`] / 旧 `CloseSet` 动作）：调用方先
    ///   `WorkspaceDock::remove_page` 让 Dock 摘除，再调本方法；`on_removed` 残留队列由下一次
    ///   [`Self::flush_removed_pages`] 幂等跳过。
    fn destroy_page(&mut self, slot: SlotId, cx: &mut Context<Self>) {
        // 取出活状态后，`page` 在本函数结束时 drop（含页适配器 / 面板 / 网格 / 订阅 / 队列）。
        let page = self.pages.remove(&slot);
        // 辅助页（日志 / 单元输出）：回收 Host 侧面板实体；文档级内核（OutputLog / CellOutputs）
        // 不在此删除（见字段注释）。
        self.log_pages.remove(&slot);
        self.cells_pages.remove(&slot);
        // Dock 映射：✕ 路径 Dock 不通知我们清 map；程序化路径 remove_page 已 unmap，forget 幂等。
        self.workspace.forget_slot(slot);
        // 槽位纯模型：关活动槽会自动选相邻；槽位已关（重复信号）则忽略 NotFound。
        let _ = self.slots.close(slot);
        // 数据按该页绑定的稳定 SetId 精确删除，不依赖可能已漂移的活动下标。
        if let Some(page) = &page
            && let Some(set_id) = page.set_id
        {
            let document = self.document(cx);
            // 先把下标取成 owned：`store.borrow()` 的 Ref 不能跨下面的 `store_mut()` 存活（E0502）。
            let index = self
                .store
                .borrow()
                .store()
                .index_of_set_id(&document, set_id);
            if let Some(index) = index {
                self.store_mut().store_mut().remove_set(&document, index);
            }
        }
    }

    /// 程序化关闭当前活动结果页（旧 `CloseSet` 动作 / 未来右键菜单 / 窗口测试入口）。
    ///
    /// 先让 Dock 摘除面板（其 `on_removed` 只写共享队列，不重入 Host），再同步销毁 Host 侧
    /// 状态，使动作分派返回后页数 / 存储立即一致；真机 ✕ 走队列 +
    /// [`Self::flush_removed_pages`] 的异步回收。
    pub fn close_active_result_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(slot) = self.slots.active_id() {
            self.close_page_programmatic(slot, window, cx);
        }
    }

    /// 按槽位程序化关闭：Dock 摘除 + 同步 Host 侧回收 + 重投影。
    pub(crate) fn close_page_programmatic(
        &mut self,
        slot: SlotId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(page) = self.pages.get(&slot).map(|page| page.page.clone()) {
            self.workspace.remove_page(slot, page, window, cx);
        }
        self.destroy_page(slot, cx);
        // 关光走空守卫清编辑器「有结果」位；仍有相邻页则投影到新活动页（slots.close 已选相邻）。
        self.resync(cx);
    }

    /// 测试辅助：模拟真机 Dock ✕ 已摘除面板后 `on_removed` 把活动槽写入共享队列。
    ///
    /// 随后调 [`Self::refresh`]（开头 flush）或等下一帧 `render` 完成回收；不经过真实 Dock
    /// 点击，因此只验证 Host 的队列消费与销毁逻辑。
    pub fn mark_active_page_removed_for_test(&self) {
        if let Some(slot) = self.slots.active_id() {
            let mut queue = self.removed_slots.borrow_mut();
            if !queue.contains(&slot) {
                queue.push(slot);
            }
        }
    }

    /// 事件 / 动作路径同步（回执、显式刷新、切结果集 / 钉住 / 关槽之后立刻重投影）。
    ///
    /// 与 [`Self::resync_view`] 的区别：本入口允许跑主键探测等「落库侧」副作用——探测的
    /// 权威时机是回执事件路径（见 `a_key_probe_backfills_the_row_key_and_unlocks_editing`）；
    /// 纯 Dock 切页只做视图导航，走 [`Self::resync_view`]，避免宿主挂载 / 首帧的首次激活
    /// 在显式刷新之前提前回填键列。
    pub fn resync(&mut self, cx: &mut Context<Self>) {
        self.resync_inner(cx, true);
    }

    /// Dock 切页后的纯视图投影：对齐活动槽 / 存储下标后重绘，**不**触发主键探测等落库副作用。
    pub(crate) fn resync_view(&mut self, cx: &mut Context<Self>) {
        self.resync_inner(cx, false);
    }

    fn resync_inner(&mut self, cx: &mut Context<Self>, run_probe: bool) {
        let document = self.document(cx);
        // 活动槽不是结果页（0 结果页，或活动页是日志等辅助页）：没有可投影的结果面板，
        // 只同步编辑器「有结果」位后返回。绝不能继续走 `active_page_mut()`——它按活动槽在
        // `pages` 里 expect，辅助页槽不在其中会 panic。关光后重跑的新页由 render / refresh
        // 的 materialize 装配，随后会再走一次 resync。
        let active_is_result = self.active_result_page_exists();
        if !active_is_result {
            let has_result = self
                .store
                .borrow()
                .store()
                .active(&document)
                .is_some();
            self.editor
                .update(cx, |view, view_cx| view.set_has_result(has_result, view_cx));
            cx.notify();
            return;
        }
        // 先把「当前槽位」写进提交钩子能读到的指针：钩子在 delegate 内部被调，拿不到 `App`。
        // 活动下标只用于编辑 / 探测等按 index 的既有访问；页与 SetId 的绑定由
        // `reconcile_after_record` / `on_dock_page_activated` 维护，这里不再无条件回填——
        // 否则用户切到旧结果页后，一次 resync 会把 store 的新活动 SetId 错绑到当前页。
        let active = self
            .store
            .borrow()
            .store()
            .active_index(&document)
            .unwrap_or(0);
        {
            let page = self.active_page_mut();
            *page.edit_target.borrow_mut() = Some((document.clone(), active));
        }
        // 行定位探测（M6a-3-6-3）：放在投影之前——探到了先回填存储，这一次投影就能
        // 看到「可编辑」；探不到（缓存未命中 / 表无主键 / 抽不出表）就是没有键，投影照旧只读。
        // 仅事件 / 动作路径（`run_probe=true`）执行；Dock 切页投影不重复探测。
        if run_probe {
            self.probe_row_key(&document, active);
        }
        let input = {
            let store = self.store.borrow();
            sync_input(&document, store.store(), &self.edit_inputs)
        };
        // 【取数在途】`sync_input` 是纯投影（它看不到执行通道），在途这一位只能由宿主补：
        // 两钮置灰与「取数中…」全靠它，早先这里恒为 false 就是「点了没反应」的根源之一。
        let input = ResultSyncInput {
            loading_more: self.fetching.borrow().contains(&document),
            ..input
        };
        self.panel().update(cx, |panel, cx| panel.sync(cx, input));
        // 谓词输入（§19.2）：`result.export` 的置灰依据是「有没有结果集」，而结果集只在
        // 本宿主的存储里——每次重投影顺手推一位，编辑器视图不留第二份真相。
        let has_result = self.store.borrow().store().active(&document).is_some();
        self.editor
            .update(cx, |view, view_cx| view.set_has_result(has_result, view_cx));
        // 【进入分析引擎】入口的开关跟着端口走：端口在本宿主构造后才接上（装配时序），
        // 所以每次重投影顺手推一位，网格右键菜单不多留一条点了只报错的项。
        let engine_ready = self.engine_table.is_some();
        self.main_grid().update(cx, |state, _cx| {
            state.delegate_mut().set_enter_engine_ready(engine_ready);
        });
        cx.notify();
    }

    /// 给活动槽位补探主键（只在事件路径被调：`resync` 内）。
    ///
    /// 一次探测的成本是一次哈希查表 + 一次词法 `FROM` 解析（端口实现读内存快照），
    /// 不做 I/O；缓存未命中时端口返回空、后台继续加载，下次事件路径再探即可。
    fn probe_row_key(&mut self, document: &DocumentId, active: usize) {
        let Some(probe) = self.key_probe.clone() else {
            return;
        };
        let target = {
            let store = self.store.borrow();
            store
                .store()
                .active(document)
                .filter(|entry| entry.key_columns.is_none())
                .map(|entry| (entry.sql.clone(), entry.connection.clone()))
        };
        let Some((sql, connection)) = target else {
            return;
        };
        let Some(keys) = probe_key_columns(&sql, connection.as_deref(), probe.as_ref()) else {
            return;
        };
        self.store_mut()
            .store_mut()
            .set_key_columns(document, active, Some(keys));
    }

    /// 当前活动文档（面板与存储共用一份 `DocumentId`）。
    pub fn document(&self, cx: &App) -> DocumentId {
        self.editor.read(cx).document_id().clone()
    }

    /// 上半的编辑器视图（Dock 钩子委托、网关读文本都经它；本实体不复制一份视图）。
    pub fn editor(&self) -> &Entity<EditorView> {
        &self.editor
    }

    /// 结果存储可变视图：分派表里「切结果集 / 钉住 / 关闭 / 重排 / 改名」直接改它。
    pub fn store_mut(&mut self) -> std::cell::RefMut<'_, EditorResultStore> {
        self.store.borrow_mut()
    }

    /// 结果区是否有内容（决定分栏第二个 panel 挂不挂：没内容时不占位）。
    ///
    /// 判据取活动页面板自己的 `has_content`（旧宿主同口径），不看存储——存储里可能有已清空的槽；
    /// 0 页空态 / 无活动页直接为 `false`（不能走 [`Self::panel`] 的 expect）。
    pub fn has_content(&self, cx: &App) -> bool {
        let Some(slot) = self.slots.active_id() else {
            return false;
        };
        let Some(page) = self.pages.get(&slot) else {
            return false;
        };
        page.panel.read(cx).has_content()
    }

    /// 已装配进内层 Dock 的结果页活状态数量（与 `WorkspaceSlots.result_count` 对应）。
    ///
    /// 供窗口级测试断言「回执对账 → 建页 / 复用页」，不触发任何投影或实体更新。
    pub fn result_page_count(&self) -> usize {
        self.pages.len()
    }

    /// 按结果集稳定 `SetId` 找当前活页槽位（供动作分派的 `CloseSet` 定位要摘除的 Dock 页）。
    pub(crate) fn slot_for_set_id(&self, set_id: SetId) -> Option<SlotId> {
        self.pages
            .iter()
            .find(|(_, page)| page.set_id == Some(set_id))
            .map(|(slot, _)| *slot)
    }

    /// 按 Dock 槽位找该页绑定结果集的当前存储下标（`SetId` 翻译，删除 / 重排后不漂移）。
    pub(crate) fn page_store_index(&self, slot: SlotId, cx: &App) -> Option<usize> {
        let document = self.document(cx);
        let set_id = self.pages.get(&slot).and_then(|page| page.set_id)?;
        self.store
            .borrow()
            .store()
            .index_of_set_id(&document, set_id)
    }

    /// 页签右键菜单的只读快照：钉住态与该页「分析 / 进入引擎」入口可用性。
    ///
    /// 菜单在 `ResultPagePanel::tab_context_menu` 构建时调用，只读取、不写状态；
    /// 网格可用性以该页自己的 `ResultPanel` 代理为准（每页一个活实体，不读活动页）。
    pub(crate) fn page_menu_state(
        &self,
        slot: SlotId,
        cx: &App,
    ) -> crate::editor_result_page::PageMenuState {
        let document = self.document(cx);
        let Some(page) = self.pages.get(&slot) else {
            return Default::default();
        };
        let set_id = page.set_id;
        let pinned = {
            let store = self.store.borrow();
            set_id
                .and_then(|id| store.store().index_of_set_id(&document, id))
                .is_some_and(|index| store.store().is_pinned(&document, index))
        };

        let panel = page.panel.read(cx);
        let grid = panel.grid().read(cx);
        let delegate = grid.delegate();
        crate::editor_result_page::PageMenuState {
            has_set: set_id.is_some(),
            pinned,
            can_analyze: delegate.analyze_result_set_available(),
            engine_ready: delegate.enter_engine_available(),
        }
    }

    /// 当前活动槽是否对应一个活的结果页。
    ///
    /// 0 页空态（首屏 / 全部关光）或活动页是日志等辅助页时返回 `false`；所有会经
    /// [`Self::panel`] / [`Self::active_page`] 取活动结果页的入口都应先过这道守卫。
    fn active_result_page_exists(&self) -> bool {
        self.slots
            .active_id()
            .is_some_and(|slot| self.pages.contains_key(&slot))
    }

    /// 当前活动结果页的活状态。
    ///
    /// 仅在确认存在活动页时调用：`render` / `refresh` 已在 `pages.is_empty()` 时走空态提前
    /// 返回，0 页空态的队列 drain 走 [`Self::drain_active_queue`] 空安全口，不能在空态调用本方法。
    fn active_page(&self) -> &ResultPageState {
        let slot = self
            .slots
            .active_id()
            .expect("活动结果槽必须存在（调用方须先过 0 页空态守卫）");
        self.pages.get(&slot).expect("活动结果页必须存在")
    }

    /// 当前活动结果页的可变活状态；调用前提同 [`Self::active_page`]。
    fn active_page_mut(&mut self) -> &mut ResultPageState {
        let slot = self
            .slots
            .active_id()
            .expect("活动结果槽必须存在（调用方须先过 0 页空态守卫）");
        self.pages.get_mut(&slot).expect("活动结果页必须存在")
    }

    /// 面板实体句柄（3-4b-2 接洞察页 / 筛选回填 / 导出时用）。
    pub fn panel(&self) -> &Entity<ResultPanel> {
        &self.active_page().panel
    }

    /// 动作队列句柄（测试里用来断言 drain 前后队列状态）。
    pub fn queue(&self) -> &ResultActionQueue {
        &self.active_page().queue
    }

    /// 取出当前活动页队列里的请求；0 页空态 / 活动槽无页时返回空 Vec（不 expect）。
    ///
    /// 供动作分派循环在「关闭最后一页」之后继续 drain 时使用：此时 `pages` 已空，
    /// 不能走 [`Self::queue`] 的活动页 expect。
    pub(crate) fn drain_active_queue(&mut self) -> Vec<ResultRequest> {
        let Some(slot) = self.slots.active_id() else {
            return Vec::new();
        };
        let Some(page) = self.pages.get_mut(&slot) else {
            return Vec::new();
        };
        page.queue.drain()
    }

    /// 两张网格句柄（主 / 分组）。
    pub fn grids(
        &self,
    ) -> (
        &Entity<TableState<ResultGridDelegate>>,
        &Entity<TableState<ResultGridDelegate>>,
    ) {
        let page = self.active_page();
        (&page.main_grid, &page.group_grid)
    }

    /// 主网格句柄（活动结果页）。
    pub(crate) fn main_grid(&self) -> &Entity<TableState<ResultGridDelegate>> {
        &self.active_page().main_grid
    }

    /// 分组网格句柄（活动结果页，口径同 [`Self::main_grid`]）。
    pub(crate) fn group_grid(&self) -> &Entity<TableState<ResultGridDelegate>> {
        &self.active_page().group_grid
    }

    /// 取出队列中的请求并交给统一分派表，返回未落地的执行类请求。
    ///
    /// 面板态、编辑器动作和执行通道都只在 `dispatch_requests` / `dispatch_one` 中维护一份
    /// 映射，避免在队列入口和分派表重复处理同一请求。
    pub fn drain_actions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<ResultRequest> {
        // 0 页空态下入口也可能被调用（如关光后同一帧的收尾），用空安全 drain。
        let requests = self.drain_active_queue();
        self.dispatch_requests(requests, window, cx)
    }

    /// 把一条面板请求投进队列（与面板自己 `queue.request` 等价）。
    ///
    /// 给外部驱动用：面板按钮在渲染里自然会 push，而 app 侧动作（工具栏 / 快捷键 / 测试）
    /// 需要一个「不假装点了面板」的正式入口。
    pub fn request(&self, request: ResultRequest, cx: &mut Context<Self>) {
        // 0 页 / 活动页是辅助页时没有结果队列可收，静默忽略（外部动作可能在关光同帧到达）。
        let Some(slot) = self.slots.active_id() else {
            return;
        };
        let Some(page) = self.pages.get(&slot) else {
            return;
        };
        page.queue.request(request, cx);
    }

    /// 分派本帧所有面板动作，并把仍未落地的执行类请求交给出口。
    ///
    /// 返回值 = **没有交出去**的请求（没装出口时原样回来）；正常装配下为空。
    /// `render` 也走这一条：一个出口有两条路径就会有一条先腐坏。
    pub fn flush_actions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<ResultRequest> {
        let leftover = self.drain_actions(window, cx);
        if leftover.is_empty() {
            return leftover;
        }
        let Some(sink) = self.exec_sink.clone() else {
            // 没装出口（单元测试 / 早期启动）：留痕并返回，让调用方看得见。
            return leftover;
        };
        // 面板事实在**宿主侧**读好再递出去：历史指针是面板态，出口拿不到面板实体；
        // 而且此刻宿主正持 `&mut self`，出口若自己来读就会重入。
        let pairs: Vec<(ResultRequest, PanelFacts)> = leftover
            .into_iter()
            .map(|request| {
                let facts = self.facts_for(&request, cx);
                (request, facts)
            })
            .collect();
        // 出口吃走 `pairs`，所以先把请求抄一份：回执与请求一一对应（出口按入参顺序回），
        // 靠它认哪一条是真提交出去的取数请求。
        let requests: Vec<ResultRequest> =
            pairs.iter().map(|(request, _)| request.clone()).collect();
        let replies = sink(pairs, window, cx);
        // 【取数在途】这一次真提交了几份取数：置位之后面板立刻置灰两钮并摆转圈，
        // 用户不再「点了像卡死、再点一次」——连点即多次全量重查，正是之前卡死的机械原因。
        let mut started_fetch = false;
        for (reply, request) in replies.into_iter().zip(requests) {
            match reply {
                // 回执里的面板回写由宿主落地（出口只交"要干什么"）。
                Reply::Submitted(writes) => {
                    if matches!(
                        request,
                        ResultRequest::FetchMore | ResultRequest::FetchAll
                    ) {
                        started_fetch = true;
                    }
                    for write in writes {
                        self.apply_write(write, cx);
                    }
                }
                Reply::Refused(reason) => self.apply_write(PanelWrite::Notice(reason), cx),
                // 其余三种已在出口侧留痕，宿主不重复动作。
                Reply::Unrouted | Reply::NoResult | Reply::Failed(_) => {}
            }
        }
        if started_fetch {
            let document = self.document(cx);
            self.fetching.borrow_mut().insert(document);
            // 不等回执：这一帧就要有反应（回执要等一次完整的库往返）。
            self.panel()
                .update(cx, |panel, cx| panel.set_fetching_more(true, cx));
        }
        Vec::new()
    }

    /// 回执落槽之后的收口（泵在通知循环里调，替代裸 `resync`）。
    ///
    /// 除了重投影，还要把「在途」这一位清掉：成功、失败、被取消都要清——一次执行错误
    /// 若不清，两钮会永久置灰（用户在界面上没有任何补救手段）。清位必须早于 `resync`，
    /// 否则这一轮投影仍是旧的「取数中」。
    ///
    /// `touched` 传给整个泵（可能一次影响多个文档：批量执行），**凡是落在其中的文档都清**
    /// ——不能只清"当前活动文档"：取数在 A、用户在回执落地前切到 B 时，只清当前文档会让
    /// A 的那一位永远留着（A 的两钮就此永久置灰，且没有任何交互能救回来）。
    pub fn on_envelope(&mut self, touched: &[DocumentId], cx: &mut Context<Self>) {
        {
            let mut fetching = self.fetching.borrow_mut();
            for document in touched {
                fetching.remove(document);
            }
        }
        // 回执已落入 store：先按最终 active_set_id 对账页集合（激活 / 认领 / 登记新建），
        // 再投影；登记的新页实体由随后的 render 装配。
        self.reconcile_after_record(cx);
        self.resync(cx);
        // 日志内核是 `Rc<RefCell>` 非 Entity：回执追加后显式通知已挂载的日志面板重绘。
        self.notify_dock_panels(cx);
        // 终态 / 流式回执到达：关闭状态栏下沿的执行进度条。
        // 单文档 SQL 只有终态信封会进 touched；连续提交的“先取消旧的再发新的”在后续刀次
        // 由网关 inflight 统一收口，这里先保证“点了有反馈、结束会消失”。
        self.editor
            .update(cx, |editor, cx| editor.set_executing(false, cx));
    }

    /// 出口要的面板事实（筛选文本 / 历史目标 / 历史某条 / 写回提交草稿）
    fn facts_for(&self, request: &ResultRequest, cx: &App) -> PanelFacts {
        let panel = self.panel().read(cx);
        PanelFacts {
            filter: panel.filter_text().to_string(),
            history: match request {
                ResultRequest::NavigateHistory(delta) => panel.history_target(*delta),
                _ => None,
            },
            history_at: match request {
                ResultRequest::NavigateHistoryTo(position) => panel.history_sql_at(*position),
                _ => None,
            },
            // 提交草稿在宿主侧算：条目 + 变更集 + 行定位依据都在存储/面板手里，
            // 出口拿不到面板实体（会 panic），也不该回手读宿主
            commit: match request {
                ResultRequest::CommitPending => Some(self.commit_draft(cx)),
                _ => None,
            },
            // 方言只有「下发筛选」用（那条要按方言挑 `CAST` 的文本类型）：
            // 别为一条不相关的请求去读连接记录（`load_entry` 是同步磁盘读）
            dialect: match request {
                ResultRequest::PushdownFilter { .. } => self.active_connection_dialect(cx),
                _ => None,
            },
            // 【K6b-3】分组页排序要知道"当前分组语句是哪一句"（分组结果不进槽位）
            group_sql: match request {
                ResultRequest::SortGrouping { .. } => panel.group_query().map(str::to_string),
                _ => None,
            },
        }
    }

    /// 活动结果所在连接的方言（下发筛选用：`CAST` 的文本类型按方言挑）
    ///
    /// 走导航侧的连接记录同步读（与 `editor_ports::connections::identity` 同一口径），
    /// 取不到就返回 `None`——翻译层据此如实回绝，而不是猜一个类型拼出一条跑不起来的语句。
    fn active_connection_dialect(&self, cx: &App) -> Option<String> {
        let document = self.document(cx);
        let store = self.store.borrow();
        let entry = store.store().active(&document)?;
        // 分析通道的语句跑在本地 DuckDB 上：CAST 目标必须按 DuckDB 挑（`TEXT`）——
        // 拿加速档那条源连接（MySQL / Oracle）的方言去拼，拼出来的语句是发给 DuckDB 的。
        if entry.channel != ExecChannel::Source {
            return Some("duckdb".to_string());
        }
        let connection = entry.connection.clone()?;
        let entry = workbench::services::nav_runtime::load_entry(&connection, None).ok()?;
        crate::editor_ports::connections::dialect_of(&entry.db_type).map(str::to_string)
    }

    /// 写回提交草稿（`CommitPending` 用）：宿主侧把「结果条目 + 变更集 + 行叠加层」拼成一批语句
    ///
    /// 每一步失败都带**具体原因**（没有活动结果集 / 没有待提交变更 / 没有定位键 /
    /// 抽不出来源表 / 键列不在结果列里），由 `plan` 原样翻成拒绝文案。
    fn commit_draft(&self, cx: &App) -> Result<CommitDraft, String> {
        // 【K8b】绑定口径按连接方言挑：PG 的占位符要带 `::text::<声明类型>`（文本参数
        // 直接绑强类型列会被服务端拒），其余方言原样 `?`。方言取不到就按 `?` 走。
        // 【K8d】标识符引用同理：MySQL 默认不把双引号当标识符引号（那是字符串），必须反引号。
        let dialect = self.active_connection_dialect(cx);
        let cast = match dialect.as_deref() {
            Some("postgres") => result_panel::changes::CastStyle::PgText,
            _ => result_panel::changes::CastStyle::None,
        };
        let quote = match dialect.as_deref() {
            Some("mysql") => result_panel::changes::QuoteStyle::Backtick,
            _ => result_panel::changes::QuoteStyle::Double,
        };
        let document = self.document(cx);
        let store = self.store.borrow();
        let store = store.store();
        let entry = store
            .active(&document)
            .ok_or_else(|| "这份文档没有结果集".to_string())?;
        let set_index = store
            .active_index(&document)
            .ok_or_else(|| "这份文档没有选中的结果集".to_string())?;
        build_commit(
            &document,
            set_index,
            entry,
            store.change_set(&document, set_index),
            store.local_rows(&document, set_index),
            cast,
            quote,
        )
    }

    /// 按回执改面板（状态栏 / 执行SQL 页签 / 历史位置）
    pub(crate) fn apply_write(&mut self, write: PanelWrite, cx: &mut Context<Self>) {
        match write {
            PanelWrite::Notice(text) => {
                self.panel().update(cx, |panel, cx| panel.set_notice(Some(text), cx));
            }
            PanelWrite::ExecSql(sql) => {
                self.panel().update(cx, |panel, cx| panel.set_exec_sql(Some(sql), cx));
            }
            PanelWrite::HistoryPos(position) => {
                self.panel().update(cx, |panel, cx| panel.set_history_pos(position, cx));
            }
        }
    }
}

/// Dock 两层 trait：宿主是**进 Dock 的那个面板**，表现全部委托给上半的编辑器视图。
///
/// 为什么不让 `EditorView` 留在 Dock 里、宿主另开一块：结果区必须和编辑器同处一个
/// 停靠面板（旧宿主 `EditorHostPanel` 就是上下分栏的一个面板）。分成两个并列 entity 后，
/// 分栏归谁、标签名取谁、激活时焦点给谁都会分叉，而 `v_resizable` 只能在同一个渲染树里拼。
///
/// 委托而不是重写：标签名、脏点槽、zoom 入口、内距都只有一个真相（`EditorView` 的
/// `ComponentPanel` 实现），这里照抄一份就会在下次改 chrome 时走偏。
impl EventEmitter<BasePanelEvent> for EditorResultHost {}

impl Focusable for EditorResultHost {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.read(cx).focus()
    }
}

impl BasePanel for EditorResultHost {
    /// 与 `EditorView` 同名：布局持久化按这个名字记，换名等于丢用户的分组结构
    /// （宿主接管 Dock 不能让已有布局在同一份磁盘文件上换一套键）。
    fn panel_name(&self) -> &'static str {
        "editor"
    }

    /// 仍恒可关闭：脏文档的「保存 / 不保存 / 取消」确认还归 M7，这里不做假承诺。
    fn closable(&self, cx: &App) -> bool {
        self.editor.read(cx).closable(cx)
    }

    /// 成为当前标签 → 焦点交给正文内核（不是结果面板：先能打字）
    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |view, cx| BasePanel::set_active(view, active, window, cx));
    }

    fn on_removed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |view, cx| BasePanel::on_removed(view, window, cx));
    }
}

impl ComponentPanel for EditorResultHost {
    /// Dock 标签 ✕：把关闭请求转发给工作台完整闸门（执行中 / 事务 / 脏文档，刀5）。
    ///
    /// 一律先返回 [`CloseRequest::Cancel`] 阻止 vendor 在本调用栈内直接移除面板；
    /// 实际关闭（含弹确认框）推迟到本次点击派发结束后，由工作台经网关 `unmount` 摘面板，
    /// 避免在面板实体的 `request_close` 借用栈内同步重入 `remove_panel` / 开对话框。
    /// 未装配关闭口（单元测试 / 早期启动）时退回 vendor 默认 `Proceed`。
    fn request_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::dock::CloseRequest {
        let Some(close_request) = self.close_request.clone() else {
            return gpui_kit::component::dock::CloseRequest::Proceed;
        };
        cx.defer_in(window, move |_host, window, cx| {
            close_request(window, cx);
        });
        gpui_kit::component::dock::CloseRequest::Cancel
    }

    fn tab_name(&self, cx: &App) -> Option<SharedString> {
        Some(SharedString::from(
            self.editor.read(cx).panel().title().to_string(),
        ))
    }

    /// 与 `EditorView` 同款：标签文字直接取面板快照（不委托 `update`——
    /// `impl IntoElement` 的返回不能借出被 `update` 借走的 `cx`）。
    fn title(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .text_sm()
            .child(self.editor.read(cx).panel().title().to_string())
    }

    fn tab_prefix(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.editor
            .update(cx, |view, cx| ComponentPanel::tab_prefix(view, window, cx))
    }

    /// 脏点已在 `tab_prefix`；自绘 ✕ 走保存确认（M7），与 `EditorView` 当前口径一致。
    fn title_suffix(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        None::<Div>
    }

    fn zoom_control(&self, cx: &App) -> Option<PanelControl> {
        self.editor.read(cx).zoom_control(cx)
    }

    fn inner_padding(&self, cx: &App) -> bool {
        self.editor.read(cx).inner_padding(cx)
    }
}

impl Render for EditorResultHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 0) 先回收 Dock 已摘除的页（真机 ✕ / 关闭全部的 `on_removed` 队列；程序化关闭通常已
        //    同步回收，这里对残留信号幂等再消费一次）。
        self.flush_removed_pages(cx);

        // 回执路径（`on_envelope`）没有 `Window`，新页实体延迟到这里装配；必须在
        // `flush_actions` / `active_page()` 访问之前完成，避免活动槽暂无页的中间态。
        let had_pending = !self.pending_new_set.is_empty();
        self.materialize_pending_pages(window, cx);
        if had_pending {
            // 新页已激活，立即投影一次，避免首帧空白网格。
            self.resync(cx);
        }
        // 失败路由在无 Window 的对账路径请求开日志页：这里有 Window，统一建页并激活。
        if self.pending_open_log {
            self.ensure_log_page(window, cx);
        }
        if self.pending_open_cells {
            self.ensure_cells_page(window, cx);
        }

        let font_size = cx.theme().font_size;
        let editor = self.editor.clone().into_any_element();

        let edit_area = div()
            .size_full()
            .min_h_0()
            .debug_selector(|| "editor-sql-code-area".to_string())
            .child(editor);

        // 0 结果页且无辅助页（结果页 / 日志页 / 单元输出页都被关光）：不 drain 按页动作队列、
        // 不挂内层 Dock、不渲染下半区，只保留编辑区；重跑产生新 pending 页后下一帧 materialize。
        // 若任一辅助页仍开着（pages 空但 log/cells_pages 非空），继续往下挂 Dock 显示辅助页。
        // 先 resync 一次清编辑器「有结果」位（空守卫只做这件事），与上方 had_pending 同口径。
        if self.pages.is_empty() && self.log_pages.is_empty() && self.cells_pages.is_empty() {
            self.resync(cx);
            return div()
                .flex()
                .flex_col()
                .size_full()
                .min_h_0()
                .child(div().flex_1().min_h_0().flex().flex_col().child(edit_area));
        }

        // 面板动作在 render 里 drain：其中几条要 `&mut Window`，而面板把请求压进的是
        // 无 `Window` 的队列（`ResultActionQueue::push`），只能在这里兑现。
        // 0 结果页（只剩日志辅助页）时没有结果队列，跳过以避开活动结果页访问器的 expect。
        let leftover = if self.pages.is_empty() {
            Vec::new()
        } else {
            self.flush_actions(window, cx)
        };
        if !leftover.is_empty() {
            // 没装执行出口（单元测试 / 早期启动）：留痕而不是静默丢弃。
            tracing::debug!(
                count = leftover.len(),
                "结果面板动作无处可交（宿主未装执行出口）"
            );
        }

        // 【S9c-2b】取数暂停卡：任务停在 `AwaitingInput`（撞传输预算）时不能在 render 里
        // 直接 `open_dialog`（渲染期间动对话框栈），defer 到本帧渲染之后再弹。
        if self.analysis_pause.is_some() && !self.pause_defer_queued {
            self.pause_defer_queued = true;
            cx.defer_in(window, |host, window, cx| {
                host.pause_defer_queued = false;
                if let Some(ask) = host.analysis_pause.take() {
                    host.open_pause_dialog(ask, window, cx);
                }
            });
        }

        let split = if self.result_area_visible(cx) {
            // 刀3a：下半由内层 DockArea 承载（结果页适配器转发 ResultPanel 渲染）。
            // 日志入口已迁到 Dock 页签行右端（各页面板的 toolbar_buttons），不再有独立工具条行。
            let dock_element = self.workspace.area().into_any_element();
            let height = self.height.clone();
            // 自持状态必须显式交给 group：交给它自建 `use_keyed_state` 就订不到 `Resized`
            //（见构造处注释）。clone 出来避免与后面的 `self` 借用相撞。
            let split_state = self.split_state.clone();
            let panel_height = font_size * height.get();
            v_resizable("editor-result-split")
                .with_state(&split_state)
                .child(resizable_panel().child(edit_area))
                .child(
                    resizable_panel()
                        .child(
                            div()
                                .size_full()
                                .min_h_0()
                                .v_flex()
                                .debug_selector(|| "editor-sql-result-area".to_string())
                                .child(div().flex_1().min_h_0().child(dock_element)),
                        )
                        .size(panel_height)
                        .size_range(font_size * RESULT_MIN_HEIGHT..font_size * RESULT_MAX_HEIGHT),
                )
                .on_resize(move |state, _window, cx| {
                    // 拖到哪记到哪：末位 panel 即结果区，换算回 rem 存字段
                    //（`Pixels` 的 `.0` 不可外读，`Pixels / f32` 直接得 f32，同旧宿主写法）。
                    if let Some(size) = state.read(cx).sizes().last().copied() {
                        height.set(size / font_size);
                    }
                })
                .into_any_element()
        } else {
            edit_area.into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(div().flex_1().min_h_0().flex().flex_col().child(split))
    }
}

/// 取数注意条：把 `FetchFacts` 翻成状态行说得出口的一句话（纯函数）
///
/// 为什么落在这个字段（`ResultStatus.truncated_hint`）：状态行中段只读位只认它，
/// 而它此前**写进去没人渲染**（`truncation_notice` / `fetch_more_hint` 在 `grid/` 里无调用点）。
/// 这里把两件事一起补齐：字段有值、状态行真显示。
///
/// 三种情形分开，不合并成"结果不完整"一句：
/// - 截断：说清**在哪一层停的**（服务端真上限 vs 客户端读到就停，代价差一个数量级）；
/// - 还有下一段：说清**跨页稳不稳**（`Moving` = 续取是新语句、可能漂移；`Stable` = 这一份
///   已经取完、根本没有下一页——K2 拔掉服务端游标后它不再表示"跨页有快照"）；
/// - 一次取完且没截断：没有注意条（不为"有提示"编一句）。
pub fn fetch_note(item: &result_panel::store::ResultEntry) -> Option<String> {
    use editor_model::result::{FetchConsistency, FetchLimit, FetchStop};

    let facts = item.fetch;
    if item.truncated {
        // 先看**为什么停**（行数闸门 / 内存闸门 / 页上限各自该给不同的下一步），
        // 看不出原因时才退回「停在哪一层」的说法。
        let why = match facts.stop {
            FetchStop::RowBudget => "取全部到行数上限（1,000,000 行）——加筛选条件或减少列".to_string(),
            FetchStop::ByteBudget => {
                "取全部到内存上限（约 256 MiB，估算）——该落盘或改用表档".to_string()
            }
            FetchStop::PageCap => "已取到本次页上限".to_string(),
            FetchStop::ServerLimit => "已达到服务端上限".to_string(),
            _ => match facts.limit {
                FetchLimit::ServerSide => "已达到服务端上限".to_string(),
                FetchLimit::ClientSideStop => {
                    "客户端读到上限就停（服务端可能已扫全表）".to_string()
                }
                FetchLimit::None => "驱动没有上限参数，只能全取".to_string(),
                FetchLimit::Unknown => "上限方式无法判定".to_string(),
            },
        };
        return Some(format!("结果不完整：{why}"));
    }
    if !item.has_more {
        return None;
    }
    match facts.consistency {
        FetchConsistency::Moving => Some("分页读取：跨页不是同一快照".to_string()),
        // K2 之后没有服务端游标了：`Stable` 只剩一种真实含义——这一份已经取完，没有"下一页"。
        // 原文案「服务端游标 · 跨页稳定」会让人以为跨页有快照保证，已不成立。
        FetchConsistency::Stable => Some("单次取完 · 无跨页".to_string()),
        FetchConsistency::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    use super::tab_label;

    #[test]
    fn tab_label_falls_back_to_one_based_index() {
        assert_eq!(tab_label(None, 0), "结果 1");
        assert_eq!(tab_label(Some(""), 2), "结果 3", "空白自定义名回退缺省标题");
    }

    #[test]
    fn tab_label_prefers_non_empty_custom_title() {
        assert_eq!(tab_label(Some("月度汇总"), 0), "月度汇总");
    }
}
