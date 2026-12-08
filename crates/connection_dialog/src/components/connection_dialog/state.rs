use super::helpers::RefEntry;
use super::*;
use crate::services::connection_service::NetworkRef;
use crate::services::data_source_service::ReferenceField;

impl<H: 'static> ConnectionDialogState<H> {
    /// 当前结果行级别（无提示 → `None`；UI 与测试共用）。
    pub fn result_level(&self) -> Option<ResultLevel> {
        self.result.borrow().as_ref().map(|l| l.level)
    }

    /// 当前结果行摘要（无提示 → `None`）。
    pub fn result_summary(&self) -> Option<String> {
        self.result.borrow().as_ref().map(|l| l.summary.clone())
    }

    /// 懒创建全部受控状态（window 参与 InputState / SelectState 构造）。
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        // 驱动下拉初始为空：数据库类型在左侧栏选定后，选项才按类型填充（实现短名）。
        let drivers = SearchableVec::new(Vec::<SharedString>::new());
        // 密码单独建（掩码显示）：`state_inputs` 的第四个槽位在别处是路径类字段（SSL 私钥等），
        // 不能一概掩码。
        let (name, url, user, _) = state_inputs(window, cx);
        let pass = secret_input(window, cx);
        let (remark, cache_path, prop_key, prop_val) = state_inputs(window, cx);
        // 「会话初始化」页的两个输入（刀 6）：默认 schema / 保活空闲秒数。
        // 单开一组而不是复用上面的槽位：那一组是本体的字段源，借用会互相清内容。
        let (session_schema, session_keepalive, _, _) = state_inputs(window, cx);
        // 「会话初始化」页的查询前 SQL（刀 13）：多行，单开一个 TextareaState。
        // 用 `default_value` 之外不再设 placeholder——提示文案在页面里成行写，
        // 不在输入框里塞半句话（用户口径：功能标签才需要说明，不铺满面板）。
        let session_pre_query = cx.new(|cx| TextareaState::new(window, cx).rows(3));
        // 「会话初始化」页的 Bootstrap SQL（刀 14）：建连后一次性脚本，多行、单开一个 TextareaState。
        // 与查询前 SQL 分开两个控件：两者频率不同（一次 / 每条），塞进同一个框就只能二选一。
        let session_bootstrap = cx.new(|cx| TextareaState::new(window, cx).rows(3));
        // 「错误和超时」页的建连超时（刀 8）：单开一组，理由同上。
        let (error_connect_ms, _, _, _) = state_inputs(window, cx);
        let driver_filter = cx.new(|cx| InputState::new(window, cx));
        let (host_input, port_input, db_input, _) = state_inputs(window, cx);
        let (project_path, ssl_ca, ssl_cert, ssl_key) = state_inputs(window, cx);

        let dialog = Self {
            name,
            url,
            user,
            pass,
            driver: cx.new(|cx| SelectState::new(drivers, None, window, cx)),
            driver_filter,
            types: Rc::new(RefCell::new(Vec::new())),
            drivers: Rc::new(RefCell::new(Vec::new())),
            selected_type: Rc::new(RefCell::new(String::new())),
            result: Rc::new(RefCell::new(None)),
            result_expanded: Rc::new(Cell::new(false)),
            remark,
            active_tab: Rc::new(Cell::new(0)),
            // 编辑态左树的默认落点：第一个节点（= 连接设置）。
            active_node: Rc::new(Cell::new(EditorNode::Connection)),
            nav_is_file_db: Rc::new(Cell::new(false)),
            nav_tree: Rc::new(RefCell::new(None)),
            missing_nodes: Rc::new(RefCell::new(Vec::new())),
            // 刀 9b：保存指纹基线，打开对话框后由 render 在"驱动属性默认值已同步"之后取一次。
            save_baseline: Rc::new(RefCell::new(None)),
            // 刀 9b：「保存后要重连吗」的待确认项与作答（都只在编辑态用到；打开时清空）。
            reconnect_prompt: Rc::new(RefCell::new(None)),
            reconnect_decision: Rc::new(RefCell::new(None)),
            env: cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(Vec::<SharedString>::new()),
                    None,
                    window,
                    cx,
                )
            }),
            env_list: Rc::new(RefCell::new(Vec::new())),
            auth_method: cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(Vec::<SharedString>::new()),
                    None,
                    window,
                    cx,
                )
            }),
            auth_method_loaded_for: Rc::new(RefCell::new(None)),
            auth_ref: cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(Vec::<SharedString>::new()),
                    None,
                    window,
                    cx,
                )
            }),
            // 引用字段没有独立实体：条目在 `refresh_meta` 灌进 `auth_list`，字段位按目录现算。
            // 类型 chips 的筛选（`refresh_meta` 换条目时不重置，用户的选择跨刷新保留）。
            auth_ref_kind: Rc::new(RefCell::new(None)),
            network_ref: cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(Vec::<SharedString>::new()),
                    None,
                    window,
                    cx,
                )
            }),
            network_ref_kind: Rc::new(RefCell::new(None)),
            // 有序网络引用的权威副本（决策 #136）：回读整段 JSON 存这里，
            // 单值下拉只呈现首行；保存 / 快照以这里为准（见 `snapshot_form_from`）。
            network_refs: Rc::new(RefCell::new(Vec::new())),
            // 引用行的展开视图（每个 `node_id` 一份 `NetRouteView`）；render 只读缓存，
            // 解析在 `refresh_network_rows` 里做一次。
            network_rows: Rc::new(RefCell::new(Vec::new())),
            // 哪些多跳链行处于展开态（纯 UI 偏好，不落库、不进快照）。
            net_expanded: Rc::new(RefCell::new(Vec::new())),
            // 两级测试结果（key = node_id；空串 = 整链）。纯 UI 态，改连接即作废。
            net_tests: Rc::new(RefCell::new(Default::default())),
            net_chain_edit_error: Rc::new(RefCell::new(None)),
            net_resources: Rc::new(RefCell::new(Vec::new())),
            auth_list: Rc::new(RefCell::new(Vec::new())),
            network_list: Rc::new(RefCell::new(Vec::new())),
            auth_ref_counts: Rc::new(RefCell::new(Default::default())),
            network_ref_counts: Rc::new(RefCell::new(Default::default())),
            save_credentials: Rc::new(Cell::new(true)),
            show_system_objects: Rc::new(Cell::new(false)),
            conn_mode: Rc::new(Cell::new(ConnMode::Host)),
            uri_parsed_for: Rc::new(RefCell::new(String::new())),
            show_all_databases: Rc::new(Cell::new(false)),
            oracle_naming: Rc::new(Cell::new(OracleNaming::Service)),
            // 「连接安全」卡片默认关（用户 2026-11-30）：卡片收起、SSL 字段禁用、不落 ssl 覆盖。
            ssl_enabled: Rc::new(Cell::new(false)),
            cache_path,
            session_schema,
            session_keepalive,
            session_pre_query,
            session_bootstrap,
            // 「忽略 SQL 错误」默认关（DBeaver 默认也是关）：脚本写错时应该当场失败，
            // 而不是被静默放过、留一条"看着连上了、会话参数没生效"的连接。
            session_bootstrap_ignore_errors: Rc::new(Cell::new(false)),
            error_connect_ms,
            env_policies: Rc::new(RefCell::new(Vec::new())),
            policy_override_keys: Rc::new(RefCell::new(Vec::new())),
            env_policies_loaded_for: Rc::new(RefCell::new(None)),
            props: Rc::new(RefCell::new(Vec::new())),
            props_synced: Rc::new(RefCell::new((None, Vec::new()))),
            prop_key,
            prop_val,
            mgr: Rc::new(RefCell::new(manager_workspace(window, cx))),
            editing_id: Rc::new(RefCell::new(None)),
            scope: cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(
                        SCOPE_LABELS
                            .iter()
                            .map(|s| SharedString::from(*s))
                            .collect::<Vec<_>>(),
                    ),
                    None,
                    window,
                    cx,
                )
            }),
            project_path,
            tags_input: cx.new(|cx| InputState::new(window, cx)),
            tag_entry: cx.new(|cx| {
                InputState::new(window, cx).placeholder(tr("输入标签，回车添加"))
            }),
            tag_suggestions: Rc::new(RefCell::new(Vec::new())),
            groups: Rc::new(RefCell::new(Vec::new())),
            group_checks: Rc::new(RefCell::new(Vec::new())),
            group_sel: cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(vec![SharedString::from(GROUP_NONE_LABEL)]),
                    None,
                    window,
                    cx,
                )
            }),
            ssl_mode: cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(
                        SSL_MODES
                            .iter()
                            .map(|s| SharedString::from(*s))
                            .collect::<Vec<_>>(),
                    ),
                    None,
                    window,
                    cx,
                )
            }),
            ssl_ca,
            ssl_cert,
            ssl_key,
            drafts: Rc::new(RefCell::new(vec![ConnectionDraft::empty()])),
            draft_cursor: Rc::new(Cell::new(0)),
            meta_refreshed: Rc::new(Cell::new(false)),
            project_sel: cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(Vec::<ProjectItem>::new()),
                    None,
                    window,
                    cx,
                )
            }),
            project_options: Rc::new(RefCell::new(Vec::new())),
            session_project: Rc::new(RefCell::new(None)),
            // 高级页的「能力（只读）」默认收起（用户 2026-11-30 方案 A）：矩阵只读、
            // 篇幅最大，展开一次看完即可；纯 UI 偏好，不落库（每次打开按默认）。
            collapsed_sections: Rc::new(RefCell::new(vec!["capability".to_string()])),
            busy: Rc::new(Cell::new(BusyOp::None)),
            blocked_hint: Rc::new(Cell::new(false)),
            type_tree: Rc::new(RefCell::new(None)),
            draft_list: Rc::new(RefCell::new(None)),
            host_input,
            port_input,
            db_input,
            fields_synced_for: Rc::new(RefCell::new(None)),
            url_placeholder_for: Rc::new(RefCell::new(String::new())),
            driver_derived: Rc::new(RefCell::new(DriverDerived::default())),
            driver_sources: Rc::new(RefCell::new(std::collections::HashMap::new())),
            pending_driver_value: Rc::new(RefCell::new(None)),
            // 分组卡「＋ 新建分组」输入行（与 mod.rs 字段声明对应）。
            group_new_open: Rc::new(Cell::new(false)),
            group_new_name: cx.new(|cx| InputState::new(window, cx)),
        };
        // 规则 1（决策 #110）：默认「仅项目」必须**真的写进 Select**，不能只做渲染回退——
        // 否则首开是「界面高亮项目、项目栏却禁用、落库走仅全局」的三方矛盾。
        dialog.scope.update(cx, |s, cx| {
            s.set_selected_value(
                &SharedString::from(helpers::default_new_scope()),
                window,
                cx,
            )
        });
        dialog
    }

    /// 拉取元数据（认证/网络/环境列表 + Select 选项）；首次打开时调用。
    pub(crate) fn refresh_meta(&self, window: &mut Window, cx: &mut App) {
        let Some(rt) = crate::services::rt::runtime() else {
            return;
        };
        if let Ok(service) = DataSourceService::global() {
            // 六条目录查询互不依赖（各自读自己的表，谁先谁后都一样），所以**一条 `block_on`
            // 并发发出去**：首开前每帧都在 UI 线程上等这批结果，串行 6 次往返的代价是
            // 六倍的「同步等异步」。结果仍逐项判 `Ok`——某个目录读失败不影响其它目录。
            let (auth, network, envs, types, drivers, sources) = rt.block_on(async {
                tokio::join!(
                    service.list_auth_configs(),
                    service.list_network_configs(),
                    service.list_environments(),
                    service.list_data_source_types(),
                    service.list_drivers(),
                    service.driver_sources(),
                )
            });
            // 「被引用 N 处」：卡片上要的是**当前已引用**的那条档案被多少连接引用。
            // 只数已选中的那 0～2 条——新建连接没有引用就完全不查库（`count_references_batch`
            // 每调一次要逐个打开名册里的项目库，代价与条数无关，不能无条件发）。换引用时由
            // 确认订阅补一次单条（见 `refresh_ref_count`）。
            let root_now = self.project_path.read(cx).value().to_string();
            let root_now = if root_now.trim().is_empty() {
                None
            } else {
                Some(root_now)
            };
            let auth_now_id = self
                .auth_ref
                .read(cx)
                .selected_value()
                .map(|v| v.to_string())
                .and_then(|name| {
                    auth.as_ref().ok().and_then(|l| {
                        l.iter()
                            .find(|a| a.name.as_deref() == Some(name.as_str()))
                            .map(|a| a.id.clone())
                    })
                });
            let net_now_id = self
                .network_ref
                .read(cx)
                .selected_value()
                .map(|v| v.to_string())
                .and_then(|name| {
                    network.as_ref().ok().and_then(|l| {
                        l.iter()
                            .find(|n| n.name.as_deref() == Some(name.as_str()))
                            .map(|n| n.id.clone())
                    })
                });
            if auth_now_id.is_some() || net_now_id.is_some() {
                let auth_ids: Vec<String> = auth_now_id.into_iter().collect();
                let net_ids: Vec<String> = net_now_id.into_iter().collect();
                let (ca, cn) = rt.block_on(async {
                    tokio::join!(
                        service.count_references_batch(
                            ReferenceField::AuthConfig,
                            &auth_ids,
                            root_now.as_deref()
                        ),
                        service.count_references_batch(
                            ReferenceField::NetworkConfig,
                            &net_ids,
                            root_now.as_deref()
                        ),
                    )
                });
                *self.auth_ref_counts.borrow_mut() =
                    ca.into_iter().map(|(k, c)| (k, c.total())).collect();
                *self.network_ref_counts.borrow_mut() =
                    cn.into_iter().map(|(k, c)| (k, c.total())).collect();
            }
            if let Ok(list) = auth {
                let names: Vec<SharedString> = list
                    .iter()
                    .filter_map(|a| a.name.clone())
                    .map(SharedString::from)
                    .collect();
                // 目录是引用字段的唯一数据源（字段位按 `auth_ref` 的名称反查条目，无独立选择实体）。
                *self.auth_list.borrow_mut() = list;
                self.auth_ref.update(cx, |s, cx| {
                    s.set_items(SearchableVec::new(names), window, cx)
                });
            }
            if let Ok(list) = network {
                let names: Vec<SharedString> = list
                    .iter()
                    .filter_map(|n| n.name.clone())
                    .map(SharedString::from)
                    .collect();
                *self.network_list.borrow_mut() = list;
                self.network_ref.update(cx, |s, cx| {
                    s.set_items(SearchableVec::new(names), window, cx)
                });
                // 目录刷新后重算引用行视图（引用可能指向新建 / 改过的档案）。
                self.refresh_network_rows(cx);
            }
            if let Ok(list) = envs {
                let names: Vec<SharedString> = list
                    .iter()
                    .map(|e| SharedString::from(e.name.clone()))
                    .collect();
                *self.env_list.borrow_mut() = list;
                self.env.update(cx, |s, cx| {
                    s.set_items(SearchableVec::new(names), window, cx)
                });
            }
            // 数据源类型目录（侧栏分类树）+ 驱动目录（Header「驱动」下拉）。
            // 语义：数据库类型（mysql/postgresql/…）= 侧栏；驱动实现（sqlx / Official /
            // rusqlite / duckdb-rs）= Header（仅当前类型下驱动，显示短名去噪）。
            if let Ok(types) = types {
                *self.types.borrow_mut() = types;
            }
            if let Ok(drivers) = drivers {
                *self.drivers.borrow_mut() = drivers;
                self.refresh_driver_items(window, cx);
            }
            // 驱动来源 + 最近同步（D8d）：与驱动目录同批读，render 只读缓存。
            // 读不到就留空表——能力页会显示「本次启动尚未同步」，不编来源。
            if let Ok(rows) = sources {
                *self.driver_sources.borrow_mut() = driver_sources_from_rows(&rows);
            }
            // 项目分组目录（项目级：需要当前项目根；未打开项目为空列表）。
            let root = self.project_path.read(cx).value().trim().to_string();
            let groups = service.list_groups(if root.is_empty() {
                None
            } else {
                Some(root.as_str())
            });
            *self.groups.borrow_mut() = groups;
            self.sync_group_checks();
            self.refresh_group_items(window, cx);
            // 已有标签（加号弹层的选择列表）：与分组同源，都是项目库里的组织元数据。
            self.refresh_tag_suggestions(window, cx);
        }
        // 项目下拉选项：当前项目（若打开）+ 最近项目（名册）+ 动作项（不用项目 / 打开目录 / 新增项目）。
        self.refresh_project_options(window, cx);
    }

    /// 刷新项目下拉选项（当前项目置顶 + 最近项目去重 + 「＋ 新增项目」）。
    ///
    /// 保存落库只认路径，因此选项与路径的映射存在 `project_options`（项目名 → 路径）。
    pub(crate) fn refresh_project_options(&self, window: &mut Window, cx: &mut App) {
        let mut options: Vec<(String, String)> = Vec::new();
        let mut current_path: Option<String> = None;
        if let Some((name, path)) = self.session_project.borrow().clone() {
            options.push((name, path.clone()));
            current_path = Some(path);
        }
        if let Ok(list) = project::service::list_recent(8) {
            for item in list {
                let path = item.path.to_string_lossy().to_string();
                if Some(path.clone()) == current_path || options.iter().any(|(_, v)| *v == path) {
                    continue;
                }
                options.push((item.name.clone(), path));
            }
        }
        let items: Vec<ProjectItem> = options
            .iter()
            .map(|(name, path)| ProjectItem::project(name.clone(), path.clone()))
            .collect();
        let mut items = items;
        // 动作项顺序：「不需要项目」→「打开现有目录…」→ 末项固定「＋ 新增项目」（按用户约定）。
        items.push(ProjectItem::no_project());
        items.push(ProjectItem::open_folder());
        items.push(ProjectItem::new_project());
        *self.project_options.borrow_mut() = options;
        self.project_sel.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(items), window, cx)
        });
    }

    /// 项目根路径 → 下拉选项 label（命中则返回；否则 None，清空选中）。
    pub(crate) fn project_label_for(&self, path: &str) -> Option<String> {
        let p = path.trim();
        if p.is_empty() {
            return None;
        }
        self.project_options
            .borrow()
            .iter()
            .find(|(_, value)| value == p)
            .map(|(label, _)| label.clone())
    }

    /// 设置项目下拉选中值（空 → 清空）。
    pub(crate) fn set_project_value(&self, label: &str, window: &mut Window, cx: &mut App) {
        let v = SharedString::from(label.trim().to_string());
        self.project_sel.update(cx, |s, cx| {
            if v.is_empty() {
                s.set_selected_index(None, window, cx);
            } else {
                s.set_selected_value(&v, window, cx);
            }
        });
    }

    /// 项目下拉确认处理（`SelectEvent::Confirm` 的落点；独立成函数便于测试）：
    ///
    /// - 「＋ 新增项目」→ 置位 `Shared::project_new_request`（宿主开新建入口）并清空选中；
    /// - 「打开现有目录…」→ 置位 `Shared::project_open_request`（宿主开目录选择）并清空选中；
    /// - 「不需要项目（仅全局）」→ 作用域切为「仅全局」并清空项目路径；
    /// - 普通项目 → 写回 `project_path`（保存 / 作用域预检统一读路径输入）。
    ///
    /// 返回 `true` 表示本次确认是一个动作项（未写入项目路径）。
    pub fn handle_project_confirm(
        &self,
        value: Option<&SharedString>,
        shared: &Rc<dyn ConnectionDialogHost>,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some(value) = value else {
            return false;
        };
        let label = value.to_string();
        if label == PROJECT_NEW_LABEL {
            shared.request_new_project(cx);
            self.set_project_value("", window, cx);
            return true;
        }
        if label == PROJECT_OPEN_LABEL {
            shared.request_open_project(cx);
            self.set_project_value("", window, cx);
            return true;
        }
        if label == PROJECT_NONE_LABEL {
            // 「不需要项目」＝ 切作用域为「仅全局」（项目作用域必须有项目，不应停在无效态）。
            set_select_value(&self.scope, SCOPE_LABELS[0], window, cx);
            self.project_path
                .update(cx, |s, cx| s.set_value(String::new(), window, cx));
            self.set_project_value("", window, cx);
            return true;
        }
        let path = self
            .project_options
            .borrow()
            .iter()
            .find(|(l, _)| l == &label)
            .map(|(_, p)| p.clone())
            .unwrap_or_default();
        if !path.is_empty() {
            self.project_path
                .update(cx, |s, cx| s.set_value(path, window, cx));
        }
        // 换项目 → 已有标签 / 分组目录都跟着变（两者都是项目级能力）。
        self.refresh_tag_suggestions(window, cx);
        self.refresh_groups_for_project(window, cx);
        false
    }

    /// 按项目路径同步项目下拉选中（命中 → 选中；未命中 → 清空）。
    pub(crate) fn sync_project_selection(&self, path: &str, window: &mut Window, cx: &mut App) {
        match self.project_label_for(path) {
            Some(label) => self.set_project_value(&label, window, cx),
            None => self.set_project_value("", window, cx),
        }
    }

    /// 按当前选中的环境加载启用策略（数据源：`environment_policies`）。
    ///
    /// 环境为空 / 环境不存在 / 查库失败 → 清空清单（UI 显示「无策略可覆盖」）。
    /// **不造默认值**：没选环境就不显示可覆盖项。
    pub(crate) fn refresh_env_policies(&self, env_name: &str) {
        let name = env_name.trim().to_string();
        *self.env_policies_loaded_for.borrow_mut() = Some(name.clone());
        if name.is_empty() {
            self.env_policies.borrow_mut().clear();
            return;
        }
        let rows: Vec<(String, String, String)> = (|| {
            let service = DataSourceService::global().ok()?;
            let rt = crate::services::rt::runtime()?;
            let policies = rt
                .block_on(service.list_environment_policies_by_name(&name))
                .ok()?;
            Some(
                policies
                    .into_iter()
                    .filter(|p| p.enabled)
                    .map(|p| {
                        (
                            p.policy_type.clone(),
                            policy_type_label(&p.policy_type),
                            policy_summary(p.policy_config.as_deref()),
                        )
                    })
                    .collect(),
            )
        })()
        .unwrap_or_default();
        *self.env_policies.borrow_mut() = rows;
    }

    /// 换引用后补一次「被引用 N 处」（单条档案，同步 `block_on`；与 `load_for_edit` 同代价）。
    ///
    /// 只查这一条：`count_references_batch` 会逐个打开名册里的项目库，代价与条数无关，
    /// 所以不能每帧 / 每次目录刷新都发。空 id = 清空引用 → 清掉缓存里的上一条。
    pub(crate) fn refresh_ref_count(&self, field: ReferenceField, id: &str, cx: &App) {
        let cache = match field {
            ReferenceField::AuthConfig => &self.auth_ref_counts,
            ReferenceField::NetworkConfig => &self.network_ref_counts,
            ReferenceField::Environment => return,
        };
        if id.trim().is_empty() {
            cache.borrow_mut().clear();
            return;
        }
        let Some(rt) = crate::services::rt::runtime() else {
            return;
        };
        let Ok(service) = DataSourceService::global() else {
            return;
        };
        let root = {
            let v = self.project_path.read(cx).value().to_string();
            if v.trim().is_empty() {
                None
            } else {
                Some(v)
            }
        };
        let ids = vec![id.to_string()];
        let counts = rt.block_on(service.count_references_batch(field, &ids, root.as_deref()));
        let mut c = cache.borrow_mut();
        c.clear();
        c.extend(counts.into_iter().map(|(k, v)| (k, v.total())));
    }

    /// 按当前选中的环境**异步**加载启用策略（数据源：`environment_policies`）。
    ///
    /// 查库在工作线程（`background_executor`），完成回主线程写清单并通知宿主重绘；
    /// 避免同步 `block_on` 阻塞 UI 线程（决策 #6）。环境为空 / 不存在 / 查库失败 → 清空清单。
    /// 由 `subscribe_env_confirm`（切环境事件）驱动；程序化回填（编辑回读）仍走同步版兜底。
    pub(crate) fn refresh_env_policies_async(
        &self,
        env_name: &str,
        entity: &Entity<H>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let name = env_name.trim().to_string();
        *self.env_policies_loaded_for.borrow_mut() = Some(name.clone());
        if name.is_empty() {
            self.env_policies.borrow_mut().clear();
            return;
        }
        let policies_c = self.env_policies.clone();
        let work = cx.background_executor().spawn(async move {
            (|| {
                let service = DataSourceService::global().ok()?;
                let rt = crate::services::rt::runtime()?;
                let policies = rt
                    .block_on(service.list_environment_policies_by_name(&name))
                    .ok()?;
                Some(
                    policies
                        .into_iter()
                        .filter(|p| p.enabled)
                        .map(|p| {
                            (
                                p.policy_type.clone(),
                                policy_type_label(&p.policy_type),
                                policy_summary(p.policy_config.as_deref()),
                            )
                        })
                        .collect(),
                )
            })()
            .unwrap_or_default()
        });
        // 回主线程写清单：`spawn_in` 是实体上下文方法，用宿主实体包一层（订阅回调里
        // 更新宿主实体是安全的——此处不在宿主的 update 上下文中）。
        entity.update(cx, |_, cx| {
            cx.spawn_in(window, async move |editor, cx| {
                let rows = work.await;
                cx.update(|_window, app| {
                    *policies_c.borrow_mut() = rows;
                    // 策略清单变了：对话框层挂宿主 render，通知宿主重绘即可见。
                    let _ = editor.update(app, |_, cx| cx.notify());
                })
                .ok();
            })
            .detach();
        });
    }

    /// 提交「＋ 新建分组」（名称非空才建；建后重载目录 + 同步勾选态）。
    ///
    /// 走服务层 `create_group`（与导航侧分组管理同一存储，建完导航栏立即可见——#7 闭环）；
    /// 未打开项目时输入行不渲染，此处仍按「无项目根」防御（项目级能力）。
    ///
    /// 对话框 UI 已不再提供建组入口（Header 只给分组下拉，建组统一在导航栏右键菜单），
    /// 但服务调用与单测保留——这是「同一存储」的唯一回归证据。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn submit_group_new(&self, window: &mut Window, cx: &mut App) {
        let name = self.group_new_name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let root = self.project_path.read(cx).value().trim().to_string();
        let project_path = if root.is_empty() {
            None
        } else {
            Some(root.as_str())
        };
        match DataSourceService::global().and_then(|s| s.create_group(&name, "", project_path)) {
            Ok(_) => {
                // 重载目录 + 同步勾选态（新组默认未勾选；多对多保存时以勾选态为准）。
                if let Ok(service) = DataSourceService::global() {
                    let groups = service.list_groups(if root.is_empty() {
                        None
                    } else {
                        Some(root.as_str())
                    });
                    *self.groups.borrow_mut() = groups;
                    self.sync_group_checks();
                    self.refresh_group_items(window, cx);
                }
                self.group_new_open.set(false);
                self.group_new_name
                    .update(cx, |s, cx| s.set_value(String::new(), window, cx));
                set_result(
                    &self.result,
                    ResultLevel::Success,
                    format!("已创建分组「{name}」"),
                );
            }
            Err(e) => {
                set_result(
                    &self.result,
                    ResultLevel::Error,
                    format!("创建分组失败：{e}"),
                );
            }
        }
    }

    /// 切换策略覆盖勾选（按策略类型增删）。
    /// 按**目标状态**设置策略覆盖（Switch 回调传的是“请求值”而非“取反”，决策 #84）。
    pub(crate) fn set_policy_override(&self, policy_type: &str, on: bool) {
        let mut keys = self.policy_override_keys.borrow_mut();
        let pos = keys.iter().position(|k| k == policy_type);
        match (on, pos) {
            (true, None) => keys.push(policy_type.to_string()),
            (false, Some(pos)) => {
                keys.remove(pos);
            }
            _ => {}
        }
    }

    /// 某个引用行是否展开（多跳链才有意义；纯 UI 态）。
    pub(crate) fn net_row_expanded(&self, id: &str) -> bool {
        self.net_expanded.borrow().iter().any(|s| s == id)
    }

    /// 重新计算「每个引用行」的展开视图（目录刷新 / 引用增删改序时调用）。
    ///
    /// 解析在状态里做一次：《render 是纯读路径》，不能在 render 里读 JSON。
    /// 列表接口的 `config` 已脱敏（置空），所以按名称走 `network_config_detail_by_name`
    /// 取**这一条**的明文——只对当前引用的几行查，不整目录解密。
    pub(crate) fn refresh_network_rows(&self, _cx: &App) {
        let refs = self.network_refs.borrow().clone();
        if refs.is_empty() {
            self.network_rows.borrow_mut().clear();
            return;
        }
        let Some(rt) = crate::services::rt::runtime() else {
            return;
        };
        let Ok(service) = DataSourceService::global() else {
            return;
        };
        let list = self.network_list.borrow().clone();
        let auth_list = self.auth_list.borrow().clone();
        let rows = rt.block_on(async {
            let mut out = Vec::with_capacity(refs.len());
            for r in &refs {
                let cfg = list.iter().find(|c| c.id == r.id).cloned();
                let mut imported = false;
                let mut hop_ids: Vec<String> = Vec::new();
                let route = match cfg {
                    None => None,
                    Some(c) => {
                        imported = c.source_id.is_some() || c.snapshot_at.is_some();
                        if c.network_type.eq_ignore_ascii_case("chain") {
                            hop_ids = service.chain_hop_ids(&c.id).await.unwrap_or_default();
                        }
                        let detail = match c.name.as_deref() {
                            Some(name) => {
                                service.network_config_detail_by_name(name).await.ok().flatten()
                            }
                            None => None,
                        };
                        let full = match detail {
                            Some((network_type, config)) => NetworkConfig {
                                network_type,
                                config,
                                ..c
                            },
                            // 档案在目录里但读不到明文（旧表未迁移 / 读失败）：如实显示失败态。
                            None => NetworkConfig {
                                config: String::new(),
                                ..c
                            },
                        };
                        let auth_name = full.auth_config_id.as_deref().and_then(|id| {
                            auth_list
                                .iter()
                                .find(|a| a.id == id)
                                .and_then(|a| a.name.clone())
                        });
                        Some(network_route_view(&full, auth_name.as_deref()))
                    }
                };
                out.push(NetRowView {
                    id: r.id.clone(),
                    name: r.name.clone(),
                    enabled: r.enabled,
                    route,
                    imported,
                    hop_ids,
                });
            }
            out
        });
        *self.network_rows.borrow_mut() = rows;
        // 自建链「＋ 添加跳」的候选：只取展示字段（README：资源表里 props 带凭据，不能过 UI）。
        if let Ok(res) = rt.block_on(service.list_net_resource_summaries()) {
            *self.net_resources.borrow_mut() = res
                .into_iter()
                .map(|(id, name, kind, host, port)| RefEntry {
                    id,
                    name,
                    kind: network_kind_text(resource_kind_type(&kind)).to_string(),
                    note: format!("{host}:{port}"),
                })
                .collect();
        }
    }

    /// 两级测试：`key = None` 整链，`Some(node_id)` 截断到该节点（含其前所有启用行）。
    ///
    /// 真建隧道 + 探目标端口，全程在后台线程；完成后回主线程写结果并按 key 存进
    /// `net_tests`。引用一变就作废（见 `invalidate_net_tests`）。
    pub(crate) fn run_net_test_async(
        &self,
        key: Option<String>,
        entity: &Entity<H>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let map_key = key.clone().unwrap_or_default();
        let refs_json = {
            let refs = self.network_refs.borrow();
            let upto = key
                .as_ref()
                .and_then(|k| refs.iter().position(|r| &r.id == k))
                .map(|ix| &refs[..=ix])
                .unwrap_or(&refs[..]);
            network_refs_json(upto)
        };
        let target_url = self.url.read(cx).value().to_string();
        let driver = self
            .driver
            .read(cx)
            .selected_value()
            .cloned()
            .map(|v| v.to_string())
            .unwrap_or_default();
        let project_path = {
            let p = self.project_path.read(cx).value().to_string();
            if p.trim().is_empty() { None } else { Some(p) }
        };
        let conn_name = self.name.read(cx).value().to_string();
        let tests = Rc::clone(&self.net_tests);
        self.net_tests
            .borrow_mut()
            .insert(map_key.clone(), NetTestState::Running);
        entity.update(cx, |_, cx| {
            cx.notify();
            let work = cx.background_executor().spawn(async move {
                let Some(rt) = crate::services::rt::runtime() else {
                    return crate::services::connection_service::NetworkTestOutcome {
                        ok: false,
                        elapsed_ms: 0,
                        error: Some(tr("后端运行时未就绪").to_string()),
                    };
                };
                rt.block_on(crate::services::connection_service::test_network_refs(
                    refs_json.as_deref(),
                    project_path.as_deref(),
                    &target_url,
                    &driver,
                    &conn_name,
                ))
            });
            cx.spawn_in(window, async move |editor, cx| {
                let outcome = work.await;
                cx.update(|_window, app| {
                    tests.borrow_mut().insert(
                        map_key,
                        if outcome.ok {
                            NetTestState::Ok(outcome.elapsed_ms)
                        } else {
                            NetTestState::Err(
                                outcome
                                    .error
                                    .unwrap_or_else(|| tr("未知错误").to_string()),
                            )
                        },
                    );
                    let _ = editor.update(app, |_, cx| cx.notify());
                })
                .ok();
            })
            .detach();
        });
    }

    /// 读某个 key 的测试状态（无记录 = 未测）。
    pub(crate) fn net_test_state(&self, key: &str) -> Option<NetTestState> {
        self.net_tests.borrow().get(key).cloned()
    }

    /// 引用一变，全部测试结论作废（旧结论对应的不是现在这条链）。
    pub(crate) fn invalidate_net_tests(&self) {
        self.net_tests.borrow_mut().clear();
    }

    /// 单列大纲分组是否已折叠（缺省 = 展开；纯 UI 偏好，不落库）。
    pub fn section_collapsed(&self, id: &str) -> bool {
        self.collapsed_sections.borrow().iter().any(|s| s == id)
    }

    /// 折叠 / 展开大纲分组。
    pub fn toggle_section(&self, id: &str) {
        let mut list = self.collapsed_sections.borrow_mut();
        match list.iter().position(|s| s == id) {
            Some(pos) => {
                list.remove(pos);
            }
            None => list.push(id.to_string()),
        }
    }

    /// 按当前驱动刷新「认证方法」选项（数据源：`drivers.supported_auth_types`）。
    ///
    /// 驱动变化时调用（每帧检测驱动值）：选项变更后校正选中（值不在新选项 → 清空），
    /// 首次加载驱动时默认选中第一个方法（与驱动下拉“默认选中第一个实现”一致）。
    pub(crate) fn refresh_auth_method_items(
        &self,
        driver_value: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        *self.auth_method_loaded_for.borrow_mut() = Some(driver_value.to_string());
        let methods = self
            .resolve_driver(driver_value)
            .map(|d| driver_auth_types(d.supported_auth_types.as_deref()))
            .unwrap_or_default();
        let current = self
            .auth_method
            .read(cx)
            .selected_value()
            .cloned()
            .map(|v| v.to_string());
        let keep = current
            .as_ref()
            .map(|v| methods.iter().any(|m| m == v))
            .unwrap_or(false);
        let items: Vec<SharedString> = methods.iter().map(SharedString::from).collect();
        self.auth_method.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(items), window, cx)
        });
        if !keep {
            // 未选 / 失效：默认第一个；驱动未声明则清空（UI 显示禁用占位）。
            let next = methods.first().cloned().unwrap_or_default();
            set_select_value(&self.auth_method, &next, window, cx);
        }
    }

    /// 用分组目录刷新勾选列表（保留已勾选；新出现的分组默认未勾选）。
    pub(crate) fn sync_group_checks(&self) {
        let groups = self.groups.borrow();
        let mut checks = self.group_checks.borrow_mut();
        let old: Vec<(String, bool)> = checks.iter().map(|(id, _, c)| (id.clone(), *c)).collect();
        *checks = groups
            .iter()
            .map(|g| {
                let checked = old
                    .iter()
                    .find(|(id, _)| *id == g.id)
                    .map(|(_, c)| *c)
                    .unwrap_or(false);
                (g.id.clone(), g.name.clone(), checked)
            })
            .collect();
    }

    /// 刷新分组下拉的选项（目录变化时调用）：组名 + 末尾「未分组」，并按勾选态回填选中值。
    ///
    /// 分组是**项目级**能力：未打开项目时目录为空，下拉里只剩「未分组」（控件在 Header 里置灰）。
    pub(crate) fn refresh_group_items(&self, window: &mut Window, cx: &mut App) {
        let mut items: Vec<SharedString> = self
            .groups
            .borrow()
            .iter()
            .map(|g| SharedString::from(g.name.clone()))
            .collect();
        items.push(SharedString::from(GROUP_NONE_LABEL));
        self.group_sel
            .update(cx, |s, cx| s.set_items(SearchableVec::new(items), window, cx));
        self.sync_group_selection(window, cx);
    }

    /// 勾选态 → 下拉选中值（只在真的变化时写，避免每帧多一次 notify）。
    pub(crate) fn sync_group_selection(&self, window: &mut Window, cx: &mut App) {
        let selected = self
            .group_checks
            .borrow()
            .iter()
            .find(|(_, _, checked)| *checked)
            .map(|(_, name, _)| name.clone())
            .unwrap_or_else(|| GROUP_NONE_LABEL.to_string());
        let value = SharedString::from(selected);
        self.group_sel.update(cx, |s, cx| {
            if s.selected_value() != Some(&value) {
                s.set_selected_value(&value, window, cx);
            }
        });
    }

    /// 分组下拉确认：单选收敛勾选态（选中某个组 = 只勾它；选「未分组」= 全部清空）。
    ///
    /// 落库仍走 `group_checks`（`set_connection_groups` 只认勾选态），下拉只是编辑位。
    pub(crate) fn handle_group_confirm(&self, value: Option<&SharedString>) {
        let Some(name) = value.map(|v| v.to_string()) else {
            return;
        };
        let none = name == GROUP_NONE_LABEL;
        let mut all = self.group_checks.borrow_mut();
        for (_, group_name, checked) in all.iter_mut() {
            *checked = !none && *group_name == name;
        }
    }

    // ==================== 标签（芯片式编辑） ====================

    /// 当前标签（从 `tags_input` 逗号文本解析）：芯片渲染与加号弹层共用同一份口径。
    pub(crate) fn tag_values(&self, cx: &App) -> Vec<String> {
        helpers::parse_tags(self.tags_input.read(cx).value().as_ref())
    }

    /// 写回标签集合（只在真的变化时写，避免每帧多一次 notify）。
    pub(crate) fn set_tag_values(&self, tags: &[String], window: &mut Window, cx: &mut App) {
        let text = helpers::join_tags(tags);
        if self.tags_input.read(cx).value().as_ref() != text.as_str() {
            self.tags_input
                .update(cx, |s, cx| s.set_value(text, window, cx));
        }
    }

    /// 加一个标签（去空白、忽略重复与空串；顺序保持追加）。
    pub(crate) fn add_tag(&self, raw: &str, window: &mut Window, cx: &mut App) {
        let name = raw.trim();
        if name.is_empty() {
            return;
        }
        let mut tags = self.tag_values(cx);
        if tags.iter().any(|t| t == name) {
            return;
        }
        tags.push(name.to_string());
        self.set_tag_values(&tags, window, cx);
    }

    /// 删一个标签（按名精确移除；不存在则什么都不做）。
    pub(crate) fn remove_tag(&self, name: &str, window: &mut Window, cx: &mut App) {
        let mut tags = self.tag_values(cx);
        let before = tags.len();
        tags.retain(|t| t != name);
        if tags.len() != before {
            self.set_tag_values(&tags, window, cx);
        }
    }

    /// 提交加号弹层里的输入（回车 / 点「添加」）：写入标签并清空输入，方便连加。
    pub(crate) fn submit_tag_entry(&self, window: &mut Window, cx: &mut App) {
        let value = self.tag_entry.read(cx).value().to_string();
        self.add_tag(&value, window, cx);
        self.tag_entry
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
    }

    /// 刷新「已有标签」列表（元数据刷新 / 换项目后调用）：与导航检索是同一批 `connection_tags`。
    pub(crate) fn refresh_tag_suggestions(&self, window: &mut Window, cx: &mut App) {
        let Ok(service) = DataSourceService::global() else {
            return;
        };
        let root = self.project_path.read(cx).value().trim().to_string();
        let names = service.list_tag_names(if root.is_empty() {
            None
        } else {
            Some(root.as_str())
        });
        *self.tag_suggestions.borrow_mut() = names;
        let _ = window;
    }

    /// 换项目后重载分组目录（勾选态按新目录重建 + 下拉选项重建）。
    pub(crate) fn refresh_groups_for_project(&self, window: &mut Window, cx: &mut App) {
        let Ok(service) = DataSourceService::global() else {
            return;
        };
        let root = self.project_path.read(cx).value().trim().to_string();
        let groups = service.list_groups(if root.is_empty() {
            None
        } else {
            Some(root.as_str())
        });
        *self.groups.borrow_mut() = groups;
        self.sync_group_checks();
        self.refresh_group_items(window, cx);
    }

    /// 文件型数据库：系统文件选择器（打开 / 新建）→ 写回地址输入。
    ///
    /// - `create_new = false` → **打开**对话框（只能选已存在的文件）；
    /// - `create_new = true` → **保存**对话框（`prompt_for_new_path`：可输入新文件名）；
    ///   文件不存在则按驱动族创建（DuckDB 立即初始化；SQLite 空文件），已存在则直接引用（**不清空**，避免误损数据）。
    ///
    /// 上一版的教训：用打开对话框（Windows 带 `FOS_FILEMUSTEXIST`）当“新建”用，输入新文件名会被系统拒掉，
    /// 表现为“新建没实现”；且取消 / 失败都被静默吞掉，看起来像按钮没反应。现在三种结局都写结果行。
    pub(crate) fn pick_db_file(
        self: &Rc<Self>,
        create_new: bool,
        entity: Entity<H>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let target = self.url.clone();
        let result = self.result.clone();
        // 默认目录：当前地址的父目录（已有值时），否则工作目录。
        let current = target.read(cx).value().to_string();
        let start_dir = std::path::Path::new(current.trim())
            .parent()
            .filter(|p| p.is_dir())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| {
                std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
            });
        // 建议文件名按**驱动 id** 给（与 `is_file_db` 同一来源，避免“类型 / 驱动两套事实”
        // 在文件型下打架：DuckDB → `.duckdb`，SQLite / 其余 → `.db`）。
        let driver_value = self
            .driver
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default()
            .to_string();
        let driver_id = find_driver_by_value(&self.drivers.borrow(), &driver_value)
            .map(|d| d.id.clone())
            .unwrap_or_default();
        let suggested = new_db_file_suggested_name(&driver_id);
        if create_new {
            let receiver = cx.prompt_for_new_path(&start_dir, Some(suggested));
            window
                .spawn(cx, async move |cx| {
                    let (message, ok, value) = match receiver.await {
                        Ok(Ok(Some(path))) => create_new_db_file(&path, &driver_id),
                        Ok(Ok(None)) => ("已取消新建（地址保持原值）".to_string(), true, None),
                        Ok(Err(e)) => (format!("新建文件对话框失败：{e}"), false, None),
                        Err(_) => ("新建文件对话框无响应".to_string(), false, None),
                    };
                    apply_file_pick(&target, &result, value, message, ok, &entity, cx);
                })
                .detach();
        } else {
            let receiver = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("选择数据库文件".into()),
            });
            window
                .spawn(cx, async move |cx| {
                    let (message, ok, value) = match receiver.await {
                        Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                            Some(path) => {
                                let value = path.to_string_lossy().to_string();
                                (format!("已选择数据库文件：{value}"), true, Some(value))
                            }
                            None => ("已取消选择（地址保持原值）".to_string(), true, None),
                        },
                        Ok(Ok(None)) => ("已取消选择（地址保持原值）".to_string(), true, None),
                        Ok(Err(e)) => (format!("打开文件对话框失败：{e}"), false, None),
                        Err(_) => ("打开文件对话框无响应".to_string(), false, None),
                    };
                    apply_file_pick(&target, &result, value, message, ok, &entity, cx);
                })
                .detach();
        }
    }

    /// 侧栏选择数据库类型：更新选中、刷新 Header 驱动选项（该类型启用驱动、短名显示）
    /// 并默认选中第一个驱动。
    ///
    /// 类型下**无可用驱动**时拒绝切换并在结果行给出原因：驱动既可以内置，也可以由
    /// 驱动插件登记；没有登记的驱动 id 解析不到，选了也保存不了。
    pub fn select_type(&self, type_id: &str, window: &mut Window, cx: &mut App) {
        if !type_has_driver(&self.drivers.borrow(), type_id) {
            let name = self
                .types
                .borrow()
                .iter()
                .find(|t| t.id == type_id)
                .map(|t| t.name.clone())
                .unwrap_or_else(|| type_id.to_string());
            *self.result.borrow_mut() = Some(ResultLine::new(
                ResultLevel::Error,
                format!(
                    "「{name}」暂无可用驱动：请先在插件管理页安装并启用对应驱动插件；若已安装，检查该驱动是否登记成功（插件详情里的「驱动」段）"
                ),
            ));
            return;
        }
        let previous_type = self.selected_type.borrow().clone();
        *self.selected_type.borrow_mut() = type_id.to_string();
        let first_driver = enabled_drivers_of_type(&self.drivers.borrow(), type_id)
            .first()
            .cloned();
        // 换类型 = 换协议：旧 URI 的 scheme / 端口 / 库名都属于上一种库，先清掉再套新默认值。
        if previous_type != type_id
            && let Some(driver) = first_driver.as_ref() {
                self.reset_stale_endpoint(driver, window, cx);
            }
        // 规则 1（决策 #110）：新建文件型连接时地址默认 = 当前项目根（地址=本项目）。
        // 仅文件型（SQLite / DuckDB）适用——网络型的 URI 没有「本项目」语义；已填值不覆盖。
        if crate::services::data_source_service::is_file_db_driver(type_id)
            && self.url.read(cx).value().trim().is_empty()
        {
            let root = self.project_path.read(cx).value().to_string();
            if !root.trim().is_empty() {
                self.url.update(cx, |s, cx| s.set_value(root, window, cx));
            }
        }
        self.refresh_driver_items(window, cx);
        let first = first_driver.as_ref().map(driver_menu_label);
        match first {
            Some(name) => {
                set_select_value(&self.driver, &name, window, cx);
                self.refresh_auth_method_items(&name, window, cx);
            }
            None => set_select_value(&self.driver, "", window, cx),
        }
        // 切类型后强制下一次 render 重跑 URI → 字段同步：否则 (驱动 id, URI) 未变时
        // 会沿用上一种库的端口（实例：MySQL 3306 残留到 Oracle）。
        *self.fields_synced_for.borrow_mut() = None;
    }

    /// 按当前选中类型刷新驱动下拉选项（短名）；未选类型时置空（提示先在左侧选类型）。
    ///
    /// 选项变更后校正选中：当前值不在新选项中则清空（`set_items` 不会自动清理 selection，
    /// 会留下“下拉显示旧驱动但列表里没有”的不一致）。
    pub fn refresh_driver_items(&self, window: &mut Window, cx: &mut App) {
        let type_id = self.selected_type.borrow().clone();
        let names: Vec<SharedString> = if type_id.is_empty() {
            Vec::new()
        } else {
            enabled_drivers_of_type(&self.drivers.borrow(), &type_id)
                .iter()
                .map(|d| SharedString::from(driver_menu_label(d)))
                .collect()
        };
        let current = self.driver.read(cx).selected_value().cloned();
        let still_valid = current
            .as_ref()
            .map(|v| names.iter().any(|n| n.as_ref() == v.as_ref()))
            .unwrap_or(true);
        self.driver.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(names), window, cx)
        });
        if !still_valid {
            set_select_value(&self.driver, "", window, cx);
        }
    }

    /// 类型 / 驱动切换后，若现有 URI 的 scheme 与新驱动模板不一致，清掉地址与凭据。
    ///
    /// 实例：MySQL 草稿切 Oracle 后 URI 仍是 `mysql://…:3306/mysql`，端口与库名都是
    /// 上一种库的，保存后会拿 Oracle 驱动去连 MySQL 地址。返回是否发生了重置。
    pub(crate) fn reset_stale_endpoint(
        &self,
        driver: &Driver,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let url = self.url.read(cx).value().trim().to_string();
        if url.is_empty() || url_matches_driver_template(&url, driver.url_template.as_deref()) {
            return false;
        }
        self.url
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.user
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.pass
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        *self.fields_synced_for.borrow_mut() = None;
        *self.result.borrow_mut() = Some(ResultLine::new(
            ResultLevel::Info,
            format!(
                "已切换到「{}」，地址与凭据已按新驱动重置",
                driver_short_name(&driver.name)
            ),
        ));
        true
    }

    /// 解析下拉当前值对应的驱动：优先当前类型的启用驱动，其次全量目录
    /// （兼容旧草稿的完整名 / 跨类型回读）。
    pub fn resolve_driver(&self, value: &str) -> Option<Driver> {
        let drivers = self.drivers.borrow();
        let type_id = self.selected_type.borrow().clone();
        if !type_id.is_empty() {
            let pool = enabled_drivers_of_type(&drivers, &type_id);
            if let Some(d) = find_driver_by_value(&pool, value) {
                return Some(d.clone());
            }
        }
        find_driver_by_value(&drivers, value).cloned()
    }

    /// 取当前驱动的派生数据（表单字段 / 能力 / 认证方法）。
    ///
    /// 渲染期每帧都要用这三份数据，而它们来自驱动行的三段 JSON 声明——直接解析会每帧重复
    /// 反序列化（§14 #16）。这里按（驱动 id + 声明原文）缓存：声明不变就只克隆已解析结果，
    /// 声明变了（含切驱动、驱动目录刷新）自动重算。
    ///
    /// 与 `fields_synced_for` 同一约定：**`render` 是权威同步点**，事件回调只改状态。
    pub(crate) fn driver_derived(&self, driver: Option<&Driver>) -> DriverDerived {
        let key = driver.map(DriverDerived::cache_key).unwrap_or_default();
        if self.driver_derived.borrow().key == key {
            return self.driver_derived.borrow().clone();
        }
        let fresh = DriverDerived::resolve(driver);
        *self.driver_derived.borrow_mut() = fresh.clone();
        fresh
    }

    /// 某个驱动的来源 + 最近同步（D8d）；没记录 → `None`（界面写「尚未同步」，不编来源）
    pub(crate) fn driver_source(&self, driver_id: &str) -> Option<DriverSource> {
        self.driver_sources.borrow().get(driver_id).cloned()
    }

    /// 按驱动值（短名 / 完整名 / 驱动 id）选中驱动，并保证类型与下拉选项一致
    /// （编辑回读、草稿恢复共用）；返回命中的驱动。
    pub fn set_driver_by_value(
        &self,
        type_id: &str,
        value: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Driver> {
        if !type_id.is_empty() {
            *self.selected_type.borrow_mut() = type_id.to_string();
        }
        self.refresh_driver_items(window, cx);
        let mut hit = self.resolve_driver(value);
        // 旧草稿 / 仅给驱动值时类型可能为空：命中后补全类型并重建选项，保证下拉可显示。
        if let Some(d) = &hit
            && self.selected_type.borrow().is_empty() {
                *self.selected_type.borrow_mut() = d.type_id.clone();
                self.refresh_driver_items(window, cx);
                hit = self.resolve_driver(value).or(hit);
            }
        match &hit {
            Some(d) => {
                let short = driver_menu_label(d);
                set_select_value(&self.driver, &short, window, cx);
                // 驱动变了 → 认证方法选项跟着重建（与 render 的每帧检测互为兵兵）。
                self.refresh_auth_method_items(&short, window, cx);
            }
            None => set_select_value(&self.driver, "", window, cx),
        }
        // 驱动变了：下一次 render 必须重新从 URI 解析 host/port/database。
        *self.fields_synced_for.borrow_mut() = None;
        hit
    }

    /// 目录就绪后重放「编辑回读的驱动定位」（见 `pending_driver_value` 字段文档）。
    ///
    /// 只重放一次：命中即清空；目录仍为空（服务降级）则保留，等下次 `refresh_meta` 后再试。
    pub(crate) fn replay_pending_driver_locator(&self, window: &mut Window, cx: &mut App) {
        let Some(value) = self.pending_driver_value.borrow().clone() else {
            return;
        };
        if self.drivers.borrow().is_empty() {
            return;
        }
        *self.pending_driver_value.borrow_mut() = None;
        self.set_driver_by_value("", &value, window, cx);
    }

    /// 编辑回读：按连接 ID 预填全部 Tab 字段（协议链 / 驱动属性 / SSL / 策略覆盖 / 作用域 / 缓存路径）。
    ///
    /// `project_root`：项目侧（P_）连接只存在项目库里，回读必须带上项目根。
    pub(crate) fn load_for_edit(
        &self,
        id: &str,
        project_root: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(rt) = crate::services::rt::runtime() else {
            return;
        };
        let Ok(service) = DataSourceService::global() else {
            return;
        };
        let Ok(Some(ds)) = rt.block_on(service.get_with_project(id, project_root)) else {
            return;
        };

        self.name
            .update(cx, |s, cx| s.set_value(ds.name.clone(), window, cx));
        self.url
            .update(cx, |s, cx| s.set_value(reconstruct_url(&ds), window, cx));
        self.user.update(cx, |s, cx| {
            s.set_value(ds.username.clone().unwrap_or_default(), window, cx)
        });
        self.remark.update(cx, |s, cx| {
            s.set_value(ds.description.clone().unwrap_or_default(), window, cx)
        });
        self.cache_path.update(cx, |s, cx| {
            s.set_value(ds.metadata_path.clone().unwrap_or_default(), window, cx)
        });
        // 驱动回读：记录里的 db_type/driver_id 均为驱动 id（如 mysql_native）；
        // 反查得到类型与实现短名，先选类型再选驱动（下拉按类型过滤）。
        let did = if ds.db_type.is_empty() {
            ds.driver_id.clone().unwrap_or_default()
        } else {
            ds.db_type.clone()
        };
        if !did.is_empty() {
            let (tid, value) = {
                let drivers = self.drivers.borrow();
                find_driver_by_value(&drivers, &did)
                    .map(|d| (d.type_id.clone(), driver_menu_label(d)))
                    .unwrap_or((String::new(), did.clone()))
            };
            // 首帧之前调用时驱动目录为空（`refresh_meta` 还没跑）→ 定位必然失败；
            // 记下驱动值，等目录就绪后重放（否则左侧类型树无选中、驱动下拉为空）。
            let located = self.set_driver_by_value(&tid, &value, window, cx).is_some();
            *self.pending_driver_value.borrow_mut() =
                if located { None } else { Some(did.clone()) };
        }
        self.scope.update(cx, |s, cx| {
            s.set_selected_value(&SharedString::from(scope_label(&ds.scope)), window, cx)
        });
        // 认证方法：记录里为空但引用了认证配置时，用配置声明的方法（连接链路同样回退到它）。
        let auth_method_value = ds.auth_method.clone().or_else(|| {
            ds.auth_config_id.as_ref().and_then(|aid| {
                self.auth_list
                    .borrow()
                    .iter()
                    .find(|a| &a.id == aid)
                    .map(|a| a.auth_type.clone())
            })
        });
        if let Some(m) = auth_method_value {
            set_select_value(&self.auth_method, &m, window, cx);
        }

        // 标签：JSON 数组 → 逗号分隔文本（回显）；分组：读所属分组 id → 勾选。
        self.tags_input.update(cx, |s, cx| {
            s.set_value(tags_from_json(ds.tags.as_deref()), window, cx)
        });
        {
            // 分组是项目级数据：用回读时传入的项目根（而不是尚未预填的路径输入）。
            let ids = service.groups_of(id, project_root.filter(|p| !p.trim().is_empty()));
            let mut checks = self.group_checks.borrow_mut();
            for (gid, _name, checked) in checks.iter_mut() {
                *checked = ids.iter().any(|x| x == gid);
            }
        }

        // 引用选择：名称已存在于下拉选项中则选中（选项在 refresh_meta 后已就绪）。
        if let Some(aid) = &ds.auth_config_id
            && let Some(a) = self.auth_list.borrow().iter().find(|a| &a.id == aid)
                && let Some(n) = &a.name {
                    let n = n.clone();
                    self.auth_ref.update(cx, |s, cx| {
                        s.set_selected_value(&SharedString::from(n), window, cx)
                    });
                }
        // 决策 #136：只认 `network_refs`；为空即直连（不回退旧单值列，不做迁移）。
        {
            let rows = parse_saved_network_refs(ds.network_refs.as_deref());
            let list = self.network_list.borrow();
            *self.network_refs.borrow_mut() = rows
                .iter()
                .map(|r| DraftNetRef {
                    // 档案已删 / 目录未加载 → 名称为空，UI 显示占位；id 仍保留，
                    // 保存时原样写回（不因一次显示失败就静默丢引用）。
                    name: list
                        .iter()
                        .find(|c| c.id == r.node_id)
                        .and_then(|c| c.name.clone())
                        .unwrap_or_default(),
                    id: r.node_id.clone(),
                    enabled: r.enabled,
                })
                .collect();
            drop(list);
            // 版式迁移完成前，单值下拉只呈现首行。
            if let Some(first) = self
                .network_refs
                .borrow()
                .first()
                .map(|r| r.name.clone())
                .filter(|n| !n.is_empty())
            {
                self.network_ref.update(cx, |s, cx| {
                    s.set_selected_value(&SharedString::from(first), window, cx)
                });
            }
            // 回读后重算每个引用行的展开视图（目录已在 refresh_meta 就绪）。
            self.refresh_network_rows(cx);
        }
        if let Some(eid) = &ds.environment_id
            && let Some(e) = self.env_list.borrow().iter().find(|e| &e.id == eid) {
                let n = e.name.clone();
                self.env.update(cx, |s, cx| {
                    s.set_selected_value(&SharedString::from(n), window, cx)
                });
            }

        // 驱动属性（JSON → key-value 列表）。
        // **不造默认值**（§15）：库里没有就留空，由 render 的同步点按**驱动声明**填
        // （`drivers.driver_properties`）——以前这里会在空值塞一条 `connect_timeout`，
        // 而该键对 `mysql_native` 是未知参数（连接直接报错）。
        if let Some(props_json) = &ds.driver_properties
            && let Ok(map) =
                serde_json::from_str::<std::collections::BTreeMap<String, String>>(props_json)
            {
                *self.props.borrow_mut() = map.into_iter().collect();
            }
        // 刀 6：会话页的保活秒数从同一份 `props` 回读（单向：props → 输入框；
        // 保存时以会话页输入为准覆盖该键，见 `ClonedDialogState::collect`）。
        let keepalive_saved = self
            .props
            .borrow()
            .iter()
            .find(|(k, _)| k == connection::model::KEEPALIVE_IDLE_KEY)
            .map(|(_, v)| v.clone());
        if let Some(v) = keepalive_saved {
            self.session_keepalive
                .update(cx, |s, cx| s.set_value(v, window, cx));
        }

        // 高级选项：ssl / policy_overrides（`network_chain` 内联链已撤下，见架构 §14 #25）。
        // 「连接安全」卡片开关先复位为「关」：新表单 / 无 ssl 覆盖的连接都按默认收起，
        // 下面读到 ssl 子对象才置开（用户 2026-11-30 口径）。
        self.ssl_enabled.set(false);
        // 刀 13：查询前 SQL 先清空，再由下面的回读按实际值填充。
        // 为什么先清：连接可能压根没有 `advanced_options`（下面的 `if let` 整块不执行），
        // 而多行框里残留上一条连接的 SQL 比显示为空危险得多——用户看不见的旧值会被当真写下去。
        self.session_pre_query
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        // 刀 14：Bootstrap 与「忽略错误」同样先复位——上一条连接的建连脚本残留在框里，
        // 一旦保存就会写到这条连接上（而且它会在每次建连时真被执行）。
        self.session_bootstrap
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.session_bootstrap_ignore_errors.set(false);
        if let Some(adv) = &ds.advanced_options
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(adv) {
                if let Some(ssl) = v.get("ssl").and_then(|c| c.as_object()) {
                    if let Some(mode) = ssl.get("mode").and_then(|m| m.as_str()) {
                        let mode = mode.to_string();
                        self.ssl_mode.update(cx, |s, cx| {
                            s.set_selected_value(&SharedString::from(mode), window, cx)
                        });
                    }
                    if let Some(ca) = ssl.get("ca").and_then(|m| m.as_str()) {
                        let ca = ca.to_string();
                        self.ssl_ca.update(cx, |s, cx| s.set_value(ca, window, cx));
                    }
                    if let Some(cert) = ssl.get("cert").and_then(|m| m.as_str()) {
                        let cert = cert.to_string();
                        self.ssl_cert
                            .update(cx, |s, cx| s.set_value(cert, window, cx));
                    }
                    if let Some(key) = ssl.get("key").and_then(|m| m.as_str()) {
                        let key = key.to_string();
                        self.ssl_key
                            .update(cx, |s, cx| s.set_value(key, window, cx));
                    }
                    // 有 ssl 覆盖（模式或任一证书）→ 卡片置开；纯 `disable` 视同没配。
                    let mode_on = ssl
                        .get("mode")
                        .and_then(|m| m.as_str())
                        .map(|m| !m.is_empty() && m != "disable")
                        .unwrap_or(false);
                    let cert_on = ["ca", "cert", "key"].iter().any(|k| {
                        ssl.get(*k)
                            .and_then(|x| x.as_str())
                            .map(|s| !s.trim().is_empty())
                            .unwrap_or(false)
                    });
                    self.ssl_enabled.set(mode_on || cert_on);
                }
                if let Some(overrides) = v.get("policy_overrides").and_then(|c| c.as_array()) {
                    // 存的是策略类型（environment_policies.policy_type）；旧版本存的 6 项布尔键
                    // （read_only / no_ddl …）已不匹配现有策略清单，忽略即可（不报错）。
                    let keys: Vec<String> = overrides
                        .iter()
                        .filter_map(|o| o.as_str().map(|s| s.to_string()))
                        .collect();
                    *self.policy_override_keys.borrow_mut() = keys;
                }
                // P1 导航设置（2026-10-25）：回读连接级导航偏好（缺失回退默认 = 隐藏系统对象）。
                let nav = connection::model::NavigatorSettings::from_advanced_options(Some(adv));
                self.show_system_objects.set(nav.show_system_objects);
                // 刀 6：会话初始化的默认 schema 回读（缺省即空 = 不下发语句）。
                let session = connection::model::SessionSettings::from_advanced_options(Some(adv));
                if let Some(schema) = session.default_schema {
                    self.session_schema
                        .update(cx, |s, cx| s.set_value(schema, window, cx));
                }
                // 刀 13：查询前 SQL 回读（缺省即空 = 不注入；上面已先清空，这里只填有值的）。
                if let Some(pre) = session.pre_query_sql.clone() {
                    self.session_pre_query
                        .update(cx, |s, cx| s.set_value(pre, window, cx));
                }
                // 刀 14：Bootstrap SQL 与「忽略 SQL 错误」回读（缺省即空 / 关）。
                if let Some(bootstrap) = session.bootstrap_sql.clone() {
                    self.session_bootstrap
                        .update(cx, |s, cx| s.set_value(bootstrap, window, cx));
                }
                self.session_bootstrap_ignore_errors
                    .set(session.bootstrap_ignore_errors);
                // 刀 8：错误和超时的建连超时覆盖回读（缺省即空 = 继承全局）。
                // 这里**无条件**写回（含清空）：编辑态从 A 连接切到 B 连接时，
                // 输入框里不能残留 A 的覆盖值，否则保存会把 A 的超时写到 B 身上。
                let timeouts =
                    connection::model::TimeoutSettings::from_advanced_options(Some(adv));
                self.error_connect_ms.update(cx, |s, cx| {
                    s.set_value(
                        timeouts.connect_ms.map(|v| v.to_string()).unwrap_or_default(),
                        window,
                        cx,
                    )
                });
            }

        // 连接 options（第四行驱动附加项）：PG「显示所有数据库」/ Oracle「服务名·SID」。
        // 两个键互不干扰，缺失即默认值（改回默认也算一次真实修改，这里只读不改）。
        let (show_all, naming) = driver_options_from_json("", ds.options.as_deref());
        self.show_all_databases.set(show_all);
        self.oracle_naming.set(naming);
    }
}

