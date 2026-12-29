//! 责任: 刀 4c 内层 Dock「单元输出」辅助页适配器——承接原 `EditorOutputHost` 的全部输出内核：
//!       ① 非 SQL 只读表格网格（轻量 `DataTable`，**不提供本地排序 / 筛选 / 过滤**）；
//!       ② 结构化单次输出卡（流 / 富 MIME / 提示 / 取消 / 失败，带耗时）；
//!       ③ 分析模式 `Shape::Cells` 的逐格卡片栈（`CellCard` + 原生 `Accordion`）。
//!
//! 边界:
//! - 本面板是 `EditorResultHost` 内层 Dock 的一个页签（`AuxKind::Cells`，页签名「单元输出」），
//!   **不再是独立 Host**：不渲染编辑器、不持有分栏拖拽壳；编辑器实体仅用于读文档 / 正文与
//!   推送 cells 状态栏进度；
//! - 真相分三处：表格数据在 `EditorResultStore` 的结果槽（`ResultStore`），结构化回执与最近形态在
//!   文档级 `OutputLog`（`receipt` / `kind`），cells 逐格账在 `CellOutputs`（泵写）；本面板只投影；
//! - 关闭页签只释放本面板实体与订阅，内核（`OutputLog` / `ResultStore` / `CellOutputs`）保留，
//!   工具条 / 回执再开时由 Host 经 `ensure_aux(AuxKind::Cells)` 分配新 `SlotId` 重挂；
//! - 与 [`crate::editor_output_log_panel::OutputLogPanel`] 同构：只做 dock 契约与渲染，
//!   槽位 / 回收 / 自动路由归 `EditorResultHost`。

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use editor_model::ids::DocumentId;
use editor_model::result::{Outcome, ResultKind, Stream, StreamChunk};
use editor_ui::notebook::{OutputLines, render_output};
use editor_ui::panel::EditorView;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::accordion::Accordion;
use gpui_kit::component::button::Button;
use gpui_kit::component::dock::{BasePanel, Panel as DockPanel, PanelEvent};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::*;
use result_panel::grid::{ResultGridDelegate, new_table_state};
use result_panel::store::RowSource;

use crate::editor_cell_outputs::{CellOutput, CellOutputs, CellState};
use crate::editor_result_store::EditorResultStore;
use crate::editor_result_view::EditorResultHost;
use crate::editor_workspace::SlotId;

/// 一次投影出来的展示快照（`render` 只画它，不现读存储）。
#[derive(Debug, Default, Clone, PartialEq)]
pub struct OutputSnapshot {
    /// 当前样子是网格（最近一次回执形态为表格且结果槽有网格）。
    pub has_table: bool,
    /// 卡片正文（流 / 富输出 / 提示 / 取消 / 失败）；网格档为 `None`。
    pub lines: Option<OutputLines>,
    /// 形态标签（卡片顶栏取它）。
    pub kind: Option<ResultKind>,
    /// 状态行（`Outcome::summary` + 耗时；表格是“行 × 列”）。
    pub note: String,
    /// 失败档（卡片按 danger 色调画）。
    pub failed: bool,
}

impl OutputSnapshot {
    /// 有没有东西可显示（决定页内是否画空态）。
    pub fn has_content(&self) -> bool {
        self.has_table
            || self
                .lines
                .as_ref()
                .map(|lines| !lines.is_empty())
                .unwrap_or(false)
    }
}

/// 逐格卡片栈里的一张卡（`render` 只摆这份投影）。
///
/// 与 `CellOutput` 的分工：`CellOutput` 是存储（含信封 / 指纹，给重扫与陈旧判定用），
/// `CellCard` 是**这一帧要画的字**（标题行 + 正文行 + 徽标位）。渲染期不读存储。
#[derive(Debug, Clone, PartialEq)]
pub struct CellCard {
    pub index: usize,
    /// 执行句柄（折叠态的键：格号会随上方插入分隔行位移，句柄不会）。
    pub cell: String,
    /// 标题行（`第 3 格 · 完成 · 120 ms`）。
    pub header: String,
    /// 正文（跑着的格 = 已到的流；跑完 = `render_output(Outcome)`）。
    pub lines: Option<OutputLines>,
    pub failed: bool,
    pub running: bool,
    /// 格内容在跑完之后变过。
    pub stale: bool,
}

