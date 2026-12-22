//! 右栏第一区：工具栏（`＋ 表` / `＋ 场景` / 搜索框 + 搜索范围开关），一行。

use shared::i18n::tr;
use super::*;

impl MockPanel {
    /// 搜索框（懒创建：`InputState` 要 window；搜索词存在框里，不另存一份）。
    pub(crate) fn ensure_search_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_input.is_some() {
            return;
        }
        let state = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索…")));
        // 搜索词一变就重画：输入框自己会重绘，但清单是面板画的
        let sub = cx.subscribe(&state, |_panel, _input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        self.repaint_subs.push(sub);
        self.search_input = Some(state);
    }

    /// 工具栏的搜索词（清单与列过滤共用一条口径）。
    pub(crate) fn search_query(&self, cx: &App) -> String {
        self.search_input
            .as_ref()
            .map(|state| state.read(cx).value().to_string())
            .unwrap_or_default()
            .trim()
            .to_lowercase()
    }

    /// 作用在**表**清单上的搜索词：范围开关把「表」关掉时一律不过滤。
    pub(crate) fn table_query(&self, cx: &App) -> String {
        if self.search_tables {
            self.search_query(cx)
        } else {
            String::new()
        }
    }

    /// 作用在**场景**清单上的搜索词：范围开关把「场景」关掉时一律不过滤。
    pub(crate) fn scene_query(&self, cx: &App) -> String {
        if self.search_scenes {
            self.search_query(cx)
        } else {
            String::new()
        }
    }

    /// 搜索范围的一个开关（表 / 场景）；两个都关 = 只按作用域看，不搜。
    fn search_scope_toggle(&self, id: &'static str, label: &str, on: bool) -> Button {
        button(id, label, ActionKind::Quiet)
            .xsmall()
            .selected(on)
            .toggled(on)
            .tooltip(tr("搜索范围：开 = 这条清单参与搜索"))
    }

    /// 第一区渲染：一行三个动作 + 右侧规模提示。
    pub(crate) fn render_toolbar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_search_input(window, cx);

        let running = self.is_running();
        let entity = cx.entity();

        let new_table = {
            let entity = entity.clone();
            icon_button(
                "mock-toolbar-new-table",
                IconName::Plus,
                "新增表：在工作集里多一张表（不影响已有表）",
            )
            .on_click(move |_, window, app| {
                let entity = entity.clone();
                let id = entity.update(app, |panel, cx| panel.new_table(cx));
                entity.update(app, |panel, cx| panel.open_table_detail_by_id(id, window, cx));
            })
        };

        // ＋ 场景：第一项建空容器，往下是 6 套内置模板（模板把一整组表一次性装进工作集）。
        let new_scene = {
            let entity = entity.clone();
            let templates = self.scenario_templates().to_vec();
            icon_button(
                "mock-toolbar-new-scene",
                IconName::LayoutDashboard,
                "新增场景：一个装表的容器（落库时建同名 schema）；也可从模板一次性装入一组表",
            )
            .disabled(running)
            .dropdown_menu(move |menu, _window, _cx| {
                let blank_entity = entity.clone();
                let mut menu = menu.item(PopupMenuItem::new(tr("新建空场景")).on_click(
                    move |_, window, app| {
                        let entity = blank_entity.clone();
                        entity.update(app, |panel, cx| {
                            // 先建一个空场景，再打开编辑对话框往里面挑表
                            // 名字给一个不撞的默认值（场景名 = schema 名，所以不能直接填「场景」）
                            let mut n = 1;
                            let name = loop {
                                let candidate = if n == 1 {
                                    tr("场景").to_string()
                                } else {
                                    format!("{}_{n}", tr("场景"))
                                };
                                if panel.validate_scene_name(&candidate, None).is_ok() {
                                    break candidate;
                                }
                                n += 1;
                            };
                            let Ok(id) = panel.create_scene(&name, Vec::new(), cx) else {
                                return;
                            };
                            panel.open_scene_dialog(id, window, cx);
                        });
                    },
                ));
                if templates.is_empty() {
                    return menu;
                }
                menu = menu.separator();
                for choice in templates.iter().cloned() {
                    let choice_entity = entity.clone();
                    let template_id = choice.id.clone();
                    let label = choice.menu_label();
                    menu = menu.item(PopupMenuItem::new(label).on_click(
                        move |_, window, app| {
                            let choice_entity = choice_entity.clone();
                            let template_id = template_id.clone();
                            choice_entity.update(app, |panel, cx| {
                                let Some(id) = panel.new_scene_from_template(&template_id, cx) else {
                                    return;
                                };
                                panel.open_scene_dialog(id, window, cx);
                            });
                        },
                    ));
                }
                menu
            })
        };

        let search = match self.search_input.as_ref() {
            Some(state) => {
                let tables_entity = entity.clone();
                let tables_on = self.search_tables;
                let scenes_entity = entity.clone();
                let scenes_on = self.search_scenes;
                div()
                    .w(rems(11.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .child(Input::new(state))
                    .child(
                        self.search_scope_toggle("mock-search-scope-tables", tr("表"), tables_on)
                            .on_click(move |_, _, app| {
                                let tables_entity = tables_entity.clone();
                                tables_entity.update(app, |panel, cx| {
                                    panel.search_tables = !panel.search_tables;
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        self.search_scope_toggle("mock-search-scope-scenes", tr("场景"), scenes_on)
                            .on_click(move |_, _, app| {
                                let scenes_entity = scenes_entity.clone();
                                scenes_entity.update(app, |panel, cx| {
                                    panel.search_scenes = !panel.search_scenes;
                                    cx.notify();
                                });
                            }),
                    )
                    .into_any_element()
            }
            None => div().into_any_element(),
        };

        // 规模（几张表 / 几个场景）在**面板头**与**状态栏**里说：工具栏只放面板级动作
        // （创建 + 查找），右侧不再重复一遍计数。
        PanelToolbar::new("mock-toolbar-row")
            .left(new_table)
            .left(new_scene)
            .left(search)
            .into_any_element()
    }
}
