//! 对话框：保存模板 + 导入源库结构 + 场景编辑 + 落库撞名。window.open_dialog 的一问一答，不占中央区。

use shared::i18n::tr;
use super::*;

impl MockPanel {
    /// 「保存为模板」对话框：只问名字——行数 / 种子 / 语言 / 列 / 生成器参数都取当前配置。
    ///
    /// 校验本身在 [`MockPanel::save_template`]；这里提前拒空配置，只是为了别弹一个
    /// 必然失败的框。名字默认填「{目标表名} 配置」。
    pub fn open_save_template_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft().columns.is_empty() {
            self.history_error =
                Some("先加列（或导入结构）再存模板：空配置存下来没有意义".to_string());
            cx.notify();
            return;
        }
        let name = self
            .template_name
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder(tr("模板名"))))
            .clone();
        let suggestion = format!("{} 配置", self.draft().table_name.trim());
        name.update(cx, |state, cx| state.set_value(suggestion, window, cx));

        let panel = cx.entity();
        let columns = self.draft().columns.len();
        let rows = with_thousands(self.draft().options.rows as u64);
        window.open_dialog(cx, move |dialog, _window, cx| {
            let theme = cx.theme();
            let body = div()
                .v_flex()
                .gap_2()
                .child(hint_line(
                    theme,
                    format!(
                        "存下当前配置：{rows} 行 · {columns} 列（含生成器与参数）。目标表名不存——套用时按当时的输入走。"
                    ),
                ))
                .child(form_line(theme, "模板名", &name));
            let panel_save = panel.clone();
            let input = name.clone();
            dialog.title(tr("保存为模板")).child(body).footer(
                DialogFooter::new()
                    .child(
                        button("mock-template-dialog-cancel", "取消", ActionKind::Soft).on_click(
                            move |_, window, app| {
                                window.close_dialog(app);
                            },
                        ),
                    )
                    .child(
                        button("mock-template-dialog-ok", "保存", ActionKind::Main).on_click(
                            move |_, window, app| {
                                let value = input.read(app).value().to_string();
                                panel_save.update(app, |panel, cx| panel.save_template(value, cx));
                                window.close_dialog(app);
                            },
                        ),
                    ),
            )
        });
    }

    /// ⇄ 连接菜单选中：记下连接后直接进导入对话框（库 / schema 由对话框按连接记录预填，
    /// 见 [`Self::open_import_dialog`] 的 `panel_match` 分支）——对应原型 conn-pop 的
    /// 「选一个连接读它的库表结构」。
    pub fn open_import_for(&mut self, conn_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        *self.import_conn.borrow_mut() = Some(conn_id.to_string());
        self.open_import_dialog(window, cx);
    }

    pub fn open_import_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sources.is_empty() {
            self.sources = self.host.schema_sources();
        }
        let panel_match = self
            .import_conn
            .borrow()
            .clone()
            .and_then(|id| self.sources.iter().find(|s| s.conn_id == id).cloned());
        let catalog = self
            .import_catalog
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder(tr("数据库"))))
            .clone();
        let schema = self
            .import_schema
            .get_or_insert_with(|| {
                cx.new(|cx| InputState::new(window, cx).placeholder(tr("schema（可留空）")))
            })
            .clone();
        let table = self
            .import_table
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder(tr("表名"))))
            .clone();
        if let Some(source) = panel_match.as_ref() {
            let (catalog_value, schema_value, table_value) = (
                source.catalog.clone(),
                source.schema.clone(),
                self.draft().table_name.clone(),
            );
            catalog.update(cx, |s, cx| s.set_value(catalog_value, window, cx));
            schema.update(cx, |s, cx| s.set_value(schema_value, window, cx));
            table.update(cx, |s, cx| s.set_value(table_value, window, cx));
        }

        let panel = cx.entity();
        // `Rc` 包裹：dialog builder 每帧重建，内层菜单闭包逐个 clone 只增计数
        let sources = Rc::new(self.sources.clone());
        let selected = self.import_conn.clone();
        let catalog_input = catalog.clone();
        let schema_input = schema.clone();

        window.open_dialog(cx, move |dialog, _window, cx| {
            let theme = cx.theme();
            let current = selected.borrow().clone();
            let mut body = div().v_flex().gap_2().child(hint_line(
                theme,
                "从源库读取表结构（列名 / 类型 / 可空 / 主键）并自动推断生成器；不读取数据本身。",
            ));
            // 连接：菜单选择（可见触发按钮）——走 `kv` 原语，与下面三行表单同起一条右端基线
            let conn_row = kv(theme, "连接", {
                let selected = selected.clone();
                let catalog_input = catalog_input.clone();
                let schema_input = schema_input.clone();
                let sources = sources.clone();
                let current_label = current
                    .as_deref()
                    .and_then(|id| sources.iter().find(|s| s.conn_id == id))
                    .map(|s| s.label.clone());
                dropdown_button(
                    "mock-import-conn",
                    match current_label {
                        Some(label) => label,
                        None => "选择连接".to_string(),
                    },
                )
                .dropdown_menu(move |menu, _window, _cx| {
                    let mut menu = menu;
                    if sources.is_empty() {
                        return menu.item(PopupMenuItem::new(tr("（暂无数据源）")).disabled(true));
                    }
                    for candidate in sources.iter() {
                        let source = candidate.clone();
                        let selected = selected.clone();
                        let catalog_input = catalog_input.clone();
                        let schema_input = schema_input.clone();
                        menu = menu.item(PopupMenuItem::new(candidate.label.clone()).on_click(
                            move |_, window, app| {
                                // 选中连接：记下 conn_id，并把连接记录的库 / schema 预填进输入框
                                *selected.borrow_mut() = Some(source.conn_id.clone());
                                let catalog = source.catalog.clone();
                                let schema = source.schema.clone();
                                catalog_input.update(app, |s, cx| s.set_value(catalog, window, cx));
                                schema_input.update(app, |s, cx| s.set_value(schema, window, cx));
                            },
                        ));
                    }
                    menu
                })
            });
            body = body.child(conn_row);
            body = body
                .child(form_line(theme, "数据库 / catalog", &catalog))
                .child(form_line(theme, "schema", &schema))
                .child(form_line(theme, "表名", &table));

            let panel_ok = panel.clone();
            let selected_ok = selected.clone();
            dialog.title(tr("导入源库结构")).child(body).footer(
                DialogFooter::new()
                    .child(
                        button("mock-import-cancel", "取消", ActionKind::Soft).on_click(
                            move |_, window, app| {
                                window.close_dialog(app);
                            },
                        ),
                    )
                    .child(button("mock-import-ok", "导入", ActionKind::Main).on_click(
                        move |_, window, app| {
                            panel_ok.update(app, |panel, cx| {
                                let request = SchemaRequest {
                                    conn_id: selected_ok.borrow().clone().unwrap_or_default(),
                                    catalog: panel
                                        .import_catalog
                                        .as_ref()
                                        .map(|i| i.read(cx).value().to_string())
                                        .unwrap_or_default(),
                                    schema: panel
                                        .import_schema
                                        .as_ref()
                                        .map(|i| i.read(cx).value().to_string())
                                        .unwrap_or_default(),
                                    table: panel
                                        .import_table
                                        .as_ref()
                                        .map(|i| i.read(cx).value().to_string())
                                        .unwrap_or_default(),
                                };
                                if request.conn_id.is_empty() {
                                    panel.fail("请选择连接", cx);
                                    return;
                                }
                                if request.table.trim().is_empty() {
                                    panel.fail("请填写表名", cx);
                                    return;
                                }
                                panel.preset_from_source(request, cx);
                            });
                            window.close_dialog(app);
                        },
                    )),
            )
        });
    }
}

