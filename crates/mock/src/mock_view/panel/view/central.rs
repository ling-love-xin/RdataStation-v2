//! 中央四段里「由面板提供」的那几块。
//!
//! 中央区的骨架（分栏 / 滚动 / 焦点）在 `detail/render.rs`；这里只造段内内容——
//! 为什么放在面板侧：这些块要读写面板状态（当前表 / 输入框 / 任务 / 出口），
//! 而 `MockDetailView` 只是「某张表的一个 tab」，它通过 `panel.update` 取这些块。
//!
//! 四段与这里的对应：
//! - 段 ① 表名 + 段 ② 表级参数 → [`MockPanel::render_identity`]
//! - 段 ③ 列构造的工具条 → [`MockPanel::render_column_tools`]
//! - 段 ⑤ 出口栏（生成 / 落库 / 导出 / 草稿箱）→ [`MockPanel::render_sink_bar`]
//!
//! 段 ④（列清单本体）与段 ⑥（数据预览表）分别在 `detail/fields.rs`、`detail/render.rs`。

use super::*;
use shared::i18n::tr;

impl MockPanel {
    /// 段 ① + ②：这张表的身份（表名）与量（行数 / 种子 / 语言）。
    ///
    /// 三段输入共用一行：它们回答的是同一个问题「生成什么样的数据」——
    /// 拆成两行会让中央最贵的那点高度（表头）吃掉半屏。
    pub(crate) fn render_identity(
        &mut self,
        id: u64,
        tab_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.ensure_inputs_for(id, window, cx);
        let theme = cx.theme().clone();
        let options = self.config_for(id).options.clone();
        let inputs = self.config_inputs.get(&id);
        let running = self.is_running();

        let mut row = div().h_flex().items_center().gap_2().w_full();
        if let Some(inputs) = inputs {
            row = row
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&inputs.table).xsmall()),
                )
                .child(
                    div()
                        .flex_none()
                        .w(rems(6.5))
                        .child(Input::new(&inputs.rows).xsmall()),
                )
                .child(
                    div()
                        .flex_none()
                        .w(rems(6.5))
                        .child(Input::new(&inputs.seed).xsmall()),
                );
        }

        // 语言：13 个地区的下拉（`LOCALES` 是唯一清单，别处不再列一遍）
        let locale_id = id;
        let panel = cx.entity();
        row = row.child(
            dropdown_button(
                format!("mock-locale-{locale_id}-{tab_key}"),
                locale_label(&options.locale),
            )
            .disabled(running)
            .dropdown_menu(move |menu, _window, _cx| {
                let mut menu = menu;
                for locale in LOCALES.iter() {
                    let panel = panel.clone();
                    let label = locale_label(locale);
                    let chosen = locale.clone();
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                        let chosen = chosen.clone();
                        panel.update(app, |panel, cx| {
                            panel.set_locale(locale_id, chosen, cx);
                        });
                    }));
                }
                menu
            }),
        );

        // 表注释单独一行：只有落库消费（`COMMENT ON TABLE`），挤进上面那行会把表名压没
        let mut comment_row = div().h_flex().items_center().gap_2().w_full();
        if let Some(inputs) = inputs {
            comment_row = comment_row
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr("注释")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&inputs.comment).xsmall()),
                );
        }

        div()
            .v_flex()
            .gap_1()
            .w_full()
            .child(row)
            .child(comment_row)
            .child(card_note(
                &theme,
                tr("表名就是出口的文件名与落库的表名：不加前后缀，撞名才追加序号。注释只在落库时写进 DuckDB"),
            ))
    }

    /// 改语言（表级；行数 / 种子由输入框自己写回，语言没有输入框）。
    pub(crate) fn set_locale(&mut self, id: u64, locale: Locale, cx: &mut Context<Self>) {
        if self.config_for(id).options.locale == locale {
            return;
        }
        self.config_mut(id).options.locale = locale;
        self.invalidate_run_of(id);
        cx.notify();
    }

    /// 当前筛选词下这张表还剩几列（与 `detail::fields` 的渲染同一口径，不另写一份）。
    pub(crate) fn visible_column_count(&self, id: u64, cx: &App) -> usize {
        let query = self.column_filter_query(id, cx);
        self.config_for(id)
            .columns
            .iter()
            .filter(|column| {
                column_matches(
                    &query,
                    &column.def.name,
                    generator_catalog::spec_of(&column.def.generator).label,
                    &column_type_label(&column.def.data_type),
                    &column.confidence,
                )
            })
            .count()
    }

    /// 预览段的「前 N 行」档（`PREVIEW_LIMIT_CHOICES` 是唯一档位清单）。
    ///
    /// 档位超过生成时的取样行数就要重查临时表（`set_preview_limit` 自己判断）。
    pub(crate) fn render_preview_limit_menu(
        &mut self,
        tab_key: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = self.preview_limit;
        let panel = cx.entity();
        div().child(
            dropdown_button(
                format!("mock-preview-limit-{tab_key}"),
                format!("前 {current} 行"),
            )
            .dropdown_menu(move |menu, _window, _cx| {
                let mut menu = menu;
                for choice in PREVIEW_LIMIT_CHOICES {
                    let panel = panel.clone();
                    let selected = choice == current;
                    let label = format!("{}{choice} 行", if selected { "✓ " } else { "" });
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _window, app| {
                        panel.update(app, |panel, cx| panel.set_preview_limit(choice, cx));
                    }));
                }
                menu
            }),
        )
    }

    /// 新列名（`col`、`col_2`…）：同表内不重名，用户随即会改。
    pub(crate) fn free_column_name(&self, base: &str) -> String {
        let taken = |name: &str| {
            self.draft()
                .columns
                .iter()
                .any(|column| column.def.name == name)
        };
        if !taken(base) {
            return base.to_string();
        }
        let mut n = 2;
        loop {
            let candidate = format!("{base}_{n}");
            if !taken(&candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    /// 「导出」的落点：`{默认目录}/{表名}.{ext}`（撞名由引擎侧追加序号，绝不覆盖）。
    pub(crate) fn export_path_for(&self, format: &MockExportFormat) -> String {
        let dir = self.host.export_dir();
        let name = self.export_file_name(format);
        if dir.is_empty() {
            name
        } else {
            std::path::Path::new(&dir)
                .join(name)
                .to_string_lossy()
                .to_string()
        }
    }

    /// 段 ③ 的工具条：计数 → 预设 / 导入结构 → 弹性 → 筛选 → 加列。
    ///
    /// 顺序固定：左组是「批量起手」，右组是「定位 + 新增」；无列态与有列态位置一律不动。
    pub(crate) fn render_column_tools(
        &mut self,
        id: u64,
        tab_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.ensure_inputs_for(id, window, cx);
        let theme = cx.theme().clone();
        let total = self.config_for(id).columns.len();
        let shown = self.visible_column_count(id, cx);
        let running = self.is_running();
        let count_text = if shown == total {
            format!("{total} 列")
        } else {
            format!("{shown} / {total} 列 · 已筛选")
        };

        let mut bar = div()
            .h_flex()
            .items_center()
            .gap_2()
            .w_full()
            .px_2()
            .py_1()
            .rounded(theme.radius)
            .bg(theme.colors.list);

        // 预设：一列一个预设，点一下就把整列建好（含生成器与参数）
        let preset_panel = cx.entity();
        bar = bar.child(
            dropdown_button(format!("mock-preset-{id}-{tab_key}"), tr("预设"))
                .disabled(running)
                .dropdown_menu(move |menu, _window, _cx| {
                    let mut menu = menu;
                    for preset in builtin_presets() {
                        let preset = preset.clone();
                        let panel = preset_panel.clone();
                        menu = menu.item(PopupMenuItem::new(preset.label).on_click(
                            move |_, _window, app| {
                                let preset = preset.clone();
                                panel.update(app, |panel, cx| {
                                    panel.add_preset_column(&preset, cx);
                                });
                            },
                        ));
                    }
                    menu
                }),
        );

        // 导入结构：从源库拷一张表的列（分析库里的表也在这条路上，由宿主给来源）
        let import_panel = cx.entity();
        let sources = self.sources.to_vec();
        bar = bar.child(
            button(
                format!("mock-import-{id}-{tab_key}"),
                tr("导入结构"),
                ActionKind::Soft,
            )
            .disabled(running || sources.is_empty())
            .on_click(move |_, window, app| {
                import_panel.update(app, |panel, cx| {
                    panel.open_import_dialog(window, cx);
                });
            }),
        );

        bar = bar
            .child(div().flex_1().min_w_0())
            .child(card_note(&theme, count_text));

        // 筛选框：按列名 / 生成器名过滤列清单（与工作集搜索同一口径的前半段）。
        // 无列时传 `enabled = false`——位置留着、只降不透明度，加第一列时工具栏不整体右移。
        bar = bar.child(self.render_column_filter(id, total > 0, window, cx));

        let add_panel = cx.entity();
        bar = bar.child(
            button(
                format!("mock-add-column-{id}-{tab_key}"),
                tr("＋ 列"),
                ActionKind::Main,
            )
            .disabled(running)
            .on_click(move |_, _window, app| {
                add_panel.update(app, |panel, cx| {
                    let name = panel.free_column_name("col");
                    panel.add_column(name, ColumnDataType::Varchar { length: None }, cx);
                });
            }),
        );

        bar
    }

    /// 段 ⑤：出口栏——生成 + 落库 / 导出 / 草稿箱 + 一行状态。
    ///
    /// 生成是**本表唯一的主操作**（主色），三个出口读的是同一次生成的结果；
    /// 未生成时出口一律禁用（点击再报错是噪声）。
    pub(crate) fn render_sink_bar(
        &mut self,
        id: u64,
        tab_key: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let running = self.is_running();
        let generating = self.is_generating();
        let cancel = self.cancel_requested();
        let has_run = !self.config_for(id).columns.is_empty()
            && self.table(id).map(|t| t.run.is_some()).unwrap_or(false);
        // 落库 / 草稿箱要写进项目；导出选的是任意路径，不依赖项目
        let sinks_ready = has_run && !self.host.read_only() && self.host.project_root().is_some();
        let can_export = has_run && !self.host.read_only();

        let panel = cx.entity();
        let mut bar = div().h_flex().items_center().gap_2().w_full().px_2().py_1();

        // 生成（唯一主操作）
        let gen_panel = panel.clone();
        bar = bar.child(
            button(
                format!("mock-generate-{id}-{tab_key}"),
                if generating {
                    tr("生成中…")
                } else {
                    tr("生成")
                },
                ActionKind::Main,
            )
            .disabled(running)
            .on_click(move |_, _window, app| {
                gen_panel.update(app, |panel, cx| {
                    panel.focus_config(id);
                    panel.run_generate(cx);
                });
            }),
        );

        // 落库：进分析库（工作集表 → `mock` schema；名字与这里写的表名逐字一致，撞名再问）
        let persist_panel = panel.clone();
        bar = bar.child(
            button(
                format!("mock-persist-{id}-{tab_key}"),
                tr("落库"),
                ActionKind::Soft,
            )
            .disabled(!sinks_ready || running)
            .on_click(move |_, window, app| {
                persist_panel.update(app, |panel, cx| {
                    panel.focus_config(id);
                    if let Some(pick) = panel.persist_table(cx) {
                        panel.open_land_dialog(pick, window, cx);
                    }
                });
            }),
        );

        // 导出 / 草稿箱：同一份结果的两条文件出口（导出问路径，草稿箱直接落 `{项目}/scratchpad/mock/`）
        let scratch_panel = panel.clone();
        bar = bar.child(
            dropdown_button(format!("mock-export-{id}-{tab_key}"), tr("导出"))
                .disabled(!can_export || running)
                .dropdown_menu(move |menu, _window, _cx| {
                    let mut menu = menu;
                    for (label, format) in FILE_FORMATS {
                        let panel = scratch_panel.clone();
                        let format = format.clone();
                        menu = menu.item(PopupMenuItem::new(label).on_click(
                            move |_, _window, app| {
                                let format = format.clone();
                                panel.update(app, |panel, cx| {
                                    let path = panel.export_path_for(&format);
                                    panel.export_file(&format, path, cx);
                                });
                            },
                        ));
                    }
                    menu
                }),
        );

        let draft_panel = panel.clone();
        bar = bar.child(
            dropdown_button(format!("mock-scratchpad-{id}-{tab_key}"), tr("存草稿箱"))
                .disabled(!sinks_ready || running)
                .dropdown_menu(move |menu, _window, _cx| {
                    let mut menu = menu;
                    for (label, format) in FILE_FORMATS {
                        let panel = draft_panel.clone();
                        let format = format.clone();
                        menu = menu.item(PopupMenuItem::new(label).on_click(
                            move |_, _window, app| {
                                let format = format.clone();
                                panel.update(app, |panel, cx| panel.save_scratchpad(&format, cx));
                            },
                        ));
                    }
                    menu
                }),
        );

        bar = bar.child(div().flex_1().min_w_0());

        // 取消：任务进行中的唯一出口（生成类才能取消，出口类是短任务）
        if running && generating {
            let cancel_panel = panel.clone();
            bar = bar.child(
                button(
                    format!("mock-cancel-{id}-{tab_key}"),
                    if cancel {
                        tr("正在取消…")
                    } else {
                        tr("取消")
                    },
                    ActionKind::Quiet,
                )
                .disabled(cancel)
                .on_click(move |_, _window, app| {
                    cancel_panel.update(app, |panel, cx| panel.cancel_job(cx));
                }),
            );
        }

        // 状态行：失败优先（红），其次成功文案（绿），最后是「还没生成」的提示
        let mut block = div().v_flex().gap_1().w_full().child(bar);
        if let Some(error) = self.error.clone() {
            block = block.child(error_line(&theme, error));
        } else if let Some(outcome) = self.outcome.clone() {
            block = block.child(success_line(&theme, outcome));
        } else if !has_run {
            block = block.child(card_note(
                &theme,
                tr("还没有生成：点「生成」在内存临时表里产出数据，预览跟着来"),
            ));
        }
        block
    }
}
