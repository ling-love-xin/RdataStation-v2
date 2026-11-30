use super::*;
use shared::i18n::{tr, tr_dyn};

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

    /// 认证档案「凭据引用器」确认订阅（用户 2026-11-30）。
    ///
    /// 引用器自己只记选中 id；落库 / 只读判定都读 `auth_ref`（名称）。所以确认时把
    /// **档案名**写回 `auth_ref`，选「不使用档案」（值 = 空串）则清空选择。
    /// 与其它下拉订阅同一约定：由宿主入口建立并持有句柄。
    pub fn subscribe_auth_ref_confirm(
        self: &Rc<Self>,
        shared: &Rc<dyn ConnectionDialogHost>,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> Subscription {
        let state = Rc::clone(self);
        let shared_sel = shared.clone();
        cx.subscribe_in(
            &self.auth_picker,
            window,
            move |_editor, _picker, event: &ComboboxEvent<RefEntries>, window, cx| {
                let ComboboxEvent::Confirm(values) = event else {
                    return;
                };
                let id = values.first().cloned().unwrap_or_default();
                let name = if id.is_empty() {
                    None
                } else {
                    state
                        .auth_list
                        .borrow()
                        .iter()
                        .find(|a| a.id == id)
                        .and_then(|a| a.name.clone())
                };
                // 清空时同步把引用器自身的选中态收掉（否则触发器仍显示上一行名称）。
                if name.is_none() {
                    let picker = state.auth_picker.clone();
                    picker.update(cx, |s, cx| s.clear_selection(cx));
                }
                set_select_value(&state.auth_ref, name.as_deref().unwrap_or(""), window, cx);
                shared_sel.dialog_redraw(cx);
            },
        )
    }

    /// 网络档案「引用器」确认订阅（与 `subscribe_auth_ref_confirm` 同构）。
    ///
    /// 数据载体仍是 `network_ref`（存档案**名**，保存 / 回读 / 路径预览都读它）；
    /// 选「不引用（直连）」（值 = 空串）则清空引用。
    pub fn subscribe_network_ref_confirm(
        self: &Rc<Self>,
        shared: &Rc<dyn ConnectionDialogHost>,
        window: &mut Window,
        cx: &mut Context<H>,
    ) -> Subscription {
        let state = Rc::clone(self);
        let shared_sel = shared.clone();
        cx.subscribe_in(
            &self.network_picker,
            window,
            move |_editor, _picker, event: &ComboboxEvent<RefEntries>, window, cx| {
                let ComboboxEvent::Confirm(values) = event else {
                    return;
                };
                let id = values.first().cloned().unwrap_or_default();
                let name = if id.is_empty() {
                    None
                } else {
                    state
                        .network_list
                        .borrow()
                        .iter()
                        .find(|n| n.id == id)
                        .and_then(|n| n.name.clone())
                };
                if name.is_none() {
                    let picker = state.network_picker.clone();
                    picker.update(cx, |s, cx| s.clear_selection(cx));
                }
                set_select_value(&state.network_ref, name.as_deref().unwrap_or(""), window, cx);
                // 引用变了 → 出口路径跟着重算（解析在状态里，render 只读缓存）。
                state.refresh_network_route(cx);
                shared_sel.dialog_redraw(cx);
            },
        )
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
                let _ = entity.update(cx, |_, cx| cx.notify());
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
        if let Some(root) = session_root {
            if self.project_path.read(cx).value().trim().is_empty() {
                self.project_path
                    .update(cx, |s, cx| s.set_value(root, window, cx));
            }
        }
        let state = Rc::clone(self);
        let shared_for_build = shared.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            let panel = state.panel_ui(
                entity.clone(),
                shared_for_build.clone(),
                false,
                window,
                cx,
            );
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
            if self.project_path.read(cx).value().trim().is_empty() {
                if let Some(p) = shared.current_project() {
                    let root = p.root.to_string_lossy().to_string();
                    self.project_path
                        .update(cx, |s, cx| s.set_value(root, window, cx));
                }
            }
            // 项目根已预填时同步项目栏显示（编辑回读路径优先于会话默认值）。
            let prefilled = self.project_path.read(cx).value().to_string();
            self.sync_project_selection(&prefilled, window, cx);
            // 作用域 = 全局：项目不参与落库 → 清空下拉选中值，控件显示「全局」占位。
            let scope_now = scope_label_or_default(&self.scope.read(cx).selected_value().map(|v| v.to_string()).unwrap_or_default());
            if !scope_from_label(&scope_now).includes_project() {
                self.project_sel.update(cx, |s, cx| s.set_selected_index(None, window, cx));
            }
            // 拉取一次元数据（认证/网络/环境引用选项 + 类型 / 驱动目录）。
            self.refresh_meta(window, cx);
            // 目录就绪后重放编辑回读的驱动定位：`load_for_edit` 早于本帧执行，
            // 那时按驱动反查不到类型（见 `pending_driver_value` 字段文档）。
            self.replay_pending_driver_locator(window, cx);
            // 暂存列表：首次打开时恢复上次会话的草稿（关栏不丢失，跨会话延续）。
            self.staging_restore(window, cx);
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
            if includes_project {
                if let Some(label) = project_sel.read(cx).selected_value().cloned() {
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
                    if st.delegate_mut().sync(
                        &drafts_now,
                        cursor_now,
                        &live_fp.0,
                        &live_fp.1,
                    ) {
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
                            let defaults =
                                driver_property_defaults(d.driver_properties.as_deref());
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
                    .unwrap_or_else(|| address_placeholder(current_driver.as_ref(), &selected_type_id))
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
                        let (h, p, d) = crate::services::data_source_service::parse_url_host_port_db(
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
                        let (h, p, d) = crate::services::data_source_service::parse_url_host_port_db(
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

            let theme = cx.theme();

            // ---- Tab 条（gpui-component `TabBar::underline`，决策 #84）----
            // 呈现在收敛后的三页（无网络型 → 两页）：常规 / 网络 / 高级（#110）。
            // 「可见下标 ⇄ 内部索引」仍需映射：文件型藏起「网络」；2 / 3 已并入 4。
            let tab_defs: Vec<(&'static str, usize)> = dialog_tab_defs(is_file_db);
            let tab_ix_now = normalize_tab_index(active_tab.get(), is_file_db);
            let tab_selected = visible_tab_index(&tab_defs, tab_ix_now);
            let tab_bar = div()
                .border_b_1()
                .border_color(theme.colors.border)
                .child(
                    TabBar::new("conn-tabs")
                        .underline()
                        .with_size(Size::Small)
                        .selected_index(tab_selected)
                        // 标题（常规/网络/高级）本身只有两个字，`underline` 变体左右的
                        // inner padding 是 0，标签之间只剩 TabBar 的 12px 间隔 → 显得挤。
                        // 每个页签自己补 12px 左右内距（下划线随之变宽），不改组件实现。
                        .children(
                            tab_defs
                                .iter()
                                .map(|(label, _)| Tab::new().label(*label).px(rems(GAP_LG))),
                        )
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
                );

            // ---- 单列分组大纲：共用的分组构造器（常规与高级 Tab 同一套排版）----
            // 分组标题行 = 折叠手柄；折叠态存 `collapsed_sections`（纯 UI 偏好）。
            let make_section = {
                let state = state.clone();
                let entity = entity.clone();
                move |id: &'static str, icon: Icon, color: Hsla, title: &str, body: Div| -> Div {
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

            // ---- 各 Tab 内容 ----
            // 能力面板：原本是独立 Tab「能力」（只读矩阵）。
            // 收敛后挂在「高级」页尾——普通用户不必先读懂能力清单才敢保存连接。
            let capability_panel = {
                let source_text = current_driver
                    .as_ref()
                    .map(|d| driver_source_text(state.driver_source(&d.id).as_ref()));
                capability_panel_ui(&derived, current_driver.as_ref(), source_text, theme)
            };
            // 驱动属性面板（同上）：key-value 动态增删 + 每行「去向」标注。
            let driver_props_panel = driver_props_panel_ui(
                &props,
                &prop_key,
                &prop_val,
                &result,
                &entity,
                current_driver.as_ref(),
                theme,
            );
            let tab_content = match tab_ix_now {
                1 => network_tab_ui(&state, &shared, theme, &make_section, cx),
                4 => advanced_tab_ui(
                    AdvancedTab {
                        env: &env,
                        env_list: &env_list,
                        env_policies: &env_policies,
                        overrides: &sec_overrides,
                        show_system_objects: &show_system_objects,
                        cache_path: &cache_path,
                        state: &state,
                        entity: &entity,
                        shared: &shared,
                        form_disabled,
                        driver_props_panel,
                        capability_panel,
                        theme,
                        make_section: &make_section,
                    },
                    cx,
                ),
                _ => general_tab_ui(
                    GeneralTab {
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
                    },
                    cx,
                ),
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

            // ---- Header（对齐原型 §2）：名称 + 驱动类型 + 作用域 / 备注 / URI / 提示行 ----
            // 整块已抽成 `header_ui`（参数见 `Header`）：三行布局、项目栏、作用域分段、类型徽标都在里面。
            // 这里只留「最小可保存集」判据需要的两个前置事实：
            // 作用域「仅项目」（默认）却没有项目根 → 落库目标不存在，保存前要说清楚。
            let needs_project = matches!(scope_from_label(&scope_sel), ConnectionScope::Project);
            let has_project = !project_path.read(cx).value().trim().is_empty();
            // 作用域分段 / 项目栏 / 类型徽标 / 三行布局都在 `header_ui` 里（见文件尾 `Header`）。

            // ---- 最小可保存集（B2）：缺口提示 ----
            // 判据与 `ClonedDialogState::collect` 完全一致（类型/驱动 → 项目 → 名称 → 地址）：
            // 点击时按**当前缺口**给理由（不再是笼统的「请填写名称、驱动与连接 URL」），
            // 被拦下一次后把缺口字段的标签染 danger 色（只换颜色，不动 Header 行高）。
            let name_now = name.read(cx).value().to_string();
            let url_now = url.read(cx).value().to_string();
            let driver_is_empty = driver_now.trim().is_empty();
            let blocker: Option<&'static str> = save_blocker(
                type_badge_now.is_some(),
                &driver_now,
                &name_now,
                &url_now,
                is_file_db,
                needs_project,
                has_project,
            );
            let hint_on = blocked_hint.get();
            let missing_name = hint_on && name_now.trim().is_empty();
            let missing_driver = hint_on && driver_is_empty;

            // Header（两行固定布局，用户 2026-11-30 口径）：整块由 `header_ui` 组装。
            // ① 名称（右缀备注弹层）+ 类型徽标 + 作用域分段；② 驱动类型 + 项目 / 分组 / 标签。
            // 地址不再进 Header（唯一的编辑位在「常规 → 连接设置」）。
            let header_ui = header_ui(
                Header {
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
            );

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
                    name.clone(), url.clone(), user.clone(), pass.clone(), driver.clone(),
                    remark.clone(), auth_method.clone(), auth_ref.clone(), network_ref.clone(), env.clone(),
                    auth_list.clone(), network_list.clone(), env_list.clone(),
                    save_credentials.clone(), show_system_objects.clone(),
                    show_all_databases.clone(), oracle_naming.clone(), ssl_enabled.clone(),
                    cache_path.clone(), props.clone(),
                    scope.clone(), ssl_mode.clone(), ssl_ca.clone(),
                    ssl_cert.clone(), ssl_key.clone(), sec_overrides.clone(),
                    drivers_list.clone(), selected_type.clone(), tags_input.clone(),
                );
                let run_test = run_test.clone();
                let entity = entity.clone();
                let project_path = project_path.clone();
                let busy = busy.clone();
                let blocked_hint = blocked_hint.clone();
                let shared = shared.clone();
                // 地址字段（唯一来源）：回调里 collect 需要它们；与 name/url 同样先 clone 再 move。
                let host_for_collect = host_input.clone();
                let port_for_collect = port_input.clone();
                let db_for_collect = db_input.clone();
                Rc::new(move |window, app| {
                    // 在途：忽略重复触发（按钮已置灰，快捷键也会走到这儿）。
                    if busy.get() != BusyOp::None {
                        return;
                    }
                    let driver_now = driver
                        .read(app)
                        .selected_value()
                        .cloned()
                        .unwrap_or_default();
                    let url_now = url.read(app).value().to_string();
                    tracing::info!(
                        driver = %driver_now,
                        url = %url_now,
                        "【探针】连接对话框「测试连接」on_click 触发"
                    );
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
                        blocked_hint.set(true);
                        set_result_ok(
                            &result,
                            false,
                            blocker.unwrap_or(tr("请填写名称、驱动与连接 URL")),
                        );
                        entity.update(app, |_, cx| cx.notify());
                        return;
                    };
                    let project_root = {
                        let v = project_path.read(app).value().to_string();
                        let v = v.trim();
                        if v.is_empty() { None } else { Some(v.to_string()) }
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
                    let editing = editing_id.borrow().is_some();
                    tracing::info!(
                        editing = editing,
                        "【探针】连接对话框「保存」(Ctrl+Enter 暂存草稿) on_click 触发"
                    );
                    // 编辑模式：修改不落草稿箱（已保存连接从导航栏编辑），「保存并退出」时统一 update。
                    if editing_id.borrow().is_some() {
                        set_result(
                            &result,
                            ResultLevel::Info,
                            tr("编辑中的修改将在「保存并退出」时提交"),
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
                        format!("已暂存「{label}」，并新建空草稿（可继续填写下一条；保存并退出时统一提交）"),
                    );
                    shared.dialog_redraw(app);
                    entity.update(app, |_, cx| cx.notify());
                })
            };

            // 「保存并退出」＝批量提交暂存栏全部 + 清空草稿箱 + 关闭。
            let do_batch_commit: Rc<dyn Fn(&mut Window, &mut App)> = {
                let dialog = Rc::clone(&state);
                let state = ConnectionDialogState::<H>::cloned_state(
                    name.clone(), url.clone(), user.clone(), pass.clone(), driver.clone(),
                    remark.clone(), auth_method.clone(), auth_ref.clone(), network_ref.clone(), env.clone(),
                    auth_list.clone(), network_list.clone(), env_list.clone(),
                    save_credentials.clone(), show_system_objects.clone(),
                    show_all_databases.clone(), oracle_naming.clone(), ssl_enabled.clone(),
                    cache_path.clone(), props.clone(),
                    scope.clone(), ssl_mode.clone(), ssl_ca.clone(),
                    ssl_cert.clone(), ssl_key.clone(), sec_overrides.clone(),
                    drivers_list.clone(), selected_type.clone(), tags_input.clone(),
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
                    tracing::info!(
                        "【探针】连接对话框「保存并退出」(批量提交暂存) on_click 触发"
                    );
                    // 1) 收集待提交条目：编辑中的连接（表单实时 collect）＋ 草稿箱全部条目。
                    let mut pending: Vec<(
                        Option<usize>,   // 草稿箱下标（编辑条目为 None，不在草稿箱）
                        Option<String>,  // saved_id（Some = update；None = save）
                        DataSourceSaveInput,
                        Option<String>,  // 落库目标项目路径（编辑条目用表单，草稿用各自快照）
                        Vec<String>,     // 分组 id
                    )> = Vec::new();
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
                            blocked_hint.set(true);
                            set_result_ok(
                                &result,
                                false,
                                blocker.unwrap_or(tr("请填写名称、驱动与连接 URL")),
                            );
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
                        pending.push((None, Some(cid.clone()), input, pp, groups));
                    }
                    // 当前表单写回草稿（新建模式：光标位草稿持有最新值，参与批量提交）。
                    dialog.staging_flush(app);
                    let mut incomplete: Option<(String, String)> = None;
                    {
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
                        set_result_ok(
                            &result,
                            false,
                            tr("暂存列表为空：先填写连接信息并点「保存」暂存"),
                        );
                        entity.update(app, |_, cx| cx.notify());
                        return;
                    }
                    let total = pending.len();
                    // 列表刷新用**当前会话项目根**（保存落点由各条目 project_path 决定，可不同）。
                    let session_root = shared.current_project()
                        .map(|p| p.root.clone());
                    busy.set(BusyOp::Save);
                    set_result(&result, ResultLevel::Info, format!("保存并退出：提交 {total} 条…"));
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
                    let (busy_c, result_c, shared_c, dialog_c) =
                        (busy.clone(), result.clone(), shared.clone(), dialog.clone());
                    entity.update(app, |_, cx| {
                        cx.spawn_in(window, async move |editor, cx| {
                            let outcome = work.await;
                            cx.update(|window, app| {
                                busy_c.set(BusyOp::None);
                                if let Some((_idx, err)) = &outcome.fail {
                                    // 已成功的条目从草稿箱移除；失败及后续条目保留供修正重试。
                                    dialog_c.remove_drafts_at(outcome.ok_indices, window, app);
                                    set_result_ok(
                                        &result_c,
                                        false,
                                        format!(
                                            "保存失败：{err}（已成功的条目已移出暂存，其余保留，请修正后重试）"
                                        ),
                                    );
                                } else {
                                    // 宿主副作用（连接列表 / Mock 刷新 / 状态栏提示）由宿主 trait 承载。
                                    shared_c.apply_saved_connections(
                                        outcome.items,
                                        format!("已保存 {} 条连接", outcome.total),
                                        app,
                                    );
                                    // 全成功：清空草稿箱（用户决策：提交后不留草稿）。
                                    dialog_c.staging_clear(app);
                                    let msg = if outcome.group_degrade > 0 {
                                        format!(
                                            "已保存 {} 条连接（{} 条分组未同步）",
                                            outcome.total, outcome.group_degrade
                                        )
                                    } else {
                                        format!("已保存 {} 条连接，暂存草稿箱已清空", outcome.total)
                                    };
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
            // 底部动作条（测试 / 取消 / 保存 / 保存并退出）。整块已抽成 `footer_ui`。
            let footer_ui = footer_ui(Footer {
                busy: busy_now,
                do_test: &do_test,
                do_stage: &do_stage,
                do_batch_commit: &do_batch_commit,
                state: &state,
                shared: &shared,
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
                            let do_stage = do_stage.clone();
                            move |_: &SaveConnection, window, app| {
                                do_stage(window, app);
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
                            let driver_filter = driver_filter.clone();
                            let types_for_key = types_list.clone();
                            let drivers_for_key = drivers_list.clone();
                            let state_for_key = state.clone();
                            let entity_for_key = entity.clone();
                            let shared_for_key = shared.clone();
                            move |action: &InputEnter, window, app| {
                                if action.secondary {
                                    do_stage(window, app);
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
                                if let Some(type_id) =
                                    first_selectable_type(&types, &drivers, &filter)
                                {
                                    // `select_type` 自带「无可用驱动不切换 + 结果行给原因」的守卫。
                                    state_for_key.select_type(&type_id, window, app);
                                    entity_for_key.update(app, |_, cx| cx.notify());
                                    shared_for_key.dialog_redraw(app);
                                }
                            }
                        })
                        ;

            // 两列行的高度：dialog 模式钉死行高（切 Tab / 增删草稿不改变面板高度），
            // 窗口模式吃 `flex_1` 铺满。行高 = `dialog_row_height(...)`（设计基准之外
            // 再按窗口可用高度夹一层，矮窗口不把 footer 顶出屏幕）。
            body = if fill {
                body.flex_1().min_h_0()
            } else {
                body.h(row_h).min_h(row_h).max_h(row_h)
            };

            let body = body
                        .child(side_panel)
                        .child(
                            div()
                                // 右列：Header + Tab 条定高，Tab 内容区 `flex_1` 吃剩余高度
                                // + 结果行固定行高——三者加起来恰好等于行高，底部不会被裁。
                                //
                                // `min_h_0` 是关键：flex 子项的 `min-height: auto` 默认是
                                // **内容最小高**，不给 0 的话长内容（常规 Tab 约 800px）会把列
                                // 撞得比行高还高，`flex_1` 也就压不住内容区（实测：Tab 0 = 801px）。
                                .v_flex()
                                .flex_1()
                                .h_full()
                                .min_h_0()
                                .min_w(rems(0.))
                                .gap_2()
                                .child(header_ui)
                                .child(tab_bar)
                                .child(tab_body)
                                .child(
                                    div()
                                        .id("conn-result-row")
                                        // 测试快照：结果行是右列的**最后一个固定高度块**——
                                        // 它的底边是否超出 `conn-body-row` 底边，就是“右列溢出 / 被裁”的
                                        // 直接判据（旧实现这里超出 168px）。
                                        .test_support()
                                        .flex_shrink_0()
                                        .px(rems(GAP_LG))
                                        .child(result_ui),
                                ),
                        );

            PanelView {
                body: body.into_any_element(),
                footer: footer_ui.into_any_element(),
                width_rem: dialog_w.0,
                title: title.to_string(),
            }
        }
    }
}

/// 结果行（右列末尾的固定高度块）：四级配色 + 级别图标 + 详情 / 复制。
///
/// 从 `render` 那个巨型闭包里抽出来的第一块。它只依赖四样东西：
/// - `result`：当前结果（`None` = 占位高度，保证右列底部不跳）；
/// - `expanded`：详情展开标记（跨帧保留）；
/// - `entity`：展开 / 切换时要 notify 的实体；
/// - `theme`：取色（success / warning / danger / muted）。
///
/// 抽出来的理由是可读性而非性能：改结果行时不必再穿 2.9k 行的闭包。
/// 行为与抽出前逐帧一致（`connection_dialog_ui::result_line_levels_and_detail_entry` 守）。
fn result_row_ui<H: 'static>(
    result: &Rc<RefCell<Option<ResultLine>>>,
    expanded: &Rc<Cell<bool>>,
    entity: &Entity<H>,
    theme: &Theme,
) -> AnyElement {
    let Some(line) = result.borrow().clone() else {
        return div()
            .h(rems(crate::ui::DIALOG_HINT_PLACEHOLDER_HEIGHT))
            .into_any_element();
    };
    // 级别图标：与配色双通道（色弱 / 高对比主题下颜色不一定分得出）。
    let (color, icon) = match line.level {
        ResultLevel::Success => (theme.colors.success, lucide("icons/circle-check.svg")),
        ResultLevel::Warning => (theme.colors.warning, lucide("icons/triangle-alert.svg")),
        ResultLevel::Error => (theme.colors.danger, lucide("icons/circle-x.svg")),
        ResultLevel::Info => (theme.colors.muted_foreground, lucide("icons/info.svg")),
    };
    let mut col = div().v_flex().gap_0p5().flex_1().min_w(rems(0.)).child(
        div()
            .h_flex()
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(color)
            .child(icon.size(rems(crate::ui::ICON_SIZE_SM)))
            .child(line.summary.clone()),
    );
    if result_needs_detail(&line.summary) || line.detail.is_some() {
        let is_expanded = expanded.get();
        if is_expanded {
            col = col.child(
                div()
                    .id("conn-result-detail")
                    // kit 观测：窗口用例断言「展开后正文才可见」。
                    .test_support()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .max_h(rems(6.))
                    .overflow_y_scroll()
                    .child(line.detail_text().to_string()),
            );
        }
        let toggle_expanded = expanded.clone();
        let toggle_entity = entity.clone();
        let copy_text = line.detail_text().to_string();
        col = col.child(
            div()
                .h_flex()
                .gap_2()
                .child(
                    // 详情 / 收起：语义 `Button`（ghost + primary 文案）——
                    // 不再手搓可点 div（2026-10-28 审计）。
                    Button::new("conn-result-toggle")
                        .ghost()
                        .with_size(Size::XSmall)
                        .text_color(theme.colors.primary)
                        .child(if is_expanded {
                            tr("收起")
                        } else {
                            tr("详情")
                        })
                        .on_click(move |_, _, app| {
                            toggle_expanded.set(!toggle_expanded.get());
                            toggle_entity.update(app, |_, cx| cx.notify());
                        }),
                )
                .child(
                    // 复制：语义 `Button`（ghost + primary 文案）。
                    Button::new("conn-result-copy")
                        .ghost()
                        .with_size(Size::XSmall)
                        .text_color(theme.colors.primary)
                        .child(tr("复制"))
                        .on_click(move |_, _, app| {
                            app.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                copy_text.clone(),
                            ));
                        }),
                ),
        );
    }
    col.into_any_element()
}

/// 侧栏渲染所需的十样输入。
///
/// 抽自 `render` 巨型闭包的第二块。写成参数结构体而非十个位置参数：侧栏依赖的东西多且
/// 语义各异（目录快照 / 两个列表句柄 / 过滤框 / 状态 / 宿主 / 结果行 / 实体 / 主题），
/// 位置参数读起来分不清谁是谁，也过不了 clippy 的 `too_many_arguments`。
struct SidePanel<'a, H: 'static> {
    /// 类型目录快照（当前帧的 `types` 克隆；「有几个类型没驱动」由它算）。
    types: &'a [DataSourceType],
    /// 驱动目录快照（判断某类型有没有可用驱动）。
    drivers: &'a [Driver],
    /// 类型列表句柄（尚未建好时为 `None`，此时侧栏只出标题）。
    type_list: Option<&'a Entity<ListState<TypeTreeDelegate<H>>>>,
    /// 暂存列表句柄（同款可空）。
    draft_list: Option<&'a Entity<ListState<DraftListDelegate<H>>>>,
    /// 类型搜索框（`Input` 组件自己持有焦点与光标，渲染只借用句柄）。
    filter: &'a Entity<InputState>,
    /// 对话框状态（导出 / 导入 / 添加草稿这些动作都在它身上）。
    state: &'a Rc<ConnectionDialogState<H>>,
    /// 宿主回调（「安装驱动」要跳插件管理页）。
    shared: &'a Rc<dyn ConnectionDialogHost>,
    /// 结果行（安装 / 导出 / 导入的反馈落在这里）。
    result: &'a Rc<RefCell<Option<ResultLine>>>,
    /// 要 notify 的实体（结果行换文案后重绘）。
    entity: &'a Entity<H>,
    /// 取色。
    theme: &'a Theme,
}

/// 左侧栏：**搜索框（顶） → 暂存列表 → 数据源类型**（2026-11-30 用户口径）。
///
/// 暂存区是列表（固定高度 + 内部滚动），块头动作 = 导入 / 导出 / 添加；
/// 类型区是树（吃剩余高度，分类可折叠），块头动作 = 新增驱动（有缺口时改为安装驱动）。
/// 两块**不画描边**，靠 `theme.colors.muted` 底色 + 间距区分边界，内容一直铺到右侧分隔线。
/// 折叠走 `Collapsible`，不手写 `when(!collapsed)`。
/// 几何由 `connection_render_matrix` 与 `staging_list_sits_above_type_tree` 钉住。
///
/// 注意列表的**状态同步不在这里**：它在 `render` 闭包更早的「侧栏类型列表同步」块，
/// 那里能在 `cx.theme()` 之前拿可变借用。本函数只负责摆布局与接动作。
fn side_panel_ui<H: 'static>(p: SidePanel<'_, H>) -> impl IntoElement {
    let SidePanel {
        types,
        drivers,
        type_list,
        draft_list,
        filter,
        state,
        shared,
        result,
        entity,
        theme,
    } = p;
    // 闭包要 move 走这些 Rc / 实体，先在各分支里 clone（`&Rc` 直接 clone 只会得到引用）。
    let state = Rc::clone(state);
    let shared = Rc::clone(shared);
    let result = Rc::clone(result);
    let entity = entity.clone();

    // 两块各自收在自己的区域里、可独立折叠（状态复用对话框现有的分组折叠位）。
    let staging_collapsed = state.section_collapsed("side-staging");
    let types_collapsed = state.section_collapsed("side-types");

    // 无驱动类型的出口只在类型区块头（用户 2026-11-30 口径：区内的「N 个类型暂无驱动」
    // 提示行不要显示，避免侧栏被说明性文字占位；缺口信息放按钮 tooltip）。
    let driverless_count = types
        .iter()
        .filter(|t| t.enabled && !type_has_driver(drivers, &t.id))
        .count();
    let add_driver_label: &'static str = if driverless_count > 0 {
        tr("安装驱动")
    } else {
        tr("新增驱动")
    };
    let add_driver_tooltip = if driverless_count > 0 {
        format!("{driverless_count} 个类型暂无驱动；打开插件管理页安装并启用")
    } else {
        tr("打开插件管理页：新增 / 安装驱动插件").to_string()
    };

    // ---- 区域一：暂存列表的正文（固定高度 + 内部滚动）----
    // 三向显式约束（height / min / max）而不是只给 `h()`：flex 子项的
    // 自动最小尺寸（`min-height:auto`）会按内容撑开，只有显式 min/max 能夹住。
    let staging_body = div()
        .id("conn-staging-scroll")
        // 测试快照：矩阵测试断言「条目再多高度也不增长」（固定高度 + 内部滚动）。
        .test_support()
        .w_full()
        .h(rems(STAGING_H))
        .min_h(rems(STAGING_H))
        .max_h(rems(STAGING_H))
        // 内容区用「次背景色」：块头（muted）独占一档，正文只在它下面浅一档，
        // 边界全靠底色区分，不描边（用户 2026-11-30 口径）。
        .bg(theme.colors.list_head)
        .overflow_hidden()
        .when_some(draft_list, |d, list| d.child(List::new(list)));

    let staging_header = div()
        .w_full()
        .h_flex()
        .items_center()
        .justify_between()
        // 块头整条独占底色并铺满侧栏宽（不留左右外距），和正文的次底色拉开一档。
        .px_2()
        .py_1()
        .bg(theme.colors.muted)
        .child(
            Button::new("staging-collapse")
                .ghost()
                .with_size(Size::XSmall)
                .px_0()
                .icon(if staging_collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .label(tr("暂存列表"))
                .tooltip(if staging_collapsed {
                    tr("展开暂存列表")
                } else {
                    tr("收起暂存列表")
                })
                .on_click({
                    let state = Rc::clone(&state);
                    let entity = entity.clone();
                    let shared = shared.clone();
                    move |_, _, app| {
                        state.toggle_section("side-staging");
                        let _ = entity.update(app, |_, cx| cx.notify());
                        shared.dialog_redraw(app);
                    }
                }),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_1()
                .child(
                    // 「导入模板」（#5）：读剪贴板 JSON → 校验 → 追加为草稿并选中；
                    // 密码留空（模板不含凭据），导入后提示补填。
                    Button::new("staging-import")
                        .ghost()
                        .label(tr("导入"))
                        .with_size(Size::XSmall)
                        .tooltip(tr("从剪贴板导入模板 JSON（追加为草稿，密码请补填）"))
                        .on_click({
                            let state = Rc::clone(&state);
                            let entity = entity.clone();
                            move |_, window, app| {
                                let text = app
                                    .read_from_clipboard()
                                    .and_then(|item| item.text().map(|s| s.to_string()))
                                    .unwrap_or_default();
                                match state.templates_import(&text, window, app) {
                                    Ok(count) => set_result(
                                        &state.result,
                                        ResultLevel::Success,
                                        format!("已导入 {count} 条草稿（密码请补填）"),
                                    ),
                                    Err(e) => set_result(
                                        &state.result,
                                        ResultLevel::Error,
                                        format!("导入失败：{e}"),
                                    ),
                                }
                                let _ = entity.update(app, |_, cx| cx.notify());
                            }
                        }),
                )
                .child(
                    // 「导出模板」（#5）：未保存且非空的草稿 → 模板 JSON → 剪贴板；
                    // 结果行提示条数。密码不入模板（见 `templates_export` 的过滤规则）。
                    Button::new("staging-export")
                        .ghost()
                        .label(tr("导出"))
                        .with_size(Size::XSmall)
                        .tooltip(tr("导出未保存草稿为模板 JSON（写入剪贴板）"))
                        .on_click({
                            let state = Rc::clone(&state);
                            let entity = entity.clone();
                            move |_, _, app| {
                                let count = state.templates_export_count();
                                let json = state.templates_export();
                                app.write_to_clipboard(gpui_kit::ClipboardItem::new_string(json));
                                let level = if count > 0 {
                                    ResultLevel::Success
                                } else {
                                    ResultLevel::Info
                                };
                                set_result(
                                    &state.result,
                                    level,
                                    if count > 0 {
                                        format!("已导出 {count} 条草稿为模板（剪贴板）")
                                    } else {
                                        "暂存区没有未保存的草稿可导出".to_string()
                                    },
                                );
                                let _ = entity.update(app, |_, cx| cx.notify());
                            }
                        }),
                )
                .child(
                    // 「添加草稿」：真按钮（hover / 焦点 / 键盘激活 / tooltip），
                    // 不再是一个可点的文本 div。
                    Button::new("staging-add")
                        .ghost()
                        .icon(IconName::Plus)
                        .label(tr("添加"))
                        .with_size(Size::XSmall)
                        .tooltip(tr("新增一条空草稿（连续配置多个连接）"))
                        .on_click({
                            let state = Rc::clone(&state);
                            let shared = shared.clone();
                            let entity = entity.clone();
                            move |_, window, app| {
                                state.staging_add(window, app);
                                shared.dialog_redraw(app);
                                let _ = entity.update(app, |_, cx| cx.notify());
                            }
                        }),
                ),
        );

    // ---- 区域二：数据源类型树的正文（吃剩余高度；`List` 自带虚拟滚动与空态）----
    let types_body = div()
        .flex_1()
        .min_h_0()
        .w_full()
        .v_flex()
        .bg(theme.colors.list_head)
        .child(
            div()
                .id("conn-type-list")
                // kit 观测：类型列表容器（与列表行同一批 id，供窗口用例/调试定位）。
                .test_support()
                .flex_1()
                .min_h_0()
                .w_full()
                .when_some(type_list, |d, list| d.child(List::new(list).flex_1().min_h_0())),
        );

    let types_header = div()
        .w_full()
        .h_flex()
        .items_center()
        .justify_between()
        .px_2()
        .py_1()
        .bg(theme.colors.muted)
        .child(
            Button::new("types-collapse")
                .ghost()
                .with_size(Size::XSmall)
                .px_0()
                .icon(if types_collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .label(tr("数据源类型"))
                .tooltip(if types_collapsed {
                    tr("展开数据源类型")
                } else {
                    tr("收起数据源类型")
                })
                .on_click({
                    let state = Rc::clone(&state);
                    let entity = entity.clone();
                    let shared = shared.clone();
                    move |_, _, app| {
                        state.toggle_section("side-types");
                        let _ = entity.update(app, |_, cx| cx.notify());
                        shared.dialog_redraw(app);
                    }
                }),
        )
        .child(
            // 块头动作的观测锚点随状态换 id：无缺口 = 新增驱动，有缺口 = 安装驱动。
            // （`Button` 是 RenderOnce，kit 观测不到，只能包一层带 id 的 div。）
            div()
                .id(if driverless_count > 0 {
                    "install-driver-entry"
                } else {
                    "add-driver-entry"
                })
                .test_support()
                .h_flex()
                .items_center()
                .gap_1()
                .child(
                    Button::new("add-driver")
                        .ghost()
                        .with_size(Size::XSmall)
                        .icon(IconName::Plus)
                        .label(add_driver_label)
                        .tooltip(add_driver_tooltip)
                        .on_click({
                            let shared = shared.clone();
                            let result = result.clone();
                            let entity = entity.clone();
                            move |_, window, app| {
                                if shared.show_plugin_manager(window, app) {
                                    return;
                                }
                                // 宿主没挂上回调时别让按钮“点了没反应”。
                                set_result(
                                    &result,
                                    ResultLevel::Warning,
                                    tr("插件管理页没挂上，暂时无法从这里安装驱动"),
                                );
                                let _ = entity.update(app, |_, cx| cx.notify());
                            }
                        }),
                ),
        );

    // 区域容器：块头自己一条底色、正文一条次底色，两段上下紧贴——边界只靠底色，
    // 不画描边、不留外距、也不加圆角（圆角会把通栏底色的直边切掉）。
    let region = |id: &'static str,
                  collapsed: bool,
                  header: AnyElement,
                  body: AnyElement,
                  grow: bool|
     -> AnyElement {
        let mut wrapper = div().id(id).test_support().w_full().v_flex();
        if grow {
            wrapper = wrapper.flex_1().min_h_0();
        }
        // 折叠走组件（`Collapsible`）而不是 `when(!collapsed)`：头与内容的分合由组件统一处理，
        // 收起时内容不参与布局，省掉手写的条件分支。
        let mut collapsible = Collapsible::new().open(!collapsed).child(header);
        collapsible = collapsible.content(body);
        if grow {
            collapsible = collapsible.flex_1().min_h_0();
        }
        wrapper.child(collapsible).into_any_element()
    };

    div()
        .id("conn-side-panel")
        // 测试快照：矩阵测试断言侧栏与内容区「同底」（两列等高才谈得上“布局恒定”）。
        .test_support()
        .w(rems(crate::ui::DIALOG_SIDEBAR_WIDTH))
        // 与右列同高：行高由外层两列行给定（`helpers::dialog_row_height`），两列各自填满。
        // 侧栏不自己定高——否则类型树条目数会反过来决定对话框高度；
        // `min_h_0` 让内容超出时走内部滚动，而不是把侧栏撞得比行高还高。
        .h_full()
        .min_h_0()
        .flex_shrink_0()
        .v_flex()
        // 搜索框 → 暂存区 → 数据源类型 三段紧贴（0 间隔），只用底色区分层级。
        .gap_0()
        .border_r_1()
        .border_color(theme.colors.border)
        // ---- 搜索框（置顶、通栏；只筛下方的类型树）----
        .child(
            div()
                .id("side-search")
                .test_support()
                .w_full()
                .px_2()
                .pt_2()
                .pb_2()
                .child(
                    Input::new(filter).prefix(
                        lucide("icons/search.svg")
                            .size(rems(crate::ui::ICON_SIZE_SM))
                            .text_color(theme.colors.muted_foreground),
                    ),
                ),
        )
        .child(region(
            "staging-region",
            staging_collapsed,
            staging_header.into_any_element(),
            staging_body.into_any_element(),
            false,
        ))
        .child(region(
            "types-region",
            types_collapsed,
            types_header.into_any_element(),
            types_body.into_any_element(),
            true,
        ))
}

/// 能力矩阵（只读）：清单与命中来自 `drivers.capabilities`，标签 / 运行时位 / 真机验收
/// 状态来自引擎的能力字典，UI 不另存字典。
///
/// `source_text` 由调用方算好（它要读 `driver_source`，属于状态而非纯展示）。
fn capability_panel_ui(
    derived: &DriverDerived,
    current_driver: Option<&Driver>,
    source_text: Option<String>,
    theme: &Theme,
) -> Div {
    let caps = &derived.capabilities;
    let declared_count = caps.len();
    let mut chips = div().h_flex().gap_2().flex_wrap();
    for row in capability_rows(caps) {
        // 验收标记：已真机验收的项行尾加核对，未验收的如实标注（D10 口径）。
        // 仅对**该驱动已声明**的能力标注——未声明的项不值得验收。
        let acceptance = row
            .declared
            .then_some(row.acceptance)
            .filter(|a| a.verified);
        // 功能未实现的键：直接写在标签上（测试者不该去找一个不存在的入口），
        // 也不把它画成“支持”（颜色按未声明走）。
        let label = match (&acceptance, row.not_built) {
            (Some(_), _) => format!("{} ✓", row.label),
            (None, true) => format!("{}（功能未实现）", row.label),
            (None, false) => row.label.clone(),
        };
        chips = chips.child(
            div()
                .text_xs()
                .rounded_full()
                .border_1()
                .px_3()
                .py_1()
                .border_color(if row.declared {
                    theme.colors.success
                } else {
                    theme.colors.border
                })
                .text_color(if row.declared {
                    theme.colors.success
                } else {
                    theme.colors.muted_foreground
                })
                .child(label),
        );
    }
    let hint = match current_driver {
        None => "先在左侧选择数据库类型与驱动实现".to_string(),
        Some(d) if declared_count == 0 => {
            format!("{}：{CAP_EMPTY_HINT}", driver_short_name(&d.name))
        }
        Some(d) => format!(
            "{}：drivers.capabilities 声明 {declared_count} 项 · 只读展示 · ✓ = 已真机验收",
            driver_short_name(&d.name)
        ),
    };
    // 应用级功能单独一句：它们与驱动无关，混进矩阵会被读成“该驱动不支持”
    let app_level = app_level_capabilities();
    let mut capability_tab = div()
        .v_flex()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(hint),
        )
        .children(source_text.map(|text| {
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(text)
        }))
        .child(chips);
    if !app_level.is_empty() {
        capability_tab = capability_tab.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(format!(
                    "另有应用级功能（与驱动无关，全部驱动可用）：{}",
                    app_level.join(" · ")
                )),
        );
    }
    capability_tab
}

/// 驱动属性面板：key-value 动态增删。
///
/// 每行下方标注**去向**（判决来自 `engine::driver::property_spec`）：
/// 会下发 / 当前实现会忽略 / 当前实现会报错 / 当前实现不下发。
/// 为什么要有这行：同一个键在四个客户端库上有四种命运（能力矩阵 §2.1），
/// 不标注就只能等连接失败（或静默不生效）才知道。
fn driver_props_panel_ui<H: 'static>(
    props: &Rc<RefCell<Vec<(String, String)>>>,
    prop_key: &Entity<InputState>,
    prop_val: &Entity<InputState>,
    result: &Rc<RefCell<Option<ResultLine>>>,
    entity: &Entity<H>,
    current_driver: Option<&Driver>,
    theme: &Theme,
) -> Div {
    let props_driver = current_driver.map(|d| d.id.clone()).unwrap_or_default();
    let props_ui = {
        let props_outer = props.clone();
        let props_ref = props.borrow();
        let mut rows = div().v_flex().gap_2();
        for (i, (k, v)) in props_ref.iter().enumerate() {
            let idx = i;
            let k = k.clone();
            let v = v.clone();
            let props = props_outer.clone();
            let entity = entity.clone();
            let mut row = div().v_flex().gap_1().child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().child(k.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child("="),
                    )
                    .child(div().text_xs().flex_1().child(v))
                    .child(
                        // 删除属性行：语义 `Button`（ghost + danger）——悬停 / 焦点 /
                        // 键盘 / a11y 都由组件给，不再手搓可点 div（2026-10-28 审计）。
                        Button::new(ElementId::Name(SharedString::from(format!("prop-del-{k}"))))
                            .ghost()
                            .with_size(Size::XSmall)
                            .text_color(theme.colors.danger)
                            .child(tr("删除"))
                            .on_click(move |_, _, app| {
                                props.borrow_mut().remove(idx);
                                entity.update(app, |_, cx| cx.notify());
                            }),
                    ),
            );
            if let Some((text, level)) = property_note(&props_driver, &k) {
                let color = match level {
                    PropertyNoteLevel::Info => theme.colors.muted_foreground,
                    PropertyNoteLevel::Warn => theme.colors.warning,
                    PropertyNoteLevel::Danger => theme.colors.danger,
                };
                let note_id = ElementId::Name(SharedString::from(format!("conn-prop-note-{k}")));
                row = row.child(
                    div()
                        .id(note_id)
                        // kit 观测：窗口用例按 id 取快照（可见性 + 几何）。
                        .test_support()
                        .text_xs()
                        .text_color(color)
                        .child(text),
                );
            }
            rows = rows.child(row);
        }
        rows
    };
    let add_prop = div()
        .h_flex()
        .items_center()
        .gap_2()
        .child(Input::new(prop_key))
        .child(Input::new(prop_val))
        .child(
            Button::new("add-prop")
                .secondary()
                .label(tr("添加"))
                .on_click({
                    let props = props.clone();
                    let entity = entity.clone();
                    let prop_key = prop_key.clone();
                    let prop_val = prop_val.clone();
                    let result = result.clone();
                    let prop_driver = props_driver.clone();
                    move |_, window, app| {
                        let k = prop_key.read(app).value().to_string();
                        let v = prop_val.read(app).value().to_string();
                        if k.trim().is_empty() {
                            set_result_ok(&result, false, tr("属性 key 不能为空"));
                            entity.update(app, |_, cx| cx.notify());
                            return;
                        }
                        let mut p = props.borrow_mut();
                        if let Some(e) = p.iter_mut().find(|(ek, _)| ek == &k) {
                            e.1 = v;
                        } else {
                            p.push((k.trim().to_string(), v));
                        }
                        drop(p);
                        prop_key.update(app, |s, cx| s.set_value("", window, cx));
                        prop_val.update(app, |s, cx| s.set_value("", window, cx));
                        // 立即把「去向」告诉用户（不等连接失败才发现）：
                        // 忽略 / 不下发 → 警告，会报错 → 错误；直接下发才报成功。
                        match property_note(&prop_driver, &k) {
                            Some((text, PropertyNoteLevel::Danger)) => {
                                set_result(&result, ResultLevel::Error, text)
                            }
                            Some((text, PropertyNoteLevel::Warn)) => {
                                set_result(&result, ResultLevel::Warning, text)
                            }
                            _ => set_result_ok(&result, true, tr("驱动属性已更新")),
                        }
                        entity.update(app, |_, cx| cx.notify());
                    }
                }),
        );
    // 常用键提示：来自驱动属性规格的**标签子集**（`property_spec::known_keys`），
    // 解释这个驱动能配什么；写「常用」而不是「可用」——完整清单比这长。
    let known = engine::driver::driver_property_keys(&props_driver);
    let known_hint = known.first().map(|_| {
        let list = known
            .iter()
            .take(8)
            .map(|k| format!("{}（{}）", k.key, tr(k.label)))
            .collect::<Vec<_>>()
            .join(" · ");
        format!("该驱动常用键：{list}")
    });
    let mut tab = div()
        .v_flex()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(
                    "driver_properties · key-value（随连接落库，覆盖驱动默认；\
                     默认值取驱动声明，每行下方标注会怎么下发）",
                ),
        )
        .child(props_ui)
        .child(add_prop);
    if let Some(hint) = known_hint {
        tab = tab.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(hint),
        );
    }
    tab
}

/// 底部动作条所需输入。
///
/// 三个动作回调都是 `Rc<dyn Fn>`（按钮与快捷键共用同一份闭包），这里只借用、不持有。
struct Footer<'a, H: 'static> {
    /// 在途操作：按钮的 loading / 置灰判据。
    busy: BusyOp,
    /// 测试连接。
    do_test: &'a Rc<dyn Fn(&mut Window, &mut App)>,
    /// 保存（仅暂存草稿箱）。
    do_stage: &'a Rc<dyn Fn(&mut Window, &mut App)>,
    /// 保存并退出（批量提交暂存栏）。
    do_batch_commit: &'a Rc<dyn Fn(&mut Window, &mut App)>,
    /// 取消时要写回草稿。
    state: &'a Rc<ConnectionDialogState<H>>,
    /// 取消后要请宿主重绘（层才会从元素树移除）。
    shared: &'a Rc<dyn ConnectionDialogHost>,
}

/// 底部动作条：测试连接 · 取消 / 保存 / 保存并退出。
///
/// 动作本身不在这里实现——`do_test` / `do_stage` / `do_batch_commit` 由调用方构建并传入，
/// 本函数只负责按钮语义（loading / disabled / tooltip + 快捷键提示）与排列。
fn footer_ui<H: 'static>(p: Footer<'_, H>) -> Div {
    let Footer {
        busy,
        do_test,
        do_stage,
        do_batch_commit,
        state,
        shared,
    } = p;
    let do_test = Rc::clone(do_test);
    let do_stage = Rc::clone(do_stage);
    let do_batch_commit = Rc::clone(do_batch_commit);
    let state = Rc::clone(state);
    let shared = Rc::clone(shared);

    div()
        .h_flex()
        .justify_between()
        .items_center()
        .gap_2()
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("test-connection")
                        .secondary()
                        .label(tr("测试连接"))
                        .loading(busy == BusyOp::Test)
                        .disabled(busy != BusyOp::None)
                        .tooltip_with_action(
                            tr("测试连接（不改动已保存的配置）"),
                            &TestConnection,
                            Some("connection-dialog"),
                        )
                        .on_click({
                            let do_test = do_test.clone();
                            move |_, window, app| {
                                do_test(window, app);
                            }
                        }),
                )
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("cancel-connection")
                        .label(tr("取消"))
                        .tooltip(tr("关闭对话框（Esc）：草稿会保留"))
                        .on_click({
                            let shared = shared.clone();
                            let state = state.clone();
                            move |_, window, app| {
                                // 关闭前写回当前草稿（暂存列表不丢失，原型设计 §2.2 规则 5）
                                state.staging_flush(app);
                                window.close_dialog(app);
                                // 宿主重绘：层才会从元素树移除（Root 的 notify 到不了子视图）
                                shared.dialog_redraw(app);
                            }
                        }),
                )
                .child(
                    Button::new("save-connection")
                        .primary()
                        .icon(lucide("icons/save.svg"))
                        .label(tr("保存"))
                        .loading(busy == BusyOp::Save)
                        .disabled(busy != BusyOp::None)
                        .tooltip_with_action(
                            tr("保存（仅暂存草稿箱，不写入数据库；保存并退出时统一提交）"),
                            &SaveConnection,
                            Some("connection-dialog"),
                        )
                        .on_click({
                            let do_stage = do_stage.clone();
                            move |_, window, app| {
                                do_stage(window, app);
                            }
                        }),
                )
                .child(
                    Button::new("save-close-connection")
                        .label(tr("保存并退出"))
                        .disabled(busy != BusyOp::None)
                        .tooltip(tr("批量提交暂存栏全部条目到数据库并清空草稿箱，然后关闭"))
                        .on_click({
                            let do_batch_commit = do_batch_commit.clone();
                            move |_, window, app| {
                                do_batch_commit(window, app);
                            }
                        }),
                ),
        )
}

/// 网络页：出口路径（只读）→ 网络档案（引用 + 摘要）→ TLS 归属（一行）。
///
/// 版式依据 2026-11-30 用户确认的文字稿：本页回答两件事，先「这条连接怎么走」，
/// 再「能不能换个走法」。路径来自引用档案的真实配置——**解析在状态刷新时完成**
/// （`state.network_route`），render 只读缓存，不读 JSON。
fn network_tab_ui<H: 'static>(
    state: &Rc<ConnectionDialogState<H>>,
    shared: &Rc<dyn ConnectionDialogHost>,
    theme: &Theme,
    make_section: &dyn Fn(&'static str, Icon, Hsla, &str, Div) -> Div,
    cx: &App,
) -> Div {
    let shared_click = Rc::clone(shared);
    let selected_name = state.network_ref.read(cx).selected_value().cloned();
    let route = state.network_route.borrow().clone();

    // ---- 路径节点（横向一排：本机 → 每跳 → 目标；宽度不够时横向滚动） ----
    //
    // 竖向堆叠虽然每跳都能占满宽度，但「一条链路」在视觉上会被拆成上下两截，
    // 读起来像多个并列方案而不是一次经过。横向排列与拓扑本身同构，箭头也不再需要 ↓。
    let endpoint = |title: &str, detail: Option<String>, accent: bool| -> Div {
        div()
            .flex_shrink_0()
            .v_flex()
            .gap_0p5()
            .px_2()
            .py_1()
            .rounded(theme.radius)
            .border_1()
            .border_color(if accent {
                theme.colors.primary
            } else {
                theme.colors.border
            })
            .child(
                div()
                    .text_xs()
                    .text_color(if accent {
                        theme.colors.primary
                    } else {
                        theme.colors.foreground
                    })
                    .child(title.to_string()),
            )
            .when_some(detail, |d, text| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(text),
                )
            })
    };
    let arrow = || {
        div()
            .flex_shrink_0()
            .px_1()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child("→")
    };
    let hop_block = |hop: &NetHopView| -> Div {
        div()
            .flex_shrink_0()
            .max_w(rems(15.))
            .v_flex()
            .gap_0p5()
            .px_2()
            .py_1()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.colors.border)
            .bg(theme.colors.popover)
            .child(
                div()
                    .flex_shrink_0()
                    .child(
                        div()
                            .px_1()
                            .rounded(theme.radius)
                            .bg(theme.colors.muted)
                            .text_xs()
                            .text_color(theme.colors.foreground)
                            .child(hop.kind),
                    ),
            )
            .child(
                div()
                    .min_w(rems(0.))
                    .text_xs()
                    .text_ellipsis()
                    .font_family(theme.mono_font_family.clone())
                    .child(hop.target.clone()),
            )
            .when(!hop.auth.is_empty(), |d| {
                d.child(
                    div()
                        .min_w(rems(0.))
                        .text_ellipsis()
                        .text_xs()
                        .text_color(theme.colors.info)
                        .child(format!("{}：{}", tr("认证"), hop.auth)),
                )
            })
    };

    // 两种「有引用但走不通」：档案配置解析失败（error）、引用的档案已不存在（route 为空）。
    // 这两种情况下把路径画成「本机 → 目标」是撒谎——那条线根本没接上。
    let route_missing = selected_name.is_some() && route.is_none();

    // 摘要句：一句话说清自己在什么拓扑里（失败态优先说为什么）。
    let summary = match route.as_ref() {
        None if route_missing => tr("引用的档案不存在：这条连接没有可用路径").to_string(),
        None => tr("直连：本机 → 目标数据库").to_string(),
        Some(r) => match r.error.as_ref() {
            Some(e) => tr_dyn(&format!("档案无法生效：{}", e)).to_string(),
            None => {
                let kinds: Vec<&str> = r
                    .hops
                    .iter()
                    .filter(|h| h.kind != "TLS")
                    .map(|h| h.kind)
                    .collect();
                if kinds.is_empty() {
                    tr("经 SSL 档案：仅加密端点，不改路由").to_string()
                } else {
                    tr_dyn(&format!("经 {} 跳：{}", kinds.len(), kinds.join(" → "))).to_string()
                }
            }
        },
    };
    let path_broken =
        route.as_ref().is_some_and(|r| r.error.is_some()) || route_missing;
    let tls_on = route.as_ref().is_some_and(|r| r.tls);

    // 一排横向节点：本机 →（跳）… → 目标。节点不压缩（长主机名靠省略号），
    // 实在放不下时换行继续横向阅读，不退回竖排。
    let mut row = div()
        .h_flex()
        .items_center()
        .gap_1()
        .flex_wrap()
        .w_full()
        .min_w(rems(0.))
        .py_1()
        .child(endpoint(tr("本机客户端"), None, false));
    if let Some(r) = route.as_ref().filter(|r| r.error.is_none()) {
        // 长链只画前 5 跳：对话框中横向一排已经很长，超出的部分交回档案。
        // 不静默吞掉，落一个「还有 N 跳」的节点说明口径。
        const MAX_HOPS_IN_PATH: usize = 5;
        for hop in r.hops.iter().take(MAX_HOPS_IN_PATH) {
            row = row.child(arrow()).child(hop_block(hop));
        }
        if r.hops.len() > MAX_HOPS_IN_PATH {
            row = row.child(arrow()).child(
                div()
                    .flex_shrink_0()
                    .px_2()
                    .py_1()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.colors.border)
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(
                        tr_dyn(&format!(
                            "还有 {} 跳",
                            r.hops.len() - MAX_HOPS_IN_PATH
                        ))
                        .to_string(),
                    ),
            );
        }
    }
    if path_broken {
        // 断点画成危险色节点：链路到此处为止，不是「直达目标」。
        row = row.child(arrow()).child(
            div()
                .flex_shrink_0()
                .v_flex()
                .gap_0p5()
                .px_2()
                .py_1()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.colors.danger)
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.danger)
                        .child(if route_missing {
                            tr("引用的档案不存在")
                        } else {
                            tr("档案无法生效")
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("链路在此中断")),
                ),
        );
    }
    row = row.child(arrow()).child(endpoint(
        tr("目标数据库"),
        if tls_on || state.ssl_enabled.get() {
            Some(tr("TLS 已启用").to_string())
        } else {
            None
        },
        true,
    ));

    let mut path_body = div()
        .v_flex()
        .gap(rems(GAP_SM))
        .w_full()
        .child(
            div()
                .text_xs()
                .text_color(if path_broken {
                    theme.colors.warning
                } else {
                    theme.colors.muted_foreground
                })
                .child(summary),
        )
        .child(row);
    if selected_name.is_some() {
        path_body = path_body.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("来自网络档案，此处只读；要改去编辑档案")),
        );
    }

    // ---- ② 网络档案：引用器 + 摘要 ----
    let digest_row = |label: &'static str, value: String| -> Div {
        div()
            .h_flex()
            .items_start()
            .gap_2()
            .child(
                div()
                    .w(rems(crate::ui::DIALOG_LABEL_COLUMN_WIDTH))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr(label)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(rems(0.))
                    .text_xs()
                    .child(value),
            )
    };
    let mut archive_body = div()
        .v_flex()
        .gap(rems(GAP_SM))
        .w_full()
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("引用档案")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(rems(0.))
                        .child(ref_picker_ui(
                            &state.network_picker,
                            "不引用（直连）",
                            false,
                            "管理网络档案",
                            {
                                let shared = shared_click.clone();
                                move |window, app| {
                                    shared.show_config_center(ManagerKind::Network, window, app);
                                }
                            },
                            "打开配置中心：新建 / 编辑网络档案（SSH / 代理 / 多跳）",
                            "搜索网络档案…",
                            "还没有匹配的网络档案：在「管理网络档案」新建后回到这里引用",
                        )),
                ),
        );
    // 档案存在（无论配置能否解析）都给「编辑此档案」：解析失败正是要去改的时候。
    let edit_archive_btn = || -> Option<Div> {
        if !matches!(
            (selected_name.as_ref(), route.as_ref()),
            (Some(_), Some(_))
        ) {
            return None;
        }
        let shared = shared_click.clone();
        let archive = selected_name.clone().unwrap_or_default();
        Some(
            div().h_flex().items_center().gap_2().child(
                Button::new("net-edit-archive")
                    .secondary()
                    .with_size(Size::XSmall)
                    .label(tr("编辑此档案"))
                    // 深链：打开配置中心并直接展开这条档案的编辑表单
                    // （宿主没接深链时退化为只切域，见 host trait 默认实现）。
                    .tooltip(tr("在配置中心打开这条档案"))
                    .on_click(move |_, window, app| {
                        shared.show_config_center_at(ManagerKind::Network, &archive, window, app);
                    }),
            ),
        )
    };
    match (selected_name.as_ref(), route.as_ref()) {
        (Some(_), Some(r)) => {
            if let Some(e) = r.error.as_ref() {
                archive_body = archive_body.child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.danger)
                        .child(
                            tr_dyn(&format!(
                                "档案配置无法解析，连接会失败：{}（请编辑档案修正）",
                                e
                            ))
                            .to_string(),
                        ),
                );
            } else {
                let auth = r
                    .hops
                    .iter()
                    .find(|h| !h.auth.is_empty())
                    .map(|h| h.auth.clone())
                    .unwrap_or_else(|| tr("—").to_string());
                archive_body = archive_body
                    .child(digest_row("类型", r.kind_label.to_string()))
                    .child(digest_row("隧道出口", r.exit_text.clone()))
                    .child(digest_row("认证来源", auth))
                    .child(digest_row("更新时间", r.updated_at.clone()));
            }
        }
        (Some(_), None) => {
            archive_body = archive_body.child(
                div()
                    .text_xs()
                    .text_color(theme.colors.danger)
                    .child(tr("引用的档案已不存在（目录里查不到）；请重新选择，或改直连")),
            );
        }
        (None, _) => {
            archive_body = archive_body.child(hint_line(
                theme,
                "未引用 = 直连；需要跳板 / 代理 / 多跳，请在「管理网络档案」新建后再回来引用。",
            ));
        }
    }
    if let Some(btn) = edit_archive_btn() {
        archive_body = archive_body.child(btn);
    }

    // ---- ③ TLS 归属（一行只读，不做第二个编辑入口） ----
    let (tls_text, tls_color) = if tls_on {
        (
            tr("TLS：由引用的网络档案启用；常规 › 连接安全 的设置在此让位"),
            theme.colors.info,
        )
    } else if state.ssl_enabled.get() {
        (
            tr("TLS：本连接内联配置（来自 常规 › 连接安全）"),
            theme.colors.info,
        )
    } else {
        (
            tr("TLS：未启用（可在 常规 › 连接安全 里配置）"),
            theme.colors.muted_foreground,
        )
    };

    div()
        .v_flex()
        .gap(rems(GAP_MD))
        .child(make_section(
            "net-path",
            lucide("icons/shield.svg"),
            theme.colors.primary,
            tr("出口路径"),
            path_body,
        ))
        .child(make_section(
            "net-archive",
            lucide("icons/folders.svg"),
            theme.colors.muted_foreground,
            tr("网络档案"),
            archive_body,
        ))
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .px_1()
                .child(lucide("icons/lock.svg"))
                .child(div().text_xs().text_color(tls_color).child(tls_text)),
        )
}

