//! 工作台视图构造、编辑器文档与项目宿主装配。
//!
//! 自 `view.rs` 拆分（行为不变）：只搬运原 `impl WorkbenchView` 行段，
//! 私有方法提为 `pub(super)` 供 `view` 子模块互相调用。

use super::*;
/// 启动期取锁结果（与 `Shared` 解耦：先算结果，再装配共享状态）。
///
/// 启动装配顺序是「解析会话 → 取锁 → 按最终作用域载连接 → 装配 `Shared`」，
/// 所以取锁结果必须先落在类型里，不能在中途直接写 `Shared`（此刻它还没建）。
enum StartupLock {
    /// 启动没有项目：欢迎页。
    None,
    /// 打开成功。`OpenedProject::read_only` 区分「正常持写锁」与「被占用 → 只读打开」，
    /// 两者的锁 / 提示差异由 [`WorkbenchView::apply_startup_lock`] 落进共享状态。
    /// 装进 `Box`：本项目 + store + 锁约有 640 字节，而 `Failed` 只有一条文案——
    /// 启动只走一次，指针跳一下比让整个枚举都撑到 640 字节划算（`large_enum_variant`）。
    Opened(Box<project::service::OpenedProject>),
    /// 取锁 / 载入失败：**不保留会话**，错误进欢迎页的选择器。
    Failed(String),
}

impl StartupLock {
    /// 失败原因（用户可见文案）；`None` = 无项目或打开成功。
    fn failure(&self) -> Option<&str> {
        match self {
            Self::Failed(error) => Some(error.as_str()),
            _ => None,
        }
    }
}

