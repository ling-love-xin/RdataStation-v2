//! 设置页、Quick Open 与 LSP 状态栏入口。
//!
//! 自 `view.rs` 拆分（行为不变）。

use super::status::{
    mock_status_chip, render_lsp_manager, sb_toggle, task_center_item, toggle_sidebar_hidden,
};
use super::*;
use connection_dialog::host::ConnectionDialogHost as _;
use connection_dialog::{ConfigCenterPage, ManagerKind};
use shared::i18n::tr;
use std::cell::RefCell;
impl WorkbenchView {
    /// 打开设置（独立 OS 窗口）：窗口自带标题栏与系统窗口控制（最小化 / 最大化 /
    /// 关闭，`TitleBar::window_options()`）；存活检测经 `AnyWindowHandle::update`
    /// （窗口关闭后返回 Err），已打开则不重复创建。
    ///
    /// 页面自持两栏结构（分节与行由 `settings::registry` 驱动）；宿主只提供
    /// **宿主桥**（缓存管理 / 日志 / 类型简称映射，副作用在宿主侧）。
    /// T-1：把「标签栏最大宽度 / 样式」设置项装配到 DockSkin（启动一次 + 设置变更
    /// 经 `on_settings_changed` 重应用）。vendor `dock/tab_panel.rs` 渲染时从
    /// `SkinShared` 读取这两个值；未知样式字符串回退 `Tab`（设置页只给五档预设）。
    pub(super) fn apply_tab_bar_settings(skin: &Rc<DockSkin>, cx: &mut App) {
        // 设置读取留在装配层（settings 反向依赖 workbench_shell，共享模块不能读设置）；
        // 关闭钮 / 折叠钮 / 变体 / 最大宽度统一走 `dock_chrome`，文档结果区内层 Dock 复用
        // 同一套口径（#39）。gpui-kit 1.1.0 起上游自带 `set_tab_variant`（0.13.0 的私有
        // 扩展 `set_tab_bar_variant` 已被上游吸收并统一命名），设置键名仍是 RDS 自有的
        // `appearance.tab_bar_variant`。
        let (variant, max_width) = {
            let appearance = &settings::SettingsService::get(cx).appearance;
            (
                workbench_shell::dock_chrome::tab_variant_from_setting(
                    &appearance.tab_bar_variant,
                ),
                appearance.tab_bar_max_width,
            )
        };
        workbench_shell::dock_chrome::apply_dock_chrome(skin.as_ref(), variant, max_width, cx);
    }

