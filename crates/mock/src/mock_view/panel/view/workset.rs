//! 右栏第二区：工作集——全部设计的表（勾选场景后只显示该场景的表）。
//!
//! 行结构：`[勾选] 状态点 表名  N 列 · N 行  [✕]`，表下面挂它的关系子行（`↳ 子.列 → 父.列`）。
//! 点一行 = 在中央打开这张表；勾选 = 加入多选集合（≥2 张时区底出现集合出口条）。

use shared::i18n::tr;
use super::*;

impl MockPanel {
    /// 表行的状态点（六态：三档落库 + 三档生成）。
    fn status_dot(&self, theme: &Theme, status: TableStatus) -> Div {
        let color = match status {
            TableStatus::Persisted => theme.colors.primary,
            TableStatus::NotPersisted => theme.colors.primary.opacity(0.35),
            TableStatus::DanglingParent | TableStatus::Failed => theme.colors.danger,
            TableStatus::Generating => theme.colors.primary,
            TableStatus::Idle => theme.colors.border,
        };
        style::status_dot(color)
    }

    /// 第二区渲染。
    pub(crate) fn render_workset(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let visible = self.visible_tables();
        let entity = cx.entity();
        let query = self.search_query(cx);

        let mut list = div().v_flex().gap_1().w_full();
        let mut shown = 0usize;

        for id in visible.iter().copied() {
            let Some(table) = self.table(id) else {
                continue;
            };
            // 搜索过滤：表名 / 列名 / 生成器名任一命中即显示（与中央列过滤同一口径）
            if !query.is_empty() {
                let hit = table.config.table_name.to_lowercase().contains(&query)
                    || table.config.columns.iter().any(|col| {
                        col.def.name.to_lowercase().contains(&query)
                            || generator_catalog::spec_of(&col.def.generator)
                                .label
                                .to_lowercase()
                                .contains(&query)
                    });
                if !hit {
                    continue;
                }
            }
            shown += 1;

            let name = table.config.table_name.clone();
            let cols = table.config.columns.len();
            let rows = u64::from(table.config.options.rows);
            let status = self.table_status(&name);
            let is_current = self.current == Some(id);
            let picked = self.picked_tables.contains(&id);
            // 关系子行：这张表**引用别人**的那些（父表也在这批可见表里才画）
            let outgoing: Vec<String> = self
                .relations_among(&visible)
                .into_iter()
                .filter(|rel| rel.child_table == name)
                .map(|rel| rel.label())
                .collect();

            let click_entity = entity.clone();
            let mut card = if is_current {
                row_card_selected(&theme)
            } else {
                row_card_interactive(&theme)
            }
            .id(("mock-workset-row", id))
            .h_flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .on_click(move |_, window, app| {
                let entity = click_entity.clone();
                entity.update(app, |panel, cx| {
                    panel.focus_config(id);
                    panel.open_table_detail_by_id(id, window, cx);
                });
            });

            // 勾选框：多选的唯一入口。点它不能连带打开中央（stop_propagation）
            let pick_entity = entity.clone();
            card = card.child(
                style::pick_box(picked, &theme)
                    .id(("mock-pick-table", id))
                    .on_click(move |_, _window, app| {
                        app.stop_propagation();
                        let entity = pick_entity.clone();
                        entity.update(app, |panel, cx| {
                            panel.toggle_pick_table(id);
                            cx.notify();
                        });
                    },
                ),
            );

            card = card
                .child(self.status_dot(&theme, status))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_ellipsis()
                        .child(name.clone()),
                )
                .child(card_note(
                    &theme,
                    format!("{} 列 · {}", cols, with_thousands(rows)),
                ));

            // 行尾的删表按钮（hover 才显形：常显会让清单看起来像一堆删除按钮）
            let del_entity = entity.clone();
            card = card.child(
                danger_icon_button(
                    format!("mock-del-table-{id}"),
                    IconName::Delete,
                    "删除这张表（会从所有场景里一并摘掉引用）",
                    &theme,
                )
                .on_click(move |_, _window, app| {
                    app.stop_propagation();
                    let entity = del_entity.clone();
                    entity.update(app, |panel, cx| panel.delete_table(id, cx));
                }),
            );

            let mut block = div().v_flex().gap_1().w_full().child(card);
            for relation in outgoing {
                block = block.child(
                    div()
                        .pl(px(style::RELATION_INDENT))
                        .text_xs()
                        .text_color(text_hint(&theme))
                        .text_ellipsis()
                        .child(format!("↳ {relation}")),
                );
            }
            list = list.child(block);
        }

