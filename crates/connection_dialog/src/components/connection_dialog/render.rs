use super::*;
use crate::services::data_source_service::ReferenceField;
use gpui_kit::component::IndexPath;
use shared::i18n::tr;

/// 「保存并退出」批量提交的**后台结果**（用户决策 2026-10-02：批量落库暂存栏全部条目）。
///
/// 跨线程只带纯数据；前台据 `fail` 分支：失败 → 已成功条目移出草稿箱、其余保留；
/// 全部成功 → 清空草稿箱并关闭对话框。
struct BatchOutcome {
    /// 已成功落库的**草稿箱条目下标**（编辑中的连接不在草稿箱，失败时无需移除）。
    ok_indices: Vec<usize>,
    /// 第一条失败的（草稿箱下标, 原因）；`None` = 全部成功。
    fail: Option<(Option<usize>, String)>,
    /// 提交条目总数（编辑条目 + 草稿箱非空条目；成功提示用）。
    total: usize,
    /// 分组未同步条数（#28：成功提示降级 warning 级）。
    group_degrade: usize,
    /// 刷新后的连接列表（全部成功时写回共享列表）。
    items: Vec<workbench_shell::model::ConnectionItem>,
}

/// 面板本体一次渲染的产物：dialog 外壳与「窗口化预览」共用同一份 body / footer。
struct PanelView {
    body: AnyElement,
    footer: AnyElement,
    /// 设计宽度（rem 倍数）：dialog 模式据此设 `.w(...)`，窗口模式忽略（窗口自己拉伸）。
    width_rem: f32,
    title: String,
}

