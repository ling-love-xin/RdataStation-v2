// 责任: 非 SQL 文档的执行输出宿主（M6a-3-4a 基础档）——把编辑器与「这次跑出了什么」上下分栏挂在一起：
//       表格 / 失败（已进结果槽）走只读网格或错误卡；流 / 富输出 / 提示 / 取消走一张文本卡。
//       分析模式（`Shape::Cells`）同一宿主走「逐格卡片栈」档（刀 D-3b）：一格一张卡，按格号排。
//
// 边界（矩阵 §0 三档口径 + 用户 2026-11-29 指令）：
//   - **只有 SQL 单篇走完整档**（`EditorResultHost`：标签条 / 工具栏 / 重查 / 分析 / 导出）；
//     本视图是非 SQL 文档的基础档，不复制那套面板，也就没有那些动作可点；
//   - 非结果集表格只要「读 / 排序 / 筛选」：读 = 只读网格（可滚、可选中、可拖列宽），
//     网格本身不许写回 / 不许编辑（`set_editable(false)`）；排序与筛选 = 列头菜单两条入口
//     （`set_sort_down_hook` / `set_column_filter_hook`），落点都是**本地**：`apply_sort`
//     重排视图行序、`set_column_filter` 按列过滤视图行，不碰数据、不发起执行
//     （非结果集表格没有源库可重查，SQL 完整档的重查不在这里）；
//   - 输出**不常驻占位**：没跑过 / 没内容时下半栏不挂，编辑器独占整块（与 SQL 结果区同口径）；
//   - 卡片正文的展示口径统一取 `editor_ui::notebook::render_output`（流保留最后 N 行、
//     富输出只给 MIME + 占位、错误带 `[错误]` 前缀）——展示模型只有一份，不在这里重写；
//     **逐格卡片栈也用同一份**（每格正文 = `render_output(该格 Outcome)`，跑着的格用已到的流）；
//   - 逐格档的真相在 `CellOutputs`（泵写），本视图只做投影：`resync` 读一次拍成 `CellCard` 列表，
//     `render` 只摆快照——与单卡档同一条纪律；
//   - Dock 的两层 trait 全部委托给上半的 `EditorView`（标签名 / 脏点 / 焦点 / 内距只有一个真相），
//     与 `EditorResultHost` 同构。
//
// 为什么做成"同一宿主的第二档"而不是新宿主（文档 §4.4 的 A1 vs A2）：
//   第一铁律「不许开第二条实现」——新宿主要把下面这一整套 Dock 两层 trait（标签名 / 焦点 /
//   内距 / 缩放 / 关闭）再抄一遍，还要给网关加第三张宿主登记表（`panels` / `outputs` / 新表），
//   而"一份文档只挂一个宿主"这条不变式要靠三张表互相摘干净才能维持。第二档只多一条分支。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use editor_model::result::{Outcome, ResultKind, Stream, StreamChunk};
use editor_ui::notebook::{render_output, OutputLines};
use editor_ui::panel::{EditorView, EditorViewEvent};
use gpui_kit::base::dock::{Panel as BasePanel, PanelEvent as BasePanelEvent};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::accordion::Accordion;
use gpui_kit::component::dock::{Panel as ComponentPanel, PanelControl};
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use result_panel::grid::{new_table_state, ResultGridDelegate};
use result_panel::ui::{RESULT_MAX_HEIGHT, RESULT_MIN_HEIGHT, RESULT_PANE_HEIGHT};

use crate::editor_cell_outputs::{CellOutput, CellOutputs, CellState};
use crate::editor_result_store::{EditorResultStore, Latest};

/// 默认输出区高度（rem，沿用结果区口径：整数 × `font_size`）
const DEFAULT_OUTPUT_HEIGHT_REM: f32 = RESULT_PANE_HEIGHT;