    pub(crate) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_at(None, window, cx);
    }

    /// 打开设置窗口并定位到 `section`（`None` = 首页）。
    ///
    /// 用途：结果集状态行的齿轮（DBeaver `ConfigAction`）进来要直接落在「结果集」页，
    /// 标题栏菜单「项目中心…」落在「项目」页。窗口已存在时**不**抢焦点（保持原行为：
    /// 用户自己切过去），但会把页面切到请求的节（否则第二次点入口毫无反应）。
    pub(crate) fn open_settings_at(
        &mut self,
        section: Option<&'static str>,
        // 窗口本体这里用不到：三个资源域面板都是懒建闭包，各自的 `&mut Window`
        // 由调用它的渲染帧传入（见 `domain_panel` 的闭包参数）。
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 「项目」页里有两块宿主注入内容（列表 + 当前项目设置），都读同一份快照 /
        // 名册：直接跳进来时先取一次快照（事件路径，render 不读盘）。
        //
        // 走异步版：`load_settings_snapshot` 里是名册查询 + 逐项目锁探测 + 版本台账 +
        // `.RSmeta` 遍历，全同步；压在点击上时项目一多（或名册里躺着失效网络盘）就成了
        // 「点了没反应」。窗口先照常开出来（未取到的位置渲染成「—」），数据到了再重绘。
        if section == Some("projects")
            && let Some(host) = &self.project_host
        {
            project::ui::load_settings_snapshot_async(host, cx);
        }
        // 存活检测 + 切节：窗口与页面实体都活着 → 只切节并返回；
        // 任一已死（窗口关掉后实体随之释放）→ 清句柄走重建。
        if let Some((handle, page)) = self.settings_window.clone() {
            let window_alive = handle.update(cx, |_, _, _| {}).is_ok();
            let page_alive = page
                .update(cx, |page, cx| page.select_section(section, cx))
                .is_ok();
            if window_alive && page_alive {
                return;
            }
            self.settings_window = None;
        }
        let shared_cache = self.shared.clone();
        let on_open_cache: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |window, app| {
            crate::components::cache_dialog::open_cache_dialog(window, app, &shared_cache);
        });
        // 「打开日志目录」/「查看日志」：设置层不依赖 engine / opener，这两个副作用由宿主实现。
        // 目录不存在（还没写过日志）就先建出来——"打开一个不存在的目录"是纯失败体验。
        let on_open_log_dir: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |_window, _app| {
            let dir = paths::log_dir();
            if let Err(e) = std::fs::create_dir_all(&dir) {
                eprintln!("[settings] 创建日志目录失败 {}: {e}", dir.display());
                return;
            }
            if let Err(e) = opener::open(&dir) {
                eprintln!("[settings] 打开日志目录失败 {}: {e}", dir.display());
            }
        });
        let on_open_log_view: Rc<dyn Fn(&mut Window, &mut App)> =
            Rc::new(crate::components::log_dialog::open_log_dialog);
        let on_open_type_short_map: Rc<dyn Fn(&mut Window, &mut App)> =
            Rc::new(move |window, app| {
                crate::components::type_short_map_dialog::open_type_short_map_dialog(window, app);
            });
        // 「打开配置文件」（设置页头部入口，Q3）：用系统默认 JSON 编辑器打开
        // `config/settings.json`；文件不存在（还没写过设置）就先建一个空 `{}`，
        // 否则"打开不存在的文件"是纯失败体验（与打开日志目录同一策略）。
        let on_open_settings_json: Rc<dyn Fn(&mut Window, &mut App)> =
            Rc::new(move |_window, _app| {
                let path = paths::config_dir().join("settings.json");
                if !path.exists()
                    && let Err(e) = std::fs::write(&path, "{}")
                {
                    eprintln!("[settings] 创建 settings.json 失败 {}: {e}", path.display());
                    return;
                }
                if let Err(e) = opener::open(&path) {
                    eprintln!("[settings] 打开 settings.json 失败 {}: {e}", path.display());
                }
            });
        // T-1：设置落盘 → 重应用标签栏外观到 DockSkin（启动值在 `init_workspace`
        // 已应用一次；这里是运行时路径）。皮肤句柄在装配期已存字段。
        let dock_skin = self.dock_skin.clone();
        // 洞察偏好（`insight.*` 四项）变更也在这里推送：内存上限走 engine 连接级
        // 设置（即时生效），面板偏好（内存显示开关 / 工作集阈值）转发给面板实体。
        // 与 sink（`install_insight_memory_limit_sink`）双写幂等，这里兜底启动与面板重建。
        let shared_for_insight = self.shared.clone();
        // 【类型样式】结果集偏好（13 项）变更 → 让**已上屏**的结果面板即时换样式（M7 F-1）。
        // 面板实体在 `rds-app`（门禁 ② 之三：工作台不依赖 editor crate），所以走
        // `ResultStylePort` 插座：装配期由 `editor_install` 放进 `Shared`，这里只负责在设置
        // 变更时调它。未装配时这条链路按"如实缺席"处理——改动照旧落盘，重开文档才生效。
        let shared_for_result_style = self.shared.clone();
        // 书签 gutter 两档（悬停说明 / 常显列）同理：编辑器视图实体在 `rds-app`，
        // 这里只递一个"重推"口；未装配时改动落盘、重开文档生效。
        let shared_for_bookmark_options = self.shared.clone();
        let on_settings_changed: Rc<dyn Fn(&mut App)> = Rc::new(move |app| {
            if let Some(skin) = &dock_skin {
                Self::apply_tab_bar_settings(skin, app);
            }
            crate::components::insight_actions::apply_insight_prefs(&shared_for_insight, app);
            if let Some(port) = shared_for_result_style.result_style() {
                port(app);
            }
            if let Some(port) = shared_for_bookmark_options.bookmark_options() {
                port(app);
            }
        });
        // 「项目」页的项目列表：设置层不依赖 project crate（依赖只向下），由这里
        // 注入整块 Element。复用 `render_picker`（与中央「项目」tab 同一份 host /
        // 输入实体 / 状态），故两处看到的是同一列表（排序、Tab、搜索框一致）。
        // 动作已走 `project::ui::act_*`：在设置窗口点击会经 `HomeDispatch` 投回主窗口。
        let projects_host = self.project_host.clone();
        let projects_inputs = self.project_inputs.clone();
        let projects_panel: settings::settings_page::PanelRender = Rc::new(
            move |_window, cx| match (&projects_host, &projects_inputs) {
                (Some(host), Some(inputs)) => div()
                    // `render_picker` 根是 `size_full`：卡片内父高度是自适应的，
                    // 不给确定高度列表会塌成 0（内部滚动也失效），故显式给一段高度。
                    .h(rems(30.0))
                    .w_full()
                    .child(project::ui::render_picker(host, inputs, cx))
                    .into_any_element(),
                _ => div()
                    .w_full()
                    .p_4()
                    .text_sm()
                    .text_color(cx.theme().colors.muted_foreground)
                    .child(tr("项目面板尚未装配（首次渲染后可用）"))
                    .into_any_element(),
            },
        );
        // 「项目」页的第二块：当前项目设置（概览 / 重命名 / 默认连接 / 存储 /
        // 版本 / 危险区）。原来的主窗口项目设置浮层已退役，这一块就是它新的家；
        // 没有打开项目时给一句占位（不画空壳设置项）。
        let settings_host = self.project_host.clone();
        let settings_inputs = self.project_inputs.clone();
        let project_settings_panel: settings::settings_page::PanelRender = Rc::new(
            move |_window, cx| match (&settings_host, &settings_inputs) {
                (Some(host), Some(inputs)) => {
                    project::ui::render_current_settings(host, inputs, cx)
                        .map(|block| block.into_any_element())
                        .unwrap_or_else(|| {
                            div()
                                .w_full()
                                .p_2()
                                .text_sm()
                                .text_color(cx.theme().colors.muted_foreground)
                                .child("当前没有打开的项目（在上面列表里「打开」一个）")
                                .into_any_element()
                        })
                }
                _ => div()
                    .w_full()
                    .p_2()
                    .text_sm()
                    .text_color(cx.theme().colors.muted_foreground)
                    .child("项目面板尚未装配（首次渲染后可用）")
                    .into_any_element(),
            },
        );
        // 资源域四叶（认证档案 / 网络链路 / 连接环境 / 密钥来源）：页面本体是
        // `global.db` 的 CRUD 界面（属 rds-connection-dialog），settings 不能反向依赖，
        // 故与项目面板同法由宿主注入。`project_root` 供引用计数按项目口径过滤，
        // 取法与连接对话框「管理」入口一致（`workspace.rs` 的 Dock 注册处）。
        let project_root = self
            .shared
            .current_project()
            .map(|p| p.root.to_string_lossy().to_string());
        // 每域一个懒建槽：`ConfigCenterPage::new` 会读一次表算引用计数（导航 chip 的数字），
        // 想把这个成本推到「点开该页」那一帧，不要在打开设置时把四张表全扫一遍。
        // 同时槽也保证同一次设置窗口会话里翻来翻去不重置正在编的表单。
        let domain_panel = |kind: ManagerKind| {
            let slot: Rc<RefCell<Option<Rc<ConfigCenterPage>>>> = Rc::new(RefCell::new(None));
            let root = project_root.clone();
            let panel: settings::settings_page::PanelRenderWithNotify =
                Rc::new(move |window, cx, notify| {
                    let page = {
                        let mut guard = slot.borrow_mut();
                        match guard.as_ref() {
                            Some(page) => page.clone(),
                            None => {
                                let page = Rc::new(ConfigCenterPage::new(
                                    kind,
                                    root.clone(),
                                    &mut *window,
                                    &mut *cx,
                                ));
                                *guard = Some(page.clone());
                                page
                            }
                        }
                    };
                    page.render_body(notify, window, cx)
                });
            panel
        };
        let auth_panel = domain_panel(ManagerKind::Auth);
        let network_panel = domain_panel(ManagerKind::Network);
        let env_panel = domain_panel(ManagerKind::Env);
        // 第四叶「密钥来源」：同一个 `ConfigCenterPage` 的加密档正文。建页后立刻
        // `open_vault()`，`render_body` 随即走 vault 分支（档案域的三格统计只对档案有意义，
        // 不进这一叶）。`kind` 只为构造页面，不影响这一叶的渲染。
        // 它是**全局设置入口**，不是可复用资源（§9 U2 的 2026-12-03 备注）。
        let vault_panel: settings::settings_page::PanelRenderWithNotify = {
            let slot: Rc<RefCell<Option<Rc<ConfigCenterPage>>>> = Rc::new(RefCell::new(None));
            let root = project_root.clone();
            Rc::new(move |window, cx, notify| {
                let page = {
                    let mut guard = slot.borrow_mut();
                    match guard.as_ref() {
                        Some(page) => page.clone(),
                        None => {
                            let page = Rc::new(ConfigCenterPage::new(
                                ManagerKind::Auth,
                                root.clone(),
                                &mut *window,
                                &mut *cx,
                            ));
                            page.open_vault();
                            *guard = Some(page.clone());
                            page
                        }
                    }
                };
                page.render_body(notify, window, cx)
            })
        };
        let host = SettingsHost {
            on_open_cache,
            on_open_log_dir,
            on_open_log_view,
            on_open_type_short_map,
            on_open_settings_json,
            on_settings_changed,
            projects_panel: Some(projects_panel),
            project_settings_panel: Some(project_settings_panel),
            auth_panel: Some(auth_panel),
            network_panel: Some(network_panel),
            env_panel: Some(env_panel),
            vault_panel: Some(vault_panel),
        };
        // 独立窗口：自绘标题栏（`workbench_shell::window_title`：`TitleBar` 自带拖拽 +
        // 右侧窗口控制按钮），任务栏名与窗口内标题同源；经 `cx.open_window` 挂到新窗口，
        // 窗口根由 `base::Root` 包一层（对话框层宿主）。
        // 定位交给平台默认（`window_bounds: None` → `display.default_bounds()`，通常居中）：
        // 显式 `Windowed(origin 0,0)` 会被级联偏移钉在屏幕左上角。仅给最小尺寸防过度挤压。
        let mut options = workbench_shell::window_title::window_options(shared::i18n::tr("设置"));
        options.window_min_size = Some(gpui::Size::new(
            gpui::Pixels::from(workbench_shell::ui::SETTINGS_WINDOW_MIN_WIDTH),
            gpui::Pixels::from(workbench_shell::ui::SETTINGS_WINDOW_MIN_HEIGHT),
        ));
        // 0.13：`open_window` 改为异步（返回 `Task<Result<WindowHandle>>`），句柄要等任务
        // 完成才有；页面实体仍在根视图闭包里同步建好，先落槽，再由任务把两者一起存起来。
        let page_slot: Rc<RefCell<Option<Entity<SettingsPage>>>> = Rc::new(RefCell::new(None));
        let slot = page_slot.clone();
        let open = cx.open_window(options, move |window, cx| {
            let view = cx.new(|cx| SettingsPage::new_at(window, host, section, cx));
            // 材质跟着用户当前的窗口设置走（设置窗同样是应用窗口，不给它单独开后门）。
            settings::SettingsService::apply_window_material(window, cx);
            *slot.borrow_mut() = Some(view.clone());
            cx.new(|cx| gpui_kit::base::Root::new(view, window, cx))
        });
        // 页面实体与窗口句柄一起存（`open_window` 的根视图即上一步包的 `Root`）：
        // 运行期切节的入口是页面实体，不是窗口句柄。
        cx.spawn(async move |this, cx| match open.await {
            Ok(handle) => {
                let page = page_slot.borrow_mut().take();
                if let Some(page) = page {
                    let _ = this.update(cx, |this, cx| {
                        this.settings_window = Some((handle.into(), page.downgrade()));
                        cx.notify();
                    });
                }
            }
            Err(err) => eprintln!("[settings] 打开设置窗口失败: {err}"),
        })
        .detach();
    }

    // ===== Quick Open（统一检索 / 命令面板）宿主装配 =====
    //
    // 浮层本体（输入 / 结果 / 键盘通道 / 防抖与回填）在 `quick_open::palette`；
    // 入口控件 / 懒创建 / 挂载 / 动作副作用落地在 `quick_open/host.rs`；
    // 这里只留开关（`Shared::quick_open` 是全应用一份的权威）。

    /// 打开 / 关闭 / 换档 Quick Open（标题栏入口与 `Ctrl+P` 共用默认档；`Ctrl+Shift+O` 跳转档）。
    ///
    /// 三态（审计 D11）：关着 → 打开；开着同档 → 关闭；开着**异档** → 换档不关闭
    /// （与 VSCode「同键位换档」肌肉记忆一致）。`mode` 只在**打开 / 换档边沿**落给浮层；
    /// 关闭由共享开关统一收口（浮层 Esc / 点遮罩 / 执行完）。
    /// `pub(crate)`：标题栏入口控件在 `quick_open/host.rs` 点击时回调。
    pub(crate) fn toggle_quick_open(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let is_open = self.shared.quick_open.get();
        let current = is_open.then_some(self.quick_open_mode_pending);
        let intent = crate::quick_open::host::toggle_intent(is_open, current, mode);
        tracing::info!(?intent, mode = ?mode, "【探针】toggle_quick_open：Quick Open 浮层开关");
        match intent {
            crate::quick_open::host::ToggleIntent::Open
            | crate::quick_open::host::ToggleIntent::Switch => {
                self.shared.quick_open.set(true);
                self.quick_open_open_pending = true;
                self.quick_open_mode_pending = mode;
            }
            crate::quick_open::host::ToggleIntent::Close => {
                self.shared.quick_open.set(false);
            }
        }
        cx.notify();
    }

    /// 草稿箱文件属性弹窗（右键 → 属性；用户点名 2026-10-10：信息少，走弹窗不走 panel）。
    ///
    /// 读 `Shared::scratchpad_file_info`（草稿箱经端口写入）；宿主用 gpui-kit `Dialog`
    /// 包一层（内置 overlay / Esc / 遮罩点击关闭），内容是键值行（`render_scratchpad_file_info_pane`，
    /// 排版走 `DescriptionList`）。
    pub(super) fn render_scratchpad_file_info_popover(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut view = (*self.shared.scratchpad_file_info.borrow()).clone()?;
        // 连接 ID → 展示名：在工作台的连接注册表里查（连接已删除时翻译不到，退化为「—」——
        // 裸 ID 无信息量）。纯内存查找，render 路径可读；与打开草稿预选连接
        // （`lifecycle.rs::scratchpad_preferred_connection`）同一份连接注册表。
        // 刀 B-2b：原走旧 `EditorShared::connection_options()`（同一份列表的镜像），
        // 改为直接读 `Shared::connections`，少一条跨 crate 依赖。
        if let Some(conn_id) = view.db_connection.clone() {
            view.db_connection = self
                .shared
                .connections
                .borrow()
                .iter()
                .find(|conn| conn.id == conn_id)
                .map(|conn| conn.name.clone());
        }
        let shared = self.shared.clone();
        let close = move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, app: &mut App| {
            *shared.scratchpad_file_info.borrow_mut() = None;
            shared.notify_host(app);
        };
        Some(
            Dialog::new(cx)
                .title(div().child(format!("属性 · {}", view.name)))
                .content(
                    move |content: DialogContent, window: &mut Window, cx: &mut App| {
                        let _ = (window, cx);
                        content.child(render_scratchpad_file_info_pane(&view))
                    },
                )
                .button_props(DialogButtonProps::default().show_cancel(false))
                .on_close(close)
                .into_any_element(),
        )
    }

    // ===== LSP 管理器（状态栏入口） =====
    //
    // M7 F-5（口径 ①，矩阵 §7.7）：本版**没有语言服务驱动**——旧端口 `WorkbenchLsp`
    // （Python `.py` → jedi-language-server）已于本刀退场，原因是它的唯一消费者是
    // 不再上屏的旧编辑器面板（新 `EditorView` 没有 LSP 补全 / hover 的接缝）。
    // 因此这里不再有"空闲回收泵"与"状态版本轮询"：没有进程可回收、没有状态会变。
    // 状态指示仍保留一项，如实显示「本版未启用」，点开是原因说明，不摆启停按钮。

    /// 【LSP】状态栏「语言服务」指示 + 管理器浮层（如实「本版未启用」，无启停）
    ///
    /// 触发元素必须是 `Button`（`Popover::trigger` 要求 `Selectable`，元素侧唯一实现者是
    /// `Button`）；用 `.xsmall()` + 自定义变体对齐状态栏本色（`primary` / `primary_foreground`），
    /// 避开把 h_6 的按钮挤进 `text_xs` 的状态栏里把整条撑高。
    pub(super) fn lsp_status_item(&self, cx: &mut Context<Self>) -> AnyElement {
        let block = LspBlock::NotAvailable;
        let (icon, label) = lsp_status_chip(false, false, Some(&block));
        let (fg, hover) = {
            let colors = &cx.theme().colors;
            (colors.primary_foreground, colors.primary_active)
        };
        Popover::new("status-lsp-popover")
            // 状态栏在最下：向左上展开，避开被窗口下缘截断
            .anchor(Anchor::BottomRight)
            .offset(ui::STATUS_LSP_OFFSET)
            .trigger(
                Button::new("status-lsp")
                    .custom(
                        ButtonCustomVariant::new(cx)
                            .color(cx.theme().transparent)
                            .foreground(fg)
                            .hover(hover),
                    )
                    .xsmall()
                    .icon(icon)
                    .label(label)
                    .tooltip(tr("语言服务（LSP）")),
            )
            .content(|_state, _window, cx| render_lsp_manager(cx))
            .into_any_element()
    }

    // ===== 状态栏 =====

    /// 后台取一次「引擎扩展」摘要，写回 `Shared` 后让状态栏重画。
    ///
    /// 取数（`inventory()`：临时内存连接 + 扫扩展目录）必须离开 UI 线程；
    /// 结果落 `Cell`（`Copy`），render 侧只读——与 `engine_chip` 的快照同一口径。
    fn spawn_engine_extensions_probe(&mut self, cx: &mut Context<Self>) {
        let shared = self.shared.clone();
        cx.spawn(async move |_this, cx| {
            let summary = cx
                .background_spawn(async {
                    crate::panels::extensions::summarize_engine_extensions()
                })
                .await;
            shared.set_engine_extension_summary(summary);
            cx.update(|cx| shared.notify_host(cx));
        })
        .detach();
    }

    pub(super) fn render_status_bar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // 【引擎扩展】状态栏 chip 的数字要后台取（`inventory()` 开内存连接 + 扫磁盘），
        // render 里不许 I/O：这里只「领取」一次请求并排到下一次 update。
        // `claim` 当场置位，所以状态栏每帧 render 也只排一次；打开管理面时会被
        // `invalidate_engine_extensions` 重新置回，于是下一帧再取一次。
        if self.shared.claim_engine_extensions_probe() {
            cx.defer_in(window, |this, _window, cx| {
                this.spawn_engine_extensions_probe(cx);
            });
        }
        if self.task_center_pump.is_none() && self.shared.task_center.has_active() {
            cx.defer_in(window, |this, _window, cx| {
                this.ensure_task_center_pump(cx);
            });
        }
        // 【通知】铃铛要拿 window 才能建视图实体（面板浮层需要它）——
        // 同样必须在 `cx.theme()` 之前算：那一步把 cx 借出去了（gpui-kit-dev 的借用约定）。
        let notification_bell = notification::bell(window, cx);
        // 【LSP】语言服务指示 + 管理器浮层（未接端口 = 空元素）——
        // 必须在 `cx.theme()` 之前算：那一步把 cx 借出去了（gpui-kit-dev 的借用约定）。
        let lsp_item = self.lsp_status_item(cx);
        // M7：Mock 任务在跑时给状态栏一个指示 + 取消入口（读面板实体自己的状态，不另存一份）——
        // 必须在 `cx.theme()` 之前算：那一步把 cx 借出去了（gpui-kit-dev 的借用约定）。
        let mock_chip = self
            .shared
            .mock_panel
            .borrow()
            .clone()
            .and_then(|weak| weak.upgrade())
            .map(|panel| mock_status_chip(panel, cx));
        // clone 而不是借用：下面 `engine_popover` 要 `&mut App`（元素状态存取），
        // 而主题色在这之后（`.bg(theme.colors.primary)`）还要用。
        let theme = cx.theme().clone();
        let entity = cx.entity();
        let shared = self.shared.clone();
        let task_center = task_center_item(
            shared.task_center.clone(),
            entity.downgrade(),
            cx,
        );
        // 底栏不再显示「数据连接」（编辑器状态栏已有连接信息）；这个位置改成
        // 「分析引擎」入口：点击从底部弹出健康度 Sheet（设计见
        // docs/architecture/ui/status-bar-analysis-engine.md）。
        let engine_text = crate::components::engine_health::engine_chip_text();
        let engine_read_only = self.shared.project_ui.borrow().read_only;
        let active_label = self.shared.active_left.get().label();
        let left_hidden = self.shared.left_mode.get() == SidebarMode::Hidden;
        let right_hidden = self.shared.right_mode.get() == SidebarMode::Hidden;

        // 左侧独立开关：完全隐藏 / 恢复（恢复时还原隐藏前模式）。
        // 自绘（对齐设计稿 .sb-btn）：显式前景色 + hover 高亮，不依赖 Button 变体样式。
        let left_shared = shared.clone();
        let left_entity = entity.clone();
        let left_toggle = sb_toggle(
            "toggle-left-sidebar",
            IconName::PanelLeftClose,
            if left_hidden {
                "» 恢复"
            } else {
                "« 完全隐藏"
            },
            theme.colors.primary_foreground,
            theme.colors.primary_active,
            move |app| toggle_sidebar_hidden(&left_shared, &left_entity, true, app),
        );

        // 右侧独立开关（镜像）。
        let right_shared = shared.clone();
        let right_entity = entity.clone();
        let right_toggle = sb_toggle(
            "toggle-right-sidebar",
            IconName::PanelRightClose,
            if right_hidden {
                "« 恢复"
            } else {
                "完全隐藏 »"
            },
            theme.colors.primary_foreground,
            theme.colors.primary_active,
            move |app| toggle_sidebar_hidden(&right_shared, &right_entity, false, app),
        );

        // 统计看板入口（受 `layout.dashboard_enabled` 开关控制）：关闭态 chip 不渲染、
        // 面板不挂载、不发起概览取数。点击只置 Shared 请求标志，render defer 建 / 聚焦。
        let dashboard_on = settings::SettingsService::dashboard_enabled(cx);
        let dashboard_shared = shared.clone();
        let dashboard_chip = dashboard_on.then(|| {
            sb_toggle(
                "toggle-dashboard",
                IconName::LayoutDashboard,
                tr("统计看板"),
                theme.colors.primary_foreground,
                theme.colors.primary_active,
                move |app| dashboard_shared.request_dashboard(app),
            )
        });

        // 布局锁定开关。
        let layout_locked = self.shared.layout_locked.get();
        let lock_shared = shared.clone();
        let lock_entity = entity.clone();
        let lock_toggle = sb_toggle(
            "toggle-layout-lock",
            IconName::Settings,
            if layout_locked {
                "解锁布局"
            } else {
                "锁定布局"
            },
            theme.colors.primary_foreground,
            theme.colors.primary_active,
            move |app| {
                let old_state = lock_shared.layout_locked.get();
                let new_state = !old_state;
                lock_shared.layout_locked.set(new_state);
                // 同步到设置页面
                settings::SettingsService::set_layout_locked(new_state, app);
                lock_entity.update(app, |_, cx| cx.notify());
            },
        );

        // 版本标识（真机验证第一眼）。样式与 `status.rs::sb_toggle` 同款
        // （同样的圆角/hover/前景色/图标尺寸），差别只在它需要 `window` 才能开对话框，
        // 而 `sb_toggle` 的签名只有 `&mut App`——故此处内联构造，不额外改公共签名。
        // 放最右端：应用级、低频信息，不抢连接/LSP 的位置。
        let version_chip = {
            use gpui_kit::component::Icon as KitIcon;
            let fg = theme.colors.primary_foreground;
            let hover = theme.colors.primary_active;
            div()
                .id("version-chip")
                .flex_none()
                .h_flex()
                .items_center()
                .gap_1()
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .text_color(fg)
                .hover(move |s| s.bg(hover))
                .child(KitIcon::new(IconName::Info).size_3p5())
                .child(div().child(crate::version::info().tag()))
                .on_click(|_, window, app| {
                    crate::components::version_dialog::open_version_dialog(window, app)
                })
        };

        // 分析引擎入口（替代原「连接：{name}」）：状态栏贴窗口底边，面板从 chip 处
        // 向上开（设计见 docs/architecture/ui/status-bar-analysis-engine.md）。
        //
        // 触发元素必须是 `Button`（`Popover::trigger` 要求 `Selectable`，元素侧唯一实现者是
        // `Button`）；与 `lsp_status_item` 同款：`.xsmall()` + 自定义变体对齐状态栏本色
        // （`primary` / `primary_foreground`），避开把 h_6 的按钮挤进 `text_xs` 的状态栏里撑高整条。
        let engine_chip = {
            use gpui_kit::component::Icon as KitIcon;
            let fg = theme.colors.primary_foreground;
            let hover = theme.colors.primary_active;
            let workbench = entity.downgrade();
            crate::components::engine_health::engine_popover(
                engine_read_only,
                workbench,
                Button::new("engine-health-chip")
                    .custom(
                        ButtonCustomVariant::new(cx)
                            .color(cx.theme().transparent)
                            .foreground(fg)
                            .hover(hover),
                    )
                    .xsmall()
                    .icon(KitIcon::new(CatalogIcon::Database).size_3p5())
                    .label(engine_text)
                    .tooltip(tr("分析引擎健康度")),
                window,
                cx,
            )
        };

        // 引擎扩展入口（状态栏）：紧挨 `engine_chip` 左侧——两者都是「引擎」语义，相邻才读得懂。
        // 数字全来自 `Shared` 里的缓存（render 不 I/O），四态文案见
        // `docs/architecture/plugin/engine-extensions.md` §4.1 / §16。
        // 点开的是**独立窗口**（「能力扩展」）：32 项清单 + 详情 + 策略 + 连接策略，
        // 贴按钮的小浮层放不下（用户 2026-12-18 的明确反馈）。
        let cap_chip = {
            let summary = self.shared.engine_extension_summary();
            let fg = theme.colors.primary_foreground;
            let hover = theme.colors.primary_active;
            // 有偏差才点一个警示点：全就绪时状态栏不许多一个色块
            let dot = (summary.probed && summary.drift > 0)
                .then(|| div().size_1p5().rounded_full().bg(theme.colors.warning));
            let text: SharedString =
                crate::components::engine_capabilities::chip_text(summary).into();
            let shared = self.shared.clone();
            let chip = Button::new("engine-extensions-chip")
                .custom(
                    ButtonCustomVariant::new(cx)
                        .color(cx.theme().transparent)
                        .foreground(fg)
                        .hover(hover),
                )
                .xsmall()
                .label(text)
                .tooltip(tr("能力扩展（分析引擎用的 DuckDB 扩展）"))
                .on_click(move |_, window, cx| {
                    shared.show_engine_extensions(window, cx);
                });
            div()
                .h_flex()
                .items_center()
                .gap_1()
                .when_some(dot, |this, dot| this.child(dot))
                .child(chip)
        };

        // 状态栏背景品牌珊瑚色（theme.colors.primary 派生，见 theme-design §5.4），文字取配对前景色。
        StatusBar::new()
            .bg(theme.colors.primary)
            .text_color(theme.colors.primary_foreground)
            .left(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .child(left_toggle)
                    .child(div().child(active_label)),
            )
            .right(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    // 状态栏去杂乱（需求）：文档级上下文已迁到编辑器自身状态栏，
                    // 全局栏只留应用级信息——Mock 任务 / 分析引擎 / LSP / 右侧开关，
                    // 去掉静态的「DuckDB 就绪」「UTF-8」与重复的「连接：{name}」。
                    .children(mock_chip)
                    .child(task_center)
                    .child(cap_chip)
                    .child(engine_chip)
                    .child(lsp_item)
                    .child(notification_bell)
                    .children(dashboard_chip)
                    .child(lock_toggle)
                    .child(right_toggle)
                    .child(version_chip),
            )
    }
}