impl WorkbenchView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // P0：先解析当前项目会话（环境变量 → 设置「启动时恢复上次项目」→ 空态），供列表
        // 作用域 / 标题栏 / 草稿箱共用；**连接列表必须按作用域加载**（全局 + 项目 P_），
        // 否则启动后只看到全局连接，要等重新打开项目才出现项目侧连接。
        // 默认（开关关）解析结果为 `None` → 中央欢迎页，用户自己点项目进来。
        let project = crate::services::project_session::resolve(cx);
        // 启动恢复的项目也要**取写锁**——时机与交互式打开一致：**在端口装配之前**
        //（端口只是拄着 `Shared` 的句柄，真正读锁状态是调用 / 渲染那一刻）。
        //
        // 先取锁、再装配 `Shared`：`Shared::with_connections` 要用**最终**作用域的连接
        // 初始化选中项，而取锁失败会让作用域退回「无项目」。
        let startup = Self::acquire_startup_project(project.as_ref());
        let startup_error = startup.failure().map(str::to_string);
        // 恢复失败**不能假装打开**：会话退回空态，错误留给欢迎页的选择器。
        // 否则标题栏显示项目名、实际既没锁也没 store，写操作要到别处才报错。
        let project = if startup_error.is_some() { None } else { project };
        let project_root = project.as_ref().map(|p| p.root.clone());
        let (connections, notice) =
            crate::services::workspace_loader::load_connections_for_scope(project_root.as_deref());
        let shared = Shared::with_connections(connections, notice);
        *shared.project.borrow_mut() = project;
        Self::apply_startup_lock(&shared, startup);
        // 分析底座：项目分析库先发布给联邦会话，切档时 `analytics` 才在 SQL 里可见
        // （全局库 `rds_global` 已退役，见 `services::analysis_bases`）
        crate::services::analysis_bases::sync(project_root.as_deref());
        // C7c：插件 SSH 隧道的项目路径跟着项目根一起切（与上一行同一时机）。
        // 装配（`install_shared`）已在 app 启动时做过一次，这里只更新路径槽。
        crate::services::plugin_tunnel::sync_active_project_root(project_root.as_deref());

        // 联邦执行侧（工作线程）不持项目根：进项目就发布一次快照（连接 → 别名、主源），
        // 否则「已登记但没开本地加速」的源要等数据面板刷新过一次才被认成联邦源，
        // 「上次设的主源」也要等刷新过才恢复（`FederatedSourcePort::records` /
        // `federation::federated_plan` 读的就是这两份快照）。
        match project_root.as_deref() {
            Some(root) => {
                if let Err(error) = engine::persistence::analysis_sources::publish_project(root) {
                    tracing::warn!("发布分析源登记快照失败：{error}");
                }
                // 「加速档有值 ⇒ 登记表有行」在读取侧也补一遍（只补、不删）：手工改库 / 上次
                // 写一半留下的缺口，进项目就自愈；补出来的行紧接着会被下面的重放挂上。
                match engine::analysis::registration::reconcile_project_sources(root) {
                    Ok(report) if !report.added.is_empty() => tracing::info!(
                        "登记对账：按连接标识补了 {} 行（{}）",
                        report.added.len(),
                        report.added.join(", ")
                    ),
                    Ok(report) if !report.unlinked.is_empty() => tracing::info!(
                        "登记对账：{} 行 conn 没有连接指向（{}）——只报不删",
                        report.unlinked.len(),
                        report.unlinked.join(", ")
                    ),
                    // 来源连接查不到（连接可能已删）：行里还留着 ATTACH 原文，删不删由用户决定。
                    Ok(report) if !report.broken.is_empty() => tracing::info!(
                        "登记对账：{} 行的来源连接查不到（{}）——只报不删",
                        report.broken.len(),
                        report.broken.join(", ")
                    ),
                    Ok(_) => {}
                    Err(error) => tracing::warn!("登记对账失败（不挡进项目）：{error}"),
                }
                // 旧登记 → 新两表的一次性导入（幂等）：047 只搬得动明文列，端口/账号/口令在
                // `secret_enc` 密文里，必须由 Rust 解密后补成 `analysis_credentials` 行。
                // 失败不挡进项目：旧通路还在，下次进项目会再试。
                match engine::persistence::legacy_import::run_in_project(root) {
                    Ok(report) if report.has_gaps() => tracing::warn!(
                        "旧登记导入：扫描 {}，导入 {}，留待人工 {}",
                        report.scanned,
                        report.imported,
                        report.skipped.len()
                    ),
                    Ok(report) if report.imported > 0 => tracing::info!(
                        "旧登记导入：扫描 {}，导入 {}",
                        report.scanned,
                        report.imported
                    ),
                    Ok(_) => {}
                    Err(error) => tracing::warn!("旧登记导入失败（不挡进项目）：{error}"),
                }
                // 登记重放：`enabled` 的行在面板会话里挂一遍（失败只记现状，不挡进项目）
                match engine::duckdb::federation::bootstrap::replay_project(root) {
                    Ok(report) if !report.is_clean() => tracing::warn!(
                        "登记重放：挂上 {}，失败 {}，停用跳过 {}；首个失败：{}",
                        report.mounted.len(),
                        report.failed.len(),
                        report.skipped,
                        report
                            .failed
                            .first()
                            .map(|(alias, reason)| format!("{alias} — {reason}"))
                            .unwrap_or_default()
                    ),
                    Ok(report) if !report.mounted.is_empty() => tracing::info!(
                        "登记重放：挂上 {} 个源（停用跳过 {}）",
                        report.mounted.len(),
                        report.skipped
                    ),
                    Ok(_) => {}
                    Err(error) => tracing::warn!("登记重放失败（不挡进项目）：{error}"),
                }
            }
            // 没有项目（欢迎页）：清掉上一次项目的别名 / 主源 / 项目根
            None => engine::persistence::analysis_sources::clear_project(),
        }
        let mut view = Self::assemble(shared, cx);
        view.install_startup_side_effects(startup_error);
        view
    }

    /// 测试装配：项目会话由调用方给（临时目录），**跳过有真机副作用的四步**——
    /// 会话解析、项目**写锁**（会锁住开发机上的示例项目）、项目名册读盘、规则目录监听（后台线程）；
    /// 连接列表为空（用例不需要真连接）。
    ///
    /// 其余（端口注入 / 面板装配 / `render` 消费请求）与 [`Self::new`] **同一条路**：
    /// 「草稿双击 → 编辑器」那条宿主分支过去盖不住的原因就是拿不到工作台本身
    /// （同源账：`docs/architecture/connection/connection-dialog-architecture.md` §14 #9）。
    pub fn new_for_test(project: Option<project::ui::OpenProject>, cx: &mut Context<Self>) -> Self {
        let shared = Shared::with_connections(Vec::new(), None);
        *shared.project.borrow_mut() = project;
        // 本版没有语言服务驱动（M7 F-5 口径 ①）：真机与测试装配同一条路，不再有
        // 「要不要起 server」的档位差别——也就没有测试副作用可躲。
        Self::assemble(shared, cx)
    }

    /// 装配核心（真机与测试**共用这一份**）：端口注入 → 项目宿主 → 重绘桥。
    ///
    /// 调用方负责先建好 `Shared`（带项目会话与连接快照），以及自己那档的启动副作用。
    pub(super) fn assemble(shared: Shared, cx: &mut Context<Self>) -> Self {
        // B11 / 刀 B-2g / M6：旧 `editor::shared::EditorShared` 与其宿主端口 `WorkbenchEditorHost`
        // **已整体退场**（矩阵 §7.5）：它最后三条 attach（`editor_insight` ×2 / `editor_table_keys`）
        // 的读者全在自 B-1b 起不再上屏的旧 `view/host/**`（`sort.rs` / `grid.rs` / `export.rs`），
        // 新栈结果区（`crates/app/src/editor_result_*`）对它们零引用——键列探测走
        // `probe_key_columns`，「洞察此列」显式 `insight_available: false`（本版不提供）。
        // 这里不再实例化旧 `EditorShared`，也不再构造旧宿主；项目桥 / 连接快照改经 `Shared`
        // 的接缝插座（刀 B-2b 起），不依赖它。
        // 【LSP】语言服务端口（#3）**已退**（M7 F-5，矩阵 §7.7）：旧 `WorkbenchLsp` 只服务
        // Python（`.py` → jedi-language-server），其唯一调用者是自 B-1b 起不再上屏的旧
        // `EditorHostPanel`；新 `EditorView` 没有 LSP 的补全 / hover 接缝。用户口径
        // ①「本版如实不提供」：状态栏显示「本版未启用」，不摆启停、不起常驻子进程。
        // A12 / A9 / B1 / B13 / T1.6：会话存储、另存为路径、连接列表、通道门控、源清单
        // 五条 attach **已退**（矩阵 §7.5 #4/#5/#6/#7/#8）。会话走新栈
        // `crates/app/src/editor_ports/session.rs`，另存为走 `gateway.save_as` 与
        // `editor_file_dialogs`（B-2e），通道 / 连接 / 源清单由新栈 `SessionView` 与
        // 导航缓存承担——五条端口槽的读者全在不再上屏的旧 `view/host/**`。
        // B13 / T1.6：通道门控与源清单**已退**（同矩阵 §7.5 #7/#8）。
        // 【B8 余项】「打开历史面板」端口与项目锁端口**已退**（矩阵 §7.5 #11/#12）：
        // 前者读者是旧工具栏「⟲ 历史」按钮（右栏历史 tab 的数据走 `HistoryPort`，
        // 不读此槽）；后者读者是旧执行路径，新栈 `editor_services::sql::executor` 自带
        // 「写源库拒绝」四道门（项目只读一档的等价性待核，见 §7.5.2 #12 备注）。
        // B9 补全端口（#13）**已退**（M7 F-6c，矩阵 §7.5 #13）：旧补全端口的唯一读者是
        // 旧编辑器的候选目录与「目录快照注入」两条链，两条都已在新栈承担——补全候选
        // （`editor_services::sql::completion`）与打字期诊断（接缝 `refresh_diagnostics`
        // → `AppEditorGateway::pump_diagnostics`）都直接读 `MetadataPort` 的同一份目录缓存。
        // #54 C6/C7 跳转定义（`show_document`）与「引用页」导航定位（`reveal_object`）
        // 两条端口**已退**（矩阵 §7.5 #14/#15）：读者分别是旧编辑器跳转与旧结果集引用页。
        // 【结果集引用页】的入队 / 消费在新栈结果区另行承担，不在 `EditorShared` 上。
        // T2c-1 / #20 的 schema 端口与内核注册表端口**已退**（矩阵 §7.5 #16/#17）：
        // 前者读者是旧状态栏面包屑（新栈 `set_schema` 由宿主回写、数据来自导航缓存），
        // 后者读者是旧执行源「内核」档菜单，且注入时会**后台探测一次内核**（实打实的启动开销）。
        // 【B7 切片三】表结构端口**已退**（M6）：旧读者是 `view/host/results/{grid,export}.rs`
        // 的「导出 SQL Updates 键列」，新栈等价物是 `editor_result_edit::probe_key_columns`。
        // M1：排序偏好与首屏项目列表（无项目时）都在构造期完成，避免在 `render` 里做 I/O
        //（GPUI-kit 编码指南：副作用不得放在 render）。偏好走 `SettingsService`（唯一读路径），
        // 不直读 `settings.json`：`app` 已在开窗前 `SettingsService::init`（K1）。
        {
            let saved_sort = settings::SettingsService::project_sort_mode(cx);
            let sort = project::ui::ProjectSort::from_key(&saved_sort);
            shared.project_ui.borrow_mut().picker.sort = sort;
        }
        // 项目视图宿主：注入状态句柄 / 重绘 / 编辑区桥 / 排序偏好 / 打开后刷新。
        // 编辑区桥只经 `Shared` 的接缝插座读编辑器文档（刀 B-2b 起旧 `EditorShared` 一路已删）。
        let host = crate::components::project_host::build_host(&shared, cx.entity().downgrade());
        // 对话框层挂载点在 `WorkbenchView::render`；`Root` 的 notify 不会传到子视图，
        // 因此把宿主重绘桥注入 `Shared`，供打开 / 关闭对话框的入口调用。
        {
            let weak = cx.entity().downgrade();
            *shared.host_redraw.borrow_mut() = Some(Rc::new(move |cx: &mut App| {
                if let Some(view) = weak.upgrade() {
                    view.update(cx, |_, cx| cx.notify());
                }
            }));
        }
        // Dock 标签 ✕ 关闭口（刀5 缺口修复）：vendor 点 ✕ 只问面板 `request_close`，
        // 面板把带 key 的请求经此槽交回工作台，复用执行中 / 事务 / 脏态同一套闸门。
        {
            let weak = cx.entity().downgrade();
            *shared.document_close_slot.borrow_mut() =
                Some(Rc::new(move |key, window: &mut Window, cx: &mut App| {
                    if let Some(view) = weak.upgrade() {
                        view.update(cx, |this, cx| {
                            this.close_editor_document(key, window, cx);
                        });
                    }
                }));
        }
        
        Self {
            shared,
            area: None,
            sidebar: None,
            editor: None,
            right_sidebar: None,
            left_nav_tab: None,
            left_scratch_tab: None,
            left_resource_tab: None,
            left_plugin_tab: None,
            plugin_manager: None,
            config_center: None,
            right_insight_tab: None,
            right_mock_tab: None,
            right_history_tab: None,
            right_archive_tab: None,
            right_data_objects_tab: None,
            right_audit_tab: None,
            federated_entry_expanded: false,
            quick_open_palette: None,
            quick_open_open_pending: false,
            quick_open_mode_pending: Mode::Default,
            settings_window: None,
            project_inputs: None,
            project_picker: None,
            focus_picker_pending: false,
            project_host: Some(host),
            _editor_subscription: None,
            _archive_subscription: None,
            _dock_toggle_subscription: None,
            _insight_ws_subs: Vec::new(),
            _insight_rules_watcher: None,
            editor_hosts: Vec::new(),
            _editor_status_subs: Vec::new(),
            scratchpad_meta_pump: None,
            persist_pump: None,
            data_objects_pump: None,
            data_objects_sig: None,
            data_objects_pending_sig: None,
            receipt_pump: None,
            catalog_pump: None,
            dock_skin: None,
            applied_layout_locked: None,
        }
    }

    /// 启动恢复的项目也要**取写锁**：`project_ui.lock/read_only` 原本只在交互式打开时写，
    /// 而启动路径直接装会话——结果是「另一实例占着同一个项目」时两边都以为自己可写，
    /// 各模块的只读护栅（mock 的四个出口 / 资源库 / 草稿箱 / 编辑器替换）全部不生效。
    /// 处置与交互式打开一致：被占用 → 只读打开 + 提示；打开失败 → 退回空态 + 错误可见。
    fn acquire_startup_project(project: Option<&project::ui::OpenProject>) -> StartupLock {
        let Some(project) = project else {
            return StartupLock::None;
        };
        match project::service::open(&project.root) {
            Ok(project::service::OpenOutcome::Opened(opened)) => {
                StartupLock::Opened(Box::new(opened))
            }
            // 被占用：与交互式打开同一处置（只读打开 + 提示）。只读也失败（例如结构损坏）
            // 就退回空态——启动路径没有用户可点的「仍要打开」，不能瞎猜。
            Ok(project::service::OpenOutcome::Busy(_)) => {
                match project::service::open_read_only(&project.root) {
                    Ok(opened) => StartupLock::Opened(Box::new(opened)),
                    Err(error) => {
                        tracing::warn!("启动只读打开项目失败：{error}");
                        StartupLock::Failed(error)
                    }
                }
            }
            Err(error) => {
                tracing::warn!("启动恢复项目失败：{error}");
                StartupLock::Failed(error)
            }
        }
    }

    /// 把取锁结果写进共享状态（`store` 仅用于确认加载成功，与 `project::ui::apply_opened` 同口径）。
    fn apply_startup_lock(shared: &Shared, startup: StartupLock) {
        let StartupLock::Opened(opened) = startup else {
            return;
        };
        let (store, lock, read_only, summary) = (*opened).into_parts();
        drop(store);
        let mut ui = shared.project_ui.borrow_mut();
        ui.lock = lock;
        ui.read_only = read_only;
        // 标题栏项目菜单的「归档 / 取消归档」按这份缓存出文案：启动路径也写一次，
        // 否则重启后菜单永远显示「归档」（实际可能已归档）。
        ui.current_archived = summary.status == "archived";
        ui.notice = read_only.then(|| "只读打开：该项目已被另一实例占用".to_string());
    }

    /// 启动期的三件事：项目名册预载、启动失败的提示落点、洞察规则目录监听。
    ///
    /// 都在构造期做（而非 render）——沿用 GPUI-kit 编码指南「副作用不得放在 render」，
    /// 也保证窗口首帧前监听已就位；目录由「当前项目根」现算，故先告知监听器当前项目
    /// （切换时在 `refresh_after_open` 再告知）。
    pub(super) fn install_startup_side_effects(&mut self, startup_error: Option<String>) {
        // 项目名册**总是**读一次：有项目时欢迎 tab 默认隐藏，但标题栏「回到欢迎页」与
        // 设置「项目」页都渲染这份列表——启动不预载，它们会停在 `picker.loaded = false`
        // 的「加载中…」空态（2026-11-27 修）。
        if let Some(host) = self.project_host.as_ref() {
            project::ui::load_picker(host);
        }
        // 取锁 / 载入失败时用户就在欢迎页上，错误落进选择器（`notice` 也只在选择器里渲染）。
        if let Some(error) = startup_error {
            self.shared.project_ui.borrow_mut().picker.error = Some(error);
        }
        insight::set_watched_project_root(self.shared.project_root());
        self._insight_rules_watcher = Some(insight::RulesWatcher::spawn());
    }

    /// 【草稿箱 → 编辑器】已挂进中央 Dock 的文档钥匙（供窗口级用例断言「请求消费后真的有一份文档进了中央 Dock」）。
    ///
    /// 返回钥匙而不是面板实体：刀 B-1b 后工作台不再持有编辑器类型，面板本体在 app 侧网关；
    /// 要读文档事实（标题 / 路径 / 脏）走 `Shared::editor_gateway().documents()`。
    pub fn editor_panels_for_test(&self) -> Vec<crate::editor_seam::DocKey> {
        self.editor_hosts.clone()
    }

    /// 共享状态句柄（供窗口级用例从**生产请求槽**发起打开：`Shared::request_open_in_editor`）。
    pub fn shared_for_test(&self) -> Shared {
        self.shared.clone()
    }

    /// 在编辑器中打开一个文件（打开菜单 / 数据库导航“在 SQL 编辑器中打开”调用）
    ///
    /// 走 `editor::persist::open_file`：
    /// - **同路径已打开只激活、不重读**（重读会冲掉未保存的编辑）；
    /// - 新文档则建面板并加入中央 tab 组（`DockArea::add_panel`）。
    pub fn open_in_editor(
        &mut self,
        path: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.open_in_editor_with(path, false, None, window, cx)
    }

    /// 同上，但带上**只读位**（M6 的存档本体：编辑器只读，改它要先去取回）。
    ///
    /// 只读由发起方判定（编辑器不认识 `resources/`），两条路只在“建文档时置不置只读”上分叉：
    /// 已打开的文档仍旧只激活（不悄悄把用户手上的文档锁掉）。
    pub(crate) fn open_in_editor_with(
        &mut self,
        path: std::path::PathBuf,
        read_only: bool,
        reveal: Option<crate::panels::RevealTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        tracing::info!(path = %path.display(), read_only, "【探针】open_in_editor_with 进入：在编辑器打开文件");
        let Some(gateway) = self.shared.editor_gateway() else {
            return Err("编辑器未装配（接缝插座为空）".to_string());
        };
        // M5 Phase C-2：草稿带连接绑定（`file_meta`）时，打开即预选。
        // 只对**新建**文档生效——同路径已打开走的是“只激活”，适配器不重绑（不覆盖用户手动改过的连接）。
        let conn = self.scratchpad_preferred_connection(&path);
        let opened = gateway
            .open_file(path.as_path(), read_only, conn.as_deref(), window, cx)
            .map_err(|reason| format!("打开文件失败：{reason}"))?;
        self.show_document(opened.key.clone(), window, cx);
        // M5 Phase C：命中跳行——打开（或激活）后把光标/选区落到目标行。
        // 行列换算与滚动在内核（`EditorView::reveal`），接缝只带 line / column。
        if let Some(target) = reveal {
            let column = target.span.map(|(start, _)| start).unwrap_or(0);
            if let Err(reason) = gateway.reveal(&opened.key, target.line as usize, column, window, cx) {
                tracing::warn!("跳行失败：{reason}");
            }
        }
        Ok(())
    }

    /// 草稿路径 → 打开时应预选的连接（非草稿 / 未绑定 / 连接已不在下拉里 → `None`）。
    ///
    /// 读的是草稿元数据（`.RSmeta/scratchpad/config.json` 的 `file_meta`），属「元数据级操作
    /// 保持同步」的既定口径（K1c），与侧栏引用增删改同路；任何一步失败都退化为“不预选”。
    pub(super) fn scratchpad_preferred_connection(&self, path: &std::path::Path) -> Option<String> {
        let (store, runtime) = self.shared.scratchpad_store().ok()?;
        let relative = store.relative_path_of(path)?;
        let meta = runtime.block_on(store.file_meta(&relative)).ok()?;
        let conn_id = meta.preferred_connection()?;
        // 已被删除的连接不预选：它不在下拉里，绑上去只会让执行报错。
        // 判据取自导航连接快照（旧 `EditorShared::connection_options()` 是同一份列表的镜像，
        // 刀 B-1b 后不再读旧服务）。
        let known = self
            .shared
            .connections
            .borrow()
            .iter()
            .any(|item| item.id.as_str() == conn_id);
        known.then(|| conn_id.to_string())
    }

    /// 打开一条查询（B11）：导航「在 SQL 编辑器中打开 / 查看数据 / 生成 SQL」与拖拽共用
    ///
    /// 语义（原型 §1.2 入口语义）：
    /// - 复用条件很窄：**未命名 + 内容空 + 同一绑定**的 SQL 文档（连续点几次“打开”不刷标签）；
    /// - 否则新建一份绑定了该连接的未命名 SQL 文档；
    /// - 带 SQL 时追加到目标文档（`Shared::append_sql`：**追加不覆盖**，用户手里的草稿不会没了）；
    /// - `run = true`（「查看数据」）时打开后立即执行整篇（关掉 M4 遗留的“查看数据不自动执行”）。
    pub fn open_query_document(
        &mut self,
        request: QueryRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 请求带了连接就把导航的当前连接也切过去（与点该连接同口径）
        if let Some(conn_id) = request.conn_id.as_deref() {
            let idx = self
                .shared
                .connections
                .borrow()
                .iter()
                .position(|c| c.id == conn_id);
            if let Some(idx) = idx {
                self.shared.selected.set(Some(idx));
                self.shared.invalidate_nav_cache();
            }
        }

        let Some(gateway) = self.shared.editor_gateway() else {
            self.shared
                .say_error("编辑器未装配（接缝插座为空）".to_string(), cx);
            return;
        };
        // 复用规则（未命名 + 内容空 + 同一绑定才复用）与不变式（带 SQL 追加不覆盖）都在
        // 适配器 `open_query` 里，工作台不重复判一遍——两套判据迟早会分叉。
        let sql = request.sql.trim();
        match gateway.open_query(sql, request.run, request.conn_id.as_deref(), window, cx) {
            Ok(key) => self.show_document(key, window, cx),
            Err(reason) => self
                .shared
                .say_error(format!("打开查询失败：{reason}"), cx),
        }
    }

    /// 关闭所有**未命名**文档（M1 项目切换的「未保存草稿」拦截用：内容已另存或用户选择丢弃）
    ///
    /// 只关未命名的：有路径的文档是真实文件，项目切换不该把它们关掉。
    /// 控制台档**不在此列**：它的内容只属于这一次会话，但项目切换不该顺手把用户敲着的
    /// SQL 抹掉——它不落草稿、不进项目根（见 `project_host::drafts_from`），留着无害。
    /// 走到这里时脏状态已被上游处理过（已保存 / 用户选了丢弃），所以用 `discard` 直接收，
    /// 不再问一遍——项目切换不该弹两次确认。
    pub fn close_untitled_editor_documents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gateway) = self.shared.editor_gateway() else {
            return;
        };
        let untitled: Vec<crate::editor_seam::DocKey> = gateway
            .documents()
            .into_iter()
            .filter(|face| face.untitled && !face.transient)
            .map(|face| face.key)
            .collect();
        for key in untitled {
            if let Err(reason) = gateway.discard(&key, window, cx) {
                // 没有面板（已不在 Dock 上）/ 数据层不收：记日志，不打断项目切换
                tracing::warn!("关闭未命名文档失败 {key:?}：{reason}");
            }
            self.editor_hosts.retain(|mounted| mounted != &key);
        }
    }

    /// 把一份已存在于 `EditorService` 的文档接到界面上（建面板 / 复用已有面板）
    pub fn show_document(
        &mut self,
        document: crate::editor_seam::DocKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::editor_seam::{DocKey, EditorSignal};

        let Some(gateway) = self.shared.editor_gateway() else {
            return;
        };
        // 已关闭的不参与复用（Dock 摘除 = 文档已关，两者一一对应）
        let live: Vec<DocKey> = gateway
            .documents()
            .into_iter()
            .map(|face| face.key)
            .collect();
        self.editor_hosts.retain(|key| live.iter().any(|mounted| mounted == key));

        let Some(area) = self.area.clone() else {
            return;
        };
        // `mount` 是幂等 + 置前：没有就挂、有就切前台，工作台不需要自己判"挂过没有"
        if let Err(reason) = gateway.mount(&document, &area, window, cx) {
            self.shared
                .say_error(format!("打开文档失败：{reason}"), cx);
            return;
        }
        // 会话登记（K1c / K11a）：每次 show 都按文档**当前绑定**幂等同步一个编辑器独占会话。
        // 必须放在“已在册”提前返回之前：首次 show 时文档可能还没绑连接（`face.connection=None`），
        // 之后后绑 / 换绑再 show（切回 tab、绑定回调重显）若被提前返回跳过，就再也不会补登记，
        // 首次执行会在引擎侧报 `CONN_NO_ACTIVE`；执行桥（`editor_ports::sql`）提交前另有兜底。
        // `open_session` 同键幂等，换连接时把会话归属迁移到新连接（见 `SessionStore::open`）。
        if let Some(face) = gateway.documents().into_iter().find(|face| face.key == document)
            && let Some(conn) = face.connection.as_deref()
        {
            engine::connection_manager::get_connection_manager()
                .open_session(conn, document.as_str());
        }
        if self.editor_hosts.iter().any(|mounted| mounted == &document) {
            return; // 已在册：订阅早已建好，`mount` 也已经把它切到前台（会话上面已幂等同步）
        }
        self.editor_hosts.push(document.clone());

        // 状态变化 → 宿主重绘 → 全局状态栏活动文档上下文段刷新
        // （内容 / 连接 / Schema / 通道 / 事务 / 执行 / 消息都会发 StatusChanged）
        //
        // **一份文档只订一次**：重复订阅会让同一次失败弹两条通知。
        // 上游三条事件由网关折成接缝信号（`EditorSignal`），工作台只认语义不认编辑器类型。
        if let Some(seat) = gateway.signals(&document, cx) {
            let sub = cx.subscribe_in(
                &seat,
                window,
                |this, _seat, signal: &EditorSignal, _window, cx| {
                    match signal {
                        EditorSignal::StatusChanged(_) => cx.notify(),
                        EditorSignal::FederatedChannelActivated(_) => {
                            // 首切联邦：把共用那份数据对象面板展开一次，让「有哪些源可用」
                            // 直接出现在右边；用户关掉之后不再抢回来。
                            if !this.federated_entry_expanded {
                                this.federated_entry_expanded = true;
                                this.shared.open_right_panel(
                                    crate::view::RightPanel::DataObjects,
                                    cx,
                                );
                            }
                            cx.notify();
                        }
                        EditorSignal::ExecutionFailed { reason, .. } => {
                            // 执行失败 → 弹全局错误通知（Error 类型，不自动消失）。
                            // 这是**唯一**一处弹：网关里的旧 `failure_sink` 已改成只写日志，
                            // 否则同一次失败会弹两条。
                            notification::notify_error("SQL 执行失败", Some(reason.as_str()), cx);
                            cx.notify();
                        }
                    }
                },
            );
            self._editor_status_subs.push(sub);
        }
    }

    /// 恢复上次的全部编辑器会话（A12 + E3 多文档恢复）
    ///
    /// 内容与模式取自会话（**不是从磁盘重读**：用户上次可能没保存），光标/选区交回面板。
    /// 顺序：最早编辑的先开（tab 从左到右按历史），最近编辑的最后开并成为活动文档。
    /// 恢复成功后把启动时那份空的未命名文档收掉，免得每启动一次多一个空标签。
    ///
    /// 调用时机：`init_workspace` 的 `cx.defer_in`（读库是 I/O，不在构造与渲染里做）。
    pub fn restore_sessions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gateway) = self.shared.editor_gateway() else {
            return;
        };
        // 启动时那份空的未命名文档（构造里开的）——恢复成功后收掉，免得每启动一次多一个空标签。
        // 判据只认"未命名"：内容空不空是编辑器语义，接缝不提供、宿主也不该判。
        let blank = gateway
            .documents()
            .into_iter()
            .find(|face| face.untitled && !face.transient)
            .map(|face| face.key);

        // 顺序由实现方按库的倒序取反给出（最早编辑的先开），工作台只按序挂 tab
        // 传当前项目根：会话库是全局表，只恢复属于这个项目的文档（别的项目上次的
        // 行留在库里，不该被开进来）。
        let root = self.shared.project_root();
        let keys = match gateway.restore_sessions(root.as_deref(), window, cx) {
            Ok(keys) => keys,
            Err(reason) => {
                tracing::warn!("会话恢复未执行：{reason}");
                return;
            }
        };
        // 没有任何会话可恢复：保留启动那份空白文档。否则下面「收掉空标签」会把编辑区收成
        // 空的——首次启动（会话库为空）本该看到一份空白 SQL，而不是一块什么都没有的区域。
        if keys.is_empty() {
            return;
        }
        for key in keys {
            self.show_document(key, window, cx);
        }
        // 收掉空标签：恢复出来的文档都没覆盖它时，它还是那份未命名空文档
        if let Some(blank) = blank
            && gateway
                .documents()
                .into_iter()
                .any(|face| face.key == blank && face.untitled && !face.transient)
        {
            if let Err(reason) = gateway.discard(&blank, window, cx) {
                tracing::warn!("收掉启动空标签失败：{reason}");
            }
            self.editor_hosts.retain(|mounted| mounted != &blank);
        }
    }

    /// 窗口真正退出前：把**每一份**打开的文档的会话落库（E3）。
    ///
    /// 为什么必须有这一步：会话此前只在 `Ctrl+S` 与「关掉这一份文档」时写，
    /// 而点 ✕ / `Alt+F4` 走的是平台关闭路径——没有任何钩子，敲了一半的 SQL 会直接丢。
    /// 本方法由 app 层注册在 `Window::on_window_should_close` 上（见 `crates/app/src/main.rs`）。
    ///
    /// 只存会话、**不问用户**：这里是兜底而不是拦截（拦截在「关单个文档」那条路上，
    /// 有完整的三态确认）。存失败不阻断退出——绝不能因为写库失败把人关在窗口里。
    pub fn save_all_editor_sessions(&mut self, cx: &mut Context<Self>) {
        let Some(gateway) = self.shared.editor_gateway() else {
            return;
        };
        // 存哪些（空文档 / 未命名 / 默认布局跳过）是编辑器语义，判据在实现方
        match gateway.save_sessions(cx) {
            Ok(saved) => tracing::info!("退出前落会话 {saved} 条"),
            Err(reason) => tracing::warn!("退出前落会话未成功：{reason}"),
        }
    }

    /// 关闭当前编辑器文档（`Ctrl+W`）
    ///
    /// 键位绑在编辑器面板的 `editor` context 上（A10），但**由宿主执行**：
    /// 面板移除时会回调它自己的 `on_removed`，而 `DockArea` 移除面板要读面板本体，
    /// 从面板自己的 `update` 里发起就是重入。宿主不在那个 `update` 中，可以安全地做。
    /// 脏文档由 [`Self::close_editor_document`] 弹三态确认（保存 / 不保存 / 取消）。
    pub fn close_active_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gateway) = self.shared.editor_gateway() else {
            return;
        };
        let Some(key) = gateway.active() else {
            return;
        };
        tracing::info!(doc = key.as_str(), "【探针】close_active_editor 进入：关闭当前编辑器文档（Ctrl+W）");
        self.close_editor_document(key, window, cx);
    }

    // ══════════════════════════════════════════════════════════════════
    // 编辑器文档的宿主级动作（A9）：关闭三态 / 另存为 / 打开文件
    //
    // 这几件事只能宿主做：① 让 Dock 移除面板（面板自己发起是重入）；② 弹对话框（要
    // `Root` 与对话框层，宿主 render 已挂）；③ 弹系统文件对话框（`rfd` 是宿主依赖）。
    // 编辑器侧的判定（脏不脏、要不要另存为）由接缝给出；流程编排归这里。
    // ══════════════════════════════════════════════════════════════════

    /// 关闭一份编辑器文档：先过「执行中」闸门，再按事务 / 脏态决定是否追问。
    pub fn close_editor_document(
        &mut self,
        key: crate::editor_seam::DocKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gateway) = self.shared.editor_gateway() else {
            return;
        };
        let Some(face) = gateway.documents().into_iter().find(|face| face.key == key) else {
            return;
        };
        // 执行中闸门（刀5）：还有在飞 / 排程执行时先让用户裁决，避免关 Tab 后任务与迟到事件无人接管。
        // 确认「取消并关闭」走 [`Self::cancel_and_close_document`]，它发完取消请求后直接进后续编排。
        if face.executing {
            let weak = cx.entity().downgrade();
            open_executing_confirm(face.title.clone(), key, weak, window, cx);
            return;
        }
        self.close_after_execution_gate(key, face, window, cx);
    }

    /// 执行中闸门已通过后的关闭编排：事务闸门 → 控制台档直关 → 脏文档三态确认。
    ///
    /// 单独成方法是为了让「取消并关闭」发完取消请求后复用同一套后续闸门，而不是重入
    /// [`Self::close_editor_document`] 再被执行中框挡住（取消是异步的，executing 不会当帧清除）。
    fn close_after_execution_gate(
        &mut self,
        key: crate::editor_seam::DocKey,
        face: crate::editor_seam::DocumentFace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 事务闸门（K1c）：这是该连接最后一个使用者、且连接上还欠着未提交事务时，
        // 先让用户裁决（提交 / 回滚 / 取消）。不留这一步的话，tab 关了事务还在引擎里挂着，
        // 新开的 tab 连同一个库会一头扎进那个未提交事务——看到的是别人没提交的数据。
        if let Some(conn) = face.connection.clone()
            && self.is_last_owner_with_transaction(&conn, &key)
        {
            let weak = cx.entity().downgrade();
            open_tx_confirm(face.title.clone(), key, conn, weak, window, cx);
            return;
        }
        // 控制台档（`open_console`）：寿命就是这一次打开——关了内容就没有，问"要不要保存"
// 等于给一个注定要丢的缓存弹保存框。直接摘，但事务闸门仍要过（连接上的未提交
// 事务是引擎里的事实，跟 tab 死活无关）。
        if face.transient {
            self.discard_document(&key, window, cx);
            return;
        }
        // 干净：直接摘；脏：三态确认（取消什么都不做——小改动常来自误触关闭）
        if !face.dirty {
            self.discard_document(&key, window, cx);
            return;
        }
        let weak = cx.entity().downgrade();
        open_close_confirm(face.title, key, weak, window, cx);
    }

    /// 执行中确认框选「取消并关闭」：先经 seam 发取消请求（不阻塞等待），再走后续关闭闸门。
    ///
    /// 取消是否被后端受理由 app 侧如实提示（不受理时 `cancel_run` 弹警告）；这里不阻断关闭——
    /// 用户已明确要关 UI，后端查询可能在后台跑完，属已在确认框告知的语义。
    fn cancel_and_close_document(
        &mut self,
        key: &crate::editor_seam::DocKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gateway) = self.shared.editor_gateway() else {
            return;
        };
        let accepted = gateway.cancel_execution(key, cx);
        if !accepted {
            tracing::warn!(
                doc = key.as_str(),
                "关闭文档前取消请求未被受理（或本就没有在跑的执行），继续关闭 UI"
            );
        }
        // 重新取最新快照：取消后执行态 / 脏态可能变化；跳过执行中闸门，直接进后续编排。
        let Some(face) = gateway.documents().into_iter().find(|face| &face.key == key) else {
            return;
        };
        self.close_after_execution_gate(key.clone(), face, window, cx);
    }

    /// 关掉一份文档（**不再问脏**）：调用方已就未保存改动拿到用户选择。
    ///
    /// 只应有两条调用路径：文档本来就干净、用户在关闭确认里选了「不保存」/ 已保存成功。
    fn discard_document(
        &mut self,
        key: &crate::editor_seam::DocKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gateway) = self.shared.editor_gateway() else {
            return;
        };
        // 关掉前把会话放掉（K1c / K11a）：事务闸门已经在 `close_editor_document` 过了，
        // 走到这里的都是"事务已了结或本来就没有"的文档。会话键就是文档 id，没登记过时
        // 释放如实回 Unknown，不会误伤别人。
        let doc = key.as_str().to_string();
        let doc_for_task = doc.clone();
        if let Err(reason) = engine::session::blocking({
            let manager = engine::connection_manager::get_connection_manager().clone();
            async move { manager.release_session(&doc_for_task).await }
        }) {
            tracing::warn!("释放会话失败（文档 {doc}）：{reason}");
        }
        if let Err(reason) = gateway.discard(key, window, cx) {
            self.shared
                .say_error(format!("关闭文档失败：{reason}"), cx);
        }
        self.editor_hosts.retain(|mounted| mounted != key);
    }

    /// 关这份文档会不会把一条还开着事务的连接孤零零留下（K1c / K11a）。
    ///
    /// 判定要看两件事：① 我是这条连接上**最后一个**会话（还有别的 tab 在用就轮不到我问）；
    /// ② 那条连接上确实有活动事务。会话与事务都在引擎里，这里只做一次同步桥查询。
    ///
    /// 查询失败一律当"没有事务"：锁不准可以接受，把人卡在关不掉的窗口里不可接受。
    fn is_last_owner_with_transaction(
        &self,
        conn: &str,
        key: &crate::editor_seam::DocKey,
    ) -> bool {
        let manager = engine::connection_manager::get_connection_manager().clone();
        let sessions = manager.sessions_on(conn);
        let last = sessions.len() == 1 && sessions[0] == key.as_str();
        if !last {
            return false;
        }
        engine::session::blocking({
            let manager = manager.clone();
            let conn = conn.to_string();
            let session = key.as_str().to_string();
            async move {
                // K11c：事务记在会话键（`s:<文档 id>`）上，问连接键永远得到"没有事务"
                manager
                    .has_transaction(&engine::connection_manager::tx_owner_key(
                        &conn,
                        Some(&session),
                    ))
                    .await
            }
        })
        .unwrap_or(false)
    }

    /// 用户在事务闸门里选了「提交」或「回滚」：了结事务、放掉会话引用，再继续关闭。
    ///
    /// 事务了结后仍回到 [`Self::close_editor_document`]——脏文档还要走保存三态，
    /// 这里不替用户决定"内容要不要保存"。
    fn settle_close_transaction(
        &mut self,
        key: &crate::editor_seam::DocKey,
        conn: &str,
        commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conn_id = conn.to_string();
        let session_id = key.as_str().to_string();
        let settled = engine::session::blocking({
            let manager = engine::connection_manager::get_connection_manager().clone();
            let conn = conn_id.clone();
            let doc_for_forget = session_id.clone();
            async move {
                // K11c：这个 tab 的事务记在 `s:<文档 id>` 名下（不是连接 id）
                let owner =
                    engine::connection_manager::tx_owner_key(&conn, Some(&doc_for_forget));
                let outcome = if commit {
                    manager.commit_transaction(&owner).await.map(|_| ())
                } else {
                    manager.rollback_transaction(&owner).await.map(|_| ())
                };
                // 用户已经裁决过这条连接的事务归属：会话一并摘掉，
                // 否则会留一条"没人用却欠着事务"的记录，下次关 tab 又要多问一次。
                manager.forget_session(&doc_for_forget);
                outcome
            }
        });
        match settled {
            Ok(Ok(())) => self.close_editor_document(key.clone(), window, cx),
            Ok(Err(error)) => self.shared.say_error(
                format!("{}失败：{error}", if commit { "提交" } else { "回滚" }),
                cx,
            ),
            Err(bridge) => self
                .shared
                .say_error(format!("事务处理通道不可用：{bridge}"), cx),
        }
    }

    /// 「保存」分支：先写盘（未命名先另存为），成功才关。
    ///
    /// 四条结局分开处理（照旧实现的判据，不合并）：
    /// - 写盘成功 → 关；
    /// - 未命名 / 用户取消另存为 → **不关**（没有路径就没有"已经保存"这回事）；
    /// - 写盘失败（`SaveProblem::Write`）→ 二次确认（重试 / 另存为 / 取消保存），**不关**；
    /// - 其余失败（只读 / 无落点 / 面板不在）→ 状态栏留原因，**不关**（重试不会有不同结果）。
    fn save_then_close(
        &mut self,
        key: &crate::editor_seam::DocKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gateway) = self.shared.editor_gateway() else {
            return;
        };
        let Some(face) = gateway.documents().into_iter().find(|face| face.key == *key) else {
            return;
        };
        if face.untitled {
            // 未命名：没有路径可写，先选一个（用户取消就不关）
            if !self.offer_save_as(key, window, cx, SaveFailureOrigin::SaveAsThenClose) {
                return;
            }
        } else if let Err(problem) = gateway.save(key, cx) {
            self.report_save_failure(
                face.title,
                key.clone(),
                problem,
                SaveFailureOrigin::SaveThenClose,
                window,
                cx,
            );
            return;
        }
        self.discard_document(key, window, cx);
    }

    /// 关闭流程里的「另存为」分支：换落点写盘，成功才关。
    ///
    /// 与 `save_then_close` 的未命名分支同一条路，区别只是用户**明确要求**换个地方
    /// （比如原路径被占用）。写盘再失败仍进二次确认，不会被静默吞掉。
    fn save_then_close_as(
        &mut self,
        key: &crate::editor_seam::DocKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.offer_save_as(key, window, cx, SaveFailureOrigin::SaveAsThenClose) {
            self.discard_document(key, window, cx);
        }
    }

    /// 写盘失败的分流（`Ctrl+S` 与关闭流程共用）。
    ///
    /// 只有 `Write` 值得弹二次确认：文件被占用 / 短暂无权限时"重试"最省事，目标路径本身
    /// 不行时"另存为"能绕开。其余原因（只读 / 无落点 / 面板不在）重试不会有不同结果，
    /// 直接上状态栏——弹一个"点了也不会成功"的框比不弹更糟。
    fn report_save_failure(
        &mut self,
        title: String,
        key: crate::editor_seam::DocKey,
        problem: crate::editor_seam::SaveProblem,
        origin: SaveFailureOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !problem.is_write_failure() {
            self.shared.say_error(problem.to_string(), cx);
            return;
        }
        // 文案直接来自接缝（已含"保存失败："这类完整句），这里**不再**加前缀
        let weak = cx.entity().downgrade();
        open_save_failure(title, key, weak, origin, problem.to_string(), window, cx);
    }

    /// 二次确认里的「重试」：重走**引发本次失败的那条路**，落到当初失败的那份文档上。
    ///
    /// 四条 origin 各回各的入口，不合并成"再保存一次"：`SaveAs` 档必须重新选路径，
    /// 否则用户刚被"原路径不可写"拒绝，重试还在往同一个地方写。
    fn retry_save(
        &mut self,
        key: &crate::editor_seam::DocKey,
        origin: SaveFailureOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match origin {
            SaveFailureOrigin::SaveThenClose => self.save_then_close(key, window, cx),
            SaveFailureOrigin::SaveAsThenClose => self.save_then_close_as(key, window, cx),
            SaveFailureOrigin::Save => self.save_document(key, window, cx),
            SaveFailureOrigin::SaveAs => {
                let _ = self.offer_save_as(key, window, cx, SaveFailureOrigin::SaveAs);
            }
        }
    }

    /// 保存一份文档（写盘成功**不关**）：`Ctrl+S` 与二次确认的「重试」共用。
    ///
    /// 按 key 而不是"当前活动文档"：二次确认弹出后用户可能切了 tab，重试必须落到
    /// 当初失败的那一份上——写到别的文件上是不可接受的事故。
    fn save_document(
        &mut self,
        key: &crate::editor_seam::DocKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 下面两个早退以前是裸 `return`：按了 `Ctrl+S` 却什么都没发生、日志里也没痕迹，
        // 用户只能判断成"保存坏了"。保存链路的每个放弃点都要留回执（状态栏 + 日志）。
        let Some(gateway) = self.shared.editor_gateway() else {
            tracing::warn!("保存未执行：编辑器网关不可用");
            self.shared
                .say_error("保存未执行：编辑器尚未就绪，请稍后重试", cx);
            return;
        };
        let Some(face) = gateway.documents().into_iter().find(|face| face.key == *key) else {
            tracing::warn!(key = key.as_str(), "保存未执行：目标文档不在打开列表");
            self.shared
                .say_error("保存未执行：目标文档已关闭，请重新打开后再保存", cx);
            return;
        };
        if face.untitled {
            // 没有落点：另存为（用户取消就什么也不做，保持脏态）
            let _ = self.offer_save_as(key, window, cx, SaveFailureOrigin::SaveAs);
            return;
        }
        match gateway.save(key, cx) {
            Ok(path) => self.shared.say(format!("已保存 {}", path.display()), cx),
            Err(problem) => self.report_save_failure(
                face.title,
                key.clone(),
                problem,
                SaveFailureOrigin::Save,
                window,
                cx,
            ),
        }
    }

    /// 保存当前文档（`Ctrl+S`）：有路径就写回原处，未命名先走另存为。
    ///
    /// 为什么落在宿主：`doc.save` 是面板的宿主类命令（面板不认路径 / 不弹对话框），
    /// 而"当前是哪份文档"只由宿主的活动指针回答。
    pub fn save_active_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gateway) = self.shared.editor_gateway() else {
            tracing::warn!("保存未执行：编辑器网关不可用");
            self.shared
                .say_error("保存未执行：编辑器尚未就绪，请稍后重试", cx);
            return;
        };
        let Some(key) = gateway.active() else {
            // 焦点在编辑器里但一份文档都没开：以前这里静默 return，
            // 用户按 `Ctrl+S` 得不到任何回应，误以为"保存功能没接线"。
            tracing::warn!("保存未执行：当前没有活动文档");
            self.shared
                .say_error("保存未执行：当前没有打开的文档", cx);
            return;
        };
        self.save_document(&key, window, cx);
    }

    /// 另存为当前文档（`Ctrl+Shift+S`）：系统文件对话框 → 写盘 → 标题跟随
    ///
    /// 写盘失败进二次确认（重试 / 另存为 / 取消保存）；用户取消选择则什么都不做。
    pub fn save_active_editor_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gateway) = self.shared.editor_gateway() else {
            tracing::warn!("另存为未执行：编辑器网关不可用");
            self.shared
                .say_error("另存为未执行：编辑器尚未就绪，请稍后重试", cx);
            return;
        };
        let Some(key) = gateway.active() else {
            tracing::warn!("另存为未执行：当前没有活动文档");
            self.shared
                .say_error("另存为未执行：当前没有打开的文档", cx);
            return;
        };
        let _ = self.offer_save_as(&key, window, cx, SaveFailureOrigin::SaveAs);
    }

    /// 另存为的「选路径 + 写盘」核心；返回是否真的写了盘（`false` = 用户取消 / 失败）。
    ///
    /// 默认目录：未命名文档落**当前项目草稿箱根**（2026-11-25 用户口径：草稿箱 = 我正在做的事，
    /// 未命名 SQL 落进去即入草稿箱管理面）；有路径的文档仍回自己所在目录。
    ///
    /// 写盘失败按 `origin` 进二次确认（`origin` 的"是否随后要关"决定重试的那条路不同）：
    /// 用户取消选择对话框时 `origin` 不进任何流程，返回 `false`。
    fn offer_save_as(
        &mut self,
        key: &crate::editor_seam::DocKey,
        window: &mut Window,
        cx: &mut Context<Self>,
        origin: SaveFailureOrigin,
    ) -> bool {
        let Some(gateway) = self.shared.editor_gateway() else {
            tracing::warn!("另存为未执行：编辑器网关不可用");
            self.shared
                .say_error("另存为未执行：编辑器尚未就绪，请稍后重试", cx);
            return false;
        };
        let Some(face) = gateway.documents().into_iter().find(|face| face.key == *key) else {
            tracing::warn!(key = key.as_str(), "另存为未执行：目标文档不在打开列表");
            self.shared
                .say_error("另存为未执行：目标文档已关闭，请重新打开后再保存", cx);
            return false;
        };
        let current = face
            .path
            .as_deref()
            .map(std::path::PathBuf::from);
        let default_name = face.preset.default_file_name();
        let title = face.title.clone();
        let shared = self.shared.clone();
        let default_dir = move || {
            shared
                .project_root()
                .map(|root| root.join(scratchpad::MODULE_DIR_NAME))
                .filter(|dir| dir.is_dir())
        };
        let Some(path) =
            crate::services::editor_file_dialogs::pick_save_path(current.as_deref(), default_name, &default_dir)
        else {
            // `rfd` 只回 `None`，分不清"用户点了取消"与"对话框没弹出来"。以前这里静默
            // 返回，两种情况的共同表现都是"按了 Ctrl+S 毫无反应"。给一条回执后至少能
            // 判档：状态栏有"已取消另存为"= 对话框确实弹过；连这条都没有 = 请求更早就丢了。
            tracing::warn!(
                key = key.as_str(),
                "另存为未落盘：文件对话框未返回路径（用户取消，或系统对话框未弹出）"
            );
            self.shared.say("已取消另存为", cx);
            return false;
        };
        match gateway.save_as(key, &path, cx) {
            Ok(()) => true,
            Err(problem) => {
                // 另存为写盘失败：`origin` 跟着"随后要不要关"走（`Save` → `SaveAs`）
                self.report_save_failure(
                    title,
                    key.clone(),
                    problem,
                    origin.after_save_as(),
                    window,
                    cx,
                );
                false
            }
        }
    }

    /// 新建一份未命名文档（Quick Open 的「新建查询 / 新建笔记 / 新建文件」）
    ///
    /// 三档形态走**同一条路**：开文档 → 挂面板（`show_document`）；标题由编辑器侧的未命名
    /// 编号保证不重名（`未命名-1` / `未命名-2`…）。
    ///
    /// **新建查询会带上当前选中的连接**（原型 §1.2 入口语义“SQL 模式并绑定该连接”）：
    /// 导航里选了哪个库，新查询就默认发到那个库——绑不绑在状态栏与工具栏都看得见。
    /// 没选连接时保持未绑定（执行跟随当前活动连接）。
    pub fn new_editor_document(
        &mut self,
        preset: crate::editor_seam::DocPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tracing::info!(preset = ?preset, "【探针】new_editor_document 进入：新建未命名文档");
        let Some(gateway) = self.shared.editor_gateway() else {
            self.shared
                .say_error("编辑器未装配（接缝插座为空）".to_string(), cx);
            return;
        };
        let conn = (preset == crate::editor_seam::DocPreset::Sql)
            .then(|| self.selected_connection_id())
            .flatten();
        match gateway.open_untitled(preset, conn.as_deref(), window, cx) {
            Ok(key) => self.show_document(key, window, cx),
            Err(reason) => self
                .shared
                .say_error(format!("新建文档失败：{reason}"), cx),
        }
    }

    /// 「打开 SQL 控制台」（导航连接行右键）：给这条连接开一份**用完即弃**的空白 SQL。
    ///
    /// 与新建查询的差别只在寿命（接缝的 `open_console` → `DocumentFace::transient`）：
    /// 不可保存（`Ctrl+S` 只能另存为）、关闭即丢弃（不问三态）、不进会话库、
    /// 项目切换不收成草稿。对齐 DBeaver 的「打开 SQL 控制台」语义。
    pub fn open_console_document(
        &mut self,
        conn_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gateway) = self.shared.editor_gateway() else {
            self.shared
                .say_error("编辑器未装配（接缝插座为空）".to_string(), cx);
            return;
        };
        match gateway.open_console(
            crate::editor_seam::DocPreset::Sql,
            Some(conn_id),
            window,
            cx,
        ) {
            Ok(key) => self.show_document(key, window, cx),
            Err(reason) => self
                .shared
                .say_error(format!("打开 SQL 控制台失败：{reason}"), cx),
        }
    }

    /// 导航里当前选中的连接 id（Quick Open 选中 / 导航树点击都会置位）
    pub(super) fn selected_connection_id(&self) -> Option<String> {
        let index = self.shared.selected.get()?;
        self.shared
            .connections
            .borrow()
            .get(index)
            .map(|item| item.id.clone())
    }

    /// 「打开文件」（`Ctrl+O`）：系统文件对话框 → 在编辑器中打开
    ///
    /// 可多选（对齐 DBeaver）：选中的每个文件各开一个页签；**超过 3 个先确认**——
    /// 阈值与判据照搬 DBeaver `NavigatorHandlerObjectOpen`（`MAX_OBJECT_SIZE_NO_CONFIRM = 3`，
    /// 且用 `size() > 3` 才弹），多选里误选整个目录时不至于把布局冲掉。
    ///
    /// 已在编辑器里打开过的路径**只激活、不重读**（去重规则在适配器 `open_file`）。
    /// 这条入口在宿主侧：它要开**新文档**（挂面板），不是某份文档上的动作。
    pub fn open_file_via_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(paths) = crate::services::editor_file_dialogs::pick_open_paths() else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        tracing::info!(
            count = paths.len(),
            "【探针】open_file_via_dialog：系统文件对话框已选定路径（Ctrl+O）"
        );
        if paths.len() > OPEN_MANY_CONFIRM_THRESHOLD {
            open_many_confirm(paths, cx.entity().downgrade(), window, cx);
            return;
        }
        self.open_paths(paths, window, cx);
    }

    /// 按顺序逐个打开（DBeaver 的循环语义）：单个失败**不中断**，末尾统一报一条。
    ///
    /// 最后打开的那份是前台页签——与 DBeaver 逐个 `openEditor` 的观感一致。
    pub fn open_paths(
        &mut self,
        paths: Vec<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut failed: Vec<String> = Vec::new();
        for path in paths {
            if let Err(reason) = self.open_in_editor(path.clone(), window, cx) {
                failed.push(format!("{}：{reason}", path.display()));
            }
        }
        if !failed.is_empty() {
            let summary = format!(
                "{} 个文件未能打开 — {}",
                failed.len(),
                failed.join("；")
            );
            self.shared.say_error(summary, cx);
        }
    }

    /// 项目视图宿主（构造期已装配）。
    pub(super) fn project_host(&self) -> &project::ui::ProjectUiHost {
        self.project_host
            .as_ref()
            .expect("project host initialized")
    }

    /// 刷新项目选择器（项目菜单「切换项目」等外部触发）。
    pub fn refresh_project_picker(&mut self, cx: &mut Context<Self>) {
        // 异步版：名册查询 + 逐项目锁探测不再压在调用方（可能是点击）上。
        project::ui::refresh_picker_async(self.project_host(), cx);
    }
}

