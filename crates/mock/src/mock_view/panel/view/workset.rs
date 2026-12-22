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
        div()
            .flex_none()
            .size(px(7.))
            .rounded_full()
            .bg(color)
    }

    /// 第二区渲染。
    pub(crate) fn render_workset(
        &mut self,
        window: &mut Window,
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
            let pick_color = theme.colors.primary;
            let pick_border = theme.colors.border;
            card = card.child(
                div()
                    .id(("mock-pick-table", id))
                    .flex_none()
                    .size(px(12.))
                    .rounded(px(2.))
                    .border_1()
                    .border_color(if picked { pick_color } else { pick_border })
                    .when(picked, |this| this.bg(pick_color))
                    .on_click(move |_, _window, app| {
                        app.stop_propagation();
                        let entity = pick_entity.clone();
                        entity.update(app, |panel, cx| {
                            panel.toggle_pick_table(id);
                            cx.notify();
                        });
                    }),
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
                        .pl(px(18.))
                        .text_xs()
                        .text_color(text_hint(&theme))
                        .text_ellipsis()
                        .child(format!("↳ {relation}")),
                );
            }
            list = list.child(block);
        }

        let head_note = if self.scene_filter.is_empty() {
            format!("{} {}", self.tables.len(), tr("张"))
        } else {
            format!("{} {}", shown, tr("张（已筛场景）"))
        };

        let mut body = div()
            .v_flex()
            .gap_2()
            .w_full()
            .child(
                div()
                    .h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(section(&theme, tr("工作集")))
                    .child(card_note(&theme, head_note)),
            );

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

        // 集合出口条：≥2 张被勾选时出现（单表出口在中央底部，这里只管「一批表」）
        if self.picked_tables.len() >= 2 {
            body = body.child(self.render_table_batch_bar(window, cx));
        }

        body
    }

    /// 工作集底部的集合条（多选表）：落库 / 存草稿箱 / 清空选择。
    ///
    /// 集合出口只做**已生成结果**的事（落库、存草稿箱）：批量生成要逐表列参数，
    /// 那属于场景生成（场景集底部的集合条），不在这条上重复一遍。
    fn render_table_batch_bar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let count = self.picked_tables.len();
        let ready = self
            .picked_tables
            .iter()
            .filter(|id| self.table(**id).map(|t| t.run.is_some()).unwrap_or(false))
            .count();
        let entity = cx.entity();
        let running = self.is_running();

        let persist = {
            let entity = entity.clone();
            button("mock-picked-persist", tr("落库"), ActionKind::Soft)
                .disabled(running)
                .on_click(move |_, _, app| {
                    let entity = entity.clone();
                    entity.update(app, |panel, cx| panel.persist_picked(cx));
                })
        };
        let scratch = {
            let entity = entity.clone();
            button("mock-picked-scratchpad", tr("存草稿箱"), ActionKind::Soft)
                .disabled(running)
                .on_click(move |_, _, app| {
                    let entity = entity.clone();
                    entity.update(app, |panel, cx| panel.scratchpad_picked(cx));
                })
        };

        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .bg(surface(&theme))
            .border_1()
            .border_color(theme.colors.border)
            .rounded(theme.radius)
            .child(card_note(
                &theme,
                format!("已选 {count} 张 · 其中 {ready} 张已生成"),
            ))
            .child(div().flex_1())
            .child(persist)
            .child(scratch)
            .child(
                button("mock-clear-picked", tr("清空选择"), ActionKind::Quiet)
                    .on_click(move |_, _, app| {
                        let entity = entity.clone();
                        entity.update(app, |panel, cx| {
                            panel.picked_tables.clear();
                            cx.notify();
                        });
                    }),
            )
    }
}