/// 由受控 Entity 重建轻量视图（测试/保存按钮复用 collect）。
pub(crate) struct ClonedDialogState {
    remark: Entity<InputState>,
    auth_method: Entity<SelectState<SearchableVec<SharedString>>>,
    auth_ref: Entity<SelectState<SearchableVec<SharedString>>>,
    network_ref: Entity<SelectState<SearchableVec<SharedString>>>,
    /// 有序网络引用权威副本（与主状态共享同一 `Rc`）。
    network_refs: Rc<RefCell<Vec<DraftNetRef>>>,
    env: Entity<SelectState<SearchableVec<SharedString>>>,
    auth_list: Rc<RefCell<Vec<AuthConfig>>>,
    network_list: Rc<RefCell<Vec<NetworkConfig>>>,
    env_list: Rc<RefCell<Vec<Environment>>>,
    save_credentials: Rc<Cell<bool>>,
    show_system_objects: Rc<Cell<bool>>,
    /// 第四行附加项：PG「显示所有数据库」开关值（落 `options.show_all_databases`）。
    show_all_databases: Rc<Cell<bool>>,
    /// 第四行附加项：Oracle 命名方式（落 `options.oracle_naming`）。
    oracle_naming: Rc<Cell<OracleNaming>>,
    /// 「连接安全」卡片总开关（关 = 不写 ssl 覆盖）。
    ssl_enabled: Rc<Cell<bool>>,
    cache_path: Entity<InputState>,
    /// 「会话初始化」页：默认 schema（空 = 服务端 / 库默认，不下发语句）。
    session_schema: Entity<InputState>,
    /// 「会话初始化」页：保活空闲秒数（空 = 继承驱动默认；落 `driver_properties.keepalives_idle`）。
    session_keepalive: Entity<InputState>,
    /// 「会话初始化」页：查询前 SQL（多行；落 `advanced_options.session.pre_query_sql`）。
    session_pre_query: Entity<TextareaState>,
    /// 「会话初始化」页：Bootstrap SQL（多行；落 `advanced_options.session.bootstrap_sql`）。
    /// 建连成功后执行一次（首连 + 每次重连），与上面的查询前 SQL 是两件事。
    session_bootstrap: Entity<TextareaState>,
    /// 「会话初始化」页：Bootstrap 失败是否放过（落 `session.bootstrap_ignore_errors`）。
    session_bootstrap_ignore_errors: Rc<Cell<bool>>,
    /// 「错误和超时」页：建连超时毫秒（空 = 继承全局；落 `advanced_options.timeouts.connect_ms`）。
    error_connect_ms: Entity<InputState>,
    props: Rc<RefCell<Vec<(String, String)>>>,
    // ---- Phase C ----
    scope: Entity<SelectState<SearchableVec<SharedString>>>,
    ssl_mode: Entity<SelectState<SearchableVec<SharedString>>>,
    ssl_ca: Entity<InputState>,
    ssl_cert: Entity<InputState>,
    ssl_key: Entity<InputState>,
    policy_override_keys: Rc<RefCell<Vec<String>>>,
    /// 驱动目录（drivers 表）：将下拉显示的驱动短名解析为驱动 id（db_type / driver_id 落库）。
    drivers: Rc<RefCell<Vec<Driver>>>,
    /// 当前选中的数据库类型（驱动反查先去该类型下匹配，避免跨类型短名歧义）。
    selected_type: Rc<RefCell<String>>,
    /// 标签输入（逗号分隔文本；collect 解析为 JSON 数组写入 `tags`）。
    tags_input: Entity<InputState>,
}