/// 高级页所需输入。
///
/// 这页依赖最多：环境下拉与目录（算策略摘要）、策略清单与覆盖键、管理器、
/// 「显示系统对象」开关、缓存路径输入、状态与实体、宿主，
/// 加上**两块预先建好的面板**与共用的分组构造器 `make_section`。
struct AdvancedTab<'a, H: 'static> {
    /// 环境下拉。
    env: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    /// 环境目录（算「X · 策略生效中」摘要）。
    env_list: &'a Rc<RefCell<Vec<Environment>>>,
    /// 当前环境的策略清单（覆盖开关按它生成）。
    env_policies: &'a Rc<RefCell<Vec<(String, String, String)>>>,
    /// 已勾选的覆盖键（存策略类型）。
    overrides: &'a Rc<RefCell<Vec<String>>>,
    /// 导航「显示系统对象」开关。
    show_system_objects: &'a Rc<Cell<bool>>,
    /// 元数据/缓存路径覆盖（留空 = 走引擎默认）。
    cache_path: &'a Entity<InputState>,
    /// 对话框状态（`set_policy_override`）。
    state: &'a Rc<ConnectionDialogState<H>>,
    /// 要 notify 的实体。
    entity: &'a Entity<H>,
    /// 宿主（打开管理器页后要重绘）。
    shared: &'a Rc<dyn ConnectionDialogHost>,
    /// 未选驱动：整页控件置灰。
    form_disabled: bool,
    /// 驱动属性面板（页首，已由调用方建好）。
    driver_props_panel: Div,
    /// 能力矩阵（页尾，只读）。
    capability_panel: Div,
    /// 取色。
    theme: &'a Theme,
    /// 共用的分组大纲构造器（折叠状态由它读写 `collapsed_sections`）。
    make_section: &'a dyn Fn(&'static str, Icon, Hsla, &str, Div) -> Div,
}