/// 一次投影出来的展示快照（`render` 只画它，不现读存储）
///
/// 为什么留快照而不是 render 时读存储：`render` 纯读是硬约束，而"该画网格还是卡片"
/// 要先读一次 `Latest` 才能定；把它落在事件路径（`resync`）里，渲染就只剩组装。
#[derive(Debug, Default, Clone, PartialEq)]
pub struct OutputSnapshot {
    /// 当前样子是网格（表格进过结果槽且是最新一条）
    pub has_table: bool,
    /// 卡片正文（流 / 富输出 / 提示 / 取消 / 失败）；网格档为 `None`
    pub lines: Option<OutputLines>,
    /// 形态标签（卡片顶栏取它）
    pub kind: Option<ResultKind>,
    /// 状态行（`Outcome::summary` + 耗时；表格是"行 × 列"）
    pub note: String,
    /// 失败档（卡片按 danger 色调画）
    pub failed: bool,
}

impl OutputSnapshot {
    /// 有没有东西可显示（决定下半栏挂不挂）
    pub fn has_content(&self) -> bool {
        self.has_table
            || self
                .lines
                .as_ref()
                .map(|lines| !lines.is_empty())
                .unwrap_or(false)
    }
}

/// 逐格卡片栈里的一张卡（`render` 只摆这份投影）
///
/// 与 `CellOutput` 的分工：`CellOutput` 是存储（含信封 / 指纹，给重扫与陈旧判定用），
/// `CellCard` 是**这一帧要画的字**（标题行 + 正文行 + 三个徽标位）。渲染期不读存储。
#[derive(Debug, Clone, PartialEq)]
pub struct CellCard {
    pub index: usize,
    /// 执行句柄（折叠态的键：格号会随上方插入分隔行位移，句柄不会）
    pub cell: String,
    /// 标题行（`第 3 格 · 完成 · 120 ms`）
    pub header: String,
    /// 正文（跑着的格 = 已到的流；跑完 = `render_output(Outcome)`）
    pub lines: Option<OutputLines>,
    pub failed: bool,
    pub running: bool,
    /// 格内容在跑完之后变过
    pub stale: bool,
}

impl CellCard {
    /// 由一条格存储投影出一张卡
    fn of(cell: &CellOutput) -> Self {
        // `In [n]` 摆在最前：这是这一格"第几次执行"的身份，比格号更能对上脑里的印象
        // （插一行 `# %%` 格号就整体位移，序号不会）。
        let mut header = match cell.in_n() {
            Some(n) => format!("In [{n}] · 第 {} 格", cell.index + 1),
            None => format!("第 {} 格", cell.index + 1),
        };
        let (failed, running, stale) = match &cell.state {
            CellState::Running => {
                header.push_str(" · 执行中");
                (false, true, false)
            }
            CellState::Done { elapsed_ms, .. } => {
                header.push_str(" · 完成");
                if let Some(ms) = elapsed_ms {
                    header.push_str(&format!(" · {ms} ms"));
                }
                (false, false, false)
            }
            CellState::Failed(_) => {
                header.push_str(" · 失败");
                (true, false, false)
            }
            CellState::Cancelled => {
                header.push_str(" · 已取消");
                (false, false, false)
            }
            CellState::Stale => {
                header.push_str(" · 内容已变（输出为旧结果）");
                (false, false, true)
            }
        };
        // 跑着：正文是已到的流（stderr 与 stdout 在账里已拼成一段，按普通文本摆）
        // 跑完：正文取终态信封的展示口径（表格截前 N 行 / 富输出只给 MIME + 占位）
        let lines = if running {
            (!cell.stream.is_empty()).then(|| {
                render_output(&Outcome::Stream(vec![StreamChunk::new(
                    Stream::Stdout,
                    cell.stream.clone(),
                )]))
            })
        } else {
            cell.outcome.as_ref().map(render_output)
        };
        Self {
            index: cell.index,
            cell: cell.cell.clone(),
            header,
            lines,
            failed,
            running,
            stale,
        }
    }
}