impl<H: 'static> ConnectionDialogState<H> {
    /// 用**当前表单**构造保存输入（`None` = 表单还不完整 / 驱动未定）。
    ///
    /// 只服务一件事（刀 9b）：在 render 里「驱动已解析 + 驱动属性默认值已同步」之后取
    /// **保存指纹基线**。之所以走这条而不是自己拼一份快照：它和「保存并退出」用的是
    /// 同一条装配路径（`cloned_state` + `collect`），所以基线天然等于"这一刻点保存会写出什么"，
    /// 不会出现两套口径（漏一个字段就等于改了却不落盘）。
    pub(crate) fn collect_current(self: &Rc<Self>, cx: &mut App) -> Option<DataSourceSaveInput> {
        let cloned = Self::cloned_state(
            self.name.clone(),
            self.url.clone(),
            self.user.clone(),
            self.pass.clone(),
            self.driver.clone(),
            self.remark.clone(),
            self.auth_method.clone(),
            self.auth_ref.clone(),
            self.network_ref.clone(),
            self.network_refs.clone(),
            self.env.clone(),
            self.auth_list.clone(),
            self.network_list.clone(),
            self.env_list.clone(),
            self.save_credentials.clone(),
            self.show_system_objects.clone(),
            self.show_all_databases.clone(),
            self.oracle_naming.clone(),
            self.ssl_enabled.clone(),
            self.cache_path.clone(),
            self.session_schema.clone(),
            self.session_keepalive.clone(),
            self.session_pre_query.clone(),
            self.session_bootstrap.clone(),
            self.session_bootstrap_ignore_errors.clone(),
            self.error_connect_ms.clone(),
            self.props.clone(),
            self.scope.clone(),
            self.ssl_mode.clone(),
            self.ssl_ca.clone(),
            self.ssl_cert.clone(),
            self.ssl_key.clone(),
            self.policy_override_keys.clone(),
            self.drivers.clone(),
            self.selected_type.clone(),
            self.tags_input.clone(),
        );
        cloned.collect(
            &self.name,
            &self.driver,
            &self.url,
            &self.host_input,
            &self.port_input,
            &self.db_input,
            &self.user,
            &self.pass,
            cx,
        )
    }

    pub(crate) fn cloned_state(
        _name: Entity<InputState>,
        _url: Entity<InputState>,
        _user: Entity<InputState>,
        _pass: Entity<InputState>,
        _driver: Entity<SelectState<SearchableVec<SharedString>>>,
        remark: Entity<InputState>,
        auth_method: Entity<SelectState<SearchableVec<SharedString>>>,
        auth_ref: Entity<SelectState<SearchableVec<SharedString>>>,
        network_ref: Entity<SelectState<SearchableVec<SharedString>>>,
        network_refs: Rc<RefCell<Vec<DraftNetRef>>>,
        env: Entity<SelectState<SearchableVec<SharedString>>>,
        auth_list: Rc<RefCell<Vec<AuthConfig>>>,
        network_list: Rc<RefCell<Vec<NetworkConfig>>>,
        env_list: Rc<RefCell<Vec<Environment>>>,
        save_credentials: Rc<Cell<bool>>,
        show_system_objects: Rc<Cell<bool>>,
        show_all_databases: Rc<Cell<bool>>,
        oracle_naming: Rc<Cell<OracleNaming>>,
        ssl_enabled: Rc<Cell<bool>>,
        cache_path: Entity<InputState>,
        session_schema: Entity<InputState>,
        session_keepalive: Entity<InputState>,
        session_pre_query: Entity<TextareaState>,
        session_bootstrap: Entity<TextareaState>,
        session_bootstrap_ignore_errors: Rc<Cell<bool>>,
        error_connect_ms: Entity<InputState>,
        props: Rc<RefCell<Vec<(String, String)>>>,
        scope: Entity<SelectState<SearchableVec<SharedString>>>,
        ssl_mode: Entity<SelectState<SearchableVec<SharedString>>>,
        ssl_ca: Entity<InputState>,
        ssl_cert: Entity<InputState>,
        ssl_key: Entity<InputState>,
        policy_override_keys: Rc<RefCell<Vec<String>>>,
        drivers: Rc<RefCell<Vec<Driver>>>,
        selected_type: Rc<RefCell<String>>,
        tags_input: Entity<InputState>,
    ) -> ClonedDialogState {
        ClonedDialogState {
            remark,
            auth_method,
            auth_ref,
            network_ref,
            network_refs,
            env,
            auth_list,
            network_list,
            env_list,
            save_credentials,
            show_system_objects,
            show_all_databases,
            oracle_naming,
            ssl_enabled,
            cache_path,
            session_schema,
            session_keepalive,
            session_pre_query,
            session_bootstrap,
            session_bootstrap_ignore_errors,
            error_connect_ms,
            props,
            scope,
            ssl_mode,
            ssl_ca,
            ssl_cert,
            ssl_key,
            policy_override_keys,
            drivers,
            selected_type,
            tags_input,
        }
    }
}

