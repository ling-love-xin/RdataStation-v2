//! 面板保活 / 装配与工作区初始化。
//!
//! 自 `view.rs` 拆分（行为不变）。

use super::*;
// 宿主能力 trait：取当前项目快照（`Shared::current_project` 是本 trait 的方法）。
use connection_dialog::host::ConnectionDialogHost as _;

/// 数据对象清单的**指纹**：任一维变化都说明清单可能过期。
///
/// 刻意只放「便宜且稳定」的维度：比较在后台泵里做，取一个计数 + 读几份内存快照，
/// 不含任何读盘 / 打开库文件（那些留给面板自己 refresh 时做一次）。
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct DataObjectsSignature {
    /// 进程单例里的结果集（`tmp_q_`）个数
    result_sets: usize,
    /// 「加源」加载过的文件视图个数（catalog 不算：库文件进出由路径维承担）
    file_views: usize,
    /// 已连接的连接个数（源库表段的行数）
    connected: usize,
    /// 资产行个数
    assets: usize,
    /// 项目根（切项目 = 分析库整个换一份）
    project: Option<String>,
}

/// 资产数变了要不要提示「`project` 里的视图是旧的」。
///
/// 两个条件缺一不可：`project` 已挂载（没挂就没有"旧视图"可言）、资产数真的变了
/// （其它维度变化与内置源视图无关）。提示只**告知**，不代用户重挂——v4 定的是
/// 「资产变化只通知」。
pub(crate) fn stale_assets_notice(
    previous: usize,
    current: usize,
    project_mounted: bool,
) -> Option<&'static str> {
    (project_mounted && previous != current).then_some(
        "资产登记变了：`project` 源里的视图还是旧的，右键「只取最新版（一个资产一张）」重挂即可",
    )
}
impl WorkbenchView {
    /// 清单一共能在哪些地方过期：把**当前现实**拍成一个指纹（主线程，纯读内存）。
    fn data_objects_signature(&self, result_sets: usize) -> DataObjectsSignature {
        let shared = &self.shared;
        DataObjectsSignature {
            result_sets,
            file_views: engine::duckdb::file_view::file_view_count(),
            connected: shared
                .connections
                .borrow()
                .iter()
                .filter(|item| item.connected)
                .count(),
            assets: shared.data_object_assets.borrow().len(),
            project: shared
                .project
                .borrow()
                .as_ref()
                .map(|project| project.root.to_string_lossy().to_string()),
        }
    }