impl MockPanel {
    /// 场景编辑对话框：改名 + 本场景的表增删（成员改动**即时生效**，关闭即完成）。
    ///
    /// 为什么成员不攒到「保存」：场景只是「引用哪些表」的容器，增删成员不影响表本身，
    /// 每一步都看得见结果比攒一个草稿更好懂；名字要校验（撞名 / 空名），所以只在保存时提交。
    /// 引用缺口（子表在、父表不在）只提示不拦——关系是逻辑关系，少一张表就少一组取值域。
    pub fn open_scene_dialog(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scene) = self.scene(id) else {
            return;
        };
        let initial = scene.name.clone();
        self.scene_name_error = None;
        let input = self
            .scene_name_input
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder(tr("场景名"))))
            .clone();
        input.update(cx, |state, cx| state.set_value(initial, window, cx));

        let panel = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let theme = cx.theme();
            let (members, candidates, gaps, name_error) = {
                let panel = panel.read(cx);
                let member_ids = panel.scene(id).map(|scene| scene.tables.clone()).unwrap_or_default();
                let members: Vec<(u64, String)> = member_ids
                    .iter()
                    .filter_map(|tid| panel.table(*tid).map(|t| (*tid, t.config.table_name.clone())))
                    .collect();
                let candidates: Vec<(u64, String)> = panel
                    .tables
                    .iter()
                    .filter(|t| !member_ids.contains(&t.id))
                    .map(|t| (t.id, t.config.table_name.clone()))
                    .collect();
                let gaps = panel.scene_dangling(id);
                let name_error = panel.scene_name_error.clone();
                (members, candidates, gaps, name_error)
            };

            let mut body = div().v_flex().gap_3().child(form_line(theme, tr("场景名"), &input));
            if let Some(reason) = name_error {
                body = body.child(error_line(theme, reason));
            }
            body = body.child(card_note(
                theme,
                tr("场景名同时是落库时的 schema 名：不能为空、不能与别的场景重名"),
            ));

            // 本场景的表：一行一张 + 移出（只摘引用，表还在工作集里）
            let mut member_block = div().v_flex().gap_1();
            member_block = member_block.child(card_note(
                &theme,
                format!("本场景的表（{}）：移出只摘引用，表留在工作集", members.len()),
            ));
            for (tid, name) in &members {
                let panel_remove = panel.clone();
                let (tid, name) = (*tid, name.clone());
                member_block = member_block.child(
                    row_card(theme)
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .w_full()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .text_ellipsis()
                                .child(name),
                        )
                        .child(
                            button(
                                format!("mock-scene-unload-{id}-{tid}"),
                                tr("移出"),
                                ActionKind::Quiet,
                            )
                            .on_click(move |_, _window, app| {
                                panel_remove.update(app, |panel, cx| {
                                    panel.remove_table_from_scene(id, tid, cx);
                                    cx.notify();
                                });
                            }),
                        ),
                );
            }
            body = body.child(member_block);

            // 可加入的表：工作集里还没进来的
            if !candidates.is_empty() {
                let mut cand_block = div().v_flex().gap_1().child(card_note(
                    &theme,
                    format!("工作集里还没放进来的表（{}）", candidates.len()),
                ));
                for (tid, name) in &candidates {
                    let panel_add = panel.clone();
                    let (tid, name) = (*tid, name.clone());
                    cand_block = cand_block.child(
                        row_card(theme)
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .w_full()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .text_ellipsis()
                                    .child(name),
                            )
                            .child(
                                button(
                                    format!("mock-scene-load-{id}-{tid}"),
                                    tr("加入"),
                                    ActionKind::Soft,
                                )
                                .on_click(move |_, _window, app| {
                                    panel_add.update(app, |panel, cx| {
                                        panel.add_tables_to_scene(id, &[tid], cx);
                                        cx.notify();
                                    });
                                }),
                            ),
                    );
                }
                body = body.child(cand_block);
            }

            if !gaps.is_empty() {
                body = body.child(warning_line(
                    &theme,
                    format!(
                        "引用缺口：{} 的父表不在这个场景里——生成时这组关系会被跳过（表照样生成）",
                        gaps.join("、")
                    ),
                ));
            }

            let panel_save = panel.clone();
            let input_save = input.clone();
            let panel_del = panel.clone();
            dialog
                .title(tr("编辑场景"))
                .child(body)
                .footer(
                    DialogFooter::new()
                        .child(
                            button(
                                format!("mock-scene-del-{id}"),
                                tr("删除场景"),
                                ActionKind::Quiet,
                            )
                            .on_click(move |_, window, app| {
                                panel_del.update(app, |panel, cx| {
                                    panel.delete_scene(id, cx);
                                });
                                window.close_dialog(app);
                            }),
                        )
                        .child(
                            button(
                                format!("mock-scene-close-{id}"),
                                tr("关闭"),
                                ActionKind::Soft,
                            )
                            .on_click(move |_, window, app| {
                                window.close_dialog(app);
                            }),
                        )
                        .child(
                            button(
                                format!("mock-scene-save-{id}"),
                                tr("保存"),
                                ActionKind::Main,
                            )
                            .on_click(move |_, window, app| {
                                let name = input_save.read(app).value().to_string();
                                let saved = panel_save.update(app, |panel, cx| {
                                    match panel.rename_scene(id, &name, cx) {
                                        Ok(()) => {
                                            panel.scene_name_error = None;
                                            true
                                        }
                                        // 空名 / 撞名都留在这里：关掉对话框用户就不知道名字没改上
                                        Err(reason) => {
                                            panel.scene_name_error = Some(reason);
                                            cx.notify();
                                            false
                                        }
                                    }
                                });
                                if saved {
                                    window.close_dialog(app);
                                }
                            }),
                        ),
                )
        });
    }
}