impl ClonedDialogState {
    pub(crate) fn collect(
        &self,
        name: &Entity<InputState>,
        driver: &Entity<SelectState<SearchableVec<SharedString>>>,
        url: &Entity<InputState>,
        host: &Entity<InputState>,
        port: &Entity<InputState>,
        db: &Entity<InputState>,
        user: &Entity<InputState>,
        pass: &Entity<InputState>,
        cx: &mut App,
    ) -> Option<DataSourceSaveInput> {
        // db_type 承载驱动 id（引擎 registry key）；下拉显示的是驱动实现短名（如 sqlx），
        // 此处先用当前类型下驱动解析，再回退全量目录（兼容完整名 / 手输值）。
        let driver_value = driver
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default();
        let selected_driver = {
            let drivers = self.drivers.borrow();
            let type_id = self.selected_type.borrow().clone();
            let scoped = if type_id.is_empty() {
                None
            } else {
                find_driver_by_value(&enabled_drivers_of_type(&drivers, &type_id), &driver_value)
                    .cloned()
            };
            scoped.or_else(|| {
                // 回退全量目录（兼容完整名 / 手输值）时同样要求驱动启用——
                // 否则可能拿一个被禁用的驱动落库，后续连接必然失败。
                let enabled: Vec<Driver> = drivers.iter().filter(|d| d.enabled).cloned().collect();
                find_driver_by_value(&enabled, &driver_value).cloned()
            })
        };
        let db_type = selected_driver
            .as_ref()
            .map(|d| d.id.clone())
            .unwrap_or_else(|| driver_value.to_string());
        if db_type.is_empty() {
            return None;
        }
        // 文件型（SQLite / DuckDB）没有凭据 / 网络 / TLS 语义：表单里从上个类型残留的用户名、
        // 密码、认证引用、SSL 覆盖一律不落库（避免“文件库带着 mysql 凭据”这类脏数据）。
        let is_file = crate::services::data_source_service::is_file_db_driver(&db_type);
        let name = name.read(cx).value().to_string();
        // 地址唯一口径（决策 #110）：**字段是权威**，URI 由字段重建（文件型原样返回）。
        // 不能直接读 URI 输入框：那是派生展示，用户根本没在编辑它。
        let url = helpers::url_from_fields(
            selected_driver.as_ref(),
            &url.read(cx).value(),
            &host.read(cx).value(),
            &port.read(cx).value(),
            &db.read(cx).value(),
        );
        if name.trim().is_empty() || url.trim().is_empty() {
            return None;
        }
        let username = {
            let v = user.read(cx).value().to_string();
            if v.trim().is_empty() {
                None
            } else {
                Some(v.trim().to_string())
            }
        };
        let password = {
            let v = pass.read(cx).value().to_string();
            if v.is_empty() {
                None
            } else {
                Some(v)
            }
        };
        let auth_config_id = self
            .auth_ref
            .read(cx)
            .selected_value()
            .cloned()
            .and_then(|n| {
                self.auth_list
                    .borrow()
                    .iter()
                    .find(|a| a.name.as_deref() == Some(n.as_str()))
                    .map(|a| a.id.clone())
            });
        // 决策 #136：只写有序 `network_refs`，不再写单值列（不双写）。
        // 单值下拉是首行视图：值与权威副本首行一致则整段保留，否则整表替换为单行。
        let network_refs = {
            let selected = self
                .network_ref
                .read(cx)
                .selected_value()
                .cloned()
                .map(|v| v.to_string())
                .filter(|n| !n.is_empty());
            let mut current = self.network_refs.borrow_mut();
            if current.is_empty()
                || selected.as_deref() != current.first().map(|r| r.name.as_str())
            {
                *current = match selected {
                    Some(name) => {
                        let id = self
                            .network_list
                            .borrow()
                            .iter()
                            .find(|c| c.name.as_deref() == Some(name.as_str()))
                            .map(|c| c.id.clone())
                            .unwrap_or_default();
                        vec![DraftNetRef {
                            id,
                            name,
                            enabled: true,
                        }]
                    }
                    None => Vec::new(),
                };
            }
            network_refs_json(&current)
        };
        let environment_id = self.env.read(cx).selected_value().cloned().and_then(|n| {
            self.env_list
                .borrow()
                .iter()
                .find(|e| e.name == n.as_str())
                .map(|e| e.id.clone())
        });
        // 刀 6 保活：`driver_properties.keepalives_idle`（秒）。键名必须是下划线形态——
        // `tokio-postgres` 的配置解析只认 `keepalives_idle`，写成驼峰 `keepalivesIdle`
        // 会落到「未知键 → UnknownOption」分支，连接直接失败（vendor tokio-postgres config.rs）。
        // 会话页与驱动属性页共用同一份 `props`：会话页留空 = 不干预（保留属性页手填值）。
        let keepalive_now = self.session_keepalive.read(cx).value().trim().to_string();
        let mut props_rows = self.props.borrow().clone();
        if !keepalive_now.is_empty() && keepalive_now.chars().all(|c| c.is_ascii_digit()) {
            props_rows.retain(|(k, _)| k != connection::model::KEEPALIVE_IDLE_KEY);
            props_rows.push((
                connection::model::KEEPALIVE_IDLE_KEY.to_string(),
                keepalive_now,
            ));
        }
        let driver_properties = if props_rows.is_empty() {
            None
        } else {
            let map: std::collections::BTreeMap<String, String> =
                props_rows.iter().cloned().collect();
            serde_json::to_string(&map).ok()
        };
        // DuckDB 缓存路径 → metadata_path 落库（非空时）。
        let metadata_path = {
            let v = self.cache_path.read(cx).value().to_string();
            if v.trim().is_empty() {
                None
            } else {
                Some(v.trim().to_string())
            }
        };
        // 作用域（UI 标签 → ConnectionScope）。空值不是「全局」而是「没选过」→ 新建默认「仅项目」：
        // 与渲染、草稿快照共用 `scope_label_or_default`，避免“界面显示项目、落库仅全局”。
        let scope_label_raw = self
            .scope
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default();
        let scope = scope_from_label(&scope_label_or_default(&scope_label_raw));
        // 高级选项组装：ssl + policy_overrides 合并为一个 JSON。
        let mut adv = serde_json::Map::new();
        let ssl_mode = self
            .ssl_mode
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default()
            .to_string();
        // SSL 覆盖仅当驱动声明 ssl 时落库（卡片同规则显示；上个驱动残留的模式不写入）。
        let driver_declares_ssl = selected_driver
            .as_ref()
            .map(|d| {
                driver_auth_types(d.supported_auth_types.as_deref())
                    .iter()
                    .any(|m| m == "ssl")
            })
            .unwrap_or(false);
        if driver_declares_ssl && self.ssl_enabled.get() && !ssl_mode.is_empty() && ssl_mode != "disable" {
            let mut ssl = serde_json::Map::new();
            ssl.insert("mode".into(), serde_json::json!(ssl_mode));
            let ca = self.ssl_ca.read(cx).value().to_string();
            if !ca.trim().is_empty() {
                ssl.insert("ca".into(), serde_json::json!(ca.trim()));
            }
            let cert = self.ssl_cert.read(cx).value().to_string();
            if !cert.trim().is_empty() {
                ssl.insert("cert".into(), serde_json::json!(cert.trim()));
            }
            let key = self.ssl_key.read(cx).value().to_string();
            if !key.trim().is_empty() {
                ssl.insert("key".into(), serde_json::json!(key.trim()));
            }
            adv.insert("ssl".into(), serde_json::Value::Object(ssl));
        }
        // 策略覆盖：直接落已勾选的策略类型（environment_policies.policy_type）。
        let overrides: Vec<serde_json::Value> = self
            .policy_override_keys
            .borrow()
            .iter()
            .map(|k| serde_json::json!(k))
            .collect();
        if !overrides.is_empty() {
            adv.insert(
                "policy_overrides".into(),
                serde_json::Value::Array(overrides),
            );
        }
        // P1 导航设置（2026-10-25）：连接级导航偏好写入 `navigator` 子对象。
        adv.insert(
            "navigator".into(),
            serde_json::to_value(NavigatorSettings {
                show_system_objects: self.show_system_objects.get(),
                ..Default::default()
            })
            .unwrap_or_else(|_| serde_json::json!({})),
        );
        // 刀 6 会话初始化：默认 schema → `advanced_options.session.default_schema`。
        // 刀 13 同处补查询前 SQL → `advanced_options.session.pre_query_sql`。
        // 走模型层合并而不是直接 insert，保证「清空 = 移除 session 键」与读取侧同源
        // （写 `null` 会让 `from_advanced_options` 与后续 `session` 子键都变得含糊）。
        {
            let schema_now = self.session_schema.read(cx).value().trim().to_string();
            // 只去首尾空白：中间的换行是用户的排版（多语句 / `--` 注释），不能压成一行。
            let pre_query_now = self.session_pre_query.read(cx).value().trim().to_string();
            // 刀 14：Bootstrap 同样只去首尾空白（多句之间的换行与 `;` 交给切分器）。
            let bootstrap_now = self.session_bootstrap.read(cx).value().trim().to_string();
            let raw = serde_json::Value::Object(adv.clone()).to_string();
            let mut session = connection::model::SessionSettings::from_advanced_options(Some(&raw));
            session.default_schema = if schema_now.is_empty() {
                None
            } else {
                Some(schema_now)
            };
            session.pre_query_sql = if pre_query_now.is_empty() {
                None
            } else {
                Some(pre_query_now)
            };
            // 「忽略 SQL 错误」只在真配了 Bootstrap 时才算设置（没配却留 true = 假开关）。
            let bootstrap_set = !bootstrap_now.is_empty();
            session.bootstrap_sql = if bootstrap_set {
                Some(bootstrap_now)
            } else {
                None
            };
            session.bootstrap_ignore_errors = self.session_bootstrap_ignore_errors.get() && bootstrap_set;
            if let Some(next) = session.apply_to_advanced_options(Some(&raw)) {
                adv = serde_json::from_str::<serde_json::Value>(&next)
                    .ok()
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default();
            }
        }
        // 刀 8 错误和超时：建连超时覆盖 → `advanced_options.timeouts.connect_ms`。
        // 同上走模型层合并：空白 / 非数字 / 0 一律「继承全局」（移除 timeouts 键）。
        {
            let ms_now = self
                .error_connect_ms
                .read(cx)
                .value()
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|v| *v > 0);
            let raw = serde_json::Value::Object(adv.clone()).to_string();
            let mut timeouts =
                connection::model::TimeoutSettings::from_advanced_options(Some(&raw));
            timeouts.connect_ms = ms_now;
            if let Some(next) = timeouts.apply_to_advanced_options(Some(&raw)) {
                adv = serde_json::from_str::<serde_json::Value>(&next)
                    .ok()
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default();
            }
        }
        let advanced_options = if adv.is_empty() {
            None
        } else {
            Some(serde_json::Value::Object(adv).to_string())
        };
        let mut out = DataSourceSaveInput {
            name: name.trim().to_string(),
            db_type: db_type.to_string(),
            url: url.trim().to_string(),
            username,
            password,
            scope,
            description: {
                let r = self.remark.read(cx).value().to_string();
                if r.trim().is_empty() {
                    None
                } else {
                    Some(r.trim().to_string())
                }
            },
            tags: tags_to_json(self.tags_input.read(cx).value().as_ref()),
            driver_id: selected_driver.as_ref().map(|d| d.id.clone()),
            environment_id,
            auth_config_id,
            auth_method: {
                let v = self
                    .auth_method
                    .read(cx)
                    .selected_value()
                    .cloned()
                    .unwrap_or_default()
                    .to_string();
                if v.trim().is_empty() {
                    None
                } else {
                    Some(v)
                }
            },
            network_config_id: None,
            // 刀 3：有序引用成为唯一落库形态（旧单值列不再写入）。
            network_refs,
            driver_properties,
            advanced_options,
            // 第四行驱动附加项 → 连接 `options` JSON（用户 2026-11-30：只做 UI + 落 options，
            // 后端消费行为——PG 列全部库 / Oracle SID 连串——下一轮再接）。
            options: driver_options_json(
                selected_driver.as_ref().map(|d| d.type_id.as_str()).unwrap_or(""),
                self.show_all_databases.get(),
                self.oracle_naming.get(),
            ),
            // P0-4（2026-10-24）：表单「保存凭据」开关——关 = 密码不落库
            // （对齐 DBeaver `setSavePassword(false)`）。
            save_password: Some(self.save_credentials.get()),
            schema_name: None,
            metadata_path,
        };
        // 文件型（SQLite / DuckDB）没有凭据 / 网络 / TLS 语义：表单里从上个类型残留的值
        // 一律不落库（避免“文件库带着 mysql 凭据”这类脏数据）。
        if is_file {
            strip_file_db_noise(&mut out);
        }
        Some(out)
    }

    /// 草稿快照 → 保存输入（「保存并退出」批量提交用；与 [`Self::collect`] 同一口径，
    /// 但字段全部来自暂存条目而非表单——批量提交时条目不在光标位，不能读表单控件）。
    ///
    /// 返回 `None` 表示条目不完整（缺驱动 / 名称 / 地址），调用方据 `ConnectionDraft` 字段
    /// 具体提示缺什么。引用类字段（认证 / 网络档案 / 环境）存的是**名字**，在此解析为 ID。
    pub(crate) fn draft_to_save_input(&self, d: &ConnectionDraft) -> Option<DataSourceSaveInput> {
        // 与 collect 同一校验：驱动 id / 名称 / 地址任一为空即不可提交。
        if d.driver_id.is_empty() || d.name.trim().is_empty() || d.url.trim().is_empty() {
            return None;
        }
        let is_file = crate::services::data_source_service::is_file_db_driver(&d.driver_id);
        let username = if d.user.trim().is_empty() {
            None
        } else {
            Some(d.user.trim().to_string())
        };
        let password = if d.pass.is_empty() {
            None
        } else {
            Some(d.pass.clone())
        };
        // 引用档案：名字 → ID（列表在对话框内已加载；批量提交在后台只带解析后的 ID 过线）。
        let auth_config_id = d.auth_ref.as_deref().and_then(|n| {
            self.auth_list
                .borrow()
                .iter()
                .find(|a| a.name.as_deref() == Some(n))
                .map(|a| a.id.clone())
        });
        let environment_id = d.env.as_deref().and_then(|n| {
            self.env_list
                .borrow()
                .iter()
                .find(|e| e.name == n)
                .map(|e| e.id.clone())
        });
        // 刀 6 会话初始化（与 collect 同口径）：
        // 保活秒数并入驱动属性表（键名只认下划线 `keepalives_idle`），默认 schema 进 `session` 子对象。
        let keepalive_now = d.session_keepalive.trim().to_string();
        let mut props_rows = d.props.clone();
        if !keepalive_now.is_empty() && keepalive_now.chars().all(|c| c.is_ascii_digit()) {
            props_rows.retain(|(k, _)| k != connection::model::KEEPALIVE_IDLE_KEY);
            props_rows.push((
                connection::model::KEEPALIVE_IDLE_KEY.to_string(),
                keepalive_now,
            ));
        }
        let driver_properties = if props_rows.is_empty() {
            None
        } else {
            let map: std::collections::BTreeMap<String, String> =
                props_rows.iter().cloned().collect();
            serde_json::to_string(&map).ok()
        };
        // 高级选项组装（与 collect 同规则）：SSL 覆盖仅当驱动声明 ssl 时落库；策略覆盖落已勾选的类型。
        let mut adv = serde_json::Map::new();
        let driver_declares_ssl = self
            .drivers
            .borrow()
            .iter()
            .find(|dr| dr.id == d.driver_id)
            .map(|dr| {
                driver_auth_types(dr.supported_auth_types.as_deref())
                    .iter()
                    .any(|m| m == "ssl")
            })
            .unwrap_or(false);
        if driver_declares_ssl && d.ssl_enabled && !d.ssl_mode.is_empty() && d.ssl_mode != "disable" {
            let mut ssl = serde_json::Map::new();
            ssl.insert("mode".into(), serde_json::json!(d.ssl_mode));
            if !d.ssl_ca.trim().is_empty() {
                ssl.insert("ca".into(), serde_json::json!(d.ssl_ca.trim()));
            }
            if !d.ssl_cert.trim().is_empty() {
                ssl.insert("cert".into(), serde_json::json!(d.ssl_cert.trim()));
            }
            if !d.ssl_key.trim().is_empty() {
                ssl.insert("key".into(), serde_json::json!(d.ssl_key.trim()));
            }
            adv.insert("ssl".into(), serde_json::Value::Object(ssl));
        }
        let overrides: Vec<serde_json::Value> = d
            .sec_overrides
            .iter()
            .map(|k| serde_json::json!(k))
            .collect();
        if !overrides.is_empty() {
            adv.insert(
                "policy_overrides".into(),
                serde_json::Value::Array(overrides),
            );
        }
        // P1 导航设置（2026-10-25）：连接级导航偏好写入 `navigator` 子对象
        // （serde 全字段序列化，二期 hide_schemas 等开开关后自动带上）。
        adv.insert(
            "navigator".into(),
            serde_json::to_value(NavigatorSettings {
                show_system_objects: d.show_system_objects,
                ..Default::default()
            })
            .unwrap_or_else(|_| serde_json::json!({})),
        );
        // 刀 6 会话初始化：默认 schema → `advanced_options.session.default_schema`
        // 刀 13 同处补查询前 SQL、刀 14 再补 Bootstrap SQL；与 collect 同一模型层合并（清空 = 移除键）。
        {
            let schema_now = d.session_schema.trim().to_string();
            let pre_query_now = d.session_pre_query.trim().to_string();
            // Bootstrap 与查询前 SQL 分别从草稿的两个字段取：草稿里少一个字段，
            // 「暂存一趟再保存」就会把那一项静默抹掉。
            let bootstrap_now = d.session_bootstrap.trim().to_string();
            let raw = serde_json::Value::Object(adv.clone()).to_string();
            let mut session = connection::model::SessionSettings::from_advanced_options(Some(&raw));
            session.default_schema = if schema_now.is_empty() {
                None
            } else {
                Some(schema_now)
            };
            session.pre_query_sql = if pre_query_now.is_empty() {
                None
            } else {
                Some(pre_query_now)
            };
            let bootstrap_set = !bootstrap_now.is_empty();
            session.bootstrap_sql = if bootstrap_set {
                Some(bootstrap_now)
            } else {
                None
            };
            session.bootstrap_ignore_errors = d.session_bootstrap_ignore_errors && bootstrap_set;
            if let Some(next) = session.apply_to_advanced_options(Some(&raw)) {
                adv = serde_json::from_str::<serde_json::Value>(&next)
                    .ok()
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default();
            }
        }
        // 刀 8 错误和超时：建连超时覆盖（与 collect 同一模型层合并；清空 = 移除键）。
        {
            let ms_now = d
                .error_connect_ms
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|v| *v > 0);
            let raw = serde_json::Value::Object(adv.clone()).to_string();
            let mut timeouts =
                connection::model::TimeoutSettings::from_advanced_options(Some(&raw));
            timeouts.connect_ms = ms_now;
            if let Some(next) = timeouts.apply_to_advanced_options(Some(&raw)) {
                adv = serde_json::from_str::<serde_json::Value>(&next)
                    .ok()
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default();
            }
        }
        let advanced_options = if adv.is_empty() {
            None
        } else {
            Some(serde_json::Value::Object(adv).to_string())
        };
        let mut out = DataSourceSaveInput {
            name: d.name.trim().to_string(),
            db_type: d.driver_id.clone(),
            url: d.url.trim().to_string(),
            username,
            password,
            scope: scope_from_label(&scope_label_or_default(&d.scope)),
            description: if d.remark.trim().is_empty() {
                None
            } else {
                Some(d.remark.trim().to_string())
            },
            tags: tags_to_json(&d.tags),
            driver_id: Some(d.driver_id.clone()),
            environment_id,
            auth_config_id,
            auth_method: if d.auth_method.trim().is_empty() {
                None
            } else {
                Some(d.auth_method.clone())
            },
            network_config_id: None,
            // 刀 3：草稿的有序行 → JSON（只留有效 id，保序）。
            network_refs: network_refs_json(&d.network_refs),
            driver_properties,
            advanced_options,
            // 第四行驱动附加项（与表单路径同一组装口径；类型取草稿里的库类型 id）。
            options: driver_options_json(
                &d.type_id,
                d.show_all_databases,
                d.oracle_naming,
            ),
            save_password: Some(d.save_credentials),
            schema_name: None,
            metadata_path: if d.cache_path.trim().is_empty() {
                None
            } else {
                Some(d.cache_path.trim().to_string())
            },
        };
        if is_file {
            strip_file_db_noise(&mut out);
        }
        Some(out)
    }
}