/// 非 SQL 文档的上下组合（编辑器 + 输出区）
pub struct EditorOutputHost {
    pub(crate) editor: Entity<EditorView>,
    /// 结果存储（与回执泵共用一份；本实体只读投影）
    pub(crate) store: Rc<RefCell<EditorResultStore>>,
    /// 只读网格（`TableState` 只能由宿主建：面板拿不到 `Window`）
    pub(crate) grid: Entity<TableState<ResultGridDelegate>>,
    /// 输出区高度（rem）：拖到哪记到哪（内存档，会话落盘属缺口 3）
    pub(crate) height: Rc<Cell<f32>>,
    /// 事件路径算好的展示快照
    pub(crate) snapshot: OutputSnapshot,
    /// 逐格档：`Some` = 这份文档是分析模式（`Shape::Cells`），下半栏画卡片栈而不是单卡
    ///
    /// 真相在 `CellOutputs`（泵写）；本宿主只读投影。`None` = 单卡 / 网格档（原行为不变）。
    pub(crate) cells: Option<Rc<RefCell<CellOutputs>>>,
    /// 逐格档的投影（`resync` 拍一次；`render` 只摆）
    pub(crate) cards: Vec<CellCard>,
    /// 逐格档的折叠态（键 = 执行句柄；空 = 全展开，新到的卡默认展开）
    ///
    /// 用句柄不用格号：上面插一行分隔行，格号整体位移，而用户折叠的是"这一格的输出"。
    pub(crate) collapsed: std::collections::HashSet<String>,
    /// 编辑器事件订阅（仅持有；正文改了要重扫格账判陈旧，见 `rescan_cells`）
    _editor_sub: Subscription,
}

impl EditorOutputHost {
    /// 组装输出宿主：一张只读网格 + 一份空快照（没跑过就不占分栏）。
    pub fn new(
        editor: Entity<EditorView>,
        store: Rc<RefCell<EditorResultStore>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let grid = new_table_state(ResultGridDelegate::empty("执行后在此显示输出"), window, cx);
        // 只读档的列头菜单两条入口回写到本宿主，落点是**本地**重排 / 本地过滤。
        // 用 `WeakEntity` 而不是 `Entity`：宿主持有网格、网格的钩子再强引用宿主会成环
        // （与 `ExecPump::register_plain` 同一理由）。
        let weak = cx.entity().downgrade();
        grid.update(cx, |state, cx| {
            // 只读档：不接编辑 / 取段 / 洞察（它们归完整档的 SQL 结果区）
            state.delegate_mut().set_editable(false);
            state.delegate_mut().set_has_more(false);
            state.delegate_mut().set_insight_available(false);
            // 列头菜单「按「X」升 / 降序」：本地重排视图行序
            let sort_target = weak.clone();
            state
                .delegate_mut()
                .set_sort_down_hook(Rc::new(move |column, descending, app| {
                    if let Some(host) = sort_target.upgrade() {
                        host.update(app, |host, cx| host.sort_by_column(column, descending, cx));
                    }
                }));
            // 列头菜单「按值筛选此列 / 清除」：本地按列过滤视图行
            let filter_target = weak.clone();
            state
                .delegate_mut()
                .set_column_filter_hook(Rc::new(move |column, value, app| {
                    if let Some(host) = filter_target.upgrade() {
                        host.update(app, |host, cx| host.filter_column(column, value, cx));
                    }
                }));
            state.refresh(cx);
        });
        // 正文变更 → 重扫格账判陈旧（`StatusChanged` 是编辑器事件里唯一带"用户改了正文"
        // 的那一条；游标移动不发它）。必须 defer：此刻编辑器正在派发自己的事件、被可变借用，
        // 当场读它的正文会 panic
        let _editor_sub = cx.subscribe_in(
            &editor,
            window,
            |host, _editor, event: &EditorViewEvent, window, cx| {
                if !matches!(event, EditorViewEvent::StatusChanged) || host.cells.is_none() {
                    return;
                }
                cx.defer_in(window, |host, _window, cx| host.rescan_cells(cx));
            },
        );
        Self {
            editor,
            store,
            grid,
            height: Rc::new(Cell::new(DEFAULT_OUTPUT_HEIGHT_REM)),
            snapshot: OutputSnapshot::default(),
            cells: None,
            cards: Vec::new(),
            collapsed: std::collections::HashSet::new(),
            _editor_sub,
        }
    }

