// 本文件在 `pages/` 下，比其它页深一层：需要的都是 `connection_dialog` 模块里的共用件，
// 所以从祖父模块取（`super` 只是 `pages`，它只导出本页与节点模型）。
use super::super::*;

/// 「连接设置」页（刀 2 归位到 `pages/`；原 `general_tab.rs`，内容未改）。
///
/// 分组顺序按原型（`docs/analysis/DBeaver连接配置页机制分析-2026-12-07.md` §General）：
/// 连接参数 → 数据库认证 → 连接安全（SSL/TLS）。顺序由 [`connection_page_sections`] 单一给出，
/// 渲染只按它的结果决定哪几组存在——别再在渲染里各自写 `if !is_file_db`。
///
/// 传闻里的“一个大函数”就是它：它同时吃 14 个 `Entity`（输入框与下拉）、四份目录/派生数据、
/// 六个动作端点（状态 / 实体 / 宿主 / 管理器 / 结果行 / 三个 Rc 开关），
/// 再加共用的分组构造器 `make_section`。
pub(crate) struct ConnectionPage<'a, H: 'static> {
    /// 当前驱动 id（信息条要显示短名；空 = 未选驱动）。
    pub(crate) driver_value: String,
    /// 认证档案引用下拉。
    pub(crate) auth_ref: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    pub(crate) auth_method: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    /// SSL 模式下拉。
    pub(crate) ssl_mode: &'a Entity<SelectState<SearchableVec<SharedString>>>,
    /// CA 证书路径。
    pub(crate) ssl_ca: &'a Entity<InputState>,
    /// 客户端证书路径。
    pub(crate) ssl_cert: &'a Entity<InputState>,
    /// 私钥路径。
    pub(crate) ssl_key: &'a Entity<InputState>,
    /// 用户名。
    pub(crate) user: &'a Entity<InputState>,
    /// 名称（身份分组的第一项；首次使用引导也用它判断「填写过没有」）。
    pub(crate) name: &'a Entity<InputState>,
    /// 密码（掩码显示，`value()` 仍是明文）。
    pub(crate) pass: &'a Entity<InputState>,
    /// 地址（文件型 = 库文件路径；网络型 = 派生展示的 URI）。
    pub(crate) url: &'a Entity<InputState>,
    /// 主机（地址唯一来源之一）。
    pub(crate) host_input: &'a Entity<InputState>,
    /// 端口（地址唯一来源之一）。
    pub(crate) port_input: &'a Entity<InputState>,
    /// 数据库名（地址唯一来源之一）。
    pub(crate) db_input: &'a Entity<InputState>,
    /// 驱动派生数据（表单字段标签 / 认证方法声明）。
    pub(crate) derived: &'a DriverDerived,
    /// 当前驱动（取 `driver_kind`）。
    pub(crate) current_driver: Option<&'a Driver>,
    /// 类型徽标（图标 + 名称）；`None` = 未选类型。
    pub(crate) type_badge: Option<(String, String)>,
    /// 文件型：只有「连接设置 + 组织」，没有网络 / SSL。
    pub(crate) is_file_db: bool,
    /// 未选驱动：表单整体置灰。
    pub(crate) form_disabled: bool,
    /// 驱动声明的连接字段（决定主机 / 端口 / 数据库三行的存在与标签）。
    pub(crate) form_fields: &'a [FormField],
    /// 对话框状态（选文件 / 分组勾选 / 新建分组都在它身上）。
    pub(crate) state: &'a Rc<ConnectionDialogState<H>>,
    /// 要 notify 的实体。
    pub(crate) entity: &'a Entity<H>,
    /// 宿主（管理器页要重绘）。
    pub(crate) shared: &'a Rc<dyn ConnectionDialogHost>,
    /// 「保存凭据」开关。
    pub(crate) save_credentials: &'a Rc<Cell<bool>>,
    /// 取色。
    pub(crate) theme: &'a Theme,
    /// 共用的分组大纲构造器。
    pub(crate) make_section: &'a dyn Fn(&'static str, Icon, Hsla, &str, AnyElement) -> Div,
    /// 「身份」分组的输入（名称 / 备注 / 作用域 / 驱动 / 项目 / 分组 / 标签）。
    ///
    /// 2026-12-08 起这两态共用：身份属于本页第一组，Header 只显示只读身份条。
    pub(crate) identity: IdentityFields<'a, H>,
}