/// 写盘失败二次确认里"重试 / 另存为"各回哪条入口。
///
/// 两维：**随后要不要关**（关闭流程 vs `Ctrl+S`）× **覆盖原路径 vs 新落点**。
/// 四档两两不同，所以用四个变体而不是两个布尔——布尔翻错一位的后果是
/// "另存为成功后文档没关"或"保存成功后文档被关掉"。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveFailureOrigin {
    /// 关闭流程 · 写回原路径
    SaveThenClose,
    /// 关闭流程 · 换新落点
    SaveAsThenClose,
    /// `Ctrl+S` · 写回原路径
    Save,
    /// `Ctrl+S` 的另存为 / `Ctrl+Shift+S` · 换新落点
    SaveAs,
}

impl SaveFailureOrigin {
    /// 另存为写盘再失败时，下一次 origin 还是"另存为"那一档（关不关跟着原来走）
    fn after_save_as(self) -> Self {
        match self {
            Self::SaveThenClose | Self::SaveAsThenClose => Self::SaveAsThenClose,
            Self::Save | Self::SaveAs => Self::SaveAs,
        }
    }
}

/// 一次打开多个文件时，超过这个数量先确认。
///
/// 值取自 DBeaver `NavigatorHandlerObjectOpen.MAX_OBJECT_SIZE_NO_CONFIRM = 3`
/// （那边也是 `selection.size() > 3` 才弹，判据一并照搬）。
const OPEN_MANY_CONFIRM_THRESHOLD: usize = 3;