    /// 切到**逐格卡片栈**档（分析模式文档；`CellOutputs` 与回执泵共用一份）
    ///
    /// 为什么是装配期一次定档而不是每次渲染问形态：形态是文档属性（`Shape::Cells`），
    /// 换形态等于换文档规格（重开），宿主不必在渲染期再判一次。
    pub fn with_cells(mut self, cells: Rc<RefCell<CellOutputs>>) -> Self {
        self.cells = Some(cells);
        self
    }

    /// 逐格档的当前投影（测试读口）
    pub fn cards(&self) -> &[CellCard] {
        &self.cards
    }

    /// 折叠态回写口（`Accordion::on_toggle_click` 把**展开的**下标送进来）
    ///
    /// 反过来记"折叠了谁"：新到一张卡时它不在 `open` 里也不进 `collapsed`，默认展开——
    /// 刚跑完的输出不该被上一次的折叠动作埋掉。下标按当前位置对句柄，位置变了（插分隔行）
    /// 也只错一帧，下一帧用户再点就对齐。
    pub fn set_open_cells(&mut self, open: &[usize], cx: &mut Context<Self>) {
        let mut next = std::collections::HashSet::new();
        for (ix, card) in self.cards.iter().enumerate() {
            if !open.contains(&ix) {
                next.insert(card.cell.clone());
            }
        }
        if self.collapsed != next {
            self.collapsed = next;
            cx.notify();
        }
    }

    /// 某张卡是否展开（测试读口）
    pub fn is_open(&self, cell: &str) -> bool {
        !self.collapsed.contains(cell)
    }

    /// 是不是逐格档
    pub fn is_cells(&self) -> bool {
        self.cells.is_some()
    }

    /// 有没有东西可显示（决定下半栏挂不挂；逐格档看卡片栈空不空）
    fn has_content(&self) -> bool {
        if self.cells.is_some() {
            return !self.cards.is_empty();
        }
        self.snapshot.has_content()
    }