/// 高级页：驱动属性（页首）→ 环境 → 安全策略覆盖 → 元数据/缓存 → 导航 → 能力（页尾）。
///
/// 驱动属性刻意放页首：它直接决定连接能不能通，不该埋在页尾让人翻滚动条；
/// 能力清单是只读展示，放页尾——普通用户不必先读懂能力矩阵才敢保存。
///
/// `cx` 只用于读环境下拉的当前值，不做任何写回。
fn advanced_tab_ui<H: 'static>(p: AdvancedTab<'_, H>, cx: &App) -> Div {
    let AdvancedTab {
        env,
        env_list,
        env_policies,
        overrides,
        show_system_objects,
        cache_path,
        state,
        entity,
        shared,
        form_disabled,
        driver_props_panel,
        capability_panel,
        theme,
        make_section,
    } = p;
    let show_system_objects = Rc::clone(show_system_objects);
    let overrides_click = Rc::clone(overrides);
    let state_click = Rc::clone(state);
    let shared_click = Rc::clone(shared);

    // ===== 高级：环境 + 策略覆盖 + 导航 =====
    let env_summary = {
        let sel = env.read(cx).selected_value().cloned();
        if let Some(n) = sel {
            let list = env_list.borrow();
            list.iter()
                .find(|e| e.name == n.as_str())
                .map(|e| format!("{} · 策略生效中", e.name))
                .unwrap_or_else(|| format!("{n} · 策略生效中"))
        } else {
            "未选择环境（使用连接默认策略）".to_string()
        }
    };

    // 安全策略覆盖行（清单来自 `environment_policies`，键存策略类型）。
    //
    // 两列收敛（用户 2026-11-30，方案 A）：左「开关 + 名称」，右「摘要 + 状态」——
    // 旧版一行塞四段文字、默认态逐行写「默认」，扫读时找不到自己在改哪条。
    let sec_rows = {
        let keys_outer = overrides_click.clone();
        let policies = env_policies.borrow().clone();
        let keys = keys_outer.borrow().clone();
        let mut rows = div().w_full().v_flex().gap_1();
        for (p_type, label, summary) in policies.iter() {
            let on = keys.iter().any(|k| k == p_type);
            let p_type_click = p_type.clone();
            let state_click = state_click.clone();
            let entity = entity.clone();
            // 默认态不再写字，只留一个灰点——状态靠颜色区分，读起来是「开关 + 右侧标记」。
            let status = if on {
                div()
                    .px_1()
                    .rounded_md()
                    .bg(theme.colors.info.opacity(0.12))
                    .text_xs()
                    .text_color(theme.colors.info)
                    .child(tr("已覆盖"))
            } else {
                div()
                    .w(rems(0.375))
                    .h(rems(0.375))
                    .rounded_full()
                    .bg(theme.colors.muted_foreground.opacity(0.45))
            };
            rows = rows.child(
                div()
                    .w_full()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        // 策略覆盖开关：组件 `Switch`（决策 #84），尺寸与其余开关一致。
                        Switch::new(ElementId::Name(SharedString::from(format!(
                            "policy-{p_type}"
                        ))))
                        .checked(on)
                        .disabled(form_disabled)
                        .on_click({
                            let state_click = state_click.clone();
                            let p_type_click = p_type_click.clone();
                            let entity = entity.clone();
                            move |want, _window, app| {
                                state_click.set_policy_override(&p_type_click, *want);
                                entity.update(app, |_, cx| cx.notify());
                            }
                        }),
                    )
                    .child(div().text_xs().child(label.clone()))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.colors.muted_foreground)
                            .child(summary.clone()),
                    )
                    .child(status),
            );
        }
        if policies.is_empty() {
            rows = rows.child(hint_line(
                theme,
                "无可覆盖策略：先在上方选择环境（策略清单来自 environment_policies）",
            ));
        }
        rows
    };

    let mut content = div().w_full().v_flex().gap(rems(GAP_MD));

    // 卡片① 驱动属性（页首）：按驱动声明注入的参数**直接决定连接能不能通**，
    // 不该埋在页尾；标题与其它卡同一套卡片语言（不再裸加粗标题）。
    content = content.child(make_section(
        "driver-props",
        lucide("icons/sliders-horizontal.svg"),
        theme.colors.primary,
        tr("驱动属性"),
        div()
            .w_full()
            .v_flex()
            .gap(rems(GAP_SM))
            .child(hint_line(
                theme,
                "驱动声明里的键会原样注入连接串 / 驱动配置，拼错的键可能直接连不上",
            ))
            .child(driver_props_panel),
    ));

    // 卡片② 环境与策略（合并旧「环境」「安全策略」两卡）。
    // 语义本是一体：策略清单属于环境，覆盖只是本连接相对环境的偏差——
    // 拆两卡时还得靠一条提示句把关系串起来，读的人先要自己拼。
    content = content.child(make_section(
        "env",
        lucide("icons/sliders-horizontal.svg"),
        theme.colors.primary,
        tr("环境与策略"),
        div()
            .w_full()
            .v_flex()
            .gap(rems(GAP_SM))
            .child(form_row(
                theme,
                tr("环境"),
                div()
                    .h_flex()
                    .items_center()
                    .gap(rems(GAP_SM))
                    .child(
                        div()
                            .flex_1()
                            .min_w(rems(0.))
                            .child(Select::new(env).placeholder(tr("选择环境…"))),
                    )
                    .child(
                        Button::new("mgr-env")
                            .secondary()
                            .label(tr("管理环境"))
                            .on_click(move |_, window, app| {
                                shared_click.show_config_center(ManagerKind::Env, window, app);
                            }),
                    ),
            ))
            .child(hint_line(theme, &env_summary))
            .child(
                div()
                    .pt(rems(GAP_SM))
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("本连接策略覆盖（只作用于这条连接，不写回环境）")),
            )
            .child(sec_rows),
    ));

    // 卡片③ 元数据与偏好（合并旧「元数据 / 缓存」「导航」两卡）：都是次要偏好，
    // 一次给两条行，底部一条合并提示，不再每卡各顶一句长说明。
    {
        let nav_toggle = Switch::new("nav-show-system")
            .checked(show_system_objects.get())
            .disabled(form_disabled)
            .on_click({
                let show_system_objects = show_system_objects.clone();
                let entity = entity.clone();
                move |want, _window, app| {
                    show_system_objects.set(*want);
                    entity.update(app, |_, cx| cx.notify());
                }
            });
        let cache_reset = {
            let cache_path = cache_path.clone();
            let entity = entity.clone();
            Button::new("cache-reset")
                .ghost()
                .with_size(Size::XSmall)
                .label(tr("恢复默认"))
                .tooltip(tr("清空路径：交回分析引擎按默认策略分配"))
                .on_click(move |_, window, app| {
                    set_input_value(&cache_path, String::new(), window, app);
                    entity.update(app, |_, cx| cx.notify());
                })
        };
        let prefs_body = div()
            .w_full()
            .v_flex()
            .gap(rems(GAP_SM))
            .child(form_row(
                theme,
                tr("缓存路径"),
                div()
                    .w_full()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(rems(0.))
                            .child(Input::new(cache_path)),
                    )
                    .child(cache_reset),
            ))
            .child(form_row(theme, tr("显示系统对象"), nav_toggle))
            .child(hint_line(
                theme,
                "缓存留空 = 引擎默认目录；显示系统对象默认关（导航树隐藏 information_schema / pg_catalog）",
            ));
        content = content.child(make_section(
            "prefs",
            lucide("icons/database.svg"),
            theme.colors.muted_foreground,
            tr("元数据与偏好"),
            prefs_body,
        ));
    }

    // 卡片④ 能力（只读，默认折叠）：驱动未声明能力时也给一句明确说明，
    // 不是让读者对着一张空矩阵猜「是没能力还是没加载」。
    let capability_body = div()
        .w_full()
        .v_flex()
        .gap(rems(GAP_SM))
        .child(hint_line(
            theme,
            "只读：来自驱动声明的 capabilities，不是可配置项",
        ))
        .child(capability_panel);
    content = content.child(make_section(
        "capability",
        lucide("icons/info.svg"),
        theme.colors.muted_foreground,
        tr("能力（只读）"),
        capability_body,
    ));
    content
}