/// 一次打开过多文件的确认（`Ctrl+O` 多选超过 [`OPEN_MANY_CONFIRM_THRESHOLD`] 个）。
fn open_many_confirm(
    paths: Vec<std::path::PathBuf>,
    weak: gpui_kit::WeakEntity<WorkbenchView>,
    window: &mut Window,
    cx: &mut Context<WorkbenchView>,
) {
    use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
    use gpui_kit::component::dialog::DialogFooter;
    use gpui_kit::component::WindowExt as _;

    let count = paths.len();
    window.open_dialog(cx, move |dialog, _window, cx| {
        let muted = cx.theme().colors.muted_foreground;

        let body = div()
            .v_flex()
            .w_full()
            .gap_2()
            .child(format!("将打开 {count} 个标签页。"))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("一次开太多会挤掉当前的编辑器布局；选多了可以取消后重选。"),
            );

        let cancel = Button::new("open-many-cancel")
            .label("取消")
            .on_click(|_, window, cx| window.close_dialog(cx));

        let confirm = Button::new("open-many-confirm")
            .label("打开")
            .with_variant(ButtonVariant::Primary)
            .on_click({
                let paths = paths.clone();
                let weak = weak.clone();
                move |_, window, cx| {
                    if let Some(view) = weak.upgrade() {
                        let paths = paths.clone();
                        view.update(cx, |this, cx| this.open_paths(paths, window, cx));
                    }
                    window.close_dialog(cx);
                }
            });

        dialog
            .title("打开多个文件")
            .child(crate::components::dialog_helpers::standard_dialog_body(body))
            .footer(DialogFooter::new().child(cancel).child(confirm))
    });
}