    /// 事件路径的同步入口：重算快照（回执落进存储之后由泵调）。
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resync(cx);
        window.refresh();
    }

    /// 重扫格账：正文变了的卡标陈旧、格没了的卡删掉（正文事件的后一拍）
    ///
    /// 切格与指纹都不在本视图算：整篇文本交给 `CellOutputs::rescan`，判据只有一份
    /// （`cell_scan` + 指纹）。变了才重投影——没变时连 `cx.notify()` 都不发，避免每敲一个字
    /// 就让下半栏重排一次。
    pub fn rescan_cells(&mut self, cx: &mut Context<Self>) {
        let Some(cells) = self.cells.clone() else {
            return;
        };
        let (document, text) = {
            let editor = self.editor.read(cx);
            (editor.document_id().clone(), editor.text(cx))
        };
        if !cells.borrow_mut().rescan(&document, &text).touched() {
            return;
        }
        self.resync(cx);
    }

    /// 无 `Window` 版同步（泵的通知路径 / 测试驱动用）。
    pub fn resync(&mut self, cx: &mut Context<Self>) {
        let document = self.editor.read(cx).document_id().clone();
        // 逐格档：真相在格账里，投影成卡片就收工（不看文档单槽——那里只留"最近一条"，多格会被压成一张）
        if let Some(cells) = self.cells.as_ref() {
            let (cards, running, run) = {
                let ledger = cells.borrow();
                let cards: Vec<CellCard> = ledger
                    .cells(&document)
                    .into_iter()
                    .map(CellCard::of)
                    .collect();
                (
                    cards,
                    ledger.running(&document),
                    ledger.run(&document),
                )
            };
            self.cards = cards;
            // 状态栏「第 N 格执行中」：判据在格账，编辑器只负责显示——所以每拍都推一次
            // （推过去内部会比对，没变不重绘）
            self.editor
                .update(cx, |view, cx| view.set_cells_running(running, cx));
            // 「全部运行」进度同一条通道：网关写账、本视图每拍搬一次，状态栏只摆字
            let run = run.map(|run| editor_ui::panel::CellsRun {
                done: run.done,
                total: run.total,
                stopped: run.stopped,
            });
            self.editor.update(cx, |view, cx| view.set_cells_run(run, cx));
            cx.notify();
            return;
        }
        let (latest, grid_payload, error_text, captured) = {
            let guard = self.store.borrow();
            let latest = guard.latest(&document);
            let entry = guard.active(&document);
            // 只有"最新是表格"才看结果槽：之后又来了一条提示，网格就不该再露头
            let grid_payload = match latest {
                Some(Latest::Table) => entry.filter(|entry| entry.has_grid()).map(|entry| {
                    (
                        entry.columns.clone(),
                        entry.source().clone(),
                        entry.column_types.clone(),
                    )
                }),
                _ => None,
            };
            let error_text = match latest {
                Some(Latest::Table) => entry.and_then(|entry| entry.error.clone()),
                _ => None,
            };
            let captured = match latest {
                Some(Latest::Card) => guard.output(&document).cloned(),
                _ => None,
            };
            (latest, grid_payload, error_text, captured)
        };

        let snapshot = match (latest, grid_payload, error_text, captured) {
            (Some(Latest::Table), Some((columns, source, types)), _, _) => {
                let note = format!("{} 行 × {} 列", source.len(), columns.len());
                self.grid.update(cx, |state, cx| {
                    match source {
                        result_panel::store::RowSource::Memory(rows) => {
                            state.delegate_mut().set_data(columns, rows)
                        }
                        spill => state.delegate_mut().set_source(spill, columns),
                    }
                    state.delegate_mut().set_column_types(types);
                    state.delegate_mut().set_editable(false);
                    state.refresh(cx);
                });
                OutputSnapshot {
                    has_table: true,
                    lines: None,
                    kind: Some(ResultKind::Table),
                    note,
                    failed: false,
                }
            }
            // 失败进槽但网格为空（`entry_of` 的失败档）：错误正文画成卡片，不给空网格
            (Some(Latest::Table), None, Some(error), _) => {
                self.clear_grid(cx, "没有可显示的输出");
                OutputSnapshot {
                    has_table: false,
                    lines: Some(render_output(&Outcome::Error(error))),
                    kind: Some(ResultKind::Error),
                    note: "执行失败".to_string(),
                    failed: true,
                }
            }
            (Some(Latest::Card), _, _, Some(captured)) => {
                self.clear_grid(cx, "没有可显示的输出");
                let kind = captured.kind();
                OutputSnapshot {
                    has_table: false,
                    lines: Some(render_output(&captured.outcome)),
                    kind: Some(kind),
                    note: captured.note(),
                    failed: kind == ResultKind::Error,
                }
            }
            _ => {
                self.clear_grid(cx, "执行后在此显示输出");
                OutputSnapshot::default()
            }
        };
        self.snapshot = snapshot;
        cx.notify();
    }

    /// 当前快照（测试读口）
    pub fn snapshot(&self) -> &OutputSnapshot {
        &self.snapshot
    }

    /// 网格实体（测试断言列 / 行数与只读位）
    pub fn grid(&self) -> &Entity<TableState<ResultGridDelegate>> {
        &self.grid
    }

    /// 上半的编辑器视图（Dock 钩子委托、网关读文本都经它）
    pub fn editor(&self) -> &Entity<EditorView> {
        &self.editor
    }

    /// 列头菜单「按「X」升序 / 降序」的落点：本地重排视图行序
    ///
    /// 钩子闭包与本方法同源（`set_sort_down_hook` 里调的就是这里），所以集成测试可以直接
    /// 调它，不必在 headless 里点菜单。列名按**数据列序**（`delegate.columns()`）查下标；
    /// 重复列名取第一个——列头菜单只带名字，与真值 `OrderByAttributeAction` 用
    /// `attribute.getName()` 同口径。只改视图行序，不动数据、不发起任何执行。
    pub fn sort_by_column(&mut self, column_name: &str, descending: bool, cx: &mut Context<Self>) {
        let column_name = column_name.to_string();
        self.grid.update(cx, |state, cx| {
            let column = state
                .delegate()
                .columns()
                .iter()
                .position(|name| name == &column_name);
            if let Some(column) = column {
                state.delegate_mut().apply_sort(Some((column, descending)));
            }
            state.refresh(cx);
        });
    }

    /// 列头菜单「按值筛选此列 / 清除」的落点：本地按列过滤视图行
    ///
    /// `value` 为空 = 清除（列头菜单「清除」项传空串，与面板端约定一致）。筛选是
    /// **包含匹配**（`delegate.set_column_filter` → `rebuild_view_rows`），与全局筛选词、
    /// 查找栏三层叠加取交集；不动数据。
    pub fn filter_column(&mut self, column: usize, value: &str, cx: &mut Context<Self>) {
        let filter = (!value.is_empty()).then(|| (column, value.to_string()));
        self.grid.update(cx, |state, cx| {
            state.delegate_mut().set_column_filter(filter);
            state.refresh(cx);
        });
    }

    fn clear_grid(&self, cx: &mut Context<Self>, hint: &str) {
        self.grid.update(cx, |state, cx| {
            state.delegate_mut().clear(hint);
            state.refresh(cx);
        });
    }

    /// 逐格卡片栈：一格一张卡（卡头可折叠 + 正文），整栈可滚
    ///
    /// 折叠走原生 `Accordion`（`multiple(true)`：多格可同时摊开）：卡头 = item 标题、
    /// 正文 = item 内容，chevron / 展开动画 / `accordion` 底色都是组件的，不手搓。
    /// 折叠态由 `Accordion` 的 `on_toggle_click` 回写到 `collapsed`（键 = 执行句柄），
    /// 重绘后再按 `collapsed` 反向喂 `.open(..)`——状态只有一个真相。
    ///
    /// 点卡头跳格（文档 §4.4）不在本刀：`Accordion` 的整条卡头就是折叠开关，同一块区域
    /// 再挂"跳格"会让一次点击同时做两件事（或要另起一个不经过 accordion 的自制卡头），
    /// 那属于交互口径决策，留给用户拍板。
    fn card_stack(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let muted = colors.muted_foreground;
        let danger = colors.danger;
        let mono = cx.theme().mono_font_family.clone();
        let mono_size = cx.theme().mono_font_size;
        let entity = cx.entity().downgrade();

        let mut accordion = Accordion::new("editor-cell-cards")
            .multiple(true)
            .bordered(true)
            .on_toggle_click(move |open, _window, app| {
                if let Some(host) = entity.upgrade() {
                    host.update(app, |host, cx| host.set_open_cells(open, cx));
                }
            });

        for card in &self.cards {
            let open = !self.collapsed.contains(&card.cell);
            let tone = if card.failed {
                danger
            } else {
                colors.foreground
            };
            let header_tone = if card.failed {
                danger
            } else if card.running {
                colors.foreground
            } else {
                muted
            };
            let header = div()
                .h_flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(header_tone)
                .child(card.header.clone())
                .children(card.stale.then(|| {
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("· 旧结果")
                }));
            let body = match &card.lines {
                Some(lines) if !lines.is_empty() => div()
                    .v_flex()
                    .children(lines.lines().iter().map(|line| div().child(line.clone())))
                    .into_any_element(),
                Some(_) => div().child("（无输出）").into_any_element(),
                None => div().child("（等待输出…）").into_any_element(),
            };
            let mono = mono.clone();
            accordion = accordion.item(move |item| {
                item.title(header)
                    .open(open)
                    .child(
                        div()
                            .font_family(mono)
                            .text_size(mono_size)
                            .text_color(tone)
                            .child(body),
                    )
            });
        }

        div()
            .size_full()
            .min_h_0()
            .debug_selector(|| "editor-cell-cards".to_string())
            .overflow_y_scrollbar()
            .child(div().v_flex().gap_2().p_2().child(accordion))
    }

    /// 卡片正文：状态行 + 等宽文本（逐行一棵 div，避开换行语义的差异）
    fn card(&self, cx: &App) -> impl IntoElement {
        let colors = cx.theme().colors;
        let muted = colors.muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let mono_size = cx.theme().mono_font_size;
        let tone = if self.snapshot.failed {
            colors.danger
        } else {
            colors.foreground
        };
        let label = self
            .snapshot
            .kind
            .map(|kind| kind.label().to_string())
            .unwrap_or_default();
        let header = if self.snapshot.note.is_empty() {
            label
        } else if label.is_empty() {
            self.snapshot.note.clone()
        } else {
            format!("{label} · {}", self.snapshot.note)
        };
        let body = match &self.snapshot.lines {
            Some(lines) if !lines.is_empty() => div()
                .v_flex()
                .children(lines.lines().iter().map(|line| div().child(line.clone())))
                .into_any_element(),
            _ => div().child("（无输出）".to_string()).into_any_element(),
        };

        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .pt_1()
                    .text_xs()
                    .text_color(muted)
                    .child(header),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .pb_2()
                    .overflow_y_scrollbar()
                    .font_family(mono)
                    .text_size(mono_size)
                    .text_color(tone)
                    .child(body),
            )
    }
}