/// 常规页所需输入（本模块里依赖最多的一页）。
///
/// 传闻里的“一个大函数”就是它：连接设置（按驱动动态渲染）→ 数据库认证 → 连接安全
/// → 组织（标签 / 分组）。它同时吃 14 个 `Entity`（输入框与下拉）、四份目录/派生数据、
/// 六个动作端点（状态 / 实体 / 宿主 / 管理器 / 结果行 / 三个 Rc 开关），
/// 再加共用的分组构造器 `make_section`。
struct GeneralTab<'a, H: 'static> {
    /// 当前驱动 id（信息条要显示短名；空 = 未选驱动）。
    driver_value: String,
    /// 认证档案引用下拉。
    auth_ref: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    auth_method: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    /// SSL 模式下拉。
    ssl_mode: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    /// CA 证书路径。
    ssl_ca: &'a Entity<InputState>,
    /// 客户端证书路径。
    ssl_cert: &'a Entity<InputState>,
    /// 私钥路径。
    ssl_key: &'a Entity<InputState>,
    /// 用户名。
    user: &'a Entity<InputState>,
    /// 名称（首次使用引导用它判断「填写过没有」；Header 才是它的编辑位）。
    name: &'a Entity<InputState>,
    /// 密码（掩码显示，`value()` 仍是明文）。
    pass: &'a Entity<InputState>,
    /// 地址（文件型 = 库文件路径；网络型 = 派生展示的 URI）。
    url: &'a Entity<InputState>,
    /// 主机（地址唯一来源之一）。
    host_input: &'a Entity<InputState>,
    /// 端口（地址唯一来源之一）。
    port_input: &'a Entity<InputState>,
    /// 数据库名（地址唯一来源之一）。
    db_input: &'a Entity<InputState>,
    /// 驱动派生数据（表单字段标签 / 认证方法声明）。
    derived: &'a DriverDerived,
    /// 当前驱动（取 `driver_kind`）。
    current_driver: Option<&'a Driver>,
    /// 类型徽标（图标 + 名称）；`None` = 未选类型。
    type_badge: Option<(String, String)>,
    /// 文件型：只有「连接设置 + 组织」，没有网络 / SSL。
    is_file_db: bool,
    /// 未选驱动：表单整体置灰。
    form_disabled: bool,
    /// 驱动声明的连接字段（决定主机 / 端口 / 数据库三行的存在与标签）。
    form_fields: &'a [FormField],
    /// 对话框状态（选文件 / 分组勾选 / 新建分组都在它身上）。
    state: &'a Rc<ConnectionDialogState<H>>,
    /// 要 notify 的实体。
    entity: &'a Entity<H>,
    /// 宿主（管理器页要重绘）。
    shared: &'a Rc<dyn ConnectionDialogHost>,
    /// 「保存凭据」开关。
    save_credentials: &'a Rc<Cell<bool>>,
    /// 取色。
    theme: &'a Theme,
    /// 共用的分组大纲构造器。
    make_section: &'a dyn Fn(&'static str, Icon, Hsla, &str, Div) -> Div,
}

