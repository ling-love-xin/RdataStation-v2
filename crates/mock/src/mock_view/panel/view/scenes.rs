//! 右栏第三区：场景集——所有场景（默认 + 用户建的分组）。
//!
//! 场景是容器（类比 schema）：只持有「引用哪些表」，删它不动表。
//! 勾选 = 过滤工作集（多选 = 并集），行尾两件事：编辑（✎ 改名 + 增删表）/ 删容器（✕）。
//!
//! 场景名**就是**落库时的 schema 名（一对一），所以场景名不允许空、不允许重名。

use super::*;
use shared::i18n::tr;

impl MockPanel {
    /// 第三区渲染。
    pub(crate) fn render_scene_set(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let entity = cx.entity();
        let query = self.scene_query(cx);

        let scene_rows: Vec<(u64, String, usize, bool)> = self
            .scenes
            .iter()
            .filter(|scene| query.is_empty() || scene.name.to_lowercase().contains(&query))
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
        if scene_rows.is_empty() {
            list = list.child(
                div()
                    .w_full()
                    .py_2()
                    .text_xs()
                    .text_color(text_hint(&theme))
                    .child(tr("没有匹配的场景").to_string()),
            );
        }
        for (id, name, table_count, is_default) in scene_rows {
            let focused = self.focused_scene == Some(id);
            let picked = self.picked_scenes.contains(&id);
            let row_entity = entity.clone();
            let mut card = if focused {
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
                    panel.focus_scene(id);
                    cx.notify();
                });
            });

            // 勾选框 = 批量出口的对象（与「点行聚焦」是两件事）
            let pick_entity = entity.clone();
            card = card.child(
                style::pick_box(picked, &theme)
                    .id(("mock-pick-scene", id))
                    .on_click(move |_, _, app| {
                        app.stop_propagation();
                        let pick_entity = pick_entity.clone();
                        pick_entity.update(app, |panel, cx| {
                            panel.toggle_pick_scene(id);
                            cx.notify();
                        });
                    }),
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

        // 聚焦了某个场景时给一句"回到全部"，否则用户不知道怎么取消作用域
        if let Some(focused) = self.focused_scene {
            let clear_entity = entity.clone();
            let name = self
                .scene(focused)
                .map(|scene| scene.name.clone())
                .unwrap_or_default();
            body = body.child(
                div().w_full().child(
                    button(
                        "mock-clear-scene-focus",
                        format!("{}：{name}", tr("显示全部表")),
                        ActionKind::Quiet,
                    )
                    .on_click(move |_, _, app| {
                        let clear_entity = clear_entity.clone();
                        clear_entity.update(app, |panel, cx| {
                            panel.focused_scene = None;
                            cx.notify();
                        });
                    }),
                ),
            );
        }

        // 段头四颗常驻动作：生成 / 落库 / 存草稿 / 导出（顺序与工作集一致）。
        // 没勾选场景时全灰——「加场景」在工具栏上，不在这里。
        let count = self.scenes.len();
        let picked = self.picked_scenes.clone();
        let has_pick = !picked.is_empty();
        let running = self.is_running();
        let read_only = self.host.read_only();
        let can_write = !read_only && self.host.project_root().is_some();
        let template_tables = self
            .scene_template_of(&picked)
            .map(|template| template.tables.len())
            .unwrap_or(0);
        let landed = picked
            .iter()
            .filter_map(|id| self.scene(*id))
            .flat_map(|scene| scene.tables.iter())
            .filter(|id| {
                self.table(**id)
                    .map(|table| table.run.is_some())
                    .unwrap_or(false)
            })
            .count();
        let can_generate = has_pick && template_tables > 0 && !running;
        let can_land = landed > 0 && can_write && !running;
        let can_draft = landed > 0 && !read_only && !running;
        let can_export = landed > 0 && !read_only && !running;

        let generate = {
            let entity = entity.clone();
            icon_button(
                "mock-scenes-generate",
                IconName::Play,
                format!(
                    "生成选中的 {} 个场景（共 {} 张表）",
                    picked.len(),
                    template_tables
                ),
            )
            .disabled(!can_generate)
            .on_click(move |_, _, app| {
                let entity = entity.clone();
                entity.update(app, |panel, cx| panel.generate_picked_scenes(cx));
            })
        };
        let persist = {
            let entity = entity.clone();
            icon_button(
                "mock-scenes-persist",
                IconName::HardDrive,
                "落库：每个场景进以场景名命名的 schema（撞名时弹框问你）",
            )
            .disabled(!can_land)
            .on_click(move |_, window, app| {
                let entity = entity.clone();
                entity.update(app, |panel, cx| {
                    if let Some(pick) = panel.persist_picked_scenes(cx) {
                        panel.open_land_dialog(pick, window, cx);
                    }
                });
            })
        };
        let draft = {
            let entity = entity.clone();
            icon_button(
                "mock-scenes-scratchpad",
                IconName::Inbox,
                "存草稿箱：每个场景一个子目录（scratchpad/mock/<场景名>/）",
            )
            .disabled(!can_draft)
            .on_click(move |_, _, app| {
                let entity = entity.clone();
                entity.update(app, |panel, cx| panel.scratchpad_picked_scenes(cx));
            })
        };
        let export = {
            let entity = entity.clone();
            icon_button(
                "mock-scenes-export",
                IconName::ArrowDown,
                "导出：选一个目录，每个场景各建一个子目录",
            )
            .disabled(!can_export)
            .on_click(move |_, _, app| {
                let entity = entity.clone();
                entity.update(app, |panel, cx| panel.export_picked_scenes(cx));
            })
        };

        let toggle_entity = entity.clone();
        let header = tree::GroupHeader::new("mock-scenes-head", tr("场景集"))
            .debug_selector("mock-scenes-head")
            .expanded(!collapsed)
            .count(count, theme.colors.muted_foreground)
            .trailing(generate)
            .trailing(persist)
            .trailing(draft)
            .trailing(export)
            .on_click(move |_, _, app| {
                let toggle_entity = toggle_entity.clone();
                toggle_entity.update(app, |panel, cx| {
                    panel.scenes_collapsed = !panel.scenes_collapsed;
                    cx.notify();
                });
            });

        section_frame("scenes", &theme, header, collapsed, body)
    }
}