/// 写盘失败后的二次确认（重试 / 另存为… / 取消保存）——宿主级对话框。
///
/// 三条路都保留（照旧实现）：文件被占用 / 短暂无权限时"重试"最省事；目标路径本身不行时
/// "另存为"能绕开；"取消保存"后文档仍是脏的（真实状态不粉饰，下一次 `Ctrl+S` 或关闭还会问）。
fn open_save_failure(
    title: String,
    key: crate::editor_seam::DocKey,
    weak: gpui_kit::WeakEntity<WorkbenchView>,
    origin: SaveFailureOrigin,
    reason: String,
    window: &mut Window,
    cx: &mut Context<WorkbenchView>,
) {
    use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
    use gpui_kit::component::dialog::DialogFooter;
    use gpui_kit::component::WindowExt as _;

    window.open_dialog(cx, move |dialog, _window, cx| {
        let danger = cx.theme().colors.danger;
        let muted = cx.theme().colors.muted_foreground;

        let body = div()
            .v_flex()
            .w_full()
            .gap_2()
            .child(format!("「{title}」保存失败。"))
            .child(div().text_xs().text_color(danger).child(reason.clone()))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("文档仍处于未保存状态（改动不会丢失）。"),
            );

        let cancel = Button::new("save-fail-cancel")
            .label("取消保存")
            .on_click(|_, window, cx| window.close_dialog(cx));

        let save_as = Button::new("save-fail-save-as")
            .label("另存为…")
            .with_variant(ButtonVariant::Secondary)
            .on_click({
                let key = key.clone();
                let weak = weak.clone();
                move |_, window, cx| {
                    if let Some(view) = weak.upgrade() {
                        let key = key.clone();
                        let _ = view.update(cx, |this, cx| {
                            this.offer_save_as(&key, window, cx, origin.after_save_as())
                        });
                    }
                    window.close_dialog(cx);
                }
            });

        let retry = Button::new("save-fail-retry")
            .label("重试")
            .with_variant(ButtonVariant::Primary)
            .on_click({
                let key = key.clone();
                let weak = weak.clone();
                move |_, window, cx| {
                    if let Some(view) = weak.upgrade() {
                        let key = key.clone();
                        view.update(cx, |this, cx| this.retry_save(&key, origin, window, cx));
                    }
                    window.close_dialog(cx);
                }
            });

        dialog
            .title("保存失败")
            .w(px(ui::DIALOG_SAVE_FAILURE_WIDTH * ui::BASE_FONT_SIZE))
            .child(crate::components::dialog_helpers::standard_dialog_body(body))
            .footer(DialogFooter::new().child(cancel).child(save_as).child(retry))
    });
}