/// 本页会出现哪些分组，顺序即渲染顺序。
///
/// 与原型（`docs/analysis/DBeaver连接配置页机制分析-2026-12-07.md` §General）一致：
/// 身份永远在最上；文件型没有认证 / SSL；认证仅网络型；SSL 还要驱动声明含 `ssl`
/// （表单一进来就被策略禁用时也显示，好让用户看见那个被锁住的开关）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ConnectionPageSection {
    /// 身份：名称 / 备注 / 作用域 / 驱动 / 项目 / 分组 / 标签（两态共用的唯一编辑位）。
    Identity,
    /// 连接参数：地址 / 端口 / 库 / 用户名 / 密码 / 认证档案引用。
    Connection,
    /// 数据库认证：认证方法 + 凭据来源。
    Auth,
    /// 连接安全（SSL/TLS），标题行右侧是总开关。
    Security,
}

/// 分组集合的**单一事实源**：渲染只按它决定哪几组存在。
///
/// 抽出来是为了能单测——分组顺序是产品口径，不是渲染细节，
/// 之前散在三个 `if` 里，改一处漏一处没人拦得住。
pub(crate) fn connection_page_sections(
    is_file_db: bool,
    driver_declares_ssl: bool,
    form_disabled: bool,
) -> Vec<ConnectionPageSection> {
    let mut sections = vec![
        ConnectionPageSection::Identity,
        ConnectionPageSection::Connection,
    ];
    if !is_file_db {
        sections.push(ConnectionPageSection::Auth);
        if driver_declares_ssl || form_disabled {
            sections.push(ConnectionPageSection::Security);
        }
    }
    sections
}