/// 常规页：单列分组大纲（顶部信息条常驻 + 四个分组，分组可折叠）。
///
/// 卡片式并排已弃用：窄宽下会换行、卡高不齐、白底白框的输入框几乎看不见。
/// 分组集合随驱动类型而变：文件型只有「连接设置 + 组织」；
/// SSL 分组还要驱动声明里含 `ssl` 才出现。
///
/// `cx` 用于读下拉与输入框当前值（认证方法 / SSL 模式 / 名称 / 地址），不做写回。
fn general_tab_ui<H: 'static>(p: GeneralTab<'_, H>, cx: &App) -> Div {
    let GeneralTab {
        driver_value,
        auth_ref,
        auth_method,
        ssl_mode,
        ssl_ca,
        ssl_cert,
        ssl_key,
        user,
        name,
        pass,
        url,
        host_input,
        port_input,
        db_input,
        derived,
        current_driver,
        type_badge,
        is_file_db,
        form_disabled,
        form_fields,
        state,
        entity,
        shared,
        save_credentials,
        theme,
        make_section,
    } = p;
    let state = Rc::clone(state);
    let shared = Rc::clone(shared);
    let save_credentials = Rc::clone(save_credentials);
    let entity = entity.clone();

    let auth_ref_selected = auth_ref.read(cx).selected_value().cloned();
    let is_auth_ref = auth_ref_selected.is_some();

    // 顶部信息条（info-banner）：类型 + 驱动实现（短名）。
    let type_label = type_badge
        .as_ref()
        .map(|(_, n)| n.clone())
        .unwrap_or_default();
    let info_text = if type_badge.is_none() {
        "未选择数据库类型 · 请在左侧选择类型后选择驱动实现".to_string()
    } else if driver_value.is_empty() {
        format!("{type_label} · 未选择驱动实现（右侧下拉）")
    } else if is_file_db {
        format!("{type_label} · {driver_value} · 文件型数据库 · 无网络与 SSL 配置")
    } else {
        // 支持的方法取自驱动声明（不写死 password / ssh_key）。
        let methods = derived.auth_types.clone();
        let methods_text = if methods.is_empty() {
            tr("驱动未声明认证方法").to_string()
        } else {
            format!("支持 {} 认证", methods.join(" / "))
        };
        format!(
            "{type_label} · {driver_value} · {} · {methods_text}",
            driver_kind_label(current_driver.map(|d| d.driver_kind.as_str()).unwrap_or(""))
        )
    };
    let info_banner = div()
        .w_full()
        .h_flex()
        .items_center()
        .gap_2()
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(theme.colors.info.opacity(0.28))
        .bg(theme.colors.info.opacity(0.08))
        .px_3()
        .py_2()
        .text_xs()
        .text_color(theme.colors.info)
        .child(
            Icon::new(IconName::Info)
                .size(rems(crate::ui::ICON_SIZE_SM))
                .text_color(theme.colors.info),
        )
        .child(info_text);

    // 驱动声明的连接字段（`drivers.config_schema`）已在入口计算（`form_fields`）。
    // 地址行标签固定为「地址 / URI」（用户明确要求），字段标签不覆盖它。
    let addr_label = address_label(is_file_db);

    // 未选类型 / 驱动：表单整体置灰不可输入（控件仍在，只改可用性）。
    // 分组① 连接设置（**按驱动动态渲染**）：
    // 文件型：地址输入 + 系统文件选择 / 新建（地址框唯一，Header 不再重复）；
    // 网络型：主机 / 端口 / 数据库为**可编辑字段，也是地址的唯一来源**；Header 的 URI 由这三项派生（只读）。
    let settings_body = if is_file_db {
        div()
            .w_full()
            .v_flex()
            .gap(rems(GAP_SM))
            .child(form_row(
                theme,
                addr_label,
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(rems(0.))
                            .child(Input::new(url).disabled(form_disabled)),
                    )
                    .child(
                        Button::new("pick-db-file")
                            .secondary()
                            .label(tr("打开文件…"))
                            .disabled(form_disabled)
                            .on_click({
                                let state = state.clone();
                                let entity = entity.clone();
                                move |_, window, app| {
                                    state.pick_db_file(false, entity.clone(), window, app);
                                }
                            }),
                    )
                    .child(
                        Button::new("new-db-file")
                            .secondary()
                            .label(tr("新建文件…"))
                            .disabled(form_disabled)
                            .on_click({
                                let state = state.clone();
                                let entity = entity.clone();
                                move |_, window, app| {
                                    state.pick_db_file(true, entity.clone(), window, app);
                                }
                            }),
                    ),
            ))
            .child(hint_line(
                theme,
                "本地文件路径；「新建文件…」创建库文件（DuckDB 立即初始化可用；SQLite 首次连接自动初始化结构）",
            ))
    } else {
        let mut body = div().w_full().v_flex().gap(rems(GAP_SM));
        let mode_now = state.conn_mode.get();
        let uri_editable = mode_now == ConnMode::Uri;

        // 行 1：连接方式（主机 / URI）。分段控件 =「主机 / URI」两个互斥编辑位；
        // 切到 URI 时把当前派生串记为「已解析」，不编辑就不会被反解析覆盖字段。
        let mode_row = {
            let mode_now = mode_now;
            let state_mode = Rc::clone(&state);
            let entity_mode = entity.clone();
            let url_mode = url.clone();
            let mode_seg = TabBar::new("conn-mode")
                .segmented()
                .with_size(Size::Small)
                .flex_shrink_0()
                .selected_index(mode_now.index())
                .children(ConnMode::LABELS.iter().map(|l| Tab::new().label(tr(*l))))
                .on_click(move |ix, _window, app| {
                    let mode = ConnMode::from_index(*ix);
                    *state_mode.uri_parsed_for.borrow_mut() = if mode == ConnMode::Uri {
                        url_mode.read(app).value().to_string()
                    } else {
                        String::new()
                    };
                    state_mode.conn_mode.set(mode);
                    entity_mode.update(app, |_, cx| cx.notify());
                });
            form_row(theme, tr("连接方式"), mode_seg)
        };

        // 行 2：URI。主机模式只读（由字段派生）；URI 模式可编辑（输入即反解析回字段）。
        let uri_row = form_row(
            theme,
            tr("URI"),
            div()
                .flex_1()
                .min_w(rems(0.))
                .child(Input::new(url).disabled(form_disabled || !uri_editable)),
        );

        // 行 3：主机 + 端口（一行两个输入框；URI 模式下由 URI 反解析、整行置灰）。
        let host_label = field_spec(form_fields, "host")
            .map(|f| f.label.clone())
            .unwrap_or_else(|| tr("主机").to_string());
        let host_port_row = div()
            .w_full()
            .h_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(rems(crate::ui::DIALOG_LABEL_COLUMN_WIDTH))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(host_label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(rems(0.))
                    .child(Input::new(&host_input).disabled(form_disabled || uri_editable)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("端口")),
            )
            .child(
                div()
                    .w(rems(6.))
                    .flex_shrink_0()
                    .child(Input::new(&port_input).disabled(form_disabled || uri_editable)),
            );

        // 行 4：数据库 + 驱动附加项（PG「显示所有数据库」/ Oracle「服务名·SID」）。
        // 附加项按驱动 `type_id` 出（`helpers::driver_extra`），值落连接 `options` JSON。
        let db_label = field_spec(form_fields, "database")
            .map(|f| f.label.clone())
            .unwrap_or_else(|| tr("数据库").to_string());
        let extras: AnyElement = match current_driver.and_then(|d| driver_extra(&d.type_id)) {
            Some(DriverExtra::ShowAllDatabases) => {
                let cell = Rc::clone(&state.show_all_databases);
                let entity_opt = entity.clone();
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .child(
                        Switch::new("opt-show-all-db")
                            .checked(cell.get())
                            .disabled(form_disabled)
                            .on_click(move |want, _window, app| {
                                cell.set(*want);
                                entity_opt.update(app, |_, cx| cx.notify());
                            }),
                    )
                    .child(
                        Label::new(tr("显示所有数据库"))
                            .text_xs()
                            .text_color(theme.colors.muted_foreground),
                    )
                    .into_any_element()
            }
            Some(DriverExtra::OracleNaming) => {
                let cell = Rc::clone(&state.oracle_naming);
                let entity_opt = entity.clone();
                let selected = match cell.get() {
                    OracleNaming::Service => 0,
                    OracleNaming::Sid => 1,
                };
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .child(
                        Label::new(tr("连接方式"))
                            .text_xs()
                            .text_color(theme.colors.muted_foreground),
                    )
                    .child(
                        TabBar::new("oracle-naming")
                            .segmented()
                            .with_size(Size::Small)
                            .selected_index(selected)
                            .children(
                                OracleNaming::LABELS.iter().map(|l| Tab::new().label(tr(*l))),
                            )
                            .on_click(move |ix, _window, app| {
                                cell.set(if *ix == 1 {
                                    OracleNaming::Sid
                                } else {
                                    OracleNaming::Service
                                });
                                entity_opt.update(app, |_, cx| cx.notify());
                            }),
                    )
                    .into_any_element()
            }
            None => div().into_any_element(),
        };
        let db_row = div()
            .w_full()
            .h_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(rems(crate::ui::DIALOG_LABEL_COLUMN_WIDTH))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(db_label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(rems(0.))
                    .child(Input::new(&db_input).disabled(form_disabled || uri_editable)),
            )
            .child(extras);

        body = body
            .child(mode_row)
            .child(uri_row)
            .child(host_port_row)
            .child(db_row);
        if form_fields.is_empty() && !form_disabled {
            body = body.child(hint_line(theme, "驱动未声明连接字段：按内置字段展示"));
        }
        body
    };

    // 卡片 2：数据库认证（用户 2026-11-30 口径 → 三行结构）。
    // 行 1：认证方式 +「管理」+ 引用显示框；行 2：用户；行 3：密码。
    // 下方行随认证方式而变：引用档案时只留说明；非密码类方法不出用户/密码。
    let auth_method_now = auth_method
        .read(cx)
        .selected_value()
        .cloned()
        .unwrap_or_default()
        .to_string();
    let driver_has_auth_types = !derived.auth_types.is_empty();
    // 「用用户名 / 密码」判定：空 = 未选（驱动默认第一个方法，历史口径按密码认证处理）。
    let auth_uses_credentials = auth_method_now.trim().is_empty()
        || auth_method_now.to_ascii_lowercase().contains("password");
    let auth_row1 = {
        let mut row = div().h_flex().items_center().gap_2().child(
            div()
                .w(rems(crate::ui::DIALOG_LABEL_COLUMN_WIDTH))
                .flex_shrink_0()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr("认证方式")),
        );
        let cell = if is_auth_ref {
            // 引用档案：方法由档案声明，不可在此改。
            Select::new(auth_method)
                .placeholder(tr("由认证档案声明"))
                .disabled(true)
                .into_any_element()
        } else if current_driver.is_none() || !driver_has_auth_types {
            Select::new(auth_method)
                .placeholder(tr("驱动未声明认证方法"))
                .disabled(true)
                .into_any_element()
        } else {
            Select::new(auth_method)
                .placeholder(tr("选择认证方法…"))
                .into_any_element()
        };
        row = row
            // 认证方式：固定宽度（用户 2026-11-30）——不随窗口 / 标签长短伸缩，右侧留给管理与引用框。
            .child(
                div()
                    .w(rems(12.))
                    .flex_shrink_0()
                    .child(cell),
            )
            // 管理入口挨着认证方式：打开凭据中心（新建 / 编辑认证档案）。
            .child(
                Button::new("mgr-auth")
                    .secondary()
                    .with_size(Size::XSmall)
                    .label(tr("管理"))
                    .tooltip(tr("管理认证档案（凭据中心）"))
                    .on_click({
                        let shared = shared.clone();
                        move |_, window, app| {
                            shared.show_config_center(ManagerKind::Auth, window, app);
                        }
                    }),
            )
            // 引用显示框：值 = 当前引用的认证档案名；没引用时占位说明「走下方凭据」。
            // 载体是通用「凭据引用器」（可检索 + 行内带类型 / 更新日 + 底部管理入口）。
            .child(
                div()
                    .flex_1()
                    .min_w(rems(0.))
                    .child(ref_picker_ui(
                        &state.auth_picker,
                        "未引用（用下方凭据）",
                        form_disabled,
                        "管理凭证中心",
                        {
                            let shared = shared.clone();
                            move |window, app| {
                                shared.show_config_center(ManagerKind::Auth, window, app);
                            }
                        },
                        "打开凭证中心：新建 / 编辑认证档案",
                        "搜索认证档案…",
                        "还没有匹配的认证档案：在「管理凭证中心」新建后回到这里引用",
                    )),
            );
        row
    };
    let auth_body = div()
        .v_flex()
        .gap(rems(GAP_SM))
        .child(auth_row1)
        .child(if is_auth_ref {
            reuse_note(
                theme,
                &format!(
                    "已引用认证档案 · 认证方法 {} · 用户名/密码只读（修改档案一处全量生效）",
                    if auth_method_now.is_empty() {
                        tr("（未声明）").to_string()
                    } else {
                        auth_method_now.clone()
                    }
                ),
            )
        } else if auth_uses_credentials {
            div()
                .w_full()
                .v_flex()
                .gap(rems(GAP_SM))
                .child(form_row(
                    theme,
                    field_spec(form_fields, "username")
                        .map(|f| f.label.as_str())
                        .unwrap_or("用户名"),
                    Input::new(user).disabled(form_disabled),
                ))
                .child(form_row(
                    theme,
                    field_spec(form_fields, "password")
                        .map(|f| f.label.as_str())
                        .unwrap_or("密码"),
                    // 凭据：默认掩码（眼睛按钮可临时查看）；
                    // 掩码只影响显示，`value()` 仍是真实文本（保存/测试拿到的是明文）。
                    Input::new(pass).mask_toggle().disabled(form_disabled),
                ))
        } else {
            let note = format!(
                "当前认证方式「{auth_method_now}」不使用用户名 / 密码（驱动声明：{}）",
                derived.auth_types.join(" / ")
            );
            hint_line(theme, &note)
        })
        // 「保存到凭证中心」开关（P0-4，2026-10-24，对齐 DBeaver `setSavePassword(true)`）：
        // 关 = 密码不写入凭证中心（仅本次会话可用）；引用档案时密文在档案里，开关置灰。
        .child(form_row(
            theme,
            tr("保存到凭证中心"),
            Switch::new("save-credentials")
                .checked(save_credentials.get())
                .disabled(form_disabled || is_auth_ref || !auth_uses_credentials)
                .tooltip(tr(
                    "开：密码写入凭证中心（下次自动带出）；关：只在本次会话里用",
                ))
                .on_click({
                    let save_credentials = save_credentials.clone();
                    let entity = entity.clone();
                    move |want, _window, app| {
                        save_credentials.set(*want);
                        entity.update(app, |_, cx| cx.notify());
                    }
                }),
        ));

    // 卡片 3：连接安全（SSL/TLS）——**按驱动声明显示**（supported_auth_types 含 ssl）。
    // 卡片总开关在标题行右侧（用户 2026-11-30）：默认关 → 卡片收起 + 字段禁用 + 不落 ssl 覆盖。
    let driver_declares_ssl = derived.auth_types.iter().any(|m| m == "ssl");
    let ssl_selected = ssl_mode
        .read(cx)
        .selected_value()
        .cloned()
        .unwrap_or_default()
        .to_string();
    let ssl_on = state.ssl_enabled.get();
    let ssl_disabled = form_disabled || !ssl_on;
    let ssl_body = div()
        .w_full()
        .v_flex()
        .gap(rems(GAP_SM))
        .child(form_row(
            theme,
            tr("模式"),
            Select::new(ssl_mode)
                .placeholder(tr("选择 SSL 模式…"))
                .disabled(ssl_disabled),
        ))
        .child(if ssl_selected == "disable" {
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr(
                    "未启用 TLS（disable / prefer / require / verify-ca / verify-full）",
                ))
        } else {
            div()
                .w_full()
                .v_flex()
                .gap(rems(GAP_SM))
                .child(form_row(
                    theme,
                    tr("CA 证书"),
                    Input::new(ssl_ca).disabled(ssl_disabled),
                ))
                .child(form_row(
                    theme,
                    tr("客户端证书"),
                    Input::new(ssl_cert).disabled(ssl_disabled),
                ))
                .child(form_row(
                    theme,
                    tr("私钥"),
                    Input::new(ssl_key).disabled(ssl_disabled),
                ))
        });
    // 标题行右侧的滑动开关（开关与折叠触发器是兄弟，不嵌套可点元素）。
    let ssl_switch = {
        let cell = Rc::clone(&state.ssl_enabled);
        let entity_switch = entity.clone();
        div().pr(rems(GAP_SM)).child(
            Switch::new("ssl-enabled")
                .checked(ssl_on)
                .disabled(form_disabled)
                .on_click(move |want, _window, app| {
                    cell.set(*want);
                    entity_switch.update(app, |_, cx| cx.notify());
                }),
        )
    };


    // 首次使用引导（#29）：仅在“未选类型 + 名称/地址都还空”时出现，选完类型即自动消失
    // （不占老手版面）；文案只陈述可执行动作与快捷键，不引外链。
    let onboarding = {
        let untouched =
            name.read(cx).value().trim().is_empty() && url.read(cx).value().trim().is_empty();
        if type_badge.is_none() && untouched {
            Some(
                div()
                    .id("conn-general-guide")
                    // kit 观测：窗口用例按 id 取快照（可见性 + 几何；取代 `debug_selector`）。
                    .test_support()
                    .w_full()
                    .v_flex()
                    .gap(rems(GAP_SM))
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.colors.primary.opacity(0.28))
                    .bg(theme.colors.primary.opacity(0.06))
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(theme.colors.foreground)
                    .child(
                        "第一次配置数据源？① 左侧选数据库类型 → ② 选驱动实现 → ③ 填连接信息（文件型用「打开文件…」/「新建文件…」）→ ④ Ctrl+T 测试 → ⑤ Ctrl+Enter 保存",
                    )
                    .child(
                        div().text_color(theme.colors.muted_foreground).child(
                            "未保存的填写会留在左侧「草稿」区（关闭对话框不丢）；已保存的连接从数据源导航栏进入编辑。",
                        ),
                    ),
            )
        } else {
            None
        }
    };

    // 常规 Tab：**单列分组大纲**（info-banner 常驻 + 分组；分组可折叠，集合随驱动类型）。
    let mut outline = div()
        .w_full()
        .v_flex()
        .gap(rems(GAP_MD))
        .when_some(onboarding, |d, o| d.child(o))
        .child(info_banner);
    outline = outline.child(make_section(
        "conn",
        lucide("icons/database.svg"),
        theme.colors.primary,
        tr("连接设置"),
        settings_body,
    ));
    // 认证 / SSL 仅网络型有意义：文件型只有「连接设置 + 组织」；
    // SSL 分组另按驱动声明（supported_auth_types 含 ssl）显示。
    if !is_file_db {
        outline = outline.child(make_section(
            "auth",
            lucide("icons/lock.svg"),
            theme.colors.primary,
            tr("数据库认证"),
            auth_body,
        ));
        if driver_declares_ssl || form_disabled {
            // 安全连接分组：标题行右侧带总开关（默认关 = 收起、字段禁用、不落 ssl 覆盖）。
            // 点标题行也等于切换开关——卡片只有一个「开 / 关」语义，不叠第二套折叠记忆。
            let ssl_collapsed = !ssl_on;
            let ssl_toggle = {
                let cell = Rc::clone(&state.ssl_enabled);
                let entity_toggle = entity.clone();
                move |_window: &mut Window, app: &mut App| {
                    cell.set(!cell.get());
                    entity_toggle.update(app, |_, cx| cx.notify());
                }
            };
            outline = outline.child(outline_section_with_trailing(
                theme,
                "ssl",
                lucide("icons/shield-check.svg"),
                theme.colors.info,
                tr("连接安全（SSL/TLS）"),
                ssl_collapsed,
                ssl_toggle,
                Some(ssl_switch.into_any_element()),
                ssl_body,
            ));
        }
    }
    outline
}