/// 关闭前确认（保存 / 不保存 / 取消）——宿主级对话框。
///
/// 为什么对话框由工作台渲染而不在编辑器里：`Root` 与对话框层挂在工作台 render 上，
/// 编辑器 crate 看不到那一层；工作台只负责"收集选择"，落地（写盘 / 摘面板）走
/// [`WorkbenchView::save_then_close`] / [`WorkbenchView::discard_document`] 两条入口。
fn open_close_confirm(
    title: String,
    key: crate::editor_seam::DocKey,
    weak: gpui_kit::WeakEntity<WorkbenchView>,
    window: &mut Window,
    cx: &mut Context<WorkbenchView>,
) {
    use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
    use gpui_kit::component::dialog::DialogFooter;
    use gpui_kit::component::WindowExt as _;

    let summary = format!("「{title}」有未保存的修改。");

    window.open_dialog(cx, move |dialog, _window, _cx| {
        let cancel = Button::new("close-doc-cancel")
            .label("取消")
            .on_click(|_, window, cx| window.close_dialog(cx));

        let discard = Button::new("close-doc-discard")
            .label("不保存")
            .on_click({
                let key = key.clone();
                let weak = weak.clone();
                move |_, window, cx| {
                    // 先关确认框，再摘面板，避免在对话框按钮栈内同步 remove_panel。
                    window.close_dialog(cx);
                    if let Some(view) = weak.upgrade() {
                        let key = key.clone();
                        view.update(cx, |this, cx| this.discard_document(&key, window, cx));
                    }
                }
            });

        let save = Button::new("close-doc-save")
            .label("保存")
            .with_variant(ButtonVariant::Primary)
            .on_click({
                let key = key.clone();
                let weak = weak.clone();
                move |_, window, cx| {
                    // 同上：先关框；保存失败时由保存路径自行提示，不与本框栈竞争。
                    window.close_dialog(cx);
                    if let Some(view) = weak.upgrade() {
                        let key = key.clone();
                        view.update(cx, |this, cx| this.save_then_close(&key, window, cx));
                    }
                }
            });

        dialog
            .title("关闭文档")
            .w(px(ui::DIALOG_CLOSE_DOC_WIDTH * ui::BASE_FONT_SIZE))
            .child(crate::components::dialog_helpers::standard_dialog_body(
                div()
                    .v_flex()
                    .w_full()
                    .gap_2()
                    .child(summary.clone()),
            ))
            .footer(DialogFooter::new().child(cancel).child(discard).child(save))
    });
}