/// Dock 两层 trait：与 `EditorResultHost` 同构，表现全部委托给上半的编辑器视图。
impl EventEmitter<BasePanelEvent> for EditorOutputHost {}

impl Focusable for EditorOutputHost {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.read(cx).focus()
    }
}

impl BasePanel for EditorOutputHost {
    /// 与 `EditorView` / `EditorResultHost` 同名：布局持久化按这个名字记
    fn panel_name(&self) -> &'static str {
        "editor"
    }

    fn closable(&self, cx: &App) -> bool {
        self.editor.read(cx).closable(cx)
    }

    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |view, cx| BasePanel::set_active(view, active, window, cx));
    }

    fn on_removed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |view, cx| BasePanel::on_removed(view, window, cx));
    }
}

impl ComponentPanel for EditorOutputHost {
    fn tab_name(&self, cx: &App) -> Option<SharedString> {
        Some(SharedString::from(
            self.editor.read(cx).panel().title().to_string(),
        ))
    }

    fn title(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .text_sm()
            .child(self.editor.read(cx).panel().title().to_string())
    }

    fn tab_prefix(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.editor
            .update(cx, |view, cx| ComponentPanel::tab_prefix(view, window, cx))
    }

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

impl Render for EditorOutputHost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font_size = cx.theme().font_size;
        let editor = self.editor.clone().into_any_element();
        let edit_area = div()
            .size_full()
            .min_h_0()
            .debug_selector(|| "editor-output-code-area".to_string())
            .child(editor);

        let split = if self.has_content() {
            let height = Rc::clone(&self.height);
            let output_height = font_size * height.get();
            let lower = if self.is_cells() {
                div()
                    .size_full()
                    .min_h_0()
                    .child(self.card_stack(cx))
                    .into_any_element()
            } else if self.snapshot.has_table {
                div()
                    .size_full()
                    .min_h_0()
                    .debug_selector(|| "editor-output-table".to_string())
                    .child(DataTable::new(&self.grid).stripe(true))
                    .into_any_element()
            } else {
                div()
                    .size_full()
                    .min_h_0()
                    .debug_selector(|| "editor-output-card".to_string())
                    .child(self.card(cx))
                    .into_any_element()
            };
            v_resizable("editor-output-split")
                .child(resizable_panel().child(edit_area))
                .child(
                    resizable_panel()
                        .child(lower)
                        .size(output_height)
                        .size_range(font_size * RESULT_MIN_HEIGHT..font_size * RESULT_MAX_HEIGHT),
                )
                .on_resize(move |state, _window, cx| {
                    // 末位 panel 即输出区，换算回 rem 存字段（同 `EditorResultHost` 写法）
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