struct Header<'a, H: 'static> {
    /// 类型徽标（图标 + 名称）；`None` = 未选类型（徽标显示 `?`）。
    type_badge: Option<(String, String)>,
    /// 名称（唯一编辑位就在 Header 内）。
    name: &'a Entity<InputState>,
    /// 驱动下拉（类型已选时才可选实现）。
    driver: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    /// 作用域下拉（三态分段的 selected_index 按它的当前值算）。
    scope: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    /// 作用域当前值（已过 `scope_label_or_default`，显示与落库共用）。
    scope_value: &'a str,
    /// 备注（名称输入框右侧的「备注」弹层；有内容时悬停名称可见）。
    remark: &'a Entity<InputState>,
    /// 项目下拉（项目名 + 路径；末项「＋ 新增项目」）。
    project_sel: &'a Entity<SelectState<SearchableVec<ProjectItem>>>,
    /// 分组勾选态（`(id, name, checked)`；Header 只做单选，保存仍按勾选态）。
    group_checks: &'a Rc<RefCell<Vec<(String, String, bool)>>>,
    /// 分组下拉（单分组；与导航栏同一份项目分组）。
    group_sel: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    /// 已选标签（调用方从 `tags_input` 解析后传入；芯片按它渲染）。
    tags: Vec<String>,
    /// 标签加号弹层里的「新标签」输入。
    tag_entry: &'a Entity<InputState>,
    /// 标签加号弹层里的「已有标签」候选（与导航检索同一批 `connection_tags`）。
    tag_suggestions: &'a Rc<RefCell<Vec<String>>>,
    /// 驱动目录快照（判该类型有没有可用驱动）。
    drivers: &'a [Driver],
    /// 当前类型 id（按它查驱动）。
    selected_type_id: &'a str,
    /// 作用域是否含项目（「仅全局」时项目栏禁用占位）。
    includes_project: bool,
    /// 作用域为「仅项目」但项目根为空（保存会被拦，标签先染 danger）。
    needs_project: bool,
    /// 项目根是否已填（由调用方用 `project_path` 判，Header 只用于染色）。
    has_project: bool,
    /// 被拦过一次的标记（决定缺口标签是否染 danger 色）。
    blocked_hint: &'a Rc<Cell<bool>>,
    /// 名称缺口的标签染色。
    missing_name: bool,
    /// 驱动缺口的标签染色。
    missing_driver: bool,
    /// 要 notify 的实体（作用域分段 / 分组选择后刷新）。
    entity: &'a Entity<H>,
    /// 对话框状态（作用域切到「全局」时清空项目下拉选中值，切回「项目」时拨回）。
    state: &'a Rc<ConnectionDialogState<H>>,
    /// 取色。
    theme: &'a Theme,
}