/// 回读 `network_refs` JSON → 引用行（显示容错：坏 JSON 视为无引用）。
///
/// 与执行侧 [`crate::services::connection_service::resolve_network_method_from_refs`] 的严格
/// 口径不同：**显示**不能让一条坏配置把整个对话框打不开；**执行**必须报错（那边不静默直连）。
fn parse_saved_network_refs(raw: Option<&str>) -> Vec<NetworkRef> {
    raw.and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default()
}

/// 草稿引用行 → 落库 JSON（只留有效 id，保序；空 → `None`）。
pub(crate) fn network_refs_json(rows: &[DraftNetRef]) -> Option<String> {
    let refs: Vec<NetworkRef> = rows
        .iter()
        .filter(|r| !r.id.trim().is_empty())
        .map(|r| NetworkRef {
            node_id: r.id.clone(),
            enabled: r.enabled,
        })
        .collect();
    if refs.is_empty() {
        None
    } else {
        serde_json::to_string(&refs).ok()
    }
}

/// URI 的 scheme 是否与驱动清单模板一致。
///
/// 无法判定时返回 true（保留原值）：URI 不是 `scheme://` 形式，或驱动没声明 `url_template`。
/// `postgres` / `postgresql`、`mssql` / `sqlserver` 是同一族的两套写法，按一致处理。
pub(crate) fn url_matches_driver_template(url: &str, template: Option<&str>) -> bool {
    let Some(current) = url
        .split_once("://")
        .map(|(scheme, _)| scheme.trim().to_ascii_lowercase())
    else {
        return true;
    };
    let Some(expected) = template
        .and_then(|t| t.split_once("://"))
        .map(|(scheme, _)| scheme.trim().to_ascii_lowercase())
    else {
        return true;
    };
    current == expected
        || matches!(
            (current.as_str(), expected.as_str()),
            ("postgres", "postgresql")
                | ("postgresql", "postgres")
                | ("mssql", "sqlserver")
                | ("sqlserver", "mssql")
        )
}