impl CellCard {
    /// 由一条格存储投影出一张卡。
    fn of(cell: &CellOutput) -> Self {
        // `In [n]` 摆在最前：这是这一格“第几次执行”的身份，比格号更能对上脑里的印象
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
        // 跑着：正文是已到的流（stderr 与 stdout 在账里已拼成一段，按普通文本摆）；
        // 跑完：正文取终态信封的展示口径（表格截前 N 行 / 富输出只给 MIME + 占位）。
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

/// 内层 Dock 中的「单元输出」页：非 SQL 只读网格 / 结构化卡片 / cells 卡片栈三态投影。
pub struct CellsOutputPanel {
    /// 上半编辑器视图（读文档 / 正文、推 cells 状态栏；本页不渲染它）。
    editor: Entity<EditorView>,
    /// 文档级结果 / 日志存储（与 Host 共享同一 `Rc`，面板不拥有真相）。
    store: Rc<RefCell<EditorResultStore>>,
    /// 本页投影的文档（一个 Host 只服务一个活动文档，字段保留以便多文档与测试）。
    document: DocumentId,
    /// 工作区槽位身份（切页 / 移除时让 Host 对齐 `WorkspaceSlots` 与 Dock 映射）。
    slot: SlotId,
    /// 所属结果区宿主（切页 / 打开日志回调转发用）；弱引用避免页面反向延长宿主生命周期。
    host: WeakEntity<EditorResultHost>,
    /// Dock 摘除信号队列（与 Host 共享，避免在面板更新栈内重入 Host）。
    removed_slots: Rc<RefCell<Vec<SlotId>>>,
    /// 只读网格（`TableState` 只能在有 `Window` 的 Host 装配期建，由 Host 预建后传入）。
    grid: Entity<TableState<ResultGridDelegate>>,
    /// 事件路径算好的展示快照。
    snapshot: OutputSnapshot,
    /// 逐格档：`Some` = 这份文档是分析模式（`Shape::Cells`），画卡片栈而不是单卡 / 网格。
    cells: Option<Rc<RefCell<CellOutputs>>>,
    /// 逐格档投影（`resync` 拍一次；`render` 只摆）。
    cards: Vec<CellCard>,
    /// 逐格档折叠态（键 = 执行句柄；空 = 全展开，新到的卡默认展开）。
    collapsed: HashSet<String>,
    /// 只读面板的焦点句柄（Dock 焦点契约需要；正文不承载键盘编辑）。
    focus_handle: FocusHandle,
}

impl CellsOutputPanel {
    /// 组装面板。`grid` 由 Host 在有 `Window` 的装配点用 [`new_readonly_grid`] 预建。
    pub(crate) fn new(
        editor: Entity<EditorView>,
        store: Rc<RefCell<EditorResultStore>>,
        document: DocumentId,
        slot: SlotId,
        host: WeakEntity<EditorResultHost>,
        removed_slots: Rc<RefCell<Vec<SlotId>>>,
        cells: Option<Rc<RefCell<CellOutputs>>>,
        grid: Entity<TableState<ResultGridDelegate>>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            editor,
            store,
            document,
            slot,
            host,
            removed_slots,
            grid,
            snapshot: OutputSnapshot::default(),
            cells,
            cards: Vec::new(),
            collapsed: HashSet::new(),
            focus_handle: cx.focus_handle(),
        }
    }

    /// 建一张非 SQL 只读网格：禁编辑 / 禁取段 / 禁洞察，**不注入排序与筛选 hook**
    /// （用户明确：单元输出网格没有本地筛选、过滤，也没有本地排序）。
    pub(crate) fn new_readonly_grid(
        window: &mut Window,
        cx: &mut Context<EditorResultHost>,
    ) -> Entity<TableState<ResultGridDelegate>> {
        let grid = new_table_state(ResultGridDelegate::empty("执行后在此显示输出"), window, cx);
        grid.update(cx, |state, cx| {
            state.delegate_mut().set_editable(false);
            state.delegate_mut().set_has_more(false);
            state.delegate_mut().set_insight_available(false);
            state.refresh(cx);
        });
        grid
    }

    /// 逐格档的当前投影（测试读口）。
    pub fn cards(&self) -> &[CellCard] {
        &self.cards
    }

    /// 折叠态回写口（`Accordion::on_toggle_click` 把**展开的**下标送进来）。
    pub fn set_open_cells(&mut self, open: &[usize], cx: &mut Context<Self>) {
        let next = Self::collapsed_for(&self.cards, open);
        if self.collapsed != next {
            self.collapsed = next;
            cx.notify();
        }
    }

    /// 由「当前展开的卡片下标」算「被折叠的执行句柄集合」。
    ///
    /// 折叠态记句柄而不是下标：上方插入分隔行导致格号 / 下标位移时，折叠仍跟着同一格。
    fn collapsed_for(cards: &[CellCard], open: &[usize]) -> HashSet<String> {
        let mut next = HashSet::new();
        for (ix, card) in cards.iter().enumerate() {
            if !open.contains(&ix) {
                next.insert(card.cell.clone());
            }
        }
        next
    }

    /// 某张卡是否展开（测试读口）。
    pub fn is_open(&self, cell: &str) -> bool {
        !self.collapsed.contains(cell)
    }

    /// 是不是逐格档。
    pub fn is_cells(&self) -> bool {
        self.cells.is_some()
    }

    /// 有没有东西可显示（决定空态 / 下半区挂载；逐格档看卡片栈空不空）。
    pub fn has_content(&self) -> bool {
        if self.cells.is_some() {
            return !self.cards.is_empty();
        }
        self.snapshot.has_content()
    }

    /// 当前快照（测试读口）。
    pub fn snapshot(&self) -> &OutputSnapshot {
        &self.snapshot
    }

    /// 网格实体（测试断言列 / 行数与只读位）。
    pub fn grid(&self) -> &Entity<TableState<ResultGridDelegate>> {
        &self.grid
    }

    /// 编辑器视图（测试读口）。
    pub fn editor(&self) -> &Entity<EditorView> {
        &self.editor
    }

    /// 重扫格账：正文变了的卡标陈旧、格没了的卡删掉（编辑器 `StatusChanged` 的后一拍，由 Host 转发）。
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

    /// 无 `Window` 版同步（Host 回执通知路径 / 测试驱动用）：重算快照并 `cx.notify()`。
    pub fn resync(&mut self, cx: &mut Context<Self>) {
        let document = self.editor.read(cx).document_id().clone();

        // 逐格档：真相在格账里，投影成卡片就收工（不看文档单槽——那里只留“最近一条”，多格会被压成一张）。
        if let Some(cells) = self.cells.as_ref() {
            let (cards, running, run) = {
                let ledger = cells.borrow();
                let cards: Vec<CellCard> = ledger
                    .cells(&document)
                    .into_iter()
                    .map(CellCard::of)
                    .collect();
                (cards, ledger.running(&document), ledger.run(&document))
            };
            self.cards = cards;
            // 状态栏「第 N 格执行中」：判据在格账，编辑器只负责显示——每拍都推一次（内部比对，没变不重绘）。
            self.editor
                .update(cx, |view, cx| view.set_cells_running(running, cx));
            let run = run.map(|run| editor_ui::panel::CellsRun {
                done: run.done,
                total: run.total,
                stopped: run.stopped,
            });
            self.editor
                .update(cx, |view, cx| view.set_cells_run(run, cx));
            cx.notify();
            return;
        }

        // 非 cells 档：以 OutputLog「最近一条带回执形态的条目」决定画网格还是卡片（替代旧 Latest）。
        let (kind, receipt, grid_payload, error_text) = {
            let store = self.store.borrow();
            let last = store
                .output_log(&document)
                .and_then(|log| log.latest_entry_with_kind());
            let kind = last.and_then(|entry| entry.kind);
            let receipt = last.and_then(|entry| entry.receipt.clone());
            let entry = store.active(&document);
            // 只有最近形态是表格才看结果槽：之后又来一条提示，网格就不该再露头。
            let grid_payload = if kind == Some(ResultKind::Table) {
                entry.filter(|entry| entry.has_grid()).map(|entry| {
                    (
                        entry.columns.clone(),
                        entry.source().clone(),
                        entry.column_types.clone(),
                    )
                })
            } else {
                None
            };
            let error_text = if kind == Some(ResultKind::Table) {
                entry.and_then(|entry| entry.error.clone())
            } else {
                None
            };
            (kind, receipt, grid_payload, error_text)
        };

        let snapshot = match (kind, grid_payload, error_text, receipt) {
            (Some(ResultKind::Table), Some((columns, source, types)), _, _) => {
                let note = format!("{} 行 × {} 列", source.len(), columns.len());
                self.grid.update(cx, |state, cx| {
                    match source {
                        RowSource::Memory(rows) => state.delegate_mut().set_data(columns, rows),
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
            // 失败进槽但网格为空（`entry_of` 的失败档）：错误正文画成卡片，不给空网格。
            (Some(ResultKind::Table), None, Some(error), _) => {
                self.clear_grid(cx, "没有可显示的输出");
                OutputSnapshot {
                    has_table: false,
                    lines: Some(render_output(&Outcome::Error(error))),
                    kind: Some(ResultKind::Error),
                    note: "执行失败".to_string(),
                    failed: true,
                }
            }
            (Some(_), _, _, Some(receipt)) => {
                self.clear_grid(cx, "没有可显示的输出");
                let kind = receipt.kind();
                OutputSnapshot {
                    has_table: false,
                    lines: Some(render_output(&receipt.outcome)),
                    kind: Some(kind),
                    note: receipt.note(),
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

    fn clear_grid(&self, cx: &mut Context<Self>, hint: &str) {
        self.grid.update(cx, |state, cx| {
            state.delegate_mut().clear(hint);
            state.refresh(cx);
        });
    }

    /// 逐格卡片栈：一格一张卡（卡头可折叠 + 正文），整栈可滚。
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
                if let Some(panel) = entity.upgrade() {
                    panel.update(app, |panel, cx| panel.set_open_cells(open, cx));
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
                .children(
                    card.stale
                        .then(|| div().text_xs().text_color(muted).child("· 旧结果")),
                );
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
                item.title(header).open(open).child(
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

    /// 卡片正文：状态行 + 等宽文本（逐行一棵 div，避开换行语义的差异）。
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

    /// 空态（从未执行 / 已清空）。
    fn empty_state(&self, cx: &App) -> impl IntoElement {
        div()
            .size_full()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .px_3()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().colors.muted_foreground)
                    .child("执行后，表格、输出卡片或单元格结果会显示在这里"),
            )
    }
}

impl BasePanel for CellsOutputPanel {
    fn panel_name(&self) -> &'static str {
        // 内层 Dock 不持久化，该名只作 registry / 调试稳定标识。
        "editor-cells-output"
    }

    fn closable(&self, _cx: &App) -> bool {
        true
    }

    /// 成为前台标签时转发 Host 做槽位 / 投影对齐；只处理 `active == true`。
    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !active {
            return;
        }
        let slot = self.slot;
        if let Some(host) = self.host.upgrade() {
            host.update(cx, |host, host_cx| {
                host.on_dock_page_activated(slot, window, host_cx);
            });
        }
    }

    /// Dock 彻底摘除本页（✕ / 关闭其他 / 关闭全部）后只写共享队列；Host 下一帧统一回收。
    fn on_removed(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        let mut queue = self.removed_slots.borrow_mut();
        if !queue.contains(&self.slot) {
            queue.push(self.slot);
        }
    }
}

impl DockPanel for CellsOutputPanel {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(SharedString::from("单元输出"))
    }

    /// 内容自带内边距与滚动，不要 Dock 再补顶部 8px，避免页签行与内容间出现缝隙。
    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }

    /// 页签行右端提供日志入口（非 SQL 文档没有结果页工具条，由此打开累积日志）。
    fn toolbar_buttons(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Vec<Button>> {
        let host = self.host.clone();
        Some(vec![
            Button::new("editor-cells-open-log")
                .label("日志")
                .tooltip("查看累积执行日志")
                .on_click(move |_, window, cx| {
                    if let Some(host) = host.upgrade() {
                        host.update(cx, |host, host_cx| {
                            host.ensure_log_page(window, host_cx);
                        });
                    }
                }),
        ])
    }
}

impl EventEmitter<PanelEvent> for CellsOutputPanel {}

impl Focusable for CellsOutputPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CellsOutputPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_cells() {
            return div()
                .size_full()
                .min_h_0()
                .child(self.card_stack(cx))
                .into_any_element();
        }
        if self.snapshot.has_table {
            return div()
                .size_full()
                .min_h_0()
                .debug_selector(|| "editor-output-table".to_string())
                .child(DataTable::new(&self.grid).stripe(true))
                .into_any_element();
        }
        if self.snapshot.lines.is_some() {
            return div()
                .size_full()
                .min_h_0()
                .debug_selector(|| "editor-output-card".to_string())
                .child(self.card(cx))
                .into_any_element();
        }
        div()
            .size_full()
            .min_h_0()
            .child(self.empty_state(cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    //! 刀4d 迁移：旧 `tests/editor_output_view.rs` 中**只在面板投影层成立**的断言。
    //! 存储分流（EditorResultStore）、格账状态机（CellOutputs）、泵 / 网关装配已分别有
    //! 独立测试，这里不重复；本地排序 / 本地筛选 / 列 hook 三例按决策不再迁移（单元输出
    //! 网格明确不提供这些能力）。

    use super::{CellCard, CellsOutputPanel, OutputSnapshot};
    use crate::editor_cell_outputs::CellOutputs;
    use editor_model::ids::DocumentId;
    use editor_model::result::{Envelope, ExecMeta, Outcome, Stream, StreamChunk};
    use editor_ui::notebook::render_output;

    fn doc() -> DocumentId {
        DocumentId::new("note-1")
    }

    fn envelope(handle: &str, outcome: Outcome, elapsed: Option<u64>) -> Envelope {
        Envelope::new(doc().as_str(), handle, elapsed, outcome).with_meta(ExecMeta::default())
    }

    fn card_of(ledger: &CellOutputs, handle: &str) -> CellCard {
        let cell = ledger.get(&doc(), handle).expect("格卡已建");
        CellCard::of(cell)
    }

    fn bare_card(cell: &str, index: usize) -> CellCard {
        CellCard {
            index,
            cell: cell.to_string(),
            header: String::new(),
            lines: None,
            failed: false,
            running: false,
            stale: false,
        }
    }

    #[test]
    fn empty_snapshot_has_no_content() {
        let snapshot = OutputSnapshot::default();
        assert!(
            !snapshot.has_content(),
            "从未执行不该占内容区：{snapshot:?}"
        );
        assert_eq!(snapshot.kind, None);
        assert!(!snapshot.failed);
    }

    #[test]
    fn table_or_rendered_lines_count_as_content() {
        let table = OutputSnapshot {
            has_table: true,
            ..Default::default()
        };
        assert!(table.has_content());

        let card = OutputSnapshot {
            lines: Some(render_output(&Outcome::Message("影响 0 行".to_string()))),
            ..Default::default()
        };
        assert!(card.has_content(), "有正文卡片也算有内容");
    }

    #[test]
    fn done_and_failed_cards_keep_order_headers_and_terminal_lines() {
        // 先跑完第 2 格、再落第 1 格失败：In[n] 按执行先后发号，卡片顺序按格号。
        let mut ledger = CellOutputs::new();
        ledger.finish(&envelope(
            "cell-1-1",
            Outcome::Stream(vec![StreamChunk::new(Stream::Stdout, "done\n")]),
            Some(9),
        ));
        ledger.finish(&envelope("cell-0-1", Outcome::Error("boom".into()), None));

        let ordered = ledger.cells(&doc());
        assert_eq!(ordered.len(), 2);
        let failed = CellCard::of(ordered[0]);
        let done = CellCard::of(ordered[1]);

        assert_eq!(failed.index, 0);
        assert!(failed.failed && !failed.running && !failed.stale);
        assert!(failed.header.starts_with("In [2]"), "{}", failed.header);
        assert!(failed.header.contains("第 1 格") && failed.header.contains("失败"));

        assert_eq!(done.index, 1);
        assert!(!done.failed);
        assert!(done.header.starts_with("In [1]"), "{}", done.header);
        assert!(done.header.contains("第 2 格") && done.header.contains("9 ms"));
        assert_eq!(
            done.lines.as_ref().map(|lines| lines.join()),
            Some("done".to_string()),
            "完成卡正文取终态流"
        );
    }

    #[test]
    fn running_card_shows_stream_and_running_flag() {
        let mut ledger = CellOutputs::new();
        ledger.started(&doc(), "cell-0-1");
        ledger.chunk(
            &doc(),
            "cell-0-1",
            &StreamChunk::new(Stream::Stdout, "loading\n"),
        );

        let card = card_of(&ledger, "cell-0-1");
        assert!(card.running && !card.failed && !card.stale);
        assert!(card.header.contains("执行中"), "{}", card.header);
        assert_eq!(
            card.lines.as_ref().map(|lines| lines.join()),
            Some("loading".to_string())
        );
    }

    #[test]
    fn cancelled_is_neutral_and_stale_card_says_so() {
        let mut ledger = CellOutputs::new();
        ledger.finish(&envelope("cell-0-1", Outcome::Cancelled, None));
        let cancelled = card_of(&ledger, "cell-0-1");
        assert!(!cancelled.failed, "取消不是失败");
        assert!(cancelled.header.contains("已取消"));

        let mut stale_ledger = CellOutputs::new();
        stale_ledger.finish(&envelope(
            "cell-0-1",
            Outcome::Message("1".to_string()),
            Some(4),
        ));
        stale_ledger.stamp(&doc(), 0, 7);
        assert_eq!(stale_ledger.mark_stale(&doc(), 0, 8), 1);
        let stale = card_of(&stale_ledger, "cell-0-1");
        assert!(stale.stale);
        assert!(stale.header.contains("内容已变"), "{}", stale.header);
    }

    #[test]
    fn collapsed_set_tracks_unopened_indices_by_handle() {
        let cards = vec![bare_card("cell-0-1", 0), bare_card("cell-1-1", 1)];

        // 只展开下标 1：下标 0 折叠，记其执行句柄（不是格号 / 下标）。
        let collapsed = CellsOutputPanel::collapsed_for(&cards, &[1]);
        assert!(collapsed.contains("cell-0-1"));
        assert!(!collapsed.contains("cell-1-1"));

        // 全部展开 → 空集合；空展开列表 → 全部折叠。
        assert!(CellsOutputPanel::collapsed_for(&cards, &[0, 1]).is_empty());
        let all = CellsOutputPanel::collapsed_for(&cards, &[]);
        assert!(all.contains("cell-0-1") && all.contains("cell-1-1"));
    }
}
