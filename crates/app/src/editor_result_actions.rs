// 责任: 结果面板动作分派（M6a-3-4b-2a）——把 `ResultActionQueue` 里的请求逐条落到面板 / 网格 / 存储，
//       并把「面板偏好」写回全局设置；执行类请求（刷新 / 取段 / 导出 / 分析 / 洞察 / 行编辑提交）
//       原样交回，由 3-4b-2b 与 3-5 接线。
//
// 分派表来源：旧宿主 `crates/editor/src/view/host/results/dispatch.rs`（967 行，逐变体实证），
// 逐条按「持有者」重排：
//   - 面板自己就能做的（筛选 / 查找 / 呈现 / 右栏 / 统计 / 分组 / 重命名 / 列浏览 / 编辑态）→
//     `panel.update(...)`；其中要 `&mut Window` 的（回填输入框、交焦点、开浮层）直接传本函数的 window，
//     旧宿主是经 `self.window.update(...)` 转手，本宿主在 `render` 里本来就有 `&mut Window`，少一层。
//   - 存储态（切结果集 / 钉住 / 关闭 / 重排 / 改名）→ `store_mut()` 后重投影。
//   - 网格态（列显隐 / 冻结 / 重置）→ 三张 `TableState` 的 delegate。
//   - 落盘（段大小 / 选中统计 / 筛选面板 / 统计项 / 分组偏好 / 右栏页签 / 右栏宽 / 隐藏状态命令）→
//     `settings::SettingsService`；无全局 `Settings` 时静默跳过（headless 用例不该写真用户目录）。
//   - **会话**落盘（`ColumnOrderChanged` / `ColumnWidthsChanged` / `ColumnLayoutChanged` /
//     `SavedFilterChanged`）只取快照，不写会话文件——那是缺口 3（矩阵 §3-3），3-5 接。

use editor_model::channel::ExecChannel;
use editor_model::ids::DocumentId;
use editor_model::result::{Envelope, ExecMeta, Outcome, Placement};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _};
use gpui_kit::*;
use result_panel::ports::{ResultRequest, StatusCommand};

use crate::editor_result_analysis::AnalysisOutcome;
use crate::editor_result_exec::PanelWrite;
use crate::editor_result_view::EditorResultHost;
use workbench::components::engine_table_dialog::{
    EngineMaterializeJob, MaterializedTable,
};

/// 【S9c】「取全量再分析」需要的现场（源库档 + 还有未取行时才有）。
///
/// 全部从**当前活动那份结果**上取，不另选：分析对象就是它（与既有分析入口同口径）。
#[derive(Debug, Clone)]
struct EngineMaterialization {
    sql: String,
    label: String,
    staging: String,
}

#[derive(Debug, Clone)]
struct FullOffer {
    /// 已抓到的行数（询问框文案「只用已抓 N 行」用）
    rows: usize,
    /// 源库连接 id
    conn: String,
    /// 源库那条 SQL（结果集实际执行的那条，含已下发的筛选 / 排序）
    sql: String,
    /// 展示用来源（进度文案里认得出是哪份结果）
    label: String,
}