/// 关闭前执行中确认（继续等待 / 取消并关闭）——宿主级对话框（刀5）。
///
/// 为什么对话框由工作台渲染：与 [`open_close_confirm`] 同因，`Root` 与对话框层挂在工作台 render 上。
/// 「取消并关闭」先调 [`WorkbenchView::cancel_and_close_document`] 发取消请求，再走事务 / 脏态闸门。
fn open_executing_confirm(
    title: String,
    key: crate::editor_seam::DocKey,
    weak: gpui_kit::WeakEntity<WorkbenchView>,
    window: &mut Window,
    cx: &mut Context<WorkbenchView>,
) {
    use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
    use gpui_kit::component::dialog::DialogFooter;
    use gpui_kit::component::WindowExt as _;

    let summary = format!(
        "「{title}」还有 SQL 或单元正在执行。关闭标签页会请求取消该执行并继续关闭；\
         取消是异步请求，若数据库或内核不支持中断，查询可能在后台继续跑完，关闭标签页不保证源库查询立即停止。"
    );

    window.open_dialog(cx, move |dialog, _window, _cx| {
        let wait = Button::new("close-exec-wait")
            .label("继续等待")
            .on_click(|_, window, cx| window.close_dialog(cx));

        let cancel_close = Button::new("close-exec-cancel-close")
            .label("取消并关闭")
            .with_variant(ButtonVariant::Danger)
            .on_click({
                let key = key.clone();
                let weak = weak.clone();
                move |_, window, cx| {
                    // 必须先关本框再走关闭编排：`close_dialog` 只关栈顶最新框，而
                    // `cancel_and_close_document` 可能紧接着打开「脏文档 / 事务」下一框；
                    // 若先开新框再 close，会误关新框、反把本框留在屏幕上（按钮看似无效）。
                    window.close_dialog(cx);
                    if let Some(view) = weak.upgrade() {
                        let key = key.clone();
                        view.update(cx, |this, cx| {
                            this.cancel_and_close_document(&key, window, cx)
                        });
                    }
                }
            });

        dialog
            .title("停止执行并关闭？")
            .w(px(ui::DIALOG_CLOSE_DOC_WIDTH * ui::BASE_FONT_SIZE))
            .child(crate::components::dialog_helpers::standard_dialog_body(
                div().v_flex().w_full().gap_2().child(summary.clone()),
            ))
            .footer(DialogFooter::new().child(wait).child(cancel_close))
    });
}

