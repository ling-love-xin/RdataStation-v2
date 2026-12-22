//! 右栏第三区：场景集——所有场景（默认 + 用户建的分组）。
//!
//! 场景是容器（类比 schema）：只持有「引用哪些表」，删它不动表。
//! 勾选 = 过滤工作集（多选 = 并集），行尾两件事：编辑（✎ 改名 + 增删表）/ 删容器（✕）。
//!
//! 场景名**就是**落库时的 schema 名（一对一），所以场景名不允许空、不允许重名。

use shared::i18n::tr;
use super::*;

impl MockPanel {
    /// 第三区渲染。
    pub(crate) fn render_scene_set(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let entity = cx.entity();

        let scene_rows: Vec<(u64, String, usize, bool)> = self
            .scenes
            .iter()
            .map(|scene| {
                (
                    scene.id,
                    scene.name.clone(),
                    scene.tables.len(),
                    scene.is_default,
                )
            })
            .collect();

        let mut list = div().v_flex().gap_1().w_full();
        for (id, name, table_count, is_default) in scene_rows {
            let checked = self.scene_filter.contains(&id);
            let row_entity = entity.clone();
            let mut card = if checked {
                row_card_selected(&theme)
            } else {
                row_card_interactive(&theme)
            }
            .id(("mock-scene-row", id))
            .h_flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .on_click(move |_, _, app| {
                let row_entity = row_entity.clone();
                row_entity.update(app, |panel, cx| {
                    panel.toggle_scene_filter(id);
                    cx.notify();
                });
            });

            // 勾选框（与工作集同一形态：多选场景 = 工作集显示并集）
            let pick_entity = entity.clone();
            card = card.child(
                style::pick_box(checked, &theme)
                    .id(("mock-pick-scene", id))
                    .on_click(move |_, _, app| {
                        app.stop_propagation();
                        let pick_entity = pick_entity.clone();
                        pick_entity.update(app, |panel, cx| {
                            panel.toggle_scene_filter(id);
                            cx.notify();
                        });
                    },
                ),
            );

            card = card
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
                    if is_default {
                        format!("{} 表 · {}", table_count, tr("默认"))
                    } else {
                        format!("{} 表", table_count)
                    },
                ));

            // 改名 + 增删表：打开编辑对话框，名字与表清单都在里面改
            let edit_entity = entity.clone();
            card = card.child(
                button(
                    format!("mock-edit-scene-{id}"),
                    tr("编辑"),
                    ActionKind::Quiet,
                )
                .on_click(move |_, window, app| {
                    app.stop_propagation();
                    let edit_entity = edit_entity.clone();
                    edit_entity.update(app, |panel, cx| {
                        panel.open_scene_dialog(id, window, cx);
                        cx.notify();
                    });
                }),
            );

            // 删容器（✕）：默认场景不给删——它是「还没分组的表」的归属地
            if !is_default {
                let del_entity = entity.clone();
                card = card.child(
                    danger_icon_button(
                        format!("mock-del-scene-{id}"),
                        IconName::Delete,
                        "删除场景：只删这个容器，表全部留在工作集里",
                        &theme,
                    )
                    .on_click(move |_, _window, app| {
                        app.stop_propagation();
                        let del_entity = del_entity.clone();
                        del_entity.update(app, |panel, cx| panel.delete_scene(id, cx));
                    }),
                );
            }

            list = list.child(card);
        }

        let collapsed = self.scenes_collapsed;
        let mut body = div().v_flex().gap_2().w_full().child(list);

        // 勾了场景时给一句"清掉筛选"，否则用户不知道怎么回到「全部表」
        if !self.scene_filter.is_empty() {
            let clear_entity = entity.clone();
            body = body.child(
                div().w_full().child(
                    button("mock-clear-scene-filter", tr("显示全部表"), ActionKind::Quiet)
                        .on_click(move |_, _, app| {
                            let clear_entity = clear_entity.clone();
                            clear_entity.update(app, |panel, cx| {
                                panel.scene_filter.clear();
                                panel.picked_scenes.clear();
                                cx.notify();
                            });
                        }),
                ),
            );
            body = body.child(self.render_scene_batch_bar(cx).into_any_element());
        }

        let count = self.scenes.len();
        let toggle_entity = entity.clone();
        let header = tree::GroupHeader::new("mock-scenes-head", tr("场景集"))
            .debug_selector("mock-scenes-head")
            .expanded(!collapsed)
            .count(count, theme.colors.muted_foreground)
            .hover_background(theme.colors.list_hover)
            .on_click(move |_, _, app| {
                let toggle_entity = toggle_entity.clone();
                toggle_entity.update(app, |panel, cx| {
                    panel.scenes_collapsed = !panel.scenes_collapsed;
                    cx.notify();
                });
            });

        section_frame("scenes", &theme, header, collapsed, body)
    }

    /// 场景集底部的集合条（勾了场景才有）：把勾中的场景合成一次生成，或整批落库。
    ///
    /// - 生成：场景之间同名的表只生成一次（`scene_template_of` 去重）；
    /// - 落库：每个场景进**以场景名命名的 schema**，再在里头建它自己的表
    ///   （场景名 = schema 名，一对一，所以这里不需要再问落到哪）。
    fn render_scene_batch_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let scenes = self.picked_scenes.len();
        let tables = self
            .scene_template_of(&self.picked_scenes)
            .map(|template| template.tables.len())
            .unwrap_or(0);
        // 落库只看「已生成」的那些：没有结果就没东西可建表
        let landed = self
            .picked_scenes
            .iter()
            .filter_map(|id| self.scene(*id))
            .flat_map(|scene| scene.tables.iter())
            .filter(|id| self.table(**id).map(|t| t.run.is_some()).unwrap_or(false))
            .count();
        let running = self.is_running();
        let can_land = landed > 0
            && !self.host.read_only()
            && self.host.project_root().is_some()
            && !running;
        let entity = cx.entity();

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
                format!("已选 {scenes} 个场景 · 共 {tables} 张表 · 已生成 {landed} 张"),
            ))
            .child(div().flex_1())
            .child({
                let entity = entity.clone();
                button("mock-scene-generate", tr("生成"), ActionKind::Main)
                    .disabled(running || tables == 0)
                    .on_click(move |_, _, app| {
                        let entity = entity.clone();
                        entity.update(app, |panel, cx| panel.generate_picked_scenes(cx));
                    })
            })
            .child({
                let entity = entity.clone();
                button("mock-scene-persist", tr("落库"), ActionKind::Soft)
                    .disabled(!can_land)
                    .on_click(move |_, window, app| {
                        let entity = entity.clone();
                        entity.update(app, |panel, cx| {
                            if let Some(pick) = panel.persist_picked_scenes(cx) {
                                panel.open_land_dialog(pick, window, cx);
                            }
                        });
                    })
            })
    }
}