/// 连接设置页：单列分组大纲（身份 → 连接参数 → 认证 → 安全）。
///
/// 卡片式并排已弃用：窄宽下会换行、卡高不齐、白底白框的输入框几乎看不见。
/// 哪几组出现见 [`connection_page_sections`]（文件型没有认证 / SSL；SSL 还要驱动声明里含 `ssl`）。
/// 身份字段（名称 / 作用域 / 驱动 / 项目 / 分组 / 标签）在 2026-12-08 从 Header 下沉到这里：
/// 两态共用这一份，Header 只剩只读身份条（避免同一字段两个编辑面）。
///
/// `cx` 用于读下拉与输入框当前值（认证方法 / SSL 模式 / 名称 / 地址），不做写回。
pub(crate) fn connection_page_ui<H: 'static>(p: ConnectionPage<'_, H>, cx: &App) -> Div {
    let ConnectionPage {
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
        identity,
    } = p;
    let state = Rc::clone(state);
    let shared = Rc::clone(shared);
    let save_credentials = Rc::clone(save_credentials);
    let entity = entity.clone();

    let auth_ref_selected = auth_ref.read(cx).selected_value().cloned();
    let is_auth_ref = auth_ref_selected.is_some();
    // 「被引用 N 处」与引用字段共用这条「名称 → id」反查（`auth_ref` 存的是档案名）。
    let auth_ref_id = auth_ref_selected
        .as_ref()
        .map(|name| name.to_string())
        .and_then(|name| {
            state
                .auth_list
                .borrow()
                .iter()
                .find(|a| a.name.as_deref() == Some(name.as_str()))
                .map(|a| a.id.clone())
        });
    // 「被引用 N 处」：分数按 id 查表（表由 `refresh_meta` 批量填好）。
    let auth_ref_count = auth_ref_id
        .as_ref()
        .and_then(|id| state.auth_ref_counts.borrow().get(id).copied());

    // 顶部信息条（info-banner）：类型 + 驱动实现（短名）。
    let type_label = type_badge
        .as_ref()
        .map(|(_, n)| n.clone())
        .unwrap_or_default();
    let info_text = if type_badge.is_none() {
        tr("未选择数据库类型 · 请在左侧选择类型后选择驱动实现").to_string()
    } else if driver_value.is_empty() {
        tr_fmt("{} · 未选择驱动实现（右侧下拉）", &[&type_label])
    } else if is_file_db {
        tr_fmt(
            "{} · {} · 文件型数据库 · 无网络与 SSL 配置",
            &[&type_label, &driver_value],
        )
    } else {
        // 支持的方法取自驱动声明（不写死 password / ssh_key）。
        let methods = derived.auth_types.clone();
        let methods_text = if methods.is_empty() {
            tr("驱动未声明认证方法").to_string()
        } else {
            tr_fmt("支持 {} 认证", &[&methods.join(" / ")])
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
    // 地址缺口标记（刀 9a）：被拦过一次之后地址仍空 → 标签加一颗红点，
    // 与「名称 / 驱动」的同口径标记凑成一组（`blocked_hint` 之前不出现，免得一进来满屏红）。
    let missing_url = state.blocked_hint.get() && url.read(cx).value().trim().is_empty();

    // 未选类型 / 驱动：表单整体置灰不可输入（控件仍在，只改可用性）。
    // 分组① 连接设置（**按驱动动态渲染**）：
    // 文件型：地址输入 + 系统文件选择 / 新建（地址框唯一，Header 不再重复）；
    // 网络型：主机 / 端口 / 数据库为**可编辑字段，也是地址的唯一来源**；Header 的 URI 由这三项派生（只读）。
    let settings_body = if is_file_db {
        // 表单容器＝组件 `Form::horizontal`（单列网格）：标签列 / 行距由组件给，
        // 不再手拼 `form_row` + `hint_line`（见 `helpers/form.rs`）。
        dialog_form(theme)
            .child(form_field_danger(
                theme,
                addr_label,
                missing_url,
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
            .child(form_hint(
                theme,
                tr("本地文件路径；「新建文件…」创建库文件（DuckDB 立即初始化可用；SQLite 首次连接自动初始化结构）"),
            ))
    } else {
        let mut form = dialog_form(theme);
        let mode_now = state.conn_mode.get();
        let uri_editable = mode_now == ConnMode::Uri;

        // 行 1：连接方式（主机 / URI）。分段控件 =「主机 / URI」两个互斥编辑位；
        // 切到 URI 时把当前派生串记为「已解析」，不编辑就不会被反解析覆盖字段。
        let mode_row = {
            let state_mode = Rc::clone(&state);
            let entity_mode = entity.clone();
            let url_mode = url.clone();
            let mode_seg = TabBar::new("conn-mode")
                .segmented()
                .with_size(Size::Small)
                .flex_shrink_0()
                .selected_index(mode_now.index())
                .children(ConnMode::LABELS.iter().map(|l| Tab::new().label(tr(l))))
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
            form_field(theme, tr("连接方式"), mode_seg)
        };

        // 行 2：URI。主机模式只读（由字段派生）；URI 模式可编辑（输入即反解析回字段）。
        let uri_row = form_field_danger(
            theme,
            tr("URI"),
            missing_url,
            Input::new(url).disabled(form_disabled || !uri_editable),
        );

        // 行 3：主机 + 端口（一行两个输入框；URI 模式下由 URI 反解析、整行置灰）。
        let host_label = field_spec(form_fields, "host")
            .map(|f| f.label.clone())
            .unwrap_or_else(|| tr("主机").to_string());
        let host_port_row = form_field(
            theme,
            host_label,
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w(rems(0.))
                        .child(Input::new(host_input).disabled(form_disabled || uri_editable)),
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
                        .child(Input::new(port_input).disabled(form_disabled || uri_editable)),
                ),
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
                    .child(
                        Label::new(tr("（后端未接）"))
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
                                OracleNaming::LABELS.iter().map(|l| Tab::new().label(tr(l))),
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
                    .child(
                        Label::new(tr("（后端未接）"))
                            .text_xs()
                            .text_color(theme.colors.muted_foreground),
                    )
                    .into_any_element()
            }
            None => div().into_any_element(),
        };
        let db_row = form_field(
            theme,
            db_label,
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w(rems(0.))
                        .child(Input::new(db_input).disabled(form_disabled || uri_editable)),
                )
                .child(extras),
        );

        form = form
            .child(mode_row)
            .child(uri_row)
            .child(host_port_row)
            .child(db_row);
        if form_fields.is_empty() && !form_disabled {
            form = form.child(form_hint(theme, tr("驱动未声明连接字段：按内置字段展示")));
        }
        form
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
        form_field(
            theme,
            tr("认证方式"),
            div()
                .h_flex()
                .items_center()
                .gap_2()
                // 认证方式：固定宽度（用户 2026-11-30）——不随窗口 / 标签长短伸缩，右侧留给管理与引用框。
                .child(div().w(rems(12.)).flex_shrink_0().child(cell))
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
                // 点开是「选择认证档案」模态（540px 卡片：搜索 + 类型 chips + 行 + 说明 + 底部按钮）。
                .child(
                    div()
                        .flex_1()
                        .min_w(rems(0.))
                        .child(ref_field_ui(
                            RefField {
                                // 条目源现算一份（认证目录是几十条量级，克隆可接受）；render 仍纯读。
                                items: Rc::new(auth_ref_entries(&state.auth_list.borrow())),
                                filter: Rc::clone(&state.auth_ref_kind),
                                selected: auth_ref_id.clone(),
                                selected_name: auth_ref_selected.as_ref().map(|n| n.to_string()),
                                labels: RefModalLabels::auth(),
                                placeholder: "未引用（用下方凭据）",
                                disabled: form_disabled,
                                on_pick: {
                                    let state = Rc::clone(&state);
                                    let shared = Rc::clone(&shared);
                                    Rc::new(move |id: Option<String>, window, cx| {
                                        state.apply_auth_ref_pick(
                                            id.as_deref().unwrap_or(""),
                                            &shared,
                                            window,
                                            cx,
                                        );
                                    })
                                },
                                on_new: {
                                    let shared = Rc::clone(&shared);
                                    Rc::new(move |window, app| {
                                        shared.show_config_center(ManagerKind::Auth, window, app);
                                    })
                                },
                            },
                            cx,
                        )),
                ),
        )
    };
    // 认证卡＝一个 Form：认证方式 +（引用说明 / 用户名·密码 / 方法说明）+ 保存开关。
    // 「保存到凭证中心」始终在，引用档案时置灰（开关语义由状态端点托底）。
    let mut auth_form = dialog_form(theme).child(auth_row1);
    if is_auth_ref {
        // 「被引用 N 处」：计数在 `refresh_meta` 里按 id 批量取好，这里只查表。
        // 计数句是**追加句**（0 处时不出现），所以先拼主句再按需追一句，而不是塞进主模板。
        let mut reuse_note_text = tr_fmt(
            "已引用认证档案 · 认证方法 {} · 用户名/密码只读（修改档案一处全量生效）",
            &[&if auth_method_now.is_empty() {
                tr("（未声明）").to_string()
            } else {
                auth_method_now.clone()
            }],
        );
        if let Some(n) = auth_ref_count
            && n > 0
        {
            // 分隔符留在代码里：让它成为模板的一部分，英文侧就得为一个「 · 」进词表。
            reuse_note_text.push_str(" · ");
            reuse_note_text.push_str(&tr_fmt("被 {} 处引用", &[&n]));
        }
        auth_form = auth_form.child(form_note(reuse_note(theme, &reuse_note_text)));
    } else if auth_uses_credentials {
        auth_form = auth_form
            .child(form_field(
                theme,
                field_spec(form_fields, "username")
                    .map(|f| f.label.clone())
                    .unwrap_or_else(|| "用户名".to_string()),
                Input::new(user).disabled(form_disabled),
            ))
            .child(form_field(
                theme,
                field_spec(form_fields, "password")
                    .map(|f| f.label.clone())
                    .unwrap_or_else(|| "密码".to_string()),
                // 凭据：默认掩码（眼睛按钮可临时查看）；
                // 掩码只影响显示，`value()` 仍是真实文本（保存/测试拿到的是明文）。
                // 右侧挂强度提示（三点 + 档位字）：空值 / 掩码无关，判的是真实文本。
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(rems(0.))
                            .child(Input::new(pass).mask_toggle().disabled(form_disabled)),
                    )
                    .children(password_strength_meter(
                        theme,
                        pass.read(cx).value().as_ref(),
                    )),
            ));
    } else {
        let note = tr_fmt(
            "当前认证方式「{}」不使用用户名 / 密码（驱动声明：{}）",
            &[&auth_method_now, &derived.auth_types.join(" / ")],
        );
        auth_form = auth_form.child(form_hint(theme, note));
    }
    // 「保存到凭证中心」开关（P0-4，2026-10-24，对齐 DBeaver `setSavePassword(true)`）：
    // 关 = 密码不写入凭证中心（仅本次会话可用）；引用档案时密文在档案里，开关置灰。
    let auth_body = auth_form.child(form_field(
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
    let ssl_body = {
        let mut form = dialog_form(theme).child(form_field(
            theme,
            tr("模式"),
            Select::new(ssl_mode)
                .placeholder(tr("选择 SSL 模式…"))
                .disabled(ssl_disabled),
        ));
        if ssl_selected == "disable" {
            form = form.child(form_hint(
                theme,
                tr("未启用 TLS（disable / prefer / require / verify-ca / verify-full）"),
            ));
        } else {
            form = form
                .child(form_field(
                    theme,
                    tr("CA 证书"),
                    Input::new(ssl_ca).disabled(ssl_disabled),
                ))
                .child(form_field(
                    theme,
                    tr("客户端证书"),
                    Input::new(ssl_cert).disabled(ssl_disabled),
                ))
                .child(form_field(
                    theme,
                    tr("私钥"),
                    Input::new(ssl_key).disabled(ssl_disabled),
                ));
        }
        form
    };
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
                    .child(tr(
                        "第一次配置数据源？① 左侧选数据库类型 → ② 选驱动实现 → ③ 填连接信息（文件型用「打开文件…」/「新建文件…」）→ ④ Ctrl+T 测试 → ⑤ Ctrl+Enter 保存",
                    ))
                    .child(
                        div().text_color(theme.colors.muted_foreground).child(tr(
                            "未保存的填写会留在左侧「草稿」区（关闭对话框不丢）；已保存的连接从数据源导航栏进入编辑。",
                        )),
                    ),
            )
        } else {
            None
        }
    };

    // 连接设置页：**单列分组大纲**（info-banner 常驻 + 分组；分组可折叠）。
    // 分组集合与顺序来自 `connection_page_sections`，这里只负责把每组的内容装进去。
    let sections = connection_page_sections(is_file_db, driver_declares_ssl, form_disabled);
    let mut outline = div()
        .w_full()
        .v_flex()
        .gap(rems(GAP_MD))
        .when_some(onboarding, |d, o| d.child(o))
        .child(info_banner);
    if sections.contains(&ConnectionPageSection::Identity) {
        // 身份在页面最上（用户 2026-12-08 裁定）：名称 / 备注 / 作用域 / 驱动 / 项目 / 分组 / 标签。
        // 两态共用，Header 只显示只读身份条。
        // 外层 `debug_selector` 是窗口级测试锚点：证明「身份这一节长在页面里」，两态都该有。
        outline = outline.child(
            div()
                .debug_selector(|| "conn-identity".to_string())
                .child(make_section(
                    "identity",
                    lucide("icons/user-round.svg"),
                    theme.colors.primary,
                    tr("身份"),
                    identity_group_ui(identity).into_any_element(),
                )),
        );
    }
    outline = outline.child(make_section(
        "conn",
        lucide("icons/database.svg"),
        theme.colors.primary,
        tr("连接设置"),
        settings_body.into_any_element(),
    ));
    if sections.contains(&ConnectionPageSection::Auth) {
        outline = outline.child(make_section(
            "auth",
            lucide("icons/lock.svg"),
            theme.colors.primary,
            tr("数据库认证"),
            auth_body.into_any_element(),
        ));
    }
    if sections.contains(&ConnectionPageSection::Security) {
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
            ssl_body.into_any_element(),
        ));
    }
    outline
}