        let head_count = if self.scene_filter.is_empty() {
            self.tables.len()
        } else {
            shown
        };

        let mut body = div().v_flex().gap_2().w_full();
        if shown == 0 {
            body = body.child(
                div()
                    .w_full()
                    .py_2()
                    .text_xs()
                    .text_color(text_hint(&theme))
                    .child(if self.tables.is_empty() {
                        tr("还没有表：点上方 ＋ 新建一张").to_string()
                    } else {
                        tr("没有匹配的表").to_string()
                    }),
            );
        } else {
            body = body.child(list);
        }

        let collapsed = self.workset_collapsed;
        let toggle_entity = entity.clone();
        // 段头四颗**常驻**动作（生成 → 落库 → 存草稿 → 导出）：没勾选任何行时全灰。
        // 「加表 / 加场景」在**工具栏**上（面板级：创建 + 查找，永远可用），不挪到这里。
        let picked = self.picked_tables.clone();
        let picked_ready = picked
            .iter()
            .filter(|id| {
                self.table(**id)
                    .map(|table| table.run.is_some())
                    .unwrap_or(false)
            })
            .count();
        let running = self.is_running();
        let read_only = self.host.read_only();
        let can_write = !read_only && self.host.project_root().is_some();
        let has_pick = !picked.is_empty();
        let can_generate = has_pick && !running;
        let can_land = picked_ready > 0 && can_write && !running;
        let can_draft = picked_ready > 0 && !read_only && !running;
        let can_export = picked_ready > 0 && !read_only && !running;

        let generate = {
            let entity = entity.clone();
            icon_button(
                "mock-workset-generate",
                IconName::Play,
                format!("生成选中的 {} 张表", picked.len()),
            )
            .disabled(!can_generate)
            .on_click(move |_, _, app| {
                let entity = entity.clone();
                entity.update(app, |panel, cx| panel.generate_picked_tables(cx));
            })
        };
        let persist = {
            let entity = entity.clone();
            icon_button(
                "mock-workset-persist",
                IconName::HardDrive,
                "落库：选中的表进分析库的 mock schema（撞名时弹框问你）",
            )
            .disabled(!can_land)
            .on_click(move |_, window, app| {
                let entity = entity.clone();
                entity.update(app, |panel, cx| {
                    if let Some(pick) = panel.persist_picked(cx) {
                        panel.open_land_dialog(pick, window, cx);
                    }
                });
            })
        };
        let draft = {
            let entity = entity.clone();
            icon_button(
                "mock-workset-scratchpad",
                IconName::Inbox,
                "存草稿箱：选中的表各存一份 CSV 到 scratchpad/mock/",
            )
            .disabled(!can_draft)
            .on_click(move |_, _, app| {
                let entity = entity.clone();
                entity.update(app, |panel, cx| panel.scratchpad_picked(cx));
            })
        };
        let export = {
            let entity = entity.clone();
            icon_button(
                "mock-workset-export",
                IconName::ArrowDown,
                "导出：选一个目录，选中的表各写一个 CSV（文件名 = 表名）",
            )
            .disabled(!can_export)
            .on_click(move |_, _, app| {
                let entity = entity.clone();
                entity.update(app, |panel, cx| panel.export_picked_tables(cx));
            })
        };

        let header = tree::GroupHeader::new("mock-workset-head", tr("工作集"))
            .debug_selector("mock-workset-head")
            .expanded(!collapsed)
            .count(head_count, theme.colors.muted_foreground)
            .trailing(generate)
            .trailing(persist)
            .trailing(draft)
            .trailing(export)
            .on_click(move |_, _, app| {
                let toggle_entity = toggle_entity.clone();
                toggle_entity.update(app, |panel, cx| {
                    panel.workset_collapsed = !panel.workset_collapsed;
                    cx.notify();
                });
            });

        section_frame("workset", &theme, header, collapsed, body)
    }
}
