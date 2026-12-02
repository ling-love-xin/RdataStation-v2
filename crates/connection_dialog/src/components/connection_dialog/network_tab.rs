use super::*;
use shared::i18n::tr_dyn;

/// 网络页：出口路径（只读）→ 网络档案（引用 + 摘要）→ TLS 归属（一行）。
///
/// 版式依据 2026-11-30 用户确认的文字稿：本页回答两件事，先「这条连接怎么走」，
/// 再「能不能换个走法」。路径来自引用档案的真实配置——**解析在状态刷新时完成**
/// （`state.network_route`），render 只读缓存，不读 JSON。
pub(crate) fn network_tab_ui<H: 'static>(
    state: &Rc<ConnectionDialogState<H>>,
    shared: &Rc<dyn ConnectionDialogHost>,
    theme: &Theme,
    make_section: &dyn Fn(&'static str, Icon, Hsla, &str, AnyElement) -> Div,
    cx: &App,
) -> Div {
    let shared_click = Rc::clone(shared);
    let selected_name = state.network_ref.read(cx).selected_value().cloned();
    let route = state.network_route.borrow().clone();
    // 引用字段与「被引用 N 处」共用这条「名称 → id」反查（`network_ref` 存的是档案名）。
    let selected_id = selected_name
        .as_ref()
        .map(|name| name.to_string())
        .and_then(|name| {
            state
                .network_list
                .borrow()
                .iter()
                .find(|n| n.name.as_deref() == Some(name.as_str()))
                .map(|n| n.id.clone())
        });
    // 「被引用 N 处」：分数按 id 查表（表由 `refresh_meta` 批量填好）。
    let net_ref_count = selected_id
        .as_ref()
        .and_then(|id| state.network_ref_counts.borrow().get(id).copied());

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
                // 自带底面：断链文案是 danger 色，压在本页 muted 底色上暗色只有 3.06:1；
                // 放到 `background` 上 4.61:1 达标，也让断点卡从路径里“凸”出来。
                .bg(theme.colors.background)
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
                        .child(ref_field_ui(
                            RefField {
                                items: Rc::new(network_ref_entries(&state.network_list.borrow())),
                                filter: Rc::clone(&state.network_ref_kind),
                                selected: selected_id.clone(),
                                selected_name: selected_name
                                    .as_ref()
                                    .map(|n| n.to_string()),
                                labels: RefModalLabels::network(),
                                placeholder: "不引用（直连）",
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
                                        shared.show_config_center(
                                            ManagerKind::Network,
                                            window,
                                            app,
                                        );
                                    })
                                },
                            },
                            cx,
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
                // 「被引用 N 处」（原型 #netCardRefs）：计数在 `refresh_meta` 按 id 批量取好。
                if let Some(n) = net_ref_count.filter(|n| *n > 0) {
                    archive_body = archive_body.child(digest_row("被引用", format!("{n} 处")));
                }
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
            path_body.into_any_element(),
        ))
        .child(make_section(
            "net-archive",
            lucide("icons/folders.svg"),
            theme.colors.muted_foreground,
            tr("网络档案"),
            archive_body.into_any_element(),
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