/// 关前事务裁决（提交 / 回滚 / 取消）——宿主级对话框（K1c）。
///
/// 只在"该文档是连接最后一个使用者 + 连接上有未提交事务"时出现。三种选择的落点：
/// 提交 / 回滚 → [`WorkbenchView::settle_close_transaction`] 了结事务后继续关闭；
/// 取消 → 什么都不做（用户可能只是关错了一个 tab）。
fn open_tx_confirm(
    title: String,
    key: crate::editor_seam::DocKey,
    conn: String,
    weak: gpui_kit::WeakEntity<WorkbenchView>,
    window: &mut Window,
    cx: &mut Context<WorkbenchView>,
) {
    use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
    use gpui_kit::component::dialog::DialogFooter;
    use gpui_kit::component::WindowExt as _;

    let summary = format!("「{title}」所在的连接上还有未提交的事务，关闭后它会被留给下一个使用这条连接的编辑器。");

    window.open_dialog(cx, move |dialog, _window, _cx| {
        let cancel = Button::new("close-tx-cancel")
            .label("取消")
            .on_click(|_, window, cx| window.close_dialog(cx));

        let rollback = Button::new("close-tx-rollback")
            .label("回滚")
            .on_click({
                let key = key.clone();
                let conn = conn.clone();
                let weak = weak.clone();
                move |_, window, cx| {
                    // 先关事务框；settle 后续可能再弹脏文档 / 执行中框，避免 close 误关新框。
                    window.close_dialog(cx);
                    if let Some(view) = weak.upgrade() {
                        let (key, conn) = (key.clone(), conn.clone());
                        view.update(cx, |this, cx| {
                            this.settle_close_transaction(&key, &conn, false, window, cx)
                        });
                    }
                }
            });

        let commit = Button::new("close-tx-commit")
            .label("提交")
            .with_variant(ButtonVariant::Primary)
            .on_click({
                let key = key.clone();
                let conn = conn.clone();
                let weak = weak.clone();
                move |_, window, cx| {
                    // 同上：先关事务框，再走提交 / 关闭编排。
                    window.close_dialog(cx);
                    if let Some(view) = weak.upgrade() {
                        let (key, conn) = (key.clone(), conn.clone());
                        view.update(cx, |this, cx| {
                            this.settle_close_transaction(&key, &conn, true, window, cx)
                        });
                    }
                }
            });

        dialog
            .title("未提交的事务")
            .w(px(ui::DIALOG_CLOSE_DOC_WIDTH * ui::BASE_FONT_SIZE))
            .child(crate::components::dialog_helpers::standard_dialog_body(
                div().v_flex().w_full().gap_2().child(summary.clone()),
            ))
            .footer(DialogFooter::new().child(cancel).child(rollback).child(commit))
    });
}

#[cfg(test)]
mod tests {
    // 显式列举依赖：`use super::*` 会把 gpui 的 `test` 宏带进来，与 `#[test]` 自相残杀
    //（见 `.agents/skills/gpui-kit-dev/SKILL.md`「窗口测试」的坑 1）。
    use super::{StartupLock, WorkbenchView};

    /// 每例独立临时目录（结束时由调用方删除）。
    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rds_startup_session_{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("创建临时目录");
        dir
    }

    /// 没有会话 → 空态（欢迎页），不假装打开。
    #[test]
    fn startup_without_project_is_the_empty_state() {
        assert!(matches!(
            WorkbenchView::acquire_startup_project(None),
            StartupLock::None
        ));
    }

    /// 「目录在、`.RSmeta` 不在」的半坏项目：启动恢复必须判定失败，不能当作已打开
    ///（失败会让会话退回空态、错误进欢迎页选择器，而不是标题栏显示项目名却写不进去）。
    #[test]
    fn startup_restore_rejects_half_broken_project() {
        let dir = temp_dir("half_broken");
        let project = project::ui::OpenProject::from_root(dir.clone());
        let message = match WorkbenchView::acquire_startup_project(Some(&project)) {
            StartupLock::Failed(message) => message,
            _ => panic!("半坏项目不应被当作已打开"),
        };
        assert!(
            message.contains(".RSmeta"),
            "失败文案要说清缺什么（.RSmeta）：{message}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 「另存为」再失败时的 origin 归类：关不关跟着原来那条路走，但一定变成"另存为"档。
    ///
    /// 为什么值一条测试：`after_save_as` 把四档压成两档，翻错一位的后果是
    /// "另存为成功后文档没关"（用户以为关了）或"保存成功后文档被关掉"（用户还没看完）。
    #[test]
    fn save_as_failure_keeps_the_close_intent() {
        use super::SaveFailureOrigin::{self, Save, SaveAs, SaveAsThenClose, SaveThenClose};
        assert_eq!(SaveThenClose.after_save_as(), SaveAsThenClose);
        assert_eq!(SaveAsThenClose.after_save_as(), SaveAsThenClose);
        assert_eq!(Save.after_save_as(), SaveAs);
        assert_eq!(SaveAs.after_save_as(), SaveAs);
        assert_ne!(SaveFailureOrigin::Save, SaveFailureOrigin::SaveAs);
    }
}