impl<H: 'static> ConnectionDialogState<H> {
    /// 订阅项目下拉确认事件（返回的句柄必须由 `EditorPanel` 持有，释放即取消）。
    ///
    /// 选中「＋ 新增项目」→ 置位 `Shared::project_new_request`（宿主 render 消费并开新建入口）；
    /// 选中普通项目 → 项目根写回路径输入。
    ///
    /// 建立时机：由面板的请求入口（`EditorPanel::request_*`）调用——**不能**放进 `open()`：
    /// `open()` 处于面板的 `update` 上下文中，在那里再 `update` 面板会触发重入 panic。
    pub fn subscribe_project_confirm(
        self: &Rc<Self>,
        shared: &Rc<dyn ConnectionDialogHost>,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> Subscription {
        let state = Rc::clone(self);
        let shared_sel = shared.clone();
        cx.subscribe_in(
            &self.project_sel,
            window,
            move |_editor, _sel, event: &SelectEvent<SearchableVec<ProjectItem>>, window, cx| {
                let SelectEvent::Confirm(value) = event;
                state.handle_project_confirm(value.as_ref(), &shared_sel, window, cx);
                shared_sel.dialog_redraw(cx);
            },
        )
    }

    /// 分组下拉确认订阅（单选收敛勾选态；与 `subscribe_project_confirm` 同一套持有约定）。
    pub fn subscribe_group_confirm(
        self: &Rc<Self>,
        shared: &Rc<dyn ConnectionDialogHost>,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> Subscription {
        let state = Rc::clone(self);
        let shared_sel = shared.clone();
        cx.subscribe_in(
            &self.group_sel,
            window,
            move |_editor, _sel, event: &SelectEvent<SearchableVec<SharedString>>, _window, cx| {
                let SelectEvent::Confirm(value) = event;
                state.handle_group_confirm(value.as_ref());
                shared_sel.dialog_redraw(cx);
            },
        )
    }

    /// 认证档案引用确认（「选择认证档案」模态里点一行时由模态回调直接调用）。
    ///
    /// 引用字段位不持有选择实体：「选中项」就是 `auth_ref` 里的名称，落库 / 只读判定都读它。
    /// 所以这里把**档案名**写回 `auth_ref`，点哨兵行（值 = 空串）则清空引用。
    pub fn apply_auth_ref_pick(
        self: &Rc<Self>,
        id: &str,
        shared: &Rc<dyn ConnectionDialogHost>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let name = if id.is_empty() {
            None
        } else {
            self.auth_list
                .borrow()
                .iter()
                .find(|a| a.id == id)
                .and_then(|a| a.name.clone())
        };
        set_select_value(&self.auth_ref, name.as_deref().unwrap_or(""), window, cx);
        // 换引用 → 重算「被引用 N 处」（卡片说明行用；空 id 直接清缓存）。
        self.refresh_ref_count(ReferenceField::AuthConfig, id, cx);
        shared.dialog_redraw(cx);
    }

    /// 网络档案引用确认：**追加一行**（有序 `network_refs` 是唯一权威）。
    ///
    /// 「+ 引用已有节点」与行内「更换」都走这里；已引用的节点不重复追加，只重新启用。
    /// 空 id（弹窗里选了「不引用」）在行模型下没有意义——忽略，不清空已有行。
    pub fn apply_network_ref_pick(
        self: &Rc<Self>,
        id: &str,
        shared: &Rc<dyn ConnectionDialogHost>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let _ = window;
        self.add_network_ref(id, shared, cx);
    }

    /// 展开 / 收起一个多跳链行（纯 UI 态，不触发保存脏标记）。
    pub fn toggle_net_row(
        self: &Rc<Self>,
        id: &str,
        shared: &Rc<dyn ConnectionDialogHost>,
        cx: &mut App,
    ) {
        {
            let mut list = self.net_expanded.borrow_mut();
            match list.iter().position(|s| s == id) {
                Some(pos) => {
                    list.remove(pos);
                }
                None => list.push(id.to_string()),
            }
        }
        shared.dialog_redraw(cx);
    }

    /// 追加一条引用行（已在列表里 → 只置启用，不改变顺序）。
    pub fn add_network_ref(
        self: &Rc<Self>,
        id: &str,
        shared: &Rc<dyn ConnectionDialogHost>,
        cx: &mut App,
    ) {
        if id.trim().is_empty() {
            shared.dialog_redraw(cx);
            return;
        }
        let name = self
            .network_list
            .borrow()
            .iter()
            .find(|n| n.id == id)
            .and_then(|n| n.name.clone())
            .unwrap_or_default();
        {
            let mut refs = self.network_refs.borrow_mut();
            match refs.iter_mut().find(|r| r.id == id) {
                Some(r) => {
                    r.enabled = true;
                    if !name.is_empty() {
                        r.name = name;
                    }
                }
                None => refs.push(DraftNetRef {
                    id: id.to_string(),
                    name,
                    enabled: true,
                }),
            }
        }
        self.refresh_ref_count(ReferenceField::NetworkConfig, id, cx);
        self.invalidate_net_tests();
        self.refresh_network_rows(cx);
        shared.dialog_redraw(cx);
    }

    /// 上移 / 下移一行（`delta = -1 / +1`，与相邻行交换；越界不动）。
    pub fn move_network_ref(
        self: &Rc<Self>,
        id: &str,
        delta: isize,
        shared: &Rc<dyn ConnectionDialogHost>,
        cx: &mut App,
    ) {
        {
            let mut refs = self.network_refs.borrow_mut();
            if let Some(ix) = refs.iter().position(|r| r.id == id) {
                let to = ix as isize + delta;
                if to >= 0 && (to as usize) < refs.len() {
                    refs.swap(ix, to as usize);
                }
            }
        }
        self.refresh_network_rows(cx);
        self.invalidate_net_tests();
        shared.dialog_redraw(cx);
    }

    /// 连接级启用开关（档案不动，只是这条连接不走它）。
    pub fn set_network_ref_enabled(
        self: &Rc<Self>,
        id: &str,
        enabled: bool,
        shared: &Rc<dyn ConnectionDialogHost>,
        cx: &mut App,
    ) {
        {
            let mut refs = self.network_refs.borrow_mut();
            if let Some(r) = refs.iter_mut().find(|r| r.id == id) {
                r.enabled = enabled;
            }
        }
        self.refresh_network_rows(cx);
        self.invalidate_net_tests();
        shared.dialog_redraw(cx);
    }

    /// 移除引用（不删档案）。
    pub fn remove_network_ref(
        self: &Rc<Self>,
        id: &str,
        shared: &Rc<dyn ConnectionDialogHost>,
        cx: &mut App,
    ) {
        self.network_refs.borrow_mut().retain(|r| r.id != id);
        self.invalidate_net_tests();
        self.refresh_network_rows(cx);
        shared.dialog_redraw(cx);
    }

    /// 追加一跳（自建链）：`resource_id` 来自资源候选，追加到链尾。
    pub fn add_chain_hop(
        self: &Rc<Self>,
        chain_id: &str,
        resource_id: &str,
        shared: &Rc<dyn ConnectionDialogHost>,
        cx: &mut App,
    ) {
        if resource_id.trim().is_empty() {
            return;
        }
        let mut next = self.chain_hop_ids_of(chain_id);
        next.push(resource_id.to_string());
        self.apply_chain_hops(chain_id, next, shared, cx);
    }

    /// 删除某一跳（自建链）。
    pub fn remove_chain_hop(
        self: &Rc<Self>,
        chain_id: &str,
        index: usize,
        shared: &Rc<dyn ConnectionDialogHost>,
        cx: &mut App,
    ) {
        let mut next = self.chain_hop_ids_of(chain_id);
        if index < next.len() {
            next.remove(index);
            self.apply_chain_hops(chain_id, next, shared, cx);
        }
    }

    /// 改一跳的位置（自建链；越界不动）。
    pub fn move_chain_hop(
        self: &Rc<Self>,
        chain_id: &str,
        index: usize,
        delta: isize,
        shared: &Rc<dyn ConnectionDialogHost>,
        cx: &mut App,
    ) {
        let mut next = self.chain_hop_ids_of(chain_id);
        let to = index as isize + delta;
        if index < next.len() && to >= 0 && (to as usize) < next.len() {
            next.swap(index, to as usize);
            self.apply_chain_hops(chain_id, next, shared, cx);
        }
    }

    /// 当前链的有序跳 id（读缓存；缓存缺该链 → 空）。
    fn chain_hop_ids_of(self: &Rc<Self>, chain_id: &str) -> Vec<String> {
        self.network_rows
            .borrow()
            .iter()
            .find(|r| r.id == chain_id)
            .map(|r| r.hop_ids.clone())
            .unwrap_or_default()
    }

    /// 把链跳写回全局库（本地 SQLite，同步写；失败留错误给行内展示）。
    fn apply_chain_hops(
        self: &Rc<Self>,
        chain_id: &str,
        next: Vec<String>,
        shared: &Rc<dyn ConnectionDialogHost>,
        cx: &mut App,
    ) {
        let result = (|| -> Result<(), String> {
            let rt = crate::services::rt::runtime().ok_or("后端运行时未就绪")?;
            let service = DataSourceService::global().map_err(|e| e.to_string())?;
            rt.block_on(service.set_chain_hops(chain_id, &next))
                .map_err(|e| e.to_string())
        })();
        match result {
            Ok(()) => {
                *self.net_chain_edit_error.borrow_mut() = None;
                self.invalidate_net_tests();
                self.refresh_network_rows(cx);
            }
            Err(e) => {
                *self.net_chain_edit_error.borrow_mut() = Some((chain_id.to_string(), e));
            }
        }
        shared.dialog_redraw(cx);
    }

    /// 环境下拉确认订阅（切环境 → 异步刷新启用策略；`EditorPanel` 持有句柄）。
    ///
    /// 订阅建立放在面板入口而非 `open`（`open` 在面板 `update` 上下文内被调用，再 `update`
    /// 面板会触发重入 panic——与 `subscribe_project_confirm` 同约定）。刷新走
    /// `refresh_env_policies_async`：查库在工作线程，完成回主线程写清单 + 通知宿主重绘。
    pub fn subscribe_env_confirm(
        self: &Rc<Self>,
        entity: &Entity<H>,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> Subscription {
        let state = Rc::clone(self);
        let entity = entity.clone();
        cx.subscribe_in(
            &self.env,
            window,
            move |_editor, _sel, event: &SelectEvent<SearchableVec<SharedString>>, window, cx| {
                let SelectEvent::Confirm(value) = event;
                let Some(value) = value else {
                    return;
                };
                let env_name = value.to_string();
                // 切环境 → 异步刷新策略覆盖（`env_policies_loaded_for` 先置位，渲染期不再重复触发）。
                state.refresh_env_policies_async(&env_name, &entity, window, cx);
                entity.update(cx, |_, cx| cx.notify());
            },
        )
    }

    /// 打开数据源连接对话框（状态由 EditorPanel 持有；open_dialog builder 每次渲染重建 UI）。
    ///
    /// 注：项目下拉的确认订阅**不**在此建立（本方法在面板的 `update` 上下文中被调用，
    /// 再 `update` 面板会触发重入 panic）——由 [`Self::subscribe_project_confirm`] 在
    /// 面板的请求入口（`EditorPanel::request_*`）建立。
    pub fn open(
        self: &Rc<Self>,
        entity: Entity<H>,
        shared: Rc<dyn ConnectionDialogHost>,
        editing_id: Option<String>,
        window: &mut Window,
        cx: &mut App,
    ) {
        // 重入保护：先关闭已有的本对话框层，避免连续 open 叠加（幂等打开）。
        window.close_dialog(cx);
        *self.editing_id.borrow_mut() = editing_id.clone();
        // 刀 9b：基线属于「这一次打开」——重开必须重取（换了连接、或上次保存后值已变）。
        *self.save_baseline.borrow_mut() = None;
        // 刀 9b：重连询问也属于「这一次打开」（上次的作答不能延续到另一条连接）。
        *self.reconnect_prompt.borrow_mut() = None;
        *self.reconnect_decision.borrow_mut() = None;
        // 缺口标红是**本轮尝试**的反馈：重新打开对话框时清掉（否则上次点过保存、
        // 关掉再开时，一张空表单直接就是红的）。`busy` 有意**不**重置：在途的测试 / 保存
        // 不能被“重开一次”解禁，否则会并发建连 / 并发写库。
        self.blocked_hint.set(false);
        // 当前项目会话接入（C2）：编辑回读与项目栏预填只在「打开这一次」做——
        // `panel_ui` 是逐帧调用的，读库不能跟着每帧重跑。
        let session_root = shared
            .current_project()
            .map(|p| p.root.to_string_lossy().to_string());
        if let Some(id) = &editing_id {
            self.load_for_edit(id, session_root.as_deref(), window, cx);
        }
        // 项目根自动预填，项目作用域无需手输；已填值（如编辑回读）不覆盖。
        if let Some(root) = session_root
            && self.project_path.read(cx).value().trim().is_empty()
        {
            self.project_path
                .update(cx, |s, cx| s.set_value(root, window, cx));
        }
        let state = Rc::clone(self);
        let shared_for_build = shared.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            let panel = state.panel_ui(entity.clone(), shared_for_build.clone(), false, window, cx);
            let state_close = Rc::clone(&state);
            let shared_close = shared_for_build.clone();
            dialog
                .title(panel.title.clone())
                .w(cx.theme().font_size * panel.width_rem)
                .overlay(true)
                .overlay_closable(true)
                .keyboard(true)
                // Esc / 点遮罩等关闭路径：同样需宿主重绘才会移除层；关闭前写回草稿。
                .on_close(move |_, _, app| {
                    state_close.staging_flush(app);
                    shared_close.dialog_redraw(app)
                })
                .child(panel.body)
                .footer(panel.footer)
        });
    }

    /// 窗口化入口：把面板本体直接当窗口根视图渲染（预览窗口用；工作台仍走 [`Self::open`] 的 dialog）。
    ///
    /// 与 dialog 模式共用同一份 [`Self::panel_ui`]，所以布局 / 交互 / 测试 id 完全一致；
    /// 差别只有：外面不再有 Dialog 外壳，面板自己铺满窗口。
    pub fn render_panel(
        self: &Rc<Self>,
        entity: Entity<H>,
        shared: Rc<dyn ConnectionDialogHost>,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        let panel = self.panel_ui(entity, shared, true, window, cx);
        div()
            .w_full()
            .flex_1()
            .min_h_0()
            .v_flex()
            .child(panel.body)
            .child(div().p_3().child(panel.footer))
    }

    /// 面板本体（与 dialog 外壳无关的那部分）：左侧类型树 / 暂存列表，右侧表单 / Tab / 结果行，
    /// 加底部动作条。逐帧调用（dialog builder 与窗口化预览共用）。
    ///
    /// `fill`：`true` = 窗口根视图（两列行吃 `flex_1` 铺满）；`false` = dialog（行高钉死，
    /// 保证切 Tab / 增删草稿不改变面板高度）。
    fn panel_ui(
        self: &Rc<Self>,
        entity: Entity<H>,
        shared: Rc<dyn ConnectionDialogHost>,
        fill: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> PanelView {
        // 暂存列表回调需要克隆状态句柄（Rc）。
        let state = Rc::clone(self);
        // 项目下拉确认订阅（选中「＋ 新增项目」→ 请求宿主打开项目新建入口；选中项目 → 路径写回）。
        // 订阅由 `EditorPanel` 持有（句柄释放即取消），建立入口见 `subscribe_project_confirm`。
        let name = self.name.clone();
        let url = self.url.clone();
        let user = self.user.clone();
        let pass = self.pass.clone();
        let driver = self.driver.clone();
        let driver_filter = self.driver_filter.clone();
        let types_list = self.types.clone();
        let drivers_list = self.drivers.clone();
        let selected_type = self.selected_type.clone();
        let drafts_list = self.drafts.clone();
        let draft_cursor = self.draft_cursor.clone();
        let remark = self.remark.clone();
        let active_tab = self.active_tab.clone();
        let env = self.env.clone();
        let env_list = self.env_list.clone();
        let auth_method = self.auth_method.clone();
        let auth_method_loaded_for = self.auth_method_loaded_for.clone();
        let auth_ref = self.auth_ref.clone();
        let network_ref = self.network_ref.clone();
        let auth_list = self.auth_list.clone();
        let network_list = self.network_list.clone();
        let save_credentials = self.save_credentials.clone();
        let show_system_objects = self.show_system_objects.clone();
        // 第四行驱动附加项（PG 显示全部库 / Oracle 服务名·SID）：与 show_system_objects 同款句柄。
        let show_all_databases = self.show_all_databases.clone();
        let oracle_naming = self.oracle_naming.clone();
        // 连接安全卡片总开关（collect 组装 ssl 覆盖前要读它）。
        let ssl_enabled = self.ssl_enabled.clone();
        let cache_path = self.cache_path.clone();
        // 会话初始化页的两个输入（collect 组装 `advanced_options.session` 与保活前要读）。
        let session_schema = self.session_schema.clone();
        let session_keepalive = self.session_keepalive.clone();
        // 会话初始化页的查询前 SQL（多行；collect / draft 写回要读）。
        let session_pre_query = self.session_pre_query.clone();
        // 会话初始化页的 Bootstrap SQL 与它的「忽略 SQL 错误」开关（刀 14）。
        let session_bootstrap = self.session_bootstrap.clone();
        let session_bootstrap_ignore_errors = self.session_bootstrap_ignore_errors.clone();
        // 错误和超时页：建连超时覆盖（collect / draft 写回要读）。
        let error_connect_ms = self.error_connect_ms.clone();
        let props = self.props.clone();
        let props_synced = self.props_synced.clone();
        let prop_key = self.prop_key.clone();
        let prop_val = self.prop_val.clone();
        let result = self.result.clone();
        let result_expanded = self.result_expanded.clone();
        let editing_id = self.editing_id.clone();
        let scope = self.scope.clone();
        let project_path = self.project_path.clone();
        let project_sel = self.project_sel.clone();
        let project_options = self.project_options.clone();
        let tags_input = self.tags_input.clone();
        let group_checks = self.group_checks.clone();
        let group_sel = self.group_sel.clone();
        let ssl_mode = self.ssl_mode.clone();
        let ssl_ca = self.ssl_ca.clone();
        let ssl_cert = self.ssl_cert.clone();
        let ssl_key = self.ssl_key.clone();
        // 在途操作 / 缺口提示：按钮 loading / 置灰与 Header 标签标红的判据（见 `BusyOp`）。
        let busy = self.busy.clone();
        let blocked_hint = self.blocked_hint.clone();
        // 侧栏类型列表（`List` 组件）：UI 侧的句柄需在每次 render 重建前拷一次。
        let type_tree = self.type_tree.clone();
        let draft_list = self.draft_list.clone();
        // 懒建：委托要拿对话框自身的 `Rc`（`new()` 里还拿不到自己）与面板 / 宿主句柄。
        // 只建一次——重建会丢掉列表的选中行状态。
        if self.type_tree.borrow().is_none() {
            let list = cx.new(|cx| {
                ListState::new(
                    TypeTreeDelegate::new(Rc::clone(self), entity.clone(), shared.clone()),
                    window,
                    cx,
                )
            });
            *self.type_tree.borrow_mut() = Some(list);
        }
        if self.draft_list.borrow().is_none() {
            let list = cx.new(|cx| {
                ListState::new(
                    DraftListDelegate::new(Rc::clone(self), entity.clone(), shared.clone()),
                    window,
                    cx,
                )
            });
            *self.draft_list.borrow_mut() = Some(list);
        }
        let sec_overrides = self.policy_override_keys.clone();
        let env_policies = self.env_policies.clone();
        let env_policies_loaded_for = self.env_policies_loaded_for.clone();
        // 连接设置字段（主机 / 端口 / 数据库）：地址的唯一来源；Header URI 由它们派生。
        let host_input = self.host_input.clone();
        let port_input = self.port_input.clone();
        let db_input = self.db_input.clone();
        let fields_synced_for = self.fields_synced_for.clone();

        // 项目会话变更检测（每帧执行，开销仅一次借用比较）：对话框打开期间「＋ 新增项目」
        // 或外部切换项目后，项目下拉选项与选中项必须跟上新会话。
        let session_now = shared
            .current_project()
            .map(|p| (p.name.clone(), p.root.to_string_lossy().to_string()));
        if *self.session_project.borrow() != session_now {
            *self.session_project.borrow_mut() = session_now.clone();
            self.refresh_project_options(window, cx);
            match &session_now {
                // 新会话项目直接成为项目栏选中项（「新增项目」的语义就是切换到它）；
                // 路径由下方 render 同步块写回（单一数据源仍是路径输入）。
                Some((name, _)) => self.set_project_value(name, window, cx),
                None => self.set_project_value("", window, cx),
            }
        }

        // 环境变更检测（每帧比较）：策略清单来自 `environment_policies`，切环境必须重查，
        // 否则勾选项与所选环境的真实策略不一致（旧版是硬编码 6 项，无此问题也无此信息）。
        let env_now = self
            .env
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default()
            .to_string();
        if env_policies_loaded_for.borrow().as_deref() != Some(env_now.as_str()) {
            self.refresh_env_policies(&env_now);
        }

        // 驱动变更检测（每帧比较）：认证方法选项来自 `drivers.supported_auth_types`，
        // 换驱动必须重建（否则会显示上一个驱动的方法，落库值与驱动不符）。
        let driver_now_for_auth = self
            .driver
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default()
            .to_string();
        if auth_method_loaded_for.borrow().as_deref() != Some(driver_now_for_auth.as_str()) {
            self.refresh_auth_method_items(&driver_now_for_auth, window, cx);
        }

        // 元数据与暂存恢复：dialog builder 每次渲染都会执行，用一次性标记避开
        // 反复建 tokio runtime + 查库（hover / 切 Tab 引发的重渲染不应再查库）。
        // 每次「打开对话框」入口（`EditorPanel::request_*`）会重置标记以重新拉取。
        if !self.meta_refreshed.replace(true) {
            // 项目栏默认值 = 当前会话项目（用户 2026-11-30 口径）：新增连接只可能从已打开的
            // 项目里发起，所以项目下拉默认就有值、显示当前项目名，点开仍是下拉可改选；
            // 不再出现「选择项目…」空占位。编辑回读已预填的路径优先，不被覆盖。
            if self.project_path.read(cx).value().trim().is_empty()
                && let Some(p) = shared.current_project()
            {
                let root = p.root.to_string_lossy().to_string();
                self.project_path
                    .update(cx, |s, cx| s.set_value(root, window, cx));
            }
            // 项目根已预填时同步项目栏显示（编辑回读路径优先于会话默认值）。
            let prefilled = self.project_path.read(cx).value().to_string();
            self.sync_project_selection(&prefilled, window, cx);
            // 作用域 = 全局：项目不参与落库 → 清空下拉选中值，控件显示「全局」占位。
            let scope_now = scope_label_or_default(
                &self
                    .scope
                    .read(cx)
                    .selected_value()
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            );
            if !scope_from_label(&scope_now).includes_project() {
                self.project_sel
                    .update(cx, |s, cx| s.set_selected_index(None, window, cx));
            }
            // 拉取一次元数据（认证/网络/环境引用选项 + 类型 / 驱动目录）。
            self.refresh_meta(window, cx);
            // 目录就绪后重放编辑回读的驱动定位：`load_for_edit` 早于本帧执行，
            // 那时按驱动反查不到类型（见 `pending_driver_value` 字段文档）。
            self.replay_pending_driver_locator(window, cx);
            // 暂存只存进程内存（2026-12-01 决策 A：不落盘、退出即清），这里没有恢复动作。
            // 暂存列表：清理历史遗留的已保存条目（暂存区只保留未保存草稿；用户决策）。
            self.staging_prune_saved();
        }

        // 输入占位（InputState 构造后设置；Input 组件本身无 placeholder 方法）。
        // 地址占位**不在这里固定**：它随当前驱动推导（见 builder 内的 `address_placeholder`），
        // 否则选了 SQLite 还会提示 mysql:// 示例（真机反馈）。
        name.update(cx, |s, cx| {
            s.set_placeholder(tr("名称（如 生产 PG）"), window, cx)
        });
        remark.update(cx, |s, cx| {
            s.set_placeholder(tr("备注（可选）"), window, cx)
        });
        driver_filter.update(cx, |s, cx| {
            s.set_placeholder(tr("搜索类型 / 驱动（回车选中）"), window, cx)
        });
        tags_input.update(cx, |s, cx| {
            s.set_placeholder(tr("prod, core（逗号分隔）"), window, cx)
        });
        prop_key.update(cx, |s, cx| s.set_placeholder("key", window, cx));
        prop_val.update(cx, |s, cx| s.set_placeholder("value", window, cx));
        // `project_path` 不在这里写占位：它**不渲染输入框**（项目根由项目下拉写入，见
        // `ConnectionDialogState::project_path` 的字段文档），写占位只会白 notify 一次。
        ssl_ca.update(cx, |s, cx| {
            s.set_placeholder(tr("CA 证书路径（可选）"), window, cx)
        });
        ssl_cert.update(cx, |s, cx| {
            s.set_placeholder(tr("客户端证书路径（可选）"), window, cx)
        });
        ssl_key.update(cx, |s, cx| {
            s.set_placeholder(tr("私钥路径（可选）"), window, cx)
        });
        host_input.update(cx, |s, cx| s.set_placeholder("127.0.0.1", window, cx));
        port_input.update(cx, |s, cx| s.set_placeholder("3306", window, cx));
        db_input.update(cx, |s, cx| {
            s.set_placeholder(tr("可选，留空表示全部"), window, cx)
        });

        // 测试连接（block_on，与 workbench 现有服务调用模式一致）。
        // `project_root` 由调用处从项目栏读取：P_ 前缀的认证 / 网络档案需要它才能解析。
        let run_test =
            move |input: DataSourceSaveInput, project_root: Option<String>| -> (bool, String) {
                let service = match DataSourceService::global() {
                    Ok(s) => s,
                    Err(e) => return (false, format!("服务未就绪: {e}")),
                };
                let rt = match tokio::runtime::Runtime::new() {
                    Ok(rt) => rt,
                    Err(e) => return (false, format!("运行时错误: {e}")),
                };
                let t = rt.block_on(service.test(&input, project_root.as_deref()));
                // 反馈拼上探测到的服务器版本与往返延迟（原型："成功（版本＋延迟）"）。
                let latency = t
                    .latency_ms
                    .map(|ms| format!("{ms} ms"))
                    .unwrap_or_else(|| "延迟 —".to_string());
                let detail = match t.version.as_deref() {
                    Some(v) => format!("{} · 版本 {v} · {latency}", t.message),
                    None => format!("{} · {latency}", t.message),
                };
                (t.success, detail)
            };

        {
            // 作用域：「空」不是「仅全局」，而是「没显式选过」→ 默认「仅项目」。
            // 该回退必须与 `collect` / 草稿快照共用 `scope_label_or_default`，
            // 否则会出现「分段高亮项目 + 项目栏禁用 + 落库仅全局」的三方矛盾。
            let scope_raw = scope
                .read(cx)
                .selected_value()
                .cloned()
                .unwrap_or_default()
                .to_string();
            let scope_sel = scope_label_or_default(&scope_raw);
            let includes_project = scope_from_label(&scope_sel).includes_project();
            // 项目下拉 → 路径输入同步（render 为权威同步点，兜底）：选中普通项目时写回路径，
            // 保存与作用域预检统一读路径输入（单一数据源）；「＋ 新增项目」由确认订阅处理。
            if includes_project && let Some(label) = project_sel.read(cx).selected_value().cloned()
            {
                let path = project_options
                    .borrow()
                    .iter()
                    .find(|(l, _)| l.as_str() == label.as_ref())
                    .map(|(_, p)| p.clone())
                    .unwrap_or_default();
                if !path.is_empty() && project_path.read(cx).value().trim() != path {
                    project_path.update(cx, |s, cx| s.set_value(path.clone(), window, cx));
                }
            }
            // ---- 当前驱动 / 类型同步（render 为权威同步点）----
            // 放在 `cx.theme()` 之前：地址占位需要 `url.update(cx, …)`（可变借用），
            // 而 `theme` 持有 `cx` 的不可变借用（两者不能并存）。
            let driver_now = driver
                .read(cx)
                .selected_value()
                .cloned()
                .unwrap_or_default()
                .to_string();
            let drivers_snapshot: Vec<Driver> = drivers_list.borrow().clone();
            let types_snapshot: Vec<DataSourceType> = types_list.borrow().clone();
            // 驱动选择值 → 驱动：优先当前类型下匹配（下拉选项按类型过滤），再回退全量
            // （兼容回读 / 旧草稿的完整名）。
            let resolve_in = |pool: &[Driver]| find_driver_by_value(pool, &driver_now).cloned();
            let current_driver = {
                let tid = selected_type.borrow().clone();
                if tid.is_empty() {
                    resolve_in(&drivers_snapshot)
                } else {
                    resolve_in(&enabled_drivers_of_type(&drivers_snapshot, &tid))
                        .or_else(|| resolve_in(&drivers_snapshot))
                }
            };
            if let Some(d) = &current_driver {
                let mut st = selected_type.borrow_mut();
                // 仅在未选类型时用驱动反推补全；不覆盖用户显式选择的类型
                // （否则“点了类型但驱动仍是旧值”时侧栏高亮会弹回旧类型）。
                if st.is_empty() {
                    *st = d.type_id.clone();
                }
            }
            let selected_type_id = selected_type.borrow().clone();

            // ---- 侧栏类型列表同步（render 为权威同步点；决策 #107）----
            // 目录 / 过滤词 / 选中项变了才写回委托，并让列表选中行跟上 `selected_type`。
            // **必须在 `cx.theme()` 之前**：`list.update(cx, …)` 是可变借用（与地址占位同一约定）。
            let type_list = type_tree.borrow().clone();
            if let Some(list) = type_list.as_ref() {
                let types_now = types_list.borrow().clone();
                let drivers_now = drivers_list.borrow().clone();
                let filter_now = driver_filter.read(cx).value().trim().to_string();
                let selected_now = selected_type_id.clone();
                // 分类折叠位（纯 UI 偏好）：树行要不要展开由它决定，所以进指纹。
                let collapsed_now: Vec<&'static str> = TYPE_CATEGORIES
                    .iter()
                    .map(|(cat, _)| *cat)
                    .filter(|cat| self.section_collapsed(&category_section_key(cat)))
                    .collect();
                list.update(cx, |st, cx| {
                    if st.delegate_mut().sync(
                        &types_now,
                        &drivers_now,
                        &filter_now,
                        &selected_now,
                        &collapsed_now,
                    ) {
                        let ix = st.delegate().selected_path();
                        st.set_selected_index(ix, window, cx);
                        cx.notify();
                    }
                });
            }
            // 草稿列表同款：行数 / 光标 / 行文案变了才写回，并同步列表选中行。
            let draft_list_now = draft_list.borrow().clone();
            if let Some(list) = draft_list_now.as_ref() {
                let drafts_now = drafts_list.borrow().clone();
                let cursor_now = draft_cursor.get();
                // 指纹还要带上光标位条目的实时表单值（名称 / 类型）：否则填写名称时列表
                // 不重建、条目名停在旧快照（真机反馈「暂存列表失效，名称没保存」）。
                let live_fp: (String, String) = drafts_now
                    .get(cursor_now)
                    .filter(|d| d.saved_id.is_none())
                    .map(|_| {
                        (
                            name.read(cx).value().trim().to_string(),
                            selected_type_id.clone(),
                        )
                    })
                    .unwrap_or_default();
                list.update(cx, |st, cx| {
                    if st
                        .delegate_mut()
                        .sync(&drafts_now, cursor_now, &live_fp.0, &live_fp.1)
                    {
                        let ix = st.delegate().selected_path();
                        st.set_selected_index(ix, window, cx);
                        cx.notify();
                    }
                });
            }

            // ---- 驱动属性页默认值同步（render 为权威同步点，§15：UI 不造数据）----
            // 默认值 = 该驱动声明的 `drivers.driver_properties`；换驱动就重填，见 `props_synced` 字段文档。
            {
                let want_id = current_driver.as_ref().map(|d| d.id.clone());
                let (synced_id, written) = props_synced.borrow().clone();
                if synced_id != want_id {
                    let now = props.borrow().clone();
                    let mut marker = (want_id, written.clone());
                    if now == written {
                        // 未被用户改过（仍是上次写入的默认值）→ 可重填
                        if let Some(d) = &current_driver {
                            let defaults = driver_property_defaults(d.driver_properties.as_deref());
                            if defaults != now {
                                *props.borrow_mut() = defaults.clone();
                            }
                            marker = (Some(d.id.clone()), defaults);
                        }
                    }
                    *props_synced.borrow_mut() = marker;
                }
            }
            // 类型徽标（缩小的数据库类型 UI）：Header 与暂存条目共用。
            let type_badge_now = type_badge(&types_snapshot, &selected_type_id);
            // 文件型判定优先用驱动元数据（drivers.is_file），无驱动记录时回退类型名。
            let is_file_db = current_driver
                .as_ref()
                .map(|d| d.is_file)
                .unwrap_or_else(|| matches!(selected_type_id.as_str(), "sqlite" | "duckdb"));
            // 未选类型 / 驱动：表单整体置灰不可输入（控件正常显示，只改可用性）。
            let form_disabled = current_driver.is_none();
            // 驱动派生数据（表单字段 / 能力 / 认证方法）：按（驱动 id + 声明原文）缓存读取，
            // 不在渲染期重复解析声明 JSON（§6 决策 #67）。
            let derived = state.driver_derived(current_driver.as_ref());
            // 驱动声明的连接字段（`drivers.config_schema.fields[]`）：行的存在性 / 标签 / 占位均由它决定。
            let form_fields: Vec<FormField> = derived.form_fields.clone();
            // 地址占位随驱动推导：文件型优先用 schema 声明的字段占位（如「选择 .db 或 .sqlite 文件」），
            // 否则回退类型字典。`InputState::set_placeholder` 是无条件赋值 + `notify`
            // （gpui-base `input/base/state.rs`），每帧写会造成多余重绘——只在占位真正变化时写入。
            let want_address_ph = if is_file_db {
                address_field(&form_fields)
                    .and_then(|f| f.placeholder.clone())
                    .unwrap_or_else(|| {
                        address_placeholder(current_driver.as_ref(), &selected_type_id)
                    })
            } else {
                address_placeholder(current_driver.as_ref(), &selected_type_id)
            };
            let address_ph_changed = {
                let mut last = state.url_placeholder_for.borrow_mut();
                if *last != want_address_ph {
                    *last = want_address_ph.clone();
                    true
                } else {
                    false
                }
            };
            if address_ph_changed {
                url.update(cx, |s, cx| s.set_placeholder(want_address_ph, window, cx));
            }

            // ---- 地址口径：两种「连接方式」（用户 2026-11-30 四行结构）----
            // ① 主机模式（默认）：**字段是权威**，URI 每帧由 host / port / db 重建（决策 #110 原口径）；
            // ② URI 模式：**URI 是编辑位**，用户改过的串反解析回字段（同一串只解析一次，
            //    由 `uri_parsed_for` 记住上次值），**不再**按字段重建——否则刚敲的字被下一帧覆盖。
            // 两种模式下保存都读字段：URI 模式解析后的字段就是落库值，不存在两个真相源。
            if !is_file_db {
                let driver_id_fields = current_driver
                    .as_ref()
                    .map(|d| d.id.clone())
                    .unwrap_or_default();
                let url_now = url.read(cx).value().to_string();
                if state.conn_mode.get() == ConnMode::Uri {
                    // URI → 字段：只在串真的变了时解析；不完整 / 不可解析的分量保持原值。
                    let same_as_last = *state.uri_parsed_for.borrow() == url_now;
                    if !same_as_last && !url_now.trim().is_empty() {
                        let (h, p, d) =
                            crate::services::data_source_service::parse_url_host_port_db(
                                &driver_id_fields,
                                &url_now,
                            );
                        if let Some(h) = h {
                            set_input_value(&host_input, h, window, cx);
                        }
                        if let Some(p) = p {
                            set_input_value(&port_input, p.to_string(), window, cx);
                        }
                        if let Some(d) = d {
                            set_input_value(&db_input, d, window, cx);
                        }
                        *state.uri_parsed_for.borrow_mut() = url_now.clone();
                    }
                    // 与「字段 → URI」的游标对齐：切回主机模式时不会把刚解析出的字段判成新输入。
                    *fields_synced_for.borrow_mut() = Some((driver_id_fields, url_now));
                } else {
                    let already_synced = matches!(
                        fields_synced_for.borrow().as_ref(),
                        Some((d, u)) if d == &driver_id_fields && u == &url_now
                    );
                    if !already_synced && !url_now.trim().is_empty() {
                        let (h, p, d) =
                            crate::services::data_source_service::parse_url_host_port_db(
                                &driver_id_fields,
                                &url_now,
                            );
                        set_input_value(&host_input, h.unwrap_or_default(), window, cx);
                        // URL 没带端口时用驱动声明的默认端口：切类型后不会残留上一种库的端口
                        // （实例：MySQL 草稿切 Oracle，端口仍显示 3306）。
                        let port_fallback = current_driver
                            .as_ref()
                            .and_then(|d| d.default_port)
                            .map(|port| port.to_string());
                        set_input_value(
                            &port_input,
                            p.map(|v| v.to_string())
                                .or(port_fallback)
                                .unwrap_or_default(),
                            window,
                            cx,
                        );
                        set_input_value(&db_input, d.unwrap_or_default(), window, cx);
                        *fields_synced_for.borrow_mut() =
                            Some((driver_id_fields.clone(), url_now.clone()));
                    }
                    // 无论刚才是否回读过，都再按字段重建一次 URI：新表单（URI 为空）也能在
                    // 第一次填字段后就出现地址，不必等下一帧；回读后的重建是幂等的。
                    let rebuilt = url_from_fields(
                        current_driver.as_ref(),
                        &url_now,
                        &host_input.read(cx).value(),
                        &port_input.read(cx).value(),
                        &db_input.read(cx).value(),
                    );
                    if rebuilt != url_now {
                        set_input_value(&url, rebuilt.clone(), window, cx);
                        *fields_synced_for.borrow_mut() = Some((driver_id_fields, rebuilt));
                    } else if !already_synced {
                        *fields_synced_for.borrow_mut() = Some((driver_id_fields, url_now));
                    }
                }
            }

            // 两列行的分栏状态（可拖动侧栏；实体要在 `cx.theme()` 之前取——`theme` 借住 `cx`，
            // 之后再 `&mut cx` 拿实体会撞借用检查）。
            let split_state =
                window.use_keyed_state("conn-body-split", cx, |_, _| ResizableState::default());

            // ---- 外壳分派 + 编辑态左树的列表 ----
            // 新建态保持页签（用户 2026-12-07 裁定），编辑态换成左树；判定只在 `shell_for` 一处。
            let editing_now = editing_id.borrow().is_some();
            let shell = shell_for(editing_now);
            // 行集合随类型走（文件型没有「网络通道」）：委托每帧读这个标记，行数与页数才不会错位。
            state.nav_is_file_db.set(is_file_db);
            // 懒建（与 `type_tree` 同一套做法）：委托要拿对话框自身的 `Rc`，`new()` 里拿不到自己。
            if self.nav_tree.borrow().is_none() {
                let list = cx.new(|cx| {
                    ListState::new(
                        NavTreeDelegate::new(Rc::clone(self), entity.clone(), shared.clone()),
                        window,
                        cx,
                    )
                });
                *self.nav_tree.borrow_mut() = Some(list);
            }
            let nav_list = self.nav_tree.borrow().clone();
            // 当前节点必须落在本类型的行集合里：文件型点了「网络通道」再改回网络型之前，
            // 或者草稿恢复到一个本类型没有的节点上，都要先归位到第一行，否则右列空白。
            let nodes_now = nav_nodes(is_file_db);
            if !nodes_now.contains(&state.active_node.get()) {
                state.active_node.set(nodes_now[0]);
            }
            let active_node_now = state.active_node.get();
            // 列表选中行与 `active_node` 对齐（只在真的不一致时写，避免每帧自激重绘）。
            // 走 `set_selected_index` 不会反向改 `active_node`：委托里对"值没变"提前 return 了。
            if let Some(list) = nav_list.as_ref() {
                let want_row = nodes_now.iter().position(|n| *n == active_node_now);
                let cur_row = list.read(cx).selected_index().map(|ix| ix.row);
                if cur_row != want_row {
                    list.update(cx, |s, cx| {
                        s.set_selected_index(want_row.map(IndexPath::new), window, cx);
                    });
                }
            }

            // ---- 保存指纹基线（刀 9b）----
            // 目的：编辑态点「保存并退出」时，若表单与**打开时**一模一样，就不写库
            // （`updated_at` 不动、也不需要重连）。
            //
            // 为什么取在这里而不是 `open()`：上面几步刚把"驱动声明的属性默认值"同步进 `props`，
            // 在 `open()` 里取会把"默认值尚未填入"的那一帧当成基线，之后每次保存都会判成
            // "有改动"（UNCHANGED 永不成立）。这里再要求 `current_driver` 已解析，
            // 避免用未加载完的驱动目录算出与保存时不同的 `db_type`。
            //
            // 走 `collect_current()`（= 与保存同一条装配路径），所以基线等于
            // "此刻点保存会写出什么"；任何一步取不到（表单不全）就保持 `None`，
            // 后续一律按"有改动"处理——宁可多写一次，也不静默丢改动。
            if editing_now && current_driver.is_some() {
                let need_baseline = self.save_baseline.borrow().is_none();
                if need_baseline && let Some(input) = self.collect_current(cx) {
                    *self.save_baseline.borrow_mut() = Some(save_fingerprint(&input));
                }
            }

            let theme = cx.theme();

            // ---- Tab 条（gpui-component `TabBar::underline`，决策 #84）----
            // 只出现在**新建态**（页签壳）；编辑态由左树承担导航（`DialogShell::LeftTree`）。
            // 呈现在收敛后的三页（无网络型 → 两页）：常规 / 网络 / 高级（#110）。
            // 「可见下标 ⇄ 内部索引」仍需映射：文件型藏起「网络」；2 / 3 已并入 4。
            let tab_defs: Vec<(&'static str, usize)> = dialog_tab_defs(is_file_db);
            let tab_ix_now = match shell {
                DialogShell::LeftTree => legacy_tab_of(active_node_now),
                DialogShell::Tabs => normalize_tab_index(active_tab.get(), is_file_db),
            };
            let tab_bar =
                match shell {
                    DialogShell::LeftTree => None,
                    DialogShell::Tabs => {
                        let tab_selected = visible_tab_index(&tab_defs, tab_ix_now);
                        Some(
                            div().border_b_1().border_color(theme.colors.border).child(
                                TabBar::new("conn-tabs")
                                    .underline()
                                    .with_size(Size::Small)
                                    .selected_index(tab_selected)
                                    // 标题（常规/网络/高级）本身只有两个字，`underline` 变体左右的
                                    // inner padding 是 0，标签之间只剩 TabBar 的 12px 间隔 → 显得挤。
                                    // 每个页签自己补 12px 左右内距（下划线随之变宽），不改组件实现。
                                    .children(tab_defs.iter().map(|(label, _)| {
                                        Tab::new().label(*label).px(rems(GAP_LG))
                                    }))
                                    .on_click({
                                        let defs = tab_defs.clone();
                                        let active_tab = active_tab.clone();
                                        let entity = entity.clone();
                                        move |ix, _window, app| {
                                            if let Some((_, tab_ix)) = defs.get(*ix) {
                                                active_tab.set(*tab_ix);
                                                entity.update(app, |_, cx| cx.notify());
                                            }
                                        }
                                    }),
                            ),
                        )
                    }
                };

            // ---- 单列分组大纲：共用的分组构造器（常规与高级 Tab 同一套排版）----
            // 分组标题行 = 折叠手柄；折叠态存 `collapsed_sections`（纯 UI 偏好）。
            let make_section = {
                let state = state.clone();
                let entity = entity.clone();
                move |id: &'static str,
                      icon: Icon,
                      color: Hsla,
                      title: &str,
                      body: AnyElement|
                      -> Div {
                    let collapsed = state.section_collapsed(id);
                    let state_click = state.clone();
                    let entity_click = entity.clone();
                    outline_section(
                        theme,
                        id,
                        icon,
                        color,
                        title,
                        collapsed,
                        move |_window, app| {
                            state_click.toggle_section(id);
                            entity_click.update(app, |_, cx| cx.notify());
                        },
                        body,
                    )
                }
            };

            // ---- 各页内容 ----
            // 能力面板：原本是独立 Tab「能力」（只读矩阵）。
            // 刀 4 起归「常规」页尾——普通用户不必先读懂能力清单才敢保存连接。
            // 两个面板都改成**闭包按需构建**：`Div` 不可 Clone，而刀 4 之后
            // 「驱动属性」在左树是独立节点、在页签壳是「高级」页首卡，同一份面板只能建一次。
            let source_text = current_driver
                .as_ref()
                .map(|d| driver_source_text(state.driver_source(&d.id).as_ref()));
            let capability_panel = || {
                capability_panel_ui(
                    &derived,
                    current_driver.as_ref(),
                    source_text.clone(),
                    theme,
                )
            };
            // 驱动属性面板（同上）：key-value 动态增删 + 每行「去向」标注。
            let driver_props_panel = || {
                driver_props_panel_ui(
                    &props,
                    &prop_key,
                    &prop_val,
                    &result,
                    &entity,
                    current_driver.as_ref(),
                    theme,
                )
            };
            // ---- 最小可保存集（B2）：缺口提示 ----
            // 判据与 `ClonedDialogState::collect` 完全一致（类型/驱动 → 项目 → 名称 → 地址）：
            // 点击时按**当前缺口**给理由（不再是笼统的「请填写名称、驱动与连接 URL」），
            // 被拦下一次后把缺口字段的标签染 danger 色（只换颜色，不动行高）。
            //
            // 位置在「各 Tab 内容」之前：身份分组（页面第一组）要用 `missing_name` / `missing_driver`，
            // 只读身份条也要用 `name_now`——两边都得在装配页面前拿到这几项。
            let name_now = name.read(cx).value().to_string();
            let url_now = url.read(cx).value().to_string();
            let driver_is_empty = driver_now.trim().is_empty();
            // 作用域「仅项目」（默认）却没有项目根 → 落库目标不存在，保存前要说清楚。
            let needs_project = matches!(scope_from_label(&scope_sel), ConnectionScope::Project);
            let has_project = !project_path.read(cx).value().trim().is_empty();
            let hint_on = blocked_hint.get();
            let missing_name = hint_on && name_now.trim().is_empty();
            let missing_driver = hint_on && driver_is_empty;
            // 缺口清单（刀 9a）：与 `blocker` 同一判据——`save_blocker` 就是它的首项。
            // 逐帧刷新（判据只吃几个已读到的值，成本可忽略），给左树 `!` 与被拦下时的跳转用；
            // 存的是**全部**缺口而不是第一条，否则一次只能标一页。
            *self.missing_nodes.borrow_mut() = missing_list(
                type_badge_now.is_some(),
                &driver_now,
                &name_now,
                &url_now,
                is_file_db,
                needs_project,
                has_project,
            );

            // 过滤器四档全部以**连接 ID** 为键（`visible_databases` / `object_masks` 都是
            // `BTreeMap<conn_id, _>`）：编辑态取当前 ID，新建态为 `None` → 整组不渲染。
            // 与 `shell_for(editing_now)` 同源，不另开一处 `is_some()` 判断。
            let editing_conn: Option<String> = editing_id.borrow().clone();

            // 页面本体（两态同一批函数——禁 `if editing` 分叉两份表单）。
            let connection_page = |cx: &App| {
                connection_page_ui(
                    ConnectionPage {
                        driver_value: driver_now.clone(),
                        auth_ref: &auth_ref,
                        auth_method: &auth_method,
                        ssl_mode: &ssl_mode,
                        ssl_ca: &ssl_ca,
                        ssl_cert: &ssl_cert,
                        ssl_key: &ssl_key,
                        user: &user,
                        name: &name,
                        pass: &pass,
                        url: &url,
                        host_input: &host_input,
                        port_input: &port_input,
                        db_input: &db_input,
                        derived: &derived,
                        current_driver: current_driver.as_ref(),
                        type_badge: type_badge_now.clone(),
                        is_file_db,
                        form_disabled,
                        form_fields: &form_fields,
                        state: &state,
                        entity: &entity,
                        shared: &shared,
                        save_credentials: &save_credentials,
                        theme,
                        make_section: &make_section,
                        // 身份分组（页面第一组）：原先住 Header 的整套编辑控件与它们的 handler，
                        // 这里只是把同一份输入搬给页面——两态共用，Header 只读。
                        identity: IdentityFields {
                            type_badge: type_badge_now.clone(),
                            name: &name,
                            driver: &driver,
                            scope: &scope,
                            scope_value: &scope_sel,
                            remark: &remark,
                            project_sel: &project_sel,
                            group_checks: &group_checks,
                            group_sel: &group_sel,
                            tags: helpers::parse_tags(tags_input.read(cx).value().as_ref()),
                            tag_entry: &state.tag_entry,
                            tag_suggestions: &state.tag_suggestions,
                            drivers: &drivers_snapshot,
                            selected_type_id: &selected_type_id,
                            includes_project,
                            needs_project,
                            has_project,
                            blocked_hint: &blocked_hint,
                            missing_name,
                            missing_driver,
                            entity: &entity,
                            state: &state,
                            theme,
                        },
                    },
                    cx,
                )
            };

            // 常规页（刀 4：环境与策略 + 能力；刀 5 补过滤器四档摘要）。
            let general_page = |cx: &App| {
                general_page_ui(
                    GeneralPage {
                        conn_id: editing_conn.as_deref(),
                        conn_name: &name_now,
                        env: &env,
                        env_list: &env_list,
                        env_policies: &env_policies,
                        overrides: &sec_overrides,
                        state: &state,
                        entity: &entity,
                        shared: &shared,
                        form_disabled,
                        capability_panel: capability_panel(),
                        theme,
                        make_section: &make_section,
                    },
                    cx,
                )
            };

            // ---- 内容派发：两种壳按各自的导航键选页，页面函数同源 ----
            // 左树按**节点**派发（`active_node` 是唯一真值）；页签壳按**旧页签索引**派发。
            // 两条路都只做"选哪一页"，页内不出现 `if editing`。
            let tab_content = match shell {
                DialogShell::LeftTree => match active_node_now {
                    EditorNode::Network => {
                        network_page_ui(&state, &shared, &entity, theme, &make_section, cx)
                    }
                    EditorNode::DriverProps => {
                        driver_props_page_ui(driver_props_panel(), theme, &make_section)
                    }
                    EditorNode::SessionInit => {
                        // 文件型库（SQLite）没有 schema 概念：输入框禁用并换说明，而不是藏卡片。
                        let schema_available = current_driver
                            .as_ref()
                            .map(|d| !d.type_id.to_ascii_lowercase().starts_with("sqlite"))
                            .unwrap_or(true);
                        session_page_ui(
                            &state,
                            &entity,
                            &session_schema,
                            &session_keepalive,
                            &session_pre_query,
                            &session_bootstrap,
                            schema_available,
                            theme,
                            &make_section,
                        )
                    }
                    EditorNode::General => general_page(cx),
                    // 元数据页（刀 7）：只发一项真开关（显示系统对象），其余五项给书面理由。
                    EditorNode::Metadata => {
                        meta_page_ui(&state, &entity, form_disabled, theme, &make_section)
                    }
                    // 错误和超时页（刀 8）：只发一项真开关（建连超时），其余六项给书面理由。
                    // 全局默认值只为把「留空 = 继承」写成具体数字，不是第二份真相。
                    EditorNode::Errors => error_page_ui(
                        &error_connect_ms,
                        settings::connection_defaults().connect_timeout_ms,
                        theme,
                        &make_section,
                    ),
                    // 只剩「连接设置」本身：那里至少能填名称与驱动，不会给空页。
                    _ => connection_page(cx),
                },
                DialogShell::Tabs => match tab_ix_now {
                    1 => network_page_ui(&state, &shared, &entity, theme, &make_section, cx),
                    // 「高级」页签（内部索引 4）= 驱动属性 + 常规两组：
                    // 新建态页签不增不减（用户 2026-12-07 裁定），但内容由同一批页面函数拼装。
                    4 => div()
                        .w_full()
                        .v_flex()
                        .gap(rems(GAP_MD))
                        .child(driver_props_page_ui(
                            driver_props_panel(),
                            theme,
                            &make_section,
                        ))
                        .child(general_page(cx)),
                    _ => connection_page(cx),
                },
            };

            // Tab 内容区**填满右列剩余高度**（行高由外层两列行给定）+ 垂直滚动：切 Tab 不改变
            // 对话框高度，侧栏（暂存列表 / 类型树）与 Header 位置保持稳定（布局不跳动）。
            //
            // ⚠ 这里曾经写死 `rems(BODY_H)`（三向夹住）：右列在行首还有 Header + Tab 条，
            // 于是内容区比行高多出 168px，被 Dialog 的 body（`overflow_hidden`）裁掉——
            // 实测 1920×1080：行 88.5→608.5，内容区 256.5→776.5，底部一截怎么滚都看不到。
            // 改为 `flex_1 + min_h_0` 后由行高分配：内容区实际高度 = 行高 − Header − Tab 条 − 结果行。
            let tab_body = div()
                .id("conn-tab-body")
                // 测试锚点：只此一处继续用 `debug_selector`——组件 `Scrollable`
                // （`overflow_y_scrollbar`）渲染时会把内层元素的 id 换成 `(caller, "content")`
                // （`scrollable.rs` 的 `self.element.id(content_id)`），所以这个 div 的 id 到不了
                // kit 观测里（实测 `find` 找不到）；而 `debug_bounds` 只认 `debug_selector`（两者互不干扰）。
                //
                // 另外：`debug_bounds("conn-tab-body")` 拿到的是 Scrollable 重排后的**滚动内容**
                // （`h_auto + min_h_full`）——它的高度是内容高，可以大于视口（正常滚动行为），
                // **不能**拿它断言视口高度；视口 / 行几何请看 `conn-result-row` 与 `conn-body-row`。
                .debug_selector(|| "conn-tab-body".to_string())
                .w_full()
                .flex_1()
                .min_h_0()
                // 与 Header 同一左右内距（12px）：卡片左边缘和 Header 标签左边缘对齐。
                .px(rems(GAP_LG))
                // Tab 内容区底色与 Header 同语汇（用户 2026-11-30）：右列是一整块编辑面，
                // 只有卡片（group_box）比它亮一档，翻 Tab 不再出现“白底 / 灰头”的断层。
                .bg(theme.colors.muted)
                .overflow_y_scrollbar()
                .child(tab_content);

            // ---- 左侧栏（对齐原型 §2）：类型搜索 → 数据库类型列表 → 暂存列表 ----
            // 顺序即优先级：新建的第一步是选类型，所以类型目录占上半区（`flex_1` 吃剩余高度）；
            // 暂存列表是回访产物，固定高度沉在底部（条目再多也只在区域内滚动）。
            // 顺序由窗口用例 `type_list_sits_above_staging_list` 用几何坐标钉住（换回来会红）。
            // （列表的状态同步在前面的「侧栏类型列表同步」块里——那里能在 `cx.theme()` 之前拿可变借用）
            // ---- 暂存列表：交给 `List` 组件（委托见 `draft_list.rs`；决策 #107）----
            // 行内容（徽标 / 名称 / 脏标记 / 来源短码 / 行尾删除按钮）全在委托里，
            // 这里只负责把它放进固定高度的容器（高度恒定的锚点仍在下面的 `conn-staging-scroll`）。
            // 无驱动类型的就地出口：灰字「暂无驱动」只说明事实，这里补一个按钮直达插件管理
            // （没有它，目录里没驱动的那几族对用户就是死路——只能自己猜去哪个页面装）。
            // 侧栏（类型搜索 → 数据库类型列表 → 暂存列表）。整块已抽成 `side_panel_ui`，
            // 参数见 `SidePanel`：目录快照、两个列表句柄、过滤框、状态、宿主、结果行、主题。
            let side_panel = side_panel_ui(SidePanel {
                types: &types_snapshot,
                drivers: &drivers_snapshot,
                type_list: type_list.as_ref(),
                draft_list: draft_list_now.as_ref(),
                filter: &driver_filter,
                state: &state,
                shared: &shared,
                result: &result,
                entity: &entity,
                theme,
            });

            // ---- Header：单行只读身份条（用户 2026-12-08 裁定）----
            // 名称 / 作用域 / 驱动 / 项目 / 分组 / 标签的**编辑位**全部下沉到「连接设置 → 身份」分组
            // （`pages/identity.rs`，两态共用）；这里只剩「当前在配哪条连接」的只读摘要。
            // 缺口提示（`missing_name` 等）在上文「最小可保存集」处已算好，页面与身份条共用同一份。
            let header_ui = header_ui(Header {
                type_badge: type_badge_now.clone(),
                name: name_now.clone(),
                scope_value: &scope_sel,
                driver_value: &driver_now,
                remark: &remark,
                theme,
            });

            // 结果行（#28：分级 + 详情）：级别决定图标与配色；摘要过长或带详情时提供「详情 / 复制」。
            //
            // 位置：右列最底部（Tab 内容区之下、footer 之上）。原型 §2 把状态画在 footer 里，
            // 这里刻意不放：① 展开详情会撑高 footer → 对话框高度跳动（现在是让内容区让位，高度恒定）；
            // ② 长原文在 footer 里会被按钮挤成窄条（>80 字就要折行）。
            // 结果行（右列末尾固定块）。整块已被抽成 `result_row_ui`——它只吃四样东西
            // （结果、展开标记、实体、主题），不再顺带牵住整个对话框状态。
            let result_ui = result_row_ui(&result, &result_expanded, &entity, theme);

            // 测试连接动作（按钮 / Ctrl+T 共用）。
            //
            // 服务层是同步 `block_on` 风格：直接在事件回调里跑会**阻塞 UI 线程**（连不上的主机
            // 要等满超时，窗口会被系统判成「无响应」）。所以拆成：「前台取快照 → 后台探测 →
            // 回前台写结果行」；按钮同步进 loading（UI 线程空闲，转圈动画才转得起来）。
            let do_test: Rc<dyn Fn(&mut Window, &mut App)> = {
                let name = name.clone();
                let url = url.clone();
                let user = user.clone();
                let pass = pass.clone();
                let driver = driver.clone();
                let result = result.clone();
                let state = ConnectionDialogState::<H>::cloned_state(
                    name.clone(),
                    url.clone(),
                    user.clone(),
                    pass.clone(),
                    driver.clone(),
                    remark.clone(),
                    auth_method.clone(),
                    auth_ref.clone(),
                    network_ref.clone(),
                    state.network_refs.clone(),
                    env.clone(),
                    auth_list.clone(),
                    network_list.clone(),
                    env_list.clone(),
                    save_credentials.clone(),
                    show_system_objects.clone(),
                    show_all_databases.clone(),
                    oracle_naming.clone(),
                    ssl_enabled.clone(),
                    cache_path.clone(),
                    session_schema.clone(),
                    session_keepalive.clone(),
                    session_pre_query.clone(),
                    session_bootstrap.clone(),
                    session_bootstrap_ignore_errors.clone(),
                    error_connect_ms.clone(),
                    props.clone(),
                    scope.clone(),
                    ssl_mode.clone(),
                    ssl_ca.clone(),
                    ssl_cert.clone(),
                    ssl_key.clone(),
                    sec_overrides.clone(),
                    drivers_list.clone(),
                    selected_type.clone(),
                    tags_input.clone(),
                );
                let entity = entity.clone();
                let project_path = project_path.clone();
                let busy = busy.clone();
                let blocked_hint = blocked_hint.clone();
                let shared = shared.clone();
                // 地址字段（唯一来源）：回调里 collect 需要它们；与 name/url 同样先 clone 再 move。
                let host_for_collect = host_input.clone();
                let port_for_collect = port_input.clone();
                let db_for_collect = db_input.clone();
                // 刀 9a：被拦下时把左树跳到缺口页（缺口清单由 `render` 每帧写在这两个句柄上）。
                let missing_nodes_h = Rc::clone(&self.missing_nodes);
                let active_node_h = Rc::clone(&self.active_node);
                Rc::new(move |window, app| {
                    // 在途：忽略重复触发（按钮已置灰，快捷键也会走到这儿）。
                    if busy.get() != BusyOp::None {
                        return;
                    }
                    let Some(input) = state.collect(
                        &name,
                        &driver,
                        &url,
                        &host_for_collect,
                        &port_for_collect,
                        &db_for_collect,
                        &user,
                        &pass,
                        app,
                    ) else {
                        // 拦截文案按**当前缺口**给，并把缺口字段的标签标红（见 `blocker`）。
                        // 刀 9a：同时把左树跳到第一处缺口所在节点——文案已经写了页名，
                        // 光写不跳等于让用户自己再找一遍。
                        blocked_hint.set(true);
                        {
                            let list = missing_nodes_h.borrow();
                            if let Some(first) = list.first() {
                                active_node_h.set(first.node);
                            }
                            set_result_ok(
                                &result,
                                false,
                                blocker_message(list.as_slice()).unwrap_or_else(|| {
                                    tr("请填写名称、驱动与连接 URL").to_string()
                                }),
                            );
                        }
                        entity.update(app, |_, cx| cx.notify());
                        return;
                    };
                    let project_root = {
                        let v = project_path.read(app).value().to_string();
                        let v = v.trim();
                        if v.is_empty() {
                            None
                        } else {
                            Some(v.to_string())
                        }
                    };
                    busy.set(BusyOp::Test);
                    set_result(&result, ResultLevel::Info, tr("测试中…"));
                    entity.update(app, |_, cx| cx.notify());
                    // 后台线程跑阻塞探测；只带纯数据过线（UI 对象一律留在前台）。
                    let work = app
                        .background_executor()
                        .spawn(async move { run_test(input, project_root) });
                    // 交付续体需要持有这些句柄（外层闭包是 `Fn`，不能把捕获的 `Rc` 移出去）——
                    // 这里再克隆一份，成本就是一次引用计数递增。
                    let (busy_c, result_c, shared_c) =
                        (busy.clone(), result.clone(), shared.clone());
                    entity.update(app, |_, cx| {
                        cx.spawn_in(window, async move |editor, cx| {
                            let (ok, msg) = work.await;
                            cx.update(|_window, app| {
                                busy_c.set(BusyOp::None);
                                // P1（2026-10-24）：失败消息（明细 + 常见原因，可能多行）——
                                // 首行进摘要，全文进「详情」（复用 #28 展开 / 复制机制）。
                                let line = if ok {
                                    ResultLine::new(ResultLevel::Success, msg)
                                } else {
                                    let head = msg.split('\n').next().unwrap_or("").to_string();
                                    ResultLine::new(ResultLevel::Error, head)
                                        .with_detail(msg.clone())
                                };
                                *result_c.borrow_mut() = Some(line);
                                // 结果行 / 按钮状态变了：面板与宿主都要重绘（层挂在宿主 render 上）。
                                shared_c.dialog_redraw(app);
                                let _ = editor.update(app, |_, cx| cx.notify());
                            })
                            .ok();
                        })
                        .detach();
                    });
                })
            };

            // ===== 保存语义（用户决策 2026-10-02）=====
            //
            // 此前：「保存」与「保存并关闭」都只落库**当前表单**（转正式 + 移出草稿箱），
            // 没有“暂存栏批量提交”的行为——与设计意图不符（用户原话：只有保存并退出后才会
            // 将暂存栏的所有信息写入数据库并清空暂存草稿箱）。
            //
            // 现在：
            //  - 「保存」（Ctrl+Enter）＝**仅暂存草稿箱**：当前表单写回草稿并持久化，不落库；
            //  - 「保存并退出」＝**批量提交**：编辑中的连接（若有）走 update，暂存栏全部
            //    未保存草稿逐个 save；空草稿跳过；任一条校验失败则整体中止不落库；落库中途
            //    失败则已成功条目移出草稿箱、失败及后续保留供修正；全部成功 → 清空草稿箱 → 关闭。
            //
            // 与测试连接同构：落库 / 列表刷新 / 分组同步全在后台线程，前台只取快照与写结果。

            // 「保存」＝仅暂存草稿箱（不落库）。
            let do_stage: Rc<dyn Fn(&mut Window, &mut App)> = {
                let dialog = Rc::clone(&state);
                let result = result.clone();
                let entity = entity.clone();
                let shared = shared.clone();
                let editing_id = editing_id.clone();
                let busy = busy.clone();
                Rc::new(move |_window, app| {
                    if busy.get() != BusyOp::None {
                        return;
                    }
                    // 编辑模式：没有草稿概念，按钮也不提供「保存」——这里只兜住
                    // 可能残留的旧快捷键路径（比如宿主另有绑定），如实说明动作去哪了。
                    if editing_id.borrow().is_some() {
                        set_result(
                            &result,
                            ResultLevel::Info,
                            tr("编辑态不暂存：本次修改在点「应用」时写入"),
                        );
                        entity.update(app, |_, cx| cx.notify());
                        return;
                    }
                    let cur = dialog.draft_cursor_idx();
                    let label = dialog
                        .drafts
                        .borrow()
                        .get(cur)
                        .map(|d| d.display_name())
                        .unwrap_or_default();
                    dialog.capture_draft(cur, app);
                    // 规则 2（决策 #111）：保存 = 追加暂存条目 + 自动新建空草稿。
                    // 空草稿（无名称 / 地址 / 驱动）不产生条目，提示后返回。
                    let is_empty = dialog
                        .drafts
                        .borrow()
                        .get(cur)
                        .map(|d| d.is_empty_draft())
                        .unwrap_or(true);
                    if is_empty {
                        set_result(
                            &result,
                            ResultLevel::Info,
                            tr("内容为空，未暂存（先填写名称与地址）"),
                        );
                        entity.update(app, |_, cx| cx.notify());
                        return;
                    }
                    // 追加空草稿并选中（`staging_add`：capture → push empty → 载入空表单 → persist）。
                    dialog.staging_add(_window, app);
                    set_result(
                        &result,
                        ResultLevel::Info,
                        format!(
                            "已暂存「{label}」，并新建空草稿（可继续填写下一条；保存并退出时统一提交）"
                        ),
                    );
                    shared.dialog_redraw(app);
                    entity.update(app, |_, cx| cx.notify());
                })
            };

            // 「保存并退出」＝批量提交暂存栏全部 + 清空草稿箱 + 关闭。
            let do_batch_commit: Rc<dyn Fn(&mut Window, &mut App)> = {
                let dialog = Rc::clone(&state);
                let state = ConnectionDialogState::<H>::cloned_state(
                    name.clone(),
                    url.clone(),
                    user.clone(),
                    pass.clone(),
                    driver.clone(),
                    remark.clone(),
                    auth_method.clone(),
                    auth_ref.clone(),
                    network_ref.clone(),
                    dialog.network_refs.clone(),
                    env.clone(),
                    auth_list.clone(),
                    network_list.clone(),
                    env_list.clone(),
                    save_credentials.clone(),
                    show_system_objects.clone(),
                    show_all_databases.clone(),
                    oracle_naming.clone(),
                    ssl_enabled.clone(),
                    cache_path.clone(),
                    session_schema.clone(),
                    session_keepalive.clone(),
                    session_pre_query.clone(),
                    session_bootstrap.clone(),
                    session_bootstrap_ignore_errors.clone(),
                    error_connect_ms.clone(),
                    props.clone(),
                    scope.clone(),
                    ssl_mode.clone(),
                    ssl_ca.clone(),
                    ssl_cert.clone(),
                    ssl_key.clone(),
                    sec_overrides.clone(),
                    drivers_list.clone(),
                    selected_type.clone(),
                    tags_input.clone(),
                );
                let name = name.clone();
                let url = url.clone();
                let user = user.clone();
                let pass = pass.clone();
                let driver = driver.clone();
                let result = result.clone();
                let entity = entity.clone();
                let shared = shared.clone();
                let editing_id = editing_id.clone();
                let project_path = project_path.clone();
                let busy = busy.clone();
                let blocked_hint = blocked_hint.clone();
                let host_for_collect = host_input.clone();
                let port_for_collect = port_input.clone();
                let db_for_collect = db_input.clone();
                Rc::new(move |window, app| {
                    if busy.get() != BusyOp::None {
                        return;
                    }
                    // 1) 收集待提交条目：编辑中的连接（表单实时 collect）＋ 草稿箱全部条目。
                    let mut pending: Vec<(
                        Option<usize>,  // 草稿箱下标（编辑条目为 None，不在草稿箱）
                        Option<String>, // saved_id（Some = update；None = save）
                        DataSourceSaveInput,
                        Option<String>, // 落库目标项目路径（编辑条目用表单，草稿用各自快照）
                        Vec<String>,    // 分组 id
                    )> = Vec::new();
                    // 刀 9b：编辑条目被判「没改动」（只有这一条有基线；草稿箱条目每次都是新建）。
                    let mut edit_unchanged = false;
                    let editing = editing_id.borrow().clone();
                    if let Some(cid) = &editing {
                        let Some(input) = state.collect(
                            &name,
                            &driver,
                            &url,
                            &host_for_collect,
                            &port_for_collect,
                            &db_for_collect,
                            &user,
                            &pass,
                            app,
                        ) else {
                            // 刀 9a：文案写页名 + 左树跳到该页（缺口清单见 `missing_nodes`）。
                            blocked_hint.set(true);
                            {
                                let list = dialog.missing_nodes.borrow();
                                if let Some(first) = list.first() {
                                    dialog.active_node.set(first.node);
                                }
                                set_result_ok(
                                    &result,
                                    false,
                                    blocker_message(list.as_slice()).unwrap_or_else(|| {
                                        tr("请填写名称、驱动与连接 URL").to_string()
                                    }),
                                );
                            }
                            entity.update(app, |_, cx| cx.notify());
                            return;
                        };
                        let pp = {
                            let v = project_path.read(app).value().to_string();
                            if v.trim().is_empty() {
                                None
                            } else {
                                Some(v.trim().to_string())
                            }
                        };
                        let groups: Vec<String> = dialog
                            .group_checks
                            .borrow()
                            .iter()
                            .filter(|(_, _, checked)| *checked)
                            .map(|(gid, _, _)| gid.clone())
                            .collect();
                        // 刀 9b：与打开时的基线比。一致 → 不落盘（`updated_at` 不动）、不需要重连；
                        // 基线缺失（表单没填够 / 驱动没解析出来）时 `fingerprint_unchanged` 返回 false，
                        // 于是照旧写入——方向是"宁可多写一次"，绝不静默丢改动。
                        if fingerprint_unchanged(
                            dialog.save_baseline.borrow().as_deref(),
                            &save_fingerprint(&input),
                        ) {
                            edit_unchanged = true;
                        } else {
                            pending.push((None, Some(cid.clone()), input, pp, groups));
                        }
                    }
                    // 刀 9b：这条连接**真要被写**、运行时又**确实连着它** ⇒ 先问「保存后要重连吗」，
                    // 不在这一下里静默落盘。三道判据缺一不问：
                    //   - 没改动（`edit_unchanged`）：写都不写，重连无从谈起；
                    //   - 宿主没接 `is_connection_open`（默认 false）：不打扰；
                    //   - 已作答（`reconnect_decision` 为 `Some`）：这是作答后的重入，直接放行。
                    // 位置必须在 `staging_flush` **之前**：第一遍在这里就返回，草稿只会在第二遍刷一次，
                    // 否则重入时会把同一份表单刷两遍进草稿箱。
                    if let Some(cid) = &editing {
                        let will_write = pending.iter().any(|(idx, id, _, _, _)| {
                            idx.is_none() && id.as_deref() == Some(cid.as_str())
                        });
                        let answered = *dialog.reconnect_decision.borrow();
                        if needs_reconnect_prompt(
                            will_write,
                            answered,
                            shared.is_connection_open(cid),
                        ) {
                            let shown = name.read(app).value().to_string();
                            let shown = if shown.trim().is_empty() {
                                cid.clone()
                            } else {
                                shown.trim().to_string()
                            };
                            *dialog.reconnect_prompt.borrow_mut() = Some((cid.clone(), shown));
                            shared.dialog_redraw(app);
                            entity.update(app, |_, cx| cx.notify());
                            return;
                        }
                    }
                    // 当前表单写回草稿（新建模式：光标位草稿持有最新值，参与批量提交）。
                    // 编辑态没有草稿概念：不写回、也**不读**暂存栏——本次提交只含这一条连接
                    // （用户 2026-12-08 口径）。以前编辑态会把「顺手新建的其他草稿」一起提交，
                    // 点「应用」却改了别的连接，是把两件事混在了一次动作里。
                    let mut incomplete: Option<(String, String)> = None;
                    if editing.is_none() {
                        dialog.staging_flush(app);
                        let drafts: Vec<ConnectionDraft> = dialog.drafts.borrow().clone();
                        for (idx, d) in drafts.iter().enumerate() {
                            if d.is_empty_draft() {
                                continue;
                            }
                            let Some(input) = state.draft_to_save_input(d) else {
                                let missing = if d.driver_id.trim().is_empty() {
                                    tr("未选驱动")
                                } else if d.name.trim().is_empty() {
                                    tr("缺名称")
                                } else {
                                    tr("缺地址")
                                };
                                incomplete = Some((d.display_name(), missing.to_string()));
                                break;
                            };
                            let pp = if d.project_path.trim().is_empty() {
                                None
                            } else {
                                Some(d.project_path.trim().to_string())
                            };
                            pending.push((
                                Some(idx),
                                d.saved_id.clone(),
                                input,
                                pp,
                                d.groups.clone(),
                            ));
                        }
                    }
                    if let Some((label, missing)) = incomplete {
                        set_result_ok(
                            &result,
                            false,
                            format!("条目「{label}」{missing}：未提交任何条目，请修正后重试"),
                        );
                        entity.update(app, |_, cx| cx.notify());
                        return;
                    }
                    if pending.is_empty() {
                        // 刀 9b：唯一"没有条目要提交"却不是错误的场景 = 编辑条目判为未改动。
                        // 关窗（「保存并退出」的承诺）并给一句说明，而不是报「暂存列表为空」。
                        if edit_unchanged {
                            set_result(
                                &result,
                                ResultLevel::Success,
                                tr("未检测到改动：连接保持原样（未写入数据库，更新时间未变）"),
                            );
                            shared.dialog_redraw(app);
                            window.close_dialog(app);
                            return;
                        }
                        set_result_ok(
                            &result,
                            false,
                            tr("暂存列表为空：先填写连接信息并点「保存」暂存"),
                        );
                        entity.update(app, |_, cx| cx.notify());
                        return;
                    }
                    let total = pending.len();
                    // 刀 9b：作答「保存并重连」且这条连接确实进了 pending 才带 id 进续体。
                    let wrote_this_connection = editing.as_ref().is_some_and(|cid| {
                        pending.iter().any(|(idx, id, _, _, _)| {
                            idx.is_none() && id.as_deref() == Some(cid.as_str())
                        })
                    });
                    let reconnect_id = if should_reconnect(
                        *dialog.reconnect_decision.borrow(),
                        wrote_this_connection,
                    ) {
                        editing.clone()
                    } else {
                        None
                    };
                    // 列表刷新用**当前会话项目根**（保存落点由各条目 project_path 决定，可不同）。
                    let session_root = shared.current_project().map(|p| p.root.clone());
                    busy.set(BusyOp::Save);
                    set_result(
                        &result,
                        ResultLevel::Info,
                        if editing.is_some() {
                            tr("应用中…").to_string()
                        } else {
                            format!("保存并退出：提交 {total} 条…")
                        },
                    );
                    entity.update(app, |_, cx| cx.notify());
                    // 2) 后台线程：逐条落库（update / save 按 saved_id 路由；失败即停）。
                    let work = app.background_executor().spawn(async move {
                        let mut ok_indices: Vec<usize> = Vec::new();
                        let mut fail: Option<(Option<usize>, String)> = None;
                        let mut group_degrade = 0usize;
                        for (draft_idx, saved_id, input, pp, groups) in pending {
                            let r = DataSourceService::global().and_then(|service| {
                                let rt = tokio::runtime::Runtime::new().map_err(|e| {
                                    shared::error::CoreError::common(
                                        shared::error::CommonError::General(format!("tokio: {e}")),
                                    )
                                })?;
                                match &saved_id {
                                    Some(cid) => rt
                                        .block_on(service.update(cid, &input, pp.as_deref()))
                                        .map(|_| cid.clone()),
                                    None => rt.block_on(service.save(&input, pp.as_deref())),
                                }
                            });
                            match r {
                                Err(e) => {
                                    fail = Some((draft_idx, e.to_string()));
                                    break;
                                }
                                Ok(conn_id) => {
                                    // #28：分组未落库不静默——批量场景累计条数，成功提示降级 warning。
                                    if DataSourceService::global()
                                        .and_then(|service| {
                                            service.set_connection_groups(
                                                &conn_id,
                                                &groups,
                                                pp.as_deref(),
                                            )
                                        })
                                        .is_err()
                                    {
                                        group_degrade += 1;
                                    }
                                    if let Some(i) = draft_idx {
                                        ok_indices.push(i);
                                    }
                                }
                            }
                        }
                        let (items, _) =
                            crate::services::workspace_loader::load_connections_for_scope(
                                session_root.as_deref(),
                            );
                        BatchOutcome {
                            ok_indices,
                            fail,
                            total,
                            group_degrade,
                            items,
                        }
                    });
                    // 3) 续体：失败 → 已成功条目移出草稿箱，其余保留；全成功 → 清空草稿箱并关闭。
                    //
                    // 编辑态没有草稿箱：失败就留在对话框里给错误（草稿态没人可错），
                    // 成功只报这一条连接的结果，**不动暂存栏**。
                    let is_edit = editing.is_some();
                    let edit_label = {
                        let v = name.read(app).value().to_string();
                        let v = v.trim().to_string();
                        if v.is_empty() {
                            editing.clone().unwrap_or_default()
                        } else {
                            v
                        }
                    };
                    let (busy_c, result_c, shared_c, dialog_c, reconnect_c) = (
                        busy.clone(),
                        result.clone(),
                        shared.clone(),
                        dialog.clone(),
                        reconnect_id,
                    );
                    entity.update(app, |_, cx| {
                        cx.spawn_in(window, async move |editor, cx| {
                            let outcome = work.await;
                            cx.update(|window, app| {
                                busy_c.set(BusyOp::None);
                                if let Some((_idx, err)) = &outcome.fail {
                                    // 已成功的条目从草稿箱移除；失败及后续条目保留供修正重试。
                                    // 编辑态没有草稿箱：只报错，表单原样留着让用户改。
                                    if !is_edit {
                                        dialog_c.remove_drafts_at(outcome.ok_indices, window, app);
                                    }
                                    // 刀 9b：这次没保存成功 ⇒ 把作答清零，下次点提交重新问一遍
                                    // （否则会出现"问过了、但这遍没落库、于是新配置生效却没人重连"）。
                                    *dialog_c.reconnect_decision.borrow_mut() = None;
                                    set_result_ok(
                                        &result_c,
                                        false,
                                        if is_edit {
                                            format!("应用失败：{err}")
                                        } else {
                                            format!(
                                                "保存失败：{err}（已成功的条目已移出暂存，其余保留，请修正后重试）"
                                            )
                                        },
                                    );
                                } else {
                                    // 宿主副作用（连接列表 / Mock 刷新 / 状态栏提示）由宿主 trait 承载。
                                    shared_c.apply_saved_connections(
                                        outcome.items,
                                        if is_edit {
                                            format!("已应用「{edit_label}」的修改")
                                        } else {
                                            format!("已保存 {} 条连接", outcome.total)
                                        },
                                        app,
                                    );
                                    // 全成功：清空草稿箱（用户决策：提交后不留草稿）。
                                    // 编辑态不清：对话框里可能还有用户没提交的草稿，
                                    // 「应用这一条」不是销毁它们的理由。
                                    if !is_edit {
                                        dialog_c.staging_clear(app);
                                    }
                                    let mut msg = if is_edit {
                                        if outcome.group_degrade > 0 {
                                            format!(
                                                "已应用「{edit_label}」的修改（{} 条分组未同步）",
                                                outcome.group_degrade
                                            )
                                        } else {
                                            format!("已应用「{edit_label}」的修改")
                                        }
                                    } else if outcome.group_degrade > 0 {
                                        format!(
                                            "已保存 {} 条连接（{} 条分组未同步）",
                                            outcome.total, outcome.group_degrade
                                        )
                                    } else {
                                        format!("已保存 {} 条连接，暂存草稿箱已清空", outcome.total)
                                    };
                                    // 刀 9b：重连只能承诺"已发起"——建连在后台线程，成败由导航泵回填。
                                    if let Some(cid) = &reconnect_c {
                                        if shared_c.reconnect_connection(cid, app) {
                                            msg.push_str(tr("；已按新配置发起重连"));
                                        } else {
                                            msg.push_str(tr("；重连未发起，请手动重连"));
                                        }
                                    }
                                    set_result(&result_c, ResultLevel::Success, msg);
                                    window.close_dialog(app);
                                }
                                // 宿主重绘：刷新层内容（暂存列表 + 连接列表），并让面板重算按钮态。
                                shared_c.dialog_redraw(app);
                                let _ = editor.update(app, |_, cx| cx.notify());
                            })
                            .ok();
                        })
                        .detach();
                    });
                })
            };

            // footer：0.6 中为 `impl IntoElement`，直接传按钮容器。
            //
            // 分组（对齐原型 §2 的底部操作栏）：左侧是「动作」（测试连接），
            // 右侧是「提交」（取消 / 保存 / 保存并关闭）——以前测试连接混在右簇里，
            // 与「取消」只隔一个按钮，误点成本高（按下就发起真实连接）。
            // 在途（busy）期间：测试与保存按钮置灰 + loading（防重复触发 / 并发写库），
            // 「取消」始终可点（用户随时能离开；在途任务回来后自己收尾）。
            let busy_now = busy.get();
            // 底部动作条。两种语义（用户 2026-12-08 口径）：
            // - 新建态：测试连接 · 取消 / 保存（暂存） / 保存并退出（批量提交）；
            // - 编辑态：测试连接 · 取消 / 应用——没有草稿概念、只针对这一条连接。
            // 提交用的是**同一个**闭包：`do_batch_commit` 内部按 `editing_id` 分流，
            // 编辑态只把这一条放进 pending，暂存栏不参与。
            let footer_ui = footer_ui(Footer {
                busy: busy_now,
                mode: if editing_now {
                    FooterMode::Edit
                } else {
                    FooterMode::Create
                },
                do_test: &do_test,
                do_stage: &do_stage,
                do_commit: &do_batch_commit,
                state: &state,
                shared: &shared,
                theme,
            });

            // 两列行的实际行高：设计基准 32.5rem，但先按**窗口可用高度**夹住——矮窗口
            // （小屏 + 高缩放）上否则会把 footer 顶出屏幕（Dialog 的纵向位置是 viewport/10）。
            // 夹小之后内容区（`flex_1`）与侧栏（`h_full`）自己让位，不需额外分支。
            // （高度换算成 rem 交给纯函数：数值口径在 `helpers::dialog_row_height` 里可单测。）
            let viewport_rem =
                f32::from(window.viewport_size().height) / f32::from(window.rem_size());
            let row_h = dialog_row_height(viewport_rem);
            // 宽度同样夹：61.25rem 是按 980px 定的设计基准，窄窗口上会左右溢出。
            let viewport_w_rem =
                f32::from(window.viewport_size().width) / f32::from(window.rem_size());
            let dialog_w = dialog_width(viewport_w_rem);

            // 标题（编辑 / 新建）；宽度与遮罩由上方 dialog 层决定，面板本体不关心。
            let title = if editing_id.borrow().is_some() {
                tr("编辑数据源连接")
            } else {
                tr("新建数据源连接")
            };

            let mut body = div()
                .id("conn-body-row")
                // 测试快照：两列行的几何基准（行高恒定 = 切 Tab / 增删草稿不改变对话框高度；
                // 右列各子项必须装在这一行里）。
                .test_support()
                .h_flex()
                .items_stretch()
                .gap_4()
                // 快捷键 context：绑定在 app 层（Ctrl+Enter 保存 / Ctrl+T 测试 / ↑↓ 切换条目）。
                // 焦点在输入框内时，Input 处理键后 `Enter` 会 propagate 到此兜底。
                .key_context("connection-dialog")
                .on_action({
                    // Ctrl+Enter 的语义随态走：新建态 = 暂存一条（继续填下一条），
                    // 编辑态 = 直接应用这一条（编辑态没有草稿可暂存）。
                    let do_stage = do_stage.clone();
                    let do_commit = do_batch_commit.clone();
                    let editing_for_key = editing_id.clone();
                    move |_: &SaveConnection, window, app| {
                        if editing_for_key.borrow().is_some() {
                            do_commit(window, app);
                        } else {
                            do_stage(window, app);
                        }
                    }
                })
                .on_action({
                    let do_test = do_test.clone();
                    move |_: &TestConnection, window, app| {
                        do_test(window, app);
                    }
                })
                .on_action({
                    let state = state.clone();
                    let shared = shared.clone();
                    move |_: &DraftPrev, window, app| {
                        let cur = state.draft_cursor.get();
                        if cur > 0 {
                            state.staging_select(cur - 1, window, app);
                            shared.dialog_redraw(app);
                        }
                    }
                })
                .on_action({
                    let state = state.clone();
                    let shared = shared.clone();
                    move |_: &DraftNext, window, app| {
                        let cur = state.draft_cursor.get();
                        let len = state.drafts.borrow().len();
                        if cur + 1 < len {
                            state.staging_select(cur + 1, window, app);
                            shared.dialog_redraw(app);
                        }
                    }
                })
                // 单行 Input 在 Enter 时不拦截而是 emit + propagate（gpui-base 行为）：
                // 此处只接管 secondary（Ctrl+Enter）作保存，普通 Enter 不处理。
                .on_action({
                    let do_stage = do_stage.clone();
                    let do_commit = do_batch_commit.clone();
                    let editing_for_enter = editing_id.clone();
                    let driver_filter = driver_filter.clone();
                    let types_for_key = types_list.clone();
                    let drivers_for_key = drivers_list.clone();
                    let state_for_key = state.clone();
                    let entity_for_key = entity.clone();
                    let shared_for_key = shared.clone();
                    move |action: &InputEnter, window, app| {
                        if action.secondary {
                            // 与 Ctrl+Enter 同一口径：新建态暂存、编辑态应用。
                            if editing_for_enter.borrow().is_some() {
                                do_commit(window, app);
                            } else {
                                do_stage(window, app);
                            }
                            return;
                        }
                        // 搜索框里回车 = 选中第一个匹配的类型：
                        // 类型树行是自绘可点行（Tab 到不了），这是**键盘可达的选型路径**。
                        // 只在焦点确实在搜索框时生效（Input 的 Enter 会冒泡到本容器，
                        // 其它输入框里的回车不该改选型）。
                        let filter_presentation = driver_filter.read(app).presentation();
                        if !filter_presentation.focus_handle().is_focused(window) {
                            return;
                        }
                        let filter = driver_filter.read(app).value().to_string();
                        let types = types_for_key.borrow().clone();
                        let drivers = drivers_for_key.borrow().clone();
                        if let Some(type_id) = first_selectable_type(&types, &drivers, &filter) {
                            // `select_type` 自带「无可用驱动不切换 + 结果行给原因」的守卫。
                            state_for_key.select_type(&type_id, window, app);
                            entity_for_key.update(app, |_, cx| cx.notify());
                            shared_for_key.dialog_redraw(app);
                        }
                    }
                });

            // 两列行的高度：dialog 模式钉死行高（切 Tab / 增删草稿不改变面板高度），
            // 窗口模式吃 `flex_1` 铺满。行高 = `dialog_row_height(...)`（设计基准之外
            // 再按窗口可用高度夹一层，矮窗口不把 footer 顶出屏幕）。
            body = if fill {
                body.flex_1().min_h_0()
            } else {
                body.h(row_h).min_h(row_h).max_h(row_h)
            };

            // 两列行里再分一刀：左列是**可拖动侧栏**（`ResizablePanel`），右列吃剩余宽度。
            //
            // 分隔条完全交给 `h_resizable`：拖拽带、指针形状（`cursor_col_resize`）、
            // 静止时的 1px 线、悬停 / 拖动时那条伸缩的胶囊，都是组件画的
            // （`component::resizable` 的 `resize_handle_appearance`），没有一处手写鼠标事件。
            //
            // 宽度状态挂在窗口的 keyed state 上：同一窗口里关掉再开对话框，仍记得用户拖到的宽度。
            // 拖动范围见 `side_panel_width_range`（下限 8rem、上限 = 两列行宽的 2/5），
            // 上限取**实测行宽**而不是写死像素，窄窗口下不会出现「侧栏吃掉一半」。
            let side_range =
                side_panel_width_range(theme.font_size, split_state.read(cx).container_size());
            let side_width = theme.font_size * crate::ui::DIALOG_SIDEBAR_WIDTH;

            // 右列：Header + （页签壳）Tab 条 定高，内容区 `flex_1` 吃剩余高度
            // + 结果行固定行高——三者加起来恰好等于行高，底部不会被裁。
            //
            // `min_h_0` 是关键：flex 子项的 `min-height: auto` 默认是
            // **内容最小高**，不给 0 的话长内容（常规 Tab 约 800px）会把列
            // 撞得比行高还高，`flex_1` 也就压不住内容区（实测：Tab 0 = 801px）。
            let mut right_col = div()
                .v_flex()
                .flex_1()
                .h_full()
                .min_h_0()
                .min_w(rems(0.))
                .gap_2()
                .child(header_ui);
            // 编辑态没有 Tab 条（导航在左树）：不给 `None` 占位，右列顶部直接是 Header。
            if let Some(bar) = tab_bar {
                right_col = right_col.child(bar);
            }
            let right_col = right_col.child(tab_body).child(
                div()
                    .id("conn-result-row")
                    // 测试快照：结果行是右列的**最后一个固定高度块**——
                    // 它的底边是否超出 `conn-body-row` 底边，就是“右列溢出 / 被裁”
                    // 的直接判据（旧实现这里超出 168px）。
                    .test_support()
                    .flex_shrink_0()
                    .px(rems(GAP_LG))
                    .child(result_ui),
            );

            // 左列两种壳：
            // - 新建态 = 可拖动侧栏（类型树 + 暂存列表），分隔条与拖拽全交给 `h_resizable`；
            // - 编辑态 = 固定宽度导航树（`DIALOG_NAV_WIDTH`），不参与拖动——树只有一行行页面名，
            //   宽度不需要用户调；拖动句柄留着反而会和"整块导航"的直觉冲突。
            let body = match shell {
                DialogShell::LeftTree => body.child(
                    div()
                        .h_flex()
                        .items_stretch()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("conn-nav-tree")
                                // 测试锚点：`debug_bounds` 只认 `debug_selector`（`id` 到不了观测里）。
                                // 编辑态有它、新建态没有——这是「换壳生效」的结构判据。
                                .debug_selector(|| "conn-nav-tree".to_string())
                                .test_support()
                                .flex_shrink_0()
                                .w(theme.font_size * crate::ui::DIALOG_NAV_WIDTH)
                                .h_full()
                                .min_h_0()
                                .py_2()
                                .px_1()
                                // 与右列同一底色语汇（右列是 `muted`），分隔线只留 1px 边框。
                                .border_r_1()
                                .border_color(theme.colors.border)
                                .when_some(nav_list.as_ref(), |d, list| {
                                    d.child(List::new(list).w_full())
                                }),
                        )
                        .child(right_col),
                ),
                DialogShell::Tabs => body.child(
                    h_resizable("conn-body-split")
                        // 左列 `fixed()`：窗口 / 对话框变宽变窄时保持用户拖到的宽度，差值由右列吸收；
                        // 不然拖宽之后一改窗口大小，比例会被重新摊回默认值。
                        .with_state(&split_state)
                        .child(
                            resizable_panel()
                                .size(side_width)
                                .size_range(side_range)
                                .fixed()
                                .child(side_panel),
                        )
                        .child(resizable_panel().child(right_col)),
                ),
            };

            PanelView {
                body: body.into_any_element(),
                footer: footer_ui.into_any_element(),
                width_rem: dialog_w.0,
                title: title.to_string(),
            }
        }
    }
}