/// Header：**两行固定布局**，不随任何 Tab 切换而变化（用户 2026-11-30 口径）。
///
/// ① 名称（含右缀「备注」弹层）· 类型徽标 · 作用域分段（+ `?` 语义提示）；
/// ② 驱动类型 · 项目 · 分组（单个下拉，与导航栏同一份分组）· 标签。
///
/// 地址从 Header 下沉到「常规 → 连接设置」（那里本来就是唯一编辑位）；备注不再占行，
/// 收进名称输入框右缀，有内容时把鼠标放在名称上会浮出备注卡片。
/// 这里只负责版面与控件形态：作用域点击只写 `scope` 的选择值，分组点击只写勾选态。
fn header_ui<H: 'static>(p: Header<'_, H>) -> Div {
    let Header {
        type_badge,
        name,
        driver,
        scope,
        scope_value,
        remark,
        project_sel,
        group_checks,
        group_sel,
        tags,
        tag_entry,
        tag_suggestions,
        drivers,
        selected_type_id,
        includes_project,
        needs_project,
        has_project,
        blocked_hint,
        missing_name,
        missing_driver,
        entity,
        state,
        theme,
    } = p;
    let entity = entity.clone();
    let scope = scope.clone();

    // 项目：第二行的一个控件位（图标由调用行给出）。作用域 =「全局」时不参与落库 →
    // 同一个位置显示「全局」（禁用态），既说明这一项此刻不是项目，也不让布局跳动。
    let project_control = if includes_project {
        Select::new(project_sel)
            .placeholder(tr("选择项目…"))
            .into_any_element()
    } else {
        Select::new(project_sel)
            .placeholder(tr("全局"))
            .disabled(true)
            .into_any_element()
    };

    // 分组：单分组下拉（与驱动 / 项目同一个控件族：一个输入框 + 尾部箭头，不是分体按钮）。
    // 选项 = 项目分组 + 末尾「未分组」；未打开项目（或作用域为全局）时置灰——分组是项目级能力。
    let group_picker = {
        // 分组是连接元数据（挂到项目分组树上）：作用域为「全局」时同样可选手头项目的分组
        // （用户 2026-11-30：全局也能归到某个分组）。只要有项目根与分组目录就可用。
        let enabled = has_project && !group_checks.borrow().is_empty();
        div()
            .w(rems(GROUP_W))
            .flex_shrink_0()
            .child(
                // `Select` 不支持 tooltip（分体按钮才带）：语义放在占位文案上——
                // 全局连接置灰后显示「未分组」，项目和组名由值本身表达。
                Select::new(group_sel)
                    .placeholder(tr("未分组"))
                    .disabled(!enabled),
            )
    };

    // 作用域：三态分段（`TabBar::segmented`，决策 #84）——短标签只用于显示（可 i18n），
    // 写库仍用全称标签（`scope_seg_labels()` 的第二列，`parse` 认的值，不能跟语言变）。
    // 默认值已由 `scope_value`（`scope_label_or_default`）统一给出，不再单独回退。
    let scope_seg = {
        let seg_labels = scope_seg_labels();
        let selected = seg_labels
            .iter()
            .position(|(_, full)| *full == scope_value)
            .unwrap_or(0);
        TabBar::new("scope-seg")
            .segmented()
            // Small（24px 高）与原型 HTML 的分段控件等高；XSmall 在 28px 的 Header 行里显得偏小。
            .with_size(Size::Small)
            .flex_shrink_0()
            .selected_index(selected)
            .children(
                seg_labels
                    .into_iter()
                    .map(|(short, _)| Tab::new().label(short)),
            )
            .on_click({
                let scope = scope.clone();
                let entity = entity.clone();
                let state = Rc::clone(state);
                let project_path = state.project_path.clone();
                move |ix, window, app| {
                    if let Some((_, full)) = scope_seg_labels().get(*ix) {
                        set_select_value(&scope, full, window, app);
                        // 全局：项目不参与落库 → 清掉项目下拉的选中值，控件显示「全局」；
                        // 项目：把项目根重新拨回下拉（切回来不该看到空框）。
                        if scope_from_label(full).includes_project() {
                            let path = project_path.read(app).value().to_string();
                            state.sync_project_selection(&path, window, app);
                        } else {
                            state
                                .project_sel
                                .update(app, |s, cx| s.set_selected_index(None, window, cx));
                        }
                        entity.update(app, |_, cx| cx.notify());
                    }
                }
            })
    };

    // 类型徽标（仅图标，定宽 `BADGE_W`：类型名长短不移动后续元素；未辨识时显示 `?`）。
    let type_badge_ui = {
        let mut badge = div()
            .flex_shrink_0()
            .h_flex()
            .items_center()
            .justify_center()
            .w(rems(BADGE_W))
            .h(rems(BADGE_H))
            .rounded(rems(GAP_SM))
            .border_1()
            .text_xs();
        match &type_badge {
            Some((icon, _name)) => {
                badge = badge
                    .border_color(theme.colors.border)
                    .text_color(theme.colors.muted_foreground)
                    .child(icon.clone());
            }
            None => {
                badge = badge
                    .border_color(theme.colors.warning)
                    .text_color(theme.colors.warning)
                    .child("?");
            }
        }
        badge
    };

    // 驱动下拉：三种形态——可选实现 / 类型无可用驱动（只读占位）/ 未选类型（禁用占位）。
    // 三态都保持控件形态与行高一致；「去插件管理装驱动」的入口在侧栏，不重复放这里。
    let driver_ui = {
        let has_type = type_badge.is_some();
        let select = if has_type {
            if type_has_driver(drivers, selected_type_id) {
                Select::new(driver).placeholder(tr("选择驱动实现…"))
            } else {
                // 类型已选但无可用驱动（旧草稿 / 目录缺驱动）：只读占位。
                Select::new(driver)
                    .placeholder(tr("该类型暂无可用驱动"))
                    .disabled(true)
            }
        } else {
            // 未选类型：仍以禁用下拉占位（保持控件形态与行高一致）。
            Select::new(driver)
                .placeholder(tr("先选类型"))
                .disabled(true)
        };
        div()
            .w(rems(DRIVER_W))
            .flex_shrink_0()
            .child(select)
    };

    // 名称控件：右缀是「备注」弹层（点开写，不占 Header 行）；有备注时悬停名称浮出只读卡片。
    let name_input_ui = {
        let remark_edit = remark.clone();
        let remark_hint = remark.clone();
        let trigger_style = {
            let mut probe = div().flex_1().min_w(rems(0.));
            probe.style().clone()
        };
        HoverCard::new("name-remark-hint")
            .appearance(false)
            .open_delay(std::time::Duration::from_millis(350))
            .trigger_style(trigger_style)
            .trigger(
                Input::new(name).suffix(
                    Popover::new("name-remark-pop")
                        .trigger(
                            Button::new("name-remark")
                                // 次级按钮（带底 + 描边）：ghost 裸文字贴着输入框太突兀、没边界。
                                .secondary()
                                .label(tr("备注"))
                                .with_size(Size::XSmall)
                                .tooltip(tr("备注（可选）：填写后把鼠标放在名称上可见")),
                        )
                        .content(move |_, _, cx| {
                            div()
                                .w(rems(18.))
                                .v_flex()
                                .gap(rems(GAP_SM))
                                .child(Label::new(tr("备注")).text_xs().text_color(
                                    cx.theme().colors.muted_foreground,
                                ))
                                .child(Input::new(&remark_edit))
                        }),
                ),
            )
            .content(move |_, _, cx| {
                let text = remark_hint.read(cx).value().to_string();
                let trimmed = text.trim().to_string();
                if trimmed.is_empty() {
                    return div().into_any_element();
                }
                let theme = cx.theme();
                div()
                    .max_w(rems(26.))
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.popover)
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(theme.colors.foreground)
                    .child(trimmed)
                    .into_any_element()
            })
    };

    // 第二行的字段标识：**驱动用文字标签**（与上一行「名称」同一 `LABEL_W` 标签列，左边缘对齐），
    // 其余三项（项目 / 分组 / 标签）仍用 16px 定宽图标——同样的宽度下，项目名与标签能多拿 60+px。
    let field_icon = |path: &'static str, color: Hsla| {
        div()
            .w(rems(1.))
            .flex_shrink_0()
            .h_flex()
            .items_center()
            .justify_center()
            .child(lucide(path).size(rems(1.)).text_color(color))
    };
    let icon_color = theme.colors.muted_foreground;
    let project_icon_color = if blocked_hint.get() && needs_project && !has_project {
        theme.colors.danger
    } else {
        icon_color
    };

    // 标签芯片编辑器（用户 2026-11-30 口径）：**不再露输入框**——
    // 只显示已选标签（每个带 × 可删）+ 一个「＋」按钮；点 ＋ 弹层里可输入新标签、也可点选已有标签。
    let tags_ui = {
        let mut row = div()
            .flex_1()
            .min_w(rems(0.))
            .h_flex()
            .items_center()
            .gap_1()
            .overflow_hidden();

        for (ix, tag) in tags.iter().enumerate() {
            let name = tag.clone();
            let name_for_del = name.clone();
            let state_for_del = Rc::clone(state);
            let entity_for_del = entity.clone();
            row = row.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .max_w(rems(10.))
                    .h(rems(1.75))
                    .pl_2()
                    .pr_1()
                    .rounded(rems(GAP_SM))
                    .border_1()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.popover)
                    .text_xs()
                    .text_color(theme.colors.foreground)
                    .child(
                        div()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(name),
                    )
                    .child(
                        Button::new(format!("tag-del-{ix}"))
                            .ghost()
                            .icon(lucide("icons/x.svg").size(rems(0.75)))
                            .with_size(Size::XSmall)
                            .tooltip(tr("移除标签"))
                            .on_click(move |_, window, app| {
                                state_for_del.remove_tag(&name_for_del, window, app);
                                entity_for_del.update(app, |_, cx| cx.notify());
                            }),
                    ),
            );
        }

        // 「＋」：弹层 = 新标签输入（回车添加）+ 已有标签列表（点一下即选中）。
        let entry = tag_entry.clone();
        let suggestions = Rc::clone(tag_suggestions);
        let chosen = tags.clone();
        let state_for_add = Rc::clone(state);
        let entity_for_add = entity.clone();
        row = row.child(
            Popover::new("tag-add-pop")
                .trigger(
                    Button::new("tag-add")
                        .ghost()
                        .icon(lucide("icons/plus.svg").size(rems(0.875)))
                        .with_size(Size::XSmall)
                        .tooltip(tr("添加标签")),
                )
                .content(move |_, _window, cx| {
                    let available: Vec<String> = suggestions
                        .borrow()
                        .iter()
                        .filter(|t| !chosen.iter().any(|c| c.as_str() == t.as_str()))
                        .cloned()
                        .collect();

                    // 输入框的回车 = 添加（`Input` 只 emit `Enter` 并冒泡，由这一层接管）。
                    let state_enter = Rc::clone(&state_for_add);
                    let entity_enter = entity_for_add.clone();
                    let entry_ui = div()
                        .on_action(move |action: &InputEnter, window, app| {
                            if action.secondary {
                                return;
                            }
                            state_enter.submit_tag_entry(window, app);
                            entity_enter.update(app, |_, cx| cx.notify());
                        })
                        .child(Input::new(&entry));

                    let mut body = div()
                        .w(rems(14.))
                        .v_flex()
                        .gap(rems(GAP_SM))
                        .child(
                            Label::new(tr("标签"))
                                .text_xs()
                                .text_color(cx.theme().colors.muted_foreground),
                        )
                        .child(entry_ui);

                    if !available.is_empty() {
                        body = body.child(
                            Label::new(tr("已有标签"))
                                .text_xs()
                                .text_color(cx.theme().colors.muted_foreground),
                        );
                        for (ix, name) in available.into_iter().enumerate() {
                            let name_for_pick = name.clone();
                            let state_pick = Rc::clone(&state_for_add);
                            let entity_pick = entity_for_add.clone();
                            body = body.child(
                                Button::new(format!("tag-pick-{ix}"))
                                    .ghost()
                                    .label(name)
                                    .with_size(Size::XSmall)
                                    .on_click(move |_, window, app| {
                                        state_pick.add_tag(&name_for_pick, window, app);
                                        entity_pick.update(app, |_, cx| cx.notify());
                                    }),
                            );
                        }
                    }
                    body
                }),
        );

        row
    };

    div()
        .v_flex()
        // 两行之间 8px：行内是 8px（标签→控件）与 12px（控件→控件），行距不能比行内还紧。
        .gap(rems(GAP_MD))
        // 整块底色（用户 2026-11-30 口径）：Header 是表单的「块头」，与暂存区块头同一个
        // `muted` 语汇——下方 Tab 内容仍是页面底色，两行才有一个明确的区域起点。
        .bg(theme.colors.muted)
        // 左右 12px：与内容区卡片左边缘对齐；上下各 12px，让底色不贴着边框。
        .px(rems(GAP_LG))
        .py(rems(GAP_LG))
        .border_b_1()
        .border_color(theme.colors.border)
        .child(
            div()
                .h_flex()
                .items_center()
                .gap(rems(GAP_MD))
                .min_w(rems(0.))
                .child(header_label_state(theme, tr("名称"), missing_name))
                .child(name_input_ui)
                // 数据库微标跟在连接名称后面（它是名称的类型注脚，不是行首图标）。
                .child(type_badge_ui)
                .child(
                    // 分段 + 帮助按钮是一个控件簇：两者之间只留 4px，簇前留 12px。
                    div()
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .ml(rems(GAP_SM))
                        .child(scope_seg)
                        // 规则 1（决策 #110）：作用域旁 `?` 徽标，悬停提示两态落库语义。
                        .child(
                            Button::new("scope-help")
                                .ghost()
                                .icon(gpui_kit::assets::IconName::BadgeQuestionMark)
                                .tooltip(
                                    "全局：写入 global.db，所有项目可见（ID G_…）；\
                                     项目：写入当前项目 .RSmeta/project.db（ID P_…）",
                                ),
                        ),
                ),
        )
        .child(
            // 第二行 = 驱动 + 项目归属（项目 / 分组 / 标签）。
            div()
                .h_flex()
                .items_center()
                .gap(rems(GAP_MD))
                .min_w(rems(0.))
                // 驱动用文字标签，占同一标签列（与上一行「名称」左边缘对齐）。
                .child(header_label_state(theme, tr("驱动"), missing_driver))
                .child(driver_ui)
                .child(field_icon("icons/folder.svg", project_icon_color))
                .child(
                    div()
                        .flex_1()
                        .min_w(rems(0.))
                        .child(project_control),
                )
                // 分组图标不用 layers（用户 2026-11-30）：folders 更贴「分组」语义（一叠目录）。
                .child(field_icon("icons/folders.svg", icon_color))
                .child(group_picker)
                .child(field_icon("icons/tag.svg", icon_color))
                .child(tags_ui),
        )
}