/// 写回文件选择结果（打开 / 新建共用）：有值时更新地址输入；所有结局都写结果行并通知宿主重渲。
///
/// `cx` 为窗口异步上下文（`App::prompt_for_paths` / `prompt_for_new_path` 的 oneshot 回传约定），
/// `set_value` 需要窗口句柄，故统一在 `cx.update` 内完成。
fn apply_file_pick<H: 'static>(
    target: &Entity<InputState>,
    result: &Rc<RefCell<Option<ResultLine>>>,
    value: Option<String>,
    message: String,
    ok: bool,
    entity: &Entity<H>,
    cx: &mut gpui_kit::AsyncWindowContext,
) {
    let _ = cx.update(|window, cx| {
        if let Some(value) = value {
            target.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        set_result_ok(result, ok, message);
        entity.update(cx, |_, cx| cx.notify());
    });
}

#[cfg(test)]
mod tests {
    // 不通配导入（`super::*` 会把 gpui 的 `test` 宏带入作用域）；需用到的类型显式引入。
    use super::{
        network_refs_json, parse_saved_network_refs, url_matches_driver_template, AuthConfig,
        ConnectionDialogState, ConnectionDraft, ConnectionScope, Driver, DraftNetRef, Environment,
        NetworkConfig, ResultLevel,
    };
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::OnceLock;

    use engine::migration::install_global_db_manager;
    use engine::persistence::global_db::GlobalDatabaseManager;
    use gpui_kit::{
        div, IntoElement, Render, Styled as _, TestAppContext, VisualTestContext, Window,
    };

    struct Host;
    impl Render for Host {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui_kit::Context<Self>,
        ) -> impl IntoElement {
            div().size_full()
        }
    }

    #[test]
    fn stale_uri_scheme_is_detected_against_the_driver_template() {
        assert!(
            !url_matches_driver_template(
                "mysql://root@192.168.3.138:3306/mysql",
                Some("oracle://{username}:{password}@{host}:{port}/{database}")
            ),
            "MySQL URI 不能挂到 Oracle 驱动下"
        );
        assert!(url_matches_driver_template(
            "oracle://scott@db:1521/XEPDB1",
            Some("oracle://{username}:{password}@{host}:{port}/{database}")
        ));
        // 同族别名与无法判定的形态都保留原值。
        assert!(url_matches_driver_template(
            "postgres://u@h:5432/db",
            Some("postgresql://{user}:{password}@{host}:{port}/{database}")
        ));
        assert!(url_matches_driver_template("mysql://u@h:3306/db", None));
        assert!(url_matches_driver_template("/tmp/app.sqlite", None));
    }

    fn auth_cfg(id: &str, name: &str) -> AuthConfig {
        AuthConfig {
            id: id.into(),
            name: Some(name.into()),
            auth_type: "password".into(),
            auth_data: "{}".into(),
            origin: None,
            source_id: None,
            snapshot_at: None,
            created_at: "t".into(),
            updated_at: "t".into(),
        }
    }

    fn net_cfg(id: &str, name: &str) -> NetworkConfig {
        NetworkConfig {
            id: id.into(),
            name: Some(name.into()),
            network_type: "ssh".into(),
            config: "{}".into(),
            auth_config_id: None,
            origin: None,
            source_id: None,
            snapshot_at: None,
            created_at: "t".into(),
            updated_at: "t".into(),
        }
    }

    fn env_cfg(id: &str, name: &str) -> Environment {
        Environment {
            id: id.into(),
            name: name.into(),
            description: None,
            color: None,
            sort_order: 0,
            origin: None,
            source_id: None,
            snapshot_at: None,
            created_at: "t".into(),
        }
    }

    /// 构造对话框 + 注入引用列表 / 驱动目录，返回 `ClonedDialogState` 的等价句柄。
    fn dialog(cx: &mut VisualTestContext) -> super::ClonedDialogState {
        let dialog = cx.update(ConnectionDialogState::<Host>::new);
        cx.update(|_, _cx| {
            *dialog.auth_list.borrow_mut() = vec![auth_cfg("auth-1", "跳板机凭据")];
            *dialog.network_list.borrow_mut() = vec![net_cfg("net-1", "跳板")];
            *dialog.env_list.borrow_mut() = vec![env_cfg("env-1", "prod")];
            *dialog.drivers.borrow_mut() = vec![
                // 网络型（声明 ssl）：postgres
                Driver {
                    id: "postgres".into(),
                    type_id: "postgres".into(),
                    name: "PostgreSQL".into(),
                    driver_kind: "network".into(),
                    is_file: false,
                    default_port: Some(5432),
                    url_template: None,
                    download_url: None,
                    download_checksum: None,
                    version: None,
                    config_schema: "{}".into(),
                    supported_auth_types: Some(r#"["password","ssl"]"#.into()),
                    capabilities: None,
                    driver_properties: None,
                    enabled: true,
                    plugin_code: None,
                },
                // 文件型：sqlite
                Driver {
                    id: "sqlite".into(),
                    type_id: "sqlite".into(),
                    name: "SQLite".into(),
                    driver_kind: "file".into(),
                    is_file: true,
                    default_port: None,
                    url_template: None,
                    download_url: None,
                    download_checksum: None,
                    version: None,
                    config_schema: "{}".into(),
                    supported_auth_types: None,
                    capabilities: None,
                    driver_properties: None,
                    enabled: true,
                    plugin_code: None,
                },
            ];
        });
        super::ConnectionDialogState::<Host>::cloned_state(
            dialog.name.clone(),
            dialog.url.clone(),
            dialog.user.clone(),
            dialog.pass.clone(),
            dialog.driver.clone(),
            dialog.remark.clone(),
            dialog.auth_method.clone(),
            dialog.auth_ref.clone(),
            dialog.network_ref.clone(),
            dialog.network_refs.clone(),
            dialog.env.clone(),
            dialog.auth_list.clone(),
            dialog.network_list.clone(),
            dialog.env_list.clone(),
            dialog.save_credentials.clone(),
            dialog.show_system_objects.clone(),
            dialog.show_all_databases.clone(),
            dialog.oracle_naming.clone(),
            dialog.ssl_enabled.clone(),
            dialog.cache_path.clone(),
            dialog.session_schema.clone(),
            dialog.session_keepalive.clone(),
            dialog.session_pre_query.clone(),
            dialog.session_bootstrap.clone(),
            dialog.session_bootstrap_ignore_errors.clone(),
            dialog.error_connect_ms.clone(),
            dialog.props.clone(),
            dialog.scope.clone(),
            dialog.ssl_mode.clone(),
            dialog.ssl_ca.clone(),
            dialog.ssl_cert.clone(),
            dialog.ssl_key.clone(),
            dialog.policy_override_keys.clone(),
            dialog.drivers.clone(),
            dialog.selected_type.clone(),
            dialog.tags_input.clone(),
        )
    }

    /// 规则 1（决策 #110）回归：新建对话框的作用域必须**真的**是「仅项目」，
    /// 且空作用域草稿落库同为 `Project` —— 而不是“界面显示项目、collect 落成全局”。
    ///
    /// 这条缝以前没人守：`default_new_scope()` 只被渲染层用作**显示回退**，
    /// `collect` / `draft_to_save_input` 直接按空串 → `Global`，于是首开
    /// 「分段高亮项目 + 项目栏禁用（仅全局不需要）+ 实际落全局」三方矛盾。
    #[gpui_kit::test]
    fn new_dialog_defaults_to_project_scope_in_ui_and_save_input(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _cx| Host);
        let cx: &mut VisualTestContext = cx;
        let cl = dialog(cx);

        // 1) UI 侧：Select 里必须有值（不是靠渲染层回退），否则项目栏判成「仅全局」。
        let ui_scope = cx.update(|_, cx| cl.scope.read(cx).selected_value().map(|v| v.to_string()));
        assert_eq!(
            ui_scope.as_deref(),
            Some("仅项目"),
            "首开作用域应显式写入「仅项目」，而不是留空由渲染层回退"
        );

        // 2) 落库侧：空作用域草稿 → Project（与 UI 同口径）。
        let draft = ConnectionDraft {
            name: "首开默认".into(),
            driver_id: "postgres".into(),
            url: "postgres://db:5432/app".into(),
            ..ConnectionDraft::empty()
        };
        let input = cl.draft_to_save_input(&draft).expect("应可提交");
        assert_eq!(
            input.scope,
            ConnectionScope::Project,
            "空作用域应按默认「仅项目」落库（P_ 前缀），不能落到全局"
        );
    }

    /// 草稿快照 → 保存输入：网络型（postgres）全字段映射 + 作用域标签转换 + 引用名→ID。
    #[gpui_kit::test]
    fn draft_to_save_input_maps_snapshot_fields(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _cx| Host);
        let cx: &mut VisualTestContext = cx;
        let cl = dialog(cx);

        let draft = ConnectionDraft {
            name: "生产 PG".into(),
            driver_id: "postgres".into(),
            driver_name: "postgres".into(),
            url: "postgres://10.0.0.5:5432/prod".into(),
            user: "app".into(),
            pass: "s3cret".into(),
            remark: " 主库 ".into(),
            tags: "prod, core".into(),
            scope: "仅项目".into(),
            project_path: "/data/a1".into(),
            ssl_mode: "verify-full".into(),
            ssl_ca: "/ca.pem".into(),
            ssl_enabled: true,
            cache_path: "/cache".into(),
            props: vec![("sslmode".into(), "require".into())],
            auth_method: "password".into(),
            auth_ref: Some("跳板机凭据".into()),
            network_refs: vec![
                DraftNetRef {
                    id: "net-1".into(),
                    name: "跳板".into(),
                    enabled: true,
                },
                DraftNetRef {
                    id: "net-2".into(),
                    name: "审计代理".into(),
                    enabled: false,
                },
            ],
            env: Some("prod".into()),
            groups: vec!["g1".into()],
            ..ConnectionDraft::empty()
        };

        let input = cl.draft_to_save_input(&draft).expect("应可提交");
        assert_eq!(input.name, "生产 PG");
        assert_eq!(input.db_type, "postgres");
        assert_eq!(input.url, "postgres://10.0.0.5:5432/prod");
        assert_eq!(input.username.as_deref(), Some("app"));
        assert_eq!(input.password.as_deref(), Some("s3cret"));
        assert_eq!(input.scope, ConnectionScope::Project, "「仅项目」→ Project");
        assert_eq!(
            input.auth_config_id.as_deref(),
            Some("auth-1"),
            "认证档案名→ID"
        );
        assert!(
            input.network_config_id.is_none(),
            "旧单值列不再写入（不做兼容）"
        );
        assert_eq!(
            input.network_refs.as_deref(),
            Some(r#"[{"node_id":"net-1","enabled":true},{"node_id":"net-2","enabled":false}]"#),
            "有序引用：保序 + 启用位原样落库"
        );
        assert_eq!(input.environment_id.as_deref(), Some("env-1"), "环境名→ID");
        assert_eq!(input.description.as_deref(), Some("主库"), "remark 应 trim");
        assert_eq!(input.driver_id.as_deref(), Some("postgres"));
        assert_eq!(input.auth_method.as_deref(), Some("password"));
        assert_eq!(input.metadata_path.as_deref(), Some("/cache"));
        assert_eq!(
            input.save_password,
            Some(true),
            "草稿 save_credentials 默认 true（P0-4）"
        );
        // ssl_mode=verify-full（驱动声明 ssl）→ advanced_options 含 ssl.mode。
        let adv = input.advanced_options.as_deref().unwrap_or_default();
        assert!(
            adv.contains("\"ssl\"") && adv.contains("verify-full"),
            "{adv}"
        );
        assert!(!adv.contains("policy_overrides"), "无策略覆盖时不写");
        // P0-4（2026-10-24）：关「保存凭据」→ save_password=false（密码不落库）。
        let mut draft_off = draft.clone();
        draft_off.save_credentials = false;
        let input_off = cl.draft_to_save_input(&draft_off).expect("应可提交");
        assert_eq!(input_off.save_password, Some(false), "关开关应不落库");
        // 「连接安全」卡片关 → 即使草稿里残留 ssl_mode / 证书，也不写 ssl 覆盖
        // （用户 2026-11-30：卡片默认关，关 = 不启用 TLS）。
        let mut draft_ssl_off = draft.clone();
        draft_ssl_off.ssl_enabled = false;
        let input_ssl_off = cl.draft_to_save_input(&draft_ssl_off).expect("应可提交");
        let adv_off = input_ssl_off.advanced_options.as_deref().unwrap_or_default();
        assert!(!adv_off.contains("\"ssl\""), "{adv_off}");
    }

    /// 刀 6：会话初始化两字段的落库口径 —— 默认 schema 进 `advanced_options.session`，
        /// 保活进 `driver_properties.keepalives_idle`（与驱动属性页同一份表，不另存）。
        #[gpui_kit::test]
        fn draft_to_save_input_writes_session_settings(cx: &mut TestAppContext) {
            cx.update(gpui_kit::init);
            let (_, cx) = cx.add_window_view(|_, _cx| Host);
            let cx: &mut VisualTestContext = cx;
            let cl = dialog(cx);

            let draft = ConnectionDraft {
                name: "会话设置".into(),
                driver_id: "postgres".into(),
                url: "postgres://db:5432/app".into(),
                session_schema: "sales".into(),
                session_keepalive: "30".into(),
                session_pre_query: "SET statement_timeout = '30s'".into(),
                props: vec![("sslmode".into(), "require".into())],
                ..ConnectionDraft::empty()
            };
            let input = cl.draft_to_save_input(&draft).expect("应可提交");
            let adv = input.advanced_options.as_deref().unwrap_or_default();
            assert!(
                adv.contains("\"session\"") && adv.contains("\"default_schema\":\"sales\""),
                "{adv}"
            );
            // 刀 13：查询前 SQL 也要真的落库（它和 default_schema 同住 `session` 子对象）
            assert!(
                adv.contains("\"pre_query_sql\":\"SET statement_timeout = '30s'\""),
                "{adv}"
            );
            let props = input.driver_properties.as_deref().unwrap_or_default();
            assert!(
                props.contains("\"keepalives_idle\":\"30\""),
                "保活必须写成下划线键（驼峰会让 tokio-postgres 连不上）：{props}"
            );
            assert!(props.contains("\"sslmode\":\"require\""), "原有键不被清掉：{props}");

            // 清空默认 schema → `session` 键被移除而不是写 null；保活留空 → 不覆盖已有键。
            let mut cleared = draft.clone();
            cleared.session_schema = "  ".into();
            cleared.session_keepalive = String::new();
            cleared.session_pre_query = String::new();
            let input_cleared = cl.draft_to_save_input(&cleared).expect("应可提交");
            let adv_cleared = input_cleared.advanced_options.as_deref().unwrap_or_default();
            assert!(!adv_cleared.contains("\"session\""), "{adv_cleared}");
            assert!(
                adv_cleared.contains("\"navigator\""),
                "其它键仍保留：{adv_cleared}"
            );
            let props_cleared = input_cleared.driver_properties.as_deref().unwrap_or_default();
            assert!(!props_cleared.contains("keepalives_idle"), "{props_cleared}");

            // 刀 13：只清 schema、保留查询前 SQL —— `session` 键必须在，
            // 且 pre_query 不能被连带抹掉（那是"保存一次就静默丢配置"的头号原因）。
            let mut only_pre = draft.clone();
            only_pre.session_schema = "  ".into();
            let input_only_pre = cl.draft_to_save_input(&only_pre).expect("应可提交");
            let adv_only_pre = input_only_pre
                .advanced_options
                .as_deref()
                .unwrap_or_default();
            assert!(
                !adv_only_pre.contains("default_schema"),
                "schema 已清空：{adv_only_pre}"
            );
            assert!(
                adv_only_pre.contains("\"pre_query_sql\":\"SET statement_timeout = '30s'\""),
                "查询前 SQL 不能被 schema 清空连带删掉：{adv_only_pre}"
            );

            // 多行必须原样保留（JSON 里是转义换行 `\n`）；压成一行会让 `--` 注释吃掉后面的语句。
            let mut multiline = draft.clone();
            multiline.session_pre_query = "SET a = 1;\nSET b = 2;".into();
            let input_multi = cl.draft_to_save_input(&multiline).expect("应可提交");
            let adv_multi = input_multi.advanced_options.as_deref().unwrap_or_default();
            assert!(
                adv_multi.contains("SET a = 1;\\nSET b = 2;"),
                "多行查询前 SQL 必须保留换行：{adv_multi}"
            );

            // 非数字保活：不写库（写进去就是一条会让连接失败的驱动属性）。
            let mut junk = draft.clone();
            junk.session_keepalive = "30s".into();
            let input_junk = cl.draft_to_save_input(&junk).expect("应可提交");
            let props_junk = input_junk.driver_properties.as_deref().unwrap_or_default();
            assert!(!props_junk.contains("keepalives_idle"), "{props_junk}");

            // 刀 14：草稿里的 Bootstrap 也必须真的落库，且与查询前 SQL 各占一个键；
            // 「忽略 SQL 错误」随它一起落，没配 SQL 时不许留下孤零零的 true。
            let mut boot = draft.clone();
            boot.session_bootstrap = "SET TIME ZONE 'UTC'".into();
            boot.session_bootstrap_ignore_errors = true;
            let input_boot = cl.draft_to_save_input(&boot).expect("应可提交");
            let adv_boot = input_boot.advanced_options.as_deref().unwrap_or_default();
            assert!(
                adv_boot.contains("\"bootstrap_sql\":\"SET TIME ZONE 'UTC'\""),
                "Bootstrap 必须落库：{adv_boot}"
            );
            assert!(
                adv_boot.contains("\"bootstrap_ignore_errors\":true"),
                "忽略开关随 Bootstrap 落库：{adv_boot}"
            );
            assert!(
                adv_boot.contains("\"pre_query_sql\""),
                "两者互不影响：{adv_boot}"
            );

            let mut boot_cleared = draft.clone();
            boot_cleared.session_bootstrap = "   ".into();
            boot_cleared.session_bootstrap_ignore_errors = true;
            let input_boot_cleared = cl.draft_to_save_input(&boot_cleared).expect("应可提交");
            let adv_boot_cleared = input_boot_cleared
                .advanced_options
                .as_deref()
                .unwrap_or_default();
            assert!(
                !adv_boot_cleared.contains("bootstrap"),
                "没配 SQL 就不该留下开关：{adv_boot_cleared}"
            );
        }

        /// 文件型（sqlite）：残留凭据 / 引用一律清噪，不落库。
        #[gpui_kit::test]
        fn draft_to_save_input_strips_file_db_noise(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _cx| Host);
        let cx: &mut VisualTestContext = cx;
        let cl = dialog(cx);

        // 模拟「上个类型残留」：sqlite 草稿带着 mysql 凭据与网络/SSL 引用。
        let draft = ConnectionDraft {
            name: "本地库".into(),
            driver_id: "sqlite".into(),
            url: "sqlite:///tmp/a.db".into(),
            user: "root".into(),
            pass: "pw".into(),
            scope: "全局".into(),
            ssl_mode: "verify-full".into(),
            ssl_ca: "/ca.pem".into(),
            auth_ref: Some("跳板机凭据".into()),
            network_refs: vec![DraftNetRef {
                id: "net-1".into(),
                name: "跳板".into(),
                enabled: true,
            }],
            auth_method: "password".into(),
            ..ConnectionDraft::empty()
        };

        let input = cl.draft_to_save_input(&draft).expect("应可提交");
        assert_eq!(input.db_type, "sqlite");
        assert!(input.username.is_none(), "文件型不应落凭据用户名");
        assert!(input.password.is_none(), "文件型不应落密码");
        assert!(input.auth_config_id.is_none(), "文件型不应落认证引用");
        assert!(input.network_config_id.is_none(), "文件型不应落网络引用");
        assert!(input.network_refs.is_none(), "文件型不应落有序网络引用");
        assert!(input.auth_method.is_none(), "文件型不应落认证方法");
        assert!(
            input
                .advanced_options
                .as_deref()
                .unwrap_or_default()
                .is_empty()
                || !input
                    .advanced_options
                    .as_deref()
                    .unwrap_or_default()
                    .contains("\"ssl\""),
            "文件型不应组装 SSL 高级选项"
        );
    }

    /// 不完整草稿（缺驱动 / 名称 / 地址任一）→ `None`，批量提交据此中止并提示。
    #[gpui_kit::test]
    fn draft_to_save_input_rejects_incomplete(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _cx| Host);
        let cx: &mut VisualTestContext = cx;
        let cl = dialog(cx);

        assert!(
            cl.draft_to_save_input(&ConnectionDraft {
                name: "有名字".into(),
                ..ConnectionDraft::empty()
            })
            .is_none(),
            "缺驱动应拒绝"
        );
        assert!(
            cl.draft_to_save_input(&ConnectionDraft {
                driver_id: "postgres".into(),
                url: "postgres://x".into(),
                ..ConnectionDraft::empty()
            })
            .is_none(),
            "缺名称应拒绝"
        );
        assert!(
            cl.draft_to_save_input(&ConnectionDraft {
                name: "x".into(),
                driver_id: "postgres".into(),
                ..ConnectionDraft::empty()
            })
            .is_none(),
            "缺地址应拒绝"
        );
    }

    /// 刀 3 往返：草稿多行 → 落库 JSON → 回读行，顺序与启用位不漂移（决策 #136）。
    #[test]
    fn network_refs_roundtrip_keeps_order_and_enabled() {
        let rows = vec![
            DraftNetRef {
                id: "C_a".into(),
                name: "跳板链".into(),
                enabled: true,
            },
            DraftNetRef {
                id: "NR_b".into(),
                name: "审计代理".into(),
                enabled: false,
            },
            DraftNetRef {
                id: String::new(),
                name: "未解析的残留行".into(),
                enabled: true,
            },
        ];
        let json = network_refs_json(&rows).expect("有有效行时应产出 JSON");
        let back = parse_saved_network_refs(Some(&json));
        assert_eq!(back.len(), 2, "空 id 行不落库");
        assert_eq!(back[0].node_id, "C_a", "首行顺序保持");
        assert!(back[0].enabled);
        assert_eq!(back[1].node_id, "NR_b");
        assert!(!back[1].enabled, "停用位原样往返");
        assert!(network_refs_json(&[]).is_none(), "无有效行 → 空（直连）");
        assert!(
            parse_saved_network_refs(Some("{坏 JSON")).is_empty(),
            "显示侧对坏 JSON 容错为空，不阻塞对话框"
        );
    }

    /// 测试专用临时全局库单例（进程内一次，与 workbench 集成测试同一注入模式）。
    static TEST_BASE: OnceLock<PathBuf> = OnceLock::new();
    fn test_base_dir() -> PathBuf {
        TEST_BASE
            .get_or_init(|| {
                let dir =
                    std::env::temp_dir().join(format!("rds_conn_dlg_test_{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).expect("create temp dir");
                let rt = tokio::runtime::Runtime::new().expect("runtime");
                let manager = rt
                    .block_on(GlobalDatabaseManager::new(
                        dir.join("global.db"),
                        dir.join("analytics.duckdb"),
                        2,
                    ))
                    .expect("init global db");
                // 已有注入（其他测试）时忽略：全局单例进程内唯一。
                let _ = install_global_db_manager(manager);
                std::mem::forget(rt);
                dir
            })
            .clone()
    }

    /// 新建分组（#7 重建验证）：非空名 → 服务层建组 → 目录重载 + 输入清空 + 成功提示。
    /// 分组为项目级能力：先建项目根（`.RSmeta`）并把项目路径写进输入。
    #[gpui_kit::test]
    fn submit_group_new_creates_group_via_service(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let base = test_base_dir();
        let project_root = base.join("proj-groups");
        std::fs::create_dir_all(project_root.join(".RSmeta")).expect("mkdir .RSmeta");
        let root_str = project_root.to_string_lossy().to_string();

        let (_, cx) = cx.add_window_view(|_, _cx| Host);
        let cx: &mut VisualTestContext = cx;
        let dialog = cx.update(|window, cx| {
            let d = Rc::new(ConnectionDialogState::<Host>::new(window, cx));
            d.project_path
                .update(cx, |s, cx| s.set_value(root_str.clone(), window, cx));
            d
        });
        cx.update(|window, cx| {
            dialog
                .group_new_name
                .update(cx, |s, cx| s.set_value("测试分组".to_string(), window, cx));
            dialog.submit_group_new(window, cx);
        });
        let (has, cleared, success) = cx.update(|_, cx| {
            let has = dialog.groups.borrow().iter().any(|g| g.name == "测试分组");
            let cleared = dialog.group_new_name.read(cx).value().is_empty();
            let success =
                dialog.result.borrow().as_ref().map(|r| r.level) == Some(ResultLevel::Success);
            (has, cleared, success)
        });
        assert!(has, "新分组应出现在目录");
        assert!(cleared, "输入应清空");
        assert!(success, "结果行应为成功级");
    }

    /// 空名早退：不建组、不改目录（名称输入为空时直接返回）。
    #[gpui_kit::test]
    fn submit_group_new_empty_name_is_noop(cx: &mut TestAppContext) {        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _cx| Host);
        let cx: &mut VisualTestContext = cx;
        let dialog =
            cx.update(|window, cx| Rc::new(ConnectionDialogState::<Host>::new(window, cx)));
        cx.update(|window, cx| {
            dialog.submit_group_new(window, cx);
        });
        assert!(dialog.groups.borrow().is_empty(), "空名不应建组");
    }

    /// 分组下拉是单选：选一个组 → 只有它被勾；选「未分组」→ 全部清空。
    ///
    /// 落库只认 `group_checks`（`set_connection_groups` 收勾选 id），所以这条口径必须锁住。
    #[gpui_kit::test]
    fn group_confirm_collapses_checks_to_single(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|_, _cx| Host);
        let cx: &mut VisualTestContext = cx;
        let dialog =
            cx.update(|window, cx| Rc::new(ConnectionDialogState::<Host>::new(window, cx)));
        cx.update(|_, _cx| {
            *dialog.group_checks.borrow_mut() = vec![
                ("g1".into(), "开发".into(), true),
                ("g2".into(), "测试".into(), true),
            ];
        });
        // 选「测试」→ 只剩它勾着。
        cx.update(|_, _cx| {
            dialog.handle_group_confirm(Some(&gpui::SharedString::from("测试")))
        });
        let after_pick = cx.update(|_, _cx| {
            dialog
                .group_checks
                .borrow()
                .iter()
                .map(|(_, name, checked)| (name.clone(), *checked))
                .collect::<Vec<_>>()
        });
        assert_eq!(
            after_pick,
            vec![("开发".to_string(), false), ("测试".to_string(), true)],
            "单选应把其它组的勾选收敛掉"
        );
        // 选「未分组」→ 全清。
        cx.update(|_, _cx| {
            dialog.handle_group_confirm(Some(&gpui::SharedString::from(super::GROUP_NONE_LABEL)))
        });
        assert!(
            cx.update(|_, _cx| dialog.group_checks.borrow().iter().all(|(_, _, c)| !*c)),
            "「未分组」应清空全部勾选"
        );
    }

    /// 策略异步刷新的空环境早退（#6 重建验证）：空名 → 清空清单 + 记录 `loaded_for`，不发查询。
    #[gpui_kit::test]
    fn refresh_env_policies_async_empty_name_clears(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (host_entity, cx) = cx.add_window_view(|_, _cx| Host);
        let cx: &mut VisualTestContext = cx;
        let dialog =
            cx.update(|window, cx| Rc::new(ConnectionDialogState::<Host>::new(window, cx)));
        // 预置一条清单，验证空环境会清空（而不是保留旧策略）。
        cx.update(|_, _cx| {
            *dialog.env_policies.borrow_mut() = vec![("x".into(), "y".into(), "z".into())];
        });
        cx.update(|window, cx| {
            dialog.refresh_env_policies_async("", &host_entity, window, cx);
        });
        let (cleared, marked) = cx.update(|_, _cx| {
            let cleared = dialog.env_policies.borrow().is_empty();
            let marked = dialog.env_policies_loaded_for.borrow().as_deref() == Some("");
            (cleared, marked)
        });
        assert!(cleared, "空环境应清空清单");
        assert!(marked, "应记录已加载环境（避免渲染期重复触发）");
    }
}