#[cfg(test)]
mod tests {
    use super::{connection_page_sections, ConnectionPageSection};
    use ConnectionPageSection::{Auth, Connection, Identity, Security};

    #[test]
    fn identity_is_always_the_first_group() {
        // 身份（名称 / 作用域 / 驱动 / 项目 / 分组 / 标签）两态都要有，且永远在最上。
        for (is_file_db, ssl, disabled) in [
            (true, false, false),
            (false, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            let sections = connection_page_sections(is_file_db, ssl, disabled);
            assert_eq!(sections.first(), Some(&Identity));
        }
    }

    #[test]
    fn file_db_has_no_auth_nor_security() {
        // 文件型库（SQLite / DuckDB 文件）没有网络认证也没有 TLS。
        assert_eq!(
            connection_page_sections(true, true, false),
            vec![Identity, Connection]
        );
        assert_eq!(
            connection_page_sections(true, true, true),
            vec![Identity, Connection]
        );
    }

    #[test]
    fn network_db_without_ssl_declaration_stops_at_auth() {
        assert_eq!(
            connection_page_sections(false, false, false),
            vec![Identity, Connection, Auth]
        );
    }

    #[test]
    fn ssl_declaration_adds_security_group() {
        assert_eq!(
            connection_page_sections(false, true, false),
            vec![Identity, Connection, Auth, Security]
        );
    }

    #[test]
    fn policy_disabled_form_still_shows_security_group() {
        // 表单被全量禁用时也要露出 SSL 组，否则用户看不到「被策略锁住」这件事。
        assert_eq!(
            connection_page_sections(false, false, true),
            vec![Identity, Connection, Auth, Security]
        );
    }
}