    /// 数据对象清单的**指纹泵**（装配期一次）。
    ///
    /// 为什么必须有：清单的三类变化发生在工作台**拿不到回调**的地方——`tmp_q_` 由引擎建表
    /// （编辑器只拿到表名）、连接态由导航侧改、资产由资产面板推快照。生产者散在五处以上，
    /// 逐个埋点必漏；这里比一个廉价指纹，变了只发「清单过期」信号（`data_objects_epoch`），
    /// **重取仍由面板自己做**（面板可能没开、也不该被宿主代劳）。
    ///
    /// 取两个计数在**后台线程**：`list_result_sets` 要拿进程 DuckDB 的锁，长查询期间会被
    /// 拦住——挡后台线程可以，挡 UI 线程不行（与 `persist_pump` 同一条纪律）。
    pub(super) fn ensure_data_objects_pump(&mut self, cx: &mut Context<Self>) {
        if self.data_objects_pump.is_some() {
            return;
        }
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |_this, cx| {
            loop {
                // 0.4 s 一拍 + 「同一新指纹连着两拍才认账」= 300–500 ms 去抖：
                // 一次写入常常连闪好几个中间态（文件先落、视图后建），逐拍刷新会让面板抖。
                // 代价是变化最迟 ~0.8 s 上屏，比原来的 1 s 定拍还略快。
                executor.timer(std::time::Duration::from_millis(400)).await;
                // 后台线程：两次 information_schema 查询（内存库，毫秒级）
                let result_sets = engine::analysis::result_set::list_result_sets()
                    .map(|sets| sets.len())
                    .unwrap_or_default();
                // 内置 `project` 源挂没挂：挂着的视图是「上次资产清单」的快照，不会自己更新
                let project_mounted =
                    engine::duckdb::file_source::schema_exists("project").unwrap_or(false);
                let alive = weak
                    .update(cx, |this, cx| {
                        let signature = this.data_objects_signature(result_sets);
                        // 基线：首次只记，不刷新也不通知（面板构造时已经取过一次）
                        let Some(published) = this.data_objects_sig.clone() else {
                            this.data_objects_sig = Some(signature);
                            return;
                        };
                        if published == signature {
                            // 回到稳定态：中间态作废
                            this.data_objects_pending_sig = None;
                            return;
                        }
                        if this.data_objects_pending_sig.as_ref() != Some(&signature) {
                            // 第一拍看见新指纹：先记下，等下一拍确认
                            this.data_objects_pending_sig = Some(signature);
                            return;
                        }
                        this.data_objects_pending_sig = None;
                        this.data_objects_sig = Some(signature.clone());
                        this.shared.mark_data_objects_dirty(cx);
                        // 资产变了只**告知**，不代用户重挂（v4：内置源不自动覆盖视图）。
                        if let Some(notice) =
                            stale_assets_notice(published.assets, signature.assets, project_mounted)
                        {
                            this.shared.say(notice, cx);
                        }
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        });
        self.data_objects_pump = Some(task);
    }

    /// 源行展开列举的**回执泵**（装配期一次，0.3 s 一拍）。
    ///
    /// 列举本身在 worker 线程（[`crate::services::source_kids_jobs`]）：远端库的
    /// catalog → schema → 表是网络往返，放 UI 线程上每展开一个源就顿一下。
    /// 这里只做两件事：取走回执、写回面板缓存（面板可能已经收起/关闭，写回无害）。
    ///
    /// 节奏 0.3 s 而不是 1 s：展开是**用户刚点的**动作，「点了立刻看见表」是体感底线，
    /// 一秒的空白会被读成「没反应」。无任务时整拍只是一次加锁读，代价可忽略。
    pub(super) fn ensure_source_kids_pump(&mut self, cx: &mut Context<Self>) {
        if self.source_kids_pump.is_some() {
            return;
        }
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |_this, cx| {
            loop {
                executor.timer(std::time::Duration::from_millis(300)).await;
                let alive = weak
                    .update(cx, |this, cx| {
                        // 导出回执（铁律 E 组第 25 条）：写盘在后台线程，结果在这里进状态栏。
                        // 与展开回执同拍取，免得再养一口循环。
                        for outcome in crate::services::export_jobs::take_outcomes() {
                            if outcome.ok {
                                this.shared.say(outcome.note, cx);
                            } else {
                                this.shared.say_error(outcome.note, cx);
                            }
                        }
                        // 先取空再逐个写回：写回会 notify，不能让回执在锁里跑渲染
                        let outcomes = crate::services::source_kids_jobs::take_outcomes();
                        if outcomes.is_empty() {
                            return;
                        }
                        let Some(tab) = this.right_data_objects_tab.clone() else {
                            // 面板还没建（从未打开过）：回执直接丢，展开态也不存在
                            return;
                        };
                        for outcome in outcomes {
                            tab.update(cx, |tab, cx| tab.apply_kids(outcome, cx));
                        }
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        });
        self.source_kids_pump = Some(task);
    }

    /// 启动「活动文档跟踪」泵（装配期一次，0.3 s 一拍）。
    ///
    /// 为什么要有个泵：工作集是**按文档**记的，而面板只拿到 `Shared`——活动文档的真相在
    /// 接缝（`EditorGateway::active`，切标签 / 点 tab 都会改它）。切标签不产生事件，
    /// 所以这里只做一件极便宜的事：比对一个钥匙（一次 `RefCell` 读，不查库不读盘）。
    ///
    /// 变了才 `notify`：面板在 render 里比对版本号，再用 `defer_in` 做换工作集（那一步要读盘）。
    pub(super) fn ensure_document_pump(&mut self, cx: &mut Context<Self>) {
        if self.document_pump.is_some() {
            return;
        }
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |_this, cx| {
            loop {
                executor.timer(std::time::Duration::from_millis(300)).await;
                let alive = weak
                    .update(cx, |this, cx| {
                        let active = this
                            .shared
                            .editor_gateway()
                            .and_then(|gateway| gateway.active())
                            .map(|key| key.as_str().to_string());
                        let shared = this.shared.clone();
                        let changed = {
                            let mut working_set = shared.working_set.borrow_mut();
                            if working_set.current == active {
                                false
                            } else {
                                // 版本号同一次写：面板只认版本号（不用自己再比一次 current）
                                working_set.current = active;
                                working_set.epoch = working_set.epoch.wrapping_add(1);
                                true
                            }
                        };
                        if changed {
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        });
        self.document_pump = Some(task);
    }
}

impl WorkbenchView {
    /// 工作台共享状态的只读口。
    ///
    /// 存在的原因只有一个：装配宿主（`rds-app`）要在建窗后把编辑器插座插上——
    /// 端口实现要读 `Shared`（连接快照 / 项目打开态），而 `Shared` 归本视图所有。
    /// 返回引用而不是克隆：调用方不需要长期持有，只在这几个装配函数里读。
    pub fn shared(&self) -> &crate::panels::Shared {
        &self.shared
    }

    /// 启动「结果集落库回执」泵（装配期一次）。
    ///
    /// 落库在 worker 线程（[`crate::services::persist_jobs`]），结果槽由这里取走并回状态栏。
    /// 为什么挂在 `WorkbenchView` 而不是结果面板：用户点完「持久化为项目表」可能立刻切走
    /// 结果面板——回执却必须到（否则「写了没有」永远没人告诉他们）。
    ///
    /// 无任务时每拍只看一眼 `has_pending`（不取槽），有结果就取走；这是**事件路径之外唯一
    /// 允许的轮询点**（`render` 里不许做这个）。
    pub(super) fn ensure_persist_pump(&mut self, cx: &mut Context<Self>) {
        if self.persist_pump.is_some() {
            return;
        }
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |_this, cx| {
            loop {
                executor.timer(std::time::Duration::from_millis(500)).await;
                let alive = weak
                    .update(cx, |this, cx| {
                        // 先取落库回执（没有就跳过），再取登记回执：两条通道各自排空，
                        // 共用同一拍，避免为每个动作再起一个泵。
                        if let Some(outcome) = crate::services::persist_jobs::take_outcome() {
                            use crate::services::persist_jobs::PersistOutcome;
                            match outcome {
                            PersistOutcome::Done { table, rows, columns, label } => {
                                // T8：存为表只落普通表，不再自动登记资产；
                                // 要变成资产，用户随后在数据对象面板显式归档。
                                this.shared.say(
                                    format!(
                                        "「{label}」已写成项目表 {table}（{rows} 行{}）",
                                        columns
                                            .map(|count| format!("，{count} 列"))
                                            .unwrap_or_default()
                                    ),
                                    cx,
                                );
                                // 落库改了项目分析库的表清单：数据对象面板的那份缓存不会自己变，
                                // 不重取的话「升级为资产」之后清单里看不见新表。
                                if let Some(tab) = this.right_data_objects_tab.clone() {
                                    tab.update(cx, |tab, cx| tab.refresh(cx));
                                }
                            }
                            PersistOutcome::Materialized { table, rows, label } => {
                                this.shared.say(
                                    format!("已物化「{label}」为 {table}（{rows} 行），已进入数据对象"),
                                    cx,
                                );
                                // 与落库同一条理由：清单缓存不会自己变，不重取就看不见新行
                                if let Some(tab) = this.right_data_objects_tab.clone() {
                                    tab.update(cx, |tab, cx| tab.refresh(cx));
                                }
                            }
                            PersistOutcome::Failed { label, reason } => this
                                .shared
                                .say_error(format!("「{label}」持久化失败：{reason}"), cx),
                            }
                        }
                        // 「归档为表资产」回执：成功后资产清单要多一行，
                        // 与落库同一条理由（面板缓存不会自己变）。
                        if let Some(outcome) =
                            crate::services::persist_jobs::take_archive_table_outcome()
                        {
                            use crate::services::persist_jobs::ArchiveTableOutcome;
                            match outcome {
                                ArchiveTableOutcome::Done { notice } => {
                                    this.shared.say(notice, cx);
                                    // 表资产也进资产面板：先让桥重新取一次快照，
                                    // 数据对象面板在下一帧按 epoch 自动跟着刷新。
                                    this.shared.refresh_resources(cx);
                                    if let Some(tab) = this.right_data_objects_tab.clone() {
                                        tab.update(cx, |tab, cx| tab.refresh(cx));
                                    }
                                }
                                ArchiveTableOutcome::Failed { label, reason } => this
                                    .shared
                                    .say_error(format!("「{label}」归档为表资产失败：{reason}"), cx),
                            }
                        }
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        });
        self.persist_pump = Some(task);
    }

    /// 启动「草稿执行回执 → 元数据回写」泵（装配期一次）。
    ///
    /// 编辑器侧把「哪份文档跑成功了」经接缝交出（`take_exec_receipts`，一次取清空）；
    /// 这里每秒取一次，只对草稿箱模块内的文件写回 `file_meta`。**不挂在草稿箱面板上**：
    /// 侧栅切到别的工具时面板不渲染，而执行照样会发生。
    pub(super) fn ensure_scratchpad_meta_pump(&mut self, cx: &mut Context<Self>) {
        if self.scratchpad_meta_pump.is_some() {
            return;
        }
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |_this, cx| {
            loop {
                executor.timer(std::time::Duration::from_millis(1000)).await;
                let alive = weak
                    .update(cx, |this, cx| {
                        crate::services::scratchpad_meta::write_back(&this.shared, cx)
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        });
        self.scratchpad_meta_pump = Some(task);
    }

    /// 启动「SQL 打字期诊断」泵（装配期一次）。
    ///
    /// 每 1 秒喊一声接缝的 `refresh_diagnostics`（M7 F-6c）：**判据、目录、上屏全在 app 侧**
    /// （工作台不许 import 编辑器 crate），这里只提供时钟。**不挂在编辑面板上**：侧栅切到
    /// 别的工具时面板不渲染，而诊断照样该算。节流与"文本 / 目录变没变"的去重是实现方的事
    /// （`AppEditorGateway::pump_diagnostics`），本层不管。
    pub(super) fn ensure_catalog_pump(&mut self, cx: &mut Context<Self>) {
        if self.catalog_pump.is_some() {
            return;
        }
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |_this, cx| {
            loop {
                executor.timer(std::time::Duration::from_millis(1000)).await;
                let alive = weak
                    .update(cx, |this, cx| {
                        // 网关未装配（测试装配不接）→ 跳过；有网关就每拍喊一声
                        if let Some(gateway) = this.shared.editor_gateway() {
                            gateway.refresh_diagnostics(cx);
                        }
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    return;
                }
            }
        });
        self.catalog_pump = Some(task);
    }

    /// 搜索结果标签页（VSCode「搜索: query」）：面板未建 → 建并加入中央 tab 组 + 聚焦；
    /// 已建（弱句柄有效）→ 只聚焦不重建。
    ///
    /// **只在 `cx.defer_in` 里调用**（render 检测到结果后 defer，事件路径可改 dock）；
    /// 与属性面板同例：面板实体只建一次（`Shared::search_results_panel` 弱句柄）。
    pub(super) fn ensure_search_results_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = self
            .shared
            .search_results_panel
            .borrow()
            .as_ref()
            .and_then(|weak| weak.upgrade())
        {
            let same_query = {
                let s = self.shared.scratchpad_search.borrow();
                panel.read(cx).query() == s.as_ref().map(|v| v.query.clone())
            };
            if same_query {
                crate::panels::focus_search_tab(&panel, window, cx);
                return;
            }
            // 查询词不同 → 新建独立 tab（多开），旧面板保留显示其快照。
        }
        let Some(area) = self.area.clone() else {
            return;
        };
        let shared = self.shared.clone();
        let panel = cx.new(|cx| crate::panels::SearchResultsHostPanel::new(shared.clone(), cx));
        self.shared
            .search_results_panel
            .borrow_mut()
            .replace(panel.downgrade());
        let handle = panel_handle(panel.clone());
        area.update(cx, |area, cx| {
            area.add_panel_view(handle, DockPlacement::Center, None, window, cx);
        });
        crate::panels::focus_search_tab(&panel, window, cx);
    }

    /// 统计看板标签页（单例）：面板未建 → 建并加入中央 tab 组 + 聚焦；
    /// 已建（弱句柄有效）→ 只聚焦不重建。
    ///
    /// 关闭态（`layout.dashboard_enabled` = false）由状态栏不渲染 chip 入口保证不触发；
    /// 面板概览取数自持，不依赖本方法反复调用。
    pub(super) fn ensure_dashboard_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 取出即清空：同一次 chip 点击不在后续帧重复入队。
        self.shared.open_dashboard_request.replace(false);
        if let Some(panel) = self
            .shared
            .dashboard_panel
            .borrow()
            .as_ref()
            .and_then(|weak| weak.upgrade())
        {
            crate::panels::focus_dashboard_tab(&panel, window, cx);
            return;
        }
        let Some(area) = self.area.clone() else {
            return;
        };
        let shared = self.shared.clone();
        let panel = cx.new(|cx| crate::panels::DashboardPanel::new(shared.clone(), cx));
        self.shared
            .dashboard_panel
            .borrow_mut()
            .replace(panel.downgrade());
        let handle = panel_handle(panel.clone());
        area.update(cx, |area, cx| {
            area.add_panel_view(handle, DockPlacement::Center, None, window, cx);
        });
        crate::panels::focus_dashboard_tab(&panel, window, cx);
    }

    /// 元数据搜索标签页（P0，VSCode「搜索: query」形态，搜的是连接级元数据缓存）：
    /// 面板未建 → 建并加入中央 tab 组 + 聚焦；已建（弱句柄有效）→ 只聚焦不重建。
    ///
    /// **只在 `cx.defer_in` 里调用**（render 检测到结果后 defer，事件路径可改 dock）；
    /// 与 `ensure_search_results_panel` 同例：面板实体只建一次（`Shared::metadata_search_panel`
    /// 弱句柄）；面板自持结果回填泵（`new` 内 `ensure_pump`）。
    pub(super) fn ensure_metadata_search_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = self
            .shared
            .metadata_search_panel
            .borrow()
            .as_ref()
            .and_then(|weak| weak.upgrade())
        {
            let same_query = {
                let s = self.shared.metadata_search.borrow();
                panel.read(cx).query() == s.as_ref().map(|v| v.query.clone())
            };
            if same_query {
                crate::panels::focus_metadata_search_tab(&panel, window, cx);
                return;
            }
            // 查询词不同 → 新建独立 tab（多开），旧面板保留显示其快照。
        }
        let Some(area) = self.area.clone() else {
            return;
        };
        let shared = self.shared.clone();
        let panel = cx.new(|cx| crate::panels::MetadataSearchHostPanel::new(shared.clone(), cx));
        self.shared
            .metadata_search_panel
            .borrow_mut()
            .replace(panel.downgrade());
        let handle = panel_handle(panel.clone());
        area.update(cx, |area, cx| {
            area.add_panel_view(handle, DockPlacement::Center, None, window, cx);
        });
        crate::panels::focus_metadata_search_tab(&panel, window, cx);
    }

    /// 洞察**中间工作页**（D63 中央洞察 tab）：消费 `Shared::pending_insight_target`，
    /// 建（或激活）面板并递目标。
    ///
    /// **只在 `cx.defer_in` 里调用**（render 检测到待打开目标后 defer，事件路径可改 dock）；
    /// 与 `ensure_search_results_panel` 同例：面板实体只建一次（`Shared::insight_workspace_panel`
    /// 弱句柄）。面板被 tab ✕ 关闭后实体 drop（宿主只持弱句柄），下次入口自动重建。
    pub(super) fn ensure_insight_workspace_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 只消费一次：入口连点多个目标时以后到者为准（同帧内不排队）
        let Some(target) = self.shared.pending_insight_target.borrow_mut().take() else {
            return;
        };
        let Some(area) = self.area.clone() else {
            return;
        };
        if let Some(panel) = self
            .shared
            .insight_workspace_panel
            .borrow()
            .clone()
            .and_then(|weak| weak.upgrade())
        {
            // 已建（tab 被切走也只是失焦）：递目标 + 聚焦，不重复加入。
            panel.update(cx, |panel, cx| panel.open_target(target, cx));
            insight::focus_insight_workspace_tab(&panel, window, cx);
            return;
        }
        // 首次：建面板 + 登记弱句柄 + 订阅取数 / 动作事件 + 加入中央 tab 组。
        // 订阅与右栏同款（`RightSidebarPanel::new`）：事件接缝在 insight crate，
        // 宿主只提供「项目根在哪」；动作类（下钻 / 导出）要窗口与工作台状态。
        self._insight_ws_subs.clear();
        let shared = self.shared.clone();
        let panel = cx.new(InsightWorkspacePanel::new);
        self.shared
            .insight_workspace_panel
            .borrow_mut()
            .replace(panel.downgrade());
        let insight_view = panel.read(cx).insight_view().clone();
        let root_shared = self.shared.clone();
        self._insight_ws_subs
            .push(insight::jobs::attach(&insight_view, cx, move || {
                root_shared
                    .project
                    .borrow()
                    .as_ref()
                    .map(|session| session.root.clone())
            }));
        self._insight_ws_subs
            .push(crate::components::insight_actions::attach(
                &insight_view,
                &shared,
                cx,
            ));
        // 全量统计确认弹窗（subscribe_in 要窗口）+ 装配洞察偏好（设置 → 面板 + 引擎）。
        // 右栏装配（RightSidebarPanel::new）已做过一次；懒创建路径补做，保证
        // 中间页先于右栏打开时设置也生效（apply_insight_prefs 幂等）。
        self._insight_ws_subs
            .push(crate::components::insight_actions::attach_dialogs(
                &insight_view,
                &shared,
                window,
                cx,
            ));
        crate::components::insight_actions::apply_insight_prefs(&shared, cx);
        // D65 双栏单源：中间工作页目标变化（对比点行 / 后续工具栏切换）→ 右栏摘要联动。
        // 观察回调在事件路径触发，比较两栏当前目标，只有不同才同步（避免 set_target
        // 把右栏载荷也清掉重发请求——同目标重复设置会白白重取样）。
        let shared_for_sync = self.shared.clone();
        let panel_for_sync = panel.clone();
        self._insight_ws_subs
            .push(cx.observe(&panel_for_sync.clone(), move |_, _, cx| {
                // 探查确认窗开着（源目标未确认）：target 还没落下，此时**不联动**
                // ——否则右栏被推着一个「未确认源目标」，而右栏 set_target 对源目标
                // 只开确认窗不落 target（C3 设计），比较永不相等 → 中间页每次回填
                // （评估逐列、每秒多次）都重推右栏 → 确认窗无限重开（2026-11-05
                // 真机 panic：同帧几十个对话框 a11y 重复节点崩溃）。
                if panel_for_sync
                    .read(cx)
                    .insight_view()
                    .read(cx)
                    .probe_confirm_open()
                {
                    return;
                }
                let Some(ws_target) = panel_for_sync
                    .read(cx)
                    .insight_view()
                    .read(cx)
                    .target()
                    .cloned()
                else {
                    return;
                };
                let Some(right) = shared_for_sync
                    .insight_panel
                    .borrow()
                    .clone()
                    .and_then(|weak| weak.upgrade())
                else {
                    return;
                };
                let right_target = right.read(cx).target().cloned();
                if right_target != Some(ws_target.clone()) {
                    // 中间页能落下 target = 该源目标已确认（C3 拦截在中间页）。
                    // 右栏同步走**会话内导航**路径（set_target_loaded）——右栏对源
                    // 目标走 set_target 只会开一个永远没人确认的确认窗（确认在
                    // 中间页），target 永不落下，联动比较永不收敛（本条修复的另一半）。
                    right.update(cx, |panel, cx| panel.set_target_loaded(ws_target, cx));
                }
                // T18：已洞察表集合快照 → 右栏管理列表（中间页 `opened` 变化都经此同步）
                let entries = panel_for_sync.read(cx).insight_set_entries(cx);
                right.update(cx, |panel, cx| panel.set_insight_set(entries, cx));
            }));
        let handle = panel_handle(panel.clone());
        area.update(cx, |area, cx| {
            area.add_panel_view(handle, DockPlacement::Center, None, window, cx);
        });
        panel.update(cx, |panel, cx| panel.open_target(target, cx));
        insight::focus_insight_workspace_tab(&panel, window, cx);
    }

    /// T18：消费右栏集合的「对比」请求——中间页勾选该表 + 切到对比形态 + 激活中央 tab。
    ///
    /// 面板未建时集合里不可能有表（集合来自中间页 `opened`，同源），此分支只防御：
    /// 丢弃请求，不编候选。
    pub(super) fn consume_insight_compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.shared.pending_insight_compare.borrow_mut().take() else {
            return;
        };
        let Some(area) = self.area.clone() else {
            return;
        };
        let Some(panel) = self
            .shared
            .insight_workspace_panel
            .borrow()
            .clone()
            .and_then(|weak| weak.upgrade())
        else {
            return;
        };
        let exists = panel.read(cx).opened().iter().any(|entry| entry.key == key);
        if !exists {
            return;
        }
        panel.update(cx, |panel, cx| {
            panel.toggle_candidate(&key, cx);
            panel.set_mode(insight::workspace::WorkspaceMode::Compare, cx);
        });
        let _ = area;
        insight::focus_insight_workspace_tab(&panel, window, cx);
    }

    /// 首次 render 时装配 DockArea：创建面板实体、订阅事件；左右 dock 由
    /// `apply_left_mode` / `apply_right_mode` 按 `Shared` 初始状态装配。
    pub(super) fn init_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 启动默认模块（用户点名）：设置 `startup.default_left_panel` 覆盖构造期默认。
        // 必须在这里（首次 render 装配期）读——早于 `apply_left_mode`，晚于设置加载
        //（app 开窗前 `SettingsService::init` 已跑）。未知值回退默认（`from_key` 的约定）。
        {
            let saved = settings::SettingsService::startup_default_left_panel(cx);
            if let Some(panel) = workbench_shell::model::LeftPanel::from_key(&saved) {
                self.shared.active_left.set(panel);
            }
        }
        // 读取布局设置：布局锁定、侧边栏宽度。
        {
            let locked = settings::SettingsService::layout_locked(cx);
            self.shared.layout_locked.set(locked);
        }
        // 真面板化：初始 tab 集 = 当前激活模块（tab 条只显示点过的模块，
        // 其余模块等用户点活动栏时经 `open_left_panel` 动态挂载）。
        *self.shared.left_open_panels.borrow_mut() = vec![self.shared.active_left.get()];
        *self.shared.right_open_panels.borrow_mut() = vec![self.shared.active_right.get()];
        let shared = self.shared.clone();
        let sidebar = cx.new(|cx| SidebarPanel::new(shared.clone(), cx));
        // 数据对象面板要借侧栏开资产版本历史（版本对话框的取数与泵都在那边）
        *self.shared.sidebar_panel.borrow_mut() = Some(sidebar.downgrade());
        let editor = cx.new(|cx| EditorPanel::new(shared.clone(), cx));
        let right_sidebar = cx.new(|cx| RightSidebarPanel::new(shared.clone(), window, cx));
        // 真面板化：左右 dock 各注册 4 个模块 tab（薄壳面板持有内层 crate 视图）。
        // 实体先取出再 `cx.new`：闭包里不能再借 `sidebar` / `right_sidebar`；
        // 薄壳 `set_active` 把 dock 切 tab 同步回活动栏（双向同步的另一半）。
        let nav_entity = sidebar.read(cx).nav_entity();
        let scratch_entity = sidebar.read(cx).scratchpad_entity();
        let resources_entity = sidebar.read(cx).resources_entity();
        let insight_entity = right_sidebar.read(cx).insight_entity();
        let mock_entity = right_sidebar.read(cx).mock_entity();
        // 审计 tab 直接拿内层实体（C6f）；历史 tab 改走接缝槽位，不再持内层实体
        let audit_entity = right_sidebar.read(cx).audit_entity();
        self.left_nav_tab =
            Some(cx.new(|cx| DatabaseNavPanel::new(shared.clone(), nav_entity, cx)));
        self.left_scratch_tab =
            Some(cx.new(|cx| ScratchPanel::new(shared.clone(), scratch_entity, cx)));
        self.left_resource_tab =
            Some(cx.new(|cx| ResourcePanelTab::new(shared.clone(), resources_entity, cx)));
        self.left_plugin_tab = Some(cx.new(|cx| PluginPanel::new(shared.clone(), cx)));
        self.right_insight_tab =
            Some(cx.new(|cx| InsightPanelTab::new(shared.clone(), insight_entity, cx)));
        self.right_mock_tab = Some(cx.new(|cx| MockPanelTab::new(shared.clone(), mock_entity, cx)));
        self.right_history_tab =
            Some(cx.new(|cx| HistoryPanelTab::new(shared.clone(), cx)));
        self.right_archive_tab = Some(cx.new(|cx| ArchivePanel::new(shared.clone(), cx)));
        // 数据对象面板：构造时取一次清单（事件路径），渲染只读 `Shared::data_objects`
        self.right_data_objects_tab =
            Some(cx.new(|cx| crate::panels::DataObjectsTab::new(shared.clone(), cx)));
        // 审计面板（C6f）：视图实体由右栏构造期创建，这里只套 dock 壳
        self.right_audit_tab = Some(cx.new(|cx| {
            crate::panels::AuditPanelTab::new(shared.clone(), audit_entity, cx)
        }));
        // B12：旧“编辑区”的 SQL 框已删；M1 的未保存草稿拦截改看**编辑器的未命名文档**
        // （见 `components/project_host.rs` 的 `EditorBridge`），不再需要 `Shared::editor_clear`。
        // S2：编辑区命令端口——导航 / 草稿箱改调这里，不再直写 `Shared` 的请求字段
        // （接线只此一份，见 `docs/architecture/layout/panels-coupling-plan.md` §3）。
        crate::panels::install_editor_bridge(&shared, editor.clone());
        // 文档命令口（刀 B-1b）：面板把 `doc.save` / `doc.save-as` / `doc.open` / `panel.close`
        // 交成命令标签，由**本视图**落地——系统文件对话框、活动文档指针、未保存三态确认
        // 都只在这边。动作类型留在上游（工作台不 import 编辑器 crate，门禁 ② 之三），
        // 两边只用命令标签对齐。
        //
        // `view.history`（M7-F-4a）同走这个口：编辑器工具栏/命令面板的「历史」要打开的是
        // **右 dock 的历史 tab**，而 tab 挂载与激活只在本视图的 DockArea 上做得到。
        {
            let weak = cx.entity().downgrade();
            shared.install_doc_commands(Rc::new(move |tag, window, cx| {
                let Some(view) = weak.upgrade() else {
                    return;
                };
                view.update(cx, |view, cx| match tag {
                    "doc.open" => view.open_file_via_dialog(window, cx),
                    "doc.save" => view.save_active_editor(window, cx),
                    "doc.save-as" => view.save_active_editor_as(window, cx),
                    "panel.close" => view.close_active_editor(window, cx),
                    "view.history" => {
                        view.open_right_panel(crate::view::RightPanel::History, window, cx)
                    }
                    _ => tracing::debug!(tag, "文档命令未接线"),
                });
            }));
        }
        // 结果区 I/O 口（M7-3-4b-2b-2）：导出要弹系统保存对话框、引用页「打开目标对象」
        // 要回树定位——两件事都只有工作台能做（`rfd` 与本视图的 `Shared` 都在这一层）。
        // 结果区（`rds-app`）只递"建议名 + 扩展名"与"引擎对象"，落地都在这里。
        {
            shared.install_export_path(Rc::new(|stem: &str, extension: &str, _window, _cx| {
                let file_name = format!("{stem}.{extension}");
                rfd::FileDialog::new()
                    .set_title("导出结果集")
                    .set_file_name(&file_name)
                    .add_filter(extension.to_uppercase(), &[extension])
                    .save_file()
            }));
            // 目录形态（`PARTITION_BY` / `PER_THREAD_OUTPUT` / `FILENAME_PATTERN`）：DuckDB 往
            // 一个目录里写多个文件，选的是文件夹不是文件，所以是另一个口、另一个对话框。
            shared.install_export_dir(Rc::new(|stem: &str, _window, _cx| {
                rfd::FileDialog::new()
                    .set_title(format!("选择导出目录（{stem}）"))
                    .pick_folder()
            }));
            let shared_for_reveal = shared.clone();
            shared.install_reveal_object(Rc::new(move |object| {
                // 与 Quick Open「在树中定位」同一口径：切左面板到数据源 + 入队定位请求，
                // 导航面板下一帧消费（`consume_reveal`）。不在本回调里直接操作导航实体。
                shared_for_reveal.active_left.set(LeftPanel::Database);
                shared_for_reveal.left_mode.set(SidebarMode::Expanded);
                shared_for_reveal.request_reveal(object);
            }));
        }
        // 草稿箱命令端口（编辑区「全部替换」需要草稿箱轮询在跑）。
        crate::panels::install_scratchpad_bridge(&shared, sidebar.clone());
        // M6：资产库刷新端口（归档 / 取回完成后，发起方只有 `Shared`，而刷新归侧栏面板）。
        crate::panels::install_resources_bridge(&shared, sidebar.clone());
        // M5 Phase C-2 后半：草稿执行回执 → 元数据回写（1 s 一拍，与侧栅是否渲染无关）。
        self.ensure_scratchpad_meta_pump(cx);
        // #54 B：语义诊断目录快照注入（1 s 一拍；复用补全 L1 目录）。
        self.ensure_catalog_pump(cx);
        // 结果集落库回执（0.5 s 一拍；worker 槽 → 状态栏）。
        self.ensure_persist_pump(cx);
        // 数据对象清单的指纹（0.4 s 一拍、两拍确认；变了才请面板重取，见 `ensure_data_objects_pump`）。
        self.ensure_data_objects_pump(cx);
        // 源行展开列举的回执（0.3 s 一拍；worker 线程的结果写回面板缓存）。
        self.ensure_source_kids_pump(cx);
        // 活动文档跟踪（0.3 s 一拍；切了文档就让数据对象面板换工作集）。
        self.ensure_document_pump(cx);

        // 宿主重绘桥再挂一层：除宿主自身，编辑区也要跟上。
        //
        // 导航选中连接会递增 `Shared::nav_cache_epoch`（编辑区下一帧据此丢掉分析库
        // 导航树缓存）；原先由 `SidebarEvent::SelectConnection` 的订阅回调顺带
        // `editor.notify()` 驱动，事件通道退役后收到这里：只唤醒“脏了但自己不知道”
        // 的编辑区，不再依赖它恰好因别的原因重渲染。
        //
        // 为什么这层要 defer、而不是直接同步 notify：见 `install_host_redraw_bridge`
        // 的注释（它会被「编辑区自己 update 里」的动作调到，同步就是 double-lease）。
        crate::panels::install_host_redraw_bridge(&shared, cx.entity().downgrade(), editor.clone());

        // 导航面板的事件通道（`SidebarEvent`）已退役：选中 / 编辑 / 新建 / 开右栏
        // 都改走宿主端口（`database::nav_host::NavHost`，实现在 `components/nav_host.rs`），
        // 动作在事件路径上直接完成，不再绕宿主 render 转发一轮。

        let (area, skin) = DockSkin::dock_area("workspace", Some(1), window, cx);
        // 工程债修复（用户点名）：gpui-kit Dock 的每 tab 关闭按钮默认隐藏
        // （`close_button_visible=false`），此前拿到 skin 后直接丢弃，导致
        // 编辑器 tab 只有标签、没有 ✕ 管理按钮。这里显式启用；面板自身的
        // `closable` 约束（gpui-base `Panel::closable` 默认 true）仍然生效。
        skin.set_close_button_visible(true, cx);
        // 用户点名：标签条/标题里不要再出现折叠（collapse）按钮。上游已有公开开关
        // （`DockSkin::set_toggle_button_visible`，0.10.0 `dock/mod.rs:263`）——收起的
        // 入口在项目侧（活动栏按钮 / 状态栏 / 视图菜单），dock chrome 不再重复一份。
        skin.set_toggle_button_visible(false, cx);
        // 【三层 chrome】dock 标题的 ✕（= 收起这个 dock）与拖分隔线收起都属**用户动作**，
        // 上游统一用 `DockToggleEvent` 上报（`toggle_dock_by_user`）。这里把 `Shared` 的
        // 意图同步成 `Collapsed`——否则下一帧 `apply_left_mode` / `apply_right_mode`
        // 的 Expanded 分支会把刚收起的 dock 又打开。
        self._dock_toggle_subscription = Some(cx.subscribe(
            &area,
            |this: &mut Self, _area: Entity<DockArea>, event: &DockToggleEvent, cx| {
                if event.is_open() {
                    return;
                }
                match event.placement() {
                    DockPlacement::Left => {
                        if this.shared.left_mode.get() != SidebarMode::Collapsed {
                            this.shared.left_mode.set(SidebarMode::Collapsed);
                            cx.notify();
                        }
                    }
                    DockPlacement::Right
                        if this.shared.right_mode.get() != SidebarMode::Collapsed => {
                            this.shared.right_mode.set(SidebarMode::Collapsed);
                            cx.notify();
                        }
                    _ => {}
                }
            },
        ));
        // 【三层 chrome】形态不再由皮肤全局 `PanelStyle` 决定（上游只有一档，选了
        // `TabBar` 就会把侧栏单面板也画成空标签条）。现在按**组的位置**判定：
        // 中央恒标签条，dock 单面板画 32px 标题、多面板回标签条（vendor 私有 patch，
        // 见 `docs/architecture/dependencies/gpui-kit-0.10.0-private-patch-support-audit.md`）。
        // T-1：标签栏「最大宽度 / 样式」设置项装配到 DockSkin（启动一次 + 设置变更
        // 经 `on_settings_changed` 再应用；渲染读取点在 vendor `dock/tab_panel.rs`）。
        // 句柄存字段：设置页回调与后续装配（如重建）都要复用同一份皮肤配置。
        self.dock_skin = Some(skin.clone());
        Self::apply_tab_bar_settings(&skin, cx);

        // 编辑器文档（A9 接线）：先开一份空的 SQL（与旧实现"启动那份未命名文档"同一行为），
        // 挂面板放在 `set_center` 之后——`show_document` 走 `add_panel_view(Center)`，
        // 早于 `set_center` 会被整棵树覆盖掉。
        // 刀 B-1b 之后工作台不持编辑器类型：网关自己把面板挂上来。
        if let Some(gateway) = self.shared.editor_gateway()
            && gateway.documents().is_empty()
        {
            // 失败不拦启动：`show_document` 会把原因落到状态栏
            if let Err(reason) =
                gateway.open_untitled(crate::editor_seam::DocPreset::Sql, None, window, cx)
            {
                tracing::warn!("启动期新建空 SQL 文档失败：{reason}");
            }
        }

        let editor_handle = panel_handle(editor.clone());
        // M1：项目选择器迁入中央 tab 组（第三个 tab）。
        //
        // 原设计是无项目时用选择器覆盖中央区；但那样 DockArea 在无项目时不挂树，
        // 左右 Dock（Mock / 洞察 / 历史面板）整体不可达。Mock 面板「纯生成不受
        // 影响」（mock-architecture I8「未打开项目也能跑」），无项目时点 Mock
        // 图标必须能打开右 Dock——选择器面板 `visible()` 随 `host.session` 开关：
        // 无项目可见并激活（打开项目入口），有项目隐藏（Dock 渲染回退编辑器）。
        if self.project_inputs.is_none() {
            self.project_inputs = Some(project::ui::ProjectInputs::new(window, cx));
        }
        let inputs = self
            .project_inputs
            .clone()
            .expect("project inputs initialized");
        // 项目列表的第二落点（全局设置的「项目」页）要在这个窗口里完成动作：
        // 设置窗口只负责展示，切换 / 新建 / 打开 / 示例 / 关闭一律投回主窗口
        // （对话框与 `do_close`/`open_path` 的副作用都属于主窗口）。
        let host_now = self.project_host().clone();
        wire_project_home(&host_now, &inputs, window, cx);
        // 「项目中心…」入口 = 打开设置窗口的「项目」页（已开则切节）。
        let view_weak = cx.entity().downgrade();
        let host_for_hub = host_now.clone();
        *host_for_hub.on_open_hub.borrow_mut() = Some(Rc::new(move |window, cx| {
            let _ = view_weak.update(cx, |view, cx| {
                view.open_settings_at(Some("projects"), window, cx)
            });
        }));
        let picker_panel = cx.new(|cx| {
            crate::panels::ProjectPickerPanel::new(
                shared.clone(),
                self.project_host().clone(),
                inputs,
                cx,
            )
        });
        self.project_picker = Some(picker_panel.clone());
        let picker_handle = panel_handle(picker_panel);
        // 先取 tab id 再进闭包：`area.update` 的闭包会捕获（move）`picker_handle`，
        // 激活用的 id 提前算好，避免 Arc 在闭包外被二次使用（E0382）。
        let picker_id = picker_handle.panel_id(cx);
        // 宿主句柄提前落位：下面 `show_document` 要靠 `self.area` 把文档面板挂进中央组
        //（末尾那次赋值保留，`area` 还在这里被后面几段用到，只能 clone）
        self.area = Some(area.clone());
        area.update(cx, |area, cx| {
            // 中央编辑区单独占满（左右 dock 独立装配，不用 h_split）。
            // A9：标签条交给 Dock——同一个 tab 组里三个面板 = 三个标签。
            area.set_center(
                DockLayout::tabs()
                    .panel_view(editor_handle, cx)
                    .panel_view(picker_handle, cx),
                window,
                cx,
            );
        });
        // 无项目启动：激活选择器 tab（有项目时默认激活编辑器——set_center 后首个 tab）。
        if self.project_host().session.borrow().is_none() {
            area.update(cx, |area, cx| area.select_panel(picker_id, window, cx));
            // 无项目：欢迎页在前台，文档面板照样挂在组里（切到项目后第一个 tab 就是文档）
            if let Some(key) = self.shared.editor_gateway().and_then(|gateway| gateway.active()) {
                self.show_document(key, window, cx);
            }
        } else if let Some(key) = self.shared.editor_gateway().and_then(|gateway| gateway.active()) {
            // 有项目：文档在前台（`mount` 自带 `select_panel`）
            self.show_document(key, window, cx);
        }

        // 属性面板（中央 Dock 独立 tab，单实例）：双击对象 / F4 → 打开或聚焦。
        // 与 Mock 详情同例：面板实体只建一次，重复请求聚焦 + 替换内容。
        {
            let shared_for_prop = shared.clone();
            let area_for_prop = area.clone();
            *shared.open_property.borrow_mut() = Some(Rc::new(
                move |request: PropertyRequest, window: &mut Window, cx: &mut App| {
                    let Some(panel) = shared_for_prop
                        .property_panel
                        .borrow()
                        .clone()
                        .and_then(|weak| weak.upgrade())
                    else {
                        // 面板未建 / 已关闭：重建并加入中央 tab 组。
                        let panel = cx.new(|cx| {
                            crate::panels::PropertyHostPanel::new(shared_for_prop.clone(), cx)
                        });
                        shared_for_prop
                            .property_panel
                            .borrow_mut()
                            .replace(panel.downgrade());
                        // 同 editor host：带 presentation handle 注册，tab 标题用 `tab_name`
                        // 而非 panel_name（属性面板实现了 `tab_name`，见 panels/property_panel.rs）。
                        let prop_handle = panel_handle(panel.clone());
                        area_for_prop.update(cx, |area, cx| {
                            area.add_panel_view(
                                prop_handle,
                                DockPlacement::Center,
                                None,
                                window,
                                cx,
                            );
                        });
                        panel.update(cx, |panel, cx| panel.show_properties(request, cx));
                        crate::panels::focus_property_tab(&panel, window, cx);
                        return;
                    };
                    // 已存在：聚焦即可，内容替换（同一 tab 复用）。
                    crate::panels::focus_property_tab(&panel, window, cx);
                    panel.update(cx, |panel, cx| panel.show_properties(request, cx));
                },
            ));
        }

        // 插件管理页（中央常驻 tab，单实例）：左 Dock 插件面板「管理」按钮打开 / 聚焦。
        // 面板实体由本视图强持有，关 tab 后再次点击仍能挂回同一实体（搜索/筛选状态不丢）。
        {
            let plugin_manager = self
                .left_plugin_tab
                .clone()
                .map(|left| cx.new(|cx| PluginManagerPanel::new(left, cx)));
            self.plugin_manager = plugin_manager.clone();
            if let Some(panel) = plugin_manager {
                let area_for_pm = area.clone();
                let panel_for_open = panel.clone();
                *shared.open_plugin_manager.borrow_mut() =
                    Some(Rc::new(move |window: &mut Window, cx: &mut App| {
                        let id = PanelId::from(panel_for_open.entity_id());
                        // 已在任一区域（用户可能把 tab 拖到别处）就只聚焦，不能再 add：
                        // `add_panel_inner` 对已在树中的 panel 会再插一个 tab 节点。
                        let present = area_for_pm.update(cx, |area, cx| {
                            let held = [
                                DockPlacement::Center,
                                DockPlacement::Left,
                                DockPlacement::Right,
                                DockPlacement::Bottom,
                            ]
                            .into_iter()
                            .any(|placement| {
                                area.layout(placement)
                                    .is_some_and(|tree| tree.contains_panel(id))
                            });
                            if held {
                                area.select_panel(id, window, cx);
                            }
                            held
                        });
                        if !present {
                            let handle = panel_handle(panel_for_open.clone());
                            area_for_pm.update(cx, |area, cx| {
                                area.add_panel_view(
                                    handle,
                                    DockPlacement::Center,
                                    None,
                                    window,
                                    cx,
                                );
                            });
                        }
                        crate::panels::focus_plugin_manager_tab(&panel_for_open, window, cx);
                    }));
                // 「能力扩展」独立窗口（状态栏 chip + 分析引擎浮层页脚共用）：
                // 单实例槽位放在闭包里——闭包活多久，窗口句柄就活多久。
                // 数据面仍是插件管理页实体（`PluginManagerPanel`），窗口只读它、动作回调它。
                let panel_for_ext = panel.clone();
                let capabilities_slot = crate::components::engine_capabilities::new_slot();
                *shared.open_engine_extensions.borrow_mut() =
                    Some(Rc::new(move |window: &mut Window, cx: &mut App| {
                        crate::components::engine_capabilities::open(
                            panel_for_ext.clone(),
                            &capabilities_slot,
                            window,
                            cx,
                        );
                    }));
            }
        }

        // 配置中心页（中央常驻 tab，单实例）：连接对话框「管理认证 / 网络 / 环境」打开 / 聚焦。
        // 页面首次打开时才建（建页要查库拉三域列表），工作台初始化不付这次 DB 往返。
        {
            let panel = cx.new(crate::panels::ConfigCenterPanel::new);
            self.config_center = Some(panel.clone());
            let area_for_cc = area.clone();
            let panel_for_open = panel;
            let shared_for_cc = shared.clone();
            // 呈现（聚焦已有 tab / 挂进中央 Dock）两路共用：只有「落域方式」不同
            // （「管理」只切域，「编辑此档案」还要定位到某条）。
            let present_cc: Rc<dyn Fn(&mut Window, &mut App)> = {
                let area = area_for_cc.clone();
                let panel = panel_for_open.clone();
                Rc::new(move |window: &mut Window, cx: &mut App| {
                    let id = PanelId::from(panel.entity_id());
                    let held = area.update(cx, |area, cx| {
                        let held = [
                            DockPlacement::Center,
                            DockPlacement::Left,
                            DockPlacement::Right,
                            DockPlacement::Bottom,
                        ]
                        .into_iter()
                        .any(|placement| {
                            area.layout(placement)
                                .is_some_and(|tree| tree.contains_panel(id))
                        });
                        if held {
                            area.select_panel(id, window, cx);
                        }
                        held
                    });
                    if !held {
                        let handle = panel_handle(panel.clone());
                        area.update(cx, |area, cx| {
                            area.add_panel_view(
                                handle,
                                DockPlacement::Center,
                                None,
                                window,
                                cx,
                            );
                        });
                    }
                    crate::panels::focus_config_center_tab(&panel, window, cx);
                })
            };
            *shared.open_config_center.borrow_mut() = {
                let present = present_cc.clone();
                let shared = shared_for_cc.clone();
                let panel = panel_for_open.clone();
                Some(Rc::new(
                    move |kind, window: &mut Window, cx: &mut App| {
                        let project_root = shared
                            .current_project()
                            .map(|p| p.root.to_string_lossy().to_string());
                        panel.update(cx, |panel, cx| {
                            panel.show_domain(kind, project_root, window, cx);
                        });
                        present(window, cx);
                    },
                ))
            };
            *shared.open_config_center_at.borrow_mut() = Some(Rc::new(
                move |kind, name: String, window: &mut Window, cx: &mut App| {
                    let project_root = shared_for_cc
                        .current_project()
                        .map(|p| p.root.to_string_lossy().to_string());
                    panel_for_open.update(cx, |panel, cx| {
                        panel.show_domain_at(kind, &name, project_root, window, cx);
                    });
                    present_cc(window, cx);
                },
            ));
        }

        // M7：宿主命令——打开某张表 / 草稿的详情 tab（面板「查看详情」与结果表清单调用）。
        // 详情与配置面板同属 mock crate：**一个目标一个 tab**（按 `DetailTarget::key` 去重），
        // 已存在就聚焦。面板实体在 `RightSidebarPanel` 构造期已登记弱句柄，这里只负责接入中央 tab 组。
        {
            let shared_for_detail = shared.clone();
            let area_for_detail = area.clone();
            *shared.open_mock_detail.borrow_mut() = Some(Rc::new(
                move |target: mock::mock_view::DetailTarget, window: &mut Window, cx: &mut App| {
                    let Some(panel) = shared_for_detail
                        .mock_panel
                        .borrow()
                        .clone()
                        .and_then(|weak| weak.upgrade())
                    else {
                        return;
                    };
                    let key = target.key();
                    let alive = shared_for_detail
                        .mock_details
                        .borrow()
                        .get(&key)
                        .cloned()
                        .and_then(|weak| weak.upgrade());
                    if let Some(detail) = alive {
                        // 已在 Dock 中（tab 被切走也只是失焦）：聚焦即可，不重复加入。
                        // 必须在实体更新之外调用：闭包里调会因 TabGroup 回读本实体而 double lease panic。
                        focus_detail_tab(&detail, window, cx);
                        return;
                    }
                    let detail = cx.new(|cx| MockDetailView::new(panel.clone(), target, cx));
                    shared_for_detail
                        .mock_details
                        .borrow_mut()
                        .insert(key, detail.downgrade());
                    let detail_handle = panel_handle(detail.clone());
                    area_for_detail.update(cx, |area, cx| {
                        area.add_panel_view(detail_handle, DockPlacement::Center, None, window, cx);
                    });
                    focus_detail_tab(&detail, window, cx);
                },
            ));
        }

        // 编辑面板通知级联到宿主：对话框层挂在宿主 render 中（`Root` 的 notify
        // 不会传到子视图），而对话框内部的状态变化（切 Tab / 增删跳 / 测试结果等）
        // 都以 EditorPanel 的 notify 驱动，需同步宿主重绘才能更新层内容。
        self._editor_subscription = Some(cx.observe(&editor, |_, _, cx| cx.notify()));

        // M6：左栏「资产库」的选中 / 快照变化要唤醒右栏「存档详情」。**面板之间不互相订阅**
        // （跨 crate 的视图无从知道对方存在），这条线由宿主持有——右侧详情只读左栏的选中，
        // 方向单一。右栏没在显示存档详情时不唤醒：切过去的那一帧会自然重渲染。
        if let Some(panel) = shared
            .resources_panel
            .borrow()
            .clone()
            .and_then(|weak| weak.upgrade())
        {
            let shared_for_archive = shared.clone();
            // 真面板化：唤醒目标是右 dock 的「存档详情」tab（不再是右栏外壳实体）。
            let right_for_archive = self.right_archive_tab.clone();
            self._archive_subscription = Some(cx.observe(&panel, move |_, _, cx| {
                if shared_for_archive.active_right.get() == RightPanel::Archive
                    && let Some(archive) = right_for_archive.clone() {
                        archive.update(cx, |_, cx| cx.notify());
                    }
            }));
        }
        self.area = Some(area);
        self.sidebar = Some(sidebar);
        self.editor = Some(editor);
        self.right_sidebar = Some(right_sidebar);

        // A12 + E3：恢复上次的全部编辑器会话（读库是 I/O → 放到 `defer_in`，不在构造/渲染里做）
        cx.defer_in(window, |this, window, cx| {
            this.restore_sessions(window, cx);
        });
    }

    // ===== 三模式：Shared 状态 → Dock 同步（render 权威） =====

    /// M6：请求一次资产库列表刷新（**事件路径**：激活面板 / 打开或切换项目之后）。
    ///
    /// 入队要带项目根与只读标志（都在 `Shared` 上），并且入队后要启动轮询回填 ——
    /// 两件事都由侧栏面板持有，所以统一经它转一手（宿主不直接碰 `resource_jobs`）。
    pub(crate) fn request_resources_refresh(&self, cx: &mut Context<Self>) {
        let Some(sidebar) = self.sidebar.clone() else {
            return;
        };
        sidebar.update(cx, |panel, cx| panel.request_resources_refresh(cx));
    }

    /// 草稿箱随项目切换重新加载（on_opened 事件路径，与资产库同一形态）。
    pub(crate) fn request_scratchpad_refresh(&self, cx: &mut Context<Self>) {
        let Some(sidebar) = self.sidebar.clone() else {
            return;
        };
        sidebar.update(cx, |panel, cx| panel.request_scratchpad_refresh(cx));
    }

    /// 关项目后把中央 tab 切回项目列表（欢迎页）。
    ///
    /// 只置位不落位：调用方是 `on_closed`（只有 `&mut App`，且在窗口 update 期间），
    /// 真正切 tab 放在下一次 `render` 的 `defer_in` 里（见 `render.rs`）。
    /// 不这么做的后果：`active_ix` 仍指着编辑器，虽然渲染会回退到首个可见 tab，
    /// 但"关项目后停在空白编辑器"、布局状态回写后下次启动也停在编辑器。
    pub(crate) fn request_picker_focus(&mut self, cx: &mut Context<Self>) {
        self.focus_picker_pending = true;
        cx.notify();
    }

    /// 落位 [`Self::request_picker_focus`] 请求：把项目列表 tab 选中。
    ///
    /// 不按「当前有没有项目」做判断：切换项目是「先关再开」，`on_closed` 一样置位，
    /// 而在项目模式下项目列表并不在中央 Dock 里，`select_panel` 对不持有的面板
    /// 直接返回（`DockArea::select_panel` 首行就是 `placement_of_panel` 取不到即返回），
    /// 所以切换时这条请求是无害的空转——加判断反而可能在 root 尚未刷新的那一帧
    /// 把真正的「关项目」也跳掉。
    pub(crate) fn apply_pending_picker_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.focus_picker_pending) {
            return;
        }
        let (Some(picker), Some(area)) = (self.project_picker.clone(), self.area.clone()) else {
            return;
        };
        let id = PanelId::from(picker.entity_id());
        area.update(cx, |area, cx| area.select_panel(id, window, cx));
        // 【探针】落位结果写日志：关项目后是否真的请求了切回项目列表，实机可对账。
        tracing::info!("【探针】关项目后中央 tab 已切回项目列表 picker={id:?}");
    }
}

/// 把「需要主窗口」的项目动作投递口接到本窗口（`init_workspace` 里调用一次）。
///
/// 项目列表有两处落点：无项目时主窗口中央「项目」tab，有项目时全局设置的
/// 「项目」页。后者点「打开 / 新建 / 打开文件夹 / 示例 / 关闭」时，
/// `project::ui::act_*` 会经此把动作投回主窗口——未保存草稿拦截对话框、
/// `do_close`（关会话）与 `open_path`（重配 Dock / 导航）都必须在主窗口发生，
/// 在设置窗口执行会挂错宿主。
///
/// **必须区分发出窗口**：动作从主窗口自身发出时（无项目状态下的中央「项目」tab），
/// 不能再走 `main.update` —— gpui 在某个窗口 update 期间会把该窗口的槽位 `take()`
/// 走，重入只会拿到 `None` 并返回 `Err("window not found")`。早先这一路是 `let _ =`
/// 吞掉错误，于是「创建项目 / 打开已有项目 / 项目切换」在主窗口里全部静默无效，
/// 只有设置窗口的「项目」页能用。现在同窗口就地执行，跨窗口才投递，且失败要留日志。
fn wire_project_home(
    host: &project::ui::ProjectUiHost,
    inputs: &project::ui::ProjectInputs,
    window: &mut Window,
    _cx: &mut Context<WorkbenchView>,
) {
    let main = window.window_handle();
    let inputs = inputs.clone();
    *host.home.borrow_mut() = Some(Rc::new(move |host_at_call, action, window, cx| {
        let host = host_at_call.clone();
        let inputs = inputs.clone();
        let run = move |window: &mut Window, cx: &mut App| match action {
            project::ui::HomeAction::Switch(path) => {
                project::ui::request_switch(&host, &path, window, cx)
            }
            project::ui::HomeAction::CreateProject => {
                project::ui::request_create_project(&host, &inputs, window, cx)
            }
            project::ui::HomeAction::OpenFolder => {
                project::ui::request_open_folder(&host, &inputs, window, cx)
            }
            project::ui::HomeAction::Sample => project::ui::create_sample(&host, window, cx),
            project::ui::HomeAction::Close => project::ui::request_close(&host, window, cx),
        };
        if window.window_handle().window_id() == main.window_id() {
            // 已经在主窗口里：就地执行，不能重入。
            run(window, cx);
        } else if let Err(e) = main.update(cx, |_root, window, cx| run(window, cx)) {
            // 主窗口已关闭（设置窗口还开着）：动作无处可去，至少别静默。
            tracing::warn!("项目动作投回主窗口失败（主窗口可能已关闭）: {e}");
        }
    }));
}

#[cfg(test)]
mod tests {
    /// 只挂载 + 资产数变化才提示；两者缺一个都不打扰用户。
    #[test]
    fn stale_assets_notice_needs_change_and_mount() {
        assert!(super::stale_assets_notice(3, 3, true).is_none());
        assert!(super::stale_assets_notice(3, 4, false).is_none());
        assert!(super::stale_assets_notice(3, 4, true).is_some());
    }
}