impl MockPanel {
    /// 落库撞名确认框：整批落点摊开，撞名那几行由用户选「覆盖」或自己填新表名。
    ///
    /// 为什么必须问：覆盖会丢库里那张表的旧数据，改名会影响下游怎么引用它——两条都不能替用户决定。
    /// 这里**没有「追加」**：行数由表的参数决定，往既有表里再塞一批没有语义。
    pub(crate) fn open_land_dialog(
        &mut self,
        pick: LandPick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 输入框在这里一次建好：`InputState` 要 window，而撞名探测发生在点击处理里（没有 window）
        {
            let mut inputs = pick.inputs.borrow_mut();
            for (slot, conflict) in pick.conflicts.iter().enumerate() {
                let state = cx.new(|cx| InputState::new(window, cx).placeholder(tr("新表名")));
                let initial = format!("{}_2", conflict.original);
                state.update(cx, |state, cx| state.set_value(initial, window, cx));
                inputs[slot] = Some(state);
            }
        }
        *self.land_pick.borrow_mut() = Some(pick);

        let slot = self.land_pick.clone();
        let panel = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let theme = cx.theme();
            let guard = slot.borrow();
            let mut body = div().v_flex().gap_2().max_h(rems(20.)).overflow_y_scrollbar();
            if let Some(land) = guard.as_ref() {
                body = body.child(card_note(
                    theme,
                    format!(
                        "{} 张表要落库，其中 {} 张在库里已有同名表",
                        land.items.len(),
                        land.conflicts.len()
                    ),
                ));
                let replace_flags = land.replace.borrow().clone();
                let inputs = land.inputs.borrow().clone();
                for (index, conflict) in land.conflicts.iter().enumerate() {
                    let replace = replace_flags.get(index).copied().unwrap_or(false);
                    let mut row = row_card(theme)
                        .v_flex()
                        .gap_1()
                        .w_full()
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_sm()
                                        .text_ellipsis()
                                        .child(format!("{}.{}", conflict.schema, conflict.original)),
                                )
                                .child(card_note(
                                    theme,
                                    if replace {
                                        tr("覆盖：库里这张表整表重建")
                                    } else {
                                        tr("改名：按下面的名字新建一张")
                                    },
                                )),
                        );
                    if !replace {
                        if let Some(input) = inputs.get(index).and_then(|input| input.clone()) {
                            row = row.child(form_line(theme, tr("新表名"), &input));
                        }
                    }
                    let toggle_panel = panel.clone();
                    let toggle_flags = land.replace.clone();
                    row = row.child(
                        button(
                            format!("mock-land-replace-{index}"),
                            if replace {
                                tr("改回改名新建")
                            } else {
                                tr("改为覆盖")
                            },
                            ActionKind::Quiet,
                        )
                        .on_click(move |_, _, app| {
                            let flags = toggle_flags.clone();
                            toggle_panel.update(app, |_panel, cx| {
                                if let Some(flag) = flags.borrow_mut().get_mut(index) {
                                    *flag = !*flag;
                                }
                                cx.notify();
                            });
                        }),
                    );
                    body = body.child(row);
                }
                if let Some(reason) = land.error.borrow().clone() {
                    body = body.child(error_line(theme, reason));
                }
            }

            let cancel_slot = slot.clone();
            let ok_panel = panel.clone();
            dialog
                .title(tr("落库：表名撞了库里的表"))
                .child(body)
                .footer(
                    DialogFooter::new()
                        .child(
                            button("mock-land-cancel", tr("取消"), ActionKind::Soft).on_click(
                                move |_, window, app| {
                                    *cancel_slot.borrow_mut() = None;
                                    window.close_dialog(app);
                                },
                            ),
                        )
                        .child(
                            button("mock-land-ok", tr("确定"), ActionKind::Main).on_click(
                                move |_, window, app| {
                                    let done =
                                        ok_panel.update(app, |panel, cx| panel.confirm_land(cx));
                                    if done {
                                        window.close_dialog(app);
                                    }
                                },
                            ),
                        ),
                )
        });
    }
}