impl EditorResultHost {
    /// 逐条分派；返回**未落地**的请求（执行类，见文件头）。
    ///
    /// 与旧宿主一致：处理中可能再入队（如 `SetPushdown` 开且有词 → 面板入队 `PushdownFilter`），
    /// 所以循环 drain 直到队列空。再入队的那条本轮也会被分派，执行类若落到「交回」，就不再回到队列。
    pub fn dispatch_requests(
        &mut self,
        requests: Vec<ResultRequest>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<ResultRequest> {
        // 0 页空态（从未执行 / 最后一页已关光）：没有承载面板，行操作等就地请求静默丢弃，
        // 不进入 `dispatch_one` 的活动页 expect。真实队列在无页时本就为空，这里只兜底测试与
        // 关光同帧的外部直投；执行类请求在无页时同样无出口可交，随空态一并丢弃。
        if self.result_page_count() == 0 {
            return Vec::new();
        }
        let mut pending = requests;
        let mut unlanded = Vec::new();
        let mut landed = 0usize;
        while !pending.is_empty() {
            for request in std::mem::take(&mut pending) {
                match self.dispatch_one(request, window, cx) {
                    None => landed += 1,
                    Some(back) => unlanded.push(back),
                }
                // 关闭最后一页后已无活动页：本批剩余请求失去承载页，随页销毁丢弃，
                // 不能继续 dispatch_one（切 / 钉 / 改名等分支会 expect 活动页）。
                if self.result_page_count() == 0 {
                    break;
                }
            }
            // 面板在处理中可能又压了新的请求进来（同旧宿主的 while 循环口径）；
            // 0 页空态时 drain_active_queue 返回空，不触发活动页 expect。
            pending = self.drain_active_queue();
        }
        if landed > 0 {
            cx.notify();
        }
        unlanded
    }

    /// Dock 结果页签右键菜单入口：先把 Dock 前台与存储活动态切到被右键的槽位，
    /// 再复用 [`Self::dispatch_one`] 走既有请求链路（钉住 / 重命名 / 分析 / 进入引擎）。
    ///
    /// 反向 `select_slot` 触发的面板 `set_active` 是下一 tick 的边沿通知，不会在本
    /// Host 更新栈内重入；这里随后同步做一次模型对齐，保证紧接着的分派按目标页生效。
    pub(crate) fn run_page_menu_action(
        &mut self,
        slot: crate::editor_workspace::SlotId,
        action: crate::editor_result_page::PageMenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace.select_slot(slot, window, cx);
        self.on_dock_page_activated(slot, window, cx);

        let index = self.page_store_index(slot, cx);
        match action {
            crate::editor_result_page::PageMenuAction::TogglePin => {
                if let Some(index) = index {
                    let _ = self.dispatch_one(ResultRequest::TogglePin(index), window, cx);
                }
            }
            crate::editor_result_page::PageMenuAction::Rename => {
                if let Some(index) = index {
                    let _ = self.dispatch_one(ResultRequest::BeginRename(index), window, cx);
                }
            }
            crate::editor_result_page::PageMenuAction::Analyze => {
                let _ = self.dispatch_one(ResultRequest::AnalysisCustom, window, cx);
            }
            crate::editor_result_page::PageMenuAction::EnterEngine => {
                let _ = self.dispatch_one(ResultRequest::EnterEngine, window, cx);
            }
        }
    }

    /// 单条分派：`None` = 已落地；`Some(request)` = 执行类，原样交回 3-4b-2b / 3-5。
    ///
    /// 交回时必须保证参数**不丢**（含 `String` / 索引），所以返回整条请求而不是 `bool`。
    fn dispatch_one(
        &mut self,
        request: ResultRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ResultRequest> {
        let document = self.document(cx);
        match request {
            // ---------- 结果集：切 / 钉住 / 关 / 重排 / 改名（存储态）----------
            ResultRequest::SelectSet(index) => {
                let changed = self.store_mut().store_mut().select(&document, index);
                if changed {
                    self.resync(cx);
                }
                None
            }
            ResultRequest::TogglePin(index) => {
                self.store_mut().store_mut().toggle_pin(&document, index);
                self.resync(cx);
                None
            }
            ResultRequest::CloseSet(index) => {
                // 优先关闭该下标对应的活 Dock 页：Dock 摘除 + 同步销毁页实体 / 订阅 / 按页队列
                // 与 store 数据，保证动作 drain 返回后页数与存储立即一致（集成测试同步断言依赖此点）。
                // 没有活页（纯存储投影 / headless 未建页）时回退直接删 store，保留存储级语义。
                let set_id = self
                    .store
                    .borrow()
                    .store()
                    .set_id_at(&document, index);
                let live_slot = set_id.and_then(|set_id| self.slot_for_set_id(set_id));
                if let Some(slot) = live_slot {
                    self.close_page_programmatic(slot, window, cx);
                } else {
                    self.store_mut().store_mut().remove_set(&document, index);
                    self.resync(cx);
                }
                None
            }
            ResultRequest::RenameSet(index, title) => {
                self.store_mut().store_mut().set_title(&document, index, title);
                self.resync(cx);
                None
            }

            // ---------- 呈现 / 转置 / 右栏 / 侧栏（面板态）----------
            ResultRequest::ToggleTranspose => {
                self.panel().update(cx, |p, cx| p.toggle_transpose(cx));
                None
            }
            ResultRequest::TransposePrev => {
                self.panel().update(cx, |p, cx| p.transpose_step(-1, cx));
                None
            }
            ResultRequest::TransposeNext => {
                self.panel().update(cx, |p, cx| p.transpose_step(1, cx));
                None
            }
            ResultRequest::SetPresentation(presentation) => {
                self.panel().update(cx, |p, cx| p.set_presentation(presentation, cx));
                self.focus_after_presentation_switch(window, cx);
                None
            }
            ResultRequest::CyclePresentation => {
                self.panel().update(cx, |p, cx| p.cycle_presentation(cx));
                self.focus_after_presentation_switch(window, cx);
                None
            }
            ResultRequest::SetRightTab(tab) => {
                self.panel().update(cx, |p, cx| p.set_right_tab(tab, cx));
                self.persist_open_tabs(cx);
                None
            }
            ResultRequest::ToggleRightTab(tab) => {
                self.panel().update(cx, |p, cx| p.toggle_right_tab(tab, cx));
                self.persist_open_tabs(cx);
                None
            }
            ResultRequest::CloseRightTab(tab) => {
                self.panel().update(cx, |p, cx| p.close_right_tab(tab, cx));
                self.persist_open_tabs(cx);
                None
            }
            ResultRequest::MoveRightTab { from, to } => {
                self.panel().update(cx, |p, cx| p.move_right_tab(from, to, cx));
                self.persist_open_tabs(cx);
                None
            }
            ResultRequest::OpenRightTab(tab) => {
                self.panel().update(cx, |p, cx| p.open_right_tab(tab, cx));
                self.persist_open_tabs(cx);
                None
            }
            ResultRequest::ToggleValueSidebar => {
                self.panel().update(cx, |p, cx| p.toggle_value_sidebar(cx));
                None
            }
            ResultRequest::SetPanelsVisible(visible) => {
                self.panel().update(cx, |p, cx| p.set_panels_visible(visible, cx));
                None
            }
            ResultRequest::ToggleLeftSidebar => {
                self.panel().update(cx, |p, cx| p.toggle_left_sidebar(cx));
                None
            }
            ResultRequest::ResizeRightSidebar(dx) => {
                self.panel().update(cx, |p, cx| p.resize_right_sidebar(dx as f32, cx));
                None
            }
            ResultRequest::EndResizeRightSidebar => {
                // 松手定稿：面板交回宽度（像素），写进全局偏好（DBeaver `panelRatio` 对应项）。
                let width = self
                    .panel()
                    .update(cx, |p, cx| p.end_right_sidebar_resize(cx));
                if let Some(width) = width {
                    self.with_settings(cx, |cx| {
                        settings::SettingsService::set_result_panel_sidebar_width(width.as_f32(), cx)
                    });
                }
                None
            }
            ResultRequest::ToggleVerticalLayout => {
                self.panel().update(cx, |p, cx| p.toggle_vertical_layout(cx));
                None
            }
            ResultRequest::TogglePanelMaximize => {
                self.panel().update(cx, |p, cx| p.toggle_panel_maximize(cx));
                None
            }
            ResultRequest::HexPage(page) => {
                self.panel().update(cx, |p, cx| p.set_hex_page(page, cx));
                None
            }

            // ---------- 筛选条 / 筛选设置（面板态；回填输入框要 window）----------
            ResultRequest::ClearFilter => {
                self.panel().update(cx, |p, cx| p.clear_filter(window, cx));
                None
            }
            ResultRequest::ClearFilterAndOrdering => {
                self.panel().update(cx, |p, cx| p.clear_filter_and_ordering(window, cx));
                // 面板视觉态清空后交执行层用原始 SQL 重查，避免只清本地过滤而源库条件仍在。
                Some(ResultRequest::ClearFilterAndOrdering)
            }
            ResultRequest::ApplyFilter(value) => {
                self.panel()
                    .update(cx, |p, cx| p.apply_filter_from_history(&value, window, cx));
                None
            }
            ResultRequest::SetFilterHistoryPopup(open) => {
                self.panel()
                    .update(cx, |p, cx| p.set_filter_history_popup(open, cx));
                None
            }
            ResultRequest::ToggleFilterExpand => {
                self.panel().update(cx, |p, cx| p.toggle_filter_expand(cx));
                None
            }
            ResultRequest::OpenFilterSettings => {
                self.panel().update(cx, |p, cx| p.open_filter_settings(window, cx));
                None
            }
            ResultRequest::CloseFilterSettings => {
                self.panel().update(cx, |p, cx| p.close_filter_settings(window, cx));
                None
            }
            ResultRequest::CommitFilterSettings => {
                // 「应用」只入队无参请求：读输入框值要 `&mut Context`，面板自己读并入队带参那条。
                self.panel().update(cx, |p, cx| p.apply_filter_settings(window, cx));
                None
            }
            ResultRequest::SaveFilterSetting => {
                self.panel().update(cx, |p, cx| p.save_filter_setting(cx));
                None
            }
            ResultRequest::ResetFilterSetting => {
                self.panel().update(cx, |p, cx| p.reset_filter_setting(cx));
                None
            }
            ResultRequest::SetFilterSettingsTab(tab) => {
                self.panel()
                    .update(cx, |p, cx| p.set_filter_settings_tab(tab, cx));
                None
            }
            ResultRequest::ToggleFilterPanel { open } => {
                self.panel().update(cx, |p, cx| p.toggle_filter_panel(open, cx));
                self.persist_show_filter_panel(cx);
                None
            }
            ResultRequest::SetPushdown { open } => {
                self.panel().update(cx, |p, _cx| p.set_pushdown(open));
                None
            }

            // ---------- 查找（面板态；开栏要 window 交焦点）----------
            ResultRequest::ToggleFind => {
                self.panel().update(cx, |p, cx| p.toggle_find(window, cx));
                None
            }
            ResultRequest::OpenFind => {
                self.panel().update(cx, |p, cx| p.open_find(window, cx));
                None
            }
            ResultRequest::FindNext => {
                self.panel().update(cx, |p, cx| p.find_step(true, cx));
                None
            }
            ResultRequest::FindPrev => {
                self.panel().update(cx, |p, cx| p.find_step(false, cx));
                None
            }
            ResultRequest::CloseFind => {
                self.panel().update(cx, |p, cx| p.close_find(cx));
                None
            }
            ResultRequest::SetFindFilterOnly(on) => {
                self.panel().update(cx, |p, cx| p.set_find_filter_only(on, cx));
                None
            }
            ResultRequest::SetFindInteractiveFilter(enabled) => {
                self.panel()
                    .update(cx, |p, cx| p.set_find_interactive_filter(enabled, cx));
                None
            }
            ResultRequest::SetFindOption(option, on) => {
                self.panel().update(cx, |p, cx| p.set_find_option(option, on, cx));
                None
            }

            // ---------- 列约束 / 列布局（面板 + 网格 delegate）----------
            ResultRequest::ColumnsShowAll => {
                self.panel().update(cx, |p, cx| p.show_all_columns(cx));
                None
            }
            ResultRequest::ColumnsHideAll => {
                self.panel().update(cx, |p, cx| p.hide_all_columns(cx));
                None
            }
            ResultRequest::ColumnsResetLayout => {
                self.panel().update(cx, |p, cx| p.reset_column_layout(cx));
                None
            }
            ResultRequest::MoveSelectedColumn(direction) => {
                self.panel()
                    .update(cx, |p, cx| p.move_selected_column(direction, cx));
                None
            }
            ResultRequest::SortColumnsByName => {
                self.panel().update(cx, |p, cx| p.sort_columns_by_name(cx));
                None
            }
            ResultRequest::ToggleColumnVisibility(column) => {
                self.main_grid().update(cx, |table, cx| {
                    let delegate = table.delegate_mut();
                    if delegate.is_hidden_column(column) {
                        delegate.show_column(column);
                    } else {
                        delegate.hide_column(column);
                    }
                    table.refresh(cx);
                });
                self.panel().update(cx, |p, cx| p.snapshot_column_layout(cx));
                None
            }
            ResultRequest::ShowAllColumns => {
                self.main_grid().update(cx, |table, cx| {
                    table.delegate_mut().show_all_columns();
                    table.refresh(cx);
                });
                self.panel().update(cx, |p, cx| p.snapshot_column_layout(cx));
                None
            }
            ResultRequest::UnfreezeAllColumns => {
                let changed = self.main_grid().update(cx, |table, cx| {
                    let changed = table.delegate_mut().unfreeze_all_columns();
                    if changed {
                        table.refresh(cx);
                    }
                    changed
                });
                if changed {
                    self.panel().update(cx, |p, cx| p.snapshot_column_layout(cx));
                }
                None
            }
            ResultRequest::ResetAllFilterSettings => {
                // 对齐 `FilterResetAllSettingsAction.run`：清筛选 → 显示全部列 → 解冻全部。
                self.panel().update(cx, |p, cx| p.clear_filter_and_ordering(window, cx));
                self.main_grid().update(cx, |table, cx| {
                    let delegate = table.delegate_mut();
                    delegate.show_all_columns();
                    delegate.unfreeze_all_columns();
                    table.refresh(cx);
                });
                self.panel().update(cx, |p, cx| p.snapshot_column_layout(cx));
                None
            }
            ResultRequest::SelectColumn(column) => {
                self.panel().update(cx, |p, cx| p.select_column(column, cx));
                None
            }
            ResultRequest::SetColumnsHidden { columns, hidden } => {
                self.panel()
                    .update(cx, |p, cx| p.set_columns_hidden(columns, hidden, cx));
                None
            }
            ResultRequest::ColumnSelectionChanged(columns) => {
                self.panel().update(cx, |p, cx| p.set_multi_selected(columns, cx));
                None
            }
            ResultRequest::ClearColumnSelection => {
                self.panel().update(cx, |p, cx| p.clear_multi_selected(cx));
                None
            }
            ResultRequest::LocateColumn(column) => {
                self.panel().update(cx, |p, cx| p.locate_column(column, cx));
                None
            }
            ResultRequest::ClearColumnSearch => {
                self.panel().update(cx, |p, cx| p.clear_column_search(window, cx));
                None
            }

            // ---------- 格 / 行编辑态（只改面板编辑态；提交与撤销属执行类）----------
            ResultRequest::BeginEditCell => {
                self.panel().update(cx, |p, cx| p.begin_edit_cell(cx));
                None
            }
            ResultRequest::BeginEditCellAt { row, col } => {
                self.panel()
                    .update(cx, |p, cx| p.begin_edit_cell_at(row, col, cx));
                None
            }
            ResultRequest::StepFocus { step, extend } => {
                self.panel()
                    .update(cx, |p, cx| p.step_grid_focus(step, extend, window, cx));
                None
            }
            ResultRequest::SubmitGotoColumn => {
                self.panel().update(cx, |p, cx| p.submit_goto_column(window, cx));
                None
            }
            ResultRequest::CloseGotoColumn => {
                self.panel().update(cx, |p, cx| p.close_goto_column(window, cx));
                None
            }
            ResultRequest::CloseFetchAllConfirm => {
                self.panel()
                    .update(cx, |p, cx| p.close_fetch_all_confirm(window, cx));
                None
            }
            // 【取全部确认】浮层勾「不再询问」并点「继续」→ 落一次设置（`ask: false`）。
            //
            // 顺序有意排在 `FetchAll` 之前（浮层里先发这条再发取数），对齐 DBeaver
            // `ConfirmationDialog.buttonPressed` 的「先记 `NEVER` 再回 `YES`」。
            // 缺 `Settings` 全局（headless）时静默跳过，取数照发——问不问只是打扰与否。
            ResultRequest::SetFetchAllConfirm { ask } => {
                self.with_settings(cx, |cx| {
                    settings::SettingsService::set_result_panel_confirm_fetch_all(ask, cx)
                });
                None
            }

            // ---------- 取全部的第一跳（刀 1b）：先问一声，用户点「继续」才真发 ----------
            //
            // 对齐 DBeaver `readAllData` 的次序（`ResultSetViewer:4426-4459`）：
            // !isHasMoreData() 静默返回 → 确认弹窗 → 确认过了才 `runDataPump`。
            // 判定读当前条目（`ResultEntry::can_fetch_more`）：没有下一段时不弹、
            // 不重跑，只回一句「已经取完了」——白弹一次确认框才是失礼。
            ResultRequest::AskFetchAll => {
                let more = {
                    let store = self.store.borrow();
                    store.active(&document).is_some_and(|entry| entry.can_fetch_more())
                };
                if !more {
                    self.panel().update(cx, |p, cx| {
                        p.set_notice(Some("已经取完了：这份结果没有更多行".into()), cx)
                    });
                    return None;
                }
                // 【取全部确认】问不问是设置（`result_panel.confirm_fetch_all`，默认问）：
                // 关掉就等于用户勾过「不再询问」，这里直接把它转成 `FetchAll` 交回执行层，
                // 不再弹框——对齐 DBeaver 记住 `NEVER` 之后 `confirmAction` 直接返回 `YES`
                // （`ConfirmationDialog:290-334`）。
                // 缺 `Settings` 全局（headless / 用例）时按「问」处理：确认框最保守。
                let ask = cx
                    .try_global::<settings::model::Settings>()
                    .map(|settings| settings.result_panel.confirm_fetch_all)
                    .unwrap_or(true);
                if ask {
                    self.panel()
                        .update(cx, |p, cx| p.open_fetch_all_confirm(window, cx));
                    None
                } else {
                    Some(ResultRequest::FetchAll)
                }
            }

            // ---------- 标签重命名态（要 window 建/回填输入框）----------
            ResultRequest::BeginRename(index) => {
                // 预填当前标题（自定义名优先，否则「结果 N」）；面板不再持有旧标签投影。
                let prefill = {
                    let store = self.store.borrow();
                    let custom = store
                        .store()
                        .sets(&document)
                        .get(index)
                        .and_then(|entry| entry.title.clone());
                    crate::editor_result_view::tab_label(custom.as_deref(), index)
                };
                self.panel()
                    .update(cx, |p, cx| p.begin_rename(index, prefill, window, cx));
                None
            }
            ResultRequest::CommitRename => {
                self.panel().update(cx, |p, cx| p.commit_rename(cx));
                None
            }
            ResultRequest::CancelRename => {
                self.panel().update(cx, |p, cx| p.cancel_rename(cx));
                None
            }

            // ---------- 计算页 / 分组页（面板态 + 偏好落盘）----------
            ResultRequest::AddStatsItem(item) => {
                self.panel().update(cx, |p, cx| p.add_stats_item(item, cx));
                self.persist_stats_items(cx);
                None
            }
            ResultRequest::RemoveStatsItem(item) => {
                self.panel().update(cx, |p, cx| p.remove_stats_item(item, cx));
                self.persist_stats_items(cx);
                None
            }
            ResultRequest::ResetStatsItems => {
                self.panel().update(cx, |p, cx| p.reset_stats_items(cx));
                self.persist_stats_items(cx);
                None
            }
            ResultRequest::SetStatsMode(mode) => {
                self.panel().update(cx, |p, cx| p.set_stats_mode(mode, cx));
                None
            }
            ResultRequest::SetStatsGroupBy(on) => {
                self.panel().update(cx, |p, cx| p.set_stats_group_by(on, cx));
                None
            }
            ResultRequest::SelectStatsItem(item) => {
                self.panel().update(cx, |p, cx| p.select_stats_item(item, cx));
                None
            }
            ResultRequest::ToggleGroupColumn(column) => {
                self.panel().update(cx, |p, cx| p.toggle_group_column(column, cx));
                None
            }
            ResultRequest::MoveGroupColumn { column, delta } => {
                self.panel()
                    .update(cx, |p, cx| p.move_group_column(column, delta, cx));
                None
            }
            ResultRequest::SetGroupSort(sort) => {
                self.panel().update(cx, |p, cx| p.set_group_sort(sort, cx));
                self.persist_group_sort(cx);
                None
            }
            ResultRequest::SetGroupDuplicatesOnly(on) => {
                // 落盘 + 面板态；「改完即重跑分组查询」属执行类，3-4b-2b 接（旧 dispatch:815-834）。
                self.panel()
                    .update(cx, |p, cx| p.set_group_duplicates_only(on, cx));
                self.persist_group_duplicates_only(cx);
                None
            }
            ResultRequest::ClearGroupColumns => {
                self.panel().update(cx, |p, cx| p.clear_group_columns(cx));
                None
            }

            // ---------- 状态行 / 段大小 / 选中统计（面板态 + 偏好落盘）----------
            ResultRequest::SetSegmentRows(rows) => {
                self.panel().update(cx, |p, cx| p.set_segment_rows(rows, cx));
                let effective = self.panel().read(cx).segment_rows();
                self.with_settings(cx, |cx| {
                    settings::SettingsService::set_result_panel_segment_rows(effective, cx)
                });
                None
            }
            ResultRequest::ToggleSelectionStat { kind, on } => {
                self.panel()
                    .update(cx, |p, cx| p.toggle_selection_stat(kind, on, cx));
                let prefs = self.panel().read(cx).selection_stat_prefs();
                self.with_settings(cx, |cx| {
                    settings::SettingsService::set_result_panel_selection_stats(
                        prefs.rows, prefs.columns, prefs.cells, cx,
                    )
                });
                None
            }
            ResultRequest::SetStatusCommandVisible { command, visible } => {
                self.panel()
                    .update(cx, |p, cx| p.set_status_command_visible(command, visible, cx));
                let hidden = self.panel().read(cx).hidden_status_commands().clone();
                let text = StatusCommand::hidden_list_text(&hidden);
                self.with_settings(cx, |cx| {
                    settings::SettingsService::set_result_panel_hidden_status_commands(&text, cx)
                });
                None
            }

            // ---------- SQL 预览 / DDL 预览 / 复制（要 window 或剪贴板）----------
            ResultRequest::OpenSqlDialog => {
                self.panel().update(cx, |p, cx| p.open_sql_dialog(window, cx));
                None
            }
            ResultRequest::CloseSqlDialog => {
                self.panel().update(cx, |p, cx| p.close_sql_dialog(window, cx));
                None
            }
            ResultRequest::GenerateResultSetDdl => {
                self.panel().update(cx, |p, cx| p.open_ddl_dialog(window, cx));
                None
            }
            ResultRequest::SetSqlPopup(open) => {
                self.panel().update(cx, |p, cx| p.set_sql_popup(open, cx));
                None
            }
            ResultRequest::CopySql => {
                let sql = self
                    .panel()
                    .read(cx)
                    .origin_sql()
                    .unwrap_or_default()
                    .to_string();
                if !sql.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(sql));
                }
                None
            }
            ResultRequest::OpenSqlInEditor => {
                self.open_sql_in_editor(window, cx);
                None
            }
            ResultRequest::CopyExecSql => {
                let sql = self
                    .panel()
                    .read(cx)
                    .exec_sql()
                    .unwrap_or_default()
                    .to_string();
                if !sql.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(sql));
                }
                None
            }
            ResultRequest::CopyValue => {
                let value = self
                    .panel()
                    .read(cx)
                    .selected_value_text(cx)
                    .unwrap_or_default();
                if !value.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(value));
                }
                None
            }
            ResultRequest::CopyTsv => {
                // 表格视图那份（CSV 文档分派属旧宿主的 `csv_active`，新栈 SQL 视图没有这一档）。
                // 旧宿主 `copy_active_result`（copy.rs:25-44）连提示一起给：空则说一句，成则报行数。
                let (tsv, rows) = self.main_grid().read(cx).delegate().active_result_tsv();
                if rows == 0 {
                    self.panel()
                        .update(cx, |p, cx| p.set_notice(Some("没有可复制的结果集".into()), cx));
                } else {
                    cx.write_to_clipboard(ClipboardItem::new_string(tsv));
                    self.panel().update(cx, |p, cx| {
                        p.set_notice(Some(format!("已复制 {rows} 行（TSV）")), cx)
                    });
                }
                None
            }
            ResultRequest::CopyError => {
                let message = self
                    .panel()
                    .read(cx)
                    .error_card()
                    .map(|card| card.message.clone())
                    .unwrap_or_default();
                if !message.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(message));
                }
                None
            }

            // ---------- 落盘类：只取快照，不写会话文件（缺口 3）----------
            ResultRequest::ColumnOrderChanged { .. } | ResultRequest::ColumnWidthsChanged => None,
            ResultRequest::ColumnLayoutChanged => {
                self.panel().update(cx, |p, cx| p.snapshot_column_layout(cx));
                None
            }
            ResultRequest::SavedFilterChanged => None,

            // ---------- 引用页的纯面板态（取外键 / 开目标 属执行与导航，交回）----------
            ResultRequest::SetActiveReference(index) => {
                self.panel().update(cx, |p, cx| p.set_active_reference(index, cx));
                None
            }

            // ---------- 自动刷新配置（面板态）----------
            ResultRequest::SetAutoRefresh {
                enabled,
                interval_secs,
            } => {
                self.panel()
                    .update(cx, |p, cx| p.set_auto_refresh(enabled, interval_secs, cx));
                None
            }
            ResultRequest::ConfigureAutoRefresh => {
                self.panel()
                    .update(cx, |p, cx| p.open_auto_refresh_config(window, cx));
                None
            }
            ResultRequest::SetAutoRefreshStopOnError(on) => {
                self.panel()
                    .update(cx, |p, cx| p.set_auto_refresh_stop_on_error(on, cx));
                None
            }
            ResultRequest::ApplyAutoRefreshSettings => {
                self.panel()
                    .update(cx, |p, cx| p.apply_auto_refresh_settings(window, cx));
                None
            }
            ResultRequest::CloseAutoRefreshConfig => {
                self.panel()
                    .update(cx, |p, cx| p.close_auto_refresh_config(window, cx));
                None
            }
            ResultRequest::CopyColumnNames { names } => {
                let _ = self
                    .panel()
                    .update(cx, |p, cx| p.copy_column_names_from_list(names, window, cx));
                None
            }
            ResultRequest::ApplyCopyNamesOptions => {
                self.panel()
                    .update(cx, |p, cx| p.apply_copy_names_options(window, cx));
                None
            }
            ResultRequest::CloseCopyNamesOptions => {
                self.panel()
                    .update(cx, |p, cx| p.close_copy_names_options(window, cx));
                None
            }

            // ---------- 行编辑：回滚（3-6-4）----------
            // 纯面板态：丢弃 `Pending`（`Committed` / `Conflict` 是已发生的证据，不能清），
            // 无变更时提示「没有可撤销的变更」——旧 `editor_body.rs:341-365` 同口径。
            ResultRequest::RollbackPending => {
                let document = self.document(cx);
                let index = self.store.borrow().store().active_index(&document);
                let mut dropped = None;
                if let Some(index) = index {
                    let count = self
                        .store
                        .borrow()
                        .store()
                        .change_set(&document, index)
                        .map(|changes| changes.pending_count())
                        .unwrap_or(0);
                    self.store_mut()
                        .store_mut()
                        .mutate_change_set(&document, index, |changes| changes.discard_pending());
                    dropped = Some(count);
                }
                if dropped == Some(0) {
                    self.apply_write(PanelWrite::Notice("没有可撤销的变更".to_string()), cx);
                }
                self.resync(cx);
                None
            }

            // ---------- 行编辑：重置格 / 撤销 / 重做（3-6-5，纯本地）----------
            // 口径照旧宿主 `exec/row_ops.rs:167-203`（重置格）、`:328-428`（组合撤销重做）：
            // 都只动存储里的变更集 / 本地叠加层 / 双栈，**不发起执行、不写库**。
            ResultRequest::ResetCell { row, col } => {
                let document = self.document(cx);
                // 视图行 → 数据行必须在网格真值上翻译：排序 / 筛选后的视图行号
                // 直接当数据下标会改错行（旧宿主 `reference_of` 同口径）。
                let reference = self.main_grid().read(cx).delegate().reference_of(row);
                let applied = reference.is_some_and(|reference| {
                    let mut store = self.store_mut();
                    crate::editor_result_edit::reset_cell(store.store_mut(), &document, reference, col)
                });
                if applied {
                    self.resync(cx);
                }
                None
            }
            ResultRequest::UndoAction => {
                let document = self.document(cx);
                let applied = {
                    let mut store = self.store_mut();
                    crate::editor_result_edit::undo_edit(store.store_mut(), &document)
                };
                if applied {
                    self.resync(cx);
                }
                None
            }
            ResultRequest::RedoAction => {
                let document = self.document(cx);
                let applied = {
                    let mut store = self.store_mut();
                    crate::editor_result_edit::redo_edit(store.store_mut(), &document)
                };
                if applied {
                    self.resync(cx);
                }
                None
            }

            // ---------- 行增删复制（3-6-6，纯本地）----------
            // 口径照旧宿主 `exec/row_ops.rs:15-150`（新增 / 复制 / 删除）与 `:205-324`
            // （邻行复制）：只动本地叠加层 + 行级历史 / 变更集，**不发起执行、不写库**。
            ResultRequest::InsertRowBelow(anchor_view) => {
                let document = self.document(cx);
                // 锚点身份先翻译（`None` = 无选中，落点仍在末尾区段）
                let anchor = anchor_view
                    .and_then(|view| self.main_grid().read(cx).delegate().reference_of(view));
                let applied = {
                    let mut store = self.store_mut();
                    crate::editor_result_edit::insert_row(store.store_mut(), &document, anchor)
                };
                if applied {
                    self.resync(cx);
                }
                None
            }
            ResultRequest::DuplicateRow(view) => {
                let document = self.document(cx);
                let reference = self.main_grid().read(cx).delegate().reference_of(view);
                let applied = reference.is_some_and(|reference| {
                    let mut store = self.store_mut();
                    crate::editor_result_edit::duplicate_row(
                        store.store_mut(),
                        &document,
                        reference,
                    )
                });
                if applied {
                    self.resync(cx);
                }
                None
            }
            ResultRequest::DeleteRow(view) => {
                let document = self.document(cx);
                let reference = self.main_grid().read(cx).delegate().reference_of(view);
                let applied = reference.is_some_and(|reference| {
                    let mut store = self.store_mut();
                    crate::editor_result_edit::delete_row(store.store_mut(), &document, reference)
                });
                if applied {
                    self.resync(cx);
                }
                None
            }
            ResultRequest::CopyRowValuesFrom { row, above } => {
                let document = self.document(cx);
                // 源行 = 视图行 ±1（旧宿主同口径：首行没有上一行，末行 `reference_of` 返 `None`）
                let source_view = if above {
                    row.checked_sub(1)
                } else {
                    row.checked_add(1)
                };
                let target = self.main_grid().read(cx).delegate().reference_of(row);
                let source = source_view
                    .and_then(|view| self.main_grid().read(cx).delegate().reference_of(view));
                let written = match (target, source) {
                    (Some(target), Some(source)) => {
                        let mut store = self.store_mut();
                        crate::editor_result_edit::copy_row_values(
                            store.store_mut(),
                            &document,
                            target,
                            source,
                        )
                    }
                    _ => 0,
                };
                if written > 0 {
                    self.resync(cx);
                }
                None
            }

            // ---------- 落盘 / 外键取数 / 导航定位（M7-3-4b-2b-2）：宿主自己就能做 ----------
            // 这几条要的东西只有宿主有（保存对话框、连接身份、导航定位队列、系统默认程序），见
            // `editor_result_io` 文件头；都不下发给网关，也不回队列。
            ResultRequest::Export { format, all } => {
                // 【K5d-2b】四档（CSV / Parquet / JSON / XLSX）都先开参数窗，确认后仍走
                // `export_result`（保存对话框 + 写盘都在它里面）。SQL 文本档没有文件参数，
                // 规则层会把它们挡在弹窗之外，这里按原样直接导。
                if result_panel::export::DIALOG_FORMATS.contains(&format) {
                    // 分区列只能写真实列名：把当前结果集的表头带进弹窗当候选
                    let columns = {
                        let document = self.document(cx);
                        let store = self.store.borrow();
                        crate::editor_result_exec::active_entry(&store, &document)
                            .map(|entry| entry.columns.clone())
                            .unwrap_or_default()
                    };
                    let entity = cx.entity();
                    crate::export_dialog_view::ExportDialogView::open(
                        format,
                        columns,
                        Box::new(move |settings, window, cx| {
                            entity.update(cx, |host, cx| {
                                host.export_result(format, all, &settings, window, cx);
                            });
                        }),
                        window,
                        cx,
                    );
                } else {
                    let options = result_panel::export::ExportSettings::for_format(format);
                    self.export_result(format, all, &options, window, cx);
                }
                None
            }
            ResultRequest::LoadReferences {
                schema,
                table,
                visible_columns,
            } => {
                self.load_references(schema, table, visible_columns, cx);
                None
            }
            ResultRequest::OpenReferenceTarget { schema, table } => {
                self.open_reference_target(schema, table, cx);
                None
            }
            ResultRequest::SaveValue => {
                self.save_selected_value(window, cx);
                None
            }
            ResultRequest::OpenValueExternally => {
                self.open_selected_value_externally(cx);
                None
            }

            // ---------- 纯视图导航（M7-3-4b-2b-2）：行在内存里，不重查（见 `editor_result_nav`）----------
            ResultRequest::GoPage(target) => {
                self.go_page(target, cx);
                None
            }
            ResultRequest::GoRow(row) => {
                self.go_row(row, cx);
                None
            }

            // ---------- 打开设置页（M7-3-4b-2b-2）：面板不认识 settings crate ----------
            // 面板只入队请求，动作派发交给窗口（工作台已注册
            // `settings::commands::OpenResultPanelSettings` 的 handler，那里负责开设置窗口并
            // 定位到「结果集」节）。宿主在这里只把动作压进窗口，不自己开窗。
            ResultRequest::OpenResultPanelSettings => {
                window.dispatch_action(
                    Box::new(settings::commands::OpenResultPanelSettings),
                    cx,
                );
                None
            }

            // ---------- 【P1 接线】查看完整值：右键钩子只入队，带窗口的落地在这里 ----------
            // 钩子签名只有 `&mut App`；而选中格要同步到列浏览器高亮、值树（JSON / 图片）
            // 要在窗口可用时重建，所以真正打开值详情页的动作落到宿主这一层
            ResultRequest::InspectCell { row, col } => {
                self.panel()
                    .update(cx, |panel, cx| panel.inspect_cell(row, col, window, cx));
                None
            }

            // ---------- 下发筛选（M7-3-4b-2b-2b-3）：两段都要，本地先定稿再交回重查 ----------
            // 面板这条请求是「整列网格的即时过滤」与「下发到库里重查」两件事的合体：
            // - 保留部分（本地）：`set_filter_value_dispatch(requeue=false)` 立刻把关键词套到
            //   已抓行上，用户看到网格变化不等一次往返；`requeue=false` 是为了不再入队同一条
            //   请求（否则队列自喂，旧宿主注释记过这个坑）。
            // - 交回部分（下发）：`Some(request)` 交给执行出口，翻译层拼成
            //   `每列 CAST(...) LIKE '%词%'` 的语句、`NewSet` 在旁边开一份结果集。
            // 顺序固定：先本地定稿再交回——反过来的话，回执落新集时本地筛选会被覆盖一次。
            ResultRequest::PushdownFilter { value } => {
                let value = value.clone();
                self.panel().update(cx, |panel, cx| {
                    panel.set_filter_value_dispatch(&value, cx);
                });
                Some(ResultRequest::PushdownFilter { value })
            }
            ResultRequest::RunFilterAsQuery => {
                self.panel().update(cx, |panel, _cx| {
                    panel.mark_filter_submitted();
                });
                Some(ResultRequest::RunFilterAsQuery)
            }

            // ---------- 结果集二次分析（M7 刀 10）：宿主自己就能做 ----------
            // 右键「分析这份结果集…」→ delegate 钩子入队 `AnalysisCustom` → 这里开确认框
            // （钩子没有 `&mut Window`，开框只能在这里）；确认后回队一条 `Analysis { sql }`，
            // 由下一臂交给执行器（进程内 DuckDB 桥接表，不重跑源库）。
            ResultRequest::AnalysisCustom => {
                self.open_analysis_dialog(window, cx);
                None
            }
            ResultRequest::Analysis { sql } => {
                self.run_analysis(sql, cx);
                None
            }
            ResultRequest::EnterEngine => {
                if !self.engine_features_allowed(cx) {
                    self.notify_engine_disabled_by_setting(cx);
                } else {
                    self.open_enter_engine(window, cx);
                }
                None
            }
            ResultRequest::RequestInsightResultSet => {
                if !self.engine_features_allowed(cx) {
                    self.notify_engine_disabled_by_setting(cx);
                } else {
                    self.open_result_insight(window, cx);
                }
                None
            }
            ResultRequest::CompareComingSoon => {
                if !self.engine_features_allowed(cx) {
                    self.notify_engine_disabled_by_setting(cx);
                } else {
                    self.panel().update(cx, |panel, cx| {
                        panel.set_notice(Some(
                            "结果集集合对比窗口将在后续版本开放；当前版本不会进入旧的双栏对比模式。".to_string(),
                        ), cx);
                    });
                }
                None
            }

            // ---------- 执行类：交回（3-4b-2b / 3-5）----------
            // Refresh / FetchMore / FetchAll / CountRows /
            // RunFilterAsQuery / NavigateHistory(To) / ApplyFilterSettings /
            // CommitPending / RequestInsightColumn / OpenReferenceRows /
            // LocateError / RunGroupingQuery
            // （AskFetchAll 已在上方就地拦下：弹确认浮层是宿主的事，不进执行队列；
            //  AnalysisCustom / Analysis 已在上方就地落在宿主，见 `editor_result_analysis`）
            // （Export / LoadReferences / OpenReferenceTarget / SaveValue /
            //  OpenValueExternally 已在上方就地落在宿主，见 `editor_result_io`；
            //  GoPage / GoRow 见 `editor_result_nav`；OpenResultPanelSettings 已派发窗口动作；
            //  PushdownFilter 已在上方「先本地定稿再交回」）
            other => Some(other),
        }
    }

    /// 呈现切换后移交焦点：目标由面板按当前呈现给出（文本态 → 面板根，网格态 → 网格）。
    fn focus_after_presentation_switch(&self, window: &mut Window, cx: &mut App) {
        let target = self.panel().read(cx).presentation_focus_target(cx);
        window.focus(&target, cx);
    }

    /// 有全局 `Settings` 才写盘；缺省静默跳过（headless 用例不该写用户目录）。
    fn with_settings(&self, cx: &mut App, write: impl FnOnce(&mut App)) {
        if cx.has_global::<settings::model::Settings>() {
            write(cx);
        }
    }

    fn persist_open_tabs(&self, cx: &mut App) {
        let ids = self
            .panel()
            .read(cx)
            .open_tabs()
            .iter()
            .map(|tab| tab.id())
            .collect::<Vec<_>>()
            .join(",");
        self.with_settings(cx, |cx| {
            settings::SettingsService::set_result_panel_open_tabs(&ids, cx)
        });
    }

    fn persist_stats_items(&self, cx: &mut App) {
        let ids = self.panel().read(cx).stats_items_ids();
        self.with_settings(cx, |cx| {
            settings::SettingsService::set_result_panel_stats_items(&ids, cx)
        });
    }

    fn persist_show_filter_panel(&self, cx: &mut App) {
        let show = self.panel().read(cx).show_filter_panel();
        self.with_settings(cx, |cx| {
            settings::SettingsService::set_result_panel_show_filter_panel(show, cx)
        });
    }

    fn persist_group_sort(&self, cx: &mut App) {
        let id = self.panel().read(cx).group_sort_id();
        self.with_settings(cx, |cx| {
            settings::SettingsService::set_result_panel_group_sort(id, cx)
        });
    }

    fn persist_group_duplicates_only(&self, cx: &mut App) {
        let on = self.panel().read(cx).group_duplicates_only_value();
        self.with_settings(cx, |cx| {
            settings::SettingsService::set_result_panel_group_duplicates_only(on, cx)
        });
    }

    /// 【M7 刀 10】打开「自定义分析 SQL」确认框。
    ///
    /// 入口只有一条（结果集标签 / 网格右键的「分析这份结果集…」）：分析对象就是**当前
    /// 活动的那份结果**，不另选。默认 SQL 取模型层的 `CUSTOM_DEFAULT_SQL`——里面带
    /// `{table}` 占位符，表名由执行器替换，界面不拼串。确认后回队一条 `Analysis { sql }`，
    /// 由 [`Self::run_analysis`] 在后台跑；取消什么都不做。
    fn open_analysis_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let document = self.document(cx);
        let usable = {
            let store = self.store.borrow();
            store
                .active(&document)
                .is_some_and(|entry| entry.has_grid() && !entry.failed())
        };
        if !usable {
            self.panel().update(cx, |panel, cx| {
                panel.set_notice(
                    Some("没有可分析的结果（空结果 / 失败回执不参与分析）".to_string()),
                    cx,
                )
            });
            return;
        }
        let rows = {
            let store = self.store.borrow();
            store
                .active(&document)
                .map(|entry| entry.row_count())
                .unwrap_or(0)
        };

        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(result_panel::analysis::CUSTOM_PLACEHOLDER)
                .default_value(result_panel::analysis::CUSTOM_DEFAULT_SQL)
        });
        let host = cx.entity();
        let hint = result_panel::analysis::custom_hint(rows, 0);
        let input_for_dialog = input.clone();
        let input_for_run = input.clone();
        let host_for_run = host.clone();

        window.open_dialog(cx, move |dialog, _window, cx| {
            let muted = cx.theme().colors.muted_foreground;
            let cancel = Button::new("analysis-custom-cancel")
                .secondary()
                .small()
                .label("取消")
                .on_click(|_, window, cx| window.close_dialog(cx));
            let run = Button::new("analysis-custom-run")
                .with_variant(ButtonVariant::Primary)
                .small()
                .label("运行分析")
                .on_click({
                    let host = host_for_run.clone();
                    let input = input_for_run.clone();
                    move |_, window, cx| {
                        let sql = input.read(cx).value().to_string();
                        window.close_dialog(cx);
                        // 【S9c】源库档且还有没取回的行：先问一句「已抓 N 行 / 取全量」，
                        // 默认「已抓」（现状行为、快）；选全量才起任务重跑源库。
                        match host.read(cx).full_offer(cx) {
                            Some(offer) => open_full_offer_dialog(&host, offer, sql, window, cx),
                            None => host.update(cx, |host, cx| host.run_analysis(sql, cx)),
                        }
                    }
                });
            dialog.title(result_panel::analysis::CUSTOM_TITLE).child(
                div()
                    .v_flex()
                    .w_full()
                    .min_w(rems(34.0))
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(SharedString::from(hint.clone())),
                    )
                    .child(Input::new(&input_for_dialog))
                    .child(div().text_xs().text_color(muted).child(SharedString::from(
                        "`{table}` 指当前结果已抓到的行；执行在本地 DuckDB 上，不重跑源库，结果落成新的一份。",
                    )))
                    .child(
                        div()
                            .h_flex()
                            .w_full()
                            .justify_end()
                            .gap_2()
                            .child(cancel)
                            .child(run),
                    ),
            )
        });
    }

    /// 设置开关是分析 / 洞察 / 对比的统一防御闸；按钮禁用只是第一层。
    fn engine_features_allowed(&self, cx: &App) -> bool {
        settings::SettingsService::get(cx)
            .result_panel
            .allow_engine_features
    }

    fn notify_engine_disabled_by_setting(&mut self, cx: &mut Context<Self>) {
        self.panel().update(cx, |panel, cx| {
            panel.set_notice(Some(
                "结果集分析引擎能力已关闭；可在设置中开启「允许结果集进入分析引擎」。"
                    .to_string(),
            ), cx);
        });
    }

    /// 把当前已完整取得的本地结果同步物化为系统临时表；供已抓完或本地 spill 的洞察入口复用。
    ///
    /// 源库仍有后续分段时，[`Self::open_result_insight`] 会直接传递源查询和文档会话，
    /// 不进入这里的内存物化。分析命名窗使用 [`Self::engine_materialize_job`]，在用户确认
    /// 表名和去处后才启动源库续取、复制或内存写入。
    fn materialize_current_for_engine(
        &self,
        cx: &mut Context<Self>,
    ) -> Result<EngineMaterialization, String> {
        let document = self.document(cx);
        let prepared: Result<
            (result_panel::analysis::AnalysisRequest, String, Option<String>),
            String,
        > = {
            let store = self.store.borrow();
            let Some(entry) = store.active(&document) else {
                return Err("没有可送进分析引擎的结果".to_string());
            };
            if !entry.has_grid() || entry.failed() {
                Err("这份结果没有可取的行".to_string())
            } else if entry.has_more && entry.channel == ExecChannel::Source {
                Err("这份结果还没取完：先「获取全部数据」再进入分析引擎（否则落的只是一段）"
                    .to_string())
            } else {
                let index = store.store().active_index(&document).unwrap_or(0);
                result_panel::analysis::request_for(
                    entry,
                    entry.sql.clone(),
                    None,
                    shared::StoragePref::Auto,
                    index,
                )
                .map(|request| (request, entry.sql.clone(), entry.title.clone()))
                .map_err(|error| format!("读取结果集失败：{error}"))
            }
        };
        let (request, sql, title) = prepared?;
        let label = {
            let index = self
                .store
                .borrow()
                .store()
                .active_index(&document)
                .unwrap_or(0);
            title.unwrap_or_else(|| format!("结果集{}", index + 1))
        };
        let staging = crate::editor_result_analysis::staging_table_name(&label);
        crate::editor_result_analysis::materialize_named(&request, &staging).map_err(
            |reason| format!("灌入本地表失败：{reason}"),
        )?;
        Ok(EngineMaterialization {
            sql,
            label,
            staging,
        })
    }

    /// 把来源 SQL 预填到新的 SQL 编辑器 Tab；不自动执行。
    fn open_sql_in_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(port) = self.open_result_sql.clone() else {
            self.panel().update(cx, |panel, cx| {
                panel.set_notice(Some("当前宿主未接入 SQL 编辑器".to_string()), cx);
            });
            return;
        };

        let (sql, connection) = {
            let sql = self
                .panel()
                .read(cx)
                .origin_sql()
                .unwrap_or_default()
                .trim()
                .to_string();
            let document = self.document(cx);
            let connection = self
                .store
                .borrow()
                .active(&document)
                .and_then(|entry| entry.connection.clone());
            (sql, connection)
        };

        if sql.is_empty() {
            self.panel().update(cx, |panel, cx| {
                panel.set_notice(Some("没有可打开的来源 SQL".to_string()), cx);
            });
            return;
        }

        if let Err(error) = port(&sql, connection.as_deref(), window, cx) {
            self.panel().update(cx, |panel, cx| {
                panel.set_notice(Some(format!("在 SQL 编辑器打开失败：{error}")), cx);
            });
        }
    }

    /// 构造命名确认后才执行的结果集物化作业。
    ///
    /// 这里只做能力检查和数据所有权提取：源库未取完时走分段续取内核；已有落表档时用
    /// CTAS 复制；内存档才构造 `AnalysisRequest` 并在后台逐批写入。不得在命名弹窗前
    /// 同步搬运数据，也不要求用户先手动抓完全部分页。
    fn engine_materialize_job(
        &self,
        cx: &App,
    ) -> Result<(String, String, EngineMaterializeJob), String> {
        let document = self.document(cx);
        let store = self.store.borrow();
        let Some(entry) = store.active(&document) else {
            return Err("没有可送进分析引擎的结果".to_string());
        };
        if !entry.has_grid() || entry.failed() {
            return Err("这份结果没有可取的行".to_string());
        }

        let index = store.store().active_index(&document).unwrap_or(0);
        let label = entry
            .title
            .clone()
            .unwrap_or_else(|| format!("结果集{}", index + 1));
        let formula = entry.sql.clone();
        let staging_label = label.clone();

        if entry.has_more && entry.channel == ExecChannel::Source {
            let conn_id = entry
                .connection
                .clone()
                .ok_or_else(|| "这份结果没有绑定源连接，无法续取全量数据".to_string())?;
            let sql = entry.sql.clone();
            let session_id = Some(document.as_str().to_string());
            let task_label = label.clone();
            let job = EngineMaterializeJob::new(move |task| {
                task.set_running(
                    shared::task::TaskProgress::new("全量取数并落表")
                        .with_note(format!("正在从源库续取「{task_label}」…")),
                );
                crate::editor_result_analysis::materialize_source_blocking(
                    crate::editor_result_analysis::SourceMaterializeJob {
                        conn_id,
                        sql,
                        label: task_label,
                        session_id,
                        schema: None,
                    },
                    task,
                )
                .map(|(table, rows)| MaterializedTable { table, rows })
            });
            return Ok((label, formula, job));
        }

        if let Some(source_table) = entry.source.spill_table() {
            let source_table = source_table.to_string();
            let rows = Some(entry.source.len() as u64);
            let job = EngineMaterializeJob::new(move |task| {
                task.set_running(
                    shared::task::TaskProgress::new("复制结果落表")
                        .with_note("正在复用本地完整结果表…".to_string()),
                );
                let target = crate::editor_result_analysis::staging_table_name(&staging_label);
                crate::editor_result_analysis::copy_result_table_named(&source_table, &target)?;
                Ok(MaterializedTable { table: target, rows })
            });
            return Ok((label, formula, job));
        }

        let request = result_panel::analysis::request_for(
            entry,
            entry.sql.clone(),
            None,
            shared::StoragePref::Auto,
            index,
        )
        .map_err(|error| format!("读取结果集失败：{error}"))?;
        let rows = Some(request.rows.len() as u64);
        let job = EngineMaterializeJob::new(move |task| {
            task.set_running(
                shared::task::TaskProgress::new("写入本地表")
                    .with_note(format!("正在把 {} 行写入分析库…", request.rows.len())),
            );
            let target = crate::editor_result_analysis::staging_table_name(&staging_label);
            crate::editor_result_analysis::materialize_named(&request, &target)?;
            Ok(MaterializedTable { table: target, rows })
        });
        Ok((label, formula, job))
    }

    /// 【进入分析引擎】先打开命名窗口；用户确认后才在后台全量物化并落临时 / 持久表。
    fn open_enter_engine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(port) = self.engine_table.clone() else {
            self.panel().update(cx, |panel, cx| {
                panel.set_notice(Some("未接入「进入分析引擎」入口".to_string()), cx)
            });
            return;
        };
        let (label, formula, job) = match self.engine_materialize_job(cx) {
            Ok(plan) => plan,
            Err(reason) => {
                self.panel()
                    .update(cx, |panel, cx| panel.set_notice(Some(reason), cx));
                return;
            }
        };
        port(
            workbench::components::engine_table_dialog::EngineTableAsk {
                label,
                kind: engine::persistence::analysis_table_sources::TableSourceKind::Result,
                formula,
                seed: workbench::components::engine_table_dialog::EngineTableSeed::Job(job),
            },
            window,
            cx,
        );
    }

    /// 【结果集洞察】打开既有洞察探查窗。
    ///
    /// 源库结果仍有后续分段时，把实际 SQL 与文档会话交给洞察侧，在用户确认字段 / WHERE /
    /// 取样参数后再全量续取落表；已完整位于本地的结果继续走内存 / spill 物化复制。
    /// 洞察表不打开用户命名对话框，也不登记为数据对象面板中的普通表源。
    fn open_result_insight(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(port) = self.insight_result_set.clone() else {
            self.panel().update(cx, |panel, cx| {
                panel.set_notice(Some("未接入结果集洞察入口".to_string()), cx)
            });
            return;
        };

        let source_seed: Result<
            Option<workbench::editor_seam::InsightResultSetSeed>,
            String,
        > = {
            let document = self.document(cx);
            let store = self.store.borrow();
            match store.active(&document) {
                None => Err("没有可送进洞察的结果".to_string()),
                Some(entry) if !entry.has_grid() || entry.failed() => {
                    Err("这份结果没有可取的行".to_string())
                }
                Some(entry) if entry.has_more && entry.channel == ExecChannel::Source => {
                    let index = store.store().active_index(&document).unwrap_or(0);
                    let label = entry
                        .title
                        .clone()
                        .unwrap_or_else(|| format!("结果集{}", index + 1));
                    match entry.connection.clone() {
                        None => Err("这份结果没有绑定源连接，无法续取全量数据".to_string()),
                        Some(conn_id) => Ok(Some(
                            workbench::editor_seam::InsightResultSetSeed::SourceQuery {
                                conn_id,
                                sql: entry.sql.clone(),
                                label,
                                session_id: document.as_str().to_string(),
                                // 与分析物化一致：同一文档物理会话通常保留 search path；
                                // 会话重建后的 schema 快照补齐留给后续会话身份收口。
                                schema: None,
                            },
                        )),
                    }
                }
                Some(_) => Ok(None),
            }
        };

        let source_seed = match source_seed {
            Ok(seed) => seed,
            Err(reason) => {
                self.panel()
                    .update(cx, |panel, cx| panel.set_notice(Some(reason), cx));
                return;
            }
        };

        if let Some(seed) = source_seed {
            port(seed, window, cx);
            return;
        }

        let materialized = match self.materialize_current_for_engine(cx) {
            Ok(materialized) => materialized,
            Err(reason) => {
                self.panel()
                    .update(cx, |panel, cx| panel.set_notice(Some(reason), cx));
                return;
            }
        };
        port(
            workbench::editor_seam::InsightResultSetSeed::ReadyTable {
                table: materialized.staging,
                label: materialized.label,
            },
            window,
            cx,
        );
    }

    /// 【M7 刀 10】跑一条分析 SQL：物化当前结果 → 进程内 DuckDB 执行 → 后台回来落新集。
    ///
    /// 同步阻塞副作用（建表 + 查询）压在 `background_executor` 上，UI 线程只收结果；
    /// 回执按 `Placement::Analysis` 落位——`entry_of` 会置 `analysis` 标记，标签徽标说「分析」，
    /// 刷新 / 取段在 `editor_result_exec::plan` 里被拒（分析对象的临时表早就不在了）。
    fn run_analysis(&mut self, sql: String, cx: &mut Context<Self>) {
        let document = self.document(cx);
        let prepared = {
            let store = self.store.borrow();
            store.active(&document).and_then(|entry| {
                if !entry.has_grid() || entry.failed() {
                    return None;
                }
                let index = store.store().active_index(&document).unwrap_or(0);
                Some(result_panel::analysis::request_for(
                    entry,
                    sql.clone(),
                    None,
                    shared::StoragePref::Auto,
                    index,
                ))
            })
        };
        let request = match prepared {
            Some(Ok(request)) => request,
            Some(Err(error)) => {
                self.panel().update(cx, |panel, cx| {
                    panel.set_notice(Some(format!("读取结果集失败：{error}")), cx)
                });
                return;
            }
            None => {
                self.panel().update(cx, |panel, cx| {
                    panel.set_notice(Some("没有可分析的结果".to_string()), cx)
                });
                return;
            }
        };
        self.panel()
            .update(cx, |panel, cx| panel.set_notice(Some("分析中…".to_string()), cx));

        // 【S9】挂既有任务层（`shared::task`）：宿主同时只跑一条分析——
        // 结果按原槽位回挂，两条抢同一槽位没有意义，所以新发起先取消旧的那条。
        if let Some(previous) = self.analysis_task.take() {
            previous.cancel();
        }
        let task = shared::task::TaskHandle::new();
        let task_id = task.id();
        self.analysis_task = Some(task.clone());
        self.panel().update(cx, |panel, cx| {
            panel.set_notice(Some(format!("分析中…（任务 {task_id}）")), cx)
        });

        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let outcome = executor
                .spawn(async move { crate::editor_result_analysis::run(&request, &task) })
                .await;
            let _ = this.update(cx, |host, cx| host.analysis_done(document, sql, outcome, false, cx));
        })
        .detach();
    }

    /// 【S9c】当前活动结果是否「源库档 + 还有未取回的行 + 有连接」。
    ///
    /// 只对源库档提这条：它问的是「要不要把源库全量拉回本地再分析」，而分析档的数据
    /// 本来就在本地 DuckDB 上——它的续取走结果区自己的「取下一段」，不需要这条兜底。
    /// 已取完的结果再问一遍只是骚扰。
    fn full_offer(&self, cx: &App) -> Option<FullOffer> {
        let document = self.document(cx);
        let store = self.store.borrow();
        let entry = store.active(&document)?;
        if !entry.has_more
            || entry.channel != ExecChannel::Source
            || !entry.has_grid()
            || entry.failed()
        {
            return None;
        }
        let index = store.store().active_index(&document).unwrap_or(0);
        Some(FullOffer {
            rows: entry.row_count(),
            conn: entry.connection.clone()?,
            sql: entry.sql.clone(),
            label: entry
                .title
                .clone()
                .unwrap_or_else(|| format!("结果集 #{}", index + 1)),
        })
    }

    /// 【S9c】跑「源库全量」分析：源库 SQL 全部行取回 → 灌本地表 → 跑分析 SQL → 落新集。
    ///
    /// 与 [`Self::run_analysis`] 共用 `analysis_task` 槽（宿主同时只跑一条）；
    /// 全程一条任务句柄，进度与三出口都走既有任务层。
    fn run_source_full_analysis(&mut self, sql: String, cx: &mut Context<Self>) {
        let document = self.document(cx);
        let Some(offer) = self.full_offer(cx) else {
            self.panel().update(cx, |panel, cx| {
                panel.set_notice(Some("没有可全量分析的结果".to_string()), cx)
            });
            return;
        };
        // 传输预算：用户设置里的 MB 值 → 字节（下限 1 MB）。撞线时任务停在
        // `AwaitingInput`，由 `watch_analysis_pause` 弹三出口暂停卡。
        let budget_bytes =
            (settings::SettingsService::fetch_budget_mb(cx).max(1) as u64) * 1024 * 1024;
        if let Some(previous) = self.analysis_task.take() {
            previous.cancel();
        }
        let task = shared::task::TaskHandle::new();
        let task_id = task.id();
        self.analysis_task = Some(task.clone());
        self.panel().update(cx, |panel, cx| {
            panel.set_notice(Some(format!("全量取数中…（任务 {task_id}）")), cx)
        });

        let request = crate::editor_result_analysis::SourceFullRequest {
            conn_id: offer.conn,
            // K11：一个编辑器一个会话，结果集共用它的会话——取数就走这条会话的连接
            session_id: Some(document.as_str().to_string()),
            source_sql: offer.sql,
            label: offer.label,
            analysis_sql: sql.clone(),
            budget_bytes,
        };
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let outcome = executor
                .spawn(async move {
                    crate::editor_result_analysis::run_source_full_blocking(request, task)
                })
                .await;
            let _ = this.update(cx, |host, cx| host.analysis_done(document, sql, outcome, true, cx));
        })
        .detach();
        self.watch_analysis_pause(cx);
    }

    /// 【S9c-2b】盯住那条分析任务：一旦停在 `AwaitingInput` 就挂出暂停卡问句。
    ///
    /// 任务状态在共享锁里，不会自己驱动重绘，所以要起一个 150 ms 的 tick（洞察侧
    /// `InsightView::active_task` 同手法）。终态或句柄没了就退出。
    fn watch_analysis_pause(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
                let alive = this.update(cx, |host, cx| {
                    let Some(task) = host.analysis_task.clone() else {
                        return false;
                    };
                    match task.state() {
                        shared::task::TaskState::AwaitingInput(ask) => {
                            // 同一任务只弹一次：任务可能被重绘很多帧
                            if host.pause_shown != Some(task.id()) {
                                host.pause_shown = Some(task.id());
                                host.analysis_pause = Some(ask);
                                cx.notify();
                            }
                            true
                        }
                        state if state.is_terminal() => {
                            host.analysis_pause = None;
                            false
                        }
                        _ => true,
                    }
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// 【S9c-2b】三出口暂停卡：继续拉完 / 就到这里 / 取消。
    ///
    /// 不可逃逸（`overlay_closable(false)` + `keyboard(false)`）：点了外部或按 ESC 都
    /// 不该把任务晾在那儿等答案；真被关掉时按「就到这里」兜底（`on_close`）。
    pub(crate) fn open_pause_dialog(
        &mut self,
        ask: shared::task::AwaitInput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self.analysis_task.clone() else {
            return;
        };
        window.open_dialog(cx, move |dialog, _window, cx| {
            let muted = cx.theme().colors.muted_foreground;
            let task_continue = task.clone();
            let task_stop = task.clone();
            let task_cancel = task.clone();
            let task_close = task.clone();
            let continue_button = Button::new("analysis-pause-continue")
                .secondary()
                .small()
                .label("继续拉完")
                .on_click(move |_, window, cx| {
                    task_continue.answer(shared::task::ContinueDecision::Continue);
                    window.close_dialog(cx);
                });
            let stop_button = Button::new("analysis-pause-stop")
                .secondary()
                .small()
                .label("就到这里")
                .on_click(move |_, window, cx| {
                    task_stop.answer(shared::task::ContinueDecision::StopHere);
                    window.close_dialog(cx);
                });
            let cancel_button = Button::new("analysis-pause-cancel")
                .secondary()
                .small()
                .label("取消")
                .on_click(move |_, window, cx| {
                    // 先置取消位（执行方每段前查它），再投答案让等待中的轮询立刻退出
                    task_cancel.cancel();
                    task_cancel.answer(shared::task::ContinueDecision::Cancel);
                    window.close_dialog(cx);
                });
            let note = ask.note.clone().unwrap_or_default();
            dialog
                .title("取数暂停")
                .overlay_closable(false)
                .keyboard(false)
                .on_close(move |_, _, _| {
                    // 关掉了（焦点丢失等）：按「就到这里」兜底，别让任务永远等
                    task_close.answer(shared::task::ContinueDecision::StopHere);
                })
                .child(
                    div()
                        .v_flex()
                        .w_full()
                        .min_w(rems(34.0))
                        .gap_2()
                        .child(div().text_sm().child(SharedString::from(ask.question.clone())))
                        .child(div().text_xs().text_color(muted).child(SharedString::from(note)))
                        .child(
                            div()
                                .h_flex()
                                .w_full()
                                .justify_end()
                                .gap_2()
                                .child(cancel_button)
                                .child(stop_button)
                                .child(continue_button),
                        ),
                )
        });
    }

    /// 【S9】取消正在跑的那条分析（阶段之间生效，见 `editor_result_analysis` 文件头）。
    ///
    /// 返回是否真有一条在跑：没有在跑就不假装取消了什么。
    pub fn cancel_analysis(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(task) = self.analysis_task.take() else {
            return false;
        };
        if task.state().is_terminal() {
            return false;
        }
        task.cancel();
        self.panel().update(cx, |panel, cx| {
            panel.set_notice(Some("分析已取消".to_string()), cx)
        });
        true
    }

    /// 分析回执落新集（后台线程回来调；`document` / `sql` 是发起时的那一份）。
    ///
    /// `full` 区分两条来源：`false` = 就地分析已抓行；`true` = 源库全量取数后分析。
    /// 只有提示文案不同，落位 / 标记完全一致（都是「分析」）。
    fn analysis_done(
        &mut self,
        document: DocumentId,
        sql: String,
        outcome: Result<AnalysisOutcome, String>,
        full: bool,
        cx: &mut Context<Self>,
    ) {
        // 【S9】收尾：字段里那条已到终态就清掉（期间又发起新任务时字段是新句柄，不动它）
        if let Some(task) = &self.analysis_task
            && task.state().is_terminal()
        {
            self.analysis_task = None;
        }
        match outcome {
            Ok(outcome) => {
                let rows = outcome.table.rows().len();
                let envelope = Envelope::new(
                    document.as_str().to_string(),
                    "analysis",
                    Some(outcome.elapsed_ms),
                    Outcome::Table(outcome.table),
                )
                .with_meta(ExecMeta {
                    sql,
                    connection: None,
                    channel: ExecChannel::Source,
                    placement: Placement::Analysis,
                    affected_rows: None,
                    has_more: false,
                    audit: None,
                    // 本地二次分析的结果在 DuckDB 里，不走"落本地表"这一跳
                    spill: None,
                });
                self.store_mut().record(envelope);
                // 切到新落的那份：分析是用户主动要的第二份结果，不切过去等于白跑
                self.resync(cx);
                let text = if full {
                    format!(
                        "全量分析完成：{rows} 行 · {} ms（源库取 {} 行）",
                        outcome.elapsed_ms, outcome.bridged_rows
                    )
                } else {
                    format!(
                        "分析完成：{rows} 行 · {} ms（桥接 {} 行，按列族落 Arrow 类型）",
                        outcome.elapsed_ms, outcome.bridged_rows
                    )
                };
                self.panel()
                    .update(cx, |panel, cx| panel.set_notice(Some(text), cx))
            }
            Err(message) => {
                self.panel().update(cx, |panel, cx| {
                    // 取消不是失败：两句话分开说，用户才分得清是自己叫停还是出错了
                    let text = if message == "已取消" {
                        "分析已取消".to_string()
                    } else {
                        format!("分析失败：{message}")
                    };
                    panel.set_notice(Some(text), cx)
                });
            }
        }
    }
}

/// 【S9c】「分析范围」二选一询问框：已抓 N 行（默认、快） / 取全量再分析（重跑源库）。
///
/// 只在 `full_offer` 命中时弹（源库档 + 还有未取回的行）；两个按钮分别回到
/// [`EditorResultHost::run_analysis`] 与 [`EditorResultHost::run_source_full_analysis`]。
fn open_full_offer_dialog(
    host: &Entity<EditorResultHost>,
    offer: FullOffer,
    sql: String,
    window: &mut Window,
    cx: &mut App,
) {
    let host = host.clone();
    let rows = offer.rows;
    window.open_dialog(cx, move |dialog, _window, cx| {
        let muted = cx.theme().colors.muted_foreground;
        let host = host.clone();
        let sql = sql.clone();
        let host_full = host.clone();
        let sql_full = sql.clone();
        let cancel = Button::new("analysis-full-cancel")
            .secondary()
            .small()
            .label("取消")
            .on_click(|_, window, cx| window.close_dialog(cx));
        let partial = Button::new("analysis-full-partial")
            .secondary()
            .small()
            .label(format!("只用已抓 {rows} 行"))
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                let sql = sql.clone();
                host.update(cx, |host, cx| host.run_analysis(sql, cx));
            });
        let full = Button::new("analysis-full-all")
            .with_variant(ButtonVariant::Primary)
            .small()
            .label("取全量再分析")
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                let sql = sql_full.clone();
                host_full.update(cx, |host, cx| host.run_source_full_analysis(sql, cx));
            });
        dialog.title("分析范围").child(
            div()
                .v_flex()
                .w_full()
                .min_w(rems(34.0))
                .gap_2()
                .child(div().text_xs().text_color(muted).child(SharedString::from(format!(
                    "这份结果还有没取回的行（当前已抓 {rows} 行）。\
                     取全量会重新跑一遍源库那条 SQL、把全部行取回再分析——\
                     覆盖完整，但行多时要等，期间可在提示条看到进度。"
                ))))
                .child(
                    div()
                        .h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(cancel)
                        .child(partial)
                        .child(full),
                ),
        )
    });
}
