// 本文件在 `pages/` 下，比原先深一层：共用件从祖父模块（`connection_dialog`）取。
use super::super::*;
use shared::i18n::tr_dyn;

/// 网络通道页（刀 3 从 `network_tab.rs` 原样迁入，逻辑零改动）：出口路径（只读）→ 网络节点
/// （有序引用行）→ TLS（一行）。
///
/// 版式依据 2026-12-03 定稿原型（`examples/net_nodes_preview.rs`，提交 `a9a3b877`）：
/// - 一行 = 一个对全局档案的引用；行序即执行顺序，停用行保留但不参与链路；
/// - 「本机 → 每跳 → 目标」的路径由启用行按顺序派生，**只读**；
/// - 增 / 删 / 改序 / 启停只改这一条连接，不碰档案本身（改档案去配置中心）。
///
/// 解析在状态刷新时完成（`state.network_rows`），render 只读缓存，不读 JSON。
pub(crate) fn network_page_ui<H: 'static>(
    state: &Rc<ConnectionDialogState<H>>,
    shared: &Rc<dyn ConnectionDialogHost>,
    entity: &Entity<H>,
    theme: &Theme,
    make_section: &dyn Fn(&'static str, Icon, Hsla, &str, AnyElement) -> Div,
    cx: &App,
) -> Div {
    let shared_click = Rc::clone(shared);
    let rows = state.network_rows.borrow().clone();
    let (chain_hops, chain_tls, chain_error) = net_rows_chain(&rows);

    // ---- 路径节点（横向一排：本机 → 每跳 → 目标；宽度不够时换行） ----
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
            .child(div().flex_shrink_0().child(
                div()
                    .px_1()
                    .rounded(theme.radius)
                    .bg(theme.colors.muted)
                    .text_xs()
                    .text_color(theme.colors.foreground)
                    .child(hop.kind),
            ))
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

    let enabled_count = rows.iter().filter(|r| r.enabled).count();
    let disabled_count = rows.len().saturating_sub(enabled_count);
    let route_broken = chain_error.is_some();
    let tls_on = chain_tls || state.ssl_enabled.get();

    // 摘要句：一句话说清自己在什么拓扑里（失败态优先说为什么）。
    let summary = match chain_error.as_ref() {
        Some(e) => tr_dyn(&format!("链路断点：{}", e)).to_string(),
        None if chain_hops.is_empty() => tr("直连：本机 → 目标数据库").to_string(),
        None => {
            let kinds: Vec<&str> = chain_hops
                .iter()
                .filter(|h| h.kind != "TLS")
                .map(|h| h.kind)
                .collect();
            if kinds.is_empty() {
                tr("经 SSL 档案：仅加密端点，不改路由").to_string()
            } else {
                tr_dyn(&format!(
                    "经 {} 个节点 {} 跳：{}",
                    enabled_count,
                    kinds.len(),
                    kinds.join(" → ")
                ))
                .to_string()
            }
        }
    };

    // 一排横向节点：本机 →（跳）… → 目标。长链只画前 5 跳，超出部分如实计数。
    let mut route = div()
        .h_flex()
        .items_center()
        .gap_1()
        .flex_wrap()
        .w_full()
        .min_w(rems(0.))
        .py_1()
        .child(endpoint(tr("本机客户端"), None, false));
    const MAX_HOPS_IN_PATH: usize = 5;
    for hop in chain_hops.iter().take(MAX_HOPS_IN_PATH) {
        route = route.child(arrow()).child(hop_block(hop));
    }
    if chain_hops.len() > MAX_HOPS_IN_PATH {
        route = route.child(arrow()).child(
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
                    tr_dyn(&format!("还有 {} 跳", chain_hops.len() - MAX_HOPS_IN_PATH)).to_string(),
                ),
        );
    }
    if route_broken {
        // 断点画成危险色节点：链路到此处为止，不是「直达目标」。
        route = route.child(arrow()).child(
            div()
                .flex_shrink_0()
                .v_flex()
                .gap_0p5()
                .px_2()
                .py_1()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.colors.danger)
                .bg(theme.colors.background)
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.danger)
                        .child(tr("链路在此中断")),
                ),
        );
    }
    route = route.child(arrow()).child(endpoint(
        tr("目标数据库"),
        if tls_on {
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
                .text_color(if route_broken {
                    theme.colors.warning
                } else {
                    theme.colors.muted_foreground
                })
                .child(summary),
        )
        .child(route);
    if disabled_count > 0 {
        path_body = path_body.child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(
                    tr_dyn(&format!(
                        "{disabled_count} 行已停用：档案不动，只是这条连接不走它"
                    ))
                    .to_string(),
                ),
        );
    }
    path_body = path_body.child(
        div()
            .text_xs()
            .text_color(theme.colors.muted_foreground)
            .child(
                tr_dyn(&format!(
                    "路线由 {} 条启用引用按顺序派生（共 {} 行），改引用即改路线；此处只读",
                    enabled_count,
                    rows.len()
                ))
                .to_string(),
            ),
    );

    // 整链测试：把启用行按顺序串成一条隧道跑一遍 —— 验「这条连接最终能不能通」。
    // 与行内「测试此节点」是两件事：单跳通 ≠ 整链通（中间那跳可能连不上上游）。
    let chain_test = state.net_test_state("");
    let (chain_line, chain_color) = match chain_test.as_ref() {
        None => (tr("整链未测").to_string(), theme.colors.muted_foreground),
        Some(NetTestState::Running) => (tr("整链测试中…").to_string(), theme.colors.muted_foreground),
        Some(NetTestState::Ok(ms)) => (
            tr_dyn(&format!("✔ 整链通：链路到目标端口 {} ms", ms)).to_string(),
            theme.colors.success,
        ),
        Some(NetTestState::Err(e)) => (
            tr_dyn(&format!("✘ 整链不通：{e}")).to_string(),
            theme.colors.danger,
        ),
    };
    let chain_running = matches!(chain_test, Some(NetTestState::Running));
    path_body = path_body
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .w_full()
                .mt_1()
                .child(
                    Button::new("net-chain-test")
                        .secondary()
                        .with_size(Size::XSmall)
                        .label(if chain_running {
                            tr("测试中…")
                        } else {
                            tr("整链测试")
                        })
                        .disabled(chain_running || enabled_count == 0)
                        .tooltip(tr("按节点顺序把启用的行串成一条隧道，验到目标端口可连"))
                        .on_click({
                            let state = Rc::clone(state);
                            let entity = entity.clone();
                            move |_, window, app| {
                                state.run_net_test_async(None, &entity, window, app);
                            }
                        }),
                )
                .child(div().text_xs().text_color(chain_color).child(chain_line)),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.colors.muted_foreground)
                .child(tr(
                    "整链测试验「这条连接最终通不通」；行内测试只验到那一行为止，两者都保留。目标是连接地址的 host:port，不做数据库认证。",
                )),
        );

    // ---- ② 网络节点：有序引用行 + 工具入口 ----
    let tools = div()
        .h_flex()
        .items_center()
        .gap_2()
        .w_full()
        .child(
            div()
                .flex_1()
                .min_w(rems(0.))
                .child(ref_field_ui(
                    RefField {
                        items: Rc::new(network_ref_entries(&state.network_list.borrow())),
                        filter: Rc::clone(&state.network_ref_kind),
                        // 行模型是「追加」而不是「替换」：始终不高亮已有选中。
                        selected: None,
                        selected_name: None,
                        labels: RefModalLabels::network(),
                        placeholder: "＋ 引用已有节点",
                        disabled: false,
                        on_pick: {
                            let state = Rc::clone(state);
                            let shared = Rc::clone(&shared_click);
                            Rc::new(move |id: Option<String>, window, cx| {
                                state.apply_network_ref_pick(
                                    id.as_deref().unwrap_or(""),
                                    &shared,
                                    window,
                                    cx,
                                );
                            })
                        },
                        on_new: {
                            let shared = Rc::clone(&shared_click);
                            Rc::new(move |window, app| {
                                shared.show_config_center(ManagerKind::Network, window, app);
                            })
                        },
                    },
                    cx,
                )),
        )
        .child({
            let shared = Rc::clone(&shared_click);
            Button::new("net-manage-archives")
                .secondary()
                .with_size(Size::XSmall)
                .label(tr("管理网络档案"))
                .tooltip(tr("在配置中心新建 / 编辑全局网络档案"))
                .on_click(move |_, window, app| {
                    shared.show_config_center(ManagerKind::Network, window, app);
                })
        });

    let mut node_body = div()
        .v_flex()
        .gap(rems(GAP_SM))
        .w_full()
        .child(tools);

    if rows.is_empty() {
        node_body = node_body.child(hint_line(
            theme,
            tr("未引用 = 直连；需要跳板 / 代理 / 多跳，先「管理网络档案」新建，再回来引用。"),
        ));
    }

    for (ix, row) in rows.iter().enumerate() {
        let id = row.id.clone();
        let is_chain = row.is_chain();
        let expanded = state.net_row_expanded(&id);
        let kind_chip = row
            .route
            .as_ref()
            .map(|r| r.kind_label)
            .unwrap_or(tr("缺失"));

        let hop_summary = match (row.route.as_ref(), row.enabled) {
            (None, _) => tr("档案已不存在").to_string(),
            (Some(r), _) if r.error.is_some() => tr("配置无法解析").to_string(),
            (Some(_), false) => tr("已停用").to_string(),
            (Some(r), true) if r.hops.is_empty() => r.exit_text.clone(),
            (Some(r), true) if r.hops.len() == 1 => format!("{} · {}", r.hops[0].kind, r.hops[0].target),
            (Some(r), true) => {
                let kinds: Vec<&str> = r.hops.iter().map(|h| h.kind).collect();
                format!("{} 跳 · {}", r.hops.len(), kinds.join(" → "))
            }
        };

        let mut actions = div()
            .h_flex()
            .items_center()
            .gap_1()
            .child(
                Button::new(format!("net-row-up-{id}"))
                    .ghost()
                    .with_size(Size::XSmall)
                    .label("↑")
                    .tooltip(tr("上移一位"))
                    .disabled(ix == 0)
                    .on_click({
                        let state = Rc::clone(state);
                        let shared = Rc::clone(&shared_click);
                        let id = id.clone();
                        move |_, _, app| {
                            state.move_network_ref(&id, -1, &shared, app);
                        }
                    }),
            )
            .child(
                Button::new(format!("net-row-down-{id}"))
                    .ghost()
                    .with_size(Size::XSmall)
                    .label("↓")
                    .tooltip(tr("下移一位"))
                    .disabled(ix + 1 >= rows.len())
                    .on_click({
                        let state = Rc::clone(state);
                        let shared = Rc::clone(&shared_click);
                        let id = id.clone();
                        move |_, _, app| {
                            state.move_network_ref(&id, 1, &shared, app);
                        }
                    }),
            )
            .child(
                Button::new(format!("net-row-del-{id}"))
                    .ghost()
                    .with_size(Size::XSmall)
                    .label(tr("移除"))
                    .tooltip(tr("从这条连接移除引用（不删档案）"))
                    .on_click({
                        let state = Rc::clone(state);
                        let shared = Rc::clone(&shared_click);
                        let id = id.clone();
                        move |_, _, app| {
                            state.remove_network_ref(&id, &shared, app);
                        }
                    }),
            );
        if is_chain {
            actions = actions.child(
                Button::new(format!("net-row-fold-{id}"))
                    .ghost()
                    .with_size(Size::XSmall)
                    .label(if expanded { tr("收起") } else { tr("展开") })
                    .on_click({
                        let state = Rc::clone(state);
                        let shared = Rc::clone(&shared_click);
                        let id = id.clone();
                        move |_, _, app| {
                            state.toggle_net_row(&id, &shared, app);
                        }
                    }),
            );
        }

        let mut head = div()
            .h_flex()
            .items_center()
            .gap_2()
            .w_full()
            .child(
                div()
                    .flex_shrink_0()
                    .w(rems(1.5))
                    .h(rems(1.5))
                    .rounded(theme.radius)
                    .bg(theme.colors.muted)
                    .text_xs()
                    .text_color(theme.colors.foreground)
                    .text_center()
                    .child((ix + 1).to_string()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px_1()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.colors.border)
                    .text_xs()
                    .text_color(theme.colors.foreground)
                    .child(kind_chip),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(rems(9.))
                    .text_ellipsis()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(row.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(rems(0.))
                    .text_ellipsis()
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .text_color(if row.route.as_ref().is_some_and(|r| r.error.is_some()) {
                        theme.colors.danger
                    } else {
                        theme.colors.muted_foreground
                    })
                    .child(hop_summary),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("连接级")),
            )
            .child(
                Switch::new(format!("net-row-on-{id}"))
                    .checked(row.enabled)
                    .with_size(Size::Small)
                    .accessibility_label(if row.enabled {
                        tr("停用这一行")
                    } else {
                        tr("启用这一行")
                    })
                    .on_change({
                        let state = Rc::clone(state);
                        let shared = Rc::clone(&shared_click);
                        let id = id.clone();
                        move |checked: &bool, _, app| {
                            state.set_network_ref_enabled(&id, *checked, &shared, app);
                        }
                    }),
            )
            .child(actions);
        if !row.enabled {
            head = head.opacity(0.55);
        }

        let mut body = div()
            .v_flex()
            .gap_2()
            .w_full()
            .p_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.colors.border)
            .bg(theme.colors.background)
            .child(head);

        if expanded {
            // 只有「自建的多跳链」能就地增删跳；引用 / 快照档案与单节点档案都只读。
            let editable = is_chain && !row.imported;
            if let Some(r) = row.route.as_ref().filter(|r| r.error.is_none()) {
                let mut hops_ui = div().v_flex().gap_1().w_full().pl(rems(3.5));
                for (hi, hop) in r.hops.iter().enumerate() {
                    let mut hop_row = div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_shrink_0()
                                .w(rems(2.5))
                                .text_xs()
                                .text_color(theme.colors.muted_foreground)
                                .child(format!("{}.{}", ix + 1, hi + 1)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px_1()
                                .rounded(theme.radius)
                                .bg(theme.colors.muted)
                                .text_xs()
                                .child(hop.kind),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(rems(0.))
                                .text_ellipsis()
                                .font_family(theme.mono_font_family.clone())
                                .text_xs()
                                .child(hop.target.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(theme.colors.info)
                                .child(hop.auth.clone()),
                        );
                    if editable {
                        let hop_len = r.hops.len();
                        let chain_id = id.clone();
                        hop_row = hop_row
                            .child(
                                Button::new(format!("net-hop-up-{id}-{hi}"))
                                    .ghost()
                                    .with_size(Size::XSmall)
                                    .label("↑")
                                    .tooltip(tr("这一跳上移"))
                                    .disabled(hi == 0)
                                    .on_click({
                                        let state = Rc::clone(state);
                                        let shared = Rc::clone(&shared_click);
                                        let chain_id = chain_id.clone();
                                        move |_, _, app| {
                                            state.move_chain_hop(
                                                &chain_id, hi, -1, &shared, app,
                                            );
                                        }
                                    }),
                            )
                            .child(
                                Button::new(format!("net-hop-down-{id}-{hi}"))
                                    .ghost()
                                    .with_size(Size::XSmall)
                                    .label("↓")
                                    .tooltip(tr("这一跳下移"))
                                    .disabled(hi + 1 >= hop_len)
                                    .on_click({
                                        let state = Rc::clone(state);
                                        let shared = Rc::clone(&shared_click);
                                        let chain_id = chain_id.clone();
                                        move |_, _, app| {
                                            state.move_chain_hop(&chain_id, hi, 1, &shared, app);
                                        }
                                    }),
                            )
                            .child(
                                Button::new(format!("net-hop-del-{id}-{hi}"))
                                    .ghost()
                                    .with_size(Size::XSmall)
                                    .label("×")
                                    .tooltip(tr("从链里删掉这一跳（不删资源本身）"))
                                    .on_click({
                                        let state = Rc::clone(state);
                                        let shared = Rc::clone(&shared_click);
                                        let chain_id = chain_id.clone();
                                        move |_, _, app| {
                                            state.remove_chain_hop(&chain_id, hi, &shared, app);
                                        }
                                    }),
                            );
                    }
                    hops_ui = hops_ui.child(hop_row);
                }
                if editable {
                    hops_ui = hops_ui.child(ref_field_ui(
                        RefField {
                            items: Rc::new(state.net_resources.borrow().clone()),
                            filter: Rc::clone(&state.network_ref_kind),
                            selected: None,
                            selected_name: None,
                            labels: RefModalLabels::network(),
                            placeholder: "＋ 添加跳",
                            disabled: false,
                            on_pick: {
                                let state = Rc::clone(state);
                                let shared = Rc::clone(&shared_click);
                                let chain_id = id.clone();
                                Rc::new(move |picked: Option<String>, _window, cx| {
                                    let Some(resource_id) = picked else { return };
                                    state.add_chain_hop(&chain_id, &resource_id, &shared, cx);
                                })
                            },
                            on_new: {
                                let shared = Rc::clone(&shared_click);
                                Rc::new(move |window, app| {
                                    shared.show_config_center(ManagerKind::Network, window, app);
                                })
                            },
                        },
                        cx,
                    ));
                }
                body = body.child(hops_ui);
            }
            // 节点级测试：只验到这一行为止（含其前所有启用行），不是整条链。
            let node_test = state.net_test_state(&id);
            let (node_line, node_color) = match node_test.as_ref() {
                None => (tr("本节点未测").to_string(), theme.colors.muted_foreground),
                Some(NetTestState::Running) => (
                    tr("本节点测试中…").to_string(),
                    theme.colors.muted_foreground,
                ),
                Some(NetTestState::Ok(ms)) => (
                    tr_dyn(&format!("✔ 本节点通（含其前启用行）：{ms} ms")).to_string(),
                    theme.colors.success,
                ),
                Some(NetTestState::Err(e)) => (
                    tr_dyn(&format!("✘ 本节点不通：{e}")).to_string(),
                    theme.colors.danger,
                ),
            };
            let node_running = matches!(node_test, Some(NetTestState::Running));
            body = body
                .child(
                    div()
                        .pl(rems(3.5))
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .w_full()
                        .child(
                            Button::new(format!("net-row-test-{id}"))
                                .secondary()
                                .with_size(Size::XSmall)
                                .label(if node_running {
                                    tr("测试中…")
                                } else {
                                    tr("测试此节点")
                                })
                                .disabled(node_running || !row.enabled)
                                .tooltip(tr("只测到这一行为止的链路（含其前的启用行）"))
                                .on_click({
                                    let state = Rc::clone(state);
                                    let entity = entity.clone();
                                    let id = id.clone();
                                    move |_, window, app| {
                                        state.run_net_test_async(
                                            Some(id.clone()),
                                            &entity,
                                            window,
                                            app,
                                        );
                                    }
                                }),
                        )
                        .child(div().text_xs().text_color(node_color).child(node_line)),
                )
                .child({
                    let (tip, tip_color) = if editable {
                        (
                            tr("你建的链 · 可增删跳；改动直接写回全局档案（引用它的连接一起生效）"),
                            theme.colors.info,
                        )
                    } else if is_chain {
                        (
                            tr("引用链 · 别人存的，只读；要改跳进配置中心编辑那条链"),
                            theme.colors.muted_foreground,
                        )
                    } else {
                        (
                            tr("来自档案，只读；要改连接信息进配置中心编辑那条档案"),
                            theme.colors.muted_foreground,
                        )
                    };
                    div()
                        .pl(rems(3.5))
                        .text_xs()
                        .text_color(tip_color)
                        .child(tip)
                });
            if let Some((bad_chain, msg)) = state.net_chain_edit_error.borrow().as_ref()
                && bad_chain == &id {
                    body = body.child(
                        div()
                            .pl(rems(3.5))
                            .text_xs()
                            .text_color(theme.colors.danger)
                            .child(tr_dyn(&format!("改跳失败：{msg}")).to_string()),
                    );
                }
        }

        node_body = node_body.child(body);
    }

    // TLS 跳：不改路由，固定在末尾（连接级开关仍绑「常规 › 连接安全」）。
    let tls_color = if tls_on {
        theme.colors.info
    } else {
        theme.colors.muted_foreground
    };
    node_body = node_body.child(
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .w_full()
            .p_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.colors.border)
            .bg(theme.colors.background)
            .child(
                div()
                    .flex_shrink_0()
                    .w(rems(1.5))
                    .h(rems(1.5))
                    .rounded(theme.radius)
                    .bg(theme.colors.muted)
                    .text_xs()
                    .text_color(theme.colors.muted_foreground)
                    .text_center()
                    .child("—"),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px_1()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.colors.border)
                    .text_xs()
                    .child("TLS"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(rems(0.))
                    .text_xs()
                    .text_color(tls_color)
                    .child(if tls_on {
                        tr("端点加密（不改路由）· 固定在末尾 · 由档案或「连接安全」启用").to_string()
                    } else {
                        tr("端点加密（不改路由）· 未启用（在 常规 › 连接安全 配置）").to_string()
                    }),
            ),
    );

    div()
        .v_flex()
        .gap(rems(GAP_MD))
        .child(make_section(
            "net-path",
            lucide("icons/shield.svg"),
            theme.colors.primary,
            tr("出口路径"),
            path_body.into_any_element(),
        ))
        .child(make_section(
            "net-order",
            lucide("icons/folders.svg"),
            theme.colors.muted_foreground,
            tr("网络节点"),
            node_body.into_any_element(),
        ))
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .px_1()
                .child(lucide("icons/lock.svg"))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("行是「对已保存档案的引用」，增删改序只影响这条连接，不改档案本身")),
                ),
        )
}
